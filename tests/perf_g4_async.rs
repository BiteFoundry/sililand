//! Phase G4A: the viewers read their analysis files on one worker once they
//! show. A file missing no longer stops a viewer before it draws, and each
//! file joins the view when it comes in, keeping what the user chose.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::anyhow;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::Design;
use sililand::lab::load_lesson;
use sililand::phys::{CrossProbeMap, PdkPreset, load_def, load_lef};
use sililand::power::load_saif;
use sililand::render::{SurfaceArg, TerminalCaps};
use sililand::scene::{LayerId, Scene};
use sililand::sta::{load_sdc, load_sdf, load_timing_with_cts};
use sililand::tui::{App, Focus, LoadConfig};
use sililand::vcd::{LogicVal, VcdData, load_vcd};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn gate() -> Design {
    let config = LoadConfig {
        paths: vec![fixture("synopsys/alu_syn.vg")],
        lib: vec![fixture("synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    };
    config.load_with_sim_meta().unwrap().0
}

fn press(app: &mut App, c: char) {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
}

fn draw(app: &mut App, w: u16, h: u16) {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
}

/// The items on layer `id`, and whether it shows.
fn on(scene: &Scene, id: LayerId) -> (usize, Option<bool>) {
    let items = scene.items.iter().filter(|it| it.layer == id).count();
    let shown = scene.layers.iter().find(|l| l.id == id).map(|l| l.visible);
    (items, shown)
}

/// `clk` under `alu_top`, at 0 and 10 ns.
fn tiny_vcd() -> VcdData {
    let mut data = VcdData::default();
    data.timescale_unit = "ns".into();
    let top = data.add_scope_path(&["alu_top"]);
    let clk = data.add_signal(top, "clk".into(), None, 1, None);
    for (t, b) in [(0, '0'), (10, '1')] {
        data.push_time(t);
        data.push_change(clk, LogicVal::scalar(b));
    }
    data
}

#[test]
fn missing_analysis_files_no_longer_stop_a_viewer_before_it_shows() {
    let lib = fixture("synopsys/mini_stdcell.lib");
    let missing = |ext: &str| fixture(&format!("synopsys/missing_g4a.{ext}"));
    let [timing, sdc, sdf, spef, drc, vcd, saif, power] =
        ["rpt", "sdc", "sdf", "spef", "rve", "vcd", "saif", "pwr"].map(missing);
    let s = |p: &PathBuf| p.to_str().unwrap().to_owned();
    let views = [
        vec![
            s(&fixture("layout/sample_chip.gds")),
            "--timing".into(),
            s(&timing),
        ],
        vec![
            "schematic".into(),
            s(&fixture("synopsys/alu_syn.vg")),
            "--lib".into(),
            s(&lib),
            "--timing".into(),
            s(&timing),
            "--sdc".into(),
            s(&sdc),
            "--sdf".into(),
            s(&sdf),
            "--spef".into(),
            s(&spef),
            "--vcd".into(),
            s(&vcd),
            "--saif".into(),
            s(&saif),
        ],
        vec![
            "layout".into(),
            s(&fixture("layout/alu_sky130.def")),
            "--lef".into(),
            s(&fixture("layout/alu_sky130.lef")),
            "--rtl".into(),
            s(&fixture("synopsys/alu_syn.vg")),
            "--lib".into(),
            s(&lib),
            "--drc".into(),
            s(&drc),
            "--vcd".into(),
            s(&vcd),
            "--power".into(),
            s(&power),
        ],
    ];
    for args in views {
        let out = Command::new(env!("CARGO_BIN_EXE_sililand"))
            .args(&args)
            .args(["--surface", "kitty"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env_remove("TMUX")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}");
        assert!(
            err.contains("did not report Kitty graphics support") && !err.contains("missing_g4a"),
            "{args:?}: {err}"
        );
    }
}

#[test]
fn timing_files_join_the_view_and_keep_t() {
    let mut app = App::new(gate());
    let (timing, cts) = load_timing_with_cts(&fixture("synopsys/alu_cts_timing.rpt")).unwrap();
    app.merge_timing_with_cts(timing, cts);
    let (items, shown) = on(&app.left.scene, LayerId::TIMING_PATH);
    assert!(items > 0 && shown == Some(true), "{items} {shown:?}");
    assert!(app.cts_report().is_some_and(|c| !c.domains.is_empty()));

    // `t` hides the paths; the SDC and SDF read after it leave them hidden.
    press(&mut app, 't');
    app.merge_sdc(load_sdc(&fixture("synopsys/alu.sdc")).unwrap());
    app.merge_sdf(load_sdf(&fixture("synopsys/alu.sdf")).unwrap());
    let sta = app.sta.as_ref().unwrap();
    assert!(!sta.show_timing && sta.show_clocks);
    let bundle = &sta.bundle;
    assert!(bundle.timing.is_some() && bundle.sdc.is_some() && bundle.sdf.is_some());
    assert_eq!(on(&app.left.scene, LayerId::TIMING_PATH).1, Some(false));
    assert!(
        app.cts_report().is_some(),
        "the SDC and SDF keep the latencies"
    );
}

#[test]
fn a_vcd_read_during_the_sandbox_waits_for_it_to_stop() {
    let lesson = load_lesson(2).unwrap();
    let mut app = App::from_lab_lesson(lesson, TerminalCaps::default(), SurfaceArg::Auto).unwrap();
    draw(&mut app, 160, 50);
    press(&mut app, 'S');
    assert_eq!(app.focus, Focus::Sandbox);
    let running = app.vcd().unwrap().data.timestamps().to_vec();
    app.set_vcd(tiny_vcd());
    assert_eq!(app.vcd().unwrap().data.timestamps(), running);
    press(&mut app, 'S');
    assert_eq!(app.vcd().unwrap().data.timestamps(), [0, 10]);
}

#[test]
fn a_vcd_read_with_the_cross_section_open_keeps_it_in_front() {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    let def = fixture("layout/alu_sky130.def");
    let phys = load_def(&def, Some(&lef), PdkPreset::Sky130).unwrap();
    let design = gate();
    let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
    let mut app = App::new_layout(phys, Some((design, xprobe)));
    draw(&mut app, 160, 50);
    press(&mut app, 'X');
    assert_eq!(app.focus, Focus::CrossSection);
    app.set_vcd(tiny_vcd());
    draw(&mut app, 160, 50);
    assert!(!app.cross_section().unwrap().area.is_empty());
    assert!(app.vcd().unwrap().area.is_empty());
    assert_eq!(app.focus, Focus::CrossSection);
}

#[test]
fn activity_of_another_source_than_a_shows_leaves_the_scene() {
    let mut app = App::new(gate());
    draw(&mut app, 120, 40);
    let before = on(&app.left.scene, LayerId::ACTIVITY_POWER);
    app.set_activity(load_saif(&fixture("synopsys/alu.saif")).unwrap());
    assert!(app.activity().is_none());
    assert_eq!(on(&app.left.scene, LayerId::ACTIVITY_POWER), before);
}

#[test]
fn files_read_around_a_watch_reload_stay_on_the_design_shown() {
    let mut app = App::new(gate());
    app.set_vcd(load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap());
    let (timing, cts) = load_timing_with_cts(&fixture("synopsys/alu_cts_timing.rpt")).unwrap();
    app.merge_timing_with_cts(timing, cts);
    let linked = |app: &App| !app.vcd().unwrap().rtl_link.matched.is_empty();
    assert!(linked(&app));

    // A failed reload keeps them; a clean one binds them to the new design.
    app.reload(Err(anyhow!("syntax error")));
    assert!(app.status.starts_with("Reload failed"));
    app.reload(Ok(gate()));
    assert!(linked(&app) && app.sta.as_ref().unwrap().bundle.timing.is_some());
    assert!(app.cts_report().is_some());

    // A file read after the reload joins the new design the same way.
    let mut app = App::new(gate());
    app.reload(Ok(gate()));
    app.set_vcd(load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap());
    assert!(linked(&app));
}
