//! Restricted HTML sub-resource resolution confined to the HTML entry's directory subtree.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::{RuntimeError, RuntimeResult};

/// Allowlisted file extensions permitted as HTML preview sub-resources.
///
/// Mirrors `PREVIEW_ASSET_EXTENSIONS` in `apps/server/src/assets/AssetAccess.ts` so inline HTML
/// grants cannot read sibling source files (`.rs`, `.toml`, `.ts`, `.json`, etc.).
pub const PREVIEW_ASSET_EXTENSIONS: &[&str] = &[
    ".htm", ".html", ".pdf", ".avif", ".gif", ".ico", ".jpeg", ".jpg", ".png", ".svg", ".webp",
    ".m4v", ".mp4", ".ogv", ".webm", ".aac", ".flac", ".m4a", ".mp3", ".oga", ".ogg", ".opus",
    ".wav", ".css", ".js", ".mjs", ".otf", ".ttf", ".woff", ".woff2",
];

/// Returns `true` if `path` has an allowlisted preview sub-resource extension.
pub fn is_preview_asset_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };
    let dotted = format!(".{}", ext.to_ascii_lowercase());
    PREVIEW_ASSET_EXTENSIONS.contains(&dotted.as_str())
}

/// Returns `true` if `path` has an HTML file extension (`.html`, `.htm`, or `.shtml`).
pub fn is_html_entry_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("html")
                || ext.eq_ignore_ascii_case("htm")
                || ext.eq_ignore_ascii_case("shtml")
        })
}

fn has_windows_drive_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn normalize_subresource_rel_path(rel_path: &str) -> RuntimeResult<PathBuf> {
    if rel_path.is_empty() || rel_path.contains('\0') {
        return Err(RuntimeError::InvalidInput(
            "sub-resource path must be non-empty and free of NUL bytes".into(),
        ));
    }
    if rel_path.starts_with('/')
        || rel_path.starts_with('\\')
        || has_windows_drive_prefix(rel_path)
        || Path::new(rel_path).is_absolute()
    {
        return Err(RuntimeError::Forbidden(
            "absolute sub-resource paths are not allowed".into(),
        ));
    }

    let mut normalized = PathBuf::new();
    for segment in rel_path.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(RuntimeError::Forbidden(
                "parent directory traversal is not allowed in HTML sub-resources".into(),
            ));
        }
        if segment.starts_with('.') {
            return Err(RuntimeError::Forbidden(format!(
                "hidden path segment '{segment}' is not allowed in HTML sub-resources"
            )));
        }
        normalized.push(segment);
    }

    if normalized.as_os_str().is_empty() {
        return Err(RuntimeError::InvalidInput(
            "sub-resource path must reference a file inside the HTML directory".into(),
        ));
    }

    Ok(normalized)
}

/// Resolves a relative sub-resource requested by an HTML entry file strictly inside that HTML
/// file's directory subtree.
///
/// Rejects:
/// - non-HTML entry files (non-HTML grants never expose sibling files),
/// - hidden segments such as `.git` or `.env` (both in input and after symlink resolution),
/// - `..` traversal and absolute paths,
/// - symlinks resolving outside the HTML file's directory subtree,
/// - non-regular files (directories, etc.).
pub fn resolve_html_subresource(entry_file: &Path, rel_path: &str) -> RuntimeResult<PathBuf> {
    let canonical_entry = dunce::canonicalize(entry_file).map_err(|err| {
        if err.kind() == ErrorKind::NotFound {
            RuntimeError::NotFound(format!(
                "HTML entry file not found: {}",
                entry_file.display()
            ))
        } else {
            RuntimeError::Io(err)
        }
    })?;

    if !std::fs::metadata(&canonical_entry)?.is_file() {
        return Err(RuntimeError::InvalidInput(
            "HTML entry path must point to a regular file".into(),
        ));
    }
    if !is_html_entry_path(&canonical_entry) {
        return Err(RuntimeError::Forbidden(
            "non-HTML asset grants cannot expose sibling files".into(),
        ));
    }

    let entry_dir = canonical_entry.parent().ok_or_else(|| {
        RuntimeError::InvalidInput("HTML entry file has no parent directory".into())
    })?;
    let canonical_base = dunce::canonicalize(entry_dir)?;

    let relative = normalize_subresource_rel_path(rel_path)?;
    if !is_preview_asset_extension(&relative) {
        return Err(RuntimeError::Forbidden(format!(
            "HTML sub-resource extension is not allowlisted: {rel_path}"
        )));
    }
    let candidate = canonical_base.join(&relative);

    let canonical_target = dunce::canonicalize(&candidate).map_err(|err| {
        if err.kind() == ErrorKind::NotFound {
            RuntimeError::NotFound(format!("HTML sub-resource not found: {rel_path}"))
        } else {
            RuntimeError::Io(err)
        }
    })?;

    if !is_preview_asset_extension(&canonical_target) {
        return Err(RuntimeError::Forbidden(
            "HTML sub-resource resolves to a non-allowlisted file extension".into(),
        ));
    }

    let Ok(resolved_rel) = canonical_target.strip_prefix(&canonical_base) else {
        return Err(RuntimeError::Forbidden(
            "HTML sub-resource resolves outside the HTML entry directory subtree".into(),
        ));
    };

    let mut has_component = false;
    for component in resolved_rel.components() {
        match component {
            Component::Normal(part) => {
                has_component = true;
                if part.to_string_lossy().starts_with('.') {
                    return Err(RuntimeError::Forbidden(
                        "HTML sub-resource resolves to a hidden path".into(),
                    ));
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(RuntimeError::Forbidden(
                    "HTML sub-resource escapes the HTML entry directory subtree".into(),
                ));
            }
        }
    }

    if !has_component {
        return Err(RuntimeError::Forbidden(
            "HTML sub-resource cannot resolve to the entry directory itself".into(),
        ));
    }

    if !std::fs::metadata(&canonical_target)?.is_file() {
        return Err(RuntimeError::Forbidden(
            "HTML sub-resource must resolve to a regular file".into(),
        ));
    }

    Ok(canonical_target)
}
