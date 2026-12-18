//! Phase L2: compact sub-schematics of one timing path or of any instances,
//! ports and bits of a module, and the cluster summary of a large module.

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sililand::ir::{Design, DesignRef, HierarchyPath, InstanceId, ModuleId, NetId, PortId};
use sililand::liberty::parse_liberty_str;
use sililand::phys::parse_spef;
use sililand::scene::{Aabb, LayerId, Point, Primitive, Scene};
use sililand::schematic::cluster::{ClusterKey, cluster_members, cluster_summary_scene};
use sililand::schematic::compact::{
    CompactError, CompactPathOptions, PathStage, layout_subset, layout_timing_path,
    resolve_path_elements,
};
use sililand::sta::{
    EdgeDir, PathType, SlackStatus, TimingPath, TimingPoint, TimingReport,
    apply_timing_to_schematic, parse_timing_with_audit,
};
use sililand::tui::LoadConfig;
use sililand::verilog::{ParseOptions, parse_verilog, parse_verilog_str};
use sililand_core::bit::{BitKey, resolve_net_bit};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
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

fn alu_report() -> TimingReport {
    let text = fs::read_to_string(fixture("synopsys/alu_timing.rpt")).unwrap();
    parse_timing_with_audit(&text, "alu_timing.rpt").unwrap().0
}

/// `src` on the cells of `mini_stdcell.lib`.
fn gates(src: &str) -> Design {
    let lib = fs::read_to_string(fixture("synopsys/mini_stdcell.lib")).unwrap();
    let lib = Arc::new(parse_liberty_str(&lib, "mini_stdcell.lib").unwrap());
    parse_verilog_str(src, "hand.v", Some(lib)).unwrap()
}

/// A path through `rows`, `"name (net)"` marking a net row.
fn path(rows: &[&str]) -> TimingPath {
    let data_points: Vec<TimingPoint> = (rows.iter())
        .map(|r| {
            let net = r.strip_suffix(" (net)");
            TimingPoint {
                point: net.unwrap_or(r).into(),
                cell_type: None,
                is_net: net.is_some(),
                incr_ns: net.is_none().then_some(0.1),
                path_ns: net.is_none().then_some(0.1),
                edge: net.is_none().then_some(EdgeDir::Rise),
                line: 0,
            }
        })
        .collect();
    TimingPath {
        index: 0,
        startpoint: rows[0].into(),
        endpoint: rows[rows.len() - 1].into(),
        path_group: Some("clk".into()),
        path_type: PathType::Max,
        check_kind: "setup".into(),
        launch_clock_points: Vec::new(),
        data_points,
        data_arrival_ns: 1.0,
        data_required_ns: 2.0,
        slack_ns: 1.0,
        status: SlackStatus::Met,
        line: 0,
        arrival_line: 0,
        required_line: 0,
        slack_line: 0,
    }
}

fn top(d: &Design) -> ModuleId {
    d.primary_top().unwrap()
}

fn module(d: &Design, name: &str) -> ModuleId {
    d.modules.iter().find(|m| m.name == name).unwrap().id
}

fn inst(d: &Design, m: ModuleId, name: &str) -> InstanceId {
    let found = d.module(m).instances.iter().find(|i| i.name == name);
    found.unwrap_or_else(|| panic!("no instance {name}")).id
}

fn port(d: &Design, m: ModuleId, name: &str) -> PortId {
    d.module(m).find_port(name).unwrap()
}

fn net(d: &Design, m: ModuleId, name: &str) -> NetId {
    d.module(m).find_net(name).unwrap()
}

fn bit(d: &Design, m: ModuleId, name: &str) -> BitKey {
    resolve_net_bit(d.module(m), name).unwrap()
}

fn here() -> HierarchyPath {
    HierarchyPath(Vec::new())
}

/// The extent of each box drawn for `r` (`None`: the `"+N more"` cards).
fn boxes(s: &Scene, r: Option<DesignRef>) -> Vec<Aabb> {
    (s.items.iter())
        .filter(|it| [LayerId::BLOCKS, LayerId::PORTS].contains(&it.layer))
        .filter(|it| it.design_ref == r && !matches!(it.primitive, Primitive::Marker { .. }))
        .map(|it| it.bounds())
        .collect()
}

fn labels(s: &Scene) -> Vec<&str> {
    (s.items.iter())
        .filter_map(|it| match &it.primitive {
            Primitive::Label { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The wires of net `n`.
fn wires(s: &Scene, m: ModuleId, n: NetId) -> Vec<&[Point]> {
    (s.items.iter())
        .filter(|it| it.design_ref == Some(DesignRef::Net(m, n)))
        .filter_map(|it| match &it.primitive {
            Primitive::Polyline { points, .. } => Some(&points[..]),
            _ => None,
        })
        .collect()
}

/// The instances drawn, by name, sorted.
fn drawn(d: &Design, m: ModuleId, s: &Scene) -> Vec<String> {
    let mut names: Vec<String> = (s.items.iter())
        .filter(|it| it.layer == LayerId::BLOCKS)
        .filter_map(|it| match it.design_ref {
            Some(DesignRef::Instance(_, i)) => Some(d.module(m).instance(i).name.to_string()),
            _ => None,
        })
        .collect();
    names.sort();
    names
}

fn sorted(names: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

const PATH0_SPINE: [&str; 6] = [
    "u_rf/U_REG_0",
    "u_rf/U5",
    "u_alu/u_add/0",
    "u_alu/U_MUX_0",
    "u_alu/U5",
    "u_rf/U3",
];

#[test]
fn a_register_loop_is_one_box_with_a_return_wire_and_an_unwired_clock() {
    let (d, report) = (synth(), alu_report());
    let m = top(&d);
    let p = &report.paths[0];
    let el = resolve_path_elements(&d, m, &here(), p);
    let reg = inst(&d, m, "u_rf/U_REG_0");
    let spine: Vec<PathStage> = PATH0_SPINE
        .map(|n| PathStage::Instance(inst(&d, m, n)))
        .into();
    assert_eq!(el.stages, spine);
    // Every row is kept, the register at both ends.
    assert_eq!(el.visits.len(), p.data_points.len());
    assert_eq!(el.visits[0], Some(DesignRef::Instance(m, reg)));
    assert_eq!(el.visits.last(), el.visits.first());

    let l = layout_timing_path(&d, m, &here(), p, false, CompactPathOptions::default()).unwrap();
    let s = &l.scene;
    assert_eq!(boxes(s, Some(DesignRef::Instance(m, reg))).len(), 1);
    // The spine runs left to right along the top.
    let spine_boxes: Vec<Aabb> = (PATH0_SPINE.iter())
        .map(|n| boxes(s, Some(DesignRef::Instance(m, inst(&d, m, n))))[0])
        .collect();
    assert!(spine_boxes.iter().all(|b| b.min_y == spine_boxes[0].min_y));
    assert!(spine_boxes.windows(2).all(|w| w[0].max_x < w[1].min_x));
    // `n0` runs from the last stage back to the register's D.
    let n0 = wires(s, m, net(&d, m, "u_rf/n0"));
    let (first, last) = (n0[0][0], n0[0][n0[0].len() - 1]);
    assert!(first.x > last.x, "{n0:?}");
    // The clock and the tied reset are labels without wires.
    assert!(wires(s, m, net(&d, m, "clk")).is_empty());
    assert!(labels(s).contains(&"CK") && labels(s).contains(&"RN=1'b1"));

    // The timing overlay finds every row on the compact scene.
    let mut overlaid = l.scene.clone();
    let sum =
        apply_timing_to_schematic(&mut overlaid, &d, m, &here(), Some(&report), 0, None, true);
    assert_eq!((sum.matched_stages, sum.undrawn), (sum.total_stages, 0));
}

#[test]
fn paths_without_net_rows_resolve_the_same_stages_and_bits() {
    let (d, mut report) = (synth(), alu_report());
    let m = top(&d);
    for p in &mut report.paths {
        let full = resolve_path_elements(&d, m, &here(), p);
        p.data_points.retain(|r| !r.is_net);
        let bare = resolve_path_elements(&d, m, &here(), p);
        assert_eq!(
            (&bare.stages, &bare.bits),
            (&full.stages, &full.bits),
            "{}",
            p.startpoint
        );
    }
}

#[test]
fn side_loads_are_capped_per_bit_with_a_more_card() {
    let (d, report) = (synth(), alu_report());
    let m = top(&d);
    let p = &report.paths[0];
    let side = [
        "u_alu/U0", "u_alu/U2", "u_alu/U3", "u_rf/U4", "u_alu/U6", "U_OBUF_0", "u_rf/U6",
    ];
    let opts = CompactPathOptions::default();
    let all = layout_timing_path(&d, m, &here(), p, false, opts).unwrap();
    // Only cells reading bit 0 of `op_a` and `alu_result`, not the rest of either bus.
    assert_eq!(
        drawn(&d, m, &all.scene),
        sorted(&[&PATH0_SPINE[..], &side].concat())
    );
    assert_eq!((all.meta.nodes, all.meta.omitted_loads), (13, 0));
    assert!(boxes(&all.scene, None).is_empty());

    let two = CompactPathOptions {
        max_side_loads_per_net: 2,
        ..opts
    };
    let capped = layout_timing_path(&d, m, &here(), p, false, two).unwrap();
    let kept = ["u_alu/U0", "u_alu/U2", "u_rf/U4", "u_alu/U6", "u_rf/U6"];
    assert_eq!(
        drawn(&d, m, &capped.scene),
        sorted(&[&PATH0_SPINE[..], &kept].concat())
    );
    assert_eq!((capped.meta.nodes, capped.meta.omitted_loads), (13, 2));
    assert_eq!(boxes(&capped.scene, None).len(), 2);
    let more = labels(&capped.scene)
        .into_iter()
        .filter(|t| *t == "+1 more")
        .count();
    assert_eq!(more, 2);

    let none = CompactPathOptions {
        show_side_loads: false,
        ..opts
    };
    let bare = layout_timing_path(&d, m, &here(), p, false, none).unwrap();
    assert_eq!(drawn(&d, m, &bare.scene), sorted(&PATH0_SPINE));
}

#[test]
fn a_bus_bit_path_keeps_only_its_bits() {
    let (d, report) = (synth(), alu_report());
    let m = top(&d);
    let p = &report.paths[1];
    let el = resolve_path_elements(&d, m, &here(), p);
    let instr = net(&d, m, "instr");
    assert_eq!(
        el.stages.first(),
        Some(&PathStage::Port(port(&d, m, "instr")))
    );
    assert_eq!(
        el.stages.last(),
        Some(&PathStage::Port(port(&d, m, "result_out")))
    );
    let on_instr: Vec<&BitKey> = el.bits.iter().filter(|b| b.net() == instr).collect();
    assert_eq!(on_instr, [&BitKey::Bits(instr, 28, 28)]);
    let l = layout_timing_path(&d, m, &here(), p, false, CompactPathOptions::default()).unwrap();
    let names = labels(&l.scene);
    assert!(
        names.contains(&"instr [28]") && names.contains(&"result_out [0]"),
        "{names:?}"
    );
    let mut overlaid = l.scene.clone();
    let sum =
        apply_timing_to_schematic(&mut overlaid, &d, m, &here(), Some(&report), 1, None, true);
    assert_eq!((sum.matched_stages, sum.undrawn), (sum.total_stages, 0));

    // One bit of a bus as a subset: `op_a[0]` alone, its only end a stub.
    let add = inst(&d, m, "u_alu/u_add/0");
    let op_a0 = bit(&d, m, "op_a[0]");
    let sub = layout_subset(&d, m, &[add], &[], &[op_a0], false, "op_a[0]").unwrap();
    assert_eq!(sub.scene.title, "op_a[0]");
    assert_eq!(sub.meta.nodes, 1);
    let stub = wires(&sub.scene, m, op_a0.net());
    assert_eq!(stub.len(), 1);
    assert!(labels(&sub.scene).contains(&"op_a[0]"));
    assert!(wires(&sub.scene, m, net(&d, m, "op_b")).is_empty());
}

#[test]
fn assign_chains_bridge_two_cells() {
    let d = gates(
        "module chain (input a, output y);
           wire n1, n2, n3;
           INV_X1 u0 (.A(a), .Y(n1));
           assign n2 = n1;
           assign n3 = n2;
           INV_X1 u1 (.A(n3), .Y(y));
         endmodule",
    );
    let m = top(&d);
    let p = path(&["a", "u0/A", "u0/Y", "u1/A", "u1/Y", "y"]);
    let el = resolve_path_elements(&d, m, &here(), &p);
    let want = vec![
        PathStage::Port(port(&d, m, "a")),
        PathStage::Instance(inst(&d, m, "u0")),
        PathStage::Assign(0),
        PathStage::Assign(1),
        PathStage::Instance(inst(&d, m, "u1")),
        PathStage::Port(port(&d, m, "y")),
    ];
    assert_eq!(el.stages, want);
    let nets: Vec<NetId> = ["a", "y", "n1", "n2", "n3"].map(|n| net(&d, m, n)).into();
    let mut whole: Vec<BitKey> = nets.into_iter().map(BitKey::Whole).collect();
    whole.sort_by_key(|k| k.net());
    assert_eq!(el.bits, whole);
    let l = layout_timing_path(&d, m, &here(), &p, false, CompactPathOptions::default()).unwrap();
    for n in ["n1", "n2", "n3"] {
        assert!(!wires(&l.scene, m, net(&d, m, n)).is_empty(), "{n}");
    }
}

#[test]
fn a_multi_lhs_assign_bridges_only_the_bits_on_the_path() {
    let d = gates(
        "module split (input [1:0] a, output [1:0] y);
           wire hi, lo;
           assign {hi, lo} = a;
           INV_X1 u0 (.A(lo), .Y(y[0]));
           INV_X1 u1 (.A(hi), .Y(y[1]));
         endmodule",
    );
    let m = top(&d);
    let p = path(&["a[0]", "u0/A", "u0/Y", "y[0]"]);
    let el = resolve_path_elements(&d, m, &here(), &p);
    let want = vec![
        PathStage::Port(port(&d, m, "a")),
        PathStage::Assign(0),
        PathStage::Instance(inst(&d, m, "u0")),
        PathStage::Port(port(&d, m, "y")),
    ];
    assert_eq!(el.stages, want);
    let (a, y, hi, lo) = (
        net(&d, m, "a"),
        net(&d, m, "y"),
        net(&d, m, "hi"),
        net(&d, m, "lo"),
    );
    let mut bits = vec![
        BitKey::Bits(a, 0, 0),
        BitKey::Bits(y, 0, 0),
        BitKey::Whole(lo),
    ];
    bits.sort_by_key(|k| k.net());
    assert_eq!(el.bits, bits);
    let l = layout_timing_path(&d, m, &here(), &p, false, CompactPathOptions::default()).unwrap();
    let names = labels(&l.scene);
    assert!(
        !names.contains(&"hi") && wires(&l.scene, m, hi).is_empty(),
        "{names:?}"
    );
    assert!(
        names.contains(&"a [0]") && names.contains(&"y [0]"),
        "{names:?}"
    );
    assert_eq!(drawn(&d, m, &l.scene), ["u0"]);
}

const CORE: &str = "module core (input a, input clk, output y);
       wire n1;
       INV_X1 u1 (.A(a), .Y(n1));
       DFFR_X1 r (.D(n1), .CK(clk), .RN(1'b1), .Q(y));
     endmodule
     module top (input in, input clk, output out);
       wire w;
       BUF_X1 b0 (.A(in), .Y(w));
       core u_core (.a(w), .clk(clk), .y(out));
     endmodule";

#[test]
fn a_submodule_path_crosses_its_boundary_ports() {
    let d = gates(CORE);
    let (t, core) = (module(&d, "top"), module(&d, "core"));
    let u_core = inst(&d, t, "u_core");
    let at_core = HierarchyPath(vec![u_core]);
    let into = path(&[
        "in",
        "b0/A",
        "b0/Y",
        "w (net)",
        "u_core/u1/A",
        "u_core/u1/Y",
        "u_core/n1 (net)",
        "u_core/r/D",
    ]);
    let out_of = path(&["u_core/r/CK", "u_core/r/Q", "u_core/y (net)", "out"]);

    let top_in = resolve_path_elements(&d, t, &here(), &into);
    let want = [
        PathStage::Port(port(&d, t, "in")),
        PathStage::Instance(inst(&d, t, "b0")),
        PathStage::Instance(u_core),
    ];
    assert_eq!(top_in.stages, want);
    let top_out = resolve_path_elements(&d, t, &here(), &out_of);
    assert_eq!(
        top_out.stages,
        [
            PathStage::Instance(u_core),
            PathStage::Port(port(&d, t, "out"))
        ]
    );

    let core_in = resolve_path_elements(&d, core, &at_core, &into);
    let want = [
        PathStage::Port(port(&d, core, "a")),
        PathStage::Instance(inst(&d, core, "u1")),
        PathStage::Instance(inst(&d, core, "r")),
    ];
    assert_eq!(core_in.stages, want);
    let core_out = resolve_path_elements(&d, core, &at_core, &out_of);
    let want = [
        PathStage::Instance(inst(&d, core, "r")),
        PathStage::Port(port(&d, core, "y")),
    ];
    assert_eq!(core_out.stages, want);

    let l = layout_timing_path(
        &d,
        core,
        &at_core,
        &into,
        false,
        CompactPathOptions::default(),
    )
    .unwrap();
    let a = boxes(&l.scene, Some(DesignRef::Port(core, port(&d, core, "a"))));
    let u1 = boxes(
        &l.scene,
        Some(DesignRef::Instance(core, inst(&d, core, "u1"))),
    );
    assert!(a[0].max_x < u1[0].min_x);
    assert!(!wires(&l.scene, core, net(&d, core, "a")).is_empty());
}

#[test]
fn loads_after_the_last_stage_share_the_output_port_column() {
    let d = gates(
        "module last (input a, output y, output z);
           wire n1;
           INV_X1 u0 (.A(a), .Y(n1));
           INV_X1 u1 (.A(n1), .Y(y));
           BUF_X1 s (.A(y), .Y(z));
         endmodule",
    );
    let m = top(&d);
    let p = path(&["a", "u0/A", "u0/Y", "u1/A", "u1/Y", "y"]);
    let l = layout_timing_path(&d, m, &here(), &p, false, CompactPathOptions::default()).unwrap();
    let at = |r| boxes(&l.scene, Some(r))[0];
    let u1 = at(DesignRef::Instance(m, inst(&d, m, "u1")));
    let s = at(DesignRef::Instance(m, inst(&d, m, "s")));
    let y = at(DesignRef::Port(m, port(&d, m, "y")));
    // Column K + 1 holds the output port and the load on the last stage.
    assert!(s.min_x > u1.max_x && y.min_x > u1.max_x);
    assert!(s.min_x <= y.max_x && y.min_x <= s.max_x, "{s:?} {y:?}");
    assert!(s.min_y > y.min_y);
    assert!(wires(&l.scene, m, net(&d, m, "z")).is_empty());
    assert_eq!(l.meta.nodes, 5);
}

#[test]
fn a_cell_reading_two_path_nets_is_one_side_load() {
    let d = gates(
        "module merge (input a, output y);
           wire n1, n2, n3;
           INV_X1 u0 (.A(a), .Y(n1));
           INV_X1 u1 (.A(n1), .Y(n2));
           AND2_X1 x (.A(n1), .B(n2), .Y(n3));
           INV_X1 u2 (.A(n2), .Y(y));
         endmodule",
    );
    let m = top(&d);
    let p = path(&["a", "u0/A", "u0/Y", "u1/A", "u1/Y", "u2/A", "u2/Y", "y"]);
    let l = layout_timing_path(&d, m, &here(), &p, false, CompactPathOptions::default()).unwrap();
    let x = DesignRef::Instance(m, inst(&d, m, "x"));
    assert_eq!(boxes(&l.scene, Some(x)).len(), 1);
    assert_eq!(l.meta.nodes, 6);
    for n in ["n1", "n2"] {
        assert!(wires(&l.scene, m, net(&d, m, n)).len() >= 2, "{n}");
    }
}

#[test]
fn a_subset_numbers_its_nets_locally_and_draws_the_real_ones() {
    let mut src = String::from("module deep (input a, output y);\n");
    let n = 3000;
    for i in 0..=n {
        writeln!(src, "  wire w{i};").unwrap();
    }
    src.push_str("  assign w0 = a;\n  assign y = w3000;\n");
    for i in 0..n {
        writeln!(src, "  INV_X1 g{i} (.A(w{i}), .Y(w{}));", i + 1).unwrap();
    }
    src.push_str("endmodule\n");
    let d = gates(&src);
    let m = top(&d);
    let cells = [inst(&d, m, "g2998"), inst(&d, m, "g2999")];
    let bits = ["w2998", "w2999", "w3000", "y"].map(|w| BitKey::Whole(net(&d, m, w)));
    let l = layout_subset(&d, m, &cells, &[port(&d, m, "y")], &bits, false, "tail").unwrap();
    // Two cells, the port and the assign reading `w3000`.
    assert_eq!(l.meta.nodes, 4);
    let w2999 = net(&d, m, "w2999");
    assert!(w2999.0 > 2000);
    assert!(!wires(&l.scene, m, w2999).is_empty());
    for item in &l.scene.items {
        if let Some(DesignRef::Net(_, id)) = item.design_ref {
            assert!(bits.iter().any(|b| b.net() == id));
        }
    }
}

/// `top` with `n` instances of a one-port module, all on `clk`.
fn fanout(n: usize) -> Design {
    let mut src = String::from("module leaf (input wire a);\nendmodule\n");
    src.push_str("module top (input wire clk);\n");
    for i in 0..n {
        writeln!(src, "  leaf u{i} (.a(clk));").unwrap();
    }
    src.push_str("endmodule\n");
    parse_verilog_str(&src, "fanout.v", None).unwrap()
}

#[test]
fn a_module_past_the_node_limit_still_draws_a_path_and_a_subset() {
    let d = fanout(50_001);
    let m = top(&d);
    let last = inst(&d, m, "u50000");
    let p = path(&["clk", "u50000/a"]);
    let l = layout_timing_path(&d, m, &here(), &p, false, CompactPathOptions::default()).unwrap();
    assert_eq!((l.meta.nodes, l.meta.omitted_loads), (6, 49_997));
    assert!(labels(&l.scene).contains(&"+49997 more"));
    assert_eq!(drawn(&d, m, &l.scene), ["u0", "u1", "u2", "u50000"]);
    assert_eq!(boxes(&l.scene, Some(DesignRef::Instance(m, last))).len(), 1);

    let clk = BitKey::Whole(net(&d, m, "clk"));
    let (u0, clk_port) = (inst(&d, m, "u0"), port(&d, m, "clk"));
    let two = layout_subset(&d, m, &[u0, last], &[clk_port], &[clk], false, "two").unwrap();
    assert_eq!(two.meta.nodes, 3);
    assert!(!wires(&two.scene, m, clk.net()).is_empty());

    let every: Vec<InstanceId> = d.module(m).instances.iter().map(|i| i.id).collect();
    let err = layout_subset(&d, m, &every, &[], &[clk], false, "all").unwrap_err();
    assert_eq!(
        err,
        CompactError::TooLarge {
            nodes: 50_001,
            limit: 50_000
        }
    );
    assert_eq!(
        layout_subset(&d, m, &[], &[], &[clk], false, "none").unwrap_err(),
        CompactError::Empty
    );
    let nowhere = path(&["no_such/A", "nothing (net)"]);
    let err = layout_timing_path(
        &d,
        m,
        &here(),
        &nowhere,
        false,
        CompactPathOptions::default(),
    );
    assert_eq!(err.unwrap_err(), CompactError::Empty);
}

#[test]
fn an_rtl_submodule_path_runs_through_its_assign() {
    let d = parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    })
    .unwrap();
    let t = top(&d);
    let u_alu = inst(&d, t, "u_alu");
    let alu = d.module(t).instance(u_alu).module_id;
    let p = path(&["u_alu/a[0]", "u_alu/y[0]"]);
    let at_alu = HierarchyPath(vec![u_alu]);
    let el = resolve_path_elements(&d, alu, &at_alu, &p);
    let [PathStage::Port(a), PathStage::Assign(_), PathStage::Port(y)] = el.stages[..] else {
        panic!("{:?}", el.stages);
    };
    assert_eq!((a, y), (port(&d, alu, "a"), port(&d, alu, "y")));
    let l = layout_timing_path(&d, alu, &at_alu, &p, false, CompactPathOptions::default()).unwrap();
    assert_eq!(l.meta.nodes, 3);
    let names = labels(&l.scene);
    assert!(
        names.contains(&"a [0]") && names.contains(&"y [0]"),
        "{names:?}"
    );
}

/// `top` with one chain of inverters through each group of `(prefix, n)`
/// cells, named `prefix/u0` ... in order.
fn chain(groups: &[(&str, usize)]) -> Design {
    let total: usize = groups.iter().map(|g| g.1).sum();
    let mut src = String::from("module top (input a, output y);\n");
    for i in 0..=total {
        writeln!(src, "  wire w{i};").unwrap();
    }
    writeln!(src, "  assign w0 = a;\n  assign y = w{total};").unwrap();
    let mut k = 0;
    for &(g, n) in groups {
        for i in 0..n {
            writeln!(src, "  INV_X1 \\{g}/u{i} (.A(w{k}), .Y(w{}));", k + 1).unwrap();
            k += 1;
        }
    }
    src.push_str("endmodule\n");
    gates(&src)
}

/// The cards' keys and the bundle counts drawn.
fn summary(d: &Design, groups: Option<&[InstanceId]>) -> (Vec<ClusterKey>, Vec<String>, usize) {
    let s = cluster_summary_scene(d, top(d), &here(), groups, 0, None, None);
    let counts = (s.scene.items.iter())
        .filter(|it| it.layer == LayerId::LABELS)
        .filter_map(|it| match &it.primitive {
            Primitive::Label { text, .. } if text.parse::<u32>().is_ok() => Some(text.to_string()),
            _ => None,
        })
        .collect();
    for c in &s.cards {
        let members = cluster_members(d, top(d), groups, 0, &c.key);
        assert_eq!(members.len(), c.cell_count, "{:?}", c.key);
        assert_eq!(
            boxes(&s.scene, None)
                .iter()
                .filter(|b| **b == c.bounds)
                .count(),
            1
        );
    }
    (
        s.cards.into_iter().map(|c| c.key).collect(),
        counts,
        s.depth,
    )
}

fn prefix(p: &str) -> ClusterKey {
    ClusterKey::Prefix(p.into())
}

#[test]
fn two_and_three_prefixes_are_cards_with_their_bundles() {
    let d = chain(&[("g0", 3), ("g1", 2)]);
    let (keys, counts, depth) = summary(&d, None);
    assert_eq!(
        (keys, counts, depth),
        (vec![prefix("g0"), prefix("g1")], vec!["1".into()], 0)
    );

    // Three prefixes, largest first, a tie broken by name.
    let d = chain(&[("c", 2), ("b", 4), ("a", 2)]);
    let (keys, counts, _) = summary(&d, None);
    assert_eq!(keys, [prefix("b"), prefix("a"), prefix("c")]);
    assert_eq!(counts, ["1"; 2]);
    // An empty subset draws no card.
    let none = cluster_summary_scene(&d, top(&d), &here(), Some(&[]), 0, None, None);
    assert!(none.cards.is_empty());
}

#[test]
fn past_twenty_four_clusters_the_rest_share_an_other_card() {
    // One cell per group, named from `g24` down, so names break the ties.
    let names: Vec<String> = (0..25).rev().map(|i| format!("g{i:02}")).collect();
    let groups: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 1)).collect();

    let d = chain(&groups[1..]);
    let (keys, _, _) = summary(&d, None);
    assert_eq!(keys.len(), 24);
    assert!(keys.iter().all(|k| matches!(k, ClusterKey::Prefix(_))));

    let d = chain(&groups);
    let (keys, counts, _) = summary(&d, None);
    let first: Vec<ClusterKey> = (0..23).map(|i| prefix(&format!("g{i:02}"))).collect();
    let other = ClusterKey::Other(vec![prefix("g23"), prefix("g24")]);
    assert_eq!(keys, [first, vec![other.clone()]].concat());
    // The chain runs g24 -> g23 -> ... -> g00: one bundle per step, the
    // first inside `(other)`.
    assert_eq!(counts.len(), 23);

    // `(other)` opens on exactly its members.
    let members = cluster_members(&d, top(&d), None, 0, &other);
    let names: Vec<&str> = members
        .iter()
        .map(|&i| d.module(top(&d)).instance(i).name.as_str())
        .collect();
    assert_eq!(names, ["g24/u0", "g23/u0"]);
    let (inner, counts, _) = summary(&d, Some(&members));
    assert_eq!(
        (inner, counts),
        (vec![prefix("g23"), prefix("g24")], vec!["1".into()])
    );
}

#[test]
fn a_wrapper_is_skipped_and_a_dominant_prefix_split_keeping_its_siblings() {
    let d = chain(&[("chip/core/alu", 10), ("chip/core/rf", 8), ("chip/io", 2)]);
    let (keys, _, depth) = summary(&d, None);
    assert_eq!(depth, 1);
    assert_eq!(
        keys,
        [
            prefix("chip/core/alu"),
            prefix("chip/core/rf"),
            prefix("chip/io")
        ]
    );
    let m = top(&d);
    let alu = cluster_members(&d, m, None, 0, &prefix("chip/core/alu"));
    assert_eq!(alu.len(), 10);
    // Opened again one level down, the split prefix stays split.
    let core: Vec<InstanceId> = [
        alu,
        cluster_members(&d, m, None, 0, &prefix("chip/core/rf")),
    ]
    .concat();
    let s = cluster_summary_scene(&d, m, &here(), Some(&core), 2, None, None);
    let keys: Vec<ClusterKey> = s.cards.into_iter().map(|c| c.key).collect();
    assert_eq!(
        (keys, s.depth),
        (vec![prefix("chip/core/alu"), prefix("chip/core/rf")], 2)
    );
}

#[test]
fn submodule_instances_are_real_cards() {
    let d = parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    })
    .unwrap();
    let t = top(&d);
    let s = cluster_summary_scene(&d, t, &here(), None, 0, None, None);
    assert_eq!(s.cards.len(), 3);
    for c in &s.cards {
        let ClusterKey::Instance(i) = c.key else {
            panic!("{:?}", c.key);
        };
        let child = d.module(d.module(t).instance(i).module_id);
        assert_eq!(c.cell_count, child.instances.len() + child.assigns.len());
        assert_eq!(boxes(&s.scene, Some(DesignRef::Instance(t, i))), [c.bounds]);
    }
}

#[test]
fn clock_and_reset_nets_make_no_bundles() {
    let d = gates(
        "module top (input d, input clk, output q);
           wire gclk, n1, rst;
           BUF_X1 \\g0/cb (.A(clk), .Y(gclk));
           BUF_X1 \\g0/rb (.A(d), .Y(rst));
           DFFR_X1 \\g0/r (.D(d), .CK(gclk), .RN(rst), .Q(n1));
           DFFR_X1 \\g1/r (.D(n1), .CK(gclk), .RN(rst), .Q(q));
         endmodule",
    );
    let s = cluster_summary_scene(&d, top(&d), &here(), None, 0, None, None);
    let seq: Vec<usize> = s.cards.iter().map(|c| c.seq_count).collect();
    assert_eq!(seq, [1, 1]);
    // Only `n1`: `gclk` and `rst` reach `g1` on clock and reset pins.
    let edges = (s.scene.items.iter())
        .filter(|it| it.layer == LayerId::BUSES)
        .count();
    assert_eq!(edges, 1);
    assert!(labels(&s.scene).contains(&"1"));
}

const RC_SPEF: &str = "*SPEF \"IEEE 1481-1998\"
*DESIGN \"alu_top\"
*DIVIDER /
*DELIMITER :
*BUS_DELIMITER []
*T_UNIT 1 PS
*C_UNIT 1 FF
*R_UNIT 1 OHM
*L_UNIT 1 HENRY

*D_NET op_a[0] 200
*CAP
1 op_a[0]:1 200
*RES
1 op_a[0]:1 op_a[0]:2 300
*END

*D_NET u_alu/n1 100
*CAP
1 u_alu/n1:1 100
*RES
1 u_alu/n1:1 u_alu/n1:2 200
*END

*D_NET u_rf/regs[0][0] 40
*CAP
1 u_rf/regs[0][0]:1 40
*RES
1 u_rf/regs[0][0]:1 u_rf/regs[0][0]:2 100
*END

*D_NET u_alu/sum[0] 10
*CAP
1 u_alu/sum[0]:1 10
*RES
1 u_alu/sum[0]:1 u_alu/sum[0]:2 100
*END

*D_NET u_dec/n9 5
*CAP
1 u_dec/n9:1 5
*END
";

#[test]
fn cards_show_the_worst_path_and_the_hottest_net_under_them() {
    let (d, report) = (synth(), alu_report());
    let spef = parse_spef(RC_SPEF.as_bytes()).unwrap();
    let m = top(&d);
    let s = cluster_summary_scene(&d, m, &here(), None, 0, Some(&report), Some(&spef));
    let badge = |k: ClusterKey| {
        let c = s.cards.iter().find(|c| c.key == k).unwrap();
        (
            c.cell_count,
            c.seq_count,
            c.worst_slack_ns,
            c.worst_path_rank,
            c.hottest_rc_ps,
        )
    };
    // Path 0 (-0.42 ns) runs through `u_rf` and `u_alu`, path 1 (1.15 ns)
    // through `u_dec` and the output buffer.
    assert_eq!(
        badge(prefix("u_alu")),
        (11, 0, Some(-0.42), Some(0), Some(10.0))
    );
    assert_eq!(
        badge(prefix("u_rf")),
        (9, 2, Some(-0.42), Some(0), Some(2.0))
    );
    assert_eq!(badge(prefix("u_dec")), (6, 0, Some(1.15), Some(1), None));
    let buf = ClusterKey::CellType("BUF_X1".into());
    assert_eq!(badge(buf), (1, 0, Some(1.15), Some(1), None));
    let names = labels(&s.scene);
    assert!(
        names.contains(&"slack -0.420 ns #1") && names.contains(&"RC 10.0 ps"),
        "{names:?}"
    );
    // Without sidecars the cards carry no badges.
    let bare = cluster_summary_scene(&d, m, &here(), None, 0, None, None);
    assert!(
        bare.cards
            .iter()
            .all(|c| c.worst_slack_ns.is_none() && c.hottest_rc_ps.is_none())
    );
}
