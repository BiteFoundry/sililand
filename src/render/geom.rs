//! World-space outlines shared by the pixel surfaces (Braille, Half-block
//! and graphics), so a gate has the same shape and pin lead-ins on each,
//! and the gate body and marker shapes the SVG export draws from as well.

use std::f64::consts::PI;

use crate::ir::GateKind;
use crate::scene::{MarkerKind, Point};

const CURVE_STEPS: usize = 12;

/// Cell width over height: a world unit is one cell, so circles shrink
/// vertically by this to stay round on screen.
const CELL_ASPECT: f64 = 0.5;

/// Share of the box width each pin lead takes in the terminal outlines.
const LEAD: f64 = 0.15;
/// Share of the body width an XOR leaves behind its OR-shaped body for the
/// back arc.
const XOR_GAP: f64 = 0.15;
/// Share of the body height by which a MUX narrows at each end of its
/// output side.
const MUX_TAPER: f64 = 0.2;

/// Body of a gate symbol drawn in the box `min..max`: the box less a pin
/// lead on the left and right, so every pin has a visible line from the box
/// edge, where routing ends, to the outline. The terminal outlines and the
/// SVG export draw from it in their own units, each with its own leads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GateBox {
    pub kind: GateKind,
    pub min: Point,
    pub max: Point,
    /// Width of each pin lead.
    lead: f64,
}

impl GateBox {
    /// The body of `kind` in `min..max` with leads of `share` of the box
    /// width.
    pub fn new(kind: GateKind, min: Point, max: Point, share: f64) -> Self {
        let lead = (max.x - min.x) * share;
        Self {
            kind,
            min,
            max,
            lead,
        }
    }

    pub fn x0(&self) -> f64 {
        self.min.x + self.lead
    }

    pub fn x1(&self) -> f64 {
        self.max.x - self.lead
    }

    /// Body width, from the box width so it does not carry the rounding of
    /// both edges.
    pub fn w(&self) -> f64 {
        self.max.x - self.min.x - 2.0 * self.lead
    }

    pub fn h(&self) -> f64 {
        self.max.y - self.min.y
    }

    /// Centre of the body, where the symbol text sits.
    pub fn center(&self) -> Point {
        Point::new(
            (self.x0() + self.x1()) * 0.5,
            (self.min.y + self.max.y) * 0.5,
        )
    }

    /// The point at `u` of the body width and `v` of its height.
    pub fn at(&self, u: f64, v: f64) -> Point {
        Point::new(self.x0() + u * self.w(), self.min.y + v * self.h())
    }

    /// Left of the OR-shaped body; an XOR leaves room for its back arc.
    pub fn or_x0(&self) -> f64 {
        if self.kind == GateKind::Xor {
            self.x0() + self.w() * XOR_GAP
        } else {
            self.x0()
        }
    }

    /// How far the narrow output side of a MUX sits in from the top and
    /// bottom.
    pub fn mux_taper(&self) -> f64 {
        self.h() * MUX_TAPER
    }
}

/// Gate outline inside `min..max` as polylines; a closed loop repeats its
/// first point. The first polyline is the body (filled when the symbol has
/// a fill), drawn inside the `GateBox` with the terminal leads.
pub fn gate_outline(kind: GateKind, min: Point, max: Point) -> Vec<Vec<Point>> {
    let g = GateBox::new(kind, min, max, LEAD);
    let (w, h) = (g.w(), g.h());
    let at = |u: f64, v: f64| g.at(u, v);
    let closed = |corners: &[(f64, f64)]| -> Vec<Point> {
        let mut pts: Vec<Point> = corners.iter().map(|&(u, v)| at(u, v)).collect();
        pts.push(pts[0]);
        pts
    };
    let box_ = || closed(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]);
    match kind {
        GateKind::And => {
            let mut body = vec![at(0.5, 1.0), at(0.0, 1.0), at(0.0, 0.0)];
            body.extend(arc(at(0.5, 0.5), 0.5 * w, 0.5 * h, -0.5 * PI, 0.5 * PI));
            vec![close_loop(body)]
        }
        GateKind::Or => vec![or_body(&at, 0.0)],
        GateKind::Xor => vec![
            or_body(&at, XOR_GAP),
            quad(at(0.0, 0.0), at(0.25, 0.5), at(0.0, 1.0)),
        ],
        GateKind::Not => {
            let r = (0.125 * w).min(0.25 * h);
            let tip_u = if w > 0.0 { 1.0 - 2.0 * r / w } else { 1.0 };
            vec![
                closed(&[(0.0, 0.0), (tip_u, 0.5), (0.0, 1.0)]),
                close_loop(arc(
                    Point::new(g.x0() + w - r, min.y + 0.5 * h),
                    r,
                    r * CELL_ASPECT,
                    0.0,
                    2.0 * PI,
                )),
            ]
        }
        GateKind::Mux => vec![closed(&[
            (0.0, 0.0),
            (1.0, MUX_TAPER),
            (1.0, 1.0 - MUX_TAPER),
            (0.0, 1.0),
        ])],
        GateKind::Dff => vec![box_(), vec![at(0.0, 0.6), at(0.15, 0.7), at(0.0, 0.8)]],
        GateKind::Add
        | GateKind::Sub
        | GateKind::Eq
        | GateKind::Mem
        | GateKind::Other
        | GateKind::Nand
        | GateKind::Nor
        | GateKind::Xnor
        | GateKind::Cmp => vec![box_()],
    }
}

/// OR shape whose concave back starts at `u0`, closed.
fn or_body(at: &impl Fn(f64, f64) -> Point, u0: f64) -> Vec<Point> {
    let mut pts = quad(at(u0, 0.0), at(u0 + 0.25, 0.5), at(u0, 1.0));
    pts.extend(
        quad(at(u0, 1.0), at(0.65, 1.0), at(1.0, 0.5))
            .into_iter()
            .skip(1),
    );
    pts.extend(
        quad(at(1.0, 0.5), at(0.65, 0.0), at(u0, 0.0))
            .into_iter()
            .skip(1),
    );
    pts
}

fn quad(a: Point, c: Point, b: Point) -> Vec<Point> {
    (0..=CURVE_STEPS)
        .map(|i| {
            let t = i as f64 / CURVE_STEPS as f64;
            let (p, q, r) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t);
            Point::new(p * a.x + q * c.x + r * b.x, p * a.y + q * c.y + r * b.y)
        })
        .collect()
}

/// Puts the last point of a loop that comes back to its start exactly on the
/// first, so the rounding left by a curve does not leave it open.
fn close_loop(mut pts: Vec<Point>) -> Vec<Point> {
    let last = pts.len() - 1;
    pts[last] = pts[0];
    pts
}

fn arc(c: Point, rx: f64, ry: f64, from: f64, to: f64) -> Vec<Point> {
    (0..=CURVE_STEPS)
        .map(|i| {
            let t = from + (to - from) * i as f64 / CURVE_STEPS as f64;
            Point::new(c.x + rx * t.cos(), c.y + ry * t.sin())
        })
        .collect()
}

/// Horizontal pin lead-ins from the symbol edge at each pin row to the
/// nearest point of the outline on that side.
pub fn lead_ins(
    outline: &[Vec<Point>],
    min: Point,
    max: Point,
    left: &[f64],
    right: &[f64],
) -> Vec<(Point, Point)> {
    let crossings = |y: f64| {
        outline
            .iter()
            .flat_map(|l| l.windows(2))
            .filter_map(move |s| {
                let (a, b) = (s[0], s[1]);
                let spans = (a.y - y) * (b.y - y) <= 0.0 && a.y != b.y;
                spans.then(|| a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x))
            })
    };
    let from_left = left.iter().filter_map(|&y| {
        let x = crossings(y).reduce(f64::min)?;
        Some((Point::new(min.x, y), Point::new(x, y)))
    });
    let from_right = right.iter().filter_map(|&y| {
        let x = crossings(y).reduce(f64::max)?;
        Some((Point::new(x, y), Point::new(max.x, y)))
    });
    from_left.chain(from_right).collect()
}

/// Corners of a marker around its centre in units of its half-size, for
/// each backend to scale, and whether it is filled, matching the Box glyphs
/// (● ▶ ◀ ▷ ◆). A junction has no corners: each backend draws its own dot.
pub fn marker_shape(kind: MarkerKind) -> (&'static [(f64, f64)], bool) {
    const RIGHT: &[(f64, f64)] = &[(-1.0, -1.0), (1.0, 0.0), (-1.0, 1.0)];
    const LEFT: &[(f64, f64)] = &[(1.0, -1.0), (-1.0, 0.0), (1.0, 1.0)];
    const DIAMOND: &[(f64, f64)] = &[(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)];
    const SQUARE: &[(f64, f64)] = &[(-0.8, -0.8), (0.8, -0.8), (0.8, 0.8), (-0.8, 0.8)];
    match kind {
        MarkerKind::Junction => (&[], true),
        MarkerKind::ArrowRight | MarkerKind::PortOut => (RIGHT, true),
        MarkerKind::ArrowLeft => (LEFT, true),
        MarkerKind::PortIn => (RIGHT, false),
        MarkerKind::PortInOut => (DIAMOND, true),
        MarkerKind::Via => (SQUARE, true),
    }
}

/// Closed marker outline around `pos` and whether it is drawn filled.
pub fn marker_outline(pos: Point, kind: MarkerKind) -> (Vec<Point>, bool) {
    let (shape, filled) = marker_shape(kind);
    if kind == MarkerKind::Junction {
        let dot = arc(pos, 0.3, 0.3 * CELL_ASPECT, 0.0, 2.0 * PI);
        return (close_loop(dot), filled);
    }
    let r = 0.45;
    let mut v: Vec<Point> = shape
        .iter()
        .map(|&(dx, dy)| Point::new(pos.x + dx * r, pos.y + dy * r))
        .collect();
    v.push(v[0]);
    (v, filled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::svg::{SvgTheme, export_svg};
    use crate::ir::ModuleId;
    use crate::scene::{LayerId, Primitive, Rgba, Scene, SceneItem, SymbolData};

    const KINDS: [GateKind; 15] = [
        GateKind::And,
        GateKind::Or,
        GateKind::Xor,
        GateKind::Not,
        GateKind::Mux,
        GateKind::Dff,
        GateKind::Add,
        GateKind::Sub,
        GateKind::Eq,
        GateKind::Mem,
        GateKind::Other,
        GateKind::Nand,
        GateKind::Nor,
        GateKind::Xnor,
        GateKind::Cmp,
    ];

    #[test]
    fn closed_outlines_end_on_their_first_point() {
        // Boxes around the origin, where the rounding left after a half or
        // full turn is not lost in the coordinate.
        let boxes = [
            ((-3.0, -2.0), (3.0, 2.0)),
            ((-0.3, -0.1), (0.3, 0.1)),
            ((0.0, 0.0), (6.0, 4.0)),
            ((22.0, 7.0), (28.0, 11.0)),
        ];
        for ((x0, y0), (x1, y1)) in boxes {
            let (min, max) = (Point::new(x0, y0), Point::new(x1, y1));
            for kind in KINDS {
                let body = &gate_outline(kind, min, max)[0];
                assert_eq!(body.first(), body.last(), "{kind:?} in {min:?}..{max:?}");
            }
            let bubble = &gate_outline(GateKind::Not, min, max)[1];
            assert_eq!(bubble.first(), bubble.last(), "bubble in {min:?}..{max:?}");
            for kind in [GateKind::Xor, GateKind::Dff] {
                let open = &gate_outline(kind, min, max)[1];
                assert_ne!(open.first(), open.last(), "{kind:?} curve closed");
            }
        }
        for (x, y) in [(0.0, 0.0), (-1.5, 0.25), (20.0, 15.0)] {
            let (dot, filled) = marker_outline(Point::new(x, y), MarkerKind::Junction);
            assert!(filled);
            assert_eq!(dot.first(), dot.last(), "junction at ({x}, {y})");
        }
    }

    /// Kinds drawn as a plain box, the four P2 ones included.
    const BOXES: [GateKind; 10] = [
        GateKind::Dff,
        GateKind::Add,
        GateKind::Sub,
        GateKind::Eq,
        GateKind::Mem,
        GateKind::Other,
        GateKind::Nand,
        GateKind::Nor,
        GateKind::Xnor,
        GateKind::Cmp,
    ];

    const MARKERS: [MarkerKind; 7] = [
        MarkerKind::Junction,
        MarkerKind::ArrowRight,
        MarkerKind::ArrowLeft,
        MarkerKind::PortIn,
        MarkerKind::PortOut,
        MarkerKind::PortInOut,
        MarkerKind::Via,
    ];

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// \`[min_x, min_y, max_x, max_y]\` of every point of \`parts\`.
    fn extent(parts: &[Vec<Point>]) -> [f64; 4] {
        parts.iter().flatten().fold(
            [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
            |[x0, y0, x1, y1], p| [x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y)],
        )
    }

    fn svg_of(primitive: Primitive, theme: SvgTheme) -> String {
        let mut scene = Scene::new(ModuleId(0), "t");
        scene.push(SceneItem {
            layer: LayerId::BLOCKS,
            design_ref: None,
            primitive,
        });
        export_svg(&scene, theme)
    }

    fn symbol(kind: GateKind, max: Point, pins: &[f64]) -> Primitive {
        Primitive::Symbol(Box::new(SymbolData {
            min: Point::new(0.0, 0.0),
            max,
            kind,
            pin_ys_left: pins.to_vec(),
            pin_ys_right: pins.to_vec(),
            stroke: INK,
            fill: None,
        }))
    }

    const INK: Rgba = Rgba::rgb(200, 210, 220);

    #[test]
    fn gate_box_holds_the_body_and_its_shared_ratios() {
        let (min, max) = (Point::new(22.0, 7.0), Point::new(28.0, 11.0));
        for kind in KINDS {
            let g = GateBox::new(kind, min, max, LEAD);
            // 0.15 of the 6-wide box on each side.
            assert!(close(g.x0(), 22.9) && close(g.x1(), 27.1), "{kind:?}");
            assert!(close(g.w(), 4.2) && close(g.w(), g.x1() - g.x0()));
            assert_eq!(g.h(), 4.0);
            let c = g.center();
            assert!(close(c.x, 25.0) && c.y == 9.0, "{kind:?} centre {c:?}");
            assert_eq!(g.at(0.0, 0.0), Point::new(g.x0(), 7.0));
            let (end, mid) = (g.at(1.0, 1.0), g.at(0.5, 0.5));
            assert!(close(end.x, g.x1()) && end.y == 11.0);
            assert!(close(mid.x, c.x) && close(mid.y, c.y));
            let back = if kind == GateKind::Xor {
                22.9 + 0.15 * 4.2
            } else {
                22.9
            };
            assert!(close(g.or_x0(), back), "{kind:?}");
            assert!(close(g.mux_taper(), 0.8));
            // Without leads the body is the whole box.
            let bare = GateBox::new(kind, min, max, 0.0);
            assert_eq!((bare.x0(), bare.x1(), bare.w()), (22.0, 28.0, 6.0));
            // The outline spans the body exactly and stays out of the leads.
            let [x0, y0, x1, y1] = extent(&gate_outline(kind, min, max));
            assert!(
                close(x0, g.x0()) && close(x1, g.x1()),
                "{kind:?} {x0}..{x1}"
            );
            assert!(close(y0, 7.0) && close(y1, 11.0), "{kind:?} {y0}..{y1}");
        }
    }

    #[test]
    fn box_kinds_draw_the_body_and_keep_their_text() {
        let (min, max) = (Point::new(0.0, 0.0), Point::new(8.0, 4.0));
        for kind in KINDS {
            let g = GateBox::new(kind, min, max, LEAD);
            let rect = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)];
            let rect = rect.map(|(u, v)| g.at(u, v));
            let boxed = BOXES.contains(&kind);
            assert_eq!(gate_outline(kind, min, max)[0] == rect, boxed, "{kind:?}");
            // The SVG box is 5..85 x 10..90; only AND, OR, XOR and NOT go
            // without text, which sits at the body centre.
            let svg = svg_of(symbol(kind, max, &[]), SvgTheme::Dark);
            assert_eq!(
                svg.contains(r#"d="M5.0,10.0 H85.0 V90.0 H5.0 Z""#),
                boxed,
                "{kind:?}"
            );
            let shaped = matches!(
                kind,
                GateKind::And | GateKind::Or | GateKind::Xor | GateKind::Not
            );
            let text = format!(">{}</text>", kind.symbol_text());
            assert_eq!(svg.contains(&text), !shaped, "{kind:?}: {svg}");
            assert_eq!(svg.contains(r#"<text x="45.0" y="50.0""#), !shaped);
        }
    }

    #[test]
    fn marker_table_gives_each_kind_its_shape_and_fill() {
        let pos = Point::new(3.0, -2.0);
        for kind in MARKERS {
            let (shape, filled) = marker_shape(kind);
            assert_eq!(filled, kind != MarkerKind::PortIn, "{kind:?}");
            assert_eq!(shape.is_empty(), kind == MarkerKind::Junction, "{kind:?}");
            assert!(shape.iter().all(|&(x, y)| x.abs() <= 1.0 && y.abs() <= 1.0));
            let (outline, drawn_filled) = marker_outline(pos, kind);
            assert_eq!(drawn_filled, filled);
            assert_eq!(outline.first(), outline.last(), "{kind:?} closed");
            if kind != MarkerKind::Junction {
                let corners = shape
                    .iter()
                    .map(|&(dx, dy)| Point::new(pos.x + dx * 0.45, pos.y + dy * 0.45));
                assert!(outline.iter().copied().eq(corners.chain([outline[0]])));
            }
            // The SVG fills the same kinds, except on the plotter.
            let dark = svg_of(
                Primitive::Marker {
                    pos,
                    kind,
                    color: INK,
                },
                SvgTheme::Dark,
            );
            assert_eq!(dark.contains("fill=\"none\" stroke"), !filled, "{kind:?}");
            let pen = svg_of(
                Primitive::Marker {
                    pos,
                    kind,
                    color: INK,
                },
                SvgTheme::Plotter,
            );
            assert!(pen.contains("fill=\"none\" stroke"), "{kind:?}");
        }
        let right = marker_shape(MarkerKind::ArrowRight).0;
        assert_eq!(marker_shape(MarkerKind::PortOut).0, right);
        assert_eq!(marker_shape(MarkerKind::PortIn).0, right);
        let left: Vec<(f64, f64)> = right.iter().map(|&(x, y)| (-x, y)).collect();
        assert_eq!(marker_shape(MarkerKind::ArrowLeft).0, &left[..]);
        let via = marker_shape(MarkerKind::Via).0;
        assert!(via.iter().all(|&(x, y)| x.abs() == 0.8 && y.abs() == 0.8));
        // The junction dot is 0.3 across in x, squashed to stay round.
        let [x0, y0, x1, y1] = extent(&[marker_outline(pos, MarkerKind::Junction).0]);
        assert!(close(x1 - x0, 0.6) && close(y1 - y0, 0.3));
        // SVG: 5px half-size, so the via is 2 x 0.8 x 5 = 8px; dot radius 3.5.
        let at_origin = |kind| {
            let marker = Primitive::Marker {
                pos: Point::new(0.0, 0.0),
                kind,
                color: INK,
            };
            svg_of(marker, SvgTheme::Dark)
        };
        assert!(
            at_origin(MarkerKind::Via).contains(r#"points="1.0,6.0 9.0,6.0 9.0,14.0 1.0,14.0""#)
        );
        assert!(at_origin(MarkerKind::PortIn).contains(r#"points="0.0,5.0 10.0,10.0 0.0,15.0""#));
        assert!(at_origin(MarkerKind::Junction).contains(r#"<circle cx="5.0" cy="10.0" r="3.5""#));
    }

    #[test]
    fn degenerate_boxes_draw_finite_closed_bodies() {
        let flat = [(5.0, 8.0), (9.0, 5.0), (5.0, 5.0)];
        for (x1, y1) in flat {
            let (min, max) = (Point::new(5.0, 5.0), Point::new(x1, y1));
            for kind in KINDS {
                let g = GateBox::new(kind, min, max, LEAD);
                assert!(g.x0() <= g.x1() && g.w() >= 0.0 && g.h() >= 0.0);
                let outline = gate_outline(kind, min, max);
                let finite = |p: &Point| p.x.is_finite() && p.y.is_finite();
                assert!(outline.iter().flatten().all(finite), "{kind:?} {outline:?}");
                assert_eq!(outline[0].first(), outline[0].last(), "{kind:?}");
            }
        }
        // A zero-height SVG gate has no curve to follow, so its pin leads
        // stay finite in every theme, even from a row off its body.
        for theme in [SvgTheme::Dark, SvgTheme::Light, SvgTheme::Plotter] {
            for kind in KINDS {
                let svg = svg_of(symbol(kind, Point::new(8.0, 0.0), &[0.0, 1.0]), theme);
                assert!(
                    !svg.contains("NaN") && !svg.contains("inf"),
                    "{kind:?}: {svg}"
                );
            }
        }
    }

    #[test]
    fn zero_width_not_has_finite_points() {
        let outline = gate_outline(GateKind::Not, Point::new(5.0, 5.0), Point::new(5.0, 8.0));
        assert!(
            outline
                .iter()
                .flatten()
                .all(|p| p.x.is_finite() && p.y.is_finite()),
            "{outline:?}"
        );
    }
}
