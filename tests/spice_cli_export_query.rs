//! Phase L3: scoped exports laid out on their own, \`export --spice\` and
//! \`--scope spice\`, end to end through the command line and the library.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use sililand::export::scope::{Scope, Subset, layout_compact};
use sililand::ir::{Design, DesignRef, ModuleId};
use sililand::phys::spef::load_spef;
use sililand::scene::Scene;
use sililand::schematic::layout_module_with_pg;
use sililand::spice::{
    SpiceCutReport, analyze_cut_with_spef, apply_spice_cut_to_schematic_clean, load_spice,
};
use sililand::sta::load_timing;
use sililand::tui::LoadConfig;

const VG: &str = "fixtures/synopsys/alu_syn.vg";
const LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const RPT: &str = "fixtures/synopsys/alu_timing.rpt";
const DECK: &str = "fixtures/synopsys/alu_path.sp";
const SPEF: &str = "fixtures/synopsys/alu.spef";
const DEF: &str = "fixtures/synopsys/alu_icc2.def";

/// The five path cells \`alu_path.sp\` instantiates.
const DECK_CELLS: [&str; 5] = [
    "U_OBUF_0",
    "u_alu/U5",
    "u_alu/U_MUX_0",
    "u_alu/u_add/0",
    "u_rf/U5",
];

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A new, empty directory for one test.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_l3_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .output()
        .unwrap()
}

/// \`export VG --lib LIB args -o out\`, which must succeed: its stdout.
fn export(args: &[&str], out: &Path) -> String {
    let o = sililand(&[&["export", VG, "--lib", LIB], args, &["-o", s(out)]].concat());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{args:?}: {err}");
    String::from_utf8(o.stdout).unwrap()
}

/// The instances an SVG draws, by the \`name : cell\` title of each box.
fn boxes(svg: &str) -> BTreeSet<&str> {
    (svg.split('>'))
        .filter_map(|t| t.split('<').next()?.split_once(" : "))
        .map(|(name, _)| name)
        .collect()
}

fn set<'a>(names: &[&'a str]) -> BTreeSet<&'a str> {
    names.iter().copied().collect()
}

/// \`export\` to an SVG: what it printed and the boxes it drew.
fn drawn(args: &[&str], dir: &Path) -> (String, BTreeSet<String>) {
    let out = dir.join("drawn.svg");
    let said = export(args, &out);
    let svg = fs::read_to_string(&out).unwrap();
    let names = boxes(&svg).into_iter().map(str::to_string).collect();
    (said, names)
}

fn names(drawn: &BTreeSet<String>) -> BTreeSet<&str> {
    drawn.iter().map(String::as_str).collect()
}

/// Runs the refused \`export args -o\` to a new file, which stays missing, and
/// over an existing one, which keeps its contents; the error of the second.
fn refused(args: &[&str], dir: &Path, ext: &str) -> String {
    let new = dir.join(format!("new.{ext}"));
    let kept = dir.join(format!("kept.{ext}"));
    fs::write(&kept, "keep").unwrap();
    let mut err = String::new();
    for out in [&new, &kept] {
        let o = sililand(&[&["export"], args, &["-o", s(out)]].concat());
        err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(!o.status.success(), "{args:?} succeeded");
    }
    assert!(!new.exists(), "{args:?} created {}", new.display());
    assert_eq!(fs::read_to_string(&kept).unwrap(), "keep", "{args:?}");
    err
}

fn alu() -> (Design, ModuleId, SpiceCutReport) {
    let config = LoadConfig {
        paths: vec![root().join(VG)],
        lib: vec![root().join(LIB)],
        ..LoadConfig::default()
    };
    let design = config.load().unwrap();
    let top = design.primary_top().unwrap();
    let deck = load_spice(&root().join(DECK)).unwrap();
    let spef = load_spef(&root().join(SPEF)).unwrap();
    let report = analyze_cut_with_spef(&deck, &design, top, Some(&spef), 0.15);
    (design, top, report)
}

/// The instances and ports a scene draws.
fn objects(scene: &Scene) -> HashSet<DesignRef> {
    (scene.items.iter())
        .filter_map(|it| it.design_ref)
        .filter(|r| matches!(r, DesignRef::Instance(..) | DesignRef::Port(..)))
        .collect()
}

/// A top module of \`n\` cells all reading one net, \`w\`, past the size a
/// whole schematic draws.
fn fanout(dir: &Path, n: usize) -> PathBuf {
    let mut src = String::from("module leaf(input a);\nendmodule\n");
    src.push_str("module top(input clk);\n  wire w;\n  assign w = clk;\n");
    for i in 0..n {
        src.push_str(&format!("  leaf u{i} (.a(w));\n"));
    }
    src.push_str("endmodule\n");
    let path = dir.join("fanout.v");
    fs::write(&path, src).unwrap();
    path
}

#[test]
fn every_scope_lays_out_on_its_own_in_svg_and_png() {
    let dir = tmp("scopes");
    let (whole, all) = drawn(&[], &dir);
    assert!(whole.starts_with("Exported alu_top to "), "{whole}");
    assert_eq!(all.len(), 27);
    let cases: [(&[&str], &str, &[&str]); 4] = [
        (
            &["--timing", RPT, "--scope", "path", "--path", "2"],
            "alu_top: instr[28] -> result_out[0]",
            &[
                "U_OBUF_0",
                "u_alu/U5",
                "u_alu/U6",
                "u_alu/U_MUX_0",
                "u_alu/U_MUX_1",
                "u_dec/U0",
                "u_rf/U3",
                "u_rf/U4",
            ],
        ),
        (
            &["--scope", "cone", "--select", "u_rf/U_REG_0"],
            "alu_top: cone of u_rf/U_REG_0",
            &[],
        ),
        (
            &["--scope", "selection", "--select", "op_a[0]"],
            "alu_top: op_a[0] (+1 more loads)",
            &["u_alu/U0", "u_alu/U2", "u_alu/u_add/0", "u_rf/U5"],
        ),
        (
            &["--spice", DECK, "--spef", SPEF, "--scope", "spice"],
            "alu_top: SPICE deck",
            &[],
        ),
    ];
    for (args, title, cells) in cases {
        let out = dir.join("scoped.svg");
        let said = export(args, &out);
        assert!(said.starts_with(&format!("Exported {title} to ")), "{said}");
        let svg = fs::read_to_string(&out).unwrap();
        let drew = boxes(&svg);
        assert!(drew.len() < all.len(), "{args:?}: {drew:?}");
        if !cells.is_empty() {
            assert_eq!(drew, set(cells), "{args:?}");
        }
        let png = dir.join("scoped.png");
        let said = export(args, &png);
        assert!(said.starts_with(&format!("Exported {title} to ")), "{said}");
        assert!(said.contains(" px, "), "{said}");
        assert!(fs::read(&png).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
    }
    // The cone leaves out what neither feeds nor reads the register.
    let (_, cone) = drawn(&["--scope", "cone", "--select", "u_rf/U_REG_0"], &dir);
    assert_eq!(all.difference(&cone).collect::<Vec<_>>(), ["u_rf/U2"]);
    // The deck, its 1-hop neighbours on its cut nets and the badges.
    let spice = ["--spice", DECK, "--spef", SPEF, "--scope", "spice"];
    let out = dir.join("spice.svg");
    export(&spice, &out);
    let svg = fs::read_to_string(&out).unwrap();
    let drew = boxes(&svg);
    assert!(drew.is_superset(&set(&DECK_CELLS)), "{drew:?}");
    for cell in ["u_alu/U0", "u_alu/U2", "u_alu/U3", "u_rf/U3", "u_alu/U6"] {
        assert!(drew.contains(cell), "{cell}: {drew:?}");
    }
    assert!(
        !drew.contains("u_rf/U2") && !drew.contains("u_dec/U3"),
        "{drew:?}"
    );
    assert!(svg.contains(">[CUT]<") && svg.contains("ΔC"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_select_error_is_one_line() {
    let dir = tmp("select");
    for (args, line) in [
        (
            ["--scope", "selection", "--select", "nope"],
            "Error: --select nope: no instance, port, net or pin of that name in alu_top\n",
        ),
        (
            ["--scope", "cone", "--select", "u_rf/U_REG_0/ZZ"],
            "Error: --select u_rf/U_REG_0/ZZ: u_rf/U_REG_0 has no pin ZZ\n",
        ),
    ] {
        let err = refused(&[&[VG, "--lib", LIB], &args[..]].concat(), &dir, "svg");
        assert_eq!(err, line);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_bit_select_narrows_a_cone_to_its_bit() {
    let dir = tmp("bit");
    let (said, bit) = drawn(&["--scope", "cone", "--select", "instr[28]"], &dir);
    assert!(
        said.starts_with("Exported alu_top: cone of instr[28] to "),
        "{said}"
    );
    let (_, bus) = drawn(&["--scope", "cone", "--select", "instr"], &dir);
    assert!(
        bit.is_subset(&bus) && bit.len() < bus.len(),
        "{bit:?} {bus:?}"
    );
    assert!(names(&bit).contains("u_dec/U0") && !names(&bit).contains("u_dec/U1"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_compact_scope_draws_part_of_a_module_too_large_to_draw() {
    let dir = tmp("huge");
    let fan = fanout(&dir, 50_001);
    let run = |args: &[&str], out: &Path| {
        sililand(&[&["export", s(&fan)], args, &["-o", s(out)]].concat())
    };
    let out = dir.join("w.svg");
    let o = run(&["--scope", "selection", "--select", "w"], &out);
    let said = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(
        said.starts_with("Exported top: w (+49998 more loads) to "),
        "{said}"
    );
    let svg = fs::read_to_string(&out).unwrap();
    assert_eq!(boxes(&svg), set(&["u0", "u1", "u2"]));
    let png = dir.join("u7.png");
    let o = run(&["--scope", "selection", "--select", "u7"], &png);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(fs::read(&png).unwrap().starts_with(b"\x89PNG"));
    // A scope as large as the module is refused before anything is written.
    let out = dir.join("cone.svg");
    let o = run(&["--scope", "cone", "--select", "clk"], &out);
    assert!(!o.status.success());
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "Error: --scope keeps 50003 objects of top, more than the 50000 a schematic draws: \
         narrow it\n"
    );
    assert!(!out.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn keep_coords_cuts_the_same_spice_scope_from_the_whole_module() {
    let (design, top, report) = alu();
    let whole = layout_module_with_pg(&design, top, false);
    for show_context in [true, false] {
        let scope = Scope::Spice {
            report: &report,
            show_context,
        };
        let (compact, _) = layout_compact(&design, top, scope, None, false, true).unwrap();
        let mut cut = whole.clone();
        Subset::new(&design, top, scope).filter(&mut cut).unwrap();
        assert_eq!(
            objects(&compact),
            objects(&cut),
            "show_context {show_context}"
        );
        // The output port \`result_out[0]\` the cut leaves out comes with it.
        let ports: Vec<_> = (report.nets.iter().flat_map(|n| &n.excluded_ports))
            .map(|&p| DesignRef::Port(top, p))
            .collect();
        assert_eq!(ports.len(), 1);
        assert_eq!(objects(&compact).contains(&ports[0]), show_context);
    }
    let dir = tmp("keep");
    for extra in [&[][..], &["--no-side-loads"][..]] {
        let args = [&["--spice", DECK, "--scope", "spice"], extra].concat();
        let (_, compact) = drawn(&args, &dir);
        let (said, kept) = drawn(&[&args[..], &["--keep-coords"]].concat(), &dir);
        assert!(said.starts_with("Exported alu_top to "), "{said}");
        assert_eq!(compact, kept, "{extra:?}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn no_side_loads_draws_the_deck_and_the_path_alone() {
    let dir = tmp("alone");
    let out = dir.join("deck.svg");
    export(
        &["--spice", DECK, "--scope", "spice", "--no-side-loads"],
        &out,
    );
    let svg = fs::read_to_string(&out).unwrap();
    assert_eq!(boxes(&svg), set(&DECK_CELLS));
    // A cut net with one pin left still shows, as a stub, its name and badge.
    for label in [">rs1[0]<", ">op_b[0]<", ">result_out[0]<"] {
        assert!(svg.contains(label), "{label}");
    }
    assert_eq!(svg.matches(">[CUT]<").count(), 10);
    let path = ["--timing", RPT, "--scope", "path", "--path", "2"];
    let (_, beside) = drawn(&path, &dir);
    let (_, alone) = drawn(&[&path[..], &["--no-side-loads"]].concat(), &dir);
    let stages = set(&["U_OBUF_0", "u_alu/U5", "u_alu/U_MUX_0", "u_dec/U0"]);
    assert_eq!(names(&alone), stages);
    assert!(names(&beside).is_superset(&stages) && beside.len() == 8);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_spice_overlay_stays_on_the_page() {
    let (design, top, report) = alu();
    let inside = |scene: &Scene| {
        let mut items = scene.items.iter().filter_map(|it| it.try_bounds());
        items.all(|b| scene.bounds.union(b) == scene.bounds)
    };
    // The whole module: the overlay grows the bounds as it pushes.
    let mut whole = layout_module_with_pg(&design, top, false);
    apply_spice_cut_to_schematic_clean(&mut whole, &report, true, true);
    assert!(inside(&whole));
    // A compact scope and one cut from the whole module, finished after it.
    let scope = Scope::Cone(
        sililand::export::scope::select(&design, top, "u_rf/U5").unwrap(),
        sililand::schematic::ConeDir::Both,
        sililand::schematic::ConeOptions::default(),
    );
    let (mut compact, subset) = layout_compact(&design, top, scope, None, false, true).unwrap();
    apply_spice_cut_to_schematic_clean(&mut compact, &report, true, true);
    subset.finish(&mut compact);
    assert!(inside(&compact));
    let mut cut = layout_module_with_pg(&design, top, false);
    let subset = Subset::new(&design, top, scope);
    subset.filter(&mut cut).unwrap();
    apply_spice_cut_to_schematic_clean(&mut cut, &report, true, true);
    subset.finish(&mut cut);
    assert!(inside(&cut));
    // On the command line, the whole module with the deck's badges.
    let dir = tmp("page");
    let out = dir.join("all.svg");
    let said = export(&["--spice", DECK], &out);
    assert!(said.starts_with("Exported alu_top to "), "{said}");
    let svg = fs::read_to_string(&out).unwrap();
    assert_eq!(boxes(&svg).len(), 27);
    assert!(svg.contains(">[CUT]<"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_spice_deck_is_an_input_export_will_not_overwrite() {
    let dir = tmp("overwrite");
    let deck = dir.join("deck.sp");
    let bytes = fs::read(root().join(DECK)).unwrap();
    fs::write(&deck, &bytes).unwrap();
    let canonical = dir.join(".").join("deck.sp");
    for out in [&deck, &canonical] {
        let o = sililand(&[
            "export",
            VG,
            "--lib",
            LIB,
            "--spice",
            s(&deck),
            "-o",
            s(out),
        ]);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success());
        assert!(
            err.contains("names an input file; export to a new file"),
            "{err}"
        );
        assert_eq!(fs::read(&deck).unwrap(), bytes);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn spice_options_are_refused_before_anything_is_written() {
    let dir = tmp("refused");
    let alu = [VG, "--lib", LIB];
    let nothing = dir.join("nothing.sp");
    fs::write(&nothing, "* nothing here\nXghost a b NO_SUCH_CELL\n.end\n").unwrap();
    for (args, ext, message) in [
        (
            &["--scope", "spice"][..],
            "svg",
            "--scope spice does not apply without --spice",
        ),
        (
            &["--keep-coords"],
            "svg",
            "--keep-coords does not apply without --scope path, cone, selection or spice",
        ),
        (
            &["--no-side-loads"],
            "svg",
            "--no-side-loads does not apply without --scope path or --scope spice",
        ),
        (
            &["--scope", "cone", "--select", "clk", "--no-side-loads"],
            "svg",
            "--no-side-loads does not apply without --scope path or --scope spice",
        ),
        (
            &["--spice", DECK, "--mode", "pnr"],
            "svg",
            "--spice does not apply with --mode pnr",
        ),
        (
            &["--spice", DECK, "--mode", "pnr"],
            "def",
            "--spice does not apply to DEF output (-o *.def)",
        ),
        (
            &["--spice", s(&nothing), "--scope", "spice"],
            "png",
            "--scope keeps nothing drawn in alu_top",
        ),
    ] {
        let err = refused(&[&alu[..], args].concat(), &dir, ext);
        assert!(err.contains(message), "{args:?}: {err}");
        assert_eq!(err.lines().count(), 1, "{args:?}: {err}");
    }
    let err = refused(
        &[&alu[..], &["--spice", "no/such/deck.sp"]].concat(),
        &dir,
        "svg",
    );
    assert!(
        err.starts_with("Error: cannot open SPICE deck no/such/deck.sp"),
        "{err}"
    );
    let cut = ["--cross-section", "56,14.125,32,40.375"];
    for args in [
        &[DEF, "--spice", DECK][..],
        &[&[DEF, "--spice", DECK][..], &cut].concat(),
    ] {
        let err = refused(args, &dir, "svg");
        assert!(
            err.contains("--spice does not apply to the layout"),
            "{err}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

// ---- query --spice-cut ------------------------------------------------------

/// \`query VG --lib LIB args\`: its exit code, stdout and stderr.
fn query(args: &[&str]) -> (i32, String, String) {
    let o = sililand(&[&["query", VG, "--lib", LIB], args].concat());
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    (
        o.status.code().unwrap(),
        String::from_utf8(o.stdout).unwrap(),
        err,
    )
}

/// \`query --format json\`, which must answer.
fn answer(args: &[&str]) -> Value {
    let (code, out, err) = query(&[args, &["--format", "json"]].concat());
    assert_eq!(code, 0, "{args:?}: {err}");
    serde_json::from_str(&out).unwrap()
}

fn cut_net<'v>(v: &'v Value, name: &str) -> &'v Value {
    let nets = v["cut_nets"].as_array().unwrap();
    nets.iter().find(|n| n["net"] == name).unwrap()
}

#[test]
fn spice_cut_answers_the_same_bytes_every_run() {
    let full = [
        "--spice-cut",
        DECK,
        "--spef",
        SPEF,
        "--timing",
        RPT,
        "--path",
        "2",
    ];
    for args in [&full[..2], &full[..]] {
        for format in ["text", "json"] {
            let args = [args, &["--format", format]].concat();
            let (code, first, err) = query(&args);
            assert_eq!(code, 0, "{args:?}: {err}");
            for _ in 0..3 {
                assert_eq!(query(&args).1, first, "{args:?}");
            }
        }
    }
}

#[test]
fn spice_cut_names_the_deck_its_cells_and_the_nets_it_cuts() {
    let v = answer(&["--spice-cut", DECK]);
    assert_eq!(v["deck_path"], DECK);
    assert_eq!(v["module"], "alu_top");
    assert!(
        v["title"]
            .as_str()
            .unwrap()
            .starts_with("* alu_path.sp -- ")
    );
    let include = json!([{"path": "mini_cells.sp", "corner": null, "line": 13}]);
    assert_eq!(v["includes"], include);
    let cells: Vec<&str> = (v["included_instances"].as_array().unwrap().iter())
        .map(|x| x["instance"].as_str().unwrap())
        .collect();
    assert_eq!(
        cells,
        [
            "u_rf/U5",
            "u_alu/u_add/0",
            "u_alu/U_MUX_0",
            "u_alu/U5",
            "U_OBUF_0"
        ]
    );
    let first = json!({
        "name": "Xu_rf/U5", "subckt": "MUX2_X1", "instance": "u_rf/U5",
        "cell_mismatch": false, "line": 39
    });
    assert_eq!(v["included_instances"][0], first);
    assert_eq!(v["unmatched_instances"], json!([]));
    // Without --spef and --timing: no rows to judge, no path to cover.
    assert_eq!(v["cap_deltas"], json!([]));
    assert_eq!(v["timing_path_coverage"], Value::Null);
    let nets: Vec<&str> = (v["cut_nets"].as_array().unwrap().iter())
        .map(|n| n["net"].as_str().unwrap())
        .collect();
    assert_eq!(nets.len(), 11);
    assert!(nets.is_sorted(), "{nets:?}");
    let op_a = cut_net(&v, "op_a[0]");
    let loads = json!([
        {"instance": "u_alu/U0", "pin": "A"},
        {"instance": "u_alu/U2", "pin": "A"},
        {"instance": "u_alu/U3", "pin": "A1"}
    ]);
    assert_eq!(op_a["excluded_loads"], loads);
    assert!((op_a["missing_pin_cap_ff"].as_f64().unwrap() - 4.8).abs() < 1e-9);
    assert_eq!(op_a["on_timing_path"], Value::Null);
    let out = cut_net(&v, "result_out[0]");
    assert_eq!(out["excluded_ports"], json!(["result_out"]));
    assert_eq!(
        (&out["has_source"], &out["excluded_loads"]),
        (&json!(false), &json!([]))
    );
    let op = cut_net(&v, "alu_op[0]");
    assert_eq!(op["has_source"], true);
    assert_eq!(
        op["excluded_drivers"],
        json!([{"instance": "u_dec/U0", "pin": "Y"}])
    );
}

#[test]
fn spice_cut_judges_caps_against_spef_and_covers_a_timing_path() {
    let v = answer(&[
        "--spice-cut",
        DECK,
        "--spef",
        SPEF,
        "--timing",
        RPT,
        "--path",
        "2",
    ]);
    let rows: Vec<(&str, &str)> = (v["cap_deltas"].as_array().unwrap().iter())
        .map(|c| (c["net"].as_str().unwrap(), c["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        rows,
        [
            ("alu_op[0]", "missing_cap"),
            ("alu_result[0]", "ok"),
            ("op_a[0]", "under_extracted"),
            ("op_b[0]", "ok"),
            ("rs1[0]", "ok"),
            ("result_out[0]", "over_extracted"),
        ]
    );
    let op_a = json!({
        "net": "op_a[0]", "spef_cap_ff": 26.0, "deck_cap_ff": 18.0, "delta_ff": 8.0,
        "status": "under_extracted", "missing_res": false, "spef_line": 152,
        "deck_line": 47, "on_timing_path": false
    });
    assert_eq!(v["cap_deltas"][2], op_a);
    assert_eq!(v["cap_deltas"][0]["on_timing_path"], true);
    let coverage = json!({
        "path": 2, "startpoint": "instr[28]", "endpoint": "result_out[0]", "slack_ns": 1.15,
        "cells": 4, "cells_in_deck": 3, "nets": 5, "nets_in_deck": 4,
        "missing_cells": ["u_dec/U0"]
    });
    assert_eq!(v["timing_path_coverage"], coverage);
    assert_eq!(cut_net(&v, "alu_op[0]")["on_timing_path"], true);
    assert_eq!(cut_net(&v, "op_a[0]")["on_timing_path"], false);
    // --timing alone covers the worst path, numbered as the report lists it.
    let report = load_timing(&root().join(RPT)).unwrap();
    let worst = (report.paths.iter().enumerate())
        .min_by(|a, b| a.1.slack_ns.total_cmp(&b.1.slack_ns))
        .unwrap();
    let v = answer(&["--spice-cut", DECK, "--timing", RPT]);
    assert_eq!(v["timing_path_coverage"]["path"], worst.0 + 1);
    assert_eq!(v["timing_path_coverage"]["slack_ns"], worst.1.slack_ns);
    // It starts and ends at u_rf/U_REG_0, which counts once.
    assert_eq!(v["timing_path_coverage"]["startpoint"], "u_rf/U_REG_0");
    assert_eq!(v["timing_path_coverage"]["cells"], 6);
    let missing = json!(["u_rf/U3", "u_rf/U_REG_0"]);
    assert_eq!(v["timing_path_coverage"]["missing_cells"], missing);
    assert_eq!(v["cap_deltas"], json!([]));
    // The same answer as readable lines.
    let args = [
        "--spice-cut",
        DECK,
        "--spef",
        SPEF,
        "--timing",
        RPT,
        "--path",
        "2",
    ];
    let (_, text, _) = query(&args);
    for line in [
        "cut nets     11\n",
        "  op_a[0] (missing pin cap 4.8 fF)\n    load   u_alu/U0/A\n",
        "    port   result_out\n",
        "cap deltas   6\n",
        "  op_a[0] spef 26 fF, deck 18 fF, delta 8 fF: under_extracted\n",
        "timing path  2: instr[28] -> result_out[0], slack 1.15 ns\n",
        "  cells      3 of 4 in the deck\n  nets       4 of 5 in the deck\n",
        "  missing    u_dec/U0\n",
    ] {
        assert!(text.contains(line), "{line:?} in\n{text}");
    }
}

#[test]
fn an_unvalued_deck_cap_comes_after_the_judged_rows_as_null() {
    let dir = tmp("unvalued");
    let deck = dir.join("unvalued.sp");
    let text = fs::read_to_string(root().join(DECK)).unwrap();
    fs::write(
        &deck,
        text.replace(".TRAN 1p 2n", "C_ob2 op_b[0] 0\n.TRAN 1p 2n"),
    )
    .unwrap();
    let v = answer(&["--spice-cut", s(&deck), "--spef", SPEF]);
    let rows = v["cap_deltas"].as_array().unwrap();
    let last = rows.last().unwrap();
    assert_eq!(last["net"], "op_b[0]");
    for key in ["deck_cap_ff", "delta_ff", "status"] {
        assert_eq!(last[key], Value::Null, "{key}");
    }
    assert!(
        rows[..rows.len() - 1]
            .iter()
            .all(|c| c["status"].is_string())
    );
    let (_, text, _) = query(&["--spice-cut", s(&deck), "--spef", SPEF]);
    assert!(
        text.contains("  op_b[0] spef 29 fF, deck - fF, delta - fF: -"),
        "{text}"
    );
    // A deck naming no instance of the design is still an answer.
    fs::write(&deck, "* nothing here\nXghost a b NO_SUCH_CELL\n.end\n").unwrap();
    let v = answer(&["--spice-cut", s(&deck)]);
    let ghost = json!([{"name": "Xghost", "subckt": "NO_SUCH_CELL", "line": 2}]);
    assert_eq!(v["unmatched_instances"], ghost);
    assert_eq!(
        (&v["included_instances"], &v["cut_nets"]),
        (&json!([]), &json!([]))
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn spice_cut_options_are_refused_with_exit_2() {
    let refused = |args: &[&str], said: &str| {
        let (code, out, err) = query(args);
        assert_eq!((code, out.as_str()), (2, ""), "{args:?}: {err}");
        assert!(err.contains(said), "{args:?}: {err}");
    };
    let modes: [&[&str]; 4] = [
        &["--cone", "u_rf/U5"],
        &["--search", "u_*"],
        &["--stats"],
        &["--info", "u_rf/U5"],
    ];
    let options: [&[&str]; 4] = [
        &["--spef", SPEF],
        &["--timing", RPT],
        &["--path", "1"],
        &["--cap-tol", "0.1"],
    ];
    for mode in modes {
        for option in options {
            refused(&[mode, option].concat(), "cannot be used with");
        }
    }
    let cut = ["--spice-cut", DECK];
    refused(
        &[&cut[..], &["--limit", "5"]].concat(),
        "cannot be used with",
    );
    refused(&[&cut[..], &["--stats"]].concat(), "cannot be used with");
    refused(&["--spef", SPEF], "required arguments were not provided");
    refused(&[&cut[..], &["--path", "2"]].concat(), "--timing <FILE>");
    for (n, said) in [
        ("0", "--path 0: expected 1 to 3"),
        ("4", "--path 4: expected 1 to 3"),
    ] {
        refused(&[&cut[..], &["--timing", RPT, "--path", n]].concat(), said);
    }
    for tol in ["NaN", "-0.1", "inf"] {
        let said = format!("expected a relative tolerance of 0 or more, got {tol}");
        refused(&[&cut[..], &["--cap-tol", tol]].concat(), &said);
    }
    refused(
        &["--spice-cut", "no/such/deck.sp"],
        "cannot open SPICE deck no/such/deck.sp",
    );
    let o = sililand(&["query", DEF, "--spice-cut", DECK]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2));
    assert!(err.contains("not a GDSII, DEF or OASIS layout"), "{err}");
    // A name not there is still exit 1, said of the option asked.
    let (code, _, err) = query(&["--cone", "u_rf/U_REG_0/ZZ"]);
    assert_eq!(code, 1);
    assert_eq!(
        err,
        "error: --cone u_rf/U_REG_0/ZZ: u_rf/U_REG_0 has no pin ZZ\n"
    );
}
