//! DPoP proofs: ES256 over a client-held P-256 key, thumbprinted per RFC 7638.
//!
//! The proof is a compact JWS whose header names a public key and whose body names the request it
//! was made for:
//!
//! ```text
//! header  {"typ":"dpop+jwt","alg":"ES256","jwk":{"kty":"EC","crv":"P-256","x":"..","y":".."}}
//! body    {"htm":"POST","htu":"https://host/api/health","jti":"..","iat":1767225600}
//! ```
//!
//! Verification binds the proof to the session by the key's thumbprint, to the request by `htm`,
//! `htu`, and (when present) `ath`, and to a single use by the `jti` replay cache. A proof that
//! fails any check fails the request: the caller never falls back to bearer authentication.
//!
//! The signature covers the SHA-256 digest of `header.body`, exactly as a JWS ES256 signature does,
//! so a proof minted by another implementation verifies here.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;

use chrono::{DateTime, Utc};
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature, VerifyingKey};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::RuntimeError;

use super::{base64url_decode, base64url_encode};

/// The only proof type this build accepts.
pub const DPOP_TYP: &str = "dpop+jwt";

/// The only signature algorithm this build accepts.
pub const DPOP_ALG: &str = "ES256";

/// The request header a proof arrives in, lowercase as HTTP names headers.
pub const DPOP_HEADER_NAME: &str = "dpop";

/// How far a proof's `iat` may sit from the verifier's clock, in either direction.
pub const DPOP_MAX_CLOCK_SKEW_SECONDS: i64 = 300;

/// How long a consumed `jti` is remembered.
///
/// A proof only matters while its `iat` passes [`DPOP_MAX_CLOCK_SKEW_SECONDS`], so remembering it
/// longer than twice that window is enough to reject every replay.
pub const DPOP_REPLAY_TTL_SECONDS: i64 = 900;

/// The proof's `jwk` member: a public P-256 key and nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DpopJwk {
    /// Key type; `EC`.
    pub kty: String,
    /// Curve; `P-256`.
    pub crv: String,
    /// Base64url x coordinate.
    pub x: String,
    /// Base64url y coordinate.
    pub y: String,
    /// A private scalar. Always refused: a proof carries a public key only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d: Option<String>,
}

/// Why a proof was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DpopFailureReason {
    /// No `DPoP` header was presented for a bound credential.
    MissingProof,
    /// The compact JWS, header, or body could not be read.
    MalformedProof,
    /// The proof's key is not the session's proof key.
    KeyMismatch,
    /// `htm` or `htu` does not describe this request.
    RequestMismatch,
    /// `ath` does not hash the presented access token.
    TokenMismatch,
    /// `iat` is outside the allowed window.
    TimeWindow,
    /// The ES256 signature does not verify.
    InvalidSignature,
    /// Anything else that makes the proof unusable.
    InvalidProof,
    /// This `jti` was already spent.
    Replay,
}

impl DpopFailureReason {
    /// The reason as it appears in diagnostics and in `EnvironmentAuthInvalidError`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingProof => "missing_proof",
            Self::MalformedProof => "malformed_proof",
            Self::KeyMismatch => "key_mismatch",
            Self::RequestMismatch => "request_mismatch",
            Self::TokenMismatch => "token_mismatch",
            Self::TimeWindow => "time_window",
            Self::InvalidSignature => "invalid_signature",
            Self::InvalidProof => "invalid_proof",
            Self::Replay => "replay",
        }
    }
}

impl fmt::Display for DpopFailureReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A refused proof, carrying the reason a caller reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DpopFailure {
    /// What went wrong.
    pub reason: DpopFailureReason,
    /// A human sentence, never containing a token or a key.
    pub detail: String,
}

impl DpopFailure {
    fn new(reason: DpopFailureReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for DpopFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "dpop {}: {}", self.reason.as_str(), self.detail)
    }
}

impl std::error::Error for DpopFailure {}

impl From<DpopFailure> for RuntimeError {
    fn from(failure: DpopFailure) -> Self {
        Self::Unauthorized(failure.to_string())
    }
}

/// One verification attempt.
#[derive(Debug, Clone)]
pub struct DpopProofInput<'a> {
    /// The `DPoP` header, when the request carried one.
    pub proof: Option<&'a str>,
    /// The request method, as it appears in `htm`.
    pub method: &'a str,
    /// The absolute request URL, without query or fragment.
    pub url: &'a str,
    /// The presented access token, checked against `ath` when the proof carries one.
    pub access_token: Option<&'a str>,
    /// The proof key the credential is bound to, when it is bound.
    pub expected_thumbprint: Option<&'a str>,
    /// How far `iat` may sit from `now`.
    pub max_clock_skew_seconds: Option<i64>,
}

impl<'a> DpopProofInput<'a> {
    /// Input for one request, with the default clock skew.
    pub fn new(proof: Option<&'a str>, method: &'a str, url: &'a str) -> Self {
        Self {
            proof,
            method,
            url,
            access_token: None,
            expected_thumbprint: None,
            max_clock_skew_seconds: None,
        }
    }

    /// Binds the check to a session's proof key.
    #[must_use]
    pub fn with_expected_thumbprint(mut self, thumbprint: &'a str) -> Self {
        self.expected_thumbprint = Some(thumbprint);
        self
    }

    /// Binds the check to the presented access token, so `ath` must match.
    #[must_use]
    pub fn with_access_token(mut self, access_token: &'a str) -> Self {
        self.access_token = Some(access_token);
        self
    }
}

/// A verified proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DpopVerifiedProof {
    /// RFC 7638 thumbprint of the key that signed it.
    pub thumbprint: String,
    /// The proof id, already remembered when [`DpopProofVerifier::verify`] returned it.
    pub jti: String,
    /// The proof's issue time, in Unix seconds.
    pub iat: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct DpopHeader {
    typ: String,
    alg: String,
    jwk: DpopJwk,
}

#[derive(Debug, Clone, Deserialize)]
struct DpopBody {
    htm: String,
    htu: String,
    jti: String,
    iat: i64,
    #[serde(default)]
    ath: Option<String>,
}

/// Verifies proofs and remembers the `jti` of each one it accepted.
#[derive(Default)]
pub struct DpopProofVerifier {
    /// Replay key to the Unix second after which the proof is refused by the time check anyway.
    replay: Mutex<HashMap<String, i64>>,
}

impl fmt::Debug for DpopProofVerifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DpopProofVerifier")
            .field("remembered", &self.replay.lock().len())
            .finish()
    }
}

impl DpopProofVerifier {
    /// A verifier with an empty replay cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many proofs the cache currently remembers, for diagnostics and tests.
    pub fn remembered(&self) -> usize {
        self.replay.lock().len()
    }

    /// Checks `input` and records its `jti`, so the same proof cannot be used twice.
    pub fn verify(
        &self,
        input: &DpopProofInput<'_>,
        now: DateTime<Utc>,
    ) -> Result<DpopVerifiedProof, DpopFailure> {
        let verified = self.check(input, now)?;
        self.remember(&verified, now)?;
        Ok(verified)
    }

    /// Checks `input` without recording it, for a caller that inspects a proof first.
    pub fn check(
        &self,
        input: &DpopProofInput<'_>,
        now: DateTime<Utc>,
    ) -> Result<DpopVerifiedProof, DpopFailure> {
        let Some(raw) = input.proof.map(str::trim).filter(|raw| !raw.is_empty()) else {
            return Err(DpopFailure::new(
                DpopFailureReason::MissingProof,
                "the request carried no DPoP proof",
            ));
        };
        let parts = raw.split('.').collect::<Vec<_>>();
        if parts.len() != 3 || parts.iter().any(|part| part.is_empty()) {
            return Err(DpopFailure::new(
                DpopFailureReason::MalformedProof,
                "the DPoP proof is not a three-part compact JWT",
            ));
        }
        let (header_b64, body_b64, signature_b64) = (parts[0], parts[1], parts[2]);

        let header = decode_json::<DpopHeader>(header_b64).ok_or_else(|| {
            DpopFailure::new(
                DpopFailureReason::MalformedProof,
                "the DPoP header is not the expected JSON",
            )
        })?;
        let body = decode_json::<DpopBody>(body_b64).ok_or_else(|| {
            DpopFailure::new(
                DpopFailureReason::MalformedProof,
                "the DPoP body is not the expected JSON",
            )
        })?;

        if header.typ != DPOP_TYP {
            return Err(DpopFailure::new(
                DpopFailureReason::InvalidProof,
                format!("the proof type must be `{DPOP_TYP}`"),
            ));
        }
        if header.alg != DPOP_ALG {
            return Err(DpopFailure::new(
                DpopFailureReason::InvalidProof,
                format!("the proof algorithm must be `{DPOP_ALG}`"),
            ));
        }
        if header.jwk.d.is_some() {
            return Err(DpopFailure::new(
                DpopFailureReason::InvalidProof,
                "the proof header must carry a public key only",
            ));
        }
        if header.jwk.kty != "EC" || header.jwk.crv != "P-256" {
            return Err(DpopFailure::new(
                DpopFailureReason::InvalidProof,
                "the proof key must be a P-256 EC public key",
            ));
        }

        let thumbprint = compute_jwk_thumbprint(&header.jwk)
            .map_err(|detail| DpopFailure::new(DpopFailureReason::MalformedProof, detail))?;
        if let Some(expected) = input.expected_thumbprint
            && expected != thumbprint
        {
            return Err(DpopFailure::new(
                DpopFailureReason::KeyMismatch,
                "the proof key is not the credential's proof key",
            ));
        }
        if !body.htm.eq_ignore_ascii_case(input.method) {
            return Err(DpopFailure::new(
                DpopFailureReason::RequestMismatch,
                "the proof names a different request method",
            ));
        }
        let normalized = normalize_htu(input.url).ok_or_else(|| {
            DpopFailure::new(
                DpopFailureReason::RequestMismatch,
                "the request URL cannot be normalized",
            )
        })?;
        if body.htu != normalized {
            return Err(DpopFailure::new(
                DpopFailureReason::RequestMismatch,
                "the proof names a different request URL",
            ));
        }
        if let Some(token) = input.access_token {
            let expected = compute_access_token_hash(token);
            if body.ath.as_deref() != Some(expected.as_str()) {
                return Err(DpopFailure::new(
                    DpopFailureReason::TokenMismatch,
                    "the proof's token hash does not match the presented token",
                ));
            }
        }
        if body.jti.trim().is_empty() {
            return Err(DpopFailure::new(
                DpopFailureReason::MalformedProof,
                "the proof carries an empty jti",
            ));
        }

        verify_signature(
            &header.jwk,
            signature_b64,
            &format!("{header_b64}.{body_b64}"),
        )?;

        let skew = input
            .max_clock_skew_seconds
            .unwrap_or(DPOP_MAX_CLOCK_SKEW_SECONDS);
        if (now.timestamp() - body.iat).abs() > skew {
            return Err(DpopFailure::new(
                DpopFailureReason::TimeWindow,
                "the proof was issued outside the allowed time window",
            ));
        }

        Ok(DpopVerifiedProof {
            thumbprint,
            jti: body.jti,
            iat: body.iat,
        })
    }

    /// Records a verified proof, failing with [`DpopFailureReason::Replay`] when it was seen before.
    pub fn remember(
        &self,
        proof: &DpopVerifiedProof,
        now: DateTime<Utc>,
    ) -> Result<(), DpopFailure> {
        let key = replay_key(&proof.thumbprint, &proof.jti);
        let prune_before = now.timestamp();
        let expires_at = now.timestamp() + DPOP_REPLAY_TTL_SECONDS;
        let mut replay = self.replay.lock();
        replay.retain(|_, expiry| *expiry > prune_before);
        match replay.entry(key) {
            Entry::Occupied(_) => Err(DpopFailure::new(
                DpopFailureReason::Replay,
                "this DPoP proof was already used",
            )),
            Entry::Vacant(slot) => {
                slot.insert(expires_at);
                Ok(())
            }
        }
    }
}

/// The RFC 7638 thumbprint of a public P-256 key.
///
/// The canonical form is the key's required members in lexicographic order, exactly as
/// `{"crv":"P-256","kty":"EC","x":"..","y":".."}`, hashed with SHA-256 and written base64url.
pub fn compute_jwk_thumbprint(jwk: &DpopJwk) -> Result<String, String> {
    if jwk.kty != "EC" || jwk.crv != "P-256" {
        return Err("the key is not a P-256 EC public key".to_owned());
    }
    let coordinates = |value: &str| -> Result<String, String> {
        let bytes = base64url_decode(value)
            .map_err(|_| "a key coordinate is not URL-safe base64".to_owned())?;
        if bytes.len() != 32 {
            return Err("a P-256 coordinate must be 32 bytes".to_owned());
        }
        Ok(base64url_encode(bytes))
    };
    let x = coordinates(&jwk.x)?;
    let y = coordinates(&jwk.y)?;
    let mut members = std::collections::BTreeMap::new();
    members.insert("crv", "P-256".to_owned());
    members.insert("kty", "EC".to_owned());
    members.insert("x", x);
    members.insert("y", y);
    let canonical = serde_json::to_string(&members)
        .map_err(|error| format!("could not canonicalize the key: {error}"))?;
    let digest = Sha256::digest(canonical.as_bytes());
    Ok(base64url_encode(digest))
}

/// The `ath` value of a proof for `access_token`: base64url SHA-256 of the token.
pub fn compute_access_token_hash(access_token: &str) -> String {
    base64url_encode(Sha256::digest(access_token.as_bytes()))
}

/// Normalizes a request URL for `htu`: the scheme, host, port, and path, without query or fragment.
pub fn normalize_htu(url: &str) -> Option<String> {
    let mut parsed = url::Url::parse(url).ok()?;
    parsed.set_query(None);
    parsed.set_fragment(None);
    Some(parsed.to_string())
}

fn replay_key(thumbprint: &str, jti: &str) -> String {
    let mut message = String::with_capacity(thumbprint.len() + jti.len() + 1);
    message.push_str(thumbprint);
    message.push(':');
    message.push_str(jti);
    base64url_encode(Sha256::digest(message.as_bytes()))
}

fn decode_json<T: serde::de::DeserializeOwned>(encoded: &str) -> Option<T> {
    let bytes = base64url_decode(encoded).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn verify_signature(
    jwk: &DpopJwk,
    signature_b64: &str,
    signing_input: &str,
) -> Result<(), DpopFailure> {
    let x = base64url_decode(&jwk.x).map_err(|_| {
        DpopFailure::new(DpopFailureReason::MalformedProof, "the key x is not base64")
    })?;
    let y = base64url_decode(&jwk.y).map_err(|_| {
        DpopFailure::new(DpopFailureReason::MalformedProof, "the key y is not base64")
    })?;
    if x.len() != 32 || y.len() != 32 {
        return Err(DpopFailure::new(
            DpopFailureReason::MalformedProof,
            "the proof key coordinates are not 32 bytes",
        ));
    }
    let mut sec1 = Vec::with_capacity(65);
    sec1.push(0x04);
    sec1.extend_from_slice(&x);
    sec1.extend_from_slice(&y);
    let verifying_key = VerifyingKey::from_sec1_bytes(&sec1).map_err(|_| {
        DpopFailure::new(
            DpopFailureReason::InvalidProof,
            "the proof key is not a point on P-256",
        )
    })?;

    let signature_bytes = base64url_decode(signature_b64).map_err(|_| {
        DpopFailure::new(
            DpopFailureReason::MalformedProof,
            "the proof signature is not base64url",
        )
    })?;
    let signature = Signature::from_slice(&signature_bytes).map_err(|_| {
        DpopFailure::new(
            DpopFailureReason::InvalidSignature,
            "the proof signature is not a 64-byte ES256 signature",
        )
    })?;
    verifying_key
        .verify(signing_input.as_bytes(), &signature)
        .map_err(|_| {
            DpopFailure::new(
                DpopFailureReason::InvalidSignature,
                "the proof signature does not verify",
            )
        })
}
