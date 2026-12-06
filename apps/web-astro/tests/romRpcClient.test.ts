import { describe, expect, test } from "bun:test";

import {
  ORCHESTRATION_PROTOCOL_HEADER,
  ORCHESTRATION_PROTOCOL_VERSION,
  RomRpcClient,
  RpcFrameError,
  RpcRequestError,
  WS_TICKET_QUERY_PARAM,
  decodeClientMessage,
  fetchEnvironmentJson,
  type ClientFrame,
  type ConnectionState,
  type RomSocket,
} from "~/rpc/romRpcClient";
import type { RpcEndpoints } from "~/rpc/endpoints";

/**
 * Live-session behaviour of the Effect-RPC client: request/stream plumbing over
 * an injected socket, acknowledgement flow control, notification dispatch, and
 * reconnect bookkeeping. No timers are awaited except the ping probe, which is
 * bounded and torn down by the client itself.
 */

const ENDPOINTS: RpcEndpoints = {
  httpBaseUrl: "http://127.0.0.1:5733",
  wsBaseUrl: "ws://127.0.0.1:5733",
  source: "desktop-bootstrap",
};

class FakeSocket implements RomSocket {
  readonly sent: Array<string> = [];
  closed = false;
  onSend: ((data: string) => void) | null = null;
  onopen: ((event: unknown) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  onmessage: ((event: { readonly data: unknown }) => void) | null = null;

  send(data: string): void {
    this.sent.push(data);
    this.onSend?.(data);
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.onclose?.(undefined);
  }

  open(): void {
    this.onopen?.(undefined);
  }

  deliver(frame: unknown): void {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }

  deliverRaw(data: unknown): void {
    this.onmessage?.({ data });
  }

  frames(): ReadonlyArray<ClientFrame> {
    return this.sent.flatMap((text) => decodeClientMessage(text));
  }
}

interface Harness {
  readonly client: RomRpcClient;
  readonly sockets: Array<FakeSocket>;
  readonly urls: Array<string>;
  readonly states: Array<ConnectionState>;
  readonly notifications: Array<{ tag: string; payload: unknown }>;
  readonly defects: Array<Record<string, unknown>>;
  socket: () => FakeSocket;
  lastFrame: () => ClientFrame;
}

function harness(pingIntervalMs = 3_600_000): Harness {
  const sockets: Array<FakeSocket> = [];
  const urls: Array<string> = [];
  const states: Array<ConnectionState> = [];
  const notifications: Array<{ tag: string; payload: unknown }> = [];
  const defects: Array<Record<string, unknown>> = [];

  const client = new RomRpcClient(
    {
      endpoints: ENDPOINTS,
      pingIntervalMs,
      socketFactory: (url) => {
        urls.push(url);
        const socket = new FakeSocket();
        sockets.push(socket);
        return socket;
      },
    },
    {
      onStateChange: (state) => states.push(state),
      onNotification: (tag, payload) => notifications.push({ tag, payload }),
      onDefect: (defect) => defects.push(defect),
    },
  );

  const socket = (): FakeSocket => {
    const last = sockets.at(-1);
    if (last === undefined) throw new Error("no socket was created");
    return last;
  };

  const lastFrame = (): ClientFrame => {
    const last = socket().frames().at(-1);
    if (last === undefined) throw new Error("no frame was sent");
    return last;
  };

  return { client, sockets, urls, states, notifications, defects, socket, lastFrame };
}

/** Resolves with the rejection reason; fails the test when the promise resolves. */
async function rejection(promise: Promise<unknown>): Promise<Error> {
  try {
    await promise;
  } catch (error) {
    if (error instanceof Error) return error;
    throw error;
  }
  throw new Error("expected the promise to reject");
}

function open(harnessed: Harness): void {
  harnessed.client.connect();
  harnessed.socket().open();
}

describe("connection lifecycle", () => {
  test("starts closed and opens the socket at the resolved endpoint", () => {
    const h = harness();
    expect(h.client.getState()).toBe("closed");

    h.client.connect();
    expect(h.sockets).toHaveLength(1);
    expect(h.urls).toHaveLength(1);
    const url = new URL(h.urls[0] ?? "");
    expect(url.protocol).toBe("ws:");
    expect(url.pathname).toBe("/ws");
    expect(url.searchParams.get("orchestrationProtocol")).toBe("2");

    h.socket().open();
    expect(h.states).toEqual(["connecting", "open"]);
    expect(h.client.getState()).toBe("open");
    h.client.close();
  });

  test("a second connect does not open a second socket", () => {
    const h = harness();
    h.client.connect();
    h.client.connect();
    expect(h.sockets).toHaveLength(1);
    h.client.close();
  });

  test("closing marks the client closed and rejects in-flight work", async () => {
    const h = harness();
    open(h);
    const pending = h.client.request("server.getConfig");
    h.client.close();

    expect(h.client.getState()).toBe("closed");
    const error = await rejection(pending);
    expect(error).toBeInstanceOf(RpcFrameError);
    expect(error.message).toBe("Client disposed");

    const late = await rejection(h.client.request("server.getConfig"));
    expect(late.message).toBe("Client disposed");
  });

  test("an unexpected socket close enters reconnecting and rejects pending work", async () => {
    const h = harness();
    open(h);
    const pending = h.client.request("server.getConfig");

    h.socket().close();

    expect(h.client.getState()).toBe("reconnecting");
    const error = await rejection(pending);
    expect(error.message).toBe("Socket closed");

    // Tearing down stops the scheduled reconnect from opening a new socket.
    h.client.close();
  });

  test("reconnecting after a drop opens a fresh socket", () => {
    const h = harness();
    open(h);
    h.socket().close();
    expect(h.sockets).toHaveLength(1);

    h.client.connect();
    expect(h.sockets).toHaveLength(2);
    h.socket().open();
    expect(h.client.getState()).toBe("open");
    h.client.close();
  });

  test("pings the server on the configured interval", async () => {
    const h = harness(5);
    open(h);
    const before = h
      .socket()
      .frames()
      .filter((frame) => frame._tag === "Ping").length;
    await new Promise<void>((resolve) => {
      h.socket().onSend = (data) => {
        if (decodeClientMessage(data).some((frame) => frame._tag === "Ping")) {
          h.socket().onSend = null;
          resolve();
        }
      };
    });
    const after = h
      .socket()
      .frames()
      .filter((frame) => frame._tag === "Ping").length;
    expect(after).toBeGreaterThan(before);
    h.client.close();
  });
});

describe("unary requests", () => {
  test("sends a framed request with the client header", () => {
    const h = harness();
    open(h);
    const pending = h.client.request("orchestration.v2.getShellSnapshot", {
      includeArchived: false,
    });

    const frame = h.lastFrame();
    expect(frame._tag).toBe("Request");
    if (frame._tag !== "Request") throw new Error("expected a Request frame");
    expect(frame.id).toBe(1);
    expect(frame.tag).toBe("orchestration.v2.getShellSnapshot");
    expect(frame.payload).toEqual({ includeArchived: false });
    expect(frame.headers).toEqual([["x-rom-client", "web-astro"]]);
    expect(frame.isNotification).toBeUndefined();

    h.socket().deliver({
      _tag: "Exit",
      requestId: 1,
      exit: { _tag: "Success", value: { ok: true } },
    });
    void pending.then(() => h.client.close());
    return pending.then((value) => {
      expect(value).toEqual({ ok: true });
      h.client.close();
    });
  });

  test("ids increment and custom headers append after the client header", () => {
    const h = harness();
    open(h);
    const first = h.client.request(
      "a",
      {},
      { headers: [["x-trace", "1"]], traceId: "trace-1", spanId: "span-1" },
    );
    const second = h.client.request("b");
    // Closing rejects both; the assertions below only inspect what went on the wire.
    first.catch(() => undefined);
    second.catch(() => undefined);

    const [firstFrame, secondFrame] = h.socket().frames();
    if (firstFrame?._tag !== "Request" || secondFrame?._tag !== "Request") {
      throw new Error("expected requests");
    }
    expect(firstFrame.id).toBe(1);
    expect(secondFrame.id).toBe(2);
    expect(firstFrame.headers).toEqual([
      ["x-rom-client", "web-astro"],
      ["x-trace", "1"],
    ]);
    expect(firstFrame.traceId).toBe("trace-1");
    expect(firstFrame.spanId).toBe("span-1");
    expect(firstFrame.sampled).toBe(true);
    expect(secondFrame.traceId).toBeUndefined();
    h.client.close();
  });

  test("a failure exit rejects with the decoded cause", async () => {
    const h = harness();
    open(h);
    const pending = h.client.request("server.getConfig");
    h.socket().deliver({
      _tag: "Exit",
      requestId: 1,
      exit: {
        _tag: "Failure",
        cause: [{ _tag: "Fail", error: { _tag: "Denied", message: "Missing scope" } }],
      },
    });

    const error = await rejection(pending);
    expect(error).toBeInstanceOf(RpcRequestError);
    if (!(error instanceof RpcRequestError)) throw new Error("expected RpcRequestError");
    expect(error.message).toBe("Missing scope");
    expect(error.cause).toHaveLength(1);
    h.client.close();
  });

  test("an exit for an unknown request is ignored", async () => {
    const h = harness();
    open(h);
    const pending = h.client.request("server.getConfig");
    h.socket().deliver({ _tag: "Exit", requestId: 999, exit: { _tag: "Success", value: 1 } });
    h.socket().deliver({ _tag: "Exit", requestId: 1, exit: { _tag: "Success", value: "kept" } });
    expect(await pending).toBe("kept");
    h.client.close();
  });

  test("an aborted request interrupts on the wire and rejects", async () => {
    const h = harness();
    open(h);
    const controller = new AbortController();
    const pending = h.client.request("stream.turn", {}, { signal: controller.signal });

    controller.abort();

    const frame = h.lastFrame();
    expect(frame).toEqual({ _tag: "Interrupt", requestId: 1 });
    const error = await rejection(pending);
    expect(error).toBeInstanceOf(RpcRequestError);
    expect(error.message).toBe("Request was interrupted");
    h.client.close();
  });

  test("aborting a settled request sends no interrupt", () => {
    const h = harness();
    open(h);
    const controller = new AbortController();
    void h.client.request("server.getConfig", {}, { signal: controller.signal });
    h.socket().deliver({ _tag: "Exit", requestId: 1, exit: { _tag: "Success", value: 1 } });
    controller.abort();
    expect(
      h
        .socket()
        .frames()
        .filter((frame) => frame._tag === "Interrupt"),
    ).toHaveLength(0);
    h.client.close();
  });
});

describe("streaming requests", () => {
  test("chunks reach the callback and each one is acknowledged", async () => {
    const h = harness();
    open(h);
    const seen: Array<ReadonlyArray<unknown>> = [];
    const pending = h.client.request(
      "orchestration.subscribeThread",
      {},
      {
        onChunk: (values) => seen.push(values),
      },
    );

    h.socket().deliver({ _tag: "Chunk", requestId: 1, values: [{ delta: "he" }] });
    h.socket().deliver({ _tag: "Chunk", requestId: 1, values: [{ delta: "llo" }] });

    const acks = h
      .socket()
      .frames()
      .filter((frame) => frame._tag === "Ack");
    expect(acks).toEqual([
      { _tag: "Ack", requestId: 1 },
      { _tag: "Ack", requestId: 1 },
    ]);
    expect(seen).toEqual([[{ delta: "he" }], [{ delta: "llo" }]]);

    h.socket().deliver({ _tag: "Exit", requestId: 1, exit: { _tag: "Success", value: null } });
    expect(await pending).toBeNull();
    h.client.close();
  });

  test("a chunk for an unknown request is dropped without an ack", () => {
    const h = harness();
    open(h);
    const pending = h.client.request("stream.turn");
    pending.catch(() => undefined);
    h.socket().deliver({ _tag: "Chunk", requestId: 404, values: [{ delta: "x" }] });
    expect(
      h
        .socket()
        .frames()
        .filter((frame) => frame._tag === "Ack"),
    ).toHaveLength(0);
    h.client.close();
  });
});

describe("notifications and defects", () => {
  test("notify sends a fire-and-forget request frame", () => {
    const h = harness();
    open(h);
    h.client.notify("server.notify", { event: "configUpdated" });

    const frame = h.lastFrame();
    expect(frame).toEqual({
      _tag: "Request",
      id: 1,
      tag: "server.notify",
      payload: { event: "configUpdated" },
      headers: [["x-rom-client", "web-astro"]],
      isNotification: true,
    });

    // No pending entry: a late exit for that id resolves nothing and throws nothing.
    h.socket().deliver({ _tag: "Exit", requestId: 1, exit: { _tag: "Success", value: 1 } });
    expect(h.client.getState()).toBe("open");
    h.client.close();
  });

  test("server notifications reach the notification hook", () => {
    const h = harness();
    open(h);
    h.socket().deliver({
      _tag: "Request",
      id: "srv-1",
      tag: "orchestration.subscribeThread",
      payload: { threadId: "thread-1" },
      headers: [],
      isNotification: true,
    });
    expect(h.notifications).toEqual([
      { tag: "orchestration.subscribeThread", payload: { threadId: "thread-1" } },
    ]);
    h.client.close();
  });

  test("a non-notification server request is not surfaced", () => {
    const h = harness();
    open(h);
    h.socket().deliver({
      _tag: "Request",
      id: "srv-2",
      tag: "server.ping",
      payload: {},
      headers: [],
    });
    expect(h.notifications).toEqual([]);
    h.client.close();
  });

  test("defect frames reach the defect hook", () => {
    const h = harness();
    open(h);
    h.socket().deliver({
      _tag: "Defect",
      defect: { name: "ProtocolDefect", message: "Malformed" },
    });
    expect(h.defects).toEqual([{ name: "ProtocolDefect", message: "Malformed" }]);
    h.client.close();
  });

  test("pongs and malformed payloads are swallowed", () => {
    const h = harness();
    open(h);
    h.socket().deliver({ _tag: "Pong" });
    h.socket().deliverRaw("{not json");
    h.socket().deliverRaw(42);
    h.socket().deliver({ _tag: "Ack", requestId: 1 });
    expect(h.client.getState()).toBe("open");
    expect(h.notifications).toEqual([]);
    expect(h.defects).toEqual([]);
    h.client.close();
  });

  test("a batched message processes every frame", async () => {
    const h = harness();
    open(h);
    const pending = h.client.request("stream.turn");
    h.socket().deliverRaw(
      JSON.stringify([
        { _tag: "Chunk", requestId: 1, values: [{ delta: "a" }] },
        { _tag: "Exit", requestId: 1, exit: { _tag: "Success", value: "batch" } },
      ]),
    );
    expect(
      h
        .socket()
        .frames()
        .filter((frame) => frame._tag === "Ack"),
    ).toHaveLength(1);
    expect(await pending).toBe("batch");
    h.client.close();
  });
});

describe("desktop bearer auth and orchestration protocol headers", () => {
  test("mints a single-use wsTicket and attaches it to the WebSocket URL when bearerToken is set", async () => {
    const urls: Array<string> = [];
    const mintedFor: Array<string> = [];
    const sockets: Array<FakeSocket> = [];
    let resolveSocket!: (url: string) => void;
    const socketCreated = new Promise<string>((resolve) => {
      resolveSocket = resolve;
    });

    const client = new RomRpcClient({
      endpoints: ENDPOINTS,
      bearerToken: "desktop-secret-token",
      ticketFactory: async (_endpoints, token) => {
        mintedFor.push(token);
        return "ticket-abc-123";
      },
      socketFactory: (url) => {
        urls.push(url);
        const socket = new FakeSocket();
        sockets.push(socket);
        resolveSocket(url);
        return socket;
      },
    });

    client.connect();
    await socketCreated;

    expect(mintedFor).toEqual(["desktop-secret-token"]);
    expect(urls).toHaveLength(1);
    const parsed = new URL(urls[0] ?? "");
    expect(parsed.searchParams.get(WS_TICKET_QUERY_PARAM)).toBe("ticket-abc-123");
    expect(parsed.searchParams.get("orchestrationProtocol")).toBe("2");

    sockets[0]?.open();
    expect(client.getState()).toBe("open");
    client.close();
  });

  test("fetchEnvironmentJson sends x-rom-client, x-t3-orchestration-protocol: 2, and Bearer auth", async () => {
    const seenHeaders: Array<Record<string, string>> = [];
    const originalFetch = globalThis.fetch;
    globalThis.fetch = (async (_input: RequestInfo | URL, init?: RequestInit) => {
      seenHeaders.push((init?.headers ?? {}) as Record<string, string>);
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }) as typeof fetch;
    try {
      const payload = await fetchEnvironmentJson<{ ok: boolean }>(
        ENDPOINTS,
        "/api/orchestration/shell",
        { bearerToken: "tok-42" },
      );
      expect(payload).toEqual({ ok: true });
      expect(seenHeaders).toHaveLength(1);
      expect(seenHeaders[0]?.[ORCHESTRATION_PROTOCOL_HEADER]).toBe(ORCHESTRATION_PROTOCOL_VERSION);
      expect(seenHeaders[0]?.["x-rom-client"]).toBe("web-astro");
      expect(seenHeaders[0]?.["authorization"]).toBe("Bearer tok-42");
    } finally {
      globalThis.fetch = originalFetch;
    }
  });
});
