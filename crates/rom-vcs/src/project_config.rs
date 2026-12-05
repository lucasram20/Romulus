//! `rom.json` with `t3.json` fallback: the checked-in project file and its settings.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::ProjectConfigError;

/// The current project file name.
pub const ROM_PROJECT_FILE_NAME: &str = "rom.json";
/// The name Milestone 1 used; still read when `rom.json` is absent.
pub const LEGACY_T3_PROJECT_FILE_NAME: &str = "t3.json";
/// The `$schema` value Romulus documents for `rom.json`.
pub const ROM_PROJECT_FILE_SCHEMA_URL: &str =
    "https://raw.githubusercontent.com/lucasram20/Romulus/main/rom.json";
/// Longest accepted path in the project file.
pub const PROJECT_FILE_PATH_MAX_LENGTH: usize = 512;
/// Longest accepted command in the project file.
pub const PROJECT_FILE_COMMAND_MAX_LENGTH: usize = 4096;
/// Most scripts one project file may declare.
pub const PROJECT_FILE_MAX_SCRIPTS: usize = 50;

/// Where new threads start for a repository.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThreadEnvMode {
    /// The project checkout itself.
    #[default]
    Local,
    /// A fresh Git worktree per thread.
    Worktree,
}

/// How a new worktree populates Git submodules.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorktreeSubmodules {
    /// Initialize nested submodules too.
    #[default]
    Recursive,
    /// Initialize only the submodules this repository declares.
    TopLevel,
    /// Leave every submodule empty for a setup script.
    None,
}

/// The icon a script shows in the scripts menu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectScriptIcon {
    #[default]
    Play,
    Test,
    Lint,
    Configure,
    Build,
    Debug,
}

/// One script a project shares with everyone who opens it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectScript {
    pub name: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<ProjectScriptIcon>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_on_worktree_create: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_on_settle: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_on_settle: Option<bool>,
    /// `async` is a keyword, so the field keeps a Rust-safe name.
    #[serde(rename = "async", default, skip_serializing_if = "Option::is_none")]
    pub asynchronous: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_open_preview: Option<bool>,
}

impl ProjectScript {
    /// The icon to render, defaulting to `play`.
    pub fn icon_or_default(&self) -> ProjectScriptIcon {
        self.icon.unwrap_or_default()
    }

    /// Whether the agent starts while this script still runs; true unless set otherwise.
    pub fn is_async(&self) -> bool {
        self.asynchronous.unwrap_or(true)
    }
}

/// Commands the project runs to lay out and tear down a thread's folder itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeLayout {
    pub create: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove: Option<String>,
}

/// The decoded `rom.json` document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFile {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thread_env_mode: Option<ThreadEnvMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_submodules: Option<WorktreeSubmodules>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_repositories: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_layout: Option<WorktreeLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_sparse_patterns_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scripts: Option<Vec<ProjectScript>>,
}

impl ProjectFile {
    /// Decodes and validates a project file, trimming every string the way the
    /// Effect schemas in `packages/contracts/src/romProjectFile.ts` do.
    pub fn from_json_str(contents: &str, path: &Path) -> Result<Self, ProjectConfigError> {
        let mut parsed: Self =
            serde_json::from_str(contents).map_err(|source| ProjectConfigError::Json {
                path: path.to_path_buf(),
                source,
            })?;
        parsed.normalize(path)?;
        Ok(parsed)
    }

    /// Encodes the document back to JSON, for schema round-trip checks.
    pub fn to_json_string(&self) -> Result<String, ProjectConfigError> {
        serde_json::to_string_pretty(self).map_err(|source| ProjectConfigError::Json {
            path: PathBuf::from(ROM_PROJECT_FILE_NAME),
            source,
        })
    }

    /// The scripts this project declares.
    pub fn scripts(&self) -> &[ProjectScript] {
        self.scripts.as_deref().unwrap_or_default()
    }

    /// Repositories inside the project folder Romulus should leave out.
    pub fn ignored_repositories(&self) -> &[String] {
        self.ignore_repositories.as_deref().unwrap_or_default()
    }

    /// The scripts that run right after a worktree is created, in declaration order.
    pub fn worktree_create_scripts(&self) -> Vec<&ProjectScript> {
        self.scripts()
            .iter()
            .filter(|script| script.run_on_worktree_create == Some(true))
            .collect()
    }

    fn normalize(&mut self, path: &Path) -> Result<(), ProjectConfigError> {
        if let Some(value) = self.schema.as_mut() {
            trim_optional(path, "schema", value)?;
        }
        if let Some(value) = self.icon_path.as_mut() {
            trim_required(path, "iconPath", value, Some(PROJECT_FILE_PATH_MAX_LENGTH))?;
        }
        if let Some(value) = self.worktree_sparse_patterns_path.as_mut() {
            trim_required(
                path,
                "worktreeSparsePatternsPath",
                value,
                Some(PROJECT_FILE_PATH_MAX_LENGTH),
            )?;
        }
        if let Some(repositories) = self.ignore_repositories.as_mut() {
            for repository in repositories.iter_mut() {
                *repository = repository.trim().to_owned();
                if repository.is_empty() {
                    return Err(ProjectConfigError::Invalid {
                        path: path.to_path_buf(),
                        field: "ignoreRepositories",
                        reason: "every entry must be a non-empty path".to_owned(),
                    });
                }
            }
        }
        if let Some(layout) = self.worktree_layout.as_mut() {
            trim_required(
                path,
                "worktreeLayout.create",
                &mut layout.create,
                Some(PROJECT_FILE_COMMAND_MAX_LENGTH),
            )?;
            if let Some(remove) = layout.remove.as_mut() {
                trim_required(
                    path,
                    "worktreeLayout.remove",
                    remove,
                    Some(PROJECT_FILE_COMMAND_MAX_LENGTH),
                )?;
            }
        }
        if let Some(scripts) = self.scripts.as_mut() {
            if scripts.len() > PROJECT_FILE_MAX_SCRIPTS {
                return Err(ProjectConfigError::Invalid {
                    path: path.to_path_buf(),
                    field: "scripts",
                    reason: format!("at most {PROJECT_FILE_MAX_SCRIPTS} scripts are allowed"),
                });
            }
            for script in scripts.iter_mut() {
                trim_required(path, "scripts[].name", &mut script.name, None)?;
                trim_required(
                    path,
                    "scripts[].command",
                    &mut script.command,
                    Some(PROJECT_FILE_COMMAND_MAX_LENGTH),
                )?;
                if let Some(url) = script.preview_url.as_mut() {
                    trim_optional(path, "scripts[].previewUrl", url)?;
                }
            }
        }
        Ok(())
    }
}

fn trim_required(
    path: &Path,
    field: &'static str,
    value: &mut String,
    max_length: Option<usize>,
) -> Result<(), ProjectConfigError> {
    *value = value.trim().to_owned();
    if value.is_empty() {
        return Err(ProjectConfigError::Invalid {
            path: path.to_path_buf(),
            field,
            reason: "it must not be empty".to_owned(),
        });
    }
    if let Some(max_length) = max_length
        && value.len() > max_length
    {
        return Err(ProjectConfigError::Invalid {
            path: path.to_path_buf(),
            field,
            reason: format!("it must be at most {max_length} bytes long"),
        });
    }
    Ok(())
}

fn trim_optional(
    path: &Path,
    field: &'static str,
    value: &mut String,
) -> Result<(), ProjectConfigError> {
    let trimmed = value.trim().to_owned();
    if trimmed.is_empty() {
        return Err(ProjectConfigError::Invalid {
            path: path.to_path_buf(),
            field,
            reason: "it must not be empty".to_owned(),
        });
    }
    *value = trimmed;
    Ok(())
}

/// Which file the settings came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProjectFileSource {
    /// `rom.json`.
    RomJson,
    /// The legacy `t3.json`, read only when `rom.json` is absent.
    T3Json,
    /// Neither file exists.
    #[default]
    None,
}

impl ProjectFileSource {
    /// The file name behind this source.
    pub fn file_name(self) -> Option<&'static str> {
        match self {
            Self::RomJson => Some(ROM_PROJECT_FILE_NAME),
            Self::T3Json => Some(LEGACY_T3_PROJECT_FILE_NAME),
            Self::None => None,
        }
    }
}

/// The project file a repository carries, and why it may be unusable.
///
/// Deliberately not `Clone`: [`ProjectConfigError`] carries the `io` or `serde_json` error that
/// caused it, and those are not cloneable. Read [`LoadedProjectFile::file`] for the settings.
#[derive(Debug, Default)]
pub struct LoadedProjectFile {
    pub path: Option<PathBuf>,
    pub source: ProjectFileSource,
    pub file: Option<ProjectFile>,
    pub error: Option<ProjectConfigError>,
}

impl LoadedProjectFile {
    /// The scripts, empty when the file is absent or unusable.
    pub fn scripts(&self) -> &[ProjectScript] {
        self.file
            .as_ref()
            .map(ProjectFile::scripts)
            .unwrap_or_default()
    }

    /// The project's own worktree layout commands, when it declares them.
    pub fn worktree_layout(&self) -> Option<&WorktreeLayout> {
        self.file.as_ref()?.worktree_layout.as_ref()
    }
}

/// Reads `rom.json`, falling back to `t3.json` only when `rom.json` is absent.
///
/// An unusable `rom.json` stays authoritative: it is reported as an error instead of
/// silently falling back, so a broken project file is visible rather than supplanted.
pub async fn load_project_file(root: &Path) -> LoadedProjectFile {
    for (name, source) in [
        (ROM_PROJECT_FILE_NAME, ProjectFileSource::RomJson),
        (LEGACY_T3_PROJECT_FILE_NAME, ProjectFileSource::T3Json),
    ] {
        let path = root.join(name);
        let contents = match tokio::fs::read_to_string(&path).await {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return LoadedProjectFile {
                    path: Some(path.clone()),
                    source,
                    file: None,
                    error: Some(ProjectConfigError::Read {
                        path,
                        source: error,
                    }),
                };
            }
        };
        return match ProjectFile::from_json_str(&contents, &path) {
            Ok(file) => LoadedProjectFile {
                path: Some(path),
                source,
                file: Some(file),
                error: None,
            },
            Err(error) => LoadedProjectFile {
                path: Some(path),
                source,
                file: None,
                error: Some(error),
            },
        };
    }
    LoadedProjectFile::default()
}

/// Settings the project file can supply, resolved against Romulus's own defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedProjectSettings {
    pub default_thread_env_mode: ThreadEnvMode,
    pub worktree_submodules: WorktreeSubmodules,
}

impl Default for ResolvedProjectSettings {
    fn default() -> Self {
        Self {
            default_thread_env_mode: ThreadEnvMode::Local,
            worktree_submodules: WorktreeSubmodules::Recursive,
        }
    }
}

impl ResolvedProjectSettings {
    /// Applies the project file over the built-in defaults.
    pub fn resolve(file: Option<&ProjectFile>) -> Self {
        let defaults = Self::default();
        match file {
            Some(file) => Self {
                default_thread_env_mode: file
                    .default_thread_env_mode
                    .unwrap_or(defaults.default_thread_env_mode),
                worktree_submodules: file
                    .worktree_submodules
                    .unwrap_or(defaults.worktree_submodules),
            },
            None => defaults,
        }
    }
}
