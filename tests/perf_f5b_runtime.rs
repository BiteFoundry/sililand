//! Phase F5B runtime: inputs read before the files that annotate them, and
//! work too large for the P&R view or the sandbox refused before it starts.

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use sililand::tui::{App, ViewMode};
use sililand::verilog::parse_verilog_str;

const VG: &str = "fixtures/synopsys/alu_syn.vg";
const LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const POWER: &str = "fixtures/synopsys/alu_power.rpt";
const DEF: &str = "fixtures/synopsys/alu_icc2.def";

/// A new, empty directory for one test, removed when dropped.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sililand_f5b_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_owned()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_remove("TMUX")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// What `sililand` said on failing with `args`.
fn failure(args: &[&str]) -> String {
    let out = sililand(args);
    assert!(!out.status.success(), "{args:?} succeeded");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn export_checks_a_saif_given_with_power_and_writes_nothing_on_failure() {
    let dir = Tmp::new("saif");
    let bad = dir.file("bad.saif", "(SAIFILE (DURATION oops");
    let svg = dir.0.join("out.svg");
    let out = svg.to_str().unwrap();
    let err = failure(&[
        "export", VG, "--lib", LIB, "--saif", &bad, "--power", POWER, "-o", out,
    ]);
    assert!(err.contains("bad.saif"), "{err}");
    assert!(!svg.exists());
}

#[test]
fn export_reads_the_design_before_the_files_on_it() {
    let dir = Tmp::new("order");
    let bad = dir.file("bad.saif", "(SAIFILE (DURATION oops");
    let out = dir.0.join("out.svg");
    let out = out.to_str().unwrap();
    for design in ["missing_netlist.v", "missing_layout.def"] {
        let missing = dir.0.join(design);
        let missing = missing.to_str().unwrap();
        let err = failure(&["export", missing, "--saif", &bad, "-o", out]);
        assert!(err.contains(design) && !err.contains("bad.saif"), "{err}");
    }
    // Both read, the layout's own error comes from the SAIF.
    let err = failure(&["export", DEF, "--saif", &bad, "-o", out]);
    assert!(err.contains("bad.saif"), "{err}");
}

/// A module of `n` assigns in a chain.
fn chain(n: usize) -> String {
    let mut src = format!("module chain(input a, output y);\n  wire [{n}:0] w;\n");
    src.push_str("  assign w[0] = a;\n");
    for i in 1..n {
        writeln!(src, "  assign w[{i}] = ~w[{}];", i - 1).unwrap();
    }
    writeln!(src, "  assign y = w[{}];\nendmodule", n - 1).unwrap();
    src
}

#[test]
fn pnr_refuses_a_module_over_50000_cells_before_the_viewer() {
    let dir = Tmp::new("pnr");
    let big = dir.file("chain.v", &chain(50_000));
    let err = failure(&["pnr", &big]);
    assert!(err.contains("chain has 50001 cells, over 50000"), "{err}");
}

#[test]
fn the_sandbox_refuses_a_design_over_10000_flat_cells() {
    // 101 rows of 100 inverters, with their wiring: 10,304 cells flattened.
    let mut src = String::from("module inv(input a, output y);\n  assign y = ~a;\nendmodule\n");
    src.push_str("module row(input a, output y);\n  wire [100:0] w;\n  assign w[0] = a;\n");
    for i in 0..100 {
        writeln!(src, "  inv u{i} (.a(w[{i}]), .y(w[{}]));", i + 1).unwrap();
    }
    src.push_str("  assign y = w[100];\nendmodule\n");
    src.push_str("module grid(input a, output y);\n  wire [101:0] r;\n  assign r[0] = a;\n");
    for i in 0..101 {
        writeln!(src, "  row r{i} (.a(r[{i}]), .y(r[{}]));", i + 1).unwrap();
    }
    src.push_str("  assign y = r[101];\nendmodule\n");
    let design = parse_verilog_str(&src, "grid.v", None).unwrap();
    let mut app = App::new(design);
    app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE));
    assert!(
        app.status
            .contains("grid flattens to 10304 cells, over 10000"),
        "{}",
        app.status
    );
    assert!(app.vcd().is_none(), "no sandbox waveform");
}

#[test]
fn view_cycle_refuses_a_module_over_50000_cells_before_switching() {
    let design = parse_verilog_str(&chain(50_000), "chain.v", None).unwrap();
    let mut app = App::new(design);
    assert_eq!(app.view_mode(), ViewMode::Schematic);
    app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
    assert_eq!(app.view_mode(), ViewMode::Schematic);
    assert!(
        app.status.contains("chain has 50001 cells, over 50000"),
        "{}",
        app.status
    );
}
