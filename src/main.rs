#[cfg(all(feature = "mimalloc", target_env = "musl"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::fmt::Display;
use std::io::Write as _;
use std::iter::once;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::error::ErrorKind;
use clap::{ArgGroup, Args, CommandFactory, Parser, Subcommand, ValueEnum};
use sililand::export::PageFit;
use sililand::export::cross_section::write_cross_section_svg_with_fit;
use sililand::export::png::{self, DEFAULT_DPI};
use sililand::export::scope::{self, Scope, Subset};
use sililand::export::svg::{SvgTheme, write_svg_with_options};
use sililand::io::{create_maybe_gz, effective_extension, is_gz};
use sililand::ir::{Design, HierarchyPath, ModuleId};
use sililand::lab;
use sililand::phys::flow::FlowInput;
use sililand::phys::{
    CrossProbeMap, FlowConfig, FlowTool, LefLibrary, PdkPreset, PdkStack, PhysicalLayout,
    chip_to_world, load_def, load_def_unindexed, load_def_unindexed_with_stack,
    load_def_with_stack, load_drc, load_gds, load_gds_unindexed, load_gds_unindexed_with_stack,
    load_gds_with_stack, load_lef, load_oasis, load_oasis_unindexed,
    load_oasis_unindexed_with_stack, load_oasis_with_stack, load_spef,
    spef::{apply_layout_rc_overlay_clean, apply_schematic_rc_overlay},
};
use sililand::pnr::{self, PnrConfig};
use sililand::power::{
    ActivityMap, apply_schematic_activity_overlay, load_report_power, load_saif,
    overlay::apply_layout_activity_overlay_clean,
};
use sililand::query::{self, Query, QueryError};
use sililand::render::{SurfaceArg, resolve_surface_arg};
use sililand::scene::Point;
use sililand::schematic::{self, ConeDir, ConeOptions};
use sililand::sim::SimMetadata;
use sililand::spice;
use sililand::sta::{
    OverlaySummary, StaBundle, Target, TimingReport, VerifyOptions, apply_clocks_to_schematic,
    apply_sta_to_layout_clean, apply_timing_to_schematic, load_timing, load_timing_with_audit,
    verify_report_parity,
};
use sililand::tui::{self, LoadConfig, LoadOutcome, ViewerOptions, parse_define};
use sililand::vcd::{
    VcdData, VcdDesignLink, apply_vcd_to_schematic, load_vcd, load_vcd_filtered, load_vcd_header,
};
use sililand::verilog::{ParseOptions, collect_files, parse_verilog_with_sim_meta};
use sililand::yosys::parse_yosys_json_with_sim_meta;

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

    /// LEF libraries: a DEF layout's cells, or the leaf-cell pin directions of a netlist (repeatable)
    #[arg(long, value_name = "FILE")]
    lef: Vec<PathBuf>,

    /// Canvas drawing surface [default: $SILILAND_SURFACE, else auto]
    #[arg(long, value_enum)]
    surface: Option<SurfaceArg>,

    /// Reload the schematic when the input files change
    #[arg(long)]
    watch: bool,

    /// Show standard-cell power/ground (pg_pin) pins and wires in Schematic view
    #[arg(long)]
    show_pg: bool,

    #[command(flatten)]
    sta: StaArgs,

    /// StarRC / IEEE 1481 SPEF parasitic RC file for RC heatmap & Inspector readout
    #[arg(long, value_name = "FILE")]
    spef: Option<PathBuf>,

    /// Synthesized gate-level netlist (Verilog files or one Yosys JSON) shown beside the RTL in a Compare Split
    #[arg(long, value_name = "PATH", num_args = 1..)]
    compare: Vec<PathBuf>,

    /// Top module of the --compare netlist (default: the module named like the RTL top)
    #[arg(long, value_name = "MOD")]
    compare_top: Option<String>,

    /// VCD waveform dump: its values over the schematics and in a docked waveform panel (W)
    #[arg(long, value_name = "FILE")]
    vcd: Option<PathBuf>,

    /// SPICE subcircuit/path deck for cut-boundary comparison (--spice)
    #[arg(long, value_name = "FILE")]
    spice: Option<PathBuf>,

    #[command(flatten)]
    activity: ActivityArgs,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Open the interactive schematic viewer (the default without a subcommand)
    Schematic(ViewArgs),
    /// Open the built-in ASIC learning lab: ten lessons, no files needed
    Lab(LabArgs),
    /// Step through a built-in STA algorithm scenario (MODEL numbers, no files needed)
    Play(PlayArgs),
    /// Place and route the top module and watch it live
    Pnr(PnrArgs),
    /// Open a GDSII, OASIS or DEF/LEF layout, alone or beside its RTL in a Split view
    Layout(LayoutArgs),
    /// Run LibreLane, OpenROAD or a Synopsys Tcl shell in the background and watch each stage's layout live
    Flow(FlowArgs),
    /// Export the schematic, the P&R layout (SVG or `.def`), or a GDSII/DEF/OASIS layout or its cross-section to SVG, gzip-compressed when -o ends in .gz, or (all but the cross-section) to PNG with -o *.png
    Export {
        #[command(flatten)]
        load: Box<LoadConfig>,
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
        #[command(flatten)]
        pdk: PdkArgs,
        /// Layers of a GDSII/DEF/OASIS layout to export (all by default)
        #[arg(long, value_name = "L1,L2,...", value_delimiter = ',')]
        layers: Vec<String>,
        /// Show standard-cell power/ground (pg_pin) pins and wires in Schematic view
        #[arg(long)]
        show_pg: bool,
        #[command(flatten)]
        sta: StaArgs,
        /// StarRC / IEEE 1481 SPEF parasitic RC file for RC heatmap overlay
        #[arg(long, value_name = "FILE")]
        spef: Option<PathBuf>,
        /// ASCII DRC violation report (Calibre RVE subset or rule-box text) for physical SVG overlay
        #[arg(long, value_name = "FILE")]
        drc: Option<PathBuf>,
        /// VCD waveform dump whose values colour the exported schematic
        #[arg(long, value_name = "FILE")]
        vcd: Option<PathBuf>,
        /// Raw VCD timestamp tick to sample (requires --vcd; default: its first timestamp)
        #[arg(long, value_name = "TICK")]
        vcd_time: Option<u64>,
        #[command(flatten)]
        activity: ActivityArgs,
        /// Export the layout's cross-section under the cut line between two chip points (µm, negatives allowed) instead of its top view
        #[arg(long, value_name = "X0,Y0,X1,Y1", allow_hyphen_values = true, value_parser = parse_cut_line)]
        cross_section: Option<(Point, Point)>,
        /// Centre the SVG on a page: a4, a3 or letter (turned to the drawing, or :portrait / :landscape), or WxH in mm or px such as 300x200mm
        #[arg(long, value_name = "PAGE")]
        fit: Option<PageFit>,
        /// PNG only: pixels per inch for a --fit page in mm; px pages and the default 4096 px long side ignore it [default: 150]
        #[arg(long, value_name = "DPI", value_parser = parse_dpi)]
        dpi: Option<f64>,
        /// What of the schematic to keep: all, the --path stages, the --select object or its logic cone, or the --spice deck's cells and nets
        #[arg(long, value_enum, default_value_t = ScopeArg::All)]
        scope: ScopeArg,
        /// Timing path to draw (and keep with --scope path): its 1-based number in the --timing report [default: the worst]
        #[arg(long, value_name = "N")]
        path: Option<usize>,
        /// Top-module instance, port, net or pin (u1/A) for --scope cone or selection
        #[arg(long, value_name = "REF")]
        select: Option<String>,
        #[command(flatten)]
        cone: ConeFilterArgs,
        /// SPICE deck whose cut through the top module is drawn over the schematic (and kept with --scope spice)
        #[arg(long, value_name = "FILE")]
        spice: Option<PathBuf>,
        /// Cut --scope out of the whole module's layout instead of laying it out on its own
        #[arg(long)]
        keep_coords: bool,
        /// Leave out the cells beside --scope path and the SPICE deck's neighbours on its cut nets
        #[arg(long)]
        no_side_loads: bool,
    },
    /// Check a timing report: its sums and slacks, its names in RTL, a netlist or a DEF, and its rows against a reference report; exits 1 on a mismatch
    Verify(VerifyArgs),
    /// Answer one question about a design without the viewer: a logic cone, Search's matches, the top module's counts or one object's details; exits 1 when the --cone or --info object is not there, 2 on a usage or read error
    Query(QueryArgs),
}

#[derive(Debug, Args)]
#[command(
    group(ArgGroup::new("mode").required(true).multiple(false).args(["cone", "search", "stats", "info", "spice_cut"])),
    after_help = "Example: sililand query top.v --search 'u_*' --format json"
)]
struct QueryArgs {
    #[command(flatten)]
    load: LoadConfig,
    /// LEF libraries giving the leaf-cell pin directions of a netlist (repeatable)
    #[arg(long, value_name = "FILE")]
    lef: Vec<PathBuf>,
    /// The logic cone of a top-module instance, port, net or pin (u1/A)
    #[arg(long, value_name = "REF")]
    cone: Option<String>,
    #[command(flatten)]
    cone_filter: ConeFilterArgs,
    /// Search's matches of a name, glob (u_*), /regex/ or report path (u_rf/U_REG_0/Q)
    #[arg(long, value_name = "PATTERN")]
    search: Option<String>,
    /// Most matches --search lists; 0 lists them all
    // `requires` alone lets `--stats --limit 3` through: clap excuses a
    // missing argument that conflicts with one given, as `mode` makes them.
    #[arg(long, value_name = "N", default_value_t = 200, requires = "search", conflicts_with_all = ["cone", "stats", "info", "spice_cut"])]
    limit: usize,
    /// Counts of the top module: instances, nets, pins, registers and child modules
    #[arg(long)]
    stats: bool,
    /// Details of one instance, port, net or pin by its path from the top (u_alu/u_add/A)
    #[arg(long, value_name = "PATH")]
    info: Option<String>,
    /// What a SPICE deck cuts out of the top module: its cells, the nets it cuts and, with --spef, their capacitance
    #[arg(long, value_name = "FILE")]
    spice_cut: Option<PathBuf>,
    /// SPEF the --spice-cut deck's capacitance is checked against
    #[arg(long, value_name = "FILE", requires = "spice_cut", conflicts_with_all = ["cone", "search", "stats", "info"])]
    spef: Option<PathBuf>,
    /// Timing report whose path --spice-cut says how much of the deck holds
    #[arg(long, value_name = "FILE", requires = "spice_cut", conflicts_with_all = ["cone", "search", "stats", "info"])]
    timing: Option<PathBuf>,
    /// The --timing path for --spice-cut: its 1-based number in the report [default: the worst]
    #[arg(long, value_name = "N", requires = "spice_cut", requires = "timing", conflicts_with_all = ["cone", "search", "stats", "info"])]
    path: Option<usize>,
    /// Relative capacitance difference --spice-cut still calls ok [default: 0.15]
    #[arg(long, value_name = "TOL", value_parser = parse_cap_tol, allow_negative_numbers = true, requires = "spice_cut", conflicts_with_all = ["cone", "search", "stats", "info"])]
    cap_tol: Option<f64>,
    /// Readable text, or one JSON document
    #[arg(long, value_enum, default_value_t = FormatArg::Text)]
    format: FormatArg,
}

#[derive(Debug, Args)]
struct VerifyArgs {
    /// PrimeTime / DC / ICC2 `report_timing` or OpenSTA `report_checks -format full` file to check
    #[arg(long, value_name = "FILE")]
    timing: PathBuf,

    /// RTL or netlist the report's names resolve in: Verilog files or directories, or one Yosys JSON netlist
    #[arg(value_name = "PATH")]
    paths: Vec<PathBuf>,

    /// Include search directories for the Verilog
    #[arg(short = 'I', value_name = "DIR")]
    include_dirs: Vec<PathBuf>,

    /// Preprocessor macro definitions for the Verilog (NAME or NAME=VALUE)
    #[arg(short = 'D', value_name = "DEFINE", value_parser = parse_define)]
    defines: Vec<(String, Option<String>)>,

    /// Top module of the RTL or netlist
    #[arg(long, value_name = "MOD")]
    top: Option<String>,

    /// Standard-cell Liberty (`.lib`) library files (repeatable)
    #[arg(long, value_name = "FILE")]
    lib: Vec<PathBuf>,

    /// Synthesize the Verilog with the installed `yosys`
    #[arg(long)]
    yosys: bool,

    /// DEF layout the report's names resolve in
    #[arg(long, value_name = "DEF")]
    layout: Option<PathBuf>,

    /// LEF libraries for --layout
    #[arg(long, value_name = "FILE", num_args = 1.., requires = "layout")]
    lef: Vec<PathBuf>,

    /// Reference report whose paths and rows the report must match
    #[arg(long = "ref", value_name = "FILE")]
    reference: Option<PathBuf>,

    /// Path to check: `all` or its 1-based number in the report
    #[arg(long, value_name = "SPEC", default_value = "all")]
    path: String,

    /// Tolerance in ns of every sum, instead of half a printed digit per value
    #[arg(long, value_name = "NS", allow_hyphen_values = true, value_parser = parse_tol)]
    tol: Option<f64>,

    /// Output: a readable list, or one JSON document
    #[arg(long, value_enum, default_value_t = FormatArg::Text)]
    format: FormatArg,

    /// Count projected, unmatched and library-differing rows as mismatches
    #[arg(long)]
    strict: bool,

    /// Also resolve the launch and capture clock rows, counted apart
    #[arg(long)]
    include_clock: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum FormatArg {
    Text,
    Json,
}

fn parse_dpi(s: &str) -> Result<f64, String> {
    match s.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => Ok(v),
        _ => Err(format!(
            "expected a positive number of pixels per inch, got {s}"
        )),
    }
}

fn parse_cap_tol(s: &str) -> Result<f64, String> {
    match s.parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => Ok(v),
        _ => Err(format!(
            "expected a relative tolerance of 0 or more, got {s}"
        )),
    }
}

fn parse_tol(s: &str) -> Result<f64, String> {
    match s.parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => Ok(v),
        _ => Err(format!("expected a tolerance of 0 ns or more, got {s}")),
    }
}

#[derive(Debug, Args)]
struct LabArgs {
    /// Lesson number (1-10) or slug (rtl-sim, compare, sta, rc, tapeout, full, sandbox, xsec, rv32i, pnr); opens the picker when omitted
    #[arg(value_name = "LESSON")]
    lesson: Option<String>,

    /// Print the 10 built-in learning lessons and exit
    #[arg(long, conflicts_with = "lesson")]
    list: bool,

    /// Canvas drawing surface (`auto` picks Box for schematics and HalfBlock for physical layouts and P&R) [default: $SILILAND_SURFACE, else auto]
    #[arg(long, value_enum)]
    surface: Option<SurfaceArg>,
}

#[derive(Debug, Args)]
struct PlayArgs {
    /// Scenario id (default: merge); `sililand play --list` prints them
    #[arg(value_name = "SCENARIO")]
    scenario: Option<String>,

    /// Print the built-in playground scenarios and exit
    #[arg(long, conflicts_with = "scenario")]
    list: bool,
}

#[derive(Debug, Args)]
struct LayoutArgs {
    /// GDSII (.gds, .gds2, .gdsii), OASIS (.oas, .oasis) or DEF layout
    #[arg(value_name = "FILE")]
    file: PathBuf,

    #[command(flatten)]
    rtl: RtlArgs,

    /// Top cell of a GDSII/OASIS layout
    #[arg(long, value_name = "CELL")]
    top: Option<String>,

    #[command(flatten)]
    pdk: PdkArgs,

    #[command(flatten)]
    sta: StaArgs,

    /// StarRC / IEEE 1481 SPEF parasitic RC file for RC heatmap & Inspector readout
    #[arg(long, value_name = "FILE")]
    spef: Option<PathBuf>,

    /// ASCII DRC violation report (Calibre RVE subset or rule-box text) for DRC overlay
    #[arg(long, value_name = "FILE")]
    drc: Option<PathBuf>,

    /// VCD waveform dump shown over the --rtl schematic and in a docked waveform panel (W)
    #[arg(long, value_name = "FILE")]
    vcd: Option<PathBuf>,

    /// SPICE subcircuit/path deck for cut-boundary comparison (--spice)
    #[arg(long, value_name = "FILE")]
    spice: Option<PathBuf>,

    #[command(flatten)]
    activity: ActivityArgs,

    /// Canvas drawing surface; `auto` falls back to halfblock [default: $SILILAND_SURFACE, else auto]
    #[arg(long, value_enum)]
    surface: Option<SurfaceArg>,
}

#[derive(Debug, Args)]
struct FlowArgs {
    /// A LibreLane config (.json, .yaml, .yml), Verilog sources (.v, .sv, .vg files or directories), or one Tcl script (.tcl)
    #[arg(value_name = "INPUT", required = true)]
    inputs: Vec<PathBuf>,

    /// Tool to run; `auto` picks OpenROAD for a .tcl script and LibreLane otherwise
    #[arg(long, value_enum, default_value_t = ToolArg::Auto)]
    tool: ToolArg,

    /// New or empty directory for the run (Tcl scripts see it as $SILILAND_RUN_DIR)
    #[arg(long, value_name = "DIR")]
    run_dir: Option<PathBuf>,

    /// Top module: LibreLane's DESIGN_NAME for Verilog inputs, and the Split view's top unless --rtl-top or --rtl picks another
    #[arg(long, value_name = "MOD")]
    top: Option<String>,

    #[command(flatten)]
    rtl: RtlArgs,

    #[command(flatten)]
    pdk: PdkArgs,

    /// Canvas drawing surface; `auto` falls back to halfblock [default: $SILILAND_SURFACE, else auto]
    #[arg(long, value_enum)]
    surface: Option<SurfaceArg>,

    /// Extra arguments forwarded to LibreLane or Synopsys shells after `--` (e.g. `-- --dockerized --pdk sky130B`)
    #[arg(last = true, value_name = "ARG")]
    extra_args: Vec<String>,
}

/// The RTL of a Split view, for `layout` and `flow`.
#[derive(Debug, Args)]
struct RtlArgs {
    /// RTL to cross-probe in a Split view: Verilog files or directories, or one Yosys JSON netlist (`flow` shows its Verilog inputs by default)
    #[arg(long, value_name = "PATH", num_args = 1..)]
    rtl: Vec<PathBuf>,

    /// Include search directories for the Verilog
    #[arg(short = 'I', value_name = "DIR")]
    include_dirs: Vec<PathBuf>,

    /// Preprocessor macro definitions for the Verilog (NAME or NAME=VALUE)
    #[arg(short = 'D', value_name = "DEFINE", value_parser = parse_define)]
    defines: Vec<(String, Option<String>)>,

    /// Synthesize the Split view's Verilog with the installed `yosys`
    #[arg(long)]
    yosys: bool,

    /// Top module of the Split view's RTL
    #[arg(long, value_name = "MOD")]
    rtl_top: Option<String>,

    /// Standard-cell Liberty (`.lib`) library files for the Split view's RTL (repeatable)
    #[arg(long, value_name = "FILE")]
    lib: Vec<PathBuf>,

    /// Show standard-cell power/ground (pg_pin) pins and wires in the Split view's Schematic
    #[arg(long)]
    show_pg: bool,

    /// Guess the Split view's pin directions no library gives from common pin and cell names
    #[arg(long)]
    infer_pins: bool,
}

impl RtlArgs {
    /// The options that only the RTL reads, and whether each was given.
    fn given(&self) -> [(&'static str, bool); 7] {
        [
            ("-I", !self.include_dirs.is_empty()),
            ("-D", !self.defines.is_empty()),
            ("--yosys", self.yosys),
            ("--rtl-top", self.rtl_top.is_some()),
            ("--lib", !self.lib.is_empty()),
            ("--show-pg", self.show_pg),
            ("--infer-pins", self.infer_pins),
        ]
    }

    /// The Split view's design: `paths` read with these options for `top`.
    fn load(&self, paths: Vec<PathBuf>, top: Option<String>) -> Result<Design> {
        load_design(&self.config(paths, top))
    }

    fn config(&self, paths: Vec<PathBuf>, top: Option<String>) -> LoadConfig {
        LoadConfig {
            paths,
            top,
            include_dirs: self.include_dirs.clone(),
            defines: self.defines.clone(),
            yosys: self.yosys,
            lib: self.lib.clone(),
            infer_pins: self.infer_pins,
            lef: Vec::new(),
        }
    }
}

/// Static Timing Analysis inputs (`--timing`, `--sdc`, `--sdf`) overlaid on
/// schematics and physical layouts.
#[derive(Debug, Clone, Default, Args)]
struct StaArgs {
    /// PrimeTime / DC / ICC2 `report_timing` or OpenSTA `report_checks -format full` file
    #[arg(long, value_name = "FILE")]
    timing: Option<PathBuf>,

    /// Static SDC constraints file (`create_clock`, I/O delays, exceptions)
    #[arg(long, value_name = "FILE")]
    sdc: Option<PathBuf>,

    /// IEEE 1497 SDF delay annotation file
    #[arg(long, value_name = "FILE")]
    sdf: Option<PathBuf>,
}

impl StaArgs {
    fn given(&self) -> [(&'static str, bool); 3] {
        [
            ("--timing", self.timing.is_some()),
            ("--sdc", self.sdc.is_some()),
            ("--sdf", self.sdf.is_some()),
        ]
    }

    /// The bundle alone, for `export`, which draws no clock latencies.
    fn bundle(&self) -> Result<Option<StaBundle>> {
        let (timing, sdc, sdf) = (
            self.timing.as_deref(),
            self.sdc.as_deref(),
            self.sdf.as_deref(),
        );
        let bundle = StaBundle::load(timing, sdc, sdf).map_err(|err| {
            let msg = format!("{err:#}");
            if msg.contains("no supported SDC constraints found") {
                anyhow::anyhow!(
                    "{msg}\nhint: sililand reads expanded static SDC (e.g. write_sdc / 6_final.sdc), not Tcl-variable SDC"
                )
            } else {
                err
            }
        })?;
        Ok((!bundle.is_empty()).then_some(bundle))
    }
}

/// Switching activity (`--saif`) and power (`--power`) for the `A` overlay.
#[derive(Debug, Clone, Default, Args)]
struct ActivityArgs {
    /// SAIF switching activity file (TC, T0/T1 duty) for the activity overlay (A)
    #[arg(long, value_name = "FILE")]
    saif: Option<PathBuf>,

    /// PrimeTime / DC / ICC2 `report_power` file for the power overlay (A; export prefers it over --saif)
    #[arg(long, value_name = "FILE")]
    power: Option<PathBuf>,
}

impl ActivityArgs {
    fn given(&self) -> [(&'static str, bool); 2] {
        [
            ("--saif", self.saif.is_some()),
            ("--power", self.power.is_some()),
        ]
    }

    /// The map `export` draws: `--power` over `--saif`, both read in that
    /// order so a bad `--saif` still fails; the SAIF map goes as soon as it
    /// is read when `--power` replaces it.
    fn preferred(&self) -> Result<Option<ActivityMap>> {
        let saif = self.saif.as_deref().map(load_saif).transpose()?;
        let Some(power) = self.power.as_deref() else {
            return Ok(saif);
        };
        drop(saif);
        load_report_power(power).map(Some)
    }
}

/// The libraries and layers of a GDSII/DEF layout, for `layout`, `flow` and `export`.
#[derive(Debug, Default, Args)]
struct PdkArgs {
    /// LEF libraries for DEF layouts
    #[arg(long, value_name = "FILE", num_args = 1..)]
    lef: Vec<PathBuf>,

    /// PDK layer preset, sky130 when omitted; given to `flow` for LibreLane, also forwards `--pdk sky130A|ihp-sg13g2`
    #[arg(long, value_enum)]
    pdk: Option<PdkArg>,

    /// Custom layer map (.toml, .tf, or .map; overrides --pdk colors/mappings)
    #[arg(long, value_name = "FILE")]
    layer_map: Option<PathBuf>,
}

impl PdkArgs {
    fn preset(&self) -> PdkPreset {
        self.pdk.unwrap_or(PdkArg::Sky130).preset()
    }

    fn layer_stack(&self) -> Result<Option<PdkStack>> {
        self.layer_map
            .as_deref()
            .map(PdkStack::from_layer_map_file)
            .transpose()
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ToolArg {
    Auto,
    Librelane,
    Openroad,
    #[value(name = "fc_shell", alias = "fc-shell", alias = "synopsys")]
    FcShell,
    #[value(name = "icc2_shell", alias = "icc2-shell")]
    Icc2Shell,
    #[value(name = "dc_shell", alias = "dc-shell")]
    DcShell,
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

    /// Canvas drawing surface; `auto` falls back to halfblock [default: $SILILAND_SURFACE, else auto]
    #[arg(long, value_enum)]
    surface: Option<SurfaceArg>,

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ScopeArg {
    All,
    Path,
    Cone,
    Selection,
    Spice,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ConeDirArg {
    In,
    Out,
    Both,
}

/// The logic cone `export --scope cone` keeps around its `--select` object,
/// or `query --cone` lists.
#[derive(Debug, Clone, Default, Args)]
struct ConeFilterArgs {
    /// Direction of the logic cone of --scope cone or query --cone [default: both]
    #[arg(long, value_enum, value_name = "DIR")]
    cone_dir: Option<ConeDirArg>,
    /// Cells this many from the cone's seed (--select, query --cone) end the cone
    #[arg(long, value_name = "N")]
    max_depth: Option<usize>,
    /// Leave clock pins out of the cone
    #[arg(long)]
    exclude_clock: bool,
    /// Leave scan pins out of the cone
    #[arg(long)]
    exclude_scan: bool,
    /// Leave reset and set pins out of the cone
    #[arg(long)]
    exclude_reset: bool,
    /// Pass through registers instead of ending the cone at them
    #[arg(long)]
    through_flops: bool,
}

impl ConeFilterArgs {
    fn given(&self) -> [(&'static str, bool); 6] {
        [
            ("--cone-dir", self.cone_dir.is_some()),
            ("--max-depth", self.max_depth.is_some()),
            ("--exclude-clock", self.exclude_clock),
            ("--exclude-scan", self.exclude_scan),
            ("--exclude-reset", self.exclude_reset),
            ("--through-flops", self.through_flops),
        ]
    }

    fn dir(&self) -> ConeDir {
        match self.cone_dir {
            Some(ConeDirArg::In) => ConeDir::Fanin,
            Some(ConeDirArg::Out) => ConeDir::Fanout,
            Some(ConeDirArg::Both) | None => ConeDir::Both,
        }
    }

    fn options(&self) -> ConeOptions {
        ConeOptions {
            exclude_scan: self.exclude_scan,
            exclude_clock: self.exclude_clock,
            exclude_reset: self.exclude_reset,
            max_depth: self.max_depth,
            stop_at_flop: !self.through_flops,
        }
    }
}

fn main() -> Result<ExitCode> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Verify(args)) => return Ok(run_verify(&args)),
        Some(Command::Query(args)) => return Ok(run_query(args)),
        Some(Command::Export {
            load,
            output,
            theme,
            mode,
            seed,
            pdk,
            layers,
            show_pg,
            sta,
            spef,
            drc,
            vcd,
            vcd_time,
            activity,
            cross_section,
            fit,
            dpi,
            scope,
            path,
            select,
            cone,
            spice,
            keep_coords,
            no_side_loads,
        }) => {
            // Checked before anything is read, so a refused export leaves `output` as it was.
            if vcd_time.is_some() && vcd.is_none() {
                bail!("--vcd-time requires --vcd");
            }
            let out_ext = effective_extension(&output);
            let oasis_out = out_ext
                .is_some_and(|e| e.eq_ignore_ascii_case("oas") || e.eq_ignore_ascii_case("oasis"));
            if oasis_out {
                bail!(
                    "exporting to OASIS (-o {}) is not supported; sililand exports physical layouts to SVG (use -o <file>.svg)",
                    output.display()
                );
            }
            let canonical = |p: &Path| std::fs::canonicalize(p).ok();
            if load.paths.iter().chain(&pdk.lef).chain(&spice).any(|p| {
                *p == output || canonical(p).is_some_and(|p| canonical(&output) == Some(p))
            }) {
                bail!(
                    "-o {} names an input file; export to a new file",
                    output.display()
                );
            }
            let layout = layout_file(&load);
            let def_out = out_ext.is_some_and(|e| e.eq_ignore_ascii_case("def"));
            match layout {
                Some(file) => reject(
                    verilog_options(&load).into_iter().chain([
                        ("--show-pg", show_pg),
                        ("--mode pnr", matches!(mode, ModeArg::Pnr)),
                        ("DEF output (-o *.def)", def_out),
                        ("--vcd", vcd.is_some()),
                        ("--vcd-time", vcd_time.is_some()),
                        ("--spice", spice.is_some()),
                    ]),
                    not_verilog(file),
                )?,
                None => {
                    reject(
                        [
                            ("--layers", !layers.is_empty()),
                            ("--lef", !pdk.lef.is_empty() && matches!(mode, ModeArg::Pnr)),
                            ("--layer-map", pdk.layer_map.is_some()),
                            ("--drc", drc.is_some()),
                            ("--cross-section", cross_section.is_some()),
                        ],
                        "to Verilog or Yosys JSON input, only to a GDSII/DEF/OASIS layout",
                    )?;
                    if def_out && !matches!(mode, ModeArg::Pnr) {
                        bail!("exporting to .def requires --mode pnr");
                    }
                    if matches!(mode, ModeArg::Pnr) {
                        let analysis = sta.given().into_iter().chain(activity.given()).chain([
                            ("--spef", spef.is_some()),
                            ("--vcd", vcd.is_some()),
                            ("--vcd-time", vcd_time.is_some()),
                            ("--spice", spice.is_some()),
                        ]);
                        if def_out {
                            reject(analysis, "to DEF output (-o *.def)")?;
                        } else {
                            reject(analysis, "with --mode pnr")?;
                        }
                        let shown = [("--show-pg", show_pg), ("--infer-pins", load.infer_pins)];
                        reject(shown, "with --mode pnr")?;
                    }
                }
            }
            if layout.is_some() && cross_section.is_some() {
                let analysis = sta.given().into_iter().chain(activity.given());
                reject(
                    analysis.chain([("--spef", spef.is_some())]),
                    "with --cross-section",
                )?;
            }
            let scoped = scope != ScopeArg::All;
            if layout.is_some() {
                reject([("--scope", scoped)], "to a GDSII/DEF/OASIS layout")?;
            } else if matches!(mode, ModeArg::Pnr) {
                reject([("--scope", scoped)], "with --mode pnr")?;
            }
            if def_out {
                reject([("--fit", fit.is_some())], "to DEF output (-o *.def)")?;
            }
            let png_out = out_ext.is_some_and(|e| e.eq_ignore_ascii_case("png"));
            if png_out {
                if is_gz(&output) {
                    bail!(
                        "a PNG is not gzip-compressed: use -o *.png, not {}",
                        output.display()
                    );
                }
                let plotter = matches!(theme, ThemeArg::Plotter);
                let given = [
                    ("--cross-section", cross_section.is_some()),
                    ("--theme plotter", plotter),
                ];
                reject(given, "to PNG output (-o *.png)")?;
                png::png_size(fit, dpi.unwrap_or(DEFAULT_DPI), (1.0, 1.0))?;
            } else {
                reject([("--dpi", dpi.is_some())], "without PNG output (-o *.png)")?;
            }
            let no_timing = sta.timing.is_none();
            reject(
                [
                    ("--scope path", scope == ScopeArg::Path && no_timing),
                    ("--path", path.is_some() && no_timing),
                ],
                "without --timing",
            )?;
            let picks = matches!(scope, ScopeArg::Cone | ScopeArg::Selection);
            if picks && select.is_none() {
                bail!("--scope cone and --scope selection require --select");
            }
            reject(
                [("--select", select.is_some() && !picks)],
                "without --scope cone or --scope selection",
            )?;
            let not_cone = scope != ScopeArg::Cone;
            reject(
                cone.given().map(|(n, on)| (n, on && not_cone)),
                "without --scope cone",
            )?;
            let unread = scope == ScopeArg::Spice && spice.is_none();
            reject([("--scope spice", unread)], "without --spice")?;
            reject(
                [("--keep-coords", keep_coords && !scoped)],
                "without --scope path, cone, selection or spice",
            )?;
            let crops = matches!(scope, ScopeArg::Path | ScopeArg::Spice);
            reject(
                [("--no-side-loads", no_side_loads && !crops)],
                "without --scope path or --scope spice",
            )?;
            let theme = match theme {
                ThemeArg::Dark => SvgTheme::Dark,
                ThemeArg::Light => SvgTheme::Light,
                ThemeArg::Plotter => SvgTheme::Plotter,
            };
            let writing = || format!("writing {}", output.display());
            if let (Some(file), Some((a, b))) = (layout, cross_section) {
                let mut phys = load_layout(file, &pdk, load.top.as_deref(), false)?;
                if !layers.is_empty() {
                    phys.layers = phys.filter_layers(&layers)?;
                }
                let drc_report = drc.as_deref().map(load_drc).transpose()?;
                let (a, b) = (chip_to_world(a), chip_to_world(b));
                let section = phys.slice_cross_section(a, b, None, None, drc_report.as_ref());
                let mut out = create_maybe_gz(&output).with_context(writing)?;
                let drc = drc_report.is_some();
                write_cross_section_svg_with_fit(&section, theme, drc, fit, &mut out)
                    .with_context(writing)?;
                out.finish().with_context(writing)?;
                println!(
                    "Exported the cross-section of {} to {} ({} layers, L={:.2} µm)",
                    phys.title,
                    output.display(),
                    section.stack.len(),
                    section.length_um
                );
                return Ok(ExitCode::SUCCESS);
            }
            let (scene, routed) = if let Some(file) = layout {
                // Export walks every shape, so it skips the viewport spatial indices.
                let phys = load_layout(file, &pdk, load.top.as_deref(), false)?;
                let sta_bundle = sta.bundle()?;
                let spef_summary = spef.as_deref().map(load_spef).transpose()?;
                let drc_report = drc.as_deref().map(load_drc).transpose()?;
                let activity_map = activity.preferred()?;
                let filter = (!layers.is_empty()).then_some(layers.as_slice());
                let mut scene = phys.export_scene(filter)?;
                if let Some(spef) = &spef_summary {
                    apply_layout_rc_overlay_clean(&mut scene, &phys, None, spef);
                }
                if let Some(bundle) = &sta_bundle {
                    let index = chosen_path(path, bundle.timing.as_ref())?;
                    let summary = apply_sta_to_layout_clean(
                        &mut scene,
                        &phys,
                        None,
                        bundle.sdc.as_ref(),
                        bundle.timing.as_ref(),
                        index,
                        bundle.sdf.as_ref().map(|s| (s, None)),
                        None,
                        true,
                        true,
                    );
                    warn_unmapped_stages(&sta, &summary, path);
                }
                if let Some(map) = &activity_map {
                    let painted = apply_layout_activity_overlay_clean(
                        &mut scene,
                        Some(map),
                        &phys,
                        None,
                        None,
                    );
                    warn_unpainted_power(&activity, map, painted);
                }
                if let Some(drc) = &drc_report {
                    drc.append_to_scene(&mut scene, None, None);
                }
                (scene, String::new())
            } else {
                // `--lef` gives the schematic its leaf-cell pins.
                let load = LoadConfig {
                    lef: pdk.lef.clone(),
                    ..*load
                };
                let design = load_design(&load)?;
                let top = design
                    .primary_top()
                    .context("the design has no module to export")?;
                let sta_bundle = sta.bundle()?;
                let spef_summary = spef.as_deref().map(load_spef).transpose()?;
                let deck = spice.as_deref().map(spice::load_spice).transpose()?;
                let vcd_data = (vcd.as_deref())
                    .map(|path| load_export_vcd(path, &design, top))
                    .transpose()?;
                let activity_map = activity.preferred()?;
                match mode {
                    ModeArg::Schematic => {
                        let timing = sta_bundle.as_ref().and_then(|b| b.timing.as_ref());
                        let index = chosen_path(path, timing)?;
                        let picked = (select.as_deref())
                            .map(|name| scope::select(&design, top, name))
                            .transpose()?;
                        let report = deck.as_ref().map(|deck| {
                            let spef = spef_summary.as_ref();
                            spice::analyze_cut_with_spef(deck, &design, top, spef, 0.15)
                        });
                        let side_loads = !no_side_loads;
                        let chosen = match (scope, picked, &report) {
                            (ScopeArg::Path, ..) => {
                                let tp = timing.and_then(|t| t.paths.get(index));
                                let tp =
                                    tp.context("--scope path: the timing report has no path")?;
                                Some(Scope::Path(tp))
                            }
                            (ScopeArg::Cone, Some(seed), _) => {
                                Some(Scope::Cone(seed, cone.dir(), cone.options()))
                            }
                            (ScopeArg::Selection, Some(r), _) => Some(Scope::Selection(r)),
                            (ScopeArg::Spice, _, Some(report)) => Some(Scope::Spice {
                                report,
                                show_context: side_loads,
                            }),
                            _ => None,
                        };
                        let (mut scene, subset) = match chosen {
                            Some(chosen) if !keep_coords => {
                                let (scene, subset) = scope::layout_compact(
                                    &design,
                                    top,
                                    chosen,
                                    select.as_deref(),
                                    show_pg,
                                    side_loads,
                                )?;
                                (scene, Some(subset))
                            }
                            Some(chosen) => {
                                let mut scene =
                                    schematic::layout_module_with_pg(&design, top, show_pg);
                                let subset = Subset::new(&design, top, chosen);
                                subset.filter(&mut scene)?;
                                (scene, Some(subset))
                            }
                            None => (
                                schematic::layout_module_with_pg(&design, top, show_pg),
                                None,
                            ),
                        };
                        if let Some(spef) = &spef_summary {
                            apply_schematic_rc_overlay(&mut scene, &design, top, "", spef);
                        }
                        if let Some(sdc) = sta_bundle.as_ref().and_then(|s| s.sdc.as_ref()) {
                            apply_clocks_to_schematic(&mut scene, &design, top, sdc, true);
                        }
                        // The TUI's layer order: RC, clocks, VCD values, then timing.
                        if let Some(vcd) = &vcd_data {
                            let time = vcd_time.unwrap_or_else(|| vcd.start_time());
                            let root = HierarchyPath::default();
                            apply_vcd_to_schematic(
                                &mut scene, &design, top, &root, vcd, time, true,
                            );
                        }
                        if let Some(bundle) = &sta_bundle
                            && (bundle.timing.is_some() || bundle.sdf.is_some())
                        {
                            let sdf = bundle.sdf.as_ref();
                            let summary = match &subset {
                                Some(s) => {
                                    s.apply_timing(&mut scene, &design, top, timing, index, sdf)
                                }
                                None => apply_timing_to_schematic(
                                    &mut scene,
                                    &design,
                                    top,
                                    &HierarchyPath::default(),
                                    timing,
                                    index,
                                    sdf,
                                    true,
                                ),
                            };
                            warn_unmapped_stages(&sta, &summary, path);
                        }
                        if let Some(map) = &activity_map {
                            let painted = apply_schematic_activity_overlay(
                                &mut scene,
                                Some(map),
                                &design,
                                top,
                                "",
                                None,
                            );
                            warn_unpainted_power(&activity, map, painted);
                        }
                        if let Some(report) = &report {
                            spice::apply_spice_cut_to_schematic_clean(
                                &mut scene, report, side_loads, true,
                            );
                        }
                        if let Some(subset) = &subset {
                            subset.finish(&mut scene);
                        }
                        (scene, String::new())
                    }
                    ModeArg::Pnr => {
                        let cfg = PnrConfig {
                            seed,
                            ..PnrConfig::default()
                        };
                        let (netlist, floorplan, done) = pnr::run_pnr(&design, top, cfg);
                        let r = done.routing.as_ref().expect("the final frame is routed");
                        let routed = format!(", routed {}/{} nets", r.routed_nets, r.total_nets);
                        if def_out {
                            let mut out = create_maybe_gz(&output).with_context(writing)?;
                            pnr::def_export::write_def(&netlist, &floorplan, &done, &mut out)
                                .with_context(writing)?;
                            out.finish().with_context(writing)?;
                            println!(
                                "Exported {} to {} ({} cells{routed})",
                                netlist.module_name,
                                output.display(),
                                netlist.cells.len()
                            );
                            return Ok(ExitCode::SUCCESS);
                        }
                        (pnr::frame_to_scene(&netlist, &floorplan, &done), routed)
                    }
                }
            };
            if png_out {
                let dpi = dpi.unwrap_or(DEFAULT_DPI);
                let (w, h) = png::png_size(fit, dpi, png::natural_size(&scene))?;
                let light = theme == SvgTheme::Light;
                // Encoded whole before `output` is touched.
                let bytes = png::encode_png(&scene, light, (w, h)).with_context(writing)?;
                std::fs::write(&output, bytes).with_context(writing)?;
                println!(
                    "Exported {} to {} ({w}x{h} px, {} items{routed})",
                    scene.title,
                    output.display(),
                    scene.items.len()
                );
                return Ok(ExitCode::SUCCESS);
            }
            let mut out = create_maybe_gz(&output).with_context(writing)?;
            write_svg_with_options(&scene, theme, fit, &mut out).with_context(writing)?;
            out.finish().with_context(writing)?;
            println!(
                "Exported {} to {} ({} items{routed})",
                scene.title,
                output.display(),
                scene.items.len()
            );
            Ok(())
        }
        Some(Command::Schematic(view)) => open(view),
        Some(Command::Lab(args)) => open_lab(args),
        Some(Command::Play(args)) => open_play(args),
        Some(Command::Layout(args)) => open_layout(args),
        Some(Command::Flow(args)) => open_flow(args),
        Some(Command::Pnr(args)) => {
            if let Some(file) = layout_file(&args.load) {
                reject(
                    verilog_options(&args.load)
                        .into_iter()
                        .chain([("sililand pnr", true)]),
                    not_verilog(file),
                )?;
            }
            let design = load_design(&args.load)?;
            tui::run_pnr(design, surface_arg(args.surface), args.seed, args.animate)
        }
        None => open(cli.view),
    }?;
    Ok(ExitCode::SUCCESS)
}

/// `sililand verify`: 0 when the report matches, 1 on a confirmed mismatch,
/// 2 when it cannot be read.
fn run_verify(args: &VerifyArgs) -> ExitCode {
    match verify(args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::from(2)
        }
    }
}

/// Prints the parity of `args.timing`; `true` when nothing mismatches.
fn verify(args: &VerifyArgs) -> Result<bool> {
    let (report, _, audit) = load_timing_with_audit(&args.timing)?;
    let n = report.paths.len();
    let only = match args.path.as_str() {
        "all" => None,
        spec => Some(
            (spec.parse::<usize>().ok())
                .filter(|i| (1..=n).contains(i))
                .with_context(|| format!("--path {spec}: expected `all` or 1 to {n}"))?,
        ),
    };
    let design = (!args.paths.is_empty())
        .then(|| {
            load_design(&LoadConfig {
                paths: args.paths.clone(),
                top: args.top.clone(),
                include_dirs: args.include_dirs.clone(),
                defines: args.defines.clone(),
                yosys: args.yosys,
                lib: args.lib.clone(),
                infer_pins: false,
                lef: Vec::new(),
            })
        })
        .transpose()?;
    let pdk = PdkArgs {
        lef: args.lef.clone(),
        ..PdkArgs::default()
    };
    let phys = (args.layout.as_deref())
        .map(|f| load_layout(f, &pdk, None, false))
        .transpose()?;
    let reference = (args.reference.as_deref())
        .map(load_timing_with_audit)
        .transpose()?;
    let names = (
        args.paths.first().map(|p| display_name(p)),
        args.layout.as_deref().map(display_name),
    );
    let mut targets = Vec::new();
    if let (Some(design), Some(name)) = (&design, &names.0) {
        let top = design
            .primary_top()
            .context("the design has no top module")?;
        targets.push(Target::Design { name, design, top });
    }
    if let (Some(phys), Some(name)) = (&phys, &names.1) {
        targets.push(Target::Layout { name, phys });
    }
    let opts = VerifyOptions {
        tol_ns: args.tol,
        strict: args.strict,
        include_clock: args.include_clock,
    };
    let reference = reference.as_ref().map(|(r, _, a)| (r, Some(a)));
    let parity = verify_report_parity(&report, Some(&audit), &targets, reference, opts, only);
    match args.format {
        FormatArg::Text => print!("{parity}"),
        FormatArg::Json => println!("{}", serde_json::to_string_pretty(&parity)?),
    }
    Ok(parity.errors == 0)
}

/// `sililand lab`: the lesson list, one lesson, or Lesson 1 under the picker.
fn open_lab(args: LabArgs) -> Result<()> {
    if args.list {
        print!("{}", lab::format_lesson_list());
        return Ok(());
    }
    let (id, open_picker) = match args.lesson.as_deref() {
        Some(spec) => (lab::find_lesson(spec)?.guide.id, false),
        None => (1, true),
    };
    tui::run_lab(
        lab::load_lesson(id)?,
        surface_arg(args.surface),
        open_picker,
    )
}

/// `--surface` when given, else `SILILAND_SURFACE`, else `auto`, for the
/// commands that open the viewer.
fn surface_arg(cli: Option<SurfaceArg>) -> SurfaceArg {
    let env = std::env::var("SILILAND_SURFACE").ok();
    resolve_surface_arg(cli, env.as_deref(), |w| eprintln!("warning: {w}"))
}

/// `sililand play`: the scenario list, or one scenario (`merge` by default).
fn open_play(args: PlayArgs) -> Result<()> {
    use sililand_playground::SCENARIOS;
    if args.list {
        println!("Built-in STA playground scenarios:\n");
        for s in SCENARIOS {
            println!("  {:<8} {}", s.id, s.title);
        }
        println!("\nRun one with `sililand play <SCENARIO>` (default: merge).");
        return Ok(());
    }
    let id = args.scenario.as_deref().unwrap_or("merge");
    let Some(app) = tui::PlaygroundApp::for_scenario(id) else {
        let ids: Vec<&str> = SCENARIOS.iter().map(|s| s.id).collect();
        let msg = format!(
            "unknown playground scenario `{id}`: choose one of {} (run `sililand play --list`)",
            ids.join(", ")
        );
        Cli::command().error(ErrorKind::InvalidValue, msg).exit();
    };
    tui::run_playground(app)
}

fn open(mut view: ViewArgs) -> Result<()> {
    view.load.lef = std::mem::take(&mut view.lef);
    if let Some(file) = layout_file(&view.load) {
        reject(
            verilog_options(&view.load).into_iter().chain([
                ("--show-pg", view.show_pg),
                ("--watch", view.watch),
                ("--compare", !view.compare.is_empty()),
                ("--compare-top", view.compare_top.is_some()),
                ("--vcd", view.vcd.is_some()),
                ("--spice", view.spice.is_some()),
            ]),
            not_verilog(file),
        )?;
        if !is_def(file) {
            let why = format_args!("to the layout {}: only a DEF reads LEF", file.display());
            reject([("--lef", !view.load.lef.is_empty())], why)?;
        }
        let file = file.to_path_buf();
        let files = once(file.as_path()).chain(view.load.lef.iter().map(PathBuf::as_path));
        let bytes = input_bytes(files);
        let ViewArgs {
            load,
            surface,
            sta,
            spef,
            activity,
            ..
        } = view;
        let sidecars = sidecar_plan(sta, spef, None, None, None, activity);
        let pdk = PdkArgs {
            lef: load.lef,
            ..PdkArgs::default()
        };
        let loaded = load_for_viewer(bytes, bytes, surface_arg(surface), true, move || {
            load_layout(&file, &pdk, load.top.as_deref(), true)
        })?;
        let Some((phys, screen)) = loaded else {
            return Ok(());
        };
        let opts = ViewerOptions::default();
        return tui::run_layout_with_sidecars(phys, None, screen, opts, sidecars);
    }
    if view.compare.is_empty() {
        reject(
            [("--compare-top", view.compare_top.is_some())],
            "without --compare naming the gate-level netlist",
        )?;
    }
    if view.compare.iter().any(|p| is_layout(p)) {
        bail!(
            "--compare takes a Verilog or Yosys JSON netlist, not a physical layout (use `sililand layout <FILE> --rtl <RTL>`)"
        );
    }
    let json = |p: &PathBuf| effective_extension(p).is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if view.compare.len() > 1 && view.compare.iter().any(json) {
        bail!("--compare accepts a single Yosys JSON netlist file (cannot mix with other files)");
    }
    // `yosys` (whose own output shows) runs before the spinner, which counts
    // only the files sililand reads.
    let early = view.load.yosys.then(|| load_rtl(&view)).transpose()?;
    let bytes = rtl_bytes(&view);
    // `--watch` reloads through the same inputs on the main thread.
    let (config, surface, watch) = (view.load.clone(), surface_arg(view.surface), view.watch);
    let mut opts = ViewerOptions {
        show_pg: view.show_pg,
        ..ViewerOptions::default()
    };
    let sidecars = sidecar_plan(
        std::mem::take(&mut view.sta),
        view.spef.take(),
        view.spice.take(),
        None,
        view.vcd.take(),
        std::mem::take(&mut view.activity),
    );
    let loaded = load_for_viewer(bytes, bytes, surface, false, move || match early {
        Some(rtl) => Ok(rtl),
        None => load_rtl(&view),
    })?;
    let Some(((design, sim_meta, compare), screen)) = loaded else {
        return Ok(());
    };
    let deferred = warnings_for(&design, &screen);
    let compare_sim_meta = match compare {
        Some((gate, top, meta)) => {
            opts.compare = Some((gate, top));
            meta
        }
        None => SimMetadata::default(),
    };
    let meta = (sim_meta, compare_sim_meta);
    let result = tui::run_with_sidecars(design, &config, screen, watch, opts, meta, sidecars);
    deferred.iter().for_each(|w| eprintln!("{w}"));
    result
}

/// Runs `load` in place when the files it reads are known to total less
/// than [`tui::ASYNC_LOAD_MIN_BYTES`] (`threshold_bytes`), else behind the
/// loading spinner, which shows the share read of `expected_bytes`, what the
/// load is expected to read: an estimate, as a load may read a file again or
/// read files it finds itself. Either way the terminal is probed once for the
/// viewer, before the spinner takes it. `None` when the spinner was cancelled.
fn load_for_viewer<T: Send + 'static>(
    threshold_bytes: Option<u64>,
    expected_bytes: Option<u64>,
    surface: SurfaceArg,
    layout: bool,
    load: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<Option<(T, tui::Screen)>> {
    if threshold_bytes.is_some_and(|b| b < tui::ASYNC_LOAD_MIN_BYTES) {
        let loaded = load()?;
        return Ok(Some((loaded, tui::Screen::probe(surface, layout)?)));
    }
    let mut screen = tui::Screen::probe(surface, layout)?;
    match screen.load_with_spinner("Loading design", expected_bytes, load) {
        LoadOutcome::Cancelled => Ok(None),
        LoadOutcome::Ready(loaded) => Ok(Some((loaded?, screen))),
    }
}

/// The files `open` reads before the schematic shows: the RTL, `--compare`
/// and `--lib`, none when Yosys read them first. The analysis files come after.
fn rtl_bytes(view: &ViewArgs) -> Option<u64> {
    let rtl = (view.load.paths.iter())
        .chain(&view.compare)
        .chain(&view.load.lib)
        .chain(&view.load.lef);
    input_bytes(rtl.filter(|_| !view.load.yosys).map(PathBuf::as_path))
}

/// The analysis files a viewer reads once it shows.
fn sidecar_plan(
    sta: StaArgs,
    spef: Option<PathBuf>,
    spice: Option<PathBuf>,
    drc: Option<PathBuf>,
    vcd: Option<PathBuf>,
    activity: ActivityArgs,
) -> tui::SidecarPlan {
    tui::SidecarPlan {
        timing: sta.timing,
        sdc: sta.sdc,
        sdf: sta.sdf,
        spef,
        spice,
        drc,
        vcd,
        saif: activity.saif,
        power: activity.power,
    }
}

/// The bytes of the input files, for the spinner: a directory's are those of
/// the Verilog files under it, found once; no decompression. `None` when a
/// size cannot be read or the total does not fit.
fn input_bytes<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Option<u64> {
    let mut total = 0u64;
    for path in paths {
        let files = match path.is_dir() {
            true => collect_files(&[path.to_path_buf()]).ok()?,
            false => vec![path.to_path_buf()],
        };
        for file in files {
            total = total.checked_add(std::fs::metadata(file).ok()?.len())?;
        }
    }
    Some(total)
}

/// The design with its sandbox metadata, and the `--compare` netlist with its
/// top and metadata, read in that order.
type Rtl = (Design, SimMetadata, Option<(Design, ModuleId, SimMetadata)>);

fn load_rtl(view: &ViewArgs) -> Result<Rtl> {
    // One read of `--lef` serves the RTL and the `--compare` netlist.
    let lef = (!view.load.lef.is_empty())
        .then(|| load_lef(&view.load.lef))
        .transpose()?;
    let (design, meta) = view.load.load_with_sim_meta_and_lef(lef.as_ref())?;
    let compare = match view.compare.is_empty() {
        true => None,
        false => Some(load_compare(view, &design, &meta, lef.as_ref())?),
    };
    Ok((design, meta, compare))
}

/// The `--compare` netlist, read with the RTL's `-I`, `-D` and the `--lib`
/// cells the RTL was read with (shared, not read again), and its top:
/// `--compare-top`, else its design module named like the RTL top, else its
/// first top. Any parse diagnostic fails it.
fn load_compare(
    view: &ViewArgs,
    rtl: &Design,
    rtl_meta: &SimMetadata,
    lef: Option<&LefLibrary>,
) -> Result<(Design, ModuleId, SimMetadata)> {
    let mut meta = SimMetadata {
        seq_cells: rtl_meta.seq_cells.clone(),
        ..SimMetadata::default()
    };
    let lib = rtl.cell_lib.clone();
    let top = view.compare_top.as_deref();
    let json = |p: &Path| effective_extension(p).is_some_and(|e| e.eq_ignore_ascii_case("json"));
    let mut gate = match view.compare.as_slice() {
        [path] if json(path) => {
            let mut gate = parse_yosys_json_with_sim_meta(path, top, &mut meta)?;
            if let Some(lib) = lib {
                gate.apply_cell_library(lib);
            }
            gate
        }
        paths => {
            let opts = ParseOptions {
                paths: paths.to_vec(),
                include_dirs: view.load.include_dirs.clone(),
                defines: view.load.defines.clone(),
                top: view.compare_top.clone(),
            };
            parse_verilog_with_sim_meta(&opts, lib, &mut meta)?
        }
    };
    tui::apply_pin_hints(&mut gate, lef, view.load.infer_pins);
    if let Some(d) = gate.diagnostics.first() {
        bail!(
            "--compare netlist has {} parse diagnostics: {}",
            gate.diagnostics.len(),
            tui::describe(d)
        );
    }
    let rtl_top = rtl.primary_top().map(|m| &rtl.module(m).name);
    let named = (gate.modules.iter())
        .find(|m| !m.kind.is_leaf() && Some(&m.name) == rtl_top)
        .map(|m| m.id)
        .filter(|_| view.compare_top.is_none());
    let top = named
        .or_else(|| gate.primary_top())
        .context("the --compare netlist has no module")?;
    Ok((gate, top, meta))
}

fn open_layout(args: LayoutArgs) -> Result<()> {
    let LayoutArgs {
        file,
        rtl,
        top,
        pdk,
        sta,
        spef,
        drc,
        vcd,
        spice,
        activity,
        surface,
    } = args;
    if !is_layout(&file) {
        bail!(
            "{0} is not a layout: `sililand layout` opens GDSII (.gds, .gds2, .gdsii), OASIS (.oas, .oasis) or DEF (.def) files; open Verilog or a Yosys netlist with `sililand {0}`",
            file.display()
        );
    }
    if rtl.rtl.is_empty() {
        reject(
            rtl.given()
                .into_iter()
                .chain([("--vcd", vcd.is_some()), ("--spice", spice.is_some())]),
            "without --rtl naming the RTL to show beside the layout",
        )?;
    }
    let show_pg = rtl.show_pg;
    let config = (!rtl.rtl.is_empty()).then(|| rtl.config(rtl.rtl.clone(), rtl.rtl_top.clone()));
    // A DEF reads `--lef` for its cells, the RTL for its pins: read once.
    let def = is_def(&file);
    let reads_lef = !pdk.lef.is_empty() && (def || config.is_some());
    // `yosys` (whose own output shows) runs before the spinner, which counts
    // only the files sililand reads.
    let early = match config.as_ref().filter(|c| c.yosys) {
        Some(c) => {
            let lef = reads_lef.then(|| load_lef(&pdk.lef)).transpose()?;
            Some((c.load_with_lef(lef.as_ref())?, lef))
        }
        None => None,
    };
    let files = [Some(&file), pdk.layer_map.as_ref()];
    let files =
        (files.into_iter().flatten()).chain(rtl.rtl.iter().chain(&rtl.lib).filter(|_| !rtl.yosys));
    let bytes = input_bytes(files.map(PathBuf::as_path));
    let lef = input_bytes(pdk.lef.iter().map(PathBuf::as_path));
    let all = bytes.zip(lef).and_then(|(b, l)| b.checked_add(l));
    let expected = if reads_lef && early.is_none() {
        all
    } else {
        bytes
    };
    let sidecars = sidecar_plan(sta, spef, spice, drc, vcd, activity);
    let loaded = load_for_viewer(all, expected, surface_arg(surface), true, move || {
        let (early, lef) = match early {
            Some((design, lef)) => (Some(design), lef),
            None => (None, reads_lef.then(|| load_lef(&pdk.lef)).transpose()?),
        };
        let phys = load_layout_with(&file, &pdk, lef.as_ref(), top.as_deref(), true)?;
        let design = match early {
            Some(design) => Some(design),
            None => (config.as_ref())
                .map(|c| c.load_with_lef(lef.as_ref()))
                .transpose()?,
        };
        let rtl = match design {
            Some(design) => {
                let top = design
                    .primary_top()
                    .context("the RTL has no module to cross-probe")?;
                let xprobe = CrossProbeMap::build(&design, top, &phys);
                Some((design, xprobe))
            }
            None => None,
        };
        Ok((phys, rtl))
    })?;
    let Some(((phys, rtl), screen)) = loaded else {
        return Ok(());
    };
    let deferred = match &rtl {
        Some((design, _)) => warnings_for(design, &screen),
        None => Vec::new(),
    };
    let opts = ViewerOptions {
        show_pg,
        ..ViewerOptions::default()
    };
    let result = tui::run_layout_with_sidecars(phys, rtl, screen, opts, sidecars);
    deferred.iter().for_each(|w| eprintln!("{w}"));
    result
}

/// Starts the flow on its inputs, beside the RTL named by `--rtl` or given
/// as the Verilog inputs.
fn open_flow(args: FlowArgs) -> Result<()> {
    let surface = surface_arg(args.surface);
    let show_pg = args.rtl.show_pg;
    let (config, design) = flow_setup(args)?;
    tui::run_flow_with_options(
        config,
        design,
        surface,
        ViewerOptions {
            show_pg,
            ..ViewerOptions::default()
        },
    )
}

/// The flow's config and the design shown beside it. Verilog inputs, each
/// directory expanded once, are LibreLane's sources and, without `--rtl`, the
/// Split view's; parsed for the tool's top, they also give its `DESIGN_NAME`.
fn flow_setup(args: FlowArgs) -> Result<(FlowConfig, Option<Design>)> {
    let FlowArgs {
        inputs,
        tool,
        run_dir,
        top,
        rtl,
        pdk,
        surface: _,
        extra_args,
    } = args;
    let input = FlowInput::classify(&inputs)?;
    let tool = match tool {
        ToolArg::Auto => input.tool(),
        ToolArg::Librelane => FlowTool::LibreLane,
        ToolArg::Openroad => FlowTool::OpenRoad,
        ToolArg::FcShell => FlowTool::FcShell,
        ToolArg::Icc2Shell => FlowTool::Icc2Shell,
        ToolArg::DcShell => FlowTool::DcShell,
    };
    let sources = match input {
        FlowInput::Rtl(files) => Some(files),
        FlowInput::Tcl(_) | FlowInput::Config(_) => None,
    };
    let shows_sources = sources.is_some() && rtl.rtl.is_empty();
    let split_top = match (sources.is_some(), rtl.rtl.is_empty()) {
        (true, true) => rtl.rtl_top.clone().or_else(|| top.clone()),
        (true, false) => rtl.rtl_top.clone(),
        // A config or script names the tool's own design, so `--top` picks
        // only the Split view's.
        (false, true) => {
            reject(
                once(("--top", top.is_some())).chain(rtl.given()),
                format_args!(
                    "to {} without --rtl: the config or script names its own design and sources",
                    inputs[0].display()
                ),
            )?;
            None
        }
        (false, false) => match (&top, &rtl.rtl_top) {
            (Some(a), Some(b)) if a != b => bail!(
                "--top {a} and --rtl-top {b} both pick the Split view's top module, as {} names the tool's own; give one of them",
                inputs[0].display()
            ),
            _ => rtl.rtl_top.clone().or_else(|| top.clone()),
        },
    };
    let shown = match &sources {
        Some(files) if shows_sources => files.clone(),
        _ => rtl.rtl.clone(),
    };
    let design = (!shown.is_empty())
        .then(|| rtl.load(shown, split_top))
        .transpose()?;
    let tool_top = match &sources {
        Some(_) => top.or_else(|| {
            let d = design
                .as_ref()
                .filter(|_| shows_sources && rtl.rtl_top.is_none())?;
            Some(d.module(d.primary_top()?).name.to_string())
        }),
        None => None,
    };
    let librelane_pdk = (tool == FlowTool::LibreLane)
        .then(|| pdk.pdk.and_then(PdkArg::librelane_name).map(str::to_string))
        .flatten();
    let config = FlowConfig {
        tool,
        inputs: sources.unwrap_or(inputs),
        top: tool_top,
        include_dirs: rtl.include_dirs,
        defines: rtl.defines,
        run_dir,
        layer_stack: pdk.layer_stack()?,
        pdk: pdk.preset(),
        librelane_pdk,
        lef: pdk.lef,
        extra_args,
        path_env: None,
    };
    Ok((config, design))
}

/// `X0,Y0,X1,Y1` of `export --cross-section`: two distinct chip points of
/// four finite numbers.
fn parse_cut_line(s: &str) -> Result<(Point, Point), String> {
    let nums: Vec<f64> = (s.split(','))
        .map(|n| n.trim().parse().map_err(|e| format!("`{n}`: {e}")))
        .collect::<Result<_, _>>()?;
    let &[x0, y0, x1, y1] = nums.as_slice() else {
        return Err(format!("expected X0,Y0,X1,Y1, got {} numbers", nums.len()));
    };
    if !nums.iter().all(|n| n.is_finite()) {
        return Err("the coordinates must be finite numbers".into());
    }
    if (x1 - x0).hypot(y1 - y0) < 1e-9 {
        return Err("the two points of the cut line are the same".into());
    }
    Ok((Point::new(x0, y0), Point::new(x1, y1)))
}

/// Fails on the given `options` (name, given), saying they do not apply
/// `why`; checked before anything is read or written.
fn reject<'a>(options: impl IntoIterator<Item = (&'a str, bool)>, why: impl Display) -> Result<()> {
    let given: Vec<&str> = options
        .into_iter()
        .filter_map(|(name, on)| on.then_some(name))
        .collect();
    match given.as_slice() {
        [] => Ok(()),
        [one] => bail!("{one} does not apply {why}"),
        many => bail!("{} do not apply {why}", many.join(", ")),
    }
}

/// The options of `load` that only Verilog reads, and whether each was given.
fn verilog_options(load: &LoadConfig) -> [(&'static str, bool); 5] {
    [
        ("-I", !load.include_dirs.is_empty()),
        ("-D", !load.defines.is_empty()),
        ("--yosys", load.yosys),
        ("--lib", !load.lib.is_empty()),
        ("--infer-pins", load.infer_pins),
    ]
}

fn not_verilog(file: &Path) -> String {
    format!(
        "to the layout {}, which is read as GDSII/DEF/OASIS, not Verilog",
        file.display()
    )
}

/// A GDSII (`.gds`, `.gds2`, `.gdsii`), OASIS (`.oas`, `.oasis`) or DEF file, by
/// extension in any case, optionally under one `.gz`.
fn is_layout(path: &Path) -> bool {
    effective_extension(path).is_some_and(|e| {
        ["gds", "gds2", "gdsii", "oas", "oasis", "def"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    })
}

fn is_def(path: &Path) -> bool {
    effective_extension(path).is_some_and(|e| e.eq_ignore_ascii_case("def"))
}

/// The single GDSII, OASIS or DEF input, opened as a physical layout.
fn layout_file(load: &LoadConfig) -> Option<&Path> {
    match load.paths.as_slice() {
        [path] if is_layout(path) => Some(path),
        _ => None,
    }
}

/// Reads a DEF layout with its LEF libraries, an OASIS layout, or a GDSII layout;
/// `index` builds the spatial indices that viewport queries need.
fn load_layout(
    file: &Path,
    pdk: &PdkArgs,
    top: Option<&str>,
    index: bool,
) -> Result<PhysicalLayout> {
    let lef = (is_def(file) && !pdk.lef.is_empty())
        .then(|| load_lef(&pdk.lef))
        .transpose()?;
    load_layout_with(file, pdk, lef.as_ref(), top, index)
}

/// [`load_layout`] with the LEF of `pdk` already read as `lib`.
fn load_layout_with(
    file: &Path,
    pdk: &PdkArgs,
    lib: Option<&LefLibrary>,
    top: Option<&str>,
    index: bool,
) -> Result<PhysicalLayout> {
    let stack = pdk.layer_stack()?;
    let pdk = pdk.preset();
    let ext = effective_extension(file);
    if is_def(file) {
        match (stack.as_ref(), index) {
            (Some(s), true) => load_def_with_stack(file, lib, s),
            (Some(s), false) => load_def_unindexed_with_stack(file, lib, s),
            (None, true) => load_def(file, lib, pdk),
            (None, false) => load_def_unindexed(file, lib, pdk),
        }
    } else if ext.is_some_and(|e| e.eq_ignore_ascii_case("oas") || e.eq_ignore_ascii_case("oasis"))
    {
        match (stack.as_ref(), index) {
            (Some(s), true) => load_oasis_with_stack(file, top, s),
            (Some(s), false) => load_oasis_unindexed_with_stack(file, top, s),
            (None, true) => load_oasis(file, top, pdk),
            (None, false) => load_oasis_unindexed(file, top, pdk),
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

/// The first of the paths with the worst slack, which the viewer shows first.
fn worst_path(timing: Option<&TimingReport>) -> usize {
    let paths = timing.map_or(&[][..], |t| &t.paths[..]);
    (paths.iter().enumerate())
        .min_by(|a, b| a.1.slack_ns.total_cmp(&b.1.slack_ns))
        .map_or(0, |(i, _)| i)
}

/// A file's name for findings: its last component.
fn display_name(p: &Path) -> std::borrow::Cow<'_, str> {
    p.file_name().unwrap_or(p.as_os_str()).to_string_lossy()
}

/// The 0-based report index of the 1-based `--path`, else of the worst path.
fn chosen_path(path: Option<usize>, timing: Option<&TimingReport>) -> Result<usize> {
    match (path, timing) {
        (Some(n), Some(t)) if !(1..=t.paths.len()).contains(&n) => {
            bail!("--path {n}: expected 1 to {}", t.paths.len())
        }
        (Some(n), Some(_)) => Ok(n - 1),
        _ => Ok(worst_path(timing)),
    }
}

/// Says once when the exported path has stages naming nothing in the design.
fn warn_unmapped_stages(sta: &StaArgs, s: &OverlaySummary, number: Option<usize>) {
    let Some(path) = sta
        .timing
        .as_deref()
        .filter(|_| s.matched_stages < s.total_stages)
    else {
        return;
    };
    let which = number.map_or("the worst path".into(), |n| format!("path {n}"));
    eprintln!(
        "warning: {}: {} of {} stages of {which} match nothing in the design",
        path.display(),
        s.total_stages - s.matched_stages,
        s.total_stages
    );
}

/// Says once why a `--power` report painted no instance.
fn warn_unpainted_power(activity: &ActivityArgs, map: &ActivityMap, painted: usize) {
    let Some(path) = activity.power.as_deref().filter(|_| painted == 0) else {
        return;
    };
    let path = path.display();
    match map.summary.total_w {
        Some(w) if map.cell_power_w.is_empty() => eprintln!(
            "warning: {path}: design total {w:e} W only (an OpenSTA group summary?); no per-instance rows to paint"
        ),
        _ => eprintln!("warning: {path}: 0 visible instances matched the report's rows"),
    }
}

/// `sililand query`: exit 1 when its `--cone` or `--info` object is not
/// there, 2 on any other error; each said on stderr.
fn run_query(args: QueryArgs) -> ExitCode {
    match query_design(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            let missing = matches!(err.downcast_ref(), Some(QueryError::NotFound(_)));
            ExitCode::from(if missing { 1 } else { 2 })
        }
    }
}

/// Reads the design without a spinner, so stdout holds the answer alone.
fn query_design(args: QueryArgs) -> Result<()> {
    if args.cone.is_none() {
        reject(args.cone_filter.given(), "without --cone")?;
    }
    if args.load.paths.iter().any(|p| is_layout(p)) {
        bail!("query reads RTL or a netlist, not a GDSII, DEF or OASIS layout");
    }
    let deck = args
        .spice_cut
        .as_deref()
        .map(spice::load_spice)
        .transpose()?;
    let spef = args.spef.as_deref().map(load_spef).transpose()?;
    let timing = args.timing.as_deref().map(load_timing).transpose()?;
    let index = chosen_path(args.path, timing.as_ref())?;
    let query = match (&args.cone, &args.search, &args.info, &deck) {
        (Some(name), ..) => Query::Cone(name, args.cone_filter.dir(), args.cone_filter.options()),
        (_, Some(pattern), ..) => Query::Search(pattern, (args.limit > 0).then_some(args.limit)),
        (_, _, Some(name), _) => Query::Info(name),
        (.., Some(deck)) => Query::SpiceCut {
            deck,
            spef: spef.as_ref(),
            path: (timing.as_ref().and_then(|t| t.paths.get(index))).map(|p| (index + 1, p)),
            cap_tol: args.cap_tol.unwrap_or(0.15),
        },
        _ => Query::Stats,
    };
    let load = LoadConfig {
        lef: args.lef,
        ..args.load
    };
    let design = load_design(&load)?;
    let top = design
        .primary_top()
        .context("the design has no module to query")?;
    let answer = query::run(&design, top, query, matches!(args.format, FormatArg::Json))?;
    let mut out = std::io::stdout().lock();
    (out.write_all(answer.as_bytes()).and_then(|()| out.flush())).context("cannot write to stdout")
}

fn load_design(config: &LoadConfig) -> Result<Design> {
    let design = config.load()?;
    warn_diagnostics(&design);
    Ok(design)
}

/// The `export --vcd` dump: a file is read twice, its header to match
/// `top` and then only the changes of the signals matched (every
/// declaration and timestamp kept); a stream that cannot be read again is
/// read whole.
fn load_export_vcd(path: &Path, design: &Design, top: ModuleId) -> Result<VcdData> {
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return load_vcd(path);
    }
    let header = load_vcd_header(path)?;
    let root = HierarchyPath::default();
    let link = VcdDesignLink::match_module(header.data(), design, top, &root);
    let keep: Vec<_> = link.matched.iter().map(|m| m.series).collect();
    load_vcd_filtered(path, &header, &keep)
}

/// Prints the design's parse diagnostics as warnings, outside the viewer.
fn warn_diagnostics(design: &Design) {
    for d in &design.diagnostics {
        eprintln!("warning: {}", tui::describe(d));
    }
}

/// [`warn_diagnostics`] now, or, while `screen` holds the terminal a
/// loading card kept for the viewer, the same lines to print once the viewer
/// gives it back.
fn warnings_for(design: &Design, screen: &tui::Screen) -> Vec<String> {
    if !screen.holds_terminal() {
        warn_diagnostics(design);
        return Vec::new();
    }
    let lines = design.diagnostics.iter();
    lines
        .map(|d| format!("warning: {}", tui::describe(d)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sililand::vcd::SignalSeriesId;

    #[test]
    fn cli_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn export_vcd_reads_only_the_top_s_changes_and_draws_the_same_values() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let config = LoadConfig {
            paths: vec![root.join("fixtures/verilog/02_alu_hier.v")],
            ..LoadConfig::default()
        };
        let design = load_design(&config).unwrap();
        let top = design.primary_top().unwrap();
        let path = root.join("fixtures/synopsys/alu_sim.vcd");
        let full = load_vcd(&path).unwrap();
        let kept = load_export_vcd(&path, &design, top).unwrap();
        let here = HierarchyPath::default();
        let link = VcdDesignLink::match_module(&full, &design, top, &here);
        assert_eq!(
            VcdDesignLink::match_module(&kept, &design, top, &here),
            link
        );
        assert_eq!(kept.timestamps(), full.timestamps());
        assert_eq!(kept.signals(), full.signals());
        let mut dropped = 0;
        for i in 0..full.series_count() {
            let id = SignalSeriesId(i as u32);
            if link.matched.iter().any(|m| m.series == id) {
                assert!(kept.changes(id).eq(full.changes(id)), "{i}");
            } else {
                dropped += full.changes(id).len();
                assert_eq!(kept.changes(id).len(), 0, "{i}");
            }
        }
        assert!(dropped > 0, "the dump has changes outside alu_top");
        for &t in full.timestamps() {
            let scene = |vcd: &VcdData| {
                let mut scene = schematic::layout_module(&design, top);
                apply_vcd_to_schematic(&mut scene, &design, top, &here, vcd, t, true);
                scene
            };
            assert_eq!(scene(&kept), scene(&full), "#{t}");
        }
    }

    #[test]
    fn viewers_read_the_sta_files_once_shown_and_export_reads_them_first() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/synopsys");
        let sta = StaArgs {
            timing: Some(root.join("alu_cts_timing.rpt")),
            sdc: Some(root.join("alu.sdc")),
            sdf: None,
        };
        let export = sta.bundle().unwrap().unwrap();
        assert!(export.timing.is_some() && export.sdc.is_some());
        assert!(StaArgs::default().bundle().unwrap().is_none());
        // The viewer's worker reads the timing with its clock latencies.
        let plan = sidecar_plan(sta.clone(), None, None, None, None, ActivityArgs::default());
        assert_eq!(
            (plan.timing, plan.sdc, plan.sdf),
            (sta.timing, sta.sdc, None)
        );
    }

    #[test]
    fn viewer_bytes_count_the_design_and_not_the_analysis_files() {
        let dir = std::env::temp_dir().join(format!("sililand_g4a_bytes_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, len: usize| {
            let path = dir.join(name);
            std::fs::write(&path, "x".repeat(len)).unwrap();
            path.to_str().unwrap().to_owned()
        };
        let (rtl, gate, lib, side) = (
            file("a.v", 10),
            file("g.v", 20),
            file("c.lib", 40),
            file("big", 1000),
        );
        let mut args = vec![
            "sililand",
            "schematic",
            &rtl,
            "--compare",
            &gate,
            "--lib",
            &lib,
        ];
        for flag in [
            "--timing", "--sdc", "--sdf", "--spef", "--spice", "--vcd", "--saif", "--power",
        ] {
            args.extend([flag, &side]);
        }
        let mut view = match Cli::try_parse_from(&args).unwrap().command {
            Some(Command::Schematic(view)) => view,
            other => panic!("not a schematic command: {other:?}"),
        };
        let bytes = rtl_bytes(&view);
        view.load.yosys = true;
        let yosys = rtl_bytes(&view);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(bytes, Some(70));
        assert_eq!(yosys, Some(0));
    }

    #[test]
    fn input_bytes_count_the_verilog_found_under_a_directory() {
        let dir = std::env::temp_dir().join(format!("sililand_f5b_bytes_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub/deeper")).unwrap();
        std::fs::write(dir.join("a.v"), "module a; endmodule\n").unwrap();
        std::fs::write(dir.join("sub/deeper/b.sv"), "module b; endmodule\n").unwrap();
        std::fs::write(dir.join("sub/notes.txt"), "not a source").unwrap();
        let file = dir.join("a.v");
        let bytes = input_bytes([dir.as_path(), file.as_path()]);
        let missing = input_bytes([dir.join("gone.v").as_path()]);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(bytes, Some(60));
        assert_eq!(missing, None);
    }

    #[test]
    fn compare_shares_the_cells_the_rtl_was_read_with() {
        let root = env!("CARGO_MANIFEST_DIR");
        let lib = format!("{root}/fixtures/synopsys/mini_stdcell.lib");
        let rtl = format!("{root}/fixtures/verilog/02_alu_hier.v");
        for gate in ["synopsys/alu_syn.vg", "yosys/01_alu_gates.json"] {
            let gate = format!("{root}/fixtures/{gate}");
            let args = [
                "sililand",
                "schematic",
                &rtl,
                "--compare",
                &gate,
                "--lib",
                &lib,
            ];
            let view = match Cli::try_parse_from(args).unwrap().command {
                Some(Command::Schematic(view)) => view,
                other => panic!("not a schematic command: {other:?}"),
            };
            let (design, _, compare) = load_rtl(&view).unwrap();
            let (netlist, _, _) = compare.expect("a gate netlist");
            let (a, b) = (design.cell_lib.unwrap(), netlist.cell_lib.unwrap());
            assert!(std::sync::Arc::ptr_eq(&a, &b), "{gate}");
        }
    }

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
        let map = format!("{root}/crates/sililand-phys/src/presets/sg13g2.toml");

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

    #[test]
    fn flow_directory_expands_once_for_the_tool_and_the_split_view() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/03_uart_multi");
        let inc = dir.join("inc");
        let (s, i) = (dir.to_str().unwrap(), inc.to_str().unwrap());
        let (config, design) = flow_setup(flow_args(&[
            "sililand",
            "flow",
            s,
            "-I",
            i,
            "-D",
            "USE_PARITY",
        ]))
        .unwrap();
        let files: Vec<PathBuf> = ["uart_rx.v", "uart_top.v", "uart_tx.v"]
            .iter()
            .map(|f| dir.join(f))
            .collect();
        assert_eq!(config.inputs, files);
        assert_eq!(config.include_dirs, [inc]);
        assert_eq!(config.defines, [("USE_PARITY".to_string(), None)]);
        let design = design.unwrap();
        let mut shown: Vec<PathBuf> = design
            .modules
            .iter()
            .filter_map(|m| Some(m.source_span.as_ref()?.file.to_path_buf()))
            .collect();
        shown.sort();
        shown.dedup();
        assert_eq!(shown, files);
        let top = &design.module(design.primary_top().unwrap()).name;
        assert_eq!(
            (config.top.as_deref(), top.as_str()),
            (Some("uart_top"), "uart_top")
        );
    }

    #[test]
    fn flow_rtl_top_and_a_config_top_pick_only_the_split_view() {
        let root = env!("CARGO_MANIFEST_DIR");
        let v = format!("{root}/fixtures/verilog/02_alu_hier.v");
        let cfg = format!("{root}/missing-config.json");
        let top_of = |d: Option<Design>| {
            let d = d.unwrap();
            d.module(d.primary_top().unwrap()).name.to_string()
        };

        // --rtl-top alone leaves LibreLane its own top (alu_top, inferred at start).
        let (config, design) = flow_setup(flow_args(&[
            "sililand",
            "flow",
            &v,
            "--rtl-top",
            "alu_core",
        ]))
        .unwrap();
        assert_eq!((config.top, top_of(design).as_str()), (None, "alu_core"));

        // Beside a config, --top shows that module; the config names the tool's.
        let (config, design) = flow_setup(flow_args(&[
            "sililand", "flow", &cfg, "--rtl", &v, "--top", "alu_core",
        ]))
        .unwrap();
        assert_eq!((config.top, top_of(design).as_str()), (None, "alu_core"));
        let err = flow_setup(flow_args(&[
            "sililand",
            "flow",
            &cfg,
            "--rtl",
            &v,
            "--top",
            "alu_core",
            "--rtl-top",
            "alu_top",
        ]))
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("--top alu_core and --rtl-top alu_top"),
            "{err}"
        );
    }
}
