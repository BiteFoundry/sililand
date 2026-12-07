use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(name = "sililand", version, about = "Terminal EDA schematic viewer")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Verilog/SystemVerilog files or directories to open
    #[arg(value_name = "PATH")]
    paths: Vec<PathBuf>,

    /// Top module name
    #[arg(long)]
    top: Option<String>,

    /// Include search directories
    #[arg(short = 'I', value_name = "DIR")]
    include_dirs: Vec<PathBuf>,

    /// Preprocessor macro definitions (NAME or NAME=VALUE)
    #[arg(short = 'D', value_name = "DEFINE")]
    defines: Vec<String>,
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
        #[arg(short = 'D', value_name = "DEFINE")]
        defines: Vec<String>,
        #[arg(long, value_enum, default_value_t = ThemeArg::Dark)]
        theme: ThemeArg,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ThemeArg {
    Dark,
    Light,
}

fn main() -> Result<()> {
    let _cli = Cli::parse();
    Ok(())
}
