//! Motion: every change of state moves on a critically damped spring instead of jumping.
//!
//! A spring can be retargeted at any moment and keeps its speed, so a move that is cut short
//! turns smoothly. The window repaints only while something is still moving. When Windows has
//! animations turned off, everything snaps to its place at once.

use eframe::egui::{self, Color32, Context, Id, LayerId, Pos2, Rect, Ui, UiBuilder};

/// How long a spring takes to swing once, in seconds; it looks settled after about 1.5 of that.
pub const PRESS: f32 = 0.14;
pub const QUICK: f32 = 0.22;
pub const SMOOTH: f32 = 0.38;
pub const GENTLE: f32 = 0.5;

const OFF: &str = "motion-off";
const HOLD: &str = "motion-hold";

#[derive(Debug, Clone, Copy)]
struct Spring {
    value: f32,
    velocity: f32,
    time: f64,
    pass: u64,
}

/// The closed form of a critically damped spring, so a long frame cannot make it overshoot.
fn settle(value: f32, velocity: f32, target: f32, dt: f32, response: f32) -> (f32, f32) {
    let omega = std::f32::consts::TAU / response.max(0.01);
    let away = value - target;
    let push = velocity + omega * away;
    let decay = (-omega * dt).exp();
    let away = (away + push * dt) * decay;
    let velocity = (velocity - omega * dt * push) * decay;
    (target + away, velocity)
}

pub fn enabled(ctx: &Context) -> bool {
    !ctx.data(|d| d.get_temp::<bool>(Id::unique(OFF)).unwrap_or(false))
}

/// Follows the system setting for animations.
pub fn watch_system(ctx: &Context) {
    let off = !system_allows_motion();
    if off != !enabled(ctx) {
        ctx.data_mut(|d| d.insert_temp(Id::unique(OFF), off));
        ctx.all_styles_mut(|s| s.animation_time = if off { 0.0 } else { 0.2 });
    }
}

#[cfg(windows)]
fn system_allows_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut on: i32 = 1;
    // SAFETY: the call writes one BOOL into `on`.
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    ok == 0 || on != 0
}

#[cfg(not(windows))]
fn system_allows_motion() -> bool {
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .output()
        .map_or(true, |o| {
            !String::from_utf8_lossy(&o.stdout).contains("false")
        })
}

/// Moves towards `target`. Something not drawn in the previous frame starts again at `start`.
pub fn animate(ctx: &Context, id: Id, start: f32, target: f32, response: f32) -> f32 {
    let (now, pass) = (ctx.input(|i| i.time), ctx.cumulative_pass_nr());
    let fresh = Spring {
        value: start,
        velocity: 0.0,
        time: now,
        pass,
    };
    let mut spring = ctx
        .data(|d| d.get_temp::<Spring>(id))
        .filter(|s| s.pass + 1 >= pass)
        .unwrap_or(fresh);
    if !enabled(ctx) {
        spring.value = target;
        spring.velocity = 0.0;
    } else {
        // A spring at rest starts moving now, not when the previous frame was drawn: the window
        // may have been idle for a while, and that pause must not count as motion.
        let mut dt = (now - spring.time).max(0.0) as f32;
        if spring.velocity == 0.0 {
            dt = dt.min(1.0 / 60.0);
        }
        (spring.value, spring.velocity) =
            settle(spring.value, spring.velocity, target, dt, response);
        if (spring.value - target).abs() < 1e-3 && spring.velocity.abs() < 1e-2 {
            spring.value = target;
            spring.velocity = 0.0;
        } else {
            ctx.request_repaint();
        }
    }
    spring.time = now;
    spring.pass = pass;
    ctx.data_mut(|d| d.insert_temp(id, spring));
    spring.value
}

/// Moves towards `target`, starting where it already is.
pub fn spring(ctx: &Context, id: Id, target: f32, response: f32) -> f32 {
    animate(ctx, id, target, target, response)
}

/// Goes from 0 to 1 when something shows up, unless the whole screen is just being entered.
pub fn appear(ctx: &Context, id: Id) -> f32 {
    let held = ctx.data(|d| d.get_temp::<u64>(Id::unique(HOLD))) == Some(ctx.cumulative_pass_nr());
    animate(ctx, id, if held { 1.0 } else { 0.0 }, 1.0, SMOOTH)
}

/// A screen that slides in as a whole shows its parts at once instead of growing each of them.
pub fn hold_entrances(ctx: &Context) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(Id::unique(HOLD), pass));
}

#[derive(Clone)]
struct Swap<T> {
    now: T,
    before: Option<T>,
    turn: u64,
    pass: u64,
}

/// The value shown before the latest change and how far the change has gone, 0 to 1.
pub fn swap<T>(ctx: &Context, id: Id, value: &T, response: f32) -> (Option<T>, f32)
where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    let pass = ctx.cumulative_pass_nr();
    let mut state = ctx
        .data(|d| d.get_temp::<Swap<T>>(id))
        .filter(|s| s.pass + 1 >= pass)
        .unwrap_or(Swap {
            now: value.clone(),
            before: None,
            turn: 0,
            pass,
        });
    if state.now != *value {
        state.before = Some(std::mem::replace(&mut state.now, value.clone()));
        state.turn += 1;
    }
    let t = if state.before.is_some() {
        animate(ctx, id.with(state.turn), 0.0, 1.0, response)
    } else {
        1.0
    };
    if t >= 1.0 {
        state.before = None;
    }
    state.pass = pass;
    let before = state.before.clone();
    ctx.data_mut(|d| d.insert_temp(id, state));
    (before, t)
}

#[derive(Clone, Copy)]
struct Tint {
    from: Color32,
    to: Color32,
    turn: u64,
}

/// A colour that blends into the new one instead of switching, even when changed halfway.
pub fn color(ctx: &Context, id: Id, target: Color32, response: f32) -> Color32 {
    let mut tint = ctx.data(|d| d.get_temp::<Tint>(id)).unwrap_or(Tint {
        from: target,
        to: target,
        turn: 0,
    });
    let key = |turn: u64| id.with(("tint", turn));
    if tint.to != target {
        let t = ctx
            .data(|d| d.get_temp::<Spring>(key(tint.turn)))
            .map_or(1.0, |s| s.value);
        tint.from = tint.from.lerp_to_gamma(tint.to, t.clamp(0.0, 1.0));
        tint.to = target;
        tint.turn += 1;
    }
    let t = animate(ctx, key(tint.turn), 0.0, 1.0, response);
    ctx.data_mut(|d| d.insert_temp(id, tint));
    tint.from.lerp_to_gamma(tint.to, t)
}

/// Shows `content` at `share` of its height, clipped and faded, as if it slides open.
pub fn reveal<R>(ui: &mut Ui, id: Id, share: f32, content: impl FnOnce(&mut Ui) -> R) -> R {
    let full = ui.data(|d| d.get_temp::<f32>(id.with("height")));
    let rect = ui.available_rect_before_wrap();
    let shown = full.map_or(if share >= 1.0 { f32::INFINITY } else { 0.0 }, |h| {
        h * share
    });
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(*ui.layout()),
    );
    let mut clip = child.clip_rect();
    clip.max.y = clip.max.y.min(rect.top() + shown);
    child.set_clip_rect(clip);
    child.multiply_opacity(share.clamp(0.0, 1.0));
    let result = content(&mut child);
    let used = child.min_rect();
    ui.data_mut(|d| d.insert_temp(id.with("height"), used.height()));
    let mut taken = used;
    taken.max.y = used.top() + used.height().min(shown);
    ui.advance_cursor_after_rect(taken);
    result
}

/// Content that slides open when it first shows up.
pub fn appearing<R>(ui: &mut Ui, id: Id, content: impl FnOnce(&mut Ui) -> R) -> R {
    let share = appear(ui.ctx(), id);
    reveal(ui, id, share, content)
}

/// Content that slides open and closed; nothing is drawn once it is closed.
pub fn collapsible<R>(
    ui: &mut Ui,
    id: Id,
    open: bool,
    content: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let share = spring(ui.ctx(), id, if open { 1.0 } else { 0.0 }, SMOOTH);
    let top = ui.available_rect_before_wrap().left_top();
    let result = (share > 0.0).then(|| reveal(ui, id, share, content));
    // While opening, the view follows so the start of what opened is in sight.
    if open && share < 1.0 {
        let full = ui.data(|d| d.get_temp::<f32>(id.with("height")));
        let height = full.unwrap_or(0.0).min(260.0);
        let wanted = Rect::from_min_size(top, egui::vec2(1.0, height));
        ui.scroll_to_rect(wanted, None);
    }
    result
}

/// Grows a window or modal from slightly smaller around its centre while it fades in.
pub fn grow_layer(ctx: &Context, layer: LayerId, centre: Pos2, share: f32) {
    use egui::emath::TSTransform;
    let scale = 0.96 + 0.04 * share;
    let to = TSTransform::from_translation(centre.to_vec2());
    let back = TSTransform::from_translation(-centre.to_vec2());
    ctx.set_transform_layer(layer, to * TSTransform::from_scaling(scale) * back);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_arrives_without_overshooting() {
        let (mut value, mut velocity) = (0.0, 0.0);
        let mut highest: f32 = 0.0;
        for _ in 0..120 {
            (value, velocity) = settle(value, velocity, 1.0, 1.0 / 60.0, SMOOTH);
            highest = highest.max(value);
        }
        assert!((value - 1.0).abs() < 1e-3);
        assert!(highest <= 1.0 + 1e-4);
    }

    #[test]
    fn one_long_frame_lands_like_many_short_ones() {
        let (long, _) = settle(0.0, 0.0, 1.0, 0.25, SMOOTH);
        let (mut short, mut velocity) = (0.0, 0.0);
        for _ in 0..25 {
            (short, velocity) = settle(short, velocity, 1.0, 0.01, SMOOTH);
        }
        assert!((long - short).abs() < 1e-3);
    }

    #[test]
    fn a_retargeted_spring_keeps_its_speed() {
        let (value, velocity) = settle(0.0, 0.0, 1.0, 0.05, SMOOTH);
        assert!(velocity > 0.0);
        let (next, _) = settle(value, velocity, 0.0, 0.01, SMOOTH);
        assert!(next > value, "it turns smoothly instead of jumping back");
    }

    #[test]
    fn everything_snaps_when_animations_are_off() {
        let ctx = Context::default();
        ctx.data_mut(|d| d.insert_temp(Id::unique(OFF), true));
        assert_eq!(appear(&ctx, Id::unique("x")), 1.0);
        assert_eq!(spring(&ctx, Id::unique("y"), 0.5, SMOOTH), 0.5);
    }

    #[test]
    fn the_system_setting_is_read() {
        let ctx = Context::default();
        watch_system(&ctx);
        assert_eq!(enabled(&ctx), system_allows_motion());
    }

    #[test]
    fn a_swap_remembers_what_was_shown_before() {
        let ctx = Context::default();
        let id = Id::unique("text");
        assert_eq!(swap(&ctx, id, &"a", SMOOTH), (None, 1.0));
        let (before, t) = swap(&ctx, id, &"b", SMOOTH);
        assert_eq!(before, Some("a"));
        assert!(t < 1.0);
    }
}
