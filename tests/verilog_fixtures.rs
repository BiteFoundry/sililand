use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use sililand::ir::{
    BitRange, Design, GateKind, Instance, Module, ModuleKind, NetId, PortConn, PortDir,
};
use sililand::scene::Primitive;
use sililand::schematic::layout_module;
use sililand::verilog::{ParseOptions, parse_verilog};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/verilog")
        .join(rel)
}

fn parse(
    paths: &[PathBuf],
    include_dirs: &[PathBuf],
    defines: &[&str],
    top: Option<&str>,
) -> Result<Design> {
    parse_verilog(&ParseOptions {
        paths: paths.to_vec(),
        include_dirs: include_dirs.to_vec(),
        defines: defines.iter().map(|d| (d.to_string(), None)).collect(),
        top: top.map(str::to_string),
    })
}

fn module<'d>(design: &'d Design, name: &str) -> &'d Module {
    let id = design
        .find_module(name)
        .unwrap_or_else(|| panic!("module {name} missing"));
    design.module(id)
}

fn instance<'m>(module: &'m Module, name: &str) -> &'m Instance {
    module.instances.iter().find(|i| i.name == name).unwrap()
}

fn conn<'i>(inst: &'i Instance, port: &str) -> &'i PortConn {
    inst.connections
        .iter()
        .find(|c| c.port_name.as_deref() == Some(port))
        .unwrap()
}

fn names<'m>(module: &'m Module, ids: &[NetId]) -> Vec<&'m str> {
    ids.iter().map(|&id| module.net(id).name.as_str()).collect()
}

fn module_names(design: &Design) -> Vec<&str> {
    design.modules.iter().map(|m| m.name.as_str()).collect()
}

fn port_names(module: &Module) -> Vec<&str> {
    module.ports.iter().map(|p| p.name.as_str()).collect()
}

/// Every instance points at the module it names, every named connection
/// targets an existing port, and every net id is valid in its module.
fn assert_connected(design: &Design) {
    for m in &design.modules {
        for inst in &m.instances {
            let target = design.module(inst.module_id);
            assert_eq!(target.name, inst.module_name, "{}.{}", m.name, inst.name);
            for c in &inst.connections {
                match &c.port_name {
                    Some(port) => {
                        assert!(target.find_port(port).is_some(), "{}.{port}", target.name)
                    }
                    None => assert!(c.port_index < target.ports.len()),
                }
                assert!(c.net_ids.iter().all(|id| id.index() < m.nets.len()));
            }
        }
    }
}

fn temp_dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        fs::write(dir.join(file), text).unwrap();
    }
    dir
}

/// Parses `source` from a file of its own.
fn parse_source(name: &str, source: &str) -> Design {
    let dir = temp_dir(name, &[("design.sv", source)]);
    let design = parse(&[dir.join("design.sv")], &[], &[], None).unwrap();
    assert!(design.diagnostics.is_empty(), "{:?}", design.diagnostics);
    design
}

fn conn_names(inst: &Instance) -> Vec<&str> {
    let names = inst.connections.iter().map(|c| c.port_name.as_deref());
    names.map(Option::unwrap).collect()
}

const GOOD: &str = "module good (input a, output y);\n  assign y = ~a;\nendmodule\n";
const BROKEN: &str = "module broken (input a);\n  wire w\n  assign w = a;\nendmodule\n";

#[test]
fn counter_ports_params_and_assign() {
    let design = parse(&[fixture("01_counter.v")], &[], &[], None).unwrap();
    assert!(design.diagnostics.is_empty());
    assert_eq!(module_names(&design), ["counter"]);
    let counter = module(&design, "counter");
    assert_eq!(design.top_modules, [counter.id]);
    assert_eq!(counter.kind, ModuleKind::UserModule);

    let span = counter.source_span.as_ref().unwrap();
    assert!(span.file.ends_with("01_counter.v"));
    assert_eq!((span.line, span.col), (1, 1));

    assert_eq!(counter.params.len(), 1);
    assert_eq!(counter.params[0].name, "WIDTH");
    assert_eq!(counter.params[0].default.as_deref(), Some("8"));

    assert_eq!(
        port_names(counter),
        ["clk", "rst_n", "en", "count", "overflow"]
    );
    let dirs: Vec<PortDir> = counter.ports.iter().map(|p| p.dir).collect();
    use PortDir::{Input, Output};
    assert_eq!(dirs, [Input, Input, Input, Output, Output]);
    let count = counter.port(counter.find_port("count").unwrap());
    assert_eq!(
        count.range,
        Some(BitRange {
            msb: None,
            lsb: Some(0),
            expr: Some("WIDTH-1:0".into())
        })
    );
    assert!(count.is_bus());
    assert_eq!(count.range.as_ref().unwrap().label(), "[WIDTH-1:0]");
    assert!(
        counter
            .port(counter.find_port("clk").unwrap())
            .range
            .is_none()
    );

    assert_eq!(counter.nets.len(), 5);
    assert!(counter.nets.iter().all(|n| n.is_port));

    assert_eq!(counter.assigns.len(), 1);
    let assign = &counter.assigns[0];
    assert_eq!(
        (assign.lhs_expr.as_str(), assign.rhs_expr.as_str()),
        ("overflow", "&count")
    );
    assert_eq!(names(counter, &assign.lhs_nets), ["overflow"]);
    assert_eq!(names(counter, &assign.rhs_nets), ["count"]);
}

#[test]
fn alu_hier_named_positional_and_feedback() {
    let design = parse(&[fixture("02_alu_hier.v")], &[], &[], None).unwrap();
    assert!(design.diagnostics.is_empty());
    assert_eq!(
        module_names(&design),
        ["decoder", "regfile", "alu_core", "alu_top"]
    );
    let top = module(&design, "alu_top");
    assert_eq!(design.top_modules, [top.id]);
    assert_connected(&design);

    assert_eq!(top.ports.len(), 4);
    assert_eq!(top.nets.len(), 12);
    assert_eq!(top.instances.len(), 3);
    assert_eq!(
        top.net(top.find_net("alu_op").unwrap()).range,
        Some(BitRange::numeric(3, 0))
    );

    // Positional: connection i goes to decoder port i.
    let dec = instance(top, "u_dec");
    let decoder = module(&design, "decoder");
    assert_eq!(dec.module_id, decoder.id);
    assert_eq!(dec.source_span.as_ref().unwrap().line, 63);
    assert_eq!(dec.connections.len(), decoder.ports.len());
    for (i, c) in dec.connections.iter().enumerate() {
        assert_eq!((c.port_name.as_ref(), c.port_index), (None, i));
        assert_eq!(names(top, &c.net_ids), [c.expr.as_str()]);
    }
    let exprs: Vec<&str> = dec.connections.iter().map(|c| c.expr.as_str()).collect();
    assert_eq!(exprs, ["instr", "alu_op", "rs1", "rs2", "rd", "reg_we"]);

    // Named, with the loop alu_result -> u_rf.wdata -> op_a/op_b -> u_alu -> alu_result.
    let rf = instance(top, "u_rf");
    let alu = instance(top, "u_alu");
    assert_eq!(rf.module_id, design.find_module("regfile").unwrap());
    assert_eq!(conn(rf, "we").expr, "reg_we");
    let alu_result = top.find_net("alu_result").unwrap();
    assert_eq!(conn(alu, "y").net_ids, [alu_result]);
    assert_eq!(conn(rf, "wdata").net_ids, [alu_result]);
    assert_eq!(conn(rf, "rdata1").net_ids, conn(alu, "a").net_ids);
    assert_eq!(conn(rf, "rdata2").net_ids, conn(alu, "b").net_ids);
    assert_eq!(names(top, &top.assigns[0].rhs_nets), ["alu_result"]);

    let regfile = module(&design, "regfile");
    assert_eq!(
        regfile.net(regfile.find_net("regs").unwrap()).range,
        Some(BitRange::numeric(31, 0))
    );
    assert_eq!(
        names(regfile, &regfile.assigns[0].rhs_nets),
        ["regs", "rs1"]
    );
    assert_eq!(module(&design, "decoder").assigns.len(), 5);
}

#[test]
fn uart_multi_file_with_include_and_black_box() {
    let dir = [fixture("03_uart_multi")];
    let inc = [fixture("03_uart_multi/inc")];
    let design = parse(&dir, &inc, &[], None).unwrap();
    assert!(design.diagnostics.is_empty());
    assert_eq!(
        module_names(&design),
        ["uart_rx", "uart_top", "uart_tx", "fifo_async_ip"]
    );
    let top = module(&design, "uart_top");
    assert_eq!(design.top_modules, [top.id]);
    assert_connected(&design);

    // Macro widths from the include are evaluated: `UART_DATA_W-1 -> 7.
    let range = |name: &str| top.port(top.find_port(name).unwrap()).range.clone();
    assert_eq!(range("host_wdata"), Some(BitRange::numeric(7, 0)));
    assert_eq!(range("status"), Some(BitRange::numeric(3, 0)));
    // The include line does not shift source positions.
    assert_eq!(top.source_span.as_ref().unwrap().line, 3);

    // Non-ANSI header.
    let tx = module(&design, "uart_tx");
    assert_eq!(
        port_names(tx),
        [
            "clk",
            "rst_n",
            "tx_data",
            "tx_valid",
            "tx_ready",
            "tx_serial"
        ]
    );
    let dirs: Vec<PortDir> = tx.ports.iter().map(|p| p.dir).collect();
    use PortDir::{Input, Output};
    assert_eq!(dirs, [Input, Input, Input, Input, Output, Output]);
    assert_eq!(
        tx.port(tx.find_port("tx_data").unwrap()).range,
        Some(BitRange::numeric(7, 0))
    );
    assert_eq!(tx.nets.len(), 6);

    let fifo = module(&design, "fifo_async_ip");
    assert_eq!(fifo.kind, ModuleKind::BlackBox);
    assert_eq!(
        port_names(fifo),
        [
            "clk", "rst_n", "din", "wr_en", "rd_en", "dout", "valid", "full", "empty"
        ]
    );
    assert_eq!(instance(top, "u_tx_fifo").module_id, fifo.id);
    assert_eq!(top.instances.len(), 3);
    assert!(design.find_module("parity_chk_ip").is_none());
    let status = top.assigns.iter().find(|a| a.lhs_expr == "status").unwrap();
    assert_eq!(
        names(top, &status.rhs_nets),
        ["tx_ready", "rx_valid", "fifo_full", "fifo_empty"]
    );

    // Same design with -D USE_PARITY takes the other `ifdef branch.
    let parity = parse(&dir, &inc, &["USE_PARITY"], None).unwrap();
    let top = module(&parity, "uart_top");
    assert_eq!(top.instances.len(), 4);
    assert_eq!(module(&parity, "parity_chk_ip").kind, ModuleKind::BlackBox);
    assert_eq!(port_names(module(&parity, "parity_chk_ip")), ["data", "ok"]);
    let status = top.assigns.iter().find(|a| a.lhs_expr == "status").unwrap();
    assert_eq!(
        names(top, &status.rhs_nets),
        ["parity_ok", "rx_valid", "fifo_full", "fifo_empty"]
    );
    assert_eq!(parity.top_modules, [top.id]);

    // Without -I the include cannot be found and nothing parses.
    let err = parse(&dir, &[], &[], None).unwrap_err().to_string();
    assert!(err.contains("uart_defs.vh"), "{err}");
}

#[test]
fn rv32i_four_level_hierarchy() {
    let design = parse(&[fixture("04_rv32i_mini")], &[], &[], None).unwrap();
    assert!(design.diagnostics.is_empty());
    assert_eq!(
        module_names(&design),
        [
            "rv_alu",
            "branch_unit",
            "ex_stage",
            "rv_regfile",
            "imm_gen",
            "id_stage",
            "pc_reg",
            "if_stage",
            "wb_mux",
            "cpu_core",
            "rv32i_top",
            "imem_ip",
            "dmem_ip",
        ]
    );
    let top = module(&design, "rv32i_top");
    assert_eq!(design.top_modules, [top.id]);
    assert_connected(&design);

    for (name, ports) in [
        ("imem_ip", &["clk", "addr", "rdata"][..]),
        ("dmem_ip", &["clk", "we", "addr", "wdata", "rdata"]),
    ] {
        let bb = module(&design, name);
        assert_eq!(bb.kind, ModuleKind::BlackBox);
        assert_eq!(port_names(bb), ports);
    }

    // rv32i_top > u_core > u_if > u_pc_reg
    let core = design.module(instance(top, "u_core").module_id);
    let fetch = design.module(instance(core, "u_if").module_id);
    let pc_reg = design.module(instance(fetch, "u_pc_reg").module_id);
    assert_eq!(
        (
            core.name.as_str(),
            fetch.name.as_str(),
            pc_reg.name.as_str()
        ),
        ("cpu_core", "if_stage", "pc_reg")
    );
    assert!(pc_reg.instances.is_empty());

    let counts = |m: &Module| {
        (
            m.ports.len(),
            m.nets.len(),
            m.instances.len(),
            m.assigns.len(),
        )
    };
    assert_eq!(counts(top), (4, 10, 3, 2));
    assert_eq!(counts(core), (8, 20, 4, 3));
    assert_eq!(counts(module(&design, "id_stage")), (12, 14, 2, 6));
    assert_eq!(counts(module(&design, "ex_stage")), (8, 9, 2, 1));

    // id_stage drives rd_out onto the same net cpu_core feeds back as wb_rd.
    let id = instance(core, "u_id");
    assert_eq!(conn(id, "rd_out").net_ids, conn(id, "wb_rd").net_ids);
    let imm_gen = module(&design, "imm_gen");
    assert_eq!(
        imm_gen.assigns[0].rhs_expr,
        "{{20{instr[31]}}, instr[31:20]}"
    );
    assert_eq!(names(imm_gen, &imm_gen.assigns[0].rhs_nets), ["instr"]);
}

#[test]
fn top_override_and_unknown_top() {
    let paths = [fixture("04_rv32i_mini")];
    let design = parse(&paths, &[], &[], Some("cpu_core")).unwrap();
    assert_eq!(
        design.top_modules,
        [design.find_module("cpu_core").unwrap()]
    );

    let err = parse(&paths, &[], &[], Some("nope"))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("nope") && err.contains("rv32i_top") && err.contains("cpu_core"),
        "{err}"
    );
}

#[test]
fn broken_file_is_a_diagnostic_and_other_modules_survive() {
    let dir = temp_dir(
        "verilog_partial",
        &[("a_good.v", GOOD), ("b_broken.v", BROKEN)],
    );
    let design = parse(&[dir], &[], &[], None).unwrap();
    assert_eq!(module_names(&design), ["good"]);
    assert_eq!(design.diagnostics.len(), 1);
    let diag = &design.diagnostics[0];
    assert!(diag.file.ends_with("b_broken.v"));
    assert_eq!(diag.line, Some(3));
    assert!(diag.col.is_some());
}

#[test]
fn no_modules_is_an_error_with_locations() {
    let dir = temp_dir(
        "verilog_none",
        &[
            ("broken.v", BROKEN),
            (
                "defs.vh",
                "`define X 1
",
            ),
        ],
    );
    let err = parse(&[dir], &[], &[], None).unwrap_err().to_string();
    assert!(err.contains("broken.v:3:"), "{err}");
    assert!(!err.contains("defs.vh"), "{err}");
}

#[cfg(unix)]
#[test]
fn directory_walk_skips_output_and_hidden_dirs_and_symlinks() {
    let dir = temp_dir("verilog_walk", &[("top.v", "module top;\nendmodule\n")]);
    for sub in ["rtl", "runs", "build", "target", ".hidden"] {
        fs::create_dir(dir.join(sub)).unwrap();
        let module = format!("module m_{};\nendmodule\n", sub.trim_start_matches('.'));
        fs::write(dir.join(sub).join("m.v"), module).unwrap();
    }
    // A loop back to the root: following it fails with ELOOP.
    std::os::unix::fs::symlink(&dir, dir.join("rtl/loop")).unwrap();
    let design = parse(std::slice::from_ref(&dir), &[], &[], None).unwrap();
    assert_eq!(module_names(&design), ["m_rtl", "top"]);

    // Paths given explicitly are read even inside a skipped directory.
    let explicit = [dir.join("runs/m.v"), dir.join("build")];
    let design = parse(&explicit, &[], &[], None).unwrap();
    assert_eq!(module_names(&design), ["m_runs", "m_build"]);
}

#[test]
fn implicit_empty_and_wildcard_named_connections() {
    let design = parse_source(
        "verilog_named_ports",
        "module child(input clk, input en, input [3:0] d, output [3:0] q);\n\
         endmodule\n\
         module parent(input clk, input en, input [3:0] d, output [3:0] q1, q2, q3, q4);\n\
           child u_implicit (.clk, .en, .d, .q(q1));\n\
           child u_open (.clk(), .en(en), .d(d), .q(q2));\n\
           child u_wild_open (.clk(), .*, .q(q3));\n\
           child u_wild_const (.en(1'b0), .*);\n\
           ext_ip u_bb (.a(q4), .*);\n\
         endmodule\n",
    );
    assert_connected(&design);
    let top = module(&design, "parent");
    let net = |name: &str| top.find_net(name).unwrap();

    // `.clk` connects the net of the same name.
    let implicit = instance(top, "u_implicit");
    for port in ["clk", "en", "d"] {
        let c = conn(implicit, port);
        assert_eq!(
            (c.expr.as_str(), c.net_ids.as_slice()),
            (port, &[net(port)][..])
        );
    }
    assert_eq!(conn(implicit, "q").net_ids, [net("q1")]);

    // `.clk()` stays open.
    let open = conn(instance(top, "u_open"), "clk");
    assert_eq!((open.expr.as_str(), open.net_ids.len()), ("", 0));

    // `.*` fills in only the ports not named, from nets the parent has.
    let wild_open = instance(top, "u_wild_open");
    assert_eq!(conn_names(wild_open), ["clk", "q", "en", "d"]);
    assert!(conn(wild_open, "clk").net_ids.is_empty());
    assert_eq!(conn(wild_open, "q").net_ids, [net("q3")]);
    assert_eq!(conn(wild_open, "en").net_ids, [net("en")]);
    assert_eq!(conn(wild_open, "d").net_ids, [net("d")]);

    let wild_const = instance(top, "u_wild_const");
    assert_eq!(conn_names(wild_const), ["en", "clk", "d"]);
    let en = conn(wild_const, "en");
    assert_eq!((en.expr.as_str(), en.net_ids.len()), ("1'b0", 0));
    assert_eq!(conn(wild_const, "clk").net_ids, [net("clk")]);

    // A black box has no known ports to fill in.
    assert_eq!(conn_names(instance(top, "u_bb")), ["a"]);
    assert_eq!(port_names(module(&design, "ext_ip")), ["a"]);
}

#[test]
fn net_declaration_with_a_value_is_one_assign() {
    let design = parse_source(
        "verilog_net_decl_assign",
        "module wa(input a, b, output y);\n\
           wire w = a & b;\n\
           wire plain;\n\
           assign y = w | plain;\n\
         endmodule\n",
    );
    let m = module(&design, "wa");
    let assigns: Vec<(&str, &str, Vec<&str>, Vec<&str>)> = m
        .assigns
        .iter()
        .map(|a| {
            (
                a.lhs_expr.as_str(),
                a.rhs_expr.as_str(),
                names(m, &a.lhs_nets),
                names(m, &a.rhs_nets),
            )
        })
        .collect();
    assert_eq!(
        assigns,
        [
            ("w", "a & b", vec!["w"], vec!["a", "b"]),
            ("y", "w | plain", vec!["y"], vec!["w", "plain"]),
        ]
    );
}

#[test]
fn builtin_gates_keep_names_directions_and_terminal_counts() {
    let design = parse_source(
        "verilog_gates",
        "module gates(input a, b, c, output y1, y2, y3, y4, y5, y6, y7, y8, y9, o1, o2, o3, o4);\n\
           and  g_and (y1, a, b);\n\
           nand (y2, a, b, c);\n\
           or   g_or1 (y3, a, b), g_or2 (y4, b, c);\n\
           nor  g_nor (y5, a, b);\n\
           xor  g_xor (y6, a, b);\n\
           xnor g_xnor (y7, a, b);\n\
           buf  g_buf (o1, o2, a);\n\
           not  g_not (y8, b);\n\
           not  g_not2 (o3, o4, c);\n\
           and  g_and3 (y9, a, b, c);\n\
         endmodule\n",
    );
    assert_connected(&design);
    let m = module(&design, "gates");
    assert_eq!(design.top_modules, [m.id]);
    assert_eq!(m.nets.len(), m.ports.len());
    use GateKind::*;
    let gates: Vec<(&str, &str, GateKind)> = m
        .instances
        .iter()
        .map(|i| {
            let ModuleKind::PrimitiveGate(kind) = design.module(i.module_id).kind else {
                panic!("{} is not a gate", i.name)
            };
            (i.name.as_str(), i.module_name.as_str(), kind)
        })
        .collect();
    assert_eq!(
        gates,
        [
            ("g_and", "and", And),
            ("$nand_1", "nand", Other),
            ("g_or1", "or", Or),
            ("g_or2", "or", Or),
            ("g_nor", "nor", Other),
            ("g_xor", "xor", Xor),
            ("g_xnor", "xnor", Other),
            ("g_buf", "buf", Other),
            ("g_not", "not", Not),
            ("g_not2", "not", Not),
            ("g_and3", "and", And),
        ]
    );
    // One definition per gate and terminal count.
    let target = |name: &str| instance(m, name).module_id;
    assert_eq!(target("g_or1"), target("g_or2"));
    assert_ne!(target("g_and"), target("g_and3"));
    assert_eq!(
        &module_names(&design)[1..],
        [
            "and", "nand", "or", "nor", "xor", "xnor", "buf", "not", "not", "and"
        ]
    );

    use PortDir::{Input, Output};
    let ports = |name: &str| -> Vec<(String, PortDir)> {
        let leaf = design.module(target(name));
        leaf.ports
            .iter()
            .map(|p| (p.name.to_string(), p.dir))
            .collect()
    };
    let p = |name: &str, dir| (name.to_string(), dir);
    assert_eq!(
        ports("g_and3"),
        [
            p("Y", Output),
            p("A0", Input),
            p("A1", Input),
            p("A2", Input)
        ]
    );
    assert_eq!(
        ports("g_buf"),
        [p("Y0", Output), p("Y1", Output), p("A", Input)]
    );
    assert_eq!(ports("g_not"), [p("Y0", Output), p("A", Input)]);
    assert_eq!(
        ports("g_not2"),
        [p("Y0", Output), p("Y1", Output), p("A", Input)]
    );

    // Terminals connect by position.
    for (inst, exprs) in [
        ("$nand_1", &["y2", "a", "b", "c"][..]),
        ("g_buf", &["o1", "o2", "a"]),
        ("g_not2", &["o3", "o4", "c"]),
    ] {
        let conns = &instance(m, inst).connections;
        let got: Vec<(Option<&str>, usize, &str)> = conns
            .iter()
            .map(|c| (c.port_name.as_deref(), c.port_index, c.expr.as_str()))
            .collect();
        let want: Vec<(Option<&str>, usize, &str)> = exprs
            .iter()
            .enumerate()
            .map(|(i, e)| (None, i, *e))
            .collect();
        assert_eq!(got, want, "{inst}");
        assert!(
            conns
                .iter()
                .all(|c| names(m, &c.net_ids) == [c.expr.as_str()])
        );
    }

    let scene = layout_module(&design, m.id);
    let symbols = scene
        .items
        .iter()
        .filter(|item| matches!(item.primitive, Primitive::Symbol { .. }))
        .count();
    assert_eq!(symbols, m.instances.len());
}

#[test]
fn genvar_and_enum_names_are_module_constants() {
    let design = parse_source(
        "verilog_genvar_enum",
        "module ge(input clk, input [3:0] d, output [3:0] q, output [3:0] r);\n\
           typedef enum logic [1:0] {IDLE, RUN, DONE} state_t;\n\
           genvar i;\n\
           generate\n\
             for (i = 0; i < 4; i = i + 1) begin : g\n\
               dff u_ff (.clk(clk), .d(d[i]), .q(q[i]));\n\
             end\n\
             for (genvar j = 0; j < 4; j = j + 1) begin : h\n\
               assign r[j] = d[j];\n\
             end\n\
           endgenerate\n\
           mode_ip u_mode (.mode(RUN));\n\
         endmodule\n\
         module other(input clk);\n\
           mode_ip u_mode (.mode(RUN));\n\
         endmodule\n",
    );
    let ge = module(&design, "ge");
    let net_names: Vec<&str> = ge.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(net_names, ["clk", "d", "q", "r"]);
    // The generate body appears once, as written.
    assert_eq!(ge.instances.len(), 2);
    let d = conn(instance(ge, "u_ff"), "d");
    assert_eq!(
        (d.expr.as_str(), names(ge, &d.net_ids)),
        ("d[i]", vec!["d"])
    );
    assert_eq!(names(ge, &ge.assigns[0].lhs_nets), ["r"]);
    assert!(conn(instance(ge, "u_mode"), "mode").net_ids.is_empty());

    // The constants belong to ge only.
    let other = module(&design, "other");
    let mode = conn(instance(other, "u_mode"), "mode");
    assert_eq!(names(other, &mode.net_ids), ["RUN"]);
}

#[test]
fn local_scopes_do_not_leak_into_the_module() {
    let design = parse_source(
        "verilog_scopes",
        "module outer(input clk, input [3:0] a, output [3:0] y);\n\
           function [3:0] inv(input [3:0] v);\n\
             reg [3:0] f_tmp;\n\
             begin\n\
               f_tmp = ~v;\n\
               inv = f_tmp;\n\
             end\n\
           endfunction\n\
           task show;\n\
             input [3:0] tv;\n\
             reg t_tmp;\n\
             begin\n\
               t_tmp = tv[0];\n\
             end\n\
           endtask\n\
           reg [3:0] r;\n\
           always @(posedge clk) begin : blk\n\
             reg [3:0] a_tmp;\n\
             a_tmp = a;\n\
             r <= a_tmp;\n\
           end\n\
           initial begin : init_blk\n\
             integer i_tmp;\n\
             i_tmp = 0;\n\
           end\n\
           final begin : fin_blk\n\
             integer f_cnt;\n\
             f_cnt = 0;\n\
           end\n\
           module inner(input x, output z);\n\
             wire inner_w;\n\
             assign z = x;\n\
             leaf_ip u_leaf (.p(inner_w));\n\
           endmodule\n\
           assign y = inv(r);\n\
         endmodule\n",
    );
    assert_eq!(module_names(&design), ["outer"]);
    let outer = module(&design, "outer");
    assert_eq!(design.top_modules, [outer.id]);
    assert_eq!(port_names(outer), ["clk", "a", "y"]);
    let net_names: Vec<&str> = outer.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(net_names, ["clk", "a", "y", "r"]);
    assert!(outer.instances.is_empty());
    assert_eq!(outer.assigns.len(), 1);
    assert_eq!(outer.assigns[0].rhs_expr, "inv(r)");
}

#[test]
fn non_ansi_port_widths_come_from_either_declaration() {
    let design = parse_source(
        "verilog_non_ansi_widths",
        "module na(a, y, z);\n\
           input a;\n\
           output y;\n\
           reg [3:0] y;\n\
           wire [2:0] z;\n\
           output z;\n\
         endmodule\n",
    );
    let m = module(&design, "na");
    assert_eq!(port_names(m), ["a", "y", "z"]);
    let ranges: Vec<Option<BitRange>> = m.ports.iter().map(|p| p.range.clone()).collect();
    let expected = [
        None,
        Some(BitRange::numeric(3, 0)),
        Some(BitRange::numeric(2, 0)),
    ];
    assert_eq!(ranges, expected);
    for (port, range) in m.ports.iter().zip(&expected) {
        assert_eq!(&m.net(m.find_net(&port.name).unwrap()).range, range);
    }
}

#[test]
fn ansi_interface_ports_reset_the_inherited_direction_and_range() {
    let design = parse_source(
        "verilog_interface_port",
        "interface bus_if;\n\
           logic req;\n\
           modport master (output req);\n\
         endinterface\n\
         module m(input [7:0] d, bus_if.master bus, input [1:0] e, interface any_bus, output y);\n\
         endmodule\n",
    );
    let m = module(&design, "m");
    use PortDir::{InOut, Input, Output};
    let ports: Vec<(&str, PortDir, Option<BitRange>)> = m
        .ports
        .iter()
        .map(|p| (p.name.as_str(), p.dir, p.range.clone()))
        .collect();
    assert_eq!(
        ports,
        [
            ("d", Input, Some(BitRange::numeric(7, 0))),
            ("bus", InOut, None),
            ("e", Input, Some(BitRange::numeric(1, 0))),
            ("any_bus", InOut, None),
            ("y", Output, None),
        ]
    );
}

#[test]
fn ranges_evaluate_signs_and_parentheses_and_keep_other_expressions() {
    let design = parse_source(
        "verilog_ranges",
        "module rng #(parameter W = 4) (input [(3+4):-(1-1)] p, input [-1:-4] n,\n\
           input [W*2-1:0] s, input [2147483648-1:0] big);\n\
         endmodule\n",
    );
    let m = module(&design, "rng");
    let range = |name: &str| m.port(m.find_port(name).unwrap()).range.clone().unwrap();
    assert_eq!(range("p"), BitRange::numeric(7, 0));
    assert_eq!(range("n"), BitRange::numeric(-1, -4));
    assert_eq!(
        range("s"),
        BitRange {
            msb: None,
            lsb: Some(0),
            expr: Some("W*2-1:0".into())
        }
    );
    assert_eq!(range("big"), BitRange::numeric(i32::MAX, 0));
}
