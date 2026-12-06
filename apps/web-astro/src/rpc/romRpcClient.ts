import { REQUEST_ID_HEADER, type RpcEndpoints, httpApiUrl, rpcSocketUrl } from "./endpoints";

/**
 * Self-contained Effect-RPC JSON client matching `crates/rom-protocol` framing
 * (`RpcSerialization.layerJson`) with zero `effect` runtime dependency.
 */

/** A caller-chosen request id: a string, or Effect's default numeric counter. */
export type RpcRequestId = string | number;

/** Header pairs travel as two-element JSON arrays in wire order. */
export type RpcHeaders = ReadonlyArray<readonly [string, string]>;

/** Frame a client may send. */
export type ClientFrame =
  | {
      readonly _tag: "Request";
      readonly id: RpcRequestId;
      readonly tag: string;
      readonly payload: unknown;
      readonly headers: RpcHeaders;
      readonly isNotification?: boolean;
      readonly discard?: boolean;
      readonly traceId?: string;
      readonly spanId?: string;
      readonly sampled?: boolean;
    }
  | { readonly _tag: "Ack"; readonly requestId: RpcRequestId }
  | { readonly _tag: "Interrupt"; readonly requestId: RpcRequestId }
  | { readonly _tag: "Ping" }
  | { readonly _tag: "Eof" };

/** One reason a request failed, as `effect/Exit` serializes a cause. */
export type RpcCauseItem =
  | { readonly _tag: "Fail"; readonly error: Record<string, unknown> }
  | { readonly _tag: "Die"; readonly defect: Record<string, unknown> }
  | { readonly _tag: "Interrupt"; readonly fiberId: number };

/** Terminal outcome of a request. */
export type RpcExit =
  | { readonly _tag: "Success"; readonly value: unknown }
  | { readonly _tag: "Failure"; readonly cause: ReadonlyArray<RpcCauseItem> };

/** Frame a server may send. */
export type ServerFrame =
  | {
      readonly _tag: "Chunk";
      readonly requestId: RpcRequestId;
      readonly values: ReadonlyArray<unknown>;
    }
  | { readonly _tag: "Exit"; readonly requestId: RpcRequestId; readonly exit: RpcExit }
  | { readonly _tag: "Defect"; readonly defect: Record<string, unknown> }
  | { readonly _tag: "Pong" }
  | {
      readonly _tag: "Request";
      readonly id: RpcRequestId;
      readonly tag: string;
      readonly payload: unknown;
      readonly headers: RpcHeaders;
      readonly isNotification?: boolean;
    };

export class RpcFrameError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "RpcFrameError";
  }
}

const CLIENT_TAGS: ReadonlyArray<string> = ["Request", "Ack", "Interrupt", "Ping", "Eof"];
const SERVER_TAGS: ReadonlyArray<string> = ["Chunk", "Exit", "Defect", "Pong", "Request"];

function asRecord(value: unknown): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new RpcFrameError("Frame is not an object");
  }
  return value as Record<string, unknown>;
}

function frameTag(frame: Record<string, unknown>): string {
  const tag = frame["_tag"];
  if (typeof tag !== "string") throw new RpcFrameError("Missing frame _tag");
  return tag;
}

function requestIdOf(frame: Record<string, unknown>, key: "id" | "requestId"): RpcRequestId {
  const value = frame[key];
  if (typeof value === "string" || typeof value === "number") return value;
  throw new RpcFrameError(`Missing ${key}`);
}

function decodeDirection(tag: string, allowed: ReadonlyArray<string>, peer: string): void {
  if (!allowed.includes(tag)) {
    throw new RpcFrameError(`Unknown ${peer}-to-client frame tag: ${tag}`);
  }
}

function decodeRequestLike(frame: Record<string, unknown>): ServerFrame {
  const causeItem = (value: unknown): RpcCauseItem => {
    const item = asRecord(value);
    const tag = frameTag(item);
    if (tag === "Fail") return { _tag: "Fail", error: asRecord(item["error"]) };
    if (tag === "Die") return { _tag: "Die", defect: asRecord(item["defect"]) };
    if (tag === "Interrupt") {
      const fiberId = item["fiberId"];
      if (typeof fiberId !== "number") throw new RpcFrameError("Missing fiberId");
      return { _tag: "Interrupt", fiberId };
    }
    throw new RpcFrameError(`Unknown cause item tag: ${tag}`);
  };

  const decodeExit = (value: unknown): RpcExit => {
    const exit = asRecord(value);
    const tag = frameTag(exit);
    if (tag === "Success") return { _tag: "Success", value: exit["value"] };
    if (tag === "Failure") {
      const cause = exit["cause"];
      if (!Array.isArray(cause) || cause.length === 0) {
        throw new RpcFrameError("Exit failure carries no cause");
      }
      return { _tag: "Failure", cause: cause.map(causeItem) };
    }
    throw new RpcFrameError(`Unknown exit tag: ${tag}`);
  };

  switch (frameTag(frame)) {
    case "Chunk": {
      const values = frame["values"];
      if (!Array.isArray(values) || values.length === 0) {
        throw new RpcFrameError("Chunk carries no values");
      }
      return { _tag: "Chunk", requestId: requestIdOf(frame, "requestId"), values };
    }
    case "Exit":
      return {
        _tag: "Exit",
        requestId: requestIdOf(frame, "requestId"),
        exit: decodeExit(frame["exit"]),
      };
    case "Defect":
      return { _tag: "Defect", defect: asRecord(frame["defect"]) };
    case "Pong":
      return { _tag: "Pong" };
    case "Request": {
      const headers = decodeHeaders(frame["headers"]);
      const base = {
        _tag: "Request" as const,
        id: requestIdOf(frame, "id"),
        tag: requireString(frame["tag"], "tag"),
        payload: frame["payload"],
        headers,
      };
      const isNotification = frame["isNotification"];
      return typeof isNotification === "boolean" && isNotification
        ? { ...base, isNotification: true }
        : base;
    }
    default:
      throw new RpcFrameError("Unreachable server frame tag");
  }
}

function decodeHeaders(value: unknown): RpcHeaders {
  if (value === undefined) return [];
  if (!Array.isArray(value)) throw new RpcFrameError("Headers are not an array");
  return value.map((pair) => {
    if (!Array.isArray(pair) || pair.length !== 2) {
      throw new RpcFrameError("Header pair is not a two-element array");
    }
    const [name, headerValue] = pair;
    if (typeof name !== "string" || typeof headerValue !== "string") {
      throw new RpcFrameError("Header pair is not strings");
    }
    return [name, headerValue] as const;
  });
}

function requireString(value: unknown, field: string): string {
  if (typeof value !== "string") throw new RpcFrameError(`Missing ${field}`);
  return value;
}

function optionalFlag(value: unknown): boolean | undefined {
  return typeof value === "boolean" ? value : undefined;
}

function decodeClientFrameValue(value: unknown): ClientFrame {
  const frame = asRecord(value);
  const tag = frameTag(frame);
  decodeDirection(tag, CLIENT_TAGS, "client");
  switch (tag) {
    case "Request": {
      const isNotification = optionalFlag(frame["isNotification"]);
      const discard = optionalFlag(frame["discard"]);
      const traceId = typeof frame["traceId"] === "string" ? frame["traceId"] : undefined;
      const spanId = typeof frame["spanId"] === "string" ? frame["spanId"] : undefined;
      const sampled = optionalFlag(frame["sampled"]);
      return {
        _tag: "Request",
        id: requestIdOf(frame, "id"),
        tag: requireString(frame["tag"], "tag"),
        payload: frame["payload"],
        headers: decodeHeaders(frame["headers"]),
        ...(isNotification !== undefined ? { isNotification } : {}),
        ...(discard !== undefined ? { discard } : {}),
        ...(traceId !== undefined ? { traceId } : {}),
        ...(spanId !== undefined ? { spanId } : {}),
        ...(sampled !== undefined ? { sampled } : {}),
      };
    }
    case "Ack":
      return { _tag: "Ack", requestId: requestIdOf(frame, "requestId") };
    case "Interrupt":
      return { _tag: "Interrupt", requestId: requestIdOf(frame, "requestId") };
    case "Ping":
      return { _tag: "Ping" };
    case "Eof":
      return { _tag: "Eof" };
    default:
      throw new RpcFrameError("Unreachable client frame tag");
  }
}

/** Decodes one inbound message: a single frame or a JSON array batch. */
export function decodeServerMessage(text: string): ReadonlyArray<ServerFrame> {
  const decoded: unknown = JSON.parse(text);
  return (Array.isArray(decoded) ? decoded : [decoded]).map((value) => {
    const frame = asRecord(value);
    const tag = frameTag(frame);
    decodeDirection(tag, SERVER_TAGS, "server");
    return decodeRequestLike(frame);
  });
}

/** Decodes one outbound client message the way the server would. */
export function decodeClientMessage(text: string): ReadonlyArray<ClientFrame> {
  const decoded: unknown = JSON.parse(text);
  return (Array.isArray(decoded) ? decoded : [decoded]).map(decodeClientFrameValue);
}

/** Encodes one client frame as a single JSON object message. */
export function encodeClientFrame(frame: ClientFrame): string {
  return JSON.stringify(frame);
}

/** Encodes a batch of client frames as one JSON array message. */
export function encodeClientBatch(frames: ReadonlyArray<ClientFrame>): string {
  return JSON.stringify(frames);
}

/** The client header every workspace request carries. */
export const CLIENT_HEADER_NAME = "x-rom-client";
export const CLIENT_HEADER_VALUE = "web-astro";
export const ORCHESTRATION_PROTOCOL_HEADER = "x-t3-orchestration-protocol";
export const ORCHESTRATION_PROTOCOL_VERSION = "2";
const WS_TICKET_PATH = "/api/auth/websocket-ticket";
export const WS_TICKET_QUERY_PARAM = "wsTicket";

export function clientHeaders(): RpcHeaders {
  return [[CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE]];
}

/**
 * Reconnect backoff: exponential from 500ms, capped at 15s, with full jitter
 * so a restarting server does not synchronize a fleet of clients.
 */
export function reconnectDelayMs(attempt: number, random: () => number = Math.random): number {
  const base = Math.min(500 * 2 ** Math.max(0, attempt), 15_000);
  return Math.floor(random() * base);
}

export const PING_INTERVAL_MS = 10_000;
/** A server busy for a few seconds stops answering; allow generous silence. */
export const PING_TIMEOUT_MS = 15_000;
const MAX_STREAM_BUFFER = 512;

export type ConnectionState = "connecting" | "open" | "reconnecting" | "closed" | "failed";

/**
 * The transport surface the client drives. A browser `WebSocket` fills it in
 * production; tests supply fakes with the same shape.
 */
export interface RomSocket {
  send(data: string): void;
  close(): void;
  onopen: ((event: unknown) => void) | null;
  onclose: ((event: unknown) => void) | null;
  onerror: ((event: unknown) => void) | null;
  onmessage: ((event: { readonly data: unknown }) => void) | null;
}

export interface RpcWebSocketOptions {
  readonly endpoints: RpcEndpoints;
  /** Bearer token for HTTP calls and single-use WS ticket exchange in desktop/cross-origin mode. */
  readonly bearerToken?: string | null;
  readonly pingIntervalMs?: number;
  readonly pingTimeoutMs?: number;
  /** Test seam: builds the socket; defaults to the browser WebSocket. */
  readonly socketFactory?: (url: string) => RomSocket;
  /** Test seam: exchanges a bearer token for a single-use WS upgrade ticket. */
  readonly ticketFactory?: (endpoints: RpcEndpoints, bearerToken: string) => Promise<string | null>;
}

export interface RpcRequestOptions {
  readonly headers?: RpcHeaders;
  readonly traceId?: string;
  readonly spanId?: string;
  readonly signal?: AbortSignal;
  /** Fires for each streamed chunk when the method streams. */
  readonly onChunk?: (values: ReadonlyArray<unknown>) => void;
}

/** Failure of a completed RPC request, decoded from its Exit cause. */
export class RpcRequestError extends Error {
  override readonly cause: ReadonlyArray<RpcCauseItem>;
  constructor(cause: ReadonlyArray<RpcCauseItem>) {
    super(describeCause(cause));
    this.name = "RpcRequestError";
    this.cause = cause;
  }
}

function describeCause(cause: ReadonlyArray<RpcCauseItem>): string {
  const first = cause[0];
  if (first === undefined) return "Request failed";
  if (first._tag === "Fail") {
    const error = first.error;
    const message = error["message"];
    return typeof message === "string"
      ? message
      : `Request failed: ${first.error["_tag"] ?? "Fail"}`;
  }
  if (first._tag === "Die") {
    const defect = first.defect;
    const message = defect["message"];
    return typeof message === "string" ? message : "Request died";
  }
  return "Request was interrupted";
}

interface PendingRequest {
  readonly tag: string;
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  readonly options: RpcRequestOptions;
  sawChunk: boolean;
}

/**
 * A reconnecting Effect-RPC WebSocket session. Unary requests resolve on the
 * matching `Exit`; streaming requests surface `Chunk` values through
 * `onChunk` and flow-control the server with an `Ack` per consumed chunk.
 * Server notifications surface through `onNotification`.
 */
export class RomRpcClient {
  private nextRequestId = 1;
  private pending = new Map<string, PendingRequest>();
  private socket: RomSocket | null = null;
  private opening = false;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private state: ConnectionState = "closed";
  private attempt = 0;
  private pingTimer: ReturnType<typeof setTimeout> | null = null;
  private missedPings = 0;
  private disposed = false;
  private lastActivityAt = 0;

  constructor(
    private readonly options: RpcWebSocketOptions,
    private readonly hooks: {
      readonly onStateChange?: (state: ConnectionState) => void;
      readonly onNotification?: (tag: string, payload: unknown) => void;
      readonly onDefect?: (defect: Record<string, unknown>) => void;
    } = {},
  ) {}

  getState(): ConnectionState {
    return this.state;
  }

  private setState(next: ConnectionState): void {
    if (this.state === next) return;
    this.state = next;
    this.hooks.onStateChange?.(next);
  }

  connect(): void {
    if (this.disposed || this.socket !== null || this.opening) return;
    this.clearReconnect();
    this.setState(this.attempt === 0 ? "connecting" : "reconnecting");
    const bearerToken = this.options.bearerToken ?? null;
    if (bearerToken === null) {
      this.openSocket(rpcSocketUrl(this.options.endpoints));
      return;
    }
    this.opening = true;
    const mint = this.options.ticketFactory ?? mintWebSocketTicket;
    void mint(this.options.endpoints, bearerToken)
      .then((ticket) => {
        this.opening = false;
        if (this.disposed || this.socket !== null) return;
        const target = new URL(rpcSocketUrl(this.options.endpoints));
        if (ticket) target.searchParams.set(WS_TICKET_QUERY_PARAM, ticket);
        this.openSocket(target.toString());
      })
      .catch(() => {
        this.opening = false;
        if (this.disposed) {
          this.setState("closed");
          return;
        }
        this.scheduleReconnect();
      });
  }

  private openSocket(url: string): void {
    const socket = (this.options.socketFactory ?? defaultSocketFactory)(url);
    this.socket = socket;

    socket.onopen = () => {
      this.attempt = 0;
      this.missedPings = 0;
      this.lastActivityAt = Date.now();
      this.setState("open");
      this.schedulePing();
    };
    socket.onmessage = (event) => this.handleMessage(event.data);
    socket.onerror = () => undefined;
    socket.onclose = () => {
      this.clearPing();
      this.failAllPending(new RpcFrameError("Socket closed"));
      this.socket = null;
      if (this.disposed) {
        this.setState("closed");
        return;
      }
      this.scheduleReconnect();
    };
  }

  private scheduleReconnect(): void {
    this.clearReconnect();
    const delay = reconnectDelayMs(this.attempt);
    this.attempt += 1;
    this.setState("reconnecting");
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.connect();
    }, delay);
  }

  private clearReconnect(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  /** Sends a frame immediately; a closed socket drops it, reconnect resends. */
  private send(frame: ClientFrame): void {
    this.socket?.send(encodeClientFrame(frame));
  }

  private handleMessage(data: unknown): void {
    if (typeof data !== "string") return;
    this.lastActivityAt = Date.now();
    this.missedPings = 0;
    let frames: ReadonlyArray<ServerFrame>;
    try {
      frames = decodeServerMessage(data);
    } catch {
      return;
    }
    for (const frame of frames) {
      switch (frame._tag) {
        case "Pong":
          break;
        case "Chunk": {
          const pending = this.pending.get(String(frame.requestId));
          if (!pending) break;
          pending.sawChunk = true;
          pending.options.onChunk?.(frame.values);
          this.send({ _tag: "Ack", requestId: frame.requestId });
          break;
        }
        case "Exit": {
          const pending = this.pending.get(String(frame.requestId));
          if (!pending) break;
          this.pending.delete(String(frame.requestId));
          if (frame.exit._tag === "Success") pending.resolve(frame.exit.value);
          else pending.reject(new RpcRequestError(frame.exit.cause));
          break;
        }
        case "Defect":
          this.hooks.onDefect?.(frame.defect);
          break;
        case "Request":
          if (frame.isNotification) this.hooks.onNotification?.(frame.tag, frame.payload);
          break;
      }
    }
  }

  private schedulePing(): void {
    this.clearPing();
    this.pingTimer = setTimeout(() => {
      if (this.disposed || this.socket === null) return;
      if (Date.now() - this.lastActivityAt >= (this.options.pingTimeoutMs ?? PING_TIMEOUT_MS)) {
        this.missedPings += 1;
        if (this.missedPings >= 2) {
          this.socket.close();
          return;
        }
      }
      this.send({ _tag: "Ping" });
      this.schedulePing();
    }, this.options.pingIntervalMs ?? PING_INTERVAL_MS);
  }

  private clearPing(): void {
    if (this.pingTimer !== null) {
      clearTimeout(this.pingTimer);
      this.pingTimer = null;
    }
  }

  private failAllPending(error: Error): void {
    for (const pending of this.pending.values()) pending.reject(error);
    this.pending.clear();
  }

  /**
   * Runs a unary request, resolving with the decoded success value and
   * rejecting with `RpcRequestError` on a failure exit.
   */
  request(tag: string, payload: unknown = {}, options: RpcRequestOptions = {}): Promise<unknown> {
    if (this.disposed) return Promise.reject(new RpcFrameError("Client disposed"));
    const id = this.nextRequestId++;
    return new Promise((resolve, reject) => {
      this.pending.set(String(id), { tag, resolve, reject, options, sawChunk: false });
      this.send({
        _tag: "Request",
        id,
        tag,
        payload,
        headers: [...clientHeaders(), ...(options.headers ?? [])],
        ...(options.traceId !== undefined
          ? { traceId: options.traceId, spanId: options.spanId ?? "", sampled: true }
          : {}),
      });
      options.signal?.addEventListener("abort", () => {
        if (this.pending.delete(String(id))) {
          this.send({ _tag: "Interrupt", requestId: id });
          reject(new RpcRequestError([{ _tag: "Interrupt", fiberId: 0 }]));
        }
      });
    });
  }

  /** Fires a server notification: no Chunk and no Exit will follow. */
  notify(tag: string, payload: unknown = {}): void {
    const id = this.nextRequestId++;
    this.send({
      _tag: "Request",
      id,
      tag,
      payload,
      headers: clientHeaders(),
      isNotification: true,
    });
  }

  close(): void {
    this.disposed = true;
    this.opening = false;
    this.clearReconnect();
    this.clearPing();
    this.failAllPending(new RpcFrameError("Client disposed"));
    this.socket?.close();
    this.socket = null;
    this.setState("closed");
  }
}

function defaultSocketFactory(url: string): RomSocket {
  if (typeof WebSocket === "undefined") throw new RpcFrameError("No WebSocket in this runtime");
  // The client's handlers ignore the event argument, so the browser socket is
  // driven directly; only the narrower handler signature needs the cast.
  return new WebSocket(url) as unknown as RomSocket;
}

export interface FetchJsonOptions {
  readonly bearerToken?: string | null;
  readonly signal?: AbortSignal;
}

/**
 * Exchanges a desktop/environment bearer token for a single-use WebSocket
 * upgrade ticket via `POST /api/auth/websocket-ticket`.
 */
async function mintWebSocketTicket(
  endpoints: RpcEndpoints,
  bearerToken: string,
  signal?: AbortSignal,
): Promise<string | null> {
  const response = await fetch(httpApiUrl(endpoints, WS_TICKET_PATH), {
    method: "POST",
    headers: {
      authorization: `Bearer ${bearerToken}`,
      [CLIENT_HEADER_NAME]: CLIENT_HEADER_VALUE,
    },
    credentials: "omit",
    ...(signal !== undefined ? { signal } : {}),
  });
  if (!response.ok) {
    throw new Error(`HTTP ${response.status} for ${WS_TICKET_PATH}`);
  }
  const body = (await response.json()) as { readonly ticket?: unknown };
  return typeof body.ticket === "string" && body.ticket.length > 0 ? body.ticket : null;
}

/**
 * Single-origin HTTP API GET returning decoded JSON, or `null` on a 404.
 * Auth rides the `Authorization` header when the desktop bridge supplied a
 * token, otherwise the browser session cookie authenticates the call.
 */
export async function fetchEnvironmentJson<T>(
  endpoints: RpcEndpoints,
  path: string,
  options: FetchJsonOptions = {},
): Promise<T | null> {
  const response = await fetch(httpApiUrl(endpoints, path), {
    method: "GET",
    headers: {
      [CLIENT_HEADER_NAME]: CLIENT_HEADER_VALUE,
      [ORCHESTRATION_PROTOCOL_HEADER]: ORCHESTRATION_PROTOCOL_VERSION,
      ...(options.bearerToken ? { authorization: `Bearer ${options.bearerToken}` } : {}),
    },
    credentials: options.bearerToken ? "omit" : "same-origin",
    ...(options.signal !== undefined ? { signal: options.signal } : {}),
  });
  if (response.status === 404) return null;
  if (!response.ok) {
    throw new Error(`HTTP ${response.status} for ${path}`);
  }
  return (await response.json()) as T;
}

/** Reads the server-assigned request id from an HTTP response, when present. */
export function responseRequestId(response: {
  readonly headers: { get(name: string): string | null };
}): string | null {
  return response.headers.get(REQUEST_ID_HEADER);
}

/** Bounded streaming-text accumulator the workspace store flushes into items. */
export class StreamingTextBuffer {
  private parts: Array<string> = [];
  private length = 0;

  append(delta: string): void {
    this.parts.push(delta);
    this.length += delta.length;
  }

  /** The accumulated text without consuming it. */
  peek(): string {
    if (this.parts.length === 0) return "";
    return this.parts.length === 1 ? (this.parts[0] ?? "") : this.parts.join("");
  }

  drain(): string {
    const text = this.peek();
    this.parts = [];
    this.length = 0;
    return text;
  }

  get size(): number {
    return this.length;
  }

  get saturated(): boolean {
    return this.length >= MAX_STREAM_BUFFER;
  }
}
