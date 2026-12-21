//! The unattended check: it checks the services and either notifies or repairs. On Windows the
//! notification area icon runs it; on Linux a systemd timer does, only while AI-DNS is on.

use std::sync::atomic::{AtomicBool, Ordering};

use aidns_core::flow::actions::Options;
use aidns_core::flow::{HostsChoice, Interaction, Outcome, RequiredChoice, load_ledger};
use aidns_core::hosts::Entry;
use aidns_core::platform::Platform;
use aidns_core::settings::Settings;
use aidns_core::text::{self, Lang};

use crate::console::ConsoleReporter;
use crate::runner::{self, Action, Context};
use crate::timeline::{Shared, Timeline};

/// Root runs the timer, so the program and every folder above it must be changeable by root only.
#[cfg(target_os = "linux")]
fn root_only(exe: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let mut current = Some(exe);
    while let Some(p) = current {
        let meta = std::fs::symlink_metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
        if meta.uid() != 0 || meta.mode() & 0o022 != 0 || meta.file_type().is_symlink() {
            return Err(format!(
                "{}: the timer runs only a program that only root can change; install AI-DNS from its package",
                p.display()
            ));
        }
        current = p.parent();
    }
    Ok(())
}

/// Quotes a path for an ExecStart line.
#[cfg(any(target_os = "linux", test))]
fn unit_quote(path: &str) -> String {
    let escaped = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

/// Creates or replaces the systemd timer.
#[cfg(target_os = "linux")]
fn register(hours: u32) -> Result<(), String> {
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| e.to_string())?
        .with_file_name("ai-dns");
    let exe = std::fs::canonicalize(&exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    root_only(&exe)?;
    let service = format!(
        "[Unit]\nDescription=AI-DNS check\nAfter=network-online.target\n\n[Service]\nType=oneshot\nExecStart={} check --non-interactive\n",
        unit_quote(&exe.to_string_lossy())
    );
    let timer = format!(
        "[Unit]\nDescription=AI-DNS check\n\n[Timer]\nOnBootSec=2min\nOnUnitActiveSec={hours}h\n\n[Install]\nWantedBy=timers.target\n"
    );
    aidns_system::files::write(
        "/etc/systemd/system/ai-dns-check.service",
        service.as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    aidns_system::files::write("/etc/systemd/system/ai-dns-check.timer", timer.as_bytes())
        .map_err(|e| e.to_string())?;
    for args in [
        &["daemon-reload"][..],
        &["enable", "--now", "ai-dns-check.timer"][..],
    ] {
        let out =
            aidns_system::exec::run("systemctl", args, None, std::time::Duration::from_secs(30))
                .map_err(|e| e.to_string())?;
        if !out.success() {
            return Err(out.describe("systemctl"));
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn unregister() -> Result<(), String> {
    let _ = aidns_system::exec::run(
        "systemctl",
        &["disable", "--now", "ai-dns-check.timer"],
        None,
        std::time::Duration::from_secs(30),
    );
    aidns_system::files::remove("/etc/systemd/system/ai-dns-check.timer")
        .map_err(|e| e.to_string())?;
    aidns_system::files::remove("/etc/systemd/system/ai-dns-check.service")
        .map_err(|e| e.to_string())
}

/// What the system should run for the current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    /// The Linux timer of the checks, every this many hours.
    pub timer_hours: Option<u32>,
    /// Windows: turn AI-DNS off at the next sign-in, since the program will not be running then.
    pub off_after_restart: bool,
}

/// Changes the system to what is wanted.
pub type Scheduler = dyn Fn(Wanted, Lang) -> Result<(), String>;

pub fn apply(wanted: Wanted, lang: Lang) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let _ = lang;
        match wanted.timer_hours {
            Some(hours) => register(hours),
            None => unregister(),
        }
    }
    #[cfg(windows)]
    {
        crate::autostart::sync_cleanup(wanted.off_after_restart, lang)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (wanted, lang);
        Ok(())
    }
}

pub fn wanted(settings: &Settings, on: bool) -> Wanted {
    Wanted {
        timer_hours: (on && settings.auto_check.enabled)
            .then_some(settings.auto_check.interval_hours),
        off_after_restart: on && settings.quit_turns_off,
    }
}

pub fn is_on(platform: &dyn Platform) -> bool {
    load_ledger(platform).is_ok_and(|l| l.applied.is_some())
}

pub fn notify(title: &str, body: &str) {
    crate::toast::show(title, body);
}

/// What the check decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckResult {
    AllWork,
    Adapted,
    Repaired,
    StillBroken,
    Broken,
    NotEnabled,
    Busy,
}

/// The answers of the unattended check, with a stop flag the window can set from another thread.
pub struct Background<'a>(pub &'a AtomicBool);

impl Interaction for Background<'_> {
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
        self.0.load(Ordering::Relaxed)
    }
}

/// Runs the check: status, and Enable again when required services fail and repair is on or a
/// VPN has just been turned off.
pub fn run_check(
    context: &Context,
    stop: &AtomicBool,
    repair_allowed: bool,
    vpn: bool,
) -> CheckResult {
    run_check_status(context, stop, repair_allowed, vpn).0
}

/// Same as `run_check`, also returning the status seen for the window's cache.
pub fn run_check_status(
    context: &Context,
    stop: &AtomicBool,
    repair_allowed: bool,
    vpn: bool,
) -> (CheckResult, Option<aidns_core::flow::status::Status>) {
    let mut state = runner::settings(context.platform);
    let mut quiet = ConsoleReporter {
        lang: context.lang,
        screen: Shared::new(Timeline::new(
            Box::new(std::io::sink()),
            context.lang,
            false,
        )),
        quiet: true,
    };
    let mut answers = Background(stop);
    let status = runner::run(
        Action::Status,
        Options::default(),
        context,
        &mut quiet,
        &mut answers,
        &mut state,
    );
    let Some(status) = status.status else {
        let result = if status.outcome == Outcome::Busy {
            CheckResult::Busy
        } else {
            CheckResult::Broken
        };
        return (result, None);
    };
    if status.applied.is_none() {
        return (CheckResult::NotEnabled, Some(status));
    }
    if status.required_failing == 0 {
        return (CheckResult::AllWork, Some(status));
    }
    let may_repair = vpn || (state.settings.auto_check.repair && repair_allowed);
    if !may_repair || stop.load(Ordering::Relaxed) {
        return (CheckResult::Broken, Some(status));
    }
    let options = Options {
        now: aidns_system::unix_now(),
        ..Options::default()
    };
    let result = runner::run(
        Action::Update,
        options,
        context,
        &mut quiet,
        &mut answers,
        &mut state,
    );
    let check = match result.outcome {
        Outcome::Success if vpn => CheckResult::Adapted,
        Outcome::Success => CheckResult::Repaired,
        _ => CheckResult::StillBroken,
    };
    let status = if result.outcome == Outcome::Success {
        runner::run(
            Action::Status,
            Options::default(),
            context,
            &mut quiet,
            &mut answers,
            &mut state,
        )
        .status
        .or(Some(status))
    } else {
        Some(status)
    };
    (check, status)
}

/// Linux has no tray process, so the window keeps the status fresh every 15 minutes.
#[cfg(not(windows))]
pub fn start_background() {
    use std::time::Duration;

    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(120));
        let mut off_checked = false;
        loop {
            let platform = aidns_system::current();
            let on = is_on(platform.as_ref());
            let run = if on {
                off_checked = false;
                true
            } else if !off_checked {
                off_checked = true;
                true
            } else {
                false
            };
            if run && let Ok(network) = aidns_probe::LiveNetwork::system() {
                let lang = crate::lang::resolve(
                    None,
                    runner::settings(platform.as_ref()).settings.language,
                );
                let context = Context {
                    platform: platform.as_ref(),
                    network: &network,
                    lang,
                    schedule: &|_, _| Ok(()),
                };
                let (_, status) = run_check_status(&context, &AtomicBool::new(false), false, false);
                if let Some(status) = &status {
                    crate::status_cache::remember(platform.as_ref(), status);
                }
            }
            std::thread::sleep(Duration::from_secs(15 * 60));
        }
    });
}

/// The command-line check: no window, a notification when something needs attention.
pub fn check(platform: &dyn Platform, lang: Lang) -> i32 {
    let network = match aidns_probe::LiveNetwork::system() {
        Ok(n) => n,
        Err(_) => return Outcome::Failure as i32,
    };
    let context = Context {
        platform,
        network: &network,
        lang,
        // The check never changes its own task.
        schedule: &|_, _| Ok(()),
    };
    let (result, status) = run_check_status(
        &context,
        &AtomicBool::new(false),
        crate::elevate::is_elevated(),
        false,
    );
    if let Some(status) = &status {
        crate::status_cache::remember(platform, status);
    }
    report_check(result, lang);
    // Run from a console, the check also says what it found.
    let key = match result {
        CheckResult::AllWork => "Check.AllWork",
        CheckResult::Adapted => "Check.Adapted",
        CheckResult::Repaired => "Check.Repaired",
        CheckResult::NotEnabled => "Check.NotEnabled",
        CheckResult::Broken => "Check.Broken",
        CheckResult::StillBroken => "Check.StillBroken",
        CheckResult::Busy => "Run.Busy",
    };
    println!("{}", text::get(lang, key));
    match result {
        CheckResult::AllWork
        | CheckResult::Adapted
        | CheckResult::Repaired
        | CheckResult::NotEnabled => 0,
        CheckResult::Broken | CheckResult::StillBroken => Outcome::WithProblems as i32,
        CheckResult::Busy => Outcome::Busy as i32,
    }
}

pub fn report_check(result: CheckResult, lang: Lang) {
    let key = match result {
        CheckResult::Adapted => "Check.Adapted",
        CheckResult::Repaired => "Check.Repaired",
        CheckResult::StillBroken => "Check.StillBroken",
        CheckResult::Broken => "Check.Broken",
        CheckResult::AllWork | CheckResult::NotEnabled | CheckResult::Busy => {
            crate::toast::forget_old();
            return;
        }
    };
    notify("AI-DNS", &text::get(lang, key));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_paths_are_quoted() {
        assert_eq!(unit_quote("/usr/bin/ai-dns"), "\"/usr/bin/ai-dns\"");
        assert_eq!(unit_quote("/opt/a b/%n\"x"), "\"/opt/a b/%%n\\\"x\"");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_timer_runs_only_programs_root_alone_can_change() {
        let shell = std::fs::canonicalize("/bin/sh").unwrap();
        assert!(root_only(&shell).is_ok(), "{shell:?}");
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("ai-dns");
        std::fs::write(&exe, b"").unwrap();
        assert!(root_only(&exe).is_err());
    }

    #[test]
    fn tasks_are_wanted_only_while_on() {
        use aidns_core::platform::fake::{FakePlatform, State};

        let mut settings = Settings::default();
        assert_eq!(wanted(&settings, true).timer_hours, None);
        settings.auto_check.enabled = true;
        let off = wanted(&settings, false);
        assert!(off.timer_hours.is_none() && !off.off_after_restart);
        let on = wanted(&settings, true);
        assert_eq!(on.timer_hours, Some(settings.auto_check.interval_hours));
        assert!(on.off_after_restart);
        settings.quit_turns_off = false;
        assert!(!wanted(&settings, true).off_after_restart);
        let platform = FakePlatform::windows(State::default());
        assert!(!is_on(&platform));
    }

    struct Silent;

    impl aidns_core::probe::Network for Silent {
        fn dns(&self, q: &[aidns_core::probe::DnsQuery]) -> Vec<aidns_core::probe::DnsResult> {
            vec![Default::default(); q.len()]
        }
        fn https(
            &self,
            r: &[aidns_core::probe::HttpsRequest],
        ) -> Vec<aidns_core::probe::HttpsResult> {
            vec![Default::default(); r.len()]
        }
        fn fetch(
            &self,
            r: &[aidns_core::probe::FetchRequest],
        ) -> Vec<aidns_core::probe::FetchResult> {
            vec![Default::default(); r.len()]
        }
        fn system_resolve(&self, n: &[String]) -> Vec<Result<Vec<std::net::IpAddr>, String>> {
            vec![Err("no answer".into()); n.len()]
        }
        fn dns_intercepted(&self) -> bool {
            false
        }
    }

    #[test]
    fn a_check_tells_off_from_broken() {
        use aidns_core::platform::fake::{FakePlatform, State};

        let platform = FakePlatform::windows(State::default());
        let context = Context {
            platform: &platform,
            network: &Silent,
            lang: Lang::En,
            schedule: &|_, _| Ok(()),
        };
        let _turn = crate::runner::TEST_TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let check = || run_check(&context, &AtomicBool::new(false), false, false);
        assert_eq!(check(), CheckResult::NotEnabled);
        let mut ledger = aidns_core::ledger::Ledger::new("TEST-PC", "now");
        ledger.applied = Some(aidns_core::ledger::Applied {
            time: "now".into(),
            mode: "split".into(),
            servers: Vec::new(),
            provider: "x".into(),
        });
        ledger.records.push(aidns_core::ledger::Record {
            change: aidns_core::ledger::Change::HostsMarked,
            pending: false,
        });
        aidns_core::flow::save_ledger(&platform, &ledger).unwrap();
        assert_eq!(check(), CheckResult::Broken);
        report_check(CheckResult::AllWork, Lang::En);
    }

    #[test]
    fn a_check_after_a_vpn_runs_update_once_without_auto_check() {
        use aidns_core::platform::fake::{FakePlatform, State};

        let platform = FakePlatform::windows(State::default());
        let context = Context {
            platform: &platform,
            network: &Silent,
            lang: Lang::En,
            schedule: &|_, _| Ok(()),
        };
        let _turn = crate::runner::TEST_TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut ledger = aidns_core::ledger::Ledger::new("TEST-PC", "now");
        ledger.applied = Some(aidns_core::ledger::Applied {
            time: "now".into(),
            mode: "split".into(),
            servers: Vec::new(),
            provider: "x".into(),
        });
        ledger.records.push(aidns_core::ledger::Record {
            change: aidns_core::ledger::Change::HostsMarked,
            pending: false,
        });
        aidns_core::flow::save_ledger(&platform, &ledger).unwrap();
        let output = tempfile::tempdir().unwrap();
        let mut state = crate::runner::settings(&platform);
        state.settings.log_directory = output.path().to_string_lossy().into_owned();
        aidns_core::flow::save_settings(&platform, &mut state, true).unwrap();
        // Repair is off: an ordinary check only reports, a VPN one also sends it through Update.
        assert_eq!(
            run_check(&context, &AtomicBool::new(false), false, false),
            CheckResult::Broken
        );
        assert_eq!(
            run_check(&context, &AtomicBool::new(false), false, true),
            CheckResult::StillBroken
        );
    }

    #[test]
    fn unattended_answers_change_nothing_risky() {
        let mut b = Background(&AtomicBool::new(false));
        assert_eq!(b.required_failure(&[]), RequiredChoice::Exit);
        assert_eq!(b.hosts_entries(&[]), HostsChoice::Keep);
        assert!(b.confirm_changes(&[]) && !b.damaged_ledger("x") && !b.cancelled());
    }
}
