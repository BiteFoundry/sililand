//! Liberty PG pins, supply and constant tie-offs in the schematic and the
//! mini P&R netlist, on synthetic designs linked to a synthetic library.

use std::sync::Arc;

use sililand::ir::{
    AssignEdge, CellLibrary, CellMeta, CellPinMeta, Design, DesignRef, GateKind, Instance,
    InstanceId, Module, ModuleId, ModuleKind, Net, NetId, NetKind, Port, PortConn, PortDir, PortId,
    SeqKind,
};
use sililand::pnr::Terminal;
use sililand::pnr::netlist::from_module;
use sililand::scene::{Aabb, Anchor, Primitive, Scene};
use sililand::schematic::{layout_module, layout_module_with_pg};
use smol_str::SmolStr;

use NetKind::{Supply0, Supply1, Wire};
use PortDir::{InOut, Input, Output};

const TOP: ModuleId = ModuleId(0);

// ---- synthetic library and design ----

/// A cell with signal pins `pins` followed by the `pg_pin`s VDD and VSS.
fn cell(name: &str, gate_kind: GateKind, pins: &[(&str, PortDir)]) -> CellMeta {
    let pin = |name: &str, dir, is_pg| CellPinMeta {
        name: name.into(),
        dir,
        is_pg,
        is_clock: name == "CK",
        is_reset: false,
        is_scan: false,
        function: None,
        capacitance_pf: None,
    };
    let signals = pins.iter().map(|&(n, d)| pin(n, d, false));
    let pg = ["VDD", "VSS"].into_iter().map(|n| pin(n, InOut, true));
    CellMeta {
        name: name.into(),
        area: Some(1.0),
        gate_kind,
        seq: (gate_kind == GateKind::Dff).then_some(SeqKind::FlipFlop),
        pins: signals.chain(pg).collect(),
    }
}

fn library() -> CellLibrary {
    let two_in = [("A", Input), ("B", Input), ("Y", Output)];
    let cells = [
        cell("INV_X1", GateKind::Not, &[("A", Input), ("Y", Output)]),
        cell("NAND2_X1", GateKind::Nand, &two_in),
        cell("XOR2_X1", GateKind::Xor, &two_in),
        cell(
            "DFFR_X1",
            GateKind::Dff,
            &[("CK", Input), ("D", Input), ("RN", Input), ("Q", Output)],
        ),
        cell("TAP_X1", GateKind::Other, &[]),
    ];
    let cells = cells.into_iter().map(|c| (c.name.clone(), c)).collect();
    CellLibrary { cells }
}

fn module(id: u32, name: &str, kind: ModuleKind) -> Module {
    Module {
        id: ModuleId(id),
        name: name.into(),
        kind,
        params: vec![],
        ports: vec![],
        instances: vec![],
        nets: vec![],
        assigns: vec![],
        source_span: None,
    }
}

/// An undefined leaf with the ports of library cell `name` (all inout until
/// the library is applied), or none when the library lacks it.
fn leaf(id: u32, name: &str) -> Module {
    let mut m = module(id, name, ModuleKind::BlackBox);
    for (k, pin) in library()
        .get(name)
        .into_iter()
        .flat_map(|c| &c.pins)
        .enumerate()
    {
        m.ports.push(Port {
            id: PortId(k as u32),
            name: pin.name.clone(),
            dir: InOut,
            range: None,
            net_id: None,
        });
    }
    m
}

fn add_net(m: &mut Module, name: &str, kind: NetKind, is_port: bool) -> NetId {
    let id = NetId(m.nets.len() as u32);
    m.nets.push(Net {
        id,
        name: name.into(),
        range: None,
        is_port,
        kind,
    });
    id
}

fn add_port(m: &mut Module, name: &str, dir: PortDir, kind: NetKind) -> PortId {
    let net_id = Some(add_net(m, name, kind, true));
    let id = PortId(m.ports.len() as u32);
    m.ports.push(Port {
        id,
        name: name.into(),
        dir,
        range: None,
        net_id,
    });
    id
}

fn net(m: &Module, name: &str) -> NetId {
    m.find_net(name).unwrap()
}

/// Connections `(pin, expr)`, positional where `pin` is `None`; `expr`
/// names nets (`{a, b}` for several), a constant, or nothing.
fn push_inst(m: &mut Module, name: &str, child: &Module, conns: &[(Option<&str>, &str)]) {
    let connections = (conns.iter().enumerate())
        .map(|(i, &(pin, expr))| PortConn {
            port_name: pin.map(SmolStr::from),
            port_index: i,
            expr: expr.into(),
            net_ids: (expr.trim_matches(['{', '}']).split(','))
                .filter_map(|n| m.find_net(n.trim()))
                .collect(),
        })
        .collect();
    m.instances.push(Instance {
        id: InstanceId(m.instances.len() as u32),
        name: name.into(),
        module_name: child.name.clone(),
        module_id: child.id,
        connections,
        source_span: None,
    });
}

fn add_inst(m: &mut Module, name: &str, child: &Module, conns: &[(&str, &str)]) {
    let conns: Vec<_> = conns.iter().map(|&(p, e)| (Some(p), e)).collect();
    push_inst(m, name, child, &conns);
}

fn add_assign(m: &mut Module, lhs: &str, rhs: &[&str]) {
    let edge = AssignEdge {
        lhs_nets: vec![net(m, lhs)],
        rhs_nets: rhs.iter().map(|n| net(m, n)).collect(),
        lhs_expr: lhs.into(),
        rhs_expr: rhs.join(", ").into(),
    };
    m.assigns.push(edge);
}

/// `top` and its children (ids from 1), linked to the library when `lib`.
fn design(top: Module, children: Vec<Module>, lib: bool) -> Design {
    let mut design = Design {
        top_modules: vec![TOP],
        modules: [top].into_iter().chain(children).collect(),
        diagnostics: vec![],
        cell_lib: None,
        pin_hints: None,
    };
    if lib {
        design.apply_cell_library(Arc::new(library()));
    }
    design
}

/// `a` -> INV -> NAND (with `b`) -> `y`, both cells on internal VDD/VSS;
/// the inverter is connected by position.
fn gate_pair() -> Design {
    let mut top = module(0, "top", ModuleKind::UserModule);
    add_port(&mut top, "a", Input, Wire);
    add_port(&mut top, "b", Input, Wire);
    add_port(&mut top, "y", Output, Wire);
    add_net(&mut top, "n1", Wire, false);
    add_net(&mut top, "VDD", Supply1, false);
    add_net(&mut top, "VSS", Supply0, false);
    let (inv, nand) = (leaf(1, "INV_X1"), leaf(2, "NAND2_X1"));
    let positional = ["a", "n1", "VDD", "VSS"].map(|e| (None, e));
    push_inst(&mut top, "u1", &inv, &positional);
    add_inst(
        &mut top,
        "u2",
        &nand,
        &[
            ("A", "n1"),
            ("B", "b"),
            ("Y", "y"),
            ("VDD", "VDD"),
            ("VSS", "VSS"),
        ],
    );
    design(top, vec![inv, nand], true)
}

// ---- scene queries ----

fn instance_box(scene: &Scene, k: u32) -> Aabb {
    scene
        .items
        .iter()
        .find(|item| {
            item.design_ref == Some(DesignRef::Instance(TOP, InstanceId(k)))
                && matches!(
                    item.primitive,
                    Primitive::Rect { .. } | Primitive::Symbol(_)
                )
        })
        .unwrap()
        .bounds()
}

fn port_box(scene: &Scene, k: u32) -> Aabb {
    let r = Some(DesignRef::Port(TOP, PortId(k)));
    scene
        .items
        .iter()
        .find(|item| item.design_ref == r)
        .unwrap()
        .bounds()
}

/// Left and right pin rows of gate symbol `k`.
fn symbol_rows(scene: &Scene, k: u32) -> (usize, usize) {
    let r = Some(DesignRef::Instance(TOP, InstanceId(k)));
    scene
        .items
        .iter()
        .find_map(|item| match &item.primitive {
            Primitive::Symbol(sym) if item.design_ref == r => {
                Some((sym.pin_ys_left.len(), sym.pin_ys_right.len()))
            }
            _ => None,
        })
        .unwrap()
}

fn net_lines(scene: &Scene, n: NetId) -> Vec<&[sililand::scene::Point]> {
    let r = Some(DesignRef::Net(TOP, n));
    scene
        .items
        .iter()
        .filter(|item| item.design_ref == r)
        .filter_map(|item| match &item.primitive {
            Primitive::Polyline { points, .. } => Some(points.as_slice()),
            _ => None,
        })
        .collect()
}

/// Whether a wire of `n` ends on a pin of box `b`; `right` picks the side.
fn wired(scene: &Scene, n: NetId, b: Aabb, right: bool) -> bool {
    let x = if right { b.max_x } else { b.min_x };
    net_lines(scene, n)
        .iter()
        .flat_map(|line| line.iter())
        .any(|p| p.x == x && p.y > b.min_y && p.y < b.max_y)
}

/// Anchors of every label reading `text`.
fn anchors(scene: &Scene, text: &str) -> Vec<Anchor> {
    scene
        .items
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Label {
                text: t, anchor, ..
            } if t == text => Some(*anchor),
            _ => None,
        })
        .collect()
}

// ---- schematic ----

/// Hidden PG pins leave the same scene as a netlist without them; shown, the
/// VDD and VSS pins of both cells get labels and wires between the cells.
#[test]
fn pg_pins_hide_by_default_and_wire_both_cells_when_shown() {
    let design = gate_pair();
    let top = design.module(TOP);
    let hidden = layout_module_with_pg(&design, TOP, false);
    let shown = layout_module_with_pg(&design, TOP, true);
    assert_eq!(hidden, layout_module(&design, TOP));
    let mut stripped = design.clone();
    for inst in &mut stripped.modules[0].instances {
        inst.connections
            .retain(|c| c.expr != "VDD" && c.expr != "VSS");
    }
    assert_eq!(hidden, layout_module(&stripped, TOP));

    assert_eq!(symbol_rows(&hidden, 0), (1, 1));
    assert_eq!(symbol_rows(&hidden, 1), (2, 1));
    let total = |(l, r): (usize, usize)| l + r;
    assert_eq!(total(symbol_rows(&shown, 0)), 4);
    assert_eq!(total(symbol_rows(&shown, 1)), 5);

    let (u1, u2) = (instance_box(&shown, 0), instance_box(&shown, 1));
    for pg in ["VDD", "VSS"] {
        let n = net(top, pg);
        assert!(net_lines(&hidden, n).is_empty(), "{pg} wired while hidden");
        assert!(anchors(&hidden, pg).is_empty());
        assert_eq!(anchors(&shown, pg).len(), 2, "{pg} labels");
        let on = |b| wired(&shown, n, b, false) || wired(&shown, n, b, true);
        assert!(on(u1) && on(u2), "{pg} does not join both cells");
    }
    // The signals are wired the same way in both modes.
    for scene in [&hidden, &shown] {
        let (u1, u2) = (instance_box(scene, 0), instance_box(scene, 1));
        assert!(wired(scene, net(top, "n1"), u1, true));
        assert!(wired(scene, net(top, "n1"), u2, false));
        assert!(u1.max_x < u2.min_x);
    }
}

/// A tap cell with only PG pins keeps none while hidden; the black box and
/// the inverter after it still get their own pins and sides.
#[test]
fn pg_only_cell_before_signal_cells_keeps_pin_slices_aligned() {
    let mut top = module(0, "top", ModuleKind::UserModule);
    add_port(&mut top, "a", Input, Wire);
    add_port(&mut top, "y", Output, Wire);
    add_net(&mut top, "n1", Wire, false);
    add_net(&mut top, "VDD", Supply1, false);
    add_net(&mut top, "VSS", Supply0, false);
    let (tap, ext, inv) = (leaf(1, "TAP_X1"), leaf(2, "ext"), leaf(3, "INV_X1"));
    add_inst(&mut top, "u0", &tap, &[("VDD", "VDD"), ("VSS", "VSS")]);
    add_inst(&mut top, "u1", &ext, &[("p", "a"), ("q", "n1")]);
    add_inst(
        &mut top,
        "u2",
        &inv,
        &[("A", "n1"), ("Y", "y"), ("VDD", "VDD"), ("VSS", "VSS")],
    );
    let design = design(top, vec![tap, ext, inv], true);
    let top = design.module(TOP);

    for show_pg in [false, true] {
        let scene = layout_module_with_pg(&design, TOP, show_pg);
        let rows = symbol_rows(&scene, 0);
        assert_eq!(rows.0 + rows.1, if show_pg { 2 } else { 0 });
        let (u1, u2) = (instance_box(&scene, 1), instance_box(&scene, 2));
        assert_eq!(anchors(&scene, "p"), [Anchor::Left]);
        assert_eq!(anchors(&scene, "q"), [Anchor::Right]);
        assert!(wired(&scene, net(top, "a"), u1, false));
        assert!(wired(&scene, net(top, "n1"), u1, true));
        assert!(wired(&scene, net(top, "n1"), u2, false));
        assert!(wired(&scene, net(top, "y"), u2, true));
        let (a, y) = (port_box(&scene, 0), port_box(&scene, 1));
        let xs = [a, u1, u2, y];
        assert!(xs.windows(2).all(|w| w[0].max_x < w[1].min_x), "{xs:?}");
    }
    let hidden = layout_module(&design, TOP);
    assert_eq!(symbol_rows(&hidden, 2), (1, 1));
}

/// Signal inputs on internal supplies read `B=VSS` on the left in both
/// modes; a supply port stays wired and so does a pin mixing a signal in.
#[test]
fn signal_pins_on_internal_supplies_tie_off_left_in_both_modes() {
    let mut top = module(0, "top", ModuleKind::UserModule);
    add_port(&mut top, "a", Input, Wire);
    add_port(&mut top, "y", Output, Wire);
    add_port(&mut top, "y2", Output, Wire);
    add_port(&mut top, "vddp", InOut, Supply1);
    add_net(&mut top, "n1", Wire, false);
    add_net(&mut top, "VDD", Supply1, false);
    add_net(&mut top, "VSS", Supply0, false);
    let nand = leaf(1, "NAND2_X1");
    let pg = [("VDD", "VDD"), ("VSS", "VSS")];
    let with_pg = |pins: &[(&'static str, &'static str)]| [pins, &pg].concat();
    add_inst(
        &mut top,
        "u1",
        &nand,
        &with_pg(&[("A", "a"), ("B", "VSS"), ("Y", "n1")]),
    );
    add_inst(
        &mut top,
        "u2",
        &nand,
        &with_pg(&[("A", "n1"), ("B", "vddp"), ("Y", "y")]),
    );
    add_inst(
        &mut top,
        "u3",
        &nand,
        &with_pg(&[("A", "{n1, VSS}"), ("B", "VDD"), ("Y", "y2")]),
    );
    let design = design(top, vec![nand], true);
    let top = design.module(TOP);

    for show_pg in [false, true] {
        let scene = layout_module_with_pg(&design, TOP, show_pg);
        assert_eq!(
            anchors(&scene, "B=VSS"),
            [Anchor::Left],
            "show_pg {show_pg}"
        );
        assert_eq!(
            anchors(&scene, "B=VDD"),
            [Anchor::Left],
            "show_pg {show_pg}"
        );
        let u2 = instance_box(&scene, 1);
        assert!(wired(&scene, net(top, "vddp"), u2, false));
        // u3's A keeps both of its nets (two rows) next to the B tie-off.
        let (left, _) = symbol_rows(&scene, 2);
        assert_eq!(left, 3);
        assert!(wired(
            &scene,
            net(top, "n1"),
            instance_box(&scene, 2),
            false
        ));
    }
    let hidden = layout_module(&design, TOP);
    assert_eq!(symbol_rows(&hidden, 0), (2, 1));
    assert!(net_lines(&hidden, net(top, "VDD")).is_empty());
}

/// Without a library, constant inputs of a black box sit on the left, an
/// empty connection stays a plain pin, and cell-named PG pins stay visible.
#[test]
fn constant_pins_sit_left_and_pg_names_stay_without_a_library() {
    let mut top = module(0, "top", ModuleKind::UserModule);
    add_port(&mut top, "y", Output, Wire);
    add_port(&mut top, "y2", Output, Wire);
    add_net(&mut top, "pwr", Wire, false);
    let (ext, inv) = (leaf(1, "ext"), leaf(2, "INV_X1"));
    let conns = [
        ("A", "1'b0"),
        ("B", "1'b1"),
        ("C", ""),
        ("Y", "y"),
        ("VDD", "pwr"),
    ];
    add_inst(&mut top, "u0", &ext, &conns);
    add_inst(
        &mut top,
        "u1",
        &inv,
        &[("A", "1'b1"), ("Y", "y2"), ("VDD", "pwr")],
    );
    let design = design(top, vec![ext, inv], false);
    let top = design.module(TOP);
    assert!(design.cell_lib.is_none());

    let scene = layout_module(&design, TOP);
    assert_eq!(anchors(&scene, "A=1'b0"), [Anchor::Left]);
    assert_eq!(anchors(&scene, "B=1'b1"), [Anchor::Left]);
    assert_eq!(anchors(&scene, "A=1'b1"), [Anchor::Left]);
    assert_eq!(anchors(&scene, "C"), [Anchor::Right]);
    assert!(wired(&scene, net(top, "y"), instance_box(&scene, 0), true));
    assert_eq!(anchors(&scene, "VDD").len(), 2);
    assert!(!net_lines(&scene, net(top, "pwr")).is_empty());
    assert_eq!(scene, layout_module_with_pg(&design, TOP, true));
}

/// `y = DFFR(XOR(a, y))` with Liberty cells: the register leaves the column
/// order after the XOR it feeds, and its output still wires back.
#[test]
fn liberty_register_feedback_leaves_the_column_order_but_keeps_its_wire() {
    let mut top = module(0, "top", ModuleKind::UserModule);
    add_port(&mut top, "clk", Input, Wire);
    add_port(&mut top, "a", Input, Wire);
    add_port(&mut top, "y", Output, Wire);
    add_net(&mut top, "n0", Wire, false);
    add_net(&mut top, "VDD", Supply1, false);
    add_net(&mut top, "VSS", Supply0, false);
    let (dff, xor) = (leaf(1, "DFFR_X1"), leaf(2, "XOR2_X1"));
    let pg = [("VDD", "VDD"), ("VSS", "VSS")];
    let reg = [("CK", "clk"), ("D", "n0"), ("RN", "VDD"), ("Q", "y")];
    add_inst(&mut top, "u_r", &dff, &[&reg[..], &pg].concat());
    add_inst(
        &mut top,
        "u_x",
        &xor,
        &[&[("A", "a"), ("B", "y"), ("Y", "n0")], &pg[..]].concat(),
    );
    let design = design(top, vec![dff, xor], true);
    let top = design.module(TOP);
    assert_eq!(
        design.module(ModuleId(1)).kind,
        ModuleKind::PrimitiveGate(GateKind::Dff)
    );

    for show_pg in [false, true] {
        let scene = layout_module_with_pg(&design, TOP, show_pg);
        let (u_r, u_x) = (instance_box(&scene, 0), instance_box(&scene, 1));
        let y_port = port_box(&scene, 2);
        assert!(
            u_x.max_x < u_r.min_x && u_r.max_x < y_port.min_x,
            "show_pg {show_pg}"
        );
        assert!(wired(&scene, net(top, "y"), u_x, false));
        assert!(wired(&scene, net(top, "y"), u_r, true));
        assert_eq!(anchors(&scene, "RN=VDD"), [Anchor::Left]);
    }
}

// ---- mini P&R ----

/// PG pins (here on plain wires, as a Yosys netlist leaves them) and internal
/// supply nets get no cell pins, from instances or `assign`s, so they neither
/// route nor widen cells or shift signal pins; a supply port stays.
#[test]
fn pnr_netlist_drops_pg_pins_and_internal_supply_nets() {
    let mut top = module(0, "top", ModuleKind::UserModule);
    add_port(&mut top, "a", Input, Wire);
    add_port(&mut top, "y", Output, Wire);
    add_port(&mut top, "r0", Output, Wire);
    add_port(&mut top, "r1", Output, Wire);
    add_port(&mut top, "vddp", InOut, Supply1);
    add_net(&mut top, "n1", Wire, false);
    add_net(&mut top, "VDD", Supply1, false);
    add_net(&mut top, "VSS", Supply0, false);
    add_net(&mut top, "pwr", Wire, false);
    add_net(&mut top, "gnd", Wire, false);
    let (inv, nand) = (leaf(1, "INV_X1"), leaf(2, "NAND2_X1"));
    let pg = [("VDD", "pwr"), ("VSS", "gnd")];
    add_inst(
        &mut top,
        "u1",
        &inv,
        &[&[("A", "a"), ("Y", "n1")], &pg[..]].concat(),
    );
    add_inst(
        &mut top,
        "u2",
        &nand,
        &[&[("A", "VSS"), ("B", "n1"), ("Y", "y")], &pg[..]].concat(),
    );
    add_assign(&mut top, "r0", &["VSS", "VDD", "n1"]);
    add_assign(&mut top, "r1", &["vddp"]);
    let design = design(top, vec![inv, nand], true);
    let top = design.module(TOP);

    let nl = from_module(&design, TOP);
    let names: Vec<&str> = nl.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["a", "y", "r0", "r1", "vddp", "n1"]);
    for n in &nl.nets {
        assert_eq!(top.net(n.original_net).name, n.name);
    }
    assert_eq!(nl.cells.len(), 4);
    let pins_of = |cell_idx: usize| -> Vec<(i32, i32)> {
        let on_cell =
            |t: &&Terminal| matches!(t, Terminal::CellPin { cell_idx: c, .. } if *c == cell_idx);
        let offset = |t: &Terminal| match *t {
            Terminal::CellPin {
                offset_x, offset_y, ..
            } => (offset_x, offset_y),
            Terminal::IoPin { .. } => unreachable!(),
        };
        let pins = nl
            .nets
            .iter()
            .flat_map(|n| n.terminals.iter().filter(on_cell));
        pins.map(offset).collect()
    };
    // The NAND's B is its first and only input; its A sat on VSS.
    let n1 = nl.nets.iter().find(|n| n.name == "n1").unwrap();
    assert!(n1.terminals.contains(&Terminal::CellPin {
        cell_idx: 1,
        offset_x: 1,
        offset_y: 0,
    }));
    assert_eq!(pins_of(0).len(), 2);
    assert_eq!(pins_of(1).len(), 2);
    // assign r0 = {VSS, VDD, n1} keeps one input and the buffer width.
    assert_eq!(pins_of(2).len(), 2);
    assert_eq!(nl.cells[2].width, 4);
    let vddp = nl.nets.iter().find(|n| n.name == "vddp").unwrap();
    assert!(matches!(vddp.terminals[0], Terminal::IoPin { .. }));
    assert_eq!(vddp.terminals.len(), 2);
}
