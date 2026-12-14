//! Public-API checks of label placement: DEF port names across layer
//! filters, and the Box surface on a zoomed-out hierarchical schematic.

use std::fs;
use std::path::Path;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::ir::DesignRef;
use sililand::phys::{PdkPreset, PhysGeom, PhysShape, PhysicalLayout, load_def};
use sililand::render::box_tui::render_box;
use sililand::scene::{Camera, LayerId, Point, Primitive, Scene};
use sililand::schematic::layout_module;
use sililand::verilog::{ParseOptions, parse_verilog};

/// Pin \`a\`: two met1 shapes in one port; \`m\`: a met1 and a met3 shape in
/// one port; \`b\`: two ports of one met1 shape each.
const PORTS_DEF: &str = "DESIGN ports ;\nUNITS DISTANCE MICRONS 1000 ;\nPINS 3 ;\n\
     - a + NET a + PORT + LAYER met1 ( 0 0 ) ( 1000 1000 ) + LAYER met1 ( 3000 0 ) ( 4000 1000 )\n\
     \x20 + PLACED ( 10000 10000 ) N ;\n\
     - m + NET m + PORT + LAYER met1 ( 0 0 ) ( 1000 1000 ) + LAYER met3 ( 0 2000 ) ( 1000 3000 )\n\
     \x20 + PLACED ( 50000 50000 ) N ;\n\
     - b + NET b + PORT + LAYER met1 ( 0 0 ) ( 1000 1000 ) + PLACED ( 80000 20000 ) N\n\
     \x20 + PORT + LAYER met1 ( 0 0 ) ( 1000 1000 ) + PLACED ( 80000 80000 ) N ;\n\
     END PINS\nEND DESIGN\n";

fn ports_layout() -> PhysicalLayout {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("label_placer_ports.def");
    fs::write(&path, PORTS_DEF).unwrap();
    let layout = load_def(&path, None, PdkPreset::Sky130);
    fs::remove_file(&path).unwrap();
    layout.unwrap()
}

/// Sorted names in \`scene\`, with the layer each is drawn on.
fn names(layout: &PhysicalLayout, scene: &Scene) -> Vec<(String, String)> {
    let layer = |id: LayerId| {
        let l = layout.layers.iter().find(|l| l.id == id).unwrap();
        l.name.to_string()
    };
    let mut names: Vec<(String, String)> = (scene.items.iter())
        .filter_map(|i| match &i.primitive {
            Primitive::Label { text, .. } => Some((text.to_string(), layer(i.layer))),
            _ => None,
        })
        .collect();
    names.sort();
    names
}

fn pair(text: &str, layer: &str) -> (String, String) {
    (text.into(), layer.into())
}

#[test]
fn a_def_port_is_named_once_on_its_first_visible_layer() {
    assert!(size_of::<PhysShape>() <= 56, "{}", size_of::<PhysShape>());
    let mut layout = ports_layout();
    // One centred name per layer the port touches, for the view to choose from.
    let top = &layout.cells[layout.top_cell];
    let m: Vec<Point> = (top.shapes.iter())
        .filter_map(|s| match &s.geom {
            PhysGeom::Label(l) if l.text == "m" => Some(l.pos),
            _ => None,
        })
        .collect();
    assert_eq!(m, [Point::new(50.5, 51.5), Point::new(50.5, 51.5)]);

    let both = vec![
        pair("a", "met1"),
        pair("b", "met1"),
        pair("b", "met1"),
        pair("m", "met1"),
    ];
    let export = |filter: &[&str]| {
        let filter: Vec<String> = filter.iter().map(|s| s.to_string()).collect();
        names(&layout, &layout.export_scene(Some(&filter)).unwrap())
    };
    assert_eq!(names(&layout, &layout.export_scene(None).unwrap()), both);
    assert_eq!(export(&["met1", "met3"]), both);
    assert_eq!(export(&["met3"]), [pair("m", "met3")]);
    assert!(export(&[]).is_empty());

    let view = |layout: &PhysicalLayout| {
        let scene = layout.query_viewport(layout.bounds, 1.0, None, None);
        names(layout, &scene)
    };
    assert_eq!(view(&layout), both);
    let mut hide = |name: &str| {
        let l = layout.layers.iter_mut().find(|l| l.name == name).unwrap();
        l.visible = false;
    };
    hide("met1");
    assert_eq!(view(&layout), [pair("m", "met3")]);
    let l = layout.layers.iter_mut().find(|l| l.name == "met3").unwrap();
    l.visible = false;
    assert!(view(&layout).is_empty());
}

fn alu_top() -> Scene {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/02_alu_hier.v");
    let design = parse_verilog(&ParseOptions {
        paths: vec![path],
        ..Default::default()
    })
    .unwrap();
    layout_module(&design, design.find_module("alu_top").unwrap())
}

/// \`scene\` drawn by \`render_box\` on the 54x36 canvas of a 120x40 terminal,
/// centred on \`u_dec\` at (32.5, 6.0).
fn screen(scene: &Scene, zoom: f64, highlight: Option<DesignRef>) -> Vec<String> {
    let area = Rect::new(0, 0, 54, 36);
    let camera = Camera {
        offset_x: 32.5 - 27.0 / zoom,
        offset_y: 6.0 - 18.0 / zoom,
        zoom,
    };
    let mut buf = Buffer::empty(area);
    render_box(scene, &camera, highlight, area, &mut buf);
    (0..area.height)
        .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

/// The cells \`[a, b)\` of \`row\`.
fn cells(row: &str, a: usize, b: usize) -> String {
    row.chars().skip(a).take(b - a).collect()
}

#[test]
fn u_dec_reads_cleanly_at_53_percent() {
    let scene = alu_top();
    let u_dec = (scene.items.iter())
        .find(|i| i.layer == LayerId::BLOCKS && i.bounds().center() == Point::new(32.5, 6.0))
        .and_then(|i| i.design_ref);
    assert!(u_dec.is_some());

    for highlight in [None, u_dec] {
        let rows = screen(&scene, 0.53, highlight);
        let all = rows.join("\n");
        assert_eq!(cells(&rows[14], 21, 33), "╔══════════╗", "{all}");
        assert_eq!(cells(&rows[15], 22, 32), "u_dec : d…", "{all}");
        assert_eq!(cells(&rows[21], 21, 33), "╚══════════╝", "{all}");
        for tangle in ["u_dec : decoder", "insalu_op", "clrdata1", "[31:0]"] {
            assert!(!all.contains(tangle), "{tangle}\n{all}");
        }
        if highlight.is_none() {
            assert!(!all.contains("instr") && !all.contains("[3:0]"), "{all}");
        } else {
            // \`alu_op\` would cover the title and \`rs1\` would touch \`instr\`.
            assert_eq!(cells(&rows[16], 23, 28), "instr", "{all}");
            assert!(!all.contains("alu_op") && !all.contains("rs1"), "{all}");
            // A width starts past its driver's right border.
            assert_eq!(cells(&rows[15], 33, 38), "[3:0]", "{all}");
        }
    }
}

#[test]
fn u_dec_pins_share_a_row_at_75_percent() {
    let rows = screen(&alu_top(), 0.75, None);
    let all = rows.join("\n");
    assert_eq!(cells(&rows[14], 19, 35), "║u_dec : decod…║", "{all}");
    assert_eq!(cells(&rows[15], 21, 33), "instr alu_op", "{all}");
    assert_eq!(cells(&rows[14], 35, 40), "[3:0]", "{all}");
}
