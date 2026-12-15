//! 104,000-polygon sky130 GDSII files (hierarchical `AREF` and flat) shared by
//! `tests/phys_hier_perf.rs` and `benches/sililand_bench.rs`.

use gds21::{GdsArrayRef, GdsBoundary, GdsElement, GdsLibrary, GdsPoint, GdsStruct};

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
pub fn tile_elems(dx: i32, dy: i32) -> Vec<GdsElement> {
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
pub fn write_array_gds(path: &std::path::Path) {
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
pub fn write_flat_gds(path: &std::path::Path) {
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
