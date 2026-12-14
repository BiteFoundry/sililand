//! Phase V2 adaptive rendering on the pixel surfaces: physical outlines that
//! fade with their size, thin wires that never vanish, schematic strokes
//! that follow the zoom, analysis overlays that keep their colour while
//! something is selected, and the optical die view under the CAD shapes.

use std::sync::Arc;

use image::RgbaImage;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui_image::picker::Picker;
use sililand::ir::{DesignRef, InstanceId, ModuleId};
use sililand::phys::{DieMap, DieTile};
use sililand::render::{
    BrailleSurface, FrameContext, HalfBlockSurface, RenderSurface, SurfaceKind, TerminalCaps,
    create_surface, rasterize_scene_with_context,
};
use sililand::scene::{Aabb, Camera, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

const RED: Rgba = Rgba::rgb(255, 0, 0);
const BLUE: Rgba = Rgba::rgb(0, 0, 255);
const WIRE: Rgba = Rgba::rgb(140, 220, 160);
const RC: Rgba = Rgba::rgb(255, 170, 40);
const DRC: Rgba = Rgba::rgb(255, 64, 128);
const BACKGROUND: Rgba = Rgba::rgb(14, 16, 22);
const BEVEL: Rgba = Rgba::rgb(0x26, 0x30, 0x44);
const PHYS: LayerId = LayerId::PHYS_BASE;
const CELL: DesignRef = DesignRef::Instance(ModuleId(0), InstanceId(7));
const OTHER: DesignRef = DesignRef::Instance(ModuleId(0), InstanceId(8));

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn rgb(c: Rgba) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

fn rect(
    layer: LayerId,
    design_ref: Option<DesignRef>,
    (min, max): (Point, Point),
    fill: Option<Rgba>,
    stroke: Rgba,
) -> SceneItem {
    let primitive = Primitive::Rect {
        min,
        max,
        fill,
        stroke,
        double_border: false,
    };
    SceneItem {
        layer,
        design_ref,
        primitive,
    }
}

fn polygon(points: &[Point]) -> SceneItem {
    let primitive = Primitive::Polygon {
        points: points.to_vec(),
        fill: Some(BLUE),
        stroke: RED,
    };
    SceneItem {
        layer: PHYS,
        design_ref: None,
        primitive,
    }
}

fn line(layer: LayerId, points: &[Point], is_bus: bool) -> SceneItem {
    let primitive = Primitive::Polyline {
        points: points.to_vec(),
        is_bus,
        stroke: WIRE,
    };
    SceneItem {
        layer,
        design_ref: None,
        primitive,
    }
}

fn layer(id: LayerId, visible: bool, opacity: u8) -> Layer {
    Layer {
        id,
        name: "met1".into(),
        z_order: 100,
        visible,
        color: BLUE,
        opacity,
    }
}

/// An empty scene with one opaque, visible physical layer.
fn chip() -> Scene {
    let mut scene = Scene::new(ModuleId(0), "chip");
    scene.layers.push(layer(PHYS, true, 255));
    scene
}

fn ctx(die_view: bool) -> FrameContext {
    FrameContext {
        die_view,
        ..FrameContext::default()
    }
}

fn halfblock(
    scene: &Scene,
    camera: Camera,
    hl: Option<DesignRef>,
    size: (u16, u16),
    ctx: FrameContext,
) -> Buffer {
    let mut buf = Buffer::empty(Rect::new(0, 0, size.0, size.1));
    HalfBlockSurface::default().render(scene, &camera, hl, buf.area, &mut buf, ctx);
    buf
}

/// The colour of Half-block dot `(x, y)`: the top dot of a `▀` cell is its
/// foreground, every other dot its background.
fn dot(buf: &Buffer, x: u16, y: u16) -> Color {
    let cell = &buf[(x, y / 2)];
    if cell.symbol() == "▀" && y.is_multiple_of(2) {
        cell.fg
    } else {
        cell.bg
    }
}

/// Dots that differ between two Half-block frames of one size.
fn changed_dots(a: &Buffer, b: &Buffer) -> Vec<(u16, u16)> {
    let (w, h) = (a.area.width, 2 * a.area.height);
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .filter(|&(x, y)| dot(a, x, y) != dot(b, x, y))
        .collect()
}

/// An 8 × 16 px per cell raster.
fn raster(
    scene: &Scene,
    camera: Camera,
    hl: Option<DesignRef>,
    size: (u16, u16),
    ctx: FrameContext,
) -> RgbaImage {
    let area = Rect::new(0, 0, size.0, size.1);
    rasterize_scene_with_context(scene, &camera, hl, area, (8, 16), ctx).to_rgba8()
}

fn px(img: &RgbaImage, x: u32, y: u32) -> Rgba {
    let [r, g, b, _] = img.get_pixel(x, y).0;
    Rgba::rgb(r, g, b)
}

fn changed_pixels(a: &RgbaImage, b: &RgbaImage) -> Vec<(u32, u32)> {
    a.enumerate_pixels()
        .filter(|&(x, y, c)| c != b.get_pixel(x, y))
        .map(|(x, y, _)| (x, y))
        .collect()
}

/// Summed channel distance between two colours.
fn dist(a: Rgba, b: Rgba) -> u32 {
    [(a.r, b.r), (a.g, b.g), (a.b, b.b)]
        .iter()
        .map(|&(x, y)| u32::from(x.abs_diff(y)))
        .sum()
}

/// A die over `bounds`, 8 × 4 tiles whose density rises to the right and
/// downwards, so every part of it has its own shade.
fn die(bounds: Aabb) -> DieMap {
    let tiles = (0..4u8)
        .flat_map(|row| {
            (0..8u8).map(move |col| DieTile {
                density: col * 32 + row * 8,
                ..DieTile::default()
            })
        })
        .collect();
    DieMap {
        bounds,
        width: 8,
        height: 4,
        tiles,
    }
}

/// [`chip`] with a 40 × 20 µm die at (10, 5): 40 × 40 Half-block dots and
/// 320 × 320 raster pixels at zoom 1, fully mixed in on a 60 × 30 canvas.
fn die_chip() -> Scene {
    let mut scene = chip();
    scene.die_map = Some(Arc::new(die(Aabb::new(10.0, 5.0, 50.0, 25.0))));
    scene
}

const DIE_CANVAS: (u16, u16) = (60, 30);

/// The die's own shade at a dot or pixel centre `(x, y)` of a die projected
/// to `x0..x0 + size` × `y0..y0 + size`.
fn shade(scene: &Scene, (x, y): (f64, f64), (x0, y0): (f64, f64), size: f64) -> Rgba {
    let die = scene.die_map.as_deref().unwrap();
    die.shade_uv(
        ((x + 0.5 - x0) / size) as f32,
        ((y + 0.5 - y0) / size) as f32,
    )
}

// --- Physical outline skip and fade -------------------------------------

/// The red channel of raster pixel (28, 32): the top outline of a filled
/// rect `h` px tall whose top edge lies on the middle of pixel row 32.
fn raster_top_outline_red(layer: LayerId, h: f64, hl: Option<DesignRef>) -> u8 {
    let (x0, y0) = (8.5 / 8.0, 32.5 / 16.0);
    let mut scene = chip();
    let corners = (p(x0, y0), p(x0 + 5.0, y0 + h / 16.0));
    scene.push(rect(layer, Some(CELL), corners, Some(BLUE), RED));
    px(
        &raster(&scene, Camera::default(), hl, (10, 6), ctx(false)),
        28,
        32,
    )
    .r
}

#[test]
fn raster_drops_small_physical_outlines_and_fades_them_in_up_to_6_px() {
    // Under 2 px only the fill (half a pixel of blue on the background).
    assert!(raster_top_outline_red(PHYS, 1.5, None) < 20);
    // 2..6 px: the outline alpha ramps linearly with the short side.
    let ramp = [3.0, 4.0, 5.0].map(|h| raster_top_outline_red(PHYS, h, None));
    for (got, k) in ramp.iter().zip([0.25, 0.5, 0.75]) {
        let want = 255.0 * k;
        assert!((f64::from(*got) - want).abs() < 12.0, "{ramp:?}");
    }
    assert_eq!(raster_top_outline_red(PHYS, 6.0, None), 255);
    assert_eq!(raster_top_outline_red(PHYS, 8.0, None), 255);
    // Schematic blocks and the selected physical shape keep a full outline.
    assert_eq!(raster_top_outline_red(LayerId::BLOCKS, 1.5, None), 255);
    assert_eq!(raster_top_outline_red(PHYS, 1.5, Some(CELL)), 255);
}

/// Background of Half-block cell (6, 2), whose bottom dot is the top
/// outline row of a filled rect `h` dots tall.
fn halfblock_top_outline(layer: LayerId, h: f64) -> Color {
    let mut scene = chip();
    let corners = (p(2.0, 2.5), p(12.0, 2.5 + h / 2.0));
    scene.push(rect(layer, None, corners, Some(BLUE), RED));
    halfblock(&scene, Camera::default(), None, (16, 8), ctx(false))[(6, 2)].bg
}

#[test]
fn halfblock_drops_small_physical_outlines_and_fades_them_in_up_to_3_6_dots() {
    // < 1.2 dots: the fill alone; 1.2..3.6: red blended over the blue fill.
    assert_eq!(halfblock_top_outline(PHYS, 1.0), rgb(BLUE));
    assert_eq!(halfblock_top_outline(PHYS, 1.8), Color::Rgb(64, 0, 191));
    assert_eq!(halfblock_top_outline(PHYS, 2.4), Color::Rgb(128, 0, 127));
    assert_eq!(halfblock_top_outline(PHYS, 4.0), rgb(RED));
    for h in [1.0, 1.8, 2.4, 4.0] {
        assert_eq!(halfblock_top_outline(LayerId::BLOCKS, h), rgb(RED));
    }
}

#[test]
fn braille_keeps_every_physical_outline() {
    let braille = |layer| {
        let mut scene = chip();
        scene.push(rect(
            layer,
            None,
            (p(2.0, 1.0), p(12.0, 1.25)),
            Some(BLUE),
            RED,
        ));
        let mut buf = Buffer::empty(Rect::new(0, 0, 16, 4));
        BrailleSurface::default().render(
            &scene,
            &Camera::default(),
            None,
            buf.area,
            &mut buf,
            ctx(false),
        );
        buf
    };
    assert_eq!(braille(PHYS), braille(LayerId::BLOCKS));
}

// --- Thin wires ------------------------------------------------------------

/// Scenes for the thin-wire tests: CAD (no die) and Auto (a die under the
/// whole 16 × 10 canvas, so the CAD shapes are faded to 15 %).
fn thin_scenes() -> [(Scene, FrameContext); 2] {
    let mut auto = chip();
    auto.die_map = Some(Arc::new(die(Aabb::new(0.0, 0.0, 16.0, 10.0))));
    [(chip(), ctx(false)), (auto, ctx(true))]
}

/// Dots of the 16 × 10 Half-block canvas that `shape` changes.
fn halfblock_trace(shape: SceneItem) -> Vec<Vec<(u16, u16)>> {
    thin_scenes()
        .into_iter()
        .map(|(scene, ctx)| {
            let before = halfblock(&scene, Camera::default(), None, (16, 10), ctx);
            let mut with = scene.clone();
            with.push(shape.clone());
            changed_dots(
                &before,
                &halfblock(&with, Camera::default(), None, (16, 10), ctx),
            )
        })
        .collect()
}

#[test]
fn halfblock_thin_physical_rects_leave_a_one_dot_trace() {
    // Horizontal, 0.15 dots tall at four sub-dot offsets: no dot centre is
    // inside, yet row 4 shows the shape in CAD and under the die.
    for y0 in [4.0, 4.25, 4.55, 4.8] {
        let corners = (p(2.5, y0 / 2.0), p(12.5, (y0 + 0.15) / 2.0));
        for dots in halfblock_trace(rect(PHYS, None, corners, Some(BLUE), RED)) {
            assert!(dots.len() >= 10, "{y0}: {dots:?}");
            assert!(dots.iter().all(|&(_, y)| y == 4), "{y0}: {dots:?}");
        }
    }
    // Vertical, 0.2 dots wide: column 6.
    let corners = (p(6.2, 1.0), p(6.4, 6.0));
    for dots in halfblock_trace(rect(PHYS, None, corners, Some(BLUE), RED)) {
        assert!(dots.len() >= 10, "{dots:?}");
        assert!(dots.iter().all(|&(x, _)| x == 6), "{dots:?}");
    }
    // One that covers a dot centre is filled there once, not traced over:
    // with an invisible stroke it draws exactly like a schematic fill.
    let fill_only = |layer| {
        let mut scene = chip();
        let corners = (p(2.0, 4.45 / 2.0), p(12.0, 4.6 / 2.0));
        scene.push(rect(
            layer,
            None,
            corners,
            Some(BLUE.with_opacity(128)),
            Rgba { a: 0, ..RED },
        ));
        halfblock(&scene, Camera::default(), None, (16, 10), ctx(false))
    };
    assert_eq!(fill_only(PHYS), fill_only(LayerId::BLOCKS));
}

#[test]
fn halfblock_thin_ribbons_are_traced_along_their_own_path() {
    let straight = polygon(&[p(2.0, 2.1), p(12.0, 2.1), p(12.0, 2.15), p(2.0, 2.15)]);
    for dots in halfblock_trace(straight) {
        assert!(dots.len() >= 10, "{dots:?}");
        assert!(dots.iter().all(|&(_, y)| y == 4), "{dots:?}");
    }
    // A ribbon 0.1 dots thick that jogs down a row at x = 4: no dot centre
    // inside and a bounding box only 1.1 dots tall, so it is traced along
    // its own path, not the box's diagonal (which stays on row 4 to x = 7).
    let bent = polygon(&[
        p(2.0, 2.1),
        p(4.1, 2.1),
        p(4.1, 2.6),
        p(12.0, 2.6),
        p(12.0, 2.65),
        p(4.0, 2.65),
        p(4.0, 2.15),
        p(2.0, 2.15),
    ]);
    for dots in halfblock_trace(bent) {
        assert!(dots.contains(&(3, 4)) && dots.contains(&(8, 5)), "{dots:?}");
        let on_path = |&(x, y): &(u16, u16)| (y == 4 && x <= 4) || (y == 5 && x >= 4);
        assert!(dots.iter().all(on_path), "{dots:?}");
    }
}

/// Pixels of the 128 × 160 px raster that `shape` changes, CAD and Auto.
fn raster_trace(shape: SceneItem) -> Vec<Vec<(u32, u32)>> {
    thin_scenes()
        .into_iter()
        .map(|(scene, ctx)| {
            let before = raster(&scene, Camera::default(), None, (16, 10), ctx);
            let mut with = scene.clone();
            with.push(shape.clone());
            changed_pixels(
                &before,
                &raster(&with, Camera::default(), None, (16, 10), ctx),
            )
        })
        .collect()
}

#[test]
fn raster_thin_physical_shapes_leave_a_one_pixel_trace() {
    // Horizontal rects 0.001 px tall at four sub-pixel offsets, whose fill
    // rounds to nothing: a band along the centreline, one pixel across.
    for y0 in [33.0, 33.25, 33.5, 33.75] {
        let corners = (p(2.5, y0 / 16.0), p(12.5, (y0 + 0.001) / 16.0));
        let mid = y0 + 0.0005;
        for pixels in raster_trace(rect(PHYS, None, corners, Some(BLUE), RED)) {
            assert!(pixels.len() >= 70, "{y0}: {}", pixels.len());
            let rows = (mid - 0.5).floor() as u32..=(mid + 0.5).floor() as u32;
            assert!(
                pixels.iter().all(|(_, y)| rows.contains(y)),
                "{y0}: {pixels:?}"
            );
        }
    }
    // Vertical, 0.001 px wide.
    let corners = (p(6.2, 1.0), p(6.2 + 0.001 / 8.0, 6.0));
    for pixels in raster_trace(rect(PHYS, None, corners, Some(BLUE), RED)) {
        assert!(pixels.len() >= 70, "{}", pixels.len());
        assert!(
            pixels.iter().all(|&(x, _)| (49..=50).contains(&x)),
            "{pixels:?}"
        );
    }
    // A ribbon 0.001 px thick that jogs down a pixel at x = 32 px: its
    // hairline follows the jog, so pixel row 33 stays clear past it, where
    // the bounding box's diagonal would still run.
    let (dx, dy) = (0.001 / 8.0, 0.001 / 16.0);
    let bent = polygon(&[
        p(2.0, 2.1),
        p(4.0 + dx, 2.1),
        p(4.0 + dx, 2.1625),
        p(12.0, 2.1625),
        p(12.0, 2.1625 + dy),
        p(4.0, 2.1625 + dy),
        p(4.0, 2.1 + dy),
        p(2.0, 2.1 + dy),
    ]);
    for pixels in raster_trace(bent) {
        assert!(
            pixels.contains(&(24, 33)) && pixels.contains(&(64, 34)),
            "{pixels:?}"
        );
        assert!(!pixels.contains(&(64, 33)), "{pixels:?}");
        assert!(
            pixels.iter().all(|(_, y)| (32..=36).contains(y)),
            "{pixels:?}"
        );
    }
}

// --- Schematic-only zoom strokes ---------------------------------------------

/// A long horizontal line on `layer` at screen row 5 (pixel row 80) through
/// a camera at `zoom`.
fn line_frame(layer: LayerId, is_bus: bool, zoom: f64) -> RgbaImage {
    let mut scene = Scene::new(ModuleId(0), "top");
    scene.push(line(layer, &[p(0.0, 10.0), p(1000.0, 10.0)], is_bus));
    let camera = Camera {
        offset_x: 0.0,
        offset_y: 10.0 - 5.0 / zoom,
        zoom,
    };
    raster(&scene, camera, None, (30, 10), ctx(false))
}

/// The ink of pixel column 100 of [`line_frame`]: its summed distance from
/// the background.
fn line_ink(layer: LayerId, is_bus: bool, zoom: f64) -> u32 {
    let img = line_frame(layer, is_bus, zoom);
    (0..img.height())
        .map(|y| dist(px(&img, 100, y), BACKGROUND))
        .sum()
}

#[test]
fn raster_strokes_follow_the_zoom_on_schematic_lines_only() {
    // At zoom 1 schematic wires and buses draw exactly like the fixed
    // P&R wire and selected DRC edge.
    assert!(line_frame(LayerId::WIRES, false, 1.0) == line_frame(LayerId::METAL1, false, 1.0));
    assert!(line_frame(LayerId::BUSES, true, 1.0) == line_frame(LayerId::DRC_MARKERS, true, 1.0));
    // Zoomed in, the schematic lines thicken; P&R and DRC do not change.
    let wire = line_ink(LayerId::WIRES, false, 4.0);
    let metal = line_ink(LayerId::METAL1, false, 4.0);
    assert!(wire * 10 > metal * 13, "{wire} vs {metal}");
    let bus = line_ink(LayerId::BUSES, true, 4.0);
    let edge = line_ink(LayerId::DRC_MARKERS, true, 4.0);
    assert!(bus * 10 > edge * 15, "{bus} vs {edge}");
    assert_eq!(metal, line_ink(LayerId::METAL1, false, 1.0));
    assert_eq!(edge, line_ink(LayerId::DRC_MARKERS, true, 1.0));
    // Zoomed out, buses thin while the DRC edge keeps its width.
    assert!(line_ink(LayerId::BUSES, true, 0.5) < line_ink(LayerId::DRC_MARKERS, true, 0.5));
}

#[test]
fn raster_one_bit_wires_thicken_smoothly_above_zoom_1() {
    let zooms = [1.0, 1.001, 1.01, 1.1, 1.5, 2.0, 2.5, 3.0, 4.0];
    let inks = zooms.map(|z| line_ink(LayerId::WIRES, false, z));
    // No jump from the hairline to the first widened stroke.
    let (hair, first) = (f64::from(inks[0]), f64::from(inks[1]));
    assert!((first / hair - 1.0).abs() < 0.15, "{inks:?}");
    assert!(inks[1..].windows(2).all(|w| w[0] <= w[1]), "{inks:?}");
    assert!(inks[8] > inks[0], "{inks:?}");
}

// --- Overlays during a selection ------------------------------------------

/// A selectable block, RC and DRC overlay boxes at their native alpha, and
/// an unselected schematic box.
fn overlay_scene() -> Scene {
    let mut scene = Scene::new(ModuleId(0), "top");
    for id in [LayerId::PARASITIC_RC, LayerId::DRC_MARKERS] {
        scene.layers.push(Layer {
            z_order: 1000,
            ..layer(id, true, 255)
        });
    }
    scene.push(rect(
        LayerId::BLOCKS,
        Some(CELL),
        (p(2.0, 1.0), p(8.0, 4.0)),
        None,
        RED,
    ));
    let rc = RC.with_opacity(210);
    scene.push(rect(
        LayerId::PARASITIC_RC,
        None,
        (p(10.0, 1.0), p(20.0, 4.0)),
        Some(rc),
        rc,
    ));
    let drc = (p(22.0, 1.0), p(30.0, 4.0));
    scene.push(rect(
        LayerId::DRC_MARKERS,
        None,
        drc,
        Some(DRC.with_opacity(64)),
        DRC,
    ));
    scene.push(rect(
        LayerId::BLOCKS,
        Some(OTHER),
        (p(2.0, 6.0), p(30.0, 9.0)),
        Some(BLUE),
        RED,
    ));
    scene
}

#[test]
fn overlays_keep_their_colour_and_alpha_while_a_cell_is_selected() {
    let scene = overlay_scene();
    let (rc, drc, other) = ((15, 5), (26, 5), (16, 15));
    let plain = halfblock(&scene, Camera::default(), None, (32, 10), ctx(false));
    let picked = halfblock(&scene, Camera::default(), Some(CELL), (32, 10), ctx(false));
    for (x, y) in [rc, drc] {
        assert_eq!(dot(&picked, x, y), dot(&plain, x, y), "({x}, {y})");
    }
    assert_ne!(
        dot(&picked, other.0, other.1),
        dot(&plain, other.0, other.1)
    );
    // Blended at 210 and 64 over the background, not forced opaque.
    assert_eq!(
        dot(&plain, rc.0, rc.1),
        rgb(RC.with_opacity(210).blend_over(BACKGROUND))
    );
    assert_ne!(dot(&plain, rc.0, rc.1), rgb(RC));
    assert_ne!(dot(&plain, drc.0, drc.1), rgb(DRC));

    let plain = raster(&scene, Camera::default(), None, (32, 10), ctx(false));
    let picked = raster(&scene, Camera::default(), Some(CELL), (32, 10), ctx(false));
    for (x, y) in [(120, 40), (208, 40)] {
        assert_eq!(px(&picked, x, y), px(&plain, x, y), "({x}, {y})");
    }
    assert_ne!(px(&picked, 128, 120), px(&plain, 128, 120));
    assert_ne!(px(&plain, 120, 40), RC);
    assert_ne!(px(&plain, 208, 40), DRC);
}

// --- Optical die view -----------------------------------------------------------

#[test]
fn halfblock_die_view_shades_the_die_inside_a_bevel() {
    let scene = die_chip();
    let buf = halfblock(&scene, Camera::default(), None, DIE_CANVAS, ctx(true));
    // The die covers dots 10..50 both ways; outside it, the background.
    assert_eq!(dot(&buf, 30, 4), rgb(BACKGROUND));
    assert_eq!(dot(&buf, 55, 30), rgb(BACKGROUND));
    // A one-dot bevel on all four sides of the 40-dot die.
    for (x, y) in [(10, 30), (49, 30), (30, 10), (30, 49), (10, 10), (49, 49)] {
        assert_eq!(dot(&buf, x, y), rgb(BEVEL), "({x}, {y})");
    }
    assert_eq!(buf[(10, 15)].bg, rgb(BEVEL));
    // Inside, each dot centre takes the die's shade at its place.
    for (x, y) in [(11, 11), (20, 31), (30, 20), (48, 48)] {
        let want = shade(&scene, (f64::from(x), f64::from(y)), (10.0, 10.0), 40.0);
        assert_eq!(dot(&buf, x, y), rgb(want), "({x}, {y})");
    }
    assert_ne!(dot(&buf, 11, 30), dot(&buf, 48, 30));
}

#[test]
fn raster_die_view_shades_the_die_inside_a_bevel() {
    let scene = die_chip();
    let img = raster(&scene, Camera::default(), None, DIE_CANVAS, ctx(true));
    // Projected to pixels 80..400 both ways.
    assert_eq!(px(&img, 200, 40), BACKGROUND);
    for (x, y) in [(80, 200), (399, 200), (200, 80), (200, 399)] {
        assert_eq!(px(&img, x, y), BEVEL, "({x}, {y})");
    }
    for (x, y) in [(81, 81), (200, 240), (398, 398)] {
        let want = shade(&scene, (f64::from(x), f64::from(y)), (80.0, 80.0), 320.0);
        assert_eq!(px(&img, x, y), want, "({x}, {y})");
    }
}

#[test]
fn a_hidden_or_faded_physical_layer_or_cad_mode_bypasses_the_die_view() {
    let mut scene = die_chip();
    scene.push(rect(
        PHYS,
        None,
        (p(20.0, 10.0), p(30.0, 15.0)),
        Some(BLUE),
        RED,
    ));
    let cad = |scene: &Scene, ctx| {
        let mut bare = scene.clone();
        bare.die_map = None;
        let want = halfblock(&bare, Camera::default(), None, DIE_CANVAS, ctx);
        let got = halfblock(scene, Camera::default(), None, DIE_CANVAS, ctx);
        let (want_px, got_px) = (
            raster(&bare, Camera::default(), None, DIE_CANVAS, ctx),
            raster(scene, Camera::default(), None, DIE_CANVAS, ctx),
        );
        got == want && got_px == want_px
    };
    assert!(!cad(&scene, ctx(true)), "die view not drawn");
    assert!(cad(&scene, ctx(false)), "CAD mode draws the die");
    for (visible, opacity) in [(false, 255), (true, 200)] {
        let mut faded = scene.clone();
        for l in faded.layers.iter_mut().filter(|l| l.id == PHYS) {
            (l.visible, l.opacity) = (visible, opacity);
        }
        assert!(cad(&faded, ctx(true)), "{visible} {opacity}");
    }
    // Zoomed in until the die is far larger than the canvas: CAD again.
    let zoomed = Camera {
        zoom: 8.0,
        ..Camera::default()
    };
    let bare = Scene {
        die_map: None,
        ..scene.clone()
    };
    assert_eq!(
        halfblock(&scene, zoomed, None, DIE_CANVAS, ctx(true)),
        halfblock(&bare, zoomed, None, DIE_CANVAS, ctx(true))
    );
}

#[test]
fn a_die_partly_off_screen_keeps_its_shading_in_place() {
    let scene = die_chip();
    let still = halfblock(&scene, Camera::default(), None, DIE_CANVAS, ctx(true));
    let mut panned = Camera::default();
    panned.pan(15.0, 0.0);
    let moved = halfblock(&scene, panned, None, DIE_CANVAS, ctx(true));
    // Dots 0..35 of the panned frame are dots 15..50 of the still one;
    // the left bevel is off-screen and not drawn at the canvas edge.
    for y in 10..50 {
        for x in 0..35 {
            assert_eq!(dot(&moved, x, y), dot(&still, x + 15, y), "({x}, {y})");
        }
    }
    assert_ne!(dot(&moved, 0, 30), rgb(BEVEL));

    let still = raster(&scene, Camera::default(), None, DIE_CANVAS, ctx(true));
    let moved = raster(&scene, panned, None, DIE_CANVAS, ctx(true));
    for y in (80..400).step_by(7) {
        for x in 0..280 {
            assert_eq!(px(&moved, x, y), px(&still, x + 120, y), "({x}, {y})");
        }
    }
    assert_ne!(px(&moved, 0, 200), BEVEL);
}

#[test]
fn the_die_view_fades_physical_cad_but_not_selection_overlays_or_schematics() {
    let mut scene = die_chip();
    scene.layers.push(Layer {
        z_order: 1000,
        ..layer(LayerId::DRC_MARKERS, true, 255)
    });
    let filled = (p(14.0, 7.0), p(22.0, 12.0));
    scene.push(rect(PHYS, Some(CELL), filled, Some(BLUE), RED));
    scene.push(rect(PHYS, None, (p(26.0, 7.0), p(34.0, 12.0)), None, RED));
    scene.push(rect(
        LayerId::DRC_MARKERS,
        None,
        (p(38.0, 7.0), p(46.0, 12.0)),
        Some(DRC),
        DRC,
    ));
    scene.push(rect(
        LayerId::BLOCKS,
        None,
        (p(14.0, 16.0), p(22.0, 21.0)),
        Some(BLUE),
        RED,
    ));
    let buf = halfblock(&scene, Camera::default(), None, DIE_CANVAS, ctx(true));
    let under = |x: u16, y: u16| shade(&scene, (f64::from(x), f64::from(y)), (10.0, 10.0), 40.0);
    let colour = |c: Color| match c {
        Color::Rgb(r, g, b) => Rgba::rgb(r, g, b),
        other => panic!("{other:?}"),
    };
    // A filled physical shape keeps 15 % of its fill over the die.
    let fill = colour(dot(&buf, 18, 19));
    assert!(dist(fill, under(18, 19)) < dist(fill, BLUE) / 3, "{fill:?}");
    // An outline-only one keeps 45 % of its stroke (top edge at dot 14).
    let edge = colour(dot(&buf, 30, 14));
    assert!((100..=140).contains(&edge.r), "{edge:?}");
    // The overlay and the schematic box keep their opaque fills.
    assert_eq!(dot(&buf, 42, 19), rgb(DRC));
    assert_eq!(dot(&buf, 18, 37), rgb(BLUE));
    // The selected shape is drawn at full strength.
    let picked = halfblock(&scene, Camera::default(), Some(CELL), DIE_CANVAS, ctx(true));
    assert_eq!(dot(&picked, 18, 19), rgb(BLUE));

    let img = raster(&scene, Camera::default(), None, DIE_CANVAS, ctx(true));
    let under = shade(&scene, (144.0, 150.0), (80.0, 80.0), 320.0);
    let fill = px(&img, 144, 150);
    assert!(dist(fill, under) < dist(fill, BLUE) / 3, "{fill:?}");
    assert_eq!(px(&img, 336, 150), DRC);
    assert_eq!(px(&img, 144, 296), BLUE);
    let picked = raster(&scene, Camera::default(), Some(CELL), DIE_CANVAS, ctx(true));
    assert_eq!(px(&picked, 144, 150), BLUE);
}

// --- Graphics surface caching ---------------------------------------------

fn kitty() -> Box<dyn RenderSurface> {
    let caps = TerminalCaps {
        in_tmux: false,
        kitty: true,
        sixel: false,
        picker: Some(Picker::halfblocks()),
    };
    create_surface(SurfaceKind::Kitty, &caps).unwrap()
}

/// Draws one frame of [`die_chip`] and tells whether it sends an image.
fn transmits(surface: &mut dyn RenderSurface, ctx: FrameContext) -> bool {
    let mut buf = Buffer::empty(Rect::new(0, 0, 60, 30));
    surface.render(
        &die_chip(),
        &Camera::default(),
        None,
        buf.area,
        &mut buf,
        ctx,
    );
    buf[(0, 0)].symbol().contains("\x1b_G")
}

#[test]
fn kitty_resends_on_a_die_view_flip_but_not_when_interaction_ends() {
    let mut surface = kitty();
    let s = surface.as_mut();
    let frame = |die_view, interactive| FrameContext {
        scene_gen: 1,
        interactive,
        die_view,
        ..FrameContext::default()
    };
    assert!(transmits(s, frame(true, false)));
    assert!(!transmits(s, frame(true, false)));
    // `D` toggles the die view: a different image.
    assert!(transmits(s, frame(false, false)));
    assert!(!transmits(s, frame(false, false)));
    assert!(transmits(s, frame(true, false)));
    // Starting and ending an interaction on the same view is a cache hit.
    assert!(!transmits(s, frame(true, true)));
    assert!(!transmits(s, frame(true, false)));
}
