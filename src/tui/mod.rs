//! Interactive schematic viewer: [`App`] holds all state and input
//! handling so it can be driven headlessly; [`run`] owns the terminal.

mod app;
mod view;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use anyhow::{Context, Result};
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use ratatui::DefaultTerminal;

pub use app::{App, Focus, Modal, Search, SearchHit};

use crate::ir::{Design, Diagnostic};
use crate::render::{SurfaceArg, TerminalCaps, resolve_surface};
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

fn parse_define(s: &str) -> Result<(String, Option<String>), String> {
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
    let caps = TerminalCaps::probe();
    let surface = resolve_surface(surface, &caps)?;
    let watcher = watch.then(|| watch_inputs(config)).transpose()?;

    let mut terminal = ratatui::init();
    // ratatui's panic hook restores the screen; mouse capture is ours to undo.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        hook(info);
    }));
    let mut app = App::with_surface(design, caps, surface);
    let reload = watcher.as_ref().map(|(_, rx)| (config, rx));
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
    while !app.quit {
        if let Some((config, events)) = watch
            && !event::poll(Duration::from_millis(100))?
        {
            // One save arrives as several events; drain them and reload once.
            if events.try_iter().flatten().filter(is_reload_event).count() > 0 {
                app.reload(config.load());
                terminal.draw(|frame| app.render(frame))?;
            }
            continue;
        }
        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => app.handle_key(key),
            Event::Mouse(mouse) => app.handle_mouse(mouse),
            _ => {}
        }
        terminal.draw(|frame| app.render(frame))?;
    }
    Ok(())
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
/// files `e` writes next to the sources. Opening a file is not a change, and
/// the reload itself opens every input.
pub fn is_reload_event(event: &notify::Event) -> bool {
    !matches!(event.kind, notify::EventKind::Access(_))
        && event
            .paths
            .iter()
            .any(|p| !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")))
}

/// `file:line: message` for a parse diagnostic.
pub fn describe(d: &Diagnostic) -> String {
    match d.line {
        Some(line) => format!("{}:{line}: {}", d.file.display(), d.message),
        None => format!("{}: {}", d.file.display(), d.message),
    }
}
