//! Complete `clap` v4 derive command tree for the standalone native `rom` CLI.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Native privacy-first Romulus CLI and local control plane (`rom`).
#[derive(Debug, Clone, Parser)]
#[command(
    name = "rom",
    version,
    about = "Run Romulus in this terminal or manage its local control plane (zero Node.js, zero telemetry).",
    propagate_version = false
)]
pub struct Cli {
    /// Interface IP or host to bind/probe (env: ROM_HOST, T3CODE_HOST; default: 127.0.0.1).
    #[arg(long, global = true)]
    pub host: Option<String>,

    /// TCP port to bind/probe (env: ROM_PORT, T3CODE_PORT; default: 3773).
    #[arg(long, global = true)]
    pub port: Option<u16>,

    /// Romulus home directory; runtime state lives under <home>/userdata (env: ROM_HOME, T3CODE_HOME).
    #[arg(long, alias = "base-dir", global = true)]
    pub home: Option<PathBuf>,

    /// Explicit state directory override (defaults to <home>/userdata).
    #[arg(long = "state-dir", global = true, hide = true)]
    pub state_dir: Option<PathBuf>,

    /// Built static Astro frontend directory (env: ROM_STATIC_DIR, T3CODE_STATIC_DIR).
    #[arg(long = "static-dir", global = true)]
    pub static_dir: Option<PathBuf>,

    /// Emit machine-readable JSON output instead of human-readable text.
    #[arg(long, global = true, default_value_t = false)]
    pub json: bool,

    /// Enable verbose diagnostic logging on stderr.
    #[arg(short, long, global = true, default_value_t = false)]
    pub verbose: bool,

    /// Server startup options used when running bare `rom` with no subcommand.
    #[command(flatten)]
    pub server: ServerArgs,

    /// Subcommand to execute (defaults to starting the local server when omitted).
    #[command(subcommand)]
    pub command: Option<Commands>,
}

/// Top-level `rom` subcommands matching the Milestone 1 CLI surface.
#[derive(Debug, Clone, Subcommand)]
pub enum Commands {
    /// Start the Romulus server in this terminal.
    Start(ServerArgs),

    /// Serve Romulus headlessly without launching a browser.
    Serve(ServerArgs),

    /// Manage local sessions and one-time pairing credentials.
    Auth(AuthArgs),

    /// Create a one-time pairing link with the token safely placed in the URL fragment.
    Pair(PairArgs),

    /// Inspect this environment's stable identity and linked peer environments.
    Environment(EnvironmentArgs),

    /// Bridge Romulus MCP tools over stdio (in-process or proxying to a running server).
    #[command(name = "acp-mcp-bridge")]
    AcpMcpBridge(AcpMcpBridgeArgs),

    /// Execute one Romulus MCP tool call and print its JSON result.
    #[command(name = "acp-mcp-call")]
    AcpMcpCall(AcpMcpCallArgs),

    /// Check the health of a local Romulus server and list reachable endpoints.
    Status(StatusArgs),

    /// Inspect local, LAN, and Tailscale reachability for connecting other devices.
    Up(UpArgs),

    /// List, create, or remove Romulus projects in local storage.
    Project(ProjectArgs),

    /// List, inspect, or search Romulus threads in local storage.
    Thread(ThreadArgs),

    /// List workflow definitions, validate workflow DAGs, or inspect workflow runs.
    Workflow(WorkflowArgs),

    /// List built-in and custom Romulus themes.
    Theme(ThemeArgs),

    /// Inspect local redacted NDJSON diagnostic traces (`server.trace.ndjson`).
    Trace(TraceArgs),

    /// Run strictly local health checks (SQLite schema, providers, git, LAN/Tailscale, privacy).
    Doctor(DoctorArgs),

    /// Inspect or validate local managed policy files.
    Policy(PolicyArgs),

    /// Inspect local provider CLIs and diagnostic paths for troubleshooting.
    Triage(TriageArgs),

    /// Inspect or configure the local preview browser runtime.
    Browser(BrowserArgs),

    /// Activate or open a workspace in the native Romulus desktop app.
    App(AppArgs),

    /// Manage the background Romulus service and run preflight checks.
    Service(ServiceArgs),

    /// Inspect native binary installation paths and PATH setup instructions.
    Install(InstallArgs),

    /// Remove Romulus CLI launcher registrations safely.
    Uninstall(UninstallArgs),

    /// Check Romulus release channels on GitHub (`lucasram20/Romulus`).
    Update(UpdateArgs),

    /// Notice that remote feedback and telemetry are permanently disabled in Romulus.
    Feedback(FeedbackArgs),
}

/// Server execution mode controlling reusable dev credential handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum CliServerMode {
    /// Packaged or standalone production server (never honors dev auth tokens).
    #[default]
    Production,
    /// Browser development server (honors `T3CODE_DEV_AUTH_TOKEN` when `--dev-url` is set).
    Web,
    /// Desktop sidecar mode (never honors dev auth tokens).
    Desktop,
}

/// Options for `rom`, `rom start`, and `rom serve`.
#[derive(Debug, Clone, Default, Args)]
pub struct ServerArgs {
    /// Bind `0.0.0.0` so devices on the local network or tailnet can reach this server.
    #[arg(long, default_value_t = false)]
    pub lan: bool,

    /// Server runtime mode (`production`, `web`, or `desktop`).
    #[arg(long, value_enum, default_value_t = CliServerMode::Production)]
    pub mode: CliServerMode,

    /// Optional frontend development origin URL (used with `--mode web`).
    #[arg(long = "dev-url")]
    pub dev_url: Option<String>,

    /// Disable automatic browser opening hints.
    #[arg(long = "no-browser", default_value_t = false)]
    pub no_browser: bool,

    /// Show Tailscale Serve HTTPS exposure hints on startup.
    #[arg(long = "tailscale-serve", default_value_t = false)]
    pub tailscale_serve: bool,

    /// HTTPS port for Tailscale Serve hints when `--tailscale-serve` is set.
    #[arg(long = "tailscale-serve-port")]
    pub tailscale_serve_port: Option<u16>,

    /// Mint and print an initial one-time pairing URL on startup (`?target=...#token=...`).
    #[arg(long = "bootstrap-pair", default_value_t = false)]
    pub bootstrap_pair: bool,

    /// Issue and print an initial local CLI session token on startup.
    #[arg(long = "bootstrap-session", default_value_t = false)]
    pub bootstrap_session: bool,

    /// Working directory hint recorded for local startup diagnostics.
    #[arg(long)]
    pub cwd: Option<PathBuf>,
}

/// Arguments for `rom auth`.
#[derive(Debug, Clone, Args)]
pub struct AuthArgs {
    /// Auth resource to manage.
    #[command(subcommand)]
    pub command: AuthCommand,
}

/// Subcommands under `rom auth`.
#[derive(Debug, Clone, Subcommand)]
pub enum AuthCommand {
    /// Manage scoped bearer sessions.
    Session(AuthSessionArgs),

    /// Manage one-time client pairing credentials.
    Pairing(AuthPairingArgs),
}

/// Arguments for `rom auth session`.
#[derive(Debug, Clone, Args)]
pub struct AuthSessionArgs {
    /// Session action to run.
    #[command(subcommand)]
    pub command: AuthSessionCommand,
}

/// Subcommands under `rom auth session`.
#[derive(Debug, Clone, Subcommand)]
pub enum AuthSessionCommand {
    /// Issue a new local scoped bearer session against the environment database.
    Issue(AuthSessionIssueArgs),

    /// List active unrevoked sessions.
    List,

    /// Revoke an active session by id.
    Revoke {
        /// Session id to revoke.
        session_id: String,
    },
}

/// Arguments for `rom auth session issue`.
#[derive(Debug, Clone, Args)]
pub struct AuthSessionIssueArgs {
    /// Scopes to grant (repeatable or comma-separated; defaults to all grantable scopes).
    #[arg(long = "scope", alias = "scopes", value_delimiter = ',')]
    pub scopes: Vec<String>,

    /// Session lifetime (for example `5m`, `1h`, `30d`, or seconds).
    #[arg(long)]
    pub ttl: Option<String>,

    /// Subject recorded on the issued session (default: `cli-session`).
    #[arg(long)]
    pub subject: Option<String>,

    /// Optional human-readable label.
    #[arg(long)]
    pub label: Option<String>,

    /// Print only the issued bearer token in plain-text mode.
    #[arg(long = "token-only", default_value_t = false)]
    pub token_only: bool,
}

/// Arguments for `rom auth pairing`.
#[derive(Debug, Clone, Args)]
pub struct AuthPairingArgs {
    /// Pairing credential action to run.
    #[command(subcommand)]
    pub command: AuthPairingCommand,
}

/// Subcommands under `rom auth pairing`.
#[derive(Debug, Clone, Subcommand)]
pub enum AuthPairingCommand {
    /// Create a new single-use pairing credential and pairing URL.
    Create(AuthPairingCreateArgs),

    /// List pairing links without revealing raw credentials.
    List,

    /// Revoke an unspent pairing link by id.
    Revoke {
        /// Pairing link id to revoke.
        id: String,
    },
}

/// Arguments for `rom auth pairing create`.
#[derive(Debug, Clone, Args)]
pub struct AuthPairingCreateArgs {
    /// Scopes delegated by the pairing link (repeatable or comma-separated; defaults to all grantable scopes).
    #[arg(long = "scope", alias = "scopes", value_delimiter = ',')]
    pub scopes: Vec<String>,

    /// Pairing link lifetime (for example `5m`, `10m`, `1h`, or seconds).
    #[arg(long)]
    pub ttl: Option<String>,

    /// Optional human-readable device label.
    #[arg(long)]
    pub label: Option<String>,

    /// Subject bound to the pairing link (default: `one-time-token`).
    #[arg(long)]
    pub subject: Option<String>,

    /// Base URL used to format the pairing link (`?target=...#token=...`).
    #[arg(long = "base-url")]
    pub base_url: Option<String>,
}

/// Arguments for `rom pair`.
#[derive(Debug, Clone, Args)]
pub struct PairArgs {
    /// Scopes delegated by the pairing credential (repeatable or comma-separated; defaults to all grantable scopes).
    #[arg(long = "scope", alias = "scopes", value_delimiter = ',')]
    pub scopes: Vec<String>,

    /// Pairing link lifetime (for example `5m`, `10m`, `1h`, or seconds).
    #[arg(long)]
    pub ttl: Option<String>,

    /// Optional human-readable label for the paired device.
    #[arg(long)]
    pub label: Option<String>,

    /// Base URL for the generated pairing link (`?target=...#token=...`).
    #[arg(long = "base-url")]
    pub base_url: Option<String>,

    /// Prefer the local node's Tailscale MagicDNS HTTPS endpoint when available.
    #[arg(long, default_value_t = false)]
    pub tailscale: bool,

    /// Tailscale Serve HTTPS port when `--tailscale` is enabled (default: 443).
    #[arg(long = "tailscale-serve-port")]
    pub tailscale_serve_port: Option<u16>,
}

/// Arguments for `rom environment`.
#[derive(Debug, Clone, Args)]
pub struct EnvironmentArgs {
    /// Environment action to run.
    #[command(subcommand)]
    pub command: EnvironmentCommand,
}

/// Subcommands under `rom environment`.
#[derive(Debug, Clone, Subcommand)]
pub enum EnvironmentCommand {
    /// Show this environment's stable id, paths, schema version, and local endpoints.
    Info,

    /// Print only this environment's stable id.
    Id,

    /// List linked peer environments stored locally.
    List,

    /// Forget a linked peer environment locally.
    Unlink {
        /// Linked environment id to remove.
        environment_id: String,
    },
}

/// Arguments for `rom acp-mcp-bridge`.
#[derive(Debug, Clone, Args)]
pub struct AcpMcpBridgeArgs {
    /// Optional running server URL or `/mcp` endpoint to proxy over HTTP (env: ROM_ACP_MCP_ENDPOINT, T3_ACP_MCP_ENDPOINT).
    #[arg(long = "server-url")]
    pub server_url: Option<String>,

    /// Optional Authorization header value (prefer ROM_ACP_MCP_AUTHORIZATION / T3_ACP_MCP_AUTHORIZATION env).
    #[arg(long)]
    pub authorization: Option<String>,

    /// Optional MCP tool exposure mode header value (env: T3_ACP_MCP_TOOL_EXPOSURE).
    #[arg(long = "tool-exposure")]
    pub tool_exposure: Option<String>,
}

/// Arguments for `rom acp-mcp-call`.
#[derive(Debug, Clone, Args)]
pub struct AcpMcpCallArgs {
    /// Name of the Romulus MCP tool to invoke.
    pub tool: String,

    /// JSON object of tool arguments, or `-` to read JSON from stdin (default: `{}`).
    pub arguments: Option<String>,

    /// Optional running server URL or `/mcp` endpoint (env: ROM_ACP_MCP_ENDPOINT, T3_ACP_MCP_ENDPOINT).
    #[arg(long = "server-url")]
    pub server_url: Option<String>,

    /// Optional Authorization header value (prefer ROM_ACP_MCP_AUTHORIZATION / T3_ACP_MCP_AUTHORIZATION env).
    #[arg(long)]
    pub authorization: Option<String>,
}

/// Arguments for `rom status`.
#[derive(Debug, Clone, Args)]
pub struct StatusArgs {
    /// Override server URL to probe (defaults to `http://<host>:<port>`).
    #[arg(long = "server-url")]
    pub server_url: Option<String>,
}

/// Arguments for `rom up`.
#[derive(Debug, Clone, Args)]
pub struct UpArgs {
    /// Highlight LAN exposure instructions (`--host 0.0.0.0`).
    #[arg(long, default_value_t = false)]
    pub lan: bool,

    /// Restrict guidance to loopback-only access.
    #[arg(long = "no-lan", default_value_t = false)]
    pub no_lan: bool,

    /// Highlight Tailscale HTTPS exposure endpoints when detected.
    #[arg(long, default_value_t = false)]
    pub tailscale: bool,

    /// HTTPS port for Tailscale Serve endpoint formatting (default: 443).
    #[arg(long = "tailscale-serve-port")]
    pub tailscale_serve_port: Option<u16>,

    /// Override server URL to probe for liveness.
    #[arg(long = "server-url")]
    pub server_url: Option<String>,
}

/// Arguments for `rom project`.
#[derive(Debug, Clone, Args)]
pub struct ProjectArgs {
    /// Project action to run.
    #[command(subcommand)]
    pub command: ProjectCommand,
}

/// Subcommands under `rom project`.
#[derive(Debug, Clone, Subcommand)]
pub enum ProjectCommand {
    /// List registered projects in local SQLite storage.
    List {
        /// Include archived and soft-deleted projects.
        #[arg(long, default_value_t = false)]
        all: bool,
    },

    /// Register a workspace directory as a project.
    Create {
        /// Workspace root directory path.
        path: PathBuf,

        /// Optional custom display title (defaults to directory name).
        #[arg(long)]
        title: Option<String>,
    },

    /// Soft-delete a project by id.
    Remove {
        /// Project id to remove.
        id: String,
    },
}

/// Arguments for `rom thread`.
#[derive(Debug, Clone, Args)]
pub struct ThreadArgs {
    /// Thread action to run.
    #[command(subcommand)]
    pub command: ThreadCommand,
}

/// Subcommands under `rom thread`.
#[derive(Debug, Clone, Subcommand)]
pub enum ThreadCommand {
    /// List threads in local SQLite storage.
    List {
        /// Filter to threads belonging to one project id.
        #[arg(long)]
        project: Option<String>,

        /// Maximum number of threads to show.
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },

    /// Show details, turns, and messages for one thread.
    Show {
        /// Thread id to inspect.
        id: String,
    },

    /// Search local thread titles and messages.
    Search {
        /// Case-insensitive text query.
        query: String,

        /// Restrict search to one project id.
        #[arg(long)]
        project: Option<String>,

        /// Maximum number of matches to return.
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
}

/// Arguments for `rom workflow`.
#[derive(Debug, Clone, Args)]
pub struct WorkflowArgs {
    /// Workflow action to run.
    #[command(subcommand)]
    pub command: WorkflowCommand,
}

/// Subcommands under `rom workflow`.
#[derive(Debug, Clone, Subcommand)]
pub enum WorkflowCommand {
    /// List stored workflow definitions.
    List,

    /// Validate a workflow definition JSON file (or `-` for stdin) against DAG invariants.
    Validate {
        /// Path to workflow definition JSON file, or `-` to read from stdin.
        file: String,
    },

    /// List recorded workflow runs.
    Runs {
        /// Optional workflow id filter.
        #[arg(long)]
        workflow: Option<String>,
    },
}

/// Arguments for `rom theme`.
#[derive(Debug, Clone, Args)]
pub struct ThemeArgs {
    /// Theme action to run.
    #[command(subcommand)]
    pub command: ThemeCommand,
}

/// Subcommands under `rom theme`.
#[derive(Debug, Clone, Subcommand)]
pub enum ThemeCommand {
    /// List built-in palettes and custom themes stored in this environment.
    List,
}

/// Arguments for `rom trace`.
#[derive(Debug, Clone, Args)]
pub struct TraceArgs {
    /// Trace action to run.
    #[command(subcommand)]
    pub command: TraceCommand,
}

/// Subcommands under `rom trace`.
#[derive(Debug, Clone, Subcommand)]
pub enum TraceCommand {
    /// Show the most recent redacted records from `server.trace.ndjson`.
    Tail {
        /// Maximum number of trailing records to display.
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,

        /// Filter by exact log level (for example `info`, `warn`, `error`).
        #[arg(long)]
        level: Option<String>,

        /// Filter by target prefix (for example `rom_server`).
        #[arg(long)]
        target: Option<String>,

        /// Explicit NDJSON trace file path override.
        #[arg(long)]
        file: Option<PathBuf>,
    },

    /// Query redacted records from `server.trace.ndjson` with filters.
    Query {
        /// Maximum number of matching records to return.
        #[arg(long, default_value_t = 100)]
        limit: usize,

        /// Filter by exact log level (for example `info`, `warn`, `error`).
        #[arg(long)]
        level: Option<String>,

        /// Filter by target prefix (for example `rom_server`).
        #[arg(long)]
        target: Option<String>,

        /// Filter to events whose message or target contains this case-insensitive substring.
        #[arg(long)]
        contains: Option<String>,

        /// Explicit NDJSON trace file path override.
        #[arg(long)]
        file: Option<PathBuf>,
    },

    /// Summarize event counts grouped by target and level.
    Summary {
        /// Maximum number of targets to display.
        #[arg(long, default_value_t = 25)]
        limit: usize,

        /// Explicit NDJSON trace file path override.
        #[arg(long)]
        file: Option<PathBuf>,
    },
}

/// Arguments for `rom doctor`.
#[derive(Debug, Clone, Args)]
pub struct DoctorArgs {
    /// Run safe local SQLite maintenance (`wal_checkpoint(TRUNCATE)` and `incremental_vacuum`).
    #[arg(long, default_value_t = false)]
    pub fix: bool,

    /// Inspect without modifying files on disk.
    #[arg(long = "dry-run", default_value_t = false)]
    pub dry_run: bool,

    /// Skip probing external provider binaries on PATH.
    #[arg(long = "skip-providers", default_value_t = false)]
    pub skip_providers: bool,
}

/// Arguments for `rom policy`.
#[derive(Debug, Clone, Args)]
pub struct PolicyArgs {
    /// Policy action to run.
    #[command(subcommand)]
    pub command: PolicyCommand,
}

/// Subcommands under `rom policy`.
#[derive(Debug, Clone, Subcommand)]
pub enum PolicyCommand {
    /// Show the local managed policy file if one is present.
    Show {
        /// Explicit policy file path override.
        #[arg(long)]
        file: Option<PathBuf>,
    },

    /// Validate a policy JSON file locally.
    Check {
        /// Path to a managed policy JSON file.
        file: PathBuf,
    },
}

/// Arguments for `rom triage`.
#[derive(Debug, Clone, Args)]
pub struct TriageArgs {
    /// Preferred local coding agent CLI id (for example `claude`, `codex`, `vibe`, `antigravity`).
    #[arg(long)]
    pub agent: Option<String>,

    /// Inspect available local agents and diagnostic paths without spawning an agent.
    #[arg(long = "dry-run", default_value_t = false)]
    pub dry_run: bool,
}

/// Arguments for `rom browser`.
#[derive(Debug, Clone, Args)]
pub struct BrowserArgs {
    /// Browser runtime action to run.
    #[command(subcommand)]
    pub command: BrowserCommand,
}

/// Subcommands under `rom browser`.
#[derive(Debug, Clone, Subcommand)]
pub enum BrowserCommand {
    /// Show local preview browser runtime status.
    Status,

    /// Print platform setup guidance for the embedded/headless preview browser.
    Setup,
}

/// Arguments for `rom app`.
#[derive(Debug, Clone, Args)]
pub struct AppArgs {
    /// Workspace directory to open in the native Romulus desktop app (defaults to current directory).
    pub path: Option<PathBuf>,
}

/// Arguments for `rom service`.
#[derive(Debug, Clone, Args)]
pub struct ServiceArgs {
    /// Background service action to run.
    #[command(subcommand)]
    pub command: ServiceCommand,
}

/// Subcommands under `rom service`.
#[derive(Debug, Clone, Subcommand)]
pub enum ServiceCommand {
    /// Show background service configuration and health status.
    Status,

    /// Write local `service.env` configuration and print service registration instructions.
    Install {
        /// Configure the service to listen on LAN interfaces (`0.0.0.0`).
        #[arg(long, default_value_t = false)]
        lan: bool,

        /// Allow reinstalling an older version over a currently installed newer service.
        #[arg(long = "allow-downgrade", default_value_t = false)]
        allow_downgrade: bool,
    },

    /// Remove local `service.env` configuration and print service removal steps.
    Uninstall,

    /// Run local preflight checks (executable path, state directory, SQLite schema, bind address).
    Preflight,
}

/// Arguments for `rom install`.
#[derive(Debug, Clone, Args)]
pub struct InstallArgs {
    /// Target directory for the `rom` launcher shim (default: `~/.local/bin`).
    #[arg(long = "bin-dir")]
    pub bin_dir: Option<PathBuf>,
}

/// Arguments for `rom uninstall`.
#[derive(Debug, Clone, Args)]
pub struct UninstallArgs {
    /// Skip interactive confirmation and remove recorded launcher entries.
    #[arg(long, default_value_t = false)]
    pub yes: bool,

    /// Also remove runtime version cache under `<home>/runtime` (never deletes `userdata` automatically).
    #[arg(long, default_value_t = false)]
    pub purge: bool,
}

/// Release channel for `rom update`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum ReleaseChannel {
    /// Plain semver stable releases on `lucasram20/Romulus`.
    #[default]
    Stable,
    /// Milestone 2 nightly prereleases on `lucasram20/Romulus`.
    Nightly,
    /// Maintainer preview builds on `lucasram20/Romulus`.
    Preview,
}

impl ReleaseChannel {
    /// Canonical lowercase channel name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
            Self::Preview => "preview",
        }
    }
}

/// Arguments for `rom update`.
#[derive(Debug, Clone, Args)]
pub struct UpdateArgs {
    /// Optional explicit version to inspect or install (overrides `--channel`).
    pub target_version: Option<String>,

    /// Release train to follow (`stable`, `nightly`, or `preview`).
    #[arg(long, value_enum, default_value_t = ReleaseChannel::Stable)]
    pub channel: ReleaseChannel,

    /// Query GitHub Releases (`lucasram20/Romulus`) for the latest available tag.
    #[arg(long, default_value_t = false)]
    pub check: bool,

    /// Stay strictly offline and only print local version and release URLs.
    #[arg(long, default_value_t = false)]
    pub offline: bool,
}

/// Arguments for `rom feedback` (permanently disabled for privacy).
#[derive(Debug, Clone, Args)]
pub struct FeedbackArgs {
    /// Optional subcommand (`list`).
    #[command(subcommand)]
    pub command: Option<FeedbackCommand>,

    /// Legacy feedback category flag (ignored; remote feedback is disabled).
    #[arg(long)]
    pub kind: Option<String>,

    /// Legacy feedback subject flag (ignored; remote feedback is disabled).
    #[arg(long)]
    pub subject: Option<String>,

    /// Legacy expected behavior flag (ignored; remote feedback is disabled).
    #[arg(long)]
    pub expected: Option<String>,

    /// Legacy actual behavior flag (ignored; remote feedback is disabled).
    #[arg(long)]
    pub actual: Option<String>,

    /// Legacy workaround flag (ignored; remote feedback is disabled).
    #[arg(long)]
    pub workaround: Option<String>,
}

/// Subcommands under `rom feedback`.
#[derive(Debug, Clone, Subcommand)]
pub enum FeedbackCommand {
    /// Legacy feedback list command (remote feedback is permanently disabled).
    List,
}
