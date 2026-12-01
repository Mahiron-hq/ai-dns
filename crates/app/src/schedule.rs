//! The scheduled check: a task that runs at sign-in, on a network change and every few hours,
//! checks the services and either notifies or repairs. It exists only while AI-DNS is on.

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

pub const TASK_NAME: &str = "AI-DNS\\Check";

/// The Task Scheduler definition. The task runs in the user's session with the highest rights
/// the user has, so it can notify and repair without a UAC prompt.
pub fn task_xml(exe: &str, user: &str, hours: u32, description: &str) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>{description}</Description></RegistrationInfo>
  <Triggers>
    <LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId><Delay>PT2M</Delay></LogonTrigger>
    <TimeTrigger><Enabled>true</Enabled><StartBoundary>2026-01-01T00:00:00</StartBoundary><Repetition><Interval>PT{hours}H</Interval><StopAtDurationEnd>false</StopAtDurationEnd></Repetition></TimeTrigger>
    <EventTrigger><Enabled>true</Enabled><Delay>PT1M</Delay><Subscription>&lt;QueryList&gt;&lt;Query Id="0" Path="Microsoft-Windows-NetworkProfile/Operational"&gt;&lt;Select Path="Microsoft-Windows-NetworkProfile/Operational"&gt;*[System[EventID=10000]]&lt;/Select&gt;&lt;/Query&gt;&lt;/QueryList&gt;</Subscription></EventTrigger>
  </Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>true</RunOnlyIfNetworkAvailable>
    <ExecutionTimeLimit>PT10M</ExecutionTimeLimit>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author"><Exec><Command>"{exe}"</Command><Arguments>--background-check</Arguments></Exec></Actions>
</Task>
"#,
        exe = escape(exe),
        user = escape(user),
        description = escape(description),
    )
}

/// Creates or replaces the task (Windows) or the systemd timer (Linux).
pub fn register(hours: u32, lang: Lang) -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("AI-DNS.exe");
        let user = format!(
            "{}\\{}",
            std::env::var("USERDOMAIN").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default()
        );
        let xml = task_xml(
            &exe.to_string_lossy(),
            &user,
            hours,
            &text::get(lang, "Schedule.Description"),
        );
        let path = std::env::temp_dir().join(format!("ai-dns-task-{}.xml", std::process::id()));
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(xml.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        std::fs::write(&path, utf16).map_err(|e| e.to_string())?;
        let out = aidns_system::exec::run(
            "schtasks",
            &[
                "/Create",
                "/TN",
                TASK_NAME,
                "/XML",
                &path.to_string_lossy(),
                "/F",
            ],
            None,
            std::time::Duration::from_secs(30),
        );
        let _ = std::fs::remove_file(&path);
        let out = out.map_err(|e| e.to_string())?;
        if out.success() {
            Ok(())
        } else {
            Err(out.describe("schtasks"))
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = lang;
        let exe = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("ai-dns");
        let service = format!(
            "[Unit]\nDescription=AI-DNS check\nAfter=network-online.target\n\n[Service]\nType=oneshot\nExecStart={} check --non-interactive\n",
            exe.display()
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
            let out = aidns_system::exec::run(
                "systemctl",
                args,
                None,
                std::time::Duration::from_secs(30),
            )
            .map_err(|e| e.to_string())?;
            if !out.success() {
                return Err(out.describe("systemctl"));
            }
        }
        Ok(())
    }
}

pub fn unregister() -> Result<(), String> {
    #[cfg(windows)]
    {
        let out = aidns_system::exec::run(
            "schtasks",
            &["/Delete", "/TN", TASK_NAME, "/F"],
            None,
            std::time::Duration::from_secs(30),
        )
        .map_err(|e| e.to_string())?;
        if out.success() || out.stderr.contains("cannot find") || out.stdout.is_empty() {
            Ok(())
        } else {
            Err(out.describe("schtasks"))
        }
    }
    #[cfg(target_os = "linux")]
    {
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
}

/// How the task is changed: Some(hours) creates or replaces it, None removes it.
pub type Scheduler = dyn Fn(Option<u32>, Lang) -> Result<(), String>;

pub fn apply(every_hours: Option<u32>, lang: Lang) -> Result<(), String> {
    match every_hours {
        Some(hours) => register(hours, lang),
        None => unregister(),
    }
}

/// The interval the task should have, or None when there should be no task.
pub fn wanted(settings: &Settings, on: bool) -> Option<u32> {
    (on && settings.auto_check.enabled).then_some(settings.auto_check.interval_hours)
}

pub fn is_on(platform: &dyn Platform) -> bool {
    load_ledger(platform).is_ok_and(|l| l.applied.is_some())
}

/// Signing in and connecting to the network start the task within a minute of each other.
const QUIET_SECONDS: u64 = 300;

/// Whether a scheduled run has something to do: AI-DNS is on and was not checked just now.
pub fn due(platform: &dyn Platform, now: u64) -> bool {
    if !is_on(platform) {
        return false;
    }
    let path = platform
        .data_dir()
        .join("last-check")
        .to_string_lossy()
        .into_owned();
    let last = platform
        .read_file(&path)
        .ok()
        .flatten()
        .and_then(|b| String::from_utf8(b).ok()?.trim().parse::<u64>().ok());
    if last.is_some_and(|last| now.abs_diff(last) < QUIET_SECONDS) {
        return false;
    }
    // Without the time the next run only checks once more than needed.
    let _ = platform.write_file(&path, now.to_string().as_bytes());
    true
}

pub fn notify(title: &str, body: &str) {
    let _ = notify_rust::Notification::new()
        .summary(title)
        .body(body)
        .appname("AI-DNS")
        .show();
}

/// What the check decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckResult {
    AllWork,
    Repaired,
    StillBroken,
    Broken,
    NotEnabled,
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

/// Runs the check: status, and Enable again when required services fail and repair is on.
pub fn run_check(context: &Context, stop: &AtomicBool, repair_allowed: bool) -> CheckResult {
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
        return CheckResult::Broken;
    };
    if status.applied.is_none() {
        return CheckResult::NotEnabled;
    }
    if status.required_failing == 0 {
        return CheckResult::AllWork;
    }
    if !(state.settings.auto_check.repair && repair_allowed) || stop.load(Ordering::Relaxed) {
        return CheckResult::Broken;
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
    if result.outcome == Outcome::Success {
        CheckResult::Repaired
    } else {
        CheckResult::StillBroken
    }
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
    let result = run_check(
        &context,
        &AtomicBool::new(false),
        crate::elevate::is_elevated(),
    );
    report_check(result, lang);
    match result {
        CheckResult::AllWork | CheckResult::Repaired | CheckResult::NotEnabled => 0,
        CheckResult::Broken | CheckResult::StillBroken => Outcome::WithProblems as i32,
    }
}

pub fn report_check(result: CheckResult, lang: Lang) {
    let key = match result {
        CheckResult::Repaired => "Check.Repaired",
        CheckResult::StillBroken => "Check.StillBroken",
        CheckResult::Broken => "Check.Broken",
        CheckResult::AllWork | CheckResult::NotEnabled => return,
    };
    notify("AI-DNS", &text::get(lang, key));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_exists_only_while_on_and_runs_once_per_start() {
        use aidns_core::platform::fake::{FakePlatform, State};

        let mut settings = Settings::default();
        assert_eq!(wanted(&settings, true), None);
        settings.auto_check.enabled = true;
        assert_eq!(wanted(&settings, false), None);
        assert_eq!(
            wanted(&settings, true),
            Some(settings.auto_check.interval_hours)
        );

        let platform = FakePlatform::windows(State::default());
        assert!(!due(&platform, 1000), "off: nothing to check");
        let mut ledger = aidns_core::ledger::Ledger::new("PC", "now");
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
        assert!(due(&platform, 1000));
        assert!(!due(&platform, 1060), "sign-in and network start it twice");
        assert!(due(&platform, 1000 + QUIET_SECONDS));
        // A task that waited for the computer to start would add one more run.
        assert!(
            task_xml("a", "b", 1, "c").contains("<StartWhenAvailable>false</StartWhenAvailable>")
        );
    }

    #[test]
    fn task_definition_is_escaped_and_complete() {
        let xml = task_xml(
            "C:\\Program Files\\AI-DNS\\AI-DNS.exe",
            "PC\\Lev & Co",
            6,
            "Checks <services>",
        );
        assert!(
            xml.contains("PT6H")
                && xml.contains("Lev &amp; Co")
                && xml.contains("Checks &lt;services&gt;")
        );
        assert!(
            xml.contains("<RunLevel>HighestAvailable</RunLevel>") && xml.contains("EventID=10000")
        );
        let mut b = Background(&AtomicBool::new(false));
        assert_eq!(b.required_failure(&[]), RequiredChoice::Exit);
        assert_eq!(b.hosts_entries(&[]), HostsChoice::Keep);
        assert!(b.confirm_changes(&[]) && !b.damaged_ledger("x") && !b.cancelled());
        assert!(
            xml.contains("&quot;C:\\Program Files\\AI-DNS\\AI-DNS.exe&quot;")
                || xml.contains("\"C:\\Program Files\\AI-DNS\\AI-DNS.exe\"")
        );
    }
}
