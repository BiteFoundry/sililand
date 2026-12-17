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

/// What the environment says about the terminal, read once at a live entry
/// point and passed down, so tests never read the host's. An empty variable
/// counts as unset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalEnv {
    /// Inside tmux or GNU screen: `TMUX`, `STY`, a `tmux*`/`screen*` `TERM`.
    pub in_mux: bool,
    /// Over SSH: `SSH_CONNECTION`, `SSH_TTY` or `SSH_CLIENT`.
    pub remote: bool,
    /// `VTE_VERSION`, such as 5204 for VTE 0.52.4.
    pub vte_version: Option<u32>,
    /// `TERM=dumb`.
    pub is_dumb: bool,
    /// A terminal with no colour or graphics to count on: `dumb`, the VT and
    /// console types, rxvt, PuTTY, or no `TERM` outside Windows.
    pub basic_term: bool,
    /// 24-bit colour is known to work.
    pub truecolor: bool,
    /// `--surface auto` may query this terminal for Kitty or Sixel graphics.
    pub allow_auto_gfx: bool,
    /// The terminal answers the Kitty query without drawing Kitty images.
    pub reject_kitty: bool,
    /// The terminal applies `DECSET 2026` synchronized updates.
    pub sync_update: bool,
}

impl Default for TerminalEnv {
    /// A local truecolor terminal with graphics and synchronized updates,
    /// as the viewer assumed before it read the environment.
    fn default() -> Self {
        Self {
            in_mux: false,
            remote: false,
            vte_version: None,
            is_dumb: false,
            basic_term: false,
            truecolor: true,
            allow_auto_gfx: true,
            reject_kitty: false,
            sync_update: true,
        }
    }
}

impl TerminalEnv {
    /// This process's environment.
    pub fn from_env() -> Self {
        Self::from_env_with(cfg!(windows), |key| std::env::var(key).ok())
    }

    /// The environment `get` reads, on Windows when `is_windows`.
    pub fn from_env_with(is_windows: bool, get: impl Fn(&str) -> Option<String>) -> Self {
        let var = |key: &str| get(key).filter(|v| !v.is_empty());
        let set = |key: &str| var(key).is_some();
        let lower = |key: &str| var(key).map(|v| v.to_ascii_lowercase());
        let term_var = lower("TERM");
        let term = term_var.as_deref().unwrap_or("");
        let program = lower("TERM_PROGRAM").unwrap_or_default();
        let program_in = |names: &[&str]| names.contains(&program.as_str());
        let colorterm = lower("COLORTERM").unwrap_or_default();
        let vte_version = var("VTE_VERSION").and_then(|v| v.trim().parse().ok());
        let vte_at_least = |v: u32| vte_version.is_some_and(|have| have >= v);

        let in_mux = set("TMUX")
            || set("STY")
            || term.starts_with("tmux")
            || term.starts_with("screen")
            || program == "tmux";
        let remote = Self::is_remote(&get);
        let is_dumb = term == "dumb";
        let basic_term = (!is_windows && term_var.is_none())
            || is_dumb
            || ["vt100", "vt102", "vt220", "linux", "ansi", "cons25"].contains(&term)
            || ["rxvt", "putty", "dtterm"]
                .iter()
                .any(|p| term.starts_with(p));
        let wezterm_or_konsole = program.contains("wezterm") || program.contains("konsole");
        // Local terminals known to draw graphics and apply synchronized updates.
        let local_gfx = is_windows
            || set("WT_SESSION")
            || set("KITTY_WINDOW_ID")
            || term == "xterm-kitty"
            || set("GHOSTTY_RESOURCES_DIR")
            || term == "xterm-ghostty";
        let truecolor = !basic_term
            && (is_windows
                || set("WT_SESSION")
                || colorterm.contains("truecolor")
                || colorterm.contains("24bit")
                || [
                    "direct",
                    "truecolor",
                    "24bit",
                    "kitty",
                    "ghostty",
                    "wezterm",
                    "alacritty",
                    "foot",
                ]
                .iter()
                .any(|t| term.contains(t))
                || [
                    "KITTY_WINDOW_ID",
                    "GHOSTTY_RESOURCES_DIR",
                    "KONSOLE_VERSION",
                    "WEZTERM_EXECUTABLE",
                    "ITERM_SESSION_ID",
                    "ALACRITTY_SOCKET",
                ]
                .into_iter()
                .any(set)
                || program_in(&[
                    "wezterm",
                    "iterm.app",
                    "ghostty",
                    "alacritty",
                    "vscode",
                    "tabby",
                    "hyper",
                    "warpterminal",
                    "rio",
                    "mintty",
                    "contour",
                ])
                || vte_at_least(3600));
        // Exclusions first: an SSH session forwarding `TERM=xterm-kitty` is
        // still remote.
        let allow_auto_gfx =
            !(in_mux || remote || basic_term || vte_version.is_some() || wezterm_or_konsole)
                && (local_gfx
                    || program_in(&[
                        "ghostty", "kitty", "contour", "rio", "foot", "mlterm", "mintty",
                    ])
                    || term.starts_with("foot"));
        let reject_kitty =
            wezterm_or_konsole || set("WEZTERM_EXECUTABLE") || set("KONSOLE_VERSION");
        let sync_update = !basic_term
            && !remote
            && (local_gfx
                || program_in(&[
                    "wezterm",
                    "iterm.app",
                    "ghostty",
                    "alacritty",
                    "kitty",
                    "contour",
                    "rio",
                    "foot",
                    "mintty",
                ])
                || vte_at_least(7800));
        Self {
            in_mux,
            remote,
            vte_version,
            is_dumb,
            basic_term,
            truecolor,
            allow_auto_gfx,
            reject_kitty,
            sync_update,
        }
    }

    /// Whether `get` names an SSH session: `SSH_CONNECTION`, `SSH_TTY` or
    /// `SSH_CLIENT` set and not empty.
    pub fn is_remote(get: impl Fn(&str) -> Option<String>) -> bool {
        ["SSH_CONNECTION", "SSH_TTY", "SSH_CLIENT"]
            .into_iter()
            .any(|key| get(key).is_some_and(|v| !v.is_empty()))
    }
}

/// `--surface` when given, `auto` included; else `SILILAND_SURFACE`
/// (`env_val`) when it names a surface; else `Auto`. An unknown
/// `SILILAND_SURFACE` goes to `warn` once and falls back to `Auto`.
pub fn resolve_surface_arg(
    cli: Option<SurfaceArg>,
    env_val: Option<&str>,
    warn: impl FnOnce(&str),
) -> SurfaceArg {
    if let Some(arg) = cli {
        return arg;
    }
    let Some(value) = env_val.map(str::trim).filter(|v| !v.is_empty()) else {
        return SurfaceArg::Auto;
    };
    <SurfaceArg as clap::ValueEnum>::from_str(value, true).unwrap_or_else(|_| {
        warn(&format!(
            "ignoring SILILAND_SURFACE={value:?}: expected auto, box, braille, halfblock, kitty or sixel"
        ));
        SurfaceArg::Auto
    })
}

/// Raw mode for the probe's replies. Dropping it switches raw mode off
/// only when this guard switched it on, so a probe that gives up early
/// leaves the terminal as it found it.
struct ProbeRawGuard {
    owned: bool,
}

impl ProbeRawGuard {
    /// `None` when raw mode could not be switched on.
    fn new() -> Option<Self> {
        use crossterm::terminal;
        if terminal::is_raw_mode_enabled().unwrap_or(false) {
            return Some(Self { owned: false });
        }
        terminal::enable_raw_mode()
            .ok()
            .map(|()| Self { owned: true })
    }
}

impl Drop for ProbeRawGuard {
    fn drop(&mut self) {
        if self.owned {
            let _ = crossterm::terminal::disable_raw_mode();
        }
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
    /// Queries the terminal over stdio, in raw mode for the replies. Call
    /// before reading input events: the replies arrive on stdin.
    pub fn probe(env: &TerminalEnv) -> Self {
        let Some(raw) = ProbeRawGuard::new() else {
            return Self::default_for_env(env);
        };
        let options = QueryStdioOptions {
            kitty_compression: true,
            // A shared memory object here is no use to a terminal elsewhere.
            #[cfg(not(windows))]
            kitty_shared_memory_object: if env.remote {
                None
            } else {
                QueryStdioOptions::probe_kitty_smo()
            },
            ..QueryStdioOptions::default()
        };
        let picker = Picker::from_query_stdio_with_options(options);
        drop(raw);
        match picker {
            Ok(picker) => Self {
                in_tmux: picker.tmux_detected() || env.in_mux,
                kitty: picker.capabilities().contains(&Capability::Kitty),
                sixel: picker.capabilities().contains(&Capability::Sixel),
                picker: Some(picker),
            },
            Err(_) => Self::default_for_env(env),
        }
    }

    /// Text-only capabilities from the environment, without touching the TTY.
    pub fn from_env() -> Self {
        Self::default_for_env(&TerminalEnv::from_env())
    }

    /// Text-only capabilities for `env`.
    pub fn default_for_env(env: &TerminalEnv) -> Self {
        Self {
            in_tmux: env.in_mux,
            ..Self::default()
        }
    }

    /// [`Self::for_surface_with_env`] on this process's environment.
    pub fn for_surface(arg: SurfaceArg) -> Self {
        Self::for_surface_with_env(arg, &TerminalEnv::from_env())
    }

    /// Queries the terminal only when `arg` can open a graphics surface
    /// there; anything off a terminal (stdin or stdout redirected) reads the
    /// environment alone, so Kitty or Sixel off a terminal fails to open.
    pub fn for_surface_with_env(arg: SurfaceArg, env: &TerminalEnv) -> Self {
        use std::io::IsTerminal;
        let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        Self::for_surface_when_env(arg, tty, env, || Self::probe(env))
    }

    /// [`Self::for_surface_with_env`] with whether stdin and stdout are both
    /// a terminal and the probe passed in: `Auto` probes only where
    /// `env.allow_auto_gfx`, Kitty and Sixel anywhere but a basic terminal,
    /// text surfaces never.
    pub fn for_surface_when_env(
        arg: SurfaceArg,
        tty: bool,
        env: &TerminalEnv,
        probe: impl FnOnce() -> Self,
    ) -> Self {
        let probes = match arg {
            SurfaceArg::Box | SurfaceArg::Braille | SurfaceArg::HalfBlock => false,
            SurfaceArg::Auto => env.allow_auto_gfx,
            SurfaceArg::Kitty | SurfaceArg::Sixel => !env.basic_term,
        };
        if !(tty && probes) {
            return Self::default_for_env(env);
        }
        let mut caps = probe();
        caps.kitty &= !env.reject_kitty;
        caps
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
                let env = TerminalEnv {
                    in_mux: in_tmux,
                    allow_auto_gfx: !in_tmux,
                    ..TerminalEnv::default()
                };
                let mut probed = false;
                let caps = TerminalCaps::for_surface_when_env(arg, tty, &env, || {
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
