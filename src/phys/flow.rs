//! Background LibreLane / OpenROAD runs: the tool runs in its own process
//! group (a process tree on Windows) while one supervisor thread loads each
//! stage's DEF or GDS once the tool has published it, for the TUI to show live.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{LefLibrary, PdkPreset, PdkStack, PhysicalLayout, load_def, load_gds, load_lef};
use crate::verilog::{ParseOptions, parse_verilog};

/// How often the run directory is scanned for new stage outputs.
const SCAN_INTERVAL: Duration = Duration::from_millis(250);
/// Output lines kept for the TUI.
const LOG_LINES: usize = 40;
/// stderr lines quoted when the tool fails.
const ERROR_LINES: usize = 5;

static RUNS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowTool {
    LibreLane,
    OpenRoad,
}

impl FlowTool {
    /// The executable looked up on `PATH`.
    pub fn exe(self) -> &'static str {
        match self {
            FlowTool::LibreLane => "librelane",
            FlowTool::OpenRoad => "openroad",
        }
    }

    /// OpenROAD for one `.tcl` script; LibreLane for a config file or Verilog sources.
    pub fn detect(inputs: &[PathBuf]) -> Result<Self> {
        Ok(match Input::classify(inputs)? {
            Input::Tcl(_) => FlowTool::OpenRoad,
            Input::Config(_) | Input::Rtl(_) => FlowTool::LibreLane,
        })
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
    /// One `.tcl` script, one LibreLane config, or Verilog sources.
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
    /// Extra CLI arguments forwarded to LibreLane (`-- ...`).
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
    pub events: Receiver<FlowEvent>,
    pub handle: FlowHandle,
}

/// Owns the supervisor; dropping it stops the tool and everything it started.
pub struct FlowHandle {
    cancel: Arc<AtomicBool>,
    supervisor: Option<JoinHandle<()>>,
}

impl Drop for FlowHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(supervisor) = self.supervisor.take() {
            let _ = supervisor.join();
        }
    }
}

enum Input {
    Tcl(PathBuf),
    Config(PathBuf),
    Rtl(Vec<PathBuf>),
}

impl Input {
    fn classify(inputs: &[PathBuf]) -> Result<Self> {
        let all = |exts: &[&str]| inputs.iter().all(|p| exts.contains(&extension(p).as_str()));
        Ok(match inputs {
            [one] if all(&["tcl"]) => Input::Tcl(one.clone()),
            [one] if all(&["json", "yaml", "yml"]) => Input::Config(one.clone()),
            [_, ..] if all(&["v", "sv"]) => Input::Rtl(inputs.to_vec()),
            _ => bail!(
                "cannot run {}: flow takes one OpenROAD .tcl script, one LibreLane config (.json, .yaml, .yml) or Verilog sources (.v, .sv)",
                names(inputs)
            ),
        })
    }
}

impl FlowRun {
    /// Checks the inputs, prepares the run directory and spawns the tool with
    /// both pipes drained on threads; a missing executable fails here, before
    /// any terminal setup.
    pub fn start(config: FlowConfig) -> Result<Self> {
        let input = Input::classify(&config.inputs)?;
        let tool = config.tool;
        if matches!(
            (tool, &input),
            (FlowTool::OpenRoad, Input::Config(_) | Input::Rtl(_))
                | (FlowTool::LibreLane, Input::Tcl(_))
        ) {
            bail!(
                "{} cannot run {}: OpenROAD runs one .tcl script, LibreLane a config file or Verilog sources",
                tool.exe(),
                names(&config.inputs)
            );
        }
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

        let rtl = matches!(input, Input::Rtl(_));
        let mut cmd = Command::new(tool.exe());
        let mut generated = None;
        let run_dir = match input {
            Input::Tcl(script) => {
                let script = absolute(&script)?;
                let dir = fresh_dir()?;
                cmd.arg("-exit")
                    .arg(strip_verbatim(&script))
                    .env("SILILAND_RUN_DIR", strip_verbatim(&dir));
                dir
            }
            Input::Config(file) => {
                let file = absolute(&file)?;
                let dir = match &config.run_dir {
                    Some(dir) => {
                        let dir = empty_dir(dir)?;
                        cmd.arg("--force-run-dir").arg(strip_verbatim(&dir));
                        dir
                    }
                    None => {
                        cmd.args(["--run-tag", &tag]);
                        file.parent()
                            .expect("an absolute file has a parent")
                            .join("runs")
                            .join(&tag)
                    }
                };
                cmd.arg(strip_verbatim(&file));
                dir
            }
            Input::Rtl(files) => {
                let files = files
                    .iter()
                    .map(|f| absolute(f))
                    .collect::<Result<Vec<_>>>()?;
                let json = rtl_config(&config, files)?;
                let dir = fresh_dir()?;
                let file = dir.join("sililand_config.json");
                fs::write(&file, json).with_context(|| format!("writing {}", file.display()))?;
                cmd.args(["--run-tag", &tag]).arg(strip_verbatim(&file));
                generated = Some(file);
                dir.join("runs").join(&tag)
            }
        };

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
        let (tx, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let scanner = Scanner {
            tool,
            dir: run_dir.clone(),
            lef,
            pdk: config.pdk,
            loaded: BTreeMap::new(),
            broken: BTreeMap::new(),
            states: HashMap::new(),
        };
        let supervisor = {
            let (cancel, log) = (cancel.clone(), log.clone());
            thread::spawn(move || supervise(child, readers, scanner, &tx, &log, &cancel))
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
        })
    }
}

/// Scans while the tool runs and stops it on cancel; after it exits, scans
/// once more and sends every last stage before `Done` or `Failed`.
fn supervise(
    mut child: Child,
    readers: [JoinHandle<()>; 2],
    mut scanner: Scanner,
    tx: &Sender<FlowEvent>,
    log: &SharedLog,
    cancel: &AtomicBool,
) {
    let status = 'run: loop {
        scanner.scan(tx);
        let next = Instant::now() + SCAN_INTERVAL;
        while Instant::now() < next {
            if cancel.load(Ordering::Relaxed) {
                return stop(&mut child, &readers, scanner.tool.exe());
            }
            match child.try_wait() {
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Ok(Some(status)) => break 'run Ok(status),
                Err(err) => break 'run Err(err),
            }
        }
    };
    scanner.scan(tx);
    // The readers may still hold the tool's last lines.
    let until = Instant::now() + Duration::from_secs(1);
    while !readers.iter().all(JoinHandle::is_finished) && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
    }
    let exe = scanner.tool.exe();
    let event = match status {
        Ok(status) if status.success() => scanner.outcome(),
        Ok(status) => {
            let tail = log
                .lock()
                .map(|l| Vec::from(l.stderr.clone()).join(" | "))
                .unwrap_or_default();
            let sep = if tail.is_empty() { "" } else { ": " };
            FlowEvent::Failed(format!("{exe} failed ({status}){sep}{tail}"))
        }
        Err(err) => FlowEvent::Failed(format!("cannot wait for {exe}: {err}")),
    };
    let _ = tx.send(event);
}

/// Stops the tool and what it started, then reaps it. Only this thread reaps
/// `child`, so while it runs unreaped its id is still the tool's.
fn stop(child: &mut Child, readers: &[JoinHandle<()>], exe: &str) {
    if matches!(child.try_wait(), Ok(None)) {
        kill_tree(child, readers, exe);
    }
    let _ = child.wait();
}

/// TERM to the tool's process group (it leads it: `process_group(0)`), then
/// KILL to whatever ignored it. The leader stays unreaped in between, so the
/// group id cannot pass to another process before the KILL.
#[cfg(unix)]
fn kill_tree(child: &mut Child, readers: &[JoinHandle<()>], _exe: &str) {
    signal_group(child, "TERM");
    // The pipe readers end once nothing holds the tool's output open.
    let until = Instant::now() + Duration::from_millis(500);
    while !readers.iter().all(JoinHandle::is_finished) && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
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
fn kill_tree(child: &mut Child, _readers: &[JoinHandle<()>], exe: &str) {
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

/// Finds the stage outputs the tool has published and loads new ones.
struct Scanner {
    tool: FlowTool,
    dir: PathBuf,
    lef: Option<LefLibrary>,
    pdk: PdkPreset,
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
    fn scan(&mut self, tx: &Sender<FlowEvent>) {
        let outputs = match self.tool {
            FlowTool::LibreLane => librelane_outputs(&self.dir, &mut self.states),
            FlowTool::OpenRoad => openroad_outputs(&self.dir),
        };
        for (stage, path) in outputs {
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
            let loaded = if extension(path) == "def" {
                load_def(path, self.lef.as_ref(), self.pdk)
            } else {
                load_gds(path, None, self.pdk)
            };
            match loaded {
                Ok(layout) => {
                    self.broken.remove(&stage);
                    let path = path.clone();
                    self.loaded.insert(stage, key);
                    let _ = tx.send(FlowEvent::Stage(FlowSnapshot {
                        stage,
                        path,
                        layout,
                    }));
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
    }

    /// `Done`, or why a successful run left a stage broken or nothing at all.
    fn outcome(&self) -> FlowEvent {
        let exe = self.tool.exe();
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
                FlowTool::OpenRoad => format!(
                    "floorplan.def, place.def, cts.def, route.def or a .gds in {dir} ($SILILAND_RUN_DIR), each written to a .tmp name and renamed when complete"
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

/// The files an OpenROAD script publishes into `SILILAND_RUN_DIR` by renaming
/// them into place; `*.tmp` files are still being written.
fn openroad_outputs(dir: &Path) -> Vec<(FlowStage, PathBuf)> {
    let mut found: Vec<(FlowStage, PathBuf)> = [
        (FlowStage::Floorplan, "floorplan.def"),
        (FlowStage::Place, "place.def"),
        (FlowStage::Cts, "cts.def"),
        (FlowStage::Route, "route.def"),
    ]
    .into_iter()
    .map(|(stage, name)| (stage, dir.join(name)))
    .filter(|(_, path)| path.is_file())
    .collect();
    let gds = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| matches!(extension(p).as_str(), "gds" | "gds2") && p.is_file())
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
    found.extend(gds.map(|p| (FlowStage::Gds, p)));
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
        let mut scanner = Scanner {
            tool: FlowTool::OpenRoad,
            dir: dir.clone(),
            lef: None,
            pdk: PdkPreset::Sky130,
            loaded: BTreeMap::new(),
            broken: BTreeMap::new(),
            states: HashMap::new(),
        };
        let (tx, rx) = mpsc::channel();
        let error = |s: &Scanner| s.broken[&FlowStage::Place].3.clone();
        let t0 = UNIX_EPOCH + Duration::from_secs(1_000_000);

        put("XX", t0);
        scanner.scan(&tx);
        assert!(error(&scanner).contains("`XX`"), "{}", error(&scanner));
        // Same length and time: not read again, so the first error stays.
        put("YY", t0);
        scanner.scan(&tx);
        assert!(error(&scanner).contains("`XX`"), "{}", error(&scanner));
        // A new length is read again.
        put("YYY", t0);
        scanner.scan(&tx);
        assert!(error(&scanner).contains("`YYY`"), "{}", error(&scanner));
        assert!(rx.try_recv().is_err());
        // So is a new time, at the same length; the load clears the error.
        put("N  ", t0 + Duration::from_secs(1));
        scanner.scan(&tx);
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
        let mut scanner = Scanner {
            tool: FlowTool::OpenRoad,
            dir: dir.clone(),
            lef: None,
            pdk: PdkPreset::Sky130,
            loaded: BTreeMap::new(),
            broken: BTreeMap::new(),
            states: HashMap::new(),
        };
        let (tx, rx) = mpsc::channel();
        let mut loaded = || {
            scanner.scan(&tx);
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
    fn openroad_outputs_skip_a_newer_gds_directory() {
        let dir = temp("gds_dir");
        let gds = dir.join("chip.gds");
        fs::write(&gds, "").unwrap();
        set_modified(&gds, UNIX_EPOCH + Duration::from_secs(1_000_000));
        fs::create_dir(dir.join("later.gds")).unwrap();
        assert_eq!(openroad_outputs(&dir), [(FlowStage::Gds, gds)]);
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
}
