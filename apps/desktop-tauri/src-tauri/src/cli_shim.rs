//! Native `rom` CLI shim installer and PATH registration (Track 4A — zero Node.js).

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::state::DesktopState;

/// Ownership marker embedded in every Romulus-managed CLI shim (`rom` and `rom.cmd`).
pub const CLI_SHIM_MARKER: &str = "# romulus-cli-shim";

/// Milestone 1 ownership marker recognized so in-place upgrades cleanly refresh legacy shims.
const LEGACY_CLI_SHIM_MARKER: &str = "Written by Romulus: runs the desktop app's bundled rom CLI.";

/// Upper bound on file size inspected when checking shim ownership (avoids reading unrelated binaries).
pub const MAX_SHIM_INSPECT_BYTES: u64 = 16 * 1024;

/// Shell PATH setup hint matching `DesktopCliCommandStateSchema.pathSetup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCliPathSetup {
    pub file: String,
    pub added: bool,
}

/// CLI command installation state matching `DesktopCliCommandStateSchema` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCliCommandState {
    pub supported: bool,
    pub installed_path: Option<String>,
    pub on_path: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadowed_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_setup: Option<DesktopCliPathSetup>,
    pub launcher_path: Option<String>,
}

/// Target platform format for generating a native `rom` CLI shim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShimPlatform {
    Posix,
    Windows,
}

impl ShimPlatform {
    /// Active compilation target platform.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Posix
        }
    }

    /// Shim filename for this platform (`rom` on POSIX, `rom.cmd` on Windows).
    #[must_use]
    pub const fn shim_filename(self) -> &'static str {
        match self {
            Self::Posix => "rom",
            Self::Windows => "rom.cmd",
        }
    }

    /// Candidate command names checked when detecting shadowing on `PATH`.
    #[must_use]
    pub const fn path_probe_names(self) -> &'static [&'static str] {
        match self {
            Self::Posix => &["rom"],
            Self::Windows => &["rom.cmd", "rom.exe", "rom.bat"],
        }
    }
}

/// Returns `true` when `content` carries the Romulus CLI shim ownership marker.
#[must_use]
pub fn is_managed_shim_content(content: &str) -> bool {
    content.contains(CLI_SHIM_MARKER) || content.contains(LEGACY_CLI_SHIM_MARKER)
}

/// Safely checks whether `path` is a small regular file owned by Romulus.
///
/// Never reads files larger than [`MAX_SHIM_INSPECT_BYTES`] so unrelated native binaries are never loaded.
#[must_use]
pub fn is_managed_shim_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > MAX_SHIM_INSPECT_BYTES {
        return false;
    }
    let Ok(content) = std::fs::read_to_string(path) else {
        return false;
    };
    is_managed_shim_content(&content)
}

/// Renders a zero-Node.js native `rom` CLI shim script for `platform`.
pub fn render_cli_shim(
    platform: ShimPlatform,
    target_binary: &Path,
    rom_home: &Path,
) -> DesktopResult<String> {
    let target = validate_shim_path(target_binary, "target CLI binary")?;
    let home = validate_shim_path(rom_home, "ROM_HOME directory")?;

    match platform {
        ShimPlatform::Posix => {
            let quoted_home = posix_shell_quote(home);
            let quoted_target = posix_shell_quote(target);
            Ok(format!(
                "#!/bin/sh\n\
                 {CLI_SHIM_MARKER}\n\
                 home={quoted_home}\n\
                 export ROM_HOME=\"${{ROM_HOME:-${{T3CODE_HOME:-$home}}}}\"\n\
                 export T3CODE_HOME=\"${{T3CODE_HOME:-$ROM_HOME}}\"\n\
                 target={quoted_target}\n\
                 if [ ! -x \"$target\" ]; then\n\
                   echo \"Romulus has moved or been removed. Open the app once to update this command.\" >&2\n\
                   exit 127\n\
                 fi\n\
                 exec \"$target\" \"$@\"\n"
            ))
        }
        ShimPlatform::Windows => {
            if target.contains('"') || home.contains('"') {
                return Err(DesktopError::InvalidInput(
                    "Windows shim paths must not contain double quotes".to_owned(),
                ));
            }
            let escaped_home = windows_cmd_escape(home);
            let escaped_target = windows_cmd_escape(target);
            Ok(format!(
                "@echo off\r\n\
                 rem {CLI_SHIM_MARKER}\r\n\
                 setlocal EnableExtensions DisableDelayedExpansion\r\n\
                 if not defined ROM_HOME if not defined T3CODE_HOME set \"ROM_HOME={escaped_home}\"\r\n\
                 if not defined T3CODE_HOME set \"T3CODE_HOME=%ROM_HOME%\"\r\n\
                 if exist \"{escaped_target}\" goto run\r\n\
                 echo Romulus has moved or been removed. Open the app once to update this command. 1>&2\r\n\
                 exit /b 127\r\n\
                 :run\r\n\
                 \"{escaped_target}\" %*\r\n\
                 exit /b %ERRORLEVEL%\r\n"
            ))
        }
    }
}

fn validate_shim_path<'a>(path: &'a Path, label: &str) -> DesktopResult<&'a str> {
    let text = path
        .to_str()
        .ok_or_else(|| DesktopError::InvalidInput(format!("{label} path is not valid UTF-8")))?;
    if text.trim().is_empty() || text.chars().any(|ch| matches!(ch, '\0' | '\r' | '\n')) {
        return Err(DesktopError::InvalidInput(format!(
            "{label} path must be non-empty and must not contain control newlines"
        )));
    }
    Ok(text)
}

fn posix_shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn windows_cmd_escape(value: &str) -> String {
    value.replace('%', "%%")
}

/// Configuration for [`CliShimManager`], allowing deterministic isolated operation in temp dirs.
#[derive(Debug, Clone)]
pub struct CliShimConfig {
    pub platform: ShimPlatform,
    pub bin_dir: PathBuf,
    pub launcher_dir: PathBuf,
    pub rom_home: PathBuf,
    pub target_binary: PathBuf,
    pub path_entries: Vec<PathBuf>,
    pub shell_rc_file: Option<PathBuf>,
}

/// Cross-platform native `rom` CLI shim installer with strict ownership protection.
#[derive(Debug, Clone)]
pub struct CliShimManager {
    config: CliShimConfig,
}

impl CliShimManager {
    /// Creates a manager with explicit directories and environment snapshot (never touches real HOME/PATH).
    #[must_use]
    pub const fn new(config: CliShimConfig) -> Self {
        Self { config }
    }

    /// Builds a desktop manager rooted at `state_dir`, discovering the bundled native `rom` binary.
    #[must_use]
    pub fn for_desktop(state_dir: &Path) -> Self {
        let platform = ShimPlatform::current();
        let rom_home = state_dir
            .parent()
            .map_or_else(|| state_dir.to_path_buf(), Path::to_path_buf);
        let launcher_dir = rom_home.join("bin");
        let bin_dir = match platform {
            ShimPlatform::Windows => launcher_dir.clone(),
            ShimPlatform::Posix => dirs::home_dir()
                .map(|home| home.join(".local").join("bin"))
                .unwrap_or_else(|| launcher_dir.clone()),
        };
        let target_binary = resolve_native_cli_binary(platform);
        let path_entries = std::env::var_os("PATH")
            .map(|raw| std::env::split_paths(&raw).collect())
            .unwrap_or_default();
        let shell_rc_file = detect_shell_rc_file(platform);

        Self::new(CliShimConfig {
            platform,
            bin_dir,
            launcher_dir,
            rom_home,
            target_binary,
            path_entries,
            shell_rc_file,
        })
    }

    /// Primary shim path (`<bin_dir>/rom` or `<bin_dir>/rom.cmd`).
    #[must_use]
    pub fn shim_path(&self) -> PathBuf {
        self.config
            .bin_dir
            .join(self.config.platform.shim_filename())
    }

    /// Bundled launcher shim path (`<launcher_dir>/rom` or `<launcher_dir>/rom.cmd`).
    #[must_use]
    pub fn launcher_path(&self) -> PathBuf {
        self.config
            .launcher_dir
            .join(self.config.platform.shim_filename())
    }

    /// Inspects installation status, `PATH` visibility, shadowing, and shell startup setup.
    pub fn get_state(&self) -> DesktopResult<DesktopCliCommandState> {
        let shim_path = self.shim_path();
        let launcher_path = self.launcher_path();

        let installed = is_managed_shim_file(&shim_path);
        let installed_path = installed.then(|| shim_path.to_string_lossy().into_owned());
        let launcher_present = is_managed_shim_file(&launcher_path);
        let launcher_str = launcher_present.then(|| launcher_path.to_string_lossy().into_owned());

        let shadowed_by = self.find_shadowing_binary(&shim_path);
        let dir_on_path = self.is_dir_on_path(&self.config.bin_dir);
        let on_path = installed && dir_on_path && shadowed_by.is_none();

        let path_setup = if installed
            && !on_path
            && shadowed_by.is_none()
            && let Some(rc_file) = self.config.shell_rc_file.as_deref()
        {
            let export_line = self.shell_export_line()?;
            let added = file_contains_line(rc_file, &export_line);
            Some(DesktopCliPathSetup {
                file: rc_file.to_string_lossy().into_owned(),
                added,
            })
        } else {
            None
        };

        Ok(DesktopCliCommandState {
            supported: true,
            installed_path,
            on_path,
            shadowed_by,
            path_setup,
            launcher_path: launcher_str,
        })
    }

    /// Installs or updates the native `rom` CLI shim atomically.
    ///
    /// Refuses with [`DesktopError::Forbidden`] if an unrelated file already occupies the target path.
    pub fn install(&self) -> DesktopResult<DesktopCliCommandState> {
        let content = render_cli_shim(
            self.config.platform,
            &self.config.target_binary,
            &self.config.rom_home,
        )?;

        let shim_path = self.shim_path();
        let launcher_path = self.launcher_path();

        write_managed_shim(&launcher_path, &content)?;
        if shim_path != launcher_path {
            write_managed_shim(&shim_path, &content)?;
        }

        self.get_state()
    }

    /// Uninstalls the managed `rom` CLI shim.
    ///
    /// Refuses with [`DesktopError::Forbidden`] if an unrelated file occupies the target path.
    pub fn uninstall(&self) -> DesktopResult<DesktopCliCommandState> {
        let shim_path = self.shim_path();
        let launcher_path = self.launcher_path();

        remove_managed_shim(&shim_path)?;
        if launcher_path != shim_path {
            remove_managed_shim(&launcher_path)?;
        }

        self.get_state()
    }

    /// Appends the shim directory to the configured shell startup file idempotently.
    pub fn add_to_path(&self) -> DesktopResult<DesktopCliCommandState> {
        let shim_path = self.shim_path();
        if !is_managed_shim_file(&shim_path) {
            return Err(DesktopError::InvalidInput(
                "install the `rom` CLI command before adding it to PATH".to_owned(),
            ));
        }

        if let Some(shadow) = self.find_shadowing_binary(&shim_path) {
            return Err(DesktopError::Forbidden(format!(
                "another `rom` executable at `{shadow}` takes precedence on PATH; leaving shell configuration unchanged"
            )));
        }

        let rc_file = self.config.shell_rc_file.as_deref().ok_or_else(|| {
            DesktopError::Unavailable(
                "could not determine shell startup file for automatic PATH registration".to_owned(),
            )
        })?;

        let export_line = self.shell_export_line()?;
        if !self.is_dir_on_path(&self.config.bin_dir) && !file_contains_line(rc_file, &export_line)
        {
            if let Some(parent) = rc_file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut file = OpenOptions::new().create(true).append(true).open(rc_file)?;
            writeln!(file, "\n# Added by Romulus\n{export_line}")?;
            file.sync_all()?;
        }

        self.get_state()
    }

    fn shell_export_line(&self) -> DesktopResult<String> {
        let dir = validate_shim_path(&self.config.bin_dir, "CLI bin directory")?;
        if self.config.platform == ShimPlatform::Windows {
            return Ok(format!("set \"PATH={dir};%PATH%\""));
        }
        let escaped = dir.replace('"', "\\\"");
        Ok(format!("export PATH=\"{escaped}:$PATH\""))
    }

    fn is_dir_on_path(&self, dir: &Path) -> bool {
        self.config
            .path_entries
            .iter()
            .any(|entry| same_directory_path(entry, dir, self.config.platform))
    }

    fn find_shadowing_binary(&self, our_shim: &Path) -> Option<String> {
        for dir in &self.config.path_entries {
            for candidate_name in self.config.platform.path_probe_names() {
                let candidate = dir.join(candidate_name);
                if !candidate.is_file() {
                    continue;
                }
                if same_file_path(&candidate, our_shim, self.config.platform) {
                    return None;
                }
                if is_managed_shim_file(&candidate) {
                    return None;
                }
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
        None
    }
}

fn write_managed_shim(path: &Path, content: &str) -> DesktopResult<()> {
    if std::fs::symlink_metadata(path).is_ok() && !is_managed_shim_file(path) {
        return Err(DesktopError::Forbidden(format!(
            "refusing to overwrite unmanaged executable at `{}`",
            path.display()
        )));
    }

    let parent = path.parent().ok_or_else(|| {
        DesktopError::InvalidInput(format!(
            "shim path has no parent directory: {}",
            path.display()
        ))
    })?;
    std::fs::create_dir_all(parent)?;

    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("rom");
    let temp_path = parent.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4().simple()
    ));

    let write_result = (|| -> std::io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o755);
        }
        let mut file = options.open(&temp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(error) = write_result.and_then(|()| std::fs::rename(&temp_path, path)) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(DesktopError::Io(error));
    }
    Ok(())
}

fn remove_managed_shim(path: &Path) -> DesktopResult<()> {
    if std::fs::symlink_metadata(path).is_err() {
        return Ok(());
    }
    if !is_managed_shim_file(path) {
        return Err(DesktopError::Forbidden(format!(
            "refusing to remove unmanaged executable at `{}`",
            path.display()
        )));
    }
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(DesktopError::Io(error)),
    }
}

fn file_contains_line(path: &Path, expected_line: &str) -> bool {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return false;
    };
    contents.lines().any(|line| line.trim() == expected_line)
}

fn same_directory_path(left: &Path, right: &Path, platform: ShimPlatform) -> bool {
    let left_canon = dunce::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right_canon = dunce::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    let left_str = left_canon
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_owned();
    let right_str = right_canon
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_owned();
    match platform {
        ShimPlatform::Windows => left_str.eq_ignore_ascii_case(&right_str),
        ShimPlatform::Posix => left_str == right_str,
    }
}

fn same_file_path(left: &Path, right: &Path, platform: ShimPlatform) -> bool {
    same_directory_path(left, right, platform)
}

fn resolve_native_cli_binary(platform: ShimPlatform) -> PathBuf {
    let cli_name = match platform {
        ShimPlatform::Windows => "rom.exe",
        ShimPlatform::Posix => "rom",
    };
    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(dir) = current_exe.parent() {
            let sibling = dir.join(cli_name);
            if sibling.is_file() {
                return sibling;
            }
        }
        return current_exe;
    }
    PathBuf::from(cli_name)
}

fn detect_shell_rc_file(platform: ShimPlatform) -> Option<PathBuf> {
    if platform == ShimPlatform::Windows {
        return None;
    }
    let home = dirs::home_dir()?;
    let shell = std::env::var("SHELL").unwrap_or_default();
    let shell_name = Path::new(&shell)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let file = match shell_name {
        "zsh" => std::env::var_os("ZDOTDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.clone())
            .join(".zshrc"),
        "bash" => {
            if cfg!(target_os = "macos") {
                home.join(".bash_profile")
            } else {
                home.join(".bashrc")
            }
        }
        "fish" => std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("fish")
            .join("config.fish"),
        _ => home.join(".profile"),
    };
    Some(file)
}

/// Returns the current `rom` CLI shim installation and PATH status.
#[tauri::command]
pub fn desktop_cli_command_get_state(
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<DesktopCliCommandState> {
    CliShimManager::for_desktop(state.state_dir()).get_state()
}

/// Installs or updates the native `rom` CLI shim (refusing to overwrite unrelated binaries).
#[tauri::command]
pub fn desktop_cli_command_install(
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<DesktopCliCommandState> {
    CliShimManager::for_desktop(state.state_dir()).install()
}

/// Removes the Romulus-managed `rom` CLI shim (refusing to delete unrelated binaries).
#[tauri::command]
pub fn desktop_cli_command_uninstall(
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<DesktopCliCommandState> {
    CliShimManager::for_desktop(state.state_dir()).uninstall()
}

/// Registers the installed `rom` CLI shim directory in the user's shell PATH startup file.
#[tauri::command]
pub fn desktop_cli_command_add_to_path(
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<DesktopCliCommandState> {
    CliShimManager::for_desktop(state.state_dir()).add_to_path()
}
