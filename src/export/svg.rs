use std::fmt::Write;

use crate::ir::GateKind;
use crate::scene::{Anchor, Layer, MarkerKind, Point, Primitive, Rgba, Scene};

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

const RIGHT_TRIANGLE: [(f64, f64); 3] = [(-5.0, -5.0), (5.0, 0.0), (-5.0, 5.0)];
const LEFT_TRIANGLE: [(f64, f64); 3] = [(5.0, -5.0), (-5.0, 0.0), (5.0, 5.0)];
const DIAMOND: [(f64, f64); 4] = [(0.0, -5.0), (5.0, 0.0), (0.0, 5.0), (-5.0, 0.0)];
const SQUARE: [(f64, f64); 4] = [(-4.0, -4.0), (4.0, -4.0), (4.0, 4.0), (-4.0, 4.0)];

/// Share of a curved gate's width taken by the pin leads on each side.
const LEAD: f64 = 0.2;
/// Hatch spacing in pixels: dense cross-hatch for user modules, a wider
/// single hatch for everything else.
const HATCH_DENSE: f64 = 8.0;
const HATCH_WIDE: f64 = 12.0;
/// Gap between hatch lines and outlines or text, in pixels.
const HATCH_INSET: f64 = 4.0;

/// Renders every visible layer of `scene` as a standalone SVG document with
/// one `<g id="layer-...">` per layer in `z_order`.
pub fn export_svg(scene: &Scene, theme: SvgTheme) -> String {
    if scene.isotropic_svg {
        return export_physical_svg(scene, theme);
    }
    let b = scene.bounds.expand(PAD);
    let (x, y) = (num(b.min_x * CELL_W), num(b.min_y * CELL_H));
    let (w, h) = (num(b.width() * CELL_W), num(b.height() * CELL_H));
    let background = match theme {
        SvgTheme::Dark => "#11151c",
        SvgTheme::Light | SvgTheme::Plotter => "#ffffff",
    };

    let mut out = String::new();
    let _ = writeln!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x} {y} {w} {h}" width="{w}" height="{h}" font-family="monospace" font-size="16">"#
    );
    let _ = writeln!(
        out,
        r#"  <rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{background}"/>"#
    );

    let mut layers: Vec<&Layer> = scene.layers.iter().filter(|l| l.visible).collect();
    layers.sort_by_key(|l| l.z_order);
    // Blocks sit below buses and wires, so paint order cannot hide the lines
    // that cross them; the plotter cuts those lines out of every visible block.
    let mut masks: Vec<[f64; 4]> = Vec::new();
    // Hatching stops at text so names stay readable.
    let mut text: Vec<[f64; 4]> = Vec::new();
    if theme == SvgTheme::Plotter {
        for item in scene
            .items
            .iter()
            .filter(|i| layers.iter().any(|l| l.id == i.layer))
        {
            match &item.primitive {
                Primitive::Rect { min, max, .. } | Primitive::Symbol { min, max, .. }
                    if !item.layer.is_layout() =>
                {
                    masks.push(bbox(*min, *max));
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
    for layer in layers {
        if layer.opacity < 255 && theme != SvgTheme::Plotter {
            let _ = writeln!(
                out,
                r#"  <g id="layer-{}" opacity="{:.2}">"#,
                escape(&layer.name.to_lowercase()),
                f64::from(layer.opacity) / 255.0
            );
        } else {
            let _ = writeln!(
                out,
                r#"  <g id="layer-{}">"#,
                escape(&layer.name.to_lowercase())
            );
        }
        let layer_masks: &[[f64; 4]] = if layer.id.is_layout() { &[] } else { &masks };
        for item in scene.items.iter().filter(|i| i.layer == layer.id) {
            let s = primitive(&item.primitive, theme, layer_masks, &text);
            if !s.is_empty() {
                let _ = writeln!(out, "    {s}");
            }
        }
        out.push_str("  </g>\n");
    }
    out.push_str("</svg>\n");
    out
}

fn primitive(p: &Primitive, theme: SvgTheme, masks: &[[f64; 4]], text: &[[f64; 4]]) -> String {
    match p {
        Primitive::Rect {
            min,
            max,
            fill,
            stroke,
            double_border,
        } => {
            let b @ [x0, y0, x1, y1] = bbox(*min, *max);
            let stroke = ink(*stroke, theme);
            let mut s = rect(x0, y0, x1, y1, &paint(*fill, theme), &stroke);
            if *double_border {
                s.push_str(&rect(
                    x0 + 3.0,
                    y0 + 3.0,
                    x1 - 3.0,
                    y1 - 3.0,
                    r#"fill="none""#,
                    &stroke,
                ));
            }
            if theme == SvgTheme::Plotter {
                let (gap, dirs): (f64, &[f64]) = if *double_border {
                    (HATCH_DENSE, &[1.0, -1.0])
                } else {
                    (HATCH_WIDE, &[-1.0])
                };
                hatch(&mut s, b, |_| (x0, x1), gap, dirs, &stroke, text);
            }
            s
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
            let g = Gate::new(*kind, bbox(*min, *max));
            let [x0, y0, x1, y1] = g.b;
            let (bx0, cy, hh) = (g.bx0, g.cy, g.hh);
            let stroke = ink(*stroke, theme);
            let line_paint = format!(r#"fill="none" stroke="{stroke}" stroke-width="1.5""#);
            let mut s = format!(
                r#"<path d="{}" {} stroke="{stroke}" stroke-width="1.5"/>"#,
                g.outline(),
                paint(*fill, theme)
            );
            // Wires end on the bounding box; lead each pin in to the outline.
            for (ys, right) in [(pin_ys_left, false), (pin_ys_right, true)] {
                for &y in ys {
                    let y = px(Point::new(0.0, y)).1;
                    let edge = if right { x1 } else { x0 };
                    let to = g.pin_x(y, right);
                    if (edge - to).abs() > 0.05 {
                        line(&mut s, (edge, y), (to, y), &stroke, "1.5");
                    }
                }
            }
            match kind {
                GateKind::Xor => {
                    let back = format!(
                        "M{} A{} 0 0 1 {}",
                        pt(bx0, y0),
                        pt(g.depth(), hh),
                        pt(bx0, y1)
                    );
                    let _ = write!(s, r#"<path d="{back}" {line_paint}/>"#);
                }
                GateKind::Not => {
                    let r = g.bubble();
                    let cx = g.bx1 - r;
                    let _ = write!(
                        s,
                        r#"<circle cx="{}" cy="{}" r="{}" {line_paint}/>"#,
                        num(cx),
                        num(cy),
                        num(r)
                    );
                }
                GateKind::Dff => {
                    let (yc, k) = (cy + hh * 0.5, hh * 0.3);
                    let clock = [pt(x0, yc - k), pt(x0 + k, yc), pt(x0, yc + k)].join(" ");
                    let _ = write!(s, r#"<polyline points="{clock}" {line_paint}/>"#);
                }
                _ => {}
            }
            let mut holes = text.to_vec();
            if !matches!(
                kind,
                GateKind::And | GateKind::Or | GateKind::Xor | GateKind::Not
            ) {
                let tx = (bx0 + g.bx1) * 0.5;
                let half = kind.symbol_text().chars().count() as f64 * CELL_W * 0.5;
                holes.push([
                    tx - half - HATCH_INSET,
                    cy - CELL_H * 0.5,
                    tx + half + HATCH_INSET,
                    cy + CELL_H * 0.5,
                ]);
                let _ = write!(
                    s,
                    r#"<text x="{}" y="{}" {} text-anchor="middle" dominant-baseline="middle">{}</text>"#,
                    num(tx),
                    num(cy),
                    text_paint(&stroke, theme),
                    escape(kind.symbol_text())
                );
            }
            if theme == SvgTheme::Plotter {
                hatch(
                    &mut s,
                    [x0, y0, x1, y1],
                    |y| g.span(y),
                    HATCH_WIDE,
                    &[-1.0],
                    &stroke,
                    &holes,
                );
            }
            s
        }
        Primitive::Polygon {
            points,
            fill,
            stroke,
        } => {
            if points.len() < 2 {
                return String::new();
            }
            let pts: Vec<String> = points
                .iter()
                .map(|p| {
                    let (x, y) = px(*p);
                    format!("{},{}", num(x), num(y))
                })
                .collect();
            format!(
                r#"<polygon points="{}" {} stroke="{}" stroke-width="1.5" stroke-linejoin="round"/>"#,
                pts.join(" "),
                paint(*fill, theme),
                ink(*stroke, theme),
            )
        }
        Primitive::Polyline {
            points,
            is_bus,
            stroke,
        } => {
            let points: Vec<(f64, f64)> = points.iter().map(|p| px(*p)).collect();
            let runs = if masks.is_empty() {
                vec![points]
            } else {
                cut(&points, masks)
            };
            runs.iter()
                .map(|run| {
                    let points: Vec<String> = run.iter().map(|&(x, y)| pt(x, y)).collect();
                    format!(
                        r#"<polyline points="{}" fill="none" stroke="{}" stroke-width="{}" stroke-linejoin="round" stroke-linecap="round"/>"#,
                        points.join(" "),
                        ink(*stroke, theme),
                        if *is_bus { "2.5" } else { "1.2" },
                    )
                })
                .collect()
        }
        Primitive::Marker { pos, kind, color } => {
            let (x, y) = px(*pos);
            let c = ink(*color, theme);
            let (shape, filled): (&[(f64, f64)], bool) = match kind {
                MarkerKind::Junction => (&[], true),
                MarkerKind::ArrowRight | MarkerKind::PortOut => (&RIGHT_TRIANGLE, true),
                MarkerKind::PortIn => (&RIGHT_TRIANGLE, false),
                MarkerKind::ArrowLeft => (&LEFT_TRIANGLE, true),
                MarkerKind::PortInOut => (&DIAMOND, true),
                MarkerKind::Via => (&SQUARE, true),
            };
            let points: Vec<String> = shape
                .iter()
                .map(|(dx, dy)| format!("{},{}", num(x + dx), num(y + dy)))
                .collect();
            let paint = if filled && theme != SvgTheme::Plotter {
                format!(r#"fill="{c}""#)
            } else {
                format!(r#"fill="none" stroke="{c}" stroke-width="1.2""#)
            };
            if *kind == MarkerKind::Junction {
                return format!(
                    r#"<circle cx="{}" cy="{}" r="3.5" {paint}/>"#,
                    num(x),
                    num(y)
                );
            }
            format!(r#"<polygon points="{}" {paint}/>"#, points.join(" "))
        }
        Primitive::Label {
            pos,
            text,
            anchor,
            color,
        } => {
            // Text occupies the cell row [y, y + 1); the baseline sits low in it.
            let anchor = match anchor {
                Anchor::Left => "start",
                Anchor::Center => "middle",
                Anchor::Right => "end",
            };
            format!(
                r#"<text x="{}" y="{}" text-anchor="{anchor}" {}>{}</text>"#,
                num(pos.x * CELL_W),
                num((pos.y + 0.75) * CELL_H),
                text_paint(&ink(*color, theme), theme),
                escape(text),
            )
        }
    }
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64, fill: &str, stroke: &str) -> String {
    format!(
        r#"<rect x="{}" y="{}" width="{}" height="{}" {fill} stroke="{stroke}" stroke-width="1.5"/>"#,
        num(x0),
        num(y0),
        num(x1 - x0),
        num(y1 - y0),
    )
}

/// Centre of the cell containing a world point, in SVG pixels.
fn px(p: Point) -> (f64, f64) {
    ((p.x + 0.5) * CELL_W, (p.y + 0.5) * CELL_H)
}

/// Scene colours are chosen for dark backgrounds; the light theme halves
/// them so strokes and text stay readable on white.
fn ink(c: Rgba, theme: SvgTheme) -> String {
    match theme {
        SvgTheme::Dark => c.to_hex(),
        SvgTheme::Light => Rgba::rgb(c.r / 2, c.g / 2, c.b / 2).to_hex(),
        SvgTheme::Plotter => "#111111".to_string(),
    }
}

fn paint(fill: Option<Rgba>, theme: SvgTheme) -> String {
    match (fill, theme) {
        (None, _) | (_, SvgTheme::Plotter) => r#"fill="none""#.to_string(),
        (Some(c), SvgTheme::Dark) if c.a == 255 => format!(r#"fill="{}""#, c.to_hex()),
        (Some(c), SvgTheme::Dark) => {
            format!(
                r#"fill="{}" fill-opacity="{:.2}""#,
                c.to_hex(),
                f64::from(c.a) / 255.0
            )
        }
        (Some(c), SvgTheme::Light) if c.a == 255 => {
            format!(r#"fill="{}" fill-opacity="0.2""#, c.to_hex())
        }
        (Some(c), SvgTheme::Light) => {
            format!(
                r#"fill="{}" fill-opacity="{:.2}""#,
                c.to_hex(),
                0.2 * (f64::from(c.a) / 255.0)
            )
        }
    }
}

/// A pen cannot fill glyphs, so plotter text is drawn as thin outlines.
fn text_paint(color: &str, theme: SvgTheme) -> String {
    if theme == SvgTheme::Plotter {
        format!(r#"fill="none" stroke="{color}" stroke-width="0.6""#)
    } else {
        format!(r#"fill="{color}""#)
    }
}

/// Pixel box `[x0, y0, x1, y1]` spanned by two world corners.
fn bbox(min: Point, max: Point) -> [f64; 4] {
    let (x0, y0) = px(Point::new(min.x.min(max.x), min.y.min(max.y)));
    let (x1, y1) = px(Point::new(min.x.max(max.x), min.y.max(max.y)));
    [x0, y0, x1, y1]
}

fn pt(x: f64, y: f64) -> String {
    format!("{},{}", num(x), num(y))
}

fn line(s: &mut String, (ax, ay): (f64, f64), (bx, by): (f64, f64), stroke: &str, width: &str) {
    let _ = write!(
        s,
        r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{stroke}" stroke-width="{width}"/>"#,
        num(ax),
        num(ay),
        num(bx),
        num(by)
    );
}

/// Pixel geometry of a gate symbol inside its bounding box `b`.
struct Gate {
    kind: GateKind,
    b: [f64; 4],
    /// Body left and right; curved gates leave room for pin leads.
    bx0: f64,
    bx1: f64,
    /// Left of the OR-style body; XOR leaves a gap for its back arc.
    ox: f64,
    cy: f64,
    hh: f64,
}

impl Gate {
    fn new(kind: GateKind, b: [f64; 4]) -> Self {
        let [x0, y0, x1, y1] = b;
        let lead = match kind {
            GateKind::And | GateKind::Or | GateKind::Xor | GateKind::Not | GateKind::Mux => {
                (x1 - x0) * LEAD
            }
            _ => 0.0,
        };
        let (bx0, bx1) = (x0 + lead, x1 - lead);
        let ox = if kind == GateKind::Xor {
            bx0 + (bx1 - bx0) * 0.15
        } else {
            bx0
        };
        Self {
            kind,
            b,
            bx0,
            bx1,
            ox,
            cy: (y0 + y1) * 0.5,
            hh: (y1 - y0) * 0.5,
        }
    }

    /// How far the OR back curves into the body.
    fn depth(&self) -> f64 {
        (self.bx1 - self.ox) * 0.25
    }

    /// Radius of the NOT output bubble.
    fn bubble(&self) -> f64 {
        (self.bx1 - self.bx0) * 0.1
    }

    /// Horizontal radius of the two OR arcs that meet at the tip. Each arc is
    /// centred on the opposite corner of the body, so the tip is pointed.
    fn or_rx(&self) -> f64 {
        (self.bx1 - self.ox) / 0.75_f64.sqrt()
    }

    /// Vertical inset of the MUX's narrow right side.
    fn taper(&self) -> f64 {
        self.hh * 0.4
    }

    fn outline(&self) -> String {
        let [x0, y0, x1, y1] = self.b;
        let (bx0, bx1, ox, cy, hh) = (self.bx0, self.bx1, self.ox, self.cy, self.hh);
        match self.kind {
            GateKind::And => {
                let rx = (bx1 - bx0) * 0.5;
                format!(
                    "M{} H{} A{} 0 0 1 {} H{} Z",
                    pt(bx0, y0),
                    num(bx1 - rx),
                    pt(rx, hh),
                    pt(bx1 - rx, y1),
                    num(bx0)
                )
            }
            GateKind::Or | GateKind::Xor => {
                let r = pt(self.or_rx(), 2.0 * hh);
                format!(
                    "M{} A{r} 0 0 1 {} A{r} 0 0 1 {} A{} 0 0 0 {} Z",
                    pt(ox, y0),
                    pt(bx1, cy),
                    pt(ox, y1),
                    pt(self.depth(), hh),
                    pt(ox, y0)
                )
            }
            GateKind::Not => {
                let tip = bx1 - 2.0 * self.bubble();
                format!("M{} L{} L{} Z", pt(bx0, y0), pt(tip, cy), pt(bx0, y1))
            }
            GateKind::Mux => {
                let q = self.taper();
                format!(
                    "M{} L{} L{} L{} Z",
                    pt(bx0, y0),
                    pt(bx1, y0 + q),
                    pt(bx1, y1 - q),
                    pt(bx0, y1)
                )
            }
            _ => format!("M{} H{} V{} H{} Z", pt(x0, y0), num(x1), num(y1), num(x0)),
        }
    }

    /// Horizontal extent `(left, right)` of the gate body at pixel row `y`.
    fn span(&self, y: f64) -> (f64, f64) {
        let [x0, y0, x1, y1] = self.b;
        let (bx0, bx1, hh) = (self.bx0, self.bx1, self.hh);
        let dy = y - self.cy;
        let round = (1.0 - (dy / hh).powi(2)).max(0.0).sqrt();
        match self.kind {
            GateKind::And => {
                let rx = (bx1 - bx0) * 0.5;
                (bx0, bx1 - rx + rx * round)
            }
            GateKind::Or | GateKind::Xor => {
                let u = (y1 - y).max(y - y0) / (2.0 * hh);
                let right = self.ox + self.or_rx() * (1.0 - u * u).max(0.0).sqrt();
                (self.ox + self.depth() * round, right)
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
                let t = ((y - y0).min(y1 - y) / self.taper()).min(1.0);
                (bx0, bx0 + (bx1 - bx0) * t)
            }
            _ => (x0, x1),
        }
    }

    /// Where a pin lead at row `y` meets the outline. XOR inputs stop at the
    /// back arc, which runs parallel to the body's concave back.
    fn pin_x(&self, y: f64, right: bool) -> f64 {
        let (left, r) = self.span(y);
        if right {
            r
        } else {
            left - (self.ox - self.bx0)
        }
    }
}

/// 45° hatch lines `gap` pixels apart inside the shape whose extent at pixel
/// row `y` is `span(y)`, cut around the `holes`. Each `dir` is +1 for `\` or
/// -1 for `/`. Lines sit on multiples of `gap`, so neighbouring shapes share
/// one pattern.
fn hatch(
    s: &mut String,
    [x0, y0, x1, y1]: [f64; 4],
    span: impl Fn(f64) -> (f64, f64),
    gap: f64,
    dirs: &[f64],
    stroke: &str,
    holes: &[[f64; 4]],
) {
    const STEP: f64 = 0.5;
    let (ya, yb) = (y0 + HATCH_INSET, y1 - HATCH_INSET);
    if yb <= ya {
        return;
    }
    let rows = ((yb - ya) / STEP) as usize;
    for &dir in dirs {
        // A line is x = dir * y + k.
        let lo = x0 - (dir * ya).max(dir * yb);
        let hi = x1 - (dir * ya).min(dir * yb);
        for j in (lo / gap).ceil() as i64..=(hi / gap).floor() as i64 {
            let k = j as f64 * gap;
            let mut start = None;
            let mut runs = Vec::new();
            for i in 0..=rows {
                let y = ya + i as f64 * STEP;
                let (l, r) = span(y);
                let x = dir * y + k;
                let inside = x >= l + HATCH_INSET && x <= r - HATCH_INSET;
                match (inside, start) {
                    (true, None) => start = Some(y),
                    (false, Some(a)) => {
                        runs.push((a, y - STEP));
                        start = None;
                    }
                    _ => {}
                }
            }
            runs.extend(start.map(|a| (a, ya + rows as f64 * STEP)));
            for (a, b) in runs.into_iter().filter(|(a, b)| b > a) {
                for piece in cut(&[(dir * a + k, a), (dir * b + k, b)], holes) {
                    line(s, piece[0], piece[1], stroke, "0.6");
                }
            }
        }
    }
}

/// Splits a polyline into the runs outside every mask's interior. Points on
/// a mask's edge, such as pin ends, are kept.
fn cut(points: &[(f64, f64)], masks: &[[f64; 4]]) -> Vec<Vec<(f64, f64)>> {
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut joined = false;
    for seg in points.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        let mut holes: Vec<(f64, f64)> = masks.iter().filter_map(|m| interior(a, b, *m)).collect();
        holes.sort_by(|p, q| p.0.total_cmp(&q.0));
        let mut t = 0.0;
        let mut keep = Vec::new();
        for (t0, t1) in holes {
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

fn num(v: f64) -> String {
    format!("{v:.1}")
}

fn num3(v: f64) -> String {
    format!("{v:.3}")
}

/// Isotropic 1:1 μm SVG export for GDSII / DEF physical layouts: no 10×20
/// terminal aspect scaling, no half-cell shift, DBU-level precision.
fn export_physical_svg(scene: &Scene, theme: SvgTheme) -> String {
    let scale = 10.0;
    let margin = (scene.bounds.width().max(scene.bounds.height()) * 0.04).max(1.0);
    let b = scene.bounds.expand(margin);
    let (x, y) = (num3(b.min_x * scale), num3(b.min_y * scale));
    let (w, h) = (
        num3((b.width() * scale).max(1.0)),
        num3((b.height() * scale).max(1.0)),
    );
    let stroke_w = ((b.width().max(b.height()) * scale) / 1000.0).clamp(0.4, 2.0);
    let font_sz = ((b.width().max(b.height()) * scale) / 65.0).clamp(4.0, 24.0);
    let via_r = (stroke_w * 2.5).max(1.5);
    let background = match theme {
        SvgTheme::Dark => "#11151c",
        SvgTheme::Light | SvgTheme::Plotter => "#ffffff",
    };

    let mut out = String::new();
    let _ = writeln!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x} {y} {w} {h}" width="{w}" height="{h}" font-family="monospace" font-size="{:.2}">"#,
        font_sz
    );
    let _ = writeln!(
        out,
        r#"  <rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{background}"/>"#
    );

    let mut layers: Vec<&Layer> = scene.layers.iter().filter(|l| l.visible).collect();
    layers.sort_by_key(|l| l.z_order);
    for layer in layers {
        if layer.opacity < 255 && theme != SvgTheme::Plotter {
            let _ = writeln!(
                out,
                r#"  <g id="layer-{}" opacity="{:.2}">"#,
                escape(&layer.name.to_lowercase()),
                f64::from(layer.opacity) / 255.0
            );
        } else {
            let _ = writeln!(
                out,
                r#"  <g id="layer-{}">"#,
                escape(&layer.name.to_lowercase())
            );
        }
        for item in scene.items.iter().filter(|i| i.layer == layer.id) {
            let s = phys_primitive(&item.primitive, theme, scale, stroke_w, via_r);
            if !s.is_empty() {
                let _ = writeln!(out, "    {s}");
            }
        }
        out.push_str("  </g>\n");
    }
    out.push_str("</svg>\n");
    out
}

fn phys_primitive(p: &Primitive, theme: SvgTheme, scale: f64, sw: f64, via_r: f64) -> String {
    let sw_s = num3(sw);
    match p {
        Primitive::Rect {
            min,
            max,
            fill,
            stroke,
            ..
        }
        | Primitive::Symbol {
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
            format!(
                r#"<rect x="{}" y="{}" width="{}" height="{}" {} stroke="{}" stroke-width="{sw_s}"/>"#,
                num3(x0),
                num3(y0),
                num3(rw),
                num3(rh),
                paint(*fill, theme),
                ink(*stroke, theme),
            )
        }
        Primitive::Polygon {
            points,
            fill,
            stroke,
        } => {
            if points.len() < 2 {
                return String::new();
            }
            let pts: Vec<String> = points
                .iter()
                .map(|pt| format!("{},{}", num3(pt.x * scale), num3(pt.y * scale)))
                .collect();
            format!(
                r#"<polygon points="{}" {} stroke="{}" stroke-width="{sw_s}" stroke-linejoin="round"/>"#,
                pts.join(" "),
                paint(*fill, theme),
                ink(*stroke, theme),
            )
        }
        Primitive::Polyline { points, stroke, .. } => {
            if points.len() < 2 {
                return String::new();
            }
            let pts: Vec<String> = points
                .iter()
                .map(|pt| format!("{},{}", num3(pt.x * scale), num3(pt.y * scale)))
                .collect();
            format!(
                r#"<polyline points="{}" fill="none" stroke="{}" stroke-width="{sw_s}" stroke-linejoin="round" stroke-linecap="round"/>"#,
                pts.join(" "),
                ink(*stroke, theme),
            )
        }
        Primitive::Marker { pos, color, .. } => {
            let (cx, cy) = (pos.x * scale, pos.y * scale);
            let c = ink(*color, theme);
            let f = if theme == SvgTheme::Plotter {
                format!(r#"fill="none" stroke="{c}" stroke-width="{sw_s}""#)
            } else {
                format!(r#"fill="{c}""#)
            };
            format!(
                r#"<rect x="{}" y="{}" width="{}" height="{}" {f}/>"#,
                num3(cx - via_r),
                num3(cy - via_r),
                num3(via_r * 2.0),
                num3(via_r * 2.0),
            )
        }
        Primitive::Label {
            pos,
            text,
            anchor,
            color,
        } => {
            let anchor = match anchor {
                Anchor::Left => "start",
                Anchor::Center => "middle",
                Anchor::Right => "end",
            };
            format!(
                r#"<text x="{}" y="{}" text-anchor="{anchor}" {}>{}</text>"#,
                num3(pos.x * scale),
                num3(pos.y * scale),
                text_paint(&ink(*color, theme), theme),
                escape(text),
            )
        }
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}
