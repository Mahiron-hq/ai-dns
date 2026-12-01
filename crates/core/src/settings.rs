//! User settings: the document format, strict validation with a report of every dropped value,
//! and migration from the settings.json of AI-DNS 3.x.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::catalog::is_provider_id;
use crate::domain::normalize_user_domain;
use crate::net::parse_public_v4;
use crate::services::{self, Mode, Service};

pub const SCHEMA_VERSION: u64 = 2;
pub const MAX_FILE: usize = 256 * 1024;
pub const LIST_LIMIT: usize = 64;
pub const CUSTOM_SERVICE_LIMIT: usize = 16;
pub const CHECK_INTERVALS: [u32; 5] = [1, 3, 6, 12, 24];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    En,
    Ru,
}

/// How resolvers are applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ApplyMode {
    /// Only the domains of the checked services go to the smart DNS (NRPT or resolved routing
    /// domains); everything else keeps the current DNS.
    #[default]
    Split,
    /// The adapters use the smart DNS for everything.
    Full,
}

/// What Enable does with active hosts entries for the checked domains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HostsPolicy {
    /// Show them and ask; without a console, leave them.
    #[default]
    Ask,
    /// Comment them out.
    Disable,
    /// Never touch hosts.
    Keep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemToggles {
    pub ipv6: bool,
    pub browser_policies: bool,
    pub nrpt: bool,
    pub doh: bool,
}

impl Default for SystemToggles {
    fn default() -> Self {
        SystemToggles {
            ipv6: true,
            browser_policies: true,
            nrpt: true,
            doh: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoCheck {
    pub enabled: bool,
    pub interval_hours: u32,
    /// Run Enable again when a required service stops working, instead of only notifying.
    pub repair: bool,
}

impl Default for AutoCheck {
    fn default() -> Self {
        AutoCheck {
            enabled: false,
            interval_hours: 6,
            repair: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomService {
    pub domain: String,
    pub mode: Mode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub schema_version: u64,
    pub language: Language,
    pub mode: ApplyMode,
    pub hosts: HostsPolicy,
    pub system: SystemToggles,
    pub auto_check: AutoCheck,
    pub check_updates: bool,
    /// Quitting the program turns AI-DNS off.
    pub quit_turns_off: bool,
    /// Minimizing the window leaves only the icon next to the clock.
    pub minimize_to_tray: bool,
    pub confirm_changes: bool,
    pub trace: bool,
    pub use_dns_switch: bool,
    pub log_directory: String,
    pub services: BTreeMap<String, Mode>,
    pub custom_services: Vec<CustomService>,
    pub custom_resolvers: Vec<Ipv4Addr>,
    pub blocked_providers: Vec<String>,
    pub blocked_addresses: Vec<Ipv4Addr>,
    pub pinned_provider: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            schema_version: SCHEMA_VERSION,
            language: Language::Auto,
            mode: ApplyMode::Split,
            hosts: HostsPolicy::Ask,
            system: SystemToggles::default(),
            auto_check: AutoCheck::default(),
            check_updates: true,
            quit_turns_off: true,
            minimize_to_tray: false,
            confirm_changes: false,
            trace: false,
            use_dns_switch: false,
            log_directory: String::new(),
            services: services::built_in()
                .into_iter()
                .map(|s| (s.id, s.mode))
                .collect(),
            custom_services: Vec::new(),
            custom_resolvers: Vec::new(),
            blocked_providers: Vec::new(),
            blocked_addresses: Vec::new(),
            pinned_provider: String::new(),
        }
    }
}

/// A value that was not accepted, with what is used instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub field: String,
    pub value: String,
    pub used: String,
}

/// Why a settings document cannot be used at all. Such a file must not be overwritten silently.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Damage {
    #[error("the file is larger than {MAX_FILE} bytes")]
    TooLarge,
    #[error("the file is not valid JSON: {0}")]
    Json(String),
    #[error("the file does not contain a JSON object")]
    NotObject,
    #[error("the file was written by a newer version (schemaVersion {0})")]
    Newer(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub settings: Settings,
    pub issues: Vec<Issue>,
    /// Read from a 3.x file; the caller saves the new format once.
    pub migrated: bool,
}

struct Reader<'a> {
    root: &'a Map<String, Value>,
    issues: Vec<Issue>,
}

impl Reader<'_> {
    fn issue(&mut self, field: &str, value: &Value, used: impl Into<String>) {
        let mut text = value.to_string();
        if text.len() > 80 {
            text = format!("{}...", text.chars().take(77).collect::<String>());
        }
        self.issues.push(Issue {
            field: field.to_string(),
            value: text,
            used: used.into(),
        });
    }

    fn get(&self, path: &[&str]) -> Option<&Value> {
        let mut current = self.root.get(path[0])?;
        for key in &path[1..] {
            current = current.as_object()?.get(*key)?;
        }
        Some(current)
    }

    fn boolean(&mut self, path: &[&str], default: bool) -> bool {
        match self.get(path) {
            None => default,
            Some(Value::Bool(b)) => *b,
            Some(other) => {
                let other = other.clone();
                self.issue(&path.join("."), &other, default.to_string());
                default
            }
        }
    }

    fn text(&mut self, path: &[&str], default: &str, valid: impl Fn(&str) -> bool) -> String {
        match self.get(path) {
            None => default.to_string(),
            Some(Value::String(s)) if valid(s) => s.clone(),
            Some(other) => {
                let other = other.clone();
                self.issue(&path.join("."), &other, format!("\"{default}\""));
                default.to_string()
            }
        }
    }

    fn integer(&mut self, path: &[&str], default: u32, allowed: &[u32]) -> u32 {
        match self.get(path) {
            None => default,
            Some(v) => match v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| allowed.contains(n))
            {
                Some(n) => n,
                None => {
                    let v = v.clone();
                    self.issue(&path.join("."), &v, default.to_string());
                    default
                }
            },
        }
    }

    fn list<T: PartialEq>(&mut self, path: &[&str], parse: impl Fn(&str) -> Option<T>) -> Vec<T> {
        let field = path.join(".");
        let mut result = Vec::new();
        match self.get(path) {
            None => {}
            Some(Value::Array(items)) => {
                let items = items.clone();
                for item in &items {
                    match item.as_str().and_then(&parse) {
                        Some(parsed) if result.contains(&parsed) => {}
                        Some(parsed) if result.len() < LIST_LIMIT => result.push(parsed),
                        Some(_) => self.issue(
                            &field,
                            item,
                            format!("dropped: more than {LIST_LIMIT} entries"),
                        ),
                        None => self.issue(&field, item, "dropped"),
                    }
                }
            }
            Some(other) => {
                let other = other.clone();
                self.issue(&field, &other, "[]");
            }
        }
        result
    }
}

fn parse_language(text: &str) -> Option<Language> {
    match text.to_ascii_lowercase().as_str() {
        "auto" => Some(Language::Auto),
        "en" => Some(Language::En),
        "ru" => Some(Language::Ru),
        _ => None,
    }
}

fn valid_log_directory(text: &str) -> bool {
    text.len() <= 260
        && !text
            .chars()
            .any(|c| c.is_control() || "<>\"|?*".contains(c))
}

/// Reads a settings document of either format. Fields that are wrong are replaced by their
/// defaults and listed in `issues`; a document that cannot be read at all is `Damage`.
pub fn parse(document: &[u8]) -> Result<Loaded, Damage> {
    if document.len() > MAX_FILE {
        return Err(Damage::TooLarge);
    }
    let text = std::str::from_utf8(document).map_err(|e| Damage::Json(e.to_string()))?;
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| Damage::Json(e.to_string()))?;
    let root = value.as_object().ok_or(Damage::NotObject)?;
    let version = root
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    if version > SCHEMA_VERSION {
        return Err(Damage::Newer(version));
    }
    let mut r = Reader {
        root,
        issues: Vec::new(),
    };
    let defaults = Settings::default();
    let migrated = version < SCHEMA_VERSION;
    let language = parse_language(&r.text(&["language"], "auto", |t| parse_language(t).is_some()))
        .unwrap_or_default();
    let mut s = Settings {
        language,
        ..Settings::default()
    };

    s.check_updates = r.boolean(&["checkUpdates"], true);
    s.log_directory = r
        .text(&["logDirectory"], "", valid_log_directory)
        .trim()
        .to_string();
    if migrated {
        s.trace = r.boolean(&["flags", "trace"], false);
        s.system.ipv6 = r.boolean(&["system", "disableIpv6"], true);
        s.system.browser_policies = r.boolean(&["system", "browserPolicies"], true);
        s.system.nrpt = r.boolean(&["system", "nrpt"], true);
        s.system.doh = r.boolean(&["system", "doh"], true);
        s.hosts = if r.boolean(&["system", "hosts"], true) {
            HostsPolicy::Ask
        } else {
            HostsPolicy::Keep
        };
    } else {
        s.mode = match r
            .text(&["mode"], "split", |t| t == "split" || t == "full")
            .as_str()
        {
            "full" => ApplyMode::Full,
            _ => ApplyMode::Split,
        };
        s.hosts = match r
            .text(&["hosts"], "ask", |t| {
                matches!(t, "ask" | "disable" | "keep")
            })
            .as_str()
        {
            "disable" => HostsPolicy::Disable,
            "keep" => HostsPolicy::Keep,
            _ => HostsPolicy::Ask,
        };
        s.system.ipv6 = r.boolean(&["system", "ipv6"], true);
        s.system.browser_policies = r.boolean(&["system", "browserPolicies"], true);
        s.system.nrpt = r.boolean(&["system", "nrpt"], true);
        s.system.doh = r.boolean(&["system", "doh"], true);
        s.auto_check.enabled = r.boolean(&["autoCheck", "enabled"], false);
        s.auto_check.interval_hours =
            r.integer(&["autoCheck", "intervalHours"], 6, &CHECK_INTERVALS);
        s.auto_check.repair = r.boolean(&["autoCheck", "repair"], false);
        s.confirm_changes = r.boolean(&["confirmChanges"], false);
        s.quit_turns_off = r.boolean(&["quitTurnsOff"], true);
        s.minimize_to_tray = r.boolean(&["minimizeToTray"], false);
        s.trace = r.boolean(&["trace"], false);
        s.use_dns_switch = r.boolean(&["useDnsSwitch"], false);
    }

    if let Some(map) = r.get(&["services"]).cloned() {
        match map.as_object() {
            Some(map) => {
                for (id, mode) in map {
                    let parsed = mode.as_str().and_then(Mode::parse);
                    match (defaults.services.contains_key(id), parsed) {
                        (true, Some(m)) => {
                            s.services.insert(id.clone(), m);
                        }
                        (true, None) => r.issue(
                            &format!("services.{id}"),
                            mode,
                            defaults.services[id].name(),
                        ),
                        (false, _) => {
                            r.issue(&format!("services.{id}"), mode, "dropped: unknown service")
                        }
                    }
                }
            }
            None => r.issue("services", &map, "defaults"),
        }
    }

    let table = services::built_in();
    match r.get(&["customServices"]).cloned() {
        None => {}
        Some(Value::Array(items)) => {
            for item in &items {
                let domain = item
                    .get("domain")
                    .and_then(Value::as_str)
                    .and_then(normalize_user_domain)
                    .map(|d| d.domain);
                let mode = item
                    .get("mode")
                    .and_then(Value::as_str)
                    .map_or(Some(Mode::Required), Mode::parse);
                let (Some(domain), Some(mode)) = (domain, mode) else {
                    r.issue("customServices", item, "dropped");
                    continue;
                };
                let existing: Vec<Service> = table
                    .iter()
                    .cloned()
                    .chain(
                        s.custom_services
                            .iter()
                            .map(|c| services::custom(&c.domain, c.mode)),
                    )
                    .collect();
                if s.custom_services.len() >= CUSTOM_SERVICE_LIMIT {
                    r.issue(
                        "customServices",
                        item,
                        format!("dropped: more than {CUSTOM_SERVICE_LIMIT} domains"),
                    );
                } else if services::find_overlap(&domain, &existing).is_some() {
                    r.issue("customServices", item, "dropped: overlaps another service");
                } else {
                    s.custom_services.push(CustomService { domain, mode });
                }
            }
        }
        Some(other) => r.issue("customServices", &other, "[]"),
    }

    s.custom_resolvers = r.list(&["customResolvers"], parse_public_v4);
    s.blocked_addresses = r.list(&["blockedAddresses"], parse_public_v4);
    s.blocked_providers = r.list(&["blockedProviders"], |t| {
        is_provider_id(t).then(|| t.to_string())
    });
    s.pinned_provider = r.text(&["pinnedProvider"], "", |t| {
        t.is_empty() || is_provider_id(t)
    });

    let known: &[&str] = if migrated {
        &[
            "schemaVersion",
            "language",
            "logDirectory",
            "waitSeconds",
            "checkUpdates",
            "dismissedVersion",
            "lastUpdateCheck",
            "flags",
            "system",
            "services",
            "customServices",
            "customResolvers",
            "blockedProviders",
            "blockedAddresses",
            "pinnedProvider",
            "blocking",
        ]
    } else {
        &[
            "schemaVersion",
            "language",
            "mode",
            "hosts",
            "system",
            "autoCheck",
            "checkUpdates",
            "quitTurnsOff",
            "minimizeToTray",
            "confirmChanges",
            "trace",
            "useDnsSwitch",
            "logDirectory",
            "services",
            "customServices",
            "customResolvers",
            "blockedProviders",
            "blockedAddresses",
            "pinnedProvider",
        ]
    };
    let unknown: Vec<(String, Value)> = root
        .iter()
        .filter(|(k, _)| !known.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (key, value) in unknown {
        r.issue(&key, &value, "ignored: unknown field");
    }
    Ok(Loaded {
        settings: s,
        issues: r.issues,
        migrated,
    })
}

/// Serializes settings for saving, always in the current format.
pub fn to_document(settings: &Settings) -> Vec<u8> {
    let mut value = json!(settings);
    value["schemaVersion"] = json!(SCHEMA_VERSION);
    let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
    text.push('\n');
    text.into_bytes()
}

impl Settings {
    /// The service table in effect: built-in services with the user's modes, then the user's domains.
    pub fn service_table(&self) -> Vec<Service> {
        let mut table = services::built_in();
        for s in &mut table {
            if let Some(mode) = self.services.get(&s.id) {
                s.mode = *mode;
            }
        }
        table.extend(
            self.custom_services
                .iter()
                .map(|c| services::custom(&c.domain, c.mode)),
        );
        table
    }

    /// Switches a built-in service or a user domain to a mode.
    pub fn set_mode(&mut self, id: &str, mode: Mode) {
        if let Some(m) = self.services.get_mut(id) {
            *m = mode;
        }
        for c in self
            .custom_services
            .iter_mut()
            .filter(|c| services::custom_id(&c.domain) == id)
        {
            c.mode = mode;
        }
    }

    /// Removes user domains and switches built-in services off.
    pub fn remove_checks(&mut self, ids: &[String]) {
        self.custom_services
            .retain(|c| !ids.contains(&services::custom_id(&c.domain)));
        for id in ids {
            if let Some(m) = self.services.get_mut(id) {
                *m = Mode::Off;
            }
        }
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn window_choices_are_kept_and_have_defaults() {
        let defaults = parse(b"{ \"schemaVersion\": 2 }").unwrap();
        assert!(defaults.settings.quit_turns_off && !defaults.settings.minimize_to_tray);
        let mut changed = Settings::default();
        changed.quit_turns_off = false;
        changed.minimize_to_tray = true;
        let loaded = parse(&to_document(&changed)).unwrap();
        assert_eq!(loaded.settings, changed);
        assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str) -> Loaded {
        parse(text.as_bytes()).unwrap()
    }

    #[test]
    fn defaults_round_trip() {
        let defaults = Settings::default();
        let loaded = load(std::str::from_utf8(&to_document(&defaults)).unwrap());
        assert_eq!(loaded.settings, defaults);
        assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
        assert!(!loaded.migrated);
        assert_eq!(load("{\"schemaVersion\":2}").settings, defaults);
    }

    #[test]
    fn damaged_documents() {
        assert!(matches!(parse(b"{ \"language\": "), Err(Damage::Json(_))));
        assert!(matches!(parse(&[0xff]), Err(Damage::Json(_))));
        assert_eq!(parse(b"[1,2]"), Err(Damage::NotObject));
        assert_eq!(parse(b"{\"schemaVersion\":3}"), Err(Damage::Newer(3)));
        assert_eq!(parse(&vec![b' '; MAX_FILE + 1]), Err(Damage::TooLarge));
    }

    #[test]
    fn reports_every_bad_value() {
        let l = load(
            r#"{ "schemaVersion": 2, "language": "de", "mode": "everything", "hosts": "maybe", "trace": "yes",
            "system": { "ipv6": 1 }, "autoCheck": { "enabled": true, "intervalHours": 5 }, "services": { "chatgpt": "Off", "claude": "always", "x": "Off" },
            "customServices": [ { "domain": "https://www.Perplexity.ai/", "mode": "Preferred" }, { "domain": "chat.openai.com" }, { "domain": "1.2.3.45" },
                                { "domain": "perplexity.ai" }, { "domain": "x.ai", "mode": "never" } ],
            "customResolvers": ["8.8.8.8", "8.8.8.8", "10.0.0.1", 5], "blockedProviders": ["comss", "Bad"], "blockedAddresses": "1.1.1.1",
            "pinnedProvider": "BAD", "logDirectory": "C:\\logs|x", "future": true }"#,
        );
        let s = &l.settings;
        assert_eq!(
            (s.language, s.mode, s.hosts, s.trace, s.system.ipv6),
            (
                Language::Auto,
                ApplyMode::Split,
                HostsPolicy::Ask,
                false,
                true
            )
        );
        assert!(s.auto_check.enabled);
        assert_eq!(s.auto_check.interval_hours, 6);
        assert_eq!(s.services["chatgpt"], Mode::Off);
        assert_eq!(s.services["claude"], Mode::Required);
        assert_eq!(
            s.custom_services,
            vec![CustomService {
                domain: "perplexity.ai".into(),
                mode: Mode::Preferred
            }]
        );
        assert_eq!(
            s.custom_resolvers,
            vec!["8.8.8.8".parse::<Ipv4Addr>().unwrap()]
        );
        assert_eq!(s.blocked_providers, vec!["comss".to_string()]);
        assert!(
            s.blocked_addresses.is_empty()
                && s.pinned_provider.is_empty()
                && s.log_directory.is_empty()
        );
        let fields: Vec<&str> = l.issues.iter().map(|i| i.field.as_str()).collect();
        for expected in [
            "language",
            "mode",
            "hosts",
            "trace",
            "system.ipv6",
            "autoCheck.intervalHours",
            "services.claude",
            "services.x",
            "customResolvers",
            "blockedProviders",
            "blockedAddresses",
            "pinnedProvider",
            "logDirectory",
            "future",
        ] {
            assert!(
                fields.contains(&expected),
                "{expected} missing in {fields:?}"
            );
        }
        assert_eq!(fields.iter().filter(|f| **f == "customServices").count(), 4);
    }

    #[test]
    fn structural_mistakes() {
        let l = load(r#"{ "services": [], "customServices": {}, "customResolvers": "x" }"#);
        assert_eq!(l.issues.len(), 3);
        assert_eq!(l.settings.services, Settings::default().services);
        let long = load(&format!(
            r#"{{"schemaVersion":2,"language":"{}"}}"#,
            "x".repeat(200)
        ));
        assert!(long.issues[0].value.ends_with("..."));
    }

    #[test]
    fn limits() {
        let resolvers: Vec<String> = (1..=70).map(|i| format!("\"8.8.{i}.1\"")).collect();
        let domains: Vec<String> = (0..20)
            .map(|i| format!("{{\"domain\":\"site{i}.example\"}}"))
            .collect();
        let l = load(&format!(
            r#"{{"customResolvers":[{}],"customServices":[{}]}}"#,
            resolvers.join(","),
            domains.join(",")
        ));
        assert_eq!(l.settings.custom_resolvers.len(), LIST_LIMIT);
        assert_eq!(l.settings.custom_services.len(), CUSTOM_SERVICE_LIMIT);
        assert_eq!(l.issues.len(), 6 + 4);
    }

    #[test]
    fn migrates_3x_files() {
        let old = r#"{ "schemaVersion": 1, "language": "ru", "logDirectory": "", "waitSeconds": 20, "checkUpdates": false,
            "dismissedVersion": "3.1.0", "lastUpdateCheck": "2026-10-28T11:07:06Z",
            "flags": { "testOnly": false, "trace": true }, "system": { "disableIpv6": false, "browserPolicies": true, "hosts": false, "nrpt": true, "doh": false },
            "services": { "gemini": "Off" }, "customServices": [ { "domain": "perplexity.ai", "mode": "Required" } ],
            "customResolvers": ["83.220.169.155"], "blockedProviders": ["xbox"], "blockedAddresses": [], "pinnedProvider": "comss", "blocking": [] }"#;
        let l = load(old);
        assert!(l.migrated);
        assert!(l.issues.is_empty(), "{:?}", l.issues);
        let s = &l.settings;
        assert_eq!(
            (
                s.language,
                s.check_updates,
                s.trace,
                s.system.ipv6,
                s.system.doh,
                s.hosts
            ),
            (Language::Ru, false, true, false, false, HostsPolicy::Keep)
        );
        assert_eq!(s.mode, ApplyMode::Split);
        assert_eq!(s.services["gemini"], Mode::Off);
        assert_eq!(s.pinned_provider, "comss");
        assert_eq!(
            load(r#"{"system":{"hosts":true}}"#).settings.hosts,
            HostsPolicy::Ask
        );
    }

    #[test]
    fn modes_and_tables() {
        let mut s = load(r#"{"schemaVersion":2,"mode":"full","hosts":"keep","customServices":[{"domain":"perplexity.ai"}]}"#).settings;
        assert_eq!((s.mode, s.hosts), (ApplyMode::Full, HostsPolicy::Keep));
        assert_eq!(
            load(r#"{"schemaVersion":2,"hosts":"disable","language":"EN"}"#)
                .settings
                .hosts,
            HostsPolicy::Disable
        );
        let table = s.service_table();
        assert_eq!(table.len(), 14);
        s.set_mode("custom-perplexity.ai", Mode::Off);
        s.set_mode("gemini", Mode::Required);
        assert_eq!(s.custom_services[0].mode, Mode::Off);
        assert_eq!(s.services["gemini"], Mode::Required);
        s.remove_checks(&["custom-perplexity.ai".into(), "claude".into()]);
        assert!(s.custom_services.is_empty());
        assert_eq!(s.services["claude"], Mode::Off);
    }
}
