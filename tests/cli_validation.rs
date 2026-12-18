//! Command lines whose options do not fit their input are refused before
//! anything is read or written, with the options named; the valid ones next
//! to them still load their inputs and stop only at `--surface kitty`,
//! which a piped terminal never reports.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sililand::phys::flow::FlowInput;
use sililand::phys::{PdkPreset, load_def};
use sililand::tui::LoadConfig;

const GDS: &str = "fixtures/layout/sample_chip.gds";
const DEF: &str = "fixtures/layout/alu_sky130.def";
const LEF: &str = "fixtures/layout/alu_sky130.lef";
const ALU: &str = "fixtures/verilog/02_alu_hier.v";
const YOSYS_ALU: &str = "fixtures/yosys/01_alu_gates.json";
const UART: &str = "fixtures/verilog/03_uart_multi";
const UART_INC: &str = "fixtures/verilog/03_uart_multi/inc";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A new, empty directory for one test.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_cli_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// `sililand args` from the crate root, with `PATH` set to `path` when given.
fn sililand(args: &[&str], path: Option<&Path>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sililand"));
    cmd.args(args).current_dir(root()).env_remove("TMUX");
    if let Some(path) = path {
        cmd.env("PATH", path);
    }
    cmd.output().unwrap()
}

/// stderr of `args`, which must fail without drawing anything.
fn refused(args: &[&str], path: Option<&Path>) -> String {
    let out = sililand(args, path);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "{args:?} succeeded: {err}");
    assert!(out.stdout.is_empty(), "{args:?} wrote to stdout");
    err
}

/// Asserts that `args` passed every check and loaded its inputs: it fails
/// only at the Kitty surface, before the TUI.
fn reaches_the_viewer(args: &[&str], path: Option<&Path>) {
    let args = [args, &["--surface", "kitty"]].concat();
    let out = sililand(&args, path);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{args:?}");
    assert!(
        err.contains("did not report Kitty graphics support"),
        "{args:?}: {err}"
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains("\x1b[?1049h"));
}

/// Runs the refused `export args -o` to a new file, which stays missing, and
/// over an existing one, which keeps its contents; the error of the second.
fn export_refused(args: &[&str], dir: &Path, name: &str) -> String {
    let new = dir.join(format!("{name}.svg"));
    let kept = dir.join(format!("{name}_kept.svg"));
    fs::write(&kept, "keep").unwrap();
    let mut err = String::new();
    for out in [&new, &kept] {
        err = refused(&[&["export"], args, &["-o", s(out)]].concat(), None);
    }
    assert!(!new.exists(), "{args:?} created {}", new.display());
    assert_eq!(fs::read_to_string(&kept).unwrap(), "keep", "{args:?}");
    err
}

/// `path` canonical as the tool is given it: without the `\\?\` prefix.
fn plain(path: &Path) -> String {
    let path = path.canonicalize().unwrap().display().to_string();
    path.strip_prefix(r"\\?\")
        .map_or(path.clone(), str::to_string)
}

#[test]
fn help_lists_each_option_once() {
    let shared = [
        "--lef",
        "--pdk",
        "--layer-map",
        "--top",
        "-I",
        "-D",
        "--yosys",
    ];
    for (cmd, own, absent) in [
        (
            "export",
            &["--layers", "--mode", "--seed"][..],
            &["--rtl", "--watch"][..],
        ),
        (
            "layout",
            &["--rtl", "--rtl-top", "--surface"],
            &["--layers", "--watch"],
        ),
        (
            "flow",
            &["--rtl", "--rtl-top", "--tool", "--run-dir"],
            &["--layers", "--watch"],
        ),
    ] {
        let out = sililand(&[cmd, "--help"], None);
        let help = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{cmd}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        for flag in shared.iter().chain(own) {
            assert!(help.contains(flag), "{cmd} lacks {flag}: {help}");
        }
        for flag in absent {
            assert!(!help.contains(flag), "{cmd} has {flag}: {help}");
        }
    }
}

#[test]
fn a_layout_file_refuses_the_verilog_options() {
    for (args, flag) in [
        (vec![GDS, "--watch"], "--watch"),
        (vec!["schematic", GDS, "-I", UART_INC], "-I"),
        (vec![DEF, "-D", "USE_PARITY"], "-D"),
        (vec!["schematic", DEF, "--yosys"], "--yosys"),
    ] {
        let err = refused(&args, None);
        assert!(
            err.contains(&format!("{flag} does not apply to the layout")),
            "{args:?}: {err}"
        );
    }
    let dir = tmp("export_layout");
    for (args, flag) in [
        (vec![GDS, "-I", UART_INC], "-I"),
        (vec![DEF, "--lef", LEF, "-D", "X"], "-D"),
        (vec![GDS, "--yosys"], "--yosys"),
        (vec![GDS, "--mode", "pnr"], "--mode pnr"),
        (vec![DEF, "--mode", "pnr"], "--mode pnr"),
    ] {
        let err = export_refused(&args, &dir, &flag.replace(' ', "_"));
        assert!(err.contains(flag) && err.contains("GDSII/DEF"), "{err}");
    }

    // The default schematic mode still exports a layout, and the layout opens.
    let svg = dir.join("chip.svg");
    let out = sililand(&["export", GDS, "-o", s(&svg)], None);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(fs::read_to_string(&svg).unwrap().starts_with("<svg"));
    reaches_the_viewer(&[GDS], None);
    // -I reads --rtl beside a layout.
    reaches_the_viewer(&["layout", GDS, "--rtl", UART, "-I", UART_INC], None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn export_of_rtl_refuses_the_layout_options() {
    let dir = tmp("export_rtl");
    for (args, flag) in [
        (vec![ALU, "--layers", "met1"], "--layers"),
        (vec![ALU, "--mode", "pnr", "--lef", LEF], "--lef"),
        (
            vec![
                "fixtures/yosys/01_alu_gates.json",
                "--layer-map",
                "crates/sililand-phys/src/presets/sg13g2.toml",
            ],
            "--layer-map",
        ),
    ] {
        let err = export_refused(&args, &dir, &flag[2..]);
        assert!(
            err.contains(&format!(
                "{flag} does not apply to Verilog or Yosys JSON input"
            )),
            "{err}"
        );
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn layout_takes_rtl_options_only_with_rtl_and_only_layout_files() {
    for (extra, flag) in [
        (&["-I", UART_INC][..], "-I"),
        (&["-D", "USE_PARITY"], "-D"),
        (&["--yosys"], "--yosys"),
        (&["--rtl-top", "alu_top"], "--rtl-top"),
    ] {
        let err = refused(&[&["layout", DEF], extra].concat(), None);
        assert!(
            err.contains(&format!("{flag} does not apply without --rtl")),
            "{err}"
        );
    }
    // A Verilog file is named as such, not read as GDSII.
    let err = refused(&["layout", "fixtures/verilog/01_counter.v"], None);
    assert!(
        err.contains("01_counter.v is not a layout")
            && err.contains(".gdsii")
            && !err.contains("RecordLen"),
        "{err}"
    );
    reaches_the_viewer(
        &[
            "layout",
            DEF,
            "--lef",
            LEF,
            "--rtl",
            ALU,
            "--rtl-top",
            "alu_top",
        ],
        None,
    );
}

#[test]
fn gdsii_opens_in_any_case() {
    let dir = tmp("gdsii");
    let chip = dir.join("chip.GDSII");
    fs::copy(root().join(GDS), &chip).unwrap();
    let svg = dir.join("chip.svg");
    let out = sililand(&["export", s(&chip), "-o", s(&svg)], None);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.starts_with("Exported top_chip to "), "{stdout}");
    reaches_the_viewer(&[s(&chip)], None);
    reaches_the_viewer(&["layout", s(&chip)], None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn flow_beside_a_config_or_script_takes_rtl_options_only_with_rtl() {
    let dir = tmp("flow_config");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let tcl = dir.join("chip.tcl");
    fs::write(&tcl, "exit\n").unwrap();
    let json = dir.join("config.json");
    fs::write(&json, "{}").unwrap();
    for (n, (input, extra, flag)) in [
        (&tcl, &["--top", "alu_top"][..], "--top"),
        (&json, &["-I", UART_INC], "-I"),
        (&tcl, &["-D", "USE_PARITY"], "-D"),
        (&json, &["--yosys"], "--yosys"),
        (&tcl, &["--rtl-top", "alu_top"], "--rtl-top"),
    ]
    .into_iter()
    .enumerate()
    {
        let run = dir.join(format!("run{n}"));
        let args = [&["flow", s(input), "--run-dir", s(&run)], extra].concat();
        let err = refused(&args, Some(&bin));
        assert!(
            err.contains(&format!("{flag} does not apply to")) && err.contains("without --rtl"),
            "{err}"
        );
        assert!(!run.exists(), "{args:?} prepared its run");
    }

    // With --rtl, --top picks the Split view's top: shown, then the tool is looked up.
    let run = dir.join("run_rtl");
    let err = refused(
        &[
            "flow",
            s(&tcl),
            "--rtl",
            ALU,
            "--top",
            "alu_core",
            "--run-dir",
            s(&run),
        ],
        Some(&bin),
    );
    assert!(err.contains("`openroad` was not found on PATH"), "{err}");
    let err = refused(
        &["flow", s(&json), "--rtl", ALU, "--top", "no_such_module"],
        Some(&bin),
    );
    assert!(
        err.contains("no_such_module") && !err.contains("does not apply"),
        "{err}"
    );
    // ...unless --rtl-top names another one.
    let run = dir.join("run_both");
    let err = refused(
        &[
            "flow",
            s(&tcl),
            "--rtl",
            ALU,
            "--top",
            "alu_core",
            "--rtl-top",
            "alu_top",
            "--run-dir",
            s(&run),
        ],
        Some(&bin),
    );
    assert!(
        err.contains("--top alu_core and --rtl-top alu_top"),
        "{err}"
    );
    assert!(!run.exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn flow_refuses_a_directory_without_verilog() {
    let dir = tmp("flow_empty");
    let empty = dir.join("rtl");
    fs::create_dir_all(empty.join("sub")).unwrap();
    fs::write(empty.join("notes.txt"), "no sources").unwrap();
    let run = dir.join("run");
    let err = refused(&["flow", s(&empty), "--run-dir", s(&run)], None);
    assert!(
        err.contains(&format!(
            "no Verilog sources (.v, .sv, .vg) in {}",
            empty.display()
        )),
        "{err}"
    );
    assert!(!run.exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn flow_directory_gives_librelane_the_sources_the_split_view_shows() {
    let dir = tmp("flow_dir");
    // Any program named librelane starts the run; this copy exits at once on
    // its arguments, and sililand stops at the surface, keeping the config.
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let exe = format!("librelane{}", std::env::consts::EXE_SUFFIX);
    fs::copy(env!("CARGO_BIN_EXE_sililand"), bin.join(exe)).unwrap();
    let config = |run: &Path| -> serde_json::Value {
        let file = run.join("sililand_config.json");
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
    };

    let run = dir.join("run");
    let args = [
        "flow",
        UART,
        "-I",
        UART_INC,
        "-D",
        "USE_PARITY",
        "--run-dir",
        s(&run),
    ];
    reaches_the_viewer(&args, Some(&bin));
    let cfg = config(&run);

    // The Split view parses the same expanded list with the same options.
    let FlowInput::Rtl(files) = FlowInput::classify(&[root().join(UART)]).unwrap() else {
        panic!("not Verilog sources");
    };
    let names: Vec<_> = files.iter().map(|f| f.file_name().unwrap()).collect();
    assert_eq!(names, ["uart_rx.v", "uart_top.v", "uart_tx.v"]);
    let design = LoadConfig {
        paths: files.clone(),
        include_dirs: vec![root().join(UART_INC)],
        defines: vec![("USE_PARITY".into(), None)],
        ..Default::default()
    }
    .load()
    .unwrap();
    let top = &design.module(design.primary_top().unwrap()).name;
    let sources: Vec<String> = files.iter().map(|f| plain(f)).collect();
    assert_eq!(cfg["VERILOG_FILES"], serde_json::json!(sources));
    assert_eq!(
        cfg["VERILOG_INCLUDE_DIRS"],
        serde_json::json!([plain(&root().join(UART_INC))])
    );
    assert_eq!(cfg["VERILOG_DEFINES"], serde_json::json!(["USE_PARITY"]));
    assert_eq!(
        (cfg["DESIGN_NAME"].as_str(), top.as_str()),
        (Some("uart_top"), "uart_top")
    );

    // --rtl-top changes only the Split view; LibreLane keeps the inferred top.
    let run = dir.join("run_rtl_top");
    reaches_the_viewer(
        &["flow", ALU, "--rtl-top", "alu_core", "--run-dir", s(&run)],
        Some(&bin),
    );
    assert_eq!(config(&run)["DESIGN_NAME"], "alu_top");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn export_def_rejects_non_pnr_or_physical_without_touching_existing_file() {
    let dir = tmp("export_def_refused");
    let kept = dir.join("existing.def");
    let missing = dir.join("new.def");
    fs::write(&kept, "KEEP_DEF_CONTENTS").unwrap();

    for (args, expected) in [
        (
            vec!["export", ALU, "-o", s(&kept)],
            "exporting to .def requires --mode pnr",
        ),
        (
            vec!["export", ALU, "-o", s(&missing)],
            "exporting to .def requires --mode pnr",
        ),
        (vec!["export", GDS, "-o", s(&kept)], "DEF output (-o *.def)"),
        (
            vec!["export", GDS, "--mode", "pnr", "-o", s(&kept)],
            "--mode pnr",
        ),
    ] {
        let err = refused(&args, None);
        assert!(err.contains(expected), "{args:?}: {err}");
    }

    assert!(!missing.exists(), "refused DEF export created a new file");
    assert_eq!(fs::read_to_string(&kept).unwrap(), "KEEP_DEF_CONTENTS");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn export_pnr_to_def_writes_valid_def_and_roundtrips_through_load_def() {
    let dir = tmp("export_def_ok");
    for (input, out_name, expected_design) in [
        (ALU, "alu_top.def", "alu_top"),
        (YOSYS_ALU, "alu_gates.DEF", "alu_gates"),
    ] {
        let out_path = dir.join(out_name);
        let out = sililand(
            &["export", input, "--mode", "pnr", "-o", s(&out_path)],
            None,
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{input}: {stderr}");
        assert!(
            stdout.contains(expected_design) && stdout.contains("routed "),
            "{stdout}"
        );
        let def_text = fs::read_to_string(&out_path).unwrap();
        assert!(def_text.contains("VERSION 5.8 ;"));
        assert!(def_text.contains("END DESIGN"));

        let loaded = load_def(&out_path, None, PdkPreset::Sky130).unwrap();
        assert_eq!(loaded.title.as_str(), expected_design);
        assert!(!loaded.components.is_empty());
        assert!(!loaded.nets.is_empty());
    }
    fs::remove_dir_all(&dir).unwrap();
}

const MINI_LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const ALU_VG: &str = "fixtures/synopsys/alu_syn.vg";

#[test]
fn liberty_and_show_pg_help_counts_and_flag_placement() {
    for (args, expected_lib, expected_pg) in [
        (&["--help"][..], 1usize, 1usize),
        (&["schematic", "--help"], 1, 1),
        (&["pnr", "--help"], 1, 0),
        (&["layout", "--help"], 1, 1),
        (&["flow", "--help"], 1, 1),
        (&["export", "--help"], 1, 1),
    ] {
        let out = sililand(args, None);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let help = String::from_utf8_lossy(&out.stdout);
        let lib_count = help
            .lines()
            .filter(|l| l.trim_start().starts_with("--lib "))
            .count();
        let pg_count = help
            .lines()
            .filter(|l| l.trim_start().starts_with("--show-pg"))
            .count();
        assert_eq!(lib_count, expected_lib, "{args:?}: {help}");
        assert_eq!(pg_count, expected_pg, "{args:?}: {help}");
    }

    // Single-value repeatable `--lib` before positional path does not swallow the netlist.
    reaches_the_viewer(&["--lib", MINI_LIB, ALU_VG], None);
    reaches_the_viewer(&["--lib", MINI_LIB, "--show-pg", ALU_VG], None);
    reaches_the_viewer(
        &[
            "layout",
            DEF,
            "--lef",
            LEF,
            "--rtl",
            ALU_VG,
            "--lib",
            MINI_LIB,
            "--show-pg",
        ],
        None,
    );
}

#[test]
fn liberty_and_show_pg_refusal_matrix_and_export_roundtrips() {
    let dir = tmp("s1_cli");

    // Standalone physical inputs refuse --lib and --show-pg across default, schematic, pnr, layout, export.
    for (args, flag) in [
        (vec![GDS, "--lib", MINI_LIB], "--lib"),
        (vec![GDS, "--show-pg"], "--show-pg"),
        (vec!["schematic", DEF, "--lib", MINI_LIB], "--lib"),
        (vec!["schematic", DEF, "--show-pg"], "--show-pg"),
        (vec!["pnr", GDS, "--lib", MINI_LIB], "--lib"),
        (vec!["layout", GDS, "--lib", MINI_LIB], "--lib"),
        (vec!["layout", DEF, "--show-pg"], "--show-pg"),
    ] {
        let err = refused(&args, None);
        assert!(err.contains(flag), "{args:?}: {err}");
    }

    // Export refusals must neither create new files nor overwrite existing ones.
    for (args, name, flag) in [
        (vec![GDS, "--lib", MINI_LIB], "gds_lib", "--lib"),
        (vec![DEF, "--show-pg"], "def_pg", "--show-pg"),
        (
            vec![ALU_VG, "--lib", MINI_LIB, "--mode", "pnr", "--show-pg"],
            "pnr_svg_pg",
            "--show-pg",
        ),
    ] {
        let err = export_refused(&args, &dir, name);
        assert!(err.contains(flag), "{args:?}: {err}");
    }

    // Also verify `export --mode pnr --show-pg -o *.def` refuses before touching existing .def.
    let kept_def = dir.join("kept.def");
    fs::write(&kept_def, "KEEP_DEF").unwrap();
    let err = refused(
        &[
            "export",
            ALU_VG,
            "--lib",
            MINI_LIB,
            "--mode",
            "pnr",
            "--show-pg",
            "-o",
            s(&kept_def),
        ],
        None,
    );
    assert!(err.contains("--show-pg"), "{err}");
    assert_eq!(fs::read_to_string(&kept_def).unwrap(), "KEEP_DEF");

    // Script-only `flow chip.tcl --lib/--show-pg` refuses before creating `--run-dir`.
    let tcl = dir.join("chip.tcl");
    fs::write(&tcl, "# empty").unwrap();
    let run_dir = dir.join("should_not_exist");
    for flag_args in [vec!["--lib", MINI_LIB], vec!["--show-pg"]] {
        let mut args = vec!["flow", s(&tcl), "--run-dir", s(&run_dir)];
        args.extend(flag_args);
        let err = refused(&args, None);
        assert!(err.contains("without --rtl"), "{args:?}: {err}");
        assert!(
            !run_dir.exists(),
            "refused flow created {}",
            run_dir.display()
        );
    }

    // Valid exports: schematic SVG with/without --show-pg, and `--mode pnr --lib -o *.def`.
    let svg_no_pg = dir.join("alu_no_pg.svg");
    let svg_pg = dir.join("alu_pg.svg");
    for (out_path, extra) in [(&svg_no_pg, &[][..]), (&svg_pg, &["--show-pg"][..])] {
        let mut args = vec!["export", ALU_VG, "--lib", MINI_LIB, "-o", s(out_path)];
        args.extend_from_slice(extra);
        let out = sililand(&args, None);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let no_pg_text = fs::read_to_string(&svg_no_pg).unwrap();
    let pg_text = fs::read_to_string(&svg_pg).unwrap();
    assert!(no_pg_text.starts_with("<svg") && pg_text.starts_with("<svg"));
    assert!(
        pg_text.len() > no_pg_text.len(),
        "expected --show-pg SVG to contain extra PG pins/wires"
    );

    let out_def = dir.join("alu_syn.def");
    let out = sililand(
        &[
            "export",
            ALU_VG,
            "--lib",
            MINI_LIB,
            "--mode",
            "pnr",
            "-o",
            s(&out_def),
        ],
        None,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let loaded = load_def(&out_def, None, PdkPreset::Sky130).unwrap();
    assert_eq!(loaded.title.as_str(), "alu_top");
    assert!(!loaded.components.is_empty());
    assert!(
        !loaded
            .nets
            .iter()
            .any(|n| n.net_name == "VDD" || n.net_name == "VSS"),
        "P&R DEF export should exclude supply nets"
    );

    fs::remove_dir_all(&dir).unwrap();
}

const ALU_TIMING: &str = "fixtures/synopsys/alu_timing.rpt";
const ALU_SDC: &str = "fixtures/synopsys/alu.sdc";
const ALU_SDF: &str = "fixtures/synopsys/alu.sdf";

#[test]
fn sta_flags_help_counts_and_placement() {
    for (args, expected) in [
        (&["--help"][..], 1usize),
        (&["schematic", "--help"], 1),
        (&["layout", "--help"], 1),
        (&["export", "--help"], 1),
        (&["pnr", "--help"], 0),
        (&["flow", "--help"], 0),
    ] {
        let out = sililand(args, None);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let help = String::from_utf8_lossy(&out.stdout);
        for flag in ["--timing ", "--sdc ", "--sdf "] {
            let count = help
                .lines()
                .filter(|l| l.trim_start().starts_with(flag))
                .count();
            assert_eq!(count, expected, "{args:?} {flag}: {help}");
        }
    }

    reaches_the_viewer(&["--timing", ALU_TIMING, "--lib", MINI_LIB, ALU_VG], None);
    reaches_the_viewer(
        &[
            "schematic",
            "--timing",
            ALU_TIMING,
            "--sdc",
            ALU_SDC,
            "--sdf",
            ALU_SDF,
            "--lib",
            MINI_LIB,
            ALU_VG,
        ],
        None,
    );
    reaches_the_viewer(
        &[
            "layout", DEF, "--lef", LEF, "--rtl", ALU_VG, "--lib", MINI_LIB, "--timing",
            ALU_TIMING, "--sdc", ALU_SDC, "--sdf", ALU_SDF,
        ],
        None,
    );
    reaches_the_viewer(&["layout", DEF, "--lef", LEF, "--timing", ALU_TIMING], None);
}

#[test]
fn sta_export_refuses_pnr_mode_and_invalid_inputs_before_writing() {
    let dir = tmp("s2_cli");

    for (flag, file, name) in [
        ("--timing", ALU_TIMING, "pnr_timing"),
        ("--sdc", ALU_SDC, "pnr_sdc"),
        ("--sdf", ALU_SDF, "pnr_sdf"),
    ] {
        // `--mode pnr` SVG refusal leaves new file absent and existing file untouched.
        let err = export_refused(&[ALU_VG, "--mode", "pnr", flag, file], &dir, name);
        assert!(err.contains(flag) && err.contains("--mode pnr"), "{err}");

        // `--mode pnr` DEF / .DEF refusal gives the DEF explanation and preserves existing file.
        for ext in ["def", "DEF"] {
            let kept = dir.join(format!("{name}_kept.{ext}"));
            let missing = dir.join(format!("{name}_new.{ext}"));
            fs::write(&kept, "KEEP_DEF").unwrap();
            for out_path in [&missing, &kept] {
                let err = refused(
                    &[
                        "export",
                        ALU_VG,
                        "--mode",
                        "pnr",
                        flag,
                        file,
                        "-o",
                        s(out_path),
                    ],
                    None,
                );
                assert!(
                    err.contains(flag) && err.contains("DEF output (-o *.def)"),
                    "{err}"
                );
            }
            assert!(!missing.exists());
            assert_eq!(fs::read_to_string(&kept).unwrap(), "KEEP_DEF");
        }
    }

    // Invalid STA files fail cleanly without touching existing `-o` output.
    let err = export_refused(&[ALU_VG, "--timing", ALU], &dir, "bad_timing");
    assert!(err.contains("no complete timing paths"), "{err}");
    let err = export_refused(&[ALU_VG, "--sdc", ALU], &dir, "bad_sdc");
    assert!(err.contains("no supported SDC constraints"), "{err}");
    let err = export_refused(&[ALU_VG, "--sdf", ALU], &dir, "bad_sdf");
    assert!(err.contains("DELAYFILE"), "{err}");

    fs::remove_dir_all(&dir).unwrap();
}

const ALU_OAS: &str = "fixtures/synopsys/alu_top.oas";
const ALU_DRC: &str = "fixtures/synopsys/alu_drc.rve";
const MINI_MAP: &str = "fixtures/synopsys/mini_pdk.map";
const FC_TCL: &str = "fixtures/synopsys/fc_flow.tcl";

#[test]
fn oasis_opens_exports_and_protects_source_from_overwrite() {
    let dir = tmp("s4_oasis_cli");

    // Default open, `layout`, and `export` auto-detect both `.oas` and `.OASIS`.
    let upper = dir.join("chip.OASIS");
    fs::copy(root().join(ALU_OAS), &upper).unwrap();
    for path in [ALU_OAS, s(&upper)] {
        reaches_the_viewer(&[path], None);
        reaches_the_viewer(&["layout", path, "--layer-map", MINI_MAP], None);
    }

    let svg = dir.join("alu_oasis.svg");
    let out = sililand(
        &["export", s(&upper), "--layer-map", MINI_MAP, "-o", s(&svg)],
        None,
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.starts_with("Exported alu_top to "), "{stdout}");
    assert!(fs::read_to_string(&svg).unwrap().starts_with("<svg"));

    // `-o *.oas` / `-o *.OASIS` MUST be refused before File::create so source OASIS is untouched.
    let kept_bytes = fs::read(&upper).unwrap();
    let new_oas = dir.join("should_not_exist.oas");
    for out_path in [&upper, &new_oas] {
        let err = refused(&["export", s(&upper), "-o", s(out_path)], None);
        assert!(err.contains("exporting to OASIS"), "{err}");
    }
    assert!(!new_oas.exists());
    assert_eq!(fs::read(&upper).unwrap(), kept_bytes);

    // Verilog-only flags are rejected on `.oas` just like `.gds`/`.def`.
    for (args, flag) in [
        (vec![ALU_OAS, "--lib", MINI_LIB], "--lib"),
        (vec![ALU_OAS, "--show-pg"], "--show-pg"),
        (vec![ALU_OAS, "--watch"], "--watch"),
        (vec!["pnr", ALU_OAS], "sililand pnr"),
    ] {
        let err = refused(&args, None);
        assert!(
            err.contains(flag) && err.contains("GDSII/DEF/OASIS"),
            "{err}"
        );
    }
    let err = export_refused(&[ALU_OAS, "--mode", "pnr"], &dir, "oas_pnr");
    assert!(
        err.contains("--mode pnr") && err.contains("GDSII/DEF/OASIS"),
        "{err}"
    );

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn drc_flag_help_placement_and_refusals() {
    for (args, expected) in [
        (&["--help"][..], 0usize),
        (&["schematic", "--help"], 0),
        (&["pnr", "--help"], 0),
        (&["flow", "--help"], 0),
        (&["layout", "--help"], 1),
        (&["export", "--help"], 1),
    ] {
        let out = sililand(args, None);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let help = String::from_utf8_lossy(&out.stdout);
        let count = help
            .lines()
            .filter(|l| l.trim_start().starts_with("--drc "))
            .count();
        assert_eq!(count, expected, "{args:?}: {help}");
    }

    let dir = tmp("s4_drc_cli");

    // Valid `--drc` works on `layout` (DEF and OASIS) and `export`.
    reaches_the_viewer(
        &["layout", ALU_OAS, "--layer-map", MINI_MAP, "--drc", ALU_DRC],
        None,
    );
    reaches_the_viewer(&["layout", DEF, "--lef", LEF, "--drc", ALU_DRC], None);

    let svg = dir.join("alu_drc.svg");
    let out = sililand(
        &[
            "export",
            ALU_OAS,
            "--layer-map",
            MINI_MAP,
            "--drc",
            ALU_DRC,
            "-o",
            s(&svg),
        ],
        None,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let svg_text = fs::read_to_string(&svg).unwrap();
    assert!(svg_text.contains("id=\"layer-drc\""), "missing DRC group");
    assert!(
        svg_text.contains("200.000,-240.000 260.000,-240.000")
            && svg_text.contains("260.000,-241.000 200.000,-241.000"),
        "expected M1.S.1 edge marker coordinates in SVG"
    );

    // RTL / Yosys JSON `--drc` and malformed `--drc` are refused before File::create.
    let err = export_refused(&[ALU_VG, "--drc", ALU_DRC], &dir, "rtl_drc");
    assert!(
        err.contains("--drc does not apply to Verilog or Yosys JSON input"),
        "{err}"
    );
    let err = export_refused(&[YOSYS_ALU, "--drc", ALU_DRC], &dir, "json_drc");
    assert!(
        err.contains("--drc does not apply to Verilog or Yosys JSON input"),
        "{err}"
    );
    let bad_drc = dir.join("broken.rve");
    fs::write(&bad_drc, "alu_top 1000\nM1.S.1\n1 1 0\ne 1 2\n100 200\n").unwrap();
    let err = export_refused(&[ALU_OAS, "--drc", s(&bad_drc)], &dir, "bad_drc");
    assert!(err.contains("broken.rve"), "{err}");

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn synopsys_flow_tool_aliases_and_refusals() {
    let dir = tmp("s4_flow_cli");
    let empty_bin = dir.join("empty_bin");
    fs::create_dir_all(&empty_bin).unwrap();

    for (flag_val, expected_exe) in [
        ("fc_shell", "fc_shell"),
        ("fc-shell", "fc_shell"),
        ("synopsys", "fc_shell"),
        ("icc2_shell", "icc2_shell"),
        ("icc2-shell", "icc2_shell"),
        ("dc_shell", "dc_shell"),
        ("dc-shell", "dc_shell"),
    ] {
        let run = dir.join(format!("run_{flag_val}"));
        let err = refused(
            &["flow", "--tool", flag_val, FC_TCL, "--run-dir", s(&run)],
            Some(&empty_bin),
        );
        assert!(
            err.contains(&format!("`{expected_exe}` was not found on PATH")),
            "{flag_val}: {err}"
        );
    }

    // Non-.tcl input with Synopsys tool is refused before creating --run-dir.
    let run = dir.join("run_bad_input");
    let err = refused(
        &["flow", "--tool", "fc_shell", ALU, "--run-dir", s(&run)],
        Some(&empty_bin),
    );
    assert!(err.contains("fc_shell cannot run"), "{err}");
    assert!(!run.exists());

    fs::remove_dir_all(&dir).unwrap();
}

const ALU_VCD: &str = "fixtures/synopsys/alu_sim.vcd";

#[test]
fn vcd_flags_help_placement_refusals_and_export() {
    for (args, expected_vcd, expected_time) in [
        (&["--help"][..], 1usize, 0usize),
        (&["schematic", "--help"], 1, 0),
        (&["layout", "--help"], 1, 0),
        (&["export", "--help"], 1, 1),
        (&["pnr", "--help"], 0, 0),
        (&["flow", "--help"], 0, 0),
    ] {
        let out = sililand(args, None);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let help = String::from_utf8_lossy(&out.stdout);
        for (flag, expected) in [("--vcd ", expected_vcd), ("--vcd-time ", expected_time)] {
            let count = help
                .lines()
                .filter(|l| l.trim_start().starts_with(flag))
                .count();
            assert_eq!(count, expected, "{args:?} {flag}: {help}");
        }
    }

    reaches_the_viewer(&[ALU, "--vcd", ALU_VCD], None);
    reaches_the_viewer(
        &["schematic", ALU_VG, "--lib", MINI_LIB, "--vcd", ALU_VCD],
        None,
    );
    reaches_the_viewer(
        &[
            "layout", DEF, "--lef", LEF, "--rtl", ALU_VG, "--lib", MINI_LIB, "--vcd", ALU_VCD,
        ],
        None,
    );

    let dir = tmp("l2_vcd_cli");

    // Refusals across default, layout, and export (never touch `-o` output).
    for (args, expected) in [
        (
            vec!["layout", DEF, "--lef", LEF, "--vcd", ALU_VCD],
            "without --rtl",
        ),
        (vec![GDS, "--vcd", ALU_VCD], "GDSII/DEF/OASIS"),
        (vec![ALU_OAS, "--vcd", ALU_VCD], "GDSII/DEF/OASIS"),
    ] {
        let err = refused(&args, None);
        assert!(err.contains(expected), "{args:?}: {err}");
    }

    for (args, name, expected) in [
        (
            vec![ALU, "--vcd-time", "10"],
            "time_no_vcd",
            "--vcd-time requires --vcd",
        ),
        (
            vec![ALU, "--mode", "pnr", "--vcd", ALU_VCD],
            "pnr_vcd",
            "--mode pnr",
        ),
        (
            vec![GDS, "--vcd", ALU_VCD],
            "gds_vcd",
            "--vcd does not apply",
        ),
    ] {
        let err = export_refused(&args, &dir, name);
        assert!(err.contains(expected), "{args:?}: {err}");
    }

    let kept_def = dir.join("kept_vcd.def");
    fs::write(&kept_def, "KEEP_DEF").unwrap();
    let err = refused(
        &[
            "export",
            ALU,
            "--mode",
            "pnr",
            "--vcd",
            ALU_VCD,
            "-o",
            s(&kept_def),
        ],
        None,
    );
    assert!(err.contains("--vcd"), "{err}");
    assert_eq!(fs::read_to_string(&kept_def).unwrap(), "KEEP_DEF");

    // Valid SVG export with `--vcd` + `--vcd-time 150`.
    let out_svg = dir.join("alu_vcd_150.svg");
    let out = sililand(
        &[
            "export",
            ALU,
            "--vcd",
            ALU_VCD,
            "--vcd-time",
            "150",
            "-o",
            s(&out_svg),
        ],
        None,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let svg = fs::read_to_string(&out_svg).unwrap();
    assert!(
        svg.contains("id=\"layer-waveform\""),
        "missing waveform layer"
    );
    assert!(
        svg.contains("=0x2A"),
        "expected #150 result_out=0x2A in SVG"
    );

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn lef_and_infer_pins_help_counts_refusals_and_matrix() {
    for (args, lef, infer) in [
        (&["--help"][..], 1usize, 1usize),
        (&["schematic", "--help"], 1, 1),
        (&["pnr", "--help"], 0, 1),
        (&["layout", "--help"], 1, 1),
        (&["flow", "--help"], 1, 1),
        (&["export", "--help"], 1, 1),
    ] {
        let out = sililand(args, None);
        let help = String::from_utf8_lossy(&out.stdout);
        let count = |flag: &str| {
            let lines = help.lines().map(str::trim_start);
            lines.filter(|l| l.starts_with(flag)).count()
        };
        assert_eq!(
            (count("--lef "), count("--infer-pins")),
            (lef, infer),
            "{args:?}: {help}"
        );
    }

    let dir = tmp("lef_infer");
    let tcl = dir.join("chip.tcl");
    fs::write(&tcl, "exit\n").unwrap();
    for (args, flag, why) in [
        (vec![GDS, "--lef", LEF], "--lef", "only a DEF reads LEF"),
        (vec![GDS, "--infer-pins"], "--infer-pins", "to the layout"),
        (
            vec!["pnr", DEF, "--infer-pins"],
            "--infer-pins",
            "to the layout",
        ),
        (
            vec!["layout", DEF, "--infer-pins"],
            "--infer-pins",
            "without --rtl",
        ),
        (
            vec!["flow", s(&tcl), "--infer-pins"],
            "--infer-pins",
            "without --rtl",
        ),
    ] {
        let err = refused(&args, Some(&dir));
        assert!(err.contains(flag) && err.contains(why), "{args:?}: {err}");
    }
    for (args, name, why) in [
        (
            vec![ALU_VG, "--mode", "pnr", "--infer-pins"],
            "pnr_infer",
            "with --mode pnr",
        ),
        (vec![GDS, "--infer-pins"], "gds_infer", "GDSII/DEF"),
    ] {
        let err = export_refused(&args, &dir, name);
        assert!(
            err.contains("--infer-pins does not apply") && err.contains(why),
            "{err}"
        );
    }

    // Repeatable single-value `--lef` before the netlist, with --watch reloading through it.
    let alu_lef = [
        "--lef",
        LEF,
        "--lef",
        LEF,
        ALU_VG,
        "--lib",
        MINI_LIB,
        "--infer-pins",
    ];
    reaches_the_viewer(&alu_lef, None);
    reaches_the_viewer(&[&alu_lef[..], &["--watch"]].concat(), None);
    reaches_the_viewer(&["schematic", ALU_VG, "--infer-pins"], None);
    reaches_the_viewer(&[DEF, "--lef", LEF], None);
    for layout in [DEF, GDS] {
        let rtl = ["--rtl", ALU_VG, "--lib", MINI_LIB, "--infer-pins"];
        reaches_the_viewer(
            &[&["layout", layout, "--lef", LEF][..], &rtl].concat(),
            None,
        );
    }
    reaches_the_viewer(&["pnr", ALU_VG, "--lib", MINI_LIB, "--infer-pins"], None);
    let run = dir.join("run");
    let args = [
        "flow",
        s(&tcl),
        "--rtl",
        ALU,
        "--infer-pins",
        "--run-dir",
        s(&run),
    ];
    let err = refused(&args, Some(&dir));
    assert!(err.contains("`openroad` was not found on PATH"), "{err}");

    // `export` reads `--lef` for a schematic.
    let svg = dir.join("alu.svg");
    let args = [
        ALU_VG,
        "--lib",
        MINI_LIB,
        "--lef",
        LEF,
        "--infer-pins",
        "-o",
        s(&svg),
    ];
    let out = sililand(&[&["export"][..], &args].concat(), None);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(fs::read_to_string(&svg).unwrap().starts_with("<svg"));
    fs::remove_dir_all(&dir).unwrap();
}

const ALU_SP: &str = "fixtures/synopsys/alu_path.sp";
const ALU_SPEF: &str = "fixtures/synopsys/alu.spef";

#[test]
fn spice_flag_help_placement_and_refusals() {
    for (args, spice, cut) in [
        (&["--help"][..], 1usize, 0usize),
        (&["schematic", "--help"], 1, 0),
        (&["layout", "--help"], 1, 0),
        (&["export", "--help"], 1, 0),
        (&["query", "--help"], 0, 1),
        (&["pnr", "--help"], 0, 0),
        (&["flow", "--help"], 0, 0),
    ] {
        let out = sililand(args, None);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let help = String::from_utf8_lossy(&out.stdout);
        let count = |flag: &str| {
            let lines = help.lines().map(str::trim_start);
            lines.filter(|l| l.starts_with(flag)).count()
        };
        assert_eq!(
            (count("--spice "), count("--spice-cut ")),
            (spice, cut),
            "{args:?}: {help}"
        );
    }

    // Refused before anything is read: the deck named does not exist.
    let gone = "fixtures/synopsys/gone.sp";
    for (args, why) in [
        (vec![GDS, "--spice", gone], "to the layout"),
        (vec!["schematic", DEF, "--spice", gone], "to the layout"),
        (vec![ALU_OAS, "--spice", gone], "to the layout"),
        (
            vec!["layout", DEF, "--lef", LEF, "--spice", gone],
            "without --rtl",
        ),
    ] {
        let err = refused(&args, None);
        assert!(
            err.contains("--spice does not apply") && err.contains(why),
            "{args:?}: {err}"
        );
    }

    reaches_the_viewer(&[ALU_VG, "--lib", MINI_LIB, "--spice", ALU_SP], None);
    reaches_the_viewer(
        &[
            "schematic",
            ALU_VG,
            "--lib",
            MINI_LIB,
            "--spice",
            ALU_SP,
            "--spef",
            ALU_SPEF,
        ],
        None,
    );
    reaches_the_viewer(
        &[
            "layout", DEF, "--lef", LEF, "--rtl", ALU_VG, "--lib", MINI_LIB, "--spice", ALU_SP,
        ],
        None,
    );
}
