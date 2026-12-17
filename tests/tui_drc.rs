//! Track S4-D: the DRC overlay (`V`), violation jumps (`(` / `)`), Inspector, top
//! bar and Help of the TUI, driven headlessly with S4.0 DRC types built in
//! place over the ICC2 learning-lab DEF.

use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use sililand::ir::DesignRef;
use sililand::phys::{
    CrossProbeMap, DrcGeom, DrcReport, DrcRule, DrcViolation, PdkStack, PhysicalLayout,
    load_def_with_stack, load_lef, load_spef,
};
use sililand::scene::{Aabb, LayerId, Point};
use sililand::sta::{StaBundle, load_sdc, load_timing};
use sililand::tui::{App, Focus, LoadConfig, ViewMode};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn icc2_def() -> PhysicalLayout {
    let stack = PdkStack::from_layer_map_file(&fixture("fixtures/synopsys/mini_pdk.tf")).unwrap();
    let lef = load_lef(&[fixture("fixtures/layout/alu_sky130.lef")]).unwrap();
    load_def_with_stack(
        &fixture("fixtures/synopsys/alu_icc2.def"),
        Some(&lef),
        &stack,
    )
    .unwrap()
}

/// `alu_syn.vg` beside the ICC2 DEF in the Split view.
fn split() -> App {
    let design = LoadConfig {
        paths: vec![fixture("fixtures/synopsys/alu_syn.vg")],
        lib: vec![fixture("fixtures/synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let phys = icc2_def();
    let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
    App::new_layout(phys, Some((design, xprobe)))
}

fn rule(name: &str, description: &str) -> DrcRule {
    DrcRule {
        name: name.into(),
        description: description.to_string(),
    }
}

fn violation(rule_idx: usize, geom: DrcGeom) -> DrcViolation {
    let pts: Vec<Point> = match &geom {
        DrcGeom::Box(b) => vec![Point::new(b.min_x, b.min_y), Point::new(b.max_x, b.max_y)],
        DrcGeom::Polygon(pts) => pts.clone(),
        DrcGeom::Edges(edges) => edges.iter().flat_map(|&(a, b)| [a, b]).collect(),
    };
    let bbox_um = pts
        .iter()
        .map(|&p| Aabb::new(p.x, p.y, p.x, p.y))
        .reduce(Aabb::union)
        .unwrap();
    DrcViolation {
        rule_idx,
        geom,
        bbox_um,
    }
}

fn edge(x0: f64, y0: f64, x1: f64, y1: f64) -> (Point, Point) {
    (Point::new(x0, y0), Point::new(x1, y1))
}

/// Four rules, one violation each, inside the 80 × 50 μm `alu_top` die.
fn report() -> DrcReport {
    DrcReport {
        cell_name: "alu_top".into(),
        rules: vec![
            rule("M1.S.1", "Metal1 spacing < 0.14 um\nSee the PDK rule deck"),
            rule("M2.W.1", "Metal2 width < 0.14 um"),
            rule("VIA1.E.1", "Via1 enclosure by met1 < 0.03 um"),
            rule("POLY.D.1", ""),
        ],
        violations: vec![
            violation(
                0,
                DrcGeom::Edges(vec![
                    edge(10.0, 10.0, 14.0, 10.0),
                    edge(10.0, 11.0, 14.0, 11.0),
                ]),
            ),
            violation(1, DrcGeom::Box(Aabb::new(30.0, 20.0, 31.0, 20.5))),
            violation(
                2,
                DrcGeom::Polygon(vec![
                    Point::new(50.0, 30.0),
                    Point::new(52.0, 30.0),
                    Point::new(52.0, 32.0),
                    Point::new(51.0, 33.0),
                    Point::new(50.0, 32.0),
                ]),
            ),
            violation(
                3,
                DrcGeom::Edges(vec![
                    edge(60.0, 40.0, 66.0, 40.0),
                    edge(60.0, 42.0, 66.0, 42.0),
                ]),
            ),
        ],
    }
}

fn press(app: &mut App, c: char) {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
}

fn term(w: u16, h: u16) -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(w, h)).unwrap()
}

/// Draws a frame; the text of the cells in `area`, or the whole screen,
/// each row trimmed and the rows joined by one space so wrapped lines read on.
fn draw(app: &mut App, t: &mut Terminal<TestBackend>, area: Option<Rect>) -> String {
    t.draw(|f| app.render(f)).unwrap();
    let buf = t.backend().buffer();
    let area = area.unwrap_or(buf.area);
    let rows: Vec<String> = (area.y..area.y + area.height)
        .map(|y| {
            let row: String = (area.x..area.x + area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect();
            row.trim().to_string()
        })
        .collect();
    rows.join(" ")
}

/// The Inspector column of a 160-column frame, inside its border.
fn inspector(app: &mut App, t: &mut Terminal<TestBackend>) -> String {
    let h = t.backend().buffer().area.height;
    draw(app, t, Some(Rect::new(160 - 35, 1, 34, h - 2)))
}

fn top_bar(app: &mut App, t: &mut Terminal<TestBackend>) -> String {
    draw(app, t, Some(Rect::new(0, 0, 160, 1)))
}

/// The world point at the centre of a pane.
fn centre(app: &App, right: bool) -> Point {
    let r = if right {
        app.right_canvas()
    } else {
        app.canvas()
    };
    (app.pane(right).camera).screen_to_world(f64::from(r.width) / 2.0, f64::from(r.height) / 2.0)
}

fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6
}

fn count(app: &App, right: bool, id: LayerId) -> usize {
    let scene = &app.pane(right).scene;
    scene.items.iter().filter(|i| i.layer == id).count()
}

fn group_body<'a>(svg: &'a str, id: &str) -> Option<&'a str> {
    let start = svg.find(&format!("id=\"{id}\""))?;
    let rest = &svg[start..];
    Some(&rest[..rest.find("</g>")?])
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("tui_drc_{}_{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn split_jumps_focus_the_layout_pane_at_its_zoom_and_undo_and_export_follow() {
    let dir = tmp("split");
    let mut app = split();
    app.set_drc(report());
    app.export_dir = dir.clone();
    let mut t = term(160, 50);
    draw(&mut app, &mut t, None);
    assert_eq!(app.view_mode(), ViewMode::Split);
    assert_eq!(app.focus, Focus::Canvas);
    assert_eq!(app.layout.drc_cursor, Some(0));
    let (left, before, zoom) = (app.left.camera, centre(&app, true), app.right.camera.zoom);

    press(&mut app, ')');
    assert_eq!(app.focus, Focus::RightCanvas);
    assert_eq!(app.layout.drc_cursor, Some(1));
    assert_eq!(app.status, "DRC 2/4: M2.W.1 — Metal2 width < 0.14 um");
    let target = report().violations[1].world_bbox().center();
    assert!(near(centre(&app, true), target), "{:?}", centre(&app, true));
    assert_eq!(app.right.camera.zoom, zoom, "the jump keeps the zoom");
    assert_eq!(app.left.camera, left, "the schematic pane stays");
    let labels: Vec<&sililand::scene::Primitive> = (app.right.scene.items.iter())
        .filter(|i| i.layer == LayerId::DRC_MARKERS)
        .map(|i| &i.primitive)
        .collect();
    assert!(
        labels.iter().any(|p| matches!(p,
            sililand::scene::Primitive::Label { text, .. } if text == "#2 M2.W.1")),
        "{labels:?}"
    );

    // `z` steps the right pane back to its centre and zoom.
    press(&mut app, 'z');
    assert!(near(centre(&app, true), before));
    assert_eq!(app.right.camera.zoom, zoom);
    assert_eq!(app.left.camera, left);

    // `e` saves the layout with every marker, on screen or not.
    press(&mut app, ')');
    assert_eq!(app.layout.drc_cursor, Some(2));
    press(&mut app, 'e');
    let path = PathBuf::from(app.status.strip_prefix("Saved ").expect(&app.status));
    let svg = fs::read_to_string(&path).unwrap();
    let drc = group_body(&svg, "layer-drc").expect("layer-drc group");
    // Each edge is its own two-point polyline: chip y up, SVG y down, 10 per μm.
    for points in [
        "100.000,-100.000 140.000,-100.000",
        "100.000,-110.000 140.000,-110.000",
        "600.000,-400.000 660.000,-400.000",
        "600.000,-420.000 660.000,-420.000",
    ] {
        assert!(
            drc.contains(&format!("<polyline points=\"{points}\"")),
            "{points}\n{drc}"
        );
    }
    assert_eq!(drc.matches("<polyline").count(), 4, "{drc}");
    assert!(
        drc.contains(r#"<rect x="300.000" y="-205.000" width="10.000" height="5.000""#),
        "{drc}"
    );
    assert!(
        drc.contains("500.000,-300.000 520.000,-300.000 520.000,-320.000 510.000,-330.000"),
        "{drc}"
    );
    assert!(drc.contains("#3 VIA1.E.1"), "{drc}");
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&dir).unwrap();
}

#[test]
fn drc_rc_and_timing_overlays_coexist_with_drc_on_top() {
    let mut app = split();
    app.set_sta(StaBundle {
        timing: Some(load_timing(&fixture("fixtures/synopsys/alu_timing.rpt")).unwrap()),
        sdc: Some(load_sdc(&fixture("fixtures/synopsys/alu.sdc")).unwrap()),
        sdf: None,
    });
    app.set_spef(load_spef(&fixture("fixtures/synopsys/alu.spef")).unwrap());
    app.set_drc(report());
    let mut t = term(160, 50);
    draw(&mut app, &mut t, None);
    let sta =
        |app: &App| count(app, true, LayerId::TIMING_PATH) + count(app, true, LayerId::CLOCK_TREE);
    let all = |app: &App| {
        (
            count(app, true, LayerId::PARASITIC_RC),
            sta(app),
            count(app, true, LayerId::DRC_MARKERS),
        )
    };
    let (rc, timing, drc) = all(&app);
    assert!(rc > 0 && timing > 0 && drc > 0, "{:?}", all(&app));

    // Each key changes its own overlay only.
    press(&mut app, 'w');
    assert_eq!(all(&app), (0, timing, drc));
    press(&mut app, 'w');
    assert_eq!(all(&app), (rc, timing, drc));
    press(&mut app, '}');
    press(&mut app, ')');
    assert_eq!(app.layout.drc_cursor, Some(1));
    let (rc2, timing2, drc2) = all(&app);
    assert!(rc2 > 0 && timing2 > 0 && drc2 > 0, "{:?}", all(&app));
    press(&mut app, 'V');
    assert_eq!(all(&app), (rc2, timing2, 0));
    press(&mut app, 'V');
    assert_eq!(all(&app), (rc2, timing2, drc2));

    let layers = &app.right.scene.layers;
    let z = |id| layers.iter().find(|l| l.id == id).map(|l| l.z_order);
    let top = layers.iter().map(|l| l.z_order).max();
    assert_eq!(z(LayerId::DRC_MARKERS), top);
    for id in [LayerId::PARASITIC_RC, LayerId::TIMING_PATH] {
        assert!(z(id) < z(LayerId::DRC_MARKERS), "{id:?}");
    }
    let screen = top_bar(&mut app, &mut t);
    assert!(
        screen.contains("[STA: 2/") && screen.contains("[RC: ON]") && screen.contains("DRC: 2/4"),
        "{screen}"
    );
}

#[test]
fn v_hides_and_shows_the_markers_and_a_new_report_starts_at_its_first() {
    let mut app = App::new_layout(icc2_def(), None);
    app.set_drc(report());
    let mut t = term(160, 50);
    draw(&mut app, &mut t, None);
    let shown = count(&app, false, LayerId::DRC_MARKERS);
    assert!(shown >= 4, "{shown}");
    assert!(top_bar(&mut app, &mut t).contains("DRC: 1/4"));

    press(&mut app, 'V');
    assert_eq!(app.status, "DRC overlay: OFF");
    assert_eq!(count(&app, false, LayerId::DRC_MARKERS), 0);
    assert!(app.left.scene.layer(LayerId::DRC_MARKERS).is_none());
    assert!(top_bar(&mut app, &mut t).contains("DRC: 4 (off)"));
    press(&mut app, 'V');
    assert_eq!(app.status, "DRC overlay: ON (4 violations)");
    assert_eq!(count(&app, false, LayerId::DRC_MARKERS), shown);

    // `(` from the first wraps to the last; a jump shows hidden markers.
    press(&mut app, 'V');
    press(&mut app, '(');
    assert_eq!(app.layout.drc_cursor, Some(3));
    assert!(app.layout.drc_visible);
    assert_eq!(app.status, "DRC 4/4: POLY.D.1");
    press(&mut app, ')');
    assert_eq!(app.layout.drc_cursor, Some(0));
    assert_eq!(app.status, "DRC 1/4: M1.S.1 — Metal1 spacing < 0.14 um");
    press(&mut app, ')');
    press(&mut app, ')');
    assert_eq!(app.layout.drc_cursor, Some(2));

    // A new report goes back to its first violation, drawn and inspected at once.
    let mut next = report();
    next.rules[0].name = "M1.S.2".into();
    next.violations.truncate(1);
    app.set_drc(next);
    assert_eq!(app.layout.drc_cursor, Some(0));
    let text = inspector(&mut app, &mut t);
    assert!(
        text.contains("Rule      M1.S.2") && text.contains("#1/1"),
        "{text}"
    );
    assert!(text.contains("1 violation, 4 rules, overlay on"), "{text}");
    assert!(app.left.scene.items.iter().any(|i| matches!(&i.primitive,
        sililand::scene::Primitive::Label { text, .. } if text == "#1 M1.S.2")));
    press(&mut app, 'V');
    press(&mut app, 'V');
    assert_eq!(app.status, "DRC overlay: ON (1 violation)");
}

#[test]
fn a_clean_report_answers_every_drc_key_without_markers() {
    let mut app = App::new_layout(icc2_def(), None);
    app.set_drc(DrcReport {
        cell_name: "alu_top".into(),
        ..DrcReport::default()
    });
    let mut t = term(160, 50);
    draw(&mut app, &mut t, None);
    assert_eq!(app.layout.drc_cursor, None);
    assert!(top_bar(&mut app, &mut t).contains("DRC: 0 clean"));
    let camera = app.left.camera;
    for c in ['(', ')'] {
        press(&mut app, c);
        assert_eq!(app.status, "DRC: 0 violations");
        assert_eq!(app.layout.drc_cursor, None);
    }
    assert_eq!(app.left.camera, camera);
    press(&mut app, 'V');
    assert_eq!(app.status, "DRC overlay: OFF");
    press(&mut app, 'V');
    assert_eq!(app.status, "DRC overlay: ON (clean)");
    assert_eq!(count(&app, false, LayerId::DRC_MARKERS), 0);
    assert!(top_bar(&mut app, &mut t).contains("DRC: 0 clean"));
    assert!(inspector(&mut app, &mut t).contains("0 violations (clean)"));

    // Without a layout on screen the keys do nothing.
    let design = LoadConfig {
        paths: vec![fixture("fixtures/synopsys/alu_syn.vg")],
        lib: vec![fixture("fixtures/synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let mut schematic = App::new(design);
    schematic.set_drc(report());
    for c in ['V', '(', ')'] {
        press(&mut schematic, c);
        assert!(schematic.status.is_empty(), "{c}: {}", schematic.status);
    }
    assert_eq!(schematic.layout.drc_cursor, Some(0));
    let mut split = split();
    split.set_drc(report());
    draw(&mut split, &mut t, None);
    press(&mut split, 'v');
    press(&mut split, 'v');
    assert_eq!(split.view_mode(), ViewMode::Schematic);
    press(&mut split, ')');
    assert!(split.status.is_empty(), "{}", split.status);
    assert_eq!(split.layout.drc_cursor, Some(0));
}

#[test]
fn the_inspector_shows_the_active_violation_beside_any_selection() {
    let mut app = App::new_layout(icc2_def(), None);
    app.set_drc(report());
    let mut t = term(160, 50);

    // The lone chip's lines end early; the DRC lines follow them.
    let text = inspector(&mut app, &mut t);
    for want in [
        "Chip alu_top",
        "DRC alu_top",
        "4 violations, 4 rules, overlay on",
        "Violation #1/4",
        "Rule      M1.S.1",
        "Metal1 spacing < 0.14 um",
        "See the PDK rule deck",
        "Kind      Edges (2 segs)",
        "(10.000, 10.000)..(14.000, 11.000) μm",
        "4.000 × 1.000 μm",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    press(&mut app, ')');
    let text = inspector(&mut app, &mut t);
    assert!(
        text.contains("Kind      Box") && text.contains("(30.000, 20.000)..(31.000, 20.500) μm")
    );
    press(&mut app, ')');
    press(&mut app, 'V');
    assert!(inspector(&mut app, &mut t).contains("Polygon (5 pts)"));
    assert!(inspector(&mut app, &mut t).contains("overlay off"));

    // A selected cell, here and in Split, keeps the DRC lines under it.
    let phys = app.layout.phys.as_ref().unwrap();
    let u_rf = phys
        .components
        .iter()
        .find(|c| c.inst_name == "u_rf")
        .unwrap()
        .id;
    app.selected = Some(DesignRef::PhysicalCell(u_rf));
    let text = inspector(&mut app, &mut t);
    assert!(
        text.contains("Cell u_rf") && text.contains("Rule      VIA1.E.1"),
        "{text}"
    );
    assert!(
        text.contains("(50.000, 30.000)..(52.000, 33.000) μm"),
        "{text}"
    );

    let mut split = split();
    split.set_drc(report());
    split.selected = Some(DesignRef::PhysicalCell(u_rf));
    let text = inspector(&mut split, &mut t);
    assert!(
        text.contains("Cell u_rf") && text.contains("Rule      M1.S.1"),
        "{text}"
    );
}

#[test]
fn help_lists_the_drc_keys_after_w_and_still_scrolls_to_the_end() {
    let mut app = App::new_layout(icc2_def(), None);
    let mut t = term(120, 56);
    press(&mut app, '?');
    t.draw(|f| app.render(f)).unwrap();
    let buf = t.backend().buffer();
    let rows: Vec<String> = (0..56)
        .map(|y| (0..120).map(|x| buf[(x, y)].symbol()).collect())
        .collect();
    let y = |what: &str| {
        rows.iter()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("{what}\n{}", rows.join("\n")))
    };
    let w = y("Toggle SPEF parasitic RC heatmap");
    assert_eq!(y("Layout: toggle DRC violation overlay"), w + 1);
    assert_eq!(y("Layout: prev / next DRC violation"), w + 2);
    assert!(rows[w + 1].contains(" V ") && rows[w + 2].contains(" ( / ) "));
    assert!(y("Search its cells and nets") > w + 2);

    let mut t = term(120, 24);
    let first = draw(&mut app, &mut t, None);
    assert!(first.contains("Pan (k pans up)") && !first.contains("DRC violation"));
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    let last = draw(&mut app, &mut t, None);
    assert!(
        last.contains("prev / next DRC violation") && last.contains("Search its cells and nets")
    );
}
