//! Host name validation and normalization of domains typed by the user.

/// Tests a lower-case ASCII host name: labels of letters, digits and inner hyphens, at least two
/// labels, and a final label that is not all digits (so "1.2.3.45" is not a host name).
pub fn is_hostname(name: &str) -> bool {
    if name.is_empty() || name.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = name.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let valid_label = |label: &&str| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let last = labels[labels.len() - 1];
    labels.iter().all(valid_label) && last.len() >= 2 && !last.bytes().all(|b| b.is_ascii_digit())
}

/// The result of normalizing user input: the domain to add and what was removed from the input,
/// so the user can be shown the real scope before confirming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedDomain {
    pub domain: String,
    /// The input contained a scheme, path, port, "*." or "www." that was dropped.
    pub changed: bool,
}

/// Turns input such as "https://www.Example.com:443/path" into "example.com". Internationalized
/// names are converted to their ASCII form. Returns None for anything that is not a domain.
pub fn normalize_user_domain(input: &str) -> Option<NormalizedDomain> {
    let original = input.trim();
    if original.is_empty() {
        return None;
    }
    let mut value = original;
    if let Some(index) = value.find("://") {
        let scheme = &value[..index];
        if !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        {
            value = &value[index + 3..];
        }
    }
    value = value.split(['/', '?', '#']).next().unwrap_or("");
    if let Some(at) = value.rfind('@') {
        value = &value[at + 1..];
    }
    if let Some((host, port)) = value.rsplit_once(':')
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
    {
        value = host;
    }
    let mut host = value.trim_end_matches('.').to_lowercase();
    if let Some(rest) = host.strip_prefix("*.") {
        host = rest.to_string();
    }
    if let Some(rest) = host.strip_prefix("www.") {
        host = rest.to_string();
    }
    let ascii = idna::domain_to_ascii(&host).ok()?;
    if !is_hostname(&ascii) {
        return None;
    }
    let changed = ascii != original;
    Some(NormalizedDomain {
        domain: ascii,
        changed,
    })
}

/// Tests whether `name` is `domain` or a subdomain of it.
pub fn is_within(name: &str, domain: &str) -> bool {
    let name = name.trim_start_matches('.').trim_end_matches('.');
    let domain = domain.trim_start_matches('.').trim_end_matches('.');
    name.eq_ignore_ascii_case(domain)
        || (name.len() > domain.len()
            && name.as_bytes()[name.len() - domain.len() - 1] == b'.'
            && name[name.len() - domain.len()..].eq_ignore_ascii_case(domain))
}

/// Tests whether two names overlap: one is inside the other.
pub fn overlaps(a: &str, b: &str) -> bool {
    is_within(a, b) || is_within(b, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostnames() {
        for good in [
            "chatgpt.com",
            "a-b.example.org",
            "xn--e1afmkfd.xn--p1ai",
            "x1.io",
        ] {
            assert!(is_hostname(good), "{good}");
        }
        for bad in [
            "",
            "localhost",
            "-a.com",
            "a-.com",
            "a..com",
            "A.com",
            "a_b.com",
            "1.2.3.45",
            "a.c",
            &format!("{}.com", "a".repeat(64)),
            &format!("{}a.com", "a.".repeat(126)),
        ] {
            assert!(!is_hostname(bad), "{bad}");
        }
    }

    #[test]
    fn normalizes_user_input() {
        let n = |t: &str| normalize_user_domain(t).map(|d| (d.domain, d.changed));
        assert_eq!(n("perplexity.ai"), Some(("perplexity.ai".into(), false)));
        assert_eq!(
            n("https://www.Example.com:443/path?q#f"),
            Some(("example.com".into(), true))
        );
        assert_eq!(n("*.example.com."), Some(("example.com".into(), true)));
        assert_eq!(
            n("user@mail.example.com"),
            Some(("mail.example.com".into(), true))
        );
        assert_eq!(n("пример.рф"), Some(("xn--e1afmkfd.xn--p1ai".into(), true)));
        assert_eq!(n("://example.com"), None);
        for bad in [
            "",
            "   ",
            "1.2.3.45",
            "http://",
            "localhost",
            "exa mple.com",
            "a..com",
        ] {
            assert_eq!(normalize_user_domain(bad), None, "{bad}");
        }
    }

    #[test]
    fn containment() {
        assert!(is_within("chat.openai.com", "openai.com"));
        assert!(is_within("OpenAI.com.", ".openai.com"));
        assert!(!is_within("notopenai.com", "openai.com"));
        assert!(!is_within("com", "openai.com"));
        assert!(overlaps("openai.com", "api.openai.com"));
        assert!(!overlaps("openai.com", "anthropic.com"));
    }
}
