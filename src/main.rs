use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use sililand::export::svg::{SvgTheme, write_svg};
use sililand::ir::Design;
use sililand::phys::{
    CrossProbeMap, FlowConfig, FlowTool, PdkPreset, PdkStack, PhysicalLayout, load_def,
    load_def_unindexed, load_def_unindexed_with_stack, load_def_with_stack, load_gds,
    load_gds_unindexed, load_gds_unindexed_with_stack, load_gds_with_stack, load_lef,
};
use sililand::pnr::{self, PnrConfig};
use sililand::render::SurfaceArg;
use sililand::schematic;
use sililand::tui::{self, LoadConfig, parse_define};

#[derive(Debug, Parser)]
#[command(
    name = "sililand",
    version,
    about = "Terminal EDA schematic, P&R, and physical layout viewer",
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    #[command(flatten)]
    view: ViewArgs,
}

#[derive(Debug, Args)]
struct ViewArgs {
    #[command(flatten)]
    load: LoadConfig,

    /// Canvas drawing surface
    #[arg(long, value_enum, default_value_t = SurfaceArg::Auto)]
    surface: SurfaceArg,

    /// Reload the schematic when the input files change
    #[arg(long)]
    watch: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Open the interactive schematic viewer (the default without a subcommand)
    Schematic(ViewArgs),
    /// Place and route the top module and watch it live
    Pnr(PnrArgs),
    /// Open a GDSII or DEF/LEF layout, alone or beside its RTL in a Split view
    Layout(LayoutArgs),
    /// Run LibreLane or OpenROAD in the background and watch each stage's layout live
    Flow(FlowArgs),
    /// Export the schematic, the P&R layout or a GDSII/DEF layout to SVG
    Export {
        #[command(flatten)]
        load: LoadConfig,
        #[arg(short = 'o', long)]
        output: PathBuf,
        #[arg(long, value_enum, default_value_t = ThemeArg::Dark)]
        theme: ThemeArg,
        /// What to draw
        #[arg(long, value_enum, default_value_t = ModeArg::Schematic)]
        mode: ModeArg,
        /// P&R placement seed
        #[arg(long, default_value_t = 42)]
        seed: u64,
        /// LEF libraries for a DEF layout
        #[arg(long, value_name = "FILE", num_args = 1..)]
        lef: Vec<PathBuf>,
        /// PDK layer preset of a GDSII/DEF layout
        #[arg(long, value_enum, default_value_t = PdkArg::Sky130)]
        pdk: PdkArg,
        /// Custom TOML layer map for a GDSII/DEF layout (overrides --pdk colors/mappings)
        #[arg(long, value_name = "FILE")]
        layer_map: Option<PathBuf>,
        /// Layers of a GDSII/DEF layout to export (all by default)
        #[arg(long, value_name = "L1,L2,...", value_delimiter = ',')]
        layers: Vec<String>,
    },
}

#[derive(Debug, Args)]
struct LayoutArgs {
    /// GDSII (.gds, .gds2) or DEF layout
    #[arg(value_name = "FILE")]
    file: PathBuf,

    /// LEF libraries for a DEF layout
    #[arg(long, value_name = "FILE", num_args = 1..)]
    lef: Vec<PathBuf>,

    /// Verilog files or directories, or one Yosys JSON netlist, to cross-probe in a Split view
    #[arg(long, value_name = "PATH", num_args = 1..)]
    rtl: Vec<PathBuf>,

    /// Include search directories for --rtl
    #[arg(short = 'I', value_name = "DIR")]
    include_dirs: Vec<PathBuf>,

    /// Preprocessor macro definitions for --rtl (NAME or NAME=VALUE)
    #[arg(short = 'D', value_name = "DEFINE", value_parser = parse_define)]
    defines: Vec<(String, Option<String>)>,

    /// Synthesize --rtl with the installed `yosys`
    #[arg(long)]
    yosys: bool,

    /// Top cell of a GDSII layout
    #[arg(long, value_name = "CELL")]
    top: Option<String>,

    /// Top module of --rtl
    #[arg(long, value_name = "MOD")]
    rtl_top: Option<String>,

    /// PDK layer preset
    #[arg(long, value_enum, default_value_t = PdkArg::Sky130)]
    pdk: PdkArg,

    /// Custom TOML layer map (overrides --pdk colors/mappings)
    #[arg(long, value_name = "FILE")]
    layer_map: Option<PathBuf>,

    /// Canvas drawing surface; `auto` falls back to halfblock
    #[arg(long, value_enum, default_value_t = SurfaceArg::Auto)]
    surface: SurfaceArg,
}

#[derive(Debug, Args)]
struct FlowArgs {
    /// A LibreLane config (.json, .yaml, .yml), Verilog sources (.v, .sv), or one OpenROAD .tcl script
    #[arg(value_name = "INPUT", required = true)]
    inputs: Vec<PathBuf>,

    /// Tool to run; `auto` picks OpenROAD for a .tcl script and LibreLane otherwise
    #[arg(long, value_enum, default_value_t = ToolArg::Auto)]
    tool: ToolArg,

    /// New or empty directory for the run (OpenROAD scripts see it as $SILILAND_RUN_DIR)
    #[arg(long, value_name = "DIR")]
    run_dir: Option<PathBuf>,

    /// LEF libraries for the stage DEFs
    #[arg(long, value_name = "FILE", num_args = 1..)]
    lef: Vec<PathBuf>,

    /// Verilog files or directories, or one Yosys JSON netlist, to cross-probe in a Split view; Verilog inputs by default
    #[arg(long, value_name = "PATH", num_args = 1..)]
    rtl: Vec<PathBuf>,

    /// Include search directories for the Verilog
    #[arg(short = 'I', value_name = "DIR")]
    include_dirs: Vec<PathBuf>,

    /// Preprocessor macro definitions for the Verilog (NAME or NAME=VALUE)
    #[arg(short = 'D', value_name = "DEFINE", value_parser = parse_define)]
    defines: Vec<(String, Option<String>)>,

    /// Top module: LibreLane's DESIGN_NAME for Verilog inputs and the Split view's top
    #[arg(long, value_name = "MOD")]
    top: Option<String>,

    /// PDK layer preset; when given for LibreLane, also forwards `--pdk sky130A|ihp-sg13g2`
    #[arg(long, value_enum)]
    pdk: Option<PdkArg>,

    /// Custom TOML layer map for stage layouts (overrides --pdk display colors/mappings)
    #[arg(long, value_name = "FILE")]
    layer_map: Option<PathBuf>,

    /// Canvas drawing surface; `auto` falls back to halfblock
    #[arg(long, value_enum, default_value_t = SurfaceArg::Auto)]
    surface: SurfaceArg,

    /// Extra arguments forwarded to LibreLane after `--` (e.g. `-- --dockerized --pdk sky130B`)
    #[arg(last = true, value_name = "ARG")]
    extra_args: Vec<String>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ToolArg {
    Auto,
    Librelane,
    Openroad,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PdkArg {
    Sky130,
    Sg13g2,
    Generic,
}

impl PdkArg {
    fn preset(self) -> PdkPreset {
        match self {
            PdkArg::Sky130 => PdkPreset::Sky130,
            PdkArg::Sg13g2 => PdkPreset::Sg13g2,
            PdkArg::Generic => PdkPreset::Generic,
        }
    }

    fn librelane_name(self) -> Option<&'static str> {
        match self {
            PdkArg::Sky130 => Some("sky130A"),
            PdkArg::Sg13g2 => Some("ihp-sg13g2"),
            PdkArg::Generic => None,
        }
    }
}

#[derive(Debug, Args)]
struct PnrArgs {
    #[command(flatten)]
    load: LoadConfig,

    /// Canvas drawing surface; `auto` falls back to halfblock
    #[arg(long, value_enum, default_value_t = SurfaceArg::Auto)]
    surface: SurfaceArg,

    /// Play placement and routing from the first frame
    #[arg(long)]
    animate: bool,

    /// Placement seed
    #[arg(long, default_value_t = 42)]
    seed: u64,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ModeArg {
    Schematic,
    Pnr,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ThemeArg {
    Dark,
    Light,
    Plotter,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Export {
            load,
            output,
            theme,
            mode,
            seed,
            lef,
            pdk,
            layer_map,
            layers,
        }) => {
            let (scene, routed) = if let Some(file) = layout_file(&load) {
                // Export walks every shape, so it skips the viewport spatial indices.
                let phys = load_layout(
                    file,
                    &lef,
                    load.top.as_deref(),
                    pdk,
                    layer_map.as_deref(),
                    false,
                )?;
                let filter = (!layers.is_empty()).then_some(layers.as_slice());
                (phys.export_scene(filter)?, String::new())
            } else {
                let design = load_design(&load)?;
                let top = design.primary_top().expect("a parsed design has a module");
                match mode {
                    ModeArg::Schematic => (schematic::layout_module(&design, top), String::new()),
                    ModeArg::Pnr => {
                        let cfg = PnrConfig {
                            seed,
                            ..PnrConfig::default()
                        };
                        let (netlist, floorplan, done) = pnr::run_pnr(&design, top, cfg);
                        let r = done.routing.as_ref().expect("the final frame is routed");
                        let routed = format!(", routed {}/{} nets", r.routed_nets, r.total_nets);
                        (pnr::frame_to_scene(&netlist, &floorplan, &done), routed)
                    }
                }
            };
            let theme = match theme {
                ThemeArg::Dark => SvgTheme::Dark,
                ThemeArg::Light => SvgTheme::Light,
                ThemeArg::Plotter => SvgTheme::Plotter,
            };
            let writing = || format!("writing {}", output.display());
            let mut out = BufWriter::new(File::create(&output).with_context(writing)?);
            write_svg(&scene, theme, &mut out).with_context(writing)?;
            out.flush().with_context(writing)?;
            println!(
                "Exported {} to {} ({} items{routed})",
                scene.title,
                output.display(),
                scene.items.len()
            );
            Ok(())
        }
        Some(Command::Schematic(view)) => open(view),
        Some(Command::Layout(args)) => open_layout(args),
        Some(Command::Flow(args)) => open_flow(args),
        Some(Command::Pnr(args)) => {
            let design = load_design(&args.load)?;
            tui::run_pnr(design, args.surface, args.seed, args.animate)
        }
        None => open(cli.view),
    }
}

fn open(view: ViewArgs) -> Result<()> {
    if let Some(file) = layout_file(&view.load) {
        let phys = load_layout(
            file,
            &[],
            view.load.top.as_deref(),
            PdkArg::Sky130,
            None,
            true,
        )?;
        return tui::run_layout(phys, None, view.surface);
    }
    let design = load_design(&view.load)?;
    tui::run(design, &view.load, view.surface, view.watch)
}

fn open_layout(args: LayoutArgs) -> Result<()> {
    let phys = load_layout(
        &args.file,
        &args.lef,
        args.top.as_deref(),
        args.pdk,
        args.layer_map.as_deref(),
        true,
    )?;
    let rtl = if args.rtl.is_empty() {
        None
    } else {
        let design = load_design(&LoadConfig {
            paths: args.rtl,
            top: args.rtl_top,
            include_dirs: args.include_dirs,
            defines: args.defines,
            yosys: args.yosys,
        })?;
        let top = design.primary_top().expect("a parsed design has a module");
        let xprobe = CrossProbeMap::build(&design, top, &phys);
        Some((design, xprobe))
    };
    tui::run_layout(phys, rtl, args.surface)
}

/// Starts the flow on its inputs, beside the RTL named by `--rtl` or given
/// as the Verilog inputs.
fn open_flow(args: FlowArgs) -> Result<()> {
    let surface = args.surface;
    let (config, design) = flow_setup(args)?;
    tui::run_flow(config, design, surface)
}

/// The flow's config and the design shown beside it. Verilog inputs shown
/// without `--rtl` also give LibreLane its `DESIGN_NAME`, so they are parsed once.
fn flow_setup(args: FlowArgs) -> Result<(FlowConfig, Option<Design>)> {
    let tool = match args.tool {
        ToolArg::Auto => FlowTool::detect(&args.inputs)?,
        ToolArg::Librelane => FlowTool::LibreLane,
        ToolArg::Openroad => FlowTool::OpenRoad,
    };
    let verilog = |p: &PathBuf| {
        p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("v") || e.eq_ignore_ascii_case("sv"))
    };
    let rtl_is_input = args.rtl.is_empty() && args.inputs.iter().all(verilog);
    let rtl = if rtl_is_input {
        args.inputs.clone()
    } else {
        args.rtl
    };
    let design = (!rtl.is_empty())
        .then(|| {
            load_design(&LoadConfig {
                paths: rtl,
                top: args.top.clone(),
                include_dirs: args.include_dirs.clone(),
                defines: args.defines.clone(),
                yosys: false,
            })
        })
        .transpose()?;
    let top = args.top.or_else(|| {
        let d = design.as_ref().filter(|_| rtl_is_input)?;
        Some(d.module(d.primary_top()?).name.to_string())
    });
    let layer_stack = args
        .layer_map
        .as_deref()
        .map(PdkStack::from_toml_file)
        .transpose()?;
    let librelane_pdk = (tool == FlowTool::LibreLane)
        .then(|| {
            args.pdk
                .and_then(PdkArg::librelane_name)
                .map(str::to_string)
        })
        .flatten();
    let config = FlowConfig {
        tool,
        inputs: args.inputs,
        top,
        include_dirs: args.include_dirs,
        defines: args.defines,
        run_dir: args.run_dir,
        lef: args.lef,
        pdk: args.pdk.unwrap_or(PdkArg::Sky130).preset(),
        librelane_pdk,
        extra_args: args.extra_args,
        layer_stack,
        path_env: None,
    };
    Ok((config, design))
}

/// The single `.gds`, `.gds2` or `.def` input, opened as a physical layout.
fn layout_file(load: &LoadConfig) -> Option<&Path> {
    match load.paths.as_slice() {
        [path] if !load.yosys => path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| {
                ["gds", "gds2", "def"]
                    .iter()
                    .any(|x| e.eq_ignore_ascii_case(x))
            })
            .then_some(path.as_path()),
        _ => None,
    }
}

/// Reads a DEF layout with its LEF libraries, or a GDSII layout; `index`
/// builds the spatial indices that viewport queries need.
fn load_layout(
    file: &Path,
    lef: &[PathBuf],
    top: Option<&str>,
    pdk: PdkArg,
    layer_map: Option<&Path>,
    index: bool,
) -> Result<PhysicalLayout> {
    let stack = layer_map.map(PdkStack::from_toml_file).transpose()?;
    let pdk = pdk.preset();
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("def"))
    {
        let lib = if lef.is_empty() {
            None
        } else {
            Some(load_lef(lef)?)
        };
        match (stack.as_ref(), index) {
            (Some(s), true) => load_def_with_stack(file, lib.as_ref(), s),
            (Some(s), false) => load_def_unindexed_with_stack(file, lib.as_ref(), s),
            (None, true) => load_def(file, lib.as_ref(), pdk),
            (None, false) => load_def_unindexed(file, lib.as_ref(), pdk),
        }
    } else {
        match (stack.as_ref(), index) {
            (Some(s), true) => load_gds_with_stack(file, top, s),
            (Some(s), false) => load_gds_unindexed_with_stack(file, top, s),
            (None, true) => load_gds(file, top, pdk),
            (None, false) => load_gds_unindexed(file, top, pdk),
        }
    }
}

fn load_design(config: &LoadConfig) -> Result<Design> {
    let design = config.load()?;
    for d in &design.diagnostics {
        eprintln!("warning: {}", tui::describe(d));
    }
    Ok(design)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow_args(args: &[&str]) -> FlowArgs {
        match Cli::try_parse_from(args).unwrap().command {
            Some(Command::Flow(args)) => args,
            other => panic!("not a flow command: {other:?}"),
        }
    }

    #[test]
    fn flow_top_comes_from_the_verilog_inputs_only_without_rtl() {
        let root = env!("CARGO_MANIFEST_DIR");
        let v = format!("{root}/fixtures/verilog/02_alu_hier.v");
        let json = format!("{root}/fixtures/yosys/02_counter_rtl.json");
        let top_of = |d: &Design| d.module(d.primary_top().unwrap()).name.to_string();

        // The parsed inputs name DESIGN_NAME, so LibreLane's config skips a second parse.
        let (config, design) = flow_setup(flow_args(&["sililand", "flow", &v])).unwrap();
        assert_eq!(config.top.as_deref(), Some("alu_top"));
        assert_eq!(top_of(&design.unwrap()), "alu_top");

        // --rtl shows another design; its top must not become DESIGN_NAME.
        let (config, design) =
            flow_setup(flow_args(&["sililand", "flow", &v, "--rtl", &json])).unwrap();
        assert_eq!(config.top, None);
        assert_ne!(top_of(&design.unwrap()), "alu_top");

        // An explicit --top always wins.
        let (config, _) =
            flow_setup(flow_args(&["sililand", "flow", &v, "--top", "alu_core"])).unwrap();
        assert_eq!(config.top.as_deref(), Some("alu_core"));
    }

    #[test]
    fn flow_pdk_extra_args_and_layer_map_wire_cleanly() {
        let root = env!("CARGO_MANIFEST_DIR");
        let v = format!("{root}/fixtures/verilog/01_counter.v");
        let map = format!("{root}/src/phys/presets/sg13g2.toml");

        // Omitting --pdk displays Sky130 without forcing LibreLane --pdk.
        let (cfg, _) = flow_setup(flow_args(&["sililand", "flow", &v])).unwrap();
        assert_eq!(cfg.pdk, PdkPreset::Sky130);
        assert_eq!(cfg.librelane_pdk, None);
        assert!(cfg.extra_args.is_empty());
        assert!(cfg.layer_stack.is_none());

        // Explicit --pdk maps Sky130/Sg13g2 for LibreLane; Generic stays display-only.
        let (cfg, _) = flow_setup(flow_args(&["sililand", "flow", &v, "--pdk", "sky130"])).unwrap();
        assert_eq!(cfg.librelane_pdk.as_deref(), Some("sky130A"));
        let (cfg, _) = flow_setup(flow_args(&["sililand", "flow", &v, "--pdk", "sg13g2"])).unwrap();
        assert_eq!(cfg.librelane_pdk.as_deref(), Some("ihp-sg13g2"));
        let (cfg, _) = flow_setup(flow_args(&[
            "sililand",
            "flow",
            &v,
            "--pdk",
            "generic",
            "--layer-map",
            &map,
        ]))
        .unwrap();
        assert_eq!(cfg.librelane_pdk, None);
        assert!(cfg.layer_stack.is_some());

        // Trailing `-- ...` args stay separated cleanly from inputs.
        let (cfg, _) = flow_setup(flow_args(&[
            "sililand",
            "flow",
            &v,
            "--",
            "--dockerized",
            "--pdk",
            "sky130B",
        ]))
        .unwrap();
        assert_eq!(cfg.extra_args, ["--dockerized", "--pdk", "sky130B"]);
        assert_eq!(cfg.librelane_pdk, None);
    }
}
