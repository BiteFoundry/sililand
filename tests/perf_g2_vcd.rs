//! Phase G2A: the packed VCD store and its byte scanner, the header-first
//! filtered load behind `export --vcd`, and VCD activity over the linked
//! series only.

use std::fs;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use flate2::Compression;
use flate2::write::GzEncoder;
use sililand::export::svg::{SvgTheme, write_svg};
use sililand::ir::HierarchyPath;
use sililand::power::{ActivityMap, apply_schematic_activity_overlay};
use sililand::schematic::layout_module_with_pg;
use sililand::tui::{ActivityMode, App, LoadConfig};
use sililand::vcd::{
    LogicVal, SignalSeriesId, VcdData, apply_vcd_to_schematic, load_vcd, load_vcd_filtered,
    load_vcd_header, parse_vcd,
};

const RTL: &str = "fixtures/verilog/02_alu_hier.v";
const VCD: &str = "fixtures/synopsys/alu_sim.vcd";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A new, empty directory for one test, removed when dropped.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sililand_g2a_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(bytes).unwrap();
    gz.finish().unwrap()
}

/// `text` parsed whole and through every small buffer, which must agree.
fn parse(text: &[u8]) -> VcdData {
    let whole = parse_vcd(text).unwrap();
    for cap in 1..=9 {
        let chunked = parse_vcd(BufReader::with_capacity(cap, text)).unwrap();
        assert_eq!(chunked, whole, "by {cap}");
    }
    whole
}

/// The error of `text`, the same through every small buffer.
fn parse_err(text: &[u8]) -> String {
    let whole = format!("{:#}", parse_vcd(text).unwrap_err());
    for cap in 1..=9 {
        let err = parse_vcd(BufReader::with_capacity(cap, text)).unwrap_err();
        assert_eq!(format!("{err:#}"), whole, "by {cap}");
    }
    whole
}

fn id(vcd: &VcdData, name: &str) -> SignalSeriesId {
    (vcd.signals().iter())
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no signal {name}"))
        .series
}

fn changes(vcd: &VcdData, name: &str) -> Vec<(u64, String)> {
    (vcd.changes(id(vcd, name)))
        .map(|(t, v)| (t, v.format_compact().to_string()))
        .collect()
}

fn ch(list: &[(u64, &str)]) -> Vec<(u64, String)> {
    list.iter().map(|&(t, v)| (t, v.to_string())).collect()
}

fn bit(c: char) -> LogicVal {
    LogicVal::scalar(c)
}

#[test]
fn utf8_is_checked_everywhere_and_lines_count_across_any_chunk() {
    let good = "$comment é → ok $end\n$scope module tôp $end $var wire 1 ! clk $end\n\
                $upscope $end $enddefinitions $end\n#0 1!\n#5 0!\n";
    let vcd = parse(good.as_bytes());
    assert_eq!(vcd.scope_path(vcd.signals()[0].scope()), ["tôp"]);
    assert_eq!(changes(&vcd, "clk"), ch(&[(0, "1"), (5, "0")]));

    // A bad byte in a skipped comment, a cut sequence, and one in the body.
    for (text, line) in [
        (
            &b"$date x $end\n$version y $end\n$comment ok \xff $end\n"[..],
            3,
        ),
        (
            b"$date x $end\n\n$comment \xe2\x82 $end\n$enddefinitions $end\n",
            3,
        ),
        (
            b"$var wire 1 ! a $end\n$enddefinitions $end\n#0 1!\n\n#5 \xc3!\n",
            5,
        ),
    ] {
        let err = parse_err(text);
        assert!(err.contains(&format!("line {line}: reading VCD")), "{err}");
    }
    // A newline at the end of the file starts no line.
    let err = parse_err(b"$scope module a $end\n$var wire 1 ! x $end\n");
    assert!(err.contains("line 2: missing $enddefinitions"), "{err}");
    let err = parse_err(b"$var wire 1 ! x $end\n\n");
    assert!(err.contains("line 2: missing $enddefinitions"), "{err}");
    let err = parse_err(b"$var wire 1 ! x $end\n\n\n");
    assert!(err.contains("line 3: missing $enddefinitions"), "{err}");
}

#[test]
fn times_going_back_repeating_or_empty_normalize_on_every_value_kind() {
    let decl = "$var wire 1 ! a $end $var wire 8 \" v [7:0] $end $enddefinitions $end\n";
    let vcd =
        parse(format!("{decl}#10 0! b1 \" #30 0! b11 \" #20 1! b10 \" #20 b111 \"").as_bytes());
    assert_eq!(vcd.timestamps(), [10, 20, 30]);
    assert_eq!(changes(&vcd, "a"), ch(&[(10, "0"), (20, "1"), (30, "0")]));
    assert_eq!(
        changes(&vcd, "v"),
        ch(&[(10, "0x1"), (20, "0x7"), (30, "0x3")])
    );

    let vcd = parse(format!("{decl}#0 0! b1 \" #5 1! #5 0! b1 \"").as_bytes());
    assert_eq!(vcd.timestamps(), [0, 5]);
    assert_eq!(changes(&vcd, "a"), ch(&[(0, "0")]));
    assert_eq!(changes(&vcd, "v"), ch(&[(0, "0x1")]));

    let vcd = parse(format!("{decl}#0 0! #5 #5 #8 1! #8").as_bytes());
    assert_eq!(vcd.timestamps(), [0, 5, 8]);
    assert_eq!(changes(&vcd, "a"), ch(&[(0, "0"), (8, "1")]));

    // A change before the first timestamp is at 0, wherever 0 sorts.
    let vcd = parse(format!("{decl}bx \" #10 1! #0 0!").as_bytes());
    assert_eq!(vcd.timestamps(), [0, 10]);
    assert_eq!(changes(&vcd, "a"), ch(&[(0, "0"), (10, "1")]));
    assert_eq!(changes(&vcd, "v"), ch(&[(0, "X")]));
}

#[test]
fn declared_and_value_widths_differ() {
    let a = format!("{}{}", "01xz".repeat(16), "1".repeat(64));
    let b = format!("z{}", "0".repeat(127));
    let text = format!(
        "$scope module top $end $var wire 128 ! bus [127:0] $end $var wire 0 \" e $end\n\
         $upscope $end $enddefinitions $end\n#0 b{a} ! b0 \" #3 1! #5 b{b} !\n"
    );
    let vcd = parse(text.as_bytes());
    let (bus, e) = (id(&vcd, "bus"), id(&vcd, "e"));
    assert_eq!(
        (vcd.series_width(bus), vcd.series_width(e)),
        (Some(128), Some(0))
    );
    let values: Vec<_> = vcd.changes(bus).collect();
    assert_eq!(
        values,
        [
            (0, LogicVal::from_bits(&a, 128)),
            (3, bit('1')),
            (5, LogicVal::from_bits(&b, 128))
        ]
    );
    assert!(matches!(values[0].1, LogicVal::Wide(_)));
    let empty: Vec<_> = vcd.changes(e).collect();
    assert_eq!(empty, [(0, LogicVal::from_bits("", 0))]);

    let mut built = VcdData::default();
    let top = built.add_scope_path(&["top"]);
    let bus = built.add_signal(top, "bus".into(), Some("[127:0]".into()), 128, None);
    let e = built.add_signal(top, "e".into(), None, 0, None);
    for (t, v) in values {
        built.push_time(t);
        built.push_change(bus, v);
        if t == 0 {
            built.push_change(e, LogicVal::from_bits("", 0));
        }
    }
    assert_eq!(built, vcd);
}

#[test]
fn identifier_codes_of_any_length_and_shape() {
    let codes = ["!", "~", "#", "!!", "~~", "!~", "!!!", "abcd", "$end", "é"];
    let mut text = String::from("$scope module top $end\n");
    for (i, code) in codes.iter().enumerate() {
        text += &format!("$var wire 1 {code} s{i} $end\n");
    }
    text += "$var wire 1 !! again $end\n$var wire 2 $end pair $end\n$upscope $end\n\
             $enddefinitions $end\n#0\n";
    for (i, code) in codes.iter().enumerate() {
        text += &format!("{}{code}\n", i % 2);
    }
    text += "#7 b1 $end\n";
    let vcd = parse(text.as_bytes());
    assert_eq!(vcd.series_count(), codes.len());
    for (i, code) in codes.iter().enumerate() {
        let want = if *code == "$end" {
            ch(&[(0, "0"), (7, "1")])
        } else {
            ch(&[(0, &(i % 2).to_string())])
        };
        assert_eq!(changes(&vcd, &format!("s{i}")), want, "{code}");
    }
    assert_eq!(
        id(&vcd, "again"),
        id(&vcd, "s3"),
        "a code declared again aliases"
    );
    assert_eq!(id(&vcd, "pair"), id(&vcd, "s8"));
}

#[test]
fn trim_oldest_shifts_indices_and_later_steps_append() {
    let mut d = VcdData::default();
    let top = d.add_scope_path(&["top"]);
    let clk = d.add_signal(top, "clk".into(), None, 1, None);
    let bus = d.add_signal(top, "bus".into(), Some("[7:0]".into()), 8, None);
    let late = d.add_signal(top, "late".into(), None, 1, None);
    for i in 0..10u64 {
        d.push_time(i * 10);
        d.push_change(clk, bit(if i % 2 == 0 { '0' } else { '1' }));
        if i == 2 {
            d.push_change(bus, LogicVal::from_bits("101", 8));
        }
        if i == 7 {
            d.push_change(late, bit('1'));
        }
    }
    d.trim_oldest(4);
    assert_eq!(d.timestamps(), [40, 50, 60, 70, 80, 90]);
    assert_eq!(changes(&d, "clk")[..2], ch(&[(40, "0"), (50, "1")]));
    assert_eq!(
        changes(&d, "bus"),
        ch(&[(40, "0x5")]),
        "pinned at the new start"
    );
    assert_eq!(
        changes(&d, "late"),
        ch(&[(70, "1")]),
        "no value before: no baseline"
    );
    assert_eq!(d.value_at(late, 50), LogicVal::x(1));
    assert_eq!(d.prev_change(clk, 40), None);

    d.push_time(100);
    d.push_change(bus, LogicVal::from_bits("110", 8));
    assert_eq!(changes(&d, "bus"), ch(&[(40, "0x5"), (100, "0x6")]));
    assert_eq!(d.timestamp_index_at(100), 6);

    // The same dump built from scratch is equal.
    let mut fresh = VcdData::default();
    let top = fresh.add_scope_path(&["top"]);
    let ids = ["clk", "bus", "late"].map(|n| {
        let range = (n == "bus").then(|| "[7:0]".into());
        fresh.add_signal(top, n.into(), range, if n == "bus" { 8 } else { 1 }, None)
    });
    for &t in d.timestamps() {
        fresh.push_time(t);
        for (s, id) in ids.iter().enumerate() {
            let at = d.changes(SignalSeriesId(s as u32)).find(|c| c.0 == t);
            if let Some((_, v)) = at {
                fresh.push_change(*id, v);
            }
        }
    }
    assert_eq!(fresh, d);
}

#[test]
fn equality_ignores_scope_creation_order_and_empty_scopes() {
    let parsed = parse(
        b"$scope module top $end $scope module idle $end $upscope $end\n\
          $var wire 1 ! clk $end $scope module u $end $var wire 1 ! clk $end $upscope $end\n\
          $upscope $end $scope module other $end $var wire 1 \" q $end $upscope $end\n\
          $enddefinitions $end #0 0! 1\" #5 1!\n",
    );
    let mut built = VcdData::default();
    let other = built.add_scope_path(&["other"]);
    let u = built.add_scope_path(&["top", "u"]);
    let top = built.find_scope(&["top"]).unwrap();
    let clk = built.add_signal(top, "clk".into(), None, 1, None);
    built.add_signal(u, "clk".into(), None, 1, Some(clk));
    let q = built.add_signal(other, "q".into(), None, 1, None);
    built.push_time(0);
    built.push_change(clk, bit('0'));
    built.push_change(q, bit('1'));
    built.push_time(5);
    built.push_change(clk, bit('1'));
    assert_eq!(built, parsed);

    // Another alias, scope or value is another dump.
    let mut split = VcdData::default();
    let top = split.add_scope_path(&["top"]);
    let clk = split.add_signal(top, "clk".into(), None, 1, None);
    let u = split.add_scope_path(&["top", "u"]);
    let own = split.add_signal(u, "clk".into(), None, 1, None);
    let other = split.add_scope_path(&["other"]);
    let q = split.add_signal(other, "q".into(), None, 1, None);
    split.push_time(0);
    for (s, v) in [(clk, '0'), (own, '0'), (q, '1')] {
        split.push_change(s, bit(v));
    }
    split.push_time(5);
    split.push_change(clk, bit('1'));
    split.push_change(own, bit('1'));
    assert_ne!(split, parsed);
}

/// A dump whose first change, before any timestamp, is of `tb.noise`, which
/// `top.alias` also names; `top.clk` has its own code.
const FILTERED: &str = "$timescale 1ns $end\n\
    $scope module tb $end $var wire 1 ! noise $end\n\
    $scope module top $end $var wire 1 \" clk $end $var wire 1 ! alias $end\n\
    $upscope $end $upscope $end $enddefinitions $end\n\
    1!\n#5 1\"\n#7 0!\n#9 0\"\n#9\n";

#[test]
fn a_filtered_load_keeps_every_declaration_and_time_and_only_kept_changes() {
    let tmp = Tmp::new("filtered");
    let path = tmp.file("f.vcd", FILTERED.as_bytes());
    let full = load_vcd(&path).unwrap();
    let header = load_vcd_header(&path).unwrap();
    assert!(header.data().timestamps().is_empty());
    assert_eq!(header.data().signals(), full.signals());
    let (noise, clk) = (id(&full, "noise"), id(&full, "clk"));
    assert_eq!(id(&full, "alias"), noise);

    let kept = load_vcd_filtered(&path, &header, &[clk]).unwrap();
    assert_eq!(
        kept.timestamps(),
        [0, 5, 7, 9],
        "t=0 of the unkept noise stays"
    );
    assert_eq!(full.timestamps(), kept.timestamps());
    assert_eq!(kept.signals(), full.signals());
    assert!(kept.changes(clk).eq(full.changes(clk)));
    assert_eq!(kept.changes(noise).len(), 0);

    let aliased = load_vcd_filtered(&path, &header, &[noise, noise]).unwrap();
    assert_eq!(changes(&aliased, "alias"), ch(&[(0, "1"), (7, "0")]));
    assert_eq!(aliased.changes(clk).len(), 0);
    let none = load_vcd_filtered(&path, &header, &[]).unwrap();
    assert_eq!(none.timestamps(), full.timestamps());

    // The whole body is read whatever is kept, and the header must match.
    let broken = tmp.file("b.vcd", format!("{FILTERED}#10 q!\n").as_bytes());
    let err = load_vcd_filtered(&broken, &header, &[]).unwrap_err();
    assert!(
        format!("{err:#}").contains("unexpected `q!` in VCD body"),
        "{err:#}"
    );
    let other = tmp.file("o.vcd", FILTERED.replace("alias", "renamed").as_bytes());
    let err = load_vcd_filtered(&other, &header, &[clk]).unwrap_err();
    assert!(
        format!("{err:#}").contains("declarations changed"),
        "{err:#}"
    );

    // A gzip trailer is checked to the end of the stream.
    let mut gz = gzip(FILTERED.as_bytes());
    let gz_path = tmp.file("f.vcd.gz", &gz);
    assert_eq!(load_vcd_filtered(&gz_path, &header, &[clk]).unwrap(), kept);
    let crc = gz.len() - 8;
    gz[crc] ^= 0xff;
    let bad = tmp.file("bad.vcd.gz", &gz);
    let header = load_vcd_header(&bad).unwrap();
    assert!(load_vcd(&bad).is_err());
    assert!(load_vcd_filtered(&bad, &header, &[]).is_err());
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .env_remove("TMUX")
        .output()
        .unwrap()
}

#[test]
fn export_vcd_draws_what_the_whole_dump_draws() {
    let tmp = Tmp::new("export");
    let design = LoadConfig {
        paths: vec![root().join(RTL)],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let top = design.primary_top().unwrap();
    let full = load_vcd(&root().join(VCD)).unwrap();
    let gz = tmp.file("alu.vcd.gz", &gzip(&fs::read(root().join(VCD)).unwrap()));
    for t in [0, 70, 130] {
        let mut scene = layout_module_with_pg(&design, top, false);
        let here = HierarchyPath::default();
        apply_vcd_to_schematic(&mut scene, &design, top, &here, &full, t, true);
        apply_schematic_activity_overlay(&mut scene, None, &design, top, "", None);
        let mut want = Vec::new();
        write_svg(&scene, SvgTheme::Dark, &mut want).unwrap();
        for vcd in [root().join(VCD), gz.clone()] {
            let out = tmp.0.join(format!("alu_{t}.svg"));
            let (vcd, out_s) = (vcd.to_str().unwrap(), out.to_str().unwrap());
            let time = t.to_string();
            let run = sililand(&[
                "export",
                RTL,
                "--vcd",
                vcd,
                "--vcd-time",
                &time,
                "-o",
                out_s,
            ]);
            assert!(
                run.status.success(),
                "{}",
                String::from_utf8_lossy(&run.stderr)
            );
            assert!(fs::read(&out).unwrap() == want, "#{t} from {vcd}");
        }
    }

    // A damaged dump fails the export before anything is written.
    let mut bytes = fs::read(&gz).unwrap();
    let crc = bytes.len() - 8;
    bytes[crc] ^= 0xff;
    let bad = tmp.file("bad.vcd.gz", &bytes);
    let out = tmp.0.join("bad.svg");
    let run = sililand(&[
        "export",
        RTL,
        "--vcd",
        bad.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert!(!run.status.success());
    assert!(!out.exists());
}

#[test]
fn vcd_activity_counts_the_linked_series_not_a_busier_testbench_signal() {
    let design = LoadConfig {
        paths: vec![root().join("fixtures/verilog/01_counter.v")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let mut text = String::from(
        "$timescale 1ns $end $scope module tb $end $var wire 1 # noise $end\n\
         $scope module counter $end $var wire 1 ! clk $end $var wire 8 \" count [7:0] $end\n\
         $upscope $end $upscope $end $enddefinitions $end\n",
    );
    for t in 0..=100u64 {
        text += &format!("#{t}\n{}#\n", t % 2);
        if t % 10 == 0 {
            text += &format!("{}!\nb{:b} \"\n", (t / 10) % 2, t / 20);
        }
    }
    let vcd = parse_vcd(text.as_bytes()).unwrap();
    let all = ActivityMap::from_vcd(&vcd, None);
    assert_eq!(all.max_toggles, 100, "the testbench noise");

    let mut app = App::new(design);
    app.set_vcd(vcd);
    app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE));
    assert_eq!(app.activity_mode(), ActivityMode::Vcd);
    let map = app.activity().unwrap();
    let data = &app.vcd().unwrap().data;
    let (clk, noise) = (id(data, "clk"), id(data, "noise"));
    assert_eq!(map.series_toggles[clk.index()], 10);
    assert_eq!(map.series_toggles[noise.index()], 0, "not linked");
    assert_eq!(map.max_toggles, 10, "Max TC of the linked module");
}
