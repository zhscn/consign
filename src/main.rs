mod backlinks;
mod current;
mod resolve;
mod state;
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
    /// Refresh backlinks from one thread or a harness’s recent threads.
    Index { url: String },
    /// List references to a user input or a thread’s user inputs.
    Backlinks {
        url: String,
        /// Continue after this source input URL.
        #[arg(long)]
        after: Option<String>,
        /// Target input URL paired with --after for thread pagination.
        #[arg(long, requires = "after")]
        after_target: Option<String>,
    },
    /// Resolve a conversation link.
    Resolve {
        url: String,
        /// Show original records.
        #[arg(long)]
        raw: bool,
    },
    /// Get user input links for the current session.
    #[command(name = "self")]
    SelfSession {
        /// Native harness name.
        #[arg(long, requires = "session_id")]
        harness: Option<String>,
        /// Native session ID.
        #[arg(long, requires = "harness")]
        session_id: Option<String>,
        /// List this many recent inputs as JSON.
        #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
        recent: Option<u16>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Index { url } => {
            if let Some(report) = backlinks::refresh(&url)? {
                print_json(&report)?;
                anyhow::ensure!(
                    report.failed.is_empty(),
                    "{} thread(s) failed to refresh",
                    report.failed.len()
                );
            }
            Ok(())
        }
        Command::Backlinks {
            url,
            after,
            after_target,
        } => print_json(&backlinks::query(
            &url,
            after.as_deref(),
            after_target.as_deref(),
        )?),
        Command::Resolve { url, raw } => print_json(&resolve::resolve(&url, raw)?),
        Command::SelfSession {
            harness,
            session_id,
            recent,
        } => current::run(harness.zip(session_id), recent),
    }
}

fn print_json(value: &impl serde::Serialize) -> Result<()> {
    use std::io::Write;
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value)?;
    writeln!(stdout)?;
    Ok(())
}
