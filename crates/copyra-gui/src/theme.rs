use std::sync::Arc;

use eframe::egui::epaint::FontColorTransferFunction;
use eframe::egui::{
    Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Theme, Ui, Visuals,
};

// The thin strokes of the regular weight look ragged at these sizes.
const MEDIUM: &[u8] = include_bytes!("../assets/be-vietnam-pro/BeVietnamPro-Medium.ttf");
const SEMIBOLD: &[u8] = include_bytes!("../assets/be-vietnam-pro/BeVietnamPro-SemiBold.ttf");

pub struct Palette {
    pub window: Color32,
    pub card: Color32,
    pub control: Color32,
    pub control_hover: Color32,
    /// The chosen part of a segmented control.
    pub raised: Color32,
    /// Borders: three sides, and the slightly brighter bottom one.
    pub border: Color32,
    pub lit: Color32,
    pub text: Color32,
    pub muted: Color32,
    /// Large figures that mean nothing yet.
    pub dim: Color32,
    /// Orange that is readable as text and lines.
    pub accent: Color32,
    /// The main button and what is written on it.
    pub primary: Color32,
    pub primary_hover: Color32,
    pub on_primary: Color32,
    /// The round sign of the destination.
    pub badge: Color32,
    pub on_badge: Color32,
    /// The empty part of a progress bar.
    pub track: Color32,
    pub good: Color32,
    pub danger: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const LIGHT: Palette = Palette {
    window: rgb(0xF0F0F3),
    card: rgb(0xFFFFFF),
    control: rgb(0xE6E6EA),
    control_hover: rgb(0xDCDCE1),
    raised: rgb(0xFFFFFF),
    border: rgb(0xD5D5DB),
    lit: rgb(0xBDBDC5),
    text: rgb(0x17181C),
    muted: rgb(0x656872),
    dim: rgb(0x9A9DA6),
    accent: rgb(0xD0440F),
    primary: rgb(0xFF6128),
    primary_hover: rgb(0xFF7743),
    on_primary: rgb(0x1E0D06),
    badge: rgb(0x2A2C34),
    on_badge: rgb(0xF4F4F6),
    track: rgb(0xE3E3E8),
    good: rgb(0x12805A),
    danger: rgb(0xC0263C),
};

const DARK: Palette = Palette {
    window: rgb(0x111215),
    card: rgb(0x1F2027),
    control: rgb(0x17181C),
    control_hover: rgb(0x24262D),
    raised: rgb(0x2E3039),
    border: rgb(0x292B32),
    lit: rgb(0x474A55),
    text: rgb(0xF4F4F7),
    muted: rgb(0x8D909B),
    dim: rgb(0x5D616D),
    accent: rgb(0xFF6128),
    primary: rgb(0xFF6128),
    primary_hover: rgb(0xFF7743),
    on_primary: rgb(0x1E0D06),
    badge: rgb(0xE9E9EE),
    on_badge: rgb(0x17181C),
    track: rgb(0x343640),
    good: rgb(0x4ADE9C),
    danger: rgb(0xFF7285),
};

pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

/// Glyphs shared by Segoe Fluent Icons (Windows 11) and Segoe MDL2 (Windows 10).
pub mod glyph {
    pub const FILE: &str = "\u{E8A5}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const CLOSE: &str = "\u{E711}";
    pub const ARROW_RIGHT: &str = "\u{E72A}";
    pub const MINIMIZE: &str = "\u{E921}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const CHECK: &str = "\u{E73E}";
}

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (family, name, data) in [
        (FontFamily::Proportional, "medium", MEDIUM),
        (FontFamily::Name("semibold".into()), "semibold", SEMIBOLD),
    ] {
        let data = Arc::new(FontData::from_static(data));
        fonts.font_data.insert(name.into(), data);
        let names = std::iter::once(name.to_owned()).chain(fallback.iter().cloned());
        fonts.families.insert(family, names.collect());
    }
    // The signs come from Windows; without them the fallback has a few.
    let dir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let dir = std::path::Path::new(&dir).join("Fonts");
    let mut names = fallback;
    for file in ["segmdl2.ttf", "SegoeIcons.ttf"] {
        if let Ok(data) = std::fs::read(dir.join(file)) {
            let data = Arc::new(FontData::from_owned(data));
            fonts.font_data.insert(file.into(), data);
            names.insert(0, file.into());
        }
    }
    fonts
        .families
        .insert(FontFamily::Name("icons".into()), names);
    ctx.set_fonts(fonts);

    for (theme, p) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
        let mut v = if theme == Theme::Dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        v.panel_fill = p.window;
        v.override_text_color = Some(p.text);
        v.selection.bg_fill = p.accent.gamma_multiply(0.35);
        v.selection.stroke.color = p.text;
        v.text_cursor.stroke.color = p.accent;
        // Hinting bends curves to the pixel grid; without it they stay round.
        v.text_options.font_hinting = false;
        if theme == Theme::Dark {
            // The default makes bright text bolder by hardening its soft edges,
            // which looks jagged at small sizes.
            v.text_options.color_transfer_function = FontColorTransferFunction::Gamma(0.75);
        }
        ctx.set_visuals_of(theme, v);
    }
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = eframe::egui::vec2(6.0, 6.0);
        s.interaction.selectable_labels = false;
    });
}
