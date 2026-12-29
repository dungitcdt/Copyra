use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use eframe::egui::emath::GuiRounding;
use eframe::egui::epaint::{PathShape, PathStroke, RectShape, Shadow};
use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Galley, Id, Label, Margin, Pos2,
    Rect, Response, RichText, Role, Sense, Shape, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use crate::theme::{body, glyph, icon, palette, semibold};

const CONTROL_HEIGHT: f32 = 20.0;
const BUTTON_HEIGHT: f32 = 22.0;
const CARD_MARGIN: i8 = 10;
const CARD_RADIUS: u8 = 13;

/// A filled rounded rectangle with a border exactly one physical pixel wide.
/// Three sides are `border`; the bottom one is `lit`, as if light came from
/// below, and blends into the sides around the corners.
fn surface(ui: &Ui, rect: Rect, radius: u8, fill: Color32, border: Color32, lit: Color32) -> Shape {
    let ppp = ui.ctx().pixels_per_point();
    // The line's middle runs through pixel centers, which keeps it sharp.
    let line = rect.round_to_pixels(ppp).shrink(0.5 / ppp);
    // Anything larger than half the height would fold the outline over.
    let radius = f32::from(radius).min(line.height() / 2.0);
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

/// Returns where the card is. `height` includes its margins.
pub fn card(ui: &mut Ui, highlight: bool, height: Option<f32>, add: impl FnOnce(&mut Ui)) -> Rect {
    let p = palette(ui);
    // The border is painted after the layout, so it takes no layout space and
    // stays on the pixel grid at fractional scaling.
    let shape = ui.painter().add(Shape::Noop);
    let out = Frame::new()
        .inner_margin(Margin::same(CARD_MARGIN))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(height) = height {
                ui.set_height(height - 2.0 * f32::from(CARD_MARGIN));
            }
            add(ui);
        });
    let glow = eased(ui, out.response.id, highlight);
    let border = p.card.lerp_to_gamma(p.accent, 0.4 * glow);
    let rect = out.response.rect;
    let halo = Shadow {
        offset: [0, 0],
        blur: 14,
        spread: 0,
        color: p.accent.gamma_multiply(0.14 * glow),
    };
    ui.painter().set(
        shape,
        Shape::Vec(vec![
            halo.as_shape(rect, CARD_RADIUS).into(),
            surface(ui, rect, CARD_RADIUS, p.card, border, border),
        ]),
    );
    rect
}

fn describe(r: &Response, enabled: bool, text: &str) {
    r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
}

/// Background of something clickable: the light on it grows under the pointer.
fn control(ui: &Ui, r: &Response, rect: Rect, radius: u8) -> Shape {
    let p = palette(ui);
    let glow = eased(ui, r.id, r.hovered() || r.has_focus());
    let fill = p.control.lerp_to_gamma(p.control_hover, glow);
    let (border, lit) = if r.has_focus() {
        (p.accent, p.accent)
    } else {
        (p.border, p.lit)
    };
    surface(ui, rect, radius, fill, border, lit)
}

fn button_text(ui: &Ui, text: &str) -> Arc<Galley> {
    let painter = ui.painter();
    painter.layout_no_wrap(text.into(), body(10.0), Color32::PLACEHOLDER)
}

pub fn button_width(ui: &Ui, text: &str) -> f32 {
    button_text(ui, text).size().x + 18.0
}

pub fn button(ui: &mut Ui, text: &str) -> Response {
    let galley = button_text(ui, text);
    let size = vec2(button_width(ui, text), BUTTON_HEIGHT);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    describe(&r, ui.is_enabled(), text);
    let p = palette(ui);
    let radius = (BUTTON_HEIGHT / 2.0) as u8;
    ui.painter().add(control(ui, &r, rect, radius));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.text);
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// The one main action of a screen.
pub fn primary(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let font = semibold(10.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), font, Color32::PLACEHOLDER);
    let size = vec2((galley.size().x + 24.0).max(72.0), BUTTON_HEIGHT);
    let (rect, r) = ui.allocate_exact_size(size, sense);
    describe(&r, enabled, text);
    let p = palette(ui);
    let glow = eased(ui, r.id, enabled && (r.hovered() || r.has_focus()));
    let radius = (BUTTON_HEIGHT / 2.0) as u8;
    let (fill, color) = if enabled {
        (p.primary.lerp_to_gamma(p.primary_hover, glow), p.on_primary)
    } else {
        (p.card, p.muted)
    };
    if enabled {
        let halo = Shadow {
            offset: [0, 3],
            blur: 12,
            spread: 0,
            color: p.primary.gamma_multiply(0.18 + 0.12 * glow),
        };
        ui.painter().add(halo.as_shape(rect, radius));
    }
    let border = if r.has_focus() { p.text } else { fill };
    ui.painter()
        .add(surface(ui, rect, radius, fill, border, border));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    if enabled {
        r.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        r
    }
}

/// A rounded square with one glyph.
pub fn icon_button(ui: &mut Ui, glyph: &str, active: bool, name: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    describe(&r, true, name);
    let p = palette(ui);
    ui.painter().add(control(ui, &r, rect, 6));
    let color = if active { p.accent } else { p.muted };
    let center = rect.center();
    ui.painter()
        .text(center, Align2::CENTER_CENTER, glyph, icon(8.5), color);
    r.on_hover_text(name)
}

/// A glyph that gets a round background under the pointer.
pub fn small_icon_button(ui: &mut Ui, glyph: &str, name: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
    describe(&r, true, name);
    let p = palette(ui);
    if r.hovered() || r.has_focus() {
        ui.painter()
            .circle_filled(rect.center(), 8.0, p.control_hover);
    }
    let center = rect.center();
    ui.painter()
        .text(center, Align2::CENTER_CENTER, glyph, icon(7.0), p.muted);
    r.on_hover_text(name)
}

/// A glyph in a filled circle.
pub fn badge(ui: &mut Ui, glyph: &str, fill: Color32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 9.0, fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(9.0),
        color,
    );
}

/// The sign between two cards, cut out of both.
pub fn arrow(ui: &Ui, center: Pos2) {
    let p = palette(ui);
    let paint = ui.painter();
    paint.circle_filled(center, 11.5, p.window);
    paint.circle_filled(center, 8.5, p.control);
    paint.text(
        center,
        Align2::CENTER_CENTER,
        glyph::ARROW_RIGHT,
        icon(8.0),
        p.accent,
    );
}

/// Equal-width choices in one track.
pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, choices: &[(T, &str)]) {
    let p = palette(ui);
    let size = vec2(ui.available_width(), CONTROL_HEIGHT);
    let (track, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().add(surface(
        ui,
        track,
        (CONTROL_HEIGHT / 2.0) as u8,
        p.control,
        p.border,
        p.border,
    ));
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
            let radius = (inner.height() / 2.0) as u8;
            ui.painter()
                .add(surface(ui, rect, radius, fill, border, border));
        }
        let color = if selected || r.hovered() {
            p.text
        } else {
            p.muted
        };
        let font = if selected { semibold(9.5) } else { body(9.5) };
        ui.painter()
            .text(rect.center(), Align2::CENTER_CENTER, text, font, color);
        r.on_hover_cursor(CursorIcon::PointingHand);
    }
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
        .layout_no_wrap(text.into(), body(9.5), Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 19.0, 15.0);
    let (rect, mut r) = ui.allocate_exact_size(size, Sense::click());
    if r.clicked() {
        *value = !*value;
        r.mark_changed();
    }
    let on = *value;
    r.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, text));
    let p = palette(ui);
    let square = Rect::from_center_size(rect.left_center() + vec2(6.0, 0.0), Vec2::splat(12.0));
    ui.painter().add(control(ui, &r, square, 4));
    if on {
        ui.painter().text(
            square.center(),
            Align2::CENTER_CENTER,
            glyph::CHECK,
            icon(8.0),
            p.accent,
        );
    }
    let at = rect.left_center() + vec2(19.0, -galley.size().y / 2.0);
    ui.painter().galley(at, galley, p.text);
    r.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn label(ui: &mut Ui, text: impl Into<String>, font: FontId, color: Color32) -> Response {
    ui.add(Label::new(RichText::new(text).font(font).color(color)).truncate())
}

/// Like [`label`], but long text continues on the next line.
pub fn paragraph(ui: &mut Ui, text: impl Into<String>, color: Color32) -> Response {
    ui.add(Label::new(RichText::new(text).font(body(9.5)).color(color)).wrap())
}
