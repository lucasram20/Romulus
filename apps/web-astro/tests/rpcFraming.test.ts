import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, test } from "bun:test";

import {
  CLIENT_HEADER_NAME,
  CLIENT_HEADER_VALUE,
  PING_INTERVAL_MS,
  PING_TIMEOUT_MS,
  RpcFrameError,
  RpcRequestError,
  StreamingTextBuffer,
  clientHeaders,
  decodeClientMessage,
  decodeServerMessage,
  encodeClientBatch,
  encodeClientFrame,
  reconnectDelayMs,
  type ClientFrame,
  type ServerFrame,
} from "~/rpc/romRpcClient";

/**
 * Wire-format conformance with `crates/rom-protocol`: every assertion here reads
 * the same golden fixtures the Rust codec round-trips, so a framing drift on
 * either side fails a test instead of a live session.
 */

const TESTS_ROOT = fileURLToPath(new URL(".", import.meta.url));
const GOLDEN_DIR = join(TESTS_ROOT, "..", "..", "..", "crates", "rom-protocol", "fixtures", "rpc-golden");

function golden(name: string): string {
  return readFileSync(join(GOLDEN_DIR, name), "utf8");
}

function decodeServerGolden(name: string): ReadonlyArray<ServerFrame> {
  return decodeServerMessage(golden(name));
}

function decodeClientGolden(name: string): ReadonlyArray<ClientFrame> {
  return decodeClientMessage(golden(name));
}

describe("client-to-server golden fixtures", () => {
  test("decodes a traced request", () => {
    expect(decodeClientGolden("client-request.json")).toEqual([
      {
        _tag: "Request",
        id: "1",
        tag: "server.getConfig",
        payload: {},
        headers: [["x-rom-client", "web-astro"]],
        traceId: "4bf92f3577b34da6a3ce929d0e0e4736",
        spanId: "00f067aa0ba902b7",
        sampled: true,
      },
    ]);
  });

  test("keeps a numeric id and the discard flag", () => {
    expect(decodeClientGolden("client-request-numeric-id.json")).toEqual([
      {
        _tag: "Request",
        id: 42,
        tag: "orchestration.v2.getShellSnapshot",
        payload: { includeArchived: false },
        headers: [],
        discard: true,
      },
    ]);
  });

  test("decodes a batched request, ping, and ack", () => {
    expect(decodeClientGolden("client-request-batch.json")).toEqual([
      {
        _tag: "Request",
        id: "batch-1",
        tag: "server.getConfig",
        payload: {},
        headers: [],
      },
      { _tag: "Ping" },
      { _tag: "Ack", requestId: "stream-9" },
    ]);
  });

  test("decodes every control frame", () => {
    expect(decodeClientGolden("client-ack.json")).toEqual([{ _tag: "Ack", requestId: "stream-1" }]);
    expect(decodeClientGolden("client-interrupt.json")).toEqual([
      { _tag: "Interrupt", requestId: "stream-1" },
    ]);
    expect(decodeClientGolden("client-ping.json")).toEqual([{ _tag: "Ping" }]);
    expect(decodeClientGolden("client-eof.json")).toEqual([{ _tag: "Eof" }]);
  });

  test("encoded control frames round-trip back through the decoder", () => {
    const headers = clientHeaders();
    const frames: ReadonlyArray<ClientFrame> = [
      { _tag: "Request", id: 7, tag: "server.getConfig", payload: { a: 1 }, headers },
      { _tag: "Ack", requestId: 7 },
      { _tag: "Interrupt", requestId: "stream-1" },
      { _tag: "Ping" },
      { _tag: "Eof" },
    ];
    for (const frame of frames) {
      expect(decodeClientMessage(encodeClientFrame(frame))).toEqual([frame]);
    }
    expect(decodeClientMessage(encodeClientBatch(frames))).toEqual(frames);
  });
});

describe("server-to-client golden fixtures", () => {
  test("decodes a chunk with its values", () => {
    expect(decodeServerGolden("server-chunk.json")).toEqual([
      {
        _tag: "Chunk",
        requestId: "stream-1",
        values: [
          { sequence: 1, type: "heartbeat" },
          { sequence: 2, type: "delta", text: "hello" },
        ],
      },
    ]);
  });

  test("decodes a success exit", () => {
    expect(decodeServerGolden("server-exit-success.json")).toEqual([
      {
        _tag: "Exit",
        requestId: "1",
        exit: { _tag: "Success", value: { ok: true, protocolVersion: 2 } },
      },
    ]);
  });

  test("decodes a Fail cause item", () => {
    expect(decodeServerGolden("server-exit-failure-fail.json")).toEqual([
      {
        _tag: "Exit",
        requestId: "2",
        exit: {
          _tag: "Failure",
          cause: [
            {
              _tag: "Fail",
              error: {
                _tag: "EnvironmentAuthorizationError",
                requiredScope: "settings:write",
                message: "Missing required scope settings:write",
              },
            },
          ],
        },
      },
    ]);
  });

  test("decodes a Die cause item", () => {
    expect(decodeServerGolden("server-exit-failure-die.json")).toEqual([
      {
        _tag: "Exit",
        requestId: "3",
        exit: {
          _tag: "Failure",
          cause: [{ _tag: "Die", defect: { name: "Error", message: "Unexpected internal defect" } }],
        },
      },
    ]);
  });

  test("decodes an Interrupt cause item", () => {
    expect(decodeServerGolden("server-exit-failure-interrupt.json")).toEqual([
      {
        _tag: "Exit",
        requestId: "4",
        exit: { _tag: "Failure", cause: [{ _tag: "Interrupt", fiberId: 17 }] },
      },
    ]);
  });

  test("decodes a protocol defect and a pong", () => {
    expect(decodeServerGolden("server-defect.json")).toEqual([
      { _tag: "Defect", defect: { name: "ProtocolDefect", message: "Malformed envelope" } },
    ]);
    expect(decodeServerGolden("server-pong.json")).toEqual([{ _tag: "Pong" }]);
  });

  test("decodes a server notification", () => {
    expect(decodeServerGolden("server-notification.json")).toEqual([
      {
        _tag: "Request",
        id: "srv-notify-1",
        tag: "server.notify",
        payload: { event: "configUpdated" },
        headers: [],
        isNotification: true,
      },
    ]);
  });
});

describe("frame direction guards", () => {
  test("the server decoder rejects client-only tags", () => {
    for (const tag of ["Ack", "Interrupt", "Ping", "Eof"]) {
      expect(() => decodeServerMessage(JSON.stringify({ _tag: tag }))).toThrow(RpcFrameError);
    }
  });

  test("the client decoder rejects server-only tags", () => {
    for (const tag of ["Chunk", "Exit", "Defect", "Pong"]) {
      expect(() => decodeClientMessage(JSON.stringify({ _tag: tag }))).toThrow(RpcFrameError);
    }
  });
});

describe("frame validation", () => {
  const rejects = (decode: (text: string) => unknown, payload: unknown) => () =>
    decode(JSON.stringify(payload));

  test("requires an object with a _tag", () => {
    expect(rejects(decodeServerMessage, [1, 2])).toThrow(RpcFrameError);
    expect(rejects(decodeServerMessage, "Pong")).toThrow(RpcFrameError);
    expect(rejects(decodeServerMessage, { id: "1" })).toThrow(RpcFrameError);
    expect(rejects(decodeClientMessage, null)).toThrow(RpcFrameError);
  });

  test("requires request ids and tags", () => {
    expect(rejects(decodeServerMessage, { _tag: "Chunk", values: [1] })).toThrow(RpcFrameError);
    expect(rejects(decodeClientMessage, { _tag: "Ack" })).toThrow(RpcFrameError);
    expect(
      rejects(decodeClientMessage, { _tag: "Request", id: 1, headers: [] }),
    ).toThrow(RpcFrameError);
  });

  test("rejects empty chunks and causeless failures", () => {
    expect(() =>
      decodeServerMessage(JSON.stringify({ _tag: "Chunk", requestId: "1", values: [] })),
    ).toThrow(RpcFrameError);
    expect(() =>
      decodeServerMessage(
        JSON.stringify({ _tag: "Exit", requestId: "1", exit: { _tag: "Failure", cause: [] } }),
      ),
    ).toThrow(RpcFrameError);
    expect(() =>
      decodeServerMessage(
        JSON.stringify({
          _tag: "Exit",
          requestId: "1",
          exit: { _tag: "Failure", cause: [{ _tag: "Weird" }] },
        }),
      ),
    ).toThrow(RpcFrameError);
    expect(() =>
      decodeServerMessage(
        JSON.stringify({ _tag: "Exit", requestId: "1", exit: { _tag: "Failure", cause: [{ _tag: "Interrupt" }] } }),
      ),
    ).toThrow(RpcFrameError);
  });

  test("rejects malformed headers", () => {
    expect(
      rejects(decodeClientMessage, { _tag: "Request", id: 1, tag: "t", headers: "nope" }),
    ).toThrow(RpcFrameError);
    expect(
      rejects(decodeClientMessage, { _tag: "Request", id: 1, tag: "t", headers: [["a"]] }),
    ).toThrow(RpcFrameError);
    expect(
      rejects(decodeClientMessage, { _tag: "Request", id: 1, tag: "t", headers: [["a", 1]] }),
    ).toThrow(RpcFrameError);
  });

  test("treats an absent header list as empty", () => {
    expect(
      decodeClientMessage(JSON.stringify({ _tag: "Request", id: 1, tag: "t" }))[0],
    ).toEqual({ _tag: "Request", id: 1, tag: "t", payload: undefined, headers: [] });
  });
});

describe("RpcRequestError", () => {
  test("surfaces the Fail message and keeps the cause", () => {
    const cause = [{ _tag: "Fail", error: { message: "nope" } }] as const;
    const error = new RpcRequestError(cause);
    expect(error.message).toBe("nope");
    expect(error.name).toBe("RpcRequestError");
    expect(error.cause).toEqual(cause);
  });

  test("falls back to the failure tag when no message survives", () => {
    expect(new RpcRequestError([{ _tag: "Fail", error: { _tag: "Denied" } }]).message).toBe(
      "Request failed: Denied",
    );
    expect(new RpcRequestError([{ _tag: "Fail", error: {} }]).message).toBe("Request failed: Fail");
  });

  test("describes defects and interrupts", () => {
    expect(new RpcRequestError([{ _tag: "Die", defect: { message: "boom" } }]).message).toBe("boom");
    expect(new RpcRequestError([{ _tag: "Die", defect: {} }]).message).toBe("Request died");
    expect(new RpcRequestError([{ _tag: "Interrupt", fiberId: 3 }]).message).toBe(
      "Request was interrupted",
    );
    expect(new RpcRequestError([]).message).toBe("Request failed");
  });

  test("an encoded failure exit decodes into a matching error", () => {
    const [frame] = decodeServerGolden("server-exit-failure-fail.json");
    if (frame?._tag !== "Exit" || frame.exit._tag !== "Failure") {
      throw new Error("fixture did not decode to a failure exit");
    }
    expect(new RpcRequestError(frame.exit.cause).message).toBe(
      "Missing required scope settings:write",
    );
  });
});

describe("reconnectDelayMs", () => {
  test("grows exponentially from 500ms and caps at 15s", () => {
    expect(reconnectDelayMs(0, () => 1)).toBe(500);
    expect(reconnectDelayMs(1, () => 1)).toBe(1_000);
    expect(reconnectDelayMs(2, () => 1)).toBe(2_000);
    expect(reconnectDelayMs(9, () => 1)).toBe(15_000);
    expect(reconnectDelayMs(40, () => 1)).toBe(15_000);
  });

  test("applies full jitter and treats a negative attempt as the first", () => {
    expect(reconnectDelayMs(0, () => 0)).toBe(0);
    expect(reconnectDelayMs(0, () => 0.5)).toBe(250);
    expect(reconnectDelayMs(-3, () => 1)).toBe(500);
  });
});

describe("StreamingTextBuffer", () => {
  test("accumulates, peeks, drains, and empties", () => {
    const buffer = new StreamingTextBuffer();
    expect(buffer.peek()).toBe("");
    buffer.append("hel");
    buffer.append("lo");
    expect(buffer.peek()).toBe("hello");
    expect(buffer.peek()).toBe("hello");
    expect(buffer.size).toBe(5);
    expect(buffer.drain()).toBe("hello");
    expect(buffer.size).toBe(0);
    expect(buffer.peek()).toBe("");
  });

  test("reports saturation against the 512 character ceiling", () => {
    const buffer = new StreamingTextBuffer();
    buffer.append("x".repeat(511));
    expect(buffer.saturated).toBe(false);
    buffer.append("x");
    expect(buffer.saturated).toBe(true);
  });
});

describe("client headers and ping cadence", () => {
  test("every request advertises the web-astro client", () => {
    expect(clientHeaders()).toEqual([[CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE]]);
    expect(CLIENT_HEADER_NAME).toBe("x-rom-client");
    expect(CLIENT_HEADER_VALUE).toBe("web-astro");
  });

  test("pings are cheap and the deadline is generous", () => {
    expect(PING_INTERVAL_MS).toBe(10_000);
    expect(PING_TIMEOUT_MS).toBe(15_000);
    expect(PING_TIMEOUT_MS).toBeGreaterThan(PING_INTERVAL_MS);
  });
});
