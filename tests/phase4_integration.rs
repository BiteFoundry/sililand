//! Phase 4 end to end: physical layouts opened alone, the layout tools
//! (depth, layer opacity, ruler, fit), the Split view with cross-probing in
//! both directions, and the `layout` / physical `export` CLI.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui_image::picker::Picker;
use sililand::ir::{Design, DesignRef};
use sililand::phys::{
    CrossProbeMap, PdkPreset, PdkStack, PhysNetMeta, PhysicalLayout, load_def, load_gds, load_lef,
};
use sililand::render::{BoxSurface, SurfaceKind, TerminalCaps, create_surface};
use sililand::scene::{Aabb, Camera, LayerId, Point, Primitive};
use sililand::tui::{App, Focus, Modal, Ruler, ViewMode};
use sililand::verilog::{ParseOptions, parse_verilog};

/// Highlight colour of the Box renderer.
const HIGHLIGHT: Color = Color::Rgb(255, 214, 0);

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(rel: &str) -> PathBuf {
    root().join("fixtures").join(rel)
}

fn verilog(rel: &str) -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog").join(rel)],
        ..Default::default()
    })
    .unwrap()
}

fn sample_chip() -> PhysicalLayout {
    load_gds(&fixture("layout/sample_chip.gds"), None, PdkPreset::Sky130).unwrap()
}

fn alu_def(with_lef: bool) -> PhysicalLayout {
    let lef = with_lef.then(|| load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap());
    load_def(
        &fixture("layout/alu_sky130.def"),
        lef.as_ref(),
        PdkPreset::Sky130,
    )
    .unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_p4_{}_{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn layer_id(app: &App, name: &str) -> LayerId {
    let phys = app.layout.phys.as_ref().unwrap();
    phys.layers.iter().find(|l| l.name == name).unwrap().id
}

fn view_center(camera: &Camera, canvas: Rect) -> Point {
    camera
        .viewport_aabb(f64::from(canvas.width), f64::from(canvas.height))
        .center()
}

fn assert_centered(camera: &Camera, canvas: Rect, target: Aabb) {
    let (c, t) = (view_center(camera, canvas), target.center());
    assert!(
        (c.x - t.x).abs() < 1e-6 && (c.y - t.y).abs() < 1e-6,
        "view centre {c:?} != target centre {t:?}"
    );
}

struct Harness {
    app: App,
    term: Terminal<TestBackend>,
}

impl Harness {
    fn new(app: App) -> Self {
        Self {
            app,
            term: Terminal::new(TestBackend::new(240, 70)).unwrap(),
        }
    }

    fn draw(&mut self) -> String {
        let app = &mut self.app;
        self.term.draw(|f| app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        text(buf, buf.area)
    }

    fn press(&mut self, code: KeyCode) -> String {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw()
    }

    fn key(&mut self, c: char) -> String {
        self.press(KeyCode::Char(c))
    }

    fn keys(&mut self, s: &str) -> String {
        for c in s.chars() {
            self.app
                .handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        self.draw()
    }

    fn click(&mut self, column: u16, row: u16) -> String {
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            self.app.handle_mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
        }
        self.draw()
    }

    /// Clicks the screen cell over world point `p` of one pane.
    fn click_world(&mut self, right: bool, p: Point) -> String {
        let (camera, canvas) = if right {
            (self.app.right.camera, self.app.right_canvas())
        } else {
            (self.app.left.camera, self.app.canvas())
        };
        let (sx, sy) = camera.world_to_screen(p);
        assert!(sx >= 0.0 && sy >= 0.0, "{p:?} is on screen");
        self.click(canvas.x + sx as u16, canvas.y + sy as u16)
    }

    /// Box-renderer cells drawn in the highlight style inside `area`.
    fn highlighted(&self, area: Rect) -> usize {
        let buf = self.term.backend().buffer();
        (area.top()..area.bottom())
            .flat_map(|y| (area.left()..area.right()).map(move |x| (x, y)))
            .filter(|&p| buf[p].fg == HIGHLIGHT && buf[p].modifier.contains(Modifier::BOLD))
            .count()
    }

    fn area_text(&self, area: Rect) -> String {
        text(self.term.backend().buffer(), area)
    }
}

fn text(buf: &Buffer, area: Rect) -> String {
    let mut out = String::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn gds_opens_alone_with_depth_opacity_ruler_and_fit() {
    let chip = sample_chip();
    let bounds = chip.bounds;
    let mut h = Harness::new(App::new_layout(chip, None));
    let screen = h.draw();
    assert_eq!(h.app.view_mode(), ViewMode::Layout);
    assert!(h.app.design.is_none());
    assert!(screen.contains("[Layout] top_chip"), "{screen}");
    assert!(screen.contains("Depth: All"));
    assert!(
        screen.contains(" Chip ") && screen.contains("Die       9.620 × 7.620 μm"),
        "{screen}"
    );
    assert!(
        screen.contains("Cells     2") && screen.contains("Layers    5"),
        "{screen}"
    );
    assert!(screen.contains(" Minimap "));
    assert!(screen.contains("[4]■ via"), "{screen}");
    assert!(!h.app.left.scene.items.is_empty());

    // f fits the whole chip, not the cropped viewport.
    let canvas = h.app.canvas();
    let mut fitted = Camera::default();
    fitted.fit_to(bounds, f64::from(canvas.width), f64::from(canvas.height));
    assert_eq!(h.app.left.camera, fitted);
    h.keys("++l");
    assert_ne!(h.app.left.camera, fitted);
    h.key('f');
    assert_eq!(h.app.left.camera, fitted);

    // Inspector of a physical cell.
    let screen = h.key('n');
    assert!(matches!(h.app.selected, Some(DesignRef::PhysicalCell(_))));
    assert!(
        screen.contains("Macro     inv_cell") && screen.contains("Orient"),
        "{screen}"
    );
    h.press(KeyCode::Esc);
    h.key('f');

    // < collapses the inv_cell instances to boxes, > expands them again.
    let poly = layer_id(&h.app, "poly");
    let on_poly = |app: &App| {
        app.left
            .scene
            .items
            .iter()
            .filter(|i| i.layer == poly)
            .count()
    };
    assert!(on_poly(&h.app) > 0);
    let screen = h.key('<');
    assert_eq!(h.app.layout.max_depth, Some(0));
    assert!(screen.contains("Depth: 0"));
    assert_eq!(on_poly(&h.app), 0);
    h.key('<');
    assert_eq!(h.app.layout.max_depth, Some(0));
    let screen = h.key('>');
    assert_eq!(h.app.layout.max_depth, None);
    assert!(screen.contains("Depth: All"));
    assert!(on_poly(&h.app) > 0);

    // Layers focus: j k select, o O change opacity, Space hides; panning keeps it.
    let screen = h.press(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Layers);
    let met1 = layer_id(&h.app, "met1");
    let row = h
        .app
        .layout
        .phys
        .as_ref()
        .unwrap()
        .layers
        .iter()
        .position(|l| l.id == met1)
        .unwrap();
    assert!(screen.contains(" Layers "));
    for _ in 0..row + 1 {
        h.key('j');
    }
    h.key('k');
    assert_eq!(h.app.layout.layer_cursor, row);
    h.key('o');
    let opacity = |app: &App| app.left.scene.layer(met1).unwrap().opacity;
    assert_eq!(opacity(&h.app), 191);
    let camera = h.app.left.camera;
    h.key('l');
    assert_ne!(h.app.left.camera, camera, "l still pans in Layers focus");
    assert_eq!(opacity(&h.app), 191, "opacity survives the re-query");
    let mut seen = Vec::new();
    for c in "oooOO".chars() {
        h.key(c);
        seen.push(opacity(&h.app));
    }
    assert_eq!(seen, [128, 64, 255, 64, 128]);
    assert_eq!(h.app.layout.phys.as_ref().unwrap().layers[row].opacity, 128);
    let screen = h.draw();
    assert!(screen.contains("met1 50%"), "{screen}");
    h.key(' ');
    h.key('h');
    assert!(!h.app.left.scene.layer_visible(met1));
    assert!(!h.app.left.scene.items.iter().any(|i| i.layer == met1));
    h.press(KeyCode::Enter);
    assert!(h.app.left.scene.items.iter().any(|i| i.layer == met1));

    // d: two points at the pane centre, panned right and up in between.
    h.press(KeyCode::BackTab);
    assert_eq!(h.app.focus, Focus::Canvas);
    let screen = h.key('d');
    assert!(h.app.ruler.is_some());
    assert!(screen.contains("Ruler: click point A"), "{screen}");
    h.press(KeyCode::Enter);
    h.keys("llk");
    let screen = h.press(KeyCode::Enter);
    let z = h.app.left.camera.zoom;
    let d = h.app.ruler.unwrap().delta().unwrap();
    assert!((d.x - 8.0 / z).abs() < 1e-9, "{d:?}");
    assert!(
        (d.y - 2.0 / z).abs() < 1e-9,
        "panning up is +Y on the chip: {d:?}"
    );
    let readout = format!(
        "dx {:.3}  dy {:.3}  Manhattan {:.3}  Euclidean {:.3} μm",
        d.x,
        d.y,
        d.x + d.y,
        d.x.hypot(d.y)
    );
    assert!(screen.contains(&readout), "{readout}\n{screen}");
    assert_eq!(h.area_text(h.app.canvas()).matches('◆').count(), 2);
    h.key('d');
    assert!(h.app.ruler.is_none());
}

#[test]
fn def_without_lef_opens_cleanly_without_lef_sizes() {
    let mut def = alu_def(false);
    def.nets.push(PhysNetMeta {
        id: 900,
        net_name: "floating".into(),
        bbox: None,
        pins: Vec::new(),
    });
    let u_alu = def
        .components
        .iter()
        .find(|c| c.inst_name == "u_alu")
        .unwrap();
    assert!(!u_alu.has_lef_size);
    let target = DesignRef::PhysicalCell(u_alu.id);
    let alu_bounds = u_alu.bbox;
    let mut h = Harness::new(App::new_layout(def, None));
    let screen = h.draw();
    assert!(screen.contains("[Layout] alu_top"), "{screen}");
    assert!(
        h.app
            .left
            .scene
            .items
            .iter()
            .any(|i| i.design_ref == Some(target))
    );

    h.app.selected = Some(target);
    let screen = h.draw();
    assert!(
        screen.contains("Cell u_alu") && screen.contains("Macro     alu_core"),
        "{screen}"
    );
    assert!(screen.contains("Size      no LEF size"), "{screen}");
    assert!(screen.contains("Origin    (56.000, 17.000) μm"), "{screen}");

    // RTL keys do nothing without a design; c centres the only pane.
    for c in ['v', 'u'] {
        h.key(c);
    }
    h.press(KeyCode::Enter);
    assert_eq!(h.app.view_mode(), ViewMode::Layout);
    assert!(h.app.modal.is_none());
    h.keys("++HHK");
    h.key('c');
    assert_centered(&h.app.left.camera, h.app.canvas(), alu_bounds);

    // `/` lists the layout's own cells and nets, without an RTL path.
    h.app.selected = None;
    let screen = h.keys("/u_alu");
    assert!(screen.contains("cell   u_alu"), "{screen}");
    h.press(KeyCode::Esc);
    assert!(h.app.modal.is_none() && h.app.selected.is_none());
    // Enter selects the cell and centres the layout on it.
    h.keys("HHHH/u_alu");
    let Some(Modal::Search(search)) = &h.app.modal else {
        panic!("Search is open")
    };
    assert_eq!(search.matches()[0].target, Some(target));
    let screen = h.press(KeyCode::Enter);
    assert_eq!(h.app.selected, Some(target));
    assert_centered(&h.app.left.camera, h.app.canvas(), alu_bounds);
    assert!(screen.contains("Cell u_alu"), "{screen}");
    // An unrouted net has no extent: it is selected and the view stays.
    let camera = h.app.left.camera;
    h.keys("/floating");
    let screen = h.press(KeyCode::Enter);
    assert_eq!(h.app.selected, Some(DesignRef::PhysicalNet(900)));
    assert_eq!(h.app.left.camera, camera);
    assert!(screen.contains("Size      unrouted"), "{screen}");
}

#[test]
fn layer_panel_reaches_layers_past_nine() {
    let mut def = alu_def(false);
    def.layers = PdkStack::from_preset(PdkPreset::Sky130).layers;
    let n = def.layers.len();
    assert!(n > 9);
    let last = def.layers[n - 1].name.clone();
    let mut h = Harness::new(App::new_layout(def, None));
    h.draw();
    h.press(KeyCode::Tab);
    for _ in 0..n + 3 {
        h.key('j');
    }
    assert_eq!(h.app.layout.layer_cursor, n - 1);
    let screen = h.key(' ');
    assert!(!h.app.layout.phys.as_ref().unwrap().layers[n - 1].visible);
    assert!(screen.contains(&format!("   □ {last}")), "{screen}");
    h.key('9');
    assert!(!h.app.layout.phys.as_ref().unwrap().layers[8].visible);
}

fn alu_split() -> (Harness, PhysicalLayout, CrossProbeMap) {
    let phys = alu_def(true);
    let design = verilog("02_alu_hier.v");
    let top = design.primary_top().unwrap();
    let xprobe = CrossProbeMap::build(&design, top, &phys);
    let app = App::layout_with_surface(
        phys.clone(),
        Some((design, xprobe.clone())),
        TerminalCaps::from_env(),
        Box::<BoxSurface>::default(),
    );
    (Harness::new(app), phys, xprobe)
}

#[test]
fn split_view_cross_probes_both_ways_and_centres_off_screen_targets() {
    let (mut h, phys, xprobe) = alu_split();
    let screen = h.draw();
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert!(screen.contains("[Split] alu_top"), "{screen}");
    assert!(screen.contains("Depth: All"));
    let top = h.app.top;
    let module = h.app.module();
    let id = |name: &str| module.instances.iter().find(|i| i.name == name).unwrap().id;
    let (u_alu, u_dec) = (
        DesignRef::Instance(top, id("u_alu")),
        DesignRef::Instance(top, id("u_dec")),
    );
    let alu_result = DesignRef::Net(top, module.find_net("alu_result").unwrap());
    let has = |scene: &sililand::scene::Scene, r: DesignRef| {
        scene.items.iter().any(|i| i.design_ref == Some(r))
    };

    // Schematic left, physical layout right, both drawn.
    assert!(has(&h.app.left.scene, u_alu));
    assert!(has(&h.app.right.scene, u_alu));
    let right_text = h.area_text(h.app.right_canvas());
    assert!(
        right_text.chars().any(|c| !c.is_whitespace()),
        "{right_text}"
    );

    for (target, query) in [(u_alu, "u_alu"), (alu_result, "alu_result")] {
        // Pan the layout so the target is off screen.
        h.press(KeyCode::Tab);
        assert_eq!(h.app.focus, Focus::RightCanvas);
        h.keys(&"L".repeat(25));
        assert!(!has(&h.app.right.scene, target), "{query} is off screen");

        // Select it on the schematic and centre the layout on it with c.
        h.press(KeyCode::BackTab);
        assert_eq!(h.app.focus, Focus::Canvas);
        h.key('/');
        h.keys(query);
        h.press(KeyCode::Enter);
        assert_eq!(h.app.selected, Some(target));
        h.key('c');
        let bounds = phys.bounds_of(target, Some(&xprobe)).unwrap();
        assert_centered(&h.app.right.camera, h.app.right_canvas(), bounds);
        assert!(has(&h.app.right.scene, target));
        assert!(
            h.highlighted(h.app.right_canvas()) > 0,
            "{query} drawn highlighted on the layout"
        );
    }

    // Clicking a cell on the layout highlights its instance in the schematic,
    // and c from the layout centres the schematic on it.
    h.press(KeyCode::Esc);
    assert_eq!(h.app.selected, None);
    h.keys(&"H".repeat(25));
    h.press(KeyCode::Tab);
    h.key('f');
    let dec = phys.bounds_of(u_dec, Some(&xprobe)).unwrap();
    let screen = h.click_world(true, dec.center());
    assert_eq!(h.app.focus, Focus::RightCanvas);
    assert_eq!(h.app.selected, Some(u_dec));
    assert!(screen.contains("Instance u_dec"), "{screen}");
    h.key('c');
    let schematic = h
        .app
        .left
        .scene
        .items
        .iter()
        .filter(|i| i.design_ref == Some(u_dec))
        .map(|i| i.bounds())
        .reduce(Aabb::union)
        .unwrap();
    assert_centered(&h.app.left.camera, h.app.canvas(), schematic);
    h.draw();
    assert!(
        h.highlighted(h.app.canvas()) > 0,
        "u_dec highlighted in the schematic"
    );
    assert!(h.highlighted(h.app.right_canvas()) > 0);

    // d measures on the right pane; its clicks leave the selection alone.
    h.key('d');
    assert!(h.app.ruler.unwrap().right);
    let rc = h.app.right_canvas();
    h.click(rc.x + 10, rc.y + 20);
    let screen = h.click(rc.x + 30, rc.y + 12);
    let z = h.app.right.camera.zoom;
    let d = h.app.ruler.unwrap().delta().unwrap();
    assert!((d.x - 20.0 / z).abs() < 1e-9, "{d:?}");
    assert!(
        (d.y - 8.0 / z).abs() < 1e-9,
        "up on screen is +Y on the chip: {d:?}"
    );
    assert!(
        screen.contains("Euclidean") && screen.contains("μm"),
        "{screen}"
    );
    assert_eq!(h.app.selected, Some(u_dec));
    h.press(KeyCode::Esc);
    assert!(h.app.ruler.is_none());
    assert_eq!(h.app.selected, Some(u_dec));

    // e on the layout pane saves the whole layout.
    let dir = tmp("split_export");
    h.app.export_dir = dir.clone();
    let screen = h.key('e');
    let saved = dir.join("alu_top.svg");
    assert!(
        screen.contains(&format!("Saved {}", saved.display())),
        "{screen}"
    );
    let svg = fs::read_to_string(&saved).unwrap();
    assert!(svg.contains(r#"id="layer-met1""#) && svg.contains(">u_alu<"));

    // v: Split -> Layout -> Schematic -> Split.
    let mut modes = Vec::new();
    for _ in 0..3 {
        h.key('v');
        modes.push(h.app.view_mode());
    }
    assert_eq!(
        modes,
        [ViewMode::Layout, ViewMode::Schematic, ViewMode::Split]
    );
    assert_eq!(h.app.selected, Some(u_dec));
}

#[test]
fn rtl_split_shows_schematic_beside_live_pnr() {
    let mut h = Harness::new(App::new(verilog("02_alu_hier.v")));
    h.draw();
    h.key('v');
    let screen = h.key('v');
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert!(
        screen.contains("[Split] alu_top") && screen.contains(" P&R HUD "),
        "{screen}"
    );
    assert!(
        h.app
            .left
            .scene
            .items
            .iter()
            .any(|i| i.layer == LayerId::BLOCKS)
    );
    assert!(
        h.app
            .right
            .scene
            .items
            .iter()
            .any(|i| i.layer == LayerId::STD_CELLS)
    );
    let drawn = |s: String| s.chars().filter(|c| !c.is_whitespace()).count();
    assert!(drawn(h.area_text(h.app.canvas())) > 0);
    assert!(drawn(h.area_text(h.app.right_canvas())) > 0);

    // Playback keeps running in the right pane.
    h.app.wait_pnr();
    h.key('r');
    assert!(h.app.needs_tick());
    let first = h.app.right.scene.clone();
    h.app.tick();
    assert_eq!(h.app.pnr_cursor(), Some(1));
    assert_ne!(h.app.right.scene, first);
    h.key(' ');
    assert!(!h.app.pnr().unwrap().playing);

    // c centres the P&R pane on the schematic selection, and back.
    h.key('n');
    let sel = h.app.selected.unwrap();
    let cell = |scene: &sililand::scene::Scene| {
        scene
            .items
            .iter()
            .filter(|i| i.design_ref == Some(sel))
            .map(|i| i.bounds())
            .reduce(Aabb::union)
            .unwrap()
    };
    h.press(KeyCode::Tab);
    h.keys(&"L".repeat(15));
    h.press(KeyCode::BackTab);
    h.key('c');
    assert_centered(
        &h.app.right.camera,
        h.app.right_canvas(),
        cell(&h.app.right.scene),
    );
    h.keys(&"H".repeat(15));
    h.press(KeyCode::Tab);
    h.key('c');
    assert_centered(&h.app.left.camera, h.app.canvas(), cell(&h.app.left.scene));

    // The ruler works on the P&R pane too, in grid units.
    let screen = h.key('d');
    assert!(h.app.ruler.unwrap().right);
    h.press(KeyCode::Enter);
    h.key('l');
    let screen2 = h.press(KeyCode::Enter);
    assert!(screen.contains("Ruler: click point A"));
    assert!(
        screen2.contains("Euclidean") && screen2.contains("units"),
        "{screen2}"
    );
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .output()
        .unwrap()
}

/// Width and height of the first `<rect` after `marker`.
fn first_rect_size(svg: &str, marker: &str) -> (f64, f64) {
    let rect = svg
        .split(marker)
        .nth(1)
        .unwrap()
        .split("<rect")
        .nth(1)
        .unwrap();
    let attr = |name: &str| -> f64 {
        let v = rect.split(&format!(" {name}=\"")).nth(1).unwrap();
        v[..v.find('"').unwrap()].parse().unwrap()
    };
    (attr("width"), attr("height"))
}

#[test]
fn cli_layout_help_and_physical_export() {
    let out = sililand(&["layout", "--help"]);
    assert!(out.status.success());
    let help = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--lef",
        "--rtl",
        "--rtl-top",
        "--top",
        "--pdk",
        "--surface",
        "--yosys",
        "sg13g2",
    ] {
        assert!(help.contains(flag), "{flag}: {help}");
    }

    let dir = tmp("cli");
    let chip_svg = dir.join("chip.svg");
    let out = sililand(&[
        "export",
        "fixtures/layout/sample_chip.gds",
        "--layers",
        "met1,via",
        "-o",
        chip_svg.to_str().unwrap(),
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.starts_with("Exported top_chip to "), "{stdout}");
    let svg = fs::read_to_string(&chip_svg).unwrap();
    assert!(svg.contains(r#"id="layer-met1""#) && svg.contains(r#"id="layer-via""#));
    assert!(!svg.contains(r#"id="layer-poly""#) && !svg.contains(r#"id="layer-diff""#));
    // All seven 0.15 μm vias (one SREF, a 3x2 AREF) survive, drawn square.
    let vias = svg
        .split(r#"id="layer-via""#)
        .nth(1)
        .unwrap()
        .split("</g>")
        .next()
        .unwrap();
    assert_eq!(vias.matches("<rect").count(), 7);
    let (w, h) = first_rect_size(&svg, r#"id="layer-via""#);
    assert!(w > 0.0 && (w - h).abs() < 1e-9, "{w} x {h}");

    let bogus_svg = dir.join("bogus.svg");
    let out = sililand(&[
        "export",
        "fixtures/layout/sample_chip.gds",
        "--layers",
        "bogus",
        "-o",
        bogus_svg.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("bogus") && err.contains("available layers"),
        "{err}"
    );
    assert!(err.contains("met1") && err.contains("via"), "{err}");
    assert!(!bogus_svg.exists());

    let alu_svg = dir.join("alu.svg");
    let out = sililand(&[
        "export",
        "fixtures/layout/alu_sky130.def",
        "--lef",
        "fixtures/layout/alu_sky130.lef",
        "-o",
        alu_svg.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let svg = fs::read_to_string(&alu_svg).unwrap();
    assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
    assert!(svg.contains(">u_alu<") && svg.contains(r#"id="layer-met1""#));
    // The 80 x 50 μm die keeps its aspect ratio.
    let (w, h) = first_rect_size(&svg, r#"id="layer-prboundary""#);
    assert!((w / h - 80.0 / 50.0).abs() < 1e-9, "{w} x {h}");
}

/// A point of the layout pane whose screen cell a click resolves to `target`.
fn layout_point(app: &App, target: DesignRef) -> Point {
    let (camera, canvas) = (app.right.camera, app.right_canvas());
    let (w, h) = (f64::from(canvas.width), f64::from(canvas.height));
    app.right
        .scene
        .items
        .iter()
        .filter(|i| i.design_ref == Some(target))
        .flat_map(|i| match &i.primitive {
            Primitive::Polyline { points, .. } => points
                .windows(2)
                .map(|s| Point::new((s[0].x + s[1].x) / 2.0, (s[0].y + s[1].y) / 2.0))
                .collect(),
            _ => vec![i.bounds().center()],
        })
        .find(|&p| {
            let (sx, sy) = camera.world_to_screen(p);
            let cell = camera.screen_to_world(sx.floor() + 0.5, sy.floor() + 0.5);
            (0.0..w).contains(&sx)
                && (0.0..h).contains(&sy)
                && app.right.scene.hit_test(cell, 0.75 / camera.zoom) == Some(target)
        })
        .unwrap_or_else(|| panic!("{target:?} can be clicked on the layout"))
}

#[test]
fn split_layout_picks_in_the_top_show_under_a_submodule() {
    let (mut h, phys, xprobe) = alu_split();
    h.draw();
    let top = h.app.top;
    let design = h.app.design.clone().unwrap();
    let module = design.module(top);
    let inst = |name: &str| {
        let id = module.instances.iter().find(|i| i.name == name).unwrap().id;
        DesignRef::Instance(top, id)
    };
    let net = |name: &str| DesignRef::Net(top, module.find_net(name).unwrap());

    // Into u_alu, whose alu_core has fewer instances, nets and ports.
    h.key('/');
    h.keys("u_alu");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.selected, Some(inst("u_alu")));
    h.press(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "alu_top > u_alu");
    assert_ne!(h.app.module_id(), top);

    // u_dec of the top, clicked on the layout: shown, and Enter stays here.
    let dec = phys.bounds_of(inst("u_dec"), Some(&xprobe)).unwrap();
    let screen = h.click_world(true, dec.center());
    assert_eq!(h.app.selected, Some(inst("u_dec")));
    assert!(
        screen.contains("Instance u_dec") && screen.contains("Module    decoder (UserModule)"),
        "{screen}"
    );
    h.press(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "alu_top > u_alu");

    // alu_result[0] selects the top's bus, with its endpoints there.
    let alu_result = net("alu_result");
    let screen = h.click_world(true, layout_point(&h.app, alu_result));
    assert_eq!(h.app.selected, Some(alu_result));
    for line in [
        "Net alu_result",
        "Endpoints (3)",
        "u_rf.wdata",
        "u_alu.y",
        "assign result_out = alu_result",
    ] {
        assert!(screen.contains(line), "{line}\n{screen}");
    }

    // clk has net id 0, as op does in alu_core.
    let clk = net("clk");
    let screen = h.click_world(true, layout_point(&h.app, clk));
    assert_eq!(h.app.selected, Some(clk));
    assert!(
        screen.contains("Net clk") && screen.contains("u_rf.clk"),
        "{screen}"
    );
    assert!(!screen.contains("Net op"), "{screen}");

    // A port of the top, as a schematic pin of the top selects it.
    h.app.selected = Some(DesignRef::Port(
        top,
        module.find_port("result_out").unwrap(),
    ));
    let screen = h.draw();
    assert!(
        screen.contains("Port result_out") && screen.contains("Dir       Output"),
        "{screen}"
    );
    h.press(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "alu_top > u_alu");
}

#[test]
fn reload_in_split_resolves_layout_clicks_to_the_new_ids() {
    let (mut h, phys, xprobe) = alu_split();
    h.draw();
    let top = h.app.top;
    let id_in = |design: &Design, name: &str| {
        let m = design.module(design.primary_top().unwrap());
        m.instances.iter().find(|i| i.name == name).unwrap().id
    };
    let old_dec = id_in(h.app.design.as_ref().unwrap(), "u_dec");
    let dec = phys
        .bounds_of(DesignRef::Instance(top, old_dec), Some(&xprobe))
        .unwrap();

    // The same alu_top with u_dec moved from the first instance to the last.
    let src = fs::read_to_string(fixture("verilog/02_alu_hier.v")).unwrap();
    let (head, rest) = src.split_once("    // Positional connection test").unwrap();
    let (u_dec, rest) = rest.split_once("    // Named connection").unwrap();
    let (others, tail) = rest.split_once("    assign result_out").unwrap();
    let path = tmp("reload_order").join("02_alu_hier.v");
    fs::write(
        &path,
        format!(
            "{head}    // Named connection{others}    // Positional connection test{u_dec}    assign result_out{tail}"
        ),
    )
    .unwrap();
    let design = parse_verilog(&ParseOptions {
        paths: vec![path],
        ..Default::default()
    })
    .unwrap();
    let new_dec = id_in(&design, "u_dec");
    assert_ne!(new_dec, old_dec);

    let camera = h.app.right.camera;
    h.app.reload(Ok(design));
    let screen = h.draw();
    assert!(screen.contains("Reloaded"), "{screen}");
    assert_eq!(h.app.right.camera, camera);
    let screen = h.click_world(true, dec.center());
    assert_eq!(
        h.app.selected,
        Some(DesignRef::Instance(h.app.top, new_dec))
    );
    assert!(screen.contains("Instance u_dec"), "{screen}");
}

/// Canvas cells drawn with a ruler mark.
fn ruler_cells(buf: &Buffer, area: Rect) -> Vec<(u16, u16)> {
    (area.top()..area.bottom())
        .flat_map(|y| (area.left()..area.right()).map(move |x| (x, y)))
        .filter(|&p| matches!(buf[p].symbol(), "·" | "◆"))
        .collect()
}

#[test]
fn ruler_steps_only_through_the_screen_at_high_zoom() {
    let chip = sample_chip();
    let bounds = chip.bounds;
    let mut h = Harness::new(App::new_layout(chip, None));
    h.draw();
    let canvas = h.app.canvas();
    let (w, h_) = (f64::from(canvas.width), f64::from(canvas.height));
    let corners = (
        Point::new(bounds.min_x, bounds.min_y),
        Point::new(bounds.max_x, bounds.max_y),
    );
    // The zoom limit through keys, then far past it.
    for _ in 0..60 {
        h.app
            .handle_key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE));
    }
    assert_eq!(h.app.left.camera.zoom, 1e3);
    for (zoom, a) in [(1e3, None), (1e8, Some(corners.0))] {
        let c = bounds.center();
        h.app.left.camera = Camera {
            offset_x: c.x - w / 2.0 / zoom,
            offset_y: c.y - h_ / 2.0 / zoom,
            zoom,
        };
        // From the centre, or from a corner far off screen, to a far corner.
        let a = a.unwrap_or(c);
        h.app.ruler = Some(Ruler {
            right: false,
            a: Some(a),
            b: Some(corners.1),
        });
        let screen = h.draw();
        let buf = h.term.backend().buffer();
        let marks = ruler_cells(buf, canvas);
        let ends = marks.iter().filter(|&&p| buf[p].symbol() == "◆").count();
        assert_eq!(ends, usize::from(a == c), "zoom {zoom}: only real ends");
        // The dotted part reaches the right or bottom edge of the pane.
        assert!(
            marks
                .iter()
                .any(|&(x, y)| x == canvas.right() - 1 || y == canvas.bottom() - 1),
            "zoom {zoom}"
        );
        assert!(marks.len() <= usize::from(canvas.width + canvas.height));
        let d = h.app.ruler.unwrap().delta().unwrap();
        let readout = format!("dx {:.3}  dy {:.3}", d.x, d.y);
        assert!(screen.contains(&readout), "{readout}\n{screen}");
    }
    let d = h.app.ruler.unwrap().delta().unwrap();
    assert!((d.x - bounds.width()).abs() < 1e-9 && (d.y + bounds.height()).abs() < 1e-9);
}

#[test]
fn ruler_on_graphics_panes_reaches_the_terminal_and_leaves_no_marks() {
    let caps = TerminalCaps {
        in_tmux: false,
        kitty: true,
        sixel: true,
        picker: Some(Picker::halfblocks()),
    };
    for kind in [SurfaceKind::Kitty, SurfaceKind::Sixel] {
        let surface = create_surface(kind, &caps).unwrap();
        let mut app = App::layout_with_surface(sample_chip(), None, caps.clone(), surface);
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut frame = |app: &mut App| term.draw(|f| app.render(f)).unwrap().buffer.clone();
        let plain = frame(&mut app);
        let canvas = app.canvas();
        let origin = (canvas.x, canvas.y);
        let image = |buf: &Buffer| match kind {
            SurfaceKind::Kitty => buf[origin].symbol().contains('\u{10EEEE}'),
            _ => buf[origin].symbol().contains("\x1bP"),
        };
        assert!(image(&plain), "{kind:?}");
        let sent = |prev: &Buffer, next: &Buffer| -> Vec<(u16, u16)> {
            prev.diff(next)
                .into_iter()
                .map(|(x, y, _)| (x, y))
                .collect()
        };
        // Marks left by `old` and gone in `next` are drawn over again: by
        // Kitty's placeholders in those cells, by Sixel's image from its first cell.
        let erased = |prev: &Buffer, next: &Buffer, old: &[(u16, u16)]| {
            let out = sent(prev, next);
            let gone: Vec<_> = old
                .iter()
                .filter(|p| !ruler_cells(next, canvas).contains(p))
                .collect();
            assert!(!gone.is_empty(), "{kind:?}");
            match kind {
                SurfaceKind::Kitty => gone
                    .iter()
                    .all(|&&p| out.contains(&p) && next[p].symbol().starts_with('\u{10EEEE}')),
                _ => out.contains(&origin) && image(next),
            }
        };

        // From the pane's first cell across it: every mark is sent, also
        // again in the next, unchanged frame; the first cell keeps the image.
        let point = |app: &App, sx: f64, sy: f64| app.left.camera.screen_to_world(sx, sy);
        let w = f64::from(canvas.width);
        let a = point(&app, 0.5, 0.5);
        app.ruler = Some(Ruler {
            right: false,
            a: Some(a),
            b: Some(point(&app, w - 0.5, 10.5)),
        });
        let ruled = frame(&mut app);
        let marks = ruler_cells(&ruled, canvas);
        assert!(marks.len() > 10, "{kind:?}");
        assert!(!marks.contains(&origin) && image(&ruled), "{kind:?}");
        assert!(marks.iter().all(|p| sent(&plain, &ruled).contains(p)));
        let again = frame(&mut app);
        assert_eq!(ruler_cells(&again, canvas), marks);
        assert!(marks.iter().all(|p| sent(&ruled, &again).contains(p)));

        // Moved, then cleared: nothing of the earlier marks stays.
        app.ruler = Some(Ruler {
            right: false,
            a: Some(a),
            b: Some(point(&app, w - 0.5, 20.5)),
        });
        let moved = frame(&mut app);
        assert!(erased(&again, &moved, &marks), "{kind:?} moved");
        let moved_marks = ruler_cells(&moved, canvas);
        app.ruler = None;
        let cleared = frame(&mut app);
        assert!(ruler_cells(&cleared, canvas).is_empty());
        assert!(erased(&moved, &cleared, &moved_marks), "{kind:?} cleared");
        // Kitty sent its image once, in the first frame.
        if kind == SurfaceKind::Kitty {
            assert!(plain[origin].symbol().contains("\x1b_G"));
            for buf in [&ruled, &again, &moved, &cleared] {
                assert!(!buf[origin].symbol().contains("\x1b_G"));
            }
        }
    }
}

#[test]
fn split_layers_take_at_most_half_the_side_column() {
    let mut phys = alu_def(true);
    phys.layers = PdkStack::from_preset(PdkPreset::Sky130).layers;
    let design = verilog("02_alu_hier.v");
    let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
    let mut h = Harness::new(App::layout_with_surface(
        phys,
        Some((design, xprobe)),
        TerminalCaps::from_env(),
        Box::<BoxSurface>::default(),
    ));
    h.term = Terminal::new(TestBackend::new(240, 20)).unwrap();
    // The layout pane's many layers.
    h.press(KeyCode::Tab);
    let side = h.area_text(Rect::new(0, 1, 28, 18));
    let rows: Vec<&str> = side.lines().collect();
    let layers = rows.iter().position(|r| r.contains("Layers")).unwrap();
    assert_eq!(layers, 9, "{side}");
    for inst in ["u_dec", "u_rf", "u_alu"] {
        assert!(side.contains(inst), "{side}");
    }
}

#[test]
fn split_search_lists_rtl_first_then_layout_items_without_rtl() {
    let (mut h, phys, _) = alu_split();
    h.draw();
    // u_alu is one RTL instance, so its placed cell is not listed again.
    let screen = h.keys("/u_alu");
    let Some(Modal::Search(search)) = &h.app.modal else {
        panic!("Search is open\n{screen}")
    };
    let kinds: Vec<&str> = search.matches().iter().map(|hit| hit.kind).collect();
    assert_eq!(kinds, ["inst"], "{screen}");
    h.press(KeyCode::Esc);
    // The power net has no RTL net: Enter selects it and centres the layout.
    let vdd = phys.nets.iter().find(|n| n.net_name == "VDD").unwrap();
    let screen = h.keys("/VDD");
    let Some(Modal::Search(search)) = &h.app.modal else {
        panic!("Search is open\n{screen}")
    };
    let hit = search.matches()[0];
    assert!(hit.physical() && hit.target == Some(DesignRef::PhysicalNet(vdd.id)));
    h.press(KeyCode::Enter);
    assert_eq!(h.app.selected, Some(DesignRef::PhysicalNet(vdd.id)));
    assert_centered(&h.app.right.camera, h.app.right_canvas(), vdd.bbox.unwrap());
}

#[test]
fn sixel_ruler_with_modal_close_restores_once_and_handles_half_integer_moves() {
    let caps = TerminalCaps {
        in_tmux: false,
        kitty: false,
        sixel: true,
        picker: Some(Picker::halfblocks()),
    };
    let surface = create_surface(SurfaceKind::Sixel, &caps).unwrap();
    let mut app = App::layout_with_surface(sample_chip(), None, caps, surface);
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut frame = |app: &mut App| term.draw(|f| app.render(f)).unwrap().buffer.clone();

    let _plain = frame(&mut app);
    let canvas = app.canvas();
    let origin = (canvas.x, canvas.y);
    let point = |app: &App, sx: f64, sy: f64| app.left.camera.screen_to_world(sx, sy);

    // Fix a ruler on exact half-integer coordinates (where an old hash could have 0 low bits).
    let a = point(&app, 4.5, 4.5);
    let b1 = point(&app, 12.5, 8.5);
    app.ruler = Some(Ruler {
        right: false,
        a: Some(a),
        b: Some(b1),
    });
    let ruled = frame(&mut app);
    assert!(!ruler_cells(&ruled, canvas).is_empty());

    // 1. Open `LabPicker` (74×15 centered at y=12..27, leaving `origin` uncovered),
    //    then close it while ruler stays fixed (`d -> Enter -> M -> Esc`).
    app.modal = Some(Modal::LabPicker { cursor: 0 });
    let with_picker = frame(&mut app);
    assert!(
        !ruled
            .diff(&with_picker)
            .iter()
            .any(|&(x, y, _)| (x, y) == origin),
        "opening LabPicker over fixed ruler must not resend Sixel"
    );

    app.modal = None;
    let closed = frame(&mut app);
    let restore = with_picker.diff(&closed);
    assert!(
        restore.iter().any(|&(x, y, cell)| (x, y) == origin
            && cell.symbol().contains("\x1bP")
            && cell.symbol().contains(&format!("\x1b[{}X", canvas.width))),
        "closing LabPicker with active ruler must resend Sixel with ECH once"
    );

    // Next stationary frame with the same ruler must NOT resend Sixel origin.
    let idle = frame(&mut app);
    assert!(
        !closed.diff(&idle).iter().any(|&(x, y, _)| (x, y) == origin),
        "idle frame after modal close must not resend Sixel"
    );

    // 2. Open `Help` (which covers `origin` at 120×40), then close it: restores once.
    app.modal = Some(Modal::Help);
    let with_help = frame(&mut app);
    assert!(!with_help[origin].symbol().contains("\x1bP"));
    app.modal = None;
    let after_help = frame(&mut app);
    assert!(
        with_help
            .diff(&after_help)
            .iter()
            .any(|&(x, y, cell)| (x, y) == origin
                && cell.symbol().contains("\x1bP")
                && cell.symbol().contains(&format!("\x1b[{}X", canvas.width))),
        "closing Help over active ruler must restore Sixel with ECH once"
    );
    let idle = frame(&mut app);
    assert!(
        !after_help
            .diff(&idle)
            .iter()
            .any(|&(x, y, _)| (x, y) == origin)
    );

    // Moving ruler to another exact half-integer endpoint refreshes Sixel with ECH once.
    app.ruler = Some(Ruler {
        right: false,
        a: Some(a),
        b: Some(point(&app, 16.5, 12.5)),
    });
    let moved = frame(&mut app);
    assert!(
        idle.diff(&moved)
            .iter()
            .any(|&(x, y, cell)| (x, y) == origin
                && cell.symbol().contains(&format!("\x1b[{}X", canvas.width))),
        "half-integer ruler move must refresh Sixel with ECH"
    );
}
