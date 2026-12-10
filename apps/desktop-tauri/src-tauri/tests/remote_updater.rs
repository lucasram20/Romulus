//! Headless unit and integration tests for Track 4B (`wsl`, `ssh`, `exposure`, `updater`,
//! and Electron -> Tauri v2 in-place upgrade hooks).

use std::cmp::Ordering;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

use rom_desktop::exposure::{
    AdvertisedEndpointHostedHttpsCompatibility, AdvertisedEndpointReachability,
    AdvertisedEndpointStatus, DesktopServerExposureMode, ExposureManager,
    PersistedExposurePreferences, ServerExposureModeInput, build_advertised_endpoints,
    build_exposure_state,
};
use rom_desktop::ssh::{
    DesktopSshEnvironmentTarget, RemoteServerKind, SshHostSource, SshManager,
    SshPasswordPromptCoordinator, build_validated_tunnel_descriptor, parse_known_hosts,
    parse_ssh_config, resolve_loopback_ssh_http_base_url, validate_ssh_target,
};
use rom_desktop::updater::{
    DesktopRuntimeArch, DesktopUpdateChannel, DesktopUpdateStatus, GitHubRelease,
    GitHubReleaseAsset, LinuxPackageKind, ROMULUS_RELEASES_API_URL, UpdaterManager,
    compare_versions, compute_sha256_hex, parse_sha256sums_for_asset, select_candidate_release,
    select_candidate_release_for_package, select_platform_asset_with_linux_kind,
    validate_romulus_download_url, validate_romulus_release_url, verify_sha256_digest,
};
use rom_desktop::wsl::{WslManager, parse_wsl_list_output};
use rom_runtime::remote::{
    AddressScope, DEFAULT_REMOTE_SERVER_PORT, LanAddress, SshTunnelDescriptor,
    parse_tailscale_status,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn encode_utf16le(text: &str, with_bom: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2 + 2);
    if with_bom {
        out.extend_from_slice(&[0xff, 0xfe]);
    }
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

// -----------------------------------------------------------------------------
// WSL parser & persistence tests
// -----------------------------------------------------------------------------

#[test]
fn wsl_parser_handles_utf16le_with_and_without_bom_and_utf8() {
    let sample = concat!(
        "  NAME                   STATE           VERSION\r\n",
        "* Ubuntu-24.04           Running         2\r\n",
        "  Debian                 Stopped         2\r\n",
        "  Ubuntu 22.04 LTS       Stopped         1\r\n",
    );

    let cases = [
        encode_utf16le(sample, true),
        encode_utf16le(sample, false),
        sample.as_bytes().to_vec(),
        [&[0xef, 0xbb, 0xbf][..], sample.as_bytes()].concat(),
    ];

    for raw in cases {
        let distros = parse_wsl_list_output(&raw);
        assert_eq!(distros.len(), 3);

        assert_eq!(distros[0].name, "Ubuntu-24.04");
        assert!(distros[0].is_default);
        assert_eq!(distros[0].state, "Running");
        assert_eq!(distros[0].version, 2);

        assert_eq!(distros[1].name, "Debian");
        assert!(!distros[1].is_default);
        assert_eq!(distros[1].state, "Stopped");
        assert_eq!(distros[1].version, 2);

        assert_eq!(distros[2].name, "Ubuntu 22.04 LTS");
        assert!(!distros[2].is_default);
        assert_eq!(distros[2].state, "Stopped");
        assert_eq!(distros[2].version, 1);
    }
}

#[test]
fn wsl_manager_persists_preferences_and_enforces_invariants() -> TestResult {
    let temp = tempfile::tempdir()?;
    let manager = WslManager::new(temp.path());

    manager.set_backend_enabled(true)?;
    manager.set_distro(Some("Ubuntu-24.04".to_owned()))?;
    manager.set_wsl_only(true)?;
    manager.set_preflight_error(Some("transient diagnostic".to_owned()));

    // Contract invariant: `preflightError` is always null when `wslOnly` is enabled.
    let state = manager.build_state(true, &[]);
    assert!(state.enabled);
    assert_eq!(state.distro.as_deref(), Some("Ubuntu-24.04"));
    assert!(state.wsl_only);
    assert!(state.preflight_error.is_none());

    // Invalid traversal distro names are rejected.
    assert!(manager.set_distro(Some("../escape".to_owned())).is_err());

    // Reload from disk into a fresh manager instance.
    let reloaded = WslManager::new(temp.path());
    let prefs = reloaded.preferences();
    assert!(prefs.enabled);
    assert_eq!(prefs.distro.as_deref(), Some("Ubuntu-24.04"));
    assert!(prefs.wsl_only);

    // Disabling backend falls back cleanly and clears `wsl_only`.
    reloaded.set_backend_enabled(false)?;
    let disabled = reloaded.preferences();
    assert!(!disabled.enabled);
    assert!(!disabled.wsl_only);
    Ok(())
}

// -----------------------------------------------------------------------------
// SSH config parsing, option-injection rejection, claims & ownership invariants
// -----------------------------------------------------------------------------

#[test]
fn ssh_config_parser_extracts_concrete_hosts_and_skips_wildcards_and_options() {
    let config = r#"
# Global comments are ignored
Host dev staging *.internal.example !excluded ?-temp
    HostName %h.lab.example
    User alice
    Port = 2222
    IdentityFile "~/.ssh/lab ed25519" # inline comment

Host -oProxyCommand=evil
    HostName 10.0.0.99

Match host prod-*
    User should-not-leak

Host prod
    HostName 10.20.30.40

Host *
    User fallback-user
    Port 2200
    IdentityFile ~/.ssh/id_default
"#;

    let hosts = parse_ssh_config(config);
    let aliases: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
    assert_eq!(aliases, vec!["dev", "prod", "staging"]);

    let dev = &hosts[0];
    assert_eq!(dev.hostname, "dev.lab.example");
    assert_eq!(dev.username.as_deref(), Some("alice"));
    assert_eq!(dev.port, Some(2222));
    assert_eq!(dev.identity_file.as_deref(), Some("~/.ssh/lab ed25519"));
    assert_eq!(dev.source, SshHostSource::SshConfig);

    let prod = &hosts[1];
    assert_eq!(prod.hostname, "10.20.30.40");
    assert_eq!(prod.username.as_deref(), Some("fallback-user"));
    assert_eq!(prod.port, Some(2200));
    assert_eq!(prod.identity_file.as_deref(), Some("~/.ssh/id_default"));

    let staging = &hosts[2];
    assert_eq!(staging.hostname, "staging.lab.example");
    assert_eq!(staging.username.as_deref(), Some("alice"));
    assert_eq!(staging.port, Some(2222));
}

#[test]
fn ssh_known_hosts_parser_handles_ports_and_skips_hashed_and_wildcards() {
    let raw = r#"
# comment
|1|hashed=|salt= ssh-ed25519 AAAA
[build.example.com]:2222,192.168.1.10 ssh-ed25519 AAAA
*.wildcard.example ssh-ed25519 AAAA
@cert-authority bastion.example.com ssh-ed25519 AAAA
"#;
    let known = parse_known_hosts(raw);
    assert_eq!(known.len(), 3);
    assert_eq!(known[0].hostname, "192.168.1.10");
    assert_eq!(known[0].port, None);
    assert_eq!(known[0].source, SshHostSource::KnownHosts);
    assert_eq!(known[1].hostname, "bastion.example.com");
    assert_eq!(known[2].hostname, "build.example.com");
    assert_eq!(known[2].port, Some(2222));
}

#[test]
fn ssh_validation_rejects_option_injection_and_non_loopback_http_urls() {
    let injected_alias = DesktopSshEnvironmentTarget {
        alias: "-oProxyCommand=calc.exe".to_owned(),
        hostname: "example.com".to_owned(),
        username: None,
        port: Some(22),
    };
    assert!(validate_ssh_target(&injected_alias).is_err());

    let injected_user = DesktopSshEnvironmentTarget {
        alias: "dev".to_owned(),
        hostname: "dev.example.com".to_owned(),
        username: Some("-oPermitLocalCommand=yes".to_owned()),
        port: Some(22),
    };
    assert!(validate_ssh_target(&injected_user).is_err());

    let zero_port = DesktopSshEnvironmentTarget {
        alias: "dev".to_owned(),
        hostname: "dev.example.com".to_owned(),
        username: Some("alice".to_owned()),
        port: Some(0),
    };
    assert!(validate_ssh_target(&zero_port).is_err());

    assert!(resolve_loopback_ssh_http_base_url("http://127.0.0.1:4123").is_ok());
    assert!(resolve_loopback_ssh_http_base_url("http://192.168.1.50:4123").is_err());
    assert!(resolve_loopback_ssh_http_base_url("http://user:pass@127.0.0.1:4123").is_err());
}

#[test]
fn ssh_tunnel_claims_and_started_by_launcher_ownership_invariant() -> TestResult {
    let manager = SshManager::with_launcher_id("launcher-alpha");
    let target = DesktopSshEnvironmentTarget {
        alias: "workstation".to_owned(),
        hostname: "10.0.0.15".to_owned(),
        username: Some("dev".to_owned()),
        port: Some(22),
    };

    // Discovered pre-existing server (`started_by_launcher = false`).
    let discovered_desc = build_validated_tunnel_descriptor(
        &target,
        45_001,
        DEFAULT_REMOTE_SERVER_PORT,
        false,
        Some(manager.launcher_id()),
    )?;

    let boot_1 = manager.register_tunnel(target.clone(), discovered_desc.clone(), true, None)?;
    assert_eq!(boot_1.remote_server_kind, Some(RemoteServerKind::External));
    let claim_1 = boot_1
        .tunnel_claim
        .ok_or("expected tunnel claim 1 to be allocated")?;
    assert_eq!(manager.claim_count(&target), 1);

    // Second claim on the same tunnel increments refcount without opening a duplicate.
    let boot_2 = manager.register_tunnel(target.clone(), discovered_desc, true, None)?;
    let claim_2 = boot_2
        .tunnel_claim
        .ok_or("expected tunnel claim 2 to be allocated")?;
    assert_eq!(manager.claim_count(&target), 2);

    // Releasing first claim keeps the tunnel alive.
    let release_1 = manager
        .release_tunnel_claim(&claim_1)
        .ok_or("expected release outcome for claim 1")?;
    assert_eq!(release_1.remaining_claims, 1);
    assert!(!release_1.tunnel_closed);
    assert!(manager.has_active_tunnel(&target));

    // Releasing final claim closes local tunnel ONLY and leaves discovered remote server running.
    let release_2 = manager
        .release_tunnel_claim(&claim_2)
        .ok_or("expected release outcome for claim 2")?;
    assert_eq!(release_2.remaining_claims, 0);
    assert!(release_2.tunnel_closed);
    assert!(!manager.has_active_tunnel(&target));
    let plan = release_2
        .cleanup_plan
        .ok_or("expected cleanup plan when last claim closes tunnel")?;
    assert!(plan.close_local_tunnel);
    assert!(!plan.stop_remote_server);
    assert!(plan.leaves_remote_server_running());

    // A server started by THIS launcher IS eligible for cleanup on disconnect.
    let managed_desc = SshTunnelDescriptor::new("workstation", 45_002, 3773, true)?
        .with_user("dev")?
        .with_remote_pid(9001)
        .with_launcher_id("launcher-alpha");
    let boot_managed = manager.register_tunnel(target.clone(), managed_desc, false, None)?;
    assert_eq!(
        boot_managed.remote_server_kind,
        Some(RemoteServerKind::Managed)
    );
    let managed_plan = manager
        .disconnect_tunnel(&target)?
        .ok_or("expected disconnect cleanup plan")?;
    assert!(managed_plan.close_local_tunnel);
    assert!(managed_plan.stop_remote_server);
    assert_eq!(managed_plan.remote_pid, Some(9001));

    // A server started by a DIFFERENT launcher is treated as borrowed and NEVER stopped.
    let foreign_desc = SshTunnelDescriptor::new("workstation", 45_003, 3773, true)?
        .with_remote_pid(9002)
        .with_launcher_id("launcher-beta");
    let _ = manager.register_tunnel(target.clone(), foreign_desc, false, None)?;
    let foreign_plan = manager
        .disconnect_tunnel(&target)?
        .ok_or("expected disconnect cleanup plan for foreign launcher")?;
    assert!(foreign_plan.close_local_tunnel);
    assert!(!foreign_plan.stop_remote_server);
    assert!(foreign_plan.remote_pid.is_none());
    Ok(())
}

#[tokio::test]
async fn ssh_password_prompt_coordinator_resolves_and_cancels() -> TestResult {
    let coordinator = SshPasswordPromptCoordinator::default();

    let (req_ok, rx_ok) =
        coordinator.register_prompt("dev@lab", Some("dev".to_owned()), "Password:", Some(60));
    assert_eq!(coordinator.pending_count(), 1);
    coordinator.resolve(&req_ok.request_id, Some("s3cr3t".to_owned()))?;
    assert_eq!(rx_ok.await?, Some("s3cr3t".to_owned()));
    assert_eq!(coordinator.pending_count(), 0);

    // Resolving an already-settled prompt fails cleanly.
    assert!(coordinator.resolve(&req_ok.request_id, None).is_err());

    let (req_cancel, rx_cancel) =
        coordinator.register_prompt("dev@lab", None, "Passphrase:", Some(60));
    coordinator.resolve(&req_cancel.request_id, None)?;
    assert_eq!(rx_cancel.await?, None);
    Ok(())
}

// -----------------------------------------------------------------------------
// Exposure mode persistence & advertised endpoints builder tests
// -----------------------------------------------------------------------------

#[test]
fn exposure_manager_persists_modes_and_builds_advertised_endpoints() -> TestResult {
    let temp = tempfile::tempdir()?;
    let manager = ExposureManager::new(temp.path());

    // Default is local-only on port 443.
    let initial = manager.preferences();
    assert_eq!(initial.mode, DesktopServerExposureMode::LocalOnly);
    assert!(!initial.tailscale_serve_enabled);
    assert_eq!(initial.tailscale_serve_port, 443);

    // Reject zero Tailscale Serve port.
    assert!(manager.set_tailscale_serve_enabled(true, Some(0)).is_err());

    // Switch via `"tailscale"` shorthand and custom port 8443.
    manager.set_mode(ServerExposureModeInput::Tailscale)?;
    manager.set_tailscale_serve_enabled(true, Some(8443))?;

    let reloaded = ExposureManager::new(temp.path());
    let prefs = reloaded.preferences();
    assert_eq!(prefs.mode, DesktopServerExposureMode::NetworkAccessible);
    assert!(prefs.tailscale_serve_enabled);
    assert_eq!(prefs.tailscale_serve_port, 8443);

    let lan_addresses = vec![
        LanAddress {
            interface: "docker0".to_owned(),
            address: IpAddr::V4(Ipv4Addr::new(172, 17, 0, 1)),
            scope: AddressScope::Private,
        },
        LanAddress {
            interface: "en0".to_owned(),
            address: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)),
            scope: AddressScope::Private,
        },
        LanAddress {
            interface: "tailscale0".to_owned(),
            address: IpAddr::V4(Ipv4Addr::new(100, 88, 1, 5)),
            scope: AddressScope::Private,
        },
    ];

    let ts_status = parse_tailscale_status(
        r#"{
            "BackendState": "Running",
            "Self": {
                "DNSName": "devbox.tail1234.ts.net.",
                "TailscaleIPs": ["100.88.1.5"],
                "CapMap": { "https": [] }
            }
        }"#,
    )?;

    let exposure_state = build_exposure_state(&prefs, 3773, &lan_addresses, Some(&ts_status));
    assert_eq!(
        exposure_state.mode,
        DesktopServerExposureMode::NetworkAccessible
    );
    // Physical adapter `en0` wins over virtual `docker0`.
    assert_eq!(
        exposure_state.advertised_host.as_deref(),
        Some("192.168.1.42")
    );
    assert_eq!(
        exposure_state.endpoint_url.as_deref(),
        Some("http://192.168.1.42:3773")
    );

    let endpoints = build_advertised_endpoints(&prefs, 3773, &lan_addresses, Some(&ts_status));
    assert_eq!(endpoints.len(), 4);
    assert_eq!(
        endpoints[0].reachability,
        AdvertisedEndpointReachability::Loopback
    );
    assert_eq!(endpoints[0].http_base_url, "http://127.0.0.1:3773/");
    assert_eq!(endpoints[0].ws_base_url, "ws://127.0.0.1:3773/");

    assert_eq!(
        endpoints[1].reachability,
        AdvertisedEndpointReachability::Lan
    );
    assert_eq!(endpoints[1].http_base_url, "http://192.168.1.42:3773/");
    assert_eq!(endpoints[1].is_default, Some(true));

    assert_eq!(
        endpoints[2].reachability,
        AdvertisedEndpointReachability::PrivateNetwork
    );
    assert_eq!(endpoints[2].http_base_url, "http://100.88.1.5:3773/");

    assert_eq!(
        endpoints[3].http_base_url,
        "https://devbox.tail1234.ts.net:8443/"
    );
    assert_eq!(
        endpoints[3].ws_base_url,
        "wss://devbox.tail1234.ts.net:8443/"
    );
    assert_eq!(endpoints[3].status, AdvertisedEndpointStatus::Available);
    assert_eq!(
        endpoints[3].compatibility.hosted_https_app,
        AdvertisedEndpointHostedHttpsCompatibility::Compatible
    );

    // Local-only without Tailscale Serve advertises ONLY loopback.
    let local_prefs = PersistedExposurePreferences::default();
    let local_endpoints =
        build_advertised_endpoints(&local_prefs, 3773, &lan_addresses, Some(&ts_status));
    assert_eq!(local_endpoints.len(), 1);
    assert_eq!(
        local_endpoints[0].reachability,
        AdvertisedEndpointReachability::Loopback
    );
    Ok(())
}

// -----------------------------------------------------------------------------
// Updater channel, SemVer, `lucasram20/Romulus` enforcement & SHA-256 tests
// -----------------------------------------------------------------------------

#[test]
fn updater_enforces_romulus_github_repository_exclusively() {
    assert!(validate_romulus_release_url(ROMULUS_RELEASES_API_URL).is_ok());
    assert!(
        validate_romulus_release_url(
            "https://github.com/lucasram20/Romulus/releases/download/v0.2.0/Romulus.exe"
        )
        .is_ok()
    );
    assert!(
        validate_romulus_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123"
        )
        .is_ok()
    );

    // Reject HTTP downgrade, unauthorized GitHub repositories, arbitrary hosts, and traversal.
    assert!(
        validate_romulus_release_url("http://api.github.com/repos/lucasram20/Romulus/releases")
            .is_err()
    );
    assert!(
        validate_romulus_release_url("https://api.github.com/repos/other-org/other-app/releases")
            .is_err()
    );
    assert!(
        validate_romulus_release_url(
            "https://github.com/other-org/other-app/releases/download/v1.0.0/app.exe"
        )
        .is_err()
    );
    assert!(validate_romulus_release_url("https://example.com/releases.json").is_err());
    assert!(
        validate_romulus_release_url(
            "https://api.github.com/repos/lucasram20/Romulus/../../other-org/other-app/releases"
        )
        .is_err()
    );
}

#[test]
fn updater_semver_and_channel_release_selection() -> TestResult {
    assert_eq!(
        compare_versions("0.2.0", "0.2.0-nightly.0")?,
        Ordering::Greater
    );
    assert_eq!(
        compare_versions("0.2.0-nightly.10", "0.2.0-nightly.2")?,
        Ordering::Greater
    );
    assert_eq!(
        compare_versions("v0.2.0-nightly.0", "0.1.9")?,
        Ordering::Greater
    );
    assert_eq!(
        compare_versions("0.2.0+build.1", "0.2.0+build.99")?,
        Ordering::Equal
    );

    // Verify `"stable"` deserializes cleanly as `DesktopUpdateChannel::Latest`.
    let parsed_stable: DesktopUpdateChannel = serde_json::from_str("\"stable\"")?;
    assert_eq!(parsed_stable, DesktopUpdateChannel::Latest);
    assert_eq!(serde_json::to_string(&parsed_stable)?, "\"latest\"");

    let releases = vec![
        GitHubRelease {
            tag_name: "v0.2.0-nightly.5".to_owned(),
            name: Some("Romulus 0.2.0 Nightly 5".to_owned()),
            body: Some("- Added Tauri updater\n- Fixed SSH tunnel claims".to_owned()),
            draft: false,
            prerelease: true,
            published_at: Some("2026-12-05T12:00:00Z".to_owned()),
            html_url: None,
            assets: vec![GitHubReleaseAsset {
                name: "Romulus_0.2.0-nightly.5_x64-setup.exe".to_owned(),
                browser_download_url: "https://github.com/lucasram20/Romulus/releases/download/v0.2.0-nightly.5/Romulus_0.2.0-nightly.5_x64-setup.exe".to_owned(),
                size: 1024,
                content_type: None,
                digest: Some(format!("sha256:{}", compute_sha256_hex(b"nightly-bin"))),
            }],
        },
        GitHubRelease {
            tag_name: "v0.2.0".to_owned(),
            name: Some("Romulus 0.2.0".to_owned()),
            body: Some("- Stable Milestone 2 release".to_owned()),
            draft: false,
            prerelease: false,
            published_at: Some("2026-12-06T00:00:00Z".to_owned()),
            html_url: None,
            assets: vec![],
        },
        GitHubRelease {
            tag_name: "v0.3.0".to_owned(),
            name: Some("Draft".to_owned()),
            body: None,
            draft: true,
            prerelease: false,
            published_at: None,
            html_url: None,
            assets: vec![],
        },
    ];

    // Stable channel ignores drafts & prereleases, selecting 0.2.0 over 0.1.9.
    let stable_pick = select_candidate_release(
        &releases,
        "0.1.9",
        DesktopUpdateChannel::STABLE,
        None,
        "windows",
        DesktopRuntimeArch::X64,
    )?
    .ok_or("expected stable 0.2.0 release")?;
    assert_eq!(stable_pick.version, "0.2.0");

    // Nightly channel from 0.2.0-nightly.0 picks 0.2.0 (since stable 0.2.0 > 0.2.0-nightly.5),
    // and with only prereleases picks 0.2.0-nightly.5.
    let nightly_only = &releases[..1];
    let nightly_pick = select_candidate_release(
        nightly_only,
        "0.2.0-nightly.0",
        DesktopUpdateChannel::Nightly,
        None,
        "windows",
        DesktopRuntimeArch::X64,
    )?
    .ok_or("expected nightly 0.2.0-nightly.5 release")?;
    assert_eq!(nightly_pick.version, "0.2.0-nightly.5");
    assert_eq!(nightly_pick.release_note.items.len(), 2);
    assert!(nightly_pick.expected_sha256.is_some());

    // Stable channel refuses a nightly-only catalog.
    let none_for_stable = select_candidate_release(
        nightly_only,
        "0.1.9",
        DesktopUpdateChannel::Latest,
        None,
        "windows",
        DesktopRuntimeArch::X64,
    )?;
    assert!(none_for_stable.is_none());
    Ok(())
}

#[test]
fn updater_sha256_verification_staging_and_channel_persistence() -> TestResult {
    let payload = b"romulus-verified-installer-bytes";
    let expected_hash = compute_sha256_hex(payload);

    assert_eq!(
        verify_sha256_digest(payload, &format!("sha256:{expected_hash}"))?,
        expected_hash
    );
    assert!(verify_sha256_digest(b"tampered", &expected_hash).is_err());
    assert!(verify_sha256_digest(payload, "not-a-sha256").is_err());

    let sums = format!(
        "0000000000000000000000000000000000000000000000000000000000000000  other.deb\n\
         {expected_hash} *./Romulus_0.2.0_amd64.deb\n"
    );
    assert_eq!(
        parse_sha256sums_for_asset(&sums, "Romulus_0.2.0_amd64.deb").as_deref(),
        Some(expected_hash.as_str())
    );

    let temp = tempfile::tempdir()?;
    let manager = UpdaterManager::new(temp.path(), "0.2.0-nightly.0", true);
    assert_eq!(manager.api_url(), ROMULUS_RELEASES_API_URL);
    assert_eq!(manager.state().channel, DesktopUpdateChannel::Nightly);

    // Channel switch persists atomically across manager restarts.
    manager.set_channel(DesktopUpdateChannel::Latest, Some("0.2.0".to_owned()), None)?;
    let reloaded = UpdaterManager::new(temp.path(), "0.2.0-nightly.0", true);
    assert_eq!(reloaded.state().channel, DesktopUpdateChannel::Latest);
    assert_eq!(
        reloaded.preferences().minimum_version.as_deref(),
        Some("0.2.0")
    );

    // Refuses to stage bytes when SHA-256 fails.
    assert!(
        reloaded
            .stage_verified_bytes(
                "0.2.0",
                "Romulus_0.2.0_x64.exe",
                b"corrupted",
                &expected_hash,
                None,
            )
            .is_err()
    );
    assert_eq!(reloaded.state().status, DesktopUpdateStatus::Idle);

    // Stages verified bytes cleanly and enforces `expected_version` during install.
    let staged_state = reloaded.stage_verified_bytes(
        "0.2.0",
        "Romulus_0.2.0_x64.exe",
        payload,
        &expected_hash,
        None,
    )?;
    assert_eq!(staged_state.status, DesktopUpdateStatus::Downloaded);
    assert_eq!(staged_state.downloaded_version.as_deref(), Some("0.2.0"));

    let wrong_version = reloaded.install_update(Some("0.2.1".to_owned()), None)?;
    assert!(!wrong_version.accepted);
    assert!(!wrong_version.completed);

    let right_version = reloaded.install_update(Some("0.2.0".to_owned()), None)?;
    assert!(right_version.accepted);
    assert!(right_version.completed);

    // Tampering with the staged artifact on disk is caught before install proceeds.
    let staged_path = reloaded
        .preferences()
        .staged_path
        .ok_or("expected staged_path to be recorded")?;
    std::fs::write(&staged_path, b"tampered-on-disk")?;
    let tampered_install = reloaded.install_update(Some("0.2.0".to_owned()), None)?;
    assert!(tampered_install.accepted);
    assert!(!tampered_install.completed);
    Ok(())
}

// -----------------------------------------------------------------------------
// In-place Electron -> Tauri v2 packaging hook verification
// -----------------------------------------------------------------------------

#[test]
fn packaging_upgrade_hooks_preserve_userdata_and_forbid_pattern_kills() -> TestResult {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    // Verify Debian preinst hook: pure LF, POSIX sh, detects existing installs, no pattern kills.
    let deb_hook_path = manifest_dir.join("linux").join("deb-before-install.sh");
    let deb_bytes = std::fs::read(&deb_hook_path)?;
    assert!(
        !deb_bytes.contains(&b'\r'),
        "linux/deb-before-install.sh must use pure LF line endings"
    );
    let deb_text = String::from_utf8(deb_bytes)?;
    assert!(deb_text.starts_with("#!/bin/sh\n"));
    assert!(deb_text.contains("set -eu"));
    assert!(deb_text.contains("/opt/Romulus"));
    assert!(deb_text.contains("dpkg-query"));
    assert!(deb_text.contains("statev2.sqlite"));
    assert!(!deb_text.contains("pkill"));
    assert!(!deb_text.contains("killall"));

    #[cfg(unix)]
    {
        let status = std::process::Command::new("sh")
            .arg("-n")
            .arg(&deb_hook_path)
            .status()?;
        assert!(status.success(), "linux/deb-before-install.sh failed sh -n");
    }

    // Verify Debian postinst hook: pure LF, POSIX sh, cleans obsolete Electron sidecars safely.
    let deb_post_path = manifest_dir.join("linux").join("deb-after-install.sh");
    let deb_post_bytes = std::fs::read(&deb_post_path)?;
    assert!(
        !deb_post_bytes.contains(&b'\r'),
        "linux/deb-after-install.sh must use pure LF line endings"
    );
    let deb_post_text = String::from_utf8(deb_post_bytes)?;
    assert!(deb_post_text.starts_with("#!/bin/sh\n"));
    assert!(deb_post_text.contains("set -eu"));
    assert!(deb_post_text.contains("/opt/Romulus/resources/app.asar"));
    assert!(!deb_post_text.contains("pkill"));
    assert!(!deb_post_text.contains("killall"));

    #[cfg(unix)]
    {
        let status = std::process::Command::new("sh")
            .arg("-n")
            .arg(&deb_post_path)
            .status()?;
        assert!(status.success(), "linux/deb-after-install.sh failed sh -n");
    }

    // Verify NSIS hook: defines Tauri v2 hooks + GUIINIT existing-install detection & prompt,
    // preserves statev2.sqlite, and never invokes pattern-based process termination.
    let nsis_hook_path = manifest_dir.join("nsis").join("hooks.nsh");
    let nsis_text = std::fs::read_to_string(&nsis_hook_path)?;
    assert!(nsis_text.contains("!define MUI_CUSTOMFUNCTION_GUIINIT RomulusOnGuiInit"));
    assert!(nsis_text.contains("9cb37c8b-a11a-5d10-b604-9f273f5a3a04"));
    assert!(nsis_text.contains("StrCpy $5 $2 8"));
    assert!(nsis_text.contains("Software\\$1"));
    assert!(nsis_text.contains("DeleteRegKey HKCU \"Software\\${ROMULUS_ELECTRON_GUID}\""));
    assert!(nsis_text.contains("dxcompiler.dll"));
    assert!(nsis_text.contains("resource-monitor"));
    assert!(nsis_text.contains("EnumRegKey"));
    assert!(nsis_text.contains("MessageBox MB_YESNO"));
    assert!(nsis_text.contains("!macro NSIS_HOOK_PREFINISHPAGE"));
    assert!(nsis_text.contains("!macro NSIS_HOOK_PREINSTALL"));
    assert!(nsis_text.contains("!macro NSIS_HOOK_POSTINSTALL"));
    assert!(nsis_text.contains("$LOCALAPPDATA\\Programs\\Romulus"));
    assert!(nsis_text.contains("$PROFILE\\.rom\\userdata\\statev2.sqlite"));
    assert!(nsis_text.contains("$APPDATA\\t3code-v2"));
    assert!(nsis_text.contains("$LOCALAPPDATA\\romulus-updater"));
    assert!(nsis_text.contains("$LOCALAPPDATA\\t3code-updater"));
    assert!(!nsis_text.to_ascii_lowercase().contains("taskkill"));

    // Verify desktop shell startup config: main window starts hidden with a dark native background
    // (revealed cleanly once React paints, with a guaranteed fallback reveal timer in lib.rs),
    // Windows creates a borderless dark window from the start via `tauri.windows.conf.json`,
    // unused tauri-plugin-updater is NOT registered, and single-instance is registered first.
    let tauri_conf = std::fs::read_to_string(manifest_dir.join("tauri.conf.json"))?;
    assert!(tauri_conf.contains("\"visible\": false"));
    assert!(tauri_conf.contains("\"backgroundColor\": \"#07090f\""));
    assert!(tauri_conf.contains("\"frontendDist\": \"../../web/dist\""));
    assert!(tauri_conf.contains("\"titleBarStyle\": \"Overlay\""));
    assert!(tauri_conf.contains("\"hiddenTitle\": true"));
    assert!(tauri_conf.contains("\"compression\": \"lzma\""));
    assert!(tauri_conf.contains("http://ipc.localhost"));
    assert!(tauri_conf.contains("'wasm-unsafe-eval'"));
    assert!(tauri_conf.contains("\"installerIcon\": \"./icons/icon.ico\""));
    assert!(tauri_conf.contains("\"sidebarImage\": \"./nsis/sidebar.bmp\""));
    assert!(tauri_conf.contains("\"headerImage\": \"./nsis/header.bmp\""));
    assert!(tauri_conf.contains("\"background\": \"./dmg/dmg-background.png\""));
    let tauri_win_conf = std::fs::read_to_string(manifest_dir.join("tauri.windows.conf.json"))?;
    assert!(tauri_win_conf.contains("\"decorations\": true"));
    assert!(tauri_win_conf.contains("\"shadow\": true"));
    assert!(tauri_win_conf.contains("\"visible\": false"));
    assert!(tauri_win_conf.contains("\"backgroundColor\": \"#07090f\""));
    let lib_rs = std::fs::read_to_string(manifest_dir.join("src").join("lib.rs"))?;
    assert!(!lib_rs.contains("tauri_plugin_updater"));
    let single_idx = lib_rs
        .find("tauri_plugin_single_instance::init")
        .ok_or("expected single-instance plugin registration")?;
    let dialog_idx = lib_rs
        .find("tauri_plugin_dialog::init")
        .ok_or("expected dialog plugin registration")?;
    assert!(
        single_idx < dialog_idx,
        "single-instance plugin must be registered before other plugins"
    );
    assert!(!lib_rs.contains("StateFlags::VISIBLE"));
    assert!(!lib_rs.contains("StateFlags::DECORATIONS"));
    assert!(lib_rs.contains("#[cfg(target_os = \"macos\")]"));
    assert!(lib_rs.contains("windows_frame::install_borderless_native_frame"));
    assert!(lib_rs.contains("desktop_start_window_drag"));
    assert!(lib_rs.contains("updater::start_background_update_poller"));
    assert!(lib_rs.contains("window.set_background_color"));
    assert!(lib_rs.contains("fallback_window"));
    assert!(manifest_dir.join("nsis").join("sidebar.bmp").is_file());
    assert!(manifest_dir.join("nsis").join("header.bmp").is_file());
    assert!(
        manifest_dir
            .join("dmg")
            .join("dmg-background.png")
            .is_file()
    );
    assert!(
        manifest_dir
            .join("linux")
            .join("com.lucasram20.romulus.metainfo.xml")
            .is_file()
    );
    Ok(())
}

#[test]
fn updater_selects_fitting_platform_and_format_assets_from_full_release_matrix() -> TestResult {
    let mk_asset = |name: &str| GitHubReleaseAsset {
        name: name.to_owned(),
        browser_download_url: format!(
            "https://github.com/lucasram20/Romulus/releases/download/v0.2.8/{name}"
        ),
        size: 1024,
        content_type: None,
        digest: Some(format!("sha256:{}", compute_sha256_hex(name.as_bytes()))),
    };

    // Mirrors the exact alphabetical asset list uploaded by `.github/workflows/release.yml`.
    let full_matrix = vec![
        mk_asset("rom-0.2.8-darwin-arm64.tar.gz"),
        mk_asset("rom-0.2.8-linux-x64.tar.gz"),
        mk_asset("rom-0.2.8-win32-x64.zip"),
        mk_asset("Romulus-0.2.8-amd64.deb"),
        mk_asset("Romulus-0.2.8-android-arm64.apk"),
        mk_asset("Romulus-0.2.8-arm64.dmg"),
        mk_asset("Romulus-0.2.8-arm64.zip"),
        mk_asset("Romulus-0.2.8-ios-unsigned.ipa"),
        mk_asset("Romulus-0.2.8-x86_64.AppImage"),
        mk_asset("Romulus-Setup-0.2.8-x64.exe"),
        mk_asset("SHA256SUMS"),
    ];

    // Windows x64 picks the NSIS installer, never the CLI zip or mobile builds.
    let win = select_platform_asset_with_linux_kind(
        &full_matrix,
        "windows",
        DesktopRuntimeArch::X64,
        LinuxPackageKind::Deb,
    )
    .ok_or("expected Windows x64 asset")?;
    assert_eq!(win.name, "Romulus-Setup-0.2.8-x64.exe");

    // macOS arm64 prefers the `.zip` `.app` bundle for seamless in-place swap, never the CLI archive.
    let mac = select_platform_asset_with_linux_kind(
        &full_matrix,
        "macos",
        DesktopRuntimeArch::Arm64,
        LinuxPackageKind::Deb,
    )
    .ok_or("expected macOS arm64 asset")?;
    assert_eq!(mac.name, "Romulus-0.2.8-arm64.zip");

    // macOS falls back to `.dmg` when `.zip` is absent.
    let mac_dmg_only: Vec<GitHubReleaseAsset> = full_matrix
        .iter()
        .filter(|asset| asset.name != "Romulus-0.2.8-arm64.zip")
        .cloned()
        .collect();
    let mac_fallback = select_platform_asset_with_linux_kind(
        &mac_dmg_only,
        "macos",
        DesktopRuntimeArch::Arm64,
        LinuxPackageKind::Deb,
    )
    .ok_or("expected macOS arm64 DMG fallback")?;
    assert_eq!(mac_fallback.name, "Romulus-0.2.8-arm64.dmg");

    // Linux AppImage prefers `.AppImage` even though `.deb` sorts earlier alphabetically.
    let linux_appimage = select_platform_asset_with_linux_kind(
        &full_matrix,
        "linux",
        DesktopRuntimeArch::X64,
        LinuxPackageKind::AppImage,
    )
    .ok_or("expected Linux x64 AppImage asset")?;
    assert_eq!(linux_appimage.name, "Romulus-0.2.8-x86_64.AppImage");

    // Linux Deb installation prefers `.deb`.
    let linux_deb = select_platform_asset_with_linux_kind(
        &full_matrix,
        "linux",
        DesktopRuntimeArch::X64,
        LinuxPackageKind::Deb,
    )
    .ok_or("expected Linux x64 Deb asset")?;
    assert_eq!(linux_deb.name, "Romulus-0.2.8-amd64.deb");

    // Opposite architecture is never mistakenly selected.
    assert!(
        select_platform_asset_with_linux_kind(
            &full_matrix,
            "macos",
            DesktopRuntimeArch::X64,
            LinuxPackageKind::Deb,
        )
        .is_none()
    );
    assert!(
        select_platform_asset_with_linux_kind(
            &full_matrix,
            "windows",
            DesktopRuntimeArch::Arm64,
            LinuxPackageKind::Deb,
        )
        .is_none()
    );

    // Partially uploaded newer release without a Windows asset is skipped in favor of the newest
    // release that actually has a fitting Windows installer.
    let releases = vec![
        GitHubRelease {
            tag_name: "v0.2.9".to_owned(),
            name: Some("Romulus v0.2.9".to_owned()),
            body: Some("- macOS only so far".to_owned()),
            draft: false,
            prerelease: false,
            published_at: Some("2026-12-11T00:00:00Z".to_owned()),
            html_url: None,
            assets: vec![mk_asset("Romulus-0.2.9-arm64.zip")],
        },
        GitHubRelease {
            tag_name: "v0.2.8".to_owned(),
            name: Some("Romulus v0.2.8".to_owned()),
            body: Some("- Full cross-platform release".to_owned()),
            draft: false,
            prerelease: false,
            published_at: Some("2026-12-10T00:00:00Z".to_owned()),
            html_url: None,
            assets: full_matrix,
        },
    ];

    let selected = select_candidate_release_for_package(
        &releases,
        "0.2.7",
        DesktopUpdateChannel::Latest,
        None,
        "windows",
        DesktopRuntimeArch::X64,
        LinuxPackageKind::Deb,
    )?
    .ok_or("expected v0.2.8 for Windows x64")?;
    assert_eq!(selected.version, "0.2.8");
    assert_eq!(
        selected.asset_name.as_deref(),
        Some("Romulus-Setup-0.2.8-x64.exe")
    );
    assert_eq!(selected.release_notes.len(), 1);

    // Startup cleans up stale staged files once the app has upgraded to that version.
    let temp = tempfile::tempdir()?;
    let payload = b"staged-v028";
    let hash = compute_sha256_hex(payload);
    let old_manager = UpdaterManager::new(temp.path(), "0.2.7", true);
    old_manager.stage_verified_bytes(
        "0.2.8",
        "Romulus-Setup-0.2.8-x64.exe",
        payload,
        &hash,
        None,
    )?;
    let staged_path = old_manager
        .preferences()
        .staged_path
        .ok_or("expected staged path")?;
    assert!(staged_path.is_file());

    let upgraded_manager = UpdaterManager::new(temp.path(), "0.2.8", true);
    assert_eq!(upgraded_manager.state().status, DesktopUpdateStatus::Idle);
    assert!(upgraded_manager.preferences().staged_version.is_none());
    assert!(!staged_path.exists());
    Ok(())
}
