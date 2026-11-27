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
use super::{App, BackgroundCheck, Screen};
use crate::runner::Action;
use crate::schedule::CheckResult;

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

fn status(applied: bool) -> Status {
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
fn a_run_shows_progress_questions_and_the_result() {
    let (mut h, jobs, _) = app(false);
    assert!(has(&h, &en("Gui.Card.Checking")));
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
    assert!(has(&h, "first") && has(&h, "second"));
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
    assert!(has(&h, "Working: ChatGPT") && has(&h, "Example DNS") && has(&h, "Gemini"));
    assert!(!has(&h, "Grok"));

    click(&mut h, "Gui.Details.Show");
    assert!(has(&h, "Note line") && !has(&h, "Trace line") && has(&h, "enable.log"));
    click(&mut h, "Gui.Details.Hide");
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
        click(&mut h, "Gui.Button.Update");
    }
    click(&mut h, "Gui.Button.Check");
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

fn background(
    result: CheckResult,
) -> (
    Harness<'static, BackgroundCheck>,
    Rc<MemoryStore>,
    Rc<std::cell::Cell<usize>>,
) {
    let store = MemoryStore::new();
    let reported = Rc::new(std::cell::Cell::new(0));
    let (s, r) = (store.clone(), reported.clone());
    let mut harness = Harness::builder()
        .with_size([420.0, 200.0])
        .build_eframe(move |_| {
            BackgroundCheck::new(
                Lang::En,
                s,
                move |stop| {
                    while result == CheckResult::Broken && !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    result
                },
                Box::new(move |_| r.set(r.get() + 1)),
            )
        });
    settle(&mut harness);
    (harness, store, reported)
}

fn wait_for_result(h: &mut Harness<'_, BackgroundCheck>) {
    for _ in 0..200 {
        if h.state().done.is_some() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.step();
    }
}

#[test]
fn the_background_window_reports_and_can_switch_checks_off() {
    let (mut h, store, reported) = background(CheckResult::StillBroken);
    wait_for_result(&mut h);
    settle(&mut h);
    assert_eq!(reported.get(), 1);
    assert!(has(&h, &en("Gui.Background.Done")));
    store.state.borrow_mut().settings.auto_check.enabled = true;
    click(&mut h, "Gui.Background.TurnOff");
    assert!(!store.state.borrow().settings.auto_check.enabled);
    assert!(has(&h, &en("Gui.Background.TurnedOff")));
    click(&mut h, "Gui.Background.Close");

    let (mut h, _, reported) = background(CheckResult::AllWork);
    wait_for_result(&mut h);
    assert_eq!(reported.get(), 1);

    let (mut h, _, reported) = background(CheckResult::Broken);
    assert!(has(&h, &en("Gui.Background.Running")));
    click(&mut h, "Gui.Button.Stop");
    assert!(h.state().stop.load(Ordering::Relaxed));
    wait_for_result(&mut h);
    assert_eq!(reported.get(), 1);
}
