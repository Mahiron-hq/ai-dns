//! The few building blocks every screen is made of, so that equal things look equal.

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Rect, Response, RichText, Sense, Shape,
    Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use super::motion::{self, PRESS, QUICK, SMOOTH};
use super::theme::{Palette, palette, strong};

/// The widest the content grows; a wider window gets margins.
const COLUMN: f32 = 520.0;
const SWITCH: Vec2 = vec2(40.0, 22.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Warn,
    Bad,
    Off,
    Busy,
}

impl Tone {
    pub fn color(self, p: Palette) -> Color32 {
        match self {
            Tone::Ok => p.ok,
            Tone::Warn => p.warn,
            Tone::Bad => p.bad,
            Tone::Off => p.off,
            Tone::Busy => p.accent,
        }
    }
}

/// Content in a column of readable width in the middle of the window.
pub fn column(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let available = ui.available_width();
    let width = available.min(COLUMN);
    let mut rect = ui.available_rect_before_wrap();
    rect.min.x += (available - width) / 2.0;
    rect.set_width(width);
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    content(&mut child);
    let used = child.min_rect();
    ui.advance_cursor_after_rect(used);
}

/// Whether a scrolled view hides something above and below what it shows.
pub fn hidden_edges(offset: f32, view: f32, content: f32) -> (bool, bool) {
    (offset > 1.0, offset + view < content - 1.0)
}

/// A scrolling screen; a thin line marks the edge where there is more to see.
pub fn scrolled(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let output = egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            column(ui, |ui| {
                content(ui);
                ui.add_space(16.0);
            });
        });
    let view = output.inner_rect;
    let (above, below) = hidden_edges(
        output.state.clamped_offset().y,
        view.height(),
        output.content_size.y,
    );
    let line = Stroke::new(1.0_f32, palette(ui).border);
    if above {
        ui.painter().hline(view.x_range(), view.top(), line);
    }
    if below {
        ui.painter().hline(view.x_range(), view.bottom(), line);
    }
}

pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui);
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(8)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

/// The name above a group of cards or rows.
pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(10.0);
    let font = strong(ui.ctx(), 16.0);
    ui.label(RichText::new(title).font(font));
}

pub fn muted(ui: &mut Ui, text: &str) {
    let color = palette(ui).muted;
    ui.label(RichText::new(text).small().color(color));
}

pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    let color = palette(ui).border;
    ui.painter().rect_filled(rect, CornerRadius::ZERO, color);
}

/// A title with a line of explanation under it, leaving `trailing` points free on the right.
fn caption_row(
    ui: &mut Ui,
    title: &str,
    description: Option<&str>,
    trailing: f32,
    sense: Sense,
) -> (Rect, Response, Rect) {
    let p = palette(ui);
    let width = ui.available_width();
    let room = (width - trailing - 12.0).max(80.0);
    let body = egui::TextStyle::Body.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    let said = (title.to_string(), description.map(str::to_string));
    let title = ui.painter().layout(title.to_string(), body, p.text, room);
    let description =
        description.map(|text| ui.painter().layout(text.to_string(), small, p.muted, room));
    let texts = title.size().y + description.as_ref().map_or(0.0, |d| d.size().y + 2.0);
    let size = vec2(width, texts.max(30.0) + 6.0);
    let (rect, response) = ui.allocate_exact_size(size, sense);
    // The texts are painted, so screen readers are told what they say.
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(egui::Role::Label, enabled, &said.0);
        info.current_text_value.clone_from(&said.1);
        info
    });
    // The hover background goes under the text.
    let background = ui.painter().add(Shape::Noop);
    if sense.senses_click() {
        let lit = response.hovered() && ui.is_enabled();
        let hover = motion::spring(ui.ctx(), response.id.with("hover"), f32::from(lit), QUICK);
        if hover > 0.0 {
            let fill = p.raised.gamma_multiply(hover);
            let shape = Shape::rect_filled(rect.expand2(vec2(8.0, 2.0)), 4, fill);
            ui.painter().set(background, shape);
        }
    }
    if response.has_focus() && sense.senses_click() {
        ui.painter().rect_stroke(
            rect.expand2(vec2(8.0, 2.0)),
            4,
            Stroke::new(2.0_f32, p.accent),
            StrokeKind::Inside,
        );
    }
    let top = rect.center().y - texts / 2.0;
    let height = title.size().y;
    ui.painter().galley(pos2(rect.left(), top), title, p.text);
    if let Some(description) = description {
        ui.painter()
            .galley(pos2(rect.left(), top + height + 2.0), description, p.muted);
    }
    let rest = Rect::from_min_max(pos2(rect.right() - trailing, rect.top()), rect.max);
    (rect, response, rest)
}

/// A setting that is on or off; the whole row can be clicked.
pub fn switch_row(ui: &mut Ui, on: &mut bool, title: &str, description: Option<&str>) -> Response {
    let (_, mut response, place) = caption_row(ui, title, description, SWITCH.x, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        let mut info = WidgetInfo::selected(egui::Role::CheckBox, enabled, *on, title);
        info.current_text_value = description.map(str::to_string);
        info
    });
    let p = palette(ui);
    let track = Rect::from_center_size(place.center(), SWITCH);
    let ctx = ui.ctx().clone();
    let target = f32::from(u8::from(*on));
    let (at, speed) = motion::drive(&ctx, response.id, target, target, SMOOTH, 0.62);
    let held = response.is_pointer_button_down_on() && enabled;
    let press = motion::spring(
        &ctx,
        response.id.with("press"),
        f32::from(u8::from(held)),
        PRESS,
    );
    let radius = SWITCH.y / 2.0;
    let fill = p.off.lerp_to_gamma(p.accent_fill, at.clamp(0.0, 1.0));
    ui.painter()
        .rect(track, radius, fill, Stroke::NONE, StrokeKind::Outside);
    let knob = ball(track, radius - 3.0, at, speed, press);
    ui.painter()
        .rect_filled(knob, knob.height().min(knob.width()) / 2.0, Color32::WHITE);
    response
}

/// The knob of a switch as a soft ball: it swells while held, stretches along the way when it
/// moves fast and squashes against the end it runs into, then rounds out again.
fn ball(track: Rect, radius: f32, at: f32, speed: f32, press: f32) -> Rect {
    let inset = track.height() / 2.0 - radius;
    let travel = (track.left() + inset + radius)..=(track.right() - inset - radius);
    let past = if at > 1.0 { at - 1.0 } else { (-at).max(0.0) };
    let stretch = (speed.abs() * 0.05).min(0.35);
    let squash = (past * 3.0).min(0.35);
    let width = 2.0 * radius * (1.0 + stretch - squash) + 6.0 * press;
    let height = 2.0 * radius * (1.0 - 0.25 * stretch + 0.4 * squash);
    let height = height.min(track.height() - 2.0);
    let centre = egui::lerp(travel, at.clamp(0.0, 1.0));
    let half = width / 2.0;
    let centre = centre.clamp(track.left() + inset + half, track.right() - inset - half);
    Rect::from_center_size(pos2(centre, track.center().y), vec2(width, height))
}

/// A row that leads somewhere or starts something.
pub fn action_row(ui: &mut Ui, title: &str, description: Option<&str>) -> Response {
    let (_, response, place) = caption_row(ui, title, description, 16.0, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(egui::Role::Button, enabled, title);
        info.current_text_value = description.map(str::to_string);
        info
    });
    chevron(ui, &response, place, 0.0);
    response
}

/// A row that opens and closes what is under it; its arrow turns down when open.
pub fn disclosure_row(ui: &mut Ui, title: &str, description: Option<&str>, open: bool) -> Response {
    let (_, response, place) = caption_row(ui, title, description, 16.0, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        let mut info = WidgetInfo::selected(egui::Role::Button, enabled, open, title);
        info.current_text_value = description.map(str::to_string);
        info
    });
    let turn = motion::spring(ui.ctx(), response.id.with("turn"), f32::from(open), SMOOTH);
    chevron(ui, &response, place, turn);
    response
}

/// An arrow pointing right, turned by `turn` quarters clockwise; it nudges right on hover.
fn chevron(ui: &Ui, response: &Response, place: Rect, turn: f32) {
    let p = palette(ui);
    let lit = response.hovered() && ui.is_enabled();
    let hover = motion::spring(ui.ctx(), response.id.with("arrow"), f32::from(lit), QUICK);
    let color = p.muted.lerp_to_gamma(p.accent, hover);
    let stroke = Stroke::new(1.6_f32, color);
    let centre = pos2(
        place.right() - 5.0 + 2.0 * hover * (1.0 - turn),
        place.center().y,
    );
    let angle = turn * std::f32::consts::FRAC_PI_2;
    let (sin, cos) = angle.sin_cos();
    let at = |x: f32, y: f32| centre + vec2(x * cos - y * sin, x * sin + y * cos);
    ui.painter()
        .line(vec![at(-2.5, -5.0), at(2.5, 0.0), at(-2.5, 5.0)], stroke);
}

/// A row that starts something, with a question mark that explains it on hover.
pub fn action_row_help(
    ui: &mut Ui,
    title: &str,
    description: Option<&str>,
    help: &str,
) -> Response {
    let response = action_row(ui, title, description);
    let p = palette(ui);
    let centre = pos2(response.rect.right() - 34.0, response.rect.center().y);
    let area = Rect::from_center_size(centre, Vec2::splat(24.0));
    let mark = ui.interact(area, response.id.with("help"), Sense::click());
    let enabled = ui.is_enabled();
    mark.widget_info(|| WidgetInfo::labeled(egui::Role::Label, enabled, help));
    let hover = motion::spring(
        ui.ctx(),
        mark.id,
        f32::from(u8::from(mark.hovered())),
        QUICK,
    );
    let color = p.muted.lerp_to_gamma(p.accent, hover);
    ui.painter()
        .circle_stroke(centre, 9.0, Stroke::new(1.4_f32, color));
    ui.painter().text(
        centre,
        egui::Align2::CENTER_CENTER,
        "?",
        egui::FontId::proportional(12.0),
        color,
    );
    explain(ui, &mark, help);
    response
}

#[derive(Clone, Copy, Default)]
struct Hint {
    /// When the pointer came onto the mark; it may move around inside.
    since: Option<f64>,
    /// When the pointer last was on the mark or on the hint.
    last: f64,
    open: bool,
}

/// A hint by a mark: it opens 0.45 s after the pointer comes onto the mark, however the pointer
/// moves there, stays while the pointer is on the mark or on the hint itself, so it can be read
/// and copied, and fades out shortly after the pointer leaves both.
fn explain(ui: &Ui, mark: &Response, text: &str) {
    const DELAY: f64 = 0.45;
    const GRACE: f64 = 0.3;
    let ctx = ui.ctx().clone();
    let id = mark.id.with("hint");
    let now = ctx.input(|i| i.time);
    let mut hint: Hint = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let pointer = ctx.pointer_hover_pos();
    let on_mark = pointer.is_some_and(|at| mark.rect.expand(2.0).contains(at));
    let shown_rect: Option<Rect> = ctx.data(|d| d.get_temp(id.with("rect")));
    let on_hint = hint.open
        && pointer.is_some_and(|at| shown_rect.is_some_and(|r| r.expand(6.0).contains(at)));
    if on_mark || mark.has_focus() {
        hint.since.get_or_insert(now);
    } else if !on_hint {
        hint.since = None;
    }
    if on_mark || on_hint || mark.has_focus() {
        hint.last = now;
    }
    if hint.since.is_some_and(|s| now - s >= DELAY) {
        hint.open = true;
    }
    if hint.open && now - hint.last > GRACE {
        hint.open = false;
    }
    if let Some(since) = hint.since
        && !hint.open
    {
        let wait = (DELAY - (now - since)).max(0.0);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
    }
    if hint.open {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let share = motion::spring(&ctx, id.with("fade"), f32::from(u8::from(hint.open)), QUICK);
    ctx.data_mut(|d| d.insert_temp(id, hint));
    if share <= 0.0 {
        return;
    }
    let p = palette(ui);
    let width = 300.0_f32.min(ctx.content_rect().width() - 24.0);
    // Below the mark, or above it when there is no room below.
    let height = shown_rect.map_or(60.0, |r| r.height());
    let screen = ctx.content_rect();
    let lift = 6.0 * (1.0 - share);
    let top = if mark.rect.bottom() + 6.0 + height > screen.bottom() - 8.0 {
        mark.rect.top() - 6.0 - height - lift
    } else {
        mark.rect.bottom() + 6.0 + lift
    };
    let below = pos2(
        (mark.rect.center().x - width / 2.0)
            .clamp(screen.left() + 12.0, screen.right() - width - 12.0),
        top,
    );
    let shown = egui::Area::new(id.with("area"))
        .order(egui::Order::Tooltip)
        .fixed_pos(below)
        .show(&ctx, |ui| {
            ui.multiply_opacity(share);
            Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(8)
                .inner_margin(10)
                .shadow(egui::epaint::Shadow {
                    offset: [0, 4],
                    blur: 14,
                    spread: 0,
                    color: Color32::from_black_alpha(50),
                })
                .show(ui, |ui| {
                    ui.set_max_width(width - 20.0);
                    ui.add(
                        egui::Label::new(RichText::new(text).small())
                            .selectable(true)
                            .wrap(),
                    );
                });
        });
    ctx.data_mut(|d| d.insert_temp(id.with("rect"), shown.response.rect));
}

/// A setting with its control on the right.
pub fn control_row<R>(
    ui: &mut Ui,
    title: &str,
    description: Option<&str>,
    width: f32,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let (_, _, place) = caption_row(ui, title, description, width, Sense::hover());
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(place)
            .layout(Layout::right_to_left(Align::Center)),
    );
    control(&mut child)
}

/// One choice out of a few, all of them in sight; the mark slides to the chosen one.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, String)]) -> bool {
    let p = palette(ui);
    let id = ui.make_persistent_id(options.iter().map(|(_, l)| l).collect::<Vec<_>>());
    let font = egui::TextStyle::Button.resolve(ui.style());
    let enabled = ui.is_enabled();
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let mut places = Vec::new();
        let mut chosen = 0;
        for (index, (option, label)) in options.iter().enumerate() {
            let galley = ui
                .painter()
                .layout_no_wrap(label.clone(), font.clone(), p.text);
            let size = galley.size() + vec2(20.0, 10.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let selected = value == option;
            response
                .widget_info(|| WidgetInfo::selected(egui::Role::Button, enabled, selected, label));
            if selected {
                chosen = index;
            }
            if response.clicked() && !selected {
                *value = *option;
                chosen = index;
                changed = true;
            }
            let lit = response.hovered() && enabled;
            let hover = motion::spring(ui.ctx(), response.id.with("hover"), f32::from(lit), QUICK);
            let fill = p.raised.lerp_to_gamma(p.border, 0.5 * hover);
            ui.painter().rect(
                rect,
                4,
                fill,
                Stroke::new(1.0_f32, p.border),
                StrokeKind::Inside,
            );
            places.push((rect, galley, response.has_focus()));
        }
        if places.is_empty() {
            return;
        }
        // The mark moves like the knob of a switch: it stretches on the way and squashes a
        // little at the end before it settles.
        let last = (places.len() - 1) as f32;
        let goal = chosen as f32;
        let (raw, speed) = motion::drive(ui.ctx(), id, goal, goal, SMOOTH, 0.7);
        let at = raw.clamp(0.0, last);
        let low = at.floor() as usize;
        let high = at.ceil() as usize;
        let mut rect = places[low].0.lerp_towards(&places[high].0, at - low as f32);
        let past = (raw - at).abs();
        let stretch = (speed.abs() * 0.03).min(0.2);
        let squash = (past * 1.5).min(0.15);
        rect = Rect::from_center_size(
            rect.center(),
            vec2(
                rect.width() * (1.0 + stretch - squash),
                rect.height() * (1.0 - 0.3 * stretch + 0.3 * squash),
            ),
        );
        // The mark goes over the buttons and under their texts.
        let mark = if enabled {
            p.accent_fill
        } else {
            p.accent_fill.gamma_multiply(0.5)
        };
        ui.painter().rect_filled(rect, 4, mark);
        for (index, (rect, galley, focus)) in places.into_iter().enumerate() {
            let near = (1.0 - (at - index as f32).abs()).clamp(0.0, 1.0);
            let color = p.text.lerp_to_gamma(Color32::WHITE, near);
            let place = rect.center() - galley.size() / 2.0;
            ui.painter().galley(place, galley, color);
            if focus {
                ui.painter().rect_stroke(
                    rect.expand(2.0),
                    5,
                    Stroke::new(2.0_f32, p.accent),
                    StrokeKind::Outside,
                );
            }
        }
    });
    changed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Plain,
    /// As small as a plain button, coloured as the main one.
    Accent,
}

/// A button that lights up under the pointer, sinks a little when pressed and blends into a
/// new label instead of switching.
pub fn button(ui: &mut Ui, label: &str, kind: Kind) -> Response {
    let p = palette(ui);
    let enabled = ui.is_enabled();
    let (font, height): (egui::FontId, f32) = match kind {
        Kind::Primary => (strong(ui.ctx(), 17.0), 48.0),
        Kind::Secondary => (strong(ui.ctx(), 16.0), 44.0),
        Kind::Plain | Kind::Accent => (egui::TextStyle::Button.resolve(ui.style()), 30.0),
    };
    let (fill, stroke, ink) = match kind {
        Kind::Primary | Kind::Accent => (p.accent_fill, Stroke::NONE, Color32::WHITE),
        Kind::Secondary | Kind::Plain => (p.raised, Stroke::new(1.0_f32, p.border), p.text),
    };
    let ink = if enabled {
        ink
    } else {
        ink.gamma_multiply(0.45)
    };
    let fonts = ui.painter().clone();
    let layout = |text: &str, color: Color32, width: f32| {
        fonts.layout(text.to_string(), font.clone(), color, width)
    };
    let width = match kind {
        Kind::Plain | Kind::Accent => layout(label, ink, f32::INFINITY).size().x + 24.0,
        _ => ui.available_width(),
    };
    let galley = layout(label, ink, width - 24.0);
    let size = vec2(width, height.max(galley.size().y + 16.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let ctx = ui.ctx().clone();
    let lit = response.hovered() && enabled;
    let held = response.is_pointer_button_down_on() && enabled;
    let hover = motion::spring(&ctx, response.id.with("hover"), f32::from(lit), QUICK);
    let press = motion::spring(&ctx, response.id.with("press"), f32::from(held), PRESS);
    let shown = Rect::from_center_size(rect.center(), rect.size() * (1.0 - 0.03 * press));
    let light = if p.dark {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    let mut fill = fill.lerp_to_gamma(light, 0.07 * hover + 0.05 * press);
    if !enabled {
        fill = fill.gamma_multiply(0.6);
    }
    ui.painter()
        .rect(shown, 6, fill, stroke, StrokeKind::Inside);
    if response.has_focus() {
        let ring = Stroke::new(2.0_f32, p.accent);
        ui.painter()
            .rect_stroke(shown.expand(2.0), 8, ring, StrokeKind::Outside);
    }
    let (before, t) = motion::swap(&ctx, response.id.with("label"), &label.to_string(), QUICK);
    let painter = ui.painter().with_clip_rect(shown);
    let centred = |g: &std::sync::Arc<egui::Galley>| shown.center() - g.size() / 2.0;
    if let Some(old) = before {
        let old = layout(&old, ink.gamma_multiply(1.0 - t), width - 24.0);
        painter.galley(centred(&old) - vec2(0.0, 8.0 * t), old, ink);
    }
    let fresh = layout(label, ink.gamma_multiply(t), width - 24.0);
    painter.galley(centred(&galley) + vec2(0.0, 8.0 * (1.0 - t)), fresh, ink);
    response
}

/// The one main action of a screen.
pub fn primary(ui: &mut Ui, label: &str) -> Response {
    button(ui, label, Kind::Primary)
}

pub fn secondary(ui: &mut Ui, label: &str) -> Response {
    button(ui, label, Kind::Secondary)
}

pub fn plain(ui: &mut Ui, label: &str) -> Response {
    button(ui, label, Kind::Plain)
}

pub fn primary_inline(ui: &mut Ui, label: &str) -> Response {
    button(ui, label, Kind::Accent)
}

/// A text link that opens and closes something, with a turning arrow.
pub fn disclosure(ui: &mut Ui, label: &str, open: bool) -> Response {
    let p = palette(ui);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, p.accent);
    let size = galley.size() + vec2(18.0, 6.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(egui::Role::Button, enabled, open, label));
    let lit = response.hovered() && enabled;
    let hover = motion::spring(ui.ctx(), response.id.with("hover"), f32::from(lit), QUICK);
    let color = p.accent.lerp_to_gamma(p.text, 0.35 * hover);
    let turn = motion::spring(ui.ctx(), response.id.with("turn"), f32::from(open), SMOOTH);
    let centre = pos2(rect.left() + 5.0, rect.center().y);
    let angle = turn * std::f32::consts::FRAC_PI_2;
    let (sin, cos) = angle.sin_cos();
    let at = |x: f32, y: f32| centre + vec2(x * cos - y * sin, x * sin + y * cos);
    ui.painter().line(
        vec![at(-2.0, -4.0), at(2.0, 0.0), at(-2.0, 4.0)],
        Stroke::new(1.5_f32, color),
    );
    let top = rect.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(pos2(rect.left() + 16.0, top), galley, color);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            4,
            Stroke::new(2.0_f32, p.accent),
            StrokeKind::Outside,
        );
    }
    response
}

/// Text that blends into its new wording, sliding up a little, instead of switching.
pub fn fading_text(ui: &mut Ui, salt: &str, text: &str, font: egui::FontId, color: Color32) {
    let width = ui.available_width();
    let id = ui.scope_id().with(salt);
    let (before, t) = motion::swap(ui.ctx(), id, &text.to_string(), SMOOTH);
    if text.is_empty() && before.as_deref().is_none_or(str::is_empty) {
        return;
    }
    // At rest it is an ordinary label, so the text can be selected and copied.
    if before.is_none() {
        let rich = RichText::new(text).font(font).color(color);
        ui.add(egui::Label::new(rich).selectable(true).wrap());
        return;
    }
    let fonts = ui.painter().clone();
    let layout = |text: &str, alpha: f32| {
        fonts.layout(
            text.to_string(),
            font.clone(),
            color.gamma_multiply(alpha),
            width,
        )
    };
    let fresh = layout(text, t);
    let old = before.as_deref().map(|b| layout(b, 1.0 - t));
    let height = match &old {
        Some(old) => egui::lerp(old.size().y..=fresh.size().y, t),
        None => fresh.size().y,
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, enabled, text));
    let painter = ui
        .painter()
        .with_clip_rect(rect.expand2(vec2(2.0, 8.0)).intersect(ui.clip_rect()));
    if let Some(old) = old {
        painter.galley(rect.min - vec2(0.0, 6.0 * t), old, color);
    }
    painter.galley(rect.min + vec2(0.0, 6.0 * (1.0 - t)), fresh, color);
}

/// A message that stays while its cause lasts, coloured by how serious it is. It slides open
/// when `text` shows up and closed when it goes; the text can be selected and copied. `key`
/// tells it apart from the other messages of the screen.
pub fn callout(ui: &mut Ui, key: &str, tone: Tone, text: Option<String>) {
    let id = ui.scope_id().with(("callout", key));
    motion::lingering(ui, id, text, |ui, text| {
        ui.add_space(2.0);
        tinted(ui, tone, |ui| {
            ui.add(egui::Label::new(text.as_str()).selectable(true).wrap());
        });
    });
}

/// A line under a field that says what is wrong with it.
pub fn problem(ui: &mut Ui, text: &str) {
    let color = palette(ui).bad;
    ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap());
}

/// A small round button with a cross, for closing or removing; big enough to hit.
pub fn close_mark(ui: &mut Ui) -> Response {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, "×"));
    let lit = response.hovered() && enabled;
    let hover = motion::spring(
        ui.ctx(),
        response.id.with("hover"),
        f32::from(u8::from(lit)),
        QUICK,
    );
    if hover > 0.0 {
        ui.painter().circle_filled(
            rect.center(),
            12.0,
            p.raised.lerp_to_gamma(p.border, 0.6).gamma_multiply(hover),
        );
    }
    let color = p.muted.lerp_to_gamma(p.text, hover);
    let stroke = Stroke::new(1.6_f32, color);
    let c = rect.center();
    ui.painter()
        .line_segment([c + vec2(-4.5, -4.5), c + vec2(4.5, 4.5)], stroke);
    ui.painter()
        .line_segment([c + vec2(-4.5, 4.5), c + vec2(4.5, -4.5)], stroke);
    if response.has_focus() {
        ui.painter()
            .circle_stroke(c, 13.0, Stroke::new(2.0_f32, p.accent));
    }
    response
}

fn tinted(ui: &mut Ui, tone: Tone, content: impl FnOnce(&mut Ui)) {
    let p = palette(ui);
    let color = tone.color(p);
    Frame::new()
        .fill(color.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.55)))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

pub fn dot(painter: &egui::Painter, centre: egui::Pos2, color: Color32) {
    painter.circle_filled(centre, 5.0, color);
}

/// The large sign of the state: its shape tells it apart even without colour. A new state
/// blends in: the old sign shrinks away, the new one grows in and a check mark draws itself.
pub fn status_sign(ui: &mut Ui, tone: Tone) {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
    let ctx = ui.ctx().clone();
    let (before, t) = motion::swap(&ctx, response.id, &tone, motion::GENTLE);
    let ground = motion::color(
        &ctx,
        response.id.with("ground"),
        tone.color(p),
        motion::GENTLE,
    );
    let centre = rect.center();
    let painter = ui.painter();
    painter.circle_filled(centre, 26.0, ground.gamma_multiply(0.18));
    if let Some(old) = before {
        glyph(
            &ctx,
            painter,
            centre,
            old,
            old.color(p).gamma_multiply(1.0 - t),
            1.0 - 0.25 * t,
            1.0,
        );
        glyph(
            &ctx,
            painter,
            centre,
            tone,
            tone.color(p).gamma_multiply(t),
            0.75 + 0.25 * t,
            t,
        );
    } else {
        glyph(&ctx, painter, centre, tone, tone.color(p), 1.0, 1.0);
    }
}

fn glyph(
    ctx: &egui::Context,
    painter: &egui::Painter,
    centre: egui::Pos2,
    tone: Tone,
    color: Color32,
    scale: f32,
    drawn: f32,
) {
    let line = Stroke::new(3.2_f32 * scale, color);
    let at = |x: f32, y: f32| centre + scale * vec2(x, y);
    match tone {
        Tone::Ok => {
            let path = [at(-10.0, 0.0), at(-3.0, 8.0), at(11.0, -8.0)];
            painter.line(partial(&path, drawn), line);
        }
        Tone::Warn | Tone::Bad => {
            painter.line_segment([at(0.0, -11.0), at(0.0, 3.0)], line);
            painter.circle_filled(at(0.0, 10.0), 2.4 * scale, color);
        }
        Tone::Off => {
            crescent(painter, centre, 10.0 * scale, -1.05, 4.2, line);
            painter.line_segment([at(0.0, -13.0), at(0.0, -2.0)], line);
        }
        Tone::Busy => {
            // The arc runs round and breathes, longer and shorter.
            let time = ctx.input(|i| i.time) as f32;
            let length = 2.6 + 1.4 * (time * 2.4).sin();
            let from = time * 5.0 + 0.7 * (time * 2.4).cos();
            crescent(painter, centre, 12.0 * scale, from, length, line);
            ctx.request_repaint();
        }
    }
}

/// The first `share` of a polyline, so a stroke can be drawn as if by hand.
fn partial(points: &[egui::Pos2], share: f32) -> Vec<egui::Pos2> {
    let lengths: Vec<f32> = points.windows(2).map(|w| w[0].distance(w[1])).collect();
    let mut left = lengths.iter().sum::<f32>() * share.clamp(0.0, 1.0);
    let mut out = vec![points[0]];
    for (pair, length) in points.windows(2).zip(lengths) {
        if left >= length {
            out.push(pair[1]);
            left -= length;
        } else {
            out.push(pair[0] + (pair[1] - pair[0]) * (left / length.max(1e-3)));
            break;
        }
    }
    out
}

fn crescent(
    painter: &egui::Painter,
    centre: egui::Pos2,
    radius: f32,
    from: f32,
    length: f32,
    stroke: Stroke,
) {
    let points = (0..=32)
        .map(|i| {
            let angle = from + length * i as f32 / 32.0;
            centre + radius * vec2(angle.cos(), angle.sin())
        })
        .collect();
    painter.add(Shape::line(points, stroke));
}

/// A bar that glides to its new length; a `live` one has a light running along it.
pub fn progress_bar(ui: &mut Ui, salt: &str, fraction: f32, live: bool) {
    let p = palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    // Not tied to the screen, so the guide's bar moves on from the previous page.
    let id = egui::Id::unique(("progress", salt));
    let shown = motion::animate(ui.ctx(), id, 0.0, fraction.clamp(0.0, 1.0), motion::GENTLE);
    ui.painter().rect_filled(rect, 4, p.raised);
    let mut done = rect;
    done.set_width(rect.width() * shown.clamp(0.0, 1.0));
    ui.painter().rect_filled(done, 4, p.accent_fill);
    if live && motion::enabled(ui.ctx()) && done.width() > 8.0 {
        // Soft layers of light, each rounded like the bar, so no hard edge shows and nothing
        // leaves the bar at its rounded ends.
        let time = ui.input(|i| i.time) as f32;
        let x = done.left() + ((time * 0.7) % 1.4 - 0.2) * done.width();
        let edge = (x - done.left()).min(done.right() - x).max(0.0);
        let fade = (edge / 24.0).clamp(0.0, 1.0);
        for half in [36.0, 28.0, 21.0, 15.0, 10.0, 6.0] {
            let left = (x - half).max(done.left());
            let right = (x + half).min(done.right());
            if right - left < 1.0 {
                continue;
            }
            let layer = Rect::from_x_y_ranges(left..=right, done.y_range());
            let light = Color32::from_white_alpha((13.0 * fade) as u8);
            ui.painter().rect_filled(layer, 4, light);
        }
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_are_shaded_only_where_something_is_hidden() {
        assert_eq!(hidden_edges(0.0, 500.0, 400.0), (false, false));
        assert_eq!(hidden_edges(0.0, 500.0, 900.0), (false, true));
        assert_eq!(hidden_edges(200.0, 500.0, 900.0), (true, true));
        assert_eq!(hidden_edges(400.0, 500.0, 900.0), (true, false));
    }
}
