//! Applying a plan. Every change is written to the ledger as pending before it is made and
//! confirmed after it; a critical failure rolls back what this run changed.

use std::collections::BTreeSet;
use std::net::IpAddr;

use super::rollback::{self, Summary};
use super::search::Found;
use super::{Deps, HostsChoice, save_ledger};
use crate::hosts::{HostsFile, managed_domains};
use crate::ledger::{Applied, Change, Ledger, RegValue, encode_bytes, sha256_hex};
use crate::platform::{MARK, Platform, PlatformKind, SysError};
use crate::services::Mode;
use crate::settings::{ApplyMode, HostsPolicy, Settings};

/// Registry policies that turn off the browsers' own DNS-over-HTTPS client on Windows.
pub const WINDOWS_POLICIES: &[(&str, &str, PolicyValue)] = &[
    (
        "HKLM:\\SOFTWARE\\Policies\\Google\\Chrome",
        "DnsOverHttpsMode",
        PolicyValue::Off,
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Google\\Chrome",
        "BuiltInDnsClientEnabled",
        PolicyValue::Zero,
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Chromium",
        "DnsOverHttpsMode",
        PolicyValue::Off,
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Chromium",
        "BuiltInDnsClientEnabled",
        PolicyValue::Zero,
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge",
        "DnsOverHttpsMode",
        PolicyValue::Off,
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge",
        "BuiltInDnsClientEnabled",
        PolicyValue::Zero,
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\BraveSoftware\\Brave",
        "DnsOverHttpsMode",
        PolicyValue::Off,
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\BraveSoftware\\Brave",
        "BuiltInDnsClientEnabled",
        PolicyValue::Zero,
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Mozilla\\Firefox\\DNSOverHTTPS",
        "Enabled",
        PolicyValue::Zero,
    ),
    (
        "HKLM:\\SOFTWARE\\Policies\\Mozilla\\Firefox\\DNSOverHTTPS",
        "Locked",
        PolicyValue::One,
    ),
];

/// Managed policy files of Chromium-based browsers on Linux; each gets a file of its own.
pub const LINUX_POLICY_DIRS: &[&str] = &[
    "/etc/opt/chrome/policies/managed",
    "/etc/chromium/policies/managed",
    "/etc/opt/edge/policies/managed",
    "/etc/brave/policies/managed",
];
/// The folders of `dir` that do not exist yet, deepest first.
fn missing_dirs(platform: &dyn Platform, dir: &str) -> Vec<String> {
    let mut missing = Vec::new();
    let mut current = Some(std::path::Path::new(dir));
    while let Some(p) = current {
        let name = p.to_string_lossy();
        if name.is_empty() || name == "/" || platform.key_exists(&name).unwrap_or(true) {
            break;
        }
        missing.push(name.into_owned());
        current = p.parent();
    }
    missing
}

pub const LINUX_POLICY: &[u8] =
    b"{\n  \"DnsOverHttpsMode\": \"off\",\n  \"BuiltInDnsClientEnabled\": false\n}\n";
const POLICY_ROOT: &str = "HKLM:\\SOFTWARE\\Policies";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyValue {
    Off,
    Zero,
    One,
}

impl PolicyValue {
    pub fn value(self) -> RegValue {
        match self {
            PolicyValue::Off => RegValue::String("off".into()),
            PolicyValue::Zero => RegValue::DWord(0),
            PolicyValue::One => RegValue::DWord(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied2 {
    Done {
        problems: usize,
    },
    /// A critical step failed; what this run changed was rolled back.
    RolledBack(Summary),
    /// The user declined the summary of changes.
    Declined,
}

fn s(value: impl ToString) -> String {
    value.to_string()
}

fn list(addresses: &[IpAddr]) -> String {
    addresses
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

struct Run<'r, 'd> {
    deps: &'r mut Deps<'d>,
    ledger: &'r mut Ledger,
    dry_run: bool,
    touched: BTreeSet<String>,
    problems: usize,
}

impl Run<'_, '_> {
    /// Records `change`, performs `action`, confirms. In a dry run only says what would happen.
    fn change(
        &mut self,
        change: Change,
        description: String,
        action: impl FnOnce(&Deps) -> Result<(), SysError>,
    ) -> bool {
        if self.dry_run {
            self.deps.note("DryRun.Skipped", &[description]);
            return true;
        }
        let target = change.target();
        let what = change.what();
        self.ledger.begin(change);
        if let Err(e) = save_ledger(self.deps.platform, self.ledger) {
            self.deps.fail("Apply.LedgerFailed", &[e.to_string()]);
            self.problems += 1;
            return false;
        }
        self.touched.insert(target.clone());
        match action(self.deps) {
            Ok(()) => {
                self.ledger.confirm(&target);
                if let Err(e) = save_ledger(self.deps.platform, self.ledger) {
                    self.deps.fail("Apply.LedgerFailed", &[e.to_string()]);
                    self.problems += 1;
                }
                true
            }
            Err(e) => {
                self.deps.trace(format!("{description}: {e}"));
                self.deps.fail("Apply.Failed", &[what, e.to_string()]);
                self.problems += 1;
                false
            }
        }
    }
}

/// The parents of a policy key that do not exist yet, outermost first.
fn missing_keys(deps: &Deps, key: &str) -> Result<Vec<String>, SysError> {
    let mut missing = Vec::new();
    let mut current = key.to_string();
    while current.len() > POLICY_ROOT.len() && current.starts_with(POLICY_ROOT) {
        if deps.platform.key_exists(&current)? {
            break;
        }
        missing.insert(0, current.clone());
        current.truncate(current.rfind('\\').unwrap_or(0));
    }
    Ok(missing)
}

/// The systemd-resolved drop-in for a plan: only the services' domains in split mode, everything
/// in full mode. DNSSEC and DNS-over-TLS are left as the system has them.
pub fn resolved_drop_in(servers: &[IpAddr], namespaces: &[String], mode: ApplyMode) -> Vec<u8> {
    let domains: Vec<String> = match mode {
        ApplyMode::Full => vec!["~.".into()],
        ApplyMode::Split => managed_domains(namespaces)
            .into_iter()
            .map(|d| format!("~{d}"))
            .collect(),
    };
    format!("# Written by AI-DNS ({MARK}). Run \"ai-dns disable\" to remove it.\n[Resolve]\nDNS={}\nDomains={}\n", servers.iter().map(ToString::to_string).collect::<Vec<_>>().join(" "), domains.join(" "))
        .into_bytes()
}

pub fn resolv_conf(servers: &[IpAddr]) -> Vec<u8> {
    let mut text = format!(
        "# Written by AI-DNS ({MARK}). Run \"ai-dns disable\" to restore the previous file.\n"
    );
    for server in servers {
        text.push_str(&format!("nameserver {server}\n"));
    }
    text.into_bytes()
}

/// What the plan will change, one line each, for the confirmation dialog.
pub fn summary_lines(found: &Found, settings: &Settings, windows: bool) -> Vec<String> {
    let caps_full = found.mode == ApplyMode::Full;
    let mut lines = Vec::new();
    if caps_full {
        for a in &found.adapters {
            lines.push(format!("dns|{}|{}", a.name, list(&found.plan.servers())));
            if windows && settings.system.ipv6 && a.gateway_v6 {
                lines.push(format!("ipv6|{}", a.name));
            }
        }
    } else {
        lines.push(format!("split|{}", list(&found.plan.servers())));
    }
    for r in &found.plan.routes {
        lines.push(format!("route|{}|{}", r.service_id, list(&r.servers)));
    }
    if settings.system.browser_policies {
        lines.push("policies".into());
    }
    lines
}

/// Applies the plan found by search.
pub fn apply(deps: &mut Deps, found: &Found, ledger: &mut Ledger, dry_run: bool) -> Applied2 {
    let settings = &found.settings;
    if settings.confirm_changes
        && !deps.interaction.confirm_changes(&summary_lines(
            found,
            settings,
            deps.platform.capabilities().kind == PlatformKind::Windows,
        ))
    {
        deps.warn("Apply.Declined", &[]);
        return Applied2::Declined;
    }
    let caps = deps.platform.capabilities();
    let servers = found.plan.servers();
    let active_ids: Vec<String> = found
        .adapters
        .iter()
        .map(|a| a.id.to_ascii_lowercase())
        .collect();
    let windows = caps.kind == PlatformKind::Windows;
    let full = found.mode == ApplyMode::Full;
    let ipv6_needed = |gateway_v6: bool| full && windows && settings.system.ipv6 && gateway_v6;

    deps.step("Step.Apply");
    // What earlier runs changed and this plan no longer needs goes back first.
    let use_nrpt = windows && settings.system.nrpt;
    let adapters_now: Vec<(String, bool)> = found
        .adapters
        .iter()
        .map(|a| (a.id.to_ascii_lowercase(), a.gateway_v6))
        .collect();
    let stale = |c: &Change| match c {
        Change::AdapterDns { adapter, .. } => {
            !full || !active_ids.contains(&adapter.to_ascii_lowercase())
        }
        Change::Ipv6Off { adapter, .. } => !adapters_now
            .iter()
            .any(|(id, v6)| id == &adapter.to_ascii_lowercase() && ipv6_needed(*v6)),
        Change::Nrpt { .. } => use_nrpt,
        _ => false,
    };
    // IPv6 that cannot be switched back on stays recorded for the next attempt and does not stop
    // the run; anything else could clash with what comes next.
    let ipv6 = |c: &Change| matches!(c, Change::Ipv6Off { .. });
    let left_over = rollback::rollback(
        deps,
        ledger,
        &|c: &Change| ipv6(c) && stale(c),
        false,
        dry_run,
    );
    let reconciled = rollback::rollback(
        deps,
        ledger,
        &|c: &Change| !ipv6(c) && stale(c),
        false,
        dry_run,
    );
    if !reconciled.clean() {
        return Applied2::RolledBack(reconciled);
    }
    if windows && !settings.system.nrpt {
        let left = deps
            .platform
            .nrpt_rules()
            .unwrap_or_default()
            .iter()
            .filter(|r| r.comment == MARK)
            .count();
        if left > 0 {
            deps.note("Apply.NrptStale", &[s(left)]);
        }
    }

    let mut run = Run {
        deps,
        ledger,
        dry_run,
        touched: BTreeSet::new(),
        problems: left_over.failed,
    };
    let mut critical = false;

    if windows && full {
        for a in &found.adapters {
            let change = Change::AdapterDns {
                adapter: a.id.clone(),
                name: a.name.clone(),
                before_v4: a.static_v4.clone(),
                before_v6: a.static_v6.clone(),
                applied: Some(servers.clone()),
            };
            let (id, v6) = (a.id.clone(), a.static_v6.clone());
            let target_servers = servers.clone();
            if run.change(
                change,
                format!("dns {} = {}", a.name, list(&servers)),
                move |d| d.platform.set_static_dns(&id, &target_servers, &v6),
            ) {
                run.deps.ok("Apply.Dns", &[a.name.clone(), list(&servers)]);
            } else {
                critical = true;
            }
            if ipv6_needed(a.gateway_v6) && a.ipv6_enabled == Some(true) {
                let id = a.id.clone();
                if run.change(
                    Change::Ipv6Off {
                        adapter: a.id.clone(),
                        name: a.name.clone(),
                    },
                    format!("ipv6 off {}", a.name),
                    move |d| d.platform.set_ipv6(&id, false),
                ) {
                    run.deps.ok("Apply.Ipv6Off", std::slice::from_ref(&a.name));
                }
            }
        }
    }

    if use_nrpt {
        let mut rules: Vec<(String, Vec<String>, Vec<IpAddr>)> = Vec::new();
        let mut used: Vec<String> = Vec::new();
        for svc in found.services.iter().filter(|s| s.mode != Mode::Off) {
            let route = found.plan.routes.iter().find(|r| r.service_id == svc.id);
            let targets = match (route, full) {
                (Some(r), _) => r.servers.clone(),
                (None, false) if found.plan.primary.works(&svc.id) => servers.clone(),
                _ => continue,
            };
            let namespaces: Vec<String> = svc
                .namespaces
                .iter()
                .filter(|n| !used.contains(n))
                .cloned()
                .collect();
            if namespaces.is_empty() {
                continue;
            }
            used.extend(namespaces.iter().cloned());
            rules.push((svc.name.clone(), namespaces, targets));
        }
        let mut added = 0;
        for (name, namespaces, targets) in &rules {
            if run.dry_run {
                run.deps.note(
                    "DryRun.Skipped",
                    &[format!(
                        "nrpt {} -> {}",
                        namespaces.join(", "),
                        list(targets)
                    )],
                );
                added += 1;
                continue;
            }
            match run.deps.platform.add_nrpt(namespaces, targets, MARK) {
                Ok(id) => {
                    let change = Change::Nrpt {
                        id,
                        namespaces: namespaces.clone(),
                        servers: targets.clone(),
                    };
                    run.touched.insert(change.target());
                    run.ledger.begin(change.clone());
                    run.ledger.confirm(&change.target());
                    if let Err(e) = save_ledger(run.deps.platform, run.ledger) {
                        run.deps.fail("Apply.LedgerFailed", &[e.to_string()]);
                        run.problems += 1;
                    }
                    run.deps.ok("Apply.Route", &[name.clone(), list(targets)]);
                    added += 1;
                }
                Err(e) => {
                    run.deps
                        .fail("Apply.RouteFailed", &[name.clone(), e.to_string()]);
                    run.problems += 1;
                }
            }
        }
        if !full && added == 0 && !rules.is_empty() {
            critical = true;
        }
    }

    if !windows {
        let path = run.deps.platform.resolver_config_path();
        let namespaces: Vec<String> = found
            .services
            .iter()
            .filter(|s| s.mode != Mode::Off)
            .flat_map(|s| s.namespaces.clone())
            .collect();
        let content = if caps.kind == PlatformKind::LinuxResolved {
            resolved_drop_in(&servers, &namespaces, found.mode)
        } else {
            resolv_conf(&servers)
        };
        // What was there must be known for the rollback; a file that cannot be read is not replaced.
        let platform = run.deps.platform;
        let before = platform.read_link(&path).and_then(|link| match link {
            Some(target) => Ok((None, Some(target))),
            None => platform.read_file(&path).map(|b| (b, None)),
        });
        match before {
            Err(e) => {
                run.deps
                    .fail("Apply.ResolverUnreadable", &[path.clone(), e.to_string()]);
                critical = true;
            }
            Ok((before, before_link)) => {
                if let Some(target) = &before_link {
                    run.deps
                        .note("Apply.ResolverLink", &[path.clone(), target.clone()]);
                }
                let change = Change::File {
                    path: path.clone(),
                    before: before.as_deref().map(encode_bytes),
                    written_sha256: sha256_hex(&content),
                    before_link,
                    created_dirs: vec![],
                };
                let written = content.clone();
                let target_path = path.clone();
                if run.change(change, format!("write {path}"), move |d| {
                    d.platform.write_file(&target_path, &written)?;
                    d.platform.reload_resolver()
                }) {
                    run.deps.ok("Apply.Resolver", &[path, list(&servers)]);
                } else {
                    critical = true;
                }
            }
        }
    }

    if critical {
        let touched = run.touched.clone();
        let deps = run.deps;
        let ledger = run.ledger;
        deps.fail("Apply.Critical", &[]);
        let summary = rollback::rollback(
            deps,
            ledger,
            &|c: &Change| touched.contains(&c.target()),
            false,
            dry_run,
        );
        return Applied2::RolledBack(summary);
    }

    if caps.doh && settings.system.doh {
        let existing: Vec<IpAddr> = run
            .deps
            .platform
            .doh_entries()
            .unwrap_or_default()
            .iter()
            .map(|e| e.address)
            .collect();
        let mut added = Vec::new();
        for (c, template) in found
            .plan
            .doh_candidates(&found.candidates)
            .into_iter()
            .filter_map(|c| c.doh_template.clone().map(|t| (c, t)))
        {
            if existing.contains(&c.address) {
                continue;
            }
            let address = c.address;
            let fallback = !found.intercepted;
            let t = template.clone();
            if run.change(
                Change::Doh {
                    address,
                    template: Some(template.clone()),
                },
                format!("doh {address} {template}"),
                move |d| d.platform.add_doh(address, &t, fallback),
            ) {
                added.push(address);
            }
        }
        if !added.is_empty() {
            run.deps.ok(
                if found.intercepted {
                    "Apply.DohStrict"
                } else {
                    "Apply.Doh"
                },
                &[list(&added)],
            );
        }
    }

    if caps.browser_policies && settings.system.browser_policies {
        let before_problems = run.problems;
        if windows {
            for (key, name, value) in WINDOWS_POLICIES {
                let current = match run.deps.platform.policy(key, name) {
                    Ok(v) => v,
                    Err(e) => {
                        run.deps.fail(
                            "Apply.PolicyFailed",
                            &[format!("{key}\\{name}"), e.to_string()],
                        );
                        run.problems += 1;
                        continue;
                    }
                };
                let applied = value.value();
                if current.as_ref() == Some(&applied)
                    && run
                        .ledger
                        .find(&format!(
                            "policy:{}\\{}",
                            key.to_ascii_lowercase(),
                            name.to_ascii_lowercase()
                        ))
                        .is_none()
                {
                    continue;
                }
                let created = missing_keys(run.deps, key).unwrap_or_default();
                let change = Change::Policy {
                    key: key.to_string(),
                    name: name.to_string(),
                    before: current,
                    applied: applied.clone(),
                    created_keys: created,
                };
                run.change(
                    change,
                    format!("policy {key}\\{name} = {}", applied.display()),
                    move |d| d.platform.set_policy(key, name, &applied),
                );
            }
        } else {
            for dir in LINUX_POLICY_DIRS {
                let path = format!("{dir}/ai-dns.json");
                let before = run.deps.platform.read_file(&path).ok().flatten();
                let change = Change::File {
                    path: path.clone(),
                    before: before.as_deref().map(encode_bytes),
                    written_sha256: sha256_hex(LINUX_POLICY),
                    before_link: None,
                    created_dirs: missing_dirs(run.deps.platform, dir),
                };
                let p = path.clone();
                run.change(change, format!("write {path}"), move |d| {
                    d.platform.write_file(&p, LINUX_POLICY)
                });
            }
        }
        if run.problems == before_problems {
            run.deps.ok("Apply.Browsers", &[]);
        }
    }

    if settings.hosts != HostsPolicy::Keep {
        let namespaces: Vec<String> = found
            .services
            .iter()
            .filter(|s| s.mode != Mode::Off)
            .flat_map(|s| s.namespaces.clone())
            .collect();
        let path = run.deps.platform.hosts_path();
        if let Ok(Some(bytes)) = run.deps.platform.read_file(&path) {
            let mut file = HostsFile::parse(&bytes);
            let entries = file.managed_entries(&managed_domains(&namespaces));
            let (deliberate, blocking): (Vec<_>, Vec<_>) =
                entries.into_iter().partition(|e| e.looks_deliberate());
            let mut lines: Vec<usize> = blocking.iter().map(|e| e.line).collect();
            if !deliberate.is_empty() {
                let choice = if settings.hosts == HostsPolicy::Disable {
                    HostsChoice::Disable
                } else {
                    run.deps.interaction.hosts_entries(&deliberate)
                };
                if choice == HostsChoice::Disable {
                    lines.extend(deliberate.iter().map(|e| e.line));
                } else {
                    run.deps.note("Apply.HostsKept", &[s(deliberate.len())]);
                }
            }
            if !lines.is_empty() {
                let count = file.disable(&lines);
                let content = file.to_bytes();
                let p = path.clone();
                if run.change(
                    Change::HostsMarked,
                    format!("hosts: {count} entries"),
                    move |d| d.platform.write_file(&p, &content),
                ) {
                    run.deps.ok("Apply.Hosts", &[s(count)]);
                }
            }
        }
    }

    if !run.dry_run {
        run.ledger.remember_addresses(found.known.iter().copied());
        run.ledger.applied = Some(Applied {
            time: run.deps.platform.now(),
            mode: if full { "full".into() } else { "split".into() },
            servers: servers.clone(),
            provider: found.plan.primary.provider.name.clone(),
        });
        if let Err(e) = save_ledger(run.deps.platform, run.ledger) {
            run.deps.fail("Apply.LedgerFailed", &[e.to_string()]);
            run.problems += 1;
        }
        if let Err(e) = run.deps.platform.flush_dns() {
            run.deps.warn("Apply.FlushFailed", &[e.to_string()]);
        }
    }
    Applied2::Done {
        problems: run.problems,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::search::search;
    use crate::flow::search::tests::{options, world};
    use crate::flow::tests_support::{TestNet, deps_with};
    use crate::flow::{Collector, Interaction, RequiredChoice, Unattended};
    use crate::hosts::Entry;
    use crate::platform::NrptRule;
    use crate::platform::fake::{FakePlatform, State};

    fn find(platform: &FakePlatform, net: &TestNet, settings: &Settings) -> Found {
        deps_with(platform, net, |d| search(d, settings, options())).unwrap()
    }

    fn run(
        platform: &FakePlatform,
        net: &TestNet,
        found: &Found,
        ledger: &mut Ledger,
        dry_run: bool,
    ) -> Applied2 {
        deps_with(platform, net, |d| apply(d, found, ledger, dry_run))
    }

    #[test]
    fn split_mode_routes_only_the_services() {
        let (platform, net) = world();
        let found = find(&platform, &net, &Settings::default());
        let mut ledger = Ledger::new("PC", "now");
        assert_eq!(
            run(&platform, &net, &found, &mut ledger, false),
            Applied2::Done { problems: 0 }
        );
        let ledger_path = crate::flow::data_file(&platform, crate::flow::LEDGER);
        let state = platform.state.borrow();
        assert!(state.adapters[0].static_v4.is_empty());
        assert_eq!(state.nrpt.len(), 2);
        assert!(state.nrpt.iter().all(|r| r.comment == MARK));
        assert_eq!(state.policies.len(), WINDOWS_POLICIES.len());
        assert!(ledger.records.iter().all(|r| !r.pending));
        assert_eq!(ledger.records.len(), 2 + WINDOWS_POLICIES.len());
        assert_eq!(
            ledger.applied.as_ref().map(|a| a.mode.as_str()),
            Some("split")
        );
        assert!(state.flushes >= 1);
        assert!(state.files.contains_key(&ledger_path));
    }

    #[test]
    fn full_mode_sets_adapters_and_switches_ipv6_off() {
        let (platform, net) = world();
        let mut settings = Settings::default();
        settings.mode = ApplyMode::Full;
        let found = find(&platform, &net, &settings);
        let mut ledger = Ledger::new("PC", "now");
        assert_eq!(
            run(&platform, &net, &found, &mut ledger, false),
            Applied2::Done { problems: 0 }
        );
        {
            let state = platform.state.borrow();
            assert_eq!(state.adapters[0].static_v4, found.plan.servers());
            assert_eq!(state.adapters[0].ipv6_enabled, Some(false));
            assert!(state.nrpt.is_empty());
        }
        // Switching back to split mode returns the adapter and IPv6 first.
        let mut split = found.clone();
        split.mode = ApplyMode::Split;
        assert_eq!(
            run(&platform, &net, &split, &mut ledger, false),
            Applied2::Done { problems: 0 }
        );
        let state = platform.state.borrow();
        assert!(state.adapters[0].static_v4.is_empty());
        assert_eq!(state.adapters[0].ipv6_enabled, Some(true));
        assert_eq!(state.nrpt.len(), 2);
        assert!(ledger.find("dns:{wifi}").is_none());
    }

    #[test]
    fn critical_failure_rolls_back_this_run() {
        let (platform, net) = world();
        let mut settings = Settings::default();
        settings.mode = ApplyMode::Full;
        settings.system.nrpt = false;
        let found = find(&platform, &net, &settings);
        platform
            .state
            .borrow_mut()
            .failing
            .push("set_static_dns".into());
        let mut ledger = Ledger::new("PC", "now");
        assert!(matches!(
            run(&platform, &net, &found, &mut ledger, false),
            Applied2::RolledBack(_)
        ));
        assert!(ledger.is_empty());

        let (platform, net) = world();
        let found = find(&platform, &net, &Settings::default());
        platform.state.borrow_mut().failing.push("add_nrpt".into());
        let mut ledger = Ledger::new("PC", "now");
        assert!(matches!(
            run(&platform, &net, &found, &mut ledger, false),
            Applied2::RolledBack(_)
        ));
        assert!(platform.state.borrow().policies.is_empty());
    }

    #[test]
    fn dry_run_changes_nothing() {
        let (platform, net) = world();
        let found = find(&platform, &net, &Settings::default());
        let before = platform.state.borrow().clone();
        let mut ledger = Ledger::new("PC", "now");
        assert_eq!(
            run(&platform, &net, &found, &mut ledger, true),
            Applied2::Done { problems: 0 }
        );
        let after = platform.state.borrow();
        assert_eq!(
            (
                after.nrpt.clone(),
                after.policies.clone(),
                after.files.clone()
            ),
            (before.nrpt, before.policies, before.files)
        );
        assert!(ledger.is_empty());
    }

    struct Answers(HostsChoice, bool);

    impl Interaction for Answers {
        fn required_failure(&mut self, _: &[String]) -> RequiredChoice {
            RequiredChoice::Exit
        }
        fn hosts_entries(&mut self, _: &[Entry]) -> HostsChoice {
            self.0
        }
        fn confirm_changes(&mut self, lines: &[String]) -> bool {
            assert!(!lines.is_empty());
            self.1
        }
        fn damaged_ledger(&mut self, _: &str) -> bool {
            false
        }
        fn cancelled(&self) -> bool {
            false
        }
    }

    fn apply_with(
        platform: &FakePlatform,
        net: &TestNet,
        found: &Found,
        ledger: &mut Ledger,
        answers: &mut Answers,
    ) -> (Applied2, Collector) {
        let mut reporter = Collector::default();
        let result = {
            let mut deps = Deps {
                platform,
                network: net,
                reporter: &mut reporter,
                interaction: answers,
                bundled_catalog: b"",
                catalog_keys: vec![[0; 32]],
            };
            apply(&mut deps, found, ledger, false)
        };
        (result, reporter)
    }

    #[test]
    fn hosts_entries_and_confirmation() {
        let (platform, net) = world();
        platform.state.borrow_mut().files.insert(
            "hosts".into(),
            b"0.0.0.0 chatgpt.com\n104.18.1.1 claude.ai\n127.0.0.1 localhost\n".to_vec(),
        );
        let mut found = find(&platform, &net, &Settings::default());
        found.settings.confirm_changes = true;
        let mut ledger = Ledger::new("PC", "now");
        let (result, _) = apply_with(
            &platform,
            &net,
            &found,
            &mut ledger,
            &mut Answers(HostsChoice::Keep, false),
        );
        assert_eq!(result, Applied2::Declined);
        let (result, reporter) = apply_with(
            &platform,
            &net,
            &found,
            &mut ledger,
            &mut Answers(HostsChoice::Keep, true),
        );
        assert_eq!(result, Applied2::Done { problems: 0 });
        assert!(reporter.has("Apply.HostsKept"));
        assert_eq!(
            platform.state.borrow().files["hosts"],
            b"# AIDNS-disabled: 0.0.0.0 chatgpt.com\n104.18.1.1 claude.ai\n127.0.0.1 localhost\n"
                .to_vec()
        );
        found.settings.hosts = HostsPolicy::Disable;
        let (_, _) = apply_with(
            &platform,
            &net,
            &found,
            &mut ledger,
            &mut Answers(HostsChoice::Keep, true),
        );
        assert_eq!(
            HostsFile::parse(&platform.state.borrow().files["hosts"]).marked_count(),
            2
        );
        assert!(ledger.find("hosts").is_some());
    }

    #[test]
    fn doh_policies_and_linux() {
        let (platform, net) = world();
        let mut found = find(&platform, &net, &Settings::default());
        found.candidates[0].doh_template = Some("https://dns.alpha.example/q".into());
        found.plan.primary.doh_template = Some("https://dns.alpha.example/q".into());
        found.intercepted = true;
        platform.state.borrow_mut().policies.insert(
            (WINDOWS_POLICIES[0].0.into(), WINDOWS_POLICIES[0].1.into()),
            RegValue::String("off".into()),
        );
        platform.state.borrow_mut().nrpt.push(NrptRule {
            id: "{OLD}".into(),
            namespaces: vec![".x".into()],
            servers: vec![],
            comment: MARK.into(),
        });
        found.settings.system.nrpt = false;
        let mut ledger = Ledger::new("PC", "now");
        let (_, reporter) = apply_with(
            &platform,
            &net,
            &found,
            &mut ledger,
            &mut Answers(HostsChoice::Keep, true),
        );
        assert!(reporter.has("Apply.DohStrict") && reporter.has("Apply.NrptStale"));
        assert!(!platform.state.borrow().doh[0].fallback_to_udp);
        assert_eq!(
            ledger
                .records
                .iter()
                .filter(|r| matches!(r.change, Change::Policy { .. }))
                .count(),
            WINDOWS_POLICIES.len() - 1
        );
        platform.state.borrow_mut().failing.push("policy".into());
        let (_, reporter) = apply_with(
            &platform,
            &net,
            &found,
            &mut ledger,
            &mut Answers(HostsChoice::Keep, true),
        );
        assert!(reporter.has("Apply.PolicyFailed"));

        let linux = FakePlatform::linux(State {
            adapters: vec![crate::flow::search::tests::wifi()],
            ..State::default()
        });
        linux.state.borrow_mut().files.insert(
            "/etc/systemd/resolved.conf.d/ai-dns.conf".into(),
            b"old".to_vec(),
        );
        let mut lfound = find(&linux, &net, &Settings::default());
        lfound.settings.system.browser_policies = true;
        let mut lledger = Ledger::new("PC", "now");
        assert_eq!(
            deps_with(&linux, &net, |d| apply(d, &lfound, &mut lledger, false)),
            Applied2::Done { problems: 0 }
        );
        let content = String::from_utf8(
            linux.state.borrow().files["/etc/systemd/resolved.conf.d/ai-dns.conf"].clone(),
        )
        .unwrap();
        assert!(content.contains("Domains=~chatgpt.com") && !content.contains("DNSSEC"));
        assert_eq!(linux.state.borrow().reloads, 1);
        assert!(
            lledger
                .find("file:/etc/systemd/resolved.conf.d/ai-dns.conf")
                .is_some()
        );

        linux
            .state
            .borrow_mut()
            .failing
            .push("reload_resolver".into());
        let mut failed = Ledger::new("PC", "now");
        assert!(matches!(
            deps_with(&linux, &net, |d| apply(d, &lfound, &mut failed, false)),
            Applied2::RolledBack(_)
        ));
    }

    #[test]
    fn content_builders() {
        let servers = vec!["1.1.1.1".parse().unwrap(), "2.2.2.2".parse().unwrap()];
        let full = String::from_utf8(resolved_drop_in(&servers, &[], ApplyMode::Full)).unwrap();
        assert!(full.contains("DNS=1.1.1.1 2.2.2.2\nDomains=~.\n"));
        assert!(
            String::from_utf8(resolv_conf(&servers))
                .unwrap()
                .ends_with("nameserver 1.1.1.1\nnameserver 2.2.2.2\n")
        );
        assert_eq!(PolicyValue::One.value(), RegValue::DWord(1));
        let (platform, net) = world();
        let mut found = find(&platform, &net, &Settings::default());
        found.mode = ApplyMode::Full;
        let lines = summary_lines(&found, &Settings::default(), true);
        assert!(
            lines[0].starts_with("dns|Wi-Fi|")
                && lines.last().map(String::as_str) == Some("policies")
        );
        found.adapters[0].gateway_v6 = true;
        assert_eq!(
            summary_lines(&found, &Settings::default(), true)[1],
            "ipv6|Wi-Fi"
        );
        assert!(
            !summary_lines(&found, &Settings::default(), false)
                .iter()
                .any(|l| l.starts_with("ipv6|"))
        );
        let _ = Unattended::default();
    }

    #[test]
    fn failures_while_saving_the_record_are_reported() {
        let (platform, net) = world();
        let found = find(&platform, &net, &Settings::default());
        let ledger_path = crate::flow::data_file(&platform, crate::flow::LEDGER);
        for budget in 0..6 {
            let (platform, net) = world();
            platform.state.borrow_mut().write_budget = Some((ledger_path.clone(), budget));
            platform.state.borrow_mut().failing.push("flush_dns".into());
            let mut ledger = Ledger::new("PC", "now");
            let (_, reporter) = apply_with(
                &platform,
                &net,
                &found,
                &mut ledger,
                &mut Answers(HostsChoice::Keep, true),
            );
            assert!(reporter.has("Apply.LedgerFailed"), "budget {budget}");
        }
        let mut ledger = Ledger::new("PC", "now");
        assert_eq!(
            run(&platform, &net, &found, &mut ledger, false),
            Applied2::Done { problems: 0 }
        );
        let budget = 2 + WINDOWS_POLICIES.len() * 2;
        platform.state.borrow_mut().write_budget = Some((ledger_path, budget));
        platform.state.borrow_mut().failing.push("flush_dns".into());
        let (_, reporter) = apply_with(
            &platform,
            &net,
            &found,
            &mut ledger,
            &mut Answers(HostsChoice::Keep, true),
        );
        assert!(reporter.has("Apply.LedgerFailed") && reporter.has("Apply.FlushFailed"));
    }

    #[test]
    fn routes_hosts_and_stale_ownership() {
        let (platform, net) = world();
        let mut found = find(&platform, &net, &Settings::default());
        found.plan.routes.push(crate::plan::Route {
            service_id: found.services[0].id.clone(),
            namespaces: found.services[0].namespaces.clone(),
            servers: vec!["9.9.9.9".parse().unwrap()],
            provider: "Other".into(),
        });
        let mut second = found.services[1].clone();
        second.id = "copy".into();
        let verdict = found.plan.primary.verdicts[&found.services[1].id].clone();
        found.plan.primary.verdicts.insert("copy".into(), verdict);
        found.services.push(second);
        found.plan.primary.doh_template = Some("https://dns.alpha.example/q".into());
        assert!(
            summary_lines(&found, &Settings::default(), true)
                .iter()
                .any(|l| l.starts_with("route|"))
        );
        platform
            .state
            .borrow_mut()
            .files
            .insert("hosts".into(), b"0.0.0.0 chatgpt.com\n".to_vec());
        found.settings.hosts = HostsPolicy::Ask;
        let mut ledger = Ledger::new("PC", "now");
        let (result, reporter) = apply_with(
            &platform,
            &net,
            &found,
            &mut ledger,
            &mut Answers(HostsChoice::Keep, true),
        );
        assert_eq!(result, Applied2::Done { problems: 0 });
        assert!(reporter.has("Apply.Hosts") && reporter.has("Apply.Route"));
        assert!(reporter.has("Apply.Doh"));
        assert!(
            platform
                .state
                .borrow()
                .nrpt
                .iter()
                .any(|r| r.servers == vec!["9.9.9.9".parse::<IpAddr>().unwrap()])
        );

        let mut full = found.clone();
        full.mode = ApplyMode::Full;
        {
            let (platform, net) = world();
            platform.state.borrow_mut().files.insert(
                "hosts".into(),
                b"0.0.0.0 chatgpt.com
"
                .to_vec(),
            );
            platform.state.borrow_mut().failing.push("set_ipv6".into());
            platform.state.borrow_mut().write_budget = Some(("hosts".into(), 0));
            let mut ledger = Ledger::new("PC", "now");
            let (_, reporter) = apply_with(
                &platform,
                &net,
                &full,
                &mut ledger,
                &mut Answers(HostsChoice::Keep, true),
            );
            assert!(!reporter.has("Apply.Ipv6Off") && !reporter.has("Apply.Hosts"));
        }
        platform
            .state
            .borrow_mut()
            .failing
            .push("remove_nrpt".into());
        let (result, _) = apply_with(
            &platform,
            &net,
            &full,
            &mut ledger,
            &mut Answers(HostsChoice::Keep, true),
        );
        assert!(matches!(result, Applied2::RolledBack(_)));
    }

    #[test]
    fn plain_resolv_conf_on_linux() {
        let net = crate::flow::search::tests::world().1;
        let mut linux = FakePlatform::linux(State {
            adapters: vec![crate::flow::search::tests::wifi()],
            ..State::default()
        });
        linux.caps.kind = crate::platform::PlatformKind::LinuxResolvConf;
        linux.caps.split = false;
        let mut found = find(&linux, &net, &Settings::default());
        found.settings.system.browser_policies = true;
        let mut ledger = Ledger::new("PC", "now");
        assert_eq!(
            deps_with(&linux, &net, |d| apply(d, &found, &mut ledger, false)),
            Applied2::Done { problems: 0 }
        );
        let state = linux.state.borrow();
        let path = crate::platform::Platform::resolver_config_path(&linux);
        assert!(String::from_utf8_lossy(&state.files[&path]).contains("nameserver "));
        assert!(
            state
                .files
                .contains_key("/etc/opt/chrome/policies/managed/ai-dns.json")
        );
        let mut answers = Answers(HostsChoice::Keep, true);
        assert_eq!(answers.required_failure(&[]), RequiredChoice::Exit);
        assert!(!answers.damaged_ledger("x") && !answers.cancelled());
    }
    #[test]
    fn a_linked_resolv_conf_comes_back_as_the_link() {
        let net = crate::flow::search::tests::world().1;
        let mut linux = FakePlatform::linux(State {
            adapters: vec![crate::flow::search::tests::wifi()],
            ..State::default()
        });
        linux.caps.kind = crate::platform::PlatformKind::LinuxResolvConf;
        linux.caps.split = false;
        let path = crate::platform::Platform::resolver_config_path(&linux);
        let stub = "../run/systemd/resolve/stub-resolv.conf".to_string();
        linux
            .state
            .borrow_mut()
            .links
            .insert(path.clone(), stub.clone());
        let found = find(&linux, &net, &Settings::default());
        let mut ledger = Ledger::new("PC", "now");
        assert_eq!(
            deps_with(&linux, &net, |d| apply(d, &found, &mut ledger, false)),
            Applied2::Done { problems: 0 }
        );
        assert!(linux.state.borrow().files.contains_key(&path));
        assert!(!linux.state.borrow().links.contains_key(&path));
        let summary = deps_with(&linux, &net, |d| {
            crate::flow::rollback::rollback(d, &mut ledger, &|_| true, false, false)
        });
        assert!(summary.clean());
        let state = linux.state.borrow();
        assert_eq!(state.links.get(&path), Some(&stub));
        assert!(!state.files.contains_key(&path));
    }

    #[test]
    fn policy_folders_made_for_the_files_go_away_with_them() {
        let net = crate::flow::search::tests::world().1;
        let linux = FakePlatform::linux(State {
            adapters: vec![crate::flow::search::tests::wifi()],
            keys: vec!["/etc".into(), "/etc/opt".into(), "/etc/brave".into()],
            ..State::default()
        });
        let mut found = find(&linux, &net, &Settings::default());
        found.settings.system.browser_policies = true;
        let mut ledger = Ledger::new("PC", "now");
        deps_with(&linux, &net, |d| apply(d, &found, &mut ledger, false));
        let made = |l: &Ledger, path: &str| match l.find(&format!("file:{path}/ai-dns.json")) {
            Some(crate::ledger::Record {
                change: Change::File { created_dirs, .. },
                ..
            }) => created_dirs.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            made(&ledger, "/etc/opt/chrome/policies/managed"),
            [
                "/etc/opt/chrome/policies/managed",
                "/etc/opt/chrome/policies",
                "/etc/opt/chrome"
            ]
        );
        assert_eq!(
            made(&ledger, "/etc/brave/policies/managed"),
            ["/etc/brave/policies/managed", "/etc/brave/policies"]
        );
        // The fake has no folders of its own: these stand for the ones the write made.
        for dir in [
            "/etc/opt/chrome",
            "/etc/opt/chrome/policies",
            "/etc/opt/chrome/policies/managed",
        ] {
            linux.state.borrow_mut().keys.push(dir.into());
        }
        deps_with(&linux, &net, |d| {
            crate::flow::rollback::rollback(d, &mut ledger, &|_| true, false, false)
        });
        assert_eq!(
            linux.state.borrow().keys,
            ["/etc", "/etc/opt", "/etc/brave"]
        );
    }

    #[test]
    fn an_unreadable_resolv_conf_is_not_replaced() {
        let net = crate::flow::search::tests::world().1;
        let mut linux = FakePlatform::linux(State {
            adapters: vec![crate::flow::search::tests::wifi()],
            ..State::default()
        });
        linux.caps.kind = crate::platform::PlatformKind::LinuxResolvConf;
        linux.caps.split = false;
        let found = find(&linux, &net, &Settings::default());
        linux.state.borrow_mut().failing.push("read_link".into());
        let path = crate::platform::Platform::resolver_config_path(&linux);
        let mut ledger = Ledger::new("PC", "now");
        let result = deps_with(&linux, &net, |d| apply(d, &found, &mut ledger, false));
        assert!(matches!(result, Applied2::RolledBack(_)));
        assert!(!linux.state.borrow().files.contains_key(&path));
    }
}
