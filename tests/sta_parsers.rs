//! Track S2-A: PrimeTime/DC/ICC2 `report_timing`, OpenSTA `report_checks -format full`
//! and static SDC parsers, against the canonical `fixtures/synopsys/{alu_timing.rpt,alu.sdc}`
//! and inline report/SDC snippets.

use std::fs;
use std::path::PathBuf;

use sililand::ir::PortDir;
use sililand::sta::{
    ClockDef, EdgeDir, GeneratedClockDef, IoDelay, IoDelayKind, PathType, SdcConstraints,
    SdcTarget, SlackStatus, TimingException, TimingExceptionKind, TimingPath, TimingPoint,
    load_sdc, load_timing, parse_sdc, parse_timing,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/synopsys")
        .join(name)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn some_close(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| close(a, b))
}

fn names(points: &[TimingPoint]) -> Vec<&str> {
    points.iter().map(|p| p.point.as_str()).collect()
}

fn find<'a>(path: &'a TimingPath, name: &str) -> &'a TimingPoint {
    path.data_points
        .iter()
        .find(|p| p.point == name)
        .unwrap_or_else(|| panic!("{name} not in {:?}", names(&path.data_points)))
}

fn timing_paths(src: &str) -> Vec<TimingPath> {
    parse_timing(src, "t.rpt").unwrap().paths
}

const NO_PATHS: &str = "no complete timing paths found (expected PrimeTime/DC/ICC2 report_timing or OpenSTA report_checks -format full)";

// ---- alu_timing.rpt ------------------------------------------------------

#[test]
fn alu_timing_fixture_has_the_three_canonical_paths() {
    let report = load_timing(&fixture("alu_timing.rpt")).unwrap();
    let [setup, io, hold] = &report.paths[..] else {
        panic!("{} paths", report.paths.len())
    };
    assert_eq!(
        report.paths.iter().map(|p| p.index).collect::<Vec<_>>(),
        [0, 1, 2]
    );

    // Path 1: reg2reg setup violation through the full adder.
    assert_eq!(
        (setup.startpoint.as_str(), setup.endpoint.as_str()),
        ("u_rf/U_REG_0", "u_rf/U_REG_0")
    );
    assert_eq!(setup.path_group.as_deref(), Some("clk"));
    assert_eq!(
        (setup.path_type, setup.check_kind.as_str()),
        (PathType::Max, "setup")
    );
    assert!(close(setup.slack_ns, -0.42) && setup.is_violated());
    assert_eq!(setup.status, SlackStatus::Violated);
    assert!(
        close(setup.data_arrival_ns, 2.33),
        "first arrival, not the -2.33 summary"
    );
    assert!(close(setup.data_required_ns, 1.91));
    assert_eq!(
        names(&setup.launch_clock_points),
        ["clock clk (rise edge)", "clock source latency", "clk"]
    );
    assert_eq!(
        names(setup.data_path_points()),
        [
            "u_rf/U_REG_0/CK",
            "u_rf/U_REG_0/Q",
            "u_rf/regs[0][0]",
            "u_rf/U5/A",
            "u_rf/U5/Y",
            "op_a[0]",
            "u_alu/u_add/0/A",
            "u_alu/u_add/0/S",
            "u_alu/sum[0]",
            "u_alu/U_MUX_0/A",
            "u_alu/U_MUX_0/Y",
            "u_alu/n1",
            "u_alu/U5/A",
            "u_alu/U5/Y",
            "alu_result[0]",
            "u_rf/U3/B",
            "u_rf/U3/Y",
            "u_rf/n0",
            "u_rf/U_REG_0/D",
        ]
    );
    let (i, star) = setup.max_incr_stage().unwrap();
    assert_eq!(
        (i, star.point.as_str(), star.cell_type.as_deref()),
        (7, "u_alu/u_add/0/S", Some("FA_X1"))
    );
    assert!(some_close(star.incr_ns, 0.75) && some_close(star.path_ns, 1.52));
    assert_eq!(star.edge, Some(EdgeDir::Rise));
    let q = find(setup, "u_rf/U_REG_0/Q");
    assert_eq!(
        (q.cell_type.as_deref(), q.edge, q.is_net),
        (Some("DFFR_X1"), Some(EdgeDir::Fall), false)
    );
    // Fanout/Cap on net rows are not delays; the `&` RC mark is not a column.
    let net = find(setup, "u_rf/regs[0][0]");
    assert_eq!(
        (net.is_net, net.cell_type.as_ref(), net.incr_ns, net.path_ns),
        (true, None, None, None)
    );
    assert!(some_close(find(setup, "u_rf/U5/A").incr_ns, 0.04));
    assert!(some_close(find(setup, "u_rf/U5/A").path_ns, 0.50));
    // Input pins are reported, so cell and net delays separate and add up to the data path.
    let (cell, net) = setup.cell_vs_net_totals().unwrap();
    assert!(
        close(cell, 0.40 + 0.22 + 0.75 + 0.22 + 0.22 + 0.22),
        "cell {cell}"
    );
    assert!(
        close(net, 0.04 + 0.05 + 0.03 + 0.02 + 0.06 + 0.04),
        "net {net}"
    );
    assert!(close(cell + net, setup.data_arrival_ns - 0.06));

    // Path 2: input port to output port, met.
    assert_eq!(
        (io.startpoint.as_str(), io.endpoint.as_str()),
        ("instr[28]", "result_out[0]")
    );
    assert_eq!(
        (io.path_type, io.check_kind.as_str(), io.status),
        (PathType::Max, "setup", SlackStatus::Met)
    );
    assert!(close(io.slack_ns, 1.15) && !io.is_violated());
    assert!(close(io.data_arrival_ns, 0.67) && close(io.data_required_ns, 1.82));
    assert_eq!(
        names(&io.launch_clock_points),
        [
            "clock clk (rise edge)",
            "clock network delay (ideal)",
            "input external delay"
        ]
    );
    assert_eq!(
        names(&io.data_points),
        [
            "instr[28]",
            "u_dec/U0/A",
            "u_dec/U0/Y",
            "alu_op[0]",
            "u_alu/U_MUX_0/S",
            "u_alu/U_MUX_0/Y",
            "u_alu/n1",
            "u_alu/U5/A",
            "u_alu/U5/Y",
            "alu_result[0]",
            "U_OBUF_0/A",
            "U_OBUF_0/Y",
            "result_out[0]",
        ]
    );
    let (port_in, port_out) = (&io.data_points[0], io.data_points.last().unwrap());
    assert_eq!((port_in.cell_type.as_ref(), port_in.is_net), (None, false));
    assert_eq!(
        (port_out.cell_type.as_ref(), port_out.is_net),
        (None, false)
    );
    assert_eq!(io.max_incr_stage().unwrap().1.point, "u_alu/U_MUX_0/Y");

    // Path 3: reg2reg hold violation; the summary negates the required time.
    assert_eq!(
        (hold.startpoint.as_str(), hold.endpoint.as_str()),
        ("u_rf/U_REG_1", "u_rf/U_REG_1")
    );
    assert_eq!(
        (hold.path_type, hold.check_kind.as_str(), hold.status),
        (PathType::Min, "hold", SlackStatus::Violated)
    );
    assert!(close(hold.slack_ns, -0.08));
    assert!(close(hold.data_arrival_ns, 0.23) && close(hold.data_required_ns, 0.31));
    assert_eq!(
        names(&hold.data_points),
        [
            "u_rf/U_REG_1/CK",
            "u_rf/U_REG_1/Q",
            "u_rf/regs[1][0]",
            "u_rf/U4/A",
            "u_rf/U4/Y",
            "u_rf/n1",
            "u_rf/U_REG_1/D",
        ]
    );
}

/// Every pin, cell type, net and port the report names exists in alu_syn.vg.
#[test]
fn alu_timing_names_exist_in_the_synthesized_netlist() {
    let vg = fs::read_to_string(fixture("alu_syn.vg")).unwrap();
    let report = load_timing(&fixture("alu_timing.rpt")).unwrap();
    for pt in report.paths.iter().flat_map(|p| &p.data_points) {
        let name = pt.point.as_str();
        match (&pt.cell_type, name.rsplit_once('/')) {
            (Some(cell), Some((inst, pin))) => {
                let at = [format!("{cell} \\{inst} "), format!("{cell} {inst} ")]
                    .iter()
                    .find_map(|decl| vg.find(decl.as_str()))
                    .unwrap_or_else(|| panic!("no {cell} instance {inst}"));
                let stmt = &vg[at..at + vg[at..].find(';').unwrap()];
                assert!(
                    stmt.contains(&format!(".{pin}(")),
                    "{inst} has no pin {pin}"
                );
            }
            _ => assert!(
                vg.contains(&format!("\\{name} ")) || vg.contains(&format!("({name})")),
                "no net or port {name}"
            ),
        }
    }
}

// ---- OpenSTA report_checks -format full ----------------------------------

const OPENSTA_SETUP: &str = r#"
Startpoint: r1 (rising edge-triggered flip-flop clocked by clk)
Endpoint: r2 (rising edge-triggered flip-flop clocked by clk)
Path Group: clk
Path Type: max

Fanout     Cap    Slew   Delay    Time   Description
-----------------------------------------------------------------------------
                  0.00    0.00    0.00   clock clk (rise edge)
                          0.02    0.02   clock network delay (propagated)
                  0.01    0.00    0.02 ^ r1/CK (DFFR_X1)
                  0.01    0.05    0.07 v r1/Q (DFFR_X1)
     1    0.00                           r1q (net)
                  0.01    0.00    0.07 v u1/A (MUX2_X1)
                  0.01    0.03    0.10 v u1/Y (MUX2_X1)
     1    0.00                           u1y (net)
                  0.01    0.00    0.10 v r2/D (DFFR_X1)
                                  0.10   data arrival time

                  0.00   10.00   10.00   clock clk (rise edge)
                          0.02   10.02   clock network delay (propagated)
                          0.00   10.02   clock reconvergence pessimism
                                 10.02 ^ r2/CK (DFFR_X1)
                         -0.04    9.98   library setup time
                                  9.98   data required time
-----------------------------------------------------------------------------
                                  9.98   data required time
                                 -0.10   data arrival time
-----------------------------------------------------------------------------
                                  9.88   slack (MET)
"#;

#[test]
fn opensta_full_format_reads_fields_and_ignores_the_negated_arrival() {
    let [path] = &timing_paths(OPENSTA_SETUP)[..] else {
        panic!()
    };
    assert_eq!(
        (path.startpoint.as_str(), path.endpoint.as_str()),
        ("r1", "r2")
    );
    assert!(close(path.data_arrival_ns, 0.10), "not the -0.10 repeat");
    assert!(close(path.data_required_ns, 9.98));
    assert!(close(path.slack_ns, 9.88) && path.status == SlackStatus::Met);
    assert_eq!(
        names(&path.launch_clock_points),
        ["clock clk (rise edge)", "clock network delay (propagated)"]
    );
    assert_eq!(
        names(&path.data_points),
        ["r1/CK", "r1/Q", "r1q", "u1/A", "u1/Y", "u1y", "r2/D"]
    );
    // Slew sits left of Delay: the 0.01 slew is never read as the delay.
    let ck = &path.data_points[0];
    assert!(some_close(ck.incr_ns, 0.00) && some_close(ck.path_ns, 0.02));
    assert_eq!(
        (ck.edge, ck.cell_type.as_deref()),
        (Some(EdgeDir::Rise), Some("DFFR_X1"))
    );
    let q = &path.data_points[1];
    assert!(some_close(q.incr_ns, 0.05) && some_close(q.path_ns, 0.07));
    assert_eq!(q.edge, Some(EdgeDir::Fall));
    // Fanout/Cap only: a net name without delays.
    let net = &path.data_points[2];
    assert_eq!(
        (net.is_net, net.incr_ns, net.path_ns, net.edge),
        (true, None, None, None)
    );
    assert_eq!(path.max_incr_stage().unwrap().1.point, "r1/Q");
    let (cell, net) = path.cell_vs_net_totals().unwrap();
    assert!(close(cell, 0.08) && close(net, 0.0), "{cell} {net}");
}

const OPENSTA_ASYNC: &str = r#"
Startpoint: rst (input port clocked by clk)
Endpoint: r1 (recovery check against rising-edge clock clk)
Path Group: asynchronous
Path Type: max

  Delay    Time   Description
---------------------------------------------------------
   0.00    0.00   clock clk (rise edge)
   0.00    0.00   clock network delay (ideal)
   0.50    0.50 v input external delay
   0.00    0.50 v rst (in)
   0.02    0.52 v r1/RN (DFFR_X1)
           0.52   data arrival time

  10.00   10.00   clock clk (rise edge)
   0.00   10.00   clock network delay (ideal)
          10.00 ^ r1/CK (DFFR_X1)
  -0.05    9.95   library recovery time
           9.95   data required time
---------------------------------------------------------
           9.95   data required time
          -0.52   data arrival time
---------------------------------------------------------
           9.43   slack (MET)


Startpoint: rst (input port clocked by clk)
Endpoint: r1 (removal check against rising-edge clock clk)
Path Group: asynchronous
Path Type: min

  Delay    Time   Description
---------------------------------------------------------
   0.00    0.00   clock clk (rise edge)
   0.00    0.00   clock network delay (ideal)
   0.10    0.10 ^ input external delay
   0.00    0.10 ^ rst (in)
   0.02    0.12 ^ r1/RN (DFFR_X1)
           0.12   data arrival time

   0.00    0.00   clock clk (rise edge)
   0.00    0.00   clock network delay (ideal)
           0.00 ^ r1/CK (DFFR_X1)
   0.20    0.20   library removal time
           0.20   data required time
---------------------------------------------------------
           0.12   data arrival time
          -0.20   data required time
---------------------------------------------------------
          -0.08   slack (VIOLATED)
"#;

#[test]
fn recovery_and_removal_check_names_are_kept_verbatim() {
    let [recovery, removal] = &timing_paths(OPENSTA_ASYNC)[..] else {
        panic!()
    };
    assert_eq!(
        (recovery.path_type, recovery.check_kind.as_str()),
        (PathType::Max, "recovery")
    );
    assert_eq!(
        (removal.path_type, removal.check_kind.as_str()),
        (PathType::Min, "removal")
    );
    assert_eq!(recovery.path_group.as_deref(), Some("asynchronous"));
    assert!(close(recovery.slack_ns, 9.43) && recovery.status == SlackStatus::Met);
    assert!(close(removal.slack_ns, -0.08) && removal.status == SlackStatus::Violated);
    // The min summary prints arrival first, then the negated required time.
    assert!(close(removal.data_arrival_ns, 0.12) && close(removal.data_required_ns, 0.20));
    assert_eq!(
        names(&recovery.launch_clock_points),
        [
            "clock clk (rise edge)",
            "clock network delay (ideal)",
            "input external delay"
        ]
    );
    assert_eq!(names(&recovery.data_points), ["rst", "r1/RN"]);
    assert_eq!(recovery.data_points[1].edge, Some(EdgeDir::Fall));
    assert_eq!(removal.data_points[1].edge, Some(EdgeDir::Rise));
}

// ---- PrimeTime layout details --------------------------------------------

const WRAPPED: &str = r#"
  Startpoint: in1 (input port clocked by clk)
  Endpoint: out1 (output port clocked by clk)
  Path Group: clk
  Path Type: max

  Point                                  Incr       Path
  --------------------------------------------------------
  clock clk (rise edge)                  0.00       0.00
  clock network delay (ideal)            0.00       0.00
  input external delay                   0.10       0.10 r
  in1 (in)                               0.00       0.10 r
  in1 (net)
  u_core/a_very_long_hierarchical_block_name/u_buffer_stage/A (BUF_X1)
                                         0.02 *     0.12 r
  u_core/a_very_long_hierarchical_block_name/u_buffer_stage/Y (BUF_X1)
                                         0.08 &     0.20 r
  out1 (out)                             0.01       0.21 r
  data arrival time                                 0.21

  clock clk (rise edge)                  2.00       2.00
  clock network delay (ideal)            0.00       2.00
  output external delay                 -0.30       1.70
  data required time                                1.70
  --------------------------------------------------------
  data required time                                1.70
  data arrival time                                -0.21
  --------------------------------------------------------
  slack (MET)                                       1.49
"#;

#[test]
fn wrapped_point_rows_join_only_with_the_numeric_line_below() {
    let [path] = &timing_paths(WRAPPED)[..] else {
        panic!()
    };
    let a_name = "u_core/a_very_long_hierarchical_block_name/u_buffer_stage/A";
    let y_name = "u_core/a_very_long_hierarchical_block_name/u_buffer_stage/Y";
    assert_eq!(
        names(&path.data_points),
        ["in1", "in1", a_name, y_name, "out1"]
    );
    // The bare `(net)` row is followed by a text row: kept alone, without delays.
    let net = &path.data_points[1];
    assert_eq!((net.is_net, net.incr_ns, net.path_ns), (true, None, None));
    let (a, y) = (&path.data_points[2], &path.data_points[3]);
    assert!(
        some_close(a.incr_ns, 0.02) && some_close(a.path_ns, 0.12),
        "`*` mark skipped"
    );
    assert!(
        some_close(y.incr_ns, 0.08) && some_close(y.path_ns, 0.20),
        "`&` mark skipped"
    );
    assert_eq!(
        (a.cell_type.as_deref(), a.edge),
        (Some("BUF_X1"), Some(EdgeDir::Rise))
    );
    assert!(close(path.data_arrival_ns, 0.21) && close(path.slack_ns, 1.49));
    let (cell, net) = path.cell_vs_net_totals().unwrap();
    assert!(close(cell, 0.08) && close(net, 0.03), "{cell} {net}");
}

const OUTPUT_PINS_ONLY: &str = r#"
  Startpoint: r1 (rising edge-triggered flip-flop clocked by clk)
  Endpoint: r2 (rising edge-triggered flip-flop clocked by clk)
  Path Group: clk
  Path Type: max

  Point                                  Incr       Path
  --------------------------------------------------------
  clock clk (rise edge)                  0.00       0.00
  clock network delay (ideal)            0.00       0.00
  r1/CK (DFFR_X1)                        0.00       0.00 r
  r1/Q (DFFR_X1)                         0.30       0.30 f
  u1/Y (INV_X1)                          0.12       0.42 r
  r2/D (DFFR_X1)                         0.03       0.45 r
  data arrival time                                 0.45

  clock clk (rise edge)                  2.00       2.00
  clock network delay (ideal)            0.00       2.00
  r2/CK (DFFR_X1)                                   2.00 r
  library setup time                    -0.10       1.90
  data required time                                1.90
  --------------------------------------------------------
  data required time                                1.90
  data arrival time                                -0.45
  --------------------------------------------------------
  slack (MET)                                       1.45
"#;

#[test]
fn output_only_rows_do_not_split_cell_and_net_delay() {
    let [path] = &timing_paths(OUTPUT_PINS_ONLY)[..] else {
        panic!()
    };
    assert_eq!(names(&path.data_points), ["r1/CK", "r1/Q", "u1/Y", "r2/D"]);
    // u1/Y's 0.12 mixes the r1/Q net and the inverter; the CK -> Q pair alone proves nothing.
    assert_eq!(path.cell_vs_net_totals(), None);
    assert_eq!(path.max_incr_stage().unwrap().1.point, "r1/Q");
}

#[test]
fn truncated_paths_are_dropped_and_a_report_without_paths_is_rejected() {
    let rpt = fs::read_to_string(fixture("alu_timing.rpt")).unwrap();
    // Cut inside Path 1's summary: no slack, so no path at all.
    let cut = &rpt[..rpt.find("slack (VIOLATED)").unwrap()];
    let err = parse_timing(cut, "cut.rpt").unwrap_err().to_string();
    assert_eq!(err, format!("cut.rpt: {NO_PATHS}"));
    // Cut inside Path 2: Path 1 stays, the fragment is not filled in as MET.
    let cut = &rpt[..rpt.find("slack (MET)").unwrap()];
    let paths = timing_paths(cut);
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].startpoint, "u_rf/U_REG_0");
    // A file of another kind.
    let sdc = fs::read_to_string(fixture("alu.sdc")).unwrap();
    let err = parse_timing(&sdc, "alu.sdc").unwrap_err().to_string();
    assert_eq!(err, format!("alu.sdc: {NO_PATHS}"));
    assert!(parse_timing("", "empty.rpt").is_err());
}

#[test]
fn crlf_reports_and_sdc_parse_like_lf() {
    let rpt = fs::read_to_string(fixture("alu_timing.rpt"))
        .unwrap()
        .replace("\r\n", "\n");
    let lf = parse_timing(&rpt, "a").unwrap();
    assert_eq!(parse_timing(&rpt.replace('\n', "\r\n"), "a").unwrap(), lf);
    let sdc = fs::read_to_string(fixture("alu.sdc"))
        .unwrap()
        .replace("\r\n", "\n");
    let lf = parse_sdc(&sdc, "a").unwrap();
    assert_eq!(parse_sdc(&sdc.replace('\n', "\r\n"), "a").unwrap(), lf);
}

// ---- alu.sdc -------------------------------------------------------------

fn port(n: &str) -> SdcTarget {
    SdcTarget::Port(n.into())
}

fn sdc(src: &str) -> SdcConstraints {
    parse_sdc(src, "t.sdc").unwrap()
}

#[test]
fn alu_sdc_fixture_parses_all_six_commands() {
    let sdc = load_sdc(&fixture("alu.sdc")).unwrap();
    assert_eq!(sdc.ignored_commands, 0);
    assert_eq!(
        sdc.clocks,
        [ClockDef {
            name: "clk".into(),
            period_ns: 2.0,
            waveform: Some((0.0, 1.0)),
            targets: vec![port("clk")],
            line: 0,
        }]
    );
    assert_eq!(
        sdc.generated_clocks,
        [GeneratedClockDef {
            name: "clk_div2".into(),
            master_clock: Some("clk".into()),
            source: vec![port("clk")],
            targets: vec![SdcTarget::Pin("u_alu/U7/Y".into())],
            divide_by: Some(2.0),
            multiply_by: None,
            derived_period_ns: Some(4.0),
            line: 0,
        }]
    );
    let io = |kind, delay_ns, is_min, is_max, target: &str| IoDelay {
        kind,
        clock: "clk".into(),
        delay_ns,
        is_min,
        is_max,
        targets: vec![port(target)],
        line: 0,
    };
    assert_eq!(
        sdc.io_delays,
        [
            io(IoDelayKind::Input, 0.20, false, true, "instr[*]"),
            io(IoDelayKind::Input, 0.05, true, false, "instr[*]"),
            io(IoDelayKind::Output, 0.18, false, true, "result_out[*]"),
            io(IoDelayKind::Output, -0.05, true, false, "result_out[*]"),
        ]
    );
    let mcp = |cycles, is_setup, is_hold| TimingException {
        kind: TimingExceptionKind::MulticyclePath {
            cycles,
            is_setup,
            is_hold,
        },
        from: vec![port("instr[23]")],
        through: vec![],
        to: vec![port("result_out[0]")],
        line: 0,
    };
    assert_eq!(
        sdc.exceptions,
        [
            TimingException {
                kind: TimingExceptionKind::FalsePath,
                from: vec![port("instr[0]")],
                through: vec![SdcTarget::Net("reg_we".into())],
                to: vec![
                    SdcTarget::Cell("u_rf/U_REG_0".into()),
                    SdcTarget::Cell("u_rf/U_REG_1".into()),
                ],
                line: 0,
            },
            TimingException {
                kind: TimingExceptionKind::FalsePath,
                from: vec![SdcTarget::Clock("clk".into())],
                through: vec![],
                to: vec![SdcTarget::Clock("clk_div2".into())],
                line: 0,
            },
            mcp(2, true, false),
            mcp(1, false, true),
        ]
    );
    // The S2.0 lookups see the parsed targets.
    assert_eq!(sdc.clocks_for_port("clk").len(), 1);
    assert_eq!(sdc.io_delays_for_port("instr", PortDir::Input).len(), 2);
    assert_eq!(
        sdc.io_delays_for_port("result_out", PortDir::Output).len(),
        2
    );
    assert_eq!(sdc.exceptions_for("u_rf/U_REG_0").len(), 1);
    assert!(sdc.has_clock_overlay());
}

#[test]
fn alu_sdc_objects_exist_in_the_synthesized_netlist() {
    let vg = fs::read_to_string(fixture("alu_syn.vg")).unwrap();
    assert!(vg.contains("module alu_top ( clk, instr, result_out, zero_flag );"));
    assert!(vg.contains("BUF_X1 \\u_alu/U7  ( .A(alu_zero), .Y(zero_flag) );"));
    assert!(vg.contains(".Y(reg_we)"));
    assert!(vg.contains("DFFR_X1 \\u_rf/U_REG_0 ") && vg.contains("DFFR_X1 \\u_rf/U_REG_1 "));
    assert!(
        vg.contains("(instr[0])") && vg.contains("(instr[23])") && vg.contains("(result_out[0])")
    );
}

// ---- SDC commands and tokenizer -----------------------------------------

#[test]
fn six_commands_keep_target_kinds_options_and_signs() {
    let s = sdc(r#"
create_clock -period 10 [get_ports clk_a]
create_clock -name vclk -period 5.0
create_generated_clock -name pll_x2 -source [get_pins pll/CLKIN] -multiply_by 2 [get_pins pll/CLKOUT]
create_generated_clock -name div4 -source clk_a -divide_by 4 [get_pins div/Q]
create_generated_clock -name edges -source [get_ports clk_a] -edges {1 3 5} [get_pins div2/Q]
set_input_delay 1.5 -clock [get_clocks clk_a] [all_inputs]
set_output_delay -clock vclk -0.4 [all_outputs]
set_false_path -from [get_clocks clk_a] -through [get_pins u1/Y] -through [get_nets n2] -to [get_cells r1]
set_false_path -rise_from a -to {b c}
set_multicycle_path -hold 1 -end -to [get_pins r1/D]
set_multicycle_path 3 -from [get_cells r1] -to [get_cells r2]
"#);
    assert_eq!(s.ignored_commands, 0);
    let clk_a = &s.clocks[0];
    assert_eq!(
        (clk_a.name.as_str(), clk_a.period_ns, clk_a.waveform),
        ("clk_a", 10.0, None)
    );
    assert_eq!(clk_a.targets, [port("clk_a")]);
    assert_eq!(
        (s.clocks[1].name.as_str(), s.clocks[1].targets.len()),
        ("vclk", 0)
    );

    let [pll, div, edges] = &s.generated_clocks[..] else {
        panic!()
    };
    assert_eq!(pll.source, [SdcTarget::Pin("pll/CLKIN".into())]);
    assert_eq!(pll.targets, [SdcTarget::Pin("pll/CLKOUT".into())]);
    assert_eq!(
        (pll.multiply_by, pll.derived_period_ns),
        (Some(2.0), None),
        "no static master"
    );
    assert_eq!(div.source, [SdcTarget::Bare("clk_a".into())]);
    assert_eq!(
        (div.master_clock.as_ref(), div.derived_period_ns),
        (None, Some(40.0))
    );
    assert_eq!(
        (edges.divide_by, edges.derived_period_ns),
        (None, None),
        "-edges is not a static factor"
    );

    let [inp, out] = &s.io_delays[..] else {
        panic!()
    };
    assert_eq!(
        (inp.kind, inp.clock.as_str(), inp.delay_ns),
        (IoDelayKind::Input, "clk_a", 1.5)
    );
    assert_eq!((inp.is_min, inp.is_max), (true, true), "neither flag: both");
    assert_eq!(inp.targets, [SdcTarget::AllInputs]);
    assert_eq!(
        (out.kind, out.clock.as_str(), out.delay_ns),
        (IoDelayKind::Output, "vclk", -0.4)
    );
    assert_eq!(out.targets, [SdcTarget::AllOutputs]);
    assert!(inp.targets[0].matches_port("instr", Some(PortDir::Input)));
    assert!(!out.targets[0].matches_port("instr", Some(PortDir::Input)));

    let [fp, fp2, hold, setup] = &s.exceptions[..] else {
        panic!()
    };
    assert_eq!(fp.from, [SdcTarget::Clock("clk_a".into())]);
    assert_eq!(
        fp.through,
        [SdcTarget::Pin("u1/Y".into()), SdcTarget::Net("n2".into())]
    );
    assert_eq!(fp.to, [SdcTarget::Cell("r1".into())]);
    assert_eq!(fp2.from, [SdcTarget::Bare("a".into())]);
    assert_eq!(
        fp2.to,
        [SdcTarget::Bare("b".into()), SdcTarget::Bare("c".into())]
    );
    let mcp = |cycles, is_setup, is_hold| TimingExceptionKind::MulticyclePath {
        cycles,
        is_setup,
        is_hold,
    };
    assert_eq!(hold.kind, mcp(1, false, true));
    assert_eq!(hold.to, [SdcTarget::Pin("r1/D".into())]);
    assert_eq!(
        setup.kind,
        mcp(3, true, false),
        "no -hold: a setup multiplier"
    );
    assert_eq!((setup.from.len(), setup.to.len()), (1, 1));
}

#[test]
fn dynamic_commands_and_their_bodies_are_skipped_once_each() {
    let s = sdc(r#"
set PERIOD 2.0
if {0} {
    create_clock -name ghost -period 1.0 [get_ports clk]
}
foreach p {a b} {
    set_false_path -from [get_ports $p]
}
proc mk {} { create_clock -name ghost2 -period 3 [get_ports x] }
source other.sdc
create_clock -name from_var -period $PERIOD [get_ports clk]
create_clock -name real -period 4 [get_ports clk]; set_units -time ns
"#);
    assert_eq!(
        s.clocks.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["real"]
    );
    assert!(s.exceptions.is_empty());
    // set, if, foreach, proc, source, create_clock with $PERIOD; set_units is read.
    assert_eq!(s.ignored_commands, 6);
    assert_eq!(s.time_unit.as_deref(), Some("ns"));
}

#[test]
fn tokenizer_tracks_quotes_braces_brackets_comments_and_continuations() {
    let s = sdc(r#"
# create_clock -name commented -period 1 [get_ports x]
set_input_delay -clock clk 0.3 [get_ports {instr[0] instr[1]}] ;# trailing comment
create_clock -name "my clk" -period 2 [get_ports "clk"] ; create_clock -name c2 -period 4 [get_ports {c#2;x}]
create_clock -name c3 -period 6 \
    -waveform {0 3} \
    [get_ports c3]
"#);
    assert_eq!(s.ignored_commands, 0);
    assert_eq!(s.io_delays[0].targets, [port("instr[0]"), port("instr[1]")]);
    let clocks: Vec<_> = s
        .clocks
        .iter()
        .map(|c| (c.name.as_str(), c.targets.clone()))
        .collect();
    assert_eq!(
        clocks,
        [
            ("my clk", vec![port("clk")]),
            ("c2", vec![port("c#2;x")]),
            ("c3", vec![port("c3")]),
        ]
    );
    assert_eq!(s.clocks[2].waveform, Some((0.0, 3.0)));
}

#[test]
fn empty_sdc_is_empty_and_unsupported_only_sdc_is_rejected() {
    for src in ["", "\n  \n", "# only a comment\n\n# and another\n"] {
        let s = sdc(src);
        assert!(s.is_empty() && !s.has_clock_overlay(), "{src:?}");
        assert_eq!(s.ignored_commands, 0);
    }
    for src in [
        "set_units -time ns\ncurrent_design alu_top\n",
        "if {0} {\n  create_clock -name clk -period 1 [get_ports clk]\n}\n",
    ] {
        let err = parse_sdc(src, "u.sdc").unwrap_err().to_string();
        assert_eq!(err, "u.sdc: no supported SDC constraints found");
    }
    // Supported plus dynamic: constraints kept, the rest counted.
    let s = sdc("set x 1\ncreate_clock -period 2 [get_ports clk]\n");
    assert_eq!((s.clocks.len(), s.ignored_commands), (1, 1));
}
