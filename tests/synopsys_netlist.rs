//! Synopsys DC/FC gate-level netlists: \escaped names, net kinds, constant
//! tie-offs, Liberty cell binding and the canonical fixtures/synopsys pair.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sililand::ir::{
    CellLibrary, CellMeta, CellPinMeta, Design, DesignRef, GateKind, Instance, Module, ModuleKind,
    NetKind, Port, PortConn, PortDir, SeqKind,
};
use sililand::phys::flow::FlowInput;
use sililand::phys::{CrossProbeMap, PdkPreset, PhysRef, load_def};
use sililand::verilog::{ParseOptions, parse_verilog, parse_verilog_with_lib};
use smol_str::SmolStr;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/synopsys")
        .join(name)
}

fn temp_dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    for (file, text) in files {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

fn parse(paths: &[PathBuf], lib: Option<Arc<CellLibrary>>) -> Design {
    let opts = ParseOptions {
        paths: paths.to_vec(),
        ..Default::default()
    };
    parse_verilog_with_lib(&opts, lib).unwrap()
}

fn parse_source(name: &str, source: &str, lib: Option<Arc<CellLibrary>>) -> Design {
    let dir = temp_dir(name, &[("top.v", source)]);
    parse(&[dir.join("top.v")], lib)
}

/// Signal pins (inputs, then outputs) of each cell of mini_stdcell.lib, as
/// Track S1-A's parser returns them, followed by the `VDD`/`VSS` pg_pins.
const MINI_CELLS: [(&str, GateKind, Option<SeqKind>, &str, &str); 18] = [
    ("INV_X1", GateKind::Not, None, "A", "Y"),
    ("BUF_X1", GateKind::Other, None, "A", "Y"),
    ("NAND2_X1", GateKind::Nand, None, "A B", "Y"),
    ("NOR2_X1", GateKind::Nor, None, "A B", "Y"),
    ("AND2_X1", GateKind::And, None, "A B", "Y"),
    ("OR2_X1", GateKind::Or, None, "A B", "Y"),
    ("XOR2_X1", GateKind::Xor, None, "A B", "Y"),
    ("XNOR2_X1", GateKind::Xnor, None, "A B", "Y"),
    ("AOI21_X1", GateKind::Other, None, "A1 A2 B", "Y"),
    ("OAI21_X1", GateKind::Other, None, "A1 A2 B", "Y"),
    ("MUX2_X1", GateKind::Mux, None, "A B S", "Y"),
    ("MUX4_X1", GateKind::Mux, None, "D0 D1 D2 D3 S0 S1", "Y"),
    ("HA_X1", GateKind::Add, None, "A B", "S CO"),
    ("FA_X1", GateKind::Add, None, "A B CI", "S CO"),
    ("TIEH_X1", GateKind::Other, None, "", "Y"),
    ("TIEL_X1", GateKind::Other, None, "", "Y"),
    (
        "DFFR_X1",
        GateKind::Dff,
        Some(SeqKind::FlipFlop),
        "CK D RN",
        "Q",
    ),
    ("DLATCH_X1", GateKind::Dff, Some(SeqKind::Latch), "G D", "Q"),
];

fn mini_lib() -> CellLibrary {
    let pin = |name: &str, dir, is_pg, is_clock| CellPinMeta {
        name: name.into(),
        dir,
        is_pg,
        is_clock,
        is_reset: false,
        is_scan: false,
        function: None,
        capacitance_pf: None,
    };
    let cells = MINI_CELLS.iter().map(|&(name, gate_kind, seq, ins, outs)| {
        let clock = |p: &str| seq.is_some() && matches!(p, "CK" | "G");
        let pins = (ins
            .split_whitespace()
            .map(|p| pin(p, PortDir::Input, false, clock(p))))
        .chain(
            outs.split_whitespace()
                .map(|p| pin(p, PortDir::Output, false, false)),
        )
        .chain(["VDD", "VSS"].map(|p| pin(p, PortDir::InOut, true, false)))
        .collect();
        let meta = CellMeta {
            name: name.into(),
            area: None,
            gate_kind,
            seq,
            pins,
        };
        (SmolStr::from(name), meta)
    });
    CellLibrary {
        cells: cells.collect(),
    }
}

fn top(design: &Design) -> &Module {
    design.module(design.find_module("alu_top").unwrap())
}

fn instance<'m>(module: &'m Module, name: &str) -> &'m Instance {
    (module.instances.iter().find(|i| i.name == name))
        .unwrap_or_else(|| panic!("instance {name} missing"))
}

fn conn_port<'d>(design: &'d Design, inst: &Instance, conn: &PortConn) -> &'d Port {
    let child = design.module(inst.module_id);
    match &conn.port_name {
        Some(name) => child.port(child.find_port(name).unwrap()),
        None => &child.ports[conn.port_index],
    }
}

/// Each connection as (pin, direction, expression).
fn pins<'d>(design: &'d Design, inst: &'d Instance) -> Vec<(&'d str, PortDir, &'d str)> {
    (inst.connections.iter())
        .map(|c| {
            let port = conn_port(design, inst, c);
            (port.name.as_str(), port.dir, c.expr.as_str())
        })
        .collect()
}

fn net_names(module: &Module, conn: &PortConn) -> Vec<String> {
    (conn.net_ids.iter())
        .map(|&id| module.net(id).name.to_string())
        .collect()
}

#[test]
fn mini_lib_matches_the_liberty_fixture() {
    let text = fs::read_to_string(fixture("mini_stdcell.lib")).unwrap();
    assert!(text.contains("capacitive_load_unit (1, pf) ;"));
    for (name, _, seq, ins, outs) in MINI_CELLS {
        let start = text
            .find(&format!("cell ({name}) {{"))
            .unwrap_or_else(|| panic!("{name} missing"));
        let block = &text[start..];
        let block = &block[..block[1..].find("\n  cell (").map_or(block.len(), |i| i + 1)];
        let declared: Vec<&str> = (block.split("pin (").skip(1))
            .map(|rest| &rest[..rest.find(')').unwrap()])
            .collect();
        let signal: Vec<&str> = ins
            .split_whitespace()
            .chain(outs.split_whitespace())
            .collect();
        let expected: Vec<&str> = ["VDD", "VSS"].into_iter().chain(signal).collect();
        assert_eq!(declared, expected, "{name}");
        assert_eq!(block.matches("pg_pin (").count(), 2, "{name}");
        match seq {
            Some(SeqKind::FlipFlop) => assert!(block.contains("ff (IQ, IQN)"), "{name}"),
            Some(SeqKind::Latch) => assert!(block.contains("latch (IQ, IQN)"), "{name}"),
            None => assert!(!block.contains("clock : true"), "{name}"),
        }
    }
    assert_eq!(text.matches("\n  cell (").count(), MINI_CELLS.len());
}

#[test]
fn alu_syn_binds_every_cell_with_its_liberty_pins() {
    let lib = Arc::new(mini_lib());
    let design = parse(&[fixture("alu_syn.vg")], Some(Arc::clone(&lib)));
    assert_eq!(design.cell_lib.as_deref(), Some(&*lib));
    assert!(design.diagnostics.is_empty(), "{:?}", design.diagnostics);
    let top = top(&design);
    assert_eq!(design.top_modules, [top.id]);

    // Non-ANSI header order and declared directions and widths.
    let ports: Vec<_> = (top.ports.iter())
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
        [
            ("clk", PortDir::Input, None),
            ("instr", PortDir::Input, Some(32)),
            ("result_out", PortDir::Output, Some(32)),
            ("zero_flag", PortDir::Output, None),
        ]
    );

    // Every cell is a Liberty leaf with the library's pin order and directions.
    assert_eq!(top.instances.len(), 27);
    for inst in &top.instances {
        let cell = lib.get(&inst.module_name).unwrap();
        let module = design.module(inst.module_id);
        assert_eq!(module.kind, ModuleKind::PrimitiveGate(cell.gate_kind));
        let got: Vec<_> = module
            .ports
            .iter()
            .map(|p| (p.name.as_str(), p.dir))
            .collect();
        let want: Vec<_> = cell.pins.iter().map(|p| (p.name.as_str(), p.dir)).collect();
        assert_eq!(got, want, "{}", inst.name);
    }
    let cell_modules = design.modules.iter().filter(|m| m.kind.is_leaf()).count();
    assert_eq!(cell_modules, 9);

    // Raw IR names carry no escapes: \u_alu/u_add/0 is u_alu/u_add/0.
    for name in [
        "u_dec/U0",
        "u_rf/U_REG_0",
        "u_alu/u_add/0",
        "u_alu/U_MUX_0",
        "U_OBUF_0",
    ] {
        instance(top, name);
    }
    for name in (top.instances.iter().map(|i| &i.name))
        .chain(top.nets.iter().map(|n| &n.name))
        .chain(
            top.instances
                .iter()
                .flat_map(|i| i.connections.iter().map(|c| &c.expr)),
        )
    {
        assert!(!name.contains('\\') && name.trim() == name, "{name:?}");
    }

    let add = instance(top, "u_alu/u_add/0");
    assert_eq!(
        pins(&design, add),
        [
            ("A", PortDir::Input, "op_a[0]"),
            ("B", PortDir::Input, "op_b[0]"),
            ("CI", PortDir::Input, "1'b0"),
            ("S", PortDir::Output, "u_alu/sum[0]"),
            ("CO", PortDir::Output, ""),
            ("VDD", PortDir::InOut, "VDD"),
            ("VSS", PortDir::InOut, "VSS"),
        ]
    );
    assert_eq!(net_names(top, &add.connections[3]), ["u_alu/sum[0]"]);
    let reg = instance(top, "u_rf/U_REG_0");
    assert_eq!(design.module(reg.module_id).name, "DFFR_X1");
    assert_eq!(
        pins(&design, reg),
        [
            ("CK", PortDir::Input, "clk"),
            ("D", PortDir::Input, "u_rf/n0"),
            ("RN", PortDir::Input, "1'b1"),
            ("Q", PortDir::Output, "u_rf/regs[0][0]"),
            ("VDD", PortDir::InOut, "VDD"),
            ("VSS", PortDir::InOut, "VSS"),
        ]
    );
    assert_eq!(net_names(top, &reg.connections[3]), ["u_rf/regs[0][0]"]);
    assert!(design.is_pg_pin(reg.module_id, "VDD") && !design.is_pg_pin(reg.module_id, "RN"));
    let mux = instance(top, "u_alu/U_MUX_0");
    assert_eq!(design.module(mux.module_id).name, "MUX2_X1");
    assert_eq!(pins(&design, mux)[2], ("S", PortDir::Input, "alu_op[0]"));

    // Constant tie-offs keep their text and connect no net.
    for (inst, pin, expr) in [("u_alu/u_add/0", 2, "1'b0"), ("u_rf/U_REG_0", 2, "1'b1")] {
        let c = &instance(top, inst).connections[pin];
        assert_eq!((c.expr.as_str(), c.net_ids.len()), (expr, 0), "{inst}");
    }
    // RN tied to the supply net instead.
    let rn = &instance(top, "u_rf/U_REG_1").connections[2];
    assert_eq!(net_names(top, rn), ["VDD"]);

    // Net kinds; the supplies reach at least two cells' pg_pins.
    let kind = |name: &str| top.net(top.find_net(name).unwrap()).kind;
    assert_eq!(kind("VDD"), NetKind::Supply1);
    assert_eq!(kind("VSS"), NetKind::Supply0);
    assert_eq!(kind("alu_zero"), NetKind::Tri);
    for name in ["clk", "instr", "alu_result", "u_rf/regs[0][0]"] {
        assert_eq!(kind(name), NetKind::Wire, "{name}");
    }
    let vdd = top.find_net("VDD").unwrap();
    let powered = (top.instances.iter())
        .filter(|i| {
            (i.connections.iter())
                .any(|c| c.port_name.as_deref() == Some("VDD") && c.net_ids == [vdd])
        })
        .count();
    assert_eq!(powered, 3);

    // alu_result[0] leaves u_alu and feeds u_rf back; alu_op[0] reaches a pin.
    let uses = |expr: &str| -> Vec<(&str, &str)> {
        (top.instances.iter())
            .flat_map(|i| i.connections.iter().map(move |c| (i, c)))
            .filter(|(_, c)| c.expr == expr)
            .map(|(i, c)| (i.name.as_str(), conn_port(&design, i, c).name.as_str()))
            .collect()
    };
    assert_eq!(
        uses("alu_result[0]"),
        [
            ("u_rf/U3", "B"),
            ("u_rf/U4", "B"),
            ("u_alu/U5", "Y"),
            ("u_alu/U6", "A"),
            ("U_OBUF_0", "A"),
        ]
    );
    assert_eq!(
        uses("alu_op[0]"),
        [
            ("u_dec/U0", "Y"),
            ("u_alu/U_MUX_0", "S"),
            ("u_alu/U_MUX_1", "S")
        ]
    );
    for name in ["rs1", "rs2", "op_a", "op_b"] {
        assert!(!uses(&format!("{name}[0]")).is_empty(), "{name}");
    }
    let tie = &top.assigns[0];
    assert_eq!(
        (tie.lhs_expr.as_str(), tie.rhs_expr.as_str()),
        ("result_out[31:1]", "31'b0")
    );
}

#[test]
fn alu_syn_without_lib_keeps_black_boxes_with_plain_names() {
    let design = parse(&[fixture("alu_syn.vg")], None);
    assert!(design.cell_lib.is_none());
    let top = top(&design);
    let add = instance(top, "u_alu/u_add/0");
    let fa = design.module(add.module_id);
    assert_eq!((fa.name.as_str(), fa.kind), ("FA_X1", ModuleKind::BlackBox));
    let ports: Vec<_> = fa.ports.iter().map(|p| (p.name.as_str(), p.dir)).collect();
    assert_eq!(
        ports,
        ["A", "B", "CI", "S", "CO", "VDD", "VSS"].map(|p| (p, PortDir::InOut))
    );
    assert!(!design.is_pg_pin(add.module_id, "VDD"));
    assert_eq!(add.connections[2].expr, "1'b0");
    assert!(add.connections[2].net_ids.is_empty());
    instance(top, "u_rf/U_REG_0");
    assert_eq!(top.net(top.find_net("VSS").unwrap()).kind, NetKind::Supply0);
}

#[test]
fn cross_probe_matches_full_name_def_components() {
    let design = parse(&[fixture("alu_syn.vg")], Some(Arc::new(mini_lib())));
    let top = top(&design);
    let def = temp_dir(
        "synopsys_xprobe",
        &[(
            "alu_top.def",
            "VERSION 5.8 ;\nDIVIDERCHAR \"/\" ;\nBUSBITCHARS \"[]\" ;\nDESIGN alu_top ;\n\
             UNITS DISTANCE MICRONS 1000 ;\nDIEAREA ( 0 0 ) ( 30000 10000 ) ;\n\
             COMPONENTS 3 ;\n\
             - u_alu/u_add\\/0 FA_X1 + PLACED ( 1000 1000 ) N ;\n\
             - u_rf/U_REG_0 DFFR_X1 + PLACED ( 11000 1000 ) N ;\n\
             - u_alu/U_MUX_0 MUX2_X1 + PLACED ( 21000 1000 ) N ;\n\
             END COMPONENTS\n\
             NETS 1 ;\n\
             - alu_result[0] ( u_alu/U5 Y ) ( u_rf/U3 B ) ;\n\
             END NETS\nEND DESIGN\n",
        )],
    );
    let layout = load_def(&def.join("alu_top.def"), None, PdkPreset::Sky130).unwrap();
    assert_eq!(layout.components[0].inst_name, "u_alu/u_add\\/0");
    let map = CrossProbeMap::build(&design, top.id, &layout);
    let inst = |name: &str| DesignRef::Instance(top.id, instance(top, name).id);
    for (comp, name) in [
        (0, "u_alu/u_add/0"),
        (1, "u_rf/U_REG_0"),
        (2, "u_alu/U_MUX_0"),
    ] {
        assert_eq!(map.resolve(PhysRef::Component(comp)), inst(name));
    }
    assert_eq!(
        map.resolve(PhysRef::Net(0)),
        DesignRef::Net(top.id, top.find_net("alu_result").unwrap())
    );
}

#[test]
fn net_kinds_follow_net_and_port_declarations() {
    let design = parse_source(
        "synopsys_net_kinds",
        "module ansi_k (input tri a, b, input c, inout wire d, output supply0 z);\n\
         endmodule\n\
         module nonansi_k (\\foo[0] , bar, y);\n\
           inout tri \\foo[0] ;\n\
           inout bar;\n\
           tri bar;\n\
           output y;\n\
           supply0 gnd;\n\
           supply1 pwr;\n\
           triand t_and;\n\
           trireg t_reg;\n\
           wire w;\n\
           assign y = gnd;\n\
         endmodule\n",
        None,
    );
    let kinds = |module: &str| -> Vec<(String, NetKind)> {
        let m = design.module(design.find_module(module).unwrap());
        m.nets
            .iter()
            .map(|n| (n.name.to_string(), n.kind))
            .collect()
    };
    let expect = |pairs: &[(&str, NetKind)]| -> Vec<(String, NetKind)> {
        pairs.iter().map(|&(n, k)| (n.to_string(), k)).collect()
    };
    use NetKind::{Supply0, Supply1, Tri, Wire};
    assert_eq!(
        kinds("ansi_k"),
        expect(&[
            ("a", Tri),
            ("b", Tri),
            ("c", Wire),
            ("d", Wire),
            ("z", Supply0)
        ])
    );
    assert_eq!(
        kinds("nonansi_k"),
        expect(&[
            ("foo[0]", Tri),
            ("bar", Tri),
            ("y", Wire),
            ("gnd", Supply0),
            ("pwr", Supply1),
            ("t_and", Tri),
            ("t_reg", Tri),
            ("w", Wire),
        ])
    );
    let nonansi = design.module(design.find_module("nonansi_k").unwrap());
    let names: Vec<_> = nonansi
        .ports
        .iter()
        .map(|p| (p.name.as_str(), p.dir))
        .collect();
    assert_eq!(
        names,
        [
            ("foo[0]", PortDir::InOut),
            ("bar", PortDir::InOut),
            ("y", PortDir::Output)
        ]
    );
}

#[test]
fn escaped_names_are_plain_in_every_identifier_and_expression() {
    let design = parse_source(
        "synopsys_escapes",
        "module \\child$1  (\\A , B, Y);\n\
           input \\A , B;\n\
           output Y;\n\
         endmodule\n\
         module \\top/x  (\\q[0] , r);\n\
           input \\q[0] ;\n\
           output r;\n\
           wire \\n/1 , \\w1 ;\n\
           \\child$1  \\u_c/i0  ( .\\A (\\q[0] ), .B({\\n/1 , \\q[0] }), .Y(r) );\n\
           \\child$1  u_pos ( \\n/1 , \\q[0] , \\w1  );\n\
           assign \\w1  = {r, \\n/1 } ;\n\
           assign \\n/1  = \\q[0]  & r;\n\
         endmodule\n",
        None,
    );
    let top = design.module(design.find_module("top/x").unwrap());
    let child = design.find_module("child$1").unwrap();
    let ports: Vec<_> = (design.module(child).ports.iter())
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(ports, ["A", "B", "Y"]);
    assert_eq!(top.ports[0].name, "q[0]");

    let inst = instance(top, "u_c/i0");
    assert_eq!(
        (inst.module_name.as_str(), inst.module_id),
        ("child$1", child)
    );
    let conns: Vec<_> = (inst.connections.iter())
        .map(|c| {
            (
                c.port_name.as_deref().unwrap(),
                c.expr.as_str(),
                net_names(top, c),
            )
        })
        .collect();
    assert_eq!(
        conns,
        [
            ("A", "q[0]", vec!["q[0]".to_string()]),
            (
                "B",
                "{n/1, q[0]}",
                vec!["n/1".to_string(), "q[0]".to_string()]
            ),
            ("Y", "r", vec!["r".to_string()]),
        ]
    );
    let pos = instance(top, "u_pos");
    assert_eq!(net_names(top, &pos.connections[2]), ["w1"]);

    let edges: Vec<_> = (top.assigns.iter())
        .map(|a| (a.lhs_expr.as_str(), a.rhs_expr.as_str(), a.rhs_nets.len()))
        .collect();
    assert_eq!(edges, [("w1", "{r, n/1}", 2), ("n/1", "q[0] & r", 2)]);
    // No implicit net was made for an escaped spelling of a declared one.
    let mut names: Vec<_> = top.nets.iter().map(|n| n.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["n/1", "q[0]", "r", "w1"]);
}

#[test]
fn liberty_cells_fill_slots_and_add_inout_for_extra_pins() {
    let mut lib = mini_lib();
    // A Liberty cell named like a built-in gate stays the built-in gate.
    let mut nand = lib.cells["NAND2_X1"].clone();
    nand.name = "nand".into();
    lib.cells.insert("nand".into(), nand);
    let design = parse_source(
        "synopsys_lib_link",
        "module AND2_X1 (input A, B, output Y);\n\
           assign Y = A & B;\n\
         endmodule\n\
         module top (input a, b, output y, z);\n\
           wire n1, n2, x, Y, VNW;\n\
           NAND2_X1 u_pos (a, b, y);\n\
           INV_X1 u_extra_pos (a, n1, VDD, VSS, x);\n\
           INV_X1 u_extra_named (.A(a), .Y(n2), .VNW(VNW));\n\
           INV_X1 u_wild (.A(b), .*);\n\
           AND2_X1 u_user (.A(a), .B(b), .Y(z));\n\
           nand g1 (x, a, b);\n\
           UNKNOWN_X1 u_bb (a, b);\n\
         endmodule\n",
        Some(Arc::new(lib)),
    );
    let top = design.module(design.find_module("top").unwrap());
    assert_eq!(design.top_modules, [top.id]);

    // Positional connections take the library's slots and directions.
    let pos = instance(top, "u_pos");
    let got = pins(&design, pos);
    assert_eq!(
        got,
        [
            ("A", PortDir::Input, "a"),
            ("B", PortDir::Input, "b"),
            ("Y", PortDir::Output, "y"),
        ]
    );

    // Pins the cell lacks are added once, as InOut, after its own pins.
    let inv = design.module(instance(top, "u_extra_pos").module_id);
    let ports: Vec<_> = inv.ports.iter().map(|p| (p.name.as_str(), p.dir)).collect();
    assert_eq!(
        ports,
        [
            ("A", PortDir::Input),
            ("Y", PortDir::Output),
            ("VDD", PortDir::InOut),
            ("VSS", PortDir::InOut),
            ("p4", PortDir::InOut),
            ("VNW", PortDir::InOut),
        ]
    );
    assert_eq!(inv.kind, ModuleKind::PrimitiveGate(GateKind::Not));
    assert_eq!(
        pins(&design, instance(top, "u_extra_pos"))[4],
        ("p4", PortDir::InOut, "x")
    );
    assert_eq!(
        pins(&design, instance(top, "u_extra_named"))[2],
        ("VNW", PortDir::InOut, "VNW")
    );

    // `.*` is not expanded for a library cell, even with a net named Y.
    let wild = instance(top, "u_wild");
    assert_eq!(wild.connections.len(), 1);

    // User modules and built-in gates keep priority over the library.
    let user = design.module(instance(top, "u_user").module_id);
    assert_eq!(user.kind, ModuleKind::UserModule);
    let gate = design.module(instance(top, "g1").module_id);
    assert_eq!(gate.kind, ModuleKind::PrimitiveGate(GateKind::Nand));
    let names: Vec<_> = gate.ports.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Y", "A0", "A1"]);
    let bb = design.module(instance(top, "u_bb").module_id);
    assert_eq!(bb.kind, ModuleKind::BlackBox);
    assert!(design.cell_meta(user.id).is_none());
}

#[test]
fn vg_files_are_collected_and_flow_runs_them() {
    let dir = temp_dir(
        "synopsys_vg_dir",
        &[
            (
                "rtl/leaf.v",
                "module leaf(input a, output y); assign y = a; endmodule\n",
            ),
            (
                "rtl/syn/top.vg",
                "module top_syn(input a, output y); leaf u0 (.a(a), .y(y)); endmodule\n",
            ),
            ("rtl/notes.txt", "not verilog"),
        ],
    );
    let rtl = dir.join("rtl");
    let design = parse_verilog(&ParseOptions {
        paths: vec![rtl.clone()],
        ..Default::default()
    })
    .unwrap();
    let names: Vec<_> = design.modules.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["leaf", "top_syn"]);
    assert_eq!(design.module(design.primary_top().unwrap()).name, "top_syn");

    // A directory expands to its .v and .vg files, and the expanded list
    // classifies again the way FlowRun::start re-checks it.
    let FlowInput::Rtl(files) = FlowInput::classify(std::slice::from_ref(&rtl)).unwrap() else {
        panic!("not Verilog sources");
    };
    assert_eq!(files, [rtl.join("leaf.v"), rtl.join("syn").join("top.vg")]);
    let FlowInput::Rtl(again) = FlowInput::classify(&files).unwrap() else {
        panic!("expanded sources not Verilog");
    };
    assert_eq!(again, files);

    let netlist = fixture("alu_syn.vg");
    let FlowInput::Rtl(one) = FlowInput::classify(std::slice::from_ref(&netlist)).unwrap() else {
        panic!("alu_syn.vg not Verilog");
    };
    assert_eq!(one, [netlist]);

    let err = FlowInput::classify(&[rtl.join("notes.txt")]).err().unwrap();
    assert!(
        err.to_string()
            .contains("(.v, .sv, .vg files or directories)"),
        "{err}"
    );
}
