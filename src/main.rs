mod app;
mod export;
mod scan;
mod ui;

use clap::Parser;
use std::path::PathBuf;

/// Find duplicate files across the given paths.
#[derive(Parser)]
struct Args {
    /// Paths to scan recursively for duplicates.
    #[arg(required = true)]
    paths: Vec<String>,
    /// Where to write the duplicates JSON report.
    #[arg(long, default_value = "duplicates.json")]
    output: PathBuf,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let paths = args.paths.iter().map(PathBuf::from).collect();
    app::run(paths, args.output)?;
    Ok(())
}
