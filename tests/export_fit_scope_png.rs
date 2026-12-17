//! Phase K3 export: \`--fit\` pages, \`--scope\`/\`--path\`/\`--select\` subsets of
//! the schematic, and direct PNG output.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sililand::export::png::{encode_png, natural_size, png_size};
use sililand::export::scope::{Scope, Subset, select};
use sililand::export::svg::{SvgTheme, export_svg, write_svg_with_options};
use sililand::export::{FitUnit, Orientation, PageFit};
use sililand::ir::{Design, DesignRef, InstanceId, ModuleId, NetId, PortId};
use sililand::liberty::parse_liberty_str;
use sililand::scene::{Anchor, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem};
use sililand::schematic::{ConeDir, ConeOptions, layout_module_with_pg};
use sililand::sta::{TimingReport, apply_timing_to_schematic, load_timing};
use sililand::tui::{LoadConfig, is_reload_event};
use sililand::verilog::parse_verilog_str;
use tiny_skia::Pixmap;

const VG: &str = "fixtures/synopsys/alu_syn.vg";
const LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const RPT: &str = "fixtures/synopsys/alu_timing.rpt";
const DEF: &str = "fixtures/synopsys/alu_icc2.def";
const LEF: &str = "fixtures/layout/alu_sky130.lef";
const TF: &str = "fixtures/synopsys/mini_pdk.tf";
const CUT: &str = "56,14.125,32,40.375";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A new, empty directory for one test.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_k3_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .output()
        .unwrap()
}

/// \`export args -o out\`, which must succeed: its stderr and the file.
fn export(args: &[&str], out: &Path) -> (String, Vec<u8>) {
    let o = sililand(&[&["export"], args, &["-o", s(out)]].concat());
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success(), "{args:?}: {err}");
    (err, fs::read(out).unwrap())
}

fn export_svg_text(args: &[&str], out: &Path) -> (String, String) {
    let (err, bytes) = export(args, out);
    (err, String::from_utf8(bytes).unwrap())
}

/// Runs the refused \`export args -o\` to a new file, which stays missing, and
/// over an existing one, which keeps its contents; the error of the second.
fn refused(args: &[&str], dir: &Path, ext: &str) -> String {
    let new = dir.join(format!("new.{ext}"));
    let kept = dir.join(format!("kept.{ext}"));
    fs::write(&kept, "keep").unwrap();
    let mut err = String::new();
    for out in [&new, &kept] {
        let o = sililand(&[&["export"], args, &["-o", s(out)]].concat());
        err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(!o.status.success(), "{args:?} succeeded");
    }
    assert!(!new.exists(), "{args:?} created {}", new.display());
    assert_eq!(fs::read_to_string(&kept).unwrap(), "keep", "{args:?}");
    err
}

/// \`viewBox\`, page \`width\`/\`height\` and background rect of an SVG header.
fn header(svg: &str) -> ([f64; 4], String, String, [f64; 4]) {
    let attr = |line: &str, name: &str| {
        let at = line.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
        line[at..at + line[at..].find('"').unwrap()].to_string()
    };
    let nums = |v: Vec<String>| -> [f64; 4] {
        let v: Vec<f64> = v.iter().map(|n| n.parse().unwrap()).collect();
        [v[0], v[1], v[2], v[3]]
    };
    let mut lines = svg.lines();
    let (svg_line, rect) = (lines.next().unwrap(), lines.next().unwrap());
    let view = attr(svg_line, "viewBox");
    let view = nums(view.split(' ').map(str::to_string).collect());
    let bg = ["x", "y", "width", "height"].map(|n| attr(rect, n));
    (
        view,
        attr(svg_line, "width"),
        attr(svg_line, "height"),
        nums(bg.to_vec()),
    )
}

/// Checks a fitted header: the page size, the view box on the page's
/// shape, and the background over all of it.
fn assert_page(svg: &str, page: (&str, &str), ar: f64) {
    let (view, w, h, bg) = header(svg);
    assert_eq!(
        (w.as_str(), h.as_str()),
        page,
        "{}",
        svg.lines().next().unwrap()
    );
    assert!(
        svg.lines()
            .next()
            .unwrap()
            .contains(r#"preserveAspectRatio="xMidYMid meet""#)
    );
    assert!(
        ((view[2] / view[3]) - ar).abs() < 2e-3 * ar,
        "{view:?} vs {ar}"
    );
    assert_eq!(view, bg);
}

fn alu() -> (Design, ModuleId, TimingReport) {
    let config = LoadConfig {
        paths: vec![root().join(VG)],
        lib: vec![root().join(LIB)],
        ..LoadConfig::default()
    };
    let design = config.load().unwrap();
    let top = design.primary_top().unwrap();
    (design, top, load_timing(&root().join(RPT)).unwrap())
}

fn instance(design: &Design, top: ModuleId, name: &str) -> DesignRef {
    let m = design.module(top);
    let inst = (m.instances.iter())
        .find(|i| i.name.trim_start_matches('\\').trim_end() == name)
        .unwrap();
    DesignRef::Instance(top, inst.id)
}

// ---- --fit -----------------------------------------------------------------

#[test]
fn fit_parses_presets_and_written_sizes() {
    let fit = |s: &str| s.parse::<PageFit>().unwrap();
    let a4 = fit("a4");
    assert_eq!((a4.width, a4.height, a4.unit), (210.0, 297.0, FitUnit::Mm));
    assert_eq!(a4.orientation, Orientation::Auto);
    assert_eq!(
        (a4.page(false), a4.page(true)),
        ((210.0, 297.0), (297.0, 210.0))
    );
    for (spec, narrow, wide) in [
        ("A4:portrait", (210.0, 297.0), (210.0, 297.0)),
        ("a4:LANDSCAPE", (297.0, 210.0), (297.0, 210.0)),
        ("a3", (297.0, 420.0), (420.0, 297.0)),
        ("a3:landscape", (420.0, 297.0), (420.0, 297.0)),
        ("letter", (215.9, 279.4), (279.4, 215.9)),
        ("letter:portrait", (215.9, 279.4), (215.9, 279.4)),
        // A written size keeps its order whatever the drawing.
        ("300x200mm", (300.0, 200.0), (300.0, 200.0)),
        ("200x300mm", (200.0, 300.0), (200.0, 300.0)),
        ("803x601px", (803.0, 601.0), (803.0, 601.0)),
        ("12.5X40PX", (12.5, 40.0), (12.5, 40.0)),
    ] {
        let f = fit(spec);
        assert_eq!((f.page(false), f.page(true)), (narrow, wide), "{spec}");
    }
    assert_eq!(fit("803x601px").unit, FitUnit::Px);
    for bad in [
        "a5",
        "a4:sideways",
        "a4:",
        "300x200",
        "300mm",
        "0x10mm",
        "10x0px",
        "-5x10mm",
        "NaNx10mm",
        "infx10mm",
        "10x10cm",
        "",
    ] {
        assert!(bad.parse::<PageFit>().is_err(), "{bad}");
    }
}

#[test]
fn fit_grows_the_short_axis_about_the_centre() {
    let page = |spec: &str| spec.parse::<PageFit>().unwrap();
    // scene_ar 0.5 < page_ar 1: the width grows on both sides.
    let (view, size) = page("100x100px").fit([0.0, 0.0, 10.0, 20.0]);
    assert_eq!((view, size), ([-5.0, 0.0, 20.0, 20.0], (100.0, 100.0)));
    // scene_ar 2 > page_ar 1: the height grows on both sides.
    let (view, _) = page("100x100px").fit([10.0, 10.0, 20.0, 10.0]);
    assert_eq!(view, [10.0, 5.0, 20.0, 20.0]);
    // The same shape is left as it is.
    assert_eq!(
        page("2x1mm").fit([1.0, 2.0, 4.0, 2.0]).0,
        [1.0, 2.0, 4.0, 2.0]
    );
}

fn tiny_scene(isotropic: bool) -> Scene {
    let mut scene = Scene::new(ModuleId(0), "tiny");
    scene.isotropic_svg = isotropic;
    scene.push(SceneItem {
        layer: LayerId::BLOCKS,
        design_ref: Some(DesignRef::Instance(ModuleId(0), InstanceId(0))),
        primitive: Primitive::Rect {
            min: Point::new(0.0, 0.0),
            max: Point::new(4.0, 2.0),
            fill: None,
            stroke: Rgba::rgb(120, 190, 255),
            double_border: false,
        },
    });
    scene
}

fn svg_with(scene: &Scene, fit: Option<&str>) -> String {
    let fit = fit.map(|f| f.parse().unwrap());
    let mut out = Vec::new();
    write_svg_with_options(scene, SvgTheme::Dark, fit, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn fitted_schematic_and_physical_svgs_fill_their_page() {
    for isotropic in [false, true] {
        let scene = tiny_scene(isotropic);
        // Without --fit the document is byte for byte what it was.
        assert_eq!(svg_with(&scene, None), export_svg(&scene, SvgTheme::Dark));
        let plain = header(&export_svg(&scene, SvgTheme::Dark)).0;
        let scene_ar = plain[2] / plain[3];
        // Schematic 80×120 (tall: 10:20 cells), physical 56×36 (wide).
        assert_eq!(scene_ar > 1.0, isotropic);
        let (portrait, landscape) = (210.0 / 297.0, 297.0 / 210.0);
        let auto = if isotropic { landscape } else { portrait };
        let auto_page = if isotropic {
            ("297mm", "210mm")
        } else {
            ("210mm", "297mm")
        };
        assert_page(&svg_with(&scene, Some("a4")), auto_page, auto);
        assert_page(
            &svg_with(&scene, Some("a4:portrait")),
            ("210mm", "297mm"),
            portrait,
        );
        assert_page(
            &svg_with(&scene, Some("a4:landscape")),
            ("297mm", "210mm"),
            landscape,
        );
        assert_page(
            &svg_with(&scene, Some("letter")),
            if isotropic {
                ("279.4mm", "215.9mm")
            } else {
                ("215.9mm", "279.4mm")
            },
            if isotropic {
                279.4 / 215.9
            } else {
                215.9 / 279.4
            },
        );
        // Width grows (scene_ar < page_ar) and height grows (scene_ar > page_ar),
        // each about the drawing's centre.
        for (spec, ar) in [("1000x10px", 100.0), ("10x1000px", 0.01)] {
            let svg = svg_with(&scene, Some(spec));
            let (w, h) = spec.trim_end_matches("px").split_once('x').unwrap();
            assert_page(&svg, (&format!("{w}px"), &format!("{h}px")), ar);
            let view = header(&svg).0;
            let (cx, cy) = (view[0] + view[2] / 2.0, view[1] + view[3] / 2.0);
            let (px, py) = (plain[0] + plain[2] / 2.0, plain[1] + plain[3] / 2.0);
            assert!(
                (cx - px).abs() < 0.1 && (cy - py).abs() < 0.1,
                "{spec}: {view:?}"
            );
            if ar > scene_ar {
                assert_eq!((view[1], view[3]), (plain[1], plain[3]), "{spec}");
            } else {
                assert_eq!((view[0], view[2]), (plain[0], plain[2]), "{spec}");
            }
        }
    }
}

#[test]
fn fit_on_the_command_line_for_every_view() {
    let dir = tmp("fit_cli");
    let layout = [DEF, "--lef", LEF, "--layer-map", TF];
    let (_, svg) = export_svg_text(&[VG, "--lib", LIB, "--fit", "A3"], &dir.join("sch.svg"));
    assert_page(&svg, ("420mm", "297mm"), 420.0 / 297.0);
    let (_, svg) = export_svg_text(
        &[&layout[..], &["--fit", "letter:portrait"]].concat(),
        &dir.join("phys.svg"),
    );
    assert_page(&svg, ("215.9mm", "279.4mm"), 215.9 / 279.4);
    // The 920 px wide cross-section, on a wide and on a narrow page.
    let cut = ["--cross-section", CUT];
    let (_, svg) = export_svg_text(
        &[&layout[..], &cut, &["--fit", "a4"]].concat(),
        &dir.join("xs.svg"),
    );
    assert_page(&svg, ("297mm", "210mm"), 297.0 / 210.0);
    assert_eq!(header(&svg).0[2], 920.0, "the height grows");
    let (_, svg) = export_svg_text(
        &[&layout[..], &cut, &["--fit", "100x400px"]].concat(),
        &dir.join("xs2.svg"),
    );
    assert_page(&svg, ("100px", "400px"), 0.25);
    assert_eq!(header(&svg).0[0], 0.0, "a wide section only grows taller");
    // Without --fit the cross-section header is what it was.
    let (_, plain) = export_svg_text(&[&layout[..], &cut].concat(), &dir.join("xs3.svg"));
    assert!(
        plain.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 920.0 "#),
        "{plain:.120}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

// ---- --scope ---------------------------------------------------------------

const M: ModuleId = ModuleId(0);
const U1: DesignRef = DesignRef::Instance(M, InstanceId(1));
const P0: DesignRef = DesignRef::Port(M, PortId(0));
const N0: DesignRef = DesignRef::Net(M, NetId(0));
const N7: DesignRef = DesignRef::Net(M, NetId(7));

fn rect(layer: LayerId, r: Option<DesignRef>, x: f64) -> SceneItem {
    SceneItem {
        layer,
        design_ref: r,
        primitive: Primitive::Rect {
            min: Point::new(x, 0.0),
            max: Point::new(x + 4.0, 3.0),
            fill: None,
            stroke: Rgba::rgb(1, 2, 3),
            double_border: false,
        },
    }
}

fn text(at: f64, t: &str) -> SceneItem {
    SceneItem {
        layer: LayerId::LABELS,
        design_ref: None,
        primitive: Primitive::Label {
            pos: Point::new(at, 1.0),
            text: t.into(),
            anchor: Anchor::Left,
            color: Rgba::rgb(9, 9, 9),
        },
    }
}

/// A leading unowned label, an instance, an \`assign\` box driving no net, a
/// port with its marker and label, and a straight wire.
fn hand_scene() -> Scene {
    let mut scene = Scene::new(M, "hand");
    scene.push(text(-20.0, "lead"));
    scene.push(rect(LayerId::BLOCKS, Some(U1), 0.0));
    scene.push(text(0.5, "u1"));
    scene.push(rect(LayerId::BLOCKS, None, 10.0));
    scene.push(text(10.5, "assign"));
    scene.push(rect(LayerId::PORTS, Some(P0), 20.0));
    scene.push(SceneItem {
        layer: LayerId::PORTS,
        design_ref: None,
        primitive: Primitive::Marker {
            pos: Point::new(20.0, 1.0),
            kind: MarkerKind::PortIn,
            color: Rgba::rgb(4, 5, 6),
        },
    });
    scene.push(text(22.0, "p0"));
    scene.push(SceneItem {
        layer: LayerId::WIRES,
        design_ref: Some(N0),
        primitive: Primitive::Polyline {
            points: vec![Point::new(30.0, 5.0), Point::new(40.0, 5.0)],
            is_bus: false,
            stroke: Rgba::rgb(7, 8, 9),
        },
    });
    scene
}

fn labels(scene: &Scene) -> Vec<String> {
    (scene.items.iter())
        .filter_map(|it| match &it.primitive {
            Primitive::Label { text, .. } => Some(text.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_filter_keeps_each_object_with_its_markers_and_labels() {
    let (design, top, _) = alu();
    let keep = |r| {
        let mut scene = hand_scene();
        Subset::new(&design, top, Scope::Selection(r))
            .filter(&mut scene)
            .map(|()| scene)
    };
    // The leading label and the assign box's label go with nobody.
    let u1 = keep(U1).unwrap();
    assert_eq!(labels(&u1), ["u1"]);
    assert_eq!(u1.items.len(), 2);
    assert_eq!((u1.bounds.min_x, u1.bounds.max_x), (0.0, 4.0));
    // A lone port keeps its marker and label.
    let p0 = keep(P0).unwrap();
    assert_eq!(p0.items.len(), 3);
    assert!(matches!(p0.items[1].primitive, Primitive::Marker { .. }));
    assert_eq!(labels(&p0), ["p0"]);
    // A straight wire gets a height to draw.
    let n0 = keep(N0).unwrap();
    assert_eq!((n0.bounds.min_x, n0.bounds.max_x), (30.0, 40.0));
    assert_eq!((n0.bounds.min_y, n0.bounds.max_y), (4.0, 6.0));
    // A net with nothing drawn is refused.
    let err = keep(N7).unwrap_err().to_string();
    assert!(err.contains("--scope keeps nothing drawn in hand"), "{err}");
}

#[test]
fn a_cone_keeps_its_seed_at_the_boundary() {
    let (design, top, _) = alu();
    let clk = select(&design, top, "clk").unwrap();
    assert!(matches!(clk, DesignRef::Port(..)));
    let mut scene = layout_module_with_pg(&design, top, false);
    let all = scene.items.len();
    let cone = Scope::Cone(clk, ConeDir::Fanin, ConeOptions::default());
    let subset = Subset::new(&design, top, cone);
    subset.filter(&mut scene).unwrap();
    assert!(scene.items.len() < all);
    assert!(scene.items.iter().any(|it| it.design_ref == Some(clk)));
}

/// \`a\` to \`b\`: a straight timing line from near box \`a\`'s centre to near \`b\`'s.
fn joins(scene: &Scene, a: Point, b: Point) -> bool {
    let near = |p: &Point, q: Point| (p.x - q.x).hypot(p.y - q.y) < 1.0;
    scene.items.iter().any(|it| {
        it.layer == LayerId::TIMING_PATH
            && matches!(&it.primitive, Primitive::Polyline { points, .. }
                if points.len() == 2 && near(&points[0], a) && near(&points[1], b))
    })
}

fn centre(scene: &Scene, r: DesignRef) -> Point {
    let it = scene
        .items
        .iter()
        .find(|it| it.design_ref == Some(r) && it.layer == LayerId::BLOCKS);
    it.unwrap_or_else(|| panic!("{r:?} is not drawn"))
        .bounds()
        .center()
}

#[test]
fn a_filtered_path_breaks_its_flightline_where_a_stage_is_left_out() {
    let (design, top, report) = alu();
    let [reg, mux, adder, back] =
        ["u_rf/U_REG_0", "u_rf/U5", "u_alu/u_add/0", "u_rf/U3"].map(|n| instance(&design, top, n));
    // Two cells of fanout from the register: its read mux and write-back mux,
    // not the adder in between on path 1.
    let options = ConeOptions {
        max_depth: Some(1),
        ..ConeOptions::default()
    };
    let subset = Subset::new(&design, top, Scope::Cone(reg, ConeDir::Fanout, options));
    let filtered = || {
        let mut scene = layout_module_with_pg(&design, top, false);
        subset.filter(&mut scene).unwrap();
        scene
    };
    let mut cut = filtered();
    assert!(!cut.items.iter().any(|it| it.design_ref == Some(adder)));
    let summary = subset.apply_timing(&mut cut, &design, top, Some(&report), 0, None);
    // A stage left out still names its object: no warning for it.
    assert_eq!(summary.matched_stages, summary.total_stages);
    assert!(summary.undrawn > 0);
    let [r, m, b] = [reg, mux, back].map(|k| centre(&cut, k));
    assert!(joins(&cut, r, m), "reg -> mux");
    assert!(joins(&cut, b, r), "write-back -> reg");
    assert!(!joins(&cut, m, b), "no line across the adder left out");
    // Drawn as before, the line would jump the gap.
    let mut jump = filtered();
    let root = Default::default();
    apply_timing_to_schematic(&mut jump, &design, top, &root, Some(&report), 0, None, true);
    assert!(joins(&jump, m, b));
    // The banner above the drawing is inside the bounds the page shows.
    subset.finish(&mut cut);
    assert!(cut.items.iter().any(|it| it.layer == LayerId::LOGIC_CONE));
    for it in cut
        .items
        .iter()
        .filter(|it| it.layer == LayerId::TIMING_PATH)
    {
        let (i, o) = (it.bounds(), cut.bounds);
        assert!(
            i.min_x >= o.min_x && i.max_x <= o.max_x && i.min_y >= o.min_y && i.max_y <= o.max_y
        );
    }
    assert!(
        labels(&cut)
            .iter()
            .any(|l| l.starts_with("VIOLATED slack -0.42ns"))
    );
}

const BUS_LIB: &str = r#"library (t) {
  type (bus2) { base_type : array; data_type : bit; bit_width : 2; bit_from : 1; bit_to : 0; }
  cell (REG2) {
    bus (D) {
      bus_type : bus2;
      direction : input;
      pin (D[1]) { }
      pin (D[0]) { }
    }
    bus (Q) { bus_type : bus2; direction : output; }
    pin (CK) { direction : input; clock : true; }
  }
}"#;

const BUS_TOP: &str = r"
module sub (input [3:0] D, output y);
endmodule
module top (input clk, input [1:0] d, input [3:0] w, output [1:0] q, output y, output z);
  wire n0;
  REG2 r0 (.\D[0] (n0), .CK(clk), .Q(q));
  REG2 r1 (.D(d), .CK(clk));
  sub s0 (.D(w), .y(y));
  assign n0 = d[0];
endmodule
";

#[test]
fn select_names_exact_objects_and_pins() {
    let lib = std::sync::Arc::new(parse_liberty_str(BUS_LIB, "t").unwrap());
    let design = parse_verilog_str(BUS_TOP, "k3.v", Some(lib)).unwrap();
    let top = design
        .top_modules
        .iter()
        .copied()
        .find(|&m| design.module(m).name == "top")
        .unwrap();
    let ok = |name: &str| select(&design, top, name).unwrap_or_else(|e| panic!("{name}: {e}"));
    let err = |name: &str| select(&design, top, name).unwrap_err().to_string();
    let r0 = ok("r0");
    assert!(matches!(r0, DesignRef::Instance(..)));
    // The exact Liberty pin D[0], though no pin is named D.
    assert_eq!(ok("r0/D[0]"), r0);
    assert_eq!(ok("r0/CK"), r0);
    assert_eq!(ok("r1/D[1]"), ok("r1"));
    // A bit of a module port by its range, and not past it.
    assert_eq!(ok("s0/D[3]"), ok("s0"));
    assert!(err("s0/D[4]").contains("s0 has no pin D[4]"));
    assert!(err("r1/D[2]").contains("r1 has no pin D[2]"));
    assert!(err("r0/E").contains("r0 has no pin E"));
    assert!(matches!(ok("clk"), DesignRef::Port(..)));
    assert!(matches!(ok("n0"), DesignRef::Net(..)));
    assert!(matches!(ok("w[2]"), DesignRef::Port(..)));
    // A bit the bus does not hold, an owner of a deeper name, nothing at all.
    for name in ["w[9]", "r0/x/y", "nope", "top"] {
        assert!(
            err(name).contains("no instance, port, net or pin of that name in top"),
            "{name}"
        );
    }
}

// ---- --path and --scope on the command line --------------------------------

#[test]
fn path_numbers_count_in_report_order_on_both_overlays() {
    let dir = tmp("path");
    let sch = [VG, "--lib", LIB, "--timing", RPT];
    // Report order: -0.42 (worst), 1.15, -0.08.
    for (path, banner) in [
        (None, "VIOLATED slack -0.42ns"),
        (Some("1"), "VIOLATED slack -0.42ns"),
        (Some("2"), "MET slack 1.15ns"),
        (Some("3"), "VIOLATED slack -0.08ns"),
    ] {
        let args = [&sch[..], &path.map_or(vec![], |p| vec!["--path", p])].concat();
        let (_, svg) = export_svg_text(&args, &dir.join("p.svg"));
        assert!(svg.contains(banner), "{path:?}");
    }
    let (err, svg) = export_svg_text(
        &[&sch[..], &["--scope", "path", "--path", "2"]].concat(),
        &dir.join("s.svg"),
    );
    assert!(
        svg.contains(">u_dec/U0 : BUF_X1<") && !svg.contains("u_rf/U_REG_1"),
        "{err}"
    );
    assert!(svg.contains("MET slack 1.15ns"));
    // The physical overlay draws the same path, and says which one it warns of.
    let phys = [DEF, "--lef", LEF, "--layer-map", TF, "--timing", RPT];
    let (err, svg) = export_svg_text(
        &[&phys[..], &["--path", "2"]].concat(),
        &dir.join("phys.svg"),
    );
    assert!(svg.contains("MET slack 1.15ns"));
    assert!(
        err.contains("2 of 13 stages of path 2 match nothing in the design"),
        "{err}"
    );
    // Stages a scope leaves out are not reported as unmatched.
    let one = ["--scope", "selection", "--select", "u_rf/U_REG_0"];
    let (err, _) = export_svg_text(&[&sch[..], &one].concat(), &dir.join("one.svg"));
    assert!(!err.contains("warning"), "{err}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn scope_and_fit_refusals_leave_the_output_alone() {
    let dir = tmp("refuse");
    let lef = dir.join("copy.lef");
    fs::copy(root().join(LEF), &lef).unwrap();
    let lef_bytes = fs::read(&lef).unwrap();
    let sch = [VG, "--lib", LIB];
    let layout = [DEF, "--lef", LEF];
    let cases: Vec<(Vec<&str>, &str, &str)> = vec![
        (
            [&layout[..], &["--scope", "path", "--timing", RPT]].concat(),
            "svg",
            "--scope does not apply to a GDSII/DEF/OASIS layout",
        ),
        (
            [
                &layout[..],
                &["--scope", "cone", "--select", "x", "--cross-section", CUT],
            ]
            .concat(),
            "svg",
            "--scope does not apply to a GDSII/DEF/OASIS layout",
        ),
        (
            [
                &sch[..],
                &["--mode", "pnr", "--scope", "selection", "--select", "x"],
            ]
            .concat(),
            "svg",
            "--scope does not apply with --mode pnr",
        ),
        (
            [&sch[..], &["--mode", "pnr", "--fit", "a4"]].concat(),
            "def",
            "--fit does not apply to DEF output (-o *.def)",
        ),
        (
            [&sch[..], &["--scope", "path"]].concat(),
            "svg",
            "--scope path does not apply without --timing",
        ),
        (
            [&sch[..], &["--path", "1"]].concat(),
            "svg",
            "--path does not apply without --timing",
        ),
        (
            [&sch[..], &["--scope", "cone"]].concat(),
            "svg",
            "--scope cone and --scope selection require --select",
        ),
        (
            [&sch[..], &["--select", "clk"]].concat(),
            "svg",
            "--select does not apply without --scope cone or --scope selection",
        ),
        (
            [
                &sch[..],
                &[
                    "--scope",
                    "selection",
                    "--select",
                    "clk",
                    "--max-depth",
                    "2",
                    "--through-flops",
                ],
            ]
            .concat(),
            "svg",
            "--max-depth, --through-flops do not apply without --scope cone",
        ),
        (
            [&sch[..], &["--fit", "a5"]].concat(),
            "svg",
            "expected a4, a3, letter",
        ),
        (
            [&sch[..], &["--scope", "everything"]].concat(),
            "svg",
            "invalid value 'everything'",
        ),
        // Refused once the design and report are read, still before writing.
        (
            [&sch[..], &["--timing", RPT, "--path", "4"]].concat(),
            "svg",
            "--path 4: expected 1 to 3",
        ),
        (
            [&sch[..], &["--timing", RPT, "--path", "0"]].concat(),
            "svg",
            "--path 0: expected 1 to 3",
        ),
        (
            [
                &sch[..],
                &["--scope", "selection", "--select", "u_rf/U_REG_0/ZZ"],
            ]
            .concat(),
            "svg",
            "--select u_rf/U_REG_0/ZZ: u_rf/U_REG_0 has no pin ZZ",
        ),
        (
            [&sch[..], &["--scope", "cone", "--select", "nope"]].concat(),
            "svg",
            "--select nope: no instance, port, net or pin of that name in alu_top",
        ),
    ];
    for (args, ext, why) in cases {
        let err = refused(&args, &dir, ext);
        assert!(err.contains(why), "{args:?}: {err}");
    }
    // -o naming a --lef input.
    for args in [vec![VG, "--lef", s(&lef)], vec![DEF, "--lef", s(&lef)]] {
        let o = sililand(&[&["export"], &args[..], &["-o", s(&lef)]].concat());
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            !o.status.success() && err.contains("names an input file"),
            "{err}"
        );
        assert_eq!(fs::read(&lef).unwrap(), lef_bytes);
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The size in a PNG's header, after checking its signature.
fn png_dims(bytes: &[u8]) -> (u32, u32) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&bytes[12..16], b"IHDR");
    let be = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (be(16), be(20))
}

fn render(scene: &Scene, light: bool, size: (u32, u32)) -> Pixmap {
    let bytes = encode_png(scene, light, size).unwrap();
    assert_eq!(png_dims(&bytes), size);
    Pixmap::decode_png(&bytes).unwrap()
}

fn rgb(img: &Pixmap, x: u32, y: u32) -> [u8; 3] {
    let c = img.pixel(x, y).unwrap();
    [c.red(), c.green(), c.blue()]
}

/// WCAG contrast ratio of two sRGB colours.
fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let lum = |c: [u8; 3]| {
        let lin = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn wire(points: &[(f64, f64)]) -> SceneItem {
    SceneItem {
        layer: LayerId::WIRES,
        design_ref: None,
        primitive: Primitive::Polyline {
            points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
            is_bus: false,
            stroke: Rgba::rgb(140, 220, 160),
        },
    }
}

#[test]
fn png_size_rounds_after_converting_and_holds_the_caps() {
    let size = |fit: &str, dpi: f64| png_size(Some(fit.parse().unwrap()), dpi, (2.0, 1.0));
    // Written px sizes are exact and keep their order; dpi does not touch them.
    assert_eq!(size("803x601px", 150.0).unwrap(), (803, 601));
    assert_eq!(size("601x803px", 1e9).unwrap(), (601, 803));
    // mm at dpi, rounded: A4 at 150 dpi is 1753.9 x 1240.2 px, turned to the drawing.
    assert_eq!(size("a4", 150.0).unwrap(), (1754, 1240));
    let tall = png_size(Some("a4".parse().unwrap()), 150.0, (1.0, 2.0));
    assert_eq!(tall.unwrap(), (1240, 1754));
    assert_eq!(size("10x10mm", 96.0).unwrap(), (38, 38));
    assert_eq!(size("1x1mm", 38.1).unwrap(), (2, 2));
    assert_eq!(size("1x1mm", 12.7).unwrap(), (1, 1));
    // The caps hold exactly, after rounding.
    assert_eq!(size("16384x1px", 150.0).unwrap(), (16384, 1));
    assert_eq!(size("16384.4x1px", 150.0).unwrap(), (16384, 1));
    assert_eq!(size("8192x8192px", 150.0).unwrap(), (8192, 8192));
    assert_eq!(size("16384x4096px", 150.0).unwrap(), (16384, 4096));
    for (fit, dpi) in [
        ("16385x1px", 150.0),
        ("1x16385px", 150.0),
        ("16384.5x1px", 150.0),
        ("8193x8192px", 150.0),
        ("16384x4097px", 150.0),
        ("0.4x10px", 150.0),
        ("1x1mm", 12.6),
        ("a4", f64::INFINITY),
        ("a4", f64::NAN),
        ("1e300x1e300mm", 1e300),
    ] {
        let err = size(fit, dpi).unwrap_err().to_string();
        assert!(err.contains("PNG is out of range"), "{fit} at {dpi}: {err}");
    }
    // Without --fit: the drawing's shape with a 4096 px long side, each side at least 1.
    let auto = |w, h| png_size(None, 150.0, (w, h)).unwrap();
    assert_eq!(auto(8000.0, 2000.0), (4096, 1024));
    assert_eq!(auto(100.0, 50.0), (4096, 2048));
    assert_eq!(auto(30.0, 40.0), (3072, 4096));
    assert_eq!(auto(1e7, 1.0), (4096, 1));
    assert_eq!(auto(1.0, 1e12), (1, 4096));
}

#[test]
fn png_export_writes_the_size_asked_for_in_every_view() {
    let dir = tmp("png");
    let sch = [VG, "--lib", LIB];
    let png = |args: &[&str], name: &str| {
        let out = dir.join(name);
        let o = sililand(&[&["export"], args, &["-o", s(&out)]].concat());
        let said = String::from_utf8_lossy(&o.stdout).into_owned();
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let dims = png_dims(&fs::read(&out).unwrap());
        assert!(
            said.contains(&format!("({}x{} px, ", dims.0, dims.1)),
            "{said}"
        );
        dims
    };
    let (w, h) = png(&sch, "plain.png");
    assert!(w == 4096 && (1..4096).contains(&h), "{w}x{h}");
    assert_eq!(
        png(&[&sch[..], &["--fit", "803x601px"]].concat(), "px.PNG"),
        (803, 601)
    );
    // A4 at 100 dpi: 1169.3 x 826.8 px, landscape for the wide schematic.
    let a4 = [
        &sch[..],
        &["--fit", "a4", "--dpi", "100", "--theme", "light"],
    ]
    .concat();
    assert_eq!(png(&a4, "a4.png"), (1169, 827));
    let pnr = [&sch[..], &["--mode", "pnr", "--fit", "300x200px"]].concat();
    assert_eq!(png(&pnr, "pnr.png"), (300, 200));
    let (w, h) = png(&[DEF, "--lef", LEF], "layout.png");
    assert!(w.max(h) == 4096 && w.min(h) >= 1, "{w}x{h}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn huge_and_ultra_thin_scenes_fit_whole_inside_the_image() {
    // A 1e9 µm diagonal: far below the TUI camera's smallest zoom.
    let mut huge = Scene::new(M, "huge");
    huge.isotropic_svg = true;
    huge.push(wire(&[(0.0, 0.0), (1e9, 1e9)]));
    let default = png_size(None, 150.0, natural_size(&huge)).unwrap();
    assert_eq!(default, (4096, 4096));
    let img = render(&huge, false, (400, 400));
    let page = rgb(&img, 0, 0);
    let ink = |x0: u32, y0: u32, r: u32| {
        (x0 - r..=x0 + r).any(|x| (y0 - r..=y0 + r).any(|y| rgb(&img, x, y) != page))
    };
    // A 4% margin puts each end 400 * 0.04 / 1.08 = 14.8 px in from its corner.
    assert!(ink(15, 15, 2) && ink(385, 385, 2));
    assert!(!ink(6, 6, 4) && !ink(394, 394, 4));

    // A million cells long and no height: one pixel row, drawn end to end.
    let mut thin = Scene::new(M, "thin");
    thin.push(wire(&[(0.0, 0.0), (1e6, 0.0)]));
    let size = png_size(None, 150.0, natural_size(&thin)).unwrap();
    assert_eq!(size, (4096, 1));
    let row = render(&thin, false, size);
    for x in [0, 1, 2048, 4094, 4095] {
        assert_ne!(rgb(&row, x, 0), page, "column {x}");
    }
}

#[test]
fn light_and_dark_pngs_keep_every_layer_readable() {
    let (design, top, _) = alu();
    let scene = layout_module_with_pg(&design, top, false);
    let shown = [
        LayerId::BLOCKS,
        LayerId::WIRES,
        LayerId::BUSES,
        LayerId::PORTS,
        LayerId::LABELS,
    ];
    for light in [false, true] {
        for layer in shown {
            let mut one = scene.clone();
            for l in &mut one.layers {
                l.visible = l.id == layer;
            }
            let img = render(&one, light, (1000, 402));
            let page = rgb(&img, 0, 0);
            let white = contrast(page, [255; 3]);
            assert!(if light { white == 1.0 } else { white > 15.0 }, "{page:?}");
            let best = (img.pixels().iter())
                .map(|c| contrast([c.red(), c.green(), c.blue()], page))
                .fold(0.0, f64::max);
            assert!(best >= 4.5, "{layer:?} light={light}: {best:.2}");
        }
    }
}

#[test]
fn png_refusals_leave_the_output_alone() {
    let dir = tmp("png_refuse");
    let sch = [VG, "--lib", LIB];
    let with = |extra: &[&'static str]| [&sch[..], extra].concat();
    let not_png = "--dpi does not apply without PNG output (-o *.png)";
    let cases: Vec<(Vec<&str>, &str, &str)> = vec![
        (sch.to_vec(), "png.gz", "a PNG is not gzip-compressed"),
        (sch.to_vec(), "PNG.GZ", "a PNG is not gzip-compressed"),
        (
            with(&["--theme", "plotter"]),
            "png",
            "--theme plotter does not apply to PNG output (-o *.png)",
        ),
        (
            vec![DEF, "--lef", LEF, "--cross-section", CUT],
            "Png",
            "--cross-section does not apply to PNG output (-o *.png)",
        ),
        (with(&["--dpi", "300"]), "svg", not_png),
        (with(&["--dpi", "300"]), "svg.gz", not_png),
        (with(&["--fit", "16385x1px"]), "png", "PNG is out of range"),
        (
            with(&["--fit", "8193x8192px"]),
            "png",
            "PNG is out of range",
        ),
        (
            with(&["--fit", "a3", "--dpi", "1200"]),
            "png",
            "a 14031x19843 px PNG is out of range",
        ),
        (with(&["--dpi", "0"]), "png", "pixels per inch, got 0"),
        (with(&["--dpi", "inf"]), "png", "pixels per inch, got inf"),
        (with(&["--dpi", "nan"]), "png", "pixels per inch, got nan"),
    ];
    for (args, ext, want) in cases {
        let err = refused(&args, &dir, ext);
        assert!(err.contains(want), "{args:?} -o *.{ext}: {err}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn watch_skips_exported_pngs_but_not_their_neighbours() {
    use notify::event::{ModifyKind, RenameMode};
    let event = |kind, names: &[&str]| {
        (names.iter()).fold(notify::Event::new(kind), |e, n| {
            e.add_path(PathBuf::from(n))
        })
    };
    let modify = notify::EventKind::Modify(ModifyKind::Any);
    let rename = notify::EventKind::Modify(ModifyKind::Name(RenameMode::Both));
    for png in ["top.png", "a.PNG", "out/b.Png"] {
        assert!(!is_reload_event(&event(modify, &[png])), "{png}");
    }
    assert!(is_reload_event(&event(modify, &["fooapng"])));
    assert!(is_reload_event(&event(rename, &["top.png", "top.v"])));
    assert!(is_reload_event(&event(rename, &["top.v", "top.png"])));
}
