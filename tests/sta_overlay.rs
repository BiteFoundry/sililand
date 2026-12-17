//! Track S2-C: dual-domain STA overlays and renderer alignment, on S2.0
//! structs built by hand (no timing, SDC or SDF parser involved).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::{Design, DesignRef, HierarchyPath, ModuleId};
use sililand::phys::{
    CrossProbeMap, PdkPreset, PhysRef, PhysicalLayout, chip_to_world, load_def, load_lef,
};
use sililand::render::box_tui::render_box;
use sililand::render::rasterize_scene;
use sililand::scene::{
    Aabb, Anchor, Camera, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem,
};
use sililand::schematic::layout_module;
use sililand::sta::{
    ClockDef, DelayTriplet, EdgeDir, IoDelay, IoDelayKind, MatchKind, OverlaySummary, PathType,
    SdcConstraints, SdcTarget, SdfCell, SdfData, SdfInterconnect, SdfIoPath, SlackStatus,
    TimingException, TimingExceptionKind, TimingPath, TimingPoint, TimingReport,
    apply_clocks_to_layout, apply_clocks_to_schematic, apply_timing_to_layout,
    apply_timing_to_schematic, strip_sta_overlays,
};
use sililand::tui::LoadConfig;
use sililand::verilog::{ParseOptions, parse_verilog};

use MatchKind::{ExactLeaf, ProjectedOwner};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn hier() -> Design {
    let opts = ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    };
    parse_verilog(&opts).unwrap()
}

fn synth() -> Design {
    LoadConfig {
        paths: vec![fixture("synopsys/alu_syn.vg")],
        lib: vec![fixture("synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap()
}

fn def(with_lef: bool) -> PhysicalLayout {
    let lef = with_lef.then(|| load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap());
    load_def(
        &fixture("layout/alu_sky130.def"),
        lef.as_ref(),
        PdkPreset::Sky130,
    )
    .unwrap()
}

fn top(d: &Design) -> ModuleId {
    d.primary_top().unwrap()
}

fn inst(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    let i = d.module(m).instances.iter().find(|i| i.name == name);
    DesignRef::Instance(m, i.unwrap_or_else(|| panic!("no instance {name}")).id)
}

fn port(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Port(m, d.module(m).find_port(name).unwrap())
}

fn net(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Net(m, d.module(m).find_net(name).unwrap())
}

fn child(d: &Design, name: &str) -> (sililand::ir::InstanceId, ModuleId) {
    let i = d
        .module(top(d))
        .instances
        .iter()
        .find(|i| i.name == name)
        .unwrap();
    (i.id, i.module_id)
}

fn comp(l: &PhysicalLayout, name: &str) -> u32 {
    l.components
        .iter()
        .find(|c| c.inst_name == name)
        .unwrap()
        .id
}

fn pnet(l: &PhysicalLayout, name: &str) -> u32 {
    l.nets.iter().find(|n| n.net_name == name).unwrap().id
}

/// One timing path of \`(pin, incr ns)\` data rows.
fn report(status: SlackStatus, slack: f64, check: &str, rows: &[(&str, f64)]) -> TimingReport {
    let mut at = 0.0;
    let data_points: Vec<TimingPoint> = rows
        .iter()
        .map(|&(point, incr)| {
            at += incr;
            TimingPoint {
                point: point.into(),
                cell_type: None,
                is_net: false,
                incr_ns: Some(incr),
                path_ns: Some(at),
                edge: Some(EdgeDir::Rise),
                line: 0,
            }
        })
        .collect();
    TimingReport {
        source: "hand.rpt".into(),
        paths: vec![TimingPath {
            index: 0,
            startpoint: rows[0].0.into(),
            endpoint: rows[rows.len() - 1].0.into(),
            path_group: Some("clk".into()),
            path_type: if check == "hold" {
                PathType::Min
            } else {
                PathType::Max
            },
            check_kind: check.into(),
            launch_clock_points: Vec::new(),
            data_points,
            data_arrival_ns: at,
            data_required_ns: at + slack,
            slack_ns: slack,
            status,
            line: 0,
            arrival_line: 0,
            required_line: 0,
            slack_line: 0,
        }],
        ..TimingReport::default()
    }
}

/// \`create_clock\` per \`(name, period, port)\`, then the I/O delays.
fn sdc(clocks: &[(&str, f64, &str)], io: &[(IoDelayKind, f64, SdcTarget)]) -> SdcConstraints {
    SdcConstraints {
        source: "hand.sdc".into(),
        clocks: clocks
            .iter()
            .map(|&(name, period_ns, port)| ClockDef {
                name: name.into(),
                period_ns,
                waveform: None,
                targets: vec![SdcTarget::Port(port.into())],
                line: 0,
            })
            .collect(),
        io_delays: io
            .iter()
            .map(|(kind, delay_ns, target)| IoDelay {
                kind: *kind,
                clock: "clk".into(),
                delay_ns: *delay_ns,
                is_min: false,
                is_max: false,
                targets: vec![target.clone()],
                line: 0,
            })
            .collect(),
        ..SdcConstraints::default()
    }
}

fn clk_sdc() -> SdcConstraints {
    sdc(
        &[("clk", 10.0, "clk")],
        &[
            (IoDelayKind::Input, 2.0, SdcTarget::AllInputs),
            (IoDelayKind::Output, 1.5, SdcTarget::AllOutputs),
        ],
    )
}

fn ns(v: f64) -> DelayTriplet {
    DelayTriplet {
        min: Some(v * 0.8),
        typ: Some(v),
        max: Some(v * 1.2),
    }
}

/// Cells \`(celltype, instance, from, to, ns)\` and wires \`(from, to, ns)\`.
fn sdf(cells: &[(&str, &str, &str, &str, f64)], wires: &[(&str, &str, f64)]) -> SdfData {
    SdfData {
        source: "hand.sdf".into(),
        divider: '/',
        cells: cells
            .iter()
            .map(|&(celltype, instance, from, to, d)| SdfCell {
                celltype: celltype.into(),
                instance: instance.into(),
                iopaths: vec![SdfIoPath {
                    from_pin: from.into(),
                    from_edge: None,
                    to_pin: to.into(),
                    cond: None,
                    rise: ns(d),
                    fall: Some(ns(d * 0.5)),
                    line: 0,
                }],
            })
            .collect(),
        interconnects: wires
            .iter()
            .map(|&(from, to, d)| SdfInterconnect {
                from_pin: from.into(),
                to_pin: to.into(),
                rise: ns(d),
                fall: None,
            })
            .collect(),
        ..SdfData::default()
    }
}

fn on(scene: &Scene, id: LayerId) -> Vec<&Primitive> {
    let items = scene.items.iter().filter(|i| i.layer == id);
    items.map(|i| &i.primitive).collect()
}

fn texts(scene: &Scene, id: LayerId) -> Vec<String> {
    let labels = on(scene, id).into_iter().filter_map(|p| match p {
        Primitive::Label { text, .. } => Some(text.to_string()),
        _ => None,
    });
    labels.collect()
}

/// \`(box, stroke, double border)\` of each overlay rectangle.
fn rects(scene: &Scene, id: LayerId) -> Vec<(Aabb, Rgba, bool)> {
    let rects = on(scene, id).into_iter().filter_map(|p| match p {
        Primitive::Rect {
            min,
            max,
            stroke,
            double_border,
            fill,
        } => {
            assert_eq!(*fill, None, "overlay boxes are unfilled");
            Some((
                Aabb::new(min.x, min.y, max.x, max.y),
                *stroke,
                *double_border,
            ))
        }
        _ => None,
    });
    rects.collect()
}

fn lines(scene: &Scene, id: LayerId) -> Vec<Vec<Point>> {
    let lines = on(scene, id).into_iter().filter_map(|p| match p {
        Primitive::Polyline { points, .. } => Some(points.clone()),
        _ => None,
    });
    lines.collect()
}

fn covers(outer: Aabb, inner: Aabb) -> bool {
    outer.min_x <= inner.min_x
        && outer.min_y <= inner.min_y
        && outer.max_x >= inner.max_x
        && outer.max_y >= inner.max_y
}

fn kinds(s: &OverlaySummary) -> Vec<(Option<DesignRef>, Option<MatchKind>)> {
    s.resolved
        .iter()
        .map(|r| (r.design_ref, r.match_kind))
        .collect()
}

/// What \`n\`/\`N\` steps through (\`tui::input::cycle_selection\`), the whole scene in view.
fn cycle_refs(scene: &Scene) -> Vec<DesignRef> {
    let mut seen = HashSet::new();
    let mut refs: Vec<DesignRef> = scene
        .items
        .iter()
        .filter(|i| scene.layer_visible(i.layer))
        .filter(|i| i.try_bounds().is_some_and(|b| b.intersects(scene.bounds)))
        .filter_map(|i| i.design_ref)
        .filter(|r| seen.insert(*r))
        .collect();
    refs.sort_by_key(|r| match r {
        DesignRef::Instance(..) => 0,
        DesignRef::Port(..) => 1,
        _ => 2,
    });
    refs
}

fn z_of(scene: &Scene, id: LayerId) -> i32 {
    let layers: Vec<_> = scene.layers.iter().filter(|l| l.id == id).collect();
    assert_eq!(layers.len(), 1, "{id:?} appears once");
    layers[0].z_order
}

fn item_box(scene: &Scene, key: DesignRef) -> Aabb {
    let items = scene.items.iter().filter(|i| i.design_ref == Some(key));
    items.map(SceneItem::bounds).reduce(Aabb::union).unwrap()
}

fn group<'a>(svg: &'a str, name: &str) -> &'a str {
    let start = svg.find(&format!(r#"<g id="layer-{name}">"#)).unwrap();
    let end = start + svg[start..].find("</g>").unwrap();
    &svg[start..end]
}

#[test]
fn hierarchical_rtl_top_splits_exact_leaves_from_projected_owners() {
    let d = hier();
    let t = top(&d);
    let mut scene = layout_module(&d, t);
    let rpt = report(
        SlackStatus::Violated,
        -0.42,
        "setup",
        &[
            ("instr[28]", 0.0),
            ("u_dec/alu_op[0]", 0.05),
            ("u_alu/U_ADD_0/CO", 0.42),
            ("u_alu/y[0]", 0.10),
            ("u_rf/regs_reg[0][0]/D", 0.08),
            ("rs1[0]", 0.01),
        ],
    );
    let s = apply_timing_to_schematic(
        &mut scene,
        &d,
        t,
        &HierarchyPath::default(),
        Some(&rpt),
        0,
        None,
        true,
    );
    assert_eq!(
        kinds(&s),
        [
            (Some(port(&d, t, "instr")), Some(ExactLeaf)),
            (Some(inst(&d, t, "u_dec")), Some(ExactLeaf)),
            // A synthesized gate RTL never had: shown on the block that owns it.
            (Some(inst(&d, t, "u_alu")), Some(ProjectedOwner)),
            (Some(inst(&d, t, "u_alu")), Some(ExactLeaf)),
            (Some(inst(&d, t, "u_rf")), Some(ProjectedOwner)),
            (Some(net(&d, t, "rs1")), Some(ExactLeaf)),
        ]
    );
    assert_eq!((s.matched_stages, s.total_stages), (6, 6));
    assert_eq!(s.max_incr_stage, Some(2));
    let raw: Vec<_> = s.resolved.iter().map(|r| r.raw_point.as_str()).collect();
    assert_eq!(raw[2], "u_alu/U_ADD_0/CO");
    let labels = texts(&scene, LayerId::TIMING_PATH);
    assert!(
        labels.contains(&"VIOLATED slack -0.42ns setup".to_string()),
        "{labels:?}"
    );
    // u_alu is visited twice: one box, one label with both stages, starred.
    assert!(
        labels.contains(&"★ max Incr #3 0.42ns | #4 0.10ns".to_string()),
        "{labels:?}"
    );
    let alu = item_box(&scene, inst(&d, t, "u_alu"));
    let starred: Vec<_> = rects(&scene, LayerId::TIMING_PATH)
        .into_iter()
        .filter(|r| r.2)
        .collect();
    assert_eq!(starred.len(), 1);
    assert!(covers(starred[0].0, alu));
}

#[test]
fn hierarchical_rtl_drill_down_matches_only_real_inner_names() {
    let d = hier();
    let (u_alu, core) = child(&d, "u_alu");
    let mut scene = layout_module(&d, core);
    let rpt = report(
        SlackStatus::Met,
        0.2,
        "setup",
        &[
            ("u_alu/a[0]", 0.1),
            ("u_alu/U_ADD_0/CO", 0.3),
            ("u_rf/rdata1[0]", 0.1),
            ("a[0]", 0.1),
            ("u_alu/y[0]", 0.1),
        ],
    );
    let at_alu = HierarchyPath(vec![u_alu]);
    let s = apply_timing_to_schematic(&mut scene, &d, core, &at_alu, Some(&rpt), 0, None, true);
    assert_eq!(
        kinds(&s),
        [
            (Some(port(&d, core, "a")), Some(ExactLeaf)),
            // Inside u_alu there are only two assigns: no gate to force a match on.
            (None, None),
            (None, None),
            (None, None),
            (Some(port(&d, core, "y")), Some(ExactLeaf)),
        ]
    );
    assert_eq!(s.matched_stages, 2);

    // A sibling's port of the same name is not this module's.
    let (u_rf, regfile) = child(&d, "u_rf");
    let mut scene = layout_module(&d, regfile);
    let rpt = report(
        SlackStatus::Met,
        0.2,
        "setup",
        &[("u_dec/rs1[0]", 0.1), ("u_rf/rs1[0]", 0.1)],
    );
    let at_rf = HierarchyPath(vec![u_rf]);
    let s = apply_timing_to_schematic(&mut scene, &d, regfile, &at_rf, Some(&rpt), 0, None, true);
    assert_eq!(
        kinds(&s),
        [
            (None, None),
            (Some(port(&d, regfile, "rs1")), Some(ExactLeaf))
        ]
    );

    // A path that does not lead to the module resolves nothing.
    let mut scene = layout_module(&d, regfile);
    let s = apply_timing_to_schematic(&mut scene, &d, regfile, &at_alu, Some(&rpt), 0, None, true);
    assert_eq!(s.matched_stages, 0);
}

#[test]
fn synthesized_netlist_merges_revisits_and_stars_the_max_incr_stage_with_sdf() {
    let d = synth();
    let t = top(&d);
    let mut scene = layout_module(&d, t);
    let rows = [
        ("u_rf/U_REG_0/CK", 0.0),
        ("u_rf/U_REG_0/Q", 0.12),
        ("u_rf/U5/Y", 0.08),
        ("u_alu/U0/Y", 0.05),
        ("u_alu/U1/Y", 0.04),
        ("u_alu/U_MUX_0/Y", 0.30),
        ("u_alu/U5/Y", 0.07),
        ("u_rf/U3/Y", 0.06),
        ("u_rf/U_REG_0/D", 0.0),
    ];
    let rpt = report(SlackStatus::Met, 0.15, "setup", &rows);
    let delays = sdf(
        &[("MUX2_X1", "u_alu/U_MUX_0", "S", "Y", 0.28)],
        &[("u_rf/U3/Y", "u_rf/U_REG_0/D", 0.03)],
    );
    let root = HierarchyPath::default();
    let s = apply_timing_to_schematic(&mut scene, &d, t, &root, Some(&rpt), 0, Some(&delays), true);
    let want: Vec<_> = rows
        .iter()
        .map(|(p, _)| {
            (
                Some(inst(&d, t, p.rsplit_once('/').unwrap().0)),
                Some(ExactLeaf),
            )
        })
        .collect();
    assert_eq!(kinds(&s), want);
    assert_eq!(s.max_incr_stage, Some(5));

    let boxes = rects(&scene, LayerId::TIMING_PATH);
    assert_eq!(boxes.len(), 7, "one box per distinct cell");
    let starred: Vec<_> = boxes.iter().filter(|b| b.2).collect();
    assert_eq!(starred.len(), 1);
    assert!(covers(
        starred[0].0,
        item_box(&scene, inst(&d, t, "u_alu/U_MUX_0"))
    ));
    assert!(boxes.iter().filter(|b| !b.2).all(|b| b.1 != starred[0].1));

    let labels = texts(&scene, LayerId::TIMING_PATH);
    for want in [
        "MET slack 0.15ns setup",
        "#1 0.00ns | #2 0.12ns | #9 0.00ns SDF 0.03ns",
        "★ max Incr #6 0.30ns SDF 0.28ns",
        "#8 0.06ns",
    ] {
        assert!(labels.contains(&want.to_string()), "{want} in {labels:?}");
    }
    // 8 stops after the CK -> Q revisit: 7 flightlines, each with a 3-point arrowhead.
    let lines = lines(&scene, LayerId::TIMING_PATH);
    assert_eq!(lines.len(), 14);
    assert_eq!(lines.iter().filter(|l| l.len() == 3).count(), 7);
}

#[test]
fn def_layout_resolves_with_and_without_lef_and_cross_probe() {
    let rows = [
        ("clk", 0.0),
        ("u_rf/U_REG_0/Q", 0.12),
        ("u_alu/U5/Y", 0.30),
        ("alu_result[0]", 0.02),
        ("u_rf/U3/Y", 0.06),
        ("alu_result[31]", 0.0),
        ("u_dec\\/x/Y", 0.01),
    ];
    let rpt = report(SlackStatus::Violated, -0.42, "setup", &rows);

    // Standalone layout with LEF: PhysicalCell / PhysicalNet keys.
    let l = def(true);
    let mut scene = l.export_scene(None).unwrap();
    let s = apply_timing_to_layout(&mut scene, &l, None, Some(&rpt), 0, None, true);
    let cell = |n| Some(DesignRef::PhysicalCell(comp(&l, n)));
    let wire = |n| Some(DesignRef::PhysicalNet(pnet(&l, n)));
    assert_eq!(
        kinds(&s),
        [
            (wire("clk"), Some(ExactLeaf)),
            (cell("u_rf"), Some(ProjectedOwner)),
            (cell("u_alu"), Some(ProjectedOwner)),
            (wire("alu_result[0]"), Some(ExactLeaf)),
            (cell("u_rf"), Some(ProjectedOwner)),
            // Another bit of the bus is not the one DEF net.
            (None, None),
            // An escaped divider is part of the name, not a path into u_dec.
            (None, None),
        ]
    );
    let boxes = rects(&scene, LayerId::TIMING_PATH);
    let rf = l.components[comp(&l, "u_rf") as usize].bbox;
    let alu = l.components[comp(&l, "u_alu") as usize].bbox;
    assert_eq!(boxes.iter().filter(|b| covers(b.0, rf)).count(), 1);
    assert!(boxes.iter().any(|b| b.2 && covers(b.0, alu)));
    // u_rf -> u_alu -> u_rf: two flightlines, there and back, each with its arrowhead.
    let flights = lines(&scene, LayerId::TIMING_PATH);
    assert_eq!(flights.len(), 4);
    assert_eq!(flights.iter().filter(|l| l.len() == 3).count(), 2);
    // Net stages outline their own wires.
    assert!(boxes.len() > 2);

    // Without LEF the components are points: origin markers and labels.
    let bare = def(false);
    let mut scene = bare.export_scene(None).unwrap();
    let s2 = apply_timing_to_layout(&mut scene, &bare, None, Some(&rpt), 0, None, true);
    assert_eq!(kinds(&s2), kinds(&s));
    let origin = chip_to_world(bare.components[comp(&bare, "u_rf") as usize].origin_um);
    assert!(on(&scene, LayerId::TIMING_PATH).iter().any(|p| matches!(p,
        Primitive::Marker { pos, kind: MarkerKind::Junction, .. } if *pos == origin)));
    assert!(
        texts(&scene, LayerId::TIMING_PATH)
            .iter()
            .any(|t| t.starts_with("#2 0.12ns"))
    );

    // Split: the keys the cross-probed viewport query selects by.
    let d = hier();
    let t = top(&d);
    let xprobe = CrossProbeMap::build(&d, t, &l);
    let mut split = l.query_viewport(l.bounds, 8.0, None, Some(&xprobe));
    let keys: HashSet<_> = split.items.iter().filter_map(|i| i.design_ref).collect();
    let s3 = apply_timing_to_layout(
        &mut split,
        &l,
        Some((&d, t, &xprobe)),
        Some(&rpt),
        0,
        None,
        true,
    );
    assert_eq!(
        kinds(&s3),
        [
            (Some(net(&d, t, "clk")), Some(ExactLeaf)),
            (Some(inst(&d, t, "u_rf")), Some(ProjectedOwner)),
            (Some(inst(&d, t, "u_alu")), Some(ProjectedOwner)),
            (Some(net(&d, t, "alu_result")), Some(ExactLeaf)),
            (Some(inst(&d, t, "u_rf")), Some(ProjectedOwner)),
            (None, None),
            (None, None),
        ]
    );
    for r in s3.resolved.iter().filter_map(|r| r.design_ref) {
        assert!(keys.contains(&r), "{r:?} is a key of the Split scene");
    }
    assert_eq!(
        s3.resolved[0].design_ref,
        Some(xprobe.resolve(PhysRef::Net(pnet(&l, "clk"))))
    );
}

#[test]
fn overlays_never_steal_clicks_or_n_cycling() {
    let rpt = report(
        SlackStatus::Violated,
        -0.42,
        "setup",
        &[("clk", 0.0), ("u_rf/U_REG_0/Q", 0.2), ("u_alu/U5/Y", 0.1)],
    );
    let at = Point::new(28.05, -16.5);

    // Standalone DEF+LEF: the clk met2 line inside the u_rf box.
    let l = def(true);
    let clk = DesignRef::PhysicalNet(pnet(&l, "clk"));
    let mut scene = l.export_scene(None).unwrap();
    assert_eq!(scene.hit_test(at, 0.05), Some(clk));
    let cycle = cycle_refs(&scene);
    apply_clocks_to_layout(&mut scene, &l, None, &clk_sdc(), true);
    apply_timing_to_layout(&mut scene, &l, None, Some(&rpt), 0, None, true);
    assert!(
        rects(&scene, LayerId::TIMING_PATH)
            .iter()
            .any(|r| r.0.contains(at))
    );
    assert!(
        scene
            .items
            .iter()
            .filter(|i| i.layer.is_overlay())
            .all(|i| i.design_ref.is_none())
    );
    assert_eq!(scene.hit_test(at, 0.05), Some(clk));
    assert_eq!(cycle_refs(&scene), cycle);
    // Hidden base layers stay unselectable with the overlays on top.
    for layer in scene.layers.iter_mut().filter(|l| !l.id.is_overlay()) {
        layer.visible = false;
    }
    assert_eq!(scene.hit_test(at, 0.05), None);
    assert!(cycle_refs(&scene).is_empty());

    // Split pane keys.
    let d = hier();
    let t = top(&d);
    let xprobe = CrossProbeMap::build(&d, t, &l);
    let mut split = l.query_viewport(l.bounds, 8.0, None, Some(&xprobe));
    assert_eq!(split.hit_test(at, 0.05), Some(net(&d, t, "clk")));
    let cycle = cycle_refs(&split);
    let rtl = Some((&d, t, &xprobe));
    apply_clocks_to_layout(&mut split, &l, rtl, &clk_sdc(), true);
    apply_timing_to_layout(&mut split, &l, rtl, Some(&rpt), 0, None, true);
    assert_eq!(split.hit_test(at, 0.05), Some(net(&d, t, "clk")));
    assert_eq!(cycle_refs(&split), cycle);

    // Schematic: a click inside a highlighted block selects the block.
    let mut sch = layout_module(&d, t);
    let rf = item_box(&sch, inst(&d, t, "u_rf")).center();
    let picked = sch.hit_test(rf, 0.5);
    assert_eq!(picked, Some(inst(&d, t, "u_rf")));
    let cycle = cycle_refs(&sch);
    apply_clocks_to_schematic(&mut sch, &d, t, &clk_sdc(), true);
    let root = HierarchyPath::default();
    apply_timing_to_schematic(&mut sch, &d, t, &root, Some(&rpt), 0, None, true);
    assert!(!on(&sch, LayerId::TIMING_PATH).is_empty());
    assert_eq!(sch.hit_test(rf, 0.5), picked);
    assert_eq!(cycle_refs(&sch), cycle);
}

#[test]
fn custom_high_z_stack_keeps_clock_tree_below_timing_path_without_overflow() {
    let l = def(true);
    let rpt = report(SlackStatus::Met, 0.1, "hold", &[("u_rf/U_REG_0/Q", 0.2)]);
    let sdc = clk_sdc();
    let mut scene = l.export_scene(None).unwrap();
    let apply = |scene: &mut Scene| {
        apply_clocks_to_layout(scene, &l, None, &sdc, true);
        apply_timing_to_layout(scene, &l, None, Some(&rpt), 0, None, true);
    };
    apply(&mut scene);
    assert!(scene.max_base_z() < 880, "the default stack");
    assert_eq!(
        (
            z_of(&scene, LayerId::CLOCK_TREE),
            z_of(&scene, LayerId::TIMING_PATH)
        ),
        (900, 950)
    );
    // A hold path is starred by max(Incr), never blamed on a slowest cell.
    assert!(texts(&scene, LayerId::TIMING_PATH).contains(&"★ max Incr #1 0.20ns".to_string()));
    let count = scene.items.len();

    // A user layer map with z above both defaults: re-applying replaces, never stacks.
    scene.layers[0].z_order = 5000;
    apply(&mut scene);
    assert_eq!(scene.items.len(), count);
    let (clock, timing) = (
        z_of(&scene, LayerId::CLOCK_TREE),
        z_of(&scene, LayerId::TIMING_PATH),
    );
    assert_eq!((clock, timing), (5020, 5030));
    let mut order = Vec::new();
    let layers = scene.visible_items_into(scene.bounds, &mut order);
    let last = scene.items[order.last().unwrap().1].layer;
    assert_eq!((last, layers.z_order(last)), (LayerId::TIMING_PATH, 5030));

    scene.layers[0].z_order = i32::MAX - 5;
    apply(&mut scene);
    assert_eq!(z_of(&scene, LayerId::CLOCK_TREE), i32::MAX);
    assert_eq!(z_of(&scene, LayerId::TIMING_PATH), i32::MAX);

    strip_sta_overlays(&mut scene);
    assert_eq!(scene.layers.len(), l.layers.len());
    assert!(scene.items.iter().all(|i| !i.layer.is_overlay()));
}

#[test]
fn standalone_sdf_annotates_cells_and_wires_without_a_path_or_slack() {
    let no_fake = |labels: &[String]| {
        assert!(!labels.is_empty());
        for t in labels {
            assert!(t.starts_with("SDF "), "{t}");
            assert!(!t.contains("slack") && !t.contains("MET") && !t.contains("VIOLATED"));
        }
    };

    let d = synth();
    let t = top(&d);
    let mut scene = layout_module(&d, t);
    let delays = sdf(
        &[
            ("DFFR_X1", "u_rf/U_REG_0", "CK", "Q", 0.21),
            ("MUX2_X1", "u_alu/U5", "S", "Y", 0.11),
            ("INV_X1", "u_gone/U9", "A", "Y", 0.05),
        ],
        &[("u_alu/U5/Y", "u_rf/U3/B", 0.03)],
    );
    let root = HierarchyPath::default();
    let s = apply_timing_to_schematic(&mut scene, &d, t, &root, None, 0, Some(&delays), true);
    assert_eq!(s, OverlaySummary::default());
    let mut labels = texts(&scene, LayerId::TIMING_PATH);
    labels.sort();
    assert_eq!(
        labels,
        [
            "SDF DFFR_X1 0.21ns",
            "SDF MUX2_X1 0.11ns",
            "SDF wire 0.03ns"
        ]
    );
    no_fake(&labels);
    assert_eq!(on(&scene, LayerId::TIMING_PATH).len(), 3, "labels only");

    let l = def(true);
    let mut scene = l.export_scene(None).unwrap();
    let delays = sdf(
        &[("regfile", "u_rf", "clk", "rdata1", 1.2)],
        &[
            ("u_rf/rdata1", "u_alu/a", 0.04),
            ("u_rf/rdata1", "u_dec/instr", 0.5),
        ],
    );
    let s = apply_timing_to_layout(&mut scene, &l, None, None, 0, Some(&delays), true);
    assert_eq!(s, OverlaySummary::default());
    let mut labels = texts(&scene, LayerId::TIMING_PATH);
    labels.sort();
    // The second wire joins pins of two different nets: no net carries it.
    assert_eq!(labels, ["SDF regfile 1.20ns", "SDF wire 0.04ns"]);
    no_fake(&labels);
}

#[test]
fn clock_tree_needs_clocks_and_trusts_only_liberty_clock_pins() {
    // Exceptions alone draw no clock tree.
    let d = hier();
    let t = top(&d);
    let mut scene = layout_module(&d, t);
    let only_exceptions = SdcConstraints {
        exceptions: vec![TimingException {
            kind: TimingExceptionKind::FalsePath,
            from: vec![SdcTarget::Port("instr".into())],
            through: Vec::new(),
            to: Vec::new(),
            line: 0,
        }],
        ..SdcConstraints::default()
    };
    apply_clocks_to_schematic(&mut scene, &d, t, &only_exceptions, true);
    assert!(scene.layer(LayerId::CLOCK_TREE).is_none());

    // RTL without Liberty: the clock port and its net, all_inputs/all_outputs
    // by port direction, and no clocked cell guessed from fanout.
    apply_clocks_to_schematic(&mut scene, &d, t, &clk_sdc(), true);
    let mut labels = texts(&scene, LayerId::CLOCK_TREE);
    labels.sort();
    assert_eq!(
        labels,
        [
            "clk 10.00ns",
            "in 2.00ns @clk",
            "in 2.00ns @clk",
            "out 1.50ns @clk",
            "out 1.50ns @clk"
        ]
    );
    let boxes = rects(&scene, LayerId::CLOCK_TREE);
    assert_eq!(boxes.len(), 4, "four port boxes, no instance");
    let rf = item_box(&scene, inst(&d, t, "u_rf"));
    assert!(!boxes.iter().any(|b| covers(b.0, rf)));
    assert!(
        !lines(&scene, LayerId::CLOCK_TREE).is_empty(),
        "the clk net"
    );

    // Inside a block the SDC's top-level names mean nothing.
    let (_, core) = child(&d, "u_alu");
    let mut inner = layout_module(&d, core);
    apply_clocks_to_schematic(&mut inner, &d, core, &clk_sdc(), true);
    assert!(on(&inner, LayerId::CLOCK_TREE).is_empty());

    // Gate level with Liberty: the two flops clocked on CK, in the clock's colour.
    let syn = synth();
    let st = top(&syn);
    let mut scene = layout_module(&syn, st);
    let two = sdc(&[("clk", 10.0, "clk"), ("vclk", 5.0, "instr")], &[]);
    apply_clocks_to_schematic(&mut scene, &syn, st, &two, true);
    let boxes = rects(&scene, LayerId::CLOCK_TREE);
    for reg in ["u_rf/U_REG_0", "u_rf/U_REG_1"] {
        let b = item_box(&scene, inst(&syn, st, reg));
        assert!(boxes.iter().any(|r| covers(r.0, b)), "{reg} highlighted");
    }
    let clk_box = item_box(&scene, port(&syn, st, "clk"));
    let instr_box = item_box(&scene, port(&syn, st, "instr"));
    let ink = |b: Aabb| boxes.iter().find(|r| covers(r.0, b)).unwrap().1;
    assert_ne!(ink(clk_box), ink(instr_box), "one colour per clock");
    let mux = item_box(&scene, inst(&syn, st, "u_rf/U3"));
    assert!(
        !boxes.iter().any(|r| covers(r.0, mux)),
        "fanout is not clocked"
    );

    // Layout: the clk net; all_inputs needs the RTL port directions.
    let l = def(true);
    let mut scene = l.export_scene(None).unwrap();
    apply_clocks_to_layout(&mut scene, &l, None, &clk_sdc(), true);
    assert_eq!(texts(&scene, LayerId::CLOCK_TREE), ["clk 10.00ns"]);
    let met2 = rects(&scene, LayerId::CLOCK_TREE);
    assert!(met2.iter().any(|r| r.0.contains(Point::new(28.05, -16.5))));
    let xprobe = CrossProbeMap::build(&d, t, &l);
    let mut split = l.query_viewport(l.bounds, 8.0, None, Some(&xprobe));
    apply_clocks_to_layout(&mut split, &l, Some((&d, t, &xprobe)), &clk_sdc(), true);
    let mut labels = texts(&split, LayerId::CLOCK_TREE);
    labels.sort();
    assert_eq!(
        labels,
        [
            "clk 10.00ns",
            "in 2.00ns @clk",
            "in 2.00ns @clk",
            "out 1.50ns @clk",
            "out 1.50ns @clk"
        ]
    );
}

#[test]
fn plotter_svg_keeps_wires_whole_and_never_hatches_overlay_boxes() {
    let d = hier();
    let t = top(&d);
    let mut scene = layout_module(&d, t);
    let before = export_svg(&scene, SvgTheme::Plotter);
    let rpt = report(
        SlackStatus::Violated,
        -0.42,
        "setup",
        &[
            ("u_dec/alu_op[0]", 0.05),
            ("u_alu/U_ADD_0/CO", 0.42),
            ("u_rf/regs_reg[0][0]/D", 0.08),
        ],
    );
    apply_clocks_to_schematic(&mut scene, &d, t, &clk_sdc(), true);
    let root = HierarchyPath::default();
    apply_timing_to_schematic(&mut scene, &d, t, &root, Some(&rpt), 0, None, true);
    let after = export_svg(&scene, SvgTheme::Plotter);

    assert_eq!(group(&after, "wires"), group(&before, "wires"));
    assert_eq!(group(&after, "blocks"), group(&before, "blocks"));
    // Hatching is drawn as <line> strokes; overlays draw polylines and text only.
    assert!(
        group(&after, "blocks").contains("<line "),
        "blocks stay hatched"
    );
    let timing = group(&after, "timingpath");
    assert!(!timing.contains("<line "), "overlay boxes are not hatched");
    for text in ["VIOLATED slack -0.42ns setup", "★ max Incr #2 0.42ns"] {
        assert!(timing.contains(text), "{text}");
    }
    // Flightlines cross the blocks they join, uncut: one SVG polyline per item.
    let polylines = timing.matches("<polyline").count();
    assert_eq!(polylines, lines(&scene, LayerId::TIMING_PATH).len());
    assert_eq!(polylines, 4);
    let clocks = group(&after, "clocktree");
    assert!(clocks.contains("clk 10.00ns") && clocks.contains("in 2.00ns @clk"));
    assert!(!clocks.contains("<line "));
}

#[test]
fn physical_svg_draws_the_inner_border_and_arrowheads() {
    let l = def(true);
    let mut scene = l.export_scene(None).unwrap();
    let rpt = report(
        SlackStatus::Violated,
        -0.42,
        "setup",
        &[
            ("u_rf/U_REG_0/Q", 0.1),
            ("u_alu/U5/Y", 0.4),
            ("u_rf/U3/Y", 0.1),
        ],
    );
    apply_timing_to_layout(&mut scene, &l, None, Some(&rpt), 0, None, true);
    let svg = export_svg(&scene, SvgTheme::Dark);
    let timing = group(&svg, "timingpath");
    let boxes = rects(&scene, LayerId::TIMING_PATH);
    assert_eq!(boxes.iter().filter(|b| b.2).count(), 1);
    assert_eq!(
        timing.matches("<rect").count(),
        boxes.len() + 1,
        "one inner border"
    );
    let arrows = timing
        .split("<polyline points=\"")
        .skip(1)
        .filter(|s| s[..s.find('"').unwrap()].split(' ').count() == 3)
        .count();
    assert_eq!(arrows, 2);
    assert!(timing.contains("VIOLATED slack -0.42ns setup"));
    assert!(timing.contains("★ max Incr #2 0.40ns"));
}

#[test]
fn box_surface_keeps_overlay_lines_off_wire_junctions() {
    let mut scene = Scene::new(ModuleId(0), "cross");
    let line = |layer, points: Vec<Point>| SceneItem {
        layer,
        design_ref: None,
        primitive: Primitive::Polyline {
            points,
            is_bus: false,
            stroke: Rgba::rgb(200, 200, 200),
        },
    };
    scene.push(line(
        LayerId::WIRES,
        vec![Point::new(0.0, 2.0), Point::new(10.0, 2.0)],
    ));
    scene.layers.push(Layer::timing_path(true));
    scene.push(line(
        LayerId::TIMING_PATH,
        vec![Point::new(5.0, 0.0), Point::new(5.0, 4.0)],
    ));
    let area = Rect::new(0, 0, 12, 6);
    let mut buf = Buffer::empty(area);
    render_box(&scene, &Camera::default(), None, area, &mut buf);
    let glyphs: String = (0..6)
        .flat_map(|y| (0..12).map(move |x| (x, y)))
        .map(|(x, y)| buf[(x, y)].symbol().to_string())
        .collect();
    assert!(glyphs.contains('─') && glyphs.contains('│'), "{glyphs}");
    for junction in ['┼', '┬', '┴', '├', '┤'] {
        assert!(!glyphs.contains(junction), "{junction} in {glyphs}");
    }
}

#[test]
fn raster_surface_draws_the_star_glyph() {
    let shot = |text: &str| {
        let mut scene = Scene::new(ModuleId(0), "star");
        scene.push(SceneItem {
            layer: LayerId::LABELS,
            design_ref: None,
            primitive: Primitive::Label {
                pos: Point::new(1.0, 1.0),
                text: text.into(),
                anchor: Anchor::Left,
                color: Rgba::rgb(255, 255, 255),
            },
        });
        rasterize_scene(
            &scene,
            &Camera::default(),
            None,
            Rect::new(0, 0, 4, 3),
            (8, 16),
        )
        .to_rgba8()
    };
    let (star, unknown, blank) = (shot("★"), shot("?"), shot(" "));
    assert_ne!(star, unknown, "★ has its own glyph");
    assert_ne!(star, blank);
    assert_ne!(star, shot("*"));
}
