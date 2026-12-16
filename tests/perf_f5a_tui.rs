//! Phase F5A: overlay toggles that flip their layer in place, one overlay
//! redrawn as a whole redraw would draw it, and the tree, search list,
//! Inspector and export of designs too large to draw whole.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::Design;
use sililand::power::load_report_power;
use sililand::scene::{LayerId, Scene};
use sililand::sta::{CtsReport, StaBundle, load_sdc, parse_timing_with_cts};
use sililand::tui::{App, Focus, LoadConfig, Modal};
use sililand::verilog::{ParseOptions, parse_verilog};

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

/// The timing paths, clocks and clock latencies of the ALU netlist.
fn sta() -> (StaBundle, CtsReport) {
    let src = fs::read_to_string(fixture("synopsys/alu_cts_timing.rpt")).unwrap();
    let (timing, cts) = parse_timing_with_cts(&src, "alu_cts_timing.rpt").unwrap();
    let sta = StaBundle {
        timing: Some(timing),
        sdc: Some(load_sdc(&fixture("synopsys/alu.sdc")).unwrap()),
        ..StaBundle::default()
    };
    (sta, cts)
}

/// An empty directory for one test, which the test removes.
fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("perf_f5a_{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// `top` with `n` instances of a one-port cell, all on net `clk`.
fn fanout(n: usize, name: &str) -> Design {
    let mut src = String::from("module leaf (input wire a);\nendmodule\n\n");
    src.push_str("module top (input wire clk);\n");
    for i in 0..n {
        writeln!(src, "    leaf u{i} (.a(clk));").unwrap();
    }
    src.push_str("endmodule\n");
    let dir = tmp(name);
    let path = dir.join("fanout.v");
    fs::write(&path, src).unwrap();
    let design = parse_verilog(&ParseOptions {
        paths: vec![path],
        ..Default::default()
    })
    .unwrap();
    fs::remove_dir_all(dir).unwrap();
    design
}

fn key(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn keys(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c));
    }
}

fn draw(app: &mut App, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    let buf = term.backend().buffer();
    let rows = (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>());
    rows.collect::<Vec<_>>().join("\n")
}

/// The items on layer `id`, and whether it shows.
fn on(scene: &Scene, id: LayerId) -> (usize, Option<bool>) {
    let items = scene.items.iter().filter(|it| it.layer == id).count();
    (
        items,
        scene.layers.iter().find(|l| l.id == id).map(|l| l.visible),
    )
}

/// The layers in order with whether each shows, and the layer of each item.
fn drawn(scene: &Scene) -> (Vec<(LayerId, bool)>, Vec<LayerId>) {
    let layers = scene.layers.iter().map(|l| (l.id, l.visible)).collect();
    (layers, scene.items.iter().map(|it| it.layer).collect())
}

#[test]
fn t_and_x_hide_and_show_their_layer_in_place() {
    let mut app = App::new(gate());
    app.set_sta(sta().0);
    for (c, id) in [('t', LayerId::TIMING_PATH), ('x', LayerId::CLOCK_TREE)] {
        let (items, shown) = on(&app.left.scene, id);
        assert!(items > 0 && shown == Some(true), "{c}: {items} {shown:?}");
        keys(&mut app, &c.to_string());
        assert_eq!(on(&app.left.scene, id), (items, Some(false)), "{c}");
        keys(&mut app, &c.to_string());
        assert_eq!(on(&app.left.scene, id), (items, Some(true)), "{c}");
    }
}

#[test]
fn one_overlay_drawn_again_matches_a_whole_redraw() {
    let (sta, cts) = sta();
    let power = load_report_power(&fixture("synopsys/alu_power.rpt")).unwrap();
    let app = |keys_in: &str| {
        let mut app = App::new(gate());
        app.set_sta(sta.clone());
        app.set_activity(power.clone());
        app.set_cts_report(cts.clone());
        keys(&mut app, keys_in);
        app
    };
    // Hidden, the skew layer is listed and draws nothing.
    assert_eq!(
        on(&app("").left.scene, LayerId::CLOCK_SKEW),
        (0, Some(false))
    );

    // A, Y and } in either order redraw one overlay each.
    let one = app("YA}t");
    let other = app("AY}t");
    assert!(on(&one.left.scene, LayerId::ACTIVITY_POWER).0 > 0);
    assert!(on(&one.left.scene, LayerId::CLOCK_SKEW).1 == Some(true));
    assert_eq!(drawn(&one.left.scene), drawn(&other.left.scene));

    // P twice draws the schematic and every overlay again.
    let mut whole = app("YA}t");
    whole.set_show_pg(!whole.show_pg);
    whole.set_show_pg(!whole.show_pg);
    assert_eq!(drawn(&one.left.scene), drawn(&whole.left.scene));
}

#[test]
fn the_tree_lists_and_opens_each_row_of_a_deep_path() {
    let design = parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/04_rv32i_mini")],
        ..Default::default()
    })
    .unwrap();
    let mut app = App::new(design);
    app.focus = Focus::Hierarchy;
    let rows = app.tree_rows();
    assert_eq!(app.tree_row_count(), rows.len());
    // Open the deepest row that has children, then count again.
    let deep = (rows.iter().rev())
        .find(|row| {
            let mut probe = App::new(app.design.clone().unwrap());
            probe.focus = Focus::Hierarchy;
            probe.tree_cursor = rows.iter().position(|r| r == *row).unwrap();
            key(&mut probe, KeyCode::Enter);
            probe.path.0 == **row
        })
        .cloned()
        .unwrap();
    app.tree_cursor = rows.iter().position(|r| *r == deep).unwrap();
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.path.0, deep);
    let rows = app.tree_rows();
    assert_eq!(app.tree_row_count(), rows.len());
    for (at, row) in rows.iter().enumerate() {
        let mut probe = App::new(app.design.clone().unwrap());
        probe.focus = Focus::Hierarchy;
        probe.path = app.path.clone();
        probe.tree_cursor = at;
        key(&mut probe, KeyCode::Enter);
        let opened = &probe.path.0;
        assert!(opened == row || opened[..] == row[..row.len() - 1], "{at}");
    }
}

#[test]
fn the_tree_draws_the_rows_around_its_cursor() {
    let mut app = App::new(fanout(400, "tree"));
    app.focus = Focus::Hierarchy;
    assert_eq!(app.tree_row_count(), 401);
    app.tree_cursor = 400;
    let screen = draw(&mut app, 160, 40);
    assert!(screen.contains("u399"), "{screen}");
    assert!(!screen.contains("u0 "), "{screen}");
}

#[test]
fn search_lists_a_page_of_hits_and_down_reads_the_next() {
    let mut app = App::new(fanout(250, "search"));
    keys(&mut app, "/u");
    let count = |app: &App| match &app.modal {
        Some(Modal::Search(s)) => (s.matches().len(), s.truncated(), s.cursor),
        _ => panic!("search is open"),
    };
    assert_eq!(count(&app), (200, true, 0));
    for _ in 0..199 {
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(count(&app), (200, true, 199));
    key(&mut app, KeyCode::Down);
    let (hits, truncated, cursor) = count(&app);
    assert!(hits > 200 && cursor == 200, "{hits} {truncated} {cursor}");
    // Typing starts over from the first page.
    keys(&mut app, "1");
    let (hits, _, cursor) = count(&app);
    assert!(hits <= 200 && cursor == 0, "{hits} {cursor}");
    let screen = draw(&mut app, 120, 40);
    assert!(screen.contains("u1 "), "{screen}");
}

#[test]
fn the_inspector_lists_a_wide_net_up_to_its_first_200_endpoints() {
    let mut app = App::new(fanout(250, "inspector"));
    keys(&mut app, "/clk");
    let Some(Modal::Search(search)) = &app.modal else {
        panic!("search is open");
    };
    let net = (search.matches().iter())
        .position(|hit| hit.kind == "net")
        .unwrap();
    for _ in 0..net {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    let screen = draw(&mut app, 200, 300);
    let more: Vec<&str> = screen.lines().filter(|l| l.contains(" more")).collect();
    assert_eq!(more.len(), 1, "{}", app.status);
    assert!(more[0].contains("… 51 more"), "{}", more[0]);
}

#[test]
fn export_of_a_module_too_large_to_draw_fails_before_writing() {
    let mut app = App::new(fanout(50_001, "export_design"));
    let dir = tmp("export");
    app.export_dir = dir.clone();
    keys(&mut app, "e");
    assert!(app.status.starts_with("Export failed"), "{}", app.status);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::remove_dir_all(dir).unwrap();
}
