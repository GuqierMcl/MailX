import { File, Paths } from "expo-file-system";

import {
  MAX_RECENT_SEARCHES,
  normalizeRecentSearchQuery,
  recordRecentSearchPure,
  removeRecentSearchPure,
} from "@/lib/search-query";

let memoryCache: string[] | null = null;

function storageFile(): File | null {
  try {
    return new File(Paths.document, "mailx-recent-searches.json");
  } catch {
    return null;
  }
}

function persist(list: string[]): void {
  memoryCache = list;
  try {
    const file = storageFile();
    if (!file) return;
    if (!file.exists) {
      file.create({ intermediates: true, overwrite: true });
    }
    void file.write(JSON.stringify(list)).catch(() => undefined);
  } catch {
    // Non-critical UI preference persistence; ignore storage errors.
  }
}

export function loadRecentSearches(): string[] {
  if (memoryCache) return memoryCache;
  try {
    const file = storageFile();
    if (file && file.exists) {
      const parsed = JSON.parse(file.textSync()) as unknown;
      if (Array.isArray(parsed)) {
        const cleaned: string[] = [];
        const seen = new Set<string>();
        for (const item of parsed) {
          if (typeof item !== "string") continue;
          const normalized = normalizeRecentSearchQuery(item);
          if (!normalized) continue;
          const key = normalized.toLowerCase();
          if (seen.has(key)) continue;
          seen.add(key);
          cleaned.push(normalized);
          if (cleaned.length >= MAX_RECENT_SEARCHES) break;
        }
        memoryCache = cleaned;
        return memoryCache;
      }
    }
  } catch {
    // Fall back to empty list if storage is unavailable or corrupted.
  }
  memoryCache = [];
  return memoryCache;
}

export function addRecentSearch(rawQuery: string): string[] {
  const next = recordRecentSearchPure(loadRecentSearches(), rawQuery);
  persist(next);
  return next;
}

export function removeRecentSearch(target: string): string[] {
  const next = removeRecentSearchPure(loadRecentSearches(), target);
  persist(next);
  return next;
}

export function clearRecentSearches(): string[] {
  persist([]);
  return [];
}
