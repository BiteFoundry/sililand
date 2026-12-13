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
use sililand::ir::{Design, DesignRef};
use sililand::phys::{
    CrossProbeMap, PdkPreset, PdkStack, PhysicalLayout, load_def, load_gds, load_lef,
};
use sililand::render::{BoxSurface, TerminalCaps};
use sililand::scene::{Aabb, Camera, LayerId, Point};
use sililand::tui::{App, Focus, ViewMode};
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
    let phys = app.phys.as_ref().unwrap();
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
            (self.app.right_camera, self.app.right_canvas())
        } else {
            (self.app.camera, self.app.canvas())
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
    assert!(!h.app.scene.items.is_empty());

    // f fits the whole chip, not the cropped viewport.
    let canvas = h.app.canvas();
    let mut fitted = Camera::default();
    fitted.fit_to(bounds, f64::from(canvas.width), f64::from(canvas.height));
    assert_eq!(h.app.camera, fitted);
    h.keys("++l");
    assert_ne!(h.app.camera, fitted);
    h.key('f');
    assert_eq!(h.app.camera, fitted);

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
    let on_poly = |app: &App| app.scene.items.iter().filter(|i| i.layer == poly).count();
    assert!(on_poly(&h.app) > 0);
    let screen = h.key('<');
    assert_eq!(h.app.max_depth, Some(0));
    assert!(screen.contains("Depth: 0"));
    assert_eq!(on_poly(&h.app), 0);
    h.key('<');
    assert_eq!(h.app.max_depth, Some(0));
    let screen = h.key('>');
    assert_eq!(h.app.max_depth, None);
    assert!(screen.contains("Depth: All"));
    assert!(on_poly(&h.app) > 0);

    // Layers focus: j k select, o O change opacity, Space hides; panning keeps it.
    let screen = h.press(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Layers);
    let met1 = layer_id(&h.app, "met1");
    let row = h
        .app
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
    assert_eq!(h.app.layer_cursor, row);
    h.key('o');
    let opacity = |app: &App| app.scene.layer(met1).unwrap().opacity;
    assert_eq!(opacity(&h.app), 191);
    let camera = h.app.camera;
    h.key('l');
    assert_ne!(h.app.camera, camera, "l still pans in Layers focus");
    assert_eq!(opacity(&h.app), 191, "opacity survives the re-query");
    let mut seen = Vec::new();
    for c in "oooOO".chars() {
        h.key(c);
        seen.push(opacity(&h.app));
    }
    assert_eq!(seen, [128, 64, 255, 64, 128]);
    assert_eq!(h.app.phys.as_ref().unwrap().layers[row].opacity, 128);
    let screen = h.draw();
    assert!(screen.contains("met1 50%"), "{screen}");
    h.key(' ');
    h.key('h');
    assert!(!h.app.scene.layer_visible(met1));
    assert!(!h.app.scene.items.iter().any(|i| i.layer == met1));
    h.press(KeyCode::Enter);
    assert!(h.app.scene.items.iter().any(|i| i.layer == met1));

    // d: two points at the pane centre, panned right and up in between.
    h.press(KeyCode::BackTab);
    assert_eq!(h.app.focus, Focus::Canvas);
    let screen = h.key('d');
    assert!(h.app.ruler.is_some());
    assert!(screen.contains("Ruler: click point A"), "{screen}");
    h.press(KeyCode::Enter);
    h.keys("llk");
    let screen = h.press(KeyCode::Enter);
    let z = h.app.camera.zoom;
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
    let def = alu_def(false);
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
    for c in ['v', '/', 'u'] {
        h.key(c);
    }
    h.press(KeyCode::Enter);
    assert_eq!(h.app.view_mode(), ViewMode::Layout);
    assert!(h.app.modal.is_none());
    h.keys("++HHK");
    h.key('c');
    assert_centered(&h.app.camera, h.app.canvas(), alu_bounds);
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
    assert_eq!(h.app.layer_cursor, n - 1);
    let screen = h.key(' ');
    assert!(!h.app.phys.as_ref().unwrap().layers[n - 1].visible);
    assert!(screen.contains(&format!("   □ {last}")), "{screen}");
    h.key('9');
    assert!(!h.app.phys.as_ref().unwrap().layers[8].visible);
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
        Box::new(BoxSurface),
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
    assert!(has(&h.app.scene, u_alu));
    assert!(has(&h.app.right_scene, u_alu));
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
        assert!(!has(&h.app.right_scene, target), "{query} is off screen");

        // Select it on the schematic and centre the layout on it with c.
        h.press(KeyCode::BackTab);
        assert_eq!(h.app.focus, Focus::Canvas);
        h.key('/');
        h.keys(query);
        h.press(KeyCode::Enter);
        assert_eq!(h.app.selected, Some(target));
        h.key('c');
        let bounds = phys.bounds_of(target, Some(&xprobe)).unwrap();
        assert_centered(&h.app.right_camera, h.app.right_canvas(), bounds);
        assert!(has(&h.app.right_scene, target));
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
        .scene
        .items
        .iter()
        .filter(|i| i.design_ref == Some(u_dec))
        .map(|i| i.bounds())
        .reduce(Aabb::union)
        .unwrap();
    assert_centered(&h.app.camera, h.app.canvas(), schematic);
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
    let z = h.app.right_camera.zoom;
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
    assert!(h.app.scene.items.iter().any(|i| i.layer == LayerId::BLOCKS));
    assert!(
        h.app
            .right_scene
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
    let first = h.app.right_scene.clone();
    h.app.tick();
    assert_eq!(h.app.pnr_cursor(), Some(1));
    assert_ne!(h.app.right_scene, first);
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
        &h.app.right_camera,
        h.app.right_canvas(),
        cell(&h.app.right_scene),
    );
    h.keys(&"H".repeat(15));
    h.press(KeyCode::Tab);
    h.key('c');
    assert_centered(&h.app.camera, h.app.canvas(), cell(&h.app.scene));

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
