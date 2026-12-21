//! The window: the state with one big button, the services, settings on one page and a
//! first-run guide.

mod blur;
mod geometry;
mod main_view;
mod motion;
pub mod settings_view;
#[cfg(test)]
mod testing;
mod theme;
#[cfg(test)]
mod ui_tests;
mod widgets;
#[cfg(windows)]
pub(crate) mod window;
pub mod worker;

use std::time::Duration;

use aidns_core::flow::actions::Options;
use aidns_core::flow::status::Status;
use aidns_core::flow::{Event, Level, Outcome};
use aidns_core::text::{self, Lang};
use eframe::egui::{self, Align2, RichText};

use crate::autostart::Autostart;

use crate::runner::{self, Action};
use settings_view::{Store, SystemStore};
use worker::{Answer, Job, Message, Question};

/// Starts an action in the background and returns its handle.
pub type Starter = Box<dyn Fn(Action, Options, Lang, Box<dyn Fn() + Send>) -> Job>;

fn system_starter() -> Starter {
    Box::new(worker::start)
}

/// The smallest window the user can make; the tests check that every screen fits it.
const MIN_SIZE: [f32; 2] = [440.0, 480.0];

pub use theme::apply_style;

/// What the window must do by itself after being minimized or asked to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowStep {
    Close,
    /// A run is changing the system; closing now would leave it half done.
    Refuse,
    Nothing,
}

fn window_shuffle(
    close_requested: bool,
    minimized: bool,
    minimize_to_tray: bool,
    running: Option<Action>,
) -> WindowStep {
    let changing = running.is_some_and(|a| a != Action::Status);
    if close_requested && changing {
        WindowStep::Refuse
    } else if !close_requested && minimized && minimize_to_tray && running.is_none() {
        // The icon next to the clock stays and opens a new window.
        WindowStep::Close
    } else {
        WindowStep::Nothing
    }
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
        "ipv6" => "Gui.Summary.Ipv6",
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

/// The hidden picture: decoded once in the background; a failure is not retried.
pub(super) enum Cat {
    Unread,
    Decoding(std::sync::mpsc::Receiver<Option<(u32, u32, Vec<u8>)>>),
    Ready(egui::TextureHandle),
    Missing,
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
    autostart: Option<Autostart>,
    autostart_error: Option<String>,
    close_refused: bool,
    logo: Option<egui::TextureHandle>,
    /// What the ledger looked like when the status was last read.
    seen: String,
    looked: std::time::Instant,
    look_every: Duration,
    new_version: Option<String>,
    update_check: Option<std::sync::mpsc::Receiver<Option<String>>>,
    window: geometry::Tracker,
    taps: u8,
    stopping: bool,
    vpn: Option<String>,
    found: bool,
    cat: Cat,
    backdrop: blur::Backdrop,
    /// The screen drawn last and how many times it has changed, for the slide between them.
    shown: (Screen, u64, f32),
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
        let vpn = store.vpn();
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
            starter,
            show_details: false,
            autostart: store.autostart(),
            autostart_error: None,
            close_refused: false,
            logo: None,
            seen: store.stamp(),
            looked: std::time::Instant::now(),
            look_every: Duration::from_secs(2),
            new_version: None,
            update_check: None,
            window: geometry::Tracker::new(None, MIN_SIZE, None),
            taps: 0,
            stopping: false,
            vpn,
            found: false,
            cat: Cat::Unread,
            backdrop: blur::Backdrop::default(),
            shown: (
                if first_run {
                    Screen::Guide(0)
                } else {
                    Screen::Main
                },
                0,
                0.0,
            ),
            store,
        }
    }

    /// Shows the status checked a moment ago, or checks if there is none.
    pub fn open(&mut self, ctx: &egui::Context) {
        if let Some(status) = self.store.cached_status() {
            self.seen = self.store.stamp();
            self.status = Some(status);
        } else {
            self.start(ctx, Action::Status, Options::default());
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
        self.stopping = false;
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
            let now = self.store.stamp();
            let untouched = now == self.seen;
            self.seen = now;
            if let Some((first, first_outcome)) = self.follow_up.take() {
                self.last_action = Some(first);
                self.last_outcome = Some(first_outcome);
            } else {
                self.last_outcome = Some(outcome);
                self.last_action = Some(action);
                self.last_log = log;
            }
            if let Some(s) = status {
                self.store.remember_status(&s);
                self.status = Some(*s);
            } else if action != Action::Status && !(outcome == Outcome::Cancelled && untouched) {
                self.check_after(ctx, (action, outcome));
            }
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    /// The icon can turn AI-DNS on or off while the window is open.
    fn watch_changes(&mut self, ctx: &egui::Context) {
        ctx.request_repaint_after(self.look_every);
        if self.looked.elapsed() < self.look_every {
            return;
        }
        self.looked = std::time::Instant::now();
        #[cfg(all(windows, not(test)))]
        motion::watch_system(ctx);
        self.vpn = self.store.vpn();
        let now = self.store.stamp();
        if self.job.is_some() || self.screen != Screen::Main {
            return;
        }
        if now != self.seen {
            self.seen = now;
            self.start(ctx, Action::Status, Options::default());
        } else if let Some(status) = self.store.cached_status()
            && self.status.as_ref() != Some(&status)
        {
            self.status = Some(status);
        }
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
        let share = motion::appear(ctx, egui::Id::unique("dialog-open"));
        let shown = egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width((ctx.content_rect().width() - 60.0).min(440.0));
                ui.label(body);
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    for (label, answer) in buttons {
                        if widgets::plain(ui, &label).clicked() {
                            let _ = reply.send(answer);
                            self.question = None;
                        }
                    }
                });
            });
        if let Some(shown) = shown {
            let window = &shown.response;
            motion::grow_layer(ctx, window.layer_id, window.rect.center(), share);
        }
    }

    fn guide(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, page: u8) {
        let step = [(page + 1).to_string(), "3".into()];
        widgets::muted(ui, &text::format(self.lang, "Gui.Guide.Step", &step));
        widgets::progress_bar(ui, "guide", f32::from(page + 1) / 3.0, false);
        widgets::card(ui, |ui| {
            let font = theme::strong(ui.ctx(), 22.0);
            ui.label(RichText::new(self.t(&format!("Gui.Guide.Title{page}"))).font(font));
            ui.add(egui::Label::new(self.t(&format!("Gui.Guide.Text{page}"))).wrap());
        });
        if page == 1 {
            widgets::card(ui, |ui| {
                self.settings.service_modes(ui, self.lang, true);
            });
        }
        ui.add_space(8.0);
        if page < 2 {
            if widgets::primary(ui, &self.t("Gui.Guide.Next")).clicked() {
                self.screen = Screen::Guide(page + 1);
            }
        } else {
            if widgets::primary(ui, &self.t("Gui.Button.Enable")).clicked() {
                self.settings.save();
                self.screen = Screen::Main;
                self.start(ctx, Action::Enable, Options::default());
            }
            if widgets::secondary(ui, &self.t("Gui.Guide.Later")).clicked() {
                self.settings.save();
                self.screen = Screen::Main;
                self.start(ctx, Action::Status, Options::default());
            }
        }
        if page > 0 && widgets::plain(ui, &self.t("Gui.Guide.Back")).clicked() {
            self.screen = Screen::Guide(page - 1);
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let logo = self.logo.get_or_insert_with(|| {
                let bytes = include_bytes!("../../assets/icon-64.rgba");
                let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], bytes);
                ui.ctx()
                    .load_texture("logo", image, egui::TextureOptions::LINEAR)
            });
            ui.add(egui::Image::new((logo.id(), egui::vec2(28.0, 28.0))));
            let font = theme::strong(ui.ctx(), 20.0);
            ui.label(RichText::new("AI-DNS").font(font));
            let muted = theme::palette(ui).muted;
            let version =
                egui::Label::new(RichText::new(crate::config::VERSION).small().color(muted))
                    .sense(egui::Sense::click());
            if ui.add(version).clicked() {
                self.taps = self.taps.saturating_add(1);
                if self.taps >= 5 {
                    self.taps = 0;
                    self.found = true;
                }
            }
            if self.screen == Screen::Main {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = self.t("Gui.Button.Settings");
                    let open = ui
                        .add_enabled_ui(self.job.is_none(), |ui| widgets::plain(ui, &label))
                        .inner;
                    if open.clicked() {
                        self.settings = settings_view::SettingsView::load(self.store.clone());
                        self.screen = Screen::Settings;
                    }
                });
            }
        });
    }

    /// How far the slide to the current screen has gone, 0 to 1. Going deeper comes in from
    /// the right, going back from the left.
    fn slide(&mut self, ctx: &egui::Context) -> f32 {
        let (before, turns, _) = self.shown;
        if before != self.screen {
            motion::hold_entrances(ctx);
            let depth = |s: Screen| match s {
                Screen::Guide(page) => f32::from(page),
                Screen::Main => 10.0,
                Screen::Settings => 11.0,
            };
            let side = if depth(self.screen) > depth(before) {
                1.0
            } else {
                -1.0
            };
            self.shown = (self.screen, turns + 1, side);
        }
        if self.shown.1 == 0 {
            return 1.0;
        }
        motion::animate(
            ctx,
            egui::Id::unique(("slide", self.shown.1)),
            0.0,
            1.0,
            motion::SMOOTH,
        )
    }

    fn watch_window(&mut self, tracker: geometry::Tracker) {
        self.window = tracker;
    }

    fn jot_down_the_window(&mut self, ctx: &egui::Context) {
        let seen = ctx.input(|i| {
            let view = i.viewport();
            Some(geometry::Seen {
                position: view.outer_rect?.min.into(),
                size: view.inner_rect?.size().into(),
                minimized: view.minimized == Some(true),
                maximized: view.maximized == Some(true),
            })
        });
        let now = std::time::Instant::now();
        if let Some(seen) = seen {
            self.window.observe(seen, now);
        }
        self.window.flush(now, false);
        if self.window.pending() {
            ctx.request_repaint_after(Duration::from_millis(1100));
        }
    }

    fn follow_the_window(&mut self, ctx: &egui::Context) {
        let (closing, minimized) = ctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.viewport().minimized == Some(true),
            )
        });
        // There is no icon to go to where autostart is unknown.
        let to_tray = self.autostart.is_some() && self.settings.state.settings.minimize_to_tray;
        let running = self.job.as_ref().map(|j| j.action);
        match window_shuffle(closing, minimized, to_tray, running) {
            WindowStep::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            WindowStep::Refuse => {
                self.close_refused = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            WindowStep::Nothing => {}
        }
        if self.job.is_none() {
            self.close_refused = false;
        }
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.window.flush(std::time::Instant::now(), true);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        // The window can stay white until the first input event unless a few frames are drawn.
        if ctx.cumulative_pass_nr() < 3 {
            ctx.request_repaint();
        }
        #[cfg(not(test))]
        if ctx.cumulative_pass_nr() == 0 {
            motion::watch_system(ctx);
        }
        self.poll(ctx);
        self.watch_changes(ctx);
        if let Some(found) = self.update_check.as_ref().and_then(|r| r.try_recv().ok()) {
            self.new_version = found;
            self.update_check = None;
        }
        self.follow_the_window(ctx);
        self.jot_down_the_window(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&ctx.global_style()).inner_margin(16))
            .show(ui, |ui| {
                widgets::column(ui, |ui| {
                    self.header(ui);
                    if let Some(version) = &self.new_version {
                        ui.hyperlink_to(
                            text::format(
                                self.lang,
                                "Gui.Update.Available",
                                std::slice::from_ref(version),
                            ),
                            crate::config::release_url(version),
                        );
                    }
                });
                ui.add_space(8.0);
                let share = self.slide(ctx);
                let mut place = ui.available_rect_before_wrap();
                place = place.translate(egui::vec2(self.shown.2 * 32.0 * (1.0 - share), 0.0));
                let mut ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(("screen", self.shown.1))
                        .max_rect(place)
                        .layout(*ui.layout()),
                );
                ui.multiply_opacity(share);
                let ui = &mut ui;
                match self.screen {
                    Screen::Guide(page) => {
                        widgets::scrolled(ui, |ui| self.guide(ui, ctx, page));
                    }
                    Screen::Main => {
                        widgets::scrolled(ui, |ui| self.main_screen(ui, ctx));
                    }
                    Screen::Settings => {
                        let lang_before = self.settings.state.settings.language;
                        if self.settings.show(ui, self.lang) {
                            self.screen = Screen::Main;
                            self.autostart = self.store.autostart();
                        }
                        if self.settings.state.settings.language != lang_before {
                            self.lang =
                                crate::lang::resolve(None, self.settings.state.settings.language);
                        }
                    }
                }
            });
        self.dialog(ctx);
        self.secret_popup(ctx);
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

fn desktop() -> Option<geometry::Desktop> {
    #[cfg(windows)]
    {
        window::desktop()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Opens the main window.
pub fn run_window() -> i32 {
    #[cfg(not(windows))]
    crate::schedule::start_background();
    #[cfg(windows)]
    let _only = {
        let name = format!(
            "AI-DNS-Window-{}",
            std::env::var("USERNAME").unwrap_or_default()
        );
        let Some(guard) = crate::instance::acquire(&name) else {
            window::bring_to_front("AI-DNS");
            return 0;
        };
        crate::tray::windows::ensure_running();
        guard
    };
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
    let window_file = geometry::Tracker::file();
    let saved = geometry::Tracker::load(window_file.as_ref());
    let placement = geometry::place(saved, desktop(), MIN_SIZE);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("AI-DNS")
        .with_inner_size(placement.size)
        .with_min_inner_size(MIN_SIZE)
        .with_maximized(placement.maximized)
        .with_icon(icon());
    if let Some(position) = placement.position {
        viewport = viewport.with_position(position);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: placement.position.is_none(),
        ..Default::default()
    };
    let result = eframe::run_native(
        "AI-DNS",
        options,
        Box::new(move |cc| {
            apply_style(&cc.egui_ctx);
            let mut app = App::new(lang, first_run);
            app.watch_window(geometry::Tracker::new(window_file, MIN_SIZE, saved));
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
                app.open(&cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    );
    if result.is_ok() { 0 } else { 1 }
}

/// The `--after-restart` process of the cleanup task.
pub fn run_after_restart() -> i32 {
    #[cfg(windows)]
    {
        crate::tray::windows::turn_off_after_restart()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// The `--tray` process. Linux has no icon, so it opens the window.
pub fn run_tray() -> i32 {
    #[cfg(windows)]
    {
        crate::tray::windows::run()
    }
    #[cfg(not(windows))]
    {
        run_window()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_closes_or_stays_for_the_right_reasons() {
        use WindowStep::{Close, Nothing, Refuse};
        let enable = Some(Action::Enable);
        let check = Some(Action::Status);
        for (closing, minimized, to_tray, running, expected) in [
            (true, false, false, None, Nothing),
            (true, false, false, enable, Refuse),
            (true, false, false, Some(Action::Disable), Refuse),
            (true, false, false, check, Nothing),
            (false, true, true, None, Close),
            (false, true, false, None, Nothing),
            (false, true, true, enable, Nothing),
            (false, false, true, None, Nothing),
        ] {
            assert_eq!(
                window_shuffle(closing, minimized, to_tray, running),
                expected,
                "{closing} {minimized} {to_tray} {running:?}"
            );
        }
    }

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
