use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use aidns_core::net;
use aidns_core::probe::{HttpsRequest, HttpsResult, ProbeError};
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use crate::dns::join_all;
use crate::{Config, USER_AGENT};

const BODY_TEXT: usize = 16384;
const MAX_HEADERS: u32 = 256 * 1024;

enum Sender {
    H1(hyper::client::conn::http1::SendRequest<Empty<Bytes>>),
    H2(hyper::client::conn::http2::SendRequest<Empty<Bytes>>),
}

impl Sender {
    async fn send(
        &mut self,
        request: http::Request<Empty<Bytes>>,
    ) -> Result<http::Response<hyper::body::Incoming>, hyper::Error> {
        match self {
            Sender::H1(s) => s.send_request(request).await,
            Sender::H2(s) => s.send_request(request).await,
        }
    }
}

/// hyper names only the layer that failed ("http2 error"); the cause says what happened.
fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}

fn classify_connect(error: &std::io::Error) -> ProbeError {
    match error.kind() {
        std::io::ErrorKind::ConnectionRefused => ProbeError::ConnectRefused,
        std::io::ErrorKind::TimedOut => ProbeError::ConnectTimeout,
        _ => ProbeError::ConnectFailed,
    }
}

fn classify_tls(error: &std::io::Error) -> (ProbeError, String) {
    if let Some(rustls_error) = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<rustls::Error>())
    {
        return match rustls_error {
            rustls::Error::InvalidCertificate(rustls::CertificateError::Revoked) => {
                (ProbeError::CertificateRevoked, String::new())
            }
            rustls::Error::InvalidCertificate(c) => {
                (ProbeError::CertificateInvalid, format!("{c:?}"))
            }
            other => (ProbeError::TlsFailed, other.to_string()),
        };
    }
    match error.kind() {
        std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::UnexpectedEof => (ProbeError::TlsReset, error.kind().to_string()),
        _ => (ProbeError::TlsFailed, error.to_string()),
    }
}

/// One HTTPS GET with the address and host from the request. Returns the result and the body
/// read so far (at most `max_bytes`).
pub(crate) async fn run_one(config: &Config, request: &HttpsRequest) -> (HttpsResult, Vec<u8>) {
    let mut result = HttpsResult::default();
    let mut body = Vec::new();
    match timeout(
        config.probe_deadline,
        probe(config, request, &mut result, &mut body),
    )
    .await
    {
        Ok(()) => {}
        Err(_) => {
            if result.error == ProbeError::None {
                if body.is_empty() {
                    result.error = ProbeError::NoResponse;
                } else {
                    result.stalled = true;
                    result.error = ProbeError::Stalled;
                }
                result.detail = format!("{} KB, deadline", body.len() / 1024);
            }
        }
    }
    result.body = String::from_utf8_lossy(&body[..body.len().min(BODY_TEXT)]).into_owned();
    (result, body)
}

async fn probe(
    config: &Config,
    request: &HttpsRequest,
    result: &mut HttpsResult,
    body: &mut Vec<u8>,
) {
    if !config.allow_private && !net::is_public(request.address) {
        result.error = ProbeError::ConnectFailed;
        result.detail = "private address".into();
        return;
    }
    let started = Instant::now();
    let tcp = match timeout(
        config.connect_timeout,
        TcpStream::connect(SocketAddr::new(request.address, config.https_port)),
    )
    .await
    {
        Err(_) => {
            result.error = ProbeError::ConnectTimeout;
            return;
        }
        Ok(Err(e)) => {
            result.error = classify_connect(&e);
            result.detail = e.kind().to_string();
            return;
        }
        Ok(Ok(stream)) => stream,
    };
    result.tcp_ok = true;
    result.connect_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
    let _ = tcp.set_nodelay(true);

    let Ok(server_name) = ServerName::try_from(request.host.clone()) else {
        result.error = ProbeError::TlsFailed;
        result.detail = "invalid host name".into();
        return;
    };
    let tls_started = Instant::now();
    let connector = TlsConnector::from(Arc::clone(&config.tls));
    let tls = match timeout(config.io_timeout, connector.connect(server_name, tcp)).await {
        Err(_) => {
            result.error = ProbeError::TlsTimeout;
            return;
        }
        Ok(Err(e)) => {
            (result.error, result.detail) = classify_tls(&e);
            return;
        }
        Ok(Ok(stream)) => stream,
    };
    result.tls_ok = true;
    result.tls_ms = Some(tls_started.elapsed().as_secs_f64() * 1000.0);

    // Some DoH servers answer only over HTTP/2, so offer it and follow what the server picks.
    let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2".as_slice());
    let io = TokioIo::new(tls);
    let (mut sender, driver) = if h2 {
        // Google answers with more headers than the 16 KB the library accepts by default.
        match hyper::client::conn::http2::Builder::new(TokioExecutor::new())
            .max_header_list_size(MAX_HEADERS)
            .handshake::<_, Empty<Bytes>>(io)
            .await
        {
            Ok((sender, connection)) => (
                Sender::H2(sender),
                tokio::spawn(async move {
                    let _ = connection.await;
                }),
            ),
            Err(_) => {
                result.error = ProbeError::NoResponse;
                return;
            }
        }
    } else {
        match hyper::client::conn::http1::handshake::<_, Empty<Bytes>>(io).await {
            Ok((sender, connection)) => (
                Sender::H1(sender),
                tokio::spawn(async move {
                    let _ = connection.await;
                }),
            ),
            Err(_) => {
                result.error = ProbeError::NoResponse;
                return;
            }
        }
    };
    let mut builder = http::Request::builder()
        .method("GET")
        .header("User-Agent", USER_AGENT)
        .header("Accept", "text/html,application/json;q=0.9,*/*;q=0.8")
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Accept-Encoding", "identity");
    builder = if h2 {
        builder.uri(format!("https://{}{}", request.host, request.path))
    } else {
        builder
            .uri(request.path.as_str())
            .header("Host", request.host.as_str())
            .header("Connection", "close")
    };
    for (name, value) in &request.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let Ok(http_request) = builder.body(Empty::<Bytes>::new()) else {
        result.error = ProbeError::BadResponse;
        result.detail = "invalid request".into();
        driver.abort();
        return;
    };
    let response = match timeout(config.io_timeout, sender.send(http_request)).await {
        Err(_) => {
            result.error = ProbeError::NoResponse;
            result.detail = "no response".into();
            driver.abort();
            return;
        }
        Ok(Err(e)) => {
            result.error = if e.is_incomplete_message() {
                ProbeError::NoResponse
            } else {
                ProbeError::BadResponse
            };
            result.detail = describe(&e);
            driver.abort();
            return;
        }
        Ok(Ok(response)) => response,
    };
    result.status = Some(response.status().as_u16());
    result.headers = response
        .headers()
        .iter()
        .map(|(n, v)| {
            (
                n.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let mut stream = response.into_body();
    loop {
        if body.len() >= request.max_bytes {
            result.complete = true;
            break;
        }
        match timeout(config.io_timeout, stream.frame()).await {
            Err(_) => {
                mark_interrupted(result, body.len(), "read timeout".into());
                break;
            }
            Ok(None) => {
                result.complete = true;
                break;
            }
            Ok(Some(Err(e))) => {
                mark_interrupted(result, body.len(), e.to_string());
                if !result.stalled {
                    result.error = ProbeError::Incomplete;
                }
                break;
            }
            Ok(Some(Ok(frame))) => {
                if let Ok(data) = frame.into_data() {
                    let room = request.max_bytes - body.len();
                    body.extend_from_slice(&data[..data.len().min(room)]);
                }
            }
        }
    }
    driver.abort();
}

/// An interruption before the first byte means the server never answered; after it, it is the
/// mid-transfer stall that DPI equipment produces on throttled connections.
fn mark_interrupted(result: &mut HttpsResult, received: usize, reason: String) {
    if received == 0 {
        result.error = ProbeError::Incomplete;
        result.detail = reason;
    } else {
        result.stalled = true;
        result.error = ProbeError::Stalled;
        result.detail = format!("{} KB, {reason}", received / 1024);
    }
}

pub(crate) async fn run_all(config: &Config, requests: &[HttpsRequest]) -> Vec<HttpsResult> {
    let semaphore = Arc::new(tokio::sync::Semaphore::new(config.parallelism.max(1)));
    let tasks = requests.iter().map(|r| {
        let semaphore = semaphore.clone();
        async move {
            let _permit = semaphore.acquire().await;
            run_one(config, r).await.0
        }
    });
    join_all(tasks.collect()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{https_server, test_config_tls};

    fn request(server: SocketAddr, path: &str, max: usize) -> HttpsRequest {
        HttpsRequest {
            address: server.ip(),
            host: "localhost".into(),
            path: path.into(),
            headers: vec![("x-api-key".into(), "k".into())],
            max_bytes: max,
        }
    }

    #[test]
    fn probes_pages_and_classifies_failures() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (server, trusted) = https_server().await;
            let config = test_config_tls(server.port(), trusted);
            let results = run_all(
                &config,
                &[
                    request(server, "/ok", 65536),
                    request(server, "/big", 100),
                    request(server, "/short", 65536),
                    request(server, "/slow", 65536),
                    request(server, "/chunked-cut", 65536),
                    request(server, "/headers", 65536),
                ],
            )
            .await;
            let ok = &results[0];
            assert!(
                ok.tcp_ok
                    && ok.tls_ok
                    && ok.complete
                    && ok.status == Some(200)
                    && ok.body == "loc=DE\n",
                "{ok:?}"
            );
            assert!(ok.tls_ms.is_some() && ok.connect_ms.is_some());
            assert!(results[1].complete && results[1].body.len() == 100);
            assert_eq!(results[2].error, ProbeError::Stalled, "{:?}", results[2]);
            assert!(!results[2].complete);
            assert!(results[3].stalled);
            assert!(!results[4].complete);
            assert_eq!(
                results[5]
                    .headers
                    .iter()
                    .find(|(n, _)| n == "x-echo")
                    .map(|(_, v)| v.as_str()),
                Some("k")
            );
        });
    }

    #[test]
    fn refuses_bad_certificates_private_addresses_and_closed_ports() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (server, _) = https_server().await;
            let (_, other_ca) = https_server().await;
            let config = test_config_tls(server.port(), other_ca);
            let forged = run_one(&config, &request(server, "/ok", 100)).await.0;
            assert_eq!(forged.error, ProbeError::CertificateInvalid, "{forged:?}");
            assert!(forged.tcp_ok && !forged.tls_ok);

            let mut strict = config.clone();
            strict.allow_private = false;
            assert_eq!(
                run_one(&strict, &request(server, "/ok", 100))
                    .await
                    .0
                    .detail,
                "private address"
            );

            let closed = test_config_tls(1, crate::tests::test_ca());
            let refused = run_one(&closed, &request(server, "/ok", 100)).await.0;
            assert!(matches!(
                refused.error,
                ProbeError::ConnectRefused | ProbeError::ConnectFailed | ProbeError::ConnectTimeout
            ));
            let mut bad_host = request(server, "/ok", 100);
            bad_host.host = "bad host".into();
            assert_eq!(
                run_one(&config, &bad_host).await.0.error,
                ProbeError::TlsFailed
            );
            assert_eq!(
                classify_connect(&std::io::Error::from(std::io::ErrorKind::TimedOut)),
                ProbeError::ConnectTimeout
            );
            assert_eq!(
                classify_tls(&std::io::Error::from(std::io::ErrorKind::ConnectionReset)).0,
                ProbeError::TlsReset
            );
            assert_eq!(
                classify_tls(&std::io::Error::other("x")).0,
                ProbeError::TlsFailed
            );
            let revoked = std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                rustls::Error::InvalidCertificate(rustls::CertificateError::Revoked),
            );
            assert_eq!(classify_tls(&revoked).0, ProbeError::CertificateRevoked);
            let other = std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                rustls::Error::HandshakeNotComplete,
            );
            assert_eq!(classify_tls(&other).0, ProbeError::TlsFailed);
        });
    }
}
