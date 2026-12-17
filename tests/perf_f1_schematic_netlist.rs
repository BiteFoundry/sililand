//! Phase F1: crowded nets and wide buses lay out and reach as their fully
//! expanded equivalents do, without wiring every driver of a net to every
//! load. The summary scene, hubs and bit keys are `pub(crate)`, so their
//! tests are unit tests in `src/schematic/mod.rs`, and the fast parser's are
//! in `crates/sililand-netlist`.

use sililand::ir::{
    BitRange, Design, DesignRef, GateKind, Instance, InstanceId, Module, ModuleId, ModuleKind, Net,
    NetId, NetKind, Port, PortConn, PortDir, PortId,
};
use sililand::scene::{Aabb, Primitive, Scene};
use sililand::schematic::{ConeDir, compute_cone, layout_module};

const TOP: ModuleId = ModuleId(0);

fn add_net(m: &mut Module, name: &str, width: i32) -> NetId {
    let id = NetId(m.nets.len() as u32);
    m.nets.push(Net {
        id,
        name: name.into(),
        range: (width > 1).then(|| BitRange::numeric(width - 1, 0)),
        is_port: false,
        kind: NetKind::Wire,
    });
    id
}

fn add_port(m: &mut Module, name: &str, dir: PortDir) {
    let net = add_net(m, name, 1);
    m.nets[net.index()].is_port = true;
    m.ports.push(Port {
        id: PortId(m.ports.len() as u32),
        name: name.into(),
        dir,
        range: None,
        net_id: Some(net),
    });
}

/// A design under construction: the top module, then cell types.
struct Build(Vec<Module>);

impl Build {
    fn new() -> Self {
        let mut b = Self(Vec::new());
        b.module("top", ModuleKind::UserModule);
        add_port(b.top(), "in", PortDir::Input);
        add_port(b.top(), "clk", PortDir::Input);
        b
    }

    fn module(&mut self, name: &str, kind: ModuleKind) -> &mut Module {
        let id = ModuleId(self.0.len() as u32);
        self.0.push(Module {
            id,
            name: name.into(),
            kind,
            params: vec![],
            ports: vec![],
            instances: vec![],
            nets: vec![],
            assigns: vec![],
            source_span: None,
        });
        self.0.last_mut().unwrap()
    }

    fn top(&mut self) -> &mut Module {
        &mut self.0[0]
    }

    /// The cell type `name` with `pins`, made the first time.
    fn cell(&mut self, name: &str, kind: ModuleKind, pins: &[(&str, PortDir)]) -> ModuleId {
        if let Some(m) = self.0.iter().find(|m| m.name == name) {
            return m.id;
        }
        let m = self.module(name, kind);
        for &(pin, dir) in pins {
            add_port(m, pin, dir);
        }
        m.id
    }

    /// An instance of `cell` with `(pin, expression)` connections, by
    /// position for a black box. An expression's net is its name before `[`.
    fn inst(&mut self, cell: ModuleId, pins: &[(&str, &str)]) {
        let child = &self.0[cell.index()];
        let positional = child.kind == ModuleKind::BlackBox;
        let module_name = child.name.clone();
        let top = self.top();
        let connections = (pins.iter().enumerate())
            .map(|(i, &(pin, expr))| PortConn {
                port_name: (!positional).then(|| pin.into()),
                port_index: i,
                expr: expr.into(),
                net_ids: vec![top.find_net(expr.split('[').next().unwrap()).unwrap()],
            })
            .collect();
        let id = InstanceId(top.instances.len() as u32);
        top.instances.push(Instance {
            id,
            name: format!("u{}", id.0).into(),
            module_name,
            module_id: cell,
            connections,
            source_span: None,
        });
    }

    /// An instance of a cell with inputs `i0`, `i1`, ... on `ins` and its
    /// output `y` on `y`, left open when empty.
    fn comb(&mut self, ins: &[&str], y: &str) {
        let names: Vec<String> = (0..ins.len()).map(|i| format!("i{i}")).collect();
        let mut pins: Vec<(&str, PortDir)> = (names.iter())
            .map(|n| (n.as_str(), PortDir::Input))
            .collect();
        pins.push(("y", PortDir::Output));
        let cell = self.cell(&format!("c{}", ins.len()), ModuleKind::UserModule, &pins);
        let mut conns: Vec<(&str, &str)> = names
            .iter()
            .map(String::as_str)
            .zip(ins.iter().copied())
            .collect();
        if !y.is_empty() {
            conns.push(("y", y));
        }
        self.inst(cell, &conns);
    }

    fn done(self) -> Design {
        Design {
            top_modules: vec![TOP],
            modules: self.0,
            diagnostics: vec![],
            cell_lib: None,
            pin_hints: None,
        }
    }
}

/// `drivers` cells drive the net `w` and `readers` read it. With `expand`,
/// driver k drives `w{k}` instead and each reader reads all of them: the same
/// pairs, no net crowded. Driver 0 reads the net too with `self_loop`, or is
/// a register whose D reader 0 drives with `dff`.
fn crowd(drivers: usize, readers: usize, self_loop: bool, dff: bool, expand: bool) -> Design {
    let mut b = Build::new();
    let w: Vec<String> = match expand {
        true => (0..drivers).map(|k| format!("w{k}")).collect(),
        false => vec!["w".into()],
    };
    let o: Vec<String> = (0..readers).map(|j| format!("o{j}")).collect();
    for name in w.iter().chain(&o).map(String::as_str).chain(["fb"]) {
        add_net(b.top(), name, 1);
    }
    let w: Vec<&str> = w.iter().map(String::as_str).collect();
    for k in 0..drivers {
        let y = w[if expand { k } else { 0 }];
        if dff && k == 0 {
            use PortDir::{Input, Output};
            let pins = [("CLK", Input), ("D", Input), ("Q", Output)];
            let reg = b.cell("dff", ModuleKind::PrimitiveGate(GateKind::Dff), &pins);
            b.inst(reg, &[("CLK", "clk"), ("D", "fb"), ("Q", y)]);
        } else if self_loop && k == 0 {
            b.comb(&[["in"].as_slice(), &w].concat(), y);
        } else {
            b.comb(&["in"], y);
        }
    }
    for (j, o) in o.iter().enumerate() {
        b.comb(&w, if dff && j == 0 { "fb" } else { o });
    }
    b.done()
}

/// Box bounds of every instance, by instance index.
fn boxes(scene: &Scene, count: usize) -> Vec<Aabb> {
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

/// Each instance's column among the instance boxes, which share one where
/// their x-ranges overlap.
fn columns(design: &Design) -> Vec<usize> {
    let count = design.module(TOP).instances.len();
    let boxes = boxes(&layout_module(design, TOP), count);
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_by(|&a, &b| boxes[a].min_x.total_cmp(&boxes[b].min_x));
    let (mut columns, mut column, mut right) = (vec![0; count], 0, f64::NEG_INFINITY);
    for (k, &i) in order.iter().enumerate() {
        if k > 0 && boxes[i].min_x > right {
            column += 1;
        }
        right = right.max(boxes[i].max_x);
        columns[i] = column;
    }
    columns
}

/// The instances the cone of instance `seed` reaches, sorted.
fn cone(design: &Design, seed: u32, dir: ConeDir) -> Vec<u32> {
    let seed = DesignRef::Instance(TOP, InstanceId(seed));
    let c = compute_cone(design, TOP, seed, dir, false);
    let mut ids: Vec<u32> = (c.fanin_instances.iter().chain(&c.fanout_instances))
        .map(|i| i.0)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Whether a wire of `net` ends on the vertical line `x` beside `b`.
fn touches(scene: &Scene, net: NetId, x: f64, b: Aabb) -> bool {
    let wires = scene
        .items
        .iter()
        .filter(|item| item.design_ref == Some(DesignRef::Net(TOP, net)));
    wires.into_iter().any(|item| match &item.primitive {
        Primitive::Polyline { points, .. } => {
            (points.iter()).any(|p| p.x == x && (b.min_y..=b.max_y).contains(&p.y))
        }
        _ => false,
    })
}

#[test]
fn crowded_nets_lay_out_and_reach_as_fully_expanded() {
    for (d, l, self_loop, dff) in [
        // 64 pairs stay direct; 65 go through a hub.
        (8, 8, false, false),
        (5, 13, false, false),
        (13, 5, false, false),
        // A driver reading its own net.
        (5, 14, true, false),
        // A register in a loop through the net, and loads outside the loop.
        (2, 33, false, true),
        (3, 40, false, true),
    ] {
        let case = format!("{d} x {l}, self loop {self_loop}, register {dff}");
        let (hub, full) = (
            crowd(d, l, self_loop, dff, false),
            crowd(d, l, self_loop, dff, true),
        );
        let columns = columns(&hub);
        assert_eq!(columns, self::columns(&full), "{case}");
        if dff {
            assert!(columns[d + 1] > columns[0], "{case}: {columns:?}");
        }
        for k in 0..(d + l) as u32 {
            for dir in [ConeDir::Fanin, ConeDir::Fanout] {
                assert_eq!(
                    cone(&hub, k, dir),
                    cone(&full, k, dir),
                    "{case}: u{k} {dir:?}"
                );
            }
        }
    }
}

/// A black box reading `bus[0]` drives `bus[1]`, which only a load reads: its
/// pins take their sides from their own bits, as with a net per bit.
#[test]
fn bus_bits_give_pins_their_own_sides() {
    let design = |split: bool| {
        let mut b = Build::new();
        let bits = if split {
            ["b0", "b1"]
        } else {
            ["bus[0]", "bus[1]"]
        };
        if split {
            add_net(b.top(), "b0", 1);
            add_net(b.top(), "b1", 1);
        } else {
            add_net(b.top(), "bus", 4);
        }
        b.comb(&["in"], bits[0]);
        let ext = b.cell("ext", ModuleKind::BlackBox, &[]);
        b.inst(ext, &[("", bits[0]), ("", bits[1])]);
        b.comb(&[bits[1]], "");
        b.done()
    };
    let (bus, split) = (design(false), design(true));
    assert_eq!(columns(&bus), columns(&split));
    assert_eq!(columns(&bus), [0, 1, 2]);
    for (design, left, right) in [(&bus, NetId(2), NetId(2)), (&split, NetId(2), NetId(3))] {
        let scene = layout_module(design, TOP);
        let ext = boxes(&scene, 3)[1];
        assert!(touches(&scene, left, ext.min_x, ext));
        assert!(touches(&scene, right, ext.max_x, ext));
    }
}

#[test]
fn cones_stay_on_the_bits_they_reach() {
    let mut b = Build::new();
    add_net(b.top(), "bus", 4);
    b.comb(&["in"], "bus[0]");
    b.comb(&["in"], "bus[1]");
    b.comb(&["bus[0]"], "");
    b.comb(&["bus[1]"], "");
    b.comb(&["bus"], "");
    b.comb(&["bus[3:1]"], "");
    let design = b.done();
    let has = |seed, dir, ids: &[u32], not: &[u32]| {
        let cone = cone(&design, seed, dir);
        assert!(ids.iter().all(|i| cone.contains(i)), "u{seed}: {cone:?}");
        assert!(!not.iter().any(|i| cone.contains(i)), "u{seed}: {cone:?}");
    };
    has(0, ConeDir::Fanout, &[2, 4], &[1, 3, 5]);
    has(1, ConeDir::Fanout, &[3, 4, 5], &[0, 2]);
    has(2, ConeDir::Fanin, &[0], &[1]);
    has(3, ConeDir::Fanin, &[1], &[0]);
    has(4, ConeDir::Fanin, &[0, 1], &[]);
    has(5, ConeDir::Fanin, &[1], &[0]);
}

/// `width` cells each drive a bit of a bus that `width` cells each read a
/// bit of, shuffled; with `split`, a net per bit.
fn wide_bus(width: usize, split: bool) -> Design {
    let mut b = Build::new();
    let bit = |i: usize| match split {
        true => format!("b{i}"),
        false => format!("bus[{i}]"),
    };
    if split {
        for i in 0..width {
            add_net(b.top(), &bit(i), 1);
        }
    } else {
        add_net(b.top(), "bus", width as i32);
    }
    for i in 0..width {
        b.comb(&["in"], &bit(i));
    }
    for i in 0..width {
        b.comb(&[bit(i * 7919 % width).as_str()], "");
    }
    b.done()
}

fn wide_bus_lays_out_as_a_net_per_bit(width: usize) {
    let (bus, split) = (wide_bus(width, false), wide_bus(width, true));
    assert_eq!(columns(&bus), columns(&split));
    let fanout = cone(&bus, 0, ConeDir::Fanout);
    assert_eq!(fanout, cone(&split, 0, ConeDir::Fanout));
    let reader = (0..width).find(|i| i * 7919 % width == 0).unwrap();
    assert!(fanout.contains(&((width + reader) as u32)), "{fanout:?}");
    assert!(fanout.len() <= 2, "{fanout:?}");
}

#[test]
fn eight_thousand_bit_bus_lays_out_as_a_net_per_bit() {
    wide_bus_lays_out_as_a_net_per_bit(8_192);
}

#[test]
#[ignore = "slow outside release: cargo test --release --test perf_f1_schematic_netlist -- --ignored"]
fn thirty_thousand_bit_bus_lays_out_as_a_net_per_bit() {
    wide_bus_lays_out_as_a_net_per_bit(30_000);
}
