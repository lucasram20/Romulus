import { useSyncExternalStore } from "react";

export type ThreadDetailsExpandableSection = "pullRequests" | "issues";

export const THREAD_DETAILS_EXPANDED_KEY_PREFIX = "rom.threadDetailsExpanded.v1:";
const SECTIONS: ReadonlyArray<ThreadDetailsExpandableSection> = ["pullRequests", "issues"];

export type ExpansionStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

const fallbackMemory = new Map<string, boolean>();
const memoryOverrides = new Map<string, boolean>();
const listenersByKey = new Map<string, Set<() => void>>();

export function threadDetailsExpandedStorageKey(
  threadId: string,
  section: ThreadDetailsExpandableSection,
): string {
  return `${THREAD_DETAILS_EXPANDED_KEY_PREFIX}${threadId}:${section}`;
}

function browserStorage(): ExpansionStorage | null {
  if (typeof window === "undefined") return null;
  try {
    const storage = window.localStorage;
    return typeof storage?.getItem === "function" &&
      typeof storage?.setItem === "function" &&
      typeof storage?.removeItem === "function"
      ? storage
      : null;
  } catch {
    return null;
  }
}

function notifyKey(key: string): void {
  const listeners = listenersByKey.get(key);
  if (!listeners) return;
  for (const listener of listeners) listener();
}

function readKey(key: string, storage: ExpansionStorage | null = browserStorage()): boolean {
  if (storage === browserStorage()) {
    const override = memoryOverrides.get(key);
    if (override !== undefined) return override;
  }
  if (!storage) return fallbackMemory.get(key) === true;
  try {
    return storage.getItem(key) === "1";
  } catch {
    return fallbackMemory.get(key) === true;
  }
}

function writeKey(
  key: string,
  expanded: boolean,
  storage: ExpansionStorage | null = browserStorage(),
): void {
  const isDefaultStorage = storage === browserStorage();
  if (!storage) {
    if (expanded) fallbackMemory.set(key, true);
    else fallbackMemory.delete(key);
    notifyKey(key);
    return;
  }
  try {
    if (expanded) storage.setItem(key, "1");
    else storage.removeItem(key);
    if (isDefaultStorage) memoryOverrides.delete(key);
  } catch {
    if (isDefaultStorage) memoryOverrides.set(key, expanded);
  }
  notifyKey(key);
}

function subscribeKey(key: string | null, listener: () => void): () => void {
  if (key === null) return () => undefined;
  let listeners = listenersByKey.get(key);
  if (!listeners) {
    listeners = new Set();
    listenersByKey.set(key, listeners);
  }
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) listenersByKey.delete(key);
  };
}

if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
  window.addEventListener("storage", (event: StorageEvent) => {
    if (event.key === null) {
      memoryOverrides.clear();
      for (const listeners of listenersByKey.values()) {
        for (const listener of listeners) listener();
      }
      return;
    }
    if (!event.key.startsWith(THREAD_DETAILS_EXPANDED_KEY_PREFIX)) return;
    memoryOverrides.delete(event.key);
    notifyKey(event.key);
  });
}

export function readThreadDetailsExpanded(
  threadId: string,
  section: ThreadDetailsExpandableSection,
  storage?: ExpansionStorage | null,
): boolean {
  return readKey(threadDetailsExpandedStorageKey(threadId, section), storage);
}

export function setThreadDetailsExpanded(
  threadId: string,
  section: ThreadDetailsExpandableSection,
  expanded: boolean,
  storage?: ExpansionStorage | null,
): void {
  writeKey(threadDetailsExpandedStorageKey(threadId, section), expanded, storage);
}

export function clearThreadDetailsExpanded(
  threadId: string,
  storage?: ExpansionStorage | null,
): void {
  for (const section of SECTIONS) {
    writeKey(threadDetailsExpandedStorageKey(threadId, section), false, storage);
  }
}

export function useThreadDetailsExpanded(
  threadId: string | null,
  section: ThreadDetailsExpandableSection,
): boolean {
  const key = threadId === null ? null : threadDetailsExpandedStorageKey(threadId, section);
  return useSyncExternalStore(
    (onStoreChange) => subscribeKey(key, onStoreChange),
    () => (key === null ? false : readKey(key)),
    () => (key === null ? false : readKey(key)),
  );
}
