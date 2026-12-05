//! `rom auth` subcommands (`session issue|list|revoke`, `pairing create|list|revoke`).

use anyhow::{Context, Result};
use chrono::Utc;
use rom_runtime::auth::{CreatePairingLink, session_methods};
use serde_json::{Value, json};

use crate::cli::{
    AuthArgs, AuthCommand, AuthPairingCommand, AuthPairingCreateArgs, AuthSessionCommand,
    AuthSessionIssueArgs,
};
use crate::context::{
    LocalEnvironment, ResolvedCliConfig, build_pairing_url, local_cli_admin_session,
    parse_duration_seconds, parse_scope_args,
};
use crate::output::CommandOutput;

/// Executes `rom auth ...` against the resolved local state directory.
pub fn run(config: &ResolvedCliConfig, args: AuthArgs) -> Result<CommandOutput> {
    match args.command {
        AuthCommand::Session(session_args) => match session_args.command {
            AuthSessionCommand::Issue(issue_args) => session_issue(config, issue_args),
            AuthSessionCommand::List => session_list(config),
            AuthSessionCommand::Revoke { session_id } => session_revoke(config, &session_id),
        },
        AuthCommand::Pairing(pairing_args) => match pairing_args.command {
            AuthPairingCommand::Create(create_args) => pairing_create(config, create_args),
            AuthPairingCommand::List => pairing_list(config),
            AuthPairingCommand::Revoke { id } => pairing_revoke(config, &id),
        },
    }
}

fn session_issue(config: &ResolvedCliConfig, args: AuthSessionIssueArgs) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    let scopes = parse_scope_args(&args.scopes)?;
    let ttl_seconds = args
        .ttl
        .as_deref()
        .map(parse_duration_seconds)
        .transpose()?;
    let subject = args
        .subject
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("cli-session")
        .to_owned();

    let now = Utc::now();
    let issued = env
        .auth
        .issue_local_session(subject, session_methods::CLI, scopes, ttl_seconds, now)
        .context("failed to issue local session")?;

    let scope_strings: Vec<&str> = issued.scopes.iter().map(|s| s.as_str()).collect();
    let payload = json!({
        "environmentId": env.identity.environment_id(),
        "sessionId": issued.session_id,
        "token": issued.session_id,
        "subject": issued.subject,
        "method": issued.method,
        "label": args.label,
        "scopes": scope_strings,
        "expiresAt": issued.expires_at.to_rfc3339(),
    });

    let text = if args.token_only {
        issued.session_id
    } else {
        format!(
            "Issued session {}\n  Environment: {}\n  Subject: {}\n  Method: {}\n  Scopes: {}\n  Expires: {}",
            issued.session_id,
            env.identity.environment_id(),
            issued.subject,
            issued.method,
            scope_strings.join(", "),
            issued.expires_at.to_rfc3339(),
        )
    };

    Ok(CommandOutput::with_json(text, payload))
}

fn session_list(config: &ResolvedCliConfig) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    let sessions = env
        .auth
        .list_sessions(Utc::now())
        .context("failed to list active sessions")?;

    let rows: Vec<Value> = sessions
        .iter()
        .map(|session| {
            let scopes: Vec<&str> = session.scopes.iter().map(|s| s.as_str()).collect();
            json!({
                "sessionId": session.session_id,
                "subject": session.subject,
                "audience": session.audience.as_str(),
                "method": session.method,
                "clientLabel": session.client_label,
                "scopes": scopes,
                "issuedAt": session.issued_at.to_rfc3339(),
                "expiresAt": session.expires_at.to_rfc3339(),
                "lastConnectedAt": session.last_connected_at.map(|ts| ts.to_rfc3339()),
                "proofKeyBound": session.proof_key_thumbprint.is_some(),
                "renewable": session.renewable,
            })
        })
        .collect();

    let text = if sessions.is_empty() {
        "No active sessions.".to_owned()
    } else {
        sessions
            .iter()
            .map(|session| {
                format!(
                    "{}  {}  {}  expires {}",
                    session.session_id,
                    session.method,
                    session.subject,
                    session.expires_at.to_rfc3339(),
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
            "sessions": rows,
        }),
    ))
}

fn session_revoke(config: &ResolvedCliConfig, session_id: &str) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    env.auth
        .revoke_session(session_id, Utc::now())
        .with_context(|| format!("failed to revoke session `{session_id}`"))?;

    Ok(CommandOutput::with_json(
        format!("Revoked session {session_id}."),
        json!({
            "environmentId": env.identity.environment_id(),
            "sessionId": session_id,
            "revoked": true,
        }),
    ))
}

fn pairing_create(
    config: &ResolvedCliConfig,
    args: AuthPairingCreateArgs,
) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    let scopes = parse_scope_args(&args.scopes)?;
    let ttl_seconds = args
        .ttl
        .as_deref()
        .map(parse_duration_seconds)
        .transpose()?;

    let now = Utc::now();
    let admin = local_cli_admin_session(now);
    let mut request = CreatePairingLink::new(scopes.into_iter().collect());
    request.label = args.label;
    request.subject = Some(
        args.subject
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("one-time-token")
            .to_owned(),
    );
    request.ttl_seconds = ttl_seconds;

    let issued = env
        .auth
        .create_pairing_link(&admin, &request, now)
        .context("failed to create pairing credential")?;

    let base_url = args.base_url.unwrap_or_else(|| config.local_http_url());
    let pairing_url = build_pairing_url(&base_url, issued.credential.expose())?;
    let scope_strings: Vec<&str> = issued.scopes.iter().map(|s| s.as_str()).collect();

    let payload = json!({
        "environmentId": env.identity.environment_id(),
        "linkId": issued.link_id,
        "subject": issued.subject,
        "token": issued.credential.expose(),
        "pairingUrl": pairing_url,
        "scopes": scope_strings,
        "expiresAt": issued.expires_at.to_rfc3339(),
    });

    let text = format!(
        "Created pairing credential {}\n  Environment: {}\n  Pairing URL: {}\n  Token: {}\n  Scopes: {}\n  Expires: {}",
        issued.link_id,
        env.identity.environment_id(),
        pairing_url,
        issued.credential.expose(),
        scope_strings.join(", "),
        issued.expires_at.to_rfc3339(),
    );

    Ok(CommandOutput::with_json(text, payload))
}

fn pairing_list(config: &ResolvedCliConfig) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    let links = env
        .auth
        .list_pairing_links()
        .context("failed to list pairing links")?;
    let now = Utc::now();

    let rows: Vec<Value> = links
        .iter()
        .map(|link| {
            let scopes: Vec<&str> = link.scopes.iter().map(|s| s.as_str()).collect();
            json!({
                "linkId": link.link_id,
                "method": link.method,
                "subject": link.subject,
                "label": link.label,
                "scopes": scopes,
                "usable": link.is_usable(now),
                "createdAt": link.created_at.to_rfc3339(),
                "expiresAt": link.expires_at.to_rfc3339(),
                "consumedAt": link.consumed_at.map(|ts| ts.to_rfc3339()),
                "revokedAt": link.revoked_at.map(|ts| ts.to_rfc3339()),
                "proofKeyBound": link.proof_key_bound,
            })
        })
        .collect();

    let text = if links.is_empty() {
        "No pairing links.".to_owned()
    } else {
        links
            .iter()
            .map(|link| {
                let state = if link.revoked_at.is_some() {
                    "revoked"
                } else if link.consumed_at.is_some() {
                    "consumed"
                } else if link.is_usable(now) {
                    "active"
                } else {
                    "expired"
                };
                format!(
                    "{}  {}  {}  expires {}",
                    link.link_id,
                    state,
                    link.label.as_deref().unwrap_or(&link.subject),
                    link.expires_at.to_rfc3339(),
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
            "pairingLinks": rows,
        }),
    ))
}

fn pairing_revoke(config: &ResolvedCliConfig, link_id: &str) -> Result<CommandOutput> {
    let env = LocalEnvironment::open(&config.state_dir)?;
    env.auth
        .revoke_pairing_link(link_id, Utc::now())
        .with_context(|| format!("failed to revoke pairing link `{link_id}`"))?;

    Ok(CommandOutput::with_json(
        format!("Revoked pairing link {link_id}."),
        json!({
            "environmentId": env.identity.environment_id(),
            "linkId": link_id,
            "revoked": true,
        }),
    ))
}
