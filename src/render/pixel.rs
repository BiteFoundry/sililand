//! Dot drawing shared by the Braille and Half-block surfaces. The camera
//! maps world points to canvas cells exactly as on the Box surface; the
//! `sx × sy` dots per cell apply only here, so the same cell holds the same
//! item on every surface.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::FrameContext;
use super::box_tui::{Tone, put_text, symbol_text};
use super::geom::{gate_outline, lead_ins, marker_outline};
use super::labels::LabelPlacer;
use crate::ir::DesignRef;
use crate::phys::die_map::ROW_CHUNK;
use crate::phys::{DieMap, die_blend};
use crate::scene::{
    Camera, LayerLookup, Point, Primitive, Rgba, Scene, SceneItem, SceneSortScratch,
};

/// Background behind the opaque pixel surfaces (Half-block, graphics).
pub(super) const BACKGROUND: Rgba = Rgba::rgb(14, 16, 22);

/// The optical die's outermost pixels or dots, setting it off the background.
const DIE_BEVEL: Rgba = Rgba::rgb(0x26, 0x30, 0x44);

/// Least alpha of the trace a thin physical shape leaves when its fill
/// covers nothing.
pub(super) const TRACE_ALPHA: u8 = 24;

/// How far the optical die view replaces the CAD shapes in this frame:
/// `0.0` unless `ctx` allows it, the scene has a die map and every physical
/// layer shows at full opacity, so a hidden or faded layer never lingers in
/// the die's colours.
pub(super) fn die_mix(scene: &Scene, camera: &Camera, area: Rect, ctx: FrameContext) -> f32 {
    let all_physical_full = scene
        .layers
        .iter()
        .filter(|l| l.id.is_physical())
        .all(|l| l.visible && l.opacity == 255);
    match &scene.die_map {
        Some(die) if ctx.die_view && all_physical_full => die_blend(die.bounds, camera, area),
        _ => 0.0,
    }
}

/// Dots `lo..hi` have their centres in `a..b`.
fn dot_span(a: f64, b: f64) -> (i32, i32) {
    ((a - 0.5).ceil() as i32, (b - 0.5).ceil() as i32)
}

/// Whether [`die_dots`] hands `put` every dot of the `w × h` canvas.
pub(super) fn die_covers((x0, y0, x1, y1): (f64, f64, f64, f64), (w, h): (i32, i32)) -> bool {
    let ((c0, c1), (r0, r1)) = (dot_span(x0, x1), dot_span(y0, y1));
    c0 <= 0 && r0 <= 0 && c1 >= w && r1 >= h
}

/// Hands `put` the dots of a `w × h` canvas whose centre lies on the die
/// projected to `x0..x1 × y0..y1` dots, each once, in runs along a row from
/// `(x, y)`: the die's shade at each centre's place on the whole, unclipped
/// die, or [`DIE_BEVEL`] on the die's outermost dots. The interior is shaded
/// in [`ROW_CHUNK`] columns at a time, row after row, on the stack.
pub(super) fn die_dots(
    die: &DieMap,
    (x0, y0, x1, y1): (f64, f64, f64, f64),
    (w, h): (i32, i32),
    mut put: impl FnMut(i32, i32, &[Rgba]),
) {
    let ((c0, c1), (r0, r1)) = (dot_span(x0, x1), dot_span(y0, y1));
    let (cols, rows) = (c0.max(0)..c1.min(w), r0.max(0)..r1.min(h));
    if cols.is_empty() || rows.is_empty() {
        return;
    }
    let bevel = [DIE_BEVEL; ROW_CHUNK];
    let run = |x: i32, end: i32| (end - x).min(ROW_CHUNK as i32) as usize;
    // The die's first and last row and column, once each where they meet or
    // are one; clipped ones are not drawn.
    let ends = |a: i32, b: i32| std::iter::once(a).chain((b - 1 > a).then_some(b - 1));
    for y in ends(r0, r1).filter(|y| rows.contains(y)) {
        for x in cols.clone().step_by(ROW_CHUNK) {
            put(x, y, &bevel[..run(x, cols.end)]);
        }
    }
    let mid = (r0 + 1).max(rows.start)..(r1 - 1).min(rows.end);
    for x in ends(c0, c1).filter(|x| cols.contains(x)) {
        for y in mid.clone() {
            put(x, y, &bevel[..1]);
        }
    }
    let inner = (c0 + 1).max(cols.start)..(c1 - 1).min(cols.end);
    let (du, dv) = (1.0 / (x1 - x0), 1.0 / (y1 - y0));
    for x in inner.clone().step_by(ROW_CHUNK) {
        let mut columns = die.columns((f64::from(x) + 0.5 - x0) * du, du, run(x, inner.end));
        for y in mid.clone() {
            put(x, y, columns.shade(((f64::from(y) + 0.5 - y0) * dv) as f32));
        }
    }
}

/// The tone and layer opacity `item` is drawn with on the pixel surfaces.
/// Analysis overlays keep their colour while another item is selected.
/// Under the optical die view (`die_mix > 0`) physical shapes fade, filled
/// ones to 15 % and outlines to 45 %; the selection and labels do not.
pub(super) fn item_style(
    item: &SceneItem,
    highlight: Option<DesignRef>,
    layer_op: u8,
    die_mix: f32,
) -> (Tone, u8) {
    let tone = match Tone::of(item.design_ref, highlight) {
        Tone::Dim if item.layer.is_overlay() => Tone::Normal,
        t => t,
    };
    let fade = match &item.primitive {
        _ if !item.layer.is_physical() || tone == Tone::Bright => 1.0,
        Primitive::Label { .. } => 1.0,
        Primitive::Rect { fill: Some(_), .. } | Primitive::Polygon { fill: Some(_), .. } => {
            1.0 - 0.85 * die_mix
        }
        _ => 1.0 - 0.55 * die_mix,
    };
    (tone, (f32::from(layer_op) * fade + 0.5) as u8)
}

/// `c` with its alpha scaled by `k` in `0..=1`.
pub(super) fn faded(c: Rgba, k: f32) -> Rgba {
    Rgba {
        a: (f32::from(c.a) * k + 0.5) as u8,
        ..c
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ink {
    pub color: Rgba,
    pub bold: bool,
}

impl Ink {
    pub(super) fn new(tone: Tone, c: Rgba) -> Self {
        Self {
            color: tone.rgba(c),
            bold: tone == Tone::Bright,
        }
    }

    fn fill(tone: Tone, c: Rgba) -> Self {
        Self {
            color: tone.fill_rgba(c),
            bold: false,
        }
    }
}

/// A grid of dots, `sx × sy` per canvas cell, origin at the canvas corner.
pub(super) trait Canvas {
    /// Whether filled rects and symbols are painted. Braille dots would bury
    /// everything inside a filled block, so it draws outlines only.
    const FILLS: bool;

    fn bounds(&self) -> (i32, i32);
    fn plot(&mut self, x: i32, y: i32, ink: Ink);

    /// Plots the dots `x0..=x1` of row `y`.
    fn fill_span(&mut self, y: i32, x0: i32, x1: i32, ink: Ink) {
        for x in x0..=x1 {
            self.plot(x, y, ink);
        }
    }
}

/// Buffers [`Pen::fill`] reuses from one polygon and scanline to the next.
#[derive(Debug, Default)]
pub(super) struct PenScratch {
    dots: Vec<(f64, f64)>,
    crossings: Vec<f64>,
}

pub(super) struct Pen<'a, C> {
    pub canvas: &'a mut C,
    pub camera: &'a Camera,
    pub sx: f64,
    pub sy: f64,
    pub scratch: &'a mut PenScratch,
}

/// A gate's text, cut to fit between its borders, at its first area-local
/// cell; drawn on the cell layer after the dots.
#[derive(Debug)]
pub(super) struct SymbolText {
    col: i32,
    row: i32,
    text: &'static str,
    style: Style,
}

/// Buffers a pixel surface keeps from frame to frame for [`draw_scene`].
#[derive(Debug, Default)]
pub(super) struct PixelScratch {
    pub visible: Vec<(i32, usize)>,
    pub sort: SceneSortScratch,
    pub pen: PenScratch,
    pub placer: LabelPlacer,
    pub symbols: Vec<SymbolText>,
}

impl PixelScratch {
    /// Writes the gate texts of the last [`draw_scene`] into `buf`.
    pub(super) fn draw_symbol_texts(&self, area: Rect, buf: &mut Buffer) {
        for s in &self.symbols {
            put_text(area, buf, (s.col, s.row), s.text, s.style);
        }
    }
}

impl<C: Canvas> Pen<'_, C> {
    fn dot(&self, p: Point) -> (f64, f64) {
        let (x, y) = self.camera.world_to_screen(p);
        (x * self.sx, y * self.sy)
    }

    pub(super) fn line(&mut self, a: Point, b: Point, ink: Ink) {
        self.segment(self.dot(a), self.dot(b), ink);
    }

    /// Bresenham line between the dots holding `a` and `b` (dot coordinates
    /// rounded down).
    fn segment(&mut self, a: (f64, f64), b: (f64, f64), ink: Ink) {
        let (bw, bh) = self.canvas.bounds();
        if bw <= 0 || bh <= 0 {
            return;
        }
        // Clip to the canvas dots [0, bw) x [0, bh) before rounding down, so
        // far off-screen ends of a zoomed-in line keep its slope and never
        // overflow i32. The clamp only absorbs the clip's rounding.
        let below = |n: i32| f64::from(n).next_down();
        let Some((a, b)) = clip_segment(a, b, below(bw), below(bh)) else {
            return;
        };
        let dot = |(x, y): (f64, f64)| {
            (
                (x.floor() as i32).clamp(0, bw - 1),
                (y.floor() as i32).clamp(0, bh - 1),
            )
        };
        let ((mut x, mut y), (ex, ey)) = (dot(a), dot(b));
        let (dx, dy) = ((ex - x).abs(), -(ey - y).abs());
        let (step_x, step_y) = ((ex - x).signum(), (ey - y).signum());
        let mut err = dx + dy;
        loop {
            self.canvas.plot(x, y, ink);
            if x == ex && y == ey {
                return;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += step_x;
            }
            if e2 <= dx {
                err += dx;
                y += step_y;
            }
        }
    }

    /// A bus is a second line one dot below (horizontal runs) or right
    /// (vertical runs) of the first.
    pub(super) fn polyline(&mut self, points: &[Point], thick: bool, ink: Ink) {
        for seg in points.windows(2) {
            let (a, b) = (self.dot(seg[0]), self.dot(seg[1]));
            self.segment(a, b, ink);
            if thick {
                let run = |p: f64, q: f64| (q.floor() - p.floor()).abs();
                let (ox, oy) = if run(a.0, b.0) >= run(a.1, b.1) {
                    (0.0, 1.0)
                } else {
                    (1.0, 0.0)
                };
                self.segment((a.0 + ox, a.1 + oy), (b.0 + ox, b.1 + oy), ink);
            }
        }
    }

    /// Outline of the polygon `points`, closed by one edge back to the first
    /// point unless the last point already repeats it.
    pub(super) fn polygon_outline(&mut self, points: &[Point], ink: Ink) {
        self.polyline(points, false, ink);
        if let (Some(&first), Some(&last)) = (points.first(), points.last())
            && first != last
        {
            self.line(last, first, ink);
        }
    }

    /// Rectangle outline; a double border adds a second outline inset by
    /// half a cell.
    pub(super) fn rect(&mut self, min: Point, max: Point, double: bool, ink: Ink) {
        let ((ax, ay), (bx, by)) = (self.dot(min), self.dot(max));
        let (x0, y0, x1, y1) = (ax.min(bx), ay.min(by), ax.max(bx), ay.max(by));
        let (ix, iy) = (
            (self.sx / 2.0).trunc().max(1.0),
            (self.sy / 2.0).trunc().max(1.0),
        );
        self.frame(x0, y0, x1, y1, ink);
        if double && x1 - x0 > 2.0 * ix && y1 - y0 > 2.0 * iy {
            self.frame(x0 + ix, y0 + iy, x1 - ix, y1 - iy, ink);
        }
    }

    /// The edges `(x0, y0)` → `(x1, y0)` → `(x1, y1)` → `(x0, y1)` → back,
    /// each drawn as [`Pen::segment`] draws it. A frame inside the canvas
    /// needs no clipping, so its edges are plotted as dot runs directly.
    fn frame(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, ink: Ink) {
        let (bw, bh) = self.canvas.bounds();
        let inside =
            |x: f64, y: f64| (0.0..f64::from(bw)).contains(&x) && (0.0..f64::from(bh)).contains(&y);
        if !(inside(x0, y0) && inside(x1, y1)) {
            self.segment((x0, y0), (x1, y0), ink);
            self.segment((x1, y0), (x1, y1), ink);
            self.segment((x1, y1), (x0, y1), ink);
            self.segment((x0, y1), (x0, y0), ink);
            return;
        }
        let dot = |v: f64, n: i32| (v.floor() as i32).clamp(0, n - 1);
        // An unclipped `segment` from `a` ends at `a + (b - a)`, which can
        // round a hair off `b`.
        let run = |a: f64, b: f64, n: i32| {
            let (p, q) = (dot(a, n), dot(a + (b - a), n));
            p.min(q)..=p.max(q)
        };
        let (c0, c1, r0, r1) = (dot(x0, bw), dot(x1, bw), dot(y0, bh), dot(y1, bh));
        let top = run(x0, x1, bw);
        self.canvas.fill_span(r0, *top.start(), *top.end(), ink);
        for y in run(y0, y1, bh) {
            self.canvas.plot(c1, y, ink);
        }
        let bottom = run(x1, x0, bw);
        self.canvas
            .fill_span(r1, *bottom.start(), *bottom.end(), ink);
        for y in run(y1, y0, bh) {
            self.canvas.plot(c0, y, ink);
        }
    }

    #[cfg(test)]
    pub(super) fn fill_rect(&mut self, min: Point, max: Point, ink: Ink) {
        self.fill_rect_hit(min, max, ink);
    }

    /// Fills the axis-aligned rect `min`..`max` dot for dot as [`Pen::fill`]
    /// fills its four corners: rows whose centre lies between the two edges,
    /// columns whose centre lies between the two sides. Tells whether any
    /// dot was filled.
    fn fill_rect_hit(&mut self, min: Point, max: Point, ink: Ink) -> bool {
        let (bw, bh) = self.canvas.bounds();
        let ((ax, ay), (bx, by)) = (self.dot(min), self.dot(max));
        let row_min = (ay.min(by).floor() as i32).max(0);
        let row_max = (ay.max(by).ceil() as i32).min(bh - 1);
        let c0 = ((ax.min(bx) - 0.5).ceil() as i32).max(0);
        let c1 = ((ax.max(bx) - 0.5).floor() as i32).min(bw - 1);
        let mut hit = false;
        for row in row_min..=row_max {
            let yc = f64::from(row) + 0.5;
            if (ay <= yc) != (by <= yc) {
                self.canvas.fill_span(row, c0, c1, ink);
                hit |= c0 <= c1;
            }
        }
        hit
    }

    /// Even-odd scanline fill of a closed polygon, sampled at dot centres and
    /// clamped to canvas dot bounds.
    pub(super) fn fill(&mut self, poly: &[Point], ink: Ink) {
        self.fill_hit(poly, ink);
    }

    /// [`Pen::fill`], telling whether any dot was filled.
    fn fill_hit(&mut self, poly: &[Point], ink: Ink) -> bool {
        let (bw, bh) = self.canvas.bounds();
        if bw <= 0 || bh <= 0 || poly.len() < 3 {
            return false;
        }
        let PenScratch { dots, crossings } = &mut self.scratch;
        dots.clear();
        dots.extend(poly.iter().map(|&p| {
            let (x, y) = self.camera.world_to_screen(p);
            (x * self.sx, y * self.sy)
        }));
        if dots.first() != dots.last() {
            dots.push(dots[0]);
        }
        let (lo, hi) = dots.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            (lo.min(p.1), hi.max(p.1))
        });
        let row_min = (lo.floor() as i32).max(0);
        let row_max = (hi.ceil() as i32).min(bh - 1);
        let mut hit = false;
        for row in row_min..=row_max {
            let yc = f64::from(row) + 0.5;
            crossings.clear();
            crossings.extend(
                dots.windows(2)
                    .filter(|s| (s[0].1 <= yc) != (s[1].1 <= yc))
                    .map(|s| s[0].0 + (yc - s[0].1) / (s[1].1 - s[0].1) * (s[1].0 - s[0].0)),
            );
            crossings.sort_by(f64::total_cmp);
            for [x0, x1] in crossings.as_chunks::<2>().0 {
                let c0 = ((x0 - 0.5).ceil() as i32).max(0);
                let c1 = ((x1 - 0.5).floor() as i32).min(bw - 1);
                self.canvas.fill_span(row, c0, c1, ink);
                hit |= c0 <= c1;
            }
        }
        hit
    }
}

/// Liang-Barsky: the part of `a`–`b` inside `[0, w] × [0, h]`, or `None`
/// when no part is or a coordinate is not finite.
fn clip_segment(
    (x0, y0): (f64, f64),
    (x1, y1): (f64, f64),
    w: f64,
    h: f64,
) -> Option<((f64, f64), (f64, f64))> {
    if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let dx = x1 - x0;
    let dy = y1 - y0;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    let checks = [(-dx, x0), (dx, w - x0), (-dy, y0), (dy, h - y0)];
    for (p, q) in checks {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    Some(((x0 + t0 * dx, y0 + t0 * dy), (x0 + t1 * dx, y0 + t1 * dy)))
}

/// Draws the visible items of `scene` but labels as dots into `canvas`,
/// `sx × sy` dots per cell of `area`, keeps the gate texts in
/// `scratch.symbols` and reserves their cells in `scratch.placer`, then
/// returns the layer lookup to place the labels with. `scratch` also holds
/// the visible item list and the fill buffers.
///
/// Canvases that fill (Half-block) also draw the optical die view, so their
/// labels are placed as on an optical surface, and fade out the outline of
/// small physical shapes; a thin one whose fill hits no dot centre leaves a
/// one-dot trace instead.
pub(super) fn draw_scene<C: Canvas>(
    scene: &Scene,
    camera: &Camera,
    highlight: Option<DesignRef>,
    (area, (sx, sy)): (Rect, (f64, f64)),
    ctx: FrameContext,
    canvas: &mut C,
    scratch: &mut PixelScratch,
) -> LayerLookup {
    let view = camera.viewport_aabb(f64::from(area.width), f64::from(area.height));
    let mut pen = Pen {
        canvas,
        camera,
        sx,
        sy,
        scratch: &mut scratch.pen,
    };
    let die_mix = if C::FILLS {
        die_mix(scene, camera, area, ctx)
    } else {
        0.0
    };
    if let Some(die) = scene.die_map.as_deref().filter(|_| die_mix > 0.0) {
        let a = (die_mix * 255.0 + 0.5) as u8;
        let (x0, y0) = pen.dot(Point::new(die.bounds.min_x, die.bounds.min_y));
        let (x1, y1) = pen.dot(Point::new(die.bounds.max_x, die.bounds.max_y));
        die_dots(die, (x0, y0, x1, y1), pen.canvas.bounds(), |x, y, run| {
            for (x, &c) in (x..).zip(run) {
                let color = Rgba { a, ..c };
                pen.canvas.plot(x, y, Ink { color, bold: false });
            }
        });
    }
    scratch.placer.reset(area, C::FILLS);
    scratch.symbols.clear();
    let layers =
        scene.visible_items_into_with_scratch(view, &mut scratch.visible, &mut scratch.sort);
    for &(_, idx) in &scratch.visible {
        let item = &scene.items[idx];
        let (tone, layer_op) = item_style(item, highlight, layers.opacity(item.layer), die_mix);
        let ink = |c: Rgba| Ink::new(tone, c.with_opacity(layer_op));
        // How much of a filled physical shape's outline shows at `short`
        // dots across: none under 1.2, fading in up to 3.6.
        let cad = C::FILLS && item.layer.is_physical() && tone != Tone::Bright;
        let outline = |filled: bool, short: f64| {
            if cad && filled {
                ((short as f32 - 1.2) / 2.4).clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        let scaled = |ink: Ink, k: f32| Ink {
            color: faded(ink.color, k),
            ..ink
        };
        // The fill ink of a live shape, at least [`TRACE_ALPHA`], for a trace.
        let trace = |fill: Rgba, ink: Ink| {
            (fill.a > 0 && layer_op > 0).then_some(Ink {
                color: Rgba {
                    a: ink.color.a.max(TRACE_ALPHA),
                    ..ink.color
                },
                bold: false,
            })
        };
        match &item.primitive {
            Primitive::Rect {
                min,
                max,
                fill,
                stroke,
                double_border,
            } => {
                let fill = fill.filter(|_| C::FILLS);
                let fill_ink = fill.map(|f| Ink::fill(tone, f.with_opacity(layer_op)));
                let hit = fill_ink.is_some_and(|ink| pen.fill_rect_hit(*min, *max, ink));
                let ((ax, ay), (bx, by)) = (pen.dot(*min), pen.dot(*max));
                let (w, h) = ((bx - ax).abs(), (by - ay).abs());
                let k = outline(fill.is_some(), w.min(h));
                if k > 0.0 {
                    pen.rect(*min, *max, *double_border, scaled(ink(*stroke), k));
                } else if let Some(t) = fill.zip(fill_ink).and_then(|(f, i)| trace(f, i))
                    && !hit
                {
                    // Along the centreline of the long side.
                    let (mx, my) = ((ax + bx) / 2.0, (ay + by) / 2.0);
                    if w >= h {
                        pen.segment((ax, my), (bx, my), t);
                    } else {
                        pen.segment((mx, ay), (mx, by), t);
                    }
                }
            }
            Primitive::Polygon {
                points,
                fill,
                stroke,
            } => {
                if points.len() >= 2 {
                    let fill = fill.filter(|_| C::FILLS);
                    let fill_ink = fill.map(|f| Ink::fill(tone, f.with_opacity(layer_op)));
                    let hit = fill_ink.is_some_and(|ink| pen.fill_hit(points, ink));
                    let (lo, hi) = points.iter().map(|&p| pen.dot(p)).fold(
                        ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN)),
                        |(lo, hi), (x, y)| ((lo.0.min(x), lo.1.min(y)), (hi.0.max(x), hi.1.max(y))),
                    );
                    let k = outline(fill.is_some(), (hi.0 - lo.0).min(hi.1 - lo.1));
                    if k > 0.0 {
                        pen.polygon_outline(points, scaled(ink(*stroke), k));
                    } else if let Some(t) = fill.zip(fill_ink).and_then(|(f, i)| trace(f, i))
                        && !hit
                    {
                        // Along the polygon's own path, bends included.
                        pen.polygon_outline(points, t);
                    }
                }
            }
            Primitive::Polyline {
                points,
                is_bus,
                stroke,
            } => pen.polyline(points, *is_bus, ink(*stroke)),
            Primitive::Marker { pos, kind, color } => {
                let (outline, filled) = marker_outline(*pos, *kind);
                if filled {
                    pen.fill(&outline, ink(*color));
                }
                pen.polyline(&outline, false, ink(*color));
            }
            Primitive::Label { .. } => {}
            Primitive::Symbol(sym) => {
                let outline = gate_outline(sym.kind, sym.min, sym.max);
                if let Some(fill) = sym.fill.filter(|_| C::FILLS) {
                    pen.fill(&outline[0], Ink::fill(tone, fill.with_opacity(layer_op)));
                }
                for part in &outline {
                    pen.polyline(part, false, ink(sym.stroke));
                }
                for (a, b) in lead_ins(
                    &outline,
                    sym.min,
                    sym.max,
                    &sym.pin_ys_left,
                    &sym.pin_ys_right,
                ) {
                    pen.line(a, b, ink(sym.stroke));
                }
                let sc = sym.stroke.with_opacity(layer_op);
                let sc = if sc.a < 255 {
                    sc.blend_over(BACKGROUND)
                } else {
                    sc
                };
                let (col, row, text) = symbol_text(camera, sym);
                if !text.is_empty() {
                    scratch
                        .placer
                        .reserve_symbol_text(col, col + text.chars().count() as i32, row);
                    scratch.symbols.push(SymbolText {
                        col,
                        row,
                        text,
                        style: tone.style(sc),
                    });
                }
            }
        }
    }
    layers
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::ModuleId;
    use crate::scene::{LayerId, MarkerKind, SceneItem};

    struct Grid(Vec<(i32, i32)>);

    impl Canvas for Grid {
        const FILLS: bool = true;

        fn bounds(&self) -> (i32, i32) {
            (40, 24)
        }

        fn plot(&mut self, x: i32, y: i32, _: Ink) {
            self.0.push((x, y));
        }
    }

    fn plotted(camera: &Camera, draw: impl FnOnce(&mut Pen<'_, Grid>)) -> Vec<(i32, i32)> {
        let mut grid = Grid(Vec::new());
        let mut scratch = PenScratch::default();
        draw(&mut Pen {
            canvas: &mut grid,
            camera,
            sx: 2.0,
            sy: 4.0,
            scratch: &mut scratch,
        });
        grid.0
    }

    #[test]
    fn fill_rect_plots_the_dots_the_scanline_fill_plots() {
        let ink = Ink {
            color: BACKGROUND,
            bold: false,
        };
        let cameras = [
            Camera::default(),
            Camera {
                offset_x: -1.3,
                offset_y: 2.7,
                zoom: 0.37,
            },
            Camera {
                offset_x: 5.25,
                offset_y: -0.5,
                zoom: 3.0,
            },
        ];
        let rects = [
            ((1.0, 1.0), (9.0, 6.0)),
            ((9.3, 6.6), (1.2, 0.4)),     // max before min
            ((-5.0, -3.0), (50.0, 40.0)), // past every canvas edge
            ((2.0, 3.0), (7.0, 3.0)),     // zero height
            ((2.25, 1.75), (2.75, 2.5)),  // inside one cell
        ];
        let mut total = 0;
        for camera in &cameras {
            for ((ax, ay), (bx, by)) in rects {
                let (a, b) = (Point::new(ax, ay), Point::new(bx, by));
                let corners = [a, Point::new(b.x, a.y), b, Point::new(a.x, b.y), a];
                let scan = plotted(camera, |pen| pen.fill(&corners, ink));
                let rect = plotted(camera, |pen| pen.fill_rect(a, b, ink));
                assert_eq!(rect, scan, "{a:?}..{b:?} through {camera:?}");
                total += scan.len();
            }
        }
        assert!(total > 1000, "{total} dots");
    }

    #[test]
    fn draw_scene_keeps_its_buffers_from_frame_to_frame() {
        let mut scene = Scene::new(ModuleId(0), "top");
        scene.push(SceneItem {
            layer: LayerId::PORTS,
            design_ref: None,
            primitive: Primitive::Marker {
                pos: Point::new(5.0, 3.0),
                kind: MarkerKind::Via,
                color: Rgba::rgb(240, 140, 210),
            },
        });
        let mut scratch = PixelScratch::default();
        let mut frame = || {
            let mut grid = Grid(Vec::new());
            let area = Rect::new(0, 0, 20, 6);
            draw_scene(
                &scene,
                &Camera::default(),
                None,
                (area, (2.0, 4.0)),
                FrameContext::default(),
                &mut grid,
                &mut scratch,
            );
            let PixelScratch { visible, pen, .. } = &scratch;
            // The fill ran: both buffers hold an allocation to keep.
            assert!(!pen.dots.is_empty() && pen.crossings.capacity() > 0);
            (
                grid.0,
                [
                    visible.as_ptr().addr(),
                    pen.dots.as_ptr().addr(),
                    pen.crossings.as_ptr().addr(),
                ],
            )
        };
        let first = frame();
        assert_eq!(frame(), first);
    }

    /// `die_dots` hands over each dot the single per-pixel loop drew (every
    /// canvas dot whose centre is on the die) exactly once: the bevel on the
    /// die's outermost dots, its shade within 1 LSB inside.
    #[test]
    fn die_dots_hand_over_each_dot_on_the_die_once() {
        use crate::phys::DieTile;
        use crate::scene::Aabb;
        let die = DieMap {
            bounds: Aabb::new(0.0, 0.0, 1.0, 1.0),
            width: 3,
            height: 2,
            tiles: (0..6u8)
                .map(|i| DieTile {
                    density: 40 + i * 30,
                    stack_height: i * 40,
                    anisotropy: -60 + i as i8 * 20,
                    grating: 200 - i * 30,
                })
                .collect(),
        };
        for ((w, h), (x0, y0, x1, y1)) in [
            ((8, 6), (1.2, 0.6, 6.7, 5.1)),
            ((8, 6), (1.2, 1.2, 1.8, 1.8)),
            ((8, 6), (1.2, 0.6, 1.8, 5.4)),
            ((8, 6), (0.6, 1.2, 6.4, 1.8)),
            ((8, 6), (2.2, 1.2, 3.8, 2.8)),
            ((8, 6), (-2.0, -1.5, 6.0, 4.5)),
            ((8, 6), (3.0, 2.0, 12.0, 9.0)),
            ((8, 6), (9.0, 1.0, 12.0, 3.0)),
            ((8, 6), (1.0, 1.0, 1.2, 1.2)),
            ((600, 5), (-3.0, 0.5, 590.0, 4.5)),
        ] {
            let mut got = vec![None; (w * h) as usize];
            die_dots(&die, (x0, y0, x1, y1), (w, h), |x, y, run| {
                for (x, &c) in (x..).zip(run) {
                    let dot = got[(y * w + x) as usize].replace(c);
                    assert!(dot.is_none(), "({x}, {y}) twice on {x0}..{x1}");
                }
            });
            let span = |a: f64, b: f64| (a - 0.5).ceil() as i32..(b - 0.5).ceil() as i32;
            let (cols, rows) = (span(x0, x1), span(y0, y1));
            for (at, got) in got.into_iter().enumerate() {
                let (x, y) = (at as i32 % w, at as i32 / w);
                let edge = [cols.start, cols.end - 1].contains(&x)
                    || [rows.start, rows.end - 1].contains(&y);
                let want = (cols.contains(&x) && rows.contains(&y)).then(|| match edge {
                    true => DIE_BEVEL,
                    false => die.shade_uv(
                        ((f64::from(x) + 0.5 - x0) / (x1 - x0)) as f32,
                        ((f64::from(y) + 0.5 - y0) / (y1 - y0)) as f32,
                    ),
                });
                let near = |a: Rgba, b: Rgba| {
                    [a.r.abs_diff(b.r), a.g.abs_diff(b.g), a.b.abs_diff(b.b)] <= [1; 3]
                };
                let ok = match (got, want) {
                    (Some(g), Some(c)) => near(g, c) && (!edge || g == c),
                    (g, c) => g.is_none() && c.is_none(),
                };
                assert!(
                    ok,
                    "({x}, {y}) {got:?}, not {want:?}, on {x0}..{x1} x {y0}..{y1}"
                );
            }
        }
    }
}
