//! Criterion benchmarks: Verilog/Yosys parsing, Sugiyama schematic layout,
//! the built-in mini P&R and viewport queries/rendering of 104,000-polygon GDSII.
//!
//! Run with `cargo bench --bench sililand_bench` (add `-- --quick` for a short pass).

use std::path::{Path, PathBuf};

use criterion::{Criterion, criterion_group, criterion_main};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::ir::Design;
use sililand::phys::{PdkPreset, PhysicalLayout, chip_to_world, load_gds};
use sililand::pnr::{self, PnrConfig};
use sililand::render::{HalfBlockSurface, RenderSurface, rasterize_scene};
use sililand::scene::{Camera, Point};
use sililand::schematic;
use sililand::verilog::{ParseOptions, parse_verilog};
use sililand::yosys::parse_yosys_json;

#[path = "../tests/common/gds_gen.rs"]
mod gds_gen;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn verilog(rel: &str) -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![fixture(rel)],
        ..Default::default()
    })
    .unwrap()
}

fn yosys(rel: &str) -> Design {
    parse_yosys_json(&fixture(rel), None).unwrap()
}

fn parsing(c: &mut Criterion) {
    let mut g = c.benchmark_group("parse_verilog");
    g.bench_function("rv32i_mini", |b| {
        b.iter(|| verilog("verilog/04_rv32i_mini"))
    });
    g.bench_function("alu_gates_yosys", |b| {
        b.iter(|| yosys("yosys/01_alu_gates.json"))
    });
    g.finish();
}

fn schematic_layout(c: &mut Criterion) {
    let rv = verilog("verilog/04_rv32i_mini");
    let cpu_core = rv.find_module("cpu_core").unwrap();
    let alu = yosys("yosys/01_alu_gates.json");
    let alu_top = alu.primary_top().unwrap();
    let mut g = c.benchmark_group("schematic_layout");
    g.bench_function("rv32i_cpu_core", |b| {
        b.iter(|| schematic::layout_module(&rv, cpu_core))
    });
    g.bench_function("alu_gates", |b| {
        b.iter(|| schematic::layout_module(&alu, alu_top))
    });
    g.finish();
}

fn pnr_pipeline(c: &mut Criterion) {
    let design = verilog("verilog/02_alu_hier.v");
    let alu_top = design.find_module("alu_top").unwrap();
    let mut g = c.benchmark_group("pnr_pipeline");
    g.bench_function("alu_top", |b| {
        b.iter(|| pnr::run_pnr(&design, alu_top, PnrConfig::default()))
    });
    g.finish();
}

/// Writes one generated file, loads it through the product loader and deletes it.
fn load_generated(name: &str, write_gds: fn(&Path)) -> PhysicalLayout {
    let path =
        std::env::temp_dir().join(format!("sililand_bench_{name}_{}.gds", std::process::id()));
    write_gds(&path);
    let chip = load_gds(&path, None, PdkPreset::Sky130).unwrap();
    std::fs::remove_file(&path).unwrap();
    chip
}

fn phys_100k(c: &mut Criterion) {
    let array = load_generated("array", gds_gen::write_array_gds);
    let flat = load_generated("flat", gds_gen::write_flat_gds);

    // 120 x 40 cells: the whole 2,200 um chip fitted, and ~2 cells/um around
    // the dense corner where four tiles meet (as in tests/phys_hier_perf.rs).
    let area = Rect::new(0, 0, 120, 40);
    let (w, h) = (f64::from(area.width), f64::from(area.height));
    let mut full = Camera::default();
    full.fit_to(flat.bounds, w, h);
    let spot = chip_to_world(Point::new(1105.0, 1105.0));
    let zoomed = Camera {
        offset_x: spot.x - w * 0.25,
        offset_y: spot.y - h * 0.25,
        zoom: 2.0,
    };
    let query = |chip: &PhysicalLayout, cam: &Camera| {
        chip.query_viewport(cam.viewport_aabb(w, h), cam.zoom, None, None)
    };
    let full_scene = query(&flat, &full);

    let mut g = c.benchmark_group("phys_100k");
    g.bench_function("array_query_full", |b| b.iter(|| query(&array, &full)));
    g.bench_function("array_query_zoomed", |b| b.iter(|| query(&array, &zoomed)));
    g.bench_function("flat_query_full", |b| b.iter(|| query(&flat, &full)));
    g.bench_function("flat_query_zoomed", |b| b.iter(|| query(&flat, &zoomed)));
    g.bench_function("flat_overview", |b| b.iter(|| flat.overview_scene()));
    g.bench_function("flat_halfblock_120x40", |b| {
        let mut buf = Buffer::empty(area);
        b.iter(|| HalfBlockSurface.render(&full_scene, &full, None, area, &mut buf))
    });
    // 120 x 40 cells at 4 x 8 px per cell = 480 x 320 px.
    g.bench_function("flat_raster_480x320", |b| {
        b.iter(|| rasterize_scene(&full_scene, &full, None, area, (4, 8)))
    });
    g.finish();
}

criterion_group!(benches, parsing, schematic_layout, pnr_pipeline, phys_100k);
criterion_main!(benches);
