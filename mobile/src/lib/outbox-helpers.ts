import type { TFunction } from "i18next";

import type { OutboxItem } from "@mailx/generated/accounts";

export interface OutboxActionCapabilities {
  isScheduled: boolean;
  isHeld: boolean;
  isCopyFailed: boolean;
  isCopyPending: boolean;
  isAttention: boolean;
  canRetryNow: boolean;
  canSendNow: boolean;
  canCancelSchedule: boolean;
  canCancelAndEdit: boolean;
  canEditFailed: boolean;
  canRetryFailed: boolean;
  canDelete: boolean;
  canRetrySentCopy: boolean;
  canResolveUnknown: boolean;
}

const KNOWN_OUTBOX_ERROR_REASONS = new Set([
  "connect",
  "proxy",
  "timeout",
  "network",
  "protocol",
  "server",
  "tlsVerification",
  "certificate",
  "tlsUnavailable",
  "authorizationRequired",
  "authorizationUnavailable",
  "authUnavailable",
  "authRejected",
  "signInRequired",
  "providerPolicy",
  "messageTooLarge",
  "senderRejected",
  "sentFolderUnavailable",
  "snapshotMissing",
  "credentialUntrusted",
  "credentialMissing",
  "secretStore",
  "account",
  "dataMarkFailed",
  "invalidMessage",
  "recipientsRejected",
  "rejectedAfterData",
  "retryExhausted",
  "accountChanged",
  "unknown",
]);

const KNOWN_COPY_ERROR_REASONS = new Set([
  "noFolder",
  "folderUnavailable",
  "sourceChanged",
  "connectionChanged",
  "credentialMissing",
  "credentialUntrusted",
  "authentication",
  "certificate",
  "tlsVerification",
  "network",
  "proxy",
  "timeout",
  "serverRejected",
  "protocol",
  "messageTooLarge",
  "snapshotMissing",
  "storageUnavailable",
  "unknown",
]);

const ACCOUNT_SETTINGS_ERROR_REASONS = new Set([
  "authRejected",
  "credentialUntrusted",
  "credentialMissing",
  "certificate",
  "tlsVerification",
  "authorizationRequired",
  "signInRequired",
  "providerPolicy",
  "senderRejected",
  "authentication",
]);

/**
 * Matches desktop `visibleOutbox` deduplication: hides a failed outbox attempt
 * once the user has already re-queued or sent a newer attempt for the same draft.
 */
export function filterVisibleOutboxItems(
  items: OutboxItem[],
  accountId?: string | null,
): OutboxItem[] {
  const deduped = items.filter((item) => {
    if (item.state !== "failed" || !item.draftId) {
      return true;
    }
    return !items.some(
      (other) =>
        other.id !== item.id &&
        other.draftId === item.draftId &&
        other.state !== "failed" &&
        other.createdAt >= item.createdAt,
    );
  });
  if (!accountId) {
    return deduped;
  }
  return deduped.filter((item) => item.accountId === accountId);
}

export function isAttentionOutboxItem(item: OutboxItem): boolean {
  return (
    item.state === "failed" ||
    item.state === "unknown" ||
    (item.state === "accepted" && item.copyStatus === "failed")
  );
}

export function classifyOutboxActions(
  item: OutboxItem,
): OutboxActionCapabilities {
  const isScheduled = item.state === "queued" && item.scheduledAt !== null;
  const canRetryNow = item.state === "queued" && item.nextAttemptAt !== null;
  const isHeld =
    item.state === "queued" &&
    item.nextAttemptAt === null &&
    item.error !== null;
  const isCopyFailed =
    item.state === "accepted" && item.copyStatus === "failed";
  const isCopyPending =
    item.state === "accepted" && item.copyStatus === "pending";
  const isAttention = isAttentionOutboxItem(item);

  return {
    isScheduled,
    isHeld,
    isCopyFailed,
    isCopyPending,
    isAttention,
    canRetryNow,
    canSendNow: item.state === "queued" && !canRetryNow && !isHeld,
    canCancelSchedule: isScheduled,
    canCancelAndEdit: item.state === "queued" && Boolean(item.draftId),
    canEditFailed: item.state === "failed" && Boolean(item.draftId),
    canRetryFailed: item.state === "failed" && Boolean(item.draftId),
    canDelete: item.state === "queued" || item.state === "failed",
    canRetrySentCopy: isCopyFailed,
    canResolveUnknown: item.state === "unknown",
  };
}

export function formatOutboxErrorReason(
  reason: string | null | undefined,
  t: TFunction,
): string {
  if (!reason || !KNOWN_OUTBOX_ERROR_REASONS.has(reason)) {
    return t("mail:outboxView.reasons.unspecified", {
      defaultValue: "Send failed",
    });
  }
  return t(`mail:outboxView.reasons.${reason}`, {
    defaultValue: t("mail:outboxView.reasons.unspecified", {
      defaultValue: "Send failed",
    }),
  });
}

export function formatOutboxCopyError(
  reason: string | null | undefined,
  t: TFunction,
): string {
  const key =
    reason && KNOWN_COPY_ERROR_REASONS.has(reason) ? reason : "unknown";
  return t(`mail:outboxView.copyReasons.${key}`, {
    defaultValue: t("mail:outboxView.copyReasons.unknown", {
      defaultValue: "Could not save a copy to the Sent folder.",
    }),
  });
}

export function getOutboxHeldReason(
  item: OutboxItem,
  t: TFunction,
): string | null {
  if (item.state !== "queued" || item.nextAttemptAt !== null || !item.error) {
    return null;
  }
  return formatOutboxErrorReason(item.error.reason, t);
}

export function needsAccountSettingsAttention(
  reason: string | null | undefined,
): boolean {
  return Boolean(reason && ACCOUNT_SETTINGS_ERROR_REASONS.has(reason));
}

export function formatOutboxRecipientsPreview(
  item: Pick<OutboxItem, "recipients" | "recipientCount">,
  emptyFallback: string,
  moreFormatter?: (names: string, count: number) => string,
): string {
  if (item.recipients.length === 0) {
    return emptyFallback;
  }
  const names = item.recipients.join(", ");
  if (item.recipientCount > item.recipients.length) {
    return moreFormatter
      ? moreFormatter(names, item.recipientCount)
      : `${names} (+${item.recipientCount - item.recipients.length})`;
  }
  return names;
}
