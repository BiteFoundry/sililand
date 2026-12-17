//! Phase V1-A: the compact `f32` BVH keeps viewport queries exact, empty
//! reference DAGs draw nothing, and `query_viewport_into` reuses a scene's
//! buffers without changing what or in which order it emits.

use sililand::ir::ModuleId;
use sililand::phys::{
    CellRef, PhysCellDef, PhysGeom, PhysShape, PhysicalLayout, chip_aabb_to_world,
    world_aabb_to_chip,
};
use sililand::scene::{Aabb, Layer, LayerId, Point, Primitive, Rgba, Scene};

const MET1: LayerId = LayerId::PHYS_BASE;
const MET2: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);
/// A step finer than the `f32` spacing near 1000 (2^-14), exact in `f64`.
const ULP: f64 = 1.0 / 1_048_576.0;
const SHAPE_LOD_CELLS: f64 = 0.35;
const CELL_LOD_CELLS: f64 = 2.0;

fn layers() -> Vec<Layer> {
    [("met1", MET1, 20), ("met2", MET2, 30)]
        .into_iter()
        .map(|(name, id, z_order)| Layer {
            id,
            name: name.into(),
            z_order,
            visible: true,
            color: Rgba::rgb(120, 160, 220),
            opacity: 255,
        })
        .collect()
}

fn rect(layer: LayerId, b: Aabb) -> PhysShape {
    PhysShape {
        layer,
        ref_id: None,
        geom: PhysGeom::Rect(b),
    }
}

fn sref(cells: &[PhysCellDef], cell_idx: usize, x: f64, y: f64) -> CellRef {
    let b = cells[cell_idx].local_bbox;
    CellRef {
        cell_idx,
        comp_id: None,
        origin: Point::new(x, y),
        angle_deg: 0.0,
        reflect_x: false,
        mag: 1.0,
        array: None,
        parent_bbox: Aabb::new(b.min_x + x, b.min_y + y, b.max_x + x, b.max_y + y),
    }
}

/// The last cell is the top.
fn layout(cells: Vec<PhysCellDef>) -> PhysicalLayout {
    let top_cell = cells.len() - 1;
    PhysicalLayout {
        title: "v1".into(),
        top_cell,
        bounds: chip_aabb_to_world(cells[top_cell].local_bbox),
        layers: layers(),
        cells,
        components: Vec::new(),
        nets: Vec::new(),
        divider_char: '/',
        bus_bit_chars: ('[', ']'),
        die_map: None,
        synthetic_components: false,
    }
}

/// 4 x 4 μm child cell placed 80 times, plus 48 top-level wires one sub-ULP
/// row apart whose widths sit at, above and below the 0.35-cell LOD threshold.
const CHILD: f64 = 4.0;
const WIDTHS: [f64; 3] = [
    0.35,
    0.35 + 1.0 / 1_099_511_627_776.0,
    0.35 - 1.0 / 1_099_511_627_776.0,
];

fn wire(i: u32) -> Aabb {
    let x = f64::from(i % 2) * -0.35;
    let y = 1000.0 + f64::from(i) * ULP;
    Aabb::new(x, y, x + WIDTHS[i as usize % 3], y + ULP)
}

fn origin(k: u32) -> Point {
    Point::new(
        1000.0 + f64::from(k % 10) * 2.0 * CHILD + f64::from(k) * ULP,
        1000.0 + f64::from(k / 10) * 2.0 * CHILD - f64::from(k) * ULP,
    )
}

fn placed(k: u32) -> Aabb {
    let o = origin(k);
    Aabb::new(o.x, o.y, o.x + CHILD, o.y + CHILD)
}

fn compact_chip() -> PhysicalLayout {
    let child = Aabb::new(0.0, 0.0, CHILD, CHILD);
    let mut cells = vec![PhysCellDef::new(
        "child",
        vec![rect(MET2, child)],
        Vec::new(),
    )];
    let shapes = (0..48)
        .map(|i| rect(if i % 4 < 2 { MET1 } else { MET2 }, wire(i)))
        .collect();
    let refs = (0..80)
        .map(|k| {
            let o = origin(k);
            sref(&cells, 0, o.x, o.y)
        })
        .collect();
    cells.push(PhysCellDef::new("top", shapes, refs));
    layout(cells)
}

type Key = (u32, [u64; 4], bool);

fn key(layer: LayerId, world: Aabb, filled: bool) -> Key {
    let b = [world.min_x, world.min_y, world.max_x, world.max_y].map(f64::to_bits);
    (layer.0, b, filled)
}

fn emitted(scene: &Scene) -> Vec<Key> {
    let mut keys: Vec<Key> = scene
        .items
        .iter()
        .map(|item| match &item.primitive {
            Primitive::Rect { min, max, fill, .. } => key(
                item.layer,
                Aabb::new(min.x, min.y, max.x, max.y),
                fill.is_some(),
            ),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    keys.sort_unstable();
    keys
}

/// What a scan of every wire and placement emits for `view` (chip space).
fn brute_force(view: Aabb, zoom: f64) -> Vec<Key> {
    let small = |b: Aabb, min: f64| b.width() * zoom < min && b.height() * zoom < min;
    let mut keys = Vec::new();
    for i in 0..48 {
        let b = wire(i);
        if b.intersects(view) && !small(b, SHAPE_LOD_CELLS) {
            let layer = if i % 4 < 2 { MET1 } else { MET2 };
            keys.push(key(layer, chip_aabb_to_world(b), true));
        }
    }
    for k in 0..80 {
        let b = placed(k);
        if !b.intersects(view) {
            continue;
        }
        if small(b, CELL_LOD_CELLS) {
            // Collapsed to an outline on the lowest layer.
            keys.push(key(MET1, chip_aabb_to_world(b), false));
        } else if !small(b, SHAPE_LOD_CELLS) {
            keys.push(key(MET2, chip_aabb_to_world(b), true));
        }
    }
    keys.sort_unstable();
    keys
}

/// Chip-space views touching or just missing (by one sub-ULP step) wire and
/// placement edges, and cutting the wire rows between two neighbours.
fn views() -> Vec<Aabb> {
    let mut views = vec![
        Aabb::new(-10.0, 900.0, 2000.0, 1200.0),
        Aabb::new(-1.0, 1000.0 + 17.0 * ULP, 1.0, 1000.0 + 30.0 * ULP),
        Aabb::new(
            -1.0,
            1000.0 + 17.0 * ULP + ULP / 2.0,
            1.0,
            1000.0 + 29.5 * ULP,
        ),
    ];
    let edges = |b: Aabb| {
        [
            Aabb::new(b.max_x, b.max_y, b.max_x + 1.0, b.max_y + 1.0),
            Aabb::new(b.min_x - 1.0, b.min_y - 1.0, b.min_x, b.min_y),
            Aabb::new(b.max_x + ULP, b.min_y, b.max_x + 1.0, b.max_y),
            Aabb::new(b.min_x, b.max_y + ULP, b.max_x, b.max_y + 1.0),
        ]
    };
    views.extend((0..48).step_by(5).flat_map(|i| edges(wire(i))));
    views.extend((0..80).step_by(7).flat_map(|k| edges(placed(k))));
    views
}

#[test]
fn compact_bvh_queries_match_a_full_scan() {
    let chip = compact_chip();
    let mut nonempty = 0;
    for view in views() {
        for zoom in [1.0, 3.0, 0.4] {
            let scene = chip.query_viewport(chip_aabb_to_world(view), zoom, None, None);
            let expected = brute_force(view, zoom);
            assert_eq!(emitted(&scene), expected, "view {view:?} at zoom {zoom}");
            nonempty += usize::from(!expected.is_empty());
        }
    }
    assert!(nonempty > 60, "only {nonempty} queries hit anything");
    // The 0.35 and 0.35 + 2^-40 wires stay at zoom 1, whose LOD bound
    // `0.35_f64 as f32` would round below the threshold.
    let all = chip.query_viewport(chip_aabb_to_world(views()[0]), 1.0, None, None);
    let wires = all.items.len() - 80;
    assert_eq!(wires, 32);
}

/// `levels` cells each placing the one below twice, over `bottom`.
fn diamond(cells: &mut Vec<PhysCellDef>, bottom: Vec<PhysShape>, levels: usize) -> usize {
    cells.push(PhysCellDef::new("bottom", bottom, Vec::new()));
    for level in 0..levels {
        let below = cells.len() - 1;
        let refs = vec![sref(cells, below, 0.0, 0.0), sref(cells, below, 1.0, 0.0)];
        cells.push(PhysCellDef::new(format!("mid{level}"), Vec::new(), refs));
    }
    cells.len() - 1
}

#[test]
fn diamond_dag_over_an_empty_cell_draws_nothing() {
    let mut cells = Vec::new();
    let mid = diamond(&mut cells, Vec::new(), 30);
    let refs = vec![sref(&cells, mid, 0.0, 0.0)];
    cells.push(PhysCellDef::new("top", Vec::new(), refs));
    let chip = layout(cells);
    let view = chip_aabb_to_world(Aabb::new(-10.0, -10.0, 100.0, 10.0));
    for zoom in [1e-3, 1.0, 100.0] {
        for depth in [None, Some(0), Some(1), Some(5)] {
            let scene = chip.query_viewport(view, zoom, depth, None);
            assert!(
                scene.items.is_empty(),
                "{:?} at zoom {zoom}",
                scene.items[0]
            );
        }
    }
    assert!(chip.overview_scene().items.is_empty());
    assert!(chip.export_scene(None).unwrap().items.is_empty());

    // The same walk still expands a diamond that reaches a shape.
    let mut cells = Vec::new();
    let unit = Aabb::new(0.0, 0.0, 1.0, 1.0);
    let mid = diamond(&mut cells, vec![rect(MET1, unit)], 3);
    let refs = vec![sref(&cells, mid, 0.0, 0.0)];
    cells.push(PhysCellDef::new("top", Vec::new(), refs));
    let chip = layout(cells);
    assert_eq!(chip.query_viewport(view, 100.0, None, None).items.len(), 8);
    assert_eq!(chip.export_scene(None).unwrap().items.len(), 8);
}

#[test]
fn query_viewport_into_reuses_buffers_and_keeps_emission_order() {
    let chip = compact_chip();
    let mut scene = Scene::new(ModuleId(7), "stale");
    scene.items.reserve(4096);
    scene.layers.reserve(16);
    let stale = chip.query_viewport(chip_aabb_to_world(views()[0]), 3.0, None, None);
    scene.items.push(stale.items[0].clone());
    let items = (scene.items.as_ptr(), scene.items.capacity());
    let layers = (scene.layers.as_ptr(), scene.layers.capacity());
    for (view, zoom) in [(views()[0], 1.0), (views()[1], 3.0), (views()[0], 0.4)] {
        let view = chip_aabb_to_world(view);
        chip.query_viewport_into(view, zoom, None, None, &mut scene);
        assert_eq!(scene, chip.query_viewport(view, zoom, None, None));
        assert_eq!((scene.items.as_ptr(), scene.items.capacity()), items);
        assert_eq!((scene.layers.as_ptr(), scene.layers.capacity()), layers);
    }

    // Wires on met2 (z 30), met1 (z 20), met2: the viewport groups them by
    // layer in order of first appearance, export keeps the cell's order, and
    // neither sorts by z.
    let (a, b, c) = (
        Aabb::new(0.0, 0.0, 4.0, 1.0),
        Aabb::new(0.0, 2.0, 4.0, 3.0),
        Aabb::new(0.0, 4.0, 4.0, 5.0),
    );
    let shapes = vec![rect(MET2, a), rect(MET1, b), rect(MET2, c)];
    let flat = layout(vec![PhysCellDef::new("flat", shapes, Vec::new())]);
    let chip_rects = |scene: &Scene| -> Vec<Aabb> {
        scene
            .items
            .iter()
            .map(|item| world_aabb_to_chip(item.bounds()))
            .collect()
    };
    let view = chip_aabb_to_world(Aabb::new(-1.0, -1.0, 5.0, 6.0));
    flat.query_viewport_into(view, 10.0, None, None, &mut scene);
    assert_eq!(chip_rects(&scene), [a, c, b]);
    assert_eq!(chip_rects(&flat.export_scene(None).unwrap()), [a, b, c]);
}
