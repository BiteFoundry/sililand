//! Phase H1-1: a zoomed-out budgeted viewport draws a cluster of tiny
//! placements as one box (never over empty cells or cells a hidden layer
//! blanks), a click under such a box still finds its exact component,
//! right angles place exactly, and the clean congestion overlay paints what
//! the stripping one does.

use std::path::PathBuf;

use gds21::{GdsArrayRef, GdsBoundary, GdsElement, GdsLibrary, GdsPoint, GdsStruct, GdsStructRef};
use sililand::ir::DesignRef;
use sililand::scene::{Aabb, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};
use sililand_phys::hier::VIEWPORT_ITEM_BUDGET;
use sililand_phys::{
    Affine2d, CellRef, CongestionMap, PdkPreset, PhysCellDef, PhysGeom, PhysShape, PhysicalLayout,
    apply_congestion_overlay, apply_congestion_overlay_clean, chip_aabb_to_world, chip_to_world,
    load_gds,
};

const NM: i32 = 1000;

/// A directory of its own, removed with what it holds when dropped.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sililand_h1_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A `side` nm square on sky130 `layer`/20 with its low corner at (x, y) nm.
fn square(layer: i16, x: i32, y: i32, side: i32) -> GdsElement {
    let (x1, y1) = (x + side, y + side);
    GdsElement::GdsBoundary(GdsBoundary {
        layer,
        datatype: 20,
        xy: GdsPoint::vec(&[(x, y), (x1, y), (x1, y1), (x, y1), (x, y)]),
        ..Default::default()
    })
}

fn sref(name: &str, x: i32, y: i32) -> GdsElement {
    GdsElement::GdsStructRef(GdsStructRef {
        name: name.into(),
        xy: GdsPoint::new(x, y),
        ..Default::default()
    })
}

fn cell(name: &str, elems: Vec<GdsElement>) -> GdsStruct {
    let mut s = GdsStruct::new(name);
    s.elems = elems;
    s
}

/// A 4 um met1 cell.
fn std_cell() -> GdsStruct {
    cell("STD", vec![square(68, 0, 0, 4 * NM)])
}

/// `structs`, children first and the top last, written and loaded as sky130.
fn load(name: &str, structs: Vec<GdsStruct>) -> PhysicalLayout {
    let dir = Temp::new(name);
    let path = dir.0.join("chip.gds");
    let mut lib = GdsLibrary::new(name);
    lib.structs = structs;
    lib.save(&path).unwrap();
    load_gds(&path, None, PdkPreset::Sky130).unwrap()
}

/// Screen cells per um that fit the whole chip in a 140 x 40 pane.
fn fit(l: &PhysicalLayout) -> f64 {
    (140.0 / l.bounds.width()).min(40.0 / l.bounds.height())
}

fn budgeted(l: &PhysicalLayout, view: Aabb, zoom: f64) -> Scene {
    let mut scene = Scene::empty();
    l.query_viewport_budgeted_into(view, zoom, None, None, VIEWPORT_ITEM_BUDGET, &mut scene);
    scene
}

fn unowned(s: &Scene) -> usize {
    s.items.iter().filter(|i| i.design_ref.is_none()).count()
}

/// 100 `name` cells, 10 to a row 8 um apart, from (x, y) um.
fn block(name: &str, x: i32, y: i32) -> impl Iterator<Item = GdsElement> {
    (0..100).map(move |i| sref(name, (x + i % 10 * 8) * NM, (y + i / 10 * 8) * NM))
}

#[test]
fn a_zoomed_out_sea_of_100k_srefs_draws_a_few_thousand_boxes() {
    // 400 x 250 cells 5 um apart in x and 8 um in y: a 2 mm square.
    let refs = (0..100_000).map(|i| sref("STD", i % 400 * 5 * NM, i / 400 * 8 * NM));
    let chip = load("sea", vec![std_cell(), cell("TOP", refs.collect())]);
    let zoom = fit(&chip);
    // Unbudgeted, each placement stays its own component box.
    let all = chip.query_viewport(chip.bounds, zoom, None, None);
    assert_eq!(all.items.len(), 100_000);
    assert_eq!(unowned(&all), 0);

    let kept = budgeted(&chip, chip.bounds, zoom);
    let n = kept.items.len();
    assert!((1..5_000).contains(&n), "{n} items");
    assert!(unowned(&kept) > 0);
    let outline = |i: &SceneItem| matches!(i.primitive, Primitive::Rect { fill: None, .. });
    assert!(kept.items.iter().all(outline));
    // Together the boxes reach every edge of the sea and no further.
    let cover = kept
        .items
        .iter()
        .map(SceneItem::bounds)
        .reduce(Aabb::union)
        .unwrap();
    let b = chip.bounds;
    for (got, want) in [
        (cover.min_x, b.min_x),
        (cover.min_y, b.min_y),
        (cover.max_x, b.max_x),
        (cover.max_y, b.max_y),
    ] {
        assert!((got - want).abs() < 1e-3, "{cover:?} vs {b:?}");
    }

    // Zoomed in, the cells are big enough to expand: nothing collapses.
    let view = chip_aabb_to_world(Aabb::new(100.0, 100.0, 200.0, 200.0));
    assert_eq!(
        budgeted(&chip, view, 1.0),
        chip.query_viewport(view, 1.0, None, None)
    );
}

#[test]
fn placements_of_an_empty_cell_draw_no_cluster_box() {
    // 100 drawn cells, 100 empty ones at (200, 200) um, one drawn cell past them.
    let mut refs: Vec<GdsElement> = block("STD", 0, 0).collect();
    refs.extend(block("EMPTY", 200, 200));
    refs.push(sref("STD", 300 * NM, 300 * NM));
    let chip = load(
        "empty",
        vec![cell("EMPTY", Vec::new()), std_cell(), cell("TOP", refs)],
    );
    let kept = budgeted(&chip, chip.bounds, 0.05);
    assert!(unowned(&kept) > 0, "the drawn cells collapse");
    let empty = chip_aabb_to_world(Aabb::new(190.0, 190.0, 290.0, 290.0));
    let ghosts: Vec<&SceneItem> = (kept.items.iter())
        .filter(|i| i.bounds().intersects(empty))
        .collect();
    assert!(ghosts.is_empty(), "{ghosts:?}");
}

#[test]
fn a_hidden_layer_keeps_the_cells_it_blanks_out_of_cluster_boxes() {
    let mut refs: Vec<GdsElement> = block("M1", 0, 0).collect();
    refs.extend(block("M2", 100, 0));
    let mut chip = load(
        "hidden",
        vec![
            cell("M1", vec![square(68, 0, 0, 4 * NM)]),
            cell("M2", vec![square(69, 0, 0, 4 * NM)]),
            cell("TOP", refs),
        ],
    );
    assert!(unowned(&budgeted(&chip, chip.bounds, 0.05)) > 0);
    let met2 = chip.layers.iter_mut().find(|l| l.name == "met2").unwrap();
    met2.visible = false;
    // Every placement is walked one by one, as unbudgeted.
    let kept = budgeted(&chip, chip.bounds, 0.05);
    assert_eq!(unowned(&kept), 0);
    assert_eq!(kept, chip.query_viewport(chip.bounds, 0.05, None, None));
}

#[test]
fn boxes_no_component_owns_stay_within_the_budget() {
    // 70,000 tiny placements no component owns, and one of a cell whose only
    // layer is hidden, so that none of them collapse.
    let (met1, met2) = (LayerId::PHYS_BASE, LayerId(LayerId::PHYS_BASE.0 + 1));
    let unit = |layer| {
        let geom = PhysGeom::Rect(Aabb::new(0.0, 0.0, 1.0, 1.0));
        let s = PhysShape {
            layer,
            ref_id: None,
            geom,
        };
        PhysCellDef::new("unit", vec![s], Vec::new())
    };
    let place = |cell_idx: usize, x: f64, y: f64| CellRef {
        cell_idx,
        comp_id: None,
        origin: Point::new(x, y),
        angle_deg: 0.0,
        reflect_x: false,
        mag: 1.0,
        array: None,
        parent_bbox: Aabb::new(x, y, x + 1.0, y + 1.0),
    };
    let mut refs: Vec<CellRef> = (0..70_000)
        .map(|i| place(0, f64::from(i % 350) * 2.0, f64::from(i / 350) * 2.0))
        .collect();
    refs.push(place(1, 0.0, -2.0));
    let cells = vec![
        unit(met1),
        unit(met2),
        PhysCellDef::new("top", Vec::new(), refs),
    ];
    let layer = |id, name: &str, z_order, visible| Layer {
        id,
        name: name.into(),
        z_order,
        visible,
        color: Rgba::rgb(120, 160, 220),
        opacity: 255,
    };
    let chip = PhysicalLayout {
        title: "budget".into(),
        top_cell: 2,
        bounds: chip_aabb_to_world(cells[2].local_bbox),
        layers: vec![
            layer(met1, "met1", 20, true),
            layer(met2, "met2", 30, false),
        ],
        cells,
        components: Vec::new(),
        nets: Vec::new(),
        divider_char: '/',
        bus_bit_chars: ('[', ']'),
        die_map: None,
        synthetic_components: false,
    };
    let zoom = fit(&chip);
    let all = chip.query_viewport(chip.bounds, zoom, None, None);
    assert_eq!(unowned(&all), 70_001);
    let kept = budgeted(&chip, chip.bounds, zoom);
    assert_eq!(unowned(&kept), VIEWPORT_ITEM_BUDGET);
}

#[test]
fn a_click_under_a_cluster_box_picks_the_last_component_there() {
    // 10 rows of 20 cells 3 um apart, each overlapping the next by 1 um, then a
    // 3-cell `AREF` 10 um apart at x = 100 um.
    let mut refs: Vec<GdsElement> = (0..200)
        .map(|i| sref("STD", i % 20 * 3 * NM, i / 20 * 8 * NM))
        .collect();
    refs.push(GdsElement::GdsArrayRef(GdsArrayRef {
        name: "STD".into(),
        xy: [
            GdsPoint::new(100 * NM, 0),
            GdsPoint::new(130 * NM, 0),
            GdsPoint::new(100 * NM, 8 * NM),
        ],
        cols: 3,
        rows: 1,
        ..Default::default()
    }));
    let chip = load("pick", vec![std_cell(), cell("TOP", refs)]);
    // At this zoom every placement is its own component box.
    let all = chip.query_viewport(chip.bounds, 0.05, None, None);
    let kept = budgeted(&chip, chip.bounds, 0.05);
    let at = |x: f64, y: f64| chip_to_world(Point::new(x, y));
    let mut clicks = Vec::new();
    for row in 0..10 {
        let y = f64::from(row) * 8.0;
        for k in 0..20 {
            let x = f64::from(k) * 3.0;
            // Inside one cell, on the overlap with the next, and between rows.
            clicks.extend([
                at(x + 2.0, y + 2.0),
                at(x + 3.5, y + 1.0),
                at(x + 1.0, y + 6.0),
            ]);
        }
    }
    let mut under_cluster = 0;
    for p in clicks {
        let picked = chip.pick_component_at(p, None);
        assert_eq!(
            all.hit_test(p, 0.0),
            picked.map(DesignRef::PhysicalCell),
            "{p:?}"
        );
        assert_eq!(chip.pick_component_at(p, Some(0)), picked);
        if picked.is_some() && kept.hit_test(p, 0.0).is_none() {
            under_cluster += 1;
        }
    }
    assert!(under_cluster > 0);
    // The array's own instances, not the gaps between them.
    assert_eq!(chip.pick_component_at(at(112.0, 2.0), None), Some(200));
    assert_eq!(chip.pick_component_at(at(106.0, 2.0), None), None);
}

#[test]
fn right_angles_place_exactly_what_sin_cos_approximates() {
    let o = Point::new(3.0, -7.0);
    for angle in [0.0, 90.0, 180.0, 270.0] {
        for reflect in [false, true] {
            for mag in [1.0, 2.5] {
                let t = Affine2d::from_gds(o, angle, reflect, mag);
                let (sin, cos) = f64::to_radians(angle).sin_cos();
                let sy = if reflect { -mag } else { mag };
                let approx = [cos * mag, -sin * sy, sin * mag, cos * sy];
                let got = [t.a, t.b, t.c, t.d];
                for (g, a) in got.into_iter().zip(approx) {
                    assert!((g - a).abs() < 1e-12, "{angle} {reflect} {mag}: {got:?}");
                    assert!(
                        [0.0, mag, -mag].contains(&g),
                        "{angle} {reflect} {mag}: {got:?}"
                    );
                }
                assert_eq!((t.tx, t.ty), (o.x, o.y));
            }
        }
    }
    let quarter = Affine2d::from_gds(Point::new(10.0, 0.0), 90.0, false, 1.0);
    assert_eq!(
        quarter.apply_aabb(Aabb::new(0.0, 0.0, 4.0, 2.0)),
        Aabb::new(8.0, 0.0, 10.0, 4.0)
    );
    // Other angles still turn by `sin_cos`.
    let (sin, cos) = 45_f64.to_radians().sin_cos();
    let t = Affine2d::from_gds(o, 45.0, false, 1.0);
    assert_eq!([t.a, t.b, t.c, t.d], [cos, -sin, sin, cos]);
}

#[test]
fn the_clean_congestion_overlay_paints_what_the_stripping_one_does() {
    let chip = load(
        "congestion",
        vec![std_cell(), cell("TOP", block("STD", 0, 0).collect())],
    );
    let map = CongestionMap::build(&chip).unwrap();
    let scene = chip.query_viewport(chip.bounds, fit(&chip), None, None);
    let (mut stripped, mut clean) = (scene.clone(), scene.clone());
    apply_congestion_overlay(&mut stripped, Some(&map));
    apply_congestion_overlay_clean(&mut clean, &map);
    assert!(clean.items.len() > scene.items.len());
    assert_eq!(clean, stripped);
}
