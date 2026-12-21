//! Colours, type and spacing of the window, for the light and the dark theme of the system.

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Theme, Visuals,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    pub background: Color32,
    pub surface: Color32,
    /// Controls on a surface.
    pub raised: Color32,
    pub hover: Color32,
    pub border: Color32,
    /// The outline of controls: 3:1 against the surface and the background (WCAG 1.4.11).
    pub control: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    /// Behind white text.
    pub accent_fill: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub off: Color32,
}

const fn rgb(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

pub const DARK: Palette = Palette {
    dark: true,
    background: rgb(0x13161B),
    surface: rgb(0x1C2027),
    raised: rgb(0x272C35),
    hover: rgb(0x303641),
    border: rgb(0x303641),
    control: rgb(0x6B7385),
    text: rgb(0xECEEF3),
    muted: rgb(0xA3ABBA),
    accent: rgb(0x6AA4FF),
    accent_fill: rgb(0x2D6BE4),
    ok: rgb(0x46C06F),
    warn: rgb(0xE8A92A),
    bad: rgb(0xF2665C),
    off: rgb(0x8F97A6),
};

pub const LIGHT: Palette = Palette {
    dark: false,
    background: rgb(0xF2F4F8),
    surface: rgb(0xFFFFFF),
    raised: rgb(0xEBEEF4),
    hover: rgb(0xE0E5EE),
    border: rgb(0xDADFE8),
    control: rgb(0x80879A),
    text: rgb(0x171B23),
    muted: rgb(0x565E6D),
    accent: rgb(0x1D5BD6),
    accent_fill: rgb(0x2563D9),
    ok: rgb(0x1B7F40),
    warn: rgb(0x9A6200),
    bad: rgb(0xC02E27),
    off: rgb(0x5F6776),
};

const BLEND: &str = "theme-blend";

pub fn palette(ui: &egui::Ui) -> Palette {
    palette_of(ui.ctx())
}

/// The colours in use, halfway between the two themes while the system switches them.
pub fn palette_of(ctx: &egui::Context) -> Palette {
    if let Some(p) = ctx.data(|d| d.get_temp::<Palette>(egui::Id::unique(BLEND))) {
        return p;
    }
    if ctx.global_style().visuals.dark_mode {
        DARK
    } else {
        LIGHT
    }
}

fn mix(a: Palette, b: Palette, t: f32) -> Palette {
    let m = |x: Color32, y: Color32| x.lerp_to_gamma(y, t);
    Palette {
        dark: b.dark,
        background: m(a.background, b.background),
        surface: m(a.surface, b.surface),
        raised: m(a.raised, b.raised),
        hover: m(a.hover, b.hover),
        border: m(a.border, b.border),
        control: m(a.control, b.control),
        text: m(a.text, b.text),
        muted: m(a.muted, b.muted),
        accent: m(a.accent, b.accent),
        accent_fill: m(a.accent_fill, b.accent_fill),
        ok: m(a.ok, b.ok),
        warn: m(a.warn, b.warn),
        bad: m(a.bad, b.bad),
        off: m(a.off, b.off),
    }
}

/// Blends the colours over when the system turns from light to dark or back.
pub fn follow(ctx: &egui::Context) {
    let theme = ctx.theme();
    let target = f32::from(u8::from(theme == Theme::Dark));
    let id = egui::Id::unique(BLEND);
    let t = super::motion::spring(ctx, id.with("share"), target, super::motion::SMOOTH);
    let blending = ctx.data(|d| d.get_temp::<Palette>(id)).is_some();
    if t == target {
        if blending {
            ctx.data_mut(|d| d.remove::<Palette>(id));
            ctx.set_visuals_of(Theme::Dark, visuals(DARK));
            ctx.set_visuals_of(Theme::Light, visuals(LIGHT));
        }
        return;
    }
    let p = if theme == Theme::Dark {
        mix(LIGHT, DARK, t)
    } else {
        mix(DARK, LIGHT, 1.0 - t)
    };
    ctx.data_mut(|d| d.insert_temp(id, p));
    ctx.set_visuals_of(theme, visuals(p));
}

const SEMIBOLD: &str = "semibold";

/// The semibold face for titles, once `apply_style` has registered it.
pub fn strong(ctx: &egui::Context, size: f32) -> FontId {
    let registered = ctx.data(|d| d.get_temp::<bool>(egui::Id::unique(SEMIBOLD))) == Some(true);
    if registered {
        FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
    } else {
        FontId::proportional(size)
    }
}

/// The system's own interface font where there is one: it reads far better than the built-in.
fn typefaces(folder: Option<std::path::PathBuf>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let load = |file: &str| std::fs::read(folder.as_ref()?.join(file)).ok();
    if let Some(regular) = load("segoeui.ttf") {
        fonts
            .font_data
            .insert("system".into(), FontData::from_owned(regular).into());
        if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
            list.insert(0, "system".into());
        }
    }
    let mut semibold = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some(face) = load("seguisb.ttf") {
        fonts
            .font_data
            .insert("system-semibold".into(), FontData::from_owned(face).into());
        semibold.insert(0, "system-semibold".into());
    }
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), semibold);
    fonts
}

fn visuals(p: Palette) -> Visuals {
    let mut v = if p.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.override_text_color = Some(p.text);
    v.panel_fill = p.background;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.window_corner_radius = 8.into();
    v.menu_corner_radius = 8.into();
    v.extreme_bg_color = p.background;
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.accent_fill;
    v.selection.stroke = Stroke::new(2.0_f32, p.accent);
    let widgets = &mut v.widgets;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    for (state, fill) in [
        (&mut widgets.inactive, p.raised),
        (&mut widgets.hovered, p.hover),
        (&mut widgets.active, p.hover),
        (&mut widgets.open, p.hover),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0_f32, p.control);
        state.corner_radius = 4.into();
    }
    widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent);
    v
}

pub fn apply_style(ctx: &egui::Context) {
    #[cfg(windows)]
    let folder = Some(aidns_system::windows::paths::windows_dir().join("Fonts"));
    #[cfg(not(windows))]
    let folder = None;
    ctx.set_fonts(typefaces(folder));
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(SEMIBOLD), true));
    ctx.set_visuals_of(Theme::Dark, visuals(DARK));
    ctx.set_visuals_of(Theme::Light, visuals(LIGHT));
    ctx.all_styles_mut(|style| {
        for (name, size) in [
            (TextStyle::Body, 15.0),
            (TextStyle::Button, 15.0),
            (TextStyle::Small, 13.0),
            (TextStyle::Heading, 20.0),
        ] {
            style.text_styles.insert(name, FontId::proportional(size));
        }
        style.spacing.button_padding = egui::vec2(14.0, 7.0);
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.interact_size.y = 32.0;
        style.interaction.selectable_labels = false;
        style.animation_time = 0.2;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let part = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
        };
        let (x, y) = (light(a), light(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// WCAG AA: 4.5 to 1 for text.
    #[test]
    fn text_is_readable_in_both_themes() {
        for p in [DARK, LIGHT] {
            for (name, colour) in [
                ("text", p.text),
                ("muted", p.muted),
                ("accent", p.accent),
                ("ok", p.ok),
                ("warn", p.warn),
                ("bad", p.bad),
            ] {
                for (base_name, base) in [("surface", p.surface), ("background", p.background)] {
                    let ratio = contrast(colour, base);
                    assert!(
                        ratio >= 4.5,
                        "dark {}: {name} on {base_name} {ratio:.2}",
                        p.dark
                    );
                }
            }
            for (name, colour) in [("text", p.text), ("muted", p.muted), ("off", p.off)] {
                let ratio = contrast(colour, p.raised);
                assert!(ratio >= 4.5, "dark {}: {name} on raised {ratio:.2}", p.dark);
            }
            for base in [p.surface, p.background] {
                let ratio = contrast(p.off, base);
                assert!(ratio >= 4.5, "dark {}: off {ratio:.2}", p.dark);
                let ratio = contrast(p.control, base);
                assert!(ratio >= 3.0, "dark {}: control outline {ratio:.2}", p.dark);
            }
            for (name, tone) in [
                ("ok", p.ok),
                ("warn", p.warn),
                ("bad", p.bad),
                ("off", p.off),
            ] {
                let tinted = p.surface.lerp_to_gamma(tone, 0.12);
                let ratio = contrast(p.text, tinted);
                assert!(
                    ratio >= 4.5,
                    "dark {}: text on {name} tint {ratio:.2}",
                    p.dark
                );
            }
            assert!(contrast(Color32::WHITE, p.accent_fill) >= 4.5);
        }
    }

    #[test]
    fn a_missing_system_font_leaves_the_built_in_one() {
        let without = typefaces(None);
        let family = FontFamily::Name(SEMIBOLD.into());
        assert_eq!(
            without.families[&family],
            without.families[&FontFamily::Proportional]
        );
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("segoeui.ttf"), b"x").unwrap();
        std::fs::write(folder.path().join("seguisb.ttf"), b"x").unwrap();
        let with = typefaces(Some(folder.path().into()));
        assert_eq!(with.families[&family][0], "system-semibold");
        assert_eq!(with.families[&FontFamily::Proportional][0], "system");
    }
}
