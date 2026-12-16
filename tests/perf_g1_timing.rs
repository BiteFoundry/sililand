//! Phase G1B: SAIF, `report_power`, SDC and timing files read as streams,
//! plain or `.gz`, give what their text parsers give; a broken stream fails
//! with its path; only the CTS loader collects clock latencies.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use sililand::power::{ActivityMap, load_report_power, load_saif, parse_report_power, parse_saif};
use sililand::sta::{
    load_sdc, load_timing, load_timing_with_cts, parse_sdc, parse_timing, parse_timing_with_cts,
};

const SAIF: &str = "fixtures/synopsys/alu.saif";
const POWER: &str = "fixtures/synopsys/alu_power.rpt";
const SDC: &str = "fixtures/synopsys/alu.sdc";
const TIMING: &str = "fixtures/synopsys/alu_timing.rpt";
const CTS: &str = "fixtures/synopsys/alu_cts_timing.rpt";

/// A new, empty directory for one test, removed when the test ends.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sililand_g1_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// `name` holding `bytes`, compressed when it ends in `.gz`; its path
    /// as the loaders name it.
    fn put(&self, name: &str, bytes: &[u8]) -> (PathBuf, String) {
        let path = self.0.join(name);
        let bytes = if name.ends_with(".gz") {
            gz(bytes)
        } else {
            bytes.to_vec()
        };
        fs::write(&path, bytes).unwrap();
        let shown = path.display().to_string();
        (path, shown)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read(rel: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
}

fn gz(bytes: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

type Fields<'m> = (
    &'m std::collections::HashMap<smol_str::SmolStr, u64>,
    &'m std::collections::HashMap<smol_str::SmolStr, f32>,
    &'m std::collections::HashMap<smol_str::SmolStr, u64>,
    &'m std::collections::HashMap<smol_str::SmolStr, f64>,
    String,
    &'m Option<smol_str::SmolStr>,
    u64,
    f64,
);

/// `ActivityMap` has no `PartialEq`: its fields, compared one by one.
fn fields(m: &ActivityMap) -> Fields<'_> {
    (
        &m.net_toggles,
        &m.net_duty,
        &m.net_ig,
        &m.cell_power_w,
        format!("{:?} {:?}", m.source, m.summary),
        &m.duration_label,
        m.max_toggles,
        m.max_cell_power_w,
    )
}

/// The fixture as written, with CRLF line ends, and without its last newline.
fn variants(rel: &str) -> [(&'static str, String); 3] {
    let text = read(rel);
    let crlf = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let cut = text.trim_end().to_owned();
    [("lf", text), ("crlf", crlf), ("cut", cut)]
}

#[test]
fn every_loader_reads_plain_gzip_and_crlf_files_as_its_text_parser() {
    let dir = Tmp::new("same");
    for (v, text) in variants(SAIF) {
        for name in [format!("{v}.saif"), format!("{v}.saif.gz")] {
            let (path, shown) = dir.put(&name, text.as_bytes());
            let (got, want) = (
                load_saif(&path).unwrap(),
                parse_saif(&text, &shown).unwrap(),
            );
            assert_eq!(fields(&got), fields(&want), "{name}");
        }
    }
    for (v, text) in variants(POWER) {
        for name in [format!("{v}.rpt"), format!("{v}.rpt.gz")] {
            let (path, shown) = dir.put(&name, text.as_bytes());
            let got = load_report_power(&path).unwrap();
            let want = parse_report_power(&text, &shown).unwrap();
            assert_eq!(fields(&got), fields(&want), "{name}");
        }
    }
    for (v, text) in variants(SDC) {
        for name in [format!("{v}.sdc"), format!("{v}.sdc.gz")] {
            let (path, shown) = dir.put(&name, text.as_bytes());
            assert_eq!(
                load_sdc(&path).unwrap(),
                parse_sdc(&text, &shown).unwrap(),
                "{name}"
            );
        }
    }
    for rel in [TIMING, CTS] {
        for (v, text) in variants(rel) {
            for name in [format!("{v}.rpt"), format!("{v}.rpt.gz")] {
                let (path, shown) = dir.put(&name, text.as_bytes());
                let plain = load_timing(&path).unwrap();
                let (report, cts) = load_timing_with_cts(&path).unwrap();
                assert_eq!(plain, parse_timing(&text, &shown).unwrap(), "{rel} {name}");
                assert_eq!((report, cts), parse_timing_with_cts(&text, &shown).unwrap());
            }
        }
    }
}

#[test]
fn a_broken_stream_fails_with_its_path_in_every_streamed_loader() {
    type Load = fn(&Path) -> anyhow::Result<()>;
    let dir = Tmp::new("broken");
    let loaders: [(&str, &str, Load); 3] = [
        (SAIF, "alu.saif.gz", |p| load_saif(p).map(drop)),
        (POWER, "alu_power.rpt.gz", |p| {
            load_report_power(p).map(drop)
        }),
        (CTS, "alu_timing.rpt.gz", |p| {
            load_timing_with_cts(p).map(drop)
        }),
    ];
    for (rel, name, load) in loaders {
        let packed = gz(read(rel).as_bytes());
        let n = packed.len();
        let mut bad_crc = packed.clone();
        bad_crc[n - 8] ^= 0xFF;
        let cases = [
            ("bad CRC", bad_crc),
            ("trailer cut by one byte", packed[..n - 1].to_vec()),
            (
                "garbage after the member",
                [&packed[..], b"garbage"].concat(),
            ),
        ];
        let (path, shown) = dir.put(name, b"");
        for (what, bytes) in cases {
            fs::write(&path, bytes).unwrap();
            let err = format!("{:#}", load(&path).expect_err(&format!("{what} {name}")));
            assert!(err.contains(&shown), "{what} {name}: {err}");
        }
    }
}

#[test]
fn saif_reads_to_the_end_after_the_closing_paren() {
    let closed = "(SAIFILE (SAIFVERSION \"2.0\") (DURATION 10)\n\
        (INSTANCE top (NET (a (T0 4) (T1 6) (TC 3) (IG 0)))))";
    let m = parse_saif(closed, "t").unwrap();
    assert_eq!(m.net_ig.get("top/a"), Some(&0), "IG 0 is kept");
    assert_eq!(m.net_duty.get("top/a"), Some(&0.6));
    // Groups and parens after the close are read and kept out of the map.
    let extra = format!("{closed} ) (INSTANCE x (NET (b (TC 9)))) // end");
    assert_eq!(fields(&parse_saif(&extra, "t").unwrap()), fields(&m));
    for (tail, err) in [
        ("\n/* open", "t:3: unclosed /* comment"),
        ("\n\n(VENDOR \"open", "t:4: unclosed string"),
    ] {
        let got = parse_saif(&format!("{closed}{tail}"), "t").unwrap_err();
        assert_eq!(format!("{got:#}"), err);
    }
    let dir = Tmp::new("saif_utf8");
    let bytes = [closed.as_bytes(), b"\n// \xFF\n"].concat();
    for name in ["bad.saif", "bad.saif.gz"] {
        let (path, shown) = dir.put(name, &bytes);
        let err = format!("{:#}", load_saif(&path).unwrap_err());
        assert_eq!(
            err,
            format!("{shown}: cannot read SAIF: stream did not contain valid UTF-8")
        );
    }
}

#[test]
fn sdc_folds_continuations_before_it_splits_commands() {
    let src = "create_clock -name a -period 2 \\\r\n  [get_ports clk]\r\n\
        # a comment \\\n create_clock -name hidden -period 9 [get_ports h]\n\
        create_clock -name b -period 3 [get_ports d] ;# note ; create_clock -name c -period 4\n\
        if {$on} {\n  create_clock -name fake -period 1 [get_ports f]\n}\n\
        set_false_path -from [get_cells -filter {ref_name == \"X;Y\"} u1] -to [get_ports o]\n\
        set_input_delay -clock a 0.5 \"[get_ports \\\n {i}]\"\n";
    let sdc = parse_sdc(src, "t").unwrap();
    let clocks: Vec<(&str, f64)> = (sdc.clocks.iter())
        .map(|c| (c.name.as_str(), c.period_ns))
        .collect();
    assert_eq!(clocks, [("a", 2.0), ("b", 3.0)]);
    assert_eq!(sdc.exceptions.len(), 1);
    assert_eq!(
        sdc.exceptions[0].from.len(),
        1,
        "-filter takes its argument"
    );
    assert_eq!(sdc.io_delays.len(), 1);
    assert_eq!(sdc.ignored_commands, 1, "the if block, its body unread");
    let dir = Tmp::new("sdc");
    let (path, shown) = dir.put("c.sdc", src.as_bytes());
    assert_eq!(load_sdc(&path).unwrap(), parse_sdc(src, &shown).unwrap());
}

#[test]
fn timing_shares_one_copy_of_each_long_cell_type() {
    // 20 more bytes in the name, 20 fewer spaces after it: columns stay put.
    let long = "(MUX2_X1_WITH_LONG_NAME_LVT1)";
    let text = read(TIMING).replace(&format!("(MUX2_X1){}", " ".repeat(20)), long);
    let report = parse_timing(&text, "t").unwrap();
    let points =
        (report.paths.iter()).flat_map(|p| p.launch_clock_points.iter().chain(&p.data_points));
    let cells: Vec<&str> = points
        .filter_map(|p| p.cell_type.as_deref())
        .filter(|c| c.len() > 23)
        .collect();
    assert!(cells.len() > 2, "{cells:?}");
    assert!(cells.iter().all(|c| *c == &long[1..long.len() - 1]));
    assert!(cells.iter().all(|c| c.as_ptr() == cells[0].as_ptr()));
}
