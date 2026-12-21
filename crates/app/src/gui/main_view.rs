//! The main screen: the state with its one button, the services, then everything else.

use aidns_core::flow::actions::Options;
use aidns_core::flow::status::{ServiceStatus, Status};
use aidns_core::flow::{Event, Level, Outcome};
use aidns_core::services::Mode;
use aidns_core::text;
use eframe::egui::{self, Align, Layout, RichText, Sense, pos2, vec2};

use super::App;
use super::motion;
use super::theme::{palette, strong};
use super::widgets::{self, Tone};
use crate::runner::Action;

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
        widgets::card(ui, |ui| {
            self.state_card(ui, &masthead);
            ui.add_space(8.0);
            if busy {
                self.progress(ui);
                return;
            }
            // One main button: what most people came here to do.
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
            let label = self.t(label);
            let response = if filled {
                widgets::primary(ui, &label)
            } else {
                widgets::secondary(ui, &label)
            };
            if response.clicked() {
                chosen = Some(action);
            }
            widgets::muted(ui, &self.t(hint));
        });

        self.notices(ui);
        if let Some(name) = &self.vpn {
            let line = text::format(self.lang, "Env.Tunnel", std::slice::from_ref(name));
            widgets::callout(ui, "vpn", Tone::Warn, |ui| {
                ui.add(egui::Label::new(line).wrap());
            });
        }
        if !busy {
            motion::appearing(ui, ui.scope_id().with("services"), |ui| {
                self.services_card(ui)
            });
            ui.add_space(4.0);
            motion::appearing(ui, ui.scope_id().with("actions"), |ui| {
                widgets::card(ui, |ui| {
                    if leftovers || legacy {
                        let title = self.t("Gui.Button.Enable");
                        let hint = self.t("Gui.Hint.Enable");
                        if widgets::action_row(ui, &title, Some(&hint)).clicked() {
                            chosen = Some(Action::Enable);
                        }
                        widgets::divider(ui);
                    }
                    if enabled {
                        let title = self.t("Gui.Button.Update");
                        let hint = self.t("Gui.Hint.Update");
                        if widgets::action_row(ui, &title, Some(&hint)).clicked() {
                            chosen = Some(Action::Update);
                        }
                        widgets::divider(ui);
                    }
                    let title = self.t("Gui.Button.Check");
                    let hint = self.t("Gui.Hint.Check");
                    if widgets::action_row(ui, &title, Some(&hint)).clicked() {
                        chosen = Some(Action::Status);
                    }
                })
            });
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

    fn progress(&mut self, ui: &mut egui::Ui) {
        let Some(job) = &self.job else { return };
        let total = steps_of(job.action);
        let step = self.steps.len().clamp(1, total);
        // The step in progress counts as half done.
        widgets::progress_bar(ui, "run", (step as f32 - 0.5) / total as f32, true);
        if total > 1 {
            let count = [step.to_string(), total.to_string()];
            widgets::muted(ui, &text::format(self.lang, "Gui.Guide.Step", &count));
        }
        let label = self.t(if self.stopping {
            "Gui.Button.Stopping"
        } else {
            "Gui.Button.Stop"
        });
        // Turning off is not interrupted: half of it would be harder to undo than all of it.
        let can_stop = !self.stopping && job.action != Action::Disable;
        let clicked = ui
            .add_enabled_ui(can_stop, |ui| widgets::secondary(ui, &label).clicked())
            .inner;
        if clicked {
            job.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            self.stopping = true;
        }
    }

    /// The result of the last run and what it warned about.
    fn notices(&self, ui: &mut egui::Ui) {
        if self.close_refused && self.job.is_some() {
            widgets::callout(ui, "close", Tone::Warn, |ui| {
                ui.label(self.t("Gui.Close.Busy"));
            });
        }
        if self.job.is_some() {
            return;
        }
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
        // The state of each service has its own card below.
        let important: Vec<&Event> = self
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
            .collect();
        if checked_only && important.is_empty() {
            return;
        }
        // Without a result to announce, the colour speaks about the warnings themselves.
        let tone = if checked_only { Tone::Warn } else { tone };
        widgets::callout(ui, "outcome", tone, |ui| {
            if !checked_only {
                let font = strong(ui.ctx(), 15.0);
                ui.label(RichText::new(self.t(key)).font(font));
            }
            for e in important {
                let line = text::format(self.lang, &e.key, &e.args);
                ui.add(egui::Label::new(RichText::new(line).small()).wrap());
            }
        });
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
        if !self.found {
            return;
        }
        if matches!(self.cat, super::Cat::Unread) {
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
        let share = motion::appear(ctx, egui::Id::unique("secret-open"));
        self.backdrop.paint(ctx, share);
        let p = if ctx.global_style().visuals.dark_mode {
            super::theme::DARK
        } else {
            super::theme::LIGHT
        };
        let frame = egui::Frame::new()
            .fill(p.surface)
            .stroke(egui::Stroke::new(1.0_f32, p.border))
            .corner_radius(12)
            .inner_margin(16)
            .shadow(egui::epaint::Shadow {
                offset: [0, 8],
                blur: 24,
                spread: 0,
                color: egui::Color32::from_black_alpha(70),
            });
        let text = self.t("Gui.Found");
        let close_label = self.t("Gui.Found.Close");
        let mut close = false;
        let response = egui::Modal::new(egui::Id::unique("secret"))
            .backdrop_color(egui::Color32::from_black_alpha(
                ((if p.dark { 90.0 } else { 50.0 }) * share) as u8,
            ))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_max_width((ctx.content_rect().width() - 48.0).min(420.0));
                ui.multiply_opacity(share);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if let Some(texture) = &image {
                        let natural = texture.resolution_vec2();
                        let height = 160.0;
                        let width = height * natural.x / natural.y.max(1.0);
                        ui.add(egui::Image::new((texture.id(), egui::vec2(width, height))));
                    }
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        let font = strong(ui.ctx(), 17.0);
                        ui.add(egui::Label::new(RichText::new(&text).font(font)).wrap());
                        ui.add_space(10.0);
                        if widgets::secondary(ui, &close_label).clicked() {
                            close = true;
                        }
                    });
                });
            });
        motion::grow_layer(
            ctx,
            response.response.layer_id,
            response.response.rect.center(),
            share,
        );
        if close || response.should_close() {
            self.found = false;
        }
    }

    fn start_with_windows(&mut self, ui: &mut egui::Ui) {
        let Some(autostart) = self.autostart else {
            return;
        };
        ui.add_space(4.0);
        widgets::card(ui, |ui| {
            let mut on = autostart.on;
            let hint = self.t(super::settings_view::autostart_hint(autostart));
            let title = self.t("Gui.Autostart");
            ui.add_enabled_ui(autostart.allowed || autostart.on, |ui| {
                if widgets::switch_row(ui, &mut on, &title, Some(&hint)).changed() {
                    self.autostart_error = self.store.set_autostart(on).err();
                    self.autostart = self.store.autostart();
                }
            });
            if let Some(e) = &self.autostart_error {
                let message =
                    text::format(self.lang, "Gui.Autostart.Failed", std::slice::from_ref(e));
                ui.label(RichText::new(message).small().color(palette(ui).bad));
            }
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
                            .wrap(),
                    );
                }
                if let Some(log) = &self.last_log {
                    let line = text::format(self.lang, "Run.Log", std::slice::from_ref(log));
                    ui.add(
                        egui::Label::new(RichText::new(line).small().color(p.muted))
                            .selectable(true)
                            .wrap(),
                    );
                }
            });
    }
}
