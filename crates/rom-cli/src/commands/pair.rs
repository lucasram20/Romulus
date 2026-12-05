//! `rom pair` convenience command minting a one-time pairing credential and fragment-safe URL.

use anyhow::{Context, Result, bail};
use chrono::Utc;
use rom_runtime::auth::CreatePairingLink;
use rom_runtime::remote::is_loopback_host;
use serde_json::json;

use crate::cli::PairArgs;
use crate::context::{
    LocalEnvironment, NetworkDiscovery, ResolvedCliConfig, build_pairing_url,
    local_cli_admin_session, parse_duration_seconds, parse_scope_args,
};
use crate::output::CommandOutput;

/// Creates a single-use pairing credential and prints a `?target=...#token=...` pairing URL.
pub async fn run(config: &ResolvedCliConfig, args: PairArgs) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    let scopes = parse_scope_args(&args.scopes)?;
    let ttl_seconds = args
        .ttl
        .as_deref()
        .map(parse_duration_seconds)
        .transpose()?;

    let mut notes = Vec::new();
    let base_url = if let Some(explicit) = args.base_url {
        explicit
    } else if args.tailscale {
        let discovery = NetworkDiscovery::collect().await;
        let Some(endpoint) = discovery.tailscale_https_endpoint(args.tailscale_serve_port) else {
            bail!(
                "Tailscale MagicDNS endpoint is unavailable (ensure `tailscale status` reports Running with MagicDNS enabled, or pass `--base-url`)"
            );
        };
        endpoint.origin()
    } else {
        let origin = config.local_http_url();
        if let Ok(parsed) = url::Url::parse(&origin)
            && is_loopback_host(parsed.host_str())
        {
            notes.push(
                "This pairing URL points to loopback; pass `--base-url` or `--tailscale` to pair from another device."
                    .to_owned(),
            );
        }
        origin
    };

    let now = Utc::now();
    let admin = local_cli_admin_session(now);
    let mut request = CreatePairingLink::new(scopes.into_iter().collect());
    request.label = Some(args.label.unwrap_or_else(|| "rom pair".to_owned()));
    request.subject = Some("one-time-token".to_owned());
    request.ttl_seconds = ttl_seconds;

    let issued = env
        .auth
        .create_pairing_link(&admin, &request, now)
        .context("failed to create pairing link")?;

    let pairing_url = build_pairing_url(&base_url, issued.credential.expose())?;
    let parsed_base = url::Url::parse(&base_url)?;
    let origin = parsed_base.origin().ascii_serialization();
    let scope_strings: Vec<&str> = issued.scopes.iter().map(|s| s.as_str()).collect();

    let mut lines = vec![
        format!("Environment: {}", env.identity.environment_id()),
        format!("Origin: {origin}"),
        format!("Link ID: {}", issued.link_id),
        format!("Pairing URL: {pairing_url}"),
        format!("Token: {}", issued.credential.expose()),
        format!("Scopes: {}", scope_strings.join(", ")),
        format!("Expires: {}", issued.expires_at.to_rfc3339()),
    ];
    for note in &notes {
        lines.push(format!("Note: {note}"));
    }

    Ok(CommandOutput::with_json(
        lines.join("\n"),
        json!({
            "environmentId": env.identity.environment_id(),
            "linkId": issued.link_id,
            "origin": origin,
            "pairingUrl": pairing_url,
            "token": issued.credential.expose(),
            "scopes": scope_strings,
            "expiresAt": issued.expires_at.to_rfc3339(),
            "notes": notes,
        }),
    ))
}
