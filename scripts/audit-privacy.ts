#!/usr/bin/env node
// @effect-diagnostics nodeBuiltinImport:off
// @effect-diagnostics globalConsole:off
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

const REPO_ROOT = NodePath.resolve(import.meta.dirname, "..");
const SCAN_DIRS = ["apps", "packages", "native", "crates"] as const;
const SKIP_DIRS = new Set([
  "node_modules",
  "dist",
  "dist-electron",
  "target",
  ".git",
  ".turbo",
  "Vendor",
  "build",
]);
const TEXT_EXTENSIONS = new Set([
  ".ts",
  ".tsx",
  ".astro",
  ".js",
  ".mjs",
  ".cjs",
  ".json",
  ".jsonc",
  ".yml",
  ".yaml",
  ".rs",
  ".c",
  ".h",
  ".swift",
  ".kt",
  ".java",
  ".html",
  ".xml",
  ".toml",
  ".webmanifest",
]);

interface AuditRule {
  readonly id: string;
  readonly description: string;
  readonly pattern: RegExp;
  readonly fileFilter?: (relPath: string) => boolean;
}

const RULES: ReadonlyArray<AuditRule> = [
  {
    id: "no-t3-ingest-host",
    description: "Banned upstream telemetry ingest host (ingest.t3.codes)",
    pattern: /ingest\.t3\.codes/i,
  },
  {
    id: "no-posthog-key",
    description: "Banned hardcoded PostHog project key (phc_...)",
    pattern: /phc_[A-Za-z0-9]{10,}/,
  },
  {
    id: "no-axiom-export",
    description: "Banned Axiom relay trace export endpoint or header",
    pattern: /api\.axiom\.co|X-Axiom-Dataset/i,
  },
  {
    id: "no-expo-observe",
    description: "Banned expo-observe mobile crash reporting dependency or call",
    pattern: /\bexpo-observe\b|Observe\.reportError|Observe\.dispatchEvents/,
  },
  {
    id: "no-upstream-raw-manifest",
    description: "Banned raw.githubusercontent.com/pingdotgg/t3code startup fetch",
    pattern: /raw\.githubusercontent\.com\/pingdotgg\/t3code/i,
  },
  {
    id: "no-upstream-expo-ota",
    description: "Banned upstream T3 Code Expo OTA updates endpoint",
    pattern: /u\.expo\.dev\/d763fcb8-d37c-41ea-a773-b54a0ab4a454/i,
  },
  {
    id: "no-upstream-legal-or-store-links",
    description:
      "Banned upstream T3 Code legal, privacy policy, download, installer, or app store URL",
    pattern:
      /t3\.codes\/(?:privacy-policy|legal|terms-of-service|security-policy|download|install\.(?:sh|ps1))|apps\.apple\.com\/[^\s"']*t3-code|play\.google\.com\/[^\s"']*com\.t3tools\.t3code/i,
  },
  {
    id: "no-auth-file-in-telemetry",
    description: "Banned external provider auth file access inside telemetry/observability modules",
    pattern: /\.claude\.json|\.codex[\\/]+auth\.json/,
    fileFilter: (relPath) =>
      /(?:^|\/)(?:telemetry|observability)\//.test(relPath) &&
      !/\.test\.[cm]?[jt]sx?$/.test(relPath),
  },
];

function collectFiles(dir: string, out: Array<string>): void {
  if (!NodeFS.existsSync(dir)) return;
  for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
    if (SKIP_DIRS.has(entry.name)) continue;
    const full = NodePath.join(dir, entry.name);
    if (entry.isDirectory()) {
      collectFiles(full, out);
    } else if (TEXT_EXTENSIONS.has(NodePath.extname(entry.name).toLowerCase())) {
      out.push(full);
    }
  }
}

const files: Array<string> = [];
for (const dir of SCAN_DIRS) {
  collectFiles(NodePath.join(REPO_ROOT, dir), files);
}

interface Violation {
  readonly ruleId: string;
  readonly description: string;
  readonly file: string;
  readonly line: number;
  readonly snippet: string;
}

const violations: Array<Violation> = [];

for (const fullPath of files) {
  const relPath = NodePath.relative(REPO_ROOT, fullPath).replace(/\\/g, "/");
  let content: string;
  try {
    content = NodeFS.readFileSync(fullPath, "utf8");
  } catch {
    continue;
  }

  const lines = content.split(/\r?\n/);
  for (const rule of RULES) {
    if (rule.fileFilter && !rule.fileFilter(relPath)) continue;
    for (let index = 0; index < lines.length; index += 1) {
      const line = lines[index] ?? "";
      if (rule.pattern.test(line)) {
        violations.push({
          ruleId: rule.id,
          description: rule.description,
          file: relPath,
          line: index + 1,
          snippet: line.trim().slice(0, 140),
        });
      }
    }
  }
}

if (violations.length > 0) {
  console.error(`Privacy audit FAILED with ${violations.length} violation(s):`);
  for (const violation of violations) {
    console.error(
      `  [${violation.ruleId}] ${violation.file}:${violation.line} — ${violation.description}\n    ${violation.snippet}`,
    );
  }
  process.exit(1);
}

console.log(`Privacy audit PASSED: 0 violations across ${files.length} files.`);
