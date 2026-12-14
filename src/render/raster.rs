//! CPU rasterizer for the graphics surfaces: the scene becomes an RGBA
//! image of `font_size` pixels per canvas cell, drawn fresh every frame.

use image::{DynamicImage, RgbaImage};
use ratatui::layout::Rect;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform,
};

use super::FrameContext;
use super::box_tui::Tone;
use super::geom::{gate_outline, lead_ins, marker_outline};
use super::pixel::BACKGROUND;
use crate::ir::{DesignRef, GateKind};
use crate::scene::{Anchor, Camera, Point, Primitive, Rgba, Scene};

/// Renders the items visible through `camera` on a canvas of `area`'s size
/// in cells, `font_size` = (width, height) pixels per cell. Labels take one
/// cell per character, as on the Box surface.
///
/// Direct 5-argument calls default to `die_view: true` (Auto optical die view
/// when `scene.die_map` is present); [`FrameContext::default`] sets `die_view: false`.
pub fn rasterize_scene(
    scene: &Scene,
    camera: &Camera,
    highlight: Option<DesignRef>,
    area: Rect,
    font_size: (u16, u16),
) -> DynamicImage {
    rasterize_scene_with_context(
        scene,
        camera,
        highlight,
        area,
        font_size,
        FrameContext {
            die_view: true,
            ..FrameContext::default()
        },
    )
}

/// [`rasterize_scene`] parameterized by per-frame [`FrameContext`] options
/// (such as optical die-view toggling).
pub fn rasterize_scene_with_context(
    scene: &Scene,
    camera: &Camera,
    highlight: Option<DesignRef>,
    area: Rect,
    font_size: (u16, u16),
    _ctx: FrameContext,
) -> DynamicImage {
    let mut visible = Vec::new();
    rasterize_scene_with_visible(scene, camera, highlight, area, font_size, &mut visible)
}

/// [`rasterize_scene`] with `visible` as scratch space for the visible item
/// list, so a surface can keep it from frame to frame.
pub(super) fn rasterize_scene_with_visible(
    scene: &Scene,
    camera: &Camera,
    highlight: Option<DesignRef>,
    area: Rect,
    font_size: (u16, u16),
    visible: &mut Vec<(i32, usize)>,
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
    let layers = scene.visible_items_into(view, visible);
    for &(_, idx) in visible.iter() {
        let item = &scene.items[idx];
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
                if let Some(fill) = fill {
                    let c = tone.fill_rgba(fill.with_opacity(layer_op));
                    r.blend_box(a.0, a.1, b.0, b.1, c);
                }
                let c = tone.rgba(stroke.with_opacity(layer_op));
                r.outline(a, b, c);
                let inset = r.line * 3.0;
                if *double_border && b.0 - a.0 > 2.0 * inset && b.1 - a.1 > 2.0 * inset {
                    r.outline((a.0 + inset, a.1 + inset), (b.0 - inset, b.1 - inset), c);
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
            Primitive::Symbol(sym) => {
                let stroke = tone.rgba(sym.stroke.with_opacity(layer_op));
                let outline = gate_outline(sym.kind, sym.min, sym.max);
                for (i, part) in outline.iter().enumerate() {
                    let closed = part.first() == part.last();
                    let p = path(part.iter().map(|&p| r.px(p)), closed);
                    if let (0, Some(fill)) = (i, sym.fill) {
                        r.fill(&p, tone.fill_rgba(fill.with_opacity(layer_op)));
                    }
                    r.stroke(&p, r.line * 1.5, stroke);
                }
                for (a, b) in lead_ins(
                    &outline,
                    sym.min,
                    sym.max,
                    &sym.pin_ys_left,
                    &sym.pin_ys_right,
                ) {
                    r.stroke(&path([r.px(a), r.px(b)], false), HAIRLINE, stroke);
                }
                // AND/OR/XOR/NOT are told apart by shape; the boxes need text.
                if !matches!(
                    sym.kind,
                    GateKind::And | GateKind::Or | GateKind::Xor | GateKind::Not
                ) {
                    let mid =
                        Point::new((sym.min.x + sym.max.x) * 0.5, (sym.min.y + sym.max.y) * 0.5);
                    r.text(mid, sym.kind.symbol_text(), Anchor::Center, stroke);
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

/// How far tiny-skia's round cap moves the open end of a hairline: the area
/// of a half circle of diameter 1.
const CAP: f32 = std::f32::consts::FRAC_PI_8;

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

    /// The anti-aliased hairline tiny-skia strokes along the rect path
    /// `a` → `(b.0, a.1)` → `b` → `(a.0, b.1)` → close: each edge is a box
    /// one pixel across. The round cap moves the path's start [`CAP`] back
    /// along the top edge (to the right when that edge has no length), and
    /// the end of the bottom edge [`CAP`] on to the left; the closing edge
    /// runs from `(a.0, b.1)` to the moved start, so it leans. Each edge is
    /// clipped on its own: an edge off the pixmap draws nothing.
    fn outline(&mut self, a: (f32, f32), b: (f32, f32), c: Rgba) {
        let start = if b.0 > a.0 { a.0 - CAP } else { a.0 + CAP };
        self.blend_box(start.min(a.0), a.1 - 0.5, start.max(b.0), a.1 + 0.5, c);
        self.blend_box(b.0 - 0.5, a.1, b.0 + 0.5, b.1, c);
        self.blend_box(a.0 - CAP, b.1 - 0.5, b.0, b.1 + 0.5, c);
        let (dx, dy) = (start - a.0, b.1 - a.1);
        if dy > CAP {
            // Mostly vertical: x is taken at each pixel row's centre.
            let rows = a.1.max(0.0) as usize..b.1.min(self.pixmap.height() as f32).ceil() as usize;
            for row in rows {
                let y = row as f32;
                let x = a.0 + dx * (b.1 - y - 0.5) / dy;
                self.blend_box(x - 0.5, y.max(a.1), x + 0.5, (y + 1.0).min(b.1), c);
            }
        } else {
            // Mostly horizontal: y is taken at each pixel column's centre.
            let (lo, hi) = (start.min(a.0), start.max(a.0));
            let cols = lo.max(0.0) as usize..hi.min(self.pixmap.width() as f32).ceil() as usize;
            for col in cols {
                let x = col as f32;
                let y = b.1 - dy * (x + 0.5 - a.0) / dx;
                self.blend_box(x.max(lo), y - 0.5, (x + 1.0).min(hi), y + 0.5, c);
            }
        }
    }

    /// Blends `c` over the pixels under the box `x0..x1` × `y0..y1`, each in
    /// proportion to its area inside, as tiny-skia's anti-aliased rect fill
    /// does. The part off the pixmap is dropped.
    fn blend_box(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgba) {
        let (w, h) = (self.pixmap.width() as usize, self.pixmap.height() as usize);
        let (wf, hf) = (w as f32, h as f32);
        let (x0, y0, x1, y1) = (
            x0.clamp(0.0, wf),
            y0.clamp(0.0, hf),
            x1.clamp(0.0, wf),
            y1.clamp(0.0, hf),
        );
        if !(x0 < x1 && y0 < y1) {
            return;
        }
        let (col0, col1) = (x0 as usize, (x1.ceil() as usize).min(w));
        let data = self.pixmap.data_mut();
        for row in y0 as usize..(y1.ceil() as usize).min(h) {
            let cover_y = y1.min(row as f32 + 1.0) - y0.max(row as f32);
            let line = &mut data[(row * w + col0) * 4..(row * w + col1) * 4];
            for (col, px) in (col0..).zip(line.as_chunks_mut::<4>().0) {
                let cover = cover_y * (x1.min(col as f32 + 1.0) - x0.max(col as f32));
                blend(px, c, (cover * f32::from(c.a) + 0.5) as u32);
            }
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
    /// outside printable ASCII, other than `★`, render as `?`. Each glyph dot covers the whole
    /// pixels tiny-skia's non-anti-aliased rect fill would.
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
        // tiny-skia rounds a rect edge to `floor(v) + 0.5` cast toward zero,
        // and keeps at least one pixel.
        let span = |v: f64, len: f64| {
            let (v, len) = (v as f32, len as f32);
            let lo = (v.floor() + 0.5) as i32;
            (lo, ((v + len).floor() + 0.5) as i32 - lo)
        };
        let top = f64::from(y) * self.fh + oy;
        for (i, ch) in text.chars().enumerate() {
            let left = f64::from(start + i as i32) * self.fw + ox;
            for (col, bits) in glyph(ch).iter().enumerate() {
                let (x, w) = span(left + col as f64 * dx, dx);
                for row in (0..7).filter(|row| bits >> row & 1 == 1) {
                    let (y, h) = span(top + f64::from(row) * dy, dy);
                    let (x1, y1) = (x.saturating_add(w.max(1)), y.saturating_add(h.max(1)));
                    self.blend_box(x as f32, y as f32, x1 as f32, y1 as f32, c);
                }
            }
        }
    }
}

/// Moves the RGB of `px` `k / 255` of the way to `c`. Every pixel is
/// opaque, so premultiplied is plain RGB.
fn blend(px: &mut [u8; 4], c: Rgba, k: u32) {
    if k >= 255 {
        px[..3].copy_from_slice(&[c.r, c.g, c.b]);
        return;
    }
    for (d, s) in px.iter_mut().zip([c.r, c.g, c.b]) {
        *d = ((u32::from(s) * k + u32::from(*d) * (255 - k) + 127) / 255) as u8;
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
    // The overlay's max(Incr) star.
    if ch == '★' {
        return &[0x24, 0x1C, 0x0F, 0x1C, 0x24];
    }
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
