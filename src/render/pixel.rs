//! Dot drawing shared by the Braille and Half-block surfaces. The camera
//! maps world points to canvas cells exactly as on the Box surface; the
//! `sx × sy` dots per cell apply only here, so the same cell holds the same
//! item on every surface.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::box_tui::{Tone, draw_label};
use super::geom::{gate_outline, lead_ins, marker_outline};
use crate::ir::DesignRef;
use crate::scene::{Anchor, Camera, Point, Primitive, Rgba, Scene};

/// Background behind the opaque pixel surfaces (Half-block, graphics).
pub(super) const BACKGROUND: Rgba = Rgba::rgb(14, 16, 22);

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

/// Buffers a pixel surface keeps from frame to frame for [`draw_scene`].
#[derive(Debug, Default)]
pub(super) struct PixelScratch {
    pub visible: Vec<(i32, usize)>,
    pub pen: PenScratch,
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

    /// Fills the axis-aligned rect `min`..`max` dot for dot as [`Pen::fill`]
    /// fills its four corners: rows whose centre lies between the two edges,
    /// columns whose centre lies between the two sides.
    pub(super) fn fill_rect(&mut self, min: Point, max: Point, ink: Ink) {
        let (bw, bh) = self.canvas.bounds();
        let ((ax, ay), (bx, by)) = (self.dot(min), self.dot(max));
        let row_min = (ay.min(by).floor() as i32).max(0);
        let row_max = (ay.max(by).ceil() as i32).min(bh - 1);
        let c0 = ((ax.min(bx) - 0.5).ceil() as i32).max(0);
        let c1 = ((ax.max(bx) - 0.5).floor() as i32).min(bw - 1);
        for row in row_min..=row_max {
            let yc = f64::from(row) + 0.5;
            if (ay <= yc) != (by <= yc) {
                self.canvas.fill_span(row, c0, c1, ink);
            }
        }
    }

    /// Even-odd scanline fill of a closed polygon, sampled at dot centres and
    /// clamped to canvas dot bounds.
    pub(super) fn fill(&mut self, poly: &[Point], ink: Ink) {
        let (bw, bh) = self.canvas.bounds();
        if bw <= 0 || bh <= 0 || poly.len() < 3 {
            return;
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
            }
        }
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

/// Text drawn on the cell layer after the dots, so it stays legible.
pub(super) struct Text<'a> {
    pos: Point,
    text: &'a str,
    anchor: Anchor,
    style: Style,
}

/// Draws the visible items of `scene` as dots into `canvas` and returns the
/// labels and gate texts to overlay with [`draw_texts`]. `scratch` holds the
/// visible item list and the fill buffers.
pub(super) fn draw_scene<'s, C: Canvas>(
    scene: &'s Scene,
    camera: &Camera,
    highlight: Option<DesignRef>,
    area: Rect,
    (sx, sy): (f64, f64),
    canvas: &mut C,
    scratch: &mut PixelScratch,
) -> Vec<Text<'s>> {
    let view = camera.viewport_aabb(f64::from(area.width), f64::from(area.height));
    let mut pen = Pen {
        canvas,
        camera,
        sx,
        sy,
        scratch: &mut scratch.pen,
    };
    let mut texts = Vec::new();
    let layers = scene.visible_items_into(view, &mut scratch.visible);
    for &(_, idx) in &scratch.visible {
        let item = &scene.items[idx];
        let layer_op = layers.opacity(item.layer);
        let tone = Tone::of(item.design_ref, highlight);
        let ink = |c: Rgba| Ink::new(tone, c.with_opacity(layer_op));
        match &item.primitive {
            Primitive::Rect {
                min,
                max,
                fill,
                stroke,
                double_border,
            } => {
                if let Some(fill) = fill.filter(|_| C::FILLS) {
                    pen.fill_rect(*min, *max, Ink::fill(tone, fill.with_opacity(layer_op)));
                }
                pen.rect(*min, *max, *double_border, ink(*stroke));
            }
            Primitive::Polygon {
                points,
                fill,
                stroke,
            } => {
                if points.len() >= 2 {
                    if let Some(fill) = fill.filter(|_| C::FILLS) {
                        pen.fill(points, Ink::fill(tone, fill.with_opacity(layer_op)));
                    }
                    pen.polygon_outline(points, ink(*stroke));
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
            Primitive::Label {
                pos,
                text,
                anchor,
                color,
            } => {
                let c = color.with_opacity(layer_op);
                let c = if c.a < 255 {
                    c.blend_over(BACKGROUND)
                } else {
                    c
                };
                texts.push(Text {
                    pos: *pos,
                    text,
                    anchor: *anchor,
                    style: tone.style(c),
                });
            }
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
                texts.push(Text {
                    pos: Point::new((sym.min.x + sym.max.x) * 0.5, (sym.min.y + sym.max.y) * 0.5),
                    text: sym.kind.symbol_text(),
                    anchor: Anchor::Center,
                    style: tone.style(sc),
                });
            }
        }
    }
    texts
}

pub(super) fn draw_texts(camera: &Camera, area: Rect, buf: &mut Buffer, texts: &[Text]) {
    for t in texts {
        draw_label(camera, area, buf, t.pos, t.text, t.anchor, t.style);
    }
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
                area,
                (2.0, 4.0),
                &mut grid,
                &mut scratch,
            );
            let PixelScratch { visible, pen } = &scratch;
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
}
