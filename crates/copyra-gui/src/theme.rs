use std::sync::Arc;

use eframe::egui::{
    Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Theme, Ui, Visuals,
};

pub struct Palette {
    pub window: Color32,
    pub card: Color32,
    /// Buttons and fields, a little darker than what is around them.
    pub control: Color32,
    pub control_hover: Color32,
    /// The chosen part of a segmented control.
    pub raised: Color32,
    /// Borders: three sides, and the brighter bottom one that catches light.
    pub border: Color32,
    pub card_lit: Color32,
    pub control_lit: Color32,
    pub control_lit_hover: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    /// The empty part of a progress bar.
    pub track: Color32,
    pub danger: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const LIGHT: Palette = Palette {
    window: rgb(0xE9E9EB),
    card: rgb(0xF3F3F4),
    control: rgb(0xDCDCDF),
    control_hover: rgb(0xD3D3D7),
    raised: rgb(0xF6F6F7),
    border: rgb(0xCBCBCF),
    card_lit: rgb(0xFFFFFF),
    control_lit: rgb(0xFFFFFF),
    control_lit_hover: rgb(0xFFFFFF),
    text: rgb(0x1D1D20),
    muted: rgb(0x5E5E65),
    accent: rgb(0x0A8F7C),
    track: rgb(0xD0D0D4),
    danger: rgb(0xB92B2B),
};

const DARK: Palette = Palette {
    window: rgb(0x2B2B2D),
    card: rgb(0x333336),
    control: rgb(0x222224),
    control_hover: rgb(0x1D1D1F),
    raised: rgb(0x3E3E42),
    border: rgb(0x3D3D41),
    card_lit: rgb(0x5C5C62),
    control_lit: rgb(0x8A8A92),
    control_lit_hover: rgb(0xB4B4BC),
    text: rgb(0xF0F0F2),
    muted: rgb(0xA6A6AE),
    accent: rgb(0x2EE6C5),
    track: rgb(0x4A4A4F),
    danger: rgb(0xFF8F87),
};

pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn regular(size: f32) -> FontId {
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
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const SUN: &str = "\u{E706}";
    pub const MOON: &str = "\u{E708}";
    pub const CHECK: &str = "\u{E73E}";
}

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let dir = std::path::Path::new(&dir).join("Fonts");
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (family, files) in [
        (FontFamily::Proportional, &["segoeui.ttf"][..]),
        (
            FontFamily::Name("semibold".into()),
            &["seguisb.ttf", "segoeui.ttf"],
        ),
        (
            FontFamily::Name("icons".into()),
            &["SegoeIcons.ttf", "segmdl2.ttf"],
        ),
    ] {
        let mut names = Vec::new();
        for file in files {
            if let Ok(data) = std::fs::read(dir.join(file)) {
                fonts
                    .font_data
                    .insert((*file).into(), Arc::new(FontData::from_owned(data)));
                names.push((*file).to_owned());
            }
        }
        names.extend(fallback.iter().cloned());
        fonts.families.insert(family, names);
    }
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
        ctx.set_visuals_of(theme, v);
    }
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = eframe::egui::vec2(6.0, 6.0);
        s.interaction.selectable_labels = false;
    });
}
