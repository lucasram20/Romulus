import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import { CommandPalette } from "~/components/CommandPalette";
import {
  MAX_RECENT_THREAD_SEARCHES,
  RECENT_THREAD_SEARCHES_STORAGE_KEY,
  createRecentThreadSearchesStore,
  parseSearchQueryHistory,
  readRecentThreadSearches,
  rememberSearchQuery,
  writeRecentThreadSearches,
} from "~/state/recentThreadSearches";
import { createWorkspaceStore } from "~/state/workspaceStore";

class MemoryStorage {
  readonly data = new Map<string, string>();

  getItem(key: string): string | null {
    return this.data.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.data.set(key, value);
  }
}

describe("recent thread search helpers", () => {
  test("trims, deduplicates, moves recent queries to the front, and caps length", () => {
    let history: Array<string> = [];
    history = rememberSearchQuery(history, "   ");
    expect(history).toEqual([]);

    history = rememberSearchQuery(history, "  worktree  ");
    history = rememberSearchQuery(history, "mcp");
    history = rememberSearchQuery(history, "worktree");
    expect(history).toEqual(["worktree", "mcp"]);

    for (let i = 0; i < 15; i += 1) {
      history = rememberSearchQuery(history, `query-${i}`);
    }
    expect(history).toHaveLength(MAX_RECENT_THREAD_SEARCHES);
    expect(history[0]).toBe("query-14");
  });

  test("parses valid arrays and ignores malformed entries", () => {
    expect(parseSearchQueryHistory("not-an-array")).toEqual([]);
    expect(parseSearchQueryHistory([" alpha ", "", 42, null, "beta", "alpha"])).toEqual([
      "alpha",
      "beta",
    ]);
  });

  test("persists under rom.recentThreadSearches and tolerates corrupt JSON", () => {
    const storage = new MemoryStorage();
    expect(RECENT_THREAD_SEARCHES_STORAGE_KEY).toBe("rom.recentThreadSearches");

    writeRecentThreadSearches(["auth", "diff"], storage);
    expect(storage.getItem("rom.recentThreadSearches")).toBe(JSON.stringify(["auth", "diff"]));
    expect(readRecentThreadSearches(storage)).toEqual(["auth", "diff"]);

    storage.setItem(RECENT_THREAD_SEARCHES_STORAGE_KEY, "{bad-json");
    expect(readRecentThreadSearches(storage)).toEqual([]);
  });
});

describe("recentThreadSearchesStore", () => {
  test("remembers, removes, reloads, and clears queries", () => {
    const storage = new MemoryStorage();
    const store = createRecentThreadSearchesStore(storage);

    store.getState().remember("subagent");
    store.getState().remember("locale");
    store.getState().remember("subagent");
    expect(store.getState().queries).toEqual(["subagent", "locale"]);

    const reloaded = createRecentThreadSearchesStore(storage);
    expect(reloaded.getState().queries).toEqual(["subagent", "locale"]);

    store.getState().remove("locale");
    expect(store.getState().queries).toEqual(["subagent"]);

    store.getState().clear();
    expect(store.getState().queries).toEqual([]);
    expect(readRecentThreadSearches(storage)).toEqual([]);
  });

  test("renders recent searches and clear action inside the open command palette", () => {
    const storage = new MemoryStorage();
    const searchStore = createRecentThreadSearchesStore(storage);
    searchStore.getState().remember("worktree");
    searchStore.getState().remember("benchmark");

    const workspace = createWorkspaceStore();
    const html = renderToStaticMarkup(
      <CommandPalette store={workspace} searchStore={searchStore} initialOpen />,
    );
    expect(html).toContain("palette-recent-searches");
    expect(html).toContain("Recent searches");
    expect(html).toContain("worktree");
    expect(html).toContain("benchmark");
    expect(html).toContain("Clear history");
  });
});
