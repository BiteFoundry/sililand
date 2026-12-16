//! Half-block surface: every canvas cell is two stacked RGB pixels drawn
//! as `▀` with the top pixel as foreground and the bottom as background, or
//! as a space on the background colour where both pixels are the same.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::box_tui::{TextFrameCache, TextFrameKey, draw_placed_label, rgb};
use super::pixel::{BACKGROUND, Canvas, Ink, PixelScratch, draw_scene};
use super::{FrameContext, RenderSurface, SurfaceKind};
use crate::ir::DesignRef;
use crate::scene::{Camera, Rgba, Scene};

#[derive(Debug, Default)]
struct Pixels {
    width: i32,
    height: i32,
    px: Vec<Rgba>,
}

impl Pixels {
    /// Two background pixels per cell of `area`, reusing the allocation.
    fn reset(&mut self, area: Rect) {
        self.width = i32::from(area.width);
        self.height = i32::from(area.height) * 2;
        self.px.clear();
        self.px.resize(
            usize::from(area.width) * usize::from(area.height) * 2,
            BACKGROUND,
        );
    }
}

/// `ink` alpha-blended over `dst`.
fn blend(ink: Ink, dst: Rgba) -> Rgba {
    if ink.color.a == 255 {
        return ink.color;
    }
    let a = u16::from(ink.color.a);
    let mix = |s: u8, d: u8| ((u16::from(s) * a + u16::from(d) * (255 - a)) / 255) as u8;
    Rgba::rgb(
        mix(ink.color.r, dst.r),
        mix(ink.color.g, dst.g),
        mix(ink.color.b, dst.b),
    )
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
        *dst = blend(ink, *dst);
    }

    fn fill_span(&mut self, y: i32, x0: i32, x1: i32, ink: Ink) {
        let (x0, x1) = (x0.max(0), x1.min(self.width - 1));
        if y < 0 || y >= self.height || x0 > x1 {
            return;
        }
        let row = (y * self.width) as usize;
        let span = &mut self.px[row + x0 as usize..=row + x1 as usize];
        if ink.color.a == 255 {
            span.fill(ink.color);
        } else {
            for dst in span {
                *dst = blend(ink, *dst);
            }
        }
    }
}

/// Keeps its pixels, drawing buffers and last frame from frame to frame.
#[derive(Debug, Default)]
pub struct HalfBlockSurface {
    pixels: Pixels,
    scratch: PixelScratch,
    frame: TextFrameCache,
}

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
        ctx: FrameContext,
    ) {
        let key = TextFrameKey::new(camera, highlight, area, ctx);
        self.frame.render(key, buf, |buf| {
            let w = usize::from(area.width);
            self.pixels.reset(area);
            let layers = draw_scene(
                scene,
                camera,
                highlight,
                (area, (1.0, 2.0)),
                ctx,
                &mut self.pixels,
                &mut self.scratch,
            );
            for (row, pair) in self.pixels.px.chunks_exact(2 * w.max(1)).enumerate() {
                let (tops, bottoms) = pair.split_at(w);
                for (col, (&top, &bottom)) in tops.iter().zip(bottoms).enumerate() {
                    let pos = (area.x + col as u16, area.y + row as u16);
                    // `Style::reset` drops whatever an earlier frame left in the cell.
                    if top == bottom {
                        buf[pos]
                            .set_symbol(" ")
                            .set_style(Style::reset().bg(rgb(bottom)));
                    } else {
                        buf[pos]
                            .set_symbol("▀")
                            .set_style(Style::reset().fg(rgb(top)).bg(rgb(bottom)));
                    }
                }
            }
            self.scratch.draw_symbol_texts(area, buf);
            // Labels sit on the dark background, not on the bright metal or
            // optical die under them; their neighbours keep their pixels.
            for p in self
                .scratch
                .placer
                .place(scene, &layers, camera, highlight, ctx)
            {
                draw_placed_label(area, buf, p, p.text(scene), Some(BACKGROUND));
            }
        });
    }
}
