//! Interactive schematic viewer: [`App`] holds all state and input
//! handling so it can be driven headlessly; [`run`] owns the terminal.

mod analysis;
mod app;
mod cross_section;
mod flow_session;
mod input;
mod inspector;
mod loading;
mod modals;
mod palette;
mod playground;
mod pnr_session;
mod ruler;
mod sandbox;
mod search;
mod sidecar;
mod sta_state;
mod view;
mod waveform;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TrySendError};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossterm::cursor::Show;
use crossterm::event::{self, Event, MouseEventKind};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode,
};
use crossterm::{execute, queue};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use ratatui::Terminal;
use ratatui::backend::{Backend, CrosstermBackend};

pub use analysis::{ActivityMode, ViewerAnalysis};
pub use app::{
    App, CompareState, DieViewMode, Focus, LayoutState, PaneState, SchematicFocus, ViewMode,
};
pub use cross_section::{BottomDock, CrossSectionState, CutPick};
pub use flow_session::{FlowSession, FlowStageEntry};
pub use loading::{ASYNC_LOAD_MIN_BYTES, LoadOutcome, run_with_spinner};
pub use modals::Modal;
pub use playground::PlaygroundApp;
pub use pnr_session::{PnrSession, SPEEDS_MS};
pub use ruler::Ruler;
pub use search::{Search, SearchHit};
pub(crate) use search::{find_design_path, search_design};
pub use sidecar::SidecarPlan;
pub use sta_state::StaState;
pub use waveform::{VCD_PLAY_MS, VcdState, col_to_time, time_to_col};

use crate::ir::{CellPinHints, Design, Diagnostic, ModuleId, PinHint, PinHintLibrary};
use crate::lab::LoadedLesson;
use crate::phys::{
    CrossProbeMap, DrcReport, FlowConfig, FlowRun, LefLibrary, PhysicalLayout, SpefSummary,
};
use crate::render::{
    HalfBlockSurface, RenderSurface, SurfaceArg, SurfaceKind, TerminalCaps, TerminalEnv,
    resolve_surface,
};
use crate::sim::SimMetadata;
use crate::spice::SpiceDeck;
use crate::sta::StaBundle;
use crate::vcd::VcdData;
use crate::verilog::ParseOptions;
use crate::yosys;
use sililand_core::pin_infer;
use smol_str::SmolStr;

/// Input selection shared by the viewer, `schematic` and `export`, kept by
/// `--watch` to load the same design again.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct LoadConfig {
    /// Verilog/SystemVerilog files or directories, or one Yosys JSON netlist
    #[arg(value_name = "PATH", required = true)]
    pub paths: Vec<PathBuf>,

    /// Top module name
    #[arg(long)]
    pub top: Option<String>,

    /// Include search directories
    #[arg(short = 'I', value_name = "DIR")]
    pub include_dirs: Vec<PathBuf>,

    /// Preprocessor macro definitions (NAME or NAME=VALUE)
    #[arg(short = 'D', value_name = "DEFINE", value_parser = parse_define)]
    pub defines: Vec<(String, Option<String>)>,

    /// Synthesize Verilog with the installed `yosys` and show its netlist
    #[arg(long)]
    pub yosys: bool,

    /// Standard-cell Liberty (`.lib`) library files (repeatable)
    #[arg(long, value_name = "FILE")]
    pub lib: Vec<PathBuf>,

    /// Guess the pin directions no library gives from common pin and cell names
    #[arg(long)]
    pub infer_pins: bool,

    /// LEF files whose `PIN`s give leaf-cell pin directions (from `--lef`)
    #[arg(skip)]
    pub lef: Vec<PathBuf>,
}

/// Viewer display options shared across TUI entry points.
#[derive(Debug, Default)]
pub struct ViewerOptions {
    /// Show standard-cell power/ground (`pg_pin`) pins and wires in Schematic view.
    pub show_pg: bool,
    /// Optional STA timing report, static SDC constraints, and SDF delays.
    pub sta: Option<StaBundle>,
    /// Optional per-net SPEF parasitics, drawn as the RC heatmap (`w`).
    pub spef: Option<SpefSummary>,
    /// Optional ASCII DRC violation report, drawn on `LayerId::DRC_MARKERS` (`V`, `(` / `)`).
    pub drc: Option<DrcReport>,
    /// Optional gate-level netlist and its top, shown beside the RTL in a Compare Split (`--compare`).
    pub compare: Option<(Design, ModuleId)>,
    /// Optional VCD dump: its values over the schematics and the waveform panel (`--vcd`).
    pub vcd: Option<VcdData>,
    /// Optional SPICE deck for cut-boundary comparison (`--spice`).
    pub spice: Option<SpiceDeck>,
}

impl LoadConfig {
    /// One `.json` path is read as a Yosys netlist; otherwise Verilog goes
    /// through `yosys` with `--yosys` or the built-in parser without. With
    /// `--lib`, cells the Liberty files describe become standard cells.
    pub fn load(&self) -> Result<Design> {
        self.load_inner(false).map(|(design, _)| design)
    }

    /// [`Self::load`] plus the [`SimMetadata`] the logic sandbox needs.
    pub fn load_with_sim_meta(&self) -> Result<(Design, SimMetadata)> {
        self.load_inner(true)
    }

    /// [`Self::load`] with `lef`, already read, in place of `self.lef`.
    pub fn load_with_lef(&self, lef: Option<&LefLibrary>) -> Result<Design> {
        self.load_inner_with_lef(false, lef)
            .map(|(design, _)| design)
    }

    /// [`Self::load_with_sim_meta`] with `lef` in place of `self.lef`.
    pub fn load_with_sim_meta_and_lef(
        &self,
        lef: Option<&LefLibrary>,
    ) -> Result<(Design, SimMetadata)> {
        self.load_inner_with_lef(true, lef)
    }

    fn load_inner(&self, with_sim: bool) -> Result<(Design, SimMetadata)> {
        let lef = (!self.lef.is_empty())
            .then(|| crate::phys::load_lef(&self.lef))
            .transpose()?;
        self.load_inner_with_lef(with_sim, lef.as_ref())
    }

    /// The design with its pin hints, and its [`SimMetadata`] only
    /// `with_sim`: without, the loaders skip collecting it and it stays empty.
    fn load_inner_with_lef(
        &self,
        with_sim: bool,
        lef: Option<&LefLibrary>,
    ) -> Result<(Design, SimMetadata)> {
        let mut meta = SimMetadata::default();
        let lib = if self.lib.is_empty() {
            None
        } else if with_sim {
            let (lib, seq) = crate::liberty::load_liberty_with_seq(&self.lib)?;
            meta.seq_cells = seq;
            Some(Arc::new(lib))
        } else {
            Some(Arc::new(crate::liberty::load_liberty(&self.lib)?))
        };
        let with_lib = |mut design: Design| {
            if let Some(lib) = &lib {
                design.apply_cell_library(Arc::clone(lib));
            }
            design
        };
        let hinted = |mut design: Design| {
            apply_pin_hints(&mut design, lef, self.infer_pins);
            design
        };
        if let [path] = self.paths.as_slice()
            && !self.yosys
            && crate::io::effective_extension(path).is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            let top = self.top.as_deref();
            let design = if with_sim {
                yosys::parse_yosys_json_with_sim_meta(path, top, &mut meta)?
            } else {
                yosys::parse_yosys_json(path, top)?
            };
            return Ok((hinted(with_lib(design)), meta));
        }
        let opts = ParseOptions {
            paths: self.paths.clone(),
            include_dirs: self.include_dirs.clone(),
            defines: self.defines.clone(),
            top: self.top.clone(),
        };
        let design = match (self.yosys, with_sim) {
            (true, true) => with_lib(yosys::run_yosys_verilog_with_sim_meta(&opts, &mut meta)?),
            (true, false) => with_lib(yosys::run_yosys_verilog(&opts)?),
            (false, true) => crate::verilog::parse_verilog_with_sim_meta(&opts, lib, &mut meta)?,
            (false, false) => crate::verilog::parse_verilog_with_lib(&opts, lib)?,
        };
        Ok((hinted(design), meta))
    }
}

/// Fills `design.pin_hints` for the leaf cells it uses: the `PIN`s of
/// `lef` and, with `infer_pins`, guesses from pin and cell names. Ports
/// and `cell_lib` stay as loaded; [`Design::effective_pin_dir`] reads both.
pub fn apply_pin_hints(design: &mut Design, lef: Option<&LefLibrary>, infer_pins: bool) {
    let inferred = if infer_pins {
        inferred_pin_hints(design)
    } else {
        BTreeMap::new()
    };
    set_pin_hints(design, lef, inferred);
}

/// Sets the LEF layer of `design.pin_hints` from `lef` beside `inferred`.
fn set_pin_hints(
    design: &mut Design,
    lef: Option<&LefLibrary>,
    inferred: BTreeMap<SmolStr, CellPinHints>,
) {
    let lef = (pin_infer::leaf_cells(design).into_keys())
        .filter_map(|name| {
            let mac = lef?.macros.get(name).filter(|m| !m.pin_meta.is_empty())?;
            let pins = (mac.pin_meta.iter()).map(|p| {
                let hint = PinHint {
                    dir: p.dir,
                    is_pg: p.is_pg,
                    is_clock: p.is_clock,
                    is_reset: false,
                    is_scan: false,
                };
                (p.name.clone(), hint)
            });
            let hints = CellPinHints {
                seq: None,
                bus_bit_chars: mac.bus_bit_chars,
                pins: pins.collect(),
            };
            Some((name.clone(), hints))
        })
        .collect();
    let hints = PinHintLibrary { lef, inferred };
    design.pin_hints = (hints != PinHintLibrary::default()).then(|| Arc::new(hints));
}

/// Guessed pins of each leaf cell type, from the ports of all its modules;
/// a Liberty cell only for the pins Liberty lacks, as a pin or as a bus,
/// so a bus whose members disagree on a direction is not given one.
fn inferred_pin_hints(design: &Design) -> BTreeMap<SmolStr, CellPinHints> {
    let mut inferred = BTreeMap::new();
    for (name, modules) in pin_infer::leaf_cells(design) {
        let meta = design.cell_meta(modules[0].id);
        let ports = || modules.iter().flat_map(|m| &m.ports);
        let ctx = pin_infer::cell_context(design, &modules);
        let pins: BTreeMap<SmolStr, PinHint> = ports()
            .filter(|p| {
                meta.is_none_or(|c| {
                    c.find_pin(&p.name).is_none() && c.bus_pins(&p.name).next().is_none()
                })
            })
            .filter_map(|p| Some((p.name.clone(), ctx.classify_pin(&p.name)?)))
            .collect();
        let seq = ctx.seq.filter(|_| meta.is_none());
        if seq.is_some() || !pins.is_empty() {
            let hints = CellPinHints {
                seq,
                bus_bit_chars: None,
                pins,
            };
            inferred.insert(name.clone(), hints);
        }
    }
    inferred
}

/// `-D` values: `NAME` or `NAME=VALUE`.
pub fn parse_define(s: &str) -> Result<(String, Option<String>), String> {
    Ok(match s.split_once('=') {
        Some((name, value)) => (name.to_string(), Some(value.to_string())),
        None => (s.to_string(), None),
    })
}

/// Opens the viewer on `design`. With `watch`, saving any input reloads it
/// through `config`.
pub fn run(design: Design, config: &LoadConfig, surface: SurfaceArg, watch: bool) -> Result<()> {
    run_with_options(design, config, surface, watch, ViewerOptions::default())
}

/// Opens the viewer on `design` with explicit [`ViewerOptions`].
pub fn run_with_options(
    design: Design,
    config: &LoadConfig,
    surface: SurfaceArg,
    watch: bool,
    opts: ViewerOptions,
) -> Result<()> {
    let none = SimMetadata::default;
    run_with_sim_meta(design, config, surface, watch, opts, none(), none())
}

/// [`run_with_options`] with what the loaders of the design and of the
/// `--compare` netlist found for the sandbox (`S`); `--watch` reloads both
/// the design and its metadata.
pub fn run_with_sim_meta(
    design: Design,
    config: &LoadConfig,
    surface: SurfaceArg,
    watch: bool,
    opts: ViewerOptions,
    sim_meta: SimMetadata,
    compare_sim_meta: SimMetadata,
) -> Result<()> {
    // Both happen before the alternate screen: the probe reads the terminal's
    // replies from stdin, and a surface error prints as a plain message.
    let screen = Screen::probe(surface, false)?;
    let none = ViewerAnalysis::default();
    let meta = (sim_meta, compare_sim_meta);
    run_with_analysis(design, config, screen, watch, opts, meta, none)
}

/// The terminal's capabilities and the surface resolved for them, probed
/// once on the main thread, before a load behind [`run_with_spinner`].
pub struct Screen {
    caps: TerminalCaps,
    env: TerminalEnv,
    surface: Box<dyn RenderSurface>,
    /// The loading card's terminal (raw mode, alternate screen), kept for
    /// the viewer after a slow load; restored once when dropped.
    handoff: Option<loading::ScreenGuard>,
}

impl Screen {
    /// Probes for `arg`: a physical `layout` takes [`resolve_pnr_surface`]'s
    /// colour fallback, a schematic [`resolve_surface`]'s.
    pub fn probe(arg: SurfaceArg, layout: bool) -> Result<Self> {
        let env = TerminalEnv::from_env();
        let caps = TerminalCaps::for_surface_with_env(arg, &env);
        let surface = resolve_lab_surface(arg, layout, &caps, &env)?;
        Ok(Self {
            caps,
            env,
            surface,
            handoff: None,
        })
    }

    /// [`run_with_spinner`] for the viewer this screen opens: the card of a
    /// load that succeeds stays up until the viewer takes the terminal over,
    /// so the screen never flashes back between them; a failure, a cancel or
    /// a panic restores it at once.
    pub fn load_with_spinner<T, F>(
        &mut self,
        label: &str,
        size_bytes: Option<u64>,
        load: F,
    ) -> LoadOutcome<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        let (outcome, guard) = loading::load_keeping_screen(label, size_bytes, load);
        self.handoff = guard;
        outcome
    }

    /// Whether the loading card's terminal is held for the viewer, so a
    /// warning printed now would land on its alternate screen.
    pub fn holds_terminal(&self) -> bool {
        self.handoff.is_some()
    }

    /// The held terminal, showing "Building view" while the viewer is built
    /// on this thread; `None` (restored) when there is none or it fails.
    fn take_building(&mut self) -> Option<loading::ScreenGuard> {
        let mut guard = self.handoff.take()?;
        guard.draw_building().ok().map(|()| guard)
    }
}

/// [`run_with_sim_meta`] on a [`Screen`] probed beforehand, with the
/// `--saif`, `--power` and CTS data of `analysis`; `sim_meta` holds the
/// design's metadata, then the `--compare` netlist's.
pub fn run_with_analysis(
    design: Design,
    config: &LoadConfig,
    screen: Screen,
    watch: bool,
    opts: ViewerOptions,
    sim_meta: (SimMetadata, SimMetadata),
    analysis: ViewerAnalysis,
) -> Result<()> {
    let plan = SidecarPlan::default();
    run_schematic(
        design, config, screen, watch, opts, sim_meta, analysis, plan,
    )
}

/// [`run_with_analysis`] that reads the files of `sidecars` on one worker
/// once the schematic shows, drawing each as it comes in.
pub fn run_with_sidecars(
    design: Design,
    config: &LoadConfig,
    screen: Screen,
    watch: bool,
    opts: ViewerOptions,
    sim_meta: (SimMetadata, SimMetadata),
    sidecars: SidecarPlan,
) -> Result<()> {
    let analysis = ViewerAnalysis::default();
    run_schematic(
        design, config, screen, watch, opts, sim_meta, analysis, sidecars,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_schematic(
    design: Design,
    config: &LoadConfig,
    screen: Screen,
    watch: bool,
    opts: ViewerOptions,
    sim_meta: (SimMetadata, SimMetadata),
    analysis: ViewerAnalysis,
    sidecars: SidecarPlan,
) -> Result<()> {
    let mut screen = screen;
    let handoff = screen.take_building();
    let watcher = watch.then(|| watch_inputs(config)).transpose()?;
    let sidecars = sidecar::Sidecars::spawn(sidecars);
    let mut app = App::with_surface_unbuilt(design, screen.caps, screen.surface);
    app.terminal_env = screen.env;
    app.set_sim_metadata(sim_meta.0);
    app.set_compare_sim_metadata(sim_meta.1);
    app.apply_startup(opts, analysis);
    app.sidecars = sidecars;
    let reloads = watcher.map(|(watcher, events)| {
        let config = config.clone();
        let load = move || config.load_with_sim_meta().map(|(d, meta)| (d, Some(meta)));
        (watcher, spawn_loader(events, load))
    });
    run_app_on(app, reloads.as_ref().map(|(_, designs)| designs), handoff)
}

/// Opens the live P&R view of the top module with `seed`; `animate` plays
/// it from the first frame.
pub fn run_pnr(design: Design, surface: SurfaceArg, seed: u64, animate: bool) -> Result<()> {
    // A top too large to place is refused before its schematic is laid out.
    let top = design.primary_top();
    if let Some(why) = top.and_then(|top| pnr_session::pnr_refusal(&design, top)) {
        anyhow::bail!(why);
    }
    let env = TerminalEnv::from_env();
    let caps = TerminalCaps::for_surface_with_env(surface, &env);
    let surface = resolve_pnr_surface_with_env(surface, &caps, &env)?;
    let mut app = App::with_surface(design, caps, surface);
    app.terminal_env = env;
    app.open_pnr(seed, animate);
    run_app(app, None)
}

/// Opens the Layout view of `phys`, or the Split view beside the RTL design
/// in `rtl`; `Auto` falls back to HalfBlock as for `pnr`.
pub fn run_layout(
    phys: PhysicalLayout,
    rtl: Option<(Design, CrossProbeMap)>,
    surface: SurfaceArg,
) -> Result<()> {
    run_layout_with_options(phys, rtl, surface, ViewerOptions::default())
}

/// Opens the Layout or Split view with explicit [`ViewerOptions`].
pub fn run_layout_with_options(
    phys: PhysicalLayout,
    rtl: Option<(Design, CrossProbeMap)>,
    surface: SurfaceArg,
    opts: ViewerOptions,
) -> Result<()> {
    let screen = Screen::probe(surface, true)?;
    run_layout_with_analysis(phys, rtl, screen, opts, ViewerAnalysis::default())
}

/// [`run_layout_with_options`] on a [`Screen`] probed beforehand, with the
/// `--saif`, `--power` and CTS data of `analysis`.
pub fn run_layout_with_analysis(
    phys: PhysicalLayout,
    rtl: Option<(Design, CrossProbeMap)>,
    screen: Screen,
    opts: ViewerOptions,
    analysis: ViewerAnalysis,
) -> Result<()> {
    run_layout_viewer(phys, rtl, screen, opts, analysis, SidecarPlan::default())
}

/// [`run_layout_with_analysis`] that reads the files of `sidecars` on one
/// worker once the layout shows, drawing each as it comes in.
pub fn run_layout_with_sidecars(
    phys: PhysicalLayout,
    rtl: Option<(Design, CrossProbeMap)>,
    screen: Screen,
    opts: ViewerOptions,
    sidecars: SidecarPlan,
) -> Result<()> {
    run_layout_viewer(phys, rtl, screen, opts, ViewerAnalysis::default(), sidecars)
}

fn run_layout_viewer(
    phys: PhysicalLayout,
    rtl: Option<(Design, CrossProbeMap)>,
    screen: Screen,
    opts: ViewerOptions,
    analysis: ViewerAnalysis,
    sidecars: SidecarPlan,
) -> Result<()> {
    let mut screen = screen;
    let handoff = screen.take_building();
    let sidecars = sidecar::Sidecars::spawn(sidecars);
    let mut app = App::layout_with_surface_unbuilt(phys, rtl, screen.caps, screen.surface);
    app.terminal_env = screen.env;
    app.apply_startup(opts, analysis);
    app.sidecars = sidecars;
    run_app_on(app, None, handoff)
}

/// Starts the LibreLane / OpenROAD run before taking the terminal, so a
/// missing tool prints as a plain error, then streams its stages into the
/// Layout view, or the Split view beside `rtl`. Quitting stops the run.
pub fn run_flow(config: FlowConfig, rtl: Option<Design>, surface: SurfaceArg) -> Result<()> {
    run_flow_with_options(config, rtl, surface, ViewerOptions::default())
}

/// Starts the Flow view with explicit [`ViewerOptions`].
pub fn run_flow_with_options(
    config: FlowConfig,
    rtl: Option<Design>,
    surface: SurfaceArg,
    opts: ViewerOptions,
) -> Result<()> {
    let run = FlowRun::start(config)?;
    // The RTL takes the run's LEF pins, keeping any inferred ones.
    let rtl = rtl.map(|mut rtl| {
        let inferred = rtl.pin_hints.as_ref().map(|h| h.inferred.clone());
        set_pin_hints(&mut rtl, run.lef.as_deref(), inferred.unwrap_or_default());
        rtl
    });
    let env = TerminalEnv::from_env();
    let caps = TerminalCaps::for_surface_with_env(surface, &env);
    let surface = resolve_pnr_surface_with_env(surface, &caps, &env)?;
    let mut app = App::flow_with_surface(run, rtl, caps, surface);
    app.terminal_env = env;
    app.apply_options(opts);
    run_app(app, None)
}

/// The surface for `pnr --surface`: as [`resolve_surface`], except that
/// `Auto` falls back to HalfBlock instead of Box so cells and metal layers
/// show in colour.
pub fn resolve_pnr_surface(arg: SurfaceArg, caps: &TerminalCaps) -> Result<Box<dyn RenderSurface>> {
    resolve_pnr_surface_with_env(arg, caps, &TerminalEnv::default())
}

/// [`resolve_pnr_surface`] on the terminal `env` describes: `Auto` takes
/// HalfBlock only where truecolor is known to work, and stays Box elsewhere.
pub fn resolve_pnr_surface_with_env(
    arg: SurfaceArg,
    caps: &TerminalCaps,
    env: &TerminalEnv,
) -> Result<Box<dyn RenderSurface>> {
    let surface = resolve_surface(arg, caps)?;
    let colour = env.truecolor && !env.basic_term;
    Ok(
        if arg == SurfaceArg::Auto && surface.kind() == SurfaceKind::Box && colour {
            Box::<HalfBlockSurface>::default()
        } else {
            surface
        },
    )
}

/// The surface of a lab lesson: physical layouts take
/// [`resolve_pnr_surface_with_env`]'s colour fallback, schematics
/// [`resolve_surface`]'s.
pub fn resolve_lab_surface(
    arg: SurfaceArg,
    prefers_color: bool,
    caps: &TerminalCaps,
    env: &TerminalEnv,
) -> Result<Box<dyn RenderSurface>> {
    if prefers_color {
        resolve_pnr_surface_with_env(arg, caps, env)
    } else {
        resolve_surface(arg, caps)
    }
}

/// Opens a built-in lab lesson, with the lesson picker over it when `open_picker`.
pub fn run_lab(loaded: LoadedLesson, surface: SurfaceArg, open_picker: bool) -> Result<()> {
    let env = TerminalEnv::from_env();
    let caps = TerminalCaps::for_surface_with_env(surface, &env);
    let mut app = App::from_lab_lesson_with_env(loaded, caps, env, surface)?;
    if open_picker {
        app.open_lab_picker();
    }
    run_app(app, None)
}

/// Opens `sililand play` on `app`. Refuses a piped stdin or stdout before
/// touching the terminal; restores the terminal however the loop ends.
pub fn run_playground(mut app: PlaygroundApp) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        anyhow::bail!(
            "`sililand play` needs an interactive terminal; run `sililand play --list` to print the scenarios"
        );
    }
    let result = (|| -> Result<()> {
        enter_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen)?;
        let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        terminal.draw(|frame| app.render(frame))?;
        while !app.should_quit {
            if app.handle_event(&event::read()?) {
                terminal.draw(|frame| app.render(frame))?;
            }
        }
        Ok(())
    })();
    restore_terminal();
    result
}

/// Buffers a frame's output, inside a `DECSET 2026` synchronized update
/// where the terminal applies one, so clears, resizes, cell diffs, and
/// graphics arrive in one write.
struct FrameBuffer<W> {
    inner: W,
    buf: Vec<u8>,
    batching: bool,
    sync_update: bool,
    cursor_hidden: bool,
    empty_draw: Vec<u8>,
}

/// Shared handle to [`FrameBuffer`]: one clone goes to `CrosstermBackend`, the
/// other brackets each frame with `begin_frame` / `finish_frame` without
/// needing `ratatui`'s unstable `writer_mut` feature.
struct FrameSink<W>(Rc<RefCell<FrameBuffer<W>>>);

impl<W> Clone for FrameSink<W> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

/// Exact bytes `CrosstermBackend::draw(empty) + hide_cursor` emits for this
/// build's feature set, so idle no-op redraws skip writing to the terminal.
fn empty_draw_bytes() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut backend = CrosstermBackend::new(&mut bytes);
        let _ = backend.draw(std::iter::empty());
        let _ = backend.hide_cursor();
    }
    bytes
}

impl<W: Write> FrameSink<W> {
    /// Brackets each frame in `DECSET 2026` only when `sync_update`.
    fn new(inner: W, sync_update: bool) -> Self {
        Self(Rc::new(RefCell::new(FrameBuffer {
            inner,
            buf: Vec::with_capacity(64 * 1024),
            batching: false,
            sync_update,
            cursor_hidden: false,
            empty_draw: empty_draw_bytes(),
        })))
    }

    /// Starts buffering a frame, with `BeginSynchronizedUpdate` when synced;
    /// returns the byte length of that header so `finish_frame` can inspect
    /// the body.
    fn begin_frame(&self) -> usize {
        let mut b = self.0.borrow_mut();
        b.buf.clear();
        b.batching = true;
        if b.sync_update {
            let _ = queue!(&mut b.buf, BeginSynchronizedUpdate);
        }
        b.buf.len()
    }

    /// Ends the frame batch. Failed draws discard the unsent buffer; idle draws
    /// whose body matches a no-op draw once the cursor is already hidden skip
    /// writing altogether; all other frames flush in one `write_all`.
    fn finish_frame(&self, begin_len: usize, ok: bool) -> io::Result<()> {
        let mut guard = self.0.borrow_mut();
        let b = &mut *guard;
        b.batching = false;
        if !ok {
            b.buf.clear();
            return Ok(());
        }
        let body = &b.buf[begin_len..];
        if b.cursor_hidden && (body.is_empty() || body == b.empty_draw.as_slice()) {
            b.buf.clear();
            return Ok(());
        }
        if b.sync_update {
            queue!(&mut b.buf, EndSynchronizedUpdate)?;
        }
        let res = b.flush_batch();
        if res.is_ok() {
            b.cursor_hidden = true;
        }
        res
    }
}

impl<W: Write> FrameBuffer<W> {
    /// Writes the batch in one `write_all` and empties it. A batch buffer
    /// grown by a large frame (a Kitty transmission) shrinks back once frames
    /// are small again instead of holding megabytes.
    fn flush_batch(&mut self) -> io::Result<()> {
        let written = self.buf.len();
        let res = self
            .inner
            .write_all(&self.buf)
            .and_then(|()| self.inner.flush());
        self.buf.clear();
        if self.buf.capacity() > 512 * 1024 && self.buf.capacity() > written.saturating_mul(4) {
            self.buf.shrink_to(256 * 1024);
        }
        res
    }
}

impl<W: Write> Write for FrameSink<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut b = self.0.borrow_mut();
        if b.batching {
            b.buf.extend_from_slice(data);
            Ok(data.len())
        } else {
            b.inner.write(data)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut b = self.0.borrow_mut();
        if b.batching { Ok(()) } else { b.inner.flush() }
    }
}

fn draw_frame<W: Write>(
    terminal: &mut Terminal<CrosstermBackend<FrameSink<W>>>,
    sink: &FrameSink<W>,
    app: &mut App,
) -> io::Result<()> {
    let begin_len = sink.begin_frame();
    let env = app.terminal_env;
    let draw_res = (|| {
        if app.take_terminal_clear() {
            terminal.clear()?;
        }
        terminal.draw(|frame| {
            app.render(frame);
            if !env.truecolor {
                downgrade_buffer_colors(frame.buffer_mut(), env.is_dumb);
            }
        })?;
        Ok(())
    })();
    let end_res = sink.finish_frame(begin_len, draw_res.is_ok());
    draw_res.and(end_res)
}

/// The xterm 256-colour index nearest `(r, g, b)`: the closer, by squared
/// distance, of the 6×6×6 cube (16-231) and the 24-step gray ramp (232-255).
pub fn rgb_to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let rgb = [r, g, b].map(i32::from);
    let dist = |v: [i32; 3]| (0..3).map(|k| (rgb[k] - v[k]).pow(2)).sum::<i32>();
    let level = |c: i32| (0..6).min_by_key(|&i| (LEVELS[i] - c).abs()).unwrap_or(0);
    let [ri, gi, bi] = rgb.map(level);
    let cube = dist([LEVELS[ri], LEVELS[gi], LEVELS[bi]]);
    let step = ((rgb.iter().sum::<i32>() / 3 - 3) / 10).clamp(0, 23);
    let gray = dist([8 + 10 * step; 3]);
    let index = if gray < cube {
        232 + step as usize
    } else {
        16 + 36 * ri + 6 * gi + bi
    };
    index as u8
}

/// Rewrites a frame's 24-bit colours for a terminal without them: the
/// nearest 256-colour index, or the default colour on `dumb`. The
/// foreground of a Kitty placeholder cell (`U+10EEEE`, maybe after a
/// delete escape) carries its image id and stays.
pub fn downgrade_buffer_colors(buf: &mut ratatui::buffer::Buffer, is_dumb: bool) {
    use ratatui::style::Color;
    let map = |color: Color| match color {
        Color::Rgb(..) if is_dumb => Color::Reset,
        Color::Rgb(r, g, b) => Color::Indexed(rgb_to_ansi256(r, g, b)),
        other => other,
    };
    for cell in &mut buf.content {
        if !cell.symbol().contains('\u{10EEEE}') {
            cell.fg = map(cell.fg);
        }
        cell.bg = map(cell.bg);
    }
}

/// Whether raw mode is on, so [`restore_terminal`] never writes escapes to
/// a terminal nobody set up, or to a pipe.
static TERMINAL_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Whether the viewer brackets frames in `DECSET 2026`, which
/// [`restore_terminal`] then closes.
static SYNC_ENABLED: AtomicBool = AtomicBool::new(false);
/// Whether the viewer turned mouse reporting on, which
/// [`restore_terminal`] then turns off.
static MOUSE_ENABLED: AtomicBool = AtomicBool::new(false);

/// Unix mouse reporting: presses, drags and SGR coordinates, without
/// all-motion (`?1003h`), which the viewer ignores, or urxvt's `?1015h`.
#[cfg_attr(not(unix), allow(dead_code))]
const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1006h";
/// [`MOUSE_ON`] undone in reverse order.
#[cfg_attr(not(unix), allow(dead_code))]
const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1002l\x1b[?1000l";

/// Turns mouse reporting on or off: [`MOUSE_ON`] / [`MOUSE_OFF`] on Unix,
/// the console API pair on Windows.
fn set_mouse(out: &mut impl Write, on: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        out.write_all(if on { MOUSE_ON } else { MOUSE_OFF }.as_bytes())?;
        out.flush()
    }
    #[cfg(not(unix))]
    {
        use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
        if on {
            execute!(out, EnableMouseCapture)
        } else {
            execute!(out, DisableMouseCapture)
        }
    }
}

/// Turns raw mode on for the viewer or the loading card, the process's one
/// panic hook installed first (once, not stacked per run): it restores the
/// terminal before the previous hook reports.
fn enter_raw_mode() -> io::Result<()> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal();
            prev_hook(info);
        }));
    });
    enable_raw_mode()?;
    TERMINAL_ACTIVE.store(true, Ordering::SeqCst);
    Ok(())
}

/// Whether raw mode is still on: a panic restores the terminal from any
/// thread.
fn terminal_active() -> bool {
    TERMINAL_ACTIVE.load(Ordering::SeqCst)
}

/// Closes synchronized update and mouse capture where the viewer turned them
/// on, then the hidden cursor, the alternate screen and raw mode, each on
/// its own so one failing never skips the rest; nothing once restored or
/// before [`enter_raw_mode`].
fn restore_terminal() {
    if !TERMINAL_ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let mut out = io::stdout();
    if SYNC_ENABLED.swap(false, Ordering::SeqCst) {
        let _ = execute!(out, EndSynchronizedUpdate);
    }
    if MOUSE_ENABLED.swap(false, Ordering::SeqCst) {
        let _ = set_mouse(&mut out, false);
    }
    let _ = execute!(out, Show);
    let _ = execute!(out, LeaveAlternateScreen);
    let _ = disable_raw_mode();
}

fn run_app(app: App, reloads: Option<&Latest<Reloaded>>) -> Result<()> {
    run_app_on(app, reloads, None)
}

/// [`run_app`], on the terminal a loading card kept when `handoff` holds
/// one: raw mode and the alternate screen are on already, so only mouse
/// capture is added and the card is cleared away before the first frame.
/// Restores the terminal once, whichever way it ends, then prints each
/// analysis file that failed.
fn run_app_on(
    mut app: App,
    reloads: Option<&Latest<Reloaded>>,
    handoff: Option<loading::ScreenGuard>,
) -> Result<()> {
    app.set_smooth_camera(true);
    app.search_sliced = true;
    let env = app.terminal_env;
    let setup = (|| -> Result<_> {
        if handoff.is_none() {
            enter_raw_mode()?;
            execute!(io::stdout(), EnterAlternateScreen)?;
        }
        // `dumb` and the VT types get no mouse escapes at all.
        if !env.basic_term {
            MOUSE_ENABLED.store(true, Ordering::SeqCst);
            set_mouse(&mut io::stdout(), true)?;
        }
        SYNC_ENABLED.store(env.sync_update, Ordering::SeqCst);
        let sink = FrameSink::new(io::stdout(), env.sync_update);
        let mut terminal = Terminal::new(CrosstermBackend::new(sink.clone()))?;
        if handoff.is_some() {
            terminal.clear()?;
        }
        Ok((terminal, sink))
    })();
    let result = setup.and_then(|(mut terminal, sink)| {
        let result = event_loop(&mut terminal, &sink, &mut app, reloads);
        drop(terminal);
        app.left.surface.clear_graphics();
        app.right.surface.clear_graphics();
        result
    });
    restore_terminal();
    for failure in app.sidecar_failures() {
        eprintln!("warning: could not read {failure}");
    }
    if let Some(panic) = app.take_sidecar_panic() {
        std::panic::resume_unwind(panic);
    }
    result
}

/// How often the event loop looks for analysis files read.
const SIDECAR_POLL: Duration = Duration::from_millis(50);

/// The wait for the next analysis file or raw report line, while one is read.
fn sidecar_wait(app: &App) -> Option<Duration> {
    (app.sidecars_pending() || app.preview_pending()).then_some(SIDECAR_POLL)
}

type WatchEvents = Receiver<notify::Result<notify::Event>>;

/// Time between the steps of a gliding camera on text and Kitty surfaces.
const CAMERA_FRAME: Duration = Duration::from_millis(16);
/// Post-draw cooldown for gliding camera steps on Sixel (caps rate at <= 30 fps).
const SIXEL_CAMERA_FRAME: Duration = Duration::from_millis(33);

fn camera_frame_interval(app: &App) -> Duration {
    let sixel_visible = app.left.surface.kind() == SurfaceKind::Sixel
        || (app.view_mode() == ViewMode::Split && app.right.surface.kind() == SurfaceKind::Sixel);
    if sixel_visible {
        SIXEL_CAMERA_FRAME
    } else {
        CAMERA_FRAME
    }
}

/// Paces smooth camera steps independently from P&R/VCD redraws.
#[derive(Debug, Default)]
struct CameraPacer {
    /// Start instant of the last camera step, for real wall-clock `dt`.
    last_step: Option<Instant>,
    /// Earliest instant the next camera step may run.
    next_due: Option<Instant>,
}

impl CameraPacer {
    fn wait(&self, now: Instant) -> Duration {
        self.next_due
            .map_or(Duration::ZERO, |due| due.saturating_duration_since(now))
    }

    fn due_dt(&mut self, now: Instant, interval: Duration) -> Option<Duration> {
        match self.last_step {
            None => {
                self.last_step = Some(now);
                Some(interval)
            }
            Some(prev) if self.next_due.is_none_or(|due| now >= due) => {
                self.last_step = Some(now);
                Some(now.saturating_duration_since(prev))
            }
            Some(_) => None,
        }
    }

    fn on_step_drawn(
        &mut self,
        step_start: Instant,
        drawn_at: Instant,
        interval: Duration,
        pace_from_done: bool,
    ) {
        // A step that drew within its interval keeps the steady beat from
        // its start; one that overran waits a whole interval after drawing.
        let overran = drawn_at.saturating_duration_since(step_start) > interval;
        let base = if pace_from_done || overran {
            drawn_at
        } else {
            step_start
        };
        self.next_due = Some(base + interval);
    }

    fn reset(&mut self) {
        self.last_step = None;
        self.next_due = None;
    }
}

fn event_loop<W: Write>(
    terminal: &mut Terminal<CrosstermBackend<FrameSink<W>>>,
    sink: &FrameSink<W>,
    app: &mut App,
    reloads: Option<&Latest<Reloaded>>,
) -> Result<()> {
    draw_frame(terminal, sink, app)?;
    // P&R/Flow and VCD playback keep their own clocks, so neither paces the other.
    let mut last_tick = Instant::now();
    let mut last_vcd_tick = Instant::now();
    let vcd_interval = Duration::from_millis(VCD_PLAY_MS);
    let mut pacer = CameraPacer::default();
    while !app.quit {
        let mut redraw = false;
        let mut stepped_camera = false;
        let mut step_start = Instant::now();
        // Wake for the next camera step or tick, or now and then for a
        // reloaded design; with none, wait for input.
        let anim_wait = app.camera_animating().then(|| pacer.wait(Instant::now()));
        let pnr_wait = app.needs_pnr_flow_tick().then(|| {
            app.pnr_flow_tick_interval()
                .saturating_sub(last_tick.elapsed())
        });
        let vcd_wait = app
            .vcd_playing()
            .then(|| vcd_interval.saturating_sub(last_vcd_tick.elapsed()));
        let reload_wait = reloads.map(|_| Duration::from_millis(200));
        let wait = [
            anim_wait,
            pnr_wait,
            vcd_wait,
            reload_wait,
            sidecar_wait(app),
            app.search_wait(Instant::now()),
        ]
        .into_iter()
        .flatten()
        .min();
        // Input queued past the wake time waits for the next pass.
        let deadline = wait.map(|w| Instant::now() + w);
        let (before_pnr, before_vcd) = (playback(app), vcd_playback(app));
        // Input or a reload: the status line is free for a failure not shown.
        let mut fresh = false;
        if wait.map_or(Ok(true), event::poll)? {
            let outcome = handle_events_detail(
                app,
                event::read()?,
                capped(|| {
                    let due = deadline.is_some_and(|d| Instant::now() >= d);
                    Ok(if !due && event::poll(Duration::ZERO)? {
                        Some(event::read()?)
                    } else {
                        None
                    })
                }),
            )?;
            redraw |= outcome.redraw_now;
            fresh = true;
        }
        // A new glide steps at once, a running one once its deadline is due,
        // by the real time since the previous step.
        if app.camera_animating() {
            let now = Instant::now();
            let interval = camera_frame_interval(app);
            if let Some(dt) = pacer.due_dt(now, interval) {
                step_start = now;
                if app.advance_camera(dt) {
                    redraw = true;
                    stepped_camera = true;
                }
            }
        }
        if let Some(result) = reloads.and_then(Latest::take) {
            app.reload_with_sim_meta(result);
            redraw = true;
            fresh = true;
        }
        // After the reload, so each file binds to the design now shown.
        redraw |= app.take_sidecars(fresh);
        redraw |= app.poll_preview();
        // A slice of an open Search, once typing paused.
        redraw |= app.tick_search(Instant::now());
        // A replay or resume shows its first frame for a whole interval; due
        // ticks otherwise run during a stream of input too, such as a drag.
        let restarted_pnr = restarted(before_pnr, playback(app));
        let restarted_vcd = restarted(before_vcd, vcd_playback(app));
        redraw |= restarted_pnr || restarted_vcd;
        if !restarted_pnr
            && app.needs_pnr_flow_tick()
            && last_tick.elapsed() >= app.pnr_flow_tick_interval()
        {
            redraw |= app.tick_pnr_flow();
            last_tick = Instant::now();
        }
        if !restarted_vcd && app.vcd_playing() && last_vcd_tick.elapsed() >= vcd_interval {
            redraw |= app.tick_vcd();
            last_vcd_tick = Instant::now();
        }
        if redraw {
            draw_frame(terminal, sink, app)?;
            if stepped_camera {
                let done = Instant::now();
                let interval = camera_frame_interval(app);
                pacer.on_step_drawn(step_start, done, interval, interval == SIXEL_CAMERA_FRAME);
            }
        }
        if restarted_pnr {
            last_tick = Instant::now();
        }
        if restarted_vcd {
            last_vcd_tick = Instant::now();
        }
        if !app.camera_animating() {
            pacer.reset();
        }
    }
    Ok(())
}

/// The P&R playback cursor and whether it plays.
fn playback(app: &App) -> Option<(usize, bool)> {
    app.pnr().map(|s| (s.cursor, s.playing))
}

/// The VCD cursor and whether it plays.
fn vcd_playback(app: &App) -> Option<(usize, bool)> {
    app.vcd().map(|v| (v.cursor_idx, v.playing))
}

/// Whether input started playback or sent it back: it plays now, and was
/// paused or further along.
fn restarted(before: Option<(usize, bool)>, after: Option<(usize, bool)>) -> bool {
    matches!((before, after), (Some((c0, p0)), Some((c1, true))) if !p0 || c1 < c0)
}

/// A design loaded again by `--watch`, with its sandbox metadata.
type Reloaded = (Design, Option<SimMetadata>);

/// Events one pass of the event loop handles at most.
const DRAIN_CAP: usize = 256;

/// `next` until a pass has [`DRAIN_CAP`] events, the first and the one read
/// ahead included; the rest stay queued for the next pass.
fn capped(
    mut next: impl FnMut() -> io::Result<Option<Event>>,
) -> impl FnMut() -> io::Result<Option<Event>> {
    let mut drained = 1;
    move || {
        if drained >= DRAIN_CAP {
            return Ok(None);
        }
        let event = next()?;
        drained += usize::from(event.is_some());
        Ok(event)
    }
}

/// The newest result [`spawn_loader`] loaded, until taken: a newer one
/// replaces it, so the loader never waits on the viewer.
struct Latest<T> {
    slot: Arc<Mutex<Option<Result<T>>>>,
    /// A token per result stored; disconnected once the loader ends.
    wake: Receiver<()>,
}

impl<T> Latest<T> {
    /// The newest result, once one was stored since the last take.
    fn take(&self) -> Option<Result<T>> {
        self.wake.try_recv().ok()?;
        self.slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// The next result within `timeout`; `Err` on a timeout, or once the
    /// loader ended with nothing left to take.
    #[cfg(test)]
    fn recv_timeout(&self, timeout: Duration) -> Result<Result<T>, RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        loop {
            (self.wake).recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
            if let Some(result) = self
                .slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                return Ok(result);
            }
        }
    }
}

/// Loads the design again after its inputs change, off the UI thread. Saves
/// less than [`RELOAD_SETTLE`] apart load once, and a save during a load
/// drops that load's result for a fresh one. Every reload reads all inputs,
/// `.lib` included, as nothing watches the `.lib`.
fn spawn_loader<T: Send + 'static>(
    events: WatchEvents,
    mut load: impl FnMut() -> Result<T> + Send + 'static,
) -> Latest<T> {
    let slot = Arc::new(Mutex::new(None));
    let (wake_tx, wake) = mpsc::sync_channel(1);
    let latest = Latest {
        slot: Arc::clone(&slot),
        wake,
    };
    let changed = |e: &notify::Result<notify::Event>| e.as_ref().is_ok_and(is_reload_event);
    thread::spawn(move || {
        while let Ok(event) = events.recv() {
            if !changed(&event) {
                continue;
            }
            let result = loop {
                let mut quiet = Instant::now() + RELOAD_SETTLE;
                loop {
                    match events.recv_timeout(quiet.saturating_duration_since(Instant::now())) {
                        Ok(e) if changed(&e) => quiet = Instant::now() + RELOAD_SETTLE,
                        Ok(_) => {}
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                let result = load();
                if !events.try_iter().any(|e| changed(&e)) {
                    break result;
                }
            };
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
            // A token already waiting wakes for this result too.
            if let Err(TrySendError::Disconnected(())) = wake_tx.try_send(()) {
                return;
            }
        }
    });
    latest
}

/// Quiet time after the last save before the design loads again.
const RELOAD_SETTLE: Duration = Duration::from_millis(100);

/// What a burst of input events changed: `redraw_now` is true when anything
/// visible changed immediately (non-camera state, cleared status, or a snapped
/// `display_camera`); pure target-camera moves while gliding defer to the next
/// camera step so intermediate frames do not draw an unchanged `display_camera`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EventOutcome {
    redraw_now: bool,
    any_change: bool,
}

/// Handles `first` and the events queued behind it, which `next` yields, in
/// order; returns whether anything on screen changed. A drag followed by
/// another drag is left to the later one, which pans from the same start, and
/// drags, zooms and camera keys re-query the layout once, before the next
/// other event or at the end.
#[cfg(test)]
fn handle_events(
    app: &mut App,
    first: Event,
    next: impl FnMut() -> io::Result<Option<Event>>,
) -> io::Result<bool> {
    handle_events_detail(app, first, next).map(|o| o.any_change)
}

fn handle_events_detail(
    app: &mut App,
    first: Event,
    mut next: impl FnMut() -> io::Result<Option<Event>>,
) -> io::Result<EventOutcome> {
    use MouseEventKind::{Drag, Moved, ScrollDown, ScrollUp};
    let before_display = (app.render_camera(false), app.render_camera(true));
    let had_status = !app.status.is_empty();
    let (mut non_camera, mut moved, mut moved_any) = (false, false, false);
    let mut queued = Some(first);
    while let Some(event) = queued.take() {
        queued = next()?;
        match event {
            Event::Mouse(m) if matches!(m.kind, Drag(_) | ScrollUp | ScrollDown) => {
                let superseded = matches!(m.kind, Drag(_))
                    && matches!(&queued, Some(Event::Mouse(n)) if n.kind == m.kind);
                if superseded {
                    app.skip_drag(&m);
                } else {
                    let m_moved = app.apply_mouse(m);
                    moved |= m_moved;
                    moved_any |= m_moved;
                }
            }
            Event::Key(key) if app.moves_camera(&key) => {
                let k_moved = app.apply_key(key);
                moved |= k_moved;
                moved_any |= k_moved;
            }
            // A bare pointer move changes no layout: no re-query, pending or own.
            Event::Mouse(m) if m.kind == Moved => non_camera |= app.apply_mouse(m),
            event => {
                if std::mem::take(&mut moved) {
                    app.requery();
                }
                non_camera |= match event {
                    Event::Key(key) => app.handle_key(key),
                    Event::Mouse(mouse) => app.handle_mouse(mouse),
                    Event::Resize(..) => true,
                    _ => false,
                };
            }
        }
    }
    if moved {
        app.requery();
    }
    let status_cleared = had_status && app.status.is_empty();
    let display_changed = (app.render_camera(false), app.render_camera(true)) != before_display;
    Ok(EventOutcome {
        redraw_now: non_camera || status_cleared || display_changed,
        any_change: non_camera || moved_any,
    })
}

/// Watches the input directories and the folders holding input files (editors
/// often save by renaming a new file over the old one) plus include dirs.
pub fn watch_inputs(config: &LoadConfig) -> Result<(RecommendedWatcher, WatchEvents)> {
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(tx)?;
    for (dir, mode) in watch_dirs(config) {
        watcher
            .watch(dir, mode)
            .with_context(|| format!("cannot watch {}", dir.display()))?;
    }
    Ok((watcher, rx))
}

/// Each folder to watch once, recursively when any input needs that.
fn watch_dirs(config: &LoadConfig) -> BTreeMap<&Path, RecursiveMode> {
    let mut dirs = BTreeMap::new();
    for path in config.paths.iter().chain(&config.include_dirs) {
        let (dir, mode) = if path.is_dir() {
            (path.as_path(), RecursiveMode::Recursive)
        } else {
            let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
            (
                parent.unwrap_or(Path::new(".")),
                RecursiveMode::NonRecursive,
            )
        };
        let kept = dirs.entry(dir).or_insert(mode);
        if matches!(mode, RecursiveMode::Recursive) {
            *kept = mode;
        }
    }
    dirs
}

/// Whether a watch event should reload: a change to any file but the `.svg`
/// (and `.svg.gz`, `.png`) files `e` and `export` write next to the sources, notes (`.md`), and editor swap,
/// backup and temporary files. Either name of a rename counts, so a file
/// saved by renaming a temporary one over it reloads. Opening a file is not a
/// change, and the reload itself opens every input.
pub fn is_reload_event(event: &notify::Event) -> bool {
    !matches!(event.kind, notify::EventKind::Access(_))
        && event.paths.iter().any(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let name = name.to_ascii_lowercase();
            let scratch = [
                ".svg", ".svg.gz", ".png", ".md", ".swp", ".swx", ".tmp", "~",
            ]
            .iter()
            .any(|end| name.ends_with(end))
                || name.starts_with(".#")
                || (name.starts_with('#') && name.ends_with('#'))
                || name == "4913";
            !scratch
        })
}

/// `file:line: message` for a parse diagnostic.
pub fn describe(d: &Diagnostic) -> String {
    match d.line {
        Some(line) => format!("{}:{line}: {}", d.file.display(), d.message),
        None => format!("{}: {}", d.file.display(), d.message),
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{
        KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    };
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::ir::DesignRef;
    use crate::verilog::parse_verilog;

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
        Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    /// The counter schematic, drawn once so its canvas is laid out.
    fn counter() -> App {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/01_counter.v");
        let design = parse_verilog(&ParseOptions {
            paths: vec![path],
            ..Default::default()
        })
        .unwrap();
        let mut app = App::new(design);
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
        app
    }

    #[test]
    fn load_inner_reads_the_same_design_with_or_without_sim_metadata() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
        let lib = vec![root.join("synopsys/mini_stdcell.lib")];
        let configs = [
            (vec![root.join("verilog/02_alu_hier.v")], lib.clone()),
            (vec![root.join("synopsys/alu_syn.vg")], lib.clone()),
            (vec![root.join("yosys/01_alu_gates.json")], lib),
            (vec![root.join("verilog/01_counter.v")], Vec::new()),
        ];
        for (paths, lib) in configs {
            let config = LoadConfig {
                paths,
                lib,
                ..LoadConfig::default()
            };
            let (with, meta) = config.load_inner(true).unwrap();
            let (without, none) = config.load_inner(false).unwrap();
            assert_eq!(without, with, "{:?}", config.paths);
            assert_eq!(none, SimMetadata::default(), "{:?}", config.paths);
            assert_eq!(config.load().unwrap(), with);
            assert_eq!(config.load_with_sim_meta().unwrap(), (with, meta));
        }
    }

    fn feed(app: &mut App, events: &[Event]) -> bool {
        let mut rest = events[1..].iter().cloned();
        handle_events(app, events[0].clone(), || Ok(rest.next())).unwrap()
    }

    #[test]
    fn moves_change_nothing_and_drags_collapse_up_to_the_release() {
        let mut app = counter();
        let c = app.canvas();
        let (x, y) = (c.x + c.width / 2, c.y + c.height / 2);
        assert!(!feed(&mut app, &[mouse(MouseEventKind::Moved, x, y)]));

        let fitted = app.left.camera;
        let left = MouseButton::Left;
        let events = [
            mouse(MouseEventKind::Down(left), x, y),
            mouse(MouseEventKind::Drag(left), x - 2, y),
            mouse(MouseEventKind::Drag(left), x - 5, y - 1),
            mouse(MouseEventKind::Drag(left), x - 9, y - 3),
            mouse(MouseEventKind::Up(left), x - 9, y - 3),
            // Released: this drag pans nothing.
            mouse(MouseEventKind::Drag(left), x - 30, y),
        ];
        let mut one_by_one = counter();
        for event in &events {
            if let Event::Mouse(m) = event {
                one_by_one.handle_mouse(*m);
            }
        }
        assert!(feed(&mut app, &events));
        let (a, b) = (app.left.camera, one_by_one.left.camera);
        assert!((a.offset_x - b.offset_x).abs() < 1e-9 && (a.offset_y - b.offset_y).abs() < 1e-9);
        assert!((a.offset_x - fitted.offset_x) * a.zoom > 8.9);
    }

    fn key(code: KeyCode, kind: KeyEventKind) -> Event {
        Event::Key(KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind))
    }

    #[test]
    fn camera_keys_apply_as_one_burst_and_held_toggles_do_not_repeat() {
        let events = [
            key(KeyCode::Char('l'), KeyEventKind::Press),
            key(KeyCode::Char('l'), KeyEventKind::Repeat),
            key(KeyCode::Char('l'), KeyEventKind::Release),
            key(KeyCode::Char('+'), KeyEventKind::Repeat),
            key(KeyCode::Char('v'), KeyEventKind::Repeat),
            key(KeyCode::Char('n'), KeyEventKind::Press),
        ];
        let mut one_by_one = counter();
        for event in &events {
            if let Event::Key(k) = event {
                one_by_one.handle_key(*k);
            }
        }
        let mut app = counter();
        let fitted = app.left.camera;
        assert!(feed(&mut app, &events));
        assert_eq!(app.left.camera, one_by_one.left.camera);
        assert_ne!(app.left.camera, fitted);
        assert_eq!(
            app.view_mode(),
            ViewMode::Schematic,
            "a held v does not switch"
        );
        assert_eq!(app.selected, one_by_one.selected);
        assert!(app.selected.is_some());
    }

    #[test]
    fn a_drag_back_to_its_press_is_no_click_when_drags_collapse() {
        let mut app = counter();
        let c = app.canvas();
        let (x, y) = (c.x + 2, c.y + 2);
        let kept = Some(DesignRef::Module(app.module_id()));
        app.selected = kept;
        let left = MouseButton::Left;
        let events = [
            mouse(MouseEventKind::Down(left), x, y),
            mouse(MouseEventKind::Drag(left), x + 4, y),
            mouse(MouseEventKind::Drag(left), x, y),
            mouse(MouseEventKind::Up(left), x, y),
        ];
        feed(&mut app, &events);
        assert_eq!(app.selected, kept);
        feed(&mut app, &[events[0].clone(), events[3].clone()]);
        assert_ne!(app.selected, kept, "a press and release in place clicks");
    }

    #[test]
    fn reloads_for_any_input_and_either_name_of_a_rename() {
        use notify::event::{AccessKind, ModifyKind, RenameMode};
        let event = |kind, names: &[&str]| {
            names.iter().fold(notify::Event::new(kind), |e, n| {
                e.add_path(PathBuf::from(n))
            })
        };
        let modify = notify::EventKind::Modify(ModifyKind::Any);
        let rename = notify::EventKind::Modify(ModifyKind::Name(RenameMode::Both));
        assert!(is_reload_event(&event(modify, &["rtl/defs.inc"])));
        assert!(is_reload_event(&event(modify, &["top.sv"])));
        assert!(is_reload_event(&event(rename, &["top.v.tmp", "top.v"])));
        for scratch in [
            "top.svg",
            "NOTES.md",
            ".top.v.swp",
            "top.v~",
            "4913",
            ".#top.v",
            "#top.v#",
        ] {
            assert!(!is_reload_event(&event(modify, &[scratch])), "{scratch}");
        }
        let access = notify::EventKind::Access(AccessKind::Any);
        assert!(!is_reload_event(&event(access, &["top.v"])));
    }

    #[test]
    fn each_folder_is_watched_once_recursively_when_any_input_needs_it() {
        let dir = std::env::temp_dir().join(format!("sililand_watch_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("inc")).unwrap();
        let config = LoadConfig {
            paths: vec![dir.join("a.v"), dir.join("b.v"), dir.clone()],
            include_dirs: vec![dir.join("inc"), dir.join("inc")],
            ..Default::default()
        };
        let dirs = watch_dirs(&config);
        assert_eq!(dirs.len(), 2);
        assert!(dirs.values().all(|m| matches!(m, RecursiveMode::Recursive)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_during_a_load_drops_that_load_for_a_fresh_one() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (tx, events) = mpsc::channel();
        let save = || {
            let kind = notify::EventKind::Modify(notify::event::ModifyKind::Any);
            Ok(notify::Event::new(kind).add_path(PathBuf::from("top.v")))
        };
        let loads = Arc::new(AtomicUsize::new(0));
        let n = Arc::clone(&loads);
        let designs = spawn_loader(events, move || {
            if n.fetch_add(1, Ordering::SeqCst) == 0 {
                thread::sleep(Duration::from_millis(600));
                anyhow::bail!("the first, stale load");
            }
            Ok(counter().design.unwrap())
        });
        // Two quick saves load once; a third during that load loads again.
        tx.send(save()).unwrap();
        tx.send(save()).unwrap();
        thread::sleep(Duration::from_millis(350));
        tx.send(save()).unwrap();
        let first = designs.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(first.is_ok(), "the stale result is dropped");
        assert_eq!(loads.load(Ordering::SeqCst), 2);
        drop(tx);
        assert!(designs.recv_timeout(Duration::from_secs(2)).is_err());
    }

    fn saved() -> notify::Result<notify::Event> {
        let kind = notify::EventKind::Modify(notify::event::ModifyKind::Any);
        Ok(notify::Event::new(kind).add_path(PathBuf::from("top.v")))
    }

    #[test]
    fn the_loader_keeps_the_newest_result_without_waiting_and_ends_with_the_viewer() {
        let (tx, events) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        let mut n = 0;
        let latest = spawn_loader(events, move || {
            n += 1;
            let result = if n == 1 {
                Err(anyhow::anyhow!("bad save"))
            } else {
                Ok(n)
            };
            done_tx.send(()).unwrap();
            result
        });
        let secs = Duration::from_secs(10);
        // A failed first load is handed over as one.
        tx.send(saved()).unwrap();
        done.recv_timeout(secs).unwrap();
        assert!(latest.recv_timeout(secs).unwrap().is_err());

        // Three loads before the viewer looks: none waits, the newest stays.
        for _ in 0..3 {
            tx.send(saved()).unwrap();
            done.recv_timeout(secs).unwrap();
        }
        let deadline = Instant::now() + secs;
        while !matches!(*latest.slot.lock().unwrap(), Some(Ok(4))) {
            assert!(Instant::now() < deadline, "the newest load was not stored");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(latest.take(), Some(Ok(4))));
        assert!(latest.take().is_none());

        // With the viewer gone, the loader ends after its load in hand.
        drop(latest);
        tx.send(saved()).unwrap();
        done.recv_timeout(secs).unwrap();
        let access = notify::EventKind::Access(notify::event::AccessKind::Any);
        let deadline = Instant::now() + secs;
        while tx.send(Ok(notify::Event::new(access))).is_ok() {
            assert!(Instant::now() < deadline, "the loader kept running");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_pass_handles_at_most_drain_cap_events_and_leaves_the_rest_queued() {
        let mut app = counter();
        let c = app.canvas();
        let moved = mouse(MouseEventKind::Moved, c.x + 1, c.y + 1);
        let mut queue = std::iter::repeat_n(moved, DRAIN_CAP + 10);
        let first = queue.next().unwrap();
        assert!(!handle_events(&mut app, first, capped(|| Ok(queue.next()))).unwrap());
        assert_eq!(queue.len(), 10);
    }

    #[test]
    fn camera_pacer_keeps_the_beat_for_quick_frames_and_rests_after_slow_ones() {
        let ms = Duration::from_millis;
        let mut pacer = CameraPacer::default();
        let t0 = Instant::now();
        pacer.due_dt(t0, CAMERA_FRAME);
        // A 5 ms frame: the next step is due one interval after this one began.
        pacer.on_step_drawn(t0, t0 + ms(5), CAMERA_FRAME, false);
        assert_eq!(pacer.wait(t0 + ms(5)), CAMERA_FRAME - ms(5));
        // A 30 ms frame overran: a whole interval after it was drawn.
        let t1 = t0 + CAMERA_FRAME;
        assert!(pacer.due_dt(t1, CAMERA_FRAME).is_some());
        pacer.on_step_drawn(t1, t1 + ms(30), CAMERA_FRAME, false);
        assert_eq!(pacer.wait(t1 + ms(30)), CAMERA_FRAME);
    }

    #[test]
    fn replays_and_resumes_restart_the_playback_clock() {
        assert!(
            restarted(Some((5, false)), Some((0, true))),
            "Space at the end"
        );
        assert!(
            restarted(Some((5, true)), Some((0, true))),
            "r while playing"
        );
        assert!(
            restarted(Some((3, false)), Some((3, true))),
            "Space resumes"
        );
        assert!(!restarted(Some((3, true)), Some((4, true))), "a tick");
        assert!(!restarted(Some((3, true)), Some((3, false))), "a pause");
        assert!(!restarted(Some((0, true)), Some((0, true))));
        assert!(!restarted(None, None));
    }

    #[derive(Default, Clone)]
    struct SpyWriter {
        state: Rc<RefCell<(Vec<Vec<u8>>, usize)>>,
    }

    impl SpyWriter {
        fn writes(&self) -> Vec<Vec<u8>> {
            self.state.borrow().0.clone()
        }

        fn flushes(&self) -> usize {
            self.state.borrow().1
        }
    }

    impl Write for SpyWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.state.borrow_mut().0.push(buf.to_vec());
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.state.borrow_mut().1 += 1;
            Ok(())
        }
    }

    #[test]
    fn frame_sink_batches_begin_draw_end_into_one_write_and_skips_idle_frame() {
        use ratatui::{TerminalOptions, Viewport};
        let spy = SpyWriter::default();
        let sink = FrameSink::new(spy.clone(), true);
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(sink.clone()),
            TerminalOptions {
                viewport: Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 80, 24)),
            },
        )
        .unwrap();
        let mut app = counter();

        // First frame flushes once, wrapped in DECSET 2026 begin/end.
        draw_frame(&mut terminal, &sink, &mut app).unwrap();
        let writes = spy.writes();
        assert_eq!(writes.len(), 1, "expected single write_all per frame");
        assert_eq!(spy.flushes(), 1);
        assert!(writes[0].starts_with(b"\x1b[?2026h"));
        assert!(writes[0].ends_with(b"\x1b[?2026l"));

        // Identical second frame matches empty_draw after cursor is hidden: 0 writes & 0 flushes.
        draw_frame(&mut terminal, &sink, &mut app).unwrap();
        assert_eq!(spy.writes().len(), 1, "idle redraw wrote to terminal");
        assert_eq!(spy.flushes(), 1, "idle redraw flushed terminal");

        // Changing visible state emits exactly one more synchronized write.
        app.status = "changed".to_string();
        draw_frame(&mut terminal, &sink, &mut app).unwrap();
        let writes = spy.writes();
        assert_eq!(writes.len(), 2);
        assert_eq!(spy.flushes(), 2);
        assert!(writes[1].starts_with(b"\x1b[?2026h"));
        assert!(writes[1].ends_with(b"\x1b[?2026l"));
    }

    #[test]
    fn frame_sink_shrinks_after_large_burst_and_keeps_idle_zero_write() {
        let spy = SpyWriter::default();
        let mut sink = FrameSink::new(spy.clone(), true);
        let capacity = |sink: &FrameSink<SpyWriter>| sink.0.borrow().buf.capacity();
        let frame = |sink: &mut FrameSink<SpyWriter>, body: &[u8]| {
            let begin_len = sink.begin_frame();
            sink.write_all(body).unwrap();
            sink.finish_frame(begin_len, true).unwrap();
        };

        // A 2 MiB burst (an uncompressed Kitty frame) goes out whole and its
        // buffer is kept while frames stay that large.
        let burst = vec![b'k'; 2 << 20];
        frame(&mut sink, &burst);
        let writes = spy.writes();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].len(), burst.len() + 16, "BSU + body + ESU");
        assert!(capacity(&sink) >= 2 << 20);
        frame(&mut sink, &burst);
        assert!(capacity(&sink) >= 2 << 20, "shrank under a steady burst");

        // The next small frame still goes out in one write, then the batch
        // buffer returns to 256 KiB.
        frame(&mut sink, b"small diff");
        let writes = spy.writes();
        assert_eq!(writes.len(), 3);
        assert!(writes[2].ends_with(b"small diff\x1b[?2026l"));
        let shrunk = capacity(&sink);
        assert!(
            (256 * 1024..512 * 1024).contains(&shrunk),
            "batch buffer kept {shrunk} bytes"
        );

        // Idle frames still write nothing, and a buffer at its floor stays.
        frame(&mut sink, b"");
        assert_eq!(spy.writes().len(), 3, "idle frame wrote to terminal");
        assert_eq!(spy.flushes(), 3, "idle frame flushed terminal");
        frame(&mut sink, b"small diff");
        assert_eq!(spy.writes().len(), 4);
        assert_eq!(capacity(&sink), shrunk);
    }

    #[test]
    fn frame_sink_discards_failed_batch_and_restores_passthrough() {
        let spy = SpyWriter::default();
        let mut sink = FrameSink::new(spy.clone(), true);
        let begin_len = sink.begin_frame();
        sink.write_all(b"partial-frame").unwrap();
        sink.flush().unwrap();
        assert!(spy.writes().is_empty() && spy.flushes() == 0);

        // Failed draw discards unsent bytes and exits batch mode so subsequent
        // teardown output (e.g. `Show` from `Terminal::drop`) passes straight through.
        sink.finish_frame(begin_len, false).unwrap();
        assert!(spy.writes().is_empty() && spy.flushes() == 0);
        execute!(&mut sink, Show).unwrap();
        assert_eq!(spy.writes().len(), 1);
        assert_eq!(spy.flushes(), 1);
        assert!(spy.writes()[0].ends_with(b"\x1b[?25h"));
    }

    /// Without synchronized updates a frame carries neither `?2026h` nor
    /// `?2026l`, idle frames still write nothing, and a non-truecolor
    /// terminal gets no 24-bit colour.
    #[test]
    fn frame_sink_without_sync_brackets_nothing_and_downgrades_colour() {
        use ratatui::{TerminalOptions, Viewport};
        let spy = SpyWriter::default();
        let sink = FrameSink::new(spy.clone(), false);
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(sink.clone()),
            TerminalOptions {
                viewport: Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 80, 24)),
            },
        )
        .unwrap();
        let mut app = counter();
        app.terminal_env = TerminalEnv {
            truecolor: false,
            sync_update: false,
            ..TerminalEnv::default()
        };
        draw_frame(&mut terminal, &sink, &mut app).unwrap();
        draw_frame(&mut terminal, &sink, &mut app).unwrap();
        let writes = spy.writes();
        assert_eq!(writes.len(), 1, "idle frame wrote to terminal");
        let text = String::from_utf8_lossy(&writes[0]);
        assert!(!text.contains("\x1b[?2026h") && !text.contains("\x1b[?2026l"));
        assert!(
            !text.contains("38;2;") && !text.contains("48;2;"),
            "24-bit colour sent"
        );
        assert!(text.contains("38;5;"), "no 256-colour foreground");

        // A failed draw leaves no unpaired end either.
        let begin_len = sink.begin_frame();
        sink.finish_frame(begin_len, false).unwrap();
        assert_eq!(spy.writes().len(), 1);
    }

    #[test]
    fn unix_mouse_off_undoes_exactly_the_codes_mouse_on_sets() {
        let codes = |s: &str| -> Vec<String> {
            s.split('\x1b')
                .filter(|c| !c.is_empty())
                .map(String::from)
                .collect()
        };
        let on = codes(MOUSE_ON);
        assert_eq!(on, ["[?1000h", "[?1002h", "[?1006h"]);
        let undo: Vec<String> = on.iter().rev().map(|c| c.replace('h', "l")).collect();
        assert_eq!(codes(MOUSE_OFF), undo);
    }

    /// A lesson switch keeps the injected environment, so a layout lesson
    /// on a terminal without truecolor stays Box.
    #[test]
    fn lab_lesson_switch_keeps_the_terminal_env() {
        let lesson = |id| crate::lab::load_lesson(id).unwrap();
        let plain = TerminalEnv {
            truecolor: false,
            allow_auto_gfx: false,
            sync_update: false,
            ..TerminalEnv::default()
        };
        let caps = TerminalCaps::default();
        let mut app =
            App::from_lab_lesson_with_env(lesson(1), caps.clone(), plain, SurfaceArg::Auto)
                .unwrap();
        assert!(lesson(4).lesson.prefers_color_surface);
        app.apply_loaded_lesson(lesson(4));
        assert_eq!(app.terminal_env, plain);
        assert_eq!(app.left.surface.kind(), SurfaceKind::Box);

        let mut colour = App::from_lab_lesson(lesson(1), caps, SurfaceArg::Auto).unwrap();
        colour.apply_loaded_lesson(lesson(4));
        assert_eq!(colour.left.surface.kind(), SurfaceKind::HalfBlock);
    }

    #[test]
    fn handle_events_detail_distinguishes_camera_glide_from_status_drag_and_resize() {
        let mut app = counter();
        app.set_smooth_camera(true);

        // 1. Pure target-camera repeat + release with empty status defers to advance_camera.
        let mut rest = [key(KeyCode::Char('l'), KeyEventKind::Release)].into_iter();
        let out = handle_events_detail(
            &mut app,
            key(KeyCode::Char('l'), KeyEventKind::Repeat),
            || Ok(rest.next()),
        )
        .unwrap();
        assert!(!out.redraw_now && out.any_change);
        assert!(app.camera_animating());

        // 2. Camera key that clears an existing status message redraws immediately.
        app.status = "Labels: All".to_string();
        let out = handle_events_detail(
            &mut app,
            key(KeyCode::Char('l'), KeyEventKind::Press),
            || Ok(None),
        )
        .unwrap();
        assert!(out.redraw_now && app.status.is_empty());

        // 3. Mouse drag snaps display_camera and redraws immediately even while gliding.
        let c = app.canvas();
        let (x, y) = (c.x + c.width / 2, c.y + c.height / 2);
        let mut rest = [mouse(MouseEventKind::Drag(MouseButton::Left), x - 4, y)].into_iter();
        let out = handle_events_detail(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), x, y),
            || Ok(rest.next()),
        )
        .unwrap();
        assert!(out.redraw_now);

        // 4. Resize always redraws immediately.
        let out = handle_events_detail(&mut app, Event::Resize(100, 30), || Ok(None)).unwrap();
        assert!(out.redraw_now);
    }

    #[test]
    fn camera_pacer_bounds_sixel_after_draw_and_ignores_other_draws() {
        let mut pacer = CameraPacer::default();
        let t0 = Instant::now();

        // First Sixel step runs at once with the target interval.
        assert_eq!(pacer.wait(t0), Duration::ZERO);
        assert_eq!(
            pacer.due_dt(t0, SIXEL_CAMERA_FRAME),
            Some(SIXEL_CAMERA_FRAME)
        );
        // Slow 20 ms draw finishes at t0 + 20 ms; next step is due at t0 + 53 ms.
        let done0 = t0 + Duration::from_millis(20);
        pacer.on_step_drawn(t0, done0, SIXEL_CAMERA_FRAME, true);
        // Simulated 15 ms P&R draw at t0 + 35 ms does not call on_step_drawn and
        // must not push back next_due.
        let t_pnr = t0 + Duration::from_millis(35);
        assert_eq!(pacer.wait(t_pnr), Duration::from_millis(18));
        assert_eq!(pacer.due_dt(t_pnr, SIXEL_CAMERA_FRAME), None);

        // At t0 + 53 ms the step is due and receives real wall-clock dt = 53 ms.
        let t1 = t0 + Duration::from_millis(53);
        assert_eq!(pacer.wait(t1), Duration::ZERO);
        assert_eq!(
            pacer.due_dt(t1, SIXEL_CAMERA_FRAME),
            Some(Duration::from_millis(53))
        );

        // Reset + non-Sixel pace from step_start (16 ms cadence regardless of draw duration).
        pacer.reset();
        assert_eq!(pacer.due_dt(t0, CAMERA_FRAME), Some(CAMERA_FRAME));
        pacer.on_step_drawn(t0, t0 + Duration::from_millis(5), CAMERA_FRAME, false);
        assert_eq!(
            pacer.wait(t0 + Duration::from_millis(10)),
            Duration::from_millis(6)
        );
        assert_eq!(
            pacer.due_dt(t0 + Duration::from_millis(16), CAMERA_FRAME),
            Some(Duration::from_millis(16))
        );
    }

    #[test]
    fn camera_frame_interval_checks_only_visible_panes() {
        use crate::render::create_surface;
        use ratatui_image::picker::Picker;
        let caps = TerminalCaps {
            in_tmux: false,
            kitty: true,
            sixel: true,
            picker: Some(Picker::halfblocks()),
        };
        let design = counter().design.unwrap();

        let box_app = App::new(design.clone());
        assert_eq!(camera_frame_interval(&box_app), CAMERA_FRAME);

        let sixel = create_surface(SurfaceKind::Sixel, &caps).unwrap();
        let sixel_app = App::with_surface(design.clone(), caps.clone(), sixel);
        assert_eq!(camera_frame_interval(&sixel_app), SIXEL_CAMERA_FRAME);

        let kitty = create_surface(SurfaceKind::Kitty, &caps).unwrap();
        let kitty_app = App::with_surface(design.clone(), caps.clone(), kitty);
        assert_eq!(camera_frame_interval(&kitty_app), CAMERA_FRAME);

        // A hidden right Sixel surface in non-Split mode does not slow a Box left pane.
        let mut mixed = App::new(design);
        mixed.right.surface = create_surface(SurfaceKind::Sixel, &caps).unwrap();
        assert_eq!(camera_frame_interval(&mixed), CAMERA_FRAME);
    }
}
