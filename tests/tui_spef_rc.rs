//! Track S3-D: the SPEF RC heatmap state, `w` and number keys, top bar,
//! legend, Help and Inspector readout of the TUI, driven headlessly with a
//! [`SpefSummary`] built in place (the S3.0 overlay functions are stubs here).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::ir::{Design, DesignRef, HierarchyPath};
use sililand::phys::{NetParasitics, PdkPreset, PhysicalLayout, SpefSummary, load_def, load_lef};
use sililand::render::{FrameContext, RenderSurface, SurfaceKind, TerminalCaps};
use sililand::scene::{Camera, Layer, LayerId, Rgba, Scene};
use sililand::sta::{ClockDef, SdcConstraints, SdcTarget, StaBundle};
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

fn net(name: &str, cap_ff: f64, res_ohm: f64) -> NetParasitics {
    NetParasitics {
        net_name: name.into(),
        total_cap_ff: cap_ff,
        total_res_ohm: res_ohm,
        elmore_ps: 0.5 * res_ohm * cap_ff * 1e-3,
        rank_pct: 0.0,
        line: 0,
    }
}

/// The `alu_top` parasitics: the long `alu_result[0]` feedback wire is the
/// hottest (185 fF, 1120 Ω, 103.6 ps), short local wires the coolest.
fn spef() -> SpefSummary {
    SpefSummary::from_nets(
        "alu_top",
        '/',
        ('[', ']'),
        vec![
            net("rs1[0]", 7.5, 16.0),
            net("zero_flag", 8.0, 18.0),
            net("alu_result[1]", 60.0, 400.0),
            net("op_a[0]", 42.0, 310.0),
            net("alu_op[0]", 30.0, 220.0),
            net("u_alu/y[0]", 20.0, 150.0),
            net("alu_result[0]", 185.0, 1120.0),
        ],
    )
}

fn clocks() -> StaBundle {
    StaBundle {
        sdc: Some(SdcConstraints {
            source: "alu.sdc".into(),
            clocks: vec![ClockDef {
                name: "clk".into(),
                period_ns: 10.0,
                waveform: None,
                targets: vec![SdcTarget::Port("clk".into())],
                line: 0,
            }],
            ..Default::default()
        }),
        ..Default::default()
    }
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

fn press(app: &mut App, c: char) -> bool {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn term(w: u16, h: u16) -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(w, h)).unwrap()
}

fn region(t: &Terminal<TestBackend>, area: Rect) -> String {
    let buf = t.backend().buffer();
    let mut out = String::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn draw(app: &mut App, t: &mut Terminal<TestBackend>) -> String {
    t.draw(|f| app.render(f)).unwrap();
    let area = t.backend().buffer().area;
    region(t, area)
}

fn row(screen: &str, y: usize) -> &str {
    screen.lines().nth(y).unwrap()
}

/// The Inspector's rows inside its border, with the minimap off and the
/// frame at least 110 columns wide.
fn inspector(app: &mut App, t: &mut Terminal<TestBackend>) -> String {
    app.minimap = false;
    draw(app, t);
    let a = t.backend().buffer().area;
    region(t, Rect::new(a.width - 35, 2, 34, a.height - 4))
}

fn overlays(scene: &Scene) -> Vec<LayerId> {
    let ids = scene.layers.iter().map(|l| l.id);
    ids.filter(|id| id.is_overlay()).collect()
}

/// The RC layer of the schematic on screen, added in place where the S3.0
/// overlay stub draws none, as the S3-B overlay does.
fn rc_layer_index(app: &mut App) -> usize {
    let layers = &mut app.left.scene.layers;
    if !layers.iter().any(|l| l.id == LayerId::PARASITIC_RC) {
        let at = layers.iter().take_while(|l| !l.id.is_overlay()).count();
        layers.insert(
            at,
            Layer {
                id: LayerId::PARASITIC_RC,
                name: "ParasiticRC".into(),
                z_order: 45,
                visible: true,
                color: Rgba::rgb(255, 72, 66),
                opacity: 255,
            },
        );
    }
    layers
        .iter()
        .position(|l| l.id == LayerId::PARASITIC_RC)
        .unwrap()
}

fn top_net(design: &Design, name: &str) -> DesignRef {
    let top = design.primary_top().unwrap();
    DesignRef::Net(top, design.module(top).find_net(name).unwrap())
}

fn top_port(design: &Design, name: &str) -> DesignRef {
    let top = design.primary_top().unwrap();
    DesignRef::Port(top, design.module(top).find_port(name).unwrap())
}

#[test]
fn viewer_options_and_set_spef_show_the_heatmap_from_the_first_frame() {
    let mut app = App::new(alu());
    app.apply_options(ViewerOptions {
        spef: Some(spef()),
        ..ViewerOptions::default()
    });
    assert!(app.show_rc_heatmap);
    let summary = app.spef.as_ref().unwrap();
    assert_eq!(summary.design, "alu_top");
    assert_eq!(summary.nets[0].net_name, "alu_result[0]");
    let screen = draw(&mut app, &mut term(120, 40));
    assert!(row(&screen, 0).contains("[RC: ON]"), "{screen}");

    // On an app already drawn, with the same camera: a new scene generation.
    let spy = Spy::default();
    let gens = Arc::clone(&spy.0);
    let mut app = App::with_surface(alu(), TerminalCaps::default(), Box::new(spy));
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    let before = *gens.lock().unwrap().last().unwrap();
    let camera = app.left.camera;
    app.set_spef(spef());
    draw(&mut app, &mut t);
    assert_ne!(*gens.lock().unwrap().last().unwrap(), before);
    assert_eq!(app.left.camera, camera);
    assert!(app.show_rc_heatmap);

    // A layout and Split take it the same way.
    let mut app = App::new_layout(alu_def(), None);
    app.set_spef(spef());
    let screen = draw(&mut app, &mut term(120, 40));
    assert!(row(&screen, 0).contains("[RC: ON]"), "{screen}");
}

#[test]
fn w_toggles_the_heatmap_and_does_nothing_without_a_spef() {
    let mut app = App::new(alu());
    let mut t = term(120, 40);
    assert!(!press(&mut app, 'w'), "w is unbound without a SPEF");
    assert!(app.spef.is_none() && !app.show_rc_heatmap);
    let screen = draw(&mut app, &mut t);
    assert!(
        !screen.contains("[RC") && !screen.contains("w:RC"),
        "{screen}"
    );

    app.set_spef(spef());
    assert!(press(&mut app, 'w'));
    assert!(!app.show_rc_heatmap);
    assert_eq!(app.status, "RC heatmap: hidden");
    let screen = draw(&mut app, &mut t);
    assert!(row(&screen, 0).contains("[RC: OFF]"), "{screen}");
    assert!(app.spef.is_some(), "hiding keeps the SPEF");

    // A held w does not repeat the toggle.
    let held =
        KeyEvent::new_with_kind(KeyCode::Char('w'), KeyModifiers::NONE, KeyEventKind::Repeat);
    app.handle_key(held);
    assert!(!app.show_rc_heatmap);
    press(&mut app, 'w');
    assert!(app.show_rc_heatmap);
    let screen = draw(&mut app, &mut t);
    assert!(row(&screen, 0).contains("[RC: ON]"), "{screen}");
}

#[test]
fn the_rc_layer_key_toggles_the_heatmap_as_w_does() {
    let mut app = App::new(alu());
    app.set_spef(spef());
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    let index = rc_layer_index(&mut app);
    let key = char::from(b'1' + index as u8);
    assert!(press(&mut app, key));
    assert!(!app.show_rc_heatmap, "the RC layer key is w");
    let rc = app.left.scene.layer(LayerId::PARASITIC_RC);
    assert!(rc.is_none_or(|l| l.visible), "never hidden apart from w");
    assert!(row(&draw(&mut app, &mut t), 0).contains("[RC: OFF]"));
    press(&mut app, 'w');
    assert!(app.show_rc_heatmap);

    // Beside the STA overlays the RC layer comes first, its key before theirs.
    let mut app = App::new(alu());
    app.set_sta(clocks());
    app.set_spef(spef());
    let index = rc_layer_index(&mut app);
    press(&mut app, 'x');
    press(&mut app, 'x');
    let order = overlays(&app.left.scene);
    assert_eq!(order, [LayerId::PARASITIC_RC, LayerId::CLOCK_TREE]);
    assert!(press(&mut app, char::from(b'1' + index as u8)));
    assert!(!app.show_rc_heatmap);
    assert!(
        app.sta.as_ref().unwrap().show_clocks,
        "the clock key is apart"
    );
}

#[test]
fn hiding_wires_or_buses_redraws_the_overlays_once_each() {
    let mut app = App::new(alu());
    app.set_sta(clocks());
    app.set_spef(spef());
    let mut t = term(120, 40);
    draw(&mut app, &mut t);
    for (key, id) in [('3', LayerId::WIRES), ('2', LayerId::BUSES)] {
        assert!(press(&mut app, key));
        let scene = &app.left.scene;
        assert_eq!(scene.layer(id).map(|l| l.visible), Some(false), "{id:?}");
        let clock = overlays(scene)
            .iter()
            .filter(|&&i| i == LayerId::CLOCK_TREE)
            .count();
        assert_eq!(clock, 1, "the overlays applied again replace the old ones");
        assert!(app.show_rc_heatmap);
    }
    // The hidden layers stay hidden through w and back.
    press(&mut app, 'w');
    press(&mut app, 'w');
    let scene = &app.left.scene;
    assert_eq!(scene.layer(LayerId::WIRES).map(|l| l.visible), Some(false));
    assert_eq!(scene.layer(LayerId::BUSES).map(|l| l.visible), Some(false));
}

#[test]
fn the_legend_starts_with_w_on_80_columns_except_in_pnr() {
    let mut app = App::new(alu());
    app.set_spef(spef());
    let mut t = term(80, 24);
    let screen = draw(&mut app, &mut t);
    assert!(row(&screen, 23).starts_with("w:RC  hjkl:Pan"), "{screen}");
    assert!(row(&screen, 0).contains("[RC: ON]"), "{screen}");

    // With the STA keys, both stay in front.
    app.set_sta(clocks());
    let screen = draw(&mut app, &mut t);
    assert!(
        row(&screen, 23).starts_with("w:RC  x:Clk  hjkl:Pan"),
        "{screen}"
    );

    let mut app = App::new_layout(alu_def(), None);
    app.set_spef(spef());
    let screen = draw(&mut app, &mut t);
    assert!(row(&screen, 23).starts_with("w:RC  Tab:Pane"), "{screen}");

    let mut app = App::new(alu());
    app.set_spef(spef());
    press(&mut app, 'v');
    assert_eq!(app.view_mode(), ViewMode::Pnr);
    let screen = draw(&mut app, &mut t);
    assert!(!row(&screen, 23).contains("w:RC"), "{screen}");
}

#[test]
fn a_selected_net_or_port_shows_its_rc_with_the_worst_bit_of_a_bus() {
    let design = alu();
    let (result, zero) = (
        top_net(&design, "alu_result"),
        top_port(&design, "zero_flag"),
    );
    let mut app = App::new(design);
    app.set_spef(spef());
    let mut t = term(160, 50);

    app.selected = Some(result);
    let text = inspector(&mut app, &mut t);
    for want in [
        "Net alu_result",
        "SPEF RC alu_result",
        "Matched   alu_result[0]",
        "Cap       185.0 fF",
        "ΣR        1120.0 Ω",
        "0.5ΣR·C",
        "103.6 ps",
        "Rank      100%",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }

    app.selected = Some(zero);
    let text = inspector(&mut app, &mut t);
    for want in [
        "Port zero_flag",
        "SPEF RC zero_flag",
        "Cap       8.0 fF",
        "ΣR        18.0 Ω",
        "0.1 ps",
        "Rank      17%",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    assert!(!text.contains("Matched"), "an exact name\n{text}");

    // A net the SPEF lacks says so; hiding the heatmap keeps the figures.
    app.selected = Some(top_net(&app.design.clone().unwrap(), "rd"));
    let text = inspector(&mut app, &mut t);
    assert!(
        text.contains("SPEF RC rd") && text.contains("Not in the SPEF"),
        "{text}"
    );
    app.selected = Some(result);
    press(&mut app, 'w');
    assert!(inspector(&mut app, &mut t).contains("103.6 ps"));
}

#[test]
fn a_submodule_net_is_named_under_its_instance_path_and_a_top_net_is_not() {
    let design = alu();
    let top = design.primary_top().unwrap();
    let top_mod = design.module(top);
    let u_alu = top_mod
        .instances
        .iter()
        .find(|i| i.name == "u_alu")
        .unwrap();
    let (u_alu_id, core) = (u_alu.id, u_alu.module_id);
    let y = DesignRef::Net(core, design.module(core).find_net("y").unwrap());
    let result = top_net(&design, "alu_result");
    let mut app = App::new(design);
    app.set_spef(spef());
    app.goto(HierarchyPath(vec![u_alu_id]), Some(y));
    assert_eq!(app.module_id(), core);
    let mut t = term(160, 50);
    let text = inspector(&mut app, &mut t);
    for want in ["SPEF RC u_alu/y", "Matched   u_alu/y[0]", "1.5 ps"] {
        assert!(text.contains(want), "{want}\n{text}");
    }

    // A top net picked on the layout of Split while the submodule shows.
    app.selected = Some(result);
    let text = inspector(&mut app, &mut t);
    assert!(text.contains("SPEF RC alu_result"), "{text}");
    assert!(!text.contains("u_alu/alu_result"), "{text}");
    assert!(text.contains("103.6 ps"), "{text}");
}

#[test]
fn a_physical_net_shows_its_rc_after_the_layout_lines() {
    let phys = alu_def();
    let id = phys
        .nets
        .iter()
        .find(|n| n.net_name == "alu_result[0]")
        .unwrap()
        .id;
    let mut app = App::new_layout(phys, None);
    app.set_spef(spef());
    app.selected = Some(DesignRef::PhysicalNet(id));
    let text = inspector(&mut app, &mut term(160, 50));
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what}\n{text}"));
    assert!(at("Net alu_result[0]") < at("SPEF RC alu_result[0]"));
    for want in ["Cap       185.0 fF", "103.6 ps", "Rank      100%"] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    assert!(!text.contains("Matched"), "{text}");
}

#[test]
fn the_module_and_a_lone_chip_list_the_three_hottest_nets() {
    let hottest = [
        "alu_result[0]  103.6 ps",
        "alu_result[1]  12.0 ps",
        "op_a[0]  6.5 ps",
    ];
    let mut t = term(160, 50);
    let mut app = App::new(alu());
    app.set_spef(spef());
    let module = inspector(&mut app, &mut t);
    let mut app = App::new_layout(alu_def(), None);
    app.set_spef(spef());
    let chip = inspector(&mut app, &mut t);
    for (head, text) in [("Module alu_top", module), ("Chip alu_top", chip)] {
        let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what}\n{text}"));
        assert!(at(head) < at("SPEF alu_top"));
        assert!(text.contains("Nets      7 extracted"), "{text}");
        assert!(at("Hottest") < at(hottest[0]));
        assert!(at(hottest[0]) < at(hottest[1]) && at(hottest[1]) < at(hottest[2]));
        assert!(text.contains("185.0 fF  1120.0 Ω"), "{text}");
        assert!(!text.contains("alu_op[0]"), "only three\n{text}");
    }
}

#[test]
fn w_keeps_the_inspector_scroll_and_a_new_selection_resets_it() {
    let design = alu();
    let result = top_net(&design, "alu_result");
    let mut app = App::new(design);
    app.set_spef(spef());
    let mut t = term(120, 16);
    app.focus = Focus::Inspector;
    let first = inspector(&mut app, &mut t);
    for _ in 0..3 {
        assert!(press(&mut app, 'j'));
    }
    let scrolled = inspector(&mut app, &mut t);
    assert_ne!(scrolled, first);
    assert!(press(&mut app, 'w'));
    assert!(!app.show_rc_heatmap);
    assert_eq!(inspector(&mut app, &mut t), scrolled, "w keeps the place");
    press(&mut app, 'w');
    assert_eq!(inspector(&mut app, &mut t), scrolled);

    app.selected = Some(result);
    let text = inspector(&mut app, &mut t);
    assert!(
        text.lines().next().unwrap().contains("Net alu_result"),
        "{text}"
    );
}

#[test]
fn help_lists_w_after_the_sta_keys_and_scrolls_to_it() {
    let mut app = App::new(alu());
    let mut t = term(120, 55);
    press(&mut app, '?');
    let screen = draw(&mut app, &mut t);
    let y = |what: &str| {
        screen
            .lines()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("{what}\n{screen}"))
    };
    let w = y("Toggle SPEF parasitic RC heatmap");
    assert_eq!(w, y("STA: toggle SDC clock overlay") + 1);
    assert!(w < y("Search its cells and nets"));
    assert!(row(&screen, w).contains(" w "), "{screen}");

    // 24 rows: the first page as before, the end shows it.
    let mut t = term(120, 24);
    let screen = draw(&mut app, &mut t);
    assert!(screen.contains("Pan (k pans up)") && screen.contains("j/k: Scroll"));
    assert!(!screen.contains("Search its cells and nets"));
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    let screen = draw(&mut app, &mut t);
    assert!(
        screen.contains("Toggle SPEF parasitic RC heatmap"),
        "{screen}"
    );
    assert!(screen.contains("Search its cells and nets"), "{screen}");
}

#[test]
fn e_saves_a_layout_with_the_spef_loaded() {
    let dir = std::env::temp_dir().join(format!("sililand_tui_spef_rc_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut app = App::new_layout(alu_def(), None);
    app.set_spef(spef());
    app.export_dir = dir.clone();
    draw(&mut app, &mut term(120, 40));
    press(&mut app, 'e');
    let path = dir.join("alu_top.svg");
    assert!(app.status.starts_with("Saved"), "{}", app.status);
    let svg = fs::read_to_string(&path).unwrap();
    assert!(svg.starts_with("<svg") || svg.starts_with("<?xml"), "{svg}");
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&dir).unwrap();
}
