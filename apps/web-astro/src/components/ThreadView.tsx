import { useState } from "react";
import { useStore } from "zustand";

import { DiffPanel } from "~/components/DiffPanel";
import { PreviewBrowserPanel } from "~/components/PreviewBrowserPanel";
import { TerminalPanel } from "~/components/TerminalPanel";
import { useI18n } from "~/i18n/I18nProvider";
import {
  workspaceStore,
  type DiffSummary,
  type PermissionDecision,
  type TurnItem,
  type WorkspaceStore,
} from "~/state/workspaceStore";

/**
 * Full thread surface at `/threads/$threadId`: the turn timeline with live
 * streaming text/thinking/tool cards, the permission approval banner, the
 * composer with model/effort/mode pickers, and the diff / terminal / preview
 * drawers.
 */

const COMPOSER_MODELS = ["mistral-large", "glm-5.3", "claude-sonnet"] as const;
const EFFORT_LEVELS = ["low", "medium", "high"] as const;
const RUNTIME_MODES = ["ask", "agent"] as const;

export type DrawerKind = "diffs" | "terminal" | "preview" | null;

export function TurnItemCard({ item, streamingText }: { readonly item: TurnItem; readonly streamingText: string | null }) {
  const text = streamingText ?? item.text;
  return (
    <article
      data-kind={item.kind}
      className="border-border bg-card rounded-lg border p-3 text-sm"
    >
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

export function ThreadComposer({
  model,
  effort,
  mode,
  onModelChange,
  onEffortChange,
  onModeChange,
  onSubmit,
}: {
  readonly model: string;
  readonly effort: string;
  readonly mode: string;
  readonly onModelChange: (model: string) => void;
  readonly onEffortChange: (effort: string) => void;
  readonly onModeChange: (mode: string) => void;
  readonly onSubmit: (text: string) => void;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState("");

  return (
    <form
      className="border-border flex flex-col gap-2 border-t p-3"
      onSubmit={(event) => {
        event.preventDefault();
        if (draft.trim() === "") return;
        onSubmit(draft);
        setDraft("");
      }}
    >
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
        onChange={(event) => setDraft(event.target.value)}
      />
      <div className="flex justify-end">
        <button
          type="submit"
          className="bg-primary text-primary-foreground rounded-md px-4 py-1.5 text-sm font-medium"
        >
          {t("thread.send")}
        </button>
      </div>
    </form>
  );
}

export function ThreadView({
  threadId,
  store = workspaceStore,
}: {
  readonly threadId: string;
  readonly store?: WorkspaceStore;
}) {
  const thread = useStore(store, (state) => state.threads.find((candidate) => candidate.id === threadId));
  const items = useStore(store, (state) => state.turnItems.filter((item) => item.threadId === threadId));
  const streamingText = useStore(store, (state) => state.streamingText[threadId] ?? null);
  const streamingThinking = useStore(store, (state) => state.streamingThinking[threadId] ?? null);
  const prompts = useStore(store, (state) => state.permissionPrompts.filter((p) => p.threadId === threadId));
  const diff = useStore(store, (state) =>
    thread ? (state.diffs[thread.projectId] ?? null) : null,
  );
  const openThread = useStore(store, (state) => state.openThread);
  const resolvePermissionPrompt = useStore(store, (state) => state.resolvePermissionPrompt);
  const addPermissionPrompt = useStore(store, (state) => state.addPermissionPrompt);
  const { t } = useI18n();
  const [drawer, setDrawer] = useState<DrawerKind>(null);
  const [model, setModel] = useState<string>(COMPOSER_MODELS[0]);
  const [effort, setEffort] = useState<string>(EFFORT_LEVELS[1]);
  const [mode, setMode] = useState<string>(RUNTIME_MODES[1]);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="border-border flex items-center justify-between gap-3 border-b px-4 py-2">
        <div className="min-w-0">
          <h1 className="truncate text-sm font-semibold">{thread?.title ?? threadId}</h1>
          {thread !== undefined && (
            <p className="text-muted-foreground text-xs">
              {thread.projectId} - {thread.status}
            </p>
          )}
        </div>
        <div className="flex gap-1 text-xs">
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
        </div>
      </header>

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
              item={{ id: "stream-thinking", threadId, kind: "thinking", text: "", toolName: null, streaming: true }}
              streamingText={streamingThinking}
            />
          )}
          {streamingText !== null && (
            <TurnItemCard
              item={{ id: "stream-text", threadId, kind: "agent_message", text: "", toolName: null, streaming: true }}
              streamingText={streamingText}
            />
          )}
        </div>
      </div>

      {drawer === "diffs" && (
        <div className="border-border max-h-72 overflow-y-auto border-t p-3">
          <DiffPanel diffText={diffTextFromSummary(diff)} />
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
        model={model}
        effort={effort}
        mode={mode}
        onModelChange={setModel}
        onEffortChange={setEffort}
        onModeChange={setMode}
        onSubmit={(text) => {
          addPermissionPrompt({
            id: `local-${Date.now()}`,
            threadId,
            toolName: "composer",
            summary: text.slice(0, 80),
          });
          openThread(threadId);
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
