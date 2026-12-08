use std::path::{Path, PathBuf};

use gds21::{
    GdsArrayRef, GdsBoundary, GdsBox, GdsElement, GdsLibrary, GdsPath, GdsPoint, GdsStrans,
    GdsStruct, GdsStructRef, GdsTextElem, GdsUnits,
};
use sililand::phys::{
    Affine2d, CellRef, PdkPreset, PdkStack, PhysGeom, PhysicalLayout, chip_aabb_to_world, load_def,
    load_def_unindexed, load_gds, load_gds_unindexed,
};
use sililand::scene::{Aabb, Anchor, Point};
use smol_str::SmolStr;

// ---- GDSII builders (DBU = 1 nm) ----

fn poly(layer: i16, datatype: i16, pts: &[(i32, i32)]) -> GdsElement {
    let mut xy = GdsPoint::vec(pts);
    xy.push(xy[0].clone());
    GdsElement::GdsBoundary(GdsBoundary {
        layer,
        datatype,
        xy,
        ..Default::default()
    })
}

fn rect(layer: i16, datatype: i16, (x0, y0): (i32, i32), (x1, y1): (i32, i32)) -> GdsElement {
    poly(layer, datatype, &[(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
}

fn text(layer: i16, texttype: i16, s: &str, (x, y): (i32, i32)) -> GdsElement {
    GdsElement::GdsTextElem(GdsTextElem {
        string: s.into(),
        layer,
        texttype,
        xy: GdsPoint::new(x, y),
        ..Default::default()
    })
}

fn path(layer: i16, width: Option<i32>, path_type: Option<i16>, pts: &[(i32, i32)]) -> GdsElement {
    GdsElement::GdsPath(GdsPath {
        layer,
        datatype: 20,
        xy: GdsPoint::vec(pts),
        width,
        path_type,
        ..Default::default()
    })
}

fn strans(angle: f64, reflected: bool, mag: f64) -> Option<GdsStrans> {
    Some(GdsStrans {
        reflected,
        angle: (angle != 0.0).then_some(angle),
        mag: (mag != 1.0).then_some(mag),
        ..Default::default()
    })
}

fn sref(name: &str, (x, y): (i32, i32), strans: Option<GdsStrans>) -> GdsElement {
    GdsElement::GdsStructRef(GdsStructRef {
        name: name.into(),
        xy: GdsPoint::new(x, y),
        strans,
        ..Default::default()
    })
}

fn aref(name: &str, xy: [(i32, i32); 3], cols: i16, rows: i16) -> GdsElement {
    GdsElement::GdsArrayRef(GdsArrayRef {
        name: name.into(),
        xy: xy.map(|(x, y)| GdsPoint::new(x, y)),
        cols,
        rows,
        ..Default::default()
    })
}

fn cell(name: &str, elems: Vec<GdsElement>) -> GdsStruct {
    GdsStruct {
        name: name.into(),
        elems,
        ..Default::default()
    }
}

fn library(structs: Vec<GdsStruct>) -> GdsLibrary {
    let mut lib = GdsLibrary::new("sililand");
    lib.structs = structs;
    lib
}

const DIFF: i16 = 65;
const POLY: i16 = 66;
const MET1: i16 = 68;
const MET2: i16 = 69;

/// Source of `fixtures/layout/sample_chip.gds` (regenerate with
/// `cargo test --test phys_gds -- --ignored regenerate_sample_chip_fixture`).
fn sample_chip_library() -> GdsLibrary {
    let inv = cell(
        "inv_cell",
        vec![
            rect(DIFF, 20, (200, 400), (1200, 1000)),
            rect(DIFF, 20, (200, 1600), (1200, 2300)),
            // L-shaped gate: vertical poly with an input foot to the left.
            poly(
                POLY,
                20,
                &[
                    (200, 250),
                    (800, 250),
                    (800, 2450),
                    (650, 2450),
                    (650, 450),
                    (200, 450),
                ],
            ),
            rect(MET1, 20, (0, -240), (1380, 240)),
            rect(MET1, 20, (0, 2480), (1380, 2960)),
            rect(MET1, 20, (1000, 400), (1170, 2300)),
            rect(MET1, 44, (1010, 1300), (1160, 1450)),
            rect(MET2, 20, (940, 1250), (1230, 1500)),
            text(POLY, 20, "IN", (300, 350)),
            text(MET1, 20, "OUT", (1085, 1375)),
        ],
    );
    let top = cell(
        "top_chip",
        vec![
            sref("inv_cell", (0, 6000), strans(90.0, true, 1.0)),
            aref("inv_cell", [(5000, 0), (9500, 0), (5000, 6400)], 3, 2),
            // Width-bearing met2 route: two Manhattan segments and one 45-degree segment.
            path(
                MET2,
                Some(300),
                None,
                &[(0, 1000), (4000, 1000), (4000, 3000), (6000, 5000)],
            ),
            text(MET2, 20, "VDD", (0, 3000)),
            text(MET2, 20, "VSS", (0, 0)),
        ],
    );
    library(vec![inv, top])
}

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/sample_chip.gds")
}

fn load_sample() -> PhysicalLayout {
    load_gds(&fixture_path(), None, PdkPreset::Sky130).unwrap()
}

/// Saves `lib` to a per-test temp file and loads it.
fn load_temp(tag: &str, lib: &GdsLibrary, top: Option<&str>) -> anyhow::Result<PhysicalLayout> {
    let path = std::env::temp_dir().join(format!(
        "sililand_phys_gds_{}_{tag}.gds",
        std::process::id()
    ));
    lib.save(&path).unwrap();
    let layout = load_gds(&path, top, PdkPreset::Sky130);
    std::fs::remove_file(&path).unwrap();
    layout
}

fn assert_close(a: Aabb, b: Aabb) {
    let d = [
        a.min_x - b.min_x,
        a.min_y - b.min_y,
        a.max_x - b.max_x,
        a.max_y - b.max_y,
    ];
    assert!(d.iter().all(|v| v.abs() < 1e-9), "{a:?} != {b:?}");
}

fn assert_point(a: Point, b: Point) {
    assert!(
        (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9,
        "{a:?} != {b:?}"
    );
}

fn cell_named(layout: &PhysicalLayout, name: &str) -> usize {
    layout.cells.iter().position(|c| c.name == name).unwrap()
}

fn pdk_layer_name(layer: i16, datatype: i16) -> SmolStr {
    let mut stack = PdkStack::from_preset(PdkPreset::Sky130);
    let id = stack.resolve_gds(layer, datatype);
    stack
        .layers
        .iter()
        .find(|l| l.id == id)
        .unwrap()
        .name
        .clone()
}

fn layer_name(layout: &PhysicalLayout, id: sililand::scene::LayerId) -> SmolStr {
    layout
        .layers
        .iter()
        .find(|l| l.id == id)
        .unwrap()
        .name
        .clone()
}

// ---- Fixture ----

#[test]
#[ignore = "writes fixtures/layout/sample_chip.gds"]
fn regenerate_sample_chip_fixture() {
    sample_chip_library().save(fixture_path()).unwrap();
}

#[test]
fn fixture_is_compact_binary_matching_generator() {
    let bytes = std::fs::read(fixture_path()).unwrap();
    assert!(bytes.len() < 10 * 1024, "fixture is {} bytes", bytes.len());
    let loaded = GdsLibrary::load(fixture_path()).unwrap();
    let expected = sample_chip_library();
    assert_eq!(loaded.units, expected.units);
    let shape = |lib: &GdsLibrary| -> Vec<(String, Vec<GdsElement>)> {
        lib.structs
            .iter()
            .map(|s| (s.name.clone(), s.elems.clone()))
            .collect()
    };
    assert_eq!(shape(&loaded), shape(&expected));
}

#[test]
fn sample_chip_selects_top_and_keeps_refs_lazy() {
    let layout = load_sample();
    assert_eq!(layout.title, "top_chip");
    assert_eq!(layout.cells.len(), 2, "SREF/AREF must not be flattened");
    let top = &layout.cells[layout.top_cell];
    let inv = cell_named(&layout, "inv_cell");
    assert_eq!(top.name, "top_chip");
    assert_eq!(layout.cells[inv].shapes.len(), 10);
    assert_eq!(
        top.shapes.len(),
        3,
        "top holds only its own path and labels"
    );
    assert_eq!(top.refs.len(), 2);

    let s = &top.refs[0];
    assert_eq!((s.cell_idx, s.cols, s.rows), (inv, 1, 1));
    assert_eq!((s.angle_deg, s.reflect_x, s.mag), (90.0, true, 1.0));
    assert_point(s.origin, Point::new(0.0, 6.0));
    // inv bbox (0,-0.24)-(1.38,2.96), mirrored then rotated 90°, moved to (0, 6).
    assert_close(s.parent_bbox, Aabb::new(-0.24, 6.0, 2.96, 7.38));

    let a = &top.refs[1];
    assert_eq!((a.cell_idx, a.cols, a.rows), (inv, 3, 2));
    assert_point(a.origin, Point::new(5.0, 0.0));
    assert_point(a.col_step, Point::new(1.5, 0.0));
    assert_point(a.row_step, Point::new(0.0, 3.2));
    assert_close(a.parent_bbox, Aabb::new(5.0, -0.24, 9.38, 6.16));

    assert_eq!(layout.components.len(), 2);
    for (i, (r, c)) in top.refs.iter().zip(&layout.components).enumerate() {
        assert_eq!(r.comp_id, Some(i as u32));
        assert_eq!(c.id, i as u32);
        assert_eq!(c.macro_name, "inv_cell");
        assert_eq!(c.bbox, chip_aabb_to_world(r.parent_bbox));
        assert_eq!(c.origin_um, r.origin);
    }
    assert_eq!(layout.components[0].orient, "MX R90");

    // Chip bbox covers both instances and the met2 path; bounds are in screen-world (Y flipped).
    let chip = top.local_bbox;
    assert_close(chip, Aabb::new(-0.24, -0.24, 9.38, 7.38));
    assert_eq!(layout.bounds, chip_aabb_to_world(chip));
    assert!(layout.bounds.width() > 0.0 && layout.bounds.height() > 0.0);
    assert!(layout.nets.is_empty());
}

#[test]
fn sample_chip_resolves_sky130_layers() {
    let layout = load_sample();
    let names: Vec<SmolStr> = layout.layers.iter().map(|l| l.name.clone()).collect();
    assert_eq!(layout.layers.len(), 5, "{names:?}");
    for (l, dt) in [(65, 20), (66, 20), (68, 20), (68, 44), (69, 20)] {
        assert!(
            names.contains(&pdk_layer_name(l, dt)),
            "{l}/{dt} missing in {names:?}"
        );
    }
    assert!(
        layout
            .layers
            .windows(2)
            .all(|w| (w[0].z_order, w[0].id) <= (w[1].z_order, w[1].id))
    );
    for c in &layout.cells {
        for s in &c.shapes {
            assert!(layout.layers.iter().any(|l| l.id == s.layer));
            assert_eq!(s.bbox, s.geom.bbox());
        }
        assert_eq!(c.shape_tree.size(), c.shapes.len());
    }
}

#[test]
fn unindexed_loads_skip_the_r_trees_and_export_the_same_scene() {
    let def = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/alu_sky130.def");
    let pdk = PdkPreset::Sky130;
    for (indexed, unindexed) in [
        (
            load_sample(),
            load_gds_unindexed(&fixture_path(), None, pdk).unwrap(),
        ),
        (
            load_def(&def, None, pdk).unwrap(),
            load_def_unindexed(&def, None, pdk).unwrap(),
        ),
    ] {
        assert!(unindexed.cells.iter().any(|c| !c.shapes.is_empty()));
        assert!(unindexed.cells.iter().all(|c| c.shape_tree.size() == 0));
        assert!(
            indexed
                .cells
                .iter()
                .all(|c| c.shape_tree.size() == c.shapes.len())
        );
        assert_eq!(
            unindexed.export_scene(None).unwrap().items,
            indexed.export_scene(None).unwrap().items
        );
    }
}

#[test]
fn sample_chip_converts_boundary_path_and_text() {
    let layout = load_sample();
    let inv = &layout.cells[cell_named(&layout, "inv_cell")];
    let top = &layout.cells[layout.top_cell];

    let rects = inv
        .shapes
        .iter()
        .filter(|s| matches!(s.geom, PhysGeom::Rect(_)))
        .count();
    assert_eq!(rects, 7);
    let l_shape = inv
        .shapes
        .iter()
        .find(|s| matches!(s.geom, PhysGeom::Polygon(_)))
        .unwrap();
    assert_eq!(layer_name(&layout, l_shape.layer), pdk_layer_name(66, 20));
    let PhysGeom::Polygon(pts) = &l_shape.geom else {
        unreachable!()
    };
    assert_eq!(pts.len(), 6);
    assert_point(pts[4], Point::new(0.65, 0.45));
    assert_close(l_shape.bbox, Aabb::new(0.2, 0.25, 0.8, 2.45));
    let via = inv
        .shapes
        .iter()
        .find(|s| layer_name(&layout, s.layer) == pdk_layer_name(68, 44))
        .unwrap();
    assert_eq!(via.geom, PhysGeom::Rect(via.bbox));
    assert_close(via.bbox, Aabb::new(1.01, 1.3, 1.16, 1.45));

    // PATH -> closed 0.3 μm ribbon: 4 left + 4 right vertices.
    let wire = top
        .shapes
        .iter()
        .find(|s| matches!(s.geom, PhysGeom::Polygon(_)))
        .unwrap();
    assert_eq!(layer_name(&layout, wire.layer), pdk_layer_name(69, 20));
    let PhysGeom::Polygon(ribbon) = &wire.geom else {
        unreachable!()
    };
    assert_eq!(ribbon.len(), 8);
    // Flush start: left/right edges 0.3 μm apart across the centerline start (0, 1).
    assert_point(ribbon[0], Point::new(0.0, 1.15));
    assert_point(ribbon[7], Point::new(0.0, 0.85));
    // Square outer corner on the Manhattan bend at (4, 1).
    assert_point(ribbon[1], Point::new(3.85, 1.15));
    assert_point(ribbon[6], Point::new(4.15, 0.85));
    // 45° end at (6, 5): offset ±0.15 along the diagonal normal.
    let h = 0.15 / 2f64.sqrt();
    assert_point(ribbon[3], Point::new(6.0 - h, 5.0 + h));
    assert_point(ribbon[4], Point::new(6.0 + h, 5.0 - h));
    assert_close(wire.bbox, Aabb::new(0.0, 0.85, 6.0 + h, 5.0 + h));

    let labels: Vec<(String, Point, Anchor)> = layout
        .cells
        .iter()
        .flat_map(|c| &c.shapes)
        .filter_map(|s| match &s.geom {
            PhysGeom::Label { pos, text, anchor } => Some((text.to_string(), *pos, *anchor)),
            _ => None,
        })
        .collect();
    let mut texts: Vec<&str> = labels.iter().map(|(t, _, _)| t.as_str()).collect();
    texts.sort();
    assert_eq!(texts, ["IN", "OUT", "VDD", "VSS"]);
    assert!(labels.iter().all(|(_, _, a)| *a == Anchor::Left));
    let out = labels.iter().find(|(t, _, _)| t == "OUT").unwrap();
    assert_point(out.1, Point::new(1.085, 1.375));
}

// ---- Transforms on generated libraries ----

fn leaf() -> GdsStruct {
    // 2 x 1 μm rectangle at the origin.
    cell("leaf", vec![rect(MET1, 20, (0, 0), (2000, 1000))])
}

fn refs_of(layout: &PhysicalLayout) -> &[CellRef] {
    &layout.cells[layout.top_cell].refs
}

#[test]
fn sref_rotation_reflection_and_magnification() {
    let lib = library(vec![
        leaf(),
        cell(
            "parent",
            vec![
                sref("leaf", (10_000, 0), strans(90.0, false, 1.0)),
                sref("leaf", (0, -5_000), strans(0.0, true, 1.0)),
                sref("leaf", (20_000, 0), strans(0.0, false, 2.0)),
                sref("leaf", (30_000, 0), strans(90.0, true, 1.0)),
            ],
        ),
    ]);
    let layout = load_temp("sref", &lib, None).unwrap();
    assert_eq!(layout.title, "parent");
    let refs = refs_of(&layout);

    // 90° CCW: (x, y) -> (-y, x), then translate by (10, 0).
    let r = &refs[0];
    assert_eq!((r.angle_deg, r.reflect_x, r.mag), (90.0, false, 1.0));
    assert_close(r.parent_bbox, Aabb::new(9.0, 0.0, 10.0, 2.0));
    let t = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
    assert_point(t.apply(Point::new(2.0, 0.0)), Point::new(10.0, 2.0));
    assert_point(t.apply(Point::new(0.0, 1.0)), Point::new(9.0, 0.0));

    // X reflection: (x, y) -> (x, -y), then translate by (0, -5).
    let r = &refs[1];
    assert!(r.reflect_x);
    assert_close(r.parent_bbox, Aabb::new(0.0, -6.0, 2.0, -5.0));

    let r = &refs[2];
    assert_eq!(r.mag, 2.0);
    assert_close(r.parent_bbox, Aabb::new(20.0, 0.0, 24.0, 2.0));

    // Reflect first, then rotate: (x, y) -> (x, -y) -> (y, x).
    let r = &refs[3];
    assert_close(r.parent_bbox, Aabb::new(30.0, 0.0, 31.0, 2.0));
    let t = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
    assert_point(t.apply(Point::new(2.0, 1.0)), Point::new(31.0, 2.0));
}

#[test]
fn aref_steps_come_from_the_three_reference_points() {
    let lib = library(vec![
        leaf(),
        cell(
            "parent",
            vec![
                aref("leaf", [(0, 0), (9_000, 0), (0, 4_000)], 3, 2),
                // Skewed lattice: col_step (2, 1), row_step (-1, 2).
                aref(
                    "leaf",
                    [(20_000, 0), (26_000, 3_000), (19_000, 2_000)],
                    3,
                    1,
                ),
            ],
        ),
    ]);
    let layout = load_temp("aref", &lib, None).unwrap();
    let refs = refs_of(&layout);

    let a = &refs[0];
    assert_eq!((a.cols, a.rows), (3, 2));
    assert_point(a.col_step, Point::new(3.0, 0.0));
    assert_point(a.row_step, Point::new(0.0, 2.0));
    assert_close(a.parent_bbox, Aabb::new(0.0, 0.0, 8.0, 3.0));

    let b = &refs[1];
    assert_eq!((b.cols, b.rows), (3, 1));
    assert_point(b.col_step, Point::new(2.0, 1.0));
    assert_point(b.row_step, Point::new(-1.0, 2.0));
    assert_close(b.parent_bbox, Aabb::new(20.0, 0.0, 26.0, 3.0));
    assert_eq!(layout.components.len(), 2);
}

#[test]
fn honours_library_database_unit() {
    let mut lib = library(vec![cell("chip", vec![rect(MET1, 20, (0, 0), (100, 50))])]);
    lib.units = GdsUnits::new(1e-2, 1e-8); // 10 nm per DBU
    let layout = load_temp("units", &lib, None).unwrap();
    assert_close(layout.cells[0].local_bbox, Aabb::new(0.0, 0.0, 1.0, 0.5));
    assert_close(layout.bounds, Aabb::new(0.0, -0.5, 1.0, 0.0));
}

#[test]
fn path_end_types_default_width_and_box() {
    let lib = library(vec![cell(
        "chip",
        vec![
            path(MET1, Some(200), Some(2), &[(0, 0), (1000, 0)]),
            path(MET1, None, None, &[(0, 5000), (0, 5000), (0, 6000)]),
            GdsElement::GdsBox(GdsBox {
                layer: MET2,
                boxtype: 20,
                xy: [(0, 0), (500, 0), (500, 300), (0, 300), (0, 0)]
                    .map(|(x, y)| GdsPoint::new(x, y)),
                ..Default::default()
            }),
        ],
    )]);
    let layout = load_temp("paths", &lib, None).unwrap();
    let shapes = &layout.cells[0].shapes;
    // PATHTYPE 2 extends both ends by half the width.
    assert_close(shapes[0].bbox, Aabb::new(-0.1, -0.1, 1.1, 0.1));
    // Width-less path gets 0.1 μm; duplicate vertices are ignored.
    assert!(matches!(&shapes[1].geom, PhysGeom::Polygon(p) if p.len() == 4));
    assert_close(shapes[1].bbox, Aabb::new(-0.05, 5.0, 0.05, 6.0));
    assert_eq!(
        shapes[2].geom,
        PhysGeom::Rect(Aabb::new(0.0, 0.0, 0.5, 0.3))
    );
}

// ---- Top selection and errors ----

#[test]
fn explicit_top_loads_only_reachable_cells() {
    let layout = load_temp("top", &sample_chip_library(), Some("inv_cell")).unwrap();
    assert_eq!(layout.title, "inv_cell");
    assert_eq!(layout.cells.len(), 1);
    assert!(layout.components.is_empty());
}

#[test]
fn unknown_top_lists_available_cells() {
    let err = load_temp("unknown_top", &sample_chip_library(), Some("nope"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("nope"), "{err}");
    assert!(
        err.contains("inv_cell") && err.contains("top_chip"),
        "{err}"
    );
}

#[test]
fn cyclic_sref_names_the_cycle() {
    let lib = library(vec![
        cell("A", vec![sref("B", (0, 0), None)]),
        cell(
            "B",
            vec![rect(MET1, 20, (0, 0), (10, 10)), sref("A", (100, 0), None)],
        ),
    ]);
    let err = load_temp("cycle", &lib, None).unwrap_err().to_string();
    assert!(
        err.contains("cyclic") && err.contains("A -> B -> A"),
        "{err}"
    );

    let err = load_temp("cycle_top", &lib, Some("B"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("B -> A -> B"), "{err}");
}

#[test]
fn empty_library_and_undefined_reference_are_errors() {
    let err = load_temp("empty", &library(vec![]), None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("no cells"), "{err}");

    let lib = library(vec![cell("top", vec![sref("ghost", (0, 0), None)])]);
    let err = load_temp("ghost", &lib, None).unwrap_err().to_string();
    assert!(err.contains("ghost"), "{err}");
}
