import { threadQueueKind, type WorkspaceStore, type WorkspaceThread } from "~/state/workspaceStore";

export interface AdvanceToNextThreadOptions {
  readonly now?: Date;
  /** Wrap back to earlier eligible threads when at the end of the list. Defaults to false for send-and-next. */
  readonly wrap?: boolean;
}

export interface ShortcutKeyEventLike {
  readonly key: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
}

/** True when `thread` is another active or pinned thread (never current, archived, settled, or snoozed). */
export function isEligibleNextThread(
  thread: WorkspaceThread,
  currentThreadId: string | null,
  now: Date = new Date(),
): boolean {
  if (thread.id === currentThreadId) return false;
  const kind = threadQueueKind(thread, now);
  return kind === "pinned" || kind === "active";
}

function orderedCandidateThreads(
  threads: ReadonlyArray<WorkspaceThread>,
  currentThreadId: string | null,
  options: AdvanceToNextThreadOptions = {},
): Array<WorkspaceThread> {
  const now = options.now ?? new Date();
  const wrap = options.wrap ?? false;
  const currentIndex =
    currentThreadId === null
      ? -1
      : threads.findIndex((candidate) => candidate.id === currentThreadId);

  const after = currentIndex === -1 ? [...threads] : threads.slice(currentIndex + 1);
  const before = wrap && currentIndex > 0 ? threads.slice(0, currentIndex) : [];

  const eligibleAfter = after.filter((thread) =>
    isEligibleNextThread(thread, currentThreadId, now),
  );
  const eligibleBefore = before.filter((thread) =>
    isEligibleNextThread(thread, currentThreadId, now),
  );

  // Prefer unread active threads first while preserving workspace order within each tier.
  return [
    ...eligibleAfter.filter((thread) => thread.unread === true),
    ...eligibleBefore.filter((thread) => thread.unread === true),
    ...eligibleAfter.filter((thread) => thread.unread !== true),
    ...eligibleBefore.filter((thread) => thread.unread !== true),
  ];
}

/** Computes the next active/unread thread ID to advance to after sending, or null when none remain. */
export function findNextThreadId(
  threads: ReadonlyArray<WorkspaceThread>,
  currentThreadId: string | null,
  options: AdvanceToNextThreadOptions = {},
): string | null {
  return orderedCandidateThreads(threads, currentThreadId, options)[0]?.id ?? null;
}

/**
 * Snapshots candidate next threads before sending (since starting a turn can
 * re-sort the list), then opens the first candidate still eligible at advance time.
 */
export function planAdvanceToNextThread(
  store: WorkspaceStore,
  currentThreadId: string,
  options: AdvanceToNextThreadOptions = {},
): () => string | null {
  const snapshotIds = orderedCandidateThreads(
    store.getState().threads,
    currentThreadId,
    options,
  ).map((thread) => thread.id);

  return () => {
    const now = options.now ?? new Date();
    const liveThreads = store.getState().threads;
    const byId = new Map(liveThreads.map((thread) => [thread.id, thread]));
    const nextId =
      snapshotIds.find((candidateId) => {
        const live = byId.get(candidateId);
        return live !== undefined && isEligibleNextThread(live, currentThreadId, now);
      }) ?? null;
    store.getState().openThread(nextId);
    return nextId;
  };
}

export function isMacPlatform(platform?: string): boolean {
  const value = platform ?? (typeof navigator !== "undefined" ? navigator.platform : "");
  return /mac|iphone|ipad|ipod/i.test(value);
}

/** Matches Cmd+Enter on macOS and Ctrl+Enter on Windows/Linux without Shift or Alt. */
export function isSendAndNextShortcut(event: ShortcutKeyEventLike, platform?: string): boolean {
  if (event.key !== "Enter" || event.shiftKey || event.altKey) return false;
  return isMacPlatform(platform)
    ? event.metaKey && !event.ctrlKey
    : event.ctrlKey && !event.metaKey;
}

export function sendAndNextShortcutHint(platform?: string): string {
  return isMacPlatform(platform) ? "Cmd+Enter" : "Ctrl+Enter";
}
