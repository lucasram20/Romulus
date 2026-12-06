export interface EnvironmentLinkErrorPresentation {
  readonly message: string;
  /** Full refusal advice must stay unclamped so actionable remediation at the end stays visible. */
  readonly fullDescription: boolean;
}

export function formatEnvironmentLinkError(failure: unknown): EnvironmentLinkErrorPresentation {
  if (typeof failure === "string") {
    return { message: failure, fullDescription: true };
  }
  if (failure instanceof Error) {
    return { message: failure.message || String(failure), fullDescription: true };
  }
  if (typeof failure === "object" && failure !== null) {
    const record = failure as { readonly _tag?: unknown; readonly message?: unknown };
    const message =
      typeof record.message === "string" && record.message.trim() !== ""
        ? record.message
        : String(failure);
    const isPeerLinkError = record._tag === "PeerLinkError";
    return { message, fullDescription: isPeerLinkError || message.length > 0 };
  }
  return { message: String(failure), fullDescription: true };
}

export type McpServerTransportConfig =
  | {
      readonly type: "http";
      readonly url: string;
      readonly headers?: ReadonlyArray<readonly [string, string]>;
    }
  | {
      readonly type: "stdio";
      readonly command: string;
      readonly args: ReadonlyArray<string>;
      readonly env?: ReadonlyArray<readonly [string, string]>;
    };

export interface McpServerDraft {
  readonly name: string;
  readonly kind: "http" | "stdio";
  readonly url?: string;
  readonly command?: string;
  readonly args?: ReadonlyArray<string>;
}

export type McpServerDraftProblem =
  | { readonly field: "name"; readonly reason: "missing" | "invalid" | "duplicate" }
  | { readonly field: "url"; readonly reason: "missing" | "invalid" }
  | { readonly field: "command"; readonly reason: "missing" };

const MCP_SERVER_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
const ENV_VAR_REFERENCE =
  /\$(?:\{(?:env:)?[A-Za-z_][A-Za-z0-9_]*(?::-[^}]*)?\}|[A-Za-z_][A-Za-z0-9_]*)/g;
const FULL_ENV_VAR_REFERENCE =
  /^\$(?:\{(?:env:)?[A-Za-z_][A-Za-z0-9_]*(?::-[^}]*)?\}|[A-Za-z_][A-Za-z0-9_]*)$/;

/**
 * Validates HTTP(S) MCP server URLs, allowing `$VAR`, `${VAR}`, `${VAR:-default}`,
 * and `${env:VAR}` placeholders that the server expands at session startup.
 */
export function isValidMcpServerUrl(rawUrl: string): boolean {
  const url = rawUrl.trim();
  if (url.length === 0) return false;
  if (/\$\{[^}]*$/.test(url) || /\$\{\s*\}/.test(url)) return false;

  const leadingMatch = new RegExp(ENV_VAR_REFERENCE.source).exec(url);
  if (leadingMatch && leadingMatch.index === 0) {
    const rest = url.slice(leadingMatch[0].length);
    const substitutedRest = rest.replace(ENV_VAR_REFERENCE, (_, offset: number) =>
      /:\d*$/.test(rest.slice(0, offset)) ? "0" : "x",
    );
    if (/\s/.test(substitutedRest)) return false;
    const candidate = `https://example.invalid${substitutedRest}`;
    return URL.canParse(candidate);
  }

  // Ports need digits while numeric last host labels (`mcp.0`) fail IPv4 parsing.
  const filled = url.replace(ENV_VAR_REFERENCE, (_, offset: number) =>
    /:\d*$/.test(url.slice(0, offset)) ? "0" : "x",
  );
  if (/\s/.test(filled)) return false;
  if (!URL.canParse(filled)) return false;
  return /^https?:$/.test(new URL(filled).protocol);
}

export function validateMcpServerDraft(
  draft: McpServerDraft,
  takenNames: ReadonlySet<string> = new Set(),
): McpServerDraftProblem | undefined {
  const name = draft.name.trim();
  if (name.length === 0) return { field: "name", reason: "missing" };
  if (!MCP_SERVER_NAME.test(name)) return { field: "name", reason: "invalid" };
  if (takenNames.has(name)) return { field: "name", reason: "duplicate" };

  if (draft.kind === "stdio") {
    if ((draft.command ?? "").trim().length === 0) {
      return { field: "command", reason: "missing" };
    }
    return undefined;
  }

  const url = (draft.url ?? "").trim();
  if (url.length === 0) return { field: "url", reason: "missing" };
  if (!isValidMcpServerUrl(url)) return { field: "url", reason: "invalid" };
  return undefined;
}

/** Compares stdio arguments element-by-element so distinct per-project args never collide. */
export function sameMcpTransportAddress(
  found: McpServerTransportConfig,
  saved: McpServerTransportConfig,
): boolean {
  if (found.type === "http" || saved.type === "http") {
    return found.type === "http" && saved.type === "http" && found.url === saved.url;
  }
  return (
    found.command === saved.command &&
    found.args.length === saved.args.length &&
    found.args.every((arg, index) => arg === saved.args[index])
  );
}

function transportVariables(
  transport: McpServerTransportConfig,
): ReadonlyArray<readonly [string, string]> {
  return transport.type === "stdio" ? (transport.env ?? []) : (transport.headers ?? []);
}

export function sameMcpTransportVariables(
  found: McpServerTransportConfig,
  saved: McpServerTransportConfig,
): boolean {
  const foundVars = transportVariables(found);
  const savedVars = transportVariables(saved);
  if (foundVars.length !== savedVars.length) return false;
  const savedMap = new Map<string, string>(savedVars);
  for (const [key, value] of foundVars) {
    if (!savedMap.has(key)) return false;
    const savedValue = savedMap.get(key) ?? "";
    const foundIsRef = FULL_ENV_VAR_REFERENCE.test(value.trim());
    const savedIsRef = FULL_ENV_VAR_REFERENCE.test(savedValue.trim());
    if ((foundIsRef || savedIsRef) && value.trim() !== savedValue.trim()) {
      return false;
    }
  }
  return true;
}

export function normalizeMcpServerName(rawName: string): string {
  const sanitized = rawName
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^[^a-z0-9]+|-+$/g, "");
  return sanitized.length > 0 ? sanitized.slice(0, 64) : "mcp-server";
}

/**
 * Checks if a discovered MCP server is already saved with identical transport
 * arguments and variable bindings, keeping distinct per-project variants importable.
 */
export function isMcpServerAlreadyImported(
  discovered: { readonly name: string; readonly transport: McpServerTransportConfig },
  savedConfigs: Readonly<Record<string, { readonly transport: McpServerTransportConfig }>>,
): boolean {
  const base = normalizeMcpServerName(discovered.name);
  return Object.entries(savedConfigs).some(([savedName, config]) => {
    const matchesBase =
      savedName === base ||
      (savedName.startsWith(`${base}-`) && /^\d+$/.test(savedName.slice(base.length + 1)));
    return (
      matchesBase &&
      sameMcpTransportAddress(discovered.transport, config.transport) &&
      sameMcpTransportVariables(discovered.transport, config.transport)
    );
  });
}
