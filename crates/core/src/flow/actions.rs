//! The top-level actions with their exit codes.

use serde_json::Value;

use super::apply::{Applied2, apply};
use super::rollback::{everything, rollback};
use super::search::{SearchError, SearchOptions, search};
use super::status::check_services;
use super::{
    Deps, LEDGER, Outcome, SettingsState, StoreError, load_ledger, save_ledger, save_settings,
    set_aside,
};
use crate::hosts::HostsFile;
use crate::ledger::{self, Change, Ledger, Record};
use crate::platform::MARK;
use crate::services::Mode;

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

/// Browsers keep their connections and DNS cache until they are restarted, so name the open ones.
fn ask_browser_restart(deps: &mut Deps) {
    let open = crate::environment::running_browsers(&deps.platform.processes().unwrap_or_default());
    if !open.is_empty() {
        deps.warn("Common.RestartBrowsers", &[open.join(", ")]);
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
        adopt_legacy(deps, &mut ledger);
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

    let problems = match apply(deps, &found, &mut ledger, options.dry_run) {
        Applied2::Done { problems } => problems,
        Applied2::Declined => return Outcome::Cancelled,
        Applied2::RolledBack(_) => return Outcome::Failure,
    };
    deps.step("Step.Verify");
    if options.dry_run {
        deps.note("Verify.DryRun", &[]);
        return if problems == 0 {
            Outcome::Success
        } else {
            Outcome::WithProblems
        };
    }
    let (statuses, _) = check_services(deps, &found.services, found.intercepted);
    let mut required_failed = 0;
    for st in &statuses {
        let args = vec![st.name.clone(), st.verdict.describe()];
        if st.verdict.ok {
            deps.ok(
                if st.verdict.uncertain {
                    "Verify.Uncertain"
                } else {
                    "Verify.Works"
                },
                &args,
            );
        } else {
            if st.mode == Mode::Required {
                required_failed += 1;
            }
            deps.warn("Verify.Fails", &args);
        }
    }
    ask_browser_restart(deps);
    if found.settings.system.browser_policies && deps.platform.capabilities().browser_policies {
        deps.note("Common.ManagedBrowser", &[]);
    }
    if problems == 0 && required_failed == 0 {
        deps.ok(
            "Verify.Done",
            &[
                s(statuses.iter().filter(|st| st.verdict.ok).count()),
                s(statuses.len()),
            ],
        );
        Outcome::Success
    } else {
        deps.warn(
            "Common.CompletedWithIssues",
            &[s(problems + required_failed)],
        );
        Outcome::WithProblems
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
                            deps.fail("Rollback.Failed", &[a.name.clone(), e.to_string()]);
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
    ask_browser_restart(deps);
    if problems == 0 {
        deps.ok("Rollback.Done", &[s(summary.reverted)]);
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
        assert!(reporter.has("Common.RestartBrowsers"));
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
        assert_eq!(outcome, Outcome::WithProblems);
        assert!(reporter.has("Verify.Fails"));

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
