//! The ledger of what AI-DNS changed: one record per changed setting with its value before the
//! first change and the value AI-DNS applied. It doubles as the transaction journal: a record is
//! saved as pending before the change and confirmed after it, so a crash leaves a record that the
//! next rollback still handles. A rollback touches a setting only while it still holds the value
//! AI-DNS applied.

use std::collections::BTreeSet;
use std::net::IpAddr;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::catalog::normalize_doh;
use crate::net;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum RegValue {
    String(String),
    DWord(u32),
}

impl RegValue {
    pub fn display(&self) -> String {
        match self {
            RegValue::String(s) => s.clone(),
            RegValue::DWord(d) => d.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Change {
    /// Static DNS servers of an adapter. `applied` is None for records migrated from versions that
    /// did not store it; then only smart DNS addresses count as ours.
    #[serde(rename_all = "camelCase")]
    AdapterDns {
        adapter: String,
        name: String,
        before_v4: Vec<IpAddr>,
        before_v6: Vec<IpAddr>,
        applied: Option<Vec<IpAddr>>,
    },
    #[serde(rename_all = "camelCase")]
    Ipv6Off { adapter: String, name: String },
    #[serde(rename_all = "camelCase")]
    Nrpt {
        id: String,
        namespaces: Vec<String>,
        servers: Vec<IpAddr>,
    },
    /// `template` is None for templates an older version recorded by address only.
    #[serde(rename_all = "camelCase")]
    Doh {
        address: IpAddr,
        template: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Policy {
        key: String,
        name: String,
        before: Option<RegValue>,
        applied: RegValue,
        created_keys: Vec<String>,
    },
    /// Lines in the hosts file carrying the AI-DNS marker.
    HostsMarked,
    /// A file AI-DNS wrote (a resolved drop-in, resolv.conf, a browser policy file).
    #[serde(rename_all = "camelCase")]
    File {
        path: String,
        before: Option<String>,
        written_sha256: String,
        /// The link target when the path was a symbolic link before AI-DNS wrote it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_link: Option<String>,
        /// Folders made for the file, deepest first; removed again when they are empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        created_dirs: Vec<String>,
    },
}

impl Change {
    /// The change in the user's words, as a text key with its argument.
    pub fn what(&self) -> String {
        match self {
            Change::AdapterDns { name, .. } => format!("What.Dns|{name}"),
            Change::Ipv6Off { name, .. } => format!("What.Ipv6|{name}"),
            Change::Nrpt { namespaces, .. } => format!("What.Nrpt|{}", namespaces.join(", ")),
            Change::Doh { address, .. } => format!("What.Doh|{address}"),
            Change::Policy { key, name, .. } => format!("What.Policy|{key}\\{name}"),
            Change::HostsMarked => "What.Hosts".to_string(),
            Change::File { path, .. } => format!("What.File|{path}"),
        }
    }

    /// What the record is about; a second change of the same target updates the first record.
    pub fn target(&self) -> String {
        match self {
            Change::AdapterDns { adapter, .. } => format!("dns:{}", adapter.to_ascii_lowercase()),
            Change::Ipv6Off { adapter, .. } => format!("ipv6:{}", adapter.to_ascii_lowercase()),
            Change::Nrpt { id, .. } => format!("nrpt:{}", id.to_ascii_lowercase()),
            Change::Doh { address, .. } => format!("doh:{address}"),
            Change::Policy { key, name, .. } => format!(
                "policy:{}\\{}",
                key.to_ascii_lowercase(),
                name.to_ascii_lowercase()
            ),
            Change::HostsMarked => "hosts".to_string(),
            Change::File { path, .. } => format!("file:{path}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub change: Change,
    /// Saved before the change was made and not yet confirmed.
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ledger {
    pub schema_version: u32,
    pub computer: String,
    pub created: String,
    pub records: Vec<Record>,
    /// Every address this tool may have configured, for status and for older records.
    pub known_addresses: Vec<IpAddr>,
    pub applied: Option<Applied>,
}

/// A summary of the last successful enable, for status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub time: String,
    pub mode: String,
    pub servers: Vec<IpAddr>,
    pub provider: String,
}

impl Ledger {
    pub fn new(computer: &str, created: &str) -> Self {
        Ledger {
            schema_version: SCHEMA_VERSION,
            computer: computer.to_string(),
            created: created.to_string(),
            records: Vec::new(),
            known_addresses: Vec::new(),
            applied: None,
        }
    }

    pub fn find(&self, target: &str) -> Option<&Record> {
        self.records.iter().find(|r| r.change.target() == target)
    }

    /// Records a change before it is made. For a target already recorded, the original "before"
    /// value is kept and only the applied value is updated.
    pub fn begin(&mut self, change: Change) {
        let target = change.target();
        match self
            .records
            .iter_mut()
            .find(|r| r.change.target() == target)
        {
            Some(record) => {
                record.change = merge_change(&record.change, change);
                record.pending = true;
            }
            None => self.records.push(Record {
                change,
                pending: true,
            }),
        }
    }

    pub fn confirm(&mut self, target: &str) {
        if let Some(r) = self
            .records
            .iter_mut()
            .find(|r| r.change.target() == target)
        {
            r.pending = false;
        }
    }

    /// Drops the record of a change that did not happen, or that was rolled back.
    pub fn forget(&mut self, target: &str) {
        self.records.retain(|r| r.change.target() != target);
    }

    pub fn remember_addresses(&mut self, addresses: impl IntoIterator<Item = IpAddr>) {
        let mut all: BTreeSet<IpAddr> = self.known_addresses.iter().copied().collect();
        all.extend(addresses.into_iter().filter(|a| net::is_public(*a)));
        self.known_addresses = all.into_iter().collect();
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

fn merge_change(old: &Change, new: Change) -> Change {
    match (old, new) {
        (
            Change::AdapterDns {
                before_v4,
                before_v6,
                ..
            },
            Change::AdapterDns {
                adapter,
                name,
                applied,
                ..
            },
        ) => Change::AdapterDns {
            adapter,
            name,
            before_v4: before_v4.clone(),
            before_v6: before_v6.clone(),
            applied,
        },
        (
            Change::Policy {
                before,
                created_keys,
                ..
            },
            Change::Policy {
                key, name, applied, ..
            },
        ) => Change::Policy {
            key,
            name,
            before: before.clone(),
            applied,
            created_keys: created_keys.clone(),
        },
        (
            Change::File {
                before,
                before_link,
                created_dirs,
                ..
            },
            Change::File {
                path,
                written_sha256,
                ..
            },
        ) => Change::File {
            path,
            before: before.clone(),
            written_sha256,
            before_link: before_link.clone(),
            created_dirs: created_dirs.clone(),
        },
        (_, new) => new,
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn encode_bytes(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub fn decode_bytes(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

/// What a rollback does with one record, given what the system holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undo {
    /// Put the recorded value back (or remove what AI-DNS added).
    Revert,
    /// Already as it was before AI-DNS; just forget the record.
    Nothing,
    /// Changed by someone else after enable: leave it and say so.
    ChangedSince,
}

fn same_set(a: &[IpAddr], b: &[IpAddr]) -> bool {
    let a: BTreeSet<&IpAddr> = a.iter().collect();
    let b: BTreeSet<&IpAddr> = b.iter().collect();
    a == b
}

/// Decides the rollback of a static DNS record. `current_static` is what the adapter has now.
pub fn undo_adapter_dns(
    before: &[IpAddr],
    applied: Option<&[IpAddr]>,
    current_static: &[IpAddr],
    known: &[IpAddr],
) -> Undo {
    if same_set(current_static, before) {
        return Undo::Nothing;
    }
    let ours = match applied {
        Some(applied) => same_set(current_static, applied),
        None => !current_static.is_empty() && current_static.iter().all(|a| known.contains(a)),
    };
    if ours {
        Undo::Revert
    } else {
        Undo::ChangedSince
    }
}

/// Decides the rollback of a policy value.
pub fn undo_policy(
    before: Option<&RegValue>,
    applied: &RegValue,
    current: Option<&RegValue>,
) -> Undo {
    if current == before {
        Undo::Nothing
    } else if current == Some(applied) {
        Undo::Revert
    } else {
        Undo::ChangedSince
    }
}

/// Decides the rollback of a DoH template. `current` is the template registered now for the address.
pub fn undo_doh(template: Option<&str>, current: Option<&str>) -> Undo {
    match (template, current) {
        (_, None) => Undo::Nothing,
        (None, Some(_)) => Undo::Revert,
        (Some(t), Some(c)) if t.eq_ignore_ascii_case(c) => Undo::Revert,
        _ => Undo::ChangedSince,
    }
}

/// Decides the rollback of a written file from its current content.
pub fn undo_file(written_sha256: &str, before: Option<&[u8]>, current: Option<&[u8]>) -> Undo {
    match current {
        None if before.is_none() => Undo::Nothing,
        Some(c) if before == Some(c) => Undo::Nothing,
        Some(c) if sha256_hex(c) == written_sha256 => Undo::Revert,
        _ => Undo::ChangedSince,
    }
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object()?.get(key)
}

fn addresses(value: Option<&Value>) -> Vec<IpAddr> {
    let items: Vec<String> = match value {
        Some(Value::String(s)) => s.split([',', ' ', ';']).map(str::to_string).collect(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };
    let mut result = Vec::new();
    for item in items {
        if let Ok(ip) = item.trim().parse::<IpAddr>()
            && !result.contains(&ip)
        {
            result.push(ip);
        }
    }
    result
}

fn is_guid(text: &str) -> bool {
    let inner = text
        .strip_prefix('{')
        .and_then(|t| t.strip_suffix('}'))
        .unwrap_or("");
    let groups: Vec<&str> = inner.split('-').collect();
    groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|g| g.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Browser policies that 1.x managed; anything else in an old backup is ignored.
pub const LEGACY_POLICIES: &[(&str, &str)] = &[
    (
        "HKLM:\\SOFTWARE\\Policies\\Google\\Chrome",
        "DnsOverHttpsMode",
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Google\\Chrome",
        "BuiltInDnsClientEnabled",
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge",
        "DnsOverHttpsMode",
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge",
        "BuiltInDnsClientEnabled",
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\BraveSoftware\\Brave",
        "DnsOverHttpsMode",
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\BraveSoftware\\Brave",
        "BuiltInDnsClientEnabled",
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Mozilla\\Firefox\\DNSOverHTTPS",
        "Enabled",
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Mozilla\\Firefox\\DNSOverHTTPS",
        "Locked",
    ),
];

/// The value 1.x applied for a legacy policy.
pub fn legacy_policy_value(name: &str) -> RegValue {
    match name {
        "DnsOverHttpsMode" => RegValue::String("off".into()),
        "Locked" => RegValue::DWord(1),
        _ => RegValue::DWord(0),
    }
}

fn reg_value(kind: &str, value: Option<&Value>) -> Option<RegValue> {
    match (kind, value) {
        ("String" | "ExpandString", Some(Value::String(s))) => Some(RegValue::String(s.clone())),
        ("DWord", Some(Value::Number(n))) => n
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(RegValue::DWord),
        _ => None,
    }
}

/// Builds a ledger from the backup.json and state.json of AI-DNS 1.x and older builds. Only
/// well-formed records of settings 1.x managed survive; addresses become "known" for older-style
/// records.
pub fn from_legacy(
    backup: Option<&Value>,
    state: Option<&Value>,
    computer: &str,
    created: &str,
) -> Ledger {
    let mut ledger = Ledger::new(computer, created);
    let state_servers = state
        .map(|s| addresses(get(s, "Servers")))
        .unwrap_or_default();
    if let Some(state) = state {
        ledger.remember_addresses(addresses(get(state, "AllCandidateIps")));
        ledger.remember_addresses(state_servers.iter().copied());
    }
    if let Some(backup) = backup {
        for entry in get(backup, "Adapters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let guid = get(entry, "Guid").and_then(Value::as_str).unwrap_or("");
            if !is_guid(guid) {
                continue;
            }
            let name = crate::catalog::safe_text(
                get(entry, "Name").and_then(Value::as_str).unwrap_or(""),
                256,
            );
            let applied = addresses(get(entry, "AppliedV4"));
            let applied = if !applied.is_empty() {
                Some(applied)
            } else if !state_servers.is_empty() {
                Some(state_servers.clone())
            } else {
                None
            };
            ledger.records.push(Record {
                change: Change::AdapterDns {
                    adapter: guid.to_string(),
                    name: name.clone(),
                    before_v4: addresses(get(entry, "StaticV4")),
                    before_v6: addresses(get(entry, "StaticV6")),
                    applied,
                },
                pending: false,
            });
            if get(entry, "Ipv6DisabledByUs").and_then(Value::as_bool) == Some(true) {
                ledger.records.push(Record {
                    change: Change::Ipv6Off {
                        adapter: guid.to_string(),
                        name,
                    },
                    pending: false,
                });
            }
        }
        for entry in get(backup, "Policies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let key = get(entry, "Key").and_then(Value::as_str).unwrap_or("");
            let name = get(entry, "Name").and_then(Value::as_str).unwrap_or("");
            if !LEGACY_POLICIES.contains(&(key, name)) {
                continue;
            }
            let kind = get(entry, "Type").and_then(Value::as_str).unwrap_or("");
            let existed = get(entry, "ValueExisted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let before = if existed {
                match reg_value(kind, get(entry, "OldValue")) {
                    Some(v) => Some(v),
                    None => continue,
                }
            } else {
                None
            };
            let created_keys = get(entry, "CreatedKeys")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|k| {
                    k.starts_with("HKLM:\\SOFTWARE\\Policies\\")
                        && (key == *k || key.starts_with(&format!("{k}\\")))
                })
                .map(str::to_string)
                .collect();
            ledger.records.push(Record {
                change: Change::Policy {
                    key: key.into(),
                    name: name.into(),
                    before,
                    applied: legacy_policy_value(name),
                    created_keys,
                },
                pending: false,
            });
        }
        for entry in get(backup, "Doh")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let address = get(entry, "Address")
                .and_then(Value::as_str)
                .and_then(|a| a.parse::<IpAddr>().ok())
                .filter(|a| net::is_public(*a));
            let template = get(entry, "Template")
                .and_then(Value::as_str)
                .and_then(normalize_doh);
            if let (Some(address), Some(template)) = (address, template) {
                ledger.begin(Change::Doh {
                    address,
                    template: Some(template),
                });
            }
        }
        if get(backup, "HostsModified").and_then(Value::as_bool) == Some(true) {
            ledger.records.push(Record {
                change: Change::HostsMarked,
                pending: false,
            });
        }
    }
    if let Some(state) = state {
        for address in addresses(get(state, "DohAdded"))
            .into_iter()
            .filter(|a| net::is_public(*a))
        {
            if ledger.find(&format!("doh:{address}")).is_none() {
                ledger.records.push(Record {
                    change: Change::Doh {
                        address,
                        template: None,
                    },
                    pending: false,
                });
            }
        }
    }
    for r in &mut ledger.records {
        r.pending = false;
    }
    ledger
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_change_has_words_in_both_languages() {
        let ip: IpAddr = "9.9.9.9".parse().unwrap();
        let text = || "x".to_string();
        let all = [
            Change::AdapterDns {
                adapter: text(),
                name: text(),
                before_v4: vec![],
                before_v6: vec![],
                applied: None,
            },
            Change::Ipv6Off {
                adapter: text(),
                name: text(),
            },
            Change::Nrpt {
                id: text(),
                namespaces: vec![text()],
                servers: vec![],
            },
            Change::Doh {
                address: ip,
                template: None,
            },
            Change::Policy {
                key: text(),
                name: text(),
                before: None,
                applied: RegValue::DWord(0),
                created_keys: vec![],
            },
            Change::HostsMarked,
            Change::File {
                path: text(),
                before: None,
                written_sha256: text(),
                before_link: None,
                created_dirs: vec![],
            },
        ];
        for change in all {
            for lang in [crate::text::Lang::En, crate::text::Lang::Ru] {
                let shown =
                    crate::text::format(lang, "Rollback.Failed", &[change.what(), "reason".into()]);
                assert!(!shown.contains("What."), "{shown}");
            }
        }
    }
    use serde_json::json;

    fn ip(t: &str) -> IpAddr {
        t.parse().unwrap()
    }

    #[test]
    fn begin_keeps_the_original_value() {
        let mut l = Ledger::new("PC", "2026-11-26");
        l.begin(Change::AdapterDns {
            adapter: "{A}".into(),
            name: "Wi-Fi".into(),
            before_v4: vec![ip("10.0.0.53")],
            before_v6: vec![],
            applied: Some(vec![ip("1.1.1.1")]),
        });
        l.confirm("dns:{a}");
        l.begin(Change::AdapterDns {
            adapter: "{A}".into(),
            name: "Wi-Fi".into(),
            before_v4: vec![ip("1.1.1.1")],
            before_v6: vec![],
            applied: Some(vec![ip("2.2.2.2")]),
        });
        assert_eq!(l.records.len(), 1);
        assert!(l.records[0].pending);
        assert!(matches!(
            &l.records[0].change,
            Change::AdapterDns { before_v4, applied, .. }
                if before_v4 == &vec![ip("10.0.0.53")] && applied == &Some(vec![ip("2.2.2.2")])
        ));
        l.begin(Change::Policy {
            key: "K".into(),
            name: "N".into(),
            before: Some(RegValue::DWord(1)),
            applied: RegValue::DWord(0),
            created_keys: vec!["K".into()],
        });
        l.begin(Change::Policy {
            key: "k".into(),
            name: "n".into(),
            before: Some(RegValue::DWord(0)),
            applied: RegValue::DWord(0),
            created_keys: vec![],
        });
        assert!(
            matches!(&l.records[1].change, Change::Policy { before: Some(RegValue::DWord(1)), created_keys, .. } if created_keys.len() == 1)
        );
        l.begin(Change::File {
            path: "/etc/x".into(),
            before: None,
            written_sha256: "a".into(),
            before_link: Some("/run/x".into()),
            created_dirs: vec![],
        });
        l.begin(Change::File {
            path: "/etc/x".into(),
            before: Some("b".into()),
            written_sha256: "c".into(),
            before_link: None,
            created_dirs: vec![],
        });
        assert!(
            matches!(&l.records[2].change, Change::File { before: None, written_sha256, before_link: Some(_), .. } if written_sha256 == "c")
        );
        l.begin(Change::Doh {
            address: ip("1.1.1.1"),
            template: None,
        });
        l.begin(Change::Doh {
            address: ip("1.1.1.1"),
            template: Some("https://x.example/q".into()),
        });
        assert_eq!(l.records.len(), 4);
        l.forget("doh:1.1.1.1");
        assert_eq!(l.records.len(), 3);
        l.confirm("missing");
        l.remember_addresses([ip("1.1.1.1"), ip("10.0.0.1"), ip("1.1.1.1")]);
        assert_eq!(l.known_addresses, vec![ip("1.1.1.1")]);
        assert!(!l.is_empty());
        assert_eq!(Change::HostsMarked.target(), "hosts");
        assert_eq!(
            Change::Ipv6Off {
                adapter: "X".into(),
                name: String::new()
            }
            .target(),
            "ipv6:x"
        );
        assert_eq!(
            Change::Nrpt {
                id: "{R}".into(),
                namespaces: vec![],
                servers: vec![]
            }
            .target(),
            "nrpt:{r}"
        );
        let text = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<Ledger>(&text).unwrap(), l);
    }

    #[test]
    fn undo_decisions() {
        let a = [ip("1.1.1.1"), ip("2.2.2.2")];
        assert_eq!(
            undo_adapter_dns(&[], Some(&a), &[ip("2.2.2.2"), ip("1.1.1.1")], &[]),
            Undo::Revert
        );
        assert_eq!(
            undo_adapter_dns(&[], Some(&a), &[ip("9.9.9.9")], &[]),
            Undo::ChangedSince
        );
        assert_eq!(
            undo_adapter_dns(&[ip("10.0.0.53")], Some(&a), &[ip("10.0.0.53")], &[]),
            Undo::Nothing
        );
        assert_eq!(
            undo_adapter_dns(&[], None, &[ip("1.1.1.1")], &a),
            Undo::Revert
        );
        assert_eq!(
            undo_adapter_dns(&[], None, &[ip("1.1.1.1"), ip("9.9.9.9")], &a),
            Undo::ChangedSince
        );
        assert_eq!(
            undo_adapter_dns(&[ip("8.8.8.8")], None, &[], &a),
            Undo::ChangedSince
        );

        let off = RegValue::String("off".into());
        let secure = RegValue::String("secure".into());
        assert_eq!(undo_policy(None, &off, Some(&off)), Undo::Revert);
        assert_eq!(undo_policy(None, &off, None), Undo::Nothing);
        assert_eq!(
            undo_policy(Some(&secure), &off, Some(&secure)),
            Undo::Nothing
        );
        assert_eq!(undo_policy(None, &off, Some(&secure)), Undo::ChangedSince);
        assert_eq!(off.display(), "off");
        assert_eq!(RegValue::DWord(0).display(), "0");

        assert_eq!(undo_doh(Some("https://a/q"), None), Undo::Nothing);
        assert_eq!(undo_doh(None, Some("https://a/q")), Undo::Revert);
        assert_eq!(
            undo_doh(Some("https://A/q"), Some("https://a/q")),
            Undo::Revert
        );
        assert_eq!(
            undo_doh(Some("https://a/q"), Some("https://b/q")),
            Undo::ChangedSince
        );

        let written = b"ours";
        let hash = sha256_hex(written);
        assert_eq!(undo_file(&hash, None, None), Undo::Nothing);
        assert_eq!(undo_file(&hash, Some(b"old"), Some(b"old")), Undo::Nothing);
        assert_eq!(undo_file(&hash, Some(b"old"), Some(written)), Undo::Revert);
        assert_eq!(
            undo_file(&hash, Some(b"old"), Some(b"edited")),
            Undo::ChangedSince
        );
        assert_eq!(undo_file(&hash, Some(b"old"), None), Undo::ChangedSince);
        assert_eq!(decode_bytes(&encode_bytes(b"x\x00y")).unwrap(), b"x\x00y");
        assert_eq!(decode_bytes("!"), None);
    }

    #[test]
    fn migrates_3x_backup_and_state() {
        let backup = json!({
            "SchemaVersion": 4, "Created": "2026-11-26T21:03:03", "Computer": "PC", "HostsModified": true,
            "Adapters": [
                { "Guid": "{840FE5A6-37A6-420C-AD6B-0CF9AE055F7F}", "Name": "Wi-Fi\u{202e}", "StaticV4": "10.0.0.53", "StaticV6": "", "Ipv6DisabledByUs": true, "AppliedV4": "31.31.207.68,31.58.216.201" },
                { "Guid": "{11111111-2222-3333-4444-555555555555}", "Name": "Ethernet", "StaticV4": "", "StaticV6": "", "Ipv6DisabledByUs": false },
                { "Guid": "not-a-guid", "Name": "x" }
            ],
            "Policies": [
                { "Key": "HKLM:\\SOFTWARE\\Policies\\Google\\Chrome", "Name": "DnsOverHttpsMode", "Type": "String", "ValueExisted": false, "OldValue": null,
                  "CreatedKeys": ["HKLM:\\SOFTWARE\\Policies\\Google", "HKLM:\\SOFTWARE\\Policies\\Google\\Chrome", "HKLM:\\SOFTWARE\\Evil"] },
                { "Key": "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge", "Name": "BuiltInDnsClientEnabled", "Type": "DWord", "ValueExisted": true, "OldValue": 1, "CreatedKeys": [] },
                { "Key": "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge", "Name": "DnsOverHttpsMode", "Type": "Binary", "ValueExisted": true, "OldValue": "x" },
                { "Key": "HKLM:\\SOFTWARE\\Run", "Name": "Evil", "Type": "String", "ValueExisted": false }
            ],
            "Doh": [ { "Address": "31.58.216.201", "Template": "https://dns.bezmezhau.com/dns-query" }, { "Address": "10.0.0.1", "Template": "https://x.example/q" } ]
        });
        let state = json!({ "Servers": ["31.31.207.68", "31.58.216.201"], "DohAdded": ["31.58.216.201", "83.220.169.155"], "AllCandidateIps": ["1.1.1.1", "192.168.0.1"] });
        let l = from_legacy(Some(&backup), Some(&state), "PC", "now");
        let targets: Vec<String> = l.records.iter().map(|r| r.change.target()).collect();
        assert_eq!(targets.len(), 8, "{targets:?}");
        assert!(l.records.iter().all(|r| !r.pending));
        assert!(matches!(
            &l.records[0].change,
            Change::AdapterDns { name, before_v4, applied, .. }
                if name == "Wi-Fi"
                    && before_v4 == &vec![ip("10.0.0.53")]
                    && applied.as_ref().map(Vec::len) == Some(2)
        ));
        assert!(
            matches!(&l.records[2].change, Change::AdapterDns { applied: Some(a), .. } if a.len() == 2)
        );
        assert!(
            matches!(&l.records[3].change, Change::Policy { before: None, created_keys, .. } if created_keys.len() == 2)
        );
        assert!(matches!(
            &l.records[4].change,
            Change::Policy {
                before: Some(RegValue::DWord(1)),
                applied: RegValue::DWord(0),
                ..
            }
        ));
        assert!(targets.contains(&"hosts".to_string()));
        assert!(matches!(
            &l.records[7].change,
            Change::Doh { template: None, .. }
        ));
        assert_eq!(l.known_addresses.len(), 3);

        let no_state = from_legacy(
            Some(&json!({ "Adapters": [ { "Guid": "{11111111-2222-3333-4444-555555555555}" } ] })),
            None,
            "PC",
            "now",
        );
        assert!(matches!(
            &no_state.records[0].change,
            Change::AdapterDns { applied: None, .. }
        ));
        assert!(from_legacy(None, None, "PC", "now").is_empty());
        assert_eq!(legacy_policy_value("Locked"), RegValue::DWord(1));
        assert_eq!(reg_value("DWord", Some(&json!(-1))), None);
        assert_eq!(
            reg_value("ExpandString", Some(&json!("%x%"))),
            Some(RegValue::String("%x%".into()))
        );
    }
}
