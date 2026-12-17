//! Phase G3B: the cross-probe map's reverse lookups formed on demand,
//! viewport queries with no room or no canvas, unindexed cells, and OASIS
//! grid repetitions kept as one shape through loading, queries, export, the
//! die map, congestion and cross-sections, each checked against its copies.

use std::path::PathBuf;
use std::process::Command;

use sililand::ir::{DesignRef, InstanceId, ModuleId};
use sililand::phys::{
    Affine2d, ArrayGrid, CellRef, CongestionMap, CrossProbeMap, CrossSection, PdkPreset,
    PhysCellDef, PhysComponentMeta, PhysGeom, PhysNetMeta, PhysRef, PhysShape, PhysicalLayout,
    RepeatedGeom, build_die_map, chip_aabb_to_world, load_oasis,
};
use sililand::scene::{Aabb, Anchor, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};
use sililand::tui::App;
use sililand::verilog::{ParseOptions, parse_verilog};

const MET1: LayerId = LayerId::PHYS_BASE;
const MET2: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);
const GUIDE: LayerId = LayerId(LayerId::PHYS_BASE.0 + 2);

/// A per-test temp file, removed when dropped.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("sililand_g3b_{}_{name}", std::process::id())))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn layers() -> Vec<Layer> {
    [
        ("met1", MET1, 70),
        ("met2", MET2, 90),
        ("prBoundary", GUIDE, 0),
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

fn label(x: f64, y: f64, text: &str) -> PhysShape {
    PhysShape {
        layer: MET1,
        ref_id: None,
        geom: PhysGeom::label(Point::new(x, y), text, Anchor::Left),
    }
}

fn grid(cols: u32, rows: u32, cs: (f64, f64), rs: (f64, f64)) -> ArrayGrid {
    ArrayGrid {
        cols,
        rows,
        col_step: Point::new(cs.0, cs.1),
        row_step: Point::new(rs.0, rs.1),
    }
}

/// `s` repeated over `grid`.
fn repeated(s: PhysShape, grid: ArrayGrid) -> PhysShape {
    PhysShape {
        geom: PhysGeom::Repeated(Box::new(RepeatedGeom::new(s.geom, grid))),
        ..s
    }
}

/// Every repetition replaced by its copies, row by row.
fn expand(shapes: &[PhysShape]) -> Vec<PhysShape> {
    let mut out = Vec::new();
    for s in shapes {
        let PhysGeom::Repeated(r) = &s.geom else {
            out.push(s.clone());
            continue;
        };
        let (cs, rs) = (r.grid.col_step, r.grid.row_step);
        for row in 0..r.grid.rows {
            for c in 0..r.grid.cols {
                let (c, row) = (f64::from(c), f64::from(row));
                let at = Affine2d {
                    tx: c * cs.x + row * rs.x,
                    ty: c * cs.y + row * rs.y,
                    ..Affine2d::IDENTITY
                };
                let geom = match &r.geom {
                    PhysGeom::Rect(b) => PhysGeom::Rect(at.apply_aabb(*b)),
                    PhysGeom::Polygon(p) => {
                        PhysGeom::polygon(p.iter().map(|&q| at.apply(q)).collect())
                    }
                    PhysGeom::Label(l) => {
                        PhysGeom::label(at.apply(l.pos), l.text.clone(), l.anchor)
                    }
                    g => panic!("no repeated {g:?}"),
                };
                out.push(PhysShape { geom, ..s.clone() });
            }
        }
    }
    out
}

/// The last cell is the top.
fn layout(cells: Vec<PhysCellDef>) -> PhysicalLayout {
    let top_cell = cells.len() - 1;
    PhysicalLayout {
        title: "g3b".into(),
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

/// A flat die `w x h` holding `shapes`.
fn flat(w: f64, h: f64, mut shapes: Vec<PhysShape>) -> PhysicalLayout {
    shapes.push(rect(GUIDE, 0.0, 0.0, w, h));
    layout(vec![PhysCellDef::new("top", shapes, vec![])])
}

/// [`flat`], and the same die with every repetition expanded.
fn flat_pair(w: f64, h: f64, shapes: Vec<PhysShape>) -> (PhysicalLayout, PhysicalLayout) {
    let copies = expand(&shapes);
    (flat(w, h, shapes), flat(w, h, copies))
}

fn place(cells: &[PhysCellDef], cell_idx: usize, at: (f64, f64), angle: f64) -> CellRef {
    let origin = Point::new(at.0, at.1);
    let base = Affine2d::from_gds(origin, angle, false, 1.0);
    CellRef {
        cell_idx,
        comp_id: None,
        origin,
        angle_deg: angle,
        reflect_x: false,
        mag: 1.0,
        array: None,
        parent_bbox: base.apply_aabb(cells[cell_idx].local_bbox),
    }
}

/// The whole die at `zoom` cells per um, `max` shapes when budgeted.
fn query(l: &PhysicalLayout, zoom: f64, max: Option<usize>) -> Vec<SceneItem> {
    let mut scene = Scene::empty();
    match max {
        Some(max) => l.query_viewport_budgeted_into(l.bounds, zoom, None, None, max, &mut scene),
        None => l.query_viewport_into(l.bounds, zoom, None, None, &mut scene),
    }
    scene.items
}

fn sorted(items: &[SceneItem]) -> Vec<String> {
    let mut out: Vec<String> = items.iter().map(|i| format!("{i:?}")).collect();
    out.sort();
    out
}

fn is_label(i: &SceneItem) -> bool {
    matches!(i.primitive, Primitive::Label { .. })
}

// ---------------------------------------------------------------- cross-probe

#[test]
fn cross_probe_reverse_lookups_follow_moves_clones_and_equality() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/02_alu_hier.v");
    let design = parse_verilog(&ParseOptions {
        paths: vec![path],
        ..ParseOptions::default()
    })
    .unwrap();
    let top = design.find_module("alu_top").unwrap();
    let mut probe = layout(vec![PhysCellDef::new("top", vec![], vec![])]);
    probe.components.push(PhysComponentMeta {
        id: 0,
        inst_name: "u_rf".into(),
        macro_name: "X".into(),
        bbox: Aabb::new(0.0, 0.0, 1.0, 1.0),
        origin_um: Point::new(0.0, 0.0),
        orient: "N".into(),
        has_lef_size: false,
    });
    probe.nets.push(PhysNetMeta {
        id: 0,
        net_name: "alu_result".into(),
        bbox: None,
        pins: Vec::new(),
    });
    let built = CrossProbeMap::build(&design, top, &probe);
    let u_rf = DesignRef::Instance(
        top,
        design
            .module(top)
            .instances
            .iter()
            .find(|i| i.name == "u_rf")
            .unwrap()
            .id,
    );
    // One map looked up, its twin not yet: still equal.
    let looked = built.clone();
    assert_eq!(looked.phys_matches(u_rf), [PhysRef::Component(0)]);
    assert_eq!(looked, built);
    assert_eq!(built, looked);

    let (a, b) = (
        DesignRef::Instance(ModuleId(0), InstanceId(1)),
        DesignRef::Instance(ModuleId(0), InstanceId(2)),
    );
    let mut map = CrossProbeMap::default();
    map.insert_phys(PhysRef::Component(3), a);
    map.insert_phys(PhysRef::Component(7), a);
    map.insert_phys(PhysRef::Net(2), b);
    assert_eq!(
        map.phys_matches(a),
        [PhysRef::Component(3), PhysRef::Component(7)]
    );

    // A clone keeps the order and then moves on its own.
    let mut moved = map.clone();
    assert_eq!(moved, map);
    moved.insert_phys(PhysRef::Component(3), b);
    assert_eq!(moved.phys_matches(a), [PhysRef::Component(7)]);
    assert_eq!(
        moved.phys_matches(b),
        [PhysRef::Net(2), PhysRef::Component(3)]
    );
    assert_eq!(
        map.phys_matches(a),
        [PhysRef::Component(3), PhysRef::Component(7)]
    );
    assert_ne!(moved, map);

    // Moved back, it comes last: the same matches in another order differ.
    moved.insert_phys(PhysRef::Component(3), a);
    assert_eq!(
        moved.phys_matches(a),
        [PhysRef::Component(7), PhysRef::Component(3)]
    );
    assert_eq!(moved.phys_matches(b), [PhysRef::Net(2)]);
    assert_ne!(moved, map);
    // The same pair again keeps its place.
    moved.insert_phys(PhysRef::Component(7), a);
    assert_eq!(
        moved.phys_matches(a),
        [PhysRef::Component(7), PhysRef::Component(3)]
    );
    assert_eq!(moved.phys_len(), 3);
}

// ---------------------------------------------------------------- hier

#[test]
fn a_budget_of_zero_keeps_only_labels_and_selectable_shapes() {
    let leaf = PhysCellDef::new("leaf", vec![rect(MET2, 0.0, 0.0, 2.0, 2.0)], vec![]);
    let shapes = vec![
        rect(MET1, 0.0, 0.0, 4.0, 1.0),
        repeated(
            rect(MET1, 0.0, 5.0, 1.0, 6.0),
            grid(4, 3, (2.0, 0.0), (0.0, 2.0)),
        ),
        label(1.0, 1.0, "a"),
        rect(GUIDE, 0.0, 0.0, 20.0, 20.0),
    ];
    let mut cells = vec![leaf];
    let mut comp = place(&cells, 0, (10.0, 10.0), 0.0);
    comp.comp_id = Some(0);
    cells.push(PhysCellDef::new("top", shapes, vec![comp]));
    let l = layout(cells);
    let all = query(&l, 10.0, None);
    let kept = query(&l, 10.0, Some(0));
    let must: Vec<SceneItem> = (all.iter())
        .filter(|i| is_label(i) || i.design_ref.is_some())
        .cloned()
        .collect();
    assert_eq!(kept, must);
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(all.len() > kept.len() + 12);
}

#[test]
fn budgeted_repetitions_sample_like_their_copies() {
    let (rep, copies) = flat_pair(
        40.0,
        40.0,
        vec![
            repeated(
                rect(MET1, 0.0, 0.0, 1.0, 1.0),
                grid(10, 10, (2.0, 0.0), (0.0, 3.0)),
            ),
            repeated(
                rect(MET2, 0.5, 0.5, 1.5, 1.0),
                grid(7, 1, (3.0, 1.0), (0.0, 0.0)),
            ),
        ],
    );
    // The copies sit in the index in another order, so a sample may pick
    // others, but as many of each layer.
    let all = sorted(&query(&rep, 10.0, None));
    assert_eq!(all, sorted(&query(&copies, 10.0, None)));
    let per_layer = |items: &[SceneItem]| {
        [MET1, MET2, GUIDE].map(|l| items.iter().filter(|i| i.layer == l).count())
    };
    for max in [0, 1, 10, 50, 107, 1000] {
        let (a, b) = (
            query(&rep, 10.0, Some(max)),
            query(&copies, 10.0, Some(max)),
        );
        assert_eq!(per_layer(&a), per_layer(&b), "max {max}");
        assert!(sorted(&a).iter().all(|i| all.binary_search(i).is_ok()));
        // Each slot's quota rounds down, so a sample may fall short of `max`.
        assert!(
            a.len() <= max && a.len() + 3 > max.min(all.len()),
            "max {max}: {}",
            a.len()
        );
    }
}

#[test]
fn layout_pane_without_a_canvas_lists_the_layers_and_queries_nothing() {
    let l = flat(
        10.0,
        10.0,
        vec![rect(MET1, 0.0, 0.0, 5.0, 5.0), label(1.0, 1.0, "a")],
    );
    let app = App::new_layout(l.clone(), None);
    let scene = &app.left.scene;
    assert!(scene.items.is_empty(), "{:?}", scene.items);
    assert_eq!(scene.layers, l.layers);
    assert_eq!((&scene.title, scene.bounds), (&l.title, l.bounds));
    assert!(scene.isotropic_svg);
}

#[test]
fn unindexed_cells_query_like_indexed_ones() {
    let shapes = vec![
        rect(MET1, 0.0, 0.0, 30.0, 1.0),
        rect(MET1, 40.0, 40.0, 40.05, 40.05),
        rect(MET2, 5.0, 5.0, 6.0, 6.0),
        rect(MET2, 70.0, 70.0, 75.0, 75.0),
        repeated(
            rect(MET1, 0.0, 10.0, 1.0, 11.0),
            grid(30, 2, (2.0, 0.0), (0.0, 2.0)),
        ),
        label(2.0, 2.0, "x"),
        rect(GUIDE, 0.0, 0.0, 80.0, 80.0),
    ];
    let indexed = layout(vec![PhysCellDef::new("top", shapes.clone(), vec![])]);
    let unindexed = layout(vec![PhysCellDef::new_unindexed("top", shapes, vec![])]);
    // A view over part of the die, at a zoom that hides the tiny square.
    let view = chip_aabb_to_world(Aabb::new(0.0, 0.0, 20.0, 20.0));
    for zoom in [1.0, 10.0] {
        let run = |l: &PhysicalLayout| l.query_viewport(view, zoom, None, None).items;
        let (a, b) = (run(&indexed), run(&unindexed));
        assert_eq!(sorted(&a), sorted(&b), "zoom {zoom}");
        assert!(!a.is_empty());
        let far =
            |i: &SceneItem| matches!(i.primitive, Primitive::Rect { min, .. } if min.x >= 70.0);
        assert!(!b.iter().any(far));
    }
}

// ---------------------------------------------------------------- OASIS

const MAGIC: &[u8] = b"%SEMI-OASIS\r\n";
const START: [u8; 20] = [
    0x01, 0x03, b'1', b'.', b'0', 0x00, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// An OASIS file of 1 DBU = 1 um whose cell `TOP` holds `body`.
fn oasis(body: &[u8]) -> Vec<u8> {
    let mut end = vec![0x02];
    end.extend([0x80; 253]);
    end.extend([0x00, 0x00]);
    [MAGIC, &START, &[0x0E, 0x03, b'T', b'O', b'P'], body, &end].concat()
}

fn load_oas(name: &str, body: &[u8]) -> PhysicalLayout {
    let path = Temp::new(name);
    std::fs::write(&path.0, oasis(body)).unwrap();
    load_oasis(&path.0, None, PdkPreset::Generic).unwrap()
}

/// RECTANGLE 1 x 1 at the origin, repeated as a `u32::MAX` x `u32::MAX` grid 1 apart.
const MAX_GRID: [u8; 21] = [
    0x14, 0x7F, 0x01, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0xFD, 0xFF, 0xFF, 0xFF, 0x0F, 0xFD, 0xFF,
    0xFF, 0xFF, 0x0F, 0x01, 0x01,
];

#[test]
fn a_max_grid_loads_and_its_export_fails_before_any_file() {
    let l = load_oas("max.oas", &MAX_GRID);
    let shapes: Vec<_> = l.cells[l.top_cell]
        .shapes()
        .map(|s| s.into_owned())
        .collect();
    assert_eq!(shapes.len(), 1);
    let PhysGeom::Repeated(r) = &shapes[0].geom else {
        panic!("{:?}", shapes[0].geom);
    };
    assert_eq!((r.grid.cols, r.grid.rows), (u32::MAX, u32::MAX));
    assert!(l.die_map.is_some());
    // Queries stay within their budget and the overview within its own.
    assert_eq!(query(&l, 1.0, Some(100)).len(), 100);
    // At the overview's zoom 1 um copies are too small to show.
    assert!(l.overview_scene().items.is_empty());
    // Layer 1 names no metal, but the walk over every copy still ends.
    assert!(CongestionMap::build(&l).is_none());

    let input = Temp::new("max_cli.oas");
    std::fs::write(&input.0, oasis(&MAX_GRID)).unwrap();
    let export = |out: &Temp| {
        Command::new(env!("CARGO_BIN_EXE_sililand"))
            .args([
                "export".as_ref(),
                input.0.as_os_str(),
                "-o".as_ref(),
                out.0.as_os_str(),
            ])
            .env_remove("TMUX")
            .output()
            .unwrap()
    };
    let fresh = Temp::new("max_fresh.svg");
    let run = export(&fresh);
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success());
    assert!(err.contains("shapes"), "{err}");
    assert!(!fresh.0.exists());
    let kept = Temp::new("max_kept.svg");
    std::fs::write(&kept.0, b"keep").unwrap();
    assert!(!export(&kept).status.success());
    assert_eq!(std::fs::read(&kept.0).unwrap(), b"keep");
}

#[test]
fn repeated_text_is_named_once_and_never_abbreviated() {
    let body = [
        // TEXT 0CNXYRTL = 0111_1111: text reference 5, textlayer 1, texttype 0,
        // at (2, 2), repetition 1: 2 x 3, spaces 4 and 5.
        0x13, 0x7F, 0x05, 0x01, 0x00, 0x02, 0x02, 0x01, 0x00, 0x01, 0x04, 0x05,
        // TEXT at x 30, repetition 2: 2 columns 1 apart.
        0x13, 0x0C, 0x3C, 0x02, 0x00, 0x01,
        // RECTANGLE 1 x 1 on layer 1 at (0, 40), repetition 2: 5 columns 2 apart.
        0x14, 0x7F, 0x01, 0x00, 0x01, 0x01, 0x00, 0x50, 0x02, 0x03, 0x02,
        // TEXTSTRING 6 "hi" as reference 5, after its use.
        0x06, 0x02, b'h', b'i', 0x05,
    ];
    let l = load_oas("text.oas", &body);
    let shapes: Vec<_> = l.cells[l.top_cell]
        .shapes()
        .map(|s| s.into_owned())
        .collect();
    assert_eq!(shapes.len(), 3);
    for s in &shapes[..2] {
        let PhysGeom::Repeated(r) = &s.geom else {
            panic!("{:?}", s.geom);
        };
        let PhysGeom::Label(t) = &r.geom else {
            panic!("{:?}", r.geom);
        };
        assert_eq!(t.text, "hi");
    }
    // Every copy shows, however close: 6 + 2 labels and 5 boxes.
    for max in [None, Some(13), Some(1000)] {
        let items = query(&l, 10.0, max);
        let texts: Vec<&str> = (items.iter())
            .filter_map(|i| match &i.primitive {
                Primitive::Label { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["hi"; 8], "max {max:?}");
        assert_eq!(items.len(), 13, "max {max:?}");
    }
}

// ---------------------------------------------------------------- die map

#[test]
fn die_map_deposits_sparse_copies_exactly_and_dense_lattices_by_tile() {
    // 20 um apart on a die of 100 um tiles of 0.4 um: copy by copy.
    let (rep, copies) = flat_pair(
        100.0,
        100.0,
        vec![
            repeated(
                rect(MET1, 1.0, 1.0, 2.5, 2.0),
                grid(4, 3, (20.0, 0.0), (0.0, 30.0)),
            ),
            repeated(
                rect(MET2, 3.0, 90.0, 4.0, 91.0),
                grid(5, 1, (17.0, 2.0), (0.0, 0.0)),
            ),
        ],
    );
    let (a, b) = (
        build_die_map(&rep).unwrap(),
        build_die_map(&copies).unwrap(),
    );
    assert_eq!(a, b);
    assert!(a.tiles.iter().filter(|t| t.density > 0).count() > 17);

    // 0.25 um apart over [0, 50]^2: each tile the lattice reaches is 64% met1
    // (weight 0.45), as for an array.
    let dense = repeated(
        rect(MET1, 0.0, 0.0, 0.2, 0.2),
        grid(200, 200, (0.25, 0.0), (0.0, 0.25)),
    );
    let a = build_die_map(&flat(100.0, 100.0, vec![dense])).unwrap();
    let want = ((1.0 - (-1.35_f32 * 0.64 * 0.45).exp()) * 255.0).round() as u8;
    let w = usize::from(a.width);
    let tile = |m: &sililand::phys::DieMap, x: f64, y: f64| {
        let (cx, cy) = (
            (x / 100.0 * w as f64) as usize,
            ((100.0 - y) / 100.0 * f64::from(a.height)) as usize,
        );
        m.tiles[cy * w + cx]
    };
    for (x, y) in [(10.0, 10.0), (25.0, 40.0), (45.0, 5.0)] {
        let d = tile(&a, x, y).density;
        assert!(d.abs_diff(want) <= 1, "({x}, {y}): {d} vs {want}");
    }
    for (x, y) in [(60.0, 10.0), (10.0, 60.0), (90.0, 90.0)] {
        assert_eq!(tile(&a, x, y).density, 0, "({x}, {y})");
    }

    // Copies on one another cover what one does; a lone row reaches its line.
    let stacked = repeated(
        rect(MET1, 10.0, 10.0, 30.0, 12.0),
        grid(1000, 1000, (0.0, 0.0), (0.0, 0.0)),
    );
    let rep = flat(100.0, 100.0, vec![stacked]);
    let one = flat(100.0, 100.0, vec![rect(MET1, 10.0, 10.0, 30.0, 12.0)]);
    let (a, b) = (build_die_map(&rep).unwrap(), build_die_map(&one).unwrap());
    let lit =
        |m: &sililand::phys::DieMap| m.tiles.iter().map(|t| t.density > 0).collect::<Vec<_>>();
    assert_eq!(lit(&a), lit(&b));
    let line = repeated(
        rect(MET1, 0.0, 50.0, 0.1, 50.1),
        grid(400, 1, (0.2, 0.0), (0.0, 0.0)),
    );
    let rep = flat(100.0, 100.0, vec![line]);
    let a = build_die_map(&rep).unwrap();
    assert!(tile(&a, 40.0, 50.05).density > 0);
    assert_eq!(tile(&a, 40.0, 52.0).density, 0);
    assert_eq!(tile(&a, 90.0, 50.05).density, 0);

    // A cell summarized once per copy, placed small.
    let leaf = |shapes| PhysCellDef::new("leaf", shapes, vec![]);
    let small = repeated(
        rect(MET1, 0.0, 0.0, 0.01, 0.01),
        grid(3, 2, (0.02, 0.0), (0.0, 0.02)),
    );
    let build = |shapes: Vec<PhysShape>| {
        let mut cells = vec![leaf(shapes)];
        let refs = vec![
            place(&cells, 0, (10.0, 10.0), 0.0),
            place(&cells, 0, (40.0, 70.0), 90.0),
        ];
        cells.push(PhysCellDef::new(
            "top",
            vec![rect(GUIDE, 0.0, 0.0, 100.0, 100.0)],
            refs,
        ));
        build_die_map(&layout(cells)).unwrap()
    };
    assert_eq!(build(vec![small.clone()]), build(expand(&[small])));
}

// ---------------------------------------------------------------- congestion

#[test]
fn congestion_counts_saturate_at_every_site() {
    let huge = |shape: PhysShape, step: f64| {
        repeated(shape, grid(u32::MAX, u32::MAX, (step, 0.0), (0.0, step)))
    };
    let full = u64::MAX;
    // Stacked copies, placed copy by copy: one placement of many, twice.
    let stacked = huge(rect(MET1, 0.0, 0.0, 10.0, 1.0), 0.0);
    let l = flat(100.0, 100.0, vec![stacked.clone(), stacked]);
    assert_eq!(CongestionMap::build(&l).unwrap().contributed_shapes, full);
    // Copies past counting, shared by GCell, twice.
    let spread = huge(rect(MET1, 0.0, 0.0, 1.0, 0.5), 1.0);
    let l = flat(5e9, 5e9, vec![spread.clone(), spread]);
    let map = CongestionMap::build(&l).unwrap();
    assert_eq!(map.contributed_shapes, full);
    assert!(map.cells.iter().any(|c| c.shape_count == u16::MAX));
    // A repetition within one GCell, spread whole, twice.
    let tiny = huge(rect(MET1, 0.0, 0.0, 1.0, 0.5), 1e-6);
    let l = flat(1e6, 1e6, vec![tiny.clone(), tiny.clone()]);
    assert_eq!(CongestionMap::build(&l).unwrap().contributed_shapes, full);
    // A cell summing two such repetitions, placed small twice.
    let mut cells = vec![PhysCellDef::new("leaf", vec![tiny.clone(), tiny], vec![])];
    let refs = vec![
        place(&cells, 0, (10.0, 10.0), 0.0),
        place(&cells, 0, (5e5, 5e5), 0.0),
    ];
    cells.push(PhysCellDef::new(
        "top",
        vec![rect(GUIDE, 0.0, 0.0, 1e6, 1e6)],
        refs,
    ));
    assert_eq!(
        CongestionMap::build(&layout(cells))
            .unwrap()
            .contributed_shapes,
        full
    );
}

#[test]
fn congestion_matches_copies_and_shares_large_overlaps() {
    let lit = |m: &CongestionMap| {
        m.cells
            .iter()
            .map(|c| c.shape_count > 0)
            .collect::<Vec<_>>()
    };
    // Few copies: placed one by one, as the copies are.
    let (rep, copies) = flat_pair(
        128.0,
        64.0,
        vec![
            repeated(
                rect(MET1, 0.3, 0.3, 4.3, 0.8),
                grid(6, 4, (9.0, 0.0), (0.0, 7.0)),
            ),
            repeated(
                rect(MET1, 50.3, 1.3, 50.8, 9.3),
                grid(3, 1, (0.0, 0.0), (0.0, 0.0)),
            ),
        ],
    );
    let (a, b) = (
        CongestionMap::build(&rep).unwrap(),
        CongestionMap::build(&copies).unwrap(),
    );
    assert_eq!(a, b);

    // Large copies overlapping far past the GCell count: shared by GCell.
    let wide = repeated(
        rect(MET1, 0.3, 0.3, 40.3, 40.4),
        grid(100, 100, (0.5, 0.0), (0.0, 0.5)),
    );
    let (rep, copies) = flat_pair(128.0, 128.0, vec![wide]);
    let (a, b) = (
        CongestionMap::build(&rep).unwrap(),
        CongestionMap::build(&copies).unwrap(),
    );
    assert_eq!(a.contributed_shapes, 10_000);
    assert_eq!(a.contributed_shapes, b.contributed_shapes);
    let (la, lb) = (lit(&a), lit(&b));
    assert!(lb.iter().zip(&la).all(|(b, a)| !b || *a));
    let extra = la.iter().zip(&lb).filter(|(a, b)| **a && !**b).count();
    assert!(
        extra <= 2 * 128 + 2 * 128,
        "{extra} GCells lit past the copies"
    );
}

// ---------------------------------------------------------------- cross-section

fn spans(s: &CrossSection, layer: LayerId) -> Vec<(f64, f64)> {
    let i = s.stack.iter().position(|l| l.id == layer).unwrap();
    s.spans_by_layer[i].iter().map(|s| (s.t0, s.t1)).collect()
}

#[track_caller]
fn same(got: &[(f64, f64)], want: &[(f64, f64)]) {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let ok = got.len() == want.len()
        && (got.iter().zip(want)).all(|(g, w)| close(g.0, w.0) && close(g.1, w.1));
    assert!(ok, "got {got:?}, want {want:?}");
}

fn cut(l: &PhysicalLayout, a: (f64, f64), b: (f64, f64)) -> CrossSection {
    l.slice_cross_section(
        Point::new(a.0, -a.1),
        Point::new(b.0, -b.1),
        None,
        None,
        None,
    )
}

#[test]
fn cross_sections_join_runs_and_slice_diagonals_like_the_copies() {
    let shapes = vec![
        // Abutting along x, then gaps, then 2 x 3 on a skewed lattice.
        repeated(
            rect(MET1, 0.0, 0.0, 1.0, 1.0),
            grid(30, 1, (1.0, 0.0), (0.0, 0.0)),
        ),
        repeated(
            rect(MET1, 0.0, 3.0, 1.0, 4.0),
            grid(5, 2, (2.0, 0.0), (0.0, 0.5)),
        ),
        repeated(
            rect(MET2, 1.0, 6.0, 2.0, 6.5),
            grid(4, 3, (2.5, 0.5), (0.5, 2.0)),
        ),
        // Collinear steps have no lattice inverse.
        repeated(
            rect(MET2, 20.0, 0.0, 20.5, 0.5),
            grid(3, 2, (1.0, 1.0), (2.0, 2.0)),
        ),
        repeated(
            rect(MET1, 0.2, 20.0, 0.8, 20.6),
            grid(5, 5, (0.0, 0.0), (0.0, 0.0)),
        ),
    ];
    let (rep, copies) = flat_pair(40.0, 40.0, shapes);
    for (a, b) in [
        ((-1.0, 0.5), (35.0, 0.5)),
        ((-1.0, 3.7), (35.0, 3.7)),
        ((0.0, 0.0), (30.0, 30.0)),
        ((1.5, 5.0), (12.0, 14.0)),
        ((19.0, -1.0), (30.0, 10.0)),
        ((0.5, 30.0), (0.5, -1.0)),
        ((22.0, 1.0), (22.0, 1.0)),
    ] {
        let (x, y) = (cut(&rep, a, b), cut(&copies, a, b));
        for layer in [MET1, MET2] {
            same(&spans(&x, layer), &spans(&y, layer));
        }
    }
    same(
        &spans(&cut(&rep, (-1.0, 0.5), (35.0, 0.5)), MET1),
        &[(1.0 / 36.0, 31.0 / 36.0)],
    );
    assert_eq!(spans(&cut(&rep, (-1.0, 3.5), (35.0, 3.5)), MET1).len(), 5);

    // A repetition in a turned cell slices as its copies do.
    let inner = repeated(
        rect(MET1, 0.0, 0.0, 0.5, 2.0),
        grid(6, 1, (1.0, 0.0), (0.0, 0.0)),
    );
    let build = |shapes: Vec<PhysShape>| {
        let mut cells = vec![PhysCellDef::new("leaf", shapes, vec![])];
        let refs = vec![place(&cells, 0, (10.0, 10.0), 90.0)];
        cells.push(PhysCellDef::new(
            "top",
            vec![rect(GUIDE, 0.0, 0.0, 40.0, 40.0)],
            refs,
        ));
        layout(cells)
    };
    let (x, y) = (build(vec![inner.clone()]), build(expand(&[inner])));
    for (a, b) in [((9.0, 9.0), (9.0, 17.0)), ((8.0, 10.2), (11.0, 16.0))] {
        same(&spans(&cut(&x, a, b), MET1), &spans(&cut(&y, a, b), MET1));
    }

    // A run of u32::MAX abutting copies along the line is one span, found at once.
    let run = repeated(
        rect(MET1, 0.0, 0.0, 1.0, 1.0),
        grid(u32::MAX, 1, (1.0, 0.0), (0.0, 0.0)),
    );
    let l = flat(1.0, 1.0, vec![run]);
    let n = f64::from(u32::MAX);
    let s = cut(&l, (-1.0, 0.5), (n + 1.0, 0.5));
    same(
        &spans(&s, MET1),
        &[(1.0 / (n + 2.0), (n + 1.0) / (n + 2.0))],
    );
}
