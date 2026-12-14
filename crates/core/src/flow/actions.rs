//! The top-level actions with their exit codes.

use std::net::IpAddr;

use serde_json::Value;

use super::apply::{Applied2, apply};
use super::refresh;
use super::rollback::{everything, rollback};
use super::search::{Found, SearchError, SearchOptions, search};
use super::status::{ServiceStatus, check_services};
use super::{
    Deps, LEDGER, Outcome, SettingsState, StoreError, load_ledger, save_ledger, save_settings,
    set_aside,
};
use crate::evaluate::Candidate;
use crate::hosts::HostsFile;
use crate::ledger::{self, Change, Ledger, Record};
use crate::plan;
use crate::platform::MARK;
use crate::services::{Mode, Service};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Options {
    /// Rank the resolvers and stop: nothing is written.
    pub test_only: bool,
    /// Do every check, log the changes instead of making them.
    pub dry_run: bool,
    /// Download every provider list again.
    pub refresh: bool,
    pub offline: bool,
    /// Disable: also delete commented hosts entries and reset adapters that look configured by
    /// AI-DNS without a record, after confirmation.
    pub full: bool,
    /// Update: keep the current configuration when nothing better is found.
    pub keep_on_failure: bool,
    pub now: u64,
}

fn s(value: impl ToString) -> String {
    value.to_string()
}

/// Reads the ledger, setting a damaged one aside only when the user agrees.
fn open_ledger(deps: &mut Deps, read_only: bool) -> Result<Ledger, Outcome> {
    match load_ledger(deps.platform) {
        Ok(l) => Ok(l),
        Err(StoreError::Damaged(path, problem)) => {
            deps.warn("Ledger.Damaged", &[path, problem.clone()]);
            if read_only || !deps.interaction.damaged_ledger(&problem) {
                deps.fail("Ledger.Stopped", &[]);
                return Err(Outcome::Failure);
            }
            match set_aside(deps.platform, LEDGER) {
                Ok(aside) => {
                    deps.note("Ledger.SetAside", &[aside]);
                    Ok(Ledger::new(
                        &deps.platform.computer_name(),
                        &deps.platform.now(),
                    ))
                }
                Err(e) => {
                    deps.fail("Ledger.Stopped", &[e.to_string()]);
                    Err(Outcome::Failure)
                }
            }
        }
        Err(StoreError::System(e)) => {
            deps.fail("Ledger.Unreadable", &[e.to_string()]);
            Err(Outcome::Failure)
        }
    }
}

/// Takes over what AI-DNS 2.x and 3.x recorded in their data directory, and their NRPT rules and
/// hosts markers, so 4.0 can roll them back.
pub fn adopt_legacy(deps: &mut Deps, ledger: &mut Ledger) -> bool {
    let Some(dir) = deps.platform.legacy_dir() else {
        return false;
    };
    let read = |name: &str| -> Option<Value> {
        let bytes = deps.platform.read_file(&format!("{dir}/{name}")).ok()??;
        serde_json::from_slice(
            bytes
                .strip_prefix(b"\xEF\xBB\xBF".as_slice())
                .unwrap_or(&bytes),
        )
        .ok()
    };
    let backup = read("backup.json");
    let state = read("state.json");
    let mut adopted = ledger::from_legacy(
        backup.as_ref(),
        state.as_ref(),
        &deps.platform.computer_name(),
        &deps.platform.now(),
    );
    for rule in deps
        .platform
        .nrpt_rules()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.comment == MARK)
    {
        let change = Change::Nrpt {
            id: rule.id,
            namespaces: rule.namespaces,
            servers: rule.servers,
        };
        if ledger.find(&change.target()).is_none() && adopted.find(&change.target()).is_none() {
            adopted.records.push(Record {
                change,
                pending: false,
            });
        }
    }
    if let Ok(Some(bytes)) = deps.platform.read_file(&deps.platform.hosts_path())
        && HostsFile::parse(&bytes).marked_count() > 0
        && adopted.find("hosts").is_none()
        && ledger.find("hosts").is_none()
    {
        adopted.records.push(Record {
            change: Change::HostsMarked,
            pending: false,
        });
    }
    if adopted.is_empty() {
        return false;
    }
    let count = adopted.records.len();
    for record in adopted.records {
        if ledger.find(&record.change.target()).is_none() {
            ledger.records.push(record);
        }
    }
    ledger.remember_addresses(adopted.known_addresses);
    deps.note("Legacy.Adopted", &[s(count)]);
    true
}

/// Whether what the ledger says was configured is still configured.
pub(crate) fn still_in_place(deps: &Deps, ledger: &Ledger) -> bool {
    ledger.records.iter().all(|r| match &r.change {
        Change::AdapterDns {
            adapter,
            applied: Some(applied),
            ..
        } => deps
            .platform
            .adapters()
            .unwrap_or_default()
            .iter()
            .find(|a| a.id.eq_ignore_ascii_case(adapter))
            .is_none_or(|a| {
                applied
                    .iter()
                    .all(|ip| !ip.is_ipv4() || a.static_v4.contains(ip))
            }),
        Change::Nrpt { id, .. } => deps
            .platform
            .nrpt_rules()
            .unwrap_or_default()
            .iter()
            .any(|rule| rule.id.eq_ignore_ascii_case(id)),
        Change::File {
            path,
            written_sha256,
            ..
        } => deps
            .platform
            .read_file(path)
            .ok()
            .flatten()
            .is_some_and(|bytes| ledger::sha256_hex(&bytes) == *written_sha256),
        _ => true,
    })
}

/// Enable on a system where it is already on and works changes nothing; Update picks again.
fn already_working(
    deps: &mut Deps,
    state: &SettingsState,
    ledger: &Ledger,
    verified: &mut Vec<ServiceStatus>,
) -> bool {
    let Some(applied) = ledger.applied.clone() else {
        return false;
    };
    if !still_in_place(deps, ledger) {
        deps.warn("Enable.Disturbed", &[]);
        return false;
    }
    deps.step("Step.AlreadyOn");
    let intercepted = deps.network.dns_intercepted();
    let (statuses, _) = check_services(deps, &state.settings.service_table(), intercepted);
    let broken = statuses
        .iter()
        .filter(|s| s.mode == Mode::Required && !s.verdict.ok)
        .count();
    if broken == 0 {
        *verified = statuses;
        deps.ok("Enable.AlreadyOn", &[applied.provider]);
        true
    } else {
        deps.warn("Enable.OnButBroken", &[s(broken)]);
        false
    }
}

/// The system takes a moment to start using new rules.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 0 } else { 3 });

/// The check after applying; what did not open at once gets one more try.
fn verify(deps: &mut Deps, services: &[Service], intercepted: bool) -> Vec<ServiceStatus> {
    let (mut statuses, _) = check_services(deps, services, intercepted);
    let failed: Vec<Service> = services
        .iter()
        .filter(|s| statuses.iter().any(|st| st.id == s.id && !st.verdict.ok))
        .cloned()
        .collect();
    if failed.is_empty() {
        return statuses;
    }
    std::thread::sleep(SETTLE);
    let (again, _) = check_services(deps, &failed, intercepted);
    for st in &mut statuses {
        if let Some(better) = again.iter().find(|a| a.id == st.id && a.verdict.ok) {
            st.clone_from(better);
        }
    }
    statuses
}

fn search_options(options: &Options) -> SearchOptions {
    SearchOptions {
        refresh: options.refresh,
        offline: options.offline,
        read_only: options.test_only || options.dry_run,
        now: options.now,
    }
}

/// Enable: find, apply and verify. Update is the same with fresh lists and `keep_on_failure`.
pub fn enable(deps: &mut Deps, state: &mut SettingsState, options: Options) -> Outcome {
    enable_report(deps, state, options, &mut Vec::new())
}

/// Enable that also hands over the final check of the services, when it got that far.
pub fn enable_report(
    deps: &mut Deps,
    state: &mut SettingsState,
    options: Options,
    verified: &mut Vec<ServiceStatus>,
) -> Outcome {
    let read_only = options.test_only || options.dry_run;
    if options.test_only {
        deps.warn("Enable.TestOnly", &[]);
    }
    if options.dry_run {
        deps.warn("DryRun.Active", &[]);
    }
    let mut ledger = match open_ledger(deps, options.test_only) {
        Ok(l) => l,
        Err(outcome) => return outcome,
    };
    if !options.test_only {
        let adopted = adopt_legacy(deps, &mut ledger);
        if ledger.records.iter().any(|r| r.pending) {
            deps.warn("Ledger.Interrupted", &[]);
            let pending: Vec<String> = ledger
                .records
                .iter()
                .filter(|r| r.pending)
                .map(|r| r.change.target())
                .collect();
            let summary = rollback(
                deps,
                &mut ledger,
                &|c: &Change| pending.contains(&c.target()),
                false,
                options.dry_run,
            );
            if !summary.clean() {
                return Outcome::Interrupted;
            }
        }
        // Update comes with keep_on_failure and always picks again.
        if !adopted
            && !options.dry_run
            && !options.keep_on_failure
            && already_working(deps, state, &ledger, verified)
        {
            return Outcome::Success;
        }
    }

    let found = match search(deps, &state.settings, search_options(&options)) {
        Ok(found) => found,
        Err(error) => {
            let outcome = match error {
                SearchError::Cancelled => Outcome::Cancelled,
                SearchError::NoResolver | SearchError::RequiredExit => Outcome::NoResolver,
                SearchError::NoConnection | SearchError::Catalog(_) | SearchError::System(_) => {
                    Outcome::Failure
                }
            };
            if outcome == Outcome::NoResolver
                && !read_only
                && !options.keep_on_failure
                && ledger.applied.is_some()
            {
                deps.warn("Recovery.Restoring", &[]);
                let summary = rollback(deps, &mut ledger, &everything, false, false);
                if let Err(e) = save_ledger(deps.platform, &ledger) {
                    deps.fail("Apply.LedgerFailed", &[e.to_string()]);
                }
                deps.note(
                    if summary.clean() {
                        "Recovery.Done"
                    } else {
                        "Recovery.Incomplete"
                    },
                    &[],
                );
            } else if outcome == Outcome::NoResolver && options.keep_on_failure {
                deps.note("Update.Kept", &[]);
            }
            return outcome;
        }
    };
    if found.settings_changed && !read_only {
        state.settings = found.settings.clone();
        match save_settings(deps.platform, state, true) {
            Ok(_) => deps.ok("Settings.Saved", &[]),
            Err(e) => deps.warn("Settings.SaveFailed", &[e.to_string()]),
        }
    }
    if options.test_only {
        deps.ok("Enable.TestDone", &[]);
        return Outcome::Success;
    }

    let mut found = found;
    let mut tried: Vec<IpAddr> = Vec::new();
    let mut attempts = 0;
    let (problems, required_failed, statuses) = loop {
        attempts += 1;
        let before = if options.dry_run {
            Vec::new()
        } else {
            refresh::addresses(deps, &found.services)
        };
        let problems = match apply(deps, &found, &mut ledger, options.dry_run) {
            Applied2::Done { problems } => problems,
            Applied2::Declined => return Outcome::Cancelled,
            Applied2::RolledBack(_) => {
                deps.fail("Enable.Failed", &[]);
                return Outcome::Failure;
            }
        };
        let policies = found.settings.system.browser_policies;
        if !options.dry_run {
            refresh::programs(deps, &found.services, &before, policies);
        }
        deps.step("Step.Verify");
        if options.dry_run {
            deps.note("Verify.DryRun", &[]);
            return if problems == 0 {
                Outcome::Success
            } else {
                Outcome::WithProblems
            };
        }
        let statuses = verify(deps, &found.services, found.intercepted);
        let mut required_failed = 0;
        for st in &statuses {
            let args = vec![st.name.clone(), st.verdict.describe()];
            if st.verdict.ok {
                if st.verdict.uncertain {
                    deps.warn("Verify.Uncertain", &args);
                } else {
                    deps.ok("Verify.Works", &args);
                }
            } else {
                if st.mode == Mode::Required {
                    required_failed += 1;
                }
                deps.warn("Verify.Fails", &args);
            }
        }
        if required_failed == 0
            || attempts >= MAX_ATTEMPTS
            || deps.interaction.cancelled()
            || !try_next_door(deps, &mut found, &mut tried)
        {
            break (problems, required_failed, statuses);
        }
    };
    if deps.interaction.cancelled() {
        let summary = rollback(deps, &mut ledger, &everything, false, false);
        if let Err(e) = save_ledger(deps.platform, &ledger) {
            deps.fail("Apply.LedgerFailed", &[e.to_string()]);
        }
        verified.clear();
        if !summary.clean() {
            deps.note("Recovery.Incomplete", &[]);
        }
        return Outcome::Cancelled;
    }
    if required_failed > 0 {
        deps.fail("Verify.RolledBack", &[]);
        let summary = rollback(deps, &mut ledger, &everything, false, false);
        if let Err(e) = save_ledger(deps.platform, &ledger) {
            deps.fail("Apply.LedgerFailed", &[e.to_string()]);
        }
        verified.clear();
        if !summary.clean() {
            deps.note("Recovery.Incomplete", &[]);
        }
        return Outcome::Failure;
    }
    if found.settings.system.browser_policies && deps.platform.capabilities().browser_policies {
        deps.note("Common.ManagedBrowser", &[]);
    }
    verified.clone_from(&statuses);
    if problems == 0 {
        deps.ok(
            "Verify.Done",
            &[
                s(statuses.iter().filter(|st| st.verdict.ok).count()),
                s(statuses.len()),
            ],
        );
        Outcome::Success
    } else {
        deps.warn("Common.CompletedWithIssues", &[s(problems)]);
        Outcome::WithProblems
    }
}

const MAX_ATTEMPTS: usize = 3;

/// The next plan to try after the required services did not open, or false when none is left.
fn try_next_door(deps: &mut Deps, found: &mut Found, tried: &mut Vec<IpAddr>) -> bool {
    if found.plan.secondary.is_some() {
        found.plan.secondary = None;
        deps.warn("Retry.NoBackup", &[]);
        return true;
    }
    tried.push(found.plan.primary.address);
    let remaining: Vec<Candidate> = found
        .candidates
        .iter()
        .filter(|c| !tried.contains(&c.address))
        .cloned()
        .collect();
    let routes_allowed =
        deps.platform.capabilities().per_service_routes && found.settings.system.nrpt;
    match plan::select(
        &remaining,
        &found.services,
        routes_allowed,
        &found.settings.pinned_provider,
    ) {
        Some(next) if next.missing.is_empty() => {
            deps.warn(
                "Retry.NextResolver",
                &[
                    next.primary.address.to_string(),
                    next.primary.provider.name.clone(),
                ],
            );
            found.plan = next;
            true
        }
        _ => false,
    }
}

/// Disable: roll back everything the ledger records, then remove the data of older versions.
pub fn disable(deps: &mut Deps, options: Options) -> Outcome {
    if options.dry_run {
        deps.warn("DryRun.Active", &[]);
    }
    deps.step("Step.Rollback");
    let mut ledger = match open_ledger(deps, false) {
        Ok(l) => l,
        Err(outcome) => return outcome,
    };
    let legacy = adopt_legacy(deps, &mut ledger);
    if ledger.is_empty() {
        deps.ok("Rollback.Nothing", &[]);
    }
    let services = super::load_settings(deps.platform).settings.service_table();
    let changes = !ledger.is_empty() && !options.dry_run;
    let before = if changes {
        refresh::addresses(deps, &services)
    } else {
        Vec::new()
    };
    let policies = ledger
        .records
        .iter()
        .any(|r| matches!(r.change, Change::Policy { .. } | Change::File { .. }));
    let summary = rollback(
        deps,
        &mut ledger,
        &everything,
        options.full,
        options.dry_run,
    );
    let mut problems = summary.failed;
    if options.full {
        let known = ledger.known_addresses.clone();
        let suspicious: Vec<_> = deps
            .platform
            .adapters()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| {
                !a.virtual_adapter
                    && a.gateway_v4
                    && !a.static_v4.is_empty()
                    && a.static_v4.iter().all(|d| known.contains(d))
            })
            .collect();
        if !suspicious.is_empty() {
            let lines: Vec<String> = suspicious
                .iter()
                .map(|a| {
                    format!(
                        "reset|{}|{}",
                        a.name,
                        a.static_v4
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
                .collect();
            if deps.interaction.confirm_changes(&lines) {
                for a in suspicious {
                    if options.dry_run {
                        deps.note("DryRun.Skipped", &[format!("dns {} = DHCP", a.name)]);
                        continue;
                    }
                    match deps.platform.set_static_dns(&a.id, &[], &a.static_v6) {
                        Ok(()) => deps.ok("Rollback.Reset", std::slice::from_ref(&a.name)),
                        Err(e) => {
                            problems += 1;
                            let what = format!("What.Dns|{}", a.name);
                            deps.fail("Rollback.Failed", &[what, e.to_string()]);
                        }
                    }
                }
            }
        }
    }
    if !options.dry_run {
        if let Err(e) = save_ledger(deps.platform, &ledger) {
            problems += 1;
            deps.fail("Apply.LedgerFailed", &[e.to_string()]);
        }
        if let Err(e) = deps.platform.flush_dns() {
            deps.warn("Apply.FlushFailed", &[e.to_string()]);
        }
        if legacy && problems == 0 {
            match deps.platform.remove_legacy_dir() {
                Ok(()) => deps.ok("Legacy.Removed", &[]),
                Err(e) => deps.warn("Legacy.NotRemoved", &[e.to_string()]),
            }
        }
    }
    if summary.changed_since > 0 {
        deps.note("Rollback.ChangedSinceHint", &[s(summary.changed_since)]);
    }
    if changes {
        refresh::programs(deps, &services, &before, policies);
    }
    if problems == 0 {
        let key = if options.dry_run {
            "DryRun.RestoreDone"
        } else {
            "Rollback.Done"
        };
        deps.ok(key, &[s(summary.reverted)]);
        Outcome::Success
    } else {
        deps.warn("Common.CompletedWithIssues", &[s(problems)]);
        Outcome::WithProblems
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::search::tests::world;
    use crate::flow::tests_support::TestNet;
    use crate::flow::{
        Collector, HostsChoice, Interaction, RequiredChoice, Unattended, data_file, load_settings,
    };
    use crate::hosts::Entry;
    use crate::platform::NrptRule;
    use crate::platform::fake::{FakePlatform, State};
    use crate::settings::Settings;

    fn opts() -> Options {
        Options {
            offline: true,
            now: 100,
            ..Options::default()
        }
    }

    fn working_world() -> (FakePlatform, TestNet) {
        let (platform, net) = world();
        net.resolve("chatgpt.com", &["9.1.1.1"]);
        net.resolve("claude.ai", &["9.1.1.2"]);
        (platform, net)
    }

    struct Yes;

    impl Interaction for Yes {
        fn required_failure(&mut self, _: &[String]) -> RequiredChoice {
            RequiredChoice::Optional
        }
        fn hosts_entries(&mut self, _: &[Entry]) -> HostsChoice {
            HostsChoice::Disable
        }
        fn confirm_changes(&mut self, _: &[String]) -> bool {
            true
        }
        fn damaged_ledger(&mut self, _: &str) -> bool {
            true
        }
        fn cancelled(&self) -> bool {
            false
        }
    }

    fn with(
        platform: &FakePlatform,
        net: &TestNet,
        interaction: &mut dyn Interaction,
        f: impl FnOnce(&mut Deps) -> Outcome,
    ) -> (Outcome, Collector) {
        let mut reporter = Collector::default();
        let outcome = {
            let mut deps = Deps {
                platform,
                network: net,
                reporter: &mut reporter,
                interaction,
                bundled_catalog: crate::flow::catalog::tests::BUNDLED,
                catalog_key: crate::flow::tests_support::public_key(),
            };
            f(&mut deps)
        };
        (outcome, reporter)
    }

    fn browser(platform: &FakePlatform) {
        platform
            .state
            .borrow_mut()
            .processes
            .push(crate::platform::ProcessInfo {
                name: "msedge.exe".into(),
                command_line: String::new(),
            });
    }

    fn addresses(
        list: &[(&str, &str)],
    ) -> std::collections::HashMap<String, Vec<std::net::IpAddr>> {
        list.iter()
            .map(|(name, a)| (name.to_string(), vec![a.parse().unwrap()]))
            .collect()
    }

    #[test]
    fn update_replaces_a_plan_made_for_another_network() {
        let (platform, net) = working_world();
        platform.state.borrow_mut().routes = vec![crate::platform::Route {
            adapter_id: "{TUN}".into(),
            ..Default::default()
        }];
        let mut state = load_settings(&platform);
        let (outcome, _) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Success);
        let ledger = crate::flow::load_ledger(&platform).unwrap();
        let applied = ledger.applied.as_ref().unwrap();
        assert!(applied.tunnel && !applied.intercepted);

        platform.state.borrow_mut().routes.clear();
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            let deps = d;
            let st = crate::flow::status::status(deps, &state.settings, Ok(&ledger));
            assert!(st.environment_changed);
            enable(
                deps,
                &mut state,
                Options {
                    keep_on_failure: true,
                    ..opts()
                },
            )
        });
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        let ledger = crate::flow::load_ledger(&platform).unwrap();
        let applied = ledger.applied.as_ref().unwrap();
        assert!(!applied.tunnel && !applied.intercepted);
        let (outcome, _) =
            with(
                &platform,
                &net,
                &mut Unattended::default(),
                |d| match crate::flow::status::status(d, &state.settings, Ok(&ledger)) {
                    st if st.environment_changed => Outcome::Failure,
                    _ => Outcome::Success,
                },
            );
        assert_eq!(outcome, Outcome::Success);
    }

    #[test]
    fn connections_to_the_old_addresses_are_closed_after_a_change() {
        let (platform, net) = working_world();
        browser(&platform);
        net.page("9.2.2.2", "chatgpt.com", "/cdn-cgi/trace", 200, "loc=DE");
        net.page("9.2.2.2", "chatgpt.com", "/", 200, "<html>");
        // Before: the real addresses. After enabling, ChatGPT moves to the smart DNS.
        *net.system_then.borrow_mut() = Some(addresses(&[
            ("chatgpt.com", "9.2.2.2"),
            ("claude.ai", "9.1.1.2"),
        ]));
        let mut state = load_settings(&platform);
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        assert!(reporter.has("Common.BrowsersRefreshed"));
        assert_eq!(
            platform.state.borrow().dropped,
            vec!["9.1.1.1".parse::<std::net::IpAddr>().unwrap()],
            "only what changed"
        );
        assert!(
            platform
                .state
                .borrow()
                .calls
                .contains(&"refresh_policies".to_string())
        );

        platform.state.borrow_mut().dropped.clear();
        platform.state.borrow_mut().calls.clear();
        *net.system_then.borrow_mut() = Some(addresses(&[("chatgpt.com", "9.1.1.1")]));
        let (_, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            disable(
                d,
                Options {
                    dry_run: true,
                    ..opts()
                },
            )
        });
        assert!(platform.state.borrow().dropped.is_empty());
        assert!(!reporter.has("Common.BrowsersRefreshed"));

        net.resolve("chatgpt.com", &["9.2.2.2"]);
        *net.system_then.borrow_mut() = Some(addresses(&[("chatgpt.com", "9.1.1.1")]));
        platform.state.borrow_mut().failing = vec!["drop_connections".into()];
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            disable(d, opts())
        });
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        assert!(reporter.has("Common.RestartBrowsers"), "the fallback");
        assert!(!reporter.has("Common.BrowsersRefreshed"));
        let calls = platform.state.borrow().calls.clone();
        let place = |name: &str| calls.iter().rposition(|c| c == name).unwrap();
        assert!(place("flush_dns") < place("drop_connections"));
    }

    #[test]
    fn a_service_that_is_not_ready_at_once_gets_a_second_check() {
        let (platform, net) = working_world();
        let mut state = load_settings(&platform);
        // Silent for the two address lookups around applying and for the first check.
        net.silent_resolves.set(3);
        let (_, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(net.silent_resolves.get(), 0);
        let said = |key: &str, service: &str| {
            reporter
                .events
                .iter()
                .any(|e| e.key == key && e.args[0] == format!("Service.{service}"))
        };
        assert!(said("Verify.Works", "claude"), "{:?}", reporter.events);
        assert!(!said("Verify.Fails", "claude"));
    }

    #[test]
    fn enable_then_disable_restores_everything() {
        let (platform, net) = working_world();
        platform
            .state
            .borrow_mut()
            .processes
            .push(crate::platform::ProcessInfo {
                name: "msedge.exe".into(),
                command_line: String::new(),
            });
        let initial = platform.state.borrow().clone();
        let mut state = load_settings(&platform);
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        assert!(reporter.has("Verify.Done") && reporter.has("Common.ManagedBrowser"));
        assert!(reporter.has("Common.BrowsersRefreshed"));
        assert!(!reporter.has("Common.RestartBrowsers"));
        assert!(!platform.state.borrow().nrpt.is_empty());
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            disable(d, opts())
        });
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        let after = platform.state.borrow();
        assert_eq!(after.adapters, initial.adapters);
        assert_eq!(after.nrpt, initial.nrpt);
        assert_eq!(after.policies, initial.policies);
        assert_eq!(after.files, initial.files);
    }

    #[test]
    fn test_only_and_dry_run_write_nothing() {
        let (platform, net) = working_world();
        let mut state = load_settings(&platform);
        for options in [
            Options {
                test_only: true,
                ..opts()
            },
            Options {
                dry_run: true,
                ..opts()
            },
        ] {
            let (outcome, _) = with(&platform, &net, &mut Unattended::default(), |d| {
                enable(d, &mut state, options)
            });
            assert_eq!(outcome, Outcome::Success);
            assert!(platform.state.borrow().files.is_empty());
            assert!(platform.state.borrow().nrpt.is_empty());
        }
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            disable(
                d,
                Options {
                    dry_run: true,
                    ..opts()
                },
            )
        });
        assert_eq!(outcome, Outcome::Success);
        assert!(reporter.has("Rollback.Nothing"));
    }

    #[test]
    fn verification_problems_and_failures() {
        let (platform, net) = world();
        let mut state = load_settings(&platform);
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Failure);
        assert!(reporter.has("Verify.Fails") && reporter.has("Verify.RolledBack"));

        let empty = FakePlatform::windows(State::default());
        let (outcome, _) = with(&empty, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Failure);
        let stop = Unattended::default();
        stop.stop.set(true);
        let mut stop = stop;
        let (outcome, _) = with(&platform, &net, &mut stop, |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Cancelled);

        let mut settings = Settings::default();
        settings.confirm_changes = true;
        let mut confirm_state = SettingsState {
            settings,
            issues: vec![],
            damage: None,
            migrated: false,
        };
        let (outcome, _) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut confirm_state, opts())
        });
        assert_eq!(outcome, Outcome::Cancelled);

        let (platform, net) = working_world();
        platform.state.borrow_mut().failing.push("add_nrpt".into());
        let (outcome, _) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Failure);
    }

    #[test]
    fn a_stop_after_applying_rolls_everything_back() {
        let (platform, net) = working_world();
        struct StopOnceApplied<'a>(&'a FakePlatform);
        impl Interaction for StopOnceApplied<'_> {
            fn required_failure(&mut self, _: &[String]) -> RequiredChoice {
                RequiredChoice::Exit
            }
            fn hosts_entries(&mut self, _: &[Entry]) -> HostsChoice {
                HostsChoice::Keep
            }
            fn confirm_changes(&mut self, _: &[String]) -> bool {
                true
            }
            fn damaged_ledger(&mut self, _: &str) -> bool {
                false
            }
            fn cancelled(&self) -> bool {
                !self.0.state.borrow().nrpt.is_empty()
            }
        }
        let mut state = load_settings(&platform);
        let mut stop = StopOnceApplied(&platform);
        let (outcome, reporter) = with(&platform, &net, &mut stop, |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Cancelled);
        assert!(platform.state.borrow().nrpt.is_empty());
        assert!(platform.state.borrow().policies.is_empty());
        assert!(!reporter.has("Verify.RolledBack"));
        let ledger = crate::flow::load_ledger(&platform).unwrap();
        assert!(ledger.applied.is_none() && ledger.records.is_empty());
    }

    #[test]
    fn a_failed_check_tries_again_without_the_backup_and_then_succeeds() {
        let (platform, net) = working_world();
        let mut state = load_settings(&platform);
        net.silent_resolves.set(4);
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        assert!(reporter.has("Retry.NoBackup"));
        assert!(!reporter.has("Verify.RolledBack"));
        let nrpt = platform.state.borrow().nrpt.clone();
        assert!(!nrpt.is_empty());
        assert!(nrpt.iter().all(|rule| rule.servers.len() == 1));
    }

    #[test]
    fn when_no_resolver_opens_the_services_everything_is_rolled_back() {
        let (platform, net) = world();
        let initial = platform.state.borrow().clone();
        let mut state = load_settings(&platform);
        let mut verified = Vec::new();
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable_report(d, &mut state, opts(), &mut verified)
        });
        assert_eq!(outcome, Outcome::Failure, "{:?}", reporter.events);
        assert!(reporter.has("Retry.NoBackup"));
        assert!(reporter.has("Retry.NextResolver"));
        assert!(reporter.has("Verify.RolledBack"));
        assert!(verified.is_empty());
        {
            let after = platform.state.borrow();
            assert_eq!(after.adapters, initial.adapters);
            assert_eq!(after.nrpt, initial.nrpt);
            assert_eq!(after.policies, initial.policies);
        }
        let (outcome, _) = with(&platform, &net, &mut Unattended::default(), |d| {
            disable(d, opts())
        });
        assert_eq!(outcome, Outcome::Success);
    }

    fn run_enable(
        platform: &FakePlatform,
        net: &TestNet,
        state: &mut SettingsState,
        options: Options,
    ) -> (Outcome, Collector) {
        with(platform, net, &mut Unattended::default(), |d| {
            enable(d, state, options)
        })
    }

    fn changes(platform: &FakePlatform) -> usize {
        platform
            .state
            .borrow()
            .calls
            .iter()
            .filter(|c| {
                ["add_", "remove_", "set_", "write_"]
                    .iter()
                    .any(|p| c.starts_with(p))
            })
            .count()
    }

    #[test]
    fn changed_adapters_and_files_are_noticed() {
        let (platform, net) = working_world();
        let wifi = platform.state.borrow().adapters[0].clone();
        let ours: std::net::IpAddr = "8.8.1.1".parse().unwrap();
        let mut ledger = Ledger::new("PC", "now");
        ledger.records.push(Record {
            change: Change::AdapterDns {
                adapter: wifi.id.clone(),
                name: wifi.name.clone(),
                before_v4: vec![],
                before_v6: vec![],
                applied: Some(vec![ours, "2a00::1".parse().unwrap()]),
            },
            pending: false,
        });
        ledger.records.push(Record {
            change: Change::File {
                path: "/etc/resolv.conf".into(),
                before: None,
                written_sha256: ledger::sha256_hex(b"ours"),
            },
            pending: false,
        });
        let in_place = |ledger: &Ledger| {
            let mut found = false;
            with(&platform, &net, &mut Unattended::default(), |d| {
                found = still_in_place(d, ledger);
                Outcome::Success
            });
            found
        };
        assert!(!in_place(&ledger), "neither is there yet");
        platform.state.borrow_mut().adapters[0].static_v4 = vec![ours];
        platform
            .state
            .borrow_mut()
            .files
            .insert("/etc/resolv.conf".into(), b"ours".to_vec());
        assert!(in_place(&ledger));
        platform
            .state
            .borrow_mut()
            .files
            .insert("/etc/resolv.conf".into(), b"someone else's".to_vec());
        assert!(!in_place(&ledger));
        // An adapter that was unplugged is not a disturbed setup.
        platform.state.borrow_mut().adapters.clear();
        ledger.records.pop();
        assert!(in_place(&ledger));
    }

    #[test]
    fn enabling_what_already_works_changes_nothing() {
        let (platform, net) = working_world();
        let mut state = load_settings(&platform);
        assert_eq!(
            run_enable(&platform, &net, &mut state, opts()).0,
            Outcome::Success
        );
        let before = changes(&platform);
        let (outcome, reporter) = run_enable(&platform, &net, &mut state, opts());
        assert_eq!(outcome, Outcome::Success);
        assert!(reporter.has("Enable.AlreadyOn") && !reporter.has("Step.Apply"));
        assert_eq!(changes(&platform), before);

        // Update always searches again.
        let update = Options {
            keep_on_failure: true,
            ..opts()
        };
        let (_, reporter) = run_enable(&platform, &net, &mut state, update);
        assert!(reporter.has("Step.Apply") && !reporter.has("Enable.AlreadyOn"));
    }

    #[test]
    fn enabling_again_repairs_removed_or_broken_settings() {
        let (platform, net) = working_world();
        let mut state = load_settings(&platform);
        run_enable(&platform, &net, &mut state, opts());
        let rules = platform.state.borrow().nrpt.len();
        assert!(rules > 0);
        platform.state.borrow_mut().nrpt.clear();
        let (outcome, reporter) = run_enable(&platform, &net, &mut state, opts());
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        assert!(reporter.has("Enable.Disturbed"));
        assert_eq!(platform.state.borrow().nrpt.len(), rules);

        let dead = TestNet::default();
        let (outcome, reporter) = run_enable(&platform, &dead, &mut state, opts());
        assert_eq!(outcome, Outcome::NoResolver);
        assert!(reporter.has("Enable.OnButBroken") && reporter.has("Recovery.Done"));
    }

    #[test]
    fn ipv6_that_cannot_be_restored_does_not_stop_enable() {
        let (platform, net) = working_world();
        let adapter = {
            let mut s = platform.state.borrow_mut();
            s.adapters[0].ipv6_enabled = Some(false);
            s.failing.push("set_ipv6".into());
            s.adapters[0].clone()
        };
        let mut ledger = Ledger::new("PC", "now");
        let change = Change::Ipv6Off {
            adapter: adapter.id.clone(),
            name: adapter.name.clone(),
        };
        ledger.begin(change.clone());
        ledger.confirm(&change.target());
        save_ledger(&platform, &ledger).unwrap();
        let mut state = load_settings(&platform);
        let (outcome, reporter) = run_enable(&platform, &net, &mut state, opts());
        assert_eq!(outcome, Outcome::WithProblems, "{:?}", reporter.events);
        assert!(reporter.has("Rollback.Failed") && !reporter.has("Enable.Failed"));
        assert!(!platform.state.borrow().nrpt.is_empty());
        // It stays recorded, so the next disable tries again.
        assert!(
            load_ledger(&platform)
                .unwrap()
                .find(&change.target())
                .is_some()
        );
        let failed = reporter
            .events
            .iter()
            .find(|e| e.key == "Rollback.Failed")
            .unwrap();
        let shown = crate::text::format(crate::text::Lang::En, &failed.key, &failed.args);
        assert!(
            shown.starts_with(&format!(
                "Could not restore: IPv6 on adapter \"{}\".",
                adapter.name
            )),
            "{shown}"
        );

        platform.state.borrow_mut().failing.clear();
        let (outcome, _) = with(&platform, &net, &mut Unattended::default(), |d| {
            disable(d, opts())
        });
        assert_eq!(outcome, Outcome::Success);
        assert_eq!(platform.state.borrow().adapters[0].ipv6_enabled, Some(true));
    }

    #[test]
    fn a_failed_enable_says_that_it_is_not_on() {
        let (platform, net) = working_world();
        platform.state.borrow_mut().failing.push("add_nrpt".into());
        let mut state = load_settings(&platform);
        let (outcome, reporter) = run_enable(&platform, &net, &mut state, opts());
        assert_eq!(outcome, Outcome::Failure);
        assert!(reporter.has("Enable.Failed"));
    }

    #[test]
    fn a_dry_run_disable_does_not_claim_to_have_restored() {
        let (platform, net) = working_world();
        let mut state = load_settings(&platform);
        run_enable(&platform, &net, &mut state, opts());
        let before = changes(&platform);
        let dry = Options {
            dry_run: true,
            ..opts()
        };
        let (_, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            disable(d, dry)
        });
        assert!(reporter.has("DryRun.Restore") && reporter.has("DryRun.RestoreDone"));
        assert!(!reporter.has("Rollback.Done") && !reporter.has("Rollback.Nrpt"));
        assert!(!reporter.has("Rollback.Policy") && !reporter.has("Rollback.Doh"));
        assert_eq!(changes(&platform), before);
    }

    #[test]
    fn dead_resolvers_are_rolled_back_unless_updating() {
        let (platform, net) = working_world();
        let mut state = load_settings(&platform);
        let (outcome, _) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Success);
        let dead = TestNet::default();
        let (outcome, reporter) = with(&platform, &dead, &mut Unattended::default(), |d| {
            enable(
                d,
                &mut state,
                Options {
                    keep_on_failure: true,
                    ..opts()
                },
            )
        });
        assert_eq!(outcome, Outcome::NoResolver);
        assert!(reporter.has("Update.Kept") && !platform.state.borrow().nrpt.is_empty());
        let (outcome, reporter) = with(&platform, &dead, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::NoResolver);
        assert!(reporter.has("Recovery.Done"));
        assert!(platform.state.borrow().nrpt.is_empty());
    }

    #[test]
    fn answers_are_saved_and_damaged_ledgers_set_aside() {
        let (platform, net) = working_world();
        let mut settings = Settings::default();
        settings
            .custom_services
            .push(crate::settings::CustomService {
                domain: "perplexity.ai".into(),
                mode: Mode::Required,
            });
        let mut state = SettingsState {
            settings,
            issues: vec![],
            damage: None,
            migrated: false,
        };
        platform
            .state
            .borrow_mut()
            .files
            .insert(data_file(&platform, LEDGER), b"{".to_vec());
        let (outcome, _) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Failure);
        let (outcome, reporter) =
            with(&platform, &net, &mut Yes, |d| enable(d, &mut state, opts()));
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        assert!(reporter.has("Ledger.SetAside") && reporter.has("Settings.Saved"));
        assert_eq!(state.settings.custom_services[0].mode, Mode::Preferred);
        assert_eq!(
            load_settings(&platform).settings.custom_services[0].mode,
            Mode::Preferred
        );
        platform.state.borrow_mut().failing.push("read_file".into());
        let (outcome, reporter) = with(&platform, &net, &mut Yes, |d| disable(d, opts()));
        assert_eq!(outcome, Outcome::Failure);
        assert!(reporter.has("Ledger.Unreadable"));
    }

    #[test]
    fn interrupted_runs_are_rolled_back_first() {
        let (platform, net) = working_world();
        let mut ledger = Ledger::new("PC", "now");
        ledger.begin(Change::Policy {
            key: "HKLM:\\K".into(),
            name: "N".into(),
            before: None,
            applied: ledger::RegValue::DWord(0),
            created_keys: vec![],
        });
        platform
            .state
            .borrow_mut()
            .policies
            .insert(("HKLM:\\K".into(), "N".into()), ledger::RegValue::DWord(0));
        save_ledger(&platform, &ledger).unwrap();
        let mut state = load_settings(&platform);
        let (outcome, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Success);
        assert!(reporter.has("Ledger.Interrupted"));
        assert!(
            !platform
                .state
                .borrow()
                .policies
                .contains_key(&("HKLM:\\K".to_string(), "N".to_string()))
        );

        let (platform, net) = working_world();
        save_ledger(&platform, &ledger).unwrap();
        platform
            .state
            .borrow_mut()
            .policies
            .insert(("HKLM:\\K".into(), "N".into()), ledger::RegValue::DWord(0));
        platform
            .state
            .borrow_mut()
            .failing
            .push("remove_policy".into());
        let (outcome, _) = with(&platform, &net, &mut Unattended::default(), |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::Interrupted);
    }

    #[test]
    fn legacy_data_is_adopted_and_removed() {
        let (platform, net) = working_world();
        {
            let mut st = platform.state.borrow_mut();
            st.adapters[0].static_v4 = vec!["8.8.1.1".parse().unwrap()];
            st.files.insert("legacy/backup.json".into(), b"\xEF\xBB\xBF{\"Adapters\":[{\"Guid\":\"{00000000-0000-0000-0000-000000000001}\",\"StaticV4\":\"\"}]}".to_vec());
            st.files.insert(
                "legacy/state.json".into(),
                br#"{"Servers":["8.8.1.1"],"AllCandidateIps":["8.8.1.1"]}"#.to_vec(),
            );
            st.adapters[0].id = "{00000000-0000-0000-0000-000000000001}".into();
            st.nrpt.push(NrptRule {
                id: "{OLD}".into(),
                namespaces: vec![".claude.ai".into()],
                servers: vec![],
                comment: MARK.into(),
            });
            st.files.insert(
                "hosts".into(),
                b"# AIDNS-disabled: 0.0.0.0 claude.ai\n".to_vec(),
            );
        }
        let (outcome, reporter) = with(&platform, &net, &mut Yes, |d| disable(d, opts()));
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        assert!(reporter.has("Legacy.Adopted") && reporter.has("Legacy.Removed"));
        let st = platform.state.borrow();
        assert!(st.adapters[0].static_v4.is_empty() && st.nrpt.is_empty());
        assert_eq!(st.files["hosts"], b"0.0.0.0 claude.ai\n".to_vec());
        assert!(!st.files.contains_key("legacy/backup.json"));
    }

    #[test]
    fn full_disable_resets_unrecorded_smart_dns_after_confirmation() {
        let (platform, net) = working_world();
        let mut ledger = Ledger::new("PC", "now");
        ledger.known_addresses = vec!["8.8.1.1".parse().unwrap()];
        ledger.records.push(Record {
            change: Change::HostsMarked,
            pending: false,
        });
        save_ledger(&platform, &ledger).unwrap();
        platform.state.borrow_mut().adapters[0].static_v4 = vec!["8.8.1.1".parse().unwrap()];
        platform.state.borrow_mut().files.insert(
            "hosts".into(),
            b"# AIDNS-disabled: 0.0.0.0 claude.ai\nx\n".to_vec(),
        );
        let (outcome, reporter) = with(&platform, &net, &mut Yes, |d| {
            disable(
                d,
                Options {
                    full: true,
                    ..opts()
                },
            )
        });
        assert_eq!(outcome, Outcome::Success);
        assert!(reporter.has("Rollback.Reset") && reporter.has("Rollback.HostsDeleted"));
        platform.state.borrow_mut().adapters[0].static_v4 = vec!["8.8.1.1".parse().unwrap()];
        let (_, reporter) = with(&platform, &net, &mut Unattended::default(), |d| {
            disable(
                d,
                Options {
                    full: true,
                    ..opts()
                },
            )
        });
        assert!(!reporter.has("Rollback.Reset"));
        platform.state.borrow_mut().adapters[0].static_v4.clear();
        assert!(platform.state.borrow().adapters[0].static_v4.is_empty());
        assert_eq!(platform.state.borrow().files["hosts"], b"x\n".to_vec());
        platform.state.borrow_mut().adapters[0].static_v4 = vec!["8.8.1.1".parse().unwrap()];
        let mut l2 = Ledger::new("PC", "now");
        l2.known_addresses = vec!["8.8.1.1".parse().unwrap()];
        l2.records.push(Record {
            change: Change::HostsMarked,
            pending: false,
        });
        save_ledger(&platform, &l2).unwrap();
        platform
            .state
            .borrow_mut()
            .failing
            .push("set_static_dns".into());
        let (outcome, _) = with(&platform, &net, &mut Yes, |d| {
            disable(
                d,
                Options {
                    full: true,
                    ..opts()
                },
            )
        });
        assert_eq!(outcome, Outcome::WithProblems);
    }

    #[test]
    fn error_paths_are_reported() {
        let mut yes = Yes;
        assert_eq!(yes.hosts_entries(&[]), HostsChoice::Disable);

        let (platform, net) = working_world();
        platform
            .state
            .borrow_mut()
            .files
            .insert(data_file(&platform, LEDGER), b"{".to_vec());
        platform
            .state
            .borrow_mut()
            .failing
            .push("remove_file".into());
        let mut state = load_settings(&platform);
        let (outcome, reporter) =
            with(&platform, &net, &mut Yes, |d| enable(d, &mut state, opts()));
        assert_eq!(outcome, Outcome::Failure);
        assert!(reporter.has("Ledger.Stopped"));

        let linux = FakePlatform::linux(State {
            adapters: vec![crate::flow::search::tests::wifi()],
            ..State::default()
        });
        let mut ledger = Ledger::new("PC", "now");
        assert!(
            !with(&linux, &net, &mut Yes, |d| {
                assert!(!adopt_legacy(d, &mut ledger));
                Outcome::Success
            })
            .1
            .has("Legacy.Adopted")
        );

        let (platform, net) = working_world();
        let mut settings = Settings::default();
        settings
            .custom_services
            .push(crate::settings::CustomService {
                domain: "perplexity.ai".into(),
                mode: Mode::Required,
            });
        let mut state = SettingsState {
            settings,
            issues: vec![],
            damage: None,
            migrated: false,
        };
        platform.state.borrow_mut().write_budget =
            Some((crate::platform::Platform::settings_path(&platform), 0));
        let (_, reporter) = with(&platform, &net, &mut Yes, |d| enable(d, &mut state, opts()));
        assert!(reporter.has("Settings.SaveFailed"));

        let (platform, net) = working_world();
        net.page("9.1.1.4", "gemini.google.com", "/", 200, "<html>");
        for resolver in ["8.8.1.1", "8.8.1.2"] {
            net.answer(resolver, "gemini.google.com", &["9.1.1.4"]);
        }
        net.resolve("gemini.google.com", &["9.1.1.4"]);
        let mut state = load_settings(&platform);
        let (outcome, reporter) =
            with(&platform, &net, &mut Yes, |d| enable(d, &mut state, opts()));
        assert_eq!(outcome, Outcome::Success, "{:?}", reporter.events);
        assert!(reporter.has("Verify.Uncertain"));

        platform
            .state
            .borrow_mut()
            .failing
            .push("remove_nrpt".into());
        let (outcome, reporter) = with(&platform, &TestNet::default(), &mut Yes, |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::NoResolver);
        assert!(reporter.has("Recovery.Incomplete"));
        platform.state.borrow_mut().failing.clear();

        let (outcome, _) = with(&platform, &net, &mut Yes, |d| enable(d, &mut state, opts()));
        assert_eq!(outcome, Outcome::Success);
        platform
            .state
            .borrow_mut()
            .failing
            .push("remove_file".into());
        platform.state.borrow_mut().failing.push("flush_dns".into());
        let (outcome, reporter) = with(&platform, &net, &mut Yes, |d| disable(d, opts()));
        assert_eq!(outcome, Outcome::WithProblems, "{:?}", reporter.events);
        assert!(reporter.has("Apply.LedgerFailed") && reporter.has("Apply.FlushFailed"));
    }

    #[test]
    fn disable_edge_cases() {
        let (platform, net) = working_world();
        let mut ledger = Ledger::new("PC", "now");
        ledger.known_addresses = vec!["8.8.1.1".parse().unwrap()];
        ledger.records.push(Record {
            change: Change::Policy {
                key: r"HKLM:\K".into(),
                name: "N".into(),
                before: None,
                applied: ledger::RegValue::DWord(0),
                created_keys: vec![],
            },
            pending: false,
        });
        save_ledger(&platform, &ledger).unwrap();
        {
            let mut st = platform.state.borrow_mut();
            st.adapters[0].static_v4 = vec!["8.8.1.1".parse().unwrap()];
            st.policies
                .insert((r"HKLM:\K".into(), "N".into()), ledger::RegValue::DWord(5));
        }
        let (_, reporter) = with(&platform, &net, &mut Yes, |d| {
            disable(
                d,
                Options {
                    full: true,
                    dry_run: true,
                    ..opts()
                },
            )
        });
        assert!(reporter.has("DryRun.Skipped"));
        let (_, reporter) = with(&platform, &net, &mut Yes, |d| disable(d, opts()));
        assert!(
            reporter.has("Rollback.ChangedSinceHint"),
            "{:?}",
            reporter.events
        );

        let (platform, net) = working_world();
        {
            let mut st = platform.state.borrow_mut();
            st.adapters[0].id = "{00000000-0000-0000-0000-000000000001}".into();
            st.adapters[0].static_v4 = vec!["8.8.1.1".parse().unwrap()];
            st.files.insert("legacy/backup.json".into(), br#"{"Adapters":[{"Guid":"{00000000-0000-0000-0000-000000000001}","StaticV4":""}]}"#.to_vec());
            st.files.insert(
                "legacy/state.json".into(),
                br#"{"Servers":["8.8.1.1"],"AllCandidateIps":["8.8.1.1"]}"#.to_vec(),
            );
            st.failing.push("remove_legacy_dir".into());
        }
        let (_, reporter) = with(&platform, &net, &mut Yes, |d| disable(d, opts()));
        assert!(reporter.has("Legacy.NotRemoved"), "{:?}", reporter.events);
    }

    #[test]
    fn rehearsal_problems_and_recovery_without_a_record() {
        let (platform, net) = working_world();
        platform.state.borrow_mut().failing.push("policy".into());
        let mut state = load_settings(&platform);
        let (outcome, _) = with(&platform, &net, &mut Yes, |d| {
            enable(
                d,
                &mut state,
                Options {
                    dry_run: true,
                    ..opts()
                },
            )
        });
        assert_eq!(outcome, Outcome::WithProblems);

        let (platform, net) = working_world();
        let (outcome, _) = with(&platform, &net, &mut Yes, |d| enable(d, &mut state, opts()));
        assert_eq!(outcome, Outcome::Success);
        platform
            .state
            .borrow_mut()
            .failing
            .push("remove_file".into());
        let (outcome, reporter) = with(&platform, &TestNet::default(), &mut Yes, |d| {
            enable(d, &mut state, opts())
        });
        assert_eq!(outcome, Outcome::NoResolver);
        assert!(reporter.has("Apply.LedgerFailed"), "{:?}", reporter.events);
    }
}
