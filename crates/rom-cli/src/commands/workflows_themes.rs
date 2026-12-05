//! `rom workflow` (`list`, `validate`, `runs`) and `rom theme` (`list`) commands.

use std::io::Read as _;

use anyhow::{Context, Result};
use rom_runtime::workflows::{WorkflowDefinition, WorkflowService, validate_workflow_dag};
use serde_json::{Value, json};

use crate::cli::{ThemeArgs, ThemeCommand, WorkflowArgs, WorkflowCommand};
use crate::context::ResolvedCliConfig;
use crate::output::CommandOutput;

/// Built-in Romulus theme palette identifiers matching `packages/shared/src/themePalettes.ts`.
const BUILT_IN_THEMES: [&str; 5] = ["t3-chat", "grove", "ocean", "ember", "iris"];

/// Built-in appearance modes.
const APPEARANCE_MODES: [&str; 3] = ["system", "light", "dark"];

/// Executes `rom workflow ...`.
pub fn run_workflow(config: &ResolvedCliConfig, args: WorkflowArgs) -> Result<CommandOutput> {
    match args.command {
        WorkflowCommand::List => workflow_list(config),
        WorkflowCommand::Validate { file } => workflow_validate(&file),
        WorkflowCommand::Runs { workflow } => workflow_runs(config, workflow.as_deref()),
    }
}

/// Executes `rom theme ...`.
pub fn run_theme(config: &ResolvedCliConfig, args: ThemeArgs) -> Result<CommandOutput> {
    match args.command {
        ThemeCommand::List => theme_list(config),
    }
}

fn open_workflows(config: &ResolvedCliConfig) -> Result<WorkflowService> {
    WorkflowService::open(config.state_dir.join("workflows"))
        .context("failed to open workflow store")
}

fn workflow_list(config: &ResolvedCliConfig) -> Result<CommandOutput> {
    let service = open_workflows(config)?;
    let definitions = service.list_definitions();

    let text = if definitions.is_empty() {
        "No workflow definitions registered.".to_owned()
    } else {
        definitions
            .iter()
            .map(|def| {
                format!(
                    "{}  v{}  {}  steps={}  enabled={}",
                    def.id,
                    def.version,
                    def.name,
                    def.steps.len(),
                    def.enabled,
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    Ok(CommandOutput::with_json(
        text,
        json!({
            "count": definitions.len(),
            "workflows": definitions,
        }),
    ))
}

fn workflow_validate(file: &str) -> Result<CommandOutput> {
    let raw = if file == "-" {
        let mut buffer = String::new();
        std::io::stdin()
            .read_to_string(&mut buffer)
            .context("failed reading workflow JSON from stdin")?;
        buffer
    } else {
        std::fs::read_to_string(file)
            .with_context(|| format!("failed reading workflow file `{file}`"))?
    };

    let definition: WorkflowDefinition = serde_json::from_str(&raw)
        .with_context(|| format!("workflow file `{file}` is not valid WorkflowDefinition JSON"))?;
    let execution_order = validate_workflow_dag(&definition)
        .with_context(|| format!("workflow `{}` failed DAG validation", definition.id))?;

    let text = format!(
        "Workflow `{}` ({}) is valid ({} steps).\nExecution order: {}",
        definition.id,
        definition.name,
        definition.steps.len(),
        execution_order.join(" -> "),
    );

    Ok(CommandOutput::with_json(
        text,
        json!({
            "valid": true,
            "workflowId": definition.id,
            "name": definition.name,
            "version": definition.version,
            "stepCount": definition.steps.len(),
            "executionOrder": execution_order,
        }),
    ))
}

fn workflow_runs(config: &ResolvedCliConfig, workflow_id: Option<&str>) -> Result<CommandOutput> {
    let service = open_workflows(config)?;
    let runs = service.list_runs(workflow_id);

    let text = if runs.is_empty() {
        "No workflow runs recorded.".to_owned()
    } else {
        runs.iter()
            .map(|run| {
                format!(
                    "{}  {:?}  {}  v{}  created {}",
                    run.run_id, run.status, run.workflow_id, run.workflow_version, run.created_at,
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    Ok(CommandOutput::with_json(
        text,
        json!({
            "count": runs.len(),
            "runs": runs,
        }),
    ))
}

fn theme_list(config: &ResolvedCliConfig) -> Result<CommandOutput> {
    let custom_dir = config.state_dir.join("themes");
    let mut custom_themes: Vec<Value> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&custom_dir) {
        let mut paths: Vec<std::path::PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            })
            .collect();
        paths.sort();

        for path in paths {
            let id = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let parsed_name = std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                .and_then(|val| val.get("name").and_then(Value::as_str).map(str::to_owned));
            custom_themes.push(json!({
                "id": id,
                "name": parsed_name.unwrap_or_else(|| id.clone()),
                "path": path.display().to_string(),
            }));
        }
    }

    let mut lines = vec![
        format!("Built-in themes: {}", BUILT_IN_THEMES.join(", ")),
        format!("Appearance modes: {}", APPEARANCE_MODES.join(", ")),
    ];
    if custom_themes.is_empty() {
        lines.push("Custom themes: none".to_owned());
    } else {
        let ids: Vec<&str> = custom_themes
            .iter()
            .filter_map(|item| item.get("id").and_then(Value::as_str))
            .collect();
        lines.push(format!("Custom themes: {}", ids.join(", ")));
    }

    Ok(CommandOutput::with_json(
        lines.join("\n"),
        json!({
            "builtInThemes": BUILT_IN_THEMES,
            "appearanceModes": APPEARANCE_MODES,
            "customThemes": custom_themes,
        }),
    ))
}
