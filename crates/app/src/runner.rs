//! Runs an action for the window or the command line: one run at a time, settings, log, flow.

use std::path::PathBuf;

use aidns_core::flow::actions::{self, Options};
use aidns_core::flow::status::{self, Status};
use aidns_core::flow::{
    Deps, Interaction, Level, Outcome, Reporter, SettingsState, load_ledger, load_settings,
};
use aidns_core::platform::Platform;
use aidns_core::probe::Network;
use aidns_core::text::Lang;

use crate::config;
use crate::logfile::{LogFile, Tee};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Enable,
    Update,
    Disable,
    Status,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Enable => "enable",
            Action::Update => "update",
            Action::Disable => "disable",
            Action::Status => "status",
        }
    }

    /// Whether the action changes the system and so needs administrator rights.
    pub fn changes_system(self, options: &Options) -> bool {
        match self {
            Action::Enable => !options.test_only,
            Action::Update | Action::Disable => true,
            Action::Status => false,
        }
    }
}

pub struct Run {
    pub outcome: Outcome,
    pub status: Option<Status>,
    pub log: Option<PathBuf>,
}

pub const LOCK_NAME: &str = "AI-DNS-4";

/// The run lock is machine-wide, so the tests that run actions take turns.
#[cfg(test)]
pub(crate) static TEST_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Reports problems with settings.json before the action starts.
pub fn report_settings(state: &SettingsState, reporter: &mut dyn Reporter, settings_path: &str) {
    if let Some(damage) = &state.damage {
        reporter.event(aidns_core::flow::Event {
            level: Level::Warn,
            key: "Settings.Damaged".into(),
            args: vec![settings_path.to_string(), damage.clone()],
        });
    }
    for issue in &state.issues {
        reporter.event(aidns_core::flow::Event {
            level: Level::Note,
            key: "Settings.Issue".into(),
            args: vec![issue.field.clone(), issue.value.clone(), issue.used.clone()],
        });
    }
}

pub struct Context<'a> {
    pub platform: &'a dyn Platform,
    pub network: &'a dyn Network,
    pub lang: Lang,
    pub schedule: &'a crate::schedule::Scheduler,
}

/// Runs one action. Only runs that change the system, or rehearse it, write a log.
pub fn run(
    action: Action,
    options: Options,
    context: &Context,
    reporter: &mut dyn Reporter,
    interaction: &mut dyn Interaction,
    state: &mut SettingsState,
) -> Run {
    let (platform, network, lang) = (context.platform, context.network, context.lang);
    let Some(_guard) = crate::instance::acquire(LOCK_NAME) else {
        reporter.event(aidns_core::flow::Event {
            level: Level::Fail,
            key: "Run.Busy".into(),
            args: vec![],
        });
        return Run {
            outcome: Outcome::Busy,
            status: None,
            log: None,
        };
    };
    let writes = action.changes_system(&options) && !options.dry_run;
    let log_dir = if state.settings.log_directory.is_empty() {
        platform.data_dir().join("logs")
    } else {
        PathBuf::from(&state.settings.log_directory)
    };
    let mut log = if writes || options.dry_run {
        LogFile::create(
            &log_dir,
            action.name(),
            &platform.now(),
            lang,
            state.settings.trace,
        )
        .ok()
    } else {
        None
    };
    if let Some(l) = log.as_mut() {
        l.line(
            "INFO",
            &format!("AI-DNS {} {} {:?}", config::VERSION, action.name(), options),
        );
    }
    let path = log.as_ref().map(|l| l.path.clone());
    let mut tee = Tee {
        first: reporter,
        second: log.as_mut().map(|l| l as &mut dyn Reporter),
    };
    report_settings(state, &mut tee, &platform.settings_path());
    let mut deps = Deps {
        platform,
        network,
        reporter: &mut tee,
        interaction,
        bundled_catalog: config::BUNDLED_CATALOG,
        catalog_keys: config::catalog_keys(),
    };
    let mut verified = Vec::new();
    let (outcome, status) = match action {
        Action::Enable => (
            actions::enable_report(&mut deps, state, options, &mut verified),
            None,
        ),
        Action::Update => (
            actions::enable_report(
                &mut deps,
                state,
                Options {
                    refresh: true,
                    keep_on_failure: true,
                    ..options
                },
                &mut verified,
            ),
            None,
        ),
        Action::Disable => (actions::disable(&mut deps, options), None),
        Action::Status => {
            let ledger = load_ledger(platform);
            let result = status::status(&mut deps, &state.settings, ledger.as_ref());
            if deps.interaction.cancelled() {
                (Outcome::Cancelled, None)
            } else {
                let outcome = if result.required_failing == 0 {
                    Outcome::Success
                } else {
                    Outcome::WithProblems
                };
                (outcome, Some(result))
            }
        }
    };
    // What the action has just seen is shown at once; checking everything again takes as long
    // as the action itself.
    let finished = matches!(outcome, Outcome::Success | Outcome::WithProblems);
    let known = action == Action::Disable || !verified.is_empty();
    let status = status.or_else(|| {
        let ledger = load_ledger(platform).ok()?;
        (writes && finished && known).then(|| status::after_action(platform, &ledger, verified))
    });
    // The PowerShell kept for speed is not needed between runs.
    aidns_system::release();
    if writes {
        let on = crate::schedule::is_on(platform);
        if let Err(e) = (context.schedule)(crate::schedule::wanted(&state.settings, on), lang) {
            tee.event(aidns_core::flow::Event {
                level: Level::Warn,
                key: "Schedule.Failed".into(),
                args: vec![e],
            });
        }
    }
    if let Some(p) = &path {
        tee.event(aidns_core::flow::Event {
            level: Level::Note,
            key: "Run.Log".into(),
            args: vec![p.to_string_lossy().into_owned()],
        });
    }
    if let Some(l) = log.as_mut() {
        l.line("INFO", &format!("exit {}", outcome as i32));
    }
    Run {
        outcome,
        status,
        log: path,
    }
}

/// The settings of this machine, as the window and the command line read them.
pub fn settings(platform: &dyn Platform) -> SettingsState {
    load_settings(platform)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aidns_core::flow::{Collector, Unattended};
    use aidns_core::platform::fake::{FakePlatform, State};

    struct NoNet;

    impl Network for NoNet {
        fn dns(&self, q: &[aidns_core::probe::DnsQuery]) -> Vec<aidns_core::probe::DnsResult> {
            vec![aidns_core::probe::DnsResult::default(); q.len()]
        }
        fn https(
            &self,
            r: &[aidns_core::probe::HttpsRequest],
        ) -> Vec<aidns_core::probe::HttpsResult> {
            vec![aidns_core::probe::HttpsResult::default(); r.len()]
        }
        fn fetch(
            &self,
            r: &[aidns_core::probe::FetchRequest],
        ) -> Vec<aidns_core::probe::FetchResult> {
            vec![aidns_core::probe::FetchResult::default(); r.len()]
        }
        fn system_resolve(&self, n: &[String]) -> Vec<Result<Vec<std::net::IpAddr>, String>> {
            vec![Err("x".into()); n.len()]
        }
        fn dns_intercepted(&self) -> bool {
            false
        }
    }

    fn ctx(platform: &FakePlatform) -> Context<'_> {
        Context {
            platform,
            network: &NoNet,
            lang: Lang::En,
            schedule: &|_, _| Ok(()),
        }
    }

    #[test]
    fn disable_removes_the_scheduled_check_and_reading_leaves_it() {
        let _turn = TEST_TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        thread_local!(static ASKED: std::cell::RefCell<Vec<crate::schedule::Wanted>> = Default::default());
        let dir = tempfile::tempdir().unwrap();
        let platform = FakePlatform::windows(State::default());
        let mut state = settings(&platform);
        state.settings.log_directory = dir.path().to_string_lossy().into_owned();
        state.settings.auto_check.enabled = true;
        let context = Context {
            schedule: &|wanted, _| {
                ASKED.with_borrow_mut(|asked| asked.push(wanted));
                Err("no scheduler".into())
            },
            ..ctx(&platform)
        };
        let mut reporter = Collector::default();
        let dry = Options {
            dry_run: true,
            ..Options::default()
        };
        for (action, options) in [
            (Action::Status, Options::default()),
            (Action::Disable, dry),
            (Action::Disable, Options::default()),
        ] {
            run(
                action,
                options,
                &context,
                &mut reporter,
                &mut Unattended::default(),
                &mut state,
            );
        }
        let nothing = crate::schedule::Wanted {
            timer_hours: None,
            off_after_restart: false,
        };
        assert_eq!(ASKED.with_borrow(Clone::clone), vec![nothing]);
        assert!(reporter.has("Schedule.Failed"));
    }

    #[test]
    fn runs_actions_with_a_log_only_when_writing() {
        let _turn = TEST_TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        let platform = FakePlatform::windows(State::default());
        let mut state = settings(&platform);
        state.settings.log_directory = dir.path().to_string_lossy().into_owned();
        state.issues.push(aidns_core::settings::Issue {
            field: "f".into(),
            value: "v".into(),
            used: "u".into(),
        });
        state.damage = Some("bad".into());
        let mut reporter = Collector::default();
        let run_status = run(
            Action::Status,
            Options::default(),
            &ctx(&platform),
            &mut reporter,
            &mut Unattended::default(),
            &mut state,
        );
        assert!(run_status.status.is_some() && run_status.log.is_none());
        assert!(reporter.has("Settings.Damaged") && reporter.has("Settings.Issue"));
        let run_disable = run(
            Action::Disable,
            Options::default(),
            &ctx(&platform),
            &mut reporter,
            &mut Unattended::default(),
            &mut state,
        );
        assert_eq!(run_disable.outcome, Outcome::Success);
        assert!(run_disable.log.as_ref().is_some_and(|p| p.exists()));
        let known = run_disable.status.expect("no second check is needed");
        assert!(known.applied.is_none() && known.services.is_empty());
        let run_enable = run(
            Action::Enable,
            Options {
                offline: true,
                ..Options::default()
            },
            &ctx(&platform),
            &mut reporter,
            &mut Unattended::default(),
            &mut state,
        );
        assert_eq!(run_enable.outcome, Outcome::Failure);
        let update = run(
            Action::Update,
            Options {
                offline: true,
                ..Options::default()
            },
            &ctx(&platform),
            &mut reporter,
            &mut Unattended::default(),
            &mut state,
        );
        assert_eq!(update.outcome, Outcome::Failure);
        assert!(reporter.has("Run.Log"));
        let guard = crate::instance::acquire(LOCK_NAME).unwrap();
        let busy = std::thread::spawn(move || {
            let platform = FakePlatform::windows(State::default());
            let mut state = settings(&platform);
            run(
                Action::Status,
                Options::default(),
                &ctx(&platform),
                &mut Collector::default(),
                &mut Unattended::default(),
                &mut state,
            )
            .outcome
        })
        .join()
        .unwrap();
        drop(guard);
        assert_eq!(busy, Outcome::Busy);
        for (action, options, expected) in [
            (
                Action::Enable,
                Options {
                    test_only: true,
                    ..Options::default()
                },
                false,
            ),
            (Action::Enable, Options::default(), true),
            (Action::Status, Options::default(), false),
            (Action::Update, Options::default(), true),
        ] {
            assert_eq!(action.changes_system(&options), expected);
        }
        assert_eq!(Action::Update.name(), "update");
    }
}
