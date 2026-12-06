import { describe, expect, test } from "bun:test";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { renderToStaticMarkup } from "react-dom/server";

import { SettingsView } from "~/components/SettingsView";
import { WorkspaceView } from "~/components/WorkspaceView";
import { createRomRouter } from "~/routes/router";
import {
  HIDDEN_NAV_ENTRIES_STORAGE_KEY,
  createHiddenNavEntriesStore,
  parseHiddenNavEntries,
  readHiddenNavEntries,
  toggleNavEntryVisibility,
  visibleNavEntries,
} from "~/state/hiddenNavEntries";
import {
  formatEnvironmentLinkError,
  isMcpServerAlreadyImported,
  isValidMcpServerUrl,
  sameMcpTransportAddress,
  validateMcpServerDraft,
  type McpServerTransportConfig,
} from "~/state/settingsHelpers";

class MemoryStorage {
  readonly data = new Map<string, string>();
  getItem(key: string): string | null {
    return this.data.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    this.data.set(key, value);
  }
}

describe("environment link refusal errors", () => {
  test("preserves full error advice and renders it unclamped in SettingsView", async () => {
    const longAdvice =
      "Peer refused link request because remote linking is disabled on host devbox. " +
      "To enable linking, open Romulus on devbox, go to Settings > Remote exposure, " +
      "enable peer linking, and restart the pairing handshake with a fresh code.";
    const formatted = formatEnvironmentLinkError({
      _tag: "PeerLinkError",
      message: longAdvice,
    });
    expect(formatted.fullDescription).toBe(true);
    expect(formatted.message).toBe(longAdvice);

    const router = createRomRouter(createMemoryHistory({ initialEntries: ["/settings"] }));
    await router.load();
    const html = renderToStaticMarkup(
      <RouterProvider
        router={router}
        InnerWrap={() => (
          <SettingsView initialLinkError={{ _tag: "PeerLinkError", message: longAdvice }} />
        )}
      />,
    );
    expect(html.replace(/&gt;/g, ">")).toContain(longAdvice);
    expect(html).toContain('data-full-description="true"');
    expect(html).not.toMatch(/environment-link-error[\s\S]*line-clamp-/);
  });
});

describe("MCP server URL environment variable validation", () => {
  test("accepts http(s) URLs with $VAR, ${VAR}, ${VAR:-default}, and ${env:VAR}", () => {
    expect(isValidMcpServerUrl("https://tracker.example/mcp")).toBe(true);
    expect(isValidMcpServerUrl("http://127.0.0.1:8787/mcp")).toBe(true);
    expect(isValidMcpServerUrl("${MCP_URL}")).toBe(true);
    expect(isValidMcpServerUrl("$MCP_URL")).toBe(true);
    expect(isValidMcpServerUrl("${MCP_URL:-https://tracker.example/mcp}")).toBe(true);
    expect(isValidMcpServerUrl("${env:MCP_URL}/v1/mcp")).toBe(true);
    expect(isValidMcpServerUrl("https://mcp.${MCP_DOMAIN}:${MCP_PORT}/mcp")).toBe(true);
    expect(isValidMcpServerUrl("https://mcp.1${MCP_DOMAIN}:8${MCP_PORT}/mcp")).toBe(true);
    expect(isValidMcpServerUrl("https://mcp.$MCP_DOMAIN:$MCP_PORT/mcp")).toBe(true);
  });

  test("rejects missing schemes, non-http schemes, malformed placeholders, and whitespace", () => {
    expect(isValidMcpServerUrl("")).toBe(false);
    expect(isValidMcpServerUrl("tracker.example/mcp?token=${MCP_TOKEN}")).toBe(false);
    expect(isValidMcpServerUrl("ftp://tracker.example/mcp")).toBe(false);
    expect(isValidMcpServerUrl("javascript:alert(1)")).toBe(false);
    expect(isValidMcpServerUrl("${}")).toBe(false);
    expect(isValidMcpServerUrl("https://mcp.${UNCLOSED")).toBe(false);
    expect(isValidMcpServerUrl("${MCP_URL} trailing words")).toBe(false);
  });

  test("validateMcpServerDraft checks name and URL cleanly", () => {
    expect(
      validateMcpServerDraft(
        { name: "tracker", kind: "http", url: "${MCP_URL:-https://tracker.example/mcp}" },
        new Set(),
      ),
    ).toBeUndefined();
    expect(
      validateMcpServerDraft(
        { name: "tracker", kind: "http", url: "https://tracker.example/mcp" },
        new Set(["tracker"]),
      ),
    ).toEqual({ field: "name", reason: "duplicate" });
    expect(
      validateMcpServerDraft(
        { name: "tracker", kind: "http", url: "tracker.example/mcp?token=${MCP_TOKEN}" },
        new Set(),
      ),
    ).toEqual({ field: "url", reason: "invalid" });
  });
});

describe("per-project MCP server argument deduplication", () => {
  test("compares stdio arguments element-by-element so distinct project args stay importable", () => {
    const projectA: McpServerTransportConfig = {
      type: "stdio",
      command: "npx",
      args: ["-y", "@mcp/fs", "--root", "/repo/alpha"],
    };
    const projectB: McpServerTransportConfig = {
      type: "stdio",
      command: "npx",
      args: ["-y", "@mcp/fs", "--root", "/repo/beta"],
    };
    const groupedArg: McpServerTransportConfig = {
      type: "stdio",
      command: "my-mcp",
      args: ["a b"],
    };
    const splitArgs: McpServerTransportConfig = {
      type: "stdio",
      command: "my-mcp",
      args: ["a", "b"],
    };

    expect(sameMcpTransportAddress(groupedArg, splitArgs)).toBe(false);

    const saved = { fs: { transport: projectA } };
    expect(isMcpServerAlreadyImported({ name: "fs", transport: projectA }, saved)).toBe(true);
    expect(isMcpServerAlreadyImported({ name: "fs", transport: projectB }, saved)).toBe(false);
  });

  test("SettingsView marks identical servers imported and keeps different-arg projects importable", async () => {
    const projectA: McpServerTransportConfig = {
      type: "stdio",
      command: "npx",
      args: ["mcp-server", "--root", "/repo/alpha"],
    };
    const projectB: McpServerTransportConfig = {
      type: "stdio",
      command: "npx",
      args: ["mcp-server", "--root", "/repo/beta"],
    };

    const router = createRomRouter(createMemoryHistory({ initialEntries: ["/settings"] }));
    await router.load();
    const html = renderToStaticMarkup(
      <RouterProvider
        router={router}
        InnerWrap={() => (
          <SettingsView
            initialMcpServers={{ filesystem: { transport: projectA } }}
            discoveredMcpServers={[
              { id: "d1", name: "filesystem", projectLabel: "alpha", transport: projectA },
              { id: "d2", name: "filesystem", projectLabel: "beta", transport: projectB },
            ]}
          />
        )}
      />,
    );
    expect(html).toContain('data-mcp-imported="true"');
    expect(html).toContain('data-mcp-imported="false"');
  });
});

describe("hidden navigation entries", () => {
  test("persists under rom.hiddenNavEntries and filters unknown entries", () => {
    const storage = new MemoryStorage();
    expect(HIDDEN_NAV_ENTRIES_STORAGE_KEY).toBe("rom.hiddenNavEntries");
    expect(parseHiddenNavEntries(["usage", "bogus", "pullRequests", "usage"])).toEqual([
      "pullRequests",
      "usage",
    ]);

    const store = createHiddenNavEntriesStore(storage);
    expect(visibleNavEntries(store.getState().hiddenEntries)).toEqual([
      "pullRequests",
      "issues",
      "usage",
    ]);

    store.getState().setEntryVisible("usage", false);
    expect(store.getState().hiddenEntries).toEqual(["usage"]);
    expect(readHiddenNavEntries(storage)).toEqual(["usage"]);
    expect(visibleNavEntries(store.getState().hiddenEntries)).toEqual(["pullRequests", "issues"]);

    expect(toggleNavEntryVisibility(["usage"], "issues", false)).toEqual(["issues", "usage"]);
    expect(toggleNavEntryVisibility(["issues", "usage"], "issues", true)).toEqual(["usage"]);

    store.getState().showAll();
    expect(store.getState().hiddenEntries).toEqual([]);
  });

  test("WorkspaceView hides configured entries while keeping Settings visible", async () => {
    const storage = new MemoryStorage();
    const navStore = createHiddenNavEntriesStore(storage);
    navStore.getState().setEntryVisible("issues", false);
    navStore.getState().setEntryVisible("usage", false);

    const router = createRomRouter(createMemoryHistory({ initialEntries: ["/"] }));
    await router.load();
    const html = renderToStaticMarkup(
      <RouterProvider router={router} InnerWrap={() => <WorkspaceView navStore={navStore} />} />,
    );
    expect(html).toContain('data-nav-entry="pullRequests"');
    expect(html).not.toContain('data-nav-entry="issues"');
    expect(html).not.toContain('data-nav-entry="usage"');
    expect(html).toContain("Settings");
  });
});
