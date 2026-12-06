import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import { useI18n } from "~/i18n/I18nProvider";
import { findNextThreadId, sendAndNextShortcutHint } from "~/state/advanceToNextThread";
import {
  recentThreadSearchesStore,
  type RecentThreadSearchesStore,
} from "~/state/recentThreadSearches";
import { navigateRomApp } from "~/routes/router";
import { workspaceStore, type WorkspaceStore } from "~/state/workspaceStore";
import { themeController } from "~/theme/themeStore";
import { romThemeStudioStore } from "~/theme/themeStudioStore";

/** Cmd/Ctrl+K command palette with thread search, recent search recall, and quick actions. */

export interface CommandAction {
  readonly id: string;
  readonly label: string;
  readonly hint?: string;
  readonly isThreadSearch?: boolean;
  run: () => void;
}

export function workspaceCommands(store: WorkspaceStore = workspaceStore): Array<CommandAction> {
  const state = store.getState();
  const theme = themeController().getState();
  return [
    {
      id: "thread.new",
      label: "New thread",
      hint: "N",
      run: () => store.getState().openThread(null),
    },
    {
      id: "thread.next",
      label: "Go to next thread",
      hint: sendAndNextShortcutHint(),
      run: () => {
        const current = store.getState().activeThreadId;
        const nextId = findNextThreadId(store.getState().threads, current, { wrap: true });
        store.getState().openThread(nextId);
      },
    },
    {
      id: "theme.toggle",
      label: `Switch theme (${theme.choice})`,
      run: () =>
        themeController()
          .getState()
          .setTheme(theme.resolved === "dark" ? "light" : "dark"),
    },
    {
      id: "theme.preset.prism",
      label: "Theme preset: Romulus Prism",
      run: () =>
        romThemeStudioStore().getState().update({
          preset: "rom-prism",
          surface: "faceted",
          ambientAura: "subtle",
          horizonAccent: true,
          glyphMatrix: true,
        }),
    },
    {
      id: "theme.preset.default",
      label: "Theme preset: Romulus Default",
      run: () => romThemeStudioStore().getState().reset(),
    },
    {
      id: "nav.usage",
      label: "Open usage monitoring vials",
      run: () => navigateRomApp("/usage"),
    },
    ...state.threads.map((thread) => ({
      id: `thread.open.${thread.id}`,
      label: `Thread: ${thread.title}`,
      hint: thread.projectId,
      isThreadSearch: true,
      run: () => store.getState().openThread(thread.id),
    })),
    ...state.projects.map((project) => ({
      id: `project.${project.id}`,
      label: `Switch project: ${project.title}`,
      run: () => store.getState().selectProject(project.id),
    })),
    {
      id: "panel.terminal",
      label: "Open terminal panel",
      run: () => {
        const terminals = store.getState().terminals;
        if (terminals.length > 0) return;
        store.getState().upsertTerminal({
          id: `local-${Date.now()}`,
          title: "shell",
          tail: "",
          running: true,
        });
      },
    },
    {
      id: "panel.preview",
      label: "Open preview panel",
      run: () =>
        store.getState().openPreviewTab({
          id: `preview-${Date.now()}`,
          title: "Preview",
          url: "about:blank",
        }),
    },
    {
      id: "nav.settings",
      label: "Open settings",
      hint: ",",
      run: () => navigateRomApp("/settings"),
    },
  ];
}

export function filterCommands(
  commands: ReadonlyArray<CommandAction>,
  query: string,
): Array<CommandAction> {
  const needle = query.trim().toLowerCase();
  if (needle === "") return [...commands];
  return commands.filter(
    (command) =>
      command.label.toLowerCase().includes(needle) ||
      (command.hint?.toLowerCase().includes(needle) ?? false),
  );
}

export function CommandPalette({
  store = workspaceStore,
  searchStore,
  initialOpen = false,
}: {
  readonly store?: WorkspaceStore;
  readonly searchStore?: RecentThreadSearchesStore;
  readonly initialOpen?: boolean;
}) {
  const activeSearchStore = searchStore ?? recentThreadSearchesStore();
  const { t } = useI18n();
  const [open, setOpen] = useState(initialOpen);
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const recentSearches = useSyncExternalStore(
    (listener) => activeSearchStore.subscribe(listener),
    () => activeSearchStore.getState().queries,
    () => activeSearchStore.getState().queries,
  );

  const closePalette = () => {
    setOpen(false);
    setQuery("");
    setSelected(0);
  };

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setOpen((wasOpen) => {
          if (wasOpen) {
            setQuery("");
            setSelected(0);
          }
          return !wasOpen;
        });
        return;
      }
      if (event.key === "Escape") {
        setOpen(false);
        setQuery("");
        setSelected(0);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  useEffect(() => {
    if (open) inputRef.current?.focus();
  }, [open]);

  const commands = useMemo(
    () => (open ? filterCommands(workspaceCommands(store), query) : []),
    [open, query, store],
  );

  if (!open) return null;

  const runSelected = (command: CommandAction | undefined) => {
    const trimmed = query.trim();
    if (trimmed !== "" && (command === undefined || command.isThreadSearch === true)) {
      activeSearchStore.getState().remember(trimmed);
    }
    if (!command) return;
    closePalette();
    command.run();
  };

  return (
    <div
      className="fixed inset-0 z-90 flex items-start justify-center bg-black/40 px-4 pt-[12vh]"
      onClick={closePalette}
    >
      <div
        className="border-border bg-popover text-popover-foreground w-full max-w-lg overflow-hidden rounded-xl border shadow-2xl"
        onClick={(event) => event.stopPropagation()}
        role="dialog"
        aria-label="Command palette"
      >
        <input
          ref={inputRef}
          value={query}
          placeholder={t("palette.placeholder")}
          className="border-border w-full border-b bg-transparent px-4 py-3 text-sm outline-none"
          onChange={(event) => {
            setQuery(event.target.value);
            setSelected(0);
          }}
          onKeyDown={(event) => {
            if (event.key === "ArrowDown") {
              event.preventDefault();
              setSelected((index) => Math.min(index + 1, Math.max(commands.length - 1, 0)));
            } else if (event.key === "ArrowUp") {
              event.preventDefault();
              setSelected((index) => Math.max(index - 1, 0));
            } else if (event.key === "Enter") {
              runSelected(commands[selected]);
            }
          }}
        />
        {recentSearches.length > 0 && query.trim() === "" && (
          <div
            data-testid="palette-recent-searches"
            className="border-border flex flex-col gap-1.5 border-b px-3 py-2"
          >
            <div className="flex items-center justify-between text-xs">
              <span className="text-muted-foreground font-medium">
                {t("palette.recentSearches")}
              </span>
              <button
                type="button"
                onClick={() => activeSearchStore.getState().clear()}
                className="text-muted-foreground hover:text-foreground underline"
              >
                {t("palette.clearHistory")}
              </button>
            </div>
            <div className="flex flex-wrap gap-1.5">
              {recentSearches.map((recent) => (
                <button
                  key={recent}
                  type="button"
                  onClick={() => {
                    setQuery(recent);
                    setSelected(0);
                    inputRef.current?.focus();
                  }}
                  className="border-border bg-muted/50 hover:bg-accent rounded-md border px-2 py-0.5 text-xs"
                >
                  {recent}
                </button>
              ))}
            </div>
          </div>
        )}
        <ul className="max-h-72 overflow-y-auto p-1 text-sm">
          {commands.map((command, index) => (
            <li key={command.id}>
              <button
                type="button"
                className={`flex w-full items-center justify-between rounded-md px-3 py-2 text-left ${
                  index === selected ? "bg-accent text-accent-foreground" : ""
                }`}
                onMouseEnter={() => setSelected(index)}
                onClick={() => runSelected(command)}
              >
                <span>{command.label}</span>
                {command.hint !== undefined && (
                  <kbd className="text-muted-foreground font-mono text-xs">{command.hint}</kbd>
                )}
              </button>
            </li>
          ))}
          {commands.length === 0 && (
            <li className="text-muted-foreground px-3 py-2">No matching command</li>
          )}
        </ul>
      </div>
    </div>
  );
}
