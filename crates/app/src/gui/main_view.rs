//! The main screen: the state with its one button, the services, then everything else.

use aidns_core::flow::actions::Options;
use aidns_core::flow::status::{ServiceStatus, Status};
use aidns_core::flow::{Level, Outcome};
use aidns_core::services::Mode;
use aidns_core::text;
use eframe::egui::{self, Align, Layout, RichText, Sense, pos2, vec2};

use super::App;
use super::motion;
use super::theme::{palette, strong};
use super::toast;
use super::widgets::{self, Tone};
use crate::runner::Action;

/// The progress part of the main card.
#[derive(Clone, PartialEq)]
struct Progress {
    fraction: f32,
    step: Option<String>,
    stop: String,
    can_stop: bool,
}

/// What the large card at the top says.
struct Headline {
    tone: Tone,
    title: String,
    body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceState {
    Opens,
    Uncertain,
    Closed,
}

fn service_state(service: &ServiceStatus) -> ServiceState {
    if !service.verdict.ok {
        ServiceState::Closed
    } else if service.verdict.uncertain {
        ServiceState::Uncertain
    } else {
        ServiceState::Opens
    }
}

/// The three Claude Code checks are shown as one row: it opens only when all three do.
fn grouped(services: &[ServiceStatus]) -> Vec<ServiceStatus> {
    let is_code = |s: &ServiceStatus| s.id.starts_with("code-");
    let mut rows: Vec<ServiceStatus> = services.iter().filter(|s| !is_code(s)).cloned().collect();
    let parts: Vec<&ServiceStatus> = services.iter().filter(|s| is_code(s)).collect();
    if let Some(first) = parts.first() {
        let mut row = (*first).clone();
        row.id = "code".into();
        row.name = "Service.code".into();
        row.mode = if parts.iter().any(|s| s.mode == Mode::Required) {
            Mode::Required
        } else {
            parts
                .iter()
                .map(|s| s.mode)
                .find(|m| *m != Mode::Off)
                .unwrap_or(Mode::Off)
        };
        if let Some(bad) = parts.iter().find(|s| !s.verdict.ok && s.mode != Mode::Off) {
            row.verdict = bad.verdict.clone();
        } else {
            row.verdict.uncertain = parts
                .iter()
                .any(|s| s.verdict.uncertain && s.mode != Mode::Off);
            row.verdict.ok = true;
        }
        rows.push(row);
    }
    rows
}

/// How many steps an action reports, for the progress bar.
fn steps_of(action: Action) -> usize {
    match action {
        Action::Enable | Action::Update => 7,
        Action::Disable => 1,
        Action::Status => 2,
    }
}

impl App {
    fn masthead(&self) -> Headline {
        let make = |tone, title: String, body: String| Headline { tone, title, body };
        if let Some(job) = &self.job {
            let key = match job.action {
                Action::Enable => "Gui.Busy.Enable",
                Action::Update => "Gui.Busy.Update",
                Action::Disable => "Gui.Busy.Disable",
                Action::Status => "Gui.Card.Checking",
            };
            let body = self.steps.last().cloned().unwrap_or_default();
            return make(Tone::Busy, self.t(key), body);
        }
        let Some(s) = &self.status else {
            return make(Tone::Off, self.t("Gui.Card.Unknown"), String::new());
        };
        match s {
            s if s.legacy => make(
                Tone::Warn,
                self.t("Gui.Card.Legacy"),
                self.t("Status.Legacy"),
            ),
            s if s.applied.is_none() && s.owned_changes > 0 => make(
                Tone::Warn,
                self.t("Gui.Card.Leftovers"),
                self.t("Gui.Card.LeftoversHint"),
            ),
            s if s.applied.is_none() => make(
                Tone::Off,
                self.t("Gui.Card.Off"),
                self.t("Gui.Card.OffHint"),
            ),
            s if !s.in_place => make(
                Tone::Warn,
                self.t("Gui.Card.Disturbed"),
                self.t("Gui.Card.DisturbedHint"),
            ),
            s if s.required_failing > 0 => {
                let failing: Vec<String> = grouped(&s.services)
                    .iter()
                    .filter(|x| !x.verdict.ok && x.mode == Mode::Required)
                    .map(|x| text::get(self.lang, &x.name))
                    .collect();
                make(
                    Tone::Bad,
                    text::format(self.lang, "Gui.Card.Broken", &[failing.join(", ")]),
                    self.t("Gui.Card.BrokenHint"),
                )
            }
            s => {
                let provider = s
                    .applied
                    .as_ref()
                    .map(|a| a.provider.clone())
                    .unwrap_or_default();
                make(
                    Tone::Ok,
                    self.t("Gui.Card.On"),
                    text::format(self.lang, "Gui.Card.Through", &[provider]),
                )
            }
        }
    }

    pub(super) fn main_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut chosen = None;
        let status = self.status.as_ref();
        let enabled = status.is_some_and(|s| s.applied.is_some());
        let legacy = status.is_some_and(|s| s.legacy);
        let leftovers = !enabled
            && !legacy
            && status.is_some_and(|s| s.applied.is_none() && s.owned_changes > 0);
        let busy = self.job.is_some();

        let masthead = self.masthead();
        let progress = self.progress_view();
        // One main button: what most people came here to do.
        let main = (!busy).then(|| {
            let (label, hint, action, filled) = if legacy {
                (
                    "Gui.Button.DisableLegacy",
                    "Gui.Hint.Disable",
                    Action::Disable,
                    true,
                )
            } else if leftovers {
                (
                    "Gui.Button.Restore",
                    "Gui.Hint.Restore",
                    Action::Disable,
                    true,
                )
            } else if enabled {
                (
                    "Gui.Button.Disable",
                    "Gui.Hint.Disable",
                    Action::Disable,
                    false,
                )
            } else {
                ("Gui.Button.Enable", "Gui.Hint.Enable", Action::Enable, true)
            };
            (self.t(label), self.t(hint), action, filled)
        });
        let mut stop = false;
        widgets::card(ui, |ui| {
            self.state_card(ui, &masthead);
            ui.add_space(8.0);
            // The button and the progress blend into each other as a run starts and ends.
            let id = ui.scope_id().with("progress");
            stop = motion::lingering(ui, id, progress, |ui, p| {
                widgets::progress_bar(ui, "run", p.fraction, true);
                if let Some(step) = &p.step {
                    widgets::muted(ui, step);
                }
                ui.add_enabled_ui(p.can_stop, |ui| widgets::secondary(ui, &p.stop).clicked())
                    .inner
            })
            .unwrap_or(false);
            let id = ui.scope_id().with("main");
            if let Some(Some(action)) =
                motion::lingering(ui, id, main, |ui, (label, hint, action, filled)| {
                    let response = if *filled {
                        widgets::primary(ui, label)
                    } else {
                        widgets::secondary(ui, label)
                    };
                    widgets::muted(ui, hint);
                    response.clicked().then_some(*action)
                })
            {
                chosen = Some(action);
            }
        });
        if stop && let Some(job) = &self.job {
            job.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            self.stopping = true;
        }

        let refused = (self.close_refused && busy).then(|| self.t("Gui.Close.Busy"));
        widgets::callout(ui, "close", Tone::Warn, refused);
        let vpn = self
            .vpn
            .as_ref()
            .map(|name| text::format(self.lang, "Env.Tunnel", std::slice::from_ref(name)));
        widgets::callout(ui, "vpn", Tone::Warn, vpn);
        let id = ui.scope_id().with("services");
        let has_services = (!busy && self.status.is_some()).then_some(());
        motion::lingering(ui, id, has_services, |ui, ()| self.services_card(ui));
        let id = ui.scope_id().with("actions");
        let idle = (!busy).then_some(());
        if let Some(Some(action)) = motion::lingering(ui, id, idle, |ui, ()| {
            let mut picked = None;
            ui.add_space(4.0);
            widgets::card(ui, |ui| {
                if leftovers || legacy {
                    let title = self.t("Gui.Button.Enable");
                    let hint = self.t("Gui.Hint.Enable");
                    if widgets::action_row(ui, &title, Some(&hint)).clicked() {
                        picked = Some(Action::Enable);
                    }
                    widgets::divider(ui);
                }
                if enabled {
                    let title = self.t("Gui.Button.Update");
                    let hint = self.t("Gui.Hint.Update");
                    if widgets::action_row(ui, &title, Some(&hint)).clicked() {
                        picked = Some(Action::Update);
                    }
                    widgets::divider(ui);
                }
                let title = self.t("Gui.Button.Check");
                let hint = self.t("Gui.Hint.Check");
                if widgets::action_row(ui, &title, Some(&hint)).clicked() {
                    picked = Some(Action::Status);
                }
            });
            picked
        }) {
            chosen = Some(action);
        }
        if let Some(action) = chosen {
            self.start(ctx, action, Options::default());
        }
        self.start_with_windows(ui);

        ui.add_space(4.0);
        let toggle = if self.show_details {
            self.t("Gui.Details.Hide")
        } else {
            self.t("Gui.Details.Show")
        };
        if widgets::disclosure(ui, &toggle, self.show_details).clicked() {
            self.show_details = !self.show_details;
        }
        let id = ui.scope_id().with("details");
        motion::collapsible(ui, id, self.show_details, |ui| {
            widgets::card(ui, |ui| self.details(ui));
        });
    }

    fn state_card(&self, ui: &mut egui::Ui, masthead: &Headline) {
        ui.horizontal_top(|ui| {
            widgets::status_sign(ui, masthead.tone);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                let p = palette(ui);
                let font = strong(ui.ctx(), 22.0);
                widgets::fading_text(ui, "title", &masthead.title, font, p.text);
                let body = egui::TextStyle::Body.resolve(ui.style());
                widgets::fading_text(ui, "body", &masthead.body, body, p.muted);
            });
        });
    }

    /// What the progress part of the card shows while a run goes on.
    fn progress_view(&self) -> Option<Progress> {
        let job = self.job.as_ref()?;
        let total = steps_of(job.action);
        let step = self.steps.len().clamp(1, total);
        let count = [step.to_string(), total.to_string()];
        Some(Progress {
            // The step in progress counts as half done.
            fraction: (step as f32 - 0.5) / total as f32,
            step: (total > 1).then(|| text::format(self.lang, "Gui.Guide.Step", &count)),
            stop: self.t(if self.stopping {
                "Gui.Button.Stopping"
            } else {
                "Gui.Button.Stop"
            }),
            // Turning off is not interrupted: half of it would be harder to undo than all of it.
            can_stop: !self.stopping && job.action != Action::Disable,
        })
    }

    /// Announces how a run ended, over the window, with what it warned about.
    pub(super) fn announce(&self, ctx: &egui::Context) {
        let Some(outcome) = self.last_outcome else {
            return;
        };
        let (key, tone) = match outcome {
            Outcome::Success => ("Gui.Outcome.Success", Tone::Ok),
            Outcome::WithProblems => ("Gui.Outcome.Problems", Tone::Warn),
            Outcome::NoResolver => ("Gui.Outcome.NoResolver", Tone::Bad),
            Outcome::Cancelled => ("Gui.Outcome.Cancelled", Tone::Off),
            Outcome::Busy => ("Gui.Outcome.Busy", Tone::Warn),
            Outcome::Failure | Outcome::Interrupted => ("Gui.Outcome.Failure", Tone::Bad),
        };
        let checked_only = self.last_action == Some(Action::Status);
        // The state of each service has its own card.
        let important: Vec<String> = self
            .events
            .iter()
            .filter(|e| {
                matches!(e.level, Level::Fail | Level::Warn)
                    && e.key != "Status.Legacy"
                    && e.key != "Env.Tunnel"
                    && !e.key.starts_with("Verify.")
                    && !e.key.starts_with("Status.")
            })
            .take(3)
            .map(|e| text::format(self.lang, &e.key, &e.args))
            .collect();
        if checked_only && important.is_empty() {
            return;
        }
        // Without a result to announce, the colour speaks about the warnings themselves.
        let tone = if checked_only { Tone::Warn } else { tone };
        let mut lines = Vec::new();
        if !checked_only {
            lines.push(self.t(key));
        }
        lines.extend(important);
        let notice = toast::Toast::new("outcome", tone, lines.join("\n"));
        toast::show(
            ctx,
            if tone == Tone::Ok {
                notice
            } else {
                notice.sticky()
            },
        );
    }

    fn services_card(&self, ui: &mut egui::Ui) {
        let Some(status) = &self.status else { return };
        let rows = grouped(&status.services);
        let shown: Vec<&ServiceStatus> = rows.iter().filter(|s| s.mode != Mode::Off).collect();
        if shown.is_empty() {
            return;
        }
        let title = if status.applied.is_some() {
            "Gui.Services.On"
        } else {
            "Gui.Services.Off"
        };
        ui.add_space(4.0);
        widgets::card(ui, |ui| {
            ui.horizontal(|ui| {
                let font = strong(ui.ctx(), 16.0);
                ui.label(RichText::new(self.t(title)).font(font));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let working = shown.iter().filter(|s| s.verdict.ok).count();
                    let count = [working.to_string(), shown.len().to_string()];
                    widgets::muted(ui, &text::format(self.lang, "Gui.Services.Count", &count));
                });
            });
            for service in &shown {
                self.service_row(ui, status, service);
            }
            let uncertain: Vec<String> = shown
                .iter()
                .filter(|s| service_state(s) == ServiceState::Uncertain)
                .map(|s| text::get(self.lang, &s.name))
                .collect();
            if !uncertain.is_empty() {
                let note = text::format(self.lang, "Gui.Card.Uncertain", &[uncertain.join(", ")]);
                ui.add(
                    egui::Label::new(RichText::new(note).small().color(palette(ui).warn)).wrap(),
                );
            }
        });
    }

    /// A dot, the name and the state in words: colour alone says nothing to some people.
    fn service_row(&self, ui: &mut egui::Ui, status: &Status, service: &ServiceStatus) {
        let p = palette(ui);
        let (key, color) = match service_state(service) {
            ServiceState::Opens => ("Gui.Service.Opens", p.ok),
            ServiceState::Uncertain => ("Gui.Service.Uncertain", p.warn),
            ServiceState::Closed => (
                "Gui.Service.Closed",
                if service.mode == Mode::Required && status.applied.is_some() {
                    p.bad
                } else {
                    p.off
                },
            ),
        };
        let name = text::get(self.lang, &service.name);
        let state = self.t(key);
        let width = ui.available_width();
        let body = egui::TextStyle::Body.resolve(ui.style());
        let small = egui::TextStyle::Small.resolve(ui.style());
        let words = if service_state(service) == ServiceState::Closed {
            p.muted
        } else {
            color
        };
        let state_galley = ui.painter().layout_no_wrap(state.clone(), small, words);
        let room = (width - state_galley.size().x - 30.0).max(80.0);
        let name_galley = ui.painter().layout(name.clone(), body, p.text, room);
        let height = name_galley.size().y.max(20.0) + 2.0;
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let enabled = ui.is_enabled();
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Label, enabled, format!("{name}: {state}"))
        });
        let middle = rect.center().y;
        widgets::dot(ui.painter(), pos2(rect.left() + 5.0, middle), color);
        let top = middle - name_galley.size().y / 2.0;
        ui.painter()
            .galley(pos2(rect.left() + 20.0, top), name_galley, p.text);
        let place = pos2(
            rect.right() - state_galley.size().x,
            middle - state_galley.size().y / 2.0,
        );
        ui.painter().galley(place, state_galley, words);
    }

    pub(super) fn secret_popup(&mut self, ctx: &egui::Context) {
        if self.found && matches!(self.cat, super::Cat::Unread) {
            let (sender, receiver) = std::sync::mpsc::channel();
            let repaint = ctx.clone();
            std::thread::spawn(move || {
                let _ = sender.send(crate::secret::picture());
                repaint.request_repaint();
            });
            self.cat = super::Cat::Decoding(receiver);
        }
        if let super::Cat::Decoding(receiver) = &self.cat {
            match receiver.try_recv() {
                Ok(Some((width, height, pixels))) => {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [width as usize, height as usize],
                        &pixels,
                    );
                    let texture = ctx.load_texture(
                        "secret",
                        image,
                        egui::TextureOptions {
                            magnification: egui::TextureFilter::Linear,
                            minification: egui::TextureFilter::Linear,
                            wrap_mode: egui::TextureWrapMode::ClampToEdge,
                            mipmap_mode: Some(egui::TextureFilter::Linear),
                        },
                    );
                    self.cat = super::Cat::Ready(texture);
                }
                Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.cat = super::Cat::Missing;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let image = match &self.cat {
            super::Cat::Ready(texture) => Some(texture.clone()),
            _ => None,
        };
        let text = self.t("Gui.Found");
        let close_label = self.t("Gui.Found.Close");
        let shown = self.found.then_some((image, text, close_label));
        let close = self.sheet(ctx, "secret", shown, |ui, (image, text, close_label)| {
            let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                if let Some(texture) = image {
                    let natural = texture.resolution_vec2();
                    let height = 160.0;
                    let width = height * natural.x / natural.y.max(1.0);
                    ui.add(egui::Image::new((texture.id(), egui::vec2(width, height))));
                }
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    let font = strong(ui.ctx(), 17.0);
                    ui.add(egui::Label::new(RichText::new(text).font(font)).wrap());
                    ui.add_space(10.0);
                    if widgets::secondary(ui, close_label).clicked() {
                        close = true;
                    }
                });
            });
            close
        });
        if close == Some(true) {
            self.found = false;
        }
    }

    fn start_with_windows(&mut self, ui: &mut egui::Ui) {
        let Some(autostart) = self.settings.autostart() else {
            return;
        };
        ui.add_space(4.0);
        widgets::card(ui, |ui| {
            let mut on = autostart.on;
            let hint = self.t(super::settings_view::autostart_hint(autostart));
            let title = self.t("Gui.Autostart");
            ui.add_enabled_ui(autostart.allowed || autostart.on, |ui| {
                if widgets::switch_row(ui, &mut on, &title, Some(&hint)).changed() {
                    self.settings.change_autostart(on);
                }
            });
        });
    }

    fn details(&self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("details")
            .max_height(240.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let p = palette(ui);
                for e in self.events.iter().filter(|e| e.level != Level::Trace) {
                    let color = match e.level {
                        Level::Ok => p.ok,
                        Level::Warn => p.warn,
                        Level::Fail => p.bad,
                        Level::Step => p.accent,
                        _ => p.muted,
                    };
                    let line = text::format(self.lang, &e.key, &e.args);
                    ui.add(
                        egui::Label::new(RichText::new(line).small().color(color))
                            .selectable(true)
                            .selectable(true)
                            .wrap(),
                    );
                }
                if let Some(log) = &self.last_log {
                    let line = text::format(self.lang, "Run.Log", std::slice::from_ref(log));
                    ui.add(
                        egui::Label::new(RichText::new(line).small().color(p.muted))
                            .selectable(true)
                            .selectable(true)
                            .wrap(),
                    );
                }
            });
    }
}
