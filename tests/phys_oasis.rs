//! SEMI P39 OASIS reader: hand-written byte vectors for the encodings, records and
//! modal rules, error cases, a GDSII-vs-OASIS comparison, and
//! `fixtures/synopsys/alu_top.oas` with its generator.

use std::collections::HashMap;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::DeflateEncoder;
use gds21::{
    GdsArrayRef, GdsBoundary, GdsElement, GdsLibrary, GdsPath, GdsPoint, GdsStrans, GdsStruct,
    GdsStructRef, GdsTextElem,
};
use sililand::phys::{
    Affine2d, CellRef, PdkPreset, PdkStack, PhysCellDef, PhysGeom, PhysShape, PhysicalLayout,
    load_gds_with_stack, load_oasis, load_oasis_unindexed, load_oasis_unindexed_with_stack,
    load_oasis_with_stack,
};
use sililand::scene::{Aabb, LayerId, Point};

// ---- Hand-written files: 1 DBU = 1 um so coordinates read as written ----

const MAGIC: &[u8] = b"%SEMI-OASIS\r\n";

/// START: version "1.0", unit = real type 0 of 1, offset-flag 0, six (0, 0) table pairs.
const START: [u8; 20] = [
    0x01, 0x03, b'1', b'.', b'0', 0x00, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// END as KLayout writes it: the padding length is a zero spread over 254 bytes
/// (`0x80` x 253, then `0x00`), then validation scheme 0, 256 bytes in all.
fn klayout_end() -> Vec<u8> {
    let mut end = vec![0x02];
    end.extend([0x80; 253]);
    end.extend([0x00, 0x00]);
    end
}

/// `CELL` 14 with an inline name.
fn cell(name: &str) -> Vec<u8> {
    let mut rec = vec![0x0E, name.len() as u8];
    rec.extend(name.as_bytes());
    rec
}

fn file(body: &[u8]) -> Vec<u8> {
    [MAGIC, &START, body, &klayout_end()].concat()
}

fn temp(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "sililand_phys_oasis_{}_{tag}.oas",
        std::process::id()
    ))
}

/// Saves `bytes` to a per-test temp file and loads it with the generic preset.
fn load(tag: &str, bytes: &[u8]) -> anyhow::Result<PhysicalLayout> {
    let path = temp(tag);
    std::fs::write(&path, bytes).unwrap();
    let layout = load_oasis(&path, None, PdkPreset::Generic);
    std::fs::remove_file(&path).unwrap();
    layout
}

fn load_err(tag: &str, bytes: &[u8]) -> String {
    format!("{:#}", load(tag, bytes).unwrap_err())
}

/// The geometry of `s`, a repetition's copies row by row.
fn copies(s: &PhysShape) -> Vec<PhysGeom> {
    let PhysGeom::Repeated(r) = &s.geom else {
        return vec![s.geom.clone()];
    };
    let (cs, rs) = (r.grid.col_step, r.grid.row_step);
    let mut out = Vec::new();
    for row in 0..r.grid.rows {
        for c in 0..r.grid.cols {
            let (c, row) = (f64::from(c), f64::from(row));
            let at = Affine2d {
                tx: c * cs.x + row * rs.x,
                ty: c * cs.y + row * rs.y,
                ..Affine2d::IDENTITY
            };
            out.push(match &r.geom {
                PhysGeom::Rect(b) => PhysGeom::Rect(at.apply_aabb(*b)),
                PhysGeom::Polygon(pts) => {
                    PhysGeom::polygon(pts.iter().map(|&p| at.apply(p)).collect())
                }
                PhysGeom::Label(l) => PhysGeom::label(at.apply(l.pos), l.text.clone(), l.anchor),
                g => panic!("OASIS repeats no {g:?}"),
            });
        }
    }
    out
}

/// The shapes of a cell with each repetition's copies, on their layers.
fn expanded(shapes: &[PhysShape]) -> Vec<(LayerId, PhysGeom)> {
    (shapes.iter())
        .flat_map(|s| copies(s).into_iter().map(|g| (s.layer, g)))
        .collect()
}

fn owned(cell: &PhysCellDef) -> Vec<PhysShape> {
    cell.shapes().map(|s| s.into_owned()).collect()
}

fn top_geoms(layout: &PhysicalLayout) -> Vec<PhysGeom> {
    let top = owned(&layout.cells[layout.top_cell]);
    expanded(&top).into_iter().map(|(_, g)| g).collect()
}

fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> PhysGeom {
    PhysGeom::Rect(Aabb::new(x0.into(), y0.into(), x1.into(), y1.into()))
}

fn poly(pts: &[(i32, i32)]) -> PhysGeom {
    PhysGeom::polygon(
        pts.iter()
            .map(|&(x, y)| Point::new(x.into(), y.into()))
            .collect(),
    )
}

/// A `PATH` ribbon's corner count and bounding box.
fn ribbon(geom: &PhysGeom) -> (usize, Aabb) {
    let PhysGeom::Polygon(pts) = geom else {
        panic!("{geom:?} is not a ribbon polygon");
    };
    (pts.len(), geom.bbox())
}

fn layer_name(layout: &PhysicalLayout, id: LayerId) -> String {
    let layer = layout.layers.iter().find(|l| l.id == id).unwrap();
    layer.name.to_string()
}

fn assert_close(a: Aabb, b: Aabb) {
    let d = [
        a.min_x - b.min_x,
        a.min_y - b.min_y,
        a.max_x - b.max_x,
        a.max_y - b.max_y,
    ];
    assert!(d.iter().all(|v| v.abs() < 1e-9), "{a:?} != {b:?}");
}

fn assert_point(a: Point, b: Point) {
    assert!(
        (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9,
        "{a:?} != {b:?}"
    );
}

// ---- Encodings, records and modal variables ----

#[test]
fn sint_is_sign_magnitude_and_xy_modes_and_square_set_height() {
    let mut body = cell("TOP");
    body.extend([
        // RECTANGLE SWHXYRDL = 0111_1011: layer 1, datatype 0, w 10, h 7,
        // x = s-int 0xD9 0x04 (601: odd, so -300), y = 0x06 (+3).
        0x14, 0x7B, 0x01, 0x00, 0x0A, 0x07, 0xD9, 0x04, 0x06,
        // Square S W X = 1101_0000: w 3 (height becomes 3 too), x = 0x28 (+20).
        0x14, 0xD0, 0x03, 0x28, //
        // X only: 3 x 3 from the modals, x = 0x50 (+40).
        0x14, 0x10, 0x50, //
        // XYRELATIVE, then X Y: x 0x05 (-2), y 0x03 (-1) from (40, 3).
        0x10, 0x14, 0x18, 0x05, 0x03, //
        // XYABSOLUTE, Y only: y = 0x0B (-5), x stays 38.
        0x0F, 0x14, 0x08, 0x0B,
    ]);
    let layout = load("sint", &file(&body)).unwrap();
    assert_eq!(layout.title, "TOP");
    assert_eq!(
        top_geoms(&layout),
        [
            rect(-300, 3, -290, 10),
            rect(20, 3, 23, 6),
            rect(40, 3, 43, 6),
            rect(38, 2, 41, 5),
            rect(38, -5, 41, -2),
        ]
    );
}

#[test]
fn point_lists_0_to_5_close_only_polygons() {
    let mut body = cell("TOP");
    body.extend([
        // POLYGON 00PXYRDL = 0011_1011: layer 1, datatype 0; point-list type 0
        // (horizontal first), 4 one-deltas 10, 5, -4, 3; at (0, 0). The polygon
        // gets the closing corner (0, 8).
        0x15, 0x3B, 0x01, 0x00, 0x00, 0x04, 0x14, 0x0A, 0x09, 0x06, 0x00, 0x00,
        // P X: type 1 (vertical first) 4, 6, closed by (6, 0): a rectangle at x 20.
        0x15, 0x30, 0x01, 0x02, 0x08, 0x0C, 0x28,
        // Type 2 (2-delta): E4 N4 W2 S2 W2, at x 30.
        0x15, 0x30, 0x02, 0x05, 0x10, 0x11, 0x0A, 0x0B, 0x0A, 0x3C,
        // Type 3 (3-delta): SE1 E2 NE1 N2 NW1 W2 SW1, at x 40.
        0x15, 0x30, 0x03, 0x07, 0x0F, 0x10, 0x0C, 0x11, 0x0D, 0x12, 0x0E, 0x50,
        // Type 4 (g-delta): 8-way E4 (0x40), then free (3, 5) and (-7, -2), at x 50.
        0x15, 0x30, 0x04, 0x03, 0x40, 0x0D, 0x0A, 0x1F, 0x05, 0x64,
        // Type 5 (double delta): E2, N2, NW2 add to the step, the step to the point; x 60.
        0x15, 0x30, 0x05, 0x03, 0x20, 0x22, 0x2A, 0x78,
        // PATH EWPXYRDL = 1111_0000: half-width 1, extensions flush/flush (0b0101),
        // type 0 list 10, 5 (not closed), at x 100.
        0x16, 0xF0, 0x01, 0x05, 0x00, 0x02, 0x14, 0x0A, 0xC8, 0x01,
        // POLYGON with the same list: closed by (0, 5), a rectangle at x 80.
        0x15, 0x30, 0x00, 0x02, 0x14, 0x0A, 0xA0, 0x01,
        // PATH X only, at x 140: the PATH list, not the POLYGON's.
        0x16, 0x10, 0x98, 0x02, //
        // PATH type 3 list S5 E5, at x 120.
        0x16, 0x30, 0x03, 0x02, 0x2B, 0x28, 0xF0, 0x01,
        // POLYGON X only, at x 160: still the POLYGON list.
        0x15, 0x10, 0xC0, 0x02,
    ]);
    let layout = load("point_lists", &file(&body)).unwrap();
    let g = top_geoms(&layout);
    assert_eq!(g.len(), 11);
    assert_eq!(
        g[..6],
        [
            poly(&[(0, 0), (10, 0), (10, 5), (6, 5), (6, 8), (0, 8)]),
            rect(20, 0, 26, 4),
            poly(&[(30, 0), (34, 0), (34, 4), (32, 4), (32, 2), (30, 2)]),
            poly(&[
                (40, 0),
                (41, -1),
                (43, -1),
                (44, 0),
                (44, 2),
                (43, 3),
                (41, 3),
                (40, 2)
            ]),
            poly(&[(50, 0), (54, 0), (57, 5), (50, 3)]),
            poly(&[(60, 0), (62, 0), (64, 2), (64, 6)]),
        ]
    );
    // Centerline (100,0)-(110,0)-(110,5): 3 points give 6 ribbon corners, and the
    // ribbon stops at y 5 (a closing segment back to x 100 would reach y 6).
    let (n, bbox) = ribbon(&g[6]);
    assert_eq!(n, 6);
    assert_close(bbox, Aabb::new(100.0, -1.0, 111.0, 5.0));
    assert_eq!(g[7], rect(80, 0, 90, 5));
    let (n, bbox) = ribbon(&g[8]);
    assert_eq!(n, 6);
    assert_close(bbox, Aabb::new(140.0, -1.0, 151.0, 5.0));
    // (120,0)-(120,-5)-(125,-5).
    let (n, bbox) = ribbon(&g[9]);
    assert_eq!(n, 6);
    assert_close(bbox, Aabb::new(119.0, -6.0, 125.0, 0.0));
    assert_eq!(g[10], rect(160, 0, 170, 5));
}

#[test]
fn path_extension_schemes_and_modals() {
    let mut body = cell("TOP");
    body.extend([
        // PATH E W P X Y D L: layer 1, datatype 0, half-width 2, scheme 0b1011
        // (start: half-width, end: explicit s-int 0x08 = +4), type 0 list 10, at (0, 0).
        0x16, 0xFB, 0x01, 0x00, 0x02, 0x0B, 0x08, 0x00, 0x01, 0x14, 0x00, 0x00,
        // X only, at x 20: half-width, extensions and list all modal.
        0x16, 0x10, 0x28, //
        // E X: scheme 0b0101, both ends flush, at x 40.
        0x16, 0x90, 0x05, 0x50, //
        // E X: scheme 0b0010, start modal (flush now), end half-width, at x 60.
        0x16, 0x90, 0x02, 0x78,
    ]);
    let layout = load("path_ext", &file(&body)).unwrap();
    // Each is one horizontal segment, so a Rect.
    let boxes: Vec<Aabb> = top_geoms(&layout)
        .iter()
        .map(|g| match g {
            PhysGeom::Rect(b) => *b,
            g => panic!("{g:?} is not a Rect"),
        })
        .collect();
    let want = [(-2.0, 14.0), (18.0, 34.0), (40.0, 50.0), (60.0, 72.0)];
    assert_eq!(boxes.len(), want.len());
    for (bbox, (x0, x1)) in boxes.into_iter().zip(want) {
        assert_close(bbox, Aabb::new(x0, -2.0, x1, 2.0));
    }
}

#[test]
fn trapezoids_23_to_25() {
    let mut body = cell("TOP");
    body.extend([
        // TRAPEZOID 23 OWHXYRDL = 0111_1011: layer 1, datatype 0, w 10, h 4,
        // delta-a +2 (0x04), delta-b -3 (0x07), at (0, 0).
        0x17, 0x7B, 0x01, 0x00, 0x0A, 0x04, 0x04, 0x07, 0x00, 0x00,
        // 24 (delta-a only), O X: vertical, 10 x 4 from the modals, delta-a -1, at x 20.
        0x18, 0x90, 0x03, 0x28,
        // 25 (delta-b only), X: horizontal, delta-b +10 = w, so the bottom edge
        // shrinks to a point and the shape is a triangle; at x 40.
        0x19, 0x10, 0x14, 0x50,
    ]);
    let layout = load("trapezoid", &file(&body)).unwrap();
    assert_eq!(
        top_geoms(&layout),
        [
            poly(&[(0, 0), (2, 4), (7, 4), (10, 0)]),
            poly(&[(20, 0), (20, 4), (30, 4), (30, 1)]),
            poly(&[(40, 0), (40, 4), (50, 4)]),
        ]
    );
}

#[test]
fn ctrapezoid_writes_implied_dimensions_back_to_modals() {
    let mut body = cell("TOP");
    body.extend([
        // CTRAPEZOID TWHXYRDL = 1101_1011: layer 1, datatype 0, type 16 (h = w), w 4, at (0, 0).
        0x1A, 0xDB, 0x01, 0x00, 0x10, 0x04, 0x00, 0x00,
        // RECTANGLE X only, at x 10: 4 x 4, the height written back above.
        0x14, 0x10, 0x14, //
        // T H X: type 20 (w = 2h), h 3, at x 20; the width becomes 6.
        0x1A, 0xB0, 0x14, 0x03, 0x28, //
        0x14, 0x10, 0x3C, //
        // T W X: type 22 (h = 2w), w 2, at x 40; the height becomes 4.
        0x1A, 0xD0, 0x16, 0x02, 0x50, //
        0x14, 0x10, 0x64, //
        // T W X: type 25 (square), w 5, at x 60; then X only reuses type and width.
        0x1A, 0xD0, 0x19, 0x05, 0x78, //
        0x1A, 0x10, 0x8C, 0x01, //
        0x14, 0x10, 0xA0, 0x01,
    ]);
    let layout = load("ctrapezoid_modal", &file(&body)).unwrap();
    assert_eq!(
        top_geoms(&layout),
        [
            poly(&[(0, 0), (0, 4), (4, 0)]),
            rect(10, 0, 14, 4),
            poly(&[(20, 0), (23, 3), (26, 0)]),
            rect(30, 0, 36, 3),
            poly(&[(40, 0), (40, 4), (42, 2)]),
            rect(50, 0, 52, 4),
            rect(60, 0, 65, 5),
            rect(70, 0, 75, 5),
            rect(80, 0, 85, 5),
        ]
    );
}

#[test]
fn ctrapezoid_all_26_types() {
    let mut body = cell("TOP");
    // (type, w, h) as stored: only the given dimension for types that imply the other.
    let dims: Vec<(u8, u8, u8)> = (0..26u8)
        .map(|t| match t {
            0..=7 | 24 => (t, 5, 2),
            8..=15 => (t, 2, 5),
            16..=19 | 25 => (t, 3, 0),
            20 | 21 => (t, 0, 2),
            _ => (t, 2, 0),
        })
        .collect();
    for &(t, w, h) in &dims {
        // TWHXYRDL with T, layer 1, datatype 0, at the modal (0, 0).
        let info = 0x83 | if w > 0 { 0x40 } else { 0 } | if h > 0 { 0x20 } else { 0 };
        body.extend([0x1A, info, 0x01, 0x00, t]);
        body.extend([w, h].into_iter().filter(|&d| d > 0));
    }
    let layout = load("ctrapezoid_types", &file(&body)).unwrap();
    let want: [&[(i32, i32)]; 24] = [
        // 0..=7, 5 x 2, horizontal parallel edges, 45-degree cuts:
        &[(0, 0), (0, 2), (3, 2), (5, 0)], // top right
        &[(0, 0), (0, 2), (5, 2), (3, 0)], // bottom right
        &[(0, 0), (2, 2), (5, 2), (5, 0)], // top left
        &[(2, 0), (0, 2), (5, 2), (5, 0)], // bottom left
        &[(0, 0), (2, 2), (3, 2), (5, 0)], // both top
        &[(2, 0), (0, 2), (5, 2), (3, 0)], // both bottom
        &[(0, 0), (2, 2), (5, 2), (3, 0)], // parallelogram leaning right
        &[(2, 0), (0, 2), (3, 2), (5, 0)], // parallelogram leaning left
        // 8..=15, 2 x 5, vertical parallel edges:
        &[(0, 0), (0, 5), (2, 3), (2, 0)], // top right
        &[(0, 0), (0, 3), (2, 5), (2, 0)], // top left
        &[(0, 0), (0, 5), (2, 5), (2, 2)], // bottom right
        &[(0, 2), (0, 5), (2, 5), (2, 0)], // bottom left
        &[(0, 0), (0, 5), (2, 3), (2, 2)], // both right
        &[(0, 2), (0, 3), (2, 5), (2, 0)], // both left
        &[(0, 0), (0, 3), (2, 5), (2, 2)], // parallelogram rising right
        &[(0, 2), (0, 5), (2, 3), (2, 0)], // parallelogram falling right
        // 16..=19, right triangles with legs 3 (h = w), by right-angle corner:
        &[(0, 0), (0, 3), (3, 0)], // bottom left
        &[(0, 0), (0, 3), (3, 3)], // top left
        &[(0, 0), (3, 3), (3, 0)], // bottom right
        &[(0, 3), (3, 3), (3, 0)], // top right
        // 20, 21: h 2 gives w 4, apex up / down.
        &[(0, 0), (2, 2), (4, 0)],
        &[(0, 2), (4, 2), (2, 0)],
        // 22, 23: w 2 gives h 4, apex right / left.
        &[(0, 0), (0, 4), (2, 2)],
        &[(2, 0), (0, 2), (2, 4)],
    ];
    let g = top_geoms(&layout);
    assert_eq!(g.len(), 26);
    let sorted = |geom: &PhysGeom| {
        let PhysGeom::Polygon(pts) = geom else {
            panic!("{geom:?} is not a polygon");
        };
        let mut v: Vec<(i32, i32)> = pts.iter().map(|p| (p.x as i32, p.y as i32)).collect();
        v.sort();
        v
    };
    for (t, want) in want.iter().enumerate() {
        let mut want = want.to_vec();
        want.sort();
        assert_eq!(sorted(&g[t]), want, "CTRAPEZOID type {t}");
    }
    assert_eq!(g[24], rect(0, 0, 5, 2));
    assert_eq!(g[25], rect(0, 0, 3, 3));
}

#[test]
fn name_property_and_xgeometry_records_keep_the_stream_in_step() {
    let mut body = cell("TOP");
    body.extend([
        // PROPNAME "P"; PROPSTRING "s" as reference 3; LAYERNAME "M1" for layer
        // interval type 3 [5] and datatype interval type 4 [6, 7].
        0x07, 0x01, b'P', //
        0x0A, 0x01, b's', 0x03, //
        0x0B, 0x02, b'M', b'1', 0x03, 0x05, 0x04, 0x06, 0x07, //
        // XNAME attribute 0 "x"; XELEMENT attribute 1 "e".
        0x1E, 0x00, 0x01, b'x', //
        0x20, 0x01, 0x01, b'e', //
        // XGEOMETRY 000XYRDL = 0001_1111: attribute 0, layer 5, datatype 6, "ab",
        // x 30, y 40, repetition type 2: 2 columns 10 apart.
        0x21, 0x1F, 0x00, 0x05, 0x06, 0x02, b'a', b'b', 0x3C, 0x50, 0x02, 0x00, 0x0A,
        // PROPERTY UUUUVCNS = 0100_0100: name "P", 4 values: u-int 7, a-string "hi",
        // f64 1.5, PROPSTRING reference 3.
        0x1C, 0x44, 0x01, b'P', 0x08, 0x07, 0x0A, 0x02, b'h', b'i', 0x07, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0xF8, 0x3F, 0x0D, 0x03,
        // UUUU = 15, name by reference 0, explicit count 2: real 3/4, s-int -2.
        0x1C, 0xF6, 0x00, 0x02, 0x04, 0x03, 0x04, 0x09, 0x05,
        // PROPERTY repeat (29), then V = 1: the last value list again.
        0x1D, 0x1C, 0x08,
        // RECTANGLE W H R: 2 x 2 at XGEOMETRY's layer, position and repetition (type 0).
        0x14, 0x64, 0x02, 0x02, 0x00,
    ]);
    let layout = load("xgeometry", &file(&body)).unwrap();
    assert_eq!(
        top_geoms(&layout),
        [rect(30, 40, 32, 42), rect(40, 40, 42, 42)]
    );
    let top = &layout.cells[layout.top_cell];
    assert_eq!(layer_name(&layout, top.shape(0).layer), "L5/6");
}

#[test]
fn cblock_keeps_modals_across_its_boundaries() {
    let mut body = cell("TOP");
    body.extend([
        // RECTANGLE W H X Y D L: layer 1, datatype 0, 4 x 2 at (0, 0).
        0x14, 0x7B, 0x01, 0x00, 0x04, 0x02, 0x00, 0x00,
        // C-BLOCK: DEFLATE, 3 bytes inflated, 8 compressed: one stored block
        // (BFINAL 1, BTYPE 00; LEN 3, NLEN !3) holding RECTANGLE X 10.
        0x22, 0x00, 0x03, 0x08, 0x01, 0x03, 0x00, 0xFC, 0xFF, 0x14, 0x10, 0x14,
        // Back in the file: RECTANGLE X 20 on the same modals.
        0x14, 0x10, 0x28,
    ]);
    let layout = load("cblock", &file(&body)).unwrap();
    assert_eq!(
        top_geoms(&layout),
        [rect(0, 0, 4, 2), rect(10, 0, 14, 2), rect(20, 0, 24, 2)]
    );
}

#[test]
fn forward_names_with_tables_in_end_and_a_signature() {
    // START: version "1.0", unit 1, offset-flag 1 (the table pairs move to END).
    let start = [0x01, 0x03, b'1', b'.', b'0', 0x00, 0x01, 0x01];
    let body = [
        // CELL 13 reference 0, named only by the CELLNAME records below.
        0x0D, 0x00, //
        // PLACEMENT CNXYRAAF = 1110_0000: cell reference 1, x 10.
        0x11, 0xE0, 0x01, 0x14, //
        0x0D, 0x01, //
        0x14, 0x7B, 0x01, 0x00, 0x02, 0x02, 0x00, 0x00,
        // TEXT 0CNXYRTL = 0111_1011: text reference 5, textlayer 1, texttype 0, at (1, 1).
        0x13, 0x7B, 0x05, 0x01, 0x00, 0x02, 0x02,
        // CELLNAME 3 "TOP" (0), "LEAF" (1); TEXTSTRING 6 "hi" as reference 5.
        0x03, 0x03, b'T', b'O', b'P', //
        0x03, 0x04, b'L', b'E', b'A', b'F', //
        0x06, 0x02, b'h', b'i', 0x05,
    ];
    // END: 6 (0, 0) table pairs, padding string of 236 bytes, scheme 1 (CRC32)
    // and its 4-byte signature: 1 + 12 + 2 + 236 + 1 + 4 = 256 bytes.
    let mut end = vec![0x02];
    end.extend([0; 12]);
    end.extend([0xEC, 0x01]);
    end.extend([0; 236]);
    end.extend([0x01, 0xDE, 0xAD, 0xBE, 0xEF]);
    assert_eq!(end.len(), 256);
    let layout = load("forward", &[MAGIC, &start, &body, &end].concat()).unwrap();
    assert_eq!(layout.title, "TOP");
    let top = &layout.cells[layout.top_cell];
    assert_eq!(top.ref_count(), 1);
    let r = layout.ref_at(layout.top_cell, 0);
    let leaf = &layout.cells[r.cell_idx];
    assert_eq!(leaf.name, "LEAF");
    assert_point(r.origin, Point::new(10.0, 0.0));
    assert_eq!(leaf.shape_count(), 2);
    assert_eq!(leaf.shape(0).geom, rect(0, 0, 2, 2));
    let PhysGeom::Label(label) = &leaf.shape(1).geom else {
        panic!("{:?} is not a label", leaf.shape(1).geom);
    };
    assert_eq!(label.text, "hi");
    assert_point(label.pos, Point::new(1.0, 1.0));
}

#[test]
fn placements_and_regular_repetitions_become_array_grids() {
    let mut body = cell("LEAF");
    body.extend([0x14, 0x7B, 0x01, 0x00, 0x02, 0x01, 0x00, 0x00]);
    body.extend(cell("TOP"));
    body.extend([
        // PLACEMENT 17 CNXYRAAF = 1011_1000: "LEAF" at (0, 0), repetition 1:
        // 3 x 2, x-space 5, y-space 3.
        0x11, 0xB8, 0x04, b'L', b'E', b'A', b'F', 0x00, 0x00, 0x01, 0x01, 0x00, 0x05, 0x03,
        // X, AA = 01 (90 degrees), F: at x 20.
        0x11, 0x23, 0x28, //
        // PLACEMENT 18 CNXYRMAF = 0010_0110: magnification 2 and angle 45 (reals
        // of type 0) before x 30.
        0x12, 0x26, 0x00, 0x02, 0x00, 0x2D, 0x3C,
        // X R: at x 40, repetition 8: 2 x 2 along g-deltas (3, 1) and N4.
        0x11, 0x28, 0x50, 0x08, 0x00, 0x00, 0x0D, 0x02, 0x42,
        // At x 60, repetition 4: 3 along x, spaces 2 and 5.
        0x11, 0x28, 0x78, 0x04, 0x01, 0x02, 0x05,
        // At x 80, repetition 11: 2 placements, grid 10, g-delta NE1.
        0x11, 0x28, 0xA0, 0x01, 0x0B, 0x00, 0x0A, 0x18,
        // At x 100, repetition 0: the previous one again.
        0x11, 0x28, 0xC8, 0x01, 0x00, // At x 120, repetition 9: 3 along g-delta (2, -1).
        0x11, 0x28, 0xF0, 0x01, 0x09, 0x01, 0x09, 0x03,
        // At x 140, repetition 2: 2 columns 4 apart; at x 160, repetition 3: 2 rows 6 apart.
        0x11, 0x28, 0x98, 0x02, 0x02, 0x00, 0x04, //
        0x11, 0x28, 0xC0, 0x02, 0x03, 0x00, 0x06,
    ]);
    let layout = load("placements", &file(&body)).unwrap();
    assert_eq!(layout.title, "TOP");
    let top = &layout.cells[layout.top_cell];
    // (origin, angle, reflect, mag, cols, rows, col step, row step)
    type Want = ((f64, f64), f64, bool, f64, u32, u32, (f64, f64), (f64, f64));
    let single = |x: f64, y: f64| ((x, y), 0.0, false, 1.0, 1, 1, (0.0, 0.0), (0.0, 0.0));
    let want: Vec<Want> = vec![
        ((0.0, 0.0), 0.0, false, 1.0, 3, 2, (5.0, 0.0), (0.0, 3.0)),
        ((20.0, 0.0), 90.0, true, 1.0, 1, 1, (0.0, 0.0), (0.0, 0.0)),
        ((30.0, 0.0), 45.0, false, 2.0, 1, 1, (0.0, 0.0), (0.0, 0.0)),
        ((40.0, 0.0), 0.0, false, 1.0, 2, 2, (3.0, 1.0), (0.0, 4.0)),
        single(60.0, 0.0),
        single(62.0, 0.0),
        single(67.0, 0.0),
        single(80.0, 0.0),
        single(90.0, 10.0),
        single(100.0, 0.0),
        single(110.0, 10.0),
        ((120.0, 0.0), 0.0, false, 1.0, 3, 1, (2.0, -1.0), (0.0, 0.0)),
        ((140.0, 0.0), 0.0, false, 1.0, 2, 1, (4.0, 0.0), (0.0, 0.0)),
        ((160.0, 0.0), 0.0, false, 1.0, 1, 2, (0.0, 0.0), (0.0, 6.0)),
    ];
    assert_eq!(top.ref_count(), want.len());
    let refs: Vec<_> = top.decoded_refs(&layout.cells).collect();
    for (r, w) in refs.iter().zip(want) {
        let (origin, angle, reflect, mag, cols, rows, col, row) = w;
        assert_eq!(layout.cells[r.cell_idx].name, "LEAF");
        assert_point(r.origin, Point::new(origin.0, origin.1));
        assert_eq!((r.angle_deg, r.reflect_x, r.mag), (angle, reflect, mag));
        assert_eq!(
            (r.cols(), r.rows(), r.is_array()),
            (cols, rows, cols * rows > 1)
        );
        assert_point(r.col_step(), Point::new(col.0, col.1));
        assert_point(r.row_step(), Point::new(row.0, row.1));
    }
    // The 3 x 2 grid of 2 x 1 cells spans (0, 0)..(12, 4).
    assert_close(refs[0].parent_bbox, Aabb::new(0.0, 0.0, 12.0, 4.0));
}

#[test]
fn shape_repetitions_expand_from_the_base_position() {
    let mut body = cell("TOP");
    body.extend([
        // RECTANGLE W H X Y R D L: layer 1, datatype 0, 1 x 1 at (0, 0),
        // repetition 2: 3 columns 4 apart.
        0x14, 0x7F, 0x01, 0x00, 0x01, 0x01, 0x00, 0x00, 0x02, 0x01, 0x04,
        // Y R at y 10, repetition 3: 2 rows 5 apart.
        0x14, 0x0C, 0x14, 0x03, 0x00, 0x05,
        // At y 20, repetition 5: 2 along x, grid 3, space 2.
        0x14, 0x0C, 0x28, 0x05, 0x00, 0x03, 0x02,
        // At y 30, repetition 6: 3 along y, spaces 1 and 2.
        0x14, 0x0C, 0x3C, 0x06, 0x01, 0x01, 0x02,
        // At y 40, repetition 7: 2 along y, grid 4, space 3.
        0x14, 0x0C, 0x50, 0x07, 0x00, 0x04, 0x03,
        // At y 60, repetition 10: 3 along g-deltas E1 and N2.
        0x14, 0x0C, 0x78, 0x0A, 0x01, 0x10, 0x22,
        // TEXT 0CNXYRTL = 0101_1111: "t", textlayer 1, texttype 0, at (0, 100),
        // repetition 2: 2 columns 7 apart.
        0x13, 0x5F, 0x01, b't', 0x01, 0x00, 0x00, 0xC8, 0x01, 0x02, 0x00, 0x07,
    ]);
    let layout = load("shape_reps", &file(&body)).unwrap();
    let mut corners = Vec::new();
    let mut labels = Vec::new();
    for g in top_geoms(&layout) {
        match g {
            PhysGeom::Rect(b) => corners.push((b.min_x as i32, b.min_y as i32)),
            PhysGeom::Label(l) => labels.push((l.text.to_string(), l.pos)),
            other => panic!("unexpected {other:?}"),
        }
    }
    corners.sort();
    let mut want = vec![
        (0, 0),
        (4, 0),
        (8, 0),
        (0, 10),
        (0, 15),
        (0, 20),
        (6, 20),
        (0, 30),
        (0, 31),
        (0, 33),
        (0, 40),
        (0, 52),
        (0, 60),
        (1, 60),
        (1, 62),
    ];
    want.sort();
    assert_eq!(corners, want);
    assert_eq!(labels.len(), 2);
    assert_eq!(labels[0].0, "t");
    assert_point(labels[0].1, Point::new(0.0, 100.0));
    assert_point(labels[1].1, Point::new(7.0, 100.0));
}

#[test]
fn top_cell_counts_each_record_once_before_repetition() {
    let mut body = cell("A");
    // One RECTANGLE repeated 10 times (repetition 2, dimension 8).
    body.extend([
        0x14, 0x7F, 0x01, 0x00, 0x01, 0x01, 0x00, 0x00, 0x02, 0x08, 0x02,
    ]);
    body.extend(cell("B"));
    body.extend([
        0x14, 0x7B, 0x01, 0x00, 0x01, 0x01, 0x00, 0x00, 0x14, 0x10, 0x04,
    ]);
    let layout = load("elems", &file(&body)).unwrap();
    assert_eq!(
        layout.title, "B",
        "B has 2 records, A 1 record of 10 shapes"
    );
}

#[test]
fn layers_resolve_through_the_stack_and_past_i16() {
    let mut body = cell("TOP");
    body.extend([
        // RECTANGLE on 235/4 (prBoundary in every preset), then on layer 40000
        // (u-int 0xC0 0xB8 0x02), datatype 1.
        0x14, 0x7B, 0xEB, 0x01, 0x04, 0x01, 0x01, 0x00, 0x00, //
        0x14, 0x03, 0xC0, 0xB8, 0x02, 0x01,
    ]);
    let layout = load("layers", &file(&body)).unwrap();
    let top = &layout.cells[layout.top_cell];
    let names: Vec<String> = top.shapes().map(|s| layer_name(&layout, s.layer)).collect();
    assert_eq!(names, ["prBoundary", "L40000/1"]);
}

// ---- Errors ----

#[test]
fn rejects_bad_magic_unit_and_long_integers() {
    let bad_magic = [b"%SEMI-OASIS\n".as_slice(), &START, &klayout_end()].concat();
    assert!(load_err("magic", &bad_magic).contains("not an OASIS file"));

    // Units 0, -5 (type 1), -1/2 (type 3) and 1/0 (type 2).
    for (tag, unit, msg) in [
        ("unit_zero", &[0x00, 0x00][..], "unit 0 is not a positive"),
        ("unit_negative", &[0x01, 0x05], "unit -5 is not a positive"),
        (
            "unit_negative_reciprocal",
            &[0x03, 0x02],
            "unit -0.5 is not a positive",
        ),
        ("unit_zero_denominator", &[0x02, 0x00], "zero denominator"),
    ] {
        let start = [&[0x01, 0x03, b'1', b'.', b'0'][..], unit, &[0x00], &[0; 12]].concat();
        let bytes = [MAGIC, &start, &klayout_end()].concat();
        let err = load_err(tag, &bytes);
        assert!(err.contains(msg), "{tag}: {err}");
    }

    // An 11-byte u-int width: the 10-byte limit holds everywhere but END padding.
    let mut body = cell("TOP");
    body.extend([0x14, 0x7B, 0x01, 0x00]);
    body.extend([0x80; 10]);
    body.extend([0x00, 0x01, 0x00, 0x00]);
    let err = load_err("long_uint", &file(&body));
    assert!(err.contains("longer than 10 bytes"), "{err}");
}

#[test]
fn every_real_type_reads_as_the_unit() {
    // A 1000 DBU wide rectangle under each encoding of the unit.
    for (tag, unit, width_um) in [
        ("real0", &[0x00, 0xE8, 0x07][..], 1.0),
        ("real2", &[0x02, 0x04], 4000.0),
        ("real4", &[0x04, 0xD0, 0x0F, 0x02], 1.0),
        ("real6", &[0x06, 0x00, 0x00, 0x7A, 0x44], 1.0),
        ("real7", &[0x07, 0, 0, 0, 0, 0, 0x40, 0x8F, 0x40], 1.0),
    ] {
        let start = [&[0x01, 0x03, b'1', b'.', b'0'][..], unit, &[0x00], &[0; 12]].concat();
        let mut body = cell("TOP");
        body.extend([0x14, 0x7B, 0x01, 0x00, 0xE8, 0x07, 0xE8, 0x07, 0x00, 0x00]);
        let bytes = [MAGIC, &start, &body, &klayout_end()].concat();
        let layout = load(tag, &bytes).unwrap();
        let w = top_geoms(&layout)[0].bbox().width();
        assert!((w - width_um).abs() < 1e-9, "{tag}: width {w}");
    }
}

#[test]
fn rejects_truncated_end_and_circle() {
    let mut bytes = file(&cell("TOP"));
    bytes.truncate(bytes.len() - 156);
    let err = load_err("truncated_end", &bytes);
    assert!(
        err.contains("record 2") && err.contains("ends before"),
        "{err}"
    );

    // A 255-byte END: one 0x80 short.
    let mut bytes = [MAGIC, &START[..], &cell("TOP")].concat();
    bytes.push(0x02);
    bytes.extend([0x80; 252]);
    bytes.extend([0x00, 0x00]);
    let err = load_err("short_end", &bytes);
    assert!(err.contains("END record is 255 bytes"), "{err}");

    // CIRCLE after the 13-byte magic, the 20-byte START and the 5-byte CELL.
    let mut body = cell("TOP");
    body.extend([0x1B, 0x3B, 0x01, 0x00, 0x04, 0x00, 0x00]);
    let err = load_err("circle", &file(&body));
    assert!(
        err.contains("record 27 at byte 38") && err.contains("CIRCLE"),
        "{err}"
    );
}

#[test]
fn rejects_nested_cblock_inner_end_and_length_mismatches() {
    let cases: [(&str, &[u8], &str); 5] = [
        // A C-BLOCK holding a C-BLOCK record.
        (
            "nested",
            &[
                0x22, 0x00, 0x04, 0x09, 0x01, 0x04, 0x00, 0xFB, 0xFF, 0x22, 0x00, 0x00, 0x00,
            ],
            "nested C-BLOCK",
        ),
        // A C-BLOCK holding an END record.
        (
            "inner_end",
            &[0x22, 0x00, 0x01, 0x06, 0x01, 0x01, 0x00, 0xFE, 0xFF, 0x02],
            "END inside a C-BLOCK",
        ),
        // 3 bytes inflated, 4 declared.
        (
            "uncomp_len",
            &[
                0x22, 0x00, 0x04, 0x08, 0x01, 0x03, 0x00, 0xFC, 0xFF, 0x14, 0x10, 0x14,
            ],
            "inflates to 3 bytes, not the declared 4",
        ),
        // 9 compressed bytes declared, the DEFLATE stream ends after 8.
        (
            "comp_len",
            &[
                0x22, 0x00, 0x03, 0x09, 0x01, 0x03, 0x00, 0xFC, 0xFF, 0x14, 0x10, 0x14, 0x00,
            ],
            "DEFLATE data is 8 bytes, not the declared 9",
        ),
        // 7 declared: the stream is cut inside its stored block.
        (
            "comp_short",
            &[
                0x22, 0x00, 0x03, 0x07, 0x01, 0x03, 0x00, 0xFC, 0xFF, 0x14, 0x10, 0x14,
            ],
            "C-BLOCK",
        ),
    ];
    for (tag, block, msg) in cases {
        let mut body = cell("TOP");
        body.extend([0x14, 0x7B, 0x01, 0x00, 0x04, 0x02, 0x00, 0x00]);
        body.extend(block);
        let err = load_err(tag, &file(&body));
        assert!(err.contains(msg), "{tag}: {err}");
    }
}

#[test]
fn cyclic_placements_name_the_oasis_cycle() {
    let mut body = cell("A");
    body.extend([0x11, 0x80, 0x01, b'B']);
    body.extend(cell("B"));
    body.extend([0x11, 0x80, 0x01, b'A']);
    let err = load_err("cyclic", &file(&body));
    assert!(
        err.contains("cyclic OASIS cell reference: A -> B -> A"),
        "{err}"
    );

    let mut body = cell("TOP");
    body.extend([0x11, 0xC0, 0x07]);
    let err = load_err("undefined_ref", &file(&body));
    assert!(
        err.contains("no CELLNAME record has reference-number 7"),
        "{err}"
    );
}

// ---- alu_top: one design written as OASIS (test encoder) and as GDSII (gds21) ----

type Pair = (i16, i16);
const PR_BOUNDARY: Pair = (235, 4);
const DIFF: Pair = (65, 20);
const POLY: Pair = (66, 20);
const MET1: Pair = (68, 20);
const MET1_LABEL: Pair = (68, 5);
const VIA: Pair = (68, 44);
const MET2: Pair = (69, 20);

/// One element of the design, in nm.
enum El {
    /// `[x0, y0, x1, y1]`, `n` copies `step` apart.
    Rect(Pair, [i64; 4], u32, (i64, i64)),
    Poly(Pair, Vec<(i64, i64)>),
    /// Half-width, half-width end extensions (else flush), centerline.
    Path(Pair, i64, bool, Vec<(i64, i64)>),
    Text(Pair, &'static str, (i64, i64)),
    Place(Place),
}

/// `(cols, rows, col_step, row_step)`.
type Grid = (u32, u32, (i64, i64), (i64, i64));

struct Place {
    cell: &'static str,
    at: (i64, i64),
    quarter_turns: u8,
    flip: bool,
    mag: f64,
    grid: Option<Grid>,
}

struct DesignCell {
    name: &'static str,
    els: Vec<El>,
    /// Elements written inside one C-BLOCK.
    cblock: Range<usize>,
}

fn r(layer: Pair, b: [i64; 4]) -> El {
    El::Rect(layer, b, 1, (0, 0))
}

fn wire(layer: Pair, pts: &[(i64, i64)]) -> El {
    El::Path(layer, 70, false, pts.to_vec())
}

fn place(cell: &'static str, at: (i64, i64)) -> Place {
    Place {
        cell,
        at,
        quarter_turns: 0,
        flip: false,
        mag: 1.0,
        grid: None,
    }
}

/// `alu_top`, aligned with `alu_icc2.def` and the `mini_pdk.map` stream numbers:
/// an 80 x 50 um `prBoundary`, the three blocks at the DEF's placements, the six
/// standard-cell rows as one 30 x 6 array, a mirrored-and-rotated and a magnified
/// cell, and met1 / met2 wiring (part of it in a C-BLOCK) inside the die.
fn alu_top_design() -> Vec<DesignCell> {
    let block = |name: &'static str, w: i64, h: i64| DesignCell {
        name,
        els: vec![
            r(DIFF, [1000, 1000, w - 1000, 3000]),
            r(POLY, [2000, 500, 2500, h - 500]),
            r(MET1, [500, h - 1500, w - 500, h - 1000]),
            El::Text(MET1_LABEL, name, (w / 2, h / 2)),
        ],
        cblock: 0..0,
    };
    let inv = DesignCell {
        name: "inv_cell",
        els: vec![
            r(DIFF, [150, 300, 1230, 1000]),
            r(DIFF, [150, 1700, 1230, 2420]),
            El::Poly(
                POLY,
                vec![
                    (200, 150),
                    (800, 150),
                    (800, 2570),
                    (650, 2570),
                    (650, 350),
                    (200, 350),
                ],
            ),
            r(MET1, [0, -240, 1380, 240]),
            r(MET1, [0, 2480, 1380, 2960]),
            r(MET1, [1000, 400, 1170, 2300]),
            r(VIA, [1010, 1285, 1160, 1435]),
            El::Text(MET1_LABEL, "Y", (1085, 1360)),
        ],
        cblock: 0..0,
    };
    let top = DesignCell {
        name: "alu_top",
        els: vec![
            r(PR_BOUNDARY, [0, 0, 80000, 50000]),
            El::Place(place("decoder", (6000, 18000))),
            El::Place(place("regfile", (28000, 16000))),
            El::Place(place("alu_core", (56000, 17000))),
            // ROW_0 .. ROW_5 of the DEF: 30 cells 2.3 um apart, rows 2.72 um apart.
            El::Place(Place {
                grid: Some((30, 6, (2300, 0), (0, 2720))),
                ..place("inv_cell", (2000, 32000))
            }),
            El::Place(Place {
                quarter_turns: 1,
                flip: true,
                ..place("inv_cell", (76000, 30000))
            }),
            El::Place(Place {
                mag: 2.0,
                ..place("inv_cell", (4000, 4000))
            }),
            // clk: met1 from the left edge, a via, met2 up into u_rf; then instr.
            wire(MET1, &[(0, 10000), (28000, 10000)]),
            r(VIA, [27925, 9925, 28075, 10075]),
            wire(MET2, &[(28000, 10000), (28000, 17500)]),
            wire(MET1, &[(0, 22000), (6000, 22000)]),
            // In the C-BLOCK: u_dec -> u_rf and u_rf -> u_alu buses, a met2
            // shape and a met2 strap with four vias.
            wire(MET1, &[(18000, 21500), (28000, 21500)]),
            wire(MET1, &[(18000, 23500), (28000, 23500)]),
            wire(MET1, &[(18000, 25000), (28000, 25000)]),
            wire(MET1, &[(18000, 18500), (28000, 18500)]),
            wire(MET1, &[(44000, 20000), (56000, 20000)]),
            wire(MET1, &[(44000, 24000), (56000, 24000)]),
            El::Poly(
                MET2,
                vec![
                    (60000, 4000),
                    (76000, 4000),
                    (76000, 8000),
                    (68000, 8000),
                    (68000, 6000),
                    (60000, 6000),
                ],
            ),
            wire(MET2, &[(36000, 28000), (36000, 36000)]),
            El::Rect(VIA, [35925, 28925, 36075, 29075], 4, (0, 2000)),
            // After it: alu_result[0] and zero_flag out to the right edge.
            r(VIA, [71925, 21925, 72075, 22075]),
            El::Path(MET1, 70, true, vec![(70000, 22000), (72000, 22000)]),
            wire(MET2, &[(72000, 22000), (72000, 36000)]),
            wire(MET1, &[(72000, 22000), (80000, 22000)]),
            wire(MET1, &[(70000, 25500), (80000, 25500)]),
            El::Text(MET1_LABEL, "clk", (500, 10000)),
            El::Text(MET1_LABEL, "instr", (500, 22000)),
            El::Text(MET1_LABEL, "alu_result[0]", (79500, 22000)),
            El::Text(MET1_LABEL, "zero_flag", (79500, 25500)),
        ],
        cblock: 11..20,
    };
    vec![
        block("decoder", 12000, 8000),
        block("regfile", 16000, 12000),
        block("alu_core", 14000, 10000),
        inv,
        top,
    ]
}

/// A small OASIS writer: layer / datatype, path half-width and placed cell are left
/// to the modal variables when they repeat.
#[derive(Default)]
struct Enc {
    out: Vec<u8>,
    layer: Option<Pair>,
    halfwidth: Option<i64>,
    cell: Option<usize>,
}

impl Enc {
    fn u(&mut self, mut v: u64) -> &mut Self {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.out.push(b);
                return self;
            }
            self.out.push(b | 0x80);
        }
    }

    fn s(&mut self, v: i64) -> &mut Self {
        self.u((v.unsigned_abs() << 1) | u64::from(v < 0))
    }

    fn b(&mut self, bytes: &[u8]) -> &mut Self {
        self.out.extend_from_slice(bytes);
        self
    }

    fn str(&mut self, s: &str) -> &mut Self {
        self.u(s.len() as u64).b(s.as_bytes())
    }

    /// Free-form g-delta.
    fn g(&mut self, (x, y): (i64, i64)) -> &mut Self {
        self.u((x.unsigned_abs() << 2) | (u64::from(x < 0) << 1) | 1)
            .s(y)
    }

    /// A type 4 (g-delta) point-list from `pts[0]`.
    fn points(&mut self, pts: &[(i64, i64)]) -> &mut Self {
        self.u(4).u(pts.len() as u64 - 1);
        for w in pts.windows(2) {
            self.g((w[1].0 - w[0].0, w[1].1 - w[0].1));
        }
        self
    }

    /// Record `id` with `info`, adding the L / D bits and fields unless modal.
    fn shape_head(&mut self, id: u8, info: u8, layer: Pair) {
        let new = self.layer != Some(layer);
        self.b(&[id, info | if new { 0x03 } else { 0 }]);
        if new {
            self.u(layer.0 as u64).u(layer.1 as u64);
            self.layer = Some(layer);
        }
    }

    fn element(&mut self, el: &El, cells: &HashMap<&str, usize>, texts: &mut Vec<&'static str>) {
        match *el {
            El::Rect(layer, [x0, y0, x1, y1], n, step) => {
                let (w, h) = (x1 - x0, y1 - y0);
                // W X Y, then S for a square, else H; R for a row.
                let info = 0x58 | if w == h { 0x80 } else { 0x20 } | if n > 1 { 0x04 } else { 0 };
                self.shape_head(20, info, layer);
                self.u(w as u64);
                if w != h {
                    self.u(h as u64);
                }
                self.s(x0).s(y0);
                if n > 1 {
                    self.u(9).u(u64::from(n) - 2).g(step);
                }
            }
            El::Poly(layer, ref pts) => {
                self.shape_head(21, 0x38, layer);
                self.points(pts).s(pts[0].0).s(pts[0].1);
            }
            El::Path(layer, hw, ext, ref pts) => {
                let new_hw = self.halfwidth != Some(hw);
                self.shape_head(22, 0xB8 | if new_hw { 0x40 } else { 0 }, layer);
                if new_hw {
                    self.u(hw as u64);
                    self.halfwidth = Some(hw);
                }
                // Both ends half-width (0b1010) or flush (0b0101).
                self.u(if ext { 0x0A } else { 0x05 });
                self.points(pts).s(pts[0].0).s(pts[0].1);
            }
            El::Text(layer, s, (x, y)) => {
                let id = texts.iter().position(|&t| t == s).unwrap_or_else(|| {
                    texts.push(s);
                    texts.len() - 1
                });
                self.b(&[19, 0x7B]).u(id as u64);
                self.u(layer.0 as u64).u(layer.1 as u64).s(x).s(y);
            }
            El::Place(ref p) => {
                let child = cells[p.cell];
                let new_cell = self.cell != Some(child);
                let mut info = 0x30 | u8::from(p.flip);
                if new_cell {
                    info |= 0xC0;
                }
                if p.grid.is_some() {
                    info |= 0x08;
                }
                if p.mag == 1.0 {
                    self.b(&[17, info | (p.quarter_turns << 1)]);
                } else {
                    let angle = if p.quarter_turns > 0 { 0x02 } else { 0 };
                    self.b(&[18, info | 0x04 | angle]);
                }
                if new_cell {
                    self.u(child as u64);
                    self.cell = Some(child);
                }
                if p.mag != 1.0 {
                    self.u(7).b(&p.mag.to_le_bytes());
                    if p.quarter_turns > 0 {
                        self.u(0).u(90 * u64::from(p.quarter_turns));
                    }
                }
                self.s(p.at.0).s(p.at.1);
                if let Some((cols, rows, col, row)) = p.grid {
                    let (cols, rows) = (u64::from(cols) - 2, u64::from(rows) - 2);
                    if col.1 == 0 && row.0 == 0 {
                        self.u(1).u(cols).u(rows).u(col.0 as u64).u(row.1 as u64);
                    } else {
                        self.u(8).u(cols).u(rows).g(col).g(row);
                    }
                }
            }
        }
    }
}

/// The bytes of `fixtures/synopsys/alu_top.oas`: unit 1000 (1 DBU = 1 nm), cells by
/// reference number with the CELLNAME and TEXTSTRING tables at the end, the table
/// offsets in END (offset-flag 1) and KLayout's `0x80 .. 0x00` END padding.
fn alu_top_oasis() -> Vec<u8> {
    let design = alu_top_design();
    let cells: HashMap<&str, usize> = design
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name, i))
        .collect();
    let mut e = Enc::default();
    e.b(MAGIC).b(&[1]).str("1.0").u(0).u(1000).u(1);
    let mut texts = Vec::new();
    for (i, c) in design.iter().enumerate() {
        e.b(&[13]).u(i as u64);
        // CELL resets the modal variables.
        (e.layer, e.halfwidth, e.cell) = (None, None, None);
        let mut outer = None;
        for (k, el) in c.els.iter().enumerate() {
            if k == c.cblock.start && !c.cblock.is_empty() {
                outer = Some(std::mem::take(&mut e.out));
            }
            e.element(el, &cells, &mut texts);
            if k + 1 == c.cblock.end && !c.cblock.is_empty() {
                let raw = std::mem::replace(&mut e.out, outer.take().unwrap());
                let mut z = DeflateEncoder::new(Vec::new(), Compression::best());
                z.write_all(&raw).unwrap();
                let comp = z.finish().unwrap();
                e.b(&[34])
                    .u(0)
                    .u(raw.len() as u64)
                    .u(comp.len() as u64)
                    .b(&comp);
            }
        }
    }
    for c in &design {
        e.b(&[3]).str(c.name);
    }
    for t in texts {
        e.b(&[5]).str(t);
    }
    // END: 6 (0, 0) table pairs, the padding length as 0x80 x 241 then 0x00,
    // validation scheme 0.
    let start = e.out.len();
    e.b(&[2]);
    for _ in 0..12 {
        e.u(0);
    }
    e.b(&[0x80; 241]).b(&[0x00, 0x00]);
    assert_eq!(e.out.len() - start, 256);
    e.out
}

fn gds_points(pts: &[(i64, i64)]) -> Vec<GdsPoint> {
    pts.iter()
        .map(|&(x, y)| GdsPoint::new(x as i32, y as i32))
        .collect()
}

fn gds_boundary((layer, datatype): Pair, pts: &[(i64, i64)]) -> GdsElement {
    let mut xy = gds_points(pts);
    xy.push(xy[0].clone());
    GdsElement::GdsBoundary(GdsBoundary {
        layer,
        datatype,
        xy,
        ..Default::default()
    })
}

/// `alu_top_design` as GDSII (DBU = 1 nm).
fn alu_top_gds() -> GdsLibrary {
    let mut lib = GdsLibrary::new("alu_top");
    for c in alu_top_design() {
        let mut elems = Vec::new();
        for el in c.els {
            match el {
                El::Rect(layer, [x0, y0, x1, y1], n, (dx, dy)) => {
                    for i in 0..i64::from(n) {
                        let (ox, oy) = (i * dx, i * dy);
                        elems.push(gds_boundary(
                            layer,
                            &[
                                (x0 + ox, y0 + oy),
                                (x1 + ox, y0 + oy),
                                (x1 + ox, y1 + oy),
                                (x0 + ox, y1 + oy),
                            ],
                        ));
                    }
                }
                El::Poly(layer, pts) => elems.push(gds_boundary(layer, &pts)),
                El::Path((layer, datatype), hw, ext, pts) => {
                    elems.push(GdsElement::GdsPath(GdsPath {
                        layer,
                        datatype,
                        xy: gds_points(&pts),
                        width: Some(2 * hw as i32),
                        path_type: Some(if ext { 2 } else { 0 }),
                        ..Default::default()
                    }))
                }
                El::Text((layer, texttype), s, (x, y)) => {
                    elems.push(GdsElement::GdsTextElem(GdsTextElem {
                        string: s.into(),
                        layer,
                        texttype,
                        xy: GdsPoint::new(x as i32, y as i32),
                        ..Default::default()
                    }))
                }
                El::Place(p) => {
                    let strans =
                        (p.quarter_turns > 0 || p.flip || p.mag != 1.0).then(|| GdsStrans {
                            reflected: p.flip,
                            angle: (p.quarter_turns > 0).then(|| 90.0 * f64::from(p.quarter_turns)),
                            mag: (p.mag != 1.0).then_some(p.mag),
                            ..Default::default()
                        });
                    let (x, y) = p.at;
                    elems.push(match p.grid {
                        None => GdsElement::GdsStructRef(GdsStructRef {
                            name: p.cell.into(),
                            xy: GdsPoint::new(x as i32, y as i32),
                            strans,
                            ..Default::default()
                        }),
                        Some((cols, rows, col, row)) => {
                            let (c, n) = (i64::from(cols), i64::from(rows));
                            GdsElement::GdsArrayRef(GdsArrayRef {
                                name: p.cell.into(),
                                xy: [
                                    GdsPoint::new(x as i32, y as i32),
                                    GdsPoint::new((x + c * col.0) as i32, (y + c * col.1) as i32),
                                    GdsPoint::new((x + n * row.0) as i32, (y + n * row.1) as i32),
                                ],
                                cols: cols as i16,
                                rows: rows as i16,
                                strans,
                                ..Default::default()
                            })
                        }
                    });
                }
            }
        }
        lib.structs.push(GdsStruct {
            name: c.name.into(),
            elems,
            ..Default::default()
        });
    }
    lib
}

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/synopsys/alu_top.oas")
}

fn mini_pdk_map() -> PdkStack {
    let map = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/synopsys/mini_pdk.map");
    PdkStack::from_layer_map_file(&map).unwrap()
}

fn assert_same_geom(a: &PhysGeom, b: &PhysGeom) {
    match (a, b) {
        (PhysGeom::Rect(x), PhysGeom::Rect(y)) => assert_close(*x, *y),
        (PhysGeom::Polygon(x), PhysGeom::Polygon(y)) => {
            assert_eq!(x.len(), y.len(), "{a:?} != {b:?}");
            for (p, q) in x.iter().zip(y.iter()) {
                assert_point(*p, *q);
            }
        }
        (PhysGeom::Label(x), PhysGeom::Label(y)) => {
            assert_eq!((&x.text, x.anchor), (&y.text, y.anchor));
            assert_point(x.pos, y.pos);
        }
        _ => panic!("{a:?} != {b:?}"),
    }
}

/// Same cells, shapes (by layer name), references and components, up to rounding.
fn assert_same_layout(a: &PhysicalLayout, b: &PhysicalLayout) {
    let names = |l: &PhysicalLayout| -> Vec<String> {
        l.layers.iter().map(|x| x.name.to_string()).collect()
    };
    assert_eq!(names(a), names(b));
    assert_eq!((&a.title, a.top_cell), (&b.title, b.top_cell));
    assert_close(a.bounds, b.bounds);
    assert_eq!(a.cells.len(), b.cells.len());
    for (ca, cb) in a.cells.iter().zip(&b.cells) {
        assert_eq!(ca.name, cb.name);
        assert_close(ca.local_bbox, cb.local_bbox);
        let (sa, sb) = (expanded(&owned(ca)), expanded(&owned(cb)));
        assert_eq!(sa.len(), sb.len(), "shapes of {}", ca.name);
        for ((la, ga), (lb, gb)) in sa.iter().zip(&sb) {
            assert_eq!(layer_name(a, *la), layer_name(b, *lb));
            assert_same_geom(ga, gb);
        }
        assert_eq!(ca.ref_count(), cb.ref_count(), "refs of {}", ca.name);
        for (ra, rb) in ca.decoded_refs(&a.cells).zip(cb.decoded_refs(&b.cells)) {
            assert_eq!(
                (
                    ra.cell_idx,
                    ra.angle_deg,
                    ra.reflect_x,
                    ra.cols(),
                    ra.rows()
                ),
                (
                    rb.cell_idx,
                    rb.angle_deg,
                    rb.reflect_x,
                    rb.cols(),
                    rb.rows()
                )
            );
            assert!((ra.mag - rb.mag).abs() < 1e-12);
            assert_point(ra.origin, rb.origin);
            assert_point(ra.col_step(), rb.col_step());
            assert_point(ra.row_step(), rb.row_step());
            assert_close(ra.parent_bbox, rb.parent_bbox);
        }
    }
    assert_eq!(a.component_count(), b.component_count());
    for (x, y) in a.iter_components().zip(b.iter_components()) {
        assert_eq!(
            (&x.inst_name, &x.macro_name, &x.orient),
            (&y.inst_name, &y.macro_name, &y.orient)
        );
        assert_close(x.bbox, y.bbox);
    }
}

#[test]
#[ignore = "writes fixtures/synopsys/alu_top.oas"]
fn regenerate_alu_top_oasis_fixture() {
    std::fs::write(fixture_path(), alu_top_oasis()).unwrap();
}

#[test]
fn gdsii_and_oasis_of_alu_top_load_the_same() {
    let stack = mini_pdk_map();
    let (gds_path, oas_path) = (temp("alu_top_gds"), temp("alu_top_oas"));
    alu_top_gds().save(&gds_path).unwrap();
    std::fs::write(&oas_path, alu_top_oasis()).unwrap();
    let gds = load_gds_with_stack(&gds_path, None, &stack);
    let oas = load_oasis_with_stack(&oas_path, None, &stack);
    std::fs::remove_file(&gds_path).unwrap();
    std::fs::remove_file(&oas_path).unwrap();
    assert_same_layout(&gds.unwrap(), &oas.unwrap());
}

#[test]
fn alu_top_fixture_matches_its_generator_and_the_def_floorplan() {
    let bytes = std::fs::read(fixture_path()).unwrap();
    assert!(
        bytes == alu_top_oasis(),
        "stale fixture: run cargo test --test phys_oasis -- --ignored regenerate_alu_top_oasis_fixture"
    );
    assert!(bytes.contains(&34), "the fixture holds a C-BLOCK");
    let stack = mini_pdk_map();
    let layout = load_oasis_with_stack(&fixture_path(), None, &stack).unwrap();
    assert_eq!(layout.title, "alu_top");
    let top = &layout.cells[layout.top_cell];
    let die = Aabb::new(0.0, 0.0, 80.0, 50.0);
    assert_close(top.local_bbox, die);

    // The prBoundary die rectangle, and every top-level shape inside it.
    let on = |name: &str| -> Vec<PhysGeom> {
        (expanded(&owned(top)).into_iter())
            .filter(|(l, _)| layer_name(&layout, *l) == name)
            .map(|(_, g)| g)
            .collect()
    };
    assert_eq!(on("prBoundary"), [PhysGeom::Rect(die)]);
    for s in top.shapes() {
        let b = s.bbox();
        assert!(
            b.min_x >= 0.0 && b.min_y >= 0.0 && b.max_x <= 80.0 && b.max_y <= 50.0,
            "{b:?} leaves the die"
        );
    }
    // met1 (68:20 wires, 68:5 labels): 11 wires, the clk wire 0.14 um wide at y 10.
    let met1 = on("met1");
    // Each wire is one horizontal segment, so a Rect.
    let wires: Vec<Aabb> = met1
        .iter()
        .filter(|g| matches!(g, PhysGeom::Rect(_)))
        .map(|g| g.bbox())
        .collect();
    assert_eq!(wires.len(), 11);
    assert_close(wires[0], Aabb::new(0.0, 9.93, 28.0, 10.07));
    let labels: Vec<&str> = met1
        .iter()
        .filter_map(|g| match g {
            PhysGeom::Label(l) => Some(l.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(labels, ["clk", "instr", "alu_result[0]", "zero_flag"]);
    assert_eq!(on("met2").len(), 4);
    assert_eq!(on("via").len(), 6);

    // Placements: the DEF's three blocks, the row array and two transformed cells.
    let placed: Vec<CellRef> = top.decoded_refs(&layout.cells).collect();
    let refs: Vec<(&str, Point)> = placed
        .iter()
        .map(|r| (layout.cells[r.cell_idx].name.as_str(), r.origin))
        .collect();
    for (i, (name, x, y)) in [
        ("decoder", 6.0, 18.0),
        ("regfile", 28.0, 16.0),
        ("alu_core", 56.0, 17.0),
        ("inv_cell", 2.0, 32.0),
        ("inv_cell", 76.0, 30.0),
        ("inv_cell", 4.0, 4.0),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(refs[i].0, name);
        assert_point(refs[i].1, Point::new(x, y));
    }
    let rows = &placed[3];
    assert_eq!((rows.cols(), rows.rows()), (30, 6));
    assert_point(rows.col_step(), Point::new(2.3, 0.0));
    assert_point(rows.row_step(), Point::new(0.0, 2.72));
    assert_close(rows.parent_bbox, Aabb::new(2.0, 31.76, 70.08, 48.56));
    let (turned, big) = (&placed[4], &placed[5]);
    assert_eq!(
        (turned.angle_deg, turned.reflect_x, turned.mag),
        (90.0, true, 1.0)
    );
    assert_close(turned.parent_bbox, Aabb::new(75.76, 30.0, 78.96, 31.38));
    assert_eq!((big.angle_deg, big.reflect_x, big.mag), (0.0, false, 2.0));
    assert_close(big.parent_bbox, Aabb::new(4.0, 3.52, 6.76, 9.92));
}

#[test]
fn indexed_loads_build_shape_indexes_and_unindexed_ones_do_not() {
    let stack = mini_pdk_map();
    let indexed = load_oasis_with_stack(&fixture_path(), None, &stack).unwrap();
    let flat = load_oasis_unindexed_with_stack(&fixture_path(), None, &stack).unwrap();
    assert!(
        indexed
            .cells
            .iter()
            .all(|c| c.shape_tree.size() == c.shape_count())
    );
    assert!(flat.cells.iter().all(|c| c.shape_tree.size() == 0));
    // The preset loaders and an explicit top cell.
    let leaf = load_oasis_unindexed(&fixture_path(), Some("inv_cell"), PdkPreset::Sky130).unwrap();
    assert_eq!(leaf.title, "inv_cell");
    assert_eq!(leaf.cells.len(), 1);
}
