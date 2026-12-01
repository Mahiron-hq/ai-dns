//! The few building blocks every screen is made of, so that equal things look equal.

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Mesh, Rect, Response, RichText, Sense,
    Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType, pos2, vec2,
};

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

/// A scrolling screen that darkens the edge where there is more to see.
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
    let (above, below) = hidden_edges(output.state.offset.y, view.height(), output.content_size.y);
    let p = palette(ui);
    let shade = Color32::from_black_alpha(if p.dark { 150 } else { 45 });
    let height = 28.0;
    if above {
        let area = Rect::from_min_size(view.min, vec2(view.width(), height));
        gradient(ui, area, shade, Color32::TRANSPARENT);
    }
    if below {
        let area = Rect::from_min_max(pos2(view.left(), view.bottom() - height), view.max);
        gradient(ui, area, Color32::TRANSPARENT, shade);
    }
}

fn gradient(ui: &Ui, area: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    for (corner, colour) in [
        (area.left_top(), top),
        (area.right_top(), top),
        (area.right_bottom(), bottom),
        (area.left_bottom(), bottom),
    ] {
        mesh.colored_vertex(corner, colour);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(Shape::mesh(mesh));
}

pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui);
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(12)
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
fn text_row(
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
        let mut info = WidgetInfo::labeled(WidgetType::Label, enabled, &said.0);
        info.current_text_value.clone_from(&said.1);
        info
    });
    // The hover background goes under the text.
    let background = ui.painter().add(Shape::Noop);
    if response.hovered() && sense.senses_click() && ui.is_enabled() {
        let shape = Shape::rect_filled(rect.expand2(vec2(8.0, 2.0)), 8, p.raised);
        ui.painter().set(background, shape);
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
    let (_, mut response, place) = text_row(ui, title, description, SWITCH.x, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        let mut info = WidgetInfo::selected(WidgetType::Checkbox, enabled, *on, title);
        info.current_text_value = description.map(str::to_string);
        info
    });
    let p = palette(ui);
    let track = Rect::from_center_size(place.center(), SWITCH);
    let how_on = ui.ctx().animate_bool(response.id, *on);
    let radius = SWITCH.y / 2.0;
    let fill = if *on { p.accent_fill } else { p.off };
    let outline = if response.has_focus() {
        Stroke::new(2.0_f32, p.text)
    } else {
        Stroke::NONE
    };
    ui.painter()
        .rect(track, radius, fill, outline, StrokeKind::Outside);
    let knob = pos2(
        egui::lerp((track.left() + radius)..=(track.right() - radius), how_on),
        track.center().y,
    );
    ui.painter()
        .circle_filled(knob, radius - 3.0, Color32::WHITE);
    response
}

/// A row that leads somewhere or starts something.
pub fn action_row(ui: &mut Ui, title: &str, description: Option<&str>) -> Response {
    let (_, response, place) = text_row(ui, title, description, 16.0, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(WidgetType::Button, enabled, title);
        info.current_text_value = description.map(str::to_string);
        info
    });
    let p = palette(ui);
    let stroke = Stroke::new(
        1.6_f32,
        if response.hovered() {
            p.accent
        } else {
            p.muted
        },
    );
    let tip = pos2(place.right() - 3.0, place.center().y);
    ui.painter()
        .line_segment([tip + vec2(-5.0, -5.0), tip], stroke);
    ui.painter()
        .line_segment([tip + vec2(-5.0, 5.0), tip], stroke);
    response
}

/// A setting with its control on the right.
pub fn control_row<R>(
    ui: &mut Ui,
    title: &str,
    description: Option<&str>,
    width: f32,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let (_, _, place) = text_row(ui, title, description, width, Sense::hover());
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(place)
            .layout(Layout::right_to_left(Align::Center)),
    );
    control(&mut child)
}

/// One choice out of a few, all of them in sight.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, String)]) -> bool {
    let p = palette(ui);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (option, label) in options {
            let selected = value == option;
            let text = RichText::new(label).color(if selected { Color32::WHITE } else { p.text });
            let mut button = egui::Button::new(text).selected(selected);
            if selected {
                button = button.fill(p.accent_fill);
            }
            if ui.add(button).clicked() && !selected {
                *value = *option;
                changed = true;
            }
        }
    });
    changed
}

fn wide(ui: &mut Ui, label: RichText, fill: Color32, stroke: Stroke, height: f32) -> Response {
    let button = egui::Button::new(label)
        .fill(fill)
        .stroke(stroke)
        .corner_radius(10);
    // A sized widget centres its text.
    ui.add_sized(vec2(ui.available_width(), height), button)
}

/// The one main action of a screen.
pub fn primary(ui: &mut Ui, label: &str) -> Response {
    let font = strong(ui.ctx(), 17.0);
    let fill = palette(ui).accent_fill;
    let text = RichText::new(label).font(font).color(Color32::WHITE);
    wide(ui, text, fill, Stroke::NONE, 48.0)
}

pub fn secondary(ui: &mut Ui, label: &str) -> Response {
    let p = palette(ui);
    let font = strong(ui.ctx(), 16.0);
    let text = RichText::new(label).font(font);
    wide(ui, text, p.raised, Stroke::new(1.0_f32, p.border), 44.0)
}

/// A message that needs to be seen, coloured by how serious it is.
pub fn callout(ui: &mut Ui, tone: Tone, content: impl FnOnce(&mut Ui)) {
    let p = palette(ui);
    let color = tone.color(p);
    Frame::new()
        .fill(color.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.55)))
        .corner_radius(10)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

pub fn dot(painter: &egui::Painter, centre: egui::Pos2, color: Color32) {
    painter.circle_filled(centre, 5.0, color);
}

/// The large sign of the state: its shape tells it apart even without colour.
pub fn status_sign(ui: &mut Ui, tone: Tone) {
    let p = palette(ui);
    let color = tone.color(p);
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
    let centre = rect.center();
    let painter = ui.painter();
    painter.circle_filled(centre, 26.0, color.gamma_multiply(0.18));
    let line = Stroke::new(3.2_f32, color);
    let at = |x: f32, y: f32| centre + vec2(x, y);
    match tone {
        Tone::Ok => {
            painter.line_segment([at(-10.0, 0.0), at(-3.0, 8.0)], line);
            painter.line_segment([at(-3.0, 8.0), at(11.0, -8.0)], line);
        }
        Tone::Warn | Tone::Bad => {
            painter.line_segment([at(0.0, -11.0), at(0.0, 3.0)], line);
            painter.circle_filled(at(0.0, 10.0), 2.4, color);
        }
        Tone::Off => {
            arc(painter, centre, 10.0, -1.05, 4.2, line);
            painter.line_segment([at(0.0, -13.0), at(0.0, -2.0)], line);
        }
        Tone::Busy => {
            let turn = (ui.input(|i| i.time) * 5.0) as f32;
            arc(painter, centre, 12.0, turn, 4.2, line);
            ui.ctx().request_repaint();
        }
    }
}

fn arc(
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

pub fn progress_bar(ui: &mut Ui, fraction: f32) {
    let p = palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    ui.painter().rect_filled(rect, 4, p.raised);
    let mut done = rect;
    done.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    ui.painter().rect_filled(done, 4, p.accent_fill);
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
