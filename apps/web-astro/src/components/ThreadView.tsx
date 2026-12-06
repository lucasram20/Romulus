import { useState, useSyncExternalStore } from "react";

import { DiffPanel } from "~/components/DiffPanel";
import { RomPetStage, type RomPetStageMemberInput } from "~/components/pets/RomPetStage";
import type { RomPetStatus } from "~/components/pets/romPetCatalog";
import { PreviewBrowserPanel } from "~/components/PreviewBrowserPanel";
import { TerminalPanel } from "~/components/TerminalPanel";
import { ContextVialPill } from "~/components/vial/ContextVialPill";
import { ContextVialPopover } from "~/components/vial/ContextVialPopover";
import {
  describeProviderQuotaTabs,
  resolveContextWindow,
  type RomContextWindowOption,
  type RomProviderUsageInput,
  type RomQuotaWindowInput,
} from "~/components/vial/romContextVialModel";
import { RunningSubagentsBadge } from "~/components/WorkspaceView";
import { useI18n } from "~/i18n/I18nProvider";
import { romLocalSettingsStore, useRomLocalSettings } from "~/state/romLocalSettings";
import { themeController } from "~/theme/themeStore";
import {
  isSendAndNextShortcut,
  planAdvanceToNextThread,
  sendAndNextShortcutHint,
} from "~/state/advanceToNextThread";
import {
  getThreadActionControls,
  getThreadGoalControls,
  type ThreadGoal,
} from "~/state/threadControls";
import {
  setThreadDetailsExpanded,
  useThreadDetailsExpanded,
  type ThreadDetailsExpandableSection,
} from "~/state/threadDetailsExpanded";
import { getRunningSubagentCount, isThreadWorking } from "~/state/threadStatus";
import {
  formatWorktreePathForDisplay,
  getOrphanedWorktreePathForThread,
  resolveSafeWorktreeDeletion,
} from "~/state/worktreeCleanup";
import {
  workspaceStore,
  type DiffSummary,
  type PermissionDecision,
  type ThreadLinkedItem,
  type TurnItem,
  type WorkspaceStore,
} from "~/state/workspaceStore";

/**
 * Full thread surface at `/threads/$threadId`: turn timeline, goal & status
 * controls, persistent PR/issue details, composer, and diff/terminal/preview drawers.
 */

const COMPOSER_MODELS = [
  "gemini-4-neon",
  "gemini-4-carbon",
  "gemini-4-hydrogen",
  "orchestrator-neon",
  "orchestrator-carbon",
  "orchestrator-argon",
  "claude-opus-5-5",
  "claude-sonnet-5-5",
  "gpt-6-astra",
  "composer-2.5",
  "mistral-vibe",
] as const;
const EFFORT_LEVELS = ["low", "medium", "high", "xhigh"] as const;
const RUNTIME_MODES = ["ask", "agent"] as const;

function mapThreadStatusToPetStatus(status: string): RomPetStatus {
  const lower = status.toLowerCase();
  if (lower === "working" || lower === "running" || lower === "streaming") return "working";
  if (lower === "waiting" || lower === "approval" || lower === "input") return "waiting";
  if (lower === "queued" || lower === "pending") return "queued";
  if (lower === "completed" || lower === "done") return "done";
  if (lower === "error" || lower === "failed") return "error";
  if (lower === "sleeping") return "sleeping";
  return "idle";
}

export type DrawerKind = "diffs" | "terminal" | "preview" | null;

export function TurnItemCard({
  item,
  streamingText,
}: {
  readonly item: TurnItem;
  readonly streamingText: string | null;
}) {
  const text = streamingText ?? item.text;
  return (
    <article data-kind={item.kind} className="border-border bg-card rounded-lg border p-3 text-sm">
      <header className="text-muted-foreground mb-1 text-xs font-medium tracking-wide uppercase">
        {item.kind.replace("_", " ")}
      </header>
      {item.kind === "tool_use" && item.toolName !== null && (
        <p className="text-xs font-medium">{item.toolName}</p>
      )}
      <div className="whitespace-pre-wrap">{text}</div>
    </article>
  );
}

export function PermissionBanner({
  toolName,
  summary,
  onDecision,
}: {
  readonly toolName: string;
  readonly summary: string;
  readonly onDecision: (decision: PermissionDecision) => void;
}) {
  const { t } = useI18n();
  return (
    <div
      role="alert"
      className="border-amber-500/40 bg-amber-500/10 flex items-center justify-between gap-3 rounded-lg border px-3 py-2 text-sm"
    >
      <div className="min-w-0">
        <p className="font-medium">{t("thread.permissions.title")}</p>
        <p className="text-muted-foreground truncate text-xs">
          {toolName}: {summary}
        </p>
      </div>
      <div className="flex shrink-0 gap-2">
        <button
          type="button"
          className="bg-primary text-primary-foreground rounded-md px-3 py-1 text-xs font-medium"
          onClick={() => onDecision("approve")}
        >
          {t("thread.permissions.approve")}
        </button>
        <button
          type="button"
          className="border-border rounded-md border px-3 py-1 text-xs"
          onClick={() => onDecision("reject")}
        >
          {t("thread.permissions.reject")}
        </button>
      </div>
    </div>
  );
}

export function ThreadGoalBanner({
  goal,
  providerDriver,
  isWorking,
  canOperate = true,
  onResume,
  onClear,
}: {
  readonly goal: ThreadGoal;
  readonly providerDriver?: string | null | undefined;
  readonly isWorking: boolean;
  readonly canOperate?: boolean | undefined;
  readonly onResume: () => void;
  readonly onClear: () => void;
}) {
  const { t } = useI18n();
  const controls = getThreadGoalControls({
    goal,
    providerDriver,
    isWorking,
    canOperate,
  });

  return (
    <section
      data-testid="thread-goal-banner"
      className="border-border bg-muted/30 flex items-center justify-between gap-3 border-b px-4 py-2 text-xs"
    >
      <div className="min-w-0">
        <div className="flex items-center gap-2">
          <span className="font-semibold">{t("thread.goal.title")}</span>
          <span className="border-border rounded border px-1.5 py-0.5 text-[11px] uppercase">
            {goal.status}
          </span>
          {goal.usageSummary !== undefined && goal.usageSummary !== null && (
            <span className="text-muted-foreground">{goal.usageSummary}</span>
          )}
        </div>
        <p className="text-muted-foreground truncate">{goal.objective}</p>
      </div>
      {(controls.canResume || controls.canClear) && (
        <div className="flex shrink-0 items-center gap-2">
          {controls.canResume && (
            <button
              type="button"
              data-testid="thread-goal-resume"
              onClick={onResume}
              className="bg-primary text-primary-foreground rounded px-2.5 py-1 text-xs font-medium"
            >
              {t("thread.goal.resume")}
            </button>
          )}
          {controls.canClear && (
            <button
              type="button"
              data-testid="thread-goal-clear"
              onClick={onClear}
              className="border-border hover:bg-accent rounded border px-2.5 py-1 text-xs"
            >
              {t("thread.goal.clear")}
            </button>
          )}
        </div>
      )}
    </section>
  );
}

export function ThreadDetailsLinkSection({
  threadId,
  section,
  heading,
  items,
}: {
  readonly threadId: string;
  readonly section: ThreadDetailsExpandableSection;
  readonly heading: string;
  readonly items: ReadonlyArray<ThreadLinkedItem>;
}) {
  const { t } = useI18n();
  const expanded = useThreadDetailsExpanded(threadId, section);

  if (items.length === 0) return null;

  const visibleItems = expanded ? items : items.slice(0, 1);
  const remaining = items.length - visibleItems.length;

  return (
    <div data-testid={`thread-details-${section}`} className="flex flex-col gap-1">
      <div className="flex items-center justify-between gap-2">
        <span className="text-muted-foreground text-[11px] font-semibold tracking-wide uppercase">
          {heading} ({items.length})
        </span>
        {items.length > 1 && (
          <button
            type="button"
            data-testid={`thread-details-toggle-${section}`}
            onClick={() => setThreadDetailsExpanded(threadId, section, !expanded)}
            className="text-primary text-[11px] hover:underline"
          >
            {expanded
              ? t("thread.details.showLess")
              : t("thread.details.showMore", { count: remaining })}
          </button>
        )}
      </div>
      <ul className="flex flex-col gap-1">
        {visibleItems.map((item) => (
          <li key={item.id} className="flex items-center justify-between gap-2 text-xs">
            <a
              href={item.url}
              target="_blank"
              rel="noreferrer"
              className="text-primary truncate hover:underline"
            >
              {item.title}
            </a>
            {item.status !== undefined && (
              <span className="text-muted-foreground shrink-0 text-[11px]">{item.status}</span>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

export function ThreadComposer({
  model,
  effort,
  mode,
  draft: controlledDraft,
  platform,
  providerDriver = "antigravity",
  providerInstanceId = null,
  threadStatus = "idle",
  contextWindowOption = null,
  contextUsage = null,
  lastTurnTiming = null,
  subagentMembers = [],
  usageProviders = [],
  onDraftChange,
  onModelChange,
  onEffortChange,
  onModeChange,
  onSubmit,
  onSubmitAndNext,
}: {
  readonly model: string;
  readonly effort: string;
  readonly mode: string;
  readonly draft?: string;
  readonly platform?: string;
  readonly providerDriver?: string;
  readonly providerInstanceId?: string | null;
  readonly threadStatus?: string;
  readonly contextWindowOption?: RomContextWindowOption | null;
  readonly contextUsage?: {
    readonly usedTokens: number;
    readonly maxTokens?: number | null;
    readonly cachedTokens?: number;
    readonly outputTokens?: number;
    readonly maxOutputTokens?: number | null;
  } | null;
  readonly lastTurnTiming?: {
    readonly firstOutputMs?: number | null;
    readonly outputMs?: number | null;
  } | null;
  readonly subagentMembers?: ReadonlyArray<RomPetStageMemberInput>;
  readonly usageProviders?: ReadonlyArray<RomProviderUsageInput>;
  readonly onDraftChange?: (draft: string) => void;
  readonly onModelChange: (model: string) => void;
  readonly onEffortChange: (effort: string) => void;
  readonly onModeChange: (mode: string) => void;
  readonly onSubmit: (text: string) => void;
  readonly onSubmitAndNext?: (text: string) => void;
}) {
  const { t } = useI18n();
  const [internalDraft, setInternalDraft] = useState("");
  const [vialOpen, setVialOpen] = useState(false);
  const localSettings = useRomLocalSettings(romLocalSettingsStore());
  const theme = useSyncExternalStore(
    themeController().subscribe,
    () => themeController().getState(),
    () => themeController().getState(),
  );
  const draft = controlledDraft ?? internalDraft;
  const updateDraft = (next: string) => {
    if (onDraftChange) onDraftChange(next);
    else setInternalDraft(next);
  };
  const shortcutLabel = sendAndNextShortcutHint(platform);

  const usedTokens = contextUsage?.usedTokens ?? 0;
  const cachedTokens = contextUsage?.cachedTokens ?? 0;
  const outputTokens = contextUsage?.outputTokens ?? 0;
  const freshInputTokens = Math.max(0, usedTokens - cachedTokens - outputTokens);
  const contextResolution = resolveContextWindow({
    provider: providerDriver,
    model,
    instanceId: providerInstanceId ?? providerDriver,
    contextWindowOption,
    reportedMaxTokens: contextUsage?.maxTokens ?? null,
    replyReserveTokens: contextUsage?.maxOutputTokens ?? null,
    usedTokens,
    overrides: localSettings.providerContextOverrides,
  });

  const activeProviderUsage =
    usageProviders.find(
      (entry) =>
        entry.instanceId === (providerInstanceId ?? providerDriver) ||
        entry.provider === providerDriver,
    ) ?? null;
  const activeWindows: ReadonlyArray<RomQuotaWindowInput> = activeProviderUsage?.windows ?? [];
  const sessionQuotaWindow =
    activeWindows.find((window) => window.kind === "session") ?? activeWindows[0] ?? null;
  const totalInput = cachedTokens + freshInputTokens;
  const cacheHitShare = totalInput > 0 ? cachedTokens / totalInput : null;
  const tokensPerSecond =
    outputTokens > 0 &&
    lastTurnTiming?.outputMs !== null &&
    lastTurnTiming?.outputMs !== undefined &&
    lastTurnTiming.outputMs > 0
      ? outputTokens / (lastTurnTiming.outputMs / 1000)
      : null;

  const petMembers: Array<RomPetStageMemberInput> = [
    {
      instanceId: providerInstanceId ?? providerDriver,
      provider: providerDriver,
      status: mapThreadStatusToPetStatus(threadStatus),
    },
    ...subagentMembers,
  ];
  const providerTabs = describeProviderQuotaTabs(
    usageProviders.map((entry) => ({
      instanceId: entry.instanceId,
      provider: entry.provider,
      displayName: entry.displayName,
      activeModel: entry.activeModel,
      ...(entry.health !== undefined ? { health: entry.health } : {}),
      ...(entry.windows !== undefined ? { windows: entry.windows } : {}),
      ...(entry.subagentCount !== undefined ? { subagentCount: entry.subagentCount } : {}),
    })),
  );

  return (
    <form
      className="border-border relative flex flex-col gap-2 border-t p-3"
      onSubmit={(event) => {
        event.preventDefault();
        if (draft.trim() === "") return;
        onSubmit(draft);
        updateDraft("");
      }}
    >
      <RomPetStage members={petMembers} petMode={localSettings.petMode} scheme={theme.resolved} />
      <div className="flex flex-wrap gap-2 text-xs">
        <label className="text-muted-foreground flex items-center gap-1">
          {t("thread.model")}
          <select
            value={model}
            onChange={(event) => onModelChange(event.target.value)}
            className="border-border bg-background rounded border px-1.5 py-0.5"
          >
            {COMPOSER_MODELS.map((candidate) => (
              <option key={candidate} value={candidate}>
                {candidate}
              </option>
            ))}
          </select>
        </label>
        <label className="text-muted-foreground flex items-center gap-1">
          {t("thread.effort")}
          <select
            value={effort}
            onChange={(event) => onEffortChange(event.target.value)}
            className="border-border bg-background rounded border px-1.5 py-0.5"
          >
            {EFFORT_LEVELS.map((candidate) => (
              <option key={candidate} value={candidate}>
                {candidate}
              </option>
            ))}
          </select>
        </label>
        <label className="text-muted-foreground flex items-center gap-1">
          {t("thread.mode")}
          <select
            value={mode}
            onChange={(event) => onModeChange(event.target.value)}
            className="border-border bg-background rounded border px-1.5 py-0.5"
          >
            {RUNTIME_MODES.map((candidate) => (
              <option key={candidate} value={candidate}>
                {candidate}
              </option>
            ))}
          </select>
        </label>
      </div>
      <textarea
        value={draft}
        placeholder={t("thread.composerPlaceholder")}
        className="border-border bg-background min-h-20 rounded-md border p-2 text-sm outline-none"
        onChange={(event) => updateDraft(event.target.value)}
        onKeyDown={(event) => {
          if (onSubmitAndNext && isSendAndNextShortcut(event, platform)) {
            if (draft.trim() === "") return;
            event.preventDefault();
            const submitted = draft;
            updateDraft("");
            onSubmitAndNext(submitted);
          }
        }}
      />
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-muted-foreground text-xs">
          {t("thread.sendAndNextHint", { shortcut: shortcutLabel })}
        </span>
        <div className="relative flex items-center gap-2">
          <ContextVialPopover
            open={vialOpen}
            onClose={() => setVialOpen(false)}
            input={{
              activeModel: model,
              context: contextResolution,
              cachedTokens,
              freshInputTokens,
              outputTokens,
              tokensPerSecond,
              timeToFirstTokenMs: lastTurnTiming?.firstOutputMs ?? null,
              windows: activeWindows,
            }}
            providerTabs={providerTabs}
            scheme={theme.resolved}
          />
          <ContextVialPill
            windowTokens={contextResolution.windowTokens}
            usedTokens={usedTokens}
            quotaWindow={sessionQuotaWindow}
            cacheHitShare={cacheHitShare}
            expanded={vialOpen}
            onToggle={() => setVialOpen((open) => !open)}
          />
          <button
            type="submit"
            className="bg-primary text-primary-foreground rounded-md px-4 py-1.5 text-sm font-medium"
          >
            {t("thread.send")}
          </button>
        </div>
      </div>
    </form>
  );
}

export function ThreadView({
  threadId,
  store = workspaceStore,
  canOperate = true,
  onNavigateThread,
  onRemoveWorktree,
  loadWorktreeOccupants,
}: {
  readonly threadId: string;
  readonly store?: WorkspaceStore;
  readonly canOperate?: boolean;
  readonly onNavigateThread?: (nextThreadId: string | null) => void;
  readonly onRemoveWorktree?: (worktreePath: string) => void | Promise<void>;
  readonly loadWorktreeOccupants?: (worktreePath: string) => Promise<ReadonlyArray<string> | null>;
}) {
  const state = useSyncExternalStore(
    (listener) => store.subscribe(listener),
    () => store.getState(),
    () => store.getState(),
  );
  const threads = state.threads;
  const thread = threads.find((candidate) => candidate.id === threadId);
  const items = state.turnItems.filter((item) => item.threadId === threadId);
  const streamingText = state.streamingText[threadId] ?? null;
  const streamingThinking = state.streamingThinking[threadId] ?? null;
  const prompts = state.permissionPrompts.filter((p) => p.threadId === threadId);
  const draft = state.composerDrafts[threadId] ?? "";
  const diff = thread ? (state.diffs[thread.projectId] ?? null) : null;
  const {
    openThread,
    resolvePermissionPrompt,
    addPermissionPrompt,
    setComposerDraft,
    appendFileToDraft,
    clearComposerDraft,
    updateThreadGoal,
    deleteThread,
  } = state;
  const { t } = useI18n();
  const [drawer, setDrawer] = useState<DrawerKind>(null);
  const [model, setModel] = useState<string>(COMPOSER_MODELS[0]);
  const [effort, setEffort] = useState<string>(EFFORT_LEVELS[1]);
  const [mode, setMode] = useState<string>(RUNTIME_MODES[1]);
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);
  const [deleteWorktreeChecked, setDeleteWorktreeChecked] = useState(false);

  const working = thread !== undefined && isThreadWorking(thread.status);
  const runningSubagents = thread !== undefined ? getRunningSubagentCount(thread) : 0;
  const orphanedWorktreePath =
    thread !== undefined ? getOrphanedWorktreePathForThread(threads, threadId) : null;
  const hasSharedWorktree =
    thread !== undefined &&
    (thread.worktreePath?.trim() ?? "") !== "" &&
    orphanedWorktreePath === null;
  const actionControls =
    thread !== undefined ? getThreadActionControls(thread, { canOperate }) : null;
  const pullRequests = thread?.pullRequests ?? [];
  const issues = thread?.issues ?? [];

  const submitMessage = (text: string) => {
    addPermissionPrompt({
      id: `local-${Date.now()}`,
      threadId,
      toolName: "composer",
      summary: text.slice(0, 80),
    });
  };

  const handleConfirmDelete = async () => {
    const requestedWorktree = deleteWorktreeChecked ? orphanedWorktreePath : null;
    deleteThread(threadId);
    setConfirmDeleteOpen(false);
    setDeleteWorktreeChecked(false);
    if (requestedWorktree !== null && onRemoveWorktree) {
      const stillOrphaned = await resolveSafeWorktreeDeletion({
        threadId,
        worktreePath: requestedWorktree,
        getLiveThreads: () => store.getState().threads,
        loadServerOccupants: loadWorktreeOccupants,
      });
      if (stillOrphaned !== null) {
        await onRemoveWorktree(stillOrphaned);
      }
    }
    onNavigateThread?.(null);
  };

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="border-border flex items-center justify-between gap-3 border-b px-4 py-2">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <h1 className="truncate text-sm font-semibold">{thread?.title ?? threadId}</h1>
            {working && (
              <span
                data-testid="thread-header-working-badge"
                className="inline-flex shrink-0 items-center rounded-full bg-amber-500/15 px-1.5 py-0.5 text-[11px] font-medium text-amber-800 dark:text-amber-300"
              >
                {t("thread.working")}
              </span>
            )}
            <RunningSubagentsBadge count={runningSubagents} />
          </div>
          {thread !== undefined && (
            <p className="text-muted-foreground text-xs">
              {thread.projectId} - {thread.status}
            </p>
          )}
        </div>
        <div className="flex items-center gap-1 text-xs">
          {(["diffs", "terminal", "preview"] as const).map((candidate) => (
            <button
              key={candidate}
              type="button"
              className={`rounded px-2 py-1 ${drawer === candidate ? "bg-accent text-accent-foreground" : "text-muted-foreground"}`}
              onClick={() => setDrawer(drawer === candidate ? null : candidate)}
            >
              {t(`thread.${candidate}`)}
            </button>
          ))}
          {thread !== undefined && actionControls !== null && canOperate && (
            <button
              type="button"
              data-testid="thread-delete-trigger"
              onClick={() => {
                setConfirmDeleteOpen((wasOpen) => !wasOpen);
                setDeleteWorktreeChecked(false);
              }}
              className="text-muted-foreground hover:text-foreground rounded px-2 py-1"
            >
              {t("thread.delete")}
            </button>
          )}
        </div>
      </header>

      {confirmDeleteOpen && thread !== undefined && (
        <div
          role="dialog"
          aria-label={t("thread.delete")}
          data-testid="thread-delete-confirm"
          className="border-rose-500/40 bg-rose-500/10 flex flex-wrap items-center justify-between gap-3 border-b px-4 py-2 text-xs"
        >
          <div className="flex flex-col gap-1">
            <p className="font-medium">{t("thread.deleteConfirm")}</p>
            {orphanedWorktreePath !== null && (
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={deleteWorktreeChecked}
                  onChange={(event) => setDeleteWorktreeChecked(event.target.checked)}
                />
                <span>
                  {t("thread.deleteWorktreeOption", {
                    name: formatWorktreePathForDisplay(orphanedWorktreePath),
                  })}
                </span>
              </label>
            )}
            {hasSharedWorktree && (
              <p className="text-muted-foreground" data-testid="shared-worktree-notice">
                {t("thread.deleteSharedWorktreeNote")}
              </p>
            )}
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => setConfirmDeleteOpen(false)}
              className="border-border rounded border px-2.5 py-1"
            >
              {t("common.cancel")}
            </button>
            <button
              type="button"
              data-testid="thread-delete-confirm-button"
              onClick={() => {
                void handleConfirmDelete();
              }}
              className="rounded bg-rose-600 px-2.5 py-1 font-medium text-white"
            >
              {t("thread.deleteAction")}
            </button>
          </div>
        </div>
      )}

      {thread?.goal !== undefined && thread.goal !== null && (
        <ThreadGoalBanner
          goal={thread.goal}
          providerDriver={thread.providerDriver}
          isWorking={working}
          canOperate={canOperate}
          onResume={() => {
            if (!thread.goal) return;
            updateThreadGoal(threadId, { ...thread.goal, status: "active" });
          }}
          onClear={() => updateThreadGoal(threadId, null)}
        />
      )}

      {(pullRequests.length > 0 || issues.length > 0) && (
        <section
          data-testid="thread-details-links"
          className="border-border bg-muted/20 flex flex-col gap-2 border-b px-4 py-2"
        >
          <ThreadDetailsLinkSection
            threadId={threadId}
            section="pullRequests"
            heading={t("thread.details.pullRequests")}
            items={pullRequests}
          />
          <ThreadDetailsLinkSection
            threadId={threadId}
            section="issues"
            heading={t("thread.details.issues")}
            items={issues}
          />
        </section>
      )}

      {prompts.length > 0 && (
        <div className="flex flex-col gap-2 p-3">
          {prompts.map((prompt) => (
            <PermissionBanner
              key={prompt.id}
              toolName={prompt.toolName}
              summary={prompt.summary}
              onDecision={(decision) => {
                resolvePermissionPrompt(prompt.id, decision);
              }}
            />
          ))}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto p-4">
        <div className="flex flex-col gap-3">
          {items.map((item) => (
            <TurnItemCard key={item.id} item={item} streamingText={null} />
          ))}
          {streamingThinking !== null && (
            <TurnItemCard
              item={{
                id: "stream-thinking",
                threadId,
                kind: "thinking",
                text: "",
                toolName: null,
                streaming: true,
              }}
              streamingText={streamingThinking}
            />
          )}
          {streamingText !== null && (
            <TurnItemCard
              item={{
                id: "stream-text",
                threadId,
                kind: "agent_message",
                text: "",
                toolName: null,
                streaming: true,
              }}
              streamingText={streamingText}
            />
          )}
        </div>
      </div>

      {drawer === "diffs" && (
        <div className="border-border max-h-72 overflow-y-auto border-t p-3">
          <DiffPanel
            diffText={diffTextFromSummary(diff)}
            onAddFileToDraft={(filePath) => appendFileToDraft(threadId, filePath)}
          />
        </div>
      )}
      {drawer === "terminal" && (
        <div className="border-border h-64 border-t">
          <TerminalPanel />
        </div>
      )}
      {drawer === "preview" && (
        <div className="border-border h-64 border-t">
          <PreviewBrowserPanel />
        </div>
      )}

      <ThreadComposer
        model={thread?.model ?? model}
        effort={effort}
        mode={mode}
        draft={draft}
        providerDriver={thread?.providerDriver ?? "antigravity"}
        providerInstanceId={thread?.providerInstanceId ?? null}
        threadStatus={thread?.status ?? "idle"}
        contextWindowOption={thread?.contextWindowOption ?? null}
        contextUsage={thread?.contextUsage ?? null}
        lastTurnTiming={thread?.lastTurnTiming ?? null}
        subagentMembers={(thread?.subagents ?? []).map((sub) => ({
          instanceId: sub.providerInstanceId ?? sub.id,
          provider: sub.provider,
          ...(sub.displayName !== undefined ? { displayName: sub.displayName } : {}),
          status: mapThreadStatusToPetStatus(sub.status),
        }))}
        usageProviders={state.usageProviders}
        onDraftChange={(next) => setComposerDraft(threadId, next)}
        onModelChange={setModel}
        onEffortChange={setEffort}
        onModeChange={setMode}
        onSubmit={(text) => {
          submitMessage(text);
          clearComposerDraft(threadId);
          openThread(threadId);
        }}
        onSubmitAndNext={(text) => {
          const advance = planAdvanceToNextThread(store, threadId);
          submitMessage(text);
          clearComposerDraft(threadId);
          const nextThreadId = advance();
          onNavigateThread?.(nextThreadId);
        }}
      />
    </div>
  );
}

function diffTextFromSummary(summary: DiffSummary | null): string {
  if (summary === null) return "";
  return summary.files
    .map((file) =>
      [
        `diff --git a/${file.path} b/${file.path}`,
        ...Array.from({ length: file.additions }, () => "+line"),
        ...Array.from({ length: file.deletions }, () => "-line"),
      ].join("\n"),
    )
    .join("\n");
}
