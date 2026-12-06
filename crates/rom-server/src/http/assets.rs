//! CSP-sandboxed signed asset serving (`/api/assets/*`) and safe attachment uploads/downloads
//! (`/api/attachments/*`).

use std::path::Path as FsPath;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, TimeDelta, Utc};
use rom_protocol::AuthEnvironmentScope;
use rom_protocol::http::{
    ENVIRONMENT_REQUEST_INVALID_TAG, EnvironmentAuthInvalidReason, EnvironmentHttpErrorCode,
    EnvironmentRequestInvalidReason,
};
use rom_runtime::assets::{SignAssetOptions, asset_response_headers};
use rom_runtime::auth::{base64url_decode, base64url_encode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::error::ServerResult;
use crate::http::{HttpError, HttpResult, auth, header_by_name, header_str, set_no_store_headers};
use crate::state::{ServerServices, ServerState};

const DEFAULT_ATTACHMENT_URL_TTL_SECONDS: i64 = 3_600;
const ATTACHMENT_UPLOAD_TOKEN_DOMAIN: &str = "romulus-attachment-upload:";

/// Signed claims embedded inside an attachment upload URL token (`/api/attachments/upload/{token}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AttachmentUploadTokenClaims {
    pub(crate) upload_id: String,
    pub(crate) file_name: String,
    pub(crate) exp: i64,
}

fn upload_token_domain_message(body: &str) -> Vec<u8> {
    let mut message = Vec::with_capacity(ATTACHMENT_UPLOAD_TOKEN_DOMAIN.len() + body.len());
    message.extend_from_slice(ATTACHMENT_UPLOAD_TOKEN_DOMAIN.as_bytes());
    message.extend_from_slice(body.as_bytes());
    message
}

/// Mints a short-lived HMAC-SHA256 upload token bound to `(upload_id, file_name, expires_at)`.
pub(crate) fn mint_attachment_upload_token(
    services: &ServerServices,
    upload_id: &str,
    file_name: &str,
    ttl_seconds: i64,
) -> ServerResult<(String, DateTime<Utc>)> {
    let expires_at = Utc::now() + TimeDelta::seconds(ttl_seconds.clamp(1, 3_600));
    let claims = AttachmentUploadTokenClaims {
        upload_id: upload_id.to_owned(),
        file_name: file_name.to_owned(),
        exp: expires_at.timestamp(),
    };
    let payload_bytes = serde_json::to_vec(&claims)?;
    let body = base64url_encode(payload_bytes);
    let signature = services
        .auth
        .signing_key()
        .sign_base64url(&upload_token_domain_message(&body))?;
    Ok((format!("{body}.{signature}"), expires_at))
}

/// Verifies an HMAC-SHA256 upload token and rejects tampered, malformed, or expired tokens.
pub(crate) fn verify_attachment_upload_token(
    services: &ServerServices,
    token: &str,
    now: DateTime<Utc>,
) -> HttpResult<AttachmentUploadTokenClaims> {
    let mut parts = token.trim().split('.');
    let (Some(body), Some(signature), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "malformed attachment upload token",
            false,
        ));
    };
    if body.is_empty() || signature.is_empty() {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "malformed attachment upload token",
            false,
        ));
    }
    let valid = services
        .auth
        .signing_key()
        .verify_base64url(&upload_token_domain_message(body), signature)
        .unwrap_or(false);
    if !valid {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "invalid attachment upload token signature",
            false,
        ));
    }
    let payload_bytes = base64url_decode(body).map_err(|_| {
        HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "malformed attachment upload token payload",
            false,
        )
    })?;
    let claims: AttachmentUploadTokenClaims =
        serde_json::from_slice(&payload_bytes).map_err(|_| {
            HttpError::auth_invalid(
                EnvironmentAuthInvalidReason::InvalidCredential,
                None,
                "invalid attachment upload token claims",
                false,
            )
        })?;
    if claims.upload_id.trim().is_empty() {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "attachment upload token is missing an upload id",
            false,
        ));
    }
    if claims.exp <= now.timestamp() {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "attachment upload token has expired",
            false,
        ));
    }
    Ok(claims)
}

/// Builds the router for `/api/assets/*` and `/api/attachments/*`.
pub fn assets_router() -> Router<ServerState> {
    Router::new()
        .route("/api/assets/{token}", get(serve_signed_asset_handler))
        .route(
            "/api/assets/{token}/{*subpath}",
            get(serve_signed_html_subresource_handler),
        )
        .route("/api/attachments/upload", post(upload_attachment_handler))
        .route(
            "/api/attachments/upload/{token}",
            post(upload_attachment_with_token_handler),
        )
        .route(
            "/api/attachments/{file_name}",
            get(serve_attachment_handler),
        )
}

async fn serve_signed_asset_handler(
    State(state): State<ServerState>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> HttpResult<Response> {
    let claims = state.services().asset_signer.verify_token(&token)?;
    let response_headers = asset_response_headers(
        &claims.canonical_path,
        claims.mime_type.as_deref(),
        claims.download,
        claims.file_name.as_deref(),
    );
    serve_file_with_headers(
        &claims.canonical_path,
        response_headers,
        header_str(&headers, &RANGE),
    )
    .await
}

async fn serve_signed_html_subresource_handler(
    State(state): State<ServerState>,
    Path((token, subpath)): Path<(String, String)>,
    headers: HeaderMap,
) -> HttpResult<Response> {
    if !subpath.contains('/')
        && !subpath.contains('\\')
        && subpath != "."
        && subpath != ".."
        && let Ok(claims) = state.services().asset_signer.verify_token(&token)
    {
        let expected_name = claims
            .file_name
            .as_deref()
            .or_else(|| claims.canonical_path.file_name().and_then(|n| n.to_str()));
        if expected_name == Some(subpath.as_str()) || !claims.allow_html_subresources {
            let response_headers = asset_response_headers(
                &claims.canonical_path,
                claims.mime_type.as_deref(),
                claims.download,
                claims.file_name.as_deref(),
            );
            return serve_file_with_headers(
                &claims.canonical_path,
                response_headers,
                header_str(&headers, &RANGE),
            )
            .await;
        }
    }
    let resolved = state
        .services()
        .asset_signer
        .verify_subresource(&token, &subpath)?;
    let response_headers = asset_response_headers(&resolved, None, false, None);
    serve_file_with_headers(&resolved, response_headers, header_str(&headers, &RANGE)).await
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentUploadQuery {
    #[serde(default)]
    file_name: Option<String>,
}

async fn upload_attachment_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<AttachmentUploadQuery>,
    body: Body,
) -> HttpResult<Response> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationOperate],
    )?;
    store_uploaded_attachment(&state, &headers, query.file_name.as_deref(), body).await
}

async fn upload_attachment_with_token_handler(
    State(state): State<ServerState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<AttachmentUploadQuery>,
    body: Body,
) -> HttpResult<Response> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationOperate],
    )?;
    let claims = verify_attachment_upload_token(state.services(), &token, Utc::now())?;
    let effective_file_name = query
        .file_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or(Some(claims.file_name.as_str()));
    store_uploaded_attachment(&state, &headers, effective_file_name, body).await
}

async fn store_uploaded_attachment(
    state: &ServerState,
    headers: &HeaderMap,
    query_file_name: Option<&str>,
    body: Body,
) -> HttpResult<Response> {
    let services = state.services();
    let max_bytes = services.attachments.max_bytes();

    if let Some(raw_len) = header_str(headers, &CONTENT_LENGTH)
        && let Ok(declared_len) = raw_len.parse::<usize>()
        && declared_len > max_bytes
    {
        return Err(payload_too_large_error(declared_len, max_bytes));
    }

    let limit = max_bytes.saturating_add(1);
    let bytes = axum::body::to_bytes(body, limit)
        .await
        .map_err(|_| payload_too_large_error(limit, max_bytes))?;
    if bytes.len() > max_bytes {
        return Err(payload_too_large_error(bytes.len(), max_bytes));
    }

    let original_name = query_file_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| header_by_name(headers, "x-file-name"));

    let stored = services.attachments.store(original_name, &bytes)?;

    let expires_at = Utc::now() + TimeDelta::seconds(DEFAULT_ATTACHMENT_URL_TTL_SECONDS);
    let inline_signed = services.asset_signer.sign_path(
        &stored.path,
        expires_at,
        SignAssetOptions {
            download: false,
            file_name: Some(stored.file_name.clone()),
            mime_type: None,
        },
    )?;
    let download_signed = services.asset_signer.sign_path(
        &stored.path,
        expires_at,
        SignAssetOptions {
            download: true,
            file_name: original_name
                .map(str::to_owned)
                .or_else(|| Some(stored.file_name.clone())),
            mime_type: None,
        },
    )?;

    let mut response = (
        StatusCode::CREATED,
        Json(json!({
            "id": stored.id,
            "fileName": stored.file_name,
            "extension": stored.extension,
            "sizeBytes": stored.size_bytes,
            "sha256": stored.sha256,
            "url": inline_signed.relative_url,
            "downloadUrl": download_signed.relative_url,
        })),
    )
        .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

#[derive(Debug, Default, Deserialize)]
struct ServeAttachmentQuery {
    #[serde(default)]
    download: Option<String>,
}

async fn serve_attachment_handler(
    State(state): State<ServerState>,
    Path(file_name): Path<String>,
    Query(query): Query<ServeAttachmentQuery>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Response> {
    let _session = auth::authenticate_environment(
        &state,
        "GET",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationRead],
    )?;

    let resolved = state.services().attachments.resolve_file(&file_name)?;
    let download = query
        .download
        .as_deref()
        .is_some_and(|flag| matches!(flag.trim(), "1" | "true" | "yes"));
    let response_headers = asset_response_headers(&resolved, None, download, Some(&file_name));
    serve_file_with_headers(&resolved, response_headers, header_str(&headers, &RANGE)).await
}

fn payload_too_large_error(actual: usize, max_bytes: usize) -> HttpError {
    HttpError::json(
        StatusCode::PAYLOAD_TOO_LARGE,
        json!({
            "_tag": ENVIRONMENT_REQUEST_INVALID_TAG,
            "code": EnvironmentHttpErrorCode::InvalidRequest.as_str(),
            "reason": EnvironmentRequestInvalidReason::InvalidCommand.as_str(),
            "traceId": Uuid::new_v4().to_string(),
            "message": format!(
                "attachment payload ({actual} bytes) exceeds maximum allowed size ({max_bytes} bytes)"
            ),
        }),
    )
}

enum ByteRange {
    Range { start: usize, end_inclusive: usize },
    Unsatisfiable,
}

fn parse_byte_range(header: &str, total_len: usize) -> Option<ByteRange> {
    let trimmed = header.trim();
    let prefix = trimmed.get(..6)?;
    if !prefix.eq_ignore_ascii_case("bytes=") {
        return None;
    }
    let spec = trimmed.get(6..)?;
    if spec.contains(',') {
        return None;
    }
    let (start_str, end_str) = spec.split_once('-')?;
    if start_str.is_empty() && end_str.is_empty() {
        return None;
    }
    if total_len == 0 {
        return Some(ByteRange::Unsatisfiable);
    }

    if start_str.is_empty() {
        let suffix: usize = end_str.parse().ok()?;
        if suffix == 0 {
            return Some(ByteRange::Unsatisfiable);
        }
        let start = total_len.saturating_sub(suffix);
        return Some(ByteRange::Range {
            start,
            end_inclusive: total_len - 1,
        });
    }

    let start: usize = start_str.parse().ok()?;
    if start >= total_len {
        return Some(ByteRange::Unsatisfiable);
    }
    let end_inclusive = if end_str.is_empty() {
        total_len - 1
    } else {
        let requested_end: usize = end_str.parse().ok()?;
        if requested_end < start {
            return None;
        }
        requested_end.min(total_len - 1)
    };
    Some(ByteRange::Range {
        start,
        end_inclusive,
    })
}

async fn serve_file_with_headers(
    path: &FsPath,
    mut headers: HeaderMap,
    range_header: Option<&str>,
) -> HttpResult<Response> {
    let bytes = tokio::fs::read(path).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            HttpError::not_found("asset file not found")
        } else {
            HttpError::from(error)
        }
    })?;
    let total_len = bytes.len();
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));

    if let Some(raw_range) = range_header
        && let Some(parsed) = parse_byte_range(raw_range, total_len)
    {
        match parsed {
            ByteRange::Unsatisfiable => {
                if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total_len}")) {
                    headers.insert(CONTENT_RANGE, val);
                }
                return Ok(
                    (StatusCode::RANGE_NOT_SATISFIABLE, headers, Body::empty()).into_response()
                );
            }
            ByteRange::Range {
                start,
                end_inclusive,
            } => {
                let slice = bytes
                    .get(start..=end_inclusive)
                    .unwrap_or_default()
                    .to_vec();
                if let Ok(val) =
                    HeaderValue::from_str(&format!("bytes {start}-{end_inclusive}/{total_len}"))
                {
                    headers.insert(CONTENT_RANGE, val);
                }
                if let Ok(len_val) = HeaderValue::from_str(&slice.len().to_string()) {
                    headers.insert(CONTENT_LENGTH, len_val);
                }
                return Ok(
                    (StatusCode::PARTIAL_CONTENT, headers, Body::from(slice)).into_response()
                );
            }
        }
    }

    if let Ok(len_val) = HeaderValue::from_str(&total_len.to_string()) {
        headers.insert(CONTENT_LENGTH, len_val);
    }
    Ok((StatusCode::OK, headers, Body::from(bytes)).into_response())
}
