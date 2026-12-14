//! Track V2-A: gliding cameras, input on the camera drawn, and the optical die
//! toggle (`D`) of the TUI, driven headlessly over the ICC2 learning-lab DEF.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::Design;
use sililand::phys::{
    CrossProbeMap, DieMap, DieTile, DrcReport, PdkStack, PhysicalLayout, load_def_with_stack,
    load_lef,
};
use sililand::scene::{Camera, Point};
use sililand::tui::{App, DieViewMode, Focus, LoadConfig, ViewMode};

const FRAME: Duration = Duration::from_millis(16);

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

fn alu() -> Design {
    LoadConfig {
        paths: vec![fixture("fixtures/synopsys/alu_syn.vg")],
        lib: vec![fixture("fixtures/synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap()
}

/// `alu_syn.vg` beside the ICC2 DEF in the Split view.
fn split() -> App {
    let design = alu();
    let phys = icc2_def();
    let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
    App::new_layout(phys, Some((design, xprobe)))
}

fn term() -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(160, 50)).unwrap()
}

/// The rows of a frame drawn.
fn draw(app: &mut App, t: &mut Terminal<TestBackend>) -> Vec<String> {
    t.draw(|f| app.render(f)).unwrap();
    let buf = t.backend().buffer();
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

fn top_line(app: &mut App, t: &mut Terminal<TestBackend>) -> String {
    draw(app, t).swap_remove(0)
}

/// The DEF alone, drawn once, with gliding cameras.
fn gliding_layout() -> App {
    let mut app = App::new_layout(icc2_def(), None);
    draw(&mut app, &mut term());
    app.set_smooth_camera(true);
    app
}

fn press(app: &mut App, c: char) -> bool {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) {
    app.handle_mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

fn click(app: &mut App, cell: (u16, u16)) {
    mouse(app, MouseEventKind::Down(MouseButton::Left), cell);
    mouse(app, MouseEventKind::Up(MouseButton::Left), cell);
}

/// The centre of a cell of the left canvas, relative to it, as input reads it.
fn local(app: &App, (column, row): (u16, u16)) -> (f64, f64) {
    let c = app.canvas();
    (f64::from(column - c.x) + 0.5, f64::from(row - c.y) + 0.5)
}

fn world_at(camera: Camera, (sx, sy): (f64, f64)) -> Point {
    camera.screen_to_world(sx, sy)
}

/// The world point the left pane draws at a cell.
fn drawn_at(app: &App, cell: (u16, u16)) -> Point {
    world_at(app.render_camera(false), local(app, cell))
}

/// The world point the left pane's camera glides to show at a cell.
fn target_at(app: &App, cell: (u16, u16)) -> Point {
    world_at(app.left.camera, local(app, cell))
}

fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6
}

fn same(a: Camera, b: Camera) -> bool {
    near(
        Point::new(a.offset_x, a.offset_y),
        Point::new(b.offset_x, b.offset_y),
    ) && (a.zoom / b.zoom - 1.0).abs() < 1e-12
}

/// Steps the left pane up to `frames` frames: each keeps `held` drawn at
/// `cell` and moves the zoom its share of the way to the target in log space.
fn glide(app: &mut App, frames: usize, cell: (u16, u16), held: Point) {
    let share = 1.0 - (-FRAME.as_secs_f64() / 0.055).exp();
    for _ in 0..frames {
        let (from, to) = (app.render_camera(false).zoom, app.left.camera.zoom);
        if !app.advance_camera(FRAME) {
            return;
        }
        let zoom = app.render_camera(false).zoom;
        let log_step = from * (to / from).powf(share);
        assert!(
            zoom == to || (zoom / log_step - 1.0).abs() < 1e-9,
            "{zoom} vs {log_step}"
        );
        assert!(near(drawn_at(app, cell), held));
    }
}

/// A die map over the chip, on the layout and on the scene of its pane.
fn inject_die_map(app: &mut App) {
    let phys = app.layout.phys.as_mut().unwrap();
    let tile = DieTile {
        density: 200,
        ..DieTile::default()
    };
    let map = Arc::new(DieMap {
        bounds: phys.bounds,
        width: 2,
        height: 2,
        tiles: vec![tile; 4],
    });
    phys.die_map = Some(Arc::clone(&map));
    let right = app.view_mode() == ViewMode::Split;
    app.pane_mut(right).scene.die_map = Some(map);
}

#[test]
fn wheel_and_key_zooms_glide_in_log_space_holding_the_world_under_the_cursor() {
    let mut app = gliding_layout();
    let c = app.canvas();
    let a = (c.x + c.width / 3, c.y + c.height / 3);
    let held = drawn_at(&app, a);
    let zoom = app.left.camera.zoom;
    // Notches in a row, each a frame into the glide of the last.
    for _ in 0..3 {
        mouse(&mut app, MouseEventKind::ScrollUp, a);
        assert!(app.camera_animating());
        assert!(near(target_at(&app, a), held));
        glide(&mut app, 1, a, held);
    }
    assert!((app.left.camera.zoom / (zoom * 1.15_f64.powi(3)) - 1.0).abs() < 1e-12);

    // The cursor moves on mid-glide: the next notches hold what is drawn there.
    let b = (c.x + c.width * 3 / 4, c.y + c.height / 2);
    let held = drawn_at(&app, b);
    mouse(&mut app, MouseEventKind::ScrollDown, b);
    glide(&mut app, 2, b, held);
    mouse(&mut app, MouseEventKind::ScrollUp, b);
    mouse(&mut app, MouseEventKind::ScrollUp, b);
    glide(&mut app, 1000, b, held);
    assert!(!app.camera_animating());
    assert_eq!(app.render_camera(false), app.left.camera);

    // `+` mid-glide holds the centre drawn, not the centre glided to.
    let (w, h) = (f64::from(c.width), f64::from(c.height));
    mouse(&mut app, MouseEventKind::ScrollUp, a);
    app.advance_camera(FRAME);
    let centre = app.render_camera(false).screen_to_world(w / 2.0, h / 2.0);
    assert!(!near(
        app.left.camera.screen_to_world(w / 2.0, h / 2.0),
        centre
    ));
    press(&mut app, '+');
    assert!(near(
        app.left.camera.screen_to_world(w / 2.0, h / 2.0),
        centre
    ));
}

#[test]
fn drags_clicks_rulers_and_n_act_on_the_camera_drawn() {
    let mut app = gliding_layout();
    let c = app.canvas();
    let mid = (c.x + c.width / 2, c.y + c.height / 2);
    // A drag mid-glide carries what is drawn under the hand one to one and
    // ends the glide; `z` goes back to the zoom it cut short.
    for _ in 0..3 {
        press(&mut app, '+');
    }
    app.advance_camera(FRAME);
    let zoomed = app.left.camera;
    let grabbed = drawn_at(&app, mid);
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), mid);
    for to in [(mid.0 + 7, mid.1 + 3), (mid.0 + 5, mid.1 + 3)] {
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), to);
        assert!(!app.camera_animating());
        assert!(near(drawn_at(&app, to), grabbed));
    }
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        (mid.0 + 5, mid.1 + 3),
    );
    press(&mut app, 'z');
    assert!(same(app.left.camera, zoomed));
    while app.advance_camera(FRAME) {}

    // A click mid-glide selects what is drawn under it.
    press(&mut app, '+');
    press(&mut app, '+');
    app.advance_camera(FRAME);
    let (cell, drawn) = {
        let scene = &app.left.scene;
        let hit = |camera: Camera, cell| {
            scene.hit_test(world_at(camera, local(&app, cell)), 0.75 / camera.zoom)
        };
        let mut cells =
            (c.y..c.y + c.height).flat_map(|r| (c.x..c.x + c.width).map(move |x| (x, r)));
        cells
            .find_map(|cell| {
                let drawn = hit(app.render_camera(false), cell);
                (drawn.is_some() && drawn != hit(app.left.camera, cell)).then_some((cell, drawn))
            })
            .expect("a cell that the glide still shows another item at")
    };
    click(&mut app, cell);
    assert_eq!(app.selected, drawn);
    while app.advance_camera(FRAME) {}

    // The ruler takes its points where they are drawn, during a pan glide.
    press(&mut app, 'd');
    press(&mut app, 'L');
    let (w, h) = (f64::from(c.width), f64::from(c.height));
    let centre = app.render_camera(false).screen_to_world(w / 2.0, h / 2.0);
    assert!(!near(
        app.left.camera.screen_to_world(w / 2.0, h / 2.0),
        centre
    ));
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.ruler.unwrap().a, Some(centre));
    let corner = (c.x + 3, c.y + 2);
    let b = drawn_at(&app, corner);
    assert!(!near(target_at(&app, corner), b));
    click(&mut app, corner);
    assert_eq!(app.ruler.unwrap().b, Some(b));
    press(&mut app, 'd');

    // `n` and `N` step through what is drawn while the camera glides off
    // the chip.
    let chip = app.layout.phys.as_ref().unwrap().bounds;
    for key in ['n', 'N'] {
        app.left.camera.offset_x += 10.0 * chip.width();
        app.selected = None;
        let view = app.render_camera(false).viewport_aabb(w, h);
        press(&mut app, key);
        let selected = app.selected.expect("an item drawn on screen");
        let items = app.left.scene.items.iter();
        assert!(
            items
                .filter(|i| i.design_ref == Some(selected))
                .any(|i| i.try_bounds().is_some_and(|b| b.intersects(view))),
            "{key}"
        );
    }
}

#[test]
fn the_die_badge_follows_optical_activation_and_d_switches_to_cad() {
    let mut app = split();
    app.set_drc(DrcReport {
        cell_name: "alu_top".into(),
        ..DrcReport::default()
    });
    let mut t = term();
    // Indexed DEF builds a real DieMap, so [Die] shows at fit; clearing it
    // hides the badge until one is attached.
    let line = top_line(&mut app, &mut t);
    assert!(
        line.contains("DRC: 0 clean") && line.contains(" ─ [Die]"),
        "{line}"
    );
    app.right.scene.die_map = None;
    assert!(!top_line(&mut app, &mut t).contains("[Die]"), "no die map");
    inject_die_map(&mut app);
    let line = top_line(&mut app, &mut t);
    assert!(
        line.contains("DRC: 0 clean") && line.contains(" ─ [Die]"),
        "{line}"
    );
    let mut die = |app: &mut App| top_line(app, &mut t).contains("[Die]");

    // A depth limit and a hidden or faded physical layer show the CAD
    // layers; undoing each brings the die back.
    press(&mut app, '<');
    assert!(!die(&mut app));
    press(&mut app, '>');
    assert!(die(&mut app));
    app.focus = Focus::Layers;
    let phys = app.layout.phys.as_ref().unwrap();
    app.layout.layer_cursor = phys.layers.iter().position(|l| l.id.is_physical()).unwrap();
    press(&mut app, ' ');
    assert!(!die(&mut app));
    press(&mut app, ' ');
    assert!(die(&mut app));
    press(&mut app, 'o');
    assert!(!die(&mut app));
    for _ in 0..3 {
        press(&mut app, 'o');
    }
    assert!(die(&mut app));
    // Far in, the die blends away and the badge with it.
    app.focus = Focus::RightCanvas;
    for _ in 0..8 {
        press(&mut app, '+');
    }
    assert!(!die(&mut app));
    press(&mut app, 'f');
    assert!(die(&mut app));

    // `D` shows the CAD layers at every zoom; held, it does not repeat.
    assert!(press(&mut app, 'D'));
    assert_eq!(
        (app.layout.die_view, app.status.as_str()),
        (DieViewMode::Cad, "Die view: CAD")
    );
    let line = top_line(&mut app, &mut t);
    assert!(
        line.contains("DRC: 0 clean") && line.contains(" ─ [CAD]") && !line.contains("[Die]"),
        "{line}"
    );
    let held = KeyEvent {
        kind: KeyEventKind::Repeat,
        ..KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT)
    };
    assert!(!app.handle_key(held));
    assert_eq!(app.layout.die_view, DieViewMode::Cad);
    press(&mut app, 'D');
    assert_eq!(app.status, "Die view: Auto (optical)");
    app.focus = Focus::Layers;
    press(&mut app, ' ');
    press(&mut app, 'D');
    press(&mut app, 'D');
    assert_eq!(app.status, "Die view: Auto (CAD active)");
    assert!(!top_line(&mut app, &mut t).contains("[Die]"));
}

#[test]
fn help_lists_d_after_the_drc_steps_and_d_does_nothing_outside_a_layout() {
    let mut app = split();
    let mut t = term();
    press(&mut app, '?');
    let rows = draw(&mut app, &mut t);
    let y = |what: &str| {
        (rows.iter().position(|l| l.contains(what)))
            .unwrap_or_else(|| panic!("{what}\n{}", rows.join("\n")))
    };
    let d = y("Layout: toggle optical die / CAD view");
    assert!(y("Layout: prev / next DRC violation") < d && d < y("Save view as"));
    assert!(rows[d].contains(" D "));
    press(&mut app, '?');

    // The schematic of a layout, and RTL alone.
    press(&mut app, 'v');
    press(&mut app, 'v');
    assert_eq!(app.view_mode(), ViewMode::Schematic);
    let mut rtl = App::new(alu());
    for app in [&mut app, &mut rtl] {
        app.status.clear();
        assert!(!press(app, 'D'));
        assert_eq!(
            (app.layout.die_view, app.status.as_str()),
            (DieViewMode::Auto, "")
        );
    }
}
