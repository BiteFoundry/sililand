//! Phase J T2A: a timing report checked against itself, its design and a
//! reference report (`sililand verify`), on the public ALU fixtures.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sililand::ir::{Design, HierarchyPath};
use sililand::phys::{PdkPreset, PhysicalLayout, load_def_unindexed};
use sililand::schematic::layout_module;
use sililand::sta::{
    Category, Finding, ReportParity, ResolveDetail, Severity, Target, TimingAudit, TimingReport,
    VerifyOptions, apply_timing_to_schematic, diff_timing_reports, parse_timing_with_audit,
    verify_path_parity, verify_report_parity,
};
use sililand::tui::LoadConfig;
use sililand::verilog::{ParseOptions, parse_verilog};

const TIMING: &str = "fixtures/synopsys/alu_timing.rpt";
const CTS_TIMING: &str = "fixtures/synopsys/alu_cts_timing.rpt";
const VG: &str = "fixtures/synopsys/alu_syn.vg";
const LIB: &str = "fixtures/synopsys/mini_stdcell.lib";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn text(rel: &str) -> String {
    fs::read_to_string(root().join(rel)).unwrap()
}

/// A directory of this test run's own, removed with its files when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("pt_parity_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .output()
        .unwrap()
}

fn synth() -> Design {
    LoadConfig {
        paths: vec![root().join(VG)],
        lib: vec![root().join(LIB)],
        ..LoadConfig::default()
    }
    .load()
    .unwrap()
}

fn hier() -> Design {
    let opts = ParseOptions {
        paths: vec![root().join("fixtures/verilog/02_alu_hier.v")],
        ..Default::default()
    };
    parse_verilog(&opts).unwrap()
}

fn layout(rel: &str) -> PhysicalLayout {
    load_def_unindexed(&root().join(rel), None, PdkPreset::Sky130).unwrap()
}

struct Targets {
    synth: Design,
    hier: Design,
    icc2: PhysicalLayout,
    sky: PhysicalLayout,
}

impl Targets {
    fn load() -> Self {
        Self {
            synth: synth(),
            hier: hier(),
            icc2: layout("fixtures/synopsys/alu_icc2.def"),
            sky: layout("fixtures/layout/alu_sky130.def"),
        }
    }

    fn synth(&self) -> Target<'_> {
        let top = self.synth.primary_top().unwrap();
        Target::Design {
            name: "alu_syn.vg",
            design: &self.synth,
            top,
        }
    }

    fn all(&self) -> Vec<Target<'_>> {
        let top = self.hier.primary_top().unwrap();
        vec![
            self.synth(),
            Target::Design {
                name: "02_alu_hier.v",
                design: &self.hier,
                top,
            },
            Target::Layout {
                name: "alu_icc2.def",
                phys: &self.icc2,
            },
            Target::Layout {
                name: "alu_sky130.def",
                phys: &self.sky,
            },
        ]
    }
}

fn parse(src: &str) -> (TimingReport, TimingAudit) {
    let (report, _, audit) = parse_timing_with_audit(src, "t.rpt").unwrap();
    (report, audit)
}

fn check(src: &str, targets: &[Target<'_>], opts: VerifyOptions) -> ReportParity {
    let (report, audit) = parse(src);
    verify_report_parity(&report, Some(&audit), targets, None, opts, None)
}

fn errors(p: &ReportParity) -> Vec<&Finding> {
    let paths = p.paths.iter().flat_map(|x| &x.findings);
    let reference = p.reference.iter().flat_map(|r| &r.findings);
    (p.findings.iter().chain(paths).chain(reference))
        .filter(|f| f.severity == Severity::Error)
        .collect()
}

/// `src` with `from` replaced by `to` on the one line containing `on`.
fn on_line(src: &str, on: &str, from: &str, to: &str) -> String {
    let mut hit = 0;
    let lines: Vec<String> = (src.lines())
        .map(|l| {
            if l.contains(on) {
                hit += 1;
                assert!(l.contains(from), "{l:?} lacks {from:?}");
                l.replacen(from, to, 1)
            } else {
                l.to_string()
            }
        })
        .collect();
    assert_eq!(hit, 1, "{on:?} is on {hit} lines");
    lines.join("\n") + "\n"
}

/// The second path of `alu_timing.rpt` (input port to output port) alone,
/// under the report's banner.
fn port_path(src: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let start = (lines.iter())
        .position(|l| l.contains("Startpoint: instr[28]"))
        .unwrap();
    let end = (lines.iter())
        .position(|l| l.contains("Startpoint: u_rf/U_REG_1"))
        .unwrap();
    let head = (lines.iter())
        .position(|l| l.contains("Startpoint:"))
        .unwrap();
    (lines[..head].iter().chain(&lines[start..end]))
        .map(|l| format!("{l}\n"))
        .collect()
}

#[test]
fn fixture_paths_report_no_mismatch_on_every_target() {
    let t = Targets::load();
    for (rel, paths) in [(TIMING, 3), (CTS_TIMING, 2)] {
        let p = check(&text(rel), &t.all(), VerifyOptions::default());
        assert_eq!(p.errors, 0, "{rel}: {:#?}", errors(&p));
        assert_eq!(p.paths.len(), paths, "{rel}");
        for path in &p.paths {
            assert!(path.checked > 0 && path.unchecked == 0, "{rel}: {path:?}");
            assert_eq!(path.projections.len(), 4, "{rel}");
            assert!(path.projections.iter().all(|x| x.clock.is_none()));
        }
        // The synthesized netlist names every data row exactly.
        for path in &p.paths {
            let syn = &path.projections[0];
            assert_eq!(syn.exact, syn.rows.len(), "{rel}: {syn:?}");
        }
    }
}

#[test]
fn net_rows_never_resolve_as_exact_leaves_and_def_aliases_are_named() {
    let t = Targets::load();
    let p = check(&text(TIMING), &t.all(), VerifyOptions::default());
    let detail = |path: usize, target: usize, point: &str| {
        let rows = &p.paths[path].projections[target].rows;
        let row = rows.iter().find(|r| r.point == point);
        row.unwrap_or_else(|| panic!("{point} in {rows:?}")).detail
    };
    // In the RTL the net belongs to u_alu: only its owner matches.
    assert_eq!(detail(0, 1, "u_alu/n1"), ResolveDetail::WrongKindNetToCell);
    assert_eq!(detail(0, 0, "u_alu/n1"), ResolveDetail::ExactNet);
    assert_eq!(detail(1, 2, "result_out[0]"), ResolveDetail::DefPinAlias);
    assert_eq!(
        detail(1, 3, "result_out[0]"),
        ResolveDetail::DefPinAliasConflict
    );
    assert_eq!(detail(1, 2, "U_OBUF_0/A"), ResolveDetail::Unmatched);
    assert_eq!(detail(0, 2, "op_a[0]"), ResolveDetail::BusStripped);
    let icc2 = &p.paths[1].projections[2];
    assert_eq!((icc2.exact, icc2.projected, icc2.missing), (2, 9, 2));
}

#[test]
fn verify_and_the_overlay_resolve_rows_alike_without_a_scene() {
    let t = Targets::load();
    let (report, audit) = parse(&text(TIMING));
    let design = &t.synth;
    let top = design.primary_top().unwrap();
    for (i, path) in report.paths.iter().enumerate() {
        // No scene is built for the check.
        let parity = verify_path_parity(
            path,
            audit.paths.get(i),
            &[t.synth()],
            VerifyOptions::default(),
        );
        assert!(parity.findings.is_empty(), "{:?}", parity.findings);
        let mut scene = layout_module(design, top);
        let root = HierarchyPath::default();
        let s =
            apply_timing_to_schematic(&mut scene, design, top, &root, Some(&report), i, None, true);
        for row in &parity.projections[0].rows {
            let drawn = s.resolved.iter().find(|r| r.raw_point == row.point);
            let drawn = drawn.unwrap_or_else(|| panic!("{} not drawn", row.point));
            assert_eq!(drawn.detail, row.detail, "{}", row.point);
        }
        assert_eq!(s.exact, parity.projections[0].exact);
    }
}

#[test]
fn strict_counts_projections_and_include_clock_leaves_the_math_alone() {
    let t = Targets::load();
    let src = text(TIMING);
    let strict = VerifyOptions {
        strict: true,
        ..VerifyOptions::default()
    };
    assert_eq!(check(&src, &[t.synth()], strict).errors, 0);
    let icc2 = [Target::Layout {
        name: "alu_icc2.def",
        phys: &t.icc2,
    }];
    let p = check(&src, &icc2, strict);
    let errs = errors(&p);
    assert!(
        errs.iter().any(|f| f.message.contains("macro differs")),
        "{errs:#?}"
    );
    assert!(
        errs.iter()
            .any(|f| f.detail == Some(ResolveDetail::Unmatched))
    );
    assert!(
        !errs
            .iter()
            .any(|f| f.detail == Some(ResolveDetail::DefPinAlias))
    );
    assert_eq!(check(&src, &icc2, VerifyOptions::default()).errors, 0);

    let plain = check(&src, &t.all(), VerifyOptions::default());
    let clock = VerifyOptions {
        include_clock: true,
        ..VerifyOptions::default()
    };
    let with_clock = check(&src, &t.all(), clock);
    for (a, b) in plain.paths.iter().zip(&with_clock.paths) {
        assert_eq!((a.checked, a.unchecked), (b.checked, b.unchecked));
        for (x, y) in a.projections.iter().zip(&b.projections) {
            assert_eq!(
                (x.exact, x.projected, x.missing),
                (y.exact, y.projected, y.missing)
            );
            assert!(x.clock.is_none() && y.clock.is_some());
        }
    }
    // The launch clock pin of the first path, counted apart.
    assert_eq!(with_clock.paths[0].projections[0].clock, Some([3, 0, 0]));
    assert_eq!(with_clock.errors, 0);
}

#[test]
fn one_wrong_pin_cell_or_net_is_one_error() {
    let t = Targets::load();
    let src = text(TIMING);
    let at = |src: &str| {
        let p = check(src, &[t.synth()], VerifyOptions::default());
        let errs: Vec<Finding> = errors(&p).into_iter().cloned().collect();
        assert_eq!(errs.len(), 1, "{errs:#?}");
        errs.into_iter().next().unwrap()
    };
    let wide = "U5/A (MUX2_X1)           ";
    let f = at(&on_line(
        &src,
        "u_rf/U5/A (MUX2_X1)",
        wide,
        "U5/NO_SUCH_PIN (MUX2_X1)",
    ));
    assert_eq!(
        (f.category, f.detail),
        (Category::Projection, Some(ResolveDetail::MissingPin))
    );
    assert_eq!(
        (f.line, f.point.as_deref()),
        (38, Some("u_rf/U5/NO_SUCH_PIN"))
    );

    let f = at(&on_line(
        &src,
        "u_rf/U5/A (MUX2_X1)",
        "MUX2_X1)",
        "BUF_X1) ",
    ));
    assert_eq!(f.category, Category::Projection);
    assert!(
        f.message
            .contains("is MUX2_X1 in alu_syn.vg, BUF_X1 in the report"),
        "{f:?}"
    );

    let f = at(&on_line(&src, "op_a[0] (net)", "op_a[0]", "op_b[0]"));
    assert_eq!((f.category, f.line), (Category::Connectivity, 40), "{f:?}");

    let f = at(&on_line(
        &src,
        "u_alu/u_add/0/A (FA_X1)",
        "0.77 f",
        "0.77 r",
    ));
    assert_eq!(
        (f.category, f.line, f.target.as_str()),
        (Category::Connectivity, 41, "report")
    );
}

#[test]
fn sums_hold_within_half_a_printed_digit_per_value() {
    let src = text(TIMING);
    let opts = VerifyOptions::default();
    let incr = |v: &str| on_line(&src, "u_rf/U5/Y (MUX2_X1)", "0.22  ", &format!("{v}  "));
    // 0.50 + 0.23 against 0.72: within 3 x 0.005 ns.
    assert_eq!(check(&incr("0.23"), &[], opts).errors, 0);
    let p = check(&incr("0.24"), &[], opts);
    let errs = errors(&p);
    assert_eq!(errs.len(), 1, "{errs:#?}");
    assert_eq!((errs[0].category, errs[0].line), (Category::Math, 39));
    let tight = VerifyOptions {
        tol_ns: Some(0.0),
        ..opts
    };
    assert_eq!(check(&incr("0.23"), &[], tight).errors, 1);
    let loose = VerifyOptions {
        tol_ns: Some(0.05),
        ..opts
    };
    assert_eq!(check(&incr("0.24"), &[], loose).errors, 0);

    let slack = on_line(&src, "     -0.42", "-0.42", "-0.45");
    let p = check(&slack, &[], opts);
    assert!(
        errors(&p)
            .iter()
            .all(|f| f.category == Category::Math && f.line == 66)
    );
    assert_eq!(p.errors, 1);
}

#[test]
fn slack_labels_signs_and_negative_zero() {
    let one = port_path(&text(TIMING));
    let zero = on_line(
        &one,
        "output external delay",
        "-0.18       1.82",
        "-1.33       0.67",
    );
    let zero = zero.replace("data required time                                                                       1.82", "data required time                                                                       0.67");
    let met = on_line(&zero, "slack (MET)", " 1.15", "-0.00");
    let p = check(&met, &[], VerifyOptions::default());
    assert_eq!((p.paths.len(), p.errors), (1, 0), "{:#?}", errors(&p));
    let violated = met.replace("slack (MET)", "slack (VIOLATED)");
    assert_eq!(check(&violated, &[], VerifyOptions::default()).errors, 0);

    let untested = one.replace("slack (MET)", "slack (UNTESTED)");
    let p = check(&untested, &[], VerifyOptions::default());
    let errs = errors(&p);
    assert_eq!(errs.len(), 1, "{errs:#?}");
    assert!(errs[0].category == Category::Status && errs[0].message.contains("UNTESTED"));
    let wrong = one.replace("slack (MET)", "slack (VIOLATED)");
    let p = check(&wrong, &[], VerifyOptions::default());
    assert_eq!(errors(&p).len(), 1, "{:#?}", errors(&p));
    assert_eq!(errors(&p)[0].category, Category::Status);
}

/// Every two-decimal time of `src`'s path rows, in ps, with its column kept.
fn in_ps(src: &str) -> String {
    let mut out = String::new();
    for line in src.lines() {
        if line.contains("Design :") {
            out.push_str(line);
            out.push_str("\nTime_unit : 1ps\n");
            continue;
        }
        let mut l = line.to_string();
        let mut from = 0;
        while let Some(rel) = l[from..].find(|c: char| c.is_ascii_digit() || c == '-') {
            let start = from + rel;
            let end = start + l[start..].find(' ').unwrap_or(l.len() - start);
            let token = &l[start..end];
            let two = token.split_once('.').is_some_and(|(_, d)| d.len() == 2);
            match token.parse::<f64>() {
                Ok(v) if two && start >= 2 && l.is_char_boundary(start - 2) => {
                    let ps = format!("{:.2}", v * 1000.0);
                    let grow = ps.len() - token.len();
                    let lead = start - grow;
                    assert!(l[lead..start].trim().is_empty(), "{line}");
                    l.replace_range(lead..end, &ps);
                    from = lead + ps.len();
                }
                _ => from = end,
            }
        }
        out.push_str(&l);
        out.push('\n');
    }
    out
}

#[test]
fn a_ps_report_checks_and_compares_in_ns() {
    let ns = port_path(&text(TIMING));
    let ps = in_ps(&ns);
    let (a, a_audit) = parse(&ns);
    let (b, b_audit) = parse(&ps);
    assert_eq!(b.time_unit.as_deref(), Some("1ps"));
    assert!(
        (b.paths[0].slack_ns - 1.15).abs() < 1e-9,
        "{}",
        b.paths[0].slack_ns
    );
    let p = verify_report_parity(
        &b,
        Some(&b_audit),
        &[],
        None,
        VerifyOptions::default(),
        None,
    );
    assert_eq!(p.errors, 0, "{:#?}", errors(&p));
    let d = diff_timing_reports(&a, Some(&a_audit), &b, Some(&b_audit), None);
    assert!(d.findings.is_empty(), "{:#?}", d.findings);
}

#[test]
fn reference_pairs_paths_by_key_and_order_and_rows_without_cascades() {
    let src = text(TIMING);
    let (a, a_audit) = parse(&src);
    let d = diff_timing_reports(&a, Some(&a_audit), &a, Some(&a_audit), None);
    assert_eq!(d.paired, vec![(1, 1), (2, 2), (3, 3)]);
    assert!(d.findings.is_empty() && d.added.is_empty() && d.removed.is_empty());

    // Lines shift, nothing else.
    let shifted = src.replacen("Report : timing", "Report : timing\n\n\n", 1);
    let (b, b_audit) = parse(&shifted);
    let d = diff_timing_reports(&a, Some(&a_audit), &b, Some(&b_audit), None);
    assert!(d.findings.is_empty(), "{:#?}", d.findings);

    // One row deleted or inserted: one finding, not one per later row.
    let deleted = on_line(&src, "u_alu/sum[0] (net)", "u_alu/sum[0] (net)", "");
    let deleted: String = (deleted.lines())
        .filter(|l| !l.trim().starts_with("1    0.0020"))
        .map(|l| format!("{l}\n"))
        .collect();
    let (b, b_audit) = parse(&deleted);
    let d = diff_timing_reports(&a, Some(&a_audit), &b, Some(&b_audit), None);
    assert_eq!(d.findings.len(), 1, "{:#?}", d.findings);
    assert_eq!(d.findings[0].point.as_deref(), Some("u_alu/sum[0]"));
    let d = diff_timing_reports(&b, Some(&b_audit), &a, Some(&a_audit), None);
    assert_eq!(d.findings.len(), 1, "{:#?}", d.findings);

    // Equal keys pair in order before --path picks one.
    let lines: Vec<&str> = src.lines().collect();
    let p1 = (lines.iter())
        .position(|l| l.contains("Startpoint:"))
        .unwrap();
    let p2 = (lines.iter())
        .position(|l| l.contains("Startpoint: instr[28]"))
        .unwrap();
    let head = lines[..p1].join("\n");
    let first = lines[p1..p2].join("\n");
    let mutated = on_line(&first, "u_rf/U5/Y (MUX2_X1)", "0.22  ", "0.30  ");
    let twice = format!("{head}\n{first}\n{first}\n");
    let changed = format!("{head}\n{first}\n{mutated}");
    let (a, a_audit) = parse(&twice);
    let (b, b_audit) = parse(&changed);
    let d = diff_timing_reports(&a, Some(&a_audit), &b, Some(&b_audit), None);
    assert_eq!(d.paired, vec![(1, 1), (2, 2)]);
    assert!(d.findings.iter().all(|f| f.path == Some(2)) && !d.findings.is_empty());
    let reference = Some((&b, Some(&b_audit)));
    let opts = VerifyOptions::default();
    for (only, n) in [(1, 0), (2, 1)] {
        let p = verify_report_parity(&a, Some(&a_audit), &[], reference, opts, Some(only));
        assert_eq!(p.errors, n, "--path {only}: {:#?}", errors(&p));
        assert_eq!(p.paths.len(), 1);
    }
}

#[test]
fn verify_exits_0_1_or_2_and_prints_one_json_document() {
    let tmp = TempDir::new("cli");
    let ok = sililand(&["verify", "--timing", TIMING]);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let full = sililand(&[
        "verify",
        "--timing",
        CTS_TIMING,
        "--lib",
        LIB,
        VG,
        "--layout",
        "fixtures/layout/alu_sky130.def",
        "--ref",
        CTS_TIMING,
        "--include-clock",
    ]);
    assert_eq!(
        full.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&full.stdout)
    );

    let json = sililand(&[
        "verify", "--timing", TIMING, "--format", "json", "--path", "2",
    ]);
    assert_eq!(json.status.code(), Some(0));
    let doc: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(doc["paths"].as_array().unwrap().len(), 1);
    assert_eq!(doc["paths"][0]["path"], 2);
    assert_eq!(doc["errors"], 0);

    let strict = sililand(&[
        "verify",
        "--timing",
        TIMING,
        "--layout",
        "fixtures/synopsys/alu_icc2.def",
        "--strict",
    ]);
    assert_eq!(strict.status.code(), Some(1));

    let src = text(TIMING);
    let mutated = tmp.file(
        "mutated.rpt",
        &on_line(&src, "u_rf/U5/Y (MUX2_X1)", "0.22  ", "0.30  "),
    );
    let o = sililand(&[
        "verify", "--timing", TIMING, "--ref", &mutated, "--format", "json",
    ]);
    assert_eq!(o.status.code(), Some(1));
    let doc: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let reference = doc["reference"]["findings"].as_array().unwrap();
    assert!(
        reference.iter().any(|f| f["category"] == "Reference"),
        "{doc}"
    );

    let lines: Vec<&str> = src.lines().collect();
    // The second path cut short: the first is still checked.
    let partial = tmp.file("partial.rpt", &lines[..80].join("\n"));
    let o = sililand(&["verify", "--timing", &partial]);
    assert_eq!(o.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert!(
        stdout.contains("error Parse") && stdout.contains("1 error(s)"),
        "{stdout}"
    );
    let truncated = tmp.file("truncated.rpt", &lines[..40].join("\n"));
    let missing = tmp.0.join("missing.rpt");
    for args in [
        &["--timing", TIMING, "--path", "99"][..],
        &["--timing", TIMING, "--path", "0"],
        &["--timing", TIMING, "--tol", "-0.1"],
        &["--timing", TIMING, "--tol", "NaN"],
        &["--timing", &truncated],
        &["--timing", missing.to_str().unwrap()],
        &[
            "--timing",
            TIMING,
            "--lef",
            "fixtures/layout/alu_sky130.lef",
        ],
    ] {
        let o = sililand(&[&["verify"][..], args].concat());
        assert_eq!(
            o.status.code(),
            Some(2),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(o.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn export_warns_once_only_when_the_worst_path_has_unmapped_stages() {
    let tmp = TempDir::new("export");
    let out = tmp.0.join("alu.svg");
    let export = |timing: &str| {
        let o = sililand(&[
            "export",
            "--lib",
            LIB,
            VG,
            "--timing",
            timing,
            "-o",
            out.to_str().unwrap(),
        ]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let clean = export(TIMING);
    assert!(!clean.contains("warning:"), "{clean}");
    let src = text(TIMING);
    let src = on_line(&src, "u_rf/U5/A (MUX2_X1)", "u_rf/U5/", "u_rf/U9/");
    let src = on_line(&src, "u_rf/U5/Y (MUX2_X1)", "u_rf/U5/", "u_rf/U9/");
    let renamed = tmp.file("renamed.rpt", &src);
    let err = export(&renamed);
    assert_eq!(err.matches("warning:").count(), 1, "{err}");
    assert!(err.contains("2 of 19 stages"), "{err}");
}
