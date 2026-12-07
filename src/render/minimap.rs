//! Whole-scene overview in Braille dots with the visible part outlined.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Clear, Widget};

use super::box_tui::{HIGHLIGHT_RGBA, Tone, rgb};
use super::braille::Dots;
use super::pixel::{BACKGROUND, Ink, Pen};
use crate::scene::{Camera, Point, Primitive, Scene};

/// Fits `scene.bounds` into `area` (2×4 dots per cell) and outlines what
/// `camera` shows on a canvas of `canvas_area`'s size.
pub fn render_minimap(
    scene: &Scene,
    camera: &Camera,
    canvas_area: Rect,
    area: Rect,
    buf: &mut Buffer,
) {
    Clear.render(area, buf);
    buf.set_style(area, Style::new().bg(rgb(BACKGROUND)));

    let bounds = scene.bounds;
    let (w, h) = (f64::from(area.width), f64::from(area.height));
    let zoom = (w / bounds.width().max(1.0)).min(h / bounds.height().max(1.0));
    let center = bounds.center();
    let fit = Camera {
        offset_x: center.x - w * 0.5 / zoom,
        offset_y: center.y - h * 0.5 / zoom,
        zoom,
    };

    let mut dots = Dots::new(area);
    let mut pen = Pen {
        canvas: &mut dots,
        camera: &fit,
        sx: 2.0,
        sy: 4.0,
    };
    for item in scene.visible_items_in(bounds) {
        let ink = |c| Ink::new(Tone::Dim, c);
        match &item.primitive {
            Primitive::Rect {
                min, max, stroke, ..
            }
            | Primitive::Symbol {
                min, max, stroke, ..
            } => pen.rect(*min, *max, false, ink(*stroke)),
            Primitive::Polyline { points, stroke, .. } => {
                pen.polyline(points, false, ink(*stroke));
            }
            Primitive::Polygon { points, stroke, .. } => {
                if points.len() >= 2 {
                    let mut closed = points.clone();
                    if closed.first() != closed.last() {
                        closed.push(closed[0]);
                    }
                    pen.polyline(&closed, false, ink(*stroke));
                }
            }
            Primitive::Marker { .. } | Primitive::Label { .. } => {}
        }
    }
    let view = camera.viewport_aabb(f64::from(canvas_area.width), f64::from(canvas_area.height));
    let ink = Ink {
        color: HIGHLIGHT_RGBA,
        bold: true,
    };
    pen.rect(
        Point::new(view.min_x, view.min_y),
        Point::new(view.max_x, view.max_y),
        false,
        ink,
    );
    dots.flush(area, buf);
}
