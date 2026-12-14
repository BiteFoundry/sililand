//! Interactive schematic viewer: [`App`] holds all state and input
//! handling so it can be driven headlessly; [`run`] owns the terminal.

mod app;
mod flow_session;
mod input;
mod inspector;
mod modals;
mod pnr_session;
mod ruler;
mod search;
mod sta_state;
mod view;
mod waveform;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, MouseEventKind};
use crossterm::execute;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use ratatui::DefaultTerminal;

pub use app::{App, CompareState, DieViewMode, Focus, LayoutState, PaneState, ViewMode};
pub use flow_session::{FlowSession, FlowStageEntry};
pub use modals::Modal;
pub use pnr_session::{PnrSession, SPEEDS_MS};
pub use ruler::Ruler;
pub use search::{Search, SearchHit};
pub use sta_state::StaState;
pub use waveform::{VCD_PLAY_MS, VcdState, col_to_time, time_to_col};

use crate::ir::{Design, Diagnostic, ModuleId};
use crate::lab::LoadedLesson;
use crate::phys::{CrossProbeMap, DrcReport, FlowConfig, FlowRun, PhysicalLayout, SpefSummary};
use crate::render::{
    HalfBlockSurface, RenderSurface, SurfaceArg, SurfaceKind, TerminalCaps, resolve_surface,
};
use crate::sta::StaBundle;
use crate::vcd::VcdData;
use crate::verilog::{ParseOptions, parse_verilog_with_lib};
use crate::yosys;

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
}

impl LoadConfig {
    /// One `.json` path is read as a Yosys netlist; otherwise Verilog goes
    /// through `yosys` with `--yosys` or the built-in parser without. With
    /// `--lib`, cells the Liberty files describe become standard cells.
    pub fn load(&self) -> Result<Design> {
        let lib = if self.lib.is_empty() {
            None
        } else {
            Some(crate::liberty::load_liberty(&self.lib).map(Arc::new)?)
        };
        let with_lib = |mut design: Design| {
            if let Some(lib) = &lib {
                design.apply_cell_library(Arc::clone(lib));
            }
            design
        };
        if let [path] = self.paths.as_slice()
            && !self.yosys
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            return yosys::parse_yosys_json(path, self.top.as_deref()).map(with_lib);
        }
        let opts = ParseOptions {
            paths: self.paths.clone(),
            include_dirs: self.include_dirs.clone(),
            defines: self.defines.clone(),
            top: self.top.clone(),
        };
        if self.yosys {
            yosys::run_yosys_verilog(&opts).map(with_lib)
        } else {
            parse_verilog_with_lib(&opts, lib)
        }
    }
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
    // Both happen before the alternate screen: the probe reads the terminal's
    // replies from stdin, and a surface error prints as a plain message.
    let caps = TerminalCaps::for_surface(surface);
    let surface = resolve_surface(surface, &caps)?;
    let watcher = watch.then(|| watch_inputs(config)).transpose()?;
    let mut app = App::with_surface(design, caps, surface);
    app.apply_options(opts);
    let reloads = watcher.map(|(watcher, events)| {
        let config = config.clone();
        (watcher, spawn_loader(events, move || config.load()))
    });
    run_app(app, reloads.as_ref().map(|(_, designs)| designs))
}

/// Opens the live P&R view of the top module with `seed`; `animate` plays
/// it from the first frame.
pub fn run_pnr(design: Design, surface: SurfaceArg, seed: u64, animate: bool) -> Result<()> {
    let caps = TerminalCaps::for_surface(surface);
    let surface = resolve_pnr_surface(surface, &caps)?;
    let mut app = App::with_surface(design, caps, surface);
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
    let caps = TerminalCaps::for_surface(surface);
    let surface = resolve_pnr_surface(surface, &caps)?;
    let mut app = App::layout_with_surface(phys, rtl, caps, surface);
    app.apply_options(opts);
    run_app(app, None)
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
    let caps = TerminalCaps::for_surface(surface);
    let surface = resolve_pnr_surface(surface, &caps)?;
    let mut app = App::flow_with_surface(run, rtl, caps, surface);
    app.apply_options(opts);
    run_app(app, None)
}

/// The surface for `pnr --surface`: as [`resolve_surface`], except that
/// `Auto` falls back to HalfBlock instead of Box so cells and metal layers
/// show in colour.
pub fn resolve_pnr_surface(arg: SurfaceArg, caps: &TerminalCaps) -> Result<Box<dyn RenderSurface>> {
    let surface = resolve_surface(arg, caps)?;
    Ok(
        if arg == SurfaceArg::Auto && surface.kind() == SurfaceKind::Box {
            Box::<HalfBlockSurface>::default()
        } else {
            surface
        },
    )
}

/// The surface of a lab lesson: physical layouts take [`resolve_pnr_surface`]'s
/// colour fallback, schematics [`resolve_surface`]'s.
pub fn resolve_lab_surface(
    arg: SurfaceArg,
    prefers_color: bool,
    caps: &TerminalCaps,
) -> Result<Box<dyn RenderSurface>> {
    if prefers_color {
        resolve_pnr_surface(arg, caps)
    } else {
        resolve_surface(arg, caps)
    }
}

/// Opens a built-in lab lesson, with the lesson picker over it when `open_picker`.
pub fn run_lab(loaded: LoadedLesson, surface: SurfaceArg, open_picker: bool) -> Result<()> {
    let caps = TerminalCaps::for_surface(surface);
    let mut app = App::from_lab_lesson(loaded, caps, surface)?;
    if open_picker {
        app.open_lab_picker();
    }
    run_app(app, None)
}

fn run_app(mut app: App, reloads: Option<&Receiver<Result<Design>>>) -> Result<()> {
    app.set_smooth_camera(true);
    let mut terminal = ratatui::init();
    // ratatui's panic hook restores the screen; mouse capture is ours to undo.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        hook(info);
    }));
    let result = execute!(io::stdout(), EnableMouseCapture)
        .map_err(Into::into)
        .and_then(|()| event_loop(&mut terminal, &mut app, reloads));
    let _ = execute!(io::stdout(), DisableMouseCapture);
    app.left.surface.clear_graphics();
    app.right.surface.clear_graphics();
    ratatui::restore();
    result
}

type WatchEvents = Receiver<notify::Result<notify::Event>>;

/// Time between the steps of a gliding camera.
const CAMERA_FRAME: Duration = Duration::from_millis(16);

fn event_loop(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    reloads: Option<&Receiver<Result<Design>>>,
) -> Result<()> {
    terminal.draw(|frame| app.render(frame))?;
    // P&R/Flow and VCD playback keep their own clocks, so neither paces the other.
    let mut last_tick = Instant::now();
    let mut last_vcd_tick = Instant::now();
    let vcd_interval = Duration::from_millis(VCD_PLAY_MS);
    let work_cap = Duration::from_millis(33);
    // When a gliding camera last stepped; `None` while none glides.
    let mut last_anim: Option<Instant> = None;
    while !app.quit {
        let mut redraw = false;
        // Wake for the next camera step or tick, or now and then for a
        // reloaded design; with none, wait for input.
        let anim_wait = app.camera_animating().then(|| {
            last_anim.map_or(Duration::ZERO, |t| CAMERA_FRAME.saturating_sub(t.elapsed()))
        });
        let pnr_wait = app.needs_pnr_flow_tick().then(|| {
            let due = app
                .pnr_flow_tick_interval()
                .saturating_sub(last_tick.elapsed());
            due.min(work_cap)
        });
        let vcd_wait = app.vcd_playing().then(|| {
            vcd_interval
                .saturating_sub(last_vcd_tick.elapsed())
                .min(work_cap)
        });
        let reload_wait = reloads.map(|_| Duration::from_millis(200));
        let wait = [anim_wait, pnr_wait, vcd_wait, reload_wait]
            .into_iter()
            .flatten()
            .min();
        // Input queued past the wake time waits for the next pass.
        let deadline = wait.map(|w| Instant::now() + w);
        let (before_pnr, before_vcd) = (playback(app), vcd_playback(app));
        if wait.map_or(Ok(true), event::poll)? {
            redraw = handle_events(app, event::read()?, || {
                let due = deadline.is_some_and(|d| Instant::now() >= d);
                Ok(if !due && event::poll(Duration::ZERO)? {
                    Some(event::read()?)
                } else {
                    None
                })
            })?;
        }
        // A new glide steps at once, a running one once its frame is due,
        // by the time that passed.
        if app.camera_animating() {
            let now = Instant::now();
            let dt = match last_anim {
                None => Some(CAMERA_FRAME),
                Some(t) => Some(now - t).filter(|&dt| dt >= CAMERA_FRAME),
            };
            if let Some(dt) = dt {
                redraw |= app.advance_camera(dt);
                last_anim = Some(now);
            }
        }
        if let Some(result) = reloads.and_then(|rx| rx.try_iter().last()) {
            app.reload(result);
            redraw = true;
        }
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
            // A lesson switch on a graphics surface draws every cell again,
            // so an image origin equal to the last frame's is still sent.
            if app.take_terminal_clear() {
                terminal.clear()?;
            }
            terminal.draw(|frame| app.render(frame))?;
        }
        if restarted_pnr {
            last_tick = Instant::now();
        }
        if restarted_vcd {
            last_vcd_tick = Instant::now();
        }
        if !app.camera_animating() {
            last_anim = None;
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

/// Loads the design again after its inputs change, off the UI thread. Saves
/// less than [`RELOAD_SETTLE`] apart load once, and a save during a load
/// drops that load's result for a fresh one.
fn spawn_loader(
    events: WatchEvents,
    mut load: impl FnMut() -> Result<Design> + Send + 'static,
) -> Receiver<Result<Design>> {
    let (tx, rx) = mpsc::channel();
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
            if tx.send(result).is_err() {
                return;
            }
        }
    });
    rx
}

/// Quiet time after the last save before the design loads again.
const RELOAD_SETTLE: Duration = Duration::from_millis(100);

/// Handles `first` and the events queued behind it, which `next` yields, in
/// order; returns whether anything on screen changed. A drag followed by
/// another drag is left to the later one, which pans from the same start, and
/// drags, zooms and camera keys re-query the layout once, before the next
/// other event or at the end.
fn handle_events(
    app: &mut App,
    first: Event,
    mut next: impl FnMut() -> io::Result<Option<Event>>,
) -> io::Result<bool> {
    use MouseEventKind::{Drag, ScrollDown, ScrollUp};
    let (mut changed, mut moved) = (false, false);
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
                    moved |= app.apply_mouse(m);
                }
            }
            Event::Key(key) if app.moves_camera(&key) => moved |= app.apply_key(key),
            event => {
                if std::mem::take(&mut moved) {
                    app.requery();
                    changed = true;
                }
                changed |= match event {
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
    Ok(changed || moved)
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
/// files `e` writes next to the sources, notes (`.md`), and editor swap,
/// backup and temporary files. Either name of a rename counts, so a file
/// saved by renaming a temporary one over it reloads. Opening a file is not a
/// change, and the reload itself opens every input.
pub fn is_reload_event(event: &notify::Event) -> bool {
    !matches!(event.kind, notify::EventKind::Access(_))
        && event.paths.iter().any(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let name = name.to_ascii_lowercase();
            let scratch = [".svg", ".md", ".swp", ".swx", ".tmp", "~"]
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
}
