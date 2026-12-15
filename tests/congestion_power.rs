//! Track B2-core: GCell relative metal density (\`CongestionMap\`) on
//! hand-built hierarchies and \`alu_icc2.def\`; VCD toggles, SAIF and
//! \`report_power\` parsing into \`ActivityMap\`; and their scene overlays.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use sililand::ir::{Design, DesignRef, HierarchyPath, ModuleId};
use sililand::phys::congestion::CONGESTION_SCOPE;
use sililand::phys::{
    Affine2d, ArrayGrid, CONGESTION_MAX_DIM, CellRef, CongestionMap, CrossProbeMap, GCell,
    PdkPreset, PhysCellDef, PhysGeom, PhysNetMeta, PhysRef, PhysShape, PhysicalLayout,
    apply_congestion_overlay, chip_aabb_to_world, load_def, load_lef,
};
use sililand::power::{
    ActivityMap, ActivitySource, apply_layout_activity_overlay, apply_schematic_activity_overlay,
    load_report_power, load_saif, parse_report_power, parse_saif, strip_activity_overlay,
};
use sililand::scene::{Aabb, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};
use sililand::schematic::layout_module;
use sililand::sim::trim_vcd;
use sililand::tui::LoadConfig;
use sililand::vcd::{
    LogicVal, SignalSeries, SignalSeriesId, VcdData, VcdDesignLink, VcdSignal, load_vcd,
};
use sililand::verilog::{ParseOptions, parse_verilog};

const MET1: LayerId = LayerId(LayerId::PHYS_BASE.0);
const MET3: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);
const BOUNDARY: LayerId = LayerId(LayerId::PHYS_BASE.0 + 2);
/// \`rc_heat_color\` bands.
const HOT: Rgba = Rgba::rgb(255, 72, 66);
const WARM: Rgba = Rgba::rgb(72, 212, 168);

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

// ---------------------------------------------------------------- congestion

fn layers() -> Vec<Layer> {
    [
        ("met1", MET1, 70),
        ("met3", MET3, 110),
        ("prBoundary", BOUNDARY, 0),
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

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PhysShape {
    PhysShape {
        layer: MET1,
        ref_id: None,
        geom: PhysGeom::Rect(Aabb::new(x0, y0, x1, y1)),
    }
}

fn polygon(pts: &[(f64, f64)]) -> PhysShape {
    PhysShape {
        layer: MET3,
        ref_id: None,
        geom: PhysGeom::polygon(pts.iter().map(|&(x, y)| Point::new(x, y)).collect()),
    }
}

fn boundary(w: f64, h: f64) -> PhysShape {
    PhysShape {
        layer: BOUNDARY,
        ..rect(0.0, 0.0, w, h)
    }
}

fn sref(cells: &[PhysCellDef], cell_idx: usize, at: (f64, f64), angle_deg: f64) -> CellRef {
    let origin = Point::new(at.0, at.1);
    let base = Affine2d::from_gds(origin, angle_deg, false, 1.0);
    CellRef {
        cell_idx,
        comp_id: None,
        origin,
        angle_deg,
        reflect_x: false,
        mag: 1.0,
        array: None,
        parent_bbox: base.apply_aabb(cells[cell_idx].local_bbox),
    }
}

/// \`cols x rows\` array of \`cells[cell_idx]\` from the origin.
fn aref(
    cells: &[PhysCellDef],
    cell_idx: usize,
    cols: u32,
    rows: u32,
    cs: Point,
    rs: Point,
) -> CellRef {
    let b = cells[cell_idx].local_bbox;
    let last = |c: u32, r: u32| {
        let (dx, dy) = (
            f64::from(c) * cs.x + f64::from(r) * rs.x,
            f64::from(c) * cs.y + f64::from(r) * rs.y,
        );
        Aabb::new(b.min_x + dx, b.min_y + dy, b.max_x + dx, b.max_y + dy)
    };
    CellRef {
        array: Some(Box::new(ArrayGrid {
            cols,
            rows,
            col_step: cs,
            row_step: rs,
        })),
        parent_bbox: last(0, 0).union(last(cols - 1, rows - 1)),
        ..sref(cells, cell_idx, (0.0, 0.0), 0.0)
    }
}

/// The last cell is the top.
fn layout(cells: Vec<PhysCellDef>) -> PhysicalLayout {
    let top_cell = cells.len() - 1;
    PhysicalLayout {
        title: "die".into(),
        top_cell,
        bounds: chip_aabb_to_world(cells[top_cell].local_bbox),
        layers: layers(),
        cells,
        components: Vec::new(),
        nets: Vec::new(),
        divider_char: '/',
        bus_bit_chars: ('[', ']'),
        die_map: None,
    }
}

/// A flat die \`w x h\` um holding \`shapes\`.
fn flat(w: f64, h: f64, mut shapes: Vec<PhysShape>) -> PhysicalLayout {
    shapes.push(boundary(w, h));
    layout(vec![PhysCellDef::new("top", shapes, vec![])])
}

/// The GCell under chip point \`(x, y)\` of a die with 1 um GCells.
fn at(map: &CongestionMap, x: f64, y: f64) -> GCell {
    let gy = map.height - 1 - y as u16;
    map.cell(x as u16, gy).unwrap()
}

fn lit(map: &CongestionMap) -> Vec<GCell> {
    map.cells
        .iter()
        .copied()
        .filter(|c| c.shape_count > 0)
        .collect()
}

#[test]
fn median_of_one_one_two_is_the_reference() {
    // 128 x 1 um: 128 x 1 GCells of 1 um.
    let l = flat(
        128.0,
        1.0,
        vec![
            rect(0.0, 0.4, 1.0, 0.6),
            rect(1.0, 0.4, 2.0, 0.6),
            rect(2.0, 0.2, 3.0, 0.4),
            rect(2.0, 0.6, 3.0, 0.8),
        ],
    );
    let map = CongestionMap::build(&l).unwrap();
    assert_eq!((map.width, map.height), (CONGESTION_MAX_DIM, 1));
    let pct: Vec<u16> = map.cells[..4].iter().map(|c| c.peak_util_pct).collect();
    assert_eq!(pct, [100, 100, 200, 0]);
    assert_eq!(map.cells[2].h_pct, 200);
    assert_eq!(map.cells[2].v_pct, 0);
    assert_eq!(map.cells[2].shape_count, 2);
    assert_eq!(map.max_util_pct, 200);
    assert_eq!(map.above_median_cells, 1);
    assert_eq!(map.hotspots, [(2, 0, 200), (0, 0, 100), (1, 0, 100)]);
    assert_eq!(map.contributed_shapes, 4);
    assert!(map.summary().contains("relative metal density"));
    assert!(CONGESTION_SCOPE.starts_with("relative metal density"));
    for word in ["overflow", "50%"] {
        assert!(!map.summary().contains(word) && !CONGESTION_SCOPE.contains(word));
    }

    // One non-empty GCell is its own median.
    let one = CongestionMap::build(&flat(128.0, 64.0, vec![rect(5.2, 5.2, 5.8, 5.4)])).unwrap();
    assert_eq!(lit(&one).len(), 1);
    assert_eq!(at(&one, 5.5, 5.3).peak_util_pct, 100);
    assert_eq!(one.above_median_cells, 0);
    assert_eq!(one.hotspots, [(5, 58, 100)]);
}

#[test]
fn even_median_averages_and_hotspot_ties_go_row_major() {
    // Loads 1, 1, 3, 3 -> median 2; ties keep (gy, gx) order.
    let mut shapes = vec![rect(9.0, 0.4, 10.0, 0.6), rect(3.0, 0.4, 4.0, 0.6)];
    for x in [0.0, 6.0] {
        for y in [0.1, 0.4, 0.7] {
            shapes.push(rect(x, y, x + 1.0, y + 0.1));
        }
    }
    let map = CongestionMap::build(&flat(128.0, 1.0, shapes)).unwrap();
    assert_eq!(
        map.hotspots,
        [(0, 0, 150), (6, 0, 150), (3, 0, 50), (9, 0, 50)]
    );
    assert_eq!(map.above_median_cells, 2);
}

#[test]
fn power_nets_are_excluded_by_exact_name_only() {
    let names = ["VDD", "VDD_OK", "VSS", "VGND", "VPWR", "sig"];
    let mut shapes = vec![boundary(128.0, 64.0)];
    let mut nets = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let x = 10.0 * i as f64;
        shapes.push(PhysShape {
            ref_id: Some(PhysRef::Net(i as u32)),
            ..rect(x, 1.2, x + 1.0, 1.4)
        });
        nets.push(PhysNetMeta {
            id: i as u32,
            net_name: (*name).into(),
            bbox: None,
            pins: Vec::new(),
        });
    }
    let mut l = layout(vec![PhysCellDef::new("top", shapes, vec![])]);
    l.nets = nets;
    let map = CongestionMap::build(&l).unwrap();
    assert_eq!(map.contributed_shapes, 2);
    for (i, name) in names.iter().enumerate() {
        let kept = matches!(*name, "VDD_OK" | "sig");
        let c = at(&map, 10.0 * i as f64 + 0.5, 1.3);
        assert_eq!(c.shape_count > 0, kept, "{name}");
    }
}

#[test]
fn only_visible_metal_of_positive_area_counts() {
    let via = PhysShape {
        geom: PhysGeom::Via(Point::new(20.5, 20.5)),
        ..rect(0.0, 0.0, 0.0, 0.0)
    };
    let mut l = flat(
        128.0,
        64.0,
        vec![
            rect(0.0, 0.4, 1.0, 0.6),
            // Touches GCell (1, 0) and (0, 1) only along their edges.
            rect(5.0, 0.0, 5.2, 1.0),
            // No area.
            rect(3.0, 3.0, 3.0, 4.0),
            via,
            polygon(&[(30.0, 30.0), (31.0, 30.0), (31.0, 30.0)]),
        ],
    );
    let map = CongestionMap::build(&l).unwrap();
    assert_eq!(map.contributed_shapes, 2);
    // Metal off the die (a DEF pin past DIEAREA, say) is not counted either.
    let mut clipped = l.clone();
    clipped.bounds = chip_aabb_to_world(Aabb::new(0.0, 0.0, 5.0, 64.0));
    assert_eq!(
        CongestionMap::build(&clipped).unwrap().contributed_shapes,
        1
    );
    assert_eq!(at(&map, 1.5, 0.5).shape_count, 0);
    assert_eq!(at(&map, 5.1, 1.5).shape_count, 0);
    assert_eq!(at(&map, 4.5, 0.5).shape_count, 0);
    assert_eq!(lit(&map).len(), 2);

    // Hidden metal, a cycle, empty or invalid bounds and boundary-only dies give nothing.
    l.layers[0].visible = false;
    assert_eq!(CongestionMap::build(&l), None);
    assert_eq!(CongestionMap::build(&flat(128.0, 64.0, vec![])), None);
    let mut bad = flat(128.0, 64.0, vec![rect(0.0, 0.4, 1.0, 0.6)]);
    for bounds in [
        Aabb::new(0.0, 0.0, 0.0, 10.0),
        Aabb::new(0.0, 0.0, f64::NAN, 10.0),
        Aabb::new(0.0, 0.0, f64::INFINITY, 10.0),
    ] {
        bad.bounds = bounds;
        assert_eq!(CongestionMap::build(&bad), None, "{bounds:?}");
    }
    bad.top_cell = 9;
    assert_eq!(CongestionMap::build(&bad), None);
    let mut cells = vec![PhysCellDef::new(
        "loop",
        vec![rect(0.0, 0.0, 1.0, 0.2)],
        vec![],
    )];
    cells.push(PhysCellDef::new(
        "top",
        vec![boundary(128.0, 64.0)],
        vec![sref(&cells, 0, (1.0, 1.0), 0.0)],
    ));
    let back = sref(&cells, 1, (0.0, 0.0), 0.0);
    cells[0].refs.push(back);
    assert_eq!(CongestionMap::build(&layout(cells)), None);
}

/// A 10 x 1 um bar and a 0.8 x 0.1 um stub (one GCell), placed at \`angle\`.
fn turned(angle: f64) -> CongestionMap {
    let mut cells = vec![
        PhysCellDef::new("bar", vec![rect(0.0, 0.0, 10.0, 1.0)], vec![]),
        PhysCellDef::new("stub", vec![rect(0.0, 0.0, 0.8, 0.1)], vec![]),
    ];
    let refs = vec![
        sref(&cells, 0, (60.0, 30.0), angle),
        sref(&cells, 1, (20.5, 10.1), angle),
    ];
    cells.push(PhysCellDef::new("top", vec![boundary(128.0, 64.0)], refs));
    CongestionMap::build(&layout(cells)).unwrap()
}

#[test]
fn orientation_follows_the_whole_placed_shape() {
    for (angle, horizontal) in [
        (0.0, true),
        (90.0, false),
        (180.0, true),
        (270.0, false),
        (30.0, true),
        (60.0, false),
    ] {
        let map = turned(angle);
        let cells = lit(&map);
        assert_eq!(map.contributed_shapes, 2, "{angle}");
        assert!(cells.len() >= 10, "{angle}: {}", cells.len());
        if horizontal {
            assert!(
                cells.iter().all(|c| c.v_pct == 0 && c.h_pct > 0),
                "{angle}: {cells:?}"
            );
        } else {
            assert!(
                cells.iter().all(|c| c.h_pct == 0 && c.v_pct > 0),
                "{angle}: {cells:?}"
            );
        }
    }
    // The quarter-turned bar fills ten GCells one column wide, evenly.
    let map = turned(90.0);
    let bar: Vec<GCell> = (30..40)
        .map(|y| at(&map, 59.5, f64::from(y) + 0.5))
        .collect();
    assert!(
        bar.iter()
            .all(|c| c.v_pct == bar[0].v_pct && c.shape_count == 1),
        "{bar:?}"
    );
    // A non-orthogonal bar is spread along its diagonal, not its bounding box.
    let map = turned(30.0);
    assert_eq!(at(&map, 60.5, 35.5).shape_count, 0);
    assert!(at(&map, 60.5, 30.5).shape_count > 0);
}

#[test]
fn arrays_match_their_flattened_equivalent() {
    // (a) GCell-small instances whose metal fills them, straddling GCell edges;
    // (b) instances three GCells wide, expanded; (c) a whole array in one GCell.
    let cases: [(Vec<PhysShape>, u32, u32, Point, Point); 3] = [
        (
            vec![rect(0.0, 0.0, 0.5, 0.25)],
            40,
            20,
            Point::new(1.3, 0.0),
            Point::new(0.1, 1.7),
        ),
        (
            vec![
                rect(0.0, 0.0, 3.0, 0.2),
                rect(0.0, 0.5, 0.2, 2.0),
                polygon(&[
                    (1.0, 0.6),
                    (2.6, 0.6),
                    (2.6, 1.8),
                    (2.2, 1.8),
                    (2.2, 1.0),
                    (1.0, 1.0),
                ]),
            ],
            12,
            10,
            Point::new(3.5, 0.3),
            Point::new(0.0, 2.5),
        ),
        (
            vec![rect(0.0, 0.0, 0.1, 0.05)],
            4,
            4,
            Point::new(0.2, 0.0),
            Point::new(0.0, 0.2),
        ),
    ];
    for (i, (shapes, cols, rows, cs, rs)) in cases.into_iter().enumerate() {
        let mut cells = vec![PhysCellDef::new("tile", shapes.clone(), vec![])];
        let array = aref(&cells, 0, cols, rows, cs, rs);
        cells.push(PhysCellDef::new(
            "top",
            vec![boundary(128.0, 64.0)],
            vec![array],
        ));
        let arrayed = CongestionMap::build(&layout(cells)).unwrap();

        let mut flat_shapes = Vec::new();
        for r in 0..rows {
            for c in 0..cols {
                let (dx, dy) = (
                    f64::from(c) * cs.x + f64::from(r) * rs.x,
                    f64::from(c) * cs.y + f64::from(r) * rs.y,
                );
                for s in &shapes {
                    let geom = match &s.geom {
                        PhysGeom::Rect(b) => PhysGeom::Rect(Aabb::new(
                            b.min_x + dx,
                            b.min_y + dy,
                            b.max_x + dx,
                            b.max_y + dy,
                        )),
                        PhysGeom::Polygon(p) => PhysGeom::polygon(
                            p.iter().map(|p| Point::new(p.x + dx, p.y + dy)).collect(),
                        ),
                        g => g.clone(),
                    };
                    flat_shapes.push(PhysShape { geom, ..s.clone() });
                }
            }
        }
        let flattened = CongestionMap::build(&flat(128.0, 64.0, flat_shapes)).unwrap();
        assert_eq!(arrayed, flattened, "case {i}");
        assert_eq!(
            arrayed.contributed_shapes,
            u64::from(cols * rows) * shapes.len() as u64
        );
    }
}

#[test]
fn alu_icc2_def_keeps_signal_metal_and_drops_pg() {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    let path = fixture("synopsys/alu_icc2.def");
    let l = load_def(&path, Some(&lef), PdkPreset::Sky130).unwrap();
    let map = CongestionMap::build(&l).unwrap();
    assert!(map.contributed_shapes > 0);
    assert_eq!(map.bounds, l.bounds);
    assert!(map.max_util_pct >= 100);
    // Renamed power nets are ordinary metal.
    let mut renamed = l.clone();
    for n in &mut renamed.nets {
        if n.net_name == "VDD" || n.net_name == "VSS" {
            n.net_name = format!("{}_OK", n.net_name).into();
        }
    }
    let more = CongestionMap::build(&renamed).unwrap();
    assert!(
        more.contributed_shapes > map.contributed_shapes,
        "{} vs {}",
        more.contributed_shapes,
        map.contributed_shapes
    );
}

#[test]
fn congestion_overlay_strips_first_and_sits_above_the_base() {
    let l = flat(
        128.0,
        64.0,
        vec![
            rect(0.0, 0.4, 1.0, 0.6),
            rect(2.0, 0.4, 3.0, 0.6),
            rect(2.0, 0.6, 3.0, 0.8),
            rect(50.0, 10.0, 50.1, 30.0),
        ],
    );
    let map = CongestionMap::build(&l).unwrap();
    let mut scene = l.export_scene(None).unwrap();
    scene.layers[0].z_order = 5000;
    let before = scene.clone();
    apply_congestion_overlay(&mut scene, Some(&map));
    let layer = scene
        .layers
        .iter()
        .find(|x| x.id == LayerId::PHYS_CONGESTION)
        .unwrap();
    assert_eq!(layer.z_order, 5005);
    assert_eq!(scene.bounds, before.bounds);
    let items: Vec<&SceneItem> = scene
        .items
        .iter()
        .filter(|i| i.layer == LayerId::PHYS_CONGESTION)
        .collect();
    assert_eq!(items.len(), lit(&map).len());
    assert!(items.iter().all(|i| i.design_ref.is_none()));
    let fills: Vec<Rgba> = items
        .iter()
        .map(|i| match i.primitive {
            Primitive::Rect { fill: Some(f), .. } => f,
            ref p => panic!("{p:?}"),
        })
        .collect();
    assert!(fills.iter().all(|f| f.a < 255), "{fills:?}");
    let again = scene.clone();
    apply_congestion_overlay(&mut scene, Some(&map));
    assert_eq!(scene, again);
    apply_congestion_overlay(&mut scene, None);
    assert_eq!(scene, before);
}

#[test]
#[ignore = "release timing: cargo test --release --test congestion_power -- --ignored"]
fn release_500k_flat_and_large_aref() {
    // 500,000 wires over a 2 mm die, half each way.
    let mut shapes = Vec::with_capacity(500_001);
    for i in 0..250_000 {
        let (x, y) = (f64::from(i % 500) * 4.0, f64::from(i / 500) * 4.0);
        shapes.push(rect(x, y, x + 3.0, y + 0.2));
        shapes.push(rect(x + 3.5, y, x + 3.7, y + 3.0));
    }
    shapes.push(boundary(2000.0, 2000.0));
    let l = layout(vec![PhysCellDef::new_unindexed("top", shapes, vec![])]);
    let t = Instant::now();
    let map = CongestionMap::build(&l).unwrap();
    let flat_ms = t.elapsed().as_millis();
    assert_eq!(map.contributed_shapes, 500_000);

    // 1,000 x 1,000 instances of a two-wire tile.
    let mut cells = vec![PhysCellDef::new(
        "tile",
        vec![rect(0.0, 0.0, 1.5, 0.1), rect(0.0, 0.3, 0.1, 1.8)],
        vec![],
    )];
    let array = aref(
        &cells,
        0,
        1000,
        1000,
        Point::new(2.0, 0.0),
        Point::new(0.0, 2.0),
    );
    cells.push(PhysCellDef::new(
        "top",
        vec![boundary(2000.0, 2000.0)],
        vec![array],
    ));
    let l = layout(cells);
    let t = Instant::now();
    let map = CongestionMap::build(&l).unwrap();
    let aref_ms = t.elapsed().as_millis();
    assert_eq!(map.contributed_shapes, 2_000_000);
    eprintln!("congestion: 500k flat {flat_ms} ms, 1M-instance AREF {aref_ms} ms");
    assert!(
        flat_ms < 2_000 && aref_ms < 2_000,
        "{flat_ms} / {aref_ms} ms"
    );
}

// ---------------------------------------------------------------- VCD

/// One signal per series, \`(width, [(time, bits)])\`.
fn vcd_of(series: &[(u32, &[(u64, &str)])]) -> VcdData {
    let mut data = VcdData::default();
    for (i, &(width, changes)) in series.iter().enumerate() {
        data.signals.push(VcdSignal {
            scope: vec!["top".into()],
            name: format!("s{i}").into(),
            bit_range: None,
            width,
            series: SignalSeriesId(i as u32),
        });
        data.series.push(SignalSeries {
            changes: changes
                .iter()
                .map(|&(t, b)| (t, LogicVal::from_bits(b, width)))
                .collect(),
            width,
        });
    }
    data.timestamps = data
        .series
        .iter()
        .flat_map(|s| s.changes.iter().map(|c| c.0))
        .collect();
    data.timestamps.sort_unstable();
    data.timestamps.dedup();
    data
}

#[test]
fn alu_sim_clock_counts_once_per_series() {
    let vcd = load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap();
    let map = ActivityMap::from_vcd(&vcd, None);
    assert_eq!(map.source, Some(ActivitySource::Vcd));
    assert_eq!(map.series_toggles.len(), vcd.series.len());
    let clocks: Vec<&VcdSignal> = vcd.signals.iter().filter(|s| s.name == "clk").collect();
    assert_eq!(clocks.len(), 3);
    assert!(clocks.iter().all(|s| s.series == clocks[0].series));
    assert_eq!(map.series_toggles[clocks[0].series.index()], 16);
    assert!(map.max_toggles >= 16);
    assert!(map.duration_label.as_deref().unwrap().contains("160"));
}

#[test]
fn ranges_start_from_the_value_before_them() {
    let vcd = vcd_of(&[(1, &[(0, "0"), (10, "1"), (15, "0"), (20, "1"), (25, "0")])]);
    let count = |r| ActivityMap::from_vcd(&vcd, r).series_toggles[0];
    assert_eq!(count(None), 4);
    assert_eq!(count(Some((10, 20))), 3);
    assert_eq!(count(Some((10, 10))), 1);
    assert_eq!(count(Some((11, 14))), 0);
    assert_eq!(count(Some((26, 99))), 0);
    // The first record of a dump is its baseline, not a toggle.
    let late = vcd_of(&[(1, &[(5, "1"), (7, "0")])]);
    assert_eq!(
        ActivityMap::from_vcd(&late, Some((0, 5))).series_toggles[0],
        0
    );
    assert_eq!(
        ActivityMap::from_vcd(&late, Some((5, 7))).series_toggles[0],
        1
    );
}

#[test]
fn a_trimmed_sandbox_anchor_is_a_baseline() {
    let clock: Vec<(u64, String)> = (0..3_000u64).map(|t| (t, (t % 2).to_string())).collect();
    let refs: Vec<(u64, &str)> = clock.iter().map(|(t, b)| (*t, b.as_str())).collect();
    let mut vcd = vcd_of(&[(1, &refs)]);
    trim_vcd(&mut vcd);
    let changes = &vcd.series[0].changes;
    assert!(changes[0].0 > 0, "not trimmed");
    assert_eq!(changes[0].0, vcd.timestamps[0]);
    let map = ActivityMap::from_vcd(&vcd, None);
    assert_eq!(map.series_toggles[0], changes.len() as u64 - 1);
}

#[test]
fn bits64_and_wide_count_known_bit_flips() {
    let zeros = |n: usize| "0".repeat(n);
    let ones = |n: usize| "1".repeat(n);
    let (z64, o64, z65, o65) = (zeros(64), ones(64), zeros(65), ones(65));
    let wide_a = format!("0x1z{}", zeros(61));
    let wide_b = format!("1100{}", zeros(61));
    let vcd = vcd_of(&[
        (64, &[(0, &z64), (1, &o64)]),
        (65, &[(0, &z65), (1, &o65)]),
        (4, &[(0, "0x1z"), (1, "1100")]),
        (65, &[(0, &wide_a), (1, &wide_b)]),
        (3, &[(0, "111"), (1, "xxx"), (2, "000")]),
        (1, &[(0, "1")]),
    ]);
    let map = ActivityMap::from_vcd(&vcd, None);
    assert_eq!(map.series_toggles, [64, 65, 2, 2, 0, 0]);
    assert_eq!(map.max_toggles, 65);

    let empty = ActivityMap::from_vcd(&VcdData::default(), None);
    assert!(empty.series_toggles.is_empty());
    assert_eq!(empty.max_toggles, 0);
}

// ---------------------------------------------------------------- SAIF

fn saif(body: &str) -> ActivityMap {
    parse_saif(&format!("(SAIFILE (SAIFVERSION \"2.0\") {body})"), "t.saif").unwrap()
}

#[test]
fn alu_saif_fixture() {
    let map = load_saif(&fixture("synopsys/alu.saif")).unwrap();
    assert_eq!(map.source, Some(ActivitySource::Saif));
    let tc = |k: &str| map.net_toggles.get(k).copied();
    assert_eq!(tc("tb_alu/clk"), Some(16));
    assert_eq!(tc("tb_alu/dut/clk"), Some(16));
    assert_eq!(tc("tb_alu/dut/alu_result[0]"), Some(9));
    assert_eq!(tc("tb_alu/dut/u_rf/regs[0][0]"), Some(3));
    assert_eq!(tc("tb_alu/dut/u_rf/regs[1][0]"), Some(0));
    assert_eq!(tc("tb_alu/dut/u_alu/y[0]"), Some(9));
    assert_eq!(map.net_ig.get("tb_alu/dut/alu_result[0]"), Some(&2));
    assert_eq!(map.net_duty.get("tb_alu/dut/clk"), Some(&0.5));
    assert_eq!(map.max_toggles, 16);
    assert_eq!(map.duration_label.as_deref(), Some("160 ns"));
    assert!(map.cell_power_w.is_empty() && map.series_toggles.is_empty());
}

#[test]
fn saif_header_divider_and_escapes() {
    // VERSION / PROGRAM_VERSION are the writer's, not the format's.
    let err = parse_saif(
        "(SAIFILE (VERSION \"1.0\") (PROGRAM_VERSION \"x\"))",
        "v.saif",
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("v.saif") && err.to_string().contains("SAIFVERSION"),
        "{err}"
    );
    let ok = saif("(VERSION \"1.0\") (PROGRAM_VERSION \"x\") (DURATION 2.5e3) (TIMESCALE 10 ps)");
    assert_eq!(ok.duration_label.as_deref(), Some("25000 ps"));
    assert!(
        parse_saif("(DESIGN x)", "d.saif")
            .unwrap_err()
            .to_string()
            .contains("d.saif")
    );

    // The default divider is '.', escapes are dropped once after splitting.
    let dot = saif(r"(INSTANCE tb.dut (NET (a\.b (TC 3)) (bus\[2\] (TC 4)) (p\/q (TC 1))))");
    let keys: HashSet<&str> = dot.net_toggles.keys().map(|k| k.as_str()).collect();
    assert_eq!(
        keys,
        HashSet::from(["tb/dut/a.b", "tb/dut/bus[2]", "tb/dut/p/q"])
    );
    let slash = saif(
        r#"(DIVIDER /) (INSTANCE "tb_mod" tb/dut (INSTANCE u_alu (NET (y\[0\] (TC 7)) (a.b (TC 2)))))"#,
    );
    assert_eq!(slash.net_toggles.get("tb/dut/u_alu/y[0]"), Some(&7));
    assert_eq!(slash.net_toggles.get("tb/dut/u_alu/a.b"), Some(&2));
}

#[test]
fn saif_comments_and_strings_never_unbalance_groups() {
    let map = saif(
        "// a ( in a comment\n\
         /* ( and ) ( */\n\
         (VENDOR \"a ) b\") (UNKNOWN \"((\" (deep (er \")\")) // )\n)\n\
         (INSTANCE top (NET (n1 (TC 5) (FUTURE \"(\" (x)) (IG 1))) (NET (n2 (TC 6)))))",
    );
    assert_eq!(map.net_toggles.get("top/n1"), Some(&5));
    assert_eq!(map.net_ig.get("top/n1"), Some(&1));
    assert_eq!(map.net_toggles.get("top/n2"), Some(&6));
}

#[test]
fn saif_tc_ig_and_duty_are_kept_apart() {
    let map = saif(
        "(INSTANCE t (NET (a (T0 2) (T1 3) (TX 5)) (b (TC 0) (IG 2)) (c (T0 0) (T1 0) (TX 0) (TC 1)) \
         (d (T0 2) (T1 3) (TZ 5) (TC 4))))",
    );
    assert_eq!(map.net_toggles.get("t/a"), None);
    assert_eq!(map.net_duty.get("t/a"), Some(&0.3));
    assert_eq!(map.net_toggles.get("t/b"), Some(&0));
    assert_eq!(map.net_ig.get("t/b"), Some(&2));
    assert_eq!(map.net_duty.get("t/b"), None);
    assert_eq!(map.net_toggles.get("t/c"), Some(&1));
    assert_eq!(map.net_duty.get("t/c"), None);
    // TZ is not part of the denominator.
    assert_eq!(map.net_duty.get("t/d"), Some(&0.6));
    assert_eq!(map.max_toggles, 4);
}

#[test]
fn unclosed_saif_names_file_and_line() {
    let err = parse_saif(
        "(SAIFILE (SAIFVERSION \"2.0\")\n(INSTANCE t\n  (NET (a (TC 1))\n",
        "bad.saif",
    )
    .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("bad.saif:") && msg.contains("unclosed"),
        "{msg}"
    );
    let err = parse_saif("(SAIFILE (SAIFVERSION \"2.0\") (VENDOR \"oops", "q.saif").unwrap_err();
    assert!(err.to_string().contains("q.saif:1"), "{err}");
}

// ---------------------------------------------------------------- report_power

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * b.abs().max(1e-15)
}

#[test]
fn alu_power_fixture() {
    let map = load_report_power(&fixture("synopsys/alu_power.rpt")).unwrap();
    assert_eq!(map.source, Some(ActivitySource::ReportPower));
    let s = &map.summary;
    assert!(close(s.total_w.unwrap(), 6.713e-5), "{s:?}");
    assert!(close(s.internal_w.unwrap(), 4.659e-5));
    assert!(close(s.switching_w.unwrap(), 1.987e-5));
    assert!(close(s.leakage_w.unwrap(), 6.670e-7));
    let w = |k: &str| map.cell_power_w.get(k).copied();
    assert!(close(w("u_rf/U_REG_0").unwrap(), 6.041e-6));
    // The wrapped name with its reference cell.
    assert!(close(w("u_alu/u_add/0").unwrap(), 5.102e-6));
    // Hierarchy rows keep their own totals; Switch comes before Int there.
    assert!(close(w("u_dec").unwrap(), 9.238e-6));
    assert!(close(w("u_alu").unwrap(), 2.603e-5));
    assert!(close(w("u_alu/u_add").unwrap(), 5.102e-6));
    for absent in [
        "alu_top",
        "register",
        "combinational",
        "clock_network",
        "Totals",
    ] {
        assert_eq!(w(absent), None, "{absent}");
    }
    assert_eq!(map.cell_power_w.len(), 27 + 4);
    assert!(close(map.max_cell_power_w, 2.784e-5));
}

#[test]
fn units_follow_suffix_then_column_then_header() {
    let dc = "\
    Dynamic Power Units = 1mW    (derived from V,C,T units)
    Leakage Power Units = 1nW

  Cell Internal Power  =   1.5000   (75%)
  Net Switching Power  = 500.0000 uW   (25%)
                         ---------
Total Dynamic Power    =   2.0000   (100%)

Cell Leakage Power     =   3.0000
";
    let map = parse_report_power(dc, "dc.rpt").unwrap();
    let s = &map.summary;
    assert!(close(s.internal_w.unwrap(), 1.5e-3), "{s:?}");
    assert!(close(s.switching_w.unwrap(), 5e-4));
    assert!(close(s.leakage_w.unwrap(), 3e-9));
    // 2 mW + 3 nW, never 1.5 + 0.5 + 2 mW again.
    assert!(close(s.total_w.unwrap(), 0.002_000_003), "{s:?}");
    assert!(map.cell_power_w.is_empty());

    let inline = dc.replace("=   3.0000", "= 2.5 uW");
    let s = parse_report_power(&inline, "dc.rpt").unwrap().summary;
    assert!(close(s.leakage_w.unwrap(), 2.5e-6), "{s:?}");
    assert!(close(s.total_w.unwrap(), 0.002_002_5));

    // A reported total wins over dynamic + leakage.
    let px = "  Net Switching Power  = 1.0e-04   (10%)\n  Cell Internal Power  = 8.0e-04\n  Cell Leakage Power   = 1.0e-04\nTotal Power            = 1.5e-03  (100.00%)\n";
    let s = parse_report_power(px, "px.rpt").unwrap().summary;
    assert!(close(s.total_w.unwrap(), 1.5e-3), "{s:?}");
    assert!(close(s.internal_w.unwrap(), 8e-4));
}

#[test]
fn table_columns_wrapped_names_and_missing_values() {
    let rpt = "\
    Dynamic Power Units = 1mW
    Leakage Power Units = 1nW

                                Int       Switch    Leak      Total
Hierarchy                       Power     Power     Power     Power (uW)   %
--------------------------------------------------------------------------------
top                             3.0       1.0       40.0      4000.04    100.0
  u_a (alpha)                   2.0       0.5       30.0      2500.03     62.5
    u_b (beta)                  1.0       0.2       10.0      N/A         30.0
  u_c                           N/A       N/A       N/A       N/A          0.0

                  Switching  Internal  Leakage   Total
Cell              Power      Power     Power     Power    (     %)  Attrs
--------------------------------------------------------------------------------
u_a/a_rather_long_instance_name (AND2_X1)
                  0.25       0.75      5.0       1.00 mW (  25.00%)
u_c/U1            0.5        N/A       2.0       N/A      (  12.00%)
--------------------------------------------------------------------------------
Totals (2 cells)  0.75       0.75      7.0       1.5     (100.00%)
";
    let map = parse_report_power(rpt, "t.rpt").unwrap();
    let w = |k: &str| map.cell_power_w.get(k).copied();
    // Total column in uW by its header; children never add into parents.
    assert!(
        close(w("u_a").unwrap(), 2.50003e-3),
        "{:?}",
        map.cell_power_w
    );
    // N/A total: its own parts in their header units (1 mW + 0.2 mW + 10 nW).
    assert!(
        close(w("u_a/u_b").unwrap(), 1.2e-3 + 1e-8),
        "{:?}",
        w("u_a/u_b")
    );
    assert_eq!(w("u_c"), None);
    assert_eq!(w("top"), None);
    assert!(close(w("u_a/a_rather_long_instance_name").unwrap(), 1e-3));
    // Switching first: 0.5 mW + 2 nW.
    assert!(close(w("u_c/U1").unwrap(), 5e-4 + 2e-9));
    assert_eq!(w("Totals"), None);
    assert_eq!(map.cell_power_w.len(), 4);
}

#[test]
fn reports_without_power_values_are_errors() {
    let path = fixture("synopsys/alu_timing.rpt");
    let err = load_report_power(&path).unwrap_err().to_string();
    assert!(
        err.contains("alu_timing.rpt") && err.contains("no power values"),
        "{err}"
    );
    let header_only = "                Internal  Switching\nCell            Power     Power\n----------------------------------\n";
    assert!(
        parse_report_power(header_only, "h.rpt")
            .unwrap_err()
            .to_string()
            .contains("h.rpt")
    );
    assert!(load_report_power(&fixture("synopsys/missing.rpt")).is_err());
}

// ---------------------------------------------------------------- overlays

fn icc2() -> PhysicalLayout {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    load_def(
        &fixture("synopsys/alu_icc2.def"),
        Some(&lef),
        PdkPreset::Sky130,
    )
    .unwrap()
}

fn hier() -> (Design, ModuleId) {
    let d = parse_verilog(&ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..ParseOptions::default()
    })
    .unwrap();
    let top = d.find_module("alu_top").unwrap();
    (d, top)
}

fn overlay(scene: &Scene) -> Vec<&SceneItem> {
    scene
        .items
        .iter()
        .filter(|i| i.layer == LayerId::ACTIVITY_POWER)
        .collect()
}

fn overlay_z(scene: &Scene) -> Option<i32> {
    scene
        .layers
        .iter()
        .find(|l| l.id == LayerId::ACTIVITY_POWER)
        .map(|l| l.z_order)
}

/// Strokes of the overlay copies of \`r\`'s visible base lines and shapes.
fn strokes(scene: &Scene, r: DesignRef) -> Vec<Rgba> {
    let base: Vec<&Primitive> = (scene.items.iter())
        .filter(|i| i.design_ref == Some(r))
        .map(|i| &i.primitive)
        .collect();
    overlay(scene)
        .into_iter()
        .filter_map(|i| match &i.primitive {
            Primitive::Polyline { points, stroke, .. } => base
                .iter()
                .any(|p| matches!(p, Primitive::Polyline { points: q, .. } if q == points))
                .then_some(*stroke),
            _ => None,
        })
        .collect()
}

/// Overlay outlines copying a visible base rectangle or polygon of `r`.
fn outlined(scene: &Scene, r: DesignRef) -> usize {
    let base: Vec<&Primitive> = (scene.items.iter())
        .filter(|i| i.design_ref == Some(r))
        .map(|i| &i.primitive)
        .collect();
    let same = |a: &Primitive, b: &Primitive| match (a, b) {
        (Primitive::Rect { min, max, .. }, Primitive::Rect { min: m, max: n, .. }) => {
            min == m && max == n
        }
        (Primitive::Polygon { points, .. }, Primitive::Polygon { points: q, .. }) => points == q,
        _ => false,
    };
    (overlay(scene).iter())
        .filter(|o| base.iter().any(|b| same(&o.primitive, b)))
        .count()
}

fn phys_id(names: &[(u32, &str)], name: &str) -> u32 {
    names.iter().find(|n| n.1 == name).unwrap().0
}

#[test]
fn layout_power_paints_components_by_name() {
    let l = icc2();
    let map = load_report_power(&fixture("synopsys/alu_power.rpt")).unwrap();
    let mut scene = l.export_scene(None).unwrap();
    scene.layers[0].z_order = 5000;
    let before = scene.clone();
    let painted = apply_layout_activity_overlay(&mut scene, Some(&map), &l, None, None);
    // u_dec, u_rf, u_alu (hierarchy rows) and u_alu/u_add\/0 (a cell); not u_dec\/x.
    assert_eq!(painted, 4);
    assert_eq!(overlay_z(&scene), Some(5012));
    assert_eq!(scene.bounds, before.bounds);
    let items = overlay(&scene);
    assert!(items.iter().all(|i| i.design_ref.is_none()));
    assert_eq!(
        items
            .iter()
            .filter(|i| matches!(i.primitive, Primitive::Label { .. }))
            .count(),
        4
    );
    let comps: Vec<(u32, &str)> = l
        .components
        .iter()
        .map(|c| (c.id, c.inst_name.as_str()))
        .collect();
    let x = phys_id(&comps, "u_dec\\/x");
    assert!(
        before
            .items
            .iter()
            .any(|i| i.design_ref == Some(DesignRef::PhysicalCell(x)))
    );
    for p in before.items.iter().filter(|i| i.design_ref.is_some()) {
        let c = p.bounds().center();
        assert_eq!(scene.hit_test(c, 0.1), before.hit_test(c, 0.1));
    }

    // Idempotent, and stripped first even for None.
    let once = scene.clone();
    apply_layout_activity_overlay(&mut scene, Some(&map), &l, None, None);
    assert_eq!(scene, once);
    assert_eq!(
        apply_layout_activity_overlay(&mut scene, None, &l, None, None),
        0
    );
    assert_eq!(scene, before);

    // A summary-only report paints no cell.
    let summary = parse_report_power("Total Power = 1.0e-03\n", "s.rpt").unwrap();
    assert_eq!(
        apply_layout_activity_overlay(&mut scene, Some(&summary), &l, None, None),
        0
    );
    assert_eq!(scene, before);
}

#[test]
fn layout_saif_and_vcd_paint_nets() {
    let l = icc2();
    let nets: Vec<(u32, &str)> = l.nets.iter().map(|n| (n.id, n.net_name.as_str())).collect();
    let base = l.export_scene(None).unwrap();
    let saif = load_saif(&fixture("synopsys/alu.saif")).unwrap();
    let mut scene = base.clone();
    let painted = apply_layout_activity_overlay(&mut scene, Some(&saif), &l, None, None);
    let named: HashSet<u32> = [
        "clk",
        "reg_we",
        "alu_result\\[0\\]",
        "zero_flag",
        "u_alu/y\\[0\\]",
    ]
    .iter()
    .map(|n| phys_id(&nets, n))
    .collect();
    let drawn: HashSet<u32> = (base.items.iter())
        .filter_map(|i| match i.design_ref {
            Some(DesignRef::PhysicalNet(id)) if named.contains(&id) => Some(id),
            _ => None,
        })
        .collect();
    assert!(drawn.len() >= 3, "{drawn:?}");
    assert_eq!(painted, drawn.len());
    // Outlines and badges; VDD (wrapper "tb_alu/dut/" has no VDD) stays unpainted.
    assert!(overlay(&scene).len() > painted);
    assert!(outlined(&scene, DesignRef::PhysicalNet(phys_id(&nets, "clk"))) > 0);
    assert_eq!(
        outlined(&scene, DesignRef::PhysicalNet(phys_id(&nets, "VDD"))),
        0
    );

    // VCD only through a link, resolved through the cross-probe map.
    let (d, top) = hier();
    let x = CrossProbeMap::build(&d, top, &l);
    let vcd = load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap();
    let toggles = ActivityMap::from_vcd(&vcd, None);
    let link = VcdDesignLink::match_module(&vcd, &d, top, &HierarchyPath::default());
    assert!(!link.matched.is_empty());
    let mut scene = base.clone();
    for empty in [None, Some(&VcdDesignLink::default())] {
        assert_eq!(
            apply_layout_activity_overlay(&mut scene, Some(&toggles), &l, Some(&x), empty),
            0
        );
        assert_eq!(scene, base);
    }
    let via_resolve =
        apply_layout_activity_overlay(&mut scene, Some(&toggles), &l, Some(&x), Some(&link));
    assert!(via_resolve > 0);
    let clk = DesignRef::PhysicalNet(phys_id(&nets, "clk"));
    assert!(outlined(&scene, clk) > 0);
    // The same scene as the TUI draws it with the cross-probe map: RTL references.
    let mut rtl_scene = base.clone();
    for i in &mut rtl_scene.items {
        i.design_ref = i.design_ref.map(|r| match r {
            DesignRef::PhysicalCell(id) => x.resolve(PhysRef::Component(id)),
            DesignRef::PhysicalNet(id) => x.resolve(PhysRef::Net(id)),
            r => r,
        });
    }
    let direct =
        apply_layout_activity_overlay(&mut rtl_scene, Some(&toggles), &l, Some(&x), Some(&link));
    assert_eq!(direct, via_resolve);
    assert_eq!(overlay(&rtl_scene).len(), overlay(&scene).len());
}

#[test]
fn schematic_vcd_needs_its_link() {
    let (d, top) = hier();
    let vcd = load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap();
    let toggles = ActivityMap::from_vcd(&vcd, None);
    let link = VcdDesignLink::match_module(&vcd, &d, top, &HierarchyPath::default());
    let before = layout_module(&d, top);
    let mut scene = before.clone();
    assert_eq!(
        apply_schematic_activity_overlay(&mut scene, Some(&toggles), &d, top, "", None),
        0
    );
    assert_eq!(scene, before);
    let painted =
        apply_schematic_activity_overlay(&mut scene, Some(&toggles), &d, top, "", Some(&link));
    assert!(painted > 0);
    assert_eq!(overlay_z(&scene), Some(860));
    // A port and its net share one value: clk is painted once per item, same colour.
    let clk_net = d.module(top).find_net("clk").unwrap();
    let c = strokes(&scene, DesignRef::Net(top, clk_net));
    assert!(!c.is_empty() && c.iter().all(|&x| x == c[0]), "{c:?}");
    strip_activity_overlay(&mut scene);
    assert_eq!(scene, before);

    // Nothing toggled: neutral, not the cold end of the heat scale.
    let flat = ActivityMap {
        series_toggles: vec![0; toggles.series_toggles.len()],
        max_toggles: 0,
        ..toggles.clone()
    };
    apply_schematic_activity_overlay(&mut scene, Some(&flat), &d, top, "", Some(&link));
    let c = strokes(&scene, DesignRef::Net(top, clk_net));
    assert!(
        !c.is_empty() && c.iter().all(|&x| x == Rgba::rgb(148, 163, 184)),
        "{c:?}"
    );
}

#[test]
fn schematic_saif_sums_distinct_bus_bits_only() {
    let (d, top) = hier();
    let map = parse_saif(
        r"(SAIFILE (SAIFVERSION 2.0) (DIVIDER /)
          (INSTANCE tb (NET (clk (TC 3)))
            (INSTANCE dut (NET (clk (TC 20)) (alu_op\[0\] (TC 9)) (alu_op\[1\] (TC 9))
                               (instr (TC 10)) (instr\[0\] (TC 30))))))",
        "bus.saif",
    )
    .unwrap();
    let mut scene = layout_module(&d, top);
    let painted = apply_schematic_activity_overlay(&mut scene, Some(&map), &d, top, "", None);
    assert!(painted >= 3, "{painted}");
    let m = d.module(top);
    let color = |n: &str| strokes(&scene, DesignRef::Net(top, m.find_net(n).unwrap()));
    // clk 20 is the largest: the bus total of instr (10) is not added to its bit (30).
    assert!(color("clk").iter().all(|&c| c == HOT), "{:?}", color("clk"));
    assert!(!color("alu_op").is_empty() && color("alu_op").iter().all(|&c| c == HOT));
    assert!(
        !color("instr").is_empty() && color("instr").iter().all(|&c| c == WARM),
        "{:?}",
        color("instr")
    );
    let clk_port = m.ports.iter().find(|p| p.name == "clk").unwrap().id;
    assert!(
        scene
            .items
            .iter()
            .any(|i| i.design_ref == Some(DesignRef::Port(top, clk_port)))
    );
}

#[test]
fn schematic_power_on_the_gate_netlist() {
    let d = LoadConfig {
        paths: vec![fixture("synopsys/alu_syn.vg")],
        lib: vec![fixture("synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let top = d.primary_top().unwrap();
    let map = load_report_power(&fixture("synopsys/alu_power.rpt")).unwrap();
    let mut scene = layout_module(&d, top);
    let painted = apply_schematic_activity_overlay(&mut scene, Some(&map), &d, top, "", None);
    assert_eq!(painted, d.module(top).instances.len());
    assert_eq!(painted, 27);
    let labels = overlay(&scene)
        .iter()
        .filter(|i| matches!(i.primitive, Primitive::Label { .. }))
        .count();
    assert_eq!(labels, 5);
}
