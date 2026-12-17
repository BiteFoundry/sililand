//! Wave 2 analysis wiring: the congestion map (C), activity and power (A)
//! and CTS clock skew (Y) in the viewer, their palette commands, and the
//! --saif / --power / gzip inputs of the CLI.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use flate2::Compression;
use flate2::write::GzEncoder;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;
use sililand::ir::{Design, DesignRef};
use sililand::lab::load_lesson;
use sililand::phys::{PdkStack, PhysicalLayout, load_def_with_stack, load_lef};
use sililand::power::{ActivitySource, load_report_power, load_saif};
use sililand::render::{SurfaceArg, TerminalCaps};
use sililand::scene::{LayerId, Scene};
use sililand::sim::SimMetadata;
use sililand::sta::{CtsReport, StaBundle, parse_timing_with_cts};
use sililand::tui::{ActivityMode, App, Focus, LoadConfig, Modal, ViewMode, ViewerAnalysis};
use sililand::vcd::load_vcd;

const VG: &str = "fixtures/synopsys/alu_syn.vg";
const LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const SAIF: &str = "fixtures/synopsys/alu.saif";
const POWER: &str = "fixtures/synopsys/alu_power.rpt";
const CTS: &str = "fixtures/synopsys/alu_cts_timing.rpt";
const VCD: &str = "fixtures/synopsys/alu_sim.vcd";
const DEF: &str = "fixtures/synopsys/alu_icc2.def";
const RTL: &str = "fixtures/verilog/02_alu_hier.v";
const JSON: &str = "fixtures/yosys/01_alu_gates.json";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(rel: &str) -> PathBuf {
    root().join(rel)
}

fn gate() -> (Design, SimMetadata) {
    let config = LoadConfig {
        paths: vec![fixture(VG)],
        lib: vec![fixture(LIB)],
        ..LoadConfig::default()
    };
    config.load_with_sim_meta().unwrap()
}

fn icc2_def() -> PhysicalLayout {
    let stack = PdkStack::from_layer_map_file(&fixture("fixtures/synopsys/mini_pdk.tf")).unwrap();
    let lef = load_lef(&[fixture("fixtures/layout/alu_sky130.lef")]).unwrap();
    load_def_with_stack(&fixture(DEF), Some(&lef), &stack).unwrap()
}

/// The timing and clock latencies of the full_clock_expanded report.
fn cts() -> (StaBundle, CtsReport) {
    let src = fs::read_to_string(fixture(CTS)).unwrap();
    let (timing, cts) = parse_timing_with_cts(&src, CTS).unwrap();
    let sta = StaBundle {
        timing: Some(timing),
        ..StaBundle::default()
    };
    (sta, cts)
}

fn lesson(id: u8) -> App {
    let loaded = load_lesson(id).unwrap();
    App::from_lab_lesson(loaded, TerminalCaps::default(), SurfaceArg::Auto).unwrap()
}

fn key(app: &mut App, code: KeyCode) -> bool {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn press(app: &mut App, c: char) -> bool {
    key(app, KeyCode::Char(c))
}

fn term(w: u16, h: u16) -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(w, h)).unwrap()
}

fn draw(app: &mut App, term: &mut Terminal<TestBackend>) -> Vec<String> {
    term.draw(|f| app.render(f)).unwrap();
    let buf = term.backend().buffer();
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

/// The items on layer, and whether the scene has that layer at all.
fn on(scene: &Scene, layer: LayerId) -> (usize, bool) {
    let items = scene.items.iter().filter(|i| i.layer == layer).count();
    (items, scene.layers.iter().any(|l| l.id == layer))
}

/// The pane that shows the layout.
fn layout_scene(app: &App) -> &Scene {
    match app.view_mode() {
        ViewMode::Layout => &app.left.scene,
        _ => &app.right.scene,
    }
}

fn source(app: &App) -> (ActivityMode, Option<ActivitySource>) {
    (app.activity_mode(), app.activity().and_then(|m| m.source))
}

/// The number key of layer in the active schematic, when it has one.
fn layer_key(scene: &Scene, layer: LayerId) -> Option<char> {
    let slot = scene.layers.iter().position(|l| l.id == layer)?;
    (slot < 9).then(|| char::from(b'1' + u8::try_from(slot).unwrap()))
}

#[test]
fn a_cycles_power_saif_vcd_off_past_what_is_not_loaded() {
    use ActivityMode as M;
    use ActivitySource as S;
    let mut app = App::new(gate().0);
    press(&mut app, 'A');
    assert_eq!(app.activity_mode(), M::Off);
    assert!(app.status.contains("nothing loaded"), "{}", app.status);

    app.apply_analysis(ViewerAnalysis {
        saif: Some(load_saif(&fixture(SAIF)).unwrap()),
        power: Some(load_report_power(&fixture(POWER)).unwrap()),
        cts: None,
    });
    app.set_vcd(load_vcd(&fixture(VCD)).unwrap());
    let mut seen = Vec::new();
    for _ in 0..4 {
        press(&mut app, 'A');
        seen.push((source(&app), on(&app.left.scene, LayerId::ACTIVITY_POWER).1));
    }
    assert_eq!(
        seen,
        [
            ((M::Power, Some(S::ReportPower)), true),
            ((M::Saif, Some(S::Saif)), true),
            ((M::Vcd, Some(S::Vcd)), true),
            ((M::Off, None), false),
        ]
    );

    // One source: A turns it on and off.
    let mut app = App::new(gate().0);
    app.set_activity(load_saif(&fixture(SAIF)).unwrap());
    press(&mut app, 'A');
    assert_eq!(source(&app), (M::Saif, Some(S::Saif)));
    assert!(on(&app.left.scene, LayerId::ACTIVITY_POWER).0 > 0);
    assert!(app.status.starts_with("Activity: SAIF"), "{}", app.status);
    press(&mut app, 'A');
    assert_eq!(source(&app), (M::Off, None));
}

#[test]
fn labs_take_c_a_and_y_where_they_apply() {
    // Lesson 1: RTL and a VCD, no layout and no timing.
    let mut app = lesson(1);
    press(&mut app, 'C');
    assert!(!app.show_congestion());
    press(&mut app, 'A');
    assert_eq!(source(&app), (ActivityMode::Vcd, Some(ActivitySource::Vcd)));
    press(&mut app, 'A');
    assert_eq!(app.activity_mode(), ActivityMode::Off);
    press(&mut app, 'Y');
    assert!(!app.show_cts_skew());
    assert!(app.status.contains("--timing"), "{}", app.status);

    // Lesson 6: the Split view with every input; its clock is ideal.
    let mut app = lesson(6);
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    press(&mut app, 'C');
    assert!(
        app.show_congestion() && app.congestion().is_some(),
        "{}",
        app.status
    );
    assert!(on(layout_scene(&app), LayerId::PHYS_CONGESTION).0 > 0);
    press(&mut app, 'A');
    assert_eq!(app.activity_mode(), ActivityMode::Vcd);
    press(&mut app, 'Y');
    assert!(app.show_cts_skew());
    assert!(
        app.status.starts_with("CTS skew: ON (clk"),
        "{}",
        app.status
    );
    press(&mut app, 'Y');
    assert!(!app.show_cts_skew());

    // Lesson 7: the sandbox's waveform is a VCD source.
    let mut app = lesson(7);
    press(&mut app, 'A');
    assert_eq!(app.activity_mode(), ActivityMode::Vcd, "{}", app.status);

    // Lesson 3: the built-in report gives Y its latencies.
    let mut app = lesson(3);
    assert!(app.cts_report().is_some());
    press(&mut app, 'Y');
    assert!(app.show_cts_skew(), "{}", app.status);
    assert!(
        app.status.starts_with("CTS skew: ON (clk"),
        "{}",
        app.status
    );
    assert!(on(&app.left.scene, LayerId::CLOCK_SKEW).1);
}

#[test]
fn y_shows_the_skew_of_a_full_clock_expanded_report() {
    let (sta, report) = cts();
    let mut app = App::new(gate().0);
    app.set_sta(sta.clone());
    app.set_cts_report(report);
    press(&mut app, 'Y');
    assert!(app.status.contains(" skew "), "{}", app.status);
    assert!(on(&app.left.scene, LayerId::CLOCK_SKEW).1);
    let mut t = term(200, 90);
    let screen = draw(&mut app, &mut t).join("\n");
    assert!(screen.contains("Path skew"), "{screen}");

    // The ClockSkew layer's number key is Y's.
    if let Some(c) = layer_key(&app.left.scene, LayerId::CLOCK_SKEW) {
        press(&mut app, c);
        assert!(!app.show_cts_skew());
    }

    // Latencies belong to the timing report they came with.
    app.set_sta(sta);
    assert!(app.cts_report().is_none());
}

#[test]
fn overlays_strip_and_return_across_schematic_layout_and_export() {
    // Schematic: drawn after the other overlays, again after a reload.
    let mut app = App::new(gate().0);
    app.set_activity(load_report_power(&fixture(POWER)).unwrap());
    app.set_cts_report(cts().1);
    press(&mut app, 'A');
    press(&mut app, 'Y');
    let ids: Vec<LayerId> = app.left.scene.layers.iter().map(|l| l.id).collect();
    assert_eq!(
        ids[ids.len() - 2..],
        [LayerId::ACTIVITY_POWER, LayerId::CLOCK_SKEW]
    );
    app.reload(Ok(gate().0));
    assert!(on(&app.left.scene, LayerId::ACTIVITY_POWER).0 > 0);
    assert!(on(&app.left.scene, LayerId::CLOCK_SKEW).1);
    // The ActivityPower layer's number key cycles A, here back to off.
    if let Some(c) = layer_key(&app.left.scene, LayerId::ACTIVITY_POWER) {
        press(&mut app, c);
        assert_eq!(app.activity_mode(), ActivityMode::Off);
        assert_eq!(on(&app.left.scene, LayerId::ACTIVITY_POWER), (0, false));
    }

    // Layout: each requery draws the map while C shows it.
    let mut app = App::new_layout(icc2_def(), None);
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    press(&mut app, 'C');
    assert!(
        app.status.starts_with("Congestion: ON (max"),
        "{}",
        app.status
    );
    assert!(on(&app.left.scene, LayerId::PHYS_CONGESTION).0 > 0);
    press(&mut app, '+');
    draw(&mut app, &mut t);
    assert!(on(&app.left.scene, LayerId::PHYS_CONGESTION).0 > 0);

    // e: the whole layout, with the map and then without it.
    let dir = tmp("export_e");
    app.export_dir = dir.clone();
    let export = |app: &mut App| {
        press(app, 'e');
        let path = (fs::read_dir(&dir).unwrap())
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "svg"))
            .unwrap_or_else(|| panic!("{}", app.status));
        let svg = fs::read_to_string(&path).unwrap();
        fs::remove_file(path).unwrap();
        svg
    };
    assert!(export(&mut app).contains(r#"id="layer-congestion""#));
    press(&mut app, 'C');
    assert_eq!(on(&app.left.scene, LayerId::PHYS_CONGESTION), (0, false));
    assert!(!export(&mut app).contains(r#"id="layer-congestion""#));
}

#[test]
fn c_a_and_y_draw_without_sta() {
    let mut app = App::new_layout(icc2_def(), None);
    app.set_activity(load_report_power(&fixture(POWER)).unwrap());
    app.set_cts_report(cts().1);
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    assert!(app.sta.is_none());
    for c in ['C', 'A', 'Y'] {
        press(&mut app, c);
    }
    assert_eq!(app.activity_mode(), ActivityMode::Power, "{}", app.status);
    assert!(app.show_congestion() && app.show_cts_skew());
    let scene = &app.left.scene;
    assert!(on(scene, LayerId::PHYS_CONGESTION).0 > 0);
    assert!(on(scene, LayerId::ACTIVITY_POWER).1);
    assert!(on(scene, LayerId::CLOCK_SKEW).1);
    let mut t = term(160, 70);
    let screen = draw(&mut app, &mut t).join("\n");
    for heading in ["Congestion", "Total", "Path skew"] {
        assert!(screen.contains(heading), "{heading}\n{screen}");
    }
}

#[test]
fn waveform_zoom_and_fit_count_vcd_activity_again() {
    let mut app = lesson(1);
    press(&mut app, 'A');
    assert_eq!(app.activity_mode(), ActivityMode::Vcd);
    if !app.vcd().unwrap().visible {
        press(&mut app, 'W');
    }
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    for _ in 0..10 {
        if app.focus == Focus::Waveform {
            break;
        }
        key(&mut app, KeyCode::Tab);
    }
    assert_eq!(app.focus, Focus::Waveform);
    let span = |app: &App| app.activity().unwrap().duration_label.clone().unwrap();
    let whole = span(&app);
    press(&mut app, '+');
    let zoomed = span(&app);
    assert_ne!(zoomed, whole);
    press(&mut app, '-');
    assert_ne!(span(&app), zoomed);
    press(&mut app, '+');
    press(&mut app, 'f');
    assert_eq!(span(&app), whole);
}

#[test]
fn a_cursor_only_step_keeps_the_layout_query() {
    let mut app = lesson(6);
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    assert_eq!(app.view_mode(), ViewMode::Split);
    let mark = |app: &mut App| {
        let item = app.right.scene.items[0].clone();
        app.right.scene.items.push(item);
        app.right.scene.items.len()
    };
    let n = mark(&mut app);
    press(&mut app, ';');
    assert_eq!(app.right.scene.items.len(), n, "A off: no requery");
    press(&mut app, 'A');
    assert_eq!(app.activity_mode(), ActivityMode::Vcd);
    let n = mark(&mut app);
    press(&mut app, ';');
    assert_eq!(app.right.scene.items.len(), n, "the window did not move");
}

#[test]
fn a_sandbox_clock_pulse_counts_once() {
    let mut app = lesson(7);
    press(&mut app, 'A');
    let clk = |app: &App| {
        let v = app.vcd().unwrap();
        let sig = (v.data.signals().iter()).find(|s| s.name == "clk").unwrap();
        app.activity().unwrap().series_toggles[sig.series.index()]
    };
    let before = clk(&app);
    press(&mut app, '.');
    assert_eq!(clk(&app), before + 2);
    press(&mut app, '.');
    assert_eq!(clk(&app), before + 4);
}

#[test]
fn a_gate_sandbox_leaves_the_rtl_uncoloured() {
    let mut app = lesson(2);
    let mut t = term(160, 50);
    draw(&mut app, &mut t);
    assert_eq!(app.view_mode(), ViewMode::Split);
    press(&mut app, 'S');
    assert!(app.vcd().is_some(), "{}", app.status);
    press(&mut app, 'A');
    assert_eq!(app.activity_mode(), ActivityMode::Vcd, "{}", app.status);
    press(&mut app, '.');
    assert_eq!(on(&app.left.scene, LayerId::ACTIVITY_POWER), (0, false));
    assert!(on(&app.right.scene, LayerId::ACTIVITY_POWER).0 > 0);
}

/// The palette's rows under its query, and the highlighted one.
fn palette_rows(app: &mut App, t: &mut Terminal<TestBackend>) -> (Vec<String>, String) {
    let rows = draw(app, t);
    let top = (rows.iter())
        .position(|r| r.contains(" Command Palette "))
        .unwrap_or_else(|| panic!("no palette\n{}", rows.join("\n")));
    let buf = t.backend().buffer();
    let reversed = |y: usize| {
        (0..buf.area.width).any(|x| buf[(x, y as u16)].modifier.contains(Modifier::REVERSED))
    };
    let lit = (top + 2..rows.len()).find(|&y| reversed(y));
    let lit = lit.map(|y| rows[y].clone()).unwrap_or_default();
    (rows[top + 2..].to_vec(), lit)
}

/// The best match for query.
fn best(app: &mut App, t: &mut Terminal<TestBackend>, query: &str) -> String {
    press(app, ':');
    query.chars().for_each(|c| _ = press(app, c));
    let row = palette_rows(app, t).0[0].clone();
    app.modal = None;
    row
}

#[test]
fn the_palette_has_44_commands_and_finds_the_analysis_ones() {
    let mut app = lesson(6);
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    press(&mut app, ':');
    for _ in 0..60 {
        key(&mut app, KeyCode::Down);
    }
    match &app.modal {
        Some(Modal::CommandPalette { cursor, .. }) => assert_eq!(*cursor, 43),
        other => panic!("{other:?}"),
    }
    app.modal = None;
    for (query, title) in [
        ("power", "Cycle Activity / Power Overlay"),
        ("activity", "Cycle Activity / Power Overlay"),
        ("saif", "Cycle Activity / Power Overlay"),
        ("cts", "Toggle CTS Clock Skew Overlay"),
        ("skew", "Toggle CTS Clock Skew Overlay"),
        ("congestion", "Toggle Routing Congestion Map"),
        ("gcell", "Toggle Routing Congestion Map"),
    ] {
        let row = best(&mut app, &mut t, query);
        assert!(row.contains(title), "{query}: {row}");
    }

    // With a selection both c and C run: each key's own case comes first.
    let top = app.module_id();
    let inst = app.module().instances[0].id;
    let path = app.path.clone();
    app.goto(path, Some(DesignRef::Instance(top, inst)));
    let row = best(&mut app, &mut t, "C");
    assert!(row.contains("Toggle Routing Congestion Map"), "{row}");
    let row = best(&mut app, &mut t, "c");
    assert!(row.contains("Center Other Pane on Selection"), "{row}");

    // Run from the palette, as the key does.
    press(&mut app, ':');
    "congestion".chars().for_each(|c| _ = press(&mut app, c));
    key(&mut app, KeyCode::Enter);
    assert!(app.show_congestion(), "{}", app.status);

    // Lesson 5 still ends on the sandbox clock.
    let mut app = lesson(5);
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    press(&mut app, ':');
    for _ in 0..60 {
        key(&mut app, KeyCode::Down);
    }
    let lit = palette_rows(&mut app, &mut t).1;
    assert!(lit.contains("Step Sandbox Clock"), "{lit}");
}

/// A new, empty directory for one test.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_bc_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// The fixture rel, gzipped into dir as name.
fn gz(dir: &Path, rel: &str, name: &str) -> PathBuf {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&fs::read(fixture(rel)).unwrap()).unwrap();
    let path = dir.join(name);
    fs::write(&path, enc.finish().unwrap()).unwrap();
    path
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .env_remove("TMUX")
        .output()
        .unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The SVG that export writes for args.
fn export_svg(args: &[&str], out: &Path) -> String {
    let o = sililand(&[&["export"], args, &["-o", s(out)]].concat());
    assert!(o.status.success(), "{args:?}: {}", stderr(&o));
    fs::read_to_string(out).unwrap()
}

/// The message args fail with, out untouched.
fn refused(args: &[&str], out: &Path) -> String {
    fs::write(out, "keep").unwrap();
    let o = sililand(args);
    assert!(!o.status.success(), "{args:?}");
    assert_eq!(fs::read_to_string(out).unwrap(), "keep", "{args:?}");
    stderr(&o)
}

#[test]
fn cli_takes_saif_and_power_where_fb05_allows_them() {
    let dir = tmp("fb05");
    let (svg, def) = (dir.join("out.svg"), dir.join("out.def"));
    let pnr = ["export", RTL, "--mode", "pnr"];
    let e = refused(&[&pnr[..], &["--saif", SAIF, "-o", s(&svg)]].concat(), &svg);
    assert!(e.contains("--saif does not apply with --mode pnr"), "{e}");
    let e = refused(
        &[&pnr[..], &["--power", POWER, "-o", s(&def)]].concat(),
        &def,
    );
    assert!(
        e.contains("--power does not apply to DEF output (-o *.def)"),
        "{e}"
    );
    let both = ["--saif", SAIF, "--power", POWER, "-o", s(&svg)];
    let e = refused(&[&pnr[..], &both].concat(), &svg);
    assert!(
        e.contains("--saif, --power do not apply with --mode pnr"),
        "{e}"
    );
    // Elsewhere they are never what is refused.
    let e = refused(
        &["export", DEF, "--vcd", VCD, "--saif", SAIF, "-o", s(&svg)],
        &svg,
    );
    assert!(
        e.contains("--vcd does not apply") && !e.contains("--saif"),
        "{e}"
    );
    let e = refused(&[DEF, "--watch", "--power", POWER], &svg);
    assert!(
        e.contains("--watch does not apply") && !e.contains("--power"),
        "{e}"
    );
    let e = refused(&["layout", DEF, "--vcd", VCD, "--saif", SAIF], &svg);
    assert!(
        e.contains("--vcd does not apply") && !e.contains("--saif"),
        "{e}"
    );

    for sub in ["schematic", "layout", "export"] {
        let help = String::from_utf8(sililand(&[sub, "--help"]).stdout).unwrap();
        assert!(help.contains("--saif") && help.contains("--power"), "{sub}");
    }
    for sub in ["pnr", "flow", "lab"] {
        let help = String::from_utf8(sililand(&[sub, "--help"]).stdout).unwrap();
        assert!(
            !help.contains("--saif") && !help.contains("--power"),
            "{sub}"
        );
    }
}

#[test]
fn export_draws_activity_preferring_power_and_reads_gz() {
    let dir = tmp("export");
    let out = dir.join("out.svg");
    let group = r#"id="layer-activitypower""#;
    let gate = [VG, "--lib", LIB];
    let plain = export_svg(&gate, &out);
    assert!(!plain.contains(group));
    let saif = export_svg(&[&gate[..], &["--saif", SAIF]].concat(), &out);
    let power = export_svg(&[&gate[..], &["--power", POWER]].concat(), &out);
    let both = export_svg(
        &[&gate[..], &["--saif", SAIF, "--power", POWER]].concat(),
        &out,
    );
    assert!(saif.contains(group) && power.contains(group));
    assert_ne!(saif, power);
    assert_eq!(both, power, "--power is drawn over --saif");
    assert!(export_svg(&[DEF, "--power", POWER], &out).contains(group));

    // Compressed --saif, --power and --timing read as the plain files.
    let saif_gz = gz(&dir, SAIF, "alu.saif.gz");
    let power_gz = gz(&dir, POWER, "alu_power.rpt.gz");
    let timing_gz = gz(&dir, CTS, "alu_cts_timing.rpt.gz");
    let read = |flag: &str, file: &Path| export_svg(&[&gate[..], &[flag, s(file)]].concat(), &out);
    assert_eq!(read("--saif", &saif_gz), saif);
    assert_eq!(read("--power", &power_gz), power);
    let timed = read("--timing", &fixture(CTS));
    assert_ne!(timed, plain);
    assert_eq!(read("--timing", &timing_gz), timed);
}

#[test]
fn json_gz_loads_as_its_plain_file() {
    let dir = tmp("json_gz");
    let json_gz = gz(&dir, JSON, "gates.json.gz");
    let count = |p: &Path| {
        let config = LoadConfig {
            paths: vec![p.to_path_buf()],
            ..LoadConfig::default()
        };
        let d = config.load().unwrap();
        let insts: usize = d.modules.iter().map(|m| m.instances.len()).sum();
        (d.modules.len(), insts)
    };
    assert_eq!(count(&json_gz), count(&fixture(JSON)));

    // The CLI reads it as Yosys JSON, and still refuses JSON mixed with
    // other --compare files.
    let out = dir.join("out.svg");
    assert_eq!(export_svg(&[s(&json_gz)], &out), export_svg(&[JSON], &out));
    let e = refused(&[RTL, "--compare", s(&json_gz), VG], &out);
    assert!(
        e.contains("--compare accepts a single Yosys JSON netlist file"),
        "{e}"
    );
}
