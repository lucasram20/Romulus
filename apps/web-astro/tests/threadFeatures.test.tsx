import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import { DiffPanel } from "~/components/DiffPanel";
import { ThreadGoalBanner, ThreadView } from "~/components/ThreadView";
import { RunningSubagentsBadge, ThreadInbox } from "~/components/WorkspaceView";
import { getThreadActionControls, getThreadGoalControls } from "~/state/threadControls";
import {
  THREAD_DETAILS_EXPANDED_KEY_PREFIX,
  clearThreadDetailsExpanded,
  readThreadDetailsExpanded,
  setThreadDetailsExpanded,
} from "~/state/threadDetailsExpanded";
import {
  formatRunningSubagentsLabel,
  getRunningSubagentCount,
  isThreadWorking,
} from "~/state/threadStatus";
import {
  formatWorktreePathForDisplay,
  getOrphanedWorktreePathForThread,
  normalizeWorktreePathForComparison,
  resolveSafeWorktreeDeletion,
} from "~/state/worktreeCleanup";
import {
  appendFileReferenceToDraft,
  createWorkspaceStore,
  type WorkspaceThread,
} from "~/state/workspaceStore";

class MemoryStorage {
  readonly entries = new Map<string, string>();
  getItem(key: string): string | null {
    return this.entries.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    this.entries.set(key, value);
  }
  removeItem(key: string): void {
    this.entries.delete(key);
  }
}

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
    itemCount: 2,
    ...overrides,
  };
}

describe("running subagents badge", () => {
  test("counts running subagents while working and falls back to pending background tasks", () => {
    expect(isThreadWorking("working")).toBe(true);
    expect(isThreadWorking("Running")).toBe(true);
    expect(isThreadWorking("idle")).toBe(false);

    expect(
      getRunningSubagentCount({
        status: "working",
        runningSubagentCount: 2,
      }),
    ).toBe(2);
    expect(
      getRunningSubagentCount({
        status: "idle",
        pendingBackgroundTasks: [
          { kind: "subagent", taskId: "a" },
          { kind: "subagent", taskId: "a" },
          { kind: "subagent", taskId: "b" },
          { kind: "pull_request", taskId: "pr-1" },
        ],
      }),
    ).toBe(2);
    expect(formatRunningSubagentsLabel(1)).toBe("1 subagent");
    expect(formatRunningSubagentsLabel(3)).toBe("3 subagents");
    expect(formatRunningSubagentsLabel(0)).toBeNull();
  });

  test("renders subagents badge on working threads in both inbox rows and thread header", () => {
    const workingThread = makeThread({
      id: "t-work",
      title: "Refactor protocol",
      status: "working",
      runningSubagentCount: 2,
    });
    const inboxHtml = renderToStaticMarkup(
      <ThreadInbox
        threads={[workingThread]}
        activeThreadId={null}
        onOpenThread={() => undefined}
      />,
    );
    expect(inboxHtml).toContain("running-subagents-badge");
    expect(inboxHtml).toContain("2 subagents");
    expect(inboxHtml).toContain("Working");

    const store = createWorkspaceStore();
    store.getState().syncThreads([workingThread]);
    const threadHtml = renderToStaticMarkup(<ThreadView threadId="t-work" store={store} />);
    expect(threadHtml).toContain("running-subagents-badge");
    expect(threadHtml).toContain("2 subagents");
    expect(renderToStaticMarkup(<RunningSubagentsBadge count={0} />)).toBe("");
  });
});

describe("add previewed files to draft", () => {
  test("formats file mentions cleanly, quotes paths with spaces, and avoids duplicates", () => {
    expect(appendFileReferenceToDraft("", "src/app.ts")).toBe("@src/app.ts ");
    expect(appendFileReferenceToDraft("Check this", "src/app.ts")).toBe("Check this @src/app.ts ");
    expect(appendFileReferenceToDraft("Check this @src/app.ts ", "src/app.ts")).toBe(
      "Check this @src/app.ts ",
    );
    expect(appendFileReferenceToDraft("", "docs/my file.md")).toBe('@"docs/my file.md" ');
    expect(appendFileReferenceToDraft("Keep", "   ")).toBe("Keep");
  });

  test("store appendFileToDraft updates the thread draft and DiffPanel renders the action button", () => {
    const store = createWorkspaceStore();
    store.getState().appendFileToDraft("t-1", "src/components/DiffPanel.tsx");
    expect(store.getState().composerDrafts["t-1"]).toBe("@src/components/DiffPanel.tsx ");

    const sampleDiff = ["diff --git a/src/app.ts b/src/app.ts", "@@ -1 +1 @@", "-old", "+new"].join(
      "\n",
    );
    const withButton = renderToStaticMarkup(
      <DiffPanel diffText={sampleDiff} onAddFileToDraft={() => undefined} />,
    );
    expect(withButton).toContain("Add to draft");

    const withoutButton = renderToStaticMarkup(<DiffPanel diffText={sampleDiff} />);
    expect(withoutButton).not.toContain("Add to draft");
  });
});

describe("goal line server-accepted controls", () => {
  const pausedGoal = { objective: "Finish migration", status: "paused" as const };
  const activeGoal = { objective: "Finish migration", status: "active" as const };
  const completeGoal = { objective: "Finish migration", status: "complete" as const };

  test("matches server driver rules for Antigravity, Claude, and other drivers", () => {
    expect(
      getThreadGoalControls({ goal: pausedGoal, providerDriver: "antigravity", isWorking: false }),
    ).toEqual({ canClear: false, canResume: false });

    expect(
      getThreadGoalControls({ goal: pausedGoal, providerDriver: "claudeAgent", isWorking: false }),
    ).toEqual({ canClear: true, canResume: false });

    expect(
      getThreadGoalControls({ goal: pausedGoal, providerDriver: "mistral-vibe", isWorking: false }),
    ).toEqual({ canClear: true, canResume: true });

    expect(
      getThreadGoalControls({ goal: pausedGoal, providerDriver: "mistral-vibe", isWorking: true }),
    ).toEqual({ canClear: true, canResume: false });

    expect(
      getThreadGoalControls({ goal: activeGoal, providerDriver: "mistral-vibe", isWorking: false }),
    ).toEqual({ canClear: true, canResume: false });

    expect(
      getThreadGoalControls({
        goal: completeGoal,
        providerDriver: "mistral-vibe",
        isWorking: false,
      }),
    ).toEqual({ canClear: true, canResume: false });

    expect(
      getThreadGoalControls({
        goal: pausedGoal,
        providerDriver: "mistral-vibe",
        isWorking: false,
        canOperate: false,
      }),
    ).toEqual({ canClear: false, canResume: false });
  });

  test("renders only accepted goal buttons and derives valid thread actions", () => {
    const antigravityHtml = renderToStaticMarkup(
      <ThreadGoalBanner
        goal={pausedGoal}
        providerDriver="antigravity"
        isWorking={false}
        onResume={() => undefined}
        onClear={() => undefined}
      />,
    );
    expect(antigravityHtml).not.toContain("thread-goal-resume");
    expect(antigravityHtml).not.toContain("thread-goal-clear");

    const claudeHtml = renderToStaticMarkup(
      <ThreadGoalBanner
        goal={pausedGoal}
        providerDriver="claudeAgent"
        isWorking={false}
        onResume={() => undefined}
        onClear={() => undefined}
      />,
    );
    expect(claudeHtml).not.toContain("thread-goal-resume");
    expect(claudeHtml).toContain("thread-goal-clear");

    const mistralHtml = renderToStaticMarkup(
      <ThreadGoalBanner
        goal={pausedGoal}
        providerDriver="mistral-vibe"
        isWorking={false}
        onResume={() => undefined}
        onClear={() => undefined}
      />,
    );
    expect(mistralHtml).toContain("thread-goal-resume");
    expect(mistralHtml).toContain("thread-goal-clear");

    expect(
      getThreadActionControls({ status: "working", archivedAt: null, settledAt: null }),
    ).toEqual({
      canInterrupt: true,
      canSettle: false,
      canReopen: false,
      canArchive: true,
      canUnarchive: false,
    });
  });
});

describe("thread details PR/issue expansion persistence", () => {
  test("persists expansion per thread and section across updates and clears on delete", () => {
    const storage = new MemoryStorage();
    expect(THREAD_DETAILS_EXPANDED_KEY_PREFIX).toBe("rom.threadDetailsExpanded.v1:");

    expect(readThreadDetailsExpanded("t-exp", "pullRequests", storage)).toBe(false);
    setThreadDetailsExpanded("t-exp", "pullRequests", true, storage);
    expect(readThreadDetailsExpanded("t-exp", "pullRequests", storage)).toBe(true);
    expect(readThreadDetailsExpanded("t-exp", "issues", storage)).toBe(false);

    clearThreadDetailsExpanded("t-exp", storage);
    expect(readThreadDetailsExpanded("t-exp", "pullRequests", storage)).toBe(false);
  });

  test("keeps PR list open across thread updates in rendered ThreadView", () => {
    const threadId = "t-pr-persist";
    clearThreadDetailsExpanded(threadId);
    const store = createWorkspaceStore();
    const prs = [
      { id: "pr-1", title: "PR #101 Initial", url: "https://example.invalid/pr/101" },
      { id: "pr-2", title: "PR #102 Follow-up", url: "https://example.invalid/pr/102" },
    ];
    store.getState().syncThreads([makeThread({ id: threadId, pullRequests: prs })]);

    const collapsedHtml = renderToStaticMarkup(<ThreadView threadId={threadId} store={store} />);
    expect(collapsedHtml).toContain("PR #101 Initial");
    expect(collapsedHtml).not.toContain("PR #102 Follow-up");
    expect(collapsedHtml).toContain("Show 1 more");

    setThreadDetailsExpanded(threadId, "pullRequests", true);
    // Simulate a server thread update adding another PR.
    store.getState().syncThreads([
      makeThread({
        id: threadId,
        pullRequests: [
          ...prs,
          { id: "pr-3", title: "PR #103 Polish", url: "https://example.invalid/pr/103" },
        ],
      }),
    ]);

    const expandedHtml = renderToStaticMarkup(<ThreadView threadId={threadId} store={store} />);
    expect(expandedHtml).toContain("PR #102 Follow-up");
    expect(expandedHtml).toContain("PR #103 Polish");
    expect(expandedHtml).toContain("Show less");

    clearThreadDetailsExpanded(threadId);
  });
});

describe("safe worktree deletion", () => {
  test("never flags a worktree as orphaned while another thread shares it", () => {
    expect(normalizeWorktreePathForComparison("C:\\Repo\\wt\\")).toBe("c:/Repo/wt");
    expect(normalizeWorktreePathForComparison("c:/Repo/wt")).toBe("c:/Repo/wt");

    const shared = [
      makeThread({ id: "t1", worktreePath: "C:\\Repo\\wt\\" }),
      makeThread({ id: "t2", worktreePath: "c:/Repo/wt" }),
    ];
    expect(getOrphanedWorktreePathForThread(shared, "t1")).toBeNull();
    expect(getOrphanedWorktreePathForThread(shared, "t2")).toBeNull();

    const unique = [
      makeThread({ id: "t1", worktreePath: "/repo/wt-a" }),
      makeThread({ id: "t2", worktreePath: "/repo/wt-b" }),
    ];
    expect(getOrphanedWorktreePathForThread(unique, "t1")).toBe("/repo/wt-a");
    expect(formatWorktreePathForDisplay("/repo/wt-a/")).toBe("wt-a");
  });

  test("re-checks live threads and server occupants right before deleting worktree", async () => {
    let liveThreads = [makeThread({ id: "t1", worktreePath: "/repo/wt-a" })];

    // Another thread joins the same worktree before confirmation finishes.
    liveThreads = [...liveThreads, makeThread({ id: "t-joined", worktreePath: "/repo/wt-a/" })];
    const blockedLocally = await resolveSafeWorktreeDeletion({
      threadId: "t1",
      worktreePath: "/repo/wt-a",
      getLiveThreads: () => liveThreads,
    });
    expect(blockedLocally).toBeNull();

    // Server reports an idle child thread occupying the worktree.
    const blockedByServer = await resolveSafeWorktreeDeletion({
      threadId: "t1",
      worktreePath: "/repo/wt-a",
      getLiveThreads: () => [],
      loadServerOccupants: async () => ["t1", "child-thread-9"],
    });
    expect(blockedByServer).toBeNull();

    // Server error keeps the worktree safe.
    const blockedByFailure = await resolveSafeWorktreeDeletion({
      threadId: "t1",
      worktreePath: "/repo/wt-a",
      getLiveThreads: () => [],
      loadServerOccupants: async () => null,
    });
    expect(blockedByFailure).toBeNull();

    // Only when both local and server confirm no other occupant is deletion allowed.
    const allowed = await resolveSafeWorktreeDeletion({
      threadId: "t1",
      worktreePath: "/repo/wt-a",
      getLiveThreads: () => [],
      loadServerOccupants: async () => ["t1"],
    });
    expect(allowed).toBe("/repo/wt-a");
  });

  test("workspaceStore.deleteThread preserves shared worktrees and reports orphaned ones", () => {
    const store = createWorkspaceStore();
    store
      .getState()
      .syncThreads([
        makeThread({ id: "t1", worktreePath: "/repo/shared" }),
        makeThread({ id: "t2", worktreePath: "/repo/shared/" }),
        makeThread({ id: "t3", worktreePath: "/repo/solo" }),
      ]);

    const first = store.getState().deleteThread("t1");
    expect(first.removed?.id).toBe("t1");
    expect(first.orphanedWorktreePath).toBeNull();

    const third = store.getState().deleteThread("t3");
    expect(third.removed?.id).toBe("t3");
    expect(third.orphanedWorktreePath).toBe("/repo/solo");
  });
});
