import { isThreadWorking } from "~/state/threadStatus";

export type ThreadGoalStatus = "active" | "paused" | "stopped" | "complete" | "failed";

export interface ThreadGoal {
  readonly objective: string;
  readonly status: ThreadGoalStatus;
  readonly usageSummary?: string | null;
}

export interface ThreadGoalControlAvailability {
  readonly canClear: boolean;
  readonly canResume: boolean;
}

export interface ThreadActionAvailability {
  readonly canInterrupt: boolean;
  readonly canSettle: boolean;
  readonly canReopen: boolean;
  readonly canArchive: boolean;
  readonly canUnarchive: boolean;
}

/**
 * Only offers goal controls the server accepts for this driver and state.
 * Antigravity rejects all goal controls; Claude rejects resume; resume also waits until idle.
 */
export function getThreadGoalControls(input: {
  readonly goal: ThreadGoal | null | undefined;
  readonly providerDriver?: string | null | undefined;
  readonly isWorking: boolean;
  readonly canOperate?: boolean | undefined;
}): ThreadGoalControlAvailability {
  if (!input.goal || input.canOperate === false) {
    return { canClear: false, canResume: false };
  }
  const driver = input.providerDriver?.trim().toLowerCase() ?? "";
  const canClear = driver !== "antigravity";
  const supportsResume = canClear && driver !== "claudeagent" && driver !== "claude-code";
  const canResume =
    supportsResume &&
    !input.isWorking &&
    input.goal.status !== "active" &&
    input.goal.status !== "complete";

  return { canClear, canResume };
}

/** Derives valid thread lifecycle controls from the thread's current state and permissions. */
export function getThreadActionControls(
  thread: {
    readonly status: string;
    readonly archivedAt: string | null;
    readonly settledAt: string | null;
  },
  options?: { readonly canOperate?: boolean },
): ThreadActionAvailability {
  if (options?.canOperate === false) {
    return {
      canInterrupt: false,
      canSettle: false,
      canReopen: false,
      canArchive: false,
      canUnarchive: false,
    };
  }
  const working = isThreadWorking(thread.status);
  const archived = thread.archivedAt !== null;
  const settled = thread.settledAt !== null;
  return {
    canInterrupt: working && !archived,
    canSettle: !archived && !settled && !working,
    canReopen: !archived && settled,
    canArchive: !archived,
    canUnarchive: archived,
  };
}
