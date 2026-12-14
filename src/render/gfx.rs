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

use super::raster::{RasterScratch, rasterize_scene_into};
use super::{FrameContext, LabelMode, RenderSurface, SurfaceKind};
use crate::ir::DesignRef;
use crate::scene::{Camera, Scene};

/// One Kitty image id for the canvas: each frame replaces the previous
/// image instead of piling new ones up in the terminal.
const KITTY_IMAGE_ID: u32 = 0x0053_494C;

/// Everything a frame's image depends on. `interactive` only picks the
/// transmission's compression, so it is not part of the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GfxFrameKey {
    scene_gen: u64,
    camera: [u64; 3],
    highlight: Option<DesignRef>,
    area: Rect,
    font_size: (u16, u16),
    die_view: bool,
    label_mode: LabelMode,
}

/// Not `Clone`: it alone deletes the Kitty images it put in the terminal.
pub struct GfxSurface {
    kind: SurfaceKind,
    font_size: (u16, u16),
    in_tmux: bool,
    /// Kitty transmission options the terminal confirmed.
    compress: bool,
    shm: bool,
    /// Over SSH the link, not the zlib pass, is the bottleneck.
    remote: bool,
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
    /// The rasterizer's visible-item list and label placer, kept from frame
    /// to frame.
    scratch: RasterScratch,
}

impl std::fmt::Debug for GfxSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GfxSurface")
            .field("kind", &self.kind)
            .field("font_size", &self.font_size)
            .field("in_tmux", &self.in_tmux)
            .field("compress", &self.compress)
            .field("shm", &self.shm)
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
            remote: std::env::var_os("SSH_CONNECTION").is_some()
                || std::env::var_os("SSH_TTY").is_some(),
            was_obscured: false,
            origin_mark: false,
            last: None,
            shown_id: None,
            stale_ids: Vec::new(),
            scratch: RasterScratch::default(),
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
        ctx: FrameContext,
    ) {
        if area.is_empty() {
            return;
        }
        let key = GfxFrameKey {
            scene_gen: ctx.scene_gen,
            camera: [camera.offset_x, camera.offset_y, camera.zoom].map(f64::to_bits),
            highlight,
            area,
            font_size: self.font_size,
            die_view: ctx.die_view,
            label_mode: ctx.label_mode,
        };
        if std::mem::replace(&mut self.was_obscured, ctx.obscured) && !ctx.obscured {
            self.origin_mark = !self.origin_mark;
        }
        let origin = (area.x, area.y);
        match &self.last {
            // The terminal already holds this frame's image, overlay or not.
            Some((last, protocol)) if ctx.scene_gen != 0 && *last == key => {
                Image::new(protocol).render(area, buf);
            }
            _ => {
                self.last = None;
                let image = rasterize_scene_into(
                    scene,
                    camera,
                    highlight,
                    area,
                    self.font_size,
                    ctx,
                    &mut self.scratch,
                );
                let size = Size::new(area.width, area.height);
                let kitty_id = KITTY_IMAGE_ID ^ ((u32::from(area.x) << 16) | u32::from(area.y));
                let protocol = match self.kind {
                    SurfaceKind::Kitty => {
                        // An overlay may cover the transmit cell: no shared
                        // memory object nobody would read.
                        let shm = self.shm && !ctx.obscured;
                        // Mid-interaction the zlib pass costs more than the
                        // bytes it saves on a local link; the pixels are the
                        // same either way.
                        let compress = self.compress && (self.remote || !ctx.interactive);
                        Kitty::new(image, size, kitty_id, self.in_tmux, compress, shm)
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
                        if ctx.scene_gen != 0 && !ctx.obscured {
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
            if !ctx.obscured {
                self.stale_ids.clear();
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::ModuleId;
    use crate::scene::{LayerId, Point, Primitive, Rgba, SceneItem};

    /// What one 30×10 frame puts in the canvas's first cell.
    fn first_cell(
        kitty: &mut GfxSurface,
        scene: &Scene,
        camera: &Camera,
        ctx: FrameContext,
    ) -> String {
        let area = Rect::new(0, 0, 30, 10);
        let mut buf = Buffer::empty(area);
        kitty.render(scene, camera, None, area, &mut buf, ctx);
        buf[(0, 0)].symbol().to_string()
    }

    #[test]
    fn kitty_sends_uncompressed_only_while_interactive() {
        let mut kitty = GfxSurface::new(SurfaceKind::Kitty, &Picker::halfblocks(), false);
        (kitty.compress, kitty.shm, kitty.remote) = (true, false, false);
        let mut scene = Scene::new(ModuleId(0), "top");
        scene.push(SceneItem {
            layer: LayerId::BLOCKS,
            design_ref: None,
            primitive: Primitive::Rect {
                min: Point::new(2.0, 1.0),
                max: Point::new(12.0, 5.0),
                fill: None,
                stroke: Rgba::rgb(120, 190, 255),
                double_border: false,
            },
        });
        let (still, mut panned) = (Camera::default(), Camera::default());
        panned.pan(1.0, 0.0);
        let moving = FrameContext {
            scene_gen: 1,
            obscured: false,
            interactive: true,
            ..FrameContext::default()
        };
        let settled = FrameContext {
            scene_gen: 1,
            obscured: false,
            interactive: false,
            ..FrameContext::default()
        };
        let sent = first_cell(&mut kitty, &scene, &still, moving);
        assert!(
            sent.contains("a=T") && !sent.contains("o=z,"),
            "{sent:.120}"
        );
        let visible = (
            kitty.scratch.visible.as_ptr(),
            kitty.scratch.visible.capacity(),
        );
        // Settling on the same frame is a cache hit: nothing is sent again.
        let hit = first_cell(&mut kitty, &scene, &still, settled);
        assert!(!hit.contains("a=T"), "{hit:.120}");
        // The next settled miss is compressed again.
        let sent = first_cell(&mut kitty, &scene, &panned, settled);
        assert!(sent.contains("a=T") && sent.contains("o=z,"), "{sent:.120}");
        assert_eq!(
            (
                kitty.scratch.visible.as_ptr(),
                kitty.scratch.visible.capacity()
            ),
            visible
        );
        // Over SSH an interactive miss stays compressed.
        kitty.remote = true;
        let sent = first_cell(&mut kitty, &scene, &still, moving);
        assert!(sent.contains("a=T") && sent.contains("o=z,"), "{sent:.120}");
    }
}
