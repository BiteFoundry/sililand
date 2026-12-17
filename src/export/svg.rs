use std::fmt::{self, Display};
use std::io;
use std::ops::Range;

use super::PageFit;
use crate::ir::GateKind;
use crate::render::geom::{GateBox, marker_shape};
use crate::scene::{
    Aabb, Anchor, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SvgTheme {
    #[default]
    Dark,
    Light,
    /// Pen-plotter output: white paper, one ink, strokes only. Blocks are
    /// hatched and wires are cut where they would cross a block.
    Plotter,
}

/// Pixels per world unit. World units are terminal cells, which are about
/// twice as tall as they are wide, so the SVG keeps the terminal proportions.
const CELL_W: f64 = 10.0;
const CELL_H: f64 = 20.0;
/// Margin around the scene bounds, in world units.
const PAD: f64 = 2.0;

/// Half-size of a marker, in pixels.
const MARKER: f64 = 5.0;

/// Share of a curved gate's width taken by the pin leads on each side.
const LEAD: f64 = 0.2;
/// Hatch spacing in pixels: dense cross-hatch for user modules, a wider
/// single hatch for everything else.
const HATCH_DENSE: f64 = 8.0;
const HATCH_WIDE: f64 = 12.0;
/// Gap between hatch lines and outlines or text, in pixels.
const HATCH_INSET: f64 = 4.0;
/// Largest `width` or `height` the svg element states, in pixels; a larger
/// document states both scaled down together, its coordinates unchanged.
const MAX_DISPLAY: f64 = 8_388_607.0;

/// The svg element's `width` and `height` for a document `w × h` pixels.
fn display_size(w: f64, h: f64) -> (f64, f64) {
    let k = (MAX_DISPLAY / w.max(h)).min(1.0);
    (w * k, h * k)
}

/// Renders every visible layer of `scene` as a standalone SVG document with
/// one `<g id="layer-...">` per layer in `z_order`.
pub fn export_svg(scene: &Scene, theme: SvgTheme) -> String {
    let mut out = Vec::new();
    write_svg(scene, theme, &mut out).expect("writing to memory cannot fail");
    String::from_utf8(out).expect("the SVG writer emits UTF-8")
}

/// Streams the document [`export_svg`] returns into `w`.
pub fn write_svg(scene: &Scene, theme: SvgTheme, w: impl io::Write) -> io::Result<()> {
    write_svg_with_options(scene, theme, None, w)
}

/// [`write_svg`] on the page `fit` names, when given.
pub fn write_svg_with_options(
    scene: &Scene,
    theme: SvgTheme,
    fit: Option<PageFit>,
    mut w: impl io::Write,
) -> io::Result<()> {
    if scene.isotropic_svg {
        return write_physical_svg(scene, theme, fit, &mut w);
    }
    let (b, ..) = frame(scene);
    let (width, height) = (b.width() * CELL_W, b.height() * CELL_H);
    let view = [b.min_x * CELL_W, b.min_y * CELL_H, width, height];
    open_svg(&mut w, view, 1, fit, "16", theme)?;

    let groups = Groups::new(scene);
    // Blocks sit below buses and wires, so paint order cannot hide the lines
    // that cross them; the plotter cuts those lines out of every visible block.
    let mut masks: Vec<[f64; 4]> = Vec::new();
    // Hatching stops at text so names stay readable.
    let mut text: Vec<[f64; 4]> = Vec::new();
    if theme == SvgTheme::Plotter {
        for item in scene.items.iter().filter(|i| groups.shows(i.layer)) {
            match &item.primitive {
                // Overlay highlights frame blocks; they cut and hide nothing.
                Primitive::Rect { min, max, .. }
                    if !item.layer.is_layout() && !item.layer.is_overlay() =>
                {
                    masks.push(bbox(*min, *max));
                }
                Primitive::Symbol(sym) if !item.layer.is_layout() && !item.layer.is_overlay() => {
                    masks.push(bbox(sym.min, sym.max));
                }
                Primitive::Label { .. } => {
                    let b = item.bounds();
                    text.push([
                        b.min_x * CELL_W - HATCH_INSET,
                        b.min_y * CELL_H,
                        b.max_x * CELL_W + HATCH_INSET,
                        b.max_y * CELL_H,
                    ]);
                }
                _ => {}
            }
        }
    }
    let (masks, text, none) = (Near::new(masks), Near::new(text), Near::new(Vec::new()));
    for (layer, items) in groups.iter() {
        open_group(&mut w, layer, theme)?;
        // Overlay path lines run unbroken across the blocks they connect.
        let uncut = layer.id.is_layout() || layer.id.is_overlay();
        let layer_masks = if uncut { &none } else { &masks };
        let hatched = theme == SvgTheme::Plotter && !layer.id.is_overlay();
        for item in items.iter().filter(|i| i.layer == layer.id) {
            primitive(&mut w, &item.primitive, theme, hatched, layer_masks, &text)?;
        }
        w.write_all(b"  </g>\n")?;
    }
    w.write_all(b"</svg>\n")
}

pub(super) fn background(theme: SvgTheme) -> &'static str {
    match theme {
        SvgTheme::Dark => "#11151c",
        SvgTheme::Light | SvgTheme::Plotter => "#ffffff",
    }
}

/// Visible layers in paint order and, per visible layer id, the items from
/// its first to past its last: each group streams its items, those of the
/// span on its layer, straight from the scene in scene order.
struct Groups<'s> {
    items: &'s [SceneItem],
    layers: Vec<&'s Layer>,
    spans: Vec<(LayerId, Range<usize>)>,
}

impl<'s> Groups<'s> {
    fn new(scene: &'s Scene) -> Self {
        let mut layers: Vec<&Layer> = scene.layers.iter().filter(|l| l.visible).collect();
        layers.sort_by_key(|l| l.z_order);
        let mut spans: Vec<(LayerId, Range<usize>)> = layers.iter().map(|l| (l.id, 0..0)).collect();
        spans.sort_unstable_by_key(|s| s.0);
        spans.dedup_by_key(|s| s.0);
        for (i, item) in scene.items.iter().enumerate() {
            if let Ok(k) = spans.binary_search_by_key(&item.layer, |s| s.0) {
                let span = &mut spans[k].1;
                *span = if span.end == 0 { i } else { span.start }..i + 1;
            }
        }
        let items = &scene.items[..];
        Self {
            items,
            layers,
            spans,
        }
    }

    fn shows(&self, id: LayerId) -> bool {
        self.spans.binary_search_by_key(&id, |s| s.0).is_ok()
    }

    /// Each layer with the scene's items from its first to past its last.
    fn iter(&self) -> impl Iterator<Item = (&'s Layer, &'s [SceneItem])> + '_ {
        self.layers.iter().map(|&l| {
            let k = self.spans.binary_search_by_key(&l.id, |s| s.0);
            (
                l,
                k.map_or(&[][..], |k| &self.items[self.spans[k].1.clone()]),
            )
        })
    }
}

/// Boxes on a grid of about one bucket per box over their extent, so a
/// lookup reads only the buckets its area covers. A box over more than
/// `WIDE` buckets sits apart in `wide` and is checked by every lookup.
struct Near {
    boxes: Vec<[f64; 4]>,
    origin: [f64; 2],
    cell: [f64; 2],
    n: usize,
    /// The boxes of bucket `row * n + col` are `ids[starts[b]..starts[b + 1]]`.
    starts: Vec<usize>,
    ids: Vec<usize>,
    wide: Vec<usize>,
}

impl Near {
    const WIDE: usize = 16;

    fn new(boxes: Vec<[f64; 4]>) -> Self {
        let n = (boxes.len() as f64).sqrt().ceil().max(1.0) as usize;
        let lo = |i: usize| (boxes.iter()).fold(f64::INFINITY, |m, b| m.min(b[i]).min(b[i + 2]));
        let hi =
            |i: usize| (boxes.iter()).fold(f64::NEG_INFINITY, |m, b| m.max(b[i]).max(b[i + 2]));
        let origin = [lo(0), lo(1)];
        // One bucket on an axis without a finite extent.
        let cell = [0, 1]
            .map(|i| Some((hi(i) - origin[i]) / n as f64).filter(|c| *c > 0.0 && c.is_finite()));
        let cell = cell.map(|c| c.unwrap_or(f64::INFINITY));
        let mut near = Self {
            boxes,
            origin,
            cell,
            n,
            starts: Vec::new(),
            ids: Vec::new(),
            wide: Vec::new(),
        };
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        for (i, b) in near.boxes.iter().enumerate() {
            let (cols, rows) = near.span(b);
            if cols.len() * rows.len() > Self::WIDE {
                near.wide.push(i);
            } else {
                pairs.extend(rows.flat_map(|r| cols.clone().map(move |c| (r * n + c, i))));
            }
        }
        pairs.sort_unstable();
        near.starts = (0..=n * n)
            .map(|b| pairs.partition_point(|p| p.0 < b))
            .collect();
        near.ids = pairs.into_iter().map(|p| p.1).collect();
        near
    }

    fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }

    /// The bucket columns and rows `b` covers, either way round.
    fn span(&self, b: &[f64; 4]) -> (Range<usize>, Range<usize>) {
        let at = |v: f64, i: usize| {
            (((v - self.origin[i]) / self.cell[i]).floor().max(0.0) as usize).min(self.n - 1)
        };
        let axis = |i: usize| at(b[i].min(b[i + 2]), i)..at(b[i].max(b[i + 2]), i) + 1;
        (axis(0), axis(1))
    }

    /// The boxes that reach into `area`, in their order; the others cannot
    /// cut anything inside it.
    fn near(&self, area: [f64; 4]) -> Vec<[f64; 4]> {
        let (cols, rows) = self.span(&area);
        let mut ids = self.wide.clone();
        for row in rows.map(|r| r * self.n) {
            ids.extend_from_slice(
                &self.ids[self.starts[row + cols.start]..self.starts[row + cols.end]],
            );
        }
        ids.sort_unstable();
        ids.dedup();
        let boxes = ids.into_iter().map(|i| self.boxes[i]);
        boxes.filter(|b| touches(b, &area)).collect()
    }
}

fn open_group(w: &mut impl io::Write, layer: &Layer, theme: SvgTheme) -> io::Result<()> {
    let name = layer.name.to_lowercase();
    if layer.opacity < 255 && theme != SvgTheme::Plotter {
        writeln!(
            w,
            r#"  <g id="layer-{}" opacity="{:.2}">"#,
            Escaped(&name),
            f64::from(layer.opacity) / 255.0
        )
    } else {
        writeln!(w, r#"  <g id="layer-{}">"#, Escaped(&name))
    }
}

/// Writes one item as an indented line; items with nothing to draw write
/// nothing. `hatched` hatches a Plotter box.
fn primitive(
    w: &mut impl io::Write,
    p: &Primitive,
    theme: SvgTheme,
    hatched: bool,
    masks: &Near,
    text: &Near,
) -> io::Result<()> {
    match p {
        Primitive::Rect {
            min,
            max,
            fill,
            stroke,
            double_border,
        } => {
            let b @ [x0, y0, x1, y1] = bbox(*min, *max);
            let stroke = Hex(ink(*stroke, theme));
            w.write_all(b"    ")?;
            rect(w, x0, y0, x1, y1, Fill(*fill, theme), stroke)?;
            // The inner border would turn inside out on a box under 6px.
            if *double_border && x1 - x0 >= 6.0 && y1 - y0 >= 6.0 {
                rect(
                    w,
                    x0 + 3.0,
                    y0 + 3.0,
                    x1 - 3.0,
                    y1 - 3.0,
                    r#"fill="none""#,
                    stroke,
                )?;
            }
            if hatched {
                let (gap, dirs): (f64, &[f64]) = if *double_border {
                    (HATCH_DENSE, &[1.0, -1.0])
                } else {
                    (HATCH_WIDE, &[-1.0])
                };
                hatch(w, b, None, gap, dirs, stroke, &text.near(b))?;
            }
        }
        Primitive::Symbol(sym) => {
            let b @ [x0, y0, x1, y1] = bbox(sym.min, sym.max);
            let g = Gate::new(sym.kind, b);
            let (bx0, Point { x: tx, y: cy }, hh) = (g.0.x0(), g.0.center(), g.0.h() * 0.5);
            let stroke = Hex(ink(sym.stroke, theme));
            let line_paint = LinePaint(stroke);
            w.write_all(b"    ")?;
            write!(
                w,
                r#"<path d="{}" {} stroke="{stroke}" stroke-width="1.5"/>"#,
                g.outline(),
                Fill(sym.fill, theme)
            )?;
            // Wires end on the bounding box; lead each pin in to the outline.
            for (ys, right) in [(&sym.pin_ys_left, false), (&sym.pin_ys_right, true)] {
                for &y in ys {
                    let y = px(Point::new(0.0, y)).1;
                    let edge = if right { x1 } else { x0 };
                    let to = g.pin_x(y, right);
                    if (edge - to).abs() > 0.05 {
                        line(w, (edge, y), (to, y), stroke, "1.5")?;
                    }
                }
            }
            match sym.kind {
                GateKind::Xor => write!(
                    w,
                    r#"<path d="M{} A{} 0 0 1 {}" {line_paint}/>"#,
                    Pt(bx0, y0),
                    Pt(g.depth(), hh),
                    Pt(bx0, y1)
                )?,
                GateKind::Not => {
                    let r = g.bubble();
                    let cx = g.0.x1() - r;
                    write!(
                        w,
                        r#"<circle cx="{}" cy="{}" r="{}" {line_paint}/>"#,
                        Num1(cx),
                        Num1(cy),
                        Num1(r)
                    )?;
                }
                GateKind::Dff => {
                    let (yc, k) = (cy + hh * 0.5, hh * 0.3);
                    write!(
                        w,
                        r#"<polyline points="{} {} {}" {line_paint}/>"#,
                        Pt(x0, yc - k),
                        Pt(x0 + k, yc),
                        Pt(x0, yc + k)
                    )?;
                }
                _ => {}
            }
            let mut holes = Vec::new();
            if !matches!(
                sym.kind,
                GateKind::And | GateKind::Or | GateKind::Xor | GateKind::Not
            ) {
                let half = sym.kind.symbol_text().chars().count() as f64 * CELL_W * 0.5;
                holes.push([
                    tx - half - HATCH_INSET,
                    cy - CELL_H * 0.5,
                    tx + half + HATCH_INSET,
                    cy + CELL_H * 0.5,
                ]);
                write!(
                    w,
                    r#"<text x="{}" y="{}" {} text-anchor="middle" dominant-baseline="middle">{}</text>"#,
                    Num1(tx),
                    Num1(cy),
                    TextPaint(stroke, theme),
                    Escaped(sym.kind.symbol_text())
                )?;
            }
            if theme == SvgTheme::Plotter {
                holes.extend(text.near(b));
                hatch(w, b, Some(&g), HATCH_WIDE, &[-1.0], stroke, &holes)?;
            }
        }
        Primitive::Polygon {
            points,
            fill,
            stroke,
        } => {
            if points.len() < 2 {
                return Ok(());
            }
            w.write_all(b"    <polygon points=\"")?;
            write_points(w, points.iter().map(|p| px(*p)), Num1)?;
            write!(
                w,
                r#"" {} stroke="{}" stroke-width="1.5" stroke-linejoin="round"/>"#,
                Fill(*fill, theme),
                Hex(ink(*stroke, theme)),
            )?;
        }
        Primitive::Polyline {
            points,
            is_bus,
            stroke,
        } => {
            let (stroke, width) = (
                Hex(ink(*stroke, theme)),
                if *is_bus { "2.5" } else { "1.2" },
            );
            if masks.is_empty() {
                w.write_all(b"    ")?;
                polyline(w, points.iter().map(|p| px(*p)), stroke, width)?;
            } else {
                let points: Vec<(f64, f64)> = points.iter().map(|p| px(*p)).collect();
                let runs = cut(&points, |reach| masks.near(reach));
                if runs.is_empty() {
                    return Ok(());
                }
                w.write_all(b"    ")?;
                for run in runs {
                    polyline(w, run.into_iter(), stroke, width)?;
                }
            }
        }
        Primitive::Marker { pos, kind, color } => {
            let (x, y) = px(*pos);
            let c = Hex(ink(*color, theme));
            let (shape, filled) = marker_shape(*kind);
            let paint = MarkerPaint(c, filled && theme != SvgTheme::Plotter);
            if *kind == MarkerKind::Junction {
                write!(
                    w,
                    r#"    <circle cx="{}" cy="{}" r="3.5" {paint}/>"#,
                    Num1(x),
                    Num1(y)
                )?;
            } else {
                w.write_all(b"    <polygon points=\"")?;
                let corners = shape
                    .iter()
                    .map(|(dx, dy)| (x + dx * MARKER, y + dy * MARKER));
                write_points(w, corners, Num1)?;
                write!(w, r#"" {paint}/>"#)?;
            }
        }
        Primitive::Label {
            pos,
            text,
            anchor,
            color,
        } => {
            // Text occupies the cell row [y, y + 1); the baseline sits low in it.
            write!(
                w,
                r#"    <text x="{}" y="{}" text-anchor="{}" {}>{}</text>"#,
                Num1(pos.x * CELL_W),
                Num1((pos.y + 0.75) * CELL_H),
                text_anchor(*anchor),
                TextPaint(Hex(ink(*color, theme)), theme),
                Escaped(text),
            )?;
        }
    }
    w.write_all(b"\n")
}

fn text_anchor(anchor: Anchor) -> &'static str {
    match anchor {
        Anchor::Left => "start",
        Anchor::Center => "middle",
        Anchor::Right => "end",
    }
}

fn rect(
    w: &mut impl io::Write,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    fill: impl Display,
    stroke: Hex,
) -> io::Result<()> {
    write!(
        w,
        r#"<rect x="{}" y="{}" width="{}" height="{}" {fill} stroke="{stroke}" stroke-width="1.5"/>"#,
        Num1(x0),
        Num1(y0),
        Num1(x1 - x0),
        Num1(y1 - y0),
    )
}

fn polyline(
    w: &mut impl io::Write,
    points: impl Iterator<Item = (f64, f64)>,
    stroke: Hex,
    width: &str,
) -> io::Result<()> {
    w.write_all(b"<polyline points=\"")?;
    write_points(w, points, Num1)?;
    write!(
        w,
        r#"" fill="none" stroke="{stroke}" stroke-width="{width}" stroke-linejoin="round" stroke-linecap="round"/>"#
    )
}

/// Space-separated `x,y` pairs, each coordinate shown through `num`.
fn write_points<N: Display>(
    w: &mut impl io::Write,
    points: impl Iterator<Item = (f64, f64)>,
    num: impl Fn(f64) -> N,
) -> io::Result<()> {
    for (i, (x, y)) in points.enumerate() {
        let sep = if i == 0 { "" } else { " " };
        write!(w, "{sep}{},{}", num(x), num(y))?;
    }
    Ok(())
}

/// Centre of the cell containing a world point, in SVG pixels.
fn px(p: Point) -> (f64, f64) {
    ((p.x + 0.5) * CELL_W, (p.y + 0.5) * CELL_H)
}

/// Scene colours are chosen for dark backgrounds; the light theme halves
/// them so strokes and text stay readable on white.
pub(super) fn ink(c: Rgba, theme: SvgTheme) -> Rgba {
    match theme {
        SvgTheme::Dark => c,
        SvgTheme::Light => Rgba::rgb(c.r / 2, c.g / 2, c.b / 2),
        SvgTheme::Plotter => Rgba::rgb(0x11, 0x11, 0x11),
    }
}

/// Pixel box `[x0, y0, x1, y1]` spanned by two world corners.
fn bbox(min: Point, max: Point) -> [f64; 4] {
    let (x0, y0) = px(Point::new(min.x.min(max.x), min.y.min(max.y)));
    let (x1, y1) = px(Point::new(min.x.max(max.x), min.y.max(max.y)));
    [x0, y0, x1, y1]
}

/// Whether two closed boxes share any point.
fn touches(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

fn line(
    w: &mut impl io::Write,
    (ax, ay): (f64, f64),
    (bx, by): (f64, f64),
    stroke: Hex,
    width: &str,
) -> io::Result<()> {
    write!(
        w,
        r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{stroke}" stroke-width="{width}"/>"#,
        Num1(ax),
        Num1(ay),
        Num1(bx),
        Num1(by)
    )
}

/// Pixel geometry of a gate symbol: the shared body, which leaves room
/// for pin leads only on the curved gates and the MUX.
struct Gate(GateBox);

impl Gate {
    fn new(kind: GateKind, [x0, y0, x1, y1]: [f64; 4]) -> Self {
        let lead = match kind {
            GateKind::And | GateKind::Or | GateKind::Xor | GateKind::Not | GateKind::Mux => LEAD,
            _ => 0.0,
        };
        Self(GateBox::new(
            kind,
            Point::new(x0, y0),
            Point::new(x1, y1),
            lead,
        ))
    }

    /// How far the OR back curves into the body.
    fn depth(&self) -> f64 {
        (self.0.x1() - self.0.or_x0()) * 0.25
    }

    /// Radius of the NOT output bubble.
    fn bubble(&self) -> f64 {
        self.0.w() * 0.1
    }

    /// Horizontal radius of the two OR arcs that meet at the tip. Each arc is
    /// centred on the opposite corner of the body, so the tip is pointed.
    fn or_rx(&self) -> f64 {
        (self.0.x1() - self.0.or_x0()) / 0.75_f64.sqrt()
    }

    fn outline(&self) -> Outline<'_> {
        Outline(self)
    }

    /// Horizontal extent `(left, right)` of the gate body at pixel row `y`.
    fn span(&self, y: f64) -> (f64, f64) {
        let g = &self.0;
        let (bx0, bx1, y0, y1, hh) = (g.x0(), g.x1(), g.min.y, g.max.y, g.h() * 0.5);
        if hh <= 0.0 {
            // A flat gate has no curve to follow.
            return (bx0, bx1);
        }
        let dy = y - g.center().y;
        let round = (1.0 - (dy / hh).powi(2)).max(0.0).sqrt();
        match g.kind {
            GateKind::And => {
                let rx = g.w() * 0.5;
                (bx0, bx1 - rx + rx * round)
            }
            GateKind::Or | GateKind::Xor => {
                let u = (y1 - y).max(y - y0) / (2.0 * hh);
                let right = g.or_x0() + self.or_rx() * (1.0 - u * u).max(0.0).sqrt();
                (g.or_x0() + self.depth() * round, right)
            }
            GateKind::Not => {
                let r = self.bubble();
                let tip = bx1 - 2.0 * r;
                if dy.abs() < r {
                    (bx0, tip + r + (r * r - dy * dy).sqrt())
                } else {
                    (bx0, bx0 + (tip - bx0) * (1.0 - dy.abs() / hh))
                }
            }
            GateKind::Mux => {
                let t = ((y - y0).min(y1 - y) / g.mux_taper()).min(1.0);
                (bx0, bx0 + g.w() * t)
            }
            _ => (g.min.x, g.max.x),
        }
    }

    /// Where a pin lead at row `y` meets the outline. XOR inputs stop at the
    /// back arc, which runs parallel to the body's concave back.
    fn pin_x(&self, y: f64, right: bool) -> f64 {
        let (left, r) = self.span(y);
        if right {
            r
        } else {
            left - (self.0.or_x0() - self.0.x0())
        }
    }
}

/// SVG path data of a gate's body outline.
struct Outline<'a>(&'a Gate);

impl Display for Outline<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let g = self.0;
        let b = &g.0;
        let (x0, y0, x1, y1) = (b.min.x, b.min.y, b.max.x, b.max.y);
        let (bx0, bx1, ox) = (b.x0(), b.x1(), b.or_x0());
        let (cy, hh) = (b.center().y, b.h() * 0.5);
        match b.kind {
            GateKind::And => {
                let rx = b.w() * 0.5;
                write!(
                    f,
                    "M{} H{} A{} 0 0 1 {} H{} Z",
                    Pt(bx0, y0),
                    Num1(bx1 - rx),
                    Pt(rx, hh),
                    Pt(bx1 - rx, y1),
                    Num1(bx0)
                )
            }
            GateKind::Or | GateKind::Xor => {
                let r = Pt(g.or_rx(), 2.0 * hh);
                write!(
                    f,
                    "M{} A{r} 0 0 1 {} A{r} 0 0 1 {} A{} 0 0 0 {} Z",
                    Pt(ox, y0),
                    Pt(bx1, cy),
                    Pt(ox, y1),
                    Pt(g.depth(), hh),
                    Pt(ox, y0)
                )
            }
            GateKind::Not => {
                let tip = bx1 - 2.0 * g.bubble();
                write!(f, "M{} L{} L{} Z", Pt(bx0, y0), Pt(tip, cy), Pt(bx0, y1))
            }
            GateKind::Mux => {
                let q = b.mux_taper();
                write!(
                    f,
                    "M{} L{} L{} L{} Z",
                    Pt(bx0, y0),
                    Pt(bx1, y0 + q),
                    Pt(bx1, y1 - q),
                    Pt(bx0, y1)
                )
            }
            _ => write!(
                f,
                "M{} H{} V{} H{} Z",
                Pt(x0, y0),
                Num1(x1),
                Num1(y1),
                Num1(x0)
            ),
        }
    }
}

/// 45° hatch lines `gap` pixels apart inside box `b`, or inside the outline of
/// `gate` when there is one, cut around the `holes`. Each `dir` is +1 for `\` or
/// -1 for `/`. Lines sit on multiples of `gap`, so neighbouring shapes share
/// one pattern, and their ends sit on 0.5px rows from the top inset.
fn hatch(
    w: &mut impl io::Write,
    [x0, y0, x1, y1]: [f64; 4],
    gate: Option<&Gate>,
    gap: f64,
    dirs: &[f64],
    stroke: Hex,
    holes: &[[f64; 4]],
) -> io::Result<()> {
    const STEP: f64 = 0.5;
    let (ya, yb) = (y0 + HATCH_INSET, y1 - HATCH_INSET);
    if yb <= ya {
        return Ok(());
    }
    let rows = ((yb - ya) / STEP) as usize;
    let row = |i: usize| ya + i as f64 * STEP;
    let span = |y| gate.map_or((x0, x1), |g| g.span(y));
    let mut runs = Vec::new();
    for &dir in dirs {
        // A line is x = dir * y + k.
        let lo = x0 - (dir * ya).max(dir * yb);
        let hi = x1 - (dir * ya).min(dir * yb);
        for j in (lo / gap).ceil() as i64..=(hi / gap).floor() as i64 {
            let k = j as f64 * gap;
            let inside = |i: usize| {
                let y = row(i);
                let (l, r) = span(y);
                let x = dir * y + k;
                x >= l + HATCH_INSET && x <= r - HATCH_INSET
            };
            // A run ends one row before the first row outside it.
            let end = |i: usize| {
                if i == rows {
                    row(rows)
                } else {
                    row(i + 1) - STEP
                }
            };
            runs.clear();
            if gate.is_none() {
                // A line crosses a box in one run: start from the rows where it
                // meets the inset sides and settle each end on the rows above.
                let (ea, eb) = ((x0 + HATCH_INSET - k) * dir, (x1 - HATCH_INSET - k) * dir);
                let guess = |y: f64| ((y - ya) / STEP).clamp(0.0, rows as f64);
                let mut first = guess(ea.min(eb)).ceil() as usize;
                while first > 0 && inside(first - 1) {
                    first -= 1;
                }
                while first <= rows && !inside(first) {
                    first += 1;
                }
                if first <= rows {
                    let mut last = (guess(ea.max(eb)).floor() as usize).max(first);
                    while last < rows && inside(last + 1) {
                        last += 1;
                    }
                    while !inside(last) {
                        last -= 1;
                    }
                    runs.push((row(first), end(last)));
                }
            } else {
                let mut start = None;
                for i in 0..=rows {
                    match (inside(i), start) {
                        (true, None) => start = Some(i),
                        (false, Some(a)) => {
                            runs.push((row(a), end(i - 1)));
                            start = None;
                        }
                        _ => {}
                    }
                }
                runs.extend(start.map(|a| (row(a), end(rows))));
            }
            for &(a, b) in runs.iter().filter(|(a, b)| b > a) {
                let near = |area| {
                    holes
                        .iter()
                        .filter(|h| touches(h, &area))
                        .copied()
                        .collect()
                };
                for piece in cut(&[(dir * a + k, a), (dir * b + k, b)], near) {
                    line(w, piece[0], piece[1], stroke, "0.6")?;
                }
            }
        }
    }
    Ok(())
}

/// Splits a polyline into the runs outside every mask's interior. Points on
/// a mask's edge, such as pin ends, are kept. `near` gives the masks that
/// reach into an area; the others cannot cut anything inside it.
fn cut(
    points: &[(f64, f64)],
    near: impl FnOnce([f64; 4]) -> Vec<[f64; 4]>,
) -> Vec<Vec<(f64, f64)>> {
    let Some(&(x, y)) = points.first() else {
        return Vec::new();
    };
    let reach = points
        .iter()
        .fold([x, y, x, y], |[x0, y0, x1, y1], &(x, y)| {
            [x0.min(x), y0.min(y), x1.max(x), y1.max(y)]
        });
    let masks = near(reach);
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut joined = false;
    let mut holes: Vec<(f64, f64)> = Vec::new();
    let mut keep = Vec::new();
    for seg in points.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        holes.clear();
        holes.extend(masks.iter().filter_map(|m| interior(a, b, *m)));
        holes.sort_by(|p, q| p.0.total_cmp(&q.0));
        let mut t = 0.0;
        keep.clear();
        for &(t0, t1) in &holes {
            if t0 > t {
                keep.push((t, t0));
            }
            t = t.max(t1);
        }
        if t < 1.0 {
            keep.push((t, 1.0));
        }
        for &(t0, t1) in &keep {
            let end = lerp(a, b, t1);
            match runs.last_mut() {
                Some(run) if joined && t0 == 0.0 => run.push(end),
                _ => runs.push(vec![lerp(a, b, t0), end]),
            }
        }
        joined = keep.last().is_some_and(|k| k.1 == 1.0);
    }
    runs
}

/// Parameter range of segment `a -> b` inside the box `m` (Liang–Barsky),
/// or `None` when the segment misses the interior or only runs along an edge.
fn interior(a: (f64, f64), b: (f64, f64), [x0, y0, x1, y1]: [f64; 4]) -> Option<(f64, f64)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-dx, a.0 - x0),
        (dx, x1 - a.0),
        (-dy, a.1 - y0),
        (dy, y1 - a.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    let (mx, my) = lerp(a, b, (t0 + t1) * 0.5);
    (t0 < t1 && x0 < mx && mx < x1 && y0 < my && my < y1).then_some((t0, t1))
}

fn lerp(a: (f64, f64), b: (f64, f64), t: f64) -> (f64, f64) {
    (a.0 * (1.0 - t) + b.0 * t, a.1 * (1.0 - t) + b.1 * t)
}

/// Isotropic 1:1 μm SVG export for GDSII / DEF physical layouts: no 10×20
/// terminal aspect scaling, no half-cell shift, DBU-level precision.
fn write_physical_svg(
    scene: &Scene,
    theme: SvgTheme,
    fit: Option<PageFit>,
    w: &mut impl io::Write,
) -> io::Result<()> {
    let (b, scale, _) = frame(scene);
    let (width, height) = ((b.width() * scale).max(1.0), (b.height() * scale).max(1.0));
    let view = [b.min_x * scale, b.min_y * scale, width, height];
    let stroke_w = ((b.width().max(b.height()) * scale) / 1000.0).clamp(0.4, 2.0);
    let font_sz = ((b.width().max(b.height()) * scale) / 65.0).clamp(4.0, 24.0);
    let via_r = (stroke_w * 2.5).max(1.5);
    open_svg(w, view, 3, fit, &format!("{font_sz:.2}"), theme)?;
    for (layer, items) in Groups::new(scene).iter() {
        open_group(w, layer, theme)?;
        for item in items.iter().filter(|i| i.layer == layer.id) {
            phys_primitive(w, &item.primitive, theme, scale, stroke_w, via_r)?;
        }
        w.write_all(b"  </g>\n")?;
    }
    w.write_all(b"</svg>\n")
}

fn phys_primitive(
    w: &mut impl io::Write,
    p: &Primitive,
    theme: SvgTheme,
    scale: f64,
    sw: f64,
    via_r: f64,
) -> io::Result<()> {
    let inset = sw * 3.0;
    let sw = Num3(sw);
    let at = |p: &Point| (p.x * scale, p.y * scale);
    let double = matches!(
        p,
        Primitive::Rect {
            double_border: true,
            ..
        }
    );
    match p {
        Primitive::Rect {
            min,
            max,
            fill,
            stroke,
            ..
        } => {
            let x0 = min.x.min(max.x) * scale;
            let y0 = min.y.min(max.y) * scale;
            let rw = (max.x - min.x).abs() * scale;
            let rh = (max.y - min.y).abs() * scale;
            write!(
                w,
                r#"    <rect x="{}" y="{}" width="{}" height="{}" {} stroke="{}" stroke-width="{sw}"/>"#,
                Num3(x0),
                Num3(y0),
                Num3(rw),
                Num3(rh),
                Fill(*fill, theme),
                Hex(ink(*stroke, theme)),
            )?;
            if double && rw > 4.0 * inset && rh > 4.0 * inset {
                write!(
                    w,
                    r#"<rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="{}" stroke-width="{sw}"/>"#,
                    Num3(x0 + inset),
                    Num3(y0 + inset),
                    Num3(rw - 2.0 * inset),
                    Num3(rh - 2.0 * inset),
                    Hex(ink(*stroke, theme)),
                )?;
            }
        }
        Primitive::Symbol(sym) => {
            let x0 = sym.min.x.min(sym.max.x) * scale;
            let y0 = sym.min.y.min(sym.max.y) * scale;
            let rw = (sym.max.x - sym.min.x).abs() * scale;
            let rh = (sym.max.y - sym.min.y).abs() * scale;
            write!(
                w,
                r#"    <rect x="{}" y="{}" width="{}" height="{}" {} stroke="{}" stroke-width="{sw}"/>"#,
                Num3(x0),
                Num3(y0),
                Num3(rw),
                Num3(rh),
                Fill(sym.fill, theme),
                Hex(ink(sym.stroke, theme)),
            )?;
        }
        Primitive::Polygon {
            points,
            fill,
            stroke,
        } => {
            if points.len() < 2 {
                return Ok(());
            }
            w.write_all(b"    <polygon points=\"")?;
            write_points(w, points.iter().map(at), Num3)?;
            write!(
                w,
                r#"" {} stroke="{}" stroke-width="{sw}" stroke-linejoin="round"/>"#,
                Fill(*fill, theme),
                Hex(ink(*stroke, theme)),
            )?;
        }
        Primitive::Polyline { points, stroke, .. } => {
            if points.len() < 2 {
                return Ok(());
            }
            w.write_all(b"    <polyline points=\"")?;
            write_points(w, points.iter().map(at), Num3)?;
            write!(
                w,
                r#"" fill="none" stroke="{}" stroke-width="{sw}" stroke-linejoin="round" stroke-linecap="round"/>"#,
                Hex(ink(*stroke, theme)),
            )?;
        }
        Primitive::Marker { pos, color, .. } => {
            let (cx, cy) = at(pos);
            let c = Hex(ink(*color, theme));
            write!(
                w,
                r#"    <rect x="{}" y="{}" width="{}" height="{}" "#,
                Num3(cx - via_r),
                Num3(cy - via_r),
                Num3(via_r * 2.0),
                Num3(via_r * 2.0),
            )?;
            if theme == SvgTheme::Plotter {
                write!(w, r#"fill="none" stroke="{c}" stroke-width="{sw}"/>"#)?;
            } else {
                write!(w, r#"fill="{c}"/>"#)?;
            }
        }
        Primitive::Label {
            pos,
            text,
            anchor,
            color,
        } => {
            write!(
                w,
                r#"    <text x="{}" y="{}" text-anchor="{}" {}>{}</text>"#,
                Num3(pos.x * scale),
                Num3(pos.y * scale),
                text_anchor(*anchor),
                TextPaint(Hex(ink(*color, theme)), theme),
                Escaped(text),
            )?;
        }
    }
    w.write_all(b"\n")
}

/// The drawing's extent as an export frames it, the scene bounds and their
/// margin, and the pixels per world unit across and down: 10 × 10 on a
/// physical layout, 10 × 20 (terminal cells) on a schematic or P&R frame.
pub(super) fn frame(scene: &Scene) -> (Aabb, f64, f64) {
    if scene.isotropic_svg {
        let margin = (scene.bounds.width().max(scene.bounds.height()) * 0.04).max(1.0);
        (scene.bounds.expand(margin), 10.0, 10.0)
    } else {
        (scene.bounds.expand(PAD), CELL_W, CELL_H)
    }
}

/// Opens the svg element over `view` (`x y width height`, `digits`
/// decimals) and paints its background. With `fit`, `view` grows to the
/// page's shape and the element states the page size; else its own size.
pub(super) fn open_svg(
    w: &mut impl io::Write,
    view: [f64; 4],
    digits: usize,
    fit: Option<PageFit>,
    font_size: &str,
    theme: SvgTheme,
) -> io::Result<()> {
    let n = |v: f64| format!("{v:.digits$}");
    let ([x, y, width, height], size) = match fit {
        Some(fit) => {
            let (view, (pw, ph)) = fit.fit(view);
            let unit = fit.unit_name();
            let size = format!(
                r#"width="{pw}{unit}" height="{ph}{unit}" preserveAspectRatio="xMidYMid meet""#
            );
            (view, size)
        }
        None => {
            let (shown_w, shown_h) = display_size(view[2], view[3]);
            (
                view,
                format!(r#"width="{}" height="{}""#, n(shown_w), n(shown_h)),
            )
        }
    };
    let (x, y, width, height) = (n(x), n(y), n(width), n(height));
    writeln!(
        w,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x} {y} {width} {height}" {size} font-family="monospace" font-size="{font_size}">"#
    )?;
    writeln!(
        w,
        r#"  <rect x="{x}" y="{y}" width="{width}" height="{height}" fill="{}"/>"#,
        background(theme)
    )
}

/// A coordinate with one decimal.
#[derive(Clone, Copy)]
pub(super) struct Num1(pub(super) f64);

impl Display for Num1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.1}", self.0)
    }
}

/// A physical coordinate with three decimals.
#[derive(Clone, Copy)]
struct Num3(f64);

impl Display for Num3 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.3}", self.0)
    }
}

/// A point as `x,y`.
struct Pt(f64, f64);

impl Display for Pt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{}", Num1(self.0), Num1(self.1))
    }
}

/// A colour as `#rrggbb`.
#[derive(Clone, Copy)]
pub(super) struct Hex(pub(super) Rgba);

impl Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Rgba { r, g, b, .. } = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

/// The fill attributes of an area.
struct Fill(Option<Rgba>, SvgTheme);

impl Display for Fill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.0, self.1) {
            (None, _) | (_, SvgTheme::Plotter) => f.write_str(r#"fill="none""#),
            (Some(c), SvgTheme::Dark) if c.a == 255 => write!(f, r#"fill="{}""#, Hex(c)),
            (Some(c), SvgTheme::Dark) => write!(
                f,
                r#"fill="{}" fill-opacity="{:.2}""#,
                Hex(c),
                f64::from(c.a) / 255.0
            ),
            (Some(c), SvgTheme::Light) if c.a == 255 => {
                write!(f, r#"fill="{}" fill-opacity="0.2""#, Hex(c))
            }
            (Some(c), SvgTheme::Light) => write!(
                f,
                r#"fill="{}" fill-opacity="{:.2}""#,
                Hex(c),
                0.2 * (f64::from(c.a) / 255.0)
            ),
        }
    }
}

/// Paint of the thin open strokes inside a gate symbol.
struct LinePaint(Hex);

impl Display for LinePaint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, r#"fill="none" stroke="{}" stroke-width="1.5""#, self.0)
    }
}

/// A marker is filled, or outlined when `false`.
struct MarkerPaint(Hex, bool);

impl Display for MarkerPaint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.1 {
            write!(f, r#"fill="{}""#, self.0)
        } else {
            write!(f, r#"fill="none" stroke="{}" stroke-width="1.2""#, self.0)
        }
    }
}

/// A pen cannot fill glyphs, so plotter text is drawn as thin outlines.
pub(super) struct TextPaint(pub(super) Hex, pub(super) SvgTheme);

impl Display for TextPaint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.1 == SvgTheme::Plotter {
            write!(f, r#"fill="none" stroke="{}" stroke-width="0.6""#, self.0)
        } else {
            write!(f, r#"fill="{}""#, self.0)
        }
    }
}

/// Text with the XML special characters escaped.
pub(super) struct Escaped<'a>(pub(super) &'a str);

impl Display for Escaped<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut rest = self.0;
        while let Some(i) = rest.find(['&', '<', '>', '"', '\'']) {
            f.write_str(&rest[..i])?;
            f.write_str(match rest.as_bytes()[i] {
                b'&' => "&amp;",
                b'<' => "&lt;",
                b'>' => "&gt;",
                b'"' => "&quot;",
                _ => "&apos;",
            })?;
            rest = &rest[i + 1..];
        }
        f.write_str(rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`Near::near`] is the linear filter over every box, in box order:
    /// inverted, degenerate, wide, NaN and infinite boxes and areas included.
    #[test]
    fn near_matches_the_linear_filter() {
        let mut s = 0x9E37_79B9_u32;
        let mut next = move |n: u32| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            f64::from(s % n)
        };
        let mut random_box = |span: u32| {
            let (x, y) = (next(400) - 50.0, next(300) - 50.0);
            let (w, h) = (next(span) - 4.0, next(span) - 4.0);
            [x, y, x + w, y + h]
        };
        let odd = [
            [f64::NAN, 0.0, 5.0, 5.0],
            [0.0, 0.0, 0.0, 0.0],
            [f64::NEG_INFINITY, 10.0, f64::INFINITY, 12.0],
            [30.0, 30.0, 20.0, 20.0],
        ];
        for (count, span) in [
            (0, 10),
            (1, 10),
            (7, 40),
            (300, 30),
            (300, 400),
            (2_000, 12),
        ] {
            let mut boxes: Vec<[f64; 4]> = (0..count).map(|_| random_box(span)).collect();
            if count > 0 {
                boxes.extend(odd);
            }
            let near = Near::new(boxes.clone());
            let areas: Vec<[f64; 4]> = (0..200).map(|_| random_box(120)).chain(odd).collect();
            for area in areas {
                let want: Vec<[f64; 4]> = boxes
                    .iter()
                    .filter(|b| touches(b, &area))
                    .copied()
                    .collect();
                let got = near.near(area);
                let bits =
                    |v: &[[f64; 4]]| v.iter().map(|b| b.map(f64::to_bits)).collect::<Vec<_>>();
                assert_eq!(bits(&got), bits(&want), "{count} boxes, {area:?}");
            }
        }
    }

    #[test]
    fn display_size_scales_both_sides_past_the_limit_only() {
        assert_eq!(display_size(640.0, 480.0), (640.0, 480.0));
        assert_eq!(display_size(MAX_DISPLAY, 10.0), (MAX_DISPLAY, 10.0));
        let (w, h) = display_size(2.0 * MAX_DISPLAY, MAX_DISPLAY);
        assert_eq!((w, h), (MAX_DISPLAY, MAX_DISPLAY / 2.0));
        assert_eq!(display_size(0.0, 0.0), (0.0, 0.0));
    }
}
