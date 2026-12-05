//! ACP Registry managed binary installer.
//!
//! Layout: `<rom-home>/tools/<agent-id>/<version>/<platform-target>/<cmd...>`.
//! Every download is verified against the manifest SHA-256 *before* anything is
//! written, staged under the agent directory, then renamed into place, so a
//! partially written or tampered binary is never activated.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::error::{ProviderError, ProviderResult};

/// Streaming chunk size used while hashing files (64 KiB).
const HASH_CHUNK_BYTES: usize = 64 * 1024;

/// Download timeout for one registry artifact.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

/// Directory (under the Romulus home) that holds every managed agent.
pub const TOOLS_DIR_NAME: &str = "tools";

/// Layout of one managed agent install rooted at `<rom-home>/tools`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedInstallLayout {
    tools_dir: PathBuf,
    agent_id: String,
    version: String,
    platform_target: String,
}

impl ManagedInstallLayout {
    /// Builds a layout for `agent_id` at `version` rooted at `rom_home/tools`.
    pub fn new(rom_home: &Path, agent_id: &str, version: &str) -> ProviderResult<Self> {
        Ok(Self {
            tools_dir: rom_home.join(TOOLS_DIR_NAME),
            agent_id: normalize_segment(agent_id, "agent id")?,
            version: normalize_segment(version, "version")?,
            platform_target: platform_target().to_string(),
        })
    }

    /// Root directory holding every managed agent.
    pub fn tools_dir(&self) -> &Path {
        &self.tools_dir
    }

    /// Registry agent identifier, already validated as a single path segment.
    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    /// Installed version, already validated as a single path segment.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Canonical ACP Registry platform target for this host.
    pub fn platform_target(&self) -> &str {
        &self.platform_target
    }

    /// `<tools>/<agent-id>/<version>`: the unit that uninstall removes.
    pub fn version_root(&self) -> PathBuf {
        self.tools_dir.join(&self.agent_id).join(&self.version)
    }

    /// `<tools>/<agent-id>/<version>/<platform-target>`: the binary root.
    pub fn install_root(&self) -> PathBuf {
        self.version_root().join(&self.platform_target)
    }

    /// Staging area used before an artifact is atomically activated.
    pub fn staging_root(&self) -> PathBuf {
        self.tools_dir
            .join(&self.agent_id)
            .join(format!(".staging-{}", self.version))
    }

    /// Resolves registry `cmd` segments inside the install root.
    ///
    /// Every segment must be a plain name, so a registry entry can never escape
    /// the managed tree.
    pub fn executable_path(&self, command_segments: &[String]) -> ProviderResult<PathBuf> {
        resolve_segments(&self.install_root(), command_segments)
    }

    /// Resolves registry `cmd` segments inside the staging root.
    pub fn staging_path(&self, command_segments: &[String]) -> ProviderResult<PathBuf> {
        resolve_segments(&self.staging_root(), command_segments)
    }
}

/// Detects the canonical ACP Registry platform target for this host.
pub fn platform_target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", _) => "windows-x86_64",
        ("macos", "aarch64") => "darwin-aarch64",
        ("macos", _) => "darwin-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("linux", "arm") => "linux-armv7",
        (_, _) => "linux-x86_64",
    }
}

fn resolve_segments(root: &Path, command_segments: &[String]) -> ProviderResult<PathBuf> {
    if command_segments.is_empty() {
        return Err(ProviderError::InvalidRequest(
            "ACP registry command has no segments".to_string(),
        ));
    }
    let mut path = root.to_path_buf();
    for segment in command_segments {
        path.push(normalize_segment(segment, "command segment")?);
    }
    Ok(path)
}

fn normalize_segment(segment: &str, label: &str) -> ProviderResult<String> {
    let escaped = segment.contains(['/', '\\']) || segment.contains("..");
    if segment.is_empty() || segment == "." || escaped {
        return Err(ProviderError::InvalidRequest(format!(
            "unsafe managed install {label}: {segment:?}"
        )));
    }
    Ok(segment.to_string())
}

/// Lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Lowercase hex SHA-256 digest of a file, streamed in chunks.
pub fn sha256_file_hex(path: &Path) -> ProviderResult<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; HASH_CHUNK_BYTES];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn normalize_expected_digest(expected_hex: &str) -> ProviderResult<String> {
    let normalized = expected_hex.trim().to_ascii_lowercase();
    if normalized.len() != 64 || !normalized.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ProviderError::InvalidRequest(format!(
            "expected SHA-256 digest must be 64 hex characters, got {expected_hex:?}"
        )));
    }
    Ok(normalized)
}

/// Verifies in-memory artifact bytes against an expected SHA-256 digest.
pub fn verify_bytes_sha256(artifact: &str, bytes: &[u8], expected_hex: &str) -> ProviderResult<()> {
    let expected = normalize_expected_digest(expected_hex)?;
    let actual = sha256_hex(bytes);
    if actual != expected {
        return Err(ProviderError::ChecksumMismatch {
            artifact: artifact.to_string(),
            expected,
            actual,
        });
    }
    Ok(())
}

/// Verifies a file's SHA-256 digest matches `expected_hex` (case-insensitive).
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> ProviderResult<()> {
    let expected = normalize_expected_digest(expected_hex)?;
    let actual = sha256_file_hex(path)?;
    if actual != expected {
        return Err(ProviderError::ChecksumMismatch {
            artifact: path.display().to_string(),
            expected,
            actual,
        });
    }
    Ok(())
}

/// Atomically activates a staged artifact by renaming it into place.
pub fn activate_staged(staged: &Path, target: &Path) -> ProviderResult<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if target.exists() {
        std::fs::remove_file(target)?;
    }
    std::fs::rename(staged, target)?;
    Ok(())
}

/// Verifies, stages, and atomically installs one artifact for a managed agent.
///
/// The digest is checked before a single byte reaches the install tree, so a
/// tampered download leaves the previously installed version untouched.
pub fn install_bytes(
    layout: &ManagedInstallLayout,
    command_segments: &[String],
    bytes: &[u8],
    expected_sha256: &str,
) -> ProviderResult<PathBuf> {
    let target = layout.executable_path(command_segments)?;
    verify_bytes_sha256(&target.display().to_string(), bytes, expected_sha256)?;
    let staged = layout.staging_path(command_segments)?;
    if let Some(parent) = staged.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&staged, bytes)?;
    verify_file_sha256(&staged, expected_sha256)?;
    activate_staged(&staged, &target)?;
    Ok(target)
}

/// Downloads one registry artifact over HTTPS and installs it after verification.
pub async fn download_and_install(
    layout: &ManagedInstallLayout,
    url: &str,
    command_segments: &[String],
    expected_sha256: &str,
) -> ProviderResult<PathBuf> {
    if !url.starts_with("https://") {
        return Err(ProviderError::InvalidRequest(format!(
            "ACP registry artifact URL must use https: {url}"
        )));
    }
    let client = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .build()?;
    let response = client.get(url).send().await?;
    if !response.status().is_success() {
        return Err(ProviderError::Process {
            provider: "acp-registry".to_string(),
            message: format!("download of {url} returned HTTP {}", response.status()),
        });
    }
    let bytes = response.bytes().await?;
    install_bytes(layout, command_segments, &bytes, expected_sha256)
}

/// Removes one managed agent version tree, leaving other versions intact.
pub fn uninstall_version(layout: &ManagedInstallLayout) -> ProviderResult<()> {
    let version_root = layout.version_root();
    let expected_parent = layout.tools_dir().join(&layout.agent_id);
    if version_root.parent() != Some(expected_parent.as_path()) {
        return Err(ProviderError::InvalidRequest(format!(
            "refusing to uninstall outside the managed tools tree: {}",
            version_root.display()
        )));
    }
    if version_root.exists() {
        std::fs::remove_dir_all(&version_root)?;
    }
    let staging_root = layout.staging_root();
    if staging_root.exists() {
        std::fs::remove_dir_all(&staging_root)?;
    }
    // Drop the agent directory itself once the last version is gone.
    if expected_parent.exists()
        && std::fs::read_dir(&expected_parent)?.next().is_none()
        && let Err(error) = std::fs::remove_dir(&expected_parent)
    {
        tracing::debug!(
            target: "rom_providers::acp",
            "failed to prune the empty agent directory {}: {error}",
            expected_parent.display()
        );
    }
    Ok(())
}
