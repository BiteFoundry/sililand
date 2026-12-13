use std::collections::HashSet;
use std::path::Path;

use sililand::ir::{Design, DesignRef, ModuleId, ModuleKind, PortDir, PortId};
use sililand::pnr::floorplan::build_floorplan;
use sililand::pnr::netlist::from_module;
use sililand::pnr::{CellKind, Floorplan, PnrNetlist, PnrPin, Terminal};
use sililand::verilog::{ParseOptions, parse_verilog};
use sililand::yosys::parse_yosys_json;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn verilog(rel: &str) -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![root().join("fixtures/verilog").join(rel)],
        include_dirs: vec![],
        defines: vec![],
        top: None,
    })
    .unwrap()
}

fn netlist(design: &Design, module: &str) -> PnrNetlist {
    from_module(design, design.find_module(module).unwrap())
}

fn cell(nl: &PnrNetlist, name: &str) -> usize {
    nl.cells.iter().position(|c| c.name == name).unwrap()
}

fn terminals<'a>(nl: &'a PnrNetlist, net: &str) -> &'a [Terminal] {
    &nl.nets.iter().find(|n| n.name == net).unwrap().terminals
}

fn io(pin_idx: usize) -> Terminal {
    Terminal::IoPin { pin_idx }
}

fn cp(cell_idx: usize, offset_x: i32, offset_y: i32) -> Terminal {
    Terminal::CellPin {
        cell_idx,
        offset_x,
        offset_y,
    }
}

/// Nets are in NetId order, keep their original identity, have at least two
/// terminals, and every terminal resolves to a pin or to a distinct point on
/// the top/bottom edge of its cell.
fn assert_netlist(design: &Design, nl: &PnrNetlist) {
    let module = design.module(nl.module_id);
    assert!(
        nl.nets
            .windows(2)
            .all(|w| w[0].original_net < w[1].original_net)
    );
    let mut seen = HashSet::new();
    for net in &nl.nets {
        assert!(net.terminals.len() >= 2, "{}", net.name);
        assert_eq!(net.name, module.net(net.original_net).name);
        assert_eq!(
            net.design_ref,
            DesignRef::Net(nl.module_id, net.original_net)
        );
        for &t in &net.terminals {
            match t {
                Terminal::IoPin { pin_idx } => assert!(pin_idx < nl.pins.len()),
                Terminal::CellPin {
                    cell_idx,
                    offset_x,
                    offset_y,
                } => {
                    let c = &nl.cells[cell_idx];
                    assert!(0 < offset_x && offset_x < c.width, "{} {t:?}", c.name);
                    assert!(offset_y == 0 || offset_y == c.height, "{} {t:?}", c.name);
                }
            }
            assert!(seen.insert(t), "terminal {t:?} reused on {}", net.name);
        }
    }
}

/// Core margins and rows, First-Fit-Decreasing packing with one free site per
/// cell leaving a spare row or 35% slack, and I/O pins at distinct die-edge points.
fn assert_floorplan(nl: &PnrNetlist, fp: &Floorplan) {
    assert!(fp.core_x >= 6 && fp.core_y >= 6, "{fp:?}");
    assert!(fp.core_x + fp.core_w <= fp.die_w - 6, "{fp:?}");
    assert!(fp.core_y + fp.core_h <= fp.die_h - 6, "{fp:?}");
    let mut widths: Vec<i32> = nl.cells.iter().map(|c| c.width).collect();
    widths.sort_unstable_by(|a, b| b.cmp(a));
    assert!(
        fp.core_w >= widths.first().copied().unwrap_or(0) + 6,
        "{fp:?}"
    );
    assert!(!fp.row_ys.is_empty());
    for &y in &fp.row_ys {
        assert!(
            y >= fp.core_y && y + fp.row_h <= fp.core_y + fp.core_h,
            "{fp:?}"
        );
    }

    let mut free: Vec<i32> = Vec::new();
    for &w in &widths {
        match free.iter_mut().find(|f| **f > w) {
            Some(f) => *f -= w + 1,
            None => free.push(fp.core_w - w - 1),
        }
    }
    let rows = fp.row_ys.len();
    let used: i32 = widths.iter().map(|w| w + 1).sum();
    let slack = 1.0 - f64::from(used) / f64::from(rows as i32 * fp.core_w);
    assert!(free.len() < rows || slack >= 0.35, "{fp:?}");

    assert_eq!(fp.io_pos.len(), nl.pins.len());
    let mut seen = HashSet::new();
    for (pin, &(x, y)) in nl.pins.iter().zip(&fp.io_pos) {
        assert!((0..=fp.die_w).contains(&x) && (0..=fp.die_h).contains(&y));
        if pin.dir == PortDir::Input {
            assert!(x == 0 || y == 0, "{} at {x},{y}", pin.name);
        } else {
            assert!(x == fp.die_w || y == fp.die_h, "{} at {x},{y}", pin.name);
        }
        assert!(seen.insert((x, y)), "{} collides at {x},{y}", pin.name);
    }
}

#[test]
fn alu_hier_maps_positional_named_and_assign_pins() {
    let design = verilog("02_alu_hier.v");
    let nl = netlist(&design, "alu_top");
    let m = design.module(nl.module_id);
    assert_netlist(&design, &nl);

    let pins: Vec<(&str, PortDir)> = nl.pins.iter().map(|p| (p.name.as_str(), p.dir)).collect();
    use PortDir::{Input, Output};
    let expected = [
        ("clk", Input),
        ("instr", Input),
        ("result_out", Output),
        ("zero_flag", Output),
    ];
    assert_eq!(pins, expected);

    let cells: Vec<(&str, CellKind, i32)> = nl
        .cells
        .iter()
        .map(|c| (c.name.as_str(), c.template, c.width))
        .collect();
    let expected = [
        ("u_dec", CellKind::Block, 18),
        ("u_rf", CellKind::Block, 22),
        ("u_alu", CellKind::Block, 16),
        ("assign_0", CellKind::Buf, 4),
    ];
    assert_eq!(cells, expected);
    let result_out = m.find_net("result_out").unwrap();
    assert_eq!(
        nl.cells[3].design_ref,
        DesignRef::Net(nl.module_id, result_out)
    );
    for (i, inst) in m.instances.iter().enumerate() {
        assert_eq!(
            nl.cells[i].design_ref,
            DesignRef::Instance(nl.module_id, inst.id)
        );
        assert!(nl.cells[i].color.a < 255);
    }

    // u_dec (positional): instr in; alu_op, rs1, rs2, rd, reg_we out from the right.
    // u_rf (named): clk, we, rs1, rs2, rd, wdata in; rdata1, rdata2 out.
    // u_alu (named): op, a, b in; y, zero out. assign_0: alu_result -> result_out.
    let (dec, rf, alu, asg) = (0, 1, 2, 3);
    let expected = [
        ("clk", vec![io(0), cp(rf, 1, 0)]),
        ("instr", vec![io(1), cp(dec, 1, 0)]),
        ("result_out", vec![io(2), cp(asg, 3, 4)]),
        ("zero_flag", vec![io(3), cp(alu, 13, 4)]),
        ("alu_op", vec![cp(dec, 17, 4), cp(alu, 1, 0)]),
        ("rs1", vec![cp(dec, 15, 4), cp(rf, 5, 0)]),
        ("rs2", vec![cp(dec, 13, 4), cp(rf, 7, 0)]),
        ("rd", vec![cp(dec, 11, 4), cp(rf, 9, 0)]),
        ("reg_we", vec![cp(dec, 9, 4), cp(rf, 3, 0)]),
        ("op_a", vec![cp(rf, 21, 4), cp(alu, 3, 0)]),
        ("op_b", vec![cp(rf, 19, 4), cp(alu, 5, 0)]),
        (
            "alu_result",
            vec![cp(rf, 11, 0), cp(alu, 15, 4), cp(asg, 1, 0)],
        ),
    ];
    let names: Vec<&str> = nl.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, expected.iter().map(|(n, _)| *n).collect::<Vec<_>>());
    for (net, terms) in &expected {
        assert_eq!(terminals(&nl, net), terms.as_slice(), "{net}");
    }

    let fp = build_floorplan(&nl, 0.60);
    assert_floorplan(&nl, &fp);
    let ratio = f64::from(fp.core_w) / f64::from(fp.core_h);
    assert!((1.2..=1.6).contains(&ratio), "{fp:?}");
}

#[test]
fn alu_gates_maps_cell_kinds_and_skips_constant_pins() {
    let path = root().join("fixtures/yosys/01_alu_gates.json");
    let design = parse_yosys_json(&path, None).unwrap();
    let nl = netlist(&design, "alu_gates");
    let m = design.module(nl.module_id);
    assert_netlist(&design, &nl);

    let mut kinds: Vec<(&str, CellKind)> = nl
        .cells
        .iter()
        .map(|c| (c.name.as_str(), c.template))
        .collect();
    kinds.sort_by_key(|&(name, _)| name);
    let expected = [
        ("$add_0", CellKind::Alu),
        ("$and_0", CellKind::And2),
        ("$dff_0", CellKind::Dff),
        ("$eq_0", CellKind::Cmp),
        ("$mux_0", CellKind::Mux2),
        ("$not_0", CellKind::Inv),
        ("$or_0", CellKind::Or2),
        ("$xor_0", CellKind::Xor2),
    ];
    assert_eq!(kinds, expected);

    // Every Yosys net reaches at least two terminals; constants add none.
    assert_eq!(nl.nets.len(), m.nets.len());
    let (or, eq) = (cell(&nl, "$or_0"), cell(&nl, "$eq_0"));
    let pins_of = |c: usize| -> Vec<(&str, Terminal)> {
        let mut v = Vec::new();
        for net in &nl.nets {
            for &t in &net.terminals {
                if matches!(t, Terminal::CellPin { cell_idx, .. } if cell_idx == c) {
                    v.push((net.name.as_str(), t));
                }
            }
        }
        v
    };
    assert_eq!(
        pins_of(or),
        [("or_out", cp(or, 5, 4)), ("sum_out", cp(or, 1, 0))]
    );
    assert_eq!(
        pins_of(eq),
        [("is_zero", cp(eq, 7, 4)), ("y", cp(eq, 1, 0))]
    );

    // Every port lands on exactly one routed net.
    let io_pins: Vec<usize> = nl
        .nets
        .iter()
        .flat_map(|n| &n.terminals)
        .filter_map(|t| match *t {
            Terminal::IoPin { pin_idx } => Some(pin_idx),
            Terminal::CellPin { .. } => None,
        })
        .collect();
    let mut sorted = io_pins.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..nl.pins.len()).collect::<Vec<_>>());

    let y = cell(&nl, "$dff_0");
    assert_eq!(terminals(&nl, "y")[1], cp(y, 7, 4));

    assert_floorplan(&nl, &build_floorplan(&nl, 0.60));
}

#[test]
fn rv32i_modules_pack_and_place_io_without_collisions() {
    let design = verilog("04_rv32i_mini");
    for module in design
        .modules
        .iter()
        .filter(|m| m.kind == ModuleKind::UserModule)
    {
        let nl = from_module(&design, module.id);
        assert_netlist(&design, &nl);
        assert_floorplan(&nl, &build_floorplan(&nl, 0.60));
    }

    let top = netlist(&design, "rv32i_top");
    for name in ["u_core", "u_imem", "u_dmem"] {
        assert_eq!(top.cells[cell(&top, name)].template, CellKind::Block);
    }
    let core = netlist(&design, "cpu_core");
    assert_eq!(core.cells.len(), 7);
    let fp = build_floorplan(&core, 0.60);
    let ratio = f64::from(fp.core_w) / f64::from(fp.core_h);
    assert!((1.0..=2.0).contains(&ratio), "{fp:?}");

    // `pc_next = branch_taken ? branch_target : pc_plus4` needs three input pins.
    let if_stage = netlist(&design, "if_stage");
    let mux = cell(&if_stage, "assign_1");
    assert_eq!(if_stage.cells[mux].width, 6);
    assert_eq!(
        terminals(&if_stage, "branch_target"),
        [io(3), cp(mux, 3, 0)]
    );

    let pc_reg = netlist(&design, "pc_reg");
    assert!(pc_reg.cells.is_empty());
    assert!(pc_reg.nets.is_empty());
    assert_eq!(pc_reg.pins.len(), 4);
    let fp = build_floorplan(&pc_reg, 0.60);
    assert_floorplan(&pc_reg, &fp);
    assert!(fp.core_w > 0 && fp.core_h > 0 && fp.row_ys.len() == 1);
}

#[test]
fn counter_is_one_buf_cell_and_five_pins() {
    let design = verilog("01_counter.v");
    let nl = netlist(&design, "counter");
    let m = design.module(nl.module_id);
    assert_netlist(&design, &nl);

    let names: Vec<&str> = nl.pins.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["clk", "rst_n", "en", "count", "overflow"]);
    assert_eq!(nl.cells.len(), 1);
    let buf = &nl.cells[0];
    assert_eq!(
        (buf.name.as_str(), buf.template, buf.width),
        ("assign_0", CellKind::Buf, 4)
    );
    let overflow = m.find_net("overflow").unwrap();
    assert_eq!(buf.design_ref, DesignRef::Net(nl.module_id, overflow));
    assert_eq!(terminals(&nl, "count"), [io(3), cp(0, 1, 0)]);
    assert_eq!(terminals(&nl, "overflow"), [io(4), cp(0, 3, 4)]);
    assert_eq!(nl.nets.len(), 2);

    assert_floorplan(&nl, &build_floorplan(&nl, 0.60));
}

#[test]
fn crowded_io_spills_to_north_and_south() {
    let pin = |i: usize, dir| PnrPin {
        name: format!("p{i}").into(),
        dir,
        design_ref: DesignRef::Port(ModuleId(0), PortId(i as u32)),
    };
    let pins: Vec<PnrPin> = (0..55)
        .map(|i| {
            pin(
                i,
                if i < 30 {
                    PortDir::Input
                } else {
                    PortDir::InOut
                },
            )
        })
        .collect();
    let nl = PnrNetlist {
        module_id: ModuleId(0),
        module_name: "wide".into(),
        cells: Vec::new(),
        pins,
        nets: Vec::new(),
    };
    let fp = build_floorplan(&nl, 0.60);
    assert_floorplan(&nl, &fp);
    assert!(fp.io_pos[..30].iter().any(|&(x, y)| y == 0 && x != 0));
    assert!(
        fp.io_pos[30..]
            .iter()
            .any(|&(x, y)| y == fp.die_h && x != fp.die_w)
    );
}

#[test]
fn utilization_is_clamped() {
    let design = verilog("04_rv32i_mini");
    let nl = netlist(&design, "cpu_core");
    assert_eq!(build_floorplan(&nl, 5.0), build_floorplan(&nl, 0.85));
    assert_eq!(build_floorplan(&nl, 0.0), build_floorplan(&nl, 0.2));
    assert_floorplan(&nl, &build_floorplan(&nl, 0.85));
    assert_floorplan(&nl, &build_floorplan(&nl, 0.2));
}

#[test]
fn non_finite_utilization_uses_the_default() {
    let design = verilog("04_rv32i_mini");
    let nl = netlist(&design, "cpu_core");
    let default = build_floorplan(&nl, 0.6);
    for u in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(build_floorplan(&nl, u), default, "utilization {u}");
    }
}

#[test]
fn many_pins_spread_along_a_die_taller_than_i32_products() {
    // 80k inputs grow the die past 2^16 units, where `k * die_h` for the
    // last pins on an edge no longer fits in an i32.
    let pins: Vec<PnrPin> = (0..80_000)
        .map(|i| PnrPin {
            name: format!("p{i}").into(),
            dir: PortDir::Input,
            design_ref: DesignRef::Port(ModuleId(0), PortId(i)),
        })
        .collect();
    let nl = PnrNetlist {
        module_id: ModuleId(0),
        module_name: "wide".into(),
        cells: Vec::new(),
        pins,
        nets: Vec::new(),
    };
    let fp = build_floorplan(&nl, 0.60);
    assert!(fp.die_h > 1 << 16, "die_h {}", fp.die_h);
    assert_floorplan(&nl, &fp);
}
