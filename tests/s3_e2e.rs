//! End-to-end Phase S3 integration tests combining all four tracks:
//! Synopsys `.tf`/`.map` PDK maps, StarRC SPEF RC heatmap overlays,
//! ICC2 DEF 5.8 extensions, TUI `w`/`1-9`/`2-3` sync + Inspector, and CLI.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::DesignRef;
use sililand::phys::{CrossProbeMap, PdkStack, load_def_with_stack, load_lef, load_spef};
use sililand::scene::LayerId;
use sililand::tui::{App, Focus, LoadConfig, ViewerOptions};

const ALU_RTL: &str = "fixtures/verilog/02_alu_hier.v";
const ALU_VG: &str = "fixtures/synopsys/alu_syn.vg";
const MINI_LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const ALU_TIMING: &str = "fixtures/synopsys/alu_timing.rpt";
const ALU_SDC: &str = "fixtures/synopsys/alu.sdc";
const ALU_SDF: &str = "fixtures/synopsys/alu.sdf";
const ALU_SPEF: &str = "fixtures/synopsys/alu.spef";
const ALU_ICC2_DEF: &str = "fixtures/synopsys/alu_icc2.def";
const ALU_LEF: &str = "fixtures/layout/alu_sky130.lef";
const MINI_TF: &str = "fixtures/synopsys/mini_pdk.tf";
const MINI_MAP: &str = "fixtures/synopsys/mini_pdk.map";
const SAMPLE_GDS: &str = "fixtures/layout/sample_chip.gds";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(rel: &str) -> PathBuf {
    root().join(rel)
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_s3_e2e_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .env_remove("TMUX")
        .output()
        .unwrap()
}

fn group_body<'a>(svg: &'a str, id: &str) -> Option<&'a str> {
    let open = format!("id=\"{id}\"");
    let start = svg.find(&open)?;
    let rest = &svg[start..];
    let end = rest.find("</g>")?;
    Some(&rest[..end])
}

fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let area = buf.area;
    let mut out = String::new();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn s3_help_counts_and_combined_s1_s2_s3_cli_launch() {
    for (args, expected) in [
        (&["--help"][..], 1usize),
        (&["schematic", "--help"], 1),
        (&["layout", "--help"], 1),
        (&["export", "--help"], 1),
        (&["pnr", "--help"], 0),
        (&["flow", "--help"], 0),
    ] {
        let out = run_cli(args);
        assert!(out.status.success(), "{args:?}");
        let help = String::from_utf8_lossy(&out.stdout);
        let spef_count = help
            .lines()
            .filter(|l| l.trim_start().starts_with("--spef "))
            .count();
        assert_eq!(spef_count, expected, "{args:?}: {help}");
    }

    // Simultaneous S1 + S2 + S3 CLI invocation loads all inputs cleanly and stops at Kitty surface.
    let out = run_cli(&[
        "layout",
        ALU_ICC2_DEF,
        "--lef",
        ALU_LEF,
        "--layer-map",
        MINI_TF,
        "--rtl",
        ALU_VG,
        "--lib",
        MINI_LIB,
        "--show-pg",
        "--timing",
        ALU_TIMING,
        "--sdc",
        ALU_SDC,
        "--sdf",
        ALU_SDF,
        "--spef",
        ALU_SPEF,
        "--surface",
        "kitty",
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && stderr.contains("did not report Kitty graphics support"),
        "combined S1+S2+S3 layout failed before viewer: {stderr}"
    );
}

#[test]
fn s3_integrated_four_file_split_tui_toggles_and_inspector() {
    let stack = PdkStack::from_layer_map_file(&fixture(MINI_TF)).unwrap();
    let lef = load_lef(&[fixture(ALU_LEF)]).unwrap();
    let phys = load_def_with_stack(&fixture(ALU_ICC2_DEF), Some(&lef), &stack).unwrap();
    let design = LoadConfig {
        paths: vec![fixture(ALU_RTL)],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let top_id = design.primary_top().unwrap();
    let alu_res_net = design
        .module(top_id)
        .find_net("alu_result")
        .expect("alu_result net");
    let xprobe = CrossProbeMap::build(&design, top_id, &phys);
    let spef = load_spef(&fixture(ALU_SPEF)).unwrap();

    let mut app = App::new_layout(phys, Some((design, xprobe)));
    app.apply_options(ViewerOptions {
        spef: Some(spef),
        ..ViewerOptions::default()
    });

    let mut term = Terminal::new(TestBackend::new(140, 42)).unwrap();
    term.draw(|f| app.render(f)).unwrap();

    let count_rc = |a: &App, right: bool| {
        let pane = if right { &a.right } else { &a.left };
        pane.scene
            .items
            .iter()
            .filter(|it| it.layer == LayerId::PARASITIC_RC)
            .count()
    };
    let left_on = count_rc(&app, false);
    let right_on = count_rc(&app, true);
    assert!(left_on > 0, "expected real RC polylines on schematic pane");
    assert!(
        right_on > 0,
        "expected real RC rects on ICC2 DEF layout pane"
    );

    // Select `alu_result` and verify exact SPEF numbers in Inspector.
    app.selected = Some(DesignRef::Net(top_id, alu_res_net));
    term.draw(|f| app.render(f)).unwrap();
    let text = buffer_text(&term);
    assert!(text.contains("[RC: ON]"), "{text}");
    assert!(
        text.contains("185") && text.contains("1120") && text.contains("103.6"),
        "{text}"
    );

    // Press `w` to hide RC heatmap on BOTH panes.
    app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
    term.draw(|f| app.render(f)).unwrap();
    assert_eq!(count_rc(&app, false), 0);
    assert_eq!(count_rc(&app, true), 0);
    assert!(buffer_text(&term).contains("[RC: OFF]"));

    // Press `w` again to restore BOTH panes.
    app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
    term.draw(|f| app.render(f)).unwrap();
    assert_eq!(count_rc(&app, false), left_on);
    assert_eq!(count_rc(&app, true), right_on);

    // Press the schematic number key corresponding to `PARASITIC_RC`: must delegate to `w`!
    app.focus = Focus::Canvas;
    let rc_idx = app
        .left
        .scene
        .layers
        .iter()
        .position(|l| l.id == LayerId::PARASITIC_RC)
        .expect("PARASITIC_RC layer present on schematic");
    let digit = char::from_digit((rc_idx + 1) as u32, 10).unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Char(digit), KeyModifiers::NONE));
    term.draw(|f| app.render(f)).unwrap();
    assert!(!app.show_rc_heatmap);
    assert_eq!(count_rc(&app, false), 0);
    assert_eq!(count_rc(&app, true), 0);
    assert!(buffer_text(&term).contains("[RC: OFF]"));

    // Turn back on, then hide Buses (`2`) & Wires (`3`): zero ghost RC polylines remain!
    app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
    term.draw(|f| app.render(f)).unwrap();
    assert!(count_rc(&app, false) > 0);
    app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
    term.draw(|f| app.render(f)).unwrap();
    assert_eq!(
        count_rc(&app, false),
        0,
        "hiding Buses and Wires must leave zero ghost RC polylines"
    );
}

#[test]
fn s3_svg_exports_with_spef_and_techmaps_and_refusals() {
    let dir = tmp("svg");
    let s = |p: &Path| p.to_str().unwrap().to_string();

    // 1. Schematic SVG export with SPEF: real `<polyline>` heat colors inside `layer-parasiticrc`.
    let sch_svg = dir.join("alu_sch_rc.svg");
    let out = run_cli(&["export", ALU_RTL, "--spef", ALU_SPEF, "-o", &s(&sch_svg)]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let svg = fs::read_to_string(&sch_svg).unwrap();
    let rc = group_body(&svg, "layer-parasiticrc").expect("schematic layer-parasiticrc");
    assert!(rc.contains("<polyline") && rc.contains("#ff4842"), "{rc}");

    // 2. ICC2 DEF SVG export with `--layer-map mini_pdk.tf` + `--spef`: real `<rect>` heat colors.
    let def_svg = dir.join("alu_icc2_rc.svg");
    let out = run_cli(&[
        "export",
        ALU_ICC2_DEF,
        "--lef",
        ALU_LEF,
        "--layer-map",
        MINI_TF,
        "--spef",
        ALU_SPEF,
        "-o",
        &s(&def_svg),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let svg = fs::read_to_string(&def_svg).unwrap();
    let rc = group_body(&svg, "layer-parasiticrc").expect("layout layer-parasiticrc");
    assert!(
        (rc.contains("<rect") || rc.contains("<polygon")) && rc.contains("#ff4842"),
        "{rc}"
    );

    // 3. GDS export with BOTH `mini_pdk.tf` and `mini_pdk.map`.
    for (map, name) in [(MINI_TF, "gds_tf.svg"), (MINI_MAP, "gds_map.svg")] {
        let p = dir.join(name);
        let out = run_cli(&["export", SAMPLE_GDS, "--layer-map", map, "-o", &s(&p)]);
        assert!(
            out.status.success(),
            "{map}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = fs::read_to_string(&p).unwrap();
        assert!(
            text.contains("layer-diff") && text.contains("layer-met1"),
            "{map}"
        );
        assert!(!text.contains("layer-l65"), "{map} fell back to auto layer");
    }

    // 4. Refusals BEFORE `File::create`: preserve existing `.svg`/`.def` and create no new files.
    let kept_svg = dir.join("kept.svg");
    let kept_def = dir.join("kept.def");
    let missing = dir.join("never_created.svg");
    fs::write(&kept_svg, "KEEP_SVG").unwrap();
    fs::write(&kept_def, "KEEP_DEF").unwrap();
    let bad_map = dir.join("bad.json");
    fs::write(&bad_map, "{}").unwrap();

    let kept_svg_s = s(&kept_svg);
    let kept_def_s = s(&kept_def);
    let missing_s = s(&missing);
    let bad_map_s = s(&bad_map);

    for (args, expected) in [
        (
            vec![
                "export",
                ALU_RTL,
                "--mode",
                "pnr",
                "--spef",
                ALU_SPEF,
                "-o",
                &kept_svg_s,
            ],
            "--spef",
        ),
        (
            vec![
                "export",
                ALU_RTL,
                "--mode",
                "pnr",
                "--spef",
                ALU_SPEF,
                "-o",
                &kept_def_s,
            ],
            "DEF output (-o *.def)",
        ),
        (
            vec!["export", ALU_RTL, "--spef", ALU_RTL, "-o", &kept_svg_s],
            "no *D_NET",
        ),
        (
            vec![
                "export",
                SAMPLE_GDS,
                "--layer-map",
                &bad_map_s,
                "-o",
                &missing_s,
            ],
            "unsupported layer map",
        ),
    ] {
        let out = run_cli(&args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?} unexpectedly succeeded");
        assert!(err.contains(expected), "{args:?}: {err}");
    }
    assert_eq!(fs::read_to_string(&kept_svg).unwrap(), "KEEP_SVG");
    assert_eq!(fs::read_to_string(&kept_def).unwrap(), "KEEP_DEF");
    assert!(!missing.exists());

    fs::remove_dir_all(&dir).unwrap();
}
