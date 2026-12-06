import { Link } from "@tanstack/react-router";
import { useState, useSyncExternalStore } from "react";

import { useI18n } from "~/i18n/I18nProvider";
import {
  hiddenNavEntriesStore,
  useHiddenNavEntries,
  visibleNavEntries,
  type HiddenNavEntriesStore,
  type OptionalNavEntry,
} from "~/state/hiddenNavEntries";
import {
  recentThreadSearchesStore,
  type RecentThreadSearchesStore,
} from "~/state/recentThreadSearches";
import { getRunningSubagentCount, isThreadWorking } from "~/state/threadStatus";
import {
  threadQueueKind,
  workspaceStore,
  type ThreadQueueKind,
  type WorkspaceStore,
  type WorkspaceThread,
} from "~/state/workspaceStore";

/** Workspace shell at `/`: searchable thread inbox, subagent badges, and configurable sidebar nav. */

const QUEUE_ORDER: ReadonlyArray<ThreadQueueKind> = [
  "pinned",
  "active",
  "snoozed",
  "settled",
  "archived",
];

const NAV_ENTRY_META: Readonly<
  Record<OptionalNavEntry, { readonly labelKey: string; readonly hash: string }>
> = {
  pullRequests: { labelKey: "nav.pullRequests", hash: "#pull-requests" },
  issues: { labelKey: "nav.issues", hash: "#issues" },
  usage: { labelKey: "nav.usage", hash: "#usage" },
};

export function filterWorkspaceThreads(
  threads: ReadonlyArray<WorkspaceThread>,
  query: string,
): Array<WorkspaceThread> {
  const needle = query.trim().toLowerCase();
  if (needle === "") return [...threads];
  return threads.filter(
    (thread) =>
      thread.title.toLowerCase().includes(needle) ||
      thread.projectId.toLowerCase().includes(needle) ||
      thread.id.toLowerCase().includes(needle),
  );
}

export function RunningSubagentsBadge({ count }: { readonly count: number }) {
  const { t } = useI18n();
  if (count <= 0) return null;
  const label = count === 1 ? t("thread.subagents.one") : t("thread.subagents.other", { count });
  return (
    <span
      data-testid="running-subagents-badge"
      className="inline-flex shrink-0 items-center rounded-full bg-sky-500/10 px-2 py-0.5 text-[11px] font-medium text-sky-700 dark:text-sky-300"
    >
      {label}
    </span>
  );
}

export function ThreadInbox({
  threads,
  activeThreadId,
  onOpenThread,
  emptyLabel,
}: {
  readonly threads: ReadonlyArray<WorkspaceThread>;
  readonly activeThreadId: string | null;
  readonly onOpenThread: (threadId: string) => void;
  readonly emptyLabel?: string | undefined;
}) {
  const { t } = useI18n();
  const groups = QUEUE_ORDER.map((kind) => ({
    kind,
    threads: threads.filter((thread) => threadQueueKind(thread) === kind),
  })).filter((group) => group.threads.length > 0);

  if (groups.length === 0) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-2 p-10 text-center">
        <h2 className="text-lg font-semibold">{emptyLabel ?? t("workspace.emptyTitle")}</h2>
        {emptyLabel === undefined && (
          <p className="text-muted-foreground text-sm">{t("workspace.emptyDetail")}</p>
        )}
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
            {group.threads.map((thread) => {
              const working = isThreadWorking(thread.status);
              const runningSubagents = getRunningSubagentCount(thread);
              return (
                <li key={thread.id}>
                  <button
                    type="button"
                    onClick={() => onOpenThread(thread.id)}
                    className={`hover:bg-accent flex w-full flex-col gap-1 rounded-md px-3 py-2 text-left ${
                      thread.id === activeThreadId ? "bg-accent text-accent-foreground" : ""
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate text-sm font-medium">{thread.title}</span>
                      {(working || runningSubagents > 0) && (
                        <span className="flex shrink-0 items-center gap-1">
                          {working && (
                            <span
                              data-testid="thread-working-badge"
                              className="inline-flex items-center rounded-full bg-amber-500/15 px-1.5 py-0.5 text-[11px] font-medium text-amber-800 dark:text-amber-300"
                            >
                              {t("thread.working")}
                            </span>
                          )}
                          <RunningSubagentsBadge count={runningSubagents} />
                        </span>
                      )}
                    </div>
                    <span className="text-muted-foreground text-xs">
                      {thread.projectId} - {thread.itemCount} items
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        </section>
      ))}
    </div>
  );
}

export function ConnectionBadge({
  status,
  error,
}: {
  readonly status: string;
  readonly error: string | null;
}) {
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
      data-error={error ?? undefined}
      aria-label={error ? `${t(key)}: ${error}` : t(key)}
    >
      <span
        className={`h-1.5 w-1.5 rounded-full ${status === "open" ? "bg-emerald-500" : "bg-current"}`}
      />
      {t(key)}
    </span>
  );
}

export function WorkspaceView({
  store = workspaceStore,
  searchStore,
  navStore,
}: {
  readonly store?: WorkspaceStore;
  readonly searchStore?: RecentThreadSearchesStore;
  readonly navStore?: HiddenNavEntriesStore;
}) {
  const activeSearchStore = searchStore ?? recentThreadSearchesStore();
  const activeNavStore = navStore ?? hiddenNavEntriesStore();
  const workspaceState = useSyncExternalStore(
    (listener) => store.subscribe(listener),
    () => store.getState(),
    () => store.getState(),
  );
  const recentSearches = useSyncExternalStore(
    (listener) => activeSearchStore.subscribe(listener),
    () => activeSearchStore.getState().queries,
    () => activeSearchStore.getState().queries,
  );
  const { threads, activeThreadId, openThread, connectionStatus, connectionError } = workspaceState;
  const hiddenNavEntries = useHiddenNavEntries(activeNavStore);
  const { t } = useI18n();
  const [searchQuery, setSearchQuery] = useState("");

  const filteredThreads = filterWorkspaceThreads(threads, searchQuery);
  const isSearching = searchQuery.trim() !== "";
  const shownOptionalNav = visibleNavEntries(hiddenNavEntries);

  const handleOpenThread = (threadId: string) => {
    if (isSearching) activeSearchStore.getState().remember(searchQuery);
    openThread(threadId);
  };

  const handleClearSearch = () => {
    if (isSearching) activeSearchStore.getState().remember(searchQuery);
    setSearchQuery("");
  };

  return (
    <div className="flex h-full min-h-0">
      <aside className="border-border flex w-72 min-w-0 flex-col border-r">
        <header className="flex items-center justify-between px-4 py-3">
          <h1 className="text-sm font-semibold">{t("workspace.inbox")}</h1>
          <ConnectionBadge status={connectionStatus} error={connectionError} />
        </header>

        <div className="border-border flex flex-col gap-1.5 border-b px-3 pb-2.5">
          <div className="flex items-center gap-1">
            <input
              type="search"
              value={searchQuery}
              placeholder={t("workspace.searchPlaceholder")}
              aria-label={t("workspace.searchPlaceholder")}
              className="border-border bg-background min-w-0 flex-1 rounded-md border px-2.5 py-1 text-xs outline-none"
              onChange={(event) => setSearchQuery(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && isSearching) {
                  activeSearchStore.getState().remember(searchQuery);
                } else if (event.key === "Escape" && isSearching) {
                  event.preventDefault();
                  handleClearSearch();
                }
              }}
            />
            {isSearching && (
              <button
                type="button"
                onClick={handleClearSearch}
                className="text-muted-foreground hover:text-foreground rounded px-1.5 py-1 text-xs"
              >
                {t("common.cancel")}
              </button>
            )}
          </div>
          {recentSearches.length > 0 && (
            <div className="flex flex-col gap-1" data-testid="workspace-recent-searches">
              <div className="flex items-center justify-between text-[11px]">
                <span className="text-muted-foreground font-medium">
                  {t("workspace.recentSearches")}
                </span>
                <button
                  type="button"
                  onClick={() => activeSearchStore.getState().clear()}
                  className="text-muted-foreground hover:text-foreground underline"
                >
                  {t("workspace.clearSearchHistory")}
                </button>
              </div>
              <div className="flex flex-wrap gap-1">
                {recentSearches.map((query) => (
                  <button
                    key={query}
                    type="button"
                    onClick={() => setSearchQuery(query)}
                    className="border-border bg-muted/50 hover:bg-accent max-w-full truncate rounded border px-1.5 py-0.5 text-[11px]"
                  >
                    {query}
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>

        <ThreadInbox
          threads={filteredThreads}
          activeThreadId={activeThreadId}
          onOpenThread={handleOpenThread}
          emptyLabel={isSearching ? t("workspace.noSearchMatches") : undefined}
        />

        <footer className="border-border flex flex-wrap gap-x-3 gap-y-1 border-t px-4 py-2 text-xs">
          <Link className="text-primary hover:underline" to="/settings">
            {t("nav.settings")}
          </Link>
          {shownOptionalNav.map((entry) => (
            <a
              key={entry}
              data-nav-entry={entry}
              className="text-primary hover:underline"
              href={`/${NAV_ENTRY_META[entry].hash}`}
            >
              {t(NAV_ENTRY_META[entry].labelKey)}
            </a>
          ))}
          <a className="text-primary hover:underline" href="/privacy">
            {t("nav.privacy")}
          </a>
        </footer>
      </aside>
      <main className="flex min-w-0 flex-1 flex-col items-center justify-center gap-3 p-8 text-center">
        <img src="/romulus-mark.png" alt="" width={56} height={56} className="h-14 w-14" />
        <p className="text-2xl font-semibold tracking-tight">Rom</p>
        <p className="text-muted-foreground max-w-md text-sm">{t("app.tagline")}</p>
        <Link
          className="border-border hover:bg-accent mt-3 rounded-md border px-3 py-1.5 text-sm"
          to="/welcome"
        >
          {t("nav.welcome")}
        </Link>
      </main>
    </div>
  );
}
