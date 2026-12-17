//! Phase J T1: source lines and paths of every parser, time units read once
//! into ns, `TimingAudit`, SPEF `*RES` presence, and the SAIF duty,
//! `report_power` total, LEF `SIZE` and die-area fixes.

use std::io::{BufReader, Cursor};
use std::mem::size_of;
use std::path::{Path, PathBuf};

use sililand::phys::{
    NetParasitics, PdkPreset, PdkStack, SpefSummary, chip_aabb_to_world, die_area_bounds_with_kind,
    load_spef, parse_def_with_stack, parse_lef_str, parse_spef,
};
use sililand::power::{load_report_power, load_saif, parse_report_power, parse_saif};
use sililand::scene::Aabb;
use sililand::sta::timing::{
    AnomalyKind, ParseAnomaly, PortTag, TimingAudit, load_timing_with_audit,
    parse_timing_with_audit, time_unit_scale_ns,
};
use sililand::sta::{
    ClockDomainSkew, EdgeDir, IoDelay, SdfIoPath, SlackStatus, TimingPoint, TimingReport, load_sdc,
    load_sdf, load_timing, parse_sdc, parse_sdf, parse_timing,
};

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-12 + 1e-9 * b.abs()
}

/// A scratch directory, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("sililand_trust_p0_{}_{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
fn line_fields_sit_in_padding() {
    assert_eq!(size_of::<NetParasitics>(), 56);
    assert_eq!(size_of::<TimingPoint>(), 88);
    assert_eq!(size_of::<IoDelay>(), 64);
    assert_eq!(size_of::<SdfIoPath>(), 176);
    assert_eq!(size_of::<ClockDomainSkew>(), 96);
}

// ---- SPEF ------------------------------------------------------------------

const HEAD: &str = "*SPEF \"IEEE 1481-1998\"\n*DESIGN \"t\"\n*DIVIDER /\n*DELIMITER :\n\
                    *BUS_DELIMITER [ ]\n*C_UNIT 1 FF\n*R_UNIT 1 OHM\n";

fn spef(text: &str, capacity: usize) -> SpefSummary {
    parse_spef(BufReader::with_capacity(
        capacity,
        Cursor::new(text.as_bytes()),
    ))
    .unwrap()
}

/// `*D_NET name cap`, with a `*RES` record of `res` ohms when given.
fn d_net(name: &str, cap: f64, res: Option<u32>) -> String {
    match res {
        Some(r) => format!("*D_NET {name} {cap}\n*RES\n1 {name}:1 {name}:2 {r}\n*END\n"),
        None => format!("*D_NET {name} {cap}\n*END\n"),
    }
}

#[test]
fn spef_res_bits_follow_their_nets_through_the_sort() {
    // 72 nets over two bitset words: tied caps, explicit 0 Ω records, and
    // one name defined with and without `*RES`.
    let mut nets: Vec<String> = (0..70)
        .map(|i| {
            let cap = f64::from(i % 5) + 1.0;
            match i % 3 {
                0 => d_net(&format!("n{i:02}"), cap, None),
                _ => d_net(&format!("r{i:02}"), cap, Some(i % 4)),
            }
        })
        .collect();
    nets.push(d_net("dup", 2.5, Some(1)));
    nets.push(d_net("dup", 3.5, None));
    let forward = HEAD.to_owned() + &nets.concat();
    nets.reverse();
    let reversed = HEAD.to_owned() + &nets.concat();

    let s = spef(&forward, 8192);
    assert_eq!(s.nets.len(), 72);
    for (k, net) in s.nets.iter().enumerate() {
        let want =
            net.net_name.starts_with('r') || (net.net_name == "dup" && net.total_cap_ff == 2.5);
        assert_eq!(s.net_has_res(k), want, "{k}: {net:?}");
    }
    assert!(!s.net_has_res(72) && !s.net_has_res(1000));
    // Reversed input sorts, and moves its bits, to the same summary.
    for capacity in [64, 8192] {
        assert_eq!(spef(&reversed, capacity), s, "{capacity}");
        assert_eq!(spef(&forward, capacity), s, "{capacity}");
    }

    // Lookups hand back the index; equal names find the worst one.
    for net in &s.nets {
        let i = s.lookup_index(&net.net_name).unwrap();
        assert_eq!(s.lookup(&net.net_name), Some(&s.nets[i]));
    }
    let dup = s.lookup_index("dup").unwrap();
    assert_eq!((s.nets[dup].total_cap_ff, s.net_has_res(dup)), (2.5, true));
    assert_eq!(s.lookup_index("missing"), None);

    // `from_nets` counts every net as having its resistance.
    let ranked = SpefSummary::from_nets("t", '/', ('[', ']'), s.nets.clone());
    assert!((0..72).all(|k| ranked.net_has_res(k)));
    assert!(!ranked.net_has_res(72));
    assert_eq!(
        (ranked.defaulted_units(), ranked.used_triplet_typ()),
        ((false, false), false)
    );
    assert_ne!(ranked, s);
}

#[test]
fn spef_res_bit_needs_a_record_even_a_zero_one() {
    let text = HEAD.to_owned()
        + "*D_NET zero_fast 1\n*RES\n1 a b 0\n*END\n"
        + "*D_NET zero_multi 2\n*RES\n1 a b\n 0\n*END\n"
        + "*D_NET res_multi 3\n*RES\n1 a b\n 2\n*END\n"
        + "*D_NET empty 4\n*RES\n*END\n"
        + "*D_NET blank 5\n*RES\n\n*END\n"
        + "*D_NET missing 6\n*CAP\n1 a 6\n*END\n";
    let nets = [
        ("zero_fast", true),
        ("zero_multi", true),
        ("res_multi", true),
        ("empty", false),
        ("blank", false),
        ("missing", false),
    ];
    for capacity in [64, 8192] {
        let s = spef(&text, capacity);
        for (name, has_res) in nets {
            let i = s.lookup_index(name).unwrap();
            assert_eq!(s.net_has_res(i), has_res, "{name} at {capacity}");
            let d_net = format!("*D_NET {name} ");
            let line = text.lines().position(|l| l.starts_with(&d_net)).unwrap() + 1;
            assert_eq!(s.nets[i].line as usize, line, "{name}");
        }
        assert_eq!(s.lookup("zero_multi").unwrap().total_res_ohm, 0.0);
    }
    // Only the bit tells an explicit 0 Ω from no record.
    let zero = spef(
        &(HEAD.to_owned() + "*D_NET a 1\n*RES\n1 a b 0\n*END\n"),
        8192,
    );
    let none = spef(&(HEAD.to_owned() + "*D_NET a 1\n*END\n"), 8192);
    assert_eq!(zero.nets, none.nets);
    assert_ne!(zero, none);
}

#[test]
fn spef_tells_defaulted_units_and_triplets() {
    let bare =
        "*SPEF \"IEEE 1481-1998\"\n*DESIGN \"t\"\n*DIVIDER /\n*DELIMITER :\n*BUS_DELIMITER [ ]\n";
    let body = "*D_NET a 1\n*RES\n1 a b 2\n*END\n";
    let units = |head: &str| spef(&(bare.to_owned() + head + body), 8192).defaulted_units();
    assert_eq!(units(""), (true, true));
    assert_eq!(units("*C_UNIT 1 PF\n"), (false, true));
    assert_eq!(units("*R_UNIT 1 KOHM\n"), (true, false));
    let s = spef(&(HEAD.to_owned() + body), 8192);
    assert_eq!(
        (s.defaulted_units(), s.used_triplet_typ()),
        ((false, false), false)
    );
    // An explicit `1 FF` / `1 OHM` gives the same values, not the same summary.
    let defaulted = spef(&(bare.to_owned() + body), 8192);
    assert_eq!(defaulted.nets, s.nets);
    assert_ne!(defaulted, s);
    for triplet in [
        "*D_NET a 0.5:1:1.5\n*RES\n1 a b 2\n*END\n",
        "*D_NET a 1\n*RES\n1 a b 1:2:3\n*END\n",
    ] {
        let t = spef(&(HEAD.to_owned() + triplet), 8192);
        assert!(t.used_triplet_typ(), "{triplet}");
        assert_eq!(t.nets, s.nets, "the typ value is read");
    }
}

#[test]
fn load_spef_keeps_its_file_on_both_read_paths() {
    let dir = TempDir::new("spef");
    let small = HEAD.to_owned() + &d_net("a", 1.0, Some(2)) + &d_net("b", 2.0, None);
    // Past 1 MiB `load_spef` reads in a pipeline.
    let mut big = HEAD.to_owned();
    for i in 0u32.. {
        if big.len() > 1 << 20 {
            break;
        }
        let name = format!("{}{i}", if i % 3 == 0 { 'n' } else { 'r' });
        big += &d_net(&name, f64::from(i % 7), (i % 3 != 0).then_some(i % 5));
    }
    for (name, text) in [("small.spef", &small), ("big.spef", &big)] {
        let path = dir.write(name, text);
        let loaded = load_spef(&path).unwrap();
        assert_eq!(loaded.source_path(), Some(path.as_path()), "{name}");
        let parsed = spef(text, 8192);
        assert_eq!(parsed.source_path(), None);
        assert_eq!(loaded, parsed, "{name}");
        for (k, net) in loaded.nets.iter().enumerate() {
            let want = net.net_name.starts_with('r') || net.net_name == "a";
            assert_eq!(loaded.net_has_res(k), want, "{name} {k}");
        }
    }
}

// ---- timing reports ----------------------------------------------------------

const ENDPOINT: &str = "  Endpoint: b (rising edge-triggered flip-flop clocked by clk)\n";

/// One PrimeTime row: the point, then `Incr` and `Path` right-aligned under their labels.
fn row(point: &str, incr: &str, path: &str, mark: &str) -> String {
    format!("  {point:<40}{incr:>8}{path:>11} {mark}")
        .trim_end()
        .to_owned()
        + "\n"
}

fn pt_head(start: &str) -> String {
    format!(
        "  Startpoint: {start} (rising edge-triggered flip-flop clocked by clk)\n{ENDPOINT}\
         \x20 Path Group: clk\n  Path Type: max\n\n  {:<40}{:>8}{:>11}\n  {}\n",
        "Point",
        "Incr",
        "Path",
        "-".repeat(59)
    )
}

fn data() -> String {
    row("a/Q (DFF)", "0.30", "0.30", "f") + &row("b/D (DFF)", "0.20", "0.50", "f")
}

/// A PrimeTime setup path `a -> b` through the `data` rows (lines 11 on),
/// ending in the `slack` row.
fn pt_setup(data: &str, slack: &str, value: &str) -> String {
    let dash = format!("  {}\n", "-".repeat(59));
    pt_head("a")
        + &row("clock clk (rise edge)", "0.00", "0.00", "")
        + &row("clock network delay (ideal)", "0.00", "0.00", "")
        + &row("a/CK (DFF)", "0.00", "0.00", "r")
        + data
        + &row("data arrival time", "", "0.50", "")
        + "\n"
        + &row("clock clk (rise edge)", "2.00", "2.00", "")
        + &row("clock network delay (ideal)", "0.00", "2.00", "")
        + &row("b/CK (DFF)", "", "2.00", "r")
        + &row("library setup time", "-0.10", "1.90", "")
        + &row("data required time", "", "1.90", "")
        + &dash
        + &row("data required time", "", "1.90", "")
        + &row("data arrival time", "", "-0.50", "")
        + &dash
        + &row(slack, "", value, "")
        + "\n"
}

/// One OpenSTA row: `Delay` and `Time` right-aligned, then the description.
fn sta(delay: &str, time: &str, edge: &str, desc: &str) -> String {
    format!("{delay:>8}{time:>9} {edge:1} {desc}\n")
}

fn sta_head(columns: &str) -> String {
    format!(
        "Startpoint: a (rising edge-triggered flip-flop clocked by clk)\n\
         Endpoint: b (rising edge-triggered flip-flop clocked by clk)\n\
         Path Group: clk\nPath Type: max\n\n{columns}\n{}\n",
        "-".repeat(48)
    )
}

/// The OpenSTA form of [`pt_setup`] with a `MET` slack.
fn sta_setup(data: &str) -> String {
    let dash = format!("{}\n", "-".repeat(48));
    sta_head(&format!("{:>8}{:>9}   Description", "Delay", "Time"))
        + &sta("0.00", "0.00", "", "clock clk (rise edge)")
        + &sta("0.00", "0.00", "", "clock network delay (ideal)")
        + &sta("0.00", "0.00", "^", "a/CK (DFF)")
        + data
        + &sta("", "0.50", "", "data arrival time")
        + "\n"
        + &sta("2.00", "2.00", "", "clock clk (rise edge)")
        + &sta("", "2.00", "^", "b/CK (DFF)")
        + &sta("-0.10", "1.90", "", "library setup time")
        + &sta("", "1.90", "", "data required time")
        + &dash
        + &sta("", "1.90", "", "data required time")
        + &sta("", "-0.50", "", "data arrival time")
        + &dash
        + &sta("", "1.40", "", "slack (MET)")
}

fn audited(src: &str) -> (TimingReport, TimingAudit) {
    let (report, cts, audit) = parse_timing_with_audit(src, "t.rpt").unwrap();
    assert_eq!(audit.paths.len(), report.paths.len());
    assert_eq!(cts.path_skews.len(), report.paths.len());
    assert_eq!(report, parse_timing(src, "t.rpt").unwrap());
    (report, audit)
}

#[test]
fn banner_time_units_scale_every_value_to_ns() {
    for (banner, ns) in [
        ("Time_unit : 1ps", 1e-3),
        ("Time Units: 10ps", 1e-2),
        ("Time_units = 1 ns", 1.0),
        ("Time unit : 1us", 1e3),
    ] {
        let rpt = pt_setup(&data(), "slack (MET)", "1.40");
        let (r, a) = audited(&format!(
            "Report : timing\nDesign : alu_top\n{banner}\n\n{rpt}"
        ));
        assert_eq!(r.design.as_deref(), Some("alu_top"));
        let unit = banner.split([':', '=']).nth(1).map(str::trim);
        assert_eq!(r.time_unit.as_deref(), unit);
        assert!(a.anomalies.is_empty(), "{banner}: {:?}", a.anomalies);
        let (p, pa) = (&r.paths[0], &a.paths[0]);
        let values = [p.data_arrival_ns, p.data_required_ns, p.slack_ns];
        let values = values.into_iter().chain(p.data_points[1].incr_ns);
        for (got, want) in values.zip([0.5, 1.9, 1.4, 0.3]) {
            assert!(close(got, want * ns), "{banner}: {got} for {want}");
        }
        // One unit of the last printed decimal, in ns.
        let point = &pa.data_points[1];
        let quanta = [
            pa.arrival_q_ns,
            pa.required_q_ns,
            pa.slack_q_ns,
            point.incr_q_ns,
            point.path_q_ns,
        ];
        for q in quanta {
            assert!(close(q.unwrap(), 0.01 * ns), "{banner}: {q:?}");
        }
    }
    let (r, a) = audited(&pt_setup(&data(), "slack (MET)", "1.40"));
    assert_eq!((r.design, r.time_unit), (None, None));
    assert!(a.anomalies.is_empty());

    // The quantum follows the digits as printed, exponent included.
    let data = row("a/Q (DFF)", "0.3", "3.00e-1", "f") + &row("b/D (DFF)", "0.20", "0.50", "f");
    let (r, a) = audited(&pt_setup(&data, "slack (MET)", "1.40"));
    assert_eq!(r.paths[0].data_points[1].path_ns, Some(0.3));
    let point = &a.paths[0].data_points[1];
    assert!(close(point.incr_q_ns.unwrap(), 0.1) && close(point.path_q_ns.unwrap(), 1e-3));
}

#[test]
fn an_unknown_time_unit_is_kept_unscaled_and_flagged() {
    let rpt = format!(
        "Time_unit : furlong\n{}",
        pt_setup(&data(), "slack (MET)", "1.40")
    );
    let (r, a) = audited(&rpt);
    assert_eq!(r.time_unit.as_deref(), Some("furlong"));
    assert_eq!(r.paths[0].slack_ns, 1.4);
    let flag = ParseAnomaly {
        line: 1,
        source_block_index: None,
        kind: AnomalyKind::UnknownTimeUnit,
    };
    assert_eq!(a.anomalies, [flag]);

    assert_eq!(time_unit_scale_ns("ns"), Some(1.0));
    assert_eq!(time_unit_scale_ns(" 1PS "), Some(1e-3));
    assert_eq!(time_unit_scale_ns("10 ps"), Some(10.0 * 1e-3));
    assert_eq!(time_unit_scale_ns("100fs"), Some(100.0 * 1e-6));
    assert_eq!(time_unit_scale_ns("1ms"), Some(1e6));
    assert_eq!(time_unit_scale_ns("s"), Some(1e9));
    for bad in ["", "furlong", "0ps", "-1ns", "inf ns", "NaN ps", "1 ns!"] {
        assert_eq!(time_unit_scale_ns(bad), None, "{bad:?}");
    }
}

#[test]
fn two_word_columns_never_take_a_blank_delay_or_time() {
    let row = |delta: &str, delay: &str, time: &str, arrival: &str, edge: &str, desc: &str| {
        format!("{delta:>11}{delay:>10}{time:>10}{arrival:>14} {edge:1} {desc}\n")
    };
    let columns = format!(
        "{:>11}{:>10}{:>10}{:>14}   Description",
        "Delta Delay", "Delay", "Time", "Arrival Time"
    );
    let src = sta_head(&columns)
        + &row("", "0.00", "0.00", "", "", "clock clk (rise edge)")
        + &row("", "0.00", "0.00", "", "^", "a/CK (DFF)")
        + &row("0.05", "", "0.30", "0.30", "v", "a/Q (DFF)")
        + &row("", "0.20", "", "0.50", "v", "b/D (DFF)")
        + &row("", "", "0.50", "", "", "data arrival time")
        + &row("", "", "1.90", "", "", "data required time")
        + &row("", "", "1.40", "", "", "slack (MET)");
    let (r, a) = audited(&src);
    assert!(a.anomalies.is_empty(), "{:?}", a.anomalies);
    let p = &r.paths[0];
    let points: Vec<_> = (p.data_points.iter())
        .map(|t| (t.point.as_str(), t.incr_ns, t.path_ns))
        .collect();
    assert_eq!(
        points,
        [
            ("a/CK", Some(0.0), Some(0.0)),
            ("a/Q", None, Some(0.3)),
            ("b/D", Some(0.2), None),
        ]
    );
    assert_eq!((p.data_arrival_ns, p.slack_ns), (0.5, 1.4));
}

#[test]
fn wrapped_points_keep_their_first_line_and_value_line() {
    // PrimeTime: the name, its `(CELL)`, then its numbers.
    let long = "u_core/u_long_hierarchy_name/u_level/Q_reg/Q";
    let data = format!("  {long}\n      (DFFR_X1_WITH_A_LONG_CELL_NAME)\n")
        + &row("", "0.30", "0.30", "f")
        + &row("n1 (net)", "", "", "")
        + &row("b/D (DFF)", "0.20", "0.50", "f");
    let (r, a) = audited(&pt_setup(&data, "slack (MET)", "1.40"));
    assert!(a.anomalies.is_empty(), "{:?}", a.anomalies);
    let (p, pa) = (&r.paths[0], &a.paths[0]);
    let launch: Vec<_> = p
        .launch_clock_points
        .iter()
        .map(|t| t.point.as_str())
        .collect();
    assert_eq!(
        launch,
        ["clock clk (rise edge)", "clock network delay (ideal)"]
    );
    let points: Vec<_> = (p.data_points.iter().zip(&pa.data_points))
        .map(|(t, x)| {
            (
                t.point.as_str(),
                t.cell_type.as_deref(),
                t.line,
                x.value_line,
            )
        })
        .collect();
    assert_eq!(
        points,
        [
            ("a/CK", Some("DFF"), 10, 10),
            (long, Some("DFFR_X1_WITH_A_LONG_CELL_NAME"), 11, 13),
            ("n1", None, 14, 14),
            ("b/D", Some("DFF"), 15, 15),
        ]
    );
    let q = &p.data_points[1];
    assert_eq!(
        (q.incr_ns, q.path_ns, q.edge),
        (Some(0.3), Some(0.3), Some(EdgeDir::Fall))
    );
    // A `(net)` row without numbers stays a point.
    assert!(p.data_points[2].is_net && p.data_points[2].incr_ns.is_none());

    // OpenSTA: the numbers, then the rest of the description below them.
    let data = sta("0.30", "0.30", "v", "u_core/u_long_hierarchy_name/Q_reg/")
        + "                   Q (DFFR_X1)\n"
        + &sta("0.10", "0.40", "v", "u_core/u_other/Z")
        + "                   (BUF_X1)\n"
        + &sta("0.10", "0.50", "v", "b/D (DFF)");
    let (r, a) = audited(&sta_setup(&data));
    assert!(a.anomalies.is_empty(), "{:?}", a.anomalies);
    let (p, pa) = (&r.paths[0], &a.paths[0]);
    let points: Vec<_> = (p.data_points.iter().zip(&pa.data_points))
        .map(|(t, x)| {
            (
                t.point.as_str(),
                t.cell_type.as_deref(),
                t.line,
                x.value_line,
            )
        })
        .collect();
    assert_eq!(
        points,
        [
            ("a/CK", Some("DFF"), 10, 10),
            (
                "u_core/u_long_hierarchy_name/Q_reg/Q",
                Some("DFFR_X1"),
                11,
                11
            ),
            ("u_core/u_other/Z", Some("BUF_X1"), 13, 13),
            ("b/D", Some("DFF"), 15, 15),
        ]
    );
    assert!(
        p.data_points
            .iter()
            .skip(1)
            .all(|t| t.edge == Some(EdgeDir::Fall))
    );
}

#[test]
fn trailing_marks_leave_the_cell_type_and_become_delay_markers() {
    let data = row("din (in)", "0.00", "0.00", "r")
        + &format!("  {:<40}{:>8} *{:>9} r\n", "u1/Z (BUF) <-", "0.10", "0.10")
        + &row("u2/Z (BUF) H", "0.10&", "0.20", "r")
        + &row("u3/Z (BUF) (opt) &", "0.10", "0.30", "r")
        + &row("u4/Z (BUF)", "0.10*", "0.40", "r")
        + &row("u5/Z (BUF) *&", "0.10", "0.50", "r")
        + &row("dout (out)", "0.00", "0.50", "r")
        + &row("pad (inout)", "0.00", "0.50", "r")
        + &row("b/D (DFF)", "0.00", "0.50", "r");
    let (r, a) = audited(&pt_setup(&data, "slack (MET)", "1.40"));
    assert!(a.anomalies.is_empty(), "{:?}", a.anomalies);
    let (p, pa) = (&r.paths[0], &a.paths[0]);
    let points: Vec<_> = (p.data_points.iter().zip(&pa.data_points))
        .map(|(t, x)| {
            let m = x.markers;
            (
                t.point.as_str(),
                t.cell_type.as_deref(),
                x.port_dir,
                m.sdf_star,
                m.rc_amp,
            )
        })
        .collect();
    assert_eq!(
        points,
        [
            ("a/CK", Some("DFF"), None, false, false),
            ("din", None, Some(PortTag::In), false, false),
            ("u1/Z", Some("BUF"), None, true, false),
            ("u2/Z", Some("BUF"), None, false, true),
            ("u3/Z", Some("BUF"), None, false, true),
            ("u4/Z", Some("BUF"), None, true, false),
            ("u5/Z", Some("BUF"), None, true, true),
            ("dout", None, Some(PortTag::Out), false, false),
            ("pad", None, Some(PortTag::InOut), false, false),
            ("b/D", Some("DFF"), None, false, false),
        ]
    );
    assert!(
        p.data_points[2..7]
            .iter()
            .all(|t| t.incr_ns == Some(0.1) && !t.is_net)
    );
}

#[test]
fn slack_labels_match_in_any_case_and_others_follow_the_sign() {
    use AnomalyKind::{SlackSignMismatch, UnknownSlackLabel};
    use SlackStatus::{Met, Violated};
    let cases = [
        (
            "slack (UNTESTED)",
            "-0.05",
            Violated,
            Some("UNTESTED"),
            Some(UnknownSlackLabel),
        ),
        (
            "slack (untested)",
            "0.05",
            Met,
            Some("untested"),
            Some(UnknownSlackLabel),
        ),
        ("slack (violated)", "-0.05", Violated, None, None),
        ("slack (Met)", "0.05", Met, None, None),
        (
            "slack (VIOLATED: increase significant digits)",
            "-0.00",
            Violated,
            None,
            None,
        ),
        ("slack (MET)", "-0.05", Met, None, Some(SlackSignMismatch)),
        (
            "slack (VIOLATED)",
            "0.05",
            Violated,
            None,
            Some(SlackSignMismatch),
        ),
        ("slack (VIOLATED)", "0.00", Violated, None, None),
    ];
    for (label, value, status, raw, kind) in cases {
        let (r, a) = audited(&pt_setup(&data(), label, value));
        let p = &r.paths[0];
        assert_eq!(p.status, status, "{label} {value}");
        assert_eq!(a.paths[0].raw_slack_label.as_deref(), raw, "{label}");
        assert_eq!(p.slack_line, 24);
        let flags: Vec<_> = (kind.into_iter())
            .map(|kind| ParseAnomaly {
                line: 24,
                source_block_index: Some(0),
                kind,
            })
            .collect();
        assert_eq!(a.anomalies, flags, "{label} {value}");
    }
}

#[test]
fn dropped_blocks_count_toward_the_source_block_index() {
    use AnomalyKind::{DroppedBlock, MissingEndpoint, SplitFallback};
    let truncated = pt_head("x")
        + &row("x/CK (DFF)", "0.00", "0.00", "r")
        + &row("data arrival time", "", "0.10", "")
        + "\n";
    let full = pt_setup(&data(), "slack (MET)", "1.40");
    let unnamed = (full.replace(ENDPOINT, "")).replace("Startpoint: a", "Startpoint: zz");
    let (r, a) = audited(&(truncated.clone() + &full + &truncated + &unnamed));
    let indices: Vec<_> = r.paths.iter().map(|p| p.index).collect();
    assert_eq!(indices, [0, 1]);
    let blocks: Vec<_> = a.paths.iter().map(|p| p.source_block_index).collect();
    assert_eq!(blocks, [1, 3]);
    let (t, f) = (
        truncated.lines().count() as u32,
        full.lines().count() as u32,
    );
    let flag = |line, block, kind| ParseAnomaly {
        line,
        source_block_index: Some(block),
        kind,
    };
    assert_eq!(
        a.anomalies,
        [
            flag(1, 0, DroppedBlock),
            flag(t + f + 1, 2, DroppedBlock),
            flag(2 * t + f + 1, 3, MissingEndpoint),
            flag(2 * t + f + 1, 3, SplitFallback),
        ]
    );
    assert_eq!(r.paths[1].line, 2 * t + f + 1);
    // No row names the startpoint: every row is data path.
    assert!(r.paths[1].launch_clock_points.is_empty());
    assert_eq!(r.paths[1].data_points.len(), 5);
}

#[test]
fn capture_rows_repeats_and_the_check_come_with_the_path() {
    let rpt = pt_setup(&data(), "slack (MET)", "1.40");
    let (r, a) = audited(&rpt);
    let (p, pa) = (&r.paths[0], &a.paths[0]);
    let capture: Vec<_> = (pa.capture_clock_points.iter())
        .map(|t| (t.point.as_str(), t.incr_ns, t.path_ns, t.line))
        .collect();
    assert_eq!(
        capture,
        [
            ("clock clk (rise edge)", Some(2.0), Some(2.0), 15),
            ("clock network delay (ideal)", Some(0.0), Some(2.0), 16),
            ("b/CK", None, Some(2.0), 17),
            ("library setup time", Some(-0.1), Some(1.9), 18),
        ]
    );
    assert_eq!(pa.capture_points.len(), 4);
    assert_eq!(pa.launch_points.len(), p.launch_clock_points.len());
    assert_eq!(pa.data_points.len(), p.data_points.len());
    assert_eq!(
        (p.check_kind.as_str(), pa.explicit_check_kind),
        ("setup", true)
    );
    assert_eq!(
        (p.line, p.arrival_line, p.required_line, p.slack_line),
        (1, 13, 19, 24)
    );
    let (required, q) = pa.repeat_required_ns.unwrap();
    assert!(close(required, 1.9) && close(q, 0.01));
    let (arrival, q) = pa.repeat_arrival_ns.unwrap();
    assert!(close(arrival, -0.5) && close(q, 0.01));

    // Without a `library` row the check follows the path type.
    let plain = rpt.replace(&row("library setup time", "-0.10", "1.90", ""), "");
    let (r, a) = audited(&plain);
    assert_eq!(
        (
            r.paths[0].check_kind.as_str(),
            a.paths[0].explicit_check_kind
        ),
        ("setup", false)
    );
    assert_eq!(a.paths[0].capture_clock_points.len(), 3);
}

#[test]
fn shipped_reports_parse_without_anomalies() {
    for name in ["alu_timing.rpt", "alu_cts_timing.rpt"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/synopsys")
            .join(name);
        let (report, _, audit) = load_timing_with_audit(&path).unwrap();
        assert_eq!(audit.paths.len(), report.paths.len());
        assert!(audit.anomalies.is_empty(), "{name}: {:?}", audit.anomalies);
        assert!(
            report
                .paths
                .iter()
                .all(|p| p.line > 0 && p.slack_line > p.required_line)
        );
    }
}

#[test]
fn timing_equality_ignores_lines_and_source_paths() {
    let one = pt_setup(&data(), "slack (MET)", "1.40");
    let base = parse_timing(&one, "t.rpt").unwrap();
    let shifted = parse_timing(&format!("\n\n\n{one}"), "t.rpt").unwrap();
    assert_eq!(shifted, base);
    assert_eq!(shifted.paths[0].line, base.paths[0].line + 3);
    let first_point = |r: &TimingReport| r.paths[0].data_points[0].line;
    assert_eq!(first_point(&shifted), first_point(&base) + 3);

    // The same path twice: equal but for its index and lines.
    let twice = parse_timing(&format!("{one}{one}"), "t.rpt").unwrap();
    let (first, mut second) = (&twice.paths[0], twice.paths[1].clone());
    assert_eq!(second.slack_line, first.slack_line + 25);
    assert_ne!(&second, first);
    second.index = 0;
    assert_eq!(&second, first);

    // The banner still counts.
    let ns = parse_timing(&format!("Time_unit : 1ns\n{one}"), "t.rpt").unwrap();
    assert_eq!(ns.paths, base.paths);
    assert_ne!(ns, base);
}

// ---- SDC / SDF ---------------------------------------------------------------

#[test]
fn sdc_set_units_scales_later_times_and_commands_keep_their_line() {
    let src = "\
create_clock -name c0 -period 2 [get_ports clk]
set_units -time ps -capacitance pF
create_clock -name c1 -period 500 \\
    -waveform {0 250} [get_ports clk2]

set_input_delay -clock c1 100 [get_ports a]; set_false_path -from [get_ports a]
create_generated_clock -name g -source [get_ports clk2] -divide_by 2 [get_pins u/Q]
";
    let s = parse_sdc(src, "t.sdc").unwrap();
    assert_eq!(
        (s.time_unit.as_deref(), s.ignored_commands),
        (Some("ps"), 0)
    );
    let c0 = &s.clocks[0];
    assert_eq!(
        (c0.name.as_str(), c0.period_ns, c0.waveform, c0.line),
        ("c0", 2.0, None, 1)
    );
    let c1 = &s.clocks[1];
    let (rise, fall) = c1.waveform.unwrap();
    assert!(close(c1.period_ns, 0.5) && close(rise, 0.0) && close(fall, 0.25));
    assert_eq!(c1.line, 3);
    assert!(close(s.io_delays[0].delay_ns, 0.1));
    assert_eq!((s.io_delays[0].line, s.exceptions[0].line), (6, 6));
    assert_eq!(s.generated_clocks[0].line, 7);

    // A unit alone constrains nothing.
    for unit_only in [
        "set_units -time ps\n",
        "set_units -time ps\nset_units -capacitance pF\n",
    ] {
        let err = parse_sdc(unit_only, "u.sdc").unwrap_err().to_string();
        assert_eq!(err, "u.sdc: no supported SDC constraints found");
    }
    // An unknown time unit is not read, and later times stay in ns.
    let s = parse_sdc(
        "set_units -time furlong\ncreate_clock -period 2 [get_ports clk]\n",
        "t.sdc",
    )
    .unwrap();
    assert_eq!(
        (s.time_unit, s.ignored_commands, s.clocks[0].period_ns),
        (None, 1, 2.0)
    );
}

const SDF: &str = r#"(DELAYFILE
  (SDFVERSION "3.0")
  (TIMESCALE 1ns)
  (CELL (CELLTYPE "AND2") (INSTANCE u1)
    (DELAY (ABSOLUTE
      (IOPATH A Y (0.1) (0.2))
      (COND
        A_high
        (IOPATH
          B Y (0.3) (0.4)))
      (COND B_high (IOPATH A Y (0.5)))
    ))
  )
)
"#;

#[test]
fn sdf_iopaths_keep_their_own_opening_line() {
    let sdf = parse_sdf(SDF, "t.sdf").unwrap();
    let arcs: Vec<_> = (sdf.cells[0].iopaths.iter())
        .map(|a| (a.from_pin.as_str(), a.cond.as_deref(), a.line))
        .collect();
    assert_eq!(
        arcs,
        [
            ("A", None, 6),
            ("B", Some("A_high"), 9),
            ("A", Some("B_high"), 11)
        ]
    );
}

// ---- SAIF / report_power -------------------------------------------------------

#[test]
fn saif_duty_needs_t0_and_t1_and_a_positive_sum() {
    let map = parse_saif(
        "(SAIFILE (SAIFVERSION \"2.0\") (INSTANCE t (NET \
         (only_t1 (T1 3) (TC 4) (IG 1)) (zero_t0 (T0 0) (T1 5)) \
         (tz (T0 2) (T1 3) (TZ 5)) (empty (T0 0) (T1 0) (TX 0) (TC 2)))))",
        "t.saif",
    )
    .unwrap();
    let duty = |net: &str| map.net_duty.get(format!("t/{net}").as_str()).copied();
    assert_eq!(duty("only_t1"), None);
    assert_eq!(map.net_toggles.get("t/only_t1"), Some(&4));
    assert_eq!(map.net_ig.get("t/only_t1"), Some(&1));
    assert_eq!(duty("zero_t0"), Some(1.0));
    // TZ is not part of the denominator.
    assert_eq!(duty("tz"), Some(0.6));
    assert_eq!(duty("empty"), None);
    assert_eq!(map.net_toggles.get("t/empty"), Some(&2));
}

const HIER_POWER: &str = "\
    Dynamic Power Units = 1mW
    Leakage Power Units = 1nW

                                Int       Switch    Leak      Total
Hierarchy                       Power     Power     Power     Power (uW)   %
--------------------------------------------------------------------------------
top                             3.0       1.0       40.0      4000.04    100.0
  u_p                           1.0       N/A       10.0      N/A         30.0
    u_q                         0.5       0.5       2.0       N/A         20.0
  u_r                           1.0       1.0       1.0       2001.0      10.0
";

#[test]
fn report_power_sums_only_complete_rows_and_marks_derived_totals() {
    let map = parse_report_power(HIER_POWER, "t.rpt").unwrap();
    let w = |k: &str| map.cell_power_w.get(k).copied();
    // An N/A part leaves no total, and its child keeps its whole path.
    assert_eq!(w("u_p"), None);
    assert!(
        close(w("u_p/u_q").unwrap(), 1e-3 + 2e-9),
        "{:?}",
        map.cell_power_w
    );
    assert!(close(w("u_r").unwrap(), 2.001e-3));
    assert_eq!(map.cell_power_w.len(), 2);
    assert!(map.derived_cell_totals);
    let reported = HIER_POWER.replace("2.0       N/A ", "2.0       1000.002");
    let map = parse_report_power(&reported, "t.rpt").unwrap();
    assert!(close(map.cell_power_w["u_p/u_q"], 1.000002e-3));
    assert!(!map.derived_cell_totals);

    // The design total: reported, else dynamic plus leakage.
    let parts = "  Net Switching Power  = 1.0e-04   (10%)\n  Cell Internal Power  = 8.0e-04\n  Cell Leakage Power   = 1.0e-04\n";
    let s = parse_report_power(parts, "p.rpt").unwrap().summary;
    assert!(s.total_derived && close(s.total_w.unwrap(), 1e-3), "{s:?}");
    let total = format!("{parts}Total Power            = 1.5e-03  (100.00%)\n");
    let s = parse_report_power(&total, "p.rpt").unwrap().summary;
    assert!(
        !s.total_derived && close(s.total_w.unwrap(), 1.5e-3),
        "{s:?}"
    );
}

#[test]
fn every_load_keeps_its_file_and_parses_equal() {
    let dir = TempDir::new("loads");
    let rpt = pt_setup(&data(), "slack (MET)", "1.40");
    let path = dir.write("t.rpt", &rpt);
    let name = path.display().to_string();
    let parsed = parse_timing(&rpt, &name).unwrap();
    assert_eq!(parsed.source_path, None);
    let loaded = load_timing(&path).unwrap();
    assert_eq!(loaded.source_path.as_deref(), Some(path.as_path()));
    assert_eq!(loaded, parsed);
    let (report, cts, audit) = load_timing_with_audit(&path).unwrap();
    assert_eq!(report.source_path.as_deref(), Some(path.as_path()));
    assert_eq!(cts.source_path, report.source_path);
    let (parsed, parsed_cts, parsed_audit) = parse_timing_with_audit(&rpt, &name).unwrap();
    assert_eq!((report, cts, audit), (parsed, parsed_cts, parsed_audit));

    let sdc = "create_clock -name clk -period 2 [get_ports clk]\n";
    let path = dir.write("t.sdc", sdc);
    let loaded = load_sdc(&path).unwrap();
    assert_eq!(loaded.source_path.as_deref(), Some(path.as_path()));
    assert_eq!(loaded, parse_sdc(sdc, &path.display().to_string()).unwrap());

    let path = dir.write("t.sdf", SDF);
    let loaded = load_sdf(&path).unwrap();
    assert_eq!(loaded.source_path.as_deref(), Some(path.as_path()));
    assert_eq!(loaded, parse_sdf(SDF, &path.display().to_string()).unwrap());

    let path = dir.write(
        "t.saif",
        "(SAIFILE (SAIFVERSION \"2.0\") (INSTANCE t (NET (a (T0 1) (T1 1)))))",
    );
    assert_eq!(
        load_saif(&path).unwrap().source_path.as_deref(),
        Some(path.as_path())
    );
    let path = dir.write("t.power", HIER_POWER);
    let power = load_report_power(&path).unwrap();
    assert_eq!(power.source_path.as_deref(), Some(path.as_path()));
    assert_eq!(
        parse_report_power(HIER_POWER, "t").unwrap().source_path,
        None
    );
}

// ---- LEF / DEF -----------------------------------------------------------------

#[test]
fn macros_without_size_and_dies_without_diearea_say_so() {
    let lef = parse_lef_str(
        "MACRO sized\n  SIZE 2 BY 3 ;\nEND sized\n\
         MACRO unsized\n  PIN p\n    PORT\n      LAYER met1 ;\n        RECT 0 0 1 1 ;\n    END\n  END p\nEND unsized\nEND LIBRARY\n",
    )
    .unwrap();
    assert!(lef.macros["sized"].saw_size && !lef.macros["unsized"].saw_size);
    let def = |die: &str| {
        let text = format!(
            "VERSION 5.8 ;\nDESIGN chip ;\nUNITS DISTANCE MICRONS 1000 ;\n{die}COMPONENTS 3 ;\n\
             - c0 sized + PLACED ( 0 0 ) N ;\n- c1 unsized + PLACED ( 5000 0 ) N ;\n\
             - c2 ghost + PLACED ( 9000 0 ) N ;\nEND COMPONENTS\nEND DESIGN\n"
        );
        let stack = PdkStack::from_preset(PdkPreset::Sky130);
        parse_def_with_stack(&text, "chip", Some(&lef), &stack).unwrap()
    };
    let bare = def("");
    let sized: Vec<_> = (bare.components.iter())
        .map(|c| (c.inst_name.as_str(), c.has_lef_size))
        .collect();
    assert_eq!(sized, [("c0", true), ("c1", false), ("c2", false)]);
    assert_eq!(die_area_bounds_with_kind(&bare), (bare.bounds, false));
    let die = def("DIEAREA ( 0 0 ) ( 40000 20000 ) ;\n");
    let outline = chip_aabb_to_world(Aabb::new(0.0, 0.0, 40.0, 20.0));
    assert_eq!(die_area_bounds_with_kind(&die), (outline, true));
}
