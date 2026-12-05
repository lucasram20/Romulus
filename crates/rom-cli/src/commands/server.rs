//! Default (`rom`), `rom start`, and `rom serve` server startup handlers.

use std::io::Write as _;

use anyhow::{Context, Result};
use chrono::Utc;
use rom_protocol::AuthEnvironmentScope;
use rom_runtime::auth::{CreatePairingLink, all_grantable_scopes, session_methods};
use rom_server::RomServer;
use serde_json::{Value, json};

use crate::cli::ServerArgs;
use crate::context::{
    NetworkDiscovery, ResolvedCliConfig, build_pairing_url, local_cli_admin_session,
};
use crate::output::CommandOutput;

/// Starts `rom-server`, prints single-origin and LAN/Tailscale discovery hints plus optional
/// bootstrap credentials, and waits cleanly for Ctrl-C / termination.
pub async fn run(
    config: &ResolvedCliConfig,
    args: &ServerArgs,
    headless: bool,
) -> Result<CommandOutput> {
    let server_config = config.to_server_config(args);
    let handle = RomServer::start(server_config)
        .await
        .context("failed to start rom-server")?;

    let addr = handle.addr();
    let base_url = handle.base_url();
    let ws_url = handle.ws_url();
    let services = handle.state().services();
    let environment_id = services.identity.environment_id().to_owned();
    let discovery = NetworkDiscovery::collect().await;
    let lan_origins = discovery.lan_http_origins(addr.port());
    let tailscale_endpoint = discovery.tailscale_https_endpoint(args.tailscale_serve_port);

    tracing::info!(
        url = %base_url,
        ws_url = %ws_url,
        environment_id = %environment_id,
        headless,
        "rom-server started"
    );

    let mut banner = Vec::new();
    banner.push(format!(
        "Romulus {} listening at {base_url}",
        env!("CARGO_PKG_VERSION")
    ));
    banner.push(format!("WebSocket: {ws_url}"));
    banner.push(format!("Environment: {environment_id}"));
    banner.push(format!("State dir: {}", config.state_dir.display()));

    if !lan_origins.is_empty() {
        banner.push(format!("LAN hints: {}", lan_origins.join(", ")));
    }
    if let Some(endpoint) = &tailscale_endpoint {
        banner.push(format!("Tailscale HTTPS hint: {}", endpoint.origin()));
    } else if args.tailscale_serve {
        banner.push(
            "Tailscale Serve hint: run `tailscale status` and enable MagicDNS/HTTPS to expose over tailnet."
                .to_owned(),
        );
    }

    let mut bootstrap_pair_json: Option<Value> = None;
    if args.bootstrap_pair {
        let now = Utc::now();
        let admin = local_cli_admin_session(now);
        let request = CreatePairingLink::new(AuthEnvironmentScope::GRANTABLE.to_vec())
            .with_label("rom bootstrap");
        let pairing = services
            .auth
            .create_pairing_link(&admin, &request, now)
            .context("failed to mint bootstrap pairing credential")?;
        let pair_base = tailscale_endpoint
            .as_ref()
            .map_or_else(|| base_url.clone(), |endpoint| endpoint.origin());
        let pairing_url = build_pairing_url(&pair_base, pairing.credential.expose())?;
        banner.push(format!("Bootstrap pairing URL: {pairing_url}"));
        banner.push(format!("Bootstrap pairing link id: {}", pairing.link_id));
        bootstrap_pair_json = Some(json!({
            "linkId": pairing.link_id,
            "pairingUrl": pairing_url,
            "expiresAt": pairing.expires_at.to_rfc3339(),
        }));
    }

    let mut bootstrap_session_json: Option<Value> = None;
    if args.bootstrap_session {
        let now = Utc::now();
        let issued = services
            .auth
            .issue_local_session(
                "cli-bootstrap",
                session_methods::CLI,
                all_grantable_scopes(),
                None,
                now,
            )
            .context("failed to issue bootstrap session")?;
        banner.push(format!("Bootstrap session id: {}", issued.session_id));
        bootstrap_session_json = Some(json!({
            "sessionId": issued.session_id,
            "subject": issued.subject,
            "method": issued.method,
            "expiresAt": issued.expires_at.to_rfc3339(),
        }));
    }

    if !headless && !args.no_browser {
        banner.push(format!(
            "Open {base_url} in your browser. Press Ctrl-C to stop."
        ));
    } else {
        banner.push("Press Ctrl-C to stop.".to_owned());
    }

    let summary_json = json!({
        "status": "running",
        "version": env!("CARGO_PKG_VERSION"),
        "environmentId": environment_id,
        "baseUrl": base_url,
        "wsUrl": ws_url,
        "stateDir": config.state_dir.display().to_string(),
        "headless": headless,
        "network": discovery.to_json(addr.port(), args.tailscale_serve_port),
        "bootstrapPair": bootstrap_pair_json,
        "bootstrapSession": bootstrap_session_json,
    });

    if config.json {
        let line = serde_json::to_string(&summary_json)?;
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{line}");
        let _ = stdout.flush();
    } else {
        let mut stderr = std::io::stderr().lock();
        for line in &banner {
            let _ = writeln!(stderr, "{line}");
        }
        let _ = stderr.flush();
    }

    wait_for_shutdown_signal().await?;
    tracing::info!("shutdown signal received; draining rom-server");
    handle
        .shutdown()
        .await
        .context("graceful rom-server shutdown failed")?;

    Ok(CommandOutput::with_json(
        "Romulus server stopped cleanly.",
        json!({
            "status": "stopped",
            "environmentId": environment_id,
            "baseUrl": base_url,
        }),
    ))
}

async fn wait_for_shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm =
            signal(SignalKind::terminate()).context("failed to install SIGTERM handler")?;
        tokio::select! {
            ctrl_c = tokio::signal::ctrl_c() => {
                ctrl_c.context("failed while waiting for Ctrl-C")?;
            }
            _ = sigterm.recv() => {}
        }
        Ok(())
    }

    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c()
            .await
            .context("failed while waiting for Ctrl-C")?;
        Ok(())
    }
}
