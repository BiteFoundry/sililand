use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use crossterm::event::{
    KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use super::*;
use std::sync::Arc;

use crate::ir::NetId;
use crate::phys::{CellRef, DieMap, DieTile, PdkPreset, load_def, load_gds, load_lef};
use crate::render::FrameContext;
use crate::scene::{LayerId, Primitive, SceneItem};
use crate::tui::input::PAN_X;
use crate::verilog::{ParseOptions, parse_verilog};

/// Keeps the scene generation and overlay flag of each frame drawn.
struct Spy(Rc<RefCell<Vec<(u64, bool)>>>);

impl RenderSurface for Spy {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::Box
    }

    fn render(
        &mut self,
        _: &Scene,
        _: &Camera,
        _: Option<DesignRef>,
        _: Rect,
        _: &mut Buffer,
        ctx: crate::render::FrameContext,
    ) {
        self.0.borrow_mut().push((ctx.scene_gen, ctx.obscured));
    }
}

fn chip() -> PhysicalLayout {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/sample_chip.gds");
    load_gds(&path, None, PdkPreset::Sky130).unwrap()
}

fn press(app: &mut App, c: char) -> bool {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn rtl(rel: &str) -> Design {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/verilog")
        .join(rel);
    parse_verilog(&ParseOptions {
        paths: vec![path],
        ..Default::default()
    })
    .unwrap()
}

fn drawn(mut app: App, w: u16, h: u16) -> (App, Terminal<TestBackend>) {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    (app, term)
}

fn split() -> App {
    split_of("01_counter.v")
}

/// An RTL file beside the chip layout, in Split.
fn split_of(file: &str) -> App {
    let design = rtl(file);
    let phys = chip();
    let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
    App::new_layout(phys, Some((design, xprobe)))
}

fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> bool {
    app.handle_key(KeyEvent::new_with_kind(code, modifiers, kind))
}

fn click(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) -> bool {
    app.handle_mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn same_view(a: Camera, b: Camera) -> bool {
    (a.offset_x - b.offset_x).abs() < 1e-9
        && (a.offset_y - b.offset_y).abs() < 1e-9
        && (a.zoom - b.zoom).abs() < 1e-12
}

/// Keeps the context of each frame drawn, as a surface of its kind.
struct Frames(SurfaceKind, Rc<RefCell<Vec<FrameContext>>>);

impl RenderSurface for Frames {
    fn kind(&self) -> SurfaceKind {
        self.0
    }

    fn render(
        &mut self,
        _: &Scene,
        _: &Camera,
        _: Option<DesignRef>,
        _: Rect,
        _: &mut Buffer,
        ctx: FrameContext,
    ) {
        self.1.borrow_mut().push(ctx);
    }
}

type CtxFrames = Rc<RefCell<Vec<(FrameContext, Option<DesignRef>)>>>;

/// Keeps the context and highlight of each frame drawn.
struct CtxSpy(CtxFrames);

impl RenderSurface for CtxSpy {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::Box
    }

    fn render(
        &mut self,
        _: &Scene,
        _: &Camera,
        highlight: Option<DesignRef>,
        _: Rect,
        _: &mut Buffer,
        ctx: FrameContext,
    ) {
        self.0.borrow_mut().push((ctx, highlight));
    }
}

/// Puts a `CtxSpy` on both panes; returns their frames.
fn spy_panes(app: &mut App) -> (CtxFrames, CtxFrames) {
    let (left, right): (CtxFrames, CtxFrames) = (Rc::default(), Rc::default());
    app.left.surface = Box::new(CtxSpy(Rc::clone(&left)));
    app.right.surface = Box::new(CtxSpy(Rc::clone(&right)));
    (left, right)
}

const FRAME: Duration = Duration::from_millis(16);

/// A die map over the chip, on the layout and the layout pane's scene.
fn add_die_map(app: &mut App) {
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
    let right = app.view_mode == ViewMode::Split;
    app.pane_mut(right).scene.die_map = Some(map);
}

/// The layout pane rests, its scene queried at the zoom it is drawn at.
fn queried_exactly(app: &App) -> bool {
    let right = app.view_mode == ViewMode::Split;
    let zoom = app.render_camera(right).zoom.to_bits();
    !app.pane_animating(right)
        && (app.layout.last_query).is_some_and(|(k, _)| k.0 == right && k.1 == zoom)
}

/// Starts a zoom glide on the layout pane, still drawn as queried.
fn glide_layout(app: &mut App) {
    let right = app.view_mode == ViewMode::Split;
    app.set_focus(if right {
        Focus::RightCanvas
    } else {
        Focus::Canvas
    });
    assert!(press(app, '+'));
    assert!(app.pane_animating(right));
    assert!(!queried_exactly(app));
}

#[test]
fn panes_glide_and_settle_on_their_own_and_a_settled_layout_queries_its_zoom() {
    let (mut app, _term) = drawn(split(), 160, 50);
    app.set_smooth_camera(true);
    assert!(!app.camera_animating());
    // A zoom on the layout, and a longer pan on the schematic.
    app.set_focus(Focus::RightCanvas);
    assert!(press(&mut app, '+'));
    let queried = app.right.scene_gen;
    app.set_focus(Focus::Canvas);
    for _ in 0..3 {
        press(&mut app, 'L');
    }
    let (left, right) = (app.render_camera(false), app.render_camera(true));
    assert!(app.advance_camera(FRAME));
    assert_ne!(app.render_camera(false), left);
    assert_ne!(app.render_camera(true), right, "both panes step");
    let mut layout_first = false;
    while app.advance_camera(FRAME) {
        if app.pane_animating(true) {
            assert_eq!(app.right.scene_gen, queried, "a glide keeps the scene");
        } else {
            assert!(queried_exactly(&app));
            layout_first |= app.pane_animating(false);
        }
    }
    assert!(
        layout_first,
        "the layout settles while the schematic glides"
    );
    assert_ne!(app.right.scene_gen, queried, "the new zoom is queried");
    assert!(!app.camera_animating());
    assert_eq!(app.render_camera(false), app.left.camera);
    assert_eq!(app.render_camera(true), app.right.camera);
}

#[test]
fn a_gliding_layout_keeps_its_scene_within_the_zoom_band_and_inside_its_area() {
    let (mut app, _term) = drawn(App::new_layout(chip(), None), 160, 50);
    app.set_smooth_camera(true);
    let queried = app.left.scene_gen;
    // 1.25² is inside the band: two zooms glide on one scene.
    press(&mut app, '+');
    press(&mut app, '+');
    let mut gens = vec![];
    while app.pane_animating(false) {
        app.advance_camera(FRAME);
        gens.push(app.left.scene_gen);
    }
    let (gliding, last) = gens.split_at(gens.len() - 1);
    assert!(gliding.iter().all(|&g| g == queried));
    assert_ne!(last[0], queried, "the settled zoom is queried");
    // 1.25⁴ is past it: the glide queries again on the way.
    let settled = app.left.scene_gen;
    for _ in 0..4 {
        press(&mut app, '+');
    }
    let mut gens = vec![];
    while app.pane_animating(false) {
        app.advance_camera(FRAME);
        gens.push(app.left.scene_gen);
    }
    assert!(gens[..gens.len() - 1].iter().any(|&g| g != settled));
    assert!(queried_exactly(&app));
}

#[test]
fn every_snap_queries_the_layout_at_the_zoom_it_is_drawn_at() {
    let (mut app, mut term) = drawn(split(), 160, 50);
    app.set_smooth_camera(true);
    glide_layout(&mut app);
    app.set_smooth_camera(false);
    assert!(queried_exactly(&app), "turning the glide off");
    app.set_smooth_camera(true);

    glide_layout(&mut app);
    term.backend_mut().resize(150, 45);
    term.draw(|f| app.render(f)).unwrap();
    assert!(queried_exactly(&app), "a resize");

    glide_layout(&mut app);
    app.reload(Ok(rtl("01_counter.v")));
    assert!(queried_exactly(&app), "a reload");

    glide_layout(&mut app);
    app.set_view(ViewMode::Layout);
    assert!(queried_exactly(&app), "another view");

    // Another level.
    let design = rtl("02_alu_hier.v");
    let phys = chip();
    let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
    let (mut app, _term) = drawn(App::new_layout(phys, Some((design, xprobe))), 160, 50);
    app.set_smooth_camera(true);
    let child = (app.hierarchy().into_iter())
        .find(|p| p.len() == 1 && app.rtl().module(app.module_at(p)).kind == ModuleKind::UserModule)
        .unwrap();
    glide_layout(&mut app);
    app.goto(HierarchyPath(child), None);
    assert!(queried_exactly(&app), "a drill down");
    glide_layout(&mut app);
    app.go_up();
    assert!(queried_exactly(&app), "going up");

    // The first fit shows at once; a later one glides.
    let mut app = App::new_layout(chip(), None);
    app.set_smooth_camera(true);
    let (mut app, _term) = drawn(app, 160, 50);
    assert!(app.left.fitted && queried_exactly(&app));
    press(&mut app, '+');
    while app.advance_camera(FRAME) {}
    assert!(press(&mut app, 'f'));
    assert!(app.camera_animating(), "f glides");
}

#[test]
fn frames_mark_gliding_panes_and_the_optical_die_on_pixel_surfaces() {
    let (mut app, mut term) = drawn(split(), 160, 50);
    let (left, right) = (Rc::default(), Rc::default());
    app.left.surface = Box::new(Frames(SurfaceKind::HalfBlock, Rc::clone(&left)));
    app.right.surface = Box::new(Frames(SurfaceKind::HalfBlock, Rc::clone(&right)));
    let mut draw = |app: &mut App| {
        term.draw(|f| app.render(f)).unwrap();
        let last = |frames: &Rc<RefCell<Vec<FrameContext>>>| {
            let ctx = *frames.borrow().last().unwrap();
            (ctx.interactive, ctx.die_view)
        };
        (last(&left), last(&right))
    };
    // Indexed GDS loads build a real DieMap, so optical die view starts on
    // the layout pane; clearing it turns die_view off until one is attached.
    assert_eq!(draw(&mut app), ((false, false), (false, true)));
    app.right.scene.die_map = None;
    assert_eq!(
        draw(&mut app),
        ((false, false), (false, false)),
        "no die map"
    );
    add_die_map(&mut app);
    assert_eq!(draw(&mut app), ((false, false), (false, true)));

    app.set_smooth_camera(true);
    app.set_focus(Focus::RightCanvas);
    press(&mut app, '+');
    assert_eq!(draw(&mut app), ((false, false), (true, true)));
    app.set_focus(Focus::Canvas);
    press(&mut app, 'l');
    assert_eq!(draw(&mut app), ((true, false), (true, true)));
    while app.advance_camera(FRAME) {}
    assert_eq!(draw(&mut app), ((false, false), (false, true)));

    for (kind, optical) in [
        (SurfaceKind::Box, false),
        (SurfaceKind::Braille, false),
        (SurfaceKind::Kitty, true),
        (SurfaceKind::Sixel, true),
        (SurfaceKind::HalfBlock, true),
    ] {
        app.right.surface = Box::new(Frames(kind, Rc::clone(&right)));
        assert_eq!(draw(&mut app).1, (false, optical), "{kind:?}");
    }
}

#[test]
fn small_pans_reuse_the_overscanned_query_until_the_view_leaves_it() {
    let (mut app, _term) = drawn(App::new_layout(chip(), None), 160, 50);
    let queried = app.left.scene_gen;
    let (w, _) = app.left.canvas_size();
    // Pans of PAN_X cells stay inside the margin until they add up past it.
    let steps = (w * OVERSCAN / PAN_X).ceil() as usize;
    for _ in 1..steps {
        assert!(press(&mut app, 'l'));
        assert_eq!(app.left.scene_gen, queried, "a small pan reuses the scene");
    }
    assert!(press(&mut app, 'l'));
    let requeried = app.left.scene_gen;
    assert_ne!(requeried, queried, "leaving the stored area queries once");
    assert!(press(&mut app, 'h'));
    assert_eq!(app.left.scene_gen, requeried);
    // A zoom is a new query.
    assert!(press(&mut app, '+'));
    assert_ne!(app.left.scene_gen, requeried);
}

#[test]
fn z_steps_back_over_a_run_of_pans_as_one_and_a_new_step_drops_redo() {
    let (mut app, _term) = drawn(App::new(rtl("02_alu_hier.v")), 120, 40);
    let fitted = app.left.camera;
    for _ in 0..3 {
        press(&mut app, 'l');
    }
    let panned = app.left.camera;
    press(&mut app, '+');
    assert!(press(&mut app, 'z'));
    assert!(same_view(app.left.camera, panned));
    assert!(press(&mut app, 'z'));
    assert!(
        same_view(app.left.camera, fitted),
        "three pans are one step"
    );
    assert!(!press(&mut app, 'z'));
    assert!(press(&mut app, 'Z'));
    assert!(same_view(app.left.camera, panned));
    press(&mut app, 'h');
    assert!(!press(&mut app, 'Z'), "a new step drops the redo");

    // Only the last HISTORY_CAP steps are kept; zooming goes on.
    for i in 0..HISTORY_CAP + 6 {
        press(&mut app, if i % 2 == 0 { '+' } else { '-' });
    }
    let mut steps = 0;
    while press(&mut app, 'z') {
        steps += 1;
    }
    assert_eq!(steps, HISTORY_CAP);
}

#[test]
fn a_resize_keeps_the_view_centre_and_zoom() {
    let (mut app, mut term) = drawn(App::new(rtl("02_alu_hier.v")), 120, 40);
    press(&mut app, '+');
    press(&mut app, 'l');
    let (centre, zoom) = app.left.view();
    for (w, h) in [(150, 45), (90, 30), (60, 20)] {
        term.backend_mut().resize(w, h);
        term.draw(|f| app.render(f)).unwrap();
        let (c, z) = app.left.view();
        assert_eq!(z, zoom);
        assert!((c.x - centre.x).abs() < 1e-9 && (c.y - centre.y).abs() < 1e-9);
    }
}

#[test]
fn v_fits_and_centres_on_the_canvases_of_the_new_view() {
    let (mut app, mut term) = drawn(App::new(rtl("02_alu_hier.v")), 160, 40);
    press(&mut app, 'n');
    let target = app.selected.unwrap();
    // Schematic, P&R, then Split halves the left canvas.
    press(&mut app, 'v');
    press(&mut app, 'v');
    assert_eq!(app.view_mode, ViewMode::Split);
    let camera = app.left.camera;
    term.draw(|f| app.render(f)).unwrap();
    assert_eq!(app.left.camera, camera, "the draw does not fit again");
    let item = app
        .left
        .scene
        .items
        .iter()
        .find(|i| i.design_ref == Some(target));
    let (sx, _) = app
        .left
        .camera
        .world_to_screen(item.unwrap().bounds().center());
    assert!((sx - f64::from(app.left.canvas.width) / 2.0).abs() < 1e-6);
}

#[test]
fn held_keys_repeat_moves_only_and_chords_are_left_to_the_terminal() {
    let (mut app, _term) = drawn(App::new(rtl("02_alu_hier.v")), 120, 40);
    let fitted = app.left.camera;
    let (none, repeat) = (KeyModifiers::NONE, KeyEventKind::Repeat);
    assert!(key(&mut app, KeyCode::Char('l'), none, repeat));
    assert_ne!(app.left.camera, fitted);
    assert!(!key(&mut app, KeyCode::Char('v'), none, repeat));
    assert_eq!(app.view_mode, ViewMode::Schematic);
    assert!(!key(
        &mut app,
        KeyCode::Char('l'),
        none,
        KeyEventKind::Release
    ));
    let ctrl = KeyModifiers::CONTROL;
    assert!(!key(
        &mut app,
        KeyCode::Char('q'),
        ctrl,
        KeyEventKind::Press
    ));
    assert!(!key(
        &mut app,
        KeyCode::Char('e'),
        KeyModifiers::ALT,
        KeyEventKind::Press
    ));
    assert!(!app.quit && app.status.is_empty());
    // Shift types capitals.
    assert!(key(
        &mut app,
        KeyCode::Char('N'),
        KeyModifiers::SHIFT,
        KeyEventKind::Press
    ));
    assert!(app.selected.is_some());
    // Ctrl+C quits from inside a modal.
    press(&mut app, '/');
    assert!(key(&mut app, KeyCode::Char('c'), ctrl, KeyEventKind::Press));
    assert!(app.quit);
}

#[test]
fn split_panels_act_on_the_canvas_they_were_entered_from() {
    let (mut app, _term) = drawn(split(), 160, 50);
    let tab = |app: &mut App, code| key(app, code, KeyModifiers::NONE, KeyEventKind::Press);
    tab(&mut app, KeyCode::Tab);
    tab(&mut app, KeyCode::Tab);
    assert_eq!(app.focus, Focus::Hierarchy);
    assert!(app.right_active());
    for _ in 0..3 {
        tab(&mut app, KeyCode::BackTab);
    }
    assert_eq!(app.focus, Focus::Inspector);
    assert!(!app.right_active(), "entered from the left canvas");
    tab(&mut app, KeyCode::BackTab);
    assert_eq!(app.focus, Focus::Layers);
    assert!(app.right_active(), "Layers belong to the layout pane");

    // Depth keys need the layout on screen.
    app.focus = Focus::Canvas;
    press(&mut app, '<');
    let depth = app.layout.max_depth;
    assert!(depth.is_some());
    press(&mut app, 'v');
    press(&mut app, 'v');
    assert_eq!(app.view_mode, ViewMode::Schematic);
    press(&mut app, '>');
    assert_eq!(app.layout.max_depth, depth);
}

#[test]
fn only_a_press_and_release_in_place_of_one_pane_clicks() {
    let (mut app, _term) = drawn(split(), 160, 50);
    let (l, r) = (app.left.canvas, app.right.canvas);
    let (left, right) = ((l.x + 2, l.y + 2), (r.x + 2, r.y + 2));
    let (down, up) = (
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    );
    let kept = Some(DesignRef::Module(app.module_id()));
    app.selected = kept;
    // A release over the other pane is no click.
    click(&mut app, down, left);
    assert!(!click(&mut app, up, right));
    assert_eq!(app.selected, kept);
    // Nor is a press that moved, even back to where it started.
    click(&mut app, down, left);
    click(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        (left.0 + 3, left.1),
    );
    click(&mut app, MouseEventKind::Drag(MouseButton::Left), left);
    assert!(!click(&mut app, up, left));
    assert_eq!(app.selected, kept);
    // Behind a modal the canvas takes no clicks.
    press(&mut app, '?');
    click(&mut app, down, left);
    assert!(!click(&mut app, up, left));
    assert_eq!(app.selected, kept);
    press(&mut app, '?');
    // In place, the release selects what is under it.
    assert!(click(&mut app, down, left));
    assert!(click(&mut app, up, left));
    assert_ne!(app.selected, kept);
}

#[test]
fn an_open_search_lists_the_new_layout_after_a_stage_swap() {
    let def = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/alu_sky130.def");
        let mut phys = crate::phys::load_def(&path, None, PdkPreset::Sky130).unwrap();
        let alu = phys.components.iter_mut().find(|c| c.inst_name == "u_alu");
        alu.unwrap().inst_name = name.into();
        phys
    };
    let (mut app, _term) = drawn(App::new_layout(def("u_alu"), None), 160, 50);
    press(&mut app, '/');
    for c in "u_al".chars() {
        press(&mut app, c);
    }
    // What a flow stage does to the layout on screen.
    app.layout.phys = Some(def("u_alu_next"));
    app.layout.overview_gen = app.fresh_gen();
    press(&mut app, 'u');
    let Some(Modal::Search(search)) = &app.modal else {
        panic!("Search stays open")
    };
    assert_eq!(search.query, "u_alu");
    assert_eq!(search.matches()[0].label, "u_alu_next");
}

/// Counts the terminal images it is asked to drop.
struct Clears(Rc<RefCell<usize>>);

impl RenderSurface for Clears {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::Box
    }

    fn render(
        &mut self,
        _: &Scene,
        _: &Camera,
        _: Option<DesignRef>,
        _: Rect,
        _: &mut Buffer,
        _: crate::render::FrameContext,
    ) {
    }

    fn clear_graphics(&mut self) {
        *self.0.borrow_mut() += 1;
    }
}

#[test]
fn hiding_a_pane_or_switching_surfaces_drops_its_graphics() {
    let (mut app, _term) = drawn(split(), 160, 50);
    let (left, right) = (Rc::new(RefCell::new(0)), Rc::new(RefCell::new(0)));
    app.left.surface = Box::new(Clears(Rc::clone(&left)));
    app.right.surface = Box::new(Clears(Rc::clone(&right)));
    press(&mut app, 'v');
    assert_eq!(app.view_mode, ViewMode::Layout);
    assert_eq!((*left.borrow(), *right.borrow()), (0, 1));
    press(&mut app, 'g');
    assert_eq!((*left.borrow(), *right.borrow()), (1, 2));
}

#[test]
fn t_cycles_the_labels_of_both_split_panes_on_the_same_scenes() {
    let (mut app, mut term) = drawn(split(), 160, 50);
    let (left, right) = spy_panes(&mut app);
    let mut draw = |app: &mut App| {
        term.draw(|f| app.render(f)).unwrap();
        let last = |frames: &CtxFrames| frames.borrow().last().unwrap().0;
        (last(&left), last(&right))
    };
    let (l0, r0) = draw(&mut app);
    assert_eq!(
        (l0.label_mode, r0.label_mode),
        (LabelMode::Auto, LabelMode::Auto)
    );
    for mode in [LabelMode::All, LabelMode::Off, LabelMode::Auto] {
        assert!(press(&mut app, 'T'));
        assert_eq!(app.status, format!("Labels: {}", mode.label()));
        let (l, r) = draw(&mut app);
        assert_eq!((l.label_mode, r.label_mode), (mode, mode));
        assert_eq!((l.scene_gen, r.scene_gen), (l0.scene_gen, r0.scene_gen));
    }
}

#[test]
fn a_layout_pane_highlights_the_net_of_a_selected_schematic_port() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout");
    let lef = load_lef(&[dir.join("alu_sky130.lef")]).unwrap();
    let phys = load_def(&dir.join("alu_sky130.def"), Some(&lef), PdkPreset::Sky130).unwrap();
    let design = rtl("02_alu_hier.v");
    let top = design.primary_top().unwrap();
    let xprobe = CrossProbeMap::build(&design, top, &phys);
    let (mut app, mut term) = drawn(App::new_layout(phys, Some((design, xprobe))), 160, 50);
    let (left, right) = spy_panes(&mut app);
    let mut draw = |app: &mut App| {
        term.draw(|f| app.render(f)).unwrap();
        let last = |frames: &CtxFrames| frames.borrow().last().unwrap().1;
        (last(&left), last(&right))
    };
    let module = app.rtl().module(top);
    let port = DesignRef::Port(top, module.find_port("zero_flag").unwrap());
    let net = DesignRef::Net(top, module.find_net("zero_flag").unwrap());

    app.selected = Some(port);
    assert_eq!(draw(&mut app), (Some(port), Some(net)));
    app.selected = Some(net);
    assert_eq!(draw(&mut app), (Some(net), Some(net)));
    app.selected = Some(port);
    app.set_view(ViewMode::Layout);
    assert_eq!(draw(&mut app).0, Some(net), "the Layout view");
}

#[test]
fn layer_edits_renew_the_generations_they_change() {
    let frames = Rc::new(RefCell::new(Vec::new()));
    let spy = Box::new(Spy(Rc::clone(&frames)));
    let mut app = App::layout_with_surface(chip(), None, TerminalCaps::from_env(), spy);
    let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
    let mut draw = |app: &mut App| {
        term.draw(|f| app.render(f)).unwrap();
        *frames.borrow().last().unwrap()
    };
    let (first, overview) = (draw(&mut app), app.layout.overview_gen);
    assert_eq!(draw(&mut app), first);

    // Opacity tints the shown scene in place; the overview stays.
    app.focus = Focus::Layers;
    let before = app.layout.phys.as_ref().unwrap().layers[0].opacity;
    assert!(press(&mut app, 'o'));
    let tinted = draw(&mut app);
    let after = app.layout.phys.as_ref().unwrap().layers[0].opacity;
    assert_ne!(after, before);
    assert_eq!(app.left.scene.layers[0].opacity, after);
    assert_ne!(tinted.0, first.0);
    assert_eq!(app.layout.overview_gen, overview);

    // Visibility re-queries the scene and rebuilds the overview.
    assert!(press(&mut app, ' '));
    assert_ne!(app.layout.overview_gen, overview);
    assert_ne!(draw(&mut app).0, tinted.0);
    assert!(press(&mut app, '?'));
    assert!(draw(&mut app).1, "Help covers the canvas");
}

#[test]
fn lazy_overview_builds_only_on_minimap_render_and_preserves_gen() {
    let draw = |app: &mut App, (w, h): (u16, u16)| {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
    };
    let mut app = App::new_layout(chip(), None);
    let generation = app.layout.overview_gen;
    // Hidden, behind the Inspector, in a window too narrow or too short.
    app.minimap = false;
    draw(&mut app, (160, 50));
    app.minimap = true;
    app.focus = Focus::Inspector;
    draw(&mut app, (160, 50));
    app.focus = Focus::Canvas;
    draw(&mut app, (70, 50));
    draw(&mut app, (160, 14));
    assert!(app.layout.overview.is_none());
    // Shown: built on the draw, once, under the layout's generation.
    app.minimap = false;
    assert!(press(&mut app, 'm'));
    assert!(app.layout.overview.is_none());
    draw(&mut app, (160, 50));
    let built = |app: &App| app.layout.overview.as_ref().map(|o| o.items.as_ptr());
    let first = built(&app);
    assert!(first.is_some());
    for _ in 0..2 {
        assert!(press(&mut app, 'm'));
        draw(&mut app, (160, 50));
    }
    assert_eq!((built(&app), app.layout.overview_gen), (first, generation));
    // Opacity keeps it; visibility drops it under a new generation.
    app.focus = Focus::Layers;
    assert!(press(&mut app, 'o'));
    draw(&mut app, (160, 50));
    assert_eq!((built(&app), app.layout.overview_gen), (first, generation));
    assert!(press(&mut app, ' '));
    assert!(app.layout.overview.is_none());
    let hidden = app.layout.overview_gen;
    assert_ne!(hidden, generation);
    draw(&mut app, (160, 50));
    assert!(app.layout.overview.is_some());
    assert_eq!(app.layout.overview_gen, hidden);

    // Split: only the layout pane's minimap builds it.
    let mut app = split();
    draw(&mut app, (160, 50));
    assert!(!app.right_active() && app.layout.overview.is_none());
    app.set_focus(Focus::RightCanvas);
    draw(&mut app, (160, 50));
    assert!(app.layout.overview.is_some());
}

#[test]
fn requery_keeps_capacity_across_zoom_cycles_and_releases_on_layout_swap() {
    // 100,000 unselectable wires across the chip: past the budget in
    // full, a few thousand zoomed in.
    let mut phys = chip();
    let top = phys.top_cell;
    let die = phys.cells[top].local_bbox;
    let (layer, pitch) = (phys.layers[0].id, die.height() / 100_000.0);
    let wires = (0..100_000).map(|i| {
        let y = die.min_y + f64::from(i) * pitch;
        let b = Aabb::new(die.min_x, y, die.max_x, y + pitch / 2.0);
        crate::phys::PhysShape {
            layer,
            ref_id: None,
            geom: crate::phys::PhysGeom::Rect(b),
        }
    });
    for w in wires {
        phys.cells[top].push_shape(w);
    }
    phys.build_cell_index(top);
    let (mut app, _term) = drawn(App::new_layout(phys, None), 160, 50);
    let unselectable = |app: &App| {
        let s = &app.left.scene;
        let label = |i: &&SceneItem| matches!(i.primitive, Primitive::Label { .. });
        s.items
            .iter()
            .filter(|i| i.design_ref.is_none() && !label(i))
            .count()
    };
    assert_eq!(unselectable(&app), VIEWPORT_ITEM_BUDGET);
    let cycle = |app: &mut App| {
        let mut least = usize::MAX;
        for c in ['+'; 20].into_iter().chain(['-'; 20]) {
            assert!(press(app, c));
            least = least.min(unselectable(app));
        }
        assert!(least < 4096, "{least} zoomed in");
        assert_eq!(unselectable(app), VIEWPORT_ITEM_BUDGET);
    };
    let buffers = |app: &App| {
        let s = &app.left.scene;
        let (items, layers) = (&s.items, &s.layers);
        (
            items.as_ptr(),
            items.capacity(),
            layers.as_ptr(),
            layers.capacity(),
        )
    };
    cycle(&mut app);
    let warm = buffers(&app);
    assert!(warm.1 <= 2 * VIEWPORT_ITEM_BUDGET, "{} items", warm.1);
    for _ in 0..2 {
        cycle(&mut app);
        assert_eq!(buffers(&app), warm);
    }
    // Another lesson's layout starts from buffers of its own size.
    app.apply_loaded_lesson(crate::lab::load_lesson(5).unwrap());
    assert!(app.lab_guide.is_some_and(|g| g.id == 5));
    assert!(buffers(&app).1 < warm.1 / 4, "{} items", buffers(&app).1);
}

#[test]
fn a_schematic_over_the_layout_pane_drops_its_query() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/01_counter.v");
    let options = ParseOptions {
        paths: vec![path],
        ..Default::default()
    };
    let design = parse_verilog(&options).unwrap();
    let phys = chip();
    let title = phys.title.clone();
    let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
    let mut app = App::new_layout(phys, Some((design, xprobe)));
    let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
    term.draw(|f| app.render(f)).unwrap();

    app.set_view(ViewMode::Layout);
    assert!(app.layout.last_query.is_some_and(|(k, _)| !k.0));
    app.set_view(ViewMode::Schematic);
    assert!(app.layout.last_query.is_none());
    // Fitted to the same camera, the layout is queried again.
    app.set_view(ViewMode::Layout);
    assert_eq!(app.left.scene.title, title);
}

#[test]
fn ref_levels_ends_on_cycles_and_empty_layouts() {
    let mut phys = chip();
    assert_eq!(ref_levels(&phys), 1);
    let top = phys.top_cell;
    let down = phys.ref_at(top, 0);
    let child = down.cell_idx;
    // The child refers back to the top and to itself.
    for cell_idx in [top, child] {
        phys.cells[child].push_ref(CellRef {
            cell_idx,
            ..down.clone()
        });
    }
    assert_eq!(ref_levels(&phys), 1);
    // A self-reference on the top is skipped too.
    phys.cells[top].push_ref(CellRef {
        cell_idx: top,
        ..down
    });
    assert_eq!(ref_levels(&phys), 1);
    phys.cells.clear();
    assert_eq!(ref_levels(&phys), 0);
}

#[test]
fn file_stem_prefixes_windows_device_names() {
    for (title, stem) in [
        ("CON", "_CON"),
        ("aux.v", "_aux.v"),
        ("COM1", "_COM1"),
        ("LPT9", "_LPT9"),
        ("prn", "_prn"),
        ("Nul.tar.gz", "_Nul.tar.gz"),
        ("COM10", "COM10"),
        ("COM0", "COM0"),
        ("console", "console"),
        ("alu_top", "alu_top"),
        ("$paramod\\foo/bar", "_paramod_foo_bar"),
        ("..", "__"),
        ("", "schematic"),
    ] {
        assert_eq!(file_stem(title), stem, "{title}");
    }
}

#[test]
fn opacity_edits_find_the_scene_copy_of_the_layer_by_id() {
    let mut app = App::layout_with_surface(
        chip(),
        None,
        TerminalCaps::from_env(),
        Box::<BoxSurface>::default(),
    );
    let phys_layers = |app: &App| app.layout.phys.as_ref().unwrap().layers.clone();
    let id = phys_layers(&app)[0].id;
    assert!(app.left.scene.layers.len() > 1);
    // The scene's copies in another order than the physical layers.
    app.left.scene.layers.reverse();
    let others: Vec<_> = app
        .left
        .scene
        .layers
        .iter()
        .filter(|l| l.id != id)
        .cloned()
        .collect();
    app.edit_phys_layer(0, |l| l.opacity = 64);
    assert_eq!(phys_layers(&app)[0].opacity, 64);
    assert_eq!(app.left.scene.layer(id).unwrap().opacity, 64);
    let after: Vec<_> = app
        .left
        .scene
        .layers
        .iter()
        .filter(|l| l.id != id)
        .cloned()
        .collect();
    assert_eq!(after, others, "other layers keep their opacity");
    // Without a copy only the physical layer changes.
    app.left.scene.layers.clear();
    app.edit_phys_layer(0, |l| l.opacity = 128);
    assert_eq!(phys_layers(&app)[0].opacity, 128);
}

fn alu_load(paths: &[&str], lib: &[&str]) -> Design {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    crate::tui::LoadConfig {
        paths: paths.iter().map(|p| root.join(p)).collect(),
        lib: lib.iter().map(|p| root.join(p)).collect(),
        ..Default::default()
    }
    .load()
    .unwrap()
}

fn named(design: &Design, m: ModuleId, name: &str) -> DesignRef {
    let inst = (design.module(m).instances.iter())
        .find(|i| i.name == name)
        .unwrap();
    DesignRef::Instance(m, inst.id)
}

/// The RTL ALU in a Compare Split beside its gate-level netlist.
fn compare_alu() -> App {
    let gate = alu_load(
        &["fixtures/synopsys/alu_syn.vg"],
        &["fixtures/synopsys/mini_stdcell.lib"],
    );
    let top = gate.primary_top().unwrap();
    let mut app = App::new(alu_load(&["fixtures/verilog/02_alu_hier.v"], &[]));
    app.set_compare(gate, top);
    app
}

#[test]
fn compare_panes_highlight_the_one_item_the_selection_stands_for() {
    let (mut app, mut term) = drawn(compare_alu(), 200, 60);
    let (left, right) = spy_panes(&mut app);
    let rtl = |name| named(app.rtl(), app.top, name);
    let (u_alu, u_rf, u_dec) = (rtl("u_alu"), rtl("u_rf"), rtl("u_dec"));
    let cmp = app.compare.as_ref().unwrap();
    let gate = |name| named(&cmp.design, cmp.top, name);
    let (alu, obuf) = (gate("u_alu/U5"), gate("U_OBUF_0"));
    let rf = [gate("u_rf/U5"), gate("u_rf/U6")];
    let dec = [gate("u_dec/U0"), gate("u_dec/U1")];
    let map = &mut app.compare.as_mut().unwrap().map;
    for (r, gates) in [(u_alu, &[alu][..]), (u_rf, &rf), (u_dec, &dec)] {
        map.set_matches(r, gates);
    }
    // Each pane's highlight and scene generation in a new frame.
    let mut frame = |app: &mut App, sel: DesignRef, is_gate: bool| {
        app.select_ref(Some(sel), is_gate);
        term.draw(|f| app.render(f)).unwrap();
        let last = |f: &CtxFrames| f.borrow().last().map(|(c, h)| (*h, c.scene_gen));
        (last(&left).unwrap(), last(&right).unwrap())
    };
    let ((l, _), (r, _)) = frame(&mut app, u_alu, false);
    assert_eq!((l, r), (Some(u_alu), Some(alu)), "1:1");
    let ((l, _), (r, rf_gen)) = frame(&mut app, u_rf, false);
    assert_eq!((l, r), (Some(u_rf), None), "1:N highlights no one gate");
    let (_, (r, dec_gen)) = frame(&mut app, u_dec, false);
    assert_eq!(r, None);
    assert_ne!(dec_gen, rf_gen, "another 1:N draws the Gate pane again");
    let ((l, _), (r, _)) = frame(&mut app, rf[1], true);
    assert_eq!(
        (l, r),
        (Some(u_rf), Some(rf[1])),
        "a gate shows its RTL owner"
    );
    let ((l, _), (r, _)) = frame(&mut app, obuf, true);
    assert_eq!((l, r), (None, Some(obuf)), "an unmatched gate");
    assert!(
        app.pnr.is_none() && !app.pnr_shown(),
        "no P&R beside the RTL"
    );
}

#[test]
fn selections_and_cones_leave_the_layout_query_alone() {
    let (mut app, mut term) = drawn(split(), 160, 50);
    let port = (app.left.scene.items.iter())
        .find_map(|i| i.design_ref.filter(|r| matches!(r, DesignRef::Port(..))))
        .unwrap();
    assert!(app.layout.last_query.is_some());
    let (queried, overlays) = (app.right.scene_gen, app.overlay_gen);
    app.select_ref(Some(port), false);
    assert!(press(&mut app, 'B'));
    assert_eq!(app.cone_dir(false), ConeDir::Fanin);
    assert!(app.layout.last_query.is_some());
    assert_ne!(app.overlay_gen, overlays, "the Inspector shows the cone");
    key(
        &mut app,
        KeyCode::Esc,
        KeyModifiers::NONE,
        KeyEventKind::Press,
    );
    assert_eq!((app.selected, app.cone_dir(false)), (None, ConeDir::Off));
    term.draw(|f| app.render(f)).unwrap();
    assert!(app.layout.last_query.is_some());
    assert_eq!(
        app.right.scene_gen, queried,
        "the layout is not queried again"
    );
}

/// The cone frames on a scene.
fn cone_layer(scene: &Scene) -> Vec<SceneItem> {
    let on_cone = |it: &&SceneItem| it.layer == LayerId::LOGIC_CONE;
    scene.items.iter().filter(on_cone).cloned().collect()
}

/// The cone frames `scene` shows when only `cone` is drawn on it.
fn drawn_cone(scene: &Scene, cone: Option<&ConeResult>) -> Vec<SceneItem> {
    let mut scene = scene.clone();
    crate::schematic::cone::strip_cone_overlay(&mut scene);
    if let Some(cone) = cone {
        apply_cone_overlay_clean(&mut scene, cone);
    }
    cone_layer(&scene)
}

/// What walking a pane's cone again from scratch with the options set gives.
fn walked_anew(app: &App, gate: bool) -> ConeResult {
    let cone = app.cone_of(gate).unwrap();
    let (design, m) = app.design_of(gate);
    crate::schematic::compute_cone_with_options(
        design,
        m,
        cone.seed,
        cone.dir,
        false,
        app.cone_options,
    )
}

#[test]
fn cone_options_walk_the_kept_graph_and_leave_the_layout_query_alone() {
    let (mut app, mut term) = drawn(split_of("02_alu_hier.v"), 160, 50);
    let m = app.module_id();
    let seed = DesignRef::Port(m, app.module().find_port("result_out").unwrap());
    app.select_ref(Some(seed), false);
    app.toggle_cone(false, true);
    let cut_id = *(app.cone.as_ref().unwrap().fanin_instances.iter().next()).unwrap();
    // The graph kept for the module, one cell's pins cut: the walk shows which it took.
    let mut cut = app.module().clone();
    cut.instances[cut_id.index()].connections.clear();
    app.cone_graphs[0] = Some((m, Graph::new(app.rtl(), &cut)));
    term.draw(|f| app.render(f)).unwrap();
    assert!(app.layout.last_query.is_some());
    let (queried, overlays) = (app.right.scene_gen, app.overlay_gen);

    app.execute_command(crate::tui::palette::CommandId::ToggleConeStopFlop);
    let options = ConeOptions {
        stop_at_flop: false,
        ..ConeOptions::default()
    };
    assert_eq!(app.cone_options, options);
    let walk = |module: &Module| {
        let graph = &mut Graph::new(app.rtl(), module);
        graph.cone_with_options(app.module(), m, seed, ConeDir::Fanin, options)
    };
    let (kept, anew) = (walk(&cut), walk(app.module()));
    assert!(!kept.fanin_instances.contains(&cut_id) && anew.fanin_instances.contains(&cut_id));
    assert_eq!(
        app.cone.as_ref(),
        Some(&kept),
        "the kept graph walked again"
    );
    assert!(app.cone_graphs[0].as_ref().is_some_and(|(id, _)| *id == m));
    assert_ne!(
        app.overlay_gen, overlays,
        "the Inspector shows the new cone"
    );
    term.draw(|f| app.render(f)).unwrap();
    assert!(app.layout.last_query.is_some());
    assert_eq!(
        app.right.scene_gen, queried,
        "the layout is not queried again"
    );
}

#[test]
fn a_cone_without_cells_and_the_reset_after_it_leave_no_stale_frames() {
    let (mut app, mut term) = drawn(App::new(rtl("02_alu_hier.v")), 120, 40);
    let m = app.module_id();
    let seed = DesignRef::Port(m, app.module().find_port("result_out").unwrap());
    app.select_ref(Some(seed), false);
    app.toggle_cone(false, true);
    let (cone, frames) = (app.cone.clone().unwrap(), cone_layer(&app.left.scene));
    assert!(!cone.fanin_instances.is_empty() && !frames.is_empty());

    // All, 1, then 0: only assigns, so no cells; then All again.
    use crate::tui::palette::CommandId::{DecreaseConeDepth, IncreaseConeDepth};
    for (id, depth) in [(IncreaseConeDepth, Some(1)), (DecreaseConeDepth, Some(0))] {
        app.execute_command(id);
        assert_eq!(app.cone_options.max_depth, depth);
    }
    assert_eq!(app.status, "Cone scope: d≤0 (assign only)");
    // Without Compare there is no Gate slot: the RTL cone stays and walks again.
    assert!(app.compare.is_none());
    let none = app.cone.clone().unwrap();
    assert!(none.fanin_instances.is_empty() && !none.fanin_depth_stops.is_empty());
    assert_eq!(none, walked_anew(&app, false));
    let shown = cone_layer(&app.left.scene);
    assert!(shown.len() < frames.len());
    assert_eq!(shown, drawn_cone(&app.left.scene, Some(&none)));

    app.execute_command(DecreaseConeDepth);
    assert_eq!(app.cone_options, ConeOptions::default());
    assert_eq!(app.status, "Cone scope: default");
    assert_eq!(app.cone.as_ref(), Some(&cone));
    term.draw(|f| app.render(f)).unwrap();
    assert_eq!(cone_layer(&app.left.scene), frames);
}

#[test]
fn cone_options_follow_both_compare_panes_the_gate_alone_and_a_one_to_many_match() {
    let (mut app, mut term) = drawn(compare_alu(), 200, 60);
    let rtl = |app: &App, name| named(app.rtl(), app.top, name);
    let gate = |app: &App, name| {
        let cmp = app.compare.as_ref().unwrap();
        named(&cmp.design, cmp.top, name)
    };
    let (u_alu, u_rf, alu) = (
        rtl(&app, "u_alu"),
        rtl(&app, "u_rf"),
        gate(&app, "u_alu/U5"),
    );
    let rf = [gate(&app, "u_rf/U5"), gate(&app, "u_rf/U6")];
    let map = &mut app.compare.as_mut().unwrap().map;
    map.set_matches(u_alu, &[alu]);
    map.set_matches(u_rf, &rf);
    let panes_show_their_cones = |app: &App| {
        for right in [false, true] {
            let scene = &app.pane(right).scene;
            let cone = app.cone_of(app.is_gate_pane(right));
            assert_eq!(cone_layer(scene), drawn_cone(scene, cone), "right {right}");
        }
    };

    // One RTL cell matching one gate: a cone on each pane.
    app.select_ref(Some(u_alu), false);
    app.toggle_cone(false, true);
    app.toggle_cone(true, true);
    app.set_cone_options(|o| o.max_depth = Some(1));
    for gate in [false, true] {
        let cone = app.cone_of(gate).unwrap();
        assert_eq!(cone.options.max_depth, Some(1));
        assert_eq!(cone, &walked_anew(&app, gate), "gate {gate}");
    }
    panes_show_their_cones(&app);

    // The Gate alone, on the left pane; the RTL cone off screen follows too.
    app.execute_command(crate::tui::palette::CommandId::CycleView);
    assert!(app.is_gate_pane(false) && app.view_mode == ViewMode::Schematic);
    app.set_cone_options(|o| o.max_depth = Some(0));
    term.draw(|f| app.render(f)).unwrap();
    let left = &app.left.scene;
    assert_eq!(cone_layer(left), drawn_cone(left, app.cone_of(true)));
    assert_eq!(app.cone_of(false).unwrap(), &walked_anew(&app, false));

    // Back to Split: an RTL cell matching two gates frames both, and keeps them.
    app.execute_command(crate::tui::palette::CommandId::CycleView);
    app.execute_command(crate::tui::palette::CommandId::CycleView);
    assert_eq!(app.view_mode, ViewMode::Split);
    app.select_ref(Some(u_rf), false);
    assert!(app.cone_of(true).is_none() && app.cone_of(false).is_some());
    let frames = cone_layer(&app.right.scene);
    assert_eq!(frames.len(), 2, "1:N frames");
    app.set_cone_options(|o| o.max_depth = None);
    assert_eq!(cone_layer(&app.right.scene), frames);
    assert_eq!(app.cone_of(false).unwrap(), &walked_anew(&app, false));
    let left = &app.left.scene;
    assert_eq!(cone_layer(left), drawn_cone(left, app.cone_of(false)));
}

#[test]
fn the_gate_netlist_alone_takes_its_own_sta_and_spef_overlays() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/synopsys");
    let sta = StaBundle::load(
        Some(&dir.join("alu_timing.rpt")),
        Some(&dir.join("alu.sdc")),
        Some(&dir.join("alu.sdf")),
    )
    .unwrap();
    let spef = crate::phys::load_spef(&dir.join("alu.spef")).unwrap();
    let mut app = compare_alu();
    app.apply_options(ViewerOptions {
        sta: Some(sta),
        spef: Some(spef),
        ..ViewerOptions::default()
    });
    let (mut app, mut term) = drawn(app, 200, 60);
    let rc = |app: &App, right: bool| {
        (app.pane(right).scene.items.iter())
            .filter(|i| i.layer == LayerId::PARASITIC_RC)
            .count()
    };
    assert!(
        rc(&app, true) > 0,
        "the Gate pane's nets carry their SPEF RC"
    );
    press(&mut app, 'v');
    assert!(app.is_gate_pane(false));
    assert!(rc(&app, false) > 0);
    // RC, timing, clocks, paths and PG pins, each on the gate netlist.
    for c in ['w', 'w', 't', 't', 'x', 'x', '}', '{', 'P', 'P'] {
        press(&mut app, c);
        term.draw(|f| app.render(f)).unwrap();
    }
    // A gate net past the RTL top's last one, in the Inspector.
    let (top, nets) = {
        let cmp = app.compare.as_ref().unwrap();
        (cmp.top, cmp.design.module(cmp.top).nets.len())
    };
    assert!(nets > app.rtl().module(app.top).nets.len());
    let last = u32::try_from(nets - 1).unwrap();
    app.select_ref(Some(DesignRef::Net(top, NetId(last))), true);
    term.draw(|f| app.render(f)).unwrap();
}
#[test]
fn a_vcd_step_beside_a_still_layout_leaves_its_query_alone() {
    use crate::vcd::{LogicVal, VcdData};
    let levels = [(0, '0'), (5, '1'), (10, '0')];
    let mut data = VcdData::default();
    data.timescale_unit = "ns".into();
    let counter = data.add_scope_path(&["counter"]);
    let clk = data.add_signal(counter, "clk".into(), None, 1, None);
    for (t, b) in levels {
        data.push_time(t);
        data.push_change(clk, LogicVal::scalar(b));
    }
    let mut app = split();
    app.set_vcd(data);
    let (mut app, mut term) = drawn(app, 160, 50);
    let has_wave = |app: &App, right: bool| {
        (app.pane(right).scene.layers.iter()).any(|l| l.id == LayerId::WAVEFORM)
    };
    assert!(
        has_wave(&app, false) && !has_wave(&app, true),
        "values on the schematic only"
    );
    let key = app.layout.last_query.map(|q| q.0);
    assert!(key.is_some());
    let (queried, camera) = (app.right.scene_gen, app.right.camera);
    for _ in 0..2 {
        assert!(press(&mut app, ';'));
        term.draw(|f| app.render(f)).unwrap();
    }
    assert_eq!(app.vcd().unwrap().cursor_idx, 2);
    assert_eq!(
        app.layout.last_query.map(|q| q.0),
        key,
        "the step keeps the layout query"
    );
    assert_eq!((app.right.scene_gen, app.right.camera), (queried, camera));
}

/// Lesson switches of `sililand lab`, over lessons read from the fixtures.
mod lab {
    use std::cell::Cell as Count;
    use std::path::PathBuf;

    use ratatui::backend::Backend;
    use ratatui_image::picker::Picker;

    use super::*;
    use crate::lab::LAB_LESSONS;
    use crate::phys::{PdkStack, load_def_with_stack, load_drc, load_oasis_with_stack, load_spef};
    use crate::sta::StaBundle;
    use crate::tui::{LoadConfig, ViewerOptions};
    use crate::vcd::load_vcd;

    fn fixture(rel: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join(rel)
    }

    fn load(paths: &[&str], lib: &[&str]) -> Design {
        LoadConfig {
            paths: paths.iter().map(|p| fixture(p)).collect(),
            lib: lib.iter().map(|p| fixture(p)).collect(),
            ..LoadConfig::default()
        }
        .load()
        .unwrap()
    }

    /// Lesson `id` (1, 2, 5 or 6) with the payload and overlays the lab
    /// gives it, read from the fixtures.
    fn lesson(id: u8) -> LoadedLesson {
        let rtl = || load(&["verilog/02_alu_hier.v"], &[]);
        let gates = || load(&["synopsys/alu_syn.vg"], &["synopsys/mini_stdcell.lib"]);
        let vcd = || Some(load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap());
        let drc = || Some(load_drc(&fixture("synopsys/alu_drc.rve")).unwrap());
        let (payload, options) = match id {
            1 => (
                LessonPayload::Schematic(rtl()),
                ViewerOptions {
                    vcd: vcd(),
                    ..ViewerOptions::default()
                },
            ),
            2 => {
                let gate = gates();
                let top = gate.primary_top().unwrap();
                (
                    LessonPayload::Schematic(rtl()),
                    ViewerOptions {
                        compare: Some((gate, top)),
                        ..ViewerOptions::default()
                    },
                )
            }
            5 => {
                let map = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.map"));
                let oas = fixture("synopsys/alu_top.oas");
                let phys = load_oasis_with_stack(&oas, None, &map.unwrap()).unwrap();
                (
                    LessonPayload::Layout {
                        phys: Box::new(phys),
                        rtl: None,
                    },
                    ViewerOptions {
                        drc: drc(),
                        ..ViewerOptions::default()
                    },
                )
            }
            _ => {
                let tf = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.tf"));
                let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
                let def = fixture("synopsys/alu_icc2.def");
                let phys = load_def_with_stack(&def, Some(&lef), &tf.unwrap()).unwrap();
                let gate = gates();
                let xprobe = CrossProbeMap::build(&gate, gate.primary_top().unwrap(), &phys);
                let sta = StaBundle::load(
                    Some(&fixture("synopsys/alu_timing.rpt")),
                    Some(&fixture("synopsys/alu.sdc")),
                    Some(&fixture("synopsys/alu.sdf")),
                );
                (
                    LessonPayload::Layout {
                        phys: Box::new(phys),
                        rtl: Some((gate, xprobe)),
                    },
                    ViewerOptions {
                        sta: Some(sta.unwrap()),
                        spef: Some(load_spef(&fixture("synopsys/alu.spef")).unwrap()),
                        drc: drc(),
                        vcd: vcd(),
                        ..ViewerOptions::default()
                    },
                )
            }
        };
        LoadedLesson {
            lesson: &LAB_LESSONS[usize::from(id - 1)],
            payload,
            options,
        }
    }

    /// Counts the `clear_graphics` calls of a surface of its kind.
    struct Clears(SurfaceKind, Rc<Count<usize>>);

    impl RenderSurface for Clears {
        fn kind(&self) -> SurfaceKind {
            self.0
        }

        fn render(
            &mut self,
            _: &Scene,
            _: &Camera,
            _: Option<DesignRef>,
            _: Rect,
            _: &mut Buffer,
            _: FrameContext,
        ) {
        }

        fn clear_graphics(&mut self) {
            self.1.set(self.1.get() + 1);
        }
    }

    fn open(id: u8) -> (App, Terminal<TestBackend>) {
        let loaded = lesson(id);
        drawn(
            App::from_lab_lesson(loaded, TerminalCaps::default(), SurfaceArg::Auto).unwrap(),
            120,
            40,
        )
    }

    /// Puts surfaces of `kind` counting their clears in both panes.
    fn spy(app: &mut App, kind: SurfaceKind) -> Rc<Count<usize>> {
        let clears = Rc::new(Count::new(0));
        app.left.surface = Box::new(Clears(kind, Rc::clone(&clears)));
        app.right.surface = Box::new(Clears(kind, Rc::clone(&clears)));
        clears
    }

    #[test]
    fn a_switch_replaces_the_payload_and_every_overlay() {
        let (mut app, _term) = open(6);
        app.export_dir = PathBuf::from("lab-out");
        let area = app.area;
        assert_eq!(app.view_mode, ViewMode::Split);
        assert!(app.sta.is_some() && app.spef.is_some() && app.vcd.is_some());
        assert!(app.layout.drc.is_some() && app.layout.phys.is_some());

        app.apply_loaded_lesson(lesson(1));
        assert_eq!(
            (app.lab_guide.unwrap().id, app.view_mode),
            (1, ViewMode::Schematic)
        );
        assert!(app.vcd.is_some() && app.design.is_some());
        assert!(app.sta.is_none() && app.spef.is_none());
        assert!(app.layout.drc.is_none() && app.layout.phys.is_none());

        app.apply_loaded_lesson(lesson(5));
        assert_eq!(
            (app.lab_guide.unwrap().id, app.view_mode),
            (5, ViewMode::Layout)
        );
        assert!(app.layout.drc.is_some() && app.layout.phys.is_some());
        assert!(app.design.is_none() && app.vcd.is_none());

        app.apply_loaded_lesson(lesson(2));
        assert_eq!(
            (app.lab_guide.unwrap().id, app.view_mode),
            (2, ViewMode::Split)
        );
        assert!(app.compare.is_some() && app.design.is_some());
        assert!(app.layout.drc.is_none() && app.layout.phys.is_none());

        // Only the session carries over.
        assert_eq!(app.area, area);
        assert_eq!(app.export_dir, PathBuf::from("lab-out"));
        assert!(app.status.is_empty(), "{}", app.status);
    }

    #[test]
    fn only_a_switch_to_another_lesson_releases_the_graphics() {
        let (mut app, _term) = open(1);
        press(&mut app, '+');
        press(&mut app, 'n');
        app.inspector_scroll.at = 1;
        let clears = spy(&mut app, SurfaceKind::Box);
        let view = (app.left.camera, app.selected, app.inspector_scroll.at);
        assert!(view.1.is_some());

        app.open_lab_picker();
        app.switch_lab_lesson(1);
        assert!(app.modal.is_none());
        assert_eq!(
            (app.left.camera, app.selected, app.inspector_scroll.at),
            view
        );

        // A lesson that does not load and a surface that does not open
        // both leave the lesson shown as it is.
        app.open_lab_picker();
        app.switch_lab_lesson(11);
        assert!(app.status.starts_with("Lab load failed"), "{}", app.status);
        assert!(app.modal.is_none());
        app.lab_surface_arg = SurfaceArg::Kitty;
        app.open_lab_picker();
        app.apply_loaded_lesson(lesson(5));
        assert!(app.status.contains("Kitty graphics"), "{}", app.status);
        assert!(app.modal.is_none());
        assert_eq!(clears.get(), 0);
        assert_eq!(
            (app.lab_guide.unwrap().id, app.view_mode),
            (1, ViewMode::Schematic)
        );
        assert_eq!(
            (app.left.camera, app.selected, app.inspector_scroll.at),
            view
        );

        app.lab_surface_arg = SurfaceArg::Auto;
        app.apply_loaded_lesson(lesson(5));
        assert_eq!(clears.get(), 2, "each pane once");
        assert_eq!(app.lab_guide.unwrap().id, 5);
        assert!(!app.take_terminal_clear(), "text surfaces redraw in place");
    }

    #[test]
    fn a_graphics_surface_on_either_side_redraws_from_a_cleared_terminal() {
        use SurfaceKind::{Box as BoxKind, HalfBlock, Kitty, Sixel};
        for kind in [Kitty, Sixel, BoxKind, HalfBlock] {
            let (mut app, mut term) = open(1);
            spy(&mut app, kind);
            // An image left over the cell of the next frame's origin.
            let stale = ratatui::buffer::Cell::new("X");
            term.backend_mut()
                .draw(std::iter::once((1, 0, &stale)))
                .unwrap();
            app.apply_loaded_lesson(lesson(2));
            let gfx = matches!(kind, Kitty | Sixel);
            assert_eq!(app.take_terminal_clear(), gfx, "{kind:?}");
            assert!(!app.take_terminal_clear(), "{kind:?}: asked once");
            if gfx {
                term.clear().unwrap();
            }
            term.draw(|f| app.render(f)).unwrap();
            let origin = term.backend().buffer()[(1, 0)].symbol();
            assert_eq!(origin, if gfx { "s" } else { "X" }, "{kind:?}");
        }

        // The surface of the lesson opened counts too.
        let (mut app, _term) = open(1);
        app.caps = TerminalCaps {
            kitty: true,
            picker: Some(Picker::halfblocks()),
            ..TerminalCaps::default()
        };
        app.lab_surface_arg = SurfaceArg::Kitty;
        app.apply_loaded_lesson(lesson(2));
        assert_eq!(app.surface_kind(), Kitty);
        assert!(app.take_terminal_clear());
    }
}
