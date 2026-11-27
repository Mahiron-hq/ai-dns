//! Asks GitHub for the latest release, so the window can say that a new version is out.

use aidns_core::probe::{FetchRequest, Network};

const LATEST: &str = "https://api.github.com/repos/Mahiron-hq/ai-dns/releases/latest";

fn parts(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.split(['-', '+']).next()?;
    let mut numbers = core.split('.').map(|p| p.parse::<u64>().ok());
    let triple = (numbers.next()??, numbers.next()??, numbers.next()??);
    numbers.next().is_none().then_some(triple)
}

/// True when `candidate` is a later release than `current`.
pub fn newer(candidate: &str, current: &str) -> bool {
    matches!((parts(candidate), parts(current)), (Some(a), Some(b)) if a > b)
}

/// The version of the latest release when it is newer than this build.
pub fn newer_release(network: &dyn Network, current: &str) -> Option<String> {
    let result = network
        .fetch(&[FetchRequest {
            url: LATEST.into(),
            max_bytes: 256 * 1024,
            timeout_ms: 8000,
            allowed_hosts: vec!["api.github.com".into()],
        }])
        .into_iter()
        .next()
        .filter(|r| r.ok)?;
    let release: serde_json::Value = serde_json::from_slice(&result.content).ok()?;
    let tag = release.get("tag_name")?.as_str()?;
    let version = tag.strip_prefix('v').unwrap_or(tag);
    newer(version, current).then(|| version.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aidns_core::probe::{DnsQuery, DnsResult, FetchResult, HttpsRequest, HttpsResult};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct TestNet {
        fetches: RefCell<VecDeque<FetchResult>>,
    }

    impl Network for TestNet {
        fn dns(&self, _: &[DnsQuery]) -> Vec<DnsResult> {
            Vec::new()
        }
        fn https(&self, _: &[HttpsRequest]) -> Vec<HttpsResult> {
            Vec::new()
        }
        fn fetch(&self, requests: &[FetchRequest]) -> Vec<FetchResult> {
            assert_eq!(requests[0].url, LATEST);
            vec![self.fetches.borrow_mut().pop_front().unwrap_or_default()]
        }
        fn system_resolve(&self, _: &[String]) -> Vec<Result<Vec<std::net::IpAddr>, String>> {
            Vec::new()
        }
        fn dns_intercepted(&self) -> bool {
            false
        }
    }

    #[test]
    fn compares_versions() {
        assert!(newer("4.0.1", "4.0.0") && newer("10.0.0", "9.9.9"));
        assert!(!newer("4.0.0", "4.0.0") && !newer("3.9.9", "4.0.0"));
        assert!(!newer("4.1", "4.0.0") && !newer("x.y.z", "4.0.0") && !newer("4.0.0.1", "4.0.0"));
        assert!(newer("4.1.0-beta", "4.0.0"));
    }

    #[test]
    fn reads_the_latest_tag() {
        let net = TestNet::default();
        net.fetches.borrow_mut().extend([
            FetchResult {
                ok: true,
                status: Some(200),
                content: br#"{"tag_name":"v4.2.0"}"#.to_vec(),
                error: String::new(),
            },
            FetchResult {
                ok: true,
                status: Some(200),
                content: br#"{"tag_name":"v4.0.0"}"#.to_vec(),
                error: String::new(),
            },
            FetchResult::default(),
        ]);
        assert_eq!(newer_release(&net, "4.0.0"), Some("4.2.0".into()));
        assert_eq!(newer_release(&net, "4.0.0"), None);
        assert_eq!(newer_release(&net, "4.0.0"), None);
        assert!(net.dns(&[]).is_empty() && net.https(&[]).is_empty());
        assert!(net.system_resolve(&[]).is_empty() && !net.dns_intercepted());
    }
}
