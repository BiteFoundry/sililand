//! Mini P&R frames as DEF 5.8 text (`pnr::export_def`), read back by
//! `load_def` on every PDK preset, and as a direct indexed `PhysicalLayout`
//! (`pnr::to_physical_layout`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use sililand::ir::{Design, DesignRef, PortDir};
use sililand::phys::{
    CrossProbeMap, PdkPreset, PhysGeom, PhysRef, PhysicalLayout, load_def, world_aabb_to_chip,
};
use sililand::pnr::{
    self, Floorplan, PnrConfig, PnrFrame, PnrNetlist, PnrStage, Terminal, export_def,
    to_physical_layout,
};
use sililand::scene::{Aabb, LayerId, SceneItem};
use sililand::verilog::{ParseOptions, parse_verilog};
use sililand::yosys::parse_yosys_json;

const PDKS: [PdkPreset; 3] = [PdkPreset::Sky130, PdkPreset::Sg13g2, PdkPreset::Generic];

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn verilog(rel: &str) -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![root().join("fixtures/verilog").join(rel)],
        ..Default::default()
    })
    .unwrap()
}

fn run(design: &Design, top: &str) -> (PnrNetlist, Floorplan, PnrFrame) {
    let top = design.find_module(top).unwrap();
    pnr::run_pnr(design, top, PnrConfig::default())
}

/// `load_def` without LEF of `def` written to a scratch directory.
fn reload(def: &str, tag: &str, pdk: PdkPreset) -> PhysicalLayout {
    let dir = std::env::temp_dir().join(format!(
        "sililand-pnr-def-{}-{tag}-{pdk:?}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.def");
    fs::write(&path, def).unwrap();
    let layout = load_def(&path, None, pdk);
    fs::remove_dir_all(&dir).unwrap();
    layout.unwrap()
}

/// What each preset calls DEF `metal1..3` and `via1..2`.
fn canonical(pdk: PdkPreset) -> ([&'static str; 3], [&'static str; 2]) {
    match pdk {
        PdkPreset::Sky130 => (["met1", "met2", "met3"], ["via", "via2"]),
        PdkPreset::Sg13g2 => (["Metal1", "Metal2", "Metal3"], ["Via1", "Via2"]),
        PdkPreset::Generic => (["metal1", "metal2", "metal3"], ["via1", "via2"]),
    }
}

fn dbu(v: f64) -> i64 {
    (v * 1000.0).round() as i64
}

fn dbu_box(b: Aabb) -> [i64; 4] {
    [dbu(b.min_x), dbu(b.min_y), dbu(b.max_x), dbu(b.max_y)]
}

fn layer_name(layout: &PhysicalLayout, id: LayerId) -> String {
    let layer = layout.layers.iter().find(|l| l.id == id).unwrap();
    layer.name.to_string()
}

type NetShape = (String, String, String);

/// Every net shape of the top cell as (net name, layer name, geometry in DBU).
fn net_shapes(layout: &PhysicalLayout) -> Vec<NetShape> {
    let top = &layout.cells[layout.top_cell];
    let mut out: Vec<NetShape> = (top.shapes.iter())
        .filter_map(|s| {
            let Some(PhysRef::Net(id)) = s.ref_id else {
                return None;
            };
            let geom = match &s.geom {
                PhysGeom::Rect(b) => format!("rect {:?}", dbu_box(*b)),
                PhysGeom::Via(p) => format!("via {} {}", dbu(p.x), dbu(p.y)),
                PhysGeom::Label(l) => format!("label {} {} {}", l.text, dbu(l.pos.x), dbu(l.pos.y)),
                other => format!("{other:?}"),
            };
            let net = layout.net(id).unwrap().net_name.to_string();
            Some((net, layer_name(layout, s.layer), geom))
        })
        .collect();
    out.sort();
    out
}

/// The net shapes a frame must give under `pdk`: a 0.4 μm square and name per
/// pin, a 0.2 μm wide rect per segment and a via mark per via, all at chip
/// `(x, H - y)`.
fn expected_net_shapes(
    nl: &PnrNetlist,
    fp: &Floorplan,
    frame: &PnrFrame,
    pdk: PdkPreset,
) -> Vec<NetShape> {
    let (metals, vias) = canonical(pdk);
    let chip = |x: i32, y: i32| (i64::from(x) * 1000, i64::from(fp.die_h - y) * 1000);
    let mut out = Vec::new();
    for (p, pin) in nl.pins.iter().enumerate() {
        let io = Terminal::IoPin { pin_idx: p };
        let net =
            (nl.nets.iter().find(|n| n.terminals.contains(&io))).map_or(&pin.name, |n| &n.name);
        let (x, y) = chip(fp.io_pos[p].0, fp.io_pos[p].1);
        let square = [x - 200, y - 200, x + 200, y + 200];
        out.push((
            net.to_string(),
            metals[0].into(),
            format!("rect {square:?}"),
        ));
        out.push((
            net.to_string(),
            metals[0].into(),
            format!("label {} {x} {y}", pin.name),
        ));
    }
    for s in frame.routing.iter().flat_map(|r| &r.segments) {
        let (x0, y0) = chip(s.x0.min(s.x1), s.y0.max(s.y1));
        let (x1, y1) = chip(s.x0.max(s.x1), s.y0.min(s.y1));
        let wire = [x0 - 100, y0 - 100, x1 + 100, y1 + 100];
        let layer = metals[usize::from(s.layer)];
        out.push((
            nl.nets[s.net].name.to_string(),
            layer.into(),
            format!("rect {wire:?}"),
        ));
    }
    for v in frame.routing.iter().flat_map(|r| &r.vias) {
        let (x, y) = chip(v.x, v.y);
        let layer = vias[usize::from(v.lower_layer)];
        out.push((
            nl.nets[v.net].name.to_string(),
            layer.into(),
            format!("via {x} {y}"),
        ));
    }
    out.sort();
    out
}

/// Entries of DEF section `name`, checked against the count its header gives.
fn entries<'d>(def: &'d str, name: &str) -> Vec<&'d str> {
    let at = def.find(&format!("\n{name} ")).unwrap() + 1;
    let (header, rest) = def[at..].split_once(" ;\n").unwrap();
    let body = &rest[..rest.find(&format!("END {name}\n")).unwrap()];
    let entries: Vec<&str> = body.split("  - ").skip(1).map(str::trim_end).collect();
    assert_eq!(header, format!("{name} {}", entries.len()));
    entries
}

/// A net's name and its `( PIN p )` / `( cell P{dx}_{dy} )` connections.
fn connections(nl: &PnrNetlist, net: usize) -> String {
    let net = &nl.nets[net];
    let mut out = net.name.to_string();
    for &t in &net.terminals {
        out += &match t {
            Terminal::IoPin { pin_idx } => format!(" ( PIN {} )", nl.pins[pin_idx].name),
            Terminal::CellPin {
                cell_idx,
                offset_x,
                offset_y,
            } => format!(" ( {} P{offset_x}_{offset_y} )", nl.cells[cell_idx].name),
        };
    }
    out
}

fn net_names(layout: &PhysicalLayout) -> BTreeSet<String> {
    layout.nets.iter().map(|n| n.net_name.to_string()).collect()
}

#[test]
fn alu_hier_def_has_header_sections_placements_pins_and_wiring() {
    let design = verilog("02_alu_hier.v");
    let (nl, fp, frame) = run(&design, "alu_top");
    let r = frame.routing.as_ref().unwrap();
    assert!(r.unrouted_nets.is_empty() && !r.vias.is_empty(), "{r:?}");
    let def = export_def(&nl, &fp, &frame);
    let h = fp.die_h;

    assert!(
        def.starts_with(
            "VERSION 5.8 ;\nDIVIDERCHAR \"/\" ;\nBUSBITCHARS \"[]\" ;\nDESIGN alu_top ;\nUNITS DISTANCE MICRONS 1000 ;\n"
        ),
        "{def}"
    );
    let die = format!("\nDIEAREA ( 0 0 ) ( {} {} ) ;\n", fp.die_w * 1000, h * 1000);
    assert!(def.contains(&die), "{def}");
    assert!(def.ends_with("END NETS\n\nEND DESIGN\n"), "{def}");
    assert_eq!(def.matches("END DESIGN").count(), 1);

    // Cells: lower-left corner (x, H - y - h), one virtual macro per template and size.
    let comps = entries(&def, "COMPONENTS");
    assert_eq!(comps.len(), 4);
    for ((cell, &(x, y)), entry) in nl.cells.iter().zip(&frame.placement.cell_pos).zip(&comps) {
        let (label, w, ch) = (cell.template.label(), cell.width, cell.height);
        let (px, py) = (x * 1000, (h - y - ch) * 1000);
        let want = format!("{} {label}_{w}x{ch} + PLACED ( {px} {py} ) N ;", cell.name);
        assert_eq!(*entry, want);
    }
    let alu = nl.cells.iter().position(|c| c.name == "u_alu").unwrap();
    let (x, y) = frame.placement.cell_pos[alu];
    let want = format!(
        "u_alu BLOCK_16x4 + PLACED ( {} {} ) N ;",
        x * 1000,
        (h - y - 4) * 1000
    );
    assert_eq!(comps[alu], want);

    // Pins: net, direction, square and placement at (x, H - y).
    let pins = entries(&def, "PINS");
    assert_eq!(pins.len(), 4);
    for ((pin, &(x, y)), entry) in nl.pins.iter().zip(&fp.io_pos).zip(&pins) {
        let dir = match pin.dir {
            PortDir::Input => "INPUT",
            PortDir::Output => "OUTPUT",
            PortDir::InOut => "INOUT",
        };
        let (px, py) = (x * 1000, (h - y) * 1000);
        let want = format!(
            "{0} + NET {0} + DIRECTION {dir} + LAYER metal1 ( -200 -200 ) ( 200 200 ) + PLACED ( {px} {py} ) N ;",
            pin.name
        );
        assert_eq!(*entry, want);
    }
    assert!(pins[2].starts_with("result_out + NET result_out + DIRECTION OUTPUT "));

    // Nets: every connection, then one + ROUTED path and a NEW path per further piece.
    let nets = entries(&def, "NETS");
    assert_eq!(nets.len(), 12);
    for (i, entry) in nets.iter().enumerate() {
        let head = connections(&nl, i);
        assert!(entry.starts_with(&head), "{entry}\nwant {head}");
        let pieces = r.segments.iter().filter(|s| s.net == i).count()
            + r.vias.iter().filter(|v| v.net == i).count();
        assert!(pieces > 0, "{entry}");
        assert!(
            entry[head.len()..].starts_with("\n    + ROUTED metal"),
            "{entry}"
        );
        assert_eq!(entry.matches("+ ROUTED").count(), 1, "{entry}");
        assert_eq!(
            entry.matches("\n    NEW metal").count(),
            pieces - 1,
            "{entry}"
        );
    }
    let net = |name: &str| {
        *nets
            .iter()
            .find(|e| e.split(' ').next() == Some(name))
            .unwrap()
    };
    assert!(
        net("alu_result")
            .starts_with("alu_result ( u_rf P11_0 ) ( u_alu P15_4 ) ( assign_0 P1_0 )\n")
    );
    assert!(net("clk").starts_with("clk ( PIN clk ) ( u_rf P1_0 )\n"));

    // Each segment and each via is written at its own point on its own net.
    for s in &r.segments {
        let path = format!(
            "metal{} ( {} {} ) ( {} {} )",
            s.layer + 1,
            s.x0 * 1000,
            (h - s.y0) * 1000,
            s.x1 * 1000,
            (h - s.y1) * 1000
        );
        assert!(nets[s.net].contains(&path), "{path} in {}", nets[s.net]);
    }
    for v in &r.vias {
        let (l, x, y) = (v.lower_layer + 1, v.x * 1000, (h - v.y) * 1000);
        let path = format!("metal{l} ( {x} {y} ) via{l}");
        assert!(nets[v.net].contains(&path), "{path} in {}", nets[v.net]);
    }
    let lower = |l: u8| r.vias.iter().filter(|v| v.lower_layer == l).count();
    assert_eq!(def.matches(") via1").count(), lower(0));
    assert_eq!(def.matches(") via2").count(), lower(1));
}

#[test]
fn def_reloads_with_the_direct_layouts_names_layers_and_coordinates_on_every_pdk() {
    let design = verilog("02_alu_hier.v");
    let (nl, fp, frame) = run(&design, "alu_top");
    let def = export_def(&nl, &fp, &frame);
    for pdk in PDKS {
        let loaded = reload(&def, "alu", pdk);
        let direct = to_physical_layout(&nl, &fp, &frame, pdk);
        // Pin squares, wires and route vias by net name, canonical layer and position.
        let want = expected_net_shapes(&nl, &fp, &frame, pdk);
        assert_eq!(net_shapes(&loaded), want, "{pdk:?}");
        assert_eq!(net_shapes(&direct), want, "{pdk:?}");
        // Without LEF the reload marks each placement with a component via of its own.
        let top = &loaded.cells[loaded.top_cell];
        let marks = (top.shapes.iter())
            .filter(|s| {
                matches!(
                    (&s.geom, s.ref_id),
                    (PhysGeom::Via(_), Some(PhysRef::Component(_)))
                )
            })
            .count();
        assert_eq!(marks, nl.cells.len(), "{pdk:?}");

        let comps = |l: &PhysicalLayout| -> Vec<(String, String, i64, i64, String)> {
            (l.components.iter())
                .map(|c| {
                    let (x, y) = (dbu(c.origin_um.x), dbu(c.origin_um.y));
                    (
                        c.inst_name.to_string(),
                        c.macro_name.to_string(),
                        x,
                        y,
                        c.orient.to_string(),
                    )
                })
                .collect()
        };
        assert_eq!(comps(&loaded), comps(&direct), "{pdk:?}");
        assert_eq!(net_names(&loaded), net_names(&direct), "{pdk:?}");
        assert_eq!(net_names(&direct).len(), 12);
        assert_eq!(loaded.title, "alu_top");
        assert_eq!(
            (loaded.divider_char, loaded.bus_bit_chars),
            (direct.divider_char, direct.bus_bit_chars)
        );

        let (metals, vias) = canonical(pdk);
        let known: BTreeSet<&str> = ["prBoundary"]
            .into_iter()
            .chain(metals)
            .chain(vias)
            .collect();
        let layers = |l: &PhysicalLayout| -> BTreeSet<String> {
            l.layers.iter().map(|l| l.name.to_string()).collect()
        };
        assert_eq!(layers(&loaded), layers(&direct), "{pdk:?}");
        assert!(
            layers(&direct).iter().all(|n| known.contains(n.as_str())),
            "{pdk:?}"
        );
        assert_eq!(dbu_box(loaded.bounds), dbu_box(direct.bounds), "{pdk:?}");
    }
}

#[test]
fn cross_probe_maps_alu_hier_instances_and_nets_on_both_paths() {
    let design = verilog("02_alu_hier.v");
    let (nl, fp, frame) = run(&design, "alu_top");
    let top = nl.module_id;
    let m = design.module(top);
    let inst = |name: &str| m.instances.iter().find(|i| i.name == name).unwrap().id;
    let alu_result = m.find_net("alu_result").unwrap();
    let def = export_def(&nl, &fp, &frame);
    let direct = to_physical_layout(&nl, &fp, &frame, PdkPreset::Sky130);
    let loaded = reload(&def, "xprobe", PdkPreset::Sky130);
    for layout in [&direct, &loaded] {
        let map = CrossProbeMap::build(&design, top, layout);
        let comp = |name: &str| {
            layout
                .components
                .iter()
                .find(|c| c.inst_name == name)
                .unwrap()
                .id
        };
        for name in ["u_dec", "u_rf", "u_alu"] {
            let rtl = DesignRef::Instance(top, inst(name));
            assert_eq!(map.resolve(PhysRef::Component(comp(name))), rtl);
            assert_eq!(map.rtl_to_phys[&rtl], [PhysRef::Component(comp(name))]);
        }
        // assign_0 stands for an assign, not an instance.
        let assign = comp("assign_0");
        assert_eq!(
            map.resolve(PhysRef::Component(assign)),
            DesignRef::PhysicalCell(assign)
        );

        let net = layout
            .nets
            .iter()
            .find(|n| n.net_name == "alu_result")
            .unwrap()
            .id;
        assert_eq!(
            map.resolve(PhysRef::Net(net)),
            DesignRef::Net(top, alu_result)
        );

        let u_alu = DesignRef::Instance(top, inst("u_alu"));
        let cell = layout.bounds_of(u_alu, Some(&map)).unwrap();
        assert_eq!(cell, layout.component(comp("u_alu")).unwrap().bbox);
        let wire = layout
            .bounds_of(DesignRef::Net(top, alu_result), Some(&map))
            .unwrap();
        assert!(wire.width() > 0.0 && wire.height() > 0.0, "{wire:?}");
    }
    // The direct layout knows the real outline; the reload only the origin.
    let alu = direct
        .components
        .iter()
        .find(|c| c.inst_name == "u_alu")
        .unwrap();
    assert_eq!((alu.bbox.width(), alu.bbox.height()), (16.0, 4.0));
}

#[test]
fn yosys_dollar_names_round_trip_unescaped() {
    let design = parse_yosys_json(&root().join("fixtures/yosys/01_alu_gates.json"), None).unwrap();
    let (nl, fp, frame) = run(&design, "alu_gates");
    let def = export_def(&nl, &fp, &frame);
    assert!(def.contains("\n  - $and_0 AND2_"), "{def}");
    let loaded = reload(&def, "gates", PdkPreset::Generic);
    let direct = to_physical_layout(&nl, &fp, &frame, PdkPreset::Generic);
    let cells: Vec<&str> = nl.cells.iter().map(|c| c.name.as_str()).collect();
    for layout in [&loaded, &direct] {
        let names: Vec<&str> = layout
            .components
            .iter()
            .map(|c| c.inst_name.as_str())
            .collect();
        assert_eq!(names, cells);
    }
    assert_eq!(net_names(&loaded), net_names(&direct));
    assert_eq!(net_shapes(&loaded), net_shapes(&direct));

    let top = nl.module_id;
    let and0 = (design.module(top).instances.iter())
        .find(|i| i.name == "$and_0")
        .unwrap()
        .id;
    let comp = loaded
        .components
        .iter()
        .find(|c| c.inst_name == "$and_0")
        .unwrap()
        .id;
    let map = CrossProbeMap::build(&design, top, &loaded);
    assert_eq!(
        map.resolve(PhysRef::Component(comp)),
        DesignRef::Instance(top, and0)
    );
}

#[test]
fn def_names_escape_what_the_lexer_would_split() {
    let design = verilog("02_alu_hier.v");
    let (mut nl, fp, frame) = run(&design, "alu_top");
    nl.cells[0].name = "u dec(0);#".into();
    let def = export_def(&nl, &fp, &frame);
    assert!(
        def.contains(r"  - u\ dec\(0\)\;\# BLOCK_18x4 + PLACED "),
        "{def}"
    );
    assert!(def.contains(r" ( u\ dec\(0\)\;\# P1_0 )"), "{def}");
    let loaded = reload(&def, "escape", PdkPreset::Generic);
    assert_eq!(loaded.components.len(), 4);
    assert_eq!(loaded.components[0].inst_name, r"u\ dec\(0\)\;\#");
    assert_eq!(loaded.nets.len(), 12);
}

#[test]
fn counter_keeps_its_three_unconnected_pins_as_single_pin_nets() {
    let design = verilog("01_counter.v");
    let (nl, fp, frame) = run(&design, "counter");
    assert_eq!((nl.pins.len(), nl.nets.len()), (5, 2));
    assert!(frame.routing.as_ref().unwrap().unrouted_nets.is_empty());
    let def = export_def(&nl, &fp, &frame);

    let nets = entries(&def, "NETS");
    assert_eq!(nets.len(), 5);
    for lone in ["clk", "rst_n", "en"] {
        let want = format!("{lone} ( PIN {lone} ) ;");
        assert!(nets.contains(&want.as_str()), "{want} in {nets:?}");
    }
    assert_eq!(def.matches("+ ROUTED").count(), 2);
    // Every pin names a net the NETS section has.
    let defined: BTreeSet<&str> = nets.iter().map(|e| e.split(' ').next().unwrap()).collect();
    for pin in entries(&def, "PINS") {
        let net = pin
            .split(" + NET ")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        assert!(defined.contains(net), "{pin}");
    }

    let want: BTreeSet<String> = ["count", "overflow", "clk", "rst_n", "en"]
        .map(String::from)
        .into();
    for pdk in PDKS {
        let loaded = reload(&def, "counter", pdk);
        let direct = to_physical_layout(&nl, &fp, &frame, pdk);
        assert_eq!(net_names(&loaded), want, "{pdk:?}");
        assert_eq!(net_names(&direct), want, "{pdk:?}");
        let expected = expected_net_shapes(&nl, &fp, &frame, pdk);
        assert_eq!(net_shapes(&loaded), expected, "{pdk:?}");
        assert_eq!(net_shapes(&direct), expected, "{pdk:?}");
    }
}

#[test]
fn unrouted_and_partly_routed_frames_write_connections_and_real_metal_only() {
    let design = verilog("02_alu_hier.v");
    let cfg = PnrConfig::default();
    let (nl, fp) = pnr::prepare(&design, design.find_module("alu_top").unwrap(), cfg);
    let mut frames = Vec::new();
    pnr::run_steps(&nl, &fp, cfg, |f| frames.push(f));
    let unrouted = frames.iter().find(|f| f.routing.is_none()).unwrap();
    let partial = (frames.iter())
        .find(|f| {
            (f.routing.as_ref()).is_some_and(|r| r.routed_nets > 0 && !r.unrouted_nets.is_empty())
        })
        .unwrap();
    assert_eq!(
        (unrouted.stage, partial.stage),
        (PnrStage::Floorplan, PnrStage::Routing)
    );

    for frame in [unrouted, partial] {
        let def = export_def(&nl, &fp, frame);
        let (segs, vias) =
            (frame.routing.as_ref()).map_or((&[][..], &[][..]), |r| (&r.segments[..], &r.vias[..]));
        let open: Vec<usize> = (frame.routing.as_ref())
            .map_or_else(|| (0..nl.nets.len()).collect(), |r| r.unrouted_nets.clone());
        let nets = entries(&def, "NETS");
        assert_eq!(nets.len(), nl.nets.len());
        for (i, entry) in nets.iter().enumerate() {
            let head = connections(&nl, i);
            let wired = segs.iter().any(|s| s.net == i) || vias.iter().any(|v| v.net == i);
            assert_eq!(wired, !open.contains(&i), "{entry}");
            if wired {
                assert!(
                    entry[head.len()..].starts_with("\n    + ROUTED "),
                    "{entry}"
                );
            } else {
                assert_eq!(*entry, format!("{head} ;"));
            }
        }
        if frame.routing.is_none() {
            assert!(!def.contains("ROUTED") && !def.contains("NEW"), "{def}");
        }

        let tag = format!("open-{:?}", frame.stage);
        let loaded = reload(&def, &tag, PdkPreset::Generic);
        let direct = to_physical_layout(&nl, &fp, frame, PdkPreset::Generic);
        let want = expected_net_shapes(&nl, &fp, frame, PdkPreset::Generic);
        assert_eq!(net_shapes(&loaded), want);
        assert_eq!(net_shapes(&direct), want);
        // No flylines or congestion: the die, two shapes per cell and per pin, real metal.
        let top = &direct.cells[0];
        let count = 1 + 2 * nl.cells.len() + 2 * nl.pins.len() + segs.len() + vias.len();
        assert_eq!(top.shapes.len(), count);
        for &i in &open {
            let has_pin =
                (nl.nets[i].terminals.iter()).any(|t| matches!(t, Terminal::IoPin { .. }));
            assert_eq!(
                direct.nets[i].bbox.is_some(),
                has_pin,
                "{}",
                nl.nets[i].name
            );
        }
        assert_eq!(net_names(&loaded), net_names(&direct));
    }
}

#[test]
fn def_export_is_byte_identical_across_runs() {
    let alu = verilog("02_alu_hier.v");
    let gates = parse_yosys_json(&root().join("fixtures/yosys/01_alu_gates.json"), None).unwrap();
    for (design, top) in [(&alu, "alu_top"), (&gates, "alu_gates")] {
        let (nl, fp, frame) = run(design, top);
        let first = export_def(&nl, &fp, &frame);
        assert_eq!(first, export_def(&nl, &fp, &frame));
        let (nl, fp, frame) = run(design, top);
        assert_eq!(first, export_def(&nl, &fp, &frame), "{top}");
    }
}

#[test]
fn direct_layout_is_indexed_with_real_cell_outlines() {
    let design = verilog("02_alu_hier.v");
    let (nl, fp, frame) = run(&design, "alu_top");
    let layout = to_physical_layout(&nl, &fp, &frame, PdkPreset::Sky130);
    assert_eq!((layout.cells.len(), layout.top_cell), (1, 0));
    assert_eq!(
        (layout.divider_char, layout.bus_bit_chars),
        ('/', ('[', ']'))
    );
    let top = &layout.cells[0];
    assert_eq!(top.shape_tree.size(), top.shapes.len());

    // Cell (x, y, w, h): chip [x, H - y - h, x + w, H - y], world [x, y - H, x + w, y + h - H].
    let h = f64::from(fp.die_h);
    let cells = nl.cells.iter().zip(&frame.placement.cell_pos);
    for (c, (cell, &(x, y))) in layout.components.iter().zip(cells) {
        assert!(c.has_lef_size);
        let (x, y) = (f64::from(x), f64::from(y));
        let (w, ch) = (f64::from(cell.width), f64::from(cell.height));
        assert_eq!(
            dbu_box(c.bbox),
            dbu_box(Aabb::new(x, y - h, x + w, y + ch - h))
        );
        let chip = Aabb::new(x, h - y - ch, x + w, h - y);
        assert_eq!(dbu_box(world_aabb_to_chip(c.bbox)), dbu_box(chip));
        assert_eq!(
            (dbu(c.origin_um.x), dbu(c.origin_um.y)),
            (dbu(x), dbu(h - y - ch))
        );
    }
    let b = layout.bounds;
    let die_w = f64::from(fp.die_w);
    assert!(
        b.min_x <= 0.0 && b.min_y <= -h && b.max_x >= die_w && b.max_y >= 0.0,
        "{b:?}"
    );

    // A narrow view inside u_alu finds u_alu and no other cell.
    let alu = layout
        .components
        .iter()
        .find(|c| c.inst_name == "u_alu")
        .unwrap();
    let a = alu.bbox;
    let view = Aabb::new(a.min_x + 0.5, a.min_y + 0.5, a.max_x - 0.5, a.max_y - 0.5);
    let scene = layout.query_viewport(view, 8.0, None, None);
    let found: BTreeSet<u32> = (scene.items.iter())
        .filter_map(|i| match i.design_ref {
            Some(DesignRef::PhysicalCell(id)) => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(found, BTreeSet::from([alu.id]));

    // The export walks every shape, metal far from that view included.
    let export = layout.export_scene(None).unwrap();
    assert_eq!(export.items.len(), top.shapes.len());
    let on_net = |i: &&SceneItem| matches!(i.design_ref, Some(DesignRef::PhysicalNet(_)));
    let tagged = (top.shapes.iter())
        .filter(|s| matches!(s.ref_id, Some(PhysRef::Net(_))))
        .count();
    assert_eq!(export.items.iter().filter(on_net).count(), tagged);
    assert!(scene.items.iter().filter(on_net).count() < tagged);
    let far = (export.items.iter().filter(on_net))
        .filter(|i| !i.bounds().intersects(view))
        .count();
    assert!(far > 0);
}
