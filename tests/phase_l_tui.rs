//! Phase L4: the schematic focus modes (`i`), cluster summaries and the
//! SPICE cut overlay of the TUI, driven headlessly.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::{Design, DesignRef, ModuleId};
use sililand::liberty::parse_liberty_str;
use sililand::phys::spef::load_spef;
use sililand::phys::{CrossProbeMap, PdkPreset, PhysicalLayout, load_def, load_lef};
use sililand::scene::{LayerId, Point, Primitive, Scene};
use sililand::spice::{SpiceDeck, load_spice};
use sililand::sta::{StaBundle, parse_timing_with_audit};
use sililand::tui::{App, Focus, LoadConfig, SchematicFocus, ViewerOptions};
use sililand::verilog::parse_verilog_str;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

/// The synthesized ALU, flat, on the cells of `mini_stdcell.lib`.
fn synth() -> Design {
    LoadConfig {
        paths: vec![fixture("synopsys/alu_syn.vg")],
        lib: vec![fixture("synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap()
}

fn timing() -> StaBundle {
    let text = fs::read_to_string(fixture("synopsys/alu_timing.rpt")).unwrap();
    StaBundle {
        timing: Some(parse_timing_with_audit(&text, "alu_timing.rpt").unwrap().0),
        ..StaBundle::default()
    }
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

/// `top` with `n` instances of a one-port cell, all on net `clk`.
fn fanout(n: usize) -> Design {
    let mut src = String::from("module leaf (input wire a);\nendmodule\n\n");
    src.push_str("module top (input wire clk);\n");
    for i in 0..n {
        writeln!(src, "    leaf u{i} (.a(clk));").unwrap();
    }
    src.push_str("endmodule\n");
    parse_verilog_str(&src, "fanout.v", None).unwrap()
}

/// `top` of `INV_X1` cells on `clk`, `n` of them named `{group}/u{i}` per group.
fn grouped(groups: &[(String, usize)]) -> Design {
    let mut src = String::from("module top (input wire clk);\n");
    for (group, n) in groups {
        for i in 0..*n {
            writeln!(src, "    INV_X1 \\{group}/u{i} (.A(clk));").unwrap();
        }
    }
    src.push_str("endmodule\n");
    let lib = fs::read_to_string(fixture("synopsys/mini_stdcell.lib")).unwrap();
    let lib = Arc::new(parse_liberty_str(&lib, "mini_stdcell.lib").unwrap());
    parse_verilog_str(&src, "grouped.v", Some(lib)).unwrap()
}

/// `big/` of 700 cells under 7 prefixes, then 29 groups of 20: 24 cards,
/// the last `(other)` with 7 groups.
fn clustered() -> Design {
    let mut groups: Vec<(String, usize)> = (0..7).map(|j| (format!("big/a{j}"), 100)).collect();
    groups.extend((0..29).map(|k| (format!("g{k:02}"), 20)));
    grouped(&groups)
}

fn deck() -> SpiceDeck {
    load_spice(&fixture("synopsys/alu_path.sp")).unwrap()
}

/// Opens the SPICE deck as `--spice` does.
fn with_deck(app: &mut App) {
    app.apply_options(ViewerOptions {
        spice: Some(deck()),
        ..ViewerOptions::default()
    });
}

/// The texts of a scene's labels.
fn labels(scene: &Scene) -> Vec<&str> {
    (scene.items.iter())
        .filter_map(|it| match &it.primitive {
            Primitive::Label { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// What a scene draws, in order.
fn drawn(scene: &Scene) -> Vec<String> {
    (scene.items.iter())
        .map(|it| format!("{:?} {:?}", it.layer, it.primitive))
        .collect()
}

/// Clicks world point `at` of a pane, centred on a 120×40 screen first.
fn click_at(app: &mut App, right: bool, at: Point) {
    draw(app, 120, 40);
    let area = if right {
        app.right_canvas()
    } else {
        app.canvas()
    };
    let camera = &mut app.pane_mut(right).camera;
    camera.zoom = camera.zoom.max(1.0);
    camera.offset_x = at.x - f64::from(area.width) / (2.0 * camera.zoom);
    camera.offset_y = at.y - f64::from(area.height) / (2.0 * camera.zoom);
    draw(app, 120, 40);
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle_mouse(MouseEvent {
            kind,
            column: area.x + area.width / 2,
            row: area.y + area.height / 2,
            modifiers: KeyModifiers::NONE,
        });
    }
}

/// Clicks the left pane's cluster card whose first line starts with `label`.
fn click_card(app: &mut App, label: &str) {
    let scene = &app.left.scene;
    let at = (scene.items.iter())
        .find_map(|it| match &it.primitive {
            Primitive::Label { pos, text, .. } if text.starts_with(label) => Some(*pos),
            _ => None,
        })
        .expect(label);
    let card = (scene.items.iter())
        .filter(|it| it.layer == LayerId::BLOCKS)
        .map(|it| it.bounds())
        .find(|b| b.contains(at))
        .unwrap();
    click_at(app, false, card.center());
}

/// Clicks `target`'s box on a pane.
fn click_item(app: &mut App, right: bool, target: DesignRef) {
    let scene = &app.pane(right).scene;
    let item = scene
        .items
        .iter()
        .find(|it| it.layer == LayerId::BLOCKS && it.design_ref == Some(target));
    let at = item.unwrap().bounds().center();
    click_at(app, right, at);
}

fn key(app: &mut App, code: KeyCode) -> bool {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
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

fn has(scene: &Scene, id: LayerId) -> bool {
    scene.layers.iter().any(|l| l.id == id)
}

fn instance(design: &Design, name: &str) -> DesignRef {
    let top = design.primary_top().unwrap();
    let inst = design.module(top).instances.iter().find(|i| i.name == name);
    DesignRef::Instance(top, inst.unwrap().id)
}

/// A directory of this test's own, removed with its files when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("phase_l_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = (fs::read_dir(&self.0).unwrap())
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn path_focus_steps_paths_with_timing_on_and_keeps_the_split_layout_camera() {
    let design = synth();
    let top = design.primary_top().unwrap();
    let phys = alu_def();
    let xprobe = CrossProbeMap::build(&design, top, &phys);
    let mut app = App::new_layout(phys, Some((design, xprobe)));
    app.set_sta(timing());
    app.minimap = false;
    draw(&mut app, 160, 50);
    let whole = app.left.scene.items.len();
    // The layout pane zoomed in, its step kept.
    app.focus = Focus::RightCanvas;
    keys(&mut app, "++");
    let layout_camera = app.right.camera;
    app.focus = Focus::Canvas;
    keys(&mut app, "t");
    assert!(!app.sta.as_ref().unwrap().show_timing);

    app.set_schematic_focus(SchematicFocus::Path { side_loads: true });
    assert_eq!(
        app.schematic_focus,
        SchematicFocus::Path { side_loads: true }
    );
    assert_eq!(app.left.scene.title, "alu_top");
    assert!(app.left.scene.items.len() < whole);
    let screen = draw(&mut app, 160, 50);
    assert!(screen.contains("alu_top [Path 1/"), "{screen}");

    // `}` lays the next path out with timing shown; the schematic is fitted
    // afresh without its steps, the layout keeps its camera and steps.
    keys(&mut app, "+");
    let zoomed = app.left.camera;
    assert!(key(&mut app, KeyCode::Char('}')));
    let sta = app.sta.as_ref().unwrap();
    assert_eq!(sta.active_path, 1);
    assert!(sta.show_timing);
    assert!(has(&app.left.scene, LayerId::TIMING_PATH));
    assert_eq!(app.right.camera, layout_camera);
    let fitted = app.left.camera;
    assert_ne!(fitted, zoomed);
    keys(&mut app, "z");
    assert_eq!(app.left.camera, fitted, "the schematic's steps went");
    app.focus = Focus::RightCanvas;
    keys(&mut app, "z");
    assert_ne!(app.right.camera, layout_camera, "the layout's steps stay");
    let screen = draw(&mut app, 160, 50);
    assert!(screen.contains("alu_top [Path 2/"), "{screen}");
}

#[test]
fn a_layout_without_rtl_takes_no_schematic_focus() {
    let mut app = App::new_layout(alu_def(), None);
    app.set_sta(timing());
    app.set_schematic_focus(SchematicFocus::Path { side_loads: false });
    assert_eq!(app.schematic_focus, SchematicFocus::Full);
}

#[test]
fn a_cone_focus_stays_pinned_on_picks_and_follows_options_and_its_layer_key() {
    let design = synth();
    let seed = instance(&design, "U_OBUF_0");
    let mut app = App::new(design);
    draw(&mut app, 120, 40);
    app.selected = Some(seed);
    keys(&mut app, "B");
    app.set_schematic_focus(SchematicFocus::Cone { gate: false });
    assert_eq!(app.schematic_focus, SchematicFocus::Cone { gate: false });
    assert!(draw(&mut app, 120, 40).contains("alu_top [Cone View]"));
    let cells = app.left.scene.items.len();

    // Picking another item keeps the cone on its seed.
    keys(&mut app, "n");
    assert_ne!(app.selected, Some(seed));
    assert_eq!(app.cone.as_ref().unwrap().seed, seed);

    // A palette option walks the seed again; the focus stays.
    let stop = app.cone_options.stop_at_flop;
    keys(&mut app, ":Stop Cone at Flops");
    key(&mut app, KeyCode::Enter);
    let cone = app.cone.as_ref().unwrap();
    assert!(cone.options.stop_at_flop != stop && cone.seed == seed);
    assert_eq!(app.schematic_focus, SchematicFocus::Cone { gate: false });
    assert!(
        app.left.scene.items.len() > cells,
        "through flops it reaches further"
    );

    // The cone layer's key ends the cone, and the focus with it.
    let at = app
        .left
        .scene
        .layers
        .iter()
        .position(|l| l.id == LayerId::LOGIC_CONE);
    let digit = char::from_digit(u32::try_from(at.unwrap()).unwrap() + 1, 10).unwrap();
    keys(&mut app, &digit.to_string());
    assert!(app.cone.is_none());
    assert_eq!(app.schematic_focus, SchematicFocus::Full);
}

#[test]
fn a_focus_in_a_module_too_large_to_draw_has_overlays_and_exports() {
    let design = fanout(50_001);
    let top = design.primary_top().unwrap();
    let u7 = instance(&design, "u7");
    let mut app = App::new(design);
    let dir = TempDir::new("too_large");
    app.export_dir = dir.0.clone();
    // Whole, it shows cards: no overlays, and `e` saves nothing.
    keys(&mut app, "e");
    assert!(app.status.contains("more than 50000"), "{}", app.status);
    assert!(dir.files().is_empty());

    app.selected = Some(u7);
    keys(&mut app, "B");
    app.set_schematic_focus(SchematicFocus::Cone { gate: false });
    assert_eq!(app.schematic_focus, SchematicFocus::Cone { gate: false });
    assert!(has(&app.left.scene, LayerId::LOGIC_CONE));
    keys(&mut app, "e");
    assert_eq!(dir.files(), ["top_cone.svg"], "{}", app.status);
    assert!(matches!(app.cone.as_ref().unwrap().seed, DesignRef::Instance(m, _) if m == top));
}

#[test]
fn reload_keeps_a_path_focus_and_ends_a_cone_one() {
    let design = synth();
    let seed = instance(&design, "U_OBUF_0");
    let mut app = App::new(design);
    app.set_sta(timing());
    app.set_schematic_focus(SchematicFocus::Path { side_loads: false });
    let items = app.left.scene.items.len();
    app.reload(Err(anyhow::anyhow!("parse error")));
    assert!(app.status.starts_with("Reload failed"), "{}", app.status);
    assert_eq!(
        app.left.scene.items.len(),
        items,
        "a failed reload keeps the screen"
    );
    app.reload(Ok(synth()));
    assert_eq!(
        app.schematic_focus,
        SchematicFocus::Path { side_loads: false }
    );
    assert!(draw(&mut app, 120, 40).contains("alu_top [Path 1/"));

    app.selected = Some(seed);
    keys(&mut app, "F");
    app.set_schematic_focus(SchematicFocus::Cone { gate: false });
    app.reload(Ok(synth()));
    assert_eq!(app.schematic_focus, SchematicFocus::Full);
    assert!(app.cone.is_none());
    let _: ModuleId = app.module_id();
}

#[test]
fn cluster_cards_open_on_click_and_enter_and_close_on_u() {
    let mut app = App::new(clustered());
    let dir = TempDir::new("clusters");
    app.export_dir = dir.0.clone();
    draw(&mut app, 120, 40);
    app.set_schematic_focus(SchematicFocus::Cluster { gate: false });
    assert!(draw(&mut app, 120, 40).contains("top: 24 clusters [Clusters]"));

    // Over 500 cells that split again open as cards of their own; cards
    // are no schematic to save.
    click_card(&mut app, "big/");
    assert_eq!(app.selected, None);
    key(&mut app, KeyCode::Enter);
    assert!(draw(&mut app, 120, 40).contains("top: 7 clusters [big/]"));
    keys(&mut app, "e");
    assert!(app.status.contains("shows cluster cards"), "{}", app.status);

    // `u` closes the card before it leaves the level.
    keys(&mut app, "u");
    assert!(draw(&mut app, 120, 40).contains("top: 24 clusters [Clusters]"));

    // The (other) card's 140 cells are laid out, and saved as such.
    click_card(&mut app, "(other) 7 clusters");
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        app.schematic_focus,
        SchematicFocus::ClusterSubset { gate: false }
    );
    assert!(draw(&mut app, 120, 40).contains("top [(other)]"));
    keys(&mut app, "e");
    assert_eq!(dir.files(), ["top_cluster.svg"], "{}", app.status);

    // A reload drops the opened cards.
    app.reload(Ok(clustered()));
    assert_eq!(app.schematic_focus, SchematicFocus::Full);
}

#[test]
fn search_opens_the_cluster_holding_a_cell_too_deep_in_a_large_module() {
    let design = grouped(&[("big".to_string(), 49_900), ("small".to_string(), 101)]);
    let target = instance(&design, "small/u7");
    let mut app = App::new(design);
    assert!(draw(&mut app, 120, 40).contains("top: 2 clusters"));
    keys(&mut app, "/small/u7/A");
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.selected, Some(target));
    assert_eq!(app.selected_pin, Some(("A".into(), true)));
    assert_eq!(
        app.schematic_focus,
        SchematicFocus::ClusterSubset { gate: false }
    );
    assert!(draw(&mut app, 120, 40).contains("top [small/]"));
}

#[test]
fn search_leaves_a_focus_that_hides_its_find() {
    let design = synth();
    let target = instance(&design, "u_dec/U5");
    let mut app = App::new(design);
    app.set_sta(timing());
    app.set_schematic_focus(SchematicFocus::Path { side_loads: false });
    keys(&mut app, "/u_dec/U5");
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.schematic_focus, SchematicFocus::Full);
    assert_eq!(app.selected, Some(target));
}

#[test]
fn timing_and_spef_arriving_fill_the_cluster_cards() {
    let mut app = App::new(synth());
    app.set_schematic_focus(SchematicFocus::Cluster { gate: false });
    assert_eq!(app.schematic_focus, SchematicFocus::Cluster { gate: false });
    let marked =
        |app: &App, head: &str| labels(&app.left.scene).iter().any(|l| l.starts_with(head));
    assert!(!marked(&app, "slack ") && !marked(&app, "RC "));
    app.set_sta(timing());
    assert!(marked(&app, "slack "));
    // The fixture's SPEF names top-level nets alone; one under `u_alu`.
    let dir = TempDir::new("spef");
    let spef = dir.0.join("alu_inner.spef");
    fs::write(&spef, INNER_SPEF).unwrap();
    app.set_spef(load_spef(&spef).unwrap());
    assert!(marked(&app, "RC "), "{:?}", labels(&app.left.scene));
}

#[test]
fn the_spice_cut_is_one_overlay_slot_drawn_last() {
    let mut app = App::new(synth());
    app.set_sta(timing());
    assert!(!has(&app.left.scene, LayerId::SPICE_CUT));
    with_deck(&mut app);
    let ids: Vec<LayerId> = app.left.scene.layers.iter().map(|l| l.id).collect();
    assert_eq!(ids.last(), Some(&LayerId::SPICE_CUT));
    let whole = drawn(&app.left.scene);

    // Its layer key hides the cut, then draws it again in its slot.
    let at = ids.len().to_string();
    keys(&mut app, &at);
    let layer = app.left.scene.layers.last().unwrap();
    assert!(layer.id == LayerId::SPICE_CUT && !layer.visible);
    keys(&mut app, &at);
    assert_eq!(drawn(&app.left.scene), whole);
    // A cone drawn later keeps it last.
    app.selected = Some(instance(app.design.as_ref().unwrap(), "U_OBUF_0"));
    keys(&mut app, "B");
    assert_eq!(app.left.scene.layers.last().unwrap().id, LayerId::SPICE_CUT);
}

#[test]
fn compare_binds_the_deck_and_each_focus_to_its_own_design() {
    let rtl = LoadConfig {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let mut app = App::new(rtl);
    with_deck(&mut app);
    let gate = synth();
    let (top, seed) = (gate.primary_top().unwrap(), instance(&gate, "U_OBUF_0"));
    app.set_compare(gate, top);
    assert!(
        has(&app.right.scene, LayerId::SPICE_CUT),
        "the Gate pane has the deck's cut"
    );

    app.set_schematic_focus(SchematicFocus::SpiceDeck {
        show_context: false,
    });
    let screen = draw(&mut app, 160, 50);
    assert_eq!(
        app.schematic_focus,
        SchematicFocus::SpiceDeck {
            show_context: false
        }
    );
    assert!(screen.contains("alu_top [SPICE]"), "{screen}");

    // A Gate cone focuses the Gate pane alone, wherever `v` shows it.
    app.set_schematic_focus(SchematicFocus::Full);
    click_item(&mut app, true, seed);
    assert_eq!(app.selected, Some(seed));
    keys(&mut app, "B");
    app.set_schematic_focus(SchematicFocus::Cone { gate: true });
    let screen = draw(&mut app, 160, 50);
    assert_eq!(screen.matches("alu_top [Cone View]").count(), 1, "{screen}");
    keys(&mut app, "v");
    assert_eq!(app.schematic_focus, SchematicFocus::Cone { gate: true });
    assert!(draw(&mut app, 160, 50).contains("alu_top [Cone View]"));
}

/// One RC net of `alu_syn.vg` named under `u_alu`.
const INNER_SPEF: &str = "*SPEF \"IEEE 1481-1998\"
*DESIGN \"alu_top\"
*DIVIDER /
*DELIMITER :
*BUS_DELIMITER []
*T_UNIT 1 NS
*C_UNIT 1 PF
*R_UNIT 1 KOHM

*D_NET u_alu/n0 0.010
*CONN
*I u_alu/U1:A I
*CAP
1 u_alu/n0:1 0.010
*RES
1 u_alu/n0:1 u_alu/U1:A 0.1
*END
";

/// Runs the palette's best match for `query`.
fn run(app: &mut App, query: &str) {
    keys(app, ":");
    keys(app, query);
    key(app, KeyCode::Enter);
}

/// Whether a scene draws anything on layer `id`.
fn draws_on(scene: &Scene, id: LayerId) -> bool {
    scene.items.iter().any(|it| it.layer == id)
}

#[test]
fn i_isolates_the_path_the_cone_or_the_deck_and_i_or_esc_ends_it_in_one_press() {
    // Nothing to isolate: a hint, and the whole module stays.
    let mut app = App::new(synth());
    keys(&mut app, "i");
    assert_eq!(app.schematic_focus, SchematicFocus::Full);
    assert!(
        app.status.starts_with("Nothing to isolate"),
        "{}",
        app.status
    );

    // The deck's cells; the top bar names the focus, and the cut in Full.
    let top_bar = |app: &mut App| draw(app, 160, 50).lines().next().unwrap().to_string();
    with_deck(&mut app);
    assert!(top_bar(&mut app).contains(" ─ [SPICE]"));
    keys(&mut app, "i");
    assert_eq!(
        app.schematic_focus,
        SchematicFocus::SpiceDeck {
            show_context: false
        }
    );
    keys(&mut app, "i");
    assert_eq!(app.schematic_focus, SchematicFocus::Full);

    // A cone comes first; Esc ends its focus and keeps it, then clears it.
    let seed = instance(app.design.as_ref().unwrap(), "U_OBUF_0");
    app.selected = Some(seed);
    keys(&mut app, "Bi");
    assert_eq!(app.schematic_focus, SchematicFocus::Cone { gate: false });
    assert!(top_bar(&mut app).contains(" ─ [Cone View]"));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.schematic_focus, SchematicFocus::Full);
    assert!(!app.status.starts_with("Focus:"), "{}", app.status);
    assert_eq!(app.selected, Some(seed));
    assert!(draws_on(&app.left.scene, LayerId::LOGIC_CONE));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.selected, None);
    assert!(!draws_on(&app.left.scene, LayerId::LOGIC_CONE));

    // A timing path comes before both, with its side loads; `p` and
    // `Enter` pick another path in it.
    app.set_sta(timing());
    keys(&mut app, "i");
    assert_eq!(
        app.schematic_focus,
        SchematicFocus::Path { side_loads: true }
    );
    assert!(top_bar(&mut app).contains(" ─ [Path+Loads]"));
    keys(&mut app, "p");
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.sta.as_ref().unwrap().active_path, 1);
    assert!(draw(&mut app, 160, 50).contains("alu_top [Path 2/"));
    keys(&mut app, "i");
    assert_eq!(app.schematic_focus, SchematicFocus::Full);

    // A layout alone has no schematic to isolate on.
    let mut layout = App::new_layout(alu_def(), None);
    layout.set_sta(timing());
    keys(&mut layout, "i");
    assert_eq!(layout.schematic_focus, SchematicFocus::Full);
    assert_eq!(layout.status, "Focus needs a schematic on screen");
}

#[test]
fn a_clicked_card_shows_its_cells_and_worst_path_and_another_shows_from_the_top() {
    let mut app = App::new(synth());
    app.set_sta(timing());
    app.set_schematic_focus(SchematicFocus::Cluster { gate: false });
    click_card(&mut app, "u_dec/");
    let screen = draw(&mut app, 200, 60);
    for want in [
        "Cards     4 at depth 0",
        "Card      u_dec/",
        "Cells     6 (0 sequential)",
        "Worst     1.150 ns, path #3",
        "Enter opens it",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }

    // Scrolled down, another card shows from its top, with its own lines.
    app.focus = Focus::Inspector;
    for _ in 0..3 {
        key(&mut app, KeyCode::PageDown);
    }
    let scrolled = draw(&mut app, 200, 60);
    assert!(!scrolled.contains("Module alu_top"), "{scrolled}");
    app.focus = Focus::Canvas;
    click_card(&mut app, "u_rf/");
    let screen = draw(&mut app, 200, 60);
    for want in [
        "Module alu_top",
        "Card      u_rf/",
        "Cells     9 (2 sequential)",
        "Worst     -0.420 ns, path #1",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }
    assert!(!screen.contains("u_dec/ "), "{screen}");
}

#[test]
fn the_inspector_wraps_the_spice_cut_at_80x24_and_enter_previews_the_first_stage() {
    let mut app = App::new(synth());
    app.set_sta(timing());
    app.set_spef(load_spef(&fixture("synopsys/alu.spef")).unwrap());
    with_deck(&mut app);
    app.set_schematic_focus(SchematicFocus::SpiceDeck { show_context: true });

    // The focus lines come first; the stages after them still open.
    let sta = app.sta.as_ref().unwrap();
    let line = sta.bundle.timing.as_ref().unwrap().paths[0].data_points[0].line;
    app.focus = Focus::Inspector;
    let screen = draw(&mut app, 200, 100);
    assert!(screen.contains("View      SPICE+Ctx"), "{screen}");
    assert!(key(&mut app, KeyCode::Enter));
    let preview = format!("alu_timing.rpt:{line} (in-memory");
    assert!(draw(&mut app, 200, 100).contains(&preview), "{preview}");
    key(&mut app, KeyCode::Enter);

    // 80×24: each cut net and cap row wraps whole, its provenance on it.
    let mut pages = String::new();
    for _ in 0..80 {
        pages.push_str(&draw(&mut app, 80, 24));
        key(&mut app, KeyCode::PageDown);
    }
    for want in [
        "op_a[0] [CUT]",
        "Pin cap",
        "ΔC",
        "under",
        "alu.spef:",
        "alu_path.sp:",
    ] {
        assert!(pages.contains(want), "{want}");
    }
}

#[test]
fn the_palette_focus_commands_need_a_schematic_and_toggle_from_the_whole_module() {
    let mut layout = App::new_layout(alu_def(), None);
    layout.set_sta(timing());
    run(&mut layout, "focus timing path");
    assert_eq!(
        layout.status,
        "Focus Timing Path Sub-Schematic: needs a schematic on screen"
    );

    let mut app = App::new(synth());
    run(&mut app, "focus timing path");
    assert_eq!(
        app.status,
        "Focus Timing Path Sub-Schematic: needs timing paths (--timing)"
    );
    app.set_sta(timing());
    run(&mut app, "focus timing path");
    let path = |side_loads| SchematicFocus::Path { side_loads };
    assert_eq!(app.schematic_focus, path(true));
    run(&mut app, "side-load stubs");
    assert_eq!(app.schematic_focus, path(false));
    run(&mut app, "side-load stubs");
    assert_eq!(app.schematic_focus, path(true));
    run(&mut app, "cluster summary");
    assert_eq!(app.schematic_focus, SchematicFocus::Cluster { gate: false });
    run(&mut app, "cluster summary");
    assert_eq!(app.schematic_focus, SchematicFocus::Full);

    run(&mut app, "spice cut context");
    assert_eq!(
        app.status,
        "Toggle SPICE Cut Context: needs a SPICE deck (--spice)"
    );
    with_deck(&mut app);
    let deck = |show_context| SchematicFocus::SpiceDeck { show_context };
    run(&mut app, "spice cut context");
    assert_eq!(app.schematic_focus, deck(true));
    run(&mut app, "spice cut context");
    assert_eq!(app.schematic_focus, deck(false));
    run(&mut app, "isolate");
    assert_eq!(app.schematic_focus, SchematicFocus::Full);
    run(&mut app, "focus spice deck");
    assert_eq!(app.schematic_focus, deck(false));

    run(&mut app, "focus logic cone");
    assert_eq!(app.schematic_focus, SchematicFocus::Full);
    assert_eq!(app.status, "No logic cone to focus: B / F traces one");
    app.selected = Some(instance(app.design.as_ref().unwrap(), "U_OBUF_0"));
    keys(&mut app, "B");
    run(&mut app, "focus logic cone");
    assert_eq!(app.schematic_focus, SchematicFocus::Cone { gate: false });
}

#[test]
fn help_lists_i_between_the_surface_and_the_minimap() {
    let mut app = App::new(synth());
    keys(&mut app, "?");
    let screen = draw(&mut app, 120, 57);
    let y = |what: &str| {
        (screen.lines())
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("{what}\n{screen}"))
    };
    let i = y("Schematic: isolate path / cone / SPICE");
    assert_eq!(y("Cycle surface"), i - 1);
    assert_eq!(y("Toggle minimap"), i + 1);
    assert!(screen.lines().nth(i).unwrap().contains(" i "));
}
