//! Criterion benchmarks: Verilog/Yosys parsing, Sugiyama schematic layout,
//! the built-in mini P&R and viewport queries/rendering of 104,000-polygon GDSII.
//!
//! Run with `cargo bench --bench sililand_bench` (add `-- --quick` for a short pass).

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use criterion::{Criterion, criterion_group, criterion_main};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::export::svg::{SvgTheme, export_svg, write_svg};
use sililand::ir::{
    Design, GateKind, Instance, InstanceId, Module, ModuleId, ModuleKind, Net, NetId, NetKind,
    Port, PortConn, PortDir, PortId,
};
use sililand::phys::{PdkPreset, PhysicalLayout, chip_to_world, load_def, load_gds, load_lef};
use sililand::pnr::{self, PnrConfig};
use sililand::render::{FrameContext, HalfBlockSurface, RenderSurface, rasterize_scene};
use sililand::scene::{Camera, Point};
use sililand::schematic;
use sililand::verilog::{ParseOptions, parse_verilog};
use sililand::yosys::parse_yosys_json;
use smol_str::SmolStr;

#[path = "../tests/common/gds_gen.rs"]
mod gds_gen;

/// Counts the bytes written to it. Unlike `io::sink()`, which skips
/// formatting altogether, it receives every byte.
struct ByteCount(u64);

impl Write for ByteCount {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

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

fn synthetic_netlist(cells: usize, all_clocked: bool) -> (Design, ModuleId) {
    let mk_port = |id: u32, name: &str, dir: PortDir, net_id: Option<NetId>| Port {
        id: PortId(id),
        name: SmolStr::new(name),
        dir,
        range: None,
        net_id,
    };
    let dff_mod = Module {
        id: ModuleId(0),
        name: SmolStr::new_static("$_DFF_P_"),
        kind: ModuleKind::PrimitiveGate(GateKind::Dff),
        params: Vec::new(),
        ports: vec![
            mk_port(0, "C", PortDir::Input, None),
            mk_port(1, "D", PortDir::Input, None),
            mk_port(2, "Q", PortDir::Output, None),
        ],
        instances: Vec::new(),
        nets: Vec::new(),
        assigns: Vec::new(),
        source_span: None,
    };
    let and_mod = Module {
        id: ModuleId(1),
        name: SmolStr::new_static("$_AND_"),
        kind: ModuleKind::PrimitiveGate(GateKind::And),
        params: Vec::new(),
        ports: vec![
            mk_port(0, "A", PortDir::Input, None),
            mk_port(1, "B", PortDir::Input, None),
            mk_port(2, "Y", PortDir::Output, None),
        ],
        instances: Vec::new(),
        nets: Vec::new(),
        assigns: Vec::new(),
        source_span: None,
    };
    let mut nets = vec![
        Net {
            id: NetId(0),
            name: SmolStr::new_static("clk"),
            range: None,
            is_port: true,
            kind: NetKind::Wire,
        },
        Net {
            id: NetId(1),
            name: SmolStr::new_static("in0"),
            range: None,
            is_port: true,
            kind: NetKind::Wire,
        },
        Net {
            id: NetId(2),
            name: SmolStr::new_static("in1"),
            range: None,
            is_port: true,
            kind: NetKind::Wire,
        },
    ];
    let mut instances = Vec::with_capacity(cells);
    let conn = |idx: usize, p: &str, nid: NetId| PortConn {
        port_name: Some(SmolStr::new(p)),
        port_index: idx,
        expr: SmolStr::new(format!("n{}", nid.0)),
        net_ids: vec![nid],
    };
    for i in 0..cells {
        let out_id = NetId((i + 3) as u32);
        nets.push(Net {
            id: out_id,
            name: SmolStr::new(format!("w{i}")),
            range: None,
            is_port: i + 1 == cells,
            kind: NetKind::Wire,
        });
        let a = if i == 0 {
            NetId(1)
        } else {
            NetId((i + 2) as u32)
        };
        let b = if i < 2 {
            NetId(2)
        } else {
            NetId((i + 1) as u32)
        };
        let is_dff = all_clocked || i % 7 == 0;
        let (mid, mname, conns) = if is_dff {
            (
                ModuleId(0),
                SmolStr::new_static("$_DFF_P_"),
                vec![
                    conn(0, "C", NetId(0)),
                    conn(1, "D", a),
                    conn(2, "Q", out_id),
                ],
            )
        } else {
            (
                ModuleId(1),
                SmolStr::new_static("$_AND_"),
                vec![conn(0, "A", a), conn(1, "B", b), conn(2, "Y", out_id)],
            )
        };
        instances.push(Instance {
            id: InstanceId(i as u32),
            name: SmolStr::new(format!("u{i}")),
            module_name: mname,
            module_id: mid,
            connections: conns,
            source_span: None,
        });
    }
    let top_id = ModuleId(2);
    let top = Module {
        id: top_id,
        name: SmolStr::new_static("synth_top"),
        kind: ModuleKind::UserModule,
        params: Vec::new(),
        ports: vec![
            mk_port(0, "clk", PortDir::Input, Some(NetId(0))),
            mk_port(1, "in0", PortDir::Input, Some(NetId(1))),
            mk_port(2, "in1", PortDir::Input, Some(NetId(2))),
            mk_port(
                3,
                &format!("w{}", cells - 1),
                PortDir::Output,
                Some(NetId((cells + 2) as u32)),
            ),
        ],
        instances,
        nets,
        assigns: Vec::new(),
        source_span: None,
    };
    (
        Design {
            top_modules: vec![top_id],
            modules: vec![dff_mod, and_mod, top],
            diagnostics: Vec::new(),
            cell_lib: None,
            pin_hints: None,
        },
        top_id,
    )
}

fn write_flat_verilog(path: &Path, instances: usize) {
    let mut s = String::with_capacity(instances * 48 + 256);
    s.push_str("module flat_top(input clk, input a, output y);\n");
    for i in 0..instances {
        let _ = writeln!(s, "  wire w{i};");
    }
    for i in 0..instances {
        let src = if i == 0 {
            "a".to_string()
        } else {
            format!("w{}", i - 1)
        };
        let _ = writeln!(s, "  dff u{i} (.C(clk), .D({src}), .Q(w{i}));");
    }
    let _ = writeln!(s, "  assign y = w{};\nendmodule", instances - 1);
    std::fs::write(path, s).unwrap();
}

fn parsing(c: &mut Criterion) {
    let flat_v =
        std::env::temp_dir().join(format!("sililand_bench_flat2k_{}.v", std::process::id()));
    write_flat_verilog(&flat_v, 2_000);
    let mut g = c.benchmark_group("parse_verilog");
    g.bench_function("rv32i_mini", |b| {
        b.iter(|| verilog("verilog/04_rv32i_mini"))
    });
    g.bench_function("alu_gates_yosys", |b| {
        b.iter(|| yosys("yosys/01_alu_gates.json"))
    });
    g.bench_function("flat_2k_netlist", |b| {
        b.iter(|| {
            parse_verilog(&ParseOptions {
                paths: vec![flat_v.clone()],
                ..Default::default()
            })
            .unwrap()
        })
    });
    g.finish();
    let _ = std::fs::remove_file(&flat_v);
}

fn schematic_layout(c: &mut Criterion) {
    let rv = verilog("verilog/04_rv32i_mini");
    let cpu_core = rv.find_module("cpu_core").unwrap();
    let alu = yosys("yosys/01_alu_gates.json");
    let alu_top = alu.primary_top().unwrap();
    let (fanout_design, fanout_top) = synthetic_netlist(2_000, true);
    let mut g = c.benchmark_group("schematic_layout");
    g.bench_function("rv32i_cpu_core", |b| {
        b.iter(|| schematic::layout_module(&rv, cpu_core))
    });
    g.bench_function("alu_gates", |b| {
        b.iter(|| schematic::layout_module(&alu, alu_top))
    });
    g.bench_function("fanout_2k", |b| {
        b.iter(|| schematic::layout_module(&fanout_design, fanout_top))
    });
    g.finish();
}

fn pnr_pipeline(c: &mut Criterion) {
    let design = verilog("verilog/02_alu_hier.v");
    let alu_top = design.find_module("alu_top").unwrap();
    let (synth_design, synth_top) = synthetic_netlist(200, false);
    let mut g = c.benchmark_group("pnr_pipeline");
    g.bench_function("alu_top", |b| {
        b.iter(|| pnr::run_pnr(&design, alu_top, PnrConfig::default()))
    });
    g.bench_function("synth_200_cells", |b| {
        b.iter(|| pnr::run_pnr(&synth_design, synth_top, PnrConfig::default()))
    });
    g.finish();

    let cfg = PnrConfig::default();
    let (synth_nl, synth_fp) = pnr::prepare(&synth_design, synth_top, cfg);
    let (synth_placed, next_step) =
        pnr::place::run_placement(&synth_nl, &synth_fp, cfg.seed, &mut |_| {});
    let mut split = c.benchmark_group("pnr_synth_200_place_vs_route");
    split.bench_function("place", |b| {
        b.iter(|| pnr::place::run_placement(&synth_nl, &synth_fp, cfg.seed, &mut |_| {}))
    });
    split.bench_function("route", |b| {
        b.iter(|| {
            pnr::route::run_routing(&synth_nl, &synth_fp, &synth_placed, next_step, &mut |_| {})
        })
    });
    split.finish();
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
    let full_view = full.viewport_aabb(w, h);
    let full_scene = query(&flat, &full);
    let mut sorted_scene = full_scene.clone();
    let sorted_lookup = sorted_scene.layer_lookup();
    sorted_scene
        .items
        .sort_by_key(|item| sorted_lookup.z_order(item.layer));
    let mut unsorted_scene = sorted_scene.clone();
    let half = unsorted_scene.items.len() / 2;
    let mut interleaved = Vec::with_capacity(unsorted_scene.items.len());
    for i in 0..half {
        interleaved.push(unsorted_scene.items[half + i].clone());
        interleaved.push(unsorted_scene.items[i].clone());
    }
    if unsorted_scene.items.len() % 2 == 1 {
        interleaved.push(unsorted_scene.items[unsorted_scene.items.len() - 1].clone());
    }
    unsorted_scene.items = interleaved;
    let unsorted_lookup = unsorted_scene.layer_lookup();
    assert!(
        unsorted_scene
            .items
            .windows(2)
            .any(|w| unsorted_lookup.z_order(w[0].layer) > unsorted_lookup.z_order(w[1].layer)),
        "visible_items_into_unsorted must contain z-order inversions"
    );

    let flat_path = std::env::temp_dir().join(format!(
        "sililand_bench_flat_load_{}.gds",
        std::process::id()
    ));
    gds_gen::write_flat_gds(&flat_path);
    let area_hd = Rect::new(0, 0, 200, 56);
    let mut full_hd = Camera::default();
    full_hd.fit_to(
        flat.bounds,
        f64::from(area_hd.width),
        f64::from(area_hd.height),
    );
    let full_scene_hd = flat.query_viewport(
        full_hd.viewport_aabb(f64::from(area_hd.width), f64::from(area_hd.height)),
        full_hd.zoom,
        None,
        None,
    );

    let mut g = c.benchmark_group("phys_100k");
    g.bench_function("load_flat_gds", |b| {
        b.iter(|| load_gds(&flat_path, None, PdkPreset::Sky130).unwrap())
    });
    g.bench_function("array_query_full", |b| b.iter(|| query(&array, &full)));
    g.bench_function("array_query_zoomed", |b| b.iter(|| query(&array, &zoomed)));
    g.bench_function("flat_query_full", |b| b.iter(|| query(&flat, &full)));
    g.bench_function("flat_query_full_into", |b| {
        let mut scene = flat.query_viewport(full_view, full.zoom, None, None);
        b.iter(|| flat.query_viewport_into(full_view, full.zoom, None, None, &mut scene))
    });
    g.bench_function("visible_items_into_sorted", |b| {
        let mut visible = Vec::new();
        b.iter(|| sorted_scene.visible_items_into(full_view, &mut visible))
    });
    g.bench_function("visible_items_into_unsorted", |b| {
        let mut visible = Vec::new();
        b.iter(|| unsorted_scene.visible_items_into(full_view, &mut visible))
    });
    g.bench_function("flat_query_zoomed", |b| b.iter(|| query(&flat, &zoomed)));
    g.bench_function("flat_overview", |b| b.iter(|| flat.overview_scene()));
    g.bench_function("flat_halfblock_120x40", |b| {
        let mut buf = Buffer::empty(area);
        let mut surface = HalfBlockSurface::default();
        b.iter(|| {
            surface.render(
                &full_scene,
                &full,
                None,
                area,
                &mut buf,
                FrameContext::default(),
            )
        })
    });
    // 120 x 40 cells at 4 x 8 px per cell = 480 x 320 px.
    g.bench_function("flat_raster_480x320", |b| {
        b.iter(|| rasterize_scene(&full_scene, &full, None, area, (4, 8)))
    });
    // 200 x 56 cells at 9 x 18 px per cell = 1800 x 1008 px.
    g.bench_function("flat_raster_1800x1008", |b| {
        b.iter(|| rasterize_scene(&full_scene_hd, &full_hd, None, area_hd, (9, 18)))
    });
    g.finish();
    let _ = std::fs::remove_file(&flat_path);

    let export_scene = flat.export_scene(None).unwrap();
    let svg_path = std::env::temp_dir().join(format!("sililand_bench_{}.svg", std::process::id()));
    let write_file = |theme| {
        let mut out = BufWriter::new(File::create(&svg_path).unwrap());
        write_svg(&export_scene, theme, &mut out).unwrap();
        out.flush().unwrap();
    };
    let count = |theme| {
        let mut bytes = ByteCount(0);
        write_svg(&export_scene, theme, &mut bytes).unwrap();
        bytes.0
    };
    // The file and the counter get the bytes `export_svg` returns.
    write_file(SvgTheme::Dark);
    let bytes = export_svg(&export_scene, SvgTheme::Dark).len() as u64;
    assert_eq!(std::fs::metadata(&svg_path).unwrap().len(), bytes);
    assert_eq!(count(SvgTheme::Dark), bytes);
    let mut svg_g = c.benchmark_group("svg_export_100k");
    svg_g.bench_function("dark", |b| {
        b.iter(|| export_svg(&export_scene, SvgTheme::Dark))
    });
    svg_g.bench_function("dark_write_count", |b| b.iter(|| count(SvgTheme::Dark)));
    svg_g.bench_function("dark_write_file", |b| b.iter(|| write_file(SvgTheme::Dark)));
    svg_g.bench_function("plotter_write_count", |b| {
        b.iter(|| count(SvgTheme::Plotter))
    });
    svg_g.finish();
    let _ = std::fs::remove_file(&svg_path);
}

fn def_lef_load(c: &mut Criterion) {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    let def_path =
        std::env::temp_dir().join(format!("sililand_bench_def_{}.def", std::process::id()));
    let macros = ["decoder", "regfile", "alu_core"];
    let count = 3_000usize;
    let mut def = String::with_capacity(count * 48 + 256);
    def.push_str("VERSION 5.8 ;\nDIVIDERCHAR \"/\" ;\nBUSBITCHARS \"[]\" ;\nDESIGN bench_top ;\n");
    def.push_str("UNITS DISTANCE MICRONS 1000 ;\nDIEAREA ( 0 0 ) ( 2000000 2000000 ) ;\n");
    let _ = writeln!(def, "COMPONENTS {count} ;");
    for i in 0..count {
        let m = macros[i % macros.len()];
        let x = (i % 60) * 30_000;
        let y = (i / 60) * 30_000;
        let _ = writeln!(def, "  - u{i} {m} + PLACED ( {x} {y} ) N ;");
    }
    def.push_str("END COMPONENTS\nEND DESIGN\n");
    std::fs::write(&def_path, def).unwrap();
    let mut g = c.benchmark_group("def_lef_load");
    g.bench_function("repeated_3k_macros", |b| {
        b.iter(|| load_def(&def_path, Some(&lef), PdkPreset::Sky130).unwrap())
    });
    g.finish();
    let _ = std::fs::remove_file(&def_path);
}

criterion_group!(
    benches,
    parsing,
    schematic_layout,
    pnr_pipeline,
    phys_100k,
    def_lef_load
);
criterion_main!(benches);
