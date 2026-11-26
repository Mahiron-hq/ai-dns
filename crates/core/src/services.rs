//! The services AI-DNS checks and routes.

use serde::{Deserialize, Serialize};

/// How a resolver is judged for a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    /// Region from /cdn-cgi/trace, then the page must not fail with 5xx.
    Cloudflare,
    /// Google web front end: the region comes from `region_from`, else the answer must be proxied.
    GoogleWeb,
    /// Unauthenticated API call must reach OpenAI and not report unsupported_country.
    OpenAiApi,
    /// Must be proxied and answer 401 to a dummy key (403 means a closed region).
    AnthropicApi,
    /// Must reject the dummy key instead of the location.
    GoogleApi,
    /// Cloudflare region when available, otherwise proxied or plainly reachable.
    Generic,
    /// A user-added domain: every check must answer, 403 and 451 count as blocked.
    Strict,
}

/// Web and Custom services decide whether a resolver is usable at all; Api and Support only add
/// to its score.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Group {
    Web,
    Api,
    Support,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Mode {
    /// A resolver set is chosen only if it opens the service.
    Required,
    /// Adds the service weight to the score.
    #[default]
    Preferred,
    /// Not checked and not routed.
    Off,
}

impl Mode {
    pub fn parse(text: &str) -> Option<Mode> {
        match text {
            "Required" => Some(Mode::Required),
            "Preferred" => Some(Mode::Preferred),
            "Off" => Some(Mode::Off),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Required => "Required",
            Mode::Preferred => "Preferred",
            Mode::Off => "Off",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub path: String,
    pub max_bytes: usize,
    pub headers: Vec<(String, String)>,
}

impl Check {
    fn new(path: &str, max_bytes: usize) -> Self {
        Check {
            path: path.to_string(),
            max_bytes,
            headers: Vec::new(),
        }
    }

    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub mode: Mode,
    pub weight: u32,
    pub group: Group,
    pub kind: Kind,
    /// A switched-off or other service whose verdict decides this one's region.
    pub region_from: Option<String>,
    /// Needed by Claude Code.
    pub claude_code: bool,
    pub checks: Vec<Check>,
    /// Names routed together with the service; a leading dot means "and every subdomain".
    pub namespaces: Vec<String>,
}

pub const CUSTOM_PREFIX: &str = "custom-";

struct Spec {
    id: &'static str,
    name: &'static str,
    domain: &'static str,
    mode: Mode,
    weight: u32,
    group: Group,
    kind: Kind,
    region_from: Option<&'static str>,
    claude_code: bool,
    namespaces: &'static [&'static str],
}

fn trace_and_page() -> Vec<Check> {
    vec![Check::new("/cdn-cgi/trace", 8192), Check::new("/", 65536)]
}

fn checks_for(id: &str) -> Vec<Check> {
    match id {
        "gemini" => vec![Check::new("/", 65536)],
        "openai-api" => vec![Check::new("/v1/models", 8192)],
        "anthropic-api" => vec![
            Check::new("/v1/models", 8192)
                .with_header("anthropic-version", "2023-06-01")
                .with_header("x-api-key", "sk-ant-aidns-geo-probe"),
        ],
        "gemini-api" => vec![Check::new(
            "/v1beta/models?key=AIzaSyAIDNS-geo-probe-not-a-real-key00",
            8192,
        )],
        "code-updates" => vec![Check::new("/cdn-cgi/trace", 8192)],
        _ => trace_and_page(),
    }
}

const SPECS: &[Spec] = &[
    Spec {
        id: "chatgpt",
        name: "Service.chatgpt",
        domain: "chatgpt.com",
        mode: Mode::Required,
        weight: 100,
        group: Group::Web,
        kind: Kind::Cloudflare,
        region_from: None,
        claude_code: false,
        namespaces: &[
            "chatgpt.com",
            ".chatgpt.com",
            "openai.com",
            ".openai.com",
            "oaistatic.com",
            ".oaistatic.com",
            "oaiusercontent.com",
            ".oaiusercontent.com",
        ],
    },
    Spec {
        id: "claude",
        name: "Service.claude",
        domain: "claude.ai",
        mode: Mode::Required,
        weight: 100,
        group: Group::Web,
        kind: Kind::Cloudflare,
        region_from: None,
        claude_code: false,
        namespaces: &[
            "claude.ai",
            ".claude.ai",
            "claude.com",
            ".claude.com",
            "anthropic.com",
            ".anthropic.com",
            "claudeusercontent.com",
            ".claudeusercontent.com",
        ],
    },
    Spec {
        id: "gemini",
        name: "Service.gemini",
        domain: "gemini.google.com",
        mode: Mode::Preferred,
        weight: 100,
        group: Group::Web,
        kind: Kind::GoogleWeb,
        region_from: Some("gemini-api"),
        claude_code: false,
        namespaces: &[
            "gemini.google.com",
            "gemini.google",
            "bard.google.com",
            "aistudio.google.com",
            "generativelanguage.googleapis.com",
            "alkalimakersuite-pa.clients6.google.com",
            "robinfrontend-pa.googleapis.com",
            "proactivebackend-pa.googleapis.com",
        ],
    },
    Spec {
        id: "openai-api",
        name: "Service.openai-api",
        domain: "api.openai.com",
        mode: Mode::Preferred,
        weight: 30,
        group: Group::Api,
        kind: Kind::OpenAiApi,
        region_from: None,
        claude_code: false,
        namespaces: &["api.openai.com"],
    },
    Spec {
        id: "anthropic-api",
        name: "Service.anthropic-api",
        domain: "api.anthropic.com",
        mode: Mode::Preferred,
        weight: 60,
        group: Group::Api,
        kind: Kind::AnthropicApi,
        region_from: None,
        claude_code: true,
        namespaces: &["api.anthropic.com"],
    },
    Spec {
        id: "gemini-api",
        name: "Service.gemini-api",
        domain: "generativelanguage.googleapis.com",
        mode: Mode::Preferred,
        weight: 30,
        group: Group::Api,
        kind: Kind::GoogleApi,
        region_from: None,
        claude_code: false,
        namespaces: &["generativelanguage.googleapis.com"],
    },
    Spec {
        id: "code-login",
        name: "Service.code-login",
        domain: "platform.claude.com",
        mode: Mode::Preferred,
        weight: 40,
        group: Group::Support,
        kind: Kind::Generic,
        region_from: None,
        claude_code: true,
        namespaces: &["platform.claude.com"],
    },
    Spec {
        id: "code-site",
        name: "Service.code-site",
        domain: "claude.com",
        mode: Mode::Preferred,
        weight: 10,
        group: Group::Support,
        kind: Kind::Generic,
        region_from: None,
        claude_code: true,
        namespaces: &["claude.com", "www.claude.com"],
    },
    Spec {
        id: "code-updates",
        name: "Service.code-updates",
        domain: "downloads.claude.ai",
        mode: Mode::Preferred,
        weight: 5,
        group: Group::Support,
        kind: Kind::Generic,
        region_from: None,
        claude_code: true,
        namespaces: &["downloads.claude.ai"],
    },
    Spec {
        id: "copilot",
        name: "Service.copilot",
        domain: "copilot.microsoft.com",
        mode: Mode::Off,
        weight: 60,
        group: Group::Web,
        kind: Kind::Generic,
        region_from: None,
        claude_code: false,
        namespaces: &["copilot.microsoft.com", ".copilot.microsoft.com"],
    },
    Spec {
        id: "grok",
        name: "Service.grok",
        domain: "grok.com",
        mode: Mode::Off,
        weight: 60,
        group: Group::Web,
        kind: Kind::Generic,
        region_from: None,
        claude_code: false,
        namespaces: &["grok.com", ".grok.com", "x.ai", ".x.ai"],
    },
    Spec {
        id: "github-copilot",
        name: "Service.github-copilot",
        domain: "api.githubcopilot.com",
        mode: Mode::Preferred,
        weight: 30,
        group: Group::Support,
        kind: Kind::Generic,
        region_from: None,
        claude_code: false,
        namespaces: &[
            "githubcopilot.com",
            ".githubcopilot.com",
            "copilot-proxy.githubusercontent.com",
        ],
    },
    Spec {
        id: "cursor",
        name: "Service.cursor",
        domain: "api2.cursor.sh",
        mode: Mode::Preferred,
        weight: 30,
        group: Group::Support,
        kind: Kind::Generic,
        region_from: None,
        claude_code: false,
        namespaces: &["cursor.sh", ".cursor.sh", "cursor.com", ".cursor.com"],
    },
];

/// The built-in services with their default modes.
pub fn built_in() -> Vec<Service> {
    SPECS
        .iter()
        .map(|s| Service {
            id: s.id.to_string(),
            name: s.name.to_string(),
            domain: s.domain.to_string(),
            mode: s.mode,
            weight: s.weight,
            group: s.group,
            kind: s.kind,
            region_from: s.region_from.map(str::to_string),
            claude_code: s.claude_code,
            checks: checks_for(s.id),
            namespaces: s.namespaces.iter().map(|n| n.to_string()).collect(),
        })
        .collect()
}

pub fn custom_id(domain: &str) -> String {
    format!("{CUSTOM_PREFIX}{domain}")
}

/// A user-added domain: checked strictly and routed with its subdomains.
pub fn custom(domain: &str, mode: Mode) -> Service {
    Service {
        id: custom_id(domain),
        name: domain.to_string(),
        domain: domain.to_string(),
        mode,
        weight: 100,
        group: Group::Custom,
        kind: Kind::Strict,
        region_from: None,
        claude_code: false,
        checks: vec![Check::new("/", 65536)],
        namespaces: vec![domain.to_string(), format!(".{domain}")],
    }
}

/// Finds a service whose names contain `domain` or are contained in it.
pub fn find_overlap<'a>(domain: &str, services: &'a [Service]) -> Option<&'a Service> {
    services.iter().find(|s| {
        s.namespaces
            .iter()
            .chain(std::iter::once(&s.domain))
            .any(|n| crate::domain::overlaps(n, domain))
    })
}

/// The services that decide whether a resolver is usable at all: the checked web and user-added
/// services, or every checked service when all of those are off.
pub fn gating(services: &[Service]) -> Vec<&Service> {
    let active: Vec<&Service> = services.iter().filter(|s| s.mode != Mode::Off).collect();
    let gating: Vec<&Service> = active
        .iter()
        .copied()
        .filter(|s| matches!(s.group, Group::Web | Group::Custom))
        .collect();
    if gating.is_empty() { active } else { gating }
}

/// The services to probe: every checked one plus switched-off services a checked one takes its
/// region from.
pub fn probed(services: &[Service]) -> Vec<&Service> {
    let active: Vec<&Service> = services.iter().filter(|s| s.mode != Mode::Off).collect();
    let mut result = active.clone();
    for s in services.iter().filter(|s| s.mode == Mode::Off) {
        if active
            .iter()
            .any(|a| a.region_from.as_deref() == Some(s.id.as_str()))
        {
            result.push(s);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_table() {
        let table = built_in();
        assert_eq!(table.len(), 13);
        let ids: Vec<&str> = table.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids[..3], ["chatgpt", "claude", "gemini"]);
        assert!(
            table
                .iter()
                .all(|s| !s.checks.is_empty() && !s.namespaces.is_empty())
        );
        assert_eq!(table[2].checks.len(), 1);
        assert_eq!(table[4].checks[0].headers.len(), 2);
        assert_eq!(Mode::parse("Off"), Some(Mode::Off));
        assert_eq!(Mode::parse("off"), None);
        for mode in [Mode::Required, Mode::Preferred, Mode::Off] {
            assert_eq!(Mode::parse(mode.name()), Some(mode));
        }
    }

    #[test]
    fn custom_services_and_overlap() {
        let table = built_in();
        let c = custom("perplexity.ai", Mode::Required);
        assert_eq!(c.id, "custom-perplexity.ai");
        assert_eq!(c.namespaces, vec!["perplexity.ai", ".perplexity.ai"]);
        assert_eq!(
            find_overlap("chat.openai.com", &table).map(|s| s.id.as_str()),
            Some("chatgpt")
        );
        assert_eq!(
            find_overlap("google.com", &table).map(|s| s.id.as_str()),
            Some("gemini")
        );
        assert!(find_overlap("perplexity.ai", &table).is_none());
    }

    #[test]
    fn gating_and_probed_sets() {
        let mut table = built_in();
        let ids = |list: Vec<&Service>| list.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(gating(&table)), ["chatgpt", "claude", "gemini"]);
        for s in table.iter_mut().filter(|s| s.group == Group::Web) {
            s.mode = Mode::Off;
        }
        assert_eq!(gating(&table).len(), 8);
        table[2].mode = Mode::Preferred;
        table[5].mode = Mode::Off;
        assert!(ids(probed(&table)).contains(&"gemini-api".to_string()));
        assert!(!ids(probed(&table)).contains(&"chatgpt".to_string()));
    }
}
