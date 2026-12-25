use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use aidns_core::dns::{self as wire, TYPE_A, TYPE_AAAA};
use aidns_core::probe::{DnsQuery, DnsResult, Family, HttpsRequest, ProbeError};
use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

use crate::Config;
use crate::https;

/// None when the system has no randomness: a guessable ID would let anyone forge the answer.
pub(crate) fn random_id() -> Option<u16> {
    let mut bytes = [0u8; 2];
    getrandom::fill(&mut bytes).ok()?;
    Some(u16::from_be_bytes(bytes))
}

fn qtype(family: Family) -> u16 {
    match family {
        Family::V4 => TYPE_A,
        Family::V6 => TYPE_AAAA,
    }
}

fn result_from(response: &wire::Response, rtt: Duration) -> DnsResult {
    let (kind, addresses) = wire::classify(response);
    DnsResult {
        answered: true,
        rcode: Some(response.rcode),
        addresses,
        rtt_ms: Some(rtt.as_secs_f64() * 1000.0),
        error: ProbeError::from_answer(kind),
    }
}

/// Repeats a query over TCP, for answers that did not fit into UDP.
async fn tcp_query(config: &Config, server: IpAddr, name: &str, family: Family) -> DnsResult {
    let started = Instant::now();
    let packet =
        random_id().and_then(|id| Some((id, wire::build_query(name, id, qtype(family)).ok()?)));
    let Some((id, packet)) = packet else {
        return DnsResult {
            error: ProbeError::Malformed,
            ..DnsResult::default()
        };
    };
    let attempt = async {
        let mut stream = TcpStream::connect(SocketAddr::new(server, config.dns_port))
            .await
            .ok()?;
        stream.write_all(&wire::tcp_frame(&packet)).await.ok()?;
        let mut length = [0u8; 2];
        stream.read_exact(&mut length).await.ok()?;
        let mut body = vec![0u8; u16::from_be_bytes(length) as usize];
        stream.read_exact(&mut body).await.ok()?;
        Some(body)
    };
    match timeout(config.dns_timeout * 2, attempt).await {
        Ok(Some(body)) => match wire::parse_response(&body) {
            Ok(r) if wire::matches_query(&r, id, name, qtype(family)) && !r.truncated => {
                result_from(&r, started.elapsed())
            }
            _ => DnsResult {
                answered: true,
                error: ProbeError::Malformed,
                ..DnsResult::default()
            },
        },
        _ => DnsResult {
            error: ProbeError::Timeout,
            ..DnsResult::default()
        },
    }
}

/// Sends every UDP query from one socket. Each attempt uses a fresh transaction id, and replies
/// are matched by source, id and question. The whole batch takes at most attempts x timeout.
async fn udp_batch(config: &Config, queries: &[(usize, &DnsQuery)]) -> Vec<(usize, DnsResult)> {
    let mut results: Vec<(usize, DnsResult)> = queries
        .iter()
        .map(|(i, _)| {
            (
                *i,
                DnsResult {
                    error: ProbeError::Timeout,
                    ..DnsResult::default()
                },
            )
        })
        .collect();
    let Ok(socket) = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await else {
        return results;
    };
    let mut done = vec![false; queries.len()];
    let mut sent_at = vec![Instant::now(); queries.len()];
    let mut truncated: Vec<usize> = Vec::new();
    let mut buffer = vec![0u8; 65535];
    for _ in 0..config.dns_attempts.max(1) {
        let mut pending: HashMap<(IpAddr, u16), usize> = HashMap::new();
        for (slot, (_, q)) in queries.iter().enumerate() {
            if done[slot] {
                continue;
            }
            let packet = random_id()
                .and_then(|id| Some((id, wire::build_query(&q.name, id, qtype(q.family)).ok()?)));
            let Some((id, packet)) = packet else {
                done[slot] = true;
                results[slot].1.error = ProbeError::Malformed;
                continue;
            };
            pending.insert((q.server, id), slot);
            sent_at[slot] = Instant::now();
            let _ = socket
                .send_to(&packet, SocketAddr::new(q.server, config.dns_port))
                .await;
            if pending.len().is_multiple_of(128) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        let deadline = Instant::now() + config.dns_timeout;
        while done.iter().any(|d| !d) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let (length, from) = match timeout(left, socket.recv_from(&mut buffer)).await {
                Ok(Ok(packet)) => packet,
                // Winsock reports ICMP Port Unreachable for a previous datagram
                // on this shared socket. Other servers can still reply.
                #[cfg(windows)]
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
                _ => break,
            };
            if from.port() != config.dns_port {
                continue;
            }
            let Ok(response) = wire::parse_response(&buffer[..length]) else {
                continue;
            };
            let Some(&slot) = pending.get(&(from.ip(), response.id)) else {
                continue;
            };
            let q = queries[slot].1;
            if done[slot] || !wire::matches_query(&response, response.id, &q.name, qtype(q.family))
            {
                continue;
            }
            done[slot] = true;
            if response.truncated {
                truncated.push(slot);
                results[slot].1.answered = true;
                continue;
            }
            results[slot].1 = result_from(&response, sent_at[slot].elapsed());
        }
    }
    for slot in truncated {
        let q = queries[slot].1;
        results[slot].1 = tcp_query(config, q.server, &q.name, q.family).await;
    }
    results
}

/// A DNS-over-HTTPS lookup (RFC 8484, GET) through a template served at the query's server.
async fn doh_query(config: &Config, q: &DnsQuery, template: &str) -> DnsResult {
    let started = Instant::now();
    let Some(rest) = template.strip_prefix("https://") else {
        return DnsResult {
            error: ProbeError::Malformed,
            ..DnsResult::default()
        };
    };
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let Ok(packet) = wire::build_query(&q.name, 0, qtype(q.family)) else {
        return DnsResult {
            error: ProbeError::Malformed,
            ..DnsResult::default()
        };
    };
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(packet);
    let request = HttpsRequest {
        address: q.server,
        host: host.to_string(),
        path: format!(
            "{}{}dns={encoded}",
            if path.is_empty() { "/" } else { path },
            if path.contains('?') { "&" } else { "?" }
        ),
        headers: vec![("Accept".into(), "application/dns-message".into())],
        max_bytes: 65535,
    };
    let (result, body) = https::run_one(config, &request).await;
    if !result.tls_ok || result.status != Some(200) {
        let error = if result.error == ProbeError::None {
            ProbeError::BadResponse
        } else {
            result.error
        };
        return DnsResult {
            answered: result.tls_ok,
            error,
            ..DnsResult::default()
        };
    }
    if !result.complete {
        return DnsResult {
            answered: true,
            error: ProbeError::Incomplete,
            ..DnsResult::default()
        };
    }
    match wire::parse_response(&body) {
        Ok(r) if wire::matches_query(&r, 0, &q.name, qtype(q.family)) => {
            result_from(&r, started.elapsed())
        }
        _ => DnsResult {
            answered: true,
            error: ProbeError::Malformed,
            ..DnsResult::default()
        },
    }
}

pub(crate) async fn run(config: &Config, queries: &[DnsQuery]) -> Vec<DnsResult> {
    let mut results = vec![DnsResult::default(); queries.len()];
    let udp: Vec<(usize, &DnsQuery)> = queries
        .iter()
        .enumerate()
        .filter(|(_, q)| q.doh.is_none() && q.server.is_ipv4())
        .collect();
    for (i, q) in queries.iter().enumerate() {
        if q.doh.is_none() && !q.server.is_ipv4() {
            results[i] = DnsResult {
                error: ProbeError::ConnectFailed,
                ..DnsResult::default()
            };
        }
    }
    let doh_tasks = queries
        .iter()
        .enumerate()
        .filter_map(|(i, q)| q.doh.as_ref().map(|t| (i, q, t.clone())))
        .map(|(i, q, t)| async move { (i, doh_query(config, q, &t).await) });
    let doh = join_all(doh_tasks.collect());
    let (udp_results, doh_results) = tokio::join!(udp_batch(config, &udp), doh);
    for (i, r) in udp_results.into_iter().chain(doh_results) {
        results[i] = r;
    }
    results
}

/// Polls every future until all are done, in place, so they may borrow from the caller.
pub(crate) async fn join_all<F: std::future::Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<Option<std::pin::Pin<Box<F>>>> =
        futures.into_iter().map(|f| Some(Box::pin(f))).collect();
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (slot, entry) in futures.iter_mut().enumerate() {
            if let Some(future) = entry {
                match future.as_mut().poll(cx) {
                    std::task::Poll::Ready(value) => {
                        outputs[slot] = Some(value);
                        *entry = None;
                    }
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    outputs.into_iter().flatten().collect()
}

/// Resolves names through the operating system, the way applications do.
pub(crate) async fn system_resolve(
    names: &[String],
    limit: Duration,
) -> Vec<Result<Vec<IpAddr>, String>> {
    let lookups = names.iter().map(|name| async move {
        match timeout(limit, tokio::net::lookup_host((name.as_str(), 443))).await {
            Ok(Ok(addresses)) => {
                let mut list: Vec<IpAddr> = Vec::new();
                for a in addresses {
                    if !list.contains(&a.ip()) {
                        list.push(a.ip());
                    }
                }
                Ok(list)
            }
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("timed out".to_string()),
        }
    });
    join_all(lookups.collect()).await
}

/// Sends a query to addresses that cannot run a DNS server. Any reply means something on the way
/// answers port 53 itself.
pub(crate) async fn intercepted(config: &Config) -> bool {
    let queries: Vec<DnsQuery> = config
        .interception_targets
        .iter()
        .map(|t| DnsQuery::udp(*t, "example.com"))
        .collect();
    if queries.is_empty() {
        return false;
    }
    let indexed: Vec<(usize, &DnsQuery)> = queries.iter().enumerate().collect();
    let mut quick = config.clone();
    quick.dns_attempts = 1;
    udp_batch(&quick, &indexed)
        .await
        .iter()
        .any(|(_, r)| r.answered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{dns_server, test_config};

    fn q(server: SocketAddr, name: &str) -> DnsQuery {
        DnsQuery::udp(server.ip(), name)
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn udp_reset_from_one_server_does_not_hide_other_replies() {
        let server = dns_server().await;
        let mut config = test_config(server.port());
        config.dns_attempts = 1;
        // Only 127.0.0.1 is listening. The closed port on 127.0.0.2 triggers
        // WSAECONNRESET before the local DNS task gets to send its reply.
        let queries = [
            DnsQuery::udp(Ipv4Addr::new(127, 0, 0, 2).into(), "ok.test"),
            q(server, "ok.test"),
        ];
        let results = run(&config, &queries).await;
        assert_eq!(results[0].error, ProbeError::Timeout);
        assert!(results[1].ok(), "{:?}", results[1]);
    }

    #[test]
    fn udp_answers_retries_and_truncation() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let server = dns_server().await;
            let config = test_config(server.port());
            let queries = vec![
                q(server, "ok.test"),
                q(server, "big.test"),
                q(server, "fail.test"),
                q(server, "silent.test"),
                q(server, "zero.test"),
                q(server, "garbage.test"),
                DnsQuery::udp("::1".parse().unwrap(), "x.test"),
            ];
            let results = run(&config, &queries).await;
            assert_eq!(
                results[0].addresses,
                vec!["8.8.8.8".parse::<IpAddr>().unwrap()]
            );
            assert!(results[0].ok() && results[0].rtt_ms.is_some());
            assert_eq!(
                results[1].addresses,
                vec!["9.9.9.9".parse::<IpAddr>().unwrap()],
                "truncated answers are repeated over TCP"
            );
            assert_eq!(results[2].error, ProbeError::ServerFailure);
            assert_eq!(results[3].error, ProbeError::Timeout);
            assert!(!results[3].answered);
            assert_eq!(results[4].error, ProbeError::Blackholed);
            assert_eq!(results[5].error, ProbeError::Timeout);
            assert_eq!(results[6].error, ProbeError::ConnectFailed);
            let bad = run(&config, &[q(server, "bad..name")]).await;
            assert_eq!(bad[0].error, ProbeError::Malformed);
        });
    }

    #[test]
    fn interception_and_system_resolution() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let server = dns_server().await;
            let mut config = test_config(server.port());
            config.interception_targets = vec![server.ip()];
            assert!(intercepted(&config).await);
            config.interception_targets = vec!["127.0.0.2".parse().unwrap()];
            assert!(!intercepted(&config).await);
            config.interception_targets.clear();
            assert!(!intercepted(&config).await);
            let resolved = system_resolve(
                &["localhost".into(), "nonexistent.invalid".into()],
                Duration::from_secs(5),
            )
            .await;
            assert!(
                resolved[0]
                    .as_ref()
                    .is_ok_and(|a| a.iter().any(IpAddr::is_loopback))
            );
            assert!(resolved[1].is_err());
        });
    }

    #[test]
    fn tcp_fallback_failures() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let config = test_config(1);
            let r = tcp_query(&config, "127.0.0.1".parse().unwrap(), "x.test", Family::V4).await;
            assert_eq!(r.error, ProbeError::Timeout);
            let r = tcp_query(&config, "127.0.0.1".parse().unwrap(), "a..b", Family::V4).await;
            assert_eq!(r.error, ProbeError::Malformed);
            assert_eq!(qtype(Family::V6), TYPE_AAAA);
        });
    }
}
