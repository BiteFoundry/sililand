//! Braille surface: every canvas cell is a 2×4 grid of dots.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::box_tui::{TextFrameCache, TextFrameKey, draw_placed_label, rgb};
use super::pixel::{BACKGROUND, Canvas, Ink, PixelScratch, draw_scene};
use super::{FrameContext, RenderSurface, SurfaceKind};
use crate::ir::DesignRef;
use crate::scene::{Camera, Scene};

/// Braille bit of the dot at `[row][column]` inside a cell.
const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// Dot bits and the last ink per cell; a cell shows one colour.
#[derive(Debug, Default)]
pub(super) struct Dots {
    width: i32,
    height: i32,
    cells: Vec<(u8, Option<Ink>)>,
}

impl Dots {
    pub(super) fn new(area: Rect) -> Self {
        let mut dots = Self::default();
        dots.reset(area);
        dots
    }

    /// No dots on a grid of `area`'s size, reusing the allocation.
    pub(super) fn reset(&mut self, area: Rect) {
        self.width = i32::from(area.width);
        self.height = i32::from(area.height);
        self.cells.clear();
        self.cells.resize(
            usize::from(area.width) * usize::from(area.height),
            (0, None),
        );
    }

    /// Becomes a copy of `other`, reusing the allocation.
    pub(super) fn copy_from(&mut self, other: &Dots) {
        self.width = other.width;
        self.height = other.height;
        self.cells.clone_from(&other.cells);
    }

    pub(super) fn flush(&self, area: Rect, buf: &mut Buffer) {
        for (i, (bits, ink)) in self.cells.iter().enumerate() {
            let Some(ink) = ink else { continue };
            let pos = (
                area.x + (i % area.width as usize) as u16,
                area.y + (i / area.width as usize) as u16,
            );
            let color = if ink.color.a < 255 {
                ink.color.blend_over(BACKGROUND)
            } else {
                ink.color
            };
            let mut style = Style::new().fg(rgb(color));
            if ink.bold {
                style = style.add_modifier(Modifier::BOLD);
            }
            let glyph = char::from_u32(0x2800 | u32::from(*bits)).unwrap_or(' ');
            buf[pos].set_char(glyph).set_style(style);
        }
    }
}

impl Canvas for Dots {
    const FILLS: bool = false;

    fn bounds(&self) -> (i32, i32) {
        (self.width * 2, self.height * 4)
    }

    fn plot(&mut self, x: i32, y: i32, ink: Ink) {
        if x < 0 || y < 0 || x >= self.width * 2 || y >= self.height * 4 {
            return;
        }
        let cell = &mut self.cells[(y / 4 * self.width + x / 2) as usize];
        cell.0 |= BITS[(y % 4) as usize][(x % 2) as usize];
        cell.1 = Some(ink);
    }
}

/// Keeps its dots, drawing buffers and last frame from frame to frame.
#[derive(Debug, Default)]
pub struct BrailleSurface {
    dots: Dots,
    scratch: PixelScratch,
    frame: TextFrameCache,
}

impl RenderSurface for BrailleSurface {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::Braille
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
            self.dots.reset(area);
            let layers = draw_scene(
                scene,
                camera,
                highlight,
                (area, (2.0, 4.0)),
                ctx,
                &mut self.dots,
                &mut self.scratch,
            );
            self.dots.flush(area, buf);
            self.scratch.draw_symbol_texts(area, buf);
            for p in self
                .scratch
                .placer
                .place(scene, &layers, camera, highlight, ctx)
            {
                draw_placed_label(area, buf, p, p.text(scene), None);
            }
        });
    }
}
