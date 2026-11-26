use std::time::Duration;

use aidns_core::net;
use aidns_core::probe::{FetchRequest, FetchResult, HttpsRequest};

use crate::Config;
use crate::dns::join_all;
use crate::https::run_one;

const MAX_REDIRECTS: usize = 3;

/// Splits "https://host/path" into host and path; anything else is refused.
pub(crate) fn split_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if host.is_empty() || host.contains(['@', ':']) {
        return None;
    }
    Some((host.to_ascii_lowercase(), path.to_string()))
}

fn allowed(host: &str, request: &FetchRequest) -> bool {
    request
        .allowed_hosts
        .iter()
        .any(|h| h.eq_ignore_ascii_case(host))
}

/// Downloads one document from an allowed host, following up to three redirects that stay on
/// allowed hosts. The whole download, redirects included, is bounded by the request's timeout.
pub(crate) async fn fetch_one(config: &Config, request: &FetchRequest) -> FetchResult {
    let deadline = Duration::from_millis(request.timeout_ms);
    match tokio::time::timeout(deadline, fetch_inner(config, request)).await {
        Ok(result) => result,
        Err(_) => FetchResult {
            error: "timed out".into(),
            ..FetchResult::default()
        },
    }
}

async fn fetch_inner(config: &Config, request: &FetchRequest) -> FetchResult {
    let mut url = request.url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let Some((host, path)) = split_url(&url) else {
            return FetchResult {
                error: format!("not an https URL: {url}"),
                ..FetchResult::default()
            };
        };
        if !allowed(&host, request) {
            return FetchResult {
                error: format!("host not allowed: {host}"),
                ..FetchResult::default()
            };
        }
        let mut addresses: Vec<std::net::IpAddr> =
            match tokio::net::lookup_host((host.as_str(), config.https_port)).await {
                Ok(list) => list
                    .map(|a| a.ip())
                    .filter(|a| config.allow_private || net::is_public(*a))
                    .collect(),
                Err(e) => {
                    return FetchResult {
                        error: format!("{host}: {e}"),
                        ..FetchResult::default()
                    };
                }
            };
        addresses.sort_by_key(|a| a.is_ipv6());
        addresses.dedup();
        if addresses.is_empty() {
            return FetchResult {
                error: format!("{host}: no public address"),
                ..FetchResult::default()
            };
        }
        let mut attempt = None;
        for address in addresses {
            let probe = HttpsRequest {
                address,
                host: host.clone(),
                path: path.clone(),
                headers: vec![],
                max_bytes: request.max_bytes + 1,
            };
            let (result, body) = run_one(config, &probe).await;
            let connected = result.tcp_ok;
            attempt = Some((result, body));
            if connected {
                break;
            }
        }
        let Some((result, body)) = attempt else {
            return FetchResult::default();
        };
        if !result.tls_ok || result.status.is_none() {
            return FetchResult {
                error: format!("{:?} {}", result.error, result.detail)
                    .trim()
                    .to_string(),
                ..FetchResult::default()
            };
        }
        let status = result.status.unwrap_or(0);
        if (300..400).contains(&status) {
            let Some(location) = result.header("location") else {
                return FetchResult {
                    status: Some(status),
                    error: "redirect without location".into(),
                    ..FetchResult::default()
                };
            };
            url = if location.starts_with('/') {
                format!("https://{host}{location}")
            } else {
                location.to_string()
            };
            continue;
        }
        if status != 200 {
            return FetchResult {
                status: Some(status),
                error: format!("HTTP {status}"),
                ..FetchResult::default()
            };
        }
        if body.len() > request.max_bytes {
            return FetchResult {
                status: Some(status),
                error: "response too large".into(),
                ..FetchResult::default()
            };
        }
        if !result.complete {
            return FetchResult {
                status: Some(status),
                error: "incomplete response".into(),
                ..FetchResult::default()
            };
        }
        return FetchResult {
            ok: true,
            status: Some(status),
            content: body,
            error: String::new(),
        };
    }
    FetchResult {
        error: "too many redirects".into(),
        ..FetchResult::default()
    }
}

pub(crate) async fn run_all(config: &Config, requests: &[FetchRequest]) -> Vec<FetchResult> {
    join_all(requests.iter().map(|r| fetch_one(config, r)).collect()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{https_server, test_config_tls};

    fn request(port: u16, path: &str, allowed: &[&str]) -> FetchRequest {
        let _ = port;
        FetchRequest {
            url: format!("https://localhost{path}"),
            max_bytes: 500,
            timeout_ms: 3000,
            allowed_hosts: allowed.iter().map(|h| h.to_string()).collect(),
        }
    }

    #[test]
    fn urls() {
        assert_eq!(
            split_url("https://Raw.Example.com/a/b"),
            Some(("raw.example.com".into(), "/a/b".into()))
        );
        assert_eq!(
            split_url("https://example.com"),
            Some(("example.com".into(), "/".into()))
        );
        for bad in [
            "http://example.com/",
            "https:///x",
            "https://user@example.com/",
            "https://example.com:8443/",
        ] {
            assert_eq!(split_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn downloads_follow_allowed_redirects_only() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (server, ca) = https_server().await;
            let config = test_config_tls(server.port(), ca);
            let results = run_all(
                &config,
                &[
                    request(server.port(), "/ok", &["localhost"]),
                    request(server.port(), "/redirect-local", &["localhost"]),
                    request(server.port(), "/redirect-away", &["localhost"]),
                    request(server.port(), "/redirect-loop", &["localhost"]),
                    request(server.port(), "/missing", &["localhost"]),
                    request(server.port(), "/big", &["localhost"]),
                    request(server.port(), "/ok", &["example.com"]),
                    request(server.port(), "/redirect-empty", &["localhost"]),
                    request(server.port(), "/short", &["localhost"]),
                ],
            )
            .await;
            assert!(
                results[0].ok && results[0].content == b"loc=DE\n",
                "{:?}",
                results[0]
            );
            assert!(results[1].ok, "{:?}", results[1]);
            assert!(
                results[2].error.starts_with("host not allowed"),
                "{:?}",
                results[2]
            );
            assert_eq!(results[3].error, "too many redirects");
            assert_eq!(results[4].error, "HTTP 404");
            assert_eq!(results[5].error, "response too large");
            assert!(results[6].error.starts_with("host not allowed"));
            assert_eq!(results[7].error, "redirect without location");
            assert_eq!(results[8].error, "incomplete response");
            let unreachable = FetchRequest {
                url: "https://nonexistent.invalid/x".into(),
                max_bytes: 10,
                timeout_ms: 3000,
                allowed_hosts: vec!["nonexistent.invalid".into()],
            };
            assert!(!fetch_one(&config, &unreachable).await.ok);
            let ftp = FetchRequest {
                url: "ftp://x/y".into(),
                max_bytes: 10,
                timeout_ms: 100,
                allowed_hosts: vec![],
            };
            assert!(
                fetch_one(&config, &ftp)
                    .await
                    .error
                    .starts_with("not an https URL")
            );
            let slow = FetchRequest {
                url: "https://localhost/slow".into(),
                max_bytes: 10_000,
                timeout_ms: 200,
                allowed_hosts: vec!["localhost".into()],
            };
            assert_eq!(fetch_one(&config, &slow).await.error, "timed out");
            let mut closed = config.clone();
            closed.https_port = 1;
            assert!(
                !fetch_one(&closed, &request(1, "/ok", &["localhost"]))
                    .await
                    .ok
            );
        });
    }
}
