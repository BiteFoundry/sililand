use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui_image::picker::Picker;
use sililand::ir::{DesignRef, GateKind, InstanceId, ModuleId, NetId};
use sililand::render::{
    BoxSurface, BrailleSurface, FrameContext, GfxSurface, HalfBlockSurface, LabelMode,
    MinimapCache, RenderSurface, SurfaceArg, SurfaceKind, TerminalCaps, TerminalEnv,
    available_surfaces, create_surface, rasterize_scene, rasterize_scene_with_context,
    render_minimap, resolve_surface,
};
use sililand::scene::{
    Anchor, Camera, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem, SymbolData,
};

const BLOCK: Rgba = Rgba::rgb(120, 190, 255);
const BUS: Rgba = Rgba::rgb(250, 200, 90);
const WIRE: Rgba = Rgba::rgb(140, 220, 160);
const PORT: Rgba = Rgba::rgb(240, 140, 210);
const TEXT: Rgba = Rgba::rgb(230, 235, 245);
const GATE: Rgba = Rgba::rgb(110, 220, 210);
const FILL: Rgba = Rgba::rgb(20, 30, 45);
const YELLOW: Color = Color::Rgb(255, 214, 0);
const BACKGROUND: Rgba = Rgba::rgb(14, 16, 22);
/// A bright fill, like metal under the optical die view.
const METAL: Rgba = Rgba::rgb(200, 190, 120);

const U_DEC: DesignRef = DesignRef::Instance(ModuleId(0), InstanceId(0));
const U_ALU: DesignRef = DesignRef::Instance(ModuleId(0), InstanceId(1));
const G_MUX: DesignRef = DesignRef::Instance(ModuleId(0), InstanceId(2));
const DATA: DesignRef = DesignRef::Net(ModuleId(0), NetId(0));
const CTRL: DesignRef = DesignRef::Net(ModuleId(0), NetId(1));

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn rgb(c: Rgba) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

fn dim(c: Rgba) -> Color {
    Color::Rgb(c.r / 3, c.g / 3, c.b / 3)
}

fn item(layer: LayerId, design_ref: Option<DesignRef>, primitive: Primitive) -> SceneItem {
    SceneItem {
        layer,
        design_ref,
        primitive,
    }
}

fn block(min: Point, max: Point, double: bool, fill: Option<Rgba>, r: DesignRef) -> SceneItem {
    let primitive = Primitive::Rect {
        min,
        max,
        fill,
        stroke: BLOCK,
        double_border: double,
    };
    item(LayerId::BLOCKS, Some(r), primitive)
}

fn wire(points: &[Point], is_bus: bool, r: DesignRef) -> SceneItem {
    let (layer, stroke) = if is_bus {
        (LayerId::BUSES, BUS)
    } else {
        (LayerId::WIRES, WIRE)
    };
    let points = points.to_vec();
    item(
        layer,
        Some(r),
        Primitive::Polyline {
            points,
            is_bus,
            stroke,
        },
    )
}

fn label(pos: Point, text: &str, anchor: Anchor) -> SceneItem {
    let primitive = Primitive::Label {
        pos,
        text: text.into(),
        anchor,
        color: TEXT,
    };
    item(LayerId::LABELS, None, primitive)
}

fn gate(kind: GateKind, min: Point, max: Point, left: &[f64], right: &[f64], id: u32) -> SceneItem {
    let primitive = Primitive::Symbol(Box::new(SymbolData {
        min,
        max,
        kind,
        pin_ys_left: left.to_vec(),
        pin_ys_right: right.to_vec(),
        stroke: GATE,
        fill: None,
    }));
    item(
        LayerId::BLOCKS,
        Some(DesignRef::Instance(ModuleId(0), InstanceId(id))),
        primitive,
    )
}

/// Blocks joined by a bus and a wire, markers, labels and five gate kinds.
fn fixture() -> Scene {
    let mut scene = Scene::new(ModuleId(0), "top");
    scene.push(block(p(2.0, 1.0), p(12.0, 5.0), false, None, U_DEC));
    scene.push(block(p(40.0, 1.0), p(52.0, 6.0), true, Some(FILL), U_ALU));
    scene.push(wire(&[p(12.0, 3.0), p(40.0, 3.0)], true, DATA));
    let ctrl = [p(7.0, 5.0), p(7.0, 15.0), p(46.0, 15.0), p(46.0, 6.0)];
    scene.push(wire(&ctrl, false, CTRL));
    for (pos, kind) in [
        (p(20.0, 15.0), MarkerKind::Junction),
        (p(39.0, 3.0), MarkerKind::ArrowRight),
        (p(3.0, 18.0), MarkerKind::PortIn),
    ] {
        let primitive = Primitive::Marker {
            pos,
            kind,
            color: PORT,
        };
        scene.push(item(LayerId::PORTS, None, primitive));
    }
    scene.push(label(p(7.0, 3.0), "u_dec", Anchor::Center));
    scene.push(label(p(46.0, 3.0), "u_alu", Anchor::Center));
    scene.push(gate(
        GateKind::Mux,
        p(14.0, 7.0),
        p(20.0, 12.0),
        &[8.0, 11.0],
        &[9.0],
        2,
    ));
    scene.push(gate(
        GateKind::And,
        p(22.0, 7.0),
        p(28.0, 11.0),
        &[8.0, 10.0],
        &[9.0],
        3,
    ));
    scene.push(gate(
        GateKind::Or,
        p(30.0, 7.0),
        p(36.0, 11.0),
        &[8.0, 10.0],
        &[9.0],
        4,
    ));
    scene.push(gate(
        GateKind::Not,
        p(22.0, 16.0),
        p(28.0, 19.0),
        &[17.0],
        &[17.0],
        5,
    ));
    scene.push(gate(
        GateKind::Dff,
        p(30.0, 16.0),
        p(36.0, 19.0),
        &[17.0, 18.0],
        &[17.0],
        6,
    ));
    scene
}

fn draw_ctx(
    surface: &mut dyn RenderSurface,
    scene: &Scene,
    camera: Camera,
    highlight: Option<DesignRef>,
    w: u16,
    h: u16,
    ctx: FrameContext,
) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            surface.render(scene, &camera, highlight, area, frame.buffer_mut(), ctx);
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

fn draw(
    surface: &mut dyn RenderSurface,
    scene: &Scene,
    camera: Camera,
    highlight: Option<DesignRef>,
    w: u16,
    h: u16,
) -> Buffer {
    draw_ctx(
        surface,
        scene,
        camera,
        highlight,
        w,
        h,
        FrameContext::default(),
    )
}

fn rows(buf: &Buffer) -> Vec<String> {
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

/// Cell symbols of row `y` for columns `x0..x1`.
fn span(buf: &Buffer, y: u16, x0: u16, x1: u16) -> String {
    (x0..x1).map(|x| buf[(x, y)].symbol()).collect()
}

fn is_braille(symbol: &str) -> bool {
    symbol
        .chars()
        .next()
        .is_some_and(|c| ('\u{2801}'..='\u{28FF}').contains(&c))
}

fn cells_with_fg(buf: &Buffer, color: Color) -> Vec<(u16, u16)> {
    buf.area
        .positions()
        .filter(|&pos| buf[pos].fg == color && buf[pos].symbol() != " ")
        .map(|pos| (pos.x, pos.y))
        .collect()
}

#[test]
fn box_surface_shows_gate_symbol_text() {
    let buf = draw(
        &mut BoxSurface::default(),
        &fixture(),
        Camera::default(),
        None,
        60,
        20,
    );
    let text = rows(&buf).join("\n");
    for symbol in ["MUX", "&", "≥1", "~", "DFF"] {
        assert!(text.contains(symbol), "{symbol} missing:\n{text}");
    }
    // Centred between the Mux borders (x 14..=20) on the middle row.
    assert_eq!(span(&buf, 9, 16, 19), "MUX");
}

#[test]
fn box_gate_text_is_cut_to_fit_inside_narrow_symbols() {
    let mut scene = Scene::new(ModuleId(0), "narrow");
    scene.push(gate(GateKind::Mux, p(2.0, 1.0), p(5.0, 4.0), &[], &[], 2));
    let buf = draw(
        &mut BoxSurface::default(),
        &scene,
        Camera::default(),
        Some(G_MUX),
        10,
        6,
    );
    assert_eq!(span(&buf, 2, 0, 6), "  │MU│");
    assert_eq!(buf[(3, 2)].fg, YELLOW);
    assert!(buf[(3, 2)].modifier.contains(Modifier::BOLD));
}

#[test]
fn braille_surface_draws_dots_labels_and_gate_text() {
    let buf = draw(
        &mut BrailleSurface::default(),
        &fixture(),
        Camera::default(),
        None,
        60,
        20,
    );
    let dots = buf
        .content()
        .iter()
        .filter(|c| is_braille(c.symbol()))
        .count();
    assert!(dots > 100, "only {dots} braille cells");
    let text = rows(&buf).join("\n");
    for s in ["u_dec", "u_alu", "MUX", "DFF", "≥1", "&", "~"] {
        assert!(text.contains(s), "{s} missing:\n{text}");
    }
    // Block border, bus, wire and port marker colours all show up.
    for c in [BLOCK, BUS, WIRE, PORT, GATE] {
        assert!(!cells_with_fg(&buf, rgb(c)).is_empty(), "no cell in {c:?}");
    }
}

#[test]
fn braille_lead_ins_join_pins_to_the_curved_or_outline() {
    let with_pins = draw(
        &mut BrailleSurface::default(),
        &fixture(),
        Camera::default(),
        None,
        60,
        20,
    );
    // The OR back curve sits right of x=31 at y=8; only the lead-in from the
    // left edge (x=30) puts dots into cell (30, 8).
    assert!(is_braille(with_pins[(30, 8)].symbol()));
    assert_eq!(with_pins[(30, 9)].symbol(), " ");

    let mut scene = Scene::new(ModuleId(0), "no pins");
    scene.push(gate(GateKind::Or, p(30.0, 7.0), p(36.0, 11.0), &[], &[], 4));
    let without = draw(
        &mut BrailleSurface::default(),
        &scene,
        Camera::default(),
        None,
        60,
        20,
    );
    assert_eq!(without[(30, 8)].symbol(), " ");
}

#[test]
fn braille_highlight_brightens_the_target_and_dims_the_rest() {
    let buf = draw(
        &mut BrailleSurface::default(),
        &fixture(),
        Camera::default(),
        Some(G_MUX),
        60,
        20,
    );
    let mux_corner = &buf[(14, 7)];
    assert!(is_braille(mux_corner.symbol()));
    assert_eq!(mux_corner.fg, YELLOW);
    assert!(mux_corner.modifier.contains(Modifier::BOLD));
    assert_eq!(buf[(2, 1)].fg, dim(BLOCK));
    assert!(!buf[(2, 1)].modifier.contains(Modifier::BOLD));
}

#[test]
fn braille_hidden_layers_are_not_drawn() {
    let mut scene = fixture();
    let before = draw(
        &mut BrailleSurface::default(),
        &scene,
        Camera::default(),
        None,
        60,
        20,
    );
    assert!(!cells_with_fg(&before, rgb(BUS)).is_empty());
    scene.toggle_layer(LayerId::BUSES.index());
    let after = draw(
        &mut BrailleSurface::default(),
        &scene,
        Camera::default(),
        None,
        60,
        20,
    );
    assert!(cells_with_fg(&after, rgb(BUS)).is_empty());
}

#[test]
fn halfblock_surface_encodes_pixel_pairs_and_blends_fills() {
    let buf = draw(
        &mut HalfBlockSurface::default(),
        &fixture(),
        Camera::default(),
        None,
        60,
        20,
    );
    let pairs = buf
        .content()
        .iter()
        .filter(|c| c.symbol() == "▀" || c.symbol() == " ")
        .count();
    assert!(pairs > 60 * 20 - 40, "{pairs} pixel-pair cells");
    // Inside the filled double-bordered block both pixels are the fill.
    assert_eq!(buf[(42, 4)].symbol(), " ");
    assert_eq!(halfblock_pixels(&buf, (42, 4)), (rgb(FILL), rgb(FILL)));
    // Empty canvas is the dark background.
    assert_eq!(
        halfblock_pixels(&buf, (58, 19)),
        (rgb(BACKGROUND), rgb(BACKGROUND))
    );
    // The top edge of u_dec lights only the upper pixel of its cells.
    assert_eq!(buf[(5, 1)].symbol(), "▀");
    assert_eq!(
        halfblock_pixels(&buf, (5, 1)),
        (rgb(BLOCK), rgb(BACKGROUND))
    );
    // The bus is two dots thick, so both pixels of its row are the bus.
    assert_eq!(buf[(20, 3)].symbol(), " ");
    assert_eq!(halfblock_pixels(&buf, (20, 3)), (rgb(BUS), rgb(BUS)));
    // Labels overlay the cell layer.
    assert!(rows(&buf)[3].contains("u_alu"));
}

#[test]
fn halfblock_highlight_and_hidden_layers() {
    let mut scene = fixture();
    let buf = draw(
        &mut HalfBlockSurface::default(),
        &scene,
        Camera::default(),
        Some(U_ALU),
        60,
        20,
    );
    assert_eq!(halfblock_pixels(&buf, (40, 2)), (YELLOW, YELLOW));
    // A highlighted block keeps its fill; other items are dimmed.
    assert_eq!(buf[(42, 4)].bg, rgb(FILL));
    assert_eq!(halfblock_pixels(&buf, (2, 2)), (dim(BLOCK), dim(BLOCK)));

    scene.toggle_layer(LayerId::BLOCKS.index());
    let hidden = draw(
        &mut HalfBlockSurface::default(),
        &scene,
        Camera::default(),
        None,
        60,
        20,
    );
    assert_eq!(hidden[(42, 4)].bg, rgb(BACKGROUND));
    assert_eq!(
        halfblock_pixels(&hidden, (40, 2)),
        (rgb(BACKGROUND), rgb(BACKGROUND))
    );
}

#[test]
fn halfblock_labels_sit_on_the_background_only_in_their_own_cells() {
    let mut scene = Scene::new(ModuleId(0), "metal");
    scene.push(block(p(0.0, 0.0), p(20.0, 8.0), false, Some(METAL), U_ALU));
    scene.push(label(p(5.0, 4.0), "ab", Anchor::Left));
    scene.push(label(p(5.0, 6.0), "  ", Anchor::Left));
    let buf = draw(
        &mut HalfBlockSurface::default(),
        &scene,
        Camera::default(),
        None,
        24,
        10,
    );
    assert_eq!(span(&buf, 4, 5, 7), "ab");
    for x in [5, 6] {
        assert_eq!(
            (buf[(x, 4)].fg, buf[(x, 4)].bg),
            (rgb(TEXT), rgb(BACKGROUND))
        );
    }
    // The cells around the label, and under a whitespace-only one, keep the metal.
    for pos in [(4, 4), (7, 4), (5, 3), (6, 5), (5, 6), (6, 6)] {
        assert_eq!(
            halfblock_pixels(&buf, pos),
            (rgb(METAL), rgb(METAL)),
            "{pos:?}"
        );
    }
}

#[test]
fn halfblock_leaves_nothing_of_the_last_frame_in_a_reused_buffer() {
    let area = Rect::new(0, 0, 60, 20);
    let empty = Scene::new(ModuleId(0), "empty");
    let mut surface = HalfBlockSurface::default();
    let mut reused = Buffer::empty(area);
    surface.render(
        &fixture(),
        &Camera::default(),
        Some(U_ALU),
        area,
        &mut reused,
        FrameContext::default(),
    );
    surface.render(
        &empty,
        &Camera::default(),
        None,
        area,
        &mut reused,
        FrameContext::default(),
    );
    let mut fresh = Buffer::empty(area);
    HalfBlockSurface::default().render(
        &empty,
        &Camera::default(),
        None,
        area,
        &mut fresh,
        FrameContext::default(),
    );
    assert_eq!(reused, fresh);
}

/// The fixture plus a filled polygon, a filled gate and a filled Via marker:
/// each runs `Pen::fill` (Braille fills markers only).
fn filled_fixture() -> Scene {
    let mut scene = fixture();
    let triangle = Primitive::Polygon {
        points: vec![p(2.0, 8.0), p(11.0, 9.0), p(5.0, 14.0)],
        fill: Some(FILL),
        stroke: BLOCK,
    };
    scene.push(item(LayerId::BLOCKS, Some(U_DEC), triangle));
    let xor = Primitive::Symbol(Box::new(SymbolData {
        min: p(40.0, 9.0),
        max: p(46.0, 13.0),
        kind: GateKind::Xor,
        pin_ys_left: vec![10.0, 12.0],
        pin_ys_right: vec![11.0],
        stroke: GATE,
        fill: Some(FILL),
    }));
    scene.push(item(LayerId::BLOCKS, Some(G_MUX), xor));
    let via = Primitive::Marker {
        pos: p(50.0, 15.0),
        kind: MarkerKind::Via,
        color: PORT,
    };
    scene.push(item(LayerId::PORTS, None, via));
    scene
}

#[test]
fn pixel_surfaces_redraw_a_frame_alike_after_reusing_their_buffers() {
    let scene = filled_fixture();
    let zoomed = Camera {
        offset_x: 30.0,
        offset_y: 5.0,
        zoom: 4.0,
    };
    let caps = TerminalCaps::default();
    for kind in [SurfaceKind::HalfBlock, SurfaceKind::Braille] {
        let mut reused = create_surface(kind, &caps).unwrap();
        let first = draw(reused.as_mut(), &scene, Camera::default(), None, 60, 20);
        // A zoomed-in frame grows the fill buffers past what the first needed.
        draw(reused.as_mut(), &scene, zoomed, Some(U_ALU), 60, 20);
        let again = draw(reused.as_mut(), &scene, Camera::default(), None, 60, 20);
        let mut fresh = create_surface(kind, &caps).unwrap();
        let fresh = draw(fresh.as_mut(), &scene, Camera::default(), None, 60, 20);
        assert_eq!(first, again, "{kind:?}");
        assert_eq!(again, fresh, "{kind:?}");
        if kind == SurfaceKind::HalfBlock {
            // Inside the triangle both pixels are its fill.
            assert_eq!(halfblock_pixels(&first, (5, 10)), (rgb(FILL), rgb(FILL)));
        } else {
            assert!(is_braille(first[(50, 15)].symbol()), "no Via dots");
        }
    }
}

#[test]
fn every_text_surface_puts_an_item_in_the_same_cell() {
    let scene = fixture();
    let camera = Camera {
        offset_x: 3.3,
        offset_y: -1.7,
        zoom: 1.5,
    };
    let (sx, sy) = camera.world_to_screen(p(40.0, 1.0));
    let corner = (sx.floor() as u16, sy.floor() as u16);
    // The cell the camera maps the click to resolves to the block.
    let click = camera.screen_to_world(sx.floor() + 0.75, sy.floor() + 0.75);
    assert_eq!(scene.hit_test(click, 0.5), Some(U_ALU));
    let surfaces: [&mut dyn RenderSurface; 3] = [
        &mut BoxSurface::default(),
        &mut BrailleSurface::default(),
        &mut HalfBlockSurface::default(),
    ];
    for surface in surfaces {
        let buf = draw(surface, &scene, camera, Some(U_ALU), 80, 30);
        let cell = &buf[corner];
        assert!(
            cell.fg == YELLOW || cell.bg == YELLOW,
            "{:?}: corner cell {corner:?} is {cell:?}",
            surface.kind()
        );
    }
}

/// The fixture without its labels.
fn unlabelled_fixture() -> Scene {
    let mut scene = Scene::new(ModuleId(0), "top");
    for item in fixture().items {
        if !matches!(item.primitive, Primitive::Label { .. }) {
            scene.push(item);
        }
    }
    scene
}

#[test]
fn label_mode_off_hides_every_label_on_every_surface() {
    let (scene, bare) = (fixture(), unlabelled_fixture());
    let off = FrameContext {
        label_mode: LabelMode::Off,
        ..FrameContext::default()
    };
    let all = caps(false, true, false);
    for kind in [
        SurfaceKind::Box,
        SurfaceKind::Braille,
        SurfaceKind::HalfBlock,
        SurfaceKind::Kitty,
    ] {
        let mut surface = create_surface(kind, &all).unwrap();
        let s = surface.as_mut();
        let labelled = draw(s, &scene, Camera::default(), None, 60, 20);
        let hidden = draw_ctx(s, &scene, Camera::default(), None, 60, 20, off);
        let none = draw(s, &bare, Camera::default(), None, 60, 20);
        // Not assert_eq: a Kitty mismatch would print the whole encoded image.
        assert!(hidden == none, "{kind:?} draws a label under Off");
        assert!(labelled != none, "{kind:?} draws no label under Auto");
    }
}

/// The (top, bottom) pixels of a Half-block cell: `▀` shows the top one
/// as foreground over the bottom one, a space shows one colour as background.
fn halfblock_pixels(buf: &Buffer, pos: (u16, u16)) -> (Color, Color) {
    let cell = &buf[pos];
    match cell.symbol() {
        "▀" => (cell.fg, cell.bg),
        " " => (cell.bg, cell.bg),
        other => panic!("cell {pos:?} shows {other:?}, not a pixel pair"),
    }
}

/// Dots of a Half-block buffer in `color`: each cell is a top and a bottom
/// dot.
fn halfblock_dots(buf: &Buffer, color: Color) -> Vec<(i32, i32)> {
    let mut dots: Vec<(i32, i32)> = buf
        .area
        .positions()
        .flat_map(|pos| {
            let (x, y) = (i32::from(pos.x), 2 * i32::from(pos.y));
            let (top, bottom) = halfblock_pixels(buf, (pos.x, pos.y));
            [
                (top == color).then_some((x, y)),
                (bottom == color).then_some((x, y + 1)),
            ]
        })
        .flatten()
        .collect();
    dots.sort_unstable();
    dots
}

#[test]
fn zoomed_in_diagonal_keeps_its_slope_through_the_screen() {
    // At zoom 1e8 both ends lie 3e9 dots off-screen, past i32. Across the
    // 40 x 40 Half-block dots the line runs y = 10.25 + x / 2.
    let ends = [p(-30.0, -7.5 + 5.125e-8), p(30.0, 7.5 + 5.125e-8)];
    let camera = Camera {
        offset_x: 0.0,
        offset_y: 0.0,
        zoom: 1e8,
    };
    let dots = |is_bus: bool| {
        let mut scene = Scene::new(ModuleId(0), "zoomed");
        scene.push(wire(&ends, is_bus, DATA));
        let buf = draw(
            &mut HalfBlockSurface::default(),
            &scene,
            camera,
            None,
            40,
            20,
        );
        halfblock_dots(&buf, rgb(if is_bus { BUS } else { WIRE }))
    };

    let thin = dots(false);
    let mut columns: Vec<i32> = thin.iter().map(|&(x, _)| x).collect();
    columns.dedup();
    assert_eq!(columns, (0..40).collect::<Vec<_>>(), "{thin:?}");
    for &(x, y) in &thin {
        let on_line = 10.25 + (f64::from(x) + 0.5) / 2.0;
        assert!(
            (f64::from(y) + 0.5 - on_line).abs() <= 1.0,
            "dot ({x}, {y}) off the line in {thin:?}"
        );
    }
    // A bus adds the same line one dot below.
    let mut bus: Vec<(i32, i32)> = thin
        .iter()
        .flat_map(|&(x, y)| [(x, y), (x, y + 1)])
        .collect();
    bus.sort_unstable();
    assert_eq!(dots(true), bus);
}

#[test]
fn inverted_rects_draw_like_their_normal_form() {
    let scene_of = |min: Point, max: Point, double: bool| {
        let mut scene = Scene::new(ModuleId(0), "rect");
        scene.push(block(min, max, double, None, U_ALU));
        scene
    };
    let normal = scene_of(p(2.0, 1.0), p(12.0, 6.0), true);
    let inverted = scene_of(p(12.0, 6.0), p(2.0, 1.0), true);
    let single = scene_of(p(2.0, 1.0), p(12.0, 6.0), false);
    let surfaces: [&mut dyn RenderSurface; 2] = [
        &mut BrailleSurface::default(),
        &mut HalfBlockSurface::default(),
    ];
    for surface in surfaces {
        let mut frame = |scene: &Scene| draw(surface, scene, Camera::default(), None, 20, 10);
        let (a, b, c) = (frame(&normal), frame(&inverted), frame(&single));
        assert_eq!(b, a);
        assert_ne!(a, c, "no inner border");
    }
    let area = Rect::new(0, 0, 20, 10);
    let raster =
        |scene: &Scene| rasterize_scene(scene, &Camera::default(), None, area, (8, 16)).to_rgba8();
    assert_eq!(raster(&inverted), raster(&normal));
    assert_ne!(raster(&normal), raster(&single), "no inner border");
}

#[test]
fn zoomed_out_raster_drops_a_double_border_that_would_turn_inside_out() {
    let area = Rect::new(0, 0, 20, 10);
    let camera = Camera {
        offset_x: 0.0,
        offset_y: 0.0,
        zoom: 0.1,
    };
    let raster = |max: Point, double: bool| {
        let mut scene = Scene::new(ModuleId(0), "zoomed out");
        scene.push(block(p(10.0, 10.0), max, double, None, U_ALU));
        rasterize_scene(&scene, &camera, None, area, (8, 16)).to_rgba8()
    };
    // 1.6 x 1.6 pixels, less than twice the ~3.4 pixel inset.
    assert_eq!(raster(p(12.0, 11.0), true), raster(p(12.0, 11.0), false));
    // 16 x 24 pixels keep their inner border.
    assert_ne!(raster(p(30.0, 25.0), true), raster(p(30.0, 25.0), false));
}

fn pixel(img: &image::RgbaImage, x: u32, y: u32) -> Rgba {
    let [r, g, b, a] = img.get_pixel(x, y).0;
    Rgba { r, g, b, a }
}

#[test]
fn rasterize_scene_fills_the_canvas_in_pixels() {
    let area = Rect::new(5, 2, 60, 20);
    let img = rasterize_scene(&fixture(), &Camera::default(), None, area, (8, 16)).to_rgba8();
    assert_eq!(img.dimensions(), (480, 320));
    let drawn = img.pixels().filter(|px| px.0 != [14, 16, 22, 255]).count();
    assert!(drawn > 2000, "{drawn} drawn pixels");
    assert!(img.pixels().all(|px| px.0[3] == 255));
}

#[test]
fn raster_draws_gate_outlines_and_lead_ins() {
    let area = Rect::new(0, 0, 60, 20);
    let img = rasterize_scene(&fixture(), &Camera::default(), None, area, (8, 16)).to_rgba8();
    // Mux left edge (x=14.9) and the tip of the AND curve (x=27.1, y=9).
    assert_ne!(pixel(&img, 119, 152), BACKGROUND);
    assert_ne!(pixel(&img, 216, 144), BACKGROUND);
    // Lead-in from the OR edge (x=30) toward its curved back at y=8.
    assert_ne!(pixel(&img, 244, 128), BACKGROUND);

    let mut scene = Scene::new(ModuleId(0), "no pins");
    scene.push(gate(GateKind::Or, p(30.0, 7.0), p(36.0, 11.0), &[], &[], 4));
    let bare = rasterize_scene(&scene, &Camera::default(), None, area, (8, 16)).to_rgba8();
    assert_eq!(pixel(&bare, 244, 128), BACKGROUND);
}

fn one_label(text: &str) -> image::RgbaImage {
    let mut scene = Scene::new(ModuleId(0), "label");
    scene.push(label(p(5.0, 5.0), text, Anchor::Left));
    let area = Rect::new(0, 0, 12, 8);
    rasterize_scene(&scene, &Camera::default(), None, area, (8, 16)).to_rgba8()
}

fn cell_pixels(img: &image::RgbaImage, cx: u32, cy: u32) -> Vec<Rgba> {
    (cy * 16..(cy + 1) * 16)
        .flat_map(|y| (cx * 8..(cx + 1) * 8).map(move |x| (x, y)))
        .map(|(x, y)| pixel(img, x, y))
        .collect()
}

#[test]
fn raster_labels_use_the_embedded_glyphs_with_question_mark_fallback() {
    let a = cell_pixels(&one_label("A"), 5, 5);
    let lit = a.iter().filter(|&&c| c == TEXT).count();
    assert!(lit >= 10, "{lit} text pixels for 'A'");
    let bus_width = one_label("[31:0]");
    for cx in 5..11 {
        assert!(cell_pixels(&bus_width, cx, 5).contains(&TEXT), "glyph {cx}");
    }
    assert_eq!(
        cell_pixels(&one_label("é"), 5, 5),
        cell_pixels(&one_label("?"), 5, 5)
    );
    assert_ne!(cell_pixels(&one_label("?"), 5, 5), a);
}

/// A 12×8-cell raster through `rasterize_scene_with_context` of a block
/// filled with `fill` and, when given, a label at cell (5, 5).
fn raster_on(fill: Rgba, text: Option<&str>) -> image::RgbaImage {
    let mut scene = Scene::new(ModuleId(0), "label");
    scene.push(block(p(0.0, 0.0), p(11.0, 7.0), false, Some(fill), U_ALU));
    if let Some(text) = text {
        scene.push(label(p(5.0, 5.0), text, Anchor::Left));
    }
    let area = Rect::new(0, 0, 12, 8);
    let ctx = FrameContext::default();
    rasterize_scene_with_context(&scene, &Camera::default(), None, area, (8, 16), ctx).to_rgba8()
}

#[test]
fn raster_draws_the_ellipsis_as_three_dots_on_the_bottom_row() {
    let last = |text: &str| cell_pixels(&raster_on(BACKGROUND, Some(text)), 10, 5);
    let ellipsis = last("u_dec…");
    assert_ne!(ellipsis, last("u_dec?"));
    assert_ne!(ellipsis, last("u_dec."));
    let lit: Vec<usize> = (0..ellipsis.len())
        .filter(|&i| ellipsis[i] == TEXT)
        .collect();
    assert_eq!(lit.len(), 3, "{lit:?}");
    let (row, cols): (Vec<usize>, Vec<usize>) = lit.iter().map(|i| (i / 8, i % 8)).unzip();
    assert!(row.iter().all(|&r| r == row[0]) && row[0] > 8, "{lit:?}");
    assert_eq!((cols[1] - cols[0], cols[2] - cols[1]), (2, 2), "{lit:?}");
}

#[test]
fn raster_label_pills_darken_only_their_own_cells() {
    let bare = raster_on(METAL, None);
    let shot = raster_on(METAL, Some("AB"));
    // Cells (5, 5) and (6, 5) are the pixels [40, 56) × [80, 96).
    let inside = |x: u32, y: u32| (40..56).contains(&x) && (80..96).contains(&y);
    for (x, y, px) in shot.enumerate_pixels() {
        if !inside(x, y) {
            assert_eq!(px, bare.get_pixel(x, y), "({x}, {y}) is outside the label");
        }
    }
    // The pill darkens the metal; the glyphs on it keep their colour.
    let sum = |c: Rgba| u32::from(c.r) + u32::from(c.g) + u32::from(c.b);
    for (x, y) in [(40, 80), (55, 95)] {
        assert!(
            sum(pixel(&shot, x, y)) * 2 < sum(pixel(&bare, x, y)),
            "({x}, {y})"
        );
    }
    for cx in [5, 6] {
        let lit = cell_pixels(&shot, cx, 5)
            .iter()
            .filter(|&&c| c == TEXT)
            .count();
        assert!(lit >= 10, "{lit} text pixels in cell {cx}");
    }
    assert!(
        raster_on(METAL, Some("  ")) == bare,
        "a blank label paints a pill"
    );
}

#[test]
fn raster_highlight_changes_pixel_colours() {
    let area = Rect::new(0, 0, 60, 20);
    let scene = fixture();
    let plain = rasterize_scene(&scene, &Camera::default(), None, area, (8, 16)).to_rgba8();
    let lit = rasterize_scene(&scene, &Camera::default(), Some(DATA), area, (8, 16)).to_rgba8();
    let yellow =
        |img: &image::RgbaImage| img.pixels().filter(|px| px.0 == [255, 214, 0, 255]).count();
    assert_eq!(yellow(&plain), 0);
    assert!(yellow(&lit) > 100);
    // The rest is dimmed: the plain block border is brighter than the lit one.
    let sum = |c: Rgba| u32::from(c.r) + u32::from(c.g) + u32::from(c.b);
    assert!(sum(pixel(&plain, 16, 40)) > sum(pixel(&lit, 16, 40)));
}

fn minimap(camera: &Camera) -> Buffer {
    let mut buf = Buffer::empty(Rect::new(0, 0, 40, 12));
    let canvas = Rect::new(0, 0, 30, 10);
    render_minimap(
        &fixture(),
        camera,
        canvas,
        Rect::new(10, 4, 20, 6),
        &mut buf,
    );
    buf
}

fn mean_x(cells: &[(u16, u16)]) -> f64 {
    cells.iter().map(|c| f64::from(c.0)).sum::<f64>() / cells.len() as f64
}

/// Pixels of one unfilled block on a 20 x 10 canvas at 8 x 16 px per cell.
fn raster_rect(min: Point, max: Point) -> image::RgbaImage {
    let mut scene = Scene::new(ModuleId(0), "rect");
    scene.push(block(min, max, false, None, U_ALU));
    rasterize_scene(
        &scene,
        &Camera::default(),
        None,
        Rect::new(0, 0, 20, 10),
        (8, 16),
    )
    .to_rgba8()
}

#[test]
fn raster_draws_only_the_on_screen_edges_of_a_rect() {
    let bg = image::Rgba([BACKGROUND.r, BACKGROUND.g, BACKGROUND.b, 255]);
    // Around the whole view: no edge is on screen.
    let around = raster_rect(p(-5.0, -5.0), p(30.0, 20.0));
    assert!(around.pixels().all(|&px| px == bg));
    // Past the left side: the top, right and bottom edges remain.
    let left = raster_rect(p(-5.0, 2.0), p(10.0, 6.0));
    assert_eq!(*left.get_pixel(0, 64), bg);
    assert_ne!(*left.get_pixel(40, 32), bg);
    assert_ne!(*left.get_pixel(80, 64), bg);
    assert_ne!(*left.get_pixel(40, 96), bg);
}

/// The direct pixel spans give what tiny-skia's anti-aliased rect fill and
/// round-capped hairline outline give, sub-pixel metal widths included.
#[test]
fn raster_rects_match_tiny_skia_fill_and_hairline() {
    use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
    let fill = Rgba {
        a: 96,
        ..Rgba::rgb(200, 80, 60)
    };
    let paint = |c: Rgba| {
        let mut paint = Paint::default();
        paint.set_color_rgba8(c.r, c.g, c.b, c.a);
        paint
    };
    let stroke = Stroke {
        width: 0.0,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    for (min, max) in [
        (p(2.3, 1.2), p(9.7, 4.6)),
        (p(4.0, 6.25), p(8.0, 8.75)),
        // 0.1 px wide and 0.16 px tall.
        (p(11.0, 2.0), p(11.0125, 8.0)),
        (p(13.0, 3.0), p(17.5, 3.01)),
    ] {
        let mut scene = Scene::new(ModuleId(0), "rect");
        scene.push(block(min, max, false, Some(fill), U_ALU));
        let area = Rect::new(0, 0, 20, 10);
        let got = rasterize_scene(&scene, &Camera::default(), None, area, (8, 16)).to_rgba8();

        let (x0, y0) = ((min.x * 8.0) as f32, (min.y * 16.0) as f32);
        let (x1, y1) = ((max.x * 8.0) as f32, (max.y * 16.0) as f32);
        let mut want = Pixmap::new(160, 160).unwrap();
        want.fill(tiny_skia::Color::from_rgba8(
            BACKGROUND.r,
            BACKGROUND.g,
            BACKGROUND.b,
            255,
        ));
        let rect = tiny_skia::Rect::from_ltrb(x0, y0, x1, y1).unwrap();
        want.fill_rect(rect, &paint(fill), Transform::identity(), None);
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y0);
        pb.line_to(x1, y1);
        pb.line_to(x0, y1);
        pb.close();
        let outline = pb.finish().unwrap();
        want.stroke_path(
            &outline,
            &paint(BLOCK),
            &stroke,
            Transform::identity(),
            None,
        );

        let worst = got
            .as_raw()
            .iter()
            .zip(want.data())
            .map(|(g, w)| g.abs_diff(*w))
            .max();
        assert!(worst <= Some(4), "{min:?}..{max:?}: off by {worst:?}");
        assert_ne!(got.as_raw(), raster_rect(p(0.0, 0.0), p(0.0, 0.0)).as_raw());
    }
}

#[test]
fn minimap_draws_the_scene_and_moves_the_viewport_with_the_camera() {
    let buf = minimap(&Camera::default());
    let inside = Rect::new(10, 4, 20, 6);
    let dots: Vec<_> = buf
        .area
        .positions()
        .filter(|&pos| is_braille(buf[pos].symbol()))
        .collect();
    assert!(dots.len() > 20, "{} dot cells", dots.len());
    assert!(dots.iter().all(|&pos| inside.contains(pos)));

    let before = cells_with_fg(&buf, YELLOW);
    assert!(!before.is_empty());
    let mut panned = Camera::default();
    panned.pan(20.0, 0.0);
    let after = cells_with_fg(&minimap(&panned), YELLOW);
    assert!(!after.is_empty());
    assert!(
        mean_x(&after) > mean_x(&before) + 3.0,
        "{before:?} -> {after:?}"
    );
}

#[test]
fn minimap_cache_redraws_only_the_viewport_until_the_generation_changes() {
    let (canvas, area) = (Rect::new(0, 0, 30, 10), Rect::new(10, 4, 20, 6));
    let mut cache = MinimapCache::default();
    let mut cached = |source_gen, scene: &Scene, camera: &Camera| {
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 12));
        cache.render(source_gen, scene, camera, canvas, area, &mut buf);
        buf
    };
    let mut panned = Camera::default();
    panned.pan(20.0, 0.0);
    // The uncached minimap, with no outline left over from the last camera.
    for camera in [Camera::default(), panned, Camera::default()] {
        assert_eq!(cached(1, &fixture(), &camera), minimap(&camera));
    }
    // The same generation keeps the dots drawn for it; a new one redraws.
    let mut grown = fixture();
    grown.push(block(p(20.0, 0.0), p(30.0, 19.0), false, None, U_DEC));
    assert_eq!(cached(1, &grown, &panned), minimap(&panned));
    assert_ne!(cached(2, &grown, &panned), minimap(&panned));
}

#[test]
fn hit_test_reaches_lines_and_markers_within_the_tolerance() {
    let mut scene = Scene::new(ModuleId(0), "thin");
    scene.push(wire(&[p(0.0, 5.0), p(20.0, 5.0)], false, DATA));
    for (pos, r) in [(p(10.0, 10.0), CTRL), (p(15.0, 5.0), U_DEC)] {
        let primitive = Primitive::Marker {
            pos,
            kind: MarkerKind::Junction,
            color: PORT,
        };
        scene.push(item(LayerId::PORTS, Some(r), primitive));
    }
    // Both have zero-height bounds; the clicks land beside them.
    assert_eq!(scene.hit_test(p(5.0, 5.4), 0.5), Some(DATA));
    assert_eq!(scene.hit_test(p(10.3, 10.3), 0.5), Some(CTRL));
    assert_eq!(scene.hit_test(p(5.0, 5.6), 0.5), None);
    // Where the wire and a port marker are both in reach, Ports (above
    // Wires) wins.
    assert_eq!(scene.hit_test(p(15.2, 5.1), 0.5), Some(U_DEC));
}

fn caps(in_tmux: bool, kitty: bool, sixel: bool) -> TerminalCaps {
    TerminalCaps {
        in_tmux,
        kitty,
        sixel,
        picker: (kitty || sixel).then(Picker::halfblocks),
    }
}

fn resolved(arg: SurfaceArg, caps: &TerminalCaps) -> SurfaceKind {
    match resolve_surface(arg, caps) {
        Ok(surface) => surface.kind(),
        Err(e) => panic!("{arg:?}: {e}"),
    }
}

#[test]
fn available_surfaces_add_reported_graphics_protocols() {
    use SurfaceKind::*;
    assert_eq!(
        available_surfaces(&caps(false, false, false)),
        [Box, Braille, HalfBlock]
    );
    assert_eq!(
        available_surfaces(&caps(true, true, true)),
        [Box, Braille, HalfBlock, Kitty, Sixel]
    );
    let all = caps(false, true, true);
    for kind in available_surfaces(&all) {
        let surface = create_surface(kind, &all).unwrap_or_else(|e| panic!("{kind:?}: {e}"));
        assert_eq!(surface.kind(), kind);
    }
}

#[test]
fn auto_opens_box_in_tmux_or_without_graphics() {
    assert_eq!(
        resolved(SurfaceArg::Auto, &caps(true, true, true)),
        SurfaceKind::Box
    );
    assert_eq!(
        resolved(SurfaceArg::Auto, &caps(false, false, false)),
        SurfaceKind::Box
    );
    assert_eq!(
        resolved(SurfaceArg::Auto, &caps(false, true, true)),
        SurfaceKind::Kitty
    );
    assert_eq!(
        resolved(SurfaceArg::Auto, &caps(false, false, true)),
        SurfaceKind::Sixel
    );
}

#[test]
fn explicit_surfaces_open_exactly_or_fail_with_the_box_command() {
    let none = caps(false, false, false);
    assert_eq!(resolved(SurfaceArg::Braille, &none), SurfaceKind::Braille);
    assert_eq!(
        resolved(SurfaceArg::HalfBlock, &none),
        SurfaceKind::HalfBlock
    );
    for (arg, name) in [(SurfaceArg::Kitty, "Kitty"), (SurfaceArg::Sixel, "Sixel")] {
        let err = resolve_surface(arg, &none)
            .err()
            .expect("unavailable protocol");
        let msg = err.to_string();
        assert!(msg.contains(name) && msg.contains("--surface box"), "{msg}");
    }
    // Sixel-only terminal: Kitty still fails rather than opening Sixel.
    assert!(resolve_surface(SurfaceArg::Kitty, &caps(false, false, true)).is_err());
    // tmux with passthrough: an explicit, reported protocol opens.
    assert_eq!(
        resolved(SurfaceArg::Kitty, &caps(true, true, false)),
        SurfaceKind::Kitty
    );
}

#[test]
fn graphics_surfaces_emit_terminal_image_sequences() {
    let all = caps(false, true, true);
    for (kind, intro) in [
        (SurfaceKind::Kitty, "\x1b_G"),
        (SurfaceKind::Sixel, "\x1bP"),
    ] {
        let mut surface = create_surface(kind, &all).unwrap();
        let buf = draw(
            surface.as_mut(),
            &fixture(),
            Camera::default(),
            None,
            30,
            10,
        );
        assert!(
            buf[(0, 0)].symbol().contains(intro),
            "{kind:?} sends no image"
        );
    }
}

#[test]
fn graphics_surfaces_send_a_frame_alike_across_frames() {
    let scene = filled_fixture();
    let (still, mut panned) = (Camera::default(), Camera::default());
    panned.pan(3.0, 1.0);
    let all = caps(false, true, true);
    for kind in [SurfaceKind::Kitty, SurfaceKind::Sixel] {
        let mut reused = create_surface(kind, &all).unwrap();
        let first = draw(reused.as_mut(), &scene, still, None, 30, 10);
        draw(reused.as_mut(), &scene, panned, Some(U_ALU), 30, 10);
        let again = draw(reused.as_mut(), &scene, still, None, 30, 10);
        let mut fresh = create_surface(kind, &all).unwrap();
        let fresh = draw(fresh.as_mut(), &scene, still, None, 30, 10);
        // Not assert_eq: a mismatch would print the whole encoded image.
        assert!(first == again, "{kind:?} frame differs after reuse");
        assert!(again == fresh, "{kind:?} frame differs from a new surface");
    }
}

/// Draws one 30×10 frame of the fixture and tells whether it carries a Kitty
/// image transmission.
fn transmits(
    surface: &mut dyn RenderSurface,
    camera: Camera,
    hl: Option<DesignRef>,
    ctx: FrameContext,
) -> bool {
    let buf = draw_ctx(surface, &fixture(), camera, hl, 30, 10, ctx);
    buf[(0, 0)].symbol().contains("\x1b_G")
}

#[test]
fn kitty_sends_an_unchanged_frame_once() {
    let mut kitty = create_surface(SurfaceKind::Kitty, &caps(false, true, false)).unwrap();
    let s = kitty.as_mut();
    let (still, mut panned) = (Camera::default(), Camera::default());
    panned.pan(1.0, 0.0);
    let gen0 = FrameContext::default();
    let gen1 = FrameContext {
        scene_gen: 1,
        obscured: false,
        ..FrameContext::default()
    };
    let gen2 = FrameContext {
        scene_gen: 2,
        obscured: false,
        ..FrameContext::default()
    };
    // Generation 0 is an unknown scene: every frame is sent.
    assert!(transmits(s, still, None, gen0));
    assert!(transmits(s, still, None, gen0));
    assert!(transmits(s, still, None, gen1));
    assert!(
        !transmits(s, still, None, gen1),
        "unchanged frame sent again"
    );
    assert!(transmits(s, panned, None, gen1));
    assert!(!transmits(s, panned, None, gen1));
    assert!(transmits(s, panned, Some(DATA), gen1));
    assert!(transmits(s, panned, Some(DATA), gen2));
}

#[test]
fn kitty_resends_on_a_label_mode_or_die_view_flip_but_not_on_interaction() {
    let mut kitty = create_surface(SurfaceKind::Kitty, &caps(false, true, false)).unwrap();
    let s = kitty.as_mut();
    let still = Camera::default();
    let frame = |label_mode, die_view, interactive| FrameContext {
        scene_gen: 1,
        interactive,
        die_view,
        label_mode,
        ..FrameContext::default()
    };
    assert!(transmits(
        s,
        still,
        None,
        frame(LabelMode::Auto, true, false)
    ));
    assert!(!transmits(
        s,
        still,
        None,
        frame(LabelMode::Auto, true, false)
    ));
    // `T` changes the labels: one new image, then hits.
    assert!(transmits(
        s,
        still,
        None,
        frame(LabelMode::Off, true, false)
    ));
    assert!(!transmits(
        s,
        still,
        None,
        frame(LabelMode::Off, true, false)
    ));
    // `D` changes the die view.
    assert!(transmits(
        s,
        still,
        None,
        frame(LabelMode::Off, false, false)
    ));
    assert!(!transmits(
        s,
        still,
        None,
        frame(LabelMode::Off, false, false)
    ));
    // Starting and ending an interaction on the same frame is a hit.
    assert!(!transmits(
        s,
        still,
        None,
        frame(LabelMode::Off, false, true)
    ));
    assert!(!transmits(
        s,
        still,
        None,
        frame(LabelMode::Off, false, false)
    ));
    assert!(transmits(
        s,
        still,
        None,
        frame(LabelMode::Auto, false, false)
    ));
}

#[test]
fn kitty_reuses_its_image_under_an_overlay_and_resends_a_covered_miss() {
    let mut kitty = create_surface(SurfaceKind::Kitty, &caps(false, true, false)).unwrap();
    let s = kitty.as_mut();
    let (still, mut panned) = (Camera::default(), Camera::default());
    panned.pan(1.0, 0.0);
    let clear = FrameContext {
        scene_gen: 1,
        obscured: false,
        ..FrameContext::default()
    };
    let covered = FrameContext {
        scene_gen: 1,
        obscured: true,
        ..FrameContext::default()
    };
    assert!(transmits(s, still, None, clear));
    // A cache hit under a modal: the terminal already holds the image.
    assert!(
        !transmits(s, still, None, covered),
        "hit under an overlay sent again"
    );
    // A miss under it is sent, but its transmit cell may be covered, so it
    // is not kept: sent again while covered and on the first clear frame.
    assert!(transmits(s, panned, None, covered));
    assert!(transmits(s, panned, None, covered));
    assert!(transmits(s, panned, None, clear));
    assert!(!transmits(s, panned, None, clear));
}

/// The Kitty image id an `a=T` transmission in `symbol` sends, if any.
fn sent_id(symbol: &str) -> Option<u32> {
    const INTRO: &str = "\x1b_Gq=2,i=";
    let rest = &symbol[symbol.find(INTRO)? + INTRO.len()..];
    let (id, rest) = rest.split_once(',')?;
    rest.starts_with("a=T").then(|| id.parse().unwrap())
}

/// Renders one frame of the fixture at `area` into a 40×14 buffer.
fn frame_at(surface: &mut dyn RenderSurface, area: Rect, ctx: FrameContext) -> Buffer {
    let mut buf = Buffer::empty(Rect::new(0, 0, 40, 14));
    surface.render(&fixture(), &Camera::default(), None, area, &mut buf, ctx);
    buf
}

#[test]
fn kitty_deletes_a_replaced_image_id_before_sending_the_new_one() {
    let clear_ctx = FrameContext {
        scene_gen: 1,
        obscured: false,
        ..FrameContext::default()
    };
    let covered_ctx = FrameContext {
        scene_gen: 1,
        obscured: true,
        ..FrameContext::default()
    };
    for in_tmux in [false, true] {
        let mut kitty = create_surface(SurfaceKind::Kitty, &caps(in_tmux, true, false)).unwrap();
        let s = kitty.as_mut();
        let (a, b, c) = (
            Rect::new(0, 0, 30, 10),
            Rect::new(4, 2, 30, 10),
            Rect::new(6, 3, 30, 10),
        );
        let first = frame_at(s, a, clear_ctx)[(0, 0)].symbol().to_string();
        let old = sent_id(&first).expect("first frame transmits");
        assert!(!first.contains("a=d"), "nothing to delete yet: {first:?}");

        // The canvas origin moved (sidebar, split): a new id replaces the old.
        let moved = frame_at(s, b, clear_ctx)[(4, 2)].symbol().to_string();
        let new = sent_id(&moved).expect("moved frame transmits");
        assert_ne!(new, old);
        let delete = if in_tmux {
            format!("\x1bPtmux;\x1b\x1b_Ga=d,d=I,i={old},q=2\x1b\x1b\\\x1b\\")
        } else {
            format!("\x1b_Ga=d,d=I,i={old},q=2\x1b\\")
        };
        let at = moved.find(&delete).unwrap_or_else(|| panic!("{moved:?}"));
        assert!(at < moved.find(",a=T").unwrap(), "delete after a=T");
        assert!(
            !frame_at(s, b, clear_ctx)[(4, 2)].symbol().contains("a=d"),
            "deleted twice"
        );

        // Under an overlay the delete may be covered: it goes out again until
        // a clear frame carries it.
        for _ in 0..2 {
            let covered = frame_at(s, c, covered_ctx)[(6, 3)].symbol().to_string();
            assert!(
                covered.contains(&format!("a=d,d=I,i={new},")),
                "{covered:?}"
            );
        }
        let clear = frame_at(s, c, clear_ctx)[(6, 3)].symbol().to_string();
        assert!(clear.contains(&format!("a=d,d=I,i={new},")) && sent_id(&clear).is_some());
        assert!(!frame_at(s, c, clear_ctx)[(6, 3)].symbol().contains("_G"));

        // `clear_graphics` takes the shown id along: the next frame sends
        // the image again with nothing left to delete.
        s.clear_graphics();
        let reopened = frame_at(s, a, clear_ctx)[(0, 0)].symbol().to_string();
        assert!(
            sent_id(&reopened).is_some() && !reopened.contains("a=d"),
            "{reopened:?}"
        );
    }
}

#[test]
fn sixel_redraws_its_origin_once_when_an_overlay_closes() {
    use ratatui::widgets::{Clear, Paragraph, Widget};
    let mut sixel = create_surface(SurfaceKind::Sixel, &caps(false, false, true)).unwrap();
    let s = sixel.as_mut();
    let area = Rect::new(0, 0, 30, 10);
    let frame = |s: &mut dyn RenderSurface, modal: bool| {
        let ctx = FrameContext {
            scene_gen: 1,
            obscured: modal,
            ..FrameContext::default()
        };
        let mut buf = frame_at(s, area, ctx);
        if modal {
            // A modal that leaves the image's origin cell alone.
            let popup = Rect::new(8, 3, 14, 4);
            Clear.render(popup, &mut buf);
            Paragraph::new("modal").render(popup, &mut buf);
        }
        buf
    };
    let open = frame(s, false);
    assert!(open.diff(&frame(s, false)).is_empty());
    let covered = frame(s, true);
    assert!(!open.diff(&covered).is_empty());
    let closed = frame(s, false);
    // The cells under the modal are Skip; only the origin brings them back.
    let restore = covered.diff(&closed);
    assert_eq!(restore.len(), 1, "{restore:?}");
    assert_eq!((restore[0].0, restore[0].1), (0, 0));
    assert!(restore[0].2.symbol().contains("\x1bP"));
    assert!(
        closed.diff(&frame(s, false)).is_empty(),
        "origin sent twice"
    );
}

#[test]
fn a_zero_font_side_falls_back_to_8_by_16() {
    #[allow(deprecated)]
    let picker = |w, h| Picker::from_fontsize(ratatui_image::FontSize::new(w, h));
    for ((w, h), pixels) in [
        ((0, 20), "s=240,v=160,"),
        ((10, 0), "s=240,v=160,"),
        ((10, 20), "s=300,v=200,"),
    ] {
        let mut kitty = GfxSurface::new(SurfaceKind::Kitty, &picker(w, h), false);
        let buf = draw(&mut kitty, &fixture(), Camera::default(), None, 30, 10);
        let sent = buf[(0, 0)].symbol();
        assert!(sent.contains(pixels), "({w}, {h}): {}", &sent[..80]);
    }
}

#[test]
fn text_surface_args_skip_the_terminal_query() {
    for arg in [SurfaceArg::Box, SurfaceArg::Braille, SurfaceArg::HalfBlock] {
        let caps = TerminalCaps::for_surface(arg);
        assert!(
            !caps.kitty && !caps.sixel && caps.picker.is_none(),
            "{arg:?}"
        );
        assert_eq!(caps.in_tmux, TerminalEnv::from_env().in_mux);
    }
}

#[test]
fn graphics_need_the_picker_as_well_as_the_reported_protocol() {
    let no_picker = TerminalCaps {
        picker: None,
        ..caps(false, true, true)
    };
    assert_eq!(
        available_surfaces(&no_picker),
        [
            SurfaceKind::Box,
            SurfaceKind::Braille,
            SurfaceKind::HalfBlock
        ]
    );
    assert_eq!(resolved(SurfaceArg::Auto, &no_picker), SurfaceKind::Box);
    for kind in [SurfaceKind::Kitty, SurfaceKind::Sixel] {
        assert!(create_surface(kind, &no_picker).is_err());
    }
}

#[test]
fn sixel_skips_clear_area_only_on_in_place_updates_and_keeps_idle_zero_diff() {
    let scene = filled_fixture();
    let (still, mut panned) = (Camera::default(), Camera::default());
    panned.pan(2.0, 1.0);
    let ctx = FrameContext {
        scene_gen: 1,
        obscured: false,
        ..FrameContext::default()
    };
    for in_tmux in [false, true] {
        let mut sixel = create_surface(SurfaceKind::Sixel, &caps(in_tmux, false, true)).unwrap();
        let s = sixel.as_mut();
        let area = Rect::new(0, 0, 30, 10);
        let ech = if in_tmux { "\x1b\x1b[30X" } else { "\x1b[30X" };
        let dcs_start = if in_tmux {
            "\x1bPtmux;\x1b\x1bP"
        } else {
            "\x1bP"
        };

        // 1. First frame includes `clear_area` (ECH) to erase initial text cells.
        let mut f1 = Buffer::empty(Rect::new(0, 0, 40, 14));
        s.render(&scene, &still, None, area, &mut f1, ctx);
        assert!(f1[(0, 0)].symbol().contains(ech), "in_tmux={in_tmux}");

        // 2. In-place pan on the exact same unobscured area strips `clear_area`.
        let mut f2 = Buffer::empty(Rect::new(0, 0, 40, 14));
        s.render(&scene, &panned, None, area, &mut f2, ctx);
        let sym2 = f2[(0, 0)].symbol();
        assert!(!sym2.contains(ech), "in_tmux={in_tmux}: kept ECH on pan");
        assert!(sym2.starts_with(dcs_start), "in_tmux={in_tmux}");

        // 3. Idle cache hit right after a stripped miss produces a 0-cell diff.
        let mut f3 = Buffer::empty(Rect::new(0, 0, 40, 14));
        s.render(&scene, &panned, None, area, &mut f3, ctx);
        assert!(
            f2.diff(&f3).is_empty(),
            "in_tmux={in_tmux}: idle frame resent after stripped miss"
        );

        // 4. Resized/moved area restores `clear_area`.
        let moved_area = Rect::new(2, 1, 28, 10);
        let ech28 = if in_tmux { "\x1b\x1b[28X" } else { "\x1b[28X" };
        let mut f4 = Buffer::empty(Rect::new(0, 0, 40, 14));
        s.render(&scene, &panned, None, moved_area, &mut f4, ctx);
        assert!(
            f4[(2, 1)].symbol().contains(ech28),
            "in_tmux={in_tmux}: resize must restore ECH"
        );

        // 5. `clear_graphics` resets `sixel_area`, restoring `clear_area` next frame.
        s.clear_graphics();
        let mut f5 = Buffer::empty(Rect::new(0, 0, 40, 14));
        s.render(&scene, &panned, None, moved_area, &mut f5, ctx);
        assert!(
            f5[(2, 1)].symbol().contains(ech28),
            "in_tmux={in_tmux}: clear_graphics must restore ECH"
        );
    }
}

#[test]
fn sixel_freezes_background_during_open_modal_and_restores_latest_on_close() {
    use ratatui::widgets::{Clear, Paragraph, Widget};
    let scene = filled_fixture();
    let (cam0, mut cam1, mut cam2) = (Camera::default(), Camera::default(), Camera::default());
    cam1.pan(1.5, 0.0);
    cam2.pan(3.5, 0.5);
    let mut sixel = create_surface(SurfaceKind::Sixel, &caps(false, false, true)).unwrap();
    let s = sixel.as_mut();
    let area = Rect::new(0, 0, 30, 10);
    let render_one =
        |s: &mut dyn RenderSurface, cam: Camera, scene_gen: u64, modal: bool, a: Rect| {
            let ctx = FrameContext {
                scene_gen,
                obscured: modal,
                ..FrameContext::default()
            };
            let mut buf = Buffer::empty(Rect::new(0, 0, 40, 14));
            s.render(&scene, &cam, None, a, &mut buf, ctx);
            if modal {
                let popup = Rect::new(8, 3, 14, 4);
                Clear.render(popup, &mut buf);
                Paragraph::new("modal").render(popup, &mut buf);
            }
            buf
        };

    // Normal open, then in-place stripped pan.
    let _ = render_one(s, cam0, 1, false, area);
    let panned = render_one(s, cam1, 1, false, area);
    assert!(!panned[(0, 0)].symbol().contains("\x1b[30X"));

    // Open modal while camera and scene_gen keep changing: Sixel origin stays
    // frozen (0 Sixel diff) so unchanged modal cells are never wiped.
    let modal1 = render_one(s, cam1, 1, true, area);
    assert!(
        !panned
            .diff(&modal1)
            .iter()
            .any(|&(x, y, _)| (x, y) == (0, 0)),
        "opening modal must not resend Sixel"
    );
    let modal2 = render_one(s, cam2, 2, true, area);
    assert!(
        modal1.diff(&modal2).is_empty(),
        "background glide/tick under modal must not overwrite modal"
    );

    // Closing modal restores the latest key (cam2, gen 2) WITH `clear_area` once.
    let closed = render_one(s, cam2, 2, false, area);
    let diff = modal2.diff(&closed);
    assert_eq!(diff.len(), 1);
    assert_eq!((diff[0].0, diff[0].1), (0, 0));
    assert!(diff[0].2.symbol().contains("\x1b[30X"));
    assert!(
        closed.diff(&render_one(s, cam2, 2, false, area)).is_empty(),
        "idle after modal close must be 0-diff"
    );

    // Startup with modal already open (e.g. `sililand lab` picker), then resize under modal.
    let mut fresh = create_surface(SurfaceKind::Sixel, &caps(false, false, true)).unwrap();
    let f = fresh.as_mut();
    let start_modal = render_one(f, cam0, 1, true, area);
    assert!(start_modal[(0, 0)].symbol().contains("\x1b[30X"));
    let start_modal_tick = render_one(f, cam1, 2, true, area);
    assert!(start_modal.diff(&start_modal_tick).is_empty());
    let resized_area = Rect::new(0, 0, 26, 9);
    let resized_modal = render_one(f, cam1, 2, true, resized_area);
    assert!(resized_modal[(0, 0)].symbol().contains("\x1b[26X"));
    let after_resize_close = render_one(f, cam2, 3, false, resized_area);
    assert!(after_resize_close[(0, 0)].symbol().contains("\x1b[26X"));
}

#[test]
fn sixel_appends_cup_after_dcs_so_adjacent_first_row_ruler_lands_on_row_zero() {
    use ratatui::backend::{Backend, CrosstermBackend};
    let mut sixel = create_surface(SurfaceKind::Sixel, &caps(false, false, true)).unwrap();
    let area = Rect::new(4, 2, 30, 10);
    let mut buf = Buffer::empty(Rect::new(0, 0, 40, 14));
    sixel.render(
        &filled_fixture(),
        &Camera::default(),
        None,
        area,
        &mut buf,
        FrameContext {
            scene_gen: 1,
            ..FrameContext::default()
        },
    );
    // Simulate a top-row ruler mark directly adjacent to the Sixel origin `(area.x + 1, area.y)`.
    buf[(area.x + 1, area.y)]
        .set_symbol("◆")
        .set_diff_option(ratatui::buffer::CellDiffOption::AlwaysUpdate);

    let prev = Buffer::empty(Rect::new(0, 0, 40, 14));
    let mut out = Vec::new();
    {
        let mut backend = CrosstermBackend::new(&mut out);
        backend.draw(prev.diff(&buf).into_iter()).unwrap();
    }
    let text = String::from_utf8_lossy(&out);
    // 1-based CUP for (area.x + 1, area.y) = (5, 2) => row 3, col 6 => `\x1b[3;6H`.
    let cup = "\x1b[3;6H";
    let dcs_end = text.rfind("\x1b\\").expect("Sixel ST");
    let cup_pos = text
        .find(cup)
        .expect("missing post-DCS CUP for adjacent cell");
    let mark_pos = text.find('◆').expect("missing adjacent ruler mark");
    assert!(
        dcs_end < cup_pos && cup_pos < mark_pos,
        "expected DCS ST < CUP < adjacent mark"
    );
}

#[test]
fn sixel_tmux_and_non_tmux_framing_and_cup_outside_passthrough() {
    use ratatui::backend::{Backend, CrosstermBackend};
    use ratatui::buffer::CellDiffOption;
    let scene = filled_fixture();
    let (still, mut panned) = (Camera::default(), Camera::default());
    panned.pan(2.0, 1.0);
    let ctx = FrameContext {
        scene_gen: 1,
        ..FrameContext::default()
    };
    // Cells at (4, 2), 10×20 px each: CUP to (5, 2) is 1-based row 3, col 6.
    let area = Rect::new(4, 2, 30, 10);
    let (header, cup) = ("P9;1;0q\"1;1;300;200#0;2;", "\x1b[3;6H");
    for in_tmux in [false, true] {
        let mut sixel = create_surface(SurfaceKind::Sixel, &caps(in_tmux, false, true)).unwrap();
        let (start, e, end) = if in_tmux {
            ("\x1bPtmux;", "\x1b\x1b", "\x1b\\")
        } else {
            ("", "\x1b", "")
        };
        let clear = format!("{}{e}[10A", format!("{e}[30X{e}[1B").repeat(10));
        for (camera, with_clear) in [(still, true), (panned, false)] {
            let mut buf = Buffer::empty(Rect::new(0, 0, 40, 14));
            sixel.render(&scene, &camera, None, area, &mut buf, ctx);
            let sym = buf[(4, 2)].symbol().to_string();
            let what = format!("in_tmux={in_tmux}, clear={with_clear}");
            let head = format!("{start}{}{e}{header}", if with_clear { &clear } else { "" });
            let tail = format!("{e}\\{end}{cup}");
            assert!(sym.starts_with(&head), "{what}: {:?}", &sym[..80]);
            assert!(sym.ends_with(&tail), "{what}: {:?}", &sym[sym.len() - 40..]);
            // Nothing in the body could end the DCS or the tmux wrapper early.
            let body = &sym[head.len()..sym.len() - tail.len()];
            assert!(!body.contains('\x1b'), "{what}");
            assert_eq!(sym.matches(cup).count(), 1, "{what}");
            for y in area.top()..area.bottom() {
                for x in area.left()..area.right() {
                    let want = if (x, y) == (4, 2) {
                        CellDiffOption::ForcedWidth(std::num::NonZeroU16::MIN)
                    } else {
                        CellDiffOption::Skip
                    };
                    assert_eq!(buf[(x, y)].diff_option, want, "{what}: ({x}, {y})");
                }
            }

            // On the wire: the wrapper closes, then CUP, then the first-row
            // mark right of the origin.
            buf[(5, 2)]
                .set_symbol("◆")
                .set_diff_option(CellDiffOption::AlwaysUpdate);
            let mut out = Vec::new();
            CrosstermBackend::new(&mut out)
                .draw(Buffer::empty(buf.area).diff(&buf).into_iter())
                .unwrap();
            let text = String::from_utf8(out).unwrap();
            let closed = text
                .find(&tail)
                .expect("DCS ST, wrapper end and CUP together");
            let mark = text.find('◆').expect("adjacent mark");
            assert!(closed + tail.len() <= mark, "{what}: mark before CUP");
        }
    }
}
