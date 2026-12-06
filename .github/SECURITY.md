# Security Policy

**Romulus** is an independent, privacy-first, zero-telemetry open-source coding agent platform built with **Tauri v2 + pure Rust** (Desktop & CLI), **Astro + React** (Web), and **React Native / Expo** (Mobile). Romulus is **not affiliated with, endorsed by, or maintained by T3 Tools, Inc.**

## Reporting a Vulnerability

Please report any security vulnerabilities affecting Romulus privately through the **Security** tab of this repository:

- **GitHub Security Advisories:** [Report a vulnerability on `lucasram20/Romulus`](https://github.com/lucasram20/Romulus/security/advisories/new)
- **Security Overview:** [github.com/lucasram20/Romulus/security](https://github.com/lucasram20/Romulus/security)

Please do **not** open public GitHub issues for suspected security vulnerabilities or disclose them publicly until maintainers have had a reasonable opportunity to investigate and ship a fix.

## Supported Versions

Security fixes are provided for the latest `v0.2.x` release line on `main` (Tauri v2 + Rust). The legacy Electron `v0.1.x` branch (`legacy/v0.1-electron-main`) is archived and no longer receives security updates.

## Threat Model & Security Boundaries

See [SECURITY.md](../SECURITY.md) for the full Romulus threat model, privilege boundaries, privacy guarantees, and where security enforcement lives across `crates/*` and `apps/desktop-tauri`.
