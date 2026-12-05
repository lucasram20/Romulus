//! Command dispatch and implementations for every `rom` subcommand.

pub mod acp_mcp;
pub mod auth;
pub mod doctor;
pub mod environment;
pub mod feedback;
pub mod ops;
pub mod pair;
pub mod projects_threads;
pub mod server;
pub mod status_up;
pub mod trace;
pub mod workflows_themes;

use anyhow::Result;

use crate::cli::{Cli, Commands};
use crate::context::ResolvedCliConfig;
use crate::output::CommandOutput;

/// Dispatches a parsed [`Cli`] command to its handler.
pub async fn dispatch(cli: Cli) -> Result<CommandOutput> {
    let config = ResolvedCliConfig::from_cli(&cli);
    let root_server_args = cli.server;

    match cli.command {
        None => server::run(&config, &root_server_args, false).await,
        Some(Commands::Start(args)) => server::run(&config, &args, false).await,
        Some(Commands::Serve(args)) => server::run(&config, &args, true).await,
        Some(Commands::Auth(args)) => auth::run(&config, args),
        Some(Commands::Pair(args)) => pair::run(&config, args).await,
        Some(Commands::Environment(args)) => environment::run(&config, args).await,
        Some(Commands::AcpMcpBridge(args)) => acp_mcp::run_bridge(&config, args).await,
        Some(Commands::AcpMcpCall(args)) => acp_mcp::run_call(&config, args).await,
        Some(Commands::Status(args)) => status_up::run_status(&config, args).await,
        Some(Commands::Up(args)) => status_up::run_up(&config, args).await,
        Some(Commands::Project(args)) => projects_threads::run_project(&config, args),
        Some(Commands::Thread(args)) => projects_threads::run_thread(&config, args),
        Some(Commands::Workflow(args)) => workflows_themes::run_workflow(&config, args),
        Some(Commands::Theme(args)) => workflows_themes::run_theme(&config, args),
        Some(Commands::Trace(args)) => trace::run(&config, args),
        Some(Commands::Doctor(args)) => doctor::run(&config, args).await,
        Some(Commands::Policy(args)) => ops::run_policy(&config, args),
        Some(Commands::Triage(args)) => ops::run_triage(&config, args).await,
        Some(Commands::Browser(args)) => ops::run_browser(&config, args),
        Some(Commands::App(args)) => ops::run_app(&config, args),
        Some(Commands::Service(args)) => ops::run_service(&config, args).await,
        Some(Commands::Install(args)) => ops::run_install(&config, args),
        Some(Commands::Uninstall(args)) => ops::run_uninstall(&config, args),
        Some(Commands::Update(args)) => ops::run_update(&config, args).await,
        Some(Commands::Feedback(args)) => Ok(feedback::run(args)),
    }
}
