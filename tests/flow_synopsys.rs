//! Synopsys Tcl shells (`fc_shell`, `icc2_shell`, `dc_shell`) through the
//! public `FlowRun`: one fake shell, compiled with `rustc` and copied under
//! each name, follows its `-f` script and publishes stage files into
//! `$SILILAND_RUN_DIR` through `.tmp` names.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sililand::phys::{FlowConfig, FlowEvent, FlowRun, FlowTool, PdkPreset};

const SHELLS: [FlowTool; 3] = [FlowTool::FcShell, FlowTool::Icc2Shell, FlowTool::DcShell];

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

/// A new, empty directory for one test.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_synopsys_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// `path` canonical as the tool is given it: without the `\\?\` prefix.
fn plain(path: &Path) -> String {
    let path = path.canonicalize().unwrap().display().to_string();
    path.strip_prefix(r"\\?\")
        .map_or(path.clone(), str::to_string)
}

/// Records its arguments and `$SILILAND_RUN_DIR` in the run folder, then
/// follows the script after `-f`: `put NAME FROM` copies FROM to a `.tmp`
/// name in the run folder and renames it to NAME.
const FAKE_SHELL: &str = r#"
use std::{env, fs, path::PathBuf};
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let script = &args[args.iter().position(|a| a == "-f").unwrap() + 1];
    let run = PathBuf::from(env::var_os("SILILAND_RUN_DIR").unwrap());
    fs::write(run.join("args"), args.join("\n")).unwrap();
    fs::write(run.join("run_dir"), run.to_str().unwrap()).unwrap();
    for line in fs::read_to_string(script).unwrap().lines() {
        if let Some((name, from)) = line.strip_prefix("put ").and_then(|l| l.split_once(' ')) {
            let to = run.join(name);
            let tmp = to.with_extension("tmp");
            fs::copy(from, &tmp).unwrap();
            fs::rename(&tmp, &to).unwrap();
        }
    }
}
"#;

/// The fake shell in `bin` under every Synopsys name (`.exe` on Windows,
/// where `Command::new(name)` finds an `.exe` on PATH, not a script).
fn fake_shells(bin: &Path) {
    fs::create_dir_all(bin).unwrap();
    let exe = |tool: FlowTool| bin.join(format!("{}{}", tool.exe(), std::env::consts::EXE_SUFFIX));
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut rustc = Command::new(rustc)
        .args(["--edition=2021", "--crate-name", "fake_shell", "-o"])
        .arg(exe(FlowTool::FcShell))
        .arg("-")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    rustc
        .stdin
        .take()
        .unwrap()
        .write_all(FAKE_SHELL.as_bytes())
        .unwrap();
    assert!(rustc.wait().unwrap().success(), "compiling the fake shell");
    for tool in [FlowTool::Icc2Shell, FlowTool::DcShell] {
        fs::copy(exe(FlowTool::FcShell), exe(tool)).unwrap();
    }
}

fn config(tool: FlowTool, input: PathBuf, run: &Path, bin: &Path) -> FlowConfig {
    FlowConfig {
        tool,
        inputs: vec![input],
        top: None,
        include_dirs: Vec::new(),
        defines: Vec::new(),
        run_dir: Some(run.to_path_buf()),
        lef: vec![fixture("layout/alu_sky130.lef")],
        pdk: PdkPreset::Sky130,
        librelane_pdk: None,
        extra_args: Vec::new(),
        layer_stack: None,
        path_env: Some(bin.as_os_str().to_owned()),
    }
}

/// Every event of a run: each stage's label, then `Done` or why it failed.
fn events(config: FlowConfig) -> Vec<String> {
    let run = FlowRun::start(config).unwrap();
    run.events
        .iter()
        .map(|e| match e {
            FlowEvent::Stage(s) => s.stage.label().to_string(),
            FlowEvent::Done => "Done".to_string(),
            FlowEvent::Failed(err) => err,
        })
        .collect()
}

/// Why `FlowRun::start` refused `config`.
fn refusal(config: FlowConfig) -> String {
    match FlowRun::start(config) {
        Ok(_) => panic!("the run started"),
        Err(err) => format!("{err:#}"),
    }
}

#[test]
fn synopsys_shells_get_extra_args_then_dash_f_and_stream_def_and_gds_stages() {
    let dir = tmp("stream");
    let bin = dir.join("bin");
    fake_shells(&bin);
    let (def, gds) = (
        fixture("synopsys/alu_icc2.def"),
        fixture("layout/sample_chip.gds"),
    );
    let tcl = dir.join("flow.tcl");
    fs::write(
        &tcl,
        format!(
            "put floorplan.def {0}\nput route.def {0}\nput alu_top.gds {1}\nexit\n",
            def.display(),
            gds.display()
        ),
    )
    .unwrap();
    // Shell flags, LibreLane's run-folder and container options among them,
    // reach the shell as they are.
    let extra = [
        "-no_gui",
        "-x",
        "set sh_continue_on_error true",
        "--overwrite",
        "--dockerized",
    ];
    for tool in SHELLS {
        let run = dir.join(tool.exe());
        let mut cfg = config(tool, tcl.clone(), &run, &bin);
        cfg.extra_args = extra.map(String::from).to_vec();
        assert_eq!(
            events(cfg),
            ["Floorplan", "Route", "GDS", "Done"],
            "{}",
            tool.exe()
        );
        let read = |f: &str| fs::read_to_string(run.join(f)).unwrap();
        let mut args = extra.map(String::from).to_vec();
        args.extend(["-f".to_string(), plain(&tcl)]);
        assert_eq!(read("args"), args.join("\n"), "{}", tool.exe());
        assert_eq!(read("run_dir"), plain(&run), "{}", tool.exe());
    }
}

#[test]
fn a_missing_synopsys_shell_is_named_with_its_product() {
    let dir = tmp("missing");
    let empty = dir.join("empty_bin");
    fs::create_dir_all(&empty).unwrap();
    let tcl = dir.join("flow.tcl");
    fs::write(&tcl, "exit\n").unwrap();
    for (tool, product) in
        SHELLS
            .into_iter()
            .zip(["Fusion Compiler", "IC Compiler II", "Design Compiler"])
    {
        let err = refusal(config(tool, tcl.clone(), &dir.join(tool.exe()), &empty));
        let missing = format!("`{}` was not found on PATH", tool.exe());
        assert!(
            err.contains(&missing) && err.contains(product) && !err.contains("sililand pnr"),
            "{err}"
        );
    }
}

#[test]
fn synopsys_shells_refuse_anything_but_one_tcl_script() {
    let dir = tmp("not_tcl");
    let json = dir.join("config.json");
    fs::write(&json, "{}").unwrap();
    let run = dir.join("run");
    for tool in SHELLS {
        for input in [fixture("verilog/02_alu_hier.v"), json.clone()] {
            let err = refusal(config(tool, input, &run, &dir));
            assert!(err.contains(&format!("{} cannot run", tool.exe())), "{err}");
        }
    }
    assert!(!run.exists(), "refused before the run folder is made");
}

#[test]
fn dc_shell_writing_only_a_netlist_ends_without_a_stage_output() {
    let dir = tmp("netlist");
    let bin = dir.join("bin");
    fake_shells(&bin);
    let tcl = dir.join("syn.tcl");
    let vg = fixture("synopsys/alu_syn.vg");
    fs::write(&tcl, format!("put alu_syn.vg {}\nexit\n", vg.display())).unwrap();
    let run = dir.join("run");
    let events = events(config(FlowTool::DcShell, tcl, &run, &bin));
    assert!(run.join("alu_syn.vg").is_file(), "the shell ran");
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(
        events[0].contains("dc_shell finished without a stage output")
            && events[0].contains("route.def or a .gds/.oas")
            && events[0].contains("$SILILAND_RUN_DIR"),
        "{events:?}"
    );
}
