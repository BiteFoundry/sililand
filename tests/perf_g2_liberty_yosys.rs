//! Phase G2B: Liberty's scanning group skip and optional sequential
//! metadata, and Yosys JSON read in one streaming pass.

use std::collections::HashMap;
use std::fs;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::Value;
use sililand::ir::{CellLibrary, Design, GateKind, SeqKind, SimMetadata};
use sililand::liberty::{
    load_liberty, load_liberty_with_seq, parse_liberty_reader, parse_liberty_str,
    parse_liberty_str_with_seq,
};
use sililand::yosys::{parse_yosys_json, parse_yosys_json_with_sim_meta};

/// A fresh directory for one test's files; the test removes it.
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand-perf-g2-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn line_of(src: &str, needle: &str) -> usize {
    src[..src.find(needle).unwrap()].matches('\n').count() + 1
}

// ---- Liberty ----

/// Groups the parser skips, holding what could fool a byte scanner.
const SKIPPED: &str = concat!(
    "library (g2) {\n",
    "  /* a } comment { with \"a quote */\n",
    "  operating_conditions (typ) { process : 1 ; // } brace\n",
    "    voltage : 1.1 ; }\n",
    "  lu_table_template (t) { index_1 (\"1 } { /* no comment */ \\\" \\\\\") ; }\n",
    "  cell (BUF) {\n",
    "    area : 1 ;\n",
    "    pin (A) { direction : input ; capacitance : 2 ;\n",
    "      receiver_capacitance () { values (\"1, \\\n",
    "2\", \\\n",
    "  \"3 } \\\\\\\" {\") ; }\n",
    "    }\n",
    "    pin (Y) { direction : output ; function : \"A\" ;\n",
    "      timing () { related_pin : \"A\" ; cell_rise (t) { values (\"a\\\r\n",
    "b\") ; } \\\n",
    "        /* } */ // }\n",
    "      }\n",
    "    }\n",
    "  }\n",
    "  cell (LAST) { area : 2 ; }\n",
    "}\n",
);

/// [`SKIPPED`] without the skipped groups.
const PLAIN: &str = concat!(
    "library (g2) {\n",
    "  cell (BUF) { area : 1 ; pin (A) { direction : input ; capacitance : 2 ; }\n",
    "    pin (Y) { direction : output ; function : \"A\" ; } }\n",
    "  cell (LAST) { area : 2 ; }\n",
    "}\n",
);

fn stream(src: &str, cap: usize) -> anyhow::Result<CellLibrary> {
    parse_liberty_reader(BufReader::with_capacity(cap, src.as_bytes()), "g2.lib")
}

#[test]
fn skipped_groups_scan_alike_at_every_small_buffer() {
    let plain = parse_liberty_str(PLAIN, "g2.lib").unwrap();
    assert_eq!(plain.len(), 2);
    let bad_area = SKIPPED.replace("area : 2", "area : two");
    let unclosed = &SKIPPED[..SKIPPED.find("cell_rise (t) {").unwrap() + 15];
    let unterminated = &SKIPPED[..SKIPPED.find("3 }").unwrap()];
    let open_comment = &SKIPPED[..SKIPPED.find("/* } */").unwrap() + 4];
    let errors = [
        (
            bad_area.as_str(),
            format!(
                "g2.lib:{}: expected a number, found `two`",
                line_of(&bad_area, "two")
            ),
        ),
        (
            unclosed,
            format!("g2.lib:{}: unclosed `{{`", line_of(SKIPPED, "cell_rise")),
        ),
        (
            unterminated,
            format!("g2.lib:{}: unterminated string", line_of(SKIPPED, "\"3 }")),
        ),
        (
            open_comment,
            format!(
                "g2.lib:{}: unterminated `/*` comment",
                line_of(SKIPPED, "/* } */")
            ),
        ),
    ];
    for cap in (8..=32).chain([64 << 10]) {
        assert_eq!(stream(SKIPPED, cap).unwrap(), plain, "capacity {cap}");
        for (src, want) in &errors {
            let err = stream(src, cap).unwrap_err().to_string();
            assert_eq!(&err, want, "capacity {cap}");
        }
    }
}

const SEQ: &str = concat!(
    "library (s) {\n",
    "  cell (DFF) { ff (IQ, IQN) { next_state : \"D\" ; clocked_on : \"CK\" ; }\n",
    "    pin (CK) { direction : input ; capacitance : 1 ; } pin (D) { direction : input ; }\n",
    "    pin (Q) { direction : output ; function : \"IQ\" ; } }\n",
    "  cell (LAT) { latch (IQ, IQN) { data_in : \"D\" ; enable : \"!G\" ; }\n",
    "    pin (G) { direction : input ; } pin (D) { direction : input ; } }\n",
    "  cell (BANK) { ff_bank (IQ, IQN, 2) { clocked_on : \"CKN'\" ; }\n",
    "    pin (CKN) { direction : input ; } }\n",
    "  capacitive_load_unit (1, nf) ;\n",
    "}\n",
);

#[test]
fn without_seq_metadata_ff_and_latch_cells_keep_clocks_kinds_and_units() {
    let lib = parse_liberty_str(SEQ, "s.lib").unwrap();
    let (with_seq, seq) = parse_liberty_str_with_seq(SEQ, "s.lib").unwrap();
    assert_eq!(lib, with_seq);
    let mut names: Vec<&str> = seq.keys().map(|k| k.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["DFF", "LAT"]);
    let dff = lib.get("DFF").unwrap();
    assert_eq!(
        (dff.seq, dff.gate_kind),
        (Some(SeqKind::FlipFlop), GateKind::Dff)
    );
    let ck = dff.find_pin("CK").unwrap();
    assert!(ck.is_clock && !dff.find_pin("D").unwrap().is_clock);
    // The unit comes after the cells.
    assert_eq!(ck.capacitance_pf, Some(1000.0));
    let lat = lib.get("LAT").unwrap();
    assert_eq!(
        (lat.seq, lat.gate_kind),
        (Some(SeqKind::Latch), GateKind::Dff)
    );
    assert!(lat.find_pin("G").unwrap().is_clock);
    let bank = lib.get("BANK").unwrap();
    assert!(bank.seq.is_some() && bank.find_pin("CKN").unwrap().is_clock);

    // Statements whose values go unread are still checked.
    let bad = SEQ.replace("next_state : \"D\"", "next_state :");
    let err = "s.lib:2: expected a value, found `;`";
    assert_eq!(
        parse_liberty_str(&bad, "s.lib").unwrap_err().to_string(),
        err
    );
    let with_seq = parse_liberty_str_with_seq(&bad, "s.lib");
    assert_eq!(with_seq.unwrap_err().to_string(), err);

    // Files merge alike; a later combinational DFF drops its sequential entry.
    let dir = temp_dir("seq");
    let paths = [
        write(&dir, "a.lib", SEQ),
        write(
            &dir,
            "b.lib",
            "library (b) { cell (DFF) { pin (A) { direction : input ; } } }",
        ),
    ];
    let (merged, seq) = load_liberty_with_seq(&paths).unwrap();
    assert_eq!(load_liberty(&paths).unwrap(), merged);
    assert_eq!(merged.get("DFF").unwrap().seq, None);
    assert!(!seq.contains_key("DFF") && seq.contains_key("LAT"));
    fs::remove_dir_all(&dir).unwrap();
}

// ---- Yosys ----

fn yosys_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/yosys")
        .join(name)
}

fn with_meta(path: &Path) -> (Design, SimMetadata) {
    let mut meta = SimMetadata::default();
    let design = parse_yosys_json_with_sim_meta(path, None, &mut meta).unwrap();
    (design, meta)
}

type Order = fn(&mut Vec<(&String, &Value)>);

/// [`v`] as JSON text, each object's keys in the order [`order`] gives.
fn json_text(v: &Value, order: Order, out: &mut String) {
    match v {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            order(&mut entries);
            out.push('{');
            for (i, (key, value)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::from(key.as_str()).to_string());
                out.push(':');
                json_text(value, order, out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_text(item, order, out);
            }
            out.push(']');
        }
        _ => out.push_str(&v.to_string()),
    }
}

#[test]
fn yosys_key_order_changes_neither_the_design_nor_the_meta() {
    let dir = temp_dir("order");
    let orders: [Order; 2] = [
        |e| e.reverse(),
        |e| {
            let half = e.len() / 2;
            e.rotate_left(half)
        },
    ];
    for (name, params) in [("01_alu_gates.json", true), ("02_counter_rtl.json", false)] {
        let path = yosys_fixture(name);
        let want = with_meta(&path);
        assert_eq!(!want.1.yosys_cell_params.is_empty(), params, "{name}");
        let json: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for (i, order) in orders.into_iter().enumerate() {
            let mut text = String::new();
            json_text(&json, order, &mut text);
            let moved = write(&dir, &format!("{i}-{name}"), text);
            assert_eq!(with_meta(&moved), want, "{name} order {i}");
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_repeated_module_name_keeps_only_the_last_definition() {
    let dir = temp_dir("dup");
    let not = r#""port_directions": {"A": "input", "Y": "output"}"#;
    let sub = format!(
        r#""sub": {{"ports": {{"i": {{"direction": "input", "bits": [2]}}}},
            "cells": {{"n": {{"type": "$not", {not}, "connections": {{"A": [2], "Y": [3]}},
                "parameters": {{"A_SIGNED": 0}}}}}}}}"#
    );
    let late = r#""late": {"ports": {"i": {"direction": "input", "bits": [2]}}}"#;
    let top = format!(
        r#""top": {{"ports": {{"b": {{"direction": "input", "bits": [2]}}}},
            "cells": {{"v": {{"type": "late", "connections": {{"i": [2]}}}},
                "w": {{"type": "$not", {not}, "connections": {{"A": [2], "Y": [5]}}}}}}}}"#
    );
    // Marked top, simulation parameters, a port offset, a leaf type and a
    // forward reference that only the replaced definition has.
    let replaced = r#""top": {"attributes": {"top": "00000000000000000000000000000001"},
        "ports": {"a": {"direction": "input", "bits": [2, 3], "offset": 4}},
        "cells": {"u": {"type": "sub", "connections": {"i": [2]}, "parameters": {"CLK_POLARITY": 1}},
            "x": {"type": "$xor", "port_directions": {"A": "input", "B": "input", "Y": "output"},
                "connections": {"A": [2], "B": [3], "Y": [3]}},
            "g": {"type": "ghost", "connections": {"i": [3]}}}}"#;
    let dup = write(
        &dir,
        "dup.json",
        format!(r#"{{"modules": {{{replaced}, {sub}, {top}, {late}}}}}"#),
    );
    let last = write(
        &dir,
        "last.json",
        format!(r#"{{"modules": {{{late}, {sub}, {top}}}}}"#),
    );
    let (design, meta) = with_meta(&dup);
    assert_eq!((&design, &meta), (&with_meta(&last).0, &with_meta(&last).1));
    let names: Vec<&str> = design.modules.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["late", "sub", "top", "$not"]);
    let tops: Vec<&str> = (design.top_modules.iter())
        .map(|&id| design.module(id).name.as_str())
        .collect();
    assert_eq!(tops, ["sub", "top"]);
    let keys: Vec<(&str, &str)> = (meta.yosys_cell_params.keys())
        .map(|(m, c)| (m.as_str(), c.as_str()))
        .collect();
    assert_eq!(keys, [("sub", "n")]);
    fs::remove_dir_all(&dir).unwrap();
}

fn gz(members: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for member in members {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(member).unwrap();
        out.extend(enc.finish().unwrap());
    }
    out
}

const GOOD: &str = r#"{"modules": {"m": {"ports": {"a": {"direction": "input", "bits": [2]}}}}}"#;

#[test]
fn a_yosys_read_ends_only_at_a_clean_end_of_input() {
    let dir = temp_dir("end");
    let want = parse_yosys_json(&write(&dir, "good.json", format!("{GOOD} \n\t")), None).unwrap();
    let read = |path: &Path| parse_yosys_json(path, None).map_err(|e| e.to_string());
    let not_netlist = |path: &Path| format!("{} is not a Yosys JSON netlist", path.display());
    let cannot_read = |path: &Path| format!("cannot read {}", path.display());

    for (i, tail) in ["x", "{}", GOOD, "0"].into_iter().enumerate() {
        let path = write(&dir, &format!("tail{i}.json"), format!("{GOOD}\n{tail}"));
        assert_eq!(read(&path), Err(not_netlist(&path)), "{tail}");
    }
    assert_eq!(
        read(&dir.join("missing.json")),
        Err(cannot_read(&dir.join("missing.json")))
    );

    // Bad UTF-8 in text the parser skips: a top-level key, an attribute, a
    // parameter and a wire field.
    let m = r#""m": {"ports": {"a": {"direction": "input", "bits": [2]}}"#;
    let bad: [&[u8]; 4] = [
        b"{\"creator\": \"ab\xffcd\", ",
        b"{\"modules\": {\"m\": {\"attributes\": {\"note\": \"\xc3\"}}, ",
        b"{\"modules\": {\"m\": {\"cells\": {\"c\": {\"type\": \"$x\", \"parameters\": {\"WIDTH\": \"\xe2\x82\"}}}}}, ",
        b"{\"modules\": {\"m\": {\"netnames\": {\"n\": {\"bits\": [2], \"x\": \"\xed\xa0\x80\"}}}}, ",
    ];
    for (i, head) in bad.into_iter().enumerate() {
        let mut bytes = head.to_vec();
        bytes.extend(format!(r#""end": {{"modules": {{{m}}}}}}}"#).bytes());
        let path = write(&dir, &format!("utf8-{i}.json"), bytes);
        assert_eq!(read(&path), Err(cannot_read(&path)), "{i}");
        let mut meta = SimMetadata::default();
        let err = parse_yosys_json_with_sim_meta(&path, None, &mut meta).unwrap_err();
        assert_eq!(err.to_string(), cannot_read(&path), "{i}");
    }

    // Characters cut by every read buffer, in skipped and kept text.
    let wide = "\u{20ac}".repeat(100_000) + "\u{e9}\u{1f600}";
    let text = format!(
        r#"{{"creator": "{wide}", "modules": {{"m": {{"attributes": {{"src": "{wide}:3.1"}}}}}}}}"#
    );
    let design = parse_yosys_json(&write(&dir, "wide.json", text), None).unwrap();
    let span = design.modules[0].source_span.as_ref().unwrap();
    assert_eq!((&*span.file, span.line), (Path::new(&wide), 3));

    // Through gzip: a damaged last member, a cut trailer or bytes after it.
    let ok = write(&dir, "ok.json.gz", gz(&[GOOD.as_bytes(), b"\n"]));
    assert_eq!(parse_yosys_json(&ok, None).unwrap(), want);
    let mut bad_crc = gz(&[GOOD.as_bytes(), b"\n"]);
    let n = bad_crc.len();
    bad_crc[n - 8] ^= 1;
    let mut cut = gz(&[GOOD.as_bytes()]);
    cut.truncate(cut.len() - 4);
    let mut junk = gz(&[GOOD.as_bytes()]);
    junk.extend(b"junk");
    for (name, bytes) in [("crc", bad_crc), ("cut", cut), ("junk", junk)] {
        let path = write(&dir, &format!("{name}.json.gz"), bytes);
        assert_eq!(read(&path), Err(cannot_read(&path)), "{name}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_failed_yosys_read_leaves_the_callers_meta_as_it_was() {
    let dir = temp_dir("meta");
    let mut before = SimMetadata::default();
    let old = HashMap::from([("CLK_POLARITY".into(), "1".into())]);
    (before.yosys_cell_params).insert(("old".into(), "c".into()), old);
    // A cell and a port of one name: the port's bit order is recorded last.
    let a = r#""a": {"ports": {"x": {"direction": "input", "bits": [2, 3], "offset": 3}},
        "cells": {"x": {"type": "$dff", "connections": {"CLK": [2]}, "parameters": {"CLK_POLARITY": 0}}}}"#;
    let failing = [
        (
            format!(r#"{{"modules": {{{a}, "b": {{"cells": {{"u": {{}}}}}}}}}}"#),
            None,
        ),
        (
            format!(r#"{{"modules": {{{a}, "b": {{"ports": [}}}}}}"#),
            None,
        ),
        (format!(r#"{{"modules": {{{a}}}}} trailing"#), None),
        (
            format!(r#"{{"modules": {{{a}}}, "x": "\u{{d800}}"}}"#),
            None,
        ),
        (format!(r#"{{"modules": {{{a}}}}}"#), Some("nope")),
    ];
    for (i, (text, top)) in failing.iter().enumerate() {
        let path = write(&dir, &format!("fail{i}.json"), text);
        let mut meta = before.clone();
        assert!(parse_yosys_json_with_sim_meta(&path, *top, &mut meta).is_err());
        assert_eq!(meta, before, "{i}");
    }
    let mut bytes = format!(r#"{{"modules": {{{a}}}, "x": ""#).into_bytes();
    bytes.extend(b"\xff\"}");
    let path = write(&dir, "fail-utf8.json", bytes);
    let mut meta = before.clone();
    assert!(parse_yosys_json_with_sim_meta(&path, None, &mut meta).is_err());
    assert_eq!(meta, before);

    let path = write(&dir, "ok.json", format!(r#"{{"modules": {{{a}}}}}"#));
    let mut meta = before.clone();
    parse_yosys_json_with_sim_meta(&path, None, &mut meta).unwrap();
    let port = HashMap::from([
        ("PORT_OFFSET".into(), "3".into()),
        ("PORT_UPTO".into(), "0".into()),
    ]);
    before
        .yosys_cell_params
        .insert(("a".into(), "x".into()), port);
    assert_eq!(meta, before);
    fs::remove_dir_all(&dir).unwrap();
}
