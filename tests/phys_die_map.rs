//! `DieMap` on the real GDSII / DEF / OASIS loaders and on hand-built
//! hierarchies, the scene sharing contract, the silicon shader, and release
//! 104k-polygon and 1M-instance benchmarks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::phys::{
    Affine2d, ArrayGrid, CellRef, DIE_MAP_MAX_DIM, DieMap, DieTile, PdkPreset, PdkStack,
    PhysCellDef, PhysGeom, PhysShape, PhysicalLayout, build_die_map, chip_aabb_to_world, die_blend,
    load_def, load_def_unindexed, load_gds, load_gds_unindexed, load_lef,
    load_oasis_unindexed_with_stack, load_oasis_with_stack,
};
use sililand::render::{FrameContext, HalfBlockSurface, RenderSurface};
use sililand::scene::{Aabb, Anchor, Camera, Layer, LayerId, Point, Rgba};

#[path = "common/gds_gen.rs"]
mod gds_gen;
use gds_gen::{write_array_gds, write_flat_gds};

const MET1: LayerId = LayerId(LayerId::PHYS_BASE.0);
const MET3: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);
const BOUNDARY: LayerId = LayerId(LayerId::PHYS_BASE.0 + 2);
const ROWS: LayerId = LayerId(LayerId::PHYS_BASE.0 + 3);
/// Bare silicon, `#0d111a`.
const SILICON: Rgba = Rgba::rgb(13, 17, 26);

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn layers() -> Vec<Layer> {
    [
        ("met1", MET1, 70),
        ("met3", MET3, 110),
        ("prBoundary", BOUNDARY, 0),
        ("ROWS", ROWS, 2),
    ]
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

fn rect(layer: LayerId, x0: f64, y0: f64, x1: f64, y1: f64) -> PhysShape {
    PhysShape {
        layer,
        ref_id: None,
        geom: PhysGeom::Rect(Aabb::new(x0, y0, x1, y1)),
    }
}

fn polygon(layer: LayerId, pts: &[(f64, f64)]) -> PhysShape {
    PhysShape {
        layer,
        ref_id: None,
        geom: PhysGeom::polygon(pts.iter().map(|&(x, y)| Point::new(x, y)).collect()),
    }
}

/// Single placement of `cells[cell_idx]`.
fn sref(
    cells: &[PhysCellDef],
    cell_idx: usize,
    at: (f64, f64),
    angle_deg: f64,
    reflect_x: bool,
) -> CellRef {
    let origin = Point::new(at.0, at.1);
    let base = Affine2d::from_gds(origin, angle_deg, reflect_x, 1.0);
    CellRef {
        cell_idx,
        comp_id: None,
        origin,
        angle_deg,
        reflect_x,
        mag: 1.0,
        array: None,
        parent_bbox: base.apply_aabb(cells[cell_idx].local_bbox),
    }
}

/// `cols x rows` array of `cells[cell_idx]` from the origin.
fn aref(
    cells: &[PhysCellDef],
    cell_idx: usize,
    cols: u32,
    rows: u32,
    cs: Point,
    rs: Point,
) -> CellRef {
    let b = cells[cell_idx].local_bbox;
    let parent_bbox = [(0, 0), (cols - 1, 0), (0, rows - 1), (cols - 1, rows - 1)]
        .map(|(c, r)| {
            let (dx, dy) = (
                f64::from(c) * cs.x + f64::from(r) * rs.x,
                f64::from(c) * cs.y + f64::from(r) * rs.y,
            );
            Aabb::new(b.min_x + dx, b.min_y + dy, b.max_x + dx, b.max_y + dy)
        })
        .into_iter()
        .reduce(Aabb::union)
        .unwrap();
    CellRef {
        array: Some(Box::new(ArrayGrid {
            cols,
            rows,
            col_step: cs,
            row_step: rs,
        })),
        parent_bbox,
        ..sref(cells, cell_idx, (0.0, 0.0), 0.0, false)
    }
}

/// The last cell is the top.
fn layout(cells: Vec<PhysCellDef>) -> PhysicalLayout {
    let top_cell = cells.len() - 1;
    PhysicalLayout {
        title: "die".into(),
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

/// The tile under chip point `(x, y)` (`+Y` up).
fn tile_at(map: &DieMap, x: f64, y: f64) -> DieTile {
    let (w, h) = (usize::from(map.width), usize::from(map.height));
    let b = map.bounds;
    let c = ((x - b.min_x) / b.width() * w as f64) as usize;
    let r = ((-y - b.min_y) / b.height() * h as f64) as usize;
    map.tiles[r.min(h - 1) * w + c.min(w - 1)]
}

/// Covered tiles whose centres lie in chip box `area`.
fn lit_in(map: &DieMap, area: Aabb) -> Vec<DieTile> {
    let (w, h) = (usize::from(map.width), usize::from(map.height));
    let world = chip_aabb_to_world(area);
    let (tw, th) = (
        map.bounds.width() / w as f64,
        map.bounds.height() / h as f64,
    );
    (0..w * h)
        .filter(|i| {
            let x = map.bounds.min_x + ((i % w) as f64 + 0.5) * tw;
            let y = map.bounds.min_y + ((i / w) as f64 + 0.5) * th;
            world.contains(Point::new(x, y)) && map.tiles[*i].density > 0
        })
        .map(|i| map.tiles[i])
        .collect()
}

fn mean_aniso(tiles: &[DieTile]) -> f64 {
    assert!(!tiles.is_empty(), "nothing lit");
    tiles.iter().map(|t| f64::from(t.anisotropy)).sum::<f64>() / tiles.len() as f64
}

fn assert_bounded(layout: &PhysicalLayout) -> &DieMap {
    let map = layout
        .die_map
        .as_deref()
        .expect("indexed loads build a die map");
    assert_eq!(map.bounds, layout.bounds);
    let (long, short) = (map.width.max(map.height), map.width.min(map.height));
    assert_eq!(long, DIE_MAP_MAX_DIM);
    let b = layout.bounds;
    let want = b.width().min(b.height()) / b.width().max(b.height()) * 256.0;
    assert!(
        short >= 1 && (f64::from(short) - want).abs() <= 0.5,
        "{short} vs {want}"
    );
    assert_eq!(
        map.tiles.len(),
        usize::from(map.width) * usize::from(map.height)
    );
    assert!(size_of_val(map.tiles.as_slice()) <= 262_144);
    assert!(map.tiles.iter().any(|t| t.density > 0));
    map
}

#[test]
fn indexed_gds_def_and_oasis_loads_build_bounded_maps() {
    let gds_path = fixture("layout/sample_chip.gds");
    let (def_path, oas_path) = (
        fixture("synopsys/alu_icc2.def"),
        fixture("synopsys/alu_top.oas"),
    );
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    let stack = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.map")).unwrap();
    let indexed = [
        load_gds(&gds_path, None, PdkPreset::Sky130).unwrap(),
        load_def(&def_path, Some(&lef), PdkPreset::Sky130).unwrap(),
        load_oasis_with_stack(&oas_path, None, &stack).unwrap(),
    ];
    for layout in &indexed {
        let map = assert_bounded(layout);
        assert_eq!(build_die_map(layout).as_ref(), Some(map));
        assert!(layout.export_scene(None).unwrap().die_map.is_none());
    }
    // The DEF die outline and rows are guides: bare silicon shows between cells.
    let def_map = indexed[1].die_map.as_deref().unwrap();
    assert!(def_map.tiles.iter().any(|t| t.density == 0));

    let unindexed = [
        load_gds_unindexed(&gds_path, None, PdkPreset::Sky130).unwrap(),
        load_def_unindexed(&def_path, Some(&lef), PdkPreset::Sky130).unwrap(),
        load_oasis_unindexed_with_stack(&oas_path, None, &stack).unwrap(),
    ];
    for layout in &unindexed {
        assert!(layout.die_map.is_none());
    }
}

#[test]
fn empty_degenerate_label_guide_and_cyclic_layouts() {
    let mut empty = layout(vec![PhysCellDef::new("top", vec![], vec![])]);
    assert!(build_die_map(&empty).is_none());
    empty.cells.clear();
    assert!(build_die_map(&empty).is_none());
    let label = PhysShape {
        layer: MET1,
        ref_id: None,
        geom: PhysGeom::label(Point::new(5.0, 5.0), "A", Anchor::Left),
    };
    for shapes in [vec![label.clone()], vec![rect(MET1, 0.0, 0.0, 10.0, 0.0)]] {
        assert!(build_die_map(&layout(vec![PhysCellDef::new("top", shapes, vec![])])).is_none());
    }

    // Label-only and guide-only cells (any case) beside a metal square deposit nothing.
    let mut cells = vec![
        PhysCellDef::new("labels", vec![label], vec![]),
        PhysCellDef::new(
            "guides",
            vec![
                rect(BOUNDARY, 0.0, 0.0, 40.0, 40.0),
                rect(ROWS, 0.0, 0.0, 40.0, 4.0),
            ],
            vec![],
        ),
    ];
    let refs = vec![
        sref(&cells, 0, (50.0, 50.0), 0.0, false),
        sref(&cells, 1, (50.0, 0.0), 0.0, false),
    ];
    let top = vec![
        rect(MET1, 0.0, 0.0, 10.0, 10.0),
        rect(BOUNDARY, 0.0, 0.0, 100.0, 100.0),
    ];
    cells.push(PhysCellDef::new("top", top, refs));
    let map = build_die_map(&layout(cells)).unwrap();
    assert!(tile_at(&map, 5.0, 5.0).density > 0);
    let lit = map.tiles.iter().filter(|t| t.density > 0).count();
    // The 10 x 10 square covers 26 x 26 of the 256 x 256 tiles; nothing else.
    assert!(lit <= 27 * 27, "{lit} tiles lit");
    assert!(lit_in(&map, Aabb::new(20.0, 20.0, 100.0, 100.0)).is_empty());

    // A cell that places itself through another.
    let mut cyclic = vec![
        PhysCellDef::new("a", vec![rect(MET1, 0.0, 0.0, 1.0, 1.0)], vec![]),
        PhysCellDef::new("b", vec![rect(MET1, 0.0, 0.0, 1.0, 1.0)], vec![]),
    ];
    let to_b = sref(&cyclic, 1, (2.0, 0.0), 0.0, false);
    let to_a = sref(&cyclic, 0, (2.0, 0.0), 0.0, false);
    cyclic[0].push_ref(to_b);
    cyclic[1].push_ref(to_a);
    assert!(build_die_map(&layout(cyclic)).is_none());
}

fn square(side: f64) -> PhysicalLayout {
    let mut chip = layout(vec![PhysCellDef::new(
        "top",
        vec![rect(MET1, 0.0, 0.0, side, side)],
        vec![],
    )]);
    chip.build_die_map();
    chip
}

#[test]
fn queries_share_the_map_and_overwrite_a_reused_scene() {
    let (a, b) = (square(10.0), square(20.0));
    let mut c = square(30.0);
    c.die_map = None;
    let same = |s: &sililand::scene::Scene, l: &PhysicalLayout| {
        Arc::ptr_eq(s.die_map.as_ref().unwrap(), l.die_map.as_ref().unwrap())
    };
    let mut scene = a.query_viewport(a.bounds, 1.0, None, None);
    assert!(same(&scene, &a));
    a.query_viewport_into(a.bounds, 2.0, None, None, &mut scene);
    assert!(same(&scene, &a));
    b.query_viewport_into(b.bounds, 1.0, None, None, &mut scene);
    assert!(same(&scene, &b));
    c.query_viewport_into(c.bounds, 1.0, None, None, &mut scene);
    assert!(scene.die_map.is_none());
    a.query_viewport_into(a.bounds, 1.0, None, None, &mut scene);
    assert!(same(&scene, &a));
    a.query_viewport_into(a.bounds, 1.0, Some(0), None, &mut scene);
    assert!(scene.die_map.is_none());
    assert!(
        a.query_viewport(a.bounds, 1.0, Some(0), None)
            .die_map
            .is_none()
    );
    assert!(a.overview_scene().die_map.is_none());
}

fn temp_gds(name: &str, write: fn(&Path)) -> PathBuf {
    let path = std::env::temp_dir().join(format!("sililand_die_{name}_{}.gds", std::process::id()));
    write(&path);
    path
}

#[test]
fn aref_20x20_keeps_its_channels_like_the_flat_file() {
    let [array, flat] = [
        ("array", write_array_gds as fn(&Path)),
        ("flat", write_flat_gds),
    ]
    .map(|(name, write)| {
        let path = temp_gds(&format!("channels_{name}"), write);
        let chip = load_gds_unindexed(&path, None, PdkPreset::Sky130).unwrap();
        std::fs::remove_file(&path).unwrap();
        build_die_map(&chip).unwrap()
    });
    assert_eq!((array.width, array.height), (256, 256));
    let worst = array
        .tiles
        .iter()
        .zip(&flat.tiles)
        .map(|(a, f)| a.density.abs_diff(f.density))
        .max();
    assert!(
        worst <= Some(1),
        "array vs flat density differs by {worst:?}"
    );

    // Each tile is 2191.1 / 256 = 8.56 um; cells are 101.1 um wide at a 110 um pitch.
    let tile = array.bounds.width() / 256.0;
    let column = |c: usize| {
        (0..256)
            .map(|r| f64::from(array.tiles[r * 256 + c].density))
            .sum::<f64>()
            / 256.0
    };
    let inside = |c: usize, lo: f64, hi: f64| {
        let (x0, x1) = (c as f64 * tile, (c + 1) as f64 * tile);
        x0 >= lo && x1 <= hi
    };
    let cell_cols: Vec<f64> = (0..256)
        .filter(|&c| (0..20).any(|k| inside(c, 110.0 * f64::from(k), 110.0 * f64::from(k) + 101.1)))
        .map(column)
        .collect();
    let dimmest_cell = cell_cols.iter().copied().fold(f64::INFINITY, f64::min);
    let mut brightest_channel = 0.0_f64;
    for gap in 0..19 {
        let (lo, hi) = (110.0 * f64::from(gap) + 101.1, 110.0 * f64::from(gap + 1));
        let channel = (0..256)
            .filter(|&c| (c as f64 + 1.0) * tile > lo && (c as f64) * tile < hi)
            .map(column)
            .fold(f64::INFINITY, f64::min);
        assert!(
            channel < 0.75 * dimmest_cell,
            "channel {gap}: {channel:.1} vs cells {dimmest_cell:.1}"
        );
        brightest_channel = brightest_channel.max(channel);
    }
    println!(
        "20x20 AREF: brightest channel column {brightest_channel:.1}, dimmest cell column {dimmest_cell:.1}"
    );
}

/// Horizontal met1 wires 0.2 um wide over a `side` square.
fn wires(side: f64) -> PhysCellDef {
    let shapes = (0..(side as usize))
        .map(|i| rect(MET1, 0.0, i as f64, side, i as f64 + 0.2))
        .collect();
    PhysCellDef::new("wires", shapes, vec![])
}

#[test]
fn reflection_keeps_and_quarter_turns_flip_anisotropy() {
    // A 4 um block splats its summary; a 40 um block (10 tiles) is expanded.
    for side in [4.0, 40.0] {
        let mut cells = vec![wires(side)];
        // Nested: a quarter turn inside a cell that turns again.
        let inner = sref(&cells, 0, (0.0, 0.0), 90.0, false);
        cells.push(PhysCellDef::new("turned", vec![], vec![inner]));
        let placements = [
            (0, 0.0, false, 1.0),
            (0, 0.0, true, 1.0),
            (0, 90.0, false, -1.0),
            (0, 270.0, false, -1.0),
            (1, 90.0, false, 1.0),
            (1, 0.0, false, -1.0),
        ];
        let refs = placements
            .iter()
            .enumerate()
            .map(|(i, &(cell, angle, reflect, _))| {
                sref(
                    &cells,
                    cell,
                    (150.0 * i as f64 + 100.0, 500.0),
                    angle,
                    reflect,
                )
            })
            .collect();
        cells.push(PhysCellDef::new(
            "top",
            vec![rect(BOUNDARY, 0.0, 0.0, 1024.0, 1024.0)],
            refs,
        ));
        let chip = layout(cells);
        let map = build_die_map(&chip).unwrap();
        for (i, &(_, angle, reflect, sign)) in placements.iter().enumerate() {
            let at = chip.ref_at(chip.top_cell, i).parent_bbox.expand(1.0);
            let aniso = mean_aniso(&lit_in(&map, at));
            assert!(
                aniso * sign > 60.0,
                "side {side}, R{angle} reflect {reflect}: {aniso:.1}"
            );
        }
    }
}

#[test]
fn horizontal_and_vertical_runs_lean_apart_and_higher_metal_stacks_higher() {
    let mut shapes = vec![rect(BOUNDARY, 0.0, 0.0, 256.0, 256.0)];
    for i in 0..40 {
        let y = f64::from(i);
        shapes.push(rect(MET1, 10.0, 10.0 + y, 50.0, 10.2 + y));
        shapes.push(rect(MET1, 100.0 + y, 10.0, 100.2 + y, 50.0));
        shapes.push(rect(MET3, 10.0, 100.0 + y, 50.0, 100.2 + y));
    }
    let map = build_die_map(&layout(vec![PhysCellDef::new("top", shapes, vec![])])).unwrap();
    let region = |x: f64, y: f64| lit_in(&map, Aabb::new(x + 2.0, y + 2.0, x + 38.0, y + 38.0));
    let (h1, v1, h3) = (region(10.0, 10.0), region(100.0, 10.0), region(10.0, 100.0));
    assert!(mean_aniso(&h1) > 100.0 && mean_aniso(&h3) > 100.0);
    assert!(mean_aniso(&v1) < -100.0);
    assert!(h1.iter().chain(&v1).all(|t| t.stack_height == 0));
    assert!(h3.iter().all(|t| t.stack_height == 255));
    assert!(
        h1.iter().chain(&h3).all(|t| t.grating > 0),
        "0.2 um lines are a grating"
    );
}

fn distance(a: Rgba, b: Rgba) -> u32 {
    u32::from(a.r.abs_diff(b.r)) + u32::from(a.g.abs_diff(b.g)) + u32::from(a.b.abs_diff(b.b))
}

#[test]
fn strips_shade_bilinearly_and_bare_silicon_is_the_substrate() {
    assert_eq!(SILICON.to_hex(), "#0d111a");
    let metal = DieTile {
        density: 255,
        stack_height: 128,
        anisotropy: 0,
        grating: 200,
    };
    let strip = |width, height, tiles| DieMap {
        bounds: Aabb::new(0.0, 0.0, 1.0, 1.0),
        width,
        height,
        tiles,
    };
    // 1 x 2 and 2 x 1: the missing neighbour repeats the edge tile.
    for (map, vertical) in [
        (strip(1, 2, vec![metal, DieTile::default()]), true),
        (strip(2, 1, vec![metal, DieTile::default()]), false),
    ] {
        let at = |t: f32, across: f32| {
            if vertical {
                map.shade_uv(across, t)
            } else {
                map.shade_uv(t, across)
            }
        };
        for across in [0.0, 0.5, 1.0] {
            assert_eq!(at(0.75, across), SILICON);
            assert_eq!(at(1.0, across), SILICON);
            let (full, half) = (at(0.25, across), at(0.5, across));
            assert_ne!(at(0.0, across), SILICON);
            let (d_full, d_half) = (distance(full, SILICON), distance(half, SILICON));
            assert!(d_half > 0 && d_half < d_full, "{full:?} {half:?}");
        }
    }
    let bare = strip(3, 3, vec![DieTile::default(); 9]);
    for (u, v) in [(0.0, 0.0), (0.3, 0.7), (1.0, 1.0)] {
        assert_eq!(bare.shade_uv(u, v), SILICON);
    }
    // Less metal sits closer to the substrate; stack height turns the hue.
    let one = |t: DieTile| strip(1, 1, vec![t]).shade_uv(0.5, 0.5);
    let thin = one(DieTile {
        density: 64,
        ..metal
    });
    assert!(distance(thin, SILICON) < distance(one(metal), SILICON));
    assert_ne!(
        one(metal),
        one(DieTile {
            stack_height: 0,
            ..metal
        })
    );
}

/// `cols x rows` array of a 0.4 um met1 square.
fn dense_array(cols: u32, rows: u32, cs: Point, rs: Point) -> PhysicalLayout {
    let mut cells = vec![PhysCellDef::new(
        "bit",
        vec![rect(MET1, 0.0, 0.0, 0.4, 0.4)],
        vec![],
    )];
    let r = aref(&cells, 0, cols, rows, cs, rs);
    cells.push(PhysCellDef::new("top", vec![], vec![r]));
    layout(cells)
}

#[test]
fn arrays_splat_per_instance_when_sparse_and_per_tile_when_dense() {
    // 1000 x 1000 instances at a 1 um pitch, 3.9 um tiles: spread by lattice fill.
    let chip = dense_array(1000, 1000, Point::new(1.0, 0.0), Point::new(0.0, 1.0));
    let start = Instant::now();
    let map = build_die_map(&chip).unwrap();
    let ms = start.elapsed().as_secs_f64() * 1e3;
    println!("1000x1000 AREF build_die_map: {ms:.3} ms");
    assert_eq!((map.width, map.height), (256, 256));
    assert!(size_of_val(map.tiles.as_slice()) <= 262_144);
    // met1 is the lowest optical layer (weight 0.45); each lattice cell is 16% metal.
    let want = ((1.0 - (-1.35_f32 * 0.16 * 0.45).exp()) * 255.0).round() as u8;
    for (i, t) in map.tiles.iter().enumerate() {
        let (c, r) = (i % 256, i / 256);
        if (1..255).contains(&c) && (1..255).contains(&r) {
            assert!(
                t.density.abs_diff(want) <= 1,
                "tile ({c}, {r}): {} vs {want}",
                t.density
            );
        }
    }
    #[cfg(not(debug_assertions))]
    assert!(ms < 5.0, "1M-instance AREF took {ms:.3} ms");

    // A skewed lattice leaves the empty corners of its bounding box dark.
    let skewed = build_die_map(&dense_array(
        300,
        300,
        Point::new(1.0, 0.0),
        Point::new(1.0, 1.0),
    ))
    .unwrap();
    assert!(tile_at(&skewed, 300.0, 150.0).density > 0);
    assert_eq!(tile_at(&skewed, 20.0, 280.0).density, 0);
    assert_eq!(tile_at(&skewed, 580.0, 20.0).density, 0);

    // 20 x 20 sub-tile cells 13 tiles apart light only their own tiles.
    let sparse = build_die_map(&dense_array(
        20,
        20,
        Point::new(12.0, 0.0),
        Point::new(0.0, 12.0),
    ))
    .unwrap();
    assert!(tile_at(&sparse, 0.2, 0.2).density > 0 && tile_at(&sparse, 120.2, 120.2).density > 0);
    assert_eq!(tile_at(&sparse, 6.0, 6.0).density, 0);
    let lit = sparse.tiles.iter().filter(|t| t.density > 0).count();
    assert!((400..=1600).contains(&lit), "{lit} tiles lit");
}

#[test]
fn bent_polygons_deposit_their_real_area() {
    let die = rect(BOUNDARY, 0.0, 0.0, 2560.0, 2560.0);
    let one = |shape: PhysShape| {
        let map = build_die_map(&layout(vec![PhysCellDef::new(
            "top",
            vec![die.clone(), shape],
            vec![],
        )]))
        .unwrap();
        tile_at(&map, 1.0, 1.0).density
    };
    // An L of 5 um^2 in a 9 um^2 box deposits like a 5 um^2 bar.
    let l = polygon(
        MET1,
        &[
            (2.0, 2.0),
            (5.0, 2.0),
            (5.0, 3.0),
            (3.0, 3.0),
            (3.0, 5.0),
            (2.0, 5.0),
        ],
    );
    let (bent, bar) = (one(l), one(rect(MET1, 2.0, 2.0, 7.0, 3.0)));
    assert!(bent > 0 && bent.abs_diff(bar) <= 1, "L {bent} vs bar {bar}");

    // A 2 mm L ribbon lights its arms, not the corner between them.
    let ribbon = polygon(
        MET1,
        &[
            (0.0, 0.0),
            (2000.0, 0.0),
            (2000.0, 10.0),
            (10.0, 10.0),
            (10.0, 2000.0),
            (0.0, 2000.0),
        ],
    );
    let map = build_die_map(&layout(vec![PhysCellDef::new(
        "top",
        vec![die, ribbon],
        vec![],
    )]))
    .unwrap();
    assert!(tile_at(&map, 1000.0, 5.0).density > 0 && tile_at(&map, 5.0, 1000.0).density > 0);
    assert_eq!(tile_at(&map, 1000.0, 1000.0).density, 0);
    assert_eq!(tile_at(&map, 1000.0, 5.0), tile_at(&map, 1500.0, 5.0));
}

/// One 120 x 40 HalfBlock frame with the die view on: query, render, and the
/// shaded silicon under each die dot the optical pass blends. Returns ms.
fn die_frame(
    chip: &PhysicalLayout,
    die: &Arc<DieMap>,
    camera: &Camera,
    surface: &mut HalfBlockSurface,
) -> f64 {
    let area = Rect::new(0, 0, 120, 40);
    let start = Instant::now();
    let view = camera.viewport_aabb(f64::from(area.width), f64::from(area.height));
    let scene = chip.query_viewport(view, camera.zoom, None, None);
    assert!(Arc::ptr_eq(scene.die_map.as_ref().unwrap(), die));
    let mut buf = Buffer::empty(area);
    let ctx = FrameContext {
        die_view: true,
        ..FrameContext::default()
    };
    surface.render(&scene, camera, None, area, &mut buf, ctx);
    let mut lit = 0u32;
    if die_blend(die.bounds, camera, area) > 0.0 {
        let b = die.bounds;
        for dy in 0..80 {
            for x in 0..120 {
                let p = camera.screen_to_world(f64::from(x) + 0.5, (f64::from(dy) + 0.5) * 0.5);
                if b.contains(p) {
                    let (u, v) = ((p.x - b.min_x) / b.width(), (p.y - b.min_y) / b.height());
                    lit += u32::from(die.shade_uv(u as f32, v as f32) != SILICON);
                }
            }
        }
    }
    let ms = start.elapsed().as_secs_f64() * 1e3;
    std::hint::black_box(lit);
    ms
}

#[test]
fn gds_104k_die_map_builds_and_renders_with_the_die_view() {
    let mut worst = (0.0_f64, 0.0_f64);
    for (name, write) in [
        ("array", write_array_gds as fn(&Path)),
        ("flat", write_flat_gds),
    ] {
        let path = temp_gds(&format!("perf_{name}"), write);
        // The build alone, on the same data read without indexes.
        let unindexed = load_gds_unindexed(&path, None, PdkPreset::Sky130).unwrap();
        let build_ms = (0..3)
            .map(|_| {
                let start = Instant::now();
                std::hint::black_box(build_die_map(&unindexed).unwrap());
                start.elapsed().as_secs_f64() * 1e3
            })
            .fold(f64::INFINITY, f64::min);
        drop(unindexed);
        let start = Instant::now();
        let chip = load_gds(&path, None, PdkPreset::Sky130).unwrap();
        let load_ms = start.elapsed().as_secs_f64() * 1e3;
        std::fs::remove_file(&path).unwrap();
        let die = chip.die_map.clone().expect("indexed load builds the map");

        let (w, h) = (120.0, 40.0);
        let area = Rect::new(0, 0, 120, 40);
        let mut camera = Camera::default();
        camera.fit_to(chip.bounds, w, h);
        let mut surface = HalfBlockSurface::default();
        let mut frames = Vec::new();
        for (label, factor) in [("fit", 1.0), ("mid", 3.0), ("cad", 2.0)] {
            camera.zoom_at(factor, w * 0.5, h * 0.5);
            let blend = die_blend(die.bounds, &camera, area);
            match label {
                "fit" => assert_eq!(blend, 1.0),
                "mid" => assert!(blend > 0.0 && blend < 1.0, "mid blend {blend}"),
                _ => assert_eq!(blend, 0.0),
            }
            frames.push((label, blend, die_frame(&chip, &die, &camera, &mut surface)));
        }
        let frame_ms = frames.iter().map(|f| f.2).fold(0.0, f64::max);
        println!(
            "{name}: build_die_map {build_ms:.2} ms (unindexed), indexed load {load_ms:.1} ms, {}x{} tiles, frames {}",
            die.width,
            die.height,
            frames
                .iter()
                .map(|(l, b, ms)| format!("{l} (blend {b:.2}) {ms:.2} ms"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        worst = (worst.0.max(build_ms), worst.1.max(frame_ms));
    }
    let samples = 1_000_000;
    let die = square(10.0).die_map.unwrap();
    let start = Instant::now();
    for i in 0..samples {
        let t = i as f32 / samples as f32;
        std::hint::black_box(die.shade_uv(t, 1.0 - t));
    }
    let ns = start.elapsed().as_secs_f64() * 1e9 / f64::from(samples);
    println!(
        "phys_die_map: worst build {:.2} ms, worst die-view frame {:.2} ms, shade_uv {ns:.1} ns/sample",
        worst.0, worst.1
    );
    #[cfg(not(debug_assertions))]
    {
        assert!(worst.0 < 33.0, "build_die_map {:.2} ms", worst.0);
        assert!(worst.1 < 33.0, "die-view frame {:.2} ms", worst.1);
    }
}
