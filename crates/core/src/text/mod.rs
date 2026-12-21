//! Localized text. Templates use {0}, {1}...; an argument that is itself a key followed by
//! "|arg|arg" is translated too, and arguments a template has no place for are appended in brackets.

mod en;
mod ru;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    En,
    Ru,
}

impl Lang {
    /// Russian for Russian-speaking systems (and the languages of their neighbours that commonly
    /// read Russian), English otherwise.
    pub fn from_locale(locale: &str) -> Lang {
        let code = locale
            .split(['-', '_', '.'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(code.as_str(), "ru" | "be" | "kk" | "ky" | "tg" | "uk") {
            Lang::Ru
        } else {
            Lang::En
        }
    }

    fn table(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Lang::En => en::TABLE,
            Lang::Ru => ru::TABLE,
        }
    }
}

pub fn template(lang: Lang, key: &str) -> Option<&'static str> {
    lang.table()
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
}

fn render(lang: Lang, key: &str, args: &[String], depth: u8) -> String {
    let Some(template) = template(lang, key) else {
        return std::iter::once(key.to_string())
            .chain(args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
    };
    let args: Vec<String> = args.iter().map(|a| translate_arg(lang, a, depth)).collect();
    fill(template, &args)
}

/// Puts arguments into `{0}`, `{1}`... and appends the ones the template has no place for.
fn fill(template: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut used = vec![false; args.len()];
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '{' {
            let mut digits = String::new();
            while let Some(d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                digits.push(*d);
                chars.next();
            }
            if !digits.is_empty() && chars.peek() == Some(&'}') {
                chars.next();
                let index: usize = digits.parse().unwrap_or(usize::MAX);
                if let Some(value) = args.get(index) {
                    out.push_str(value);
                    used[index] = true;
                }
                continue;
            }
            out.push('{');
            out.push_str(&digits);
            continue;
        }
        out.push(c);
    }
    let extra: Vec<&str> = args
        .iter()
        .zip(&used)
        .filter(|(a, u)| !**u && !a.is_empty())
        .map(|(a, _)| a.as_str())
        .collect();
    if !extra.is_empty() {
        out.push_str(&format!(" ({})", extra.join(", ")));
    }
    out
}

fn translate_arg(lang: Lang, arg: &str, depth: u8) -> String {
    let mut parts = arg.split('|');
    let head = parts.next().unwrap_or("");
    if depth < 3 && template(lang, head).is_some() {
        let rest: Vec<String> = parts.map(str::to_string).collect();
        render(lang, head, &rest, depth + 1)
    } else {
        arg.to_string()
    }
}

/// Renders a key with its arguments.
pub fn format(lang: Lang, key: &str, args: &[String]) -> String {
    render(lang, key, args, 0)
}

pub fn get(lang: Lang, key: &str) -> String {
    format(lang, key, &[])
}

/// The readable names of services, by id; ids without a name (own domains) are shown as they are.
pub fn services(lang: Lang, ids: &[String]) -> String {
    ids.iter()
        .map(|id| match template(lang, &format!("Service.{id}")) {
            Some(name) => name.to_string(),
            None => id.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn keys(lang: Lang) -> Vec<&'static str> {
    lang.table().iter().map(|(k, _)| *k).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(template: &str) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        let bytes = template.as_bytes();
        for i in 0..bytes.len() {
            if bytes[i] == b'{' {
                let digits: String = template[i + 1..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                if !digits.is_empty() && !found.contains(&digits) {
                    found.push(digits);
                }
            }
        }
        found.sort();
        found
    }

    #[test]
    fn tables_match() {
        let en = keys(Lang::En);
        let ru = keys(Lang::Ru);
        let mut sorted = en.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), en.len(), "duplicate keys");
        for key in &en {
            assert!(ru.contains(key), "{key} missing in ru");
            assert_eq!(
                placeholders(template(Lang::En, key).unwrap_or("")),
                placeholders(template(Lang::Ru, key).unwrap_or("")),
                "{key}"
            );
        }
        for key in &ru {
            assert!(en.contains(key), "{key} missing in en");
        }
        for (_, value) in en::TABLE.iter().chain(ru::TABLE) {
            assert!(!value.contains('\u{2014}'), "{value}");
        }
    }

    #[test]
    fn every_key_in_the_code_exists() {
        // Every literal that starts like a key ("Status.", "Gui.", ...) must be one.
        let prefixes: std::collections::BTreeSet<&str> = keys(Lang::En)
            .iter()
            .filter_map(|k| k.split_once('.').map(|(p, _)| p))
            .collect();
        let mut pending = vec![
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../app/src"),
        ];
        let mut missing = Vec::new();
        let mut seen = 0;
        while let Some(path) = pending.pop() {
            if path.is_dir() {
                if !path.ends_with("text") {
                    for entry in std::fs::read_dir(&path).unwrap() {
                        pending.push(entry.unwrap().path());
                    }
                }
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            for literal in source.split('"').skip(1) {
                let key = literal.split('|').next().unwrap_or("");
                let named = key.split_once('.').is_some_and(|(prefix, rest)| {
                    prefixes.contains(prefix)
                        && rest.starts_with(|c: char| c.is_ascii_uppercase())
                        && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
                });
                if named {
                    seen += 1;
                    if template(Lang::En, key).is_none() {
                        missing.push(format!("{}: {key}", path.display()));
                    }
                }
            }
        }
        assert!(seen > 150, "only {seen} keys found");
        for reason in [
            "NoData",
            "DnsNoAnswer",
            "Blackholed",
            "PrivateAnswer",
            "NotChecked",
            "Unreachable",
            "TlsForged",
            "TlsRevoked",
            "TlsBlocked",
            "Stalled",
            "Incomplete",
            "NoHttp",
            "NoCloudflare",
            "RegionBlocked",
            "HttpStatus",
            "Region",
            "GoogleRegionApiOnly",
            "GoogleRegionBlocked",
            "Proxied",
            "DirectGoogle",
            "OpenAiRegion",
            "ApiResponds",
            "AnthropicDirect",
            "AnthropicRegion",
            "NotProxiedStatus",
            "Direct",
            "BlockedStatus",
            "SiteAnswers",
        ] {
            missing.extend(
                template(Lang::En, &format!("Verdict.{reason}"))
                    .is_none()
                    .then(|| reason.to_string()),
            );
        }
        use crate::probe::ProbeError as E;
        for e in [
            E::None,
            E::Timeout,
            E::Blackholed,
            E::PrivateAnswer,
            E::EmptyAnswer,
            E::NxDomain,
            E::Refused,
            E::ServerFailure,
            E::Malformed,
            E::ConnectTimeout,
            E::ConnectRefused,
            E::ConnectFailed,
            E::TlsTimeout,
            E::TlsReset,
            E::TlsFailed,
            E::CertificateInvalid,
            E::CertificateRevoked,
            E::NoResponse,
            E::Stalled,
            E::BadResponse,
            E::Incomplete,
        ] {
            missing.extend(
                template(Lang::En, &format!("ProbeError.{}", e.key()))
                    .is_none()
                    .then(|| e.key().to_string()),
            );
        }
        use crate::dns::AnswerKind as A;
        for (kind, error) in [
            (A::Usable, E::None),
            (A::Blackholed, E::Blackholed),
            (A::PrivateOnly, E::PrivateAnswer),
            (A::Empty, E::EmptyAnswer),
            (A::NxDomain, E::NxDomain),
            (A::Refused, E::Refused),
            (A::ServerFailure, E::ServerFailure),
            (A::Truncated, E::Malformed),
        ] {
            assert_eq!(E::from_answer(kind), error);
        }
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn formats_nested_keys_and_extra_arguments() {
        let args = vec![
            "ChatGPT".to_string(),
            "Mode.Required".to_string(),
            "Verdict.Region|DE".to_string(),
        ];
        assert_eq!(
            format(Lang::En, "Status.Works", &args),
            "ChatGPT (required): works, region DE"
        );
        assert_eq!(
            format(Lang::Ru, "Status.Works", &args),
            "ChatGPT (обязательно): работает, регион DE"
        );
        let unreachable = ["Verdict.Unreachable|9.9.9.9|ProbeError.ConnectTimeout|SYN".to_string()];
        assert_eq!(
            format(
                Lang::En,
                "Plan.CommonReason",
                &["Claude".into(), unreachable[0].clone()]
            ),
            "Claude: most resolvers fail with: address 9.9.9.9 is unreachable: connection timed out (SYN)"
        );
        assert_eq!(
            format(Lang::En, "Unknown.Key", &["a".into()]),
            "Unknown.Key a"
        );
        assert_eq!(
            format(Lang::En, "Trace", &["x".into(), "y".into()]),
            "x (y)"
        );
        assert_eq!(get(Lang::En, "Mode.Off"), "not checked");
        assert_eq!(fill("{a} {1x {0}", &["v".into()]), "{a} {1x v");
        assert_eq!(
            services(Lang::Ru, &["code-updates".into(), "example.org".into()]),
            "Claude Code: обновления, example.org"
        );
        assert_eq!(Lang::from_locale("ru-RU"), Lang::Ru);
        assert_eq!(Lang::from_locale("be_BY.UTF-8"), Lang::Ru);
        assert_eq!(Lang::from_locale("de-DE"), Lang::En);
        assert_eq!(Lang::from_locale(""), Lang::En);
    }

    #[test]
    fn malformed_templates_are_printed_as_is() {
        assert_eq!(
            render(Lang::En, "Trace", &["{x} {1 {".into()], 0),
            "{x} {1 {"
        );
        assert_eq!(translate_arg(Lang::En, "Mode.Off", 3), "Mode.Off");
    }
}
