use std::fs;
use std::path::{Path, PathBuf};

use sililand::ir::{DesignRef, InstanceId, ModuleId};
use sililand::phys::{
    CrossProbeMap, LefLibrary, PdkPreset, PhysComponentMeta, PhysGeom, PhysNetMeta, PhysRef,
    PhysicalLayout, load_def, load_lef, world_aabb_to_chip,
};
use sililand::scene::{Aabb, Anchor, Point};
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

/// Top-cell shapes tagged with `r`, as (layer name, geometry).
fn tagged(layout: &PhysicalLayout, r: Option<PhysRef>) -> Vec<(&str, &PhysGeom)> {
    layout.cells[layout.top_cell]
        .shapes
        .iter()
        .filter(|s| s.ref_id == r)
        .map(|s| {
            let layer = layout.layers.iter().find(|l| l.id == s.layer).unwrap();
            (layer.name.as_str(), &s.geom)
        })
        .collect()
}

fn rects(shapes: &[(&str, &PhysGeom)], layer: &str) -> Vec<Aabb> {
    shapes
        .iter()
        .filter_map(|(l, g)| match g {
            PhysGeom::Rect(r) if *l == layer => Some(*r),
            _ => None,
        })
        .collect()
}

fn vias(shapes: &[(&str, &PhysGeom)]) -> Vec<(String, Point)> {
    shapes
        .iter()
        .filter_map(|(l, g)| match g {
            PhysGeom::Via(p) => Some((l.to_string(), *p)),
            _ => None,
        })
        .collect()
}

fn labels(shapes: &[(&str, &PhysGeom)]) -> Vec<(String, Point, Anchor)> {
    shapes
        .iter()
        .filter_map(|(_, g)| match g {
            PhysGeom::Label { pos, text, anchor } => Some((text.to_string(), *pos, *anchor)),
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
    assert_eq!(layout.cells.len(), 1);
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
    let all_vias = layout.cells[0]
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
    let die: Vec<&PhysGeom> = tagged(&layout, None).into_iter().map(|(_, g)| g).collect();
    let PhysGeom::Polygon(pts) = die[0] else {
        panic!("die {die:?}")
    };
    let want = [(0, 0), (40, 0), (40, 20), (20, 20), (20, 40), (0, 40)];
    assert_eq!(pts.len(), want.len());
    for (p, (x, y)) in pts.iter().zip(want) {
        assert_point(*p, x as f64, y as f64);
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
        assert_eq!(map.rtl_to_phys[&inst(name)], [comp(name)]);
    }
    assert_eq!(map.resolve(pnet("alu_result[0]")), rnet("alu_result"));
    assert_eq!(
        map.rtl_to_phys[&rnet("alu_result")],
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
        assert_eq!(map.rtl_to_phys[&rnet(name)], [pnet(name)], "{name}");
    }
    // Selecting a port pin in the schematic finds its routed net.
    let port = DesignRef::Port(top_id, top.find_port("zero_flag").unwrap());
    assert_eq!(map.rtl_to_phys[&port], [pnet("zero_flag")]);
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
    // Replacing a match does not count it twice.
    map.insert_phys(PhysRef::Component(5), b);
    assert_eq!(map.phys_len(), 2);
    assert_eq!(map.resolve(PhysRef::Component(5)), b);
    assert_eq!(map.resolve(PhysRef::Net(9)), b);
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
    assert_eq!(map.rtl_to_phys[&inst("u_rf")], [PhysRef::Component(1)]);
    // Two components claim u_alu by suffix: neither is guessed.
    assert_eq!(
        map.resolve(PhysRef::Component(2)),
        DesignRef::PhysicalCell(2)
    );
    assert_eq!(
        map.resolve(PhysRef::Component(blk_b)),
        DesignRef::PhysicalCell(blk_b)
    );
    assert!(!map.rtl_to_phys.contains_key(&inst("u_alu")));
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
        map.rtl_to_phys[&bus],
        [PhysRef::Net(bit0), PhysRef::Net(bit1)]
    );
    let ghost = net(&layout, "ghost[0]").id;
    assert_eq!(
        map.resolve(PhysRef::Net(ghost)),
        DesignRef::PhysicalNet(ghost)
    );
}

fn add_comp(layout: &mut PhysicalLayout, name: &str) -> u32 {
    let id = layout.components.len() as u32;
    let mut c = layout.components[0].clone();
    c.id = id;
    c.inst_name = name.into();
    layout.components.push(c);
    id
}
