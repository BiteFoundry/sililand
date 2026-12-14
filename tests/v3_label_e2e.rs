//! Wave V3.2 end-to-end label visibility verification:
//! (a) `02_alu_hier.v` on `120x40` (`54x36` canvas) centered on `u_dec (32.5, 6.0)` at
//!     `zoom = 0.53` and `0.75`, click-selecting `u_dec`, and cycling `T` (`Auto -> All -> Off -> Auto`).
//! (b) Physical `TEXT` suppression under active V2 optical die (`HalfBlock` & raster) on
//!     `fixtures/synopsys/alu_top.oas` and `fixtures/layout/sample_chip.gds`, restored by
//!     `T -> All`, `D` CAD, and zooming in (`die_blend == 0.0`).
//! (c) `Overlay` priority & native colors (`alu_icc2.def` + `alu_drc.rve` + `alu_timing.rpt`),
//!     Split `Port -> Net` promotion (`02_alu_hier.v` + `alu_sky130.def` `zero_flag`), and
//!     multi-layer DEF `+ PORT` preservation across layer filters (Box render & SVG).
//! (d) Raster `'…'` glyph & cell-confined dark pill (0 px adjacent bleed) + `GfxSurface` Kitty
//!     cache invalidation on `T`/`D` flips and cache hit on `interactive` flip.

use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui_image::picker::Picker;
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::DesignRef;
use sililand::phys::{
    CrossProbeMap, PdkPreset, PdkStack, PhysicalLayout, die_blend, load_def, load_def_with_stack,
    load_drc, load_gds_with_stack, load_lef, load_oasis_with_stack,
};
use sililand::render::{
    FrameContext, HalfBlockSurface, LabelMode, RenderSurface, SurfaceKind, TerminalCaps,
    box_tui::render_box, create_surface, rasterize_scene_with_context,
};
use sililand::scene::{Camera, LayerId, Point, Primitive, Rgba, Scene, SceneItem};
use sililand::sta::{StaBundle, load_sdc, load_timing};
use sililand::tui::{App, LoadConfig};

const HIGHLIGHT: Color = Color::Rgb(255, 214, 0);

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn load_verilog(rel: &str) -> sililand::ir::Design {
    LoadConfig {
        paths: vec![fixture(rel)],
        ..LoadConfig::default()
    }
    .load()
    .unwrap()
}

fn alu_oas() -> PhysicalLayout {
    let stack = PdkStack::from_layer_map_file(&fixture("fixtures/synopsys/mini_pdk.tf")).unwrap();
    load_oasis_with_stack(&fixture("fixtures/synopsys/alu_top.oas"), None, &stack).unwrap()
}

fn sample_gds() -> PhysicalLayout {
    load_gds_with_stack(
        &fixture("fixtures/layout/sample_chip.gds"),
        None,
        &PdkStack::from_preset(PdkPreset::Sky130),
    )
    .unwrap()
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

fn sky130_def() -> PhysicalLayout {
    let lef = load_lef(&[fixture("fixtures/layout/alu_sky130.lef")]).unwrap();
    load_def(
        &fixture("fixtures/layout/alu_sky130.def"),
        Some(&lef),
        PdkPreset::Sky130,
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

fn rect_rows(buf: &Buffer, area: Rect) -> Vec<String> {
    (area.y..area.y + area.height)
        .map(|y| {
            (area.x..area.x + area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect()
        })
        .collect()
}

fn row_text(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
}

fn cells(row: &str, a: usize, b: usize) -> String {
    row.chars().skip(a).take(b - a).collect()
}

// ---------------------------------------------------------------------------
// (a) `02_alu_hier.v` on 120x40 (54x36 canvas): u_dec at 0.53/0.75 & T toggle
// ---------------------------------------------------------------------------

#[test]
fn alu_hier_declutters_at_53_and_75_percent_and_t_cycles_modes() {
    let design = load_verilog("fixtures/verilog/02_alu_hier.v");
    let mut app = App::new(design);
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    draw(&mut app, &mut term);

    let canvas = app.canvas();
    assert_eq!((canvas.width, canvas.height), (54, 36));

    // Center explicitly on `u_dec` (32.5, 6.0) at zoom = 0.53.
    let center_on = |app: &mut App, world: Point, zoom: f64| {
        app.left.camera = Camera {
            offset_x: world.x - f64::from(canvas.width) * 0.5 / zoom,
            offset_y: world.y - f64::from(canvas.height) * 0.5 / zoom,
            zoom,
        };
    };
    center_on(&mut app, Point::new(32.5, 6.0), 0.53);

    // Auto (unselected): "u_dec : d…" inside intact borders, zero tangled strings.
    let buf = draw(&mut app, &mut term);
    let rows = rect_rows(&buf, canvas);
    let all = rows.join("\n");
    assert_eq!(cells(&rows[14], 21, 33), "╔══════════╗", "{all}");
    assert_eq!(cells(&rows[15], 22, 32), "u_dec : d…", "{all}");
    assert_eq!(cells(&rows[21], 21, 33), "╚══════════╝", "{all}");
    for tangle in ["u_dec : decoder:0]", "insalu_op", "clrdata1", "[31:0]"] {
        assert!(!all.contains(tangle), "unexpected tangle {tangle}\n{all}");
    }
    assert!(!row_text(&buf, 0).contains("Labels:"), "no badge in Auto");

    // Click inside `u_dec` (offset by canvas.x / canvas.y) to select it.
    let click_col = canvas.x + 27;
    let click_row = canvas.y + 18;
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: click_col,
        row: click_row,
        modifiers: KeyModifiers::NONE,
    });
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: click_col,
        row: click_row,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.selected.is_some(), "clicking u_dec selects it");
    let buf = draw(&mut app, &mut term);
    let rows = rect_rows(&buf, canvas);
    let all = rows.join("\n");
    assert_eq!(cells(&rows[15], 22, 32), "u_dec : d…", "{all}");
    assert_eq!(cells(&rows[16], 23, 28), "instr", "{all}");
    assert!(
        !all.contains("alu_op") && !all.contains("rs1"),
        "colliding pins stay suppressed\n{all}"
    );

    // Zoom to 0.75 centered on `u_dec`: "instr" and "alu_op" coexist with 1-cell breathing space.
    app.selected = None;
    center_on(&mut app, Point::new(32.5, 6.0), 0.75);
    let buf = draw(&mut app, &mut term);
    let rows = rect_rows(&buf, canvas);
    let all = rows.join("\n");
    assert_eq!(cells(&rows[15], 21, 33), "instr alu_op", "{all}");

    // Center on the `[31:0]` bus channel label at zoom = 0.75: cleanly readable without overlap.
    let bus_pos = app
        .left
        .scene
        .items
        .iter()
        .find_map(|i| match &i.primitive {
            Primitive::Label { pos, text, .. } if text == "[31:0]" => Some(*pos),
            _ => None,
        })
        .expect("32-bit bus label in 02_alu_hier.v");
    center_on(&mut app, bus_pos, 0.75);
    let buf = draw(&mut app, &mut term);
    let all = rect_rows(&buf, canvas).join("\n");
    assert!(all.contains("[31:0]"), "bus channel shows [31:0]\n{all}");

    // Press `T` 3 times: Auto -> All -> Off -> Auto.
    center_on(&mut app, Point::new(32.5, 6.0), 0.53);
    assert!(press(&mut app, 'T'));
    assert_eq!(app.label_mode, LabelMode::All);
    assert_eq!(app.status, "Labels: All");
    let buf = draw(&mut app, &mut term);
    assert!(row_text(&buf, 0).contains(" ─ Labels: All"));
    assert!(
        rect_rows(&buf, canvas).join("\n").contains("instr"),
        "All restores hidden pins"
    );

    assert!(press(&mut app, 'T'));
    assert_eq!(app.label_mode, LabelMode::Off);
    assert_eq!(app.status, "Labels: Off");
    let buf = draw(&mut app, &mut term);
    assert!(row_text(&buf, 0).contains(" ─ Labels: Off"));
    let off_canvas = rect_rows(&buf, canvas).join("\n");
    assert!(
        !off_canvas.contains("u_dec") && !off_canvas.contains("instr"),
        "Off hides all labels\n{off_canvas}"
    );

    assert!(press(&mut app, 'T'));
    assert_eq!(app.label_mode, LabelMode::Auto);
    assert_eq!(app.status, "Labels: Auto");
    let buf = draw(&mut app, &mut term);
    assert!(!row_text(&buf, 0).contains("Labels:"));
    assert_eq!(
        cells(&rect_rows(&buf, canvas)[15], 22, 32),
        "u_dec : d…",
        "Auto restored cleanly"
    );

    // Also verify a 138x18 README showcase capture at fit and 53% zoom has zero tangles.
    let mut cap_app = App::new(load_verilog("fixtures/verilog/02_alu_hier.v"));
    let mut cap_term = Terminal::new(TestBackend::new(138, 18)).unwrap();
    let fit_buf = draw(&mut cap_app, &mut cap_term);
    let fit_text: String = (0..18)
        .map(|y| row_text(&fit_buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    for tangle in ["u_dec : decoder:0]", "insalu_op", "clrdata1"] {
        assert!(
            !fit_text.contains(tangle),
            "fit capture tangle {tangle}\n{fit_text}"
        );
    }
    let cap_canvas = cap_app.canvas();
    let b = cap_app.left.scene.bounds;
    cap_app.left.camera = Camera {
        offset_x: b.center().x - f64::from(cap_canvas.width) * 0.5 / 0.53,
        offset_y: b.center().y - f64::from(cap_canvas.height) * 0.5 / 0.53,
        zoom: 0.53,
    };
    let cap_buf = draw(&mut cap_app, &mut cap_term);
    let cap_text: String = (0..18)
        .map(|y| row_text(&cap_buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    for tangle in ["u_dec : decoder:0]", "insalu_op", "clrdata1"] {
        assert!(
            !cap_text.contains(tangle),
            "53% capture tangle {tangle}\n{cap_text}"
        );
    }
}

// ---------------------------------------------------------------------------
// (b) Physical TEXT suppression under active V2 optical die & 3 restoration paths
// ---------------------------------------------------------------------------

#[test]
fn physical_text_suppresses_over_optical_die_and_restores_on_all_cad_or_zoom() {
    let area = Rect::new(0, 0, 80, 32);
    for (name, phys, expected_texts) in [
        ("alu_top.oas", alu_oas(), &["clk", "instr", "zero_flag"][..]),
        (
            "sample_chip.gds",
            sample_gds(),
            &["VDD", "VSS", "IN", "OUT"][..],
        ),
    ] {
        let mut cam = Camera::default();
        cam.fit_to(phys.bounds, f64::from(area.width), f64::from(area.height));
        let view = cam.viewport_aabb(f64::from(area.width), f64::from(area.height));
        let scene = phys.query_viewport(view, cam.zoom, None, None);
        let die = scene.die_map.as_ref().expect("real DieMap");
        assert!(
            die_blend(die.bounds, &cam, area) > 0.35,
            "{name}: fit zoom is in optical die band"
        );

        let hb_text = |scene: &Scene, cam: &Camera, ctx: FrameContext| -> String {
            let mut buf = Buffer::empty(area);
            HalfBlockSurface::default().render(scene, cam, None, area, &mut buf, ctx);
            rect_rows(&buf, area).join("\n")
        };

        let optical_auto = FrameContext {
            die_view: true,
            label_mode: LabelMode::Auto,
            ..FrameContext::default()
        };
        let suppressed = hb_text(&scene, &cam, optical_auto);
        for tok in expected_texts {
            assert!(
                !suppressed.contains(tok),
                "{name}: optical die Auto must suppress TEXT `{tok}`\n{suppressed}"
            );
        }

        // Restoration #1: `T -> All` shows physical TEXT even over optical die.
        let optical_all = FrameContext {
            die_view: true,
            label_mode: LabelMode::All,
            ..FrameContext::default()
        };
        let shown_all = hb_text(&scene, &cam, optical_all);
        assert!(
            expected_texts.iter().any(|tok| shown_all.contains(tok)),
            "{name}: LabelMode::All restores TEXT over optical die\n{shown_all}"
        );

        // Raster agrees: Auto (suppressed) differs from All (restored) over the same optical die.
        let img_auto =
            rasterize_scene_with_context(&scene, &cam, None, area, (6, 12), optical_auto)
                .to_rgba8();
        let img_all =
            rasterize_scene_with_context(&scene, &cam, None, area, (6, 12), optical_all).to_rgba8();
        assert_ne!(
            img_auto.as_raw(),
            img_all.as_raw(),
            "{name}: raster optical Auto vs All differs when TEXT is suppressed vs drawn"
        );

        // Restoration #2: `D` CAD (`die_view: false`) restores physical TEXT in Auto.
        let cad_auto = FrameContext {
            die_view: false,
            label_mode: LabelMode::Auto,
            ..FrameContext::default()
        };
        let shown_cad = hb_text(&scene, &cam, cad_auto);
        assert!(
            expected_texts.iter().any(|tok| shown_cad.contains(tok)),
            "{name}: CAD mode (die_view=false) restores TEXT in Auto\n{shown_cad}"
        );

        // Restoration #3: Zooming in until `die_blend == 0.0` restores physical TEXT in Auto.
        let mut zoomed = cam;
        while die_blend(die.bounds, &zoomed, area) > 0.0 {
            zoomed.zoom_at(
                1.5,
                f64::from(area.width) * 0.5,
                f64::from(area.height) * 0.5,
            );
        }
        // Center directly on the first physical TEXT label at the zoomed scale.
        let (first_pos, first_tok) = scene
            .items
            .iter()
            .find_map(|i| match &i.primitive {
                Primitive::Label { pos, text, .. } if expected_texts.contains(&text.as_str()) => {
                    Some((*pos, text.clone()))
                }
                _ => None,
            })
            .unwrap();
        zoomed.offset_x = first_pos.x - f64::from(area.width) * 0.5 / zoomed.zoom;
        zoomed.offset_y = first_pos.y - f64::from(area.height) * 0.5 / zoomed.zoom;
        let zview = zoomed.viewport_aabb(f64::from(area.width), f64::from(area.height));
        let zscene = phys.query_viewport(zview, zoomed.zoom, None, None);
        let shown_zoom = hb_text(&zscene, &zoomed, optical_auto);
        assert!(
            shown_zoom.contains(first_tok.as_str()),
            "{name}: zoomed-in die_blend==0.0 restores TEXT `{first_tok}`\n{shown_zoom}"
        );
    }
}

// ---------------------------------------------------------------------------
// (c) Overlay priority, Split Port -> Net promotion, multi-layer DEF + PORT
// ---------------------------------------------------------------------------

#[test]
fn overlay_priority_split_port_to_net_and_multilayer_def_port_filters() {
    // 1. Overlay priority & native warning colors on `alu_icc2.def` + `alu_drc.rve` + `alu_timing.rpt`.
    let syn_design = LoadConfig {
        paths: vec![fixture("fixtures/synopsys/alu_syn.vg")],
        lib: vec![fixture("fixtures/synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let phys = icc2_def();
    let xprobe = CrossProbeMap::build(&syn_design, syn_design.primary_top().unwrap(), &phys);
    let mut app = App::new_layout(phys, Some((syn_design, xprobe)));
    app.set_sta(StaBundle {
        timing: Some(load_timing(&fixture("fixtures/synopsys/alu_timing.rpt")).unwrap()),
        sdc: Some(load_sdc(&fixture("fixtures/synopsys/alu.sdc")).unwrap()),
        sdf: None,
    });
    app.set_drc(load_drc(&fixture("fixtures/synopsys/alu_drc.rve")).unwrap());
    let mut term = Terminal::new(TestBackend::new(160, 46)).unwrap();
    draw(&mut app, &mut term);

    // Jump to DRC violation (`)`): creates DRC overlay label; select an unrelated cell and
    // verify the overlay label renders with its native (un-dimmed) color on BoxSurface.
    assert!(press(&mut app, ')'));
    draw(&mut app, &mut term);
    let overlay_label = app
        .right
        .scene
        .items
        .iter()
        .find_map(|i| match &i.primitive {
            Primitive::Label {
                pos, text, color, ..
            } if i.layer.is_overlay() && !text.trim().is_empty() => {
                Some((*pos, text.clone(), *color))
            }
            _ => None,
        })
        .expect("DRC/STA overlay label present");
    let area = Rect::new(0, 0, 80, 30);
    let cam = Camera {
        offset_x: overlay_label.0.x - 40.0,
        offset_y: overlay_label.0.y - 15.0,
        zoom: 1.0,
    };
    let mut buf = Buffer::empty(area);
    render_box(
        &app.right.scene,
        &cam,
        Some(DesignRef::PhysicalCell(999_999)),
        area,
        &mut buf,
    );
    let want_fg = Color::Rgb(overlay_label.2.r, overlay_label.2.g, overlay_label.2.b);
    let has_native_overlay = (0..area.height)
        .flat_map(|y| (0..area.width).map(move |x| (x, y)))
        .any(|p| buf[p].fg == want_fg && buf[p].symbol() != " ");
    assert!(
        has_native_overlay,
        "overlay label `{}` keeps native warning color {want_fg:?} even while another cell is selected",
        overlay_label.1
    );

    // 2. Split `Port -> Net` promotion on `02_alu_hier.v` + `alu_sky130.def` (`zero_flag`).
    let rtl = load_verilog("fixtures/verilog/02_alu_hier.v");
    let top_id = rtl.primary_top().unwrap();
    let zero_port = rtl
        .module(top_id)
        .find_port("zero_flag")
        .expect("zero_flag port");
    let sky = sky130_def();
    let xp = CrossProbeMap::build(&rtl, top_id, &sky);
    let mut split_app = App::new_layout(sky, Some((rtl, xp)));
    let mut split_term = Terminal::new(TestBackend::new(160, 44)).unwrap();
    draw(&mut split_app, &mut split_term);
    // Select schematic `zero_flag` port on the left and press `c` to center the right
    // layout pane on it (`zero_flag` sits at x=80 on the right die edge). Verify it
    // promotes to HIGHLIGHT bold on the right pane even over the default Auto optical die view!
    split_app.selected = Some(DesignRef::Port(top_id, zero_port));
    assert!(press(&mut split_app, 'c'));
    let split_buf = draw(&mut split_app, &mut split_term);
    let right_area = split_app.right_canvas();
    let mut highlighted_zero = false;
    for y in right_area.y..right_area.y + right_area.height {
        let row: String = (right_area.x..right_area.x + right_area.width)
            .map(|x| split_buf[(x, y)].symbol())
            .collect();
        if let Some(byte_idx) = row.find("zero_flag") {
            let col_off = row[..byte_idx].chars().count() as u16;
            let cell = &split_buf[(right_area.x + col_off, y)];
            if cell.fg == HIGHLIGHT && cell.modifier.contains(Modifier::BOLD) {
                highlighted_zero = true;
                break;
            }
        }
    }
    assert!(
        highlighted_zero,
        "Split Port->Net selection promotes right-pane `zero_flag` label to HIGHLIGHT bold"
    );

    // 3. Multi-layer DEF `+ PORT` preservation across layer filters (Box render & SVG).
    let def_text = "DESIGN ml_port ;\nUNITS DISTANCE MICRONS 1000 ;\nPINS 1 ;\n\
        - m_pin + NET m_pin + PORT + LAYER met1 ( 0 0 ) ( 2000 2000 ) + LAYER met3 ( 0 4000 ) ( 2000 6000 )\n\
        \x20 + PLACED ( 20000 20000 ) N ;\n\
        END PINS\nEND DESIGN\n";
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("v3_e2e_multilayer_port.def");
    fs::write(&tmp, def_text).unwrap();
    let mut ml = load_def(&tmp, None, PdkPreset::Sky130).unwrap();
    fs::remove_file(&tmp).unwrap();

    let count_in_box = |layout: &PhysicalLayout| -> usize {
        let scene = layout.query_viewport(layout.bounds, 1.0, None, None);
        let box_area = Rect::new(0, 0, 60, 20);
        let mut cam = Camera::default();
        cam.fit_to(layout.bounds, 60.0, 20.0);
        let mut b = Buffer::empty(box_area);
        render_box(&scene, &cam, None, box_area, &mut b);
        rect_rows(&b, box_area).join("\n").matches("m_pin").count()
    };
    let count_in_svg = |layout: &PhysicalLayout, filter: Option<&[String]>| -> usize {
        let scene = layout.export_scene(filter).unwrap();
        export_svg(&scene, SvgTheme::Dark)
            .matches(">m_pin<")
            .count()
    };

    assert_eq!(count_in_box(&ml), 1, "both layers on -> 1 label in Box");
    assert_eq!(
        count_in_svg(&ml, None),
        1,
        "both layers on -> 1 label in SVG"
    );

    ml.layers
        .iter_mut()
        .find(|l| l.name == "met1")
        .unwrap()
        .visible = false;
    assert_eq!(count_in_box(&ml), 1, "met1 off, met3 on -> 1 label in Box");
    assert_eq!(
        count_in_svg(&ml, Some(&["met3".to_string()])),
        1,
        "met3 only -> 1 label in SVG"
    );

    ml.layers
        .iter_mut()
        .find(|l| l.name == "met3")
        .unwrap()
        .visible = false;
    assert_eq!(count_in_box(&ml), 0, "both layers off -> 0 labels in Box");
    assert_eq!(
        count_in_svg(&ml, Some(&[])),
        0,
        "empty filter -> 0 labels in SVG"
    );
}

// ---------------------------------------------------------------------------
// (d) Raster `'…'` glyph, cell-confined dark pill & Kitty cache (T / D / interactive)
// ---------------------------------------------------------------------------

#[test]
fn raster_ellipsis_confined_pill_and_kitty_cache_on_t_d_interactive() {
    // 1. Real truncated `"u_dec : d…"` in rasterize_scene_with_context at zoom = 0.53.
    let design = load_verilog("fixtures/verilog/02_alu_hier.v");
    let top = design.find_module("alu_top").unwrap();
    let sch_scene = sililand::schematic::layout_module(&design, top);
    let area = Rect::new(0, 0, 54, 36);
    let (fw, fh) = (8u16, 16u16);
    let cam = Camera {
        offset_x: 32.5 - 27.0 / 0.53,
        offset_y: 6.0 - 18.0 / 0.53,
        zoom: 0.53,
    };
    let img_auto = rasterize_scene_with_context(
        &sch_scene,
        &cam,
        None,
        area,
        (fw, fh),
        FrameContext {
            label_mode: LabelMode::Auto,
            ..FrameContext::default()
        },
    )
    .to_rgba8();
    let img_off = rasterize_scene_with_context(
        &sch_scene,
        &cam,
        None,
        area,
        (fw, fh),
        FrameContext {
            label_mode: LabelMode::Off,
            ..FrameContext::default()
        },
    )
    .to_rgba8();
    // Cell (col=31, row=15) holds the `'…'` of `"u_dec : d…"` (cols 22..32 on row 15).
    let ellipsis_diff = (31 * u32::from(fw)..32 * u32::from(fw))
        .flat_map(|x| (15 * u32::from(fh)..16 * u32::from(fh)).map(move |y| (x, y)))
        .filter(|&(x, y)| img_auto.get_pixel(x, y) != img_off.get_pixel(x, y))
        .count();
    assert!(
        ellipsis_diff > 0,
        "raster drew `'…'` glyph in cell (31, 15) on truncated u_dec title"
    );

    // 2. Confined dark pill: darkens label cells over a bright fill, leaves adjacent cells untouched.
    let mut pill_scene = Scene::new(sililand::ir::ModuleId(0), "pill");
    let bright = Rgba::rgb(210, 210, 210);
    pill_scene.push(SceneItem {
        layer: LayerId::BLOCKS,
        design_ref: None,
        primitive: Primitive::Rect {
            min: Point::new(0.0, 0.0),
            max: Point::new(12.0, 6.0),
            fill: Some(bright),
            stroke: bright,
            double_border: false,
        },
    });
    pill_scene.push(SceneItem {
        layer: LayerId::LABELS,
        design_ref: None,
        primitive: Primitive::Label {
            pos: Point::new(4.0, 3.0),
            text: "AB".into(),
            anchor: sililand::scene::Anchor::Left,
            color: Rgba::rgb(255, 255, 255),
        },
    });
    let p_area = Rect::new(0, 0, 12, 6);
    let with_lbl = rasterize_scene_with_context(
        &pill_scene,
        &Camera::default(),
        None,
        p_area,
        (fw, fh),
        FrameContext::default(),
    )
    .to_rgba8();
    let without_lbl = rasterize_scene_with_context(
        &pill_scene,
        &Camera::default(),
        None,
        p_area,
        (fw, fh),
        FrameContext {
            label_mode: LabelMode::Off,
            ..FrameContext::default()
        },
    )
    .to_rgba8();
    // Inside label cell (4, 3): top-left pixel (32, 48) is darkened by the pill.
    assert!(
        with_lbl.get_pixel(32, 48).0[0] < without_lbl.get_pixel(32, 48).0[0],
        "dark pill lowers luminance inside label cell"
    );
    // 1 px outside left/right/top/bottom of [32..48) x [48..64): identical pixel-for-pixel!
    for (x, y) in [(31, 56), (48, 56), (40, 47), (40, 64)] {
        assert_eq!(
            with_lbl.get_pixel(x, y),
            without_lbl.get_pixel(x, y),
            "pill must not bleed outside label cell rect at ({x}, {y})"
        );
    }

    // 3. Kitty GfxSurface cache: invalidates on T (`label_mode`) and D (`die_view`), hits on `interactive`.
    let caps = TerminalCaps {
        in_tmux: false,
        kitty: true,
        sixel: false,
        picker: Some(Picker::halfblocks()),
    };
    let mut kitty = create_surface(SurfaceKind::Kitty, &caps).unwrap();
    let sends = |s: &mut dyn RenderSurface, ctx: FrameContext| -> bool {
        let mut buf = Buffer::empty(p_area);
        s.render(&pill_scene, &Camera::default(), None, p_area, &mut buf, ctx);
        (0..p_area.height)
            .flat_map(|y| (0..p_area.width).map(move |x| (x, y)))
            .any(|p| buf[p].symbol().contains("a=T"))
    };
    let base = FrameContext {
        scene_gen: 1,
        obscured: false,
        interactive: true,
        die_view: true,
        label_mode: LabelMode::Auto,
    };
    assert!(
        sends(kitty.as_mut(), base),
        "initial interactive frame sends"
    );
    assert!(
        !sends(
            kitty.as_mut(),
            FrameContext {
                interactive: false,
                ..base
            }
        ),
        "settling (interactive true -> false) is a cache hit"
    );
    assert!(
        sends(
            kitty.as_mut(),
            FrameContext {
                interactive: false,
                label_mode: LabelMode::Off,
                ..base
            }
        ),
        "T toggle invalidates Kitty cache"
    );
    assert!(
        sends(
            kitty.as_mut(),
            FrameContext {
                interactive: false,
                die_view: false,
                label_mode: LabelMode::Off,
                ..base
            }
        ),
        "D toggle invalidates Kitty cache"
    );
}
