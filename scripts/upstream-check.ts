#!/usr/bin/env node
// @effect-diagnostics nodeBuiltinImport:off
// @effect-diagnostics globalConsole:off
// @effect-diagnostics globalFetch:off
// @effect-diagnostics globalDate:off
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const REPO_ROOT = NodePath.resolve(import.meta.dirname, "..");
const DEFAULT_CONFIG_PATH = NodePath.join(REPO_ROOT, "docs", "upstream-sync.json");

export interface UpstreamSyncConfig {
  readonly upstreamRepo: string;
  readonly upstreamBranch: string;
  readonly lastReviewedCommit: string;
  readonly lastReviewedRelease: string;
  readonly updatedAt: string;
  readonly notes?: string;
}

export interface UpstreamCommit {
  readonly sha: string;
  readonly date: string;
  readonly subject: string;
  readonly author?: string | undefined;
  readonly files: ReadonlyArray<string>;
}

export interface UpstreamRelease {
  readonly tagName: string;
  readonly name: string;
  readonly publishedAt: string;
  readonly prerelease: boolean;
  readonly htmlUrl: string;
}

export type CommitCategory =
  | "port-mobile-shared"
  | "port-rust-backend"
  | "port-web-astro"
  | "review-other"
  | "skip-telemetry"
  | "skip-mobile-nitro"
  | "skip-ping-only";

export interface ClassifiedCommit {
  readonly commit: UpstreamCommit;
  readonly category: CommitCategory;
  readonly portable: boolean;
  readonly targetSurfaces: ReadonlyArray<string>;
  readonly excludedFiles: ReadonlyArray<string>;
  readonly reasons: ReadonlyArray<string>;
}

export interface UpstreamCheckReport {
  readonly generatedAt: string;
  readonly source: "github-api" | "git";
  readonly config: UpstreamSyncConfig;
  readonly headCommit: string | null;
  readonly totalCommits: number;
  readonly portableCount: number;
  readonly skippedCount: number;
  readonly newReleases: ReadonlyArray<UpstreamRelease>;
  readonly commits: ReadonlyArray<ClassifiedCommit>;
}

const TELEMETRY_PATH_RE =
  /(?:^|\/)(?:telemetry|observability|analytics|product-analytics|posthog|axiom|expo-observe)(?:\/|\.|$)/i;
const TELEMETRY_SUBJECT_RE =
  /\b(?:telemetry|posthog|axiom|expo-observe|product analytics|ingest\.t3\.codes)\b/i;
const PING_ONLY_PATH_RE =
  /^(?:apps\/marketing\/|infra\/|\.github\/CODEOWNERS$|SECURITY\.md$|LICENSE$)/i;
const MOBILE_NITRO_PATH_RE = /^apps\/mobile-nitro\//i;
const MOBILE_OR_SHARED_PATH_RE =
  /^(?:apps\/mobile\/|packages\/(?:contracts|client-runtime|shared|provider-[^/]+|source-control-[^/]+|issue-tracker-[^/]+|ssh|secret-provider-definitions|effect-[^/]+)\/)/;
const SERVER_OR_DESKTOP_PATH_RE = /^(?:apps\/server\/|apps\/desktop\/|native\/)/;
const WEB_PATH_RE = /^apps\/web\//;

function isTelemetryFile(path: string): boolean {
  return TELEMETRY_PATH_RE.test(path);
}

function isPingOnlyFile(path: string): boolean {
  return PING_ONLY_PATH_RE.test(path);
}

function isMobileNitroFile(path: string): boolean {
  return MOBILE_NITRO_PATH_RE.test(path);
}

export function classifyUpstreamCommit(commit: UpstreamCommit): ClassifiedCommit {
  const excludedFiles: Array<string> = [];
  const portableFiles: Array<string> = [];
  const reasons: Array<string> = [];

  for (const file of commit.files) {
    if (isTelemetryFile(file) || isMobileNitroFile(file) || isPingOnlyFile(file)) {
      excludedFiles.push(file);
    } else {
      portableFiles.push(file);
    }
  }

  const subjectHasTelemetry = TELEMETRY_SUBJECT_RE.test(commit.subject);

  if (
    commit.files.length > 0 &&
    portableFiles.length === 0 &&
    excludedFiles.every((f) => isMobileNitroFile(f))
  ) {
    return {
      commit,
      category: "skip-mobile-nitro",
      portable: false,
      targetSurfaces: [],
      excludedFiles,
      reasons: ["Upstream apps/mobile-nitro only (Romulus keeps React Native / Expo apps/mobile)"],
    };
  }

  if (
    (commit.files.length === 0 && /\(mobile-nitro\)/i.test(commit.subject)) ||
    (/\bmobile-nitro\b/i.test(commit.subject) && portableFiles.length === 0)
  ) {
    return {
      commit,
      category: "skip-mobile-nitro",
      portable: false,
      targetSurfaces: [],
      excludedFiles,
      reasons: ["Upstream mobile-nitro commit"],
    };
  }

  if (
    subjectHasTelemetry &&
    (portableFiles.length === 0 || excludedFiles.some((f) => isTelemetryFile(f)))
  ) {
    return {
      commit,
      category: "skip-telemetry",
      portable: false,
      targetSurfaces: [],
      excludedFiles: excludedFiles.length > 0 ? excludedFiles : commit.files,
      reasons: ["Zero-telemetry policy: excludes upstream telemetry/analytics/observability"],
    };
  }

  if (
    commit.files.length > 0 &&
    portableFiles.length === 0 &&
    excludedFiles.some((f) => isTelemetryFile(f))
  ) {
    return {
      commit,
      category: "skip-telemetry",
      portable: false,
      targetSurfaces: [],
      excludedFiles,
      reasons: ["Touches telemetry/observability paths only"],
    };
  }

  if (
    (commit.files.length > 0 &&
      portableFiles.length === 0 &&
      excludedFiles.every((f) => isPingOnlyFile(f) || isMobileNitroFile(f))) ||
    /^chore\(release\):|^ci(?:\([^)]*\))?:/i.test(commit.subject) ||
    /\(marketing\)/i.test(commit.subject)
  ) {
    return {
      commit,
      category: "skip-ping-only",
      portable: false,
      targetSurfaces: [],
      excludedFiles,
      reasons: ["Upstream marketing, infra, release, or CI-only change"],
    };
  }

  const surfaces = new Set<string>();
  let hasMobileOrShared = false;
  let hasRustBackend = false;
  let hasWebAstro = false;

  for (const file of portableFiles) {
    if (MOBILE_OR_SHARED_PATH_RE.test(file)) {
      hasMobileOrShared = true;
      if (file.startsWith("apps/mobile/")) {
        surfaces.add("apps/mobile");
      } else {
        const pkg = file.split("/").slice(0, 2).join("/");
        surfaces.add(pkg);
      }
    } else if (SERVER_OR_DESKTOP_PATH_RE.test(file)) {
      hasRustBackend = true;
      surfaces.add(file.startsWith("apps/desktop/") ? "apps/desktop-tauri" : "crates/*");
    } else if (WEB_PATH_RE.test(file)) {
      hasWebAstro = true;
      surfaces.add("apps/web-astro");
    }
  }

  if (excludedFiles.some((f) => isTelemetryFile(f))) {
    reasons.push("Mixed commit: strip telemetry hunks before porting");
  }
  if (excludedFiles.some((f) => isMobileNitroFile(f))) {
    reasons.push("Mixed commit: ignore apps/mobile-nitro hunks");
  }

  let category: CommitCategory = "review-other";
  if (hasMobileOrShared) {
    category = "port-mobile-shared";
  } else if (hasRustBackend) {
    category = "port-rust-backend";
  } else if (hasWebAstro) {
    category = "port-web-astro";
  }

  return {
    commit,
    category,
    portable: true,
    targetSurfaces: [...surfaces],
    excludedFiles,
    reasons,
  };
}

export function filterNewReleases(
  releases: ReadonlyArray<UpstreamRelease>,
  lastReviewedRelease: string,
): ReadonlyArray<UpstreamRelease> {
  const index = releases.findIndex((r) => r.tagName === lastReviewedRelease);
  if (index === -1) {
    return releases;
  }
  return releases.slice(0, index);
}

export function renderMarkdownReport(report: UpstreamCheckReport): string {
  const lines: Array<string> = [];
  const repoUrl = `https://github.com/${report.config.upstreamRepo}`;
  lines.push(`# Romulus Upstream Sync Report (\`${report.config.upstreamRepo}\`)`);
  lines.push("");
  lines.push(`- **Checked at:** ${report.generatedAt}`);
  lines.push(
    `- **Baseline commit:** \`${report.config.lastReviewedCommit}\` (release \`${report.config.lastReviewedRelease}\`)`,
  );
  lines.push(
    `- **Upstream head (\`${report.config.upstreamBranch}\`):** ${report.headCommit ? `\`${report.headCommit.slice(0, 10)}\`` : "unknown"}`,
  );
  lines.push(
    `- **Summary:** **${report.portableCount}** portable improvements (${report.totalCommits} total commits, ${report.skippedCount} auto-excluded: telemetry / mobile-nitro / Ping-only)`,
  );
  lines.push("");

  if (report.newReleases.length > 0) {
    lines.push("## New Upstream Releases");
    lines.push("");
    for (const rel of report.newReleases) {
      const badge = rel.prerelease ? "nightly/prerelease" : "**stable**";
      lines.push(`- [${rel.tagName}](${rel.htmlUrl}) (${badge}, ${rel.publishedAt.slice(0, 10)})`);
    }
    lines.push("");
  }

  const counts: Record<CommitCategory, number> = {
    "port-mobile-shared": 0,
    "port-rust-backend": 0,
    "port-web-astro": 0,
    "review-other": 0,
    "skip-telemetry": 0,
    "skip-mobile-nitro": 0,
    "skip-ping-only": 0,
  };
  for (const item of report.commits) {
    counts[item.category] += 1;
  }

  lines.push("## Breakdown by Category");
  lines.push("");
  lines.push("| Category | Count | Action |");
  lines.push("| --- | ---: | --- |");
  lines.push(
    `| \`port-mobile-shared\` | ${counts["port-mobile-shared"]} | Port to \`apps/mobile\` & \`packages/*\` (keep RN stack, rename \`t3\` -> \`rom\`) |`,
  );
  lines.push(
    `| \`port-rust-backend\` | ${counts["port-rust-backend"]} | Translate to \`crates/*\` / \`apps/desktop-tauri\` (pure Rust + Tauri v2) |`,
  );
  lines.push(
    `| \`port-web-astro\` | ${counts["port-web-astro"]} | Translate to \`apps/web-astro\` |`,
  );
  lines.push(`| \`review-other\` | ${counts["review-other"]} | Review scripts / skills / docs |`);
  lines.push(
    `| \`skip-telemetry\` | ${counts["skip-telemetry"]} | Auto-excluded (zero-telemetry guardrail) |`,
  );
  lines.push(
    `| \`skip-mobile-nitro\` | ${counts["skip-mobile-nitro"]} | Auto-excluded (Romulus keeps RN/Expo mobile) |`,
  );
  lines.push(
    `| \`skip-ping-only\` | ${counts["skip-ping-only"]} | Auto-excluded (marketing / infra / release chores) |`,
  );
  lines.push("");

  const sections: ReadonlyArray<{ readonly key: CommitCategory; readonly title: string }> = [
    { key: "port-mobile-shared", title: "Portable: Mobile (RN) & Shared Packages" },
    { key: "port-rust-backend", title: "Portable: Rust Backend & Tauri Desktop" },
    { key: "port-web-astro", title: "Portable: Web (Astro + React)" },
    { key: "review-other", title: "Other Changes to Review" },
  ];

  for (const section of sections) {
    const items = report.commits.filter((c) => c.category === section.key);
    if (items.length === 0) continue;
    lines.push(`## ${section.title} (${items.length})`);
    lines.push("");
    const capped = items.slice(0, 80);
    for (const item of capped) {
      const shortSha = item.commit.sha.slice(0, 10);
      const surfaces = item.targetSurfaces.length > 0 ? ` [${item.targetSurfaces.join(", ")}]` : "";
      const warning = item.reasons.length > 0 ? ` — _${item.reasons.join("; ")}_` : "";
      lines.push(
        `- [ ] [\`${shortSha}\`](${repoUrl}/commit/${item.commit.sha}) ${item.commit.subject}${surfaces}${warning}`,
      );
    }
    if (items.length > capped.length) {
      lines.push(
        `- _...and ${items.length - capped.length} more commits (run \`pnpm run upstream:check -- --git\` locally for full list)._`,
      );
    }
    lines.push("");
  }

  lines.push("## Romulus Porting Guardrails");
  lines.push("");
  lines.push(
    "1. **Zero telemetry:** Run `pnpm run audit:privacy` after every port; never re-introduce PostHog, Axiom, `expo-observe`, or `t3.codes` endpoints.",
  );
  lines.push(
    "2. **`rom` naming convention:** Keep all Romulus filenames, crates, CLI commands, and user-facing strings as `rom` / `Romulus` (never `t3`).",
  );
  lines.push(
    "3. **Advance baseline:** Update `lastReviewedCommit` and `lastReviewedRelease` in `docs/upstream-sync.json` once ported.",
  );
  lines.push("");
  return lines.join("\n");
}

function readConfig(configPath: string): UpstreamSyncConfig {
  return JSON.parse(NodeFS.readFileSync(configPath, "utf8")) as UpstreamSyncConfig;
}

async function fetchGitHubJson<T>(url: string, token: string | undefined): Promise<T> {
  const headers: Record<string, string> = {
    Accept: "application/vnd.github+json",
    "User-Agent": "romulus-upstream-sync-check",
    "X-GitHub-Api-Version": "2022-11-28",
  };
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }
  const res = await fetch(url, { headers });
  if (!res.ok) {
    const body = await res.text().catch(() => "");
    throw new Error(`GitHub API ${res.status} for ${url}: ${body.slice(0, 300)}`);
  }
  return (await res.json()) as T;
}

interface GitHubReleaseApi {
  readonly tag_name: string;
  readonly name: string | null;
  readonly published_at: string | null;
  readonly created_at: string;
  readonly prerelease: boolean;
  readonly draft: boolean;
  readonly html_url: string;
}

interface GitHubCommitListItemApi {
  readonly sha: string;
  readonly commit: {
    readonly message: string;
    readonly author?: { readonly date?: string; readonly name?: string };
  };
}

interface GitHubCompareApi {
  readonly ahead_by: number;
  readonly commits: ReadonlyArray<GitHubCommitListItemApi>;
}

interface GitHubCommitDetailApi {
  readonly sha: string;
  readonly files?: ReadonlyArray<{ readonly filename: string }>;
}

async function loadFromGitHubApi(config: UpstreamSyncConfig): Promise<{
  readonly headCommit: string | null;
  readonly commits: ReadonlyArray<UpstreamCommit>;
  readonly releases: ReadonlyArray<UpstreamRelease>;
}> {
  const token = process.env.GITHUB_TOKEN ?? process.env.GH_TOKEN;
  const apiBase = `https://api.github.com/repos/${config.upstreamRepo}`;

  const rawReleases = await fetchGitHubJson<ReadonlyArray<GitHubReleaseApi>>(
    `${apiBase}/releases?per_page=15`,
    token,
  );
  const releases: ReadonlyArray<UpstreamRelease> = rawReleases
    .filter((r) => !r.draft)
    .map((r) => ({
      tagName: r.tag_name,
      name: r.name ?? r.tag_name,
      publishedAt: r.published_at ?? r.created_at,
      prerelease: r.prerelease,
      htmlUrl: r.html_url,
    }));

  const compare = await fetchGitHubJson<GitHubCompareApi>(
    `${apiBase}/compare/${encodeURIComponent(config.lastReviewedCommit)}...${encodeURIComponent(config.upstreamBranch)}`,
    token,
  );

  // GitHub Compare returns up to 250 commits in chronological order; reverse to newest-first.
  const ordered = [...compare.commits].reverse();
  const headCommit = ordered[0]?.sha ?? config.lastReviewedCommit;

  // Fetch file lists with bounded concurrency (cap detail requests to 80 newest commits to stay fast in CI).
  const maxFileLookups = Math.min(ordered.length, 80);
  const filesBySha = new Map<string, ReadonlyArray<string>>();
  const concurrency = 8;
  for (let i = 0; i < maxFileLookups; i += concurrency) {
    const batch = ordered.slice(i, i + concurrency);
    const details = await Promise.all(
      batch.map((c) =>
        fetchGitHubJson<GitHubCommitDetailApi>(`${apiBase}/commits/${c.sha}`, token).catch(() => ({
          sha: c.sha,
          files: [],
        })),
      ),
    );
    for (const detail of details) {
      filesBySha.set(
        detail.sha,
        (detail.files ?? []).map((f) => f.filename),
      );
    }
  }

  const commits: ReadonlyArray<UpstreamCommit> = ordered.map((c) => ({
    sha: c.sha,
    date: (c.commit.author?.date ?? "").slice(0, 10),
    subject: c.commit.message.split("\n")[0] ?? "",
    author: c.commit.author?.name,
    files: filesBySha.get(c.sha) ?? [],
  }));

  return { headCommit, commits, releases };
}

function loadFromLocalGit(
  config: UpstreamSyncConfig,
  fetchRemote: boolean,
): {
  readonly headCommit: string | null;
  readonly commits: ReadonlyArray<UpstreamCommit>;
  readonly releases: ReadonlyArray<UpstreamRelease>;
} {
  if (fetchRemote) {
    NodeChildProcess.execFileSync(
      "git",
      ["fetch", "upstream", config.upstreamBranch, "--tags", "--quiet"],
      { cwd: REPO_ROOT, stdio: "inherit" },
    );
  }

  const ref = `upstream/${config.upstreamBranch}`;
  const headCommit = NodeChildProcess.execFileSync("git", ["rev-parse", ref], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  }).trim();

  const rawLog = NodeChildProcess.execFileSync(
    "git",
    [
      "log",
      `${config.lastReviewedCommit}..${ref}`,
      "--format=---COMMIT---%n%H%x09%ad%x09%an%x09%s",
      "--date=short",
      "--name-only",
    ],
    { cwd: REPO_ROOT, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );

  const commits: Array<UpstreamCommit> = [];
  for (const chunk of rawLog.split("---COMMIT---")) {
    const trimmed = chunk.trim();
    if (!trimmed) continue;
    const lines = trimmed.split(/\r?\n/);
    const header = lines[0] ?? "";
    const [sha, date, author, ...subjectParts] = header.split("\t");
    if (!sha) continue;
    const files = lines
      .slice(1)
      .map((l) => l.trim())
      .filter(Boolean);
    commits.push({
      sha,
      date: date ?? "",
      author: author || undefined,
      subject: subjectParts.join("\t"),
      files,
    });
  }

  const tagOutput = NodeChildProcess.execFileSync(
    "git",
    [
      "tag",
      "--merged",
      ref,
      "--no-merged",
      config.lastReviewedCommit,
      "--sort=-creatordate",
      "--format=%(refname:short)%09%(creatordate:iso-strict)",
      "v*",
    ],
    { cwd: REPO_ROOT, encoding: "utf8" },
  );
  const releases: Array<UpstreamRelease> = [];
  for (const line of tagOutput.trim().split(/\r?\n/).filter(Boolean)) {
    const [tagName, publishedAt] = line.split("\t");
    if (!tagName) continue;
    releases.push({
      tagName,
      name: tagName,
      publishedAt: publishedAt ?? "",
      prerelease: tagName.includes("-"),
      htmlUrl: `https://github.com/${config.upstreamRepo}/releases/tag/${tagName}`,
    });
  }

  return { headCommit, commits, releases };
}

async function main(): Promise<void> {
  const args = process.argv.slice(2);
  let useGit = false;
  let noFetch = false;
  let outputJson = false;
  let failOnUpdates = false;
  let configPath = DEFAULT_CONFIG_PATH;
  let writeSummaryPath: string | undefined;

  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "--git") useGit = true;
    else if (arg === "--no-fetch") noFetch = true;
    else if (arg === "--json") outputJson = true;
    else if (arg === "--fail-on-updates") failOnUpdates = true;
    else if (arg === "--config" && args[i + 1]) {
      configPath = NodePath.resolve(args[i + 1]!);
      i += 1;
    } else if (arg === "--write-summary" && args[i + 1]) {
      writeSummaryPath = NodePath.resolve(args[i + 1]!);
      i += 1;
    }
  }

  const config = readConfig(configPath);
  const loaded = useGit ? loadFromLocalGit(config, !noFetch) : await loadFromGitHubApi(config);

  const classified = loaded.commits.map(classifyUpstreamCommit);
  const portableCount = classified.filter((c) => c.portable).length;
  const newReleases = filterNewReleases(loaded.releases, config.lastReviewedRelease);

  const report: UpstreamCheckReport = {
    generatedAt: new Date().toISOString(),
    source: useGit ? "git" : "github-api",
    config,
    headCommit: loaded.headCommit,
    totalCommits: classified.length,
    portableCount,
    skippedCount: classified.length - portableCount,
    newReleases,
    commits: classified,
  };

  const markdown = renderMarkdownReport(report);
  if (writeSummaryPath) {
    NodeFS.mkdirSync(NodePath.dirname(writeSummaryPath), { recursive: true });
    NodeFS.writeFileSync(writeSummaryPath, markdown, "utf8");
  }

  if (outputJson) {
    console.log(JSON.stringify(report, null, 2));
  } else {
    console.log(markdown);
  }

  if (failOnUpdates && (report.portableCount > 0 || report.newReleases.length > 0)) {
    process.exitCode = 2;
  }
}

const isEntrypoint =
  process.argv[1] !== undefined &&
  NodePath.resolve(process.argv[1]) === NodeURL.fileURLToPath(import.meta.url);

if (isEntrypoint) {
  await main();
}
