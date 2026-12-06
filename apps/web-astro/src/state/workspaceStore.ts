import { createStore, type StoreApi } from "zustand/vanilla";

import type { ExecutionEnvironmentDescriptor } from "@t3tools/contracts";

import type { RomProviderUsageInput } from "~/components/vial/romContextVialModel";
import { StreamingTextBuffer, type ConnectionState } from "~/rpc/romRpcClient";
import type { ThreadGoal } from "~/state/threadControls";
import { clearThreadDetailsExpanded } from "~/state/threadDetailsExpanded";
import type { PendingBackgroundTaskLike } from "~/state/threadStatus";
import { getOrphanedWorktreePathForThread } from "~/state/worktreeCleanup";

/**
 * Presentation-only workspace store for connection, projects, threads, turns,
 * drafts, terminals, diffs, previews, and permissions. Performs no I/O itself.
 */

export type ThreadQueueKind = "active" | "pinned" | "archived" | "settled" | "snoozed";

export interface WorkspaceProject {
  readonly id: string;
  readonly title: string;
  readonly workspaceRoot: string;
  readonly pinnedAt: string | null;
  readonly archivedAt: string | null;
}

export interface ThreadLinkedItem {
  readonly id: string;
  readonly title: string;
  readonly url: string;
  readonly status?: string;
}

export interface ThreadContextUsageSnapshot {
  readonly usedTokens: number;
  readonly maxTokens?: number | null;
  readonly cachedTokens?: number;
  readonly outputTokens?: number;
  readonly maxOutputTokens?: number | null;
  readonly autoCompactTokens?: number | null;
}

export interface ThreadTurnTimingSnapshot {
  readonly firstOutputMs?: number | null;
  readonly outputMs?: number | null;
}

export interface ThreadSubagentSummary {
  readonly id: string;
  readonly provider: string;
  readonly providerInstanceId?: string;
  readonly displayName?: string;
  readonly status: string;
}

export interface WorkspaceThread {
  readonly id: string;
  readonly projectId: string;
  readonly title: string;
  readonly status: string;
  readonly pinnedAt: string | null;
  readonly archivedAt: string | null;
  readonly settledAt: string | null;
  readonly snoozedUntil: string | null;
  readonly updatedAt: string;
  readonly itemCount: number;
  readonly unread?: boolean;
  readonly runningSubagentCount?: number;
  readonly pendingBackgroundTasks?: ReadonlyArray<PendingBackgroundTaskLike>;
  readonly worktreePath?: string | null;
  readonly providerDriver?: string | null;
  readonly providerInstanceId?: string | null;
  readonly model?: string | null;
  readonly contextWindowOption?: "1m" | "200k" | null;
  readonly contextUsage?: ThreadContextUsageSnapshot | null;
  readonly lastTurnTiming?: ThreadTurnTimingSnapshot | null;
  readonly subagents?: ReadonlyArray<ThreadSubagentSummary> | null;
  readonly goal?: ThreadGoal | null;
  readonly pullRequests?: ReadonlyArray<ThreadLinkedItem>;
  readonly issues?: ReadonlyArray<ThreadLinkedItem>;
}

export type TurnItemKind =
  | "user_message"
  | "agent_message"
  | "thinking"
  | "tool_use"
  | "tool_result";

export interface TurnItem {
  readonly id: string;
  readonly threadId: string;
  readonly kind: TurnItemKind;
  /** Text so far; streaming items grow through `appendStreamDelta`. */
  readonly text: string;
  /** Tool name for `tool_use` items. */
  readonly toolName: string | null;
  readonly streaming: boolean;
}

export interface TerminalSession {
  readonly id: string;
  readonly title: string;
  /** Bounded plain-text tail of the PTY scrollback. */
  readonly tail: string;
  readonly running: boolean;
}

export interface DiffFileSummary {
  readonly path: string;
  readonly additions: number;
  readonly deletions: number;
  readonly binary: boolean;
}

export interface DiffSummary {
  readonly branch: string | null;
  readonly files: ReadonlyArray<DiffFileSummary>;
}

export interface PreviewTab {
  readonly id: string;
  readonly title: string;
  readonly url: string;
}

export type PermissionDecision = "approve" | "reject";

export interface PermissionPrompt {
  readonly id: string;
  readonly threadId: string;
  readonly toolName: string;
  readonly summary: string;
}

export type ConnectionStatus = ConnectionState;

export interface WorkspaceState {
  readonly connectionStatus: ConnectionStatus;
  readonly connectionError: string | null;
  readonly descriptor: ExecutionEnvironmentDescriptor | null;

  readonly projects: ReadonlyArray<WorkspaceProject>;
  readonly threads: ReadonlyArray<WorkspaceThread>;
  readonly activeThreadId: string | null;
  readonly activeProjectId: string | null;

  readonly turnItems: ReadonlyArray<TurnItem>;
  /** Live deltas not yet folded into `turnItems`, keyed by thread. */
  readonly streamingText: Readonly<Record<string, string>>;
  readonly streamingThinking: Readonly<Record<string, string>>;

  readonly terminals: ReadonlyArray<TerminalSession>;
  readonly diffs: Readonly<Record<string, DiffSummary>>;
  readonly previewTabs: ReadonlyArray<PreviewTab>;
  readonly activePreviewTabId: string | null;

  readonly permissionPrompts: ReadonlyArray<PermissionPrompt>;
  readonly composerDrafts: Readonly<Record<string, string>>;
  readonly usageProviders: ReadonlyArray<RomProviderUsageInput>;
}

export interface WorkspaceActions {
  setConnectionStatus: (status: ConnectionStatus, error?: string | null) => void;
  setDescriptor: (descriptor: ExecutionEnvironmentDescriptor | null) => void;
  syncProjects: (projects: ReadonlyArray<WorkspaceProject>) => void;
  syncThreads: (threads: ReadonlyArray<WorkspaceThread>) => void;
  openThread: (threadId: string | null) => void;
  selectProject: (projectId: string) => void;
  upsertTurnItem: (item: TurnItem) => void;
  appendStreamDelta: (threadId: string, kind: "text" | "thinking", delta: string) => void;
  flushStreams: (threadId: string) => void;
  finishStreaming: (threadId: string, itemId: string) => void;
  upsertTerminal: (terminal: TerminalSession) => void;
  appendTerminalOutput: (terminalId: string, delta: string) => void;
  closeTerminal: (terminalId: string) => void;
  setDiffSummary: (projectId: string, diff: DiffSummary) => void;
  openPreviewTab: (tab: PreviewTab) => void;
  closePreviewTab: (tabId: string) => void;
  selectPreviewTab: (tabId: string) => void;
  addPermissionPrompt: (prompt: PermissionPrompt) => void;
  resolvePermissionPrompt: (
    promptId: string,
    decision: PermissionDecision,
  ) => PermissionPrompt | null;
  setComposerDraft: (threadId: string, draft: string) => void;
  appendFileToDraft: (threadId: string, filePath: string) => void;
  clearComposerDraft: (threadId: string) => void;
  updateThreadGoal: (threadId: string, goal: ThreadGoal | null) => void;
  setUsageProviders: (providers: ReadonlyArray<RomProviderUsageInput>) => void;
  deleteThread: (threadId: string) => {
    readonly removed: WorkspaceThread | null;
    readonly orphanedWorktreePath: string | null;
  };
}

export type WorkspaceStore = StoreApi<WorkspaceState & WorkspaceActions>;

export const TERMINAL_TAIL_LIMIT = 16_000;

/**
 * Ranks a thread for the inbox: pinned leads, then active, then snoozed,
 * then settled, with archived last.
 */
export function threadQueueKind(thread: WorkspaceThread, now: Date = new Date()): ThreadQueueKind {
  if (thread.archivedAt !== null) return "archived";
  if (thread.pinnedAt !== null) return "pinned";
  const snoozedUntil = thread.snoozedUntil !== null ? Date.parse(thread.snoozedUntil) : Number.NaN;
  if (!Number.isNaN(snoozedUntil) && snoozedUntil > now.getTime()) return "snoozed";
  return thread.settledAt !== null ? "settled" : "active";
}

const QUEUE_RANK: Record<ThreadQueueKind, number> = {
  pinned: 0,
  active: 1,
  snoozed: 2,
  settled: 3,
  archived: 4,
};

/** Inbox order: queue rank, then most recently updated first. */
export function sortThreadsForInbox(
  threads: ReadonlyArray<WorkspaceThread>,
  now: Date = new Date(),
): Array<WorkspaceThread> {
  return [...threads].sort((left, right) => {
    const rank = QUEUE_RANK[threadQueueKind(left, now)] - QUEUE_RANK[threadQueueKind(right, now)];
    if (rank !== 0) return rank;
    return Date.parse(right.updatedAt) - Date.parse(left.updatedAt);
  });
}

/** Folds a streamed delta into a bounded terminal tail, keeping the end. */
export function appendTerminalTail(
  tail: string,
  delta: string,
  limit = TERMINAL_TAIL_LIMIT,
): string {
  const next = tail + delta;
  return next.length > limit ? next.slice(next.length - limit) : next;
}

/** Appends a file path mention into a composer draft without duplicating an existing mention. */
export function appendFileReferenceToDraft(draft: string, filePath: string): string {
  const trimmed = filePath.trim();
  if (trimmed === "") return draft;
  const mention = /\s/.test(trimmed) ? `@"${trimmed}"` : `@${trimmed}`;
  const escaped = mention.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  if (new RegExp(`(?:^|\\s)${escaped}(?:$|\\s)`).test(draft)) {
    return draft;
  }
  if (draft.length === 0) return `${mention} `;
  return /\s$/.test(draft) ? `${draft}${mention} ` : `${draft} ${mention} `;
}

const EMPTY_STREAMS: Readonly<Record<string, string>> = Object.freeze({});

const streamBuffers = new Map<
  string,
  { text: StreamingTextBuffer; thinking: StreamingTextBuffer }
>();

function streamBuffersFor(threadId: string) {
  let buffers = streamBuffers.get(threadId);
  if (!buffers) {
    buffers = { text: new StreamingTextBuffer(), thinking: new StreamingTextBuffer() };
    streamBuffers.set(threadId, buffers);
  }
  return buffers;
}

export function createWorkspaceStore(initial: Partial<WorkspaceState> = {}): WorkspaceStore {
  return createStore<WorkspaceState & WorkspaceActions>()((set, get) => ({
    connectionStatus: "closed",
    connectionError: null,
    descriptor: null,

    projects: [],
    threads: [],
    activeThreadId: null,
    activeProjectId: null,

    turnItems: [],
    streamingText: EMPTY_STREAMS,
    streamingThinking: EMPTY_STREAMS,

    terminals: [],
    diffs: {},
    previewTabs: [],
    activePreviewTabId: null,

    permissionPrompts: [],
    composerDrafts: {},
    usageProviders: [],

    ...initial,

    setConnectionStatus: (status, error = null) =>
      set({ connectionStatus: status, connectionError: status === "open" ? null : error }),

    setDescriptor: (descriptor) => set({ descriptor }),

    setUsageProviders: (usageProviders) => set({ usageProviders: [...usageProviders] }),

    syncProjects: (projects) =>
      set({
        projects: [...projects].sort(
          (left, right) =>
            Number(right.pinnedAt !== null) - Number(left.pinnedAt !== null) ||
            left.title.localeCompare(right.title),
        ),
      }),

    syncThreads: (threads) => set({ threads: sortThreadsForInbox(threads) }),

    openThread: (threadId) =>
      set((state) => ({
        activeThreadId: threadId,
        activeProjectId:
          threadId === null
            ? state.activeProjectId
            : (state.threads.find((thread) => thread.id === threadId)?.projectId ??
              state.activeProjectId),
      })),

    selectProject: (projectId) => set({ activeProjectId: projectId }),

    upsertTurnItem: (item) =>
      set((state) => {
        const index = state.turnItems.findIndex((existing) => existing.id === item.id);
        const turnItems =
          index === -1
            ? [...state.turnItems, item]
            : state.turnItems.map((existing) => (existing.id === item.id ? item : existing));
        return { turnItems };
      }),

    appendStreamDelta: (threadId, kind, delta) => {
      const buffers = streamBuffersFor(threadId);
      const target = kind === "text" ? buffers.text : buffers.thinking;
      target.append(delta);
      const accumulated = target.peek();
      set((state) =>
        kind === "text"
          ? { streamingText: { ...state.streamingText, [threadId]: accumulated } }
          : { streamingThinking: { ...state.streamingThinking, [threadId]: accumulated } },
      );
    },

    flushStreams: (threadId) => {
      const buffers = streamBuffers.get(threadId);
      if (!buffers) return;
      const text = buffers.text.drain();
      const thinking = buffers.thinking.drain();
      set((state) => {
        const streamingText = { ...state.streamingText };
        const streamingThinking = { ...state.streamingThinking };
        if (text === "") delete streamingText[threadId];
        else streamingText[threadId] = text;
        if (thinking === "") delete streamingThinking[threadId];
        else streamingThinking[threadId] = thinking;
        return { streamingText, streamingThinking };
      });
    },

    finishStreaming: (threadId, itemId) => {
      streamBuffers.delete(threadId);
      set((state) => {
        const streamingText = { ...state.streamingText };
        const streamingThinking = { ...state.streamingThinking };
        delete streamingText[threadId];
        delete streamingThinking[threadId];
        return {
          streamingText,
          streamingThinking,
          turnItems: state.turnItems.map((item) =>
            item.id === itemId ? { ...item, streaming: false } : item,
          ),
        };
      });
    },

    upsertTerminal: (terminal) =>
      set((state) => {
        const exists = state.terminals.some((existing) => existing.id === terminal.id);
        return {
          terminals: exists
            ? state.terminals.map((existing) => (existing.id === terminal.id ? terminal : existing))
            : [...state.terminals, terminal],
        };
      }),

    appendTerminalOutput: (terminalId, delta) =>
      set((state) => ({
        terminals: state.terminals.map((terminal) =>
          terminal.id === terminalId
            ? { ...terminal, tail: appendTerminalTail(terminal.tail, delta) }
            : terminal,
        ),
      })),

    closeTerminal: (terminalId) =>
      set((state) => ({
        terminals: state.terminals.filter((terminal) => terminal.id !== terminalId),
      })),

    setDiffSummary: (projectId, diff) =>
      set((state) => ({ diffs: { ...state.diffs, [projectId]: diff } })),

    openPreviewTab: (tab) =>
      set((state) => ({
        previewTabs: state.previewTabs.some((existing) => existing.id === tab.id)
          ? state.previewTabs.map((existing) => (existing.id === tab.id ? tab : existing))
          : [...state.previewTabs, tab],
        activePreviewTabId: tab.id,
      })),

    closePreviewTab: (tabId) =>
      set((state) => {
        const previewTabs = state.previewTabs.filter((tab) => tab.id !== tabId);
        return {
          previewTabs,
          activePreviewTabId:
            state.activePreviewTabId === tabId
              ? (previewTabs.at(-1)?.id ?? null)
              : state.activePreviewTabId,
        };
      }),

    selectPreviewTab: (tabId) => set({ activePreviewTabId: tabId }),

    addPermissionPrompt: (prompt) =>
      set((state) => ({
        permissionPrompts: state.permissionPrompts.some((existing) => existing.id === prompt.id)
          ? state.permissionPrompts
          : [...state.permissionPrompts, prompt],
      })),

    resolvePermissionPrompt: (promptId) => {
      const prompt = get().permissionPrompts.find((candidate) => candidate.id === promptId);
      if (!prompt) return null;
      set((state) => ({
        permissionPrompts: state.permissionPrompts.filter((candidate) => candidate.id !== promptId),
      }));
      return prompt;
    },

    setComposerDraft: (threadId, draft) =>
      set((state) => {
        const composerDrafts = { ...state.composerDrafts };
        if (draft === "") delete composerDrafts[threadId];
        else composerDrafts[threadId] = draft;
        return { composerDrafts };
      }),

    appendFileToDraft: (threadId, filePath) =>
      set((state) => {
        const current = state.composerDrafts[threadId] ?? "";
        const next = appendFileReferenceToDraft(current, filePath);
        if (next === current) return state;
        return { composerDrafts: { ...state.composerDrafts, [threadId]: next } };
      }),

    clearComposerDraft: (threadId) =>
      set((state) => {
        if (!(threadId in state.composerDrafts)) return state;
        const composerDrafts = { ...state.composerDrafts };
        delete composerDrafts[threadId];
        return { composerDrafts };
      }),

    updateThreadGoal: (threadId, goal) =>
      set((state) => ({
        threads: state.threads.map((thread) =>
          thread.id === threadId ? { ...thread, goal } : thread,
        ),
      })),

    deleteThread: (threadId) => {
      const state = get();
      const removed = state.threads.find((candidate) => candidate.id === threadId) ?? null;
      if (!removed) return { removed: null, orphanedWorktreePath: null };
      const orphanedWorktreePath = getOrphanedWorktreePathForThread(state.threads, threadId);
      clearThreadDetailsExpanded(threadId);
      set((current) => {
        const composerDrafts = { ...current.composerDrafts };
        delete composerDrafts[threadId];
        return {
          threads: current.threads.filter((candidate) => candidate.id !== threadId),
          activeThreadId: current.activeThreadId === threadId ? null : current.activeThreadId,
          turnItems: current.turnItems.filter((item) => item.threadId !== threadId),
          permissionPrompts: current.permissionPrompts.filter((p) => p.threadId !== threadId),
          composerDrafts,
        };
      });
      return { removed, orphanedWorktreePath };
    },
  }));
}

/** The app's singleton workspace store. */
export const workspaceStore = createWorkspaceStore();
