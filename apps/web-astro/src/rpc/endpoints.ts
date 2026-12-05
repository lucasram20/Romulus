import { isTauriRuntime } from "~/bridge/environment";

/**
 * Single-origin endpoint resolution for the Effect-RPC transport.
 *
 * Web builds derive everything from `window.location.origin`; the Tauri desktop
 * shell derives it from the environment bootstraps its Rust host injected over
 * IPC. No bundler env var ever names a server origin, so LAN, Tailscale, SSH
 * tunnel, and relay serving all work from the same static bundle.
 */

/** Path the WebSocket RPC transport upgrades on. */
export const RPC_WS_PATH = "/ws";

/** Prefix of every HTTP API route the environment serves. */
export const HTTP_API_PREFIX = "/api";

/** Well-known path the environment descriptor is served from. */
export const ENVIRONMENT_DESCRIPTOR_PATH = "/.well-known/t3/environment";

/** Response header carrying a request's server-assigned request id. */
export const REQUEST_ID_HEADER = "x-t3-request-id";

/**
 * Minimal shape the client needs from `DesktopEnvironmentBootstrap`
 * (`packages/contracts/src/ipc.ts`); kept structural for injectability.
 */
export interface EnvironmentBootstrapLike {
  readonly id: string;
  readonly httpBaseUrl: string | null;
  readonly wsBaseUrl: string | null;
}

/** Resolved transport endpoints for one environment. */
export interface RpcEndpoints {
  /** Base URL for HTTP API calls, without a trailing slash. */
  readonly httpBaseUrl: string;
  /** Base URL for the `/ws` upgrade, without a trailing slash. */
  readonly wsBaseUrl: string;
  /** How the bases were derived. */
  readonly source: "window-origin" | "desktop-bootstrap";
}

export interface ResolveEndpointsInput {
  /** `window.location.origin` when a DOM is present. */
  readonly origin?: string | null;
  /** Bootstraps from `window.desktopBridge.getLocalEnvironmentBootstraps()`. */
  readonly bootstraps?: readonly EnvironmentBootstrapLike[];
  /** Whether the bundle runs inside the Tauri desktop shell. */
  readonly tauriRuntime?: boolean;
}

/**
 * The bootstrap the desktop shell routes the primary local environment
 * through; WSL backends use their own ids and only matter when enabled.
 */
const PRIMARY_BOOTSTRAP_IDS: ReadonlyArray<string> = ["primary", "wsl:default"];

function bootstrapWithBases(
  bootstraps: readonly EnvironmentBootstrapLike[],
): EnvironmentBootstrapLike | null {
  for (const id of PRIMARY_BOOTSTRAP_IDS) {
    const primary = bootstraps.find((bootstrap) => bootstrap.id === id);
    if (primary?.httpBaseUrl && primary.wsBaseUrl) return primary;
  }
  return bootstraps.find((bootstrap) => bootstrap.httpBaseUrl && bootstrap.wsBaseUrl) ?? null;
}

/**
 * Resolves the transport endpoints from the current runtime: desktop
 * bootstraps when inside Tauri, otherwise this page's own origin. A desktop
 * runtime whose host has not published usable bootstraps falls back to the
 * window origin so local serving still connects.
 */
export function resolveRpcEndpoints(input: ResolveEndpointsInput = {}): RpcEndpoints | null {
  const origin = input.origin ?? (typeof window === "undefined" ? null : window.location.origin);
  const tauriRuntime = input.tauriRuntime ?? isTauriRuntime();
  const bootstrap =
    tauriRuntime && input.bootstraps ? bootstrapWithBases(input.bootstraps) : null;
  if (bootstrap?.httpBaseUrl && bootstrap.wsBaseUrl) {
    return {
      httpBaseUrl: stripTrailingSlash(bootstrap.httpBaseUrl),
      wsBaseUrl: stripTrailingSlash(bootstrap.wsBaseUrl),
      source: "desktop-bootstrap",
    };
  }
  if (origin) {
    return {
      httpBaseUrl: stripTrailingSlash(origin),
      wsBaseUrl: stripTrailingSlash(origin),
      source: "window-origin",
    };
  }
  return null;
}

/**
 * Appends the `/ws` handshake parameters: this client's orchestration
 * protocol generation and the capabilities it understands, plus the
 * frame-parts marker for servers that split large frames.
 */
export function applyWsHandshake(socketUrl: URL): URL {
  socketUrl.searchParams.set("orchestrationProtocol", "2");
  socketUrl.searchParams.set("clientCapabilities", "settingsSecretReferences,httpUsageLimitSources");
  socketUrl.searchParams.set("frameParts", "1");
  return socketUrl;
}

/** The full WebSocket URL for the RPC transport under these endpoints. */
export function rpcSocketUrl(endpoints: RpcEndpoints): string {
  return applyWsHandshake(new URL(`${endpoints.wsBaseUrl}${RPC_WS_PATH}`)).toString();
}

/** Joins an API path onto the HTTP base; paths must stay under the API prefix. */
export function httpApiUrl(endpoints: RpcEndpoints, path: string): URL {
  if (!path.startsWith(HTTP_API_PREFIX) && !path.startsWith("/.well-known/")) {
    throw new Error(`Refusing non-API path: ${path}`);
  }
  return new URL(`${endpoints.httpBaseUrl}${path.startsWith("/") ? path : `/${path}`}`);
}

function stripTrailingSlash(url: string): string {
  return url.endsWith("/") ? url.slice(0, -1) : url;
}
