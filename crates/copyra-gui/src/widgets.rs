use std::f32::consts::FRAC_PI_2;

use eframe::egui::emath::GuiRounding;
use eframe::egui::epaint::{PathShape, PathStroke, RectShape};
use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Id, Label, Margin, Pos2, Rect,
    Response, RichText, Role, Sense, Shape, TextEdit, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use crate::theme::{glyph, icon, palette, regular, semibold};

pub const CONTROL_HEIGHT: f32 = 26.0;
const RADIUS: u8 = 5;
pub const CARD_MARGIN: i8 = 10;

/// A filled rounded rectangle with a border exactly one physical pixel wide.
/// Three sides are `border`; the bottom one is `lit`, as if light came from
/// below, and blends into the sides around the corners.
fn surface(ui: &Ui, rect: Rect, radius: u8, fill: Color32, border: Color32, lit: Color32) -> Shape {
    let ppp = ui.ctx().pixels_per_point();
    // The line's middle runs through pixel centers, which keeps it sharp.
    let line = rect.round_to_pixels(ppp).shrink(0.5 / ppp);
    let radius = f32::from(radius);
    let stroke = PathStroke::new_uv(1.0 / ppp, move |_, pos| {
        let light = ((pos.y - (line.bottom() - radius)) / radius).clamp(0.0, 1.0);
        border.lerp_to_gamma(lit, light * light)
    });
    Shape::Vec(vec![
        RectShape::filled(line, radius, fill).into(),
        PathShape::closed_line(outline(line, radius), stroke).into(),
    ])
}

/// Points around a rounded rectangle.
fn outline(rect: Rect, radius: f32) -> Vec<Pos2> {
    const ARC: usize = 8;
    let c = rect.shrink(radius);
    let corners = [
        c.left_top(),
        c.right_top(),
        c.right_bottom(),
        c.left_bottom(),
    ];
    let arc = |(i, corner): (usize, Pos2)| {
        (0..=ARC).map(move |step| {
            let angle = (i as f32 + 2.0 + step as f32 / ARC as f32) * FRAC_PI_2;
            corner + radius * Vec2::angled(angle)
        })
    };
    corners.into_iter().enumerate().flat_map(arc).collect()
}

/// 0 to 1, easing whenever `on` changes.
fn eased(ui: &Ui, id: Id, on: bool) -> f32 {
    ui.ctx().animate_bool_with_time(id.with("glow"), on, 0.15)
}

pub fn card<R>(ui: &mut Ui, highlight: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui);
    // The border is painted after the layout, so it takes no layout space and
    // stays on the pixel grid at fractional scaling.
    let shape = ui.painter().add(Shape::Noop);
    let out = Frame::new()
        .inner_margin(Margin::same(CARD_MARGIN))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
    let glow = eased(ui, out.response.id, highlight);
    let border = p.border.lerp_to_gamma(p.accent, glow);
    let lit = p.card_lit.lerp_to_gamma(p.accent, glow);
    let rect = out.response.rect;
    ui.painter()
        .set(shape, surface(ui, rect, 7, p.card, border, lit));
    out.inner
}

fn describe(r: &Response, enabled: bool, text: &str) {
    r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
}

/// Background of something clickable: the light on it grows under the pointer.
fn control(ui: &Ui, r: &Response, rect: Rect, radius: u8) -> Shape {
    let p = palette(ui);
    let glow = eased(ui, r.id, r.hovered() || r.has_focus());
    let fill = p.control.lerp_to_gamma(p.control_hover, glow);
    let lit = p.control_lit.lerp_to_gamma(p.control_lit_hover, glow);
    let border = if r.has_focus() { p.accent } else { p.border };
    surface(ui, rect, radius, fill, border, lit)
}

pub fn button(ui: &mut Ui, text: &str) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), regular(12.5), Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 18.0, CONTROL_HEIGHT);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    describe(&r, ui.is_enabled(), text);
    let p = palette(ui);
    ui.painter().add(control(ui, &r, rect, RADIUS));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.text);
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// The one main action of a screen, across the whole width.
pub fn primary(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), sense);
    describe(&r, enabled, text);
    let p = palette(ui);
    let glow = eased(ui, r.id, enabled && (r.hovered() || r.has_focus()));
    let color = if enabled { p.text } else { p.muted };
    let fill = p.control.lerp_to_gamma(p.control_hover, glow);
    let lit = if enabled {
        p.accent.lerp_to_gamma(p.text, 0.35 * glow)
    } else {
        p.border
    };
    let border = if r.has_focus() { p.accent } else { p.border };
    ui.painter().add(surface(ui, rect, 6, fill, border, lit));
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        semibold(13.0),
        color,
    );
    if enabled {
        r.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        r
    }
}

/// A small button without a frame, showing one glyph.
pub fn icon_button(ui: &mut Ui, glyph: &str, size: f32, name: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    describe(&r, true, name);
    let p = palette(ui);
    if r.hovered() || r.has_focus() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), p.control_hover);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(size),
        p.muted,
    );
    r.on_hover_text(name)
}

/// Equal-width choices in one track.
pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, choices: &[(T, &str)]) {
    let p = palette(ui);
    let size = vec2(ui.available_width(), CONTROL_HEIGHT);
    let (track, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .add(surface(ui, track, RADIUS, p.control, p.border, p.border));
    let inner = track.shrink(2.0);
    let width = inner.width() / choices.len() as f32;
    for (i, &(choice, text)) in choices.iter().enumerate() {
        let left = inner.left() + width * i as f32;
        let rect = Rect::from_min_size(pos2(left, inner.top()), vec2(width, inner.height()));
        let r = ui.interact(rect, ui.scope_id().with(("segment", i)), Sense::click());
        let selected = *value == choice;
        r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, text));
        if r.clicked() {
            *value = choice;
        }
        if selected || r.has_focus() {
            let border = if r.has_focus() { p.accent } else { p.border };
            let fill = if selected { p.raised } else { p.control };
            let lit = p.control_lit;
            ui.painter().add(surface(ui, rect, 4, fill, border, lit));
        }
        let color = if selected || r.hovered() {
            p.text
        } else {
            p.muted
        };
        let font = if selected {
            semibold(12.0)
        } else {
            regular(12.0)
        };
        ui.painter()
            .text(rect.center(), Align2::CENTER_CENTER, text, font, color);
        r.on_hover_cursor(CursorIcon::PointingHand);
    }
}

pub fn text_field(ui: &mut Ui, value: &mut String, hint: &str) -> Response {
    let p = palette(ui);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), CONTROL_HEIGHT), Sense::hover());
    let shape = ui.painter().add(Shape::Noop);
    let edit = TextEdit::singleline(value)
        .frame(Frame::NONE)
        .font(regular(12.5))
        .align(eframe::egui::Align2::LEFT_CENTER)
        .hint_text(RichText::new(hint).color(p.muted));
    let r = ui.put(rect.shrink2(vec2(8.0, 2.0)), edit);
    let glow = eased(ui, r.id, r.has_focus());
    let border = p.border.lerp_to_gamma(p.accent, glow);
    let lit = p.control_lit.lerp_to_gamma(p.accent, glow);
    ui.painter()
        .set(shape, surface(ui, rect, RADIUS, p.control, border, lit));
    r
}

/// A thin flat bar without a border.
pub fn progress_bar(ui: &mut Ui, fraction: f32, color: Color32) {
    let p = palette(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 3.0), Sense::hover());
    r.widget_info(|| {
        let mut info = WidgetInfo::new(Role::ProgressIndicator);
        info.value = Some(f64::from(fraction));
        info
    });
    let radius = CornerRadius::same(1);
    ui.painter().rect_filled(rect, radius, p.track);
    if fraction > 0.0 {
        let width = (rect.width() * fraction).max(rect.height());
        let fill = Rect::from_min_size(rect.min, vec2(width, rect.height()));
        ui.painter().rect_filled(fill, radius, color);
    }
}

pub fn checkbox(ui: &mut Ui, value: &mut bool, text: &str) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), regular(12.0), Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 23.0, 18.0);
    let (rect, mut r) = ui.allocate_exact_size(size, Sense::click());
    if r.clicked() {
        *value = !*value;
        r.mark_changed();
    }
    let on = *value;
    r.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, text));
    let p = palette(ui);
    let square = Rect::from_center_size(rect.left_center() + vec2(8.0, 0.0), Vec2::splat(15.0));
    ui.painter().add(control(ui, &r, square, 4));
    if on {
        ui.painter().text(
            square.center(),
            Align2::CENTER_CENTER,
            glyph::CHECK,
            icon(9.0),
            p.accent,
        );
    }
    let at = rect.left_center() + vec2(23.0, -galley.size().y / 2.0);
    ui.painter().galley(at, galley, p.text);
    r.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn label(ui: &mut Ui, text: impl Into<String>, font: FontId, color: Color32) -> Response {
    ui.add(Label::new(RichText::new(text).font(font).color(color)).truncate())
}

/// Like [`label`], but long text continues on the next line.
pub fn paragraph(ui: &mut Ui, text: impl Into<String>, color: Color32) -> Response {
    ui.add(Label::new(RichText::new(text).font(regular(12.0)).color(color)).wrap())
}

pub fn stat(ui: &mut Ui, name: &str, value: &str) {
    let p = palette(ui);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        label(ui, name, regular(11.5), p.muted);
        label(ui, value, semibold(13.0), p.text);
    });
}
