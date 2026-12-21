//! Finding the best resolver set: environment, catalog, reference answers, DNS and HTTPS probes,
//! verdicts and the plan. Changes nothing on the system.

use std::collections::HashMap;
use std::net::IpAddr;

use super::catalog::{Assembled, Options, Origin, assemble};
use super::{Deps, RequiredChoice};
use crate::catalog::Provider;
use crate::environment::{self, Environment, ToolKind};
use crate::evaluate::{self, Candidate, Context, check_key, median};
use crate::hosts::managed_domains;
use crate::net;
use crate::plan::{self, Pinned, Plan};
use crate::platform::{Adapter, PlatformKind};
use crate::probe::{DnsQuery, DnsResult, Family, HttpsRequest};
use crate::services::{Group, Mode, Service, gating, probed};
use crate::settings::{ApplyMode, Settings};

pub const PROBE_DOMAIN: &str = "ya.ru";
pub const REFERENCE_RESOLVERS: &[&str] = &["77.88.8.8", "77.88.8.1", "8.8.8.8", "1.1.1.1"];
pub const DOH_REFERENCES: &[(&str, &str)] = &[
    ("1.1.1.1", "https://cloudflare-dns.com/dns-query"),
    ("8.8.8.8", "https://dns.google/dns-query"),
    ("77.88.8.8", "https://common.dot.dns.yandex.net/dns-query"),
];
pub const LATENCY_SAMPLES: usize = 3;
pub const MAX_CANDIDATES: usize = 1024;
pub const DOH_PROBE_NAME: &str = "chatgpt.com";
pub const GOOGLE_PREFIXES: &[&str] = &[
    "8.8.4.0/24",
    "8.8.8.0/24",
    "34.64.0.0/10",
    "64.233.160.0/19",
    "66.102.0.0/20",
    "66.249.64.0/19",
    "72.14.192.0/18",
    "74.125.0.0/16",
    "108.177.0.0/17",
    "142.250.0.0/15",
    "172.217.0.0/16",
    "172.253.0.0/16",
    "173.194.0.0/16",
    "209.85.128.0/17",
    "216.58.192.0/19",
    "216.239.32.0/19",
    "2001:4860::/32",
    "2404:6800::/32",
    "2607:f8b0::/32",
    "2800:3f0::/32",
    "2a00:1450::/32",
    "2c0f:fb50::/32",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchOptions {
    pub refresh: bool,
    pub offline: bool,
    /// Nothing is written: no cache, no settings.
    pub read_only: bool,
    pub now: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SearchError {
    #[error("no network connection with a gateway")]
    NoConnection,
    #[error("{0}")]
    Catalog(String),
    #[error("stopped")]
    Cancelled,
    #[error("no resolver opens the required services")]
    NoResolver,
    #[error("required services are unavailable")]
    RequiredExit,
    #[error("{0}")]
    System(String),
}

#[derive(Debug, Clone)]
pub struct Found {
    pub settings: Settings,
    /// The settings were changed by an answer to a question and should be saved.
    pub settings_changed: bool,
    pub services: Vec<Service>,
    pub candidates: Vec<Candidate>,
    pub plan: Plan,
    pub context: Context,
    pub known: Vec<IpAddr>,
    pub environment: Environment,
    pub intercepted: bool,
    pub mode: ApplyMode,
    pub adapters: Vec<Adapter>,
    pub all_adapters: Vec<Adapter>,
}

fn s(value: impl ToString) -> String {
    value.to_string()
}

fn addresses_text(list: &[IpAddr]) -> String {
    list.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The adapters to configure: connected ones with an IPv4 gateway, real ones first.
pub fn active_adapters(all: &[Adapter]) -> Vec<Adapter> {
    let connected: Vec<Adapter> = all
        .iter()
        .filter(|a| a.up && a.gateway_v4)
        .cloned()
        .collect();
    let real: Vec<Adapter> = connected
        .iter()
        .filter(|a| !a.virtual_adapter)
        .cloned()
        .collect();
    if real.is_empty() { connected } else { real }
}

/// Reads the environment and reports what matters.
pub fn read_environment(
    deps: &mut Deps,
    adapters: &[Adapter],
    services: &[Service],
) -> Environment {
    let processes = deps.platform.processes().unwrap_or_default();
    let services_list = deps.platform.services().unwrap_or_default();
    let routes = deps.platform.default_routes().unwrap_or_default();
    let mut env = Environment {
        tools: environment::detect_tools(&processes, &services_list),
        tunnel_default_route: environment::tunnel_route(&routes, adapters),
        local_dns: environment::local_dns(adapters),
        local_proxy: deps.platform.local_proxy(),
        hostlist_overlap: Vec::new(),
    };
    let namespaces: Vec<String> = services
        .iter()
        .filter(|s| s.mode != Mode::Off)
        .flat_map(|s| s.namespaces.clone())
        .collect();
    let domains = managed_domains(&namespaces);
    let lists: Vec<String> = env.tools.iter().flat_map(|t| t.hostlists.clone()).collect();
    for list in lists {
        if let Ok(Some(content)) = deps.platform.read_file(&list) {
            let found = environment::hostlist_matches(&content, &domains);
            if !found.is_empty() {
                env.hostlist_overlap.push((list, found));
            }
        }
    }
    let mut grouped: Vec<(&str, Vec<String>)> = Vec::new();
    for tool in &env.tools {
        let key = match tool.kind {
            ToolKind::Zapret | ToolKind::GoodbyeDpi | ToolKind::ByeDpi | ToolKind::SpoofDpi => {
                "Env.Dpi"
            }
            ToolKind::Vpn => "Env.Vpn",
            ToolKind::DnsProxy => "Env.DnsProxy",
            ToolKind::Warp => "Env.Warp",
        };
        match grouped.iter_mut().find(|(k, _)| *k == key) {
            Some((_, names)) => names.push(tool.name.clone()),
            None => grouped.push((key, vec![tool.name.clone()])),
        }
    }
    for (key, names) in grouped {
        let joined = [names.join(", ")];
        if key == "Env.Vpn" {
            deps.note(key, &joined);
        } else {
            deps.warn(key, &joined);
        }
    }
    for tool in env.tools.iter().filter(|t| t.redirects_dns) {
        deps.warn("Env.DnsRedirect", std::slice::from_ref(&tool.name));
    }
    for (file, domains) in env.hostlist_overlap.clone() {
        deps.warn("Env.Hostlist", &[file, domains.join(", ")]);
    }
    if let Some(name) = env.tunnel_default_route.clone() {
        deps.warn("Env.Tunnel", &[name]);
    }
    if let Some(address) = env.local_proxy.clone() {
        deps.warn("Env.Proxy", &[address]);
    }
    if let Some(name) = env.local_dns.clone() {
        deps.note("Env.LocalDns", &[name]);
    }
    env
}

/// The mode actually used: what the settings ask for, unless the system or the environment rule it out.
pub fn effective_mode(
    deps: &mut Deps,
    requested: ApplyMode,
    settings: &Settings,
    env: &Environment,
) -> ApplyMode {
    let caps = deps.platform.capabilities();
    let split_possible = caps.split && (caps.kind != PlatformKind::Windows || settings.system.nrpt);
    let mode = if !split_possible {
        if requested == ApplyMode::Split {
            deps.note("Mode.SplitUnavailable", &[]);
        }
        ApplyMode::Full
    } else if requested == ApplyMode::Full && env.prefers_split() {
        deps.note("Mode.AutoSplit", &[]);
        ApplyMode::Split
    } else {
        requested
    };
    deps.note(
        if mode == ApplyMode::Split {
            "Mode.Split"
        } else {
            "Mode.Full"
        },
        &[],
    );
    mode
}

fn query(server: IpAddr, name: &str, doh: Option<&str>) -> DnsQuery {
    DnsQuery {
        server,
        name: name.to_string(),
        family: Family::V4,
        doh: doh.map(str::to_string),
    }
}

/// Resolves names through the reference resolvers (over DoH when port 53 is intercepted).
pub fn reference_answers(
    deps: &mut Deps,
    domains: &[String],
    intercepted: bool,
    extra: &[DnsQuery],
) -> (HashMap<String, Vec<IpAddr>>, Vec<DnsResult>) {
    let resolvers: Vec<(IpAddr, Option<&str>)> = if intercepted {
        DOH_REFERENCES
            .iter()
            .filter_map(|(a, t)| a.parse().ok().map(|ip| (ip, Some(*t))))
            .collect()
    } else {
        REFERENCE_RESOLVERS
            .iter()
            .filter_map(|a| a.parse().ok().map(|ip| (ip, None)))
            .collect()
    };
    let mut queries: Vec<DnsQuery> = domains
        .iter()
        .flat_map(|d| resolvers.iter().map(move |(ip, t)| query(*ip, d, *t)))
        .collect();
    let own = queries.len();
    queries.extend(extra.iter().cloned());
    let results = deps.network.dns(&queries);
    let mut reference: HashMap<String, Vec<IpAddr>> = HashMap::new();
    for (q, r) in queries.iter().zip(&results).take(own) {
        if r.ok() {
            let entry = reference.entry(q.name.clone()).or_default();
            for a in &r.addresses {
                if !entry.contains(a) {
                    entry.push(*a);
                }
            }
        }
    }
    (reference, results.into_iter().skip(own).collect())
}

pub fn google_prefixes() -> Vec<(IpAddr, u8)> {
    GOOGLE_PREFIXES
        .iter()
        .filter_map(|p| net::parse_prefix(p))
        .collect()
}

fn most_common_reason(candidates: &[Candidate], service: &str) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for c in candidates {
        if let Some(v) = c.verdicts.get(service) {
            let key = v.describe();
            match counts.iter_mut().find(|(k, _)| *k == key) {
                Some((_, n)) => *n += 1,
                None => counts.push((key, 1)),
            }
        }
    }
    counts
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(k, _)| k)
        .unwrap_or_else(|| "Verdict.NoData".into())
}

fn report_feeds(deps: &mut Deps, assembled: &Assembled) {
    for feed in &assembled.feeds {
        match feed.origin {
            Origin::Remote => deps.ok("Catalog.FeedRemote", &[s(feed.id), s(feed.providers)]),
            Origin::Cache => deps.ok("Catalog.FeedCache", &[s(feed.id), s(feed.providers)]),
            Origin::StaleCache => deps.warn("Catalog.FeedStale", &[s(feed.id), s(feed.providers)]),
            Origin::Unavailable => deps.warn("Catalog.FeedUnavailable", &[s(feed.id)]),
        }
    }
    let addresses: usize = assembled.providers.iter().map(|p| p.ipv4.len()).sum();
    deps.ok(
        "Catalog.Summary",
        &[s(assembled.providers.len()), s(addresses)],
    );
}

fn check_cancel(deps: &Deps) -> Result<(), SearchError> {
    if deps.interaction.cancelled() {
        Err(SearchError::Cancelled)
    } else {
        Ok(())
    }
}

/// Runs the whole search. On success the system is unchanged and the plan is ready to apply.
pub fn search(
    deps: &mut Deps,
    settings: &Settings,
    options: SearchOptions,
) -> Result<Found, SearchError> {
    let mut settings = settings.clone();
    let mut services = settings.service_table();

    deps.step("Step.Prepare");
    let all_adapters = deps
        .platform
        .adapters()
        .map_err(|e| SearchError::System(e.to_string()))?;
    let adapters = active_adapters(&all_adapters);
    if adapters.is_empty() {
        deps.fail("Prepare.NoConnection", &[]);
        return Err(SearchError::NoConnection);
    }
    for a in all_adapters
        .iter()
        .filter(|a| a.up && a.virtual_adapter && !adapters.contains(a))
    {
        deps.note("Prepare.VirtualSkipped", std::slice::from_ref(&a.name));
    }
    for a in &adapters {
        deps.ok(
            "Prepare.CurrentDns",
            &[a.name.clone(), addresses_text(&a.dns)],
        );
    }
    let environment = read_environment(deps, &all_adapters, &services);
    let intercepted = deps.network.dns_intercepted();
    if intercepted {
        deps.warn("Env.Intercepted", &[]);
    }
    let mode = effective_mode(deps, settings.mode, &settings, &environment);
    check_cancel(deps)?;

    deps.step("Step.Catalog");
    let assembled = assemble(
        deps,
        &settings,
        &Options {
            refresh: options.refresh,
            offline: options.offline,
            read_only: options.read_only,
            now: options.now,
        },
    )
    .map_err(SearchError::Catalog)?;
    report_feeds(deps, &assembled);
    let providers: Vec<Provider> = assembled
        .providers
        .iter()
        .filter(|p| !settings.blocked_providers.contains(&p.id))
        .cloned()
        .collect();
    check_cancel(deps)?;

    deps.step("Step.Reference");
    let probed_services: Vec<Service> = probed(&services).into_iter().cloned().collect();
    let mut domains: Vec<String> = probed_services.iter().map(|s| s.domain.clone()).collect();
    domains.push(PROBE_DOMAIN.to_string());
    domains.dedup();
    let discovery_servers: Vec<(IpAddr, Option<&str>)> = if intercepted {
        DOH_REFERENCES
            .iter()
            .take(2)
            .filter_map(|(a, t)| a.parse().ok().map(|ip| (ip, Some(*t))))
            .collect()
    } else {
        REFERENCE_RESOLVERS
            .iter()
            .take(2)
            .filter_map(|a| a.parse().ok().map(|ip| (ip, None)))
            .collect()
    };
    let mut discovery = Vec::new();
    let mut discovery_owner = Vec::new();
    for (index, p) in providers.iter().enumerate() {
        for host in &p.hosts {
            for (server, template) in &discovery_servers {
                discovery.push(query(*server, host, *template));
                discovery_owner.push(index);
            }
        }
    }
    let (reference, discovered) = reference_answers(deps, &domains, intercepted, &discovery);
    let gating_all = gating(&services);
    let referenced = gating_all
        .iter()
        .filter(|s| reference.get(&s.domain).is_some_and(|r| !r.is_empty()))
        .count();
    if referenced == 0 {
        deps.warn("Reference.Intercepted", &[]);
    } else {
        deps.ok("Reference.Received", &[s(referenced), s(gating_all.len())]);
    }

    let mut candidates: Vec<Candidate> = Vec::new();
    let mut excluded = 0;
    let mut push =
        |candidates: &mut Vec<Candidate>, address: IpAddr, provider: &Provider| -> bool {
            if settings
                .blocked_addresses
                .iter()
                .any(|b| IpAddr::V4(*b) == address)
            {
                excluded += 1;
                return false;
            }
            if candidates.len() < MAX_CANDIDATES && !candidates.iter().any(|c| c.address == address)
            {
                candidates.push(Candidate::new(address, provider.clone()));
                return true;
            }
            false
        };
    for p in &providers {
        for a in &p.ipv4 {
            push(&mut candidates, IpAddr::V4(*a), p);
        }
    }
    let mut found_by_name = 0;
    for (result, owner) in discovered.iter().zip(&discovery_owner) {
        for a in result
            .addresses
            .iter()
            .filter(|a| a.is_ipv4() && net::is_public(**a))
        {
            if push(&mut candidates, *a, &providers[*owner]) {
                found_by_name += 1;
            }
        }
    }
    if intercepted {
        candidates.retain(|c| !c.provider.doh.is_empty());
    }
    deps.ok(
        "Reference.Candidates",
        &[s(candidates.len()), s(found_by_name)],
    );
    if excluded > 0 || providers.len() < assembled.providers.len() {
        deps.note(
            "Reference.Excluded",
            &[s(assembled.providers.len() - providers.len()), s(excluded)],
        );
    }
    check_cancel(deps)?;

    deps.step("Step.Probe");
    let template = |c: &Candidate| {
        if intercepted {
            c.provider.doh.first().cloned()
        } else {
            None
        }
    };
    let mut queries = Vec::new();
    let mut owners = Vec::new();
    for (index, c) in candidates.iter().enumerate() {
        let t = template(c);
        for _ in 0..LATENCY_SAMPLES {
            queries.push(query(c.address, PROBE_DOMAIN, t.as_deref()));
            owners.push(index);
        }
    }
    let results = deps.network.dns(&queries);
    let mut rtts: Vec<Vec<f64>> = vec![Vec::new(); candidates.len()];
    for (index, result) in owners.into_iter().zip(results) {
        candidates[index].alive |= result.answered;
        if result.ok()
            && let Some(rtt) = result.rtt_ms
        {
            rtts[index].push(rtt);
        }
    }
    check_cancel(deps)?;
    // Silent servers are not asked about the sites: each of those questions would time out too.
    let mut queries = Vec::new();
    let mut owners = Vec::new();
    for (index, c) in candidates.iter().enumerate().filter(|(_, c)| c.alive) {
        let t = template(c);
        for svc in &probed_services {
            queries.push(query(c.address, &svc.domain, t.as_deref()));
            owners.push((index, svc.id.clone()));
        }
    }
    let results = deps.network.dns(&queries);
    for ((index, id), result) in owners.into_iter().zip(results) {
        candidates[index].dns.insert(id, result);
    }
    for (c, mut samples) in candidates.iter_mut().zip(rtts) {
        c.dns_ms = median(&mut samples);
    }
    let total = candidates.len();
    let mut alive: Vec<Candidate> = candidates.into_iter().filter(|c| c.alive).collect();
    deps.ok("Probe.Alive", &[s(alive.len()), s(total)]);
    if alive.is_empty() {
        deps.fail("Probe.NoneAlive", &[]);
    }
    check_cancel(deps)?;

    deps.step("Step.Https");
    let mut requests: Vec<HttpsRequest> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    for c in &alive {
        for svc in &probed_services {
            if let Some(answer) = c.dns.get(&svc.id) {
                for r in evaluate::requests_for(svc, answer) {
                    let key = check_key(r.address, &r.host, &r.path);
                    if !keys.contains(&key) {
                        keys.push(key);
                        requests.push(r);
                    }
                }
            }
        }
    }
    let doh_queries: Vec<(usize, String, DnsQuery)> = alive
        .iter()
        .enumerate()
        .flat_map(|(i, c)| {
            c.provider
                .doh
                .iter()
                .map(move |t| (i, t.clone(), query(c.address, DOH_PROBE_NAME, Some(t))))
        })
        .collect();
    let mut context = Context {
        services: probed_services.clone(),
        reference,
        https: HashMap::new(),
        google_prefixes: google_prefixes(),
    };
    let https_results = deps.network.https(&requests);
    for (key, r) in keys.iter().zip(https_results) {
        context.https.insert(key.clone(), r);
    }
    let doh_results = deps.network.dns(
        &doh_queries
            .iter()
            .map(|(_, _, q)| q.clone())
            .collect::<Vec<_>>(),
    );
    let mut followups: Vec<HttpsRequest> = Vec::new();
    for c in &alive {
        for svc in &probed_services {
            if let Some(answer) = c.dns.get(&svc.id) {
                for r in evaluate::followup_requests(svc, answer, &context) {
                    let key = check_key(r.address, &r.host, &r.path);
                    if !context.https.contains_key(&key)
                        && !followups
                            .iter()
                            .any(|f| check_key(f.address, &f.host, &f.path) == key)
                    {
                        followups.push(r);
                    }
                }
            }
        }
    }
    for (r, result) in followups.iter().zip(deps.network.https(&followups)) {
        context
            .https
            .insert(check_key(r.address, &r.host, &r.path), result);
    }
    deps.ok(
        "Https.Done",
        &[s(requests.len() + followups.len() + doh_queries.len())],
    );
    for ((index, template, _), result) in doh_queries.iter().zip(&doh_results) {
        if result.ok() && alive[*index].doh_template.is_none() {
            alive[*index].doh_template = Some(template.clone());
        }
    }
    for c in &mut alive {
        evaluate::measure(c, &context);
    }
    alive.sort_by(|a, b| b.score.total_cmp(&a.score));
    for c in &alive {
        let marks: Vec<String> = gating(&services)
            .iter()
            .map(|svc| format!("{}{}", svc.id, if c.works(&svc.id) { "+" } else { "-" }))
            .collect();
        deps.detail(
            "Probe.Row",
            &[
                c.provider.name.clone(),
                c.address.to_string(),
                marks.join(" "),
                format!("{:.0}", c.dns_ms.unwrap_or(0.0) + c.tls_ms.unwrap_or(0.0)),
            ],
        );
    }
    check_cancel(deps)?;

    let caps = deps.platform.capabilities();
    let routes_allowed = caps.per_service_routes && settings.system.nrpt;
    let mut settings_changed = false;
    let mut plan = plan::select(&alive, &services, routes_allowed, &settings.pinned_provider);
    while let Some(p) = plan.as_ref().filter(|p| !p.missing.is_empty()) {
        let missing = p.missing.clone();
        for id in &missing {
            deps.fail(
                "Required.NoResolver",
                &[label(&services, id), most_common_reason(&alive, id)],
            );
        }
        match deps.interaction.required_failure(&missing) {
            RequiredChoice::Exit => return Err(SearchError::RequiredExit),
            RequiredChoice::Remove => {
                settings.remove_checks(&missing);
                deps.ok("Required.Removed", &[]);
            }
            RequiredChoice::Optional => {
                for id in &missing {
                    settings.set_mode(id, Mode::Preferred);
                }
                deps.ok("Required.MadeOptional", &[]);
            }
        }
        settings_changed = true;
        services = settings.service_table();
        for c in &mut alive {
            evaluate::score(c, &services);
        }
        plan = plan::select(&alive, &services, routes_allowed, &settings.pinned_provider);
    }
    let Some(plan) = plan else {
        deps.fail("Plan.NoneWorks", &[]);
        for svc in gating(&services) {
            deps.note(
                "Plan.CommonReason",
                &[svc.name.clone(), most_common_reason(&alive, &svc.id)],
            );
        }
        let filtered = alive.iter().flat_map(|c| c.verdicts.values()).any(|v| {
            matches!(
                v.reason,
                evaluate::Reason::TlsBlocked | evaluate::Reason::TlsForged
            )
        });
        if filtered {
            deps.warn("Plan.SniFiltering", &[]);
        }
        return Err(SearchError::NoResolver);
    };

    deps.ok(
        "Plan.Primary",
        &[
            plan.primary.address.to_string(),
            plan.primary.provider.name.clone(),
        ],
    );
    if let Some(sec) = &plan.secondary {
        deps.ok(
            "Plan.Secondary",
            &[sec.address.to_string(), sec.provider.name.clone()],
        );
    }
    match plan.pinned {
        Pinned::Used => deps.note(
            "Plan.PinnedUsed",
            std::slice::from_ref(&plan.primary.provider.name),
        ),
        Pinned::Failed => deps.warn("Plan.PinnedFailed", &[settings.pinned_provider.clone()]),
        Pinned::NotSet => {}
    }
    for route in &plan.routes {
        deps.ok(
            "Plan.Route",
            &[
                label(&services, &route.service_id),
                addresses_text(&route.servers),
                route.provider.clone(),
            ],
        );
    }
    for svc in services.iter().filter(|s| s.mode != Mode::Off) {
        let routed = plan.routes.iter().any(|r| r.service_id == svc.id);
        if plan.primary.works(&svc.id) || routed {
            if plan
                .primary
                .verdicts
                .get(&svc.id)
                .is_some_and(|v| v.uncertain)
                && !routed
            {
                deps.note("Plan.Uncertain", std::slice::from_ref(&svc.name));
            }
            continue;
        }
        if matches!(svc.group, Group::Web | Group::Custom) || svc.claude_code {
            deps.warn(
                "Plan.NotCovered",
                &[svc.name.clone(), most_common_reason(&alive, &svc.id)],
            );
        }
    }

    let mut known: Vec<IpAddr> = assembled
        .providers
        .iter()
        .flat_map(|p| p.ipv4.iter().map(|a| IpAddr::V4(*a)))
        .collect();
    known.extend(assembled.retired.iter().map(|a| IpAddr::V4(*a)));
    known.extend(alive.iter().map(|c| c.address));
    known.sort();
    known.dedup();
    Ok(Found {
        settings,
        settings_changed,
        services,
        candidates: alive,
        plan,
        context,
        known,
        environment,
        intercepted,
        mode,
        adapters,
        all_adapters,
    })
}

fn label(services: &[Service], id: &str) -> String {
    services
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.name.clone())
        .unwrap_or_else(|| id.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::flow::tests_support::{TestNet, deps_with, ip};
    use crate::flow::{Collector, Interaction, Level, Unattended};
    use crate::hosts::Entry;
    use crate::platform::fake::{FakePlatform, State};
    use crate::platform::{ProcessInfo, Route};
    use crate::probe::{HttpsResult, ProbeError};

    pub fn wifi() -> Adapter {
        Adapter {
            id: "{WIFI}".into(),
            name: "Wi-Fi".into(),
            description: "Intel".into(),
            up: true,
            gateway_v4: true,
            gateway_v6: true,
            virtual_adapter: false,
            dns: vec!["192.168.0.1".parse().unwrap()],
            static_v4: vec![],
            static_v6: vec![],
            ipv6_enabled: Some(true),
        }
    }

    /// A world with two working resolvers from the bundled catalog's provider and one dead.
    pub fn world() -> (FakePlatform, TestNet) {
        let mut tun = wifi();
        tun.id = "{TUN}".into();
        tun.name = "Happ".into();
        tun.virtual_adapter = true;
        let platform = FakePlatform::windows(State {
            adapters: vec![wifi(), tun],
            ..State::default()
        });
        let net = TestNet::default();
        for server in REFERENCE_RESOLVERS {
            net.answer(server, "chatgpt.com", &["104.18.32.47"]);
            net.answer(server, "claude.ai", &["160.79.104.10"]);
            net.answer(server, "gemini.google.com", &["142.250.1.1"]);
            net.answer(server, "dns.alpha.example", &["8.8.1.2"]);
        }
        for resolver in ["8.8.1.1", "8.8.1.2"] {
            net.answer(resolver, PROBE_DOMAIN, &["5.255.255.242"]);
            net.answer(resolver, "chatgpt.com", &["9.1.1.1"]);
            net.answer(resolver, "claude.ai", &["9.1.1.2"]);
            net.answer(resolver, "gemini.google.com", &["142.250.1.1"]);
        }
        net.page("9.1.1.1", "chatgpt.com", "/cdn-cgi/trace", 200, "loc=DE");
        net.page("9.1.1.1", "chatgpt.com", "/", 200, "<html>");
        net.page("9.1.1.2", "claude.ai", "/cdn-cgi/trace", 200, "loc=NL");
        net.page("9.1.1.2", "claude.ai", "/", 200, "<html>");
        (platform, net)
    }

    pub fn options() -> SearchOptions {
        SearchOptions {
            refresh: false,
            offline: true,
            read_only: true,
            now: 100,
        }
    }

    #[test]
    fn finds_a_plan_and_reports_the_world() {
        let (platform, net) = world();
        let found = deps_with(&platform, &net, |d| {
            search(d, &Settings::default(), options())
        })
        .unwrap();
        assert_eq!(found.plan.primary.provider.id, "alpha");
        assert_eq!(found.plan.servers().len(), 2);
        assert_eq!(found.adapters.len(), 1);
        assert_eq!(found.mode, ApplyMode::Split);
        assert!(found.known.contains(&"8.8.9.9".parse().unwrap()));
        assert!(
            found
                .candidates
                .iter()
                .all(|c| c.works("chatgpt") && c.works("claude"))
        );
        assert!(platform.state.borrow().files.is_empty());
        assert!(!found.settings_changed);
    }

    #[test]
    fn silent_servers_are_not_asked_about_the_sites() {
        let (platform, net) = world();
        let silent = "9.9.8.8";
        let mut settings = Settings::default();
        settings.custom_resolvers.push(silent.parse().unwrap());
        let (found, _) = run_with(&platform, &net, &settings, &mut Unattended::default());
        found.unwrap();
        let requests = net.requests.borrow();
        let about = |name: &str| format!("dns {silent} {name}");
        assert!(requests.contains(&about(PROBE_DOMAIN)), "{requests:?}");
        assert!(!requests.contains(&about("chatgpt.com")));
        assert!(requests.contains(&"dns 8.8.1.1 chatgpt.com".to_string()));
    }

    #[test]
    fn reports_events() {
        let (platform, net) = world();
        let mut reporter = Collector::default();
        let mut interaction = Unattended::default();
        let mut deps = Deps {
            platform: &platform,
            network: &net,
            reporter: &mut reporter,
            interaction: &mut interaction,
            bundled_catalog: crate::flow::catalog::tests::BUNDLED,
            catalog_keys: vec![crate::flow::tests_support::public_key()],
        };
        search(&mut deps, &Settings::default(), options()).unwrap();
        for key in [
            "Step.Prepare",
            "Prepare.CurrentDns",
            "Prepare.VirtualSkipped",
            "Mode.Split",
            "Catalog.Summary",
            "Reference.Received",
            "Reference.Candidates",
            "Probe.Alive",
            "Https.Done",
            "Plan.Primary",
            "Plan.Secondary",
        ] {
            assert!(reporter.has(key), "{key}");
        }
    }

    struct Answers {
        choice: RequiredChoice,
        asked: usize,
    }

    impl Interaction for Answers {
        fn required_failure(&mut self, _: &[String]) -> RequiredChoice {
            self.asked += 1;
            self.choice
        }
        fn hosts_entries(&mut self, _: &[Entry]) -> crate::flow::HostsChoice {
            crate::flow::HostsChoice::Keep
        }
        fn confirm_changes(&mut self, _: &[String]) -> bool {
            true
        }
        fn damaged_ledger(&mut self, _: &str) -> bool {
            false
        }
        fn cancelled(&self) -> bool {
            false
        }
    }

    fn run_with(
        platform: &FakePlatform,
        net: &TestNet,
        settings: &Settings,
        interaction: &mut dyn Interaction,
    ) -> (Result<Found, SearchError>, Collector) {
        let mut reporter = Collector::default();
        let result = {
            let mut deps = Deps {
                platform,
                network: net,
                reporter: &mut reporter,
                interaction,
                bundled_catalog: crate::flow::catalog::tests::BUNDLED,
                catalog_keys: vec![crate::flow::tests_support::public_key()],
            };
            search(&mut deps, settings, options())
        };
        (result, reporter)
    }

    #[test]
    fn asks_about_required_services_nobody_opens() {
        let (platform, net) = world();
        let mut settings = Settings::default();
        settings
            .custom_services
            .push(crate::settings::CustomService {
                domain: "perplexity.ai".into(),
                mode: Mode::Required,
            });
        for choice in [RequiredChoice::Remove, RequiredChoice::Optional] {
            let mut answers = Answers { choice, asked: 0 };
            let (result, reporter) = run_with(&platform, &net, &settings, &mut answers);
            let found = result.unwrap();
            assert_eq!(answers.asked, 1);
            assert!(found.settings_changed);
            assert!(reporter.has("Required.NoResolver"));
        }
        let mut exit = Answers {
            choice: RequiredChoice::Exit,
            asked: 0,
        };
        assert_eq!(
            run_with(&platform, &net, &settings, &mut exit).0.err(),
            Some(SearchError::RequiredExit)
        );
    }

    #[test]
    fn failures() {
        let platform = FakePlatform::windows(State::default());
        let net = TestNet::default();
        assert_eq!(
            deps_with(&platform, &net, |d| search(
                d,
                &Settings::default(),
                options()
            ))
            .err(),
            Some(SearchError::NoConnection)
        );
        platform.state.borrow_mut().failing.push("adapters".into());
        assert!(matches!(
            deps_with(&platform, &net, |d| search(
                d,
                &Settings::default(),
                options()
            )),
            Err(SearchError::System(_))
        ));

        let (platform, _) = world();
        let dead = TestNet::default();
        let (result, reporter) = run_with(
            &platform,
            &dead,
            &Settings::default(),
            &mut Unattended::default(),
        );
        assert_eq!(result.err(), Some(SearchError::NoResolver));
        assert!(
            reporter.has("Probe.NoneAlive")
                && reporter.has("Reference.Intercepted")
                && reporter.has("Plan.NoneWorks")
        );

        let (platform, net) = world();
        let stop = Unattended::default();
        stop.stop.set(true);
        let mut stop = stop;
        assert_eq!(
            run_with(&platform, &net, &Settings::default(), &mut stop)
                .0
                .err(),
            Some(SearchError::Cancelled)
        );
        let (result, _) = {
            let mut reporter = Collector::default();
            let mut interaction = Unattended::default();
            let mut deps = Deps {
                platform: &platform,
                network: &net,
                reporter: &mut reporter,
                interaction: &mut interaction,
                bundled_catalog: b"{",
                catalog_keys: vec![[0; 32]],
            };
            (search(&mut deps, &Settings::default(), options()), 0)
        };
        assert!(matches!(result, Err(SearchError::Catalog(_))));
    }

    #[test]
    fn a_running_vpn_client_warns_only_while_it_carries_the_traffic() {
        let level = |reporter: &Collector, key: &str| {
            reporter
                .events
                .iter()
                .find(|e| e.key == key)
                .map(|e| e.level)
        };
        let route = |id: &str, interface_metric: u32| Route {
            adapter_id: id.into(),
            interface_metric,
            ..Route::default()
        };
        let (platform, net) = world();
        {
            let mut state = platform.state.borrow_mut();
            state.processes = vec![ProcessInfo {
                name: "happd.exe".into(),
                command_line: String::new(),
            }];
            state.routes = vec![route("{WIFI}", 55)];
        }
        let settings = Settings::default();
        let (result, reporter) = run_with(&platform, &net, &settings, &mut Unattended::default());
        assert!(result.is_ok());
        assert_eq!(level(&reporter, "Env.Vpn"), Some(Level::Note));
        assert!(!reporter.has("Env.Tunnel") && !reporter.has("Env.Proxy"));

        platform.state.borrow_mut().routes = vec![route("{WIFI}", 55), route("{TUN}", 0)];
        let (_, reporter) = run_with(&platform, &net, &settings, &mut Unattended::default());
        assert_eq!(level(&reporter, "Env.Tunnel"), Some(Level::Warn));

        platform.state.borrow_mut().routes = vec![route("{WIFI}", 55)];
        platform.state.borrow_mut().proxy = Some("127.0.0.1:10808".into());
        let (_, reporter) = run_with(&platform, &net, &settings, &mut Unattended::default());
        assert_eq!(level(&reporter, "Env.Proxy"), Some(Level::Warn));
        assert!(!reporter.has("Env.Tunnel"));
    }

    #[test]
    fn environment_drives_the_mode() {
        let (platform, net) = world();
        platform.state.borrow_mut().processes = vec![ProcessInfo {
            name: "winws.exe".into(),
            command_line: "winws --hostlist=list.txt".into(),
        }];
        platform
            .state
            .borrow_mut()
            .files
            .insert("list.txt".into(), b"chatgpt.com\n".to_vec());
        platform.state.borrow_mut().routes = vec![Route {
            adapter_id: "{TUN}".into(),
            metric: 1,
            ..Route::default()
        }];
        let mut settings = Settings::default();
        settings.mode = ApplyMode::Full;
        let (result, reporter) = run_with(&platform, &net, &settings, &mut Unattended::default());
        assert_eq!(result.unwrap().mode, ApplyMode::Split);
        for key in ["Env.Dpi", "Env.Hostlist", "Env.Tunnel", "Mode.AutoSplit"] {
            assert!(reporter.has(key), "{key}");
        }
        settings.system.nrpt = false;
        let (result, reporter) = run_with(&platform, &net, &settings, &mut Unattended::default());
        assert_eq!(result.unwrap().mode, ApplyMode::Full);
        assert!(reporter.has("Mode.Full"));
        settings.mode = ApplyMode::Split;
        let (_, reporter) = run_with(&platform, &net, &settings, &mut Unattended::default());
        assert!(reporter.has("Mode.SplitUnavailable"));
    }

    #[test]
    fn intercepted_dns_uses_doh() {
        let (platform, net) = world();
        net.intercepted.set(true);
        let (result, reporter) = run_with(
            &platform,
            &net,
            &Settings::default(),
            &mut Unattended::default(),
        );
        assert!(reporter.has("Env.Intercepted"));
        assert_eq!(result.err(), Some(SearchError::NoResolver));
        assert!(net.requests.borrow().iter().any(|r| r.ends_with(" doh")));
    }

    #[test]
    fn intercepted_dns_finds_doh_resolvers() {
        let (platform, net) = world();
        net.intercepted.set(true);
        for (server, _) in DOH_REFERENCES {
            for (name, address) in [
                ("chatgpt.com", "104.18.32.47"),
                ("claude.ai", "160.79.104.10"),
            ] {
                net.doh_answer(server, name, &[address]);
            }
        }
        net.doh_answer("8.8.1.1", PROBE_DOMAIN, &["5.255.255.242"]);
        net.doh_answer("8.8.1.1", "chatgpt.com", &["9.1.1.1"]);
        net.doh_answer("8.8.1.1", "claude.ai", &["9.1.1.2"]);
        let bundle = br#"{"schemaVersion":1,"providers":[{"id":"alpha","ipv4":["8.8.1.1"],"doh":["https://dns.alpha.example/dns-query"]}]}"#;
        let found = crate::flow::tests_support::deps_with_bundle(&platform, &net, bundle, |d| {
            search(d, &Settings::default(), options())
        })
        .unwrap();
        assert!(found.intercepted);
        assert_eq!(
            found.plan.primary.doh_template.as_deref(),
            Some("https://dns.alpha.example/dns-query")
        );
        assert!(found.plan.secondary.is_none());
    }

    #[test]
    fn blocked_and_pinned_settings() {
        let (platform, net) = world();
        let mut settings = Settings::default();
        settings.blocked_addresses = vec!["8.8.1.1".parse().unwrap()];
        settings.pinned_provider = "nobody".into();
        let (result, reporter) = run_with(&platform, &net, &settings, &mut Unattended::default());
        let found = result.unwrap();
        assert_eq!(
            found.plan.primary.address,
            "8.8.1.2".parse::<IpAddr>().unwrap()
        );
        assert!(reporter.has("Reference.Excluded") && reporter.has("Plan.PinnedFailed"));
        settings.blocked_providers = vec!["alpha".into()];
        assert_eq!(
            run_with(&platform, &net, &settings, &mut Unattended::default())
                .0
                .err(),
            Some(SearchError::NoResolver)
        );
    }

    #[test]
    fn every_tool_kind_feed_origin_and_pin_is_reported() {
        let (platform, net) = world();
        {
            let mut state = platform.state.borrow_mut();
            state.processes = [
                "openvpn.exe",
                "wireguard.exe",
                "dnscrypt-proxy.exe",
                "warp-svc.exe",
            ]
            .iter()
            .map(|n| ProcessInfo {
                name: (*n).into(),
                command_line: String::new(),
            })
            .chain(std::iter::once(ProcessInfo {
                name: "goodbyedpi.exe".into(),
                command_line: "goodbyedpi --dns-addr 77.88.8.8".into(),
            }))
            .collect();
            state.services = vec![crate::platform::ServiceInfo {
                name: "GoodbyeDPI".into(),
                running: true,
            }];
            state.adapters[0].dns = vec!["127.0.0.1".parse().unwrap()];
        }
        let mut settings = Settings::default();
        settings.pinned_provider = "alpha".into();
        let (result, reporter) = run_with(&platform, &net, &settings, &mut Unattended::default());
        assert_eq!(result.unwrap().mode, ApplyMode::Split);
        for key in [
            "Env.Vpn",
            "Env.DnsProxy",
            "Env.Warp",
            "Env.Dpi",
            "Env.DnsRedirect",
            "Env.LocalDns",
            "Plan.PinnedUsed",
        ] {
            assert!(reporter.has(key), "{key}");
        }
        assert!(
            reporter
                .events
                .iter()
                .any(|e| e.key == "Env.Vpn" && e.args[0].contains(", "))
        );

        let mut deps_reporter = Collector::default();
        let mut interaction = Unattended::default();
        let mut deps = Deps {
            platform: &platform,
            network: &net,
            reporter: &mut deps_reporter,
            interaction: &mut interaction,
            bundled_catalog: b"",
            catalog_keys: vec![[0; 32]],
        };
        let feeds = [Origin::Remote, Origin::Cache, Origin::StaleCache]
            .into_iter()
            .map(|origin| crate::flow::catalog::FeedResult {
                id: "aidns",
                origin,
                providers: 1,
            })
            .collect();
        report_feeds(
            &mut deps,
            &Assembled {
                providers: Vec::new(),
                retired: Vec::new(),
                feeds,
            },
        );
        for key in [
            "Catalog.FeedRemote",
            "Catalog.FeedCache",
            "Catalog.FeedStale",
        ] {
            assert!(deps_reporter.has(key), "{key}");
        }
        let mut answers = Answers {
            choice: RequiredChoice::Exit,
            asked: 0,
        };
        assert_eq!(answers.hosts_entries(&[]), crate::flow::HostsChoice::Keep);
        assert!(answers.confirm_changes(&[]) && !answers.damaged_ledger("x"));
    }

    #[test]
    fn routes_follow_ups_and_uncertain_services() {
        let (platform, net) = world();
        net.answer("8.8.1.2", "chatgpt.com", &[]);
        for resolver in ["8.8.1.1", "8.8.1.2"] {
            net.answer(resolver, "gemini.google.com", &["9.1.1.4"]);
        }
        net.page("9.1.1.4", "gemini.google.com", "/", 200, "<html>");
        for server in REFERENCE_RESOLVERS {
            net.answer(server, "example.org", &["104.20.1.1"]);
        }
        net.answer("8.8.1.2", "example.org", &["9.1.1.3"]);
        net.page("9.1.1.3", "example.org", "/", 200, "<html>");
        net.page("9.1.1.3", "example.org", "/cdn-cgi/trace", 200, "loc=DE");
        net.https
            .borrow_mut()
            .get_mut(&check_key(ip("9.1.1.3"), "example.org", "/"))
            .unwrap()
            .headers
            .push(("server".into(), "cloudflare".into()));
        let mut settings = Settings::default();
        settings
            .custom_services
            .push(crate::settings::CustomService {
                domain: "example.org".into(),
                mode: Mode::Preferred,
            });
        let (result, reporter) = run_with(&platform, &net, &settings, &mut Unattended::default());
        let found = result.unwrap();
        assert_eq!(found.plan.primary.address, ip("8.8.1.1"));
        assert!(reporter.has("Plan.Route"), "{:?}", found.plan.routes);
        assert!(reporter.has("Plan.Uncertain"));
        assert!(
            net.requests
                .borrow()
                .iter()
                .any(|r| r.contains("/cdn-cgi/trace") && r.contains("example.org"))
        );
    }

    #[test]
    fn filtered_tls_is_named_when_nothing_works() {
        let (platform, net) = world();
        for (address, host) in [("9.1.1.1", "chatgpt.com"), ("9.1.1.2", "claude.ai")] {
            for path in ["/", "/cdn-cgi/trace"] {
                net.https.borrow_mut().insert(
                    check_key(ip(address), host, path),
                    HttpsResult {
                        tcp_ok: true,
                        error: ProbeError::TlsReset,
                        ..HttpsResult::default()
                    },
                );
            }
        }
        let (result, reporter) = run_with(
            &platform,
            &net,
            &Settings::default(),
            &mut Unattended::default(),
        );
        assert_eq!(result.err(), Some(SearchError::NoResolver));
        assert!(reporter.has("Plan.SniFiltering"));
    }
}
