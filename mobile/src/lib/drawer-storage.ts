import { File, Paths } from "expo-file-system";

export interface DrawerPersistedState {
  expanded: string[];
  collapsedFolders: string[];
  singleAccountTouched?: boolean;
}

const DEFAULT_STATE: DrawerPersistedState = {
  expanded: [],
  collapsedFolders: [],
  singleAccountTouched: false,
};

let memoryCache: DrawerPersistedState | null = null;

function stateFile(): File | null {
  try {
    return new File(Paths.document, "mailx-drawer-state.json");
  } catch {
    return null;
  }
}

export function loadDrawerState(): DrawerPersistedState {
  if (memoryCache) return memoryCache;
  try {
    const file = stateFile();
    if (file && file.exists) {
      const parsed = JSON.parse(file.textSync()) as Partial<DrawerPersistedState>;
      memoryCache = {
        expanded: Array.isArray(parsed.expanded)
          ? parsed.expanded.filter((v): v is string => typeof v === "string")
          : [],
        collapsedFolders: Array.isArray(parsed.collapsedFolders)
          ? parsed.collapsedFolders.filter(
              (v): v is string => typeof v === "string",
            )
          : [],
        singleAccountTouched: Boolean(parsed.singleAccountTouched),
      };
      return memoryCache;
    }
  } catch {
    // Fall back to empty defaults if storage is unavailable or corrupted.
  }
  memoryCache = { ...DEFAULT_STATE };
  return memoryCache;
}

export function saveDrawerState(next: DrawerPersistedState): void {
  memoryCache = next;
  try {
    const file = stateFile();
    if (!file) return;
    if (!file.exists) {
      file.create({ intermediates: true, overwrite: true });
    }
    void file.write(JSON.stringify(next)).catch(() => undefined);
  } catch {
    // Non-critical UI preference persistence; ignore storage errors.
  }
}
