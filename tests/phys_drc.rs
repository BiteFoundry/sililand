//! Track S4-B: ASCII DRC reports (Calibre RVE-compatible ASCII subset and
//! learning rule-box text) and their `LayerId::DRC_MARKERS` scene overlay.

use std::fs;
use std::path::{Path, PathBuf};

use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::ModuleId;
use sililand::phys::{
    DrcGeom, DrcReport, PdkPreset, PhysGeom, PhysicalLayout, chip_aabb_to_world, chip_to_world,
    load_def, load_drc, load_lef, parse_drc,
};
use sililand::scene::{Aabb, Layer, LayerId, Point, Primitive, Rgba, Scene};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn tmp(name: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("phys_drc");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, text).unwrap();
    path
}

fn drc(text: &str) -> DrcReport {
    parse_drc(text).unwrap_or_else(|e| panic!("{e:#}"))
}

fn drc_err(text: &str) -> String {
    format!("{:#}", parse_drc(text).unwrap_err())
}

fn alu_drc() -> DrcReport {
    load_drc(&fixture("synopsys/alu_drc.rve")).unwrap()
}

fn icc2() -> PhysicalLayout {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    load_def(
        &fixture("synopsys/alu_icc2.def"),
        Some(&lef),
        PdkPreset::Sky130,
    )
    .unwrap()
}

/// The DEF `DIEAREA`: the top cell's `prBoundary` rectangle, in chip μm
/// (`PhysicalLayout::bounds` also covers pins straddling the die edge).
fn die_area(layout: &PhysicalLayout) -> Aabb {
    let boundary = layout
        .layers
        .iter()
        .find(|l| l.name == "prBoundary")
        .expect("no prBoundary layer")
        .id;
    layout.cells[layout.top_cell]
        .shapes
        .iter()
        .find_map(|s| match s.geom {
            PhysGeom::Rect(b) if s.layer == boundary => Some(b),
            _ => None,
        })
        .expect("no DIEAREA")
}

fn pt(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9
}

fn edges(geom: &DrcGeom) -> &[(Point, Point)] {
    match geom {
        DrcGeom::Edges(e) => e,
        other => panic!("expected edges, got {other:?}"),
    }
}

fn drc_items(scene: &Scene) -> Vec<&Primitive> {
    scene
        .items
        .iter()
        .filter(|i| i.layer == LayerId::DRC_MARKERS)
        .map(|i| &i.primitive)
        .collect()
}

/// Points of every DRC polyline, in scene order.
fn drc_lines(scene: &Scene) -> Vec<Vec<Point>> {
    drc_items(scene)
        .into_iter()
        .filter_map(|p| match p {
            Primitive::Polyline { points, .. } => Some(points.clone()),
            _ => None,
        })
        .collect()
}

fn drc_z(scene: &Scene) -> i32 {
    scene
        .layer(LayerId::DRC_MARKERS)
        .expect("DRC layer")
        .z_order
}

/// alu_top over the chip-space window `chip` at `zoom` cells per μm, and that window in world space.
fn view(layout: &PhysicalLayout, chip: Aabb, zoom: f64) -> (Scene, Aabb) {
    let world = chip_aabb_to_world(chip);
    (layout.query_viewport(world, zoom, None, None), world)
}

// ---- Calibre RVE-compatible ASCII subset ----

#[test]
fn rve_reads_rules_descriptions_and_results_in_microns() {
    let r = drc("alu_top 1000\n\
         M1.S.1\n\
         2 2 2 Dec 14 09:30:00 2026\n\
         Metal1 spacing 0.14 um\n\
         Fix: spread the wires\n\
         p 1 4\n1000 2000\n3000 2000\n3000 2500\n1000 2500\n\
         p 2 6\n0 0\n2000 0\n2000 1000\n1000 1000\n1000 2000\n0 2000\n");
    assert_eq!(r.cell_name, "alu_top");
    assert_eq!(r.rules.len(), 1);
    assert_eq!(r.rules[0].name, "M1.S.1");
    assert_eq!(
        r.rules[0].description,
        "Metal1 spacing 0.14 um\nFix: spread the wires"
    );
    assert_eq!(r.violations.len(), 2);
    let rect = Aabb::new(1.0, 2.0, 3.0, 2.5);
    assert_eq!(r.violations[0].geom, DrcGeom::Box(rect));
    assert_eq!(r.violations[0].bbox_um, rect);
    let DrcGeom::Polygon(l_shape) = &r.violations[1].geom else {
        panic!("{:?}", r.violations[1].geom);
    };
    assert_eq!(l_shape.len(), 6);
    assert_eq!(l_shape[3], pt(1.0, 1.0));
    assert_eq!(r.violations[1].bbox_um, Aabb::new(0.0, 0.0, 2.0, 2.0));
    assert!(r.violations.iter().all(|v| v.rule_idx == 0));
    assert_eq!(r.rule(&r.violations[1]).unwrap().name, "M1.S.1");
}

#[test]
fn rve_p_is_a_box_only_for_axis_aligned_rectangles() {
    let r = drc("top 1000\nR\n4 4 0\n\
         p 1 4\n0 0\n0 1000\n2000 1000\n2000 0\n\
         p 2 5\n0 0\n2000 0\n2000 1000\n0 1000\n0 0\n\
         p 3 4\n1000 0\n2000 1000\n1000 2000\n0 1000\n\
         p 4 3\n0 0\n1000 0\n0 1000\n");
    let rect = DrcGeom::Box(Aabb::new(0.0, 0.0, 2.0, 1.0));
    assert_eq!(r.violations[0].geom, rect, "vertical-first rectangle");
    assert_eq!(r.violations[1].geom, rect, "explicitly closed rectangle");
    assert!(matches!(&r.violations[2].geom, DrcGeom::Polygon(p) if p.len() == 4));
    assert_eq!(r.violations[2].bbox_um, Aabb::new(0.0, 0.0, 2.0, 2.0));
    assert!(matches!(&r.violations[3].geom, DrcGeom::Polygon(p) if p.len() == 3));
}

#[test]
fn rve_e_1_2_is_one_violation_with_two_edges() {
    let r = drc("top 1000\nM1.S.1\n1 1 0\ne 1 2\n\
         20000 24000 26000 24000\n26000 24100 20000 24100\n");
    assert_eq!(r.violations.len(), 1);
    let e = edges(&r.violations[0].geom);
    assert_eq!(e.len(), 2);
    assert_eq!(e[0], (pt(20.0, 24.0), pt(26.0, 24.0)));
    assert!(near(e[1].0, pt(26.0, 24.1)) && near(e[1].1, pt(20.0, 24.1)));
    let b = r.violations[0].bbox_um;
    assert!(near(pt(b.min_x, b.min_y), pt(20.0, 24.0)));
    assert!(near(pt(b.max_x, b.max_y), pt(26.0, 24.1)));
}

#[test]
fn rve_mixes_p_and_e_results_under_one_rule() {
    let r = drc("top 1000\n\
         M1.S.1\n2 2 1\nmixed results\n\
         p 1 4\n0 0\n1000 0\n1000 1000\n0 1000\n\
         e 2 1\n0 2000 1000 2000\n\
         M2.W.1\n1 1 0\n\
         e 1 1\n0 0 0 1000\n");
    assert_eq!(r.rules.len(), 2);
    assert_eq!(r.violations.len(), 3);
    let idx: Vec<usize> = r.violations.iter().map(|v| v.rule_idx).collect();
    assert_eq!(idx, [0, 0, 1]);
    assert_eq!(
        r.violations[0].geom,
        DrcGeom::Box(Aabb::new(0.0, 0.0, 1.0, 1.0))
    );
    assert_eq!(edges(&r.violations[1].geom), [(pt(0.0, 2.0), pt(1.0, 2.0))]);
    assert_eq!(edges(&r.violations[2].geom), [(pt(0.0, 0.0), pt(0.0, 1.0))]);
}

#[test]
fn rve_description_counts_blank_and_comment_lines() {
    // Five physical description lines: text, blank, "#", "//" and spaces.
    let r = drc("top 1000\nR\n1 1 5\n\
         first line\n\n# hash line\n// slash line\n   \n\
         p 1 4\n0 0\n1000 0\n1000 1000\n0 1000\n");
    assert_eq!(
        r.rules[0].description,
        "first line\n# hash line\n// slash line"
    );
    assert_eq!(r.violations.len(), 1);
}

#[test]
fn rve_skips_pv_property_lines() {
    let r = drc("top 1000\nR\n2 2 0\n\
         PV 1 0.1\n\
         p 1 4\nPV area 0.5\n0 0\n1000 0\nPV 3\n1000 1000\n0 1000\n\
         PV\n\
         e 2 1\n0 0 1000 0\n");
    assert_eq!(r.violations.len(), 2);
    assert_eq!(
        r.violations[0].geom,
        DrcGeom::Box(Aabb::new(0.0, 0.0, 1.0, 1.0))
    );
    assert_eq!(edges(&r.violations[1].geom), [(pt(0.0, 0.0), pt(1.0, 0.0))]);
}

#[test]
fn rve_cn_maps_cell_coordinates_into_the_top_cell() {
    // Translation: at precision 1000, child (0, 0) is top (1.0, 0.0) um.
    let r = drc("top 1000\nR\n1 1 0\nCN child c 1 0 0 1 1000 0\ne 1 1\n0 0 1000 0\n");
    assert_eq!(edges(&r.violations[0].geom), [(pt(1.0, 0.0), pt(2.0, 0.0))]);

    // Rotation by 90 degrees CCW, (x, y) -> (-y, x), then (5, 1) um; Calibre RVE
    // writes column-major `m11 m21 m12 m22` = `0 1 -1 0`, and CN may also follow
    // the result header, as KLayout writes it.
    let r = drc("top 1000\nR\n1 1 0\np 1 4\nCN child c 0 1 -1 0 5000 1000\n\
         0 0\n2000 0\n2000 1000\n0 1000\n");
    assert_eq!(
        r.violations[0].geom,
        DrcGeom::Box(Aabb::new(4.0, 1.0, 5.0, 3.0))
    );

    // Reflection about the x axis, (x, y) -> (x, -y), then 2 um up.
    let r = drc("top 1000\nR\n1 1 0\nCN child C 1 0 0 -1 0 2000\np 1 3\n0 0\n1000 0\n0 1000\n");
    assert_eq!(
        r.violations[0].geom,
        DrcGeom::Polygon(vec![pt(0.0, 2.0), pt(1.0, 2.0), pt(0.0, 1.0)])
    );
    assert_eq!(r.violations[0].bbox_um, Aabb::new(0.0, 1.0, 1.0, 2.0));

    // Each rule starts in the top cell; without `c` (or naming only the
    // cell) the coordinates are top-cell coordinates already.
    let r = drc("top 1000\n\
         A\n1 1 0\nCN child c 1 0 0 1 9000 9000\ne 1 1\n0 0 1000 0\n\
         B\n1 1 0\ne 1 1\n0 0 1000 0\n\
         C\n2 2 0\nCN child c 1 0 0 1 9000 9000\nCN child 1 0 0 1 5000 5000\ne 1 1\n0 0 1000 0\n\
         CN child c 1 0 0 1 9000 9000\nCN top\ne 2 1\n0 0 1000 0\n");
    let got: Vec<(Point, Point)> = r.violations.iter().map(|v| edges(&v.geom)[0]).collect();
    let top = (pt(0.0, 0.0), pt(1.0, 0.0));
    assert_eq!(got, [(pt(9.0, 9.0), pt(10.0, 9.0)), top, top, top]);
}

#[test]
fn empty_header_only_and_zero_count_reports_are_clean() {
    for text in ["", "   \n\t\n", "// only comments\n# here\n"] {
        assert_eq!(drc(text), DrcReport::default(), "{text:?}");
    }
    for text in ["alu_top 1000", "alu_top 1000\n", "alu_top 1000\n\n  \n"] {
        let r = drc(text);
        assert_eq!(r.cell_name, "alu_top");
        assert!(r.rules.is_empty() && r.violations.is_empty(), "{text:?}");
    }
    let r = drc("alu_top 1000\nM1.S.1\n0 0 1 Dec 14 2026\nclean rule\nM2.W.1\n0 0 0\n");
    assert_eq!(r.rules.len(), 2);
    assert_eq!(r.rules[0].description, "clean rule");
    assert!(r.violations.is_empty());
}

// ---- learning rule-box text ----

#[test]
fn rule_box_reads_project_syntax() {
    let r = drc("# learning DRC deck\n\
         UNITS 1000\n\
         RULE M1.S.1 : Metal1 spacing below 0.14 um\n\
         BOX 0 0 2000 1000\n\
         EDGE 0 3000 4000 3000\n\
         // a polygon naming its own rule\n\
         POLYGON 0 0 2000 0 2000 1000 1000 1000 1000 2000 0 2000 VIA1.E.1\n\
         BOX 3000 3000 1000 1000 M2.W.1\n\
         EDGE 0 0 0 1000\n");
    let names: Vec<&str> = r.rules.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["M1.S.1", "VIA1.E.1", "M2.W.1"]);
    assert_eq!(r.rules[0].description, "Metal1 spacing below 0.14 um");
    let idx: Vec<usize> = r.violations.iter().map(|v| v.rule_idx).collect();
    assert_eq!(idx, [0, 0, 1, 2, 0]);
    assert_eq!(
        r.violations[0].geom,
        DrcGeom::Box(Aabb::new(0.0, 0.0, 2.0, 1.0))
    );
    assert_eq!(edges(&r.violations[1].geom), [(pt(0.0, 3.0), pt(4.0, 3.0))]);
    assert!(matches!(&r.violations[2].geom, DrcGeom::Polygon(p) if p.len() == 6));
    assert_eq!(r.violations[2].bbox_um, Aabb::new(0.0, 0.0, 2.0, 2.0));
    // Corners in either order make the same box.
    assert_eq!(
        r.violations[3].geom,
        DrcGeom::Box(Aabb::new(1.0, 1.0, 3.0, 3.0))
    );
}

#[test]
fn rule_box_keywords_ignore_case_and_default_to_microns() {
    let r =
        drc("rule A\nbox 1.5 2 3.5 4\nPrecision 10\nedge 0 0 10 0\nRULE A : late description\n");
    assert_eq!(r.rules.len(), 1);
    assert_eq!(r.rules[0].description, "late description");
    assert_eq!(
        r.violations[0].geom,
        DrcGeom::Box(Aabb::new(1.5, 2.0, 3.5, 4.0))
    );
    assert_eq!(edges(&r.violations[1].geom), [(pt(0.0, 0.0), pt(1.0, 0.0))]);
}

#[test]
fn rule_box_reads_klayout_value_style() {
    let r = drc("M2.W.1: (5,5;6,6.5)\n\
         RULE M1.S.1\n\
         box: (1.5,2;3.5,4)\n\
         edge: ( 0, 0 ; 10, 0 )\n\
         polygon: (0,0;2,0;1,2)\n\
         M2.W.1: (7,7;8,8)\n");
    let names: Vec<&str> = r.rules.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["M2.W.1", "M1.S.1"]);
    let idx: Vec<usize> = r.violations.iter().map(|v| v.rule_idx).collect();
    assert_eq!(idx, [0, 1, 1, 1, 0]);
    assert_eq!(
        r.violations[0].geom,
        DrcGeom::Box(Aabb::new(5.0, 5.0, 6.0, 6.5))
    );
    assert_eq!(
        r.violations[1].geom,
        DrcGeom::Box(Aabb::new(1.5, 2.0, 3.5, 4.0))
    );
    assert_eq!(
        edges(&r.violations[2].geom),
        [(pt(0.0, 0.0), pt(10.0, 0.0))]
    );
    assert!(matches!(&r.violations[3].geom, DrcGeom::Polygon(p) if p.len() == 3));
    assert_eq!(
        r.violations[4].geom,
        DrcGeom::Box(Aabb::new(7.0, 7.0, 8.0, 8.0))
    );
}

// ---- diagnostics ----

#[test]
fn malformed_reports_fail_once_with_the_line_number() {
    let cases = [
        // truncated p / e
        (
            "top 1000\nR\n1 1 0\np 1 4\n0 0\n1000 0\n",
            "line 4: `p 1 4` ends after 2 of 4 vertices",
        ),
        (
            "top 1000\nR\n1 1 0\ne 1 2\n0 0 1000 0\n",
            "line 4: `e 1 2` ends after 1 of 2 edges",
        ),
        // malformed result headers
        (
            "top 1000\nR\n1 1 0\np 1\n0 0\n",
            "line 4: expected `p <idx> <vertices>`",
        ),
        (
            "top 1000\nR\n1 1 0\np 1 2\n0 0\n1000 0\n",
            "line 4: expected `p <idx> <vertices>`",
        ),
        (
            "top 1000\nR\n1 1 0\nx 1 4\n",
            "line 4: expected `p <idx> <vertices>`",
        ),
        // bad coordinates
        (
            "top 1000\nR\n1 1 0\np 1 3\n0 0\n0 abc\n1000 0\n",
            "line 6: expected 2 numbers, found `0 abc`",
        ),
        (
            "top 1000\nR\n1 1 0\ne 1 1\n0 0 1000\n",
            "line 5: expected 4 numbers, found `0 0 1000`",
        ),
        (
            "top 1000\nR\n1 1 0\np 1 3\nCN child c 1 0 0 1 x 0\n",
            "line 5: expected 6 numbers, found `1 0 0 1 x 0`",
        ),
        // non-positive or non-finite precision and units
        (
            "top 0\n",
            "line 1: RVE precision must be a positive finite number, got `0`",
        ),
        (
            "\n\ntop -1000\n",
            "line 3: RVE precision must be a positive finite number, got `-1000`",
        ),
        (
            "top inf\n",
            "line 1: RVE precision must be a positive finite number",
        ),
        (
            "UNITS 0\n",
            "line 1: UNITS must be a positive finite number, got `0`",
        ),
        (
            "RULE A\nPRECISION -5\n",
            "line 2: PRECISION must be a positive finite number",
        ),
        // RVE rule headers, descriptions and counts
        (
            "top 1000\nR\n",
            "line 2: rule `R` has no `<count> <orig_count> <comment_lines>` line",
        ),
        (
            "top 1000\nR\n1 one 0\n",
            "line 3: rule `R` has no `<count> <orig_count> <comment_lines>` line, found `1 one 0`",
        ),
        (
            "top 1000\nR\n0 0 3\nonly one\n",
            "line 4: rule `R` ends inside its 3 description lines",
        ),
        (
            "top 1000\nR\n2 2 0\ne 1 1\n0 0 1000 0\n",
            "line 5: rule `R` ends after 1 of 2 results",
        ),
        // rule-box statements
        ("BOX 0 0 1 1\n", "line 1: no rule for this violation"),
        (
            "RULE A\nBOX 0 0 1\n",
            "line 2: expected 4 numbers, found `0 0`",
        ),
        (
            "RULE A\nPOLYGON 0 0 1 1\n",
            "line 2: POLYGON needs at least 3 `x y` vertices",
        ),
        (
            "RULE A\nbox: (0,0;1,1\n",
            "line 2: expected `box: (x0,y0;x1,y1)`",
        ), // neither format
        (
            "hello DRC world\n",
            "line 1: expected a `<cell> <precision>` Calibre RVE header",
        ),
    ];
    for (text, want) in cases {
        let err = drc_err(text);
        assert!(err.starts_with(want), "{text:?}: {err}");
        assert_eq!(err.lines().count(), 1, "{err}");
    }
}

#[test]
fn a_chosen_format_never_falls_back_to_the_other() {
    // An RVE report whose rule is named like a rule-box keyword stays RVE.
    let err = drc_err("top 1000\nBOX\n1 1 0\nBOX 0 0 1000 1000\n");
    assert!(
        err.starts_with("line 4: expected `p <idx> <vertices>`"),
        "{err}"
    );
    // Rule-box text does not switch to RVE on an RVE-looking line.
    let err = drc_err("RULE A\nalu_top 1000\n");
    assert!(
        err.starts_with("line 2: expected a rule-box statement"),
        "{err}"
    );
    // A truncated RVE result is an RVE error, never a rule-box retry.
    let err = drc_err("alu_top 1000\nR\n1 1 0\np 1 4\n0 0\n");
    assert_eq!(err, "line 4: `p 1 4` ends after 1 of 4 vertices");
}

#[test]
fn load_drc_reports_the_path_and_line() {
    let missing = fixture("synopsys/no_such_report.rve");
    let err = format!("{:#}", load_drc(&missing).unwrap_err());
    assert!(
        err.starts_with("failed to read DRC report") && err.contains("no_such_report.rve"),
        "{err}"
    );

    let bad = tmp(
        "truncated.rve",
        "alu_top 1000\nM1.S.1\n1 1 0\ne 1 2\n0 0 1000 0\n",
    );
    let err = format!("{:#}", load_drc(&bad).unwrap_err());
    assert_eq!(
        err,
        format!("{}:4: `e 1 2` ends after 1 of 2 edges", bad.display())
    );

    let good = tmp("good.drc", "alu_top 1000\nR\n1 1 0\ne 1 1\n0 0 1000 0\n");
    assert_eq!(load_drc(&good).unwrap().violations.len(), 1);
}

// ---- fixtures/synopsys/alu_drc.rve ----

#[test]
fn alu_drc_fixture_has_four_rules_with_one_violation_each_inside_the_die() {
    let r = alu_drc();
    assert_eq!(r.cell_name, "alu_top");
    let names: Vec<&str> = r.rules.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["M1.S.1", "M2.W.1", "VIA1.E.1", "POLY.D.1"]);
    assert!(
        r.rules.iter().all(|r| r.description.lines().count() == 2),
        "{:?}",
        r.rules
    );
    assert_eq!(r.violations.len(), 4);
    let idx: Vec<usize> = r.violations.iter().map(|v| v.rule_idx).collect();
    assert_eq!(idx, [0, 1, 2, 3]);
    assert_eq!(edges(&r.violations[0].geom).len(), 2);
    assert!(matches!(r.violations[1].geom, DrcGeom::Box(_)));
    assert!(matches!(&r.violations[2].geom, DrcGeom::Polygon(p) if p.len() == 6));
    assert_eq!(edges(&r.violations[3].geom).len(), 1);

    let die = die_area(&icc2());
    assert_eq!(die, Aabb::new(0.0, 0.0, 80.0, 50.0));
    // M1.S.1 near met1, M2.W.1 near met2, VIA1.E.1 in u_alu, POLY.D.1 in ROW_1.
    let regions = [
        Aabb::new(20.0, 22.0, 26.0, 25.0),
        Aabb::new(42.0, 28.0, 46.0, 30.0),
        Aabb::new(58.0, 20.0, 60.0, 22.0),
        Aabb::new(14.0, 36.0, 18.0, 38.0),
    ];
    for (v, region) in r.violations.iter().zip(regions) {
        let b = v.bbox_um;
        assert!(
            b.min_x > die.min_x
                && b.max_x < die.max_x
                && b.min_y > die.min_y
                && b.max_y < die.max_y,
            "{b:?} outside the die"
        );
        assert!(
            b.min_x >= region.min_x
                && b.max_x <= region.max_x
                && b.min_y >= region.min_y
                && b.max_y <= region.max_y,
            "{b:?} outside {region:?}"
        );
    }
}

// ---- append_to_scene ----

#[test]
fn append_to_scene_keeps_only_violations_in_the_viewport() {
    let layout = icc2();
    let r = alu_drc();
    // A TUI viewport around M1.S.1 alone.
    let (mut scene, area) = view(&layout, Aabb::new(18.0, 20.0, 28.0, 27.0), 4.0);
    r.append_to_scene(&mut scene, Some(area), None);
    assert_eq!(drc_items(&scene).len(), 2);
    assert_eq!(drc_lines(&scene).len(), 2);

    let (mut empty, area) = view(&layout, Aabb::new(0.0, 0.0, 5.0, 5.0), 4.0);
    r.append_to_scene(&mut empty, Some(area), None);
    assert!(drc_items(&empty).is_empty());

    // `None` (SVG export) keeps every violation, on screen or not.
    let (mut all, _) = view(&layout, Aabb::new(18.0, 20.0, 28.0, 27.0), 4.0);
    r.append_to_scene(&mut all, None, None);
    assert_eq!(drc_items(&all).len(), 2 + 1 + 1 + 1);
}

#[test]
fn tiny_violation_stays_visible_when_zoomed_out() {
    let layout = icc2();
    // 0.01 um wide: 0.005 screen cells at 0.5 cells per um, far below the
    // shape LOD threshold that the physical query applies.
    let r = drc("RULE TINY\nBOX 40 25 40.01 25.01\n");
    let (mut scene, area) = view(&layout, Aabb::new(0.0, 0.0, 80.0, 50.0), 0.5);
    r.append_to_scene(&mut scene, Some(area), None);
    let items = drc_items(&scene);
    assert_eq!(items.len(), 1);
    let Primitive::Rect { min, max, .. } = items[0] else {
        panic!("{:?}", items[0]);
    };
    assert!(near(*min, pt(40.0, -25.01)) && near(*max, pt(40.01, -25.0)));
}

#[test]
fn edge_violation_draws_one_two_point_polyline_per_edge() {
    let r = alu_drc();
    let mut scene = Scene::new(ModuleId(0), "drc");
    r.append_to_scene(&mut scene, None, None);
    let lines = drc_lines(&scene);
    // Two separate segments for M1.S.1's `e 1 2`, one for POLY.D.1; never a
    // four-point line bridging the two M1.S.1 edges.
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().all(|l| l.len() == 2), "{lines:?}");
    for (line, &(a, b)) in lines.iter().zip(edges(&r.violations[0].geom)) {
        assert_eq!(*line, vec![chip_to_world(a), chip_to_world(b)]);
    }
}

#[test]
fn markers_leave_bounds_and_base_items_alone() {
    let layout = icc2();
    let mut scene = layout.export_scene(None).unwrap();
    let before = scene.clone();
    alu_drc().append_to_scene(&mut scene, None, Some(0));
    assert_eq!(scene.bounds, before.bounds);
    assert_eq!(scene.items[..before.items.len()], before.items[..]);
    let added = &scene.items[before.items.len()..];
    assert!(!added.is_empty());
    assert!(
        added
            .iter()
            .all(|i| i.layer == LayerId::DRC_MARKERS && i.design_ref.is_none())
    );
}

#[test]
fn selected_violation_is_yellow_with_a_rule_label() {
    let mut scene = Scene::new(ModuleId(0), "sel");
    alu_drc().append_to_scene(&mut scene, None, Some(1));
    let labels: Vec<&str> = drc_items(&scene)
        .into_iter()
        .filter_map(|p| match p {
            Primitive::Label { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(labels, ["#2 M2.W.1"]);
    let rect = drc_items(&scene)
        .into_iter()
        .find(|p| matches!(p, Primitive::Rect { .. }));
    let Some(Primitive::Rect { stroke, .. }) = rect else {
        panic!("no M2.W.1 box");
    };
    assert_eq!(*stroke, Rgba::rgb(255, 240, 80));
}

fn base(id: LayerId, z_order: i32) -> Layer {
    Layer {
        id,
        name: "base".into(),
        z_order,
        visible: true,
        color: Rgba::rgb(1, 2, 3),
        opacity: 255,
    }
}

#[test]
fn drc_layer_sits_above_base_layers_without_overflow() {
    let r = drc("RULE A\nBOX 0 0 1 1\n");
    let z_with = |layers: Vec<Layer>| {
        let mut scene = Scene::new(ModuleId(0), "z");
        scene.layers = layers;
        r.append_to_scene(&mut scene, None, None);
        drc_z(&scene)
    };
    assert_eq!(z_with(vec![base(LayerId::PHYS_BASE, 2000)]), 2040);
    // Overlay layers do not lift it.
    assert_eq!(
        z_with(vec![
            base(LayerId::PHYS_BASE, 2000),
            base(LayerId::TIMING_PATH, 9000)
        ]),
        2040
    );
    assert_eq!(z_with(vec![base(LayerId::PHYS_BASE, i32::MAX)]), i32::MAX);
    assert_eq!(z_with(Vec::new()), 1000);

    let mut scene = icc2().export_scene(None).unwrap();
    r.append_to_scene(&mut scene, None, None);
    r.append_to_scene(&mut scene, None, None);
    let drc_layers = scene
        .layers
        .iter()
        .filter(|l| l.id == LayerId::DRC_MARKERS)
        .count();
    assert_eq!(drc_layers, 1);
    let z = drc_z(&scene);
    assert!(
        scene
            .layers
            .iter()
            .filter(|l| !l.id.is_overlay())
            .all(|l| l.z_order < z)
    );
}

/// The `<g id="layer-drc">` group of an SVG document.
fn drc_group(svg: &str) -> &str {
    let start = svg.find(r#"<g id="layer-drc">"#).expect("no DRC group");
    let len = svg[start..].find("</g>").unwrap();
    &svg[start..start + len]
}

#[test]
fn svg_export_writes_drc_marker_coordinates() {
    let layout = icc2();
    let plain = export_svg(&layout.export_scene(None).unwrap(), SvgTheme::Dark);
    assert!(!plain.contains("layer-drc"));
    assert!(!plain.contains("#ff4080"));

    let mut scene = layout.export_scene(None).unwrap();
    alu_drc().append_to_scene(&mut scene, None, None);
    let svg = export_svg(&scene, SvgTheme::Dark);
    let g = drc_group(&svg);
    // M1.S.1's two edges and POLY.D.1's one, M2.W.1's box, VIA1.E.1's polygon.
    assert_eq!(g.matches("<polyline").count(), 3, "{g}");
    assert_eq!(g.matches("<rect").count(), 1, "{g}");
    assert_eq!(g.matches("<polygon").count(), 1, "{g}");
    for want in [
        r#"<polyline points="200.000,-240.000 260.000,-240.000""#,
        r#"<polyline points="260.000,-241.000 200.000,-241.000""#,
        r#"<polyline points="140.000,-370.000 180.000,-370.000""#,
        r#"<rect x="420.000" y="-291.000" width="40.000" height="1.000""#,
        r#"<polygon points="585.000,-205.000 595.000,-205.000 595.000,-215.000 590.000,-215.000 590.000,-210.000 585.000,-210.000""#,
        r##"stroke="#ff4080""##,
    ] {
        assert!(g.contains(want), "missing {want} in {g}");
    }
}
