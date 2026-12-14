//! Track L1-B: RTL <-> synthesized gate-level compare map, summaries and the
//! 1 -> N gold highlight overlay, on the bundled 02_alu_hier.v <-> alu_syn.vg
//! + mini_stdcell.lib pair and on small separator / ambiguity netlists.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sililand::ir::{CellLibrary, Design, DesignRef, InstanceId, ModuleId, NetId, PortId};
use sililand::liberty::load_liberty;
use sililand::scene::{Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};
use sililand::schematic::{self, CompareMap, CompareSummary, append_compare_highlights};
use sililand::verilog::{ParseOptions, parse_verilog_with_lib};
use sililand::yosys::parse_yosys_json;

const GOLD: Rgba = Rgba::rgb(255, 214, 0);
const CYAN: Rgba = Rgba::rgb(77, 208, 255);

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn parse(path: &Path, lib: Option<CellLibrary>) -> Design {
    let opts = ParseOptions {
        paths: vec![path.to_path_buf()],
        ..Default::default()
    };
    let design = parse_verilog_with_lib(&opts, lib.map(Arc::new)).unwrap();
    assert!(design.diagnostics.is_empty(), "{:?}", design.diagnostics);
    design
}

/// Parses `source` from a PID-tagged file under CARGO_TARGET_TMPDIR.
fn parse_source(tag: &str, source: &str) -> Design {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("rtl_gate_compare_{tag}_{}.v", std::process::id()));
    fs::write(&path, source).unwrap();
    let design = parse(&path, None);
    fs::remove_file(&path).unwrap();
    design
}

fn mini_lib() -> CellLibrary {
    load_liberty(&[fixture("fixtures/synopsys/mini_stdcell.lib")]).unwrap()
}

fn rtl_alu() -> (Design, ModuleId) {
    let design = parse(&fixture("fixtures/verilog/02_alu_hier.v"), None);
    let top = design.find_module("alu_top").unwrap();
    (design, top)
}

fn gate_alu(lib: Option<CellLibrary>) -> (Design, ModuleId) {
    let design = parse(&fixture("fixtures/synopsys/alu_syn.vg"), lib);
    let top = design.find_module("alu_top").unwrap();
    (design, top)
}

fn inst(design: &Design, module: ModuleId, name: &str) -> DesignRef {
    let m = design.module(module);
    let i = m.instances.iter().find(|i| i.name == name);
    DesignRef::Instance(module, i.unwrap_or_else(|| panic!("{name}")).id)
}

fn port(design: &Design, module: ModuleId, name: &str) -> DesignRef {
    DesignRef::Port(module, design.module(module).find_port(name).unwrap())
}

fn net(design: &Design, module: ModuleId, name: &str) -> DesignRef {
    DesignRef::Net(module, design.module(module).find_net(name).unwrap())
}

/// Instance, port or net names of `refs`, in order.
fn names<'d>(design: &'d Design, refs: &[DesignRef]) -> Vec<&'d str> {
    refs.iter()
        .map(|&r| match r {
            DesignRef::Instance(m, id) => design.module(m).instance(id).name.as_str(),
            DesignRef::Port(m, id) => design.module(m).port(id).name.as_str(),
            DesignRef::Net(m, id) => design.module(m).net(id).name.as_str(),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn assert_area(s: &CompareSummary, area: f64, text: &str, what: &str) {
    let got = s.total_area.unwrap_or_else(|| panic!("{what}: no area"));
    assert!((got - area).abs() < 1e-6, "{what}: {got}");
    assert_eq!(format!("{got:.3}"), text, "{what}");
}

#[test]
fn alu_hier_maps_onto_alu_syn_by_hierarchy() {
    let (rtl, rtl_top) = rtl_alu();
    let (gate, gate_top) = gate_alu(Some(mini_lib()));
    let map = CompareMap::build(&rtl, rtl_top, &gate, gate_top);
    assert_eq!((map.rtl_module, map.gate_module), (rtl_top, gate_top));

    // (rtl instance, gates, seq, comb, area, breakdown)
    let blocks = [
        ("u_dec", 6, 0, 6, 4.788, "4.788", "6 CELL"),
        (
            "u_rf",
            9,
            2,
            7,
            20.748,
            "20.748",
            "4 MUX, 2 AND, 2 DFF, 1 INV",
        ),
        (
            "u_alu",
            11,
            0,
            11,
            15.694,
            "15.694",
            "3 INV, 3 MUX, 2 CELL, 1 ADD, 1 NAND, 1 XOR",
        ),
    ];
    for (name, count, seq, comb, area, text, breakdown) in blocks {
        let r = inst(&rtl, rtl_top, name);
        let gates = map.gate_matches(r);
        assert_eq!(gates.len(), count, "{name}");
        for (g, gname) in gates.iter().zip(names(&gate, gates)) {
            assert!(gname.starts_with(&format!("{name}/")), "{gname}");
            assert_eq!(map.rtl_owner(*g), Some(r), "{gname}");
        }
        let s = map.summary_for_rtl(r, &gate);
        assert_eq!(
            (s.gate_count, s.seq_count, s.comb_count, s.area_cells),
            (count, seq, comb, count),
            "{name}"
        );
        assert_area(&s, area, text, name);
        assert_eq!(s.format_breakdown(), breakdown, "{name}");
    }
    let alu = map.gate_matches(inst(&rtl, rtl_top, "u_alu"));
    assert!(names(&gate, alu).contains(&"u_alu/u_add/0"));

    assert_eq!((map.unmatched_rtl, map.unmatched_gate), (0, 1));
    assert_eq!(map.rtl_owner(inst(&gate, gate_top, "U_OBUF_0")), None);

    let total = map.module_summary(&gate);
    assert_eq!(
        (
            total.gate_count,
            total.seq_count,
            total.comb_count,
            total.area_cells
        ),
        (27, 2, 25, 27)
    );
    assert_area(&total, 42.028, "42.028", "module");
    assert_eq!(
        total.format_breakdown(),
        "9 CELL, 7 MUX, 4 INV, 2 AND, 2 DFF, 1 ADD, 1 NAND, 1 XOR"
    );

    // Every RTL port and top-level net finds its gate namesake, both ways.
    let rm = rtl.module(rtl_top);
    assert_eq!((rm.ports.len(), rm.nets.len()), (4, 12));
    for p in &rm.ports {
        let (r, g) = (
            DesignRef::Port(rtl_top, p.id),
            port(&gate, gate_top, &p.name),
        );
        assert_eq!(map.gate_matches(r), [g], "{}", p.name);
        assert_eq!(map.rtl_owner(g), Some(r), "{}", p.name);
    }
    for n in &rm.nets {
        let (r, g) = (DesignRef::Net(rtl_top, n.id), net(&gate, gate_top, &n.name));
        assert_eq!(map.gate_matches(r), [g], "{}", n.name);
        assert_eq!(map.rtl_owner(g), Some(r), "{}", n.name);
    }
    // Flattened internals name no RTL net of alu_top.
    for name in ["u_rf/regs[0][0]", "u_alu/sum[0]", "alu_zero", "VDD"] {
        assert_eq!(map.rtl_owner(net(&gate, gate_top, name)), None, "{name}");
    }
}

const SEP_RTL: &str = "
module blk (input a, output y);
  assign y = a;
endmodule

module top (input [1:0] instr, output y);
  wire [1:0] op_a;
  wire [7:0] mem;
  blk u_alu (.a(instr[0]), .y(y));
  blk u_dec (.a(instr[0]), .y());
  blk u_lane (.a(instr[0]), .y());
  blk u_rf (.a(instr[0]), .y());
  blk u_mem (.a(instr[0]), .y());
  blk u_io (.a(instr[0]), .y());
  blk u_pad (.a(instr[0]), .y());
endmodule
";

const SEP_GATE: &str = r"
module top ( \instr[0] , \instr[1] , y );
  input \instr[0] ;
  input \instr[1] ;
  output y;
  wire \op_a[0] , \op_a[1] , \mem[3][0] , n1;
  INV_X1 \u_alu.u_add/0  ( .A(\instr[0] ), .Y(y) );
  INV_X1 \u_dec/u_x.y  ( .A(\instr[0] ), .Y(\op_a[0] ) );
  INV_X1 \u_lane[0]/U1  ( .A(\instr[1] ), .Y(\op_a[1] ) );
  INV_X1 \a/u_rf  ( .A(\op_a[0] ), .Y(n1) );
  INV_X1 \b/u_rf  ( .A(\op_a[1] ), .Y() );
  INV_X1 \u_mem/U0  ( .A(n1), .Y(\mem[3][0] ) );
  INV_X1 \x/u_mem  ( .A(n1), .Y() );
  INV_X1 \blk/u_io  ( .A(n1), .Y() );
  INV_X1 \u_pad  ( .A(n1), .Y() );
  INV_X1 U_GLUE ( .A(n1), .Y() );
endmodule
";

#[test]
fn separators_suffixes_and_bus_bits_pick_one_owner_or_none() {
    let rtl = parse_source("sep_rtl", SEP_RTL);
    let gate = parse_source("sep_gate", SEP_GATE);
    let (rt, gt) = (
        rtl.find_module("top").unwrap(),
        gate.find_module("top").unwrap(),
    );
    let map = CompareMap::build(&rtl, rt, &gate, gt);
    let owner = |g: &str| {
        map.rtl_owner(inst(&gate, gt, g))
            .map(|r| names(&rtl, &[r])[0])
    };

    // First segment at the earliest '/' or '.', array index dropped; exact
    // names and a lone suffix on a free instance bind too.
    for (g, r) in [
        ("u_alu.u_add/0", "u_alu"),
        ("u_dec/u_x.y", "u_dec"),
        ("u_lane[0]/U1", "u_lane"),
        ("u_mem/U0", "u_mem"),
        ("blk/u_io", "u_io"),
        ("u_pad", "u_pad"),
    ] {
        assert_eq!(owner(g), Some(r), "{g}");
        assert_eq!(
            names(&gate, map.gate_matches(inst(&rtl, rt, r))),
            [g],
            "{r}"
        );
    }
    // Two suffixes for one instance, a suffix of a claimed instance, and a
    // glue cell without hierarchy stay unmatched.
    for g in ["a/u_rf", "b/u_rf", "x/u_mem", "U_GLUE"] {
        assert_eq!(owner(g), None, "{g}");
    }
    assert!(map.gate_matches(inst(&rtl, rt, "u_rf")).is_empty());
    assert_eq!((map.unmatched_rtl, map.unmatched_gate), (1, 4));

    // Scalarized bits find their RTL bus; ports and nets stay apart.
    let bits = |r: DesignRef| names(&gate, map.gate_matches(r));
    assert_eq!(bits(port(&rtl, rt, "instr")), ["instr[0]", "instr[1]"]);
    assert_eq!(bits(port(&rtl, rt, "y")), ["y"]);
    assert_eq!(bits(net(&rtl, rt, "op_a")), ["op_a[0]", "op_a[1]"]);
    assert_eq!(bits(net(&rtl, rt, "mem")), ["mem[3][0]"]);
    assert_eq!(
        map.rtl_owner(net(&gate, gt, "op_a[1]")),
        Some(net(&rtl, rt, "op_a"))
    );
    assert_eq!(
        map.rtl_owner(port(&gate, gt, "instr[1]")),
        Some(port(&rtl, rt, "instr"))
    );
    assert_eq!(map.rtl_owner(net(&gate, gt, "n1")), None);
}

#[test]
fn summaries_without_or_with_partial_liberty() {
    let (rtl, rtl_top) = rtl_alu();

    // No Liberty: same gates, no area.
    let (gate, gate_top) = gate_alu(None);
    let map = CompareMap::build(&rtl, rtl_top, &gate, gate_top);
    let rf = map.summary_for_rtl(inst(&rtl, rtl_top, "u_rf"), &gate);
    assert_eq!((rf.gate_count, rf.total_area, rf.area_cells), (9, None, 0));
    let total = map.module_summary(&gate);
    assert_eq!(
        (total.gate_count, total.total_area, total.area_cells),
        (27, None, 0)
    );

    // A Liberty without BUF_X1 (8 cells): the known cells' area, and how many they are.
    let mut lib = mini_lib();
    lib.cells.remove("BUF_X1").unwrap();
    let (gate, gate_top) = gate_alu(Some(lib));
    let map = CompareMap::build(&rtl, rtl_top, &gate, gate_top);
    let total = map.module_summary(&gate);
    assert_eq!(
        (total.gate_count, total.seq_count, total.area_cells),
        (27, 2, 19)
    );
    assert_area(&total, 42.028 - 8.0 * 0.798, "35.644", "module");
    let dec = map.summary_for_rtl(inst(&rtl, rtl_top, "u_dec"), &gate);
    assert_eq!(
        (dec.gate_count, dec.total_area, dec.area_cells),
        (6, None, 0)
    );
    let rf = map.summary_for_rtl(inst(&rtl, rtl_top, "u_rf"), &gate);
    assert_eq!(rf.area_cells, 9);
    assert_area(&rf, 20.748, "20.748", "u_rf");

    // Yosys $dff counts as sequential without any Liberty.
    let yosys = parse_yosys_json(&fixture("fixtures/yosys/01_alu_gates.json"), None).unwrap();
    let top = yosys.primary_top().unwrap();
    let s = CompareMap::empty(top, top).module_summary(&yosys);
    assert_eq!((s.gate_count, s.seq_count, s.comb_count), (8, 1, 7));
    assert_eq!((s.total_area, s.area_cells), (None, 0));
    assert_eq!(
        s.format_breakdown(),
        "1 ADD, 1 AND, 1 DFF, 1 EQ, 1 INV, 1 MUX, 1 OR, 1 XOR"
    );
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Primitive {
    Primitive::Rect {
        min: Point::new(x0, y0),
        max: Point::new(x1, y1),
        fill: None,
        stroke: Rgba::rgb(120, 190, 255),
        double_border: false,
    }
}

fn line(points: &[(f64, f64)]) -> Primitive {
    Primitive::Polyline {
        points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
        is_bus: false,
        stroke: Rgba::rgb(140, 220, 160),
    }
}

const M: ModuleId = ModuleId(0);
const I0: DesignRef = DesignRef::Instance(M, InstanceId(0));
const I1: DesignRef = DesignRef::Instance(M, InstanceId(1));
const I2: DesignRef = DesignRef::Instance(M, InstanceId(2));
const P0: DesignRef = DesignRef::Port(M, PortId(0));
const N0: DesignRef = DesignRef::Net(M, NetId(0));
const N1: DesignRef = DesignRef::Net(M, NetId(1));

/// Two blocks, a port, a wire and a bus of the targets, plus a target label
/// and a block that is not a target.
fn base_scene() -> Scene {
    let mut scene = Scene::new(M, "gate");
    let symbol = Primitive::Symbol(Box::new(sililand::scene::SymbolData {
        min: Point::new(0.0, 0.0),
        max: Point::new(4.0, 3.0),
        kind: sililand::ir::GateKind::Not,
        pin_ys_left: vec![1.0],
        pin_ys_right: vec![1.0],
        stroke: Rgba::rgb(120, 190, 255),
        fill: None,
    }));
    let items = [
        (LayerId::BLOCKS, Some(I0), symbol),
        (LayerId::BLOCKS, Some(I1), rect(10.0, 0.0, 14.0, 3.0)),
        (LayerId::BLOCKS, Some(I2), rect(20.0, 0.0, 24.0, 3.0)),
        (LayerId::PORTS, Some(P0), rect(-6.0, 0.0, -2.0, 2.0)),
        (LayerId::WIRES, Some(N0), line(&[(4.0, 1.0), (10.0, 1.0)])),
        (LayerId::BUSES, Some(N1), line(&[(14.0, 1.0), (20.0, 1.0)])),
        (
            LayerId::LABELS,
            Some(I0),
            Primitive::Label {
                pos: Point::new(1.0, 1.0),
                text: "U0".into(),
                anchor: sililand::scene::Anchor::Left,
                color: Rgba::rgb(230, 235, 245),
            },
        ),
    ];
    for (layer, design_ref, primitive) in items {
        scene.push(SceneItem {
            layer,
            design_ref,
            primitive,
        });
    }
    scene
}

fn gold_items(scene: &Scene) -> Vec<&Primitive> {
    let gold = |p: &Primitive| match p {
        Primitive::Rect { stroke, .. } | Primitive::Polyline { stroke, .. } => *stroke == GOLD,
        _ => false,
    };
    (scene.items.iter())
        .filter(|it| it.layer == LayerId::LOGIC_CONE && gold(&it.primitive))
        .map(|it| &it.primitive)
        .collect()
}

#[test]
fn highlights_frame_visible_targets_beside_cone_items() {
    let targets = [I0, I1, P0, N0, N1];
    let mut scene = base_scene();
    let base = scene.clone();
    // A cone already drawn on layer 9.
    scene.layers.push(Layer {
        id: LayerId::LOGIC_CONE,
        name: "LogicCone".into(),
        z_order: 910,
        visible: true,
        color: CYAN,
        opacity: 255,
    });
    let cone = SceneItem {
        layer: LayerId::LOGIC_CONE,
        design_ref: None,
        primitive: Primitive::Polyline {
            points: vec![Point::new(4.0, 1.0), Point::new(10.0, 1.0)],
            is_bus: true,
            stroke: CYAN,
        },
    };
    scene.items.push(cone.clone());

    append_compare_highlights(&mut scene, &targets);
    assert_eq!(scene.bounds, base.bounds);
    assert_eq!(scene.items[..base.items.len()], base.items[..]);
    assert_eq!(scene.items[base.items.len()], cone);
    let cone_layers: Vec<_> = (scene.layers.iter())
        .filter(|l| l.id == LayerId::LOGIC_CONE)
        .collect();
    assert_eq!(cone_layers.len(), 1);
    assert_eq!((cone_layers[0].z_order, cone_layers[0].color), (910, CYAN));

    let added = &scene.items[base.items.len() + 1..];
    assert!(
        added
            .iter()
            .all(|it| it.layer == LayerId::LOGIC_CONE && it.design_ref.is_none())
    );
    let frame = |x0, y0, x1, y1| Primitive::Rect {
        min: Point::new(x0, y0),
        max: Point::new(x1, y1),
        fill: None,
        stroke: GOLD,
        double_border: true,
    };
    let bus = |points: &[(f64, f64)]| Primitive::Polyline {
        points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
        is_bus: true,
        stroke: GOLD,
    };
    let got: Vec<_> = added.iter().map(|it| it.primitive.clone()).collect();
    assert_eq!(
        got,
        [
            frame(0.0, 0.0, 4.0, 3.0),
            frame(10.0, 0.0, 14.0, 3.0),
            frame(-6.0, 0.0, -2.0, 2.0),
            bus(&[(4.0, 1.0), (10.0, 1.0)]),
            bus(&[(14.0, 1.0), (20.0, 1.0)]),
        ]
    );

    // A hidden base layer gets no highlight.
    for (hidden, kept) in [
        (LayerId::BLOCKS, 3),
        (LayerId::PORTS, 4),
        (LayerId::WIRES, 4),
        (LayerId::BUSES, 4),
    ] {
        let mut scene = base_scene();
        scene
            .layers
            .iter_mut()
            .find(|l| l.id == hidden)
            .unwrap()
            .visible = false;
        append_compare_highlights(&mut scene, &targets);
        assert_eq!(gold_items(&scene).len(), kept, "{hidden:?}");
    }
}

#[test]
fn highlights_add_the_cone_layer_only_when_they_draw() {
    // Nothing to draw: no targets, or none of them visible.
    let mut scene = base_scene();
    append_compare_highlights(&mut scene, &[]);
    assert_eq!(scene, base_scene());
    for l in &mut scene.layers {
        l.visible = false;
    }
    let hidden = scene.clone();
    append_compare_highlights(&mut scene, &[I0, P0, N0, N1]);
    assert_eq!(scene, hidden);

    // Above a high custom base stack.
    let mut scene = base_scene();
    scene.layers[0].z_order = 2000;
    append_compare_highlights(&mut scene, &[I1]);
    let layer = scene.layer(LayerId::LOGIC_CONE).unwrap();
    assert_eq!((layer.z_order, layer.visible), (2015, true));
    assert_eq!(gold_items(&scene).len(), 1);
    let mut scene = base_scene();
    append_compare_highlights(&mut scene, &[I1]);
    assert_eq!(scene.layer(LayerId::LOGIC_CONE).unwrap().z_order, 910);
}

#[test]
fn u_alu_frames_its_eleven_gates_on_the_real_gate_schematic() {
    let (rtl, rtl_top) = rtl_alu();
    let (gate, gate_top) = gate_alu(Some(mini_lib()));
    let map = CompareMap::build(&rtl, rtl_top, &gate, gate_top);
    let targets = map.gate_matches(inst(&rtl, rtl_top, "u_alu"));
    let mut scene = schematic::layout_module(&gate, gate_top);
    let bounds = scene.bounds;
    append_compare_highlights(&mut scene, targets);
    assert_eq!(scene.bounds, bounds);
    let frames = gold_items(&scene);
    assert_eq!(frames.len(), 11);
    for t in targets {
        let block = (scene.items.iter())
            .find(|it| it.layer == LayerId::BLOCKS && it.design_ref == Some(*t))
            .unwrap()
            .bounds();
        let want = Primitive::Rect {
            min: Point::new(block.min_x, block.min_y),
            max: Point::new(block.max_x, block.max_y),
            fill: None,
            stroke: GOLD,
            double_border: true,
        };
        assert!(frames.contains(&&want), "{t:?}");
    }
}
