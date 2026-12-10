import { describe, expect, it } from "bun:test";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const TESTS_DIR = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const REPO_ROOT = NodePath.resolve(TESTS_DIR, "..", "..", "..");

function collectFiles(dir: string, exts: ReadonlySet<string>): string[] {
  const out: string[] = [];
  for (const entry of NodeFS.readdirSync(dir)) {
    const full = NodePath.join(dir, entry);
    const stat = NodeFS.statSync(full);
    if (stat.isDirectory()) {
      if (entry === "node_modules" || entry === "dist" || entry === "target") {
        continue;
      }
      out.push(...collectFiles(full, exts));
    } else if (exts.has(NodePath.extname(entry))) {
      out.push(full);
    }
  }
  return out;
}

describe("Milestone 2 cross-surface parity guards", () => {
  it("keeps 121/121 exact Tauri IPC command parity between web-astro and rom-desktop", () => {
    const tsSource = NodeFS.readFileSync(
      NodePath.join(REPO_ROOT, "apps/web-astro/src/bridge/tauriDesktopBridge.ts"),
      "utf8",
    );
    const rsSource = NodeFS.readFileSync(
      NodePath.join(REPO_ROOT, "apps/desktop-tauri/src-tauri/src/lib.rs"),
      "utf8",
    );

    const tsCommands = new Set(
      [...tsSource.matchAll(/["']((?:desktop|preview)_[a-z0-9_]+)["']/g)].map((m) => m[1]),
    );
    const rsConstBlock =
      rsSource.split("pub const ALL_REGISTERED_COMMANDS")[1]?.split("];")[0] ?? "";
    const rsConstCommands = new Set([...rsConstBlock.matchAll(/"([a-z0-9_]+)"/g)].map((m) => m[1]));
    const rsHandlerBlock = rsSource.split("tauri::generate_handler![")[1]?.split("])")[0] ?? "";
    const rsHandlerCommands = new Set(
      [...rsHandlerBlock.matchAll(/::([a-z0-9_]+)\s*,/g)].map((m) => m[1]),
    );

    expect(tsCommands.size).toBe(121);
    expect(rsConstCommands.size).toBe(121);
    expect(rsHandlerCommands.size).toBe(121);
    expect([...tsCommands].filter((cmd) => !rsConstCommands.has(cmd))).toEqual([]);
    expect([...rsConstCommands].filter((cmd) => !tsCommands.has(cmd))).toEqual([]);
    expect([...rsConstCommands].filter((cmd) => !rsHandlerCommands.has(cmd))).toEqual([]);
    expect([...rsHandlerCommands].filter((cmd) => !rsConstCommands.has(cmd))).toEqual([]);
  });

  it("keeps golden WS RPC (268) and HTTP (60) catalogs aligned with rom-protocol & rom-server", () => {
    const wsCatalog = JSON.parse(
      NodeFS.readFileSync(
        NodePath.join(REPO_ROOT, "crates/rom-protocol/fixtures/rpc-golden/ws-rpc-catalog.json"),
        "utf8",
      ),
    ) as {
      count: number;
      streamCount: number;
      unaryCount: number;
      methods: Array<{ tag: string }>;
    };
    const httpCatalog = JSON.parse(
      NodeFS.readFileSync(
        NodePath.join(
          REPO_ROOT,
          "crates/rom-protocol/fixtures/rpc-golden/environment-http-catalog.json",
        ),
        "utf8",
      ),
    ) as { count: number; endpoints: Array<{ method: string; path: string }> };

    expect(wsCatalog.count).toBe(268);
    expect(wsCatalog.methods.length).toBe(268);
    expect(wsCatalog.streamCount).toBe(34);
    expect(wsCatalog.unaryCount).toBe(234);

    expect(httpCatalog.count).toBe(60);
    expect(httpCatalog.endpoints.length).toBe(60);
  });

  it("keeps apps/mobile unchanged on React Native / Expo with zero Tauri or telemetry deps", () => {
    const mobilePkg = JSON.parse(
      NodeFS.readFileSync(NodePath.join(REPO_ROOT, "apps/mobile/package.json"), "utf8"),
    ) as {
      dependencies?: Record<string, string>;
      devDependencies?: Record<string, string>;
    };
    const allDeps: Record<string, string> = {
      ...mobilePkg.dependencies,
      ...mobilePkg.devDependencies,
    };

    expect(allDeps.expo).toBeDefined();
    expect(allDeps["react-native"]).toBeDefined();
    expect(allDeps["@t3tools/contracts"]).toBeDefined();
    expect(allDeps["@t3tools/client-runtime"]).toBeDefined();
    expect(Object.keys(allDeps).filter((k) => k.startsWith("@tauri-apps/"))).toEqual([]);
    expect(allDeps[["expo", "observe"].join("-")]).toBeUndefined();
  });

  it("never bakes VITE_HTTP_URL or VITE_WS_URL into web-astro or desktop-tauri sources", () => {
    const sourceFiles = [
      ...collectFiles(
        NodePath.join(REPO_ROOT, "apps/web-astro/src"),
        new Set([".ts", ".tsx", ".astro", ".js", ".mjs"]),
      ),
      ...collectFiles(
        NodePath.join(REPO_ROOT, "apps/desktop-tauri/src-tauri/src"),
        new Set([".rs"]),
      ),
    ];

    const offenders: string[] = [];
    for (const file of sourceFiles) {
      const content = NodeFS.readFileSync(file, "utf8");
      if (/\bVITE_(?:HTTP|WS)_URL\b/.test(content)) {
        offenders.push(NodePath.relative(REPO_ROOT, file));
      }
    }
    expect(offenders).toEqual([]);
  });
});
