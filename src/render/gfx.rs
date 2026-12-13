//! Kitty and Sixel surfaces: the rasterized scene sent as a terminal image.

use std::fmt::Write as _;
use std::io::{IsTerminal, Write as _};

use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use ratatui::style::{Color, Style};
use ratatui::widgets::Widget;
use ratatui_image::Image;
use ratatui_image::picker::cap_parser::Parser;
use ratatui_image::picker::{Capability, Picker};
use ratatui_image::protocol::Protocol;
use ratatui_image::protocol::kitty::Kitty;
use ratatui_image::protocol::sixel::Sixel;

use super::raster::rasterize_scene;
use super::{RenderSurface, SurfaceKind};
use crate::ir::DesignRef;
use crate::scene::{Camera, Scene};

/// One Kitty image id for the canvas: each frame replaces the previous
/// image instead of piling new ones up in the terminal.
const KITTY_IMAGE_ID: u32 = 0x0053_494C;

/// Everything a frame's image depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GfxFrameKey {
    scene_gen: u64,
    camera: [u64; 3],
    highlight: Option<DesignRef>,
    area: Rect,
    font_size: (u16, u16),
}

/// Not `Clone`: it alone deletes the Kitty images it put in the terminal.
pub struct GfxSurface {
    kind: SurfaceKind,
    font_size: (u16, u16),
    in_tmux: bool,
    /// Kitty transmission options the terminal confirmed.
    compress: bool,
    shm: bool,
    scene_gen: u64,
    obscured: bool,
    was_obscured: bool,
    /// Flips when an overlay goes away, so the Sixel origin cell differs from
    /// the last frame and the terminal draws the image under it again.
    origin_mark: bool,
    /// The last frame's encoded image; it is what the terminal now holds.
    last: Option<(GfxFrameKey, Protocol)>,
    /// The Kitty image id this surface last sent.
    shown_id: Option<u32>,
    /// Replaced ids whose delete has not yet gone out in an unobscured frame.
    stale_ids: Vec<u32>,
}

impl std::fmt::Debug for GfxSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GfxSurface")
            .field("kind", &self.kind)
            .field("font_size", &self.font_size)
            .field("in_tmux", &self.in_tmux)
            .field("compress", &self.compress)
            .field("shm", &self.shm)
            .field("scene_gen", &self.scene_gen)
            .field("obscured", &self.obscured)
            .field("shown_id", &self.shown_id)
            .finish_non_exhaustive()
    }
}

impl GfxSurface {
    /// `kind` is [`SurfaceKind::Kitty`] or [`SurfaceKind::Sixel`]; the
    /// picker supplies the terminal's cell size in pixels (8 x 16 when the
    /// terminal reports a zero side) and which Kitty transmission options
    /// it answered.
    pub fn new(kind: SurfaceKind, picker: &Picker, in_tmux: bool) -> Self {
        let font = picker.font_size();
        let caps = picker.capabilities();
        Self {
            kind,
            font_size: if font.width == 0 || font.height == 0 {
                (8, 16)
            } else {
                (font.width, font.height)
            },
            in_tmux,
            compress: caps.contains(&Capability::KittyCompression),
            shm: caps.contains(&Capability::KittySharedMemory),
            scene_gen: 0,
            obscured: false,
            was_obscured: false,
            origin_mark: false,
            last: None,
            shown_id: None,
            stale_ids: Vec::new(),
        }
    }

    /// `a=d,d=I` frees each image's data as well as its placements.
    fn kitty_delete(&self, ids: impl IntoIterator<Item = u32>) -> String {
        let (start, escape, end) = Parser::tmux_start_escape_end(self.in_tmux);
        let mut seq = String::from(start);
        for id in ids {
            let _ = write!(seq, "{escape}_Ga=d,d=I,i={id},q=2{escape}\\");
        }
        seq.push_str(end);
        seq
    }
}

impl RenderSurface for GfxSurface {
    fn kind(&self) -> SurfaceKind {
        self.kind
    }

    fn render(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        highlight: Option<DesignRef>,
        area: Rect,
        buf: &mut Buffer,
    ) {
        if area.is_empty() {
            return;
        }
        let key = GfxFrameKey {
            scene_gen: self.scene_gen,
            camera: [camera.offset_x, camera.offset_y, camera.zoom].map(f64::to_bits),
            highlight,
            area,
            font_size: self.font_size,
        };
        if std::mem::replace(&mut self.was_obscured, self.obscured) && !self.obscured {
            self.origin_mark = !self.origin_mark;
        }
        let origin = (area.x, area.y);
        match &self.last {
            // The terminal already holds this frame's image, overlay or not.
            Some((last, protocol)) if self.scene_gen != 0 && *last == key => {
                Image::new(protocol).render(area, buf);
            }
            _ => {
                self.last = None;
                let image = rasterize_scene(scene, camera, highlight, area, self.font_size);
                let size = Size::new(area.width, area.height);
                let kitty_id = KITTY_IMAGE_ID ^ ((u32::from(area.x) << 16) | u32::from(area.y));
                let protocol = match self.kind {
                    SurfaceKind::Kitty => {
                        // An overlay may cover the transmit cell: no shared
                        // memory object nobody would read.
                        let shm = self.shm && !self.obscured;
                        Kitty::new(image, size, kitty_id, self.in_tmux, self.compress, shm)
                            .map(Protocol::Kitty)
                    }
                    _ => Sixel::new(image, size, self.in_tmux).map(Protocol::Sixel),
                };
                match protocol {
                    Ok(protocol) => {
                        Image::new(&protocol).render(area, buf);
                        if self.kind == SurfaceKind::Kitty
                            && let Some(prev) = self.shown_id.replace(kitty_id)
                            && prev != kitty_id
                            && !self.stale_ids.contains(&prev)
                        {
                            self.stale_ids.push(prev);
                        }
                        // A frame sent under an overlay is sent again once
                        // uncovered, since its transmit cell may be lost.
                        if self.scene_gen != 0 && !self.obscured {
                            self.last = Some((key, protocol));
                        }
                    }
                    Err(e) => {
                        let msg = format!("{} image encoding failed: {e}", self.kind.label());
                        buf.set_stringn(area.x, area.y, msg, usize::from(area.width), Style::new());
                        return;
                    }
                }
            }
        }
        let Some(cell) = buf.cell_mut(origin) else {
            return;
        };
        if self.kind == SurfaceKind::Sixel {
            cell.set_fg(if self.origin_mark {
                Color::Black
            } else {
                Color::Reset
            });
        } else if !self.stale_ids.is_empty() {
            let symbol = self.kitty_delete(self.stale_ids.iter().copied()) + cell.symbol();
            cell.set_symbol(&symbol);
            if !self.obscured {
                self.stale_ids.clear();
            }
        }
    }

    fn set_scene_generation(&mut self, generation: u64) {
        self.scene_gen = generation;
    }

    fn set_overlay_obscured(&mut self, obscured: bool) {
        self.obscured = obscured;
    }

    fn clear_graphics(&mut self) {
        self.last = None;
        let ids: Vec<u32> = self
            .shown_id
            .take()
            .into_iter()
            .chain(self.stale_ids.drain(..))
            .collect();
        let mut out = std::io::stdout();
        if !ids.is_empty() && out.is_terminal() {
            let _ = out.write_all(self.kitty_delete(ids).as_bytes());
            let _ = out.flush();
        }
    }
}

impl Drop for GfxSurface {
    fn drop(&mut self) {
        self.clear_graphics();
    }
}
