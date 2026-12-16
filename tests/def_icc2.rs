//! ICC2 / Fusion Compiler DEF 5.8: `VIAS`, `BLOCKAGES`, `ROW` with LEF `SITE`,
//! per-endpoint `SPECIALNETS` extensions and raw escaped names.

use std::fs;
use std::path::{Path, PathBuf};

use sililand::ir::{Design, DesignRef};
use sililand::phys::{
    CrossProbeMap, LefLibrary, PdkPreset, PhysGeom, PhysRef, PhysicalLayout, load_def, load_lef,
    world_aabb_to_chip,
};
use sililand::scene::{Aabb, Point};
use sililand::verilog::{ParseOptions, parse_verilog};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn alu_lef() -> LefLibrary {
    load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap()
}

fn icc2() -> PhysicalLayout {
    load_def(
        &fixture("synopsys/alu_icc2.def"),
        Some(&alu_lef()),
        PdkPreset::Sky130,
    )
    .unwrap()
}

fn alu_design() -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..ParseOptions::default()
    })
    .unwrap()
}

fn tmp(name: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("def_icc2");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, text).unwrap();
    path
}

/// Writes `body` as a DEF of `UNITS DISTANCE MICRONS 1000` and loads it.
fn load_text(name: &str, body: &str, lef: Option<&LefLibrary>) -> PhysicalLayout {
    let text = format!("DESIGN {name} ;\nUNITS DISTANCE MICRONS 1000 ;\n{body}END DESIGN\n");
    load_def(&tmp(&format!("{name}.def"), &text), lef, PdkPreset::Sky130).unwrap()
}

type Shape<'l> = (&'l str, &'l PhysGeom);

/// Top-cell shapes tagged `r`, as (layer name, geometry), in drawing order.
fn shapes(layout: &PhysicalLayout, r: Option<PhysRef>) -> Vec<Shape<'_>> {
    let name = |id| {
        let layer = layout.layers.iter().find(|l| l.id == id).unwrap();
        layer.name.as_str()
    };
    let top = &layout.cells[layout.top_cell];
    top.shapes
        .iter()
        .filter(|s| s.ref_id == r)
        .map(|s| (name(s.layer), &s.geom))
        .collect()
}

fn net_id(layout: &PhysicalLayout, name: &str) -> u32 {
    let net = layout.nets.iter().find(|n| n.net_name == name);
    net.unwrap_or_else(|| panic!("net {name} missing")).id
}

fn net_shapes<'l>(layout: &'l PhysicalLayout, name: &str) -> Vec<Shape<'l>> {
    shapes(layout, Some(PhysRef::Net(net_id(layout, name))))
}

fn comp_id(layout: &PhysicalLayout, name: &str) -> u32 {
    let comp = layout.components.iter().find(|c| c.inst_name == name);
    comp.unwrap_or_else(|| panic!("component {name} missing"))
        .id
}

fn rects(shapes: &[Shape], layer: &str) -> Vec<Aabb> {
    (shapes.iter())
        .filter_map(|&(l, g)| match g {
            PhysGeom::Rect(r) if l == layer => Some(*r),
            _ => None,
        })
        .collect()
}

fn polygons(shapes: &[Shape], layer: &str) -> Vec<Vec<Point>> {
    (shapes.iter())
        .filter_map(|&(l, g)| match g {
            PhysGeom::Polygon(p) if l == layer => Some(p.to_vec()),
            _ => None,
        })
        .collect()
}

fn markers(shapes: &[Shape]) -> Vec<(String, Point)> {
    (shapes.iter())
        .filter_map(|&(l, g)| match g {
            PhysGeom::Via(p) => Some((l.to_string(), *p)),
            _ => None,
        })
        .collect()
}

fn labels(shapes: &[Shape]) -> Vec<String> {
    (shapes.iter())
        .filter_map(|&(_, g)| match g {
            PhysGeom::Label(l) => Some(l.text.to_string()),
            _ => None,
        })
        .collect()
}

/// Shapes whose box lies within `r` of `p`.
fn near<'l>(shapes: &[Shape<'l>], p: Point, r: f64) -> Vec<Shape<'l>> {
    let area = Aabb::new(p.x - r, p.y - r, p.x + r, p.y + r);
    let inside = |b: Aabb| {
        b.min_x >= area.min_x
            && b.max_x <= area.max_x
            && b.min_y >= area.min_y
            && b.max_y <= area.max_y
    };
    shapes
        .iter()
        .copied()
        .filter(|(_, g)| inside(g.bbox()))
        .collect()
}

fn layer_names(layout: &PhysicalLayout) -> Vec<&str> {
    layout.layers.iter().map(|l| l.name.as_str()).collect()
}

fn z(layout: &PhysicalLayout, name: &str) -> i32 {
    let layer = layout.layers.iter().find(|l| l.name == name);
    layer
        .unwrap_or_else(|| panic!("layer {name} missing"))
        .z_order
}

fn assert_aabb(actual: Aabb, expected: [f64; 4]) {
    let got = [actual.min_x, actual.min_y, actual.max_x, actual.max_y];
    assert!(
        got.iter().zip(expected).all(|(g, e)| (g - e).abs() < 1e-9),
        "got {got:?}, expected {expected:?}"
    );
}

fn assert_rects(actual: &[Aabb], expected: &[[f64; 4]]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (a, e) in actual.iter().zip(expected) {
        assert_aabb(*a, *e);
    }
}

fn assert_points(actual: &[Point], expected: &[(f64, f64)]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (p, &(x, y)) in actual.iter().zip(expected) {
        assert!(
            (p.x - x).abs() < 1e-9 && (p.y - y).abs() < 1e-9,
            "{actual:?}"
        );
    }
}

#[test]
fn icc2_fixture_keeps_raw_names_and_cross_probes_them() {
    let layout = icc2();
    let design = alu_design();
    let top = design.find_module("alu_top").unwrap();
    let core = design.find_module("alu_core").unwrap();
    let map = CrossProbeMap::build(&design, top, &layout);
    let inst = |name: &str| {
        let i = design.module(top).instances.iter().find(|i| i.name == name);
        DesignRef::Instance(top, i.unwrap().id)
    };
    let rnet = |name: &str| DesignRef::Net(top, design.module(top).find_net(name).unwrap());
    let comp = |name: &str| PhysRef::Component(comp_id(&layout, name));
    let pnet = |name: &str| PhysRef::Net(net_id(&layout, name));

    for name in ["u_dec", "u_rf", "u_alu"] {
        assert_eq!(map.resolve(comp(name)), inst(name));
    }
    // Split at the unescaped divider: a cell under u_alu, not an alu_core instance.
    assert_eq!(map.resolve(comp(r"u_alu/u_add\/0")), inst("u_alu"));
    assert_eq!(
        map.phys_matches(inst("u_alu")),
        [comp("u_alu"), comp(r"u_alu/u_add\/0")]
    );
    // An escaped divider is part of one name that alu_top does not have.
    let x = comp_id(&layout, r"u_dec\/x");
    assert_eq!(
        map.resolve(PhysRef::Component(x)),
        DesignRef::PhysicalCell(x)
    );

    let y = DesignRef::Net(core, design.module(core).find_net("y").unwrap());
    assert_eq!(map.resolve(pnet(r"u_alu/y\[0\]")), y);
    assert_eq!(map.resolve(pnet(r"alu_result\[0\]")), rnet("alu_result"));
    for name in [
        "clk",
        "instr",
        "alu_op",
        "rs1",
        "rs2",
        "rd",
        "reg_we",
        "op_a",
        "op_b",
        "zero_flag",
    ] {
        assert_eq!(map.resolve(pnet(name)), rnet(name), "{name}");
    }
    for name in ["VDD", "VSS"] {
        let id = net_id(&layout, name);
        assert_eq!(map.resolve(PhysRef::Net(id)), DesignRef::PhysicalNet(id));
    }
    // PINS and NETS share the raw token, so the result_out pin is on alu_result\[0\].
    assert_eq!(layout.nets.len(), 14);
    let result = net_shapes(&layout, r"alu_result\[0\]");
    assert_eq!(labels(&result), ["result_out"]);
    assert_rects(&rects(&result, "met1")[..1], &[[79.5, 21.5, 80.5, 22.5]]);

    // Labels show the names with their escapes read once.
    for (raw, shown) in [
        (r"u_alu/u_add\/0", "u_alu/u_add/0"),
        (r"u_dec\/x", "u_dec/x"),
    ] {
        assert_eq!(labels(&shapes(&layout, Some(comp(raw)))), [shown]);
    }
}

#[test]
fn icc2_fixture_draws_rows_blockages_vias_and_the_power_grid() {
    let layout = icc2();
    let guides = shapes(&layout, None);
    assert_eq!(
        (z(&layout, "rows"), z(&layout, "placementBlockage")),
        (2, 4)
    );
    assert_eq!(z(&layout, "routingBlockage"), 5);

    // alu_sky130.lef has no SITE: each row spans its 166 repeat points and
    // is one row pitch tall.
    let rows: Vec<[f64; 4]> = [32.0, 34.72, 37.44, 40.16, 42.88, 45.6]
        .map(|y| [2.0, y, 77.9, y + 2.72])
        .into();
    assert_rects(&rects(&guides, "rows"), &rows);
    assert_rects(
        &rects(&guides, "placementBlockage"),
        &[[18.0, 16.0, 28.0, 28.0], [44.0, 16.0, 56.0, 28.0]],
    );
    assert_rects(
        &rects(&guides, "routingBlockage"),
        &[[2.0, 26.0, 5.0, 30.0]],
    );
    assert_eq!(polygons(&guides, "routingBlockage")[0].len(), 6);

    // VDD: 2.4 μm met4 stripes ending at their points, a met3 strap, and
    // VIA34_PG (2 x 2 cuts, met3 and met4 enclosures) twice along the strap.
    let vdd = net_shapes(&layout, "VDD");
    assert_rects(
        &rects(&vdd, "met4"),
        &[
            [20.8, 1.0, 23.2, 49.0],
            [48.8, 1.0, 51.2, 49.0],
            [21.2, 47.2, 22.8, 48.8],
            [49.2, 47.2, 50.8, 48.8],
        ],
    );
    assert_rects(
        &rects(&vdd, "met3"),
        &[
            [0.2, 47.2, 79.8, 48.8],
            [21.3, 47.3, 22.7, 48.7],
            [49.3, 47.3, 50.7, 48.7],
        ],
    );
    assert_rects(
        &rects(&vdd, "via3")[..4],
        &[
            [21.4, 47.4, 21.8, 47.8],
            [21.4, 48.2, 21.8, 48.6],
            [22.2, 47.4, 22.6, 47.8],
            [22.2, 48.2, 22.6, 48.6],
        ],
    );
    assert_eq!(rects(&vdd, "via3").len(), 8);
    assert!(markers(&vdd).is_empty(), "a defined via draws shapes only");
    // Followpin rails: 0.48 μm, half a width past both ends.
    assert_rects(
        &rects(&vdd, "met1"),
        &[34.72, 40.16, 45.6].map(|y| [1.76, y - 0.24, 78.14, y + 0.24]),
    );
    assert_eq!(rects(&net_shapes(&layout, "VSS"), "met1").len(), 4);

    // VIA12_CUSTOM keeps its own rects; the undefined via2 stays a marker.
    let alu_op = net_shapes(&layout, "alu_op");
    assert_rects(
        &rects(&alu_op, "via"),
        &[
            [21.925, 19.425, 22.075, 19.575],
            [51.925, 18.425, 52.075, 18.575],
        ],
    );
    let marks: Vec<Point> = markers(&alu_op).into_iter().map(|(_, p)| p).collect();
    assert_points(&marks, &[(22.0, 12.0), (52.0, 12.0)]);
    let names = layer_names(&layout);
    assert!(
        names.contains(&"via2") && !names.contains(&"VIA12_CUSTOM"),
        "{names:?}"
    );
    assert!(!names.contains(&"VIA34_PG"), "{names:?}");
}

#[test]
fn defs_without_rows_blockages_or_vias_gain_no_layers() {
    let layout = load_def(
        &fixture("layout/alu_sky130.def"),
        Some(&alu_lef()),
        PdkPreset::Sky130,
    )
    .unwrap();
    let names = layer_names(&layout);
    for guide in ["rows", "placementBlockage", "routingBlockage"] {
        assert!(!names.contains(&guide), "{names:?}");
    }
    assert!(shapes(&layout, None).len() == 1, "only the die area");

    // Declared but unused vias and an empty BLOCKAGES section draw nothing.
    let empty = load_text(
        "unused",
        "VIAS 1 ;\n- V5 + RECT met5 ( 0 0 ) ( 100 100 ) ;\nEND VIAS\n\
         BLOCKAGES 0 ;\nEND BLOCKAGES\n",
        None,
    );
    assert!(empty.layers.is_empty(), "{:?}", layer_names(&empty));
}

#[test]
fn vias_expand_rules_rects_orientation_origin_and_arrays() {
    let layout = load_text(
        "vias",
        "VIAS 4 ;\n\
         - GEN22 + VIARULE R + CUTSIZE 100 100 + LAYERS met1 via met2 + CUTSPACING 50 50\n\
         \x20 + ENCLOSURE 10 20 30 40 + ROWCOL 2 2 ;\n\
         - ROW3 + VIARULE R + CUTSIZE 100 200 + LAYERS met2 via2 met3 + CUTSPACING 100 100\n\
         \x20 + ENCLOSURE 0 0 0 0 + ROWCOL 1 3 + ORIGIN 500 0 ;\n\
         - ASYM + RECT met1 ( 0 0 ) ( 300 100 ) + POLYGON met2 ( 0 0 ) ( 100 0 ) ( 0 200 ) ;\n\
         - UNUSED + RECT met5 ( 0 0 ) ( 100 100 ) ;\n\
         END VIAS\nNETS 1 ;\n\
         - n + ROUTED met1 ( 1000 0 ) GEN22\n\
         \x20 NEW met1 ( 5000 5000 ) ASYM W\n\
         \x20 NEW met2 ( 9000 0 ) GEN22 DO 2 BY 1 STEP 2000 0\n\
         \x20 NEW met2 ( 0 15000 ) ROW3\n\
         \x20 NEW met2 ( 0 9000 ) ROW3 W\n\
         \x20 NEW met1 ( 0 12000 ) VIA_UNDEFINED ;\n\
         END NETS\n",
        None,
    );
    let n = net_shapes(&layout, "n");
    assert!(
        shapes(&layout, None).is_empty(),
        "every via shape is on the net"
    );

    // One 2 x 2 rule via: 4 cuts and the two enclosing metals, 6 shapes.
    let one = near(&n, Point::new(1.0, 0.0), 0.5);
    assert_eq!(one.len(), 6, "{one:?}");
    assert_rects(
        &rects(&one, "via"),
        &[
            [0.875, -0.125, 0.975, -0.025],
            [0.875, 0.025, 0.975, 0.125],
            [1.025, -0.125, 1.125, -0.025],
            [1.025, 0.025, 1.125, 0.125],
        ],
    );
    assert_rects(&rects(&one, "met1"), &[[0.865, -0.145, 1.135, 0.145]]);
    assert_rects(&rects(&one, "met2"), &[[0.845, -0.165, 1.155, 0.165]]);

    // DO 2 BY 1 places the same 6 shapes at each point.
    for x in [9.0, 11.0] {
        assert_eq!(near(&n, Point::new(x, 0.0), 0.5).len(), 6, "{x}");
    }

    // An asymmetric via turned W: (x, y) -> (-y, x) about its origin.
    let asym = near(&n, Point::new(5.0, 5.0), 0.5);
    assert_rects(&rects(&asym, "met1"), &[[4.9, 5.0, 5.0, 5.3]]);
    assert_points(
        &polygons(&asym, "met2")[0],
        &[(5.0, 5.0), (5.0, 5.1), (4.8, 5.0)],
    );

    // ROWCOL 1 3 puts its 3 cuts along X, after ORIGIN moves them +0.5 μm.
    let flat = near(&n, Point::new(0.5, 15.0), 0.5);
    assert_rects(
        &rects(&flat, "via2"),
        &[
            [0.25, 14.9, 0.35, 15.1],
            [0.45, 14.9, 0.55, 15.1],
            [0.65, 14.9, 0.75, 15.1],
        ],
    );
    // ORIGIN applies before the orientation: turned W, both run along Y.
    let turned = near(&n, Point::new(0.0, 9.5), 0.5);
    assert_rects(
        &rects(&turned, "via2"),
        &[
            [-0.1, 9.25, 0.1, 9.35],
            [-0.1, 9.45, 0.1, 9.55],
            [-0.1, 9.65, 0.1, 9.75],
        ],
    );
    assert_rects(&rects(&turned, "met3"), &[[-0.1, 9.25, 0.1, 9.75]]);

    // An undefined via keeps its marker; an unused definition draws nothing.
    assert_eq!(
        markers(&n),
        [("VIA_UNDEFINED".to_string(), Point::new(0.0, 12.0))]
    );
    let names = layer_names(&layout);
    assert!(!names.contains(&"met5"), "{names:?}");
    // The via shapes make up the net's box.
    let bbox = world_aabb_to_chip(layout.nets[0].bbox.unwrap());
    assert_aabb(bbox, [-0.1, -0.165, 11.155, 15.1]);
}

#[test]
fn blockages_draw_every_shape_of_an_entry_without_selecting() {
    let layout = load_text(
        "blockages",
        "BLOCKAGES 3 ;\n\
         - PLACEMENT RECT ( 0 0 ) ( 1000 1000 ) RECT ( 2000 0 ) ( 3000 1000 ) ;\n\
         - LAYER met2 + SPACING 100 RECT ( 0 2000 ) ( 1000 3000 )\n\
         \x20 POLYGON ( 0 4000 ) ( 1000 4000 ) ( 0 5000 ) ;\n\
         - PLACEMENT + PARTIAL 80 RECT ( 4000 0 ) ( 5000 1000 ) ;\n\
         END BLOCKAGES\n",
        None,
    );
    assert_eq!(
        layer_names(&layout),
        ["placementBlockage", "routingBlockage"]
    );
    let guides = shapes(&layout, None);
    assert_eq!(guides.len(), 5);
    assert_rects(
        &rects(&guides, "placementBlockage"),
        &[
            [0.0, 0.0, 1.0, 1.0],
            [2.0, 0.0, 3.0, 1.0],
            [4.0, 0.0, 5.0, 1.0],
        ],
    );
    assert_rects(&rects(&guides, "routingBlockage"), &[[0.0, 2.0, 1.0, 3.0]]);
    assert_points(
        &polygons(&guides, "routingBlockage")[0],
        &[(0.0, 4.0), (1.0, 4.0), (0.0, 5.0)],
    );
}

const SITE_LEF: &str = "SITE unithd\n  CLASS CORE ;\n  SYMMETRY Y ;\n  SIZE 0.46 BY 2.72 ;\nEND unithd\n\
    MACRO cell\n  SIZE 0.92 BY 2.72 ;\n  SITE unithd ;\nEND cell\nEND LIBRARY\n";

/// Rows in 2000 DBU per μm: steps of one site, no STEP, a vertical row and a lone site.
const ROWS_DEF: &str = "DESIGN rows ;\nUNITS DISTANCE MICRONS 2000 ;\n\
    ROW r0 unithd 0 0 N DO 10 BY 1 STEP 920 0 ;\n\
    ROW r1 unithd 0 5440 FS DO 4 BY 1 ;\n\
    ROW r2 unithd 20000 0 N DO 1 BY 3 STEP 0 5440 ;\n\
    ROW r3 unithd 30000 0 FS ;\nEND DESIGN\n";

#[test]
fn rows_repeat_lef_sites_or_fall_back_to_the_row_pitch() {
    let lef = load_lef(&[tmp("site.lef", SITE_LEF)]).unwrap();
    assert_eq!(lef.sites.len(), 1, "a macro's SITE is no definition");
    assert_eq!(lef.sites["unithd"], (0.46, 2.72));
    assert!(lef.macros.contains_key("cell"));

    let path = tmp("rows.def", ROWS_DEF);
    let layout = load_def(&path, Some(&lef), PdkPreset::Sky130).unwrap();
    assert_eq!(layer_names(&layout), ["rows"]);
    assert_eq!(z(&layout, "rows"), 2);
    assert_rects(
        &rects(&shapes(&layout, None), "rows"),
        &[
            [0.0, 0.0, 4.6, 2.72],
            [0.0, 2.72, 1.84, 5.44],
            [10.0, 0.0, 10.46, 8.16],
            [15.0, 0.0, 15.46, 2.72],
        ],
    );

    // Without the site: rows as tall as the gap between them, as wide as
    // their repeat points reach.
    let bare = load_def(&path, None, PdkPreset::Sky130).unwrap();
    assert_rects(
        &rects(&shapes(&bare, None), "rows"),
        &[
            [0.0, 0.0, 4.14, 2.72],
            [0.0, 2.72, 0.0, 5.44],
            [10.0, 0.0, 10.0, 8.16],
            [15.0, 0.0, 15.0, 2.72],
        ],
    );
    // A lone row without a site is a 1 μm guide.
    let lone = load_text(
        "lone",
        "ROW r unithd 1000 2000 N DO 5 BY 1 STEP 460 0 ;\n",
        None,
    );
    assert_rects(
        &rects(&shapes(&lone, None), "rows"),
        &[[1.0, 2.0, 2.84, 3.0]],
    );
}

#[test]
fn special_wires_extend_each_end_by_its_own_value() {
    let wires = [
        (
            "both_omitted",
            "( 0 1000 ) ( 10000 1000 )",
            [-0.24, 0.76, 10.24, 1.24],
        ),
        (
            "both_zero",
            "( 0 1000 0 ) ( 10000 1000 0 )",
            [0.0, 0.76, 10.0, 1.24],
        ),
        (
            "one_given",
            "( 0 1000 200 ) ( 10000 1000 )",
            [-0.2, 0.76, 10.0, 1.24],
        ),
        (
            "positive",
            "( 0 1000 100 ) ( 10000 1000 300 )",
            [-0.1, 0.76, 10.3, 1.24],
        ),
        (
            "reverse",
            "( 10000 1000 100 ) ( 0 1000 300 )",
            [-0.3, 0.76, 10.1, 1.24],
        ),
        (
            "up",
            "( 0 0 100 ) ( 0 10000 300 )",
            [-0.24, -0.1, 0.24, 10.3],
        ),
        (
            "down",
            "( 0 10000 100 ) ( 0 0 300 )",
            [-0.24, -0.3, 0.24, 10.1],
        ),
        // `*` repeats the coordinate, not the extension.
        (
            "star",
            "( 0 1000 100 ) ( 10000 * )",
            [-0.1, 0.76, 10.0, 1.24],
        ),
        // NEW starts a wire without the extension before it.
        (
            "new",
            "( 0 1000 100 ) NEW met1 480 ( 0 3000 ) ( 10000 3000 )",
            [-0.24, 2.76, 10.24, 3.24],
        ),
    ];
    let mut body = format!("SPECIALNETS {} ;\n", wires.len() + 1);
    for (name, pts, _) in &wires {
        body.push_str(&format!(
            "- {name} + ROUTED met1 480 + SHAPE STRIPE {pts} ;\n"
        ));
    }
    body.push_str("- via_only + ROUTED met1 0 ( 0 0 ) ( 10000 0 ) via1 ;\nEND SPECIALNETS\n");
    body.push_str(
        "NETS 2 ;\n- given + ROUTED met1 ( 0 0 50 ) ( 1000 0 ) ;\n\
         - plain + ROUTED met1 ( 0 0 ) ( 1000 0 ) ;\nEND NETS\n",
    );
    let layout = load_text("ext", &body, None);
    for (name, _, want) in wires {
        assert_rects(&rects(&net_shapes(&layout, name), "met1"), &[want]);
    }
    // Width 0 only places its via (Sky130 calls via1 `via`).
    let via_only = net_shapes(&layout, "via_only");
    assert!(rects(&via_only, "met1").is_empty(), "{via_only:?}");
    assert_eq!(
        markers(&via_only),
        [("via".to_string(), Point::new(10.0, 0.0))]
    );

    // Regular wiring: an omitted end goes half the width past its point.
    let given = net_shapes(&layout, "given");
    assert_rects(&rects(&given, "met1"), &[[-0.05, -0.1, 1.1, 0.1]]);
    assert_rects(
        &rects(&net_shapes(&layout, "plain"), "met1"),
        &[[-0.1, -0.1, 1.1, 0.1]],
    );
}

#[test]
fn escaped_names_stay_distinct_nets_and_labels_read_escapes_once() {
    let layout = load_text(
        "names",
        "COMPONENTS 1 ;\n- a\\\\b blk + PLACED ( 0 0 ) N ;\nEND COMPONENTS\n\
         PINS 2 ;\n\
         - p1 + NET a\\[0\\] + LAYER met1 ( 0 0 ) ( 100 100 ) + PLACED ( 0 1000 ) N ;\n\
         - p2 + NET u_alu\\/y + LAYER met1 ( 0 0 ) ( 100 100 ) + PLACED ( 0 3000 ) N ;\n\
         END PINS\nNETS 4 ;\n\
         - a[0] + ROUTED met1 ( 0 0 ) ( 1000 0 ) ;\n\
         - a\\[0\\] ( PIN p1 ) + ROUTED met1 ( 0 1000 ) ( 1000 1000 ) ;\n\
         - u_alu/y + ROUTED met1 ( 0 2000 ) ( 1000 2000 ) ;\n\
         - u_alu\\/y ( PIN p2 ) + ROUTED met1 ( 0 3000 ) ( 1000 3000 ) ;\n\
         END NETS\n",
        None,
    );
    let names: Vec<&str> = layout.nets.iter().map(|n| n.net_name.as_str()).collect();
    assert_eq!(names, [r"a\[0\]", r"u_alu\/y", "a[0]", "u_alu/y"]);
    // A pin joins the net of its raw name only.
    let bit = net_shapes(&layout, r"a\[0\]");
    assert_eq!(rects(&bit, "met1").len(), 2);
    assert_eq!(labels(&bit), ["p1"]);
    assert_eq!(rects(&net_shapes(&layout, "a[0]"), "met1").len(), 1);

    // `\\\\` is one escaped backslash: the raw name keeps both, the label one.
    let c = &layout.components[0];
    assert_eq!(c.inst_name, r"a\\b");
    let shown = labels(&shapes(&layout, Some(PhysRef::Component(c.id))));
    assert_eq!(shown, [r"a\b"]);

    // Only the unescaped divider is a hierarchy boundary.
    let design = alu_design();
    let top = design.find_module("alu_top").unwrap();
    let core = design.find_module("alu_core").unwrap();
    let map = CrossProbeMap::build(&design, top, &layout);
    let y = DesignRef::Net(core, design.module(core).find_net("y").unwrap());
    assert_eq!(map.resolve(PhysRef::Net(net_id(&layout, "u_alu/y"))), y);
    let escaped = net_id(&layout, r"u_alu\/y");
    assert_eq!(
        map.resolve(PhysRef::Net(escaped)),
        DesignRef::PhysicalNet(escaped)
    );
}
