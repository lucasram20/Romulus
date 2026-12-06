export interface PendingBackgroundTaskLike {
  readonly kind: string;
  readonly taskId: string;
}

export interface SubagentThreadLike {
  readonly status: string;
  readonly runningSubagentCount?: number;
  readonly pendingBackgroundTasks?: ReadonlyArray<PendingBackgroundTaskLike>;
}

/** Active working states where a thread is executing a turn. */
export function isThreadWorking(status: string): boolean {
  const normalized = status.trim().toLowerCase();
  return normalized === "working" || normalized === "running" || normalized === "streaming";
}

/**
 * Resolves active subagents running on a thread, including while the parent
 * thread itself is still Working.
 */
export function getRunningSubagentCount(thread: SubagentThreadLike): number {
  if (
    typeof thread.runningSubagentCount === "number" &&
    Number.isFinite(thread.runningSubagentCount)
  ) {
    return Math.max(0, Math.floor(thread.runningSubagentCount));
  }
  if (!thread.pendingBackgroundTasks || thread.pendingBackgroundTasks.length === 0) {
    return 0;
  }
  const seenIds = new Set<string>();
  let count = 0;
  for (const task of thread.pendingBackgroundTasks) {
    if (task.kind !== "subagent") continue;
    if (task.taskId !== "") {
      if (seenIds.has(task.taskId)) continue;
      seenIds.add(task.taskId);
    }
    count += 1;
  }
  return count;
}

export function formatRunningSubagentsLabel(count: number): string | null {
  if (!Number.isFinite(count) || count <= 0) return null;
  const whole = Math.floor(count);
  return whole === 1 ? "1 subagent" : `${whole} subagents`;
}
