//! Provider catalog: the bundled and remote lists, their validation, signature and merging.

use std::collections::{BTreeSet, HashMap};
use std::net::Ipv4Addr;
use std::time::Duration;

use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{domain, net};

pub const MAX_PROVIDERS: usize = 512;
pub const MAX_RETIRED: usize = 1024;
pub const MAX_ADDRESSES: usize = 32;
pub const MAX_DOH: usize = 8;
pub const MAX_NAME: usize = 40;
pub const MAX_DOCUMENT: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub hosts: Vec<String>,
    pub ipv4: Vec<Ipv4Addr>,
    pub doh: Vec<String>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Catalog {
    pub providers: Vec<Provider>,
    /// Addresses earlier releases could have applied: recognised during rollback, never tested.
    pub retired: Vec<Ipv4Addr>,
    /// The "updated" date of the document, YYYY-MM-DD.
    pub updated: Option<String>,
    /// Grows with every signed release; 0 when the document has none.
    pub serial: u64,
    /// The last day the document may be trusted, YYYY-MM-DD.
    pub expires: Option<String>,
    /// Entries or fields that were dropped, for the log.
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    #[error("the document is larger than {MAX_DOCUMENT} bytes")]
    TooLarge,
    #[error("the document is not valid JSON: {0}")]
    Json(String),
    #[error("unsupported schemaVersion {0}")]
    Version(String),
    #[error("the signature is missing or does not match")]
    Signature,
}

pub fn is_provider_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 32
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Removes control and formatting characters (including bidirectional overrides), collapses
/// whitespace and truncates, so remote text is safe to print.
pub fn safe_text(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !matches!(*c as u32, 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2069 | 0xFEFF))
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .chars()
        .take(max_chars)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// Normalizes a DoH template to https://host/path, dropping an RFC 8484 "{?dns}" suffix.
pub fn normalize_doh(template: &str) -> Option<String> {
    let value = template.trim();
    let value = value.strip_suffix("{?dns}").unwrap_or(value);
    let rest = value.strip_prefix("https://")?;
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    let host = host.to_ascii_lowercase();
    if !domain::is_hostname(&host)
        || path
            .chars()
            .any(|c| c.is_whitespace() || "?#{}".contains(c))
    {
        return None;
    }
    Some(format!("https://{host}{path}"))
}

pub fn doh_host(template: &str) -> Option<&str> {
    template.strip_prefix("https://")?.split('/').next()
}

fn push_unique<T: PartialEq>(list: &mut Vec<T>, item: T, limit: usize) {
    if list.len() < limit && !list.contains(&item) {
        list.push(item);
    }
}

/// Builds a validated entry; invalid addresses, hosts and templates are dropped and reported.
/// An entry with nothing left to test yields None.
pub fn provider_entry(
    id: &str,
    name: &str,
    hosts: &[String],
    ipv4: &[String],
    doh: &[String],
    source: &str,
    issues: &mut Vec<String>,
) -> Option<Provider> {
    let mut templates = Vec::new();
    for t in doh {
        match normalize_doh(t) {
            Some(n) => push_unique(&mut templates, n, MAX_DOH),
            None => issues.push(format!("{id}: DoH template dropped: {}", safe_text(t, 80))),
        }
    }
    let mut names = Vec::new();
    for h in hosts
        .iter()
        .map(String::as_str)
        .chain(templates.iter().filter_map(|t| doh_host(t)))
    {
        let h = h.trim().trim_end_matches('.').to_ascii_lowercase();
        if domain::is_hostname(&h) {
            push_unique(&mut names, h, MAX_ADDRESSES);
        } else {
            issues.push(format!("{id}: host dropped: {}", safe_text(&h, 80)));
        }
    }
    let mut addresses = Vec::new();
    for a in ipv4 {
        match net::parse_public_v4(a) {
            Some(ip) => push_unique(&mut addresses, ip, MAX_ADDRESSES),
            None => issues.push(format!("{id}: address dropped: {}", safe_text(a, 40))),
        }
    }
    if addresses.is_empty() && names.is_empty() {
        issues.push(format!("{id}: nothing left to test"));
        return None;
    }
    let mut label = safe_text(name, MAX_NAME);
    if label.is_empty() {
        label = id.to_string();
    }
    Some(Provider {
        id: id.to_string(),
        name: label,
        hosts: names,
        ipv4: addresses,
        doh: templates,
        source: source.to_string(),
    })
}

fn strings(value: Option<&serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// Parses a catalog in the providers.json format (schemaVersion 1).
pub fn parse_catalog(document: &[u8], source: &str) -> Result<Catalog, CatalogError> {
    if document.len() > MAX_DOCUMENT {
        return Err(CatalogError::TooLarge);
    }
    let text = std::str::from_utf8(document).map_err(|e| CatalogError::Json(e.to_string()))?;
    let root: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| CatalogError::Json(e.to_string()))?;
    let object = root
        .as_object()
        .ok_or_else(|| CatalogError::Json("the root is not an object".into()))?;
    match object.get("schemaVersion") {
        Some(v) if v.as_u64() == Some(1) => {}
        other => {
            return Err(CatalogError::Version(
                other
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "missing".into()),
            ));
        }
    }
    let mut catalog = Catalog {
        updated: object
            .get("updated")
            .and_then(|v| v.as_str())
            .filter(|d| is_date(d))
            .map(str::to_string),
        serial: object.get("serial").and_then(|v| v.as_u64()).unwrap_or(0),
        expires: object
            .get("expires")
            .and_then(|v| v.as_str())
            .filter(|d| is_date(d))
            .map(str::to_string),
        ..Catalog::default()
    };
    let entries = object
        .get("providers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if entries.len() > MAX_PROVIDERS {
        catalog.issues.push(format!(
            "{} providers, only the first {MAX_PROVIDERS} are used",
            entries.len()
        ));
    }
    let mut seen = BTreeSet::new();
    for entry in entries.iter().take(MAX_PROVIDERS) {
        let id = entry.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if !is_provider_id(id) || !seen.insert(id.to_string()) {
            catalog.issues.push(format!(
                "provider dropped: invalid or repeated id {}",
                safe_text(id, 40)
            ));
            continue;
        }
        let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or(id);
        if let Some(p) = provider_entry(
            id,
            name,
            &strings(entry.get("hosts")),
            &strings(entry.get("ipv4")),
            &strings(entry.get("doh")),
            source,
            &mut catalog.issues,
        ) {
            catalog.providers.push(p);
        }
    }
    for address in strings(object.get("retiredIpv4")).iter().take(MAX_RETIRED) {
        match net::parse_public_v4(address) {
            Some(ip) => push_unique(&mut catalog.retired, ip, MAX_RETIRED),
            None => catalog.issues.push(format!(
                "retired address dropped: {}",
                safe_text(address, 40)
            )),
        }
    }
    Ok(catalog)
}

/// The UTC day of a Unix time, YYYY-MM-DD.
pub fn date_of(unix: u64) -> String {
    // Days to a civil date, after Howard Hinnant's algorithm.
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn is_date(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// Parses the DnsSwitch presets format: "id | name | description | ip1, ip2 | DoH template".
pub fn parse_dnsswitch(document: &[u8], source: &str) -> Result<Catalog, CatalogError> {
    if document.len() > MAX_DOCUMENT {
        return Err(CatalogError::TooLarge);
    }
    let text = String::from_utf8_lossy(document);
    let mut catalog = Catalog::default();
    for line in text.lines() {
        if catalog.providers.len() >= MAX_PROVIDERS {
            break;
        }
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split('|').map(str::trim).collect();
        if parts.len() < 4 {
            catalog
                .issues
                .push(format!("line dropped: {}", safe_text(line, 60)));
            continue;
        }
        let slug: String = parts[0]
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
            .collect();
        if slug.is_empty() {
            continue;
        }
        let mut id = format!("dnsswitch-{slug}");
        id.truncate(32);
        let id = id.trim_end_matches('-').to_string();
        let addresses: Vec<String> = parts[3]
            .split([',', ';', ' '])
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let doh: Vec<String> = parts
            .get(4)
            .map(|t| vec![t.to_string()])
            .unwrap_or_default();
        if let Some(p) = provider_entry(
            &id,
            parts[1],
            &[],
            &addresses,
            &doh,
            source,
            &mut catalog.issues,
        ) {
            catalog.providers.push(p);
        }
    }
    Ok(catalog)
}

/// Merges provider lists in priority order. Entries that share an id, address, host or DoH
/// template, directly or through other entries, become one provider named after the first, so an
/// address always belongs to exactly one provider.
pub fn merge(lists: &[Vec<Provider>]) -> Vec<Provider> {
    let all: Vec<&Provider> = lists.iter().flatten().collect();
    let mut parent: Vec<usize> = (0..all.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut owner: HashMap<String, usize> = HashMap::new();
    for (i, p) in all.iter().enumerate() {
        let keys = std::iter::once(format!("id:{}", p.id))
            .chain(p.ipv4.iter().map(|a| format!("ip:{a}")))
            .chain(p.hosts.iter().map(|h| format!("host:{h}")))
            .chain(p.doh.iter().map(|d| format!("doh:{d}")));
        for key in keys {
            match owner.get(&key) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    // The earlier entry stays the root, so the group keeps the highest-priority name.
                    if a != b {
                        let (low, high) = if a < b { (a, b) } else { (b, a) };
                        parent[high] = low;
                    }
                }
                None => {
                    owner.insert(key, i);
                }
            }
        }
    }
    let mut groups: Vec<(usize, Provider)> = Vec::new();
    for (i, p) in all.iter().enumerate() {
        let root = find(&mut parent, i);
        match groups.iter().position(|(r, _)| *r == root) {
            Some(index) => {
                let merged = &mut groups[index].1;
                for a in &p.ipv4 {
                    push_unique(&mut merged.ipv4, *a, MAX_ADDRESSES * 4);
                }
                for h in &p.hosts {
                    push_unique(&mut merged.hosts, h.clone(), MAX_ADDRESSES);
                }
                for d in &p.doh {
                    push_unique(&mut merged.doh, d.clone(), MAX_DOH);
                }
            }
            None if groups.len() < MAX_PROVIDERS => groups.push((root, (*p).clone())),
            None => {}
        }
    }
    groups.into_iter().map(|(_, p)| p).collect()
}

/// Checks a detached Ed25519 signature (base64) of a document.
pub fn verify_signature(
    document: &[u8],
    signature_b64: &str,
    public_key: &[u8; 32],
) -> Result<(), CatalogError> {
    let key = VerifyingKey::from_bytes(public_key).map_err(|_| CatalogError::Signature)?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(signature_b64.trim())
        .map_err(|_| CatalogError::Signature)?;
    let bytes: [u8; 64] = raw.try_into().map_err(|_| CatalogError::Signature)?;
    key.verify_strict(document, &Signature::from_bytes(&bytes))
        .map_err(|_| CatalogError::Signature)
}

/// Reads Ed25519 public keys written in base64, one per line; wrong lines are skipped.
pub fn public_keys(text: &str) -> Vec<[u8; 32]> {
    text.lines()
        .filter_map(|line| {
            base64::engine::general_purpose::STANDARD
                .decode(line.trim())
                .ok()?
                .try_into()
                .ok()
        })
        .collect()
}

/// Checks a signature against several keys: any one of them is enough.
pub fn verify_signature_any(
    document: &[u8],
    signature_b64: &str,
    public_keys: &[[u8; 32]],
) -> Result<(), CatalogError> {
    if public_keys
        .iter()
        .any(|key| verify_signature(document, signature_b64, key).is_ok())
    {
        Ok(())
    } else {
        Err(CatalogError::Signature)
    }
}

/// Whether a cached feed may be used and whether it should be downloaded again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheState {
    Fresh,
    /// Older than the refresh interval but still usable when a download fails.
    Stale,
    /// Too old to trust: ignored.
    Expired,
}

pub fn cache_state(age: Duration, ttl: Duration, max_age: Duration) -> CacheState {
    if age < ttl {
        CacheState::Fresh
    } else if age < max_age {
        CacheState::Stale
    } else {
        CacheState::Expired
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| i.to_string()).collect()
    }

    fn provider(id: &str, ips: &[&str], hosts: &[&str]) -> Provider {
        Provider {
            id: id.into(),
            name: id.to_uppercase(),
            hosts: s(hosts),
            ipv4: ips.iter().map(|i| i.parse().unwrap()).collect(),
            doh: Vec::new(),
            source: "test".into(),
        }
    }

    #[test]
    fn ids_and_text() {
        assert!(is_provider_id("geohide-eu"));
        assert!(
            !is_provider_id("-x")
                && !is_provider_id("")
                && !is_provider_id("A")
                && !is_provider_id(&"a".repeat(33))
        );
        assert_eq!(safe_text("  a\u{202E}b\n\tc\u{0007}  ", 10), "ab c");
        assert_eq!(safe_text("abcdef", 3), "abc");
    }

    #[test]
    fn doh_templates() {
        assert_eq!(
            normalize_doh("https://DNS.Example.com/dns-query{?dns}").as_deref(),
            Some("https://dns.example.com/dns-query")
        );
        for bad in [
            "http://a.com/q",
            "https://a.com",
            "https://a.com/q?x",
            "https://bad host/q",
            "https://1.2.3.4/q",
        ] {
            assert_eq!(normalize_doh(bad), None, "{bad}");
        }
        assert_eq!(doh_host("https://a.com/x"), Some("a.com"));
        assert_eq!(doh_host("ftp://a"), None);
    }

    #[test]
    fn parses_the_bundled_format() {
        let doc = br#"{ "schemaVersion": 1, "updated": "2026-11-20",
            "providers": [
              { "id": "one", "name": "One\u202e", "hosts": ["Dns.One.Example."], "ipv4": ["8.8.4.4", "10.0.0.1", "8.8.4.4"], "doh": ["https://dns.one.example/q", "http://x/y"] },
              { "id": "one", "name": "Again", "ipv4": ["1.1.1.1"] },
              { "id": "Bad", "ipv4": ["1.1.1.1"] },
              { "id": "empty", "ipv4": ["192.168.0.1"] },
              { "id": "noname", "name": "", "ipv4": ["9.9.9.9"] }
            ],
            "retiredIpv4": ["77.88.8.1", "127.0.0.1"] }"#;
        let c = parse_catalog(doc, "bundled").unwrap();
        assert_eq!(c.updated.as_deref(), Some("2026-11-20"));
        assert_eq!(c.providers.len(), 2);
        assert_eq!(c.providers[0].name, "One");
        assert_eq!(c.providers[0].hosts, s(&["dns.one.example"]));
        assert_eq!(c.providers[0].ipv4.len(), 1);
        assert_eq!(c.providers[1].name, "noname");
        assert_eq!(c.retired.len(), 1);
        assert!(c.issues.len() >= 6);
    }

    #[test]
    fn rejects_bad_documents() {
        assert!(matches!(
            parse_catalog(b"{", "x"),
            Err(CatalogError::Json(_))
        ));
        assert!(matches!(
            parse_catalog(b"[]", "x"),
            Err(CatalogError::Json(_))
        ));
        assert!(matches!(
            parse_catalog(&[0xff, 0xfe], "x"),
            Err(CatalogError::Json(_))
        ));
        assert!(
            matches!(parse_catalog(br#"{"schemaVersion":2}"#, "x"), Err(CatalogError::Version(v)) if v == "2")
        );
        assert!(
            matches!(parse_catalog(br#"{}"#, "x"), Err(CatalogError::Version(v)) if v == "missing")
        );
        assert_eq!(
            parse_catalog(&vec![b' '; MAX_DOCUMENT + 1], "x"),
            Err(CatalogError::TooLarge)
        );
        assert_eq!(
            parse_dnsswitch(&vec![b' '; MAX_DOCUMENT + 1], "x"),
            Err(CatalogError::TooLarge)
        );
        let ok = parse_catalog(br#"{"schemaVersion":1,"updated":"20-11-2026"}"#, "x").unwrap();
        assert!(ok.providers.is_empty() && ok.updated.is_none());
    }

    #[test]
    fn enforces_limits() {
        let entries: Vec<String> = (0..MAX_PROVIDERS + 3)
            .map(|i| {
                format!(
                    r#"{{"id":"p{i}","ipv4":["8.8.{}.{}"]}}"#,
                    i / 200 + 1,
                    i % 200 + 1
                )
            })
            .collect();
        let doc = format!(
            r#"{{"schemaVersion":1,"providers":[{}]}}"#,
            entries.join(",")
        );
        let c = parse_catalog(doc.as_bytes(), "x").unwrap();
        assert_eq!(c.providers.len(), MAX_PROVIDERS);
        let many: Vec<String> = (0..40).map(|i| format!("8.8.1.{}", i + 1)).collect();
        let mut issues = Vec::new();
        let p = provider_entry("x", "X", &[], &many, &[], "t", &mut issues).unwrap();
        assert_eq!(p.ipv4.len(), MAX_ADDRESSES);
    }

    #[test]
    fn parses_dnsswitch() {
        let text = "# comment\n\nComss | Comss DNS | desc | 83.220.169.155, 10.0.0.1 | https://dns.comss.one/dns-query\nbroken line\n!!! | x | y | 1.1.1.1\nverylongidentifierthatkeepsgoing-and-going | Long | d | 9.9.9.9\nnone | N | d | 192.168.1.1\n";
        let c = parse_dnsswitch(text.as_bytes(), "dnsswitch").unwrap();
        assert_eq!(c.providers.len(), 2);
        assert_eq!(c.providers[0].id, "dnsswitch-comss");
        assert_eq!(c.providers[0].hosts, s(&["dns.comss.one"]));
        assert!(c.providers[1].id.len() <= 32 && !c.providers[1].id.ends_with('-'));
        let full: String = (0..MAX_PROVIDERS + 5)
            .map(|i| format!("p{i} | P | d | 8.8.{}.{}\n", i / 200 + 1, i % 200 + 1))
            .collect();
        assert_eq!(
            parse_dnsswitch(full.as_bytes(), "d")
                .unwrap()
                .providers
                .len(),
            MAX_PROVIDERS
        );
    }

    #[test]
    fn merges_transitively_without_double_attribution() {
        // A has 8.8.8.8; B has 1.1.1.1; a later A adds 1.1.1.1: A and B become one provider.
        let a = provider("a", &["8.8.8.8"], &[]);
        let b = provider("b", &["1.1.1.1"], &["dns.b.example"]);
        let a2 = provider("a", &["1.1.1.1", "9.9.9.9"], &[]);
        let c = provider("c", &["4.4.4.4"], &["dns.b.example"]);
        let d = provider("d", &["5.5.5.5"], &[]);
        let merged = merge(&[vec![a, b], vec![a2, c, d]]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].id, "a");
        let mut ips: Vec<String> = merged[0].ipv4.iter().map(|i| i.to_string()).collect();
        ips.sort();
        assert_eq!(ips, s(&["1.1.1.1", "4.4.4.4", "8.8.8.8", "9.9.9.9"]));
        assert_eq!(merged[1].id, "d");
        let mut with_doh = provider("e", &["6.6.6.6"], &[]);
        with_doh.doh = s(&["https://e.example/q"]);
        let mut same_doh = provider("f", &["7.7.7.7"], &[]);
        same_doh.doh = s(&["https://e.example/q"]);
        assert_eq!(merge(&[vec![with_doh, same_doh]]).len(), 1);
        let many: Vec<Provider> = (0..MAX_PROVIDERS + 2)
            .map(|i| provider(&format!("p{i}"), &[], &[]))
            .collect();
        assert_eq!(merge(&[many]).len(), MAX_PROVIDERS);
    }

    #[test]
    fn signatures() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let public = key.verifying_key().to_bytes();
        let doc = b"catalog";
        let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(doc).to_bytes());
        assert_eq!(verify_signature(doc, &sig, &public), Ok(()));
        assert_eq!(
            verify_signature(b"catalog!", &sig, &public),
            Err(CatalogError::Signature)
        );
        assert_eq!(
            verify_signature(doc, "not base64!", &public),
            Err(CatalogError::Signature)
        );
        assert_eq!(
            verify_signature(doc, "AAAA", &public),
            Err(CatalogError::Signature)
        );
        assert_eq!(
            verify_signature(doc, &sig, &[0xFF; 32]),
            Err(CatalogError::Signature)
        );
        let other = SigningKey::from_bytes(&[8u8; 32])
            .verifying_key()
            .to_bytes();
        assert_eq!(verify_signature_any(doc, &sig, &[other, public]), Ok(()));
        assert_eq!(
            verify_signature_any(doc, &sig, &[other]),
            Err(CatalogError::Signature)
        );
        assert_eq!(
            verify_signature_any(doc, &sig, &[]),
            Err(CatalogError::Signature)
        );
        let b64 = |k: &[u8]| base64::engine::general_purpose::STANDARD.encode(k);
        let text = format!("{}\r\n\nAAAA\n {} \n", b64(&public), b64(&other));
        assert_eq!(public_keys(&text), vec![public, other]);
    }

    #[test]
    fn cache_ages() {
        let h = |n: u64| Duration::from_secs(n * 3600);
        assert_eq!(cache_state(h(1), h(6), h(336)), CacheState::Fresh);
        assert_eq!(cache_state(h(7), h(6), h(336)), CacheState::Stale);
        assert_eq!(cache_state(h(400), h(6), h(336)), CacheState::Expired);
    }

    #[test]
    fn bad_hosts_are_dropped_with_a_note() {
        let doc = br#"{"schemaVersion":1,"providers":[{"id":"one","hosts":["bad host!"],"ipv4":["8.8.4.4"]}]}"#;
        let catalog = parse_catalog(doc, "test").unwrap();
        assert!(catalog.issues.iter().any(|i| i.contains("host dropped")));
    }
}
