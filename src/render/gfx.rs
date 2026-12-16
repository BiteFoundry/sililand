//! Kitty and Sixel surfaces: the rasterized scene sent as a terminal image.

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
use smol_str::SmolStr;

use super::raster::{RasterScratch, into_image, rasterize_to_pixmap};
use super::sixel::SixelScratch;
use super::{FrameContext, LabelMode, RenderSurface, SurfaceKind};
use crate::ir::DesignRef;
use crate::scene::{Camera, Scene};

/// One Kitty image id for the canvas: each frame replaces the previous
/// image instead of piling new ones up in the terminal.
const KITTY_IMAGE_ID: u32 = 0x0053_494C;

/// The character Kitty reserves for image placeholders.
const KITTY_PLACEHOLDER: &str = "\u{10EEEE}";

/// Rows and columns a Kitty placeholder can address: the length of
/// `ratatui-image`'s diacritic table. Cells past it stay undrawn.
const KITTY_MAX_CELLS: u16 = 297;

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

/// What the terminal holds from the last frame, without the image itself.
#[derive(Debug)]
enum GfxCache {
    /// The DCS body stays in the surface's [`SixelScratch`].
    Sixel { key: GfxFrameKey },
    /// The placeholders of an image already sent: the first column carries
    /// each row's diacritics, every other cell one placeholder.
    Kitty {
        key: GfxFrameKey,
        id: u32,
        size: Size,
        fg: Color,
        col0_rows: Vec<SmolStr>,
    },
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
    /// Sixel images encoded so far, naming the one emitted.
    encoded: u64,
    /// Area, `clear_area`, image and origin mark of the last Sixel emitted:
    /// the origin cell's bytes.
    emitted: Option<(Rect, bool, u64, bool)>,
    /// Whether the last render emitted other origin bytes than the one before.
    redrew: bool,
    /// What the terminal now holds from the last frame.
    last: Option<GfxCache>,
    /// The Kitty image id this surface last sent.
    shown_id: Option<u32>,
    /// Replaced ids whose delete has not yet gone out in an unobscured frame.
    stale_ids: Vec<u32>,
    /// The rasterizer's visible-item list, label placer and (Sixel) pixmap,
    /// kept from frame to frame.
    scratch: RasterScratch,
    /// The Sixel encoder's palette, band and output buffers.
    sixel_scratch: SixelScratch,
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
            encoded: 0,
            emitted: None,
            redrew: false,
            last: None,
            shown_id: None,
            stale_ids: Vec::new(),
            scratch: RasterScratch::default(),
            sixel_scratch: SixelScratch::default(),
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
            && matches!(&self.last, Some(GfxCache::Sixel { key: k }) if k.area == area);
        if frozen {
            self.emit_sixel(area, buf, !self.last_sixel_stripped);
            return;
        }
        let prev_overlay = std::mem::replace(&mut self.prev_overlay, overlay_now);
        let overlay_changed = prev_overlay != overlay_now;
        let overlay_clear = overlay_now.is_some() || prev_overlay.is_some();
        if uncovered || overlay_changed {
            self.origin_mark = !self.origin_mark;
        }
        if ctx.scene_gen != 0 && matches!(&self.last, Some(GfxCache::Sixel { key: k }) if *k == key)
        {
            let force_clear = uncovered || overlay_clear;
            let strip = !force_clear && self.last_sixel_stripped;
            self.last_sixel_stripped = strip;
            self.emit_sixel(area, buf, !strip);
            return;
        }
        self.last = None;
        let pixmap = rasterize_to_pixmap(
            scene,
            camera,
            highlight,
            area,
            self.font_size,
            ctx,
            self.scratch.pixmap.take(),
            &mut self.scratch,
        );
        let pm = self.scratch.pixmap.insert(pixmap);
        self.sixel_scratch
            .encode(pm.data(), pm.width() as usize, pm.height() as usize);
        self.encoded += 1;
        let needs_clear = ctx.scene_gen == 0
            || ctx.obscured
            || uncovered
            || overlay_clear
            || self.sixel_area != Some(area);
        self.last_sixel_stripped = !needs_clear;
        self.sixel_area = Some(area);
        self.emit_sixel(area, buf, needs_clear);
        if ctx.scene_gen != 0 {
            self.last = Some(GfxCache::Sixel { key });
        }
    }

    /// Puts the last encoded Sixel image in the origin cell, with `clear_area`
    /// in front when `clear`, and skips the rest of `area`.
    fn emit_sixel(&mut self, area: Rect, buf: &mut Buffer, clear: bool) {
        let symbol = (self.sixel_scratch).frame(area, clear, self.in_tmux, self.encoded);
        let emitted = Some((area, clear, self.encoded, self.origin_mark));
        self.redrew = std::mem::replace(&mut self.emitted, emitted) != emitted;
        let origin = (area.x, area.y);
        if let Some(cell) = buf.cell_mut(origin) {
            cell.set_symbol(symbol)
                .set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN));
        }
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                if (x, y) != origin
                    && let Some(cell) = buf.cell_mut((x, y))
                {
                    cell.set_diff_option(CellDiffOption::Skip);
                }
            }
        }
        self.set_sixel_origin_fg(area, buf);
    }
}

/// Kitty's cells for `protocol` once its image has gone out, drawn one
/// column wide: the id colour, and each row's first-column symbol with its
/// row, column and id diacritics.
fn kitty_placeholders(protocol: &Protocol, size: Size) -> (Color, Vec<SmolStr>) {
    let column = Rect::new(0, 0, 1, size.height.min(KITTY_MAX_CELLS));
    let mut cells = Buffer::empty(column);
    Image::new(protocol)
        .allow_clipping(true)
        .render(column, &mut cells);
    let rows = (0..column.height)
        .map(|y| SmolStr::new(cells[(0, y)].symbol()))
        .collect();
    (cells[(0, 0)].fg, rows)
}

/// Draws [`kitty_placeholders`] as `Image::new` draws an image already sent:
/// nothing when `area` is smaller than the image.
fn render_kitty_placeholders(
    area: Rect,
    size: Size,
    fg: Color,
    col0_rows: &[SmolStr],
    buf: &mut Buffer,
) {
    if size.width > area.width || size.height > area.height {
        return;
    }
    let width = size.width.min(KITTY_MAX_CELLS);
    for (y, first) in (area.top()..area.bottom()).zip(col0_rows) {
        for x in 0..width {
            if let Some(cell) = buf.cell_mut((area.x + x, y)) {
                cell.set_symbol(if x == 0 { first } else { KITTY_PLACEHOLDER })
                    .set_fg(fg)
                    .set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN));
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
        self.redrew = false;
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
            Some(GfxCache::Kitty {
                key: last,
                id,
                size,
                fg,
                col0_rows,
            }) if ctx.scene_gen != 0 && *last == key => {
                debug_assert_eq!(self.shown_id, Some(*id));
                render_kitty_placeholders(area, *size, *fg, col0_rows, buf);
            }
            _ => {
                self.last = None;
                let image = into_image(rasterize_to_pixmap(
                    scene,
                    camera,
                    highlight,
                    area,
                    self.font_size,
                    ctx,
                    self.scratch.pixmap.take(),
                    &mut self.scratch,
                ));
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
                        // uncovered, since its transmit cell may be lost. The
                        // protocol, transmission and all, drops here: only
                        // its placeholders are kept.
                        if ctx.scene_gen != 0 && !ctx.obscured {
                            let (fg, col0_rows) = kitty_placeholders(&protocol, size);
                            self.last = Some(GfxCache::Kitty {
                                key,
                                id: kitty_id,
                                size,
                                fg,
                                col0_rows,
                            });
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

    fn redrew(&self) -> bool {
        self.redrew
    }

    fn clear_graphics(&mut self) {
        self.last = None;
        self.scratch.pixmap = None;
        self.sixel_scratch.release();
        self.sixel_area = None;
        self.last_sixel_stripped = false;
        self.pending_overlay = None;
        self.prev_overlay = None;
        self.emitted = None;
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

    fn block_scene() -> Scene {
        let mut scene = Scene::new(ModuleId(0), "top");
        scene.push(SceneItem {
            layer: LayerId::BLOCKS,
            design_ref: None,
            primitive: Primitive::Rect {
                min: Point::new(2.0, 1.0),
                max: Point::new(12.0, 5.0),
                fill: Some(Rgba::rgb(40, 90, 160)),
                stroke: Rgba::rgb(120, 190, 255),
                double_border: false,
            },
        });
        scene
    }

    fn same_cells(a: &Buffer, b: &Buffer, what: &str) {
        assert_eq!(a.area, b.area);
        for (i, (p, q)) in a.content.iter().zip(&b.content).enumerate() {
            assert_eq!(
                (p.symbol(), p.fg, p.diff_option),
                (q.symbol(), q.fg, q.diff_option),
                "{what}: cell {:?}",
                a.pos_of(i)
            );
        }
    }

    #[test]
    fn kitty_placeholder_cache_matches_protocol_second_render_across_boundaries() {
        let image = || {
            let px = image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]));
            image::DynamicImage::ImageRgba8(px)
        };
        for (w, h) in [(1, 1), (2, 2), (297, 2), (298, 2), (2, 297), (3, 298)] {
            for id in [0x0012_3456, 0xFF12_3456, 0xAB12_3456] {
                for (x, y) in [(0, 0), (4, 2)] {
                    let what = format!("{w}×{h} at ({x}, {y}), id {id:#010x}");
                    let size = Size::new(w, h);
                    let kitty = Kitty::new(image(), size, id, false, false, false).unwrap();
                    let protocol = Protocol::Kitty(kitty);
                    let (area, full) = (Rect::new(x, y, w, h), Rect::new(0, 0, w + 6, h + 4));
                    let mut sent = Buffer::empty(full);
                    Image::new(&protocol).render(area, &mut sent);
                    assert!(sent[(x, y)].symbol().contains("\x1b_G"), "{what}");
                    // The oracle: the same protocol drawn again, image already out.
                    let mut second = Buffer::empty(full);
                    Image::new(&protocol).render(area, &mut second);
                    let (fg, rows) = kitty_placeholders(&protocol, size);
                    let [_, r, g, b] = id.to_be_bytes();
                    assert_eq!(fg, Color::Rgb(r, g, b), "{what}");
                    assert_eq!(rows.len(), usize::from(h.min(297)), "{what}");
                    drop(protocol);
                    let mut cached = Buffer::empty(full);
                    render_kitty_placeholders(area, size, fg, &rows, &mut cached);
                    same_cells(&second, &cached, &what);
                    // An area smaller than the image draws nothing either way.
                    let small = Rect::new(x, y, w - 1, h);
                    let mut skipped = Buffer::empty(full);
                    render_kitty_placeholders(small, size, fg, &rows, &mut skipped);
                    same_cells(&Buffer::empty(full), &skipped, &what);
                }
            }
        }

        // Through the surface: a hit redraws the miss's cells without the
        // transmission, and keeps no protocol.
        let mut kitty = GfxSurface::new(SurfaceKind::Kitty, &Picker::halfblocks(), false);
        let scene = block_scene();
        let ctx = FrameContext {
            scene_gen: 1,
            ..FrameContext::default()
        };
        let area = Rect::new(4, 2, 30, 10);
        let frame = |kitty: &mut GfxSurface| {
            let mut buf = Buffer::empty(Rect::new(0, 0, 40, 14));
            kitty.render(&scene, &Camera::default(), None, area, &mut buf, ctx);
            buf
        };
        let (miss, hit) = (frame(&mut kitty), frame(&mut kitty));
        let (sent, shown) = (miss[(4, 2)].symbol(), hit[(4, 2)].symbol());
        assert!(sent.starts_with("\x1b_G") && sent.ends_with(shown) && !shown.contains("\x1b_G"));
        let mut miss = miss;
        miss[(4, 2)].set_symbol(shown);
        same_cells(&miss, &hit, "surface hit");
        assert!(matches!(
            &kitty.last,
            Some(GfxCache::Kitty { col0_rows, .. }) if col0_rows.len() == 10
        ));
    }

    #[test]
    fn sixel_surface_reuses_its_pixmap_and_frees_it_on_clear() {
        let mut sixel = GfxSurface::new(SurfaceKind::Sixel, &Picker::halfblocks(), false);
        let scene = block_scene();
        let ctx = FrameContext {
            scene_gen: 1,
            ..FrameContext::default()
        };
        let mut panned = Camera::default();
        let frame = |sixel: &mut GfxSurface, camera: &Camera, area: Rect| {
            let mut buf = Buffer::empty(Rect::new(0, 0, 40, 14));
            sixel.render(&scene, camera, None, area, &mut buf, ctx);
            let pm = sixel
                .scratch
                .pixmap
                .as_ref()
                .expect("Sixel keeps its pixmap");
            let public = super::super::rasterize_scene_with_context(
                &scene,
                camera,
                None,
                area,
                (10, 20),
                ctx,
            );
            assert!(
                pm.data() == public.as_bytes(),
                "pixels differ from the public raster"
            );
            (pm.data().as_ptr(), pm.width(), buf)
        };
        let area = Rect::new(0, 0, 30, 10);
        let (first, _, buf) = frame(&mut sixel, &Camera::default(), area);
        panned.pan(1.5, 0.5);
        let (again, width, _) = frame(&mut sixel, &panned, area);
        assert_eq!((again, width), (first, 300), "same size reuses the pixmap");
        let (_, width, _) = frame(&mut sixel, &panned, Rect::new(0, 0, 20, 8));
        assert_eq!(width, 200);
        sixel.clear_graphics();
        assert!(sixel.scratch.pixmap.is_none());
        let (_, _, reopened) = frame(&mut sixel, &Camera::default(), area);
        same_cells(&buf, &reopened, "after clear_graphics");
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
