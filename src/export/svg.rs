use std::fmt::Write;

use crate::scene::{Anchor, Layer, MarkerKind, Point, Primitive, Rgba, Scene};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SvgTheme {
    #[default]
    Dark,
    Light,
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

/// Renders every visible layer of `scene` as a standalone SVG document with
/// one `<g id="layer-...">` per layer in `z_order`.
pub fn export_svg(scene: &Scene, theme: SvgTheme) -> String {
    let b = scene.bounds.expand(PAD);
    let (x, y) = (num(b.min_x * CELL_W), num(b.min_y * CELL_H));
    let (w, h) = (num(b.width() * CELL_W), num(b.height() * CELL_H));
    let background = match theme {
        SvgTheme::Dark => "#11151c",
        SvgTheme::Light => "#ffffff",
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
    for layer in layers {
        let _ = writeln!(
            out,
            r#"  <g id="layer-{}">"#,
            escape(&layer.name.to_lowercase())
        );
        for item in scene.items.iter().filter(|i| i.layer == layer.id) {
            let _ = writeln!(out, "    {}", primitive(&item.primitive, theme));
        }
        out.push_str("  </g>\n");
    }
    out.push_str("</svg>\n");
    out
}

fn primitive(p: &Primitive, theme: SvgTheme) -> String {
    match p {
        Primitive::Rect {
            min,
            max,
            fill,
            stroke,
            double_border,
        } => {
            let (x0, y0) = px(Point::new(min.x.min(max.x), min.y.min(max.y)));
            let (x1, y1) = px(Point::new(min.x.max(max.x), min.y.max(max.y)));
            let fill = match (fill, theme) {
                (None, _) => r#"fill="none""#.to_string(),
                (Some(c), SvgTheme::Dark) => format!(r#"fill="{}""#, c.to_hex()),
                (Some(c), SvgTheme::Light) => {
                    format!(r#"fill="{}" fill-opacity="0.2""#, c.to_hex())
                }
            };
            let stroke = ink(*stroke, theme);
            let mut s = rect(x0, y0, x1, y1, &fill, &stroke);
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
            s
        }
        Primitive::Symbol {
            min,
            max,
            kind,
            fill,
            stroke,
            ..
        } => {
            let (x0, y0) = px(Point::new(min.x.min(max.x), min.y.min(max.y)));
            let (x1, y1) = px(Point::new(min.x.max(max.x), min.y.max(max.y)));
            let fill = match (fill, theme) {
                (None, _) => r#"fill="none""#.to_string(),
                (Some(c), SvgTheme::Dark) => format!(r#"fill="{}""#, c.to_hex()),
                (Some(c), SvgTheme::Light) => {
                    format!(r#"fill="{}" fill-opacity="0.2""#, c.to_hex())
                }
            };
            let stroke = ink(*stroke, theme);
            let mut s = rect(x0, y0, x1, y1, &fill, &stroke);
            let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
            let _ = write!(
                s,
                r#"<text x="{}" y="{}" fill="{stroke}" text-anchor="middle" dominant-baseline="middle">{}</text>"#,
                num(cx),
                num(cy),
                escape(kind.symbol_text())
            );
            s
        }
        Primitive::Polyline {
            points,
            is_bus,
            stroke,
        } => {
            let points: Vec<String> = points
                .iter()
                .map(|p| {
                    let (x, y) = px(*p);
                    format!("{},{}", num(x), num(y))
                })
                .collect();
            format!(
                r#"<polyline points="{}" fill="none" stroke="{}" stroke-width="{}" stroke-linejoin="round" stroke-linecap="round"/>"#,
                points.join(" "),
                ink(*stroke, theme),
                if *is_bus { "2.5" } else { "1.2" },
            )
        }
        Primitive::Marker { pos, kind, color } => {
            let (x, y) = px(*pos);
            let c = ink(*color, theme);
            let (shape, filled): (&[(f64, f64)], bool) = match kind {
                MarkerKind::Junction => {
                    return format!(
                        r#"<circle cx="{}" cy="{}" r="3.5" fill="{c}"/>"#,
                        num(x),
                        num(y)
                    );
                }
                MarkerKind::ArrowRight | MarkerKind::PortOut => (&RIGHT_TRIANGLE, true),
                MarkerKind::PortIn => (&RIGHT_TRIANGLE, false),
                MarkerKind::ArrowLeft => (&LEFT_TRIANGLE, true),
                MarkerKind::PortInOut => (&DIAMOND, true),
            };
            let points: Vec<String> = shape
                .iter()
                .map(|(dx, dy)| format!("{},{}", num(x + dx), num(y + dy)))
                .collect();
            let paint = if filled {
                format!(r#"fill="{c}""#)
            } else {
                format!(r#"fill="none" stroke="{c}" stroke-width="1.2""#)
            };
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
                r#"<text x="{}" y="{}" text-anchor="{anchor}" fill="{}">{}</text>"#,
                num(pos.x * CELL_W),
                num((pos.y + 0.75) * CELL_H),
                ink(*color, theme),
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
    }
}

fn num(v: f64) -> String {
    format!("{v:.1}")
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
