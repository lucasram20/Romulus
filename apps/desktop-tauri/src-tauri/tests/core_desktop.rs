//! Headless integration and unit tests for Track 4A desktop shell core subsystems.
//!
//! Every test runs against isolated `tempfile::tempdir()` directories and ephemeral loopback ports,
//! never touching `~/.rom/userdata`, `~/.t3/userdata`, `~/.local/bin`, or host `PATH`.

use std::error::Error;
use std::time::Duration;

use base64::Engine as _;
use rom_desktop::cli_shim::{
    CLI_SHIM_MARKER, CliShimConfig, CliShimManager, ShimPlatform, is_managed_shim_content,
    render_cli_shim,
};
use rom_desktop::dialogs::{
    normalize_local_backend_path, read_local_media_file, read_picked_theme_file,
    translate_to_local_backend_path,
};
use rom_desktop::error::DesktopError;
use rom_desktop::keyring::DesktopCatalogStore;
use rom_desktop::lifecycle::{
    DESKTOP_APP_ACTIVATION_PROTOCOL_VERSION, DesktopAppActivationRequest,
    DesktopAppActivationResponse, LifecycleController, ProviderAuthCallbackRegistry,
    RomulusDeepLink, parse_provider_auth_request, parse_romulus_deep_link,
    probe_remote_editors_with, validate_external_url,
};
use rom_desktop::menus::validate_notification_badge_image;
use rom_desktop::server::{
    DatabaseMigrationProgress, EmbeddedServerManager, PRIMARY_LOCAL_ENVIRONMENT_ID,
};
use rom_desktop::settings::{ClientSettingsStore, SystemSettingsPane};
use serde_json::{Value, json};
use tempfile::tempdir;

type TestResult = Result<(), Box<dyn Error>>;

#[tokio::test]
async fn embedded_server_lifecycle_health_readiness_and_auth() -> TestResult {
    let dir = tempdir()?;
    let manager = EmbeddedServerManager::new(dir.path());
    assert!(!manager.is_running());
    assert_eq!(manager.host_environment_id()?, None);

    let snapshot = manager.start().await?;
    assert!(manager.is_running());
    assert!(snapshot.is_ready());
    assert!(!snapshot.environment_id().is_empty());
    assert!(!snapshot.bearer_token().is_empty());
    assert_eq!(
        manager.host_environment_id()?.as_deref(),
        Some(snapshot.environment_id())
    );

    // Calling start() a second time is idempotent and returns the same bound server.
    let second = manager.start().await?;
    assert_eq!(second.addr(), snapshot.addr());
    assert_eq!(second.environment_id(), snapshot.environment_id());

    // Wire bootstrap payload matches DesktopEnvironmentBootstrapSchema.
    let bootstrap = snapshot.to_bootstrap();
    assert_eq!(bootstrap.id, PRIMARY_LOCAL_ENVIRONMENT_ID);
    assert_eq!(
        bootstrap.http_base_url.as_deref(),
        Some(snapshot.http_base_url())
    );
    assert_eq!(
        bootstrap.ws_base_url.as_deref(),
        Some(snapshot.ws_base_url())
    );
    assert_eq!(
        bootstrap.bootstrap_token.as_deref(),
        Some(snapshot.bearer_token())
    );

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;

    // 1. Verify GET /api/health
    let health_resp = client
        .get(format!("{}/api/health", snapshot.http_base_url()))
        .send()
        .await?;
    assert_eq!(health_resp.status(), reqwest::StatusCode::OK);
    let health: Value = health_resp.json().await?;
    assert_eq!(health["ok"], Value::Bool(true));
    assert_eq!(
        health["environmentId"],
        Value::String(snapshot.environment_id().to_owned())
    );

    // 2. Verify GET /.well-known/t3/desktop-readiness proof
    let readiness_url = format!(
        "{}{}?{}={}",
        snapshot.http_base_url(),
        rom_server::http::DESKTOP_READINESS_PROOF_PATH,
        rom_server::http::DESKTOP_READINESS_CHALLENGE_PARAM,
        snapshot.readiness_challenge(),
    );
    let readiness_resp = client.get(readiness_url).send().await?;
    assert_eq!(readiness_resp.status(), reqwest::StatusCode::OK);
    let proof_body = readiness_resp.text().await?;
    assert_eq!(proof_body, snapshot.readiness_proof());
    manager
        .verify_readiness_proof(snapshot.readiness_challenge(), &proof_body)
        .await?;

    // 3. Verify issued local desktop bearer token authenticates against GET /api/auth/session
    let session_resp = client
        .get(format!("{}/api/auth/session", snapshot.http_base_url()))
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", snapshot.bearer_token()),
        )
        .send()
        .await?;
    assert_eq!(session_resp.status(), reqwest::StatusCode::OK);
    let session: Value = session_resp.json().await?;
    assert_eq!(session["authenticated"], Value::Bool(true));
    assert_eq!(
        session["auth"]["policy"],
        Value::String("desktop-managed-local".to_owned())
    );

    // 4. Verify database migration progress reports MIGRATION_HEAD cleanly
    let migration = DatabaseMigrationProgress::completed();
    assert_eq!(migration.current, rom_storage::MIGRATION_HEAD);
    assert_eq!(migration.total, rom_storage::MIGRATION_HEAD);

    // 5. Verify clean graceful shutdown stops listening
    let health_url = format!("{}/api/health", snapshot.http_base_url());
    manager.stop().await?;
    assert!(!manager.is_running());
    assert!(client.get(health_url).send().await.is_err());

    Ok(())
}

#[test]
fn catalog_store_and_client_settings_atomic_roundtrip() -> TestResult {
    let dir = tempdir()?;

    // Connection catalog store (file-backed secrets inside temp dir)
    let catalog_store = DesktopCatalogStore::open_file_backed(dir.path())?;
    assert_eq!(catalog_store.get()?, None);

    let secret_token = "rom_test_bearer_token_do_not_write_to_catalog_json";
    let payload = json!({
        "schemaVersion": 1,
        "targets": [{ "environmentId": "env-1", "label": "Workstation" }],
        "credentials": [{ "connectionId": "bearer:env-1", "token": secret_token }]
    })
    .to_string();

    assert!(catalog_store.set(&payload)?);
    assert_eq!(catalog_store.get()?.as_deref(), Some(payload.as_str()));

    // Verify plaintext credential never lands in connection-catalog.json
    let envelope_text = std::fs::read_to_string(catalog_store.catalog_path())?;
    assert!(!envelope_text.contains(secret_token));
    assert!(envelope_text.contains("secret-store"));

    // Overwrite and delete
    let updated = json!({ "schemaVersion": 1, "targets": [] }).to_string();
    assert!(catalog_store.set(&updated)?);
    assert_eq!(catalog_store.get()?.as_deref(), Some(updated.as_str()));
    catalog_store.delete()?;
    assert_eq!(catalog_store.get()?, None);

    // Client settings store
    let settings_store = ClientSettingsStore::new(dir.path());
    assert_eq!(settings_store.load()?, None);

    let prefs = json!({
        "language": "en",
        "wordWrap": true,
        "fontSizeCode": 14
    });
    settings_store.save(&prefs)?;
    assert_eq!(settings_store.load()?, Some(prefs));

    // Reject non-object settings payloads
    let invalid = settings_store.save(&json!(["not", "an", "object"]));
    assert!(matches!(invalid, Err(DesktopError::InvalidInput(_))));

    // Legacy `{ "settings": { ... } }` envelope is unwrapped cleanly
    std::fs::write(
        settings_store.path(),
        r#"{"settings":{"language":"es","wordWrap":false}}"#,
    )?;
    assert_eq!(
        settings_store.load()?,
        Some(json!({"language": "es", "wordWrap": false}))
    );

    // SystemSettingsPane serialization contract
    assert_eq!(
        serde_json::to_string(&SystemSettingsPane::FullDiskAccess)?,
        "\"full-disk-access\""
    );

    Ok(())
}

#[test]
fn cli_shim_install_status_ownership_refusal_and_uninstall() -> TestResult {
    let dir = tempdir()?;
    let bin_dir = dir.path().join("user-bin");
    let launcher_dir = dir.path().join("rom-home").join("bin");
    let rom_home = dir.path().join("rom-home");
    let fake_target = dir.path().join("bin").join("rom-native");
    let shell_rc = dir.path().join(".zshrc");

    // Verify zero-Node.js shim rendering for both POSIX and Windows
    let posix_script = render_cli_shim(ShimPlatform::Posix, &fake_target, &rom_home)?;
    assert!(is_managed_shim_content(&posix_script));
    assert!(posix_script.contains(CLI_SHIM_MARKER));
    assert!(!posix_script.contains("ELECTRON_RUN_AS_NODE"));
    assert!(!posix_script.contains("bin.mjs"));

    let win_script = render_cli_shim(ShimPlatform::Windows, &fake_target, &rom_home)?;
    assert!(is_managed_shim_content(&win_script));
    assert!(win_script.contains(CLI_SHIM_MARKER));
    assert!(!win_script.contains("ELECTRON_RUN_AS_NODE"));
    assert!(!win_script.contains("bin.mjs"));

    let manager = CliShimManager::new(CliShimConfig {
        platform: ShimPlatform::Posix,
        bin_dir: bin_dir.clone(),
        launcher_dir: launcher_dir.clone(),
        rom_home: rom_home.clone(),
        target_binary: fake_target,
        path_entries: Vec::new(),
        shell_rc_file: Some(shell_rc.clone()),
    });

    // 1. Initially uninstalled
    let initial = manager.get_state()?;
    assert!(initial.supported);
    assert_eq!(initial.installed_path, None);
    assert!(!initial.on_path);

    // 2. Install shim and verify state + pathSetup suggestion
    let installed = manager.install()?;
    assert!(installed.installed_path.is_some());
    assert!(installed.launcher_path.is_some());
    assert!(!installed.on_path);
    let setup = installed
        .path_setup
        .as_ref()
        .ok_or("expected pathSetup before adding to PATH")?;
    assert!(!setup.added);

    // 3. Add to PATH idempotently in isolated shell rc file
    let after_path = manager.add_to_path()?;
    assert!(
        after_path
            .path_setup
            .as_ref()
            .is_some_and(|entry| entry.added)
    );
    let _ = manager.add_to_path()?;
    let rc_content = std::fs::read_to_string(&shell_rc)?;
    let occurrences = rc_content.matches("# Added by Romulus").count();
    assert_eq!(occurrences, 1);

    // 4. Uninstall cleanly
    let after_uninstall = manager.uninstall()?;
    assert_eq!(after_uninstall.installed_path, None);
    assert!(!manager.shim_path().exists());

    // 5. Ownership refusal: never overwrite or delete an unrelated binary
    std::fs::create_dir_all(&bin_dir)?;
    let foreign_script = "#!/bin/sh\necho unrelated-user-tool\n";
    std::fs::write(manager.shim_path(), foreign_script)?;

    let install_err = manager.install();
    assert!(matches!(install_err, Err(DesktopError::Forbidden(_))));
    assert_eq!(
        std::fs::read_to_string(manager.shim_path())?,
        foreign_script
    );

    let uninstall_err = manager.uninstall();
    assert!(matches!(uninstall_err, Err(DesktopError::Forbidden(_))));
    assert_eq!(
        std::fs::read_to_string(manager.shim_path())?,
        foreign_script
    );

    Ok(())
}

#[test]
fn deep_links_external_url_allowlist_and_lifecycle_queues() -> TestResult {
    // Deep link parsing
    assert_eq!(
        parse_romulus_deep_link("romulus://thread/thr_abc?environmentId=env_1")?,
        RomulusDeepLink::OpenThread {
            thread_id: "thr_abc".to_owned(),
            environment_id: Some("env_1".to_owned()),
        }
    );
    assert_eq!(
        parse_romulus_deep_link("romulus://open-workspace?path=%2Fhome%2Fdev%2Frepo")?,
        RomulusDeepLink::OpenWorkspace {
            workspace_root: "/home/dev/repo".to_owned(),
        }
    );
    assert_eq!(
        parse_romulus_deep_link("romulus://pair?url=https%3A%2F%2Fhost.local&token=tok123")?,
        RomulusDeepLink::Pair {
            url: Some("https://host.local".to_owned()),
            token: Some("tok123".to_owned()),
        }
    );
    assert!(parse_romulus_deep_link("https://example.com").is_err());
    assert!(parse_romulus_deep_link("romulus://user:secret@thread/thr_1").is_err());
    assert!(parse_romulus_deep_link("javascript:alert(1)").is_err());

    // External URL strict allowlist
    assert_eq!(
        validate_external_url("https://github.com/lucasram20/Romulus")?.scheme(),
        "https"
    );
    assert_eq!(
        validate_external_url("http://127.0.0.1:3773")?.scheme(),
        "http"
    );
    assert_eq!(
        validate_external_url("mailto:security@example.com")?.scheme(),
        "mailto"
    );

    for blocked in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "file://C:/Windows/System32/cmd.exe",
        "cmd:calc.exe",
        "data:text/html,<script>alert(1)</script>",
        "https://example.com/path\r\ninjected",
    ] {
        let result = validate_external_url(blocked);
        assert!(
            matches!(result, Err(DesktopError::Forbidden(_))),
            "expected Forbidden for {blocked}, got {result:?}"
        );
    }

    // Lifecycle queues flush on ready and deliver activation completion
    let controller = LifecycleController::new();
    let req = DesktopAppActivationRequest {
        version: DESKTOP_APP_ACTIVATION_PROTOCOL_VERSION,
        request_id: "req-1".to_owned(),
        kind: "open-workspace".to_owned(),
        workspace_root: "/workspace".to_owned(),
        platform: "linux".to_owned(),
    };
    let mut waiter = controller.register_activation_waiter("req-1");
    assert!(controller.enqueue_activation(req.clone()).is_none());
    let flushed = controller.set_activation_ready(true);
    assert_eq!(flushed, vec![req]);

    let completed = controller.complete_activation(DesktopAppActivationResponse::Success {
        version: DESKTOP_APP_ACTIVATION_PROTOCOL_VERSION,
        request_id: "req-1".to_owned(),
        ok: true,
        project_id: "proj-1".to_owned(),
        thread_id: "thr-1".to_owned(),
    });
    assert!(completed);
    let response = waiter.try_recv()?;
    assert_eq!(response.request_id(), "req-1");

    // Web link queue
    assert!(
        controller
            .enqueue_web_link("https://example.com".to_owned())
            .is_none()
    );
    assert_eq!(
        controller.set_web_links_ready(true),
        vec!["https://example.com".to_owned()]
    );

    // Deterministic remote editor probing
    let editors = probe_remote_editors_with(|cmd| matches!(cmd, "code" | "cursor" | "zed"));
    assert_eq!(editors, vec!["cursor", "vscode", "zed"]);

    // Notification badge validation
    validate_notification_badge_image(None)?;
    validate_notification_badge_image(Some("data:image/png;base64,iVBORw0KGgo="))?;
    assert!(validate_notification_badge_image(Some("javascript:alert(1)")).is_err());

    Ok(())
}

#[tokio::test]
async fn provider_auth_callback_loopback_and_cancellation() -> TestResult {
    let registry = ProviderAuthCallbackRegistry::new();

    // 1. Ephemeral 127.0.0.1:0 loopback callback succeeds end-to-end
    let state_ok = "state_alpha_0123456789";
    let auth_url = format!(
        "https://auth.example.test/authorize?response_type=code&state={state_ok}&redirect_uri=http%3A%2F%2F127.0.0.1%2Fauth%2Fcallback"
    );
    let parsed = parse_provider_auth_request(&auth_url)?;
    let pending = registry.start_ephemeral_listener(parsed).await?;
    let addr = pending.local_addr();
    assert_eq!(registry.active_count(), 1);

    let wait_task =
        tokio::spawn(async move { pending.wait_for_callback(Duration::from_secs(5)).await });

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let callback_target = format!("http://{addr}/auth/callback?code=auth_code_42&state={state_ok}");
    let resp = client.get(&callback_target).send().await?;
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(reqwest::header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    let received = wait_task.await??;
    assert_eq!(received, callback_target);
    assert_eq!(registry.active_count(), 0);

    // 2. Cancellation unblocks listener immediately and removes registry entry
    let state_cancel = "state_cancel_0123456789";
    let cancel_url = format!(
        "https://auth.example.test/authorize?response_type=code&state={state_cancel}&redirect_uri=http%3A%2F%2F127.0.0.1%2Fauth%2Fcallback"
    );
    let parsed_cancel = parse_provider_auth_request(&cancel_url)?;
    let pending_cancel = registry.start_ephemeral_listener(parsed_cancel).await?;
    let cancel_task = tokio::spawn(async move {
        pending_cancel
            .wait_for_callback(Duration::from_secs(30))
            .await
    });

    assert!(registry.cancel_by_authorization_url(&cancel_url)?);
    let cancel_result = cancel_task.await?;
    assert!(matches!(cancel_result, Err(DesktopError::Unavailable(_))));
    assert_eq!(registry.active_count(), 0);

    Ok(())
}

#[test]
fn path_normalization_and_local_media_reader() -> TestResult {
    let dir = tempdir()?;

    // WSL UNC normalization
    assert_eq!(
        normalize_local_backend_path(r"\\wsl.localhost\Ubuntu\home\dev\repo")?,
        "/home/dev/repo"
    );
    assert_eq!(
        normalize_local_backend_path(r"\\wsl$\Debian\var\log")?,
        "/var/log"
    );
    assert_eq!(
        normalize_local_backend_path(r"\\wsl.localhost\Ubuntu")?,
        "/"
    );
    assert!(normalize_local_backend_path("").is_err());
    assert!(normalize_local_backend_path("bad\0path").is_err());

    // Backend path translation
    assert_eq!(
        translate_to_local_backend_path("wsl:Ubuntu", r"\\wsl.localhost\Ubuntu\home\dev")?,
        Some("/home/dev".to_owned())
    );
    assert_eq!(
        translate_to_local_backend_path("wsl:Ubuntu", r"\\wsl.localhost\Debian\home\dev")?,
        None
    );
    assert_eq!(
        translate_to_local_backend_path("wsl:default", r"C:\Users\dev\code-bench")?,
        Some("/mnt/c/Users/dev/code-bench".to_owned())
    );

    // Existing path canonicalization
    let canonical_dir = normalize_local_backend_path(&dir.path().to_string_lossy())?;
    assert!(!canonical_dir.is_empty());

    // Local media reader: valid PNG magic bytes -> MIME + base64
    let png_path = dir.path().join("icon.png");
    let png_bytes: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
    std::fs::write(&png_path, &png_bytes)?;

    let media = read_local_media_file(&png_path, 4096)?;
    assert_eq!(media.mime_type, "image/png");
    assert_eq!(media.size_bytes, png_bytes.len());
    assert_eq!(
        base64::engine::general_purpose::STANDARD.decode(&media.base64)?,
        png_bytes
    );

    // Bounded size rejection
    assert!(matches!(
        read_local_media_file(&png_path, 4),
        Err(DesktopError::InvalidInput(_))
    ));

    // Directory rejection
    assert!(matches!(
        read_local_media_file(dir.path(), 4096),
        Err(DesktopError::InvalidInput(_))
    ));

    // Missing file rejection
    assert!(matches!(
        read_local_media_file(&dir.path().join("missing.png"), 4096),
        Err(DesktopError::NotFound(_))
    ));

    // Theme file reader respects size cap
    let theme_path = dir.path().join("dark.json");
    std::fs::write(&theme_path, r#"{"name":"Night"}"#)?;
    let picked = read_picked_theme_file(&theme_path);
    assert_eq!(picked.name, "dark.json");
    assert_eq!(picked.text, r#"{"name":"Night"}"#);

    Ok(())
}
