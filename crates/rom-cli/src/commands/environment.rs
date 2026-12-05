//! `rom environment` subcommands (`info`, `id`, `list`, `unlink`).

use std::sync::Arc;

use anyhow::{Context, Result};
use rom_runtime::peer::PeerLinkManager;
use serde_json::{Value, json};

use crate::cli::{EnvironmentArgs, EnvironmentCommand};
use crate::context::{LocalEnvironment, NetworkDiscovery, ResolvedCliConfig};
use crate::output::CommandOutput;

/// Executes `rom environment ...`.
pub async fn run(config: &ResolvedCliConfig, args: EnvironmentArgs) -> Result<CommandOutput> {
    match args.command {
        EnvironmentCommand::Info => info(config).await,
        EnvironmentCommand::Id => id(config),
        EnvironmentCommand::List => list_links(config),
        EnvironmentCommand::Unlink { environment_id } => unlink(config, &environment_id),
    }
}

async fn info(config: &ResolvedCliConfig) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    let discovery = NetworkDiscovery::collect().await;
    let local_url = config.local_http_url();
    let ws_url = config.local_ws_url();
    let db_path = config.db_path();
    let schema_version = rom_storage::MIGRATION_HEAD;
    let lan_origins = discovery.lan_http_origins(config.port);

    let mut lines = vec![
        format!("Environment ID: {}", env.identity.environment_id()),
        format!("Home dir: {}", config.home_dir.display()),
        format!("State dir: {}", config.state_dir.display()),
        format!("Database: {}", db_path.display()),
        format!("Schema version: {schema_version}"),
        format!("Local HTTP: {local_url}"),
        format!("Local WS: {ws_url}"),
    ];
    if !lan_origins.is_empty() {
        lines.push(format!("LAN endpoints: {}", lan_origins.join(", ")));
    }
    if let Some(ts) = discovery.tailscale_https_endpoint(None) {
        lines.push(format!("Tailscale HTTPS: {}", ts.origin()));
    }

    Ok(CommandOutput::with_json(
        lines.join("\n"),
        json!({
            "environmentId": env.identity.environment_id(),
            "homeDir": config.home_dir.display().to_string(),
            "stateDir": config.state_dir.display().to_string(),
            "databasePath": db_path.display().to_string(),
            "schemaVersion": schema_version,
            "localUrl": local_url,
            "wsUrl": ws_url,
            "lanEndpoints": lan_origins,
            "network": discovery.to_json(config.port, None),
            "telemetryDisabled": true,
        }),
    ))
}

fn id(config: &ResolvedCliConfig) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    let environment_id = env.identity.environment_id().to_owned();
    Ok(CommandOutput::with_json(
        environment_id.clone(),
        json!({
            "environmentId": environment_id,
            "stateDir": config.state_dir.display().to_string(),
        }),
    ))
}

fn list_links(config: &ResolvedCliConfig) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    let manager = PeerLinkManager::new(env.storage, Arc::clone(&env.secrets));
    let links = manager.list().context("failed to list peer links")?;

    let rows: Vec<Value> = links
        .iter()
        .map(|link| {
            json!({
                "environmentId": link.environment_id,
                "label": link.label,
                "access": link.access.as_str(),
                "urls": link.urls,
                "fenced": link.fenced,
                "linkedAt": link.linked_at.to_rfc3339(),
                "expiresAt": link.expires_at.to_rfc3339(),
                "lastReachedAt": link.last_reached_at.map(|ts| ts.to_rfc3339()),
                "lastError": link.last_error,
            })
        })
        .collect();

    let text = if links.is_empty() {
        "No linked environments.".to_owned()
    } else {
        links
            .iter()
            .map(|link| {
                format!(
                    "{} ({})  access={}  fenced={}  urls={}",
                    link.label,
                    link.environment_id,
                    link.access.as_str(),
                    link.fenced,
                    link.urls.join(", "),
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    Ok(CommandOutput::with_json(
        text,
        json!({
            "environmentId": env.identity.environment_id(),
            "count": rows.len(),
            "links": rows,
        }),
    ))
}

fn unlink(config: &ResolvedCliConfig, target_environment_id: &str) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    let manager = PeerLinkManager::new(env.storage, Arc::clone(&env.secrets));
    manager
        .remove(target_environment_id)
        .with_context(|| format!("failed to unlink environment `{target_environment_id}`"))?;

    Ok(CommandOutput::with_json(
        format!("Removed linked environment {target_environment_id}."),
        json!({
            "environmentId": target_environment_id,
            "removed": true,
        }),
    ))
}
