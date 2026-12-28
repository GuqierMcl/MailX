import { describe, expect, test } from "bun:test";
import type { TFunction } from "i18next";

import type { OutboxItem } from "@mailx/generated/accounts";

import {
  classifyOutboxActions,
  filterVisibleOutboxItems,
  formatOutboxCopyError,
  formatOutboxErrorReason,
  formatOutboxRecipientsPreview,
  getOutboxHeldReason,
  isAttentionOutboxItem,
  needsAccountSettingsAttention,
} from "./outbox-helpers";

const mockT = ((key: string, opts?: { defaultValue?: string }) =>
  opts?.defaultValue ? `${key}:${opts.defaultValue}` : key) as unknown as TFunction;

function makeOutboxItem(overrides: Partial<OutboxItem> = {}): OutboxItem {
  return {
    id: "outbox-1",
    draftId: "draft-1",
    accountId: "acc-1",
    senderEmailAddress: "me@example.com",
    messageId: "<msg-1@example.com>",
    subject: "Hello",
    recipients: ["alice@example.com"],
    recipientCount: 1,
    state: "queued",
    notBefore: "2026-12-28T10:00:00Z",
    scheduledAt: null,
    dataStartedAt: null,
    attempts: 0,
    nextAttemptAt: null,
    firstQueuedAt: "2026-12-28T09:59:50Z",
    error: null,
    acceptedAt: null,
    serverReply: null,
    serverCopyMessageId: null,
    copyStatus: "notNeeded",
    copyError: null,
    resolution: null,
    supersededBy: null,
    createdAt: "2026-12-28T09:59:50Z",
    updatedAt: "2026-12-28T09:59:50Z",
    ...overrides,
  };
}

describe("filterVisibleOutboxItems", () => {
  test("hides stale failed attempts superseded by a newer non-failed attempt for the same draft", () => {
    const olderFailed = makeOutboxItem({
      id: "old-fail",
      draftId: "draft-a",
      state: "failed",
      createdAt: "2026-12-28T09:00:00Z",
    });
    const newerQueued = makeOutboxItem({
      id: "new-queue",
      draftId: "draft-a",
      state: "queued",
      createdAt: "2026-12-28T09:05:00Z",
    });
    const unrelatedFailed = makeOutboxItem({
      id: "other-fail",
      draftId: "draft-b",
      state: "failed",
      createdAt: "2026-12-28T08:00:00Z",
    });

    const visible = filterVisibleOutboxItems([
      olderFailed,
      newerQueued,
      unrelatedFailed,
    ]);
    expect(visible.map((item) => item.id)).toEqual(["new-queue", "other-fail"]);
  });

  test("keeps failed items when no newer non-failed attempt exists and filters by accountId", () => {
    const acc1 = makeOutboxItem({ id: "a1", accountId: "acc-1", state: "failed" });
    const acc2 = makeOutboxItem({ id: "a2", accountId: "acc-2", state: "unknown" });

    expect(filterVisibleOutboxItems([acc1, acc2], "acc-2").map((i) => i.id)).toEqual([
      "a2",
    ]);
  });
});

describe("classifyOutboxActions", () => {
  test("distinguishes scheduled send, retry-waiting, and held queued items", () => {
    const scheduled = classifyOutboxActions(
      makeOutboxItem({
        state: "queued",
        scheduledAt: "2026-12-29T09:00:00Z",
        nextAttemptAt: null,
      }),
    );
    expect(scheduled.isScheduled).toBe(true);
    expect(scheduled.canSendNow).toBe(true);
    expect(scheduled.canRetryNow).toBe(false);
    expect(scheduled.canCancelSchedule).toBe(true);
    expect(scheduled.canCancelAndEdit).toBe(true);
    expect(scheduled.canDelete).toBe(true);

    const retryBackoff = classifyOutboxActions(
      makeOutboxItem({
        state: "queued",
        attempts: 2,
        nextAttemptAt: "2026-12-28T10:15:00Z",
        error: { reason: "timeout", smtpCode: null, text: null, rejected: [] },
      }),
    );
    expect(retryBackoff.canRetryNow).toBe(true);
    expect(retryBackoff.canSendNow).toBe(false);
    expect(retryBackoff.isHeld).toBe(false);

    const held = classifyOutboxActions(
      makeOutboxItem({
        state: "queued",
        nextAttemptAt: null,
        error: {
          reason: "authorizationRequired",
          smtpCode: null,
          text: null,
          rejected: [],
        },
      }),
    );
    expect(held.isHeld).toBe(true);
    expect(held.canSendNow).toBe(false);
    expect(held.canRetryNow).toBe(false);
  });

  test("restricts unknown items to explicit resolution only (no delete or auto-retry)", () => {
    const unknownItem = makeOutboxItem({ state: "unknown" });
    const actions = classifyOutboxActions(unknownItem);
    expect(actions.canResolveUnknown).toBe(true);
    expect(actions.canDelete).toBe(false);
    expect(actions.canSendNow).toBe(false);
    expect(actions.canRetryNow).toBe(false);
    expect(isAttentionOutboxItem(unknownItem)).toBe(true);
  });

  test("exposes retrySentCopy only for accepted items with failed copyStatus", () => {
    const copyFailed = makeOutboxItem({
      state: "accepted",
      copyStatus: "failed",
      copyError: "folderUnavailable",
    });
    const actions = classifyOutboxActions(copyFailed);
    expect(actions.canRetrySentCopy).toBe(true);
    expect(actions.isAttention).toBe(true);
    expect(actions.canDelete).toBe(false);
  });
});

describe("error reason formatting and helpers", () => {
  test("maps known outbox error reasons without leaking unknown camelCase codes", () => {
    expect(
      formatOutboxErrorReason("authRejected", mockT).includes(
        "mail:outboxView.reasons.authRejected",
      ),
    ).toBe(true);
    expect(
      formatOutboxErrorReason("someFutureCode", mockT).includes(
        "mail:outboxView.reasons.unspecified",
      ),
    ).toBe(true);
    expect(
      formatOutboxErrorReason(null, mockT).includes(
        "mail:outboxView.reasons.unspecified",
      ),
    ).toBe(true);
  });

  test("maps known sent-copy error reasons and falls back to unknown", () => {
    expect(
      formatOutboxCopyError("folderUnavailable", mockT).includes(
        "mail:outboxView.copyReasons.folderUnavailable",
      ),
    ).toBe(true);
    expect(
      formatOutboxCopyError("unexpectedCode", mockT).includes(
        "mail:outboxView.copyReasons.unknown",
      ),
    ).toBe(true);
  });

  test("extracts held reason only for queued items held without nextAttemptAt", () => {
    const heldItem = makeOutboxItem({
      state: "queued",
      nextAttemptAt: null,
      error: {
        reason: "credentialMissing",
        smtpCode: null,
        text: null,
        rejected: [],
      },
    });
    expect(
      Boolean(
        getOutboxHeldReason(heldItem, mockT)?.includes(
          "mail:outboxView.reasons.credentialMissing",
        ),
      ),
    ).toBe(true);

    const retryingItem = makeOutboxItem({
      state: "queued",
      nextAttemptAt: "2026-12-28T10:15:00Z",
      error: { reason: "timeout", smtpCode: null, text: null, rejected: [] },
    });
    expect(getOutboxHeldReason(retryingItem, mockT)).toBeNull();
  });

  test("flags account-settings-actionable failure codes", () => {
    expect(needsAccountSettingsAttention("authRejected")).toBe(true);
    expect(needsAccountSettingsAttention("certificate")).toBe(true);
    expect(needsAccountSettingsAttention("timeout")).toBe(false);
  });

  test("formats recipient previews with overflow count", () => {
    expect(
      formatOutboxRecipientsPreview(
        { recipients: [], recipientCount: 0 },
        "(None)",
      ),
    ).toBe("(None)");
    expect(
      formatOutboxRecipientsPreview(
        { recipients: ["a@x.com", "b@x.com"], recipientCount: 5 },
        "(None)",
        (names, count) => `${names} (${count} total)`,
      ),
    ).toBe("a@x.com, b@x.com (5 total)");
  });
});
