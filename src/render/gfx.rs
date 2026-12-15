//! Kitty and Sixel surfaces: the rasterized scene sent as a terminal image.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::{IsTerminal, Write as _};
use std::num::NonZeroU16;

use ratatui::buffer::{Buffer, CellDiffOption};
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
    /// Flips when an overlay closes or a text overlay (ruler) changes, so the
    /// Sixel origin cell differs from the last frame and redraws cleanly.
    origin_mark: bool,
    /// Last unobscured canvas area rendered with Sixel, so in-place updates on
    /// the same area can omit `ratatui-image`'s redundant leading `clear_area`.
    sixel_area: Option<Rect>,
    /// Whether the previous Sixel frame emitted `buf[origin]` without
    /// `clear_area`, kept in sync on cache hits for 0-cell idle diffs.
    last_sixel_stripped: bool,
    /// Screen-space text overlay (ruler) reported for this frame (Sixel only).
    pending_overlay: Option<[u64; 4]>,
    /// Text overlay key drawn on the previous non-frozen Sixel frame.
    prev_overlay: Option<[u64; 4]>,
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
            sixel_area: None,
            last_sixel_stripped: false,
            pending_overlay: None,
            prev_overlay: None,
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

    fn set_sixel_origin_fg(&self, area: Rect, buf: &mut Buffer) {
        if let Some(cell) = buf.cell_mut((area.x, area.y)) {
            cell.set_fg(if self.origin_mark {
                Color::Black
            } else {
                Color::Reset
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_sixel_frame(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        highlight: Option<DesignRef>,
        area: Rect,
        buf: &mut Buffer,
        ctx: FrameContext,
        key: GfxFrameKey,
        uncovered: bool,
        overlay_now: Option<[u64; 4]>,
    ) {
        // Freeze the same-area Sixel background while a modal is open so a
        // background glide, VCD tick, or P&R step never overwrites unchanged
        // modal cells; closing the modal restores the latest key with `ECH`.
        let frozen = ctx.obscured
            && ctx.scene_gen != 0
            && self.last.as_ref().is_some_and(|(k, _)| k.area == area);
        if frozen {
            if let Some((_, Protocol::Sixel(sixel))) = &self.last {
                render_sixel_to_buf(sixel, area, buf, self.last_sixel_stripped, self.in_tmux);
                self.set_sixel_origin_fg(area, buf);
            }
            return;
        }
        let prev_overlay = std::mem::replace(&mut self.prev_overlay, overlay_now);
        let overlay_changed = prev_overlay != overlay_now;
        let overlay_clear = overlay_now.is_some() || prev_overlay.is_some();
        if uncovered || overlay_changed {
            self.origin_mark = !self.origin_mark;
        }
        if let Some((last, Protocol::Sixel(sixel))) = &self.last
            && ctx.scene_gen != 0
            && *last == key
        {
            let force_clear = uncovered || overlay_clear;
            let strip = !force_clear && self.last_sixel_stripped;
            self.last_sixel_stripped = strip;
            render_sixel_to_buf(sixel, area, buf, strip, self.in_tmux);
            self.set_sixel_origin_fg(area, buf);
            return;
        }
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
        match Sixel::new(image, size, self.in_tmux) {
            Ok(sixel) => {
                let needs_clear = ctx.scene_gen == 0
                    || ctx.obscured
                    || uncovered
                    || overlay_clear
                    || self.sixel_area != Some(area);
                let strip = !needs_clear;
                self.last_sixel_stripped = strip;
                self.sixel_area = Some(area);
                render_sixel_to_buf(&sixel, area, buf, strip, self.in_tmux);
                if ctx.scene_gen != 0 {
                    self.last = Some((key, Protocol::Sixel(sixel)));
                }
                self.set_sixel_origin_fg(area, buf);
            }
            Err(e) => {
                let msg = format!("{} image encoding failed: {e}", self.kind.label());
                buf.set_stringn(area.x, area.y, msg, usize::from(area.width), Style::new());
            }
        }
    }
}

/// Drops `ratatui-image`'s leading `clear_area` (`ECH` + cursor steps) before
/// the Sixel DCS so opaque in-place redraws paint directly over the old image.
fn strip_sixel_clear(data: &str, in_tmux: bool) -> Cow<'_, str> {
    if in_tmux {
        const PFX: &str = "\x1bPtmux;";
        if let Some(rest) = data.strip_prefix(PFX)
            && let Some(pos) = rest.find("\x1b\x1bP")
        {
            let mut out = String::with_capacity(PFX.len() + rest.len() - pos);
            out.push_str(PFX);
            out.push_str(&rest[pos..]);
            return Cow::Owned(out);
        }
        Cow::Borrowed(data)
    } else {
        match data.find("\x1bP") {
            Some(pos) => Cow::Borrowed(&data[pos..]),
            None => Cow::Borrowed(data),
        }
    }
}

/// Renders `sixel` into `buf` with one origin `set_symbol` call, optionally
/// stripping `clear_area`, and appends 1-based `CUP` to `(area.x + 1, area.y)`
/// so an adjacent non-skipped cell (e.g. a first-row ruler mark) lands on row 0
/// instead of the final Sixel band.
fn render_sixel_to_buf(
    sixel: &Sixel,
    area: Rect,
    buf: &mut Buffer,
    strip_clear: bool,
    in_tmux: bool,
) {
    if sixel.size.width > area.width || sixel.size.height > area.height {
        return;
    }
    let body = if strip_clear {
        strip_sixel_clear(&sixel.data, in_tmux)
    } else {
        Cow::Borrowed(sixel.data.as_str())
    };
    let mut sym = String::with_capacity(body.len() + 16);
    sym.push_str(&body);
    let _ = write!(
        sym,
        "\x1b[{};{}H",
        u32::from(area.y) + 1,
        u32::from(area.x) + 2
    );
    let origin = (area.x, area.y);
    if let Some(cell) = buf.cell_mut(origin) {
        cell.set_symbol(&sym)
            .set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN));
    }
    for y in area.y..area.y + sixel.size.height {
        for x in area.x..area.x + sixel.size.width {
            if (x, y) != origin
                && let Some(cell) = buf.cell_mut((x, y))
            {
                cell.set_diff_option(CellDiffOption::Skip);
            }
        }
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
        let overlay_now = self.pending_overlay.take();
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
        let uncovered = std::mem::replace(&mut self.was_obscured, ctx.obscured) && !ctx.obscured;
        if self.kind == SurfaceKind::Sixel {
            self.render_sixel_frame(
                scene,
                camera,
                highlight,
                area,
                buf,
                ctx,
                key,
                uncovered,
                overlay_now,
            );
            return;
        }
        if uncovered {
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
                // An overlay may cover the transmit cell: no shared memory
                // object nobody would read.
                let shm = self.shm && !ctx.obscured;
                // Mid-interaction the zlib pass costs more than the bytes it
                // saves on a local link; the pixels are the same either way.
                let compress = self.compress && (self.remote || !ctx.interactive);
                let protocol = Kitty::new(image, size, kitty_id, self.in_tmux, compress, shm)
                    .map(Protocol::Kitty);
                match protocol {
                    Ok(protocol) => {
                        Image::new(&protocol).render(area, buf);
                        if let Some(prev) = self.shown_id.replace(kitty_id)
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
        if !self.stale_ids.is_empty() {
            let symbol = self.kitty_delete(self.stale_ids.iter().copied()) + cell.symbol();
            cell.set_symbol(&symbol);
            if !ctx.obscured {
                self.stale_ids.clear();
            }
        }
    }

    fn set_text_overlay(&mut self, key: Option<[u64; 4]>) {
        if self.kind == SurfaceKind::Sixel {
            self.pending_overlay = key;
        }
    }

    fn clear_graphics(&mut self) {
        self.last = None;
        self.sixel_area = None;
        self.last_sixel_stripped = false;
        self.pending_overlay = None;
        self.prev_overlay = None;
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
