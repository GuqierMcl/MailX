import type {
  AccountSyncState,
  FolderSyncState,
  SyncFailure,
} from "@mailx/generated/accounts";

/**
 * How long a run of retryable transient failures stays quiet before surfacing
 * in ambient UI (aligned with Desktop's `sync-quiet.ts`).
 */
export const QUIET_FOR_MS = 30_000;

/**
 * Retryable failures that typically self-heal (brief network/TLS hiccups,
 * a server limiting sign-ins, bounded auth retries, or SQLite lock waits during heavy multi-account sync).
 * Non-retryable (`willRetry: false`) failures always surface immediately.
 */
const TRANSIENT_CODES = new Set<SyncFailure["code"]>([
  "network",
  "proxy",
  "tls",
  "timeout",
  "serverBusy",
  "authentication",
  "storage",
]);

/** Whether the worker is expected to recover from this failure on its own. */
export function isTransientFailure(failure: SyncFailure): boolean {
  return failure.willRetry && TRANSIENT_CODES.has(failure.code);
}

function parseTimestamp(value: string | null | undefined): number | null {
  if (!value) return null;
  const ms = Date.parse(value);
  return Number.isNaN(ms) ? null : ms;
}

/** The oldest valid `failureSince` among currently failing folders (ignoring `folderUnavailable`). */
export function oldestFolderFailure(folders: FolderSyncState[]): string | null {
  let oldestValue: string | null = null;
  let oldestMs = Infinity;
  for (const folder of folders) {
    if (
      folder.phase !== "failed" ||
      !folder.failureSince ||
      folder.failure?.code === "folderUnavailable"
    ) {
      continue;
    }
    const ms = parseTimestamp(folder.failureSince);
    if (ms !== null && ms < oldestMs) {
      oldestMs = ms;
      oldestValue = folder.failureSince;
    }
  }
  return oldestValue;
}

/**
 * Earliest timestamp for the account's current run of failures, considering
 * both the account-level `failureSince` and its failing folders.
 */
export function failingSince(
  sync: AccountSyncState | undefined,
): string | null {
  if (!sync) return null;
  const folderSince = oldestFolderFailure(sync.folders);
  const accountMs = parseTimestamp(sync.failureSince);
  const folderMs = parseTimestamp(folderSince);
  if (accountMs === null) return folderSince;
  if (folderMs === null) return sync.failureSince;
  return folderMs < accountMs ? folderSince : sync.failureSince;
}

/** Whether a failure that began at `failureSince` has lasted past the quiet window. */
export function failureVisible(
  failureSince: string | null,
  now = Date.now(),
): boolean {
  const started = parseTimestamp(failureSince);
  return started !== null && now - started >= QUIET_FOR_MS;
}

/**
 * Failure to show in mobile UI, or `null` while a retryable transient failure
 * is still within the 30-second quiet window.
 */
export function visibleSyncFailure(
  sync: AccountSyncState | undefined,
  now = Date.now(),
): SyncFailure | null {
  const failure = sync?.failure;
  if (!failure) return null;
  if (!isTransientFailure(failure)) return failure;
  return failureVisible(failingSince(sync), now) ? failure : null;
}

/**
 * Milliseconds until the earliest suppressed transient failure crosses
 * `QUIET_FOR_MS`, or `null` when no account is waiting in the quiet window.
 */
export function nextSyncQuietWakeDelayMs(
  states: Record<string, AccountSyncState>,
  now = Date.now(),
): number | null {
  let earliest = Infinity;
  for (const sync of Object.values(states)) {
    if (!sync.failure || !isTransientFailure(sync.failure)) continue;
    const started = parseTimestamp(failingSince(sync));
    if (started === null) continue;
    const elapsed = now - started;
    if (elapsed < QUIET_FOR_MS) {
      const remaining = Math.min(
        QUIET_FOR_MS * 2,
        Math.max(1, QUIET_FOR_MS - elapsed),
      );
      if (remaining < earliest) {
        earliest = remaining;
      }
    }
  }
  return earliest === Infinity ? null : earliest;
}

/**
 * Monotonic guard against out-of-order async FFI events or stale snapshot
 * responses overwriting newer sync states.
 */
export function acceptsSyncState(
  expectedMailboxSourceId: string | null | undefined,
  previous: AccountSyncState | undefined,
  next: AccountSyncState,
): boolean {
  if (!next.mailboxSourceId) return false;
  if (
    expectedMailboxSourceId !== undefined &&
    next.mailboxSourceId !== expectedMailboxSourceId
  ) {
    return false;
  }
  if (!previous || previous.mailboxSourceId !== next.mailboxSourceId) {
    return true;
  }
  return (
    next.generation > previous.generation ||
    (next.generation === previous.generation &&
      next.sequence > previous.sequence)
  );
}

/**
 * Detects folder-tree or message-data revision increments within the same
 * worker generation (zero is the initial baseline on startup).
 */
export function hasSyncRevisionAdvance(
  previous: AccountSyncState | undefined,
  next: AccountSyncState,
): { foldersChanged: boolean; dataChanged: boolean } {
  const sameGen =
    previous &&
    previous.mailboxSourceId === next.mailboxSourceId &&
    previous.generation === next.generation
      ? previous
      : undefined;
  const foldersChanged = next.folderRevision !== (sameGen?.folderRevision ?? 0);
  const prevById = sameGen
    ? new Map(sameGen.folders.map((f) => [f.folderId, f.dataRevision]))
    : null;
  const dataChanged = next.folders.some(
    (f) => f.dataRevision !== (prevById?.get(f.folderId) ?? 0),
  );
  return { foldersChanged, dataChanged };
}

export type MobileAccountSyncDisplay =
  | { kind: "stopped"; failure: SyncFailure }
  | { kind: "retrying"; failure: SyncFailure }
  | { kind: "syncing" }
  | { kind: "idle" };

/**
 * Unified 3-tier status for mobile drawer and accounts list:
 * - `stopped`: hard failure (`willRetry: false`), requires user action
 * - `retrying`: visible retryable failure (past quiet window or non-transient)
 * - `syncing`: active sync round
 * - `idle`: normal / quiet connected state
 */
export function resolveMobileAccountSyncDisplay(
  sync: AccountSyncState | undefined,
  now = Date.now(),
): MobileAccountSyncDisplay {
  if (sync?.phase === "syncing") {
    return { kind: "syncing" };
  }
  const failure = visibleSyncFailure(sync, now);
  if (failure) {
    return failure.willRetry
      ? { kind: "retrying", failure }
      : { kind: "stopped", failure };
  }
  return { kind: "idle" };
}
