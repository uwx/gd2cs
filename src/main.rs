use clap::{Parser, Subcommand};
use gd2cs::{Options, convert};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(version, about = "Converts Godot 4 GDScript projects to C#")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Convert a project directory or a single .gd file
    Convert {
        /// Directory containing project.godot, or a .gd file
        input: PathBuf,
        /// Output directory; must be empty unless --force
        #[arg(short, long)]
        output: PathBuf,
        /// Leave unannotated declarations untyped (implies --no-lower)
        #[arg(long)]
        no_infer_types: bool,
        /// Keep every array and dictionary a Godot collection
        #[arg(long)]
        no_lower: bool,
        /// Also rename members referenced by scenes and resources, rewriting the references
        #[arg(long)]
        rename_referenced: bool,
        /// Overwrite files in a non-empty output directory
        #[arg(long)]
        force: bool,
        /// Write GDScript int as C# int (32-bit) instead of long
        #[arg(long)]
        int32: bool,
    },
}

fn main() -> ExitCode {
    let Command::Convert { input, output, no_infer_types, no_lower, rename_referenced, force, int32 } = Cli::parse().command;
    let infer_types = !no_infer_types;
    let opts = Options { input, output, infer_types, lower: infer_types && !no_lower, rename_referenced, force, int32 };
    match convert(&opts) {
        Ok(report) => {
            for d in &report.diagnostics {
                eprintln!("{}:{}:{}: {} {}: {}", d.path, d.line, d.col, d.severity, d.code, d.message);
            }
            if report.has_errors() { ExitCode::from(1) } else { ExitCode::SUCCESS }
        }
        Err(e) => {
            eprintln!("gd2cs: {e:#}");
            ExitCode::from(2)
        }
    }
}
