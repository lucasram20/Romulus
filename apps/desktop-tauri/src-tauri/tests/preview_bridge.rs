//! Headless integration tests for the Tauri v2 `DesktopPreviewBridge` subsystem (Track 4C).

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use rom_desktop::DesktopError;
use rom_desktop::preview::{
    ALL_PREVIEW_COMMANDS, BrowserImportPathContext, BrowserImportPlatform, BrowserImportSourceId,
    BrowserImportUnavailableReason, DEFAULT_PREVIEW_ZOOM, DesktopPreviewColorScheme,
    DesktopPreviewNavStatus, DesktopPreviewServerTabRef, DesktopPreviewTabDefaults,
    OwnerCheckPlatform, PREVIEW_ZOOM_MAX, PREVIEW_ZOOM_MIN, PreviewCaptureFailureEncoded,
    PreviewCaptureFailureReason, PreviewCaptureFailureStage, PreviewHostBounds, PreviewManager,
    ProxyMode, clamp_preview_bounds, discover_browser_import_sources_in, import_browser_cookies_in,
    is_connection_owned_by_current_user, is_loopback_host, parse_firefox_profiles_ini,
    parse_linux_proc_net_tcp_connection_uid, parse_linux_proc_net_tcp_uid,
    parse_macos_lsof_connection_uid, parse_macos_lsof_uid, parse_proc_self_status_uid,
    recording_file_extension, resolve_tunnel_route, rewrite_unspecified_url,
    validate_navigation_url,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn all_preview_commands_has_46_unique_entries() {
    assert_eq!(ALL_PREVIEW_COMMANDS.len(), 46);
    let unique: HashSet<&str> = ALL_PREVIEW_COMMANDS.iter().copied().collect();
    assert_eq!(unique.len(), 46);
    for command in ALL_PREVIEW_COMMANDS {
        assert!(
            command.starts_with("preview_"),
            "unexpected command prefix: {command}"
        );
    }
}

#[test]
fn preview_manager_full_tab_lifecycle() -> TestResult {
    let dir = tempfile::tempdir()?;
    let manager = PreviewManager::new(dir.path());

    let initial = manager.create_tab(
        "tab-main",
        Some(DesktopPreviewTabDefaults {
            zoom_factor: Some(1.25),
            color_scheme: Some(DesktopPreviewColorScheme::Dark),
            server_tab: Some(DesktopPreviewServerTabRef {
                thread_id: "thread-1".to_owned(),
                tab_id: "srv-tab-1".to_owned(),
            }),
        }),
    )?;
    assert_eq!(initial.tab_id, "tab-main");
    assert_eq!(initial.zoom_factor, 1.25);
    assert_eq!(initial.color_scheme, DesktopPreviewColorScheme::Dark);
    assert_eq!(initial.nav_status, DesktopPreviewNavStatus::Idle);
    assert!(!initial.can_go_back);
    assert!(!initial.can_go_forward);

    // Bounds clamping and update
    let (clamped, _) = manager.set_bounds(
        "tab-main",
        PreviewHostBounds {
            x: -24.3,
            y: 12.9,
            width: 300.2,
            height: 200.8,
            visible: true,
        },
    )?;
    assert_eq!(clamped.x, 0.0);
    assert_eq!(clamped.y, 12.0);
    assert_eq!(clamped.width, 276.0);
    assert_eq!(clamped.height, 201.0);
    assert!(clamped.visible);

    let non_finite = clamp_preview_bounds(
        PreviewHostBounds {
            x: f64::NAN,
            y: f64::INFINITY,
            width: f64::NAN,
            height: f64::NEG_INFINITY,
            visible: true,
        },
        Some(1280.0),
        Some(800.0),
    );
    assert!(!non_finite.visible);
    assert_eq!(non_finite.width, 0.0);
    assert_eq!(non_finite.height, 0.0);

    // Zoom in / out / reset / explicit clamping to [0.25, 5.0]
    let zoomed_in = manager.zoom_in("tab-main")?;
    assert_eq!(zoomed_in.zoom_factor, 1.5);
    let zoomed_out = manager.zoom_out("tab-main")?;
    assert_eq!(zoomed_out.zoom_factor, 1.25);
    let reset = manager.reset_zoom("tab-main")?;
    assert_eq!(reset.zoom_factor, DEFAULT_PREVIEW_ZOOM);

    let max_clamped = manager.set_zoom_factor("tab-main", 12.0)?;
    assert_eq!(max_clamped.zoom_factor, PREVIEW_ZOOM_MAX);
    assert_eq!(manager.zoom_in("tab-main")?.zoom_factor, PREVIEW_ZOOM_MAX);

    let min_clamped = manager.set_zoom_factor("tab-main", 0.05)?;
    assert_eq!(min_clamped.zoom_factor, PREVIEW_ZOOM_MIN);
    assert_eq!(manager.zoom_out("tab-main")?.zoom_factor, PREVIEW_ZOOM_MIN);

    assert!(manager.set_zoom_factor("tab-main", 0.0).is_err());
    assert!(manager.set_zoom_factor("tab-main", -1.0).is_err());
    assert!(manager.set_zoom_factor("tab-main", f64::NAN).is_err());

    // Color scheme & audio mute
    let light = manager.set_color_scheme("tab-main", DesktopPreviewColorScheme::Light)?;
    assert_eq!(light.color_scheme, DesktopPreviewColorScheme::Light);
    let muted = manager.set_audio_muted("tab-main", true)?;
    assert!(muted.audio_muted);
    let unmuted = manager.set_audio_muted("tab-main", false)?;
    assert!(!unmuted.audio_muted);

    // Navigation history back / forward
    let (url1, s1) = manager.navigate("tab-main", "localhost:5173/page-1")?;
    assert_eq!(url1.as_str(), "http://localhost:5173/page-1");
    assert!(!s1.can_go_back);
    assert!(!s1.can_go_forward);

    let (url2, s2) = manager.navigate("tab-main", "https://example.test/page-2")?;
    assert_eq!(url2.as_str(), "https://example.test/page-2");
    assert!(s2.can_go_back);
    assert!(!s2.can_go_forward);

    let (url3, s3) = manager.navigate("tab-main", "https://example.test/page-3")?;
    assert_eq!(url3.as_str(), "https://example.test/page-3");
    assert!(s3.can_go_back);
    assert!(!s3.can_go_forward);

    let back1 = manager.go_back("tab-main")?;
    let Some((back_url1, back_state1)) = back1 else {
        return Err("expected go_back to return page-2".into());
    };
    assert_eq!(back_url1.as_str(), "https://example.test/page-2");
    assert!(back_state1.can_go_back);
    assert!(back_state1.can_go_forward);

    let fwd = manager.go_forward("tab-main")?;
    let Some((fwd_url, fwd_state)) = fwd else {
        return Err("expected go_forward to return page-3".into());
    };
    assert_eq!(fwd_url.as_str(), "https://example.test/page-3");
    assert!(fwd_state.can_go_back);
    assert!(!fwd_state.can_go_forward);

    // URL scheme guard rejects dangerous schemes
    for blocked in [
        "file:///etc/passwd",
        "FILE:///C:/Windows/System32",
        "javascript:alert(1)",
        "javascript:1234",
        "data:text/html,<script>alert(1)</script>",
        "vbscript:msgbox(1)",
        "blob:https://example.test/id",
        "tauri://localhost/index.html",
        "asset://localhost/secret.png",
    ] {
        let err = validate_navigation_url(blocked);
        assert!(
            matches!(err, Err(DesktopError::Forbidden(_))),
            "expected Forbidden for `{blocked}`, got {err:?}"
        );
        assert!(manager.navigate("tab-main", blocked).is_err());
    }
    assert_eq!(
        validate_navigation_url("about:blank")?.as_str(),
        "about:blank"
    );

    // Screencast single-active conflict guard
    manager.create_tab("tab-other", None)?;
    assert!(manager.start_screencast("tab-main").is_ok());
    let conflict = manager.start_screencast("tab-other");
    assert_eq!(
        conflict,
        Err(PreviewCaptureFailureEncoded::new(
            PreviewCaptureFailureReason::RecordingConflict,
            PreviewCaptureFailureStage::RecordingStart,
        ))
    );
    manager.stop_screencast("tab-main")?;
    assert!(manager.start_screencast("tab-other").is_ok());
    manager.stop_screencast("tab-other")?;

    // Close tab (idempotent)
    manager.close_tab("tab-main")?;
    assert!(manager.get_tab_state("tab-main").is_none());
    manager.close_tab("tab-main")?;
    Ok(())
}

#[test]
fn tunnel_owner_parsers_and_no_direct_loopback_fallback() -> TestResult {
    // Linux /proc/net/tcp parsing
    let proc_tcp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:C350 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 12345
   1: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  2000        0 67890
";
    assert_eq!(parse_linux_proc_net_tcp_uid(proc_tcp, 50_000), Some(1000));
    assert_eq!(parse_linux_proc_net_tcp_uid(proc_tcp, 3_000), Some(2000));
    assert_eq!(parse_linux_proc_net_tcp_uid(proc_tcp, 9_999), None);

    let client = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 50_000);
    let listener = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8_080);
    assert_eq!(
        parse_linux_proc_net_tcp_connection_uid(&[proc_tcp], client, listener),
        Some(1000)
    );

    let status_text = "Name:\tromulus\nUid:\t1000\t1000\t1000\t1000\nGid:\t1000\t1000\n";
    assert_eq!(parse_proc_self_status_uid(status_text), Some(1000));

    // macOS lsof -F un parsing
    let lsof_out = "\
p4211
u501
f17
n127.0.0.1:50000->127.0.0.1:8080
";
    assert_eq!(parse_macos_lsof_uid(lsof_out), Some(501));
    assert_eq!(
        parse_macos_lsof_connection_uid(lsof_out, client, listener),
        Some(501)
    );
    assert_eq!(parse_macos_lsof_uid(""), None);
    assert_eq!(
        parse_macos_lsof_uid("p4211\nn127.0.0.1:1->127.0.0.1:2\n"),
        None
    );

    // Refuse-on-unknown-owner invariant on Linux & macOS; permissive on Windows
    for platform in [OwnerCheckPlatform::Linux, OwnerCheckPlatform::MacOs] {
        assert!(is_connection_owned_by_current_user(
            platform,
            Some(1000),
            Some(1000)
        ));
        assert!(!is_connection_owned_by_current_user(
            platform,
            Some(1001),
            Some(1000)
        ));
        assert!(!is_connection_owned_by_current_user(
            platform,
            None,
            Some(1000)
        ));
        assert!(!is_connection_owned_by_current_user(
            platform,
            Some(1000),
            None
        ));
        assert!(!is_connection_owned_by_current_user(platform, None, None));
    }
    assert!(is_connection_owned_by_current_user(
        OwnerCheckPlatform::Windows,
        None,
        None
    ));

    // Fixed SOCKS5 proxy only — NEVER falls back directly to localhost on tunnel failure
    let policy = resolve_tunnel_route(true, Some(45_123))?
        .ok_or("expected fixed proxy policy when tunnel is enabled")?;
    assert_eq!(policy.mode, ProxyMode::FixedServers);
    assert_eq!(policy.proxy_url, "socks5://127.0.0.1:45123");
    assert!(!policy.allow_direct_fallback);
    assert!(policy.bypass_rules.contains("<-loopback>"));
    assert!(policy.bypass_rules.contains("169.254.0.0/16"));
    assert!(policy.bypass_rules.contains("fe80::/10"));

    assert!(matches!(
        resolve_tunnel_route(true, None),
        Err(DesktopError::Unavailable(_))
    ));
    assert!(matches!(
        resolve_tunnel_route(true, Some(0)),
        Err(DesktopError::Unavailable(_))
    ));
    assert!(resolve_tunnel_route(false, None)?.is_none());

    // Loopback classification excludes link-local addresses
    assert!(is_loopback_host("localhost"));
    assert!(is_loopback_host("sub.localhost."));
    assert!(is_loopback_host("127.0.0.1"));
    assert!(is_loopback_host("[::1]"));
    assert!(!is_loopback_host("169.254.169.254"));
    assert!(!is_loopback_host("fe80::1"));

    assert_eq!(
        rewrite_unspecified_url("http://0.0.0.0:3000/hello").as_deref(),
        Some("http://localhost:3000/hello")
    );
    assert_eq!(rewrite_unspecified_url("ws://0.0.0.0:3000/socket"), None);
    Ok(())
}

#[test]
fn port_forward_lifecycle_and_shares_loopback() -> TestResult {
    let dir = tempfile::tempdir()?;
    let manager = PreviewManager::new(dir.path());
    let tunnel = manager.tunnel();

    assert!(tunnel.shares_loopback("primary"));
    assert!(!tunnel.shares_loopback("remote-ssh-1"));

    // Forwarding a local environment that shares loopback is refused
    assert!(tunnel.forward_port("primary", 5173).is_err());

    // Add, verify idempotency, list, and stop a remote port forward
    let fwd = tunnel.forward_port("remote-ssh-1", 43_210)?;
    assert_eq!(fwd.environment_id, "remote-ssh-1");
    assert_eq!(fwd.remote_port, 43_210);
    assert!(fwd.local_port > 0);

    let same = tunnel.forward_port("remote-ssh-1", 43_210)?;
    assert_eq!(same, fwd);

    let listed = tunnel.list_port_forwards();
    assert_eq!(listed, vec![fwd]);

    tunnel.stop_port_forward("remote-ssh-1", 43_210)?;
    assert!(tunnel.list_port_forwards().is_empty());

    // Tunnel access resolution rejects dangerous URL schemes and accepts wss:// or None
    let (req, _rx) = tunnel.begin_tunnel_access_request("remote-ssh-1")?;
    assert!(
        tunnel
            .resolve_tunnel_access(&req.request_id, Some("file:///etc/passwd".to_owned()))
            .is_err()
    );
    tunnel.resolve_tunnel_access(
        &req.request_id,
        Some("wss://remote.example.test/api/preview/tunnel?ticket=abc".to_owned()),
    )?;
    assert_eq!(
        tunnel.resolved_tunnel_url(&req.request_id),
        Some(Some(
            "wss://remote.example.test/api/preview/tunnel?ticket=abc".to_owned()
        ))
    );
    Ok(())
}

#[test]
fn artifact_storage_containment_and_traversal_rejection() -> TestResult {
    let dir = tempfile::tempdir()?;
    let manager = PreviewManager::new(dir.path());
    let store = manager.artifacts();

    let png_bytes = b"\x89PNG\r\n\x1a\nfake-png-body";
    let shot = store.save_screenshot("tab-1", png_bytes)?;
    assert_eq!(shot.tab_id, "tab-1");
    assert_eq!(shot.mime_type, "image/png");
    assert_eq!(shot.size_bytes, png_bytes.len());

    let read_back = store.read_artifact(&shot.id, 1024)?;
    assert_eq!(read_back, png_bytes);

    // Enforces maxBytes ceiling
    assert!(store.read_artifact(&shot.id, 4).is_err());

    // Save recording + MIME extension parsing
    assert_eq!(recording_file_extension("video/webm;codecs=vp9"), "webm");
    assert_eq!(recording_file_extension("video/x-matroska"), "matroska");
    let rec = store.save_recording("tab-1", "video/webm;codecs=vp9", b"WEBM-DATA")?;
    assert!(rec.path.ends_with(".webm"));
    assert_eq!(store.read_artifact(&rec.id, 1024)?, b"WEBM-DATA");

    // Path traversal and external file escapes are rejected
    let outside = dir.path().join("outside-secret.txt");
    std::fs::write(&outside, b"top-secret")?;
    assert!(matches!(
        store.resolve_contained_artifact_path("../outside-secret.txt"),
        Err(DesktopError::Forbidden(_))
    ));
    assert!(matches!(
        store.resolve_contained_artifact_path(&outside.to_string_lossy()),
        Err(DesktopError::Forbidden(_))
    ));
    assert!(matches!(
        store.read_artifact("../outside-secret.txt", 1024),
        Err(DesktopError::Forbidden(_))
    ));
    assert!(matches!(
        store.reveal_artifact("../outside-secret.txt"),
        Err(DesktopError::Forbidden(_))
    ));
    assert!(matches!(
        store.copy_artifact_to_clipboard(&outside.to_string_lossy()),
        Err(DesktopError::Forbidden(_))
    ));

    // Tampering on disk invalidates digest on read_artifact
    std::fs::write(&shot.path, b"\x89PNG\r\n\x1a\ntampered-data")?;
    assert!(matches!(
        store.read_artifact(&shot.id, 1024),
        Err(DesktopError::Forbidden(_))
    ));
    Ok(())
}

#[test]
fn browser_import_discovery_and_traversal_guards() -> TestResult {
    let dir = tempfile::tempdir()?;
    let config_home = dir.path().join(".config");
    let chrome_root = config_home.join("google-chrome");
    std::fs::create_dir_all(chrome_root.join("Default").join("Network"))?;
    std::fs::write(
        chrome_root.join("Default").join("Network").join("Cookies"),
        b"",
    )?;
    std::fs::write(
        chrome_root.join("Local State"),
        r#"{"profile":{"info_cache":{"Default":{"name":"Work"},"../escape":{"name":"Bad"}}}}"#,
    )?;

    let ff_root = dir.path().join(".mozilla").join("firefox");
    std::fs::create_dir_all(ff_root.join("abc123.default"))?;
    std::fs::write(ff_root.join("abc123.default").join("cookies.sqlite"), b"")?;
    let ff_ini = "\
[Profile0]
Name=Personal
IsRelative=1
Path=abc123.default

[Profile1]
Name=Traversal
IsRelative=1
Path=../../etc
";
    std::fs::write(ff_root.join("profiles.ini"), ff_ini)?;

    let parsed_ff = parse_firefox_profiles_ini(ff_ini);
    assert_eq!(parsed_ff.len(), 1);
    assert_eq!(parsed_ff[0].directory, "abc123.default");

    let ctx = BrowserImportPathContext {
        platform: BrowserImportPlatform::Linux,
        home: dir.path().to_path_buf(),
        linux_config_home: config_home.clone(),
        linux_chrome_config_home: config_home,
        app_data: None,
        local_app_data: None,
    };

    let sources = discover_browser_import_sources_in(&ctx);
    let chrome = sources
        .iter()
        .find(|s| s.id == BrowserImportSourceId::Chrome)
        .ok_or("chrome source missing")?;
    assert_eq!(chrome.unavailable, None);
    assert_eq!(chrome.profiles.len(), 1);
    assert_eq!(chrome.profiles[0].directory, "Default");
    assert_eq!(chrome.profiles[0].name, "Work");

    let safari = sources
        .iter()
        .find(|s| s.id == BrowserImportSourceId::Safari)
        .ok_or("safari source missing")?;
    assert_eq!(
        safari.unavailable,
        Some(BrowserImportUnavailableReason::UnsupportedPlatform)
    );

    assert!(matches!(
        import_browser_cookies_in(
            &ctx,
            "primary",
            BrowserImportSourceId::Chrome,
            "../escape",
            "default"
        ),
        Err(DesktopError::Forbidden(_))
    ));
    let imported = import_browser_cookies_in(
        &ctx,
        "primary",
        BrowserImportSourceId::Chrome,
        "Default",
        "default",
    )?;
    assert_eq!(imported.imported, 0);
    Ok(())
}

#[test]
fn wire_json_shapes_match_contracts() -> TestResult {
    let dir = tempfile::tempdir()?;
    let manager = PreviewManager::new(dir.path());
    let state = manager.create_tab("tab-json", None)?;
    let state_json = serde_json::to_value(&state)?;
    assert_eq!(state_json["tabId"], "tab-json");
    assert_eq!(state_json["navStatus"]["kind"], "Idle");
    assert_eq!(state_json["colorScheme"], "system");
    assert_eq!(state_json["zoomFactor"], 1.0);
    assert_eq!(state_json["controller"], "none");

    let failure = PreviewCaptureFailureEncoded::new(
        PreviewCaptureFailureReason::CaptureUnavailable,
        PreviewCaptureFailureStage::Screenshot,
    );
    let failure_json = serde_json::to_value(&failure)?;
    assert_eq!(failure_json["_tag"], "PreviewCaptureFailure");
    assert_eq!(failure_json["reason"], "capture-unavailable");
    assert_eq!(failure_json["stage"], "screenshot");

    let config = manager.get_preview_config("remote-1", Some("incognito"), Some(true))?;
    let config_json = serde_json::to_value(&config)?;
    assert!(config_json["partition"].is_string());
    assert!(config_json["webPreferences"].is_string());
    assert!(config_json["preloadUrl"].is_null());
    assert!(
        manager
            .tunnel()
            .policy_for_environment("remote-1")
            .is_some()
    );
    Ok(())
}
