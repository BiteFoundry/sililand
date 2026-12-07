use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::Design;
use sililand::render::SurfaceArg;
use sililand::schematic;
use sililand::tui::{self, LoadConfig};

#[derive(Debug, Parser)]
#[command(
    name = "sililand",
    version,
    about = "Terminal EDA schematic viewer",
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
    /// Export schematic to SVG
    Export {
        #[command(flatten)]
        load: LoadConfig,
        #[arg(short = 'o', long)]
        output: PathBuf,
        #[arg(long, value_enum, default_value_t = ThemeArg::Dark)]
        theme: ThemeArg,
    },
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
        }) => {
            let design = load_design(&load)?;
            let top = design.primary_top().expect("a parsed design has a module");
            let scene = schematic::layout_module(&design, top);
            let theme = match theme {
                ThemeArg::Dark => SvgTheme::Dark,
                ThemeArg::Light => SvgTheme::Light,
                ThemeArg::Plotter => SvgTheme::Plotter,
            };
            fs::write(&output, export_svg(&scene, theme))
                .with_context(|| format!("writing {}", output.display()))?;
            println!(
                "Exported {} to {} ({} items)",
                scene.title,
                output.display(),
                scene.items.len()
            );
            Ok(())
        }
        Some(Command::Schematic(view)) => open(view),
        None => open(cli.view),
    }
}

fn open(view: ViewArgs) -> Result<()> {
    let design = load_design(&view.load)?;
    tui::run(design, &view.load, view.surface, view.watch)
}

fn load_design(config: &LoadConfig) -> Result<Design> {
    let design = config.load()?;
    for d in &design.diagnostics {
        eprintln!("warning: {}", tui::describe(d));
    }
    Ok(design)
}
