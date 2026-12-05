//! Headless unit and integration tests for Track 4D (`snapshot` and `speech` subsystems).

use std::error::Error;
use std::fs;
use std::path::PathBuf;

use base64::Engine as _;
use rom_desktop::error::DesktopError;
use rom_desktop::snapshot::{
    CaptureBackendKind, CaptureConfigOperation, DEFAULT_APP_ID, DesktopCaptureConfigRequest,
    DesktopCaptureExtensionStatus, DesktopSnapShotAnimationDestination, DesktopSnapShotEvent,
    DesktopSnapShotMode, GNOME_EXTENSION_UUID, SnapShotAnimationDetails, SnapShotKeyChord,
    SnapShotManager, SnapShotModifier, SnapShotShortcut, SnapShotSource, SnapShotViewportFrame,
    apply_capture_config, check_shortcut_availability, check_snap_shot_shortcut_for_backend,
    detect_capture_backend, inspect_gnome_extension, install_gnome_extension_bundle,
    parse_png_dimensions, preview_capture_config, validate_snap_shot_id,
};
use rom_desktop::speech::{
    AppleSpeechErrorCode, AppleSpeechManager, CustomWordReplacement, DesktopAppleSpeechResult,
    SpeechPostProcessConfig, encode_speech_wav,
};
use tempfile::tempdir;

type TestResult = Result<(), Box<dyn Error>>;

/// Builds a minimal valid PNG header (signature + IHDR chunk) with the requested dimensions.
fn minimal_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(33);
    bytes.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // PNG signature
    bytes.extend_from_slice(&13_u32.to_be_bytes()); // IHDR length
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    bytes.extend_from_slice(&[0, 0, 0, 0]); // placeholder CRC
    bytes
}

#[test]
fn detect_capture_backend_covers_all_desktop_platforms_and_headless_linux() {
    assert_eq!(
        detect_capture_backend("macos", None, None, None),
        CaptureBackendKind::MacOs
    );
    assert_eq!(
        detect_capture_backend("darwin", None, None, None),
        CaptureBackendKind::MacOs
    );
    assert_eq!(
        detect_capture_backend("windows", None, None, None),
        CaptureBackendKind::Windows
    );
    assert_eq!(
        detect_capture_backend("win32", None, None, None),
        CaptureBackendKind::Windows
    );

    assert_eq!(
        detect_capture_backend("linux", Some("Hyprland"), Some("wayland-1"), Some("sig-42")),
        CaptureBackendKind::LinuxHyprland
    );
    assert_eq!(
        detect_capture_backend("linux", None, Some("wayland-1"), Some("sig-only")),
        CaptureBackendKind::LinuxHyprland
    );
    assert_eq!(
        detect_capture_backend("linux", Some("KDE"), Some("wayland-0"), None),
        CaptureBackendKind::LinuxKde
    );
    assert_eq!(
        detect_capture_backend("linux", Some("plasma"), Some("wayland-0"), None),
        CaptureBackendKind::LinuxKde
    );
    assert_eq!(
        detect_capture_backend("linux", Some("ubuntu:GNOME"), Some("wayland-0"), None),
        CaptureBackendKind::LinuxGnome
    );
    assert_eq!(
        detect_capture_backend("linux", Some("GNOME"), Some("wayland-0"), None),
        CaptureBackendKind::LinuxGnome
    );
    assert_eq!(
        detect_capture_backend("linux", Some("niri"), Some("wayland-0"), None),
        CaptureBackendKind::LinuxNiri
    );

    // Headless Linux and X11 sessions without Wayland are unsupported.
    assert_eq!(
        detect_capture_backend("linux", None, None, None),
        CaptureBackendKind::Unsupported
    );
    assert_eq!(
        detect_capture_backend("linux", Some("KDE"), None, None),
        CaptureBackendKind::Unsupported
    );
    assert_eq!(
        detect_capture_backend("linux", Some("GNOME"), None, None),
        CaptureBackendKind::Unsupported
    );
    assert_eq!(
        detect_capture_backend("freebsd", Some("KDE"), Some("wayland-0"), None),
        CaptureBackendKind::Unsupported
    );

    assert_eq!(
        CaptureBackendKind::MacOs.mode(),
        DesktopSnapShotMode::Direct
    );
    assert_eq!(
        CaptureBackendKind::Windows.mode(),
        DesktopSnapShotMode::Direct
    );
    assert_eq!(
        CaptureBackendKind::LinuxHyprland.mode(),
        DesktopSnapShotMode::Portal
    );
    assert_eq!(
        CaptureBackendKind::LinuxKde.mode(),
        DesktopSnapShotMode::Portal
    );
    assert_eq!(
        CaptureBackendKind::LinuxGnome.mode(),
        DesktopSnapShotMode::Portal
    );
    assert_eq!(
        CaptureBackendKind::Unsupported.mode(),
        DesktopSnapShotMode::Unavailable
    );
}

#[test]
fn snapshot_manager_pending_queue_lifecycle_and_path_traversal_rejection() -> TestResult {
    let temp = tempdir()?;
    let manager = SnapShotManager::with_backend(temp.path(), CaptureBackendKind::Windows);

    assert!(manager.list_pending()?.is_empty());
    assert!(!manager.is_shortcut_suppressed());
    manager.set_shortcut_suppressed(true);
    assert!(manager.is_shortcut_suppressed());
    manager.set_shortcut_suppressed(false);
    assert!(!manager.is_shortcut_suppressed());

    let png = minimal_png_bytes(640, 480);
    assert_eq!(parse_png_dimensions(&png), Some((640, 480)));

    let mut source_first = SnapShotSource::new("Terminal", "bash — ~/repo");
    source_first.captured_at = "2026-12-05T10:00:00Z".to_owned();
    let mut source_second = SnapShotSource::new("Browser", "Romulus Docs");
    source_second.captured_at = "2026-12-05T10:01:00Z".to_owned();

    let second = manager.add_pending(Some("snap-second"), &png, source_second)?;
    let first = manager.add_pending(Some("snap-first"), &png, source_first)?;

    assert_eq!(first.id, "snap-first");
    assert_eq!(first.mime_type, "image/png");
    assert_eq!(first.width, Some(640));
    assert_eq!(first.height, Some(480));
    assert_eq!(second.id, "snap-second");

    // Chronological sorting by captured_at.
    let pending = manager.list_pending()?;
    assert_eq!(pending.len(), 2);
    assert_eq!(
        pending.first().map(|item| item.id.as_str()),
        Some("snap-first")
    );
    assert_eq!(
        pending.get(1).map(|item| item.id.as_str()),
        Some("snap-second")
    );

    // Read returns base64 data URL, MIME type, size, and parsed PNG dimensions.
    let loaded = manager.read("snap-first")?;
    assert_eq!(loaded.id, "snap-first");
    assert_eq!(loaded.mime_type, "image/png");
    assert_eq!(loaded.size_bytes, png.len() as u64);
    assert_eq!(loaded.width, Some(640));
    assert_eq!(loaded.height, Some(480));
    assert!(loaded.data_url.starts_with("data:image/png;base64,"));
    let decoded = base64::engine::general_purpose::STANDARD.decode(loaded.base64_payload())?;
    assert_eq!(decoded, png);

    // Animation destination lifecycle: set -> read -> dismiss.
    let dest = DesktopSnapShotAnimationDestination {
        id: "snap-first".to_owned(),
        viewport_frame: SnapShotViewportFrame {
            x: 120.0,
            y: 340.0,
            width: 208.0,
            height: 112.0,
        },
        background_color: "#111111".to_owned(),
        border_color: "#333333".to_owned(),
        border_width: 1.0,
        corner_radius: 8.0,
        details: Some(SnapShotAnimationDetails {
            app_name: "Terminal".to_owned(),
            window_title: "bash — ~/repo".to_owned(),
            app_icon_data_url: None,
        }),
    };
    manager.set_animation_destination(dest.clone())?;
    assert_eq!(manager.animation_destination("snap-first"), Some(dest));
    manager.dismiss_animation("snap-first")?;
    assert_eq!(manager.animation_destination("snap-first"), None);

    // Acknowledge deletes persisted PNG + JSON files cleanly.
    let png_file = manager.snapshots_dir().join("snap-first.png");
    let json_file = manager.snapshots_dir().join("snap-first.json");
    assert!(png_file.is_file());
    assert!(json_file.is_file());

    manager.acknowledge("snap-first")?;
    assert!(!png_file.exists());
    assert!(!json_file.exists());
    assert!(matches!(
        manager.read("snap-first"),
        Err(DesktopError::NotFound(_))
    ));
    assert_eq!(manager.list_pending()?.len(), 1);

    // Strict ID validation rejects path traversal and invalid characters across all operations.
    for bad_id in [
        "../secret",
        "..\\secret",
        "nested/capture",
        "nested\\capture",
        "..",
        ".",
        "",
        "snap.png",
        "bad id",
    ] {
        assert!(
            matches!(
                validate_snap_shot_id(bad_id),
                Err(DesktopError::InvalidInput(_))
            ),
            "expected InvalidInput for id '{bad_id}'"
        );
        assert!(matches!(
            manager.add_pending(Some(bad_id), &png, SnapShotSource::new("App", "Title")),
            Err(DesktopError::InvalidInput(_))
        ));
        assert!(matches!(
            manager.read(bad_id),
            Err(DesktopError::InvalidInput(_))
        ));
        assert!(matches!(
            manager.dismiss_animation(bad_id),
            Err(DesktopError::InvalidInput(_))
        ));
        assert!(matches!(
            manager.acknowledge(bad_id),
            Err(DesktopError::InvalidInput(_))
        ));
    }

    Ok(())
}

#[test]
fn preview_and_apply_capture_config_for_hyprland_is_idempotent_and_preserves_unrelated_lines()
-> TestResult {
    let temp = tempdir()?;
    let conf_path = temp.path().join("hyprland.conf");
    let original =
        "# Keep my Hyprland preferences\n$mainMod = SUPER\nbind = $mainMod, Q, exec, kitty\n";
    fs::write(&conf_path, original)?;

    // Install default binding.
    let install_req = DesktopCaptureConfigRequest {
        operation: CaptureConfigOperation::Install,
        choose_file: false,
        shortcut: None,
    };
    let preview = preview_capture_config(
        CaptureBackendKind::LinuxHyprland,
        &conf_path,
        DEFAULT_APP_ID,
        &install_req,
    )?;
    assert_eq!(preview.shortcut, "Ctrl+Shift+2");
    assert!(preview.after.starts_with(original));
    assert!(
        preview
            .after
            .contains("bind = CTRL SHIFT, 2, global, com.lucasram20.romulus:capture-window")
    );

    let applied = apply_capture_config(&preview)?;
    let backup_path = applied
        .backup_path
        .as_deref()
        .map(PathBuf::from)
        .ok_or("expected backup_path on non-empty change")?;
    assert_eq!(fs::read_to_string(&backup_path)?, original);
    let after_install = fs::read_to_string(&conf_path)?;
    assert_eq!(after_install, preview.after);

    // Second install is 100% idempotent (no duplicate line, no backup file).
    let second_preview = preview_capture_config(
        CaptureBackendKind::LinuxHyprland,
        &conf_path,
        DEFAULT_APP_ID,
        &install_req,
    )?;
    assert_eq!(second_preview.before, second_preview.after);
    let second_applied = apply_capture_config(&second_preview)?;
    assert_eq!(second_applied.backup_path, None);

    // Rebind to a new shortcut without touching unrelated lines.
    let rebind_req = DesktopCaptureConfigRequest {
        operation: CaptureConfigOperation::Install,
        choose_file: false,
        shortcut: Some("Ctrl+Alt+Y".to_owned()),
    };
    let rebind_preview = preview_capture_config(
        CaptureBackendKind::LinuxHyprland,
        &conf_path,
        DEFAULT_APP_ID,
        &rebind_req,
    )?;
    assert!(
        rebind_preview
            .after
            .contains("bind = CTRL ALT, Y, global, com.lucasram20.romulus:capture-window")
    );
    assert!(!rebind_preview.after.contains("CTRL SHIFT, 2"));
    assert!(
        rebind_preview
            .after
            .contains("bind = $mainMod, Q, exec, kitty")
    );
    let _ = apply_capture_config(&rebind_preview)?;

    // Drift detection refuses to apply a stale preview after external modification.
    let stale_preview = preview_capture_config(
        CaptureBackendKind::LinuxHyprland,
        &conf_path,
        DEFAULT_APP_ID,
        &DesktopCaptureConfigRequest {
            operation: CaptureConfigOperation::Remove,
            choose_file: false,
            shortcut: None,
        },
    )?;
    fs::write(
        &conf_path,
        format!("{}\n# external edit\n", stale_preview.before),
    )?;
    assert!(matches!(
        apply_capture_config(&stale_preview),
        Err(DesktopError::InvalidInput(_))
    ));

    // Fresh remove cleanly drops only Romulus's line.
    let remove_preview = preview_capture_config(
        CaptureBackendKind::LinuxHyprland,
        &conf_path,
        DEFAULT_APP_ID,
        &DesktopCaptureConfigRequest {
            operation: CaptureConfigOperation::Remove,
            choose_file: false,
            shortcut: None,
        },
    )?;
    let _ = apply_capture_config(&remove_preview)?;
    let final_contents = fs::read_to_string(&conf_path)?;
    assert!(!final_contents.contains("com.lucasram20.romulus:capture-window"));
    assert!(final_contents.contains("# Keep my Hyprland preferences"));
    assert!(final_contents.contains("bind = $mainMod, Q, exec, kitty"));

    // Conflict detection catches reversed modifier order on an existing bind.
    let conflict_path = temp.path().join("conflict.conf");
    fs::write(&conflict_path, "bind = SHIFT CTRL, 2, exec, kitty\n")?;
    let conflict = preview_capture_config(
        CaptureBackendKind::LinuxHyprland,
        &conflict_path,
        DEFAULT_APP_ID,
        &install_req,
    );
    assert!(matches!(conflict, Err(DesktopError::InvalidInput(_))));

    Ok(())
}

#[test]
fn preview_and_apply_capture_config_for_kde_is_idempotent_and_preserves_other_sections()
-> TestResult {
    let temp = tempdir()?;
    let rc_path = temp.path().join("kglobalshortcutsrc");
    let original = "[kwin]\n_k_friendly_name=KWin\nWindow Close=Alt+F4,Alt+F4,Close Window\n\n[plasmashell]\n_k_friendly_name=Plasma\nactivate task manager entry 1=Meta+1,Meta+1,Activate Task Manager Entry 1\n";
    fs::write(&rc_path, original)?;

    let manager = SnapShotManager::with_backend(temp.path(), CaptureBackendKind::LinuxKde);
    let install_req = DesktopCaptureConfigRequest {
        operation: CaptureConfigOperation::Install,
        choose_file: false,
        shortcut: Some("Ctrl+Shift+2".to_owned()),
    };

    let preview = manager
        .preview_config(&install_req, Some(&rc_path))?
        .ok_or("expected KDE config preview")?;
    assert!(preview.after.contains("[kwin]"));
    assert!(preview.after.contains("[plasmashell]"));
    assert!(preview.after.contains("[com.lucasram20.romulus.desktop]"));
    assert!(
        preview
            .after
            .contains("capture-window=Ctrl+Shift+2,Ctrl+Shift+2,Take SnapShot")
    );

    let applied = manager.apply_config(&preview.id)?;
    assert!(applied.backup_path.is_some());
    // Preview IDs are single-use.
    assert!(matches!(
        manager.apply_config(&preview.id),
        Err(DesktopError::NotFound(_))
    ));

    // Re-running install with the same shortcut is idempotent.
    let second_preview = manager
        .preview_config(&install_req, Some(&rc_path))?
        .ok_or("expected second KDE config preview")?;
    assert_eq!(second_preview.before, second_preview.after);
    let second_applied = manager.apply_config(&second_preview.id)?;
    assert_eq!(second_applied.backup_path, None);

    // Conflict detection refuses a shortcut already bound in [kwin].
    let conflict_req = DesktopCaptureConfigRequest {
        operation: CaptureConfigOperation::Install,
        choose_file: false,
        shortcut: Some("Alt+F4".to_owned()),
    };
    assert!(matches!(
        manager.preview_config(&conflict_req, Some(&rc_path)),
        Err(DesktopError::InvalidInput(_))
    ));

    // Remove cleans up Romulus's section and leaves [kwin] and [plasmashell] untouched.
    let remove_preview = manager
        .preview_config(
            &DesktopCaptureConfigRequest {
                operation: CaptureConfigOperation::Remove,
                choose_file: false,
                shortcut: None,
            },
            Some(&rc_path),
        )?
        .ok_or("expected remove KDE config preview")?;
    let _ = manager.apply_config(&remove_preview.id)?;
    let restored = fs::read_to_string(&rc_path)?;
    assert_eq!(restored, original);

    Ok(())
}

#[test]
fn gnome_extension_bundle_install_and_inspection_uses_explicit_directories() -> TestResult {
    let temp = tempdir()?;
    let bundle_dir = temp.path().join("bundle");
    let data_home = temp.path().join("data");
    fs::create_dir_all(&bundle_dir)?;
    fs::write(
        bundle_dir.join("metadata.json"),
        format!(r#"{{"uuid":"{GNOME_EXTENSION_UUID}","version":3}}"#),
    )?;
    fs::write(bundle_dir.join("extension.js"), "export default class {}")?;
    fs::write(
        bundle_dir.join("bundle.json"),
        format!(r#"{{"uuid":"{GNOME_EXTENSION_UUID}","files":["metadata.json","extension.js"]}}"#),
    )?;

    let before = inspect_gnome_extension(Some(&bundle_dir), &data_home);
    assert_eq!(before.status, DesktopCaptureExtensionStatus::NotInstalled);

    let installed_dir = install_gnome_extension_bundle(&bundle_dir, &data_home)?;
    assert!(installed_dir.join("metadata.json").is_file());
    assert!(installed_dir.join("extension.js").is_file());

    let after = inspect_gnome_extension(Some(&bundle_dir), &data_home);
    assert_eq!(after.status, DesktopCaptureExtensionStatus::Enabled);
    Ok(())
}

#[test]
fn check_shortcut_availability_validates_combos_and_rejects_conflicts() {
    assert!(check_shortcut_availability("Ctrl+Shift+2").available);
    assert!(check_shortcut_availability("Super+Alt+S").available);
    assert!(check_shortcut_availability("Ctrl+Alt+F12").available);
    assert!(check_shortcut_availability("Ctrl+Shift+Space").available);

    for invalid in [
        "",
        "2",
        "Ctrl+",
        "+A",
        "Ctrl+Ctrl+A",
        "Ctrl+A+B",
        "Ctrl+;\nexec",
        "Shift+A",
        "Ctrl+C",
        "Alt+Tab",
        "Meta+L",
        "Mod+Q",
    ] {
        let result = check_shortcut_availability(invalid);
        assert!(
            !result.available,
            "expected shortcut '{invalid}' to be unavailable"
        );
        assert!(result.message.is_some());
    }

    // Backend-aware check for wire-level SnapShotShortcut union.
    assert!(
        check_snap_shot_shortcut_for_backend(
            &SnapShotShortcut::BothShiftKeys,
            CaptureBackendKind::MacOs
        )
        .available
    );
    assert!(
        !check_snap_shot_shortcut_for_backend(
            &SnapShotShortcut::BothShiftKeys,
            CaptureBackendKind::LinuxKde
        )
        .available
    );
    assert!(
        !check_snap_shot_shortcut_for_backend(
            &SnapShotShortcut::ModifierPair {
                modifier: SnapShotModifier::Alt
            },
            CaptureBackendKind::Unsupported
        )
        .available
    );
    assert!(
        check_snap_shot_shortcut_for_backend(
            &SnapShotShortcut::KeyChord(SnapShotKeyChord {
                key: "2".to_owned(),
                meta_key: false,
                ctrl_key: true,
                shift_key: true,
                alt_key: false,
                mod_key: false,
            }),
            CaptureBackendKind::Windows
        )
        .available
    );
}

#[test]
fn snapshot_wire_types_roundtrip_exact_contract_json() -> TestResult {
    let both = serde_json::to_string(&SnapShotShortcut::BothShiftKeys)?;
    assert_eq!(both, r#"{"kind":"both-shift-keys"}"#);
    assert_eq!(
        serde_json::from_str::<SnapShotShortcut>(&both)?,
        SnapShotShortcut::BothShiftKeys
    );

    let pair = serde_json::to_string(&SnapShotShortcut::ModifierPair {
        modifier: SnapShotModifier::Control,
    })?;
    assert_eq!(pair, r#"{"kind":"modifier-pair","modifier":"control"}"#);
    assert_eq!(
        serde_json::from_str::<SnapShotShortcut>(&pair)?,
        SnapShotShortcut::ModifierPair {
            modifier: SnapShotModifier::Control
        }
    );

    let chord = SnapShotShortcut::KeyChord(SnapShotKeyChord {
        key: "2".to_owned(),
        meta_key: false,
        ctrl_key: true,
        shift_key: true,
        alt_key: false,
        mod_key: false,
    });
    let chord_json = serde_json::to_string(&chord)?;
    assert_eq!(
        serde_json::from_str::<SnapShotShortcut>(&chord_json)?,
        chord
    );

    let event = serde_json::to_string(&DesktopSnapShotEvent::ShortcutChanged)?;
    assert_eq!(event, r#"{"type":"shortcut-changed"}"#);
    Ok(())
}

#[tokio::test]
async fn apple_speech_manager_non_macos_and_missing_helper_degrade_gracefully() -> TestResult {
    let temp = tempdir()?;

    for os in ["windows", "linux"] {
        let manager = AppleSpeechManager::with_platform(temp.path(), os, None);
        assert!(!manager.is_macos());
        assert!(manager.supported_locales(None).await.is_empty());
        assert_eq!(
            manager.prepare("en-US", None).await,
            DesktopAppleSpeechResult::unavailable()
        );
        let valid_pcm = [0.0_f32, 0.5_f32, -0.5_f32]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<u8>>();
        assert_eq!(
            manager.transcribe("en-US", &valid_pcm, None).await,
            DesktopAppleSpeechResult::unavailable()
        );
        // Invalid PCM fails fast; invalid locale returns unsupported-locale.
        assert_eq!(
            manager.transcribe("en-US", &[], None).await,
            DesktopAppleSpeechResult::failed()
        );
        assert_eq!(
            manager.prepare("--invalid", None).await,
            DesktopAppleSpeechResult::unsupported_locale()
        );
    }

    // macOS without a compiled helper binary never panics and reports unavailable cleanly.
    let missing_helper = temp.path().join("does-not-exist-apple-speech");
    let mac_manager = AppleSpeechManager::with_platform(temp.path(), "macos", Some(missing_helper));
    assert!(mac_manager.is_macos());
    assert!(mac_manager.resolve_helper_path(None).is_none());
    assert!(mac_manager.supported_locales(None).await.is_empty());
    assert_eq!(
        mac_manager.prepare("en-US", None).await,
        DesktopAppleSpeechResult::unavailable()
    );

    // Wire JSON shape matches packages/contracts/src/ipc.ts DesktopAppleSpeechResultSchema.
    assert_eq!(
        serde_json::to_string(&DesktopAppleSpeechResult::ok("en-US"))?,
        r#"{"ok":true,"value":"en-US"}"#
    );
    assert_eq!(
        serde_json::to_string(&DesktopAppleSpeechResult::unavailable())?,
        r#"{"ok":false,"code":"unavailable"}"#
    );
    let parsed: DesktopAppleSpeechResult =
        serde_json::from_str(r#"{"ok":false,"code":"unsupported-locale"}"#)?;
    assert_eq!(
        parsed.error_code(),
        Some(AppleSpeechErrorCode::UnsupportedLocale)
    );

    Ok(())
}

#[test]
fn apple_speech_post_processing_wav_encoding_and_audio_service_reset() -> TestResult {
    let temp = tempdir()?;
    let manager = AppleSpeechManager::with_platform(temp.path(), "linux", None);

    // Deterministic transcript post-processing via rom_runtime::speech::SpeechPostProcessor.
    manager.set_post_process_config(SpeechPostProcessConfig {
        strip_filler_words: true,
        custom_words: vec![
            CustomWordReplacement {
                from: "rom ulus".to_owned(),
                to: "Romulus".to_owned(),
            },
            CustomWordReplacement {
                from: "tauri".to_owned(),
                to: "Tauri".to_owned(),
            },
        ],
        extra_fillers: Vec::new(),
    });
    let cleaned = manager.post_process_transcript("Um, uh, build rom ulus with tauri, hmm.");
    assert_eq!(cleaned, "build Romulus with Tauri.");

    // SpeechModelStore rooted inside temp state_dir never touches live userdata.
    let store = manager.model_store();
    assert_eq!(
        store.models_dir(),
        temp.path().join("speech").join("models")
    );
    assert!(store.list_models()?.is_empty());

    // Float32 PCM to 16-bit 16 kHz mono WAV conversion matches AppleSpeech.ts.
    let samples = [0.0_f32, 1.0_f32, -1.0_f32, 2.0_f32];
    let pcm: Vec<u8> = samples.into_iter().flat_map(f32::to_le_bytes).collect();
    let wav = encode_speech_wav(&pcm)?;
    assert_eq!(wav.get(0..4), Some(b"RIFF".as_slice()));
    assert_eq!(wav.get(8..12), Some(b"WAVE".as_slice()));
    assert_eq!(wav.len(), 44 + samples.len() * 2);
    let sample_bytes = |idx: usize| -> Result<i16, Box<dyn Error>> {
        let start = 44 + idx * 2;
        let pair: [u8; 2] = wav
            .get(start..start + 2)
            .ok_or("missing sample")?
            .try_into()?;
        Ok(i16::from_le_bytes(pair))
    };
    assert_eq!(sample_bytes(0)?, 0);
    assert_eq!(sample_bytes(1)?, 32_767);
    assert_eq!(sample_bytes(2)?, -32_767);
    assert_eq!(sample_bytes(3)?, 32_767);

    // Audio service restart cleanly cancels tracked handles and invalidates cached locales.
    manager.set_cached_locales(vec!["en-US".to_owned(), "fr-FR".to_owned()]);
    let (_handle_id, mut cancel_rx) = manager.register_active_handle();
    let before = manager.audio_service_state();
    assert_eq!(before.restart_count, 0);
    assert_eq!(before.generation, 0);
    assert_eq!(before.active_handles, 1);
    assert_eq!(before.last_restarted_at, None);

    assert!(manager.restart_audio_service());
    assert!(cancel_rx.try_recv().is_ok());
    assert_eq!(manager.cached_locales(), None);

    let after = manager.audio_service_state();
    assert_eq!(after.restart_count, 1);
    assert_eq!(after.generation, 1);
    assert_eq!(after.active_handles, 0);
    assert!(after.last_restarted_at.is_some());

    Ok(())
}
