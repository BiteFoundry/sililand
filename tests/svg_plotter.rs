use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::{GateKind, ModuleId};
use sililand::scene::{LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem, SymbolData};

const INK: Rgba = Rgba::rgb(200, 210, 220);
const THEMES: [SvgTheme; 3] = [SvgTheme::Dark, SvgTheme::Light, SvgTheme::Plotter];

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn item(layer: LayerId, primitive: Primitive) -> SceneItem {
    SceneItem {
        layer,
        design_ref: None,
        primitive,
    }
}

/// A gate in world box (x, 0)-(x + 8, 4): pixel box x0..x0 + 80, y 10..90.
fn gate_at(x: f64, kind: GateKind, left: &[f64], right: &[f64]) -> SceneItem {
    item(
        LayerId::BLOCKS,
        Primitive::Symbol(Box::new(SymbolData {
            min: p(x, 0.0),
            max: p(x + 8.0, 4.0),
            kind,
            pin_ys_left: left.to_vec(),
            pin_ys_right: right.to_vec(),
            stroke: INK,
            fill: None,
        })),
    )
}

fn block(min: Point, max: Point, double_border: bool, fill: Option<Rgba>) -> SceneItem {
    item(
        LayerId::BLOCKS,
        Primitive::Rect {
            min,
            max,
            fill,
            stroke: INK,
            double_border,
        },
    )
}

fn wire(points: &[Point], is_bus: bool) -> SceneItem {
    let layer = if is_bus {
        LayerId::BUSES
    } else {
        LayerId::WIRES
    };
    item(
        layer,
        Primitive::Polyline {
            points: points.to_vec(),
            is_bus,
            stroke: INK,
        },
    )
}

fn scene_of(items: impl IntoIterator<Item = SceneItem>) -> Scene {
    let mut scene = Scene::new(ModuleId(0), "t");
    for i in items {
        scene.push(i);
    }
    scene
}

/// Body of the `layer-{name}` group.
fn group<'a>(svg: &'a str, name: &str) -> &'a str {
    let start = svg.find(&format!(r#"<g id="layer-{name}">"#)).unwrap();
    let end = start + svg[start..].find("</g>").unwrap();
    &svg[start..end]
}

/// Every value of attribute `name` in document order.
fn attrs<'a>(svg: &'a str, name: &str) -> Vec<&'a str> {
    let key = format!(r#" {name}=""#);
    svg.split(key.as_str())
        .skip(1)
        .map(|s| &s[..s.find('"').unwrap()])
        .collect()
}

/// `[x1, y1, x2, y2]` of every `<line>`.
fn lines(svg: &str) -> Vec<[f64; 4]> {
    let coords = |name| -> Vec<f64> {
        attrs(svg, name)
            .iter()
            .map(|v| v.parse().unwrap())
            .collect()
    };
    let (x1, y1, x2, y2) = (coords("x1"), coords("y1"), coords("x2"), coords("y2"));
    (0..x1.len())
        .map(|i| [x1[i], y1[i], x2[i], y2[i]])
        .collect()
}

fn polylines(svg: &str) -> Vec<&str> {
    svg.split("<polyline points=\"")
        .skip(1)
        .map(|s| &s[..s.find('"').unwrap()])
        .collect()
}

#[test]
fn gate_kinds_draw_distinct_shapes_in_every_theme() {
    use GateKind::*;
    let kinds = [And, Or, Xor, Not, Mux, Dff, Add];
    for theme in THEMES {
        let mut groups = Vec::new();
        for kind in kinds {
            let svg = export_svg(&scene_of([gate_at(0.0, kind, &[], &[])]), theme);
            let blocks = group(&svg, "blocks").to_string();
            let outline = attrs(&blocks, "d")[0];
            let arcs = outline.matches('A').count();
            assert_eq!(
                arcs,
                match kind {
                    And => 1,
                    Or | Xor => 3,
                    _ => 0,
                },
                "{kind:?} {theme:?}: {outline}"
            );
            assert_eq!(
                blocks.matches("<path").count(),
                if kind == Xor { 2 } else { 1 }
            );
            assert_eq!(blocks.contains("<circle"), kind == Not, "{kind:?} bubble");
            assert_eq!(blocks.contains(">MUX</text>"), kind == Mux);
            assert_eq!(blocks.contains("<polyline"), kind == Dff, "{kind:?} clock");
            assert_eq!(blocks.contains(">DFF</text>"), kind == Dff);
            assert_eq!(blocks.contains(">+</text>"), kind == Add);
            groups.push(blocks);
        }
        // And has a flat back; Or's back curves in.
        assert!(attrs(&groups[0], "d")[0].starts_with("M21.0,10.0 H"));
        assert!(attrs(&groups[1], "d")[0].ends_with(" 0 0 0 21.0,10.0 Z"));
        for (i, a) in groups.iter().enumerate() {
            assert!(
                groups[i + 1..].iter().all(|b| a != b),
                "{theme:?}: {:?}",
                kinds[i]
            );
        }
    }
}

#[test]
fn curved_gates_lead_pins_in_from_the_box_edge() {
    use GateKind::*;
    for theme in THEMES {
        for kind in [Mux, Or, Not, And, Xor] {
            let svg = export_svg(&scene_of([gate_at(0.0, kind, &[1.0, 3.0], &[2.0])]), theme);
            let leads = lines(group(&svg, "blocks"));
            // Pin rows 1, 3 and 2 sit at y 30, 70 and 50; the box spans x 5..85.
            for (edge, y) in [(5.0, 30.0), (5.0, 70.0), (85.0, 50.0)] {
                let lead = leads
                    .iter()
                    .find(|l| l[0] == edge && l[1] == y)
                    .unwrap_or_else(|| panic!("{kind:?} {theme:?}: no lead at ({edge}, {y})"));
                assert_eq!(lead[3], y, "lead is horizontal");
                assert!(lead[2] > 5.0 && lead[2] < 85.0 && lead[2] != edge);
            }
        }
        for kind in [Dff, Add] {
            let svg = export_svg(&scene_of([gate_at(0.0, kind, &[1.0, 3.0], &[2.0])]), theme);
            assert!(
                lines(group(&svg, "blocks"))
                    .iter()
                    .all(|l| l[0] != 5.0 && l[0] != 85.0),
                "{kind:?} outline is the box, so pins need no lead"
            );
        }
    }
    // Xor inputs stop at the detached back arc, whose deepest point is at
    // x 21 + 10.2; the body's own back is 7.2 further right.
    let svg = export_svg(&scene_of([gate_at(0.0, Xor, &[2.0], &[])]), SvgTheme::Dark);
    assert!(attrs(&svg, "d")[0].starts_with("M28.2,10.0"));
    assert_eq!(lines(&svg)[0], [5.0, 50.0, 31.2, 50.0]);
}

#[test]
fn plotter_cuts_lines_out_of_visible_blocks() {
    // Block pixel box: x 105..205, y 10..90.
    let mut scene = scene_of([
        block(p(10.0, 0.0), p(20.0, 4.0), false, None),
        wire(&[p(0.0, 2.0), p(30.0, 2.0)], false),
        wire(&[p(0.0, 1.0), p(10.0, 1.0)], false),
        wire(&[p(0.0, 3.0), p(15.0, 3.0), p(15.0, 8.0)], false),
        wire(&[p(0.0, 6.0), p(30.0, 6.0), p(30.0, 9.0)], false),
        wire(&[p(15.0, -4.0), p(15.0, 8.0)], true),
    ]);
    let svg = export_svg(&scene, SvgTheme::Plotter);
    assert_eq!(
        polylines(group(&svg, "wires")),
        [
            // Straight across: both outside pieces, nothing inside.
            "5.0,50.0 105.0,50.0",
            "205.0,50.0 305.0,50.0",
            // A wire ending on the block edge (a pin) stays whole.
            "5.0,30.0 105.0,30.0",
            // Into the block and out through the bottom.
            "5.0,70.0 105.0,70.0",
            "155.0,90.0 155.0,170.0",
            // A wire that misses the block keeps its corners.
            "5.0,130.0 305.0,130.0 305.0,190.0",
        ]
    );
    assert_eq!(
        polylines(group(&svg, "buses")),
        ["155.0,-70.0 155.0,10.0", "155.0,90.0 155.0,170.0"]
    );

    let dark = export_svg(&scene, SvgTheme::Dark);
    assert_eq!(
        polylines(group(&dark, "buses")),
        ["155.0,-70.0 155.0,170.0"]
    );

    scene.toggle_layer(LayerId::BLOCKS.index());
    let svg = export_svg(&scene, SvgTheme::Plotter);
    assert_eq!(polylines(group(&svg, "buses")), ["155.0,-70.0 155.0,170.0"]);
    assert_eq!(polylines(group(&svg, "wires"))[0], "5.0,50.0 305.0,50.0");
    assert_eq!(polylines(group(&svg, "wires")).len(), 4);
}

#[test]
fn plotter_is_stroke_only_hatched_and_deterministic() {
    let scene = scene_of([
        // User module (double border, filled in other themes): x 5..105.
        block(p(0.0, 0.0), p(10.0, 4.0), true, Some(Rgba::rgb(20, 30, 45))),
        // Black box: x 145..245.
        block(p(14.0, 0.0), p(24.0, 4.0), false, None),
        // Gate: x 285..365.
        gate_at(28.0, GateKind::And, &[], &[]),
        wire(&[p(10.0, 2.0), p(14.0, 2.0)], false),
        item(
            LayerId::PORTS,
            Primitive::Marker {
                pos: p(12.0, 2.0),
                kind: MarkerKind::Junction,
                color: INK,
            },
        ),
        item(
            LayerId::PORTS,
            Primitive::Marker {
                pos: p(26.0, 2.0),
                kind: MarkerKind::ArrowRight,
                color: INK,
            },
        ),
        item(
            LayerId::LABELS,
            Primitive::Label {
                pos: p(5.0, 1.0),
                text: "u0".into(),
                anchor: sililand::scene::Anchor::Center,
                color: INK,
            },
        ),
    ]);
    let svg = export_svg(&scene, SvgTheme::Plotter);

    let fills = attrs(&svg, "fill");
    assert_eq!(fills[0], "#ffffff", "white paper");
    assert!(fills[1..].iter().all(|f| *f == "none"), "{fills:?}");
    assert!(attrs(&svg, "stroke").iter().all(|s| *s == "#111111"));
    assert!(!svg.contains("fill-opacity"));

    let hatch: Vec<[f64; 4]> = lines(group(&svg, "blocks"));
    let within = |x0: f64, x1: f64| -> Vec<[f64; 4]> {
        hatch
            .iter()
            .filter(|l| l[0] >= x0 && l[2] >= x0 && l[0] <= x1 && l[2] <= x1)
            .copied()
            .collect()
    };
    let falling = |l: &[f64; 4]| (l[2] - l[0]) * (l[3] - l[1]) > 0.0;
    let (user, black, gate) = (
        within(5.0, 105.0),
        within(145.0, 245.0),
        within(285.0, 365.0),
    );
    assert_eq!(user.len() + black.len() + gate.len(), hatch.len());
    assert!(
        user.iter().any(falling) && !user.iter().all(falling),
        "cross-hatch"
    );
    assert!(
        !black.is_empty() && !black.iter().any(falling),
        "single hatch"
    );
    assert!(user.len() > black.len(), "user modules hatch densely");
    assert!(!gate.is_empty() && !gate.iter().any(falling));
    for l in &hatch {
        assert!(
            l[1] > 10.0 && l[3] > 10.0 && l[1] < 90.0 && l[3] < 90.0,
            "{l:?}"
        );
        assert!(
            ((l[2] - l[0]).abs() - (l[3] - l[1]).abs()).abs() < 0.11,
            "45°: {l:?}"
        );
    }
    // The gate hatch stays inside the AND outline: right of its flat back
    // at x 301 and left of the D curve's tip at x 349.
    assert!(
        gate.iter()
            .all(|l| l[0].min(l[2]) > 301.0 && l[0].max(l[2]) < 349.0)
    );

    assert_eq!(svg, export_svg(&scene.clone(), SvgTheme::Plotter));
}

#[test]
fn plotter_hatch_leaves_text_readable() {
    let label = item(
        LayerId::LABELS,
        Primitive::Label {
            pos: p(5.0, 1.0),
            text: "u0".into(),
            anchor: sililand::scene::Anchor::Center,
            color: INK,
        },
    );
    let scene = scene_of([
        block(p(0.0, 0.0), p(10.0, 4.0), true, None),
        gate_at(12.0, GateKind::Mux, &[], &[]),
        label,
    ]);
    let hatch = lines(group(&export_svg(&scene, SvgTheme::Plotter), "blocks"));
    // "u0" fills cells x 4..6 of row 1; "MUX" is centred on the mux body.
    let text_boxes = [[40.0, 20.0, 60.0, 40.0], [270.0, 40.0, 300.0, 60.0]];
    for [x0, y0, x1, y1] in text_boxes {
        assert!(
            hatch
                .iter()
                .any(|l| l[0].min(l[2]) < x0 && l[1].max(l[3]) > y0)
        );
        for l in &hatch {
            for i in 0..=20 {
                let t = f64::from(i) / 20.0;
                let (x, y) = (l[0] + (l[2] - l[0]) * t, l[1] + (l[3] - l[1]) * t);
                assert!(
                    !(x0 < x && x < x1 && y0 < y && y < y1),
                    "{l:?} crosses text"
                );
            }
        }
    }
}
