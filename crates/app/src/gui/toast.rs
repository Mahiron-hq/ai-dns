//! Notices that float over the bottom of the window instead of pushing the content around.
//!
//! A notice can be read and copied, may carry one action such as "Undo", closes by itself after
//! a while unless the pointer rests on it, and slides in and out.

use eframe::egui::{
    self, Align, Area, Color32, Context, Frame, Id, Layout, Order, RichText, Stroke, pos2, vec2,
};

use super::motion;
use super::theme::{Palette, palette_of};
use super::widgets::{self, Tone};

const LIST: &str = "toasts";
const CHOSEN: &str = "toast-chosen";

#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    id: u64,
    /// Notices of one kind replace each other instead of piling up.
    kind: String,
    tone: Tone,
    text: String,
    action: Option<(String, String)>,
    /// Seconds before it closes by itself; none for one that waits to be closed.
    life: Option<f64>,
    born: f64,
    closing: bool,
}

impl Toast {
    pub fn new(kind: &str, tone: Tone, text: impl Into<String>) -> Toast {
        Toast {
            id: 0,
            kind: kind.into(),
            tone,
            text: text.into(),
            action: None,
            life: Some(if tone == Tone::Bad || tone == Tone::Warn {
                9.0
            } else {
                4.0
            }),
            born: 0.0,
            closing: false,
        }
    }

    /// Stays until it is closed.
    pub fn sticky(mut self) -> Toast {
        self.life = None;
        self
    }

    pub fn brief(mut self) -> Toast {
        self.life = Some(1.6);
        self
    }

    /// A button on the notice; [`chosen`] reports it once when pressed.
    pub fn action(mut self, label: impl Into<String>, key: &str) -> Toast {
        self.action = Some((label.into(), key.into()));
        self
    }
}

pub fn show(ctx: &Context, mut toast: Toast) {
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        let list = d.get_temp_mut_or_default::<Vec<Toast>>(Id::unique(LIST));
        let next = list.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        toast.born = now;
        if let Some(same) = list.iter_mut().find(|t| t.kind == toast.kind && !t.closing) {
            toast.id = same.id;
            *same = toast;
        } else {
            toast.id = next;
            list.push(toast);
        }
        let open = list.iter().filter(|t| !t.closing).count();
        if open > 3
            && let Some(oldest) = list.iter_mut().find(|t| !t.closing)
        {
            oldest.closing = true;
        }
    });
    ctx.request_repaint();
}

/// Closes the notice of this kind, if one is open.
pub fn dismiss(ctx: &Context, kind: &str) {
    ctx.data_mut(|d| {
        let list = d.get_temp_mut_or_default::<Vec<Toast>>(Id::unique(LIST));
        for t in list.iter_mut().filter(|t| t.kind == kind) {
            t.closing = true;
        }
    });
}

/// Whether the action with this key was pressed since the last call.
pub fn chosen(ctx: &Context, key: &str) -> bool {
    ctx.data_mut(|d| {
        let picked = d.get_temp_mut_or_default::<Vec<String>>(Id::unique(CHOSEN));
        let before = picked.len();
        picked.retain(|k| k != key);
        picked.len() != before
    })
}

/// Draws the notices over everything else, newest at the bottom.
pub fn paint(ctx: &Context) {
    let mut list: Vec<Toast> = ctx.data(|d| d.get_temp(Id::unique(LIST)).unwrap_or_default());
    if list.is_empty() {
        return;
    }
    let now = ctx.input(|i| i.time);
    let p: Palette = palette_of(ctx);
    let screen = ctx.content_rect();
    let width = (screen.width() - 32.0).min(440.0);
    let mut bottom = screen.bottom() - 16.0;
    let mut picked = Vec::new();
    for toast in list.iter_mut().rev() {
        let id = Id::unique(("toast", toast.id));
        let share = motion::animate(
            ctx,
            id,
            0.0,
            if toast.closing { 0.0 } else { 1.0 },
            motion::SMOOTH,
        );
        let size = ctx
            .data(|d| d.get_temp::<egui::Vec2>(id.with("size")))
            .unwrap_or(vec2(width, 48.0));
        let top = bottom - size.y + 18.0 * (1.0 - share);
        let area = Area::new(id)
            .order(Order::Foreground)
            .fixed_pos(pos2(screen.center().x - size.x / 2.0, top))
            .show(ctx, |ui| {
                ui.multiply_opacity(share.clamp(0.0, 1.0));
                // As wide as the text needs, up to the width of the window.
                let font = egui::TextStyle::Body.resolve(ui.style());
                let painter = ui.painter().clone();
                let measure = |s: &str, font: egui::FontId| {
                    s.lines()
                        .map(|l| {
                            painter
                                .layout_no_wrap(l.to_string(), font.clone(), p.text)
                                .size()
                                .x
                        })
                        .fold(0.0, f32::max)
                };
                let mut wanted = measure(&toast.text, font) + 10.0 + 8.0 + 24.0 + 8.0;
                if let Some((label, _)) = &toast.action {
                    wanted += measure(label, egui::TextStyle::Button.resolve(ui.style())) + 32.0;
                }
                let inner = wanted.min(width - 28.0).max(120.0);
                let color = toast.tone.color(p);
                Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.7)))
                    .corner_radius(10)
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 6],
                        blur: 18,
                        spread: 0,
                        color: Color32::from_black_alpha(60),
                    })
                    .show(ui, |ui| {
                        ui.set_width(inner);
                        ui.horizontal_top(|ui| {
                            let (dot, _) =
                                ui.allocate_exact_size(vec2(10.0, 18.0), egui::Sense::hover());
                            widgets::dot(ui.painter(), dot.center(), color);
                            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                if widgets::close_mark(ui).clicked() {
                                    toast.closing = true;
                                }
                                if let Some((label, key)) = &toast.action
                                    && widgets::plain(ui, label).clicked()
                                {
                                    picked.push(key.clone());
                                    toast.closing = true;
                                }
                                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                    ui.add(
                                        egui::Label::new(RichText::new(&toast.text).color(p.text))
                                            .selectable(true)
                                            .wrap(),
                                    );
                                });
                            });
                        });
                    });
            });
        let rect = area.response.rect;
        ctx.data_mut(|d| d.insert_temp(id.with("size"), rect.size()));
        // Resting on a notice keeps it open: it may be being read or copied.
        let resting = area.response.contains_pointer();
        if resting {
            toast.born = now;
        }
        if let Some(life) = toast.life
            && now - toast.born > life
        {
            toast.closing = true;
        }
        if !toast.closing {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        bottom -= (rect.height() + 8.0) * share.clamp(0.0, 1.0);
        if toast.closing && share <= 0.0 {
            toast.id = u64::MAX;
        }
    }
    list.retain(|t| t.id != u64::MAX);
    ctx.data_mut(|d| {
        d.insert_temp(Id::unique(LIST), list);
        d.get_temp_mut_or_default::<Vec<String>>(Id::unique(CHOSEN))
            .extend(picked);
    });
}
