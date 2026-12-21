//! The network as seen by AI-DNS: UDP and TCP DNS, DNS-over-HTTPS, HTTPS probes and downloads.

mod dns;
mod fetch;
mod https;

use std::future::Future;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aidns_core::probe::{
    DnsQuery, DnsResult, FetchRequest, FetchResult, HttpsRequest, HttpsResult, Network, ProbeError,
};
use rustls::ClientConfig;

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";

#[derive(Clone)]
pub struct Config {
    pub dns_port: u16,
    pub https_port: u16,
    pub dns_timeout: Duration,
    pub dns_attempts: u32,
    pub connect_timeout: Duration,
    pub io_timeout: Duration,
    /// The longest any single HTTPS probe may take, slow servers included.
    pub probe_deadline: Duration,
    pub parallelism: usize,
    /// Tests talk to servers on 127.0.0.1; real runs never connect to private addresses.
    pub allow_private: bool,
    pub tls: Arc<ClientConfig>,
    /// Addresses that cannot answer DNS; a reply from them means port 53 is intercepted.
    pub interception_targets: Vec<IpAddr>,
}

#[derive(Debug, thiserror::Error)]
pub enum InitError {
    #[error("the certificate verifier could not start: {0}")]
    Verifier(String),
    #[error("the network runtime could not start: {0}")]
    Runtime(String),
}

// ring has no post-quantum key exchange; the probes carry no secrets, and aws-lc-rs would need a C
// toolchain for every target.
#[allow(deprecated)]
pub(crate) fn crypto() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// TLS that trusts what the operating system trusts. Revocation is checked where the system can;
/// an unreachable revocation server does not fail the check.
pub fn system_tls() -> Result<Arc<ClientConfig>, InitError> {
    let provider = Arc::new(crate::crypto());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())
        .map_err(|e| InitError::Verifier(e.to_string()))?;
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| InitError::Verifier(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols = alpn();
    Ok(Arc::new(config))
}

fn alpn() -> Vec<Vec<u8>> {
    vec![b"h2".to_vec(), b"http/1.1".to_vec()]
}

/// TLS that trusts nothing: every HTTPS check fails, DNS still works.
fn no_tls() -> Result<Arc<ClientConfig>, InitError> {
    let mut config = ClientConfig::builder_with_provider(Arc::new(crate::crypto()))
        .with_safe_default_protocol_versions()
        .map_err(|e| InitError::Verifier(e.to_string()))?
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    config.alpn_protocols = alpn();
    Ok(Arc::new(config))
}

impl Config {
    pub fn system() -> Result<Config, InitError> {
        Ok(Config {
            tls: system_tls()?,
            ..Config::without_tls()?
        })
    }

    /// The system settings without trusted certificates, for runs that only undo changes.
    pub fn without_tls() -> Result<Config, InitError> {
        Ok(Config {
            dns_port: 53,
            https_port: 443,
            dns_timeout: Duration::from_millis(1500),
            dns_attempts: 2,
            connect_timeout: Duration::from_millis(3000),
            io_timeout: Duration::from_millis(4000),
            probe_deadline: Duration::from_secs(15),
            parallelism: 96,
            allow_private: false,
            tls: no_tls()?,
            interception_targets: vec![
                IpAddr::from([192, 0, 2, 1]),
                IpAddr::from([198, 51, 100, 1]),
            ],
        })
    }
}

pub struct LiveNetwork {
    runtime: tokio::runtime::Runtime,
    config: Config,
    cancel: Option<Arc<AtomicBool>>,
}

impl LiveNetwork {
    pub fn new(config: Config) -> Result<LiveNetwork, InitError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .map_err(|e| InitError::Runtime(e.to_string()))?;
        Ok(LiveNetwork {
            runtime,
            config,
            cancel: None,
        })
    }

    /// Calls in progress end at once, with failed results, when the flag is set.
    #[must_use]
    pub fn with_cancel(mut self, flag: Arc<AtomicBool>) -> LiveNetwork {
        self.cancel = Some(flag);
        self
    }

    fn run<T>(&self, work: impl Future<Output = T>, cancelled: impl FnOnce() -> T) -> T {
        self.runtime.block_on(async {
            let Some(flag) = &self.cancel else {
                return work.await;
            };
            let raised = async {
                while !flag.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            tokio::select! {
                result = work => result,
                () = raised => cancelled(),
            }
        })
    }

    pub fn system() -> Result<LiveNetwork, InitError> {
        LiveNetwork::new(Config::system()?)
    }
}

impl Network for LiveNetwork {
    fn dns(&self, queries: &[DnsQuery]) -> Vec<DnsResult> {
        self.run(dns::run(&self.config, queries), || {
            queries
                .iter()
                .map(|_| DnsResult {
                    error: ProbeError::Timeout,
                    ..DnsResult::default()
                })
                .collect()
        })
    }

    fn https(&self, requests: &[HttpsRequest]) -> Vec<HttpsResult> {
        self.run(https::run_all(&self.config, requests), || {
            requests
                .iter()
                .map(|_| HttpsResult {
                    error: ProbeError::ConnectTimeout,
                    ..HttpsResult::default()
                })
                .collect()
        })
    }

    fn fetch(&self, requests: &[FetchRequest]) -> Vec<FetchResult> {
        self.run(fetch::run_all(&self.config, requests), || {
            requests
                .iter()
                .map(|_| FetchResult {
                    error: "cancelled".into(),
                    ..FetchResult::default()
                })
                .collect()
        })
    }

    fn system_resolve(&self, names: &[String]) -> Vec<Result<Vec<IpAddr>, String>> {
        self.run(
            dns::system_resolve(names, self.config.dns_timeout * 4),
            || names.iter().map(|_| Err("cancelled".to_string())).collect(),
        )
    }

    fn dns_intercepted(&self) -> bool {
        self.run(dns::intercepted(&self.config), || false)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    //! Local DNS and HTTPS servers with scripted behaviour.

    use std::net::{IpAddr, SocketAddr};
    use std::sync::Arc;
    use std::time::Duration;

    use aidns_core::dns::{TYPE_A, build_query};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, UdpSocket};

    use super::*;

    fn answer(query: &[u8], rcode: u8, truncated: bool, address: Option<[u8; 4]>) -> Vec<u8> {
        let mut packet = query.to_vec();
        packet[2] = 0x81 | if truncated { 0x02 } else { 0 };
        packet[3] = 0x80 | rcode;
        if let Some(a) = address {
            packet[7] = 1;
            packet.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
            packet.extend_from_slice(&a);
        }
        packet
    }

    fn name_of(query: &[u8]) -> String {
        let mut name = String::new();
        let mut p = 12;
        while p < query.len() && query[p] != 0 {
            let len = query[p] as usize;
            if !name.is_empty() {
                name.push('.');
            }
            name.push_str(&String::from_utf8_lossy(&query[p + 1..p + 1 + len]));
            p += 1 + len;
        }
        name
    }

    /// UDP and TCP DNS on one port of 127.0.0.1.
    pub async fn dns_server() -> SocketAddr {
        // Windows reserves TCP port ranges (Hyper-V, WinNAT) that a free UDP port may fall into.
        let mut attempts = 0;
        let (udp, address, tcp) = loop {
            let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let address = udp.local_addr().unwrap();
            match TcpListener::bind(address).await {
                Ok(tcp) => break (udp, address, tcp),
                Err(_) if attempts < 50 => attempts += 1,
                Err(e) => panic!("no port free for both UDP and TCP: {e}"),
            }
        };
        tokio::spawn(async move {
            let mut buffer = vec![0u8; 1500];
            loop {
                let Ok((n, from)) = udp.recv_from(&mut buffer).await else {
                    return;
                };
                let query = buffer[..n].to_vec();
                let reply = match name_of(&query).as_str() {
                    "ok.test" | "example.com" => Some(answer(&query, 0, false, Some([8, 8, 8, 8]))),
                    "big.test" => Some(answer(&query, 0, true, None)),
                    "fail.test" => Some(answer(&query, 2, false, Some([1, 2, 3, 4]))),
                    "zero.test" => Some(answer(&query, 0, false, Some([0, 0, 0, 0]))),
                    "garbage.test" => Some(vec![1, 2, 3]),
                    _ => None,
                };
                if let Some(r) = reply {
                    let _ = udp.send_to(&r, from).await;
                }
            }
        });
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = tcp.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut length = [0u8; 2];
                    if stream.read_exact(&mut length).await.is_err() {
                        return;
                    }
                    let mut query = vec![0u8; u16::from_be_bytes(length) as usize];
                    if stream.read_exact(&mut query).await.is_err() {
                        return;
                    }
                    let reply = answer(&query, 0, false, Some([9, 9, 9, 9]));
                    let _ = stream.write_all(&aidns_core::dns::tcp_frame(&reply)).await;
                });
            }
        });
        address
    }

    pub fn test_ca() -> CertificateDer<'static> {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        cert.cert.der().clone()
    }

    pub fn test_config(dns_port: u16) -> Config {
        test_config_tls(dns_port, test_ca())
    }

    pub fn test_config_tls(port: u16, trusted: CertificateDer<'static>) -> Config {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(trusted).unwrap();
        let provider = Arc::new(crate::crypto());
        let mut tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.alpn_protocols = alpn();
        Config {
            dns_port: port,
            https_port: port,
            dns_timeout: Duration::from_millis(300),
            dns_attempts: 2,
            connect_timeout: Duration::from_millis(500),
            io_timeout: Duration::from_millis(300),
            probe_deadline: Duration::from_secs(2),
            parallelism: 8,
            allow_private: true,
            tls: Arc::new(tls),
            interception_targets: vec![],
        }
    }

    async fn respond(path: &str, request: &str) -> Vec<Vec<u8>> {
        let header = |status: &str, extra: &str, body: &str| {
            format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{body}",
                body.len()
            )
            .into_bytes()
        };
        match path {
            "/ok" => vec![header("200 OK", "", "loc=DE\n")],
            "/big" => vec![header("200 OK", "", &"x".repeat(1000))],
            "/short" => vec![b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n0123456789".to_vec()],
            "/slow" => vec![
                b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabcde".to_vec(),
                b"SLEEP".to_vec(),
            ],
            "/chunked-cut" => vec![
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nabcde\r\n".to_vec(),
            ],
            "/headers" => {
                let key = request
                    .lines()
                    .find_map(|l| l.strip_prefix("x-api-key: "))
                    .unwrap_or("");
                vec![header("200 OK", &format!("x-echo: {key}\r\n"), "")]
            }
            "/redirect-local" => vec![header("302 Found", "Location: /ok\r\n", "")],
            "/redirect-away" => vec![header(
                "302 Found",
                "Location: https://evil.example/x\r\n",
                "",
            )],
            "/redirect-loop" => vec![header("302 Found", "Location: /redirect-loop\r\n", "")],
            "/redirect-empty" => vec![header("302 Found", "", "")],
            _ => vec![header("404 Not Found", "", "")],
        }
    }

    /// An HTTPS server for "localhost" with a fresh self-signed certificate; returns its address
    /// and the certificate to trust.
    pub async fn https_server() -> (SocketAddr, CertificateDer<'static>) {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = cert.cert.der().clone();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
        let provider = Arc::new(crate::crypto());
        let server_config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], key)
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(stream).await else {
                        return;
                    };
                    let mut request = Vec::new();
                    let mut chunk = [0u8; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match tls.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let text = String::from_utf8_lossy(&request).to_string();
                    let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                    for part in respond(&path, &text.to_ascii_lowercase()).await {
                        if part == b"SLEEP" {
                            tokio::time::sleep(Duration::from_secs(3)).await;
                            continue;
                        }
                        let _ = tls.write_all(&part).await;
                    }
                    let _ = tls.shutdown().await;
                });
            }
        });
        (address, der)
    }

    /// A server that speaks only HTTP/2, like some DoH servers.
    pub async fn h2_server() -> (SocketAddr, CertificateDer<'static>) {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = cert.cert.der().clone();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
        let provider = Arc::new(crate::crypto());
        let mut server_config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], key)
            .unwrap();
        server_config.alpn_protocols = vec![b"h2".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(stream).await else {
                        return;
                    };
                    let service = hyper::service::service_fn(
                        |req: hyper::Request<hyper::body::Incoming>| async move {
                            let body = format!("h2 {}", req.uri().path());
                            let mut response = hyper::Response::new(http_body_util::Full::new(
                                bytes::Bytes::from(body),
                            ));
                            if req.uri().path() == "/many-headers" {
                                let value = "a".repeat(4000);
                                for i in 0..12 {
                                    response.headers_mut().insert(
                                        hyper::header::HeaderName::from_bytes(
                                            format!("x-large-{i}").as_bytes(),
                                        )
                                        .unwrap(),
                                        value.parse().unwrap(),
                                    );
                                }
                            }
                            Ok::<_, std::convert::Infallible>(response)
                        },
                    );
                    let _ = hyper::server::conn::http2::Builder::new(
                        hyper_util::rt::TokioExecutor::new(),
                    )
                    .serve_connection(hyper_util::rt::TokioIo::new(tls), service)
                    .await;
                });
            }
        });
        (address, der)
    }

    #[test]
    fn without_tls_nothing_is_trusted() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (address, _) = runtime.block_on(h2_server());
        let config = Config {
            https_port: address.port(),
            allow_private: true,
            ..Config::without_tls().unwrap()
        };
        let request = HttpsRequest {
            address: address.ip(),
            host: "localhost".into(),
            path: "/dns-query".into(),
            max_bytes: 1024,
            headers: vec![],
        };
        let (result, _) = runtime.block_on(crate::https::run_one(&config, &request));
        assert!(result.tcp_ok && !result.tls_ok, "{result:?}");
        assert!(LiveNetwork::new(Config::without_tls().unwrap()).is_ok());
    }

    #[test]
    fn http2_only_servers_are_understood() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (address, ca) = runtime.block_on(h2_server());
        let config = test_config_tls(address.port(), ca);
        let request = HttpsRequest {
            address: address.ip(),
            host: "localhost".into(),
            path: "/dns-query".into(),
            max_bytes: 1024,
            headers: vec![],
        };
        let (result, body) = runtime.block_on(crate::https::run_one(&config, &request));
        assert_eq!(result.status, Some(200), "{result:?}");
        assert_eq!(body, b"h2 /dns-query".to_vec());

        // gemini.google.com sends far more than 16 KB of response headers.
        let request = HttpsRequest {
            path: "/many-headers".into(),
            ..request
        };
        let (result, body) = runtime.block_on(crate::https::run_one(&config, &request));
        assert_eq!(result.status, Some(200), "{result:?}");
        assert_eq!(body, b"h2 /many-headers".to_vec());
    }

    /// The real sites through their real addresses: whatever they answer (a block page included),
    /// the probe must understand it. Local test servers do not behave like these.
    #[test]
    #[ignore = "needs the internet"]
    fn real_sites_answer_the_probe() {
        let network = LiveNetwork::system().unwrap();
        let hosts: Vec<String> = [
            "gemini.google.com",
            "generativelanguage.googleapis.com",
            "chatgpt.com",
            "api.openai.com",
            "claude.ai",
            "api.anthropic.com",
            "github.com",
        ]
        .map(String::from)
        .to_vec();
        let requests: Vec<HttpsRequest> = hosts
            .iter()
            .zip(network.system_resolve(&hosts))
            .map(|(host, addresses)| HttpsRequest {
                address: *addresses
                    .unwrap_or_else(|e| panic!("{host}: {e}"))
                    .iter()
                    .find(|a| a.is_ipv4())
                    .unwrap_or_else(|| panic!("{host}: no IPv4 address")),
                host: host.clone(),
                path: "/".into(),
                headers: vec![],
                max_bytes: 65536,
            })
            .collect();
        let mut failed = Vec::new();
        for (host, result) in hosts.iter().zip(network.https(&requests)) {
            if result.status.is_none() {
                failed.push(format!("{host}: {:?} {}", result.error, result.detail));
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn live_network_runs_every_kind_of_request() {
        let network = {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let (dns, (https, ca)) =
                rt.block_on(async { (dns_server().await, https_server().await) });
            let mut config = test_config_tls(dns.port(), ca);
            config.interception_targets = vec![dns.ip()];
            let network = LiveNetwork::new(config).unwrap();
            let results = network.dns(&[aidns_core::probe::DnsQuery::udp(dns.ip(), "ok.test")]);
            assert!(results[0].ok());
            assert!(network.dns_intercepted());
            assert!(network.system_resolve(&["localhost".into()])[0].is_ok());
            let _ = (https, rt);
            network
        };
        assert!(network.https(&[]).is_empty());
        assert!(network.fetch(&[]).is_empty());
        let _ = (build_query("a.b", 1, TYPE_A), IpAddr::from([1, 1, 1, 1]));
    }

    #[test]
    fn system_configuration_starts() {
        let config = Config::system().unwrap();
        assert_eq!(
            (config.dns_port, config.https_port, config.allow_private),
            (53, 443, false)
        );
        assert!(LiveNetwork::system().is_ok());
    }
}

#[cfg(test)]
mod cancel_tests {
    use super::*;

    #[test]
    fn a_raised_flag_ends_a_slow_call_at_once() {
        let flag = Arc::new(AtomicBool::new(false));
        let network = LiveNetwork::system().unwrap().with_cancel(flag.clone());
        let started = std::time::Instant::now();
        let raiser = {
            let flag = flag.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                flag.store(true, Ordering::Relaxed);
            })
        };
        let result = network.run(
            async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                1
            },
            || 2,
        );
        raiser.join().unwrap();
        assert_eq!(result, 2);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn without_a_flag_the_call_runs_to_the_end() {
        let network = LiveNetwork::system().unwrap();
        assert_eq!(network.run(async { 1 }, || 2), 1);
    }
}
