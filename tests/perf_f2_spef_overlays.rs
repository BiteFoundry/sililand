//! Phase F2 equivalence and edge cases: the streaming SPEF parser across
//! reader chunk sizes, `*NAME_MAP` storage, worst-first ranking, CTS cohorts,
//! SDC `-filter` and `SdcIndex`, VCD root reuse and filtered activity, and
//! the activity overlay's badges and hierarchy sums.

use std::collections::HashMap;
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};

use sililand::ir::{Design, DesignRef, HierarchyPath, ModuleId, PortDir};
use sililand::phys::{NetParasitics, SpefSummary, load_spef, parse_spef};
use sililand::power::{ActivityMap, ActivitySource, apply_schematic_activity_overlay};
use sililand::scene::{LayerId, Primitive, Scene};
use sililand::schematic::layout_module;
use sililand::sta::sdc::SdcIndex;
use sililand::sta::{EdgeDir, PathType, SdcTarget, parse_sdc, parse_timing_with_cts};
use sililand::vcd::{SignalSeriesId, VcdDesignLink, load_vcd};
use sililand::verilog::{ParseOptions, parse_verilog};
use smol_str::SmolStr;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn spef(text: &[u8], capacity: usize) -> anyhow::Result<SpefSummary> {
    parse_spef(BufReader::with_capacity(capacity, Cursor::new(text)))
}

fn err(text: &[u8], capacity: usize) -> String {
    format!("{:#}", spef(text, capacity).unwrap_err())
}

fn net<'s>(s: &'s SpefSummary, name: &str) -> &'s NetParasitics {
    s.lookup(name)
        .unwrap_or_else(|| panic!("no net {name} in {:#?}", s.nets))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * b.abs().max(1.0)
}

/// Every lexer path at once: comments, quotes, escapes, units, `*NAME_MAP`
/// ids, multi-line and shared-line `*RES` records, `*SC`, skipped sections,
/// CRLF and non-ASCII names.
const MIXED: &str = concat!(
    "*SPEF \"IEEE 1481-1998\"\n",
    "*DESIGN \"chunk /* not a comment */ // nor this\"\n",
    "*DIVIDER /\n*DELIMITER :\n*BUS_DELIMITER [ ]\n*T_UNIT 1 NS\n",
    "*C_UNIT 1 PF\r\n*R_UNIT 1 KOHM\r\n",
    "// a comment line naming *D_NET ghost 9\n",
    "/* a block\n*D_NET fake 99\n*END */\n",
    "*NAME_MAP\n*1 net_\u{d55c}\u{ae00}[0]\n*2 esc\\//x\n*3 \\*END\n*01 zero_one\n",
    "*1:2 colon_id\n*1000 sparse\n*1000 sparse_again\r\n",
    "*D_NET *1 0.25\n*CONN\n*P *1 I\n*CAP\n1 *1:1 0.1\n*RES\n",
    "1 *1:1 *1:2 1.5\n2 *1:2 *1:3 0.5:0.75:1.0\n",
    "3 *1:3 *1:4 2 4 *1:4 *1:5 1e-1\n*SC 1:0.1 2:0.2\n5 *1:5 *1:6 0.125\n*END\n\n",
    "*D_NET *2 0.44/* glued */\n*RES\n1 a b 2.0 // trailing\n*END\n",
    "*D_NET *3 1\n*RES\n1 a b\n 3\r\n*END\n",
    "*D_NET *01 2\n*END\n*D_NET *1:2 3\n*END\n*D_NET *1000 4\n*END\n",
    "*R_NET skipped 1\n*RES\n1 a b 99\n*END\n",
    "*D_NET \"quoted /* name\" 5\n*RES\n1 a b 7 // x\n*END\n",
    "*D_NET plain_tail 6\n*RES\n1 a b 8\n*END",
);

#[test]
fn spef_reads_every_lexer_path() {
    let s = spef(MIXED.as_bytes(), 8192).unwrap();
    assert_eq!(s.design, "chunk /* not a comment */ // nor this");
    let n = net(&s, "net_\u{d55c}\u{ae00}[0]");
    assert!(close(n.total_cap_ff, 250.0), "{n:?}");
    assert!(close(n.total_res_ohm, 4475.0), "{n:?}");
    let n = net(&s, "esc\\//x");
    assert!(
        close(n.total_cap_ff, 440.0) && close(n.total_res_ohm, 2000.0),
        "{n:?}"
    );
    let n = net(&s, "\\*END");
    assert!(
        close(n.total_cap_ff, 1000.0) && close(n.total_res_ohm, 3000.0),
        "{n:?}"
    );
    // `*01` and `*1` are different ids; `*1:2` is an id of its own; the last `*1000` wins.
    assert!(close(net(&s, "zero_one").total_cap_ff, 2000.0));
    assert!(close(net(&s, "colon_id").total_cap_ff, 3000.0));
    assert!(close(net(&s, "sparse_again").total_cap_ff, 4000.0));
    assert!(s.lookup("sparse").is_none() && s.lookup("ghost").is_none());
    assert!(s.lookup("fake").is_none() && s.lookup("skipped").is_none());
    assert!(close(net(&s, "\"quoted /* name\"").total_res_ohm, 7000.0));
    assert!(close(net(&s, "plain_tail").total_res_ohm, 8000.0));
    assert_eq!(s.nets.len(), 8);
}

#[test]
fn spef_is_the_same_at_every_chunk_boundary() {
    let mut text = MIXED.to_owned();
    // Long runs for the in-place line paths, split anywhere by small buffers.
    text.push_str("\n*NAME_MAP\n");
    for i in 0..300 {
        text.push_str(&format!("*{} n{i}\n", 2000 + i));
    }
    for i in 0..300 {
        text.push_str(&format!(
            "*D_NET *{} {}.5\n*CAP\n1 x:1 0.25\n*RES\n",
            2000 + i,
            i % 7
        ));
        for k in 0..5 {
            text.push_str(&format!("{k} x:{k} x:{} {}.{k}\n", k + 1, i % 11));
        }
        text.push_str("*END\n");
    }
    let whole = spef(text.as_bytes(), 1 << 16).unwrap();
    assert_eq!(whole.nets.len(), 308);
    for capacity in (1..=40).chain([63, 64, 65, 127, 4093]) {
        assert_eq!(
            spef(text.as_bytes(), capacity).unwrap(),
            whole,
            "capacity {capacity}"
        );
    }
}

#[test]
fn spef_name_map_last_definition_wins_across_storage() {
    let long = "L".repeat(1 << 18);
    let text = format!(
        "*NAME_MAP\n*5 first\n*1 a\n*2 b\n*3 c\n*5 second\n*4 short\n*4 {long}\n\
         *2 {long}\n*2 back\n*99999999999999999999 huge\n\
         *D_NET *5 1\n*END\n*D_NET *4 2\n*END\n*D_NET *2 3\n*END\n\
         *D_NET *99999999999999999999 4\n*END\n"
    );
    let s = spef(text.as_bytes(), 8192).unwrap();
    let names: Vec<&str> = s.nets.iter().map(|n| n.net_name.as_str()).collect();
    assert_eq!(names, ["huge", "back", long.as_str(), "second"]);

    let undefined = "*NAME_MAP\n*1 a\n*3 c\n*D_NET *1 1\n*END\n*D_NET *2 1\n*END\n";
    let e = err(undefined.as_bytes(), 8192);
    assert!(
        e.contains("line 6") && e.contains("*2, which *NAME_MAP does not define"),
        "{e}"
    );
}

#[test]
fn spef_errors_keep_their_lines_at_any_chunk_size() {
    let plain_line = b"*DESIGN \"x\"\n1 2 3\n\xff\xfe plain\n*D_NET a 1\n*END\n";
    let res_line = b"*D_NET a 1\n*RES\n1 a b \xff\n*END\n";
    let token_line = b"*D_NET a 1\n*END\n*D_NET \xff 1\n*END\n";
    for capacity in [1, 2, 3, 5, 8192] {
        for text in [&plain_line[..], res_line, token_line] {
            let e = err(text, capacity);
            assert!(
                e.contains("line 3") && e.contains("valid UTF-8"),
                "{capacity}: {e}"
            );
        }
        let e = err(b"*D_NET a 1\n*RES\n1 a b 1:2\n*END\n", capacity);
        assert!(e.contains("line 3: invalid *RES value `1:2`"), "{e}");
        let e = err(b"*D_NET a 1\n*RES\n1 a b\n", capacity);
        assert!(
            e.contains("line 3") && e.contains("truncated *RES record"),
            "{e}"
        );
    }
}

#[test]
fn spef_ties_keep_input_order_and_lookups_survive_clones() {
    let text = "*D_NET b 0\n*RES\n1 x y 1\n*END\n*D_NET a 0\n*RES\n1 x y 2\n*END\n\
                *D_NET a 0\n*RES\n1 x y 1\n*END\n*D_NET c 2\n*END\n";
    let s = spef(text.as_bytes(), 8192).unwrap();
    let order: Vec<(&str, f64)> = (s.nets.iter())
        .map(|n| (n.net_name.as_str(), n.total_res_ohm))
        .collect();
    assert_eq!(order, [("c", 0.0), ("a", 2.0), ("a", 1.0), ("b", 1.0)]);
    assert_eq!(net(&s, "a").total_res_ohm, 2.0);
    let ranks: Vec<f32> = s.nets.iter().map(|n| n.rank_pct).collect();
    let want: Vec<f32> = (0..4)
        .map(|i| (100.0 * (3 - i) as f64 / 3.0) as f32)
        .collect();
    assert_eq!(ranks, want);

    // Many ties: the unstable sort and in-place permutation match a stable sort.
    let mut seed = 0x2545_f491_u64;
    let mut next = |m: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % m
    };
    let input: Vec<NetParasitics> = (0..2000)
        .map(|i| NetParasitics {
            net_name: SmolStr::new(format!("n{}", next(5))),
            total_cap_ff: next(3) as f64,
            total_res_ohm: i as f64,
            elmore_ps: next(4) as f64,
            rank_pct: 0.0,
            line: 0,
        })
        .collect();
    let mut stable = input.clone();
    stable.sort_by(|x, y| {
        (y.elmore_ps.total_cmp(&x.elmore_ps))
            .then_with(|| y.total_cap_ff.total_cmp(&x.total_cap_ff))
            .then_with(|| x.net_name.cmp(&y.net_name))
    });
    let ranked = SpefSummary::from_nets("t", '/', ('[', ']'), input);
    let tags = |v: &[NetParasitics]| v.iter().map(|n| n.total_res_ohm).collect::<Vec<_>>();
    assert_eq!(tags(&ranked.nets), tags(&stable));

    // Bus lookups build their index lazily; neither equality nor Debug sees it.
    let bus = "*D_NET bus[0] 1\n*RES\n1 a b 1\n*END\n*D_NET bus[1] 1\n*RES\n1 a b 5\n*END\n\
               *D_NET x[0][1] 1\n*END\n";
    let s = spef(bus.as_bytes(), 8192).unwrap();
    let fresh = s.clone();
    assert_eq!(net(&s, "bus").net_name, "bus[1]");
    assert_eq!(net(&s, "x[0]").net_name, "x[0][1]");
    assert_eq!(net(&s, "x").net_name, "x[0][1]");
    assert_eq!(net(&s, "bus\\[0\\]").net_name, "bus[0]");
    assert!(s.lookup("bus[9]").is_none());
    assert_eq!(s, fresh);
    assert_eq!(format!("{s:?}"), format!("{fresh:?}"));
    assert_eq!(net(&fresh, "bus").net_name, "bus[1]");
    let mut cut = s.clone();
    cut.nets.truncate(1);
    for name in ["bus", "bus[0]", "bus[1]", "x[0]", "x"] {
        let _ = cut.lookup(name);
    }
}

/// A scratch directory removed when dropped, pass or fail.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn load_spef_names_the_file_and_line() {
    let dir = TempDir(std::env::temp_dir().join(format!("sililand-f2-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let good = dir.0.join("good.spef");
    std::fs::write(&good, MIXED).unwrap();
    assert_eq!(
        load_spef(&good).unwrap(),
        spef(MIXED.as_bytes(), 8192).unwrap()
    );
    let bad = dir.0.join("bad.spef");
    std::fs::write(&bad, b"*D_NET a 1\n\xc3\n*END\n").unwrap();
    let e = format!("{:#}", load_spef(&bad).unwrap_err());
    assert!(
        e.contains("bad.spef") && e.contains("line 2") && e.contains("UTF-8"),
        "{e}"
    );
}

// ---- timing ---------------------------------------------------------------

fn row(point: &str, incr: f64, path: f64, mark: &str) -> String {
    format!("  {point:<40}{incr:>6.2}{path:>11.2} {mark}\n")
}

fn clocked(clock: &str, edge: &str, at: f64, net: f64, pin: &str, mark: &str) -> String {
    row(&format!("clock {clock} ({edge} edge)"), at, at, "")
        + &row("clock network delay (propagated)", net, at + net, "")
        + &row(&format!("{pin} (DFF)"), 0.0, at + net, mark)
}

fn total(label: &str, v: f64) -> String {
    format!("  {label:<46}{v:>11.2}\n")
}

/// A setup path `a -> b` on `clock`'s `edge` with clock latencies `la` and `lb`.
fn setup(clock: &str, edge: &str, a: &str, b: &str, la: f64, lb: f64) -> String {
    let mark = &edge[..1];
    let dash = format!("  {}\n", "-".repeat(57));
    let mut s = format!("  Startpoint: {a}\n  Endpoint: {b}\n  Path Group: {clock}\n");
    s += &format!(
        "  Path Type: max\n\n  {:<40}{:>6}{:>11}\n{dash}",
        "Point", "Incr", "Path"
    );
    s += &clocked(clock, edge, 0.0, la, &format!("{a}/CK"), mark);
    s += &row(&format!("{a}/Q (DFF)"), 0.30, 9.00, "f");
    s += &row(&format!("{b}/D (DFF)"), 0.20, 9.20, "f");
    s += &(total("data arrival time", 9.20) + "\n");
    s += &clocked(clock, edge, 2.0, lb, &format!("{b}/CK"), mark);
    s += &row("library setup time", -0.10, 1.90 + lb, "");
    s += &(total("data required time", 9.70) + &dash);
    s + &total("slack (MET)", 0.5) + "\n"
}

#[test]
fn cts_cohorts_merge_repeated_sinks_in_first_seen_order() {
    let src = [
        setup("clk", "rise", "r1", "r2", 0.10, 0.30),
        setup("clk2", "rise", "s1", "s2", 0.05, 0.07),
        setup("clk", "rise", "r2", "r3", 0.25, 0.20),
        setup("clk", "fall", "r4", "r5", 0.40, 0.41),
        setup("clk", "rise", "r1", "r2", 0.12, 0.30),
    ]
    .concat();
    let (report, cts) = parse_timing_with_cts(&src, "t.rpt").unwrap();
    assert_eq!((report.paths.len(), cts.path_skews.len()), (5, 5));
    let keys: Vec<_> = (cts.domains.iter())
        .map(|d| (d.clock.as_str(), d.path_type, d.edge))
        .collect();
    let (max, rise, fall) = (PathType::Max, EdgeDir::Rise, EdgeDir::Fall);
    assert_eq!(
        keys,
        [("clk", max, rise), ("clk2", max, rise), ("clk", max, fall)]
    );
    let sinks = |i: usize| -> Vec<(&str, f64, f64)> {
        (cts.domains[i].sinks.iter())
            .map(|s| (s.pin.as_str(), s.min_latency_ns, s.max_latency_ns))
            .collect()
    };
    assert_eq!(
        sinks(0),
        [
            ("r1/CK", 0.10, 0.12),
            ("r2/CK", 0.25, 0.30),
            ("r3/CK", 0.20, 0.20)
        ]
    );
    assert_eq!(sinks(1), [("s1/CK", 0.05, 0.05), ("s2/CK", 0.07, 0.07)]);
    let skews: Vec<_> = cts.domains.iter().map(|d| d.observed_skew_ns).collect();
    assert_eq!(skews, [Some(0.2), Some(0.02), Some(0.01)]);
    assert!(cts.domains.iter().all(|d| !d.is_ideal));

    // A report read twice holds the same cohorts, edges included, once each.
    let rpt = std::fs::read_to_string(fixture("synopsys/alu_cts_timing.rpt")).unwrap();
    let (_, once) = parse_timing_with_cts(&rpt, "t.rpt").unwrap();
    let (_, twice) = parse_timing_with_cts(&(rpt.clone() + "\n" + &rpt), "t.rpt").unwrap();
    assert_eq!(twice.domains, once.domains);
    assert!(once.domains.iter().any(|d| !d.edges.is_empty()));
    let doubled = [once.path_skews.clone(), once.path_skews].concat();
    assert_eq!(twice.path_skews, doubled);
}

#[test]
fn sdc_filter_takes_only_its_expression() {
    let sdc = parse_sdc(
        "create_clock -period 2 [get_ports -filter {direction == in} clk]\n\
         set_input_delay 0.5 -clock clk [get_ports -filter \"name =~ d*\" {d[0] d[1]}]\n\
         set_false_path -to [get_pins -hierarchical -filter {is_clock_pin} u1/CK]\n",
        "t.sdc",
    )
    .unwrap();
    assert_eq!(sdc.clocks[0].name, "clk");
    assert_eq!(sdc.clocks[0].targets, [SdcTarget::Port("clk".into())]);
    let port = |n: &str| SdcTarget::Port(n.into());
    assert_eq!(sdc.io_delays[0].targets, [port("d[0]"), port("d[1]")]);
    assert_eq!(sdc.exceptions[0].to, [SdcTarget::Pin("u1/CK".into())]);
}

fn ptrs<T>(v: Vec<&T>) -> Vec<*const T> {
    v.into_iter().map(|t| t as *const T).collect()
}

#[test]
fn sdc_index_answers_as_the_constraints_do() {
    let sdc = parse_sdc(
        "create_clock -name clk -period 2 [get_ports clk]\n\
         create_clock -name vclk -period 4\n\
         create_clock -name bclk -period 3 [get_ports {bus[3] clk u2/clk}]\n\
         set_input_delay 0.5 -clock clk [all_inputs]\n\
         set_input_delay 0.7 -clock clk [get_ports {data[0] u1/a data}]\n\
         set_output_delay 0.3 -clock clk [all_outputs]\n\
         set_output_delay 0.2 -clock clk [get_ports out]\n\
         set_input_delay 0.1 -clock clk [all_inputs]\n\
         set_false_path -from [get_pins u1/CK] -to [get_ports out]\n\
         set_multicycle_path 2 -through [get_nets n1] -to [get_cells u1]\n\
         set_false_path -from [get_clocks clk] -to [get_ports {bus[3]}]\n",
        "t.sdc",
    )
    .unwrap();
    assert!(sdc.clocks.len() == 3 && sdc.io_delays.len() == 5 && sdc.exceptions.len() == 3);
    let ix = SdcIndex::new(&sdc);
    let names = [
        "clk", "bus", "bus[3]", "bus[4]", "data", "data[0]", "u1", "u1/a", "u1/CK", "u2", "out",
        "n1", "vclk", "zzz", "",
    ];
    for name in names {
        let (clocks, want) = (ix.clocks_for_port(&sdc, name), sdc.clocks_for_port(name));
        assert_eq!(ptrs(clocks), ptrs(want), "{name}");
        let (found, want) = (ix.exceptions_for(&sdc, name), sdc.exceptions_for(name));
        assert_eq!(ptrs(found), ptrs(want), "{name}");
        for dir in [PortDir::Input, PortDir::Output, PortDir::InOut] {
            let got = ix.io_delays_for_port(&sdc, name, dir);
            let want = sdc.io_delays_for_port(name, dir);
            assert_eq!(ptrs(got), ptrs(want), "{name} {dir:?}");
        }
    }
}

// ---- VCD and activity -----------------------------------------------------

fn alu() -> (Design, ModuleId) {
    let design = parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    })
    .unwrap();
    let top = design.find_module("alu_top").unwrap();
    (design, top)
}

#[test]
fn vcd_links_reuse_one_root_scope() {
    let (d, top) = alu();
    let vcd = load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap();
    let root = VcdDesignLink::match_module(&vcd, &d, top, &HierarchyPath::default());
    assert!(!root.matched.is_empty());
    let mut paths = vec![HierarchyPath::default()];
    for inst in &d.module(top).instances {
        let mut path = HierarchyPath::default();
        path.push(inst.id);
        paths.push(path);
    }
    for path in &paths {
        let want = VcdDesignLink::match_module(&vcd, &d, top, path);
        let scope = root.root_scope.clone();
        let got = VcdDesignLink::match_module_with_root(&vcd, &d, top, path, scope);
        assert_eq!(got, want);
        for (i, m) in got.matched.iter().enumerate() {
            assert_eq!(got.index_of(m.design_ref), Some(i));
        }
    }
}

#[test]
fn filtered_activity_counts_only_listed_series_once() {
    let vcd = load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap();
    let n = vcd.series_count();
    assert!(n >= 4);
    let listed = [0, 2, 2, n - 1];
    for range in [None, Some((0, 50)), Some((20, 20))] {
        let full = ActivityMap::from_vcd(&vcd, range);
        let ids =
            (listed.iter().map(|&i| SignalSeriesId(i as u32))).chain([SignalSeriesId(u32::MAX)]);
        let part = ActivityMap::from_vcd_filtered(&vcd, range, ids);
        let want: Vec<u64> = (0..n)
            .map(|i| {
                if listed.contains(&i) {
                    full.series_toggles[i]
                } else {
                    0
                }
            })
            .collect();
        assert_eq!(part.series_toggles, want, "{range:?}");
        assert_eq!(part.max_toggles, want.iter().copied().max().unwrap_or(0));
        assert_eq!(part.duration_label, full.duration_label);
        assert_eq!(part.source, Some(ActivitySource::Vcd));
    }
}

fn badges(scene: &Scene) -> Vec<String> {
    (scene.items.iter())
        .filter(|i| i.layer == LayerId::ACTIVITY_POWER)
        .filter_map(|i| match &i.primitive {
            Primitive::Label { text, .. } => Some(text.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn activity_badges_the_hottest_five_or_fewer() {
    let (d, top) = alu();
    let base = layout_module(&d, top);
    let nets = &d.module(top).nets;
    for k in 1..=nets.len().min(9) {
        let net_toggles = (nets.iter().take(k).enumerate())
            .map(|(i, n)| (n.name.clone(), 10 + i as u64))
            .collect();
        let map = ActivityMap {
            source: Some(ActivitySource::Saif),
            net_toggles,
            ..ActivityMap::default()
        };
        let mut scene = base.clone();
        let painted = apply_schematic_activity_overlay(&mut scene, Some(&map), &d, top, "", None);
        let shown: Vec<f64> = (badges(&scene).iter())
            .map(|t| t.trim_end_matches(" tc").parse().unwrap())
            .collect();
        assert_eq!(shown.len(), painted.min(5), "{k} nets");
        assert!(shown.windows(2).all(|w| w[0] >= w[1]), "{shown:?}");
        let drawn = |id| {
            base.items
                .iter()
                .any(|i| i.design_ref == Some(DesignRef::Net(top, id)))
        };
        let hottest = (nets.iter().take(k).enumerate())
            .filter(|(_, n)| drawn(n.id))
            .map(|(i, _)| 10.0 + i as f64)
            .reduce(f64::max);
        assert_eq!(shown.first().copied(), hottest.filter(|_| painted > 0));
    }
}

/// The hierarchy sum as v0.8.0 computed it: outermost reported descendants.
fn power_ref(cells: &HashMap<SmolStr, f64>, key: &str) -> Option<f64> {
    if let Some(&w) = cells.get(key) {
        return Some(w);
    }
    let prefix = format!("{key}/");
    let under: Vec<&str> = (cells.keys())
        .map(SmolStr::as_str)
        .filter(|k| k.starts_with(&prefix))
        .collect();
    let inner = |k: &str| {
        (under.iter())
            .any(|a| k.len() > a.len() && k.starts_with(a) && k.as_bytes()[a.len()] == b'/')
    };
    (under.iter())
        .filter(|k| !inner(k))
        .map(|k| cells[*k])
        .reduce(|a, b| a + b)
}

#[test]
fn activity_power_sums_outermost_descendants_as_before() {
    let (d, top) = alu();
    let base = layout_module(&d, top);
    let insts: Vec<&str> = (d.module(top).instances.iter())
        .map(|i| i.name.as_str())
        .collect();
    let roots = ["u_alu", "u_alu-b", "u_alux", "u_rf", "u_dec"];
    let segs = ["x", "x-z", "x0", "x.y", "y"];
    let mut seed = 7u64;
    let mut next = |m: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % m
    };
    let map = |cell_power_w| ActivityMap {
        source: Some(ActivitySource::ReportPower),
        cell_power_w,
        ..ActivityMap::default()
    };
    for case in 0..150 {
        let mut cells = HashMap::new();
        for _ in 0..1 + next(12) {
            let mut key = roots[next(roots.len())].to_owned();
            for _ in 0..next(4) {
                key = key + "/" + segs[next(segs.len())];
            }
            cells.insert(SmolStr::new(key), (1 + next(9)) as f64 / 1024.0);
        }
        let summed = (insts.iter())
            .filter_map(|&i| Some((SmolStr::new(i), power_ref(&cells, i)?)))
            .collect();
        let (mut got, mut want) = (base.clone(), base.clone());
        let hier = map(cells.clone());
        let a = apply_schematic_activity_overlay(&mut got, Some(&hier), &d, top, "", None);
        let b = apply_schematic_activity_overlay(&mut want, Some(&map(summed)), &d, top, "", None);
        assert_eq!((a, &got), (b, &want), "case {case}: {cells:?}");
    }
}
