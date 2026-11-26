//! Palette, fonts and the hand-drawn controls the app is built from.
//!
//! The look: near-black monochrome surfaces separated by hairlines, mono
//! uppercase labels for chrome, a sans for titles and reading, and a
//! single warm accent reserved for things that hold a value (sliders,
//! switches, highlights).

use std::sync::Arc;

use eframe::egui::epaint::text::{FontTweak, VariationCoords};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Layout,
    Painter, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, Theme, Ui, pos2, vec2,
};

#[derive(Clone, Copy)]
pub struct Palette {
    /// The main surface; cards are outlined on it rather than filled.
    pub bg: Color32,
    /// Raised surfaces: the sidebar and dialogs.
    pub card: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    /// Slider tracks, inputs, unselected chips.
    pub well: Color32,
    /// The selected segment inside a control, hovered chips.
    pub raised: Color32,
    /// Fill of a selected chip or a primary button, and the ink on it.
    pub ink: Color32,
    pub on_ink: Color32,
    /// The one warm colour: sliders, switches, highlights.
    pub accent: Color32,
    pub on_accent: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
    /// Track of a switch that is off.
    pub switch_off: Color32,
    /// Blueprint drawings: paper, grid, linework, strong linework.
    pub paper: Color32,
    pub grid: Color32,
    pub draft: Color32,
    pub draft_strong: Color32,
}

pub fn palette(dark: bool) -> Palette {
    let c = Color32::from_rgb;
    if dark {
        Palette {
            bg: c(0x14, 0x14, 0x14),
            card: c(0x1C, 0x1C, 0x1C),
            line: c(0x38, 0x38, 0x38),
            text: c(0xE6, 0xE6, 0xE6),
            muted: c(0x8D, 0x8D, 0x8D),
            well: c(0x20, 0x20, 0x20),
            raised: c(0x2E, 0x2E, 0x2E),
            ink: c(0xE6, 0xE6, 0xE6),
            on_ink: c(0x14, 0x14, 0x14),
            accent: c(0xE4, 0xB4, 0x3C),
            on_accent: c(0x14, 0x14, 0x14),
            ok: c(0x22, 0xC5, 0x5E),
            warn: c(0xF5, 0x9E, 0x0B),
            danger: c(0xEF, 0x44, 0x44),
            switch_off: c(0x3C, 0x3C, 0x3C),
            paper: c(0x0E, 0x18, 0x2A),
            grid: c(0x18, 0x29, 0x46),
            draft: c(0x7F, 0xA9, 0xE8),
            draft_strong: c(0xD9, 0xE8, 0xFF),
        }
    } else {
        Palette {
            bg: c(0xF6, 0xF6, 0xF4),
            card: c(0xEC, 0xEC, 0xE9),
            line: c(0xCC, 0xCC, 0xC7),
            text: c(0x14, 0x14, 0x14),
            muted: c(0x6C, 0x6C, 0x6C),
            well: c(0xE9, 0xE9, 0xE5),
            raised: c(0xFF, 0xFF, 0xFF),
            ink: c(0x14, 0x14, 0x14),
            on_ink: c(0xF6, 0xF6, 0xF4),
            accent: c(0xC2, 0x8A, 0x10),
            on_accent: c(0xFF, 0xFF, 0xFF),
            ok: c(0x16, 0xA3, 0x4A),
            warn: c(0xB4, 0x6E, 0x06),
            danger: c(0xDC, 0x26, 0x26),
            switch_off: c(0xC4, 0xC4, 0xC0),
            paper: c(0xE6, 0xEE, 0xFA),
            grid: c(0xCF, 0xDC, 0xF2),
            draft: c(0x3B, 0x69, 0xB8),
            draft_strong: c(0x14, 0x35, 0x73),
        }
    }
}

/// Reading text.
pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

/// Emphasised reading text.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// Chrome: labels, values, anything technical.
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// Page titles.
pub fn title(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("title".into()))
}

/// Fonts, text sizes, and egui's own widget colours (text fields, the colour
/// picker popup, tooltips) matched to the palette for both themes.
pub fn install(ctx: &egui::Context) {
    // System fonts when present; egui's built-in ones otherwise.
    let mut fonts = FontDefinitions::default();
    let sans = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let code = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let mut load = |name: &str, files: &[&str], fallback: &[String]| -> Vec<String> {
        let mut chain = fallback.to_vec();
        for file in files {
            if let Ok(bytes) = std::fs::read(format!("{dir}\\Fonts\\{file}")) {
                fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
                chain.insert(0, name.to_owned());
                break;
            }
        }
        chain
    };
    let body = load("sans", &["segoeui.ttf"], &sans);
    let bold = load("sans-semibold", &["seguisb.ttf"], &body);
    let chrome = load("mono", &["CascadiaMono.ttf", "consola.ttf"], &code);
    // Titles: Segoe UI Variable at its display cut and a semibold weight,
    // falling back to the plain semibold.
    let mut heading = bold.clone();
    if let Ok(bytes) = std::fs::read(format!("{dir}\\Fonts\\SegUIVar.ttf")) {
        let coords = VariationCoords::new([(b"wght", 640.0), (b"opsz", 36.0)]);
        let face = FontData::from_owned(bytes).tweak(FontTweak { coords, ..Default::default() });
        fonts.font_data.insert("title".to_owned(), Arc::new(face));
        heading.insert(0, "title".to_owned());
    }
    fonts.families.insert(FontFamily::Proportional, body);
    fonts.families.insert(FontFamily::Name("semibold".into()), bold);
    fonts.families.insert(FontFamily::Monospace, chrome);
    fonts.families.insert(FontFamily::Name("title".into()), heading);
    ctx.set_fonts(fonts);

    for (theme, dark) in [(Theme::Dark, true), (Theme::Light, false)] {
        let p = palette(dark);
        ctx.style_mut_of(theme, |style| {
            use egui::TextStyle::{Body, Button, Small};
            style.text_styles.insert(Body, regular(14.0));
            style.text_styles.insert(Button, regular(14.0));
            style.text_styles.insert(Small, regular(12.5));
            style.spacing.item_spacing = vec2(8.0, 8.0);
            style.interaction.selectable_labels = false;
            let v = &mut style.visuals;
            v.panel_fill = p.bg;
            v.window_fill = p.card;
            v.window_stroke = Stroke::new(1.0, p.line);
            v.window_corner_radius = CornerRadius::same(12);
            v.menu_corner_radius = CornerRadius::same(12);
            v.extreme_bg_color = p.well;
            v.selection.bg_fill = p.accent.gamma_multiply(0.35);
            v.selection.stroke = Stroke::new(1.0, p.accent);
            v.override_text_color = Some(p.text);
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
                w.corner_radius = CornerRadius::same(8);
                w.bg_stroke = Stroke::NONE;
            }
            v.widgets.inactive.weak_bg_fill = p.well;
            v.widgets.inactive.bg_fill = p.well;
            v.widgets.hovered.weak_bg_fill = p.raised;
            v.widgets.hovered.bg_fill = p.raised;
        });
    }
}

pub fn text(ui: &mut Ui, s: impl Into<String>, font: FontId, color: Color32) {
    ui.label(RichText::new(s).font(font).color(color));
}

/// A spaced-out uppercase mono label, the app's voice for chrome.
pub fn caps_job(s: &str, size: f32, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::simple_singleline(s.to_uppercase(), mono(size), color);
    job.sections[0].format.extra_letter_spacing = size * 0.09;
    job
}

pub fn caps(ui: &mut Ui, s: &str, color: Color32) {
    ui.label(caps_job(s, 11.0, color));
}

/// Paint a caps label anchored at `pos`.
pub fn paint_caps(painter: &Painter, pos: Pos2, anchor: Align2, s: &str, size: f32, color: Color32) -> Rect {
    let galley = painter.layout_job(caps_job(s, size, color));
    let rect = anchor.anchor_size(pos, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

/// An outlined surface holding one group of settings.
pub fn card(ui: &mut Ui, p: &Palette, title: &str, body: impl FnOnce(&mut Ui)) {
    card_with(ui, p, title, |_| {}, body);
}

/// A card with something at the right end of its title line.
pub fn card_with(ui: &mut Ui, p: &Palette, title: &str, trailing: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(p.bg)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(12)
        .inner_margin(egui::Margin { left: 18, right: 18, top: 14, bottom: 10 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Columns justify their contents, which would stretch the spaces
            // in wrapped text; cards always lay out plainly from the left.
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                line(ui, 20.0, |ui| {
                    caps(ui, title, p.muted);
                    ui.with_layout(Layout::right_to_left(Align::Center), trailing);
                });
                ui.add_space(2.0);
                body(ui);
            });
        });
    ui.add_space(6.0);
}

/// A row of fixed height whose contents are centred vertically.
pub fn line<R>(ui: &mut Ui, height: f32, contents: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), height), Layout::left_to_right(Align::Center), contents).inner
}

/// "Label ........ value" on one line.
pub fn row(ui: &mut Ui, p: &Palette, label: &str, value: &str) {
    ui.horizontal(|ui| {
        text(ui, label, regular(14.0), p.text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            text(ui, value, mono(12.5), p.muted);
        });
    });
}

pub fn caption(ui: &mut Ui, p: &Palette, s: &str) {
    text(ui, s, regular(12.5), p.muted);
}

/// A large number with a small unit sitting on the same baseline. Clickable.
pub fn big_value(ui: &mut Ui, p: &Palette, value: &str, unit: &str) -> Response {
    let big = ui.painter().layout_no_wrap(value.to_owned(), mono(38.0), p.text);
    let small = ui.painter().layout_job(caps_job(unit, 11.0, p.muted));
    let size = vec2(big.size().x + 9.0 + small.size().x, big.size().y);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    // Both are the same mono face, so the baseline is the same fraction of each line.
    let baseline = 0.78;
    let unit_pos = pos2(rect.left() + big.size().x + 9.0, rect.top() + (big.size().y - small.size().y) * baseline);
    ui.painter().galley(rect.min, big, p.text);
    ui.painter().galley(unit_pos, small, p.muted);
    resp
}

/// A thin slider. `log` spreads a wide range evenly by ratio. Returns true
/// while the user is changing the value.
pub fn slider(ui: &mut Ui, p: &Palette, id: &str, value: &mut f32, min: f32, max: f32, log: bool) -> bool {
    const KNOB: f32 = 7.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let resp =
        ui.interact(rect, ui.make_persistent_id(id), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
    let (left, right) = (rect.left() + KNOB, rect.right() - KNOB);

    let mut changed = false;
    if let Some(pos) = resp.interact_pointer_pos() {
        let t = ((pos.x - left) / (right - left)).clamp(0.0, 1.0);
        let new = if log { min * (max / min).powf(t) } else { min + (max - min) * t };
        changed = new != *value;
        *value = new;
    }

    let v = value.clamp(min, max);
    let t = if log { (v / min).ln() / (max / min).ln() } else { (v - min) / (max - min) };
    let x = left + (right - left) * t;
    let y = rect.center().y;
    let painter = ui.painter();
    let track = Rect::from_min_max(pos2(rect.left(), y - 1.5), pos2(rect.right(), y + 1.5));
    painter.rect_filled(track, 2, p.raised);
    painter.rect_filled(Rect::from_min_max(track.min, pos2(x, y + 1.5)), 2, p.accent);
    let grow = if resp.dragged() || resp.hovered() { 1.0 } else { 0.0 };
    painter.circle_filled(pos2(x, y), KNOB + 2.0 + grow, p.bg);
    painter.circle_filled(pos2(x, y), KNOB + grow, p.accent);
    changed
}

/// One-of-many choice: an outlined well with a raised selection.
/// `width` of `None` fills the row.
pub fn segmented(
    ui: &mut Ui,
    p: &Palette,
    id: &str,
    labels: &[&str],
    selected: &mut usize,
    width: Option<f32>,
) -> bool {
    let size = vec2(width.unwrap_or_else(|| ui.available_width()), 34.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_stroke(rect, 8, Stroke::new(1.0, p.line), StrokeKind::Inside);
    let inner = rect.shrink(3.0);
    let width = inner.width() / labels.len() as f32;
    let base = ui.make_persistent_id(id);
    let mut changed = false;
    for (i, label) in labels.iter().enumerate() {
        let seg = Rect::from_min_size(pos2(inner.left() + width * i as f32, inner.top()), vec2(width, inner.height()));
        let resp = ui.interact(seg, base.with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
        let on = *selected == i;
        if on {
            ui.painter().rect_filled(seg, 6, p.raised);
        }
        let color = if on || resp.hovered() { p.text } else { p.muted };
        paint_caps(ui.painter(), seg.center(), Align2::CENTER_CENTER, label, 11.0, color);
    }
    changed
}

/// A row of equal-width chips; returns the index that was clicked.
pub fn chips(ui: &mut Ui, p: &Palette, id: &str, labels: &[String], active: Option<usize>) -> Option<usize> {
    const GAP: f32 = 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let n = labels.len().max(1) as f32;
    let width = (rect.width() - GAP * (n - 1.0)) / n;
    let size = if labels.iter().any(|l| l.len() > 5) { 10.5 } else { 13.0 };
    let base = ui.make_persistent_id(id);
    let mut clicked = None;
    for (i, label) in labels.iter().enumerate() {
        let chip =
            Rect::from_min_size(pos2(rect.left() + (width + GAP) * i as f32, rect.top()), vec2(width, rect.height()));
        let resp = ui.interact(chip, base.with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() {
            clicked = Some(i);
        }
        let (fill, color) = if active == Some(i) {
            (p.ink, p.on_ink)
        } else if resp.hovered() {
            (p.raised, p.text)
        } else {
            (p.well, p.text)
        };
        ui.painter().rect_filled(chip, 8, fill);
        ui.painter().text(chip.center(), Align2::CENTER_CENTER, label, mono(size), color);
    }
    clicked
}

/// A chip sized to its label, for rows that wrap.
pub fn pill(ui: &mut Ui, p: &Palette, label: &str, on: bool) -> bool {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), regular(13.5), p.text);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 26.0, 32.0), Sense::click());
    let (fill, color) = if on {
        (p.ink, p.on_ink)
    } else if resp.hovered() {
        (p.raised, p.text)
    } else {
        (p.well, p.text)
    };
    ui.painter().rect_filled(rect, 8, fill);
    ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, color);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// A filled button.
pub fn button(ui: &mut Ui, p: &Palette, label: &str) -> bool {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), mono(13.0), p.on_ink);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 30.0, 32.0), Sense::click());
    let fill = if resp.hovered() { p.ink.gamma_multiply(0.86) } else { p.ink };
    ui.painter().rect_filled(rect, 8, fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, p.on_ink);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// A quiet text button.
pub fn link(ui: &mut Ui, p: &Palette, label: &str) -> bool {
    let galley = ui.painter().layout_job(caps_job(label, 11.0, p.muted));
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(4.0, 6.0), Sense::click());
    let color = if resp.hovered() { p.text } else { p.muted };
    paint_caps(ui.painter(), rect.center(), Align2::CENTER_CENTER, label, 11.0, color);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// An on/off switch. Returns true when flipped.
pub fn toggle(ui: &mut Ui, p: &Palette, on: &mut bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 20.0), Sense::click());
    let flipped = resp.clicked();
    if flipped {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let fill = if *on { p.accent } else { p.switch_off };
    ui.painter().rect_filled(rect, 10, fill);
    let x = rect.left() + 10.0 + (rect.width() - 20.0) * t;
    let knob = if *on { p.on_accent } else { p.bg };
    ui.painter().circle_filled(pos2(x, rect.center().y), 6.5, knob);
    resp.on_hover_cursor(CursorIcon::PointingHand);
    flipped
}

/// A single-line text input.
pub fn text_field(ui: &mut Ui, p: &Palette, value: &mut String, hint: &'static str, width: f32) -> Response {
    egui::Frame::new()
        .fill(p.well)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(value)
                    .frame(egui::Frame::new())
                    .hint_text(hint)
                    .font(regular(14.0))
                    .text_color(p.text)
                    .desired_width(width),
            )
        })
        .inner
}

/// Colour presets as dots; returns the colour that was clicked.
pub fn swatches(ui: &mut Ui, p: &Palette, id: &str, colors: &[[u8; 3]], current: [u8; 3]) -> Option<[u8; 3]> {
    let base = ui.make_persistent_id(id);
    let mut picked = None;
    for (i, c) in colors.iter().enumerate() {
        let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
        let resp = ui.interact(rect, base.with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() {
            picked = Some(*c);
        }
        let fill = Color32::from_rgb(c[0], c[1], c[2]);
        let radius = if *c == current {
            ui.painter().circle_stroke(rect.center(), 12.0, Stroke::new(1.5, p.text));
            8.5
        } else if resp.hovered() {
            10.5
        } else {
            9.5
        };
        // The hairline keeps white visible on a light surface.
        ui.painter().circle(rect.center(), radius, fill, Stroke::new(1.0, p.line));
    }
    picked
}

/// Paint a battery glyph with the level filled in.
pub fn paint_battery(painter: &Painter, rect: Rect, p: &Palette, percent: u8, charging: bool) {
    let body = Rect::from_min_max(rect.min, pos2(rect.right() - 3.0, rect.bottom()));
    painter.rect_stroke(body, 4, Stroke::new(1.2, p.muted), StrokeKind::Inside);
    let nub = Rect::from_center_size(pos2(rect.right() - 1.0, rect.center().y), vec2(2.0, 5.0));
    painter.rect_filled(nub, CornerRadius::same(1), p.muted);
    let inner = body.shrink(2.5);
    let level = Rect::from_min_size(
        inner.min,
        vec2((inner.width() * percent.min(100) as f32 / 100.0).max(2.0), inner.height()),
    );
    let color = if charging || percent > 20 { p.ok } else { p.warn };
    painter.rect_filled(level, 2, color);
}

pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

/// A clickable "01  name ........ [value]" line, e.g. a button and its
/// function. `changed` marks a value that differs from the factory default;
/// `lit` highlights the row. Returns (clicked, hovered).
pub fn value_row(
    ui: &mut Ui,
    p: &Palette,
    index: &str,
    name: &str,
    value: &str,
    changed: bool,
    lit: bool,
) -> (bool, bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let painter = ui.painter();
    if lit || resp.hovered() {
        painter.rect_filled(rect.expand2(vec2(8.0, 0.0)), 8, p.well);
    }
    let y = rect.center().y;
    let index_color = if lit { p.accent } else { p.muted };
    painter.text(pos2(rect.left(), y), Align2::LEFT_CENTER, index, mono(11.0), index_color);
    painter.text(pos2(rect.left() + 30.0, y), Align2::LEFT_CENTER, name, regular(14.0), p.text);
    let galley = painter.layout_no_wrap(value.to_owned(), mono(12.0), p.text);
    let chip = Rect::from_min_max(
        pos2(rect.right() - galley.size().x - 22.0, rect.top() + 5.0),
        pos2(rect.right(), rect.bottom() - 5.0),
    );
    let (fill, ink) = if changed { (p.ink, p.on_ink) } else { (p.raised, p.text) };
    painter.rect_filled(chip, 6, fill);
    painter.galley_with_override_text_color(chip.center() - galley.size() / 2.0, galley, ink);
    (resp.clicked(), resp.hovered())
}

/// A switch with a label and an explanation. Returns true when flipped.
pub fn toggle_row(ui: &mut Ui, p: &Palette, label: &str, hint: &str, on: &mut bool) -> bool {
    let mut flipped = false;
    ui.horizontal(|ui| {
        // Leave room for the switch so long explanations wrap before it.
        let text_width = ui.available_width() - 54.0;
        ui.vertical(|ui| {
            ui.set_width(text_width);
            ui.spacing_mut().item_spacing.y = 2.0;
            text(ui, label, regular(14.0), p.text);
            if !hint.is_empty() {
                caption(ui, p, hint);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            flipped = toggle(ui, p, on);
        });
    });
    flipped
}

/// An entry in the side navigation.
pub fn nav_item(ui: &mut Ui, p: &Palette, label: &str, selected: bool, badge: Option<Color32>) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if selected {
        ui.painter().rect_filled(rect, 8, p.raised);
    }
    let color = if selected || resp.hovered() { p.text } else { p.muted };
    paint_caps(ui.painter(), pos2(rect.left() + 12.0, rect.center().y), Align2::LEFT_CENTER, label, 11.5, color);
    if let Some(color) = badge {
        ui.painter().circle_filled(pos2(rect.right() - 14.0, rect.center().y), 3.5, color);
    }
    resp.clicked()
}

/// The frame of a dialog.
pub fn dialog_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.line)).corner_radius(14).inner_margin(22)
}

/// A small mouse outline, for device lists.
pub fn mouse_glyph(painter: &Painter, center: Pos2, color: Color32) {
    let body = Rect::from_center_size(center, vec2(13.0, 20.0));
    painter.rect_stroke(body, 6, Stroke::new(1.3, color), StrokeKind::Middle);
    painter.line_segment([pos2(center.x, body.top() + 4.0), pos2(center.x, body.top() + 8.0)], Stroke::new(1.3, color));
}

/// The OpenDriver mark: an open ring with a dot.
pub fn logo(painter: &Painter, center: Pos2, p: &Palette) {
    painter.circle_stroke(center, 6.5, Stroke::new(1.8, p.text));
    painter.circle_filled(center, 2.2, p.text);
}

/// Window, taskbar and tray icon: the same mark on a dark plate, drawn
/// procedurally.
pub fn icon() -> egui::IconData {
    const N: usize = 64;
    let cover = |d: f32| (0.5 - d).clamp(0.0, 1.0);
    let mut rgba = vec![0u8; N * N * 4];
    for py in 0..N {
        for px in 0..N {
            let (x, y) = (px as f32 - 31.5, py as f32 - 31.5);
            let r = (x * x + y * y).sqrt();
            // Rounded-square plate.
            let (dx, dy) = ((x.abs() - 15.0).max(0.0), (y.abs() - 15.0).max(0.0));
            let plate = cover((dx * dx + dy * dy).sqrt() - 15.0);
            let mark = cover((r - 16.0).abs() - 3.2).max(cover(r - 5.5));
            let shade = (20.0 + (230.0 - 20.0) * mark) as u8;
            let o = (py * N + px) * 4;
            rgba[o] = shade;
            rgba[o + 1] = shade;
            rgba[o + 2] = shade;
            rgba[o + 3] = (plate * 255.0) as u8;
        }
    }
    egui::IconData { rgba, width: N as u32, height: N as u32 }
}
