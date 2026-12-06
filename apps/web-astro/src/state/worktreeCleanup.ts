export interface WorktreeThreadLike {
  readonly id: string;
  readonly worktreePath?: string | null;
}

/** Normalizes slashes, trailing separators, and Windows drive-letter casing for equality checks. */
export function normalizeWorktreePathForComparison(worktreePath: string): string {
  const trimmed = worktreePath.trim().replace(/\\/g, "/");
  if (trimmed === "") return "";
  const withoutTrailing = trimmed === "/" ? "/" : trimmed.replace(/\/+$/, "");
  return /^[A-Za-z]:/.test(withoutTrailing)
    ? `${withoutTrailing.slice(0, 2).toLowerCase()}${withoutTrailing.slice(2)}`
    : withoutTrailing;
}

/**
 * Returns the thread's worktree path only when no other surviving thread uses it.
 * Prevents deleting a shared worktree out from under another active thread.
 */
export function getOrphanedWorktreePathForThread(
  threads: ReadonlyArray<WorktreeThreadLike>,
  threadId: string,
  removedThreadIds?: ReadonlySet<string>,
): string | null {
  const target = threads.find((thread) => thread.id === threadId);
  if (!target) return null;

  const trimmedPath = target.worktreePath?.trim() ?? "";
  if (trimmedPath === "") return null;

  const targetKey = normalizeWorktreePathForComparison(trimmedPath);
  const sharedWithAnother = threads.some((candidate) => {
    if (candidate.id === threadId || removedThreadIds?.has(candidate.id)) return false;
    const candidatePath = candidate.worktreePath?.trim() ?? "";
    if (candidatePath === "") return false;
    return normalizeWorktreePathForComparison(candidatePath) === targetKey;
  });

  return sharedWithAnother ? null : trimmedPath;
}

/**
 * Re-checks live thread occupants right before removing a worktree so a thread
 * that joined while confirmation was open keeps its checkout intact.
 */
export async function resolveSafeWorktreeDeletion(input: {
  readonly threadId: string;
  readonly worktreePath: string | null;
  readonly getLiveThreads: () => ReadonlyArray<WorktreeThreadLike>;
  readonly removedThreadIds?: ReadonlySet<string> | undefined;
  readonly loadServerOccupants?:
    | ((worktreePath: string) => Promise<ReadonlyArray<string> | null>)
    | undefined;
}): Promise<string | null> {
  const trimmedPath = input.worktreePath?.trim() ?? "";
  if (trimmedPath === "") return null;

  const liveThreads = input.getLiveThreads();
  const withTarget: Array<WorktreeThreadLike> = liveThreads.some((t) => t.id === input.threadId)
    ? [...liveThreads]
    : [{ id: input.threadId, worktreePath: trimmedPath }, ...liveThreads];

  const locallyOrphaned = getOrphanedWorktreePathForThread(
    withTarget,
    input.threadId,
    input.removedThreadIds,
  );
  if (locallyOrphaned === null) return null;

  if (input.loadServerOccupants) {
    const occupants = await input.loadServerOccupants(locallyOrphaned).catch(() => null);
    if (occupants === null) return null;
    const hasOtherOccupant = occupants.some(
      (id) => id !== input.threadId && !input.removedThreadIds?.has(id),
    );
    if (hasOtherOccupant) return null;
  }

  return locallyOrphaned;
}

export function formatWorktreePathForDisplay(worktreePath: string): string {
  const trimmed = worktreePath.trim();
  if (trimmed === "") return worktreePath;
  const normalized = trimmed.replace(/\\/g, "/").replace(/\/+$/, "");
  const parts = normalized.split("/");
  const last = parts.at(-1)?.trim() ?? "";
  return last.length > 0 ? last : trimmed;
}
