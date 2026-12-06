//! Static Astro `dist/` hosting with multi-page index resolution, SPA fallback, path traversal
//! confinement, and baseline single-origin security headers.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::extract::State;
use axum::http::header::{
    ACCEPT, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};

use crate::http::{HttpError, HttpResult, header_str};
use crate::state::ServerState;

/// Fallback handler serving Astro `dist/` static assets and SPA routes while keeping `/api/*`,
/// `/ws`, `/mcp`, `/oauth/*`, and `/.well-known/*` strictly non-SPA 404 JSON responses.
pub(crate) async fn fallback_handler(
    State(state): State<ServerState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> HttpResult<Response> {
    let raw_path = uri.path();
    if is_reserved_backend_path(raw_path) {
        return Err(HttpError::not_found(format!(
            "no backend route registered for {method} {raw_path}"
        )));
    }

    let decoded_path = decode_and_validate_path(raw_path)?;
    if is_reserved_backend_path(&decoded_path) {
        return Err(HttpError::not_found(format!(
            "no backend route registered for {method} {decoded_path}"
        )));
    }

    if !matches!(method, Method::GET | Method::HEAD) {
        return Ok((StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").into_response());
    }

    let Some(static_dir) = state.services().config.static_dir.as_deref() else {
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            [(
                CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            )],
            "No static directory configured.",
        )
            .into_response());
    };

    let canonical_root = std::fs::canonicalize(static_dir).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            HttpError::not_found("configured static directory does not exist")
        } else {
            HttpError::from(error)
        }
    })?;

    let rel_path = build_relative_path(&decoded_path)?;
    let resolved = resolve_static_target(&canonical_root, &rel_path, &headers)?;

    let Some(file_path) = resolved else {
        return Ok((StatusCode::NOT_FOUND, "Not Found").into_response());
    };

    let bytes = tokio::fs::read(&file_path).await?;
    let mime = static_mime_type(&file_path);
    let is_html = mime.starts_with("text/html");
    let is_immutable_bundle_asset = !is_html
        && file_path
            .strip_prefix(&canonical_root)
            .ok()
            .and_then(|rel| rel.components().next())
            .is_some_and(|first| matches!(first.as_os_str().to_str(), Some("_astro" | "assets")));

    let mut response_headers = HeaderMap::new();
    if let Ok(ct) = HeaderValue::from_str(&mime) {
        response_headers.insert(CONTENT_TYPE, ct);
    }
    response_headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response_headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static(if is_immutable_bundle_asset {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        }),
    );
    if is_html {
        response_headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
        response_headers.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'"),
        );
    }
    if let Ok(len) = HeaderValue::from_str(&bytes.len().to_string()) {
        response_headers.insert(CONTENT_LENGTH, len);
    }

    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(bytes)
    };
    Ok((StatusCode::OK, response_headers, body).into_response())
}

fn is_reserved_backend_path(path: &str) -> bool {
    let first_segment = path
        .split('/')
        .find(|segment| !segment.is_empty() && *segment != ".");
    matches!(
        first_segment,
        Some("api" | "ws" | "mcp" | "oauth" | ".well-known")
    )
}

fn decode_and_validate_path(raw_path: &str) -> HttpResult<String> {
    let bytes = raw_path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[idx + 1]), hex_nibble(bytes[idx + 2]))
        {
            decoded.push((hi << 4) | lo);
            idx += 3;
            continue;
        }
        decoded.push(bytes[idx]);
        idx += 1;
    }

    let text = String::from_utf8(decoded).map_err(|_| {
        HttpError::json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid_static_path", "message": "path is not valid UTF-8" }),
        )
    })?;
    if text.contains('\0') || text.contains('\\') {
        return Err(HttpError::json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid_static_path", "message": "invalid static file path" }),
        ));
    }
    Ok(text)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn build_relative_path(decoded_path: &str) -> HttpResult<PathBuf> {
    let mut rel = PathBuf::new();
    for segment in decoded_path.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || has_drive_prefix(segment) {
            return Err(HttpError::json(
                StatusCode::BAD_REQUEST,
                serde_json::json!({ "error": "invalid_static_path", "message": "path traversal is not allowed" }),
            ));
        }
        rel.push(segment);
    }
    Ok(rel)
}

fn has_drive_prefix(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn resolve_contained_file(canonical_root: &Path, candidate: &Path) -> HttpResult<Option<PathBuf>> {
    let canonical_target = match std::fs::canonicalize(candidate) {
        Ok(path) => path,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(HttpError::from(error)),
    };

    if canonical_target.strip_prefix(canonical_root).is_err() {
        return Err(HttpError::forbidden(
            None,
            "requested static file escapes static_dir",
        ));
    }

    let meta = std::fs::metadata(&canonical_target)?;
    if meta.is_file() {
        Ok(Some(canonical_target))
    } else {
        Ok(None)
    }
}

fn resolve_static_target(
    canonical_root: &Path,
    rel_path: &Path,
    headers: &HeaderMap,
) -> HttpResult<Option<PathBuf>> {
    if rel_path.as_os_str().is_empty() {
        return resolve_contained_file(canonical_root, &canonical_root.join("index.html"));
    }

    let direct = canonical_root.join(rel_path);
    if let Some(found) = resolve_contained_file(canonical_root, &direct)? {
        return Ok(Some(found));
    }

    // Astro static multi-page routes (`/privacy/`, `/epub-preview/`, `/licenses/`).
    let nested_index = direct.join("index.html");
    if let Some(found) = resolve_contained_file(canonical_root, &nested_index)? {
        return Ok(Some(found));
    }

    // Never SPA-fallback missing hashed assets or explicit file extensions.
    let is_astro_asset = rel_path
        .components()
        .next()
        .is_some_and(|first| first.as_os_str() == "_astro");
    if is_astro_asset || rel_path.extension().is_some() {
        return Ok(None);
    }

    let accepts_html = header_str(headers, &ACCEPT)
        .is_none_or(|accept| accept.contains("text/html") || accept.contains("*/*"));
    if !accepts_html {
        return Ok(None);
    }

    resolve_contained_file(canonical_root, &canonical_root.join("index.html"))
}

fn static_mime_type(path: &Path) -> String {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
    {
        return "text/html; charset=utf-8".to_owned();
    }
    mime_guess::from_path(path)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_owned()
}
