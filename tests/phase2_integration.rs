use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use notify::EventKind;
use notify::event::{AccessKind, AccessMode, ModifyKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::ir::{Design, DesignRef, ModuleKind};
use sililand::render::SurfaceKind;
use sililand::tui::{App, LoadConfig, Modal, is_reload_event, watch_inputs};

fn root(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn load(paths: Vec<PathBuf>) -> Design {
    LoadConfig {
        paths,
        ..Default::default()
    }
    .load()
    .unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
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

struct Harness {
    app: App,
    term: Terminal<TestBackend>,
}

impl Harness {
    fn new(design: Design) -> Self {
        Self {
            app: App::new(design),
            term: Terminal::new(TestBackend::new(200, 60)).unwrap(),
        }
    }

    fn draw(&mut self) -> String {
        let app = &mut self.app;
        self.term.draw(|f| app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        text(buf, buf.area)
    }

    fn canvas_text(&self) -> String {
        text(self.term.backend().buffer(), self.app.canvas())
    }

    fn key(&mut self, code: KeyCode) -> String {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw()
    }

    fn keys(&mut self, s: &str) {
        for c in s.chars() {
            self.key(KeyCode::Char(c));
        }
    }

    /// Selects an instance of the current module through `/` search.
    fn search_select(&mut self, name: &str) {
        self.key(KeyCode::Char('/'));
        self.keys(name);
        self.key(KeyCode::Enter);
        let selected = self.app.module().instances.iter().find(|i| i.name == name);
        assert_eq!(
            self.app.selected,
            selected.map(|i| DesignRef::Instance(self.app.module_id(), i.id)),
            "{name}"
        );
    }
}

#[test]
fn yosys_json_cycles_surfaces_and_toggles_minimap() {
    for name in ["01_alu_gates.json", "02_counter_rtl.json"] {
        let mut h = Harness::new(load(vec![root("fixtures/yosys").join(name)]));
        let screen = h.draw();
        assert_eq!(h.app.surface_kind(), SurfaceKind::Box);
        assert!(screen.contains("Surface: Box"), "{name}\n{screen}");
        assert!(screen.contains(" Minimap "), "{name}");
        let boxed = h.canvas_text();

        let screen = h.key(KeyCode::Char('g'));
        assert_eq!(h.app.surface_kind(), SurfaceKind::Braille);
        assert!(screen.contains("Surface: Braille"), "{screen}");
        let canvas = h.canvas_text();
        assert!(
            canvas
                .chars()
                .any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)),
            "{name}: no Braille dots\n{canvas}"
        );

        let screen = h.key(KeyCode::Char('g'));
        assert_eq!(h.app.surface_kind(), SurfaceKind::HalfBlock);
        assert!(screen.contains("Surface: HalfBlock"), "{screen}");
        assert!(h.canvas_text().contains(['▀', '▄']), "{name}");

        // Without reported graphics support the cycle wraps back to Box.
        h.key(KeyCode::Char('g'));
        assert_eq!(h.app.surface_kind(), SurfaceKind::Box);
        assert_eq!(h.canvas_text(), boxed);

        let screen = h.key(KeyCode::Char('m'));
        assert!(!h.app.minimap);
        assert!(!screen.contains(" Minimap "), "{name}");
        let screen = h.key(KeyCode::Char('m'));
        assert!(screen.contains(" Minimap "), "{name}");

        let screen = h.key(KeyCode::Char('?'));
        assert!(screen.contains("Cycle surface") && screen.contains("Toggle minimap"));
    }
}

#[test]
fn primitive_gates_are_leaves() {
    let mut h = Harness::new(load(vec![root("fixtures/yosys/01_alu_gates.json")]));
    h.draw();
    let gate = h
        .app
        .module()
        .instances
        .iter()
        .find(|i| {
            matches!(
                h.app.design.as_ref().unwrap().module(i.module_id).kind,
                ModuleKind::PrimitiveGate(_)
            )
        })
        .map(|i| i.name.to_string())
        .expect("alu_gates has gate cells");

    h.search_select(&gate);
    let screen = h.draw();
    assert!(
        screen.contains(" gate)"),
        "Inspector names the gate kind\n{screen}"
    );
    let screen = h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "alu_gates");
    assert!(screen.contains("is a primitive gate"), "{screen}");

    // Opening the gate from the hierarchy selects it in its parent.
    h.app.selected = None;
    h.key(KeyCode::Tab);
    let row = h.app.tree_rows().iter().position(|p| p.len() == 1).unwrap();
    for _ in 0..row {
        h.key(KeyCode::Char('j'));
    }
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "alu_gates");
    assert!(matches!(h.app.selected, Some(DesignRef::Instance(..))));
}

#[test]
fn counter_u_inc_drills_into_inc_unit() {
    let mut h = Harness::new(load(vec![root("fixtures/yosys/02_counter_rtl.json")]));
    h.draw();
    h.search_select("u_inc");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "counter_top > u_inc");
    assert_eq!(h.app.left.scene.title, "inc_unit");
}

#[test]
fn export_key_writes_one_safe_file() {
    for (name, file) in [
        ("$paramod/foo", "_paramod_foo.svg"),
        ("$paramod\\inc\\W=8", "_paramod_inc_W_8.svg"),
        ("../up", "___up.svg"),
    ] {
        let mut design = load(vec![root("fixtures/yosys/02_counter_rtl.json")]);
        let top = design.primary_top().unwrap();
        design.modules[top.index()].name = name.into();
        let mut h = Harness::new(design);
        let dir = tmp(&format!("p2_export_{}", file.trim_end_matches(".svg")));
        h.app.export_dir = dir.clone();
        h.draw();
        let screen = h.key(KeyCode::Char('e'));
        assert!(screen.contains("Saved"), "{screen}");
        let written: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(written, [file], "{name}");
        assert!(
            fs::read_to_string(dir.join(file))
                .unwrap()
                .starts_with("<svg")
        );
    }
}

#[test]
fn cli_explicit_kitty_fails_before_the_tui() {
    let run = Command::new(env!("CARGO_BIN_EXE_sililand"))
        .arg(root("fixtures/verilog/01_counter.v"))
        .args(["--surface", "kitty"])
        .env_remove("TMUX")
        .output()
        .unwrap();
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("--surface box"), "{stderr}");
    assert!(!String::from_utf8_lossy(&run.stdout).contains("\x1b[?1049h"));
}

#[test]
fn cli_schematic_help() {
    let run = Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(["schematic", "--help"])
        .output()
        .unwrap();
    assert!(run.status.success());
    let stdout = String::from_utf8_lossy(&run.stdout);
    for flag in ["--surface", "--watch", "--yosys", "--top", "halfblock"] {
        assert!(stdout.contains(flag), "{flag}\n{stdout}");
    }
}

#[test]
fn cli_export_plotter_theme() {
    for (input, out) in [
        ("fixtures/verilog/04_rv32i_mini", "rv32i.svg"),
        ("fixtures/yosys/01_alu_gates.json", "alu.svg"),
    ] {
        let out = tmp("p2_cli_plotter").join(out);
        let run = Command::new(env!("CARGO_BIN_EXE_sililand"))
            .arg("export")
            .arg(root(input))
            .arg("-o")
            .arg(&out)
            .args(["--theme", "plotter"])
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{input}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let svg = fs::read_to_string(&out).unwrap();
        assert!(
            svg.starts_with("<svg") && svg.ends_with("</svg>\n"),
            "{input}"
        );
        for needle in ["fill=\"none\"", "#ffffff", "<g id=\"layer-"] {
            assert!(svg.contains(needle), "{input}: {needle}");
        }
    }
}

const SUB: &str = "module sub(input a, output y);\n  assign y = a;\nendmodule\n";
const SUB_WIDER: &str =
    "module sub(input a, output y, output y2);\n  assign y = a;\n  assign y2 = ~a;\nendmodule\n";
const TOP: &str = "module top(input a, output y, output z);
  sub u_other(.a(a), .y(z));
  sub u_sub(.a(a), .y(y));
endmodule
";
/// `TOP` with the instances swapped and a new wire.
const TOP_REORDERED: &str = "module top(input a, output y, output z);
  wire spare;
  sub u_sub(.a(a), .y(y), .y2(spare));
  sub u_other(.a(a), .y(z));
endmodule
";
const TOP_WITHOUT_SUB: &str = "module top(input a, output z);
  sub u_other(.a(a), .y(z));
endmodule
";

#[test]
fn watch_reload_keeps_place_and_camera() {
    let dir = tmp("p2_reload");
    fs::write(dir.join("sub.v"), SUB).unwrap();
    fs::write(dir.join("top.v"), TOP).unwrap();
    let config = LoadConfig {
        paths: vec![dir.clone()],
        ..Default::default()
    };
    let mut h = Harness::new(config.load().unwrap());
    h.draw();

    // 1. Into u_sub, panned away from the fit, a layer hidden, a net selected.
    h.search_select("u_sub");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "top > u_sub");
    let old_path = h.app.path.clone();
    h.keys("LLJ3n");
    let panned = h.app.left.camera;
    let selected = h.app.selected;
    assert!(selected.is_some());
    assert!(!h.app.left.scene.layers[2].visible);

    // 2. A broken file keeps everything, whether the parse fails or is partial.
    fs::write(
        dir.join("top.v"),
        "module top(input a;\n  sub u_sub(\nendmodule\n",
    )
    .unwrap();
    h.app.reload(config.load());
    let screen = h.draw();
    assert!(
        h.app
            .status
            .starts_with("Reload skipped, 1 parse diagnostics:")
    );
    assert!(screen.contains("Reload skipped"), "{screen}");
    h.app
        .reload(Err(anyhow::anyhow!("no modules\n  top.v:1: syntax error")));
    assert_eq!(
        h.app.status,
        "Reload failed: no modules top.v:1: syntax error"
    );
    assert_eq!(h.app.breadcrumb(), "top > u_sub");
    assert_eq!(h.app.left.camera, panned);
    assert_eq!(h.app.selected, selected);

    // 3. Fixed, reordered and wider: same instance by name, same camera.
    fs::write(dir.join("sub.v"), SUB_WIDER).unwrap();
    fs::write(dir.join("top.v"), TOP_REORDERED).unwrap();
    h.key(KeyCode::Char('/'));
    h.app.reload(config.load());
    let screen = h.draw();
    assert_eq!(h.app.status, "Reloaded");
    assert_eq!(h.app.breadcrumb(), "top > u_sub");
    assert_ne!(h.app.path, old_path, "u_sub moved to a new instance id");
    assert_eq!(h.app.left.camera, panned);
    assert_eq!(h.app.selected, None);
    assert!(!matches!(h.app.modal, Some(Modal::Search(_))));
    assert!(!h.app.left.scene.layers[2].visible);
    assert!(screen.contains("1 in / 2 out"), "{screen}");

    // 4. u_sub removed: back to the new top, fitted.
    fs::write(dir.join("top.v"), TOP_WITHOUT_SUB).unwrap();
    h.app.reload(config.load());
    h.draw();
    assert_eq!(h.app.status, "Reloaded (path removed, returned to top)");
    assert_eq!(h.app.breadcrumb(), "top");
    let fitted = h.app.left.camera;
    assert_ne!(fitted, panned);
    h.key(KeyCode::Char('f'));
    assert_eq!(h.app.left.camera, fitted);
}

#[test]
fn watch_filter_ignores_svg() {
    let event =
        |path: &str| notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path.into());
    assert!(is_reload_event(&event("rtl/top.v")));
    assert!(is_reload_event(&event("net.json")));
    assert!(!is_reload_event(&event("rtl/top.svg")));
    assert!(!is_reload_event(&event("rtl/TOP.SVG")));
    // Loading reads the inputs; that must not start another reload.
    let open = notify::Event::new(EventKind::Access(AccessKind::Open(AccessMode::Any)))
        .add_path("rtl/top.v".into());
    assert!(!is_reload_event(&open));
}

/// Waits up to `secs` for an event that should reload, then drains the rest
/// of the save.
fn next_reload(rx: &std::sync::mpsc::Receiver<notify::Result<notify::Event>>, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(Ok(event)) if is_reload_event(&event) => {
                std::thread::sleep(Duration::from_millis(200));
                rx.try_iter().for_each(drop);
                return true;
            }
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    false
}

#[test]
fn watcher_sees_saves_and_skips_svg() {
    let dir = tmp("p2_watch");
    let file = dir.join("w.v");
    fs::write(&file, format!("{SUB}{TOP}")).unwrap();
    let config = LoadConfig {
        paths: vec![file.clone()],
        ..Default::default()
    };
    let mut h = Harness::new(config.load().unwrap());
    h.draw();
    h.search_select("u_sub");
    h.key(KeyCode::Enter);
    h.keys("LL");
    let panned = h.app.left.camera;
    let (_watcher, rx) = watch_inputs(&config).unwrap();

    // In-place write.
    fs::write(&file, format!("{SUB_WIDER}{TOP_REORDERED}")).unwrap();
    assert!(next_reload(&rx, 5), "no event for the in-place save");
    h.app.reload(config.load());
    assert_eq!(h.app.status, "Reloaded");
    assert_eq!(h.app.breadcrumb(), "top > u_sub");
    assert_eq!(h.app.left.camera, panned);
    assert!(
        !next_reload(&rx, 1),
        "reading the inputs triggered another reload"
    );

    // Editor-style save: write a temporary file and rename it over the input.
    let temp = dir.join("w.v.new");
    fs::write(&temp, format!("{SUB}{TOP_WITHOUT_SUB}")).unwrap();
    fs::rename(&temp, &file).unwrap();
    assert!(next_reload(&rx, 5), "no event for the rename save");
    h.app.reload(config.load());
    assert_eq!(h.app.breadcrumb(), "top");

    // `e` writes an SVG next to the source; that must not reload.
    h.app.export_dir = dir.clone();
    h.key(KeyCode::Char('e'));
    assert!(dir.join("top.svg").exists());
    assert!(!next_reload(&rx, 1), "the SVG export triggered a reload");
}
