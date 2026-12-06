import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import { describe, expect, test } from "bun:test";

/**
 * Shell composition guardrails: Tauri bridge installs before first render,
 * DesktopBrowserHost stays outside the router, and no continuous repaints exist.
 */

const TESTS_ROOT = NodeURL.fileURLToPath(new URL(".", import.meta.url));
const APP_ROOT = NodePath.join(TESTS_ROOT, "..");
const SRC_ROOT = NodePath.join(APP_ROOT, "src");
const SOURCE_EXTENSIONS = /\.(ts|tsx|css|astro)$/;

function listFiles(root: string): Array<string> {
  const files: Array<string> = [];
  const walk = (dir: string): void => {
    for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
      const full = NodePath.join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (SOURCE_EXTENSIONS.test(entry.name)) files.push(full);
    }
  };
  walk(root);
  return files;
}

function read(relativePath: string): string {
  return NodeFS.readFileSync(NodePath.join(APP_ROOT, relativePath), "utf8");
}

const SOURCE_FILES = listFiles(SRC_ROOT);
const APP_SHELL = read("src/components/RomulusApp.tsx");

describe("RomulusApp composition", () => {
  test("installs the Tauri bridge before anything renders", () => {
    expect(APP_SHELL).toContain("installTauriDesktopBridge");
    // A lazy useState initializer runs during the first render, so children
    // already see window.desktopBridge.
    expect(APP_SHELL).toMatch(/useState<[\w\s|]*>\(\(\) => installTauriDesktopBridge\(\)\)/);
    expect(APP_SHELL).not.toMatch(/await installTauriDesktopBridge/);
  });

  test("imports the bridge from the Tauri module, not an Electron shim", () => {
    expect(APP_SHELL).toContain('from "~/bridge/tauriDesktopBridge"');
    expect(APP_SHELL).not.toMatch(/electron/i);
  });

  test("renders the desktop browser host outside the router", () => {
    const providerAt = APP_SHELL.indexOf("<RomulusRouterProvider");
    const hostAt = APP_SHELL.indexOf("<DesktopBrowserHost");
    expect(providerAt).toBeGreaterThan(-1);
    expect(hostAt).toBeGreaterThan(providerAt);
  });

  test("keeps every shell surface inside the i18n provider", () => {
    const providerAt = APP_SHELL.indexOf("<I18nProvider>");
    expect(providerAt).toBeGreaterThan(-1);
    for (const surface of [
      "<RomulusRouterProvider",
      "<DesktopBrowserHost",
      "<CommandPalette",
      "<QuitHoldOverlay",
    ]) {
      expect(APP_SHELL.indexOf(surface)).toBeGreaterThan(providerAt);
    }
  });

  test("starts the workspace connection from an effect and disposes it", () => {
    expect(APP_SHELL).toContain("revealWindow");
    expect(APP_SHELL).toContain("workspaceConnection.start(bridge)");
    expect(APP_SHELL).toMatch(/return workspaceConnection\.start\(bridge\)/);
  });

  test("no router module mounts the desktop host", () => {
    for (const file of SOURCE_FILES.filter((candidate) => /router/.test(candidate))) {
      const text = NodeFS.readFileSync(file, "utf8");
      expect(text).not.toContain("DesktopBrowserHost");
    }
  });
});

describe("no continuous repaint", () => {
  test("no CSS animation or keyframes anywhere in the shell", () => {
    const offenders = SOURCE_FILES.filter((file) =>
      /@keyframes|animation:|animation-name|animate-(spin|ping|pulse|bounce)/.test(
        NodeFS.readFileSync(file, "utf8"),
      ),
    );
    expect(offenders).toEqual([]);
  });

  test("no requestAnimationFrame or repeating timers", () => {
    const offenders = SOURCE_FILES.filter((file) =>
      /requestAnimationFrame|setInterval/.test(NodeFS.readFileSync(file, "utf8")),
    );
    expect(offenders).toEqual([]);
  });
});

describe("static entry points", () => {
  test("only the app shell and the epub preview mount a client island", () => {
    const pages = ["index.astro", "epub-preview.astro", "privacy.astro", "licenses.astro"];
    const clientOnly = pages.filter((page) =>
      NodeFS.readFileSync(NodePath.join(SRC_ROOT, "pages", page), "utf8").includes(
        'client:only="react"',
      ),
    );
    expect(clientOnly).toEqual(["index.astro", "epub-preview.astro"]);
  });

  test("every page renders through the shared layout", () => {
    for (const page of NodeFS.readdirSync(NodePath.join(SRC_ROOT, "pages"))) {
      expect(NodeFS.readFileSync(NodePath.join(SRC_ROOT, "pages", page), "utf8")).toContain(
        "BaseLayout",
      );
    }
  });

  test("the layout boots the theme synchronously and sets no-referrer", () => {
    const layout = read("src/layouts/BaseLayout.astro");
    expect(layout).toContain('name="referrer" content="no-referrer"');
    expect(layout).toContain("rom-theme");
    expect(layout).toMatch(/<script is:inline>/);
    expect(layout).toContain("prefers-color-scheme: dark");
  });
});
