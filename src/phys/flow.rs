//! Background LibreLane / OpenROAD / Synopsys shell runs: the tool runs in its
//! own process group (a process tree on Windows) under a supervisor thread,
//! while a loader thread loads each stage's DEF, GDS or OASIS once the tool has
//! published it, for the TUI to show live.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{
    LefLibrary, PdkPreset, PdkStack, PhysicalLayout, load_def, load_def_with_stack, load_gds,
    load_gds_with_stack, load_lef, load_oasis, load_oasis_with_stack,
};
use crate::verilog::{ParseOptions, collect_files, parse_verilog};

/// How often the run directory is scanned when the watcher reports nothing.
const FALLBACK_SCAN: Duration = Duration::from_secs(2);
/// LibreLane options that pick, reuse or wipe a run folder: sililand picks it
/// (`--run-dir`, or a new tag), so earlier runs stay untouched.
const RUN_OPTIONS: [&str; 4] = ["--run-tag", "--last-run", "--force-run-dir", "--overwrite"];
/// Where LibreLane's own options end and those of the containerized run begin.
const CONTAINER: [&str; 2] = ["--dockerized", "--containerized"];
/// Output lines kept for the TUI.
const LOG_LINES: usize = 40;
/// stderr lines quoted when the tool fails.
const ERROR_LINES: usize = 5;

static RUNS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowTool {
    LibreLane,
    OpenRoad,
    /// Synopsys Fusion Compiler.
    FcShell,
    /// Synopsys IC Compiler II.
    Icc2Shell,
    /// Synopsys Design Compiler.
    DcShell,
}

impl FlowTool {
    /// The executable looked up on `PATH`.
    pub fn exe(self) -> &'static str {
        match self {
            FlowTool::LibreLane => "librelane",
            FlowTool::OpenRoad => "openroad",
            FlowTool::FcShell => "fc_shell",
            FlowTool::Icc2Shell => "icc2_shell",
            FlowTool::DcShell => "dc_shell",
        }
    }

    /// Runs one `.tcl` script that publishes its stages into `SILILAND_RUN_DIR`.
    pub fn is_tcl(self) -> bool {
        self != FlowTool::LibreLane
    }

    /// OpenROAD for one `.tcl` script; LibreLane for a config file or Verilog sources.
    pub fn detect(inputs: &[PathBuf]) -> Result<Self> {
        Ok(FlowInput::classify(inputs)?.tool())
    }
}

/// Flow stages in run order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FlowStage {
    Floorplan,
    Place,
    Cts,
    Route,
    Gds,
}

impl FlowStage {
    pub fn label(self) -> &'static str {
        match self {
            FlowStage::Floorplan => "Floorplan",
            FlowStage::Place => "Place",
            FlowStage::Cts => "CTS",
            FlowStage::Route => "Route",
            FlowStage::Gds => "GDS",
        }
    }
}

/// What `sililand flow` runs and where its results go.
#[derive(Debug, Clone)]
pub struct FlowConfig {
    pub tool: FlowTool,
    /// One `.tcl` script, one LibreLane config, or Verilog files or directories.
    pub inputs: Vec<PathBuf>,
    /// `DESIGN_NAME` for Verilog inputs; the parser's top module when `None`.
    pub top: Option<String>,
    pub include_dirs: Vec<PathBuf>,
    pub defines: Vec<(String, Option<String>)>,
    /// New or empty directory for the run; a fresh one when `None`.
    pub run_dir: Option<PathBuf>,
    /// LEF libraries read once for every stage DEF.
    pub lef: Vec<PathBuf>,
    pub pdk: PdkPreset,
    /// Optional explicit LibreLane `--pdk` name (e.g. `sky130A`, `ihp-sg13g2`).
    pub librelane_pdk: Option<String>,
    /// Extra CLI arguments forwarded to LibreLane or a Synopsys shell (`-- ...`).
    pub extra_args: Vec<String>,
    /// Custom display layer stack (`--layer-map`), shared across initial &
    /// evicted stage reloads when present.
    pub layer_stack: Option<PdkStack>,
    /// `PATH` of the tool process; ours when `None`.
    pub path_env: Option<OsString>,
}

/// One stage output, parsed.
pub struct FlowSnapshot {
    pub stage: FlowStage,
    pub path: PathBuf,
    pub layout: PhysicalLayout,
}

pub enum FlowEvent {
    Stage(FlowSnapshot),
    /// The tool succeeded and its last outputs are loaded.
    Done,
    /// Why the run ended without its results on screen.
    Failed(String),
}

/// The tool's latest output lines, filled by the pipe readers.
#[derive(Debug, Default)]
pub struct FlowLog {
    /// stdout and stderr interleaved, newest last.
    pub lines: VecDeque<String>,
    /// Lines pushed so far; keeps counting once `lines` is full.
    pub log_gen: u64,
    stderr: VecDeque<String>,
}

pub type SharedLog = Arc<Mutex<FlowLog>>;

/// A started run.
pub struct FlowRun {
    pub tool: FlowTool,
    /// Directory the stage outputs appear in.
    pub run_dir: PathBuf,
    pub log: SharedLog,
    /// Each stage as it loads, then `Done` or `Failed` once; handed over one
    /// at a time, so loaded layouts never pile up unreceived.
    pub events: Receiver<FlowEvent>,
    pub handle: FlowHandle,
    /// The LEF the stage DEFs are read with, for reading a stage again.
    pub lef: Option<Arc<LefLibrary>>,
    pub pdk: PdkPreset,
    /// The display layer stack (`--layer-map`), when one was given.
    pub layer_stack: Option<PdkStack>,
}

/// Owns the supervisor; dropping it stops the tool and everything it started
/// at once, even while the loader is still reading a stage.
pub struct FlowHandle {
    cancel: Arc<AtomicBool>,
    supervisor: Option<JoinHandle<()>>,
}

impl FlowHandle {
    /// A handle with no tool behind it, for a run fed by hand.
    #[cfg(test)]
    pub(crate) fn idle() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            supervisor: None,
        }
    }
}

impl Drop for FlowHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(supervisor) = self.supervisor.take() {
            let _ = supervisor.join();
        }
    }
}

/// What a flow runs, from its inputs.
pub enum FlowInput {
    Tcl(PathBuf),
    Config(PathBuf),
    /// Verilog sources, each directory replaced by the sorted `.v`/`.sv`/`.vg`
    /// files under it: the files LibreLane builds and the Split view shows.
    Rtl(Vec<PathBuf>),
}

impl FlowInput {
    /// Only directories are read, so inputs expanded once pass through as
    /// they are.
    pub fn classify(inputs: &[PathBuf]) -> Result<Self> {
        let all = |exts: &[&str]| inputs.iter().all(|p| exts.contains(&extension(p).as_str()));
        let rtl = |p: &PathBuf| p.is_dir() || matches!(extension(p).as_str(), "v" | "sv" | "vg");
        Ok(match inputs {
            [one] if all(&["tcl"]) => FlowInput::Tcl(one.clone()),
            [one] if all(&["json", "yaml", "yml"]) => FlowInput::Config(one.clone()),
            [_, ..] if inputs.iter().all(rtl) => {
                let files = collect_files(inputs)?;
                if files.is_empty() {
                    bail!("no Verilog sources (.v, .sv, .vg) in {}", names(inputs));
                }
                FlowInput::Rtl(files)
            }
            _ => bail!(
                "cannot run {}: flow takes one OpenROAD .tcl script, one LibreLane config (.json, .yaml, .yml) or Verilog sources (.v, .sv, .vg files or directories)",
                names(inputs)
            ),
        })
    }

    /// OpenROAD for a script; LibreLane for a config file or Verilog sources.
    pub fn tool(&self) -> FlowTool {
        match self {
            FlowInput::Tcl(_) => FlowTool::OpenRoad,
            FlowInput::Config(_) | FlowInput::Rtl(_) => FlowTool::LibreLane,
        }
    }
}

impl FlowRun {
    /// Checks the inputs, prepares the run directory and spawns the tool with
    /// both pipes drained on threads; a missing executable fails here, before
    /// any terminal setup.
    pub fn start(config: FlowConfig) -> Result<Self> {
        let input = FlowInput::classify(&config.inputs)?;
        let tool = config.tool;
        if tool.is_tcl() != matches!(input, FlowInput::Tcl(_)) {
            bail!(
                "{} cannot run {}: OpenROAD and the Synopsys shells run one .tcl script, LibreLane a config file or Verilog sources",
                tool.exe(),
                names(&config.inputs)
            );
        }
        check_extra_args(tool, &config.extra_args)?;
        let lef = (!config.lef.is_empty())
            .then(|| load_lef(&config.lef))
            .transpose()?;
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let tag = format!(
            "sililand-{secs}-{}-{}",
            std::process::id(),
            RUNS.fetch_add(1, Ordering::Relaxed)
        );
        let temp = std::env::temp_dir().join(format!("sililand-flow-{tag}"));
        let fresh_dir = || empty_dir(config.run_dir.as_deref().unwrap_or(&temp));

        let rtl = matches!(input, FlowInput::Rtl(_));
        let mut cmd = Command::new(tool.exe());
        let mut generated = None;
        // The run folder and the input, last on the command line, and the
        // folders the run reads and writes.
        let mut tail: Vec<OsString> = Vec::new();
        let mut mounts = Vec::new();
        let run_dir = match input {
            FlowInput::Tcl(script) => {
                let script = absolute(&script)?;
                let dir = fresh_dir()?;
                cmd.env("SILILAND_RUN_DIR", strip_verbatim(&dir));
                let flag = if tool == FlowTool::OpenRoad {
                    "-exit"
                } else {
                    "-f"
                };
                tail.extend([flag.into(), strip_verbatim(&script).into()]);
                dir
            }
            FlowInput::Config(file) => {
                let file = absolute(&file)?;
                let parent = file.parent().expect("an absolute file has a parent");
                let dir = match &config.run_dir {
                    Some(dir) => {
                        let dir = empty_dir(dir)?;
                        tail.extend(["--force-run-dir".into(), strip_verbatim(&dir).into()]);
                        mounts.push(dir.clone());
                        dir
                    }
                    None => {
                        tail.extend(["--run-tag".into(), tag.clone().into()]);
                        parent.join("runs").join(&tag)
                    }
                };
                mounts.push(parent.to_path_buf());
                tail.push(strip_verbatim(&file).into());
                dir
            }
            FlowInput::Rtl(files) => {
                let files = files
                    .iter()
                    .map(|f| absolute(f))
                    .collect::<Result<Vec<_>>>()?;
                mounts.extend(
                    files
                        .iter()
                        .filter_map(|f| f.parent())
                        .map(Path::to_path_buf),
                );
                mounts.extend(config.include_dirs.iter().filter_map(|d| absolute(d).ok()));
                let json = rtl_config(&config, files)?;
                let dir = fresh_dir()?;
                let file = dir.join("sililand_config.json");
                fs::write(&file, json).with_context(|| format!("writing {}", file.display()))?;
                tail.extend([
                    "--run-tag".into(),
                    tag.clone().into(),
                    strip_verbatim(&file).into(),
                ]);
                mounts.push(dir.clone());
                generated = Some(file);
                dir.join("runs").join(&tag)
            }
        };
        match tool {
            FlowTool::LibreLane => cmd.args(librelane_args(&config, &mounts, tail)),
            // OpenROAD's extra arguments are refused above, so it gets the tail alone.
            _ => cmd.args(&config.extra_args).args(tail),
        };
        let docker = tool == FlowTool::LibreLane
            && config
                .extra_args
                .iter()
                .any(|a| CONTAINER.contains(&a.as_str()));

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(path) = &config.path_env {
            cmd.env("PATH", path);
        }
        // Its own process group, so stopping the run reaches every tool it starts.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                // An explicit --run-dir stays empty for the next attempt.
                if let Some(file) = generated {
                    let _ = fs::remove_file(file);
                }
                if err.kind() == ErrorKind::NotFound {
                    bail!(missing_tool(tool, rtl));
                }
                return Err(err).with_context(|| format!("cannot run {}", tool.exe()));
            }
        };

        let log = SharedLog::default();
        let readers = [
            drain(
                child.stdout.take().expect("stdout is piped"),
                log.clone(),
                false,
            ),
            drain(
                child.stderr.take().expect("stderr is piped"),
                log.clone(),
                true,
            ),
        ];
        // Handing stages over one at a time keeps loaded layouts from piling up.
        let (tx, events) = mpsc::sync_channel(0);
        let (wake_tx, wake) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let lef = lef.map(Arc::new);
        let scanner = Scanner::new(
            tool,
            run_dir.clone(),
            lef.clone(),
            config.pdk,
            config.layer_stack.clone(),
        );
        {
            let (cancel, log, wake_tx) = (cancel.clone(), log.clone(), wake_tx.clone());
            thread::spawn(move || load(scanner, wake_tx, &wake, &tx, &log, &cancel));
        }
        let supervisor = {
            let cancel = cancel.clone();
            thread::spawn(move || {
                let status = supervise(child, readers, &cancel, tool.exe(), docker);
                let _ = wake_tx.send(Wake::Exit(status));
            })
        };
        Ok(Self {
            tool,
            run_dir,
            log,
            events,
            handle: FlowHandle {
                cancel,
                supervisor: Some(supervisor),
            },
            lef,
            pdk: config.pdk,
            layer_stack: config.layer_stack,
        })
    }
}

/// `extra_args` go to LibreLane, never with the options that choose its run
/// folder, or as they are to a Synopsys shell; OpenROAD takes none. Checked
/// before anything is created or started.
fn check_extra_args(tool: FlowTool, args: &[String]) -> Result<()> {
    if tool == FlowTool::OpenRoad && !args.is_empty() {
        bail!(
            "extra arguments ({}) go to LibreLane only; openroad runs the .tcl script as it is",
            args.join(" ")
        );
    }
    let run_option = |a: &&String| RUN_OPTIONS.iter().any(|o| a.split('=').next() == Some(*o));
    if tool == FlowTool::LibreLane
        && let Some(arg) = args.iter().find(run_option)
    {
        bail!(
            "{arg} is not passed on to librelane: sililand picks the run folder (--run-dir, or a new tag), so earlier runs stay untouched"
        );
    }
    Ok(())
}

/// LibreLane's command line: `extra_args` around the PDK and `tail` (the run
/// folder and the config). A containerized run reads only `--docker-*`
/// options before `--dockerized`, so no terminal (stdin is not one) and the
/// folders of this run, mounted at the same paths, go there; LibreLane mounts
/// the home and working folders itself.
fn librelane_args(config: &FlowConfig, mounts: &[PathBuf], tail: Vec<OsString>) -> Vec<OsString> {
    let extra = &config.extra_args;
    let (host, inner) = match extra.iter().position(|a| CONTAINER.contains(&a.as_str())) {
        Some(i) => extra.split_at(i + 1),
        None => extra.split_at(0),
    };
    let mut args: Vec<OsString> = Vec::new();
    if let Some((flag, before)) = host.split_last() {
        args.extend(before.iter().map(OsString::from));
        args.push("--docker-no-tty".into());
        let mut dirs: Vec<PathBuf> = mounts.iter().map(|d| strip_verbatim(d)).collect();
        dirs.sort();
        dirs.dedup();
        let own = [std::env::home_dir(), std::env::current_dir().ok()];
        for dir in dirs
            .into_iter()
            .filter(|d| own.iter().flatten().all(|o| o != d))
        {
            args.extend(["--docker-mount".into(), dir.into_os_string()]);
        }
        args.push(flag.into());
    }
    let named = inner
        .iter()
        .any(|a| a == "-p" || a == "--pdk" || a.starts_with("--pdk="));
    if let (Some(pdk), false) = (&config.librelane_pdk, named) {
        args.extend(["--pdk".into(), pdk.into()]);
    }
    args.extend(inner.iter().map(OsString::from));
    args.extend(tail);
    args
}

/// What wakes the loader.
enum Wake {
    /// The watcher saw a file the scanner reads, or a folder on its way.
    Files,
    /// The tool exited (or was stopped) with this status.
    Exit(io::Result<ExitStatus>),
}

/// How often [`supervise`] looks at the tool and its pipes: a cancel is
/// answered within this, without waking the supervisor 100 times a second.
const SUPERVISE_POLL: Duration = Duration::from_millis(50);

/// Watches the tool: stops it at once on cancel, otherwise returns its exit
/// status once the pipe readers have its last lines (or after a second).
fn supervise(
    mut child: Child,
    readers: [JoinHandle<()>; 2],
    cancel: &AtomicBool,
    exe: &str,
    docker: bool,
) -> io::Result<ExitStatus> {
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            stop(&mut child, &readers, exe, docker);
            return Err(ErrorKind::Interrupted.into());
        }
        match child.try_wait() {
            Ok(None) => thread::sleep(SUPERVISE_POLL),
            Ok(Some(status)) => break Ok(status),
            Err(err) => break Err(err),
        }
    };
    let until = Instant::now() + Duration::from_secs(1);
    while !readers.iter().all(JoinHandle::is_finished)
        && Instant::now() < until
        && !cancel.load(Ordering::Relaxed)
    {
        thread::sleep(SUPERVISE_POLL);
    }
    status
}

/// Owns the scanner: scans when the watcher reports a file it reads (or
/// every `FALLBACK_SCAN`, should the watcher miss one or fail), and once the
/// tool has exited, a last time before sending how the run ended, so the
/// last stage always comes before the one `Done` or `Failed`.
fn load(
    mut scanner: Scanner,
    wake_tx: Sender<Wake>,
    wake: &Receiver<Wake>,
    tx: &SyncSender<FlowEvent>,
    log: &SharedLog,
    cancel: &AtomicBool,
) {
    let mut watch = Watch::new(scanner.tool, &scanner.dir, wake_tx);
    let status = loop {
        watch.narrow();
        if !scanner.scan(tx, cancel) {
            return;
        }
        let first = match wake.recv_timeout(FALLBACK_SCAN) {
            Err(RecvTimeoutError::Disconnected) => return,
            first => first.ok(),
        };
        // One scan for a burst of changes.
        let exit = first
            .into_iter()
            .chain(wake.try_iter())
            .find_map(|w| match w {
                Wake::Exit(status) => Some(status),
                Wake::Files => None,
            });
        if let Some(status) = exit {
            break status;
        }
    };
    if scanner.scan(tx, cancel) && !cancel.load(Ordering::Relaxed) {
        let _ = tx.send(scanner.outcome(status, log));
    }
}

/// The watch on the run folder, or until it exists on the nearest folder
/// above it that does.
struct Watch {
    watcher: Option<RecommendedWatcher>,
    dir: PathBuf,
    /// For the run folder itself: LibreLane writes into step folders.
    mode: RecursiveMode,
    watched: Option<PathBuf>,
}

impl Watch {
    fn new(tool: FlowTool, dir: &Path, wake: Sender<Wake>) -> Self {
        let run = dir.to_path_buf();
        // The files the scanner reads and the folders on the way to the run
        // folder; not its own reads, `.tmp` files or logs.
        let read = move |p: &Path| match tool {
            FlowTool::LibreLane => p.ends_with("state_out.json"),
            _ => matches!(
                inner_extension(p).as_str(),
                "def" | "gds" | "gds2" | "gdsii" | "oas" | "oasis"
            ),
        };
        let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            if let Ok(event) = event
                && !event.kind.is_access()
                && event.paths.iter().any(|p| read(p) || run.starts_with(p))
            {
                let _ = wake.send(Wake::Files);
            }
        });
        let mode = match tool {
            FlowTool::LibreLane => RecursiveMode::Recursive,
            _ => RecursiveMode::NonRecursive,
        };
        Self {
            watcher: watcher.ok(),
            dir: dir.to_path_buf(),
            mode,
            watched: None,
        }
    }

    /// Moves the watch down to the nearest existing folder on the way to the
    /// run folder; the scan that follows reads what is already there.
    fn narrow(&mut self) {
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        let Some(dir) = self.dir.ancestors().find(|d| d.is_dir()) else {
            return;
        };
        if self.watched.as_deref() == Some(dir) {
            return;
        }
        let mode = if dir == self.dir {
            self.mode
        } else {
            RecursiveMode::NonRecursive
        };
        if watcher.watch(dir, mode).is_ok()
            && let Some(old) = self.watched.replace(dir.to_path_buf())
        {
            let _ = watcher.unwatch(&old);
        }
    }
}

/// Stops the tool and what it started, then reaps it. Only this thread reaps
/// `child`, so while it runs unreaped its id is still the tool's.
fn stop(child: &mut Child, readers: &[JoinHandle<()>], exe: &str, docker: bool) {
    if matches!(child.try_wait(), Ok(None)) {
        kill_tree(child, readers, exe, docker);
    }
    let _ = child.wait();
}

/// Signals the tool's process group (it leads it: `process_group(0)`): TERM,
/// or for a containerized run INT, which Docker passes on to the container,
/// and TERM halfway through its 3 s; then KILL to whatever is left as soon as
/// the tool's output closes or the time is up. The leader stays unreaped in
/// between, so the group id cannot pass to another process before the KILL.
#[cfg(unix)]
fn kill_tree(child: &mut Child, readers: &[JoinHandle<()>], _exe: &str, docker: bool) {
    let (signals, grace): (&[&str], _) = if docker {
        (&["INT", "TERM"], Duration::from_millis(1500))
    } else {
        (&["TERM"], Duration::from_millis(500))
    };
    // The pipe readers end once nothing holds the tool's output open.
    let closed = || readers.iter().all(JoinHandle::is_finished);
    for signal in signals {
        signal_group(child, signal);
        let until = Instant::now() + grace;
        while !closed() && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
        if closed() {
            break;
        }
    }
    if !signal_group(child, "KILL") {
        let _ = child.kill();
    }
}

/// `kill -SIG -PGID`, from the first `kill` found; whether one ran and succeeded.
#[cfg(unix)]
fn signal_group(child: &Child, signal: &str) -> bool {
    let args = [format!("-{signal}"), format!("-{}", child.id())];
    for kill in ["/bin/kill", "/usr/bin/kill", "kill"] {
        let status = Command::new(kill)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match status {
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            status => return status.is_ok_and(|s| s.success()),
        }
    }
    false
}

/// `taskkill /T /F` on the tool's process tree; when that fails, the tool
/// alone, with word that what it started may still run.
#[cfg(windows)]
fn kill_tree(child: &mut Child, _readers: &[JoinHandle<()>], exe: &str, _docker: bool) {
    let status = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let why = match status {
        Ok(status) if status.success() => return,
        Ok(status) => status.to_string(),
        Err(err) => err.to_string(),
    };
    let _ = child.kill();
    eprintln!(
        "taskkill could not stop the processes of {exe} ({why}); {exe} itself was stopped, but programs it started may still run"
    );
}

/// Copies a pipe into the shared log line by line until the tool closes it,
/// so a full pipe never stalls the tool however slowly the TUI draws.
fn drain(pipe: impl Read + Send + 'static, log: SharedLog, stderr: bool) -> JoinHandle<()> {
    thread::spawn(move || {
        for line in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            if let Ok(mut log) = log.lock() {
                if stderr {
                    push(&mut log.stderr, line.clone(), ERROR_LINES);
                }
                push(&mut log.lines, line, LOG_LINES);
                log.log_gen += 1;
            }
        }
    })
}

fn push(lines: &mut VecDeque<String>, line: String, cap: usize) {
    if lines.len() == cap {
        lines.pop_front();
    }
    lines.push_back(line);
}

/// One stage output, a DEF, an OASIS or a GDS, read with the run's LEF and
/// display layers; the same for the first read and a later one.
pub fn load_stage(
    path: &Path,
    lef: Option<&LefLibrary>,
    pdk: PdkPreset,
    stack: Option<&PdkStack>,
) -> Result<PhysicalLayout> {
    let ext = inner_extension(path);
    if ext == "def" {
        match stack {
            Some(stack) => load_def_with_stack(path, lef, stack),
            None => load_def(path, lef, pdk),
        }
    } else if matches!(ext.as_str(), "oas" | "oasis") {
        match stack {
            Some(stack) => load_oasis_with_stack(path, None, stack),
            None => load_oasis(path, None, pdk),
        }
    } else {
        match stack {
            Some(stack) => load_gds_with_stack(path, None, stack),
            None => load_gds(path, None, pdk),
        }
    }
}

/// Finds the stage outputs the tool has published and loads new ones.
struct Scanner {
    tool: FlowTool,
    dir: PathBuf,
    lef: Option<Arc<LefLibrary>>,
    pdk: PdkPreset,
    stack: Option<PdkStack>,
    /// Output last loaded per stage, with its modification time and length.
    loaded: BTreeMap<FlowStage, (PathBuf, SystemTime, u64)>,
    /// Why a stage's newest output did not load, with the file's path,
    /// modification time and length; it is read again once they change.
    broken: BTreeMap<FlowStage, (PathBuf, SystemTime, u64, String)>,
    /// Parsed LibreLane `state_out.json` files by path, with their
    /// modification time and length.
    states: HashMap<PathBuf, (SystemTime, u64, StepState)>,
}

impl Scanner {
    fn new(
        tool: FlowTool,
        dir: PathBuf,
        lef: Option<Arc<LefLibrary>>,
        pdk: PdkPreset,
        stack: Option<PdkStack>,
    ) -> Self {
        Self {
            tool,
            dir,
            lef,
            pdk,
            stack,
            loaded: BTreeMap::new(),
            broken: BTreeMap::new(),
            states: HashMap::new(),
        }
    }

    /// Loads the outputs that changed since the last scan and sends each;
    /// `false` once the run is stopped or nobody receives.
    fn scan(&mut self, tx: &SyncSender<FlowEvent>, cancel: &AtomicBool) -> bool {
        let outputs = match self.tool {
            FlowTool::LibreLane => librelane_outputs(&self.dir, &mut self.states),
            _ => tcl_outputs(&self.dir),
        };
        for (stage, path) in outputs {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            let len = meta.len();
            let key = (path, modified, len);
            if self.loaded.get(&stage) == Some(&key) {
                continue;
            }
            let (path, ..) = &key;
            if self
                .broken
                .get(&stage)
                .is_some_and(|(p, m, l, _)| p == path && *m == modified && *l == len)
            {
                continue;
            }
            let loaded = load_stage(path, self.lef.as_deref(), self.pdk, self.stack.as_ref());
            // A stopped run shows nothing more, however long the read took.
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            match loaded {
                Ok(layout) => {
                    self.broken.remove(&stage);
                    let path = path.clone();
                    self.loaded.insert(stage, key);
                    let stage = FlowEvent::Stage(FlowSnapshot {
                        stage,
                        path,
                        layout,
                    });
                    if tx.send(stage).is_err() {
                        return false;
                    }
                }
                // Read again once its path, time or length changes: the tool
                // may still be writing it (a DEF without `END DESIGN`, say).
                Err(err) => {
                    let msg = format!("{} did not load: {err:#}", path.display());
                    self.broken
                        .insert(stage, (path.clone(), modified, len, msg));
                }
            }
        }
        true
    }

    /// How the run ended, its tool having exited with `status`: `Done`, or
    /// why its results are not all on screen.
    fn outcome(&self, status: io::Result<ExitStatus>, log: &SharedLog) -> FlowEvent {
        let exe = self.tool.exe();
        match status {
            Ok(status) if status.success() => {}
            Ok(status) => {
                let tail = log
                    .lock()
                    .map(|l| Vec::from(l.stderr.clone()).join(" | "))
                    .unwrap_or_default();
                let sep = if tail.is_empty() { "" } else { ": " };
                return FlowEvent::Failed(format!("{exe} failed ({status}){sep}{tail}"));
            }
            Err(err) => return FlowEvent::Failed(format!("cannot wait for {exe}: {err}")),
        }
        let dir = self.dir.display();
        if let Some((.., err)) = self.broken.values().next() {
            FlowEvent::Failed(format!("{exe} finished, but {err}"))
        } else if self.loaded.is_empty() {
            let expected = match self.tool {
                FlowTool::LibreLane => {
                    format!(
                        "numbered step folders whose state_out.json names a DEF or GDS in {dir}"
                    )
                }
                _ => format!(
                    "floorplan.def, place.def, cts.def, route.def or a .gds/.oas in {dir} ($SILILAND_RUN_DIR), each written to a .tmp name and renamed when complete"
                ),
            };
            FlowEvent::Failed(format!(
                "{exe} finished without a stage output; expected {expected}"
            ))
        } else {
            FlowEvent::Done
        }
    }
}

/// The newest DEF/GDS per stage of a LibreLane run: numbered step folders in
/// order, each read once its `state_out.json` is complete JSON. A step whose
/// output is the one it inherited from an earlier step adds nothing.
fn librelane_outputs(
    dir: &Path,
    states: &mut HashMap<PathBuf, (SystemTime, u64, StepState)>,
) -> Vec<(FlowStage, PathBuf)> {
    let mut steps: Vec<(u32, String, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let (n, step) = name.split_once('-')?;
            Some((n.parse().ok()?, step.to_string(), e.path()))
        })
        .collect();
    steps.sort();
    let mut found = BTreeMap::new();
    let (mut prev_def, mut prev_gds) = (None, None);
    for (_, step, path) in steps {
        let Some(state) = step_state(path.join("state_out.json"), states) else {
            continue;
        };
        // Relative to the step folder; one file under two spellings compares
        // equal once it exists.
        let view = |p: &Option<String>| {
            p.as_ref().map(|p| {
                let p = path.join(p);
                fs::canonicalize(&p).unwrap_or(p)
            })
        };
        // A step that names no DEF (or GDS) keeps the one before it.
        if let Some(def) = view(&state.def) {
            if let Some(stage) = step_stage(&step)
                && prev_def.as_ref() != Some(&def)
            {
                found.insert(stage, def.clone());
            }
            prev_def = Some(def);
        }
        if let Some(gds) = view(&state.gds) {
            if prev_gds.as_ref() != Some(&gds) {
                found.insert(FlowStage::Gds, gds.clone());
            }
            prev_gds = Some(gds);
        }
    }
    found.into_iter().collect()
}

/// The views of a LibreLane step's `state_out.json` that hold a layout.
#[derive(Debug, Clone, Deserialize)]
struct StepState {
    def: Option<String>,
    gds: Option<String>,
}

/// `file` parsed, or from `states` while its modification time and length
/// are unchanged; `None` while it is missing or not yet complete JSON.
fn step_state(
    file: PathBuf,
    states: &mut HashMap<PathBuf, (SystemTime, u64, StepState)>,
) -> Option<StepState> {
    let meta = fs::metadata(&file).ok()?;
    let (modified, len) = (meta.modified().ok()?, meta.len());
    if let Some((m, l, state)) = states.get(&file)
        && (*m, *l) == (modified, len)
    {
        return Some(state.clone());
    }
    let state: StepState = serde_json::from_str(&fs::read_to_string(&file).ok()?).ok()?;
    states.insert(file, (modified, len, state.clone()));
    Some(state)
}

/// LibreLane step ids such as `openroad-globalplacement`, by the step name
/// after the tool. The named steps come first; matching the end of the rest
/// keeps `odb-addroutingobstructions` (before placement) out.
fn step_stage(step: &str) -> Option<FlowStage> {
    let name = step.split_once('-').map_or(step, |(_, name)| name);
    Some(match name {
        "floorplan" | "ioplacement" | "generatepdn" => FlowStage::Floorplan,
        "globalplacementskipio" => FlowStage::Place,
        "cts" | "resizertimingpostcts" => FlowStage::Cts,
        "fillinsertion" => FlowStage::Route,
        s if s.ends_with("placement") => FlowStage::Place,
        s if s.ends_with("routing") => FlowStage::Route,
        _ => return None,
    })
}

/// The files a Tcl script (OpenROAD or a Synopsys shell) publishes into
/// `SILILAND_RUN_DIR` by renaming them into place, each optionally under one
/// `.gz`; `*.tmp` files are still being written. The newest GDS or OASIS is
/// the last stage, and of a plain and a `.gz` stage file the newer.
///
/// Uses a single `read_dir` scan and, when a later stage is observed, checks
/// earlier empty DEF slots once so an in-order publisher's earlier stages are
/// never missed behind a newly renamed later stage.
fn tcl_outputs(dir: &Path) -> Vec<(FlowStage, PathBuf)> {
    const DEFS: [(FlowStage, &str); 4] = [
        (FlowStage::Floorplan, "floorplan.def"),
        (FlowStage::Place, "place.def"),
        (FlowStage::Cts, "cts.def"),
        (FlowStage::Route, "route.def"),
    ];
    let mut defs: [Option<PathBuf>; 4] = [None, None, None, None];
    let mut newest_gds: Option<(Option<SystemTime>, PathBuf)> = None;
    let mtime = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    // The newer file of a stage; on a tie, the plain one.
    let newer = |slot: &mut Option<PathBuf>, path: PathBuf| {
        let key = |p: &Path| (mtime(p), !crate::io::is_gz(p));
        if slot.as_deref().is_none_or(|old| key(&path) > key(old)) {
            *slot = Some(path);
        }
    };

    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if let Some(name) = crate::io::strip_gz(&path)
            .file_name()
            .and_then(|n| n.to_str())
            && let Some(slot) = DEFS.iter().position(|(_, expected)| *expected == name)
        {
            newer(&mut defs[slot], path);
            continue;
        }
        if matches!(
            inner_extension(&path).as_str(),
            "gds" | "gds2" | "gdsii" | "oas" | "oasis"
        ) {
            let mtime = mtime(&path);
            if newest_gds.as_ref().is_none_or(|(best, _)| mtime >= *best) {
                newest_gds = Some((mtime, path));
            }
        }
    }

    let highest = if newest_gds.is_some() {
        Some(4)
    } else {
        defs.iter().rposition(Option::is_some)
    };
    if let Some(hi) = highest {
        for slot in 0..hi.min(DEFS.len()) {
            if defs[slot].is_none() {
                let name = DEFS[slot].1;
                for candidate in [dir.join(name), dir.join(format!("{name}.gz"))] {
                    if candidate.is_file() {
                        newer(&mut defs[slot], candidate);
                    }
                }
            }
        }
    }

    let mut found = Vec::with_capacity(5);
    for (slot, (stage, _)) in DEFS.iter().enumerate() {
        if let Some(path) = defs[slot].take() {
            found.push((*stage, path));
        }
    }
    if let Some((_, path)) = newest_gds {
        found.push((FlowStage::Gds, path));
    }
    found
}

/// LibreLane config for Verilog inputs, with the sources, include dirs and
/// defines the Split view parses.
fn rtl_config(config: &FlowConfig, files: Vec<PathBuf>) -> Result<String> {
    let top = match &config.top {
        Some(top) => top.clone(),
        None => {
            let design = parse_verilog(&ParseOptions {
                paths: files.clone(),
                include_dirs: config.include_dirs.clone(),
                defines: config.defines.clone(),
                top: None,
            })?;
            let top = design
                .primary_top()
                .context("the Verilog sources define no module")?;
            design.module(top).name.to_string()
        }
    };
    let mut cfg = Map::new();
    cfg.insert("DESIGN_NAME".into(), top.into());
    let files: Vec<PathBuf> = files.iter().map(|f| strip_verbatim(f)).collect();
    cfg.insert("VERILOG_FILES".into(), serde_json::to_value(files)?);
    if !config.include_dirs.is_empty() {
        let dirs = config
            .include_dirs
            .iter()
            .map(|d| absolute(d).map(|d| strip_verbatim(&d)))
            .collect::<Result<Vec<_>>>()?;
        cfg.insert("VERILOG_INCLUDE_DIRS".into(), serde_json::to_value(dirs)?);
    }
    if !config.defines.is_empty() {
        let defines: Vec<String> = config
            .defines
            .iter()
            .map(|(name, value)| match value {
                Some(value) => format!("{name}={value}"),
                None => name.clone(),
            })
            .collect();
        cfg.insert("VERILOG_DEFINES".into(), defines.into());
    }
    Ok(serde_json::to_string_pretty(&Value::Object(cfg))?)
}

/// `dir`, created when missing. One holding anything is refused, so earlier
/// runs and configs in it stay untouched.
fn empty_dir(dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir)
        .with_context(|| format!("cannot create run directory {}", dir.display()))?;
    if fs::read_dir(dir)?.next().is_some() {
        bail!(
            "run directory {} is not empty; give a new or empty --run-dir so the files in it stay untouched",
            dir.display()
        );
    }
    Ok(fs::canonicalize(dir)?)
}

fn absolute(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path).with_context(|| format!("cannot open {}", path.display()))
}

/// `path` as handed to the tool: `canonicalize` gives Windows paths a `\\?\`
/// prefix that tools may not take, so `\\?\C:\..` becomes `C:\..` and
/// `\\?\UNC\srv\share\..` becomes `\\srv\share\..`. Other prefixes, and names
/// that a plain path would change (a trailing space or dot), keep it. The
/// files sililand opens itself keep their original path.
#[cfg(windows)]
fn strip_verbatim(path: &Path) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return path.to_path_buf();
    };
    // UTF-16 units of the prefix dropped: `\\?\`, or `?\UNC\` after `\\`.
    let (keep, cut) = match prefix.kind() {
        Prefix::VerbatimDisk(_) => (0, 4),
        Prefix::VerbatimUNC(..) => (2, 6),
        _ => return path.to_path_buf(),
    };
    let changes = |c: Component| {
        let name = c.as_os_str().encode_wide().last();
        matches!(c, Component::Normal(_)) && matches!(name, Some(0x20 | 0x2e))
    };
    if parts.any(changes) {
        return path.to_path_buf();
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    let plain = [&wide[..keep], &wide[keep + cut..]].concat();
    PathBuf::from(OsString::from_wide(&plain))
}

#[cfg(not(windows))]
fn strip_verbatim(path: &Path) -> PathBuf {
    path.to_path_buf()
}

fn missing_tool(tool: FlowTool, rtl: bool) -> String {
    let install = match tool {
        FlowTool::LibreLane => "install LibreLane (https://librelane.readthedocs.io)",
        FlowTool::OpenRoad => "install OpenROAD (https://openroad.readthedocs.io)",
        FlowTool::FcShell => "install Synopsys Fusion Compiler",
        FlowTool::Icc2Shell => "install Synopsys IC Compiler II",
        FlowTool::DcShell => "install Synopsys Design Compiler",
    };
    let pnr = if rtl {
        "; or run `sililand pnr <FILES>` to place and route the Verilog with the built-in engine"
    } else {
        ""
    };
    format!(
        "`{}` was not found on PATH; {install} and put it on PATH{pnr}",
        tool.exe()
    )
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// [`extension`] under one `.gz`, for stage outputs sililand reads itself;
/// inputs handed to the tools keep [`extension`].
fn inner_extension(path: &Path) -> String {
    crate::io::effective_extension(path)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

fn names(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_gen_counts_lines_past_the_ring_buffer() {
        let log = SharedLog::default();
        let text: String = (0..LOG_LINES + 5).map(|i| format!("line {i}\n")).collect();
        drain(std::io::Cursor::new(text), log.clone(), false)
            .join()
            .unwrap();
        let log = log.lock().unwrap();
        assert_eq!(log.lines.len(), LOG_LINES);
        assert_eq!(log.log_gen, (LOG_LINES + 5) as u64);
    }

    #[test]
    fn scanner_skips_an_unchanged_broken_output_until_it_changes() {
        let dir = std::env::temp_dir().join(format!("sililand_scanner_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("place.def");
        // A one-component DEF placed with orientation `orient`, written with `modified`.
        let put = |orient: &str, modified: SystemTime| {
            let def = format!(
                "COMPONENTS 1 ;\n- u1 INV + PLACED ( 0 0 ) {orient} ;\nEND COMPONENTS\nEND DESIGN\n"
            );
            fs::write(&file, def).unwrap();
            let f = fs::OpenOptions::new().write(true).open(&file).unwrap();
            f.set_modified(modified).unwrap();
        };
        let mut scanner = Scanner::new(
            FlowTool::OpenRoad,
            dir.clone(),
            None,
            PdkPreset::Sky130,
            None,
        );
        let (tx, rx) = mpsc::sync_channel(4);
        let go = AtomicBool::new(false);
        let error = |s: &Scanner| s.broken[&FlowStage::Place].3.clone();
        let t0 = UNIX_EPOCH + Duration::from_secs(1_000_000);

        put("XX", t0);
        scanner.scan(&tx, &go);
        assert!(error(&scanner).contains("`XX`"), "{}", error(&scanner));
        // Same length and time: not read again, so the first error stays.
        put("YY", t0);
        scanner.scan(&tx, &go);
        assert!(error(&scanner).contains("`XX`"), "{}", error(&scanner));
        // A new length is read again.
        put("YYY", t0);
        scanner.scan(&tx, &go);
        assert!(error(&scanner).contains("`YYY`"), "{}", error(&scanner));
        assert!(rx.try_recv().is_err());
        // So is a new time, at the same length; the load clears the error.
        put("N  ", t0 + Duration::from_secs(1));
        scanner.scan(&tx, &go);
        assert!(scanner.broken.is_empty());
        assert!(matches!(rx.try_recv(), Ok(FlowEvent::Stage(s)) if s.stage == FlowStage::Place));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A new, empty directory for one test.
    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sililand_flow_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn set_modified(file: &Path, modified: SystemTime) {
        let f = fs::OpenOptions::new().write(true).open(file).unwrap();
        f.set_modified(modified).unwrap();
    }

    #[test]
    fn scanner_reloads_an_output_rewritten_at_the_same_time_with_a_new_length() {
        let dir = temp("same_time");
        let file = dir.join("place.def");
        let t0 = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let put = |n: usize| {
            let comps: String = (0..n)
                .map(|i| format!("- u{i} INV + PLACED ( {} 0 ) N ;\n", i * 10))
                .collect();
            fs::write(
                &file,
                format!("COMPONENTS {n} ;\n{comps}END COMPONENTS\nEND DESIGN\n"),
            )
            .unwrap();
            set_modified(&file, t0);
        };
        let mut scanner = Scanner::new(
            FlowTool::OpenRoad,
            dir.clone(),
            None,
            PdkPreset::Sky130,
            None,
        );
        let (tx, rx) = mpsc::sync_channel(4);
        let mut loaded = || {
            scanner.scan(&tx, &AtomicBool::new(false));
            rx.try_iter()
                .map(|e| match e {
                    FlowEvent::Stage(s) => s.layout.components.len(),
                    _ => unreachable!("only stages while running"),
                })
                .collect::<Vec<_>>()
        };
        put(1);
        assert_eq!(loaded(), [1]);
        assert!(loaded().is_empty(), "unchanged");
        put(2);
        assert_eq!(loaded(), [2], "same time, new length");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tcl_outputs_skip_a_newer_gds_directory() {
        let dir = temp("gds_dir");
        let gds = dir.join("chip.gds");
        fs::write(&gds, "").unwrap();
        set_modified(&gds, UNIX_EPOCH + Duration::from_secs(1_000_000));
        fs::create_dir(dir.join("later.gds")).unwrap();
        assert_eq!(tcl_outputs(&dir), [(FlowStage::Gds, gds)]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tcl_outputs_take_a_gdsii_in_any_case() {
        let dir = temp("gdsii");
        let gds = dir.join("chip.GDSII");
        fs::write(&gds, "").unwrap();
        assert_eq!(tcl_outputs(&dir), [(FlowStage::Gds, gds)]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tcl_outputs_take_the_newest_oasis_beside_the_defs_and_skip_tmp_files() {
        let dir = temp("oasis");
        let put = |name: &str, secs: u64| {
            let file = dir.join(name);
            fs::write(&file, "").unwrap();
            set_modified(&file, UNIX_EPOCH + Duration::from_secs(secs));
            file
        };
        let place = put("place.def", 1_000_000);
        put("route.tmp", 1_000_010);
        put("chip.gds", 1_000_001);
        let oas = put("alu_top.oas", 1_000_002);
        put("alu_top.tmp", 1_000_010);
        assert_eq!(
            tcl_outputs(&dir),
            [(FlowStage::Place, place.clone()), (FlowStage::Gds, oas)]
        );
        // `.OASIS` counts in any case, and the newest layout wins.
        let upper = put("final.OASIS", 1_000_003);
        assert_eq!(
            tcl_outputs(&dir),
            [(FlowStage::Place, place), (FlowStage::Gds, upper)]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tcl_outputs_peel_one_gz_layer_and_take_the_newer_twin() {
        use std::io::Write;
        let dir = temp("gz");
        let put = |name: &str, secs: u64| {
            let file = dir.join(name);
            fs::write(&file, "").unwrap();
            set_modified(&file, UNIX_EPOCH + Duration::from_secs(1_000_000 + secs));
            file
        };
        put("floorplan.def", 1);
        let floorplan = put("floorplan.def.gz", 2);
        let place = put("place.def", 3);
        put("place.def.GZ", 2);
        put("cts.def.gz.gz", 9);
        put("route.def.gz.tmp", 9);
        put("chip.gds", 4);
        let gds = put("chip.gds.gz", 5);
        assert_eq!(
            tcl_outputs(&dir),
            [
                (FlowStage::Floorplan, floorplan),
                (FlowStage::Place, place),
                (FlowStage::Gds, gds)
            ]
        );
        let def = dir.join("stage.def.gz");
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(
            b"COMPONENTS 1 ;\n- u0 INV + PLACED ( 0 0 ) N ;\nEND COMPONENTS\nEND DESIGN\n",
        )
        .unwrap();
        fs::write(&def, gz.finish().unwrap()).unwrap();
        let layout = load_stage(&def, None, PdkPreset::Sky130, None).unwrap();
        assert_eq!(layout.components.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn step_stage_takes_the_named_librelane_steps_before_the_suffixes() {
        use FlowStage::*;
        for (step, stage) in [
            ("openroad-floorplan", Some(Floorplan)),
            ("openroad-ioplacement", Some(Floorplan)),
            ("openroad-generatepdn", Some(Floorplan)),
            ("openroad-globalplacementskipio", Some(Place)),
            ("odb-customioplacement", Some(Place)),
            ("openroad-globalplacement", Some(Place)),
            ("openroad-detailedplacement", Some(Place)),
            ("openroad-cts", Some(Cts)),
            ("openroad-resizertimingpostcts", Some(Cts)),
            ("openroad-globalrouting", Some(Route)),
            ("openroad-detailedrouting", Some(Route)),
            ("openroad-fillinsertion", Some(Route)),
            ("odb-addroutingobstructions", None),
            ("odb-setpowerconnections", None),
            ("klayout-streamout", None),
        ] {
            assert_eq!(step_stage(step), stage, "{step}");
        }
    }

    #[test]
    fn librelane_outputs_resolve_each_view_and_keep_the_one_a_step_leaves_out() {
        let dir = temp("librelane");
        let step = |name: &str, def: Option<&str>, gds: Option<&str>| {
            let state = serde_json::json!({ "def": def, "gds": gds, "metrics": {} });
            fs::create_dir_all(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("state_out.json"), state.to_string()).unwrap();
        };
        let canon = |p: PathBuf| fs::canonicalize(p).unwrap();
        let fp = dir.join("13-openroad-floorplan/fp.def");
        let chip = dir.join("chip.gds");
        // A relative DEF; a step without one; the same file spelled another way.
        step("13-openroad-floorplan", Some("fp.def"), None);
        fs::write(&fp, "").unwrap();
        step("14-odb-setpowerconnections", None, None);
        step(
            "15-openroad-globalplacementskipio",
            Some("../13-openroad-floorplan/./fp.def"),
            None,
        );
        // A new DEF from a step of no stage is inherited, not new, at CTS.
        step("16-odb-somethingnew", Some("new.def"), None);
        fs::write(dir.join("16-odb-somethingnew/new.def"), "").unwrap();
        step(
            "30-openroad-cts",
            Some("../16-odb-somethingnew/new.def"),
            None,
        );
        // An absolute GDS, a step that names only the DEF, the GDS again.
        let chip_json = chip.to_str().unwrap().to_string();
        fs::write(&chip, "").unwrap();
        step("54-klayout-streamout", None, Some(&chip_json));
        step("55-odb-check", Some("../16-odb-somethingnew/new.def"), None);
        step("56-magic-streamout", None, Some(&chip_json));
        let mut states = HashMap::new();
        assert_eq!(
            librelane_outputs(&dir, &mut states),
            [
                (FlowStage::Floorplan, canon(fp.clone())),
                (FlowStage::Gds, canon(chip.clone())),
            ]
        );

        // A DEF named before it exists, then once it does: no stale lookup.
        let late = dir.join("43-openroad-detailedrouting/late.def");
        step("43-openroad-detailedrouting", Some("late.def"), None);
        let route = |states: &mut _| librelane_outputs(&dir, states)[1].1.clone();
        assert_eq!(route(&mut states), late);
        fs::write(&late, "").unwrap();
        assert_eq!(route(&mut states), canon(late.clone()));

        // A state rewritten at the same time with a new length is read again.
        let state = dir.join("13-openroad-floorplan/state_out.json");
        let modified = fs::metadata(&state).unwrap().modified().unwrap();
        fs::write(dir.join("13-openroad-floorplan/fp2.def"), "").unwrap();
        step("13-openroad-floorplan", Some("fp2.def"), None);
        set_modified(&state, modified);
        assert_eq!(
            librelane_outputs(&dir, &mut states)[0],
            (
                FlowStage::Floorplan,
                canon(dir.join("13-openroad-floorplan/fp2.def"))
            )
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn strip_verbatim_unwraps_drive_and_unc_paths_only() {
        use std::ffi::OsStr;
        let s = |p: &str| strip_verbatim(Path::new(p)).into_os_string();
        for (verbatim, plain) in [
            (r"\\?\C:\", r"C:\"),
            (r"\\?\C:\Users\a b\설계\top.v", r"C:\Users\a b\설계\top.v"),
            (r"\\?\UNC\srv\share\", r"\\srv\share\"),
            (
                r"\\?\UNC\srv\share\run dir\x.tcl",
                r"\\srv\share\run dir\x.tcl",
            ),
        ] {
            assert_eq!(s(verbatim), OsStr::new(plain), "{verbatim}");
        }
        for kept in [
            r"\\?\C:\dir\name.",
            r"\\?\C:\dir \x",
            r"\\.\COM1",
            r"\\?\Volume{0}\x",
            r"C:\plain",
            r"\\srv\share\x",
        ] {
            assert_eq!(s(kept), OsStr::new(kept), "{kept}");
        }
        let here = fs::canonicalize(".").unwrap();
        let plain = strip_verbatim(&here);
        assert!(!plain.to_string_lossy().starts_with(r"\\?\"), "{plain:?}");
        assert_eq!(fs::canonicalize(&plain).unwrap(), here);
    }

    #[test]
    fn load_stage_reads_oas_and_oasis_with_the_oasis_loader_for_either_stack() {
        let dir = temp("load_oasis");
        let toml = "[[layers]]\nname = \"m1\"\ngds = [68, 20]\nz = 10\ncolor = [1, 2, 3]\n";
        let stack = PdkStack::from_toml(toml, PdkPreset::Generic).unwrap();
        for name in ["chip.oas", "chip.OASIS"] {
            let file = dir.join(name);
            fs::write(&file, "not a layout").unwrap();
            for stack in [None, Some(&stack)] {
                let err = load_stage(&file, None, PdkPreset::Sky130, stack).unwrap_err();
                assert!(format!("{err:#}").contains("OASIS"), "{name}: {err:#}");
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn load_stage_applies_custom_layer_stack_to_def_and_gds() {
        let toml = r#"
[[layers]]
name = "custom_m1"
gds = [68, 20]
z = 10
color = [11, 22, 33]
aliases = ["met1", "metal1"]
"#;
        let stack = PdkStack::from_toml(toml, PdkPreset::Generic).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout");
        let def = load_stage(
            &root.join("alu_sky130.def"),
            None,
            PdkPreset::Sky130,
            Some(&stack),
        )
        .unwrap();
        let gds = load_stage(
            &root.join("sample_chip.gds"),
            None,
            PdkPreset::Sky130,
            Some(&stack),
        )
        .unwrap();
        for layout in [&def, &gds] {
            let layer = layout
                .layers
                .iter()
                .find(|l| l.name == "custom_m1")
                .expect("custom layer present");
            assert_eq!((layer.color.r, layer.color.g, layer.color.b), (11, 22, 33));
        }
    }
}
