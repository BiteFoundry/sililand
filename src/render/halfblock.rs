//! Half-block surface: every canvas cell is two stacked RGB pixels drawn
//! as `▀` with the top pixel as foreground and the bottom as background.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::box_tui::rgb;
use super::pixel::{BACKGROUND, Canvas, Ink, draw_scene, draw_texts};
use super::{RenderSurface, SurfaceKind};
use crate::ir::DesignRef;
use crate::scene::{Camera, Rgba, Scene};

struct Pixels {
    width: i32,
    height: i32,
    px: Vec<Rgba>,
}

impl Canvas for Pixels {
    const FILLS: bool = true;

    fn bounds(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    /// Alpha-blends `ink` over the pixel.
    fn plot(&mut self, x: i32, y: i32, ink: Ink) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        let dst = &mut self.px[(y * self.width + x) as usize];
        let a = u16::from(ink.color.a);
        let mix = |s: u8, d: u8| ((u16::from(s) * a + u16::from(d) * (255 - a)) / 255) as u8;
        *dst = Rgba::rgb(
            mix(ink.color.r, dst.r),
            mix(ink.color.g, dst.g),
            mix(ink.color.b, dst.b),
        );
    }
}

#[derive(Debug, Default)]
pub struct HalfBlockSurface {}

impl RenderSurface for HalfBlockSurface {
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
    ) {
        let (w, h) = (usize::from(area.width), usize::from(area.height));
        let mut pixels = Pixels {
            width: i32::from(area.width),
            height: i32::from(area.height) * 2,
            px: vec![BACKGROUND; w * h * 2],
        };
        let texts = draw_scene(scene, camera, highlight, area, (1.0, 2.0), &mut pixels);
        for row in 0..h {
            for col in 0..w {
                let top = pixels.px[2 * row * w + col];
                let bottom = pixels.px[(2 * row + 1) * w + col];
                let pos = (area.x + col as u16, area.y + row as u16);
                buf[pos]
                    .set_symbol("▀")
                    .set_style(Style::new().fg(rgb(top)).bg(rgb(bottom)));
            }
        }
        draw_texts(camera, area, buf, &texts);
    }
}
