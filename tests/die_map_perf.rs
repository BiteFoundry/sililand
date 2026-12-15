//! The optical die view's row shading against the scalar `DieMap::shade_uv`:
//! every die pixel within 1 LSB of the single per-pixel loop it replaced, the
//! bevel blended once, maps wider than the row buffer, and the release
//! 1500 x 900 frame (`--ignored`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use image::RgbaImage;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use sililand::ir::ModuleId;
use sililand::phys::{DieMap, DieTile, die_blend};
use sililand::render::{
    FrameContext, HalfBlockSurface, RenderSurface, rasterize_scene_with_context,
};
use sililand::scene::{Aabb, Camera, Point, Rgba, Scene};

const BACKGROUND: Rgba = Rgba::rgb(14, 16, 22);
const BEVEL: Rgba = Rgba::rgb(0x26, 0x30, 0x44);
const FONT: (u16, u16) = (8, 16);
const CTX: FrameContext = FrameContext {
    scene_gen: 0,
    obscured: false,
    interactive: false,
    die_view: true,
    label_mode: sililand::render::LabelMode::Auto,
};

/// A `width x height` map over `bounds` with every tile lit and every
/// optical channel varying from one tile to the next.
fn dense_die(width: u16, height: u16, bounds: Aabb) -> DieMap {
    let mut s = 0x9E37_79B9_u32;
    let tiles = (0..usize::from(width) * usize::from(height))
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let [a, b, c, d] = s.to_le_bytes();
            DieTile {
                density: a.max(1),
                stack_height: b,
                anisotropy: c as i8,
                grating: d,
            }
        })
        .collect();
    DieMap {
        bounds,
        width,
        height,
        tiles,
    }
}

/// An empty scene (no layers, so the die view is never bypassed) over `die`.
fn die_scene(die: DieMap) -> Scene {
    let mut scene = Scene::new(ModuleId(0), "die");
    scene.die_map = Some(Arc::new(die));
    scene
}

fn blend(bg: Rgba, c: Rgba, k: u32) -> Rgba {
    if k >= 255 {
        return c;
    }
    let mix = |s: u8, d: u8| ((u32::from(s) * k + u32::from(d) * (255 - k) + 127) / 255) as u8;
    Rgba::rgb(mix(c.r, bg.r), mix(c.g, bg.g), mix(c.b, bg.b))
}

/// The die view as the single per-pixel loop drew it: each pixel centre on
/// the projected die takes `shade_uv` there, or the bevel on the die's
/// outermost pixels, blended the die mix of the way over the background.
fn expected(scene: &Scene, camera: &Camera, area: Rect, (fw, fh): (u16, u16)) -> Vec<Rgba> {
    let die = scene.die_map.as_deref().unwrap();
    let (w, h) = (
        i32::from(area.width) * i32::from(fw),
        i32::from(area.height) * i32::from(fh),
    );
    let corner = |x, y| {
        let (sx, sy) = camera.world_to_screen(Point::new(x, y));
        (sx * f64::from(fw), sy * f64::from(fh))
    };
    let (x0, y0) = corner(die.bounds.min_x, die.bounds.min_y);
    let (x1, y1) = corner(die.bounds.max_x, die.bounds.max_y);
    let span = |a: f64, b: f64| (a - 0.5).ceil() as i32..(b - 0.5).ceil() as i32;
    let (cols, rows) = (span(x0, x1), span(y0, y1));
    let k = (die_blend(die.bounds, camera, area) * 255.0 + 0.5) as u32;
    let mut out = vec![BACKGROUND; (w * h) as usize];
    if k == 0 {
        return out;
    }
    for y in rows.start.max(0)..rows.end.min(h) {
        for x in cols.start.max(0)..cols.end.min(w) {
            let edge = x == cols.start || x == cols.end - 1 || y == rows.start || y == rows.end - 1;
            let c = if edge {
                BEVEL
            } else {
                let u = (f64::from(x) + 0.5 - x0) / (x1 - x0);
                die.shade_uv(u as f32, ((f64::from(y) + 0.5 - y0) / (y1 - y0)) as f32)
            };
            out[(y * w + x) as usize] = blend(BACKGROUND, c, k);
        }
    }
    out
}

/// The largest channel difference between `got` and `want`, and how many
/// pixels the die changed from the background.
fn compare(got: impl Iterator<Item = Rgba>, want: &[Rgba]) -> (u8, usize) {
    let mut lit = 0;
    let mut worst = 0;
    for (g, w) in got.zip(want) {
        worst = [g.r.abs_diff(w.r), g.g.abs_diff(w.g), g.b.abs_diff(w.b)]
            .into_iter()
            .fold(worst, u8::max);
        lit += usize::from(*w != BACKGROUND);
    }
    (worst, lit)
}

fn pixels(img: &RgbaImage) -> impl Iterator<Item = Rgba> + '_ {
    img.pixels().map(|p| Rgba::rgb(p.0[0], p.0[1], p.0[2]))
}

fn raster(scene: &Scene, camera: &Camera, area: Rect, font: (u16, u16)) -> RgbaImage {
    rasterize_scene_with_context(scene, camera, None, area, font, CTX).to_rgba8()
}

/// `camera` over a 48 x 20 canvas: the raster matches the single loop.
fn assert_raster_matches(scene: &Scene, camera: &Camera, tolerance: u8) -> usize {
    let area = Rect::new(0, 0, 48, 20);
    let img = raster(scene, camera, area, FONT);
    let (worst, lit) = compare(pixels(&img), &expected(scene, camera, area, FONT));
    assert!(worst <= tolerance, "{worst} LSB through {camera:?}");
    lit
}

fn camera(offset_x: f64, offset_y: f64, zoom: f64) -> Camera {
    Camera {
        offset_x,
        offset_y,
        zoom,
    }
}

#[test]
fn raster_die_rows_stay_within_one_lsb_of_shade_uv_through_any_camera() {
    // 40 x 16 cells of a 48 x 20 canvas: 320 x 256 px, fully mixed in.
    let scene = die_scene(dense_die(256, 256, Aabb::new(4.0, 2.0, 44.0, 18.0)));
    let die = scene.die_map.as_deref().unwrap();
    let area = Rect::new(0, 0, 48, 20);
    let cameras = [
        Camera::default(),
        camera(10.0, 5.0, 1.0),   // clipped left and top: column 0 is interior
        camera(-20.0, -8.0, 1.0), // clipped right and bottom
        camera(0.33, -0.71, 0.937), // fractional edges
        camera(2.0, 1.0, 3.0),    // top-left corner only, mid mix
        camera(30.0, 12.0, 3.0),  // interior only, mid mix
    ];
    for cam in &cameras {
        assert!(assert_raster_matches(&scene, cam, 1) > 1000, "{cam:?}");
    }
    let mix = die_blend(die.bounds, &cameras[4], area);
    assert!(mix > 0.3 && mix < 0.9, "mid mix {mix}");
    // Off-screen: nothing drawn.
    assert_eq!(
        assert_raster_matches(&scene, &camera(100.0, 100.0, 1.0), 0),
        0
    );
}

#[test]
fn a_mid_mix_corner_blends_its_bevel_once() {
    let scene = die_scene(dense_die(64, 64, Aabb::new(4.0, 2.0, 44.0, 18.0)));
    let cam = camera(2.0, 1.0, 3.0);
    let area = Rect::new(0, 0, 48, 20);
    let img = raster(&scene, &cam, area, FONT);
    let k = (die_blend(Aabb::new(4.0, 2.0, 44.0, 18.0), &cam, area) * 255.0 + 0.5) as u32;
    let once = blend(BACKGROUND, BEVEL, k);
    // The die starts at pixel (48, 48): its corner, top row and left column.
    for (x, y) in [(48, 48), (100, 48), (48, 100)] {
        assert_eq!(
            Rgba::rgb(img[(x, y)].0[0], img[(x, y)].0[1], img[(x, y)].0[2]),
            once
        );
    }
    assert_ne!(blend(once, BEVEL, k), once);
}

#[test]
fn one_by_n_n_by_one_and_one_pixel_dies_are_all_bevel() {
    for (n, m) in [(1, 1), (1, 5), (5, 1), (2, 2), (3, 3), (2, 7)] {
        // Font (8, 16) at zoom 1: n x m pixels from pixel (40, 48).
        let bounds = Aabb::new(
            5.0,
            3.0,
            5.0 + f64::from(n) / 8.0,
            3.0 + f64::from(m) / 16.0,
        );
        let scene = die_scene(dense_die(4, 4, bounds));
        let img = raster(&scene, &Camera::default(), Rect::new(0, 0, 12, 6), FONT);
        let want = expected(&scene, &Camera::default(), Rect::new(0, 0, 12, 6), FONT);
        assert_eq!(
            compare(pixels(&img), &want),
            (0, (n * m) as usize),
            "{n} x {m}"
        );
        // Only a 3 x 3 die has an interior pixel.
        let bevel = want.iter().filter(|&&c| c == BEVEL).count();
        assert_eq!(bevel, (n * m - u32::from(n == 3)) as usize, "{n} x {m}");
    }
}

#[test]
fn sharp_two_by_two_tiles_and_maps_wider_than_the_row_buffer_match_shade_uv() {
    let corners = [
        (255, 0, -127, 0),
        (1, 255, 127, 255),
        (128, 64, 0, 255),
        (0, 0, 0, 0),
    ]
    .map(|(density, stack_height, anisotropy, grating)| DieTile {
        density,
        stack_height,
        anisotropy,
        grating,
    });
    let bounds = Aabb::new(4.0, 2.0, 44.0, 18.0);
    let sharp = die_scene(DieMap {
        bounds,
        width: 2,
        height: 2,
        tiles: corners.to_vec(),
    });
    // 300 tiles across: past the 256-tile row buffer, shaded pixel by pixel.
    let wide = die_scene(dense_die(300, 3, bounds));
    for cam in [
        Camera::default(),
        camera(10.0, 5.0, 1.0),
        camera(0.33, -0.71, 0.937),
    ] {
        assert!(assert_raster_matches(&sharp, &cam, 1) > 1000);
        assert!(assert_raster_matches(&wide, &cam, 1) > 1000);
    }
}

/// The colour of Half-block dot `(x, y)`: the top dot of a `▀` cell is its
/// foreground, every other dot its background.
fn dot(buf: &Buffer, x: u16, y: u16) -> Rgba {
    let cell = &buf[(x, y / 2)];
    let c = if cell.symbol() == "▀" && y.is_multiple_of(2) {
        cell.fg
    } else {
        cell.bg
    };
    match c {
        Color::Rgb(r, g, b) => Rgba::rgb(r, g, b),
        other => panic!("dot ({x}, {y}) is {other:?}"),
    }
}

#[test]
fn halfblock_die_dots_stay_within_one_lsb_of_shade_uv() {
    let scene = die_scene(dense_die(256, 256, Aabb::new(4.0, 2.0, 44.0, 18.0)));
    let area = Rect::new(0, 0, 48, 20);
    for cam in [
        Camera::default(),
        camera(10.0, 5.0, 1.0),
        camera(-20.0, -8.0, 1.0),
    ] {
        let mut buf = Buffer::empty(area);
        HalfBlockSurface::default().render(&scene, &cam, None, area, &mut buf, CTX);
        let got = (0..40).flat_map(|y| (0..48).map(move |x| (x, y)));
        let got: Vec<Rgba> = got.map(|(x, y)| dot(&buf, x, y)).collect();
        let (worst, lit) = compare(got.into_iter(), &expected(&scene, &cam, area, (1, 2)));
        assert!(
            worst <= 1 && lit > 400,
            "{worst} LSB, {lit} dots through {cam:?}"
        );
    }
}

/// The median of `runs` timings after three warm-up runs, in ms.
fn median_ms(runs: usize, mut run: impl FnMut() -> Duration) -> f64 {
    for _ in 0..3 {
        run();
    }
    let mut ms: Vec<f64> = (0..runs).map(|_| run().as_secs_f64() * 1e3).collect();
    ms.sort_by(f64::total_cmp);
    ms[runs / 2]
}

/// RC06: a 1500 x 900 raster of an empty scene over a dense 256 x 256 map
/// filling the canvas at mix 1, the public fresh-pixmap path, against the
/// scalar per-pixel loop it replaced on the same work. Preparation, the
/// comparison and image encoding stay outside the timer.
#[test]
#[ignore = "release timing: cargo test --release --test die_map_perf -- --ignored --nocapture"]
fn release_1500x900_die_frame_takes_under_8_ms() {
    let (area, font) = (Rect::new(0, 0, 150, 45), (10, 20));
    let scene = die_scene(dense_die(256, 256, Aabb::new(0.0, 0.0, 150.0, 45.0)));
    let die = scene.die_map.as_deref().unwrap();
    let cam = Camera::default();
    assert_eq!(die_blend(die.bounds, &cam, area), 1.0);
    let want = expected(&scene, &cam, area, font);
    let (worst, lit) = compare(pixels(&raster(&scene, &cam, area, font)), &want);
    assert!(worst <= 1 && lit == 1500 * 900, "{worst} LSB, {lit} px");

    let fresh = median_ms(15, || {
        let start = Instant::now();
        let img = rasterize_scene_with_context(&scene, &cam, None, area, font, CTX);
        let took = start.elapsed();
        drop(std::hint::black_box(img));
        took
    });
    let bare = median_ms(15, || {
        let start = Instant::now();
        let ctx = FrameContext {
            die_view: false,
            ..CTX
        };
        let img = rasterize_scene_with_context(&scene, &cam, None, area, font, ctx);
        let took = start.elapsed();
        drop(std::hint::black_box(img));
        took
    });
    let scalar = median_ms(15, || {
        let start = Instant::now();
        std::hint::black_box(expected(&scene, &cam, area, font));
        start.elapsed()
    });
    println!(
        "die_map_perf: 1500x900 die frame {fresh:.2} ms (fresh raster; {bare:.2} ms without the die), scalar shade_uv loop {scalar:.2} ms"
    );
    #[cfg(not(debug_assertions))]
    assert!(fresh < 8.0, "1500x900 die frame {fresh:.2} ms");
}
