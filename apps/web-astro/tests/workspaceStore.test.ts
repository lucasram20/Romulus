import { describe, expect, test } from "bun:test";

import {
  TERMINAL_TAIL_LIMIT,
  appendTerminalTail,
  createWorkspaceStore,
  sortThreadsForInbox,
  threadQueueKind,
  type WorkspaceProject,
  type WorkspaceThread,
} from "~/state/workspaceStore";

/**
 * Workspace store transitions: inbox ordering, streaming-delta coalescing,
 * permission decisions, terminals, diffs, and preview tabs. The store performs
 * no I/O, so every case here is a pure state transition.
 */

function thread(overrides: Partial<WorkspaceThread> & { readonly id: string }): WorkspaceThread {
  return {
    projectId: "project-1",
    title: overrides.id,
    status: "idle",
    pinnedAt: null,
    archivedAt: null,
    settledAt: null,
    snoozedUntil: null,
    updatedAt: "2026-01-01T00:00:00.000Z",
    itemCount: 0,
    ...overrides,
  };
}

function project(id: string, title: string, pinnedAt: string | null = null): WorkspaceProject {
  return { id, title, workspaceRoot: `/tmp/${id}`, pinnedAt, archivedAt: null };
}

describe("threadQueueKind", () => {
  const now = new Date("2026-02-01T00:00:00.000Z");

  test("ranks archived, pinned, snoozed, settled, then active", () => {
    expect(threadQueueKind(thread({ id: "a", archivedAt: "2026-01-05T00:00:00.000Z" }), now)).toBe(
      "archived",
    );
    expect(threadQueueKind(thread({ id: "b", pinnedAt: "2026-01-05T00:00:00.000Z" }), now)).toBe(
      "pinned",
    );
    expect(threadQueueKind(thread({ id: "c", snoozedUntil: "2026-03-01T00:00:00.000Z" }), now)).toBe(
      "snoozed",
    );
    expect(threadQueueKind(thread({ id: "d", settledAt: "2026-01-05T00:00:00.000Z" }), now)).toBe(
      "settled",
    );
    expect(threadQueueKind(thread({ id: "e" }), now)).toBe("active");
  });

  test("an expired snooze falls back to settled or active", () => {
    expect(threadQueueKind(thread({ id: "a", snoozedUntil: "2026-01-01T00:00:00.000Z" }), now)).toBe(
      "active",
    );
    expect(
      threadQueueKind(
        thread({
          id: "b",
          snoozedUntil: "2026-01-01T00:00:00.000Z",
          settledAt: "2026-01-01T00:00:00.000Z",
        }),
        now,
      ),
    ).toBe("settled");
  });

  test("an unparsable snooze date is ignored", () => {
    expect(threadQueueKind(thread({ id: "a", snoozedUntil: "not-a-date" }), now)).toBe("active");
  });

  test("pinned outranks archived only when not archived", () => {
    expect(
      threadQueueKind(
        thread({
          id: "a",
          archivedAt: "2026-01-05T00:00:00.000Z",
          pinnedAt: "2026-01-05T00:00:00.000Z",
        }),
        now,
      ),
    ).toBe("archived");
  });
});

describe("sortThreadsForInbox", () => {
  test("orders by queue rank then freshest update", () => {
    const now = new Date("2026-02-01T00:00:00.000Z");
    const sorted = sortThreadsForInbox(
      [
        thread({ id: "archived", archivedAt: "2026-01-01T00:00:00.000Z" }),
        thread({ id: "active-old", updatedAt: "2026-01-01T00:00:00.000Z" }),
        thread({ id: "pinned", pinnedAt: "2026-01-01T00:00:00.000Z" }),
        thread({ id: "active-new", updatedAt: "2026-01-20T00:00:00.000Z" }),
        thread({ id: "settled", settledAt: "2026-01-02T00:00:00.000Z" }),
        thread({ id: "snoozed", snoozedUntil: "2026-03-01T00:00:00.000Z" }),
      ],
      now,
    );
    expect(sorted.map((entry) => entry.id)).toEqual([
      "pinned",
      "active-new",
      "active-old",
      "snoozed",
      "settled",
      "archived",
    ]);
  });

  test("does not mutate its input", () => {
    const input = [thread({ id: "b" }), thread({ id: "a" })];
    sortThreadsForInbox(input);
    expect(input.map((entry) => entry.id)).toEqual(["b", "a"]);
  });
});

describe("appendTerminalTail", () => {
  test("keeps the newest bytes up to the limit", () => {
    expect(appendTerminalTail("", "abc", 10)).toBe("abc");
    expect(appendTerminalTail("abc", "def", 4)).toBe("cdef");
    expect(appendTerminalTail("abc", "def", 100)).toBe("abcdef");
  });

  test("defaults to the 16k ceiling", () => {
    expect(TERMINAL_TAIL_LIMIT).toBe(16_000);
    expect(appendTerminalTail("", "x".repeat(20_000))).toHaveLength(16_000);
  });
});

describe("store defaults", () => {
  test("starts disconnected and empty", () => {
    const state = createWorkspaceStore().getState();
    expect(state.connectionStatus).toBe("closed");
    expect(state.connectionError).toBeNull();
    expect(state.descriptor).toBeNull();
    expect(state.projects).toEqual([]);
    expect(state.threads).toEqual([]);
    expect(state.activeThreadId).toBeNull();
    expect(state.turnItems).toEqual([]);
    expect(state.streamingText).toEqual({});
    expect(state.streamingThinking).toEqual({});
    expect(state.terminals).toEqual([]);
    expect(state.diffs).toEqual({});
    expect(state.previewTabs).toEqual([]);
    expect(state.activePreviewTabId).toBeNull();
    expect(state.permissionPrompts).toEqual([]);
  });

  test("accepts seeded state", () => {
    const store = createWorkspaceStore({ activeThreadId: "thread-9" });
    expect(store.getState().activeThreadId).toBe("thread-9");
  });
});

describe("connection status", () => {
  test("records an error unless the connection is open", () => {
    const store = createWorkspaceStore();
    store.getState().setConnectionStatus("reconnecting", "socket closed");
    expect(store.getState().connectionStatus).toBe("reconnecting");
    expect(store.getState().connectionError).toBe("socket closed");

    store.getState().setConnectionStatus("failed", "boom");
    expect(store.getState().connectionStatus).toBe("failed");
    expect(store.getState().connectionError).toBe("boom");

    store.getState().setConnectionStatus("open");
    expect(store.getState().connectionStatus).toBe("open");
    expect(store.getState().connectionError).toBeNull();
  });
});

describe("projects and threads sync", () => {
  test("pinned projects lead, then alphabetical", () => {
    const store = createWorkspaceStore();
    store.getState().syncProjects([
      project("3", "zeta"),
      project("1", "beta"),
      project("2", "alpha", "2026-01-01T00:00:00.000Z"),
    ]);
    expect(store.getState().projects.map((entry) => entry.id)).toEqual(["2", "1", "3"]);
  });

  test("threads land in inbox order", () => {
    const store = createWorkspaceStore();
    store.getState().syncThreads([
      thread({ id: "settled", settledAt: "2026-01-01T00:00:00.000Z" }),
      thread({ id: "pinned", pinnedAt: "2026-01-01T00:00:00.000Z" }),
      thread({ id: "fresh", updatedAt: "2026-01-30T00:00:00.000Z" }),
    ]);
    expect(store.getState().threads.map((entry) => entry.id)).toEqual(["pinned", "fresh", "settled"]);
  });
});

describe("thread selection", () => {
  test("opening a thread also selects its project", () => {
    const store = createWorkspaceStore();
    store.getState().syncThreads([
      thread({ id: "thread-a", projectId: "project-a" }),
      thread({ id: "thread-b", projectId: "project-b" }),
    ]);

    store.getState().openThread("thread-b");
    expect(store.getState().activeThreadId).toBe("thread-b");
    expect(store.getState().activeProjectId).toBe("project-b");
  });

  test("an unknown thread keeps the current project", () => {
    const store = createWorkspaceStore({ activeProjectId: "project-kept" });
    store.getState().openThread("ghost");
    expect(store.getState().activeThreadId).toBe("ghost");
    expect(store.getState().activeProjectId).toBe("project-kept");
  });

  test("clearing the thread keeps the project and selectProject wins", () => {
    const store = createWorkspaceStore({ activeProjectId: "project-a" });
    store.getState().openThread(null);
    expect(store.getState().activeThreadId).toBeNull();
    expect(store.getState().activeProjectId).toBe("project-a");

    store.getState().selectProject("project-b");
    expect(store.getState().activeProjectId).toBe("project-b");
  });
});

describe("turn items", () => {
  test("inserts new items and replaces matching ones in place", () => {
    const store = createWorkspaceStore();
    const item = {
      id: "item-1",
      threadId: "thread-a",
      kind: "agent_message" as const,
      text: "hi",
      toolName: null,
      streaming: true,
    };
    store.getState().upsertTurnItem(item);
    store.getState().upsertTurnItem({ ...item, id: "item-2", text: "second" });
    store.getState().upsertTurnItem({ ...item, text: "updated", streaming: false });

    const items = store.getState().turnItems;
    expect(items.map((entry) => entry.id)).toEqual(["item-1", "item-2"]);
    expect(items[0]?.text).toBe("updated");
    expect(items[0]?.streaming).toBe(false);
  });
});

describe("streaming deltas", () => {
  test("text deltas coalesce into one string per thread", () => {
    const store = createWorkspaceStore();
    store.getState().appendStreamDelta("thread-a", "text", "he");
    store.getState().appendStreamDelta("thread-a", "text", "llo");
    expect(store.getState().streamingText).toEqual({ "thread-a": "hello" });
    expect(store.getState().streamingThinking).toEqual({});
  });

  test("thinking deltas stay separate from text and per thread", () => {
    const store = createWorkspaceStore();
    store.getState().appendStreamDelta("thread-b", "thinking", "hmm");
    store.getState().appendStreamDelta("thread-b", "text", "answer");
    store.getState().appendStreamDelta("thread-c", "text", "other");

    expect(store.getState().streamingThinking).toEqual({ "thread-b": "hmm" });
    expect(store.getState().streamingText).toEqual({
      "thread-b": "answer",
      "thread-c": "other",
    });
  });

  test("flushStreams keeps the accumulated text and drops emptied channels", () => {
    const store = createWorkspaceStore();
    store.getState().appendStreamDelta("thread-d", "text", "abcdef");
    store.getState().flushStreams("thread-d");
    expect(store.getState().streamingText).toEqual({ "thread-d": "abcdef" });
    expect(store.getState().streamingThinking).toEqual({});

    store.getState().flushStreams("thread-never-streamed");
    expect(store.getState().streamingText).toEqual({ "thread-d": "abcdef" });
  });

  test("finishStreaming clears both channels and settles the item", () => {
    const store = createWorkspaceStore();
    store.getState().upsertTurnItem({
      id: "item-stream",
      threadId: "thread-e",
      kind: "agent_message",
      text: "",
      toolName: null,
      streaming: true,
    });
    store.getState().appendStreamDelta("thread-e", "text", "done");
    store.getState().appendStreamDelta("thread-e", "thinking", "considered");
    store.getState().finishStreaming("thread-e", "item-stream");

    expect(store.getState().streamingText).toEqual({});
    expect(store.getState().streamingThinking).toEqual({});
    expect(store.getState().turnItems[0]?.streaming).toBe(false);
  });

  test("a finished stream starts from empty when the thread resumes", () => {
    const store = createWorkspaceStore();
    store.getState().appendStreamDelta("thread-f", "text", "first");
    store.getState().finishStreaming("thread-f", "missing-item");
    store.getState().appendStreamDelta("thread-f", "text", "second");
    expect(store.getState().streamingText).toEqual({ "thread-f": "second" });
  });
});

describe("terminals", () => {
  test("upsert inserts then replaces without reordering", () => {
    const store = createWorkspaceStore();
    store.getState().upsertTerminal({ id: "t1", title: "shell", tail: "", running: true });
    store.getState().upsertTerminal({ id: "t2", title: "build", tail: "", running: true });
    store.getState().upsertTerminal({ id: "t1", title: "shell", tail: "hi", running: false });

    expect(store.getState().terminals.map((entry) => entry.id)).toEqual(["t1", "t2"]);
    expect(store.getState().terminals[0]?.tail).toBe("hi");
    expect(store.getState().terminals[0]?.running).toBe(false);
  });

  test("output appends and trims to the ceiling", () => {
    const store = createWorkspaceStore();
    store.getState().upsertTerminal({ id: "t1", title: "shell", tail: "", running: true });
    store.getState().appendTerminalOutput("t1", "a".repeat(20_000));

    const tail = store.getState().terminals[0]?.tail ?? "";
    expect(tail).toHaveLength(TERMINAL_TAIL_LIMIT);
    expect(tail.endsWith("a")).toBe(true);

    store.getState().appendTerminalOutput("t1", "-end");
    expect(store.getState().terminals[0]?.tail.endsWith("-end")).toBe(true);
  });

  test("unknown terminal output is a no-op and close removes the tab", () => {
    const store = createWorkspaceStore();
    store.getState().upsertTerminal({ id: "t1", title: "shell", tail: "", running: true });
    store.getState().appendTerminalOutput("ghost", "ignored");
    expect(store.getState().terminals).toHaveLength(1);

    store.getState().closeTerminal("t1");
    expect(store.getState().terminals).toEqual([]);
  });
});

describe("diff summaries", () => {
  test("are keyed per project and replaced wholesale", () => {
    const store = createWorkspaceStore();
    store.getState().setDiffSummary("project-a", {
      branch: "main",
      files: [{ path: "a.ts", additions: 2, deletions: 1, binary: false }],
    });
    store.getState().setDiffSummary("project-b", { branch: null, files: [] });
    store.getState().setDiffSummary("project-a", {
      branch: "dev",
      files: [{ path: "b.ts", additions: 0, deletions: 4, binary: false }],
    });

    expect(store.getState().diffs["project-a"]?.branch).toBe("dev");
    expect(store.getState().diffs["project-a"]?.files.map((file) => file.path)).toEqual(["b.ts"]);
    expect(store.getState().diffs["project-b"]?.branch).toBeNull();
  });
});

describe("preview tabs", () => {
  test("opening activates the tab and dedupes by id", () => {
    const store = createWorkspaceStore();
    store.getState().openPreviewTab({ id: "p1", title: "One", url: "http://127.0.0.1:5733/" });
    store.getState().openPreviewTab({ id: "p2", title: "Two", url: "about:blank" });
    expect(store.getState().previewTabs.map((tab) => tab.id)).toEqual(["p1", "p2"]);
    expect(store.getState().activePreviewTabId).toBe("p2");

    store.getState().openPreviewTab({ id: "p1", title: "One renamed", url: "http://127.0.0.1:5733/x" });
    expect(store.getState().previewTabs).toHaveLength(2);
    expect(store.getState().previewTabs[0]?.title).toBe("One renamed");
    expect(store.getState().activePreviewTabId).toBe("p1");
  });

  test("selecting and closing tabs keeps a sensible active tab", () => {
    const store = createWorkspaceStore();
    store.getState().openPreviewTab({ id: "p1", title: "One", url: "about:blank" });
    store.getState().openPreviewTab({ id: "p2", title: "Two", url: "about:blank" });

    store.getState().selectPreviewTab("p1");
    expect(store.getState().activePreviewTabId).toBe("p1");

    store.getState().closePreviewTab("p2");
    expect(store.getState().activePreviewTabId).toBe("p1");

    store.getState().closePreviewTab("p1");
    expect(store.getState().previewTabs).toEqual([]);
    expect(store.getState().activePreviewTabId).toBeNull();
  });

  test("closing an inactive tab leaves the selection alone", () => {
    const store = createWorkspaceStore();
    store.getState().openPreviewTab({ id: "p1", title: "One", url: "about:blank" });
    store.getState().openPreviewTab({ id: "p2", title: "Two", url: "about:blank" });
    store.getState().closePreviewTab("p1");
    expect(store.getState().activePreviewTabId).toBe("p2");
  });
});

describe("permission prompts", () => {
  test("adds once per id and resolves with the prompt", () => {
    const store = createWorkspaceStore();
    const prompt = {
      id: "perm-1",
      threadId: "thread-a",
      toolName: "shell",
      summary: "rm -rf build",
    };
    store.getState().addPermissionPrompt(prompt);
    store.getState().addPermissionPrompt({ ...prompt, summary: "duplicate" });
    expect(store.getState().permissionPrompts).toHaveLength(1);
    expect(store.getState().permissionPrompts[0]?.summary).toBe("rm -rf build");

    const resolved = store.getState().resolvePermissionPrompt("perm-1", "approve");
    expect(resolved?.id).toBe("perm-1");
    expect(store.getState().permissionPrompts).toEqual([]);
  });

  test("resolving an unknown prompt returns null and changes nothing", () => {
    const store = createWorkspaceStore();
    store.getState().addPermissionPrompt({
      id: "perm-2",
      threadId: "thread-a",
      toolName: "shell",
      summary: "ls",
    });
    expect(store.getState().resolvePermissionPrompt("ghost", "reject")).toBeNull();
    expect(store.getState().permissionPrompts).toHaveLength(1);
  });

  test("decision kinds are recorded by the caller, not the store", () => {
    const store = createWorkspaceStore();
    for (const decision of ["approve", "reject"] as const) {
      store.getState().addPermissionPrompt({
        id: `perm-${decision}`,
        threadId: "thread-a",
        toolName: "shell",
        summary: decision,
      });
      expect(store.getState().resolvePermissionPrompt(`perm-${decision}`, decision)?.id).toBe(
        `perm-${decision}`,
      );
    }
    expect(store.getState().permissionPrompts).toEqual([]);
  });
});

describe("store instances", () => {
  test("two stores do not share thread selection", () => {
    const first = createWorkspaceStore();
    const second = createWorkspaceStore();
    first.getState().openThread("thread-a");
    expect(first.getState().activeThreadId).toBe("thread-a");
    expect(second.getState().activeThreadId).toBeNull();
  });

  test("subscribers observe transitions", () => {
    const store = createWorkspaceStore();
    const seen: Array<string> = [];
    const unsubscribe = store.subscribe((state) => seen.push(state.connectionStatus));
    store.getState().setConnectionStatus("connecting");
    store.getState().setConnectionStatus("open");
    unsubscribe();
    store.getState().setConnectionStatus("closed");
    expect(seen).toEqual(["connecting", "open"]);
  });
});
