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

    fn bresenham(&mut self, (mut x, mut y): (i32, i32), (x1, y1): (i32, i32), ink: Ink) {
        let (dx, dy) = ((x1 - x).abs(), -(y1 - y).abs());
        let (step_x, step_y) = ((x1 - x).signum(), (y1 - y).signum());
        let mut err = dx + dy;
        loop {
            self.canvas.plot(x, y, ink);
            if x == x1 && y == y1 {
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

    /// Even-odd scanline fill of a closed polygon, sampled at dot centres.
    pub(super) fn fill(&mut self, poly: &[Point], ink: Ink) {
        let pts: Vec<(f64, f64)> = poly.iter().map(|&p| self.dot(p)).collect();
        let (lo, hi) = pts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            (lo.min(p.1), hi.max(p.1))
        });
        for row in lo.floor() as i32..=hi.ceil() as i32 {
            let yc = f64::from(row) + 0.5;
            let mut xs: Vec<f64> = pts
                .windows(2)
                .filter(|s| (s[0].1 <= yc) != (s[1].1 <= yc))
                .map(|s| s[0].0 + (yc - s[0].1) / (s[1].1 - s[0].1) * (s[1].0 - s[0].0))
                .collect();
            xs.sort_by(f64::total_cmp);
            for [x0, x1] in xs.as_chunks::<2>().0 {
                for x in (x0 - 0.5).ceil() as i32..=(x1 - 0.5).floor() as i32 {
                    self.canvas.plot(x, row, ink);
                }
            }
        }
    }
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
    for item in scene.visible_items_in(view) {
        let tone = Tone::of(item.design_ref, highlight);
        let ink = |c: Rgba| Ink::new(tone, c);
        match &item.primitive {
            Primitive::Rect {
                min,
                max,
                fill,
                stroke,
                double_border,
            } => {
                if let Some(fill) = fill.filter(|_| C::FILLS) {
                    let (a, b) = (*min, *max);
                    let corners = [a, Point::new(b.x, a.y), b, Point::new(a.x, b.y), a];
                    pen.fill(&corners, Ink::fill(tone, fill));
                }
                pen.rect(*min, *max, *double_border, ink(*stroke));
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
            } => texts.push(Text {
                pos: *pos,
                text,
                anchor: *anchor,
                style: tone.style(*color),
            }),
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
                    pen.fill(&outline[0], Ink::fill(tone, fill));
                }
                for part in &outline {
                    pen.polyline(part, false, ink(*stroke));
                }
                for (a, b) in lead_ins(&outline, *min, *max, pin_ys_left, pin_ys_right) {
                    pen.line(a, b, ink(*stroke));
                }
                texts.push(Text {
                    pos: Point::new((min.x + max.x) * 0.5, (min.y + max.y) * 0.5),
                    text: kind.symbol_text(),
                    anchor: Anchor::Center,
                    style: tone.style(*stroke),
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
