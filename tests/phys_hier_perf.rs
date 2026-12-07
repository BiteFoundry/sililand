//! PDK presets, hierarchical viewport/LOD/export queries and a 100k+ polygon
//! GDSII performance and peak-memory check.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gds21::{GdsArrayRef, GdsBoundary, GdsElement, GdsLibrary, GdsPoint, GdsStruct};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::ir::{DesignRef, InstanceId};
use sililand::phys::{
    Affine2d, CellRef, CrossProbeMap, PdkPreset, PdkStack, PhysCellDef, PhysComponentMeta,
    PhysGeom, PhysNetMeta, PhysRef, PhysShape, PhysicalLayout, chip_aabb_to_world,
};
use sililand::render::{HalfBlockSurface, RenderSurface};
use sililand::scene::{Aabb, Anchor, Camera, Layer, LayerId, Point, Primitive, Rgba, Scene};

// ---------------------------------------------------------------- PDK presets

#[test]
fn sky130_preset_maps_gds_pairs_and_def_aliases() {
    let mut pdk = PdkStack::from_preset(PdkPreset::Sky130);
    let expected = [
        ("prBoundary", 235, 4),
        ("nwell", 64, 20),
        ("diff", 65, 20),
        ("poly", 66, 20),
        ("licon", 66, 44),
        ("li1", 67, 20),
        ("mcon", 67, 44),
        ("met1", 68, 20),
        ("via", 68, 44),
        ("met2", 69, 20),
        ("via2", 69, 44),
        ("met3", 70, 20),
        ("via3", 70, 44),
        ("met4", 71, 20),
        ("via4", 71, 44),
        ("met5", 72, 20),
    ];
    assert_eq!(pdk.layers.len(), expected.len());
    for (name, layer, dt) in expected {
        let id = pdk.resolve_gds(layer, dt);
        assert_eq!(name_of(&pdk, id), name, "GDS {layer}/{dt}");
        assert_eq!(pdk.resolve_def(name), id);
    }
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
    assert_distinct_ids_and_z(&pdk.layers);
    assert_eq!(pdk.layers[0].id, LayerId::PHYS_BASE);
}

#[test]
fn sg13g2_and_generic_presets_parse_and_resolve() {
    let mut sg = PdkStack::from_preset(PdkPreset::Sg13g2);
    for (name, layer, dt) in [
        ("prBoundary", 189, 0),
        ("Activ", 1, 0),
        ("GatPoly", 5, 0),
        ("Cont", 6, 0),
        ("Metal1", 8, 0),
        ("Via1", 19, 0),
        ("Metal2", 10, 0),
        ("Via2", 29, 0),
        ("Metal3", 30, 0),
        ("Via3", 49, 0),
        ("Metal4", 50, 0),
        ("Metal5", 67, 0),
        ("TopMetal1", 126, 0),
        ("TopMetal2", 134, 0),
    ] {
        let id = sg.resolve_gds(layer, dt);
        assert_eq!(name_of(&sg, id), name);
        assert_eq!(sg.resolve_def(&name.to_ascii_uppercase()), id);
    }
    assert_eq!(sg.layers.len(), 14);
    assert_eq!(name_of(&sg, sg.clone().resolve_def("M1")), "Metal1");
    assert_distinct_ids_and_z(&sg.layers);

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
    let b = Aabb::new(x0, y0, x1, y1);
    PhysShape {
        layer,
        ref_id: None,
        geom: PhysGeom::Rect(b),
        bbox: b,
    }
}

fn label(layer: LayerId, x: f64, y: f64, text: &str) -> PhysShape {
    let pos = Point::new(x, y);
    PhysShape {
        layer,
        ref_id: None,
        geom: PhysGeom::Label {
            pos,
            text: text.into(),
            anchor: Anchor::Left,
        },
        bbox: Aabb::from_point(pos),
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
        inst_name: None,
        comp_id: None,
        origin,
        angle_deg,
        reflect_x: false,
        mag: 1.0,
        cols,
        rows,
        col_step,
        row_step,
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
    xprobe
        .phys_to_rtl
        .insert(PhysRef::Component(8), DesignRef::Instance(InstanceId(3)));
    let scene = chip.query_viewport(chip.bounds, 4.0, None, Some(&xprobe));
    assert_eq!(count(&scene, DesignRef::PhysicalCell(7)), 1);
    assert_eq!(count(&scene, DesignRef::Instance(InstanceId(3))), 1);
    assert_eq!(count(&scene, DesignRef::PhysicalNet(5)), 2);
    for (a, b) in before.iter().zip(&chip.cells) {
        assert_eq!(a.shapes, b.shapes);
        assert_eq!(a.refs, b.refs);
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
    });
    chip.nets.push(PhysNetMeta {
        id: 9,
        net_name: "unrouted".into(),
        bbox: None,
    });

    assert_eq!(chip.bounds_of(DesignRef::PhysicalCell(1), None), Some(far));
    assert_eq!(chip.bounds_of(DesignRef::PhysicalNet(4), None), Some(wire));
    assert_eq!(chip.bounds_of(DesignRef::PhysicalNet(9), None), None);
    assert_eq!(chip.bounds_of(DesignRef::PhysicalCell(2), None), None);

    let rtl = DesignRef::Instance(InstanceId(2));
    assert_eq!(chip.bounds_of(rtl, None), None);
    let mut xprobe = CrossProbeMap::default();
    xprobe
        .rtl_to_phys
        .insert(rtl, vec![PhysRef::Component(1), PhysRef::Net(4)]);
    assert_eq!(chip.bounds_of(rtl, Some(&xprobe)), Some(far.union(wire)));
}

// ------------------------------------------- 100k+ polygon GDSII performance

const TILE_UM: i32 = 100;
const PITCH_UM: i32 = 110;
const ARRAY: i16 = 20;
const NM: i32 = 1000;

fn boundary(layer: i16, datatype: i16, pts: &[(i32, i32)]) -> GdsElement {
    let mut xy = GdsPoint::vec(pts);
    xy.push(xy[0].clone());
    GdsElement::GdsBoundary(GdsBoundary {
        layer,
        datatype,
        xy,
        ..Default::default()
    })
}

fn box_nm(layer: i16, datatype: i16, x0: i32, y0: i32, x1: i32, y1: i32) -> GdsElement {
    boundary(layer, datatype, &[(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
}

/// 260 sky130 polygons of a 100 um tile at (dx, dy) nm: 20 met1 and 20 met2
/// wires, 200 vias and 20 L-shaped poly gates.
fn tile_elems(dx: i32, dy: i32) -> Vec<GdsElement> {
    let mut elems = Vec::with_capacity(260);
    let len = TILE_UM * NM;
    let track = |i: i32| 2_500 + i * 5_000;
    let at = |x0: i32, y0: i32, x1: i32, y1: i32| (x0 + dx, y0 + dy, x1 + dx, y1 + dy);
    for i in 0..20 {
        let (x0, y0, x1, y1) = at(0, track(i) - 200, len, track(i) + 200);
        elems.push(box_nm(68, 20, x0, y0, x1, y1));
        let (x0, y0, x1, y1) = at(track(i) - 200, 0, track(i) + 200, len);
        elems.push(box_nm(69, 20, x0, y0, x1, y1));
    }
    for i in 0..20 {
        for j in (i % 2..20).step_by(2) {
            let (x0, y0, x1, y1) = at(
                track(j) - 150,
                track(i) - 150,
                track(j) + 150,
                track(i) + 150,
            );
            elems.push(box_nm(68, 44, x0, y0, x1, y1));
        }
    }
    for k in 0..20 {
        let (x, y) = (track(k) + 600 + dx, track(19 - k) + 600 + dy);
        elems.push(boundary(
            66,
            20,
            &[
                (x, y),
                (x + 3_000, y),
                (x + 3_000, y + 1_000),
                (x + 1_000, y + 1_000),
                (x + 1_000, y + 3_000),
                (x, y + 3_000),
            ],
        ));
    }
    assert_eq!(elems.len(), 260);
    elems
}

/// TOP = 20 x 20 `AREF` of a 260-polygon TILE (hierarchical file, 104,000 polygons).
fn write_array_gds(path: &std::path::Path) {
    let mut tile = GdsStruct::new("TILE");
    tile.elems = tile_elems(0, 0);
    let mut top = GdsStruct::new("TOP");
    let span = i32::from(ARRAY) * PITCH_UM * NM;
    top.elems.push(GdsElement::GdsArrayRef(GdsArrayRef {
        name: "TILE".into(),
        xy: [
            GdsPoint::new(0, 0),
            GdsPoint::new(span, 0),
            GdsPoint::new(0, span),
        ],
        cols: ARRAY,
        rows: ARRAY,
        ..Default::default()
    }));
    let mut lib = GdsLibrary::new("perf");
    lib.structs = vec![tile, top];
    lib.save(path).unwrap();
}

/// The same 104,000 polygons written flat into TOP.
fn write_flat_gds(path: &std::path::Path) {
    let mut top = GdsStruct::new("TOP");
    for r in 0..i32::from(ARRAY) {
        for c in 0..i32::from(ARRAY) {
            let pitch = PITCH_UM * NM;
            top.elems.extend(tile_elems(c * pitch, r * pitch));
        }
    }
    let mut lib = GdsLibrary::new("perf_flat");
    lib.structs = vec![top];
    lib.save(path).unwrap();
}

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
                    let poly = PhysGeom::Polygon(pts);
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
                        bbox,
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
    }
}

fn flat_polygons(chip: &PhysicalLayout, idx: usize) -> usize {
    let cell = &chip.cells[idx];
    cell.shapes.len()
        + cell
            .refs
            .iter()
            .map(|r| (r.cols * r.rows) as usize * flat_polygons(chip, r.cell_idx))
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
fn frame(chip: &PhysicalLayout, camera: &Camera, area: Rect) -> (f64, usize) {
    let start = Instant::now();
    let view = camera.viewport_aabb(f64::from(area.width), f64::from(area.height));
    let scene = chip.query_viewport(view, camera.zoom, None, None);
    let mut buf = Buffer::empty(area);
    HalfBlockSurface.render(&scene, camera, None, area, &mut buf);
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
    let mut camera = Camera::default();
    camera.fit_to(chip.bounds, w, h);
    let mut frames = vec![frame(&chip, &camera, area)];
    let target = chip_aabb_to_world(Aabb::from_point(Point::new(1105.0, 1105.0))).center();
    while camera.zoom < 2.0 {
        let (sx, sy) = camera.world_to_screen(target);
        camera.zoom_at(1.5, sx, sy);
        let (cx, cy) = camera.world_to_screen(target);
        camera.pan((cx - w * 0.5) / camera.zoom, (cy - h * 0.5) / camera.zoom);
        frames.push(frame(&chip, &camera, area));
    }
    for _ in 0..10 {
        camera.pan(37.0, 0.0);
        frames.push(frame(&chip, &camera, area));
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
