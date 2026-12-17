//! Track S2-D: the STA overlays, keys, top bar, legend, Help and Inspector of
//! the TUI, driven headlessly with S2.0 types built in place.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use sililand::ir::{Design, DesignRef, InstanceId, ModuleId};
use sililand::phys::{CrossProbeMap, PdkPreset, PhysRef, PhysicalLayout, load_def, load_lef};
use sililand::render::{FrameContext, RenderSurface, SurfaceKind, TerminalCaps};
use sililand::scene::{Camera, LayerId, Scene};
use sililand::sta::{
    ClockDef, DelayTriplet, IoDelay, IoDelayKind, PathType, SdcConstraints, SdcTarget, SdfCell,
    SdfData, SdfInterconnect, SdfIoPath, SlackStatus, StaBundle, TimingException,
    TimingExceptionKind, TimingPath, TimingPoint, TimingReport,
};
use sililand::tui::{App, Focus, ViewMode, ViewerOptions};
use sililand::verilog::{ParseOptions, parse_verilog};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn alu() -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    })
    .unwrap()
}

fn alu_def() -> PhysicalLayout {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    load_def(
        &fixture("layout/alu_sky130.def"),
        Some(&lef),
        PdkPreset::Sky130,
    )
    .unwrap()
}

/// Keeps the scene generation of each frame drawn.
#[derive(Default)]
struct Spy(Arc<Mutex<Vec<u64>>>);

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
        ctx: FrameContext,
    ) {
        self.0.lock().unwrap().push(ctx.scene_gen);
    }
}

fn spy() -> (Box<Spy>, Arc<Mutex<Vec<u64>>>) {
    let spy = Spy::default();
    let gens = Arc::clone(&spy.0);
    (Box::new(spy), gens)
}

fn last(gens: &Arc<Mutex<Vec<u64>>>) -> u64 {
    *gens.lock().unwrap().last().unwrap()
}

fn point(name: &str, cell: Option<&str>, incr: Option<f64>, path: Option<f64>) -> TimingPoint {
    TimingPoint {
        point: name.into(),
        cell_type: cell.map(Into::into),
        is_net: cell.is_none(),
        incr_ns: incr,
        path_ns: path,
        edge: None,
        line: 0,
    }
}

fn path(index: usize, check: &str, slack: f64) -> TimingPath {
    TimingPath {
        index,
        startpoint: "u_rf/rdata1".into(),
        endpoint: "u_rf/wdata".into(),
        path_group: Some("clk".into()),
        path_type: if check == "hold" {
            PathType::Min
        } else {
            PathType::Max
        },
        check_kind: check.into(),
        launch_clock_points: Vec::new(),
        data_points: vec![
            point("u_rf/rdata1", Some("regfile"), Some(0.35), Some(0.35)),
            point("op_a", None, None, None),
            point("u_alu/a", Some("alu_core"), Some(0.03), Some(0.38)),
            point("u_alu/y", Some("alu_core"), Some(0.95), Some(1.33)),
            point("u_rf/wdata", Some("regfile"), Some(0.04), Some(1.37)),
        ],
        data_arrival_ns: 1.37,
        // Setup slack is required - arrival; hold slack is arrival - required.
        data_required_ns: if check == "hold" {
            1.37 - slack
        } else {
            1.37 + slack
        },
        slack_ns: slack,
        status: if slack < 0.0 {
            SlackStatus::Violated
        } else {
            SlackStatus::Met
        },
        line: 0,
        arrival_line: 0,
        required_line: 0,
        slack_line: 0,
    }
}

fn report() -> TimingReport {
    TimingReport {
        source: "alu_timing.rpt".into(),
        paths: vec![
            path(0, "setup", -0.42),
            path(1, "setup", 0.85),
            path(2, "hold", -0.05),
        ],
        ..TimingReport::default()
    }
}

fn clocks() -> SdcConstraints {
    SdcConstraints {
        source: "alu.sdc".into(),
        clocks: vec![ClockDef {
            name: "clk".into(),
            period_ns: 10.0,
            waveform: None,
            targets: vec![SdcTarget::Port("clk".into())],
            line: 0,
        }],
        io_delays: vec![IoDelay {
            kind: IoDelayKind::Input,
            clock: "clk".into(),
            delay_ns: -0.5,
            is_min: false,
            is_max: true,
            targets: vec![SdcTarget::AllInputs],
            line: 0,
        }],
        exceptions: vec![false_path()],
        ..Default::default()
    }
}

fn false_path() -> TimingException {
    TimingException {
        kind: TimingExceptionKind::FalsePath,
        from: vec![SdcTarget::Port("instr".into())],
        through: Vec::new(),
        to: vec![SdcTarget::Cell("u_rf".into())],
        line: 0,
    }
}

fn exceptions_only() -> SdcConstraints {
    SdcConstraints {
        source: "alu.sdc".into(),
        exceptions: vec![false_path()],
        ..Default::default()
    }
}

fn typ(ns: f64) -> DelayTriplet {
    DelayTriplet {
        min: None,
        typ: Some(ns),
        max: None,
    }
}

fn sdf() -> SdfData {
    SdfData {
        source: "alu.sdf".into(),
        cells: vec![SdfCell {
            celltype: "alu_core".into(),
            instance: "u_alu".into(),
            iopaths: vec![SdfIoPath {
                from_pin: "a".into(),
                from_edge: None,
                to_pin: "y".into(),
                cond: None,
                rise: typ(0.42),
                fall: Some(typ(0.38)),
                line: 0,
            }],
        }],
        interconnects: vec![SdfInterconnect {
            from_pin: "u_rf/rdata1".into(),
            to_pin: "u_alu/a".into(),
            rise: typ(0.031),
            fall: None,
        }],
        ..Default::default()
    }
}

fn bundle(timing: bool, sdc: Option<SdcConstraints>, with_sdf: bool) -> StaBundle {
    StaBundle {
        timing: timing.then(report),
        sdc,
        sdf: with_sdf.then(sdf),
    }
}

fn full() -> StaBundle {
    bundle(true, Some(clocks()), true)
}

fn press(app: &mut App, c: char) -> bool {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn term(w: u16, h: u16) -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(w, h)).unwrap()
}

fn draw(app: &mut App, term: &mut Terminal<TestBackend>) -> String {
    term.draw(|f| app.render(f)).unwrap();
    let buf = term.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn row(screen: &str, y: usize) -> &str {
    screen.lines().nth(y).unwrap()
}

/// The visibility of layer `id` in `scene`, `None` when it has none.
fn shown(scene: &Scene, id: LayerId) -> Option<bool> {
    scene.layer(id).map(|l| l.visible)
}

fn overlays(scene: &Scene) -> Vec<LayerId> {
    scene
        .layers
        .iter()
        .map(|l| l.id)
        .filter(|id| id.is_overlay())
        .collect()
}

fn base_visible(scene: &Scene) -> Vec<bool> {
    scene
        .layers
        .iter()
        .filter(|l| !l.id.is_overlay())
        .map(|l| l.visible)
        .collect()
}

fn instance(design: &Design, name: &str) -> InstanceId {
    let top = design.module(design.primary_top().unwrap());
    top.instances.iter().find(|i| i.name == name).unwrap().id
}

fn sta(app: &App) -> &sililand::tui::StaState {
    app.sta.as_ref().unwrap()
}

#[test]
fn options_show_the_overlays_on_the_first_frame_and_set_sta_redraws_at_once() {
    // Through ViewerOptions, as the CLI passes them: the first frame has them.
    let (surface, _) = spy();
    let mut app = App::with_surface(alu(), TerminalCaps::default(), surface);
    app.apply_options(ViewerOptions {
        show_pg: false,
        sta: Some(full()),
        ..ViewerOptions::default()
    });
    let screen = draw(&mut app, &mut term(160, 50));
    assert_eq!(
        overlays(&app.left.scene),
        [LayerId::CLOCK_TREE, LayerId::TIMING_PATH],
        "clock first, then timing"
    );
    assert_eq!(shown(&app.left.scene, LayerId::TIMING_PATH), Some(true));
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(true));
    assert!(
        screen.contains("TimingPath") && screen.contains("ClockTree"),
        "{screen}"
    );
    let s = sta(&app);
    assert!(s.show_timing && s.show_clocks);
    assert_eq!((s.active_path, s.path_count()), (0, 3));
    assert!(s.schematic_summary.is_some());

    // On an app already drawn, with the same camera: a new scene generation.
    let (surface, gens) = spy();
    let mut app = App::with_surface(alu(), TerminalCaps::default(), surface);
    let mut t = term(160, 50);
    draw(&mut app, &mut t);
    let before = last(&gens);
    let camera = app.left.camera;
    app.set_sta(full());
    draw(&mut app, &mut t);
    assert_ne!(last(&gens), before);
    assert_eq!(app.left.camera, camera);
    assert_eq!(overlays(&app.left.scene).len(), 2);

    // Nothing loaded is no STA at all.
    app.set_sta(StaBundle::default());
    assert!(app.sta.is_none());
    assert!(overlays(&app.left.scene).is_empty());
}

#[test]
fn a_layout_opened_with_sta_has_its_overlays_and_t_toggles_them() {
    let (surface, gens) = spy();
    let mut app = App::layout_with_surface(alu_def(), None, TerminalCaps::default(), surface);
    app.apply_options(ViewerOptions {
        show_pg: false,
        sta: Some(full()),
        ..ViewerOptions::default()
    });
    let mut t = term(160, 50);
    draw(&mut app, &mut t);
    assert_eq!(app.view_mode(), ViewMode::Layout);
    assert_eq!(shown(&app.left.scene, LayerId::TIMING_PATH), Some(true));
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(true));
    assert!(sta(&app).layout_summary.is_some());

    let before = last(&gens);
    let camera = app.left.camera;
    assert!(press(&mut app, 't'));
    let screen = draw(&mut app, &mut t);
    assert!(!sta(&app).show_timing);
    assert_eq!(shown(&app.left.scene, LayerId::TIMING_PATH), Some(false));
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(true));
    assert_ne!(last(&gens), before, "the layout is queried again");
    assert_eq!(app.left.camera, camera);
    assert!(screen.contains("Timing overlay: hidden"), "{screen}");

    // Keys 1-9 stay on the physical layers.
    let layers: Vec<bool> = app
        .layout
        .phys
        .as_ref()
        .unwrap()
        .layers
        .iter()
        .map(|l| l.visible)
        .collect();
    press(&mut app, '6');
    let after: Vec<bool> = app
        .layout
        .phys
        .as_ref()
        .unwrap()
        .layers
        .iter()
        .map(|l| l.visible)
        .collect();
    assert_ne!(after, layers);
    assert!(!sta(&app).show_timing && sta(&app).show_clocks);
}

#[test]
fn t_is_the_congestion_heatmap_in_pnr_panes_and_timing_elsewhere() {
    let mut app = App::new(alu());
    app.set_sta(full());
    let mut t = term(160, 50);
    draw(&mut app, &mut t);
    assert!(press(&mut app, 't'));
    assert!(!sta(&app).show_timing);
    assert!(press(&mut app, 't'));
    assert!(sta(&app).show_timing);

    // RTL alone: v opens P&R, where t is the heatmap.
    press(&mut app, 'v');
    assert_eq!(app.view_mode(), ViewMode::Pnr);
    let heat = app.left.scene.layers[2].clone();
    assert_eq!(heat.id, LayerId::CONGESTION);
    press(&mut app, 't');
    assert_eq!(app.left.scene.layers[2].visible, !heat.visible);
    assert!(sta(&app).show_timing, "timing untouched in P&R");

    // Split: the right P&R pane keeps the heatmap, the left schematic times.
    press(&mut app, 'v');
    assert_eq!(app.view_mode(), ViewMode::Split);
    draw(&mut app, &mut t);
    assert_eq!(overlays(&app.left.scene).len(), 2);
    press(&mut app, 't');
    assert!(!sta(&app).show_timing);
    assert_eq!(shown(&app.left.scene, LayerId::TIMING_PATH), Some(false));
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::RightCanvas);
    let heat = app.right.scene.layers[2].visible;
    press(&mut app, 't');
    assert_eq!(app.right.scene.layers[2].visible, !heat);
    assert!(!sta(&app).show_timing);
}

#[test]
fn braces_wrap_through_the_paths_and_refresh_both_caches() {
    let (surface, gens) = spy();
    let mut app = App::layout_with_surface(alu_def(), None, TerminalCaps::default(), surface);
    app.set_sta(full());
    let mut t = term(160, 70);
    app.minimap = false;
    draw(&mut app, &mut t);
    press(&mut app, 't');
    assert!(!sta(&app).show_timing);

    // QueryKey: the same camera queries the layout again.
    let before = last(&gens);
    assert!(press(&mut app, '}'));
    let screen = draw(&mut app, &mut t);
    let s = sta(&app);
    assert_eq!(s.active_path, 1);
    assert!(s.show_timing, "a path step shows the timing overlay");
    assert_eq!(shown(&app.left.scene, LayerId::TIMING_PATH), Some(true));
    assert_ne!(last(&gens), before);
    // InspectorKey: the Inspector shows the new path without a new selection.
    // The paths come worst slack first: the hold violation is second.
    assert!(screen.contains("Timing Path 2/3"), "{screen}");
    assert!(
        screen.contains("-0.050 ns VIOLATED") && screen.contains("Hold (Min)"),
        "{screen}"
    );
    assert!(
        screen.contains("Timing path 2/3: u_rf/rdata1 → u_rf/wdata"),
        "{screen}"
    );

    press(&mut app, '{');
    press(&mut app, '{');
    assert_eq!(sta(&app).active_path, 2, "wraps below the first");
    let screen = draw(&mut app, &mut t);
    assert!(
        screen.contains("Timing Path 3/3") && screen.contains("0.850 ns MET"),
        "{screen}"
    );
    press(&mut app, '}');
    assert_eq!(sta(&app).active_path, 0, "wraps past the last");

    // Without a report the braces are unbound.
    let mut app = App::new(alu());
    app.set_sta(bundle(false, None, true));
    assert!(!press(&mut app, '}'));
    assert!(sta(&app).show_timing && !sta(&app).show_clocks);
}

#[test]
fn x_toggles_clocks_shown_from_the_start_and_needs_clocks_or_io_delays() {
    let mut app = App::new(alu());
    app.set_sta(bundle(false, Some(clocks()), false));
    assert!(sta(&app).show_clocks && !sta(&app).show_timing);
    assert_eq!(overlays(&app.left.scene), [LayerId::CLOCK_TREE]);
    assert!(press(&mut app, 'x'));
    assert!(!sta(&app).show_clocks);
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(false));
    assert!(press(&mut app, 'x'));
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(true));
    // Without a report or SDF, t has nothing to show.
    app.status.clear();
    assert!(!press(&mut app, 't'));

    let mut app = App::new(alu());
    app.set_sta(bundle(false, Some(exceptions_only()), false));
    assert!(!sta(&app).show_clocks);
    assert!(
        overlays(&app.left.scene).is_empty(),
        "no clock group for exceptions"
    );
    assert!(!press(&mut app, 'x'));
}

#[test]
fn number_keys_reach_the_overlay_layer_at_their_index() {
    // SDC alone: ClockTree is the sixth layer.
    let mut app = App::new(alu());
    app.set_sta(bundle(false, Some(clocks()), false));
    assert_eq!(app.left.scene.layers[5].id, LayerId::CLOCK_TREE);
    let base = base_visible(&app.left.scene);
    press(&mut app, '6');
    assert!(!sta(&app).show_clocks);
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(false));
    assert_eq!(base_visible(&app.left.scene), base);
    press(&mut app, '6');
    assert!(sta(&app).show_clocks);
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(true));

    // Timing and SDC: clock first, so 6 is ClockTree and 7 TimingPath.
    let mut app = App::new(alu());
    app.set_sta(full());
    assert_eq!(app.left.scene.layers[5].id, LayerId::CLOCK_TREE);
    assert_eq!(app.left.scene.layers[6].id, LayerId::TIMING_PATH);
    press(&mut app, '7');
    assert!(!sta(&app).show_timing && sta(&app).show_clocks);
    assert_eq!(shown(&app.left.scene, LayerId::TIMING_PATH), Some(false));
    press(&mut app, '6');
    assert!(!sta(&app).show_clocks);
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(false));
    assert_eq!(base_visible(&app.left.scene), base);

    // A base layer still toggles alone, and stays so through an overlay change.
    press(&mut app, '1');
    assert!(!app.left.scene.layers[0].visible);
    press(&mut app, '7');
    assert!(!app.left.scene.layers[0].visible);
    assert_eq!(shown(&app.left.scene, LayerId::TIMING_PATH), Some(true));
    // A level change lays the schematic out again with the same settings.
    app.selected = Some(DesignRef::Instance(
        app.top,
        instance(app.design.as_ref().unwrap(), "u_alu"),
    ));
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.breadcrumb(), "alu_top > u_alu");
    assert!(!app.left.scene.layers[0].visible);
    assert_eq!(shown(&app.left.scene, LayerId::TIMING_PATH), Some(true));
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(false));
}

#[test]
fn p_lays_out_again_with_one_set_of_overlays() {
    let mut app = App::new(alu());
    app.set_sta(full());
    press(&mut app, 'x');
    app.handle_key(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SHIFT));
    assert!(app.show_pg);
    assert_eq!(
        overlays(&app.left.scene),
        [LayerId::CLOCK_TREE, LayerId::TIMING_PATH]
    );
    assert_eq!(shown(&app.left.scene, LayerId::CLOCK_TREE), Some(false));
    assert_eq!(shown(&app.left.scene, LayerId::TIMING_PATH), Some(true));
    app.handle_key(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SHIFT));
    assert_eq!(overlays(&app.left.scene).len(), 2);
}

#[test]
fn the_badge_and_key_hints_come_first_on_80_columns() {
    let mut app = App::new(alu());
    app.set_sta(full());
    let mut t = term(80, 24);
    let screen = draw(&mut app, &mut t);
    let top = row(&screen, 0);
    assert!(
        top.contains("[Schematic] [STA: 1/3 slack -0.420 ns VIOLATED] alu_top"),
        "{top}"
    );
    let x = top.chars().position(|c| c == '[').unwrap() + "[Schematic] ".chars().count();
    let cell = &t.backend().buffer()[(x as u16 + 1, 0)];
    assert_eq!(cell.symbol(), "S");
    assert_eq!(cell.fg, Color::Red);
    let bottom = row(&screen, 23);
    assert!(
        bottom.starts_with("t:Timing  {}:Path  x:Clk  hjkl:Pan"),
        "{bottom}"
    );

    // A met path, last of the worst-first order, is green; SDF alone hints
    // t only and has no badge.
    press(&mut app, '}');
    press(&mut app, '}');
    let screen = draw(&mut app, &mut t);
    assert!(row(&screen, 0).contains("[STA: 3/3 slack 0.850 ns MET]"));
    let cell = &t.backend().buffer()[(x as u16 + 1, 0)];
    assert_eq!(cell.fg, Color::Green);
    let mut app = App::new(alu());
    app.set_sta(bundle(false, None, true));
    let screen = draw(&mut app, &mut t);
    assert!(!row(&screen, 0).contains("[STA"));
    assert!(
        row(&screen, 23).starts_with("t:Timing  hjkl:Pan"),
        "{screen}"
    );
}

#[test]
fn help_lists_the_sta_keys_after_p() {
    let mut app = App::new(alu());
    let mut t = term(120, 56);
    press(&mut app, '?');
    let screen = draw(&mut app, &mut t);
    let y = |what: &str| {
        screen
            .lines()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("{what}\n{screen}"))
    };
    let pg = y("Schematic: toggle PG pins");
    assert_eq!(y("Schematic/Layout: toggle timing overlay"), pg + 1);
    assert_eq!(y("STA: previous / next timing path"), pg + 2);
    assert_eq!(y("STA: open timing path list"), pg + 3);
    assert_eq!(y("STA: toggle SDC clock overlay"), pg + 4);
    assert!(y("Search its cells and nets") > pg + 4);
}

#[test]
fn physical_cells_and_nets_show_the_path_constraints_and_sdf_delays() {
    let phys = alu_def();
    let comp = |name: &str| {
        phys.components
            .iter()
            .find(|c| c.inst_name == name)
            .unwrap()
            .id
    };
    let net = |name: &str| phys.nets.iter().find(|n| n.net_name == name).unwrap().id;
    let (u_alu, u_rf, op_a, clk) = (comp("u_alu"), comp("u_rf"), net("op_a"), net("clk"));
    let mut app = App::new_layout(phys, None);
    app.set_sta(full());
    app.minimap = false;
    let mut t = term(160, 70);

    // The lone chip, with nothing selected: its lines, then the STA ones.
    let screen = draw(&mut app, &mut t);
    for want in [
        "Chip alu_top",
        "Timing Path 1/3",
        "★ Max Incr",
        "0.950 ns at",
        "★  0.950",
        "SDC alu.sdc",
        "clk 10.000 ns",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }

    app.selected = Some(DesignRef::PhysicalCell(u_alu));
    let screen = draw(&mut app, &mut t);
    for want in [
        "Cell u_alu",
        "Macro",
        "Timing Path 1/3",
        "-0.420 ns VIOLATED",
        "SDF u_alu",
        "0.420 ns",
        "0.031 ns",
        "a → y  rise 0.420 fall 0.380",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }

    app.selected = Some(DesignRef::PhysicalCell(u_rf));
    let screen = draw(&mut app, &mut t);
    assert!(
        screen.contains("False Path") && screen.contains("instr → u_rf"),
        "{screen}"
    );

    app.selected = Some(DesignRef::PhysicalNet(op_a));
    let screen = draw(&mut app, &mut t);
    for want in [
        "Net op_a",
        "SDF op_a",
        "u_rf/rdata1 → u_alu/a  0.031 ns",
        "No constraints name it",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }

    app.selected = Some(DesignRef::PhysicalNet(clk));
    let screen = draw(&mut app, &mut t);
    assert!(
        screen.contains("SDC clk") && screen.contains("clk 10.000 ns"),
        "{screen}"
    );
    assert!(screen.contains("No SDF delays on it"), "{screen}");
}

#[test]
fn a_top_selection_below_a_drilled_down_split_names_the_top_item() {
    let design = alu();
    let top = design.primary_top().unwrap();
    let (u_alu, u_rf) = (instance(&design, "u_alu"), instance(&design, "u_rf"));
    let phys = alu_def();
    let xprobe = CrossProbeMap::build(&design, top, &phys);
    let mut app = App::new_layout(phys, Some((design, xprobe)));
    app.set_sta(full());
    app.minimap = false;
    let mut t = term(160, 70);
    draw(&mut app, &mut t);
    app.selected = Some(DesignRef::Instance(top, u_alu));
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.breadcrumb(), "alu_top > u_alu");

    // A layout click selects u_rf of the top while u_alu is shown.
    app.selected = Some(DesignRef::Instance(top, u_rf));
    let screen = draw(&mut app, &mut t);
    for want in [
        "Instance u_rf",
        "Timing Path 1/3",
        "SDC u_rf",
        "False Path",
        "SDF u_rf",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }
    assert!(!screen.contains("u_alu/u_rf"), "{screen}");

    // A net of the module shown is named by the path on screen.
    let module = app.module();
    let a = module.find_net("a").unwrap();
    let alu_id = app.module_id();
    app.selected = Some(DesignRef::Net(alu_id, a));
    let screen = draw(&mut app, &mut t);
    assert!(
        screen.contains("SDC u_alu/a") && screen.contains("SDF u_alu/a"),
        "{screen}"
    );

    // The top port reaches all_inputs.
    app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));
    let module = app.module();
    let instr = module.find_port("instr").unwrap();
    app.selected = Some(DesignRef::Port(top, instr));
    let screen = draw(&mut app, &mut t);
    assert!(
        screen.contains("In Delay") && screen.contains("-0.500 ns @clk max"),
        "{screen}"
    );
}

/// A directory of this test run's own, removed with its files when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn e_saves_the_whole_layout_with_the_overlays_shown() {
    let tmp = TempDir::new("tui_sta_export");
    let dir = &tmp.0;
    let mut app = App::new_layout(alu_def(), None);
    app.export_dir = dir.clone();
    app.set_sta(full());
    let mut t = term(160, 50);
    draw(&mut app, &mut t);
    // Zoomed in: the file still holds every component.
    for _ in 0..6 {
        press(&mut app, '+');
    }
    press(&mut app, 'e');
    let file = dir.join("alu_top.svg");
    let svg = fs::read_to_string(&file).unwrap();
    assert!(svg.contains(r#"id="layer-timingpath""#), "{svg}");
    assert!(svg.contains(r#"id="layer-clocktree""#));
    for name in ["u_dec", "u_rf", "u_alu"] {
        assert!(svg.contains(name), "{name}");
    }
    // A second export takes the next name and leaves the first as it was.
    press(&mut app, 't');
    press(&mut app, 'e');
    let second = fs::read_to_string(dir.join("alu_top_1.svg")).unwrap();
    assert!(!second.contains(r#"id="layer-timingpath""#));
    assert!(second.contains(r#"id="layer-clocktree""#));
    assert_eq!(fs::read_to_string(&file).unwrap(), svg);
}

#[test]
fn reload_matches_the_layout_to_the_new_design_before_drawing_again() {
    let design = alu();
    let top = design.primary_top().unwrap();
    let phys = alu_def();
    let xprobe = CrossProbeMap::build(&design, top, &phys);
    let comp = |name: &str| {
        phys.components
            .iter()
            .find(|c| c.inst_name == name)
            .unwrap()
            .id
    };
    let ids: Vec<(&str, u32)> = ["u_dec", "u_rf", "u_alu"].map(|n| (n, comp(n))).to_vec();
    let (surface, gens) = spy();
    let mut app = App::layout_with_surface(
        phys,
        Some((design, xprobe)),
        TerminalCaps::default(),
        surface,
    );
    app.set_sta(full());
    press(&mut app, '}');
    let mut t = term(160, 50);
    draw(&mut app, &mut t);
    let before = last(&gens);

    // The same top with its instances in another order: new instance ids.
    let src = fs::read_to_string(fixture("verilog/02_alu_hier.v"))
        .unwrap()
        .replace("\r\n", "\n");
    let (head, body) = src.split_once("    // Positional connection test").unwrap();
    let (dec_rf, alu_rest) = body.split_once("    alu_core u_alu").unwrap();
    let (alu_inst, tail) = alu_rest.split_once(");\n").unwrap();
    let reordered = format!("{head}    alu_core u_alu{alu_inst});\n{dec_rf}{tail}");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tui_sta_reload");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("alu_reordered.v");
    fs::write(&path, reordered).unwrap();
    let next = parse_verilog(&ParseOptions {
        paths: vec![path],
        ..Default::default()
    })
    .unwrap();
    let new_top = next.primary_top().unwrap();
    assert_ne!(
        instance(&next, "u_alu"),
        instance(app.design.as_ref().unwrap(), "u_alu")
    );
    let expect: Vec<(u32, DesignRef)> = ids
        .iter()
        .map(|&(name, id)| (id, DesignRef::Instance(new_top, instance(&next, name))))
        .collect();

    app.reload(Ok(next));
    assert_eq!(app.status, "Reloaded");
    let xprobe = app.layout.xprobe.as_ref().unwrap();
    for &(id, rtl) in &expect {
        assert_eq!(xprobe.resolve(PhysRef::Component(id)), rtl);
    }
    // The layout pane's items carry the new ids, under the same overlays.
    let refs: Vec<DesignRef> = app
        .right
        .scene
        .items
        .iter()
        .filter_map(|i| i.design_ref)
        .collect();
    for &(_, rtl) in &expect {
        assert!(refs.contains(&rtl), "{rtl:?}");
    }
    assert_eq!(overlays(&app.left.scene).len(), 2);
    assert_eq!(overlays(&app.right.scene).len(), 2);
    assert_eq!(sta(&app).active_path, 1, "the path on screen stays");
    draw(&mut app, &mut t);
    assert_ne!(last(&gens), before);
    let _: ModuleId = new_top;
}
