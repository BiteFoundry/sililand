//! Phase L1: the clean-room SPICE deck reader, and where a deck cuts a
//! design, on synthetic decks and `fixtures/synopsys/alu_syn.vg`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::Compression;
use flate2::write::GzEncoder;

use sililand::io::install_read_counter;
use sililand::ir::{Design, ModuleId, PortDir};
use sililand::liberty::{load_liberty, parse_liberty_str};
use sililand::verilog::{ParseOptions, parse_verilog_str, parse_verilog_with_lib};
use sililand_spice::{
    CapDelta, CapKind, CapStatus, CutNet, PinRef, RefNetCap, SpiceCutReport, SpiceDeck,
    SpiceInclude, analyze_cut, load_spice, parse_spice,
};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn deck(text: &str) -> SpiceDeck {
    parse_spice(text).unwrap()
}

/// A directory of its own under the system temp directory, emptied on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("sililand_spice_{}_{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        for entry in fs::read_dir(&self.0).into_iter().flatten().flatten() {
            let _ = fs::remove_file(entry.path());
        }
        let _ = fs::remove_dir(&self.0);
    }
}

fn gz(text: &str) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(text.as_bytes()).unwrap();
    enc.finish().unwrap()
}

// ---- the reader ------------------------------------------------------------

#[test]
fn line_one_is_an_element_or_directive_when_it_reads_as_one_else_the_title() {
    let d = deck("ALU path deck\nR1 a b 1k\n");
    assert_eq!(d.title.as_deref(), Some("ALU path deck"));
    assert_eq!(d.top.resistors[0].ohm, Some(1000.0));
    assert_eq!(d.top.resistors[0].line, 2);

    // An excerpt: line 1 is already an element or a directive.
    let d = deck("R1 a b 1k\nC1 b 0 2f\n");
    assert_eq!(
        (d.title, d.top.resistors.len(), d.top.resistors[0].line),
        (None, 1, 1)
    );
    let d = deck("Xu1 a y inv\n");
    assert_eq!((d.title, &*d.top.instances[0].subckt), (None, "inv"));
    let d = deck(".SUBCKT inv a y\n.ENDS\n");
    assert_eq!(
        (d.title, &d.subckts[0].pins),
        (None, &vec!["a".into(), "y".into()])
    );
    let d = deck("V1 in 0 1.8\n");
    assert_eq!((d.title, d.top.sources.len()), (None, 1));

    // Words that only start like an element or a directive.
    assert_eq!(
        deck("Rising edge study\n").title.as_deref(),
        Some("Rising edge study")
    );
    assert_eq!(
        deck("Vector test 2\n").title.as_deref(),
        Some("Vector test 2")
    );
    assert_eq!(
        deck(".hidden path\n").title.as_deref(),
        Some(".hidden path")
    );
    let d = deck("* written by hand\nR1 a b 1\n");
    assert_eq!(d.title.as_deref(), Some("* written by hand"));
    // Past line 1 the same words are an R without a value, and too few
    // nodes are an error.
    assert_eq!(deck("t\nRising edge study\n").top.resistors[0].ohm, None);
    assert!(parse_spice("t\nR1 a\n").is_err());
}

#[test]
fn subckts_nest_and_keep_their_elements_and_params() {
    let d = deck(
        "deck
.subckt outer a y PARAMS: w=2
.param rl=5
.SUBCKT inner p q
R1 p q rl
.ends inner
Xi a y inner
C1 y 0 1f
.ENDS
R2 top1 top2 3
.end
R3 never read 1
",
    );
    let names: Vec<&str> = d.subckts.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["inner", "outer"]);
    let (inner, outer) = (&d.subckts[0], &d.subckts[1]);
    // The inner R reads the outer local parameter.
    assert_eq!(inner.body.resistors[0].ohm, Some(5.0));
    assert_eq!(outer.pins, ["a", "y"]);
    let params: Vec<_> = outer
        .body
        .params
        .iter()
        .map(|p| (p.name.as_str(), p.value))
        .collect();
    assert_eq!(params, [("w", Some(2.0)), ("rl", Some(5.0))]);
    assert_eq!(
        (outer.body.instances.len(), outer.body.capacitors.len()),
        (1, 1)
    );
    assert_eq!(outer.line, 2);
    // `.ENDS` never ends the deck; `.end` does.
    assert_eq!(d.top.resistors.len(), 1);
    assert_eq!(d.top.resistors[0].name, "R2");
    assert!(d.top.params.is_empty());

    assert!(parse_spice("t\n.ends\n").is_err());
    assert!(parse_spice("t\n.subckt open a\nR1 a 0 1\n").is_err());
}

#[test]
fn continuations_join_past_comment_and_blank_lines() {
    let d = deck("t\nXu1 a\n* between the parts\n+ b\n\n+ c inv\nC1 a 0\n*\n+ 2f\n");
    let x = &d.top.instances[0];
    assert_eq!(
        (&x.nodes, &*x.subckt, x.line),
        (&vec!["a".into(), "b".into(), "c".into()], "inv", 2)
    );
    assert_eq!(
        (d.top.capacitors[0].cap_ff, d.top.capacitors[0].line),
        (Some(2.0), 7)
    );
}

#[test]
fn inline_comments_end_outside_quotes_and_braces_and_keep_dollar_names() {
    let d = deck(
        "t
.param rq=10
R1 n$1 b 1k $ wire
R2 a b 'rq' m=2 ; two in parallel
R3 n$1 0 {rq} $ x
.INCLUDE 'my;file$ x.sp' ; listed
.LIB {a;b} tt
",
    );
    let r = &d.top.resistors;
    assert_eq!((&*r[0].a, r[0].ohm), ("n$1", Some(1000.0)));
    assert_eq!(r[1].ohm, Some(5.0));
    assert_eq!((&*r[2].a, r[2].ohm), ("n$1", Some(10.0)));
    let inc: Vec<_> = d
        .includes
        .iter()
        .map(|i| (i.path.as_str(), i.corner.as_deref()))
        .collect();
    assert_eq!(inc, [("my;file$ x.sp", None), ("{a;b}", Some("tt"))]);
}

#[test]
fn params_take_numbers_aliases_quotes_braces_and_r_c_m() {
    let d = deck(
        "t
.param a=2k b = a c='a' d={b} cf=3f
R1 x y a
R2 x y r=b
R3 x y 'c'
R4 x y {d}
R5 x y 1k m=4
C1 x 0 c = cf m=2
C2 x 0 2f m=0
",
    );
    let ohm: Vec<_> = d.top.resistors.iter().map(|r| r.ohm).collect();
    assert_eq!(
        ohm,
        [
            Some(2000.0),
            Some(2000.0),
            Some(2000.0),
            Some(2000.0),
            Some(250.0)
        ]
    );
    let ff: Vec<_> = d.top.capacitors.iter().map(|c| c.cap_ff).collect();
    assert_eq!(ff, [Some(6.0), Some(2.0)]);
}

#[test]
fn expressions_beyond_a_number_or_a_name_stay_unvalued() {
    let d = deck(
        "t
.param a=2 e='a*2'
R1 x y 'a*2'
R2 x y e
R3 x y
C1 x 0 {a+1}
C2 x 0 undefined
C3 x 0 1k2
",
    );
    assert_eq!(d.top.params[1].value, None);
    assert!(d.top.resistors.iter().all(|r| r.ohm.is_none()));
    assert!(d.top.capacitors.iter().all(|c| c.cap_ff.is_none()));
}

#[test]
fn scale_suffixes_take_the_longest_match_and_skip_units() {
    let d = deck(
        "t
R1 x y 2meg
R2 x y 3m
R3 x y 1mil
R4 x y 50ohm
R5 x y 2.2K
C1 x 0 1.5e-15
C2 x 0 0.2pF
C3 x 0 26fF
C4 x 0 1e-12
C5 x 0 7.5f
",
    );
    let ohm: Vec<_> = d.top.resistors.iter().map(|r| r.ohm.unwrap()).collect();
    let want = [2e6, 3e-3, 25.4e-6, 50.0, 2200.0];
    for (got, want) in ohm.iter().zip(want) {
        assert!((got - want).abs() <= want * 1e-12, "{got} vs {want}");
    }
    let ff: Vec<_> = d.top.capacitors.iter().map(|c| c.cap_ff.unwrap()).collect();
    assert_eq!(ff[0], 1.5);
    assert_eq!(ff[2], 26.0);
    assert_eq!(ff[4], 7.5);
    assert!((ff[1] - 200.0).abs() < 1e-9 && (ff[3] - 1000.0).abs() < 1e-9);
}

#[test]
fn rails_and_globals_make_grounded_caps() {
    let d = deck(
        "t\n.GLOBAL vcc!\nC1 a 0 1f\nC2 a GND 1f\nC3 a vss! 1f\nC4 a VCC 1f\nC5 a b 1f\nC6 a VPWR 1f\n",
    );
    let kinds: Vec<_> = d.top.capacitors.iter().map(|c| c.kind).collect();
    use CapKind::{Coupling, Grounded};
    assert_eq!(
        kinds,
        [Grounded, Grounded, Grounded, Grounded, Coupling, Grounded]
    );
    assert!(d.is_rail("Vdd!") && d.is_rail("vgnd") && !d.is_rail("vddx"));
}

#[test]
fn includes_and_libs_are_listed_and_never_read() {
    let dir = TempDir::new("include");
    let cells = "* would add an element if read\nRcell a b 1\n";
    dir.file("cells.sp", cells.as_bytes());
    dir.file("models.lib", b".lib tt\n.endl\n");
    let text =
        ".INCLUDE 'cells.sp'\n.inc \"cells.sp\"\n.LIB 'models.lib' tt\n.lib models.lib\nR1 a b 1\n";
    let path = dir.file("top.sp", text.as_bytes());

    let counter = Arc::new(AtomicU64::new(0));
    let d = {
        let _counted = install_read_counter(counter.clone());
        load_spice(&path).unwrap()
    };
    // Only the deck itself came off the disk.
    assert_eq!(counter.load(Ordering::Relaxed), text.len() as u64);
    let inc = |path: &str, corner: Option<&str>, line| SpiceInclude {
        path: path.into(),
        corner: corner.map(Into::into),
        line,
    };
    let want = [
        inc("cells.sp", None, 1),
        inc("cells.sp", None, 2),
        inc("models.lib", Some("tt"), 3),
        inc("models.lib", None, 4),
    ];
    assert_eq!(d.includes, want);
    assert_eq!(d.top.resistors.len(), 1);
}

#[test]
fn gzip_decks_load_and_a_cut_trailer_fails_with_or_without_end() {
    let dir = TempDir::new("gz");
    let ended = "t\nR1 a b 1k\n.END\nR2 after the end 1\n";
    let open = "t\nR1 a b 1k\n";
    for (name, text) in [("ended.sp.gz", ended), ("open.sp.gz", open)] {
        let bytes = gz(text);
        let whole = load_spice(&dir.file(name, &bytes)).unwrap();
        assert_eq!(whole, deck(text), "{name}");
        assert_eq!(
            whole.source_path.as_deref(),
            Some(dir.0.join(name).as_path())
        );
        let cut = dir.file(&format!("cut_{name}"), &bytes[..bytes.len() - 4]);
        let err = load_spice(&cut).unwrap_err();
        assert!(
            format!("{err:#}").contains("invalid SPICE deck"),
            "{name}: {err:#}"
        );
    }
    assert!(load_spice(&dir.0.join("missing.sp")).is_err());
}

#[test]
fn equality_ignores_source_paths_and_lines_at_every_depth() {
    let a = "t\n.subckt s p\nR1 p 0 1\n.ends\nXu1 n s\nC1 n 0 1f\n.include 'x.sp'\n.param k=1\nV1 n 0 1\n";
    let b = "t\n\n* moved\n.subckt s p\n\nR1 p 0 1\n.ends\n\nXu1 n s\nC1 n 0 1f\n\n.include 'x.sp'\n.param k=1\nV1 n 0 1\n";
    assert_eq!(deck(a), deck(b));
    assert_ne!(
        deck(a).subckts[0].body.resistors[0].line,
        deck(b).subckts[0].body.resistors[0].line
    );
    assert_ne!(deck(a), deck(&a.replace("R1 p 0 1", "R1 p 0 2")));
    assert_ne!(deck(a), deck(&a.replace("C1 n 0 1f", "C1 n 0")));

    let dir = TempDir::new("eq");
    let loaded = load_spice(&dir.file("a.sp", a.as_bytes())).unwrap();
    assert!(loaded.source_path.is_some());
    assert_eq!(loaded, deck(a));
}

// ---- the cut --------------------------------------------------------------

const LIB: &str = r#"library (spice_l1) {
  capacitive_load_unit (1, pf) ;
  cell (INV_X1) {
    pin (A) { direction : input ; capacitance : 0.0016 ; }
    pin (Y) { direction : output ; function : "!A" ; }
  }
  cell (BUF_X1) {
    pin (A) { direction : input ; capacitance : 0.0016 ; }
    pin (Y) { direction : output ; function : "A" ; }
  }
  cell (NAND2_X1) {
    pin (A) { direction : input ; capacitance : 0.0016 ; }
    pin (B) { direction : input ; capacitance : 0.0017 ; }
    pin (Y) { direction : output ; function : "!(A&B)" ; }
  }
  cell (BANK2_X1) {
    bus (D) {
      bus_type : bus2 ; direction : input ;
      pin (D[1]) { capacitance : 0.002 ; }
      pin (D[0]) { capacitance : 0.003 ; }
    }
    pin (Y) { direction : output ; function : "D[0]" ; }
  }
  cell (MYSTERY) {
    pin (P) { direction : input ; capacitance : 0.001 ; }
  }
}
"#;

/// Module `t` of `src`, linked to [`LIB`] when `lib`.
fn design(src: &str, lib: bool) -> (Design, ModuleId) {
    let lib = lib.then(|| Arc::new(parse_liberty_str(LIB, "spice_l1.lib").unwrap()));
    let d = parse_verilog_str(src, "t.v", lib).unwrap();
    let top = d.find_module("t").unwrap();
    (d, top)
}

/// `alu_syn.vg` linked to `mini_stdcell.lib`, and its top `alu_top`.
fn alu_syn() -> (Design, ModuleId) {
    let lib = load_liberty(&[fixture("synopsys/mini_stdcell.lib")]).unwrap();
    let opts = ParseOptions {
        paths: vec![fixture("synopsys/alu_syn.vg")],
        ..ParseOptions::default()
    };
    let d = parse_verilog_with_lib(&opts, Some(Arc::new(lib))).unwrap();
    let top = d.find_module("alu_top").unwrap();
    (d, top)
}

fn cut(deck_text: &str, (d, top): &(Design, ModuleId)) -> SpiceCutReport {
    analyze_cut(&deck(deck_text), d, *top, |_, _| None, 0.15)
}

/// A reference for every net: `cap` fF and `res` ohm.
fn every(cap: f64, res: Option<f64>) -> impl Fn(&str, Option<i32>) -> Option<RefNetCap> {
    move |net, bit| {
        Some(RefNetCap {
            net_name: bit.map_or(net.into(), |b| format!("{net}[{b}]").into()),
            total_cap_ff: cap,
            total_res_ohm: res,
            line: 1,
            file_name: "ref.spef".into(),
        })
    }
}

fn net<'r>(r: &'r SpiceCutReport, name: &str) -> &'r CutNet {
    let names: Vec<_> = r.nets.iter().map(|n| n.name.as_str()).collect();
    (r.nets.iter().find(|n| n.name == name)).unwrap_or_else(|| panic!("no net {name} in {names:?}"))
}

fn cap<'r>(r: &'r SpiceCutReport, name: &str) -> &'r CapDelta {
    (r.caps.iter().find(|c| c.net == name)).unwrap_or_else(|| panic!("no cap row {name}"))
}

/// `instance.pin` of each pin.
fn pins(d: &Design, top: ModuleId, pins: &[PinRef]) -> Vec<String> {
    let m = d.module(top);
    pins.iter()
        .map(|p| format!("{}.{}", m.instance(p.inst).name, p.pin))
        .collect()
}

/// Each net of the report with the pins the deck binds on it.
fn bound(d: &Design, top: ModuleId, r: &SpiceCutReport) -> Vec<(String, Vec<String>)> {
    (r.nets.iter())
        .map(|n| (n.name.to_string(), pins(d, top, &n.included_pins)))
        .collect()
}

#[test]
fn instances_match_by_x_prefixes_then_case_and_ties_settle_by_cell() {
    let dt = design(
        "module t (input a, output y);
  wire n1, n2, n3, n4, n5;
  INV_X1 u1 (.A(a), .Y(n1));
  BUF_X1 u3 (.A(n1), .Y(n2));
  INV_X1 u4 (.A(n2), .Y(n3));
  BUF_X1 u5 (.A(n3), .Y(n4));
  INV_X1 AB (.A(n4), .Y(n5));
  BUF_X1 aB (.A(n5), .Y(y));
endmodule",
        true,
    );
    let r = cut(
        "t
Xu1 a n1 INV_X1
X_u3 n1 n2 BUF_X1
X/u4 n2 n3 INV_X1
XU5 n3 n4 BUF_X1
Xab n4 n5 INV_X1
XAb n5 y NAND2_X1
Xu1 a n1 BUF_X1
Xnowhere a y INV_X1
",
        &dt,
    );
    let m = dt.0.module(dt.1);
    let got: Vec<_> = (r.instances.iter())
        .map(|i| {
            (
                i.name.as_str(),
                m.instance(i.inst).name.as_str(),
                i.cell_mismatch,
                i.line,
            )
        })
        .collect();
    let want = [
        ("Xu1", "u1", false, 2),
        ("X_u3", "u3", false, 3),
        ("X/u4", "u4", false, 4),
        ("XU5", "u5", false, 5),
        ("Xab", "AB", false, 6),
        ("Xu1", "u1", true, 8),
    ];
    assert_eq!(got, want);
    let unmatched: Vec<_> = r
        .unmatched_instances
        .iter()
        .map(|u| (u.name.as_str(), u.line))
        .collect();
    assert_eq!(unmatched, [("XAb", 7), ("Xnowhere", 9)]);
}

#[test]
fn a_defined_subckt_binds_formal_pins_in_order_and_an_external_one_by_net() {
    let dt = design(
        "module t (input na, input nb, output ny);
  NAND2_X1 u1 (.A(na), .B(nb), .Y(ny));
endmodule",
        true,
    );
    let all = [
        ("na".to_string(), vec!["u1.A".to_string()]),
        ("nb".to_string(), vec!["u1.B".to_string()]),
        ("ny".to_string(), vec!["u1.Y".to_string()]),
    ];
    // External: the nets decide, whatever order the nodes come in.
    for text in ["t\nXu1 na nb ny NAND2_X1\n", "t\nXu1 nb ny na NAND2_X1\n"] {
        assert_eq!(bound(&dt.0, dt.1, &cut(text, &dt)), all, "{text}");
    }
    let defined = "t\n.SUBCKT NAND2_X1 A B Y\n.ENDS\nXu1 na nb ny NAND2_X1\n";
    assert_eq!(bound(&dt.0, dt.1, &cut(defined, &dt)), all);
    // Formal B and A take na and nb: neither pin is on that net.
    let swapped = "t\n.SUBCKT NAND2_X1 B A Y\n.ENDS\nXu1 na nb ny NAND2_X1\n";
    let r = cut(swapped, &dt);
    assert_eq!(
        bound(&dt.0, dt.1, &r),
        [("ny".to_string(), vec!["u1.Y".to_string()])]
    );
}

#[test]
fn a_black_box_inout_without_a_library_is_no_confirmed_load() {
    let src = "module t (input a, output y);
  wire n;
  INV_X1 u1 (.A(a), .Y(n));
  MYSTERY bb (.P(n));
  INV_X1 u2 (.A(n), .Y(y));
endmodule";
    let text = "t\nXu1 a n INV_X1\nXu2 n y INV_X1\n";
    let bare = design(src, false);
    let bb = bare.0.find_module("MYSTERY").unwrap();
    assert_eq!(
        bare.0.effective_pin_dir(bb, "P", PortDir::InOut),
        (PortDir::InOut, None)
    );
    let r = cut(text, &bare);
    let n = net(&r, "n");
    assert!(n.excluded_loads.is_empty() && n.excluded_drivers.is_empty() && !n.cut);
    assert_eq!(pins(&bare.0, bare.1, &n.included_pins), ["u1.Y", "u2.A"]);

    let linked = design(src, true);
    let r = cut(text, &linked);
    let n = net(&r, "n");
    assert_eq!(pins(&linked.0, linked.1, &n.excluded_loads), ["bb.P"]);
    assert!(n.cut);
    assert_eq!(n.missing_pin_cap_ff, Some(1.0));
}

#[test]
fn a_bus_pin_puts_the_capacitance_of_its_formal_bit_on_the_signal_bit() {
    let deck_text = "t\nXua instr[28] z BUF_X1\n";
    let src = |d: &str| {
        format!(
            "module t (input [31:0] instr, output y, output z);
  BUF_X1 ua (.A(instr[28]), .Y(z));
  BANK2_X1 ub (.D({d}), .Y(y));
endmodule"
        )
    };
    // instr[29:28]: D[1] on instr[29], D[0] on instr[28], never D[28].
    let r = cut(deck_text, &design(&src("instr[29:28]"), true));
    let n = net(&r, "instr[28]");
    assert_eq!(n.excluded_loads.len(), 1);
    assert_eq!(n.missing_pin_cap_ff, Some(3.0));
    assert!(n.cut && !n.excluded_ports.is_empty());
    assert!(r.nets.iter().all(|n| n.name != "instr[29]"));
    // Swapped in a concatenation, instr[28] is on D[1].
    let r = cut(deck_text, &design(&src("{instr[28], instr[29]}"), true));
    assert_eq!(net(&r, "instr[28]").missing_pin_cap_ff, Some(2.0));
    // One bit on a two-bit bus lines up with no member.
    let r = cut(deck_text, &design(&src("instr[28]"), true));
    let n = net(&r, "instr[28]");
    assert_eq!((n.excluded_loads.len(), n.missing_pin_cap_ff), (1, None));
}

#[test]
fn the_cut_is_bit_accurate_on_a_bus() {
    let alu = alu_syn();
    let r = cut("t\nXu_dec/U0 instr[28] alu_op[0] BUF_X1\n", &alu);
    let names: Vec<_> = r.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["alu_op[0]", "instr[28]"]);
    let instr = net(&r, "instr[28]");
    assert!(instr.cut && instr.excluded_loads.is_empty() && instr.excluded_ports.len() == 1);
    let op = net(&r, "alu_op[0]");
    assert_eq!(
        pins(&alu.0, alu.1, &op.excluded_loads),
        ["u_alu/U_MUX_0.S", "u_alu/U_MUX_1.S"]
    );

    let r = cut(
        "t\nXu_dec/U0 instr[28] alu_op[0] BUF_X1\nXu_dec/U1 instr[29] alu_op[1] BUF_X1\n",
        &alu,
    );
    assert_eq!(
        pins(&alu.0, alu.1, &net(&r, "instr[28]").included_pins),
        ["u_dec/U0.A"]
    );
    assert_eq!(
        pins(&alu.0, alu.1, &net(&r, "instr[29]").included_pins),
        ["u_dec/U1.A"]
    );
}

#[test]
fn coupling_counts_across_components_once_per_side_and_not_within_one() {
    let (d, top) = alu_syn();
    let text = "t
Xu_alu/U0 op_a[0] op_b[0] u_alu/n0 NAND2_X1
R1 op_a[0] op_a[0]:1 10
C1 op_a[0] op_a[0]:1 5f
C2 op_a[0]:1 op_b[0] 3f
C3 VDD 0 1f
C4 op_a[0] 0 2f
C5 op_b[0] VSS 4f
C6 op_b[0] op_a[0] 1f
";
    let r = analyze_cut(&deck(text), &d, top, every(100.0, None), 0.15);
    assert_eq!(cap(&r, "op_a[0]").deck_cap_ff, Some(6.0));
    assert_eq!(cap(&r, "op_b[0]").deck_cap_ff, Some(8.0));
    assert_eq!(cap(&r, "u_alu/n0").status, Some(CapStatus::MissingCap));
    assert_eq!(cap(&r, "op_a[0]").deck_res_ohm, Some(10.0));
}

#[test]
fn a_source_stands_in_for_ports_only() {
    let alu = alu_syn();
    let x = "t\nXU_OBUF_0 alu_result[0] result_out[0] BUF_X1\n";
    let r = cut(x, &alu);
    let out = net(&r, "result_out[0]");
    assert!(out.cut && !out.has_source && out.excluded_ports.len() == 1);

    let r = cut(
        &format!("{x}Io result_out[0] 0 1u\nVa alu_result[0] 0 0\n"),
        &alu,
    );
    let out = net(&r, "result_out[0]");
    assert!(!out.cut && out.has_source && out.excluded_ports.len() == 1);
    let res = net(&r, "alu_result[0]");
    assert!(res.cut && res.has_source && !res.excluded_drivers.is_empty());
}

#[test]
fn unvalued_and_resistance_only_rows_have_no_status_and_sort_last() {
    let (d, top) = alu_syn();
    let refs = |net: &str, bit: Option<i32>| {
        let (cap, res) = match (net, bit?) {
            ("op_a", 0) => (26.0, Some(72.0)),
            ("op_b", 0) | ("rs1", 0) => (0.3, Some(50.0)),
            ("alu_op", 0) | ("rs2", 0) => (10.0, None),
            ("rd", 0) => (0.3, Some(0.0)),
            _ => return None,
        };
        every(cap, res)(net, Some(0))
    };
    let text = "t
C1 op_a[0] 0 'k*2'
R1 op_a[0] op_a[0]:1 'k'
V1 op_b[0] 0 0
R2 rs1[0] rs1[0]:1 5
C2 alu_op[0] 0 2f
C3 rs2[0] 0 10f
V2 rd[0] 0 0
";
    let r = analyze_cut(&deck(text), &d, top, refs, 0.15);
    let rows: Vec<_> = (r.caps.iter())
        .map(|c| {
            (
                c.net.as_str(),
                c.status,
                c.deck_cap_ff,
                c.delta_ff,
                c.missing_res,
            )
        })
        .collect();
    let want = [
        (
            "alu_op[0]",
            Some(CapStatus::UnderExtracted),
            Some(2.0),
            Some(8.0),
            false,
        ),
        ("rs2[0]", Some(CapStatus::Ok), Some(10.0), Some(0.0), false),
        // A C without a value: no judgement; nor is resistance missing
        // next to an R without one.
        ("op_a[0]", None, None, None, false),
        // Below 0.5 fF only the missing resistance is reported.
        ("op_b[0]", None, None, None, true),
    ];
    assert_eq!(rows, want);
    assert_eq!(cap(&r, "op_a[0]").deck_res_ohm, None);
    assert_eq!(cap(&r, "op_b[0]").deck_res_ohm, Some(0.0));
}
