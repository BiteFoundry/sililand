use std::fs;
use std::io::BufReader;
use std::path::PathBuf;

use sililand::ir::{CellLibrary, CellMeta, GateKind, PortDir, SeqKind};
use sililand::liberty::{
    classify_gate_kind, load_liberty, parse_liberty_reader, parse_liberty_str,
};

fn parse(src: &str) -> CellLibrary {
    parse_liberty_str(src, "t.lib").unwrap()
}

fn parse_err(src: &str) -> String {
    parse_liberty_str(src, "t.lib").unwrap_err().to_string()
}

fn pin_names(cell: &CellMeta) -> Vec<&str> {
    cell.pins.iter().map(|p| p.name.as_str()).collect()
}

fn approx(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-12)
}

/// A combinational cell `C` declaring its PG pins first (one even with
/// `direction : input`), then `inputs`, then `(output, function)` pairs.
fn comb_cell(inputs: &[&str], outputs: &[(&str, &str)]) -> CellMeta {
    let mut body = String::from(
        "pg_pin (VDD) { pg_type : primary_power; direction : input; }\n\
         pg_pin (VSS) { pg_type : primary_ground; }\n",
    );
    for i in inputs {
        body += &format!("pin ({i}) {{ direction : input; capacitance : 0.001; }}\n");
    }
    for (o, f) in outputs {
        body += &format!(
            "pin ({o}) {{ direction : output; function : \"{f}\";\n\
             timing () {{ related_pin : \"{}\"; cell_rise (t) {{ values (\"1, 2\"); }} }} }}\n",
            inputs.first().unwrap_or(&"")
        );
    }
    let lib = parse(&format!("library (t) {{\ncell (C) {{\n{body}}}\n}}\n"));
    let cell = lib.get("C").unwrap().clone();
    assert_eq!(classify_gate_kind(&cell), cell.gate_kind);
    cell
}

fn kind(inputs: &[&str], function: &str) -> GateKind {
    comb_cell(inputs, &[("Y", function)]).gate_kind
}

#[test]
fn combinational_functions_classify_by_truth_table() {
    use GateKind::*;
    let ab: &[&str] = &["A", "B"];
    let abs: &[&str] = &["A", "B", "S"];
    let aoi: &[&str] = &["A1", "A2", "B"];
    let six: &[&str] = &["A", "B", "C", "D", "E", "F"];
    let mux4: &[&str] = &["D0", "D1", "D2", "D3", "S0", "S1"];
    let cases: &[(&[&str], &str, GateKind)] = &[
        (&["A"], "!A", Not),
        (&["A"], "A'", Not),
        (&["A"], "(A)", Other), // BUF: 1-variable identity
        (ab, "A & B", And),
        (ab, "A*B", And),
        (ab, "A B", And),
        (&["A", "B", "C"], "(A B)C", And),
        (six, "A&B&C&D&E&F", And),
        (ab, "!(A & B)", Nand),
        (ab, "!A + !B", Nand), // De Morgan
        (ab, "A' | B'", Nand),
        (ab, "(A B)'", Nand),
        (ab, "A + B", Or),
        (ab, "A | B", Or),
        (ab, "!(A + B)", Nor),
        (ab, "A' B'", Nor),
        (six, "!(A|B|C|D|E|F)", Nor),
        (ab, "A ^ B", Xor),
        (ab, "(A & !B) | (!A & B)", Xor), // SOP
        (ab, "A B' + A' B", Xor),
        (&["A", "B", "C"], "A ^ B ^ C", Xor),
        (ab, "!(A ^ B)", Xnor),
        (ab, "A B + !A !B", Xnor),
        (ab, "!A ^ B", Xnor), // prefix ! binds tighter than ^
        (abs, "(A & !S) | (B & S)", Mux),
        (abs, "(S B) + (S' A)", Mux),
        (abs, "!((A !S) + (B S))", Mux), // MUX2I
        (
            mux4,
            "(D0 !S0 !S1) + (D1 S0 !S1) + (D2 !S0 S1) + (D3 S0 S1)",
            Mux,
        ),
        (
            &["S1", "S0", "D3", "D2", "D1", "D0"],
            "!((D0 !S0 !S1) + (D1 S0 !S1) + (D2 !S0 S1) + (D3 S0 S1))",
            Mux,
        ),
        (abs, "(A & !S) | (A & S)", Other), // ignores B: not a MUX
        (aoi, "!((A1 & A2) | B)", Other),   // AOI21
        (aoi, "!((A1 | A2) & B)", Other),   // OAI21
        (&[], "1", Other),                  // TIEH
        (&[], "0", Other),                  // TIEL
        (&["A", "B", "C", "D", "E", "F", "G"], "A&B&C&D&E&F&G", Other), // > 6 inputs
        (ab, "A $ B", Other),               // unsupported syntax
        (ab, "A & Z", Other),               // not an input pin
        (ab, "(A & B", Other),
        (ab, "A +", Other),
    ];
    for &(inputs, function, want) in cases {
        assert_eq!(kind(inputs, function), want, "{function} over {inputs:?}");
    }

    let aoi21 = comb_cell(aoi, &[("ZN", "!((A1 & A2) | B)")]);
    assert_eq!(aoi21.gate_kind, Other);
    assert_eq!(
        aoi21.find_pin("ZN").unwrap().function.as_deref(),
        Some("!((A1 & A2) | B)")
    );
    assert_eq!(aoi21.find_pin("ZN").unwrap().dir, PortDir::Output);
    let odd = comb_cell(ab, &[("Y", "A $ B")]);
    assert_eq!(
        odd.find_pin("Y").unwrap().function.as_deref(),
        Some("A $ B")
    );
}

#[test]
fn half_and_full_adders_classify_as_add() {
    let ha = comb_cell(&["A", "B"], &[("S", "A ^ B"), ("CO", "A & B")]);
    assert_eq!(ha.gate_kind, GateKind::Add);
    let fa = comb_cell(
        &["A", "B", "CI"],
        &[("CO", "(A B) + (A CI) + (B CI)"), ("S", "A ^ B ^ CI")],
    );
    assert_eq!(fa.gate_kind, GateKind::Add);
    let fa_sop = comb_cell(
        &["A", "B", "CI"],
        &[
            ("S", "(A B' CI') + (A' B CI') + (A' B' CI) + (A B CI)"),
            ("CO", "A B + CI (A + B)"),
        ],
    );
    assert_eq!(fa_sop.gate_kind, GateKind::Add);

    let two_gates = comb_cell(&["A", "B"], &[("Y", "A & B"), ("Z", "A | B")]);
    assert_eq!(two_gates.gate_kind, GateKind::Other);
    let wrong_carry = comb_cell(&["A", "B", "CI"], &[("S", "A ^ B ^ CI"), ("CO", "A B")]);
    assert_eq!(wrong_carry.gate_kind, GateKind::Other);
}

#[test]
fn ff_and_latch_groups_make_sequential_cells() {
    let lib = parse(
        r#"library (seq) {
  cell (DFFR_X1) {
    area : 5.32;
    ff (IQ, IQN) { next_state : "D"; clocked_on : "CK"; clear : "!RN"; }
    pin (CK) { direction : input; }
    pin (D) { direction : input; }
    pin (RN) { direction : input; }
    pin (Q) { direction : output; function : "IQ"; }
  }
  cell (DLATCH_X1) {
    latch (IQ, IQN) { enable : "G"; data_in : "D"; }
    pin (G) { direction : input; }
    pin (D) { direction : input; }
    pin (Q) { direction : output; function : "IQ"; }
  }
  cell (DFFN_BANK) {
    ff_bank (IQ, IQN, 2) { next_state : "D"; clocked_on : "CKN'"; }
    pin (CKN) { direction : input; }
    pin (D) { direction : input; }
  }
  cell (LATCH_BANK) {
    latch_bank (IQ, IQN, 2) { enable : "!E"; data_in : "D"; }
  }
  cell (CKBUF) { pin (A) { direction : input; clock : true; } pin (Y) { direction : output; function : "A"; } }
}"#,
    );
    let dff = lib.get("DFFR_X1").unwrap();
    assert_eq!(dff.seq, Some(SeqKind::FlipFlop));
    assert_eq!(dff.gate_kind, GateKind::Dff);
    assert_eq!(dff.area, Some(5.32));
    assert_eq!(pin_names(dff), ["CK", "D", "RN", "Q"]);
    let clocks: Vec<bool> = dff.pins.iter().map(|p| p.is_clock).collect();
    assert_eq!(clocks, [true, false, false, false]);

    let latch = lib.get("DLATCH_X1").unwrap();
    assert_eq!(latch.seq, Some(SeqKind::Latch));
    assert_eq!(latch.gate_kind, GateKind::Dff);
    assert!(latch.find_pin("G").unwrap().is_clock);
    assert!(!latch.find_pin("D").unwrap().is_clock);

    let bank = lib.get("DFFN_BANK").unwrap();
    assert_eq!(bank.seq, Some(SeqKind::FlipFlop));
    assert!(bank.find_pin("CKN").unwrap().is_clock);
    assert_eq!(lib.get("LATCH_BANK").unwrap().seq, Some(SeqKind::Latch));
    assert_eq!(lib.get("LATCH_BANK").unwrap().gate_kind, GateKind::Dff);

    let ckbuf = lib.get("CKBUF").unwrap();
    assert!(ckbuf.find_pin("A").unwrap().is_clock);
    assert_eq!((ckbuf.seq, ckbuf.gate_kind), (None, GateKind::Other));
}

#[test]
fn signal_pins_precede_pg_pins_and_internal_pins_are_skipped() {
    let lib = parse(
        r#"library (t) {
  cell (INV_X1) {
    pg_pin (VDD) { pg_type : primary_power; voltage_name : VDD; }
    pg_pin (VSS) { pg_type : primary_ground; }
    pin (A) { direction : input; capacitance : 0.002; related_power_pin : VDD; }
    pin (X) { direction : internal; function : "!A"; }
    pin (Y) { direction : "output"; function : "!A"; }
  }
  cell (AND2_X1) {
    pin (A1, A2) { direction : input; capacitance : 0.001; }
    pin (ZN) { direction : output; function : "A1 & A2"; }
  }
}"#,
    );
    let inv = lib.get("INV_X1").unwrap();
    assert_eq!(pin_names(inv), ["A", "Y", "VDD", "VSS"]);
    let pg: Vec<bool> = inv.pins.iter().map(|p| p.is_pg).collect();
    assert_eq!(pg, [false, false, true, true]);
    let dirs: Vec<PortDir> = inv.pins.iter().map(|p| p.dir).collect();
    assert_eq!(
        dirs,
        [
            PortDir::Input,
            PortDir::Output,
            PortDir::InOut,
            PortDir::InOut
        ]
    );
    assert_eq!(inv.find_pin("A").unwrap().capacitance_pf, Some(0.002));
    assert_eq!(inv.find_pin("Y").unwrap().capacitance_pf, None);
    assert_eq!(inv.find_pin("Y").unwrap().function.as_deref(), Some("!A"));
    assert_eq!(inv.gate_kind, GateKind::Not);
    assert_eq!(inv.area, None);

    let and2 = lib.get("AND2_X1").unwrap();
    assert_eq!(pin_names(and2), ["A1", "A2", "ZN"]);
    assert_eq!(and2.find_pin("A2").unwrap().dir, PortDir::Input);
    assert_eq!(and2.find_pin("A2").unwrap().capacitance_pf, Some(0.001));
    assert_eq!(and2.gate_kind, GateKind::And);
}

#[test]
fn bus_emits_member_pins_or_the_bus_once() {
    let lib = parse(
        r#"library (t) {
  type (bus2) { base_type : array; data_type : bit; bit_width : 2; bit_from : 1; bit_to : 0; }
  cell (REG2) {
    pg_pin (VDD) { pg_type : primary_power; }
    bus (D) {
      bus_type : bus2;
      direction : input;
      capacitance : 0.003;
      pin (D[1]) { timing () { related_pin : "CK"; } }
      pin (D[0]) { capacitance : 0.004; }
    }
    bus (Q) { bus_type : bus2; direction : output; }
    pin (CK) { direction : input; clock : true; }
  }
}"#,
    );
    let reg = lib.get("REG2").unwrap();
    assert_eq!(pin_names(reg), ["D[1]", "D[0]", "Q", "CK", "VDD"]);
    let d1 = reg.find_pin("D[1]").unwrap();
    assert_eq!((d1.dir, d1.capacitance_pf), (PortDir::Input, Some(0.003)));
    assert_eq!(reg.find_pin("D[0]").unwrap().capacitance_pf, Some(0.004));
    assert_eq!(reg.find_pin("Q").unwrap().dir, PortDir::Output);
    assert!(reg.find_pin("CK").unwrap().is_clock);
    assert!(reg.find_pin("D").is_none());
}

fn temp_lib(name: &str, src: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("sililand_liberty_{}_{name}", std::process::id()));
    fs::write(&path, src).unwrap();
    path
}

#[test]
fn capacitive_load_unit_is_per_file_and_files_merge_in_order() {
    let a = temp_lib(
        "a.lib",
        r#"library (a) {
  capacitive_load_unit (1, ff);
  cell (INV_X1) { area : 1.0; pin (A) { direction : input; capacitance : 2.5; } pin (Y) { direction : output; function : "!A"; } }
  cell (AND2_X1) { pin (A, B) { direction : input; capacitance : 1.5; } pin (Y) { direction : output; function : "A B"; } }
}"#,
    );
    let b = temp_lib(
        "b.lib",
        r#"library (b) {
  cell (INV_X1) { area : 2.0; pin (A) { direction : input; capacitance : 0.004; } pin (Y) { direction : output; function : "A'"; } }
}"#,
    );

    let lib = load_liberty(&[a.clone(), b.clone()]).unwrap();
    assert_eq!(lib.len(), 2);
    let inv = lib.get("INV_X1").unwrap();
    assert_eq!(inv.area, Some(2.0));
    // b.lib has no unit of its own: back to 1 pF, not a.lib's ff.
    assert_eq!(inv.find_pin("A").unwrap().capacitance_pf, Some(0.004));
    assert_eq!(inv.gate_kind, GateKind::Not);
    let and2 = lib.get("AND2_X1").unwrap();
    assert!(approx(and2.find_pin("B").unwrap().capacitance_pf, 0.0015));
    assert_eq!(and2.gate_kind, GateKind::And);

    let reversed = load_liberty(&[b.clone(), a.clone()]).unwrap();
    let inv = reversed.get("INV_X1").unwrap();
    assert_eq!(inv.area, Some(1.0));
    assert!(approx(inv.find_pin("A").unwrap().capacitance_pf, 0.0025));

    assert!(load_liberty(&[]).unwrap().is_empty());
    let missing = load_liberty(&[a.with_extension("missing")]).unwrap_err();
    assert!(missing.to_string().contains("cannot read Liberty file"));

    let bad = temp_lib(
        "bad.lib",
        "library (bad) {\n  cell (X) {\n    area : wide;\n  }\n}\n",
    );
    let err = load_liberty(&[a.clone(), bad.clone()])
        .unwrap_err()
        .to_string();
    assert_eq!(
        err,
        format!("{}:3: expected a number, found `wide`", bad.display())
    );
    for path in [a, b, bad] {
        fs::remove_file(path).unwrap();
    }

    // pf / nf units, declared after the cells they scale.
    let lib = parse(
        "library (n) {\n cell (X) { pin (A) { direction : input; capacitance : 2; } }\n capacitive_load_unit (1, nf);\n}\n\
         library (p) { capacitive_load_unit (\"1\", \"pF\"); cell (Z) { pin (A) { capacitance : 3; } } }",
    );
    assert_eq!(lib.get("X").unwrap().pins[0].capacitance_pf, Some(2000.0));
    assert_eq!(lib.get("Z").unwrap().pins[0].capacitance_pf, Some(3.0));
}

#[test]
fn malformed_input_reports_file_and_line() {
    let cases = [
        (
            "library (t) {\n  cell (A) {\n    area : 1;\n",
            "t.lib:2: unclosed `{`",
        ),
        (
            "library (t) {\n cell (A) {\n  pin (A) { function : \"A&B ; }\n }\n}\n",
            "t.lib:3: unterminated string",
        ),
        (
            "library (t) {\n/* never closed\n cell (A) { }\n}\n",
            "t.lib:2: unterminated `/*` comment",
        ),
        ("library (t) {\n}\n}\n", "t.lib:3: unmatched `}`"),
        (
            "library (t) {\n cell (A) {\n  area : big;\n }\n}\n",
            "t.lib:3: expected a number, found `big`",
        ),
        (
            "library (t) {\n cell (A) {\n  pin (A) { direction : sideways; }\n }\n}\n",
            "t.lib:3: unknown direction `sideways`",
        ),
        (
            "library (t) {\n cell (A) {\n  pin (A) { direction input; }\n }\n}\n",
            "t.lib:3: expected `:` or `(` after `direction`, found `input`",
        ),
        (
            "library (t) {\n cell (A) {\n  pin (A { }\n }\n}\n",
            "t.lib:3: expected `)`, found `{`",
        ),
        (
            "library (t) {\n capacitive_load_unit (1, mf);\n}\n",
            "t.lib:2: expected `capacitive_load_unit (<value>, ff|pf|nf)`",
        ),
        (
            "VERSION 5.8 ;\nMACRO INV_X1\nEND INV_X1\n",
            "t.lib:1: expected `:` or `(` after `VERSION`, found `5.8`",
        ),
        (
            "// netlist\nmodule top (a, y);\n  input a;\nendmodule\n",
            "t.lib:2: expected `:` or `(` after `module`, found `top`",
        ),
        ("\n\ncell (A) { }\n", "t.lib:3: expected a `library` group"),
        ("/* nothing here */\n", "t.lib: no `library` group found"),
    ];
    for (src, want) in cases {
        assert_eq!(parse_err(src), want, "{src:?}");
    }
}

/// Comments, escaped quotes, `\` continuations and braces inside strings and
/// comments around nested LUT groups, followed by more cells.
const STREAM: &str = concat!(
    "/* header { with braces } and \"quotes\"\n",
    "   on two lines **/\n",
    "library (stream) { // trailing } comment \" with a quote\n",
    "  capacitive_load_unit (1, ff) ;\n",
    "  comment : \"escaped \\\" quote, } { braces, // slashes /* and a backslash \\\\\" ;\n",
    "  lu_table_template (delay_7x7) {\n",
    "    variable_1 : input_net_transition ;\n",
    "    index_1 (\"0.01, 0.02, \\\n",
    "0.04\") ;\n",
    "  }\n",
    "  cell (NAND2_X1) {\n",
    "    area : 0.798 ;\n",
    "    pin (A1, A2) { direction : input ; capacitance : 1.5 ; }\n",
    "    pin (ZN) {\n",
    "      direction : output ;\n",
    "      function : \"!(A1 & \\\n",
    "A2)\" ;\n",
    "      timing () {\n",
    "        related_pin : \"A1\" ;\n",
    "        cell_rise (delay_7x7) {\n",
    "          index_1 (\"0.01, 0.02\") ;\n",
    "          values (\"0.1, 0.2\", \\\n",
    "                  \"0.3, 0.4 /* not a comment */ }\") ;\n",
    "        }\n",
    "        internal_power () { rise_power (p) { values (\"1, 2\") ; } /* } */ }\n",
    "      }\n",
    "    }\n",
    "  }\n",
    "  cell (XOR2_X1) {\n",
    "    area : 1.596 ; // after the LUTs\n",
    "    pin (A) { direction : input ; }\n",
    "    pin (B) { direction : input ; }\n",
    "    pin (Z) { direction : output ; function : \"(A B') + (A' B)\" ; }\n",
    "    leakage_power () { when : \"!A\" ; value : 1.0 ; }\n",
    "    ccsn_first_stage () { dc_current (ccsn) { values (\"1, }\", \\\r\n \"2\") ; } }\n",
    "  }\n",
    "  cell (INV_X1) { pin (A) { direction : input ; } pin (ZN) { direction : output ; function : \"A'\" ; } }\n",
    "}\n",
);

fn stream(src: &str, cap: usize) -> anyhow::Result<CellLibrary> {
    parse_liberty_reader(BufReader::with_capacity(cap, src.as_bytes()), "s.lib")
}

fn line_of(src: &str, needle: &str) -> usize {
    src[..src.find(needle).unwrap()].matches('\n').count() + 1
}

#[test]
fn tiny_buffers_stream_the_same_library_and_line_numbers() {
    let whole = parse_liberty_str(STREAM, "s.lib").unwrap();
    assert_eq!(whole.len(), 3);
    let nand = whole.get("NAND2_X1").unwrap();
    assert_eq!(nand.gate_kind, GateKind::Nand);
    assert_eq!(nand.area, Some(0.798));
    assert_eq!(pin_names(nand), ["A1", "A2", "ZN"]);
    assert_eq!(
        nand.find_pin("ZN").unwrap().function.as_deref(),
        Some("!(A1 & A2)")
    );
    assert!(approx(nand.find_pin("A2").unwrap().capacitance_pf, 0.0015));
    let xor = whole.get("XOR2_X1").unwrap();
    assert_eq!((xor.gate_kind, xor.area), (GateKind::Xor, Some(1.596)));
    assert_eq!(pin_names(xor), ["A", "B", "Z"]);
    assert_eq!(whole.get("INV_X1").unwrap().gate_kind, GateKind::Not);

    let bad_area = STREAM.replace("1.596", "1.5x");
    let area_line = line_of(&bad_area, "1.5x");
    assert_eq!(area_line, 30);
    let unclosed = STREAM.replace("\"A'\" ;", "\"A' ;");
    let unclosed_line = line_of(&unclosed, "\"A' ;");
    assert_eq!(unclosed_line, 38);
    let after_lut = STREAM.replace("pin (B) {", "pin (B) {{");
    for cap in 8..=32 {
        assert_eq!(stream(STREAM, cap).unwrap(), whole, "capacity {cap}");
        assert_eq!(
            stream(&bad_area, cap).unwrap_err().to_string(),
            format!("s.lib:{area_line}: expected a number, found `1.5x`"),
            "capacity {cap}"
        );
        assert_eq!(
            stream(&unclosed, cap).unwrap_err().to_string(),
            format!("s.lib:{unclosed_line}: unterminated string"),
            "capacity {cap}"
        );
        assert_eq!(
            stream(&after_lut, cap).unwrap_err().to_string(),
            "s.lib:32: expected an attribute or group name, found `{`",
            "capacity {cap}"
        );
    }
}
