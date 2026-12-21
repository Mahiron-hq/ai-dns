use std::rc::Rc;
use std::sync::atomic::Ordering;

use aidns_core::environment::Environment;
use aidns_core::evaluate::{Reason, Verdict};
use aidns_core::flow::status::{ServiceStatus, Status};
use aidns_core::flow::{Event, Level, Outcome};
use aidns_core::ledger::Applied;
use aidns_core::services::Mode;
use aidns_core::text::Lang;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::testing::{Jobs, MemoryStore, click, en, has, settle, starter};
use super::worker::{Answer, Message, Question};
use super::{App, MIN_SIZE, Screen};
use crate::runner::Action;

fn service(id: &str, mode: Mode, ok: bool, uncertain: bool) -> ServiceStatus {
    ServiceStatus {
        id: id.into(),
        name: format!("Service.{id}"),
        mode,
        verdict: Verdict {
            ok,
            uncertain,
            reason: Reason::Region,
            args: Vec::new(),
            address: None,
        },
    }
}

pub(super) fn status(applied: bool) -> Status {
    Status {
        applied: applied.then(|| Applied {
            time: "now".into(),
            mode: "split".into(),
            servers: vec!["1.1.1.1".parse().unwrap()],
            provider: "Example DNS".into(),
        }),
        owned_changes: 0,
        ledger_problem: None,
        adapters: Vec::new(),
        routes: Vec::new(),
        environment: Environment::default(),
        intercepted: false,
        services: vec![
            service("chatgpt", Mode::Required, true, false),
            service("gemini", Mode::Preferred, true, true),
            service("grok", Mode::Off, true, false),
        ],
        required_failing: 0,
        legacy: false,
        in_place: true,
    }
}

fn app(first_run: bool) -> (Harness<'static, App>, Jobs, Rc<MemoryStore>) {
    let jobs = Jobs::default();
    let store = MemoryStore::new();
    let (j, s) = (jobs.clone(), store.clone());
    let mut harness = Harness::builder()
        .with_size([560.0, 1400.0])
        .build_eframe(move |_| App::with(Lang::En, first_run, s, starter(j)));
    settle(&mut harness);
    (harness, jobs, store)
}

fn send(harness: &mut Harness<'_, App>, jobs: &Jobs, message: Message) {
    let sender = jobs.borrow().last().unwrap().sender.clone();
    sender.send(message).unwrap();
    settle(harness);
}

fn done(outcome: Outcome, status: Option<Status>) -> Message {
    Message::Done {
        outcome,
        status: status.map(Box::new),
        log: Some("C:/logs/enable.log".into()),
    }
}

#[test]
fn the_guide_saves_choices_and_starts() {
    let (mut h, jobs, store) = app(true);
    assert!(has(&h, &en("Gui.Guide.Title0")));
    click(&mut h, "Gui.Guide.Next");
    assert!(has(&h, "ChatGPT") && !has(&h, "OpenAI API"));
    click(&mut h, "Gui.Guide.Back");
    assert_eq!(h.state().screen, Screen::Guide(0));
    click(&mut h, "Gui.Guide.Next");
    click(&mut h, "Gui.Guide.Next");
    click(&mut h, "Gui.Button.Enable");
    assert_eq!(h.state().screen, Screen::Main);
    assert_eq!(store.saves.get(), 1);
    assert_eq!(jobs.borrow()[0].action, Action::Enable);

    let (mut h, jobs, _) = app(true);
    click(&mut h, "Gui.Guide.Next");
    click(&mut h, "Gui.Guide.Next");
    click(&mut h, "Gui.Guide.Later");
    assert_eq!(jobs.borrow()[0].action, Action::Status);
}

#[test]
fn the_main_actions_work_from_the_keyboard() {
    let (mut h, jobs, _) = app(false);
    h.get_by_label(&en("Gui.Button.Enable")).focus();
    settle(&mut h);
    h.key_press(eframe::egui::Key::Enter);
    settle(&mut h);
    assert_eq!(jobs.borrow()[0].action, Action::Enable);

    let (mut h, jobs, _) = app(false);
    h.key_press(eframe::egui::Key::Tab);
    settle(&mut h);
    h.key_press(eframe::egui::Key::Tab);
    settle(&mut h);
    h.key_press(eframe::egui::Key::Space);
    settle(&mut h);
    assert!(
        !jobs.borrow().is_empty() || h.state().screen == Screen::Settings,
        "two tabs and a space press a button"
    );
}

#[test]
fn stopping_is_shown_and_costs_no_second_check_when_nothing_changed() {
    let (mut h, jobs, _) = app(false);
    click(&mut h, "Gui.Button.Enable");
    click(&mut h, "Gui.Button.Stop");
    assert!(has(&h, &en("Gui.Button.Stopping")));
    assert!(
        jobs.borrow()[0]
            .stop
            .load(std::sync::atomic::Ordering::Relaxed)
    );
    send(&mut h, &jobs, done(Outcome::Cancelled, None));
    assert_eq!(jobs.borrow().len(), 1, "no check after a stop");
    assert!(has(&h, &en("Gui.Outcome.Cancelled")));
}

#[test]
fn a_stop_that_changed_something_is_followed_by_a_check() {
    let (mut h, jobs, store) = app(false);
    click(&mut h, "Gui.Button.Enable");
    click(&mut h, "Gui.Button.Stop");
    *store.stamp.borrow_mut() = "changed".into();
    send(&mut h, &jobs, done(Outcome::Cancelled, None));
    assert_eq!(jobs.borrow().len(), 2);
    assert_eq!(jobs.borrow()[1].action, Action::Status);
}

#[test]
fn turning_off_cannot_be_stopped() {
    use egui_kittest::kittest::NodeT;
    let (mut h, jobs, _) = app(false);
    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(status(true))));
    click(&mut h, "Gui.Button.Disable");
    assert_eq!(jobs.borrow().last().unwrap().action, Action::Disable);
    let label = en("Gui.Button.Stop");
    let stop = h.get_by_label(&label);
    assert!(stop.accesskit_node().is_disabled());
}

#[test]
fn five_taps_on_the_version_show_a_message() {
    let (mut h, _, _) = app(false);
    for _ in 0..4 {
        h.get_by_label(crate::config::VERSION).click();
        settle(&mut h);
    }
    assert!(!has(&h, &en("Gui.Found")));
    h.get_by_label(crate::config::VERSION).click();
    settle(&mut h);
    assert!(has(&h, &en("Gui.Found")));
    click(&mut h, "Gui.Found.Close");
    settle(&mut h);
    assert!(!has(&h, &en("Gui.Found")));
}

#[test]
fn the_three_claude_code_checks_are_one_row() {
    let (mut h, jobs, _) = app(false);
    click(&mut h, "Gui.Button.Enable");
    let mut shown = status(true);
    shown.services.extend([
        service("code-login", Mode::Required, true, false),
        service("code-site", Mode::Required, false, false),
        service("code-updates", Mode::Required, true, false),
    ]);
    shown.required_failing = 1;
    send(&mut h, &jobs, done(Outcome::Success, Some(shown)));
    assert!(has(
        &h,
        &format!("Claude Code: {}", en("Gui.Service.Closed"))
    ));
    assert!(!has(&h, "Claude Code: claude.com"));

    let mut working = status(true);
    working.services.extend([
        service("code-login", Mode::Required, true, false),
        service("code-site", Mode::Required, true, true),
    ]);
    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(working)));
    assert!(has(
        &h,
        &format!("Claude Code: {}", en("Gui.Service.Uncertain"))
    ));
}

#[test]
fn a_run_shows_progress_questions_and_the_result() {
    let (mut h, jobs, store) = app(false);
    assert!(has(&h, &en("Gui.Card.Unknown")));
    click(&mut h, "Gui.Button.Enable");
    send(
        &mut h,
        &jobs,
        Message::Event(Event {
            level: Level::Step,
            key: "Run.Log".into(),
            args: vec!["first".into()],
        }),
    );
    send(
        &mut h,
        &jobs,
        Message::Event(Event {
            level: Level::Step,
            key: "Run.Log".into(),
            args: vec!["second".into()],
        }),
    );
    assert!(has(&h, "second") && !has(&h, "first"), "the current step");
    assert!(has(&h, "Step 2 of 7"));
    click(&mut h, "Gui.Button.Stop");
    assert!(jobs.borrow()[0].stop.load(Ordering::Relaxed));

    let (reply, answers) = std::sync::mpsc::channel();
    send(
        &mut h,
        &jobs,
        Message::Ask(Question::Confirm(vec!["dns|Wi-Fi|1.1.1.1".into()]), reply),
    );
    assert!(has(&h, "\"Wi-Fi\": DNS 1.1.1.1"));
    click(&mut h, "Gui.Ask.Apply");
    assert_eq!(answers.try_recv(), Ok(Answer::First));

    for level in [
        Level::Warn,
        Level::Fail,
        Level::Ok,
        Level::Note,
        Level::Trace,
    ] {
        send(
            &mut h,
            &jobs,
            Message::Event(Event {
                level,
                key: "Run.Log".into(),
                args: vec![format!("{level:?} line")],
            }),
        );
    }
    send(&mut h, &jobs, done(Outcome::WithProblems, None));
    assert_eq!(jobs.borrow().len(), 2, "a status check follows");
    assert_eq!(jobs.borrow()[1].action, Action::Status);

    send(&mut h, &jobs, done(Outcome::Success, Some(status(true))));
    assert!(has(&h, &en("Gui.Outcome.Problems")) && has(&h, "Warn line"));
    assert!(has(&h, &en("Gui.Card.On")) && has(&h, "Example DNS"));
    assert!(has(&h, &format!("ChatGPT: {}", en("Gui.Service.Opens"))));
    assert!(
        has(&h, &format!("Gemini: {}", en("Gui.Service.Uncertain"))),
        "an unconfirmed service is not shown as working"
    );
    assert!(!has(&h, "Grok"));

    click(&mut h, "Gui.Details.Show");
    assert!(has(&h, "Note line") && !has(&h, "Trace line") && has(&h, "enable.log"));
    click(&mut h, "Gui.Details.Hide");
    let kept = store
        .run
        .borrow()
        .clone()
        .expect("the run is kept for the next window");
    assert!(kept.events.iter().any(|e| e.args == ["Warn line"]));
    assert_eq!(kept.log.as_deref(), Some("C:/logs/enable.log"));
    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(status(true))));
    assert!(
        !has(&h, &en("Gui.Outcome.Success")),
        "a check reports nothing extra"
    );

    click(&mut h, "Gui.Button.Disable");
    assert_eq!(jobs.borrow()[3].action, Action::Disable);
    for outcome in [
        Outcome::NoResolver,
        Outcome::Cancelled,
        Outcome::Busy,
        Outcome::Failure,
    ] {
        send(&mut h, &jobs, done(outcome, Some(status(false))));
        assert!(has(&h, &en("Gui.Card.Off")));
        click(&mut h, "Gui.Button.Check");
    }
    assert!(
        !has(&h, &en("Gui.Button.Check")),
        "nothing else starts during a run"
    );
}

#[test]
fn a_newer_release_is_linked() {
    let (mut h, _, _) = app(false);
    let (sender, receiver) = std::sync::mpsc::channel();
    h.state_mut().watch_update(receiver);
    sender.send(Some("9.9.9".into())).unwrap();
    settle(&mut h);
    assert!(has(&h, "9.9.9"));
}

#[test]
fn the_card_tells_legacy_broken_and_working_apart() {
    let (mut h, jobs, _) = app(false);
    click(&mut h, "Gui.Button.Check");
    let mut legacy = status(false);
    legacy.legacy = true;
    send(&mut h, &jobs, done(Outcome::Success, Some(legacy)));
    assert!(has(&h, &en("Gui.Card.Legacy")));
    click(&mut h, "Gui.Button.DisableLegacy");
    assert_eq!(jobs.borrow().last().unwrap().action, Action::Disable);

    let mut broken = status(true);
    broken.services[0].verdict.ok = false;
    broken.required_failing = 1;
    send(&mut h, &jobs, done(Outcome::Success, Some(broken)));
    assert!(has(&h, "Not working: ChatGPT"));
}

#[test]
fn every_question_can_be_answered() {
    let cases = [
        (
            Question::Required(vec!["Claude".into()]),
            "Gui.Ask.RequiredRemove",
            Answer::First,
        ),
        (
            Question::Required(vec!["Claude".into()]),
            "Gui.Ask.RequiredOptional",
            Answer::Second,
        ),
        (
            Question::Hosts(vec!["1.2.3.4 chatgpt.com".into()]),
            "Gui.Ask.HostsKeep",
            Answer::Second,
        ),
        (
            Question::DamagedLedger("broken".into()),
            "Gui.Ask.LedgerNew",
            Answer::First,
        ),
        (
            Question::Confirm(vec!["policies".into()]),
            "Gui.Ask.Cancel",
            Answer::Second,
        ),
    ];
    for (question, button, expected) in cases {
        let (mut h, jobs, _) = app(false);
        click(&mut h, "Gui.Button.Check");
        let (reply, answers) = std::sync::mpsc::channel();
        send(&mut h, &jobs, Message::Ask(question, reply));
        click(&mut h, button);
        assert_eq!(answers.try_recv(), Ok(expected));
        assert!(h.state().question.is_none());
    }
}

#[test]
fn settings_open_change_language_and_close() {
    let (mut h, jobs, store) = app(false);
    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(status(false))));
    click(&mut h, "Gui.Button.Settings");
    assert_eq!(h.state().screen, Screen::Settings);
    h.get_by_label("Русский").click();
    settle(&mut h);
    assert_eq!(h.state().lang, Lang::Ru);
    assert_eq!(store.saves.get(), 1);
    h.get_by_label(&aidns_core::text::get(Lang::Ru, "Gui.Settings.Back"))
        .click();
    settle(&mut h);
    assert_eq!(h.state().screen, Screen::Main);
}

/// Everything on screen must be inside the narrowest window the user can make.
fn assert_fits<S>(harness: &Harness<'_, S>, width: f32, screen: &str) {
    use egui_kittest::kittest::NodeT;
    let mut checked = 0;
    for node in harness.root().children_recursive() {
        let Some(bounds) = node.accesskit_node().bounding_box() else {
            continue;
        };
        checked += 1;
        assert!(
            bounds.x0 >= -0.5 && bounds.x1 <= f64::from(width) + 0.5,
            "{screen}: {:?} spans {:.0}..{:.0} of {width}",
            node.accesskit_node()
                .label()
                .or(node.accesskit_node().value()),
            bounds.x0,
            bounds.x1
        );
    }
    assert!(checked > 3, "{screen}: only {checked} elements");
}

#[test]
fn every_screen_fits_the_smallest_window_in_both_languages() {
    const WIDTH: f32 = super::MIN_SIZE[0];
    for lang in [Lang::En, Lang::Ru] {
        let jobs = Jobs::default();
        let store = MemoryStore::new();
        {
            let mut state = store.state.borrow_mut();
            let s = &mut state.settings;
            s.auto_check.enabled = true;
            s.custom_services.push(aidns_core::settings::CustomService {
                domain: "a-rather-long-name-of-a-site.example.org".into(),
                mode: Mode::Required,
            });
            s.custom_resolvers.push("203.0.113.7".parse().unwrap());
        }
        store.autostart.set(Some(crate::autostart::Autostart {
            on: false,
            allowed: false,
        }));
        let (j, s) = (jobs.clone(), store.clone());
        let mut h = Harness::builder()
            .with_size([WIDTH, 3000.0])
            .build_eframe(move |cc| {
                super::apply_style(&cc.egui_ctx);
                App::with(lang, true, s, starter(j))
            });
        let label = |key: &str| aidns_core::text::get(lang, key);
        let press = |h: &mut Harness<'_, App>, key: &str| {
            h.query_by_label(&label(key))
                .unwrap_or_else(|| panic!("{lang:?}: no single {key}"))
                .click();
            settle(h);
        };
        settle(&mut h);
        for page in 0..3 {
            assert_fits(&h, WIDTH, &format!("{lang:?} guide {page}"));
            if page < 2 {
                press(&mut h, "Gui.Guide.Next");
            }
        }
        press(&mut h, "Gui.Guide.Later");
        assert_fits(&h, WIDTH, &format!("{lang:?} busy"));
        send(&mut h, &jobs, done(Outcome::Success, Some(status(false))));
        press(&mut h, "Gui.Button.Check");
        let long = "a long explanation from the system that has to wrap ".repeat(4);
        send(
            &mut h,
            &jobs,
            Message::Event(Event {
                level: Level::Fail,
                key: "Rollback.Failed".into(),
                args: vec!["What.Ipv6|Wi-Fi".into(), long.clone()],
            }),
        );
        let mut leftovers = status(false);
        leftovers.owned_changes = 3;
        let mut disturbed = status(true);
        disturbed.in_place = false;
        let mut legacy = status(false);
        legacy.legacy = true;
        for (name, state) in [
            ("working", status(true)),
            ("off", status(false)),
            ("leftovers", leftovers),
            ("disturbed", disturbed),
            ("legacy", legacy),
        ] {
            send(&mut h, &jobs, done(Outcome::WithProblems, Some(state)));
            assert_fits(&h, WIDTH, &format!("{lang:?} {name}"));
            press(&mut h, "Gui.Button.Check");
        }
        press(&mut h, "Gui.Details.Show");
        assert_fits(&h, WIDTH, &format!("{lang:?} details"));

        let (reply, _answers) = std::sync::mpsc::channel();
        send(
            &mut h,
            &jobs,
            Message::Ask(Question::Required(vec!["claude".into()]), reply),
        );
        assert_fits(&h, WIDTH, &format!("{lang:?} question"));
        press(&mut h, "Gui.Ask.RequiredOptional");
        send(&mut h, &jobs, done(Outcome::Success, Some(status(false))));

        press(&mut h, "Gui.Button.Settings");
        assert_fits(&h, WIDTH, &format!("{lang:?} basic settings"));
        press(&mut h, "Gui.Settings.Advanced");
        assert_fits(&h, WIDTH, &format!("{lang:?} advanced settings"));
    }
}

#[test]
fn the_buttons_follow_the_state() {
    let (mut h, jobs, _) = app(false);
    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(status(false))));
    assert!(!has(&h, &en("Gui.Button.Update")), "nothing to pick again");
    assert!(has(&h, &en("Gui.Hint.Enable")) && has(&h, &en("Gui.Services.Off")));
    let main = h.get_by_label(&en("Gui.Button.Enable")).rect();
    assert!((main.center().x - 280.0).abs() < 1.0 && main.width() > 400.0);

    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(status(true))));
    assert!(has(&h, &en("Gui.Services.On")));
    click(&mut h, "Gui.Button.Update");
    assert_eq!(jobs.borrow().last().unwrap().action, Action::Update);

    let mut leftovers = status(false);
    leftovers.owned_changes = 1;
    send(&mut h, &jobs, done(Outcome::Success, Some(leftovers)));
    assert!(has(&h, &en("Gui.Card.Leftovers")));
    click(&mut h, "Gui.Button.Restore");
    assert_eq!(jobs.borrow().last().unwrap().action, Action::Disable);

    let mut disturbed = status(true);
    disturbed.in_place = false;
    send(&mut h, &jobs, done(Outcome::Success, Some(disturbed)));
    assert!(has(&h, &en("Gui.Card.Disturbed")));
}

#[test]
fn start_with_windows_is_one_switch_on_the_main_screen() {
    let (mut h, jobs, store) = app(false);
    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(status(false))));
    assert!(!has(&h, &en("Gui.Autostart")), "no icon, no switch");
    let reopen = |h: &mut Harness<'_, App>| {
        click(h, "Gui.Button.Settings");
        click(h, "Gui.Settings.Back");
    };

    store.autostart.set(Some(crate::autostart::Autostart {
        on: false,
        allowed: false,
    }));
    reopen(&mut h);
    click(&mut h, "Gui.Autostart");
    assert!(
        !store.autostart.get().unwrap().on,
        "only the installed copy"
    );

    store.autostart.set(Some(crate::autostart::Autostart {
        on: false,
        allowed: true,
    }));
    reopen(&mut h);
    click(&mut h, "Gui.Autostart");
    assert!(store.autostart.get().unwrap().on);
    store.fail.set(true);
    click(&mut h, "Gui.Autostart");
    assert!(has(&h, "disk is full"));
}

#[test]
fn a_change_made_from_the_icon_is_noticed() {
    let (mut h, jobs, store) = app(false);
    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(status(false))));
    let before = jobs.borrow().len();
    h.state_mut().look_every = std::time::Duration::ZERO;
    settle(&mut h);
    assert_eq!(jobs.borrow().len(), before, "nothing changed");
    *store.stamp.borrow_mut() = "applied".into();
    settle(&mut h);
    assert_eq!(jobs.borrow().len(), before + 1);
    assert_eq!(jobs.borrow().last().unwrap().action, Action::Status);
}

#[test]
fn a_background_status_is_shown_without_a_new_check() {
    let (mut h, jobs, store) = app(false);
    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(status(false))));
    assert!(has(&h, &en("Gui.Card.Off")));
    let before = jobs.borrow().len();
    h.state_mut().look_every = std::time::Duration::ZERO;
    *store.cached.borrow_mut() = Some(status(true));
    settle(&mut h);
    assert_eq!(jobs.borrow().len(), before, "no extra check");
    assert!(has(&h, &en("Gui.Card.On")));
}

#[test]
fn a_vpn_is_shown_as_a_warning_without_starting_checks() {
    let (mut h, jobs, store) = app(false);
    h.state_mut().look_every = std::time::Duration::ZERO;
    *store.vpn.borrow_mut() = Some("Happ".into());
    settle(&mut h);
    assert!(jobs.borrow().is_empty(), "nothing to check while off");
    let line = aidns_core::text::format(Lang::En, "Env.Tunnel", &["Happ".to_string()]);
    assert!(has(&h, &line));
    click(&mut h, "Gui.Button.Check");
    send(&mut h, &jobs, done(Outcome::Success, Some(status(true))));
    let before = jobs.borrow().len();
    *store.vpn.borrow_mut() = None;
    settle(&mut h);
    assert_eq!(jobs.borrow().len(), before);
    assert!(!has(&h, &line));
    *store.vpn.borrow_mut() = Some("Happ".into());
    settle(&mut h);
    assert_eq!(jobs.borrow().len(), before);
    assert!(has(&h, &line));
}

#[test]
fn details_of_the_last_run_are_shown_again_and_stay_readable() {
    let store = MemoryStore::new();
    *store.cached.borrow_mut() = Some(status(true));
    *store.run.borrow_mut() = Some(crate::status_cache::Run {
        events: (0..40)
            .map(|k| Event {
                level: Level::Ok,
                key: "Run.Log".into(),
                args: vec![format!("line {k}")],
            })
            .collect(),
        log: Some("enable.log".into()),
    });
    let jobs = Jobs::default();
    let (j, s) = (jobs.clone(), store.clone());
    let mut h = Harness::builder()
        .with_size(MIN_SIZE)
        .build_eframe(move |_| App::with(Lang::En, false, s, starter(j)));
    h.state_mut().look_every = std::time::Duration::ZERO;
    settle(&mut h);
    assert!(has(&h, &en("Gui.Card.On")));
    // The toggle is below the fold of the smallest window.
    h.state_mut().show_details = true;
    settle(&mut h);
    let toggle = h.get_by_label(&en("Gui.Details.Hide")).rect();
    let last = h.get_by_label("Log: enable.log").rect();
    assert!(
        last.bottom() - toggle.bottom() > 200.0,
        "the details keep their height when the page is long"
    );
}
