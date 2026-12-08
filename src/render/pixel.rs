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
}

pub(super) struct Pen<'a, C> {
    pub canvas: &'a mut C,
    pub camera: &'a Camera,
    pub sx: f64,
    pub sy: f64,
}

impl<C: Canvas> Pen<'_, C> {
    fn dot(&self, p: Point) -> (f64, f64) {
        let (x, y) = self.camera.world_to_screen(p);
        (x * self.sx, y * self.sy)
    }

    fn dot_i(&self, p: Point) -> (i32, i32) {
        let (x, y) = self.dot(p);
        (x.floor() as i32, y.floor() as i32)
    }

    pub(super) fn line(&mut self, a: Point, b: Point, ink: Ink) {
        self.bresenham(self.dot_i(a), self.dot_i(b), ink);
    }

    fn bresenham(&mut self, (x0, y0): (i32, i32), (x1, y1): (i32, i32), ink: Ink) {
        let (bw, bh) = self.canvas.bounds();
        if bw <= 0 || bh <= 0 {
            return;
        }
        // Clip line segment to canvas dot bounds using Liang-Barsky so zoomed-in
        // huge polygons never waste time walking off-screen pixels.
        let Some(((mut x, mut y), (ex, ey))) = clip_segment_i32(x0, y0, x1, y1, bw - 1, bh - 1)
        else {
            return;
        };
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
            let (a, b) = (self.dot_i(seg[0]), self.dot_i(seg[1]));
            self.bresenham(a, b, ink);
            if thick {
                let (ox, oy) = if (b.0 - a.0).abs() >= (b.1 - a.1).abs() {
                    (0, 1)
                } else {
                    (1, 0)
                };
                self.bresenham((a.0 + ox, a.1 + oy), (b.0 + ox, b.1 + oy), ink);
            }
        }
    }

    /// Rectangle outline; a double border adds a second outline inset by
    /// half a cell.
    pub(super) fn rect(&mut self, min: Point, max: Point, double: bool, ink: Ink) {
        let (ax, ay) = self.dot_i(min);
        let (bx, by) = self.dot_i(max);
        let (ix, iy) = (
            ((self.sx / 2.0) as i32).max(1),
            ((self.sy / 2.0) as i32).max(1),
        );
        let mut frame = |x0: i32, y0: i32, x1: i32, y1: i32| {
            self.bresenham((x0, y0), (x1, y0), ink);
            self.bresenham((x1, y0), (x1, y1), ink);
            self.bresenham((x1, y1), (x0, y1), ink);
            self.bresenham((x0, y1), (x0, y0), ink);
        };
        frame(ax, ay, bx, by);
        if double && bx - ax > 2 * ix && by - ay > 2 * iy {
            frame(ax + ix, ay + iy, bx - ix, by - iy);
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
                for x in c0..=c1 {
                    self.canvas.plot(x, row, ink);
                }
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
        let mut pts: Vec<(f64, f64)> = poly.iter().map(|&p| self.dot(p)).collect();
        if pts.first() != pts.last() {
            pts.push(pts[0]);
        }
        let (lo, hi) = pts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            (lo.min(p.1), hi.max(p.1))
        });
        let row_min = (lo.floor() as i32).max(0);
        let row_max = (hi.ceil() as i32).min(bh - 1);
        for row in row_min..=row_max {
            let yc = f64::from(row) + 0.5;
            let mut xs: Vec<f64> = pts
                .windows(2)
                .filter(|s| (s[0].1 <= yc) != (s[1].1 <= yc))
                .map(|s| s[0].0 + (yc - s[0].1) / (s[1].1 - s[0].1) * (s[1].0 - s[0].0))
                .collect();
            xs.sort_by(f64::total_cmp);
            for [x0, x1] in xs.as_chunks::<2>().0 {
                let c0 = ((x0 - 0.5).ceil() as i32).max(0);
                let c1 = ((x1 - 0.5).floor() as i32).min(bw - 1);
                for x in c0..=c1 {
                    self.canvas.plot(x, row, ink);
                }
            }
        }
    }
}

fn clip_segment_i32(
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    max_x: i32,
    max_y: i32,
) -> Option<((i32, i32), (i32, i32))> {
    let (fx0, fy0, fx1, fy1) = (f64::from(x0), f64::from(y0), f64::from(x1), f64::from(y1));
    let dx = fx1 - fx0;
    let dy = fy1 - fy0;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    let checks = [
        (-dx, fx0),
        (dx, f64::from(max_x) - fx0),
        (-dy, fy0),
        (dy, f64::from(max_y) - fy0),
    ];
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
    Some((
        (
            (fx0 + t0 * dx).round() as i32,
            (fy0 + t0 * dy).round() as i32,
        ),
        (
            (fx0 + t1 * dx).round() as i32,
            (fy0 + t1 * dy).round() as i32,
        ),
    ))
}

/// Text drawn on the cell layer after the dots, so it stays legible.
pub(super) struct Text<'a> {
    pos: Point,
    text: &'a str,
    anchor: Anchor,
    style: Style,
}

/// Draws the visible items of `scene` as dots into `canvas` and returns the
/// labels and gate texts to overlay with [`draw_texts`].
pub(super) fn draw_scene<'s, C: Canvas>(
    scene: &'s Scene,
    camera: &Camera,
    highlight: Option<DesignRef>,
    area: Rect,
    (sx, sy): (f64, f64),
    canvas: &mut C,
) -> Vec<Text<'s>> {
    let view = camera.viewport_aabb(f64::from(area.width), f64::from(area.height));
    let mut pen = Pen {
        canvas,
        camera,
        sx,
        sy,
    };
    let mut texts = Vec::new();
    let layers = scene.layer_lookup();
    for item in scene.visible_items_in(view) {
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
                    let mut closed = points.clone();
                    if closed.first() != closed.last() {
                        closed.push(closed[0]);
                    }
                    if let Some(fill) = fill.filter(|_| C::FILLS) {
                        pen.fill(&closed, Ink::fill(tone, fill.with_opacity(layer_op)));
                    }
                    pen.polyline(&closed, false, ink(*stroke));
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
            Primitive::Symbol {
                min,
                max,
                kind,
                pin_ys_left,
                pin_ys_right,
                stroke,
                fill,
            } => {
                let outline = gate_outline(*kind, *min, *max);
                if let Some(fill) = fill.filter(|_| C::FILLS) {
                    pen.fill(&outline[0], Ink::fill(tone, fill.with_opacity(layer_op)));
                }
                for part in &outline {
                    pen.polyline(part, false, ink(*stroke));
                }
                for (a, b) in lead_ins(&outline, *min, *max, pin_ys_left, pin_ys_right) {
                    pen.line(a, b, ink(*stroke));
                }
                let sc = stroke.with_opacity(layer_op);
                let sc = if sc.a < 255 {
                    sc.blend_over(BACKGROUND)
                } else {
                    sc
                };
                texts.push(Text {
                    pos: Point::new((min.x + max.x) * 0.5, (min.y + max.y) * 0.5),
                    text: kind.symbol_text(),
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
        draw(&mut Pen {
            canvas: &mut grid,
            camera,
            sx: 2.0,
            sy: 4.0,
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
}
