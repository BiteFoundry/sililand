//! Wave V2.2 end-to-end visual verification:
//! 1. Wheel zoom anchor stability, smooth glide, `FrameContext.interactive`, LOD hysteresis,
//!    and `die_blend` 1.0 -> mid -> 0.0 cross-fade on `sample_chip.gds` and `alu_top.oas`.
//! 2. Layer hide (`met1`), opacity (`o`/`O`), depth (`<`), surface cycling (`Box`/`Braille`),
//!    `D` toggle (`[Die]` <-> `[CAD]`), `HalfBlock` `.bg(...)` + bevel, and Kitty cache on
//!    `alu_icc2.def` + `alu_sky130.lef`.
//! 3. STA + SPEF RC + DRC overlay coexistence in `Auto`/`Cad` and while selecting a cell,
//!    plus `)` DRC jump rebuilding via `bump_overlay()` and gliding to settle.
//! 4. Real indexed GDS/OASIS `DieMap` build, `query_viewport_into` `Arc::ptr_eq`, and
//!    `max_depth: Some(0)` clearing `die_map`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui_image::picker::Picker;
use sililand::ir::DesignRef;
use sililand::phys::{
    CrossProbeMap, PdkPreset, PdkStack, PhysicalLayout, die_blend, load_def_with_stack, load_drc,
    load_gds_with_stack, load_lef, load_oasis_with_stack, load_spef,
};
use sililand::render::{
    FrameContext, HalfBlockSurface, RenderSurface, SurfaceKind, TerminalCaps, create_surface,
    rasterize_scene_with_context,
};
use sililand::scene::{Camera, LayerId, Scene};
use sililand::sta::{StaBundle, load_sdc, load_timing};
use sililand::tui::{App, DieViewMode, Focus, LoadConfig};

const FRAME: Duration = Duration::from_millis(16);
const BG: Color = Color::Rgb(14, 16, 22);
const BEVEL: Color = Color::Rgb(38, 48, 68);

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn sample_gds() -> PhysicalLayout {
    load_gds_with_stack(
        &fixture("fixtures/layout/sample_chip.gds"),
        None,
        &PdkStack::from_preset(PdkPreset::Sky130),
    )
    .unwrap()
}

fn alu_oas() -> PhysicalLayout {
    let stack = PdkStack::from_layer_map_file(&fixture("fixtures/synopsys/mini_pdk.tf")).unwrap();
    load_oasis_with_stack(&fixture("fixtures/synopsys/alu_top.oas"), None, &stack).unwrap()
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

fn press(app: &mut App, c: char) -> bool {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn draw(app: &mut App, term: &mut Terminal<TestBackend>) -> Buffer {
    term.draw(|f| app.render(f)).unwrap();
    term.backend().buffer().clone()
}

fn row_text(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
}

/// Records every `FrameContext` delivered to a pixel surface.
struct CtxSpy {
    inner: HalfBlockSurface,
    seen: Rc<RefCell<Vec<FrameContext>>>,
}

impl RenderSurface for CtxSpy {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::HalfBlock
    }

    fn render(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        highlight: Option<DesignRef>,
        area: Rect,
        buf: &mut Buffer,
        ctx: FrameContext,
    ) {
        self.seen.borrow_mut().push(ctx);
        self.inner.render(scene, camera, highlight, area, buf, ctx);
    }
}

fn kitty_caps() -> TerminalCaps {
    TerminalCaps {
        in_tmux: false,
        kitty: true,
        sixel: false,
        picker: Some(Picker::halfblocks()),
    }
}

fn kitty_transmits(
    surface: &mut dyn RenderSurface,
    scene: &Scene,
    camera: &Camera,
    ctx: FrameContext,
) -> bool {
    let area = Rect::new(0, 0, 40, 14);
    let mut buf = Buffer::empty(area);
    surface.render(scene, camera, None, area, &mut buf, ctx);
    (0..area.height)
        .flat_map(|y| (0..area.width).map(move |x| (x, y)))
        .any(|p| buf[p].symbol().contains("a=T"))
}

// ---------------------------------------------------------------------------
// Scenario 1: Wheel zoom anchor, smooth glide, LOD hysteresis, die_blend fade
// ---------------------------------------------------------------------------

#[test]
fn wheel_zoom_smooth_glide_lod_hysteresis_and_die_crossfade_on_gds_and_oas() {
    for (name, phys) in [
        ("sample_chip.gds", sample_gds()),
        ("alu_top.oas", alu_oas()),
    ] {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let spy = CtxSpy {
            inner: HalfBlockSurface::default(),
            seen: Rc::clone(&seen),
        };
        let mut app = App::layout_with_surface(phys, None, TerminalCaps::from_env(), Box::new(spy));
        let mut term = Terminal::new(TestBackend::new(140, 44)).unwrap();
        draw(&mut app, &mut term);

        app.set_smooth_camera(true);
        assert!(!app.camera_animating(), "{name}: fit starts settled");
        let canvas = app.canvas();
        let die = app.left.scene.die_map.as_ref().expect("real die_map");
        let blend_fit = die_blend(die.bounds, &app.render_camera(false), canvas);
        assert!(
            (blend_fit - 1.0).abs() < 1e-6,
            "{name}: fit starts at full optical blend, got {blend_fit}"
        );

        // Chained wheel zooms at off-center cursor hold the world point within 1e-6 cells.
        let p1 = (canvas.x + canvas.width / 3, canvas.y + canvas.height / 3);
        let s1 = (
            f64::from(p1.0 - canvas.x) + 0.5,
            f64::from(p1.1 - canvas.y) + 0.5,
        );
        let anchor1 = app.render_camera(false).screen_to_world(s1.0, s1.1);
        let gen_before = seen.borrow().last().unwrap().scene_gen;

        for _ in 0..2 {
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: p1.0,
                row: p1.1,
                modifiers: KeyModifiers::NONE,
            });
            assert!(app.camera_animating(), "{name}: wheel starts glide");
            app.advance_camera(FRAME);
            draw(&mut app, &mut term);
            let ctx = *seen.borrow().last().unwrap();
            assert!(ctx.interactive, "{name}: interactive during glide");
            assert!(ctx.die_view, "{name}: die_view active on pixel surface");
            let cur = app.render_camera(false).world_to_screen(anchor1);
            assert!(
                (cur.0 - s1.0).abs() < 1e-6 && (cur.1 - s1.1).abs() < 1e-6,
                "{name}: anchor1 drifted: {cur:?} vs {s1:?}"
            );
        }
        // Within [0.65x, 1.60x] zoom hysteresis while gliding, scene_gen is reused.
        let gen_mid = seen.borrow().last().unwrap().scene_gen;
        assert_eq!(
            gen_mid, gen_before,
            "{name}: small gliding wheel zoom reuses cached overscanned scene"
        );

        // Move cursor to a new cell mid-glide and wheel zoom: re-anchors on the new cell.
        let p2 = (
            canvas.x + canvas.width * 2 / 3,
            canvas.y + canvas.height * 2 / 3,
        );
        let s2 = (
            f64::from(p2.0 - canvas.x) + 0.5,
            f64::from(p2.1 - canvas.y) + 0.5,
        );
        let anchor2 = app.render_camera(false).screen_to_world(s2.0, s2.1);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: p2.0,
            row: p2.1,
            modifiers: KeyModifiers::NONE,
        });
        while app.advance_camera(FRAME) {
            let cur = app.render_camera(false).world_to_screen(anchor2);
            assert!(
                (cur.0 - s2.0).abs() < 1e-6 && (cur.1 - s2.1).abs() < 1e-6,
                "{name}: re-anchored cursor drifted: {cur:?} vs {s2:?}"
            );
        }
        draw(&mut app, &mut term);
        let settled = *seen.borrow().last().unwrap();
        assert!(!settled.interactive, "{name}: settled clears interactive");
        assert_ne!(
            settled.scene_gen, gen_before,
            "{name}: settle runs exact requery at new zoom"
        );

        // Zoom in step-by-step and verify die_blend crosses mid-range down to pure CAD (0.0).
        let mut saw_mid = false;
        let mut reached_cad = false;
        for _ in 0..16 {
            press(&mut app, '+');
            while app.advance_camera(FRAME) {}
            let b = die_blend(
                app.left.scene.die_map.as_ref().unwrap().bounds,
                &app.render_camera(false),
                canvas,
            );
            if b > 0.05 && b < 0.95 {
                saw_mid = true;
            }
            if b == 0.0 {
                reached_cad = true;
                break;
            }
        }
        assert!(saw_mid, "{name}: die_blend passed through transition band");
        assert!(reached_cad, "{name}: die_blend reached pure CAD (0.0)");
    }
}

// ---------------------------------------------------------------------------
// Scenario 2: Layer filter, opacity, depth, surface cycling, D toggle & Kitty
// ---------------------------------------------------------------------------

#[test]
fn layer_filter_opacity_depth_surface_and_d_toggle_on_icc2_def() {
    let mut app = App::new_layout(icc2_def(), None);
    let mut term = Terminal::new(TestBackend::new(140, 44)).unwrap();
    let buf = draw(&mut app, &mut term);

    // Fit starts at die_blend == 1.0 with [Die], optical HalfBlock bg pixels, and die bevel.
    let canvas = app.canvas();
    let die = app.left.scene.die_map.as_ref().expect("DEF has DieMap");
    assert!((die_blend(die.bounds, &app.render_camera(false), canvas) - 1.0).abs() < 1e-6);
    assert!(
        row_text(&buf, 0).contains(" ─ [Die]"),
        "top bar: {}",
        row_text(&buf, 0)
    );
    let mut non_bg_cells = 0usize;
    for y in canvas.y..canvas.y + canvas.height {
        for x in canvas.x..canvas.x + canvas.width {
            let cell = &buf[(x, y)];
            if cell.bg != BG && cell.bg != Color::Reset {
                non_bg_cells += 1;
            }
        }
    }
    assert!(
        non_bg_cells > 20,
        "optical die fills HalfBlock .bg(): {non_bg_cells}"
    );
    // On an unobstructed view of the same DieMap, HalfBlock paints the 1-dot #263044 bevel.
    let mut bare_die = app.left.scene.clone();
    bare_die.items.clear();
    let mut bevel_buf = Buffer::empty(canvas);
    HalfBlockSurface::default().render(
        &bare_die,
        &app.render_camera(false),
        None,
        canvas,
        &mut bevel_buf,
        FrameContext {
            die_view: true,
            ..FrameContext::default()
        },
    );
    let bevel_cells = (canvas.y..canvas.y + canvas.height)
        .flat_map(|y| (canvas.x..canvas.x + canvas.width).map(move |x| (x, y)))
        .filter(|&p| bevel_buf[p].bg == BEVEL || bevel_buf[p].fg == BEVEL)
        .count();
    assert!(
        bevel_cells > 4,
        "visible 1-dot die-edge bevel on HalfBlock: {bevel_cells}"
    );

    // Hiding met1 suspends optical view; restoring resumes it automatically.
    app.focus = Focus::Layers;
    let met1_idx = app
        .layout
        .phys
        .as_ref()
        .unwrap()
        .layers
        .iter()
        .position(|l| l.name.eq_ignore_ascii_case("met1"))
        .expect("met1 layer");
    app.layout.layer_cursor = met1_idx;
    press(&mut app, ' ');
    let b = draw(&mut app, &mut term);
    assert!(
        !row_text(&b, 0).contains("[Die]"),
        "hiding met1 drops [Die]: {}",
        row_text(&b, 0)
    );
    press(&mut app, ' ');
    let b = draw(&mut app, &mut term);
    assert!(
        row_text(&b, 0).contains(" ─ [Die]"),
        "restoring met1 resumes [Die]"
    );

    // Lowering physical layer opacity suspends optical view; cycling back to 255 resumes it.
    press(&mut app, 'o');
    let b = draw(&mut app, &mut term);
    assert!(
        !row_text(&b, 0).contains("[Die]"),
        "opacity < 255 drops [Die]"
    );
    press(&mut app, 'O');
    let b = draw(&mut app, &mut term);
    assert!(
        row_text(&b, 0).contains(" ─ [Die]"),
        "opacity 255 resumes [Die]"
    );

    // Depth limit (`<`) clears die_map and hides [Die]; `>` restores it.
    app.focus = Focus::Canvas;
    press(&mut app, '<');
    let b = draw(&mut app, &mut term);
    assert!(app.left.scene.die_map.is_none());
    assert!(
        !row_text(&b, 0).contains("[Die]"),
        "depth limit drops [Die]"
    );
    press(&mut app, '>');
    let b = draw(&mut app, &mut term);
    assert!(app.left.scene.die_map.is_some());
    assert!(
        row_text(&b, 0).contains(" ─ [Die]"),
        "restoring depth resumes [Die]"
    );

    // Cycling surface (`g`) to Box and Braille hides [Die]; cycling back to HalfBlock restores it.
    let mut saw_box = false;
    let mut saw_braille = false;
    for _ in 0..3 {
        press(&mut app, 'g');
        let b = draw(&mut app, &mut term);
        let top = row_text(&b, 0);
        if top.contains("Surface: Box") {
            saw_box = true;
            assert!(!top.contains("[Die]"), "Box must not show [Die]: {top}");
        } else if top.contains("Surface: Braille") {
            saw_braille = true;
            assert!(!top.contains("[Die]"), "Braille must not show [Die]: {top}");
        } else if top.contains("Surface: HalfBlock") {
            assert!(top.contains(" ─ [Die]"), "HalfBlock restores [Die]: {top}");
        }
    }
    assert!(saw_box && saw_braille);

    // `D` switches to CAD with distinct status & badge, and triggers Kitty retransmission once.
    press(&mut app, 'D');
    let b = draw(&mut app, &mut term);
    assert_eq!(app.layout.die_view, DieViewMode::Cad);
    assert_eq!(app.status, "Die view: CAD");
    let top = row_text(&b, 0);
    assert!(top.contains(" ─ [CAD]") && !top.contains("[Die]"), "{top}");

    let mut kitty = create_surface(SurfaceKind::Kitty, &kitty_caps()).unwrap();
    let cam = app.render_camera(false);
    let optical_ctx = FrameContext {
        scene_gen: 1,
        obscured: false,
        interactive: false,
        die_view: true,
        ..FrameContext::default()
    };
    let cad_ctx = FrameContext {
        die_view: false,
        ..optical_ctx
    };
    assert!(kitty_transmits(
        kitty.as_mut(),
        &app.left.scene,
        &cam,
        optical_ctx
    ));
    assert!(
        !kitty_transmits(kitty.as_mut(), &app.left.scene, &cam, optical_ctx),
        "settled optical frame is cached"
    );
    assert!(
        kitty_transmits(kitty.as_mut(), &app.left.scene, &cam, cad_ctx),
        "D toggle (die_view flip) invalidates Kitty cache"
    );
    assert!(
        !kitty_transmits(kitty.as_mut(), &app.left.scene, &cam, cad_ctx),
        "settled CAD frame is cached again"
    );
}

// ---------------------------------------------------------------------------
// Scenario 3: STA + SPEF RC + DRC coexistence & `)` DRC jump smooth glide
// ---------------------------------------------------------------------------

#[test]
fn sta_spef_drc_overlays_stay_bright_under_auto_and_cad_and_drc_jump_glides() {
    let design = LoadConfig {
        paths: vec![fixture("fixtures/synopsys/alu_syn.vg")],
        lib: vec![fixture("fixtures/synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let phys = icc2_def();
    let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
    let mut app = App::new_layout(phys, Some((design, xprobe)));

    let report = load_timing(&fixture("fixtures/synopsys/alu_timing.rpt")).unwrap();
    let sdc = load_sdc(&fixture("fixtures/synopsys/alu.sdc")).unwrap();
    app.set_sta(StaBundle {
        timing: Some(report),
        sdc: Some(sdc),
        sdf: None,
    });
    app.set_spef(load_spef(&fixture("fixtures/synopsys/alu.spef")).unwrap());
    app.set_drc(load_drc(&fixture("fixtures/synopsys/alu_drc.rve")).unwrap());

    let mut term = Terminal::new(TestBackend::new(160, 46)).unwrap();
    draw(&mut app, &mut term);
    assert!(
        app.right
            .scene
            .items
            .iter()
            .any(|i| i.layer == LayerId::TIMING_PATH),
        "STA overlay present"
    );
    assert!(
        app.right
            .scene
            .items
            .iter()
            .any(|i| i.layer == LayerId::PARASITIC_RC),
        "RC overlay present"
    );
    assert!(
        app.right
            .scene
            .items
            .iter()
            .any(|i| i.layer == LayerId::DRC_MARKERS),
        "DRC overlay present"
    );

    // Select an unrelated cell (`highlight.is_some()`): overlays must stay un-dimmed in both Auto & Cad.
    let area = Rect::new(0, 0, 80, 32);
    let cam = app.render_camera(true);
    let highlight = Some(DesignRef::PhysicalCell(999_999));
    for die_view in [true, false] {
        let ctx = FrameContext {
            scene_gen: 1,
            obscured: false,
            interactive: false,
            die_view,
            ..FrameContext::default()
        };
        let img =
            rasterize_scene_with_context(&app.right.scene, &cam, highlight, area, (6, 12), ctx)
                .to_rgba8();
        // Timing path / DRC markers emit high-saturation warm red/orange pixels even when dimming others.
        let bright_overlay_px = img
            .pixels()
            .filter(|px| px.0[0] >= 200 && (px.0[0] as i32 - px.0[2] as i32) >= 100)
            .count();
        assert!(
            bright_overlay_px > 20,
            "die_view={die_view}: overlays stay bright during cell selection ({bright_overlay_px} px)"
        );
    }

    // With smooth camera on, `)` DRC jump rebuilds via bump_overlay() and glides to the violation.
    app.set_smooth_camera(true);
    let before_cam = app.render_camera(true);
    assert!(press(&mut app, ')'));
    assert!(
        app.camera_animating(),
        "DRC jump glides smoothly when smooth_camera is enabled"
    );
    let mut steps = 0;
    while app.advance_camera(FRAME) {
        steps += 1;
        assert!(steps < 200, "DRC jump glide must settle");
    }
    assert!(steps > 1, "DRC jump spanned multiple smooth frames");
    let after_cam = app.render_camera(true);
    assert!(
        (after_cam.zoom - before_cam.zoom).abs() > 1e-3
            || (after_cam.offset_x - before_cam.offset_x).abs() > 1e-3,
        "DRC jump moved camera to violation"
    );
}

// ---------------------------------------------------------------------------
// Scenario 4: Indexed GDS/OASIS DieMap, query_viewport_into Arc::ptr_eq & depth
// ---------------------------------------------------------------------------

#[test]
fn indexed_gds_and_oasis_share_die_map_and_depth_limit_clears_it() {
    let area = Rect::new(0, 0, 60, 24);
    for (name, phys) in [
        ("sample_chip.gds", sample_gds()),
        ("alu_top.oas", alu_oas()),
    ] {
        let die = phys
            .die_map
            .as_ref()
            .unwrap_or_else(|| panic!("{name}: indexed load builds DieMap"));
        let mut cam = Camera::default();
        cam.fit_to(phys.bounds, f64::from(area.width), f64::from(area.height));
        let view = cam.viewport_aabb(f64::from(area.width), f64::from(area.height));

        let mut scene = phys.query_viewport(view, cam.zoom, None, None);
        assert!(
            Arc::ptr_eq(scene.die_map.as_ref().expect("attached"), die),
            "{name}: query_viewport shares Arc<DieMap>"
        );

        // Raster optical vs CAD produce distinct images on real indexed GDS/OASIS layouts.
        let optical = rasterize_scene_with_context(
            &scene,
            &cam,
            None,
            area,
            (6, 12),
            FrameContext {
                die_view: true,
                ..FrameContext::default()
            },
        )
        .to_rgba8();
        let cad = rasterize_scene_with_context(
            &scene,
            &cam,
            None,
            area,
            (6, 12),
            FrameContext {
                die_view: false,
                ..FrameContext::default()
            },
        )
        .to_rgba8();
        assert_ne!(
            optical.as_raw(),
            cad.as_raw(),
            "{name}: optical die view differs visually from CAD"
        );

        // `query_viewport_into` clears `die_map` under `max_depth: Some(0)` and re-shares on `None`.
        phys.query_viewport_into(view, cam.zoom, Some(0), None, &mut scene);
        assert!(
            scene.die_map.is_none(),
            "{name}: max_depth Some(0) clears scene.die_map"
        );
        phys.query_viewport_into(view, cam.zoom, None, None, &mut scene);
        assert!(
            Arc::ptr_eq(scene.die_map.as_ref().expect("re-attached"), die),
            "{name}: max_depth None re-shares Arc<DieMap>"
        );
    }
}
