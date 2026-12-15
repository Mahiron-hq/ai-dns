//! What the notification area icon shows and does. The Windows side is in `windows.rs`.

#[cfg(windows)]
pub mod windows;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

use aidns_core::flow::{HostsChoice, Interaction, Outcome, RequiredChoice};
use aidns_core::hosts::Entry;
use aidns_core::text::{self, Lang};

use crate::schedule::CheckResult;

/// What the tray reads from the computer every few seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub on: bool,
    /// Something is still changed although AI-DNS is off.
    pub leftovers: bool,
    /// Differs after every time AI-DNS is applied.
    pub stamp: String,
    pub auto_check: bool,
    pub quit_turns_off: bool,
    pub interval_hours: u32,
    pub lang: Lang,
    /// A VPN tunnel carries the traffic now.
    pub vpn: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    Enable,
    Disable,
    Check {
        repair: bool,
        vpn: bool,
        silent: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    Action(Outcome),
    Check(CheckResult),
}

pub trait Host {
    fn snapshot(&self) -> Snapshot;
    fn start(&self, work: Work, stop: Arc<AtomicBool>) -> Receiver<Done>;
    fn set_auto_check(&self, on: bool) -> Result<(), String>;
}

const FIRST_DELAY: u64 = 120;
const REFRESH_EVERY: u64 = 15 * 60;
const VPN_DELAY: u64 = 10;
const QUIET: u64 = 300;

/// Decides when the next unattended check runs. The status is refreshed silently every 15
/// minutes while AI-DNS is on, and once when it is off. Periodic checks notify and repair by
/// the auto-check settings; nothing re-picks while a VPN carries the traffic.
#[derive(Debug, Default)]
pub struct Planner {
    seen: bool,
    stamp: String,
    vpn: bool,
    was_on: bool,
    off_checked: bool,
    off_due: Option<u64>,
    refresh_due: Option<u64>,
    period_due: Option<u64>,
    vpn_due: Option<u64>,
    last: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Refresh,
    Off,
    Periodic,
    Vpn,
}

impl Planner {
    pub fn tick(&mut self, now: u64, snapshot: &Snapshot) -> Option<Due> {
        let first = !self.seen;
        self.seen = true;
        let applied_again = self.stamp != snapshot.stamp;
        self.stamp.clone_from(&snapshot.stamp);
        let was_vpn = std::mem::replace(&mut self.vpn, snapshot.vpn);
        let was_on = std::mem::replace(&mut self.was_on, snapshot.on);
        if !snapshot.on {
            self.refresh_due = None;
            self.period_due = None;
            self.vpn_due = None;
            if was_on {
                self.off_checked = false;
                self.off_due = None;
            }
            if self.off_checked {
                return None;
            }
            let due = *self.off_due.get_or_insert(now + FIRST_DELAY);
            if now < due {
                return None;
            }
            self.off_checked = true;
            self.off_due = None;
            self.last = Some(now);
            return Some(Due::Off);
        }
        self.off_checked = false;
        self.off_due = None;
        self.refresh_due = Some(if first {
            now + FIRST_DELAY
        } else if applied_again {
            // Applying has just checked the services.
            now + REFRESH_EVERY
        } else {
            self.refresh_due
                .unwrap_or(now + REFRESH_EVERY)
                .min(now + REFRESH_EVERY)
        });
        let period = u64::from(snapshot.interval_hours) * 3600;
        self.period_due = if snapshot.auto_check {
            Some(match self.period_due {
                Some(due) if !applied_again => due.min(now + period),
                _ if first => now + FIRST_DELAY,
                _ => now + period,
            })
        } else {
            None
        };
        if snapshot.vpn {
            self.vpn_due = None;
        } else if was_vpn {
            let soon = (now + VPN_DELAY).max(self.last.map_or(0, |last| last + QUIET));
            self.vpn_due = Some(soon);
        }
        let auto_due = if snapshot.vpn || self.vpn_due.is_some() {
            None
        } else {
            self.period_due
        };
        let next = [self.refresh_due, auto_due, self.vpn_due]
            .into_iter()
            .flatten()
            .min()?;
        if now < next {
            return None;
        }
        let due = if self.vpn_due.is_some_and(|d| now >= d) {
            Due::Vpn
        } else if auto_due.is_some_and(|d| now >= d) {
            Due::Periodic
        } else {
            Due::Refresh
        };
        self.last = Some(now);
        self.refresh_due = Some(now + REFRESH_EVERY);
        if due != Due::Refresh && self.period_due.is_some_and(|d| now >= d) {
            self.period_due = Some(now + period);
        }
        if due == Due::Vpn {
            self.vpn_due = None;
        }
        Some(due)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Off,
    On,
    Problem,
    Busy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Open,
    TurnOn,
    TurnOff,
    Check,
    Stop,
    ToggleAutoCheck,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Title(String),
    Separator,
    Action {
        command: Command,
        label: String,
        enabled: bool,
        checked: bool,
    },
}

/// A notification: the message in the user's language.
pub type Notice = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaving {
    No,
    /// The run in progress is stopped and must end first.
    Waiting,
    TurningOff,
    Now,
}

struct Running {
    work: Work,
    asked: bool,
    stop: Arc<AtomicBool>,
    done: Receiver<Done>,
}

pub struct Tray<H: Host> {
    host: H,
    planner: Planner,
    snapshot: Snapshot,
    read_at: u64,
    running: Option<Running>,
    broken: bool,
    notified: bool,
    leaving: Leaving,
}

/// How often the files and the network are read, in seconds.
const READ_EVERY: u64 = 2;

impl<H: Host> Tray<H> {
    pub fn new(host: H) -> Tray<H> {
        let snapshot = host.snapshot();
        Tray {
            host,
            planner: Planner::default(),
            snapshot,
            read_at: 0,
            running: None,
            broken: false,
            notified: false,
            leaving: Leaving::No,
        }
    }

    pub fn tick(&mut self, now: u64) -> Option<Notice> {
        let notice = self.finish();
        if now.abs_diff(self.read_at) >= READ_EVERY {
            self.read_at = now;
            self.read();
        }
        if let Some(due) = self.planner.tick(now, &self.snapshot)
            && self.idle()
        {
            let (repair, vpn, silent) = match due {
                Due::Refresh | Due::Off => (false, false, true),
                Due::Periodic => (true, false, false),
                Due::Vpn => (true, true, false),
            };
            self.start(
                Work::Check {
                    repair,
                    vpn,
                    silent,
                },
                false,
            );
        }
        notice
    }

    fn idle(&self) -> bool {
        self.running.is_none() && self.leaving == Leaving::No
    }

    /// Whether the program is on its way out, so its window should close.
    pub fn is_leaving(&self) -> bool {
        self.leaving != Leaving::No
    }

    /// With nothing left running: turns AI-DNS off first when that is what quitting means.
    fn leave(&mut self) {
        self.read();
        let changed = self.snapshot.on || self.snapshot.leftovers;
        if self.snapshot.quit_turns_off && changed {
            self.leaving = Leaving::TurningOff;
            self.start(Work::Disable, true);
        } else {
            self.leaving = Leaving::Now;
        }
    }

    fn read(&mut self) {
        let next = self.host.snapshot();
        if next.stamp != self.snapshot.stamp || !next.on {
            self.broken = false;
            self.notified = false;
        }
        self.snapshot = next;
    }

    fn start(&mut self, work: Work, asked: bool) {
        let stop = Arc::new(AtomicBool::new(false));
        let done = self.host.start(work, stop.clone());
        self.running = Some(Running {
            work,
            asked,
            stop,
            done,
        });
    }

    fn finish(&mut self) -> Option<Notice> {
        let running = self.running.as_ref()?;
        let done = match running.done.try_recv() {
            Ok(done) => done,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => match running.work {
                Work::Check { .. } => Done::Check(CheckResult::Broken),
                Work::Enable | Work::Disable => Done::Action(Outcome::Failure),
            },
        };
        let running = self.running.take()?;
        self.read();
        match self.leaving {
            Leaving::Waiting => {
                self.leave();
                return None;
            }
            Leaving::TurningOff => {
                if done == Done::Action(Outcome::Success) {
                    self.leaving = Leaving::Now;
                    return None;
                }
                // Leaving now would keep AI-DNS working with nothing to show it.
                self.leaving = Leaving::No;
                return Some(self.t("Tray.Notice.QuitFailed"));
            }
            Leaving::No | Leaving::Now => {}
        }
        let was_broken = self.broken;
        let was_reported = self.notified;
        let key = match done {
            Done::Check(result) => {
                self.broken = matches!(result, CheckResult::Broken | CheckResult::StillBroken);
                if result == CheckResult::Busy {
                    self.broken = was_broken;
                } else if !self.broken {
                    self.notified = false;
                }
                if matches!(running.work, Work::Check { silent: true, .. }) {
                    None
                } else {
                    let quiet = running.asked || self.snapshot.auto_check;
                    let key = match result {
                        CheckResult::Adapted => Some("Check.Adapted"),
                        CheckResult::Repaired if quiet => Some("Check.Repaired"),
                        // An unattended check reports a failure once, not every hour.
                        CheckResult::StillBroken if quiet && (running.asked || !was_reported) => {
                            Some("Check.StillBroken")
                        }
                        CheckResult::Broken if quiet && (running.asked || !was_reported) => {
                            Some("Check.Broken")
                        }
                        CheckResult::Busy => None,
                        CheckResult::AllWork if running.asked => Some("Tray.Notice.AllWork"),
                        CheckResult::NotEnabled if running.asked => Some("Tray.Notice.Off"),
                        _ => None,
                    };
                    if key.is_some()
                        && matches!(result, CheckResult::Broken | CheckResult::StillBroken)
                    {
                        self.notified = true;
                    }
                    key
                }
            }
            Done::Action(outcome) => Some(match (running.work, outcome) {
                (_, Outcome::Cancelled) => "Tray.Notice.Stopped",
                (_, Outcome::Busy) => "Gui.Outcome.Busy",
                (Work::Disable, Outcome::Success) => "Tray.Notice.Off",
                (Work::Disable, _) => "Tray.Notice.DisableFailed",
                (_, Outcome::Success) => "Tray.Notice.On",
                (_, Outcome::WithProblems) => "Tray.Notice.OnWithProblems",
                _ => "Tray.Notice.EnableFailed",
            }),
        };
        key.map(|key| self.t(key))
    }

    /// Returns true when the window should be opened.
    pub fn command(&mut self, command: Command) -> (bool, Option<Notice>) {
        let idle = self.idle();
        match command {
            Command::Open => return (true, None),
            Command::TurnOn if idle => self.start(Work::Enable, true),
            Command::TurnOff if idle => self.start(Work::Disable, true),
            Command::Check if idle => self.start(
                Work::Check {
                    repair: false,
                    vpn: false,
                    silent: false,
                },
                true,
            ),
            Command::Stop => self.stop(),
            Command::ToggleAutoCheck => {
                let result = self.host.set_auto_check(!self.snapshot.auto_check);
                self.read();
                if let Err(e) = result {
                    return (
                        false,
                        Some(text::format(self.snapshot.lang, "Schedule.Failed", &[e])),
                    );
                }
            }
            Command::Quit if self.leaving == Leaving::No => {
                // A run is stopped properly first: leaving it half done helps nobody.
                if self.running.is_some() {
                    self.leaving = Leaving::Waiting;
                    self.stop();
                } else {
                    self.leave();
                }
            }
            Command::Quit => {}
            Command::TurnOn | Command::TurnOff | Command::Check => {}
        }
        (false, None)
    }

    fn stop(&mut self) {
        if let Some(running) = &self.running {
            running.stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn should_quit(&self) -> bool {
        self.leaving == Leaving::Now
    }

    fn t(&self, key: &str) -> String {
        text::get(self.snapshot.lang, key)
    }

    pub fn look(&self) -> Look {
        if self.running.is_some() {
            Look::Busy
        } else if (self.snapshot.on && self.broken)
            || (!self.snapshot.on && self.snapshot.leftovers)
        {
            Look::Problem
        } else if self.snapshot.on {
            Look::On
        } else {
            Look::Off
        }
    }

    /// The tooltip and the first line of the menu.
    pub fn title(&self) -> String {
        let key = match (&self.running, self.look()) {
            (Some(running), _) => match running.work {
                Work::Enable => "Tray.Title.Enabling",
                Work::Disable => "Tray.Title.Disabling",
                Work::Check { .. } => "Tray.Title.Checking",
            },
            (None, Look::On) => "Tray.Title.On",
            (None, Look::Problem) if self.snapshot.on => "Tray.Title.Broken",
            (None, Look::Problem) => "Tray.Title.Leftovers",
            _ => "Tray.Title.Off",
        };
        self.t(key)
    }

    pub fn menu(&self) -> Vec<Item> {
        let idle = self.idle();
        let action = |command, key: &str, enabled| Item::Action {
            command,
            label: self.t(key),
            enabled,
            checked: false,
        };
        let mut items = vec![
            Item::Title(self.title()),
            Item::Separator,
            action(Command::Open, "Tray.Open", true),
            if self.snapshot.on {
                action(Command::TurnOff, "Gui.Button.Disable", idle)
            } else {
                action(Command::TurnOn, "Gui.Button.Enable", idle)
            },
        ];
        if !self.snapshot.on && self.snapshot.leftovers {
            items.push(action(Command::TurnOff, "Gui.Button.Restore", idle));
        }
        items.push(action(Command::Check, "Gui.Button.Check", idle));
        if self.running.is_some() {
            items.push(action(Command::Stop, "Gui.Button.Stop", true));
        }
        items.push(Item::Separator);
        items.push(Item::Action {
            command: Command::ToggleAutoCheck,
            label: self.t("Gui.Settings.AutoCheckOn"),
            enabled: true,
            checked: self.snapshot.auto_check,
        });
        items.push(Item::Separator);
        items.push(action(
            Command::Quit,
            match (self.snapshot.on, self.snapshot.quit_turns_off) {
                (true, true) => "Tray.QuitAndOff",
                (true, false) => "Tray.QuitOn",
                (false, _) => "Tray.Quit",
            },
            self.leaving == Leaving::No,
        ));
        items
    }
}

/// Answers for actions started from the menu, where no question can be shown.
pub struct Quiet {
    pub stop: Arc<AtomicBool>,
    /// The user wants to see changes before they happen, so the menu must not make them.
    pub confirm_wanted: bool,
}

impl Interaction for Quiet {
    fn required_failure(&mut self, _: &[String]) -> RequiredChoice {
        RequiredChoice::Exit
    }
    fn hosts_entries(&mut self, _: &[Entry]) -> HostsChoice {
        HostsChoice::Keep
    }
    fn confirm_changes(&mut self, _: &[String]) -> bool {
        !self.confirm_wanted
    }
    fn damaged_ledger(&mut self, _: &str) -> bool {
        false
    }
    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

const SIZE: usize = 64;

/// The program icon with a dot for the state; grey while AI-DNS is off. RGBA, 64 by 64.
pub fn icon(base: &[u8], look: Look) -> Vec<u8> {
    let mut pixels = base.to_vec();
    if look == Look::Off {
        for p in pixels.as_chunks_mut::<4>().0 {
            let grey = ((u32::from(p[0]) * 3 + u32::from(p[1]) * 6 + u32::from(p[2])) / 10) as u8;
            p[..3].fill(grey);
        }
    }
    let dot: [u8; 3] = match look {
        Look::On => [46, 190, 67],
        Look::Off => [150, 156, 164],
        Look::Problem => [230, 60, 50],
        Look::Busy => [240, 170, 0],
    };
    // Large enough to be told apart at 16 pixels.
    let (centre, radius) = (45i32, 18i32);
    for (index, p) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((index % SIZE) as i32, (index / SIZE) as i32);
        let distance = (x - centre).pow(2) + (y - centre).pow(2);
        if distance <= radius.pow(2) {
            let rim = distance > (radius - 3).pow(2);
            p[..3].copy_from_slice(if rim { &[255, 255, 255] } else { &dot });
            p[3] = 255;
        }
    }
    pixels
}

#[cfg(test)]
mod tests;
