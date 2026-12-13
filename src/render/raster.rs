//! CPU rasterizer for the graphics surfaces: the scene becomes an RGBA
//! image of `font_size` pixels per canvas cell, drawn fresh every frame.

use image::{DynamicImage, RgbaImage};
use ratatui::layout::Rect;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform,
};

use super::box_tui::Tone;
use super::geom::{gate_outline, lead_ins, marker_outline};
use super::pixel::BACKGROUND;
use crate::ir::{DesignRef, GateKind};
use crate::scene::{Anchor, Camera, Point, Primitive, Rgba, Scene};

/// Renders the items visible through `camera` on a canvas of `area`'s size
/// in cells, `font_size` = (width, height) pixels per cell. Labels take one
/// cell per character, as on the Box surface.
pub fn rasterize_scene(
    scene: &Scene,
    camera: &Camera,
    highlight: Option<DesignRef>,
    area: Rect,
    font_size: (u16, u16),
) -> DynamicImage {
    let (fw, fh) = (f64::from(font_size.0), f64::from(font_size.1));
    let width = (u32::from(area.width) * u32::from(font_size.0)).max(1);
    let height = (u32::from(area.height) * u32::from(font_size.1)).max(1);
    let mut pixmap = Pixmap::new(width, height).expect("non-zero pixmap size");
    pixmap.fill(color(BACKGROUND));

    let mut r = Raster {
        pixmap,
        camera,
        fw,
        fh,
        line: (fh / 14.0).max(1.0) as f32,
    };
    let view = camera.viewport_aabb(f64::from(area.width), f64::from(area.height));
    let layers = scene.layer_lookup();
    for item in scene.visible_items_in(view) {
        let layer_op = layers.opacity(item.layer);
        let tone = Tone::of(item.design_ref, highlight);
        match &item.primitive {
            Primitive::Rect {
                min,
                max,
                fill,
                stroke,
                double_border,
            } => {
                let (p, q) = (r.px(*min), r.px(*max));
                let (a, b) = ((p.0.min(q.0), p.1.min(q.1)), (p.0.max(q.0), p.1.max(q.1)));
                let corners = |d: f32| {
                    [
                        (a.0 + d, a.1 + d),
                        (b.0 - d, a.1 + d),
                        (b.0 - d, b.1 - d),
                        (a.0 + d, b.1 - d),
                    ]
                };
                if let Some(fill) = fill {
                    let rect = tiny_skia::Rect::from_ltrb(
                        a.0.min(b.0),
                        a.1.min(b.1),
                        a.0.max(b.0),
                        a.1.max(b.1),
                    );
                    if let Some(rect) = rect {
                        let ink = paint(tone.fill_rgba(fill.with_opacity(layer_op)));
                        r.pixmap.fill_rect(rect, &ink, Transform::identity(), None);
                    }
                }
                let outer = path(corners(0.0), true);
                r.stroke(&outer, HAIRLINE, tone.rgba(stroke.with_opacity(layer_op)));
                let inset = r.line * 3.0;
                if *double_border && b.0 - a.0 > 2.0 * inset && b.1 - a.1 > 2.0 * inset {
                    r.stroke(
                        &path(corners(inset), true),
                        HAIRLINE,
                        tone.rgba(stroke.with_opacity(layer_op)),
                    );
                }
            }
            Primitive::Polygon {
                points,
                fill,
                stroke,
            } => {
                if points.len() >= 2 {
                    let p = path(points.iter().map(|&pt| r.px(pt)), true);
                    if let Some(fill) = fill {
                        r.fill(&p, tone.fill_rgba(fill.with_opacity(layer_op)));
                    }
                    r.stroke(&p, HAIRLINE, tone.rgba(stroke.with_opacity(layer_op)));
                }
            }
            Primitive::Polyline {
                points,
                is_bus,
                stroke,
            } => {
                let width = if *is_bus { r.line * 2.5 } else { HAIRLINE };
                let p = path(points.iter().map(|&p| r.px(p)), false);
                r.stroke(&p, width, tone.rgba(stroke.with_opacity(layer_op)));
            }
            Primitive::Marker { pos, kind, color } => {
                let (outline, filled) = marker_outline(*pos, *kind);
                let p = path(outline.iter().map(|&p| r.px(p)), true);
                let c = tone.rgba(color.with_opacity(layer_op));
                if filled {
                    r.fill(&p, c);
                }
                r.stroke(&p, HAIRLINE, c);
            }
            Primitive::Label {
                pos,
                text,
                anchor,
                color,
            } => r.text(*pos, text, *anchor, tone.rgba(color.with_opacity(layer_op))),
            Primitive::Symbol {
                min,
                max,
                kind,
                pin_ys_left,
                pin_ys_right,
                stroke,
                fill,
            } => {
                let stroke = tone.rgba(stroke.with_opacity(layer_op));
                let outline = gate_outline(*kind, *min, *max);
                for (i, part) in outline.iter().enumerate() {
                    let closed = part.first() == part.last();
                    let p = path(part.iter().map(|&p| r.px(p)), closed);
                    if let (0, Some(fill)) = (i, fill) {
                        r.fill(&p, tone.fill_rgba(fill.with_opacity(layer_op)));
                    }
                    r.stroke(&p, r.line * 1.5, stroke);
                }
                for (a, b) in lead_ins(&outline, *min, *max, pin_ys_left, pin_ys_right) {
                    r.stroke(&path([r.px(a), r.px(b)], false), HAIRLINE, stroke);
                }
                // AND/OR/XOR/NOT are told apart by shape; the boxes need text.
                if !matches!(
                    kind,
                    GateKind::And | GateKind::Or | GateKind::Xor | GateKind::Not
                ) {
                    let mid = Point::new((min.x + max.x) * 0.5, (min.y + max.y) * 0.5);
                    r.text(mid, kind.symbol_text(), Anchor::Center, stroke);
                }
            }
        }
    }
    let (w, h) = (r.pixmap.width(), r.pixmap.height());
    // Every pixel is opaque (the background is), so premultiplied RGBA is
    // already plain RGBA.
    let rgba = RgbaImage::from_raw(w, h, r.pixmap.take())
        .expect("pixmap holds width * height RGBA pixels");
    DynamicImage::ImageRgba8(rgba)
}

struct Raster<'a> {
    pixmap: Pixmap,
    camera: &'a Camera,
    fw: f64,
    fh: f64,
    /// Pixel unit of the bus width, double-border inset and gate outline;
    /// 1-bit strokes are [`HAIRLINE`]s.
    line: f32,
}

/// tiny-skia's one-pixel hairline stroke width.
const HAIRLINE: f32 = 0.0;

impl Raster<'_> {
    fn px(&self, p: Point) -> (f32, f32) {
        let (x, y) = self.camera.world_to_screen(p);
        ((x * self.fw) as f32, (y * self.fh) as f32)
    }

    fn stroke(&mut self, path: &Option<Path>, width: f32, c: Rgba) {
        if let Some(path) = path {
            let stroke = Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            self.pixmap
                .stroke_path(path, &paint(c), &stroke, Transform::identity(), None);
        }
    }

    fn fill(&mut self, path: &Option<Path>, c: Rgba) {
        if let Some(path) = path {
            self.pixmap.fill_path(
                path,
                &paint(c),
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
        }
    }

    /// One character per cell from the cell holding `pos`; characters
    /// outside printable ASCII render as `?`.
    fn text(&mut self, pos: Point, text: &str, anchor: Anchor, c: Rgba) {
        let (sx, sy) = self.camera.world_to_screen(pos);
        let (x, y) = (sx.floor() as i32, sy.floor() as i32);
        let len = text.chars().count() as i32;
        let start = match anchor {
            Anchor::Left => x,
            Anchor::Center => x - len / 2,
            Anchor::Right => x - len,
        };
        // Integer scale keeps the 5×7 glyph crisp inside the cell.
        let (dx, dy) = (
            (self.fw / 6.0).floor().max(1.0),
            (self.fh / 9.0).floor().max(1.0),
        );
        let (ox, oy) = ((self.fw - 5.0 * dx) / 2.0, (self.fh - 7.0 * dy) / 2.0);
        let mut ink = paint(c);
        ink.anti_alias = false;
        for (i, ch) in text.chars().enumerate() {
            let left = f64::from(start + i as i32) * self.fw + ox;
            let top = f64::from(y) * self.fh + oy;
            for (col, bits) in glyph(ch).iter().enumerate() {
                for row in (0..7).filter(|row| bits >> row & 1 == 1) {
                    let rect = tiny_skia::Rect::from_xywh(
                        (left + col as f64 * dx) as f32,
                        (top + f64::from(row) * dy) as f32,
                        dx as f32,
                        dy as f32,
                    );
                    if let Some(rect) = rect {
                        self.pixmap
                            .fill_rect(rect, &ink, Transform::identity(), None);
                    }
                }
            }
        }
    }
}

fn color(c: Rgba) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn paint(c: Rgba) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color(c));
    paint.anti_alias = true;
    paint
}

fn path(points: impl IntoIterator<Item = (f32, f32)>, close: bool) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for (i, (x, y)) in points.into_iter().enumerate() {
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    if close {
        pb.close();
    }
    pb.finish()
}

/// Column bitmaps (bit 0 = top row) of a 5×7 glyph.
fn glyph(ch: char) -> &'static [u8; 5] {
    let i = if (' '..='~').contains(&ch) {
        ch as usize - 32
    } else {
        usize::from(b'?' - 32)
    };
    &FONT[i]
}

/// Printable ASCII `' '..='~'` in a 5×7 dot matrix, one column per byte.
const FONT: [[u8; 5]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00], //
    [0x00, 0x00, 0x5F, 0x00, 0x00], // !
    [0x00, 0x07, 0x00, 0x07, 0x00], // "
    [0x14, 0x7F, 0x14, 0x7F, 0x14], // #
    [0x24, 0x2A, 0x7F, 0x2A, 0x12], // $
    [0x23, 0x13, 0x08, 0x64, 0x62], // %
    [0x36, 0x49, 0x55, 0x22, 0x50], // &
    [0x00, 0x05, 0x03, 0x00, 0x00], // '
    [0x00, 0x1C, 0x22, 0x41, 0x00], // (
    [0x00, 0x41, 0x22, 0x1C, 0x00], // )
    [0x08, 0x2A, 0x1C, 0x2A, 0x08], // *
    [0x08, 0x08, 0x3E, 0x08, 0x08], // +
    [0x00, 0x50, 0x30, 0x00, 0x00], // ,
    [0x08, 0x08, 0x08, 0x08, 0x08], // -
    [0x00, 0x60, 0x60, 0x00, 0x00], // .
    [0x20, 0x10, 0x08, 0x04, 0x02], // /
    [0x3E, 0x51, 0x49, 0x45, 0x3E], // 0
    [0x00, 0x42, 0x7F, 0x40, 0x00], // 1
    [0x42, 0x61, 0x51, 0x49, 0x46], // 2
    [0x21, 0x41, 0x45, 0x4B, 0x31], // 3
    [0x18, 0x14, 0x12, 0x7F, 0x10], // 4
    [0x27, 0x45, 0x45, 0x45, 0x39], // 5
    [0x3C, 0x4A, 0x49, 0x49, 0x30], // 6
    [0x01, 0x71, 0x09, 0x05, 0x03], // 7
    [0x36, 0x49, 0x49, 0x49, 0x36], // 8
    [0x06, 0x49, 0x49, 0x29, 0x1E], // 9
    [0x00, 0x36, 0x36, 0x00, 0x00], // :
    [0x00, 0x56, 0x36, 0x00, 0x00], // ;
    [0x08, 0x14, 0x22, 0x41, 0x00], // <
    [0x14, 0x14, 0x14, 0x14, 0x14], // =
    [0x00, 0x41, 0x22, 0x14, 0x08], // >
    [0x02, 0x01, 0x51, 0x09, 0x06], // ?
    [0x32, 0x49, 0x79, 0x41, 0x3E], // @
    [0x7E, 0x11, 0x11, 0x11, 0x7E], // A
    [0x7F, 0x49, 0x49, 0x49, 0x36], // B
    [0x3E, 0x41, 0x41, 0x41, 0x22], // C
    [0x7F, 0x41, 0x41, 0x22, 0x1C], // D
    [0x7F, 0x49, 0x49, 0x49, 0x41], // E
    [0x7F, 0x09, 0x09, 0x09, 0x01], // F
    [0x3E, 0x41, 0x49, 0x49, 0x7A], // G
    [0x7F, 0x08, 0x08, 0x08, 0x7F], // H
    [0x00, 0x41, 0x7F, 0x41, 0x00], // I
    [0x20, 0x40, 0x41, 0x3F, 0x01], // J
    [0x7F, 0x08, 0x14, 0x22, 0x41], // K
    [0x7F, 0x40, 0x40, 0x40, 0x40], // L
    [0x7F, 0x02, 0x0C, 0x02, 0x7F], // M
    [0x7F, 0x04, 0x08, 0x10, 0x7F], // N
    [0x3E, 0x41, 0x41, 0x41, 0x3E], // O
    [0x7F, 0x09, 0x09, 0x09, 0x06], // P
    [0x3E, 0x41, 0x51, 0x21, 0x5E], // Q
    [0x7F, 0x09, 0x19, 0x29, 0x46], // R
    [0x46, 0x49, 0x49, 0x49, 0x31], // S
    [0x01, 0x01, 0x7F, 0x01, 0x01], // T
    [0x3F, 0x40, 0x40, 0x40, 0x3F], // U
    [0x1F, 0x20, 0x40, 0x20, 0x1F], // V
    [0x3F, 0x40, 0x38, 0x40, 0x3F], // W
    [0x63, 0x14, 0x08, 0x14, 0x63], // X
    [0x07, 0x08, 0x70, 0x08, 0x07], // Y
    [0x61, 0x51, 0x49, 0x45, 0x43], // Z
    [0x00, 0x7F, 0x41, 0x41, 0x00], // [
    [0x02, 0x04, 0x08, 0x10, 0x20], // backslash
    [0x00, 0x41, 0x41, 0x7F, 0x00], // ]
    [0x04, 0x02, 0x01, 0x02, 0x04], // ^
    [0x40, 0x40, 0x40, 0x40, 0x40], // _
    [0x00, 0x01, 0x02, 0x04, 0x00], // `
    [0x20, 0x54, 0x54, 0x54, 0x78], // a
    [0x7F, 0x48, 0x44, 0x44, 0x38], // b
    [0x38, 0x44, 0x44, 0x44, 0x20], // c
    [0x38, 0x44, 0x44, 0x48, 0x7F], // d
    [0x38, 0x54, 0x54, 0x54, 0x18], // e
    [0x08, 0x7E, 0x09, 0x01, 0x02], // f
    [0x0C, 0x52, 0x52, 0x52, 0x3E], // g
    [0x7F, 0x08, 0x04, 0x04, 0x78], // h
    [0x00, 0x44, 0x7D, 0x40, 0x00], // i
    [0x20, 0x40, 0x44, 0x3D, 0x00], // j
    [0x7F, 0x10, 0x28, 0x44, 0x00], // k
    [0x00, 0x41, 0x7F, 0x40, 0x00], // l
    [0x7C, 0x04, 0x18, 0x04, 0x78], // m
    [0x7C, 0x08, 0x04, 0x04, 0x78], // n
    [0x38, 0x44, 0x44, 0x44, 0x38], // o
    [0x7C, 0x14, 0x14, 0x14, 0x08], // p
    [0x08, 0x14, 0x14, 0x18, 0x7C], // q
    [0x7C, 0x08, 0x04, 0x04, 0x08], // r
    [0x48, 0x54, 0x54, 0x54, 0x20], // s
    [0x04, 0x3F, 0x44, 0x40, 0x20], // t
    [0x3C, 0x40, 0x40, 0x20, 0x7C], // u
    [0x1C, 0x20, 0x40, 0x20, 0x1C], // v
    [0x3C, 0x40, 0x30, 0x40, 0x3C], // w
    [0x44, 0x28, 0x10, 0x28, 0x44], // x
    [0x0C, 0x50, 0x50, 0x50, 0x3C], // y
    [0x44, 0x64, 0x54, 0x4C, 0x44], // z
    [0x00, 0x08, 0x36, 0x41, 0x00], // {
    [0x00, 0x00, 0x7F, 0x00, 0x00], // |
    [0x00, 0x41, 0x36, 0x08, 0x00], // }
    [0x08, 0x04, 0x08, 0x10, 0x08], // ~
];
