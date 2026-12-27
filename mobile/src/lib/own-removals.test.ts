import { describe, expect, test } from "bun:test";
import type { EmailSummary } from "@mailx/generated/accounts";

import {
  OWN_REMOVAL_TTL_MS,
  rememberUserRemovedIds,
  resolveReaderAfterSyncLoss,
  wasRemovedByUser,
} from "@/lib/own-removals";

function mockMsg(id: string): EmailSummary {
  return {
    id,
    accountId: "acc-1",
    folderId: "inbox",
    subject: `Subject ${id}`,
    from: { name: "Alice", address: "alice@example.com" },
    to: { addresses: [], total: 0 },
    preview: "",
    receivedAt: "2026-12-26T10:00:00.000Z",
    isRead: false,
    isStarred: false,
    hasAttachment: false,
    bodyState: "ready",
    previewState: "ready",
    offlineState: "offlineReady",
    pendingChanges: false,
    matchSnippet: null,
    localOnly: false,
    archived: false,
    senderGroup: null,
  };
}

describe("own-removals & PR #857 sync-loss resolution", () => {
  test("tracks user-initiated removals within TTL and expires afterwards", () => {
    const store = new Map<string, number>();
    const t0 = 1_000_000;
    rememberUserRemovedIds(store, ["m1", "m2"], t0);
    expect(wasRemovedByUser(store, "m1", t0 + 1_000)).toBe(true);
    expect(wasRemovedByUser(store, "m3", t0 + 1_000)).toBe(false);
    expect(
      wasRemovedByUser(store, "m1", t0 + OWN_REMOVAL_TTL_MS + 1),
    ).toBe(false);
  });

  test("switches to surviving neighbor and notifies on remote sync removal", () => {
    const m1 = mockMsg("m1");
    const m2 = mockMsg("m2");
    const res = resolveReaderAfterSyncLoss({
      activeId: "m2",
      activeMissing: true,
      previousThreadMessages: [m1, m2],
      latestThreadMessages: [m1],
      removedByUser: false,
    });
    expect(res).toEqual({
      action: "switch",
      nextId: "m1",
      notifyServerRemoved: true,
    });
  });

  test("closes quietly without server-removed toast when user removed the last message", () => {
    const m1 = mockMsg("m1");
    const res = resolveReaderAfterSyncLoss({
      activeId: "m1",
      activeMissing: true,
      previousThreadMessages: [m1],
      latestThreadMessages: [],
      removedByUser: true,
    });
    expect(res).toEqual({
      action: "close",
      notifyServerRemoved: false,
    });
  });
});
