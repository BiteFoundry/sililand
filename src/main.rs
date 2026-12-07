use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::Design;
use sililand::verilog::{ParseOptions, parse_verilog};
use sililand::{schematic, tui};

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

    /// Verilog/SystemVerilog files or directories to open
    #[arg(value_name = "PATH", required = true)]
    paths: Vec<PathBuf>,

    /// Top module name
    #[arg(long)]
    top: Option<String>,

    /// Include search directories
    #[arg(short = 'I', value_name = "DIR")]
    include_dirs: Vec<PathBuf>,

    /// Preprocessor macro definitions (NAME or NAME=VALUE)
    #[arg(short = 'D', value_name = "DEFINE", value_parser = parse_define)]
    defines: Vec<(String, Option<String>)>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Export schematic to SVG
    Export {
        #[arg(required = true, value_name = "PATH")]
        paths: Vec<PathBuf>,
        #[arg(short = 'o', long)]
        output: PathBuf,
        #[arg(long)]
        top: Option<String>,
        #[arg(short = 'I', value_name = "DIR")]
        include_dirs: Vec<PathBuf>,
        #[arg(short = 'D', value_name = "DEFINE", value_parser = parse_define)]
        defines: Vec<(String, Option<String>)>,
        #[arg(long, value_enum, default_value_t = ThemeArg::Dark)]
        theme: ThemeArg,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ThemeArg {
    Dark,
    Light,
}

fn parse_define(s: &str) -> Result<(String, Option<String>), String> {
    Ok(match s.split_once('=') {
        Some((name, value)) => (name.to_string(), Some(value.to_string())),
        None => (s.to_string(), None),
    })
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Export {
            paths,
            output,
            top,
            include_dirs,
            defines,
            theme,
        }) => {
            let design = parse(ParseOptions {
                paths,
                include_dirs,
                defines,
                top,
            })?;
            let top = design.primary_top().expect("a parsed design has a module");
            let scene = schematic::layout_module(&design, top);
            let theme = match theme {
                ThemeArg::Dark => SvgTheme::Dark,
                ThemeArg::Light => SvgTheme::Light,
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
        None => tui::run(parse(ParseOptions {
            paths: cli.paths,
            include_dirs: cli.include_dirs,
            defines: cli.defines,
            top: cli.top,
        })?),
    }
}

fn parse(opts: ParseOptions) -> Result<Design> {
    let design = parse_verilog(&opts)?;
    for d in &design.diagnostics {
        eprintln!("warning: {}", tui::describe(d));
    }
    Ok(design)
}
