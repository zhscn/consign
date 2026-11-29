mod resolve;
mod transcript;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::io;

#[derive(Parser)]
#[command(about = "Connect work across agent sessions")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Resolve a conversation link.
    Resolve {
        url: String,
        /// Show original records.
        #[arg(long)]
        raw: bool,
    },
}

fn main() -> Result<()> {
    let Cli {
        command: Command::Resolve { url, raw },
    } = Cli::parse();
    let result = resolve::resolve(&url, raw)?;
    serde_json::to_writer_pretty(io::stdout().lock(), &result)?;
    println!();
    Ok(())
}
