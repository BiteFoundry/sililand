//! Pin hints beside a netlist's own ports (LEF `PIN`s, Liberty reset and
//! scan roles, `--infer-pins` guesses) and the logic cones that read them.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sililand::ir::{
    CellLibrary, CellPinHints, CellPinMeta, Design, DesignRef, HierarchyPath, InstanceId, ModuleId,
    PinHint, PinHintLibrary, PinSource, PortDir, SeqKind,
};
use sililand::liberty::{parse_liberty_str, parse_liberty_str_with_seq};
use sililand::phys::{LefLibrary, parse_lef_str};
use sililand::scene::{Anchor, LayerId, Primitive, Scene};
use sililand::schematic::{
    ConeDir, ConeExcluded, ConeOptions, ConeResult, compute_cone, compute_cone_with_options,
    compute_cone_with_options_bit, layout_module, layout_module_with_pg,
};
use sililand::sim::SimSession;
use sililand::sta::{
    Target, VerifyOptions, apply_timing_to_schematic, parse_timing_with_audit, verify_report_parity,
};
use sililand::tui::{LoadConfig, apply_pin_hints};
use sililand::verilog::parse_verilog_str;
use sililand_core::bit::{BitKey, resolve_net_bit};
use sililand_core::pin_infer::CellContext;

use ConeDir::{Both, Fanin, Fanout};
use PinSource::{Declared, Inferred, Lef};
use PortDir::{InOut, Input, Output};

const LIB: &str = r#"library (k1a) {
  cell (SDFFRS_X1) {
    ff (IQ, IQN) { clocked_on : "CK" ; next_state : "D" ; clear : "!RN" ; preset : "!SN" ; }
    pin (CK) { direction : input ; clock : true ; }
    pin (D) { direction : input ; }
    pin (RN) { direction : input ; }
    pin (SN) { direction : input ; }
    pin (SI) { direction : input ; signal_type : test_scan_in ; }
    pin (TC) { direction : input ; signal_type : test_scan_clock ; clock : false ; }
    pin (Q) { direction : output ; function : "IQ" ; }
  }
  cell (BANK2_X1) {
    ff_bank (IQ, IQN, 2) { clocked_on : "CK" ; next_state : "D" ; clear : "CLR" ; }
    pin (CK) { direction : input ; clock : true ; }
    pin (CLR) { direction : input ; }
    bus (D) { bus_type : bus2 ; direction : input ; pin (D[1]) { } pin (D[0]) { } }
    bus (Q) { bus_type : bus2 ; direction : output ; }
  }
  cell (SCANBUS_X1) {
    bus (T) { bus_type : bus2 ; direction : input ; signal_type : test_scan_clock ; pin (T[0]) { clock : false ; } }
    bus (U) { bus_type : bus2 ; direction : input ; pin (U[0]) { } signal_type : test_scan_clock ; }
    pin (Y) { direction : output ; function : "T[0]" ; }
  }
  cell (MIXBUS_X1) {
    bus (Q) { bus_type : bus2 ; direction : input ; pin (Q[1]) { direction : output ; } pin (Q[0]) { } }
    pin (VDD[0]) { direction : input ; }
    pg_pin (VDD[1]) { }
    pg_pin (VSS[0]) { }
    pg_pin (VSS[1]) { }
    bus (EN) { bus_type : bus2 ; direction : input ; pin (EN[0]) { clock : true ; } pin (EN[1]) { } }
  }
  cell (LATCH_TE) {
    latch (IQ, IQN) { enable : "TE" ; data_in : "D" ; }
    pin (TE) { direction : input ; }
    pin (D) { direction : input ; }
    pin (Q) { direction : output ; function : "IQ" ; }
  }
  cell (INVX) {
    pin (A) { direction : input ; }
    pin (Y) { direction : output ; function : "!A" ; }
  }
  cell (AND2X) {
    pin (A) { direction : input ; }
    pin (B) { direction : input ; }
    pin (Y) { direction : output ; function : "A&B" ; }
  }
  cell (DFF_X1) {
    ff (IQ, IQN) { clocked_on : "CK" ; next_state : "D" ; }
    pin (CK) { direction : input ; clock : true ; }
    pin (D) { direction : input ; }
    pin (Q) { direction : output ; function : "IQ" ; }
  }
  cell (NRST_X1) {
    pin (A) { direction : input ; }
    pin (RN) { direction : input ; }
    pin (Y) { direction : output ; function : "A&RN" ; }
  }
  cell (nand) {
    pin (A) { direction : input ; }
    pin (Y) { direction : input ; }
  }
}
"#;

const LEF: &str = "VERSION 5.8 ;
BUSBITCHARS \"<>\" ;
MACRO BB1
  SIZE 1 BY 1 ;
  PIN A
    DIRECTION INPUT ;
    PORT LAYER met1 ; RECT 0 0 1 1 ; END
  END A
  PIN Y
    direction output tristate ;
    PORT LAYER met1 ; RECT 0 0 1 1 ; END
    PORT LAYER met2 ; RECT 0 0 1 1 ; END
  END Y
  PIN IO DIRECTION INOUT ; END IO
  PIN NODIR USE SIGNAL ; END NODIR
  PIN CKONLY USE CLOCK ; END CKONLY
  PIN VDD DIRECTION INOUT ; USE POWER ; END VDD
  PIN A DIRECTION OUTPUT ; END A
  PIN D<0> DIRECTION OUTPUT ; END D<0>
END BB1
END LIBRARY
";

/// Two `BB1` signatures, a register whose `Q` Yosys calls an input, a
/// built-in cell and cells whose pin names depend on the cell.
const JSON: &str = r#"{"modules": {"top": {
  "attributes": {"top": "00000000000000000000000000000001"},
  "ports": {"a": {"direction": "input", "bits": [2]}, "ck": {"direction": "input", "bits": [3]},
            "y": {"direction": "output", "bits": [4]}},
  "cells": {
    "u1": {"type": "BB1", "port_directions": {"A": "input"},
           "connections": {"A": [2], "Y": [4], "D[0]": [5], "CKONLY": [3]}},
    "u2": {"type": "BB1", "connections": {"A": [2], "IO": [6], "NODIR": [7], "D[1]": [8], "Y": [9]}},
    "r1": {"type": "DFFX_X1", "port_directions": {"Q": "input"},
           "connections": {"CK": [3], "D": [4], "Q": [10], "RN": [2], "SD": [2], "SO": [11], "SCD": [2]}},
    "g1": {"type": "$_AOI3_", "connections": {"A": [2], "B": [3], "C": [4], "Y": [12]}},
    "m1": {"type": "MUX2X", "connections": {"A": [2], "B": [3], "S": [4], "S0": [2], "Y": [13]}},
    "f1": {"type": "FAX", "connections": {"A": [2], "B": [3], "CI": [4], "S": [14], "CO": [15]}},
    "c1": {"type": "ICGX", "connections": {"C": [3], "E": [2], "GCK": [16]}}
  },
  "netnames": {}
}}}"#;

fn tmp_file(name: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join(format!("pin_infer_{}_{name}", std::process::id()));
    fs::write(&path, text).unwrap();
    path
}

fn module(d: &Design, name: &str) -> Vec<ModuleId> {
    (d.modules.iter().filter(|m| m.name == name).map(|m| m.id)).collect()
}

/// The effective direction of `pin` on the module `id`.
fn dir(d: &Design, id: ModuleId, pin: &str) -> (PortDir, Option<PinSource>) {
    let port = d.module(id).find_port(pin).unwrap();
    d.effective_pin_dir(id, pin, d.module(id).port(port).dir)
}

fn yosys_hinted(infer: bool) -> (Design, Design) {
    let path = tmp_file("hints.json", JSON);
    let config = LoadConfig {
        paths: vec![path.clone()],
        infer_pins: infer,
        ..LoadConfig::default()
    };
    let lef = parse_lef_str(LEF).unwrap();
    let plain = LoadConfig::load(&LoadConfig {
        infer_pins: false,
        ..config.clone()
    })
    .unwrap();
    let hinted = config.load_with_lef(Some(&lef)).unwrap();
    fs::remove_file(path).unwrap();
    (plain, hinted)
}

#[test]
fn liberty_reads_reset_and_scan_roles_in_both_modes() {
    let lib = parse_liberty_str(LIB, "k1a").unwrap();
    assert_eq!(lib, parse_liberty_str_with_seq(LIB, "k1a").unwrap().0);
    let roles = |cell: &str, pin: &str| {
        let p = lib.get(cell).unwrap().find_pin(pin).unwrap();
        (p.is_clock, p.is_reset, p.is_scan)
    };
    let none = (false, false, false);
    for (cell, pin, want) in [
        ("SDFFRS_X1", "CK", (true, false, false)),
        ("SDFFRS_X1", "D", none),
        ("SDFFRS_X1", "RN", (false, true, false)),
        ("SDFFRS_X1", "SN", (false, true, false)),
        ("SDFFRS_X1", "SI", (false, false, true)),
        // `clock : false` after `test_scan_clock` keeps it a clock.
        ("SDFFRS_X1", "TC", (true, false, true)),
        ("BANK2_X1", "CLR", (false, true, false)),
        ("BANK2_X1", "D[0]", none),
        // A bus role reaches its members, before or after them.
        ("SCANBUS_X1", "T[0]", (true, false, true)),
        ("SCANBUS_X1", "U[0]", (true, false, true)),
        ("LATCH_TE", "TE", (true, false, false)),
    ] {
        assert_eq!(roles(cell, pin), want, "{cell}.{pin}");
    }
}

#[test]
fn cell_pin_meta_keeps_its_size_and_compares_the_new_roles() {
    assert_eq!(std::mem::size_of::<CellPinMeta>(), 72);
    let pin = CellPinMeta {
        name: "A".into(),
        dir: Input,
        is_pg: false,
        is_clock: false,
        is_reset: false,
        is_scan: false,
        function: None,
        capacitance_pf: Some(0.1),
    };
    assert_eq!(pin, pin.clone());
    assert_ne!(
        pin,
        CellPinMeta {
            is_reset: true,
            ..pin.clone()
        }
    );
    assert_ne!(
        pin,
        CellPinMeta {
            is_scan: true,
            ..pin.clone()
        }
    );
}

#[test]
fn lef_pins_keep_direction_use_and_the_last_duplicate() {
    let lef: LefLibrary = parse_lef_str(LEF).unwrap();
    let m = &lef.macros["BB1"];
    assert_eq!(m.bus_bit_chars, Some(('<', '>')));
    let pin = |name: &str| {
        let mut found = m.pin_meta.iter().filter(|p| p.name == name);
        let p = found.next().unwrap();
        assert!(found.next().is_none(), "{name} twice");
        (p.dir, p.is_clock, p.is_pg)
    };
    assert_eq!(pin("A"), (Some(Output), false, false));
    assert_eq!(pin("Y"), (Some(Output), false, false));
    assert_eq!(pin("IO"), (Some(InOut), false, false));
    assert_eq!(pin("NODIR"), (None, false, false));
    assert_eq!(pin("CKONLY"), (None, true, false));
    assert_eq!(pin("VDD"), (Some(InOut), false, true));
    assert_eq!(pin("D<0>"), (Some(Output), false, false));
    assert_eq!(m.pin_meta.len(), 7);
    // Geometry is as before: both `Y` ports, both `A` blocks.
    assert_eq!(m.pins.iter().filter(|p| p.0 == "Y").count(), 2);
    // Without BUSBITCHARS a macro keeps the default.
    let plain = parse_lef_str("MACRO M\n PIN A DIRECTION INPUT ; END A\nEND M\n").unwrap();
    assert_eq!(plain.macros["M"].bus_bit_chars, None);
}

#[test]
fn hints_sit_beside_the_ports_in_their_precedence() {
    let (plain, d) = yosys_hinted(true);
    // Ports and the Liberty library stay as loaded.
    assert_eq!((&plain.modules, &plain.cell_lib), (&d.modules, &d.cell_lib));
    assert!(plain.pin_hints.is_none() && d.pin_hints.is_some());

    let [bb_a, bb_b] = module(&d, "BB1")[..] else {
        panic!("one BB1 per signature")
    };
    // Declared beats LEF; LEF beats inferred; bits map across BUSBITCHARS only bit for bit.
    assert_eq!(dir(&d, bb_a, "A"), (Input, Some(Declared)));
    assert_eq!(dir(&d, bb_b, "A"), (Output, Some(Lef)));
    assert_eq!(dir(&d, bb_a, "Y"), (Output, Some(Lef)));
    assert_eq!(dir(&d, bb_a, "D[0]"), (Output, Some(Lef)));
    assert_eq!(dir(&d, bb_b, "D[1]"), (Input, Some(Inferred)));
    assert_eq!(dir(&d, bb_b, "IO"), (InOut, Some(Lef)));
    assert_eq!(dir(&d, bb_b, "NODIR"), (InOut, None));
    // A LEF role without a direction.
    assert_eq!(dir(&d, bb_a, "CKONLY"), (InOut, None));
    assert_eq!(d.effective_pin_roles(bb_a, "CKONLY").clock, Some(Lef));

    let [r1] = module(&d, "DFFX_X1")[..] else {
        panic!()
    };
    assert_eq!(d.effective_seq(r1), Some((SeqKind::FlipFlop, Inferred)));
    assert_eq!(dir(&d, r1, "Q"), (Input, Some(Declared)));
    assert_eq!(dir(&d, r1, "CK"), (Input, Some(Inferred)));
    assert_eq!(d.effective_pin_roles(r1, "CK").clock, Some(Inferred));
    assert_eq!(d.effective_pin_roles(r1, "RN").reset, Some(Inferred));
    assert_eq!(d.effective_pin_roles(r1, "SD").reset, Some(Inferred));
    assert_eq!(d.effective_pin_roles(r1, "SCD").scan, Some(Inferred));
    assert_eq!(dir(&d, r1, "SO"), (Output, Some(Inferred)));
    assert_eq!(d.effective_pin_roles(r1, "SO").scan, Some(Inferred));

    // A built-in cell keeps its own ports: `C` of `$_AOI3_` is no clock.
    let [g1] = module(&d, "$_AOI3_")[..] else {
        panic!()
    };
    assert_eq!(dir(&d, g1, "C"), (InOut, Some(Declared)));
    assert_eq!(d.effective_pin_roles(g1, "C"), Default::default());
    let [m1] = module(&d, "MUX2X")[..] else {
        panic!()
    };
    assert_eq!(dir(&d, m1, "S"), (Input, Some(Inferred)));
    assert_eq!(dir(&d, m1, "S0"), (Input, Some(Inferred)));
    assert_eq!(d.effective_pin_roles(m1, "S").reset, None);
    let [f1] = module(&d, "FAX")[..] else {
        panic!()
    };
    assert_eq!(dir(&d, f1, "S"), (Output, Some(Inferred)));
    let [c1] = module(&d, "ICGX")[..] else {
        panic!()
    };
    assert_eq!(d.effective_pin_roles(c1, "C").clock, Some(Inferred));
    assert_eq!(d.effective_seq(c1), None);
    // LEF: BB1; inferred: BB1 (`D[1]`), DFFX_X1, MUX2X, FAX, ICGX.
    assert_eq!(d.pin_hint_counts(), (1, 5));

    // Without --infer-pins only LEF speaks.
    let (_, lef_only) = yosys_hinted(false);
    assert_eq!(dir(&lef_only, bb_b, "D[1]"), (InOut, None));
    assert_eq!(lef_only.effective_seq(r1), None);
    assert_eq!(lef_only.pin_hint_counts(), (1, 0));
}

#[test]
fn pin_names_read_in_their_cell_context() {
    let class = |cell: &str, pins: &[&str], pin: &str| {
        let hint = CellContext::from_cell(cell, None, pins.iter().copied()).classify_pin(pin);
        hint.map(|h| (h.dir, h.is_clock, h.is_reset, h.is_scan))
    };
    let input = Some((Some(Input), false, false, false));
    let output = Some((Some(Output), false, false, false));
    assert_eq!(class("AOI3X", &["A", "B", "C", "Y"], "C"), input);
    assert_eq!(class("MUX2_X1", &["A", "B", "S", "Y"], "S"), input);
    assert_eq!(
        class(
            "sky130_fd_sc_hd__fa_1",
            &["A", "B", "CIN", "SUM", "COUT"],
            "S"
        ),
        output
    );
    // An adder by its pins alone.
    assert_eq!(class("ADDX", &["A", "B", "CI", "S", "CO"], "S"), output);
    assert_eq!(class("NAND2", &["A", "S0", "Y"], "S0"), input);
    assert_eq!(
        class("SDFF_X1", &["D", "SO"], "SO"),
        Some((Some(Output), false, false, true))
    );
    assert_eq!(
        class("sg13g2_sdfbbp_1", &["SCD"], "SCD"),
        Some((Some(Input), false, false, true))
    );
    assert_eq!(
        class("DFFX", &["SD"], "SD"),
        Some((Some(Input), false, true, false))
    );
    assert_eq!(
        class("ICG_X1", &["C"], "C"),
        Some((Some(Input), true, false, false))
    );
    // A bare `S` sets a register without `SN`, and is data beside one.
    assert_eq!(
        class("DFFX", &["S", "Q"], "S"),
        Some((Some(Input), false, true, false))
    );
    assert_eq!(class("DFFX", &["S", "SN"], "S"), input);
    // Escapes, bits and slices go before the lookup.
    assert_eq!(class("BUFX", &[], "\\Y[3] "), output);
    assert_eq!(class("BUFX", &[], "A<7:0>"), input);
    assert_eq!(class("DLYBUF_DFF", &[], "C"), input);
    assert_eq!(class("BUFX", &[], "WEIRD"), None);
}

// --- Cones over pin roles and hints ---

/// Cones over the Liberty cells above: a net on a clock, a reset, a scan
/// and a data pin; a latch enabled by `TE`; an assign chain; a register loop.
const CONES: &str = "
module share (s, d, ck, y, q1, q2, q3);
  input s, d, ck;
  output y, q1, q2, q3;
  SDFFRS_X1 rc (.CK(s), .D(d), .RN(d), .SN(d), .SI(d), .TC(ck), .Q(q1));
  SDFFRS_X1 rr (.CK(ck), .D(d), .RN(s), .SN(d), .SI(d), .TC(ck), .Q(q2));
  SDFFRS_X1 rs (.CK(ck), .D(d), .RN(d), .SN(d), .SI(s), .TC(ck), .Q(q3));
  INVX g (.A(s), .Y(y));
endmodule
module lat (te, d, r, q, z);
  input te, d, r;
  output q, z;
  LATCH_TE l1 (.TE(te), .D(d), .Q(q));
  NRST_X1 g (.A(d), .RN(r), .Y(z));
endmodule
module chain (a, y);
  input a;
  output y;
  wire w1, w2, n1, n2;
  assign w1 = a;
  assign w2 = w1;
  INVX g1 (.A(w2), .Y(n1));
  INVX g2 (.A(n1), .Y(n2));
  INVX g3 (.A(n2), .Y(y));
endmodule
module loopy (a, ck, y);
  input a, ck;
  output y;
  wire q, n1, n2, n3;
  AND2X g0 (.A(a), .B(q), .Y(n1));
  DFF_X1 r (.CK(ck), .D(n1), .Q(q));
  INVX g1 (.A(n1), .Y(n2));
  INVX g2 (.A(n2), .Y(n3));
  AND2X g3 (.A(n3), .B(q), .Y(y));
endmodule
";

fn lib() -> Arc<CellLibrary> {
    Arc::new(parse_liberty_str(LIB, "k1a").unwrap())
}

fn verilog(src: &str) -> Design {
    parse_verilog_str(src, "k1a.v", Some(lib())).unwrap()
}

fn top(d: &Design, name: &str) -> ModuleId {
    d.find_module(name).unwrap()
}

fn inst(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    let i = d.module(m).instances.iter().find(|i| i.name == name);
    DesignRef::Instance(m, i.unwrap_or_else(|| panic!("no instance {name}")).id)
}

fn port(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Port(m, d.module(m).find_port(name).unwrap())
}

fn net(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Net(m, d.module(m).find_net(name).unwrap())
}

fn names(d: &Design, m: ModuleId, ids: &HashSet<InstanceId>) -> BTreeSet<String> {
    let module = d.module(m);
    let name = |id: &InstanceId| {
        module
            .instances
            .iter()
            .find(|i| i.id == *id)
            .unwrap()
            .name
            .to_string()
    };
    ids.iter().map(name).collect()
}

fn net_names<'a>(
    d: &Design,
    m: ModuleId,
    ids: impl IntoIterator<Item = &'a sililand::ir::NetId>,
) -> BTreeSet<String> {
    ids.into_iter()
        .map(|&n| d.module(m).net(n).name.to_string())
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn ex(clock: usize, reset: usize, scan: usize) -> ConeExcluded {
    ConeExcluded { clock, reset, scan }
}

const CLOCK: ConeOptions = ConeOptions {
    exclude_scan: false,
    exclude_clock: true,
    exclude_reset: false,
    max_depth: None,
    stop_at_flop: true,
};
const RESET: ConeOptions = ConeOptions {
    exclude_clock: false,
    exclude_reset: true,
    ..CLOCK
};
const SCAN: ConeOptions = ConeOptions {
    exclude_clock: false,
    exclude_scan: true,
    ..CLOCK
};
const ALL: ConeOptions = ConeOptions {
    exclude_scan: true,
    exclude_reset: true,
    ..CLOCK
};

fn cone(d: &Design, m: ModuleId, seed: DesignRef, dir: ConeDir, o: ConeOptions) -> ConeResult {
    let c = compute_cone_with_options(d, m, seed, dir, false, o);
    assert_eq!(c.options, o);
    // Depth stops never join the cone; sequential stops always do.
    for (inst, depth, seq) in [
        (&c.fanin_instances, &c.fanin_depth_stops, &c.fanin_seq_stops),
        (
            &c.fanout_instances,
            &c.fanout_depth_stops,
            &c.fanout_seq_stops,
        ),
    ] {
        assert!(inst.is_disjoint(depth) && seq.is_subset(inst), "{o:?}");
    }
    c
}

#[test]
fn default_options_are_the_plain_cone() {
    let o = ConeOptions::default();
    assert!(o.stop_at_flop && o.max_depth.is_none());
    assert!(!(o.exclude_clock || o.exclude_reset || o.exclude_scan));
    let d = verilog(CONES);
    for name in ["share", "lat", "chain", "loopy"] {
        let m = top(&d, name);
        let module = d.module(m);
        let seeds = (module
            .instances
            .iter()
            .map(|i| DesignRef::Instance(m, i.id)))
        .chain(module.ports.iter().map(|p| DesignRef::Port(m, p.id)))
        .chain(module.nets.iter().map(|n| DesignRef::Net(m, n.id)));
        for seed in seeds {
            let plain = compute_cone(&d, m, seed, Both, false);
            assert_eq!(plain, cone(&d, m, seed, Both, o), "{name} {seed:?}");
            assert_eq!(plain.options, o);
            assert!(!plain.used_name_filter && !plain.used_inferred_hints);
            assert!(plain.fanin_depth_stops.is_empty() && plain.fanout_depth_stops.is_empty());
        }
    }
    let m = top(&d, "share");
    let off = cone(&d, m, port(&d, m, "s"), ConeDir::Off, ALL);
    assert_eq!(
        off,
        ConeResult::empty_with_options(m, port(&d, m, "s"), ConeDir::Off, ALL)
    );
}

#[test]
fn a_net_on_clock_reset_scan_and_data_pins_drops_each_role_apart() {
    let d = verilog(CONES);
    let m = top(&d, "share");
    let s = net(&d, m, "s");
    let plain = cone(&d, m, s, Fanout, ConeOptions::default());
    assert_eq!(
        names(&d, m, &plain.fanout_instances),
        set(&["g", "rc", "rr", "rs"])
    );
    assert_eq!(
        names(&d, m, &plain.fanout_seq_stops),
        set(&["rc", "rr", "rs"])
    );
    for (o, kept, skipped) in [
        (CLOCK, &["g", "rr", "rs"][..], ex(1, 0, 0)),
        (RESET, &["g", "rc", "rs"], ex(0, 1, 0)),
        (SCAN, &["g", "rc", "rr"], ex(0, 0, 1)),
        (ALL, &["g"], ex(1, 1, 1)),
    ] {
        let c = cone(&d, m, s, Both, o);
        assert_eq!(names(&d, m, &c.fanout_instances), set(kept), "{o:?}");
        assert_eq!(
            (c.fanout_excluded, c.fanin_excluded),
            (skipped, ex(0, 0, 0))
        );
        // Liberty roles: no name was needed.
        assert!(!c.used_name_filter && !c.used_inferred_hints);
    }

    // Seeded on a register: its clock inputs count, its other roles drop.
    let rr = inst(&d, m, "rr");
    for (o, nets, skipped) in [
        (ConeOptions::default(), &["d", "s"][..], ex(0, 0, 0)),
        (CLOCK, &["d", "s"], ex(2, 0, 0)),
        (RESET, &["d"], ex(0, 2, 0)),
        // `SI` and the scan clock `TC`.
        (SCAN, &["d", "s"], ex(0, 0, 2)),
        // `TC` counts once, as a clock.
        (
            ConeOptions {
                exclude_scan: true,
                ..CLOCK
            },
            &["d", "s"],
            ex(2, 0, 1),
        ),
        (ALL, &["d"], ex(2, 2, 1)),
    ] {
        let c = cone(&d, m, rr, Both, o);
        assert_eq!(net_names(&d, m, &c.fanin_nets), set(nets), "{o:?}");
        assert_eq!(c.fanin_excluded, skipped, "{o:?}");
        assert_eq!(net_names(&d, m, &c.fanout_nets), set(&["q2"]));
        assert_eq!(c.fanout_excluded, ex(0, 0, 0));
    }
}

#[test]
fn a_test_scan_clock_counts_once_as_a_clock() {
    let d = verilog(CONES);
    let m = top(&d, "share");
    let ck = port(&d, m, "ck");
    // `ck` clocks `rr` and `rs` and is the scan clock `TC` of all three.
    for (o, kept, skipped) in [
        (ConeOptions::default(), &["rc", "rr", "rs"][..], ex(0, 0, 0)),
        (SCAN, &["rr", "rs"], ex(0, 0, 3)),
        (CLOCK, &[], ex(5, 0, 0)),
        (
            ConeOptions {
                exclude_scan: true,
                ..CLOCK
            },
            &[],
            ex(5, 0, 0),
        ),
    ] {
        let c = cone(&d, m, ck, Fanout, o);
        assert_eq!(names(&d, m, &c.fanout_instances), set(kept), "{o:?}");
        assert_eq!(names(&d, m, &c.fanout_seq_stops), set(kept), "{o:?}");
        assert_eq!(c.fanout_excluded, skipped, "{o:?}");
        assert!(!c.used_name_filter);
    }
}

#[test]
fn a_liberty_enable_named_like_scan_drops_by_name_only_for_scan() {
    let d = verilog(CONES);
    let m = top(&d, "lat");
    let te = port(&d, m, "te");
    let l1 = inst(&d, m, "l1");
    for (o, kept, skipped, by_name) in [
        (ConeOptions::default(), &["l1"][..], ex(0, 0, 0), false),
        (SCAN, &[], ex(0, 0, 1), true),
        (CLOCK, &[], ex(1, 0, 0), false),
        (
            ConeOptions {
                exclude_scan: true,
                ..CLOCK
            },
            &[],
            ex(1, 0, 0),
            false,
        ),
        (RESET, &["l1"], ex(0, 0, 0), false),
    ] {
        let c = cone(&d, m, te, Fanout, o);
        assert_eq!(names(&d, m, &c.fanout_instances), set(kept), "{o:?}");
        assert_eq!(
            (c.fanout_excluded, c.used_name_filter),
            (skipped, by_name),
            "{o:?}"
        );
        // The same pin seen from its latch.
        let c = cone(&d, m, l1, Fanin, o);
        assert_eq!(
            (c.fanin_excluded, c.used_name_filter),
            (skipped, by_name),
            "{o:?}"
        );
        assert_eq!(net_names(&d, m, &c.fanin_nets), set(&["d"]));
    }
    // `RN` on a gate is a reset only by its name.
    let r = port(&d, m, "r");
    let c = cone(&d, m, r, Fanout, RESET);
    assert!(c.fanout_instances.is_empty() && c.used_name_filter);
    assert_eq!(c.fanout_excluded, ex(0, 1, 0));
    assert_eq!(
        names(&d, m, &cone(&d, m, r, Fanout, SCAN).fanout_instances),
        set(&["g"])
    );
    // The reset name is not seen from `d`.
    let c = cone(&d, m, port(&d, m, "d"), Fanout, ALL);
    assert_eq!(names(&d, m, &c.fanout_instances), set(&["g", "l1"]));
    assert!(!c.used_name_filter && c.fanout_excluded == ex(0, 0, 0));
}

#[test]
fn max_depth_counts_cells_not_assigns() {
    let d = verilog(CONES);
    let m = top(&d, "chain");
    let a = port(&d, m, "a");
    let depth = |max_depth| ConeOptions {
        max_depth,
        ..ConeOptions::default()
    };
    for (max, kept, stops, nets, reached) in [
        (Some(0), &[][..], &["g1"][..], &["a", "w1", "w2"][..], 0),
        (Some(1), &["g1"], &["g2"], &["a", "w1", "w2", "n1"], 1),
        (
            Some(2),
            &["g1", "g2"],
            &["g3"],
            &["a", "w1", "w2", "n1", "n2"],
            2,
        ),
        (
            Some(3),
            &["g1", "g2", "g3"],
            &[],
            &["a", "w1", "w2", "n1", "n2", "y"],
            3,
        ),
        (
            None,
            &["g1", "g2", "g3"],
            &[],
            &["a", "w1", "w2", "n1", "n2", "y"],
            3,
        ),
    ] {
        let c = cone(&d, m, a, Fanout, depth(max));
        assert_eq!(names(&d, m, &c.fanout_instances), set(kept), "{max:?}");
        assert_eq!(names(&d, m, &c.fanout_depth_stops), set(stops), "{max:?}");
        assert_eq!(net_names(&d, m, &c.fanout_nets), set(nets), "{max:?}");
        assert_eq!(c.fanout_depth, reached, "{max:?}");
    }
    let c = cone(&d, m, port(&d, m, "y"), Fanin, depth(Some(1)));
    assert_eq!(names(&d, m, &c.fanin_instances), set(&["g3"]));
    assert_eq!(names(&d, m, &c.fanin_depth_stops), set(&["g2"]));
    // From an instance its own pins are depth 0.
    let c = cone(&d, m, inst(&d, m, "g2"), Both, depth(Some(0)));
    assert_eq!(names(&d, m, &c.fanin_depth_stops), set(&["g1"]));
    assert_eq!(names(&d, m, &c.fanout_depth_stops), set(&["g3"]));
    assert!(c.fanin_instances.is_empty() && c.fanout_instances.is_empty());
}

#[test]
fn registers_stop_or_pass_and_loops_end() {
    let d = verilog(CONES);
    let m = top(&d, "loopy");
    let a = port(&d, m, "a");
    let pass = ConeOptions {
        stop_at_flop: false,
        ..ConeOptions::default()
    };
    let c = cone(&d, m, a, Fanout, ConeOptions::default());
    assert_eq!(
        names(&d, m, &c.fanout_instances),
        set(&["g0", "g1", "g2", "g3", "r"])
    );
    assert_eq!(names(&d, m, &c.fanout_seq_stops), set(&["r"]));
    assert_eq!(c.fanout_depth, 4);
    // Through the register `y` is one cell nearer, and the loop back to `g0` ends.
    let c = cone(&d, m, a, Fanout, pass);
    assert_eq!(
        names(&d, m, &c.fanout_instances),
        set(&["g0", "g1", "g2", "g3", "r"])
    );
    assert!(c.fanout_seq_stops.is_empty());
    assert_eq!(c.fanout_depth, 3);
    assert!(net_names(&d, m, &c.fanout_nets).contains("q"));
    // `g3` is reached through `q` before `n3` would stop it.
    let c = cone(
        &d,
        m,
        a,
        Fanout,
        ConeOptions {
            max_depth: Some(3),
            ..pass
        },
    );
    assert!(c.fanout_depth_stops.is_empty() && c.fanout_instances.len() == 5);
    let c = cone(
        &d,
        m,
        a,
        Fanout,
        ConeOptions {
            max_depth: Some(3),
            ..ConeOptions::default()
        },
    );
    assert_eq!(names(&d, m, &c.fanout_depth_stops), set(&["g3"]));
    // Fanin through the register, around its loop; its clock never joins.
    let c = cone(&d, m, port(&d, m, "y"), Fanin, pass);
    assert_eq!(
        names(&d, m, &c.fanin_instances),
        set(&["g0", "g1", "g2", "g3", "r"])
    );
    assert!(!net_names(&d, m, &c.fanin_nets).contains("ck"));
    // A clock still ends the fanout at its register.
    let c = cone(&d, m, port(&d, m, "ck"), Fanout, pass);
    assert_eq!(names(&d, m, &c.fanout_instances), set(&["r"]));
    assert_eq!(names(&d, m, &c.fanout_seq_stops), set(&["r"]));
    let c = cone(
        &d,
        m,
        port(&d, m, "ck"),
        Fanout,
        ConeOptions {
            max_depth: Some(0),
            ..pass
        },
    );
    assert_eq!(names(&d, m, &c.fanout_depth_stops), set(&["r"]));
    assert!(c.fanout_instances.is_empty());
}

#[test]
fn options_give_the_same_cone_in_any_order() {
    let d = verilog(CONES);
    let mut all = vec![ConeOptions::default(), CLOCK, RESET, SCAN, ALL];
    for max_depth in [Some(0), Some(1), None] {
        for stop_at_flop in [true, false] {
            all.push(ConeOptions {
                max_depth,
                stop_at_flop,
                ..ConeOptions::default()
            });
            all.push(ConeOptions {
                max_depth,
                stop_at_flop,
                ..ALL
            });
        }
    }
    for name in ["share", "lat", "chain", "loopy"] {
        let m = top(&d, name);
        let seeds: Vec<DesignRef> = (d.module(m).instances.iter())
            .map(|i| DesignRef::Instance(m, i.id))
            .chain(d.module(m).ports.iter().map(|p| DesignRef::Port(m, p.id)))
            .collect();
        let walk = |order: &mut dyn Iterator<Item = &ConeOptions>| {
            let mut out = BTreeMap::new();
            for o in order {
                for (k, &seed) in seeds.iter().enumerate() {
                    out.insert((format!("{o:?}"), k), cone(&d, m, seed, Both, *o));
                }
            }
            out
        };
        assert_eq!(walk(&mut all.iter()), walk(&mut all.iter().rev()), "{name}");
    }
}

/// A register Yosys gives no directions, two inverters beside it, and a
/// loop through a register whose directions it does give.
const INFER_JSON: &str = r#"{"modules": {"t": {
  "attributes": {"top": "00000000000000000000000000000001"},
  "ports": {"ck": {"direction": "input", "bits": [2]}, "a": {"direction": "input", "bits": [3]},
            "b": {"direction": "input", "bits": [4]}, "c": {"direction": "input", "bits": [7]},
            "q": {"direction": "output", "bits": [5]}, "y": {"direction": "output", "bits": [6]},
            "z": {"direction": "output", "bits": [8]}, "lq": {"direction": "output", "bits": [9]}},
  "cells": {
    "r1": {"type": "DFFX_X1", "connections": {"CK": [2], "D": [3], "Q": [5], "RN": [4]}},
    "g1": {"type": "$_NOT_", "port_directions": {"A": "input", "Y": "output"},
           "connections": {"A": [4], "Y": [6]}},
    "g2": {"type": "$_NOT_", "port_directions": {"A": "input", "Y": "output"},
           "connections": {"A": [7], "Y": [8]}},
    "r2": {"type": "DFFY_X1", "port_directions": {"CK": "input", "D": "input", "Q": "output"},
           "connections": {"CK": [2], "D": [10], "Q": [9]}},
    "g3": {"type": "$_NOT_", "port_directions": {"A": "input", "Y": "output"},
           "connections": {"A": [9], "Y": [10]}}
  },
  "netnames": {"n": {"bits": [10]}}
}}}"#;

fn load_json(name: &str, json: &str, infer_pins: bool, lef: Option<&LefLibrary>) -> Design {
    let path = tmp_file(name, json);
    let config = LoadConfig {
        paths: vec![path.clone()],
        infer_pins,
        ..LoadConfig::default()
    };
    let d = config.load_with_lef(lef).unwrap();
    fs::remove_file(path).unwrap();
    d
}

#[test]
fn inferred_pins_shape_cones_and_say_so() {
    let (plain, hinted) = (
        load_json("cone0.json", INFER_JSON, false, None),
        load_json("cone1.json", INFER_JSON, true, None),
    );
    let m = top(&hinted, "t");
    let reach = |d: &Design, seed: &str, dir, o| {
        let c = cone(d, m, port(d, m, seed), dir, o);
        let i = names(d, m, &c.fanin_instances).into_iter();
        let i = i
            .chain(names(d, m, &c.fanout_instances))
            .collect::<BTreeSet<_>>();
        (i, c)
    };
    // An inferred clock ends the cone at an inferred register.
    let (i, c) = reach(&hinted, "ck", Fanout, ConeOptions::default());
    assert_eq!(i, set(&["r1", "r2"]));
    assert_eq!(names(&hinted, m, &c.fanout_seq_stops), set(&["r1", "r2"]));
    assert!(c.used_inferred_hints);
    // Without hints `CK` is an inout pin of a gate-like box: the cone runs on.
    // Nor is `r2` a register: its loop through `g3` joins.
    let (i, c) = reach(&plain, "ck", Fanout, ConeOptions::default());
    assert_eq!(i, set(&["g1", "g3", "r1", "r2"]));
    assert!(!c.used_inferred_hints);
    let (_, c) = reach(&hinted, "a", Fanout, ConeOptions::default());
    assert!(c.used_inferred_hints && c.fanout_seq_stops.len() == 1);
    let (_, c) = reach(
        &hinted,
        "a",
        Fanout,
        ConeOptions {
            stop_at_flop: false,
            ..ConeOptions::default()
        },
    );
    assert!(c.used_inferred_hints, "the inferred `D` is still followed");

    // `RN` is a reset by name, with or without --infer-pins.
    for d in [&plain, &hinted] {
        let (i, c) = reach(d, "b", Fanout, RESET);
        assert_eq!(i, set(&["g1"]));
        assert_eq!((c.fanout_excluded, c.used_name_filter), (ex(0, 1, 0), true));
        assert!(!c.used_inferred_hints, "a skipped pin shapes nothing");
        let (i, c) = reach(d, "b", Fanout, CLOCK);
        assert!(i.contains("r1") && !c.used_name_filter);
    }
    // Cells no inferred or named pin touches leave both flags down.
    for d in [&plain, &hinted] {
        for (seed, dir) in [("c", Fanout), ("z", Fanin)] {
            let (_, c) = reach(d, seed, dir, ALL);
            assert!(!c.used_inferred_hints && !c.used_name_filter, "{seed}");
            assert_eq!(
                (c.fanin_excluded, c.fanout_excluded),
                (ex(0, 0, 0), ex(0, 0, 0))
            );
        }
    }
    // Back from `y`: an inout `RN` also drives `b`, and is skipped by name;
    // read as an input it is no driver to visit.
    let (i, c) = reach(&plain, "y", Fanin, RESET);
    assert_eq!(
        (i, c.fanin_excluded, c.used_name_filter),
        (set(&["g1"]), ex(0, 1, 0), true)
    );
    assert_eq!(
        reach(&plain, "y", Fanin, ConeOptions::default()).0,
        set(&["g1", "r1"])
    );
    let (i, c) = reach(&hinted, "y", Fanin, RESET);
    assert_eq!(
        (i, c.fanin_excluded, c.used_name_filter),
        (set(&["g1"]), ex(0, 0, 0), false)
    );
    // Seeded on the register: its inferred clock counts.
    let r1 = inst(&hinted, m, "r1");
    let c = cone(&hinted, m, r1, Both, CLOCK);
    assert!(c.used_inferred_hints);
    assert_eq!(c.fanin_excluded, ex(1, 0, 0));
    assert_eq!(net_names(&hinted, m, &c.fanin_nets), set(&["a", "b"]));
    assert_eq!(net_names(&hinted, m, &c.fanout_nets), set(&["q"]));
    let c = cone(&plain, m, r1, Both, CLOCK);
    assert!(!c.used_inferred_hints && c.fanin_excluded == ex(0, 0, 0));
}

#[test]
fn an_inferred_register_breaks_its_loop_in_the_schematic() {
    let d = load_json("loop.json", INFER_JSON, true, None);
    let m = top(&d, "t");
    let scene = layout_module(&d, m);
    let x = |name: &str| block(&scene, inst(&d, m, name)).0;
    // The register's output is its loop's feedback: `g3` reads before it.
    assert!(x("g3") < x("r2"), "{} {}", x("g3"), x("r2"));
}

/// Leftmost x and pin-label sides of the box of `seed` in `scene`.
fn block(scene: &Scene, seed: DesignRef) -> (f64, BTreeMap<String, Anchor>) {
    let item = (scene.items.iter())
        .find(|it| it.layer == LayerId::BLOCKS && it.design_ref == Some(seed))
        .unwrap();
    let b = item.try_bounds().unwrap();
    let mut sides = BTreeMap::new();
    for it in &scene.items {
        if let Primitive::Label {
            pos, text, anchor, ..
        } = &it.primitive
            && *anchor != Anchor::Center
            && (b.min_x..=b.max_x).contains(&pos.x)
            && (b.min_y..=b.max_y).contains(&pos.y)
        {
            sides.insert(text.to_string(), *anchor);
        }
    }
    (b.min_x, sides)
}

#[test]
fn positional_pins_read_lef_in_the_schematic_and_the_cone() {
    let src = "module pos (a, y);
  input a;
  output y;
  wire w, nc, vdd;
  BBP u (w, a, nc, vdd);
  INVX i (.A(w), .Y(y));
endmodule
";
    let lef = parse_lef_str(
        "MACRO BBP
  PIN p0 DIRECTION OUTPUT ; END p0
  PIN p1 DIRECTION INPUT ; END p1
  PIN p2 DIRECTION OUTPUT ; END p2
  PIN p3 DIRECTION INOUT ; USE POWER ; END p3
END BBP
",
    )
    .unwrap();
    let plain = verilog(src);
    let mut d = plain.clone();
    apply_pin_hints(&mut d, Some(&lef), false);
    assert_eq!(d.modules, plain.modules);
    let m = top(&d, "pos");
    let u = inst(&d, m, "u");
    let (_, sides) = block(&layout_module(&d, m), u);
    let want = [
        ("p0", Anchor::Right),
        ("p1", Anchor::Left),
        ("p2", Anchor::Right),
    ];
    assert_eq!(
        sides,
        want.iter().map(|&(p, a)| (p.to_string(), a)).collect()
    );
    // The power pin shows only when asked for.
    let (_, sides) = block(&layout_module_with_pg(&d, m, true), u);
    assert!(sides.contains_key("p3"));
    let (_, sides) = block(&layout_module(&plain, m), u);
    assert!(sides.contains_key("p3"));

    // `p1` only reads `a`; inout pins also drive it.
    let a = net(&d, m, "a");
    assert!(
        cone(&d, m, a, Fanin, ConeOptions::default())
            .fanin_instances
            .is_empty()
    );
    let c = cone(&plain, m, a, Fanin, ConeOptions::default());
    assert_eq!(names(&plain, m, &c.fanin_instances), set(&["u"]));
    // The power pin joins no cone.
    let c = cone(&d, m, net(&d, m, "vdd"), Both, ConeOptions::default());
    assert!(c.fanin_instances.is_empty() && c.fanout_instances.is_empty());
}

#[test]
fn user_modules_and_built_in_gates_keep_their_own_pins() {
    let src = "module DFFQ_X1 (CK, RN, Q);
  inout CK, RN, Q;
endmodule
module immune (a, b, y, z);
  input a, b;
  output y, z;
  nand g (y, a, b);
  DFFQ_X1 u (.CK(a), .RN(b), .Q(z));
endmodule
";
    let lef = parse_lef_str(
        "MACRO DFFQ_X1
  PIN CK DIRECTION INPUT ; USE CLOCK ; END CK
END DFFQ_X1
MACRO nand
  PIN Y DIRECTION INPUT ; END Y
END nand
",
    )
    .unwrap();
    let plain = verilog(src);
    let mut d = plain.clone();
    apply_pin_hints(&mut d, Some(&lef), true);
    assert_eq!(d.pin_hint_counts(), (0, 0));
    let user = top(&d, "DFFQ_X1");
    assert_eq!(dir(&d, user, "CK"), (InOut, Some(Declared)));
    assert_eq!(d.effective_pin_roles(user, "CK"), Default::default());
    assert_eq!(d.effective_pin_roles(user, "RN"), Default::default());
    assert_eq!(d.effective_seq(user), None);
    // Liberty here has a `nand` whose `Y` reads: the built-in gate still drives.
    let nand = top(&d, "nand");
    assert!(d.module(nand).is_builtin_gate() && d.cell_meta(nand).is_some());
    assert_eq!(dir(&d, nand, "Y"), (Output, Some(Declared)));
    assert_eq!(d.effective_seq(nand), None);

    let m = top(&d, "immune");
    for design in [&plain, &d] {
        assert_eq!(layout_module(design, m), layout_module(&plain, m));
        for o in [ConeOptions::default(), ALL] {
            let c = cone(design, m, port(design, m, "b"), Fanout, o);
            assert_eq!(names(design, m, &c.fanout_instances), set(&["g", "u"]));
            assert_eq!(c.fanout_excluded, ex(0, 0, 0));
            assert!(net_names(design, m, &c.fanout_nets).contains("y"));
        }
    }
}

#[test]
fn sim_verify_and_timing_overlay_ignore_pin_hints() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = LoadConfig {
        paths: vec![root.join("fixtures/synopsys/alu_syn.vg")],
        lib: vec![root.join("fixtures/synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    };
    let (plain, meta) = config.load_with_sim_meta().unwrap();
    // Every leaf pin turned around and given every role, every cell a register.
    let hostile = |m: &sililand::ir::Module| {
        let flip = |p: &sililand::ir::Port| match p.dir {
            Input => Output,
            _ => Input,
        };
        let hint = |p| PinHint {
            dir: Some(flip(p)),
            is_pg: true,
            is_clock: true,
            is_reset: true,
            is_scan: true,
        };
        let pins = m.ports.iter().map(|p| (p.name.clone(), hint(p))).collect();
        (
            m.name.clone(),
            CellPinHints {
                seq: Some(SeqKind::Latch),
                bus_bit_chars: None,
                pins,
            },
        )
    };
    let leaves: BTreeMap<_, _> = plain
        .modules
        .iter()
        .filter(|m| m.kind.is_leaf())
        .map(hostile)
        .collect();
    assert!(leaves.len() >= 9);
    let mut hinted = plain.clone();
    hinted.pin_hints = Some(Arc::new(PinHintLibrary {
        lef: leaves.clone(),
        inferred: leaves,
    }));
    let top_id = plain.primary_top().unwrap();

    let sim = |d: &Design| {
        let (s, vcd) = SimSession::build(d, top_id, &meta).unwrap();
        (
            format!("{vcd:?}"),
            s.blackbox_count,
            s.initial_ff_seed.clone(),
        )
    };
    assert_eq!(sim(&plain), sim(&hinted));

    let text = fs::read_to_string(root.join("fixtures/synopsys/alu_timing.rpt")).unwrap();
    let (report, _, audit) = parse_timing_with_audit(&text, "alu_timing.rpt").unwrap();
    let verify = |design: &Design| {
        let target = Target::Design {
            name: "alu_syn.vg",
            design,
            top: top_id,
        };
        verify_report_parity(
            &report,
            Some(&audit),
            &[target],
            None,
            VerifyOptions::default(),
            None,
        )
    };
    assert_eq!(verify(&plain), verify(&hinted));

    let scene = layout_module(&plain, top_id);
    let at = HierarchyPath::default();
    for i in 0..report.paths.len() {
        let overlay = |d: &Design| {
            let mut s = scene.clone();
            let summary =
                apply_timing_to_schematic(&mut s, d, top_id, &at, Some(&report), i, None, true);
            (summary, s)
        };
        assert_eq!(overlay(&plain), overlay(&hinted), "path {i}");
    }
}

#[test]
fn every_load_path_reads_the_same_hints() {
    let lib_path = tmp_file("roles.lib", LIB);
    let src = "module bank (ck, clr, d, tc, q, y);
  input ck, clr, tc;
  input [1:0] d;
  output [1:0] q;
  output y;
  wire si;
  BANK2_X1 b (.CK(ck), .CLR(clr), .D(d), .Q(q));
  SDFFRS_X1 r (.CK(ck), .D(d[0]), .RN(clr), .SN(clr), .SI(si), .TC(tc), .Q(y));
  SCANBUS_X1 s (.T(d), .U(d), .Y(si));
  DFFX_X1 x (.CK(ck), .D(d[1]), .RN(clr));
  MIXBUS_X1 mx (.Q(d), .VDD(d), .VSS(d), .EN(d));
endmodule
";
    let v = tmp_file("bank.v", src);
    let lef_path = tmp_file(
        "bank.lef",
        "MACRO DFFX_X1\n PIN D DIRECTION INPUT ; END D\nEND DFFX_X1\n",
    );
    let config = LoadConfig {
        paths: vec![v.clone()],
        lib: vec![lib_path.clone()],
        infer_pins: true,
        lef: vec![lef_path.clone()],
        ..LoadConfig::default()
    };
    let d = config.load().unwrap();
    assert_eq!(d, config.load_with_sim_meta().unwrap().0);
    // `lef` on the config is read again on every load (an RTL reload).
    let lef = sililand::phys::load_lef(std::slice::from_ref(&lef_path)).unwrap();
    let no_lef = LoadConfig {
        lef: Vec::new(),
        ..config.clone()
    };
    assert_eq!(d, no_lef.load_with_lef(Some(&lef)).unwrap());
    // LEF and inferred: `DFFX_X1`. Liberty names the buses `D`, `Q`,
    // `VDD`, `VSS` and `EN` only bit by bit, and nothing guesses them.
    assert_eq!(d.pin_hint_counts(), (1, 1));
    assert_eq!(
        dir(&d, top(&d, "BANK2_X1"), "D"),
        (Input, Some(PinSource::Liberty))
    );
    assert_eq!(
        dir(&d, top(&d, "BANK2_X1"), "D[0]"),
        (Input, Some(PinSource::Liberty))
    );
    let mx = top(&d, "MIXBUS_X1");
    let cell = |m| d.cell_meta(m).unwrap();
    assert!(cell(top(&d, "BANK2_X1")).find_pin("D").is_none() && cell(mx).find_pin("Q").is_none());
    assert!(
        !d.pin_hints
            .as_ref()
            .unwrap()
            .inferred
            .contains_key("MIXBUS_X1")
    );
    assert!(d.is_pg_pin(mx, "VSS") && !d.is_pg_pin(mx, "VDD"));
    // The same pins through Yosys JSON.
    let json = tmp_file("bank.json", BANK_JSON);
    let yosys = LoadConfig {
        paths: vec![json.clone()],
        lef: Vec::new(),
        ..config.clone()
    }
    .load()
    .unwrap();
    for (cell, pin, want) in [
        (
            "BANK2_X1",
            "D",
            (Input, Some(PinSource::Liberty), [None; 4]),
        ),
        (
            "SCANBUS_X1",
            "T",
            (Input, Some(PinSource::Liberty), SCAN_CLOCK),
        ),
        (
            "SCANBUS_X1",
            "U",
            (Input, Some(PinSource::Liberty), SCAN_CLOCK),
        ),
        // Its members disagree on a direction, and on being power.
        ("MIXBUS_X1", "Q", (InOut, None, [None; 4])),
        ("MIXBUS_X1", "VDD", (InOut, None, [None; 4])),
        ("MIXBUS_X1", "VSS", (InOut, Some(PinSource::Liberty), PG)),
        // A role any member has holds for the bus.
        (
            "MIXBUS_X1",
            "EN",
            (Input, Some(PinSource::Liberty), CLOCK_ROLE),
        ),
    ] {
        for (from, d) in [("verilog", &d), ("yosys", &yosys)] {
            let m = top(d, cell);
            let r = d.effective_pin_roles(m, pin);
            let got = dir(d, m, pin);
            assert_eq!(
                (got.0, got.1, [r.pg, r.clock, r.reset, r.scan]),
                want,
                "{from} {cell}.{pin}"
            );
        }
    }
    let x = top(&d, "DFFX_X1");
    assert_eq!(dir(&d, x, "D"), (Input, Some(Lef)));
    assert_eq!(d.effective_pin_roles(x, "RN").reset, Some(Inferred));
    // The rest is as without hints.
    let bare = LoadConfig {
        infer_pins: false,
        lef: Vec::new(),
        ..config.clone()
    }
    .load()
    .unwrap();
    assert!(bare.pin_hints.is_none());
    assert_eq!((&bare.modules, &bare.cell_lib), (&d.modules, &d.cell_lib));
    for p in [lib_path, v, lef_path, json] {
        fs::remove_file(p).unwrap();
    }
}

const SCAN_CLOCK: [Option<PinSource>; 4] = [
    None,
    Some(PinSource::Liberty),
    None,
    Some(PinSource::Liberty),
];
const PG: [Option<PinSource>; 4] = [Some(PinSource::Liberty), None, None, None];
const CLOCK_ROLE: [Option<PinSource>; 4] = [None, Some(PinSource::Liberty), None, None];

/// `bank` of [`every_load_path_reads_the_same_hints`] as Yosys writes it,
/// with no port directions on the cells.
const BANK_JSON: &str = r#"{"modules": {"bank": {
  "attributes": {"top": "00000000000000000000000000000001"},
  "ports": {"ck": {"direction": "input", "bits": [2]}, "clr": {"direction": "input", "bits": [3]},
            "d": {"direction": "input", "bits": [4, 5]}, "q": {"direction": "output", "bits": [6, 7]}},
  "cells": {
    "b": {"type": "BANK2_X1", "connections": {"CK": [2], "CLR": [3], "D": [4, 5], "Q": [6, 7]}},
    "s": {"type": "SCANBUS_X1", "connections": {"T": [4, 5], "U": [4, 5], "Y": [8]}},
    "mx": {"type": "MIXBUS_X1", "connections": {"Q": [4, 5], "VDD": [4, 5], "VSS": [4, 5], "EN": [4, 5]}}
  },
  "netnames": {}
}}}"#;

#[test]
fn a_bus_bit_seed_starts_the_cone_from_its_bit_only() {
    let d = verilog(
        "module bits (input [1:0] a, output y0, y1);
  INVX u0 (.A(a[0]), .Y(y0));
  INVX u1 (.A(a[1]), .Y(y1));
endmodule
",
    );
    let m = top(&d, "bits");
    let module = d.module(m);
    let bit = resolve_net_bit(module, "a[0]");
    assert!(matches!(bit, Some(BitKey::Bits(_, 0, 0))));
    let o = ConeOptions::default();
    for seed in [port(&d, m, "a"), net(&d, m, "a")] {
        let cone = |bit| compute_cone_with_options_bit(&d, m, seed, bit, Fanout, o);
        assert_eq!(names(&d, m, &cone(bit).fanout_instances), set(&["u0"]));
        // No bit, or a key of another net, starts from every bit.
        let whole = compute_cone_with_options(&d, m, seed, Fanout, false, o);
        assert_eq!(cone(None), whole);
        assert_eq!(names(&d, m, &whole.fanout_instances), set(&["u0", "u1"]));
        let y0 = resolve_net_bit(module, "y0");
        assert_eq!(cone(y0).fanout_instances, whole.fanout_instances);
    }
}

#[test]
fn gate_level_cones_are_unchanged_by_default_options() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = LoadConfig {
        paths: vec![root.join("fixtures/synopsys/alu_syn.vg")],
        lib: vec![root.join("fixtures/synopsys/mini_stdcell.lib")],
        infer_pins: true,
        ..LoadConfig::default()
    };
    let d = config.load().unwrap();
    let m = d.find_module("alu_top").unwrap();
    let module = d.module(m);
    let seeds = (module
        .instances
        .iter()
        .map(|i| DesignRef::Instance(m, i.id)))
    .chain(module.ports.iter().map(|p| DesignRef::Port(m, p.id)))
    .chain(module.nets.iter().map(|n| DesignRef::Net(m, n.id)));
    for seed in seeds {
        let c = cone(&d, m, seed, Both, ConeOptions::default());
        assert_eq!(c, compute_cone(&d, m, seed, Both, true));
        assert!(!c.used_inferred_hints);
    }
    let zero = cone(
        &d,
        m,
        port(&d, m, "zero_flag"),
        Fanin,
        ConeOptions::default(),
    );
    assert_eq!(
        (zero.fanin_instances.len(), zero.fanin_nets.len()),
        (19, 19)
    );
    // The registers' `RN` is tied off, so only their clock counts.
    let reg = inst(&d, m, "u_rf/U_REG_0");
    let c = cone(&d, m, reg, Fanin, ALL);
    assert_eq!((c.fanin_excluded, c.used_name_filter), (ex(1, 0, 0), false));
}
