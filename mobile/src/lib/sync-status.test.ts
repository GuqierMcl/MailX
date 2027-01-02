import { describe, expect, test } from "bun:test";

import type {
  AccountSyncState,
  FolderSyncState,
  SyncFailure,
} from "@mailx/generated/accounts";

import {
  acceptsSyncState,
  createManualSyncSession,
  failingSince,
  failureVisible,
  hasSyncRevisionAdvance,
  isManualSyncSessionSettled,
  isTransientFailure,
  MANUAL_SYNC_MAX_WAIT_MS,
  MANUAL_SYNC_START_GRACE_MS,
  nextManualSyncWakeDelayMs,
  nextSyncQuietWakeDelayMs,
  QUIET_FOR_MS,
  resolveMobileAccountSyncDisplay,
  visibleSyncFailure,
} from "./sync-status";

const NOW = Date.parse("2026-12-25T15:00:00.000Z");
const ago = (ms: number) => new Date(NOW - ms).toISOString();

function makeFailure(
  code: SyncFailure["code"],
  willRetry: boolean,
  message = `failure:${code}`,
): SyncFailure {
  return {
    code,
    message,
    detail: null,
    willRetry,
  };
}

function makeFolderState(
  folderId: string,
  overrides: Partial<FolderSyncState> = {},
): FolderSyncState {
  return {
    folderId,
    phase: "idle",
    lastSyncedAt: null,
    failure: null,
    failureSince: null,
    dataRevision: 0,
    ...overrides,
  };
}

function makeSyncState(
  overrides: Partial<AccountSyncState> = {},
): AccountSyncState {
  return {
    accountId: "acc-1",
    mailboxSourceId: "src-1",
    generation: 1,
    sequence: 1,
    folderRevision: 0,
    folders: [],
    phase: "idle",
    lastSyncedAt: null,
    failure: null,
    failureSince: null,
    ...overrides,
  };
}

describe("mobile sync-status quiet window", () => {
  test("surfaces non-retryable stopped failures immediately", () => {
    const auth = makeFailure("authentication", false);
    const cert = makeFailure("certificate", false);
    const policy = makeFailure("providerPolicy", false);

    for (const failure of [auth, cert, policy]) {
      expect(isTransientFailure(failure)).toBe(false);
      const sync = makeSyncState({
        phase: "failed",
        failure,
        failureSince: ago(0),
      });
      expect(visibleSyncFailure(sync, NOW)).toEqual(failure);
      expect(resolveMobileAccountSyncDisplay(sync, NOW)).toEqual({
        kind: "stopped",
        failure,
      });
    }
  });

  test("suppresses young transient retryable failures and surfaces them after QUIET_FOR_MS", () => {
    const transientCodes: SyncFailure["code"][] = [
      "network",
      "timeout",
      "tls",
      "proxy",
      "serverBusy",
      "authentication",
      "storage",
    ];

    for (const code of transientCodes) {
      const failure = makeFailure(code, true);
      expect(isTransientFailure(failure)).toBe(true);

      const young = makeSyncState({
        phase: "failed",
        failure,
        failureSince: ago(QUIET_FOR_MS - 1),
      });
      expect(visibleSyncFailure(young, NOW)).toBeNull();
      expect(resolveMobileAccountSyncDisplay(young, NOW)).toEqual({
        kind: "idle",
      });

      const old = makeSyncState({
        phase: "failed",
        failure,
        failureSince: ago(QUIET_FOR_MS),
      });
      expect(visibleSyncFailure(old, NOW)).toEqual(failure);
      expect(resolveMobileAccountSyncDisplay(old, NOW)).toEqual({
        kind: "retrying",
        failure,
      });
    }
  });

  test("reports syncing display when active sync round is running", () => {
    const syncing = makeSyncState({ phase: "syncing" });
    expect(resolveMobileAccountSyncDisplay(syncing, NOW)).toEqual({
      kind: "syncing",
    });
  });

  test("uses oldest folder failureSince (excluding folderUnavailable) when earlier than account failureSince", () => {
    const network = makeFailure("network", true);
    const unavailable = makeFailure("folderUnavailable", true);

    const syncWithFolder = makeSyncState({
      phase: "failed",
      failure: network,
      failureSince: ago(5_000),
      folders: [
        makeFolderState("shared", {
          phase: "failed",
          failure: unavailable,
          failureSince: ago(QUIET_FOR_MS * 10),
        }),
        makeFolderState("inbox", {
          phase: "failed",
          failure: network,
          failureSince: ago(QUIET_FOR_MS + 1_000),
        }),
      ],
    });

    expect(failingSince(syncWithFolder)).toBe(ago(QUIET_FOR_MS + 1_000));
    expect(visibleSyncFailure(syncWithFolder, NOW)).toEqual(network);

    const onlyUnavailableOlder = makeSyncState({
      phase: "failed",
      failure: network,
      failureSince: ago(2_000),
      folders: [
        makeFolderState("shared", {
          phase: "failed",
          failure: unavailable,
          failureSince: ago(QUIET_FOR_MS * 10),
        }),
      ],
    });

    expect(failingSince(onlyUnavailableOlder)).toBe(ago(2_000));
    expect(visibleSyncFailure(onlyUnavailableOlder, NOW)).toBeNull();
  });

  test("failureVisible handles boundaries and invalid timestamps", () => {
    expect(failureVisible(null, NOW)).toBe(false);
    expect(failureVisible("not-a-date", NOW)).toBe(false);
    expect(failureVisible(ago(QUIET_FOR_MS - 1), NOW)).toBe(false);
    expect(failureVisible(ago(QUIET_FOR_MS), NOW)).toBe(true);
  });

  test("nextSyncQuietWakeDelayMs schedules earliest remaining quiet delay or null", () => {
    const net = makeFailure("network", true);
    const stopped = makeFailure("authentication", false);

    expect(
      nextSyncQuietWakeDelayMs(
        {
          a: makeSyncState({ accountId: "a", phase: "idle" }),
          b: makeSyncState({
            accountId: "b",
            phase: "failed",
            failure: stopped,
            failureSince: ago(1_000),
          }),
        },
        NOW,
      ),
    ).toBeNull();

    expect(
      nextSyncQuietWakeDelayMs(
        {
          a: makeSyncState({
            accountId: "a",
            phase: "failed",
            failure: net,
            failureSince: ago(10_000),
          }),
          b: makeSyncState({
            accountId: "b",
            phase: "failed",
            failure: net,
            failureSince: ago(25_000),
          }),
        },
        NOW,
      ),
    ).toBe(5_000);

    expect(
      nextSyncQuietWakeDelayMs(
        {
          a: makeSyncState({
            accountId: "a",
            phase: "failed",
            failure: net,
            failureSince: ago(QUIET_FOR_MS),
          }),
        },
        NOW,
      ),
    ).toBeNull();
  });
});

describe("mobile sync-status monotonic ordering & revision diffing", () => {
  test("acceptsSyncState enforces mailboxSourceId and (generation, sequence) ordering", () => {
    const prev = makeSyncState({
      mailboxSourceId: "src-1",
      generation: 5,
      sequence: 8,
    });

    // Rejects null mailboxSourceId or mismatched expected source
    expect(
      acceptsSyncState(
        "src-1",
        prev,
        makeSyncState({ mailboxSourceId: null, generation: 99, sequence: 99 }),
      ),
    ).toBe(false);
    expect(
      acceptsSyncState(
        "src-1",
        prev,
        makeSyncState({
          mailboxSourceId: "old-src",
          generation: 99,
          sequence: 99,
        }),
      ),
    ).toBe(false);

    // Rejects older or equal (generation, sequence)
    expect(
      acceptsSyncState(
        "src-1",
        prev,
        makeSyncState({ generation: 4, sequence: 99 }),
      ),
    ).toBe(false);
    expect(
      acceptsSyncState(
        "src-1",
        prev,
        makeSyncState({ generation: 5, sequence: 8 }),
      ),
    ).toBe(false);
    expect(
      acceptsSyncState(
        "src-1",
        prev,
        makeSyncState({ generation: 5, sequence: 7 }),
      ),
    ).toBe(false);

    // Accepts higher sequence or higher generation
    expect(
      acceptsSyncState(
        "src-1",
        prev,
        makeSyncState({ generation: 5, sequence: 9 }),
      ),
    ).toBe(true);
    expect(
      acceptsSyncState(
        "src-1",
        prev,
        makeSyncState({ generation: 6, sequence: 1 }),
      ),
    ).toBe(true);

    // Accepts when expectedMailboxSourceId is undefined (pre-hydration) while still guarding sequence
    expect(
      acceptsSyncState(
        undefined,
        prev,
        makeSyncState({ generation: 5, sequence: 9 }),
      ),
    ).toBe(true);
    expect(
      acceptsSyncState(
        undefined,
        prev,
        makeSyncState({ generation: 5, sequence: 8 }),
      ),
    ).toBe(false);

    // Accepts new mailboxSourceId when expected matches new source
    expect(
      acceptsSyncState(
        "src-2",
        prev,
        makeSyncState({
          mailboxSourceId: "src-2",
          generation: 1,
          sequence: 1,
        }),
      ),
    ).toBe(true);
  });

  test("hasSyncRevisionAdvance tracks zero baseline, folder/data revisions, and generation resets", () => {
    const baseline = makeSyncState({
      generation: 1,
      folderRevision: 0,
      folders: [makeFolderState("inbox", { dataRevision: 0 })],
    });
    expect(hasSyncRevisionAdvance(undefined, baseline)).toEqual({
      foldersChanged: false,
      dataChanged: false,
    });

    const folderBumped = makeSyncState({
      generation: 1,
      sequence: 2,
      folderRevision: 1,
      folders: [makeFolderState("inbox", { dataRevision: 0 })],
    });
    expect(hasSyncRevisionAdvance(baseline, folderBumped)).toEqual({
      foldersChanged: true,
      dataChanged: false,
    });

    const dataBumped = makeSyncState({
      generation: 1,
      sequence: 3,
      folderRevision: 1,
      folders: [makeFolderState("inbox", { dataRevision: 2 })],
    });
    expect(hasSyncRevisionAdvance(folderBumped, dataBumped)).toEqual({
      foldersChanged: false,
      dataChanged: true,
    });

    // Generation bump resets revision baseline to 0
    const newGenZero = makeSyncState({
      generation: 2,
      sequence: 1,
      folderRevision: 0,
      folders: [makeFolderState("inbox", { dataRevision: 0 })],
    });
    expect(hasSyncRevisionAdvance(dataBumped, newGenZero)).toEqual({
      foldersChanged: false,
      dataChanged: false,
    });

    const newGenWithCommit = makeSyncState({
      generation: 2,
      sequence: 2,
      folderRevision: 1,
      folders: [makeFolderState("inbox", { dataRevision: 1 })],
    });
    expect(hasSyncRevisionAdvance(dataBumped, newGenWithCommit)).toEqual({
      foldersChanged: true,
      dataChanged: true,
    });
  });
});

describe("manual pull-to-refresh sync settlement", () => {
  test("stays active across idle -> syncing -> idle and settles immediately when finished", () => {
    const t0 = NOW;
    const initial: Record<string, AccountSyncState> = {
      "acc-1": makeSyncState({
        accountId: "acc-1",
        generation: 1,
        sequence: 4,
        phase: "idle",
      }),
    };
    const session = createManualSyncSession(["acc-1"], initial, t0);

    // Still at baseline before worker wakes: unsettled within start grace
    expect(isManualSyncSessionSettled(session, initial, t0 + 200)).toBe(false);
    expect(nextManualSyncWakeDelayMs(session, initial, t0 + 200)).toBe(
      MANUAL_SYNC_START_GRACE_MS - 200,
    );

    // Worker enters syncing (seq 5): stays unsettled even past start grace
    const syncing: Record<string, AccountSyncState> = {
      "acc-1": makeSyncState({
        accountId: "acc-1",
        generation: 1,
        sequence: 5,
        phase: "syncing",
      }),
    };
    expect(
      isManualSyncSessionSettled(
        session,
        syncing,
        t0 + MANUAL_SYNC_START_GRACE_MS + 500,
      ),
    ).toBe(false);
    expect(
      nextManualSyncWakeDelayMs(
        session,
        syncing,
        t0 + MANUAL_SYNC_START_GRACE_MS + 500,
      ),
    ).toBe(MANUAL_SYNC_MAX_WAIT_MS - (MANUAL_SYNC_START_GRACE_MS + 500));

    // Worker finishes round (seq 6, idle): settles immediately
    const finished: Record<string, AccountSyncState> = {
      "acc-1": makeSyncState({
        accountId: "acc-1",
        generation: 1,
        sequence: 6,
        phase: "idle",
      }),
    };
    expect(isManualSyncSessionSettled(session, finished, t0 + 2_500)).toBe(true);
    expect(nextManualSyncWakeDelayMs(session, finished, t0 + 2_500)).toBeNull();
  });

  test("settles immediately on fast rounds where sequence advances straight to idle or failed", () => {
    const t0 = NOW;
    const initial: Record<string, AccountSyncState> = {
      "acc-1": makeSyncState({
        accountId: "acc-1",
        generation: 1,
        sequence: 2,
        phase: "idle",
      }),
    };
    const session = createManualSyncSession(["acc-1"], initial, t0);
    const fastFailed: Record<string, AccountSyncState> = {
      "acc-1": makeSyncState({
        accountId: "acc-1",
        generation: 1,
        sequence: 4,
        phase: "failed",
      }),
    };
    expect(isManualSyncSessionSettled(session, fastFailed, t0 + 100)).toBe(true);
  });

  test("waits for an already-syncing account to leave syncing phase", () => {
    const t0 = NOW;
    const initial: Record<string, AccountSyncState> = {
      "acc-1": makeSyncState({
        accountId: "acc-1",
        generation: 1,
        sequence: 5,
        phase: "syncing",
      }),
    };
    const session = createManualSyncSession(["acc-1"], initial, t0);
    expect(isManualSyncSessionSettled(session, initial, t0 + 3_000)).toBe(false);

    const idle: Record<string, AccountSyncState> = {
      "acc-1": makeSyncState({
        accountId: "acc-1",
        generation: 1,
        sequence: 6,
        phase: "idle",
      }),
    };
    expect(isManualSyncSessionSettled(session, idle, t0 + 3_100)).toBe(true);
  });

  test("releases cleanly at start-grace deadline for unresponsive workers and at max-wait ceiling for stuck syncing", () => {
    const t0 = NOW;
    const idleStates: Record<string, AccountSyncState> = {
      "acc-1": makeSyncState({
        accountId: "acc-1",
        generation: 1,
        sequence: 1,
        phase: "idle",
      }),
    };
    const unresponsive = createManualSyncSession(["acc-1"], idleStates, t0);
    expect(
      isManualSyncSessionSettled(
        unresponsive,
        idleStates,
        t0 + MANUAL_SYNC_START_GRACE_MS - 1,
      ),
    ).toBe(false);
    expect(
      isManualSyncSessionSettled(
        unresponsive,
        idleStates,
        t0 + MANUAL_SYNC_START_GRACE_MS,
      ),
    ).toBe(true);

    const stuckSyncing: Record<string, AccountSyncState> = {
      "acc-1": makeSyncState({
        accountId: "acc-1",
        generation: 1,
        sequence: 2,
        phase: "syncing",
      }),
    };
    const stuckSession = createManualSyncSession(["acc-1"], stuckSyncing, t0);
    expect(
      isManualSyncSessionSettled(
        stuckSession,
        stuckSyncing,
        t0 + MANUAL_SYNC_MAX_WAIT_MS - 1,
      ),
    ).toBe(false);
    expect(
      isManualSyncSessionSettled(
        stuckSession,
        stuckSyncing,
        t0 + MANUAL_SYNC_MAX_WAIT_MS,
      ),
    ).toBe(true);
  });
});
