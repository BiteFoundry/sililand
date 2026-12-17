//! A [`CrossSection`] as a standalone SVG: the visible stack bottom to top
//! over the silicon, each layer's material along the cut line, the plugs a
//! cut makes where both its conductors are present, and the DRC boxes the
//! line crosses.

use std::io;

use super::PageFit;
use super::svg::{Escaped, Hex, Num1, SvgTheme, TextPaint, background, ink, open_svg};
use crate::phys::{CrossSection, CrossSpan, StackRole};
use crate::scene::Rgba;

/// Columns: stack labels, the plot (`t` from 0 to 1), a right margin.
const LEFT_W: f64 = 88.0;
/// Characters of a stack label that fit `LEFT_W` right of its margin at
/// 12 px monospace; a longer layer name gives way to its short form.
const LABEL_CHARS: usize = 10;
const PLOT_W: f64 = 800.0;
const RIGHT_W: f64 = 32.0;
/// Rows: the title, one per layer, the silicon, the length axis.
const TOP_H: f64 = 44.0;
const ROW_H: f64 = 28.0;
const SLAB_H: f64 = 14.0;
const SI_H: f64 = 24.0;
const BOT_H: f64 = 40.0;
/// Intersections inverted by less than this are single points.
const EPS: f64 = 1e-9;

const TEXT: Rgba = Rgba::rgb(0xd0, 0xd4, 0xdc);
const FRAME: Rgba = Rgba::rgb(0x6b, 0x72, 0x80);
const SILICON: Rgba = Rgba::rgb(0x4b, 0x50, 0x5c);
const DRC: Rgba = Rgba::rgb(0xef, 0x44, 0x44);

/// [`write_cross_section_svg`] into a string.
pub fn export_cross_section_svg(section: &CrossSection, theme: SvgTheme, show_drc: bool) -> String {
    let mut out = Vec::new();
    write_cross_section_svg(section, theme, show_drc, &mut out)
        .expect("writing to memory cannot fail");
    String::from_utf8(out).expect("the SVG writer emits UTF-8")
}

/// Streams `section` as an SVG with one `<g id="layer-phys-{id}">` per
/// stack layer and, with `show_drc` and violations on the line, a
/// `<g id="layer-drc">`. The plotter theme strokes every shape on white.
pub fn write_cross_section_svg(
    section: &CrossSection,
    theme: SvgTheme,
    show_drc: bool,
    w: impl io::Write,
) -> io::Result<()> {
    write_cross_section_svg_with_fit(section, theme, show_drc, None, w)
}

/// [`write_cross_section_svg`] on the page `fit` names, when given.
pub fn write_cross_section_svg_with_fit(
    section: &CrossSection,
    theme: SvgTheme,
    show_drc: bool,
    fit: Option<PageFit>,
    mut w: impl io::Write,
) -> io::Result<()> {
    let n = section.stack.len();
    let plot_h = n as f64 * ROW_H;
    let (width, height) = (LEFT_W + PLOT_W + RIGHT_W, TOP_H + plot_h + SI_H + BOT_H);
    let y_center = |k: usize| TOP_H + (n - 1 - k) as f64 * ROW_H + ROW_H / 2.0;
    let text = TextPaint(Hex(ink(TEXT, theme)), theme);
    if fit.is_some() {
        open_svg(&mut w, [0.0, 0.0, width, height], 1, fit, "12", theme)?;
    } else {
        let (w_, h_) = (Num1(width), Num1(height));
        writeln!(
            w,
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w_} {h_}" width="{w_}" height="{h_}" font-family="monospace" font-size="12">"#
        )?;
        writeln!(
            w,
            r#"  <rect x="0.0" y="0.0" width="{w_}" height="{h_}" fill="{}"/>"#,
            background(theme)
        )?;
    }
    let (a, b) = (section.a, section.b);
    let title = format!(
        "Cross-Section ({:.2}, {:.2}) -> ({:.2}, {:.2}) µm  L={:.2} µm",
        a.x, a.y, b.x, b.y, section.length_um
    );
    writeln!(
        w,
        r#"  <text x="{}" y="26.0" {text}>{}</text>"#,
        Num1(LEFT_W),
        Escaped(&title)
    )?;
    let si_y = TOP_H + plot_h;
    writeln!(
        w,
        r#"  <rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="{}" stroke-width="0.6"/>"#,
        Num1(LEFT_W),
        Num1(TOP_H),
        Num1(PLOT_W),
        Num1(plot_h + SI_H),
        Hex(ink(FRAME, theme))
    )?;
    w.write_all(b"  <g id=\"layer-si\">\n")?;
    bar(&mut w, (0.0, 1.0), si_y, SI_H, SILICON, theme)?;
    label(&mut w, "Si", si_y + SI_H / 2.0, &text)?;
    w.write_all(b"  </g>\n")?;

    let slot = |id| section.stack.iter().position(|s| Some(s.id) == id);
    for (k, (layer, spans)) in section
        .stack
        .iter()
        .zip(&section.spans_by_layer)
        .enumerate()
    {
        writeln!(w, r#"  <g id="layer-phys-{}">"#, layer.id.0)?;
        let name = if layer.name.chars().count() <= LABEL_CHARS {
            &layer.name
        } else {
            &layer.short
        };
        label(&mut w, name, y_center(k), &text)?;
        for s in spans {
            bar(
                &mut w,
                (s.t0, s.t1),
                y_center(k) - SLAB_H / 2.0,
                SLAB_H,
                layer.color,
                theme,
            )?;
        }
        if layer.role == StackRole::Cut
            && let (Some(lo), Some(hi)) = (slot(layer.connects_below), slot(layer.connects_above))
        {
            let both = intersect(
                &union(&section.spans_by_layer[lo]),
                &union(&section.spans_by_layer[hi]),
            );
            let (y, h) = (
                y_center(hi) + SLAB_H / 2.0,
                (hi - lo) as f64 * ROW_H - SLAB_H,
            );
            for s in spans {
                let from = both.partition_point(|&(_, e)| e < s.t0 - EPS);
                for &(p0, p1) in both[from..].iter().take_while(|&&(p0, _)| p0 <= s.t1 + EPS) {
                    let (p0, p1) = (p0.max(s.t0), p1.min(s.t1));
                    if p1 >= p0 - EPS {
                        bar(&mut w, (p0, p1.max(p0)), y, h, layer.color, theme)?;
                    }
                }
            }
        }
        w.write_all(b"  </g>\n")?;
    }

    let axis_y = si_y + SI_H + 16.0;
    if show_drc && !section.drc_spans.is_empty() {
        w.write_all(b"  <g id=\"layer-drc\">\n")?;
        for &(t0, t1) in &section.drc_spans {
            let (x, bw) = span_x(t0, t1);
            write!(
                w,
                r#"    <rect x="{}" y="{}" width="{}" height="{}" "#,
                Num1(x),
                Num1(TOP_H),
                Num1(bw),
                Num1(plot_h + SI_H)
            )?;
            if theme == SvgTheme::Plotter {
                writeln!(
                    w,
                    r#"fill="none" stroke="{}" stroke-width="1" stroke-dasharray="4 3"/>"#,
                    Hex(ink(DRC, theme))
                )?;
            } else {
                writeln!(
                    w,
                    r#"fill="{0}" fill-opacity="0.22" stroke="{0}" stroke-width="0.6"/>"#,
                    Hex(DRC)
                )?;
            }
            writeln!(
                w,
                r#"    <text x="{}" y="{}" {}>!DRC</text>"#,
                Num1(x),
                Num1(axis_y + 16.0),
                TextPaint(Hex(ink(DRC, theme)), theme)
            )?;
        }
        w.write_all(b"  </g>\n")?;
    }
    writeln!(
        w,
        r#"  <text x="{}" y="{}" {text}>0</text>"#,
        Num1(LEFT_W),
        Num1(axis_y)
    )?;
    writeln!(
        w,
        r#"  <text x="{}" y="{}" text-anchor="end" {text}>{:.2} µm</text>"#,
        Num1(LEFT_W + PLOT_W),
        Num1(axis_y),
        section.length_um
    )?;
    w.write_all(b"</svg>\n")
}

/// The plot's `x` and width for `t0..t1`: at least a pixel, kept inside
/// the right edge.
fn span_x(t0: f64, t1: f64) -> (f64, f64) {
    let bw = ((t1 - t0) * PLOT_W).max(1.0);
    (((LEFT_W + t0 * PLOT_W).min(LEFT_W + PLOT_W - bw)), bw)
}

/// A horizontal bar of material from `t0` to `t1`; empty ranges draw nothing.
fn bar(
    w: &mut impl io::Write,
    (t0, t1): (f64, f64),
    y: f64,
    h: f64,
    color: Rgba,
    theme: SvgTheme,
) -> io::Result<()> {
    if t1 < t0 {
        return Ok(());
    }
    let (x, bw) = span_x(t0, t1);
    write!(
        w,
        r#"    <rect x="{}" y="{}" width="{}" height="{}" "#,
        Num1(x),
        Num1(y),
        Num1(bw),
        Num1(h)
    )?;
    if theme == SvgTheme::Plotter {
        writeln!(
            w,
            r#"fill="none" stroke="{}" stroke-width="1"/>"#,
            Hex(ink(color, theme))
        )
    } else {
        writeln!(
            w,
            r#"fill="{}" stroke="{}" stroke-width="0.6"/>"#,
            Hex(color),
            Hex(ink(color, theme))
        )
    }
}

/// A stack label, right-aligned in the left column on row centre `y`.
fn label(w: &mut impl io::Write, name: &str, y: f64, text: &TextPaint) -> io::Result<()> {
    writeln!(
        w,
        r#"    <text x="{}" y="{}" text-anchor="end" {text}>{}</text>"#,
        Num1(LEFT_W - 8.0),
        Num1(y + 4.0),
        Escaped(name)
    )
}

/// The spans of one layer (by `t0`, owners overlapping) as disjoint ranges.
fn union(spans: &[CrossSpan]) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for s in spans {
        match out.last_mut() {
            Some(last) if s.t0 <= last.1 => last.1 = last.1.max(s.t1),
            _ => out.push((s.t0, s.t1)),
        }
    }
    out
}

/// Where two sets of disjoint sorted ranges overlap, touching included.
fn intersect(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        let (lo, hi) = (a[i].0.max(b[j].0), a[i].1.min(b[j].1));
        if hi >= lo - EPS {
            out.push((lo, hi.max(lo)));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}
