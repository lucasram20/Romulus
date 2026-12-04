# CLI reference (`rom`)

The `rom` command runs and manages Romulus servers, background services, remote access, threads, workflows, and diagnostics. Run `rom --help` or `rom <command> --help` for full flags.

See [Install Romulus](./install.md#command-line) for installation (`curl -fsSL https://t3.codes/install.sh | sh`, `irm https://t3.codes/install.ps1 | iex`, or `npx t3@latest`).

## Running and connecting

| Command                    | Description                                                                                                                      |
| -------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| `rom [path]` / `rom start` | Start a foreground server and open the web app (optionally in a project directory).                                              |
| `rom serve`                | Start the server without opening a browser (`--lan`, `--tailscale-serve`, `--host`, `--port`, `--base-dir`).                     |
| `rom app [path]`           | Open a directory as a project/thread in the running desktop app.                                                                 |
| `rom up`                   | Interactive setup for remote access (T3 Connect and/or LAN) plus background service (`--connect`, `--lan`, `--no-lan`, `--yes`). |
| `rom connect`              | Manage T3 Connect (`rom connect`, `status`, `login`, `logout`, `link`, `unlink`).                                                |
| `rom status`               | Show how other devices can reach this host (`--json`).                                                                           |
| `rom pair`                 | Generate a one-time pairing URL / QR code (`--tailscale`, `--scope <scope>`).                                                    |

## Background service and updates

| Command                         | Description                                                                                                                                         |
| ------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| `rom service`                   | Manage the background service (`install`, `status`, `restart`, `uninstall`, `protect [--undo]`). See [Background service](./background-service.md). |
| `rom update [version]`          | Update `rom` and the service (`--channel nightly`, `--allow-downgrade`, `--yes`).                                                                   |
| `rom install` / `rom uninstall` | Install or remove the `rom` launcher and background service (keeps `~/.rom/userdata`).                                                              |

## Threads, projects, and workflows

| Command        | Description                                                                                                                                                                                                   |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `rom thread`   | Script threads on the host (`start`, `send`, `show`, `list`; supports `--wait`, `--json`, `--worktree`, `--provider`, `--model`, `--option`). See [Host scripts](./outside-agents.md#host-scripts-t3-thread). |
| `rom project`  | Manage projects on the host (e.g. `rom project add <path> --track <folder>`).                                                                                                                                 |
| `rom workflow` | Start and steer durable workflows (`start`, `list`, `show`, `resume`, `cancel`, `questions`, `signal`, `withdraw`, `hooks`, `store`). See [Workflows](./workflows.md).                                        |

## Environments, auth, themes, and policy

| Command           | Description                                                                                                                                            |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `rom environment` | Link or manage peer environments (`rom environment link <addr> --pairing-code <code> --access <mode>`, `--from <file>`).                               |
| `rom auth`        | Manage pairing codes, sessions, and T3 Connect device approvals (`pairing create`, `session list/revoke/issue`, `connect-device list/approve/revoke`). |
| `rom theme`       | Manage server-published themes (`set <id>`, `clear`, `show`). See [Appearance](./appearance.md#environment-themes).                                    |
| `rom policy`      | Validate, inspect, and generate MDM/GPO templates for [managed policies](./managed-policy.md) (`check`, `show`, `settings`, `templates`).              |

## Diagnostics and maintenance

| Command             | Description                                                                                                |
| ------------------- | ---------------------------------------------------------------------------------------------------------- |
| `rom doctor`        | Inspect database size and reclaim disk space (`--dry-run`, `--fix`).                                       |
| `rom browser setup` | One-time Linux host setup (AppArmor sandbox profile, libraries, fonts) for the headless preview browser.   |
| `rom trace summary` | Summarize local server trace latency and errors (`--since 30m`, `--limit 50`).                             |
| `rom triage`        | Launch Claude Code, Codex, or Antigravity in your terminal with the T3 triage playbook.                    |
| `rom feedback`      | Send or inspect agent feedback reports (`list [--json]`, `--kind`, `--subject`, `--expected`, `--actual`). |
