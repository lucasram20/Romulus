import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, test } from "bun:test";

import {
  ENVIRONMENT_DESCRIPTOR_PATH,
  HTTP_API_PREFIX,
  REQUEST_ID_HEADER,
  RPC_WS_PATH,
  applyWsHandshake,
  httpApiUrl,
  resolveRpcEndpoints,
  rpcSocketUrl,
  type EnvironmentBootstrapLike,
  type RpcEndpoints,
} from "~/rpc/endpoints";

/**
 * Single-origin endpoint resolution. Every case here injects the origin or the
 * desktop bootstraps explicitly, which is the whole point: the bundle reads no
 * build-time server URL, so one static artifact serves loopback, LAN,
 * Tailscale, and SSH-tunnelled origins alike.
 */

const TESTS_ROOT = fileURLToPath(new URL(".", import.meta.url));
const APP_ROOT = join(TESTS_ROOT, "..");
const ENDPOINTS_SOURCE = readFileSync(join(APP_ROOT, "src", "rpc", "endpoints.ts"), "utf8");

const DESKTOP_BOOTSTRAPS: ReadonlyArray<EnvironmentBootstrapLike> = [
  { id: "wsl:default", httpBaseUrl: "http://172.20.0.2:5733", wsBaseUrl: "ws://172.20.0.2:5733" },
  { id: "primary", httpBaseUrl: "http://127.0.0.1:5733/", wsBaseUrl: "ws://127.0.0.1:5733/" },
];

const LOOPBACK: RpcEndpoints = {
  httpBaseUrl: "http://127.0.0.1:5733",
  wsBaseUrl: "ws://127.0.0.1:5733",
  source: "desktop-bootstrap",
};

describe("resolveRpcEndpoints", () => {
  test("derives both bases from the page origin", () => {
    expect(resolveRpcEndpoints({ origin: "http://100.64.0.2:5733", tauriRuntime: false })).toEqual({
      httpBaseUrl: "http://100.64.0.2:5733",
      wsBaseUrl: "http://100.64.0.2:5733",
      source: "window-origin",
    });
  });

  test("strips a trailing slash from the origin", () => {
    expect(resolveRpcEndpoints({ origin: "https://rom.example.test/", tauriRuntime: false })).toEqual(
      {
        httpBaseUrl: "https://rom.example.test",
        wsBaseUrl: "https://rom.example.test",
        source: "window-origin",
      },
    );
  });

  test("prefers the primary desktop bootstrap inside Tauri", () => {
    expect(
      resolveRpcEndpoints({ origin: "tauri://localhost", bootstraps: DESKTOP_BOOTSTRAPS, tauriRuntime: true }),
    ).toEqual({
      httpBaseUrl: "http://127.0.0.1:5733",
      wsBaseUrl: "ws://127.0.0.1:5733",
      source: "desktop-bootstrap",
    });
  });

  test("ignores desktop bootstraps outside the Tauri runtime", () => {
    expect(
      resolveRpcEndpoints({ origin: "http://127.0.0.1:5733", bootstraps: DESKTOP_BOOTSTRAPS, tauriRuntime: false }),
    ).toEqual({
      httpBaseUrl: "http://127.0.0.1:5733",
      wsBaseUrl: "http://127.0.0.1:5733",
      source: "window-origin",
    });
  });

  test("falls back to the first usable bootstrap when primary is absent", () => {
    const bootstraps: ReadonlyArray<EnvironmentBootstrapLike> = [
      { id: "broken", httpBaseUrl: null, wsBaseUrl: null },
      { id: "remote", httpBaseUrl: "http://10.0.0.5:5733", wsBaseUrl: "ws://10.0.0.5:5733" },
    ];
    expect(resolveRpcEndpoints({ origin: "tauri://localhost", bootstraps, tauriRuntime: true })).toEqual({
      httpBaseUrl: "http://10.0.0.5:5733",
      wsBaseUrl: "ws://10.0.0.5:5733",
      source: "desktop-bootstrap",
    });
  });

  test("skips a primary bootstrap that is missing one of its bases", () => {
    const bootstraps: ReadonlyArray<EnvironmentBootstrapLike> = [
      { id: "primary", httpBaseUrl: "http://127.0.0.1:5733", wsBaseUrl: null },
      { id: "fallback", httpBaseUrl: "http://10.0.0.9:5733", wsBaseUrl: "ws://10.0.0.9:5733" },
    ];
    expect(resolveRpcEndpoints({ origin: null, bootstraps, tauriRuntime: true })).toEqual({
      httpBaseUrl: "http://10.0.0.9:5733",
      wsBaseUrl: "ws://10.0.0.9:5733",
      source: "desktop-bootstrap",
    });
  });

  test("returns null when nothing can name an origin", () => {
    expect(resolveRpcEndpoints({ origin: null, tauriRuntime: true })).toBeNull();
    expect(resolveRpcEndpoints({ origin: null, tauriRuntime: false })).toBeNull();
    expect(
      resolveRpcEndpoints({
        origin: null,
        bootstraps: [{ id: "primary", httpBaseUrl: null, wsBaseUrl: null }],
        tauriRuntime: true,
      }),
    ).toBeNull();
  });

  test("defaults to the window origin when no input is passed", () => {
    // Unit tests run without a DOM, so the default resolution has no origin.
    expect(resolveRpcEndpoints({ tauriRuntime: false })).toBeNull();
  });
});

describe("socket and HTTP URLs", () => {
  test("the websocket URL carries the handshake parameters", () => {
    const url = new URL(rpcSocketUrl(LOOPBACK));
    expect(url.pathname).toBe(RPC_WS_PATH);
    expect(url.protocol).toBe("ws:");
    expect(url.searchParams.get("orchestrationProtocol")).toBe("2");
    expect(url.searchParams.get("clientCapabilities")).toBe(
      "settingsSecretReferences,httpUsageLimitSources",
    );
    expect(url.searchParams.get("frameParts")).toBe("1");
  });

  test("applyWsHandshake is idempotent", () => {
    const once = applyWsHandshake(new URL("ws://127.0.0.1:5733/ws"));
    const twice = applyWsHandshake(once);
    expect(twice.toString()).toBe(once.toString());
  });

  test("API urls join the single origin", () => {
    expect(httpApiUrl(LOOPBACK, "/api/orchestration/shell").toString()).toBe(
      "http://127.0.0.1:5733/api/orchestration/shell",
    );
    expect(httpApiUrl(LOOPBACK, ENVIRONMENT_DESCRIPTOR_PATH).toString()).toBe(
      "http://127.0.0.1:5733/.well-known/t3/environment",
    );
  });

  test("refuses paths outside the API surface", () => {
    expect(() => httpApiUrl(LOOPBACK, "/etc/passwd")).toThrow(/Refusing non-API path/);
    expect(() => httpApiUrl(LOOPBACK, "api/orchestration/shell")).toThrow(/Refusing non-API path/);
    expect(() => httpApiUrl(LOOPBACK, "//evil.test/api")).toThrow(/Refusing non-API path/);
  });

  test("the well-known constants stay pinned", () => {
    expect(RPC_WS_PATH).toBe("/ws");
    expect(HTTP_API_PREFIX).toBe("/api");
    expect(ENVIRONMENT_DESCRIPTOR_PATH).toBe("/.well-known/t3/environment");
    expect(REQUEST_ID_HEADER).toBe("x-t3-request-id");
  });
});

describe("no build-time server origins", () => {
  test("endpoint resolution never reads bundler env vars", () => {
    expect(ENDPOINTS_SOURCE).not.toMatch(/VITE_HTTP_URL|VITE_WS_URL/);
    expect(ENDPOINTS_SOURCE).not.toMatch(/import\.meta\.env/);
    expect(ENDPOINTS_SOURCE).not.toMatch(/process\.env/);
  });

  test("the resolved origin always comes from injected runtime input", () => {
    const origin = resolveRpcEndpoints({ origin: "https://tailnet.example.test", tauriRuntime: false });
    expect(origin?.httpBaseUrl).toBe("https://tailnet.example.test");
    expect(origin?.source).toBe("window-origin");
  });
});
