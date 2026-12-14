//! Fanin / Fanout logic cones (`B` / `F`) and their `LayerId::LOGIC_CONE` overlay on
//! the Synopsys gate-level ALU, the hierarchical RTL ALU and Yosys netlists.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sililand::ir::{Design, DesignRef, InstanceId, ModuleId, NetId, PortId};
use sililand::liberty::load_liberty;
use sililand::scene::{Aabb, Anchor, LayerId, Point, Primitive, Rgba, Scene};
use sililand::schematic::{
    ConeDir, ConeResult, apply_cone_overlay, compute_cone, layout_module, layout_module_with_pg,
    strip_cone_overlay,
};
use sililand::verilog::{ParseOptions, parse_verilog, parse_verilog_with_lib};
use sililand::yosys::parse_yosys_json;

const FANIN: Rgba = Rgba::rgb(77, 208, 255);
const FANOUT: Rgba = Rgba::rgb(255, 170, 51);
const BOTH: Rgba = Rgba::rgb(208, 112, 255);
const SEQ_STOP: Rgba = Rgba::rgb(255, 96, 168);

const R0: &str = "u_rf/U_REG_0";
const R1: &str = "u_rf/U_REG_1";

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

/// `alu_syn.vg` linked to `mini_stdcell.lib`, and its top `alu_top`.
fn alu_syn() -> (Design, ModuleId) {
    let lib = load_liberty(&[fixture("synopsys/mini_stdcell.lib")]).unwrap();
    let opts = ParseOptions {
        paths: vec![fixture("synopsys/alu_syn.vg")],
        ..ParseOptions::default()
    };
    let design = parse_verilog_with_lib(&opts, Some(Arc::new(lib))).unwrap();
    let top = design.find_module("alu_top").unwrap();
    (design, top)
}

fn yosys(rel: &str, module: &str) -> (Design, ModuleId) {
    let design = parse_yosys_json(&fixture(rel), None).unwrap();
    let id = design.find_module(module).unwrap();
    (design, id)
}

fn inst(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    let module = d.module(m);
    let i = module.instances.iter().find(|i| i.name == name);
    DesignRef::Instance(m, i.unwrap_or_else(|| panic!("no instance {name}")).id)
}

fn port(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Port(m, d.module(m).find_port(name).unwrap())
}

fn net(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Net(m, d.module(m).find_net(name).unwrap())
}

fn inst_id(d: &Design, m: ModuleId, name: &str) -> InstanceId {
    match inst(d, m, name) {
        DesignRef::Instance(_, id) => id,
        _ => unreachable!(),
    }
}

fn net_id(d: &Design, m: ModuleId, name: &str) -> NetId {
    d.module(m).find_net(name).unwrap()
}

fn cone(d: &Design, m: ModuleId, seed: DesignRef, dir: ConeDir) -> ConeResult {
    compute_cone(d, m, seed, dir, false)
}

fn insts(d: &Design, m: ModuleId, ids: &HashSet<InstanceId>) -> BTreeSet<String> {
    let module = d.module(m);
    ids.iter()
        .map(|&id| module.instance(id).name.to_string())
        .collect()
}

fn nets(d: &Design, m: ModuleId, ids: &HashSet<NetId>) -> BTreeSet<String> {
    let module = d.module(m);
    ids.iter()
        .map(|&id| module.net(id).name.to_string())
        .collect()
}

fn ports(d: &Design, m: ModuleId, ids: &HashSet<PortId>) -> BTreeSet<String> {
    let module = d.module(m);
    ids.iter()
        .map(|&id| module.port(id).name.to_string())
        .collect()
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

/// The `u_alu/` cells of `ids`.
fn alu_cells(d: &Design, m: ModuleId, ids: &HashSet<InstanceId>) -> BTreeSet<String> {
    let mut all = insts(d, m, ids);
    all.retain(|n| n.starts_with("u_alu/"));
    all
}

fn assert_no_fanout(c: &ConeResult) {
    assert!(c.fanout_instances.is_empty() && c.fanout_nets.is_empty());
    assert!(c.fanout_ports.is_empty() && c.fanout_seq_stops.is_empty());
    assert_eq!(c.fanout_depth, 0);
}

fn assert_no_fanin(c: &ConeResult) {
    assert!(c.fanin_instances.is_empty() && c.fanin_nets.is_empty());
    assert!(c.fanin_ports.is_empty() && c.fanin_seq_stops.is_empty());
    assert_eq!(c.fanin_depth, 0);
}

// ---- alu_syn.vg + mini_stdcell.lib ----

#[test]
fn zero_flag_fanin_stops_at_both_registers() {
    let (d, m) = alu_syn();
    let c = cone(&d, m, port(&d, m, "zero_flag"), ConeDir::Fanin);
    assert_eq!(
        (c.fanin_instances.len(), c.fanin_nets.len(), c.fanin_depth),
        (19, 19, 7)
    );
    assert_eq!(
        insts(&d, m, &c.fanin_instances),
        set(&[
            "u_alu/U0",
            "u_alu/U1",
            "u_alu/U2",
            "u_alu/U3",
            "u_alu/U4",
            "u_alu/U5",
            "u_alu/U6",
            "u_alu/U7",
            "u_alu/U_MUX_0",
            "u_alu/U_MUX_1",
            "u_alu/u_add/0",
            "u_rf/U5",
            "u_rf/U6",
            R0,
            R1,
            "u_dec/U0",
            "u_dec/U1",
            "u_dec/U2",
            "u_dec/U3",
        ])
    );
    assert_eq!(insts(&d, m, &c.fanin_seq_stops), set(&[R0, R1]));
    assert_eq!(ports(&d, m, &c.fanin_ports), set(&["instr"]));
    assert!(!c.fanin_nets.contains(&net_id(&d, m, "clk")));
    assert!(!c.fanin_instances.contains(&inst_id(&d, m, "U_OBUF_0")));
    assert_no_fanout(&c);
}

#[test]
fn clk_fanout_ends_at_the_clock_pins() {
    let (d, m) = alu_syn();
    let c = cone(&d, m, port(&d, m, "clk"), ConeDir::Fanout);
    assert_eq!(
        (
            c.fanout_instances.len(),
            c.fanout_nets.len(),
            c.fanout_depth
        ),
        (2, 1, 0)
    );
    assert_eq!(insts(&d, m, &c.fanout_seq_stops), set(&[R0, R1]));
    assert_eq!(c.fanout_instances, c.fanout_seq_stops);
    assert_eq!(nets(&d, m, &c.fanout_nets), set(&["clk"]));
    assert!(c.fanout_ports.is_empty());
    assert_no_fanin(&c);
}

#[test]
fn register_fanin_reaches_itself_through_feedback() {
    let (d, m) = alu_syn();
    let alu9 = set(&[
        "u_alu/U0",
        "u_alu/U1",
        "u_alu/U2",
        "u_alu/U3",
        "u_alu/U4",
        "u_alu/U5",
        "u_alu/U_MUX_0",
        "u_alu/U_MUX_1",
        "u_alu/u_add/0",
    ]);

    let c = cone(&d, m, inst(&d, m, R0), ConeDir::Fanin);
    assert_eq!(
        (c.fanin_instances.len(), c.fanin_nets.len(), c.fanin_depth),
        (22, 22, 6)
    );
    assert_eq!(alu_cells(&d, m, &c.fanin_instances), alu9);
    let mut rf = insts(&d, m, &c.fanin_instances);
    rf.retain(|n| n.starts_with("u_rf/"));
    assert_eq!(
        rf,
        set(&[
            "u_rf/U0", "u_rf/U1", "u_rf/U3", "u_rf/U5", "u_rf/U6", R0, R1
        ])
    );
    assert_eq!(insts(&d, m, &c.fanin_seq_stops), set(&[R0, R1]));
    assert_eq!(ports(&d, m, &c.fanin_ports), set(&["instr"]));
    // D only: CK is a clock and RN a constant.
    assert!(!c.fanin_nets.contains(&net_id(&d, m, "clk")));
    assert_no_fanout(&c);

    let c = cone(&d, m, inst(&d, m, R1), ConeDir::Fanin);
    assert_eq!(
        (c.fanin_instances.len(), c.fanin_nets.len(), c.fanin_depth),
        (21, 21, 6)
    );
    assert_eq!(alu_cells(&d, m, &c.fanin_instances), alu9);
    assert_eq!(insts(&d, m, &c.fanin_seq_stops), set(&[R0, R1]));
    assert_eq!(ports(&d, m, &c.fanin_ports), set(&["instr"]));
    // RN(VDD) is a tie-off.
    assert!(!c.fanin_nets.contains(&net_id(&d, m, "VDD")));
}

#[test]
fn register_fanout_reaches_both_outputs() {
    let (d, m) = alu_syn();
    for reg in [R0, R1] {
        let c = cone(&d, m, inst(&d, m, reg), ConeDir::Fanout);
        assert_eq!(
            (
                c.fanout_instances.len(),
                c.fanout_nets.len(),
                c.fanout_depth
            ),
            (18, 17, 6),
            "{reg}"
        );
        assert_eq!(alu_cells(&d, m, &c.fanout_instances).len(), 11, "{reg}");
        assert!(c.fanout_instances.contains(&inst_id(&d, m, "U_OBUF_0")));
        assert_eq!(insts(&d, m, &c.fanout_seq_stops), set(&[R0, R1]), "{reg}");
        assert_eq!(
            ports(&d, m, &c.fanout_ports),
            set(&["zero_flag", "result_out"])
        );
        assert_no_fanin(&c);
    }
}

#[test]
fn power_pins_never_bridge_cones() {
    let (d, m) = alu_syn();
    let zero = port(&d, m, "zero_flag");
    let with_pg = compute_cone(&d, m, zero, ConeDir::Fanin, true);
    assert_eq!(with_pg, cone(&d, m, zero, ConeDir::Fanin));
    assert_eq!(
        (with_pg.fanin_instances.len(), with_pg.fanin_nets.len()),
        (19, 19)
    );

    let fa = inst_id(&d, m, "u_alu/u_add/0");
    let rails = [net_id(&d, m, "VDD"), net_id(&d, m, "VSS")];
    let c = compute_cone(&d, m, DesignRef::Instance(m, fa), ConeDir::Both, true);
    assert!(!c.fanin_instances.contains(&fa) && !c.fanout_instances.contains(&fa));
    for rail in rails {
        assert!(!c.fanin_nets.contains(&rail) && !c.fanout_nets.contains(&rail));
    }
    // A rail itself starts no cone.
    let vdd = compute_cone(&d, m, DesignRef::Net(m, rails[0]), ConeDir::Both, true);
    assert_eq!(
        vdd,
        ConeResult::empty(m, DesignRef::Net(m, rails[0]), ConeDir::Both)
    );

    // The shown power wires get no overlay.
    let mut scene = layout_module_with_pg(&d, m, true);
    let rail_points: Vec<&Vec<Point>> = scene
        .items
        .iter()
        .filter(|it| matches!(it.design_ref, Some(DesignRef::Net(_, n)) if rails.contains(&n)))
        .filter_map(|it| match &it.primitive {
            Primitive::Polyline { points, .. } => Some(points),
            _ => None,
        })
        .collect();
    assert!(!rail_points.is_empty());
    let rail_points: Vec<Vec<Point>> = rail_points.into_iter().cloned().collect();
    apply_cone_overlay(&mut scene, &c);
    assert!(overlay(&scene).iter().all(|p| match p {
        Primitive::Polyline { points, .. } => !rail_points.contains(points),
        _ => true,
    }));
}

#[test]
fn power_pins_on_port_rails_never_bridge_cones() {
    let src = "module pg_top (VDD, VSS, a, b, s, q);
  inout VDD;
  inout VSS;
  input a, b;
  output s, q;
  FA_X1 u_fa ( .A(a), .B(b), .CI(1'b0), .S(s), .CO(), .VDD(VDD), .VSS(VSS) );
  INV_X1 u_inv ( .A(b), .Y(q), .VDD(VDD), .VSS(VSS) );
endmodule
";
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("logic_cone_pg_{}.v", std::process::id()));
    fs::write(&path, src).unwrap();
    let lib = load_liberty(&[fixture("synopsys/mini_stdcell.lib")]).unwrap();
    let opts = ParseOptions {
        paths: vec![path.clone()],
        ..ParseOptions::default()
    };
    let parsed = parse_verilog_with_lib(&opts, Some(Arc::new(lib)));
    fs::remove_file(&path).unwrap();
    let d = parsed.unwrap();
    let m = d.find_module("pg_top").unwrap();

    // VDD / VSS are ports here, not supply nets: only the pg_pin check stops them.
    let c = compute_cone(&d, m, inst(&d, m, "u_fa"), ConeDir::Both, true);
    assert_eq!(nets(&d, m, &c.fanin_nets), set(&["a", "b"]));
    assert_eq!(ports(&d, m, &c.fanin_ports), set(&["a", "b"]));
    assert_eq!(nets(&d, m, &c.fanout_nets), set(&["s"]));
    assert_eq!(ports(&d, m, &c.fanout_ports), set(&["s"]));
    assert!(c.fanin_instances.is_empty() && c.fanout_instances.is_empty());
}

#[test]
fn seeds_outside_the_module_or_off_give_empty_cones() {
    let (d, m) = alu_syn();
    let other = ModuleId(m.0 + 1);
    let seed = DesignRef::Port(other, PortId(0));
    assert_eq!(
        cone(&d, m, seed, ConeDir::Both),
        ConeResult::empty(m, seed, ConeDir::Both)
    );
    let seed = DesignRef::Module(m);
    assert_eq!(
        cone(&d, m, seed, ConeDir::Both),
        ConeResult::empty(m, seed, ConeDir::Both)
    );
    let seed = port(&d, m, "zero_flag");
    assert_eq!(
        cone(&d, m, seed, ConeDir::Off),
        ConeResult::empty(m, seed, ConeDir::Off)
    );
    // An output port has no fanout, an input port no fanin.
    assert_no_fanout(&cone(&d, m, seed, ConeDir::Both));
    assert_no_fanin(&cone(&d, m, port(&d, m, "instr"), ConeDir::Both));
}

// ---- RTL: 02_alu_hier.v ----

fn alu_hier() -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..ParseOptions::default()
    })
    .unwrap()
}

#[test]
fn rtl_feedback_loop_and_assigns_terminate() {
    let d = alu_hier();
    let m = d.find_module("alu_top").unwrap();

    // alu_result -> u_rf -> op_a/op_b -> u_alu -> alu_result closes the loop.
    let c = cone(&d, m, net(&d, m, "alu_result"), ConeDir::Fanout);
    assert_eq!(insts(&d, m, &c.fanout_instances), set(&["u_rf", "u_alu"]));
    assert_eq!(
        nets(&d, m, &c.fanout_nets),
        set(&["alu_result", "result_out", "op_a", "op_b", "zero_flag"])
    );
    assert_eq!(
        ports(&d, m, &c.fanout_ports),
        set(&["result_out", "zero_flag"])
    );
    assert_eq!(c.fanout_depth, 2);
    assert!(c.fanout_seq_stops.is_empty());

    // The assign to result_out adds no depth; positional u_dec pins resolve.
    let c = cone(&d, m, port(&d, m, "result_out"), ConeDir::Fanin);
    assert_eq!(
        insts(&d, m, &c.fanin_instances),
        set(&["u_alu", "u_rf", "u_dec"])
    );
    assert_eq!(ports(&d, m, &c.fanin_ports), set(&["instr", "clk"]));
    assert_eq!(c.fanin_nets.len(), 11);
    assert_eq!(c.fanin_depth, 2);

    let dec = d.find_module("decoder").unwrap();
    let c = cone(&d, dec, port(&d, dec, "alu_op"), ConeDir::Fanin);
    assert_eq!(nets(&d, dec, &c.fanin_nets), set(&["alu_op", "instr"]));
    assert_eq!(ports(&d, dec, &c.fanin_ports), set(&["instr"]));
    assert!(c.fanin_instances.is_empty());
    assert_eq!(c.fanin_depth, 0);
}

// ---- Yosys ----

#[test]
fn yosys_dff_clk_is_a_clock_pin() {
    let (d, m) = yosys("yosys/01_alu_gates.json", "alu_gates");
    let ff = d
        .module(m)
        .instances
        .iter()
        .find(|i| d.module(i.module_id).name == "$dff");
    let ff = ff.unwrap().id;

    let c = cone(&d, m, port(&d, m, "clk"), ConeDir::Fanout);
    assert_eq!(c.fanout_instances, HashSet::from([ff]));
    assert_eq!(c.fanout_seq_stops, HashSet::from([ff]));
    assert_eq!(nets(&d, m, &c.fanout_nets), set(&["clk"]));
    assert_eq!(c.fanout_depth, 0);

    let c = cone(&d, m, DesignRef::Instance(m, ff), ConeDir::Fanin);
    assert_eq!(ports(&d, m, &c.fanin_ports), set(&["sel", "a", "b"]));
    assert!(!c.fanin_nets.contains(&net_id(&d, m, "clk")));
    assert_eq!(c.fanin_instances.len(), 6);
    assert!(c.fanin_seq_stops.is_empty());
    assert_eq!(c.fanin_depth, 3);
}

#[test]
fn yosys_internal_dff_c_is_a_clock_only_on_flip_flops() {
    let json = r#"{"modules": {"m": {
        "attributes": {"top": "00000000000000000000000000000001"},
        "ports": {
            "clk": {"direction": "input", "bits": [2]},
            "d": {"direction": "input", "bits": [3]},
            "q": {"direction": "output", "bits": [4]},
            "y": {"direction": "output", "bits": [5]}
        },
        "cells": {
            "ff": {"type": "$_DFF_P_", "port_directions": {"C": "input", "D": "input", "Q": "output"},
                   "connections": {"C": [2], "D": [3], "Q": [4]}},
            "g": {"type": "$_AOI3_", "port_directions": {"A": "input", "B": "input", "C": "input", "Y": "output"},
                  "connections": {"A": [3], "B": [4], "C": [2], "Y": [5]}}
        },
        "netnames": {
            "clk": {"hide_name": 0, "bits": [2]},
            "d": {"hide_name": 0, "bits": [3]},
            "q": {"hide_name": 0, "bits": [4]},
            "y": {"hide_name": 0, "bits": [5]}
        }
    }}}"#;
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("logic_cone_dff_p_{}.json", std::process::id()));
    fs::write(&path, json).unwrap();
    let parsed = parse_yosys_json(&path, None);
    fs::remove_file(&path).unwrap();
    let d = parsed.unwrap();
    let m = d.find_module("m").unwrap();
    let (ff, g) = (inst_id(&d, m, "ff"), inst_id(&d, m, "g"));

    // C ends the cone at the flip-flop; the AOI's C is an ordinary input.
    let c = cone(&d, m, port(&d, m, "clk"), ConeDir::Fanout);
    assert_eq!(c.fanout_instances, HashSet::from([ff, g]));
    assert_eq!(c.fanout_seq_stops, HashSet::from([ff]));
    assert_eq!(nets(&d, m, &c.fanout_nets), set(&["clk", "y"]));
    assert_eq!(ports(&d, m, &c.fanout_ports), set(&["y"]));
    assert_eq!(c.fanout_depth, 1);

    let c = cone(&d, m, DesignRef::Instance(m, ff), ConeDir::Fanin);
    assert_eq!(nets(&d, m, &c.fanin_nets), set(&["d"]));
    assert_eq!(ports(&d, m, &c.fanin_ports), set(&["d"]));

    let c = cone(&d, m, DesignRef::Instance(m, g), ConeDir::Fanin);
    assert_eq!(ports(&d, m, &c.fanin_ports), set(&["clk", "d"]));
    assert_eq!(insts(&d, m, &c.fanin_seq_stops), set(&["ff"]));
}

#[test]
fn yosys_sdff_srst_is_a_signal_input() {
    let (d, m) = yosys("yosys/02_counter_rtl.json", "inc_unit");
    let module = d.module(m);
    let ff = module
        .instances
        .iter()
        .find(|i| d.module(i.module_id).name == "$sdff")
        .unwrap()
        .id;
    let c = cone(&d, m, DesignRef::Instance(m, ff), ConeDir::Fanin);
    assert_eq!(ports(&d, m, &c.fanin_ports), set(&["rst", "en"]));
    assert_eq!(
        nets(&d, m, &c.fanin_nets),
        set(&["rst", "q_next", "q", "q_inc", "en"])
    );
    assert_eq!(c.fanin_instances.len(), 3);
    assert_eq!(c.fanin_seq_stops, HashSet::from([ff]));
    assert_eq!(c.fanin_depth, 2);
}

// ---- overlay ----

fn overlay(scene: &Scene) -> Vec<&Primitive> {
    scene
        .items
        .iter()
        .filter(|it| it.layer == LayerId::LOGIC_CONE)
        .map(|it| &it.primitive)
        .collect()
}

/// Overlay strokes over base item `r`: frames for blocks and ports, wire
/// copies for nets.
fn strokes_over(scene: &Scene, r: DesignRef) -> Vec<Rgba> {
    let base: Vec<_> = scene
        .items
        .iter()
        .filter(|it| it.layer != LayerId::LOGIC_CONE && it.design_ref == Some(r))
        .collect();
    let mut out = Vec::new();
    for p in overlay(scene) {
        let hit = base.iter().any(|it| match (p, &it.primitive) {
            (Primitive::Polyline { points: a, .. }, Primitive::Polyline { points: b, .. }) => {
                a == b
            }
            (Primitive::Rect { min, max, .. }, _)
                if matches!(it.layer, LayerId::BLOCKS | LayerId::PORTS) =>
            {
                let b = it.bounds();
                Aabb::new(min.x, min.y, max.x, max.y) == b
            }
            _ => false,
        });
        if hit {
            out.push(match p {
                Primitive::Polyline { stroke, .. } | Primitive::Rect { stroke, .. } => *stroke,
                _ => unreachable!(),
            });
        }
    }
    out
}

/// Base wires of `layer` on `nets`.
fn cone_wires(scene: &Scene, layer: LayerId, nets: &HashSet<NetId>) -> usize {
    scene
        .items
        .iter()
        .filter(|it| it.layer == layer)
        .filter(|it| matches!(it.primitive, Primitive::Polyline { .. }))
        .filter(|it| matches!(it.design_ref, Some(DesignRef::Net(_, n)) if nets.contains(&n)))
        .count()
}

#[test]
fn overlay_frames_blocks_and_wires_above_the_schematic() {
    let (d, m) = alu_syn();
    let c = cone(&d, m, port(&d, m, "zero_flag"), ConeDir::Fanin);
    let mut scene = layout_module(&d, m);
    let before = scene.clone();
    apply_cone_overlay(&mut scene, &c);

    let layer = scene.layer(LayerId::LOGIC_CONE).unwrap();
    assert_eq!(
        (layer.z_order, layer.visible, layer.color),
        (910, true, FANIN)
    );
    assert_eq!(layer.name, "LogicCone");
    assert_eq!(scene.bounds, before.bounds);
    assert_eq!(scene.items[..before.items.len()], before.items[..]);
    assert!(
        scene.items[before.items.len()..]
            .iter()
            .all(|it| it.layer == LayerId::LOGIC_CONE && it.design_ref.is_none())
    );

    let prims = overlay(&scene);
    let rects: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Primitive::Rect {
                fill,
                stroke,
                double_border,
                ..
            } => Some((*fill, *stroke, *double_border)),
            _ => None,
        })
        .collect();
    // 19 cells and the instr port.
    assert_eq!(rects.len(), 20);
    assert!(
        rects
            .iter()
            .all(|&(fill, stroke, _)| fill.is_none() && stroke == FANIN)
    );
    assert_eq!(rects.iter().filter(|r| r.2).count(), 2);
    let tags: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Primitive::Label {
                text,
                anchor,
                color,
                ..
            } => Some((text.as_str(), *anchor, *color)),
            _ => None,
        })
        .collect();
    assert_eq!(tags, [("[FF]", Anchor::Right, SEQ_STOP); 2]);
    for reg in [R0, R1] {
        assert_eq!(strokes_over(&scene, inst(&d, m, reg)), [FANIN]);
    }
    assert!(strokes_over(&scene, inst(&d, m, "U_OBUF_0")).is_empty());

    let lines: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Primitive::Polyline { is_bus, stroke, .. } => Some((*is_bus, *stroke)),
            _ => None,
        })
        .collect();
    let expected = cone_wires(&before, LayerId::WIRES, &c.fanin_nets)
        + cone_wires(&before, LayerId::BUSES, &c.fanin_nets);
    assert!(expected > 0);
    assert_eq!(lines.len(), expected);
    assert!(lines.iter().all(|&l| l == (true, FANIN)));
    assert_eq!(rects.len() + tags.len() + lines.len(), prims.len());

    let total = prims.len();

    // Re-applying replaces the overlay; stripping restores the scene.
    apply_cone_overlay(&mut scene, &c);
    assert_eq!(overlay(&scene).len(), total);
    assert_eq!(scene.layers.len(), before.layers.len() + 1);
    strip_cone_overlay(&mut scene);
    assert_eq!(scene, before);
}

#[test]
fn overlay_skips_hidden_base_layers() {
    let (d, m) = alu_syn();
    let c = cone(&d, m, port(&d, m, "zero_flag"), ConeDir::Fanin);
    let base = layout_module(&d, m);
    let hide = |ids: &[LayerId]| {
        let mut s = base.clone();
        for l in s.layers.iter_mut().filter(|l| ids.contains(&l.id)) {
            l.visible = false;
        }
        apply_cone_overlay(&mut s, &c);
        s
    };
    let count =
        |s: &Scene, f: fn(&Primitive) -> bool| overlay(s).into_iter().filter(|p| f(p)).count();
    let is_line = |p: &Primitive| matches!(p, Primitive::Polyline { .. });
    let is_box = |p: &Primitive| matches!(p, Primitive::Rect { .. } | Primitive::Label { .. });

    let s = hide(&[LayerId::WIRES]);
    assert_eq!(
        count(&s, is_line),
        cone_wires(&base, LayerId::BUSES, &c.fanin_nets)
    );
    assert_eq!(count(&s, is_box), 22);
    let s = hide(&[LayerId::BUSES]);
    assert_eq!(
        count(&s, is_line),
        cone_wires(&base, LayerId::WIRES, &c.fanin_nets)
    );
    let s = hide(&[LayerId::BLOCKS]);
    // Only the instr port frame is left.
    assert_eq!(count(&s, is_box), 1);
    let s = hide(&[LayerId::PORTS]);
    assert_eq!(count(&s, is_box), 21);
    let s = hide(&[
        LayerId::BLOCKS,
        LayerId::PORTS,
        LayerId::WIRES,
        LayerId::BUSES,
    ]);
    assert!(overlay(&s).is_empty());
    assert!(s.layer(LayerId::LOGIC_CONE).is_some());
}

#[test]
fn overlay_colours_each_direction_and_their_overlap() {
    let (d, m) = alu_syn();
    let c = cone(&d, m, net(&d, m, "alu_result"), ConeDir::Both);
    let mut scene = layout_module(&d, m);
    apply_cone_overlay(&mut scene, &c);
    assert_eq!(scene.layer(LayerId::LOGIC_CONE).unwrap().color, BOTH);

    let only = |r: DesignRef, ink: Rgba| {
        let strokes = strokes_over(&scene, r);
        assert!(
            !strokes.is_empty() && strokes.iter().all(|&s| s == ink),
            "{r:?}: {strokes:?}"
        );
    };
    // The seed net is in both cones, as is R0 (read back and written).
    only(net(&d, m, "alu_result"), BOTH);
    only(inst(&d, m, R0), BOTH);
    only(inst(&d, m, "u_alu/U5"), FANIN);
    only(net(&d, m, "u_alu/n1"), FANIN);
    only(inst(&d, m, "u_alu/U6"), FANOUT);
    only(net(&d, m, "zero_flag"), FANOUT);
}

#[test]
fn overlay_tracks_high_base_layers_and_ignores_other_modules() {
    let (d, m) = alu_syn();
    let c = cone(
        &d,
        m,
        port(&d, m, "zero_flag"),
        ConeDir::Fanout.toggle_fanin(),
    );
    let mut scene = layout_module(&d, m);
    scene.layers[0].z_order = 1000;
    apply_cone_overlay(&mut scene, &c);
    assert_eq!(scene.layer(LayerId::LOGIC_CONE).unwrap().z_order, 1015);

    let before = layout_module(&d, m);
    let mut other = before.clone();
    other.module_id = ModuleId(m.0 + 1);
    apply_cone_overlay(&mut other, &c);
    assert!(other.layer(LayerId::LOGIC_CONE).is_none());
    assert_eq!(other.items, before.items);

    // Turning the cone off strips a previous overlay.
    let mut s = before.clone();
    apply_cone_overlay(&mut s, &c);
    apply_cone_overlay(&mut s, &ConeResult::empty(m, c.seed, ConeDir::Off));
    assert_eq!(s, before);
}
