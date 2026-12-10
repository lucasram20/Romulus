//! Desktop updater strictly bound to `https://github.com/lucasram20/Romulus` releases,
//! with SemVer 2.0.0 channel filtering, SHA-256 artifact verification, and Tauri event emission.

use std::cmp::Ordering;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use dashmap::DashMap;
use parking_lot::Mutex;
use reqwest::header::ACCEPT;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::AsyncWriteExt;
use url::Url;
use uuid::Uuid;

use crate::ROMULUS_GITHUB_REPO;
use crate::error::{DesktopError, DesktopResult};
use crate::events;
use crate::server::EmbeddedServerManager;
use crate::state::DesktopState;

/// Canonical GitHub Releases API endpoint for Romulus (never upstream repositories).
pub const ROMULUS_RELEASES_API_URL: &str =
    "https://api.github.com/repos/lucasram20/Romulus/releases";

/// Persisted updater preferences file under `<state_dir>/desktop-updater.json`.
pub const UPDATER_PREFERENCES_FILE: &str = "desktop-updater.json";

/// Install attempt record written prior to launching a staged update.
pub const UPDATE_INSTALL_RECORD_FILE: &str = "desktop-update-install.json";

const UPDATER_HTTP_TIMEOUT_SECS: u64 = 30;
const UPDATER_DOWNLOAD_TIMEOUT_SECS: u64 = 300;
const UPDATER_STARTUP_DELAY_SECS: u64 = 10;
const UPDATER_RETRY_DELAY_SECS: u64 = 120;
const UPDATER_POLL_INTERVAL_SECS: u64 = 3600;
const UPDATER_RELEASES_PER_PAGE: &str = "20";
const UPDATER_USER_AGENT: &str = concat!("Romulus/", env!("CARGO_PKG_VERSION"));
const MAX_RELEASE_NOTE_ITEMS: usize = 24;
const MAX_RELEASE_NOTES_INCLUDED: usize = 5;

/// Linux desktop installation package format used to select the fitting release asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxPackageKind {
    AppImage,
    Deb,
}

/// Detects whether the current Linux process is running from an AppImage or a `.deb` installation.
#[must_use]
pub fn detect_linux_package_kind() -> LinuxPackageKind {
    if std::env::var_os("APPIMAGE").is_some_and(|value| !value.is_empty()) {
        LinuxPackageKind::AppImage
    } else {
        LinuxPackageKind::Deb
    }
}

// -----------------------------------------------------------------------------
// Wire contract types matching `packages/contracts/src/ipc.ts`
// -----------------------------------------------------------------------------

/// Updater status matching `DesktopUpdateStatusSchema`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopUpdateStatus {
    Disabled,
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Downloaded,
    Error,
}

/// Update channel matching `DesktopUpdateChannelSchema` (`"latest"` | `"nightly"`).
///
/// Accepts `"stable"` as a deserialization alias for `"latest"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DesktopUpdateChannel {
    /// Stable release channel (wire value `"latest"`, alias `"stable"`).
    #[serde(rename = "latest", alias = "stable")]
    Latest,
    /// Nightly prerelease channel (wire value `"nightly"`).
    #[serde(rename = "nightly")]
    Nightly,
}

impl DesktopUpdateChannel {
    /// Alias for the stable (`latest`) update channel.
    pub const STABLE: Self = Self::Latest;

    /// Derives the default channel for a given build version string.
    #[must_use]
    pub fn default_for_version(version: &str) -> Self {
        if version.to_ascii_lowercase().contains("-nightly") {
            Self::Nightly
        } else {
            Self::Latest
        }
    }

    /// True when this channel selects stable releases only.
    #[must_use]
    pub const fn is_stable(self) -> bool {
        matches!(self, Self::Latest)
    }

    /// True when this channel selects nightly prereleases as well as newer stable releases.
    #[must_use]
    pub const fn is_nightly(self) -> bool {
        matches!(self, Self::Nightly)
    }
}

/// Host/application CPU architecture matching `DesktopRuntimeArchSchema`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopRuntimeArch {
    Arm64,
    X64,
    Other,
}

impl DesktopRuntimeArch {
    /// Detects the compiled binary's architecture.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_arch = "aarch64") {
            Self::Arm64
        } else if cfg!(target_arch = "x86_64") {
            Self::X64
        } else {
            Self::Other
        }
    }
}

/// Operation that produced an updater error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopUpdateErrorContext {
    Check,
    Download,
    Install,
}

/// Track mismatch detail when saved channel differs from build channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopUpdateTrackMismatch {
    pub build_channel: DesktopUpdateChannel,
}

/// Normalized release notes block matching `DesktopUpdateReleaseNoteSchema`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopUpdateReleaseNote {
    pub version: String,
    pub items: Vec<String>,
    pub total_items: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
}

/// Full updater state matching `DesktopUpdateStateSchema` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopUpdateState {
    pub enabled: bool,
    pub status: DesktopUpdateStatus,
    pub channel: DesktopUpdateChannel,
    pub current_version: String,
    pub host_arch: DesktopRuntimeArch,
    pub app_arch: DesktopRuntimeArch,
    pub running_under_arm64_translation: bool,
    pub available_version: Option<String>,
    pub downloaded_version: Option<String>,
    pub release_notes: Vec<DesktopUpdateReleaseNote>,
    pub omitted_release_count: usize,
    pub download_percent: Option<f64>,
    pub checked_at: Option<String>,
    pub message: Option<String>,
    pub error_context: Option<DesktopUpdateErrorContext>,
    pub can_retry: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_applied_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_blocked_by_policy: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_mismatch: Option<DesktopUpdateTrackMismatch>,
}

/// Result returned by `desktop_check_for_update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopUpdateCheckResult {
    pub checked: bool,
    pub state: DesktopUpdateState,
}

/// Result returned by `desktop_download_update` and `desktop_install_update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopUpdateActionResult {
    pub accepted: bool,
    pub completed: bool,
    pub state: DesktopUpdateState,
}

/// Persisted preferences stored atomically in `<state_dir>/desktop-updater.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedUpdaterPreferences {
    pub channel: DesktopUpdateChannel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesktopUpdateInstallRecord {
    from_version: String,
    target_version: String,
}

// -----------------------------------------------------------------------------
// SemVer 2.0.0 parsing & comparison
// -----------------------------------------------------------------------------

/// Individual dot-separated prerelease identifier per SemVer 2.0.0 Section 9.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrereleaseIdent {
    /// All-ASCII-digit identifier compared numerically.
    Numeric(u64),
    /// Alphanumeric identifier compared lexicographically in ASCII order.
    AlphaNumeric(String),
}

impl Ord for PrereleaseIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(a), Self::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PrereleaseIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Parsed SemVer 2.0.0 version (ignoring `+build` metadata for precedence).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Vec<PrereleaseIdent>,
}

impl SemVer {
    /// Parses a SemVer string such as `"0.2.0"`, `"v0.2.0-nightly.0"`, or `"1.0.0-rc.1+build.5"`.
    pub fn parse(raw: &str) -> DesktopResult<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let without_build = without_v
            .split_once('+')
            .map_or(without_v, |(before, _)| before);

        let (core, pre_part) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };

        let mut core_parts = core.split('.');
        let major_str = core_parts
            .next()
            .ok_or_else(|| DesktopError::InvalidInput(format!("invalid semver `{raw}`")))?;
        let minor_str = core_parts
            .next()
            .ok_or_else(|| DesktopError::InvalidInput(format!("invalid semver `{raw}`")))?;
        let patch_str = core_parts
            .next()
            .ok_or_else(|| DesktopError::InvalidInput(format!("invalid semver `{raw}`")))?;
        if core_parts.next().is_some() {
            return Err(DesktopError::InvalidInput(format!(
                "invalid semver `{raw}`: too many numeric segments"
            )));
        }

        let major = parse_semver_u64(major_str, raw)?;
        let minor = parse_semver_u64(minor_str, raw)?;
        let patch = parse_semver_u64(patch_str, raw)?;

        let mut prerelease = Vec::new();
        if let Some(pre) = pre_part {
            if pre.is_empty() {
                return Err(DesktopError::InvalidInput(format!(
                    "invalid semver `{raw}`: empty prerelease section"
                )));
            }
            for ident in pre.split('.') {
                if ident.is_empty()
                    || !ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Err(DesktopError::InvalidInput(format!(
                        "invalid semver `{raw}`: invalid prerelease identifier `{ident}`"
                    )));
                }
                if ident.bytes().all(|b| b.is_ascii_digit()) {
                    let num = parse_semver_u64(ident, raw)?;
                    prerelease.push(PrereleaseIdent::Numeric(num));
                } else {
                    prerelease.push(PrereleaseIdent::AlphaNumeric(ident.to_owned()));
                }
            }
        }

        Ok(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }

    /// True when this version carries a prerelease suffix (for example `-nightly.0`).
    #[must_use]
    pub fn is_prerelease(&self) -> bool {
        !self.prerelease.is_empty()
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(
                || match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                    (true, true) => Ordering::Equal,
                    // Per SemVer 2.0.0: a normal release has higher precedence than a prerelease.
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => self.prerelease.cmp(&other.prerelease),
                },
            )
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver_u64(segment: &str, full: &str) -> DesktopResult<u64> {
    if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
        return Err(DesktopError::InvalidInput(format!(
            "invalid semver `{full}`: non-numeric segment `{segment}`"
        )));
    }
    segment
        .parse::<u64>()
        .map_err(|_| DesktopError::InvalidInput(format!("invalid semver `{full}`: overflow")))
}

/// Compares two SemVer 2.0.0 version strings (accepting optional leading `v`).
pub fn compare_versions(left: &str, right: &str) -> DesktopResult<Ordering> {
    let a = SemVer::parse(left)?;
    let b = SemVer::parse(right)?;
    Ok(a.cmp(&b))
}

// -----------------------------------------------------------------------------
// Strict `lucasram20/Romulus` URL validation & SHA-256 verification
// -----------------------------------------------------------------------------

/// Enforces that a GitHub Releases API or release download URL targets ONLY `lucasram20/Romulus`
/// over HTTPS (rejecting plain HTTP, embedded credentials, path traversal, and any other repo).
pub fn validate_romulus_release_url(raw_url: &str) -> DesktopResult<Url> {
    validate_romulus_url_inner(raw_url, false)
}

/// Enforces that a release asset download URL targets ONLY `lucasram20/Romulus` or GitHub's
/// signed release-asset CDN hosts over HTTPS.
pub fn validate_romulus_download_url(raw_url: &str) -> DesktopResult<Url> {
    validate_romulus_url_inner(raw_url, true)
}

fn validate_romulus_url_inner(raw_url: &str, allow_github_cdn: bool) -> DesktopResult<Url> {
    let trimmed = raw_url.trim();
    if trimmed.contains("..") || trimmed.to_ascii_lowercase().contains("%2e%2e") {
        return Err(DesktopError::Forbidden(
            "updater URL path traversal is not permitted".to_owned(),
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|error| DesktopError::Forbidden(format!("invalid updater URL: {error}")))?;

    if parsed.scheme() != "https" {
        return Err(DesktopError::Forbidden(
            "Romulus updater requires HTTPS URLs exclusively".to_owned(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(DesktopError::Forbidden(
            "updater URLs cannot carry embedded credentials".to_owned(),
        ));
    }
    if parsed
        .path_segments()
        .is_some_and(|mut segments| segments.any(|seg| seg == ".."))
    {
        return Err(DesktopError::Forbidden(
            "updater URL path traversal is not permitted".to_owned(),
        ));
    }

    let host = parsed
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| DesktopError::Forbidden("updater URL is missing a host".to_owned()))?;
    let path_lower = parsed.path().to_ascii_lowercase();
    let repo_lower = ROMULUS_GITHUB_REPO.to_ascii_lowercase();

    match host.as_str() {
        "api.github.com" => {
            let expected_prefix = format!("/repos/{repo_lower}/");
            let exact_releases = format!("/repos/{repo_lower}/releases");
            if path_lower == exact_releases || path_lower.starts_with(&expected_prefix) {
                Ok(parsed)
            } else {
                Err(DesktopError::Forbidden(format!(
                    "updater API endpoint must target `{ROMULUS_GITHUB_REPO}` exclusively"
                )))
            }
        }
        "github.com" => {
            let expected_prefix = format!("/{repo_lower}/releases/");
            if path_lower.starts_with(&expected_prefix) {
                Ok(parsed)
            } else {
                Err(DesktopError::Forbidden(format!(
                    "updater download URL must target `{ROMULUS_GITHUB_REPO}` releases exclusively"
                )))
            }
        }
        "objects.githubusercontent.com"
        | "release-assets.githubusercontent.com"
        | "github-releases.githubusercontent.com"
            if allow_github_cdn =>
        {
            Ok(parsed)
        }
        _ => Err(DesktopError::Forbidden(format!(
            "host `{host}` is not an authorized Romulus release origin"
        ))),
    }
}

/// Computes the lowercase hexadecimal SHA-256 digest of `bytes`.
#[must_use]
pub fn compute_sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    encode_hex_lower(&hasher.finalize())
}

/// Normalizes and validates a 64-character hexadecimal SHA-256 digest (accepting an optional
/// `sha256:` prefix).
pub fn normalize_sha256_hex(raw: &str) -> DesktopResult<String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed)
        .trim();

    if stripped.len() != 64 || !stripped.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DesktopError::InvalidInput(
            "expected a 64-character hexadecimal SHA-256 digest".to_owned(),
        ));
    }
    Ok(stripped.to_ascii_lowercase())
}

/// Verifies that `bytes` match `expected_hex` using constant-time comparison.
pub fn verify_sha256_digest(bytes: &[u8], expected_hex: &str) -> DesktopResult<String> {
    let expected = normalize_sha256_hex(expected_hex)?;
    let actual = compute_sha256_hex(bytes);
    if !constant_time_eq(actual.as_bytes(), expected.as_bytes()) {
        return Err(DesktopError::Forbidden(format!(
            "update artifact SHA-256 mismatch (expected {expected}, got {actual})"
        )));
    }
    Ok(actual)
}

/// Streams a file from disk and verifies its SHA-256 digest against `expected_hex`.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> DesktopResult<String> {
    let expected = normalize_sha256_hex(expected_hex)?;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            break;
        }
        hasher.update(&buf[..count]);
    }
    let actual = encode_hex_lower(&hasher.finalize());
    if !constant_time_eq(actual.as_bytes(), expected.as_bytes()) {
        return Err(DesktopError::Forbidden(format!(
            "staged update artifact SHA-256 mismatch (expected {expected}, got {actual})"
        )));
    }
    Ok(actual)
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

// -----------------------------------------------------------------------------
// GitHub Releases API parsing & release selection
// -----------------------------------------------------------------------------

/// GitHub Release asset descriptor returned by `/repos/lucasram20/Romulus/releases`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub content_type: Option<String>,
    /// GitHub Releases SHA-256 digest field (for example `"sha256:<64 hex>"`), when present.
    #[serde(default)]
    pub digest: Option<String>,
}

/// GitHub Release object returned by `/repos/lucasram20/Romulus/releases`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub assets: Vec<GitHubReleaseAsset>,
}

/// Candidate release selected for an update check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedRelease {
    pub version: String,
    pub release_note: DesktopUpdateReleaseNote,
    pub release_notes: Vec<DesktopUpdateReleaseNote>,
    pub omitted_release_count: usize,
    pub asset_name: Option<String>,
    pub download_url: Option<String>,
    pub expected_sha256: Option<String>,
    pub checksums_url: Option<String>,
}

/// Selects the newest eligible release from `releases` for `channel`, comparing SemVer against
/// `current_version` and optional `minimum_version`.
pub fn select_candidate_release(
    releases: &[GitHubRelease],
    current_version: &str,
    channel: DesktopUpdateChannel,
    minimum_version: Option<&str>,
    target_os: &str,
    target_arch: DesktopRuntimeArch,
) -> DesktopResult<Option<SelectedRelease>> {
    select_candidate_release_for_package(
        releases,
        current_version,
        channel,
        minimum_version,
        target_os,
        target_arch,
        LinuxPackageKind::Deb,
    )
}

/// Selects the newest eligible release from `releases` for `channel`, preferring the fitting
/// desktop installer asset for `(target_os, target_arch, linux_kind)`.
pub fn select_candidate_release_for_package(
    releases: &[GitHubRelease],
    current_version: &str,
    channel: DesktopUpdateChannel,
    minimum_version: Option<&str>,
    target_os: &str,
    target_arch: DesktopRuntimeArch,
    linux_kind: LinuxPackageKind,
) -> DesktopResult<Option<SelectedRelease>> {
    let current = SemVer::parse(current_version)?;
    let minimum = match minimum_version
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => Some(SemVer::parse(raw)?),
        None => None,
    };
    let build_channel = DesktopUpdateChannel::default_for_version(current_version);
    let allow_track_switch_floor = minimum.is_some() && channel != build_channel;

    let mut eligible: Vec<(SemVer, &GitHubRelease, Option<&GitHubReleaseAsset>)> = Vec::new();

    for release in releases {
        if release.draft {
            continue;
        }
        let Ok(candidate_ver) = SemVer::parse(&release.tag_name) else {
            continue;
        };

        let is_prerelease = release.prerelease || candidate_ver.is_prerelease();
        if channel.is_stable() && is_prerelease {
            continue;
        }
        if let Some(ref min_ver) = minimum {
            if candidate_ver < *min_ver {
                continue;
            }
            if !allow_track_switch_floor && candidate_ver <= current {
                continue;
            }
        } else if candidate_ver <= current {
            continue;
        }

        let matched_asset = select_platform_asset_with_linux_kind(
            &release.assets,
            target_os,
            target_arch,
            linux_kind,
        );
        eligible.push((candidate_ver, release, matched_asset));
    }

    if eligible.is_empty() {
        return Ok(None);
    }

    // Sort newest SemVer first.
    eligible.sort_by(|left, right| right.0.cmp(&left.0));

    // Prefer the newest release that actually published a fitting installer for this platform/arch
    // (protecting against partially-uploaded releases while still allowing asset-less test fixtures).
    let chosen_index = eligible
        .iter()
        .position(|(_, _, asset)| asset.is_some())
        .or_else(|| {
            eligible
                .iter()
                .position(|(_, release, _)| release.assets.is_empty())
        })
        .unwrap_or(0);

    let (_, chosen, asset) = eligible[chosen_index];
    let normalized_version = normalize_release_version(&chosen.tag_name);
    let checksums_asset = find_checksums_asset(&chosen.assets, asset.map(|a| a.name.as_str()));

    let download_url = asset
        .map(|a| a.browser_download_url.as_str())
        .filter(|url| validate_romulus_download_url(url).is_ok())
        .map(str::to_owned);
    let checksums_url = checksums_asset
        .map(|a| a.browser_download_url.as_str())
        .filter(|url| validate_romulus_download_url(url).is_ok())
        .map(str::to_owned);
    let expected_sha256 = asset
        .and_then(|a| a.digest.as_deref())
        .and_then(|d| normalize_sha256_hex(d).ok());

    let release_note = parse_release_note(
        &normalized_version,
        chosen.body.as_deref(),
        chosen.published_at.as_deref(),
    );

    let relevant = &eligible[chosen_index..];
    let mut release_notes = Vec::with_capacity(relevant.len().min(MAX_RELEASE_NOTES_INCLUDED));
    for (_, release, _) in relevant.iter().take(MAX_RELEASE_NOTES_INCLUDED) {
        let ver = normalize_release_version(&release.tag_name);
        release_notes.push(parse_release_note(
            &ver,
            release.body.as_deref(),
            release.published_at.as_deref(),
        ));
    }
    let omitted_release_count = relevant.len().saturating_sub(release_notes.len());

    Ok(Some(SelectedRelease {
        version: normalized_version,
        release_note,
        release_notes,
        omitted_release_count,
        asset_name: asset.map(|a| a.name.clone()),
        download_url,
        expected_sha256,
        checksums_url,
    }))
}

fn normalize_release_version(tag_name: &str) -> String {
    let trimmed = tag_name.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
        .to_owned()
}

/// Parses a `SHA256SUMS` / `checksums.txt` document for the digest matching `asset_name`.
#[must_use]
pub fn parse_sha256sums_for_asset(checksums_text: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim();
    if target.is_empty() {
        return None;
    }

    for line in checksums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash_part) = parts.next() else {
            continue;
        };
        let Ok(normalized_hash) = normalize_sha256_hex(hash_part) else {
            continue;
        };

        let Some(file_part) = parts.next() else {
            // Single-asset `<file>.sha256` files may contain only the 64-char digest.
            return Some(normalized_hash);
        };
        let cleaned_name = file_part
            .trim_start_matches('*')
            .trim_start_matches("./")
            .rsplit('/')
            .next()
            .unwrap_or(file_part);
        if cleaned_name == target {
            return Some(normalized_hash);
        }
    }

    None
}

/// Selects the fitting desktop release asset for `(target_os, target_arch, linux_kind)`.
#[must_use]
pub fn select_platform_asset_with_linux_kind<'a>(
    assets: &'a [GitHubReleaseAsset],
    target_os: &str,
    target_arch: DesktopRuntimeArch,
    linux_kind: LinuxPackageKind,
) -> Option<&'a GitHubReleaseAsset> {
    let extensions: &[&str] = match target_os {
        "windows" => &[".exe", ".msi"],
        // Prefer `.zip` (ditto-packaged `Romulus.app`) or `.app.tar.gz` for 1-click in-place
        // replacement + auto-relaunch on macOS, falling back to `.dmg`.
        "macos" => &[".zip", ".app.tar.gz", ".dmg"],
        "linux" => match linux_kind {
            LinuxPackageKind::AppImage => &[".appimage", ".deb"],
            LinuxPackageKind::Deb => &[".deb", ".appimage"],
        },
        _ => return None,
    };

    for &ext in extensions {
        let tier_candidates: Vec<&GitHubReleaseAsset> = assets
            .iter()
            .filter(|asset| is_candidate_desktop_asset(&asset.name, target_os, ext))
            .collect();
        if tier_candidates.is_empty() {
            continue;
        }
        if let Some(matched) = pick_best_arch_asset(&tier_candidates, target_arch) {
            return Some(matched);
        }
    }

    None
}

fn is_candidate_desktop_asset(name: &str, target_os: &str, required_ext: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".sig")
        || lower.ends_with(".sha256")
        || lower.ends_with(".txt")
        || lower.ends_with(".blockmap")
        || lower.ends_with(".apk")
        || lower.ends_with(".ipa")
    {
        return false;
    }
    if !lower.ends_with(required_ext) {
        return false;
    }
    // Exclude standalone CLI archives (`rom-<ver>-<platform>-<arch>.{zip,tar.gz}`).
    if lower.starts_with("rom-") || lower.starts_with("rom_") {
        return false;
    }
    if lower.contains("android") || lower.contains("-ios") {
        return false;
    }
    if target_os == "macos"
        && required_ext == ".zip"
        && (lower.contains("win32") || lower.contains("windows") || lower.contains("linux"))
    {
        return false;
    }
    true
}

fn pick_best_arch_asset<'a>(
    candidates: &[&'a GitHubReleaseAsset],
    target_arch: DesktopRuntimeArch,
) -> Option<&'a GitHubReleaseAsset> {
    const ARM64_TOKENS: &[&str] = &["arm64", "aarch64"];
    const X64_TOKENS: &[&str] = &["x64", "x86_64", "amd64"];

    let (preferred_tokens, opposite_tokens): (&[&str], &[&str]) = match target_arch {
        DesktopRuntimeArch::Arm64 => (ARM64_TOKENS, X64_TOKENS),
        DesktopRuntimeArch::X64 => (X64_TOKENS, ARM64_TOKENS),
        DesktopRuntimeArch::Other => (&[], &[]),
    };

    if !preferred_tokens.is_empty()
        && let Some(exact) = candidates.iter().copied().find(|asset| {
            let lower = asset.name.to_ascii_lowercase();
            preferred_tokens.iter().any(|token| lower.contains(token))
        })
    {
        return Some(exact);
    }

    // Fall back only to universal or arch-agnostic assets (never install an explicit opposite-arch binary).
    candidates.iter().copied().find(|asset| {
        let lower = asset.name.to_ascii_lowercase();
        lower.contains("universal") || !opposite_tokens.iter().any(|token| lower.contains(token))
    })
}

fn find_checksums_asset<'a>(
    assets: &'a [GitHubReleaseAsset],
    selected_asset_name: Option<&str>,
) -> Option<&'a GitHubReleaseAsset> {
    if let Some(asset_name) = selected_asset_name {
        let companion = format!("{asset_name}.sha256").to_ascii_lowercase();
        if let Some(found) = assets
            .iter()
            .find(|asset| asset.name.to_ascii_lowercase() == companion)
        {
            return Some(found);
        }
    }

    assets.iter().find(|asset| {
        let lower = asset.name.to_ascii_lowercase();
        lower == "sha256sums"
            || lower == "sha256sums.txt"
            || lower == "checksums.txt"
            || lower.ends_with("sha256sums.txt")
    })
}

fn parse_release_note(
    version: &str,
    body: Option<&str>,
    published_at: Option<&str>,
) -> DesktopUpdateReleaseNote {
    let mut all_items = Vec::new();
    let mut intro: Option<String> = None;

    if let Some(raw_body) = body {
        for line in raw_body.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(bullet) = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
            {
                let item = bullet.trim();
                if !item.is_empty() {
                    all_items.push(item.to_owned());
                }
            } else if intro.is_none() && all_items.is_empty() {
                intro = Some(trimmed.to_owned());
            }
        }
    }

    let total_items = all_items.len();
    all_items.truncate(MAX_RELEASE_NOTE_ITEMS);

    DesktopUpdateReleaseNote {
        version: version.to_owned(),
        items: all_items,
        total_items,
        released_at: published_at.map(str::to_owned),
        intro,
        stats: None,
        footer: None,
    }
}

// -----------------------------------------------------------------------------
// Stateful updater manager
// -----------------------------------------------------------------------------

struct UpdaterInner {
    prefs: PersistedUpdaterPreferences,
    state: DesktopUpdateState,
    selected: Option<SelectedRelease>,
    install_in_flight: bool,
}

/// Manages desktop update channel preferences, release checks, verified downloads, and staging.
pub struct UpdaterManager {
    state_dir: PathBuf,
    prefs_path: PathBuf,
    api_url: String,
    inner: Mutex<UpdaterInner>,
    check_lock: tokio::sync::Mutex<()>,
    http_client: reqwest::Client,
}

impl UpdaterManager {
    /// Creates an updater manager rooted at `state_dir` for `current_version`, strictly bound to
    /// [`ROMULUS_RELEASES_API_URL`].
    #[must_use]
    pub fn new(
        state_dir: impl Into<PathBuf>,
        current_version: impl Into<String>,
        enabled: bool,
    ) -> Self {
        let state_dir = state_dir.into();
        let current_version = current_version.into();
        let prefs_path = state_dir.join(UPDATER_PREFERENCES_FILE);
        let default_channel = DesktopUpdateChannel::default_for_version(&current_version);
        let mut prefs = load_preferences(&prefs_path, default_channel);
        let not_applied_version = load_not_applied_version(&state_dir, &current_version);

        let arch = DesktopRuntimeArch::current();
        let mut status = if enabled {
            DesktopUpdateStatus::Idle
        } else {
            DesktopUpdateStatus::Disabled
        };
        let mut downloaded_version = None;
        let mut available_version = None;
        let mut download_percent = None;

        // Clean up any staged update artifact that has already been applied (or is no longer newer).
        if let Some(ref staged_ver) = prefs.staged_version
            && compare_versions(staged_ver, &current_version)
                .is_ok_and(|ord| ord != Ordering::Greater)
        {
            if let Some(ref staged_path) = prefs.staged_path {
                let _ = std::fs::remove_file(staged_path);
            }
            prefs.staged_version = None;
            prefs.staged_path = None;
            prefs.staged_sha256 = None;
            let _ = persist_preferences_atomic(&prefs_path, &prefs);
        }

        if enabled
            && let Some(ref staged_ver) = prefs.staged_version
            && let Some(ref staged_path) = prefs.staged_path
            && staged_path.is_file()
            && compare_versions(staged_ver, &current_version)
                .is_ok_and(|ord| ord == Ordering::Greater)
        {
            status = DesktopUpdateStatus::Downloaded;
            downloaded_version = Some(staged_ver.clone());
            available_version = Some(staged_ver.clone());
            download_percent = Some(100.0);
        }

        let state = DesktopUpdateState {
            enabled,
            status,
            channel: prefs.channel,
            current_version,
            host_arch: arch,
            app_arch: arch,
            running_under_arm64_translation: false,
            available_version,
            downloaded_version,
            release_notes: Vec::new(),
            omitted_release_count: 0,
            download_percent,
            checked_at: prefs.last_checked_at.clone(),
            message: None,
            error_context: None,
            can_retry: status == DesktopUpdateStatus::Downloaded,
            not_applied_version,
            channel_blocked_by_policy: None,
            track_mismatch: None,
        };

        let http_client = build_updater_http_client().unwrap_or_else(|_| reqwest::Client::new());

        Self {
            state_dir,
            prefs_path,
            api_url: ROMULUS_RELEASES_API_URL.to_owned(),
            inner: Mutex::new(UpdaterInner {
                prefs,
                state,
                selected: None,
                install_in_flight: false,
            }),
            check_lock: tokio::sync::Mutex::new(()),
            http_client,
        }
    }

    /// Returns the configured GitHub Releases API endpoint URL.
    #[must_use]
    pub fn api_url(&self) -> &str {
        &self.api_url
    }

    /// Returns a snapshot of the current [`DesktopUpdateState`].
    #[must_use]
    pub fn state(&self) -> DesktopUpdateState {
        self.inner.lock().state.clone()
    }

    /// Returns the persisted updater preferences snapshot.
    #[must_use]
    pub fn preferences(&self) -> PersistedUpdaterPreferences {
        self.inner.lock().prefs.clone()
    }

    /// Switches update channel (`latest`/`stable` or `nightly`) and persists atomically.
    pub fn set_channel(
        &self,
        channel: DesktopUpdateChannel,
        minimum_version: Option<String>,
        app: Option<&AppHandle>,
    ) -> DesktopResult<DesktopUpdateState> {
        let normalized_min = match minimum_version {
            None => None,
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    let _ = SemVer::parse(trimmed)?;
                    Some(trimmed.to_owned())
                }
            }
        };

        let (prefs_snapshot, state_snapshot) = {
            let mut guard = self.inner.lock();
            if matches!(
                guard.state.status,
                DesktopUpdateStatus::Checking | DesktopUpdateStatus::Downloading
            ) {
                return Err(DesktopError::Forbidden(
                    "cannot switch update channel while a check or download is in progress"
                        .to_owned(),
                ));
            }
            let channel_changed = guard.prefs.channel != channel;
            guard.prefs.channel = channel;
            guard.prefs.minimum_version = normalized_min;
            guard.state.channel = channel;
            guard.state.track_mismatch = None;

            if channel_changed {
                guard.selected = None;
                guard.prefs.staged_version = None;
                guard.prefs.staged_path = None;
                guard.prefs.staged_sha256 = None;
                guard.state.available_version = None;
                guard.state.downloaded_version = None;
                guard.state.release_notes.clear();
                guard.state.omitted_release_count = 0;
                guard.state.download_percent = None;
                guard.state.message = None;
                guard.state.error_context = None;
                guard.state.can_retry = false;
                if guard.state.enabled {
                    guard.state.status = DesktopUpdateStatus::Idle;
                }
            }

            (guard.prefs.clone(), guard.state.clone())
        };

        persist_preferences_atomic(&self.prefs_path, &prefs_snapshot)?;
        emit_update_state(app, &state_snapshot);
        Ok(state_snapshot)
    }

    /// Evaluates a fetched list of [`GitHubRelease`] entries against the current state and emits
    /// `desktop:update-state` transitions.
    pub fn apply_release_catalog(
        &self,
        releases: &[GitHubRelease],
        app: Option<&AppHandle>,
    ) -> DesktopResult<DesktopUpdateCheckResult> {
        let checked_at = now_iso8601();
        let (current_version, channel, minimum_version, arch) = {
            let guard = self.inner.lock();
            (
                guard.state.current_version.clone(),
                guard.prefs.channel,
                guard.prefs.minimum_version.clone(),
                guard.state.app_arch,
            )
        };

        let selected = select_candidate_release_for_package(
            releases,
            &current_version,
            channel,
            minimum_version.as_deref(),
            std::env::consts::OS,
            arch,
            detect_linux_package_kind(),
        )?;

        let (prefs_snapshot, state_snapshot) = {
            let mut guard = self.inner.lock();
            guard.prefs.last_checked_at = Some(checked_at.clone());
            guard.state.checked_at = Some(checked_at);
            guard.state.message = None;
            guard.state.error_context = None;
            guard.state.track_mismatch = None;

            match selected {
                Some(candidate) => {
                    let already_downloaded = guard
                        .state
                        .downloaded_version
                        .as_deref()
                        .is_some_and(|ver| ver == candidate.version);
                    guard.state.status = if already_downloaded {
                        DesktopUpdateStatus::Downloaded
                    } else {
                        DesktopUpdateStatus::Available
                    };
                    guard.state.available_version = Some(candidate.version.clone());
                    if !already_downloaded {
                        guard.state.downloaded_version = None;
                        guard.state.download_percent = None;
                    } else {
                        guard.state.download_percent = Some(100.0);
                    }
                    guard.state.release_notes = candidate.release_notes.clone();
                    guard.state.omitted_release_count = candidate.omitted_release_count;
                    guard.state.can_retry = already_downloaded;
                    guard.selected = Some(candidate);
                }
                None => {
                    guard.selected = None;
                    if guard.state.downloaded_version.is_some() {
                        guard.state.status = DesktopUpdateStatus::Downloaded;
                        guard.state.download_percent = Some(100.0);
                        guard.state.can_retry = true;
                    } else {
                        guard.state.status = DesktopUpdateStatus::UpToDate;
                        guard.state.available_version = None;
                        guard.state.release_notes.clear();
                        guard.state.omitted_release_count = 0;
                        guard.state.download_percent = None;
                        guard.state.can_retry = false;
                    }
                }
            }

            (guard.prefs.clone(), guard.state.clone())
        };

        persist_preferences_atomic(&self.prefs_path, &prefs_snapshot)?;
        emit_update_state(app, &state_snapshot);
        Ok(DesktopUpdateCheckResult {
            checked: true,
            state: state_snapshot,
        })
    }

    /// Queries `https://api.github.com/repos/lucasram20/Romulus/releases` and updates state.
    pub async fn check_for_update(
        &self,
        app: Option<&AppHandle>,
    ) -> DesktopResult<DesktopUpdateCheckResult> {
        let _check_guard = self.check_lock.lock().await;
        {
            let guard = self.inner.lock();
            if !guard.state.enabled || guard.state.status == DesktopUpdateStatus::Downloading {
                return Ok(DesktopUpdateCheckResult {
                    checked: false,
                    state: guard.state.clone(),
                });
            }
        }

        let validated_api = validate_romulus_release_url(&self.api_url)?;

        let checking_state = {
            let mut guard = self.inner.lock();
            guard.state.status = DesktopUpdateStatus::Checking;
            guard.state.checked_at = Some(now_iso8601());
            guard.state.message = None;
            guard.state.error_context = None;
            guard.state.can_retry = false;
            guard.state.clone()
        };
        emit_update_state(app, &checking_state);

        let response = match self
            .http_client
            .get(validated_api)
            .query(&[("per_page", UPDATER_RELEASES_PER_PAGE)])
            .header(ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(error) => {
                let failed = self.record_check_failure(
                    format!("Failed to query Romulus releases: {error}"),
                    app,
                );
                return Ok(DesktopUpdateCheckResult {
                    checked: false,
                    state: failed,
                });
            }
        };

        if !response.status().is_success() {
            let status_code = response.status().as_u16();
            let failed = self.record_check_failure(
                format!(
                    "GitHub Releases API returned HTTP {status_code} for {ROMULUS_GITHUB_REPO}"
                ),
                app,
            );
            return Ok(DesktopUpdateCheckResult {
                checked: false,
                state: failed,
            });
        }

        let releases: Vec<GitHubRelease> = match response.json().await {
            Ok(list) => list,
            Err(error) => {
                let failed = self.record_check_failure(
                    format!("Failed to decode Romulus releases payload: {error}"),
                    app,
                );
                return Ok(DesktopUpdateCheckResult {
                    checked: false,
                    state: failed,
                });
            }
        };

        self.apply_release_catalog(&releases, app)
    }

    /// Downloads the currently available Romulus update asset, verifies its SHA-256 digest before
    /// staging, and emits `downloading` / `downloaded` / `error` state events.
    pub async fn download_update(
        &self,
        app: Option<&AppHandle>,
    ) -> DesktopResult<DesktopUpdateActionResult> {
        let candidate = {
            let guard = self.inner.lock();
            if !guard.state.enabled {
                return Ok(DesktopUpdateActionResult {
                    accepted: false,
                    completed: false,
                    state: guard.state.clone(),
                });
            }
            if guard.state.status == DesktopUpdateStatus::Downloaded {
                return Ok(DesktopUpdateActionResult {
                    accepted: true,
                    completed: true,
                    state: guard.state.clone(),
                });
            }
            guard.selected.clone()
        };

        let Some(candidate) = candidate else {
            return Ok(DesktopUpdateActionResult {
                accepted: false,
                completed: false,
                state: self.state(),
            });
        };

        let Some(raw_download_url) = candidate.download_url.as_deref() else {
            let failed = self.record_download_failure(
                "No matching platform installer asset was published for this release.".to_owned(),
                app,
            );
            return Ok(DesktopUpdateActionResult {
                accepted: true,
                completed: false,
                state: failed,
            });
        };

        let download_url = match validate_romulus_download_url(raw_download_url) {
            Ok(url) => url,
            Err(error) => {
                let failed = self.record_download_failure(error.to_string(), app);
                return Ok(DesktopUpdateActionResult {
                    accepted: true,
                    completed: false,
                    state: failed,
                });
            }
        };

        let asset_name = candidate
            .asset_name
            .as_deref()
            .map(sanitize_asset_filename)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| format!("romulus-{}.bin", candidate.version));

        // Resolve expected SHA-256 BEFORE staging: either directly from GitHub asset digest
        // or from the release's companion SHA256SUMS asset.
        let expected_sha256 = match candidate.expected_sha256.clone() {
            Some(digest) => digest,
            None => match self
                .fetch_expected_sha256(candidate.checksums_url.as_deref(), &asset_name)
                .await
            {
                Ok(digest) => digest,
                Err(error) => {
                    let failed = self.record_download_failure(error.to_string(), app);
                    return Ok(DesktopUpdateActionResult {
                        accepted: true,
                        completed: false,
                        state: failed,
                    });
                }
            },
        };

        let starting_state = {
            let mut guard = self.inner.lock();
            guard.state.status = DesktopUpdateStatus::Downloading;
            guard.state.download_percent = Some(0.0);
            guard.state.message = None;
            guard.state.error_context = None;
            guard.state.can_retry = false;
            guard.state.clone()
        };
        emit_update_state(app, &starting_state);

        let staging_dir = self
            .state_dir
            .join("updates")
            .join("staged")
            .join(sanitize_asset_filename(&candidate.version));
        if let Err(error) = std::fs::create_dir_all(&staging_dir) {
            let failed = self.record_download_failure(error.to_string(), app);
            return Ok(DesktopUpdateActionResult {
                accepted: true,
                completed: false,
                state: failed,
            });
        }

        let part_path = staging_dir.join(format!("{asset_name}.{}.part", Uuid::new_v4()));
        let final_path = staging_dir.join(&asset_name);

        let stream_result = self
            .stream_and_verify_asset(download_url, &part_path, &expected_sha256, app)
            .await;

        let verified_sha256 = match stream_result {
            Ok(hash) => hash,
            Err(error) => {
                let _ = std::fs::remove_file(&part_path);
                let failed = self.record_download_failure(error.to_string(), app);
                return Ok(DesktopUpdateActionResult {
                    accepted: true,
                    completed: false,
                    state: failed,
                });
            }
        };

        if let Err(error) = std::fs::rename(&part_path, &final_path) {
            let _ = std::fs::remove_file(&part_path);
            let failed = self.record_download_failure(error.to_string(), app);
            return Ok(DesktopUpdateActionResult {
                accepted: true,
                completed: false,
                state: failed,
            });
        }

        let (prefs_snapshot, state_snapshot) = {
            let mut guard = self.inner.lock();
            guard.prefs.staged_version = Some(candidate.version.clone());
            guard.prefs.staged_path = Some(final_path);
            guard.prefs.staged_sha256 = Some(verified_sha256);
            guard.state.status = DesktopUpdateStatus::Downloaded;
            guard.state.available_version = Some(candidate.version.clone());
            guard.state.downloaded_version = Some(candidate.version);
            guard.state.download_percent = Some(100.0);
            guard.state.message = None;
            guard.state.error_context = None;
            guard.state.can_retry = true;
            (guard.prefs.clone(), guard.state.clone())
        };

        persist_preferences_atomic(&self.prefs_path, &prefs_snapshot)?;
        emit_update_state(app, &state_snapshot);

        Ok(DesktopUpdateActionResult {
            accepted: true,
            completed: true,
            state: state_snapshot,
        })
    }

    /// Verifies `bytes` against `expected_sha256` and stages the update artifact on disk.
    ///
    /// Never stages bytes that fail SHA-256 verification.
    pub fn stage_verified_bytes(
        &self,
        version: &str,
        asset_name: &str,
        bytes: &[u8],
        expected_sha256: &str,
        app: Option<&AppHandle>,
    ) -> DesktopResult<DesktopUpdateState> {
        let _ = SemVer::parse(version)?;
        let verified_sha256 = verify_sha256_digest(bytes, expected_sha256)?;
        let clean_name = sanitize_asset_filename(asset_name);
        if clean_name.is_empty() {
            return Err(DesktopError::InvalidInput(
                "update asset filename cannot be empty".to_owned(),
            ));
        }

        let staging_dir = self
            .state_dir
            .join("updates")
            .join("staged")
            .join(sanitize_asset_filename(version));
        std::fs::create_dir_all(&staging_dir)?;

        let part_path = staging_dir.join(format!("{clean_name}.{}.part", Uuid::new_v4()));
        let final_path = staging_dir.join(&clean_name);
        std::fs::write(&part_path, bytes)?;
        if let Err(error) = std::fs::rename(&part_path, &final_path) {
            let _ = std::fs::remove_file(&part_path);
            return Err(DesktopError::Io(error));
        }

        let (prefs_snapshot, state_snapshot) = {
            let mut guard = self.inner.lock();
            guard.prefs.staged_version = Some(version.to_owned());
            guard.prefs.staged_path = Some(final_path);
            guard.prefs.staged_sha256 = Some(verified_sha256);
            guard.state.status = DesktopUpdateStatus::Downloaded;
            guard.state.available_version = Some(version.to_owned());
            guard.state.downloaded_version = Some(version.to_owned());
            guard.state.download_percent = Some(100.0);
            guard.state.message = None;
            guard.state.error_context = None;
            guard.state.can_retry = true;
            (guard.prefs.clone(), guard.state.clone())
        };

        persist_preferences_atomic(&self.prefs_path, &prefs_snapshot)?;
        emit_update_state(app, &state_snapshot);
        Ok(state_snapshot)
    }

    /// Validates and prepares installation of the staged update (matching `expected_version` when
    /// provided), re-verifying SHA-256 integrity on disk before recording the install marker.
    pub fn install_update(
        &self,
        expected_version: Option<String>,
        app: Option<&AppHandle>,
    ) -> DesktopResult<DesktopUpdateActionResult> {
        match self.verify_and_record_install(expected_version, app)? {
            InstallPreparation::Rejected(result) => Ok(result),
            InstallPreparation::Ready(_) => Ok(DesktopUpdateActionResult {
                accepted: true,
                completed: true,
                state: self.state(),
            }),
        }
    }

    /// Re-verifies the staged update on disk, launches the platform-native installer/updater for
    /// Windows, macOS, or Linux, shuts down the embedded `rom-server`, and exits Romulus cleanly so
    /// the upgraded version installs and relaunches automatically.
    pub async fn install_and_restart(
        &self,
        expected_version: Option<String>,
        app: &AppHandle,
    ) -> DesktopResult<DesktopUpdateActionResult> {
        {
            let mut guard = self.inner.lock();
            if guard.install_in_flight {
                return Ok(DesktopUpdateActionResult {
                    accepted: false,
                    completed: false,
                    state: guard.state.clone(),
                });
            }
            guard.install_in_flight = true;
        }

        let outcome = self.install_and_restart_inner(expected_version, app).await;
        self.inner.lock().install_in_flight = false;
        outcome
    }

    async fn install_and_restart_inner(
        &self,
        expected_version: Option<String>,
        app: &AppHandle,
    ) -> DesktopResult<DesktopUpdateActionResult> {
        let prepared = match self.verify_and_record_install(expected_version, Some(app))? {
            InstallPreparation::Rejected(result) => return Ok(result),
            InstallPreparation::Ready(prepared) => prepared,
        };

        let record_path = self.state_dir.join(UPDATE_INSTALL_RECORD_FILE);
        match execute_platform_install(&prepared.staged_path, app).await {
            Ok(PlatformInstallOutcome::HandedOffAndShouldExit) => {
                let state = self.state();
                let exit_handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    exit_handle.exit(0);
                });
                Ok(DesktopUpdateActionResult {
                    accepted: true,
                    completed: true,
                    state,
                })
            }
            Ok(PlatformInstallOutcome::OpenedManually) => {
                let _ = std::fs::remove_file(&record_path);
                Ok(DesktopUpdateActionResult {
                    accepted: true,
                    completed: true,
                    state: self.state(),
                })
            }
            Err(error) => {
                let _ = std::fs::remove_file(&record_path);
                let failed = self.record_install_failure(error.to_string(), Some(app));
                Ok(DesktopUpdateActionResult {
                    accepted: true,
                    completed: false,
                    state: failed,
                })
            }
        }
    }

    fn verify_and_record_install(
        &self,
        expected_version: Option<String>,
        app: Option<&AppHandle>,
    ) -> DesktopResult<InstallPreparation> {
        let (current_version, downloaded_version, staged_path, staged_sha256) = {
            let guard = self.inner.lock();
            if !guard.state.enabled || guard.state.status != DesktopUpdateStatus::Downloaded {
                return Ok(InstallPreparation::Rejected(DesktopUpdateActionResult {
                    accepted: false,
                    completed: false,
                    state: guard.state.clone(),
                }));
            }
            (
                guard.state.current_version.clone(),
                guard.state.downloaded_version.clone(),
                guard.prefs.staged_path.clone(),
                guard.prefs.staged_sha256.clone(),
            )
        };

        let Some(target_version) = downloaded_version else {
            return Ok(InstallPreparation::Rejected(DesktopUpdateActionResult {
                accepted: false,
                completed: false,
                state: self.state(),
            }));
        };

        if let Some(ref expected) = expected_version
            && expected.trim() != target_version
        {
            return Ok(InstallPreparation::Rejected(DesktopUpdateActionResult {
                accepted: false,
                completed: false,
                state: self.state(),
            }));
        }

        let (Some(path), Some(sha256)) = (staged_path, staged_sha256) else {
            let failed = self.record_install_failure(
                "Staged update artifact metadata is missing; re-download the update.".to_owned(),
                app,
            );
            return Ok(InstallPreparation::Rejected(DesktopUpdateActionResult {
                accepted: true,
                completed: false,
                state: failed,
            }));
        };

        if !path.is_file() {
            let failed = self.record_install_failure(
                "Staged update artifact is no longer on disk; re-download the update.".to_owned(),
                app,
            );
            return Ok(InstallPreparation::Rejected(DesktopUpdateActionResult {
                accepted: true,
                completed: false,
                state: failed,
            }));
        }

        if let Err(error) = verify_file_sha256(&path, &sha256) {
            let failed = self.record_install_failure(error.to_string(), app);
            return Ok(InstallPreparation::Rejected(DesktopUpdateActionResult {
                accepted: true,
                completed: false,
                state: failed,
            }));
        }

        let record = DesktopUpdateInstallRecord {
            from_version: current_version,
            target_version,
        };
        persist_install_record(&self.state_dir.join(UPDATE_INSTALL_RECORD_FILE), &record)?;

        Ok(InstallPreparation::Ready(PreparedInstall {
            staged_path: path,
        }))
    }

    async fn fetch_expected_sha256(
        &self,
        checksums_url: Option<&str>,
        asset_name: &str,
    ) -> DesktopResult<String> {
        let raw_url = checksums_url.ok_or_else(|| {
            DesktopError::Forbidden(
                "Refusing to stage update artifact without a published SHA-256 digest.".to_owned(),
            )
        })?;
        let url = validate_romulus_download_url(raw_url)?;
        let response = self
            .http_client
            .get(url)
            .timeout(Duration::from_secs(UPDATER_HTTP_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|error| {
                DesktopError::Unavailable(format!("Failed to download SHA-256 checksums: {error}"))
            })?;
        if !response.status().is_success() {
            return Err(DesktopError::Unavailable(format!(
                "SHA-256 checksums request returned HTTP {}",
                response.status().as_u16()
            )));
        }
        let body = response.text().await.map_err(|error| {
            DesktopError::Unavailable(format!("Failed to read SHA-256 checksums body: {error}"))
        })?;
        parse_sha256sums_for_asset(&body, asset_name).ok_or_else(|| {
            DesktopError::Forbidden(format!(
                "No SHA-256 digest found in checksums manifest for `{asset_name}`"
            ))
        })
    }

    async fn stream_and_verify_asset(
        &self,
        url: Url,
        part_path: &Path,
        expected_sha256: &str,
        app: Option<&AppHandle>,
    ) -> DesktopResult<String> {
        let expected = normalize_sha256_hex(expected_sha256)?;
        let mut response = self
            .http_client
            .get(url)
            .timeout(Duration::from_secs(UPDATER_DOWNLOAD_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|error| {
                DesktopError::Unavailable(format!("Failed to download Romulus update: {error}"))
            })?;

        if !response.status().is_success() {
            return Err(DesktopError::Unavailable(format!(
                "Romulus update download returned HTTP {}",
                response.status().as_u16()
            )));
        }

        // Verify the final URL after any GitHub CDN redirect stays on an authorized Romulus/GitHub host.
        let _ = validate_romulus_download_url(response.url().as_str())?;

        let total_bytes = response.content_length();
        let mut file = tokio::fs::File::create(part_path).await?;
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut last_percent_bucket: u8 = 0;

        while let Some(chunk) = response.chunk().await.map_err(|error| {
            DesktopError::Unavailable(format!("Interrupted while downloading update: {error}"))
        })? {
            file.write_all(&chunk).await?;
            hasher.update(&chunk);
            let chunk_len = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
            downloaded = downloaded.saturating_add(chunk_len);

            if let Some(total) = total_bytes
                && total > 0
            {
                let pct = ((downloaded as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
                let bucket = (pct / 5.0) as u8;
                if bucket > last_percent_bucket {
                    last_percent_bucket = bucket;
                    let snapshot = {
                        let mut guard = self.inner.lock();
                        guard.state.status = DesktopUpdateStatus::Downloading;
                        guard.state.download_percent = Some(pct);
                        guard.state.clone()
                    };
                    emit_update_state(app, &snapshot);
                }
            }
        }

        file.flush().await?;
        drop(file);

        let actual = encode_hex_lower(&hasher.finalize());
        if !constant_time_eq(actual.as_bytes(), expected.as_bytes()) {
            return Err(DesktopError::Forbidden(format!(
                "update artifact SHA-256 mismatch (expected {expected}, got {actual})"
            )));
        }
        Ok(actual)
    }

    fn record_check_failure(&self, message: String, app: Option<&AppHandle>) -> DesktopUpdateState {
        let snapshot = {
            let mut guard = self.inner.lock();
            guard.state.checked_at = Some(now_iso8601());
            if guard.state.downloaded_version.is_some() {
                guard.state.status = DesktopUpdateStatus::Downloaded;
                guard.state.message = None;
                guard.state.error_context = None;
                guard.state.download_percent = Some(100.0);
                guard.state.can_retry = true;
            } else {
                guard.state.status = DesktopUpdateStatus::Error;
                guard.state.message = Some(message);
                guard.state.error_context = Some(DesktopUpdateErrorContext::Check);
                guard.state.download_percent = None;
                guard.state.can_retry = true;
            }
            guard.state.clone()
        };
        emit_update_state(app, &snapshot);
        snapshot
    }

    fn record_download_failure(
        &self,
        message: String,
        app: Option<&AppHandle>,
    ) -> DesktopUpdateState {
        let snapshot = {
            let mut guard = self.inner.lock();
            guard.state.status = if guard.state.available_version.is_some() {
                DesktopUpdateStatus::Available
            } else {
                DesktopUpdateStatus::Error
            };
            guard.state.message = Some(message);
            guard.state.download_percent = None;
            guard.state.error_context = Some(DesktopUpdateErrorContext::Download);
            guard.state.can_retry = guard.state.available_version.is_some();
            guard.state.clone()
        };
        emit_update_state(app, &snapshot);
        snapshot
    }

    fn record_install_failure(
        &self,
        message: String,
        app: Option<&AppHandle>,
    ) -> DesktopUpdateState {
        let snapshot = {
            let mut guard = self.inner.lock();
            guard.state.status = DesktopUpdateStatus::Downloaded;
            guard.state.message = Some(message);
            guard.state.error_context = Some(DesktopUpdateErrorContext::Install);
            guard.state.can_retry = true;
            guard.state.clone()
        };
        emit_update_state(app, &snapshot);
        snapshot
    }
}

// -----------------------------------------------------------------------------
// Internal helpers
// -----------------------------------------------------------------------------

fn manager_for(state: &DesktopState) -> Arc<UpdaterManager> {
    static MANAGERS: OnceLock<DashMap<PathBuf, Arc<UpdaterManager>>> = OnceLock::new();
    let registry = MANAGERS.get_or_init(DashMap::new);
    registry
        .entry(state.state_dir().clone())
        .or_insert_with(|| {
            Arc::new(UpdaterManager::new(
                state.state_dir().clone(),
                env!("CARGO_PKG_VERSION"),
                !state.is_dev(),
            ))
        })
        .value()
        .clone()
}

fn build_updater_http_client() -> DesktopResult<reqwest::Client> {
    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            attempt.error("too many redirects while querying Romulus releases")
        } else if validate_romulus_download_url(attempt.url().as_str()).is_ok() {
            attempt.follow()
        } else {
            attempt.error("blocked updater redirect to unauthorized host")
        }
    });

    reqwest::Client::builder()
        .redirect(redirect_policy)
        .timeout(Duration::from_secs(UPDATER_HTTP_TIMEOUT_SECS))
        .user_agent(UPDATER_USER_AGENT)
        .build()
        .map_err(|error| {
            DesktopError::Internal(format!("failed to build updater HTTP client: {error}"))
        })
}

fn now_iso8601() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn emit_update_state(app: Option<&AppHandle>, state: &DesktopUpdateState) {
    if let Some(handle) = app {
        let _ = handle.emit(events::EVENT_UPDATE_STATE, state.clone());
    }
}

fn sanitize_asset_filename(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        .collect::<String>()
        .trim_matches('.')
        .to_owned()
}

fn load_preferences(
    path: &Path,
    default_channel: DesktopUpdateChannel,
) -> PersistedUpdaterPreferences {
    let default_prefs = PersistedUpdaterPreferences {
        channel: default_channel,
        minimum_version: None,
        staged_version: None,
        staged_path: None,
        staged_sha256: None,
        last_checked_at: None,
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return default_prefs;
    };
    serde_json::from_str(&raw).unwrap_or(default_prefs)
}

fn load_not_applied_version(state_dir: &Path, current_version: &str) -> Option<String> {
    let path = state_dir.join(UPDATE_INSTALL_RECORD_FILE);
    let raw = std::fs::read_to_string(&path).ok()?;
    let record: DesktopUpdateInstallRecord = serde_json::from_str(&raw).ok()?;
    let _ = std::fs::remove_file(&path);
    if record.from_version == current_version && record.target_version != current_version {
        Some(record.target_version)
    } else {
        None
    }
}

fn persist_preferences_atomic(
    path: &Path,
    prefs: &PersistedUpdaterPreferences,
) -> DesktopResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let payload = serde_json::to_vec_pretty(prefs)?;
    let tmp_name = format!("{UPDATER_PREFERENCES_FILE}.{}.tmp", Uuid::new_v4());
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, payload)?;
    if let Err(error) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(DesktopError::Io(error));
    }
    Ok(())
}

fn persist_install_record(path: &Path, record: &DesktopUpdateInstallRecord) -> DesktopResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let payload = serde_json::to_vec_pretty(record)?;
    let tmp_name = format!("{UPDATE_INSTALL_RECORD_FILE}.{}.tmp", Uuid::new_v4());
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, payload)?;
    if let Err(error) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(DesktopError::Io(error));
    }
    Ok(())
}

struct PreparedInstall {
    staged_path: PathBuf,
}

enum InstallPreparation {
    Ready(PreparedInstall),
    Rejected(DesktopUpdateActionResult),
}

enum PlatformInstallOutcome {
    HandedOffAndShouldExit,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    OpenedManually,
}

async fn stop_embedded_server_before_update(app: &AppHandle) {
    if let Some(manager) = app.try_state::<EmbeddedServerManager>() {
        let manager = manager.inner().clone();
        let _ = manager.stop().await;
    }
}

#[cfg(target_os = "windows")]
async fn execute_platform_install(
    staged_path: &Path,
    app: &AppHandle,
) -> DesktopResult<PlatformInstallOutcome> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let ext = staged_path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext != "exe" && ext != "msi" {
        return Err(DesktopError::InvalidInput(format!(
            "Unsupported Windows update installer format: `{}`",
            staged_path.display()
        )));
    }

    stop_embedded_server_before_update(app).await;

    let script = if ext == "msi" {
        concat!(
            "$waitPid = [int]$env:ROMULUS_UPDATE_WAIT_PID; ",
            "$deadline = (Get-Date).AddSeconds(20); ",
            "while ((Get-Date) -lt $deadline) { ",
            "if (-not (Get-Process -Id $waitPid -ErrorAction SilentlyContinue)) { break } ",
            "Start-Sleep -Milliseconds 200 ",
            "} ",
            "Start-Process -FilePath 'msiexec.exe' -ArgumentList @('/i', $env:ROMULUS_UPDATE_INSTALLER_PATH, '/passive')"
        )
    } else {
        // Tauri v2's NSIS template honors `/UPDATE /P /R`: passive progress bar, in-place upgrade
        // preserving `~/.rom/userdata/statev2.sqlite` (via `nsis/hooks.nsh`), and automatic relaunch.
        concat!(
            "$waitPid = [int]$env:ROMULUS_UPDATE_WAIT_PID; ",
            "$deadline = (Get-Date).AddSeconds(20); ",
            "while ((Get-Date) -lt $deadline) { ",
            "if (-not (Get-Process -Id $waitPid -ErrorAction SilentlyContinue)) { break } ",
            "Start-Sleep -Milliseconds 200 ",
            "} ",
            "Start-Process -FilePath $env:ROMULUS_UPDATE_INSTALLER_PATH -ArgumentList @('/UPDATE', '/P', '/R')"
        )
    };

    let powershell = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| {
            root.join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        })
        .filter(|candidate| candidate.is_file())
        .unwrap_or_else(|| PathBuf::from("powershell.exe"));

    std::process::Command::new(powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .env("ROMULUS_UPDATE_WAIT_PID", std::process::id().to_string())
        .env("ROMULUS_UPDATE_INSTALLER_PATH", staged_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .map_err(|error| {
            DesktopError::Internal(format!(
                "Failed to launch Romulus Windows update installer: {error}"
            ))
        })?;

    Ok(PlatformInstallOutcome::HandedOffAndShouldExit)
}

#[cfg(target_os = "macos")]
async fn execute_platform_install(
    staged_path: &Path,
    app: &AppHandle,
) -> DesktopResult<PlatformInstallOutcome> {
    let lower_name = staged_path
        .file_name()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if lower_name.ends_with(".dmg") {
        spawn_macos_open(staged_path)?;
        return Ok(PlatformInstallOutcome::OpenedManually);
    }

    if !lower_name.ends_with(".zip") && !lower_name.ends_with(".app.tar.gz") {
        return Err(DesktopError::InvalidInput(format!(
            "Unsupported macOS update archive format: `{}`",
            staged_path.display()
        )));
    }

    let Some(target_app) = current_macos_app_bundle() else {
        spawn_macos_open(staged_path)?;
        return Ok(PlatformInstallOutcome::OpenedManually);
    };

    let Some(target_parent) = target_app.parent() else {
        spawn_macos_open(staged_path)?;
        return Ok(PlatformInstallOutcome::OpenedManually);
    };

    if !is_directory_writable(target_parent) {
        return Err(DesktopError::Forbidden(format!(
            "Cannot replace `{}` without write permissions. Move Romulus.app to a writable Applications folder or install manually from GitHub Releases.",
            target_app.display()
        )));
    }

    let extract_dir = staged_path
        .parent()
        .unwrap_or_else(|| Path::new("/tmp"))
        .join(format!("extracted-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&extract_dir)?;

    let extract_status = if lower_name.ends_with(".zip") {
        tokio::process::Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(staged_path)
            .arg(&extract_dir)
            .status()
            .await
    } else {
        tokio::process::Command::new("/usr/bin/tar")
            .args(["-xzf"])
            .arg(staged_path)
            .arg("-C")
            .arg(&extract_dir)
            .status()
            .await
    }
    .map_err(|error| {
        let _ = std::fs::remove_dir_all(&extract_dir);
        DesktopError::Internal(format!("Failed to extract macOS update archive: {error}"))
    })?;

    if !extract_status.success() {
        let _ = std::fs::remove_dir_all(&extract_dir);
        return Err(DesktopError::Internal(format!(
            "macOS update archive extraction exited with status {extract_status}"
        )));
    }

    let Some(extracted_app) = find_app_bundle_in_dir(&extract_dir) else {
        let _ = std::fs::remove_dir_all(&extract_dir);
        return Err(DesktopError::Internal(
            "Extracted macOS update archive does not contain a `.app` bundle.".to_owned(),
        ));
    };

    stop_embedded_server_before_update(app).await;

    let script = concat!(
        "i=0; ",
        "while kill -0 \"$ROMULUS_UPDATE_WAIT_PID\" 2>/dev/null && [ \"$i\" -lt 100 ]; do ",
        "sleep 0.2; i=$((i + 1)); ",
        "done; ",
        "BACKUP=\"${ROMULUS_UPDATE_DST_APP}.romulus-backup\"; ",
        "rm -rf \"$BACKUP\"; ",
        "if mv \"$ROMULUS_UPDATE_DST_APP\" \"$BACKUP\"; then ",
        "  if mv \"$ROMULUS_UPDATE_SRC_APP\" \"$ROMULUS_UPDATE_DST_APP\"; then ",
        "    rm -rf \"$BACKUP\"; ",
        "    xattr -dr com.apple.quarantine \"$ROMULUS_UPDATE_DST_APP\" 2>/dev/null || true; ",
        "    rm -rf \"$ROMULUS_UPDATE_EXTRACT_DIR\" 2>/dev/null || true; ",
        "    open -n \"$ROMULUS_UPDATE_DST_APP\"; ",
        "  else ",
        "    mv \"$BACKUP\" \"$ROMULUS_UPDATE_DST_APP\" 2>/dev/null || true; ",
        "    open -n \"$ROMULUS_UPDATE_DST_APP\"; ",
        "  fi; ",
        "fi"
    );

    std::process::Command::new("/bin/sh")
        .args(["-c", script])
        .env("ROMULUS_UPDATE_WAIT_PID", std::process::id().to_string())
        .env("ROMULUS_UPDATE_SRC_APP", &extracted_app)
        .env("ROMULUS_UPDATE_DST_APP", &target_app)
        .env("ROMULUS_UPDATE_EXTRACT_DIR", &extract_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| {
            let _ = std::fs::remove_dir_all(&extract_dir);
            DesktopError::Internal(format!("Failed to start macOS update handoff: {error}"))
        })?;

    Ok(PlatformInstallOutcome::HandedOffAndShouldExit)
}

#[cfg(target_os = "macos")]
fn spawn_macos_open(path: &Path) -> DesktopResult<()> {
    std::process::Command::new("/usr/bin/open")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| {
            DesktopError::Internal(format!("Failed to open update package: {error}"))
        })?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn current_macos_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    for ancestor in exe.ancestors() {
        if ancestor
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn find_app_bundle_in_dir(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        {
            return Some(path);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn is_directory_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".romulus-write-probe-{}", Uuid::new_v4()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(target_os = "linux")]
async fn execute_platform_install(
    staged_path: &Path,
    app: &AppHandle,
) -> DesktopResult<PlatformInstallOutcome> {
    use std::os::unix::fs::PermissionsExt;

    let lower_name = staged_path
        .file_name()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if lower_name.ends_with(".appimage") {
        let target_appimage = std::env::var_os("APPIMAGE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                DesktopError::InvalidInput(
                    "Cannot self-replace AppImage because `APPIMAGE` is not set.".to_owned(),
                )
            })?;

        let mut perms = std::fs::metadata(staged_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(staged_path, perms)?;

        stop_embedded_server_before_update(app).await;

        // Close extra inherited FDs so the previous AppImage FUSE mount exits cleanly.
        let script = concat!(
            "for fd in /proc/self/fd/*; do ",
            "  fd=${fd##*/}; ",
            "  case \"$fd\" in *[!0-9]*|0|1|2) ;; *) eval \"exec $fd>&-\" 2>/dev/null || true ;; esac; ",
            "done; ",
            "i=0; ",
            "while kill -0 \"$ROMULUS_UPDATE_WAIT_PID\" 2>/dev/null && [ \"$i\" -lt 100 ]; do ",
            "  sleep 0.2; i=$((i + 1)); ",
            "done; ",
            "TMP_DST=\"${ROMULUS_UPDATE_DST}.romulus-new\"; ",
            "if cp -f \"$ROMULUS_UPDATE_SRC\" \"$TMP_DST\" && chmod +x \"$TMP_DST\" && mv -f \"$TMP_DST\" \"$ROMULUS_UPDATE_DST\"; then ",
            "  nohup \"$ROMULUS_UPDATE_DST\" >/dev/null 2>&1 & ",
            "else ",
            "  rm -f \"$TMP_DST\" 2>/dev/null || true; ",
            "  nohup \"$ROMULUS_UPDATE_DST\" >/dev/null 2>&1 & ",
            "fi"
        );

        std::process::Command::new("/bin/sh")
            .args(["-c", script])
            .env("ROMULUS_UPDATE_WAIT_PID", std::process::id().to_string())
            .env("ROMULUS_UPDATE_SRC", staged_path)
            .env("ROMULUS_UPDATE_DST", &target_appimage)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|error| {
                DesktopError::Internal(format!("Failed to launch AppImage update helper: {error}"))
            })?;

        return Ok(PlatformInstallOutcome::HandedOffAndShouldExit);
    }

    if lower_name.ends_with(".deb") {
        // Install the Debian package asynchronously before quitting so polkit cancellation leaves
        // the app running and reports a clean error toast.
        let pkexec = which::which("pkexec").map_err(|_| {
            DesktopError::Unavailable(
                "Could not find `pkexec` to install the `.deb` update. Install the downloaded package manually.".to_owned(),
            )
        })?;

        let output = if which::which("apt-get").is_ok() {
            tokio::process::Command::new(&pkexec)
                .args(["apt-get", "install", "-y", "--allow-downgrades"])
                .arg(staged_path)
                .output()
                .await
        } else if which::which("dpkg").is_ok() {
            tokio::process::Command::new(&pkexec)
                .args(["dpkg", "-i"])
                .arg(staged_path)
                .output()
                .await
        } else {
            return Err(DesktopError::Unavailable(
                "Neither `apt-get` nor `dpkg` was found to install the `.deb` update.".to_owned(),
            ));
        }
        .map_err(|error| {
            DesktopError::Internal(format!(
                "Failed to execute Linux package installer: {error}"
            ))
        })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let detail = if stderr.is_empty() {
                format!("Package installer exited with status {}", output.status)
            } else {
                stderr
            };
            return Err(DesktopError::Internal(detail));
        }

        let relaunch_exe = std::env::current_exe()
            .ok()
            .filter(|path| path.is_file())
            .unwrap_or_else(|| PathBuf::from("/usr/bin/romulus"));

        stop_embedded_server_before_update(app).await;

        let script = concat!(
            "i=0; ",
            "while kill -0 \"$ROMULUS_UPDATE_WAIT_PID\" 2>/dev/null && [ \"$i\" -lt 100 ]; do ",
            "  sleep 0.2; i=$((i + 1)); ",
            "done; ",
            "nohup \"$ROMULUS_UPDATE_RELAUNCH_EXE\" >/dev/null 2>&1 &"
        );

        std::process::Command::new("/bin/sh")
            .args(["-c", script])
            .env("ROMULUS_UPDATE_WAIT_PID", std::process::id().to_string())
            .env("ROMULUS_UPDATE_RELAUNCH_EXE", relaunch_exe)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|error| {
                DesktopError::Internal(format!("Failed to schedule Romulus relaunch: {error}"))
            })?;

        return Ok(PlatformInstallOutcome::HandedOffAndShouldExit);
    }

    Err(DesktopError::InvalidInput(format!(
        "Unsupported Linux update package format: `{}`",
        staged_path.display()
    )))
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
async fn execute_platform_install(
    _staged_path: &Path,
    _app: &AppHandle,
) -> DesktopResult<PlatformInstallOutcome> {
    Err(DesktopError::Unavailable(
        "Automatic desktop update installation is not supported on this platform.".to_owned(),
    ))
}

/// Starts the background desktop update poller for production builds: checks GitHub Releases
/// shortly after launch, retries once on transient startup failure, and re-checks hourly.
pub fn start_background_update_poller(app: AppHandle, state: DesktopState) {
    if state.is_dev() {
        return;
    }
    let manager = manager_for(&state);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(UPDATER_STARTUP_DELAY_SECS)).await;

        let first = manager.check_for_update(Some(&app)).await;
        if matches!(
            first,
            Ok(DesktopUpdateCheckResult {
                checked: false,
                state: DesktopUpdateState {
                    status: DesktopUpdateStatus::Error,
                    ..
                },
            })
        ) {
            tokio::time::sleep(Duration::from_secs(UPDATER_RETRY_DELAY_SECS)).await;
            let _ = manager.check_for_update(Some(&app)).await;
        }

        loop {
            tokio::time::sleep(Duration::from_secs(UPDATER_POLL_INTERVAL_SECS)).await;
            let _ = manager.check_for_update(Some(&app)).await;
        }
    });
}

// -----------------------------------------------------------------------------
// Tauri IPC commands (5 total)
// -----------------------------------------------------------------------------

/// Returns the current desktop updater state snapshot.
#[tauri::command]
pub async fn desktop_get_update_state(
    state: State<'_, DesktopState>,
) -> DesktopResult<DesktopUpdateState> {
    let manager = manager_for(&state);
    Ok(manager.state())
}

/// Switches the desktop update channel (`latest`/`stable` or `nightly`) and persists it.
#[tauri::command]
pub async fn desktop_set_update_channel(
    state: State<'_, DesktopState>,
    app: AppHandle,
    channel: DesktopUpdateChannel,
    minimum_version: Option<String>,
) -> DesktopResult<DesktopUpdateState> {
    let manager = manager_for(&state);
    let has_minimum = minimum_version
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let updated = manager.set_channel(channel, minimum_version, Some(&app))?;
    let build_channel = DesktopUpdateChannel::default_for_version(&updated.current_version);
    if updated.enabled && !state.is_dev() && (has_minimum || channel != build_channel) {
        let checked = manager.check_for_update(Some(&app)).await?;
        return Ok(checked.state);
    }
    Ok(updated)
}

/// Checks `https://api.github.com/repos/lucasram20/Romulus/releases` for a newer release.
#[tauri::command]
pub async fn desktop_check_for_update(
    state: State<'_, DesktopState>,
    app: AppHandle,
) -> DesktopResult<DesktopUpdateCheckResult> {
    let manager = manager_for(&state);
    manager.check_for_update(Some(&app)).await
}

/// Downloads and SHA-256-verifies the currently available Romulus update asset.
#[tauri::command]
pub async fn desktop_download_update(
    state: State<'_, DesktopState>,
    app: AppHandle,
) -> DesktopResult<DesktopUpdateActionResult> {
    let manager = manager_for(&state);
    manager.download_update(Some(&app)).await
}

/// Re-verifies the staged Romulus update artifact, launches the native installer, and exits.
#[tauri::command]
pub async fn desktop_install_update(
    state: State<'_, DesktopState>,
    app: AppHandle,
    expected_version: Option<String>,
) -> DesktopResult<DesktopUpdateActionResult> {
    let manager = manager_for(&state);
    manager.install_and_restart(expected_version, &app).await
}
