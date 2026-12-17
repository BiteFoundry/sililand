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
    assert_eq!(layout.cells[inv].shape_count(), 10);
    assert_eq!(
        top.shape_count(),
        3,
        "top holds only its own path and labels"
    );
    assert_eq!(top.ref_count(), 2);

    let refs: Vec<CellRef> = top.decoded_refs(&layout.cells).collect();
    let s = &refs[0];
    assert_eq!((s.cell_idx, s.cols(), s.rows()), (inv, 1, 1));
    assert_eq!((s.angle_deg, s.reflect_x, s.mag), (90.0, true, 1.0));
    assert_point(s.origin, Point::new(0.0, 6.0));
    // inv bbox (0,-0.24)-(1.38,2.96), mirrored then rotated 90°, moved to (0, 6).
    assert_close(s.parent_bbox, Aabb::new(-0.24, 6.0, 2.96, 7.38));

    let a = &refs[1];
    assert_eq!((a.cell_idx, a.cols(), a.rows()), (inv, 3, 2));
    assert_point(a.origin, Point::new(5.0, 0.0));
    assert_point(a.col_step(), Point::new(1.5, 0.0));
    assert_point(a.row_step(), Point::new(0.0, 3.2));
    assert_close(a.parent_bbox, Aabb::new(5.0, -0.24, 9.38, 6.16));

    assert_eq!(layout.component_count(), 2);
    for (i, (r, c)) in refs.iter().zip(layout.iter_components()).enumerate() {
        assert_eq!(r.comp_id, Some(i as u32));
        assert_eq!(c.id, i as u32);
        assert_eq!(c.macro_name, "inv_cell");
        assert_eq!(c.bbox, chip_aabb_to_world(r.parent_bbox));
        assert_eq!(c.origin_um, r.origin);
    }
    assert_eq!(layout.component(0).unwrap().orient, "MX R90");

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
        for s in c.shapes() {
            assert!(layout.layers.iter().any(|l| l.id == s.layer));
        }
        assert_eq!(c.shape_tree.size(), c.shape_count());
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
        assert!(unindexed.cells.iter().any(|c| c.shape_count() > 0));
        assert!(unindexed.cells.iter().all(|c| c.shape_tree.size() == 0));
        assert!(
            indexed
                .cells
                .iter()
                .all(|c| c.shape_tree.size() == c.shape_count())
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
        .shapes()
        .filter(|s| matches!(s.geom, PhysGeom::Rect(_)))
        .count();
    assert_eq!(rects, 7);
    let l_shape = inv
        .shapes()
        .find(|s| matches!(s.geom, PhysGeom::Polygon(_)))
        .unwrap();
    assert_eq!(layer_name(&layout, l_shape.layer), pdk_layer_name(66, 20));
    let PhysGeom::Polygon(pts) = &l_shape.geom else {
        unreachable!()
    };
    assert_eq!(pts.len(), 6);
    assert_point(pts[4], Point::new(0.65, 0.45));
    assert_close(l_shape.bbox(), Aabb::new(0.2, 0.25, 0.8, 2.45));
    let via = inv
        .shapes()
        .find(|s| layer_name(&layout, s.layer) == pdk_layer_name(68, 44))
        .unwrap();
    assert_eq!(via.geom, PhysGeom::Rect(via.bbox()));
    assert_close(via.bbox(), Aabb::new(1.01, 1.3, 1.16, 1.45));

    // PATH -> closed 0.3 μm ribbon: 4 left + 4 right vertices.
    let wire = top
        .shapes()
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
    assert_close(wire.bbox(), Aabb::new(0.0, 0.85, 6.0 + h, 5.0 + h));

    let labels: Vec<(String, Point, Anchor)> = layout
        .cells
        .iter()
        .flat_map(|c| c.shapes())
        .filter_map(|s| match &s.geom {
            PhysGeom::Label(l) => Some((l.text.to_string(), l.pos, l.anchor)),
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

fn refs_of(layout: &PhysicalLayout) -> Vec<CellRef> {
    let top = &layout.cells[layout.top_cell];
    top.decoded_refs(&layout.cells).collect()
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
    assert_eq!((a.cols(), a.rows()), (3, 2));
    assert_point(a.col_step(), Point::new(3.0, 0.0));
    assert_point(a.row_step(), Point::new(0.0, 2.0));
    assert_close(a.parent_bbox, Aabb::new(0.0, 0.0, 8.0, 3.0));

    let b = &refs[1];
    assert_eq!((b.cols(), b.rows()), (3, 1));
    assert_point(b.col_step(), Point::new(2.0, 1.0));
    assert_point(b.row_step(), Point::new(-1.0, 2.0));
    assert_close(b.parent_bbox, Aabb::new(20.0, 0.0, 26.0, 3.0));
    assert_eq!(layout.component_count(), 2);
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
    let shapes: Vec<_> = layout.cells[0].shapes().map(|s| s.into_owned()).collect();
    // PATHTYPE 2 extends both ends by half the width; a Manhattan segment is a Rect.
    assert!(matches!(shapes[0].geom, PhysGeom::Rect(_)), "{shapes:?}");
    assert_close(shapes[0].bbox(), Aabb::new(-0.1, -0.1, 1.1, 0.1));
    // Width-less path gets 0.1 μm; duplicate vertices are ignored.
    assert!(matches!(shapes[1].geom, PhysGeom::Rect(_)), "{shapes:?}");
    assert_close(shapes[1].bbox(), Aabb::new(-0.05, 5.0, 0.05, 6.0));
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
    assert_eq!(layout.component_count(), 0);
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

// ---- Raw GDSII records, for inputs gds21 cannot write or read ----

/// IBM excess-64 8-byte real.
fn ibm(v: f64) -> [u8; 8] {
    if v == 0.0 {
        return [0; 8];
    }
    let (sign, mut m) = if v < 0.0 { (0x80u8, -v) } else { (0, v) };
    let mut e = 64i32;
    while m >= 1.0 {
        m /= 16.0;
        e += 1;
    }
    while m < 1.0 / 16.0 {
        m *= 16.0;
        e -= 1;
    }
    let mut b = ((m * (1u64 << 56) as f64).round() as u64).to_be_bytes();
    b[0] = sign | e as u8;
    b
}

/// A GDSII byte stream built record by record.
#[derive(Default)]
struct Raw(Vec<u8>);

impl Raw {
    fn rec(mut self, rt: u8, dt: u8, data: &[u8]) -> Self {
        self.0.extend(((4 + data.len()) as u16).to_be_bytes());
        self.0.extend([rt, dt]);
        self.0.extend(data);
        self
    }

    fn none(self, rt: u8) -> Self {
        self.rec(rt, 0, &[])
    }

    fn i2(self, rt: u8, v: &[i16]) -> Self {
        let data: Vec<u8> = v.iter().flat_map(|x| x.to_be_bytes()).collect();
        self.rec(rt, 2, &data)
    }

    fn i4(self, rt: u8, v: &[i32]) -> Self {
        let data: Vec<u8> = v.iter().flat_map(|x| x.to_be_bytes()).collect();
        self.rec(rt, 3, &data)
    }

    fn real(self, rt: u8, v: &[f64]) -> Self {
        let data: Vec<u8> = v.iter().flat_map(|&x| ibm(x)).collect();
        self.rec(rt, 5, &data)
    }

    /// A string padded with NUL to an even length.
    fn text(self, rt: u8, s: &[u8]) -> Self {
        let mut d = s.to_vec();
        if d.len() % 2 == 1 {
            d.push(0);
        }
        self.rec(rt, 6, &d)
    }

    /// HEADER, a zero-dated BGNLIB, optional library records and 1 nm UNITS.
    fn library() -> Self {
        Raw::default()
            .i2(0x00, &[600])
            .i2(0x01, &[0; 12])
            .text(0x02, b"raw")
            .text(0x1F, &[0; 88]) // REFLIBS
            .text(0x20, &[0; 176]) // FONTS
            .i2(0x22, &[3]) // GENERATIONS
            .real(0x03, &[1e-3, 1e-9])
    }

    /// A zero-dated BGNSTR, its name and a STRCLASS.
    fn bgnstr(self, name: &[u8]) -> Self {
        self.i2(0x05, &[0; 12]).text(0x06, name).i2(0x34, &[0])
    }

    fn boundary(self, layer: i16, pts: &[(i32, i32)]) -> Self {
        self.none(0x08)
            .i2(0x0D, &[layer])
            .i2(0x0E, &[20])
            .i4(0x10, &flat(pts))
            .none(0x11)
    }

    fn sref(self, name: &[u8], pts: &[(i32, i32)], mag: Option<f64>) -> Self {
        let r = self.none(0x0A).text(0x12, name);
        let r = match mag {
            Some(m) => r.rec(0x1A, 1, &[0, 0]).real(0x1B, &[m]),
            None => r,
        };
        r.i4(0x10, &flat(pts)).none(0x11)
    }

    fn end(self) -> Vec<u8> {
        self.none(0x04).0
    }
}

fn flat(pts: &[(i32, i32)]) -> Vec<i32> {
    pts.iter().flat_map(|&(x, y)| [x, y]).collect()
}

/// Writes `bytes` to a per-test temp file and loads it.
fn load_raw(tag: &str, bytes: &[u8], top: Option<&str>) -> anyhow::Result<PhysicalLayout> {
    let path = std::env::temp_dir().join(format!(
        "sililand_phys_gds_raw_{}_{tag}.gds",
        std::process::id()
    ));
    std::fs::write(&path, bytes).unwrap();
    let layout = load_gds(&path, top, PdkPreset::Sky130);
    std::fs::remove_file(&path).unwrap();
    layout
}

fn raw_err(tag: &str, bytes: &[u8]) -> String {
    format!("{:#}", load_raw(tag, bytes, None).unwrap_err())
}

#[test]
fn real_world_records_load_where_gds21_refused_them() {
    let bytes = Raw::library()
        .bgnstr(b"top")
        // One boundary whose points arrive in two XY records.
        .none(0x08)
        .i2(0x0D, &[MET1])
        .i2(0x0E, &[20])
        .i4(0x10, &flat(&[(0, 0), (4000, 0), (4000, 1000)]))
        .i4(
            0x10,
            &flat(&[(2000, 1000), (2000, 3000), (0, 3000), (0, 0)]),
        )
        .none(0x11)
        // A NODE far away, then a text with an empty STRING: the node's
        // points must not become the text's position.
        .none(0x15)
        .i2(0x0D, &[MET1])
        .i2(0x2A, &[0])
        .i4(0x10, &flat(&[(900_000, 900_000), (900_001, 900_000)]))
        .none(0x11)
        .none(0x0C)
        .i2(0x0D, &[MET1])
        .i2(0x16, &[20])
        .i4(0x10, &flat(&[(100, 200)]))
        .rec(0x19, 6, &[])
        .none(0x11)
        // A text whose odd-length name is padded with NUL.
        .none(0x0C)
        .i2(0x0D, &[MET2])
        .i2(0x16, &[20])
        .i4(0x10, &flat(&[(300, 400)]))
        .text(0x19, b"VDD")
        .none(0x11)
        // A boundary without points draws nothing.
        .none(0x08)
        .i2(0x0D, &[MET2])
        .i2(0x0E, &[20])
        .none(0x11)
        .none(0x07)
        .end();
    let layout = load_raw("records", &bytes, None).unwrap();
    assert_eq!(layout.title, "top");
    let shapes: Vec<_> = layout.cells[0].shapes().map(|s| s.into_owned()).collect();
    assert_eq!(shapes.len(), 3, "{shapes:?}");
    let PhysGeom::Polygon(pts) = &shapes[0].geom else {
        panic!("{:?}", shapes[0].geom)
    };
    assert_eq!(pts.len(), 6, "both XY records, closing point dropped");
    assert_point(pts[3], Point::new(2.0, 1.0));
    assert_close(shapes[0].bbox(), Aabb::new(0.0, 0.0, 4.0, 3.0));
    let label = |i: usize| match &shapes[i].geom {
        PhysGeom::Label(l) => (l.text.to_string(), l.pos),
        g => panic!("{g:?}"),
    };
    let (text, pos) = label(1);
    assert_eq!(text, "");
    assert_point(pos, Point::new(0.1, 0.2));
    assert_eq!(label(2).0, "VDD");
    assert_close(layout.cells[0].local_bbox, Aabb::new(0.0, 0.0, 4.0, 3.0));
}

#[test]
fn truncated_and_malformed_streams_are_errors() {
    let cell = |r: Raw| {
        r.bgnstr(b"top")
            .boundary(MET1, &[(0, 0), (10, 0), (10, 10), (0, 0)])
    };
    let good = cell(Raw::library()).none(0x07).end();
    load_raw("good", &good, None).unwrap();

    // Cut inside the last record, or right before ENDLIB.
    for (tag, bytes) in [
        ("cut", &good[..good.len() - 2]),
        ("no_endlib", &good[..good.len() - 4]),
    ] {
        let err = raw_err(tag, bytes);
        assert!(err.contains("ends before ENDLIB"), "{tag}: {err}");
    }
    let err = raw_err("no_endstr", &cell(Raw::library()).end());
    assert!(err.contains("`top` has no ENDSTR"), "{err}");

    let mut odd = cell(Raw::library()).0;
    odd.extend([0, 5, 0x11, 0, 0]);
    let err = raw_err("odd", &odd);
    assert!(err.contains("invalid length 5"), "{err}");

    let bytes = Raw::library()
        .bgnstr(b"top")
        .none(0x08)
        .rec(0x10, 3, &[0; 12])
        .none(0x11)
        .none(0x07)
        .end();
    let err = raw_err("xy", &bytes);
    assert!(err.contains("XY record of 12 bytes"), "{err}");

    let bytes = Raw::default()
        .i2(0x00, &[600])
        .real(0x03, &[1e-3, 0.0])
        .bgnstr(b"top")
        .none(0x07)
        .end();
    let err = raw_err("units", &bytes);
    assert!(err.contains("UNITS gives 0"), "{err}");
}

#[test]
fn references_need_their_points_and_a_positive_mag() {
    let leaf = |r: Raw| {
        r.bgnstr(b"leaf")
            .boundary(MET1, &[(0, 0), (10, 0), (10, 10), (0, 0)])
            .none(0x07)
    };
    let top = |body: fn(Raw) -> Raw| body(leaf(Raw::library()).bgnstr(b"top")).none(0x07).end();

    // An omitted MAG is 1; an explicit one must be positive.
    let ok = load_raw("mag1", &top(|r| r.sref(b"leaf", &[(5, 5)], None)), None).unwrap();
    assert_eq!(ok.ref_at(ok.top_cell, 0).mag, 1.0);
    let ok = load_raw(
        "mag2",
        &top(|r| r.sref(b"leaf", &[(5, 5)], Some(0.5))),
        None,
    )
    .unwrap();
    assert_eq!(ok.ref_at(ok.top_cell, 0).mag, 0.5);
    for (tag, bytes, want) in [
        (
            "mag0",
            top(|r| r.sref(b"leaf", &[(5, 5)], Some(0.0))),
            "MAG 0",
        ),
        (
            "magneg",
            top(|r| r.sref(b"leaf", &[(5, 5)], Some(-2.0))),
            "MAG -2",
        ),
        (
            "sref_xy",
            top(|r| r.sref(b"leaf", &[], None)),
            "has 0 of its 1 XY points",
        ),
        (
            "aref_xy",
            top(|r| {
                r.none(0x0B)
                    .text(0x12, b"leaf")
                    .i2(0x13, &[2, 2])
                    .i4(0x10, &flat(&[(0, 0), (100, 0)]))
                    .none(0x11)
            }),
            "has 2 of its 3 XY points",
        ),
        (
            "text_xy",
            top(|r| r.none(0x0C).i2(0x0D, &[MET1]).text(0x19, b"A").none(0x11)),
            "TEXT without a position",
        ),
    ] {
        let err = raw_err(tag, &bytes);
        assert!(err.contains(want) && err.contains("`top`"), "{tag}: {err}");
    }
}

#[test]
fn negative_path_extension_keeps_the_ribbon_direction() {
    let lib = library(vec![cell(
        "chip",
        vec![GdsElement::GdsPath(GdsPath {
            layer: MET1,
            datatype: 20,
            xy: GdsPoint::vec(&[(0, 0), (1000, 0)]),
            width: Some(200),
            path_type: Some(4),
            // Pulls the start past the end of the 1 μm centerline.
            begin_extn: Some(-1500),
            end_extn: Some(0),
            ..Default::default()
        })],
    )]);
    let layout = load_temp("negext", &lib, None).unwrap();
    let PhysGeom::Polygon(ring) = &layout.cells[0].shape(0).geom else {
        panic!()
    };
    // Left of the original +X direction is +Y, at the moved start (1.5, 0).
    assert_point(ring[0], Point::new(1.5, 0.1));
    assert_point(ring[1], Point::new(1.0, 0.1));
    assert_point(ring[3], Point::new(1.5, -0.1));
    assert_close(
        layout.cells[0].shape(0).bbox(),
        Aabb::new(1.0, -0.1, 1.5, 0.1),
    );
}

#[test]
fn bends_sharper_than_the_miter_limit_are_bevelled_on_both_sides() {
    // A 10 μm leg along +X, then a 10 μm leg turned by `deg`.
    let bend = |deg: f64| {
        let t = deg.to_radians();
        let end = (
            10_000 + (10_000.0 * t.cos()).round() as i32,
            (10_000.0 * t.sin()).round() as i32,
        );
        path(MET1, Some(1000), None, &[(0, 0), (10_000, 0), end])
    };
    let lib = library(vec![cell(
        "chip",
        vec![bend(110.0), bend(130.0), bend(175.0)],
    )]);
    let layout = load_temp("bevel", &lib, None).unwrap();
    let ring = |i: usize| match &layout.cells[0].shape(i).geom {
        PhysGeom::Polygon(p) => p.clone(),
        g => panic!("{g:?}"),
    };
    let hw = 0.5;
    // 110°: the miter is 1.74 half-widths long, under the limit of 2.
    let miter = ring(0);
    assert_eq!(miter.len(), 6);
    let reach = (miter[1].x - 10.0).hypot(miter[1].y);
    let cos = 110f64.to_radians().cos();
    // Loose: the turned leg ends on whole database units.
    assert!(
        (reach - hw * (2.0 / (1.0 + cos)).sqrt()).abs() < 1e-3,
        "{miter:?}"
    );
    // 130° and 175°: two points per side at the bend, none past half a width.
    for i in [1, 2] {
        let ring = ring(i);
        assert_eq!(ring.len(), 8, "{ring:?}");
        let far = ring[1..3]
            .iter()
            .chain(&ring[5..7])
            .map(|p| (p.x - 10.0).hypot(p.y))
            .fold(0.0, f64::max);
        assert!((far - hw).abs() < 1e-6, "bend {i}: {ring:?}");
        let b = layout.cells[0].shape(i).bbox();
        assert!(b.max_x <= 10.0 + hw + 1e-9, "no outer spike: {b:?}");
        assert!(b.min_y >= -hw - 1e-9, "no inner spike: {b:?}");
    }
}

#[test]
fn rotated_box_is_a_polygon() {
    let lib = library(vec![cell(
        "chip",
        vec![GdsElement::GdsBox(GdsBox {
            layer: MET2,
            boxtype: 20,
            xy: [(500, 0), (1000, 500), (500, 1000), (0, 500), (500, 0)]
                .map(|(x, y)| GdsPoint::new(x, y)),
            ..Default::default()
        })],
    )]);
    let layout = load_temp("diamond", &lib, None).unwrap();
    let shape = &layout.cells[0].shape(0);
    assert!(
        matches!(&shape.geom, PhysGeom::Polygon(p) if p.len() == 4),
        "{shape:?}"
    );
    assert_close(shape.bbox(), Aabb::new(0.0, 0.0, 1.0, 1.0));
}

#[test]
fn only_cells_under_the_top_need_their_references_and_layers() {
    let lib = library(vec![
        leaf(),
        cell(
            "top",
            vec![sref("leaf", (0, 0), None), sref("leaf", (5000, 0), None)],
        ),
        // An unrelated cell with a broken reference and its own layer.
        cell(
            "orphan",
            vec![
                sref("ghost", (0, 0), None),
                rect(DIFF, 20, (0, 0), (10, 10)),
            ],
        ),
    ]);
    for top in [None, Some("top")] {
        let layout = load_temp("orphan", &lib, top).unwrap();
        assert_eq!(layout.title, "top");
        let names: Vec<SmolStr> = layout.layers.iter().map(|l| l.name.clone()).collect();
        assert_eq!(names, [pdk_layer_name(MET1, 20)]);
    }
    let err = load_temp("orphan_top", &lib, Some("orphan"))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("`orphan` references undefined cell `ghost`"),
        "{err}"
    );
}

#[test]
fn top_pick_counts_every_element_not_just_shapes() {
    let lib = library(vec![
        leaf(),
        // Two shapes, but fewer elements than the cell of three references.
        cell(
            "shapes",
            vec![
                rect(MET1, 20, (0, 0), (10, 10)),
                rect(MET1, 20, (20, 0), (30, 10)),
            ],
        ),
        cell(
            "refs",
            vec![
                sref("leaf", (0, 0), None),
                sref("leaf", (3000, 0), None),
                sref("leaf", (6000, 0), None),
            ],
        ),
    ]);
    assert_eq!(load_temp("pick", &lib, None).unwrap().title, "refs");
}

#[test]
fn empty_children_add_no_bounds_or_boxes_but_origin_labels_do() {
    let world = chip_aabb_to_world(Aabb::new(-1e7, -1e7, 1e7, 1e7));
    let build = |with_dot: bool| {
        let mut top = vec![
            rect(MET1, 20, (10_000, 10_000), (20_000, 20_000)),
            // An empty grandchild at the origin, an empty array moved far off
            // and an empty cell placed below the origin.
            sref("mid", (0, 0), None),
            aref(
                "empty",
                [
                    (1_000_000, 1_000_000),
                    (1_002_000, 1_000_000),
                    (1_000_000, 1_002_000),
                ],
                2,
                2,
            ),
            sref("empty", (-5000, -5000), None),
        ];
        if with_dot {
            top.push(sref("dot", (0, 0), None));
        }
        library(vec![
            cell("empty", vec![]),
            cell("mid", vec![sref("empty", (0, 0), None)]),
            cell("dot", vec![text(MET1, 20, "O", (0, 0))]),
            cell("top", top),
        ])
    };

    let layout = load_temp("empty_kids", &build(false), Some("top")).unwrap();
    let top = &layout.cells[layout.top_cell];
    assert_close(top.local_bbox, Aabb::new(10.0, 10.0, 20.0, 20.0));
    assert_eq!(layout.bounds, chip_aabb_to_world(top.local_bbox));
    // The references and their component ids stay.
    assert_eq!((top.ref_count(), layout.component_count()), (3, 3));
    // Zoomed far out, every placement would collapse to a box: empty ones draw none.
    let scene = layout.query_viewport(world, 1e-6, None, None);
    assert!(scene.items.is_empty(), "{:?}", scene.items);
    assert_eq!(layout.export_scene(None).unwrap().items.len(), 1);

    // A label at the origin is a real point, so it extends the bounds there.
    let layout = load_temp("origin_dot", &build(true), Some("top")).unwrap();
    let top = &layout.cells[layout.top_cell];
    assert_close(top.local_bbox, Aabb::new(0.0, 0.0, 20.0, 20.0));
    let scene = layout.query_viewport(world, 1e-6, None, None);
    assert_eq!(scene.items.len(), 1, "one box for the dot cell");
}

#[test]
fn overview_of_a_single_point_layout_has_a_finite_zoom() {
    let lib = library(vec![cell("dot", vec![text(MET1, 20, "O", (0, 0))])]);
    let layout = load_temp("point", &lib, None).unwrap();
    assert_eq!(layout.bounds.width(), 0.0);
    let scene = layout.overview_scene();
    assert_eq!(scene.items.len(), 1);
}
