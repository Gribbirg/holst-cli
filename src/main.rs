use std::io;

use anyhow::Context;
use clap::Parser;
use tracing::Level;

use holst_cli_app::{cli::Cli, run};

fn main() -> anyhow::Result<()> {
    let args = Cli::parse();
    if !args.quiet {
        let level = if args.verbose {
            Level::DEBUG
        } else {
            Level::INFO
        };
        tracing_subscriber::fmt()
            .with_writer(io::stderr)
            .without_time()
            .with_target(false)
            .with_ansi(false)
            .with_max_level(level)
            .init();
    }
    run(args, io::stdout().lock()).context("command failed")
}
