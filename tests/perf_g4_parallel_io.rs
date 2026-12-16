//! Phase G4B1: several Verilog or Liberty files and a large Sixel frame come
//! out the same whatever `worker_budget` this machine allows. The serial
//! against parallel runs at forced thread counts are the owning modules'
//! unit tests.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui_image::picker::Picker;
use sililand::io::install_read_counter;
use sililand::ir::{GateKind, ModuleId};
use sililand::liberty::{load_liberty, load_liberty_with_seq};
use sililand::render::{FrameContext, RenderSurface, SurfaceKind, TerminalCaps, create_surface};
use sililand::scene::{Camera, LayerId, Point, Primitive, Rgba, Scene, SceneItem};
use sililand::verilog::{ParseOptions, parse_verilog, parse_verilog_strs};

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_g4b1_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// `text` written to `dir/name`, compressed when the name ends in `.gz`.
fn put(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    let mut bytes = text.as_bytes().to_vec();
    if name.ends_with(".gz") {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(text.as_bytes()).unwrap();
        bytes = enc.finish().unwrap();
    }
    fs::write(&path, bytes).unwrap();
    path
}

/// `f`'s result and the bytes it read from disk.
fn counted<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let counter = Arc::new(AtomicU64::new(0));
    let _counted = install_read_counter(counter.clone());
    let out = f();
    (out, counter.load(Ordering::Relaxed))
}

fn size(path: &PathBuf) -> u64 {
    fs::metadata(path).unwrap().len()
}

#[test]
fn several_verilog_files_parse_as_their_text_in_memory_does() {
    let dir = tmp("verilog");
    let sources = [
        // Only the directives the fast path takes.
        (
            "a.v",
            "`timescale 1ns / 1ps\n`default_nettype wire\n`celldefine\n\
             module inv(input a, output y); not g(y, a); endmodule\n`endcelldefine\n`resetall\n",
        ),
        // A macro the fast path leaves to sv-parser, for the next file.
        (
            "b.sv.gz",
            "`define W 3\nmodule wide(input [`W:0] x); endmodule\n",
        ),
        (
            "c.sv",
            "module uses(input [`W:0] y, output z); inv u(.a(y[0]), .y(z)); endmodule\n",
        ),
        (
            "d.v",
            "module top(input [3:0] a, output y); wire n;\n\
             uses u0(.y(a), .z(n)); inv u1(.a(n), .y(y)); wide w(.x(a)); endmodule\n",
        ),
        (
            "e.v",
            "module spare(input a, output y); inv u(.a(a), .y(y)); endmodule\n",
        ),
    ];
    let paths: Vec<_> = sources
        .iter()
        .map(|(name, text)| put(&dir, name, text))
        .collect();
    let names: Vec<_> = paths
        .iter()
        .map(|p| p.to_str().unwrap().to_owned())
        .collect();
    let texts: Vec<_> = names
        .iter()
        .zip(&sources)
        .map(|(n, (_, t))| (n.as_str(), *t))
        .collect();

    let opts = ParseOptions {
        paths: paths.clone(),
        ..ParseOptions::default()
    };
    let (design, read) = counted(|| parse_verilog(&opts).unwrap());
    assert_eq!(design, parse_verilog_strs(&texts, None).unwrap());
    let top = design.module(design.find_module("top").unwrap());
    let linked: Vec<_> = top.instances.iter().map(|i| i.module_id).collect();
    assert_eq!(linked, [ModuleId(2), ModuleId(0), ModuleId(1)]);
    // The fast path reads every file once; the compressed one is read again
    // for sv-parser, and the plain one sv-parser takes again for its spans.
    let again = size(&paths[1]) + size(&paths[2]);
    assert_eq!(read, paths.iter().map(size).sum::<u64>() + again);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn several_liberty_files_merge_in_order_and_fail_on_the_earliest() {
    let dir = tmp("liberty");
    let inv = |name: &str| {
        format!(
            "cell ({name}) {{ pin (A) {{ direction : input; }}\n\
             pin (Y) {{ direction : output; function : \"!A\"; }} }}\n"
        )
    };
    let dff = "cell (DFF) { ff (IQ, IQN) { next_state : \"D\"; clocked_on : \"CK\"; }\n\
               pin (CK) { direction : input; } pin (D) { direction : input; }\n\
               pin (Q) { direction : output; function : \"IQ\"; } }\n";
    let a = put(
        &dir,
        "a.lib",
        &format!("library (a) {{\n{dff}{}}}\n", inv("INV")),
    );
    let c = put(
        &dir,
        "c.lib.gz",
        &format!("library (c) {{\n{}}}\n", inv("BUF")),
    );
    // A combinational DFF after a's drops a's sequential one.
    let b = put(
        &dir,
        "b.lib",
        &format!("library (b) {{\n{}}}\n", inv("DFF")),
    );
    let bad = put(
        &dir,
        "bad.lib",
        "library (bad) {\n  cell (X) {\n    pin (A) { : }\n",
    );
    let missing = dir.join("missing.lib");

    let paths = [a.clone(), c.clone(), b.clone()];
    let ((lib, seq), read) = counted(|| load_liberty_with_seq(&paths).unwrap());
    assert_eq!(read, paths.iter().map(size).sum::<u64>());
    assert_eq!(load_liberty(&paths).unwrap(), lib);
    let mut names: Vec<_> = lib.cells.keys().map(|n| n.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["BUF", "DFF", "INV"]);
    assert_eq!(lib.get("DFF").unwrap().gate_kind, GateKind::Not);
    assert!(seq.is_empty(), "{seq:?}");
    let (_, seq) = load_liberty_with_seq(&[b.clone(), a.clone()]).unwrap();
    assert!(seq.contains_key("DFF"));

    let err = |paths: &[PathBuf]| format!("{:#}", load_liberty(paths).unwrap_err());
    let first = err(&[a.clone(), bad.clone(), c.clone(), missing.clone()]);
    assert!(
        first.starts_with(&format!("{}:3:", bad.display())),
        "{first}"
    );
    let first = err(&[a, missing, bad, c]);
    assert!(
        first.starts_with("cannot read Liberty file") && first.contains("missing.lib"),
        "{first}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_large_sixel_frame_has_a_band_per_six_rows_and_encodes_alike_again() {
    // 70 × 25 cells of 10 × 20 px: 700 × 500 px in 84 bands.
    let mut scene = Scene::new(ModuleId(0), "g4b1");
    for i in 0..60u8 {
        let (x, y) = (f64::from(i % 10) * 7.0, f64::from(i / 10) * 4.0);
        let p = Point::new;
        scene.push(SceneItem {
            layer: LayerId::BLOCKS,
            design_ref: None,
            primitive: Primitive::Polygon {
                points: vec![p(x, y), p(x + 9.0, y + 1.0), p(x + 2.0, y + 6.0)],
                fill: Some(Rgba::rgb(i * 4, 250 - i * 3, i.wrapping_mul(37))),
                stroke: Rgba::rgb(230, 235, 245),
            },
        });
    }
    let caps = TerminalCaps {
        in_tmux: false,
        kitty: false,
        sixel: true,
        picker: Some(Picker::halfblocks()),
    };
    let area = Rect::new(0, 0, 70, 25);
    let frame = |surface: &mut dyn RenderSurface| {
        let mut buf = Buffer::empty(area);
        let ctx = FrameContext {
            scene_gen: 1,
            ..FrameContext::default()
        };
        surface.render(&scene, &Camera::default(), None, area, &mut buf, ctx);
        buf[(0, 0)].symbol().to_string()
    };
    let first = frame(create_surface(SurfaceKind::Sixel, &caps).unwrap().as_mut());
    let start = first
        .find("\x1bP9;1;0q\"1;1;700;500#0;2;")
        .expect("DCS header");
    let body = &first[start..first.rfind("\x1b\\").expect("ST")];
    assert_eq!(body.matches('-').count(), 500_usize.div_ceil(6));
    assert!(body.matches('#').count() > 60);
    let again = frame(create_surface(SurfaceKind::Sixel, &caps).unwrap().as_mut());
    assert!(
        again == first,
        "a fresh surface encodes the frame differently"
    );
}
