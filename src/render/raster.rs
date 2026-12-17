//! CPU rasterizer for the graphics surfaces: the scene becomes an RGBA
//! image of `font_size` pixels per canvas cell, drawn fresh every frame.

use image::{DynamicImage, RgbaImage};
use ratatui::layout::Rect;
use tiny_skia::{
    Color, FillRule, IntRect, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke,
    Transform,
};

use super::FrameContext;
use super::box_tui::{Tone, symbol_text};
use super::geom::{gate_outline, lead_ins, marker_outline};
use super::labels::LabelPlacer;
use super::pixel::{BACKGROUND, TRACE_ALPHA, die_covers, die_dots, die_mix, faded, item_style};
use crate::ir::{DesignRef, GateKind};
use crate::phys::DieMap;
use crate::scene::{Aabb, Camera, LayerId, Point, Primitive, Rgba, Scene, SceneSortScratch};

/// The dark translucent pill under each label's cells, so text stays
/// legible over bright metal and the optical die.
const LABEL_PILL_BG: Rgba = Rgba {
    r: 10,
    g: 12,
    b: 18,
    a: 185,
};
/// The light page's background and its label pill.
const WHITE: Rgba = Rgba::rgb(255, 255, 255);
const LIGHT_PILL_BG: Rgba = Rgba {
    r: 255,
    g: 255,
    b: 255,
    a: 185,
};

/// What [`rasterize_to_pixmap`] reuses from frame to frame.
#[derive(Debug, Default)]
pub(super) struct RasterScratch {
    pub visible: Vec<(i32, usize)>,
    pub sort: SceneSortScratch,
    pub placer: LabelPlacer,
    /// The last frame's pixels, for a surface that hands its pixmap back.
    pub pixmap: Option<Pixmap>,
}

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
    ctx: FrameContext,
) -> DynamicImage {
    into_image(rasterize_to_pixmap(
        scene,
        camera,
        highlight,
        area,
        font_size,
        ctx,
        None,
        &mut RasterScratch::default(),
    ))
}

/// `pixmap`'s pixels as an image, without a copy.
pub(super) fn into_image(pixmap: Pixmap) -> DynamicImage {
    let (w, h) = (pixmap.width(), pixmap.height());
    // Every pixel is opaque (the background is), so premultiplied RGBA is
    // already plain RGBA.
    let rgba =
        RgbaImage::from_raw(w, h, pixmap.take()).expect("pixmap holds width * height RGBA pixels");
    DynamicImage::ImageRgba8(rgba)
}

/// [`rasterize_scene_with_context`] drawn into `pixmap` when it has this
/// frame's size (a new one otherwise), with `scratch` holding the visible
/// item list and the label placer, so a surface can keep them from frame to
/// frame. Labels go on last, each over a [`LABEL_PILL_BG`] pill confined to
/// its cells.
///
/// Physical filled shapes under 2 px across drop their outline, fading it
/// back in up to 6 px; a thin one whose fill would round away leaves a
/// one-pixel trace instead. Schematic buses, wires and gate outlines thicken
/// with the zoom above 1 and thin below it.
#[allow(clippy::too_many_arguments)]
pub(super) fn rasterize_to_pixmap(
    scene: &Scene,
    camera: &Camera,
    highlight: Option<DesignRef>,
    area: Rect,
    font_size: (u16, u16),
    ctx: FrameContext,
    pixmap: Option<Pixmap>,
    scratch: &mut RasterScratch,
) -> Pixmap {
    let (width, height, fw, fh) = pixmap_size(area, font_size);
    let pixmap = match pixmap {
        Some(p) if (p.width(), p.height()) == (width, height) => p,
        other => {
            // The old frame goes before the new one is allocated.
            drop(other);
            Pixmap::new(width, height).expect("pixmap_size keeps the frame within tiny-skia")
        }
    };
    let view = (f64::from(area.width), f64::from(area.height));
    let (scene_cam, look) = ((scene, camera, highlight, ctx), (view, area, false));
    draw(scene_cam, pixmap, (fw, fh), look, scratch)
}

/// `scene` whole, fitted and centred on a `width` × `height` image, for
/// `export -o *.png`: `frame` holds the padded bounds and the pixels per
/// world unit, so one unit spans `fw` × `fh` pixels at zoom 1. Labels go
/// where the TUI would place them, on the dark or a `light` page.
pub(crate) fn rasterize_export(
    scene: &Scene,
    (width, height): (u32, u32),
    (b, fw, fh): (Aabb, f64, f64),
    light: bool,
) -> Option<Pixmap> {
    let zoom = (f64::from(width) / fw / b.width()).min(f64::from(height) / fh / b.height());
    // tiny-skia draws no hairline on a pixmap 2 px or less across, so an
    // image that thin is drawn 1 px larger all round and cut out.
    let pad = u32::from(width.min(height) < 3);
    let (pw, ph) = (width + 2 * pad, height + 2 * pad);
    let (view_w, view_h) = (f64::from(pw) / fw, f64::from(ph) / fh);
    let c = b.center();
    let camera = Camera {
        offset_x: c.x - view_w / 2.0 / zoom,
        offset_y: c.y - view_h / 2.0 / zoom,
        zoom,
    };
    // The label placer counts whole cells.
    let area = Rect::new(0, 0, view_w.ceil() as u16, view_h.ceil() as u16);
    let pixmap = Pixmap::new(pw, ph)?;
    let scene_cam = (scene, &camera, None, FrameContext::default());
    let look = ((view_w, view_h), area, light);
    let scratch = &mut RasterScratch::default();
    let full = draw(scene_cam, pixmap, (fw, fh), look, scratch);
    match pad {
        0 => Some(full),
        _ => full.clone_rect(IntRect::from_xywh(1, 1, width, height)?),
    }
}

/// Draws `scene` through `camera` into `pixmap` at `fw` × `fh` pixels a
/// cell over `view` cells, placing labels on `area`, on the dark page or a
/// light one.
fn draw(
    (scene, camera, highlight, ctx): (&Scene, &Camera, Option<DesignRef>, FrameContext),
    pixmap: Pixmap,
    (fw, fh): (f64, f64),
    ((view_w, view_h), area, light): ((f64, f64), Rect, bool),
    scratch: &mut RasterScratch,
) -> Pixmap {
    let mut r = Raster {
        pixmap,
        camera,
        fw,
        fh,
        line: (fh / 14.0).max(1.0) as f32,
        light,
    };
    let die_mix = die_mix(scene, camera, area, ctx);
    let die = scene.die_map.as_deref().filter(|_| die_mix > 0.0);
    // An opaque die over every pixel writes the whole frame itself.
    let bounds = (r.pixmap.width() as i32, r.pixmap.height() as i32);
    if !die.is_some_and(|d| die_alpha(die_mix) >= 255 && die_covers(r.die_corners(d), bounds)) {
        r.pixmap.fill(color(if light { WHITE } else { BACKGROUND }));
    }
    if let Some(die) = die {
        r.die(die, die_mix);
    }
    let zoom = camera.zoom as f32;
    let zoom_scale = zoom.sqrt().clamp(0.55, 2.2);
    let view = camera.viewport_aabb(view_w, view_h);
    scratch.placer.reset(area, true);
    scratch.placer.light = light;
    let layers =
        scene.visible_items_into_with_scratch(view, &mut scratch.visible, &mut scratch.sort);
    for &(_, idx) in &scratch.visible {
        let item = &scene.items[idx];
        let (tone, layer_op) = item_style(item, highlight, layers.opacity(item.layer), die_mix);
        let cad = item.layer.is_physical() && tone != Tone::Bright;
        // How much of a filled physical shape's outline shows at `short` px
        // across: none under 2, fading in up to 6.
        let outline = |filled: bool, short: f32| {
            if cad && filled {
                ((short - 2.0) / 4.0).clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        // The fill colour of a live shape, at least [`TRACE_ALPHA`], for a trace.
        let trace = |fill: Rgba, c: Rgba| {
            (fill.a > 0 && layer_op > 0).then_some(Rgba {
                a: c.a.max(TRACE_ALPHA),
                ..c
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
                let (p, q) = (r.px(*min), r.px(*max));
                let (a, b) = ((p.0.min(q.0), p.1.min(q.1)), (p.0.max(q.0), p.1.max(q.1)));
                let (w, h) = (b.0 - a.0, b.1 - a.1);
                let k = outline(fill.is_some(), w.min(h));
                if let Some(fill) = fill {
                    let c = r.fill_ink(tone.fill_rgba(fill.with_opacity(layer_op)));
                    match trace(*fill, c).filter(|_| k == 0.0 && w.min(h) < 1.0) {
                        // Along the centreline of the long side, in place of
                        // a fill that would round away.
                        Some(t) if w >= h => {
                            let y = (a.1 + b.1) / 2.0;
                            r.blend_box(a.0, y - 0.5, b.0, y + 0.5, t);
                        }
                        Some(t) => {
                            let x = (a.0 + b.0) / 2.0;
                            r.blend_box(x - 0.5, a.1, x + 0.5, b.1, t);
                        }
                        None => r.blend_box(a.0, a.1, b.0, b.1, c),
                    }
                }
                if k > 0.0 {
                    let c = faded(r.ink(tone.rgba(stroke.with_opacity(layer_op))), k);
                    r.outline(a, b, c);
                    let inset = r.line * 3.0;
                    if *double_border && w > 2.0 * inset && h > 2.0 * inset {
                        r.outline((a.0 + inset, a.1 + inset), (b.0 - inset, b.1 - inset), c);
                    }
                }
            }
            Primitive::Polygon {
                points,
                fill,
                stroke,
            } => {
                if points.len() >= 2 {
                    let p = path(points.iter().map(|&pt| r.px(pt)), true);
                    let short = p.as_ref().map_or(0.0, |p| {
                        let b = p.bounds();
                        b.width().min(b.height())
                    });
                    let k = outline(fill.is_some(), short);
                    if let Some(fill) = fill {
                        let c = r.fill_ink(tone.fill_rgba(fill.with_opacity(layer_op)));
                        match trace(*fill, c).filter(|_| k == 0.0 && r.ribbon_width(points) < 1.0) {
                            // Along the polygon's own path, bends included.
                            Some(t) => r.stroke(&p, HAIRLINE, t),
                            None => r.fill(&p, c),
                        }
                    }
                    if k > 0.0 {
                        let c = faded(r.ink(tone.rgba(stroke.with_opacity(layer_op))), k);
                        r.stroke(&p, HAIRLINE, c);
                    }
                }
            }
            Primitive::Polyline {
                points,
                is_bus,
                stroke,
            } => {
                // Only the schematic's own lines follow the zoom; equal to
                // the fixed widths at zoom 1.
                let schematic = matches!(item.layer, LayerId::BUSES | LayerId::WIRES);
                let width = match (*is_bus, schematic) {
                    (true, true) => r.line * 2.5 * zoom_scale,
                    (true, false) => r.line * 2.5,
                    // From a one-pixel line at zoom 1 to the zoomed width
                    // by zoom 2.5.
                    (false, true) if zoom > 1.0 => {
                        let target = (r.line * 0.85 * zoom_scale).max(1.0);
                        1.0 + (target - 1.0) * ((zoom - 1.0) / 1.5).min(1.0)
                    }
                    (false, _) => HAIRLINE,
                };
                let p = path(points.iter().map(|&p| r.px(p)), false);
                r.stroke(&p, width, r.ink(tone.rgba(stroke.with_opacity(layer_op))));
            }
            Primitive::Marker { pos, kind, color } => {
                let (outline, filled) = marker_outline(*pos, *kind);
                let p = path(outline.iter().map(|&p| r.px(p)), true);
                let c = r.ink(tone.rgba(color.with_opacity(layer_op)));
                if filled {
                    r.fill(&p, c);
                }
                r.stroke(&p, HAIRLINE, c);
            }
            Primitive::Label { .. } => {}
            Primitive::Symbol(sym) => {
                let stroke = r.ink(tone.rgba(sym.stroke.with_opacity(layer_op)));
                let outline = gate_outline(sym.kind, sym.min, sym.max);
                for (i, part) in outline.iter().enumerate() {
                    let closed = part.first() == part.last();
                    let p = path(part.iter().map(|&p| r.px(p)), closed);
                    if let (0, Some(fill)) = (i, sym.fill) {
                        r.fill(&p, r.fill_ink(tone.fill_rgba(fill.with_opacity(layer_op))));
                    }
                    r.stroke(&p, (r.line * 1.5 * zoom_scale).max(1.0), stroke);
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
                    let (col, row, text) = symbol_text(camera, sym);
                    let len = text.chars().count() as i32;
                    r.text((col, row), text, stroke);
                    if len > 0 {
                        scratch.placer.reserve_symbol_text(col, col + len, row);
                    }
                }
            }
        }
    }
    for p in scratch.placer.place(scene, &layers, camera, highlight, ctx) {
        let text = p.text(scene);
        if !text.trim().is_empty() {
            let len = text.chars().count() as i32;
            let (x0, y0) = (f64::from(p.col) * fw, f64::from(p.row) * fh);
            let (x1, y1) = (f64::from(p.col + len) * fw, f64::from(p.row + 1) * fh);
            let pill = if light { LIGHT_PILL_BG } else { LABEL_PILL_BG };
            r.blend_box(x0 as f32, y0 as f32, x1 as f32, y1 as f32, pill);
        }
        r.text((p.col, p.row), text, p.color);
    }
    r.pixmap
}

struct Raster<'a> {
    pixmap: Pixmap,
    camera: &'a Camera,
    fw: f64,
    fh: f64,
    /// Pixel unit of the bus width, double-border inset and gate outline;
    /// 1-bit strokes are [`HAIRLINE`]s.
    line: f32,
    /// A white page: lines and text at half their brightness, fills at a
    /// fifth of their alpha, as the SVG's light theme draws them.
    light: bool,
}

/// tiny-skia's one-pixel hairline stroke width.
const HAIRLINE: f32 = 0.0;

/// How far tiny-skia's round cap moves the open end of a hairline: the area
/// of a half circle of diameter 1.
const CAP: f32 = std::f32::consts::FRAC_PI_8;

impl Raster<'_> {
    fn ink(&self, c: Rgba) -> Rgba {
        if self.light {
            Rgba {
                r: c.r / 2,
                g: c.g / 2,
                b: c.b / 2,
                a: c.a,
            }
        } else {
            c
        }
    }

    fn fill_ink(&self, c: Rgba) -> Rgba {
        let a = if self.light { c.a / 5 } else { c.a };
        Rgba { a, ..c }
    }

    fn px(&self, p: Point) -> (f32, f32) {
        let (x, y) = self.px64(p);
        (x as f32, y as f32)
    }

    fn px64(&self, p: Point) -> (f64, f64) {
        let (x, y) = self.camera.world_to_screen(p);
        (x * self.fw, y * self.fh)
    }

    /// Twice the area over the perimeter of the closed polygon `points`, in
    /// pixels: the width of a thin ribbon, however it bends.
    fn ribbon_width(&self, points: &[Point]) -> f32 {
        let (mut area, mut perimeter) = (0.0, 0.0);
        let mut prev = self.px64(points[points.len() - 1]);
        for &pt in points {
            let q = self.px64(pt);
            area += prev.0 * q.1 - q.0 * prev.1;
            perimeter += (q.0 - prev.0).hypot(q.1 - prev.1);
            prev = q;
        }
        (area.abs() / perimeter) as f32
    }

    /// The die's corners in pixels.
    fn die_corners(&self, die: &DieMap) -> (f64, f64, f64, f64) {
        let (x0, y0) = self.px64(Point::new(die.bounds.min_x, die.bounds.min_y));
        let (x1, y1) = self.px64(Point::new(die.bounds.max_x, die.bounds.max_y));
        (x0, y0, x1, y1)
    }

    /// Blends the optical die view `mix` of the way over the background.
    fn die(&mut self, die: &DieMap, mix: f32) {
        let corners = self.die_corners(die);
        let w = self.pixmap.width() as usize;
        let bounds = (w as i32, self.pixmap.height() as i32);
        let k = die_alpha(mix);
        let px = self.pixmap.data_mut().as_chunks_mut::<4>().0;
        die_dots(die, corners, bounds, |x, y, run| {
            let at = y as usize * w + x as usize;
            for (px, &c) in px[at..at + run.len()].iter_mut().zip(run) {
                blend(px, c, k);
            }
        });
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

    /// One character per cell from the cell `(start, y)`; characters
    /// outside printable ASCII, other than `★` and `…`, render as `?`.
    /// Each glyph dot covers the whole pixels tiny-skia's non-anti-aliased
    /// rect fill would.
    fn text(&mut self, (start, y): (i32, i32), text: &str, c: Rgba) {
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

/// The share of the die over the background at `mix`, out of 255.
fn die_alpha(mix: f32) -> u32 {
    (mix * 255.0 + 0.5) as u32
}

/// The pixmap's sides for `area` at `font_size` pixels per cell, and the
/// cell size drawn with. tiny-skia holds rows up to `i32::MAX` bytes and
/// `usize::MAX` bytes in all, so a frame past either shrinks both sides by
/// one factor.
fn pixmap_size(area: Rect, font_size: (u16, u16)) -> (u32, u32, f64, f64) {
    const ROW: u64 = (i32::MAX / 4) as u64;
    let total = u64::try_from(usize::MAX).unwrap_or(u64::MAX) / 4;
    let side = |cells: u16, px: f64| ((f64::from(cells) * px) as u64).max(1);
    let (mut fw, mut fh) = (f64::from(font_size.0), f64::from(font_size.1));
    loop {
        let (w, h) = (side(area.width, fw), side(area.height, fh));
        if w <= ROW && w * h <= total {
            return (w as u32, h as u32, fw, fh);
        }
        let k = (ROW as f64 / w as f64).min((total as f64 / (w * h) as f64).sqrt());
        (fw, fh) = (fw * k.min(0.999), fh * k.min(0.999));
    }
}

/// Moves `px` `k / 255` of the way to `c`. Every pixel is opaque, so
/// premultiplied is plain RGB; a full share writes the alpha too.
fn blend(px: &mut [u8; 4], c: Rgba, k: u32) {
    if k >= 255 {
        *px = [c.r, c.g, c.b, 255];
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
    // The ellipsis of a label cut to fit: three dots on the bottom row.
    if ch == '…' {
        return &[0x40, 0x00, 0x40, 0x00, 0x40];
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use super::*;
    use crate::ir::ModuleId;
    use crate::phys::DieTile;
    use crate::scene::Aabb;

    /// RC06's 1500 x 900 die frame drawn as `GfxSurface` draws it, into the
    /// last frame's pixmap with the same scratch; the median after warm-up.
    #[test]
    #[ignore = "release timing: cargo test --release --lib reused_scratch -- --ignored --nocapture"]
    fn die_frame_into_a_reused_scratch_takes_under_8_ms() {
        let mut s = 0x9E37_79B9_u32;
        let tiles = (0..256 * 256)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let [a, b, c, d] = s.to_le_bytes();
                DieTile {
                    density: a.max(1),
                    stack_height: b,
                    anisotropy: c as i8,
                    grating: d,
                }
            })
            .collect();
        let mut scene = Scene::new(ModuleId(0), "die");
        scene.die_map = Some(Arc::new(DieMap {
            bounds: Aabb::new(0.0, 0.0, 150.0, 45.0),
            width: 256,
            height: 256,
            tiles,
        }));
        let (area, camera) = (Rect::new(0, 0, 150, 45), Camera::default());
        let ctx = FrameContext {
            die_view: true,
            ..FrameContext::default()
        };
        let (mut pixmap, mut scratch) = (None, RasterScratch::default());
        let mut ms: Vec<f64> = (0..18)
            .map(|_| {
                let start = Instant::now();
                let frame = rasterize_to_pixmap(
                    &scene,
                    &camera,
                    None,
                    area,
                    (10, 20),
                    ctx,
                    pixmap.take(),
                    &mut scratch,
                );
                let took = start.elapsed().as_secs_f64() * 1e3;
                pixmap = Some(frame);
                took
            })
            .skip(3)
            .collect();
        ms.sort_by(f64::total_cmp);
        let median = ms[ms.len() / 2];
        println!("raster: 1500x900 die frame {median:.2} ms (reused pixmap and scratch)");
        #[cfg(not(debug_assertions))]
        assert!(median < 8.0, "1500x900 die frame {median:.2} ms");
    }
}
