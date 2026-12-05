import { useEffect, useMemo, useRef, useState } from "react";

import { useI18n } from "~/i18n/I18nProvider";
import { themeController } from "~/theme/themeStore";
import { workspaceStore } from "~/state/workspaceStore";

/**
 * Cmd/Ctrl+K command palette: new thread, switch project, switch theme, open
 * settings, open the terminal and preview panels. A plain filtered list with
 * keyboard selection — no animation loop, no portal machinery.
 */

export interface CommandAction {
  readonly id: string;
  readonly label: string;
  readonly hint?: string;
  run: () => void;
}

export function workspaceCommands(): Array<CommandAction> {
  const store = workspaceStore.getState();
  const theme = themeController().getState();
  return [
    {
      id: "thread.new",
      label: "New thread",
      hint: "N",
      run: () => store.openThread(null),
    },
    {
      id: "theme.toggle",
      label: `Switch theme (${theme.choice})`,
      run: () => themeController().getState().setTheme(theme.resolved === "dark" ? "light" : "dark"),
    },
    ...store.projects.map((project) => ({
      id: `project.${project.id}`,
      label: `Switch project: ${project.title}`,
      run: () => workspaceStore.getState().selectProject(project.id),
    })),
    {
      id: "panel.terminal",
      label: "Open terminal panel",
      run: () => {
        const terminals = workspaceStore.getState().terminals;
        if (terminals.length > 0) return;
        workspaceStore.getState().upsertTerminal({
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
        workspaceStore.getState().openPreviewTab({
          id: `preview-${Date.now()}`,
          title: "Preview",
          url: "about:blank",
        }),
    },
    {
      id: "nav.settings",
      label: "Open settings",
      hint: ",",
      run: () => window.location.assign("/settings"),
    },
  ];
}

export function filterCommands(
  commands: ReadonlyArray<CommandAction>,
  query: string,
): Array<CommandAction> {
  const needle = query.trim().toLowerCase();
  if (needle === "") return [...commands];
  return commands.filter((command) => command.label.toLowerCase().includes(needle));
}

export function CommandPalette() {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setOpen((value) => !value);
        return;
      }
      if (event.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  useEffect(() => {
    if (open) inputRef.current?.focus();
    else {
      setQuery("");
      setSelected(0);
    }
  }, [open]);

  const commands = useMemo(() => (open ? filterCommands(workspaceCommands(), query) : []), [open, query]);

  if (!open) return null;

  const runSelected = (command: CommandAction | undefined) => {
    if (!command) return;
    setOpen(false);
    command.run();
  };

  return (
    <div
      className="fixed inset-0 z-90 flex items-start justify-center bg-black/40 px-4 pt-[12vh]"
      onClick={() => setOpen(false)}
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
              setSelected((index) => Math.min(index + 1, commands.length - 1));
            } else if (event.key === "ArrowUp") {
              event.preventDefault();
              setSelected((index) => Math.max(index - 1, 0));
            } else if (event.key === "Enter") {
              runSelected(commands[selected]);
            }
          }}
        />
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
