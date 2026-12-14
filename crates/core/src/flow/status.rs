//! The status action: what AI-DNS has configured and whether each service opens through the
//! system resolver right now. Changes nothing.

use std::collections::HashMap;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use super::search::{
    PROBE_DOMAIN, active_adapters, google_prefixes, read_environment, reference_answers,
};
use super::{Deps, StoreError};
use crate::environment::Environment;
use crate::evaluate::{self, Context, Verdict, check_key};
use crate::ledger::{Applied, Ledger};
use crate::net;
use crate::platform::{MARK, NrptRule};
use crate::probe::{DnsResult, ProbeError};
use crate::services::{Mode, Service, probed};
use crate::settings::Settings;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub id: String,
    pub name: String,
    pub mode: Mode,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdapterStatus {
    pub name: String,
    pub dns: Vec<IpAddr>,
    /// Uses a smart DNS AI-DNS knows.
    pub smart: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub applied: Option<Applied>,
    pub owned_changes: usize,
    /// The ledger could not be read.
    pub ledger_problem: Option<String>,
    pub adapters: Vec<AdapterStatus>,
    pub routes: Vec<NrptRule>,
    pub environment: Environment,
    pub intercepted: bool,
    pub services: Vec<ServiceStatus>,
    pub required_failing: usize,
    /// AI-DNS 2.x or 3.x has changed this system and 4.0 has not taken over yet.
    pub legacy: bool,
    /// What was configured is still configured.
    pub in_place: bool,
    /// VPN or intercepted DNS changed since the plan was applied.
    #[serde(default)]
    pub environment_changed: bool,
}

impl Status {
    pub fn working(&self) -> usize {
        self.services.iter().filter(|s| s.verdict.ok).count()
    }
}

fn s(value: impl ToString) -> String {
    value.to_string()
}

/// Turns the system resolver's answer into the shape the evaluation expects.
pub fn system_answer(result: &Result<Vec<IpAddr>, String>) -> DnsResult {
    match result {
        Err(_) => DnsResult {
            error: ProbeError::Timeout,
            ..DnsResult::default()
        },
        Ok(all) => {
            let v4: Vec<IpAddr> = all.iter().copied().filter(IpAddr::is_ipv4).collect();
            let usable: Vec<IpAddr> = v4.iter().copied().filter(|a| net::is_public(*a)).collect();
            let error = if !usable.is_empty() {
                ProbeError::None
            } else if v4.is_empty() {
                ProbeError::EmptyAnswer
            } else if v4.iter().all(|a| a.is_unspecified() || a.is_loopback()) {
                ProbeError::Blackholed
            } else {
                ProbeError::PrivateAnswer
            };
            DnsResult {
                answered: true,
                rcode: Some(0),
                addresses: usable,
                rtt_ms: None,
                error,
            }
        }
    }
}

/// Checks every service through the system resolver, as applications see it.
pub fn check_services(
    deps: &mut Deps,
    services: &[Service],
    intercepted: bool,
) -> (Vec<ServiceStatus>, Context) {
    let probed_services: Vec<Service> = probed(services).into_iter().cloned().collect();
    let mut domains: Vec<String> = probed_services.iter().map(|s| s.domain.clone()).collect();
    domains.push(PROBE_DOMAIN.to_string());
    let (reference, _) = reference_answers(deps, &domains, intercepted, &[]);
    let names: Vec<String> = probed_services.iter().map(|s| s.domain.clone()).collect();
    let answers = deps.network.system_resolve(&names);
    let mut dns: HashMap<String, DnsResult> = HashMap::new();
    for (svc, answer) in probed_services.iter().zip(&answers) {
        let result = system_answer(answer);
        deps.trace(format!(
            "system dns {} -> {:?} {:?}",
            svc.domain, result.addresses, result.error
        ));
        dns.insert(svc.id.clone(), result);
    }
    let mut context = Context {
        services: probed_services.clone(),
        reference,
        https: HashMap::new(),
        google_prefixes: google_prefixes(),
    };
    let requests: Vec<_> = probed_services
        .iter()
        .flat_map(|svc| {
            dns.get(&svc.id)
                .map(|a| evaluate::requests_for(svc, a))
                .unwrap_or_default()
        })
        .collect();
    for (r, result) in requests.iter().zip(deps.network.https(&requests)) {
        context
            .https
            .insert(check_key(r.address, &r.host, &r.path), result);
    }
    let followups: Vec<_> = probed_services
        .iter()
        .flat_map(|svc| {
            dns.get(&svc.id)
                .map(|a| evaluate::followup_requests(svc, a, &context))
                .unwrap_or_default()
        })
        .collect();
    for (r, result) in followups.iter().zip(deps.network.https(&followups)) {
        context
            .https
            .insert(check_key(r.address, &r.host, &r.path), result);
    }
    let statuses = services
        .iter()
        .filter(|s| s.mode != Mode::Off)
        .map(|svc| ServiceStatus {
            id: svc.id.clone(),
            name: svc.name.clone(),
            mode: svc.mode,
            verdict: evaluate::judge(svc, &dns, &context, 0),
        })
        .collect();
    (statuses, context)
}

/// The state right after an action, without asking the network again: `services` are what the
/// action itself has just checked.
pub fn after_action(
    platform: &dyn crate::platform::Platform,
    ledger: &Ledger,
    services: Vec<ServiceStatus>,
) -> Status {
    let required_failing = services
        .iter()
        .filter(|s| s.mode == Mode::Required && !s.verdict.ok)
        .count();
    let owned = ledger.records.len();
    let legacy = owned == 0 && has_legacy(platform);
    Status {
        applied: ledger.applied.clone(),
        owned_changes: owned,
        ledger_problem: None,
        adapters: Vec::new(),
        routes: Vec::new(),
        environment: Environment::default(),
        intercepted: false,
        services,
        required_failing,
        legacy,
        in_place: true,
        environment_changed: false,
    }
}

fn has_legacy(platform: &dyn crate::platform::Platform) -> bool {
    platform.legacy_dir().is_some_and(|dir| {
        ["backup.json", "state.json"].iter().any(|f| {
            platform
                .read_file(&format!("{dir}/{f}"))
                .ok()
                .flatten()
                .is_some()
        })
    })
}

pub fn status(
    deps: &mut Deps,
    settings: &Settings,
    ledger: Result<&Ledger, &StoreError>,
) -> Status {
    let services = settings.service_table();
    deps.step("Step.StatusConfig");
    let (applied, owned, problem, known) = match ledger {
        Ok(l) => (
            l.applied.clone(),
            l.records.len(),
            None,
            l.known_addresses.clone(),
        ),
        Err(e) => (None, 0, Some(e.to_string()), Vec::new()),
    };
    let legacy = owned == 0 && has_legacy(deps.platform);
    if legacy {
        deps.warn("Status.Legacy", &[]);
    }
    match (&applied, &problem) {
        (_, Some(p)) => deps.warn("Status.LedgerDamaged", std::slice::from_ref(p)),
        (Some(a), None) => deps.ok(
            "Status.Enabled",
            &[
                a.time.clone(),
                a.servers
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
                a.provider.clone(),
            ],
        ),
        (None, None) => deps.note("Status.NotEnabled", &[]),
    }
    let all = deps.platform.adapters().unwrap_or_default();
    let mut adapters = Vec::new();
    for a in active_adapters(&all) {
        let smart = a.dns.iter().any(|d| known.contains(d));
        deps.ok(
            if smart {
                "Status.AdapterSmart"
            } else {
                "Status.Adapter"
            },
            &[
                a.name.clone(),
                a.dns
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
            ],
        );
        adapters.push(AdapterStatus {
            name: a.name,
            dns: a.dns,
            smart,
        });
    }
    let routes: Vec<NrptRule> = deps
        .platform
        .nrpt_rules()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.comment == MARK)
        .collect();
    for r in &routes {
        deps.note(
            "Status.Route",
            &[
                r.namespaces.join(", "),
                r.servers
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
            ],
        );
    }
    let environment = read_environment(deps, &all, &services);
    let intercepted = deps.network.dns_intercepted();
    if intercepted {
        deps.warn("Env.Intercepted", &[]);
    }
    let tunnel = environment.tunnel_default_route.is_some();
    let environment_changed = applied
        .as_ref()
        .is_some_and(|a| a.intercepted != intercepted || a.tunnel != tunnel);
    if environment_changed {
        deps.warn("Env.Changed", &[]);
    }

    deps.step("Step.StatusCheck");
    let (statuses, _) = check_services(deps, &services, intercepted);
    let mut required_failing = 0;
    for st in &statuses {
        let args = vec![
            st.name.clone(),
            format!("Mode.{}", st.mode.name()),
            st.verdict.describe(),
        ];
        if st.verdict.ok && st.verdict.uncertain {
            deps.warn("Status.Uncertain", &args);
        } else if st.verdict.ok {
            deps.ok("Status.Works", &args);
        } else if st.mode == Mode::Required {
            required_failing += 1;
            deps.fail("Status.Fails", &args);
        } else {
            deps.warn("Status.Fails", &args);
        }
    }
    let working = statuses.iter().filter(|s| s.verdict.ok).count();
    let in_place = ledger.is_ok_and(|l| super::actions::still_in_place(deps, l));
    // The last lines answer the first question: is it on, and do the services open.
    match &applied {
        Some(a) if in_place => deps.ok("Status.On", std::slice::from_ref(&a.provider)),
        Some(_) => deps.warn("Status.Disturbed", &[]),
        None if legacy => deps.warn("Status.LegacyOn", &[]),
        None if owned > 0 => deps.warn("Status.Leftovers", &[s(owned)]),
        None => deps.note("Status.Off", &[]),
    }
    let counts = [s(working), s(statuses.len())];
    if required_failing == 0 {
        deps.ok("Status.Summary", &counts);
    } else {
        let key = if applied.is_some() {
            "Status.SummaryRequired"
        } else {
            "Status.SummaryOff"
        };
        deps.warn(key, &counts);
    }
    Status {
        applied,
        owned_changes: owned,
        ledger_problem: problem,
        adapters,
        routes,
        environment,
        intercepted,
        services: statuses,
        required_failing,
        legacy,
        in_place,
        environment_changed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::search::tests::world;
    use crate::flow::tests_support::{TestNet, deps_with};
    use crate::platform::fake::FakePlatform;

    fn ip(t: &str) -> IpAddr {
        t.parse().unwrap()
    }

    #[test]
    fn system_answers() {
        assert_eq!(system_answer(&Err("x".into())).error, ProbeError::Timeout);
        assert_eq!(system_answer(&Ok(vec![])).error, ProbeError::EmptyAnswer);
        assert_eq!(
            system_answer(&Ok(vec![ip("0.0.0.0")])).error,
            ProbeError::Blackholed
        );
        assert_eq!(
            system_answer(&Ok(vec![ip("10.0.0.1")])).error,
            ProbeError::PrivateAnswer
        );
        let ok = system_answer(&Ok(vec![ip("2a00::1"), ip("10.0.0.1"), ip("9.1.1.1")]));
        assert_eq!(
            (ok.error, ok.addresses),
            (ProbeError::None, vec![ip("9.1.1.1")])
        );
    }

    #[test]
    fn the_last_lines_say_whether_it_is_on() {
        let (platform, net) = world();
        let mut ledger = Ledger::new("PC", "now");
        let verdict = |ledger: &Ledger| {
            let mut reporter = crate::flow::Collector::default();
            let mut interaction = crate::flow::Unattended::default();
            let st = {
                let mut deps = Deps {
                    platform: &platform,
                    network: &net,
                    reporter: &mut reporter,
                    interaction: &mut interaction,
                    bundled_catalog: crate::flow::catalog::tests::BUNDLED,
                    catalog_key: crate::flow::tests_support::public_key(),
                };
                status(&mut deps, &Settings::default(), Ok(ledger))
            };
            let keys = [
                "Status.On",
                "Status.Off",
                "Status.Disturbed",
                "Status.LegacyOn",
                "Status.Leftovers",
            ];
            let said: Vec<String> = reporter
                .events
                .iter()
                .filter(|e| keys.contains(&e.key.as_str()))
                .map(|e| e.key.clone())
                .collect();
            (st.in_place, said)
        };
        assert_eq!(verdict(&ledger), (true, vec!["Status.Off".to_string()]));

        let route = crate::ledger::Change::Nrpt {
            id: "{R}".into(),
            namespaces: vec![".chatgpt.com".into()],
            servers: vec![ip("8.8.1.1")],
        };
        ledger.begin(route.clone());
        ledger.confirm(&route.target());
        assert_eq!(verdict(&ledger).1, vec!["Status.Leftovers".to_string()]);

        ledger.applied = Some(Applied {
            time: "t".into(),
            mode: "split".into(),
            servers: vec![ip("8.8.1.1")],
            provider: "Alpha".into(),
            intercepted: false,
            tunnel: false,
        });
        assert_eq!(
            verdict(&ledger),
            (false, vec!["Status.Disturbed".to_string()])
        );
        platform.state.borrow_mut().nrpt.push(NrptRule {
            id: "{R}".into(),
            namespaces: vec![".chatgpt.com".into()],
            servers: vec![ip("8.8.1.1")],
            comment: MARK.into(),
        });
        assert_eq!(verdict(&ledger), (true, vec!["Status.On".to_string()]));

        platform
            .state
            .borrow_mut()
            .files
            .insert("legacy/state.json".into(), b"{}".to_vec());
        assert_eq!(
            verdict(&Ledger::new("PC", "now")).1,
            vec!["Status.LegacyOn".to_string()]
        );
    }

    #[test]
    fn reports_configuration_and_services() {
        let (platform, net) = world();
        net.resolve("chatgpt.com", &["9.1.1.1"]);
        net.resolve("claude.ai", &["10.0.0.1"]);
        let mut ledger = Ledger::new("PC", "now");
        ledger.known_addresses = vec![ip("192.168.0.1")];
        ledger.applied = Some(Applied {
            time: "t".into(),
            mode: "split".into(),
            servers: vec![ip("8.8.1.1")],
            provider: "Alpha".into(),
            intercepted: false,
            tunnel: false,
        });
        platform.state.borrow_mut().nrpt.push(NrptRule {
            id: "{R}".into(),
            namespaces: vec![".chatgpt.com".into()],
            servers: vec![ip("8.8.1.1")],
            comment: MARK.into(),
        });
        platform.state.borrow_mut().nrpt.push(NrptRule {
            id: "{C}".into(),
            namespaces: vec![".corp".into()],
            servers: vec![],
            comment: "corp".into(),
        });
        let st = deps_with(&platform, &net, |d| {
            status(d, &Settings::default(), Ok(&ledger))
        });
        assert!(st.adapters[0].smart);
        assert_eq!(st.routes.len(), 1);
        assert_eq!(st.required_failing, 1);
        assert_eq!(st.working(), 1);
        let chat = st.services.iter().find(|s| s.id == "chatgpt").unwrap();
        assert!(chat.verdict.ok);
        let claude = st.services.iter().find(|s| s.id == "claude").unwrap();
        assert_eq!(claude.verdict.reason, evaluate::Reason::PrivateAnswer);

        net.resolve("claude.ai", &["9.1.1.2"]);
        net.intercepted.set(true);
        let damaged = StoreError::Damaged("ledger.json".into(), "bad".into());
        let st = deps_with(&platform, &net, |d| {
            status(d, &Settings::default(), Err(&damaged))
        });
        assert_eq!(st.required_failing, 0);
        assert!(st.ledger_problem.is_some() && st.intercepted);
        let st = deps_with(&platform, &net, |d| {
            status(d, &Settings::default(), Ok(&Ledger::new("PC", "now")))
        });
        assert!(st.applied.is_none() && !st.adapters[0].smart);
    }

    #[test]
    fn a_vpn_or_interception_change_since_applying_is_noticed() {
        let (platform, net) = world();
        net.resolve("chatgpt.com", &["9.1.1.1"]);
        net.resolve("claude.ai", &["9.1.1.2"]);
        let mut ledger = Ledger::new("PC", "now");
        ledger.known_addresses = vec![ip("192.168.0.1")];
        ledger.applied = Some(Applied {
            time: "t".into(),
            mode: "split".into(),
            servers: vec![ip("8.8.1.1")],
            provider: "Alpha".into(),
            intercepted: false,
            tunnel: false,
        });
        let env = |platform: &FakePlatform, net: &TestNet, ledger: &Ledger| {
            deps_with(platform, net, |d| {
                status(d, &Settings::default(), Ok(ledger))
            })
        };
        assert!(!env(&platform, &net, &ledger).environment_changed);
        platform.state.borrow_mut().routes = vec![crate::platform::Route {
            adapter_id: "{TUN}".into(),
            ..Default::default()
        }];
        let st = env(&platform, &net, &ledger);
        assert!(st.environment_changed && st.environment.tunnel_default_route.is_some());
        platform.state.borrow_mut().routes.clear();
        net.intercepted.set(true);
        assert!(env(&platform, &net, &ledger).environment_changed);
        ledger.applied.as_mut().unwrap().intercepted = true;
        assert!(!env(&platform, &net, &ledger).environment_changed);
    }

    #[test]
    fn legacy_installs_uncertain_services_and_follow_ups() {
        let (platform, net) = world();
        net.resolve("chatgpt.com", &["9.1.1.1"]);
        net.resolve("claude.ai", &["9.1.1.2"]);
        net.resolve("gemini.google.com", &["9.1.1.4"]);
        net.page("9.1.1.4", "gemini.google.com", "/", 200, "<html>");
        net.resolve("example.org", &["9.1.1.3"]);
        for server in crate::flow::search::REFERENCE_RESOLVERS {
            net.answer(server, "example.org", &["9.1.1.3"]);
        }
        net.page("9.1.1.3", "example.org", "/", 200, "<html>");
        net.page("9.1.1.3", "example.org", "/cdn-cgi/trace", 200, "loc=DE");
        net.https
            .borrow_mut()
            .get_mut(&crate::evaluate::check_key(
                ip("9.1.1.3"),
                "example.org",
                "/",
            ))
            .unwrap()
            .headers
            .push(("cf-ray".into(), "1".into()));
        platform
            .state
            .borrow_mut()
            .files
            .insert("legacy/state.json".into(), b"{}".to_vec());
        let mut settings = Settings::default();
        settings
            .custom_services
            .push(crate::settings::CustomService {
                domain: "example.org".into(),
                mode: Mode::Preferred,
            });
        let mut reporter = crate::flow::Collector::default();
        let mut interaction = crate::flow::Unattended::default();
        let st = {
            let mut deps = Deps {
                platform: &platform,
                network: &net,
                reporter: &mut reporter,
                interaction: &mut interaction,
                bundled_catalog: b"",
                catalog_key: [0; 32],
            };
            status(&mut deps, &settings, Ok(&Ledger::new("PC", "now")))
        };
        assert!(st.legacy);
        assert!(reporter.has("Status.Legacy") && reporter.has("Status.Uncertain"));
        assert!(
            net.requests
                .borrow()
                .iter()
                .any(|r| r.contains("/cdn-cgi/trace") && r.contains("example.org"))
        );
    }
}
