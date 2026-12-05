//! HTTP response headers, Content-Security-Policy sandboxing, and RFC 5987 Content-Disposition.

use std::fmt::Write as _;
use std::path::Path;

use http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    X_CONTENT_TYPE_OPTIONS,
};
use http::{HeaderMap, HeaderValue};

/// Route prefix for signed asset URLs.
pub const ASSET_ROUTE_PREFIX: &str = "/api/assets";

/// Route prefix for signed attachment upload URLs.
pub const ATTACHMENT_UPLOAD_ROUTE_PREFIX: &str = "/api/attachments/upload";

/// Sandbox CSP applied to inline SVG and other XML document assets.
pub const SVG_CONTENT_SECURITY_POLICY: &str =
    "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// Sandbox CSP applied to inline HTML previews (opaque origin blocks cookies/storage/API access).
pub const HTML_CONTENT_SECURITY_POLICY: &str =
    "sandbox allow-scripts allow-forms allow-popups allow-downloads";

/// Strict sandbox CSP applied to all attachment downloads.
pub const DOWNLOAD_CONTENT_SECURITY_POLICY: &str = "default-src 'none'; sandbox";

/// Cache-Control header preventing shared or persistent caching of authenticated assets.
pub const ASSET_CACHE_CONTROL: &str = "private, no-store";

fn is_mime_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'_' | b'!' | b'#' | b'$' | b'&' | b'^' | b'.' | b'+' | b'-'
        )
}

fn is_valid_mime_token(mime: &str) -> bool {
    let Some((kind, subtype)) = mime.split_once('/') else {
        return false;
    };
    !kind.is_empty()
        && !subtype.is_empty()
        && !subtype.contains('/')
        && kind.bytes().all(is_mime_token_byte)
        && subtype.bytes().all(is_mime_token_byte)
}

/// Returns `true` when `mime` represents an XML document type (`/xml`, `/xml-*`, or `*+xml`).
pub fn is_xml_document_mime_type(mime: &str) -> bool {
    let lower = mime.trim().to_ascii_lowercase();
    lower.ends_with("+xml") || lower.ends_with("/xml") || lower.contains("/xml-")
}

/// Returns `true` when `mime` is safe to serve on a forced-download response.
///
/// Rejects malformed MIME values as well as `text/html`, `*/xml`, `*/xml-*`, and `*+xml`
/// so proxies stripping `Content-Disposition` cannot execute downloaded documents.
pub fn is_safe_download_mime_type(mime: &str) -> bool {
    if !is_valid_mime_token(mime) {
        return false;
    }
    let lower = mime.trim().to_ascii_lowercase();
    lower != "text/html" && !is_xml_document_mime_type(&lower)
}

fn known_preview_mime_for_extension(ext_lower: &str) -> Option<&'static str> {
    match ext_lower {
        "htm" | "html" | "shtml" => Some("text/html"),
        "svg" => Some("image/svg+xml"),
        "xhtml" | "xht" => Some("application/xhtml+xml"),
        "xml" | "xsl" => Some("application/xml"),
        "rss" => Some("application/rss+xml"),
        "pdf" => Some("application/pdf"),
        "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "pptx" => Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
        "odt" => Some("application/vnd.oasis.opendocument.text"),
        "ods" => Some("application/vnd.oasis.opendocument.spreadsheet"),
        "odp" => Some("application/vnd.oasis.opendocument.presentation"),
        "rtf" => Some("application/rtf"),
        "epub" => Some("application/epub+zip"),
        "ipynb" => Some("application/x-ipynb+json"),
        "ttf" => Some("font/ttf"),
        "otf" => Some("font/otf"),
        "woff" => Some("font/woff"),
        "woff2" => Some("font/woff2"),
        "sqlite" | "sqlite3" | "db" => Some("application/vnd.sqlite3"),
        "bin" => Some("application/octet-stream"),
        _ => None,
    }
}

/// Resolves the canonical inline MIME type for an asset path and optional claimed MIME.
///
/// Both the served `Content-Type` and sandbox `Content-Security-Policy` derive from this
/// single decision so the two headers can never disagree.
pub fn inline_asset_mime_type(path: &Path, claimed_mime: Option<&str>) -> String {
    if let Some(claimed) = claimed_mime {
        let base = claimed.split(';').next().unwrap_or_default().trim();
        if is_valid_mime_token(base) {
            return base.to_ascii_lowercase();
        }
    }

    if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
        let ext_lower = ext.to_ascii_lowercase();
        if let Some(mime) = known_preview_mime_for_extension(&ext_lower) {
            return mime.to_string();
        }
    }

    mime_guess::from_path(path)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string()
}

fn rfc5987_percent_encode(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let keep_unencoded = matches!(
            byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~'
        );
        if keep_unencoded {
            encoded.push(char::from(*byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Builds a `Content-Disposition: attachment` header value with a sanitized ASCII fallback
/// and an RFC 5987 `filename*=UTF-8''...` parameter whenever non-ASCII characters are present.
///
/// Control characters, double quotes, and backslashes are replaced with `_`.
pub fn download_content_disposition(file_name: Option<&str>) -> String {
    let Some(raw_name) = file_name else {
        return "attachment".to_string();
    };

    let sanitized: String = raw_name
        .chars()
        .map(|ch| {
            if ch.is_control() || ch == '"' || ch == '\\' {
                '_'
            } else {
                ch
            }
        })
        .collect();

    let ascii_fallback: String = sanitized
        .chars()
        .map(|ch| {
            if ('\u{0020}'..='\u{007e}').contains(&ch) {
                ch
            } else {
                '_'
            }
        })
        .collect();

    if ascii_fallback == sanitized {
        format!("attachment; filename=\"{ascii_fallback}\"")
    } else {
        let extended = rfc5987_percent_encode(&sanitized);
        format!("attachment; filename=\"{ascii_fallback}\"; filename*=UTF-8''{extended}")
    }
}

/// Constructs security-hardened HTTP response headers for serving an inline or downloaded asset.
pub fn asset_response_headers(
    path: &Path,
    claimed_mime: Option<&str>,
    download: bool,
    filename: Option<&str>,
) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(ASSET_CACHE_CONTROL));

    if download {
        let disposition = download_content_disposition(filename);
        let disposition_value = HeaderValue::from_str(&disposition)
            .unwrap_or_else(|_| HeaderValue::from_static("attachment"));
        headers.insert(CONTENT_DISPOSITION, disposition_value);
        headers.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(DOWNLOAD_CONTENT_SECURITY_POLICY),
        );

        let content_type = match claimed_mime {
            Some(mime) if is_safe_download_mime_type(mime) => HeaderValue::from_str(mime.trim())
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
            _ => HeaderValue::from_static("application/octet-stream"),
        };
        headers.insert(CONTENT_TYPE, content_type);
        return headers;
    }

    let mime_type = inline_asset_mime_type(path, claimed_mime);
    if mime_type == "text/html" {
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        headers.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(HTML_CONTENT_SECURITY_POLICY),
        );
        return headers;
    }

    let content_type = HeaderValue::from_str(&mime_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    headers.insert(CONTENT_TYPE, content_type);

    if is_xml_document_mime_type(&mime_type) {
        headers.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(SVG_CONTENT_SECURITY_POLICY),
        );
    }

    headers
}
