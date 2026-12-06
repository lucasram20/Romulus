//! Operational subcommands: `policy`, `triage`, `browser`, `app`, `service`, `install`,
//! `uninstall`, and `update`.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rom_providers::registry::ProviderRegistry;
use rom_storage::{MIGRATION_HEAD, StorageEngine};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::{
    AppArgs, BrowserArgs, BrowserCommand, InstallArgs, PolicyArgs, PolicyCommand, ReleaseChannel,
    ServiceArgs, ServiceCommand, TriageArgs, UninstallArgs, UpdateArgs,
};
use crate::context::{
    ROMULUS_GITHUB_REPO, ROMULUS_RELEASES_URL, ROMULUS_REPO_URL, ResolvedCliConfig, non_empty_env,
    probe_server_health,
};
use crate::output::CommandOutput;

/// Executes `rom policy show|check`.
pub fn run_policy(config: &ResolvedCliConfig, args: PolicyArgs) -> Result<CommandOutput> {
    match args.command {
        PolicyCommand::Show { file } => {
            let policy_path = file
                .or_else(|| non_empty_env("ROM_POLICY_FILE").map(PathBuf::from))
                .unwrap_or_else(|| config.home_dir.join("policy.json"));
            if !policy_path.exists() {
                return Ok(CommandOutput::with_json(
                    format!(
                        "No managed policy installed at {}. Every setting belongs to the user.",
                        policy_path.display()
                    ),
                    json!({
                        "installed": false,
                        "path": policy_path.display().to_string(),
                        "policy": Value::Null,
                    }),
                ));
            }
            let doc = load_policy_file(&policy_path)?;
            Ok(CommandOutput::with_json(
                format!(
                    "Loaded managed policy from {}:\n{}",
                    policy_path.display(),
                    serde_json::to_string_pretty(&doc)?
                ),
                json!({
                    "installed": true,
                    "path": policy_path.display().to_string(),
                    "policy": doc,
                }),
            ))
        }
        PolicyCommand::Check { file } => {
            if !file.exists() {
                bail!("no policy file found at {}", file.display());
            }
            let doc = load_policy_file(&file)?;
            Ok(CommandOutput::with_json(
                format!("Policy file {} is valid JSON.", file.display()),
                json!({
                    "valid": true,
                    "path": file.display().to_string(),
                    "policy": doc,
                }),
            ))
        }
    }
}

fn load_policy_file(path: &Path) -> Result<Value> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed reading policy file {}", path.display()))?;
    let parsed: Value = serde_json::from_str(&raw)
        .with_context(|| format!("policy file {} is not valid JSON", path.display()))?;
    if !parsed.is_object() {
        bail!("policy file {} must contain a JSON object", path.display());
    }
    Ok(parsed)
}

/// Executes `rom triage` (strictly local provider & diagnostics summary).
pub async fn run_triage(config: &ResolvedCliConfig, args: TriageArgs) -> Result<CommandOutput> {
    let registry =
        ProviderRegistry::new_default().context("failed initializing provider registry")?;
    let descriptors = registry.probe_all().await;
    let available: Vec<Value> = descriptors
        .iter()
        .filter(|descriptor| descriptor.available)
        .map(|descriptor| {
            json!({
                "id": descriptor.provider_instance_id,
                "driver": descriptor.driver_kind.as_str(),
                "displayName": descriptor.display_name,
                "version": descriptor.version,
            })
        })
        .collect();
    let trace_path = config.resolve_trace_path(None);

    let text = format!(
        "Local triage summary (zero telemetry upload):\n  State dir: {}\n  Trace file: {}\n  Available providers: {}\n  Requested agent: {}\n  Dry run: {}",
        config.state_dir.display(),
        trace_path.display(),
        available.len(),
        args.agent.as_deref().unwrap_or("auto"),
        args.dry_run,
    );

    Ok(CommandOutput::with_json(
        text,
        json!({
            "stateDir": config.state_dir.display().to_string(),
            "traceFile": trace_path.display().to_string(),
            "requestedAgent": args.agent,
            "dryRun": args.dry_run,
            "availableProviders": available,
            "telemetryDisabled": true,
        }),
    ))
}

/// Executes `rom browser status|setup`.
pub fn run_browser(config: &ResolvedCliConfig, args: BrowserArgs) -> Result<CommandOutput> {
    let tools_dir = config.home_dir.join("tools").join("chrome-headless-shell");
    let installed = tools_dir.exists();

    match args.command {
        BrowserCommand::Status => Ok(CommandOutput::with_json(
            format!(
                "Browser tools dir: {}\nInstalled: {}\nPlatform: {}",
                tools_dir.display(),
                installed,
                std::env::consts::OS,
            ),
            json!({
                "toolsDir": tools_dir.display().to_string(),
                "installed": installed,
                "platform": std::env::consts::OS,
            }),
        )),
        BrowserCommand::Setup => {
            let note = if cfg!(target_os = "linux") {
                "On Linux, ensure `fontconfig` and `fonts-liberation` are installed for headless preview rendering."
            } else {
                "No extra OS browser setup is required on this platform."
            };
            Ok(CommandOutput::with_json(
                format!("{note}\nTools directory: {}", tools_dir.display()),
                json!({
                    "platform": std::env::consts::OS,
                    "toolsDir": tools_dir.display().to_string(),
                    "installed": installed,
                    "note": note,
                }),
            ))
        }
    }
}

/// Executes `rom app [path]`.
pub fn run_app(config: &ResolvedCliConfig, args: AppArgs) -> Result<CommandOutput> {
    let target = match args.path {
        Some(path) => path,
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let resolved = if target.exists() {
        std::fs::canonicalize(&target).unwrap_or(target)
    } else {
        target
    };

    let text = format!(
        "Workspace: {}\nState dir: {}\nDesktop app: launch the native Tauri v2 Romulus desktop app or run `rom` to open in your browser.",
        resolved.display(),
        config.state_dir.display(),
    );

    Ok(CommandOutput::with_json(
        text,
        json!({
            "workspaceRoot": resolved.display().to_string(),
            "stateDir": config.state_dir.display().to_string(),
            "localUrl": config.local_http_url(),
        }),
    ))
}

const SERVICE_STATE_FILE: &str = "service-state.json";

/// Persisted metadata recording the version of the installed local Romulus service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServiceInstallState {
    version: String,
}

fn read_service_state(path: &Path) -> Option<ServiceInstallState> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<ServiceInstallState>(&raw)
        .ok()
        .filter(|state| !state.version.trim().is_empty())
}

/// Compares two SemVer-like service version strings (`major.minor.patch[-prerelease]`).
#[must_use]
pub fn compare_service_versions(left: &str, right: &str) -> Option<Ordering> {
    struct ParsedSemver {
        core: (u64, u64, u64),
        pre: Option<Vec<String>>,
    }

    let parse = |raw: &str| -> Option<ParsedSemver> {
        let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let without_build = trimmed.split('+').next()?;
        let (core, pre) = match without_build.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (without_build, None),
        };
        let mut nums = core.split('.');
        let major = nums.next()?.parse::<u64>().ok()?;
        let minor = nums.next()?.parse::<u64>().ok()?;
        let patch = nums.next()?.parse::<u64>().ok()?;
        if nums.next().is_some() {
            return None;
        }
        let pre_parts = pre.map(|p| p.split('.').map(str::to_owned).collect());
        Some(ParsedSemver {
            core: (major, minor, patch),
            pre: pre_parts,
        })
    };

    let ParsedSemver {
        core: l_core,
        pre: l_pre,
    } = parse(left)?;
    let ParsedSemver {
        core: r_core,
        pre: r_pre,
    } = parse(right)?;
    match l_core.cmp(&r_core) {
        Ordering::Equal => {}
        ord => return Some(ord),
    }
    match (l_pre, r_pre) {
        (None, None) => Some(Ordering::Equal),
        (None, Some(_)) => Some(Ordering::Greater),
        (Some(_), None) => Some(Ordering::Less),
        (Some(lp), Some(rp)) => {
            for (l_seg, r_seg) in lp.iter().zip(rp.iter()) {
                let ord = match (l_seg.parse::<u64>(), r_seg.parse::<u64>()) {
                    (Ok(ln), Ok(rn)) => ln.cmp(&rn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => l_seg.cmp(r_seg),
                };
                if ord != Ordering::Equal {
                    return Some(ord);
                }
            }
            Some(lp.len().cmp(&rp.len()))
        }
    }
}

/// Validates whether installing `cli_version` would downgrade an actively installed service.
///
/// When `currently_installed` is `false` (for example after `rom service uninstall`), any stale
/// recorded version state is ignored so reinstalling is never refused as a downgrade.
pub fn check_service_downgrade(
    currently_installed: bool,
    cli_version: &str,
    recorded_version: Option<&str>,
    allow_downgrade: bool,
) -> Result<()> {
    if !currently_installed || allow_downgrade {
        return Ok(());
    }
    let Some(installed) = recorded_version.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(());
    };
    if compare_service_versions(cli_version, installed) == Some(Ordering::Less) {
        bail!(
            "refusing to downgrade installed Romulus service from {installed} to {cli_version}; pass `--allow-downgrade` to override"
        );
    }
    Ok(())
}

/// Executes `rom service status|install|uninstall|preflight`.
pub async fn run_service(config: &ResolvedCliConfig, args: ServiceArgs) -> Result<CommandOutput> {
    let service_env_path = config.home_dir.join("service.env");
    let service_state_path = config.home_dir.join(SERVICE_STATE_FILE);

    match args.command {
        ServiceCommand::Status => {
            let configured = service_env_path.exists();
            let installed_version = if configured {
                read_service_state(&service_state_path).map(|s| s.version)
            } else {
                None
            };
            let health = probe_server_health(&config.local_http_url()).await;
            let text = format!(
                "Service config: {} ({})\nServer probe: {} ({})",
                service_env_path.display(),
                if configured {
                    "present"
                } else {
                    "not installed"
                },
                if health.reachable {
                    "running"
                } else {
                    "stopped"
                },
                health.health_url,
            );
            Ok(CommandOutput::with_json(
                text,
                json!({
                    "configured": configured,
                    "installedVersion": installed_version,
                    "serviceEnvPath": service_env_path.display().to_string(),
                    "running": health.reachable,
                    "healthUrl": health.health_url,
                }),
            ))
        }
        ServiceCommand::Install {
            lan,
            allow_downgrade,
        } => {
            let currently_installed = service_env_path.exists();
            let recorded_version = read_service_state(&service_state_path).map(|s| s.version);
            check_service_downgrade(
                currently_installed,
                env!("CARGO_PKG_VERSION"),
                recorded_version.as_deref(),
                allow_downgrade,
            )?;

            std::fs::create_dir_all(&config.home_dir).with_context(|| {
                format!(
                    "failed creating Romulus home directory {}",
                    config.home_dir.display()
                )
            })?;
            let host = if lan && !config.host_explicit {
                "0.0.0.0"
            } else {
                &config.host
            };
            let env_contents = format!(
                "ROM_HOME={}\nROM_HOST={host}\nROM_PORT={}\nROM_LAN={lan}\n",
                config.home_dir.display(),
                config.port,
            );
            std::fs::write(&service_env_path, env_contents).with_context(|| {
                format!(
                    "failed writing service configuration to {}",
                    service_env_path.display()
                )
            })?;
            let state = ServiceInstallState {
                version: env!("CARGO_PKG_VERSION").to_owned(),
            };
            let state_bytes = serde_json::to_vec_pretty(&state)?;
            std::fs::write(&service_state_path, state_bytes).with_context(|| {
                format!(
                    "failed writing service state to {}",
                    service_state_path.display()
                )
            })?;
            let exe = current_executable_display();
            let platform_hint = service_manager_hint(&exe, &service_env_path);
            let text = format!(
                "Wrote service configuration to {}.\n{platform_hint}",
                service_env_path.display()
            );
            Ok(CommandOutput::with_json(
                text,
                json!({
                    "installed": true,
                    "version": state.version,
                    "serviceEnvPath": service_env_path.display().to_string(),
                    "executable": exe,
                    "host": host,
                    "port": config.port,
                    "lan": lan,
                    "platformHint": platform_hint,
                }),
            ))
        }
        ServiceCommand::Uninstall => {
            let removed = if service_env_path.exists() {
                std::fs::remove_file(&service_env_path)
                    .with_context(|| format!("failed removing {}", service_env_path.display()))?;
                true
            } else {
                false
            };
            // Clear stale recorded version state on uninstall so a subsequent install is never
            // rejected as a downgrade.
            let cleared_state = if service_state_path.exists() {
                std::fs::remove_file(&service_state_path)
                    .with_context(|| format!("failed removing {}", service_state_path.display()))?;
                true
            } else {
                false
            };
            let text = if removed {
                format!(
                    "Removed service configuration at {}.",
                    service_env_path.display()
                )
            } else {
                format!(
                    "No service configuration found at {}.",
                    service_env_path.display()
                )
            };
            Ok(CommandOutput::with_json(
                text,
                json!({
                    "removed": removed,
                    "clearedVersionState": cleared_state,
                    "serviceEnvPath": service_env_path.display().to_string(),
                }),
            ))
        }
        ServiceCommand::Preflight => {
            let exe = current_executable_display();
            std::fs::create_dir_all(&config.state_dir).with_context(|| {
                format!(
                    "state directory {} is not writable",
                    config.state_dir.display()
                )
            })?;
            let storage = StorageEngine::open(&config.db_path()).with_context(|| {
                format!("SQLite preflight failed for {}", config.db_path().display())
            })?;
            let _ = storage.initialization();
            let text = format!(
                "Service preflight passed.\n  Executable: {exe}\n  State dir: {}\n  Schema head: {MIGRATION_HEAD}\n  Node.js required: false",
                config.state_dir.display(),
            );
            Ok(CommandOutput::with_json(
                text,
                json!({
                    "ok": true,
                    "executable": exe,
                    "stateDir": config.state_dir.display().to_string(),
                    "schemaHead": MIGRATION_HEAD,
                    "nodeRuntimeRequired": false,
                }),
            ))
        }
    }
}

/// Executes `rom install`.
pub fn run_install(config: &ResolvedCliConfig, args: InstallArgs) -> Result<CommandOutput> {
    let bin_dir = args.bin_dir.unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local")
            .join("bin")
    });
    let exe = current_executable_display();
    let versions_dir = config.home_dir.join("runtime").join("versions");

    let text = format!(
        "Romulus {} native CLI\n  Current binary: {exe}\n  Versions dir: {}\n  Target bin dir: {}\n  Releases: {ROMULUS_RELEASES_URL}\n  Zero Node.js runtime required.",
        env!("CARGO_PKG_VERSION"),
        versions_dir.display(),
        bin_dir.display(),
    );

    Ok(CommandOutput::with_json(
        text,
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "executable": exe,
            "versionsDir": versions_dir.display().to_string(),
            "binDir": bin_dir.display().to_string(),
            "releasesUrl": ROMULUS_RELEASES_URL,
            "nodeRuntimeRequired": false,
        }),
    ))
}

/// Executes `rom uninstall`.
pub fn run_uninstall(config: &ResolvedCliConfig, args: UninstallArgs) -> Result<CommandOutput> {
    let runtime_dir = config.home_dir.join("runtime");
    let launchers_file = runtime_dir.join("launchers");
    let mut removed_paths = Vec::new();

    if args.yes {
        if launchers_file.exists() {
            std::fs::remove_file(&launchers_file)
                .with_context(|| format!("failed removing {}", launchers_file.display()))?;
            removed_paths.push(launchers_file.display().to_string());
        }
        if args.purge && runtime_dir.exists() {
            std::fs::remove_dir_all(&runtime_dir)
                .with_context(|| format!("failed removing {}", runtime_dir.display()))?;
            removed_paths.push(runtime_dir.display().to_string());
        }
    }

    let text = if args.yes {
        format!(
            "Uninstall cleanup complete (removed {} item(s)). User data at {} was preserved.",
            removed_paths.len(),
            config.state_dir.display(),
        )
    } else {
        format!(
            "Dry run: pass `--yes` to remove launcher metadata under {} (user data at {} is always preserved).",
            runtime_dir.display(),
            config.state_dir.display(),
        )
    };

    Ok(CommandOutput::with_json(
        text,
        json!({
            "applied": args.yes,
            "purgedRuntime": args.yes && args.purge,
            "removed": removed_paths,
            "preservedStateDir": config.state_dir.display().to_string(),
        }),
    ))
}

/// Executes `rom update`, strictly targeting `https://github.com/lucasram20/Romulus`.
pub async fn run_update(_config: &ResolvedCliConfig, args: UpdateArgs) -> Result<CommandOutput> {
    let current_version = env!("CARGO_PKG_VERSION");
    let channel = args.channel.as_str();

    let latest_tag = if args.check && !args.offline {
        check_github_release_tag(args.channel).await?
    } else {
        None
    };

    let mut lines = vec![
        format!("Current Romulus version: {current_version}"),
        format!("Channel: {channel}"),
        format!("Repository: {ROMULUS_REPO_URL}"),
        format!("Releases: {ROMULUS_RELEASES_URL}"),
    ];
    if let Some(target) = &args.target_version {
        lines.push(format!("Requested version: {target}"));
    }
    if let Some(tag) = &latest_tag {
        lines.push(format!("Latest {channel} release tag: {tag}"));
    }
    lines.push(
        "Install/upgrade via `curl -fsSL https://raw.githubusercontent.com/lucasram20/Romulus/main/scripts/install.sh | sh` (Unix) or `irm https://raw.githubusercontent.com/lucasram20/Romulus/main/scripts/install.ps1 | iex` (Windows)."
            .to_owned(),
    );

    Ok(CommandOutput::with_json(
        lines.join("\n"),
        json!({
            "currentVersion": current_version,
            "channel": channel,
            "requestedVersion": args.target_version,
            "latestTag": latest_tag,
            "repository": ROMULUS_GITHUB_REPO,
            "repoUrl": ROMULUS_REPO_URL,
            "releasesUrl": ROMULUS_RELEASES_URL,
            "checkedOnline": args.check && !args.offline,
        }),
    ))
}

async fn check_github_release_tag(channel: ReleaseChannel) -> Result<Option<String>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("rom-cli/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .context("failed to build HTTP client for release check")?;

    match channel {
        ReleaseChannel::Stable => {
            let url = format!("{ROMULUS_RELEASES_URL}/latest");
            let response = client
                .get(&url)
                .header(reqwest::header::ACCEPT, "application/json")
                .send()
                .await
                .with_context(|| format!("failed querying {url}"))?;
            if !response.status().is_success() {
                bail!(
                    "GitHub releases returned HTTP {}",
                    response.status().as_u16()
                );
            }
            let payload: Value = response.json().await?;
            Ok(payload
                .get("tag_name")
                .and_then(Value::as_str)
                .map(str::to_owned))
        }
        ReleaseChannel::Nightly | ReleaseChannel::Preview => {
            let suffix = format!("-{}.", channel.as_str());
            let url =
                format!("https://api.github.com/repos/{ROMULUS_GITHUB_REPO}/releases?per_page=50");
            let response = client
                .get(&url)
                .header(reqwest::header::ACCEPT, "application/vnd.github+json")
                .send()
                .await
                .with_context(|| format!("failed querying {url}"))?;
            if !response.status().is_success() {
                bail!(
                    "GitHub releases API returned HTTP {}",
                    response.status().as_u16()
                );
            }
            let releases: Vec<Value> = response.json().await?;
            let found = releases.into_iter().find_map(|entry| {
                let draft = entry.get("draft").and_then(Value::as_bool).unwrap_or(false);
                if draft {
                    return None;
                }
                let tag = entry.get("tag_name").and_then(Value::as_str)?;
                if tag.contains(&suffix) {
                    Some(tag.to_owned())
                } else {
                    None
                }
            });
            Ok(found)
        }
    }
}

fn current_executable_display() -> String {
    std::env::current_exe().map_or_else(|_| "rom".to_owned(), |path| path.display().to_string())
}

fn service_manager_hint(exe: &str, service_env: &Path) -> String {
    if cfg!(target_os = "macos") {
        format!(
            "macOS launchd: point a LaunchAgent plist to `{exe} serve` with EnvironmentFile `{}`.",
            service_env.display()
        )
    } else if cfg!(target_os = "windows") {
        format!(
            "Windows Task Scheduler: schedule `{exe} serve` at logon using settings from `{}`.",
            service_env.display()
        )
    } else {
        format!(
            "Linux systemd: create a user unit running `ExecStart={exe} serve` with `EnvironmentFile={}`.",
            service_env.display()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_cli_from, run_cli};

    #[test]
    fn service_downgrade_guard_ignores_stale_version_when_uninstalled() {
        // Active higher version refuses downgrade unless `--allow-downgrade` is passed.
        assert!(check_service_downgrade(true, "0.2.0", Some("0.2.1"), false).is_err());
        assert!(check_service_downgrade(true, "0.2.0", Some("0.2.1"), true).is_ok());

        // Without an installed service unit, stale recorded state must NEVER refuse install.
        assert!(check_service_downgrade(false, "0.2.0", Some("9.9.9"), false).is_ok());
        assert_eq!(
            compare_service_versions("0.2.1", "0.2.1-nightly.5"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_service_versions("0.2.1-nightly.10", "0.2.1-nightly.2"),
            Some(Ordering::Greater)
        );
    }

    #[tokio::test]
    async fn service_uninstall_clears_stale_version_state_for_reinstall() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path().to_string_lossy().into_owned();

        // Install, then simulate a newer version written into service-state.json.
        let installed = run_cli(parse_cli_from([
            "rom", "--home", &home, "service", "install", "--json",
        ])?)
        .await?;
        assert_eq!(installed.exit_code, 0);

        let state_path = dir.path().join(SERVICE_STATE_FILE);
        std::fs::write(&state_path, r#"{"version":"99.0.0"}"#)?;

        // Installing while active refuses downgrade to current CLI version.
        let refused = run_cli(parse_cli_from([
            "rom", "--home", &home, "service", "install", "--json",
        ])?)
        .await;
        assert!(refused.is_err());

        // Uninstall removes both service.env and stale service-state.json.
        let uninstalled = run_cli(parse_cli_from([
            "rom",
            "--home",
            &home,
            "service",
            "uninstall",
            "--json",
        ])?)
        .await?;
        assert_eq!(uninstalled.exit_code, 0);
        assert!(!state_path.exists());

        // Reinstalling after uninstall succeeds cleanly.
        let reinstalled = run_cli(parse_cli_from([
            "rom", "--home", &home, "service", "install", "--json",
        ])?)
        .await?;
        assert_eq!(reinstalled.exit_code, 0);
        assert!(state_path.exists());

        Ok(())
    }
}
