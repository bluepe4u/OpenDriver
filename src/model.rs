//! A 3D wireframe of the Razer Pro Click V2, drawn as a blueprint.
//!
//! The body is a lofted surface generated from a few formulas (no model file,
//! no 3D engine): it is rotated, projected and painted as linework. Each
//! remappable input is a patch on that surface, so the drawing doubles as a
//! control - hover a part to see what it does, click it to rebind it.
//!
//! The shape follows the mouse's published size (126 x 80 x 46 mm, 30 degree
//! hand angle) and its product photos: the hump behind the middle, the
//! flared thumb rest, the two slim side buttons above it, and the centre
//! strip with the wheel and the small button behind it. It is modelled by
//! eye from those, not taken from the maker's CAD data.

use std::f32::consts::PI;

use eframe::egui::{Align2, Color32, CursorIcon, Pos2, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::ui::{Palette, mono, paint_caps, regular};

type V3 = [f32; 3];

/// How the model is turned, in radians.
#[derive(Clone, Copy)]
pub struct View {
    pub yaw: f32,
    pub pitch: f32,
}

impl Default for View {
    fn default() -> Self {
        // Seen from the front, above and a little to the thumb side: the
        // buttons slope towards the viewer, the thumb rest and the side
        // buttons are in view.
        View { yaw: -2.42, pitch: 0.98 }
    }
}

/// One labelled input: its device id, list number, name and current function.
pub struct Callout<'a> {
    pub id: u8,
    pub index: String,
    pub name: &'a str,
    pub value: String,
}

#[derive(Default)]
pub struct Outcome {
    pub hovered: Option<u8>,
    pub clicked: Option<u8>,
}

/// Published size in millimetres; model units are millimetres too.
const LENGTH: f32 = 126.0;
const HEIGHT: f32 = 46.0;
/// Half-widths of the body at its widest: the outer (right) side, the thumb
/// (left) side, and how far the thumb rest reaches beyond that. Together
/// they make the published 80 mm.
const RIGHT: f32 = 33.0;
const LEFT: f32 = 31.0;
const THUMB_REST: f32 = 16.0;
/// Where the thumb rest starts on the way down the left side, as a fraction
/// of the sweep over the top.
const REST_FROM: f32 = 0.80;
const RIBS: usize = 10;

/// Where the cross-sections sit along the body: evenly spaced, with a few
/// extra close to both ends so the caps come out round instead of pointed.
fn ring_positions() -> Vec<f32> {
    const MIDDLE: usize = 10;
    let mut rings = vec![0.012, 0.035, 0.07];
    rings.extend((0..=MIDDLE).map(|i| 0.12 + 0.81 * i as f32 / MIDDLE as f32));
    rings.extend([0.965, 0.988]);
    rings
}

fn smooth(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far the thumb rest sticks out at a point along the body.
fn rest_reach(t: f32) -> f32 {
    THUMB_REST * smooth(0.08, 0.30, t) * (1.0 - smooth(0.60, 0.80, t))
}

/// A point on the shell. `t` runs from the back (0) to the front (1); `a`
/// sweeps over the top from the right edge (0) to the left edge (pi).
fn shell(t: f32, a: f32) -> V3 {
    // Rounded closed ends.
    let close = |edge: f32| (1.0 - (1.0 - (edge).clamp(0.0, 1.0)).powi(2)).sqrt();
    let ends = close(t / 0.10) * close((1.0 - t) / 0.04);
    // Outline from above: rounded back, widest behind the middle, blunt front.
    let outline = (PI * (0.10 + 0.80 * t)).sin().powf(0.45 - 0.25 * t) * ends;
    // Profile from the side: the hump sits behind the middle and the top
    // slopes down to a low front edge.
    let height = (19.0 + (HEIGHT - 19.0) * (PI * t.powf(0.80)).sin().powf(0.9)) * ends;

    let (c, s) = (a.cos(), a.sin().max(0.0));
    let (x, y);
    if c >= 0.0 {
        // Outer side: the top falls away to the right, which is what gives
        // the hand its 30 degree angle.
        let out = c.powf(0.85);
        x = RIGHT * outline * out;
        y = height * s.powf(1.05) * (1.0 - 0.34 * out);
    } else {
        // Thumb side: a tall, steep wall, with the rest flaring out below it.
        let below = ((a / PI - REST_FROM) / (1.0 - REST_FROM)).clamp(0.0, 1.0);
        x = -LEFT * outline * (-c).powf(0.55) - rest_reach(t) * ends * below.powf(1.6);
        y = height * s.powf(0.75);
    }
    // Centred on the drawing: the thumb rest makes the left side wider.
    [x + 7.0, y - HEIGHT * 0.42, (t - 0.5) * LENGTH]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Outward direction of the shell at a point.
fn normal(t: f32, a: f32) -> V3 {
    let (dt, da) = (0.01, 0.02);
    let (t, a) = (t.clamp(dt, 1.0 - dt), a.clamp(da, PI - da));
    let n = cross(sub(shell(t, a + da), shell(t, a - da)), sub(shell(t + dt, a), shell(t - dt, a)));
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
    [n[0] / len, n[1] / len, n[2] / len]
}

/// A clickable region of the model.
struct Part {
    id: u8,
    outline: Vec<V3>,
    /// Where its leader line starts, and which way the surface faces there.
    anchor: V3,
    facing: V3,
}

/// The outline of a four-sided area following the shell.
fn area(t: (f32, f32), a: (f32, f32)) -> Vec<V3> {
    const STEPS: usize = 6;
    let lerp = |r: (f32, f32), i: usize| r.0 + (r.1 - r.0) * i as f32 / STEPS as f32;
    let mut outline = Vec::new();
    outline.extend((0..STEPS).map(|i| shell(lerp(t, i), a.0)));
    outline.extend((0..STEPS).map(|i| shell(t.1, lerp(a, i))));
    outline.extend((0..STEPS).map(|i| shell(lerp(t, STEPS - i), a.1)));
    outline.extend((0..STEPS).map(|i| shell(t.0, lerp(a, STEPS - i))));
    outline
}

/// A four-sided patch following the shell.
fn patch(id: u8, t: (f32, f32), a: (f32, f32)) -> Part {
    let (tm, am) = ((t.0 + t.1) / 2.0, (a.0 + a.1) / 2.0);
    Part { id, outline: area(t, a), anchor: shell(tm, am), facing: normal(tm, am) }
}

/// A small arrowhead on the shell, pointing at its third corner.
fn arrow(id: u8, corners: [(f32, f32); 3]) -> Part {
    let outline: Vec<V3> = corners.iter().map(|&(t, a)| shell(t, a * PI)).collect();
    let (tm, am) =
        (corners.iter().map(|c| c.0).sum::<f32>() / 3.0, corners.iter().map(|c| c.1).sum::<f32>() / 3.0 * PI);
    Part { id, outline, anchor: shell(tm, am), facing: normal(tm, am) }
}

/// The centre strip between the main buttons, as a share of the sweep.
const STRIP: (f32, f32) = (0.452, 0.548);
/// Where the top turns into the thumb-side wall.
const LEFT_SHOULDER: f32 = 0.745;
const WHEEL_T: f32 = 0.80;
const WHEEL_RADIUS: f32 = 9.0;

fn wheel_centre() -> V3 {
    add(shell(WHEEL_T, PI / 2.0), [0.0, -3.5, 0.0])
}

/// A rim of the scroll wheel, `x` to one side of the centre line.
fn wheel_rim(x: f32) -> Vec<V3> {
    let c = wheel_centre();
    (0..24)
        .map(|i| {
            let angle = i as f32 / 24.0 * 2.0 * PI;
            [c[0] + x, c[1] + WHEEL_RADIUS * angle.sin(), c[2] + WHEEL_RADIUS * angle.cos()]
        })
        .collect()
}

/// The inputs of the mouse, keyed by the ids the device uses. Small parts
/// come first so they win over the big buttons they sit on.
fn parts() -> Vec<Part> {
    let top = add(wheel_centre(), [0.0, WHEEL_RADIUS, 0.0]);
    // The slim side buttons sit at the top of the thumb-side wall.
    let side = ((LEFT_SHOULDER + 0.012) * PI, (REST_FROM - 0.004) * PI);
    vec![
        arrow(0x09, [(0.885, 0.468), (0.885, 0.532), (0.935, 0.5)]),
        arrow(0x0A, [(0.722, 0.474), (0.722, 0.526), (0.690, 0.5)]),
        arrow(0x34, [(0.77, 0.578), (0.83, 0.578), (0.80, 0.64)]),
        arrow(0x35, [(0.77, 0.422), (0.83, 0.422), (0.80, 0.36)]),
        Part { id: 0x03, outline: wheel_rim(0.0), anchor: top, facing: [0.0, 1.0, 0.0] },
        patch(0x04, (0.415, 0.550), side),
        patch(0x05, (0.565, 0.700), side),
        patch(0x01, (0.55, 0.975), (STRIP.1 * PI, LEFT_SHOULDER * PI)),
        patch(0x02, (0.55, 0.975), (0.10 * PI, STRIP.0 * PI)),
    ]
}

/// Details that are part of the mouse but not remappable: the centre strip,
/// the small button behind the wheel, and the grip texture of the thumb rest.
fn details() -> Vec<Vec<V3>> {
    let along = |a: f32, from: f32, to: f32| -> Vec<V3> {
        (0..=12).map(|i| shell(from + (to - from) * i as f32 / 12.0, a * PI)).collect()
    };
    let mut lines = vec![along(STRIP.0, 0.55, 0.975), along(STRIP.1, 0.55, 0.975)];
    let mut button = area((0.600, 0.672), (0.472 * PI, 0.528 * PI));
    button.push(button[0]);
    lines.push(button);
    // Grip texture: short strokes down the thumb rest.
    let mut t = 0.15;
    while t < 0.74 {
        lines.push((0..=5).map(|i| shell(t, (REST_FROM + 0.03 + 0.15 * i as f32 / 5.0) * PI)).collect());
        t += 0.034;
    }
    lines
}

/// The light strip under the body: round the back and along the thumb rest.
fn underglow() -> Vec<V3> {
    let right: Vec<V3> = (0..=10).map(|i| shell(0.55 - 0.53 * i as f32 / 10.0, 0.0)).collect();
    let left = (0..=16).map(|i| shell(0.02 + 0.80 * i as f32 / 16.0, PI));
    right.into_iter().chain(left).collect()
}

/// Turns model space into the drawing: x right, y down, z into the page.
struct Camera {
    yaw: (f32, f32),
    pitch: (f32, f32),
    centre: Pos2,
    scale: f32,
}

impl Camera {
    fn rotate(&self, v: V3) -> V3 {
        let (sy, cy) = self.yaw;
        let (sp, cp) = self.pitch;
        let (x, z) = (v[0] * cy + v[2] * sy, -v[0] * sy + v[2] * cy);
        [x, v[1] * cp + z * sp, -v[1] * sp + z * cp]
    }

    fn project(&self, v: V3) -> Pos2 {
        let r = self.rotate(v);
        let perspective = 1.0 / (1.0 + r[2] / 700.0);
        pos2(self.centre.x + r[0] * self.scale * perspective, self.centre.y - r[1] * self.scale * perspective)
    }

    /// Whether a surface with this outward direction faces the viewer.
    fn faces(&self, n: V3) -> bool {
        self.rotate(n)[2] < 0.12
    }
}

fn inside(polygon: &[Pos2], point: Pos2) -> bool {
    let mut hit = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[j]);
        if (a.y > point.y) != (b.y > point.y) && point.x < (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x {
            hit = !hit;
        }
        j = i;
    }
    hit
}

/// Draw the blueprint and report which part the pointer is on.
pub fn blueprint(
    ui: &mut Ui,
    p: &Palette,
    view: &mut View,
    title: &str,
    callouts: &[Callout<'_>],
    lit: Option<u8>,
    height: f32,
) -> Outcome {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    if resp.dragged() {
        let delta = resp.drag_delta();
        view.yaw += delta.x * 0.008;
        view.pitch = (view.pitch + delta.y * 0.008).clamp(0.05, 1.35);
    }
    let camera = Camera {
        yaw: view.yaw.sin_cos(),
        pitch: view.pitch.sin_cos(),
        centre: rect.center() + vec2(0.0, 4.0),
        scale: (rect.width().min(rect.height() * 1.2) / 148.0).min(3.4),
    };
    let painter = ui.painter_at(rect);
    let faint = |color: Color32, alpha: f32| color.gamma_multiply(alpha);

    // Paper and grid.
    painter.rect_filled(rect, 12, p.paper);
    let step = 18.0;
    let mut x = rect.left() + step;
    while x < rect.right() {
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, p.grid));
        x += step;
    }
    let mut y = rect.top() + step;
    while y < rect.bottom() {
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, p.grid));
        y += step;
    }

    // The shell: rings across, ribs along. Lines on the far side are faint.
    let rings = ring_positions();
    let angle = |j: usize| j as f32 / RIBS as f32 * PI;
    let segment = |from: (f32, f32), to: (f32, f32)| {
        let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        let alpha = if camera.faces(normal(mid.0, mid.1)) { 0.42 } else { 0.10 };
        let ends = [camera.project(shell(from.0, from.1)), camera.project(shell(to.0, to.1))];
        painter.line_segment(ends, Stroke::new(1.0, faint(p.draft, alpha)));
    };
    for (i, &t) in rings.iter().enumerate() {
        for j in 0..=RIBS {
            if j < RIBS {
                segment((t, angle(j)), (t, angle(j + 1)));
            }
            if let Some(&next) = rings.get(i + 1) {
                segment((t, angle(j)), (next, angle(j)));
            }
        }
        // The flat underside of each ring.
        let base = [camera.project(shell(t, 0.0)), camera.project(shell(t, PI))];
        painter.line_segment(base, Stroke::new(1.0, faint(p.draft, 0.08)));
    }

    // The wheel: two rims and the tread between them.
    let (near, far) = (wheel_rim(-3.2), wheel_rim(3.2));
    for rim in [&near, &far] {
        let points: Vec<Pos2> = rim.iter().map(|v| camera.project(*v)).collect();
        painter.add(Shape::closed_line(points, Stroke::new(1.2, faint(p.draft_strong, 0.9))));
    }
    for i in (0..near.len()).step_by(3) {
        painter.line_segment(
            [camera.project(near[i]), camera.project(far[i])],
            Stroke::new(1.0, faint(p.draft_strong, 0.55)),
        );
    }

    for line in details() {
        let points: Vec<Pos2> = line.iter().map(|v| camera.project(*v)).collect();
        painter.add(Shape::line(points, Stroke::new(1.0, faint(p.draft_strong, 0.5))));
    }
    let glow: Vec<Pos2> = underglow().iter().map(|v| camera.project(*v)).collect();
    painter.add(Shape::line(glow, Stroke::new(1.6, faint(p.accent, 0.55))));

    // Parts: outline, hit-test, leader and number.
    let parts = parts();
    let pointer = resp.hover_pos();
    let mut outcome = Outcome::default();
    let projected: Vec<(Vec<Pos2>, bool)> = parts
        .iter()
        .map(|part| (part.outline.iter().map(|v| camera.project(*v)).collect(), camera.faces(part.facing)))
        .collect();
    let part_at = |at: Pos2| {
        parts
            .iter()
            .zip(&projected)
            .filter(|(part, _)| callouts.iter().any(|c| c.id == part.id))
            .find(|(_, (outline, visible))| *visible && inside(outline, at))
            .map(|(part, _)| part.id)
    };
    outcome.hovered = pointer.and_then(part_at);
    if resp.clicked() {
        // Where the press landed, which is still known if the pointer has
        // since left the drawing.
        outcome.clicked = resp.interact_pointer_pos().or(pointer).and_then(part_at);
    }
    let lit = outcome.hovered.or(lit);

    // Number markers sit on an ellipse around the model, each as close as
    // possible to the direction of its part but at least `GAP` apart.
    const GAP: f32 = 0.36;
    let shown: Vec<usize> = (0..parts.len()).filter(|i| callouts.iter().any(|c| c.id == parts[*i].id)).collect();
    let mut slots: Vec<(usize, f32)> = shown
        .iter()
        .map(|&i| {
            let d = camera.project(parts[i].anchor) - camera.centre;
            (i, d.y.atan2(d.x))
        })
        .collect();
    slots.sort_by(|a, b| a.1.total_cmp(&b.1));
    // Open the circle at its widest empty stretch, so that pushing markers
    // apart never has to work across the seam.
    if slots.len() > 1 {
        let gap_before = |k: usize| {
            let previous = if k == 0 { slots[slots.len() - 1].1 - 2.0 * PI } else { slots[k - 1].1 };
            slots[k].1 - previous
        };
        let start = (0..slots.len()).max_by(|a, b| gap_before(*a).total_cmp(&gap_before(*b))).unwrap_or(0);
        slots.rotate_left(start);
        let first = slots[0].1;
        for slot in &mut slots {
            if slot.1 < first {
                slot.1 += 2.0 * PI;
            }
        }
    }
    for _ in 0..40 {
        for k in 1..slots.len() {
            let short = GAP - (slots[k].1 - slots[k - 1].1);
            if short > 0.0 {
                slots[k - 1].1 -= short / 2.0;
                slots[k].1 += short / 2.0;
            }
        }
    }
    // Keep markers clear of the captions along the top and bottom edges.
    let field = eframe::egui::Rect::from_min_max(rect.min + vec2(20.0, 46.0), rect.max - vec2(20.0, 40.0));
    let radii = vec2(rect.width() * 0.42, rect.height() * 0.40);

    for (index, direction) in slots {
        let (part, (outline, visible)) = (&parts[index], &projected[index]);
        let Some(callout) = callouts.iter().find(|c| c.id == part.id) else { continue };
        let on = lit == Some(part.id);
        let alpha = if *visible { 1.0 } else { 0.3 };
        if on {
            painter.add(Shape::convex_polygon(outline.clone(), faint(p.accent, 0.22), Stroke::NONE));
            painter.add(Shape::closed_line(outline.clone(), Stroke::new(1.6, p.accent)));
        } else if part.id != 0x03 {
            painter.add(Shape::convex_polygon(outline.clone(), faint(p.draft_strong, 0.05 * alpha), Stroke::NONE));
            painter.add(Shape::closed_line(outline.clone(), Stroke::new(1.4, faint(p.draft_strong, alpha))));
        }

        // Leader line to the numbered marker.
        let from = camera.project(part.anchor);
        let to = field.clamp(camera.centre + vec2(direction.cos() * radii.x, direction.sin() * radii.y));
        let ink = if on { p.accent } else { faint(p.draft_strong, alpha) };
        painter.line_segment([from, to], Stroke::new(1.0, faint(ink, 0.7)));
        painter.circle_filled(from, 2.0, ink);
        painter.circle(to, 10.0, if on { p.accent } else { p.paper }, Stroke::new(1.0, ink));
        let number = if on { p.on_accent } else { ink };
        painter.text(to, Align2::CENTER_CENTER, &callout.index, mono(9.5), number);
    }

    // Title block and the read-out for the part under the pointer.
    painter.rect_stroke(rect, 12, Stroke::new(1.0, p.line), StrokeKind::Inside);
    let margin = 14.0;
    paint_caps(
        &painter,
        rect.left_bottom() + vec2(margin, -margin),
        Align2::LEFT_BOTTOM,
        title,
        10.0,
        faint(p.draft, 0.9),
    );
    paint_caps(
        &painter,
        rect.right_bottom() + vec2(-margin, -margin),
        Align2::RIGHT_BOTTOM,
        "126 × 80 × 46 mm",
        10.0,
        faint(p.draft, 0.7),
    );
    match lit.and_then(|id| callouts.iter().find(|c| c.id == id)) {
        Some(callout) => {
            let head = format!("{}  {}", callout.index, callout.name);
            let at = rect.left_top() + vec2(margin, margin);
            let label = paint_caps(&painter, at, Align2::LEFT_TOP, &head, 10.5, p.accent);
            painter.text(
                pos2(at.x, label.bottom() + 4.0),
                Align2::LEFT_TOP,
                &callout.value,
                regular(14.0),
                p.draft_strong,
            );
        }
        None => {
            let at = rect.left_top() + vec2(margin, margin);
            paint_caps(
                &painter,
                at,
                Align2::LEFT_TOP,
                "Click a part to rebind · drag to rotate",
                10.0,
                faint(p.draft, 0.9),
            );
        }
    }

    if outcome.hovered.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    } else if resp.hovered() {
        ui.ctx().set_cursor_icon(if resp.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    outcome
}
