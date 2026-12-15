//! Phase 5 flow runner end to end: `sililand flow` checks its inputs before
//! the TUI, and fake `openroad` / `librelane` tools on a private PATH (`sh`
//! scripts on Unix, small compiled `.exe`s on Windows) stream their stages
//! into headless Layout and Split views.

use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc;
#[cfg(unix)]
use std::sync::mpsc::RecvTimeoutError;
#[cfg(unix)]
use std::thread;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
#[cfg(unix)]
use sililand::ir::{Design, DesignRef};
use sililand::phys::{FlowConfig, FlowEvent, FlowRun, FlowStage, FlowTool, PdkPreset};
use sililand::render::{HalfBlockSurface, TerminalCaps};
#[cfg(unix)]
use sililand::scene::{Aabb, Camera};
use sililand::tui::{App, Focus, ViewMode};
#[cfg(unix)]
use sililand::verilog::{ParseOptions, parse_verilog};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(rel: &str) -> PathBuf {
    root().join("fixtures").join(rel)
}

/// A new, empty directory for one test.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_flow_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes the executable `sh` script `bin/name`.
#[cfg(unix)]
fn script(bin: &Path, name: &str, body: &str) {
    fs::create_dir_all(bin).unwrap();
    let path = bin.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A fake `librelane`: `$R` is the run folder its arguments name, `own STEP`
/// copies the fixture DEF into a step folder and prints its path, and
/// `publish STEP DEF GDS` writes the step's `state_out.json`.
#[cfg(unix)]
fn fake_librelane(bin: &Path, body: &str) {
    let def = fixture("layout/alu_sky130.def");
    script(
        bin,
        "librelane",
        &format!(
            r#"set -e
case "$1" in
  --run-tag) R="$(dirname "$3")/runs/$2" ;;
  --force-run-dir) R="$2" ;;
  *) echo "unexpected arguments: $*" >&2; exit 9 ;;
esac
own() {{ mkdir -p "$R/$1"; cp "{def}" "$R/$1/alu_top.def"; echo "$R/$1/alu_top.def"; }}
publish() {{ mkdir -p "$R/$1"; printf '{{"def": "%s", "gds": %s, "metrics": {{}}}}\n' "$2" "$3" > "$R/$1/state_out.json"; }}
{body}"#,
            def = def.display()
        ),
    );
}

/// Compiles the Rust program `src` to `bin/name` (`name.exe` on Windows,
/// where `Command::new(name)` finds an `.exe` on PATH, not a script).
fn exe(bin: &Path, name: &str, src: &str) {
    use std::io::Write;
    use std::process::Stdio;
    fs::create_dir_all(bin).unwrap();
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut rustc = Command::new(rustc)
        .args(["--edition=2021", "--crate-name", name, "-o"])
        .arg(bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
        .arg("-")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    rustc
        .stdin
        .take()
        .unwrap()
        .write_all(src.as_bytes())
        .unwrap();
    assert!(rustc.wait().unwrap().success(), "compiling {name}");
}

/// A tool `name` in `bin` that only leaves `marker` behind.
#[cfg(unix)]
fn marker_tool(bin: &Path, name: &str, marker: &Path) {
    script(bin, name, &format!("touch {}\n", marker.display()));
}

#[cfg(windows)]
fn marker_tool(bin: &Path, name: &str, marker: &Path) {
    let src = format!("fn main() {{ std::fs::write({marker:?}, \"\").unwrap(); }}");
    exe(bin, name, &src);
}

/// PATH with the fake tools in `bin` ahead of the system tools they use.
fn path_with(bin: &Path) -> OsString {
    let system: &[&str] = if cfg!(unix) {
        &["/usr/bin", "/bin"]
    } else {
        &[]
    };
    std::env::join_paths(std::iter::once(bin).chain(system.iter().map(Path::new))).unwrap()
}

/// `path` canonical as the tool is given it: without the `\\?\` prefix.
fn plain(path: &Path) -> String {
    let path = path.canonicalize().unwrap().display().to_string();
    path.strip_prefix(r"\\?\")
        .map_or(path.clone(), str::to_string)
}

/// A fake tool for either OS that records its arguments next to its last one
/// (`args`) and follows `STEPS` in its run folder: `put NAME FROM` publishes
/// a copy of FROM as NAME through a `.tmp` name, `step STEP FROM` publishes
/// it into a LibreLane step folder with the `state_out.json` that names it,
/// `sleep MS`, and `wait FILE` until FILE appears next to its last argument.
const FAKE_TOOL: &str = r##"
use std::{env, fs, path::{Path, PathBuf}, thread::sleep, time::Duration};
const STEPS: &[&str] = &@STEPS@;
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let here = Path::new(args.last().unwrap()).parent().unwrap().to_path_buf();
    fs::write(here.join("args"), args.join("\n")).unwrap();
    let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| PathBuf::from(&args[i + 1]));
    let run = env::var_os("SILILAND_RUN_DIR")
        .map(PathBuf::from)
        .or_else(|| after("--force-run-dir"))
        .or_else(|| after("--run-tag").map(|tag| here.join("runs").join(tag)))
        .unwrap();
    let publish = |from: &str, to: &Path| {
        let tmp = to.with_extension("tmp");
        fs::copy(from, &tmp).unwrap();
        fs::rename(&tmp, to).unwrap();
    };
    for step in STEPS {
        let w: Vec<&str> = step.splitn(3, ' ').collect();
        match w[0] {
            "sleep" => sleep(Duration::from_millis(w[1].parse().unwrap())),
            "put" => publish(w[2], &run.join(w[1])),
            "step" => {
                let dir = run.join(w[1]);
                fs::create_dir_all(&dir).unwrap();
                let ext = Path::new(w[2]).extension().unwrap().to_str().unwrap();
                publish(w[2], &dir.join(format!("out.{ext}")));
                let view = if ext == "def" { "def" } else { "gds" };
                fs::write(dir.join("state.tmp"), format!("{{\"{view}\": \"out.{ext}\"}}")).unwrap();
                fs::rename(dir.join("state.tmp"), dir.join("state_out.json")).unwrap();
            }
            "wait" => while !here.join(w[1]).exists() {
                sleep(Duration::from_millis(20));
            },
            other => panic!("unknown step {other}"),
        }
    }
}
"##;

fn fake_tool(bin: &Path, name: &str, steps: &[String]) {
    exe(
        bin,
        name,
        &FAKE_TOOL.replace("@STEPS@", &format!("{steps:?}")),
    );
}

/// Layouts the viewer holds: the one on screen and those kept off screen.
fn resident(app: &App) -> usize {
    let flow = app.flow().unwrap();
    let kept = flow.stages.iter().filter(|e| e.layout.is_some()).count();
    kept + usize::from(app.layout.phys.is_some())
}

/// Why `FlowRun::start` refused `config`.
fn refusal(config: FlowConfig) -> String {
    match FlowRun::start(config) {
        Ok(_) => panic!("the run started"),
        Err(err) => format!("{err:#}"),
    }
}

fn config(tool: FlowTool, input: PathBuf, run_dir: Option<PathBuf>, bin: &Path) -> FlowConfig {
    FlowConfig {
        tool,
        inputs: vec![input],
        top: None,
        include_dirs: Vec::new(),
        defines: Vec::new(),
        run_dir,
        lef: vec![fixture("layout/alu_sky130.lef")],
        pdk: PdkPreset::Sky130,
        librelane_pdk: None,
        extra_args: Vec::new(),
        layer_stack: None,
        path_env: Some(path_with(bin)),
    }
}

#[cfg(unix)]
fn alu_hier() -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    })
    .unwrap()
}

struct Harness {
    app: App,
    term: Terminal<TestBackend>,
}

impl Harness {
    fn new(app: App) -> Self {
        Self {
            app,
            term: Terminal::new(TestBackend::new(240, 70)).unwrap(),
        }
    }

    fn draw(&mut self) -> String {
        let app = &mut self.app;
        self.term.draw(|f| app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        text(buf, buf.area)
    }

    fn press(&mut self, code: KeyCode) -> String {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw()
    }

    fn key(&mut self, c: char) -> String {
        self.press(KeyCode::Char(c))
    }

    #[cfg(unix)]
    fn keys(&mut self, s: &str) -> String {
        for c in s.chars() {
            self.app
                .handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        self.draw()
    }

    /// Ticks like the event loop until `done` holds.
    fn tick_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(&self.app) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.app.tick();
            sleep(Duration::from_millis(20));
        }
        self.draw();
    }

    fn stages(&self) -> Vec<FlowStage> {
        let flow = self.app.flow().unwrap();
        flow.stages.iter().map(|e| e.stage).collect()
    }

    fn stage_path(&self, i: usize) -> String {
        self.app.flow().unwrap().stages[i]
            .path
            .display()
            .to_string()
    }

    /// Visibility and opacity of layer `name` on screen.
    #[cfg(unix)]
    fn layer(&self, name: &str) -> (bool, u8) {
        let phys = self.app.layout.phys.as_ref().unwrap();
        let l = phys.layers.iter().find(|l| l.name == name).unwrap();
        (l.visible, l.opacity)
    }
}

fn text(buf: &Buffer, area: Rect) -> String {
    let mut out = String::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[cfg(unix)]
fn assert_centered(camera: &Camera, canvas: Rect, target: Aabb) {
    let view = camera.viewport_aabb(f64::from(canvas.width), f64::from(canvas.height));
    let (c, t) = (view.center(), target.center());
    assert!(
        (c.x - t.x).abs() < 1e-6 && (c.y - t.y).abs() < 1e-6,
        "view centre {c:?} != target centre {t:?}"
    );
}

/// Whether `pid` still runs; a zombie waiting to be reaped has stopped.
#[cfg(unix)]
fn alive(pid: u32) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

fn pid(file: &Path) -> u32 {
    fs::read_to_string(file).unwrap().trim().parse().unwrap()
}

fn sililand(args: &[&str], path: &OsString) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .env("PATH", path)
        .current_dir(root())
        .output()
        .unwrap()
}

#[test]
fn cli_checks_inputs_and_tools_before_the_tui() {
    let dir = tmp("cli");
    let s = |p: &Path| p.to_str().unwrap().to_string();
    let rtl = "fixtures/verilog/02_alu_hier.v";

    let out = sililand(&["flow", "--help"], &path_with(&dir));
    assert!(out.status.success());
    let help = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--tool",
        "--run-dir",
        "--lef",
        "--rtl",
        "-I",
        "-D",
        "--top",
        "--pdk",
        "--surface",
        "librelane",
        "openroad",
        "halfblock",
    ] {
        assert!(help.contains(flag), "{flag}: {help}");
    }
    let out = sililand(&["--help"], &path_with(&dir));
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("Terminal EDA schematic, P&R, and physical layout viewer"));

    // Without librelane on PATH: the tool, how to get it and the built-in
    // alternative, on stderr; nothing drawn and the --run-dir left empty.
    let empty_bin = dir.join("empty_bin");
    fs::create_dir_all(&empty_bin).unwrap();
    let run = dir.join("rtl_run");
    let out = sililand(
        &["flow", rtl, "--run-dir", &s(&run)],
        &empty_bin.clone().into(),
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("`librelane` was not found on PATH")
            && err.contains("install LibreLane")
            && err.contains("sililand pnr"),
        "{err}"
    );
    assert!(out.stdout.is_empty(), "no terminal set up");
    assert_eq!(fs::read_dir(&run).unwrap().count(), 0);

    let tcl = dir.join("chip.tcl");
    fs::write(&tcl, "exit\n").unwrap();
    let out = sililand(
        &["flow", &s(&tcl), "--run-dir", &s(&dir.join("tcl_run"))],
        &empty_bin.clone().into(),
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        err.contains("`openroad` was not found on PATH") && !err.contains("sililand pnr"),
        "{err}"
    );

    // Tools that would leave a mark if they ran.
    let bin = dir.join("bin");
    let marker = dir.join("ran");
    for tool in ["librelane", "openroad"] {
        marker_tool(&bin, tool, &marker);
    }
    let path = path_with(&bin);
    for args in [
        vec!["flow", &s(&tcl), rtl],
        vec!["flow", "--tool", "openroad", rtl],
        vec!["flow", "--tool", "librelane", &s(&tcl)],
    ] {
        let out = sililand(&args, &path);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}");
        assert!(err.contains("cannot run"), "{args:?}: {err}");
    }

    // A --run-dir holding files is refused and left as it was.
    let used = dir.join("used");
    fs::create_dir_all(used.join("runs/earlier")).unwrap();
    fs::write(used.join("config.json"), "keep").unwrap();
    let out = sililand(&["flow", rtl, "--run-dir", &s(&used)], &path);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("is not empty"), "{err}");
    assert_eq!(
        fs::read_to_string(used.join("config.json")).unwrap(),
        "keep"
    );
    assert_eq!(fs::read_dir(&used).unwrap().count(), 2);
    assert!(used.join("runs/earlier").is_dir());
    assert!(!marker.exists(), "no tool ran");
}

#[cfg(unix)]
#[test]
fn openroad_stages_stream_into_the_layout_and_quit_stops_the_process_group() {
    let dir = tmp("openroad");
    let bin = dir.join("bin");
    let def = fixture("layout/alu_sky130.def");
    script(
        &bin,
        "openroad",
        &format!(
            r#"D="$SILILAND_RUN_DIR"
echo $$ > "$D/tool.pid"
pwd > "$D/cwd"
echo "$2" > "$D/script"
sleep 600 &
echo $! > "$D/sub.pid"
(trap '' TERM; exec sleep 600) &
echo $! > "$D/stubborn.pid"
echo "fake openroad: reading $2"
publish() {{ cp "{def}" "$D/$1.tmp"; sleep 0.3; mv "$D/$1.tmp" "$D/$1"; echo "wrote $1"; }}
sleep 0.5
printf 'VERSION 5.8 ;\nDESIGN alu_top ;\n' > "$D/place.def.tmp"
publish floorplan.def
sleep 0.3
publish place.def
publish route.def
echo "fake openroad: waiting" >&2
wait
"#,
            def = def.display()
        ),
    );
    let tcl = dir.join("chip.tcl");
    fs::write(&tcl, "# write_def ...\n").unwrap();
    let run = dir.join("run");
    let app = App::new_flow(
        config(FlowTool::OpenRoad, tcl.clone(), Some(run.clone()), &bin),
        None,
    )
    .unwrap();
    let mut h = Harness::new(app);

    // The first frame draws while the tool has written nothing.
    let screen = h.draw();
    assert_eq!(h.app.view_mode(), ViewMode::Layout);
    assert!(h.app.layout.phys.is_none());
    assert!(
        screen.contains("[Flow: Running]")
            && screen.contains("Waiting for the first stage from openroad")
            && screen.contains("[/]:Stage"),
        "{screen}"
    );
    h.tick_until("the tool's first line", |app| {
        let log = app.flow().unwrap().log.lock().unwrap();
        log.lines
            .iter()
            .any(|l| l.contains("fake openroad: reading"))
    });
    assert!(h.draw().contains("fake openroad: reading"));

    // Each stage shows once renamed into place; the half-written
    // place.def.tmp is never read.
    h.tick_until("the floorplan", |app| app.layout.phys.is_some());
    assert_eq!(h.stages(), [FlowStage::Floorplan]);
    let screen = h.draw();
    assert!(
        screen.contains("[Flow: Running | Floorplan 1/1]"),
        "{screen}"
    );
    assert!(
        screen.contains("Instance") || screen.contains("Chip"),
        "{screen}"
    );
    let fitted = h.app.left.camera;
    h.tick_until("the routed DEF", |app| {
        app.flow().unwrap().stages.len() == 3
    });
    assert_eq!(
        h.stages(),
        [FlowStage::Floorplan, FlowStage::Place, FlowStage::Route]
    );
    for (i, name) in ["floorplan.def", "place.def", "route.def"]
        .iter()
        .enumerate()
    {
        assert!(h.stage_path(i).ends_with(name), "{}", h.stage_path(i));
    }
    let flow = h.app.flow().unwrap();
    assert_eq!(flow.cursor, 2);
    assert!(flow.running);
    let place = flow.stages[1].layout.as_ref().unwrap();
    assert_eq!(place.components.len(), 3, "the complete place.def");
    assert_eq!(h.app.left.camera, fitted, "later stages keep the camera");
    let screen = h.draw();
    assert!(screen.contains("[Flow: Running | Route 3/3]"), "{screen}");
    assert!(
        screen.contains("▶ Route") && screen.contains("route.def"),
        "{screen}"
    );

    // The script ran from our working directory with an absolute path.
    let run = run.canonicalize().unwrap();
    let read = |f: &str| fs::read_to_string(run.join(f)).unwrap().trim().to_string();
    assert_eq!(
        read("script"),
        tcl.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        read("cwd"),
        std::env::current_dir().unwrap().display().to_string()
    );

    // A physical selection moves to the cell of the same name on [.
    let id = |app: &App| {
        let phys = app.layout.phys.as_ref().unwrap();
        phys.components
            .iter()
            .find(|c| c.inst_name == "u_alu")
            .unwrap()
            .id
    };
    h.app.selected = Some(DesignRef::PhysicalCell(id(&h.app)));
    let screen = h.key('[');
    assert_eq!(h.app.flow().unwrap().cursor, 1);
    assert_eq!(h.app.selected, Some(DesignRef::PhysicalCell(id(&h.app))));
    assert!(screen.contains("Cell u_alu"), "{screen}");

    // q quits, and dropping the viewer stops the tool and what it started.
    let (tool, sub) = (pid(&run.join("tool.pid")), pid(&run.join("sub.pid")));
    let stubborn = pid(&run.join("stubborn.pid"));
    assert!(alive(tool) && alive(sub) && alive(stubborn));
    h.key('q');
    assert!(h.app.quit);
    drop(h);
    let deadline = Instant::now() + Duration::from_secs(5);
    while (alive(tool) || alive(sub) || alive(stubborn)) && Instant::now() < deadline {
        sleep(Duration::from_millis(20));
    }
    assert!(!alive(tool), "the tool was stopped");
    assert!(!alive(sub), "the tool's own child was stopped");
    assert!(!alive(stubborn), "a child ignoring TERM got KILL");
}

#[cfg(unix)]
#[test]
fn librelane_rtl_run_in_split_view_steps_through_stages() {
    let dir = tmp("librelane");
    let bin = dir.join("bin");
    let gds = fixture("layout/sample_chip.gds");
    fake_librelane(
        &bin,
        &format!(
            r#"echo "[librelane] Starting a run of alu_top"
F=$(own 13-openroad-floorplan); publish 13-openroad-floorplan "$F" null
publish 14-odb-setpowerconnections "$F" null
P=$(own 20-openroad-globalplacement); publish 20-openroad-globalplacement "$P" null
P=$(own 25-openroad-detailedplacement); publish 25-openroad-detailedplacement "$P" null
publish 30-openroad-cts "$P" null
while [ ! -e "$(dirname "$3")/go" ]; do sleep 0.05; done
G=$(own 41-openroad-globalrouting); publish 41-openroad-globalrouting "$G" null
D=$(own 43-openroad-detailedrouting); publish 43-openroad-detailedrouting "$D" null
mkdir -p "$R/54-klayout-streamout"; cp "{gds}" "$R/54-klayout-streamout/alu_top.gds"
publish 54-klayout-streamout "$D" "\"$R/54-klayout-streamout/alu_top.gds\""
echo "[librelane] Flow complete."
"#,
            gds = gds.display()
        ),
    );
    let rtl = fixture("verilog/02_alu_hier.v");
    let run = dir.join("run");
    let app = App::new_flow(
        config(FlowTool::LibreLane, rtl.clone(), Some(run.clone()), &bin),
        Some(alu_hier()),
    )
    .unwrap();
    let mut h = Harness::new(app);

    // The schematic shows at once; the layout pane waits without a mini P&R.
    let screen = h.draw();
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert!(
        screen.contains("[Split] alu_top")
            && screen.contains("Waiting for the first stage from librelane"),
        "{screen}"
    );
    assert!(h.app.pnr().is_none());
    assert!(!h.app.left.scene.items.is_empty());

    // The generated config is the RTL the Split view parsed.
    let cfg: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(run.join("sililand_config.json")).unwrap())
            .unwrap();
    assert_eq!(cfg["DESIGN_NAME"], "alu_top");
    let source = rtl.canonicalize().unwrap();
    assert_eq!(cfg["VERILOG_FILES"][0], source.to_str().unwrap());

    // Placement replaces itself with the later step; the CTS step that
    // only inherited the placed DEF adds no stage.
    h.tick_until("detailed placement", |app| {
        let flow = app.flow().unwrap();
        flow.stages.len() == 2 && flow.stages[1].path.to_string_lossy().contains("25-")
    });
    assert_eq!(h.stages(), [FlowStage::Floorplan, FlowStage::Place]);
    assert!(h.stage_path(0).contains("13-openroad-floorplan"));
    let screen = h.draw();
    assert!(screen.contains("[Flow: Running | Place 2/2]"), "{screen}");

    // Cross-probing on the DEF: u_alu from the schematic centres the layout.
    let top = h.app.top;
    let module = h.app.module();
    let u_alu = DesignRef::Instance(
        top,
        module
            .instances
            .iter()
            .find(|i| i.name == "u_alu")
            .unwrap()
            .id,
    );
    let alu_result = DesignRef::Net(top, module.find_net("alu_result").unwrap());
    let xprobe = h.app.layout.xprobe.as_ref().unwrap();
    assert!(xprobe.rtl_to_phys.contains_key(&u_alu));
    assert!(xprobe.rtl_to_phys.contains_key(&alu_result));
    h.key('/');
    h.keys("u_alu");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.selected, Some(u_alu));
    h.key('c');
    let phys = h.app.layout.phys.as_ref().unwrap();
    let bounds = phys.bounds_of(u_alu, h.app.layout.xprobe.as_ref()).unwrap();
    assert_centered(&h.app.right.camera, h.app.right_canvas(), bounds);

    // Zoom the layout, hide met1 and dim met2 in Layers focus.
    h.press(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::RightCanvas);
    h.keys("++LL");
    h.press(KeyCode::Tab);
    h.press(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Layers);
    let index = |h: &Harness, name: &str| {
        let phys = h.app.layout.phys.as_ref().unwrap();
        phys.layers.iter().position(|l| l.name == name).unwrap()
    };
    h.app.layout.layer_cursor = index(&h, "met1");
    h.key(' ');
    h.app.layout.layer_cursor = index(&h, "met2");
    h.key('o');
    assert_eq!(
        (h.layer("met1"), h.layer("met2")),
        ((false, 255), (true, 191))
    );
    let camera = h.app.right.camera;

    // [ steps back to the floorplan with the same camera, layers, selection
    // and cross-probe map, and stops following the run.
    let screen = h.key('[');
    let flow = h.app.flow().unwrap();
    assert_eq!((flow.cursor, flow.follow), (0, false));
    assert!(
        screen.contains("[Flow: Running | Floorplan 1/2]"),
        "{screen}"
    );
    assert_eq!(h.app.right.camera, camera);
    assert_eq!(
        (h.layer("met1"), h.layer("met2")),
        ((false, 255), (true, 191))
    );
    assert_eq!(h.app.layout.layer_cursor, index(&h, "met2"));
    assert_eq!(h.app.selected, Some(u_alu));
    assert!(
        h.app
            .layout
            .xprobe
            .as_ref()
            .unwrap()
            .rtl_to_phys
            .contains_key(&u_alu)
    );

    // Routing and GDS arrive without moving the view off the floorplan.
    fs::write(run.join("go"), "").unwrap();
    h.tick_until("the end of the run", |app| !app.flow().unwrap().running);
    let flow = h.app.flow().unwrap();
    assert_eq!(flow.error, None);
    assert_eq!(
        h.stages(),
        [
            FlowStage::Floorplan,
            FlowStage::Place,
            FlowStage::Route,
            FlowStage::Gds
        ]
    );
    assert!(h.stage_path(2).contains("43-openroad-detailedrouting"));
    assert!(
        h.stage_path(3)
            .ends_with("54-klayout-streamout/alu_top.gds")
    );
    assert_eq!(flow.cursor, 0);
    assert!(
        flow.stages[0].layout.is_none(),
        "the floorplan is on screen"
    );
    assert_eq!(h.app.right.camera, camera);
    let screen = h.draw();
    assert!(screen.contains("[Flow: Done | Floorplan 1/4]"), "{screen}");

    // ] ] to the route DEF: both stages were let go, so the latest one asked
    // for is read again, and a physical-only net (VDD) is selected there.
    h.key(']');
    h.key(']');
    assert_eq!(h.app.flow().unwrap().cursor, 0, "on screen once read");
    h.tick_until("the route DEF", |app| app.flow().unwrap().cursor == 2);
    let vdd = |h: &Harness| {
        let phys = h.app.layout.phys.as_ref().unwrap();
        phys.nets.iter().find(|n| n.net_name == "VDD").map(|n| n.id)
    };
    h.app.selected = Some(DesignRef::PhysicalNet(vdd(&h).unwrap()));
    let screen = h.draw();
    assert!(screen.contains("Net VDD"), "{screen}");

    // ] to the GDS, which has no VDD net: the selection clears, nothing
    // panics, and the last stage follows the run again.
    h.key(']');
    h.tick_until("the GDS", |app| app.flow().unwrap().cursor == 3);
    let screen = h.draw();
    let flow = h.app.flow().unwrap();
    assert_eq!((flow.cursor, flow.follow), (3, true));
    assert_eq!(h.app.selected, None);
    assert!(screen.contains("[Flow: Done | GDS 4/4]"), "{screen}");
    assert_eq!(h.app.right.camera, camera);
    assert_eq!(h.layer("met1"), (false, 255));

    // RTL selections survive the GDS, and the DEF maps again on the way back.
    h.app.selected = Some(u_alu);
    let screen = h.draw();
    assert!(screen.contains("Instance u_alu"), "{screen}");
    h.key('[');
    assert_eq!(h.app.selected, Some(u_alu));
    assert!(
        h.app
            .layout
            .xprobe
            .as_ref()
            .unwrap()
            .rtl_to_phys
            .contains_key(&u_alu)
    );
}

#[cfg(unix)]
#[test]
fn librelane_failures_show_their_reason() {
    let dir = tmp("failure");
    let bin = dir.join("bin");
    let design = dir.join("design");
    fs::create_dir_all(design.join("runs/earlier")).unwrap();
    let cfg = design.join("config.json");
    fs::write(&cfg, "{}").unwrap();

    // A failing step: the floorplan stays on screen beside the error.
    fake_librelane(
        &bin,
        r#"F=$(own 13-openroad-floorplan); publish 13-openroad-floorplan "$F" null
echo "[ERROR] STA-0001 setup violations" >&2
exit 3
"#,
    );
    let run = dir.join("run");
    let app = App::new_flow(
        config(FlowTool::LibreLane, cfg.clone(), Some(run.clone()), &bin),
        None,
    )
    .unwrap();
    let mut h = Harness::new(app);
    h.tick_until("the failure", |app| !app.flow().unwrap().running);
    assert_eq!(h.stages(), [FlowStage::Floorplan]);
    let err = h.app.flow().unwrap().error.clone().unwrap();
    assert!(
        err.contains("librelane failed (exit status: 3)") && err.contains("STA-0001"),
        "{err}"
    );
    let screen = h.draw();
    assert!(
        screen.contains("[Flow: Failed | Floorplan 1/1]"),
        "{screen}"
    );
    assert!(screen.contains("STA-0001"), "{screen}");
    assert!(
        run.join("13-openroad-floorplan").is_dir(),
        "--force-run-dir"
    );
    assert_eq!(fs::read_to_string(&cfg).unwrap(), "{}");
    drop(h);

    // A run that ends well without any output says what it expected where:
    // a new tag under the config's runs/, next to the earlier run.
    fake_librelane(&bin, "echo \"$R\" > \"$(dirname \"$3\")/last_run\"\n");
    let app = App::new_flow(config(FlowTool::LibreLane, cfg.clone(), None, &bin), None).unwrap();
    let mut h = Harness::new(app);
    h.tick_until("the end of the run", |app| !app.flow().unwrap().running);
    let err = h.app.flow().unwrap().error.clone().unwrap();
    let last_run = fs::read_to_string(design.join("last_run")).unwrap();
    assert!(
        last_run.trim().starts_with(&format!(
            "{}/runs/sililand-",
            design.canonicalize().unwrap().display()
        )),
        "{last_run}"
    );
    assert!(
        err.contains("finished without a stage output") && err.contains(last_run.trim()),
        "{err}"
    );
    let screen = h.draw();
    assert!(
        screen.contains("[Flow: Failed]")
            && screen.contains("librelane ended before its first stage"),
        "{screen}"
    );
    assert!(design.join("runs/earlier").is_dir());
}

#[test]
fn extra_args_reach_librelane_only_and_keep_to_the_container_boundary() {
    let dir = tmp("extra_args");
    let bin = dir.join("bin");
    let marker = dir.join("ran");
    for tool in ["librelane", "openroad"] {
        marker_tool(&bin, tool, &marker);
    }

    // OpenROAD takes no extra arguments: refused before the run folder exists.
    let tcl = dir.join("chip.tcl");
    fs::write(&tcl, "exit\n").unwrap();
    let mut cfg = config(FlowTool::OpenRoad, tcl, Some(dir.join("tcl_run")), &bin);
    cfg.extra_args = vec!["-gui".into()];
    let err = refusal(cfg);
    assert!(err.contains("go to LibreLane only"), "{err}");
    assert!(!dir.join("tcl_run").exists());

    // Options that choose, reuse or wipe LibreLane's run folder, in either
    // spelling, are refused, and the earlier run stays.
    let design = dir.join("design");
    fs::create_dir_all(design.join("runs/earlier")).unwrap();
    let cfg_file = design.join("config.json");
    fs::write(&cfg_file, "{}").unwrap();
    let earlier = design.join("runs/earlier").display().to_string();
    for args in [
        vec!["--overwrite"],
        vec!["--last-run"],
        vec!["--run-tag", "earlier"],
        vec!["--run-tag=earlier"],
        vec!["-F", "Floorplan", "--force-run-dir", &earlier],
        vec![&format!("--force-run-dir={earlier}")],
    ] {
        let mut cfg = config(FlowTool::LibreLane, cfg_file.clone(), None, &bin);
        cfg.extra_args = args.iter().map(|a| a.to_string()).collect();
        let err = refusal(cfg);
        assert!(
            err.contains("is not passed on to librelane") && err.contains("earlier runs stay"),
            "{args:?}: {err}"
        );
    }
    assert_eq!(fs::read_dir(design.join("runs")).unwrap().count(), 1);
    assert!(design.join("runs/earlier").is_dir());
    assert!(!marker.exists(), "no tool ran");

    // A containerized run: our options and the folders of this run (the RTL
    // folder and the generated config's) before --dockerized, mounted at the
    // same paths; the PDK, the user's other options, the tag and the config
    // after it.
    fake_tool(&bin, "librelane", &[]);
    let rtl = fixture("verilog/02_alu_hier.v");
    let args_of = |extra: &[&str], name: &str| {
        let run = dir.join(name);
        let mut cfg = config(FlowTool::LibreLane, rtl.clone(), Some(run.clone()), &bin);
        cfg.librelane_pdk = Some("sky130A".into());
        cfg.extra_args = extra.iter().map(|a| a.to_string()).collect();
        let started = FlowRun::start(cfg).unwrap();
        // The fake ends without output.
        assert!(matches!(
            started.events.iter().last(),
            Some(FlowEvent::Failed(_))
        ));
        let args = fs::read_to_string(run.join("args")).unwrap();
        let config = plain(&run.join("sililand_config.json"));
        let args: Vec<String> = args.lines().map(str::to_string).collect();
        let n = args.len();
        assert_eq!(args[n - 3], "--run-tag", "{args:?}");
        assert!(args[n - 2].starts_with("sililand-"), "{args:?}");
        assert_eq!(args[n - 1], config, "{args:?}");
        (args[..n - 3].to_vec(), plain(&run))
    };
    let (args, run) = args_of(
        &[
            "-m",
            "/opt/cells",
            "--dockerized",
            "--manual-pdk",
            "-F",
            "Floorplan",
        ],
        "docker_run",
    );
    let docker = args.iter().position(|a| a == "--dockerized").unwrap();
    assert_eq!(
        args[..3],
        ["-m", "/opt/cells", "--docker-no-tty"],
        "{args:?}"
    );
    let mut mounts: Vec<&str> = args[3..docker]
        .chunks(2)
        .map(|m| {
            assert_eq!(m[0], "--docker-mount", "{args:?}");
            m[1].as_str()
        })
        .collect();
    mounts.sort();
    let verilog = plain(&fixture("verilog"));
    let mut expected = [verilog.as_str(), run.as_str()];
    expected.sort();
    assert_eq!(mounts, expected, "{args:?}");
    assert_eq!(
        args[docker + 1..],
        ["--pdk", "sky130A", "--manual-pdk", "-F", "Floorplan"],
        "{args:?}"
    );

    // Without a container nothing is mounted, and a PDK given by hand wins.
    let (args, _) = args_of(&["--pdk", "gf180mcuD"], "pdk_run");
    assert_eq!(args, ["--pdk", "gf180mcuD"]);
}

#[test]
fn the_last_stage_comes_before_a_single_done_and_a_run_that_hangs_up_fails() {
    let dir = tmp("last_stage");
    let bin = dir.join("bin");
    let def = fixture("layout/alu_sky130.def").display().to_string();
    // The route is published just before the tool exits.
    fake_tool(
        &bin,
        "openroad",
        &["sleep 200".into(), format!("put route.def {def}")],
    );
    let tcl = dir.join("chip.tcl");
    fs::write(&tcl, "# write_def ...\n").unwrap();
    let cfg = |run: &str| config(FlowTool::OpenRoad, tcl.clone(), Some(dir.join(run)), &bin);
    let run = FlowRun::start(cfg("run")).unwrap();
    let events: Vec<String> = run
        .events
        .iter()
        .map(|e| match e {
            FlowEvent::Stage(s) => s.stage.label().to_string(),
            FlowEvent::Done => "Done".to_string(),
            FlowEvent::Failed(err) => err,
        })
        .collect();
    assert_eq!(events, ["Route", "Done"]);

    // The viewer keeps the outcome once the run hangs up after it.
    let mut h = Harness::new(App::new_flow(cfg("run2"), None).unwrap());
    h.tick_until("the end of the run", |app| !app.flow().unwrap().running);
    for _ in 0..5 {
        h.app.tick();
    }
    assert_eq!(h.app.flow().unwrap().error, None);
    assert!(h.draw().contains("[Flow: Done | Route 1/1]"));

    // A run that hangs up without saying how it ended has failed.
    let mut run = FlowRun::start(cfg("run3")).unwrap();
    let (tx, rx) = mpsc::sync_channel(0);
    drop(tx);
    run.events = rx;
    let surface = Box::<HalfBlockSurface>::default();
    let app = App::flow_with_surface(run, None, TerminalCaps::default(), surface);
    let mut h = Harness::new(app);
    assert!(h.app.tick(), "the status changed");
    let flow = h.app.flow().unwrap();
    assert!(!flow.running);
    let err = flow.error.clone().unwrap();
    assert!(err.contains("stopped without an outcome"), "{err}");
    assert!(h.draw().contains("[Flow: Failed]"));
}

#[cfg(unix)]
#[test]
fn dropping_a_run_while_a_stage_is_read_stops_the_tool_at_once() {
    let dir = tmp("drop_reading");
    let bin = dir.join("bin");
    // The stage DEF is a FIFO nobody writes: reading it blocks.
    fake_librelane(
        &bin,
        r#"echo $$ > "$(dirname "$3")/tool.pid"
mkdir -p "$R/13-openroad-floorplan"
mkfifo "$R/13-openroad-floorplan/fp.def"
publish 13-openroad-floorplan fp.def null
sleep 600
"#,
    );
    let run_dir = dir.join("run");
    let rtl = fixture("verilog/02_alu_hier.v");
    let run = FlowRun::start(config(
        FlowTool::LibreLane,
        rtl,
        Some(run_dir.clone()),
        &bin,
    ))
    .unwrap();
    let step = run.run_dir.join("13-openroad-floorplan");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !step.join("state_out.json").exists() {
        assert!(Instant::now() < deadline, "the tool never published");
        sleep(Duration::from_millis(10));
    }
    // Time for the loader to start reading the FIFO.
    sleep(Duration::from_millis(500));
    let tool = pid(&run_dir.join("tool.pid"));
    assert!(alive(tool));

    let FlowRun { events, handle, .. } = run;
    let (done, dropped) = mpsc::channel();
    let started = Instant::now();
    thread::spawn(move || {
        drop(handle);
        done.send(()).unwrap();
    });
    assert!(
        dropped.recv_timeout(Duration::from_secs(5)).is_ok(),
        "dropping the run waited for the read"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert!(!alive(tool), "the tool was stopped");

    // Once the read ends, the stopped run shows nothing more.
    let fifo = step.join("fp.def");
    let def = fs::read(fixture("layout/alu_sky130.def")).unwrap();
    thread::spawn(move || fs::write(fifo, def));
    assert!(matches!(
        events.recv_timeout(Duration::from_secs(10)),
        Err(RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn a_run_folder_made_under_a_missing_runs_folder_is_seen_at_once() {
    let dir = tmp("watch_parent");
    let bin = dir.join("bin");
    let design = dir.join("design");
    fs::create_dir_all(&design).unwrap();
    let cfg = design.join("config.json");
    fs::write(&cfg, "{}").unwrap();
    let def = fixture("layout/alu_sky130.def").display().to_string();
    fake_tool(
        &bin,
        "librelane",
        &[
            "sleep 300".into(),
            format!("step 13-openroad-floorplan {def}"),
            "wait go".into(),
        ],
    );
    let mut h =
        Harness::new(App::new_flow(config(FlowTool::LibreLane, cfg, None, &bin), None).unwrap());
    assert!(!design.join("runs").exists(), "no runs/ folder yet");
    let state = h
        .app
        .flow()
        .unwrap()
        .run_dir
        .join("13-openroad-floorplan/state_out.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !state.exists() {
        assert!(Instant::now() < deadline, "the tool never published");
        sleep(Duration::from_millis(2));
    }
    let published = Instant::now();
    h.tick_until("the floorplan", |app| app.layout.phys.is_some());
    let seen = published.elapsed();
    // The scan without a watch comes every 2 s.
    assert!(
        seen < Duration::from_secs(1),
        "seen {seen:?} after it was published"
    );
    fs::write(design.join("go"), "").unwrap();
    h.tick_until("the end of the run", |app| !app.flow().unwrap().running);
    assert_eq!(h.app.flow().unwrap().error, None);
    assert_eq!(h.stages(), [FlowStage::Floorplan]);
}

#[test]
fn a_run_keeps_two_layouts_and_reads_the_others_back_in_the_background() {
    let dir = tmp("resident");
    let bin = dir.join("bin");
    let def = fixture("layout/alu_sky130.def").display().to_string();
    let gds = fixture("layout/sample_chip.gds").display().to_string();
    let mut steps: Vec<String> = ["floorplan", "place", "cts", "route"]
        .iter()
        .map(|s| format!("put {s}.def {def}"))
        .collect();
    steps.extend([format!("put chip.gds {gds}"), "wait go".into()]);
    fake_tool(&bin, "openroad", &steps);
    let tcl = dir.join("chip.tcl");
    fs::write(&tcl, "# write_def ...\n").unwrap();
    let run = dir.join("run");
    let app = App::new_flow(
        config(FlowTool::OpenRoad, tcl, Some(run.clone()), &bin),
        None,
    )
    .unwrap();
    let mut h = Harness::new(app);
    // No cut line on the screen that waits for the first stage.
    h.key('X');
    assert!(h.app.cross_section().is_none());

    // Five stages arrive faster than the ticks take them; the viewer never
    // holds more than the one on screen and one more.
    let deadline = Instant::now() + Duration::from_secs(30);
    while h.app.flow().unwrap().stages.len() < 5 {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for every stage"
        );
        h.app.tick();
        assert!(resident(&h.app) <= 2, "{} layouts", resident(&h.app));
        sleep(Duration::from_millis(20));
    }
    use FlowStage::*;
    assert_eq!(h.stages(), [Floorplan, Place, Cts, Route, Gds]);
    let flow = h.app.flow().unwrap();
    assert_eq!(flow.cursor, 4);
    assert!(
        flow.stages[3].layout.is_some(),
        "the route, shown before the GDS"
    );
    assert_eq!(resident(&h.app), 2);

    // [ to the route: at once, letting go of the buffers the GDS scene grew.
    // [ to CTS, which was let go: read again while the route stays on screen.
    h.app.left.scene.items.reserve(1 << 16);
    let grown = h.app.left.scene.items.capacity();
    h.key('[');
    assert_eq!(h.app.flow().unwrap().cursor, 3);
    assert!(h.app.left.scene.items.capacity() < grown);
    let screen = h.key('[');
    assert_eq!(h.app.flow().unwrap().cursor, 3);
    assert!(
        screen.contains("Loading") && screen.contains("cts.def"),
        "{screen}"
    );
    h.tick_until("CTS", |app| app.flow().unwrap().cursor == 2);
    let flow = h.app.flow().unwrap();
    assert!(!flow.follow);
    assert_eq!(resident(&h.app), 2);
    assert!(h.draw().contains("[Flow: Running | CTS 3/5]"));

    // A stage whose output is gone: the screen, cursor and following stay,
    // and the status line says which file and why.
    fs::remove_file(run.join("place.def")).unwrap();
    let camera = h.app.left.camera;
    h.key('[');
    h.tick_until("the failed read", |app| app.status.contains("did not load"));
    let flow = h.app.flow().unwrap();
    assert_eq!((flow.cursor, flow.follow), (2, false));
    assert_eq!(h.app.left.camera, camera);
    let screen = h.draw();
    assert!(
        screen.contains("place.def") && screen.contains("[Flow: Running | CTS 3/5]"),
        "{screen}"
    );

    // ] to the route at once, ] to the GDS once read: following the run again.
    // A cut line over the route closes with its dock when the GDS comes.
    h.key(']');
    assert_eq!(h.app.flow().unwrap().cursor, 3);
    h.key('X');
    assert!(h.app.cross_section().is_some());
    assert_eq!(h.app.focus, Focus::CrossSection);
    h.key(']');
    h.tick_until("the GDS", |app| app.flow().unwrap().cursor == 4);
    assert!(h.app.flow().unwrap().follow);
    assert!(h.app.cross_section().is_none());
    assert_eq!(h.app.focus, Focus::Canvas);

    // After the run, a read still keeps the viewer ticking until it lands.
    fs::write(dir.join("go"), "").unwrap();
    h.tick_until("the end of the run", |app| !app.flow().unwrap().running);
    assert_eq!(h.app.flow().unwrap().error, None);
    h.key('[');
    h.key('[');
    assert!(h.app.needs_tick(), "reading CTS");
    h.tick_until("CTS", |app| app.flow().unwrap().cursor == 2);
    assert!(!h.app.needs_tick());
    assert!(resident(&h.app) <= 2);
}

/// A fake `openroad`: records what it was given, starts a copy of itself
/// that sleeps, publishes three DEFs and a GDS by renaming them into place
/// next to a newer `later.gds` folder, then waits.
#[cfg(windows)]
const OPENROAD_EXE: &str = r##"
use std::{env, fs, path::PathBuf, process::Command, thread::sleep, time::Duration};
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args[0] == "--sleep" {
        sleep(Duration::from_secs(600));
        return;
    }
    let d = PathBuf::from(env::var_os("SILILAND_RUN_DIR").unwrap());
    let put = |name: &str, text: String| fs::write(d.join(name), text).unwrap();
    put("tool.pid", std::process::id().to_string());
    put("cwd", env::current_dir().unwrap().display().to_string());
    put("args", args.join("\n"));
    put("run_dir", d.display().to_string());
    let sub = Command::new(env::current_exe().unwrap()).arg("--sleep").spawn().unwrap();
    put("sub.pid", sub.id().to_string());
    println!("fake openroad: reading {}", args[1]);
    // fs::copy keeps the fixture's old time, so the folder is the newest .gds.
    fs::create_dir(d.join("later.gds")).unwrap();
    let publish = |from: &str, name: &str| {
        let tmp = d.join(format!("{name}.tmp"));
        fs::copy(from, &tmp).unwrap();
        fs::rename(&tmp, d.join(name)).unwrap();
        println!("wrote {name}");
    };
    for name in ["floorplan.def", "place.def", "route.def"] {
        publish(@DEF@, name);
    }
    publish(@GDS@, "chip.gds");
    eprintln!("fake openroad: waiting");
    sleep(Duration::from_secs(600));
}
"##;

#[cfg(windows)]
#[test]
fn openroad_exe_streams_into_the_layout_and_quit_stops_its_process_tree() {
    let dir = tmp("openroad_exe");
    let bin = dir.join("bin");
    let src = OPENROAD_EXE
        .replace("@DEF@", &format!("{:?}", fixture("layout/alu_sky130.def")))
        .replace("@GDS@", &format!("{:?}", fixture("layout/sample_chip.gds")));
    exe(&bin, "openroad", &src);
    let tcl = dir.join("chip.tcl");
    fs::write(&tcl, "# write_def ...\n").unwrap();
    let run = dir.join("run");
    let app = App::new_flow(
        config(FlowTool::OpenRoad, tcl.clone(), Some(run.clone()), &bin),
        None,
    )
    .unwrap();
    let mut h = Harness::new(app);
    assert_eq!(h.app.view_mode(), ViewMode::Layout);

    // Every stage arrives; the GDS is the file, not the newer folder.
    h.tick_until("every stage", |app| app.flow().unwrap().stages.len() == 4);
    assert_eq!(
        h.stages(),
        [
            FlowStage::Floorplan,
            FlowStage::Place,
            FlowStage::Route,
            FlowStage::Gds
        ]
    );
    assert!(h.stage_path(3).ends_with("chip.gds"), "{}", h.stage_path(3));
    let screen = h.draw();
    assert!(screen.contains("[Flow: Running | GDS 4/4]"), "{screen}");

    // The tool was given plain paths and ran from our working directory.
    let read = |f: &str| fs::read_to_string(run.join(f)).unwrap();
    assert_eq!(read("args"), format!("-exit\n{}", plain(&tcl)));
    assert_eq!(read("run_dir"), plain(&run));
    assert_eq!(
        read("cwd"),
        std::env::current_dir().unwrap().display().to_string()
    );

    // q quits, and dropping the viewer stops the tool and the copy it started.
    let (tool, sub) = (pid(&run.join("tool.pid")), pid(&run.join("sub.pid")));
    assert!(alive(tool) && alive(sub));
    h.key('q');
    assert!(h.app.quit);
    drop(h);
    let deadline = Instant::now() + Duration::from_secs(5);
    while (alive(tool) || alive(sub)) && Instant::now() < deadline {
        sleep(Duration::from_millis(20));
    }
    assert!(!alive(tool), "the tool was stopped");
    assert!(!alive(sub), "the tool's own child was stopped");
}

/// A fake `librelane --run-tag TAG CONFIG`: records its arguments next to
/// CONFIG and publishes a floorplan with a relative DEF, a step naming the
/// same DEF another way, and a routed DEF, then succeeds.
#[cfg(windows)]
const LIBRELANE_EXE: &str = r##"
use std::{env, fs, path::Path};
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let config = Path::new(&args[2]);
    fs::write(config.parent().unwrap().join("args"), args.join("\n")).unwrap();
    let r = config.parent().unwrap().join("runs").join(&args[1]);
    let publish = |step: &str, def: &str, own: bool| {
        let d = r.join(step);
        fs::create_dir_all(&d).unwrap();
        if own {
            fs::copy(@DEF@, d.join("alu_top.def")).unwrap();
        }
        let state = format!("{{\"def\": {def:?}, \"gds\": null, \"metrics\": {{}}}}");
        fs::write(d.join("state_out.json"), state).unwrap();
    };
    publish("13-openroad-floorplan", "alu_top.def", true);
    publish("14-odb-setpowerconnections", "../13-openroad-floorplan/alu_top.def", false);
    let routed = r.join("43-openroad-detailedrouting").join("alu_top.def");
    publish("43-openroad-detailedrouting", routed.to_str().unwrap(), true);
    println!("[librelane] Flow complete.");
}
"##;

#[cfg(windows)]
#[test]
fn librelane_exe_is_given_plain_paths_and_its_run_completes() {
    let dir = tmp("librelane_exe");
    let bin = dir.join("bin");
    let def = fixture("layout/alu_sky130.def");
    exe(
        &bin,
        "librelane",
        &LIBRELANE_EXE.replace("@DEF@", &format!("{def:?}")),
    );
    let rtl = fixture("verilog/02_alu_hier.v");
    let run = dir.join("run");
    let app = App::new_flow(
        config(FlowTool::LibreLane, rtl.clone(), Some(run.clone()), &bin),
        None,
    )
    .unwrap();
    let mut h = Harness::new(app);
    h.tick_until("the end of the run", |app| !app.flow().unwrap().running);
    assert_eq!(h.app.flow().unwrap().error, None);
    assert_eq!(h.stages(), [FlowStage::Floorplan, FlowStage::Route]);
    assert!(h.stage_path(0).contains("13-openroad-floorplan"));
    assert!(h.draw().contains("[Flow: Done | Route 2/2]"));

    let generated = run.join("sililand_config.json");
    let cfg: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&generated).unwrap()).unwrap();
    assert_eq!(cfg["VERILOG_FILES"][0], plain(&rtl));
    let args = fs::read_to_string(run.join("args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert_eq!(args.len(), 3, "{args:?}");
    assert_eq!(
        (args[0], args[2]),
        ("--run-tag", plain(&generated).as_str())
    );
}

#[test]
#[ignore = "needs librelane or openroad on PATH"]
fn real_librelane_run_reaches_routing() {
    let config = FlowConfig {
        tool: FlowTool::LibreLane,
        inputs: vec![fixture("verilog/01_counter.v")],
        top: None,
        include_dirs: Vec::new(),
        defines: Vec::new(),
        run_dir: None,
        lef: Vec::new(),
        pdk: PdkPreset::Sky130,
        librelane_pdk: None,
        extra_args: Vec::new(),
        layer_stack: None,
        path_env: None,
    };
    let mut h = Harness::new(App::new_flow(config, None).unwrap());
    h.draw();
    let deadline = Instant::now() + Duration::from_secs(3600);
    while h.app.flow().unwrap().running {
        assert!(Instant::now() < deadline, "the run took over an hour");
        h.app.tick();
        sleep(Duration::from_millis(200));
    }
    let flow = h.app.flow().unwrap();
    assert_eq!(flow.error, None);
    let stages = h.stages();
    assert!(
        stages.contains(&FlowStage::Floorplan) && stages.contains(&FlowStage::Route),
        "{stages:?}"
    );
    h.draw();
}
