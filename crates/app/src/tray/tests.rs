use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};

use super::*;

struct World {
    snapshot: Snapshot,
    started: Vec<(Work, Arc<AtomicBool>, Option<Sender<Done>>)>,
    refuse_save: bool,
}

#[derive(Clone)]
struct Fake(Rc<RefCell<World>>);

impl Fake {
    fn new() -> Fake {
        Fake(Rc::new(RefCell::new(World {
            snapshot: Snapshot {
                on: false,
                leftovers: false,
                stamp: String::new(),
                auto_check: false,
                quit_turns_off: false,
                interval_hours: 1,
                lang: Lang::En,
                vpn: false,
            },
            started: Vec::new(),
            refuse_save: false,
        })))
    }

    fn turn(&self, on: bool, stamp: &str) {
        let snapshot = &mut self.0.borrow_mut().snapshot;
        snapshot.on = on;
        snapshot.stamp = stamp.into();
    }

    fn finish(&self, done: Done) {
        let sender = self.0.borrow_mut().started.last_mut().unwrap().2.take();
        sender.unwrap().send(done).unwrap();
    }

    fn works(&self) -> Vec<Work> {
        self.0.borrow().started.iter().map(|s| s.0).collect()
    }
}

impl Host for Fake {
    fn snapshot(&self) -> Snapshot {
        self.0.borrow().snapshot.clone()
    }
    fn start(&self, work: Work, stop: Arc<AtomicBool>) -> Receiver<Done> {
        let (sender, receiver) = channel();
        self.0.borrow_mut().started.push((work, stop, Some(sender)));
        receiver
    }
    fn set_auto_check(&self, on: bool) -> Result<(), String> {
        let mut world = self.0.borrow_mut();
        if world.refuse_save {
            return Err("disk is full".into());
        }
        world.snapshot.auto_check = on;
        Ok(())
    }
}

fn en(key: &str) -> String {
    text::get(Lang::En, key)
}

fn labels(tray: &Tray<Fake>) -> Vec<(String, bool)> {
    tray.menu()
        .into_iter()
        .filter_map(|item| match item {
            Item::Action { label, enabled, .. } => Some((label, enabled)),
            _ => None,
        })
        .collect()
}

/// Ticks every second of a span and returns the seconds when a check started.
fn ticks(planner: &mut Planner, snapshot: &Snapshot, from: u64, to: u64) -> Vec<u64> {
    (from..to)
        .filter(|now| planner.tick(*now, snapshot).is_some())
        .collect()
}

fn kinds(planner: &mut Planner, snapshot: &Snapshot, from: u64, to: u64) -> Vec<(u64, Due)> {
    (from..to)
        .filter_map(|now| planner.tick(now, snapshot).map(|due| (now, due)))
        .collect()
}

#[test]
fn an_off_state_is_checked_once_and_vpn_toggles_do_nothing() {
    let mut s = Fake::new().snapshot();
    let mut planner = Planner::default();
    assert_eq!(
        ticks(&mut planner, &s, 0, 8000),
        [120],
        "one check while off"
    );
    s.auto_check = true;
    assert!(ticks(&mut planner, &s, 8000, 16000).is_empty(), "off");
    s.vpn = true;
    assert!(ticks(&mut planner, &s, 16000, 17000).is_empty(), "off");
    s.vpn = false;
    assert!(ticks(&mut planner, &s, 17000, 18000).is_empty(), "off");
}

#[test]
fn the_status_is_refreshed_silently_every_15_minutes_while_on() {
    let mut s = Fake::new().snapshot();
    s.on = true;
    s.stamp = "a".into();
    let mut planner = Planner::default();
    assert_eq!(
        kinds(&mut planner, &s, 0, 2000),
        [
            (120, Due::Refresh),
            (1020, Due::Refresh),
            (1920, Due::Refresh)
        ]
    );
}

#[test]
fn a_check_follows_the_start_and_then_the_period() {
    let mut s = Fake::new().snapshot();
    s.on = true;
    s.auto_check = true;
    s.stamp = "a".into();
    let mut planner = Planner::default();
    let events = kinds(&mut planner, &s, 0, 7500);
    let times: Vec<u64> = events.iter().map(|e| e.0).collect();
    assert_eq!(times, [120, 1020, 1920, 2820, 3720, 4620, 5520, 6420, 7320]);
    let periodic: Vec<u64> = events
        .iter()
        .filter(|e| e.1 == Due::Periodic)
        .map(|e| e.0)
        .collect();
    assert_eq!(periodic, [120, 3720, 7320]);
    // A shorter or longer period applies without waiting for the old one to pass.
    s.interval_hours = 6;
    let periodic: Vec<u64> = kinds(&mut planner, &s, 7500, 11000)
        .into_iter()
        .filter(|e| e.1 == Due::Periodic)
        .map(|e| e.0)
        .collect();
    assert_eq!(periodic, [10920]);
    s.interval_hours = 1;
    let periodic: Vec<u64> = kinds(&mut planner, &s, 11000, 15000)
        .into_iter()
        .filter(|e| e.1 == Due::Periodic)
        .map(|e| e.0)
        .collect();
    assert_eq!(periodic, [14600]);
}

#[test]
fn applying_again_postpones_the_periodic_check() {
    let mut s = Fake::new().snapshot();
    s.on = true;
    s.auto_check = true;
    s.stamp = "a".into();
    let mut planner = Planner::default();
    ticks(&mut planner, &s, 0, 500);
    s.stamp = "b".into();
    let periodic: Vec<u64> = kinds(&mut planner, &s, 500, 5000)
        .into_iter()
        .filter(|e| e.1 == Due::Periodic)
        .map(|e| e.0)
        .collect();
    assert_eq!(periodic, [4100]);
}

#[test]
fn a_vpn_off_check_runs_even_without_auto_check() {
    let mut s = Fake::new().snapshot();
    s.on = true;
    s.auto_check = false;
    s.stamp = "a".into();
    let mut planner = Planner::default();
    s.vpn = true;
    assert!(ticks(&mut planner, &s, 0, 100).is_empty());
    s.vpn = false;
    assert_eq!(kinds(&mut planner, &s, 100, 300), [(110, Due::Vpn)]);
    assert!(ticks(&mut planner, &s, 300, 1000).is_empty());
    // While off, one check is enough and a VPN change does not restart it.
    s.on = false;
    s.vpn = true;
    assert!(ticks(&mut planner, &s, 1000, 1020).is_empty());
    s.vpn = false;
    assert!(ticks(&mut planner, &s, 1020, 1100).is_empty());
    assert_eq!(ticks(&mut planner, &s, 1100, 1300), [1120]);
    assert!(ticks(&mut planner, &s, 1300, 3000).is_empty());
}

#[test]
fn a_vpn_off_starts_one_check_and_adaptation_is_reported() {
    let fake = Fake::new();
    fake.turn(true, "a");
    fake.0.borrow_mut().snapshot.vpn = true;
    let mut tray = Tray::new(fake.clone());
    let mut now = 0;
    for _ in 0..30 {
        now += 1;
        tray.tick(now);
    }
    assert!(fake.works().is_empty(), "nothing runs under a VPN");
    fake.0.borrow_mut().snapshot.vpn = false;
    while fake.works().is_empty() {
        now += 1;
        tray.tick(now);
    }
    assert_eq!(
        fake.works(),
        [Work::Check {
            repair: true,
            vpn: true,
            silent: false
        }]
    );
    fake.finish(Done::Check(CheckResult::Adapted));
    assert_eq!(tray.tick(now + 1), Some(en("Check.Adapted")));
    assert!(tray.tick(now + 2).is_none());
}

#[test]
fn a_silent_refresh_is_quiet_and_updates_the_look() {
    let fake = Fake::new();
    fake.turn(true, "a");
    let mut tray = Tray::new(fake.clone());
    let mut now = 0;
    while fake.works().is_empty() {
        now += 1;
        tray.tick(now);
    }
    assert_eq!(
        fake.works(),
        [Work::Check {
            repair: false,
            vpn: false,
            silent: true
        }]
    );
    fake.finish(Done::Check(CheckResult::Broken));
    assert_eq!(tray.tick(now + 1), None, "a silent refresh does not notify");
    assert_eq!(tray.look(), Look::Problem);
    let before = now;
    while fake.works().len() == 1 {
        now += 1;
        tray.tick(now);
    }
    assert_eq!(now - before, 15 * 60);
    fake.finish(Done::Check(CheckResult::AllWork));
    assert_eq!(tray.tick(now + 1), None);
    assert_eq!(tray.look(), Look::On);

    // Turned off: one check is enough, and later time passes quietly.
    fake.turn(false, "");
    let before = fake.works().len();
    while fake.works().len() == before {
        now += 1;
        tray.tick(now);
    }
    assert_eq!(
        fake.works().last(),
        Some(&Work::Check {
            repair: false,
            vpn: false,
            silent: true
        })
    );
    fake.finish(Done::Check(CheckResult::NotEnabled));
    assert_eq!(tray.tick(now + 1), None);
    let count = fake.works().len();
    for _ in 0..2000 {
        now += 1;
        tray.tick(now);
    }
    assert_eq!(fake.works().len(), count, "no repeats while off");
}

#[test]
fn a_vpn_repair_is_not_quiet_and_only_asked_failures_notify_without_auto_check() {
    let fake = Fake::new();
    fake.turn(true, "a");
    let mut tray = Tray::new(fake.clone());
    tray.tick(2);
    tray.command(Command::Check);
    fake.finish(Done::Check(CheckResult::Adapted));
    assert_eq!(tray.tick(3), Some(en("Check.Adapted")));

    tray.command(Command::Check);
    fake.finish(Done::Check(CheckResult::Broken));
    assert_eq!(tray.tick(5), Some(en("Check.Broken")));
}

#[test]
fn the_menu_and_the_look_follow_the_state() {
    let fake = Fake::new();
    let mut tray = Tray::new(fake.clone());
    assert_eq!(tray.look(), Look::Off);
    assert_eq!(tray.title(), en("Tray.Title.Off"));
    let menu = labels(&tray);
    assert!(menu.contains(&(en("Gui.Button.Enable"), true)));
    assert!(menu.contains(&(en("Tray.Quit"), true)));
    assert!(!menu.iter().any(|m| m.0 == en("Gui.Button.Stop")));

    fake.turn(true, "a");
    tray.tick(2);
    assert_eq!(tray.look(), Look::On);
    let menu = labels(&tray);
    assert!(menu.contains(&(en("Gui.Button.Disable"), true)));
    assert!(
        menu.contains(&(en("Tray.QuitOn"), true)),
        "says it stays on"
    );
    fake.0.borrow_mut().snapshot.quit_turns_off = true;
    tray.tick(50);
    assert!(labels(&tray).contains(&(en("Tray.QuitAndOff"), true)));

    fake.turn(false, "");
    fake.0.borrow_mut().snapshot.leftovers = true;
    tray.tick(60);
    assert_eq!(tray.look(), Look::Problem);
    assert_eq!(tray.title(), en("Tray.Title.Leftovers"));
    assert!(labels(&tray).contains(&(en("Gui.Button.Restore"), true)));
}

#[test]
fn menu_actions_run_one_at_a_time_and_report() {
    let fake = Fake::new();
    let mut tray = Tray::new(fake.clone());
    assert_eq!(tray.command(Command::Open), (true, None));
    tray.command(Command::TurnOn);
    assert_eq!(tray.look(), Look::Busy);
    assert_eq!(tray.title(), en("Tray.Title.Enabling"));
    let menu = labels(&tray);
    assert!(menu.contains(&(en("Gui.Button.Enable"), false)));
    assert!(menu.contains(&(en("Gui.Button.Stop"), true)));
    for ignored in [Command::TurnOn, Command::TurnOff, Command::Check] {
        tray.command(ignored);
    }
    assert_eq!(fake.works(), [Work::Enable]);
    assert_eq!(tray.tick(1), None);
    fake.turn(true, "a");
    fake.finish(Done::Action(Outcome::Success));
    assert_eq!(tray.tick(3), Some(en("Tray.Notice.On")));
    assert_eq!(tray.look(), Look::On);

    for (command, done, key) in [
        (
            Command::TurnOn,
            Outcome::WithProblems,
            "Tray.Notice.OnWithProblems",
        ),
        (
            Command::TurnOn,
            Outcome::NoResolver,
            "Tray.Notice.EnableFailed",
        ),
        (Command::TurnOn, Outcome::Busy, "Gui.Outcome.Busy"),
        (Command::TurnOff, Outcome::Success, "Tray.Notice.Off"),
        (
            Command::TurnOff,
            Outcome::Failure,
            "Tray.Notice.DisableFailed",
        ),
        (Command::TurnOff, Outcome::Cancelled, "Tray.Notice.Stopped"),
    ] {
        tray.command(command);
        fake.finish(Done::Action(done));
        assert_eq!(tray.tick(5), Some(en(key)), "{command:?} {done:?}");
    }

    // A run that dies without an answer must not leave the menu locked.
    tray.command(Command::TurnOff);
    assert_eq!(tray.title(), en("Tray.Title.Disabling"));
    fake.0.borrow_mut().started.last_mut().unwrap().2 = None;
    assert_eq!(tray.tick(7), Some(en("Tray.Notice.DisableFailed")));
    tray.command(Command::Check);
    fake.0.borrow_mut().started.last_mut().unwrap().2 = None;
    assert_eq!(tray.tick(9), Some(en("Check.Broken")));
}

#[test]
fn a_failure_is_reported_once_unless_the_user_asked() {
    let fake = Fake::new();
    fake.turn(true, "a");
    fake.0.borrow_mut().snapshot.auto_check = true;
    let mut tray = Tray::new(fake.clone());
    let mut now = 0;
    let mut planned = |tray: &mut Tray<Fake>, result| loop {
        let before = fake.works().len();
        while fake.works().len() == before {
            now += 1;
            tray.tick(now);
        }
        let work = *fake.works().last().unwrap();
        if work
            == (Work::Check {
                repair: false,
                vpn: false,
                silent: true,
            })
        {
            fake.finish(Done::Check(CheckResult::Broken));
            now += 1;
            assert_eq!(tray.tick(now), None, "a silent refresh is quiet");
            continue;
        }
        assert_eq!(
            work,
            Work::Check {
                repair: true,
                vpn: false,
                silent: false
            }
        );
        assert_eq!(tray.title(), en("Tray.Title.Checking"));
        fake.finish(Done::Check(result));
        now += 1;
        break tray.tick(now);
    };
    assert_eq!(planned(&mut tray, CheckResult::AllWork), None);
    assert_eq!(
        planned(&mut tray, CheckResult::Broken),
        Some(en("Check.Broken"))
    );
    assert_eq!(tray.look(), Look::Problem);
    assert_eq!(tray.title(), en("Tray.Title.Broken"));
    assert_eq!(planned(&mut tray, CheckResult::Broken), None);
    assert_eq!(planned(&mut tray, CheckResult::StillBroken), None);
    assert_eq!(
        planned(&mut tray, CheckResult::Repaired),
        Some(en("Check.Repaired"))
    );
    assert_eq!(tray.look(), Look::On);

    for (result, key) in [
        (CheckResult::Broken, "Check.Broken"),
        (CheckResult::Broken, "Check.Broken"),
        (CheckResult::StillBroken, "Check.StillBroken"),
        (CheckResult::AllWork, "Tray.Notice.AllWork"),
        (CheckResult::NotEnabled, "Tray.Notice.Off"),
    ] {
        tray.command(Command::Check);
        assert_eq!(
            fake.works().last(),
            Some(&Work::Check {
                repair: false,
                vpn: false,
                silent: false
            })
        );
        fake.finish(Done::Check(result));
        assert_eq!(tray.tick(1), Some(en(key)), "{result:?}");
    }
}

#[test]
fn stop_automatic_checks_and_quit() {
    let fake = Fake::new();
    let mut tray = Tray::new(fake.clone());
    tray.command(Command::ToggleAutoCheck);
    assert!(fake.snapshot().auto_check);
    assert!(tray.menu().iter().any(|i| matches!(
        i,
        Item::Action {
            command: Command::ToggleAutoCheck,
            checked: true,
            ..
        }
    )));
    fake.0.borrow_mut().refuse_save = true;
    let (_, notice) = tray.command(Command::ToggleAutoCheck);
    assert!(notice.unwrap().contains("disk is full"));

    tray.command(Command::Check);
    tray.command(Command::Stop);
    assert!(fake.0.borrow().started[0].1.load(Ordering::Relaxed));
    fake.finish(Done::Check(CheckResult::NotEnabled));
    tray.tick(1);

    tray.command(Command::TurnOn);
    tray.command(Command::Quit);
    assert!(!tray.should_quit(), "the run ends first");
    assert!(fake.0.borrow().started[1].1.load(Ordering::Relaxed));
    fake.finish(Done::Action(Outcome::Cancelled));
    tray.tick(3);
    assert!(tray.should_quit());
    tray.command(Command::TurnOn);
    assert_eq!(fake.works().len(), 2, "nothing starts while quitting");
}

#[test]
fn quitting_turns_off_first_and_stays_when_that_fails() {
    let fake = Fake::new();
    fake.turn(true, "a");
    fake.0.borrow_mut().snapshot.quit_turns_off = true;
    let mut tray = Tray::new(fake.clone());
    assert!(!tray.is_leaving());
    tray.command(Command::Quit);
    assert_eq!(fake.works(), [Work::Disable]);
    assert!(tray.is_leaving() && !tray.should_quit());
    tray.command(Command::Quit);
    assert_eq!(fake.works().len(), 1);
    fake.finish(Done::Action(Outcome::Busy));
    assert_eq!(tray.tick(1), Some(en("Tray.Notice.QuitFailed")));
    assert!(
        !tray.is_leaving() && !tray.should_quit(),
        "still on, so it stays"
    );

    tray.command(Command::Quit);
    fake.turn(false, "");
    fake.finish(Done::Action(Outcome::Success));
    assert_eq!(tray.tick(3), None);
    assert!(tray.should_quit());

    // Off already: nothing to turn off. Leftovers are restored.
    let mut tray = Tray::new(Fake::new());
    tray.command(Command::Quit);
    assert!(tray.should_quit());
    let fake = Fake::new();
    fake.0.borrow_mut().snapshot.leftovers = true;
    fake.0.borrow_mut().snapshot.quit_turns_off = true;
    let mut tray = Tray::new(fake.clone());
    tray.command(Command::Quit);
    assert_eq!(fake.works(), [Work::Disable]);

    // A run in progress is stopped, and what it left on is then turned off.
    let fake = Fake::new();
    fake.0.borrow_mut().snapshot.quit_turns_off = true;
    let mut tray = Tray::new(fake.clone());
    tray.command(Command::TurnOn);
    tray.command(Command::Quit);
    assert!(fake.0.borrow().started[0].1.load(Ordering::Relaxed));
    fake.turn(true, "a");
    fake.finish(Done::Action(Outcome::Success));
    tray.tick(1);
    assert_eq!(fake.works(), [Work::Enable, Work::Disable]);
}

#[test]
fn the_icon_shows_the_state() {
    let base = include_bytes!("../../assets/icon-64.rgba");
    let looks = [Look::Off, Look::On, Look::Problem, Look::Busy];
    let icons: Vec<Vec<u8>> = looks.iter().map(|l| icon(base, *l)).collect();
    for (i, a) in icons.iter().enumerate() {
        assert_eq!(a.len(), base.len());
        assert!(icons.iter().skip(i + 1).all(|b| a != b));
    }
    assert!(
        icons[0].as_chunks::<4>().0.iter().all(|p| p[3] == 0 || {
            let spread = p[..3].iter().max().unwrap() - p[..3].iter().min().unwrap();
            spread <= 14
        }),
        "grey while off"
    );
    let centre = (45 * 64 + 45) * 4;
    assert_eq!(icons[1][centre..centre + 4], [46, 190, 67, 255]);
}

#[test]
fn menu_answers_never_decide_for_the_user() {
    let stop = Arc::new(AtomicBool::new(false));
    let mut quiet = Quiet {
        stop: stop.clone(),
        confirm_wanted: false,
    };
    assert_eq!(quiet.required_failure(&[]), RequiredChoice::Exit);
    assert_eq!(quiet.hosts_entries(&[]), HostsChoice::Keep);
    assert!(quiet.confirm_changes(&[]) && !quiet.damaged_ledger("x") && !quiet.cancelled());
    quiet.confirm_wanted = true;
    stop.store(true, Ordering::Relaxed);
    assert!(!quiet.confirm_changes(&[]) && quiet.cancelled());
}
