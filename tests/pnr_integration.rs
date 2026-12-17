use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::{Design, DesignRef, ModuleId};
use sililand::pnr::{self, Floorplan, PnrConfig, PnrFrame, PnrNetlist, PnrStage, RoutingResult};
use sililand::render::{
    BoxSurface, FrameContext, HalfBlockSurface, RenderSurface, SurfaceArg, SurfaceKind,
    TerminalCaps, TerminalEnv, resolve_surface,
};
use sililand::scene::{Camera, LayerId, Primitive, Scene};
use sililand::tui::{App, ViewMode, resolve_pnr_surface, resolve_pnr_surface_with_env};
use sililand::verilog::{ParseOptions, parse_verilog};
use sililand::yosys::parse_yosys_json;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn verilog(rel: &str) -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![root().join("fixtures/verilog").join(rel)],
        ..Default::default()
    })
    .unwrap()
}

fn alu_gates() -> Design {
    parse_yosys_json(&root().join("fixtures/yosys/01_alu_gates.json"), None).unwrap()
}

fn module(design: &Design, name: &str) -> ModuleId {
    design.find_module(name).unwrap()
}

fn run(design: &Design, top: ModuleId, seed: u64) -> (PnrNetlist, Floorplan, PnrFrame) {
    pnr::run_pnr(
        design,
        top,
        PnrConfig {
            seed,
            ..Default::default()
        },
    )
}

fn routing(frame: &PnrFrame) -> &RoutingResult {
    frame.routing.as_ref().unwrap()
}

/// Every check the demos must pass: all nets routed, legal placement inside
/// the core, HPWL not worse than the first placement, orthogonal metal and no
/// grid point shared by two nets on one layer.
fn assert_clean_pnr(design: &Design, top: ModuleId) {
    let cfg = PnrConfig::default();
    let (nl, fp) = pnr::prepare(design, top, cfg);
    let mut frames = Vec::new();
    let done = pnr::run_steps(&nl, &fp, cfg, |f| frames.push(f));
    assert_eq!(done.stage, PnrStage::Done);
    assert_eq!(frames.last(), Some(&done));
    let r = routing(&done);
    assert!(r.total_nets > 0);
    assert_eq!(r.routed_nets, r.total_nets, "{}", nl.module_name);
    assert!(done.placement.hpwl <= frames[0].placement.hpwl);

    let rects: Vec<(i32, i32, i32, i32)> = nl
        .cells
        .iter()
        .zip(&done.placement.cell_pos)
        .map(|(c, &(x, y))| (x, y, x + c.width, y + c.height))
        .collect();
    for (i, a) in rects.iter().enumerate() {
        assert!(
            a.0 >= fp.core_x && a.1 >= fp.core_y,
            "cell {i} outside core"
        );
        assert!(a.2 <= fp.core_x + fp.core_w && a.3 <= fp.core_y + fp.core_h);
        for b in &rects[i + 1..] {
            let overlap = a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3;
            assert!(!overlap, "cells overlap: {a:?} {b:?}");
        }
    }

    let mut owner: HashMap<(i32, i32, u8), usize> = HashMap::new();
    for s in &r.segments {
        assert!(s.x0 == s.x1 || s.y0 == s.y1, "diagonal segment {s:?}");
        for x in s.x0.min(s.x1)..=s.x0.max(s.x1) {
            for y in s.y0.min(s.y1)..=s.y0.max(s.y1) {
                let prev = *owner.entry((x, y, s.layer)).or_insert(s.net);
                assert_eq!(prev, s.net, "nets share ({x}, {y}) on layer {}", s.layer);
            }
        }
    }

    let (_, _, again) = run(design, top, cfg.seed);
    assert_eq!(again, done, "same seed must give the same result");
}

#[test]
fn alu_hier_routes_every_net_legally_and_deterministically() {
    let design = verilog("02_alu_hier.v");
    assert_clean_pnr(&design, design.primary_top().unwrap());
}

#[test]
fn alu_gates_routes_every_net_legally_and_deterministically() {
    let design = alu_gates();
    assert_clean_pnr(&design, design.primary_top().unwrap());
}

#[test]
fn cancelled_runs_stop_without_done() {
    let design = alu_gates();
    let cfg = PnrConfig::default();
    let (nl, fp) = pnr::prepare(&design, design.primary_top().unwrap(), cfg);
    // Cancelled as the first frame of `stage` arrives: no frame follows it.
    for stage in [PnrStage::Floorplan, PnrStage::Routing] {
        let cancel = AtomicBool::new(false);
        let mut stages = Vec::new();
        let done = pnr::run_steps_cancelable(&nl, &fp, cfg, &cancel, |f| {
            stages.push(f.stage);
            cancel.store(f.stage == stage, Ordering::Relaxed);
        });
        assert_eq!(done, None);
        assert_eq!(
            stages.iter().position(|&s| s == stage),
            Some(stages.len() - 1)
        );
    }
    let never = AtomicBool::new(false);
    let full = pnr::run_steps_cancelable(&nl, &fp, cfg, &never, |_| {});
    assert_eq!(full, Some(pnr::run_steps(&nl, &fp, cfg, |_| {})));
}

fn render_on(surface: &mut dyn RenderSurface, scene: &Scene) -> Buffer {
    let area = Rect::new(0, 0, 160, 60);
    let mut camera = Camera::default();
    camera.fit_to(scene.bounds, 160.0, 60.0);
    let mut buf = Buffer::empty(area);
    surface.render(
        scene,
        &camera,
        None,
        area,
        &mut buf,
        FrameContext::default(),
    );
    buf
}

#[test]
fn edge_modules_complete_and_render_everywhere() {
    let rv = verilog("04_rv32i_mini");
    let counter = verilog("01_counter.v");
    let cases = [
        (&rv, module(&rv, "rv32i_top")),
        (&rv, module(&rv, "cpu_core")),
        (&rv, module(&rv, "pc_reg")),
        (&counter, counter.primary_top().unwrap()),
    ];
    for (design, top) in cases {
        let (nl, fp, done) = run(design, top, 42);
        assert_eq!(done.stage, PnrStage::Done);
        let scene = pnr::frame_to_scene(&nl, &fp, &done);
        assert_eq!(scene.module_id, top);
        assert!(!scene.items.is_empty());
        for buf in [
            render_on(&mut HalfBlockSurface::default(), &scene),
            render_on(&mut BoxSurface::default(), &scene),
        ] {
            assert!(
                buf.content.iter().any(|c| c.symbol() != " "),
                "{}",
                nl.module_name
            );
        }
        for theme in [SvgTheme::Dark, SvgTheme::Light, SvgTheme::Plotter] {
            let svg = export_svg(&scene, theme);
            assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
            assert!(svg.contains(r#"<g id="layer-die">"#));
        }
    }
    let pc = run(&rv, module(&rv, "pc_reg"), 42);
    assert!(pc.0.cells.is_empty());
    assert_eq!(routing(&pc.2).total_nets, 0);
    let ctr = run(&counter, counter.primary_top().unwrap(), 42);
    assert_eq!(ctr.0.cells.len(), 1);
}

/// Each metal segment over a standard cell stays one unbroken SVG line in
/// the Plotter theme, as in Dark.
#[test]
fn plotter_svg_keeps_metal_over_cells_uncut() {
    let design = verilog("02_alu_hier.v");
    let (nl, fp, done) = run(&design, design.primary_top().unwrap(), 42);
    let scene = pnr::frame_to_scene(&nl, &fp, &done);
    let over_cells = scene
        .items
        .iter()
        .filter(|i| matches!(i.layer, LayerId::METAL1 | LayerId::METAL2 | LayerId::METAL3))
        .filter(|i| {
            let b = i.bounds();
            scene
                .items
                .iter()
                .any(|c| c.layer == LayerId::STD_CELLS && c.bounds().intersects(b))
        })
        .count();
    assert!(over_cells > 0, "the demo routes metal across cells");
    let dark = export_svg(&scene, SvgTheme::Dark);
    let plotter = export_svg(&scene, SvgTheme::Plotter);
    let metal = |svg: &str| {
        let mut out = Vec::new();
        for name in ["metal1", "metal2", "metal3"] {
            let start = svg.find(&format!(r#"<g id="layer-{name}">"#)).unwrap();
            let end = start + svg[start..].find("</g>").unwrap();
            out.push(
                svg[start..end].matches("<polyline").count()
                    + svg[start..end].matches("<line").count(),
            );
        }
        out
    };
    assert_eq!(metal(&plotter), metal(&dark));
    let segments = routing(&done).segments.len();
    assert_eq!(metal(&plotter).iter().sum::<usize>(), segments);
    assert!(
        scene
            .items
            .iter()
            .filter(|i| i.layer == LayerId::METAL1)
            .all(|i| matches!(i.primitive, Primitive::Polyline { .. }))
    );
}

// ---- TUI ------------------------------------------------------------------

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

    /// The right column, where the HUD sits on top.
    fn hud_text(&self) -> String {
        let buf = self.term.backend().buffer();
        text(buf, Rect::new(buf.area.width - 36, 1, 36, 12))
    }

    fn press(&mut self, code: KeyCode) -> String {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw()
    }

    fn key(&mut self, c: char) -> String {
        self.press(KeyCode::Char(c))
    }

    fn playing(&self) -> bool {
        self.app.pnr().unwrap().playing
    }

    fn congestion(&self) -> bool {
        self.app.left.scene.layer_visible(LayerId::CONGESTION)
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
fn playback_keys_step_play_pause_speed_and_replay() {
    let mut h = Harness::new(App::new_pnr(verilog("02_alu_hier.v"), 42, true));
    let screen = h.draw();
    assert!(screen.contains("[P&R] alu_top"), "{screen}");
    assert!(screen.contains("Space:Play"));
    h.app.wait_pnr();
    let n = h.app.pnr().unwrap().frames.len();
    assert!(n > 10, "{n} frames");
    assert_eq!(h.app.pnr_cursor(), Some(0));
    assert_eq!(h.app.pnr().unwrap().frame().stage, PnrStage::Floorplan);
    assert!(h.app.needs_tick());

    // Playing advances one frame per tick and keeps the camera.
    let camera = h.app.left.camera;
    h.app.tick();
    assert_eq!(h.app.pnr_cursor(), Some(1));
    assert_eq!(h.app.left.camera, camera);

    h.key(' ');
    assert!(!h.playing());
    h.app.tick();
    assert_eq!(h.app.pnr_cursor(), Some(1));
    h.key('.');
    assert_eq!(h.app.pnr_cursor(), Some(2));
    assert!(!h.playing());

    assert_eq!(h.app.tick_interval(), Duration::from_millis(33));
    h.key(' ');
    assert_eq!(h.app.tick_interval(), Duration::from_millis(60));
    h.key(']');
    assert_eq!(h.app.tick_interval(), Duration::from_millis(30));
    for _ in 0..9 {
        h.key('[');
    }
    assert_eq!(h.app.tick_interval(), Duration::from_millis(250));
    assert!(h.hud_text().contains("250ms"));

    h.key('r');
    assert_eq!(h.app.pnr_cursor(), Some(0));
    assert!(h.playing());
    let mut ticks = 0;
    while h.app.needs_tick() {
        h.app.tick();
        ticks += 1;
    }
    assert_eq!(ticks, n - 1, "every frame is shown once");
    assert_eq!(h.app.pnr_cursor(), Some(n - 1));
    h.draw();
    assert!(h.hud_text().contains("Done"));
    assert!(h.hud_text().contains(&format!("{n}/{n} ‖")));

    // Space at the end replays from the first frame.
    h.key(' ');
    assert_eq!(h.app.pnr_cursor(), Some(0));
    assert!(h.playing());
}

#[test]
fn heatmap_key_matches_layer_three_and_h_still_pans() {
    let mut h = Harness::new(App::new_pnr(verilog("02_alu_hier.v"), 42, false));
    h.app.wait_pnr();
    h.draw();
    let s = h.app.pnr().unwrap();
    assert_eq!(
        s.cursor,
        s.frames.len() - 1,
        "without --animate the last frame shows"
    );
    assert!(!h.app.needs_tick());
    assert!(
        h.app
            .left
            .scene
            .items
            .iter()
            .any(|i| i.layer == LayerId::CONGESTION)
    );

    assert!(!h.congestion());
    h.key('t');
    assert!(h.congestion());
    assert!(h.draw().contains("[3]■ Congestion"));
    h.key('r');
    h.app.tick();
    assert!(h.congestion(), "a new frame keeps the heatmap");
    h.key('3');
    assert!(!h.congestion());
    h.key('t');
    assert!(h.congestion());

    let camera = h.app.left.camera;
    h.key('h');
    assert!(h.app.left.camera.offset_x < camera.offset_x);
    assert!(h.congestion(), "h pans and leaves the heatmap alone");
}

#[test]
fn v_switches_views_keeping_selection_and_per_view_layers() {
    let mut h = Harness::new(App::new(verilog("02_alu_hier.v")));
    h.draw();
    assert_eq!(h.app.view_mode(), ViewMode::Schematic);
    h.key('n');
    let sel = h.app.selected.unwrap();
    assert!(matches!(sel, DesignRef::Instance(..)));
    h.key('3');
    assert!(!h.app.left.scene.layer_visible(LayerId::WIRES));

    let screen = h.key('v');
    assert_eq!(h.app.view_mode(), ViewMode::Pnr);
    assert!(screen.contains("[P&R] alu_top"));
    assert!(screen.contains(" P&R HUD "));
    assert_eq!(h.app.selected, Some(sel));
    assert!(
        h.app
            .left
            .scene
            .items
            .iter()
            .any(|i| i.layer == LayerId::STD_CELLS && i.design_ref == Some(sel))
    );
    assert!(!h.congestion(), "schematic key 3 did not reach P&R");
    assert!(h.app.left.scene.layer_visible(LayerId::METAL1));
    h.key('3');
    assert!(h.congestion());

    let screen = h.key('v');
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert!(screen.contains("[Split] alu_top"));
    assert_eq!(h.app.selected, Some(sel));
    assert!(!h.app.left.scene.layer_visible(LayerId::WIRES));
    assert!(h.app.left.scene.layer_visible(LayerId::BUSES));

    let screen = h.key('v');
    assert_eq!(h.app.view_mode(), ViewMode::Schematic);
    assert!(screen.contains("[Schematic] alu_top"));
    assert!(!screen.contains(" P&R HUD "));
    assert_eq!(h.app.selected, Some(sel));
    assert!(!h.app.left.scene.layer_visible(LayerId::WIRES));
    assert!(h.app.left.scene.layer_visible(LayerId::BUSES));

    h.key('v');
    assert!(h.congestion());
    h.key('v');
    assert!(!h.app.left.scene.layer_visible(LayerId::WIRES));
}

#[test]
fn hud_shows_run_figures_sparkline_and_help() {
    let design = verilog("02_alu_hier.v");
    let top = design.primary_top().unwrap();
    let (_, _, expected) = run(&design, top, 7);
    let mut h = Harness::new(App::new_pnr(design, 7, false));
    h.app.wait_pnr();
    let screen = h.draw();
    assert_eq!(h.app.pnr().unwrap().frame(), &expected);
    let r = routing(&expected);
    let hud = h.hud_text();
    assert!(hud.contains(" P&R HUD "), "{hud}");
    assert!(hud.contains("Stage     Done"), "{hud}");
    assert!(hud.contains(&format!("HPWL      {:.0}", expected.placement.hpwl)));
    assert!(hud.contains(&format!("Routed    {0}/{0} (100%)", r.total_nets)));
    assert!(hud.contains(&format!("WL        {}", r.wirelength)));
    assert!(hud.contains(&format!("Vias      {}", r.vias.len())));
    assert!(hud.contains("Seed      7"));
    assert!(hud.contains('█'), "sparkline bars: {hud}");
    assert!(screen.contains(" Minimap "));
    assert!(screen.contains(" Inspector "));

    let help = h.key('?');
    assert!(help.contains("P&R: toggle congestion heatmap"));
    assert!(help.contains("Switch Schematic / P&R view"));
}

#[test]
fn drilling_into_u_core_drops_the_parent_run() {
    let design = verilog("04_rv32i_mini");
    let core = design.find_module("cpu_core").unwrap();
    let (_, _, expected) = run(&design, core, 42);
    let mut h = Harness::new(App::new_pnr(design, 42, true));
    h.draw();
    let top = h.app.module_id();
    let u_core = h
        .app
        .module()
        .instances
        .iter()
        .find(|i| i.name == "u_core")
        .unwrap()
        .id;
    h.app.selected = Some(DesignRef::Instance(top, u_core));
    h.press(KeyCode::Enter);
    assert_eq!(h.app.module_id(), core);
    assert_eq!(h.app.pnr().unwrap().netlist.module_id, core);
    assert_eq!(h.app.pnr_cursor(), Some(0));

    while h.app.needs_tick() {
        h.app.tick();
        assert_eq!(h.app.left.scene.module_id, core);
    }
    let s = h.app.pnr().unwrap();
    assert!(
        s.frames
            .iter()
            .all(|f| f.placement.cell_pos.len() == s.netlist.cells.len())
    );
    assert_eq!(s.frame(), &expected);
    let screen = h.draw();
    assert!(screen.contains("[P&R] rv32i_top > u_core"), "{screen}");

    h.key('u');
    assert_eq!(h.app.module_id(), top);
    assert_eq!(h.app.pnr().unwrap().netlist.module_id, top);
    assert_eq!(h.app.left.scene.module_id, top);
    assert_eq!(h.app.selected, Some(DesignRef::Instance(top, u_core)));
}

#[test]
fn pnr_auto_surface_falls_back_to_halfblock() {
    let tmux = TerminalCaps {
        in_tmux: true,
        ..TerminalCaps::default()
    };
    let kind = |arg, caps: &TerminalCaps| resolve_pnr_surface(arg, caps).unwrap().kind();
    assert_eq!(kind(SurfaceArg::Auto, &tmux), SurfaceKind::HalfBlock);
    assert_eq!(
        kind(SurfaceArg::Auto, &TerminalCaps::default()),
        SurfaceKind::HalfBlock
    );
    assert_eq!(kind(SurfaceArg::Box, &tmux), SurfaceKind::Box);
    assert_eq!(kind(SurfaceArg::Braille, &tmux), SurfaceKind::Braille);
    assert_eq!(
        resolve_surface(SurfaceArg::Auto, &tmux).unwrap().kind(),
        SurfaceKind::Box,
        "the schematic viewer keeps Box"
    );
    let err = resolve_pnr_surface(SurfaceArg::Kitty, &TerminalCaps::default())
        .err()
        .unwrap();
    assert!(err.to_string().contains("--surface box"));
}

#[test]
fn pnr_auto_surface_stays_box_without_truecolor() {
    let kind = |arg, env: &TerminalEnv| {
        let caps = TerminalCaps::default_for_env(env);
        resolve_pnr_surface_with_env(arg, &caps, env)
            .unwrap()
            .kind()
    };
    let unix = |vars: &[(&str, &str)]| {
        TerminalEnv::from_env_with(false, |k| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    };
    let xterm = unix(&[("TERM", "xterm")]);
    assert!(!xterm.truecolor);
    assert_eq!(kind(SurfaceArg::Auto, &xterm), SurfaceKind::Box);
    assert_eq!(kind(SurfaceArg::HalfBlock, &xterm), SurfaceKind::HalfBlock);
    let vte = unix(&[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]);
    assert_eq!(kind(SurfaceArg::Auto, &vte), SurfaceKind::HalfBlock);
}

// ---- CLI ------------------------------------------------------------------

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .output()
        .unwrap()
}

#[test]
fn pnr_help_lists_its_options() {
    let out = sililand(&["pnr", "--help"]);
    assert!(out.status.success());
    let help = String::from_utf8(out.stdout).unwrap();
    for opt in ["--animate", "--seed", "--surface", "--top", "halfblock"] {
        assert!(help.contains(opt), "{opt}: {help}");
    }
}

#[test]
fn export_pnr_writes_layered_svg_and_reports_routing() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pnr_export");
    fs::create_dir_all(&dir).unwrap();
    let export = |theme: &str, name: &str| {
        let path = dir.join(name);
        let out = sililand(&[
            "export",
            "fixtures/verilog/02_alu_hier.v",
            "--mode",
            "pnr",
            "--seed",
            "42",
            "--theme",
            theme,
            "-o",
            path.to_str().unwrap(),
        ]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        (
            String::from_utf8(out.stdout).unwrap(),
            fs::read_to_string(path).unwrap(),
        )
    };
    for theme in ["dark", "plotter"] {
        let (stdout, svg) = export(theme, &format!("alu_{theme}.svg"));
        assert!(stdout.starts_with("Exported alu_top to "), "{stdout}");
        let routed = stdout.split("routed ").nth(1).unwrap();
        let (x, rest) = routed.split_once('/').unwrap();
        let y = rest.split_whitespace().next().unwrap();
        assert_eq!(x, y, "{stdout}");
        assert!(y.parse::<usize>().unwrap() > 0);
        assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
        assert!(svg.contains(r#"<g id="layer-stdcells">"#));
        assert!(svg.contains(r#"<g id="layer-metal1">"#));
    }
    let (_, first) = export("dark", "alu_dark.svg");
    let (_, again) = export("dark", "alu_dark_again.svg");
    assert_eq!(first, again, "same seed, same SVG");
}
