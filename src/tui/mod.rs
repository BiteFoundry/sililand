//! Interactive schematic viewer: [`App`] holds all state and input
//! handling so it can be driven headlessly; [`run`] owns the terminal.

mod app;
mod live;
mod view;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind, MouseEventKind,
};
use crossterm::execute;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use ratatui::DefaultTerminal;

pub use app::{App, Focus, Modal, Ruler, Search, SearchHit};
pub use live::{FlowSession, FlowStageEntry, PnrSession, SPEEDS_MS, ViewMode};

use crate::ir::{Design, Diagnostic};
use crate::phys::{CrossProbeMap, FlowConfig, FlowRun, PhysicalLayout};
use crate::render::{
    HalfBlockSurface, RenderSurface, SurfaceArg, SurfaceKind, TerminalCaps, resolve_surface,
};
use crate::verilog::{ParseOptions, parse_verilog};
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
}

impl LoadConfig {
    /// One `.json` path is read as a Yosys netlist; otherwise Verilog goes
    /// through `yosys` with `--yosys` or the built-in parser without.
    pub fn load(&self) -> Result<Design> {
        if let [path] = self.paths.as_slice()
            && !self.yosys
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            return yosys::parse_yosys_json(path, self.top.as_deref());
        }
        let opts = ParseOptions {
            paths: self.paths.clone(),
            include_dirs: self.include_dirs.clone(),
            defines: self.defines.clone(),
            top: self.top.clone(),
        };
        if self.yosys {
            yosys::run_yosys_verilog(&opts)
        } else {
            parse_verilog(&opts)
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
    // Both happen before the alternate screen: the probe reads the terminal's
    // replies from stdin, and a surface error prints as a plain message.
    let caps = TerminalCaps::for_surface(surface);
    let surface = resolve_surface(surface, &caps)?;
    let watcher = watch.then(|| watch_inputs(config)).transpose()?;
    let app = App::with_surface(design, caps, surface);
    let reload = watcher.as_ref().map(|(_, rx)| (config, rx));
    run_app(app, reload)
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
    let caps = TerminalCaps::for_surface(surface);
    let surface = resolve_pnr_surface(surface, &caps)?;
    run_app(App::layout_with_surface(phys, rtl, caps, surface), None)
}

/// Starts the LibreLane / OpenROAD run before taking the terminal, so a
/// missing tool prints as a plain error, then streams its stages into the
/// Layout view, or the Split view beside `rtl`. Quitting stops the run.
pub fn run_flow(config: FlowConfig, rtl: Option<Design>, surface: SurfaceArg) -> Result<()> {
    let run = FlowRun::start(config)?;
    let caps = TerminalCaps::for_surface(surface);
    let surface = resolve_pnr_surface(surface, &caps)?;
    run_app(App::flow_with_surface(run, rtl, caps, surface), None)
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

fn run_app(mut app: App, reload: Option<(&LoadConfig, &WatchEvents)>) -> Result<()> {
    let mut terminal = ratatui::init();
    // ratatui's panic hook restores the screen; mouse capture is ours to undo.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        hook(info);
    }));
    let result = execute!(io::stdout(), EnableMouseCapture)
        .map_err(Into::into)
        .and_then(|()| event_loop(&mut terminal, &mut app, reload));
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

type WatchEvents = Receiver<notify::Result<notify::Event>>;

fn event_loop(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    watch: Option<(&LoadConfig, &WatchEvents)>,
) -> Result<()> {
    terminal.draw(|frame| app.render(frame))?;
    let mut last_tick = Instant::now();
    while !app.quit {
        let mut redraw = false;
        // Without a watch or a tick to wake for, wait for input.
        if !(watch.is_some() || app.needs_tick())
            || event::poll(Duration::from_millis(33).min(app.tick_interval()))?
        {
            redraw = handle_events(app, event::read()?, || {
                Ok(if event::poll(Duration::ZERO)? {
                    Some(event::read()?)
                } else {
                    None
                })
            })?;
        }
        // One save arrives as several events; drain them and reload once.
        if let Some((config, events)) = watch
            && events.try_iter().flatten().filter(is_reload_event).count() > 0
        {
            app.reload(config.load());
            redraw = true;
        }
        // Due ticks run during a stream of input too, such as a mouse drag.
        if app.needs_tick() && last_tick.elapsed() >= app.tick_interval() {
            redraw |= app.tick();
            last_tick = Instant::now();
        }
        if redraw {
            terminal.draw(|frame| app.render(frame))?;
        }
    }
    Ok(())
}

/// Handles `first` and the events queued behind it, which `next` yields, in
/// order; returns whether anything on screen changed. A drag followed by
/// another drag is left to the later one, which pans from the same start, and
/// drags and zooms re-query the layout once, before the next other event or
/// at the end.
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
                if !superseded {
                    moved |= app.apply_mouse(m);
                }
            }
            event => {
                if std::mem::take(&mut moved) {
                    app.requery();
                    changed = true;
                }
                changed |= match event {
                    Event::Key(key) if key.kind == KeyEventKind::Press => app.handle_key(key),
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
        watcher
            .watch(dir, mode)
            .with_context(|| format!("cannot watch {}", dir.display()))?;
    }
    Ok((watcher, rx))
}

/// Whether a watch event should reload: a change to anything but the `.svg`
/// files `e` writes next to the sources and editor swap and backup files
/// (`.swp`, `~`). Opening a file is not a change, and the reload itself
/// opens every input.
pub fn is_reload_event(event: &notify::Event) -> bool {
    !matches!(event.kind, notify::EventKind::Access(_))
        && event.paths.iter().any(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let name = name.to_ascii_lowercase();
            !(name.ends_with(".svg") || name.ends_with(".swp") || name.ends_with('~'))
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
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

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

        let fitted = app.camera;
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
        let (a, b) = (app.camera, one_by_one.camera);
        assert!((a.offset_x - b.offset_x).abs() < 1e-9 && (a.offset_y - b.offset_y).abs() < 1e-9);
        assert!((a.offset_x - fitted.offset_x) * a.zoom > 8.9);
    }
}
