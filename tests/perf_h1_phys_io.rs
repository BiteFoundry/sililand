//! Phase H1-3 physical-layout readers: two-point Manhattan PATHs come out as
//! Rects, layouts loaded without the component table keep each top reference's
//! number, and DEF names longer than an inline `SmolStr` are stored once.

use std::path::{Path, PathBuf};

use gds21::{GdsElement, GdsLibrary, GdsPath, GdsPoint, GdsStrans, GdsStruct, GdsStructRef};
use sililand::phys::gds::load_gds_without_components_with_stack;
use sililand::phys::oasis::load_oasis_without_components_with_stack;
use sililand::phys::{
    PdkPreset, PdkStack, PhysGeom, PhysicalLayout, load_gds, load_gds_with_stack,
    load_oasis_with_stack, parse_def_with_stack,
};
use sililand::scene::Aabb;
use smol_str::SmolStr;

/// A per-test temp file, removed when dropped.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("sililand_perf_h1_{}_{name}", std::process::id())))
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

fn save(name: &str, structs: Vec<GdsStruct>) -> Temp {
    let mut lib = GdsLibrary::new("h1");
    lib.structs = structs;
    let path = Temp::new(name);
    lib.save(&path.0).unwrap();
    path
}

fn gds_cell(name: &str, elems: Vec<GdsElement>) -> GdsStruct {
    GdsStruct {
        name: name.into(),
        elems,
        ..Default::default()
    }
}

// ---- PATH ----

/// A 0.2 μm met1 path of `path_type` with GDSII extensions `ext`, in nm.
fn path(path_type: i16, ext: (i32, i32), pts: &[(i32, i32)]) -> GdsElement {
    GdsElement::GdsPath(GdsPath {
        layer: 68,
        datatype: 20,
        xy: GdsPoint::vec(pts),
        width: Some(200),
        path_type: Some(path_type),
        begin_extn: (path_type == 4).then_some(ext.0),
        end_extn: (path_type == 4).then_some(ext.1),
        ..Default::default()
    })
}

#[test]
fn two_point_manhattan_paths_are_rects_and_the_rest_stay_polygons() {
    let elems = vec![
        // Rects: flush, square-ended, drawn right to left, and pulled in at both ends.
        path(0, (0, 0), &[(0, 0), (1000, 0)]),
        path(2, (0, 0), &[(0, 0), (0, 1000)]),
        path(0, (0, 0), &[(1000, 0), (0, 0)]),
        path(4, (-300, -200), &[(0, 0), (1000, 0)]),
        // Polygons: turned around by its extension, diagonal, bent, and three
        // points on one line.
        path(4, (-1500, 0), &[(0, 0), (1000, 0)]),
        path(0, (0, 0), &[(0, 0), (1000, 1000)]),
        path(0, (0, 0), &[(0, 0), (1000, 0), (1000, 1000)]),
        path(0, (0, 0), &[(0, 0), (500, 0), (1000, 0)]),
    ];
    let file = save("paths.gds", vec![gds_cell("top", elems)]);
    let layout = load_gds(&file.0, None, PdkPreset::Sky130).unwrap();
    let shapes = &layout.cells[layout.top_cell].shapes;
    assert_eq!(shapes.len(), 8);

    let rects = [
        [0.0, -0.1, 1.0, 0.1],
        [-0.1, -0.1, 0.1, 1.1],
        [0.0, -0.1, 1.0, 0.1],
        [0.3, -0.1, 0.8, 0.1],
    ];
    for (s, want) in shapes.iter().zip(rects) {
        let PhysGeom::Rect(b) = s.geom else {
            panic!("{:?} is not a Rect", s.geom);
        };
        assert_aabb(b, want);
    }
    let polygons = [
        (4, [1.0, -0.1, 1.5, 0.1]),
        (
            4,
            [
                -0.1 / 2f64.sqrt(),
                -0.1 / 2f64.sqrt(),
                1.0 + 0.1 / 2f64.sqrt(),
                1.0 + 0.1 / 2f64.sqrt(),
            ],
        ),
        (6, [0.0, -0.1, 1.1, 1.0]),
        (6, [0.0, -0.1, 1.0, 0.1]),
    ];
    for (s, (n, want)) in shapes[4..].iter().zip(polygons) {
        let PhysGeom::Polygon(pts) = &s.geom else {
            panic!("{:?} is not a Polygon", s.geom);
        };
        assert_eq!(pts.len(), n, "{pts:?}");
        assert_aabb(s.bbox(), want);
    }
}

// ---- Components ----

fn sref(name: &str, (x, y): (i32, i32), angle: f64, reflected: bool) -> GdsElement {
    GdsElement::GdsStructRef(GdsStructRef {
        name: name.into(),
        xy: GdsPoint::new(x, y),
        strans: Some(GdsStrans {
            reflected,
            angle: Some(angle),
            ..Default::default()
        }),
        ..Default::default()
    })
}

/// A leaf cell placed in each of the eight orthogonal orientations and once
/// at 45 degrees, saved as `name`.
fn placed_leaf(name: &str) -> Temp {
    let leaf = gds_cell(
        "leaf",
        vec![GdsElement::GdsPath(GdsPath {
            layer: 68,
            datatype: 20,
            xy: GdsPoint::vec(&[(0, 0), (500, 0)]),
            width: Some(100),
            ..Default::default()
        })],
    );
    let mut refs = Vec::new();
    for (i, reflected) in [false, true].into_iter().enumerate() {
        for (k, angle) in [0.0, 90.0, 180.0, 270.0].into_iter().enumerate() {
            refs.push(sref(
                "leaf",
                (1000 * k as i32, 1000 * i as i32),
                angle,
                reflected,
            ));
        }
    }
    refs.push(sref("leaf", (0, 5000), 45.0, false));
    save(name, vec![leaf, gds_cell("top", refs)])
}

#[test]
fn gds_components_are_named_by_cell_and_number_and_turned() {
    let file = placed_leaf("named.gds");
    let layout = load_gds(&file.0, None, PdkPreset::Sky130).unwrap();
    let top = &layout.cells[layout.top_cell];
    assert_eq!((top.refs.len(), layout.components.len()), (9, 9));
    let orients = [
        "R0", "R90", "R180", "R270", "MX R0", "MX R90", "MX R180", "MX R270", "R45",
    ];
    for (i, ((r, c), orient)) in top
        .refs
        .iter()
        .zip(&layout.components)
        .zip(orients)
        .enumerate()
    {
        assert_eq!(r.comp_id, Some(i as u32));
        assert_eq!(c.id, i as u32);
        assert_eq!(c.inst_name, format!("leaf_{i}"));
        assert_eq!(c.macro_name, "leaf");
        assert_eq!(c.orient, orient);
        assert_eq!(c.origin_um, r.origin);
    }
}

#[test]
fn layouts_without_components_keep_each_reference_number() {
    let file = placed_leaf("bare.gds");
    let stack = PdkStack::from_preset(PdkPreset::Sky130);
    let full = load_gds_with_stack(&file.0, None, &stack).unwrap();
    let bare = load_gds_without_components_with_stack(&file.0, None, &stack).unwrap();
    assert!(bare.components.is_empty());
    assert_eq!(full.components.len(), 9);
    let comp_ids = |l: &PhysicalLayout| -> Vec<Option<u32>> {
        l.cells[l.top_cell].refs.iter().map(|r| r.comp_id).collect()
    };
    assert_eq!(comp_ids(&bare), (0..9).map(Some).collect::<Vec<_>>());
    assert_eq!(comp_ids(&bare), comp_ids(&full));
    assert_eq!(bare.cells.len(), full.cells.len());
    assert_eq!(bare.bounds, full.bounds);

    // The OASIS twin, on the lab's ALU fixture.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/synopsys");
    let stack = PdkStack::from_layer_map_file(&root.join("mini_pdk.map")).unwrap();
    let oas = root.join("alu_top.oas");
    let full = load_oasis_with_stack(&oas, None, &stack).unwrap();
    let bare = load_oasis_without_components_with_stack(&oas, None, &stack).unwrap();
    assert!(bare.components.is_empty());
    assert!(!full.components.is_empty());
    assert_eq!(comp_ids(&bare), comp_ids(&full));
    assert!(comp_ids(&bare).iter().all(Option::is_some));
    assert_eq!(bare.bounds, full.bounds);
}

// ---- DEF ----

const LONG_0: &str = "u_core/a_very_long_instance_name_0";
const LONG_1: &str = "u_core/a_very_long_instance_name_1";
const LONG_MACRO: &str = "a_very_long_standard_cell_macro";

/// Long instance and macro names, a net in both `SPECIALNETS` and `NETS`, and
/// two `MUSTJOIN` entries.
fn shared_names_def() -> String {
    format!(
        "VERSION 5.8 ;
DESIGN share ;
UNITS DISTANCE MICRONS 1000 ;
DIEAREA ( 0 0 ) ( 100000 100000 ) ;
COMPONENTS 4 ;
- {LONG_0} {LONG_MACRO} + PLACED ( 1000 1000 ) N ;
- {LONG_1} {LONG_MACRO} + PLACED ( 5000 1000 ) FS ;
- u_core\\/escaped_instance_name_2 {LONG_MACRO} + PLACED ( 9000 1000 ) N ;
- u1 INV + PLACED ( 1000 9000 ) N ;
END COMPONENTS
SPECIALNETS 1 ;
- n1 ( {LONG_0} VDD ) ( u1 VDD ) + ROUTED met1 200 ( 0 0 ) ( 1000 0 ) ;
END SPECIALNETS
NETS 4 ;
- n1 ( {LONG_1} VDD ) ;
- n2 ( {LONG_0} Y ) ( {LONG_1} A ) ( u1 A ) ;
- MUSTJOIN ( u1 B ) ;
- MUSTJOIN ( u1 C ) ( u1 D ) ;
END NETS
END DESIGN
"
    )
}

fn same_heap(a: &SmolStr, b: &SmolStr) -> bool {
    a.is_heap_allocated() && a == b && a.as_ptr() == b.as_ptr()
}

#[test]
fn def_long_names_are_stored_once_and_net_pins_fill_their_room() {
    let stack = PdkStack::from_preset(PdkPreset::Generic);
    let layout = parse_def_with_stack(&shared_names_def(), "share", None, &stack).unwrap();
    let comps = &layout.components;
    assert_eq!(comps.len(), 4);
    assert_eq!(comps[2].inst_name, "u_core\\/escaped_instance_name_2");

    // Each instance label is its name; an unescaped one needs its own text.
    let labels: Vec<SmolStr> = (layout.cells[layout.top_cell].shapes.iter())
        .filter_map(|s| match &s.geom {
            PhysGeom::Label(l) => Some(l.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(labels.len(), 4);
    assert!(same_heap(&labels[0], &comps[0].inst_name));
    assert!(same_heap(&labels[1], &comps[1].inst_name));
    assert_eq!(labels[2], "u_core/escaped_instance_name_2");
    assert_eq!(labels[3], "u1");
    // Without LEF the long macro name is one string for all three.
    for c in &comps[1..3] {
        assert!(same_heap(&c.macro_name, &comps[0].macro_name));
    }
    assert_eq!(comps[3].macro_name, "INV");

    let pins = |i: usize| -> Vec<(&str, &str)> {
        (layout.nets[i].pins.iter())
            .map(|(c, p)| (c.as_str(), p.as_str()))
            .collect()
    };
    let names: Vec<&str> = layout.nets.iter().map(|n| n.net_name.as_str()).collect();
    assert_eq!(names, ["n1", "n2", "MUSTJOIN", "MUSTJOIN"]);
    assert_eq!(
        pins(0),
        [(LONG_0, "VDD"), ("u1", "VDD"), (LONG_1, "VDD")],
        "NETS adds to the SPECIALNETS entry"
    );
    assert_eq!(pins(1), [(LONG_0, "Y"), (LONG_1, "A"), ("u1", "A")]);
    assert_eq!(pins(2), [("u1", "B")]);
    assert_eq!(pins(3), [("u1", "C"), ("u1", "D")]);
    for net in &layout.nets {
        assert_eq!(net.pins.capacity(), net.pins.len(), "{}", net.net_name);
    }
    // A pin's long instance name is the component's.
    let n1 = &layout.nets[0].pins;
    assert!(same_heap(&n1[0].0, &comps[0].inst_name));
    assert!(same_heap(&n1[2].0, &comps[1].inst_name));
    assert!(same_heap(&layout.nets[1].pins[1].0, &comps[1].inst_name));
}

#[test]
fn def_unknown_layers_take_ids_in_drawing_order() {
    // The unused via's layer is never taken; the wire's comes before the vias'.
    let def = "VERSION 5.8 ;
DESIGN vias ;
UNITS DISTANCE MICRONS 1000 ;
VIAS 2 ;
- unused + RECT vx_a ( -100 -100 ) ( 100 100 ) ;
- used + RECT vy_b ( -100 -100 ) ( 100 100 ) + RECT vy_c ( -50 -50 ) ( 50 50 ) ;
END VIAS
NETS 1 ;
- n ( u a ) + ROUTED odd ( 0 0 ) ( 1000 0 ) used ;
END NETS
END DESIGN
";
    let stack = PdkStack::from_preset(PdkPreset::Generic);
    let layout = parse_def_with_stack(def, "vias", None, &stack).unwrap();
    let mut probe = stack.clone();
    let want: Vec<_> = ["odd", "vy_b", "vy_c"]
        .map(|l| (l.to_string(), probe.resolve_def(l)))
        .into();
    let mut got: Vec<_> = (layout.layers.iter())
        .map(|l| (l.name.to_string(), l.id))
        .collect();
    got.sort_by_key(|&(_, id)| id);
    assert_eq!(got, want);
}
