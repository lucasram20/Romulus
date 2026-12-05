import { useStore } from "zustand";

import DesktopBrowserHost from "~/components/DesktopBrowserHost";
import { workspaceStore, type WorkspaceStore } from "~/state/workspaceStore";

/**
 * Preview browser panel: a tab strip plus a `DesktopBrowserHost` slot for the
 * active tab, so the Tauri child webview tracks this element's rect. Mounting
 * happens outside the router as well (see `RomulusApp`), which keeps hosted
 * webviews alive across route transitions.
 */

export interface PreviewBrowserPanelProps {
  readonly store?: WorkspaceStore;
}

export function PreviewBrowserPanel({ store = workspaceStore }: PreviewBrowserPanelProps) {
  const tabs = useStore(store, (state) => state.previewTabs);
  const activeId = useStore(store, (state) => state.activePreviewTabId);
  const selectPreviewTab = useStore(store, (state) => state.selectPreviewTab);
  const closePreviewTab = useStore(store, (state) => state.closePreviewTab);

  const active = tabs.find((tab) => tab.id === activeId) ?? tabs[0] ?? null;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="border-border flex items-center gap-1 overflow-x-auto border-b px-2 py-1 text-xs">
        {tabs.map((tab) => (
          <span
            key={tab.id}
            className={`flex items-center gap-1 rounded px-2 py-1 ${
              tab.id === active?.id ? "bg-accent text-accent-foreground" : "text-muted-foreground"
            }`}
          >
            <button type="button" onClick={() => selectPreviewTab(tab.id)} title={tab.url}>
              {tab.title}
            </button>
            <button
              type="button"
              aria-label={`Close ${tab.title}`}
              className="hover:text-foreground"
              onClick={() => closePreviewTab(tab.id)}
            >
              x
            </button>
          </span>
        ))}
        {tabs.length === 0 && <span className="text-muted-foreground px-2 py-1">No preview open.</span>}
      </div>
      {active !== null && (
        <div className="min-h-0 flex-1">
          <DesktopBrowserHost tabId={active.id} className="h-full w-full">
            <p className="text-muted-foreground p-4 text-xs">{active.url}</p>
          </DesktopBrowserHost>
        </div>
      )}
    </div>
  );
}
