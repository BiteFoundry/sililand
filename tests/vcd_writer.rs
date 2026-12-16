//! Phase D2: the streaming VCD writer, read back by `parse_vcd`.

use std::path::{Path, PathBuf};

use sililand::ir::HierarchyPath;
use sililand::sim::{Bit4, MAX_SANDBOX_STEPS, SimSession, TRIM_STEPS, trim_vcd};
use sililand::tui::LoadConfig;
use sililand::vcd::{
    LogicVal, SignalSeriesId, VcdData, VcdDesignLink, VcdSignal, export_vcd, load_vcd, parse_vcd,
    write_vcd,
};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

/// The text of `data` and what `parse_vcd` reads back from it.
fn round_trip(data: &VcdData) -> (String, VcdData) {
    let text = export_vcd(data);
    let back = parse_vcd(text.as_bytes()).unwrap_or_else(|e| panic!("{e:#}\n{text}"));
    (text, back)
}

/// The body of a VCD, after its definitions.
fn body(text: &str) -> &str {
    text.split_once("$enddefinitions $end\n").unwrap().1
}

/// One declaration: its scope path, name, range and width, and its series.
struct Sig {
    scope: Vec<String>,
    name: String,
    range: Option<String>,
    width: u32,
    series: u32,
}

fn sig(scope: &[&str], name: &str, range: Option<&str>, width: u32, series: u32) -> Sig {
    Sig {
        scope: scope.iter().map(|&s| s.into()).collect(),
        name: name.into(),
        range: range.map(Into::into),
        width,
        series,
    }
}

/// A series: its width and its changes.
type Series = (u32, Vec<(u64, LogicVal)>);

fn series(width: u32, changes: &[(u64, LogicVal)]) -> Series {
    (width, changes.to_vec())
}

fn bit(c: char) -> LogicVal {
    LogicVal::scalar(c)
}

/// `signals` declare the `series` in order (a series declared again is an
/// alias), whose changes are all at `timestamps`.
fn data(signals: Vec<Sig>, series: Vec<Series>, timestamps: &[u64]) -> VcdData {
    let mut d = VcdData::default();
    for s in signals {
        let scope = d.add_scope_path(&s.scope);
        let alias = ((s.series as usize) < d.series_count()).then_some(SignalSeriesId(s.series));
        let (name, range) = (s.name.into(), s.range.map(Into::into));
        let id = d.add_signal(scope, name, range, s.width, alias);
        assert_eq!(id, SignalSeriesId(s.series), "series are declared in order");
    }
    for (i, (width, changes)) in series.iter().enumerate() {
        assert_eq!(d.series_width(SignalSeriesId(i as u32)), Some(*width));
        assert!(changes.iter().all(|c| timestamps.contains(&c.0)));
    }
    for &t in timestamps {
        d.push_time(t);
        for (i, (_, changes)) in series.iter().enumerate() {
            for (_, v) in changes.iter().filter(|c| c.0 == t) {
                d.push_change(SignalSeriesId(i as u32), v.clone());
            }
        }
    }
    d
}

#[test]
fn vcd_writer_alu_fixture_round_trips_exactly() {
    let original = load_vcd(&fixture("fixtures/synopsys/alu_sim.vcd")).unwrap();
    assert!(
        original.signals().len() > original.series_count(),
        "aliases"
    );
    let (text, back) = round_trip(&original);
    assert_eq!(back, original);
    assert!(text.starts_with("$version sililand $end\n$timescale 1ns $end\n"));
    assert!(text.contains("$var wire 1 - \\u_rf/regs[0][0] $end\n"));
    // Aliases repeat the code in the header and the value once in the body.
    assert_eq!(text.matches(" ! clk $end").count(), 3);
    assert_eq!(body(&text).matches("1!\n").count(), 8);

    // The streaming writer and the string form agree.
    let mut streamed = Vec::new();
    write_vcd(&original, &mut streamed).unwrap();
    assert_eq!(String::from_utf8(streamed).unwrap(), text);
}

#[test]
fn vcd_writer_wide_and_scalar_values_on_128_bit_signals() {
    let a = format!("{}{}", "01xz".repeat(16), "1".repeat(64));
    let b = format!("z{}", "0".repeat(127));
    let wide = data(
        vec![sig(&["top"], "bus", Some("[127:0]"), 128, 0)],
        vec![series(
            128,
            &[
                (0, LogicVal::from_bits(&a, 128)),
                (3, bit('1')),
                (5, LogicVal::from_bits(&b, 128)),
            ],
        )],
        &[0, 3, 5],
    );
    let first = wide.changes(SignalSeriesId(0)).next().unwrap();
    assert!(matches!(first.1, LogicVal::Wide(_)));
    let (text, back) = round_trip(&wide);
    assert_eq!(back, wide);
    assert_eq!(
        body(&text),
        format!("#0\nb{a} !\n#3\n1!\n#5\nb{b} !\n"),
        "the scalar keeps its own width on a 128-bit declaration"
    );
    assert!(text.contains("$var wire 128 ! bus [127:0] $end\n"));
}

#[test]
fn vcd_writer_zero_width_signals_are_declared_and_keep_later_codes() {
    let zero = data(
        vec![
            sig(&["top"], "empty", None, 0, 0),
            sig(&["top"], "a", None, 1, 1),
            sig(&["top", "u"], "a_alias", None, 1, 1),
        ],
        vec![
            series(0, &[(0, LogicVal::from_bits("", 0))]),
            series(1, &[(0, bit('0')), (7, bit('1'))]),
        ],
        &[0, 7],
    );
    let (text, back) = round_trip(&zero);
    assert_eq!(back, zero);
    assert!(text.contains("$var wire 0 ! empty $end\n$var wire 1 \" a $end\n"));
    assert!(text.contains("$var wire 1 \" a_alias $end\n"));
    assert_eq!(body(&text), "#0\nb0 !\n0\"\n#7\n1\"\n");
}

#[test]
fn vcd_writer_timescale_is_written_unless_the_default() {
    let mut d = data(
        vec![sig(&[], "q", None, 1, 0)],
        vec![series(1, &[(0, bit('x'))])],
        &[0],
    );
    let (text, back) = round_trip(&d);
    assert!(!text.contains("$timescale"));
    assert_eq!(back, d);

    d.timescale_num = 10;
    let (text, back) = round_trip(&d);
    assert!(text.contains("$timescale 10 $end\n"));
    assert_eq!((back.timescale_num, back.timescale_unit.as_str()), (10, ""));
    assert_eq!(back, d);

    d.timescale_num = 100;
    d.timescale_unit = "ps".into();
    let (text, back) = round_trip(&d);
    assert!(text.contains("$timescale 100ps $end\n"));
    assert_eq!(back, d);
}

#[test]
fn vcd_writer_96_series_take_base_94_codes() {
    let n = 96;
    let d = data(
        (0..n)
            .map(|i| sig(&["top"], &format!("s{i}"), None, 1, i))
            .collect(),
        (0..n)
            .map(|i| series(1, &[(0, bit(if i % 2 == 0 { '0' } else { 'z' }))]))
            .collect(),
        &[0],
    );
    let (text, back) = round_trip(&d);
    assert_eq!(back, d);
    for (i, code) in [(0, "!"), (1, "\""), (93, "~"), (94, "!!"), (95, "!\"")] {
        assert!(
            text.contains(&format!("$var wire 1 {code} s{i} $end\n")),
            "s{i} -> {code}"
        );
    }
    assert!(body(&text).ends_with("0!!\nz!\"\n"));
}

#[test]
fn vcd_writer_keeps_a_trimmed_sandbox_start_time() {
    let steps = MAX_SANDBOX_STEPS as u64;
    let toggles: Vec<(u64, LogicVal)> = (0..=steps)
        .map(|t| (t, bit(if t % 2 == 0 { '0' } else { '1' })))
        .collect();
    let mut d = data(
        vec![
            sig(&["top"], "clk", None, 1, 0),
            sig(&["top"], "vdd", None, 1, 1),
        ],
        vec![series(1, &toggles), series(1, &[(0, bit('1'))])],
        &(0..=steps).collect::<Vec<_>>(),
    );
    trim_vcd(&mut d);
    assert_eq!(d.start_time(), TRIM_STEPS as u64);
    let (text, back) = round_trip(&d);
    assert!(body(&text).starts_with("#1024\n0!\n1\"\n#1025\n1!\n"));
    assert_eq!(back.start_time(), 1024);
    assert_eq!(back, d);
}

#[test]
fn vcd_writer_crossing_scopes_follow_declaration_order() {
    let d = data(
        vec![
            sig(&["top"], "clk", None, 1, 0),
            sig(&["top", "a"], "x", Some("[3:0]"), 4, 1),
            sig(&["top", "b"], "y", None, 1, 2),
            sig(&["top"], "z", None, 1, 3),
            sig(&["other"], "clk", None, 1, 0),
            sig(&[], "g", None, 1, 4),
            sig(&["top", "a"], "w", None, 1, 5),
        ],
        vec![
            series(1, &[(0, bit('0'))]),
            series(4, &[(0, LogicVal::from_bits("1x0z", 4))]),
            series(1, &[(0, bit('1'))]),
            series(1, &[(0, bit('z'))]),
            series(1, &[(0, bit('1'))]),
            series(1, &[(0, bit('x'))]),
        ],
        &[0],
    );
    let (text, back) = round_trip(&d);
    assert_eq!(back, d);
    assert_eq!(
        text.split_once("$enddefinitions").unwrap().0,
        "$version sililand $end
$scope module top $end
$var wire 1 ! clk $end
$scope module a $end
$var wire 4 \" x [3:0] $end
$upscope $end
$scope module b $end
$var wire 1 # y $end
$upscope $end
$var wire 1 $ z $end
$upscope $end
$scope module other $end
$var wire 1 ! clk $end
$upscope $end
$var wire 1 % g $end
$scope module top $end
$scope module a $end
$var wire 1 & w $end
$upscope $end
$upscope $end
"
    );
}

#[test]
fn vcd_writer_writes_times_without_changes() {
    let d = data(
        vec![
            sig(&["top"], "q", None, 1, 0),
            sig(&["top"], "idle", None, 1, 1),
        ],
        vec![series(1, &[(0, bit('0')), (10, bit('1'))]), series(1, &[])],
        &[0, 5, 10, 15],
    );
    let (text, back) = round_trip(&d);
    assert_eq!(body(&text), "#0\n0!\n#5\n#10\n1!\n#15\n");
    assert_eq!(back, d);

    let empty = VcdData::default();
    let (text, back) = round_trip(&empty);
    assert_eq!(text, "$version sililand $end\n$enddefinitions $end\n");
    assert_eq!(back, empty);
}

fn bits(v: u64, w: usize) -> Vec<Bit4> {
    (0..w).map(|i| Bit4::from_bool((v >> i) & 1 == 1)).collect()
}

/// Design-side spelling of a signal, as the VCD linker matches it.
fn norm(s: &VcdSignal) -> String {
    let name = s.name.strip_prefix('\\').unwrap_or(&s.name);
    match &s.bit_range {
        Some(r) if !r.contains(':') => format!("{name}{r}"),
        _ => name.to_string(),
    }
}

#[test]
fn vcd_writer_sandbox_alu_waveform_round_trips_values_and_link() {
    let (design, meta) = LoadConfig {
        paths: vec![fixture("fixtures/synopsys/alu_syn.vg")],
        lib: vec![fixture("fixtures/synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load_with_sim_meta()
    .unwrap();
    let top = design.primary_top().unwrap();
    let (mut s, mut vcd) = SimSession::build(&design, top, &meta).unwrap();
    let instr = s.ports().iter().position(|p| p.name == "instr").unwrap();
    for word in [0x0088_A001, 0x0084_C001, 0x0304_0001, 0x1008_E001] {
        s.set_input(instr, &bits(word, 32), &mut vcd);
        s.pulse(&mut vcd);
    }
    s.reset(false, &mut vcd);
    assert!(vcd.timestamps().len() > 10);

    let (_, back) = round_trip(&vcd);
    assert_eq!(
        (back.timescale_num, &back.timescale_unit, back.timestamps()),
        (vcd.timescale_num, &vcd.timescale_unit, vcd.timestamps())
    );
    assert_eq!(back.series_count(), vcd.series_count());
    for id in (0..vcd.series_count()).map(|i| SignalSeriesId(i as u32)) {
        assert_eq!(back.series_width(id), vcd.series_width(id));
        assert!(
            back.changes(id).eq(vcd.changes(id)),
            "every value at every time"
        );
    }
    assert_eq!(back.signals().len(), vcd.signals().len());
    for (a, b) in vcd.signals().iter().zip(back.signals()) {
        assert_eq!(
            (vcd.scope_path(a.scope()), a.width, a.series, norm(a)),
            (back.scope_path(b.scope()), b.width, b.series, norm(b))
        );
    }
    // Flattened register bits name the same net after the round trip.
    assert!(vcd.signals().iter().any(|s| norm(s) == "u_rf/regs[0][0]"));

    let path = HierarchyPath::default();
    let link = VcdDesignLink::match_module(&vcd, &design, top, &path);
    assert!(
        (link.matched.iter()).any(|m| m.display_name.ends_with("regs[0][0]")),
        "{:?}",
        link.matched
    );
    assert_eq!(
        VcdDesignLink::match_module(&back, &design, top, &path),
        link
    );
}

#[test]
fn vcd_writer_seeded_sandbox_waveform_round_trips_exactly() {
    let (design, meta) = LoadConfig {
        paths: vec![fixture("fixtures/synopsys/alu_syn.vg")],
        lib: vec![fixture("fixtures/synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load_with_sim_meta()
    .unwrap();
    let top = design.primary_top().unwrap();
    let seed = vec![("u_rf/U_REG_0".into(), Bit4::One)];
    let (mut s, mut vcd) = SimSession::build_seeded(&design, top, &meta, seed).unwrap();
    let instr = s.ports().iter().position(|p| p.name == "instr").unwrap();
    for word in [0x2004_2001, 0x0088_A001, 0x1008_E001] {
        s.set_input(instr, &bits(word, 32), &mut vcd);
        s.pulse(&mut vcd);
    }
    s.reset(false, &mut vcd);
    s.reset(true, &mut vcd);

    // Flattened bits keep their `\` so `[0]` is no bit index.
    let regs = (vcd.signals().iter()).find(|s| s.name.ends_with("regs[0][0]"));
    assert_eq!(regs.unwrap().name, "\\u_rf/regs[0][0]");
    assert_eq!(s.net_value("u_rf/regs[0][0]").map(|v| v.len()), Some(1));
    let (text, back) = round_trip(&vcd);
    assert!(text.contains(" \\u_rf/regs[0][0] $end\n"), "{text}");
    assert_eq!(back, vcd);
}
