//! End-to-end Phase S2 integration tests verifying the full STA pipeline
//! (`--timing`, `--sdc`, `--sdf`) across parsers, dual-domain overlays,
//! SVG/Plotter export, CLI, and headless TUI on the real `fixtures/synopsys/`
//! learning fixtures.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::phys::{CrossProbeMap, PdkPreset, load_def, load_lef};
use sililand::sta::{SdcConstraints, StaBundle, load_sdc, load_sdf, load_timing};
use sililand::tui::{App, LoadConfig, ViewerOptions};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(rel: &str) -> PathBuf {
    root().join(rel)
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_s2_e2e_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_export(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_sililand"))
        .arg("export")
        .args(args)
        .current_dir(root())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "export {args:?} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn group_body<'a>(svg: &'a str, id: &str) -> Option<&'a str> {
    let open = format!("id=\"{id}\"");
    let start = svg.find(&open)?;
    let rest = &svg[start..];
    let end = rest.find("</g>")?;
    Some(&rest[..end])
}

fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let area = buf.area;
    let mut out = String::new();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn sta_export_matrix_single_and_combined_flags_on_real_fixtures() {
    let dir = tmp("matrix");
    let s = |p: &Path| p.to_str().unwrap().to_string();

    // 1. `--timing` only: non-empty `layer-timingpath`, NO `layer-clocktree`.
    let timing_only = dir.join("timing_only.svg");
    run_export(&[
        "fixtures/synopsys/alu_syn.vg",
        "--lib",
        "fixtures/synopsys/mini_stdcell.lib",
        "--timing",
        "fixtures/synopsys/alu_timing.rpt",
        "-o",
        &s(&timing_only),
    ]);
    let svg = fs::read_to_string(&timing_only).unwrap();
    let tp = group_body(&svg, "layer-timingpath").expect("layer-timingpath present");
    assert!(tp.contains("<rect") || tp.contains("<polyline"), "{tp}");
    assert!(tp.contains("VIOLATED") && tp.contains("-0.42"), "{tp}");
    assert!(
        group_body(&svg, "layer-clocktree").is_none(),
        "timing-only export must not create layer-clocktree"
    );

    // 2. `--sdc` only: `layer-clocktree` non-empty, NO `layer-timingpath`, no fake slack.
    let sdc_only = dir.join("sdc_only.svg");
    run_export(&[
        "fixtures/synopsys/alu_syn.vg",
        "--lib",
        "fixtures/synopsys/mini_stdcell.lib",
        "--sdc",
        "fixtures/synopsys/alu.sdc",
        "-o",
        &s(&sdc_only),
    ]);
    let svg = fs::read_to_string(&sdc_only).unwrap();
    let ct = group_body(&svg, "layer-clocktree").expect("layer-clocktree present");
    assert!(ct.contains("clk") && ct.contains("2.0"), "{ct}");
    assert!(group_body(&svg, "layer-timingpath").is_none());
    assert!(!svg.contains("VIOLATED"));

    // 3. `--sdf` only: SDF ns annotations in `layer-timingpath`, NO fake slack.
    let sdf_only = dir.join("sdf_only.svg");
    run_export(&[
        "fixtures/synopsys/alu_syn.vg",
        "--lib",
        "fixtures/synopsys/mini_stdcell.lib",
        "--sdf",
        "fixtures/synopsys/alu.sdf",
        "-o",
        &s(&sdf_only),
    ]);
    let svg = fs::read_to_string(&sdf_only).unwrap();
    let tp = group_body(&svg, "layer-timingpath").expect("SDF layer-timingpath present");
    assert!(tp.contains("SDF") && tp.contains("ns"), "{tp}");
    assert!(!tp.contains("VIOLATED") && !tp.contains("MET"));

    // 4. Combined `--timing --sdc --sdf` on schematic (Dark + Plotter) AND physical DEF+LEF.
    let combined_dark = dir.join("combined_dark.svg");
    run_export(&[
        "fixtures/synopsys/alu_syn.vg",
        "--lib",
        "fixtures/synopsys/mini_stdcell.lib",
        "--timing",
        "fixtures/synopsys/alu_timing.rpt",
        "--sdc",
        "fixtures/synopsys/alu.sdc",
        "--sdf",
        "fixtures/synopsys/alu.sdf",
        "-o",
        &s(&combined_dark),
    ]);
    let svg = fs::read_to_string(&combined_dark).unwrap();
    let tp = group_body(&svg, "layer-timingpath").expect("combined timingpath");
    let ct = group_body(&svg, "layer-clocktree").expect("combined clocktree");
    assert!(tp.contains("VIOLATED") && tp.contains("SDF"), "{tp}");
    assert!(ct.contains("clk"), "{ct}");

    let combined_plotter = dir.join("combined_plotter.svg");
    run_export(&[
        "fixtures/synopsys/alu_syn.vg",
        "--lib",
        "fixtures/synopsys/mini_stdcell.lib",
        "--timing",
        "fixtures/synopsys/alu_timing.rpt",
        "--sdc",
        "fixtures/synopsys/alu.sdc",
        "--theme",
        "plotter",
        "-o",
        &s(&combined_plotter),
    ]);
    let plotter_svg = fs::read_to_string(&combined_plotter).unwrap();
    let tp_p = group_body(&plotter_svg, "layer-timingpath").expect("plotter timingpath");
    assert!(
        tp_p.contains("VIOLATED") && !tp_p.contains("hatch"),
        "{tp_p}"
    );

    // Physical DEF+LEF with `--layers met1,via` + all 3 STA files.
    let phys_svg = dir.join("phys_sta.svg");
    run_export(&[
        "fixtures/layout/alu_sky130.def",
        "--lef",
        "fixtures/layout/alu_sky130.lef",
        "--layers",
        "met1,via",
        "--timing",
        "fixtures/synopsys/alu_timing.rpt",
        "--sdc",
        "fixtures/synopsys/alu.sdc",
        "--sdf",
        "fixtures/synopsys/alu.sdf",
        "-o",
        &s(&phys_svg),
    ]);
    let p_svg = fs::read_to_string(&phys_svg).unwrap();
    let p_tp = group_body(&p_svg, "layer-timingpath").expect("phys timingpath");
    let p_ct = group_body(&p_svg, "layer-clocktree").expect("phys clocktree");
    assert!(
        (p_tp.contains("<rect") || p_tp.contains("<polyline") || p_tp.contains("<line"))
            && p_tp.contains("VIOLATED"),
        "{p_tp}"
    );
    assert!(p_ct.contains("clk"), "{p_ct}");

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn sta_tui_headless_split_path_cycle_exception_and_export() {
    let dir = tmp("tui");
    let design = LoadConfig {
        paths: vec![fixture("fixtures/verilog/02_alu_hier.v")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let top_id = design.primary_top().unwrap();
    let lef = load_lef(&[fixture("fixtures/layout/alu_sky130.lef")]).unwrap();
    let phys = load_def(
        &fixture("fixtures/layout/alu_sky130.def"),
        Some(&lef),
        PdkPreset::Sky130,
    )
    .unwrap();
    let xprobe = CrossProbeMap::build(&design, top_id, &phys);

    let bundle = StaBundle {
        timing: Some(load_timing(&fixture("fixtures/synopsys/alu_timing.rpt")).unwrap()),
        sdc: Some(load_sdc(&fixture("fixtures/synopsys/alu.sdc")).unwrap()),
        sdf: Some(load_sdf(&fixture("fixtures/synopsys/alu.sdf")).unwrap()),
    };

    let mut app = App::new_layout(phys, Some((design, xprobe)));
    app.export_dir = dir.clone();
    app.apply_options(ViewerOptions {
        show_pg: false,
        sta: Some(bundle),
        ..ViewerOptions::default()
    });

    let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    let frame0 = buffer_text(&term);
    assert!(
        frame0.contains("STA: 1/3") && frame0.contains("VIOLATED"),
        "{frame0}"
    );

    // Cycle to path 2 via `}`: worst slack first, the -0.08 ns hold violation.
    app.handle_key(KeyEvent::new(KeyCode::Char('}'), KeyModifiers::SHIFT));
    term.draw(|f| app.render(f)).unwrap();
    let frame1 = buffer_text(&term);
    assert!(
        frame1.contains("STA: 2/3") && frame1.contains("-0.080 ns VIOLATED"),
        "{frame1}"
    );

    // Export interactive SVG (`e`) from Split view and check non-empty overlays.
    app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
    let exported: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "svg"))
        .collect();
    assert!(!exported.is_empty(), "pressing e must write an SVG");
    let svg_text = fs::read_to_string(&exported[0]).unwrap();
    assert!(
        group_body(&svg_text, "layer-timingpath").is_some(),
        "{svg_text}"
    );

    // Exception-only SDC: no `layer-clocktree`, Inspector still shows exception.
    let exc_sdc: SdcConstraints = sililand::sta::parse_sdc(
        "set_false_path -from [get_ports instr] -to [get_ports zero_flag]\n",
        "exc.sdc",
    )
    .unwrap();
    assert!(!exc_sdc.has_clock_overlay());
    assert_eq!(exc_sdc.exceptions.len(), 1);

    let syn_design = LoadConfig {
        paths: vec![fixture("fixtures/synopsys/alu_syn.vg")],
        lib: vec![fixture("fixtures/synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let mut exc_app = App::new(syn_design);
    exc_app.set_sta(StaBundle {
        timing: None,
        sdc: Some(exc_sdc),
        sdf: None,
    });
    assert!(
        exc_app
            .left
            .scene
            .layer(sililand::scene::LayerId::CLOCK_TREE)
            .is_none()
    );

    fs::remove_dir_all(&dir).unwrap();
}
