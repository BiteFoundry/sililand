//! World-space outlines shared by the pixel surfaces (Braille, Half-block
//! and graphics), so a gate has the same shape and pin lead-ins on each.

use std::f64::consts::PI;

use crate::ir::GateKind;
use crate::scene::{MarkerKind, Point};

const CURVE_STEPS: usize = 12;

/// Cell width over height: a world unit is one cell, so circles shrink
/// vertically by this to stay round on screen.
const CELL_ASPECT: f64 = 0.5;

/// Gate outline inside `min..max` as polylines; a closed loop repeats its
/// first point. The first polyline is the body (filled when the symbol has
/// a fill). The body is inset from the left and right edges so every pin
/// has a visible lead-in from the edge, where routing ends, to the outline.
pub fn gate_outline(kind: GateKind, min: Point, max: Point) -> Vec<Vec<Point>> {
    let inset = (max.x - min.x) * 0.15;
    let (x0, w, h) = (min.x + inset, max.x - min.x - 2.0 * inset, max.y - min.y);
    let at = |u: f64, v: f64| Point::new(x0 + u * w, min.y + v * h);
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
            or_body(&at, 0.15),
            quad(at(0.0, 0.0), at(0.25, 0.5), at(0.0, 1.0)),
        ],
        GateKind::Not => {
            let r = (0.125 * w).min(0.25 * h);
            let tip_u = if w > 0.0 { 1.0 - 2.0 * r / w } else { 1.0 };
            vec![
                closed(&[(0.0, 0.0), (tip_u, 0.5), (0.0, 1.0)]),
                close_loop(arc(
                    Point::new(x0 + w - r, min.y + 0.5 * h),
                    r,
                    r * CELL_ASPECT,
                    0.0,
                    2.0 * PI,
                )),
            ]
        }
        GateKind::Mux => vec![closed(&[(0.0, 0.0), (1.0, 0.2), (1.0, 0.8), (0.0, 1.0)])],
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

/// Closed marker outline around `pos` and whether it is drawn filled,
/// matching the Box glyphs (● ▶ ◀ ▷ ◆).
pub fn marker_outline(pos: Point, kind: MarkerKind) -> (Vec<Point>, bool) {
    let r = 0.45;
    let poly = |pts: &[(f64, f64)]| -> Vec<Point> {
        let mut v: Vec<Point> = pts
            .iter()
            .map(|&(dx, dy)| Point::new(pos.x + dx * r, pos.y + dy * r))
            .collect();
        v.push(v[0]);
        v
    };
    let right = [(-1.0, -1.0), (1.0, 0.0), (-1.0, 1.0)];
    let diamond = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)];
    let square = [(-0.8, -0.8), (0.8, -0.8), (0.8, 0.8), (-0.8, 0.8)];
    match kind {
        MarkerKind::Junction => (
            close_loop(arc(pos, 0.3, 0.3 * CELL_ASPECT, 0.0, 2.0 * PI)),
            true,
        ),
        MarkerKind::ArrowRight | MarkerKind::PortOut => (poly(&right), true),
        MarkerKind::ArrowLeft => (poly(&[(1.0, -1.0), (-1.0, 0.0), (1.0, 1.0)]), true),
        MarkerKind::PortIn => (poly(&right), false),
        MarkerKind::PortInOut => (poly(&diamond), true),
        MarkerKind::Via => (poly(&square), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
