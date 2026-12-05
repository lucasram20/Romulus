import { useState } from "react";

import { useStore } from "zustand";

import { workspaceStore, type WorkspaceStore } from "~/state/workspaceStore";

/**
 * Terminal panel: one tab per open PTY session, its bounded scrollback tail,
 * and a plain input line that dispatches writes through the workspace store
 * (the connection layer forwards them over the `terminal.write` RPC). No
 * xterm canvas here — a text tail keeps this surface dependency-free.
 */

export interface TerminalPanelProps {
  readonly store?: WorkspaceStore;
  /** Called when the user submits a line for a terminal. */
  readonly onWrite?: (terminalId: string, data: string) => void;
}

export function TerminalPanel({ store = workspaceStore, onWrite }: TerminalPanelProps) {
  const terminals = useStore(store, (state) => state.terminals);
  const [selectedId, setSelectedId] = useState<string | null>(terminals[0]?.id ?? null);
  const [draft, setDraft] = useState("");

  const selected = terminals.find((terminal) => terminal.id === selectedId) ?? terminals[0] ?? null;

  if (terminals.length === 0) {
    return <p className="text-muted-foreground p-4 text-sm">No open terminals.</p>;
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="border-border flex gap-1 overflow-x-auto border-b px-2 py-1 text-xs" role="tablist">
        {terminals.map((terminal) => (
          <button
            key={terminal.id}
            type="button"
            role="tab"
            aria-selected={terminal.id === selected?.id}
            className={`rounded px-2 py-1 ${
              terminal.id === selected?.id ? "bg-accent text-accent-foreground" : "text-muted-foreground"
            }`}
            onClick={() => setSelectedId(terminal.id)}
          >
            {terminal.title}
            {terminal.running ? "" : " (exited)"}
          </button>
        ))}
      </div>
      <pre className="bg-background min-h-0 flex-1 overflow-auto p-3 font-mono text-xs leading-5 whitespace-pre-wrap">
        {selected?.tail}
      </pre>
      <form
        className="border-border flex items-center gap-2 border-t px-3 py-2"
        onSubmit={(event) => {
          event.preventDefault();
          if (selected === null || draft === "") return;
          onWrite?.(selected.id, `${draft}\n`);
          setDraft("");
        }}
      >
        <span className="text-muted-foreground font-mono text-xs">$</span>
        <input
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          className="min-w-0 flex-1 bg-transparent font-mono text-xs outline-none"
          aria-label="Terminal input"
          disabled={selected === null}
        />
      </form>
    </div>
  );
}
