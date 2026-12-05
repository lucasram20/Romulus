//! Integration tests for `rom_runtime::{assets, monitor, traces}`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use chrono::{Duration, Utc};
use http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    X_CONTENT_TYPE_OPTIONS,
};
use rom_runtime::RuntimeError;
use rom_runtime::assets::{
    ASSET_CACHE_CONTROL, ASSET_ROUTE_PREFIX, AssetSigner, AttachmentStore,
    DOWNLOAD_CONTENT_SECURITY_POLICY, HTML_CONTENT_SECURITY_POLICY, SVG_CONTENT_SECURITY_POLICY,
    SignAssetOptions, asset_response_headers, download_content_disposition,
    is_preview_asset_extension, is_safe_download_mime_type, resolve_html_subresource,
    safe_attachment_extension,
};
use rom_runtime::monitor::{
    HostResourceSnapshot, REDACTED, ResourceHistory, ResourceMonitor, redact_process_argv,
    redact_process_command,
};
use rom_runtime::traces::{
    AnalyticsFacade, LocalTraceWriter, SERVER_TRACE_FILE_NAME, TraceEvent, TraceReader,
};
use serde_json::json;
use tempfile::tempdir;

fn header_str<'a>(headers: &'a http::HeaderMap, name: &http::HeaderName) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

#[test]
fn asset_headers_sandbox_svg_and_xml_documents() {
    for path in [
        "/attachments/user-image.svg",
        "/attachments/user-image.SVG",
        "/workspace/page.xhtml",
        "/workspace/page.XHT",
        "/workspace/feed.xml",
        "/workspace/sheet.xsl",
        "/workspace/feed.rss",
    ] {
        let headers = asset_response_headers(Path::new(path), None, false, None);
        assert_eq!(
            header_str(&headers, &X_CONTENT_TYPE_OPTIONS),
            Some("nosniff"),
            "path={path}"
        );
        assert_eq!(
            header_str(&headers, &CACHE_CONTROL),
            Some(ASSET_CACHE_CONTROL),
            "path={path}"
        );
        assert_eq!(
            header_str(&headers, &CONTENT_SECURITY_POLICY),
            Some(SVG_CONTENT_SECURITY_POLICY),
            "path={path}"
        );
        assert!(
            header_str(&headers, &CONTENT_DISPOSITION).is_none(),
            "path={path}"
        );
    }

    let png_headers = asset_response_headers(Path::new("/workspace/photo.png"), None, false, None);
    assert_eq!(header_str(&png_headers, &CONTENT_TYPE), Some("image/png"));
    assert!(header_str(&png_headers, &CONTENT_SECURITY_POLICY).is_none());
    assert_eq!(
        header_str(&png_headers, &X_CONTENT_TYPE_OPTIONS),
        Some("nosniff")
    );
    assert_eq!(
        header_str(&png_headers, &CACHE_CONTROL),
        Some("private, no-store")
    );
}

#[test]
fn asset_headers_sandbox_html_inline() {
    for path in [
        "/workspace/page.html",
        "/workspace/page.HTM",
        "/workspace/page.shtml",
    ] {
        let headers = asset_response_headers(Path::new(path), None, false, None);
        assert_eq!(
            header_str(&headers, &CONTENT_TYPE),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(
            header_str(&headers, &CONTENT_SECURITY_POLICY),
            Some(HTML_CONTENT_SECURITY_POLICY)
        );
        assert_eq!(
            header_str(&headers, &X_CONTENT_TYPE_OPTIONS),
            Some("nosniff")
        );
        assert_eq!(
            header_str(&headers, &CACHE_CONTROL),
            Some("private, no-store")
        );
    }

    let claimed_html = asset_response_headers(
        Path::new("/attachments/upload.bin"),
        Some("text/html; charset=iso-8859-1"),
        false,
        None,
    );
    assert_eq!(
        header_str(&claimed_html, &CONTENT_TYPE),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        header_str(&claimed_html, &CONTENT_SECURITY_POLICY),
        Some(HTML_CONTENT_SECURITY_POLICY)
    );
}

#[test]
fn asset_headers_downloads_enforce_safe_mime_and_strict_csp() {
    assert!(is_safe_download_mime_type("application/pdf"));
    assert!(is_safe_download_mime_type("image/png"));
    assert!(is_safe_download_mime_type("text/plain"));

    let unsafe_mimes = [
        "text/html",
        "TEXT/HTML",
        "text/xml",
        "image/svg+xml",
        "application/xhtml+xml",
        "application/rss+xml",
        "APPLICATION/XML",
        "IMAGE/SVG+XML",
        "application/xml-dtd",
        "application/xml-external-parsed-entity",
        "text/html; charset=utf-8",
        "not a mime",
        "",
    ];

    for mime in unsafe_mimes {
        assert!(!is_safe_download_mime_type(mime), "mime={mime}");
        let headers = asset_response_headers(
            Path::new("/attachments/upload.bin"),
            Some(mime),
            true,
            Some("file.html"),
        );
        assert_eq!(
            header_str(&headers, &CONTENT_TYPE),
            Some("application/octet-stream"),
            "mime={mime}"
        );
        assert_eq!(
            header_str(&headers, &CONTENT_SECURITY_POLICY),
            Some(DOWNLOAD_CONTENT_SECURITY_POLICY),
            "mime={mime}"
        );
        assert_eq!(
            header_str(&headers, &CONTENT_DISPOSITION),
            Some("attachment; filename=\"file.html\"")
        );
    }

    let safe_download = asset_response_headers(
        Path::new("/attachments/thread-1-report.pdf"),
        Some("application/pdf"),
        true,
        Some("Q3 report.pdf"),
    );
    assert_eq!(
        header_str(&safe_download, &CONTENT_TYPE),
        Some("application/pdf")
    );
    assert_eq!(
        header_str(&safe_download, &CONTENT_SECURITY_POLICY),
        Some(DOWNLOAD_CONTENT_SECURITY_POLICY)
    );
    assert_eq!(
        header_str(&safe_download, &CONTENT_DISPOSITION),
        Some("attachment; filename=\"Q3 report.pdf\"")
    );
    assert_eq!(
        header_str(&safe_download, &CACHE_CONTROL),
        Some("private, no-store")
    );
}

#[test]
fn download_content_disposition_sanitizes_and_encodes_rfc5987() {
    assert_eq!(download_content_disposition(None), "attachment");
    assert_eq!(
        download_content_disposition(Some("report.pdf")),
        "attachment; filename=\"report.pdf\""
    );
    assert_eq!(
        download_content_disposition(Some("we\"ird\\name\r\n\0.pdf")),
        "attachment; filename=\"we_ird_name___.pdf\""
    );
    assert_eq!(
        download_content_disposition(Some("répört.pdf")),
        "attachment; filename=\"r_p_rt.pdf\"; filename*=UTF-8''r%C3%A9p%C3%B6rt.pdf"
    );
    assert_eq!(
        download_content_disposition(Some("résumé'(*).pdf")),
        "attachment; filename=\"r_sum_'(*).pdf\"; filename*=UTF-8''r%C3%A9sum%C3%A9%27%28%2A%29.pdf"
    );
}

#[test]
fn asset_signer_verifies_and_rejects_tamper_expiry_and_file_swap() {
    assert!(AssetSigner::new(Vec::new()).is_err());

    let signer = AssetSigner::new(b"super-secret-signing-key-32bytes".to_vec())
        .expect("non-empty secret should create signer");
    let debug_text = format!("{signer:?}");
    assert!(!debug_text.contains("super-secret-signing-key"));
    assert!(debug_text.contains("[REDACTED]"));

    let dir = tempdir().expect("tempdir");
    let file_path = dir.path().join("diagram.png");
    fs::write(&file_path, b"original-png-bytes").expect("write fixture");

    let now = Utc::now();
    let expires_at = now + Duration::minutes(10);
    let signed = signer
        .sign_path(&file_path, expires_at, SignAssetOptions::default())
        .expect("sign asset");

    assert!(signed.relative_url.starts_with(ASSET_ROUTE_PREFIX));
    assert!(!signed.claims.allow_html_subresources);

    let verified = signer
        .verify_url_at(&signed.relative_url, now)
        .expect("valid token should verify");
    assert_eq!(verified.canonical_path, signed.claims.canonical_path);
    assert_eq!(verified.identity, signed.claims.identity);

    // Tampered signature must fail.
    let tampered_sig = format!("{}X", signed.token);
    assert!(matches!(
        signer.verify_token_at(&tampered_sig, now),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Tampered payload must fail.
    let mut parts = signed.token.split('.');
    let payload = parts.next().expect("payload");
    let sig = parts.next().expect("sig");
    let tampered_payload = format!("A{payload}.{sig}");
    assert!(matches!(
        signer.verify_token_at(&tampered_payload, now),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Different key must fail.
    let other_signer = AssetSigner::generate();
    assert!(matches!(
        other_signer.verify_token_at(&signed.token, now),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Expired URL must fail.
    assert!(matches!(
        signer.verify_token_at(&signed.token, expires_at),
        Err(RuntimeError::Unauthorized(_))
    ));
    assert!(matches!(
        signer.verify_token_at(&signed.token, expires_at + Duration::seconds(1)),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Replacing/swapping the underlying file must fail serve-time FileIdentity recheck.
    fs::remove_file(&file_path).expect("remove original");
    fs::write(&file_path, b"swapped-with-different-content-length").expect("write swapped file");
    assert!(matches!(
        signer.verify_token_at(&signed.token, now),
        Err(RuntimeError::Forbidden(_))
    ));
}

#[test]
fn html_subresource_resolution_allows_subtree_and_blocks_escapes_and_non_html_grants() {
    let dir = tempdir().expect("tempdir");
    let site_dir = dir.path().join("preview");
    let assets_dir = site_dir.join("assets");
    let git_dir = site_dir.join(".git");
    fs::create_dir_all(&assets_dir).expect("create assets dir");
    fs::create_dir_all(&git_dir).expect("create .git dir");

    let html_entry = site_dir.join("index.html");
    let sibling_css = site_dir.join("style.css");
    let nested_js = assets_dir.join("app.js");
    let env_file = site_dir.join(".env");
    let git_head = git_dir.join("HEAD");
    let outside_secret = dir.path().join("outside.txt");
    let png_entry = site_dir.join("photo.png");

    fs::write(&html_entry, b"<html><body>hi</body></html>").expect("write html");
    fs::write(&sibling_css, b"body { color: black; }").expect("write css");
    fs::write(&nested_js, b"console.log('ok');").expect("write js");
    fs::write(&env_file, b"SECRET=1").expect("write .env");
    fs::write(&git_head, b"ref: refs/heads/main").expect("write .git/HEAD");
    fs::write(&outside_secret, b"top secret").expect("write outside");
    fs::write(&png_entry, b"png").expect("write png");

    // Valid sub-resources strictly inside HTML directory subtree are allowed.
    let resolved_css =
        resolve_html_subresource(&html_entry, "style.css").expect("sibling css allowed");
    assert_eq!(
        resolved_css,
        dunce::canonicalize(&sibling_css).expect("canon css")
    );
    let resolved_js =
        resolve_html_subresource(&html_entry, "./assets/app.js").expect("nested js allowed");
    assert_eq!(
        resolved_js,
        dunce::canonicalize(&nested_js).expect("canon js")
    );

    // Traversal, hidden segments, absolute paths, and NUL bytes must be rejected.
    for rejected in [
        "../outside.txt",
        "assets/../../outside.txt",
        ".env",
        ".git/HEAD",
        "./.env",
        "/etc/passwd",
        "C:\\Windows\\System32\\drivers\\etc\\hosts",
        "",
        ".",
        "style.css\0.txt",
        "assets",
    ] {
        assert!(
            resolve_html_subresource(&html_entry, rejected).is_err(),
            "expected rejection for rel_path={rejected:?}"
        );
    }

    // Non-HTML grants must NEVER expose sibling files.
    assert!(matches!(
        resolve_html_subresource(&png_entry, "style.css"),
        Err(RuntimeError::Forbidden(_))
    ));

    let signer = AssetSigner::generate();
    let now = Utc::now();
    let exp = now + Duration::minutes(5);

    let png_signed = signer
        .sign_path(&png_entry, exp, SignAssetOptions::default())
        .expect("sign png");
    assert!(!png_signed.claims.allow_html_subresources);
    assert!(matches!(
        signer.verify_subresource_at(&png_signed.token, "style.css", now),
        Err(RuntimeError::Forbidden(_))
    ));

    // Download-only HTML grants must also never expose sibling files.
    let download_html = signer
        .sign_path(
            &html_entry,
            exp,
            SignAssetOptions {
                download: true,
                file_name: Some("index.html".into()),
                mime_type: Some("text/html".into()),
            },
        )
        .expect("sign download html");
    assert!(!download_html.claims.allow_html_subresources);
    assert!(matches!(
        signer.verify_subresource_at(&download_html.token, "style.css", now),
        Err(RuntimeError::Forbidden(_))
    ));

    // Inline HTML grant resolves safe sub-resource via signed token.
    let inline_html = signer
        .sign_path(&html_entry, exp, SignAssetOptions::default())
        .expect("sign inline html");
    assert!(inline_html.claims.allow_html_subresources);
    assert_eq!(
        signer
            .verify_subresource_at(&inline_html.token, "assets/app.js", now)
            .expect("inline html subresource"),
        dunce::canonicalize(&nested_js).expect("canon js")
    );

    // Symlink resolving outside the HTML subtree (and symlink to hidden .env) must be rejected.
    let escape_link = site_dir.join("escape.css");
    let hidden_link = site_dir.join("sneaky.css");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_secret, &escape_link).expect("create escape symlink");
        std::os::unix::fs::symlink(&env_file, &hidden_link).expect("create hidden symlink");
        assert!(matches!(
            resolve_html_subresource(&html_entry, "escape.css"),
            Err(RuntimeError::Forbidden(_))
        ));
        assert!(matches!(
            resolve_html_subresource(&html_entry, "sneaky.css"),
            Err(RuntimeError::Forbidden(_))
        ));
    }

    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_file(&outside_secret, &escape_link).is_ok() {
            assert!(matches!(
                resolve_html_subresource(&html_entry, "escape.css"),
                Err(RuntimeError::Forbidden(_))
            ));
        }
        if std::os::windows::fs::symlink_file(&env_file, &hidden_link).is_ok() {
            assert!(matches!(
                resolve_html_subresource(&html_entry, "sneaky.css"),
                Err(RuntimeError::Forbidden(_))
            ));
        }
    }
}

#[test]
fn attachment_store_enforces_safe_extensions_size_limit_atomic_write_and_path_safety() {
    assert_eq!(safe_attachment_extension(Some("report.PDF")), ".pdf");
    assert_eq!(safe_attachment_extension(Some("photo.JPEG")), ".jpg");
    assert_eq!(safe_attachment_extension(Some("malware.exe")), ".bin");
    assert_eq!(safe_attachment_extension(Some("script.sh")), ".bin");
    assert_eq!(safe_attachment_extension(Some("upload.part")), ".bin");
    assert_eq!(safe_attachment_extension(Some("../../etc/passwd")), ".bin");
    assert_eq!(safe_attachment_extension(Some(".env")), ".bin");
    assert_eq!(safe_attachment_extension(None), ".bin");

    let dir = tempdir().expect("tempdir");
    let attachments_dir = dir.path().join("attachments");
    assert!(AttachmentStore::new(&attachments_dir, 0).is_err());

    let store = AttachmentStore::new(&attachments_dir, 32).expect("create store");
    let stored = store
        .store(Some("../../nested/report.PDF"), b"hello-attachment")
        .expect("store valid attachment");

    assert_eq!(stored.extension, ".pdf");
    assert!(stored.file_name.ends_with(".pdf"));
    assert_eq!(stored.size_bytes, 16);
    assert_eq!(stored.sha256.len(), 64);
    assert!(
        stored
            .path
            .starts_with(dunce::canonicalize(&attachments_dir).expect("canonical attachments dir"))
    );

    // Verify no leftover `.part` temp files remain after atomic rename.
    let entries: Vec<String> = fs::read_dir(&attachments_dir)
        .expect("read dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec![stored.file_name.clone()]);

    let loaded = store.read(&stored.file_name).expect("read back attachment");
    assert_eq!(loaded, b"hello-attachment");

    // Unsafe extension falls back to `.bin`.
    let exe_upload = store
        .store(Some("payload.exe"), b"MZ")
        .expect("store fallback extension");
    assert_eq!(exe_upload.extension, ".bin");

    // Oversized upload must be rejected without writing a file.
    let oversized = vec![b'x'; 33];
    assert!(matches!(
        store.store(Some("big.txt"), &oversized),
        Err(RuntimeError::InvalidInput(_))
    ));

    // Path traversal / separator / hidden names must be rejected on resolve/read/delete.
    for bad_name in [
        "",
        "../outside.txt",
        "sub/file.pdf",
        "sub\\file.pdf",
        ".hidden.part",
        "bad\0name.pdf",
        "C:evil.pdf",
    ] {
        assert!(
            store.resolve_file(bad_name).is_err(),
            "bad_name={bad_name:?}"
        );
        assert!(store.read(bad_name).is_err(), "bad_name={bad_name:?}");
    }

    store.delete(&stored.file_name).expect("delete attachment");
    assert!(matches!(
        store.resolve_file(&stored.file_name),
        Err(RuntimeError::NotFound(_))
    ));
}

#[test]
fn redact_process_command_covers_all_secret_patterns() {
    // 1. Sensitive CLI flags in both `--flag value` and `--flag=value` forms.
    let flags_cmd = concat!(
        "tool ",
        "--token s1 --api-key s2 --apikey s3 --password s4 --passwd s5 ",
        "--secret s6 --auth s7 --bearer s8 --key s9 --access-token s10 ",
        "--refresh-token s11 --client-secret s12 --private-key s13 ",
        "--token=e1 --api-key=e2 --password=e3 --custom-secret=e4 --port 3000"
    );
    let redacted_flags = redact_process_command(flags_cmd);
    assert_eq!(
        redacted_flags,
        concat!(
            "tool ",
            "--token [REDACTED] --api-key [REDACTED] --apikey [REDACTED] --password [REDACTED] --passwd [REDACTED] ",
            "--secret [REDACTED] --auth [REDACTED] --bearer [REDACTED] --key [REDACTED] --access-token [REDACTED] ",
            "--refresh-token [REDACTED] --client-secret [REDACTED] --private-key [REDACTED] ",
            "--token=[REDACTED] --api-key=[REDACTED] --password=[REDACTED] --custom-secret=[REDACTED] --port 3000"
        )
    );

    // 2. Environment variable assignments.
    let env_cmd = concat!(
        "OPENAI_API_KEY=v1 MY_TOKEN=v2 APP_SECRET=v3 DB_PASSWORD=v4 USER_PASSWD=v5 ",
        "APIKEY=v6 AUTH_HEADER=v7 SESSION_COOKIE=v8 SSH_PRIVATE_KEY=v9 AWS_CREDENTIALS=v10 ",
        "NODE_ENV=production node app.js"
    );
    let redacted_env = redact_process_command(env_cmd);
    assert_eq!(
        redacted_env,
        concat!(
            "OPENAI_API_KEY=[REDACTED] MY_TOKEN=[REDACTED] APP_SECRET=[REDACTED] DB_PASSWORD=[REDACTED] USER_PASSWD=[REDACTED] ",
            "APIKEY=[REDACTED] AUTH_HEADER=[REDACTED] SESSION_COOKIE=[REDACTED] SSH_PRIVATE_KEY=[REDACTED] AWS_CREDENTIALS=[REDACTED] ",
            "NODE_ENV=production node app.js"
        )
    );

    // 3. Authorization headers and standalone Bearer.
    assert_eq!(
        redact_process_command("curl -H Authorization: Bearer eyJhbGciOiJIUzI1NiJ9"),
        "curl -H Authorization: Bearer [REDACTED]"
    );
    assert_eq!(
        redact_process_command("curl -H Authorization: Basic dXNlcjpwYXNz"),
        "curl -H Authorization: Basic [REDACTED]"
    );
    assert_eq!(
        redact_process_command("curl -H Authorization: Token tok_secret_123"),
        "curl -H Authorization: Token [REDACTED]"
    );
    assert_eq!(
        redact_process_command("curl -H Authorization: raw_opaque_secret"),
        "curl -H Authorization: [REDACTED]"
    );
    assert_eq!(
        redact_process_command("curl -H Authorization:raw_no_space"),
        "curl -H Authorization:[REDACTED]"
    );
    assert_eq!(
        redact_process_command("cli Bearer standalone_jwt_value --ok"),
        "cli Bearer [REDACTED] --ok"
    );

    // 4. URL credentials.
    assert_eq!(
        redact_process_command("git clone https://alice:s3cr3t@git.example.com/repo.git"),
        "git clone https://alice:[REDACTED]@git.example.com/repo.git"
    );
    assert_eq!(
        redact_process_command("psql postgres://admin:p4ssw0rd@db.internal:5432/app"),
        "psql postgres://admin:[REDACTED]@db.internal:5432/app"
    );

    // 5. Known token prefixes (including dynamically built PostHog prefix so audit-privacy passes).
    let dynamic_ph_token = format!("{}1234567890abcdef", concat!("ph", "c_"));
    let tokens = [
        "sk-proj-1234567890".to_string(),
        "ghp_abcdefghijklmnopqrstuvwxyz123456".to_string(),
        "gho_1234567890abcdef".to_string(),
        "github_pat_1234567890_abcdef".to_string(),
        "xoxb-1234567890-abcdef".to_string(),
        "xoxp-1234567890-abcdef".to_string(),
        "AIzaSyD1234567890abcdefghij".to_string(),
        "AKIAIOSFODNN7EXAMPLE".to_string(),
        dynamic_ph_token,
    ];
    for token in &tokens {
        let input = format!("run --value {token}");
        let output = redact_process_command(&input);
        assert!(!output.contains(token), "token was not redacted: {output}");
        assert!(output.contains(REDACTED));
    }

    // 6. Ordinary command lines and non-ASCII UTF-8 strings are preserved without panics.
    let ordinary =
        "/usr/bin/node  /app/dist/server.mjs --port 3773 --type=renderer --host 127.0.0.1";
    assert_eq!(redact_process_command(ordinary), ordinary);
    let unicode = "echo 🎉🎉🎉🎉🎉 café-résumé";
    assert_eq!(redact_process_command(unicode), unicode);
    assert_eq!(redact_process_command(""), "");

    // 7. Argv redaction handles space-containing secrets and single-arg headers.
    let argv = [
        "curl",
        "-H",
        "Authorization: Bearer topsecret",
        "--token",
        "secret with spaces",
        "https://bob:pw@example.com/x",
    ];
    let redacted_argv = redact_process_argv(&argv);
    assert_eq!(
        redacted_argv,
        "curl -H Authorization: Bearer [REDACTED] --token [REDACTED] https://bob:[REDACTED]@example.com/x"
    );
}

#[test]
fn resource_monitor_samples_host_current_pid_and_ring_history() {
    let mut monitor = ResourceMonitor::new();
    let host = monitor.sample_host();
    assert!(host.total_memory_bytes > 0);
    assert!(host.process_count > 0);
    assert!(host.cpu_usage_percent.is_finite());

    let current_pid = std::process::id();
    let samples = monitor.sample_processes(&[current_pid, current_pid]);
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].pid, current_pid);
    assert!(!samples[0].name.is_empty());
    assert!(!samples[0].command.is_empty());
    assert!(monitor.sample_processes(&[]).is_empty());

    let mut history = ResourceHistory::new(3);
    assert!(history.is_empty());
    assert_eq!(history.capacity(), 3);
    assert!(history.latest().is_none());

    for idx in 1..=5_u16 {
        history.record(HostResourceSnapshot {
            sampled_at: Utc::now(),
            cpu_usage_percent: f32::from(idx),
            total_memory_bytes: 1024,
            used_memory_bytes: u64::from(idx) * 100,
            process_count: usize::from(idx),
        });
    }

    assert_eq!(history.len(), 3);
    assert!(!history.is_empty());
    let counts: Vec<usize> = history
        .snapshots()
        .iter()
        .map(|snap| snap.process_count)
        .collect();
    assert_eq!(counts, vec![3, 4, 5]);
    assert_eq!(history.latest().map(|snap| snap.process_count), Some(5));

    history.clear();
    assert!(history.is_empty());

    let mut zero_history = ResourceHistory::new(0);
    zero_history.record(host);
    assert!(zero_history.is_empty());
}

#[test]
fn local_trace_writer_redacts_rotates_and_reader_handles_partial_lines() {
    let dir = tempdir().expect("tempdir");
    assert!(LocalTraceWriter::in_state_dir(dir.path(), 0).is_err());

    let writer =
        LocalTraceWriter::in_state_dir(dir.path(), 420).expect("create local trace writer");
    assert_eq!(writer.path(), dir.path().join(SERVER_TRACE_FILE_NAME));
    assert_eq!(
        writer.backup_path(),
        dir.path().join(format!("{SERVER_TRACE_FILE_NAME}.1"))
    );

    let secret_event = TraceEvent::info(
        "rom_server::providers",
        "spawned agent --token topsecret123 https://u:p@example.com",
    )
    .with_trace_context("trace-1", "span-1")
    .with_field("apiKey", json!("raw-secret-api-key"))
    .with_field(
        "nested",
        json!({
            "cmd": "curl -H Authorization: Bearer jwt_secret_token",
            "password": "hunter2",
            "safe": "visible"
        }),
    );
    writer
        .write_event(&secret_event)
        .expect("write redacted event");

    let raw_disk = fs::read_to_string(writer.path()).expect("read trace file");
    assert!(!raw_disk.contains("topsecret123"));
    assert!(!raw_disk.contains("raw-secret-api-key"));
    assert!(!raw_disk.contains("jwt_secret_token"));
    assert!(!raw_disk.contains("hunter2"));
    assert!(!raw_disk.contains(":p@example.com"));
    assert!(raw_disk.contains(REDACTED));
    assert!(raw_disk.contains("visible"));

    // Write enough events to trigger multiple rotations cleanly on every OS.
    for index in 0..8 {
        let event = if index % 2 == 0 {
            TraceEvent::warn("rom_server::ws", format!("warning event #{index} padding"))
        } else {
            TraceEvent::error(
                "rom_runtime::assets",
                format!("error event #{index} padding"),
            )
        };
        writer.write_event(&event).expect("write event");
    }

    assert!(writer.path().exists());
    assert!(writer.backup_path().exists());

    // Query filtering + partial trailing line resilience on a deterministic trace log.
    let filter_path = dir.path().join("filter.trace.ndjson");
    let filter_writer = LocalTraceWriter::new(&filter_path, 64 * 1024).expect("filter writer");
    filter_writer
        .write_event(&TraceEvent::warn("rom_server::ws", "ws warn 1"))
        .expect("write 1");
    filter_writer
        .write_event(&TraceEvent::error("rom_runtime::assets", "asset err"))
        .expect("write 2");
    filter_writer
        .write_event(&TraceEvent::info("rom_server::http", "http info"))
        .expect("write 3");
    filter_writer
        .write_event(&TraceEvent::warn("rom_server::ws", "ws warn 2"))
        .expect("write 4");

    // Append a corrupt/partial trailing line and verify TraceReader ignores it cleanly.
    let mut file = OpenOptions::new()
        .append(true)
        .open(&filter_path)
        .expect("open filter trace file");
    file.write_all(b"{\"timestamp\":\"2026-12-05T00:00:00Z\",\"level\":\"info\",\"trunc")
        .expect("write partial line");
    drop(file);

    let all_recent = TraceReader::query_recent(&filter_path, 50, None, None)
        .expect("query recent with partial trailing line");
    assert_eq!(all_recent.len(), 4);

    let limited = TraceReader::query_recent(&filter_path, 2, None, None).expect("limit=2");
    assert_eq!(limited.len(), 2);
    assert_eq!(limited[0].message, "http info");
    assert_eq!(limited[1].message, "ws warn 2");

    let only_warnings =
        TraceReader::query_recent(&filter_path, 50, Some("WARN"), None).expect("level filter");
    assert_eq!(only_warnings.len(), 2);
    assert!(
        only_warnings
            .iter()
            .all(|ev| ev.level.eq_ignore_ascii_case("warn"))
    );

    let only_server = TraceReader::query_recent(&filter_path, 50, None, Some("rom_server::"))
        .expect("target prefix filter");
    assert_eq!(only_server.len(), 3);
    assert!(
        only_server
            .iter()
            .all(|ev| ev.target.starts_with("rom_server::"))
    );

    let warn_and_ws =
        TraceReader::query_recent(&filter_path, 50, Some("warn"), Some("rom_server::ws"))
            .expect("combined filter");
    assert_eq!(warn_and_ws.len(), 2);

    assert!(
        TraceReader::query_recent(&filter_path, 0, None, None)
            .expect("limit 0")
            .is_empty()
    );
    assert!(
        TraceReader::query_recent(&dir.path().join("missing.ndjson"), 10, None, None)
            .expect("missing file")
            .is_empty()
    );
}

#[test]
fn analytics_facade_is_permanent_noop() {
    let analytics = AnalyticsFacade::new();
    assert!(!analytics.is_enabled());
    assert!(!analytics.record("app.started", Some(&json!({ "version": "0.2.0" }))));
    assert!(!analytics.record("turn.completed", None));
    assert!(analytics.flush().is_ok());
}

#[test]
fn security_audit_preview_extension_allowlist_signed_asset_debug_and_dpop_redaction() {
    // M-1: HTML subresource allowlist blocks source/config files (.rs, .toml, .pem) and
    // symlinks masquerading as allowed extensions.
    assert!(is_preview_asset_extension(Path::new("styles.css")));
    assert!(is_preview_asset_extension(Path::new("assets/app.JS")));
    assert!(is_preview_asset_extension(Path::new("photo.png")));
    assert!(!is_preview_asset_extension(Path::new("main.rs")));
    assert!(!is_preview_asset_extension(Path::new("Cargo.toml")));
    assert!(!is_preview_asset_extension(Path::new("id_rsa.pem")));

    let dir = tempdir().expect("tempdir");
    let site_dir = dir.path().join("site");
    fs::create_dir_all(&site_dir).expect("create site dir");
    let html_entry = site_dir.join("index.html");
    let css_file = site_dir.join("app.css");
    let rs_file = site_dir.join("lib.rs");
    let toml_file = site_dir.join("Cargo.toml");
    fs::write(&html_entry, b"<html></html>").expect("write html");
    fs::write(&css_file, b"body {}").expect("write css");
    fs::write(&rs_file, b"fn main() {}").expect("write rs");
    fs::write(&toml_file, b"[package]").expect("write toml");

    assert!(resolve_html_subresource(&html_entry, "app.css").is_ok());
    assert!(matches!(
        resolve_html_subresource(&html_entry, "lib.rs"),
        Err(RuntimeError::Forbidden(_))
    ));
    assert!(matches!(
        resolve_html_subresource(&html_entry, "Cargo.toml"),
        Err(RuntimeError::Forbidden(_))
    ));

    #[cfg(unix)]
    {
        let disguised = site_dir.join("disguised.css");
        std::os::unix::fs::symlink(&rs_file, &disguised).expect("create disguised symlink");
        assert!(matches!(
            resolve_html_subresource(&html_entry, "disguised.css"),
            Err(RuntimeError::Forbidden(_))
        ));
    }

    // M-2: SignedAsset Debug output redacts token and relative_url.
    let signer = AssetSigner::generate();
    let signed = signer
        .sign_path(
            &html_entry,
            Utc::now() + Duration::minutes(5),
            SignAssetOptions::default(),
        )
        .expect("sign html");
    let signed_dbg = format!("{signed:?}");
    assert!(!signed_dbg.contains(&signed.token));
    assert!(!signed_dbg.contains(&signed.relative_url));
    assert!(signed_dbg.contains("[REDACTED]"));

    // L-4: Process command and argv redaction covers `Authorization: DPoP <jwt>`.
    assert_eq!(
        redact_process_command("curl -H Authorization: DPoP eyJhbGciOiJFUzI1NiJ9.payload.sig"),
        "curl -H Authorization: DPoP [REDACTED]"
    );
    let argv = vec![
        "curl".to_owned(),
        "-H".to_owned(),
        "Authorization:".to_owned(),
        "DPoP".to_owned(),
        "eyJhbGciOiJFUzI1NiJ9.payload.sig".to_owned(),
    ];
    assert_eq!(
        redact_process_argv(&argv),
        format!("curl -H Authorization: DPoP {REDACTED}")
    );
}
