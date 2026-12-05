//! Standalone native `rom` CLI binary entrypoint.

use std::io::Write as _;
use std::process::ExitCode;

use clap::Parser;
use rom_cli::{Cli, Commands, run_cli};

#[tokio::main]
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let exit_code = error.exit_code();
            let _ = error.print();
            return ExitCode::from(u8::try_from(exit_code).unwrap_or(2));
        }
    };

    init_tracing(cli.verbose, cli.json, &cli.command);

    let as_json = cli.json;
    match run_cli(cli).await {
        Ok(output) => {
            let rendered = output.render(as_json);
            if !rendered.is_empty() {
                let mut stdout = std::io::stdout().lock();
                let _ = stdout.write_all(rendered.as_bytes());
                if !rendered.ends_with('\n') {
                    let _ = stdout.write_all(b"\n");
                }
                let _ = stdout.flush();
            }
            ExitCode::from(u8::try_from(output.exit_code.clamp(0, 255)).unwrap_or(1))
        }
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "rom: {error:#}");
            ExitCode::from(1)
        }
    }
}

fn init_tracing(verbose: bool, json_mode: bool, command: &Option<Commands>) {
    // Keep stdout completely clean for JSON-RPC stdio bridging and `--json` output by always
    // directing tracing logs to stderr, and silencing routine logs during non-verbose commands.
    let is_stdio_bridge = matches!(
        command,
        Some(Commands::AcpMcpBridge(_) | Commands::AcpMcpCall(_))
    );
    let default_level = if verbose {
        "debug"
    } else if is_stdio_bridge || json_mode {
        "error"
    } else if matches!(
        command,
        None | Some(Commands::Start(_) | Commands::Serve(_))
    ) {
        "info"
    } else {
        "warn"
    };

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_level));

    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .try_init();
}
