//! Phase G4B2: large cells' BVHs and a large top cell's die map come out the
//! same whatever `worker_budget` this machine allows. The serial against
//! parallel runs at forced thread counts are the owning modules' unit tests.

use std::path::PathBuf;

use gds21::{GdsBoundary, GdsElement, GdsLibrary, GdsPoint, GdsStruct, GdsStructRef};
use sililand::phys::{
    ArrayGrid, CellRef, DieMap, PdkPreset, PhysCellDef, PhysGeom, PhysShape, PhysicalLayout,
    RepeatedGeom, build_die_map, chip_aabb_to_world, load_gds, load_gds_unindexed,
};
use sililand::scene::{Aabb, Anchor, Layer, LayerId, Point, Rgba, SceneItem};

const MET1: LayerId = LayerId(LayerId::PHYS_BASE.0);
const MET2: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);
const GUIDE: LayerId = LayerId(LayerId::PHYS_BASE.0 + 2);
/// Shapes or references past every parallel threshold of the indexes and the die map.
const MANY: u32 = 16_384;

fn shape(layer: LayerId, geom: PhysGeom) -> PhysShape {
    PhysShape {
        layer,
        ref_id: None,
        geom,
    }
}

fn rect(layer: LayerId, x0: f64, y0: f64, x1: f64, y1: f64) -> PhysShape {
    shape(layer, PhysGeom::Rect(Aabb::new(x0, y0, x1, y1)))
}

fn polygon(layer: LayerId, pts: &[(f64, f64)]) -> PhysShape {
    shape(
        layer,
        PhysGeom::polygon(pts.iter().map(|&(x, y)| Point::new(x, y)).collect()),
    )
}

fn grid(cols: u32, rows: u32, cs: (f64, f64), rs: (f64, f64)) -> ArrayGrid {
    ArrayGrid {
        cols,
        rows,
        col_step: Point::new(cs.0, cs.1),
        row_step: Point::new(rs.0, rs.1),
    }
}

/// `cell` (local box `local`) at `origin` turned by `angle_deg`, over `array` if any.
fn placed(
    cell_idx: usize,
    local: Aabb,
    origin: (f64, f64),
    angle_deg: f64,
    array: Option<ArrayGrid>,
) -> CellRef {
    let origin = Point::new(origin.0, origin.1);
    let b = sililand::phys::Affine2d::from_gds(origin, angle_deg, false, 1.0).apply_aabb(local);
    let one = grid(1, 1, (0.0, 0.0), (0.0, 0.0));
    CellRef {
        cell_idx,
        comp_id: None,
        origin,
        angle_deg,
        reflect_x: false,
        mag: 1.0,
        array: array.map(Box::new),
        parent_bbox: RepeatedGeom::new(PhysGeom::Rect(b), array.unwrap_or(one)).bbox,
    }
}

/// Pseudo-random numbers in `[0, below / 100)`.
fn lcg(seed: u64) -> impl FnMut(u64) -> f64 {
    let mut state = seed;
    move |below| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((state >> 33) % below) as f64 * 0.01
    }
}

/// A 512 μm die of 2 μm tiles: `MANY` scattered wires, vias, labels and small
/// repetitions, shapes touching the row edges of 2–4 bands, a concave polygon
/// across all of them, a rotated dense lattice of `MANY` placements and a
/// rotated cell of repetitions.
fn die(indexed: bool) -> PhysicalLayout {
    let cell = |name: &str, shapes, refs| {
        if indexed {
            PhysCellDef::new(name, shapes, refs)
        } else {
            PhysCellDef::new_unindexed(name, shapes, refs)
        }
    };
    let leaf = cell("leaf", vec![rect(MET1, 0.0, 0.0, 1.0, 1.0)], vec![]);
    let dense = RepeatedGeom::new(
        PhysGeom::Rect(Aabb::new(0.0, 0.0, 0.5, 0.5)),
        grid(100, 100, (1.2, 0.0), (0.0, 1.2)),
    );
    let big = cell(
        "big",
        vec![
            shape(MET2, PhysGeom::Repeated(Box::new(dense))),
            polygon(
                MET1,
                &[
                    (0.0, 140.0),
                    (150.0, 140.0),
                    (150.0, 150.0),
                    (10.0, 150.0),
                    (10.0, 0.0),
                    (0.0, 0.0),
                ],
            ),
        ],
        vec![],
    );
    let (leaf_box, big_box) = (leaf.local_bbox, big.local_bbox);
    let mut rand = lcg(11);
    let mut shapes = vec![rect(GUIDE, 0.0, 0.0, 512.0, 512.0)];
    for i in 0..MANY {
        let (x, y) = (rand(50_000), rand(50_000));
        let (long, short) = (rand(800) + 0.1, rand(300) + 0.1);
        let layer = if i % 2 == 0 { MET1 } else { MET2 };
        shapes.push(match i % 5 {
            0 => rect(layer, x, y, x + long, y + short),
            1 => rect(layer, x, y, x + short, y + long),
            2 => shape(layer, PhysGeom::Via(Point::new(x, y))),
            3 => shape(layer, PhysGeom::label(Point::new(x, y), "n", Anchor::Left)),
            _ => shape(
                layer,
                PhysGeom::Repeated(Box::new(RepeatedGeom::new(
                    PhysGeom::Rect(Aabb::new(x, y, x + 0.3, y + 0.2)),
                    grid(3, 2, (0.6, 0.0), (0.0, 0.5)),
                ))),
            ),
        });
    }
    for y in [128.0, 168.0, 256.0, 340.0, 384.0] {
        shapes.push(rect(MET1, 10.0, y - 3.0, 60.0, y));
        shapes.push(rect(MET2, 70.0, y, 120.0, y + 3.0));
    }
    shapes.push(polygon(
        MET2,
        &[
            (100.0, 20.0),
            (300.0, 20.0),
            (300.0, 60.0),
            (150.0, 60.0),
            (150.0, 450.0),
            (300.0, 450.0),
            (300.0, 490.0),
            (100.0, 490.0),
        ],
    ));
    let (s, c) = 30_f64.to_radians().sin_cos();
    let mut refs: Vec<CellRef> = (0..MANY)
        .map(|i| {
            let at = (
                f64::from(i % 128) * 3.5 + 20.0,
                f64::from(i / 128) * 3.5 + 20.0,
            );
            placed(0, leaf_box, at, 0.0, None)
        })
        .collect();
    refs.push(placed(
        0,
        leaf_box,
        (250.0, 40.0),
        30.0,
        Some(grid(100, 100, (2.4 * c, 2.4 * s), (-2.4 * s, 2.4 * c))),
    ));
    refs.push(placed(1, big_box, (480.0, 300.0), 90.0, None));
    let top = cell("top", shapes, refs);
    let layers = [
        ("met1", MET1, 10),
        ("met2", MET2, 20),
        ("prBoundary", GUIDE, 0),
    ]
    .map(|(name, id, z_order)| Layer {
        id,
        name: name.into(),
        z_order,
        visible: true,
        color: Rgba::rgb(120, 160, 220),
        opacity: 255,
    });
    PhysicalLayout {
        title: "die".into(),
        top_cell: 2,
        bounds: chip_aabb_to_world(Aabb::new(0.0, 0.0, 512.0, 512.0)),
        layers: layers.to_vec(),
        cells: vec![leaf, big, top],
        components: Vec::new(),
        nets: Vec::new(),
        divider_char: '/',
        bus_bit_chars: ('[', ']'),
        die_map: None,
        synthetic_components: false,
    }
}

fn sorted(items: &[SceneItem]) -> Vec<String> {
    let mut out: Vec<String> = items.iter().map(|i| format!("{i:?}")).collect();
    out.sort_unstable();
    out
}

/// `a` and `b` show the same items over the whole die, a part of it zoomed
/// in, and a corner zoomed further.
fn assert_same_queries(a: &PhysicalLayout, b: &PhysicalLayout) {
    let die = a.bounds;
    let part = Aabb::new(
        die.min_x,
        die.min_y,
        die.min_x + die.width() * 0.4,
        die.min_y + die.height() * 0.3,
    );
    let corner = Aabb::new(part.min_x, part.min_y, part.min_x + 20.0, part.min_y + 20.0);
    for (view, zoom) in [(die, 0.02), (die, 0.5), (part, 2.0), (corner, 30.0)] {
        let run = |l: &PhysicalLayout| l.query_viewport(view, zoom, None, None).items;
        let (x, y) = (run(a), run(b));
        assert!(!x.is_empty(), "{view:?} at {zoom}");
        assert_eq!(sorted(&x), sorted(&y), "{view:?} at {zoom}");
    }
}

#[test]
fn large_top_die_map_matches_its_one_band_copy() {
    let direct = die(false);
    let top = &direct.cells[direct.top_cell];
    assert!(top.shape_count() + top.ref_count() >= MANY as usize);
    // The same top placed once, unturned at the origin, by a top of one
    // reference: that placement is the identity, and one reference is placed
    // in a single band.
    let mut wrapped = direct.clone();
    let inner = wrapped.top_cell;
    let local = wrapped.cells[inner].local_bbox;
    wrapped.cells.push(PhysCellDef::new_unindexed(
        "wrap",
        vec![],
        vec![placed(inner, local, (0.0, 0.0), 0.0, None)],
    ));
    wrapped.top_cell = wrapped.cells.len() - 1;
    let map: DieMap = build_die_map(&direct).unwrap();
    assert_eq!(Some(&map), build_die_map(&wrapped).as_ref());
    assert!(map.tiles.iter().filter(|t| t.density > 0).count() > 10_000);
}

#[test]
fn cells_indexed_on_threads_query_as_their_scans() {
    let (indexed, scanned) = (die(true), die(false));
    let top = &indexed.cells[indexed.top_cell];
    assert_eq!(top.shape_tree.size(), top.shape_count());
    assert_same_queries(&indexed, &scanned);
}

/// 260 sky130 met1, met2 and via boxes of a 100 μm tile at `(dx, dy)` nm.
fn tile_elems(dx: i32, dy: i32) -> Vec<GdsElement> {
    (0..260)
        .map(|i| {
            let (layer, datatype) = [(68, 20), (69, 20), (68, 44)][i as usize % 3];
            let (x, y) = (dx + (i % 20) * 5_000, dy + (i / 20) * 7_000);
            let (w, h) = if i % 2 == 0 {
                (4_000, 300)
            } else {
                (300, 4_000)
            };
            let mut xy = GdsPoint::vec(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h)]);
            xy.push(xy[0].clone());
            GdsElement::GdsBoundary(GdsBoundary {
                layer,
                datatype,
                xy,
                ..Default::default()
            })
        })
        .collect()
}

/// Deletes the file at its path when dropped.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn gds_cells_indexed_together_query_as_their_scans() {
    // Forty 260-polygon cells, past the count indexed together, placed by a
    // top that also draws twenty tiles itself.
    let pitch = 110_000;
    let mut structs: Vec<GdsStruct> = (0..40)
        .map(|i| {
            let mut s = GdsStruct::new(format!("C{i}"));
            s.elems = tile_elems(0, 0);
            s
        })
        .collect();
    let mut top = GdsStruct::new("TOP");
    for i in 0..40 {
        top.elems.push(GdsElement::GdsStructRef(GdsStructRef {
            name: format!("C{i}"),
            xy: GdsPoint::new((i % 8) * pitch, (i / 8) * pitch),
            ..Default::default()
        }));
    }
    for i in 0..20 {
        top.elems
            .extend(tile_elems((i % 8) * pitch, (5 + i / 8) * pitch));
    }
    structs.push(top);
    let mut lib = GdsLibrary::new("g4b2");
    lib.structs = structs;
    let file =
        TempFile(std::env::temp_dir().join(format!("sililand_g4b2_{}.gds", std::process::id())));
    lib.save(&file.0).unwrap();

    let indexed = load_gds(&file.0, None, PdkPreset::Sky130).unwrap();
    let scanned = load_gds_unindexed(&file.0, None, PdkPreset::Sky130).unwrap();
    assert!(
        indexed
            .cells
            .iter()
            .all(|c| c.shape_tree.size() == c.shape_count())
    );
    assert_same_queries(&indexed, &scanned);
    assert_eq!(indexed.die_map.as_deref(), build_die_map(&scanned).as_ref());
}
