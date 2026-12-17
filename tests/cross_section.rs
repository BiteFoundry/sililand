//! Phase A1: the vertical cross-section (\`X\`). The slicing engine on
//! hand-built hierarchies, the stack roles of the PDK presets and layer maps,
//! the dock's keys, mouse, Inspector and slice cache, and its marks on Sixel
//! and Kitty panes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui_image::picker::Picker;
use sililand::export::cross_section::export_cross_section_svg;
use sililand::export::svg::SvgTheme;
use sililand::ir::{Design, DesignRef};
use sililand::phys::{
    Affine2d, ArrayGrid, CellRef, CongestionMap, CrossProbeMap, CrossSection, CrossSpan, DrcGeom,
    DrcReport, DrcViolation, NetParasitics, PdkPreset, PdkStack, PhysCellDef, PhysGeom, PhysRef,
    PhysShape, PhysicalLayout, SpefSummary, StackLayer, StackRole, chip_aabb_to_world,
    chip_to_world, classify_stack, load_def, load_gds, load_lef,
};
use sililand::render::{SurfaceKind, TerminalCaps, create_surface};
use sililand::scene::{Aabb, Layer, LayerId, Point};
use sililand::tui::{
    App, CrossSectionState, CutPick, Focus, Modal, Ruler, ViewMode, ViewerOptions,
};
use sililand::vcd::{LogicVal, VcdData};
use sililand::verilog::{ParseOptions, parse_verilog};

#[path = "common/gds_gen.rs"]
mod gds_gen;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn sky130() -> Vec<Layer> {
    PdkStack::from_preset(PdkPreset::Sky130).layers
}

fn layer(name: &str) -> LayerId {
    (sky130().iter())
        .find(|l| l.name == name)
        .unwrap_or_else(|| panic!("no layer {name}"))
        .id
}

fn shape(name: &str, geom: PhysGeom) -> PhysShape {
    PhysShape {
        layer: layer(name),
        ref_id: None,
        geom,
    }
}

fn rect(name: &str, (x0, y0): (f64, f64), (x1, y1): (f64, f64)) -> PhysShape {
    shape(name, PhysGeom::Rect(Aabb::new(x0, y0, x1, y1)))
}

fn poly(name: &str, pts: &[(f64, f64)]) -> PhysShape {
    let pts = pts.iter().map(|&(x, y)| Point::new(x, y)).collect();
    shape(name, PhysGeom::polygon(pts))
}

fn via(name: &str, (x, y): (f64, f64)) -> PhysShape {
    shape(name, PhysGeom::Via(Point::new(x, y)))
}

fn owned(s: PhysShape, owner: PhysRef) -> PhysShape {
    PhysShape {
        ref_id: Some(owner),
        ..s
    }
}

/// \`(cols, rows, col_step, row_step)\` of an \`AREF\`.
type Grid = (u32, u32, (f64, f64), (f64, f64));

/// A placement of \`cells[cell]\` in chip coordinates, GDS style.
fn place(
    cells: &[PhysCellDef],
    cell: usize,
    (x, y): (f64, f64),
    angle_deg: f64,
    reflect_x: bool,
    mag: f64,
    grid: Option<Grid>,
) -> CellRef {
    let origin = Point::new(x, y);
    let one =
        Affine2d::from_gds(origin, angle_deg, reflect_x, mag).apply_aabb(cells[cell].local_bbox);
    let array = grid.map(|(cols, rows, (cx, cy), (rx, ry))| {
        Box::new(ArrayGrid {
            cols,
            rows,
            col_step: Point::new(cx, cy),
            row_step: Point::new(rx, ry),
        })
    });
    let (cols, rows, (cx, cy), (rx, ry)) = grid.unwrap_or((1, 1, (0.0, 0.0), (0.0, 0.0)));
    let corner = |c: u32, r: u32| {
        let (dx, dy) = (
            f64::from(c) * cx + f64::from(r) * rx,
            f64::from(c) * cy + f64::from(r) * ry,
        );
        Aabb::new(
            one.min_x + dx,
            one.min_y + dy,
            one.max_x + dx,
            one.max_y + dy,
        )
    };
    let parent_bbox = [(0, 0), (cols - 1, 0), (0, rows - 1), (cols - 1, rows - 1)]
        .map(|(c, r)| corner(c, r))
        .into_iter()
        .reduce(Aabb::union)
        .unwrap();
    CellRef {
        cell_idx: cell,
        comp_id: None,
        origin,
        angle_deg,
        reflect_x,
        mag,
        array,
        parent_bbox,
    }
}

/// A layout of \`cells\`, the last one on top, on the sky130 layers.
fn chip(cells: Vec<PhysCellDef>) -> PhysicalLayout {
    let top = cells.len() - 1;
    PhysicalLayout {
        title: "xsec".into(),
        top_cell: top,
        bounds: chip_aabb_to_world(cells[top].local_bbox),
        layers: sky130(),
        cells,
        components: Vec::new(),
        nets: Vec::new(),
        divider_char: '/',
        bus_bit_chars: ('[', ']'),
        die_map: None,
        synthetic_components: false,
    }
}

/// The cut between chip points \`a\` and \`b\`, handed over in world
/// coordinates (\`+Y\` down) as the viewer does.
fn cut(p: &PhysicalLayout, a: (f64, f64), b: (f64, f64)) -> CrossSection {
    p.slice_cross_section(
        Point::new(a.0, -a.1),
        Point::new(b.0, -b.1),
        None,
        None,
        None,
    )
}

fn row<'a>(s: &'a CrossSection, name: &str) -> &'a [CrossSpan] {
    let id = layer(name);
    let i = (s.stack.iter())
        .position(|l| l.id == id)
        .unwrap_or_else(|| panic!("{name} is not in the stack"));
    &s.spans_by_layer[i]
}

fn spans(s: &CrossSection, name: &str) -> Vec<(f64, f64)> {
    row(s, name).iter().map(|s| (s.t0, s.t1)).collect()
}

#[track_caller]
fn same(got: &[(f64, f64)], want: &[(f64, f64)]) {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let ok = got.len() == want.len()
        && (got.iter().zip(want)).all(|(g, w)| close(g.0, w.0) && close(g.1, w.1));
    assert!(ok, "got {got:?}, want {want:?}");
}

#[test]
fn cross_section_geometry_and_hierarchy_exact_shapes() {
    let top = PhysCellDef::new(
        "top",
        vec![
            rect("li1", (2.0, 0.0), (4.0, 10.0)),
            // A U: two prongs above y = 3.
            poly(
                "met1",
                &[
                    (0.0, 0.0),
                    (10.0, 0.0),
                    (10.0, 10.0),
                    (7.0, 10.0),
                    (7.0, 3.0),
                    (3.0, 3.0),
                    (3.0, 10.0),
                    (0.0, 10.0),
                ],
            ),
            poly("met2", &[(5.0, 0.0), (10.0, 5.0), (5.0, 10.0), (0.0, 5.0)]),
            poly("met3", &[(0.0, 0.0), (4.0, 0.0), (4.0, 5.0), (0.0, 5.0)]),
            rect("met4", (0.0, 0.0), (4.0, 5.0)),
        ],
        Vec::new(),
    );
    let p = chip(vec![top]);
    // From x = -5 to 15 at y = 5: t = (x + 5) / 20.
    let s = cut(&p, (-5.0, 5.0), (15.0, 5.0));
    assert_eq!(
        (s.a, s.b, s.length_um),
        (Point::new(-5.0, 5.0), Point::new(15.0, 5.0), 20.0)
    );
    assert_eq!(s.spans_by_layer.len(), s.stack.len());
    same(&spans(&s, "li1"), &[(0.35, 0.45)]);
    same(&spans(&s, "met1"), &[(0.25, 0.4), (0.6, 0.75)]);
    // Through the rhombus's side vertices; along the top edge, as the rectangle.
    same(&spans(&s, "met2"), &[(0.25, 0.75)]);
    same(&spans(&s, "met3"), &[(0.25, 0.45)]);
    same(&spans(&s, "met4"), &[(0.25, 0.45)]);
    // Backwards: [1 - t1, 1 - t0].
    same(
        &spans(&cut(&p, (15.0, 5.0), (-5.0, 5.0)), "li1"),
        &[(0.55, 0.65)],
    );
    // Touching the rhombus's top vertex, along the prongs' tops.
    let top = cut(&p, (-5.0, 10.0), (15.0, 10.0));
    same(&spans(&top, "met2"), &[(0.5, 0.5)]);
    same(&spans(&top, "met1"), &[(0.25, 0.4), (0.6, 0.75)]);
    // Along the U's inner floor: the whole width.
    same(
        &spans(&cut(&p, (-5.0, 3.0), (15.0, 3.0)), "met1"),
        &[(0.25, 0.75)],
    );
    // Ends inside shapes clip to [0, 1].
    let inside = cut(&p, (3.0, 5.0), (8.0, 5.0));
    same(&spans(&inside, "li1"), &[(0.0, 0.2)]);
    same(&spans(&inside, "met2"), &[(0.0, 1.0)]);

    // A hidden layer leaves the stack.
    let mut hidden = p.clone();
    for l in hidden.layers.iter_mut().filter(|l| l.name == "met4") {
        l.visible = false;
    }
    let s = cut(&hidden, (-5.0, 5.0), (15.0, 5.0));
    assert!(s.stack.iter().all(|l| l.name != "met4"));
    assert_eq!(s.spans_by_layer.len(), s.stack.len());
}

#[test]
fn cross_section_geometry_and_hierarchy_transforms() {
    let mut cells = vec![PhysCellDef::new(
        "leaf",
        vec![rect("met1", (0.0, 0.0), (1.0, 2.0))],
        Vec::new(),
    )];
    // The leaf reflected, half a micron up.
    let mid = place(&cells, 0, (0.0, 0.5), 0.0, true, 1.0, None);
    cells.push(PhysCellDef::new("mid", Vec::new(), vec![mid]));
    let refs = vec![
        place(&cells, 0, (10.0, 0.0), 90.0, false, 2.0, None),
        place(&cells, 0, (20.0, 0.0), 0.0, true, 1.0, None),
        place(&cells, 0, (30.0, 0.0), 45.0, false, 1.0, None),
        place(&cells, 1, (50.0, 0.0), 90.0, false, 2.0, None),
    ];
    cells.push(PhysCellDef::new("top", Vec::new(), refs));
    let p = chip(cells);
    let s = cut(&p, (0.0, 1.0), (60.0, 1.0));
    let r2 = 2f64.sqrt();
    // Turned and doubled: x 6..10; turned 45°: x 29..29+√2; nested: x 49..53.
    let want = [(6.0, 10.0), (29.0, 29.0 + r2), (49.0, 53.0)].map(|(a, b)| (a / 60.0, b / 60.0));
    same(&spans(&s, "met1"), &want);
    // The reflected leaf lies below y = 0.
    same(
        &spans(&cut(&p, (0.0, -1.0), (60.0, -1.0)), "met1"),
        &[(20.0 / 60.0, 21.0 / 60.0)],
    );
}

/// \`layout\` with every cell rebuilt without its indexes.
fn unindexed(layout: &PhysicalLayout) -> PhysicalLayout {
    let mut p = layout.clone();
    for c in &mut p.cells {
        let shapes = c.shapes().map(|s| s.into_owned()).collect();
        *c = PhysCellDef::new_unindexed(
            c.name.clone(),
            shapes,
            c.decoded_refs(&layout.cells).collect(),
        );
    }
    p
}

#[test]
fn cross_section_geometry_and_hierarchy_arrays_and_indexes() {
    let mut cells = vec![PhysCellDef::new(
        "leaf",
        vec![rect("met1", (0.0, 0.0), (0.5, 0.5))],
        Vec::new(),
    )];
    let three = place(
        &cells,
        0,
        (0.0, 0.0),
        0.0,
        false,
        1.0,
        Some((3, 1, (4.0, 0.0), (0.0, 1.0))),
    );
    cells.push(PhysCellDef::new("row", Vec::new(), vec![three]));
    let refs = vec![
        // Columns stepping left, rows up.
        place(
            &cells,
            0,
            (10.0, 0.0),
            0.0,
            false,
            1.0,
            Some((3, 2, (-3.0, 0.0), (0.0, 4.0))),
        ),
        // Both steps along x: one line of six.
        place(
            &cells,
            0,
            (20.0, 0.0),
            0.0,
            false,
            1.0,
            Some((3, 2, (2.0, 0.0), (1.0, 0.0))),
        ),
        // An array in a cell turned and doubled: x 39..40, y 0..1, 8..9, 16..17.
        place(&cells, 1, (40.0, 0.0), 90.0, false, 2.0, None),
    ];
    cells.push(PhysCellDef::new("top", Vec::new(), refs));
    let p = chip(cells);
    let at = |x: f64| (x / 50.0, (x + 0.5) / 50.0);
    let turned = (39.0 / 50.0, 40.0 / 50.0);
    let mut want: Vec<_> = [4.0, 7.0, 10.0, 20.0, 21.0, 22.0, 23.0, 24.0, 25.0]
        .map(at)
        .to_vec();
    want.push(turned);
    same(&spans(&cut(&p, (0.0, 0.25), (50.0, 0.25)), "met1"), &want);
    same(
        &spans(&cut(&p, (0.0, 4.25), (50.0, 4.25)), "met1"),
        &[at(4.0), at(7.0), at(10.0)],
    );
    same(
        &spans(&cut(&p, (39.5, -1.0), (39.5, 19.0)), "met1"),
        &[(0.05, 0.1), (0.45, 0.5), (0.85, 0.9)],
    );

    // Past 64 placements a cell finds them through its own index.
    let leaf = p.cells[0].clone();
    let many = (0..100)
        .map(|i| {
            place(
                std::slice::from_ref(&leaf),
                0,
                (f64::from(i), 0.0),
                0.0,
                false,
                1.0,
                None,
            )
        })
        .collect();
    let wide = chip(vec![leaf, PhysCellDef::new("top", Vec::new(), many)]);
    same(
        &spans(&cut(&wide, (10.2, 0.25), (12.2, 0.25)), "met1"),
        &[(0.0, 0.15), (0.4, 0.65), (0.9, 1.0)],
    );
    // Without indexes every cell is scanned whole, to the same result.
    for (layout, a, b) in [
        (&p, (0.0, 0.25), (50.0, 0.25)),
        (&p, (39.5, -1.0), (39.5, 19.0)),
        (&wide, (10.2, 0.25), (12.2, 0.25)),
    ] {
        assert_eq!(cut(&unindexed(layout), a, b), cut(layout, a, b));
    }
}

#[test]
fn cross_section_geometry_and_hierarchy_vias_owners_drc_and_depth() {
    let (n0, n1, n2) = (PhysRef::Net(0), PhysRef::Net(1), PhysRef::Net(2));
    let mut cells = vec![
        // A via a quarter micron above its cell's origin.
        PhysCellDef::new("contact", vec![via("via", (0.0, 0.25))], Vec::new()),
        PhysCellDef::new(
            "block",
            vec![
                rect("met2", (0.0, 4.0), (1.0, 6.0)),
                owned(rect("met2", (1.0, 4.0), (1.5, 6.0)), n2),
            ],
            Vec::new(),
        ),
    ];
    let refs = vec![
        // Halved: 0.125 µm from the line, on it; doubled: 0.5 µm, off it.
        place(&cells, 0, (3.0, 5.0), 0.0, false, 0.5, None),
        place(&cells, 0, (7.0, 5.0), 0.0, false, 2.0, None),
        CellRef {
            comp_id: Some(7),
            ..place(&cells, 1, (2.0, 0.0), 0.0, false, 1.0, None)
        },
    ];
    let shapes = vec![
        via("via", (5.0, 5.1)),
        via("via", (6.0, 5.2)),
        // Past B: 0.1 µm from its end, then 0.2 µm.
        via("via", (10.1, 5.0)),
        via("via", (10.2, 5.0)),
        owned(rect("met1", (1.0, 4.0), (5.0, 6.0)), n0),
        owned(rect("met1", (2.0, 4.0), (3.0, 6.0)), n1),
        owned(rect("met1", (4.0, 4.0), (6.0, 6.0)), n0),
        owned(rect("met1", (6.0, 4.0), (7.0, 6.0)), n0),
        rect("li1", (8.0, 0.0), (9.0, 10.0)),
    ];
    cells.push(PhysCellDef::new("top", shapes, refs));
    let p = chip(cells);
    let s = cut(&p, (0.0, 5.0), (10.0, 5.0));
    same(
        &spans(&s, "via"),
        &[(0.285, 0.315), (0.485, 0.515), (0.995, 1.0)],
    );
    // Net 0 joins across net 1 and where its pieces touch.
    let met1: Vec<_> = row(&s, "met1")
        .iter()
        .map(|s| (s.ref_id, s.design_ref))
        .collect();
    same(&spans(&s, "met1"), &[(0.1, 0.7), (0.2, 0.3)]);
    assert_eq!(
        met1,
        [
            (Some(n0), Some(DesignRef::PhysicalNet(0))),
            (Some(n1), Some(DesignRef::PhysicalNet(1))),
        ]
    );
    // A component's shapes are its own unless they name a net.
    same(&spans(&s, "met2"), &[(0.2, 0.3), (0.3, 0.35)]);
    let met2: Vec<_> = row(&s, "met2")
        .iter()
        .map(|s| (s.ref_id, s.design_ref))
        .collect();
    assert_eq!(
        met2,
        [
            (
                Some(PhysRef::Component(7)),
                Some(DesignRef::PhysicalCell(7))
            ),
            (Some(n2), Some(DesignRef::PhysicalNet(2))),
        ]
    );
    // A cut shorter than a via: the whole of it.
    same(
        &spans(&cut(&p, (4.96, 5.0), (5.04, 5.0)), "via"),
        &[(0.0, 1.0)],
    );

    // DRC boxes are chip coordinates already.
    let violation = |b: Aabb| DrcViolation {
        rule_idx: 0,
        geom: DrcGeom::Box(b),
        bbox_um: b,
    };
    let drc = DrcReport {
        violations: vec![
            violation(Aabb::new(4.0, 4.0, 6.0, 6.0)),
            violation(Aabb::new(4.0, -6.0, 6.0, -4.0)),
        ],
        ..DrcReport::default()
    };
    let (a, b) = (Point::new(0.0, -5.0), Point::new(10.0, -5.0));
    let s = p.slice_cross_section(a, b, None, None, Some(&drc));
    same(&s.drc_spans, &[(0.4, 0.6)]);

    // Depth 0: the top's own shapes, nothing of its cells, not even a box.
    let shallow = p.slice_cross_section(a, b, Some(0), None, None);
    same(&spans(&shallow, "via"), &[(0.485, 0.515), (0.995, 1.0)]);
    same(&spans(&shallow, "li1"), &[(0.8, 0.9)]);
    assert!(row(&shallow, "met2").is_empty());
    let busy: usize = shallow.spans_by_layer.iter().map(Vec::len).sum();
    assert_eq!(busy, 2 + 2 + 1);

    // No length, or no number: an empty stack of rows, no panic.
    for (a, b) in [(a, a), (Point::new(f64::NAN, 0.0), b)] {
        let s = p.slice_cross_section(a, b, None, None, Some(&drc));
        assert_eq!(s.spans_by_layer.len(), s.stack.len());
        assert!(s.spans_by_layer.iter().all(Vec::is_empty) && s.drc_spans.is_empty());
    }
}

fn named<'a>(stack: &'a [StackLayer], name: &str) -> &'a StackLayer {
    (stack.iter())
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .unwrap_or_else(|| panic!("{name} is not in the stack"))
}

/// The conductors cut \`name\` joins, by name.
fn joins(stack: &[StackLayer], name: &str) -> (String, String) {
    let cut = named(stack, name);
    assert_eq!(cut.role, StackRole::Cut, "{name}");
    let name = |id: Option<LayerId>| {
        (stack.iter())
            .find(|s| Some(s.id) == id)
            .map_or_else(String::new, |s| s.name.to_string())
    };
    (name(cut.connects_below), name(cut.connects_above))
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.to_string(), b.to_string())
}

#[test]
fn cross_section_stack_classification_presets_and_layer_maps() {
    use StackRole::{Cut, Feol, Mask, Metal, Well};
    let sky = classify_stack(&sky130());
    assert!(
        sky.windows(2).all(|w| w[0].z_order <= w[1].z_order),
        "bottom first"
    );
    assert!(
        sky.iter()
            .all(|s| !s.name.eq_ignore_ascii_case("prboundary"))
    );
    for (name, role) in [
        ("nwell", Well),
        ("nsdm", Well),
        ("psdm", Well),
        ("diff", Feol),
        ("tap", Feol),
        ("poly", Feol),
        ("npc", Mask),
        ("licon", Cut),
        ("li1", Metal),
        ("mcon", Cut),
        ("met1", Metal),
        ("via4", Cut),
        ("met5", Metal),
    ] {
        assert_eq!(named(&sky, name).role, role, "{name}");
    }
    // licon reaches past npc, a mask, to poly.
    assert_eq!(joins(&sky, "licon"), pair("poly", "li1"));
    assert_eq!(joins(&sky, "mcon"), pair("li1", "met1"));
    assert_eq!(joins(&sky, "via"), pair("met1", "met2"));
    assert_eq!(joins(&sky, "via4"), pair("met4", "met5"));
    let short = |s: &[StackLayer], n: &str| named(s, n).short.to_string();
    assert_eq!([short(&sky, "met1"), short(&sky, "via2")], ["M1", "V2"]);

    let ihp = classify_stack(&PdkStack::from_preset(PdkPreset::Sg13g2).layers);
    for (name, role) in [
        ("NWell", Well),
        ("nSD", Well),
        ("pSD", Well),
        ("Activ", Feol),
        ("GatPoly", Feol),
        ("Metal1", Metal),
        ("TopMetal2", Metal),
    ] {
        assert_eq!(named(&ihp, name).role, role, "{name}");
    }
    assert_eq!(joins(&ihp, "Cont"), pair("GatPoly", "Metal1"));
    assert_eq!(joins(&ihp, "Via4"), pair("Metal4", "Metal5"));
    assert_eq!(joins(&ihp, "TopVia1"), pair("Metal5", "TopMetal1"));
    assert_eq!(joins(&ihp, "TopVia2"), pair("TopMetal1", "TopMetal2"));
    assert_eq!(
        [
            short(&ihp, "TopMetal1"),
            short(&ihp, "TopVia2"),
            short(&ihp, "Metal5")
        ],
        ["TM1", "TV2", "M5"]
    );

    let generic = classify_stack(&PdkStack::from_preset(PdkPreset::Generic).layers);
    assert_eq!(named(&generic, "active").role, Feol);
    assert_eq!(joins(&generic, "contact"), pair("poly", "metal1"));
    assert_eq!(joins(&generic, "via1"), pair("metal1", "metal2"));

    for map in [
        "fixtures/synopsys/mini_pdk.tf",
        "fixtures/synopsys/mini_pdk.map",
    ] {
        let stack = classify_stack(&PdkStack::from_layer_map_file(&fixture(map)).unwrap().layers);
        assert!(
            stack
                .iter()
                .all(|s| !s.name.eq_ignore_ascii_case("prboundary")),
            "{map}"
        );
        assert_eq!(named(&stack, "li1").role, Metal, "{map}");
        assert_eq!(joins(&stack, "via"), pair("met1", "met2"), "{map}");
        assert_eq!(joins(&stack, "via3"), pair("met3", "met4"), "{map}");
    }
}

#[test]
fn cross_section_stack_classification_wells_first_and_markers_out() {
    use StackRole::{Mask, Metal, Well};
    // sky130: pwell under nwell and everything else, hvtp a mask no cut
    // reaches, the markers and text left out.
    let sky = classify_stack(&sky130());
    let at = |n: &str| (sky.iter().position(|s| s.name == n)).unwrap_or_else(|| panic!("{n}"));
    assert_eq!(
        (named(&sky, "pwell").role, named(&sky, "hvtp").role),
        (Well, Mask)
    );
    for above in [
        "nwell", "diff", "poly", "met1", "met2", "met3", "met4", "met5",
    ] {
        assert!(at("pwell") < at(above), "{above}");
    }
    let hvtp = named(&sky, "hvtp").id;
    assert!((sky.iter()).all(|s| s.connects_below != Some(hvtp) && s.connects_above != Some(hvtp)));
    for marker in ["areaid", "text", "outline", "poly_short"] {
        assert!(sky.iter().all(|s| s.name != marker), "{marker}");
    }
    // Nor do they, or the wells, count as metal for congestion.
    let aux = [
        "pwell",
        "nwell",
        "hvtp",
        "areaid",
        "text",
        "outline",
        "poly_short",
    ];
    let shapes = aux.map(|n| rect(n, (0.0, 0.0), (10.0, 10.0))).to_vec();
    let p = chip(vec![PhysCellDef::new("top", shapes, Vec::new())]);
    assert_eq!(CongestionMap::build(&p), None);

    // A DEF pwell a preset lacks lands above its top metal, yet stays with
    // the wells, under everything that is not one.
    for preset in [PdkPreset::Generic, PdkPreset::Sg13g2] {
        let mut pdk = PdkStack::from_preset(preset);
        let top_z = pdk.layers.iter().map(|l| l.z_order).max().unwrap();
        let pwell = pdk.resolve_def("pwell");
        let stack = classify_stack(&pdk.layers);
        let i = stack.iter().position(|s| s.id == pwell).unwrap();
        assert!(
            stack[i].role == Well && stack[i].z_order > top_z,
            "{preset:?}"
        );
        assert!(stack[..=i].iter().all(|s| s.role == Well), "{preset:?}");
        assert!(stack[i + 1..].iter().all(|s| s.role != Well), "{preset:?}");
        assert!(stack[i + 1..].iter().any(|s| s.role == Metal), "{preset:?}");
        assert!(
            (stack[i + 1..].windows(2)).all(|w| w[0].z_order <= w[1].z_order),
            "{preset:?}"
        );
    }
}

/// The pairs `orfs-gcd` draws besides its routing, on a 10 x 2 µm strip:
/// nwell drawing, pin and label, pwell pin and label, the hvtp implant,
/// areaid, text, outline and poly_short, then met1 and datatypes 7 and 12
/// of a layer 99 the preset lacks.
fn write_aux_gds(path: &Path) {
    use gds21::{GdsBoundary, GdsElement, GdsLibrary, GdsPoint, GdsStruct, GdsTextElem};
    let rect = |layer, datatype, (x0, x1): (i32, i32)| {
        let xy = GdsPoint::vec(&[(x0, 0), (x1, 0), (x1, 2_000), (x0, 2_000), (x0, 0)]);
        GdsElement::GdsBoundary(GdsBoundary {
            layer,
            datatype,
            xy,
            ..Default::default()
        })
    };
    let text = |layer, texttype| {
        GdsElement::GdsTextElem(GdsTextElem {
            string: "VPB".into(),
            layer,
            texttype,
            xy: GdsPoint::new(500, 1_000),
            ..Default::default()
        })
    };
    let mut top = GdsStruct::new("TOP");
    top.elems = vec![
        rect(64, 20, (0, 4_000)),
        rect(64, 16, (500, 1_500)),
        text(64, 5),
        rect(122, 16, (5_000, 6_000)),
        text(64, 59),
        rect(78, 44, (0, 4_000)),
        rect(81, 4, (0, 10_000)),
        text(83, 44),
        rect(236, 0, (0, 10_000)),
        rect(66, 15, (2_000, 2_500)),
        rect(68, 20, (0, 10_000)),
        rect(99, 7, (1_000, 2_000)),
        rect(99, 12, (3_000, 4_000)),
    ];
    let mut lib = GdsLibrary::new("aux");
    lib.structs = vec![top];
    lib.save(path).unwrap();
}

#[test]
fn cross_section_stack_classification_sky130_gds_aux_layers_and_datatypes() {
    use StackRole::{Mask, Metal, Well};
    let p = generated("aux", "gds", write_aux_gds);
    let names: Vec<&str> = p.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "areaid",
            "text",
            "outline",
            "pwell",
            "nwell",
            "hvtp",
            "poly_short",
            "met1",
            "L99/7",
            "L99/12"
        ]
    );
    // nwell's drawing, pin and label, and pwell's pin and label, each one layer.
    let top = &p.cells[p.top_cell];
    let count = |n: &str| (top.shapes()).filter(|s| s.layer == layer(n)).count();
    assert_eq!([count("nwell"), count("pwell")], [3, 2]);

    let s = cut(&p, (-1.0, 1.0), (11.0, 1.0));
    let stack: Vec<_> = (s.stack.iter())
        .map(|l| (l.name.as_str(), l.short.as_str(), l.role))
        .collect();
    assert_eq!(
        stack,
        [
            ("pwell", "PWELL", Well),
            ("nwell", "NWELL", Well),
            ("hvtp", "HVTP", Mask),
            ("met1", "M1", Metal),
            ("L99/7", "L99/7", Metal),
            ("L99/12", "L99/12", Metal),
        ]
    );
    same(&spans(&s, "pwell"), &[(6.0 / 12.0, 7.0 / 12.0)]);
    same(&spans(&s, "nwell"), &[(1.0 / 12.0, 5.0 / 12.0)]);
    // The unmapped metals still count for congestion; hvtp and the markers do not.
    assert_eq!(CongestionMap::build(&p).unwrap().contributed_shapes, 3);

    // The SVG labels each row with its whole name, bottom first.
    let svg = export_cross_section_svg(&s, SvgTheme::Dark, false);
    let at = |n: &str| (svg.find(&format!(">{n}</text>"))).unwrap_or_else(|| panic!("{n}\n{svg}"));
    let rows = ["pwell", "nwell", "hvtp", "met1", "L99/7", "L99/12"].map(at);
    assert!(rows.is_sorted(), "{svg}");
    assert!(!svg.contains(">L99</text>") && !svg.contains(">L99/1</text>"));

    // The dock's five columns end a longer name in an ellipsis.
    let mut h = Harness::new(App::new_layout(p, None), 160, 60);
    assert!(h.press('X'));
    let plot = h.cs().plot_area;
    let labels: Vec<String> = (plot.top()..plot.top() + 7)
        .map(|y| h.text(Rect::new(plot.x - 6, y, 5, 1)).trim().to_string())
        .collect();
    assert_eq!(
        labels,
        ["L99/…", "L99/7", "M1", "HVTP", "NWELL", "PWELL", "Si"]
    );
}

struct Harness {
    app: App,
    term: Terminal<TestBackend>,
}

impl Harness {
    fn new(app: App, w: u16, h: u16) -> Self {
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(w, h)).unwrap(),
        };
        h.draw();
        h
    }

    fn resize(&mut self, w: u16, h: u16) {
        self.term = Terminal::new(TestBackend::new(w, h)).unwrap();
        self.draw();
    }

    fn draw(&mut self) -> String {
        let app = &mut self.app;
        self.term.draw(|f| app.render(f)).unwrap();
        self.text(self.term.backend().buffer().area)
    }

    fn text(&self, area: Rect) -> String {
        let buf = self.term.backend().buffer();
        let mut out = String::new();
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn key(&mut self, code: KeyCode) -> bool {
        let used = self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw();
        used
    }

    fn press(&mut self, c: char) -> bool {
        self.key(KeyCode::Char(c))
    }

    fn mouse(&mut self, kind: MouseEventKind, (column, row): (u16, u16)) {
        self.app.handle_mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
        self.draw();
    }

    fn click(&mut self, at: (u16, u16)) {
        self.mouse(MouseEventKind::Down(MouseButton::Left), at);
        self.mouse(MouseEventKind::Up(MouseButton::Left), at);
    }

    fn cs(&self) -> &CrossSectionState {
        self.app.cross_section().expect("a cut line")
    }

    /// The world point under a cell of pane \`right\`.
    fn world(&self, right: bool, (x, y): (u16, u16)) -> Point {
        let c = if right {
            self.app.right_canvas()
        } else {
            self.app.canvas()
        };
        let (sx, sy) = (f64::from(x - c.x) + 0.5, f64::from(y - c.y) + 0.5);
        self.app.render_camera(right).screen_to_world(sx, sy)
    }
}

/// Top colour of the dock's stack row labelled \`label\`, at plot column \`x\`.
fn stack_top(h: &Harness, label: &str, x: u16) -> Color {
    let plot = h.cs().plot_area;
    let buf = h.term.backend().buffer();
    let y = (plot.top()..plot.bottom())
        .find(|&y| h.text(Rect::new(plot.x - 6, y, 5, 1)).trim() == label)
        .unwrap_or_else(|| panic!("no row {label}"));
    buf[(plot.x + x, y)].fg
}

#[test]
fn cross_section_stack_classification_hidden_metal_never_bridges() {
    let names = ["met1", "via", "met2", "via2", "met3"];
    let shapes = names.map(|n| rect(n, (0.0, 40.0), (100.0, 60.0))).to_vec();
    let mut p = chip(vec![PhysCellDef::new("top", shapes, Vec::new())]);
    p.layers.retain(|l| names.contains(&l.name.as_str()));
    let c = p.layers.iter().find(|l| l.name == "via").unwrap().color;
    let via_color = Color::Rgb(c.r, c.g, c.b);
    let mut h = Harness::new(App::new_layout(p, None), 120, 40);
    assert!(h.press('X'));
    // met1 and met2 both under the via: it joins them.
    assert_eq!(stack_top(&h, "VIA", 2), via_color);

    let phys = h.app.layout.phys.as_mut().unwrap();
    let met2 = phys.layers.iter_mut().find(|l| l.name == "met2").unwrap();
    met2.visible = false;
    let met2 = met2.id;
    h.draw();
    let section = h.cs().section().unwrap();
    assert!(section.stack.iter().all(|s| s.id != met2));
    // Still met1 to met2 with met2 hidden, so drawn alone, never up to met3.
    assert_eq!(named(&section.stack, "via").connects_above, Some(met2));
    assert_eq!(stack_top(&h, "VIA", 2), Color::Rgb(22, 26, 34));
}

fn sample_chip() -> PhysicalLayout {
    load_gds(
        &fixture("fixtures/layout/sample_chip.gds"),
        None,
        PdkPreset::Sky130,
    )
    .unwrap()
}

fn alu() -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![fixture("fixtures/verilog/02_alu_hier.v")],
        ..Default::default()
    })
    .unwrap()
}

fn alu_split(w: u16, h: u16) -> Harness {
    let lef = load_lef(&[fixture("fixtures/layout/alu_sky130.lef")]).unwrap();
    let phys = load_def(
        &fixture("fixtures/layout/alu_sky130.def"),
        Some(&lef),
        PdkPreset::Sky130,
    )
    .unwrap();
    let design = alu();
    let top = design.primary_top().unwrap();
    let xprobe = CrossProbeMap::build(&design, top, &phys);
    Harness::new(App::new_layout(phys, Some((design, xprobe))), w, h)
}

#[track_caller]
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

#[test]
fn cross_section_tui_interaction_and_inspector_picking_and_closing() {
    let mut h = Harness::new(App::new_layout(sample_chip(), None), 120, 40);
    assert!(h.press('X'));
    assert_eq!(h.app.focus, Focus::CrossSection);
    // 40% of the 38 rows between the bars, right above the status line.
    assert_eq!(h.cs().area.height, 15);
    assert_eq!(h.cs().area.bottom() + 1, 40);
    assert_eq!(h.app.canvas().height, 21);

    // p, then A and B; a drag and a B on A pick nothing.
    let canvas = h.app.canvas();
    let at = |dx: u16, dy: u16| (canvas.x + dx, canvas.y + dy);
    assert!(h.press('p'));
    assert_eq!(h.cs().pick, CutPick::PickA);
    h.mouse(MouseEventKind::Down(MouseButton::Left), at(10, 5));
    assert_eq!(
        h.app.focus,
        Focus::CrossSection,
        "picking keeps the dock focused"
    );
    h.mouse(MouseEventKind::Drag(MouseButton::Left), at(14, 5));
    h.mouse(MouseEventKind::Up(MouseButton::Left), at(14, 5));
    assert_eq!(h.cs().pick, CutPick::PickA);
    let pa = h.world(false, at(10, 5));
    h.click(at(10, 5));
    assert_eq!(h.cs().pick, CutPick::PickB(pa));
    let line = (h.cs().a, h.cs().b);
    h.click(at(10, 5));
    assert_eq!(h.cs().pick, CutPick::PickB(pa));
    assert!(h.app.status.contains("B is on A"), "{}", h.app.status);
    assert_eq!((h.cs().a, h.cs().b), line);
    let pb = h.world(false, at(40, 12));
    h.click(at(40, 12));
    assert_eq!(h.cs().pick, CutPick::Idle);
    assert_eq!((h.cs().a, h.cs().b), (pa, pb));
    assert_eq!(h.app.focus, Focus::CrossSection);

    // d and p each end the other's wait for clicks.
    h.press('p');
    h.press('d');
    assert_eq!(h.cs().pick, CutPick::Idle);
    assert!(h.app.ruler.is_some_and(|r| r.a.is_none()));
    h.press('p');
    assert_eq!(h.cs().pick, CutPick::PickA);
    assert!(h.app.ruler.is_none());
    // Esc ends the pick, then the cut line and its dock.
    h.key(KeyCode::Esc);
    assert_eq!(h.cs().pick, CutPick::Idle);
    h.key(KeyCode::Esc);
    assert!(h.app.cross_section().is_none());
    assert_eq!((h.app.focus, h.app.canvas().height), (Focus::Canvas, 36));

    // Only a finished ruler becomes the cut line; X closes it again.
    let (ra, rb) = (h.world(false, at(5, 3)), h.world(false, at(50, 20)));
    h.app.ruler = Some(Ruler {
        right: false,
        a: Some(ra),
        b: None,
    });
    h.press('X');
    assert_ne!(h.cs().a, ra);
    assert!(h.app.ruler.is_some());
    assert!(h.press('X'));
    assert!(h.app.cross_section().is_none());
    h.app.ruler = Some(Ruler {
        right: false,
        a: Some(ra),
        b: Some(rb),
    });
    h.press('X');
    assert_eq!((h.cs().a, h.cs().b, h.app.ruler), (ra, rb, None));

    // 12 to 16 rows on large screens, scrolled bands on 80 x 24, none at all
    // without room for 4 canvas rows, focus and clicks going back.
    for (w, rows, dock) in [(160, 60, 16), (80, 24, 8)] {
        h.resize(w, rows);
        assert_eq!(h.cs().area.height, dock, "{w}x{rows}");
    }
    let dock = h.text(h.cs().area);
    assert!(
        dock.contains("▲") && !dock.contains("▼") && dock.contains("0.0 µm"),
        "{dock}"
    );
    h.key(KeyCode::PageUp);
    assert_eq!(h.cs().scroll_row, 1);
    assert!(h.text(h.cs().area).contains("▼"));
    h.resize(120, 11);
    assert_eq!(
        (h.cs().area, h.cs().plot_area),
        (Rect::default(), Rect::default())
    );
    assert_eq!(h.app.focus, Focus::Canvas);
    for _ in 0..6 {
        h.key(KeyCode::Tab);
        assert_ne!(h.app.focus, Focus::CrossSection);
    }

    // No cut line over a schematic, nor over P&R.
    let mut pnr = Harness::new(App::new(alu()), 120, 40);
    pnr.press('v');
    assert_eq!(pnr.app.view_mode(), ViewMode::Pnr);
    assert!(!pnr.press('X'));
    assert!(pnr.app.cross_section().is_none());
}

/// The spans the cursor's column crosses, topmost layer first.
fn under(cs: &CrossSectionState) -> Vec<CrossSpan> {
    let half = 0.5 / f64::from(cs.plot_area.width - 1);
    let (lo, hi) = (cs.cursor_t - half, cs.cursor_t + half);
    let rows = cs.section().unwrap().spans_by_layer.iter().rev();
    rows.flatten()
        .filter(|s| s.t0 <= hi && s.t1 >= lo)
        .cloned()
        .collect()
}

#[test]
fn cross_section_tui_interaction_and_inspector_keys_select_rc_and_cache() {
    let mut h = alu_split(200, 50);
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert!(h.press('X'));
    assert_eq!(h.cs().slice_count(), 1);

    // h / l step the cursor a column, H / L five; the slice stays.
    let w = f64::from(h.cs().plot_area.width - 1);
    let c0 = (0.5 * w).round();
    h.press('l');
    close(h.cs().cursor_t, (c0 + 1.0) / w);
    h.press('H');
    close(h.cs().cursor_t, (c0 - 4.0) / w);
    assert_eq!(h.cs().slice_count(), 1);

    // j moves the line a screen row across itself, r turns it about its middle.
    let (a, b) = (h.cs().a, h.cs().b);
    assert_eq!(a.y, b.y, "across the view");
    let zoom = h.app.render_camera(true).zoom;
    h.press('j');
    let (a1, b1) = (h.cs().a, h.cs().b);
    close(a1.y - a.y, 1.0 / zoom);
    assert_eq!((a1.x, b1.x), (a.x, b.x));
    h.press('r');
    let (a2, b2) = (h.cs().a, h.cs().b);
    close((a2.x + b2.x) / 2.0, (a1.x + b1.x) / 2.0);
    close((a2.y + b2.y) / 2.0, (a1.y + b1.y) / 2.0);
    close(
        (b2.x - a2.x).hypot(b2.y - a2.y),
        (b1.x - a1.x).hypot(b1.y - a1.y),
    );
    close(
        (b2.x - a2.x) * (b1.x - a1.x) + (b2.y - a2.y) * (b1.y - a1.y),
        0.0,
    );
    assert_eq!(h.cs().slice_count(), 3);
    h.press('r');
    h.press('k');
    assert_eq!(h.cs().slice_count(), 5);

    // A finished ruler across a routed net becomes the next cut line.
    let phys = h.app.layout.phys.clone().unwrap();
    let across = |b: Aabb| {
        let y = b.center().y;
        (Point::new(b.min_x - 1.0, y), Point::new(b.max_x + 1.0, y))
    };
    let routed = |&(a, b): &(Point, Point)| {
        let s = phys.slice_cross_section(a, b, None, None, None);
        (s.spans_by_layer.iter().flatten()).any(|s| matches!(s.ref_id, Some(PhysRef::Net(_))))
    };
    let (ra, rb) = (phys.nets.iter())
        .filter_map(|n| n.bbox.map(across))
        .find(routed)
        .expect("a routed net");
    h.press('X');
    h.app.ruler = Some(Ruler {
        right: true,
        a: Some(ra),
        b: Some(rb),
    });
    h.press('X');
    assert_eq!((h.cs().a, h.cs().b, h.cs().slice_count()), (ra, rb, 1));

    // The cursor onto a net, by a click on its column of the stack.
    let section = h.cs().section().unwrap();
    let net = (section.spans_by_layer.iter().rev().flatten())
        .find(|s| matches!(s.ref_id, Some(PhysRef::Net(_))) && s.design_ref.is_some())
        .expect("the cut crosses a net")
        .clone();
    let plot = h.cs().plot_area;
    let col = ((net.t0 + net.t1) / 2.0 * w).round() as u16;
    h.click((plot.x + col, plot.y));
    assert_eq!(h.app.focus, Focus::CrossSection);
    close(h.cs().cursor_t, f64::from(col) / w);
    let crossed = under(h.cs());
    assert!(crossed.contains(&net));

    // The Inspector lists every span under the cursor with its width.
    let length = h.cs().section().unwrap().length_um;
    let screen = h.draw();
    assert!(screen.contains("Cross-Section"), "{screen}");
    for s in &crossed {
        let width = format!("{:.3} µm", (s.t1 - s.t0) * length);
        assert!(screen.contains(&width), "{width}\n{screen}");
    }

    // With the RC heatmap on (SPEF turns it on, w off), the RC of the topmost
    // net under the cursor: in the dock's title and the Inspector.
    let names = crossed.iter().filter_map(|s| match s.ref_id {
        Some(PhysRef::Net(id)) => Some(phys.net(id).unwrap().net_name.clone()),
        _ => None,
    });
    let nets = names
        .map(|n| NetParasitics {
            net_name: n,
            total_cap_ff: 42.0,
            total_res_ohm: 310.0,
            elmore_ps: 6.51,
            rank_pct: 0.0,
            line: 0,
        })
        .collect();
    h.app
        .set_spef(SpefSummary::from_nets("alu_top", '/', ('[', ']'), nets));
    let screen = h.draw();
    assert!(
        screen.contains("ΣR 310.0Ω C 42.0fF ~6.5ps (0.5ΣRC)"),
        "{screen}"
    );
    assert!(screen.contains("310.0 Ω  42.0 fF  6.5 ps"), "{screen}");
    assert!(h.press('w'));
    let screen = h.draw();
    assert!(
        !screen.contains("ΣR 310.0Ω") && !screen.contains("310.0 Ω  42.0 fF"),
        "{screen}"
    );

    // Enter selects the topmost named span; overlays and the selection
    // leave the slice alone (R02).
    let target = crossed.iter().find_map(|s| s.design_ref).unwrap();
    let slices = h.cs().slice_count();
    assert!(h.key(KeyCode::Enter));
    assert_eq!(h.app.selected, Some(target));
    h.press('w');
    assert_eq!(h.cs().slice_count(), slices);
    // Depth, visible layers and a reload slice again.
    h.app.layout.max_depth = Some(0);
    h.draw();
    assert_eq!(h.cs().slice_count(), slices + 1);
    h.app.layout.phys.as_mut().unwrap().layers[0].visible ^= true;
    h.draw();
    assert_eq!(h.cs().slice_count(), slices + 2);
    h.app.reload(Ok(alu()));
    h.draw();
    assert_eq!(h.cs().slice_count(), slices + 3);
}

fn tiny_vcd() -> VcdData {
    let mut data = VcdData::default();
    data.timescale_unit = "ns".into();
    let top = data.add_scope_path(&["alu_top"]);
    let clk = data.add_signal(top, "clk".into(), None, 1, None);
    for (t, b) in [(0, '0'), (10, '1')] {
        data.push_time(t);
        data.push_change(clk, LogicVal::scalar(b));
    }
    data
}

#[test]
fn cross_section_tui_interaction_and_inspector_dock_and_owning_pane() {
    let mut h = alu_split(160, 50);
    h.app.apply_options(ViewerOptions {
        vcd: Some(tiny_vcd()),
        ..ViewerOptions::default()
    });
    h.draw();
    let wave = |h: &Harness| h.app.vcd().unwrap().area;
    assert!(!wave(&h).is_empty());

    // X brings the cross-section in front of the waveform, W the waveform
    // back; the one behind takes no room, clicks or focus.
    h.press('X');
    assert!(wave(&h).is_empty() && !h.cs().area.is_empty());
    assert!(
        h.text(h.cs().area)
            .contains("[X: Cross-Section | W: Waveform]")
    );
    let mut seen = Vec::new();
    for _ in 0..8 {
        h.key(KeyCode::Tab);
        seen.push(h.app.focus);
    }
    assert!(seen.contains(&Focus::CrossSection) && !seen.contains(&Focus::Waveform));
    h.press('W');
    assert!(h.app.vcd().unwrap().visible && !wave(&h).is_empty());
    assert!(h.cs().area.is_empty());
    assert_ne!(h.app.focus, Focus::CrossSection);
    h.press('X');
    assert!(wave(&h).is_empty() && !h.cs().area.is_empty());
    assert_eq!(h.app.focus, Focus::CrossSection);
    h.press('X');
    assert!(h.app.cross_section().is_none() && !wave(&h).is_empty());

    // Picking waits for the layout pane: the schematic's clicks and a
    // release on another pane pick nothing.
    h.press('X');
    h.press('p');
    let (left, right) = (h.app.canvas(), h.app.right_canvas());
    let mid = |c: Rect| (c.x + c.width / 2, c.y + c.height / 2);
    h.click(mid(left));
    assert_eq!(h.cs().pick, CutPick::PickA);
    h.mouse(MouseEventKind::Down(MouseButton::Left), mid(right));
    h.mouse(MouseEventKind::Up(MouseButton::Left), mid(left));
    assert_eq!(h.cs().pick, CutPick::PickA);
    let pa = h.world(true, mid(right));
    h.click(mid(right));
    assert_eq!(h.cs().pick, CutPick::PickB(pa));

    // The cut line follows the layout from Split to Layout, and ends with it.
    let marks = |h: &Harness, c: Rect| h.text(c).matches('◆').count();
    assert_eq!(marks(&h, h.app.right_canvas()), 2);
    h.key(KeyCode::Esc);
    h.press('v');
    assert_eq!(h.app.view_mode(), ViewMode::Layout);
    assert!(h.app.cross_section().is_some());
    assert_eq!(marks(&h, h.app.canvas()), 2);
    h.press('v');
    assert_eq!(h.app.view_mode(), ViewMode::Schematic);
    assert!(h.app.cross_section().is_none());
    assert!(!h.press('X'));
}

fn frame(term: &mut Terminal<TestBackend>, app: &mut App) -> Buffer {
    term.draw(|f| app.render(f)).unwrap().buffer.clone()
}

/// Canvas cells holding cut-line marks.
fn cut_cells(buf: &Buffer, area: Rect) -> Vec<(u16, u16)> {
    let marks = ["·", "◆", "▲"];
    (area.top()..area.bottom())
        .flat_map(|y| (area.left()..area.right()).map(move |x| (x, y)))
        .filter(|&p| marks.contains(&buf[p].symbol()))
        .collect()
}

#[test]
fn cross_section_sixel_and_kitty_zero_idle_diff() {
    let caps = TerminalCaps {
        in_tmux: false,
        kitty: true,
        sixel: true,
        picker: Some(Picker::halfblocks()),
    };
    let key = |app: &mut App, c: char| {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    };
    let sent = |prev: &Buffer, next: &Buffer| -> Vec<(u16, u16)> {
        prev.diff(next)
            .into_iter()
            .map(|(x, y, _)| (x, y))
            .collect()
    };
    for kind in [SurfaceKind::Kitty, SurfaceKind::Sixel] {
        let surface = create_surface(kind, &caps).unwrap();
        let mut app = App::layout_with_surface(sample_chip(), None, caps.clone(), surface);
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let plain = frame(&mut term, &mut app);
        key(&mut app, 'X');
        let shown = frame(&mut term, &mut app);
        let canvas = app.canvas();
        let origin = (canvas.x, canvas.y);
        let image = |buf: &Buffer| match kind {
            SurfaceKind::Kitty => buf[origin].symbol().contains('\u{10EEEE}'),
            _ => buf[origin].symbol().contains("\x1bP"),
        };
        let ech = format!("\x1b[{}X", canvas.width);
        let marks = cut_cells(&shown, canvas);
        assert!(image(&shown) && marks.len() > 10, "{kind:?}");
        assert!(
            !marks.contains(&origin),
            "{kind:?}: the first cell sends the image"
        );
        assert!(
            marks.iter().all(|p| sent(&plain, &shown).contains(p)),
            "{kind:?}"
        );
        // Kitty sends a new image's data once from the first cell, and the
        // next frame only its placeholder there.
        let idle = |term: &mut Terminal<TestBackend>, app: &mut App, last: &Buffer, what: &str| {
            let (mut last, mut next) = (last.clone(), frame(term, app));
            if last[origin].symbol().contains("\x1b_G") {
                assert_eq!(sent(&last, &next), [origin], "{kind:?}: {what}");
                (last, next) = (next, frame(term, app));
            }
            assert!(
                last.diff(&next).is_empty(),
                "{kind:?}: {what}, then nothing"
            );
            next
        };
        let mut last = idle(&mut term, &mut app, &shown, "X");

        // Each change: Sixel sends its image once, cleared first, and every
        // mark after it; Kitty gives the cells left their placeholders back.
        let check = |term: &mut Terminal<TestBackend>, app: &mut App, last: &Buffer, what: &str| {
            let next = frame(term, app);
            let out = sent(last, &next);
            let now = cut_cells(&next, canvas);
            match kind {
                SurfaceKind::Sixel => {
                    assert!(
                        out.contains(&origin) && next[origin].symbol().contains(&ech),
                        "{what}"
                    );
                    assert!(
                        now.iter().all(|p| out.contains(p)),
                        "{what}: marks sent again"
                    );
                }
                _ => {
                    let gone = cut_cells(last, canvas)
                        .into_iter()
                        .filter(|p| !now.contains(p));
                    for p in gone {
                        assert!(
                            out.contains(&p) && next[p].symbol().starts_with('\u{10EEEE}'),
                            "{what}"
                        );
                    }
                }
            }
            idle(term, app, &next, what)
        };
        key(&mut app, 'L');
        last = check(&mut term, &mut app, &last, "cursor");
        let before = cut_cells(&last, canvas);
        key(&mut app, 'j');
        last = check(&mut term, &mut app, &last, "line");
        assert_ne!(cut_cells(&last, canvas), before);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: canvas.x + canvas.width / 2,
            row: canvas.y + canvas.height / 2,
            modifiers: KeyModifiers::NONE,
        });
        last = check(&mut term, &mut app, &last, "camera");

        // Under Help and after it.
        app.modal = Some(Modal::Help);
        let covered = frame(&mut term, &mut app);
        app.modal = None;
        let back = frame(&mut term, &mut app);
        assert_eq!(cut_cells(&back, canvas), cut_cells(&last, canvas));
        if kind == SurfaceKind::Sixel {
            assert!(
                sent(&covered, &back).contains(&origin) && back[origin].symbol().contains(&ech)
            );
        }
        last = idle(&mut term, &mut app, &back, "modal closed");

        // Closed: no mark stays.
        key(&mut app, 'X');
        last = check(&mut term, &mut app, &last, "closed");
        assert!(app.cross_section().is_none() && cut_cells(&last, canvas).is_empty());

        // Beside a ruler, the ruler keeps sending its marks every frame; the
        // image and the cut line's marks stay put.
        key(&mut app, 'X');
        let reopened = frame(&mut term, &mut app);
        idle(&mut term, &mut app, &reopened, "reopened");
        let point = |app: &App, sx: f64, sy: f64| app.left.camera.screen_to_world(sx, sy);
        app.ruler = Some(Ruler {
            right: false,
            a: Some(point(&app, 3.5, 2.5)),
            b: Some(point(&app, 3.5, 12.5)),
        });
        let ruled = frame(&mut term, &mut app);
        let again = frame(&mut term, &mut app);
        let out = sent(&ruled, &again);
        assert!(!out.is_empty() && !out.contains(&origin), "{kind:?}");
        assert!(
            out.iter().all(|&(x, _)| x == canvas.x + 3),
            "{kind:?}: only the ruler's column"
        );
        if kind == SurfaceKind::Kitty {
            assert!(
                !again[origin].symbol().contains("\x1b_G"),
                "Kitty sent its image once"
            );
        }
    }
}

// ------------------------------------------------- release timing (R07)

/// 44 x 44 of the 104k files' tiles, written flat: 503,360 polygons.
fn write_flat_gds_500k(path: &Path) {
    let mut top = gds21::GdsStruct::new("TOP");
    for r in 0..44 {
        for c in 0..44 {
            top.elems
                .extend(gds_gen::tile_elems(c * 110_000, r * 110_000));
        }
    }
    let mut lib = gds21::GdsLibrary::new("xsec_500k");
    lib.structs = vec![top];
    lib.save(path).unwrap();
}

/// 1,250 met1 rows and 1,250 met2 columns 1.6 um apart over a 2 mm die, each
/// 100 wires 18 um long ending in a point via: 500,000 shapes on 2,500 nets.
fn write_def_500k(path: &Path) {
    let mut def = String::with_capacity(32 << 20);
    def.push_str("VERSION 5.8 ;\nDESIGN xsec_500k ;\nUNITS DISTANCE MICRONS 1000 ;\n");
    def.push_str("DIEAREA ( 0 0 ) ( 2000000 2000000 ) ;\nSPECIALNETS 2500 ;\n");
    for (name, layer, via) in [("row", "met1", "M1M2_PR"), ("col", "met2", "M2M3_PR")] {
        for i in 0..1250 {
            let track = 800 + i * 1600;
            let _ = write!(def, "- {name}{i}");
            for k in 0..100 {
                let (s, e) = (k * 20_000, k * 20_000 + 18_000);
                let ((x0, y0), (x1, y1)) = if name == "row" {
                    ((s, track), (e, track))
                } else {
                    ((track, s), (track, e))
                };
                let start = if k == 0 { "+ ROUTED" } else { "NEW" };
                let _ = write!(
                    def,
                    " {start} {layer} 200 ( {x0} {y0} ) ( {x1} {y1} ) {via}"
                );
            }
            def.push_str(" ;\n");
        }
    }
    def.push_str("END SPECIALNETS\nEND DESIGN\n");
    std::fs::write(path, def).unwrap();
}

fn generated(name: &str, ext: &str, write: fn(&Path)) -> PhysicalLayout {
    let path =
        std::env::temp_dir().join(format!("sililand_xsec_{name}_{}.{ext}", std::process::id()));
    write(&path);
    let chip = if ext == "def" {
        load_def(&path, None, PdkPreset::Sky130).unwrap()
    } else {
        load_gds(&path, None, PdkPreset::Sky130).unwrap()
    };
    std::fs::remove_file(&path).unwrap();
    chip
}

/// Shapes of the top cell whose boxes meet the cut's box grown by a via's
/// reach: what an AABB query over a flat file has to look at.
fn flat_candidates(chip: &PhysicalLayout, a: Point, b: Point) -> usize {
    let r = 0.15;
    let view = Aabb::new(
        a.x.min(b.x) - r,
        a.y.min(b.y) - r,
        a.x.max(b.x) + r,
        a.y.max(b.y) + r,
    );
    let top = &chip.cells[chip.top_cell];
    if top.ref_count() > 0 {
        return 0;
    }
    top.shapes().filter(|s| s.bbox().intersects(view)).count()
}

/// Median and worst milliseconds of 15 slices after one warm-up, and the
/// spans of one.
fn time_slice(chip: &PhysicalLayout, a: Point, b: Point) -> (f64, f64, usize) {
    let (wa, wb) = (chip_to_world(a), chip_to_world(b));
    let section = chip.slice_cross_section(wa, wb, None, None, None);
    let spans = section.spans_by_layer.iter().map(Vec::len).sum();
    let mut ms: Vec<f64> = (0..15)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(chip.slice_cross_section(wa, wb, None, None, None));
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    (ms[ms.len() / 2], ms[ms.len() - 1], spans)
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "timing: cargo test --release --test cross_section -- --nocapture"
)]
fn cross_section_release_timing_104k_and_500k() {
    // (file, layout, narrow y between tracks, dense y along a met1 track, size)
    let cases: [(&str, PhysicalLayout, f64, f64, f64); 4] = [
        (
            "gds 104k array",
            generated("array", "gds", gds_gen::write_array_gds),
            1105.0,
            1102.5,
            2200.0,
        ),
        (
            "gds 104k flat",
            generated("flat", "gds", gds_gen::write_flat_gds),
            1105.0,
            1102.5,
            2200.0,
        ),
        (
            "gds 503k flat",
            generated("flat500", "gds", write_flat_gds_500k),
            2425.0,
            2422.5,
            4840.0,
        ),
        (
            "def 500k flat",
            generated("def500", "def", write_def_500k),
            1001.0,
            1000.8,
            2000.0,
        ),
    ];
    let mut slowest: f64 = 0.0;
    for (name, chip, narrow, dense, size) in &cases {
        let lines = [
            (
                "narrow horizontal",
                Point::new(0.0, *narrow),
                Point::new(*size, *narrow),
            ),
            (
                "dense along a track",
                Point::new(0.0, *dense),
                Point::new(*size, *dense),
            ),
            (
                "long diagonal",
                Point::new(0.0, 0.0),
                Point::new(*size, *size),
            ),
        ];
        for (what, a, b) in lines {
            let (median, worst, spans) = time_slice(chip, a, b);
            let candidates = flat_candidates(chip, a, b);
            println!(
                "{name:15} {what:20} median {median:6.3} ms, worst {worst:6.3} ms, {spans:6} spans, {candidates:7} flat AABB candidates"
            );
            assert!(spans > 0, "{name} {what}");
            slowest = slowest.max(median);
        }
    }
    assert!(slowest <= 2.0, "a cut takes {slowest:.3} ms");
}
