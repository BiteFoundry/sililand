//! Phase A2 logic sandbox: 4-state Liberty evaluation, flattening, cell
//! dispatch, drivers, feedback and the sequential path.

use std::path::PathBuf;
use std::sync::Arc;

use sililand::ir::Design;
use sililand::liberty::{load_liberty_with_seq, parse_liberty_str_with_seq};
use sililand::sim::{Bit4, MAX_SANDBOX_STEPS, SimMetadata, SimSession, TRIM_STEPS};
use sililand::tui::LoadConfig;
use sililand::vcd::{LogicVal, SignalSeriesId, VcdData};
use sililand::verilog::parse_verilog_str_with_sim_meta;

use Bit4::{One, X, Z, Zero};

const LIB: &str = "fixtures/synopsys/mini_stdcell.lib";

fn load(paths: &[&str], lib: &[&str]) -> (Design, SimMetadata) {
    LoadConfig {
        paths: paths.iter().map(PathBuf::from).collect(),
        lib: lib.iter().map(PathBuf::from).collect(),
        ..LoadConfig::default()
    }
    .load_with_sim_meta()
    .unwrap()
}

fn bits(v: u64, w: usize) -> Vec<Bit4> {
    (0..w).map(|i| Bit4::from_bool((v >> i) & 1 == 1)).collect()
}

struct Sim {
    s: SimSession,
    vcd: VcdData,
}

impl Sim {
    fn new(d: &Design, top: &str, meta: &SimMetadata) -> Self {
        let top = d.find_module(top).unwrap();
        let (s, vcd) = SimSession::build(d, top, meta).unwrap();
        Sim { s, vcd }
    }

    /// Verilog `src` over the mini standard-cell library.
    fn verilog(src: &str, top: &str) -> Self {
        let (lib, seq) = load_liberty_with_seq(&[PathBuf::from(LIB)]).unwrap();
        Self::with_lib(src, top, lib, seq)
    }

    fn with_lib(
        src: &str,
        top: &str,
        lib: sililand::ir::CellLibrary,
        seq: sililand::liberty::SeqCells,
    ) -> Self {
        let mut meta = SimMetadata {
            seq_cells: seq,
            ..SimMetadata::default()
        };
        let d =
            parse_verilog_str_with_sim_meta(src, "t.v", Some(Arc::new(lib)), &mut meta).unwrap();
        Self::new(&d, top, &meta)
    }

    fn port(&self, name: &str) -> usize {
        self.s
            .ports()
            .iter()
            .position(|p| p.name == name)
            .unwrap_or_else(|| panic!("{name}"))
    }

    fn set(&mut self, name: &str, v: u64) {
        let i = self.port(name);
        let w = self.s.ports()[i].width();
        self.s.set_input(i, &bits(v, w), &mut self.vcd);
    }

    fn set_bits(&mut self, name: &str, b: &[Bit4]) {
        let i = self.port(name);
        self.s.set_input(i, b, &mut self.vcd);
    }

    fn get(&self, path: &str) -> Vec<Bit4> {
        self.s.net_value(path).unwrap_or_else(|| panic!("{path}"))
    }

    /// `path`'s value, `None` when any bit is unknown.
    fn num(&self, path: &str) -> Option<u64> {
        self.get(path)
            .iter()
            .enumerate()
            .try_fold(0, |acc, (i, b)| match b {
                Zero => Some(acc),
                One => Some(acc | 1 << i),
                _ => None,
            })
    }

    fn pulse(&mut self) {
        self.s.pulse(&mut self.vcd);
    }
}

/// A one-cell wrapper module named `t`.
fn wrap(cell: &str, ins: &[&str], outs: &[&str]) -> String {
    let all: Vec<&str> = ins.iter().chain(outs).copied().collect();
    let conns: Vec<String> = all
        .iter()
        .map(|p| format!(".{p}({})", p.to_lowercase()))
        .collect();
    let lower = |v: &[&str]| {
        v.iter()
            .map(|p| p.to_lowercase())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let ins_decl = if ins.is_empty() {
        String::new()
    } else {
        format!("input {};", lower(ins))
    };
    format!(
        "module t({}); {ins_decl} output {}; {cell} u0 ({}); endmodule",
        lower(&all),
        lower(outs),
        conns.join(", ")
    )
}

#[test]
fn liberty_4state_eval_and_seq_meta() {
    type F = fn(&[bool]) -> Vec<bool>;
    let comb: [(&str, &[&str], &[&str], F); 16] = [
        ("INV_X1", &["A"], &["Y"], |v| vec![!v[0]]),
        ("BUF_X1", &["A"], &["Y"], |v| vec![v[0]]),
        ("NAND2_X1", &["A", "B"], &["Y"], |v| vec![!(v[0] & v[1])]),
        ("NOR2_X1", &["A", "B"], &["Y"], |v| vec![!(v[0] | v[1])]),
        ("AND2_X1", &["A", "B"], &["Y"], |v| vec![v[0] & v[1]]),
        ("OR2_X1", &["A", "B"], &["Y"], |v| vec![v[0] | v[1]]),
        ("XOR2_X1", &["A", "B"], &["Y"], |v| vec![v[0] ^ v[1]]),
        ("XNOR2_X1", &["A", "B"], &["Y"], |v| vec![!(v[0] ^ v[1])]),
        ("AOI21_X1", &["A1", "A2", "B"], &["Y"], |v| {
            vec![!((v[0] & v[1]) | v[2])]
        }),
        ("OAI21_X1", &["A1", "A2", "B"], &["Y"], |v| {
            vec![!((v[0] | v[1]) & v[2])]
        }),
        ("MUX2_X1", &["A", "B", "S"], &["Y"], |v| {
            vec![if v[2] { v[1] } else { v[0] }]
        }),
        (
            "MUX4_X1",
            &["D0", "D1", "D2", "D3", "S0", "S1"],
            &["Y"],
            |v| vec![v[usize::from(v[4]) + 2 * usize::from(v[5])]],
        ),
        ("HA_X1", &["A", "B"], &["S", "CO"], |v| {
            vec![v[0] ^ v[1], v[0] & v[1]]
        }),
        ("FA_X1", &["A", "B", "CI"], &["S", "CO"], |v| {
            vec![
                v[0] ^ v[1] ^ v[2],
                (v[0] & v[1]) | (v[0] & v[2]) | (v[1] & v[2]),
            ]
        }),
        ("TIEH_X1", &[], &["Y"], |_| vec![true]),
        ("TIEL_X1", &[], &["Y"], |_| vec![false]),
    ];
    for (cell, ins, outs, f) in comb {
        let mut sim = Sim::verilog(&wrap(cell, ins, outs), "t");
        for row in 0..1u64 << ins.len() {
            let v: Vec<bool> = (0..ins.len()).map(|i| (row >> i) & 1 == 1).collect();
            for (i, p) in ins.iter().enumerate() {
                sim.set(&p.to_lowercase(), u64::from(v[i]));
            }
            let want = f(&v);
            for (o, w) in outs.iter().zip(want) {
                assert_eq!(
                    sim.get(&o.to_lowercase()),
                    vec![Bit4::from_bool(w)],
                    "{cell} {o} row {row}"
                );
            }
        }
    }
    // Controlling values through real cells: 0 & X = 0, 1 | X = 1, MUX2 with
    // an unknown select keeps agreeing data.
    let mut sim = Sim::verilog(&wrap("AND2_X1", &["A", "B"], &["Y"]), "t");
    sim.set_bits("b", &[X]);
    assert_eq!(sim.get("y"), vec![Zero]);
    sim.set("a", 1);
    assert_eq!(sim.get("y"), vec![X]);
    let mut sim = Sim::verilog(&wrap("OR2_X1", &["A", "B"], &["Y"]), "t");
    sim.set_bits("b", &[Z]);
    sim.set("a", 1);
    assert_eq!(sim.get("y"), vec![One]);
    let mut sim = Sim::verilog(&wrap("MUX2_X1", &["A", "B", "S"], &["Y"]), "t");
    sim.set_bits("s", &[X]);
    assert_eq!(
        sim.get("y"),
        vec![Zero],
        "(A & !S) | (B & S) with A = B = 0"
    );
    sim.set("a", 1);
    assert_eq!(sim.get("y"), vec![X]);

    // Sequential cells of the fixture library.
    let mut ff = Sim::verilog(&wrap("DFFR_X1", &["CK", "D", "RN"], &["Q"]), "t");
    assert!(ff.s.ports()[ff.port("ck")].clock);
    ff.set("rn", 1);
    ff.set("d", 1);
    assert_eq!(ff.get("q"), vec![Zero]);
    ff.pulse();
    assert_eq!(ff.get("q"), vec![One]);
    ff.set("rn", 0);
    assert_eq!(ff.get("q"), vec![Zero], "asynchronous clear");
    let mut latch = Sim::verilog(&wrap("DLATCH_X1", &["G", "D"], &["Q"]), "t");
    assert!(
        !latch.s.ports()[latch.port("g")].clock,
        "a latch enable is no clock"
    );
    latch.set("d", 1);
    assert_eq!(latch.get("q"), vec![Zero]);
    latch.set("g", 1);
    assert_eq!(latch.get("q"), vec![One], "transparent");
    latch.set("g", 0);
    latch.set("d", 0);
    assert_eq!(latch.get("q"), vec![One], "holds");

    // In-memory cells: precedence, inverted outputs, clear/preset polarity and
    // simultaneous clear + preset.
    let src = r#"library (t) {
      cell (PREC) {
        pin (A) { direction : input ; } pin (B) { direction : input ; } pin (C) { direction : input ; }
        pin (Y) { direction : output ; function : "A & B ^ C" ; }
      }
      cell (DFFRS) {
        ff (IQ, IQN) { clocked_on : "CK" ; next_state : "D" ; clear : "!RN" ; preset : "S" ;
          clear_preset_var1 : L ; clear_preset_var2 : L ; }
        pin (CK) { direction : input ; clock : true ; } pin (D) { direction : input ; }
        pin (RN) { direction : input ; } pin (S) { direction : input ; }
        pin (Q) { direction : output ; function : "IQ" ; }
        pin (QN) { direction : output ; function : "IQN" ; }
        pin (QB) { direction : output ; function : "!IQ" ; }
      }
      cell (DFFX) {
        ff (IQ, IQN) { clocked_on : "!CKN" ; next_state : "D" ; clear : "R" ; preset : "!SN" ; }
        pin (CKN) { direction : input ; } pin (D) { direction : input ; }
        pin (R) { direction : input ; } pin (SN) { direction : input ; }
        pin (Q) { direction : output ; function : "IQ" ; }
        pin (QN) { direction : output ; function : "IQN" ; }
      }
    }"#;
    let (lib, seq) = parse_liberty_str_with_seq(src, "t.lib").unwrap();
    let meta = &seq["DFFRS"];
    assert_eq!(
        (meta.state_var.as_str(), meta.state_inv_var.as_deref()),
        ("IQ", Some("IQN"))
    );
    assert_eq!(meta.clear.as_deref(), Some("!RN"));
    assert_eq!(meta.clear_preset.var1.as_deref(), Some("L"));
    let mut p = Sim::with_lib(
        &wrap("PREC", &["A", "B", "C"], &["Y"]),
        "t",
        lib.clone(),
        seq.clone(),
    );
    p.set("c", 1);
    assert_eq!(p.get("y"), vec![Zero], "A & (B ^ C), not (A & B) ^ C");
    let mut f = Sim::with_lib(
        &wrap("DFFRS", &["CK", "D", "RN", "S"], &["Q", "QN", "QB"]),
        "t",
        lib.clone(),
        seq.clone(),
    );
    f.set("rn", 1);
    assert_eq!(
        [f.get("q"), f.get("qn"), f.get("qb")],
        [vec![Zero], vec![One], vec![One]]
    );
    f.set("s", 1);
    assert_eq!(
        [f.get("q"), f.get("qn"), f.get("qb")],
        [vec![One], vec![Zero], vec![Zero]],
        "preset"
    );
    f.set("rn", 0);
    assert_eq!(
        [f.get("q"), f.get("qn"), f.get("qb")],
        [vec![Zero], vec![Zero], vec![One]],
        "both: L/L"
    );
    f.set("s", 0);
    assert_eq!(f.get("q"), vec![Zero], "clear");
    let mut x = Sim::with_lib(
        &wrap("DFFX", &["CKN", "D", "R", "SN"], &["Q", "QN"]),
        "t",
        lib,
        seq,
    );
    assert_eq!(
        [x.get("q"), x.get("qn")],
        [vec![One], vec![Zero]],
        "SN=0 presets (active low)"
    );
    x.set("sn", 1);
    assert_eq!(x.get("q"), vec![One], "holds after the preset releases");
    x.set("ckn", 1);
    assert_eq!(x.get("q"), vec![One], "no edge on the rising CKN");
    x.set("ckn", 0);
    assert_eq!(
        [x.get("q"), x.get("qn")],
        [vec![Zero], vec![One]],
        "clocked on the falling CKN edge"
    );
    x.set("r", 1);
    x.set("sn", 0);
    assert_eq!(
        [x.get("q"), x.get("qn")],
        [vec![X], vec![X]],
        "undefined clear+preset"
    );
}

#[test]
fn sim_alu_syn_vg_and_yosys_fixtures() {
    let (d, meta) = load(&["fixtures/synopsys/alu_syn.vg"], &[LIB]);
    let regs = |s: &Sim| (s.num("u_rf/regs[0][0]"), s.num("u_rf/regs[1][0]"));
    let seeded = || {
        let mut s = Sim::new(&d, "alu_top", &meta);
        s.s.seed(vec![("u_rf/U_REG_0".into(), One)], &mut s.vcd);
        s
    };
    let mut s = seeded();
    assert_eq!(s.s.blackbox_count, 0);
    assert_eq!(regs(&s), (Some(1), Some(0)));
    // alu_op = instr[29:28], rs1 = instr[23], rs2 = instr[18]; op_a = Q0 = 1,
    // op_b = Q1 = 0 (rs2 = 1): add/and/or/xor of 1 and 0.
    for (op, want) in [(0, 1), (1, 0), (2, 1), (3, 1)] {
        s.set("instr", (op << 28) | 1 << 18);
        assert_eq!(s.num("result_out"), Some(want), "op {op}");
        assert_eq!(s.num("zero_flag"), Some(1 - want));
    }
    // OR, rd = 1, write: Q1 <- 1 | 0 at the rising edge only.
    s.set("instr", 0x2004_2001);
    assert_eq!(s.num("result_out"), Some(1));
    assert_eq!(
        regs(&s),
        (Some(1), Some(0)),
        "nothing written before the edge"
    );
    s.set("clk", 1);
    assert_eq!(regs(&s), (Some(1), Some(1)), "manual clk 0 -> 1 writes");
    let mut s = seeded();
    s.set("instr", 0x2004_2001);
    s.pulse();
    assert_eq!(regs(&s), (Some(1), Some(1)));
    assert_eq!(s.s.sim_time, 30, "+10 input, +5 +5 pulse");
    // ADD Q0 + Q0 into rd = 0: 1 + 1 = 0 (bit 0).
    let mut s = seeded();
    s.set("instr", 0x0000_0001);
    s.pulse();
    assert_eq!(regs(&s), (Some(0), Some(0)));
    // reg_we = 0: no write.
    let mut s = seeded();
    s.set("instr", 0x2004_2000);
    s.pulse();
    assert_eq!(regs(&s), (Some(1), Some(0)));
    // r restores the seed, R forces every flip-flop to X.
    s.s.reset(true, &mut s.vcd);
    assert_eq!(regs(&s), (None, None));
    s.s.reset(false, &mut s.vcd);
    assert_eq!(regs(&s), (Some(1), Some(0)));

    // Yosys vector cells.
    let (d, meta) = load(&["fixtures/yosys/01_alu_gates.json"], &[]);
    assert!(
        meta.yosys_cell_params
            .values()
            .any(|p| p.contains_key("CLK_POLARITY"))
    );
    let mut y = Sim::new(&d, "alu_gates", &meta);
    y.set("a", 1);
    y.set("b", 2);
    y.set("sel", 1);
    y.pulse();
    assert_eq!((y.num("y"), y.num("is_zero")), (Some(3), Some(0)));
    y.set("sel", 0);
    y.pulse();
    assert_eq!((y.num("y"), y.num("is_zero")), (Some(11), Some(0)));
    y.set("a", 0);
    y.set("b", 0);
    y.set("sel", 1);
    y.pulse();
    assert_eq!((y.num("y"), y.num("is_zero")), (Some(0), Some(1)));

    // Yosys 1-bit primitives, told apart by type and pin names.
    let json = r#"{"modules":{"prims":{"attributes":{"top":"1"},
      "ports":{"c":{"direction":"input","bits":[2]},"d":{"direction":"input","bits":[3]},
        "r":{"direction":"input","bits":[4]},"e":{"direction":"input","bits":[5]},
        "qp":{"direction":"output","bits":[6]},"qn":{"direction":"output","bits":[7]},
        "qr":{"direction":"output","bits":[8]},"lp":{"direction":"output","bits":[9]},
        "ln":{"direction":"output","bits":[10]},"bf":{"direction":"output","bits":[11]},
        "mx":{"direction":"output","bits":[12]}},
      "cells":{
        "u1":{"type":"$_DFF_P_","port_directions":{"C":"input","D":"input","Q":"output"},"connections":{"C":[2],"D":[3],"Q":[6]}},
        "u2":{"type":"$_DFF_N_","port_directions":{"C":"input","D":"input","Q":"output"},"connections":{"C":[2],"D":[3],"Q":[7]}},
        "u3":{"type":"$_DFF_PN0_","port_directions":{"C":"input","D":"input","R":"input","Q":"output"},"connections":{"C":[2],"D":[3],"R":[4],"Q":[8]}},
        "u4":{"type":"$_DLATCH_P_","port_directions":{"E":"input","D":"input","Q":"output"},"connections":{"E":[5],"D":[3],"Q":[9]}},
        "u5":{"type":"$_DLATCH_N_","port_directions":{"E":"input","D":"input","Q":"output"},"connections":{"E":[5],"D":[3],"Q":[10]}},
        "u6":{"type":"$_BUF_","port_directions":{"A":"input","Y":"output"},"connections":{"A":[3],"Y":[11]}},
        "u7":{"type":"$_MUX_","port_directions":{"A":"input","B":"input","S":"input","Y":"output"},"connections":{"A":[3],"B":[4],"S":[5],"Y":[12]}}
      },"netnames":{}}}}"#;
    let path = std::env::temp_dir().join(format!("sililand-a2-prims-{}.json", std::process::id()));
    std::fs::write(&path, json).unwrap();
    let mut meta = SimMetadata::default();
    let d = sililand::yosys::parse_yosys_json_with_sim_meta(&path, None, &mut meta).unwrap();
    let _ = std::fs::remove_file(&path);
    let mut p = Sim::new(&d, "prims", &meta);
    assert!(p.s.ports()[p.port("c")].clock);
    assert!(!p.s.ports()[p.port("e")].clock);
    assert_eq!(p.num("ln"), Some(0), "$_DLATCH_N_ is open while E = 0");
    p.set("d", 1);
    assert_eq!(
        (p.num("bf"), p.num("ln"), p.num("lp")),
        (Some(1), Some(1), Some(0))
    );
    assert_eq!(p.num("mx"), Some(1), "S = 0 selects A");
    p.set("c", 1);
    assert_eq!(
        (p.num("qp"), p.num("qn"), p.num("qr")),
        (Some(1), Some(0), Some(0)),
        "R = 0 holds $_DFF_PN0_ clear"
    );
    p.set("c", 0);
    assert_eq!(p.num("qn"), Some(1), "$_DFF_N_ takes the falling edge");
    p.set("r", 1);
    p.pulse();
    assert_eq!(p.num("qr"), Some(1));
    p.set("e", 1);
    assert_eq!((p.num("lp"), p.num("mx")), (Some(1), Some(1)));
    p.set("d", 0);
    assert_eq!(
        (p.num("lp"), p.num("ln")),
        (Some(0), Some(1)),
        "P open, N closed"
    );
}

#[test]
fn sim_edge_cases_drivers_feedback_rtl_and_hier() {
    // Multi-driver resolution: Z yields, equal values hold, conflict is X.
    let mut m = Sim::verilog(
        "module t(input a, input b, input ea, input eb, output y, output w);
           assign y = ea ? a : 1'bz; assign y = eb ? b : 1'bz;
           assign w = a; assign w = b; endmodule",
        "t",
    );
    assert_eq!((m.get("y"), m.num("w")), (vec![Z], Some(0)));
    m.set("a", 1);
    m.set("ea", 1);
    assert_eq!((m.num("y"), m.get("w")), (Some(1), vec![X]));
    m.set("eb", 1);
    assert_eq!(m.get("y"), vec![X], "1 against 0");
    m.set("b", 1);
    assert_eq!((m.num("y"), m.num("w")), (Some(1), Some(1)));

    // A black box drives X on its outputs only; the input it reads stays known.
    let mut bb = Sim::verilog(
        "module t(input a, output y, output z); mystery u0 (.I(a), .O(y)); assign z = a; endmodule",
        "t",
    );
    assert_eq!(bb.s.blackbox_count, 1);
    bb.set("a", 1);
    assert_eq!(
        (bb.get("y"), bb.num("z"), bb.num("a")),
        (vec![X], Some(1), Some(1))
    );

    // An oscillating loop goes X after the delta limit; 0 & q stays 0.
    let mut osc = Sim::verilog(
        "module t(input en, input k, output q, output y, output u);
           assign q = en ? ~q : 1'b0; assign y = k & q; assign u = k ? 1'b1 : 1'b1; endmodule",
        "t",
    );
    assert_eq!(osc.num("q"), Some(0));
    osc.set("en", 1);
    assert!(osc.s.oscillating());
    assert_eq!((osc.get("q"), osc.num("y")), (vec![X], Some(0)));
    osc.set_bits("k", &[X]);
    assert_eq!(osc.num("u"), Some(1), "X ? 1 : 1 keeps 1");
    osc.set("en", 0);
    assert_eq!(osc.num("q"), Some(0));

    // Manual clock edges, a pulse from high, a latch enable left alone.
    let mut ck = Sim::verilog(
        "module t(input clk, input d, input g, output q, output ql);
           DFFR_X1 f (.CK(clk), .D(d), .RN(1'b1), .Q(q));
           DLATCH_X1 l (.G(g), .D(d), .Q(ql)); endmodule",
        "t",
    );
    ck.set("d", 1);
    ck.set("clk", 1);
    assert_eq!(ck.num("q"), Some(1), "manual 0 -> 1");
    ck.set("d", 0);
    ck.pulse();
    assert_eq!(ck.num("q"), Some(0), "1 -> 0 -> 1 from a high clock");
    assert_eq!(ck.s.input_bits(ck.port("clk")), vec![One]);
    assert_eq!(
        ck.s.input_bits(ck.port("g")),
        vec![Zero],
        "G is never pulsed"
    );

    // Two instances of one module keep their own state.
    let mut h = Sim::verilog(
        "module tff(input clk, input t, output q); wire d;
           XOR2_X1 x (.A(q), .B(t), .Y(d)); DFFR_X1 f (.CK(clk), .D(d), .RN(1'b1), .Q(q)); endmodule
         module top(input clk, input t0, input t1, output q0, output q1);
           tff a (.clk(clk), .t(t0), .q(q0)); tff b (.clk(clk), .t(t1), .q(q1)); endmodule",
        "top",
    );
    h.set("t0", 1);
    h.pulse();
    assert_eq!(
        (h.num("q0"), h.num("q1"), h.num("a/q"), h.num("b/q")),
        (Some(1), Some(0), Some(1), Some(0))
    );
    h.pulse();
    assert_eq!(h.num("q0"), Some(0));

    // Ascending buses, partial LHS writes, constants, replication.
    let mut v = Sim::verilog(
        "module t(input [0:7] a, input b, output [0:7] y, output hi, output lo, output [3:0] p,
                  output [5:0] r, output [3:0] k);
           assign y = ~a; assign hi = a[0]; assign lo = a[7];
           assign p[3:1] = 3'b101; BUF_X1 u (.A(b), .Y(p[0]));
           assign r = {3{a[6:7]}}; assign k = 4'b1xz0; endmodule",
        "t",
    );
    let a = &v.s.ports()[v.port("a")];
    assert_eq!((a.msb, a.lsb, a.index_of(0)), (0, 7, 7), "bit 0 is a[7]");
    v.set("a", 0b0000_0001);
    assert_eq!(
        (v.num("lo"), v.num("hi"), v.num("y")),
        (Some(1), Some(0), Some(0b1111_1110))
    );
    v.set("b", 1);
    assert_eq!(
        v.num("p"),
        Some(0b1011),
        "result_out[31:1]-style write keeps bit 0"
    );
    assert_eq!(v.num("r"), Some(0b01_01_01));
    assert_eq!(v.get("k"), vec![Zero, Z, X, One]);

    // Behavioral RTL (Lab 1) is refused, with or without its metadata.
    let (d, meta) = load(&["fixtures/verilog/02_alu_hier.v"], &[]);
    let top = d.primary_top().unwrap();
    assert!(!meta.behavioral_modules.is_empty());
    let err = SimSession::build(&d, top, &meta).err().unwrap();
    assert!(
        err.0.contains("behavioral") || err.0.contains("unsupported"),
        "{err}"
    );
    assert!(SimSession::build(&d, top, &SimMetadata::default()).is_err());

    // A -> B -> A instantiation cycle.
    let mut meta = SimMetadata::default();
    let d = parse_verilog_str_with_sim_meta(
        "module a(input x, output y); b u (.x(x), .y(y)); endmodule
         module b(input x, output y); a u (.x(x), .y(y)); endmodule",
        "c.v",
        None,
        &mut meta,
    )
    .unwrap();
    let err = SimSession::build(&d, d.find_module("a").unwrap(), &meta)
        .err()
        .unwrap();
    assert!(err.0.contains("instantiates itself"), "{err}");
}

#[test]
fn sandbox_vcd_trim_boundary_keeps_constants() {
    let (d, meta) = load(&["fixtures/synopsys/alu_syn.vg"], &[LIB]);
    let mut s = Sim::new(&d, "alu_top", &meta);
    let vdd = s
        .vcd
        .signals()
        .iter()
        .find(|g| g.name == "VDD")
        .unwrap()
        .series;
    let step = |s: &mut Sim, k: u64| s.set("instr", (k & 1) << 5);
    let mut k = 1;
    while s.vcd.timestamps().len() < MAX_SANDBOX_STEPS - 1 {
        step(&mut s, k);
        k += 1;
    }
    assert_eq!(s.vcd.timestamps().len(), 2_047);
    step(&mut s, k);
    k += 1;
    assert_eq!(s.vcd.timestamps().len(), 2_048, "the limit itself is kept");
    assert_eq!(s.vcd.timestamps()[0], 0);
    let keep = s.vcd.timestamps()[TRIM_STEPS];
    step(&mut s, k);
    assert_eq!(s.vcd.timestamps().len(), 2_049 - TRIM_STEPS);
    assert_eq!(s.vcd.timestamps()[0], keep);
    let changes: Vec<_> = s.vcd.changes(vdd).collect();
    assert_eq!(
        changes.as_slice(),
        [(keep, LogicVal::scalar('1'))],
        "VDD anchored, never X"
    );
    assert_eq!(s.vcd.value_at(vdd, keep), LogicVal::scalar('1'));
    for i in 0..s.vcd.series_count() {
        let mut changes = s.vcd.changes(SignalSeriesId(i as u32));
        assert!(changes.next().is_some_and(|c| c.0 >= keep));
    }
}

#[test]
fn flip_flops_sample_together_on_one_edge() {
    // A two-stage shift register: one edge moves d into q0 only, since q1
    // samples q0 from before the edge.
    let mut h = Sim::verilog(
        "module sr(input clk, input d, output q1);
           wire q0;
           DFFR_X1 f0 (.CK(clk), .D(d), .RN(1'b1), .Q(q0));
           DFFR_X1 f1 (.CK(clk), .D(q0), .RN(1'b1), .Q(q1));
         endmodule",
        "sr",
    );
    h.set("d", 1);
    h.pulse();
    assert_eq!((h.num("q0"), h.num("q1")), (Some(1), Some(0)));
    h.pulse();
    assert_eq!((h.num("q0"), h.num("q1")), (Some(1), Some(1)));
}

/// R07 in release: `cargo test --release --test sim_sandbox -- --ignored --nocapture`.
#[test]
#[ignore = "release timing, run by hand"]
fn sandbox_release_timing() {
    use std::time::Instant;
    let per = |t: Instant, n: u32| t.elapsed().as_secs_f64() * 1e3 / f64::from(n);

    // alu_syn.vg: one clock cycle is two half-cycle events.
    let (d, meta) = load(&["fixtures/synopsys/alu_syn.vg"], &[LIB]);
    let cells = d.module(d.find_module("alu_top").unwrap()).instances.len();
    let mut s = Sim::new(&d, "alu_top", &meta);
    s.set("instr", 0x2004_2001);
    let t = Instant::now();
    for _ in 0..500 {
        s.pulse();
    }
    let alu = per(t, 500);

    // A flat 5,000-cell netlist: 1,000 rows of NAND2, XOR2, OAI21, INV, DFFR.
    let mut src =
        String::from("module flat(input clk, input rn, input [7:0] a, output [7:0] y);\n");
    for i in 0..1_000 {
        let prev = if i == 0 {
            "a[0]".to_string()
        } else {
            format!("q{}", i - 1)
        };
        let (b, c) = (i % 8, (i + 3) % 8);
        src += &format!(
            "  wire n{i}, x{i}, o{i}, d{i}, q{i};\n\
             NAND2_X1 un{i} (.A({prev}), .B(a[{b}]), .Y(n{i}));\n\
             XOR2_X1 ux{i} (.A(n{i}), .B(q{i}), .Y(x{i}));\n\
             OAI21_X1 uo{i} (.A1(x{i}), .A2(n{i}), .B(a[{c}]), .Y(o{i}));\n\
             INV_X1 ui{i} (.A(o{i}), .Y(d{i}));\n\
             DFFR_X1 uf{i} (.CK(clk), .D(d{i}), .RN(rn), .Q(q{i}));\n"
        );
    }
    src += "  assign y = {q999, q998, q997, q996, q995, q994, q993, q992};\nendmodule\n";
    let (lib, seq) = load_liberty_with_seq(&[PathBuf::from(LIB)]).unwrap();
    let mut meta = SimMetadata {
        seq_cells: seq,
        ..SimMetadata::default()
    };
    let t = Instant::now();
    let d5k = parse_verilog_str_with_sim_meta(&src, "flat.v", Some(Arc::new(lib)), &mut meta);
    let parse = per(t, 1);
    let t = Instant::now();
    let mut flat = Sim::new(&d5k.unwrap(), "flat", &meta);
    let build = per(t, 1);
    flat.set("rn", 1);
    flat.set("a", 0xA5);
    let t = Instant::now();
    for _ in 0..200 {
        flat.pulse();
    }
    let flat_clock = per(t, 200);
    assert!(flat.num("y").is_some(), "a known state after 200 clocks");

    // The trim boundary: the steps that make 2,048 and then 2,049 timestamps.
    let mut k = 0;
    while s.vcd.timestamps().len() < MAX_SANDBOX_STEPS - 1 {
        k += 1;
        s.set("instr", (k & 1) << 5);
    }
    let mut step = |s: &mut Sim| {
        k += 1;
        let t = Instant::now();
        s.set("instr", (k & 1) << 5);
        (s.vcd.timestamps().len(), per(t, 1))
    };
    let (at_limit, over) = (step(&mut s), step(&mut s));
    assert_eq!((at_limit.0, over.0), (2_048, 2_049 - TRIM_STEPS));

    println!("alu_syn.vg ({cells} cells): {alu:.4} ms per clock");
    println!(
        "flat 5k cells: parse {parse:.1} ms, sandbox build {build:.1} ms, {flat_clock:.4} ms per clock"
    );
    println!(
        "trim: step to 2,048 {:.4} ms, step to 2,049 (trimmed to {}) {:.4} ms",
        at_limit.1, over.0, over.1
    );
    if !cfg!(debug_assertions) {
        assert!(alu <= 2.0 && flat_clock <= 2.0, "R07: 1 clock within 2 ms");
    }
}
