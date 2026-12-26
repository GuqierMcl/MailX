import { describe, expect, test } from "bun:test";

import type { EmailSummary } from "@mailx/generated/accounts";

import {
  buildMobileThreadStream,
  clearMobileBodyHeightCacheForTest,
  createMobileHeightGuard,
  ensureMobileCardExpanded,
  getCachedMobileBodyHeight,
  getDistinctCardSubject,
  initialMobileExpandedOrder,
  makeBodyHeightCacheKey,
  MAX_MOBILE_EXPANDED_CARDS,
  neighborMessageAfterRemoval,
  normalizeSubjectForComparison,
  orderThreadMessages,
  resolveInitialActiveMessageId,
  setCachedMobileBodyHeight,
  toggleMobileExpandedCard,
} from "./conversation-state";

function makeMsg(id: string, isRead: boolean): EmailSummary {
  return {
    id,
    accountId: "acc-1",
    folderId: "fld-1",
    subject: `Subject ${id}`,
    from: { name: `Sender ${id}`, address: `${id}@example.com` },
    to: { addresses: [], total: 0 },
    receivedAt: "2026-12-20T10:00:00Z",
    isRead,
    isStarred: false,
    hasAttachment: false,
    bodyState: "ready",
    offlineState: "offlineReady",
    preview: `Preview ${id}`,
    previewState: "ready",
    pendingChanges: false,
    localOnly: false,
    archived: false,
  } as unknown as EmailSummary;
}

describe("conversation-state", () => {
  test("expands unread messages plus anchor bounded to MAX_MOBILE_EXPANDED_CARDS", () => {
    const messages = [
      makeMsg("m1", true),
      makeMsg("m2", false),
      makeMsg("m3", false),
      makeMsg("m4", false),
      makeMsg("m5", false),
      makeMsg("m6", true),
    ];

    const expanded = initialMobileExpandedOrder(messages, "m6", true);
    expect(expanded.length).toBe(MAX_MOBILE_EXPANDED_CARDS);
    // Keeps newest 3 unread + anchor last
    expect(expanded).toEqual(["m3", "m4", "m5", "m6"]);

    // All read -> only anchor expanded under unreadAndLatest
    const readMsgs = [makeMsg("a", true), makeMsg("b", true), makeMsg("c", true)];
    expect(initialMobileExpandedOrder(readMsgs, "b", true)).toEqual(["b"]);

    // threadExpand="all" expands all cards in a short thread (<= MAX_MOBILE_EXPANDED_CARDS)
    // keeping anchor last so it is least-evictable
    expect(
      initialMobileExpandedOrder(readMsgs, "b", true, MAX_MOBILE_EXPANDED_CARDS, "all"),
    ).toEqual(["a", "c", "b"]);

    // threadExpand="all" on a long thread caps at MAX_MOBILE_EXPANDED_CARDS while preserving unread + anchor
    const longMsgs = [
      makeMsg("m1", true),
      makeMsg("m2", false),
      makeMsg("m3", true),
      makeMsg("m4", true),
      makeMsg("m5", true),
      makeMsg("m6", true),
    ];
    expect(
      initialMobileExpandedOrder(longMsgs, "m6", true, MAX_MOBILE_EXPANDED_CARDS, "all"),
    ).toEqual(["m2", "m4", "m5", "m6"]);
  });

  test("toggleMobileExpandedCard collapses open card and evicts oldest beyond cap", () => {
    const base = ["m1", "m2", "m3", "m4"];
    expect(toggleMobileExpandedCard(base, "m2", 4)).toEqual(["m1", "m3", "m4"]);
    expect(toggleMobileExpandedCard(base, "m5", 4)).toEqual([
      "m2",
      "m3",
      "m4",
      "m5",
    ]);
    expect(ensureMobileCardExpanded(base, "m2", 4)).toEqual([
      "m1",
      "m3",
      "m4",
      "m2",
    ]);
  });

  test("folds contiguous collapsed middle runs of >= 3 and reveals when requested", () => {
    const messages = [
      makeMsg("m1", true),
      makeMsg("m2", true),
      makeMsg("m3", true),
      makeMsg("m4", true),
      makeMsg("m5", true),
      makeMsg("m6", true),
      makeMsg("m7", true),
    ];
    // Only last message expanded -> m1 kept, m2..m5 folded (4 msgs), m6 neighbor kept, m7 expanded
    const stream = buildMobileThreadStream(messages, new Set(["m7"]), false, true);
    expect(stream.map((item) => item.kind)).toEqual([
      "message",
      "hidden",
      "message",
      "message",
    ]);
    const hidden = stream[1];
    expect(hidden?.kind).toBe("hidden");
    if (hidden?.kind === "hidden") {
      expect(hidden.messages.map((m) => m.id)).toEqual(["m2", "m3", "m4", "m5"]);
    }

    const revealed = buildMobileThreadStream(messages, new Set(["m7"]), true, true);
    expect(revealed.length).toBe(7);
  });

  test("orders messages and picks active & neighbor fallback cleanly", () => {
    const messages = [makeMsg("m1", true), makeMsg("m2", false), makeMsg("m3", true)];
    expect(orderThreadMessages(messages, "newestFirst").map((m) => m.id)).toEqual([
      "m3",
      "m2",
      "m1",
    ]);
    expect(
      resolveInitialActiveMessageId(messages, new Set(["m2", "m3"]), "m3"),
    ).toBe("m2");
    expect(neighborMessageAfterRemoval(messages, "m2", "oldestFirst")?.id).toBe(
      "m3",
    );
    expect(neighborMessageAfterRemoval(messages, "m3", "oldestFirst")?.id).toBe(
      "m2",
    );
  });

  test("normalizes reply/forward subject prefixes cleanly", () => {
    expect(normalizeSubjectForComparison("Re: 回复： Q4 Plan")).toBe("q4 plan");
    expect(getDistinctCardSubject("Re: Q4 Plan", "Q4 Plan")).toBeNull();
    expect(getDistinctCardSubject("Fwd: Budget Addendum", "Q4 Plan")).toBe(
      "Fwd: Budget Addendum",
    );
  });

  test("caches and retrieves normalized body heights", () => {
    clearMobileBodyHeightCacheForTest();
    const key = makeBodyHeightCacheKey("mail-1", false, false);
    expect(getCachedMobileBodyHeight(key)).toBeNull();
    setCachedMobileBodyHeight(key, 428.2);
    expect(getCachedMobileBodyHeight(key)).toBe(429);
    setCachedMobileBodyHeight(key, 12);
    expect(getCachedMobileBodyHeight(key)).toBe(36);
  });

  test("height guard allows grow and shrink, locks A<->B oscillation and rapid runaway drift", () => {
    let clock = 1000;
    const guard = createMobileHeightGuard(() => clock);

    // Grow and shrink both accepted; <=1px jitter rejected
    expect(guard.accept(420)).toEqual({ accept: true, height: 420, locked: false });
    expect(guard.accept(421)).toEqual({ accept: false });
    expect(guard.accept(260)).toEqual({ accept: true, height: 260, locked: false });

    // A <-> B oscillation over 3 cycles locks at max(A, B)
    guard.reset();
    for (const h of [300, 340, 300, 340, 300]) {
      clock += 20;
      const res = guard.accept(h);
      expect(res.accept).toBe(true);
      if (res.accept) expect(res.locked).toBe(false);
    }
    clock += 20;
    expect(guard.accept(340)).toEqual({ accept: true, height: 340, locked: true });
    expect(guard.isLocked()).toBe(true);
    expect(guard.accept(500)).toEqual({ accept: false });

    // Container width change unlocks measurement
    guard.noteWidthChange();
    expect(guard.isLocked()).toBe(false);
    expect(guard.accept(500)).toEqual({ accept: true, height: 500, locked: false });

    // Rapid constant-step drift within 2000ms locks on 8th sample
    guard.reset();
    clock = 5000;
    for (let i = 0; i < 7; i += 1) {
      clock += 50;
      const res = guard.accept(100 + i * 20);
      expect(res.accept).toBe(true);
      if (res.accept) expect(res.locked).toBe(false);
    }
    clock += 50;
    expect(guard.accept(240)).toEqual({ accept: true, height: 240, locked: true });
    expect(guard.isLocked()).toBe(true);
  });
});
