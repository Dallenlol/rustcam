//! [INPUT]: depends on egui Style and Visuals; depends on Mapped from mapped.rs for Segoe UI in the Windows fonts folder
//! [OUTPUT]: provides Palette (DARK, LIGHT), now, follow, the fixed colours, semibold, body, small and install
//! [POS]: the only place with colours, type sizes and spacing; app.rs, picture.rs and widgets.rs draw with it
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::mapped::Mapped;
use eframe::egui::style::WidgetVisuals;
use eframe::egui::{
    vec2, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke, Style, TextStyle, Theme,
    ThemePreference, Visuals,
};
use rustcam_proto::Appearance;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

// ------------------------------------------------------------------ colours
/// Depth comes from steps of grey, not from lines: window, card, control, hovered control.
pub struct Palette {
    pub window: Color32,
    pub card: Color32,
    pub control: Color32,
    pub hover: Color32,
    /// The moving part of a segmented choice.
    pub thumb: Color32,
    pub line: Color32,
    pub rail: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub green: Color32,
    pub orange: Color32,
    pub red: Color32,
}

/// Also used on the picture in both appearances, because words there sit on DIM.
pub const DARK: Palette = Palette {
    window: Color32::from_rgb(28, 28, 30),
    card: Color32::from_rgb(44, 44, 46),
    control: Color32::from_rgb(58, 58, 60),
    hover: Color32::from_rgb(72, 72, 74),
    thumb: Color32::from_rgb(99, 99, 102),
    line: Color32::from_rgb(56, 56, 58),
    rail: Color32::from_rgb(84, 84, 88),
    text: Color32::from_rgb(242, 242, 247),
    weak: Color32::from_rgb(162, 162, 170),
    green: Color32::from_rgb(48, 209, 88),
    orange: Color32::from_rgb(255, 159, 10),
    red: Color32::from_rgb(255, 105, 97),
};
pub const LIGHT: Palette = Palette {
    window: Color32::from_rgb(242, 242, 247),
    card: Color32::WHITE,
    control: Color32::from_rgb(229, 229, 234),
    hover: Color32::from_rgb(216, 216, 222),
    thumb: Color32::WHITE,
    line: Color32::from_rgb(224, 224, 229),
    rail: Color32::from_rgb(199, 199, 204),
    text: Color32::from_rgb(28, 28, 30),
    weak: Color32::from_rgb(99, 99, 104),
    green: Color32::from_rgb(52, 199, 89),
    orange: Color32::from_rgb(168, 80, 0),
    red: Color32::from_rgb(196, 38, 30),
};
/// Filled tracks, focus rings.
pub const BLUE: Color32 = Color32::from_rgb(10, 132, 255);
/// Behind white words, where BLUE is too light to read on.
pub const BLUE_FILL: Color32 = Color32::from_rgb(0, 110, 220);
pub const YELLOW: Color32 = Color32::from_rgb(255, 214, 10);
/// Behind the picture and its message.
pub const PICTURE: Color32 = Color32::from_rgb(10, 10, 11);
/// Under words that sit on the picture.
pub const DIM: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 150);

static IS_LIGHT: AtomicBool = AtomicBool::new(false);

/// The colours of the appearance that is on right now. A process has one window, so one is enough.
pub fn now() -> &'static Palette {
    if IS_LIGHT.load(Relaxed) { &LIGHT } else { &DARK }
}

/// Called at the start of every pass. True when the colours just changed.
pub fn follow(ctx: &Context, appearance: Appearance) -> bool {
    let wanted = match appearance {
        Appearance::Auto => ThemePreference::System,
        Appearance::Light => ThemePreference::Light,
        Appearance::Dark => ThemePreference::Dark,
    };
    if ctx.options(|options| options.theme_preference) != wanted {
        ctx.set_theme(wanted);
    }
    let light = ctx.theme() == Theme::Light;
    IS_LIGHT.swap(light, Relaxed) != light
}

// --------------------------------------------------------------------- type
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn body() -> FontId {
    FontId::proportional(13.0)
}

pub fn small() -> FontId {
    FontId::proportional(11.5)
}

pub fn install(ctx: &Context) {
    install_fonts(ctx);
    for (theme, colours, visuals) in [(Theme::Dark, &DARK, Visuals::dark()), (Theme::Light, &LIGHT, Visuals::light())] {
        ctx.style_mut_of(theme, |style| dress(style, colours, visuals));
    }
}

fn dress(style: &mut Style, colours: &Palette, visuals: Visuals) {
    style.text_styles.insert(TextStyle::Small, small());
    style.text_styles.insert(TextStyle::Body, body());
    style.text_styles.insert(TextStyle::Button, body());
    style.text_styles.insert(TextStyle::Heading, semibold(15.0));
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(10.0, 4.0);
    style.spacing.interact_size.y = 28.0;
    style.interaction.selectable_labels = false;

    let look = |fill: Color32, ring: Stroke| WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: ring,
        corner_radius: CornerRadius::same(7),
        fg_stroke: Stroke::new(1.0, colours.text),
        expansion: 0.0,
    };
    style.visuals = visuals;
    let v = &mut style.visuals;
    v.widgets.noninteractive = look(colours.card, Stroke::new(1.0, colours.line));
    v.widgets.inactive = look(colours.control, Stroke::NONE);
    v.widgets.hovered = look(colours.hover, Stroke::NONE);
    v.widgets.open = look(colours.hover, Stroke::NONE);
    // egui uses "active" for pressed and for keyboard focus: the ring is the focus mark.
    v.widgets.active = look(colours.hover, Stroke::new(2.0, BLUE));
    v.weak_text_color = Some(colours.weak);
    v.selection.bg_fill = BLUE_FILL;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.text_cursor.stroke = Stroke::new(2.0, BLUE);
    v.extreme_bg_color = colours.window;
    v.panel_fill = colours.window;
    v.window_fill = colours.card;
    v.window_stroke = Stroke::new(1.0, colours.hover);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    let shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if v.dark_mode { 130 } else { 50 }) };
    v.window_shadow = shadow;
    v.popup_shadow = shadow;
}

/// Segoe UI. Arial, which every Windows has too, only stands in when the file is missing.
fn install_fonts(ctx: &Context) {
    let folder = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("Fonts");
    let mut fonts = FontDefinitions::empty();
    for (family, files) in [
        (FontFamily::Proportional, ["segoeui.ttf", "arial.ttf"]),
        (semibold(0.0).family, ["seguisb.ttf", "arialbd.ttf"]),
    ] {
        let found = files.into_iter().find_map(|file| Some((file, Mapped::open(&folder.join(file))?)));
        let chain = found.map(|(file, font)| {
            fonts.font_data.insert(file.to_owned(), Arc::new(FontData::from_blob(Arc::new(font), 0)));
            file.to_owned()
        });
        fonts.families.insert(family, chain.into_iter().collect());
    }
    let plain = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.insert(FontFamily::Monospace, plain);
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f32 {
        let linear = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
    }

    #[test]
    fn both_weights_have_every_letter_the_window_uses() {
        let ctx = Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            for font in [body(), semibold(13.0)] {
                assert!(ui.ctx().fonts_mut(|f| f.has_glyphs(&font, "Az09 .,?-%\u{b0}\u{d7}\u{2026}")), "{font:?}");
            }
        });
        output.textures_delta.clear(); // nothing is drawn here
    }

    #[test]
    fn text_contrast_is_at_least_4_5() {
        let both = [&DARK, &LIGHT].into_iter().flat_map(|p| {
            [(p.text, p.window), (p.text, p.card), (p.text, p.hover), (p.text, p.thumb), (p.weak, p.window), (p.weak, p.card), (p.red, p.card), (p.orange, p.window)]
        });
        for (text, under) in both.chain([(DARK.weak, PICTURE), (Color32::WHITE, BLUE_FILL)]) {
            let (a, b) = (luminance(text), luminance(under));
            let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(contrast >= 4.5, "{text:?} on {under:?}: {contrast}");
        }
    }
}
