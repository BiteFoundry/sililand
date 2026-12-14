//! IEEE 1497 SDF parser: header scope (DIVIDER, TIMESCALE), DELAY/ABSOLUTE
//! arcs and triplets, and the fixtures/synopsys/alu.sdf back-annotation of
//! alu_syn.vg.

use std::path::{Path, PathBuf};

use sililand::ir::Module;
use sililand::sta::{DelayTriplet, EdgeDir, SdfData, SdfIoPath, load_sdf, parse_sdf};
use sililand::verilog::{ParseOptions, parse_verilog};
use smol_str::SmolStr;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/synopsys")
        .join(name)
}

fn parse(src: &str) -> SdfData {
    parse_sdf(src, "t.sdf").unwrap()
}

fn err(src: &str) -> String {
    parse_sdf(src, "bad.sdf").unwrap_err().to_string()
}

fn tri(min: Option<f64>, typ: Option<f64>, max: Option<f64>) -> DelayTriplet {
    DelayTriplet { min, typ, max }
}

fn all(v: f64) -> DelayTriplet {
    tri(Some(v), Some(v), Some(v))
}

fn close(got: Option<f64>, want: f64) -> bool {
    got.is_some_and(|g| (g - want).abs() < 1e-9 * want.abs().max(1.0))
}

/// `(DELAYFILE ...)` around one cell holding `arcs` under `DELAY/ABSOLUTE`.
fn cell(header: &str, inst: &str, arcs: &str) -> String {
    format!(
        "(DELAYFILE {header} (CELL (CELLTYPE \"X\") (INSTANCE {inst}) (DELAY (ABSOLUTE {arcs}))))"
    )
}

fn arcs(sdf: &SdfData) -> Vec<(Option<EdgeDir>, &str, &str)> {
    (sdf.cells.iter().flat_map(|c| &c.iopaths))
        .map(|p| (p.from_edge, p.from_pin.as_str(), p.to_pin.as_str()))
        .collect()
}

fn alu_syn_top() -> Module {
    let design = parse_verilog(&ParseOptions {
        paths: vec![fixture("alu_syn.vg")],
        ..Default::default()
    })
    .unwrap();
    design
        .module(design.find_module("alu_top").unwrap())
        .clone()
}

// ---- fixtures/synopsys/alu.sdf ---------------------------------------------

/// `(instance, cell type, IOPATH from -> to)` in file order.
const ALU_CELLS: [(&str, &str, &[&str]); 11] = [
    ("", "alu_top", &[]),
    ("u_dec/U0", "BUF_X1", &["A Y"]),
    ("u_rf/U_REG_0", "DFFR_X1", &["CK Q"]),
    ("u_rf/U_REG_1", "DFFR_X1", &["CK Q"]),
    ("u_rf/U5", "MUX2_X1", &["A Y", "B Y", "S Y"]),
    ("u_rf/U3", "MUX2_X1", &["A Y", "B Y", "S Y"]),
    ("u_rf/U4", "MUX2_X1", &["A Y", "B Y", "S Y"]),
    ("u_alu/u_add/0", "FA_X1", &["A S", "B S", "CI S"]),
    ("u_alu/U_MUX_0", "MUX2_X1", &["A Y", "S Y"]),
    ("u_alu/U5", "MUX2_X1", &["A Y", "S Y"]),
    ("U_OBUF_0", "BUF_X1", &["A Y"]),
];

/// `(driver, load, alu_syn.vg net)` for every top-level INTERCONNECT.
const ALU_WIRES: [(&str, &str, &str); 12] = [
    ("u_rf/U_REG_0/Q", "u_rf/U5/A", "u_rf/regs[0][0]"),
    ("u_rf/U5/Y", "u_alu/u_add/0/A", "op_a[0]"),
    ("u_alu/u_add/0/S", "u_alu/U_MUX_0/A", "u_alu/sum[0]"),
    ("u_alu/U_MUX_0/Y", "u_alu/U5/A", "u_alu/n1"),
    ("u_alu/U5/Y", "u_rf/U3/B", "alu_result[0]"),
    ("u_rf/U3/Y", "u_rf/U_REG_0/D", "u_rf/n0"),
    ("instr[28]", "u_dec/U0/A", "instr[28]"),
    ("u_dec/U0/Y", "u_alu/U_MUX_0/S", "alu_op[0]"),
    ("u_alu/U5/Y", "U_OBUF_0/A", "alu_result[0]"),
    ("U_OBUF_0/Y", "result_out[0]", "result_out[0]"),
    ("u_rf/U_REG_1/Q", "u_rf/U4/A", "u_rf/regs[1][0]"),
    ("u_rf/U4/Y", "u_rf/U_REG_1/D", "u_rf/n1"),
];

#[test]
fn alu_sdf_header_cells_and_arcs() {
    let sdf = load_sdf(&fixture("alu.sdf")).unwrap();
    assert!(sdf.source.ends_with("alu.sdf"), "{}", sdf.source);
    assert_eq!(sdf.divider, '/');
    assert_eq!(sdf.timescale_ns, 1.0);

    let got: Vec<(&str, &str, Vec<String>)> = (sdf.cells.iter())
        .map(|c| {
            let arcs = (c.iopaths.iter())
                .map(|p| format!("{} {}", p.from_pin, p.to_pin))
                .collect();
            (c.instance.as_str(), c.celltype.as_str(), arcs)
        })
        .collect();
    let want: Vec<(&str, &str, Vec<String>)> = (ALU_CELLS.iter())
        .map(|(i, t, a)| (*i, *t, a.iter().map(|s| s.to_string()).collect()))
        .collect();
    assert_eq!(got, want);

    // The flops launch on the rising clock edge; TIMINGCHECK SETUP/HOLD are not arcs.
    for inst in ["u_rf/U_REG_0", "u_rf/U_REG_1"] {
        let [q] = sdf.cell_delays_for(inst)[..] else {
            panic!("{inst}: one IOPATH expected");
        };
        assert_eq!(q.from_edge, Some(EdgeDir::Rise), "{inst}");
        assert_eq!(q.cond, None);
    }
    let q0 = sdf.cell_delays_for("u_rf/U_REG_0")[0];
    assert_eq!(q0.rise, tri(Some(0.098), Some(0.112), Some(0.131)));
    assert_eq!(q0.fall, Some(tri(Some(0.089), Some(0.101), Some(0.118))));

    // Path 1's bottleneck: the full adder's A -> S arc is the slowest cell arc.
    let slowest = (sdf.cells.iter())
        .flat_map(|c| c.iopaths.iter().map(move |p| (c, p)))
        .max_by(|a, b| a.1.worst_ns().partial_cmp(&b.1.worst_ns()).unwrap())
        .unwrap();
    assert_eq!(
        (slowest.0.instance.as_str(), slowest.1.from_pin.as_str()),
        ("u_alu/u_add/0", "A")
    );
    assert_eq!(slowest.1.worst_ns(), Some(0.186));
}

#[test]
fn alu_sdf_interconnects_follow_alu_syn_nets() {
    let sdf = load_sdf(&fixture("alu.sdf")).unwrap();
    let got: Vec<(&str, &str)> = (sdf.interconnects.iter())
        .map(|ic| (ic.from_pin.as_str(), ic.to_pin.as_str()))
        .collect();
    let want: Vec<(&str, &str)> = ALU_WIRES.iter().map(|(f, t, _)| (*f, *t)).collect();
    assert_eq!(got, want);
    for ic in &sdf.interconnects {
        assert!(ic.rise.typ.is_some() && ic.fall.is_some_and(|f| f.typ.is_some()));
    }

    // Every annotated name is real in alu_syn.vg: instance, cell type, pins, nets.
    let top = alu_syn_top();
    let net_of = |endpoint: &str| -> String {
        let Some((inst, pin)) = endpoint.rsplit_once('/') else {
            assert!(
                (top.ports.iter()).any(|p| endpoint.starts_with(&format!("{}[", p.name))),
                "{endpoint}: not a port of alu_top"
            );
            return endpoint.to_string();
        };
        let found = (top.instances.iter()).find(|i| i.name == inst);
        let found = found.unwrap_or_else(|| panic!("{inst}: not in alu_syn.vg"));
        let conn = (found.connections.iter()).find(|c| c.port_name.as_deref() == Some(pin));
        conn.unwrap_or_else(|| panic!("{endpoint}: pin not connected"))
            .expr
            .to_string()
    };
    for (from, to, net) in ALU_WIRES {
        assert_eq!(net_of(from), net, "{from}");
        assert_eq!(net_of(to), net, "{to}");
    }
    for c in sdf.cells.iter().filter(|c| !c.instance.is_empty()) {
        let inst = (top.instances.iter()).find(|i| i.name == c.instance);
        let inst = inst.unwrap_or_else(|| panic!("{}: not in alu_syn.vg", c.instance));
        assert_eq!(inst.module_name, c.celltype, "{}", c.instance);
        for p in &c.iopaths {
            net_of(&format!("{}/{}", c.instance, p.from_pin));
            net_of(&format!("{}/{}", c.instance, p.to_pin));
        }
    }
}

#[test]
fn alu_sdf_queries_split_cell_and_wire_delay() {
    let sdf = load_sdf(&fixture("alu.sdf")).unwrap();
    assert_eq!(sdf.cell_delays_for("u_rf/U5").len(), 3);
    assert!(sdf.cell_delays_for("u_rf").is_empty());

    // Path 3, the short hold loop around U_REG_1.
    let u4: Vec<(&str, &str)> = (sdf.interconnects_for_inst("u_rf/U4").into_iter())
        .map(|ic| (ic.from_pin.as_str(), ic.to_pin.as_str()))
        .collect();
    assert_eq!(
        u4,
        [
            ("u_rf/U_REG_1/Q", "u_rf/U4/A"),
            ("u_rf/U4/Y", "u_rf/U_REG_1/D")
        ]
    );
    let pins = |list: &[(&str, &str)]| -> Vec<(SmolStr, SmolStr)> {
        list.iter()
            .map(|(c, p)| ((*c).into(), (*p).into()))
            .collect()
    };
    let hold = pins(&[
        ("u_rf/U_REG_1", "Q"),
        ("u_rf/U4", "A"),
        ("u_rf/U4", "Y"),
        ("u_rf/U_REG_1", "D"),
    ]);
    assert_eq!(sdf.interconnects_matching_pins(&hold).len(), 2);
    let port = sdf.interconnects_matching_pins(&pins(&[("PIN", "instr[28]"), ("u_dec/U0", "A")]));
    assert_eq!(port.len(), 1);
    assert_eq!(port[0].rise, tri(Some(0.004), Some(0.005), Some(0.006)));
    let out =
        sdf.interconnects_matching_pins(&pins(&[("U_OBUF_0", "Y"), ("PIN", "result_out[0]")]));
    assert_eq!(out.len(), 1);

    assert_eq!(
        sdf.cell_vs_wire_ns("u_alu/u_add/0"),
        (Some(0.186), Some(0.025))
    );
    assert_eq!(sdf.cell_vs_wire_ns("u_rf/U4"), (Some(0.065), Some(0.004)));
    assert_eq!(sdf.cell_vs_wire_ns("u_dec/U9"), (None, None));
}

#[test]
fn non_sdf_or_missing_file_is_rejected_with_its_path() {
    let path = fixture("alu_syn.vg");
    let e = load_sdf(&path).unwrap_err().to_string();
    assert_eq!(
        e,
        format!("{}: expected IEEE 1497 SDF (DELAYFILE ...)", path.display())
    );
    let missing = fixture("no_such.sdf");
    let e = load_sdf(&missing).unwrap_err().to_string();
    assert_eq!(e, format!("cannot read SDF file {}", missing.display()));
}

// ---- DIVIDER and INSTANCE scope --------------------------------------------

#[test]
fn divider_defaults_to_dot() {
    let sdf = parse(
        r#"(DELAYFILE
             (DESIGN "top.v1")   // a.b (INTERCONNECT x.y z.w (9)) in a comment
             /* (DIVIDER /) */
             (CELL (CELLTYPE "MUX2.X1") (INSTANCE u_alu.U1)
               (DELAY (ABSOLUTE (IOPATH A Y (0.5:1.25:2.0)))))
             (CELL (CELLTYPE "top") (INSTANCE)
               (DELAY (ABSOLUTE (INTERCONNECT u_alu.U1.Y u_alu\.x.A (0.1))))))"#,
    );
    assert_eq!(sdf.divider, '.');
    assert_eq!(sdf.cells[0].instance, "u_alu/U1");
    assert_eq!(sdf.cells[0].celltype, "MUX2.X1");
    assert_eq!(
        sdf.cells[0].iopaths[0].rise,
        tri(Some(0.5), Some(1.25), Some(2.0))
    );
    assert_eq!(sdf.interconnects.len(), 1);
    assert_eq!(sdf.interconnects[0].from_pin, "u_alu/U1/Y");
    // The escaped dot stays part of the instance name.
    assert_eq!(sdf.interconnects[0].to_pin, "u_alu.x/A");
}

#[test]
fn explicit_divider_slash_or_dot() {
    // With "/" a dot is an ordinary name character and "\/" keeps a
    // flattened leaf name whole, as alu.sdf writes u_rf\/U_REG_0.
    let slash = parse(&cell(
        "(DIVIDER /)",
        "",
        "(INTERCONNECT a.b/U1/Y u_rf\\/U_REG_0/D (0.1))",
    ));
    assert_eq!(slash.divider, '/');
    assert_eq!(slash.interconnects[0].from_pin, "a.b/U1/Y");
    assert_eq!(slash.interconnects[0].to_pin, "u_rf/U_REG_0/D");
    let inst = parse(&cell("(DIVIDER /)", "a.b/U1", "(IOPATH A Y (0.1))"));
    assert_eq!(inst.cells[0].instance, "a.b/U1");

    let dot = parse(&cell("(DIVIDER .)", "u_alu.U1", "(IOPATH A Y (0.1))"));
    assert_eq!(dot.divider, '.');
    assert_eq!(dot.cells[0].instance, "u_alu/U1");
}

#[test]
fn empty_instance_is_top_scope_and_named_instance_prefixes_interconnects() {
    let sdf = parse(
        r#"(DELAYFILE (DIVIDER /)
             (CELL (CELLTYPE "alu_top") (INSTANCE)
               (DELAY (ABSOLUTE (INTERCONNECT u_rf/U5/Y u_alu/U1/A (0.2) (0.3)))))
             (CELL (CELLTYPE "alu") (INSTANCE u_alu)
               (DELAY (ABSOLUTE (INTERCONNECT U1/Y U2/A (0.4))))))"#,
    );
    assert_eq!(sdf.cells[0].instance, "");
    let got: Vec<(&str, &str)> = (sdf.interconnects.iter())
        .map(|ic| (ic.from_pin.as_str(), ic.to_pin.as_str()))
        .collect();
    assert_eq!(
        got,
        [("u_rf/U5/Y", "u_alu/U1/A"), ("u_alu/U1/Y", "u_alu/U2/A")]
    );
    assert_eq!(sdf.interconnects[0].rise, all(0.2));
    assert_eq!(sdf.interconnects[0].fall, Some(all(0.3)));
    assert_eq!(sdf.interconnects_for_inst("u_alu/U1").len(), 2);
    assert_eq!(sdf.interconnects_for_inst("u_rf").len(), 1);
}

// ---- TIMESCALE ---------------------------------------------------------------

#[test]
fn timescale_scales_values_to_ns_once() {
    let cases = [
        ("", 1.0),
        ("(TIMESCALE 100 ps)", 0.1),
        ("(TIMESCALE 100ps)", 0.1),
        ("(TIMESCALE 10ps)", 0.01),
        ("(TIMESCALE 1 ns)", 1.0),
        ("(TIMESCALE 1.0ns)", 1.0),
        ("(TIMESCALE 0.5 ns)", 0.5),
        ("(TIMESCALE 1us)", 1e3),
        ("(TIMESCALE 10 ms)", 1e7),
        ("(TIMESCALE 1 s)", 1e9),
        ("(TIMESCALE 100 fs)", 1e-4),
    ];
    for (header, scale) in cases {
        let sdf = parse(&format!(
            "(DELAYFILE {header}
               (CELL (CELLTYPE \"X\") (INSTANCE u1)
                 (DELAY (ABSOLUTE (IOPATH A Y (1:2:3) (::4))
                                  (INTERCONNECT a/Y u1/A (2))))))"
        ));
        assert!(close(Some(sdf.timescale_ns), scale), "{header}");
        let p = &sdf.cells[0].iopaths[0];
        assert!(close(p.rise.min, scale), "{header}");
        assert!(close(p.rise.typ, 2.0 * scale), "{header}");
        assert!(close(p.rise.max, 3.0 * scale), "{header}");
        assert!(close(p.fall.unwrap().max, 4.0 * scale), "{header}");
        assert!(
            close(sdf.interconnects[0].rise.typ, 2.0 * scale),
            "{header}"
        );
    }
    // Value 2 at 100 ps is 0.2 ns whichever spelling is used.
    for ts in ["100 ps", "100ps"] {
        let sdf = parse(&cell(
            &format!("(TIMESCALE {ts})"),
            "u1",
            "(IOPATH A Y (2))",
        ));
        assert!(close(sdf.cells[0].iopaths[0].rise.typ, 0.2), "{ts}");
    }
}

// ---- Triplets, IOPATH, COND ------------------------------------------------

fn one_arc(delays: &str) -> SdfIoPath {
    let sdf = parse(&cell("", "u1", &format!("(IOPATH A Y {delays})")));
    sdf.cells[0].iopaths[0].clone()
}

#[test]
fn empty_triplet_slots_stay_none() {
    let max_only = one_arc("(::0.15)").rise;
    assert_eq!(max_only, tri(None, None, Some(0.15)));
    assert_eq!(max_only.representative(), Some(0.15));
    assert_eq!(max_only.corner_label(), Some("max"));

    let min_max = one_arc("(0.1::0.2)").rise;
    assert_eq!(min_max, tri(Some(0.1), None, Some(0.2)));
    assert_eq!(min_max.representative(), Some(0.2));

    let min_only = one_arc("(0.1::)").rise;
    assert_eq!(min_only, tri(Some(0.1), None, None));
    assert_eq!(min_only.representative(), Some(0.1));
    assert_eq!(min_only.corner_label(), Some("min"));

    let empty = one_arc("()");
    assert_eq!(empty.rise, DelayTriplet::default());
    assert_eq!(empty.rise.representative(), None);
    assert_eq!(empty.fall, None);
    assert_eq!(empty.worst_ns(), None);

    let single = one_arc("(0.12)").rise;
    assert_eq!(single, all(0.12));
    assert_eq!(single.representative(), Some(0.12));
    assert_eq!(single.corner_label(), Some("typ"));

    assert_eq!(
        one_arc("( 1 : 2 : 3 )").rise,
        tri(Some(1.0), Some(2.0), Some(3.0))
    );
    assert_eq!(
        one_arc("(-0.01::0.02)").rise,
        tri(Some(-0.01), None, Some(0.02))
    );
}

#[test]
fn iopath_keeps_rise_and_fall_separate() {
    let p = one_arc("(1:2:3) (4:5:6)");
    assert_eq!(p.rise, tri(Some(1.0), Some(2.0), Some(3.0)));
    assert_eq!(p.fall, Some(tri(Some(4.0), Some(5.0), Some(6.0))));
    assert_eq!(p.worst_ns(), Some(5.0));

    // One value covers both transitions: no fabricated fall triplet.
    assert_eq!(one_arc("(0.3)").fall, None);
    let fall_only = one_arc("() (0.2)");
    assert_eq!(fall_only.rise, DelayTriplet::default());
    assert_eq!(fall_only.fall, Some(all(0.2)));
    assert_eq!(fall_only.worst_ns(), Some(0.2));
    // RETAIN is not an output transition.
    let retain = one_arc("(RETAIN (0.01)) (0.3) (0.4)");
    assert_eq!((retain.rise, retain.fall), (all(0.3), Some(all(0.4))));
}

#[test]
fn edges_and_cond_stay_apart_from_pins_and_values() {
    let sdf = parse(&cell(
        "",
        "u1",
        r#"(IOPATH (posedge CK) Q (1:2:3) (4:5:6))
           (IOPATH (negedge CK) Q (0.7))
           (COND A==1'b0 && (B==1'b1) (IOPATH S Y (0.3) (0.4)))
           (COND "s_high" S==1'b1 (IOPATH (posedge B) Y (0.5)))
           (IOPATH S Y (0.6))"#,
    ));
    assert_eq!(
        arcs(&sdf),
        [
            (Some(EdgeDir::Rise), "CK", "Q"),
            (Some(EdgeDir::Fall), "CK", "Q"),
            (None, "S", "Y"),
            (Some(EdgeDir::Rise), "B", "Y"),
            (None, "S", "Y"),
        ]
    );
    let p = &sdf.cells[0].iopaths;
    let conds: Vec<Option<&str>> = p.iter().map(|p| p.cond.as_deref()).collect();
    assert_eq!(
        conds,
        [
            None,
            None,
            Some("A==1'b0 && (B==1'b1)"),
            Some("S==1'b1"),
            None
        ]
    );
    assert_eq!((p[2].rise, p[2].fall), (all(0.3), Some(all(0.4))));
    assert_eq!(p[3].rise, all(0.5));
    // The conditional and unconditional S -> Y rows are not merged.
    assert_eq!(sdf.cell_delays_for("u1").len(), 5);
}

#[test]
fn increment_timingcheck_and_other_blocks_are_skipped() {
    let sdf = parse(
        r#"(DELAYFILE
             (CELL (CELLTYPE "DFFR_X1") (INSTANCE r)
               (IOPATH CK Q (8))
               (DELAY
                 (INCREMENT (IOPATH (posedge CK) Q (9:9:9)) (INTERCONNECT a/Y r/D (9)))
                 (PATHPULSE A Y (0.1))
                 (ABSOLUTE (IOPATH (posedge CK) Q (1:1:1))))
               (TIMINGCHECK
                 (SETUP D (posedge CK) (2))
                 (HOLD D (COND RN (posedge CK)) (3))
                 (IOPATH CK Q (7)))))"#,
    );
    let [q] = sdf.cell_delays_for("r")[..] else {
        panic!("one ABSOLUTE IOPATH expected: {:?}", sdf.cells);
    };
    assert_eq!(q.rise, all(1.0));
    assert!(sdf.interconnects.is_empty());
}

#[test]
fn comments_and_strings_do_not_change_structure() {
    let sdf = parse(
        "// (CELL (CELLTYPE \"X\") (INSTANCE fake) (DELAY (ABSOLUTE (IOPATH A Y (1)))))\n\
         (DELAYFILE /* (CELL ( unbalanced\n over lines */ (DESIGN \"a (b) \\\" c\")\n\
           (CELL (CELLTYPE \"BUF_X1\") // trailing (\n\
             (INSTANCE u1) (DELAY (ABSOLUTE (IOPATH A Y (0.1))))))",
    );
    let insts: Vec<&str> = sdf.cells.iter().map(|c| c.instance.as_str()).collect();
    assert_eq!(insts, ["u1"]);
    assert_eq!(sdf.cells[0].iopaths[0].rise, all(0.1));
}

// ---- Errors ------------------------------------------------------------------

#[test]
fn rejects_non_sdf_unbalanced_and_bad_values() {
    let not_sdf = "bad.sdf: expected IEEE 1497 SDF (DELAYFILE ...)";
    for src in [
        "",
        "// only a comment\n",
        "module m (a); input a; endmodule",
        "(DESIGN \"alu_top\")",
        "()",
    ] {
        assert_eq!(err(src), not_sdf, "{src:?}");
    }

    let e = err("(DELAYFILE\n  (CELL (CELLTYPE \"X\")\n    (INSTANCE u1)\n");
    assert_eq!(e, "bad.sdf: unclosed '(' opened at line 2");
    assert_eq!(
        err("(DELAYFILE (DESIGN \"x\"))\n)"),
        "bad.sdf: unmatched ')' at line 2"
    );
    assert_eq!(err(")(DELAYFILE)"), "bad.sdf: unmatched ')' at line 1");

    for ts in ["100 xs", "fast", "-1 ns", "ns", "0ps", ""] {
        let e = err(&format!("(DELAYFILE (TIMESCALE {ts}))"));
        assert!(e.starts_with("bad.sdf: invalid TIMESCALE"), "{ts}: {e}");
    }
    let e = err(&cell("", "u1", "(IOPATH A Y (0.1:0.2))"));
    assert_eq!(e, "bad.sdf: invalid delay triplet (0.1:0.2)");
    let e = err(&cell("", "u1", "(IOPATH A Y (abc))"));
    assert_eq!(e, "bad.sdf: invalid delay value (abc)");
}
