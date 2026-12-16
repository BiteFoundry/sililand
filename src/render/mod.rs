pub mod box_tui;
pub mod braille;
pub(crate) mod geom;
pub mod gfx;
pub mod halfblock;
mod labels;
pub mod minimap;
mod pixel;
pub mod raster;
mod sixel;

use anyhow::{Result, bail};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui_image::picker::cap_parser::QueryStdioOptions;
use ratatui_image::picker::{Capability, Picker};

pub use braille::BrailleSurface;
pub use gfx::GfxSurface;
pub use halfblock::HalfBlockSurface;
pub use labels::LabelMode;
pub use minimap::{MinimapCache, render_minimap};
pub use raster::{rasterize_scene, rasterize_scene_with_context};

use crate::ir::DesignRef;
use crate::scene::{Camera, Scene};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceKind {
    Box,
    Braille,
    HalfBlock,
    Kitty,
    Sixel,
}

impl SurfaceKind {
    pub fn label(self) -> &'static str {
        match self {
            SurfaceKind::Box => "Box",
            SurfaceKind::Braille => "Braille",
            SurfaceKind::HalfBlock => "HalfBlock",
            SurfaceKind::Kitty => "Kitty",
            SurfaceKind::Sixel => "Sixel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum SurfaceArg {
    #[default]
    Auto,
    Box,
    Braille,
    #[value(name = "halfblock")]
    HalfBlock,
    Kitty,
    Sixel,
}

/// Per-frame cache and overlay metadata passed to [`RenderSurface::render`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FrameContext {
    /// Names the scene being drawn: equal non-zero generations mean an
    /// unchanged scene (items and layers). `0` means unknown.
    pub scene_gen: u64,
    /// Whether an overlay (modal popup) will be drawn over the canvas after
    /// this frame.
    pub obscured: bool,
    /// Whether this pane is mid-interaction (smooth pan/zoom animation); surfaces
    /// may choose lower-latency lossless transmission without changing pixels.
    pub interactive: bool,
    /// Whether zoomed-out optical silicon die view is allowed for this frame.
    pub die_view: bool,
    /// Screen-space label placement policy (`Auto`, `All`, or `Off`).
    pub label_mode: LabelMode,
}

pub trait RenderSurface {
    fn kind(&self) -> SurfaceKind;

    fn render(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        highlight: Option<DesignRef>,
        area: Rect,
        buf: &mut Buffer,
        ctx: FrameContext,
    );

    /// Releases any terminal-side graphic image this surface owns (pane hide,
    /// surface switch, or shutdown before terminal restore).
    fn clear_graphics(&mut self) {}

    /// Reports the active screen-space text overlay (such as the distance
    /// ruler) drawn over this pane on the current frame, so Sixel keeps its
    /// cell-clear prefix and refreshes its origin once when the overlay
    /// appears, moves, or ends.
    fn set_text_overlay(&mut self, _key: Option<[u64; 4]>) {}

    /// Whether the last [`RenderSurface::render`] sent the pane's image
    /// again from its first cell, painting over text drawn on the canvas in
    /// earlier frames, which must then be sent again too.
    fn redrew(&self) -> bool {
        false
    }
}

/// Keeps its wire cells, visible-item list and last frame from frame to frame.
#[derive(Debug, Default)]
pub struct BoxSurface {
    scratch: box_tui::BoxScratch,
    frame: box_tui::TextFrameCache,
}

impl RenderSurface for BoxSurface {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::Box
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
        let key = box_tui::TextFrameKey::new(camera, highlight, area, ctx);
        self.frame.render(key, buf, |buf| {
            self.scratch
                .render(scene, camera, highlight, area, buf, ctx);
        });
    }
}

/// What the terminal can show, queried once at startup and shared by
/// `--surface auto` and surface cycling.
#[derive(Debug, Clone, Default)]
pub struct TerminalCaps {
    pub in_tmux: bool,
    pub kitty: bool,
    pub sixel: bool,
    /// Cell size in pixels for the graphics surfaces; `None` when the
    /// terminal did not answer the query.
    pub picker: Option<Picker>,
}

impl TerminalCaps {
    /// Queries the terminal over stdio. Call before reading input events:
    /// the replies arrive on stdin.
    pub fn probe() -> Self {
        let options = QueryStdioOptions {
            kitty_compression: true,
            #[cfg(not(windows))]
            kitty_shared_memory_object: QueryStdioOptions::probe_kitty_smo(),
            ..QueryStdioOptions::default()
        };
        match Picker::from_query_stdio_with_options(options) {
            Ok(picker) => Self {
                in_tmux: picker.tmux_detected() || Self::from_env().in_tmux,
                kitty: picker.capabilities().contains(&Capability::Kitty),
                sixel: picker.capabilities().contains(&Capability::Sixel),
                picker: Some(picker),
            },
            Err(_) => Self::from_env(),
        }
    }

    /// Text-only capabilities from the environment, without touching the TTY.
    pub fn from_env() -> Self {
        Self {
            in_tmux: std::env::var_os("TMUX").is_some(),
            ..Self::default()
        }
    }

    /// Queries the terminal only when `arg` can open a graphics surface
    /// there: text surfaces, `Auto` in tmux and anything off a terminal
    /// (stdin or stdout redirected) read the environment alone, so Kitty or
    /// Sixel off a terminal fails to open.
    pub fn for_surface(arg: SurfaceArg) -> Self {
        use std::io::IsTerminal;
        let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        Self::for_surface_when(arg, Self::from_env(), tty, Self::probe)
    }

    /// [`Self::for_surface`] with the environment's caps, whether stdin and
    /// stdout are both a terminal, and the probe passed in.
    fn for_surface_when(
        arg: SurfaceArg,
        env: Self,
        tty: bool,
        probe: impl FnOnce() -> Self,
    ) -> Self {
        match arg {
            SurfaceArg::Box | SurfaceArg::Braille | SurfaceArg::HalfBlock => env,
            _ if !tty || (arg == SurfaceArg::Auto && env.in_tmux) => env,
            SurfaceArg::Auto | SurfaceArg::Kitty | SurfaceArg::Sixel => probe(),
        }
    }

    /// Whether `kind` opens here: Kitty and Sixel need the reported protocol
    /// and the picker's cell size.
    fn shows(&self, kind: SurfaceKind) -> bool {
        let reported = match kind {
            SurfaceKind::Kitty => self.kitty,
            SurfaceKind::Sixel => self.sixel,
            SurfaceKind::Box | SurfaceKind::Braille | SurfaceKind::HalfBlock => return true,
        };
        reported && self.picker.is_some()
    }
}

/// Surfaces this terminal can show, in `g` cycling order.
pub fn available_surfaces(caps: &TerminalCaps) -> Vec<SurfaceKind> {
    use SurfaceKind::*;
    [Box, Braille, HalfBlock, Kitty, Sixel]
        .into_iter()
        .filter(|&kind| caps.shows(kind))
        .collect()
}

/// The surface for `--surface`. `Auto` picks Kitty, then Sixel, outside
/// tmux and Box otherwise; an explicit choice opens exactly that surface or
/// fails.
pub fn resolve_surface(arg: SurfaceArg, caps: &TerminalCaps) -> Result<Box<dyn RenderSurface>> {
    let kind = match arg {
        SurfaceArg::Auto if caps.in_tmux => SurfaceKind::Box,
        SurfaceArg::Auto if caps.shows(SurfaceKind::Kitty) => SurfaceKind::Kitty,
        SurfaceArg::Auto if caps.shows(SurfaceKind::Sixel) => SurfaceKind::Sixel,
        SurfaceArg::Auto | SurfaceArg::Box => SurfaceKind::Box,
        SurfaceArg::Braille => SurfaceKind::Braille,
        SurfaceArg::HalfBlock => SurfaceKind::HalfBlock,
        SurfaceArg::Kitty => SurfaceKind::Kitty,
        SurfaceArg::Sixel => SurfaceKind::Sixel,
    };
    create_surface(kind, caps)
}

/// Opens `kind`; Kitty and Sixel need the terminal to have reported the
/// protocol.
pub fn create_surface(kind: SurfaceKind, caps: &TerminalCaps) -> Result<Box<dyn RenderSurface>> {
    Ok(match kind {
        SurfaceKind::Box => Box::<BoxSurface>::default(),
        SurfaceKind::Braille => Box::<BrailleSurface>::default(),
        SurfaceKind::HalfBlock => Box::<HalfBlockSurface>::default(),
        SurfaceKind::Kitty | SurfaceKind::Sixel => match &caps.picker {
            Some(picker) if caps.shows(kind) => {
                Box::new(GfxSurface::new(kind, picker, caps.in_tmux))
            }
            _ => bail!(
                "this terminal did not report {} graphics support; run again with `--surface box`",
                kind.label()
            ),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only Kitty, Sixel and `Auto` outside tmux, with stdin and stdout on
    /// a terminal, reach the probe; Kitty or Sixel elsewhere fail to open.
    #[test]
    fn only_graphics_on_a_terminal_reach_the_probe() {
        use SurfaceArg::{Auto, Braille, HalfBlock, Kitty, Sixel};
        for arg in [Auto, SurfaceArg::Box, Braille, HalfBlock, Kitty, Sixel] {
            for (in_tmux, tty) in [(false, false), (false, true), (true, false), (true, true)] {
                let env = TerminalCaps {
                    in_tmux,
                    ..TerminalCaps::default()
                };
                let mut probed = false;
                let caps = TerminalCaps::for_surface_when(arg, env, tty, || {
                    probed = true;
                    TerminalCaps {
                        in_tmux,
                        kitty: true,
                        ..TerminalCaps::default()
                    }
                });
                let graphics = matches!(arg, Kitty | Sixel) || (arg == Auto && !in_tmux);
                let what = format!("{arg:?}, tmux {in_tmux}, tty {tty}");
                assert_eq!(probed, tty && graphics, "{what}");
                assert_eq!((caps.kitty, caps.in_tmux), (probed, in_tmux), "{what}");
                if !tty && matches!(arg, Kitty | Sixel) {
                    let err = resolve_surface(arg, &caps)
                        .err()
                        .expect("no graphics off a terminal");
                    assert!(err.to_string().contains("--surface box"), "{what}: {err}");
                }
            }
        }
    }
}
