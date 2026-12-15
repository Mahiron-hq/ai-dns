//! Asks GitHub for the release list, so the window can say that a new version is out.

use aidns_core::probe::{FetchRequest, Network};

const RELEASES: &str = "https://api.github.com/repos/Mahiron-hq/ai-dns/releases?per_page=30";
// A notice for old PowerShell copies; it is not a version of this line.
const LEGACY_NOTICE: &str = "3.1.2";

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

/// The newest release when it is newer than this build.
pub fn newer_release(network: &dyn Network, current: &str) -> Option<String> {
    let result = network
        .fetch(&[FetchRequest {
            url: RELEASES.into(),
            max_bytes: 512 * 1024,
            timeout_ms: 8000,
            allowed_hosts: vec!["api.github.com".into()],
        }])
        .into_iter()
        .next()
        .filter(|r| r.ok)?;
    let releases: serde_json::Value = serde_json::from_slice(&result.content).ok()?;
    releases
        .as_array()?
        .iter()
        .filter(|release| {
            !release
                .get("draft")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
                && !release
                    .get("prerelease")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
        })
        .filter_map(|release| {
            let tag = release.get("tag_name")?.as_str()?;
            let version = tag.strip_prefix('v').unwrap_or(tag);
            if version == LEGACY_NOTICE || !newer(version, current) {
                return None;
            }
            Some((parts(version)?, version))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, version)| version.to_string())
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
            assert_eq!(requests[0].url, RELEASES);
            vec![self.fetches.borrow_mut().pop_front().unwrap_or_default()]
        }
        fn system_resolve(&self, _: &[String]) -> Vec<Result<Vec<std::net::IpAddr>, String>> {
            Vec::new()
        }
        fn dns_intercepted(&self) -> bool {
            false
        }
    }

    fn releases(body: &str) -> FetchResult {
        FetchResult {
            ok: true,
            status: Some(200),
            content: body.as_bytes().to_vec(),
            error: String::new(),
        }
    }

    #[test]
    fn compares_versions() {
        assert!(newer("2.0.1", "2.0.0") && newer("10.0.0", "9.9.9"));
        assert!(!newer("2.0.0", "2.0.0") && !newer("1.9.9", "2.0.0"));
        assert!(!newer("2.1", "2.0.0") && !newer("x.y.z", "2.0.0") && !newer("2.0.0.1", "2.0.0"));
        assert!(newer("2.1.0-beta", "2.0.0"));
    }

    #[test]
    fn reads_the_newest_release_and_ignores_the_bridge() {
        let net = TestNet::default();
        net.fetches.borrow_mut().extend([
            releases(
                r#"[{"tag_name":"v3.1.2"},{"tag_name":"v2.1.0"},{"tag_name":"v2.0.0"},
                    {"tag_name":"v1.0.1"},{"tag_name":"v9.0.0","draft":true},
                    {"tag_name":"v9.1.0","prerelease":true},{"tag_name":"nightly"}]"#,
            ),
            releases(r#"[{"tag_name":"v3.1.2"},{"tag_name":"v2.0.0"},{"tag_name":"v1.0.1"}]"#),
            FetchResult::default(),
        ]);
        assert_eq!(newer_release(&net, "2.0.0"), Some("2.1.0".into()));
        assert_eq!(newer_release(&net, "2.0.0"), None);
        assert_eq!(newer_release(&net, "2.0.0"), None);
        assert!(net.dns(&[]).is_empty() && net.https(&[]).is_empty());
        assert!(net.system_resolve(&[]).is_empty() && !net.dns_intercepted());
    }
}
