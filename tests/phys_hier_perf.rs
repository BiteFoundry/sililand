//! PDK presets, hierarchical viewport/LOD/export queries and a 100k+ polygon
//! GDSII performance and peak-memory check.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gds21::{GdsBoundary, GdsElement, GdsLibrary, GdsPoint, GdsStruct};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::ir::{DesignRef, InstanceId, ModuleId};
use sililand::phys::{
    Affine2d, ArrayGrid, CellRef, CrossProbeMap, PackedRect, PackedRef, PdkPreset, PdkStack,
    PhysCellDef, PhysComponentMeta, PhysGeom, PhysNetMeta, PhysRef, PhysShape, PhysicalLayout,
    chip_aabb_to_world, load_def_unindexed_with_stack, load_def_with_stack,
    load_gds_unindexed_with_stack, load_gds_with_stack,
};
use sililand::render::{FrameContext, HalfBlockSurface, RenderSurface, SurfaceKind, TerminalCaps};
use sililand::scene::{
    Aabb, Anchor, Camera, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem,
};
use sililand::tui::App;

#[path = "common/gds_gen.rs"]
mod gds_gen;
use gds_gen::{write_array_gds, write_flat_gds};

// ------------------------------------------------------------- shape sizes

#[test]
fn shapes_and_references_stay_small() {
    let sizes = [
        ("PhysShape", size_of::<PhysShape>(), 56),
        ("CellRef", size_of::<CellRef>(), 96),
        ("SceneItem", size_of::<SceneItem>(), 64),
        ("Primitive", size_of::<Primitive>(), 48),
    ];
    println!("size_of: {sizes:?}");
    for (name, size, most) in sizes {
        assert!(size <= most, "{name} is {size} bytes, over {most}");
    }
    assert_eq!(size_of::<PackedRef>(), 16);
    assert_eq!(size_of::<PackedRect>(), 20);
}

#[test]
fn app_requery_reuses_scene_capacity_on_misses_and_keeps_gen_on_hits() {
    struct GenSpy(Rc<Cell<u64>>);

    impl RenderSurface for GenSpy {
        fn kind(&self) -> SurfaceKind {
            SurfaceKind::Box
        }

        fn render(
            &mut self,
            _: &Scene,
            _: &Camera,
            _: Option<DesignRef>,
            _: Rect,
            _: &mut Buffer,
            ctx: FrameContext,
        ) {
            self.0.set(ctx.scene_gen);
        }
    }

    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/sample_chip.gds");
    let phys = load_gds_with_stack(&path, None, &PdkStack::from_preset(PdkPreset::Sky130)).unwrap();
    let seen_gen = Rc::new(Cell::new(0));
    let mut app = App::layout_with_surface(
        phys,
        None,
        TerminalCaps::from_env(),
        Box::new(GenSpy(Rc::clone(&seen_gen))),
    );
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let draw = |app: &mut App, term: &mut Terminal<TestBackend>| {
        term.draw(|f| app.render(f)).unwrap();
    };
    draw(&mut app, &mut term);

    // Reserve extra room so two zoom misses stay inside the existing buffers
    // and prove `requery()` reuses `pane.scene` instead of allocating fresh Vecs.
    app.left.scene.items.reserve(2048);
    app.left.scene.layers.reserve(64);
    let items_cap = app.left.scene.items.capacity();
    let items_ptr = app.left.scene.items.as_ptr();
    let layers_cap = app.left.scene.layers.capacity();
    let layers_ptr = app.left.scene.layers.as_ptr();
    let gen0 = seen_gen.get();
    assert_ne!(gen0, 0);

    // Miss #1: zoom in forces a viewport requery while keeping both allocations.
    assert!(app.handle_key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE)));
    draw(&mut app, &mut term);
    let gen1 = seen_gen.get();
    assert_ne!(gen1, gen0, "zoom-in miss must bump scene_gen");
    assert_eq!(app.left.scene.items.capacity(), items_cap);
    assert_eq!(app.left.scene.items.as_ptr(), items_ptr);
    assert_eq!(app.left.scene.layers.capacity(), layers_cap);
    assert_eq!(app.left.scene.layers.as_ptr(), layers_ptr);

    // Cache hit: one small pan stays inside overscan and does not bump scene_gen.
    assert!(app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)));
    draw(&mut app, &mut term);
    assert_eq!(seen_gen.get(), gen1, "overscan hit must not bump scene_gen");

    // Miss #2: zoom out forces a second requery, still reusing both allocations.
    assert!(app.handle_key(KeyEvent::new(KeyCode::Char('-'), KeyModifiers::NONE)));
    draw(&mut app, &mut term);
    let gen2 = seen_gen.get();
    assert_ne!(gen2, gen1, "zoom-out miss must bump scene_gen");
    assert_eq!(app.left.scene.items.capacity(), items_cap);
    assert_eq!(app.left.scene.items.as_ptr(), items_ptr);
    assert_eq!(app.left.scene.layers.capacity(), layers_cap);
    assert_eq!(app.left.scene.layers.as_ptr(), layers_ptr);
}

// ---------------------------------------------------------------- PDK presets

/// Drawing (20), pin (16) and label (5) pairs of a routing layer.
const fn drawn(l: i16) -> [(i16, i16); 3] {
    [(l, 20), (l, 16), (l, 5)]
}

/// Every pair of each preset layer resolves to that layer, by name too.
fn assert_pairs(pdk: &mut PdkStack, expected: &[(&str, &[(i16, i16)])]) {
    for &(name, pairs) in expected {
        let id = pdk.resolve_def(&name.to_ascii_uppercase());
        assert_eq!(name_of(pdk, id), name);
        for &(layer, dt) in pairs {
            assert_eq!(pdk.resolve_gds(layer, dt), id, "GDS {layer}/{dt} is {name}");
        }
    }
    assert_eq!(pdk.layers.len(), expected.len(), "no pair added a layer");
}

#[test]
fn sky130_preset_maps_gds_pairs_and_def_aliases() {
    let mut pdk = PdkStack::from_preset(PdkPreset::Sky130);
    assert_distinct_ids_and_z(&pdk.layers);
    assert_pairs(
        &mut pdk,
        &[
            ("prBoundary", &[(235, 4)]),
            ("nwell", &[(64, 20), (64, 16), (64, 5)]),
            // 65/16 is the diff pin; tap is 65/44 with its label 65/5.
            ("diff", &[(65, 20), (65, 16), (65, 6)]),
            ("poly", &drawn(66)),
            ("licon", &[(66, 44)]),
            ("li1", &drawn(67)),
            ("mcon", &[(67, 44)]),
            ("met1", &drawn(68)),
            ("via", &[(68, 44)]),
            ("met2", &drawn(69)),
            ("via2", &[(69, 44)]),
            ("met3", &drawn(70)),
            ("via3", &[(70, 44)]),
            ("met4", &drawn(71)),
            ("via4", &[(71, 44)]),
            ("met5", &drawn(72)),
            ("tap", &[(65, 44), (65, 5)]),
            ("nsdm", &[(93, 44)]),
            ("psdm", &[(94, 20)]),
            ("npc", &[(95, 20)]),
            // Appended: pwell's pin and label (sky130hd draws no pwell), the
            // hvtp implant, then markers and text with no material.
            ("pwell", &[(122, 16), (64, 59)]),
            ("hvtp", &[(78, 44)]),
            ("areaid", &[(81, 4)]),
            ("text", &[(83, 44)]),
            ("outline", &[(236, 0)]),
            ("poly_short", &[(66, 15)]),
        ],
    );
    // OpenROAD sky130hd via names route on the cut layers.
    for (via, layer) in [
        ("L1M1_PR", "mcon"),
        ("M1M2_PR", "via"),
        ("M2M3_PR", "via2"),
        ("M3M4_PR", "via3"),
        ("M4M5_PR", "via4"),
    ] {
        for variant in ["", "_R", "_M", "_MR", "_C"] {
            let name = format!("{via}{variant}");
            assert_eq!(
                name_of(&pdk, pdk.clone().resolve_def(&name)),
                layer,
                "{name}"
            );
        }
    }
    assert_eq!(pdk.layers.len(), 26);
    for alias in ["met1", "M1", "metal1", "MET1", "Metal1"] {
        assert_eq!(
            name_of(&pdk, pdk.clone().resolve_def(alias)),
            "met1",
            "{alias}"
        );
    }
    for alias in ["via", "via1", "VIA1"] {
        assert_eq!(
            name_of(&pdk, pdk.clone().resolve_def(alias)),
            "via",
            "{alias}"
        );
    }
    assert_eq!(name_of(&pdk, pdk.clone().resolve_def("M5")), "met5");
    assert_eq!(name_of(&pdk, pdk.clone().resolve_def("mcon")), "mcon");
    assert_eq!(pdk.layers[0].id, LayerId::PHYS_BASE);
}

#[test]
fn sg13g2_and_generic_presets_parse_and_resolve() {
    let mut sg = PdkStack::from_preset(PdkPreset::Sg13g2);
    assert_distinct_ids_and_z(&sg.layers);
    assert_pairs(
        &mut sg,
        &[
            ("prBoundary", &[(189, 0), (189, 4)]),
            ("Activ", &[(1, 0)]),
            ("GatPoly", &[(5, 0)]),
            ("Cont", &[(6, 0)]),
            ("Metal1", &[(8, 0)]),
            ("Via1", &[(19, 0)]),
            ("Metal2", &[(10, 0)]),
            ("Via2", &[(29, 0)]),
            ("Metal3", &[(30, 0)]),
            ("Via3", &[(49, 0)]),
            ("Metal4", &[(50, 0)]),
            ("Metal5", &[(67, 0)]),
            ("TopMetal1", &[(126, 0)]),
            ("TopMetal2", &[(134, 0)]),
            ("NWell", &[(31, 0), (31, 2)]),
            ("nSD", &[(7, 0)]),
            ("pSD", &[(14, 0)]),
            ("Via4", &[(66, 0)]),
            ("TopVia1", &[(125, 0)]),
            ("TopVia2", &[(133, 0)]),
        ],
    );
    assert_eq!(sg.layers.len(), 20);
    assert_eq!(name_of(&sg, sg.clone().resolve_def("M1")), "Metal1");
    // nSD.block (7/21) blocks the implant, and the table has no pin for the
    // others: each stays a layer of its own.
    for (layer, dt) in [(7, 21), (14, 2), (66, 2), (125, 2), (133, 2)] {
        let id = sg.resolve_gds(layer, dt);
        assert_eq!(name_of(&sg, id), format!("L{layer}/{dt}"));
    }
    assert_eq!(sg.layers.len(), 25);

    let mut generic = PdkStack::from_preset(PdkPreset::Generic);
    for name in [
        "nwell", "active", "poly", "contact", "metal1", "metal2", "metal3", "metal4", "metal5",
        "via1", "via2", "via3", "via4",
    ] {
        let before = generic.layers.len();
        let id = generic.resolve_def(name);
        assert_eq!(generic.layers.len(), before, "{name} is a preset layer");
        assert_eq!(name_of(&generic, id), name);
    }
    assert_eq!(
        name_of(&generic, generic.clone().resolve_def("M3")),
        "metal3"
    );
    assert_distinct_ids_and_z(&generic.layers);
}

// ------------------------------------------------------------- user layer maps

fn temp_file(name: &str, text: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("sililand_{}_{name}", std::process::id()));
    std::fs::write(&path, text).unwrap();
    path
}

/// `m1` sits just below `i32::MAX`, so the next layer's `z + 10` saturates;
/// both layers share one colour, which stays as written.
const USER_MAP: &str = r#"
[[layers]]
name = "m1"
gds = [[8, 0], [8, 2]]
z = 2147483640
color = [1, 2, 3]
aliases = ["Metal1", "M1"]

[[layers]]
name = "cut"
gds = [19, 0]
z = 5
color = [1, 2, 3]
"#;

#[test]
fn layer_map_file_loads_and_each_file_draws_on_a_copy() {
    let stack = PdkStack::from_toml_file(&temp_file("map.toml", USER_MAP)).unwrap();
    assert_eq!(stack.preset, PdkPreset::Generic);
    let layers: Vec<_> = stack
        .layers
        .iter()
        .map(|l| {
            (
                l.name.as_str(),
                l.z_order,
                (l.color.r, l.color.g, l.color.b),
            )
        })
        .collect();
    assert_eq!(
        layers,
        [("m1", 2_147_483_640, (1, 2, 3)), ("cut", 5, (1, 2, 3))]
    );
    let mut probe = stack.clone();
    let m1 = probe.resolve_gds(8, 2);
    assert_eq!(name_of(&probe, m1), "m1");
    assert_eq!(probe.resolve_def("METAL1"), m1);
    let extra = probe.resolve_gds(500, 0);
    assert_eq!(
        probe.layers.last().map(|l| (l.id, l.z_order)),
        Some((extra, i32::MAX))
    );

    let def = temp_file(
        "map.def",
        "DESIGN d ;\nUNITS DISTANCE MICRONS 1000 ;\nNETS 1 ;\n\
         - n ( u a ) + ROUTED M1 ( 0 0 ) ( 1000 0 ) NEW odd ( 0 0 ) ( 0 1000 ) ;\n\
         END NETS\nEND DESIGN\n",
    );
    let gds = std::env::temp_dir().join(format!("sililand_{}_map.gds", std::process::id()));
    let mut top = GdsStruct::new("TOP");
    for (layer, datatype) in [(8, 2), (77, 0)] {
        let mut xy = GdsPoint::vec(&[(0, 0), (1000, 0), (1000, 1000), (0, 1000)]);
        xy.push(xy[0].clone());
        top.elems.push(GdsElement::GdsBoundary(GdsBoundary {
            layer,
            datatype,
            xy,
            ..Default::default()
        }));
    }
    let mut lib = GdsLibrary::new("map");
    lib.structs = vec![top];
    lib.save(&gds).unwrap();

    let names = |l: &PhysicalLayout| -> Vec<String> {
        l.layers.iter().map(|l| l.name.to_string()).collect()
    };
    // Every loader keeps its indexing, and each file's unknown layer takes the
    // first free id of its own copy.
    for (layout, indexed) in [
        (load_def_with_stack(&def, None, &stack).unwrap(), true),
        (
            load_def_unindexed_with_stack(&def, None, &stack).unwrap(),
            false,
        ),
    ] {
        assert_eq!(names(&layout), ["m1", "odd"]);
        assert_eq!(layout.layers[1].id, LayerId(LayerId::PHYS_BASE.0 + 2));
        let top = &layout.cells[layout.top_cell];
        assert_eq!(top.shape_tree.size() == top.shape_count(), indexed);
    }
    for (layout, indexed) in [
        (load_gds_with_stack(&gds, None, &stack).unwrap(), true),
        (
            load_gds_unindexed_with_stack(&gds, Some("TOP"), &stack).unwrap(),
            false,
        ),
    ] {
        assert_eq!(names(&layout), ["m1", "L77/0"]);
        assert_eq!(layout.layers[1].id, LayerId(LayerId::PHYS_BASE.0 + 2));
        let top = &layout.cells[layout.top_cell];
        assert_eq!(top.shape_tree.size() == top.shape_count(), indexed);
    }
    assert!(load_gds_with_stack(&gds, Some("NOPE"), &stack).is_err());
    assert_eq!(stack.layers.len(), 2);
}

#[test]
fn layer_map_rejects_shared_pairs_and_names_and_empty_layers() {
    let layer = |name: &str, gds: &str, extra: &str| {
        format!("[[layers]]\nname = \"{name}\"\ngds = {gds}\nz = 0\ncolor = [0, 0, 0]\n{extra}\n")
    };
    let cases = [
        (
            "pair.toml",
            layer("a", "[1, 0]", "") + &layer("b", "[[2, 0], [1, 0]]", ""),
            &["GDS 1/0", "`a`", "`b`"][..],
        ),
        (
            "alias.toml",
            layer("a", "[1, 0]", "aliases = [\"X\"]") + &layer("x", "[2, 0]", ""),
            &["`x`", "`a`"],
        ),
        ("nogds.toml", layer("a", "[]", ""), &["`a`", "no GDS pair"]),
        ("nolayers.toml", "layers = []\n".to_string(), &["no layers"]),
    ];
    for (name, text, want) in cases {
        let path = temp_file(name, &text);
        let err = format!("{:#}", PdkStack::from_toml_file(&path).unwrap_err());
        assert!(err.contains(&path.display().to_string()), "{err}");
        for w in want {
            assert!(err.contains(w), "{name}: {err}");
        }
    }
    // A name repeated on its own layer is a synonym, not a conflict.
    let text = layer("m1", "[[1, 0], [1, 0]]", "aliases = [\"M1\", \"m1\"]");
    assert_eq!(
        PdkStack::from_toml(&text, PdkPreset::Sky130)
            .unwrap()
            .layers
            .len(),
        1
    );
}

#[test]
fn unknown_layers_register_once_with_deterministic_name_and_colour() {
    let mut a = PdkStack::from_preset(PdkPreset::Sky130);
    let preset_len = a.layers.len();
    let max_z = a.layers.iter().map(|l| l.z_order).max().unwrap();

    let g = a.resolve_gds(999, 7);
    let d = a.resolve_def("weird_cut");
    assert_eq!(a.resolve_gds(999, 7), g);
    assert_eq!(a.resolve_def("WEIRD_CUT"), d);
    assert_eq!(a.layers.len(), preset_len + 2);
    assert_eq!(name_of(&a, g), "L999/7");
    assert_eq!(name_of(&a, d), "weird_cut");
    assert_eq!(g, LayerId(LayerId::PHYS_BASE.0 + preset_len as u32));
    let layer = |p: &PdkStack, id| p.layers.iter().find(|l| l.id == id).unwrap().clone();
    assert!(layer(&a, g).z_order > max_z && layer(&a, d).z_order > layer(&a, g).z_order);

    // A second file resolving the same unknown layer gets the same name and colour.
    let mut b = PdkStack::from_preset(PdkPreset::Sky130);
    let g2 = b.resolve_gds(999, 7);
    assert_eq!(layer(&b, g2).name, layer(&a, g).name);
    assert_eq!(layer(&b, g2).color, layer(&a, g).color);
    assert_ne!(layer(&a, g).color, layer(&a, d).color);

    // Only layers the file uses reach the panel, in z order.
    let met2 = a.resolve_gds(69, 20);
    let nwell = a.resolve_gds(64, 20);
    let used: HashSet<LayerId> = [g, met2, nwell].into_iter().collect();
    let names: Vec<_> = a.used_layers(&used).into_iter().map(|l| l.name).collect();
    assert_eq!(names, ["nwell", "met2", "L999/7"]);
}

fn name_of(pdk: &PdkStack, id: LayerId) -> String {
    pdk.layers
        .iter()
        .find(|l| l.id == id)
        .map(|l| l.name.to_string())
        .unwrap()
}

fn assert_distinct_ids_and_z(layers: &[Layer]) {
    let ids: HashSet<_> = layers.iter().map(|l| l.id).collect();
    let zs: HashSet<_> = layers.iter().map(|l| l.z_order).collect();
    let colors: HashSet<_> = layers
        .iter()
        .map(|l| (l.color.r, l.color.g, l.color.b))
        .collect();
    assert_eq!(ids.len(), layers.len());
    assert_eq!(zs.len(), layers.len());
    assert_eq!(colors.len(), layers.len());
    for (i, l) in layers.iter().enumerate() {
        assert_eq!(l.id, LayerId(LayerId::PHYS_BASE.0 + i as u32));
    }
}

// ------------------------------------------------------- hierarchical queries

const MET1: LayerId = LayerId(LayerId::PHYS_BASE.0);
const VIA: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);
const BOUNDARY: LayerId = LayerId(LayerId::PHYS_BASE.0 + 2);

fn layers() -> Vec<Layer> {
    [
        ("met1", MET1, 20),
        ("via", VIA, 30),
        ("boundary", BOUNDARY, 0),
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

fn label(layer: LayerId, x: f64, y: f64, text: &str) -> PhysShape {
    PhysShape {
        layer,
        ref_id: None,
        geom: PhysGeom::label(Point::new(x, y), text, Anchor::Left),
    }
}

/// `AREF`/`SREF` of `cells[cell_idx]` with its parent-frame bounding box.
#[allow(clippy::too_many_arguments)]
fn aref(
    cells: &[PhysCellDef],
    cell_idx: usize,
    origin: Point,
    angle_deg: f64,
    cols: u32,
    rows: u32,
    col_step: Point,
    row_step: Point,
) -> CellRef {
    let base = Affine2d::from_gds(origin, angle_deg, false, 1.0);
    let corner = |c: u32, r: u32| {
        let o = Point::new(
            origin.x + f64::from(c) * col_step.x + f64::from(r) * row_step.x,
            origin.y + f64::from(c) * col_step.y + f64::from(r) * row_step.y,
        );
        Affine2d {
            tx: o.x,
            ty: o.y,
            ..base
        }
        .apply_aabb(cells[cell_idx].local_bbox)
    };
    let parent_bbox = [(0, 0), (cols - 1, 0), (0, rows - 1), (cols - 1, rows - 1)]
        .map(|(c, r)| corner(c, r))
        .into_iter()
        .reduce(Aabb::union)
        .unwrap();
    CellRef {
        cell_idx,
        comp_id: None,
        origin,
        angle_deg,
        reflect_x: false,
        mag: 1.0,
        array: ((cols, rows) != (1, 1)).then(|| {
            Box::new(ArrayGrid {
                cols,
                rows,
                col_step,
                row_step,
            })
        }),
        parent_bbox,
    }
}

fn sref(cells: &[PhysCellDef], cell_idx: usize, x: f64, y: f64) -> CellRef {
    aref(
        cells,
        cell_idx,
        Point::new(x, y),
        0.0,
        1,
        1,
        Point::new(0.0, 0.0),
        Point::new(0.0, 0.0),
    )
}

fn layout(cells: Vec<PhysCellDef>) -> PhysicalLayout {
    let top_cell = cells.len() - 1;
    PhysicalLayout {
        title: "test".into(),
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

/// World viewport for a chip-space window (`+Y` up).
fn chip_view(x0: f64, y0: f64, x1: f64, y1: f64) -> Aabb {
    chip_aabb_to_world(Aabb::new(x0, y0, x1, y1))
}

fn rects_on(scene: &Scene, layer: LayerId) -> Vec<Aabb> {
    scene
        .items
        .iter()
        .filter(|i| i.layer == layer)
        .map(|i| i.bounds())
        .collect()
}

/// 100 x 100 array of a 10 um unit holding one 8 x 8 um met1 square.
fn big_array() -> PhysicalLayout {
    let mut cells = vec![PhysCellDef::new(
        "unit",
        vec![rect(MET1, 1.0, 1.0, 9.0, 9.0)],
        vec![],
    )];
    let r = aref(
        &cells,
        0,
        Point::new(0.0, 0.0),
        0.0,
        100,
        100,
        Point::new(10.0, 0.0),
        Point::new(0.0, 10.0),
    );
    cells.push(PhysCellDef::new("top", vec![], vec![r]));
    layout(cells)
}

#[test]
fn aref_query_visits_only_instances_under_the_viewport() {
    let chip = big_array();
    // Columns 2..=4 (x 21..49) and rows 7..=8 (y 71..89) touch x 25..45, y 70..85.
    let scene = chip.query_viewport(chip_view(25.0, 70.0, 45.0, 85.0), 1.0, None, None);
    let mut got = rects_on(&scene, MET1);
    got.sort_by(|a, b| (a.min_x, a.min_y).partial_cmp(&(b.min_x, b.min_y)).unwrap());
    let mut want = Vec::new();
    for c in 2..=4 {
        for r in 7..=8 {
            let (x, y) = (f64::from(c) * 10.0, f64::from(r) * 10.0);
            want.push(chip_aabb_to_world(Aabb::new(
                x + 1.0,
                y + 1.0,
                x + 9.0,
                y + 9.0,
            )));
        }
    }
    want.sort_by(|a, b| (a.min_x, a.min_y).partial_cmp(&(b.min_x, b.min_y)).unwrap());
    assert_eq!(got, want);
    assert_eq!(scene.items.len(), 6);
    assert!(scene.isotropic_svg);
    assert_eq!(scene.bounds, chip.bounds);
    assert_eq!(scene.layers, chip.layers);

    // Windows overhanging the array's low corner and its far side clamp.
    let low = chip.query_viewport(chip_view(-500.0, -500.0, 15.0, 5.0), 1.0, None, None);
    assert_eq!(low.items.len(), 2);
    let high = chip.query_viewport(chip_view(995.0, 985.0, 5000.0, 5000.0), 1.0, None, None);
    assert_eq!(high.items.len(), 2);
    let outside = chip.query_viewport(chip_view(2000.0, 0.0, 3000.0, 50.0), 1.0, None, None);
    assert!(outside.items.is_empty());
}

#[test]
fn tiny_array_instances_collapse_to_one_box_and_hidden_layers_drop() {
    let chip = big_array();
    // Whole 1000 um array at 0.05 cells/um: each 10 um unit is 0.5 cells wide.
    let scene = chip.query_viewport(chip.bounds, 0.05, None, None);
    assert_eq!(scene.items.len(), 1);
    let item = &scene.items[0];
    assert_eq!(
        item.layer, BOUNDARY,
        "lowest visible layer outlines collapsed cells"
    );
    assert_eq!(item.bounds(), chip_view(1.0, 1.0, 999.0, 999.0));
    assert!(matches!(item.primitive, Primitive::Rect { fill: None, .. }));

    let mut hidden = big_array();
    hidden
        .layers
        .iter_mut()
        .find(|l| l.id == MET1)
        .unwrap()
        .visible = false;
    let scene = hidden.query_viewport(chip_view(0.0, 0.0, 30.0, 30.0), 1.0, None, None);
    assert!(scene.items.is_empty());
}

#[test]
fn rotated_sref_and_placement_refs_resolve_without_touching_cells() {
    let mut net_shape = rect(MET1, 0.0, 3.0, 4.0, 4.0);
    net_shape.ref_id = Some(PhysRef::Net(5));
    let mut cells = vec![PhysCellDef::new(
        "leaf",
        vec![rect(MET1, 0.0, 0.0, 4.0, 2.0), net_shape],
        vec![],
    )];
    let mut a = aref(
        &cells,
        0,
        Point::new(10.0, 0.0),
        90.0,
        1,
        1,
        Point::new(0.0, 0.0),
        Point::new(0.0, 0.0),
    );
    a.comp_id = Some(7);
    let mut b = sref(&cells, 0, 30.0, 0.0);
    b.comp_id = Some(8);
    cells.push(PhysCellDef::new("top", vec![], vec![a, b]));
    let chip = layout(cells);
    let before = chip.cells.clone();

    let scene = chip.query_viewport(chip.bounds, 4.0, None, None);
    // 90 deg CCW maps (0,0)-(4,2) to x -2..0, y 0..4, then shifts by (10, 0).
    let rotated = scene
        .items
        .iter()
        .find(|i| i.design_ref == Some(DesignRef::PhysicalCell(7)))
        .unwrap();
    assert_eq!(rotated.bounds(), chip_view(8.0, 0.0, 10.0, 4.0));
    let count = |scene: &Scene, r: DesignRef| {
        scene
            .items
            .iter()
            .filter(|i| i.design_ref == Some(r))
            .count()
    };
    assert_eq!(scene.items.len(), 4);
    assert_eq!(count(&scene, DesignRef::PhysicalCell(7)), 1);
    assert_eq!(count(&scene, DesignRef::PhysicalCell(8)), 1);
    assert_eq!(count(&scene, DesignRef::PhysicalNet(5)), 2, "own ref wins");

    let mut xprobe = CrossProbeMap::default();
    xprobe.insert_phys(
        PhysRef::Component(8),
        DesignRef::Instance(ModuleId(0), InstanceId(3)),
    );
    let scene = chip.query_viewport(chip.bounds, 4.0, None, Some(&xprobe));
    assert_eq!(count(&scene, DesignRef::PhysicalCell(7)), 1);
    assert_eq!(
        count(&scene, DesignRef::Instance(ModuleId(0), InstanceId(3))),
        1
    );
    assert_eq!(count(&scene, DesignRef::PhysicalNet(5)), 2);
    for (a, b) in before.iter().zip(&chip.cells) {
        assert_eq!(
            a.shapes().collect::<Vec<_>>(),
            b.shapes().collect::<Vec<_>>()
        );
        assert_eq!(
            a.decoded_refs(&before).collect::<Vec<_>>(),
            b.decoded_refs(&chip.cells).collect::<Vec<_>>()
        );
    }
}

#[test]
fn max_depth_collapses_deeper_instances_to_boxes() {
    let mut cells = vec![PhysCellDef::new(
        "leaf",
        vec![rect(MET1, 0.0, 0.0, 10.0, 10.0)],
        vec![],
    )];
    let leaf_refs = vec![sref(&cells, 0, 0.0, 0.0), sref(&cells, 0, 20.0, 0.0)];
    cells.push(PhysCellDef::new(
        "mid",
        vec![rect(VIA, 0.0, 15.0, 30.0, 16.0)],
        leaf_refs,
    ));
    let mids = vec![sref(&cells, 1, 0.0, 0.0), sref(&cells, 1, 50.0, 0.0)];
    cells.push(PhysCellDef::new("top", vec![], mids));
    let chip = layout(cells);
    let view = chip.bounds;

    let d0 = chip.query_viewport(view, 2.0, Some(0), None);
    assert_eq!(rects_on(&d0, BOUNDARY).len(), 2);
    assert_eq!(d0.items.len(), 2);

    let d1 = chip.query_viewport(view, 2.0, Some(1), None);
    assert_eq!(rects_on(&d1, VIA).len(), 2, "mid shapes drawn");
    assert_eq!(rects_on(&d1, BOUNDARY).len(), 4, "leaf instances boxed");
    assert!(rects_on(&d1, MET1).is_empty());

    let all = chip.query_viewport(view, 2.0, None, None);
    assert_eq!(rects_on(&all, MET1).len(), 4);
    assert!(rects_on(&all, BOUNDARY).is_empty());

    let overview = chip.overview_scene();
    assert_eq!(overview.bounds, chip.bounds);
    assert!(overview.isotropic_svg);
    assert_eq!(rects_on(&overview, VIA).len(), 2);
    assert_eq!(rects_on(&overview, BOUNDARY).len(), 4);
}

#[test]
fn shape_lod_keeps_long_thin_wires_and_labels_but_drops_specks() {
    let cells = vec![PhysCellDef::new(
        "top",
        vec![
            rect(MET1, 0.0, 0.0, 100.0, 0.1),
            rect(MET1, 0.0, 10.0, 0.1, 110.0),
            rect(VIA, 50.0, 50.0, 50.1, 50.1),
            label(MET1, 20.0, 20.0, "VDD"),
        ],
        vec![],
    )];
    let chip = layout(cells);
    let scene = chip.query_viewport(chip.bounds, 1.0, None, None);
    assert_eq!(rects_on(&scene, MET1).len(), 3, "two wires and the label");
    assert!(
        rects_on(&scene, VIA).is_empty(),
        "0.1 um speck at 1 cell/um"
    );
    assert!(
        scene
            .items
            .iter()
            .any(|i| matches!(&i.primitive, Primitive::Label { text, .. } if text == "VDD"))
    );

    let close = chip.query_viewport(chip_view(45.0, 45.0, 55.0, 55.0), 10.0, None, None);
    assert_eq!(
        rects_on(&close, VIA).len(),
        1,
        "speck visible once zoomed in"
    );
}

#[test]
fn export_scene_keeps_tiny_vias_and_filters_layers_by_name() {
    let mut cells = vec![PhysCellDef::new(
        "unit",
        vec![
            rect(MET1, 0.0, 0.0, 10.0, 1.0),
            rect(VIA, 4.0, 0.4, 4.1, 0.5),
        ],
        vec![],
    )];
    let r = aref(
        &cells,
        0,
        Point::new(0.0, 0.0),
        0.0,
        50,
        50,
        Point::new(12.0, 0.0),
        Point::new(0.0, 12.0),
    );
    cells.push(PhysCellDef::new("top", vec![], vec![r]));
    let chip = layout(cells);

    let all = chip.export_scene(None).unwrap();
    assert!(all.isotropic_svg);
    assert_eq!(all.bounds, chip.bounds);
    assert_eq!(rects_on(&all, VIA).len(), 2500);
    assert_eq!(rects_on(&all, MET1).len(), 2500);
    assert!(
        rects_on(&all, BOUNDARY).is_empty(),
        "no LOD boxes in export"
    );

    let vias = chip.export_scene(Some(&["VIA".to_string()])).unwrap();
    assert_eq!(vias.items.len(), 2500);
    assert!(vias.items.iter().all(|i| i.layer == VIA));
    let visible: Vec<_> = vias
        .layers
        .iter()
        .filter(|l| l.visible)
        .map(|l| l.name.as_str())
        .collect();
    assert_eq!(visible, ["via"]);

    let err = chip
        .export_scene(Some(&["met1".to_string(), "met9".to_string()]))
        .unwrap_err()
        .to_string();
    assert!(err.contains("met9"), "{err}");
    assert!(err.starts_with("unknown layer(s): met9;"), "{err}");
    for name in ["met1", "via", "boundary"] {
        assert!(err.contains(name), "{err}");
    }
}

#[test]
fn bounds_of_finds_off_screen_components_and_nets() {
    let cells = vec![PhysCellDef::new(
        "top",
        vec![rect(MET1, 0.0, 0.0, 10.0, 10.0)],
        vec![],
    )];
    let mut chip = layout(cells);
    let far = Aabb::new(5000.0, -6000.0, 5100.0, -5900.0);
    let wire = Aabb::new(-300.0, -20.0, 800.0, -18.0);
    chip.components.push(PhysComponentMeta {
        id: 1,
        inst_name: "u_alu".into(),
        macro_name: "alu".into(),
        bbox: far,
        origin_um: Point::new(5000.0, 5900.0),
        orient: "N".into(),
        has_lef_size: true,
    });
    chip.nets.push(PhysNetMeta {
        id: 4,
        net_name: "alu_result".into(),
        bbox: Some(wire),
        pins: Vec::new(),
    });
    chip.nets.push(PhysNetMeta {
        id: 9,
        net_name: "unrouted".into(),
        bbox: None,
        pins: Vec::new(),
    });

    assert_eq!(chip.bounds_of(DesignRef::PhysicalCell(1), None), Some(far));
    assert_eq!(chip.bounds_of(DesignRef::PhysicalNet(4), None), Some(wire));
    assert_eq!(chip.bounds_of(DesignRef::PhysicalNet(9), None), None);
    assert_eq!(chip.bounds_of(DesignRef::PhysicalCell(2), None), None);

    let rtl = DesignRef::Instance(ModuleId(0), InstanceId(2));
    assert_eq!(chip.bounds_of(rtl, None), None);
    let mut xprobe = CrossProbeMap::default();
    xprobe.insert_phys(PhysRef::Component(1), rtl);
    xprobe.insert_phys(PhysRef::Net(4), rtl);
    assert_eq!(chip.bounds_of(rtl, Some(&xprobe)), Some(far.union(wire)));
}

#[test]
fn component_and_net_lookup_by_dense_and_sparse_ids() {
    let comp = |id: u32| PhysComponentMeta {
        id,
        inst_name: format!("u{id}").into(),
        macro_name: "inv".into(),
        bbox: Aabb::new(0.0, 0.0, 1.0, 1.0),
        origin_um: Point::new(0.0, 0.0),
        orient: "N".into(),
        has_lef_size: false,
    };
    let net = |id: u32| PhysNetMeta {
        id,
        net_name: format!("n{id}").into(),
        bbox: None,
        pins: Vec::new(),
    };
    let mut chip = layout(vec![PhysCellDef::new("top", vec![], vec![])]);

    // Dense: id == index, as the DEF and GDS loaders number them.
    chip.components = (0..3).map(comp).collect();
    chip.nets = (0..3).map(net).collect();
    for id in 0..3 {
        assert_eq!(chip.component(id).unwrap().id, id);
        assert_eq!(chip.net(id).unwrap().id, id);
    }
    assert!(chip.component(3).is_none() && chip.net(3).is_none());

    // Sparse: ids out of step with their index are still found.
    chip.components = vec![comp(7), comp(1)];
    chip.nets = vec![net(4), net(9)];
    assert_eq!(chip.component(7).unwrap().inst_name, "u7");
    assert_eq!(chip.component(1).unwrap().inst_name, "u1");
    assert_eq!(chip.net(4).unwrap().net_name, "n4");
    assert_eq!(chip.net(9).unwrap().net_name, "n9");
    for id in [0, 2, 5] {
        assert!(
            chip.component(id).is_none() && chip.net(id).is_none(),
            "{id}"
        );
    }
}

// ------------------------------------------- 100k+ polygon GDSII performance

/// Minimal GDSII -> `PhysicalLayout` conversion for this test's file
/// (boundaries and arrays, children defined before parents).
fn layout_from_gds(lib: &GdsLibrary) -> PhysicalLayout {
    let um = lib.units.db_unit() * 1e6;
    let pt = |p: &GdsPoint| Point::new(f64::from(p.x) * um, f64::from(p.y) * um);
    let mut pdk = PdkStack::from_preset(PdkPreset::Sky130);
    let mut used = HashSet::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    let mut cells: Vec<PhysCellDef> = Vec::new();
    for s in &lib.structs {
        let mut shapes = Vec::new();
        let mut refs = Vec::new();
        for e in &s.elems {
            match e {
                GdsElement::GdsBoundary(b) => {
                    let layer = pdk.resolve_gds(b.layer, b.datatype);
                    used.insert(layer);
                    let pts: Vec<Point> = b.xy[..b.xy.len() - 1].iter().map(pt).collect();
                    let poly = PhysGeom::polygon(pts);
                    let bbox = poly.bbox();
                    let geom = if b.xy.len() == 5 {
                        PhysGeom::Rect(bbox)
                    } else {
                        poly
                    };
                    shapes.push(PhysShape {
                        layer,
                        ref_id: None,
                        geom,
                    });
                }
                GdsElement::GdsArrayRef(a) => {
                    let (cols, rows) = (a.cols as u32, a.rows as u32);
                    let o = pt(&a.xy[0]);
                    let step = |p: &GdsPoint, n: u32| {
                        let p = pt(p);
                        Point::new((p.x - o.x) / f64::from(n), (p.y - o.y) / f64::from(n))
                    };
                    refs.push(aref(
                        &cells,
                        index[a.name.as_str()],
                        o,
                        0.0,
                        cols,
                        rows,
                        step(&a.xy[1], cols),
                        step(&a.xy[2], rows),
                    ));
                }
                _ => unreachable!("test file holds boundaries and arrays only"),
            }
        }
        index.insert(&s.name, cells.len());
        cells.push(PhysCellDef::new(s.name.as_str(), shapes, refs));
    }
    let top_cell = cells.len() - 1;
    PhysicalLayout {
        title: "perf".into(),
        top_cell,
        bounds: chip_aabb_to_world(cells[top_cell].local_bbox),
        layers: pdk.used_layers(&used),
        cells,
        components: Vec::new(),
        nets: Vec::new(),
        divider_char: '/',
        bus_bit_chars: ('[', ']'),
        die_map: None,
        synthetic_components: false,
    }
}

fn flat_polygons(chip: &PhysicalLayout, idx: usize) -> usize {
    let cell = &chip.cells[idx];
    cell.shape_count()
        + cell
            .decoded_refs(&chip.cells)
            .map(|r| (r.cols() * r.rows()) as usize * flat_polygons(chip, r.cell_idx))
            .sum::<usize>()
}

/// Peak resident set size of this process (`VmHWM`), Linux only.
fn vm_hwm_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0)
}

/// Query + HalfBlock render of one 120 x 40 frame; returns milliseconds and item count.
fn frame(
    chip: &PhysicalLayout,
    surface: &mut HalfBlockSurface,
    camera: &Camera,
    area: Rect,
) -> (f64, usize) {
    let start = Instant::now();
    let view = camera.viewport_aabb(f64::from(area.width), f64::from(area.height));
    let scene = chip.query_viewport(view, camera.zoom, None, None);
    let mut buf = Buffer::empty(area);
    surface.render(
        &scene,
        camera,
        None,
        area,
        &mut buf,
        FrameContext::default(),
    );
    (start.elapsed().as_secs_f64() * 1e3, scene.items.len())
}

/// Writes, loads and browses one file; returns (worst frame ms, overview ms).
fn browse(name: &str, write_gds: fn(&std::path::Path)) -> (f64, f64) {
    let path = std::env::temp_dir().join(format!("sililand_{name}_{}.gds", std::process::id()));
    write_gds(&path);
    let file_kb = std::fs::metadata(&path).unwrap().len() / 1024;
    let load_start = Instant::now();
    let lib = GdsLibrary::load(&path).unwrap();
    let chip = layout_from_gds(&lib);
    drop(lib);
    let load_ms = load_start.elapsed().as_secs_f64() * 1e3;
    std::fs::remove_file(&path).unwrap();

    let polygons = flat_polygons(&chip, chip.top_cell);
    assert_eq!(polygons, 104_000);
    let names: Vec<_> = chip.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["poly", "met1", "via", "met2"]);

    let area = Rect::new(0, 0, 120, 40);
    let (w, h) = (f64::from(area.width), f64::from(area.height));

    let start = Instant::now();
    let overview = chip.overview_scene();
    let overview_ms = start.elapsed().as_secs_f64() * 1e3;
    assert!(!overview.items.is_empty());

    // Fit, then zoom in 1.5x per step to ~2 cells/um around a dense spot,
    // then pan across tiles at that zoom.
    let mut surface = HalfBlockSurface::default();
    let mut camera = Camera::default();
    camera.fit_to(chip.bounds, w, h);
    let mut frames = vec![frame(&chip, &mut surface, &camera, area)];
    let target = chip_aabb_to_world(Aabb::from_point(Point::new(1105.0, 1105.0))).center();
    while camera.zoom < 2.0 {
        let (sx, sy) = camera.world_to_screen(target);
        camera.zoom_at(1.5, sx, sy);
        let (cx, cy) = camera.world_to_screen(target);
        camera.pan((cx - w * 0.5) / camera.zoom, (cy - h * 0.5) / camera.zoom);
        frames.push(frame(&chip, &mut surface, &camera, area));
    }
    for _ in 0..10 {
        camera.pan(37.0, 0.0);
        frames.push(frame(&chip, &mut surface, &camera, area));
    }
    let worst = frames.iter().map(|f| f.0).fold(0.0, f64::max);
    let busiest = frames.iter().map(|f| f.1).max().unwrap();
    println!(
        "{name}: {polygons} polygons, {file_kb} KiB file, load {load_ms:.1} ms, overview {overview_ms:.2} ms ({} items), {} frames 120x40 HalfBlock: worst {worst:.2} ms, busiest {busiest} items, VmHWM so far {}",
        overview.items.len(),
        frames.len(),
        vm_hwm_mb().map_or("n/a".to_string(), |mb| format!("{mb:.1} MB")),
    );
    for (i, (ms, items)) in frames.iter().enumerate() {
        println!("  frame {i:2}: {ms:6.2} ms, {items} items");
    }
    (worst, overview_ms)
}

#[test]
fn gds_100k_polygons_query_and_render_fast_with_bounded_memory() {
    let results = [
        browse("array", write_array_gds),
        browse("flat", write_flat_gds),
    ];
    let worst = results.iter().map(|r| r.0).fold(0.0, f64::max);
    let overview = results.iter().map(|r| r.1).fold(0.0, f64::max);
    let hwm = vm_hwm_mb();
    println!(
        "phys_hier_perf: worst frame {worst:.2} ms, worst overview {overview:.2} ms, peak VmHWM {}",
        hwm.map_or("n/a".to_string(), |mb| format!("{mb:.1} MB"))
    );

    #[cfg(not(debug_assertions))]
    {
        assert!(worst < 33.0, "worst frame {worst:.2} ms");
        assert!(overview < 33.0, "overview {overview:.2} ms");
        if let Some(mb) = hwm {
            assert!(mb < 250.0, "VmHWM {mb:.1} MB");
        }
    }
}
