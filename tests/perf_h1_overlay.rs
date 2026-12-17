//! Phase H1-2: the layout STA, CTS and power overlays resolve only the names
//! they look up, with every precedence rule of the full-chip name maps they
//! replace, and one combined pass draws what the separate overlays draw.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sililand::ir::{Design, DesignRef, ModuleId};
use sililand::liberty::load_liberty;
use sililand::phys::{
    CrossProbeMap, PdkPreset, PdkStack, PhysGeom, PhysRef, PhysicalLayout, chip_aabb_to_world,
    chip_to_world, load_def, load_lef, parse_def_with_stack,
};
use sililand::power::overlay::apply_layout_activity_overlay_clean;
use sililand::power::{apply_layout_activity_overlay, load_report_power, load_saif};
use sililand::scene::{LayerId, Primitive, Scene};
use sililand::sta::{
    ClockDef, ClockDomainSkew, ClockEdge, ClockSink, CtsReport, DelayTriplet, EdgeDir, IoDelay,
    IoDelayKind, MatchKind, OverlaySummary, PathType, SdcConstraints, SdcTarget, SdfCell, SdfData,
    SdfIndex, SdfInterconnect, SdfIoPath, SlackStatus, TimingPath, TimingPoint, TimingReport,
    apply_clocks_to_layout, apply_cts_to_layout, apply_sta_to_layout_clean, apply_timing_to_layout,
    load_sdc, load_sdf, load_timing_with_cts,
};
use sililand::verilog::{ParseOptions, parse_verilog, parse_verilog_str};

/// Escaped dividers, a block beside its own leaf, a bus bit beside its bus, a
/// net sharing a component's name, an internal net sharing no port, and an
/// RTL output port with neither a net of its name nor a DEF pin.
const H1_DEF: &str = r#"VERSION 5.8 ;
DIVIDERCHAR "/" ;
BUSBITCHARS "[]" ;
DESIGN h1 ;
UNITS DISTANCE MICRONS 1000 ;
DIEAREA ( 0 0 ) ( 100000 100000 ) ;
COMPONENTS 8 ;
  - u_dec\/x DFFR_X1 + PLACED ( 10000 10000 ) N ;
  - u_dec BUF_X1 + PLACED ( 20000 10000 ) N ;
  - u_blk BUF_X1 + PLACED ( 30000 10000 ) N ;
  - u_blk/leaf DFFR_X1 + PLACED ( 40000 10000 ) N ;
  - ff1 DFFR_X1 + PLACED ( 50000 10000 ) N ;
  - ff2 DFFR_X1 + PLACED ( 60000 10000 ) N ;
  - buf1 BUF_X1 + PLACED ( 70000 10000 ) N ;
  - dup BUF_X1 + PLACED ( 80000 10000 ) N ;
END COMPONENTS
PINS 2 ;
  - clk + NET clk + DIRECTION INPUT + LAYER met1 ( -500 -500 ) ( 500 500 ) + PLACED ( 0 50000 ) N ;
  - din + NET din_net + DIRECTION INPUT + LAYER met1 ( -500 -500 ) ( 500 500 ) + PLACED ( 0 60000 ) N ;
END PINS
NETS 8 ;
  - clk ( PIN clk ) ( ff1 CK ) ( ff2 CK ) ( buf1 A )
    + ROUTED met1 ( 0 50000 ) ( 70000 * ) ;
  - gclk ( buf1 Y ) ( u_blk/leaf CK ) ( u_dec\/x CK )
    + ROUTED met1 ( 10000 40000 ) ( 70000 * ) ;
  - din_net ( PIN din ) ( u_dec A )
    + ROUTED met1 ( 0 60000 ) ( 20000 * ) ;
  - internal ( ff1 Q ) ( ff2 D )
    + ROUTED met1 ( 50000 30000 ) ( 60000 * ) ;
  - bus[3] ( ff1 D )
    + ROUTED met1 ( 50000 70000 ) ( 60000 * ) ;
  - bus ( ff2 RN )
    + ROUTED met1 ( 50000 80000 ) ( 60000 * ) ;
  - dup ( dup A )
    + ROUTED met1 ( 80000 20000 ) ( 90000 * ) ;
  - dout[0] ( u_blk Y )
    + ROUTED met1 ( 30000 90000 ) ( 100000 * ) ;
END NETS
END DESIGN
"#;

const H1_V: &str = r#"module h1 (clk, din, dout);
  input clk;
  input din;
  output dout;
  wire internal;
  assign dout = din;
endmodule
"#;

type Rtl<'a> = Option<(&'a Design, ModuleId, &'a CrossProbeMap)>;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

/// The H1 layout and its RTL, with the Liberty clock pins.
fn h1() -> (PhysicalLayout, Design) {
    let stack = PdkStack::from_preset(PdkPreset::Sky130);
    let layout = parse_def_with_stack(H1_DEF, "h1", None, &stack).unwrap();
    let lib = Arc::new(load_liberty(&[fixture("synopsys/mini_stdcell.lib")]).unwrap());
    let design = parse_verilog_str(H1_V, "h1.v", Some(lib)).unwrap();
    (layout, design)
}

/// `cell u_blk` or `net bus[3]`.
fn name_of(l: &PhysicalLayout, r: DesignRef) -> String {
    match r {
        DesignRef::PhysicalCell(id) => format!("cell {}", l.component(id).unwrap().inst_name),
        DesignRef::PhysicalNet(id) => format!("net {}", l.net(id).unwrap().net_name),
        r => format!("{r:?}"),
    }
}

/// The components (by placement marker) and nets (by wire outline) that
/// `layer` outlines, sorted.
fn touched(l: &PhysicalLayout, scene: &Scene, layer: LayerId) -> Vec<String> {
    let shapes: Vec<_> = l.cells[l.top_cell]
        .shapes()
        .map(|s| s.into_owned())
        .collect();
    let mut out = Vec::new();
    for it in scene.items.iter().filter(|i| i.layer == layer) {
        match &it.primitive {
            Primitive::Marker { pos, .. } => {
                let at = l
                    .components
                    .iter()
                    .filter(|c| chip_to_world(c.origin_um) == *pos);
                out.extend(at.map(|c| c.inst_name.to_string()));
            }
            Primitive::Rect { min, max, .. } => {
                for s in &shapes {
                    if let (Some(PhysRef::Net(id)), PhysGeom::Rect(b)) = (s.ref_id, &s.geom) {
                        let b = chip_aabb_to_world(*b);
                        if (b.min_x, b.min_y, b.max_x, b.max_y) == (min.x, min.y, max.x, max.y) {
                            out.push(l.net(id).unwrap().net_name.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out.sort();
    out.dedup();
    out
}

fn labels(scene: &Scene, layer: LayerId) -> Vec<String> {
    let items = scene.items.iter().filter(|i| i.layer == layer);
    let mut out: Vec<String> = items
        .filter_map(|i| match &i.primitive {
            Primitive::Label { text, .. } => Some(text.to_string()),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

fn clock(name: &str, t: SdcTarget) -> ClockDef {
    ClockDef {
        name: name.into(),
        period_ns: 10.0,
        waveform: None,
        targets: vec![t],
        line: 0,
    }
}

/// What a lone clock on `t` outlines.
fn clock_on(l: &PhysicalLayout, rtl: Rtl<'_>, t: SdcTarget) -> Vec<String> {
    let sdc = SdcConstraints {
        clocks: vec![clock("c", t)],
        ..SdcConstraints::default()
    };
    let mut scene = l.export_scene(None).unwrap();
    apply_clocks_to_layout(&mut scene, l, rtl, &sdc, true);
    touched(l, &scene, LayerId::CLOCK_TREE)
}

fn report(points: &[&str]) -> TimingReport {
    let point = |p: &&str| TimingPoint {
        point: (*p).into(),
        cell_type: None,
        is_net: false,
        incr_ns: Some(0.1),
        path_ns: None,
        edge: None,
        line: 0,
    };
    TimingReport {
        source: "h1.rpt".into(),
        paths: vec![TimingPath {
            index: 0,
            startpoint: "a".into(),
            endpoint: "b".into(),
            path_group: None,
            path_type: PathType::Max,
            check_kind: "setup".into(),
            launch_clock_points: Vec::new(),
            data_points: points.iter().map(point).collect(),
            data_arrival_ns: 1.0,
            data_required_ns: 0.8,
            slack_ns: -0.2,
            status: SlackStatus::Violated,
            line: 0,
            arrival_line: 0,
            required_line: 0,
            slack_line: 0,
        }],
        ..TimingReport::default()
    }
}

fn ns(v: f64) -> DelayTriplet {
    DelayTriplet {
        min: Some(v),
        typ: Some(v),
        max: Some(v),
    }
}

fn h1_sdf() -> SdfData {
    let cell = |ty: &str, instance: &str, d: f64| SdfCell {
        celltype: ty.into(),
        instance: instance.into(),
        iopaths: vec![SdfIoPath {
            from_pin: "CK".into(),
            from_edge: None,
            to_pin: "Q".into(),
            cond: None,
            rise: ns(d),
            fall: None,
            line: 0,
        }],
    };
    SdfData {
        source: "h1.sdf".into(),
        divider: '/',
        cells: vec![
            cell("DFFR_X1", "ff1", 0.2),
            cell("BUF_X1", "u_blk/inner", 0.1),
            cell("DFFR_X1", "u_dec/x", 0.3),
        ],
        interconnects: vec![SdfInterconnect {
            from_pin: "ff1/Q".into(),
            to_pin: "ff2/D".into(),
            rise: ns(0.04),
            fall: None,
        }],
        ..SdfData::default()
    }
}

fn h1_cts() -> CtsReport {
    let sink = |pin: &str, ns: f64| ClockSink {
        pin: pin.into(),
        min_latency_ns: ns,
        max_latency_ns: ns,
        source_ns: 0.0,
        min_line: 0,
        max_line: 0,
    };
    let edge = |from: &str, to: &str| ClockEdge {
        from: from.into(),
        to: to.into(),
        delay_ns: 0.01,
        line: 0,
    };
    CtsReport {
        path_skews: vec![None],
        domains: vec![ClockDomainSkew {
            clock: "clk".into(),
            path_type: PathType::Max,
            edge: EdgeDir::Rise,
            sinks: vec![
                sink("ff1/CK", 0.1),
                sink("u_blk/inner/CK", 0.2),
                sink("u_dec\\/x/CK", 0.3),
                sink("gone/CK", 0.1),
            ],
            edges: vec![edge("clk", "buf1/A"), edge("buf1/Y", "u_blk/leaf/CK")],
            observed_skew_ns: Some(0.2),
            is_ideal: false,
            line: 0,
        }],
        source_path: None,
    }
}

/// Every SDC target kind, on clocks and I/O delays.
fn h1_sdc() -> SdcConstraints {
    let io = |kind, t: SdcTarget| IoDelay {
        kind,
        clock: "c_net".into(),
        delay_ns: 1.0,
        is_min: false,
        is_max: true,
        targets: vec![t],
        line: 0,
    };
    SdcConstraints {
        clocks: vec![
            clock("c_port", SdcTarget::Port("clk".into())),
            clock("c_bare", SdcTarget::Bare("din[0]".into())),
            clock("c_pin", SdcTarget::Pin("ff1/Q".into())),
            clock("c_net", SdcTarget::Net("gclk".into())),
            clock("c_cell", SdcTarget::Cell("buf1".into())),
            clock("c_bus", SdcTarget::Net("bus[3][2]".into())),
            clock("c_in", SdcTarget::AllInputs),
        ],
        io_delays: vec![
            io(IoDelayKind::Output, SdcTarget::AllOutputs),
            io(IoDelayKind::Input, SdcTarget::Port("din".into())),
        ],
        ..SdcConstraints::default()
    }
}

#[test]
fn report_names_keep_escape_leaf_owner_and_bus_prefix_precedence() {
    let (l, _) = h1();
    let points = [
        "u_dec\\/x/Y",
        "u_dec\\/y/Y",
        "u_blk/leaf/CK",
        "u_blk/inner/Y",
        "dup",
        "bus[3][1]",
        "bus[5]",
        "bus[x]",
    ];
    let mut scene = l.export_scene(None).unwrap();
    let s = apply_timing_to_layout(&mut scene, &l, None, Some(&report(&points)), 0, None, true);
    let got: Vec<_> = (s.resolved.iter())
        .map(|p| (p.design_ref.map(|r| name_of(&l, r)), p.match_kind))
        .collect();
    let at = |name: &str, kind| (Some(name.to_string()), Some(kind));
    let (leaf, owner) = (MatchKind::ExactLeaf, MatchKind::ProjectedOwner);
    assert_eq!(
        got,
        [
            at("cell u_dec\\/x", leaf),
            (None, None),
            at("cell u_blk/leaf", leaf),
            at("cell u_blk", owner),
            at("cell dup", leaf),
            at("net bus[3]", leaf),
            at("net bus", leaf),
            (None, None),
        ]
    );
}

#[test]
fn port_targets_match_real_ports_never_a_same_name_internal_net() {
    let (l, d) = h1();
    let top = d.primary_top().unwrap();
    let x = CrossProbeMap::build(&d, top, &l);
    for rtl in [None, Some((&d, top, &x))] {
        assert!(clock_on(&l, rtl, SdcTarget::Port("internal".into())).is_empty());
        assert!(clock_on(&l, rtl, SdcTarget::Bare("internal".into())).is_empty());
        assert_eq!(
            clock_on(&l, rtl, SdcTarget::Bare("din[0]".into())),
            ["din_net"]
        );
    }
    assert_eq!(clock_on(&l, None, SdcTarget::Port("clk".into())), ["clk"]);
}

#[test]
fn all_inputs_and_outputs_need_rtl_and_fall_back_to_the_cross_probed_net() {
    let (l, d) = h1();
    let top = d.primary_top().unwrap();
    let x = CrossProbeMap::build(&d, top, &l);
    for t in [
        SdcTarget::AllInputs,
        SdcTarget::AllOutputs,
        SdcTarget::Port("dout".into()),
    ] {
        assert!(clock_on(&l, None, t).is_empty());
    }
    let split = Some((&d, top, &x));
    let ins = clock_on(&l, split, SdcTarget::AllInputs);
    assert_eq!(ins, ["clk", "din_net", "ff1", "ff2"]);
    // `dout` has no net of its name and no DEF pin: cross-probing pairs it.
    assert_eq!(clock_on(&l, split, SdcTarget::AllOutputs), ["dout[0]"]);
    assert_eq!(
        clock_on(&l, split, SdcTarget::Port("dout".into())),
        ["dout[0]"]
    );
}

#[test]
fn net_and_pin_clocks_reach_liberty_clocked_cells_and_wired_nets() {
    let (l, d) = h1();
    let top = d.primary_top().unwrap();
    let x = CrossProbeMap::build(&d, top, &l);
    let split = Some((&d, top, &x));
    assert_eq!(clock_on(&l, None, SdcTarget::Net("gclk".into())), ["gclk"]);
    let gclk = clock_on(&l, split, SdcTarget::Net("gclk".into()));
    assert_eq!(gclk, ["gclk", "u_blk/leaf", "u_dec\\/x"]);
    assert_eq!(
        clock_on(&l, None, SdcTarget::Pin("ff1/Q".into())),
        ["ff1", "internal"]
    );
    let escaped = clock_on(&l, None, SdcTarget::Pin("u_dec\\/x/CK".into()));
    assert_eq!(escaped, ["gclk", "u_dec\\/x"]);
    assert_eq!(
        clock_on(&l, None, SdcTarget::Net("bus[3][2]".into())),
        ["bus[3]"]
    );
}

#[test]
fn standalone_sdf_labels_named_cells_and_wired_arcs() {
    let (l, _) = h1();
    let mut scene = l.export_scene(None).unwrap();
    apply_timing_to_layout(&mut scene, &l, None, None, 0, Some(&h1_sdf()), true);
    assert_eq!(
        labels(&scene, LayerId::TIMING_PATH),
        [
            "SDF DFFR_X1 0.20ns",
            "SDF DFFR_X1 0.30ns",
            "SDF wire 0.04ns"
        ]
    );
}

#[test]
fn cts_alone_and_combined_resolve_sinks_once() {
    let (l, d) = h1();
    let top = d.primary_top().unwrap();
    let x = CrossProbeMap::build(&d, top, &l);
    let cts = h1_cts();
    let base = l.export_scene(None).unwrap();
    let mut alone = base.clone();
    let sinks = apply_cts_to_layout(&mut alone, &l, None, Some(&cts), 0, true);
    let got: Vec<_> = (sinks.iter())
        .map(|p| {
            (
                p.raw_point.to_string(),
                p.design_ref.map(|r| name_of(&l, r)),
                p.match_kind,
            )
        })
        .collect();
    let sink =
        |pin: &str, cell: Option<&str>, kind| (pin.to_string(), cell.map(str::to_string), kind);
    assert_eq!(
        got,
        [
            sink("ff1/CK", Some("cell ff1"), Some(MatchKind::ExactLeaf)),
            sink(
                "u_blk/inner/CK",
                Some("cell u_blk"),
                Some(MatchKind::ProjectedOwner)
            ),
            sink(
                "u_dec\\/x/CK",
                Some("cell u_dec\\/x"),
                Some(MatchKind::ExactLeaf)
            ),
            sink("gone/CK", None, None),
        ]
    );
    for rtl in [None, Some((&d, top, &x))] {
        let mut a = base.clone();
        apply_cts_to_layout(&mut a, &l, rtl, Some(&cts), 0, true);
        let mut b = base.clone();
        let s =
            apply_sta_to_layout_clean(&mut b, &l, rtl, None, None, 0, None, Some(&cts), true, true);
        assert_eq!(s, OverlaySummary::default());
        assert!(a == b, "CTS-only combined pass differs");
        let ids: Vec<_> = b.layers.iter().map(|l| l.id).collect();
        assert!(ids.contains(&LayerId::CLOCK_SKEW));
        assert!(!ids.contains(&LayerId::CLOCK_TREE) && !ids.contains(&LayerId::TIMING_PATH));
    }
}

/// The separate clock, timing and CTS overlays against one combined pass,
/// with the SDF index built inside and given.
#[allow(clippy::too_many_arguments)]
fn combined_matches_separate(
    l: &PhysicalLayout,
    base: &Scene,
    rtl: Rtl<'_>,
    sdc: &SdcConstraints,
    rpt: Option<&TimingReport>,
    sdf: &SdfData,
    cts: &CtsReport,
    path: usize,
) {
    let mut a = base.clone();
    apply_clocks_to_layout(&mut a, l, rtl, sdc, true);
    let sa = apply_timing_to_layout(&mut a, l, rtl, rpt, path, Some(sdf), false);
    apply_cts_to_layout(&mut a, l, rtl, Some(cts), path, true);
    let index = SdfIndex::new(sdf);
    for given in [None, Some(&index)] {
        let mut b = base.clone();
        let sb = apply_sta_to_layout_clean(
            &mut b,
            l,
            rtl,
            Some(sdc),
            rpt,
            path,
            Some((sdf, given)),
            Some(cts),
            true,
            false,
        );
        assert_eq!(sa, sb, "summary, path {path}");
        assert!(a == b, "scene, path {path}");
    }
}

#[test]
fn one_combined_pass_draws_what_the_separate_overlays_draw() {
    let (l, d) = h1();
    let top = d.primary_top().unwrap();
    let x = CrossProbeMap::build(&d, top, &l);
    let (sdc, sdf, cts) = (h1_sdc(), h1_sdf(), h1_cts());
    let rpt = report(&[
        "u_dec\\/x/Y",
        "u_blk/inner/Y",
        "bus[3][1]",
        "dup",
        "ff1/Q",
        "nothing",
    ]);
    let base = l.export_scene(None).unwrap();
    for rtl in [None, Some((&d, top, &x))] {
        for path in 0..2 {
            combined_matches_separate(&l, &base, rtl, &sdc, Some(&rpt), &sdf, &cts, path);
        }
        combined_matches_separate(&l, &base, rtl, &sdc, None, &sdf, &cts, 0);
    }

    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    let l = load_def(
        &fixture("layout/alu_sky130.def"),
        Some(&lef),
        PdkPreset::Sky130,
    )
    .unwrap();
    let opts = ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    };
    let d = parse_verilog(&opts).unwrap();
    let top = d.primary_top().unwrap();
    let x = CrossProbeMap::build(&d, top, &l);
    let sdc = load_sdc(&fixture("synopsys/alu.sdc")).unwrap();
    let sdf = load_sdf(&fixture("synopsys/alu.sdf")).unwrap();
    let (rpt, cts) = load_timing_with_cts(&fixture("synopsys/alu_cts_timing.rpt")).unwrap();
    for rtl in [None, Some((&d, top, &x))] {
        let base = match rtl {
            Some((_, _, x)) => l.query_viewport(l.bounds, 8.0, None, Some(x)),
            None => l.export_scene(None).unwrap(),
        };
        for path in 0..=rpt.paths.len() {
            combined_matches_separate(&l, &base, rtl, &sdc, Some(&rpt), &sdf, &cts, path);
        }
    }
}

#[test]
fn power_without_net_toggles_still_paints_cells() {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    let l = load_def(
        &fixture("layout/alu_sky130.def"),
        Some(&lef),
        PdkPreset::Sky130,
    )
    .unwrap();
    let power = load_report_power(&fixture("synopsys/alu_power.rpt")).unwrap();
    let saif = load_saif(&fixture("synopsys/alu.saif")).unwrap();
    assert!(power.net_toggles.is_empty() && !power.cell_power_w.is_empty());
    assert!(!saif.net_toggles.is_empty());
    let base = l.export_scene(None).unwrap();
    for map in [&power, &saif] {
        let mut a = base.clone();
        let n = apply_layout_activity_overlay_clean(&mut a, Some(map), &l, None, None);
        assert!(n > 0, "{:?} painted nothing", map.source);
        let mut b = base.clone();
        assert_eq!(
            apply_layout_activity_overlay(&mut b, Some(map), &l, None, None),
            n
        );
        assert!(a == b);
    }
}
