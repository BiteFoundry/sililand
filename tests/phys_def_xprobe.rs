use std::fs;
use std::path::{Path, PathBuf};

use sililand::ir::{DesignRef, InstanceId, ModuleId};
use sililand::phys::{
    Affine2d, CrossProbeMap, LefLibrary, PdkPreset, PhysComponentMeta, PhysGeom, PhysNetMeta,
    PhysRef, PhysicalLayout, load_def, load_def_unindexed, load_lef, world_aabb_to_chip,
};
use sililand::scene::{Aabb, Anchor, LayerId, Point, SceneItem};
use sililand::verilog::{ParseOptions, parse_verilog};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn alu_lef() -> LefLibrary {
    load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap()
}

fn alu_def(lef: Option<&LefLibrary>) -> PhysicalLayout {
    load_def(&fixture("layout/alu_sky130.def"), lef, PdkPreset::Sky130).unwrap()
}

fn assert_aabb(actual: Aabb, expected: [f64; 4]) {
    let got = [actual.min_x, actual.min_y, actual.max_x, actual.max_y];
    assert!(
        got.iter().zip(expected).all(|(g, e)| (g - e).abs() < 1e-9),
        "got {got:?}, expected {expected:?}"
    );
}

fn assert_point(actual: Point, x: f64, y: f64) {
    assert!(
        (actual.x - x).abs() < 1e-9 && (actual.y - y).abs() < 1e-9,
        "got {actual:?}, expected ({x}, {y})"
    );
}

fn component<'l>(layout: &'l PhysicalLayout, name: &str) -> &'l PhysComponentMeta {
    layout
        .components
        .iter()
        .find(|c| c.inst_name == name)
        .unwrap_or_else(|| panic!("component {name} missing"))
}

fn net<'l>(layout: &'l PhysicalLayout, name: &str) -> &'l PhysNetMeta {
    layout
        .nets
        .iter()
        .find(|n| n.net_name == name)
        .unwrap_or_else(|| panic!("net {name} missing"))
}

/// Shapes tagged with `r` in top-cell coordinates, as (layer name, geometry):
/// the top cell's own, then those of the macro cells it places, which take
/// the id of the component placing them.
fn tagged(layout: &PhysicalLayout, r: Option<PhysRef>) -> Vec<(&str, PhysGeom)> {
    let name = |id: LayerId| {
        let layer = layout.layers.iter().find(|l| l.id == id).unwrap();
        layer.name.as_str()
    };
    let top = &layout.cells[layout.top_cell];
    let own = top
        .shapes
        .iter()
        .filter(|s| s.ref_id == r)
        .map(|s| (name(s.layer), s.geom.clone()));
    let placed = top.refs.iter().flat_map(|c| {
        let xf = Affine2d::from_gds(c.origin, c.angle_deg, c.reflect_x, c.mag);
        let comp = c.comp_id.map(PhysRef::Component);
        layout.cells[c.cell_idx]
            .shapes
            .iter()
            .filter(move |s| s.ref_id.or(comp) == r)
            .map(move |s| (name(s.layer), place(&s.geom, xf)))
    });
    own.chain(placed).collect()
}

fn place(g: &PhysGeom, xf: Affine2d) -> PhysGeom {
    match g {
        PhysGeom::Rect(b) => PhysGeom::Rect(xf.apply_aabb(*b)),
        PhysGeom::Polygon(pts) => PhysGeom::polygon(pts.iter().map(|&p| xf.apply(p)).collect()),
        PhysGeom::Via(p) => PhysGeom::Via(xf.apply(*p)),
        PhysGeom::Label(l) => PhysGeom::label(xf.apply(l.pos), l.text.clone(), l.anchor),
        // DEF repeats nothing.
        PhysGeom::Repeated(r) => place(&r.geom, xf),
    }
}

fn rects(shapes: &[(&str, PhysGeom)], layer: &str) -> Vec<Aabb> {
    shapes
        .iter()
        .filter_map(|(l, g)| match g {
            PhysGeom::Rect(r) if *l == layer => Some(*r),
            _ => None,
        })
        .collect()
}

fn vias(shapes: &[(&str, PhysGeom)]) -> Vec<(String, Point)> {
    shapes
        .iter()
        .filter_map(|(l, g)| match g {
            PhysGeom::Via(p) => Some((l.to_string(), *p)),
            _ => None,
        })
        .collect()
}

fn labels(shapes: &[(&str, PhysGeom)]) -> Vec<(String, Point, Anchor)> {
    shapes
        .iter()
        .filter_map(|(_, g)| match g {
            PhysGeom::Label(l) => Some((l.text.to_string(), l.pos, l.anchor)),
            _ => None,
        })
        .collect()
}

#[test]
fn lef_reads_macro_sizes_pins_and_obstructions() {
    let lib = alu_lef();
    assert_eq!(lib.macros.len(), 3);

    let dec = &lib.macros["decoder"];
    assert_eq!((dec.width, dec.height), (12.0, 8.0));
    let pins: Vec<&str> = dec.pins.iter().map(|(p, _, _)| p.as_str()).collect();
    assert_eq!(pins, ["instr", "alu_op", "rs1", "rs2", "rd"]);
    assert!(dec.pins.iter().all(|(_, l, _)| l == "met1"));
    assert_aabb(dec.pins[1].2, [11.4, 1.0, 12.0, 2.0]);
    assert_eq!(dec.obs.len(), 1);
    assert_eq!(dec.obs[0].0, "li1");
    assert_aabb(dec.obs[0].1, [1.0, 1.0, 11.0, 7.0]);

    let rf = &lib.macros["regfile"];
    assert_eq!((rf.width, rf.height), (16.0, 12.0));
    let wdata = rf.pins.iter().find(|(p, _, _)| p == "wdata").unwrap();
    assert_eq!(wdata.1, "met2");
    assert_aabb(wdata.2, [7.0, 11.4, 9.0, 12.0]);
    assert_eq!(rf.obs[0].0, "poly");

    let alu = &lib.macros["alu_core"];
    assert_eq!((alu.width, alu.height), (14.0, 10.0));
    assert_eq!(alu.pins.len(), 5);
    assert!(alu.obs.is_empty());
}

#[test]
fn def_with_lef_draws_components_pins_and_routing() {
    let layout = alu_def(Some(&alu_lef()));
    assert_eq!(layout.title, "alu_top");
    // One shared cell per placed macro, then the top cell placing each once.
    assert_eq!(layout.cells.len(), 4);
    assert_eq!(layout.cells[layout.top_cell].refs.len(), 3);
    // Die (0..80, 0..50) widened by the I/O pins that straddle its left and right edges.
    assert_aabb(layout.bounds, [-0.5, -50.0, 80.5, 0.0]);
    assert_eq!(
        rects(&tagged(&layout, None), "prBoundary"),
        [Aabb::new(0.0, 0.0, 80.0, 50.0)]
    );

    // Components: exact LEF outlines at their placement points.
    let names: Vec<&str> = layout
        .components
        .iter()
        .map(|c| c.inst_name.as_str())
        .collect();
    assert_eq!(names, ["u_dec", "u_rf", "u_alu"]);
    for (name, macro_name, chip) in [
        ("u_dec", "decoder", [6.0, 18.0, 18.0, 26.0]),
        ("u_rf", "regfile", [28.0, 16.0, 44.0, 28.0]),
        ("u_alu", "alu_core", [56.0, 17.0, 70.0, 27.0]),
    ] {
        let c = component(&layout, name);
        assert_eq!(c.macro_name, macro_name);
        assert!(c.has_lef_size);
        assert_eq!(c.orient, "N");
        assert_point(c.origin_um, chip[0], chip[1]);
        assert_aabb(world_aabb_to_chip(c.bbox), chip);
        let shapes = tagged(&layout, Some(PhysRef::Component(c.id)));
        assert_eq!(rects(&shapes, "prBoundary").len(), 1);
        assert_aabb(rects(&shapes, "prBoundary")[0], chip);
        let label = &labels(&shapes)[0];
        assert_eq!(label.0, name);
        assert_eq!(label.2, Anchor::Center);
    }
    let dec = tagged(&layout, Some(PhysRef::Component(0)));
    assert_eq!(rects(&dec, "met1").len(), 5);
    assert_aabb(rects(&dec, "li1")[0], [7.0, 19.0, 17.0, 25.0]);
    let rf = tagged(&layout, Some(PhysRef::Component(1)));
    assert_aabb(rects(&rf, "met2")[0], [35.0, 27.4, 37.0, 28.0]);
    assert_aabb(rects(&rf, "poly")[0], [30.0, 18.0, 42.0, 26.0]);

    // PINS: a met1 rect and a name label on each I/O net.
    for (pin, x, y) in [
        ("clk", 0.0, 10.0),
        ("instr", 0.0, 22.0),
        ("result_out", 80.0, 22.0),
        ("zero_flag", 80.0, 25.5),
    ] {
        let shapes = tagged(&layout, Some(PhysRef::Net(net(&layout, pin).id)));
        let pin_rect = rects(&shapes, "met1")
            .into_iter()
            .find(|r| r.width() == 1.0 && r.height() == 1.0)
            .unwrap_or_else(|| panic!("pin rect for {pin}"));
        assert_aabb(pin_rect, [x - 0.5, y - 0.5, x + 0.5, y + 0.5]);
        assert!(labels(&shapes).iter().any(|l| l.0 == pin));
    }

    // SPECIALNETS: 1.2 μm met4 straps.
    for (name, y) in [("VDD", 46.0), ("VSS", 4.0)] {
        let shapes = tagged(&layout, Some(PhysRef::Net(net(&layout, name).id)));
        assert_eq!(shapes.len(), 1);
        let strap = rects(&shapes, "met4")[0];
        assert_aabb(strap, [1.4, y - 0.6, 78.6, y + 0.6]);
        assert!((strap.height() - 1.2).abs() < 1e-9);
    }

    // NETS: every routed net has 0.2 μm wires and a world bbox.
    assert_eq!(layout.nets.len(), 12);
    let routed = [
        "clk",
        "instr",
        "alu_op",
        "rs1",
        "rs2",
        "op_a",
        "op_b",
        "alu_result[0]",
        "zero_flag",
    ];
    for name in routed.into_iter().chain(["VDD", "VSS"]) {
        let n = net(&layout, name);
        assert!(n.bbox.is_some_and(|b| b.width() > 0.0), "{name} bbox");
    }
    for name in routed {
        let shapes = tagged(&layout, Some(PhysRef::Net(net(&layout, name).id)));
        let wires = rects(&shapes, "met1");
        assert!(
            wires.iter().any(|r| (r.height() - 0.2).abs() < 1e-9),
            "{name} wires {wires:?}"
        );
    }
    let alu_op = tagged(&layout, Some(PhysRef::Net(net(&layout, "alu_op").id)));
    assert_aabb(rects(&alu_op, "met3")[0], [21.9, 11.9, 52.1, 12.1]);
    assert_aabb(rects(&alu_op, "met2")[0], [21.9, 11.9, 22.1, 19.6]);
    assert_aabb(
        net(&layout, "alu_op").bbox.unwrap(),
        [17.9, -19.6, 56.1, -11.9],
    );
    assert_aabb(
        net(&layout, "alu_result[0]").bbox.unwrap(),
        [35.9, -36.1, 80.1, -21.9],
    );
    // The pin rect joins the routed wires in the clk net bbox.
    assert_aabb(net(&layout, "clk").bbox.unwrap(), [-0.5, -17.6, 28.1, -9.5]);

    // Vias sit at the point where the wire changes layer.
    let net_vias = |name: &str| vias(&tagged(&layout, Some(PhysRef::Net(net(&layout, name).id))));
    let expect = |v: Vec<(String, Point)>, want: &[(&str, f64, f64)]| {
        assert_eq!(v.len(), want.len(), "{v:?}");
        for ((l, p), (wl, x, y)) in v.iter().zip(want) {
            assert_eq!(l, wl);
            assert_point(*p, *x, *y);
        }
    };
    expect(net_vias("clk"), &[("via", 28.0, 10.0)]);
    expect(
        net_vias("alu_op"),
        &[
            ("via", 22.0, 19.5),
            ("via2", 22.0, 12.0),
            ("via2", 52.0, 12.0),
            ("via", 52.0, 18.5),
        ],
    );
    expect(
        net_vias("alu_result[0]"),
        &[("via2", 72.0, 36.0), ("via2", 36.0, 36.0)],
    );
    let all_vias = layout.cells[layout.top_cell]
        .shapes
        .iter()
        .filter(|s| matches!(s.geom, PhysGeom::Via(_)))
        .count();
    assert_eq!(all_vias, 7);
}

#[test]
fn def_without_lef_marks_placements_without_inventing_cell_boxes() {
    let bare = alu_def(None);
    let with_lef = alu_def(Some(&alu_lef()));
    assert_eq!(bare.components.len(), 3);
    for (c, (x, y)) in bare
        .components
        .iter()
        .zip([(6.0, 18.0), (28.0, 16.0), (56.0, 17.0)])
    {
        assert!(!c.has_lef_size);
        assert_point(c.origin_um, x, y);
        assert_aabb(world_aabb_to_chip(c.bbox), [x, y, x, y]);
        let shapes = tagged(&bare, Some(PhysRef::Component(c.id)));
        assert_eq!(shapes.len(), 2, "{shapes:?}");
        assert!(
            shapes.iter().all(|(_, g)| !matches!(g, PhysGeom::Rect(_))),
            "no fabricated cell box: {shapes:?}"
        );
        assert_eq!(
            vias(&shapes),
            [("prBoundary".to_string(), Point::new(x, y))]
        );
        assert_eq!(
            labels(&shapes),
            [(c.inst_name.to_string(), Point::new(x, y), Anchor::Left)]
        );
    }
    // Pins, wires and vias do not depend on the LEF.
    assert_eq!(bare.nets, with_lef.nets);
    for n in &bare.nets {
        let r = Some(PhysRef::Net(n.id));
        assert_eq!(tagged(&bare, r), tagged(&with_lef, r), "{}", n.net_name);
    }
    assert!(
        !rects(
            &tagged(&bare, Some(PhysRef::Net(net(&bare, "op_a").id))),
            "met1"
        )
        .is_empty()
    );
    assert_aabb(bare.bounds, [-0.5, -50.0, 80.5, 0.0]);
}

#[test]
fn def_applies_all_eight_orientations_in_chip_coordinates() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("phys_def_xprobe");
    fs::create_dir_all(&dir).unwrap();
    let lef_path = dir.join("orient.lef");
    fs::write(
        &lef_path,
        "MACRO blk\n  SIZE 12 BY 8 ;\n  PIN p\n    PORT\n      LAYER met1 ;\n        RECT 11.4 1 12 2 ;\n    END\n  END p\nEND blk\nEND LIBRARY\n",
    )
    .unwrap();
    // Outline and pin for a 12 x 8 μm macro placed at (6, 18) μm.
    let cases = [
        ("N", [6.0, 18.0, 18.0, 26.0], [17.4, 19.0, 18.0, 20.0]),
        ("S", [6.0, 18.0, 18.0, 26.0], [6.0, 24.0, 6.6, 25.0]),
        ("FN", [6.0, 18.0, 18.0, 26.0], [6.0, 19.0, 6.6, 20.0]),
        ("FS", [6.0, 18.0, 18.0, 26.0], [17.4, 24.0, 18.0, 25.0]),
        ("W", [6.0, 18.0, 14.0, 30.0], [12.0, 29.4, 13.0, 30.0]),
        ("E", [6.0, 18.0, 14.0, 30.0], [7.0, 18.0, 8.0, 18.6]),
        ("FW", [6.0, 18.0, 14.0, 30.0], [7.0, 29.4, 8.0, 30.0]),
        ("FE", [6.0, 18.0, 14.0, 30.0], [12.0, 18.0, 13.0, 18.6]),
    ];
    let mut def = String::from(
        "# orientation fixture\nDESIGN orient ;\nUNITS DISTANCE MICRONS 2000 ;\n\
         DIEAREA ( 0 0 ) ( 80000 0 ) ( 80000 40000 ) ( 40000 40000 ) ( 40000 80000 ) ( 0 80000 ) ;\n\
         COMPONENTS 9 ;\n",
    );
    for (o, _, _) in &cases {
        def.push_str(&format!(
            "  - c_{o} blk + PLACED ( 12000 36000 ) {o} ; # {o}\n"
        ));
    }
    def.push_str("  - c_ghost nolef + FIXED ( 2000 4000 ) FS ;\nEND COMPONENTS\nEND DESIGN\n");
    let def_path = dir.join("orient.def");
    fs::write(&def_path, def).unwrap();

    let lef = load_lef(&[lef_path]).unwrap();
    let layout = load_def(&def_path, Some(&lef), PdkPreset::Generic).unwrap();
    assert_eq!(layout.title, "orient");
    for (o, outline, pin) in cases {
        let c = component(&layout, &format!("c_{o}"));
        assert!(c.has_lef_size);
        assert_eq!(c.orient, o);
        assert_point(c.origin_um, 6.0, 18.0);
        assert_aabb(world_aabb_to_chip(c.bbox), outline);
        let shapes = tagged(&layout, Some(PhysRef::Component(c.id)));
        assert_aabb(rects(&shapes, "prBoundary")[0], outline);
        // Under Generic preset, LEF `met1` resolves to canonical layer `metal1`.
        let pins = rects(&shapes, "metal1");
        assert_eq!(pins.len(), 1, "{o}");
        assert_aabb(pins[0], pin);
    }

    // A macro missing from the LEF falls back to the origin marker.
    let ghost = component(&layout, "c_ghost");
    assert!(!ghost.has_lef_size);
    assert_point(ghost.origin_um, 1.0, 2.0);
    assert_eq!(ghost.orient, "FS");

    // A multi-point DIEAREA is kept as a polygon.
    let die: Vec<PhysGeom> = tagged(&layout, None).into_iter().map(|(_, g)| g).collect();
    let PhysGeom::Polygon(pts) = &die[0] else {
        panic!("die {die:?}")
    };
    let want = [(0, 0), (40, 0), (40, 20), (20, 20), (20, 40), (0, 40)];
    assert_eq!(pts.len(), want.len());
    for (p, (x, y)) in pts.iter().zip(want) {
        assert_point(*p, x as f64, y as f64);
    }
}

#[test]
fn def_index_draws_what_the_unindexed_export_does_with_and_without_lef() {
    // 70 placements: past the 64 references a cell scans before it indexes them.
    let mut def = String::from(
        "DESIGN many ;\nUNITS DISTANCE MICRONS 1000 ;\nDIEAREA ( 0 0 ) ( 400000 400000 ) ;\nCOMPONENTS 70 ;\n",
    );
    let (macros, orients) = (
        ["decoder", "regfile", "alu_core"],
        ["N", "W", "S", "E", "FN", "FS", "FW", "FE"],
    );
    for i in 0..70 {
        def.push_str(&format!(
            "  - u{i} {} + PLACED ( {} {} ) {} ;\n",
            macros[i % 3],
            i % 10 * 30_000,
            i / 10 * 30_000,
            orients[i % 8]
        ));
    }
    def.push_str("END COMPONENTS\nEND DESIGN\n");
    let path = tmp_dir().join("many.def");
    fs::write(&path, def).unwrap();
    let lef = alu_lef();
    let sorted = |items: &[SceneItem]| {
        let mut v: Vec<String> = items.iter().map(|i| format!("{i:?}")).collect();
        v.sort();
        v
    };
    for lef in [None, Some(&lef)] {
        let indexed = load_def(&path, lef, PdkPreset::Sky130).unwrap();
        let unindexed = load_def_unindexed(&path, lef, PdkPreset::Sky130).unwrap();
        assert_eq!(indexed.cells.len(), if lef.is_some() { 4 } else { 1 });
        assert!(
            indexed
                .cells
                .iter()
                .all(|c| c.shape_tree.size() == c.shapes.len())
        );
        assert!(unindexed.cells.iter().all(|c| c.shape_tree.size() == 0));
        let export = unindexed.export_scene(None).unwrap().items;
        assert_eq!(export, indexed.export_scene(None).unwrap().items);
        // Placements export in DEF order.
        let mut order: Vec<u32> = export
            .iter()
            .filter_map(|i| match i.design_ref {
                Some(DesignRef::PhysicalCell(id)) => Some(id),
                _ => None,
            })
            .collect();
        order.dedup();
        let want: Vec<u32> = (0..70).collect();
        assert!(order.chunks(70).all(|c| c == want), "{order:?}");
        // The whole chip at full detail draws the same items.
        let view = indexed.query_viewport(indexed.bounds, 100.0, None, None);
        assert_eq!(sorted(&view.items), sorted(&export));
    }
}

#[test]
fn def_reports_unknown_orientation_and_missing_file() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("phys_def_xprobe");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bad_orient.def");
    fs::write(
        &path,
        "DESIGN bad ;\nCOMPONENTS 1 ;\n - u1 blk + PLACED ( 0 0 ) R90 ;\nEND COMPONENTS\nEND DESIGN\n",
    )
    .unwrap();
    let err = format!(
        "{:#}",
        load_def(&path, None, PdkPreset::Sky130).unwrap_err()
    );
    assert!(
        err.contains("bad_orient.def") && err.contains("R90"),
        "{err}"
    );

    let missing = dir.join("missing.lef");
    let err = format!("{:#}", load_lef(&[missing]).unwrap_err());
    assert!(err.contains("missing.lef"), "{err}");
}

fn alu_design() -> sililand::ir::Design {
    parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..ParseOptions::default()
    })
    .unwrap()
}

#[test]
fn cross_probe_maps_alu_top_both_ways() {
    let design = alu_design();
    let top_id = design.find_module("alu_top").unwrap();
    let top = design.module(top_id);
    let layout = alu_def(Some(&alu_lef()));
    let map = CrossProbeMap::build(&design, top_id, &layout);
    assert_eq!(map.module_id, Some(top_id));

    let comp = |name: &str| PhysRef::Component(component(&layout, name).id);
    let pnet = |name: &str| PhysRef::Net(net(&layout, name).id);
    let inst = |name: &str| {
        DesignRef::Instance(
            top_id,
            top.instances.iter().find(|i| i.name == name).unwrap().id,
        )
    };
    let rnet = |name: &str| DesignRef::Net(top_id, top.find_net(name).unwrap());

    for name in ["u_dec", "u_rf", "u_alu"] {
        assert_eq!(map.resolve(comp(name)), inst(name));
        assert_eq!(map.phys_matches(inst(name)), [comp(name)]);
    }
    assert_eq!(map.resolve(pnet("alu_result[0]")), rnet("alu_result"));
    assert_eq!(
        map.phys_matches(rnet("alu_result")),
        [pnet("alu_result[0]")]
    );
    for name in [
        "op_a",
        "op_b",
        "alu_op",
        "clk",
        "instr",
        "zero_flag",
        "rs1",
        "rs2",
        "result_out",
    ] {
        assert_eq!(map.resolve(pnet(name)), rnet(name), "{name}");
        assert_eq!(map.phys_matches(rnet(name)), [pnet(name)], "{name}");
    }
    // Selecting a port pin in the schematic finds its routed net.
    let port = DesignRef::Port(top_id, top.find_port("zero_flag").unwrap());
    assert_eq!(map.phys_matches(port), [pnet("zero_flag")]);
    // Power straps have no RTL counterpart.
    for name in ["VDD", "VSS"] {
        let id = net(&layout, name).id;
        assert_eq!(map.resolve(PhysRef::Net(id)), DesignRef::PhysicalNet(id));
    }
    assert_eq!(map.phys_len(), 3 + 10);
}

#[test]
fn cross_probe_map_insert_overwrites_and_resolves_sparse_ids() {
    let (a, b) = (
        DesignRef::Instance(ModuleId(0), InstanceId(1)),
        DesignRef::Instance(ModuleId(0), InstanceId(2)),
    );
    let mut map = CrossProbeMap::default();
    map.insert_phys(PhysRef::Component(5), a);
    map.insert_phys(PhysRef::Net(9), b);
    assert_eq!(map.phys_len(), 2);
    // Replacing a match does not count it twice, and moves it in reverse too.
    map.insert_phys(PhysRef::Component(5), b);
    map.insert_phys(PhysRef::Component(5), b);
    assert_eq!(map.phys_len(), 2);
    assert_eq!(map.resolve(PhysRef::Component(5)), b);
    assert_eq!(map.resolve(PhysRef::Net(9)), b);
    assert!(map.phys_matches(a).is_empty());
    assert_eq!(
        map.phys_matches(b),
        [PhysRef::Net(9), PhysRef::Component(5)]
    );
    // Ids before, between and past the matched ones resolve to themselves.
    for id in [0, 4, 6, 9, 1000] {
        if id != 9 {
            assert_eq!(
                map.resolve(PhysRef::Net(id)),
                DesignRef::PhysicalNet(id),
                "{id}"
            );
        }
        if id != 5 {
            assert_eq!(
                map.resolve(PhysRef::Component(id)),
                DesignRef::PhysicalCell(id),
                "{id}"
            );
        }
    }
}

#[test]
fn cross_probe_matches_suffixes_and_bus_bits_only_when_unambiguous() {
    let design = alu_design();
    let top_id = design.find_module("alu_top").unwrap();
    let top = design.module(top_id);
    let mut layout = alu_def(Some(&alu_lef()));
    layout.components[0].inst_name = "core/u_dec".into();
    layout.components[1].inst_name = "\\u_rf".into();
    layout.components[2].inst_name = "blk_a/u_alu".into();
    let blk_b = add_comp(&mut layout, "blk_b/u_alu");
    let shadow = add_comp(&mut layout, "core/u_rf");
    for name in ["alu_result\\[1\\]", "ghost[0]"] {
        let id = layout.nets.len() as u32;
        layout.nets.push(PhysNetMeta {
            id,
            net_name: name.into(),
            bbox: None,
            pins: Vec::new(),
        });
    }
    let map = CrossProbeMap::build(&design, top_id, &layout);

    let inst = |name: &str| {
        DesignRef::Instance(
            top_id,
            top.instances.iter().find(|i| i.name == name).unwrap().id,
        )
    };
    // Unique hierarchical suffix and escaped exact name.
    assert_eq!(map.resolve(PhysRef::Component(0)), inst("u_dec"));
    assert_eq!(map.resolve(PhysRef::Component(1)), inst("u_rf"));
    assert_eq!(map.phys_matches(inst("u_rf")), [PhysRef::Component(1)]);
    // Two components claim u_alu by suffix: neither is guessed.
    assert_eq!(
        map.resolve(PhysRef::Component(2)),
        DesignRef::PhysicalCell(2)
    );
    assert_eq!(
        map.resolve(PhysRef::Component(blk_b)),
        DesignRef::PhysicalCell(blk_b)
    );
    assert!(map.phys_matches(inst("u_alu")).is_empty());
    // An escaped divider is part of the name, not a hierarchy boundary.
    let escaped = add_comp(&mut layout, "u_dec\\/x");
    let map = CrossProbeMap::build(&design, top_id, &layout);
    assert_eq!(
        map.resolve(PhysRef::Component(escaped)),
        DesignRef::PhysicalCell(escaped)
    );
    // u_rf is already matched exactly, so a suffix claim on it stays physical.
    assert_eq!(
        map.resolve(PhysRef::Component(shadow)),
        DesignRef::PhysicalCell(shadow)
    );

    // Every bit net of a bus maps to the RTL bus; unknown buses stay physical.
    let bus = DesignRef::Net(top_id, top.find_net("alu_result").unwrap());
    let bit0 = net(&layout, "alu_result[0]").id;
    let bit1 = net(&layout, "alu_result\\[1\\]").id;
    assert_eq!(map.resolve(PhysRef::Net(bit1)), bus);
    assert_eq!(
        map.phys_matches(bus),
        [PhysRef::Net(bit0), PhysRef::Net(bit1)]
    );
    let ghost = net(&layout, "ghost[0]").id;
    assert_eq!(
        map.resolve(PhysRef::Net(ghost)),
        DesignRef::PhysicalNet(ghost)
    );
}

#[test]
fn cross_probe_maps_cells_under_an_instance_to_its_first_segment() {
    let design = alu_design();
    let top_id = design.find_module("alu_top").unwrap();
    let top = design.module(top_id);
    let inst = |name: &str| {
        DesignRef::Instance(
            top_id,
            top.instances.iter().find(|i| i.name == name).unwrap().id,
        )
    };
    let mut layout = alu_def(Some(&alu_lef()));
    // Flattened cells of u_alu, one placed where u_dec is; the old u_dec block
    // now names a cell under u_dec.
    layout.components[2].inst_name = "u_alu/_0042_".into();
    let cell = add_comp(&mut layout, "u_alu/_0043_");
    layout.components[0].inst_name = "u_dec/u_alu".into();
    let map = CrossProbeMap::build(&design, top_id, &layout);

    assert_eq!(map.resolve(PhysRef::Component(0)), inst("u_dec"));
    assert_eq!(map.resolve(PhysRef::Component(1)), inst("u_rf"));
    for id in [2, cell] {
        assert_eq!(map.resolve(PhysRef::Component(id)), inst("u_alu"));
    }
    assert_eq!(
        map.phys_matches(inst("u_alu")),
        [PhysRef::Component(2), PhysRef::Component(cell)]
    );
    let bbox = |id: u32| layout.component(id).unwrap().bbox;
    assert_eq!(
        layout.bounds_of(inst("u_alu"), Some(&map)),
        Some(bbox(2).union(bbox(cell)))
    );
    assert_eq!(layout.bounds_of(inst("u_dec"), Some(&map)), Some(bbox(0)));
}

#[test]
fn def_divider_and_bus_bit_chars_set_how_names_split() {
    let alu = alu_def(None);
    assert_eq!((alu.divider_char, alu.bus_bit_chars), ('/', ('[', ']')));
    let layout = load_text(
        "dot_angle.def",
        "VERSION 5.8 ;\nDIVIDERCHAR \".\" ;\nBUSBITCHARS \"<>\" ;\nDESIGN alu_top ;\n\
         UNITS DISTANCE MICRONS 1000 ;\nCOMPONENTS 3 ;\n\
         - u_alu._0042_ blk + PLACED ( 1000 1000 ) N ;\n\
         - u_alu._0043_ blk + PLACED ( 9000 4000 ) N ;\n\
         - u_dec/u_alu blk + PLACED ( 0 0 ) N ;\nEND COMPONENTS\nNETS 3 ;\n\
         - alu_result<1> + ROUTED met1 ( 0 0 ) ( 1000 0 ) ;\n\
         - u_alu.y<0> + ROUTED met1 ( 0 1000 ) ( 1000 1000 ) ;\n\
         - op_a[2] + ROUTED met1 ( 0 2000 ) ( 1000 2000 ) ;\nEND NETS\nEND DESIGN\n",
    )
    .unwrap();
    assert_eq!(
        (layout.divider_char, layout.bus_bit_chars),
        ('.', ('<', '>'))
    );

    let design = alu_design();
    let top_id = design.find_module("alu_top").unwrap();
    let top = design.module(top_id);
    let alu_id = design.find_module("alu_core").unwrap();
    let u_alu = top.instances.iter().find(|i| i.name == "u_alu").unwrap().id;
    let map = CrossProbeMap::build(&design, top_id, &layout);
    let pnet = |name: &str| PhysRef::Net(net(&layout, name).id);
    for id in [0, 1] {
        assert_eq!(
            map.resolve(PhysRef::Component(id)),
            DesignRef::Instance(top_id, u_alu)
        );
    }
    // `/` is no divider here.
    assert_eq!(
        map.resolve(PhysRef::Component(2)),
        DesignRef::PhysicalCell(2)
    );
    assert_eq!(
        map.resolve(pnet("alu_result<1>")),
        DesignRef::Net(top_id, top.find_net("alu_result").unwrap())
    );
    assert_eq!(
        map.resolve(pnet("u_alu.y<0>")),
        DesignRef::Net(alu_id, design.module(alu_id).find_net("y").unwrap())
    );
    // `[2]` is no bus bit here.
    let op_a = net(&layout, "op_a[2]").id;
    assert_eq!(
        map.resolve(PhysRef::Net(op_a)),
        DesignRef::PhysicalNet(op_a)
    );
}

/// The physical nets of `layout` replaced by unrouted nets named `names`.
fn with_nets(mut layout: PhysicalLayout, names: &[&str]) -> PhysicalLayout {
    layout.nets = (0..)
        .zip(names)
        .map(|(id, name)| PhysNetMeta {
            id,
            net_name: (*name).into(),
            bbox: None,
            pins: Vec::new(),
        })
        .collect();
    layout
}

/// What each net of `names` resolves to under `top`.
fn resolve_nets(design: &sililand::ir::Design, top: &str, names: &[&str]) -> Vec<DesignRef> {
    let layout = with_nets(alu_def(None), names);
    let map = CrossProbeMap::build(design, design.find_module(top).unwrap(), &layout);
    (0..names.len() as u32)
        .map(|id| map.resolve(PhysRef::Net(id)))
        .collect()
}

fn rtl_net(design: &sililand::ir::Design, module: &str, net: &str) -> DesignRef {
    let id = design.find_module(module).unwrap();
    DesignRef::Net(id, design.module(id).find_net(net).unwrap())
}

#[test]
fn cross_probe_follows_hierarchical_nets_into_their_module() {
    let alu = alu_design();
    let got = resolve_nets(
        &alu,
        "alu_top",
        &[
            "u_alu/y[0]",
            "u_alu/zero",
            "u_alu/nope[0]",
            "u_ghost/alu_result[0]",
        ],
    );
    assert_eq!(
        got,
        [
            rtl_net(&alu, "alu_core", "y"),
            rtl_net(&alu, "alu_core", "zero"),
            DesignRef::PhysicalNet(2),
            // No path falls back on the top net of the same name.
            DesignRef::PhysicalNet(3),
        ]
    );
    // A port net found through the hierarchy lists under its port too.
    let layout = with_nets(alu_def(None), &["u_alu/y[0]"]);
    let map = CrossProbeMap::build(&alu, alu.find_module("alu_top").unwrap(), &layout);
    let core = alu.find_module("alu_core").unwrap();
    let port = DesignRef::Port(core, alu.module(core).find_port("y").unwrap());
    assert_eq!(map.phys_matches(port), [PhysRef::Net(0)]);

    let rv = parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/04_rv32i_mini")],
        ..ParseOptions::default()
    })
    .unwrap();
    let got = resolve_nets(
        &rv,
        "rv32i_top",
        &[
            "u_core/u_ex/alu_y[3]",
            "u_core/alu_y[3]",
            "u_core/u_ex/u_alu/y[3]",
        ],
    );
    assert_eq!(
        got,
        [
            rtl_net(&rv, "ex_stage", "alu_y"),
            rtl_net(&rv, "cpu_core", "alu_y"),
            rtl_net(&rv, "rv_alu", "y"),
        ]
    );
}

const CARRY_RTL: &str = r"
module leaf (input a, output y);
    wire carry;
    assign carry = a;
    assign y = carry;
endmodule

module twice (input a, output y);
    wire carry;
    assign carry = a;
    assign y = carry;
endmodule

module xtop (input [1:0] a, output [2:0] y);
    wire [7:0] mem;
    wire \mem[3] ;
    wire carry;
    assign carry = a[0];
    assign \mem[3] = a[1];
    assign mem = {6'd0, a};
    leaf  gen (.a(a[0]), .y(y[0]));
    twice u_a (.a(\mem[3] ), .y(y[1]));
    twice u_b (.a(carry), .y(y[2]));
endmodule
";

#[test]
fn cross_probe_carry_nets_follow_one_path_and_most_specific_bus() {
    let path = tmp_dir().join("carry.v");
    fs::write(&path, CARRY_RTL).unwrap();
    let design = parse_verilog(&ParseOptions {
        paths: vec![path],
        ..ParseOptions::default()
    })
    .unwrap();
    let names = [
        "carry",
        "gen/carry",
        "u_missing/carry",
        // twice is instantiated twice: one RTL net would stand for both paths.
        "u_a/carry",
        "u_b/carry",
        "gen[3]/carry",
        "mem[3][0]",
        "mem[5][0]",
        "mem[i]",
        "mem[]",
    ];
    let got = resolve_nets(&design, "xtop", &names);
    let physical = DesignRef::PhysicalNet;
    let xtop = design.find_module("xtop").unwrap();
    let escaped_mem3 = design
        .module(xtop)
        .nets
        .iter()
        .find(|n| n.name.trim_start_matches('\\').trim() == "mem[3]")
        .unwrap_or_else(|| panic!("{:?}", design.module(xtop).nets));
    assert_eq!(
        got,
        [
            rtl_net(&design, "xtop", "carry"),
            rtl_net(&design, "leaf", "carry"),
            physical(2),
            physical(3),
            physical(4),
            physical(5),
            DesignRef::Net(xtop, escaped_mem3.id),
            rtl_net(&design, "xtop", "mem"),
            physical(8),
            physical(9),
        ]
    );
}

#[test]
fn cross_probe_overwrite_moves_net_and_port_entries_together() {
    let design = alu_design();
    let top_id = design.find_module("alu_top").unwrap();
    let top = design.module(top_id);
    let layout = alu_def(Some(&alu_lef()));
    let mut map = CrossProbeMap::build(&design, top_id, &layout);
    let pnet = |name: &str| PhysRef::Net(net(&layout, name).id);
    let rnet = |name: &str| DesignRef::Net(top_id, top.find_net(name).unwrap());
    let port = |name: &str| DesignRef::Port(top_id, top.find_port(name).unwrap());
    let len = map.phys_len();

    // The same pair again changes nothing.
    map.insert_phys(pnet("zero_flag"), rnet("zero_flag"));
    assert_eq!(map.phys_matches(rnet("zero_flag")), [pnet("zero_flag")]);
    assert_eq!(map.phys_matches(port("zero_flag")), [pnet("zero_flag")]);

    // Moving zero_flag onto result_out empties both of its old entries and
    // joins both of the new ones.
    map.insert_phys(pnet("zero_flag"), rnet("result_out"));
    assert_eq!(map.resolve(pnet("zero_flag")), rnet("result_out"));
    assert!(map.phys_matches(rnet("zero_flag")).is_empty());
    assert!(map.phys_matches(port("zero_flag")).is_empty());
    let both = [pnet("result_out"), pnet("zero_flag")];
    assert_eq!(map.phys_matches(rnet("result_out")), both);
    assert_eq!(map.phys_matches(port("result_out")), both);

    // Onto a net with no port, it leaves the port it had.
    map.insert_phys(pnet("zero_flag"), rnet("alu_result"));
    assert_eq!(map.phys_matches(rnet("result_out")), [pnet("result_out")]);
    assert_eq!(map.phys_matches(port("result_out")), [pnet("result_out")]);
    assert_eq!(
        map.phys_matches(rnet("alu_result")),
        [pnet("alu_result[0]"), pnet("zero_flag")]
    );
    assert_eq!(map.phys_len(), len);
}

fn add_comp(layout: &mut PhysicalLayout, name: &str) -> u32 {
    let id = layout.components.len() as u32;
    let mut c = layout.components[0].clone();
    c.id = id;
    c.inst_name = name.into();
    layout.components.push(c);
    id
}

// ---- Lexer, item boundaries and real-world LEF/DEF syntax ----

fn tmp_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("phys_def_xprobe");
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes `text` as `name` and loads it without a LEF.
fn load_text(name: &str, text: &str) -> anyhow::Result<PhysicalLayout> {
    let path = tmp_dir().join(name);
    fs::write(&path, text).unwrap();
    load_def(&path, None, PdkPreset::Sky130)
}

#[test]
fn def_lexer_keeps_quotes_escapes_and_entry_boundaries() {
    let layout = load_text(
        "lexer.def",
        r#"VERSION 5.8 ;
DIVIDERCHAR "/" ;
BUSBITCHARS "[]" ;
PROPERTYDEFINITIONS
  DESIGN FAB STRING "a ; b" ;
  COMPONENT weight INTEGER ;
END PROPERTYDEFINITIONS
DESIGN glued ;
UNITS DISTANCE MICRONS 1000 ;
DIEAREA (0 0) (10000 5000) ; # glued parentheses
COMPONENTS 3 ;
- u_한글 blk + SOURCE USER + PROPERTY note "x ) ; # y" + PLACED (1000 1000) N ;
- \[0\]u blk + UNPLACED ;
- u_next blk + PLACED ( 3000 1000 ) N ;
END COMPONENTS
NETS 1 ;
- data\[0\] ( u_한글 a ) + ROUTED met1 (1000 2000) (3000 *) ;
END NETS
END DESIGN
"#,
    )
    .unwrap();
    assert_eq!(layout.title, "glued");
    assert_eq!(
        rects(&tagged(&layout, None), "prBoundary"),
        [Aabb::new(0.0, 0.0, 10.0, 5.0)]
    );
    // The unplaced component does not take the next one's placement.
    let names: Vec<&str> = layout
        .components
        .iter()
        .map(|c| c.inst_name.as_str())
        .collect();
    assert_eq!(names, ["u_한글", "u_next"]);
    assert_point(component(&layout, "u_한글").origin_um, 1.0, 1.0);
    assert_point(component(&layout, "u_next").origin_um, 3.0, 1.0);
    let bus = net(&layout, r"data\[0\]");
    let wires = rects(&tagged(&layout, Some(PhysRef::Net(bus.id))), "met1");
    assert_eq!(wires.len(), 1);
    assert_aabb(wires[0], [0.9, 1.9, 3.1, 2.1]);
}

#[test]
fn def_needs_end_design_and_positive_units() {
    let body = "DESIGN cut ;\nUNITS DISTANCE MICRONS 1000 ;\nDIEAREA ( 0 0 ) ( 10 10 ) ;\nCOMPONENTS 0 ;\nEND COMPONENTS\n";
    let err = format!("{:#}", load_text("cut.def", body).unwrap_err());
    assert!(
        err.contains("cut.def") && err.contains("END DESIGN"),
        "{err}"
    );
    load_text("whole.def", &format!("{body}END DESIGN\n")).unwrap();

    for units in ["0", "-1000", "inf"] {
        let text = format!("DESIGN u ;\nUNITS DISTANCE MICRONS {units} ;\nEND DESIGN\n");
        let err = format!("{:#}", load_text("units.def", &text).unwrap_err());
        assert!(err.contains("UNITS gives"), "{units}: {err}");
    }
}

#[test]
fn lef_mask_iterate_and_polygons_keep_the_origin_shift() {
    let path = tmp_dir().join("iterate.lef");
    fs::write(
        &path,
        "PROPERTYDEFINITIONS\n  MACRO CatenaDesignType STRING ;\nEND PROPERTYDEFINITIONS\n\
         MACRO arr\n  ORIGIN 1 2 ;\n  SIZE 10 BY 10 ;\n  PIN p\n    PORT\n      LAYER met1 ;\n\
         \x20       RECT MASK 2 ITERATE 0 0 1 1 DO 3 BY 2 STEP 2 4 ;\n    END\n  END p\n\
         \x20 OBS\n    LAYER met2 ;\n      POLYGON MASK 1 0 0 4 0 4 2 2 3 0 2 ;\n  END\nEND arr\nEND LIBRARY\n",
    )
    .unwrap();
    let lib = load_lef(&[path]).unwrap();
    assert_eq!(lib.macros.len(), 1, "a property definition is no macro");
    let m = &lib.macros["arr"];
    let pins: Vec<Aabb> = m.pins.iter().map(|(_, _, r)| *r).collect();
    assert_eq!(pins.len(), 6);
    for (got, (dx, dy)) in pins
        .iter()
        .zip([(0, 0), (0, 4), (2, 0), (2, 4), (4, 0), (4, 4)])
    {
        let (x, y) = (f64::from(dx) + 1.0, f64::from(dy) + 2.0);
        assert_aabb(*got, [x, y, x + 1.0, y + 1.0]);
    }
    assert_eq!(m.obs.len(), 1);
    assert_aabb(m.obs[0].1, [1.0, 2.0, 5.0, 5.0]);
}

#[test]
fn def_pin_ports_collect_shapes_until_their_placement_ends() {
    let layout = load_text(
        "pins.def",
        "DESIGN pins ;\nUNITS DISTANCE MICRONS 1000 ;\nPINS 2 ;\n\
         - a + NET a + DIRECTION INPUT + ANTENNAPINGATEAREA 0.5 LAYER met1\n\
         \x20 + PLACED ( 10000 20000 ) N + LAYER met2 ( -500 -1000 ) ( 500 1000 ) ;\n\
         - b + NET shared + USE SIGNAL\n\
         \x20 + PORT + LAYER met1 ( 0 0 ) ( 1000 2000 ) + FIXED ( 50000 50000 ) S\n\
         \x20 + PORT + POLYGON met3 ( 0 0 ) ( 2000 0 ) ( 0 1000 ) + PLACED ( 60000 10000 ) E ;\n\
         END PINS\nNETS 1 ;\n- shared ( PIN b ) + ROUTED met1 ( 50000 50000 ) ( 50000 60000 ) ;\n\
         END NETS\nEND DESIGN\n",
    )
    .unwrap();
    // Placed before its layer, and the antenna `LAYER` is no shape.
    let a = tagged(&layout, Some(PhysRef::Net(net(&layout, "a").id)));
    assert!(rects(&a, "met1").is_empty(), "{a:?}");
    assert_eq!(rects(&a, "met2"), [Aabb::new(9.5, 19.0, 10.5, 21.0)]);
    assert_eq!(
        labels(&a),
        [("a".to_string(), Point::new(10.0, 20.0), Anchor::Center)]
    );

    // Pin b and the routed net of the same name are one net.
    assert_eq!(layout.nets.len(), 2);
    let shared = net(&layout, "shared");
    let b = tagged(&layout, Some(PhysRef::Net(shared.id)));
    let met1 = rects(&b, "met1");
    assert_aabb(met1[0], [49.0, 48.0, 50.0, 50.0]);
    assert_eq!(met1.len(), 2, "the S-rotated port and the wire");
    let poly: Vec<&PhysGeom> = b
        .iter()
        .filter(|(l, _)| *l == "met3")
        .map(|(_, g)| g)
        .filter(|g| matches!(g, PhysGeom::Polygon(_)))
        .collect();
    let [PhysGeom::Polygon(pts)] = poly[..] else {
        panic!("{b:?}")
    };
    // E maps (x, y) to (y, -x) before the move to (60, 10).
    for (p, (x, y)) in pts.iter().zip([(60.0, 10.0), (60.0, 8.0), (61.0, 10.0)]) {
        assert_point(*p, x, y);
    }
    let names: Vec<String> = labels(&b).into_iter().map(|l| l.0).collect();
    assert_eq!(names, ["b", "b"]);
    assert_aabb(shared.bbox.unwrap(), [49.0, -60.1, 61.0, -8.0]);
}

#[test]
fn nets_and_special_nets_read_patches_shapes_and_via_arrays() {
    let layout = load_text(
        "routes.def",
        "DESIGN routes ;\nUNITS DISTANCE MICRONS 1000 ;\nSPECIALNETS 1 ;\n\
         - VDD ( * VDD ) + USE POWER\n\
         \x20 + ROUTED met1 480 + SHAPE FOLLOWPIN ( 0 1000 ) ( 10000 1000 )\n\
         \x20   NEW met4 1600 ( 5000 0 ) ( 5000 20000 ) via4_1600 DO 2 BY 3 STEP 1000 2000\n\
         \x20 + FIXED + RECT met2 ( 100 200 ) ( 300 400 )\n\
         \x20 + FIXED + POLYGON met3 ( 0 0 ) ( 1000 0 ) ( 1000 1000 ) ;\n\
         END SPECIALNETS\nNETS 3 ;\n\
         - n1 ( u1 a ) ( u2 b )\n\
         \x20 + ROUTED met1 ( 1000 1000 ) ( 5000 * ) via1 FS\n\
         \x20   NEW met2 ( 5000 1000 ) RECT ( -100 -200 100 200 ) ( 5000 3000 ) ;\n\
         - MUSTJOIN ( u1 a ) + ROUTED met1 ( 0 0 ) ( 100 0 ) ;\n\
         - MUSTJOIN ( u2 b ) + ROUTED met1 ( 0 500 ) ( 100 500 ) ;\n\
         END NETS\nEND DESIGN\n",
    )
    .unwrap();
    let vdd = tagged(&layout, Some(PhysRef::Net(net(&layout, "VDD").id)));
    assert_eq!(rects(&vdd, "met1"), [Aabb::new(-0.24, 0.76, 10.24, 1.24)]);
    assert_eq!(rects(&vdd, "met4"), [Aabb::new(4.2, -0.8, 5.8, 20.8)]);
    assert_eq!(rects(&vdd, "met2"), [Aabb::new(0.1, 0.2, 0.3, 0.4)]);
    assert!(
        vdd.iter()
            .any(|(l, g)| *l == "met3" && matches!(g, PhysGeom::Polygon(p) if p.len() == 3)),
        "{vdd:?}"
    );
    let array: Vec<Point> = vias(&vdd).into_iter().map(|(_, p)| p).collect();
    assert_eq!(array.len(), 6, "{array:?}");
    for (p, (x, y)) in array
        .iter()
        .zip([(5, 20), (5, 22), (5, 24), (6, 20), (6, 22), (6, 24)])
    {
        assert_point(*p, f64::from(x), f64::from(y));
    }

    let n1 = tagged(&layout, Some(PhysRef::Net(net(&layout, "n1").id)));
    assert_eq!(rects(&n1, "met1"), [Aabb::new(0.9, 0.9, 5.1, 1.1)]);
    // The orientation after the via is no second via.
    let v = vias(&n1);
    assert_eq!(v.len(), 1, "{v:?}");
    assert_point(v[0].1, 5.0, 1.0);
    // The patch sits on the point before it; NEW starts without a segment.
    let met2 = rects(&n1, "met2");
    assert_eq!(met2.len(), 2, "{met2:?}");
    assert_aabb(met2[0], [4.9, 0.8, 5.1, 1.2]);
    assert_aabb(met2[1], [4.9, 0.9, 5.1, 3.1]);

    // Two unnamed MUSTJOIN entries stay two nets.
    let joins: Vec<&PhysNetMeta> = layout
        .nets
        .iter()
        .filter(|n| n.net_name == "MUSTJOIN")
        .collect();
    assert_eq!(joins.len(), 2);
    assert_ne!(joins[0].bbox, joins[1].bbox);
    assert_eq!(layout.nets.len(), 4);
}
