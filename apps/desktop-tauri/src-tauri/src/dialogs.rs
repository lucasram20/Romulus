//! Native folder, favicon, theme file pickers, path translation, media reader, and file drag (Track 4A).

use std::fs::File;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};
use tauri_plugin_dialog::{DialogExt as _, FilePath};
use tokio::sync::oneshot;
use url::Url;

use crate::error::{DesktopError, DesktopResult};
use crate::server::{
    EmbeddedServerManager, PRIMARY_LOCAL_ENVIRONMENT_ID, read_host_environment_id_from_dir,
};
use crate::state::DesktopState;

/// Maximum theme JSON file size read into memory (256 KiB, matching Milestone 1).
pub const PICKED_THEME_FILE_MAX_BYTES: usize = 256 * 1024;

/// Maximum media payload read across IPC (256 MiB, matching Milestone 1).
pub const READ_MEDIA_MAX_BYTES: usize = 256 * 1024 * 1024;

/// Allowed extensions for project favicon selection.
pub const PROJECT_FAVICON_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "ico", "bmp", "avif", "icns",
];

/// Theme file payload matching `PickedThemeFile` in `packages/contracts/src/ipc.ts`.
///
/// Oversized files carry an empty `text` string so the desktop host never reads them into RAM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedThemeFile {
    pub name: String,
    pub size: u64,
    pub text: String,
}

/// Wire media response matching `DesktopMediaReadWire` in `tauriDesktopBridge.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopMediaRead {
    pub status: u16,
    pub mime_type: String,
    pub data: Vec<u8>,
}

/// Safe local media file snapshot returned by [`read_local_media_file`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMediaFile {
    pub path: String,
    pub mime_type: String,
    pub size_bytes: usize,
    pub base64: String,
}

/// Validates a WSL distro segment extracted from a Windows UNC path (`\\wsl.localhost\<distro>`).
#[must_use]
pub fn is_valid_wsl_distro_name(candidate: &str) -> bool {
    if candidate.is_empty() || candidate == "." || candidate == ".." {
        return false;
    }
    let bytes = candidate.as_bytes();
    let is_edge = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-');
    let is_inner = |byte: u8| is_edge(byte) || byte == b' ';
    let Some((&first, rest)) = bytes.split_first() else {
        return false;
    };
    let last = rest.last().copied().unwrap_or(first);
    is_edge(first) && is_edge(last) && bytes.iter().all(|&byte| is_inner(byte))
}

/// Extracts the WSL distribution name from `\\wsl.localhost\<distro>\...` or `\\wsl$\<distro>\...`.
#[must_use]
pub fn extract_wsl_distro_from_unc_path(path: &str) -> Option<String> {
    let rest = strip_wsl_unc_prefix(path.trim())?;
    let distro = rest.split(['\\', '/']).next()?;
    is_valid_wsl_distro_name(distro).then(|| distro.to_owned())
}

/// Translates a Windows WSL UNC path (`\\wsl.localhost\<distro>\foo\bar`) into a POSIX path (`/foo/bar`).
#[must_use]
pub fn wsl_unc_path_to_linux_path(path: &str) -> Option<String> {
    let rest = strip_wsl_unc_prefix(path.trim())?;
    let (distro, remainder) = match rest.find(['\\', '/']) {
        Some(idx) => (&rest[..idx], &rest[idx + 1..]),
        None => (rest, ""),
    };
    if !is_valid_wsl_distro_name(distro) {
        return None;
    }
    let segments: Vec<&str> = remainder
        .split(['\\', '/'])
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        Some("/".to_owned())
    } else {
        Some(format!("/{}", segments.join("/")))
    }
}

fn strip_wsl_unc_prefix(path: &str) -> Option<&str> {
    let lowered = path.to_ascii_lowercase();
    for prefix in [
        "\\\\wsl.localhost\\",
        "\\\\wsl$\\",
        "//wsl.localhost/",
        "//wsl$/",
    ] {
        if lowered.starts_with(prefix) {
            return Some(&path[prefix.len()..]);
        }
    }
    None
}

/// Converts a Windows drive path (`C:\Users\dev`) into its default WSL mount path (`/mnt/c/Users/dev`).
#[must_use]
pub fn windows_drive_path_to_wsl(path: &str) -> Option<String> {
    let trimmed = path.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    let drive = (bytes[0] as char).to_ascii_lowercase();
    let rest = &trimmed[2..];
    if !rest.is_empty() && !rest.starts_with('\\') && !rest.starts_with('/') {
        return None;
    }
    let segments: Vec<&str> = rest
        .split(['\\', '/'])
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        Some(format!("/mnt/{drive}"))
    } else {
        Some(format!("/mnt/{drive}/{}", segments.join("/")))
    }
}

/// Normalizes a local backend path, translating Windows WSL UNC paths (`\\wsl.localhost\...` / `\\wsl$\...`)
/// to POSIX `/...` paths and canonicalizing existing local paths via `dunce::canonicalize`.
pub fn normalize_local_backend_path(path: &str) -> DesktopResult<String> {
    if path.contains('\0') {
        return Err(DesktopError::InvalidInput(
            "path must not contain NUL bytes".to_owned(),
        ));
    }
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(DesktopError::InvalidInput(
            "path must not be empty".to_owned(),
        ));
    }

    if strip_wsl_unc_prefix(trimmed).is_some() {
        return wsl_unc_path_to_linux_path(trimmed).ok_or_else(|| {
            DesktopError::InvalidInput("invalid WSL UNC path distribution name".to_owned())
        });
    }

    let candidate = Path::new(trimmed);
    if candidate.exists() {
        let canonical = dunce::canonicalize(candidate)?;
        return canonical.into_os_string().into_string().map_err(|_| {
            DesktopError::InvalidInput("canonicalized path is not valid UTF-8".to_owned())
        });
    }

    let normalized = normalize_lexical_path(candidate);
    normalized
        .into_os_string()
        .into_string()
        .map_err(|_| DesktopError::InvalidInput("normalized path is not valid UTF-8".to_owned()))
}

fn normalize_lexical_path(path: &Path) -> PathBuf {
    let simplified = dunce::simplified(path);
    let mut stack: Vec<Component<'_>> = Vec::new();
    for component in simplified.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match stack.last() {
                Some(Component::Normal(_)) => {
                    stack.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => stack.push(Component::ParentDir),
            },
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        PathBuf::from(".")
    } else {
        stack.iter().collect()
    }
}

/// Translates a Windows or host path into the path representation expected by `backend_id`
/// (`primary` or `wsl:<distro>`).
pub fn translate_to_local_backend_path(
    backend_id: &str,
    windows_path: &str,
) -> DesktopResult<Option<String>> {
    let backend = backend_id.trim();
    let trimmed_path = windows_path.trim();
    if backend.is_empty() || trimmed_path.is_empty() || trimmed_path.contains('\0') {
        return Ok(None);
    }

    if backend == PRIMARY_LOCAL_ENVIRONMENT_ID {
        return Ok(Some(normalize_local_backend_path(trimmed_path)?));
    }

    if let Some(suffix) = backend.strip_prefix("wsl:") {
        let target_distro = (!suffix.is_empty() && suffix != "default").then_some(suffix);
        if strip_wsl_unc_prefix(trimmed_path).is_some() {
            let Some(unc_distro) = extract_wsl_distro_from_unc_path(trimmed_path) else {
                return Ok(None);
            };
            if let Some(expected) = target_distro
                && !unc_distro.eq_ignore_ascii_case(expected)
            {
                return Ok(None);
            }
            return Ok(wsl_unc_path_to_linux_path(trimmed_path));
        }
        if let Some(wsl_mount) = windows_drive_path_to_wsl(trimmed_path) {
            return Ok(Some(wsl_mount));
        }
        if trimmed_path.starts_with('/') {
            return Ok(Some(trimmed_path.to_owned()));
        }
        return Ok(None);
    }

    Ok(None)
}

/// Detects media MIME type from file magic bytes first, falling back to the filename extension.
#[must_use]
pub fn detect_media_mime_type(path: &Path, bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return "image/png";
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "image/gif";
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp";
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return "audio/wav";
    }
    if bytes.starts_with(b"BM") {
        return "image/bmp";
    }
    if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return "image/x-icon";
    }
    if bytes.starts_with(b"%PDF-") {
        return "application/pdf";
    }
    if bytes.starts_with(b"OggS") {
        return "audio/ogg";
    }
    if bytes.starts_with(b"ID3") {
        return "audio/mpeg";
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return "video/webm";
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        if &bytes[8..12] == b"avif" || &bytes[8..12] == b"avis" {
            return "image/avif";
        }
        return "video/mp4";
    }
    let head_len = bytes.len().min(512);
    if let Ok(head_text) = std::str::from_utf8(&bytes[..head_len]) {
        let trimmed = head_text.trim_start();
        if trimmed.starts_with("<svg")
            || (trimmed.starts_with("<?xml") && head_text.contains("<svg"))
        {
            return "image/svg+xml";
        }
    }

    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("icns") => "image/icns",
        Some("bmp") => "image/bmp",
        Some("avif") => "image/avif",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("pdf") => "application/pdf",
        Some("json") => "application/json",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Safely reads a local regular file up to `max_bytes`, canonicalizing its path, detecting its
/// MIME type, and encoding the bytes as standard base64.
pub fn read_local_media_file(path: &Path, max_bytes: usize) -> DesktopResult<LocalMediaFile> {
    if max_bytes == 0 {
        return Err(DesktopError::InvalidInput(
            "max_bytes must be greater than zero".to_owned(),
        ));
    }
    if path.as_os_str().is_empty() {
        return Err(DesktopError::InvalidInput(
            "media file path must not be empty".to_owned(),
        ));
    }

    let canonical = dunce::canonicalize(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            DesktopError::NotFound(format!("media file not found: {}", path.display()))
        } else {
            DesktopError::Io(error)
        }
    })?;

    let metadata = std::fs::metadata(&canonical)?;
    if !metadata.is_file() {
        return Err(DesktopError::InvalidInput(format!(
            "media target is not a regular file: {}",
            canonical.display()
        )));
    }
    if metadata.len() > max_bytes as u64 {
        return Err(DesktopError::InvalidInput(format!(
            "media file exceeds maximum allowed size of {max_bytes} bytes"
        )));
    }

    let file = File::open(&canonical)?;
    let limit = (max_bytes as u64).saturating_add(1);
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(DesktopError::InvalidInput(format!(
            "media file grew past maximum allowed size of {max_bytes} bytes"
        )));
    }

    let mime_type = detect_media_mime_type(&canonical, &bytes).to_owned();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let canonical_str = canonical.into_os_string().into_string().map_err(|_| {
        DesktopError::InvalidInput("canonical media path is not valid UTF-8".to_owned())
    })?;

    Ok(LocalMediaFile {
        path: canonical_str,
        mime_type,
        size_bytes: bytes.len(),
        base64: encoded,
    })
}

/// Reads a single user-picked theme JSON file with bounded memory usage.
#[must_use]
pub fn read_picked_theme_file(path: &Path) -> PickedThemeFile {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("theme.json")
        .to_owned();

    let Ok(metadata) = std::fs::metadata(path) else {
        return PickedThemeFile {
            name,
            size: 0,
            text: String::new(),
        };
    };
    let size = metadata.len();
    if !metadata.is_file() || size > PICKED_THEME_FILE_MAX_BYTES as u64 {
        return PickedThemeFile {
            name,
            size,
            text: String::new(),
        };
    }

    let text = std::fs::read_to_string(path).unwrap_or_default();
    PickedThemeFile { name, size, text }
}

fn file_path_to_pathbuf(file_path: FilePath) -> Option<PathBuf> {
    match file_path {
        FilePath::Path(path) => Some(path),
        FilePath::Url(url) => url.to_file_path().ok(),
    }
}

fn existing_directory_for(raw: Option<&str>) -> Option<PathBuf> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let path = Path::new(trimmed);
    if path.is_dir() {
        return Some(path.to_path_buf());
    }
    path.parent()
        .filter(|parent| parent.is_dir())
        .map(Path::to_path_buf)
}

/// Opens a native OS folder picker dialog and returns the selected directory path, or `null`.
#[tauri::command]
pub async fn desktop_pick_folder(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
    initial_path: Option<String>,
    target_environment_id: Option<String>,
) -> DesktopResult<Option<String>> {
    if !state.local_environment_enabled() {
        return Ok(None);
    }

    let mut builder = app.dialog().file();
    if let Some(dir) = existing_directory_for(initial_path.as_deref()) {
        builder = builder.set_directory(dir);
    }

    let (tx, rx) = oneshot::channel();
    builder.pick_folder(move |selected| {
        let _ = tx.send(selected);
    });

    let Some(picked) = rx.await.ok().flatten().and_then(file_path_to_pathbuf) else {
        return Ok(None);
    };
    let picked_str = picked.to_string_lossy().into_owned();

    if let Some(target_id) = target_environment_id.as_deref()
        && target_id.starts_with("wsl:")
        && let Ok(Some(translated)) = translate_to_local_backend_path(target_id, &picked_str)
    {
        return Ok(Some(translated));
    }

    Ok(Some(picked_str))
}

/// Opens a native image file picker for selecting a project favicon, or returns `null`.
#[tauri::command]
pub async fn desktop_pick_project_favicon(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
    initial_path: Option<String>,
) -> DesktopResult<Option<String>> {
    if !state.local_environment_enabled() {
        return Ok(None);
    }

    let mut builder = app
        .dialog()
        .file()
        .add_filter("Images", PROJECT_FAVICON_EXTENSIONS);
    if let Some(dir) = existing_directory_for(initial_path.as_deref()) {
        builder = builder.set_directory(dir);
    }

    let (tx, rx) = oneshot::channel();
    builder.pick_file(move |selected| {
        let _ = tx.send(selected);
    });

    let picked = rx
        .await
        .ok()
        .flatten()
        .and_then(file_path_to_pathbuf)
        .map(|path| path.to_string_lossy().into_owned());
    Ok(picked)
}

/// Opens a multi-select JSON file picker for importing editor themes.
#[tauri::command]
pub async fn desktop_pick_theme_files(
    app: AppHandle,
) -> DesktopResult<Option<Vec<PickedThemeFile>>> {
    let mut builder = app.dialog().file().add_filter("JSON", &["json"]);
    if let Some(home) = dirs::home_dir() {
        let extensions_dir = home.join(".vscode").join("extensions");
        if extensions_dir.is_dir() {
            builder = builder.set_directory(extensions_dir);
        }
    }

    let (tx, rx) = oneshot::channel();
    builder.pick_files(move |selected| {
        let _ = tx.send(selected);
    });

    let Some(file_paths) = rx.await.ok().flatten() else {
        return Ok(None);
    };
    if file_paths.is_empty() {
        return Ok(None);
    }

    let picked: Vec<PickedThemeFile> = file_paths
        .into_iter()
        .filter_map(file_path_to_pathbuf)
        .map(|path| read_picked_theme_file(&path))
        .collect();
    if picked.is_empty() {
        Ok(None)
    } else {
        Ok(Some(picked))
    }
}

/// Translates a host/Windows path to the path representation expected by `backend_id`.
#[tauri::command]
pub fn desktop_to_local_backend_path(
    backend_id: String,
    windows_path: String,
) -> DesktopResult<Option<String>> {
    translate_to_local_backend_path(&backend_id, &windows_path)
}

/// Validates a local file drag request against the host environment ID and filesystem.
///
/// Tauri v2 core does not ship a native outbound drag-out plugin in this build, so this command
/// validates inputs cleanly and returns `false` so the WebView falls back without errors.
#[tauri::command]
pub fn desktop_start_file_drag(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
    environment_id: String,
    path: String,
) -> DesktopResult<bool> {
    if environment_id.trim().is_empty() || path.trim().is_empty() || path.contains('\0') {
        return Ok(false);
    }
    let candidate = Path::new(&path);
    if !candidate.is_absolute() || !candidate.exists() {
        return Ok(false);
    }

    let host_env_id = if let Some(manager) = app.try_state::<EmbeddedServerManager>() {
        manager.host_environment_id()?
    } else {
        read_host_environment_id_from_dir(state.state_dir())?
    };
    if host_env_id.as_deref() != Some(environment_id.as_str()) {
        return Ok(false);
    }

    tracing::debug!(path = %candidate.display(), "native outbound file drag is unavailable in core Tauri shell");
    Ok(false)
}

/// Fetches an `http(s)` media URL outside renderer CORS/CSP with bounded memory usage,
/// returning `null` on disallowed schemes or network failure.
#[tauri::command]
pub async fn desktop_read_media(url: String) -> DesktopResult<Option<DesktopMediaRead>> {
    let trimmed = url.trim();
    let Ok(parsed) = Url::parse(trimmed) else {
        return Ok(None);
    };
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return Ok(None);
    }

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
    {
        Ok(client) => client,
        Err(_) => return Ok(None),
    };

    let Ok(mut response) = client.get(parsed).send().await else {
        return Ok(None);
    };
    let status = response.status().as_u16();
    let mime_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();

    if !response.status().is_success() {
        return Ok(Some(DesktopMediaRead {
            status,
            mime_type,
            data: Vec::new(),
        }));
    }

    if let Some(content_length) = response.content_length()
        && content_length > READ_MEDIA_MAX_BYTES as u64
    {
        return Ok(Some(DesktopMediaRead {
            status: 413,
            mime_type,
            data: Vec::new(),
        }));
    }

    let mut data = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if data.len().saturating_add(chunk.len()) > READ_MEDIA_MAX_BYTES {
                    return Ok(Some(DesktopMediaRead {
                        status: 413,
                        mime_type,
                        data: Vec::new(),
                    }));
                }
                data.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return Ok(None),
        }
    }

    Ok(Some(DesktopMediaRead {
        status,
        mime_type,
        data,
    }))
}
