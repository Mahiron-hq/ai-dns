//! The window: one status card, one big button, settings in two levels and a first-run guide.

pub mod settings_view;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod ui_tests;
pub mod worker;

use std::time::Duration;

use aidns_core::flow::actions::Options;
use aidns_core::flow::status::Status;
use aidns_core::flow::{Event, Level, Outcome};
use aidns_core::text::{self, Lang};
use eframe::egui::{self, Align2, Color32, RichText};

use crate::runner::{self, Action};
use settings_view::{Store, SystemStore};
use worker::{Answer, Job, Message, Question};

/// Starts an action in the background and returns its handle.
pub type Starter = Box<dyn Fn(Action, Options, Lang, Box<dyn Fn() + Send>) -> Job>;

fn system_starter() -> Starter {
    Box::new(worker::start)
}

pub const GREEN: Color32 = Color32::from_rgb(46, 160, 67);
pub const RED: Color32 = Color32::from_rgb(207, 34, 46);
pub const AMBER: Color32 = Color32::from_rgb(191, 135, 0);
pub const GREY: Color32 = Color32::from_rgb(110, 118, 129);

pub const ACCENT: Color32 = Color32::from_rgb(31, 111, 235);
const BUTTON_WIDTH: f32 = 300.0;
/// The smallest window the user can make; the tests check that every screen fits it.
const MIN_SIZE: [f32; 2] = [440.0, 480.0];

/// Larger text and roomier controls than the egui defaults, for people who do not use such tools daily.
pub fn apply_style(ctx: &egui::Context) {
    ctx.style_mut(|style| {
        use egui::{FontId, TextStyle};
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(16.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(16.0));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(13.0));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::proportional(22.0));
        style.spacing.button_padding = egui::vec2(14.0, 8.0);
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
    });
}

/// A screen that scrolls when the window is too low for it.
fn scrolled(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, content);
}

/// The main action of a screen: filled with the accent colour.
pub fn primary(ui: &mut egui::Ui, label: &str, enabled: bool, size: egui::Vec2) -> bool {
    let button = egui::Button::new(
        RichText::new(label)
            .size(18.0)
            .strong()
            .color(Color32::WHITE),
    )
    .fill(ACCENT)
    .corner_radius(8)
    .min_size(size);
    ui.add_enabled(enabled, button).clicked()
}

/// One line of the change summary in the user's language.
pub fn summary_line(lang: Lang, line: &str) -> String {
    let parts: Vec<String> = line.split('|').map(str::to_string).collect();
    let key = match parts[0].as_str() {
        "dns" => "Gui.Summary.Dns",
        "split" => "Gui.Summary.Split",
        "route" => "Gui.Summary.Route",
        "policies" => "Gui.Summary.Policies",
        "reset" => "Gui.Summary.Reset",
        _ => return line.to_string(),
    };
    text::format(lang, key, &parts[1..])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Guide(u8),
    Main,
    Settings,
}

pub struct App {
    lang: Lang,
    screen: Screen,
    job: Option<Job>,
    events: Vec<Event>,
    steps: Vec<String>,
    question: Option<(Question, std::sync::mpsc::Sender<Answer>)>,
    status: Option<Status>,
    last_outcome: Option<Outcome>,
    last_action: Option<Action>,
    follow_up: Option<(Action, Outcome)>,
    last_log: Option<String>,
    settings: settings_view::SettingsView,
    store: std::rc::Rc<dyn Store>,
    starter: Starter,
    show_details: bool,
    new_version: Option<String>,
    update_check: Option<std::sync::mpsc::Receiver<Option<String>>>,
}

impl App {
    pub fn new(lang: Lang, first_run: bool) -> App {
        App::with(
            lang,
            first_run,
            std::rc::Rc::new(SystemStore),
            system_starter(),
        )
    }

    pub fn with(
        lang: Lang,
        first_run: bool,
        store: std::rc::Rc<dyn Store>,
        starter: Starter,
    ) -> App {
        App {
            lang,
            screen: if first_run {
                Screen::Guide(0)
            } else {
                Screen::Main
            },
            job: None,
            events: Vec::new(),
            steps: Vec::new(),
            question: None,
            status: None,
            last_outcome: None,
            last_action: None,
            follow_up: None,
            last_log: None,
            settings: settings_view::SettingsView::load(store.clone()),
            store,
            starter,
            show_details: false,
            new_version: None,
            update_check: None,
        }
    }

    /// Shows a link to the release page once `check` reports a newer version.
    pub fn watch_update(&mut self, check: std::sync::mpsc::Receiver<Option<String>>) {
        self.update_check = Some(check);
    }

    fn t(&self, key: &str) -> String {
        text::get(self.lang, key)
    }

    fn start(&mut self, ctx: &egui::Context, action: Action, options: Options) {
        if self.job.is_some() {
            return;
        }
        self.events.clear();
        self.last_outcome = None;
        self.follow_up = None;
        self.launch(ctx, action, options);
    }

    /// Refreshes the status after a run that did not report one, keeping that run's result shown.
    fn check_after(&mut self, ctx: &egui::Context, finished: (Action, Outcome)) {
        self.follow_up = Some(finished);
        self.launch(ctx, Action::Status, Options::default());
    }

    fn launch(&mut self, ctx: &egui::Context, action: Action, options: Options) {
        self.steps.clear();
        let repaint = ctx.clone();
        self.job = Some((self.starter)(
            action,
            Options {
                now: aidns_system::unix_now(),
                ..options
            },
            self.lang,
            Box::new(move || repaint.request_repaint()),
        ));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else { return };
        let mut finished = None;
        while let Ok(message) = job.receiver.try_recv() {
            match message {
                Message::Event(event) => {
                    if event.level == Level::Step {
                        self.steps
                            .push(text::format(self.lang, &event.key, &event.args));
                    }
                    self.events.push(event);
                }
                Message::Ask(question, reply) => self.question = Some((question, reply)),
                Message::Done {
                    outcome,
                    status,
                    log,
                } => finished = Some((outcome, status, log, job.action)),
            }
        }
        if let Some((outcome, status, log, action)) = finished {
            self.job = None;
            if let Some((first, first_outcome)) = self.follow_up.take() {
                self.last_action = Some(first);
                self.last_outcome = Some(first_outcome);
            } else {
                self.last_outcome = Some(outcome);
                self.last_action = Some(action);
                self.last_log = log;
            }
            if let Some(s) = status {
                self.status = Some(*s);
            } else if action != Action::Status {
                self.check_after(ctx, (action, outcome));
            }
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    fn card(&self, ui: &mut egui::Ui) {
        let (color, title, body) = match &self.status {
            None => (GREY, self.t("Gui.Card.Checking"), String::new()),
            Some(s) if s.legacy => (AMBER, self.t("Gui.Card.Legacy"), self.t("Status.Legacy")),
            Some(s) if s.applied.is_none() && s.owned_changes > 0 => (
                AMBER,
                self.t("Gui.Card.Leftovers"),
                self.t("Gui.Card.LeftoversHint"),
            ),
            Some(s) if s.applied.is_none() => {
                (GREY, self.t("Gui.Card.Off"), self.t("Gui.Card.OffHint"))
            }
            Some(s) if !s.in_place => (
                AMBER,
                self.t("Gui.Card.Disturbed"),
                self.t("Gui.Card.DisturbedHint"),
            ),
            Some(s) if s.required_failing > 0 => {
                let failing: Vec<String> = s
                    .services
                    .iter()
                    .filter(|x| !x.verdict.ok && x.mode == aidns_core::services::Mode::Required)
                    .map(|x| text::get(self.lang, &x.name))
                    .collect();
                (
                    RED,
                    text::format(self.lang, "Gui.Card.Broken", &[failing.join(", ")]),
                    self.t("Gui.Card.BrokenHint"),
                )
            }
            Some(s) => {
                let working: Vec<String> = s
                    .services
                    .iter()
                    .filter(|x| {
                        x.verdict.ok
                            && !x.verdict.uncertain
                            && x.mode != aidns_core::services::Mode::Off
                    })
                    .map(|x| text::get(self.lang, &x.name))
                    .collect();
                let uncertain: Vec<String> = s
                    .services
                    .iter()
                    .filter(|x| x.verdict.ok && x.verdict.uncertain)
                    .map(|x| text::get(self.lang, &x.name))
                    .collect();
                let provider = s
                    .applied
                    .as_ref()
                    .map(|a| a.provider.clone())
                    .unwrap_or_default();
                let mut body = text::format(self.lang, "Gui.Card.Through", &[provider]);
                if !uncertain.is_empty() {
                    body.push('\n');
                    body.push_str(&text::format(
                        self.lang,
                        "Gui.Card.Uncertain",
                        &[uncertain.join(", ")],
                    ));
                }
                (
                    GREEN,
                    text::format(self.lang, "Gui.Card.Works", &[working.join(", ")]),
                    body,
                )
            }
        };
        egui::Frame::new()
            .fill(color)
            .corner_radius(10)
            .inner_margin(18)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(title)
                        .size(20.0)
                        .strong()
                        .color(Color32::WHITE),
                );
                if !body.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(body).size(14.0).color(Color32::WHITE));
                }
            });
    }

    fn main_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.card(ui);
        ui.add_space(16.0);
        let status = self.status.as_ref();
        let enabled = status.is_some_and(|s| s.applied.is_some());
        let legacy = status.is_some_and(|s| s.legacy);
        let leftovers = !enabled
            && !legacy
            && status.is_some_and(|s| s.applied.is_none() && s.owned_changes > 0);
        let busy = self.job.is_some();
        let mut chosen = None;
        ui.vertical_centered(|ui| {
            let (label, hint, action) = if enabled {
                ("Gui.Button.Disable", "Gui.Hint.Disable", Action::Disable)
            } else {
                ("Gui.Button.Enable", "Gui.Hint.Enable", Action::Enable)
            };
            let width = ui.available_width().min(BUTTON_WIDTH);
            if primary(ui, &self.t(label), !busy, egui::vec2(width, 56.0)) {
                chosen = Some(action);
            }
            self.hint(ui, hint);
            let mut others = Vec::new();
            if legacy {
                others.push((
                    "Gui.Button.DisableLegacy",
                    "Gui.Hint.Disable",
                    Action::Disable,
                ));
            }
            if leftovers {
                others.push(("Gui.Button.Restore", "Gui.Hint.Restore", Action::Disable));
            }
            if enabled {
                others.push(("Gui.Button.Update", "Gui.Hint.Update", Action::Update));
            }
            others.push(("Gui.Button.Check", "Gui.Hint.Check", Action::Status));
            for (label, hint, action) in others {
                ui.add_space(8.0);
                let button = egui::Button::new(self.t(label)).min_size(egui::vec2(width, 40.0));
                if ui.add_enabled(!busy, button).clicked() {
                    chosen = Some(action);
                }
                self.hint(ui, hint);
            }
        });
        if let Some(action) = chosen {
            self.start(ctx, action, Options::default());
        }
        ui.add_space(12.0);
        if busy {
            self.progress(ui);
        } else if let Some(outcome) = self.last_outcome {
            let (key, color) = match outcome {
                Outcome::Success => ("Gui.Outcome.Success", GREEN),
                Outcome::WithProblems => ("Gui.Outcome.Problems", AMBER),
                Outcome::NoResolver => ("Gui.Outcome.NoResolver", RED),
                Outcome::Cancelled => ("Gui.Outcome.Cancelled", GREY),
                Outcome::Busy => ("Gui.Outcome.Busy", AMBER),
                Outcome::Failure | Outcome::Interrupted => ("Gui.Outcome.Failure", RED),
            };
            let checked_only = self.last_action == Some(Action::Status);
            if !checked_only {
                ui.label(RichText::new(self.t(key)).color(color));
            }
            let important: Vec<&Event> = self
                .events
                .iter()
                .filter(|e| {
                    matches!(e.level, Level::Fail | Level::Warn) && e.key != "Status.Legacy"
                })
                .take(4)
                .collect();
            for e in important {
                ui.label(
                    RichText::new(text::format(self.lang, &e.key, &e.args))
                        .small()
                        .color(if e.level == Level::Fail { RED } else { AMBER }),
                );
            }
        }
        ui.add_space(8.0);
        let toggle = if self.show_details {
            self.t("Gui.Details.Hide")
        } else {
            self.t("Gui.Details.Show")
        };
        if ui.link(toggle).clicked() {
            self.show_details = !self.show_details;
        }
        if self.show_details {
            self.details(ui);
        }
    }

    /// One short line under a button that says what it does.
    fn hint(&self, ui: &mut egui::Ui, key: &str) {
        ui.label(RichText::new(self.t(key)).small().color(GREY));
    }

    fn progress(&mut self, ui: &mut egui::Ui) {
        for (i, step) in self.steps.iter().enumerate() {
            let last = i + 1 == self.steps.len();
            ui.horizontal(|ui| {
                if last {
                    ui.spinner();
                } else {
                    ui.label(RichText::new("✔").color(GREEN));
                }
                ui.label(step);
            });
        }
        if let Some(job) = &self.job
            && ui.button(self.t("Gui.Button.Stop")).clicked()
        {
            job.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn details(&self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .max_height(260.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for e in self.events.iter().filter(|e| e.level != Level::Trace) {
                    let color = match e.level {
                        Level::Ok => GREEN,
                        Level::Warn => AMBER,
                        Level::Fail => RED,
                        Level::Step => Color32::from_rgb(9, 105, 218),
                        _ => GREY,
                    };
                    ui.label(
                        RichText::new(text::format(self.lang, &e.key, &e.args))
                            .small()
                            .color(color),
                    );
                }
                if let Some(log) = &self.last_log {
                    ui.label(
                        RichText::new(text::format(
                            self.lang,
                            "Run.Log",
                            std::slice::from_ref(log),
                        ))
                        .small()
                        .color(GREY),
                    );
                }
            });
    }

    fn dialog(&mut self, ctx: &egui::Context) {
        let Some((question, reply)) = self.question.clone() else {
            return;
        };
        let (title, body, buttons): (String, String, Vec<(String, Answer)>) = match &question {
            Question::Required(ids) => (
                self.t("Gui.Ask.RequiredTitle"),
                text::format(
                    self.lang,
                    "Gui.Ask.Required",
                    &[text::services(self.lang, ids)],
                ),
                vec![
                    (self.t("Gui.Ask.RequiredRemove"), Answer::First),
                    (self.t("Gui.Ask.RequiredOptional"), Answer::Second),
                    (self.t("Gui.Ask.Stop"), Answer::Third),
                ],
            ),
            Question::Hosts(lines) => (
                self.t("Gui.Ask.HostsTitle"),
                text::format(self.lang, "Gui.Ask.Hosts", &[lines.join("\n")]),
                vec![
                    (self.t("Gui.Ask.HostsDisable"), Answer::First),
                    (self.t("Gui.Ask.HostsKeep"), Answer::Second),
                ],
            ),
            Question::Confirm(lines) => (
                self.t("Gui.Ask.ConfirmTitle"),
                lines
                    .iter()
                    .map(|l| format!("• {}", summary_line(self.lang, l)))
                    .collect::<Vec<_>>()
                    .join("\n"),
                vec![
                    (self.t("Gui.Ask.Apply"), Answer::First),
                    (self.t("Gui.Ask.Cancel"), Answer::Second),
                ],
            ),
            Question::DamagedLedger(problem) => (
                self.t("Gui.Ask.LedgerTitle"),
                text::format(self.lang, "Gui.Ask.Ledger", std::slice::from_ref(problem)),
                vec![
                    (self.t("Gui.Ask.LedgerNew"), Answer::First),
                    (self.t("Gui.Ask.Stop"), Answer::Second),
                ],
            ),
        };
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width((ctx.content_rect().width() - 60.0).min(440.0));
                ui.label(body);
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    for (label, answer) in buttons {
                        if ui.button(label).clicked() {
                            let _ = reply.send(answer);
                            self.question = None;
                        }
                    }
                });
            });
    }

    fn guide(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, page: u8) {
        ui.add_space(8.0);
        ui.label(
            RichText::new(text::format(
                self.lang,
                "Gui.Guide.Step",
                &[(page + 1).to_string(), "3".into()],
            ))
            .color(GREY),
        );
        ui.heading(self.t(&format!("Gui.Guide.Title{page}")));
        ui.add_space(6.0);
        ui.label(self.t(&format!("Gui.Guide.Text{page}")));
        ui.add_space(12.0);
        if page == 1 {
            self.settings.service_modes(ui, self.lang, true);
        }
        ui.add_space(20.0);
        ui.horizontal_wrapped(|ui| {
            if page < 2 {
                if primary(ui, &self.t("Gui.Guide.Next"), true, egui::vec2(160.0, 44.0)) {
                    self.screen = Screen::Guide(page + 1);
                }
            } else {
                if primary(
                    ui,
                    &self.t("Gui.Button.Enable"),
                    true,
                    egui::vec2(200.0, 44.0),
                ) {
                    self.settings.save();
                    self.screen = Screen::Main;
                    self.start(ctx, Action::Enable, Options::default());
                }
                if ui.button(self.t("Gui.Guide.Later")).clicked() {
                    self.settings.save();
                    self.screen = Screen::Main;
                    self.start(ctx, Action::Status, Options::default());
                }
            }
            if page > 0 && ui.button(self.t("Gui.Guide.Back")).clicked() {
                self.screen = Screen::Guide(page - 1);
            }
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // The window can stay white until the first input event unless a few frames are drawn.
        if ctx.cumulative_pass_nr() < 3 {
            ctx.request_repaint();
        }
        self.poll(ctx);
        if let Some(found) = self.update_check.as_ref().and_then(|r| r.try_recv().ok()) {
            self.new_version = found;
            self.update_check = None;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&ctx.style()).inner_margin(20))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("AI-DNS").size(24.0).strong());
                    ui.label(RichText::new(crate::config::VERSION).color(GREY));
                    if self.screen == Screen::Main {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let button = egui::Button::new(self.t("Gui.Button.Settings"));
                            if ui.add_enabled(self.job.is_none(), button).clicked() {
                                self.settings =
                                    settings_view::SettingsView::load(self.store.clone());
                                self.screen = Screen::Settings;
                            }
                        });
                    }
                });
                if let Some(version) = &self.new_version {
                    ui.hyperlink_to(
                        text::format(
                            self.lang,
                            "Gui.Update.Available",
                            std::slice::from_ref(version),
                        ),
                        crate::config::RELEASES,
                    );
                }
                ui.add_space(6.0);
                match self.screen {
                    Screen::Guide(page) => {
                        scrolled(ui, |ui| self.guide(ui, ctx, page));
                    }
                    Screen::Main => {
                        scrolled(ui, |ui| self.main_screen(ui, ctx));
                    }
                    Screen::Settings => {
                        let lang_before = self.settings.state.settings.language;
                        if self.settings.show(ui, self.lang) {
                            self.screen = Screen::Main;
                        }
                        if self.settings.state.settings.language != lang_before {
                            self.lang =
                                crate::lang::resolve(None, self.settings.state.settings.language);
                        }
                    }
                }
            });
        self.dialog(ctx);
    }
}

fn icon() -> egui::IconData {
    let bytes = include_bytes!("../../assets/icon-64.rgba");
    egui::IconData {
        rgba: bytes.to_vec(),
        width: 64,
        height: 64,
    }
}

/// Opens the main window.
pub fn run_window() -> i32 {
    let platform = aidns_system::current();
    let state = runner::settings(platform.as_ref());
    let lang = crate::lang::resolve(None, state.settings.language);
    let check_updates = state.settings.check_updates;
    let first_run = platform
        .read_file(&platform.settings_path())
        .ok()
        .flatten()
        .is_none()
        && aidns_core::flow::load_ledger(platform.as_ref()).is_ok_and(|l| l.is_empty());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("AI-DNS")
            .with_inner_size([560.0, 640.0])
            .with_min_inner_size(MIN_SIZE)
            .with_icon(icon()),
        ..Default::default()
    };
    let result = eframe::run_native(
        "AI-DNS",
        options,
        Box::new(move |cc| {
            apply_style(&cc.egui_ctx);
            let mut app = App::new(lang, first_run);
            if check_updates {
                let (sender, receiver) = std::sync::mpsc::channel();
                let repaint = cc.egui_ctx.clone();
                std::thread::spawn(move || {
                    let found = aidns_probe::LiveNetwork::system().ok().and_then(|network| {
                        crate::update::newer_release(&network, crate::config::VERSION)
                    });
                    let _ = sender.send(found);
                    repaint.request_repaint();
                });
                app.watch_update(receiver);
            }
            if !first_run {
                app.start(&cc.egui_ctx, Action::Status, Options::default());
            }
            Ok(Box::new(app))
        }),
    );
    if result.is_ok() { 0 } else { 1 }
}

/// The small window of the scheduled check, with a way to stop it and switch the checks off.
pub fn run_background_check() -> i32 {
    let platform = aidns_system::current();
    if !crate::schedule::due(platform.as_ref(), aidns_system::unix_now()) {
        return 0;
    }
    let state = runner::settings(platform.as_ref());
    let lang = crate::lang::resolve(None, state.settings.language);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("AI-DNS")
            .with_inner_size([420.0, 170.0])
            .with_always_on_top()
            .with_resizable(false)
            .with_icon(icon()),
        ..Default::default()
    };
    let result = eframe::run_native(
        "AI-DNS check",
        options,
        Box::new(move |cc| {
            apply_style(&cc.egui_ctx);
            Ok(Box::new(BackgroundCheck::new(
                lang,
                std::rc::Rc::new(SystemStore),
                move |stop| {
                    let platform = aidns_system::current();
                    match aidns_probe::LiveNetwork::system() {
                        Ok(network) => crate::schedule::run_check(
                            &crate::runner::Context {
                                platform: platform.as_ref(),
                                network: &network,
                                lang,
                                schedule: &|_, _| Ok(()),
                            },
                            &stop,
                            true,
                        ),
                        Err(_) => crate::schedule::CheckResult::Broken,
                    }
                },
                Box::new(move |result| crate::schedule::report_check(result, lang)),
            )))
        }),
    );
    if result.is_ok() { 0 } else { 1 }
}

pub struct BackgroundCheck {
    lang: Lang,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    result: std::sync::mpsc::Receiver<crate::schedule::CheckResult>,
    done: Option<crate::schedule::CheckResult>,
    turned_off: bool,
    store: std::rc::Rc<dyn Store>,
    report: Box<dyn Fn(crate::schedule::CheckResult)>,
}

impl BackgroundCheck {
    pub fn new(
        lang: Lang,
        store: std::rc::Rc<dyn Store>,
        check: impl FnOnce(
            std::sync::Arc<std::sync::atomic::AtomicBool>,
        ) -> crate::schedule::CheckResult
        + Send
        + 'static,
        report: Box<dyn Fn(crate::schedule::CheckResult)>,
    ) -> Self {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (sender, result) = std::sync::mpsc::channel();
        let flag = stop.clone();
        std::thread::spawn(move || {
            let _ = sender.send(check(flag));
        });
        BackgroundCheck {
            lang,
            stop,
            result,
            done: None,
            turned_off: false,
            store,
            report,
        }
    }
}

impl eframe::App for BackgroundCheck {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.done.is_none()
            && let Ok(result) = self.result.try_recv()
        {
            self.done = Some(result);
            (self.report)(result);
            if matches!(
                result,
                crate::schedule::CheckResult::AllWork | crate::schedule::CheckResult::NotEnabled
            ) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        ctx.request_repaint_after(Duration::from_millis(200));
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                if self.done.is_none() {
                    ui.spinner();
                }
                ui.label(text::get(
                    self.lang,
                    if self.done.is_none() {
                        "Gui.Background.Running"
                    } else {
                        "Gui.Background.Done"
                    },
                ));
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if self.done.is_none()
                    && ui.button(text::get(self.lang, "Gui.Button.Stop")).clicked()
                {
                    self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if !self.turned_off
                    && ui
                        .button(text::get(self.lang, "Gui.Background.TurnOff"))
                        .clicked()
                {
                    let mut state = self.store.load();
                    state.settings.auto_check.enabled = false;
                    self.turned_off = self.store.save(&mut state).is_ok();
                }
                if self.done.is_some()
                    && ui
                        .button(text::get(self.lang, "Gui.Background.Close"))
                        .clicked()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            if self.turned_off {
                ui.label(
                    RichText::new(text::get(self.lang, "Gui.Background.TurnedOff")).color(GREY),
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_lines_are_translated() {
        assert_eq!(
            summary_line(Lang::En, "dns|Wi-Fi|1.1.1.1"),
            "\"Wi-Fi\": DNS 1.1.1.1"
        );
        assert_eq!(summary_line(Lang::En, "unknown|x"), "unknown|x");
        for line in [
            "split|1.1.1.1",
            "route|chatgpt|1.1.1.1",
            "policies",
            "reset|Wi-Fi|1.1.1.1",
        ] {
            assert!(!summary_line(Lang::Ru, line).contains('|'), "{line}");
        }
        assert_eq!(icon().rgba.len(), 64 * 64 * 4);
    }
}
