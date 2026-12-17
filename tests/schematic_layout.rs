use std::path::Path;

use sililand::ir::{
    AssignEdge, BitRange, Design, DesignRef, GateKind, Instance, InstanceId, Module, ModuleId,
    ModuleKind, Net, NetId, NetKind, Port, PortConn, PortDir, PortId,
};
use sililand::scene::{Aabb, Anchor, LayerId, MarkerKind, Point, Primitive, Scene};
use sililand::schematic::layout_module;
use sililand::tui::LoadConfig;
use smol_str::SmolStr;

// ---- synthetic design builder ----

fn range(width: i32) -> Option<BitRange> {
    (width > 1).then(|| BitRange::numeric(width - 1, 0))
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

fn add_net(m: &mut Module, name: &str, width: i32, is_port: bool) -> NetId {
    let id = NetId(m.nets.len() as u32);
    m.nets.push(Net {
        id,
        name: name.into(),
        range: range(width),
        is_port,
        kind: NetKind::Wire,
    });
    id
}

fn add_port(m: &mut Module, name: &str, dir: PortDir, width: i32) -> PortId {
    let net_id = Some(add_net(m, name, width, true));
    let id = PortId(m.ports.len() as u32);
    m.ports.push(Port {
        id,
        name: name.into(),
        dir,
        range: range(width),
        net_id,
    });
    id
}

fn net(m: &Module, name: &str) -> NetId {
    m.find_net(name).unwrap()
}

/// `conns`: (port name or None for positional, net name).
fn add_inst(
    m: &mut Module,
    name: &str,
    child: &Module,
    conns: &[(Option<&str>, &str)],
) -> InstanceId {
    let id = InstanceId(m.instances.len() as u32);
    let connections = conns
        .iter()
        .enumerate()
        .map(|(i, (port, n))| PortConn {
            port_name: port.map(SmolStr::from),
            port_index: i,
            expr: (*n).into(),
            net_ids: vec![net(m, n)],
        })
        .collect();
    m.instances.push(Instance {
        id,
        name: name.into(),
        module_name: child.name.clone(),
        module_id: child.id,
        connections,
        source_span: None,
    });
    id
}

fn add_assign(m: &mut Module, lhs: &str, rhs: &[&str], rhs_expr: &str) {
    let edge = AssignEdge {
        lhs_nets: vec![net(m, lhs)],
        rhs_nets: rhs.iter().map(|n| net(m, n)).collect(),
        lhs_expr: lhs.into(),
        rhs_expr: rhs_expr.into(),
    };
    m.assigns.push(edge);
}

/// Mirrors fixtures/verilog/02_alu_hier.v: decoder -> regfile -> alu_core with
/// the ALU result fed back into the register file. With `decoder_blackbox`
/// the decoder has no definition (no ports, positional pins).
fn alu_design(decoder_blackbox: bool) -> Design {
    use PortDir::{Input, Output};
    let mut dec = module(
        1,
        "decoder",
        if decoder_blackbox {
            ModuleKind::BlackBox
        } else {
            ModuleKind::UserModule
        },
    );
    if !decoder_blackbox {
        for (name, dir, w) in [
            ("instr", Input, 32),
            ("alu_op", Output, 4),
            ("rs1", Output, 5),
            ("rs2", Output, 5),
            ("rd", Output, 5),
            ("reg_we", Output, 1),
        ] {
            add_port(&mut dec, name, dir, w);
        }
    }
    let mut rf = module(2, "regfile", ModuleKind::UserModule);
    for (name, dir, w) in [
        ("clk", Input, 1),
        ("we", Input, 1),
        ("rs1", Input, 5),
        ("rs2", Input, 5),
        ("rd", Input, 5),
        ("wdata", Input, 32),
        ("rdata1", Output, 32),
        ("rdata2", Output, 32),
    ] {
        add_port(&mut rf, name, dir, w);
    }
    let mut alu = module(3, "alu_core", ModuleKind::UserModule);
    for (name, dir, w) in [
        ("op", Input, 4),
        ("a", Input, 32),
        ("b", Input, 32),
        ("y", Output, 32),
        ("zero", Output, 1),
    ] {
        add_port(&mut alu, name, dir, w);
    }

    let mut top = module(0, "alu_top", ModuleKind::UserModule);
    add_port(&mut top, "clk", Input, 1);
    add_port(&mut top, "instr", Input, 32);
    add_port(&mut top, "result_out", Output, 32);
    add_port(&mut top, "zero_flag", Output, 1);
    for (name, w) in [
        ("alu_op", 4),
        ("rs1", 5),
        ("rs2", 5),
        ("rd", 5),
        ("reg_we", 1),
        ("op_a", 32),
        ("op_b", 32),
        ("alu_result", 32),
    ] {
        add_net(&mut top, name, w, false);
    }
    let positional: Vec<(Option<&str>, &str)> = ["instr", "alu_op", "rs1", "rs2", "rd", "reg_we"]
        .iter()
        .map(|n| (None, *n))
        .collect();
    add_inst(&mut top, "u_dec", &dec, &positional);
    add_inst(
        &mut top,
        "u_rf",
        &rf,
        &[
            (Some("clk"), "clk"),
            (Some("we"), "reg_we"),
            (Some("rs1"), "rs1"),
            (Some("rs2"), "rs2"),
            (Some("rd"), "rd"),
            (Some("wdata"), "alu_result"),
            (Some("rdata1"), "op_a"),
            (Some("rdata2"), "op_b"),
        ],
    );
    add_inst(
        &mut top,
        "u_alu",
        &alu,
        &[
            (Some("op"), "alu_op"),
            (Some("a"), "op_a"),
            (Some("b"), "op_b"),
            (Some("y"), "alu_result"),
            (Some("zero"), "zero_flag"),
        ],
    );
    add_assign(&mut top, "result_out", &["alu_result"], "alu_result");

    Design {
        top_modules: vec![ModuleId(0)],
        modules: vec![top, dec, rf, alu],
        diagnostics: vec![],
        cell_lib: None,
        pin_hints: None,
    }
}

fn ports_only_design(with_assign: bool) -> Design {
    let mut m = module(0, "glue", ModuleKind::UserModule);
    add_port(&mut m, "a", PortDir::Input, 1);
    add_port(&mut m, "b", PortDir::Input, 8);
    add_port(&mut m, "y", PortDir::Output, 1);
    add_port(&mut m, "pad", PortDir::InOut, 1);
    if with_assign {
        add_assign(&mut m, "y", &["a", "b"], "a & |b");
    }
    Design {
        top_modules: vec![ModuleId(0)],
        modules: vec![m],
        diagnostics: vec![],
        cell_lib: None,
        pin_hints: None,
    }
}

/// `clk` and `a` in, `y` out: `y = dff(xor(a, y))` with a chain of `bufs`
/// buffers between the xor and the register, whose clock the first port
/// drives. Instances: the register, the xor, then the buffers.
fn register_loop(bufs: usize) -> Design {
    use PortDir::{Input, Output};
    let mut dff = module(1, "dff", ModuleKind::PrimitiveGate(GateKind::Dff));
    let mut xor = module(2, "xor", ModuleKind::PrimitiveGate(GateKind::Xor));
    let mut buf = module(3, "buf", ModuleKind::UserModule);
    for (m, ports) in [
        (
            &mut dff,
            [("CLK", Input), ("D", Input), ("Q", Output)].as_slice(),
        ),
        (&mut xor, &[("A", Input), ("B", Input), ("Y", Output)]),
        (&mut buf, &[("a", Input), ("y", Output)]),
    ] {
        for &(name, dir) in ports {
            add_port(m, name, dir, 1);
        }
    }
    let mut top = module(0, "loop", ModuleKind::UserModule);
    add_port(&mut top, "clk", Input, 1);
    add_port(&mut top, "a", Input, 1);
    add_port(&mut top, "y", Output, 1);
    for k in 0..=bufs {
        add_net(&mut top, &format!("n{k}"), 1, false);
    }
    // Net n_k of the chain; clk, a and y are nets 0, 1 and 2.
    let n = |k: usize| NetId(3 + k as u32);
    let conns = |pins: &[(&str, NetId)]| {
        (pins.iter().enumerate())
            .map(|(i, &(port, net))| PortConn {
                port_name: Some(port.into()),
                port_index: i,
                expr: port.into(),
                net_ids: vec![net],
            })
            .collect()
    };
    let cells = [
        (
            "u_r",
            &dff,
            conns(&[("CLK", NetId(0)), ("D", n(bufs)), ("Q", NetId(2))]),
        ),
        (
            "u_x",
            &xor,
            conns(&[("A", NetId(1)), ("B", NetId(2)), ("Y", n(0))]),
        ),
    ];
    let chain = (0..bufs).map(|k| {
        (
            format!("u{k}"),
            &buf,
            conns(&[("a", n(k)), ("y", n(k + 1))]),
        )
    });
    let cells = (cells
        .into_iter()
        .map(|(name, m, c)| (name.to_string(), m, c)))
    .chain(chain);
    for (k, (name, child, connections)) in cells.enumerate() {
        top.instances.push(Instance {
            id: InstanceId(k as u32),
            name: name.into(),
            module_name: child.name.clone(),
            module_id: child.id,
            connections,
            source_span: None,
        });
    }
    Design {
        top_modules: vec![ModuleId(0)],
        modules: vec![top, dff, xor, buf],
        diagnostics: vec![],
        cell_lib: None,
        pin_hints: None,
    }
}

// ---- scene queries ----

/// Box bounds of every instance (rects and gate symbols), by instance index.
fn instance_boxes(scene: &Scene, count: usize) -> Vec<Aabb> {
    let mut boxes = vec![None; count];
    for item in &scene.items {
        if let (Some(DesignRef::Instance(_, id)), Primitive::Rect { .. } | Primitive::Symbol(_)) =
            (item.design_ref, &item.primitive)
        {
            boxes[id.0 as usize] = Some(item.bounds());
        }
    }
    boxes.into_iter().map(Option::unwrap).collect()
}

fn rects(scene: &Scene) -> Vec<(Option<DesignRef>, Aabb, bool)> {
    scene
        .items
        .iter()
        .filter_map(|item| match item.primitive {
            Primitive::Rect { double_border, .. } => {
                Some((item.design_ref, item.bounds(), double_border))
            }
            _ => None,
        })
        .collect()
}

fn rect_of(scene: &Scene, r: DesignRef) -> (Aabb, bool) {
    rects(scene)
        .into_iter()
        .find(|(d, ..)| *d == Some(r))
        .map(|(_, b, double)| (b, double))
        .unwrap()
}

fn net_segments(scene: &Scene, n: NetId) -> Vec<(Point, Point, LayerId, bool)> {
    scene
        .items
        .iter()
        .filter(|item| matches!(item.design_ref, Some(DesignRef::Net(_, id)) if id == n))
        .filter_map(|item| match &item.primitive {
            Primitive::Polyline { points, is_bus, .. } => Some(
                points
                    .windows(2)
                    .map(|w| (w[0], w[1], item.layer, *is_bus))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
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

fn markers(scene: &Scene, kind: MarkerKind) -> usize {
    scene
        .items
        .iter()
        .filter(|item| matches!(item.primitive, Primitive::Marker { kind: k, .. } if k == kind))
        .count()
}

fn assert_no_overlapping_rects(scene: &Scene) {
    let rs = rects(scene);
    for (i, (_, a, _)) in rs.iter().enumerate() {
        for (_, b, _) in &rs[i + 1..] {
            let overlap =
                a.min_x < b.max_x && b.min_x < a.max_x && a.min_y < b.max_y && b.min_y < a.max_y;
            assert!(!overlap, "rects overlap: {a:?} {b:?}");
        }
    }
}

fn assert_orthogonal(scene: &Scene) {
    for item in &scene.items {
        if let Primitive::Polyline { points, .. } = &item.primitive {
            assert!(points.len() >= 2);
            for w in points.windows(2) {
                let (dx, dy) = (w[1].x - w[0].x, w[1].y - w[0].y);
                assert!(
                    dx == 0.0 || dy == 0.0,
                    "diagonal segment {:?} -> {:?}",
                    w[0],
                    w[1]
                );
                assert!(dx != 0.0 || dy != 0.0, "zero-length segment at {:?}", w[0]);
            }
        }
    }
}

/// Wires of different nets never run on top of each other and no wire
/// enters a box (stubs end on the box border).
fn assert_wires_clean(scene: &Scene) {
    let segs: Vec<(DesignRef, Point, Point)> = scene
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
        .collect();
    let boxes: Vec<Aabb> = rects(scene).into_iter().map(|r| r.1).collect();
    let span = |a: f64, b: f64| (a.min(b), a.max(b));
    for (i, &(net1, a1, b1)) in segs.iter().enumerate() {
        let ((x0, x1), (y0, y1)) = (span(a1.x, b1.x), span(a1.y, b1.y));
        for r in &boxes {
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

// ---- tests ----

#[test]
fn ports_only_module_places_inputs_left_and_outputs_right() {
    let design = ports_only_design(false);
    let scene = layout_module(&design, ModuleId(0));
    let m = design.module(ModuleId(0));
    let port = |name: &str| {
        rect_of(
            &scene,
            DesignRef::Port(ModuleId(0), m.find_port(name).unwrap()),
        )
        .0
    };

    assert_eq!(rects(&scene).len(), 4);
    for input in ["a", "b"] {
        for output in ["y", "pad"] {
            assert!(
                port(input).max_x < port(output).min_x,
                "{input} should be left of {output}"
            );
        }
    }
    assert!(
        scene
            .items
            .iter()
            .all(|i| !matches!(i.primitive, Primitive::Polyline { .. }))
    );
    assert_eq!(markers(&scene, MarkerKind::PortIn), 2);
    assert_eq!(markers(&scene, MarkerKind::PortOut), 1);
    assert_eq!(markers(&scene, MarkerKind::PortInOut), 1);
    assert_no_overlapping_rects(&scene);
}

#[test]
fn assign_only_module_connects_ports_through_assign_box() {
    let design = ports_only_design(true);
    let scene = layout_module(&design, ModuleId(0));
    let m = design.module(ModuleId(0));

    let (assign_box, _) = rect_of(&scene, DesignRef::Net(ModuleId(0), net(m, "y")));
    assert!(labels(&scene).contains(&"y = a & |b".to_string()));
    for name in ["a", "b", "y"] {
        assert!(
            !net_segments(&scene, net(m, name)).is_empty(),
            "net {name} has no wire"
        );
    }
    // b is an 8-bit bus: drawn on the bus layer with its width label.
    assert!(
        net_segments(&scene, net(m, "b"))
            .iter()
            .all(|s| s.2 == LayerId::BUSES && s.3)
    );
    assert!(
        net_segments(&scene, net(m, "a"))
            .iter()
            .all(|s| s.2 == LayerId::WIRES && !s.3)
    );
    assert!(labels(&scene).contains(&"[7:0]".to_string()));
    let a = rect_of(
        &scene,
        DesignRef::Port(ModuleId(0), m.find_port("a").unwrap()),
    )
    .0;
    let y = rect_of(
        &scene,
        DesignRef::Port(ModuleId(0), m.find_port("y").unwrap()),
    )
    .0;
    assert!(a.max_x < assign_box.min_x && assign_box.max_x < y.min_x);
    assert_orthogonal(&scene);
    assert_no_overlapping_rects(&scene);
}

#[test]
fn blackbox_module_lays_out() {
    let design = alu_design(true);
    // The undefined decoder itself: no ports, nothing to draw but the title.
    let scene = layout_module(&design, ModuleId(1));
    assert_eq!(scene.title, "decoder");
    assert!(scene.items.is_empty());
}

#[test]
fn alu_hierarchy_columns_buses_and_feedback() {
    let design = alu_design(false);
    let scene = layout_module(&design, ModuleId(0));
    let top = design.module(ModuleId(0));
    let inst = |i: u32| rect_of(&scene, DesignRef::Instance(ModuleId(0), InstanceId(i)));
    let (dec, rf, alu) = (inst(0), inst(1), inst(2));

    // Signal flow left to right: decoder -> regfile -> alu; drillable boxes.
    assert!(dec.0.max_x < rf.0.min_x && rf.0.max_x < alu.0.min_x);
    assert!(dec.1 && rf.1 && alu.1);
    let labels = labels(&scene);
    for title in [
        "u_dec : decoder",
        "u_rf : regfile",
        "u_alu : alu_core",
        "[31:0]",
        "[4:0]",
        "wdata",
        "rdata1",
        "zero",
    ] {
        assert!(labels.contains(&title.to_string()), "missing label {title}");
    }

    // Buses vs single-bit wires.
    for (name, bus) in [
        ("op_a", true),
        ("alu_result", true),
        ("instr", true),
        ("clk", false),
        ("zero_flag", false),
        ("reg_we", false),
    ] {
        let segs = net_segments(&scene, net(top, name));
        assert!(!segs.is_empty(), "{name} not routed");
        let layer = if bus { LayerId::BUSES } else { LayerId::WIRES };
        assert!(
            segs.iter().all(|s| s.2 == layer && s.3 == bus),
            "{name} on wrong layer"
        );
    }

    // alu_result feeds back into the regfile: it detours via a row outside all boxes.
    let blocks = rects(&scene).iter().fold(dec.0, |acc, r| acc.union(r.1));
    let feedback = net_segments(&scene, net(top, "alu_result"));
    assert!(
        feedback
            .iter()
            .any(|(a, b, ..)| a.y == b.y && (a.y < blocks.min_y || a.y > blocks.max_y)),
        "feedback net has no bypass row"
    );
    // alu_result fans out to the regfile and the result_out assign: one split point.
    assert!(markers(&scene, MarkerKind::Junction) >= 1);
    assert!(markers(&scene, MarkerKind::ArrowRight) >= 10);
}

#[test]
fn blackbox_instance_pins_take_sides_from_connectivity() {
    let design = alu_design(true);
    let scene = layout_module(&design, ModuleId(0));
    let top = design.module(ModuleId(0));
    let (dec, double) = rect_of(&scene, DesignRef::Instance(ModuleId(0), InstanceId(0)));
    assert!(!double, "BlackBox is not drillable");
    // instr is driven by a module input -> load on the left; alu_op has no
    // known driver -> the decoder drives it from the right.
    let touches = |name: &str, x: f64| {
        net_segments(&scene, net(top, name))
            .iter()
            .any(|(a, b, ..)| a.x == x || b.x == x)
    };
    assert!(touches("instr", dec.min_x));
    assert!(touches("alu_op", dec.max_x));
    let rf = rect_of(&scene, DesignRef::Instance(ModuleId(0), InstanceId(1))).0;
    assert!(dec.max_x < rf.min_x);
    assert!(labels(&scene).contains(&"#0".to_string()));
}

#[test]
fn block_rects_never_overlap() {
    for design in [alu_design(false), alu_design(true), ports_only_design(true)] {
        assert_no_overlapping_rects(&layout_module(&design, ModuleId(0)));
    }
}

#[test]
fn every_wire_segment_is_orthogonal() {
    for design in [alu_design(false), alu_design(true), ports_only_design(true)] {
        assert_orthogonal(&layout_module(&design, ModuleId(0)));
    }
}

#[test]
fn wires_never_overlap_each_other_or_boxes() {
    for design in [alu_design(false), alu_design(true), ports_only_design(true)] {
        assert_wires_clean(&layout_module(&design, ModuleId(0)));
    }
}

#[test]
fn layout_is_deterministic() {
    for design in [alu_design(false), alu_design(true), ports_only_design(true)] {
        assert_eq!(
            layout_module(&design, ModuleId(0)),
            layout_module(&design, ModuleId(0))
        );
    }
}

#[test]
fn hit_test_finds_instances_and_nets() {
    let design = alu_design(false);
    let scene = layout_module(&design, ModuleId(0));
    let top = design.module(ModuleId(0));

    let (alu, _) = rect_of(&scene, DesignRef::Instance(ModuleId(0), InstanceId(2)));
    assert_eq!(
        scene.hit_test(alu.center(), 0.5),
        Some(DesignRef::Instance(ModuleId(0), InstanceId(2)))
    );

    let zero = net(top, "zero_flag");
    let (a, b, ..) = net_segments(&scene, zero)[0];
    let mid = Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
    assert_eq!(
        scene.hit_test(mid, 0.4),
        Some(DesignRef::Net(ModuleId(0), zero))
    );

    let clk = top.find_port("clk").unwrap();
    let (port, _) = rect_of(&scene, DesignRef::Port(ModuleId(0), clk));
    assert_eq!(
        scene.hit_test(port.center(), 0.4),
        Some(DesignRef::Port(ModuleId(0), clk))
    );
}

/// FNV-1a over the `Debug` text of every module's scene, in module order.
fn scene_digest(design: &Design) -> u64 {
    design
        .modules
        .iter()
        .flat_map(|m| format!("{:?}", layout_module(design, m.id)).into_bytes())
        .fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        })
}

/// The parsed fixtures and the synthetic designs above.
fn fixture_designs() -> [Design; 10] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let load = |rel: &str, include: &str| {
        LoadConfig {
            paths: vec![root.join(rel)],
            include_dirs: vec![root.join(include)],
            ..Default::default()
        }
        .load()
        .unwrap()
    };
    [
        load("verilog/01_counter.v", "verilog"),
        load("verilog/02_alu_hier.v", "verilog"),
        load("verilog/03_uart_multi", "verilog/03_uart_multi/inc"),
        load("verilog/04_rv32i_mini", "verilog"),
        load("yosys/01_alu_gates.json", "yosys"),
        load("yosys/02_counter_rtl.json", "yosys"),
        alu_design(false),
        alu_design(true),
        ports_only_design(true),
        ports_only_design(false),
    ]
}

/// Pins every scene, item order included, to the output of the layout
/// (updated for `DesignRef::Instance(ModuleId, InstanceId)`, then for wires
/// joined at their corners: same segments and markers per net, fewer items;
/// then for constant pin labels, 32-character assign titles, gate widths
/// that clear the centred symbol, registers after their loop,
/// `Primitive::Symbol(Box<SymbolData>)`, and `Scene.die_map` Debug formatting).
#[test]
fn fixture_scenes_match_pinned_digests() {
    let digests: Vec<String> = fixture_designs()
        .iter()
        .map(|d| format!("{:016x}", scene_digest(d)))
        .collect();
    assert_eq!(
        digests,
        [
            "9fbe8375bbc60ec0",
            "1ccd960911589657",
            "5aeb94a1521731e3",
            "2cdc8d16637f202a",
            "e3e511391681e5c2",
            "f9d4ff1a7dc89f66",
            "1813ccc1814a22e4",
            "c90840b0ae218a13",
            "5589a501005abcdf",
            "314ab478b740ae50",
        ]
    );
}

/// Junction dots sit exactly where three or more wire directions of one net
/// meet; a wire passing through a point counts twice there.
#[test]
fn junctions_mark_every_branch_point() {
    type Seg = ((i64, i64), (i64, i64));
    let at = |p: Point| (p.x as i64, p.y as i64);
    for design in fixture_designs() {
        for m in &design.modules {
            let scene = layout_module(&design, m.id);
            let mut nets: Vec<(DesignRef, Vec<Seg>)> = Vec::new();
            for item in &scene.items {
                if let (Primitive::Polyline { points, .. }, Some(r)) =
                    (&item.primitive, item.design_ref)
                {
                    let segs = points.windows(2).map(|w| (at(w[0]), at(w[1])));
                    match nets.iter_mut().find(|(n, _)| *n == r) {
                        Some((_, all)) => all.extend(segs),
                        None => nets.push((r, segs.collect())),
                    }
                }
            }
            let mut expected = Vec::new();
            for (_, segs) in &nets {
                let mut points: Vec<(i64, i64)> = segs.iter().flat_map(|&(a, b)| [a, b]).collect();
                points.sort_unstable();
                points.dedup();
                expected.extend(points.into_iter().filter(|&p| {
                    let degree: u32 = segs
                        .iter()
                        .map(|&(a, b)| {
                            let inside = (a.0.min(b.0)..=a.0.max(b.0)).contains(&p.0)
                                && (a.1.min(b.1)..=a.1.max(b.1)).contains(&p.1);
                            if p == a || p == b {
                                1
                            } else {
                                2 * u32::from(inside)
                            }
                        })
                        .sum();
                    degree >= 3
                }));
            }
            let mut dots: Vec<(i64, i64)> = scene
                .items
                .iter()
                .filter_map(|item| match item.primitive {
                    Primitive::Marker {
                        pos,
                        kind: MarkerKind::Junction,
                        ..
                    } => Some(at(pos)),
                    _ => None,
                })
                .collect();
            expected.sort_unstable();
            dots.sort_unstable();
            assert_eq!(dots, expected, "module {}", m.name);
        }
    }
}

/// An 80-character assign shows a 32-character ASCII title; the edge keeps
/// the whole expression.
#[test]
fn long_assign_title_is_cut_with_ascii_dots() {
    let mut m = module(0, "glue", ModuleKind::UserModule);
    add_port(&mut m, "a", PortDir::Input, 1);
    add_port(&mut m, "y", PortDir::Output, 1);
    let rhs = format!("{}a", "~".repeat(75));
    add_assign(&mut m, "y", &["a"], &rhs);
    let design = Design {
        top_modules: vec![ModuleId(0)],
        modules: vec![m],
        diagnostics: vec![],
        cell_lib: None,
        pin_hints: None,
    };
    let scene = layout_module(&design, ModuleId(0));
    let title = format!("y = {}...", "~".repeat(25));
    assert_eq!(title.len(), 32);
    assert!(labels(&scene).contains(&title));
    assert_eq!(design.modules[0].assigns[0].rhs_expr, rhs);
    let assign_box = rects(&scene)
        .into_iter()
        .find(|r| r.0 == Some(DesignRef::Net(ModuleId(0), NetId(1))))
        .unwrap()
        .1;
    assert!(assign_box.width() >= 36.0);
}

/// The gate symbol drawn in the middle of its box clears pin labels of very
/// different lengths on the two sides.
#[test]
fn gate_symbol_clears_asymmetric_pin_labels() {
    let mut nand = module(1, "nand", ModuleKind::PrimitiveGate(GateKind::Nand));
    add_port(&mut nand, "long_input_a", PortDir::Input, 1);
    add_port(&mut nand, "Y", PortDir::Output, 1);
    let mut top = module(0, "top", ModuleKind::UserModule);
    add_port(&mut top, "a", PortDir::Input, 1);
    add_port(&mut top, "y", PortDir::Output, 1);
    add_inst(
        &mut top,
        "u",
        &nand,
        &[(Some("long_input_a"), "a"), (Some("Y"), "y")],
    );
    let design = Design {
        top_modules: vec![ModuleId(0)],
        modules: vec![top, nand],
        diagnostics: vec![],
        cell_lib: None,
        pin_hints: None,
    };
    let scene = layout_module(&design, ModuleId(0));
    let gate = instance_boxes(&scene, 1)[0];
    let half = GateKind::Nand.symbol_text().len() as f64 / 2.0;
    let (sym_min, sym_max) = (gate.center().x - half, gate.center().x + half);
    let span = |label: &str| {
        scene
            .items
            .iter()
            .find_map(|item| match &item.primitive {
                Primitive::Label {
                    pos, text, anchor, ..
                } if text == label => {
                    let len = text.chars().count() as f64;
                    Some(match anchor {
                        Anchor::Left => (pos.x, pos.x + len),
                        _ => (pos.x - len, pos.x),
                    })
                }
                _ => None,
            })
            .unwrap()
    };
    assert!(span("long_input_a").1 <= sym_min, "{gate:?}");
    assert!(sym_max <= span("Y").0, "{gate:?}");
}

/// Pins of black boxes in series take their sides from the driver before
/// them, whatever their order; an inout port read by the first one drives
/// from the input column, its marker on the outer edge.
#[test]
fn series_black_boxes_and_inout_ports_take_sides_from_drivers() {
    let bb = module(1, "ext", ModuleKind::BlackBox);
    let mut top = module(0, "top", ModuleKind::UserModule);
    let pad = add_port(&mut top, "pad", PortDir::InOut, 1);
    let y = add_port(&mut top, "y", PortDir::Output, 1);
    add_net(&mut top, "n1", 1, false);
    add_net(&mut top, "n2", 1, false);
    add_inst(&mut top, "u2", &bb, &[(None, "y"), (None, "n2")]);
    add_inst(&mut top, "u1", &bb, &[(None, "n2"), (None, "n1")]);
    add_inst(&mut top, "u0", &bb, &[(None, "pad"), (None, "n1")]);
    let design = Design {
        top_modules: vec![ModuleId(0)],
        modules: vec![top, bb],
        diagnostics: vec![],
        cell_lib: None,
        pin_hints: None,
    };
    let scene = layout_module(&design, ModuleId(0));
    let top = design.module(ModuleId(0));
    let [u2, u1, u0] = instance_boxes(&scene, 3).try_into().unwrap();
    let (pad_box, _) = rect_of(&scene, DesignRef::Port(ModuleId(0), pad));
    let (y_box, _) = rect_of(&scene, DesignRef::Port(ModuleId(0), y));
    let xs = [pad_box, u0, u1, u2, y_box];
    assert!(xs.windows(2).all(|w| w[0].max_x < w[1].min_x), "{xs:?}");
    let touches = |name: &str, x: f64| {
        net_segments(&scene, net(top, name))
            .iter()
            .any(|(a, b, ..)| a.x == x || b.x == x)
    };
    assert!(touches("n1", u1.min_x) && touches("n2", u1.max_x));
    assert!(touches("n2", u2.min_x) && touches("y", u2.max_x));
    let inout = scene.items.iter().find_map(|item| match item.primitive {
        Primitive::Marker {
            pos,
            kind: MarkerKind::PortInOut,
            ..
        } => Some(pos),
        _ => None,
    });
    assert_eq!(inout.map(|p| p.x), Some(pad_box.min_x));
    assert_wires_clean(&scene);
}

/// A register closing a loop comes after the logic it feeds back into, even
/// when the clock reaches it first, and its output still wires back.
#[test]
fn register_feedback_leaves_the_column_order_but_keeps_its_wire() {
    let design = register_loop(0);
    let scene = layout_module(&design, ModuleId(0));
    let [u_r, u_x] = instance_boxes(&scene, 2).try_into().unwrap();
    let y_port = rect_of(&scene, DesignRef::Port(ModuleId(0), PortId(2))).0;
    assert!(u_x.max_x < u_r.min_x && u_r.max_x < y_port.min_x);
    let y = net_segments(&scene, NetId(2));
    assert!(
        y.iter()
            .any(|(a, b, ..)| a.x == u_x.min_x || b.x == u_x.min_x)
    );
    assert!(
        y.iter()
            .any(|(a, b, ..)| a.x == u_r.max_x || b.x == u_r.max_x)
    );
    assert_wires_clean(&scene);
}

/// A 50,000-cell loop closed by one register: one component, laid out in
/// chain order with the register last.
#[test]
fn fifty_thousand_cell_register_loop_lays_out_in_chain_order() {
    const N: usize = 50_000;
    let design = register_loop(N - 2);
    let scene = layout_module(&design, ModuleId(0));
    let boxes = instance_boxes(&scene, N);
    let order = (1..N).chain([0]).map(|k| boxes[k]);
    let order: Vec<Aabb> = order.collect();
    assert!(order.windows(2).all(|w| w[0].max_x < w[1].min_x));
}

/// One buffer per column: 50,000 columns lay out without exhausting the
/// default 2 MiB test-thread stack.
#[test]
fn fifty_thousand_column_chain_lays_out() {
    const N: usize = 50_000;
    let mut buf = module(1, "buf", ModuleKind::UserModule);
    add_port(&mut buf, "a", PortDir::Input, 1);
    add_port(&mut buf, "y", PortDir::Output, 1);
    let mut top = module(0, "chain", ModuleKind::UserModule);
    add_port(&mut top, "a", PortDir::Input, 1);
    add_port(&mut top, "y", PortDir::Output, 1);
    for k in 1..N {
        add_net(&mut top, &format!("n{k}"), 1, false);
    }
    // Net k of the chain: 0 is port a, N is port y, n1.. sit after the ports.
    let chain = |k: usize| match k {
        0 => NetId(0),
        _ if k == N => NetId(1),
        _ => NetId(k as u32 + 1),
    };
    let conn = |port_index: usize, port: &str, net: NetId| PortConn {
        port_name: Some(port.into()),
        port_index,
        expr: port.into(),
        net_ids: vec![net],
    };
    for k in 0..N {
        top.instances.push(Instance {
            id: InstanceId(k as u32),
            name: format!("u{k}").into(),
            module_name: "buf".into(),
            module_id: ModuleId(1),
            connections: vec![conn(0, "a", chain(k)), conn(1, "y", chain(k + 1))],
            source_span: None,
        });
    }
    let design = Design {
        top_modules: vec![ModuleId(0)],
        modules: vec![top, buf],
        diagnostics: vec![],
        cell_lib: None,
        pin_hints: None,
    };

    let scene = layout_module(&design, ModuleId(0));
    let boxes: Vec<Aabb> = rects(&scene)
        .into_iter()
        .filter(|r| matches!(r.0, Some(DesignRef::Instance(..))))
        .map(|r| r.1)
        .collect();
    assert_eq!(boxes.len(), N);
    assert!(boxes.windows(2).all(|w| w[0].max_x < w[1].min_x));
}
