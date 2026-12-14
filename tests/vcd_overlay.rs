//! Track L2-B: live VCD values on the `02_alu_hier.v` schematic
//! (`LayerId::WAVEFORM`) from hand-built `VcdData`: colours, badge placement,
//! hidden layers, clicks, z-order, a tight Box canvas and SVG export.

use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::{Design, DesignRef, HierarchyPath, ModuleId, NetId, PortId};
use sililand::render::box_tui::render_box;
use sililand::scene::{Aabb, Anchor, Camera, LayerId, Point, Primitive, Rgba, Scene, SceneItem};
use sililand::schematic::layout_module;
use sililand::sta::{
    ClockDef, EdgeDir, PathType, SdcConstraints, SdcTarget, SlackStatus, TimingPath, TimingPoint,
    TimingReport, apply_clocks_to_schematic, apply_timing_to_schematic,
};
use sililand::vcd::{
    COLOR_BUS_KNOWN, COLOR_ONE, COLOR_X, COLOR_Z, COLOR_ZERO, LogicVal, MatchedSignal,
    SignalSeries, SignalSeriesId, VcdData, VcdDesignLink, VcdSignal, apply_vcd_to_schematic,
    apply_vcd_with_link, strip_vcd_overlay,
};
use sililand::verilog::{ParseOptions, parse_verilog};

/// The sample time of [`alu_vcd`].
const T: u64 = 150;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

/// `02_alu_hier.v` and its top `alu_top`.
fn hier() -> (Design, ModuleId) {
    let opts = ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    };
    let d = parse_verilog(&opts).unwrap();
    let top = d.find_module("alu_top").unwrap();
    (d, top)
}

/// `(name, width, [(time, bits)])` of one hand-made VCD signal.
type Signal<'a> = (&'a str, u32, &'a [(u64, &'a str)]);

/// One `alu_top` scope of `signals`.
fn vcd(signals: &[Signal]) -> VcdData {
    let mut data = VcdData::default();
    for (i, &(name, width, changes)) in signals.iter().enumerate() {
        data.signals.push(VcdSignal {
            scope: vec!["alu_top".into()],
            name: name.into(),
            bit_range: (width > 1).then(|| format!("[{}:0]", width - 1).into()),
            width,
            series: SignalSeriesId(i as u32),
        });
        let changes = changes
            .iter()
            .map(|&(t, b)| (t, LogicVal::from_bits(b, width)));
        data.series.push(SignalSeries {
            changes: changes.collect(),
            width,
        });
    }
    let times = data
        .series
        .iter()
        .flat_map(|s| s.changes.iter().map(|c| c.0));
    data.timestamps = times.collect();
    data.timestamps.sort_unstable();
    data.timestamps.dedup();
    data
}

/// At [`T`] one signal per colour: `clk=1`, `zero_flag=0`, `instr=X`,
/// `op_b=Z` (a net with no port) and `result_out=0x2A`.
fn alu_vcd() -> VcdData {
    vcd(&[
        ("clk", 1, &[(0, "0"), (T, "1")]),
        ("zero_flag", 1, &[(0, "x"), (T, "0")]),
        ("instr", 32, &[(0, "x")]),
        ("op_b", 32, &[(0, "0"), (T, "z")]),
        ("result_out", 32, &[(0, "x"), (T, "101010")]),
    ])
}

/// The ALU schematic with the [`alu_vcd`] overlay at `time`, and the drawn count.
fn alu_at(time: u64) -> (Design, ModuleId, Scene, usize) {
    let (d, t) = hier();
    let mut s = layout_module(&d, t);
    let n = apply_vcd_to_schematic(
        &mut s,
        &d,
        t,
        &HierarchyPath::default(),
        &alu_vcd(),
        time,
        true,
    );
    (d, t, s, n)
}

fn on(scene: &Scene, id: LayerId) -> impl Iterator<Item = &SceneItem> {
    scene.items.iter().filter(move |i| i.layer == id)
}

/// `(text, pos, anchor, colour, world box)` of each `WAVEFORM` badge.
fn badges(scene: &Scene) -> Vec<(String, Point, Anchor, Rgba, Aabb)> {
    let labels = on(scene, LayerId::WAVEFORM).filter_map(|i| match &i.primitive {
        Primitive::Label {
            pos,
            text,
            anchor,
            color,
        } => Some((text.to_string(), *pos, *anchor, *color, i.bounds())),
        _ => None,
    });
    labels.collect()
}

fn badge(scene: &Scene, text: &str) -> (Point, Anchor, Rgba, Aabb) {
    let all = badges(scene);
    let mut hits = all.iter().filter(|b| b.0 == text);
    let b = hits
        .next()
        .unwrap_or_else(|| panic!("no {text} badge in {all:?}"));
    assert!(hits.next().is_none(), "one {text} badge");
    (b.1, b.2, b.3, b.4)
}

fn port(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Port(m, d.module(m).find_port(name).unwrap())
}

fn net(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Net(m, d.module(m).find_net(name).unwrap())
}

/// Index and box of the `PORTS` rectangle of `r`.
fn port_box(scene: &Scene, r: DesignRef) -> (usize, Aabb) {
    let (idx, item) = (scene.items.iter().enumerate())
        .find(|(_, i)| {
            i.layer == LayerId::PORTS
                && i.design_ref == Some(r)
                && matches!(i.primitive, Primitive::Rect { .. })
        })
        .unwrap();
    (idx, item.bounds())
}

/// Index and points of each base wire or bus line of `r`.
fn wires(scene: &Scene, r: DesignRef) -> Vec<(usize, Vec<Point>)> {
    let lines = scene
        .items
        .iter()
        .enumerate()
        .filter_map(|(idx, i)| match &i.primitive {
            Primitive::Polyline { points, .. }
                if matches!(i.layer, LayerId::WIRES | LayerId::BUSES)
                    && i.design_ref == Some(r) =>
            {
                Some((idx, points.clone()))
            }
            _ => None,
        });
    lines.collect()
}

fn hide(scene: &mut Scene, ids: &[LayerId]) {
    for l in scene.layers.iter_mut().filter(|l| ids.contains(&l.id)) {
        l.visible = false;
    }
}

fn z_of(scene: &Scene, id: LayerId) -> i32 {
    let layers: Vec<_> = scene.layers.iter().filter(|l| l.id == id).collect();
    assert_eq!(layers.len(), 1, "{id:?} appears once");
    layers[0].z_order
}

#[test]
fn five_colours_one_badge_per_drawn_signal_and_bounds_untouched() {
    let (d, t) = hier();
    let base = layout_module(&d, t);
    let (_, _, mut s, n) = alu_at(T);
    assert_eq!(n, 5);

    let mut texts: Vec<_> = badges(&s).into_iter().map(|b| (b.0, b.3)).collect();
    texts.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        texts,
        [
            ("=0".to_string(), COLOR_ZERO),
            ("=0x2A".to_string(), COLOR_BUS_KNOWN),
            ("=1".to_string(), COLOR_ONE),
            ("=X".to_string(), COLOR_X),
            ("=Z".to_string(), COLOR_Z),
        ]
    );
    // The value colour repaints the signal's own port box and lines.
    let (_, out_box) = port_box(&s, port(&d, t, "result_out"));
    assert!(on(&s, LayerId::WAVEFORM).any(|i| matches!(
        i.primitive,
        Primitive::Rect { min, max, fill: None, stroke: COLOR_BUS_KNOWN, double_border: false }
            if Aabb::new(min.x, min.y, max.x, max.y) == out_box
    )));
    let op_b = wires(&s, net(&d, t, "op_b"));
    assert!(!op_b.is_empty());
    for (_, points) in &op_b {
        assert!(on(&s, LayerId::WAVEFORM).any(|i| matches!(
            &i.primitive,
            Primitive::Polyline { points: p, is_bus: true, stroke: COLOR_Z } if p == points
        )));
    }
    let strokes: Vec<Rgba> = on(&s, LayerId::WAVEFORM)
        .filter_map(|i| match i.primitive {
            Primitive::Rect { stroke, .. } | Primitive::Polyline { stroke, .. } => Some(stroke),
            _ => None,
        })
        .collect();
    for c in [COLOR_ONE, COLOR_ZERO, COLOR_X, COLOR_Z, COLOR_BUS_KNOWN] {
        assert!(strokes.contains(&c), "{c:?} drawn");
    }

    // The overlay only appends unselectable items on one layer.
    assert_eq!(s.bounds, base.bounds);
    assert_eq!(s.items[..base.items.len()], base.items[..]);
    assert!(on(&s, LayerId::WAVEFORM).all(|i| i.design_ref.is_none()));
    let layer = s.layer(LayerId::WAVEFORM).unwrap();
    assert!(layer.visible);
    assert_eq!(z_of(&s, LayerId::WAVEFORM), 920);

    // Another time replaces the overlay; stripping restores the schematic.
    let len = s.items.len();
    let link = VcdDesignLink::match_module(&alu_vcd(), &d, t, &HierarchyPath::default());
    assert_eq!(apply_vcd_with_link(&mut s, &link, &alu_vcd(), 0, false), 5);
    assert_eq!(s.items.len(), len);
    assert!(!s.layer(LayerId::WAVEFORM).unwrap().visible);
    assert_eq!(badge(&s, "=0").2, COLOR_ZERO);
    assert_eq!(badges(&s).iter().filter(|b| b.0 == "=X").count(), 3);
    strip_vcd_overlay(&mut s);
    assert_eq!(s, base);
}

#[test]
fn port_box_outranks_the_wires_drawn_before_it_and_badges_stay_in_the_svg_margin() {
    let (d, t, s, _) = alu_at(T);
    for name in ["clk", "result_out"] {
        let (idx, b) = port_box(&s, port(&d, t, name));
        let lines = wires(&s, net(&d, t, name));
        assert!(
            lines.iter().any(|(i, _)| *i < idx),
            "{name}: a wire precedes its port box"
        );
        let text = if name == "clk" { "=1" } else { "=0x2A" };
        let (pos, _, _, _) = badge(&s, text);
        assert_eq!(pos.y, b.min_y - 1.0, "{name} badge sits on the port box");
        assert!(
            (b.min_x..=b.max_x).contains(&pos.x),
            "{name}: {pos:?} over {b:?}"
        );
    }
    // A net with no port: over the middle of a horizontal segment of its line.
    let (pos, anchor, _, _) = badge(&s, "=Z");
    let lines = wires(&s, net(&d, t, "op_b"));
    let on_segment = lines.iter().flat_map(|(_, p)| p.windows(2)).any(|seg| {
        let (a, b) = (seg[0], seg[1]);
        a.y == b.y && pos.y == a.y - 1.0 && (anchor != Anchor::Center || pos.x == (a.x + b.x) / 2.0)
    });
    assert!(on_segment, "{pos:?} {anchor:?}");

    let margin = s.bounds.expand(2.0);
    for (text, _, _, _, b) in badges(&s) {
        assert!(
            margin.min_x <= b.min_x
                && b.max_x <= margin.max_x
                && margin.min_y <= b.min_y
                && b.max_y <= margin.max_y,
            "{text} {b:?} inside {margin:?}"
        );
    }
}

#[test]
fn hidden_base_layers_draw_no_copies_and_no_badges() {
    let (d, t) = hier();
    let data = alu_vcd();
    let root = HierarchyPath::default();
    let mut s = layout_module(&d, t);

    // Without port boxes a port signal falls back to its wire.
    hide(&mut s, &[LayerId::PORTS]);
    assert_eq!(
        apply_vcd_to_schematic(&mut s, &d, t, &root, &data, T, true),
        5
    );
    assert!(!on(&s, LayerId::WAVEFORM).any(|i| matches!(i.primitive, Primitive::Rect { .. })));
    let (_, clk_box) = port_box(&s, port(&d, t, "clk"));
    assert_ne!(badge(&s, "=1").0.y, clk_box.min_y - 1.0);

    // Without buses, the 32-bit signals have nothing left to draw on.
    hide(&mut s, &[LayerId::BUSES]);
    assert_eq!(
        apply_vcd_to_schematic(&mut s, &d, t, &root, &data, T, true),
        2
    );
    let mut texts: Vec<_> = badges(&s).into_iter().map(|b| b.0).collect();
    texts.sort();
    assert_eq!(texts, ["=0", "=1"]);

    hide(&mut s, &[LayerId::WIRES]);
    assert_eq!(
        apply_vcd_to_schematic(&mut s, &d, t, &root, &data, T, true),
        0
    );
    assert_eq!(on(&s, LayerId::WAVEFORM).count(), 0);
    // The layer keeps its place for the layer keys.
    assert!(s.layer(LayerId::WAVEFORM).is_some());
}

#[test]
fn empty_and_vertical_lines_on_a_hand_built_scene() {
    const M: ModuleId = ModuleId(0);
    let wire = |n: u32, points: &[(f64, f64)]| SceneItem {
        layer: LayerId::WIRES,
        design_ref: Some(DesignRef::Net(M, NetId(n))),
        primitive: Primitive::Polyline {
            points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
            is_bus: false,
            stroke: Rgba::rgb(255, 255, 255),
        },
    };
    let mut s = Scene::new(M, "t");
    for item in [
        wire(0, &[]),
        wire(0, &[(5.0, 5.0), (5.0, 9.0)]),
        wire(1, &[]),
        wire(2, &[(10.0, 2.0), (10.0, 6.0)]),
        wire(2, &[(10.0, 6.0), (20.0, 6.0)]),
        wire(3, &[(30.0, 8.0), (40.0, 8.0)]),
        SceneItem {
            layer: LayerId::PORTS,
            design_ref: Some(DesignRef::Port(M, PortId(0))),
            primitive: Primitive::Rect {
                min: Point::new(28.0, 0.0),
                max: Point::new(34.0, 2.0),
                fill: None,
                stroke: Rgba::rgb(255, 255, 255),
                double_border: false,
            },
        },
    ] {
        s.push(item);
    }
    let bounds = s.bounds;
    let signal = |r: DesignRef, net_ref: Option<DesignRef>, i: u32| MatchedSignal {
        design_ref: r,
        net_ref,
        display_name: format!("s{i}").into(),
        series: SignalSeriesId(i),
    };
    let mut link = VcdDesignLink {
        matched: vec![
            signal(DesignRef::Net(M, NetId(0)), None, 0),
            signal(DesignRef::Net(M, NetId(1)), None, 1),
            signal(DesignRef::Net(M, NetId(2)), None, 2),
            signal(
                DesignRef::Port(M, PortId(0)),
                Some(DesignRef::Net(M, NetId(3))),
                3,
            ),
        ],
        ..VcdDesignLink::default()
    };
    link.rebuild_index();
    let data = vcd(&[
        ("a", 1, &[(0, "1")]),
        ("b", 1, &[(0, "0")]),
        ("c", 4, &[(0, "1010")]),
        ("p", 1, &[(0, "z")]),
    ]);

    // Net 1 has only an empty line: nothing drawn, no badge, no panic.
    assert_eq!(apply_vcd_with_link(&mut s, &link, &data, 0, true), 3);
    let mut got: Vec<_> = (badges(&s).into_iter())
        .map(|(text, pos, anchor, _, _)| (text, pos, anchor))
        .collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        got,
        [
            // A later horizontal segment beats an earlier first point.
            ("=0xA".to_string(), Point::new(15.0, 5.0), Anchor::Center),
            // First point of a line with no horizontal segment.
            ("=1".to_string(), Point::new(5.0, 4.0), Anchor::Center),
            // The port box beats the wire drawn before it.
            ("=Z".to_string(), Point::new(31.0, -1.0), Anchor::Center),
        ]
    );
    let lines = on(&s, LayerId::WAVEFORM).filter_map(|i| match &i.primitive {
        Primitive::Polyline { points, .. } => Some(points.len()),
        _ => None,
    });
    assert_eq!(lines.collect::<Vec<_>>(), [2, 2, 2, 2]);
    assert_eq!(s.bounds, bounds);

    // Nothing matched: no layer, nothing drawn.
    let empty = VcdDesignLink::default();
    assert_eq!(apply_vcd_with_link(&mut s, &empty, &data, 0, true), 0);
    assert!(s.layer(LayerId::WAVEFORM).is_none());
    assert_eq!(on(&s, LayerId::WAVEFORM).count(), 0);
}

#[test]
fn clicks_still_reach_the_ports_and_nets_underneath() {
    let (d, t) = hier();
    let base = layout_module(&d, t);
    let (_, _, s, _) = alu_at(T);
    let mut probes = Vec::new();
    for name in ["clk", "zero_flag", "instr", "result_out"] {
        probes.push(port_box(&base, port(&d, t, name)).1.center());
    }
    for name in ["clk", "op_b", "result_out"] {
        for (_, p) in wires(&base, net(&d, t, name)) {
            probes.extend(
                p.windows(2)
                    .map(|s| Point::new((s[0].x + s[1].x) / 2.0, (s[0].y + s[1].y) / 2.0)),
            );
        }
    }
    for at in probes {
        assert_eq!(s.hit_test(at, 0.5), base.hit_test(at, 0.5), "at {at:?}");
    }
    let out = port_box(&base, port(&d, t, "result_out")).1.center();
    assert_eq!(s.hit_test(out, 0.5), Some(port(&d, t, "result_out")));
}

#[test]
fn waveform_sits_between_clock_tree_and_timing_path() {
    let (d, t) = hier();
    let root = HierarchyPath::default();
    let mut s = layout_module(&d, t);
    let sdc = SdcConstraints {
        source: "hand.sdc".into(),
        clocks: vec![ClockDef {
            name: "clk".into(),
            period_ns: 10.0,
            waveform: None,
            targets: vec![SdcTarget::Port("clk".into())],
        }],
        ..SdcConstraints::default()
    };
    let point = |name: &str, at: f64| TimingPoint {
        point: name.into(),
        cell_type: None,
        is_net: false,
        incr_ns: Some(at),
        path_ns: Some(at),
        edge: Some(EdgeDir::Rise),
    };
    let rpt = TimingReport {
        source: "hand.rpt".into(),
        paths: vec![TimingPath {
            index: 0,
            startpoint: "instr".into(),
            endpoint: "result_out".into(),
            path_group: Some("clk".into()),
            path_type: PathType::Max,
            check_kind: "setup".into(),
            launch_clock_points: Vec::new(),
            data_points: vec![point("instr", 0.0), point("result_out", 0.4)],
            data_arrival_ns: 0.4,
            data_required_ns: 0.3,
            slack_ns: -0.1,
            status: SlackStatus::Violated,
        }],
    };
    apply_clocks_to_schematic(&mut s, &d, t, &sdc, true);
    apply_vcd_to_schematic(&mut s, &d, t, &root, &alu_vcd(), T, true);
    apply_timing_to_schematic(&mut s, &d, t, &root, Some(&rpt), 0, None, true);
    let (clock, wave, timing) = (
        z_of(&s, LayerId::CLOCK_TREE),
        z_of(&s, LayerId::WAVEFORM),
        z_of(&s, LayerId::TIMING_PATH),
    );
    assert!(clock < wave && wave < timing, "{clock} < {wave} < {timing}");

    // Drawn in that order too.
    let mut order = Vec::new();
    s.visible_items_into(s.bounds, &mut order);
    let ranks: Vec<LayerId> = order.iter().map(|&(_, i)| s.items[i].layer).collect();
    let first = |id| ranks.iter().position(|&l| l == id).unwrap();
    let last = |id| ranks.iter().rposition(|&l| l == id).unwrap();
    assert!(last(LayerId::CLOCK_TREE) < first(LayerId::WAVEFORM));
    assert!(last(LayerId::WAVEFORM) < first(LayerId::TIMING_PATH));
}

/// The rows of a `w`x`h` Box canvas of `scene` through `camera`.
fn box_rows(scene: &Scene, camera: &Camera, w: u16, h: u16) -> Vec<String> {
    let area = Rect::new(0, 0, w, h);
    let mut buf = Buffer::empty(area);
    render_box(scene, camera, None, area, &mut buf);
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect())
        .collect()
}

#[test]
fn a_tight_docked_box_canvas_never_shows_a_cut_value() {
    let (_, _, s, _) = alu_at(T);
    let (pos, anchor, _, _) = badge(&s, "=0x2A");
    let lead = match anchor {
        Anchor::Left => 0,
        Anchor::Center => 2,
        Anchor::Right => 5,
    };
    // At zoom 1 the badge would start at `start`, cut by the canvas edge.
    for start in [25, -2] {
        let camera = Camera {
            offset_x: pos.x - f64::from(start + lead) - 0.5,
            offset_y: pos.y - 7.5,
            zoom: 1.0,
        };
        let rows = box_rows(&s, &camera, 28, 14);
        let text = rows.join("\n");
        assert!(rows[7].contains("=0x2A"), "start {start}:\n{text}");
        for row in &rows {
            for (i, _) in row.match_indices("=0x") {
                assert!(row[i..].starts_with("=0x2A"), "start {start}:\n{text}");
            }
        }
    }
}

#[test]
fn svg_export_carries_the_waveform_group_its_colours_and_badges() {
    let (_, _, s, _) = alu_at(T);
    let svg = export_svg(&s, SvgTheme::Dark);
    let start = svg
        .find(r#"<g id="layer-waveform">"#)
        .expect("waveform group");
    let group = &svg[start..start + svg[start..].find("</g>").unwrap()];
    for c in [COLOR_ONE, COLOR_ZERO, COLOR_X, COLOR_Z, COLOR_BUS_KNOWN] {
        assert!(
            group.contains(&c.to_hex()),
            "{} in the waveform group",
            c.to_hex()
        );
    }
    for text in ["=1", "=0", "=X", "=Z", "=0x2A"] {
        assert!(group.contains(&format!(">{text}</text>")), "{text} badge");
    }
    // It paints above the schematic layers.
    let labels = svg.find(r#"<g id="layer-labels">"#).unwrap();
    assert!(labels < start);

    // Every badge anchor lies inside the viewBox.
    let attr = |s: &str, name: &str| -> f64 {
        let at = s.find(&format!(r#"{name}=""#)).unwrap() + name.len() + 2;
        s[at..at + s[at..].find('"').unwrap()].parse().unwrap()
    };
    let head = &svg[..svg.find('>').unwrap()];
    let vb: Vec<f64> = {
        let at = head.find(r#"viewBox=""#).unwrap() + 9;
        let v = &head[at..at + head[at..].find('"').unwrap()];
        v.split(' ').map(|n| n.parse().unwrap()).collect()
    };
    let texts: Vec<&str> = group.lines().filter(|l| l.contains("<text ")).collect();
    assert_eq!(texts.len(), 5);
    for line in texts {
        let (x, y) = (attr(line, "x"), attr(line, "y"));
        assert!(
            vb[0] <= x && x <= vb[0] + vb[2] && vb[1] <= y && y <= vb[1] + vb[3],
            "{line} in {vb:?}"
        );
    }
}
