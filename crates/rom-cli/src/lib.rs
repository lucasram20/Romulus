//! Native standalone `rom` / `romulus` CLI library (zero Node.js runtime, zero telemetry).

pub mod cli;
pub mod commands;
pub mod context;
pub mod output;

use std::ffi::OsString;

use clap::Parser;

pub use cli::{Cli, Commands};
pub use context::{
    ROMULUS_GITHUB_REPO, ROMULUS_ISSUES_URL, ROMULUS_RELEASES_URL, ROMULUS_REPO_URL,
    ResolvedCliConfig, build_pairing_url, parse_duration_seconds, parse_scope_args,
};
pub use output::CommandOutput;

/// Parses a [`Cli`] instance from an arbitrary argument iterator (ideal for offline CLI tests).
pub fn parse_cli_from<I, T>(args: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    Cli::try_parse_from(args)
}

/// Executes a parsed [`Cli`] command and returns its structured [`CommandOutput`].
pub async fn run_cli(cli: Cli) -> anyhow::Result<CommandOutput> {
    commands::dispatch(cli).await
}
