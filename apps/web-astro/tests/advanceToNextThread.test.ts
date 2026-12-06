import { describe, expect, test } from "bun:test";

import { workspaceCommands } from "~/components/CommandPalette";
import {
  findNextThreadId,
  isEligibleNextThread,
  isSendAndNextShortcut,
  planAdvanceToNextThread,
  sendAndNextShortcutHint,
} from "~/state/advanceToNextThread";
import { createWorkspaceStore, type WorkspaceThread } from "~/state/workspaceStore";

function makeThread(
  overrides: Partial<WorkspaceThread> & { readonly id: string },
): WorkspaceThread {
  return {
    projectId: "proj-1",
    title: overrides.id,
    status: "idle",
    pinnedAt: null,
    archivedAt: null,
    settledAt: null,
    snoozedUntil: null,
    updatedAt: "2026-02-01T00:00:00.000Z",
    itemCount: 1,
    ...overrides,
  };
}

describe("isEligibleNextThread", () => {
  const now = new Date("2026-02-10T00:00:00.000Z");

  test("excludes current, archived, settled, and actively snoozed threads", () => {
    expect(isEligibleNextThread(makeThread({ id: "t1" }), "t1", now)).toBe(false);
    expect(
      isEligibleNextThread(
        makeThread({ id: "t2", archivedAt: "2026-02-01T00:00:00.000Z" }),
        "t1",
        now,
      ),
    ).toBe(false);
    expect(
      isEligibleNextThread(
        makeThread({ id: "t3", settledAt: "2026-02-01T00:00:00.000Z" }),
        "t1",
        now,
      ),
    ).toBe(false);
    expect(
      isEligibleNextThread(
        makeThread({ id: "t4", snoozedUntil: "2026-02-11T00:00:00.000Z" }),
        "t1",
        now,
      ),
    ).toBe(false);
  });

  test("accepts active, pinned, and expired-snooze threads", () => {
    expect(isEligibleNextThread(makeThread({ id: "t2" }), "t1", now)).toBe(true);
    expect(
      isEligibleNextThread(
        makeThread({ id: "t3", pinnedAt: "2026-02-01T00:00:00.000Z" }),
        "t1",
        now,
      ),
    ).toBe(true);
    expect(
      isEligibleNextThread(
        makeThread({ id: "t4", snoozedUntil: "2026-02-05T00:00:00.000Z" }),
        "t1",
        now,
      ),
    ).toBe(true);
  });
});

describe("findNextThreadId", () => {
  const now = new Date("2026-02-10T00:00:00.000Z");

  test("advances to the next active thread and skips archived, settled, and snoozed threads", () => {
    const threads = [
      makeThread({ id: "t1" }),
      makeThread({ id: "t-archived", archivedAt: "2026-02-01T00:00:00.000Z" }),
      makeThread({ id: "t-settled", settledAt: "2026-02-01T00:00:00.000Z" }),
      makeThread({ id: "t-snoozed", snoozedUntil: "2026-03-01T00:00:00.000Z" }),
      makeThread({ id: "t2" }),
      makeThread({ id: "t3" }),
    ];
    expect(findNextThreadId(threads, "t1", { now })).toBe("t2");
    expect(findNextThreadId(threads, "t2", { now })).toBe("t3");
  });

  test("prefers unread active threads ahead of read ones", () => {
    const threads = [
      makeThread({ id: "t1" }),
      makeThread({ id: "t2", unread: false }),
      makeThread({ id: "t3", unread: true }),
      makeThread({ id: "t4", unread: true }),
    ];
    expect(findNextThreadId(threads, "t1", { now })).toBe("t3");
  });

  test("stops at the end of the list by default and wraps only when requested", () => {
    const threads = [makeThread({ id: "t1", unread: true }), makeThread({ id: "t2" })];
    expect(findNextThreadId(threads, "t2", { now })).toBeNull();
    expect(findNextThreadId(threads, "t2", { now, wrap: true })).toBe("t1");
  });

  test("picks the first eligible thread when current thread is absent", () => {
    const threads = [
      makeThread({ id: "t-archived", archivedAt: "2026-02-01T00:00:00.000Z" }),
      makeThread({ id: "t1" }),
      makeThread({ id: "t2", unread: true }),
    ];
    expect(findNextThreadId(threads, "missing", { now })).toBe("t2");
  });
});

describe("planAdvanceToNextThread", () => {
  test("snapshots candidates before send so list reordering does not alter target", () => {
    const store = createWorkspaceStore();
    store
      .getState()
      .syncThreads([
        makeThread({ id: "t1", updatedAt: "2026-02-03T00:00:00.000Z" }),
        makeThread({ id: "t2", updatedAt: "2026-02-02T00:00:00.000Z" }),
        makeThread({ id: "t3", updatedAt: "2026-02-01T00:00:00.000Z" }),
      ]);
    store.getState().openThread("t2");

    const advance = planAdvanceToNextThread(store, "t2");
    // Simulate t2 moving to the top of the inbox when a turn starts.
    store
      .getState()
      .syncThreads([
        makeThread({ id: "t2", updatedAt: "2026-02-05T00:00:00.000Z" }),
        makeThread({ id: "t1", updatedAt: "2026-02-03T00:00:00.000Z" }),
        makeThread({ id: "t3", updatedAt: "2026-02-01T00:00:00.000Z" }),
      ]);

    expect(advance()).toBe("t3");
    expect(store.getState().activeThreadId).toBe("t3");
  });

  test("skips a snapshotted thread that became archived before advance runs", () => {
    const store = createWorkspaceStore();
    store
      .getState()
      .syncThreads([
        makeThread({ id: "t1", updatedAt: "2026-02-03T00:00:00.000Z" }),
        makeThread({ id: "t2", updatedAt: "2026-02-02T00:00:00.000Z" }),
        makeThread({ id: "t3", updatedAt: "2026-02-01T00:00:00.000Z" }),
      ]);
    const advance = planAdvanceToNextThread(store, "t1");

    store.getState().syncThreads([
      makeThread({ id: "t1", updatedAt: "2026-02-03T00:00:00.000Z" }),
      makeThread({
        id: "t2",
        archivedAt: "2026-02-04T00:00:00.000Z",
        updatedAt: "2026-02-02T00:00:00.000Z",
      }),
      makeThread({ id: "t3", updatedAt: "2026-02-01T00:00:00.000Z" }),
    ]);

    expect(advance()).toBe("t3");
    expect(store.getState().activeThreadId).toBe("t3");
  });
});

describe("send-and-next shortcut", () => {
  test("matches Cmd+Enter on macOS and Ctrl+Enter on Windows/Linux", () => {
    const cmdEnter = {
      key: "Enter",
      metaKey: true,
      ctrlKey: false,
      altKey: false,
      shiftKey: false,
    };
    const ctrlEnter = {
      key: "Enter",
      metaKey: false,
      ctrlKey: true,
      altKey: false,
      shiftKey: false,
    };
    const shiftCmdEnter = {
      key: "Enter",
      metaKey: true,
      ctrlKey: false,
      altKey: false,
      shiftKey: true,
    };

    expect(isSendAndNextShortcut(cmdEnter, "MacIntel")).toBe(true);
    expect(isSendAndNextShortcut(ctrlEnter, "MacIntel")).toBe(false);
    expect(isSendAndNextShortcut(shiftCmdEnter, "MacIntel")).toBe(false);

    expect(isSendAndNextShortcut(ctrlEnter, "Win32")).toBe(true);
    expect(isSendAndNextShortcut(cmdEnter, "Win32")).toBe(false);
    expect(isSendAndNextShortcut(ctrlEnter, "Linux x86_64")).toBe(true);

    expect(sendAndNextShortcutHint("MacIntel")).toBe("Cmd+Enter");
    expect(sendAndNextShortcutHint("Win32")).toBe("Ctrl+Enter");
  });

  test("command palette registers a Go to next thread command", () => {
    const store = createWorkspaceStore();
    store
      .getState()
      .syncThreads([
        makeThread({ id: "t1", updatedAt: "2026-02-02T00:00:00.000Z" }),
        makeThread({ id: "t2", updatedAt: "2026-02-01T00:00:00.000Z" }),
      ]);
    store.getState().openThread("t1");

    const nextCmd = workspaceCommands(store).find((cmd) => cmd.id === "thread.next");
    expect(nextCmd).toBeDefined();
    nextCmd?.run();
    expect(store.getState().activeThreadId).toBe("t2");
  });
});
