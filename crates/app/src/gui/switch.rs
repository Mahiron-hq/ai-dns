//! A large on/off switch with its text; the whole row can be clicked.

use eframe::egui::{self, Color32, Response, Sense, Stroke, Ui, WidgetInfo, WidgetType};

use super::{ACCENT, GREY};

const TRACK: egui::Vec2 = egui::vec2(44.0, 24.0);
const GAP: f32 = 12.0;

pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let width = (ui.available_width() - TRACK.x - GAP).max(80.0);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui
        .painter()
        .layout(label.to_string(), font, ui.visuals().text_color(), width);
    let size = egui::vec2(
        TRACK.x + GAP + galley.size().x,
        TRACK.y.max(galley.size().y) + 4.0,
    );
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, *on, label));
    if ui.is_rect_visible(rect) {
        let track = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.center().y - TRACK.y / 2.0),
            TRACK,
        );
        let how_on = ui.ctx().animate_bool(response.id, *on);
        let fill = if *on { ACCENT } else { GREY };
        let outline = if response.has_focus() {
            Stroke::new(2.0_f32, ui.visuals().text_color())
        } else {
            Stroke::NONE
        };
        let radius = TRACK.y / 2.0;
        ui.painter()
            .rect(track, radius, fill, outline, egui::StrokeKind::Outside);
        let knob = egui::pos2(
            egui::lerp((track.left() + radius)..=(track.right() - radius), how_on),
            track.center().y,
        );
        ui.painter()
            .circle_filled(knob, radius - 3.0, Color32::WHITE);
        let text = egui::pos2(track.right() + GAP, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(text, galley, ui.visuals().text_color());
    }
    response
}
