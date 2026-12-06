import { useSyncExternalStore } from "react";
import { createStore, type StoreApi } from "zustand/vanilla";

export const HIDDEN_NAV_ENTRIES_STORAGE_KEY = "rom.hiddenNavEntries";

export const OPTIONAL_NAV_ENTRIES = ["pullRequests", "issues", "usage"] as const;
export type OptionalNavEntry = (typeof OPTIONAL_NAV_ENTRIES)[number];

export type HiddenNavStorage = Pick<Storage, "getItem" | "setItem">;

export function isOptionalNavEntry(value: unknown): value is OptionalNavEntry {
  return (
    typeof value === "string" && (OPTIONAL_NAV_ENTRIES as ReadonlyArray<string>).includes(value)
  );
}

export function parseHiddenNavEntries(value: unknown): Array<OptionalNavEntry> {
  if (!Array.isArray(value)) return [];
  const present = new Set<OptionalNavEntry>();
  for (const item of value) {
    if (isOptionalNavEntry(item)) present.add(item);
  }
  return OPTIONAL_NAV_ENTRIES.filter((entry) => present.has(entry));
}

function defaultStorage(): HiddenNavStorage | null {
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

export function readHiddenNavEntries(
  storage: HiddenNavStorage | null = defaultStorage(),
): Array<OptionalNavEntry> {
  if (!storage) return [];
  try {
    const raw = storage.getItem(HIDDEN_NAV_ENTRIES_STORAGE_KEY);
    if (raw === null) return [];
    const parsed: unknown = JSON.parse(raw);
    return parseHiddenNavEntries(parsed);
  } catch {
    return [];
  }
}

export function writeHiddenNavEntries(
  entries: ReadonlyArray<OptionalNavEntry>,
  storage: HiddenNavStorage | null = defaultStorage(),
): void {
  if (!storage) return;
  try {
    storage.setItem(HIDDEN_NAV_ENTRIES_STORAGE_KEY, JSON.stringify(parseHiddenNavEntries(entries)));
  } catch {
    // Ignore storage quota / private-mode write failures.
  }
}

export function toggleNavEntryVisibility(
  currentHidden: ReadonlyArray<OptionalNavEntry>,
  entry: OptionalNavEntry,
  visible: boolean,
): Array<OptionalNavEntry> {
  const next = visible
    ? currentHidden.filter((candidate) => candidate !== entry)
    : [...currentHidden, entry];
  return parseHiddenNavEntries(next);
}

export function visibleNavEntries(
  hidden: ReadonlyArray<OptionalNavEntry>,
): Array<OptionalNavEntry> {
  const hiddenSet = new Set<OptionalNavEntry>(hidden);
  return OPTIONAL_NAV_ENTRIES.filter((entry) => !hiddenSet.has(entry));
}

export interface HiddenNavEntriesState {
  readonly hiddenEntries: ReadonlyArray<OptionalNavEntry>;
}

export interface HiddenNavEntriesActions {
  setEntryVisible: (entry: OptionalNavEntry, visible: boolean) => void;
  setHiddenEntries: (entries: ReadonlyArray<OptionalNavEntry>) => void;
  showAll: () => void;
}

export type HiddenNavEntriesStore = StoreApi<HiddenNavEntriesState & HiddenNavEntriesActions>;

export function createHiddenNavEntriesStore(
  storage: HiddenNavStorage | null = defaultStorage(),
): HiddenNavEntriesStore {
  return createStore<HiddenNavEntriesState & HiddenNavEntriesActions>()((set, get) => {
    const persist = (entries: ReadonlyArray<OptionalNavEntry>) => {
      const normalized = parseHiddenNavEntries(entries);
      set({ hiddenEntries: normalized });
      writeHiddenNavEntries(normalized, storage);
    };
    return {
      hiddenEntries: readHiddenNavEntries(storage),
      setEntryVisible: (entry, visible) =>
        persist(toggleNavEntryVisibility(get().hiddenEntries, entry, visible)),
      setHiddenEntries: (entries) => persist(entries),
      showAll: () => persist([]),
    };
  });
}

let singletonStore: HiddenNavEntriesStore | null = null;

export function hiddenNavEntriesStore(): HiddenNavEntriesStore {
  if (singletonStore === null) {
    singletonStore = createHiddenNavEntriesStore();
  }
  return singletonStore;
}

export function useHiddenNavEntries(
  store: HiddenNavEntriesStore = hiddenNavEntriesStore(),
): ReadonlyArray<OptionalNavEntry> {
  return useSyncExternalStore(
    (listener) => store.subscribe(listener),
    () => store.getState().hiddenEntries,
    () => store.getState().hiddenEntries,
  );
}
