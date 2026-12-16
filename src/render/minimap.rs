//! Whole-scene overview in Braille dots with the visible part outlined.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Clear, Widget};

use super::box_tui::{HIGHLIGHT_RGBA, Tone, rgb};
use super::braille::Dots;
use super::pixel::{BACKGROUND, Ink, Pen, PenScratch};
use crate::scene::{Camera, Point, Primitive, Scene, SceneItem};

/// Fits `scene.bounds` into `area` (2×4 dots per cell) and outlines what
/// `camera` shows on a canvas of `canvas_area`'s size.
pub fn render_minimap(
    scene: &Scene,
    camera: &Camera,
    canvas_area: Rect,
    area: Rect,
    buf: &mut Buffer,
) {
    let mut dots = Dots::new(area);
    let fit = draw_base(scene, area, &mut dots);
    draw_viewport(&mut dots, &fit, camera, canvas_area, area, buf);
}

/// [`render_minimap`] that redraws the scene only when `source_gen` (the
/// scene's generation: equal non-zero values mean unchanged items and
/// layers, 0 means unknown) or `area` changes; a camera move redraws only the
/// outline.
#[derive(Default)]
pub struct MinimapCache {
    base: Option<(u64, Rect, Camera, Dots)>,
    /// The base plus this frame's outline.
    scratch: Dots,
}

impl MinimapCache {
    pub fn render(
        &mut self,
        source_gen: u64,
        scene: &Scene,
        camera: &Camera,
        canvas_area: Rect,
        area: Rect,
        buf: &mut Buffer,
    ) {
        let base = match self.base.take() {
            Some(base) if source_gen != 0 && base.0 == source_gen && base.1 == area => base,
            stale => {
                let mut dots = stale.map(|(.., dots)| dots).unwrap_or_default();
                dots.reset(area);
                let fit = draw_base(scene, area, &mut dots);
                (source_gen, area, fit, dots)
            }
        };
        let (_, _, fit, dots) = self.base.insert(base);
        self.scratch.copy_from(dots);
        draw_viewport(&mut self.scratch, fit, camera, canvas_area, area, buf);
    }
}

/// Draws the scene fitted into `area` into the empty `dots`, without the
/// viewport outline, and returns the fitting camera. Items go in drawing
/// order, by z-order and then by index: one pass over the items for each
/// z-order drawn, so nothing is collected per item.
fn draw_base(scene: &Scene, area: Rect, dots: &mut Dots) -> Camera {
    let bounds = scene.bounds;
    let (w, h) = (f64::from(area.width), f64::from(area.height));
    let zoom = (w / bounds.width().max(1.0)).min(h / bounds.height().max(1.0));
    let center = bounds.center();
    let fit = Camera {
        offset_x: center.x - w * 0.5 / zoom,
        offset_y: center.y - h * 0.5 / zoom,
        zoom,
    };

    let mut scratch = PenScratch::default();
    let mut pen = Pen {
        canvas: dots,
        camera: &fit,
        sx: 2.0,
        sy: 4.0,
        scratch: &mut scratch,
    };
    let layers = scene.layer_lookup();
    let drawn = |item: &SceneItem| {
        !matches!(
            item.primitive,
            Primitive::Marker { .. } | Primitive::Label { .. }
        ) && layers.visible(item.layer)
            && item.intersects_aabb(bounds)
    };
    let mut zs: Vec<i32> = Vec::new();
    for item in scene.items.iter().filter(|i| drawn(i)) {
        if let Err(at) = zs.binary_search(&layers.z_order(item.layer)) {
            zs.insert(at, layers.z_order(item.layer));
        }
    }
    for z in zs {
        let pass = scene.items.iter();
        for item in pass.filter(|i| layers.z_order(i.layer) == z && drawn(i)) {
            let ink = |c| Ink::new(Tone::Dim, c);
            match &item.primitive {
                Primitive::Rect {
                    min, max, stroke, ..
                } => pen.rect(*min, *max, false, ink(*stroke)),
                Primitive::Symbol(sym) => pen.rect(sym.min, sym.max, false, ink(sym.stroke)),
                Primitive::Polyline { points, stroke, .. } => {
                    pen.polyline(points, false, ink(*stroke));
                }
                Primitive::Polygon { points, stroke, .. } => {
                    if points.len() >= 2 {
                        pen.polygon_outline(points, ink(*stroke));
                    }
                }
                Primitive::Marker { .. } | Primitive::Label { .. } => {}
            }
        }
    }
    fit
}

/// Outlines what `camera` shows over `dots` and writes them to `area`.
fn draw_viewport(
    dots: &mut Dots,
    fit: &Camera,
    camera: &Camera,
    canvas_area: Rect,
    area: Rect,
    buf: &mut Buffer,
) {
    Clear.render(area, buf);
    buf.set_style(area, Style::new().bg(rgb(BACKGROUND)));
    let view = camera.viewport_aabb(f64::from(canvas_area.width), f64::from(canvas_area.height));
    let ink = Ink {
        color: HIGHLIGHT_RGBA,
        bold: true,
    };
    let mut scratch = PenScratch::default();
    Pen {
        canvas: dots,
        camera: fit,
        sx: 2.0,
        sy: 4.0,
        scratch: &mut scratch,
    }
    .rect(
        Point::new(view.min_x, view.min_y),
        Point::new(view.max_x, view.max_y),
        false,
        ink,
    );
    dots.flush(area, buf);
}
