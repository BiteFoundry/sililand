use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sililand::ir::{
    Design, DesignRef, GateKind, Instance, Module, ModuleId, ModuleKind, NetId, PortConn, PortDir,
};
use sililand::scene::{Aabb, Point, Primitive, Scene};
use sililand::schematic::layout_module;
use sililand::verilog::ParseOptions;
use sililand::yosys::{parse_yosys_json, run_yosys_verilog};

// ---- loading ----

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/yosys")
        .join(name)
}

fn load(name: &str) -> Design {
    parse_yosys_json(&fixture(name), None).unwrap()
}

/// Parses inline JSON through a temp file named after `tag`.
fn parse_text(tag: &str, json: &str, top: Option<&str>) -> anyhow::Result<Design> {
    let path =
        std::env::temp_dir().join(format!("sililand-test-{}-{tag}.json", std::process::id()));
    fs::write(&path, json).unwrap();
    let result = parse_yosys_json(&path, top);
    fs::remove_file(&path).unwrap();
    result
}

fn inst<'a>(m: &'a Module, name: &str) -> &'a Instance {
    m.instances.iter().find(|i| i.name == name).unwrap()
}

fn conn<'a>(i: &'a Instance, pin: &str) -> &'a PortConn {
    i.connections
        .iter()
        .find(|c| c.port_name.as_deref() == Some(pin))
        .unwrap()
}

fn gate(design: &Design, i: &Instance) -> GateKind {
    match design.module(i.module_id).kind {
        ModuleKind::PrimitiveGate(g) => g,
        kind => panic!("{} is {kind:?}", i.name),
    }
}

// ---- scene queries ----

struct Symbol {
    inst: DesignRef,
    kind: GateKind,
    bounds: Aabb,
    left: Vec<f64>,
    right: Vec<f64>,
}

fn symbols(scene: &Scene) -> Vec<Symbol> {
    scene
        .items
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Symbol {
                kind,
                pin_ys_left,
                pin_ys_right,
                ..
            } => Some(Symbol {
                inst: item.design_ref.unwrap(),
                kind: *kind,
                bounds: item.bounds(),
                left: pin_ys_left.clone(),
                right: pin_ys_right.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn symbol_of(scene: &Scene, m: &Module, name: &str) -> Symbol {
    let id = inst(m, name).id;
    symbols(scene)
        .into_iter()
        .find(|s| s.inst == DesignRef::Instance(m.id, id))
        .unwrap()
}

/// Rect and Symbol bounds.
fn boxes(scene: &Scene) -> Vec<(Option<DesignRef>, Aabb)> {
    scene
        .items
        .iter()
        .filter(|item| {
            matches!(
                item.primitive,
                Primitive::Rect { .. } | Primitive::Symbol { .. }
            )
        })
        .map(|item| (item.design_ref, item.bounds()))
        .collect()
}

fn wire_segments(scene: &Scene) -> Vec<(DesignRef, Point, Point)> {
    scene
        .items
        .iter()
        .filter_map(|item| match (&item.primitive, item.design_ref) {
            (Primitive::Polyline { points, .. }, Some(r)) => Some(
                points
                    .windows(2)
                    .map(move |w| (r, w[0], w[1]))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect()
}

fn net_endpoints(scene: &Scene, module: ModuleId, net: NetId) -> Vec<Point> {
    wire_segments(scene)
        .into_iter()
        .filter(|(r, ..)| *r == DesignRef::Net(module, net))
        .flat_map(|(_, a, b)| [a, b])
        .collect()
}

fn labels(scene: &Scene) -> Vec<String> {
    scene
        .items
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Label { text, .. } => Some(text.to_string()),
            _ => None,
        })
        .collect()
}

/// Boxes never overlap, wire segments are orthogonal and non-empty, no wire
/// enters a box, and wires of different nets never run on top of each other.
fn assert_clean(scene: &Scene) {
    let bs = boxes(scene);
    for (i, (_, a)) in bs.iter().enumerate() {
        for (_, b) in &bs[i + 1..] {
            let overlap =
                a.min_x < b.max_x && b.min_x < a.max_x && a.min_y < b.max_y && b.min_y < a.max_y;
            assert!(!overlap, "boxes overlap: {a:?} {b:?}");
        }
    }
    let segs = wire_segments(scene);
    let span = |a: f64, b: f64| (a.min(b), a.max(b));
    for (i, &(net1, a1, b1)) in segs.iter().enumerate() {
        let (dx, dy) = (b1.x - a1.x, b1.y - a1.y);
        assert!(dx == 0.0 || dy == 0.0, "diagonal segment {a1:?} -> {b1:?}");
        assert!(dx != 0.0 || dy != 0.0, "zero-length segment at {a1:?}");
        let ((x0, x1), (y0, y1)) = (span(a1.x, b1.x), span(a1.y, b1.y));
        for (_, r) in &bs {
            let inside = x0 < r.max_x && x1 > r.min_x && y0 < r.max_y && y1 > r.min_y
                || (y0 == y1 && y0 > r.min_y && y0 < r.max_y && x0 < r.max_x && x1 > r.min_x)
                || (x0 == x1 && x0 > r.min_x && x0 < r.max_x && y0 < r.max_y && y1 > r.min_y);
            assert!(!inside, "{net1:?} segment {a1:?}->{b1:?} enters box {r:?}");
        }
        for &(net2, a2, b2) in &segs[i + 1..] {
            if net1 == net2 {
                continue;
            }
            let ((u0, u1), (v0, v1)) = (span(a2.x, b2.x), span(a2.y, b2.y));
            let collinear_h = y0 == y1 && v0 == v1 && y0 == v0 && x0.max(u0) < x1.min(u1);
            let collinear_v = x0 == x1 && u0 == u1 && x0 == u0 && y0.max(v0) < y1.min(v1);
            assert!(
                !collinear_h && !collinear_v,
                "{net1:?} and {net2:?} overlap at {a1:?}->{b1:?} / {a2:?}->{b2:?}"
            );
        }
    }
}

/// Each gate has one pin row per input/output connection, inside its box, and
/// every connected pin row has a wire ending on the box edge.
fn assert_gate_pins(design: &Design, module_id: ModuleId, scene: &Scene) {
    let m = design.module(module_id);
    let ends: Vec<Point> = wire_segments(scene)
        .into_iter()
        .flat_map(|(_, a, b)| [a, b])
        .collect();
    for s in symbols(scene) {
        let DesignRef::Instance(owner, id) = s.inst else {
            panic!("symbol without instance ref")
        };
        assert_eq!(owner, module_id);
        let i = m.instance(id);
        let child = design.module(i.module_id);
        let wired = |dir: PortDir| {
            i.connections
                .iter()
                .filter(|c| {
                    child
                        .ports
                        .iter()
                        .any(|p| Some(&p.name) == c.port_name.as_ref() && p.dir == dir)
                })
                .map(|c| !c.net_ids.is_empty())
                .collect::<Vec<bool>>()
        };
        let (ins, outs) = (wired(PortDir::Input), wired(PortDir::Output));
        assert_eq!(s.left.len(), ins.len(), "{} left pins", i.name);
        assert_eq!(s.right.len(), outs.len(), "{} right pins", i.name);
        for (ys, x, conns) in [
            (&s.left, s.bounds.min_x, &ins),
            (&s.right, s.bounds.max_x, &outs),
        ] {
            for y in ys {
                assert!(
                    s.bounds.min_y < *y && *y < s.bounds.max_y,
                    "{} pin y {y}",
                    i.name
                );
            }
            let reached = ys
                .iter()
                .filter(|&&y| ends.contains(&Point::new(x, y)))
                .count();
            let connected = conns.iter().filter(|&&c| c).count();
            assert_eq!(reached, connected, "{} wired pins", i.name);
        }
    }
}

// ---- 01_alu_gates.json ----

#[test]
fn alu_gates_ports_gates_constants_and_aliases() {
    use GateKind::*;
    use PortDir::{Input, Output};
    let design = load("01_alu_gates.json");
    let top = design.find_module("alu_gates").unwrap();
    assert_eq!(design.top_modules, vec![top]);
    let m = design.module(top);
    assert_eq!(m.kind, ModuleKind::UserModule);

    let ports: Vec<(&str, PortDir, Option<u32>)> = m
        .ports
        .iter()
        .map(|p| {
            (
                p.name.as_str(),
                p.dir,
                p.range.as_ref().and_then(|r| r.width()),
            )
        })
        .collect();
    assert_eq!(
        ports,
        vec![
            ("a", Input, Some(4)),
            ("b", Input, Some(4)),
            ("clk", Input, None),
            ("sel", Input, None),
            ("is_zero", Output, None),
            ("y", Output, Some(4)),
        ]
    );
    for p in &m.ports {
        assert!(m.net(m.find_net(&p.name).unwrap()).is_port, "{}", p.name);
    }

    let gates: Vec<(&str, GateKind)> = m
        .instances
        .iter()
        .map(|i| (i.name.as_str(), gate(&design, i)))
        .collect();
    assert_eq!(
        gates,
        vec![
            ("$add_0", Add),
            ("$and_0", And),
            ("$dff_0", Dff),
            ("$eq_0", Eq),
            ("$mux_0", Mux),
            ("$not_0", Not),
            ("$or_0", Or),
            ("$xor_0", Xor),
        ]
    );
    let dff = design.module(inst(m, "$dff_0").module_id);
    let dirs: Vec<(&str, PortDir)> = dff.ports.iter().map(|p| (p.name.as_str(), p.dir)).collect();
    assert_eq!(dirs, vec![("CLK", Input), ("D", Input), ("Q", Output)]);

    // y_alias repeats y's bits: both cells connect to the port net y.
    let y = m.find_net("y").unwrap();
    assert!(m.find_net("y_alias").is_none());
    for (cell, pin) in [("$dff_0", "Q"), ("$eq_0", "A")] {
        let c = conn(inst(m, cell), pin);
        assert_eq!((c.expr.as_str(), c.net_ids.as_slice()), ("y", &[y][..]));
    }

    // Constants keep Yosys' LSB-first bit order.
    let or_b = conn(inst(m, "$or_0"), "B");
    assert_eq!(or_b.expr, "4'b1000");
    assert!(or_b.net_ids.is_empty());
    let eq_b = conn(inst(m, "$eq_0"), "B");
    assert_eq!(eq_b.expr, "4'b0000");
    assert!(eq_b.net_ids.is_empty());
    assert_eq!(conn(inst(m, "$mux_0"), "S").expr, "sel_n");
    assert_eq!(conn(inst(m, "$add_0"), "A").expr, "and_out");
    assert!(m.assigns.is_empty());
}

#[test]
fn alu_gates_layout_emits_gate_symbols_and_clean_wires() {
    let design = load("01_alu_gates.json");
    let top = design.top_modules[0];
    let m = design.module(top);
    let scene = layout_module(&design, top);

    let mut kinds: Vec<String> = symbols(&scene)
        .iter()
        .map(|s| format!("{:?}", s.kind))
        .collect();
    kinds.sort();
    assert_eq!(
        kinds,
        ["Add", "And", "Dff", "Eq", "Mux", "Not", "Or", "Xor"]
    );
    assert_gate_pins(&design, top, &scene);
    assert_clean(&scene);

    // Gate titles are the cell type, not "$and_0 : $and".
    let texts = labels(&scene);
    assert!(texts.iter().any(|t| t == "$and"));
    assert!(!texts.iter().any(|t| t.contains(" : ")));

    // The y wire runs from the DFF output to the y port and the EQ input.
    let y = m.find_net("y").unwrap();
    let ends = net_endpoints(&scene, top, y);
    let dff = symbol_of(&scene, m, "$dff_0");
    let eq = symbol_of(&scene, m, "$eq_0");
    let y_port = m.find_port("y").unwrap();
    let (_, port_box) = boxes(&scene)
        .into_iter()
        .find(|(r, _)| *r == Some(DesignRef::Port(top, y_port)))
        .unwrap();
    assert!(
        ends.iter()
            .any(|p| p.x == dff.bounds.max_x && dff.right.contains(&p.y))
    );
    assert!(
        ends.iter()
            .any(|p| p.x == eq.bounds.min_x && eq.left.contains(&p.y))
    );
    assert!(ends.iter().any(|p| p.x == port_box.min_x));
}

// ---- 02_counter_rtl.json ----

#[test]
fn counter_links_submodule_and_keeps_other_cell_types() {
    let design = load("02_counter_rtl.json");
    let top = design.find_module("counter_top").unwrap();
    assert_eq!(design.top_modules, vec![top]);
    let m = design.module(top);

    let u_inc = inst(m, "u_inc");
    let inc_id = design.find_module("inc_unit").unwrap();
    assert_eq!(u_inc.module_id, inc_id);
    assert_eq!(design.module(inc_id).kind, ModuleKind::UserModule);
    assert_eq!(conn(u_inc, "q").expr, "count_out");
    assert_eq!(conn(u_inc, "hit_max").expr, "raw_hit");

    let shiftx = inst(m, "$custom_sync");
    assert_eq!(shiftx.module_name, "$shiftx");
    assert_eq!(gate(&design, shiftx), GateKind::Other);
    assert_eq!(conn(shiftx, "B").expr, "1'b0");
    assert_eq!(conn(shiftx, "Y").net_ids, vec![m.find_net("done").unwrap()]);

    let inc = design.module(inc_id);
    assert_eq!(gate(&design, inst(inc, "$sdff_q")), GateKind::Dff);
    assert_eq!(conn(inst(inc, "$add_inc"), "B").expr, "8'b00000001");
    assert_eq!(conn(inst(inc, "$eq_max"), "B").expr, "8'b11111111");
    let srst = design.module(inst(inc, "$sdff_q").module_id);
    assert_eq!(
        srst.find_port("SRST").map(|p| srst.port(p).dir),
        Some(PortDir::Input)
    );
}

#[test]
fn counter_feedback_loop_lays_out_cleanly_and_deterministically() {
    let design = load("02_counter_rtl.json");
    let inc_id = design.find_module("inc_unit").unwrap();
    let inc = design.module(inc_id);
    let scene = layout_module(&design, inc_id);
    assert_eq!(scene, layout_module(&design, inc_id));
    assert_eq!(symbols(&scene).len(), 4);
    assert_gate_pins(&design, inc_id, &scene);
    assert_clean(&scene);

    // q feeds back from the register to the adder, mux and comparator.
    let q = inc.find_net("q").unwrap();
    let ends = net_endpoints(&scene, inc_id, q);
    let sdff = symbol_of(&scene, inc, "$sdff_q");
    assert!(ends.iter().any(|p| p.x == sdff.bounds.max_x));
    for cell in ["$add_inc", "$mux_en", "$eq_max"] {
        let s = symbol_of(&scene, inc, cell);
        assert!(
            ends.iter()
                .any(|p| p.x == s.bounds.min_x && s.left.contains(&p.y)),
            "{cell}"
        );
    }

    let top = design.top_modules[0];
    let top_scene = layout_module(&design, top);
    assert_clean(&top_scene);
    assert_eq!(symbols(&top_scene).len(), 1);
    let texts = labels(&top_scene);
    assert!(texts.iter().any(|t| t == "u_inc : inc_unit"));
    assert!(texts.iter().any(|t| t == "$shiftx"));
}

// ---- netlist details beyond the fixtures ----

#[test]
fn hidden_names_synthesized_nets_and_port_aliases() {
    let json = r#"{"modules": {"m": {
        "ports": {
            "a": {"direction": "input", "bits": [2, 3]},
            "y": {"direction": "output", "bits": [2, 3]},
            "k": {"direction": "output", "bits": ["1", "0"]},
            "o": {"direction": "output", "bits": [5]}
        },
        "cells": {
            "$n": {"type": "$_NOT_", "port_directions": {"A": "input", "Y": "output"},
                   "connections": {"A": [3], "Y": [6]}},
            "$ff": {"type": "$_DFF_P_", "port_directions": {"C": "input", "D": "input", "Q": "output"},
                    "connections": {"C": [2], "D": [4], "Q": [5]}},
            "$rd": {"type": "$memrd", "connections": {"ADDR": [3, 2], "DATA": [7], "EN": [3, 3, 3, 2]}},
            "u": {"type": "ext_cell", "connections": {"I": [6, "x", 2], "O": [4]}}
        },
        "netnames": {
            "$auto$hidden": {"hide_name": 1, "bits": [6]},
            "visible": {"hide_name": 0, "bits": [6]}
        }
    }}}"#;
    let design = parse_text("details", json, None).unwrap();
    let m = design.module(ModuleId(0));
    let names: Vec<&str> = m.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["a", "k", "o", "y", "visible", "n4", "n7"]);

    // Outputs driven by constants or by another port's bits get an assign.
    let assigns: Vec<(&str, &str, usize)> = m
        .assigns
        .iter()
        .map(|a| (a.lhs_expr.as_str(), a.rhs_expr.as_str(), a.rhs_nets.len()))
        .collect();
    assert_eq!(assigns, [("k", "2'b01", 0), ("y", "a", 1)]);

    let u = inst(m, "u");
    assert_eq!(conn(u, "I").expr, "{a[0], 1'bx, visible}");
    assert_eq!(conn(u, "O").expr, "n4");
    assert_eq!(conn(inst(m, "$rd"), "ADDR").expr, "{a[0], a[1]}");
    assert_eq!(conn(inst(m, "$rd"), "EN").expr, "{a[0], {3{a[1]}}}");
    let ext = design.module(u.module_id);
    assert_eq!(ext.kind, ModuleKind::BlackBox);
    assert!(ext.ports.iter().all(|p| p.dir == PortDir::InOut));
    assert_eq!(gate(&design, inst(m, "$n")), GateKind::Not);
    assert_eq!(gate(&design, inst(m, "$ff")), GateKind::Dff);
    assert_eq!(gate(&design, inst(m, "$rd")), GateKind::Mem);

    // The I pin concatenates two nets; route.rs draws their stubs on one row,
    // so only the symbols and the black-box box are checked here.
    let scene = layout_module(&design, ModuleId(0));
    assert_eq!(symbols(&scene).len(), 3);
    assert_eq!(boxes(&scene).len(), 3 + 1 + m.ports.len() + m.assigns.len());
}

// ---- top selection and errors ----

#[test]
fn top_option_selects_a_module_or_lists_available_ones() {
    let path = fixture("02_counter_rtl.json");
    let design = parse_yosys_json(&path, Some("inc_unit")).unwrap();
    assert_eq!(
        design.top_modules,
        vec![design.find_module("inc_unit").unwrap()]
    );

    let err = parse_yosys_json(&path, Some("nope"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("`nope`"), "{err}");
    assert!(
        err.contains("available modules: counter_top, inc_unit"),
        "{err}"
    );
}

#[test]
fn without_top_attribute_uninstantiated_modules_are_top() {
    let json = r#"{"modules": {
        "leaf": {"ports": {"i": {"direction": "input", "bits": [2]}}},
        "root": {"cells": {"u": {"type": "leaf", "connections": {"i": [2]}}}}
    }}"#;
    let design = parse_text("auto-top", json, None).unwrap();
    assert_eq!(
        design.top_modules,
        vec![design.find_module("root").unwrap()]
    );
}

#[test]
fn json_without_modules_is_an_error() {
    let err = parse_text("empty", r#"{"creator": "Yosys", "modules": {}}"#, None).unwrap_err();
    assert!(err.to_string().contains("contains no modules"), "{err}");
}

#[test]
fn run_yosys_without_yosys_on_path_fails_plainly() {
    // Re-run this test in a child process whose PATH holds no yosys.
    if std::env::var_os("SILILAND_TEST_NO_YOSYS").is_none() {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "run_yosys_without_yosys_on_path_fails_plainly",
                "--nocapture",
            ])
            .env("PATH", "/nonexistent-sililand-bin")
            .env("SILILAND_TEST_NO_YOSYS", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    let opts = ParseOptions {
        paths: vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/01_counter.v")],
        ..ParseOptions::default()
    };
    let err = run_yosys_verilog(&opts).unwrap_err().to_string();
    assert!(
        err.contains("`yosys`") && err.contains("not found on PATH"),
        "{err}"
    );
}

#[test]
#[ignore = "needs yosys on PATH"]
fn run_yosys_reads_paths_with_spaces_and_reports_failures() {
    let tmp = std::env::temp_dir();
    let tag = std::process::id();
    let inc = tmp.join(format!("sililand-inc-{tag}"));
    let src = tmp.join(format!("sililand src {tag}"));
    fs::create_dir_all(&inc).unwrap();
    fs::create_dir_all(&src).unwrap();
    fs::write(inc.join("defs.vh"), "`define MSB 3\n").unwrap();
    let file = src.join("my top.v");
    fs::write(
        &file,
        "`include \"defs.vh\"\n\
         module top(input [`MSB:0] a, output [`MSB:0] y);\n\
         `ifdef INVERT assign y = ~a; `else assign y = a + `STEP; `endif\n\
         endmodule\n",
    )
    .unwrap();
    let leftovers = || {
        fs::read_dir(&tmp)
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy()
                    .starts_with(&format!("sililand-yosys-{tag}-"))
            })
            .count()
    };
    let mut opts = ParseOptions {
        paths: vec![file.clone()],
        include_dirs: vec![inc.clone()],
        defines: vec![("INVERT".into(), None)],
        top: Some("top".into()),
    };
    let design = run_yosys_verilog(&opts).unwrap();
    let m = design.module(design.top_modules[0]);
    assert_eq!(m.name, "top");
    assert_eq!(m.ports.len(), 2);
    assert_eq!(gate(&design, &m.instances[0]), GateKind::Not);

    opts.defines = vec![("STEP".into(), Some("4'd2".into()))];
    let design = run_yosys_verilog(&opts).unwrap();
    let m = design.module(design.top_modules[0]);
    assert_eq!(gate(&design, &m.instances[0]), GateKind::Add);

    // Modules without a definition stay black-box cells.
    let uart = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/03_uart_multi");
    let uart_opts = ParseOptions {
        paths: ["uart_rx.v", "uart_tx.v", "uart_top.v"]
            .iter()
            .map(|f| uart.join(f))
            .collect(),
        include_dirs: vec![uart.join("inc")],
        ..ParseOptions::default()
    };
    let design = run_yosys_verilog(&uart_opts).unwrap();
    let top = design.module(design.top_modules[0]);
    assert_eq!(top.name, "uart_top");
    let fifo = inst(top, "u_tx_fifo");
    assert_eq!(fifo.module_name, "fifo_async_ip");
    assert_eq!(design.module(fifo.module_id).kind, ModuleKind::BlackBox);

    opts.paths = vec![src.join("missing file.v")];
    let err = run_yosys_verilog(&opts).unwrap_err().to_string();
    assert!(
        err.starts_with("yosys failed") && err.contains("missing file.v"),
        "{err}"
    );
    assert_eq!(leftovers(), 0);
    fs::remove_dir_all(&inc).unwrap();
    fs::remove_dir_all(&src).unwrap();
}

#[test]
fn sparse_bit_ids_give_the_same_design() {
    // Odd IDs moved far past the module's bit count take the sparse lookup.
    fn spread(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Array(items) => {
                for item in items {
                    match item.as_u64() {
                        Some(id) if id % 2 == 1 => *item = (id + (1 << 40)).into(),
                        _ => spread(item),
                    }
                }
            }
            serde_json::Value::Object(map) => map.values_mut().for_each(spread),
            _ => {}
        }
    }
    for name in ["01_alu_gates.json", "02_counter_rtl.json"] {
        let text = fs::read_to_string(fixture(name)).unwrap();
        let mut json: serde_json::Value = serde_json::from_str(&text).unwrap();
        spread(&mut json);
        let sparse = parse_text(&format!("sparse-{name}"), &json.to_string(), None).unwrap();
        assert_eq!(sparse, load(name), "{name}");
    }
}

#[test]
fn partial_port_alias_assigns_only_the_borrowed_bits() {
    let json = r#"{"modules": {"m": {"ports": {
        "a": {"direction": "input", "bits": [2, 3]},
        "y": {"direction": "output", "bits": [2, 9, "1", 3]}
    }}}}"#;
    let design = parse_text("partial-alias", json, None).unwrap();
    let m = design.module(ModuleId(0));
    let (a, y) = (m.find_net("a").unwrap(), m.find_net("y").unwrap());
    let assigns: Vec<(&str, &str, &[NetId], &[NetId])> = m
        .assigns
        .iter()
        .map(|e| {
            (
                e.lhs_expr.as_str(),
                e.rhs_expr.as_str(),
                e.lhs_nets.as_slice(),
                e.rhs_nets.as_slice(),
            )
        })
        .collect();
    // y[1] is y's own bit and stays out of every assign.
    assert_eq!(
        assigns,
        [
            ("y[0]", "a[0]", &[y][..], &[a][..]),
            ("y[3:2]", "{a[1], 1'b1}", &[y], &[a]),
        ]
    );
}

#[test]
fn synthesized_net_names_skip_taken_names() {
    let json = r#"{"modules": {"m": {
        "ports": {"n2": {"direction": "input", "bits": [3]}},
        "netnames": {"n2_1": {"hide_name": 0, "bits": [4]}},
        "cells": {"$c": {"type": "$_NOT_", "port_directions": {"A": "input", "Y": "output"},
                         "connections": {"A": [2], "Y": [4]}}}
    }}}"#;
    let design = parse_text("name-collision", json, None).unwrap();
    let m = design.module(ModuleId(0));
    let names: Vec<&str> = m.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["n2", "n2_1", "n2_2"]);
    let c = inst(m, "$c");
    assert_eq!(conn(c, "A").expr, "n2_2");
    assert_eq!(conn(c, "A").net_ids, [m.find_net("n2_2").unwrap()]);
    assert_eq!(conn(c, "Y").expr, "n2_1");
}

/// Temp files this process's yosys runs left behind.
fn yosys_leftovers() -> usize {
    let prefix = format!("sililand-yosys-{}-", std::process::id());
    fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with(&prefix)
        })
        .count()
}

#[test]
fn run_yosys_rejects_a_top_name_that_would_change_the_script() {
    let counter = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/01_counter.v");
    for top in [
        "top; shell",
        "a\\b",
        "-x",
        "",
        "a b",
        "a\tb",
        "t\"",
        "t'",
        "a\nb",
    ] {
        let opts = ParseOptions {
            paths: vec![counter.clone()],
            top: Some(top.into()),
            ..ParseOptions::default()
        };
        // Rejected before yosys is looked up, so the same with or without it.
        let err = run_yosys_verilog(&opts).unwrap_err().to_string();
        assert!(
            err.starts_with(&format!("yosys cannot take top module {top:?}")),
            "{top:?}: {err}"
        );
    }
    assert_eq!(yosys_leftovers(), 0);
}

#[test]
fn run_yosys_reports_a_directory_without_verilog_files() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("yosys_empty_dir");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join("notes.txt"), "not verilog").unwrap();
    let opts = ParseOptions {
        paths: vec![dir.clone()],
        ..ParseOptions::default()
    };
    let err = run_yosys_verilog(&opts).unwrap_err().to_string();
    assert_eq!(
        err,
        format!("no Verilog files (.v, .sv) in {}", dir.display())
    );
    assert_eq!(yosys_leftovers(), 0);
}
