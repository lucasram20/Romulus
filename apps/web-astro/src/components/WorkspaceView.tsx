import { Link } from "@tanstack/react-router";
import { useStore } from "zustand";

import { useI18n } from "~/i18n/I18nProvider";
import {
  threadQueueKind,
  workspaceStore,
  type ThreadQueueKind,
  type WorkspaceStore,
  type WorkspaceThread,
} from "~/state/workspaceStore";

/**
 * Workspace shell at `/`: the thread inbox grouped by queue, a connection
 * badge, and the welcome state when nothing is connected yet.
 */

const QUEUE_ORDER: ReadonlyArray<ThreadQueueKind> = ["pinned", "active", "snoozed", "settled", "archived"];

export function ThreadInbox({
  threads,
  activeThreadId,
  onOpenThread,
}: {
  readonly threads: ReadonlyArray<WorkspaceThread>;
  readonly activeThreadId: string | null;
  readonly onOpenThread: (threadId: string) => void;
}) {
  const { t } = useI18n();
  const groups = QUEUE_ORDER.map((kind) => ({
    kind,
    threads: threads.filter((thread) => threadQueueKind(thread) === kind),
  })).filter((group) => group.threads.length > 0);

  if (groups.length === 0) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-2 p-10 text-center">
        <h2 className="text-lg font-semibold">{t("workspace.emptyTitle")}</h2>
        <p className="text-muted-foreground text-sm">{t("workspace.emptyDetail")}</p>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-4">
      {groups.map((group) => (
        <section key={group.kind} className="flex flex-col gap-1">
          <h2 className="text-muted-foreground text-xs font-semibold tracking-wide uppercase">
            {t(`workspace.queue.${group.kind}`)}
          </h2>
          <ul className="flex flex-col">
            {group.threads.map((thread) => (
              <li key={thread.id}>
                <button
                  type="button"
                  onClick={() => onOpenThread(thread.id)}
                  className={`hover:bg-accent flex w-full flex-col rounded-md px-3 py-2 text-left ${
                    thread.id === activeThreadId ? "bg-accent text-accent-foreground" : ""
                  }`}
                >
                  <span className="truncate text-sm font-medium">{thread.title}</span>
                  <span className="text-muted-foreground text-xs">
                    {thread.projectId} - {thread.itemCount} items
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}

export function ConnectionBadge({ status, error }: { readonly status: string; readonly error: string | null }) {
  const { t } = useI18n();
  const key =
    status === "open"
      ? "connection.connected"
      : status === "connecting"
        ? "connection.connecting"
        : status === "reconnecting"
          ? "connection.reconnecting"
          : "connection.disconnected";
  return (
    <span
      className={`inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-xs ${
        status === "open"
          ? "bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
          : "text-muted-foreground bg-muted"
      }`}
      title={error ?? undefined}
    >
      <span className={`h-1.5 w-1.5 rounded-full ${status === "open" ? "bg-emerald-500" : "bg-current"}`} />
      {t(key)}
    </span>
  );
}

export function WorkspaceView({ store = workspaceStore }: { readonly store?: WorkspaceStore }) {
  const threads = useStore(store, (state) => state.threads);
  const activeThreadId = useStore(store, (state) => state.activeThreadId);
  const openThread = useStore(store, (state) => state.openThread);
  const connectionStatus = useStore(store, (state) => state.connectionStatus);
  const connectionError = useStore(store, (state) => state.connectionError);
  const { t } = useI18n();

  return (
    <div className="flex h-full min-h-0">
      <aside className="border-border flex w-72 min-w-0 flex-col border-r">
        <header className="flex items-center justify-between px-4 py-3">
          <h1 className="text-sm font-semibold">{t("workspace.inbox")}</h1>
          <ConnectionBadge status={connectionStatus} error={connectionError} />
        </header>
        <ThreadInbox
          threads={threads}
          activeThreadId={activeThreadId}
          onOpenThread={(threadId) => openThread(threadId)}
        />
        <footer className="border-border flex gap-3 border-t px-4 py-2 text-xs">
          <Link className="text-primary hover:underline" to="/settings">
            {t("nav.settings")}
          </Link>
          <a className="text-primary hover:underline" href="/privacy">
            {t("nav.privacy")}
          </a>
        </footer>
      </aside>
      <main className="flex min-w-0 flex-1 flex-col items-center justify-center gap-3 p-8 text-center">
        <img src="/romulus-mark.png" alt="" width={56} height={56} className="h-14 w-14" />
        <p className="text-2xl font-semibold tracking-tight">Rom</p>
        <p className="text-muted-foreground max-w-md text-sm">{t("app.tagline")}</p>
        <Link className="border-border hover:bg-accent mt-3 rounded-md border px-3 py-1.5 text-sm" to="/welcome">
          {t("nav.welcome")}
        </Link>
      </main>
    </div>
  );
}
