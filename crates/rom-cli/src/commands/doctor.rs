//! `rom doctor` strictly local diagnostics (SQLite schema, providers, git, network, privacy).

use anyhow::Result;
use rom_providers::registry::ProviderRegistry;
use rom_runtime::traces::AnalyticsFacade;
use rom_storage::{InitOutcome, MIGRATION_HEAD, StorageEngine};
use rom_vcs::GitClient;
use serde_json::{Value, json};

use crate::cli::DoctorArgs;
use crate::context::{NetworkDiscovery, ResolvedCliConfig};
use crate::output::CommandOutput;

/// Runs strictly local health checks with zero outbound network or telemetry calls.
pub async fn run(config: &ResolvedCliConfig, args: DoctorArgs) -> Result<CommandOutput> {
    let db_path = config.db_path();
    let db_check = inspect_database(&db_path, args.fix, args.dry_run);
    let providers_check = inspect_providers(args.skip_providers).await;
    let git_check = inspect_git().await;
    let discovery = NetworkDiscovery::collect().await;
    let analytics = AnalyticsFacade::new();
    let telemetry_disabled = !analytics.is_enabled();

    let overall_ok = db_check.ok && telemetry_disabled;
    let mut lines = vec![
        format!(
            "Romulus doctor ({}) — {}",
            env!("CARGO_PKG_VERSION"),
            if overall_ok {
                "healthy"
            } else {
                "attention needed"
            }
        ),
        format!("  State dir: {}", config.state_dir.display()),
        format!(
            "  SQLite schema: {} (head={MIGRATION_HEAD}, bytes={})",
            db_check.status, db_check.database_bytes
        ),
        format!(
            "  Providers: {} available / {} registered",
            providers_check.available_count, providers_check.total_count
        ),
        format!(
            "  Git: {}",
            git_check
                .version
                .as_deref()
                .unwrap_or("unavailable on PATH")
        ),
        format!(
            "  LAN addresses: {} discovered (Tailscale interfaces: {})",
            discovery.lan_addresses.len(),
            discovery.tailscale_addresses.len()
        ),
        format!(
            "  Privacy: telemetryDisabled={telemetry_disabled}, remoteFeedback=false, nodeRuntimeRequired=false"
        ),
    ];

    if let Some(detail) = &db_check.detail {
        lines.push(format!("  Database detail: {detail}"));
    }

    let payload = json!({
        "ok": overall_ok,
        "version": env!("CARGO_PKG_VERSION"),
        "stateDir": config.state_dir.display().to_string(),
        "telemetryDisabled": telemetry_disabled,
        "privacy": {
            "telemetryDisabled": telemetry_disabled,
            "analyticsEnabled": analytics.is_enabled(),
            "remoteFeedbackEnabled": false,
            "localTraceRedactionEnabled": true,
            "nodeRuntimeRequired": false,
        },
        "database": db_check.json,
        "providers": providers_check.json,
        "git": git_check.json,
        "network": discovery.to_json(config.port, None),
    });

    Ok(
        CommandOutput::with_json(lines.join("\n"), payload).with_exit_code(if overall_ok {
            0
        } else {
            1
        }),
    )
}

struct DatabaseCheck {
    ok: bool,
    status: String,
    database_bytes: u64,
    detail: Option<String>,
    json: Value,
}

fn inspect_database(db_path: &std::path::Path, fix: bool, dry_run: bool) -> DatabaseCheck {
    let existed = db_path.exists();
    if dry_run && !existed {
        return DatabaseCheck {
            ok: true,
            status: "not-initialized (dry-run)".to_owned(),
            database_bytes: 0,
            detail: None,
            json: json!({
                "ok": true,
                "path": db_path.display().to_string(),
                "exists": false,
                "expectedMigrationHead": MIGRATION_HEAD,
                "dryRun": true,
            }),
        };
    }

    match StorageEngine::open(db_path) {
        Ok(engine) => {
            let mut repaired = false;
            let mut repair_error: Option<String> = None;
            if fix && !dry_run {
                match engine.reclaim_space() {
                    Ok(()) => repaired = true,
                    Err(error) => repair_error = Some(error.to_string()),
                }
            }
            let database_bytes = std::fs::metadata(db_path).map_or(0, |meta| meta.len());
            let (status, report_json) = match engine.initialization() {
                InitOutcome::Bootstrapped { migration_head } => (
                    "bootstrapped".to_owned(),
                    json!({
                        "outcome": "bootstrapped",
                        "migrationHead": migration_head,
                    }),
                ),
                InitOutcome::Verified(report) => (
                    "verified".to_owned(),
                    json!({
                        "outcome": "verified",
                        "migrationHead": report.migration_head,
                        "recordedMigrations": report.recorded_migrations,
                        "expectedObjects": report.expected_objects,
                        "tables": report.tables,
                        "indexes": report.indexes,
                        "triggers": report.triggers,
                        "futureMigrations": report.future_migrations,
                        "divergentMigrations": report.divergent_migrations,
                    }),
                ),
            };

            let ok = repair_error.is_none();
            DatabaseCheck {
                ok,
                status,
                database_bytes,
                detail: repair_error.clone(),
                json: json!({
                    "ok": ok,
                    "path": db_path.display().to_string(),
                    "exists": true,
                    "databaseBytes": database_bytes,
                    "expectedMigrationHead": MIGRATION_HEAD,
                    "initialization": report_json,
                    "repaired": repaired,
                    "repairError": repair_error,
                }),
            }
        }
        Err(error) => {
            let database_bytes = std::fs::metadata(db_path).map_or(0, |meta| meta.len());
            DatabaseCheck {
                ok: false,
                status: "error".to_owned(),
                database_bytes,
                detail: Some(error.to_string()),
                json: json!({
                    "ok": false,
                    "path": db_path.display().to_string(),
                    "exists": existed,
                    "databaseBytes": database_bytes,
                    "expectedMigrationHead": MIGRATION_HEAD,
                    "error": error.to_string(),
                }),
            }
        }
    }
}

struct ProvidersCheck {
    total_count: usize,
    available_count: usize,
    json: Value,
}

async fn inspect_providers(skip_providers: bool) -> ProvidersCheck {
    if skip_providers {
        return ProvidersCheck {
            total_count: 0,
            available_count: 0,
            json: json!({
                "skipped": true,
                "total": 0,
                "available": 0,
                "items": [],
            }),
        };
    }

    match ProviderRegistry::new_default() {
        Ok(registry) => {
            let descriptors = registry.probe_all().await;
            let total_count = descriptors.len();
            let available_count = descriptors.iter().filter(|d| d.available).count();
            let items: Vec<Value> = descriptors
                .iter()
                .map(|descriptor| {
                    json!({
                        "providerInstanceId": descriptor.provider_instance_id,
                        "driverKind": descriptor.driver_kind.as_str(),
                        "displayName": descriptor.display_name,
                        "available": descriptor.available,
                        "version": descriptor.version,
                        "executablePath": descriptor
                            .executable_path
                            .as_ref()
                            .map(|path| path.display().to_string()),
                    })
                })
                .collect();
            ProvidersCheck {
                total_count,
                available_count,
                json: json!({
                    "skipped": false,
                    "total": total_count,
                    "available": available_count,
                    "items": items,
                }),
            }
        }
        Err(error) => ProvidersCheck {
            total_count: 0,
            available_count: 0,
            json: json!({
                "skipped": false,
                "error": error.to_string(),
                "total": 0,
                "available": 0,
                "items": [],
            }),
        },
    }
}

struct GitCheck {
    version: Option<String>,
    json: Value,
}

async fn inspect_git() -> GitCheck {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let client = GitClient::new();
    match client.run(&cwd, "version", &["--version"]).await {
        Ok(output) => {
            let version = output.stdout_trimmed().to_owned();
            GitCheck {
                version: Some(version.clone()),
                json: json!({
                    "available": true,
                    "version": version,
                }),
            }
        }
        Err(error) => GitCheck {
            version: None,
            json: json!({
                "available": false,
                "error": error.to_string(),
            }),
        },
    }
}
