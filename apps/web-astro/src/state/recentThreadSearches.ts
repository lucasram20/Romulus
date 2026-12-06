import { createStore, type StoreApi } from "zustand/vanilla";

export const RECENT_THREAD_SEARCHES_STORAGE_KEY = "rom.recentThreadSearches";
export const MAX_RECENT_THREAD_SEARCHES = 10;

export type SearchHistoryStorage = Pick<Storage, "getItem" | "setItem">;

export function rememberSearchQuery(
  history: ReadonlyArray<string>,
  value: string,
  limit = MAX_RECENT_THREAD_SEARCHES,
): Array<string> {
  const query = value.trim();
  if (query.length === 0) return [...history];
  return [query, ...history.filter((previous) => previous !== query)].slice(0, Math.max(0, limit));
}

export function parseSearchQueryHistory(
  value: unknown,
  limit = MAX_RECENT_THREAD_SEARCHES,
): Array<string> {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const out: Array<string> = [];
  for (const entry of value) {
    if (typeof entry !== "string") continue;
    const trimmed = entry.trim();
    if (trimmed === "" || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
    if (out.length >= limit) break;
  }
  return out;
}

function defaultStorage(): SearchHistoryStorage | null {
  if (typeof window === "undefined") return null;
  try {
    const storage = window.localStorage;
    return typeof storage?.getItem === "function" && typeof storage?.setItem === "function"
      ? storage
      : null;
  } catch {
    return null;
  }
}

export function readRecentThreadSearches(
  storage: SearchHistoryStorage | null = defaultStorage(),
): Array<string> {
  if (!storage) return [];
  try {
    const raw = storage.getItem(RECENT_THREAD_SEARCHES_STORAGE_KEY);
    if (raw === null) return [];
    const parsed: unknown = JSON.parse(raw);
    if (Array.isArray(parsed)) return parseSearchQueryHistory(parsed);
    if (typeof parsed === "object" && parsed !== null && "queries" in parsed) {
      return parseSearchQueryHistory((parsed as { readonly queries?: unknown }).queries);
    }
    return [];
  } catch {
    return [];
  }
}

export function writeRecentThreadSearches(
  queries: ReadonlyArray<string>,
  storage: SearchHistoryStorage | null = defaultStorage(),
): void {
  if (!storage) return;
  try {
    storage.setItem(RECENT_THREAD_SEARCHES_STORAGE_KEY, JSON.stringify(queries));
  } catch {
    // Ignore storage quota / private-mode write failures.
  }
}

export interface RecentThreadSearchesState {
  readonly queries: ReadonlyArray<string>;
}

export interface RecentThreadSearchesActions {
  remember: (query: string) => void;
  remove: (query: string) => void;
  clear: () => void;
  reload: () => void;
}

export type RecentThreadSearchesStore = StoreApi<
  RecentThreadSearchesState & RecentThreadSearchesActions
>;

export function createRecentThreadSearchesStore(
  storage: SearchHistoryStorage | null = defaultStorage(),
): RecentThreadSearchesStore {
  return createStore<RecentThreadSearchesState & RecentThreadSearchesActions>()((set, get) => {
    const persist = (queries: ReadonlyArray<string>) => {
      set({ queries });
      writeRecentThreadSearches(queries, storage);
    };
    return {
      queries: readRecentThreadSearches(storage),
      remember: (query) => {
        const trimmed = query.trim();
        if (trimmed === "") return;
        const base = storage ? readRecentThreadSearches(storage) : get().queries;
        persist(rememberSearchQuery(base, trimmed));
      },
      remove: (query) => {
        persist(get().queries.filter((entry) => entry !== query));
      },
      clear: () => persist([]),
      reload: () => set({ queries: readRecentThreadSearches(storage) }),
    };
  });
}

let singletonStore: RecentThreadSearchesStore | null = null;

export function recentThreadSearchesStore(): RecentThreadSearchesStore {
  if (singletonStore === null) {
    singletonStore = createRecentThreadSearchesStore();
  }
  return singletonStore;
}
