//! Assembling the provider catalog: the bundled list, the signed remote list and, if enabled, the
//! DnsSwitch list, each with a cache in the data directory.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{Deps, data_file};
use crate::catalog::{self, CacheState, Catalog, Provider};
use crate::ledger::{decode_bytes, encode_bytes};
use crate::probe::FetchRequest;
use crate::settings::Settings;

pub const FEED_TTL: Duration = Duration::from_secs(6 * 3600);
pub const FEED_MAX_AGE: Duration = Duration::from_secs(14 * 24 * 3600);
pub const FEED_TIMEOUT_MS: u64 = 6000;
pub const ALLOWED_HOSTS: &[&str] = &[
    "raw.githubusercontent.com",
    "cdn.jsdelivr.net",
    "github.com",
    "objects.githubusercontent.com",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// providers.json with a detached Ed25519 signature next to it.
    SignedJson,
    DnsSwitch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feed {
    pub id: &'static str,
    pub format: Format,
    pub urls: &'static [&'static str],
}

pub const OWN_FEED: Feed = Feed {
    id: "aidns",
    format: Format::SignedJson,
    urls: &[
        "https://raw.githubusercontent.com/Mahiron-hq/ai-dns/main/catalog/providers.json",
        "https://cdn.jsdelivr.net/gh/Mahiron-hq/ai-dns@main/catalog/providers.json",
    ],
};

pub const DNSSWITCH_FEED: Feed = Feed {
    id: "dnsswitch",
    format: Format::DnsSwitch,
    urls: &[
        "https://raw.githubusercontent.com/WhIteGh0s1/DnsSwitch/main/presets.txt",
        "https://cdn.jsdelivr.net/gh/WhIteGh0s1/DnsSwitch@main/presets.txt",
    ],
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    Remote,
    Cache,
    StaleCache,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedResult {
    pub id: &'static str,
    pub origin: Origin,
    pub providers: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assembled {
    pub providers: Vec<Provider>,
    pub retired: Vec<std::net::Ipv4Addr>,
    pub feeds: Vec<FeedResult>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    fetched: u64,
    content: String,
    signature: Option<String>,
}

pub struct Options {
    /// Download every feed regardless of the cache age.
    pub refresh: bool,
    /// Use the bundled list and the cache only.
    pub offline: bool,
    /// Keep downloads in memory (a test run writes nothing).
    pub read_only: bool,
    /// Seconds since 1970, for the cache age.
    pub now: u64,
}

fn cache_path(deps: &Deps, feed: &Feed) -> String {
    data_file(deps.platform, &format!("cache/feed-{}.json", feed.id))
}

/// What a signed list must at least be: no older than one already seen, and not expired.
#[derive(Debug, Clone, Copy)]
struct Floor<'a> {
    serial: u64,
    today: &'a str,
}

fn parse_feed(
    deps: &Deps,
    feed: &Feed,
    content: &[u8],
    signature: Option<&str>,
    floor: Floor,
) -> Result<Catalog, String> {
    let parsed = match feed.format {
        Format::SignedJson => {
            catalog::verify_signature_any(content, signature.unwrap_or(""), &deps.catalog_keys)
                .map_err(|e| e.to_string())?;
            let parsed = catalog::parse_catalog(content, feed.id).map_err(|e| e.to_string())?;
            // A signed list stays valid forever, so an old one could be served again.
            if parsed.serial < floor.serial {
                return Err(format!(
                    "serial {} is older than {}",
                    parsed.serial, floor.serial
                ));
            }
            if let Some(expires) = parsed.expires.as_deref().filter(|e| *e < floor.today) {
                return Err(format!("expired on {expires}"));
            }
            Ok(parsed)
        }
        Format::DnsSwitch => catalog::parse_dnsswitch(content, feed.id),
    }
    .map_err(|e| e.to_string())?;
    if parsed.providers.is_empty() {
        Err("no providers".into())
    } else {
        Ok(parsed)
    }
}

fn read_cache(
    deps: &mut Deps,
    feed: &Feed,
    now: u64,
    floor: Floor,
) -> Option<(Catalog, CacheState)> {
    let bytes = deps.platform.read_file(&cache_path(deps, feed)).ok()??;
    let cache: CacheFile = serde_json::from_slice(&bytes).ok()?;
    let age = Duration::from_secs(now.saturating_sub(cache.fetched));
    let state = catalog::cache_state(age, FEED_TTL, FEED_MAX_AGE);
    if state == CacheState::Expired || cache.fetched > now {
        return None;
    }
    let content = decode_bytes(&cache.content)?;
    match parse_feed(deps, feed, &content, cache.signature.as_deref(), floor) {
        Ok(c) => Some((c, state)),
        Err(e) => {
            deps.trace(format!("feed {}: cache rejected: {e}", feed.id));
            None
        }
    }
}

fn fetch_request(url: &str) -> FetchRequest {
    FetchRequest {
        url: url.to_string(),
        max_bytes: catalog::MAX_DOCUMENT,
        timeout_ms: FEED_TIMEOUT_MS,
        allowed_hosts: ALLOWED_HOSTS.iter().map(|h| h.to_string()).collect(),
    }
}

/// Builds the catalog. Throws away nothing it already has: a failed download falls back to a
/// usable cache, and a document that does not parse or verify never replaces it.
pub fn assemble(
    deps: &mut Deps,
    settings: &Settings,
    options: &Options,
) -> Result<Assembled, String> {
    let bundled =
        catalog::parse_catalog(deps.bundled_catalog, "bundled").map_err(|e| e.to_string())?;
    let bundled_serial = bundled.serial;
    let mut lists = vec![bundled.providers];
    let mut retired = bundled.retired;
    let mut results = Vec::new();
    let mut feeds = vec![OWN_FEED];
    if settings.use_dns_switch {
        feeds.push(DNSSWITCH_FEED);
    }
    for feed in &feeds {
        let today = catalog::date_of(options.now);
        let floor = Floor {
            serial: bundled_serial,
            today: &today,
        };
        let cached = read_cache(deps, feed, options.now, floor);
        let floor = Floor {
            serial: cached
                .as_ref()
                .map_or(floor.serial, |(c, _)| c.serial.max(floor.serial)),
            ..floor
        };
        let fresh = matches!(cached, Some((_, CacheState::Fresh)));
        let mut parsed: Option<(Catalog, Origin)> = cached
            .as_ref()
            .filter(|_| fresh && !options.refresh)
            .map(|(c, _)| (c.clone(), Origin::Cache));
        if parsed.is_none() && !options.offline {
            let mut requests = Vec::new();
            for url in feed.urls {
                requests.push(fetch_request(url));
                if feed.format == Format::SignedJson {
                    requests.push(fetch_request(&format!("{url}.sig")));
                }
            }
            let fetched = deps.network.fetch(&requests);
            let step = if feed.format == Format::SignedJson {
                2
            } else {
                1
            };
            for (i, url) in feed.urls.iter().enumerate() {
                let Some(body) = fetched.get(i * step).filter(|r| r.ok) else {
                    let error = fetched
                        .get(i * step)
                        .map(|r| r.error.clone())
                        .unwrap_or_default();
                    deps.trace(format!("feed {}: {url}: {error}", feed.id));
                    continue;
                };
                let signature = if step == 2 {
                    fetched
                        .get(i * 2 + 1)
                        .filter(|r| r.ok)
                        .map(|r| String::from_utf8_lossy(&r.content).into_owned())
                } else {
                    None
                };
                match parse_feed(deps, feed, &body.content, signature.as_deref(), floor) {
                    Ok(c) => {
                        if !options.read_only {
                            let cache = CacheFile {
                                fetched: options.now,
                                content: encode_bytes(&body.content),
                                signature: signature.clone(),
                            };
                            let path = cache_path(deps, feed);
                            if let Ok(bytes) = serde_json::to_vec(&cache)
                                && let Err(e) = deps.platform.write_file(&path, &bytes)
                            {
                                deps.trace(format!("feed {}: cache not written: {e}", feed.id));
                            }
                        }
                        parsed = Some((c, Origin::Remote));
                        break;
                    }
                    Err(e) => deps.trace(format!("feed {}: {url} rejected: {e}", feed.id)),
                }
            }
        }
        if parsed.is_none() {
            parsed = cached.map(|(c, state)| {
                (
                    c,
                    if state == CacheState::Fresh {
                        Origin::Cache
                    } else {
                        Origin::StaleCache
                    },
                )
            });
        }
        match parsed {
            Some((c, origin)) => {
                results.push(FeedResult {
                    id: feed.id,
                    origin,
                    providers: c.providers.len(),
                });
                for issue in &c.issues {
                    deps.trace(format!("feed {}: {issue}", feed.id));
                }
                retired.extend(c.retired);
                lists.push(c.providers);
            }
            None => results.push(FeedResult {
                id: feed.id,
                origin: Origin::Unavailable,
                providers: 0,
            }),
        }
    }
    if !settings.custom_resolvers.is_empty() {
        let mut issues = Vec::new();
        let own: Vec<String> = settings
            .custom_resolvers
            .iter()
            .map(|a| a.to_string())
            .collect();
        if let Some(p) =
            catalog::provider_entry("custom", "Custom", &[], &own, &[], "settings", &mut issues)
        {
            lists.push(vec![p]);
        }
    }
    retired.sort();
    retired.dedup();
    Ok(Assembled {
        providers: catalog::merge(&lists),
        retired,
        feeds: results,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::flow::tests_support::{KEY_SEED, TestNet, deps_with, sign};
    use crate::platform::fake::{FakePlatform, State};
    use crate::probe::FetchResult;

    pub const BUNDLED: &[u8] = br#"{"schemaVersion":1,"providers":[{"id":"alpha","name":"Alpha","ipv4":["8.8.1.1"],"hosts":["dns.alpha.example"]}],"retiredIpv4":["8.8.9.9"]}"#;
    const REMOTE: &[u8] = br#"{"schemaVersion":1,"providers":[{"id":"beta","name":"Beta","ipv4":["8.8.2.2"]},{"id":"x","ipv4":["10.0.0.1"]}],"retiredIpv4":["8.8.9.8"]}"#;

    fn ok(content: &[u8]) -> FetchResult {
        FetchResult {
            ok: true,
            status: Some(200),
            content: content.to_vec(),
            error: String::new(),
        }
    }

    fn options(refresh: bool, offline: bool, read_only: bool, now: u64) -> Options {
        Options {
            refresh,
            offline,
            read_only,
            now,
        }
    }

    #[test]
    fn downloads_verifies_and_caches() {
        let platform = FakePlatform::windows(State::default());
        let net = TestNet::default();
        net.fetches.borrow_mut().extend([
            ok(REMOTE),
            ok(sign(REMOTE).as_bytes()),
            ok(b"unused"),
            ok(b"unused"),
        ]);
        let mut settings = Settings::default();
        settings.custom_resolvers = vec!["8.8.3.3".parse().unwrap()];
        let assembled = deps_with(&platform, &net, |d| {
            assemble(d, &settings, &options(false, false, false, 1000))
        })
        .unwrap();
        let ids: Vec<&str> = assembled.providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["alpha", "beta", "custom"]);
        assert_eq!(assembled.retired.len(), 2);
        assert_eq!(
            assembled.feeds,
            vec![FeedResult {
                id: "aidns",
                origin: Origin::Remote,
                providers: 1
            }]
        );
        assert!(
            platform
                .state
                .borrow()
                .files
                .keys()
                .any(|k| k.contains("feed-aidns"))
        );

        // A fresh cache is used without a download.
        let again = deps_with(&platform, &TestNet::default(), |d| {
            assemble(d, &Settings::default(), &options(false, false, false, 2000))
        })
        .unwrap();
        assert_eq!(again.feeds[0].origin, Origin::Cache);
        // A stale cache is used when the download fails, an expired one is not.
        let stale = deps_with(&platform, &TestNet::default(), |d| {
            assemble(
                d,
                &Settings::default(),
                &options(false, false, false, 1000 + 7 * 3600),
            )
        })
        .unwrap();
        assert_eq!(stale.feeds[0].origin, Origin::StaleCache);
        let expired = deps_with(&platform, &TestNet::default(), |d| {
            assemble(
                d,
                &Settings::default(),
                &options(false, true, false, 1000 + 15 * 86400),
            )
        })
        .unwrap();
        assert_eq!(expired.feeds[0].origin, Origin::Unavailable);
        let future = deps_with(&platform, &TestNet::default(), |d| {
            assemble(d, &Settings::default(), &options(false, true, false, 10))
        })
        .unwrap();
        assert_eq!(future.feeds[0].origin, Origin::Unavailable);
    }

    #[test]
    fn older_or_expired_lists_are_refused() {
        let doc = |serial: u64, expires: &str| {
            format!(
                r#"{{"schemaVersion":1,"serial":{serial},"expires":"{expires}","providers":[{{"id":"beta","name":"Beta","ipv4":["8.8.2.2"]}}]}}"#
            )
        };
        let platform = FakePlatform::windows(State::default());
        let fetch = |content: &str, now: u64| {
            let net = TestNet::default();
            net.fetches.borrow_mut().extend([
                ok(content.as_bytes()),
                ok(sign(content.as_bytes()).as_bytes()),
            ]);
            deps_with(&platform, &net, |d| {
                assemble(d, &Settings::default(), &options(true, false, false, now))
            })
            .unwrap()
            .feeds[0]
                .origin
        };
        // 2027-01-01 is day 20819.
        let day = 20_819 * 86_400;
        assert_eq!(catalog::date_of(day), "2027-01-01");
        assert_eq!(catalog::date_of(0), "1970-01-01");
        assert_eq!(catalog::date_of(19_782 * 86_400 + 86_399), "2024-02-29");
        assert_eq!(catalog::date_of(47_541 * 86_400), "2100-03-01");
        assert_eq!(fetch(&doc(5, "2027-03-01"), day), Origin::Remote);
        // The cached serial 5 is the floor now: 4 falls back to the cache.
        assert_eq!(fetch(&doc(4, "2027-03-01"), day), Origin::Cache);
        assert_eq!(fetch(&doc(6, "2027-03-01"), day), Origin::Remote);
        assert_eq!(fetch(&doc(7, "2026-12-31"), day), Origin::Cache);
    }

    #[test]
    fn rejects_unsigned_or_broken_feeds_and_keeps_the_cache() {
        let platform = FakePlatform::windows(State::default());
        let good = TestNet::default();
        good.fetches
            .borrow_mut()
            .extend([ok(REMOTE), ok(sign(REMOTE).as_bytes())]);
        deps_with(&platform, &good, |d| {
            assemble(d, &Settings::default(), &options(false, false, false, 100))
        })
        .unwrap();

        let tampered = TestNet::default();
        tampered.fetches.borrow_mut().extend([
            ok(br#"{"schemaVersion":1,"providers":[{"id":"evil","ipv4":["6.6.6.6"]}]}"#),
            ok(sign(REMOTE).as_bytes()),
            FetchResult {
                error: "timeout".into(),
                ..FetchResult::default()
            },
            FetchResult::default(),
        ]);
        let result = deps_with(&platform, &tampered, |d| {
            assemble(d, &Settings::default(), &options(true, false, false, 200))
        })
        .unwrap();
        assert!(result.providers.iter().all(|p| p.id != "evil"));
        assert_eq!(result.feeds[0].origin, Origin::Cache);
        assert!(
            platform
                .state
                .borrow()
                .calls
                .iter()
                .filter(|c| *c == "write_file")
                .count()
                == 1
        );

        let read_only = FakePlatform::windows(State::default());
        let net = TestNet::default();
        net.fetches
            .borrow_mut()
            .extend([ok(REMOTE), ok(sign(REMOTE).as_bytes())]);
        let r = deps_with(&read_only, &net, |d| {
            assemble(d, &Settings::default(), &options(false, false, true, 100))
        })
        .unwrap();
        assert_eq!(r.feeds[0].origin, Origin::Remote);
        assert!(read_only.state.borrow().files.is_empty());
        let _ = KEY_SEED;
    }

    #[test]
    fn dnsswitch_and_bad_bundles() {
        let platform = FakePlatform::windows(State::default());
        let net = TestNet::default();
        net.fetches.borrow_mut().extend([
            FetchResult::default(),
            FetchResult::default(),
            FetchResult::default(),
            FetchResult::default(),
            ok(b"broken"),
            ok(b"Comss | Comss | d | 83.220.169.155 | https://dns.comss.one/dns-query"),
        ]);
        let mut settings = Settings::default();
        settings.use_dns_switch = true;
        let r = deps_with(&platform, &net, |d| {
            assemble(d, &settings, &options(false, false, false, 100))
        })
        .unwrap();
        assert_eq!(
            r.feeds.iter().map(|f| f.origin).collect::<Vec<_>>(),
            vec![Origin::Unavailable, Origin::Remote]
        );
        assert!(r.providers.iter().any(|p| p.id == "dnsswitch-comss"));
        platform
            .state
            .borrow_mut()
            .files
            .insert(cache_path_for(&platform, "aidns"), b"not json".to_vec());
        let bad = crate::flow::tests_support::deps_with_bundle(
            &platform,
            &TestNet::default(),
            b"[]",
            |d| assemble(d, &Settings::default(), &options(false, true, true, 100)),
        );
        assert!(bad.is_err());
    }

    fn cache_path_for(p: &FakePlatform, id: &str) -> String {
        data_file(p, &format!("cache/feed-{id}.json"))
    }

    #[test]
    fn bad_caches_are_ignored_and_write_errors_tolerated() {
        let platform = FakePlatform::windows(State::default());
        let path = cache_path_for(&platform, "aidns");
        let cache = CacheFile {
            fetched: 100,
            content: encode_bytes(
                br#"{"schemaVersion":1,"providers":[{"id":"evil","ipv4":["6.6.6.6"]}]}"#,
            ),
            signature: Some(sign(REMOTE)),
        };
        platform
            .state
            .borrow_mut()
            .files
            .insert(path.clone(), serde_json::to_vec(&cache).unwrap());
        let result = deps_with(&platform, &TestNet::default(), |d| {
            assemble(d, &Settings::default(), &options(false, true, false, 200))
        })
        .unwrap();
        assert_eq!(result.feeds[0].origin, Origin::Unavailable);

        platform.state.borrow_mut().write_budget = Some((path, 0));
        let net = TestNet::default();
        net.fetches
            .borrow_mut()
            .extend([ok(REMOTE), ok(sign(REMOTE).as_bytes())]);
        let result = deps_with(&platform, &net, |d| {
            assemble(d, &Settings::default(), &options(true, false, false, 300))
        })
        .unwrap();
        assert_eq!(result.feeds[0].origin, Origin::Remote);
    }
}
