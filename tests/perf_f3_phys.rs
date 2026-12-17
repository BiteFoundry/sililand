//! Phase F3 physical-layout parsers and indexes: a DEF statement past 4 MiB,
//! die maps of guide-only and cyclic layouts, two-point GDSII paths, shared
//! SNAME cells, OASIS grid and C-BLOCK limits, DRC rule lookups and huge
//! declared counts, and a cross-probe map that matches nothing.

use std::path::PathBuf;

use gds21::{GdsBoundary, GdsElement, GdsLibrary, GdsPath, GdsPoint, GdsStruct, GdsStructRef};
use sililand::ir::{DesignRef, InstanceId};
use sililand::phys::{
    CrossProbeMap, DrcGeom, PdkPreset, PhysCellDef, PhysComponentMeta, PhysGeom, PhysNetMeta,
    PhysRef, PhysShape, PhysicalLayout, build_die_map, chip_aabb_to_world, load_def, load_gds,
    load_oasis, parse_drc,
};
use sililand::scene::{Aabb, Layer, LayerId, Point, Rgba};
use sililand::verilog::{ParseOptions, parse_verilog};

/// A per-test temp file, removed when dropped.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("sililand_perf_f3_{}_{name}", std::process::id())))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn assert_aabb(a: Aabb, b: [f64; 4]) {
    let got = [a.min_x, a.min_y, a.max_x, a.max_y];
    assert!(
        got.iter().zip(b).all(|(g, e)| (g - e).abs() < 1e-9),
        "got {got:?}, expected {b:?}"
    );
}

// ---- DEF ----

#[test]
fn def_statement_past_4_mib_keeps_the_text_after_it() {
    let mut def = String::from(
        "VERSION 5.8 ;\nDESIGN big ;\nUNITS DISTANCE MICRONS 1000 ;\n\
         DIEAREA ( 0 0 ) ( 10000 10000 ) ;\nHISTORY ",
    );
    // One 5.5 MB statement: the reader's text grows past 4 MiB to hold it.
    def.push_str(&"abcdefghij ".repeat(500_000));
    def.push_str(
        ";\nCOMPONENTS 2 ;\n- u1 INVX1 + PLACED ( 1000 2000 ) N ;\n\
         - u2 INVX1 + PLACED ( 5000 5000 ) N ;\nEND COMPONENTS\n\
         NETS 1 ;\n- n1 ( u1 A ) ( u2 Y ) + ROUTED met1 ( 1000 1000 ) ( 5000 * )\n\
         NEW met2 ( 5000 1000 ) ( * 4000 )\nNEW met1 ( 1000 1000 ) ( * 3000 ) ;\nEND NETS\n\
         END DESIGN\n",
    );
    let path = Temp::new("big.def");
    std::fs::write(&path.0, def).unwrap();
    let layout = load_def(&path.0, None, PdkPreset::Generic).unwrap();

    assert_eq!(layout.title, "big");
    let names: Vec<&str> = layout
        .components
        .iter()
        .map(|c| c.inst_name.as_str())
        .collect();
    assert_eq!(names, ["u1", "u2"]);
    let u1 = &layout.components[0];
    assert!((u1.origin_um.x - 1.0).abs() < 1e-9 && (u1.origin_um.y - 2.0).abs() < 1e-9);
    // DEF components keep their name labels.
    let top = &layout.cells[layout.top_cell];
    let labels = top
        .shapes()
        .filter(|s| s.ref_id == Some(PhysRef::Component(0)))
        .filter(|s| matches!(s.geom, PhysGeom::Label(_)))
        .count();
    assert!(labels >= 1);

    // Three segments on two layers; the layer looked up once per layer still lands.
    assert_eq!(layout.nets.len(), 1);
    assert_eq!(layout.nets[0].net_name, "n1");
    let wires: Vec<_> = top
        .shapes()
        .filter(|s| s.ref_id == Some(PhysRef::Net(0)))
        .collect();
    assert_eq!(wires.len(), 3);
    assert_eq!(wires[0].layer, wires[2].layer);
    assert_ne!(wires[0].layer, wires[1].layer);
    let bbox = layout.nets[0].bbox.expect("routed net has a bbox");
    let chip = Aabb::new(bbox.min_x, -bbox.max_y, bbox.max_x, -bbox.min_y);
    assert!(chip.min_x <= 1.0 && chip.max_x >= 5.0 && chip.min_y <= 1.0 && chip.max_y >= 4.0);
}

#[test]
fn def_section_counts_are_whole_numbers_and_only_a_hint() {
    let base = "DESIGN d ;\nUNITS DISTANCE MICRONS 1000 ;\n";
    // A declared count far past the entries is only room asked for.
    let path = Temp::new("count.def");
    std::fs::write(
        &path.0,
        format!(
            "{base}COMPONENTS 900000000000 ;\n- u1 X + PLACED ( 0 0 ) N ;\nEND COMPONENTS\n\
             SPECIALNETS 4000000000 ;\n- VDD + ROUTED met1 200 ( 0 0 ) ( 1000 0 ) ;\nEND SPECIALNETS\n\
             END DESIGN\n"
        ),
    )
    .unwrap();
    let layout = load_def(&path.0, None, PdkPreset::Generic).unwrap();
    assert_eq!(layout.components.len(), 1);
    assert_eq!(layout.nets.len(), 1);

    // A via array's `DO nx BY ny` counts are whole numbers.
    let via_array = |n: &str| {
        format!(
            "{base}NETS 1 ;\n- n1 + ROUTED met1 ( 0 0 ) ( 1000 0 ) VIA12 DO {n} BY 1 STEP 100 0 ;\n\
             END NETS\nEND DESIGN\n"
        )
    };
    std::fs::write(&path.0, via_array("3")).unwrap();
    let layout = load_def(&path.0, None, PdkPreset::Generic).unwrap();
    let top = &layout.cells[layout.top_cell];
    let vias = top
        .shapes()
        .filter(|s| matches!(s.geom, PhysGeom::Via(_)))
        .count();
    assert_eq!(vias, 3);
    std::fs::write(&path.0, via_array("2.5")).unwrap();
    let err = format!(
        "{:#}",
        load_def(&path.0, None, PdkPreset::Generic).unwrap_err()
    );
    assert!(err.contains("expected a whole count, found `2.5`"), "{err}");
}

// ---- DieMap ----

const MET1: LayerId = LayerId(LayerId::PHYS_BASE.0);
const BOUNDARY: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);

fn rect(layer: LayerId, x0: f64, y0: f64, x1: f64, y1: f64) -> PhysShape {
    PhysShape {
        layer,
        ref_id: None,
        geom: PhysGeom::Rect(Aabb::new(x0, y0, x1, y1)),
    }
}

/// The last cell is the top.
fn layout(cells: Vec<PhysCellDef>) -> PhysicalLayout {
    let top_cell = cells.len() - 1;
    let layers = [("met1", MET1, 70), ("prBoundary", BOUNDARY, 0)]
        .into_iter()
        .map(|(name, id, z_order)| Layer {
            id,
            name: name.into(),
            z_order,
            visible: true,
            color: Rgba::rgb(120, 160, 220),
            opacity: 255,
        })
        .collect();
    PhysicalLayout {
        title: "f3".into(),
        top_cell,
        bounds: chip_aabb_to_world(cells[top_cell].local_bbox),
        layers,
        cells,
        components: Vec::new(),
        nets: Vec::new(),
        divider_char: '/',
        bus_bit_chars: ('[', ']'),
        die_map: None,
        synthetic_components: false,
    }
}

fn place(cells: &[PhysCellDef], cell_idx: usize, x: f64) -> sililand::phys::CellRef {
    let origin = Point::new(x, 0.0);
    let base = sililand::phys::Affine2d::from_gds(origin, 0.0, false, 1.0);
    sililand::phys::CellRef {
        cell_idx,
        comp_id: None,
        origin,
        angle_deg: 0.0,
        reflect_x: false,
        mag: 1.0,
        array: None,
        parent_bbox: base.apply_aabb(cells[cell_idx].local_bbox),
    }
}

#[test]
fn die_map_is_none_only_without_a_top_area_or_with_a_cycle() {
    // A guide-only die of positive area has a map, all bare silicon.
    let guides = layout(vec![PhysCellDef::new(
        "top",
        vec![rect(BOUNDARY, 0.0, 0.0, 100.0, 100.0)],
        vec![],
    )]);
    let map = build_die_map(&guides).expect("a positive-area guide-only die maps");
    assert!(map.tiles.iter().all(|t| t.density == 0));

    // A child summarised before the top places it, twice.
    let mut cells = vec![PhysCellDef::new(
        "leaf",
        vec![rect(MET1, 0.0, 0.0, 10.0, 10.0)],
        vec![],
    )];
    let refs = vec![place(&cells, 0, 0.0), place(&cells, 0, 90.0)];
    cells.push(PhysCellDef::new(
        "top",
        vec![rect(BOUNDARY, 0.0, 0.0, 100.0, 10.0)],
        refs,
    ));
    let map = build_die_map(&layout(cells)).unwrap();
    assert!(map.tiles.iter().any(|t| t.density > 0));

    // No top, a zero-area top, and a cycle have none.
    let mut empty = layout(vec![PhysCellDef::new("top", vec![], vec![])]);
    assert!(build_die_map(&empty).is_none());
    empty.cells.clear();
    assert!(build_die_map(&empty).is_none());
    let flat = layout(vec![PhysCellDef::new(
        "top",
        vec![rect(MET1, 0.0, 0.0, 10.0, 0.0)],
        vec![],
    )]);
    assert!(build_die_map(&flat).is_none());
    let mut cyclic = vec![
        PhysCellDef::new("a", vec![rect(MET1, 0.0, 0.0, 1.0, 1.0)], vec![]),
        PhysCellDef::new("b", vec![rect(MET1, 0.0, 0.0, 1.0, 1.0)], vec![]),
    ];
    let (to_b, to_a) = (place(&cyclic, 1, 2.0), place(&cyclic, 0, 2.0));
    cyclic[0].push_ref(to_b);
    cyclic[1].push_ref(to_a);
    assert!(build_die_map(&layout(cyclic)).is_none());
}

// ---- GDSII ----

fn gds_path(width: i32, path_type: i16, pts: &[(i32, i32)]) -> GdsElement {
    GdsElement::GdsPath(GdsPath {
        layer: 68,
        datatype: 20,
        xy: GdsPoint::vec(pts),
        width: Some(width),
        path_type: Some(path_type),
        ..Default::default()
    })
}

fn load_lib(name: &str, structs: Vec<GdsStruct>) -> PhysicalLayout {
    let mut lib = GdsLibrary::new("f3");
    lib.structs = structs;
    let path = Temp::new(name);
    lib.save(&path.0).unwrap();
    load_gds(&path.0, None, PdkPreset::Sky130).unwrap()
}

#[test]
fn gds_two_point_paths_are_rects_unless_diagonal() {
    let top = GdsStruct {
        name: "top".into(),
        elems: vec![
            gds_path(200, 0, &[(0, 0), (1000, 0)]),
            gds_path(200, 2, &[(0, 0), (1000, 0)]),
            gds_path(200, 0, &[(0, 0), (0, 1000)]),
            gds_path(200, 0, &[(0, 0), (1000, 1000)]),
            // A repeated point still leaves two.
            gds_path(200, 0, &[(0, 0), (0, 0), (0, 500)]),
        ],
        ..Default::default()
    };
    let layout = load_lib("paths.gds", vec![top]);
    let shapes: Vec<_> = layout.cells[layout.top_cell]
        .shapes()
        .map(|s| s.into_owned())
        .collect();
    assert_eq!(shapes.len(), 5);
    // Horizontal and vertical segments are their bounding boxes; the diagonal
    // one keeps its four corners.
    for (i, s) in shapes.iter().enumerate() {
        match &s.geom {
            PhysGeom::Rect(_) => assert_ne!(i, 3),
            PhysGeom::Polygon(pts) => assert_eq!((i, pts.len()), (3, 4), "{pts:?}"),
            g => panic!("{g:?} is no path"),
        }
    }
    assert_aabb(shapes[0].geom.bbox(), [0.0, -0.1, 1.0, 0.1]);
    assert_aabb(shapes[1].geom.bbox(), [-0.1, -0.1, 1.1, 0.1]);
    assert_aabb(shapes[2].geom.bbox(), [-0.1, 0.0, 0.1, 1.0]);
    let h = 0.1 / 2f64.sqrt();
    assert_aabb(shapes[3].geom.bbox(), [-h, -h, 1.0 + h, 1.0 + h]);
    assert_aabb(shapes[4].geom.bbox(), [-0.1, 0.0, 0.1, 0.5]);
}

#[test]
fn gds_references_by_one_name_share_one_cell() {
    let leaf = GdsStruct {
        name: "leaf".into(),
        elems: vec![GdsElement::GdsBoundary(GdsBoundary {
            layer: 68,
            datatype: 20,
            xy: GdsPoint::vec(&[(0, 0), (100, 0), (100, 100), (0, 100), (0, 0)]),
            ..Default::default()
        })],
        ..Default::default()
    };
    let sref = |x| {
        GdsElement::GdsStructRef(GdsStructRef {
            name: "leaf".into(),
            xy: GdsPoint::new(x, 0),
            ..Default::default()
        })
    };
    let top = GdsStruct {
        name: "top".into(),
        elems: vec![sref(0), sref(500), sref(1000)],
        ..Default::default()
    };
    let layout = load_lib("sname.gds", vec![leaf, top]);
    let refs: Vec<_> = layout.cells[layout.top_cell]
        .decoded_refs(&layout.cells)
        .collect();
    assert_eq!(refs.len(), 3);
    assert!(refs.iter().all(|r| r.cell_idx == refs[0].cell_idx));
    assert_eq!(layout.cells[refs[0].cell_idx].name, "leaf");
    assert_eq!(layout.cells.iter().filter(|c| c.name == "leaf").count(), 1);
}

// ---- OASIS (1 DBU = 1 um) ----

const MAGIC: &[u8] = b"%SEMI-OASIS\r\n";
const START: [u8; 20] = [
    0x01, 0x03, b'1', b'.', b'0', 0x00, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

fn oasis(body: &[u8]) -> Vec<u8> {
    let mut end = vec![0x02];
    end.extend([0x80; 253]);
    end.extend([0x00, 0x00]);
    [MAGIC, &START, &[0x0E, 0x03, b'T', b'O', b'P'], body, &end].concat()
}

fn load_oas(name: &str, body: &[u8]) -> anyhow::Result<PhysicalLayout> {
    let path = Temp::new(name);
    std::fs::write(&path.0, oasis(body)).unwrap();
    load_oasis(&path.0, None, PdkPreset::Generic)
}

/// Every copy's box, a repetition's row by row as the reader once expanded it.
fn copy_boxes(shapes: &[PhysShape]) -> Vec<Aabb> {
    let mut out = Vec::new();
    for s in shapes {
        let PhysGeom::Repeated(r) = &s.geom else {
            out.push(s.geom.bbox());
            continue;
        };
        let b = r.geom.bbox();
        for row in 0..r.grid.rows {
            for c in 0..r.grid.cols {
                let (c, row) = (f64::from(c), f64::from(row));
                let (cs, rs) = (r.grid.col_step, r.grid.row_step);
                let (dx, dy) = (c * cs.x + row * rs.x, c * cs.y + row * rs.y);
                out.push(Aabb::new(
                    b.min_x + dx,
                    b.min_y + dy,
                    b.max_x + dx,
                    b.max_y + dy,
                ));
            }
        }
    }
    out
}

#[test]
fn oasis_grid_repetitions_load_as_one_shape_each() {
    // 2 placements, then a 999 x 1001 grid: 1,000,001 copies, two shapes.
    let body = [
        &[
            0x14, 0x7F, 0x01, 0x00, 0x01, 0x01, 0x00, 0x00, 0x02, 0x00, 0x01,
        ][..],
        &[
            0x14, 0x7F, 0x01, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0xE5, 0x07, 0xE7, 0x07, 0x01,
            0x01,
        ],
    ]
    .concat();
    let layout = load_oas("budget.oas", &body).unwrap();
    let shapes: Vec<_> = layout.cells[layout.top_cell]
        .shapes()
        .map(|s| s.into_owned())
        .collect();
    assert_eq!(shapes.len(), 2);
    let copies = |s: &PhysShape| match &s.geom {
        PhysGeom::Repeated(r) => u64::from(r.grid.cols) * u64::from(r.grid.rows),
        _ => 1,
    };
    assert_eq!(shapes.iter().map(copies).sum::<u64>(), 1_000_001);
    assert_aabb(shapes[1].geom.bbox(), [0.0, 0.0, 999.0, 1001.0]);

    // A u32::MAX x u32::MAX grid loads; exporting it all is refused up front.
    let body = [
        0x14, 0x7F, 0x01, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0xFD, 0xFF, 0xFF, 0xFF, 0x0F, 0xFD,
        0xFF, 0xFF, 0xFF, 0x0F, 0x01, 0x01,
    ];
    let layout = load_oas("huge.oas", &body).unwrap();
    let max = f64::from(u32::MAX);
    assert_aabb(
        layout.cells[layout.top_cell].shape(0).geom.bbox(),
        [0.0, 0.0, max, max],
    );
    let err = format!("{:#}", layout.export_scene(None).unwrap_err());
    assert!(err.contains("shapes"), "{err}");

    // A small grid's copies are the ones it expanded to, in the same order.
    let body = [
        0x14, 0x7F, 0x01, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x01, 0x00, 0x02, 0x03,
    ];
    let layout = load_oas("small.oas", &body).unwrap();
    let boxes = copy_boxes(
        &layout.cells[layout.top_cell]
            .shapes()
            .map(|s| s.into_owned())
            .collect::<Vec<_>>(),
    );
    let expected = [(0, 0), (2, 0), (4, 0), (0, 3), (2, 3), (4, 3)];
    assert_eq!(boxes.len(), expected.len());
    for (b, (x, y)) in boxes.into_iter().zip(expected) {
        let (x, y) = (f64::from(x), f64::from(y));
        assert_aabb(b, [x, y, x + 1.0, y + 1.0]);
    }
}

#[test]
fn oasis_cblock_inflating_past_its_declared_size_is_refused() {
    let body = [
        &[0x14, 0x7B, 0x01, 0x00, 0x04, 0x02, 0x00, 0x00][..],
        // Declares 2 uncompressed bytes; the stored block holds 3.
        &[
            0x22, 0x00, 0x02, 0x08, 0x01, 0x03, 0x00, 0xFC, 0xFF, 0x14, 0x10, 0x14,
        ],
    ]
    .concat();
    let err = format!("{:#}", load_oas("cblock.oas", &body).unwrap_err());
    assert!(
        err.contains("C-BLOCK inflates to more than the declared 2 bytes"),
        "{err}"
    );
}

#[test]
fn oasis_closed_outlines_drop_only_a_repeated_first_point() {
    let body = [
        // POLYGON P X Y D L, manhattan 2-deltas E10 N5 W10 S5: closed on its first point.
        &[
            0x15, 0x3B, 0x01, 0x00, 0x02, 0x04, 0x28, 0x15, 0x2A, 0x17, 0x00, 0x00,
        ][..],
        // E10 N5 W4 N5: an open five-point outline stays a polygon.
        &[0x15, 0x38, 0x02, 0x04, 0x28, 0x15, 0x12, 0x15, 0x14, 0x00],
    ]
    .concat();
    let layout = load_oas("outline.oas", &body).unwrap();
    let shapes: Vec<_> = layout.cells[layout.top_cell]
        .shapes()
        .map(|s| s.into_owned())
        .collect();
    assert_eq!(
        shapes[0].geom,
        PhysGeom::Rect(Aabb::new(0.0, 0.0, 10.0, 5.0))
    );
    let PhysGeom::Polygon(pts) = &shapes[1].geom else {
        panic!("{:?} is not a polygon", shapes[1].geom);
    };
    assert_eq!(pts.len(), 5);
}

// ---- DRC ----

#[test]
fn drc_rules_are_found_by_name_and_counts_only_hint_room() {
    let report = parse_drc(
        "RULE M1.S.1 : spacing\nBOX 0 0 1 1\nBOX 2 2 3 3 M1.W.1\n\
         RULE M1.W.1\nBOX 4 4 5 5 M1.S.1\nBOX 6 6 7 7\n",
    )
    .unwrap();
    let names: Vec<&str> = report.rules.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["M1.S.1", "M1.W.1"]);
    assert_eq!(report.rules[0].description, "spacing");
    let idx: Vec<usize> = report.violations.iter().map(|v| v.rule_idx).collect();
    assert_eq!(idx, [0, 1, 0, 1]);

    let rve = "top 1000\nR1\n1 1 0\np 1 4\n0 0\n1000 0\nCN top c 1 0 0 1 0 0\n1000 1000\n0 1000\n";
    let report = parse_drc(rve).unwrap();
    assert_eq!(
        report.violations[0].geom,
        DrcGeom::Box(Aabb::new(0.0, 0.0, 1.0, 1.0))
    );

    // Declared counts far past the file are read as far as it goes.
    let err = format!(
        "{:#}",
        parse_drc("top 1000\nR1\n1 1 0\np 1 1000000000000\n0 0\n").unwrap_err()
    );
    assert!(
        err.contains("ends after 1 of 1000000000000 vertices"),
        "{err}"
    );
    let err = format!(
        "{:#}",
        parse_drc("top 1000\nR1\n4000000000 4000000000 0\n").unwrap_err()
    );
    assert!(err.contains("ends after 0 of 4000000000 results"), "{err}");
}

// ---- Cross-probe ----

fn probe_layout(comp: &str, net: &str) -> PhysicalLayout {
    let mut l = layout(vec![PhysCellDef::new("top", vec![], vec![])]);
    l.components.push(PhysComponentMeta {
        id: 0,
        inst_name: comp.into(),
        macro_name: "X".into(),
        bbox: Aabb::new(0.0, 0.0, 1.0, 1.0),
        origin_um: Point::new(0.0, 0.0),
        orient: "N".into(),
        has_lef_size: false,
    });
    l.nets.push(PhysNetMeta {
        id: 0,
        net_name: net.into(),
        bbox: None,
        pins: Vec::new(),
    });
    l
}

#[test]
fn cross_probe_tables_grow_from_the_first_match() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/02_alu_hier.v");
    let design = parse_verilog(&ParseOptions {
        paths: vec![path],
        ..ParseOptions::default()
    })
    .unwrap();
    let top = design.find_module("alu_top").unwrap();

    let map = CrossProbeMap::build(&design, top, &probe_layout("no_such_inst", "no_such_net"));
    assert_eq!(map.phys_len(), 0);
    assert!(
        map.phys_matches(DesignRef::Instance(top, InstanceId(0)))
            .is_empty()
    );
    assert_eq!(
        map.resolve(PhysRef::Component(0)),
        DesignRef::PhysicalCell(0)
    );

    let map = CrossProbeMap::build(&design, top, &probe_layout("\\u_rf", "no_such_net"));
    let u_rf = design
        .module(top)
        .instances
        .iter()
        .find(|i| i.name == "u_rf")
        .unwrap()
        .id;
    let inst = DesignRef::Instance(top, u_rf);
    assert_eq!(map.resolve(PhysRef::Component(0)), inst);
    assert_eq!(map.phys_matches(inst), [PhysRef::Component(0)]);
}
