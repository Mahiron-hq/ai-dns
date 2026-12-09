//! Chooses the primary and secondary resolver and routes for services the primary cannot open.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::evaluate::Candidate;
use crate::services::{Mode, Service};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub service_id: String,
    pub namespaces: Vec<String>,
    pub servers: Vec<IpAddr>,
    pub provider: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pinned {
    NotSet,
    Used,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub primary: Candidate,
    pub secondary: Option<Candidate>,
    pub routes: Vec<Route>,
    /// Required services the plan leaves uncovered.
    pub missing: Vec<String>,
    pub pinned: Pinned,
}

impl Plan {
    pub fn servers(&self) -> Vec<IpAddr> {
        std::iter::once(self.primary.address)
            .chain(self.secondary.as_ref().map(|s| s.address))
            .collect()
    }

    /// The candidates whose DoH templates the plan uses.
    pub fn doh_candidates<'a>(&'a self, all: &'a [Candidate]) -> Vec<&'a Candidate> {
        let mut used: Vec<IpAddr> = self.servers();
        for route in &self.routes {
            used.extend(route.servers.iter().copied());
        }
        let mut result: Vec<&Candidate> = Vec::new();
        for address in used {
            let found = if address == self.primary.address {
                Some(&self.primary)
            } else {
                all.iter().find(|c| c.address == address)
            };
            if let Some(c) = found
                && c.doh_template.is_some()
                && !result.iter().any(|r| r.address == c.address)
            {
                result.push(c);
            }
        }
        result
    }
}

/// Picks the plan, or None when no candidate opens any gating service.
/// `routes_allowed` is false when the platform cannot send different names to different servers.
pub fn select(
    candidates: &[Candidate],
    services: &[Service],
    routes_allowed: bool,
    pinned_provider: &str,
) -> Option<Plan> {
    let active: Vec<&Service> = services.iter().filter(|s| s.mode != Mode::Off).collect();
    let required: Vec<&Service> = active
        .iter()
        .copied()
        .filter(|s| s.mode == Mode::Required)
        .collect();
    let mut ranked: Vec<&Candidate> = candidates.iter().collect();
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
    let good: Vec<&Candidate> = ranked.iter().copied().filter(|c| c.gating_ok > 0).collect();
    let first_good = *good.first()?;

    let complete: Vec<&Candidate> = good
        .iter()
        .copied()
        .filter(|c| required.iter().all(|s| c.works(&s.id)))
        .collect();
    let mut pinned = Pinned::NotSet;
    let mut primary = None;
    if !pinned_provider.is_empty() {
        primary = complete
            .iter()
            .copied()
            .find(|c| c.provider.id == pinned_provider);
        pinned = if primary.is_some() {
            Pinned::Used
        } else {
            Pinned::Failed
        };
    }
    let primary = primary
        .or_else(|| complete.first().copied())
        .unwrap_or(first_good);

    // Windows may ask either server, so a backup must open exactly what the primary opens.
    let secondary = good
        .iter()
        .copied()
        .find(|c| c.address != primary.address && c.mask == primary.mask);

    let mut routes = Vec::new();
    let mut used: Vec<String> = Vec::new();
    if routes_allowed {
        for service in &active {
            if primary.works(&service.id) {
                continue;
            }
            let alternatives: Vec<&Candidate> = ranked
                .iter()
                .copied()
                .filter(|c| c.works(&service.id))
                .take(2)
                .collect();
            let namespaces: Vec<String> = service
                .namespaces
                .iter()
                .filter(|n| !used.contains(n))
                .cloned()
                .collect();
            if alternatives.is_empty() || namespaces.is_empty() {
                continue;
            }
            used.extend(namespaces.iter().cloned());
            routes.push(Route {
                service_id: service.id.clone(),
                namespaces,
                servers: alternatives.iter().map(|c| c.address).collect(),
                provider: alternatives[0].provider.name.clone(),
            });
        }
    }
    let missing = required
        .iter()
        .filter(|s| !primary.works(&s.id) && !routes.iter().any(|r| r.service_id == s.id))
        .map(|s| s.id.clone())
        .collect();
    Some(Plan {
        primary: primary.clone(),
        secondary: secondary.cloned(),
        routes,
        missing,
        pinned,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evaluate::tests::{ip, provider};
    use crate::evaluate::{Reason, Verdict, score};
    use crate::services::built_in;

    fn candidate(
        address: &str,
        provider_id: &str,
        works: &[&str],
        services: &[Service],
        latency: f64,
    ) -> Candidate {
        let mut c = Candidate::new(ip(address), provider(provider_id));
        for s in services {
            let ok = works.contains(&s.id.as_str());
            c.verdicts.insert(
                s.id.clone(),
                Verdict {
                    ok,
                    uncertain: false,
                    reason: Reason::Region,
                    args: vec![],
                    address: None,
                },
            );
        }
        c.dns_ms = Some(latency);
        c.tls_ms = Some(latency);
        score(&mut c, services);
        c
    }

    #[test]
    fn prefers_complete_resolvers_and_routes_the_rest() {
        let services = built_in();
        let a = candidate(
            "1.0.0.1",
            "a",
            &["chatgpt", "gemini", "openai-api"],
            &services,
            10.0,
        );
        let b = candidate("1.0.0.2", "b", &["chatgpt", "claude"], &services, 100.0);
        let c = candidate(
            "1.0.0.3",
            "c",
            &["chatgpt", "claude", "gemini"],
            &services,
            300.0,
        );
        let d = candidate("1.0.0.4", "d", &[], &services, 1.0);
        let all = vec![a, b, c, d];
        let plan = select(&all, &services, true, "").unwrap();
        assert_eq!(plan.primary.address, ip("1.0.0.3"));
        assert!(plan.secondary.is_none());
        assert!(plan.missing.is_empty());
        assert_eq!(plan.pinned, Pinned::NotSet);
        let route_ids: Vec<&str> = plan.routes.iter().map(|r| r.service_id.as_str()).collect();
        assert!(route_ids.contains(&"openai-api"));
        assert_eq!(plan.servers(), vec![ip("1.0.0.3")]);
    }

    #[test]
    fn reports_missing_required_services() {
        let services = built_in();
        let all = vec![candidate("1.0.0.1", "a", &["chatgpt"], &services, 10.0)];
        let plan = select(&all, &services, true, "").unwrap();
        assert_eq!(plan.missing, vec!["claude".to_string()]);
        assert!(plan.secondary.is_none());
        let none = vec![candidate("1.0.0.1", "a", &[], &services, 10.0)];
        assert!(select(&none, &services, true, "").is_none());
    }

    #[test]
    fn routes_and_pins() {
        let services = built_in();
        let a = candidate("1.0.0.1", "a", &["chatgpt"], &services, 10.0);
        let b = candidate("1.0.0.2", "b", &["claude"], &services, 10.0);
        let all = vec![a, b];
        let routed = select(&all, &services, true, "").unwrap();
        assert!(routed.missing.is_empty());
        assert_eq!(routed.routes[0].service_id, "claude");
        let unrouted = select(&all, &services, false, "").unwrap();
        assert!(unrouted.routes.is_empty() && unrouted.missing.len() == 1);

        let x = candidate(
            "1.0.0.5",
            "x",
            &["chatgpt", "claude", "gemini"],
            &services,
            10.0,
        );
        let y = candidate("1.0.0.6", "y", &["chatgpt", "claude"], &services, 500.0);
        let pins = vec![x, y];
        let used = select(&pins, &services, true, "y").unwrap();
        assert_eq!(
            (used.primary.address, used.pinned),
            (ip("1.0.0.6"), Pinned::Used)
        );
        let failed = select(&pins, &services, true, "z").unwrap();
        assert_eq!(
            (failed.primary.address, failed.pinned),
            (ip("1.0.0.5"), Pinned::Failed)
        );
    }

    #[test]
    fn backup_must_open_the_same_services() {
        let services = built_in();
        let a = candidate(
            "1.0.0.1",
            "a",
            &["chatgpt", "claude", "gemini"],
            &services,
            10.0,
        );
        let weaker = candidate("1.0.0.2", "b", &["gemini"], &services, 20.0);
        let all = vec![a.clone(), weaker];
        let plan = select(&all, &services, true, "").unwrap();
        assert_eq!(plan.primary.address, ip("1.0.0.1"));
        assert!(plan.secondary.is_none());
        assert_eq!(plan.servers(), vec![ip("1.0.0.1")]);

        let twin = candidate(
            "1.0.0.3",
            "c",
            &["chatgpt", "claude", "gemini"],
            &services,
            30.0,
        );
        let both = vec![a, twin];
        let plan = select(&both, &services, true, "").unwrap();
        assert_eq!(
            plan.secondary.as_ref().map(|s| s.address),
            Some(ip("1.0.0.3"))
        );
    }

    #[test]
    fn doh_candidates_follow_the_plan() {
        let services = built_in();
        let mut a = candidate("1.0.0.1", "a", &["chatgpt", "claude"], &services, 10.0);
        a.doh_template = Some("https://a.example/q".into());
        let mut b = candidate("1.0.0.2", "b", &["chatgpt", "claude"], &services, 20.0);
        b.doh_template = Some("https://b.example/q".into());
        let c = candidate("1.0.0.3", "c", &["gemini"], &services, 30.0);
        let all = vec![a, b, c];
        let plan = select(&all, &services, true, "").unwrap();
        let doh: Vec<IpAddr> = plan
            .doh_candidates(&all)
            .iter()
            .map(|c| c.address)
            .collect();
        assert_eq!(doh, vec![ip("1.0.0.1"), ip("1.0.0.2")]);
    }
}
