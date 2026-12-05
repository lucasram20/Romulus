//! `rom status` and `rom up` commands for checking server health and remote reachability.

use anyhow::Result;
use rom_runtime::auth::ENVIRONMENT_ID_FILE;
use serde_json::json;

use crate::cli::{StatusArgs, UpArgs};
use crate::context::{NetworkDiscovery, ResolvedCliConfig, probe_server_health};
use crate::output::CommandOutput;

/// Executes `rom status`, probing `GET /api/health` and reporting local/LAN/Tailscale endpoints.
pub async fn run_status(config: &ResolvedCliConfig, args: StatusArgs) -> Result<CommandOutput> {
    let base_url = args.server_url.unwrap_or_else(|| config.local_http_url());
    let health = probe_server_health(&base_url).await;
    let discovery = NetworkDiscovery::collect().await;
    let local_env_id = read_existing_environment_id(&config.state_dir);
    let lan_origins = discovery.lan_http_origins(config.port);
    let tailscale_https = discovery
        .tailscale_https_endpoint(None)
        .map(|endpoint| endpoint.origin());

    let mut lines = vec![
        format!(
            "Server: {} ({})",
            if health.reachable {
                "running"
            } else {
                "not running"
            },
            health.health_url
        ),
        format!("State dir: {}", config.state_dir.display()),
    ];
    if let Some(env_id) = &local_env_id {
        lines.push(format!("Environment ID: {env_id}"));
    }
    if let Some(err) = &health.error {
        lines.push(format!("Probe detail: {err}"));
    }
    if !lan_origins.is_empty() {
        lines.push(format!("LAN endpoints: {}", lan_origins.join(", ")));
    }
    if let Some(ts) = &tailscale_https {
        lines.push(format!("Tailscale HTTPS: {ts}"));
    }

    let payload = json!({
        "running": health.reachable,
        "baseUrl": base_url,
        "healthUrl": health.health_url,
        "statusCode": health.status_code,
        "health": health.body,
        "error": health.error,
        "environmentId": local_env_id,
        "stateDir": config.state_dir.display().to_string(),
        "network": discovery.to_json(config.port, None),
    });

    Ok(CommandOutput::with_json(lines.join("\n"), payload))
}

/// Executes `rom up`, inspecting live health and reporting LAN / Tailscale exposure endpoints.
pub async fn run_up(config: &ResolvedCliConfig, args: UpArgs) -> Result<CommandOutput> {
    let base_url = args.server_url.unwrap_or_else(|| config.local_http_url());
    let health = probe_server_health(&base_url).await;
    let discovery = NetworkDiscovery::collect().await;
    let lan_origins = if args.no_lan {
        Vec::new()
    } else {
        discovery.lan_http_origins(config.port)
    };
    let tailscale_https = discovery
        .tailscale_https_endpoint(args.tailscale_serve_port)
        .map(|endpoint| endpoint.origin());

    let mut lines = vec![
        format!(
            "Local server: {} ({base_url})",
            if health.reachable {
                "reachable"
            } else {
                "not running"
            }
        ),
        format!("Local HTTP: {}", config.local_http_url()),
        format!("Local WS: {}", config.local_ws_url()),
    ];

    if args.no_lan {
        lines.push("LAN exposure: disabled (--no-lan)".to_owned());
    } else if !lan_origins.is_empty() {
        lines.push(format!("LAN endpoints: {}", lan_origins.join(", ")));
    } else {
        lines.push("LAN endpoints: none discovered".to_owned());
    }

    if let Some(ts) = &tailscale_https {
        lines.push(format!("Tailscale HTTPS: {ts}"));
    } else if args.tailscale {
        lines.push(
            "Tailscale HTTPS: unavailable (ensure `tailscale status` reports Running with MagicDNS)"
                .to_owned(),
        );
    }

    if !health.reachable {
        let start_hint = if args.lan && !args.no_lan {
            format!("rom serve --lan --port {}", config.port)
        } else {
            format!("rom serve --port {}", config.port)
        };
        lines.push(format!("Start server: `{start_hint}`"));
    }
    lines.push("Pair another device: `rom pair` (or `rom pair --tailscale`)".to_owned());

    let payload = json!({
        "running": health.reachable,
        "localUrl": config.local_http_url(),
        "wsUrl": config.local_ws_url(),
        "lanEnabled": !args.no_lan,
        "lanEndpoints": lan_origins,
        "tailscaleRequested": args.tailscale,
        "tailscaleHttpsOrigin": tailscale_https,
        "health": health.body,
        "network": discovery.to_json(config.port, args.tailscale_serve_port),
    });

    Ok(CommandOutput::with_json(lines.join("\n"), payload))
}

fn read_existing_environment_id(state_dir: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(state_dir.join(ENVIRONMENT_ID_FILE))
        .ok()
        .map(|raw| raw.trim().to_owned())
        .filter(|value| !value.is_empty())
}
