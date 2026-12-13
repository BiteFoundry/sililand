//! Phase 5 flow runner end to end: `sililand flow` checks its inputs before
//! the TUI, and fake `openroad` / `librelane` scripts on a private PATH
//! stream their stages into headless Layout and Split views.
#![cfg(unix)]

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::ir::{Design, DesignRef};
use sililand::phys::{FlowConfig, FlowStage, FlowTool, PdkPreset};
use sililand::scene::{Aabb, Camera};
use sililand::tui::{App, Focus, ViewMode};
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
fn script(bin: &Path, name: &str, body: &str) {
    fs::create_dir_all(bin).unwrap();
    let path = bin.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A fake `librelane`: `$R` is the run folder its arguments name, `own STEP`
/// copies the fixture DEF into a step folder and prints its path, and
/// `publish STEP DEF GDS` writes the step's `state_out.json`.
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

/// PATH with the fake tools in `bin` ahead of the system tools they use.
fn path_with(bin: &Path) -> OsString {
    let mut path = bin.as_os_str().to_owned();
    path.push(":/usr/bin:/bin");
    path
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
        path_env: Some(path_with(bin)),
    }
}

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
    fn layer(&self, name: &str) -> (bool, u8) {
        let phys = self.app.phys.as_ref().unwrap();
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

fn assert_centered(camera: &Camera, canvas: Rect, target: Aabb) {
    let view = camera.viewport_aabb(f64::from(canvas.width), f64::from(canvas.height));
    let (c, t) = (view.center(), target.center());
    assert!(
        (c.x - t.x).abs() < 1e-6 && (c.y - t.y).abs() < 1e-6,
        "view centre {c:?} != target centre {t:?}"
    );
}

/// Whether `pid` still runs; a zombie waiting to be reaped has stopped.
fn alive(pid: u32) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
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
        script(&bin, tool, &format!("touch {}\n", marker.display()));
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
    assert!(h.app.phys.is_none());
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
    h.tick_until("the floorplan", |app| app.phys.is_some());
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
    let fitted = h.app.camera;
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
    assert_eq!(h.app.camera, fitted, "later stages keep the camera");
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
        let phys = app.phys.as_ref().unwrap();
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
    assert!(!h.app.scene.items.is_empty());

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
    let xprobe = h.app.xprobe.as_ref().unwrap();
    assert!(xprobe.rtl_to_phys.contains_key(&u_alu));
    assert!(xprobe.rtl_to_phys.contains_key(&alu_result));
    h.key('/');
    h.keys("u_alu");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.selected, Some(u_alu));
    h.key('c');
    let phys = h.app.phys.as_ref().unwrap();
    let bounds = phys.bounds_of(u_alu, h.app.xprobe.as_ref()).unwrap();
    assert_centered(&h.app.right_camera, h.app.right_canvas(), bounds);

    // Zoom the layout, hide met1 and dim met2 in Layers focus.
    h.press(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::RightCanvas);
    h.keys("++LL");
    h.press(KeyCode::Tab);
    h.press(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Layers);
    let index = |h: &Harness, name: &str| {
        let phys = h.app.phys.as_ref().unwrap();
        phys.layers.iter().position(|l| l.name == name).unwrap()
    };
    h.app.layer_cursor = index(&h, "met1");
    h.key(' ');
    h.app.layer_cursor = index(&h, "met2");
    h.key('o');
    assert_eq!(
        (h.layer("met1"), h.layer("met2")),
        ((false, 255), (true, 191))
    );
    let camera = h.app.right_camera;

    // [ steps back to the floorplan with the same camera, layers, selection
    // and cross-probe map, and stops following the run.
    let screen = h.key('[');
    let flow = h.app.flow().unwrap();
    assert_eq!((flow.cursor, flow.follow), (0, false));
    assert!(
        screen.contains("[Flow: Running | Floorplan 1/2]"),
        "{screen}"
    );
    assert_eq!(h.app.right_camera, camera);
    assert_eq!(
        (h.layer("met1"), h.layer("met2")),
        ((false, 255), (true, 191))
    );
    assert_eq!(h.app.layer_cursor, index(&h, "met2"));
    assert_eq!(h.app.selected, Some(u_alu));
    assert!(
        h.app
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
    assert_eq!(h.app.right_camera, camera);
    let screen = h.draw();
    assert!(screen.contains("[Flow: Done | Floorplan 1/4]"), "{screen}");

    // ] to the route DEF: a physical-only net (VDD) is selected there.
    h.key(']');
    h.key(']');
    let vdd = |h: &Harness| {
        let phys = h.app.phys.as_ref().unwrap();
        phys.nets.iter().find(|n| n.net_name == "VDD").map(|n| n.id)
    };
    h.app.selected = Some(DesignRef::PhysicalNet(vdd(&h).unwrap()));
    let screen = h.draw();
    assert!(screen.contains("Net VDD"), "{screen}");

    // ] to the GDS, which has no VDD net: the selection clears, nothing
    // panics, and the last stage follows the run again.
    let screen = h.key(']');
    let flow = h.app.flow().unwrap();
    assert_eq!((flow.cursor, flow.follow), (3, true));
    assert_eq!(h.app.selected, None);
    assert!(screen.contains("[Flow: Done | GDS 4/4]"), "{screen}");
    assert_eq!(h.app.right_camera, camera);
    assert_eq!(h.layer("met1"), (false, 255));

    // RTL selections survive the GDS, and the DEF maps again on the way back.
    h.app.selected = Some(u_alu);
    let screen = h.draw();
    assert!(screen.contains("Instance u_alu"), "{screen}");
    h.key('[');
    assert_eq!(h.app.selected, Some(u_alu));
    assert!(
        h.app
            .xprobe
            .as_ref()
            .unwrap()
            .rtl_to_phys
            .contains_key(&u_alu)
    );
}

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
