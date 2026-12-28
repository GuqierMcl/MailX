import React from "react";
import {
  ActivityIndicator,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import type { Account, OutboxItem } from "@mailx/generated/accounts";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import { GlassButton } from "@/components/glass/GlassPrimitives";
import { formatBytes } from "@/lib/compose-helpers";
import { formatScheduledWakeTime } from "@/lib/date-groups";
import { mobileClient } from "@/lib/mobile-client";
import {
  classifyOutboxActions,
  formatOutboxCopyError,
  formatOutboxErrorReason,
  formatOutboxRecipientsPreview,
  getOutboxHeldReason,
  needsAccountSettingsAttention,
} from "@/lib/outbox-helpers";
import { useMailxTheme } from "@/theme/theme-context";

export interface OutboxDetailSheetProps {
  visible: boolean;
  item: OutboxItem | null;
  account?: Account;
  busy: boolean;
  onClose: () => void;
  onSendNow: (item: OutboxItem) => void;
  onRetryNow: (item: OutboxItem) => void;
  onCancelSchedule: (item: OutboxItem) => void;
  onCancelAndEdit: (item: OutboxItem) => void;
  onEditFailed: (item: OutboxItem) => void;
  onRetryFailed: (item: OutboxItem) => void;
  onRetrySentCopy: (item: OutboxItem) => void;
  onMarkUnknownSent: (item: OutboxItem) => void;
  onConfirmUnknownResend: (item: OutboxItem) => void;
  onDelete: (item: OutboxItem) => void;
  onOpenAccountSettings?: (accountId: string) => void;
}

function formatDateTime(iso: string, locale: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return iso;
  }
  try {
    return new Intl.DateTimeFormat(locale, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    }).format(date);
  } catch {
    return formatScheduledWakeTime(iso, locale, new Date());
  }
}

export function OutboxDetailSheet({
  visible,
  item,
  account,
  busy,
  onClose,
  onSendNow,
  onRetryNow,
  onCancelSchedule,
  onCancelAndEdit,
  onEditFailed,
  onRetryFailed,
  onRetrySentCopy,
  onMarkUnknownSent,
  onConfirmUnknownResend,
  onDelete,
  onOpenAccountSettings,
}: OutboxDetailSheetProps) {
  const { palette } = useMailxTheme();
  const { t, i18n } = useTranslation();
  const locale = i18n.language || "zh-CN";

  const previewDraftId =
    visible && item && item.state !== "accepted" ? item.draftId : null;
  const draftPreviewQuery = useQuery({
    queryKey: ["drafts", "outbox-preview", previewDraftId],
    queryFn: () => mobileClient.draftGet(previewDraftId!),
    enabled: Boolean(previewDraftId),
    retry: false,
  });

  const actions = item ? classifyOutboxActions(item) : null;
  const heldReason = item ? getOutboxHeldReason(item, t) : null;

  const statusLabel = (() => {
    if (!item || !actions) return "";
    if (item.state === "sending") {
      return t("mail:outboxView.stateSending", { defaultValue: "Sending" });
    }
    if (item.state === "failed") {
      return t("mail:outboxView.stateFailed", { defaultValue: "Failed" });
    }
    if (item.state === "unknown") {
      return t("mail:outboxView.stateUnknown", {
        defaultValue: "Needs Confirmation",
      });
    }
    if (actions.isCopyFailed) {
      return t("mail:outboxView.stateCopyFailed", {
        defaultValue: "Sent · Copy Failed",
      });
    }
    if (actions.isCopyPending) {
      return t("mail:outboxView.stateCopyPending", {
        defaultValue: "Sent · Saving Copy",
      });
    }
    if (actions.canRetryNow) {
      return t("mail:outboxView.stateRetryLater", {
        defaultValue: "Retrying later",
      });
    }
    if (actions.isScheduled && !heldReason) {
      return t("mail:outboxView.stateScheduledShort", {
        defaultValue: "Scheduled",
      });
    }
    return t("mail:outboxView.stateQueued", { defaultValue: "Queued" });
  })();

  const recipientsText = item
    ? formatOutboxRecipientsPreview(
        item,
        t("mail:draftsView.noRecipients", { defaultValue: "(No recipients)" }),
        (names, count) =>
          t("mail:outboxView.recipientsMore", {
            names,
            count,
            defaultValue: `${names} (${count} total)`,
          }),
      )
    : "";

  const nonInlineDraftAttachments =
    draftPreviewQuery.data?.attachments.filter((att) => !att.inline) ?? [];
  const totalDraftAttachmentSize =
    draftPreviewQuery.data?.attachments.reduce((sum, att) => sum + att.size, 0) ??
    0;
  const showAccountSettingsAction = Boolean(
    item &&
      onOpenAccountSettings &&
      (needsAccountSettingsAttention(item.error?.reason) ||
        needsAccountSettingsAttention(item.copyError)),
  );

  return (
    <BottomSheetModal
      visible={visible && item !== null}
      onClose={onClose}
      title={
        item?.subject.trim() ||
        t("mail:noSubject", { defaultValue: "(No subject)" })
      }
      subtitle={statusLabel}
      closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
    >
      {({ closeThen }) => {
        if (!item || !actions) return null;
        const errorReasonText = item.error
          ? formatOutboxErrorReason(item.error.reason, t)
          : null;
        const copyErrorText = actions.isCopyFailed
          ? formatOutboxCopyError(item.copyError, t)
          : null;

        return (
          <View style={styles.sheetRoot}>
            <ScrollView
              style={styles.scrollArea}
              contentContainerStyle={styles.scrollContent}
              showsVerticalScrollIndicator={false}
            >
              {/* Status / Diagnostics Callout */}
              {item.state === "unknown" ? (
                <View
                  style={[
                    styles.calloutBox,
                    {
                      backgroundColor: palette.destructiveBg,
                      borderColor: palette.controlDestructiveBorder,
                    },
                  ]}
                >
                  <View style={styles.calloutHeader}>
                    <Ionicons
                      name="alert-circle-outline"
                      size={18}
                      color={palette.destructive}
                    />
                    <Text
                      style={[
                        styles.calloutTitle,
                        { color: palette.destructive },
                      ]}
                    >
                      {t("mail:outboxView.unknownTitle", {
                        defaultValue:
                          "The server may have received this message",
                      })}
                    </Text>
                  </View>
                  <Text
                    style={[styles.calloutBody, { color: palette.text }]}
                  >
                    {t("mail:outboxView.unknownDescription", {
                      defaultValue:
                        "The connection dropped before the server returned a final reply. MailX cannot tell whether the message was sent and will not resend it automatically.",
                    })}
                  </Text>
                  <Text
                    style={[styles.calloutBody, { color: palette.textMuted }]}
                  >
                    {t("mail:outboxView.unknownInstructions", {
                      defaultValue:
                        "Check your Sent folder or ask the recipient first. Choose Mark as Sent if it arrived, or Resend only if you are sure it did not (reusing the same Message-ID).",
                    })}
                  </Text>
                </View>
              ) : item.state === "failed" ? (
                <View
                  style={[
                    styles.calloutBox,
                    {
                      backgroundColor: palette.destructiveBg,
                      borderColor: palette.controlDestructiveBorder,
                    },
                  ]}
                >
                  <View style={styles.calloutHeader}>
                    <Ionicons
                      name="close-circle-outline"
                      size={18}
                      color={palette.destructive}
                    />
                    <Text
                      style={[
                        styles.calloutTitle,
                        { color: palette.destructive },
                      ]}
                    >
                      {t("mail:outboxView.notSentTitle", {
                        defaultValue: "Message not sent",
                      })}
                    </Text>
                  </View>
                  {errorReasonText ? (
                    <Text
                      style={[styles.calloutBody, { color: palette.text }]}
                    >
                      {errorReasonText}
                    </Text>
                  ) : null}
                  {item.error?.text && item.error.reason !== "unknown" ? (
                    <Text
                      selectable
                      style={[
                        styles.calloutMono,
                        {
                          color: palette.textMuted,
                          backgroundColor: palette.surface,
                        },
                      ]}
                    >
                      {t("mail:outboxView.serverReply", {
                        code: item.error.smtpCode
                          ? ` (${item.error.smtpCode})`
                          : "",
                        text: item.error.text,
                        defaultValue: `Server reply${
                          item.error.smtpCode ? ` (${item.error.smtpCode})` : ""
                        }: ${item.error.text}`,
                      })}
                    </Text>
                  ) : null}
                  {item.error && item.error.rejected.length > 0 ? (
                    <View style={styles.rejectedSection}>
                      <Text
                        style={[
                          styles.rejectedHeading,
                          { color: palette.destructive },
                        ]}
                      >
                        {t("mail:outboxView.rejectedRecipients", {
                          defaultValue: "Rejected recipients",
                        })}
                      </Text>
                      {item.error.rejected.map((entry) => (
                        <View
                          key={`${entry.address}:${entry.code}`}
                          style={[
                            styles.rejectedRow,
                            { backgroundColor: palette.surface },
                          ]}
                        >
                          <Text
                            selectable
                            style={[
                              styles.rejectedAddr,
                              { color: palette.text },
                            ]}
                          >
                            {entry.address}
                          </Text>
                          <Text
                            selectable
                            style={[
                              styles.rejectedDetail,
                              { color: palette.textMuted },
                            ]}
                          >
                            ({entry.code}) {entry.text}
                          </Text>
                        </View>
                      ))}
                    </View>
                  ) : null}
                </View>
              ) : actions.isCopyFailed ? (
                <View
                  style={[
                    styles.calloutBox,
                    {
                      backgroundColor: palette.destructiveBg,
                      borderColor: palette.controlDestructiveBorder,
                    },
                  ]}
                >
                  <View style={styles.calloutHeader}>
                    <Ionicons
                      name="warning-outline"
                      size={18}
                      color={palette.destructive}
                    />
                    <Text
                      style={[
                        styles.calloutTitle,
                        { color: palette.destructive },
                      ]}
                    >
                      {t("mail:outboxView.stateCopyFailed", {
                        defaultValue: "Sent · Copy Failed",
                      })}
                    </Text>
                  </View>
                  {copyErrorText ? (
                    <Text
                      style={[styles.calloutBody, { color: palette.text }]}
                    >
                      {copyErrorText}
                    </Text>
                  ) : null}
                </View>
              ) : item.state === "queued" ? (
                <View
                  style={[
                    styles.calloutBox,
                    {
                      backgroundColor: heldReason
                        ? palette.warningBg
                        : palette.surfaceMuted,
                      borderColor: palette.cardBorder,
                    },
                  ]}
                >
                  <View style={styles.calloutHeader}>
                    <Ionicons
                      name={
                        heldReason
                          ? "pause-circle-outline"
                          : actions.isScheduled
                            ? "time-outline"
                            : "hourglass-outline"
                      }
                      size={18}
                      color={
                        heldReason
                          ? palette.warning
                          : actions.isScheduled
                            ? palette.snoozeOrange
                            : palette.primary
                      }
                    />
                    <Text
                      style={[
                        styles.calloutTitle,
                        {
                          color: heldReason
                            ? palette.warning
                            : palette.text,
                        },
                      ]}
                    >
                      {actions.canRetryNow
                        ? t("mail:outboxView.retryLaterTitle", {
                            defaultValue: "Will retry automatically",
                          })
                        : heldReason
                          ? t("mail:outboxView.heldTitle", {
                              defaultValue: "Waiting for attention",
                            })
                          : actions.isScheduled
                            ? t("mail:outboxView.scheduledTitle", {
                                defaultValue: "Scheduled send",
                              })
                            : t("mail:outboxView.stateQueued", {
                                defaultValue: "Queued",
                              })}
                    </Text>
                  </View>
                  <Text style={[styles.calloutBody, { color: palette.textMuted }]}>
                    {actions.canRetryNow && item.nextAttemptAt
                      ? t("mail:outboxView.nextRetryDetail", {
                          reason: errorReasonText ? `${errorReasonText}. ` : "",
                          time: formatDateTime(item.nextAttemptAt, locale),
                          defaultValue: `${
                            errorReasonText ? `${errorReasonText}. ` : ""
                          }Next attempt: ${formatDateTime(item.nextAttemptAt, locale)}.`,
                        })
                      : heldReason
                        ? heldReason
                        : actions.isScheduled && item.scheduledAt
                          ? t("mail:outboxView.scheduledDetail", {
                              time: formatDateTime(item.scheduledAt, locale),
                              defaultValue: `Will send automatically at ${formatDateTime(
                                item.scheduledAt,
                                locale,
                              )}.`,
                            })
                          : t("mail:outboxView.queuedDetail", {
                              time: formatDateTime(item.notBefore, locale),
                              defaultValue: `Scheduled to send at ${formatDateTime(
                                item.notBefore,
                                locale,
                              )}.`,
                            })}
                  </Text>
                </View>
              ) : item.state === "sending" ? (
                <View
                  style={[
                    styles.calloutBox,
                    {
                      backgroundColor: palette.surfaceMuted,
                      borderColor: palette.cardBorder,
                    },
                  ]}
                >
                  <View style={styles.calloutHeader}>
                    <ActivityIndicator size="small" color={palette.primary} />
                    <Text style={[styles.calloutTitle, { color: palette.text }]}>
                      {t("mail:outboxView.sendingDetail", {
                        defaultValue:
                          "Connecting to the sending server… This step cannot be undone.",
                      })}
                    </Text>
                  </View>
                </View>
              ) : null}

              {/* Metadata Group */}
              <View
                style={[
                  styles.metaGroup,
                  {
                    backgroundColor: palette.surfaceMuted,
                    borderColor: palette.cardBorder,
                  },
                ]}
              >
                <View style={styles.metaRow}>
                  <Text
                    style={[styles.metaLabel, { color: palette.textSubtle }]}
                  >
                    {t("mail:outboxView.fromLabel", { defaultValue: "From" })}
                  </Text>
                  <Text
                    selectable
                    style={[styles.metaValue, { color: palette.text }]}
                  >
                    {account
                      ? `${account.displayName} (${item.senderEmailAddress})`
                      : item.senderEmailAddress}
                  </Text>
                </View>
                <View
                  style={[
                    styles.metaDivider,
                    { backgroundColor: palette.listDivider },
                  ]}
                />
                <View style={styles.metaRow}>
                  <Text
                    style={[styles.metaLabel, { color: palette.textSubtle }]}
                  >
                    {t("mail:outboxView.toLabel", { defaultValue: "To" })}
                  </Text>
                  <Text
                    selectable
                    style={[styles.metaValue, { color: palette.text }]}
                  >
                    {recipientsText}
                  </Text>
                </View>
                <View
                  style={[
                    styles.metaDivider,
                    { backgroundColor: palette.listDivider },
                  ]}
                />
                <View style={styles.metaRow}>
                  <Text
                    style={[styles.metaLabel, { color: palette.textSubtle }]}
                  >
                    {t("mail:outboxView.queuedAtLabel", {
                      defaultValue: "Queued",
                    })}
                  </Text>
                  <Text style={[styles.metaValue, { color: palette.text }]}>
                    {formatDateTime(item.firstQueuedAt, locale)}
                  </Text>
                </View>
                {item.scheduledAt ? (
                  <>
                    <View
                      style={[
                        styles.metaDivider,
                        { backgroundColor: palette.listDivider },
                      ]}
                    />
                    <View style={styles.metaRow}>
                      <Text
                        style={[
                          styles.metaLabel,
                          { color: palette.textSubtle },
                        ]}
                      >
                        {t("mail:outboxView.scheduledAtLabel", {
                          defaultValue: "Scheduled",
                        })}
                      </Text>
                      <Text
                        style={[
                          styles.metaValue,
                          { color: palette.snoozeOrange },
                        ]}
                      >
                        {formatDateTime(item.scheduledAt, locale)}
                      </Text>
                    </View>
                  </>
                ) : null}
                {item.attempts > 0 ? (
                  <>
                    <View
                      style={[
                        styles.metaDivider,
                        { backgroundColor: palette.listDivider },
                      ]}
                    />
                    <View style={styles.metaRow}>
                      <Text
                        style={[
                          styles.metaLabel,
                          { color: palette.textSubtle },
                        ]}
                      >
                        {t("mail:outboxView.attemptsLabel", {
                          defaultValue: "Attempts",
                        })}
                      </Text>
                      <Text style={[styles.metaValue, { color: palette.text }]}>
                        {item.attempts}
                      </Text>
                    </View>
                  </>
                ) : null}
              </View>

              {/* Draft Preview Snippet */}
              {draftPreviewQuery.data ? (
                <View
                  style={[
                    styles.previewBox,
                    {
                      backgroundColor: palette.surfaceMuted,
                      borderColor: palette.cardBorder,
                    },
                  ]}
                >
                  <Text
                    style={[
                      styles.previewText,
                      {
                        color: draftPreviewQuery.data.bodyText.trim()
                          ? palette.text
                          : palette.textSubtle,
                      },
                    ]}
                    numberOfLines={5}
                  >
                    {draftPreviewQuery.data.bodyText.trim() ||
                      t("mail:outboxView.emptyBody", {
                        defaultValue: "(Empty message body)",
                      })}
                  </Text>
                  {nonInlineDraftAttachments.length > 0 ? (
                    <View style={styles.previewAttachmentRow}>
                      <Ionicons
                        name="attach-outline"
                        size={14}
                        color={palette.textMuted}
                      />
                      <Text
                        style={[
                          styles.previewAttachmentText,
                          { color: palette.textMuted },
                        ]}
                      >
                        {t("mail:outboxView.attachmentSummary", {
                          count: nonInlineDraftAttachments.length,
                          size: formatBytes(totalDraftAttachmentSize),
                          defaultValue: `${nonInlineDraftAttachments.length} attachment(s) · ${formatBytes(totalDraftAttachmentSize)}`,
                        })}
                      </Text>
                    </View>
                  ) : null}
                </View>
              ) : null}
            </ScrollView>

            {/* Footer Actions */}
            <View style={styles.actionsWrap}>
              {showAccountSettingsAction ? (
                <GlassButton
                  disabled={busy}
                  onPress={() =>
                    closeThen(() => onOpenAccountSettings?.(item.accountId))
                  }
                  label={t("mail:outboxView.checkAccountSettings", {
                    defaultValue: "Check account settings",
                  })}
                  accessibilityLabel={t(
                    "mail:outboxView.checkAccountSettings",
                    { defaultValue: "Check account settings" },
                  )}
                />
              ) : null}

              {actions.canRetryNow ? (
                <GlassButton
                  variant="primary"
                  disabled={busy}
                  onPress={() => closeThen(() => onRetryNow(item))}
                  label={t("mail:outboxView.retryNow", {
                    defaultValue: "Retry now",
                  })}
                  accessibilityLabel={t("mail:outboxView.retryNow", {
                    defaultValue: "Retry now",
                  })}
                />
              ) : null}

              {actions.canSendNow ? (
                <GlassButton
                  variant="primary"
                  disabled={busy}
                  onPress={() => closeThen(() => onSendNow(item))}
                  label={t("mail:outboxView.sendNow", {
                    defaultValue: "Send now",
                  })}
                  accessibilityLabel={t("mail:outboxView.sendNow", {
                    defaultValue: "Send now",
                  })}
                />
              ) : null}

              {actions.canCancelAndEdit ? (
                <GlassButton
                  disabled={busy}
                  onPress={() => closeThen(() => onCancelAndEdit(item))}
                  label={t("mail:outboxView.cancelAndEdit", {
                    defaultValue: "Cancel & Edit",
                  })}
                  accessibilityLabel={t("mail:outboxView.cancelAndEdit", {
                    defaultValue: "Cancel & Edit",
                  })}
                />
              ) : null}

              {actions.canCancelSchedule ? (
                <GlassButton
                  disabled={busy}
                  onPress={() => closeThen(() => onCancelSchedule(item))}
                  label={t("mail:outboxView.cancelSchedule", {
                    defaultValue: "Cancel schedule",
                  })}
                  accessibilityLabel={t("mail:outboxView.cancelSchedule", {
                    defaultValue: "Cancel schedule",
                  })}
                />
              ) : null}

              {actions.canEditFailed ? (
                <GlassButton
                  variant="primary"
                  disabled={busy}
                  onPress={() => closeThen(() => onEditFailed(item))}
                  label={t("mail:outboxView.editAndResend", {
                    defaultValue: "Edit & Resend",
                  })}
                  accessibilityLabel={t("mail:outboxView.editAndResend", {
                    defaultValue: "Edit & Resend",
                  })}
                />
              ) : null}

              {actions.canRetryFailed ? (
                <GlassButton
                  disabled={busy}
                  onPress={() => closeThen(() => onRetryFailed(item))}
                  label={t("common:retry", { defaultValue: "Retry" })}
                  accessibilityLabel={t("common:retry", {
                    defaultValue: "Retry",
                  })}
                />
              ) : null}

              {actions.canRetrySentCopy ? (
                <GlassButton
                  variant="primary"
                  disabled={busy}
                  onPress={() => closeThen(() => onRetrySentCopy(item))}
                  label={t("mail:outboxView.retryCopy", {
                    defaultValue: "Retry Sent copy",
                  })}
                  accessibilityLabel={t("mail:outboxView.retryCopy", {
                    defaultValue: "Retry Sent copy",
                  })}
                />
              ) : null}

              {actions.canResolveUnknown ? (
                <>
                  <GlassButton
                    variant="primary"
                    disabled={busy}
                    onPress={() => closeThen(() => onMarkUnknownSent(item))}
                    label={t("mail:outboxView.markSent", {
                      defaultValue: "Mark as Sent",
                    })}
                    accessibilityLabel={t("mail:outboxView.markSent", {
                      defaultValue: "Mark as Sent",
                    })}
                  />
                  <GlassButton
                    destructive
                    disabled={busy}
                    onPress={() =>
                      closeThen(() => onConfirmUnknownResend(item))
                    }
                    label={t("mail:outboxView.resendConfirmButton", {
                      defaultValue: "Confirm not sent & Resend",
                    })}
                    accessibilityLabel={t(
                      "mail:outboxView.resendConfirmButton",
                      { defaultValue: "Confirm not sent & Resend" },
                    )}
                  />
                </>
              ) : null}

              {actions.canDelete ? (
                <GlassButton
                  destructive
                  disabled={busy}
                  onPress={() => closeThen(() => onDelete(item))}
                  label={t("mail:actions.delete", { defaultValue: "Delete" })}
                  accessibilityLabel={t("mail:actions.delete", {
                    defaultValue: "Delete",
                  })}
                />
              ) : null}
            </View>
          </View>
        );
      }}
    </BottomSheetModal>
  );
}

const styles = StyleSheet.create({
  sheetRoot: {
    paddingHorizontal: 16,
    paddingBottom: 12,
    gap: 12,
  },
  scrollArea: {
    maxHeight: 380,
  },
  scrollContent: {
    gap: 12,
    paddingBottom: 4,
  },
  calloutBox: {
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 12,
    gap: 6,
  },
  calloutHeader: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  calloutTitle: {
    flex: 1,
    fontSize: 14,
    fontWeight: "600",
    lineHeight: 20,
  },
  calloutBody: {
    fontSize: 13.5,
    lineHeight: 19,
  },
  calloutMono: {
    fontSize: 12.5,
    lineHeight: 18,
    paddingHorizontal: 10,
    paddingVertical: 8,
    borderRadius: 10,
  },
  rejectedSection: {
    marginTop: 4,
    gap: 6,
  },
  rejectedHeading: {
    fontSize: 12.5,
    fontWeight: "600",
  },
  rejectedRow: {
    borderRadius: 10,
    paddingHorizontal: 10,
    paddingVertical: 7,
    gap: 2,
  },
  rejectedAddr: {
    fontSize: 13,
    fontWeight: "600",
  },
  rejectedDetail: {
    fontSize: 12,
    lineHeight: 17,
  },
  metaGroup: {
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 12,
    paddingVertical: 4,
  },
  metaRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    justifyContent: "space-between",
    paddingVertical: 9,
    gap: 12,
  },
  metaLabel: {
    fontSize: 13,
    minWidth: 68,
  },
  metaValue: {
    flex: 1,
    fontSize: 13.5,
    textAlign: "right",
    lineHeight: 19,
  },
  metaDivider: {
    height: StyleSheet.hairlineWidth,
  },
  previewBox: {
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 12,
    gap: 8,
  },
  previewText: {
    fontSize: 13.5,
    lineHeight: 19.5,
  },
  previewAttachmentRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  previewAttachmentText: {
    fontSize: 12.5,
  },
  actionsWrap: {
    gap: 8,
    paddingTop: 2,
  },
});
