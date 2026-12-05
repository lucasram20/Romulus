//! HMAC-SHA256 signed asset URLs with canonical path binding and serve-time `FileIdentity` checks.

use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::assets::headers::{ASSET_ROUTE_PREFIX, inline_asset_mime_type};
use crate::assets::subtree::resolve_html_subresource;
use crate::{RuntimeError, RuntimeResult};

type HmacSha256 = Hmac<Sha256>;

const ASSET_CLAIMS_VERSION: u8 = 1;

/// Cross-platform file identity recorded at URL sign time and rechecked at serve time.
///
/// Captures `dev`/`ino` on Unix platforms and `len`/`modified_ms` everywhere so replacing
/// or swapping the underlying file invalidates previously signed URLs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileIdentity {
    /// Unix device identifier (`None` on non-Unix platforms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dev: Option<u64>,
    /// Unix inode identifier (`None` on non-Unix platforms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ino: Option<u64>,
    /// File length in bytes.
    pub len: u64,
    /// Last modification timestamp in milliseconds since Unix epoch.
    pub modified_ms: i64,
}

impl FileIdentity {
    /// Captures the identity of a regular file after canonicalizing `path`.
    pub fn from_path(path: &Path) -> RuntimeResult<Self> {
        let canonical = dunce::canonicalize(path).map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                RuntimeError::NotFound(format!("asset file not found: {}", path.display()))
            } else {
                RuntimeError::Io(err)
            }
        })?;
        Self::from_canonical_path(&canonical)
    }

    /// Captures the identity of an already-canonicalized regular file (rejecting symlinks/dirs).
    pub(crate) fn from_canonical_path(canonical_path: &Path) -> RuntimeResult<Self> {
        let meta = std::fs::symlink_metadata(canonical_path).map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                RuntimeError::NotFound(format!(
                    "asset file not found: {}",
                    canonical_path.display()
                ))
            } else {
                RuntimeError::Io(err)
            }
        })?;

        if !meta.is_file() {
            return Err(RuntimeError::Forbidden(format!(
                "asset target is not a regular file: {}",
                canonical_path.display()
            )));
        }

        let modified_ms = match meta.modified() {
            Ok(system_time) => {
                let dt: DateTime<Utc> = system_time.into();
                dt.timestamp_millis()
            }
            Err(_) => 0,
        };

        #[cfg(unix)]
        let (dev, ino) = {
            use std::os::unix::fs::MetadataExt;
            (Some(meta.dev()), Some(meta.ino()))
        };

        #[cfg(not(unix))]
        let (dev, ino) = (None, None);

        Ok(Self {
            dev,
            ino,
            len: meta.len(),
            modified_ms,
        })
    }
}

/// Optional metadata carried inside signed asset claims.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignAssetOptions {
    /// Whether the asset must be served as a forced download.
    pub download: bool,
    /// Optional download filename (sanitized via RFC 5987 when served).
    pub file_name: Option<String>,
    /// Optional claimed MIME type (validated against safe download/CSP policies).
    pub mime_type: Option<String>,
}

/// Signed payload embedded inside an asset URL token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetClaims {
    /// Claims format version (`1`).
    pub version: u8,
    /// Canonical filesystem path bound at signing time.
    pub canonical_path: PathBuf,
    /// File identity snapshot bound at signing time and rechecked at serve time.
    pub identity: FileIdentity,
    /// UTC expiration timestamp after which the signed URL is rejected.
    pub expires_at: DateTime<Utc>,
    /// Whether this grant forces download semantics.
    #[serde(default)]
    pub download: bool,
    /// Optional filename for `Content-Disposition`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// Optional MIME type carried by the grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// True only for inline HTML grants; non-HTML grants never expose sibling files.
    #[serde(default)]
    pub allow_html_subresources: bool,
}

/// Result of signing an asset path.
#[derive(Clone, PartialEq, Eq)]
pub struct SignedAsset {
    /// Compact `<base64url-payload>.<base64url-hmac>` token.
    pub token: String,
    /// Single-origin relative URL under [`ASSET_ROUTE_PREFIX`].
    pub relative_url: String,
    /// Decoded claims bound into `token`.
    pub claims: AssetClaims,
}

impl fmt::Debug for SignedAsset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignedAsset")
            .field("token", &"[REDACTED]")
            .field("relative_url", &"[REDACTED]")
            .field("claims", &self.claims)
            .finish()
    }
}

/// Signs and verifies asset URLs with HMAC-SHA256, expiry checks, and serve-time `FileIdentity`
/// validation.
#[derive(Clone)]
pub struct AssetSigner {
    secret: Vec<u8>,
}

impl fmt::Debug for AssetSigner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AssetSigner")
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

impl AssetSigner {
    /// Creates a signer from caller-supplied secret key material.
    pub fn new(secret: Vec<u8>) -> RuntimeResult<Self> {
        if secret.is_empty() {
            return Err(RuntimeError::Crypto(
                "asset signing secret must not be empty".into(),
            ));
        }
        Ok(Self { secret })
    }

    /// Creates a signer with a freshly generated 32-byte random key.
    pub fn generate() -> Self {
        let mut secret = vec![0u8; 32];
        rand::fill(&mut secret[..]);
        Self { secret }
    }

    fn compute_signature(&self, encoded_payload: &str) -> RuntimeResult<String> {
        let mut mac = HmacSha256::new_from_slice(&self.secret)
            .map_err(|err| RuntimeError::Crypto(format!("failed to initialize HMAC: {err}")))?;
        mac.update(encoded_payload.as_bytes());
        let tag = mac.finalize().into_bytes();
        Ok(URL_SAFE_NO_PAD.encode(tag))
    }

    fn verify_signature(&self, encoded_payload: &str, signature_b64: &str) -> RuntimeResult<()> {
        let sig_bytes = URL_SAFE_NO_PAD
            .decode(signature_b64)
            .map_err(|_| RuntimeError::Unauthorized("malformed asset URL signature".into()))?;
        let mut mac = HmacSha256::new_from_slice(&self.secret)
            .map_err(|err| RuntimeError::Crypto(format!("failed to initialize HMAC: {err}")))?;
        mac.update(encoded_payload.as_bytes());
        mac.verify_slice(&sig_bytes)
            .map_err(|_| RuntimeError::Unauthorized("invalid asset URL signature".into()))
    }

    /// Canonicalizes `path`, snapshots its [`FileIdentity`], and mints a signed asset URL.
    pub fn sign_path(
        &self,
        path: &Path,
        expires_at: DateTime<Utc>,
        options: SignAssetOptions,
    ) -> RuntimeResult<SignedAsset> {
        let canonical_path = dunce::canonicalize(path).map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                RuntimeError::NotFound(format!("asset file not found: {}", path.display()))
            } else {
                RuntimeError::Io(err)
            }
        })?;
        let identity = FileIdentity::from_canonical_path(&canonical_path)?;
        let allow_html_subresources = !options.download
            && inline_asset_mime_type(&canonical_path, options.mime_type.as_deref()) == "text/html";

        let claims = AssetClaims {
            version: ASSET_CLAIMS_VERSION,
            canonical_path,
            identity,
            expires_at,
            download: options.download,
            file_name: options.file_name,
            mime_type: options.mime_type,
            allow_html_subresources,
        };

        let payload_json = serde_json::to_vec(&claims)?;
        let encoded_payload = URL_SAFE_NO_PAD.encode(&payload_json);
        let signature = self.compute_signature(&encoded_payload)?;
        let token = format!("{encoded_payload}.{signature}");
        let relative_url = format!("{ASSET_ROUTE_PREFIX}/{token}");

        Ok(SignedAsset {
            token,
            relative_url,
            claims,
        })
    }

    /// Verifies a signed token at `now`, checking HMAC signature, expiry, canonical path stability,
    /// and serve-time [`FileIdentity`].
    pub fn verify_token_at(&self, token: &str, now: DateTime<Utc>) -> RuntimeResult<AssetClaims> {
        let mut parts = token.split('.');
        let Some(encoded_payload) = parts.next() else {
            return Err(RuntimeError::Unauthorized(
                "missing asset token payload".into(),
            ));
        };
        let Some(signature_b64) = parts.next() else {
            return Err(RuntimeError::Unauthorized(
                "missing asset token signature".into(),
            ));
        };
        if encoded_payload.is_empty() || signature_b64.is_empty() || parts.next().is_some() {
            return Err(RuntimeError::Unauthorized(
                "malformed asset token structure".into(),
            ));
        }

        self.verify_signature(encoded_payload, signature_b64)?;

        let payload_bytes = URL_SAFE_NO_PAD
            .decode(encoded_payload)
            .map_err(|_| RuntimeError::Unauthorized("malformed asset token payload".into()))?;
        let claims: AssetClaims = serde_json::from_slice(&payload_bytes)
            .map_err(|_| RuntimeError::Unauthorized("invalid asset token claims".into()))?;

        if claims.version != ASSET_CLAIMS_VERSION {
            return Err(RuntimeError::Unauthorized(
                "unsupported asset token version".into(),
            ));
        }
        if claims.expires_at <= now {
            return Err(RuntimeError::Unauthorized(
                "signed asset URL has expired".into(),
            ));
        }

        let current_canonical = dunce::canonicalize(&claims.canonical_path).map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                RuntimeError::NotFound("signed asset file no longer exists".into())
            } else {
                RuntimeError::Io(err)
            }
        })?;
        if current_canonical != claims.canonical_path {
            return Err(RuntimeError::Forbidden(
                "signed asset path changed or was replaced by a symlink".into(),
            ));
        }

        let current_identity = FileIdentity::from_canonical_path(&claims.canonical_path)?;
        if current_identity != claims.identity {
            return Err(RuntimeError::Forbidden(
                "signed asset file was modified or replaced after signing".into(),
            ));
        }

        Ok(claims)
    }

    /// Verifies a signed token against the current UTC clock (`Utc::now()`).
    pub fn verify_token(&self, token: &str) -> RuntimeResult<AssetClaims> {
        self.verify_token_at(token, Utc::now())
    }

    /// Verifies a relative asset URL (`/api/assets/<token>`) at `now`.
    pub fn verify_url_at(
        &self,
        relative_url: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<AssetClaims> {
        let prefix = format!("{ASSET_ROUTE_PREFIX}/");
        let Some(token) = relative_url.strip_prefix(&prefix) else {
            return Err(RuntimeError::Unauthorized(
                "asset URL does not start with expected route prefix".into(),
            ));
        };
        if token.contains('/') || token.contains('\\') {
            return Err(RuntimeError::Unauthorized(
                "unexpected path segment in exact asset URL".into(),
            ));
        }
        self.verify_token_at(token, now)
    }

    /// Verifies a relative asset URL (`/api/assets/<token>`) at the current UTC time.
    pub fn verify_url(&self, relative_url: &str) -> RuntimeResult<AssetClaims> {
        self.verify_url_at(relative_url, Utc::now())
    }

    /// Verifies a signed HTML asset token at `now` and resolves a sub-resource inside its subtree.
    ///
    /// Non-HTML or download-only grants are unconditionally rejected so they can never expose
    /// sibling files.
    pub fn verify_subresource_at(
        &self,
        token: &str,
        rel_path: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<PathBuf> {
        let claims = self.verify_token_at(token, now)?;
        if !claims.allow_html_subresources || claims.download {
            return Err(RuntimeError::Forbidden(
                "non-HTML asset grants cannot access sibling files".into(),
            ));
        }
        resolve_html_subresource(&claims.canonical_path, rel_path)
    }

    /// Verifies a signed HTML asset token at `Utc::now()` and resolves a sub-resource in its subtree.
    pub fn verify_subresource(&self, token: &str, rel_path: &str) -> RuntimeResult<PathBuf> {
        self.verify_subresource_at(token, rel_path, Utc::now())
    }
}
