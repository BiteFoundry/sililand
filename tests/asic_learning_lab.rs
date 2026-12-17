//! All-in-One ASIC Learning Lab end-to-end integration tests across Phases S1–S4.
//!
//! Covers all 12 owned files in `fixtures/synopsys/` plus the shared
//! `fixtures/layout/alu_sky130.lef`:
//! 1. `alu_syn.vg` + `mini_stdcell.lib` <-> `alu_icc2.def` + `alu_sky130.lef` + `mini_pdk.tf`
//!    + `alu.sdc` / `alu_timing.rpt` / `alu.sdf` / `alu.spef` / `alu_drc.rve` alignment.
//! 2. `alu_top.oas` + `mini_pdk.map` + `alu_drc.rve` tapeout geometry & coordinates.
//! 3. Full-flag CLI reachability + headless `TestBackend` 4-overlay coexistence
//!    (`show_pg` + STA + SPEF + DRC), jump/undo (`)` / `z`), and `V` toggle.
//! 4. `alu_top.oas` + `mini_pdk.map` + `alu_drc.rve` SVG export with real marker coordinates.
//! 5. Mock `fc_shell` running `fc_flow.tcl` streaming `.def` + real `alu_top.oas` through `FlowRun`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::DesignRef;
use sililand::phys::{
    CellRef, CrossProbeMap, DrcGeom, FlowConfig, FlowEvent, FlowRun, FlowStage, FlowTool,
    PdkPreset, PdkStack, PhysGeom, PhysRef, PhysShape, load_def_with_stack, load_drc, load_lef,
    load_oasis_with_stack, load_spef,
};
use sililand::render::{BoxSurface, TerminalCaps};
use sililand::scene::{Aabb, LayerId, Point};
use sililand::sta::StaBundle;
use sililand::tui::{App, Focus, LoadConfig, ViewerOptions};

const SYNOPSYS_FIXTURES: [&str; 12] = [
    // S1
    "fixtures/synopsys/mini_stdcell.lib",
    "fixtures/synopsys/alu_syn.vg",
    // S2
    "fixtures/synopsys/alu_timing.rpt",
    "fixtures/synopsys/alu.sdc",
    "fixtures/synopsys/alu.sdf",
    // S3
    "fixtures/synopsys/mini_pdk.tf",
    "fixtures/synopsys/mini_pdk.map",
    "fixtures/synopsys/alu_icc2.def",
    "fixtures/synopsys/alu.spef",
    // S4
    "fixtures/synopsys/alu_top.oas",
    "fixtures/synopsys/alu_drc.rve",
    "fixtures/synopsys/fc_flow.tcl",
];

const ALU_LEF: &str = "fixtures/layout/alu_sky130.lef";
const MINI_LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const ALU_VG: &str = "fixtures/synopsys/alu_syn.vg";
const ALU_TIMING: &str = "fixtures/synopsys/alu_timing.rpt";
const ALU_SDC: &str = "fixtures/synopsys/alu.sdc";
const ALU_SDF: &str = "fixtures/synopsys/alu.sdf";
const MINI_TF: &str = "fixtures/synopsys/mini_pdk.tf";
const MINI_MAP: &str = "fixtures/synopsys/mini_pdk.map";
const ALU_DEF: &str = "fixtures/synopsys/alu_icc2.def";
const ALU_SPEF: &str = "fixtures/synopsys/alu.spef";
const ALU_OAS: &str = "fixtures/synopsys/alu_top.oas";
const ALU_DRC: &str = "fixtures/synopsys/alu_drc.rve";
const FC_TCL: &str = "fixtures/synopsys/fc_flow.tcl";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(rel: &str) -> PathBuf {
    root().join(rel)
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_lab_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .env_remove("TMUX")
        .output()
        .unwrap()
}

fn press(app: &mut App, c: char) {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
}

fn group_body<'a>(svg: &'a str, id: &str) -> Option<&'a str> {
    let open = format!("id=\"{id}\"");
    let start = svg.find(&open)?;
    let rest = &svg[start..];
    let end = rest.find("</g>")?;
    Some(&rest[..end])
}

#[test]
fn lab_def_full_stack_alignment_across_s1_s2_s3_s4() {
    for rel in SYNOPSYS_FIXTURES.iter().copied().chain([ALU_LEF]) {
        assert!(fixture(rel).is_file(), "missing learning lab file: {rel}");
    }

    let design = LoadConfig {
        paths: vec![fixture(ALU_VG)],
        lib: vec![fixture(MINI_LIB)],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let top_id = design.primary_top().unwrap();
    let top = design.module(top_id);
    assert_eq!(top.name.as_str(), "alu_top");
    assert!(design.cell_lib.is_some());

    let stack = PdkStack::from_layer_map_file(&fixture(MINI_TF)).unwrap();
    let lef = load_lef(&[fixture(ALU_LEF)]).unwrap();
    let phys = load_def_with_stack(&fixture(ALU_DEF), Some(&lef), &stack).unwrap();
    assert_eq!(phys.title.as_str(), "alu_top");

    let xprobe = CrossProbeMap::build(&design, top_id, &phys);

    // Instance cross-probe: escaped DEF `u_alu/u_add\/0` unescapes and matches `u_alu/u_add/0` in alu_syn.vg.
    let add_comp_idx = phys
        .components
        .iter()
        .position(|c| c.inst_name == r"u_alu/u_add\/0")
        .expect("alu_icc2.def should contain escaped u_alu/u_add\\/0");
    let resolved_inst = xprobe.resolve(PhysRef::Component(add_comp_idx as u32));
    match resolved_inst {
        DesignRef::Instance(mid, iid) => {
            assert_eq!(mid, top_id);
            assert_eq!(top.instance(iid).name.as_str(), "u_alu/u_add/0");
        }
        other => panic!("expected Instance match, got {other:?}"),
    }

    // Net cross-probe: escaped DEF `alu_result\[0\]` maps back to `alu_result` bus in alu_syn.vg.
    let res_net_idx = phys
        .nets
        .iter()
        .position(|n| n.net_name == r"alu_result\[0\]")
        .expect("alu_icc2.def should contain escaped alu_result\\[0\\]");
    let resolved_net = xprobe.resolve(PhysRef::Net(res_net_idx as u32));
    match resolved_net {
        DesignRef::Net(mid, nid) => {
            assert_eq!(mid, top_id);
            assert_eq!(top.net(nid).name.as_str(), "alu_result");
        }
        other => panic!("expected Net match, got {other:?}"),
    }

    // S2 STA bundle: SDC clocks + PrimeTime timing paths + IEEE 1497 SDF delays.
    let sta = StaBundle::load(
        Some(&fixture(ALU_TIMING)),
        Some(&fixture(ALU_SDC)),
        Some(&fixture(ALU_SDF)),
    )
    .unwrap();
    assert!(!sta.sdc.as_ref().unwrap().clocks.is_empty());
    assert!(!sta.timing.as_ref().unwrap().paths.is_empty());
    assert!(!sta.sdf.as_ref().unwrap().cells.is_empty());

    // S3 SPEF parasitics.
    let spef = load_spef(&fixture(ALU_SPEF)).unwrap();
    assert!(!spef.nets.is_empty());
    assert!(spef.nets.iter().any(|n| n.total_cap_ff > 0.0));

    // S4 DRC report: 4 rules, 4 violations, all strictly within alu_top die (0..80, 0..50) um.
    let drc = load_drc(&fixture(ALU_DRC)).unwrap();
    assert_eq!(drc.cell_name.as_str(), "alu_top");
    assert_eq!(drc.rules.len(), 4);
    assert_eq!(drc.violations.len(), 4);
    assert!(matches!(&drc.violations[0].geom, DrcGeom::Edges(e) if e.len() == 2));
    let die = Aabb::new(0.0, 0.0, 80.0, 50.0);
    for v in &drc.violations {
        assert!(
            v.bbox_um.min_x >= die.min_x
                && v.bbox_um.min_y >= die.min_y
                && v.bbox_um.max_x <= die.max_x
                && v.bbox_um.max_y <= die.max_y,
            "DRC violation {:?} outside die {:?}",
            v.bbox_um,
            die
        );
    }
}

#[test]
fn lab_oasis_tapeout_geometry_and_drc_coordinates() {
    let stack = PdkStack::from_layer_map_file(&fixture(MINI_MAP)).unwrap();
    let phys = load_oasis_with_stack(&fixture(ALU_OAS), None, &stack).unwrap();
    assert_eq!(phys.title.as_str(), "alu_top");

    let top = &phys.cells[phys.top_cell];
    let shapes: Vec<PhysShape> = top.shapes().map(|s| s.into_owned()).collect();
    let refs: Vec<CellRef> = top.decoded_refs(&phys.cells).collect();
    let die = Aabb::new(0.0, 0.0, 80.0, 50.0);
    let layer_name = |id: LayerId| {
        phys.layers
            .iter()
            .find(|l| l.id == id)
            .expect("shape layer should exist")
            .name
            .as_str()
    };

    // Explicit prBoundary (235:4) rectangle matching alu_icc2.def DIEAREA.
    let prb: Vec<&PhysGeom> = shapes
        .iter()
        .filter(|s| layer_name(s.layer) == "prBoundary")
        .map(|s| &s.geom)
        .collect();
    assert_eq!(prb, [&PhysGeom::Rect(die)]);

    // Representative met1 (68:20) wiring + labels (68:5); each wire is one
    // horizontal segment, so a Rect.
    let met1_wires = shapes
        .iter()
        .filter(|s| layer_name(s.layer) == "met1" && matches!(s.geom, PhysGeom::Rect(_)))
        .count();
    assert_eq!(met1_wires, 11);
    let met1_labels: Vec<&str> = shapes
        .iter()
        .filter(|s| layer_name(s.layer) == "met1")
        .filter_map(|s| match &s.geom {
            PhysGeom::Label(l) => Some(l.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(met1_labels, ["clk", "instr", "alu_result[0]", "zero_flag"]);

    // Lazy ArrayGrid row array + rotated/magnified placements.
    let array_ref = refs
        .iter()
        .find(|r| r.cols() == 30 && r.rows() == 6)
        .expect("alu_top.oas should keep a 30x6 ArrayGrid placement");
    assert!((array_ref.origin.x - 2.0).abs() < 1e-6 && (array_ref.origin.y - 32.0).abs() < 1e-6);
    assert!(
        refs.iter()
            .any(|r| (r.angle_deg - 90.0).abs() < 1e-6 && r.reflect_x)
    );
    assert!(refs.iter().any(|r| (r.mag - 2.0).abs() < 1e-6));

    // All 4 DRC violations sit inside the explicit prBoundary die rectangle.
    let drc = load_drc(&fixture(ALU_DRC)).unwrap();
    for v in &drc.violations {
        assert!(
            v.bbox_um.min_x >= die.min_x
                && v.bbox_um.min_y >= die.min_y
                && v.bbox_um.max_x <= die.max_x
                && v.bbox_um.max_y <= die.max_y
        );
    }
}

#[test]
fn lab_full_flag_cli_and_headless_four_overlay_coexistence() {
    // 1. Full-flag CLI invocation (S1 + S2 + S3 + S4) loads every file and stops only at Kitty.
    let out = run_cli(&[
        "layout",
        ALU_DEF,
        "--lef",
        ALU_LEF,
        "--layer-map",
        MINI_TF,
        "--rtl",
        ALU_VG,
        "--lib",
        MINI_LIB,
        "--show-pg",
        "--timing",
        ALU_TIMING,
        "--sdc",
        ALU_SDC,
        "--sdf",
        ALU_SDF,
        "--spef",
        ALU_SPEF,
        "--drc",
        ALU_DRC,
        "--surface",
        "kitty",
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && stderr.contains("did not report Kitty graphics support"),
        "full-stack S1..S4 CLI failed before viewer: {stderr}"
    );

    // 2. OASIS + Milkyway .map + DRC CLI invocation.
    let out = run_cli(&[
        "layout",
        ALU_OAS,
        "--layer-map",
        MINI_MAP,
        "--drc",
        ALU_DRC,
        "--surface",
        "kitty",
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && stderr.contains("did not report Kitty graphics support"),
        "OASIS+map+DRC CLI failed before viewer: {stderr}"
    );

    // 3. Headless TestBackend Split view verifying all 4 overlays coexist cleanly via ViewerOptions.
    let design = LoadConfig {
        paths: vec![fixture(ALU_VG)],
        lib: vec![fixture(MINI_LIB)],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let top_id = design.primary_top().unwrap();
    let stack = PdkStack::from_layer_map_file(&fixture(MINI_TF)).unwrap();
    let lef = load_lef(&[fixture(ALU_LEF)]).unwrap();
    let phys = load_def_with_stack(&fixture(ALU_DEF), Some(&lef), &stack).unwrap();
    let xprobe = CrossProbeMap::build(&design, top_id, &phys);
    let sta = StaBundle::load(
        Some(&fixture(ALU_TIMING)),
        Some(&fixture(ALU_SDC)),
        Some(&fixture(ALU_SDF)),
    )
    .unwrap();
    let spef = load_spef(&fixture(ALU_SPEF)).unwrap();
    let drc = load_drc(&fixture(ALU_DRC)).unwrap();

    let mut app = App::layout_with_surface(
        phys,
        Some((design, xprobe)),
        TerminalCaps::default(),
        Box::<BoxSurface>::default(),
    );
    app.apply_options(ViewerOptions {
        show_pg: true,
        sta: Some(sta),
        spef: Some(spef),
        drc: Some(drc),
        ..ViewerOptions::default()
    });

    let mut term = Terminal::new(TestBackend::new(160, 48)).unwrap();
    term.draw(|f| app.render(f)).unwrap();

    // Right pane (physical layout) should carry RC, Clock/Timing, and DRC overlays simultaneously.
    let has_layer = |app: &App, id: LayerId| {
        app.pane(true)
            .scene
            .items
            .iter()
            .any(|item| item.layer == id)
    };
    assert!(has_layer(&app, LayerId::PARASITIC_RC), "missing RC overlay");
    assert!(
        has_layer(&app, LayerId::CLOCK_TREE) || has_layer(&app, LayerId::TIMING_PATH),
        "missing STA/clock overlay"
    );
    assert!(has_layer(&app, LayerId::DRC_MARKERS), "missing DRC overlay");

    // DRC z_order sits above all other overlays and base layers.
    let drc_z = app
        .pane(true)
        .scene
        .layers
        .iter()
        .find(|l| l.id == LayerId::DRC_MARKERS)
        .unwrap()
        .z_order;
    for l in &app.pane(true).scene.layers {
        if l.id != LayerId::DRC_MARKERS {
            assert!(drc_z > l.z_order, "DRC z={drc_z} should exceed {:?}", l);
        }
    }

    // Starting on left canvas, `)` focuses RightCanvas, jumps preserving zoom, and `z` restores it.
    assert_eq!(app.focus, Focus::Canvas);
    let before_right = app.pane(true).camera;
    press(&mut app, ')');
    term.draw(|f| app.render(f)).unwrap();
    assert_eq!(app.focus, Focus::RightCanvas);
    assert!((app.pane(true).camera.zoom - before_right.zoom).abs() < 1e-12);
    press(&mut app, 'z');
    term.draw(|f| app.render(f)).unwrap();
    assert!((app.pane(true).camera.offset_x - before_right.offset_x).abs() < 1e-6);
    assert!((app.pane(true).camera.offset_y - before_right.offset_y).abs() < 1e-6);

    // Toggling `V` hides DRC markers without wiping RC or STA overlays.
    press(&mut app, 'V');
    term.draw(|f| app.render(f)).unwrap();
    assert!(!has_layer(&app, LayerId::DRC_MARKERS));
    assert!(has_layer(&app, LayerId::PARASITIC_RC));
    assert!(has_layer(&app, LayerId::CLOCK_TREE) || has_layer(&app, LayerId::TIMING_PATH));
}

#[test]
fn lab_oasis_and_drc_svg_export_has_real_markers_and_coordinates() {
    let dir = tmp("oasis_drc_svg");
    let svg_path = dir.join("alu_top_drc.svg");
    let out = run_cli(&[
        "export",
        ALU_OAS,
        "--layer-map",
        MINI_MAP,
        "--drc",
        ALU_DRC,
        "-o",
        svg_path.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let svg = fs::read_to_string(&svg_path).unwrap();
    assert!(svg.starts_with("<svg"));
    assert!(svg.contains("id=\"layer-met1\""));
    assert!(svg.contains("id=\"layer-prboundary\""));

    let drc_group = group_body(&svg, "layer-drc").expect("SVG should contain layer-drc group");
    // Physical SVG scales world coords by 10x (Y-down): verify all 4 violations' exact geometry.
    // M1.S.1: 2 independent edge polylines (20..26 um at y=24.0 / 24.1 um).
    assert!(
        drc_group.contains("200.000,-240.000 260.000,-240.000")
            && drc_group.contains("260.000,-241.000 200.000,-241.000"),
        "missing M1.S.1 independent edge segments in SVG: {drc_group}"
    );
    // POLY.D.1: edge at y=37.0 um (x=14..18 um).
    assert!(
        drc_group.contains("140.000,-370.000 180.000,-370.000"),
        "missing POLY.D.1 edge segment in SVG: {drc_group}"
    );
    // M2.W.1: box at x=42..46 um, y=29.0..29.1 um.
    assert!(
        drc_group.contains("x=\"420.000\"") && drc_group.contains("y=\"-291.000\""),
        "missing M2.W.1 box marker in SVG: {drc_group}"
    );
    // VIA1.E.1: CN-transformed L-polygon inside u_alu (58.5..59.5, 20.5..21.5 um).
    assert!(
        drc_group.contains("585.000,-205.000") && drc_group.contains("595.000,-215.000"),
        "missing VIA1.E.1 CN-transformed polygon in SVG: {drc_group}"
    );

    fs::remove_dir_all(&dir).unwrap();
}

const MOCK_FC_SHELL: &str = r#"
use std::{env, fs, path::PathBuf};
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let f_idx = args.iter().position(|a| a == "-f").expect("missing -f");
    let script = PathBuf::from(&args[f_idx + 1]);
    assert!(script.file_name().unwrap() == "fc_flow.tcl");
    let here = script.parent().unwrap();
    let run = PathBuf::from(env::var_os("SILILAND_RUN_DIR").expect("SILILAND_RUN_DIR"));
    for (src, dst) in [("alu_icc2.def", "floorplan.def"), ("alu_top.oas", "alu_top.oas")] {
        let final_path = run.join(dst);
        let tmp_path = run.join(format!("{dst}.tmp"));
        fs::copy(here.join(src), &tmp_path).unwrap();
        fs::rename(&tmp_path, &final_path).unwrap();
    }
}
"#;

#[test]
fn lab_mock_fc_shell_streams_def_and_real_oasis_stages() {
    let dir = tmp("fc_shell_oasis");
    let bin = dir.join("bin");
    let run = dir.join("run");
    fs::create_dir_all(&bin).unwrap();

    let exe = bin.join(format!("fc_shell{}", std::env::consts::EXE_SUFFIX));
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut child = Command::new(rustc)
        .args(["--edition=2021", "--crate-name", "mock_fc_shell", "-o"])
        .arg(&exe)
        .arg("-")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(MOCK_FC_SHELL.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success(), "compiling mock fc_shell");

    let stack = PdkStack::from_layer_map_file(&fixture(MINI_MAP)).unwrap();
    let flow = FlowRun::start(FlowConfig {
        tool: FlowTool::FcShell,
        inputs: vec![fixture(FC_TCL)],
        top: None,
        include_dirs: Vec::new(),
        defines: Vec::new(),
        run_dir: Some(run),
        lef: vec![fixture(ALU_LEF)],
        pdk: PdkPreset::Sky130,
        librelane_pdk: None,
        extra_args: vec!["-no_gui".to_string()],
        layer_stack: Some(stack),
        path_env: Some(bin.into_os_string()),
    })
    .unwrap();

    let mut saw_floorplan = false;
    let mut saw_oasis = false;
    let mut done = false;
    for ev in &flow.events {
        match ev {
            FlowEvent::Stage(snap) => {
                if snap.stage == FlowStage::Floorplan {
                    assert_eq!(snap.path.file_name().unwrap(), "floorplan.def");
                    assert_eq!(snap.layout.title.as_str(), "alu_top");
                    saw_floorplan = true;
                } else if snap.stage == FlowStage::Gds {
                    assert_eq!(snap.path.file_name().unwrap(), "alu_top.oas");
                    assert_eq!(snap.layout.title.as_str(), "alu_top");
                    assert!(
                        snap.layout.cells.len() > 1,
                        "expected hierarchical OASIS cells from alu_top.oas"
                    );
                    let top_cell = &snap.layout.cells[snap.layout.top_cell];
                    assert!(
                        top_cell
                            .decoded_refs(&snap.layout.cells)
                            .any(|r| r.cols() == 30
                                && r.rows() == 6
                                && r.origin == Point::new(2.0, 32.0))
                    );
                    saw_oasis = true;
                }
            }
            FlowEvent::Done => {
                done = true;
                break;
            }
            FlowEvent::Failed(msg) => panic!("mock fc_shell flow failed: {msg}"),
        }
    }
    assert!(saw_floorplan, "expected Floorplan DEF stage");
    assert!(saw_oasis, "expected final GDS-slot OASIS stage");
    assert!(done, "expected FlowEvent::Done");

    drop(flow);
    fs::remove_dir_all(&dir).unwrap();
}
