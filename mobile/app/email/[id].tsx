import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Stack, useLocalSearchParams, useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  AttachmentSummary,
  Folder,
  MailAddress,
} from "@mailx/generated/accounts";

import {
  AnimatedChevron,
  AnimatedCollapsible,
} from "@/components/AnimatedCollapsible";
import { BottomSheetModal } from "@/components/BottomSheetModal";
import { FailureBoundary } from "@/components/FailureBoundary";
import {
  GlassButton,
  GlassDockAction,
  GlassDockCapsule,
} from "@/components/glass/GlassPrimitives";
import { MoveFolderModal } from "@/features/mail/MoveFolderModal";
import { OtpBanner } from "@/features/mail/OtpBanner";
import { UndoToast } from "@/features/mail/UndoToast";
import {
  classifyAttachmentKind,
  formatMiddleEllipsisFilename,
  getAttachmentVisuals,
  getAvatarInitial,
  getTintedAvatarColors,
} from "@/lib/avatar";
import { formatBytes } from "@/lib/date-groups";
import { formatMobileError } from "@/lib/errors";
import {
  bodyOriginPrefixForPlatform,
  MailxApiError,
  mobileClient,
  type PreparedMobileBody,
} from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";
import { MailxBodyView } from "../../modules/mailx-core-bridge";

function formatAddress(addr: MailAddress): string {
  return addr.name?.trim() ? `${addr.name.trim()} <${addr.address}>` : addr.address;
}

export default function EmailReaderScreen() {
  const { id: rawId } = useLocalSearchParams<{ id: string }>();
  const initialId = rawId ? decodeURIComponent(rawId) : "";
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t, i18n } = useTranslation();
  const { palette, mailBodyDark } = useMailxTheme();
  const { accounts, settings, showToast } = useMailxApp();
  const queryClient = useQueryClient();

  const [activeEmailId, setActiveEmailId] = useState(initialId);
  const [headerExpanded, setHeaderExpanded] = useState(false);
  const [loadRemoteImages, setLoadRemoteImages] = useState(false);
  const [prepared, setPrepared] = useState<PreparedMobileBody | null>(null);
  const [bodyBusy, setBodyBusy] = useState(false);
  const [bodyError, setBodyError] = useState<string | null>(null);
  const [bodyRetryNonce, setBodyRetryNonce] = useState(0);
  const [attachmentBusyId, setAttachmentBusyId] = useState<string | null>(null);
  const [moreModalVisible, setMoreModalVisible] = useState(false);
  const [moveModalVisible, setMoveModalVisible] = useState(false);

  const activeTokenRef = useRef<string | null>(null);
  const autoMarkedIdRef = useRef<string | null>(null);

  useEffect(() => {
    setActiveEmailId(initialId);
  }, [initialId]);

  useEffect(() => {
    setHeaderExpanded(false);
  }, [activeEmailId]);

  const detailQuery = useQuery({
    queryKey: ["emailDetail", activeEmailId],
    queryFn: () => mobileClient.emailGet(activeEmailId),
    enabled: Boolean(activeEmailId),
  });

  const conversationQuery = useQuery({
    queryKey: ["conversation", activeEmailId],
    queryFn: () => mobileClient.mailConversation(activeEmailId),
    enabled: Boolean(activeEmailId),
  });

  const detail = detailQuery.data ?? null;
  const summary = detail?.summary ?? null;

  // Auto-mark read once per opened message so manual "Mark unread" sticks
  const autoMarkAsRead = settings?.settings.mail.autoMarkAsRead ?? true;
  useEffect(() => {
    if (!summary) return;
    if (autoMarkedIdRef.current === summary.id) return;
    autoMarkedIdRef.current = summary.id;
    if (!autoMarkAsRead || summary.isRead || summary.localOnly) return;
    void mobileClient
      .emailSetFlag(summary.id, "read", true)
      .then(() => {
        void queryClient.invalidateQueries({ queryKey: ["emails"] });
        void queryClient.invalidateQueries({ queryKey: ["folders"] });
        void queryClient.invalidateQueries({
          queryKey: ["emailDetail", summary.id],
        });
      })
      .catch(() => undefined);
  }, [autoMarkAsRead, summary, queryClient]);

  // Fetch body if needed and prepare isolated mailx-body:// document token
  useEffect(() => {
    if (!activeEmailId) return;
    let cancelled = false;

    const releasePrevious = () => {
      if (activeTokenRef.current) {
        const old = activeTokenRef.current;
        activeTokenRef.current = null;
        void mobileClient.emailReleaseBody(old).catch(() => undefined);
      }
    };

    const run = async () => {
      setBodyBusy(true);
      setBodyError(null);
      releasePrevious();

      try {
        let current = await mobileClient.emailGet(activeEmailId);
        if (current.summary.bodyState !== "ready") {
          current = await mobileClient.emailFetchBody(activeEmailId);
          queryClient.setQueryData(["emailDetail", activeEmailId], current);
        }
        if (cancelled) return;

        const prep = await mobileClient.emailPrepareBody({
          emailId: activeEmailId,
          loadRemoteImages,
          originPrefix: bodyOriginPrefixForPlatform(Platform.OS),
          darkMode: mailBodyDark,
        });
        if (cancelled) {
          void mobileClient.emailReleaseBody(prep.token).catch(() => undefined);
          return;
        }
        activeTokenRef.current = prep.token;
        setPrepared(prep);
      } catch (error: unknown) {
        if (!cancelled) {
          setBodyError(formatMobileError(error, t));
        }
      } finally {
        if (!cancelled) {
          setBodyBusy(false);
        }
      }
    };

    void run();

    return () => {
      cancelled = true;
      releasePrevious();
    };
  }, [activeEmailId, bodyRetryNonce, loadRemoteImages, mailBodyDark, queryClient, t]);

  const invalidateAll = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ["emails"] });
    void queryClient.invalidateQueries({ queryKey: ["folders"] });
    void queryClient.invalidateQueries({
      queryKey: ["emailDetail", activeEmailId],
    });
  }, [queryClient, activeEmailId]);

  const handleToggleFlag = async (flag: "read" | "starred") => {
    if (!summary) return;
    try {
      const nextValue = flag === "read" ? !summary.isRead : !summary.isStarred;
      await mobileClient.emailSetFlag(summary.id, flag, nextValue);
      invalidateAll();
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleArchive = async () => {
    if (!summary) return;
    try {
      const outcome = summary.archived
        ? await mobileClient.emailUnarchive([summary.id])
        : await mobileClient.emailArchive([summary.id]);
      invalidateAll();
      showToast(
        summary.archived
          ? t("mail:movedToInbox", { defaultValue: "Moved to Inbox" })
          : t("mail:archivedSuccess", { defaultValue: "Archived" }),
        outcome.undoToken
          ? {
              onUndo: async () => {
                await mobileClient.emailUndoArchive(outcome.undoToken!);
                invalidateAll();
              },
            }
          : undefined,
      );
      router.back();
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleDelete = async (confirmedPermanent = false) => {
    if (!summary) return;
    try {
      const res = await mobileClient.emailDelete([summary.id], {
        confirmedPermanent,
      });
      invalidateAll();
      showToast(
        res.permanent
          ? t("mail:deletedPermanently", { defaultValue: "Deleted permanently" })
          : t("mail:movedToTrash", { defaultValue: "Moved to Trash" }),
        res.permanent
          ? undefined
          : {
              onUndo: async () => {
                await mobileClient.emailUndoDelete(res.batchId);
                invalidateAll();
              },
            },
      );
      router.back();
    } catch (error: unknown) {
      if (
        error instanceof MailxApiError &&
        error.code === "confirmationRequired"
      ) {
        Alert.alert(
          t("mail:permanentDeleteTitle", {
            defaultValue: "Delete permanently?",
          }),
          t("mail:permanentDeleteMessage", {
            defaultValue: "This message cannot be recovered after permanent deletion.",
          }),
          [
            {
              text: t("common:cancel", { defaultValue: "Cancel" }),
              style: "cancel",
            },
            {
              text: t("mail:actions.delete", { defaultValue: "Delete" }),
              style: "destructive",
              onPress: () => void handleDelete(true),
            },
          ],
        );
        return;
      }
      showToast(formatMobileError(error, t));
    }
  };

  const handleMove = async (target: Folder) => {
    setMoveModalVisible(false);
    if (!summary) return;
    try {
      const moved = await mobileClient.emailMove([summary.id], target.id);
      invalidateAll();
      showToast(
        t("mail:movedToFolder", {
          folder: target.name,
          defaultValue: `Moved to ${target.name}`,
        }),
        moved.undoable
          ? {
              onUndo: async () => {
                await mobileClient.emailUndoMove(moved.batchId);
                invalidateAll();
              },
            }
          : undefined,
      );
      router.back();
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleLinkPress = async (emailId: string, token: string, index: number) => {
    try {
      const { url } = await mobileClient.emailResolveLink(emailId, token, index);
      Alert.alert(
        t("mail:openExternalLinkTitle", { defaultValue: "Open link?" }),
        url,
        [
          {
            text: t("common:cancel", { defaultValue: "Cancel" }),
            style: "cancel",
          },
          {
            text: t("common:copy", { defaultValue: "Copy" }),
            onPress: () => {
              mobileClient.copyToClipboard(url);
              showToast(t("common:copied", { defaultValue: "Copied" }));
            },
          },
          {
            text: t("common:open", { defaultValue: "Open" }),
            onPress: () => void mobileClient.openExternalUrl(url),
          },
        ],
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleAttachment = async (
    att: AttachmentSummary,
    mode: "preview" | "share",
  ) => {
    if (!summary || attachmentBusyId) return;
    setAttachmentBusyId(att.id);
    try {
      const exported = await mobileClient.attachmentExportToCache(
        summary.id,
        att.id,
      );
      const ok =
        mode === "preview"
          ? await mobileClient.previewFile(exported.path)
          : await mobileClient.shareFile(exported.path);
      if (!ok) {
        showToast(
          t("mail:attachmentOpenFailed", {
            defaultValue: "Unable to open attachment",
          }),
        );
      }
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    } finally {
      setAttachmentBusyId(null);
    }
  };

  const visibleAttachments = (detail?.attachments ?? []).filter(
    (att) => !att.isInline,
  );
  const remotePolicy = settings?.settings.security.remoteImages ?? "ask";
  const showRemoteBanner =
    remotePolicy === "ask" &&
    !loadRemoteImages &&
    (detail?.body?.remoteImagesBlocked ?? 0) > 0;

  const threadMessages = conversationQuery.data?.messages ?? [];

  const localeTag = i18n.language.startsWith("zh") ? "zh-CN" : "en-US";

  const messageAccount = useMemo(() => {
    if (!summary) return null;
    return accounts.find((acc) => acc.id === summary.accountId) ?? null;
  }, [accounts, summary]);

  const senderDisplay = summary
    ? summary.from.name?.trim() || summary.from.address
    : "";

  const senderAvatarColors = useMemo(
    () =>
      getTintedAvatarColors(
        summary?.from.address || senderDisplay,
        palette.isDark,
      ),
    [summary?.from.address, senderDisplay, palette.isDark],
  );

  const distinctReplyTo = useMemo(() => {
    if (!summary || !detail?.replyTo?.length) return [];
    const fromLower = summary.from.address.trim().toLowerCase();
    return detail.replyTo.filter(
      (addr) => addr.address.trim().toLowerCase() !== fromLower,
    );
  }, [detail?.replyTo, summary]);

  const recipientSummaryText = useMemo(() => {
    if (!detail) return "";
    const all = [...detail.to, ...detail.cc];
    if (all.length === 0) return "";
    const shown = all
      .slice(0, 2)
      .map((r) => r.name?.trim() || r.address)
      .join(", ");
    const overflow = all.length - 2;
    const combined =
      overflow > 0
        ? `${shown} ${t("mail:header.plusMore", {
            count: overflow,
            defaultValue: `+${overflow} more`,
          })}`
        : shown;
    return t("mail:header.toSummary", {
      recipients: combined,
      defaultValue: `To ${combined}`,
    });
  }, [detail, t]);

  const shortDateText = useMemo(() => {
    if (!summary) return "";
    return new Date(summary.receivedAt).toLocaleString(localeTag, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
  }, [localeTag, summary]);

  const fullDateText = useMemo(() => {
    if (!summary) return "";
    return new Date(summary.receivedAt).toLocaleString(localeTag, {
      year: "numeric",
      month: "short",
      day: "numeric",
      weekday: "short",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
  }, [localeTag, summary]);

  const replyForwardNote = useMemo(() => {
    if (!summary || summary.localOnly) return null;
    if (summary.isReplied && summary.isForwarded) {
      return {
        icon: "return-up-back" as const,
        text: t("mail:repliedAndForwardedNote", {
          defaultValue: "You replied and forwarded this message",
        }),
      };
    }
    if (summary.isReplied) {
      return {
        icon: "return-up-back" as const,
        text: t("mail:repliedNote", {
          defaultValue: "You replied to this message",
        }),
      };
    }
    if (summary.isForwarded) {
      return {
        icon: "return-up-forward" as const,
        text: t("mail:forwardedNote", {
          defaultValue: "You forwarded this message",
        }),
      };
    }
    return null;
  }, [summary, t]);

  return (
    <View style={[styles.container, { backgroundColor: palette.surface }]}>
      <Stack.Screen
        options={{
          title: "",
          headerStyle: { backgroundColor: palette.surface },
          headerTintColor: palette.text,
          headerRight: () =>
            summary ? (
              <View style={styles.headerRightActions}>
                <GlassButton
                  compact
                  variant="nav"
                  inNativeHeader
                  onPress={() => void handleToggleFlag("read")}
                  accessibilityLabel={
                    summary.isRead
                      ? t("mail:actions.markUnread", {
                          defaultValue: "Mark unread",
                        })
                      : t("mail:actions.markRead", {
                          defaultValue: "Mark read",
                        })
                  }
                  icon={
                    <Ionicons
                      name={
                        summary.isRead
                          ? "mail-unread-outline"
                          : "mail-open-outline"
                      }
                      size={20}
                      color={
                        summary.isRead ? palette.text : palette.unreadDot
                      }
                    />
                  }
                />
                <GlassButton
                  compact
                  variant="nav"
                  inNativeHeader
                  onPress={() => void handleToggleFlag("starred")}
                  accessibilityLabel={
                    summary.isStarred
                      ? t("mail:actions.unstar", { defaultValue: "Unstar" })
                      : t("mail:actions.star", { defaultValue: "Star" })
                  }
                  icon={
                    <Ionicons
                      name={summary.isStarred ? "star" : "star-outline"}
                      size={20}
                      color={
                        summary.isStarred ? palette.starAmber : palette.text
                      }
                    />
                  }
                />
              </View>
            ) : null,
        }}
      />

      {/* Expandable mobile email header */}
      {summary ? (
        <View style={styles.headerBlock}>
          <Text selectable style={[styles.subject, { color: palette.text }]}>
            {summary.subject?.trim() ||
              t("mail:noSubject", { defaultValue: "(No subject)" })}
          </Text>

          {replyForwardNote ? (
            <View style={styles.replyNoteRow}>
              <Ionicons
                name={replyForwardNote.icon}
                size={13}
                color={palette.textSubtle}
              />
              <Text
                style={[styles.replyNoteText, { color: palette.textSubtle }]}
              >
                {replyForwardNote.text}
              </Text>
            </View>
          ) : null}

          <Pressable
            onPress={() => setHeaderExpanded((prev) => !prev)}
            accessibilityRole="button"
            accessibilityState={{ expanded: headerExpanded }}
            accessibilityLabel={
              headerExpanded
                ? t("mail:header.hideDetails", {
                    defaultValue: "Hide message details",
                  })
                : t("mail:header.showDetails", {
                    defaultValue: "Show message details",
                  })
            }
            style={({ pressed }) => [
              styles.senderRow,
              pressed ? { opacity: 0.78 } : undefined,
            ]}
          >
            <View
              style={[
                styles.senderAvatar,
                { backgroundColor: senderAvatarColors.bg },
              ]}
            >
              <Text
                style={[
                  styles.senderAvatarText,
                  { color: senderAvatarColors.fg },
                ]}
              >
                {getAvatarInitial(senderDisplay)}
              </Text>
            </View>

            <View style={styles.senderMetaCol}>
              <View style={styles.metaRow}>
                <Text
                  style={[styles.sender, { color: palette.text }]}
                  numberOfLines={1}
                >
                  {senderDisplay}
                </Text>
                <Text style={[styles.dateText, { color: palette.textSubtle }]}>
                  {shortDateText}
                </Text>
              </View>

              <View style={styles.recipientSummaryRow}>
                <Text
                  style={[styles.recipients, { color: palette.textMuted }]}
                  numberOfLines={1}
                >
                  {recipientSummaryText || summary.from.address}
                </Text>
                <AnimatedChevron
                  open={headerExpanded}
                  size={14}
                  color={palette.textSubtle}
                  variant="down-up"
                />
              </View>
            </View>
          </Pressable>

          <AnimatedCollapsible open={Boolean(headerExpanded && detail)}>
            {detail ? (
              <View
                style={[
                  styles.detailMetaCard,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                <View style={styles.detailMetaRow}>
                  <Text
                    style={[styles.detailMetaLabel, { color: palette.textSubtle }]}
                  >
                    {t("mail:header.from", { defaultValue: "From" })}
                  </Text>
                  <Text
                    selectable
                    style={[styles.detailMetaValue, { color: palette.text }]}
                  >
                    {formatAddress(summary.from)}
                  </Text>
                </View>

                {distinctReplyTo.length > 0 ? (
                  <View style={styles.detailMetaRow}>
                    <Text
                      style={[
                        styles.detailMetaLabel,
                        { color: palette.textSubtle },
                      ]}
                    >
                      {t("mail:header.replyTo", { defaultValue: "Reply-To" })}
                    </Text>
                    <Text
                      selectable
                      style={[styles.detailMetaValue, { color: palette.text }]}
                    >
                      {distinctReplyTo.map(formatAddress).join(", ")}
                    </Text>
                  </View>
                ) : null}

                {detail.to.length > 0 ? (
                  <View style={styles.detailMetaRow}>
                    <Text
                      style={[
                        styles.detailMetaLabel,
                        { color: palette.textSubtle },
                      ]}
                    >
                      {t("mail:header.to", { defaultValue: "To" })}
                    </Text>
                    <Text
                      selectable
                      style={[styles.detailMetaValue, { color: palette.text }]}
                    >
                      {detail.to.map(formatAddress).join(", ")}
                    </Text>
                  </View>
                ) : null}

                {detail.cc.length > 0 ? (
                  <View style={styles.detailMetaRow}>
                    <Text
                      style={[
                        styles.detailMetaLabel,
                        { color: palette.textSubtle },
                      ]}
                    >
                      {t("mail:header.cc", { defaultValue: "Cc" })}
                    </Text>
                    <Text
                      selectable
                      style={[styles.detailMetaValue, { color: palette.text }]}
                    >
                      {detail.cc.map(formatAddress).join(", ")}
                    </Text>
                  </View>
                ) : null}

                <View style={styles.detailMetaRow}>
                  <Text
                    style={[styles.detailMetaLabel, { color: palette.textSubtle }]}
                  >
                    {t("mail:header.date", { defaultValue: "Date" })}
                  </Text>
                  <Text
                    selectable
                    style={[styles.detailMetaValue, { color: palette.textMuted }]}
                  >
                    {fullDateText}
                  </Text>
                </View>

                {messageAccount ? (
                  <View style={styles.detailMetaRow}>
                    <Text
                      style={[
                        styles.detailMetaLabel,
                        { color: palette.textSubtle },
                      ]}
                    >
                      {t("mail:header.account", { defaultValue: "Account" })}
                    </Text>
                    <View style={styles.detailAccountWrap}>
                      {messageAccount.color ? (
                        <View
                          style={[
                            styles.detailAccountBar,
                            { backgroundColor: messageAccount.color },
                          ]}
                        />
                      ) : null}
                      <Text
                        selectable
                        style={[
                          styles.detailMetaValue,
                          { color: palette.textMuted },
                        ]}
                      >
                        {messageAccount.emailAddress}
                      </Text>
                    </View>
                  </View>
                ) : null}
              </View>
            ) : null}
          </AnimatedCollapsible>
        </View>
      ) : null}

      {/* Conversation thread switcher (reading-first isolated) */}
      <FailureBoundary area="threadSwitcher">
        {threadMessages.length > 1 ? (
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerStyle={styles.threadStrip}
            style={styles.threadStripWrap}
          >
            {threadMessages.map((msg, idx) => {
              const active = msg.id === activeEmailId;
              return (
                <Pressable
                  key={msg.id}
                  onPress={() => {
                    setLoadRemoteImages(false);
                    setActiveEmailId(msg.id);
                  }}
                  style={[
                    styles.threadChip,
                    {
                      backgroundColor: active
                        ? palette.selectionBg
                        : palette.surfaceMuted,
                      borderColor: active
                        ? palette.selectionBorder
                        : palette.border,
                    },
                  ]}
                >
                  <Text
                    style={[
                      styles.threadChipText,
                      { color: active ? palette.primary : palette.textMuted },
                    ]}
                    numberOfLines={1}
                  >
                    #{idx + 1} {msg.from.name || msg.from.address}
                  </Text>
                </Pressable>
              );
            })}
          </ScrollView>
        ) : null}
      </FailureBoundary>

      {/* Verification code banner (reading-first isolated) */}
      {summary ? (
        <FailureBoundary area="otpBanner">
          <OtpBanner
            emailId={summary.id}
            onEmailTrashed={() => router.back()}
          />
        </FailureBoundary>
      ) : null}

      {/* Remote images gated prompt (borderless calm strip) */}
      {showRemoteBanner ? (
        <View
          style={[
            styles.infoBanner,
            { backgroundColor: palette.surfaceMuted },
          ]}
        >
          <Ionicons
            name="shield-checkmark-outline"
            size={16}
            color={palette.textMuted}
          />
          <Text style={[styles.infoText, { color: palette.textMuted }]}>
            {t("mail:remoteImagesBlocked", {
              defaultValue: "Remote images are blocked to protect your privacy.",
            })}
          </Text>
          <GlassButton
            compact
            active
            onPress={() => setLoadRemoteImages(true)}
            label={t("mail:loadRemoteImages", { defaultValue: "Load" })}
            accessibilityLabel={t("mail:loadRemoteImages", {
              defaultValue: "Load remote images",
            })}
          />
        </View>
      ) : null}

      {/* Borderless semantic attachment cards */}
      {visibleAttachments.length > 0 ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          contentContainerStyle={styles.attachmentsStrip}
          style={styles.attachmentsWrap}
        >
          {visibleAttachments.map((att) => {
            const busy = attachmentBusyId === att.id;
            const kind = classifyAttachmentKind(att.filename, att.mimeType);
            const visuals = getAttachmentVisuals(kind, palette.isDark);
            const displayFilename = formatMiddleEllipsisFilename(
              att.filename,
              24,
            );
            return (
              <View
                key={att.id}
                style={[
                  styles.attachmentCard,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                <Pressable
                  onPress={() => void handleAttachment(att, "preview")}
                  style={({ pressed }) => [
                    styles.attachmentMain,
                    pressed ? { opacity: 0.76 } : undefined,
                  ]}
                >
                  <View
                    style={[
                      styles.attachmentIconBadge,
                      { backgroundColor: visuals.bg },
                    ]}
                  >
                    {busy ? (
                      <ActivityIndicator size="small" color={visuals.fg} />
                    ) : (
                      <Ionicons
                        name={visuals.iconName}
                        size={18}
                        color={visuals.fg}
                      />
                    )}
                  </View>
                  <View style={styles.attachmentTextWrap}>
                    <Text
                      style={[styles.attachmentName, { color: palette.text }]}
                      numberOfLines={1}
                    >
                      {displayFilename}
                    </Text>
                    <Text
                      style={[
                        styles.attachmentSize,
                        { color: palette.textSubtle },
                      ]}
                    >
                      {formatBytes(att.size)}
                    </Text>
                  </View>
                </Pressable>
                <Pressable
                  onPress={() => void handleAttachment(att, "share")}
                  hitSlop={6}
                  accessibilityRole="button"
                  accessibilityLabel={t("common:share", {
                    defaultValue: "Share",
                  })}
                  style={({ pressed }) => [
                    styles.attachmentShareBtn,
                    pressed ? { backgroundColor: palette.controlBg } : undefined,
                  ]}
                >
                  <Ionicons
                    name="share-outline"
                    size={16}
                    color={palette.textMuted}
                  />
                </Pressable>
              </View>
            );
          })}
        </ScrollView>
      ) : null}

      {/* Isolated WKWebView body */}
      <View style={styles.bodyContainer}>
        {bodyBusy && !prepared ? (
          <View style={styles.centered}>
            <ActivityIndicator color={palette.primary} />
          </View>
        ) : bodyError ? (
          <View style={[styles.centered, { paddingHorizontal: 28 }]}>
            <Text style={[styles.errorText, { color: palette.textMuted }]}>
              {bodyError}
            </Text>
            <GlassButton
              compact
              active
              onPress={() => {
                setBodyError(null);
                setBodyRetryNonce((n) => n + 1);
              }}
              label={t("common:retry", { defaultValue: "Retry" })}
              accessibilityLabel={t("common:retry", { defaultValue: "Retry" })}
            />
          </View>
        ) : (
          <MailxBodyView
            style={styles.webView}
            bodyUrl={prepared?.bodyUrl ?? null}
            darkMode={mailBodyDark}
            bottomInset={insets.bottom + 88}
            onLinkPress={(ev) => {
              const { emailId, token, index } = ev.nativeEvent;
              void handleLinkPress(emailId, token, index);
            }}
            onBodyError={(ev) => {
              setBodyError(ev.nativeEvent.message);
            }}
          />
        )}
      </View>

      {/* Unified floating capsule bottom action dock */}
      {summary ? (
        <View
          pointerEvents="box-none"
          style={[
            styles.floatingDock,
            { bottom: Math.max(insets.bottom, 12) + 8 },
          ]}
        >
          <GlassDockCapsule>
            <GlassDockAction
              disabled={bodyBusy}
              onPress={() =>
                router.push({
                  pathname: "/compose",
                  params: { mode: "reply", emailId: summary.id },
                })
              }
              accessibilityLabel={t("mail:actions.reply", {
                defaultValue: "Reply",
              })}
              icon={
                <Ionicons
                  name="arrow-undo-outline"
                  size={20}
                  color={palette.primary}
                />
              }
            />
            <GlassDockAction
              disabled={bodyBusy}
              onPress={() =>
                router.push({
                  pathname: "/compose",
                  params: { mode: "forward", emailId: summary.id },
                })
              }
              accessibilityLabel={t("mail:actions.forward", {
                defaultValue: "Forward",
              })}
              icon={
                <Ionicons
                  name="arrow-redo-outline"
                  size={20}
                  color={palette.text}
                />
              }
            />
            <GlassDockAction
              onPress={() => void handleArchive()}
              accessibilityLabel={
                summary.archived
                  ? t("mail:actions.unarchive", { defaultValue: "Unarchive" })
                  : t("mail:actions.archive", { defaultValue: "Archive" })
              }
              icon={
                <Ionicons
                  name="archive-outline"
                  size={20}
                  color={palette.archiveTeal}
                />
              }
            />
            <GlassDockAction
              destructive
              onPress={() => void handleDelete(false)}
              accessibilityLabel={t("mail:actions.delete", {
                defaultValue: "Delete",
              })}
              icon={
                <Ionicons
                  name="trash-outline"
                  size={20}
                  color={palette.destructive}
                />
              }
            />
            <GlassDockAction
              onPress={() => setMoreModalVisible(true)}
              accessibilityLabel={t("mail:actions.more", {
                defaultValue: "More actions",
              })}
              icon={
                <Ionicons
                  name="ellipsis-horizontal"
                  size={20}
                  color={palette.text}
                />
              }
            />
          </GlassDockCapsule>
        </View>
      ) : null}

      <UndoToast bottomOffset={76} />

      {/* Secondary More Actions Sheet (Reply All, Move, Star, Unread) */}
      <BottomSheetModal
        visible={moreModalVisible}
        onClose={() => setMoreModalVisible(false)}
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
        cardStyle={styles.moreSheetCard}
      >
        {({ closeThen }) =>
          summary ? (
            <View style={styles.moreSheetList}>
              <Pressable
                disabled={bodyBusy}
                onPress={() =>
                  closeThen(() =>
                    router.push({
                      pathname: "/compose",
                      params: { mode: "replyAll", emailId: summary.id },
                    }),
                  )
                }
                style={({ pressed }) => [
                  styles.moreRow,
                  pressed && !bodyBusy
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                  bodyBusy ? { opacity: 0.45 } : undefined,
                ]}
              >
                <Ionicons
                  name="people-outline"
                  size={20}
                  color={palette.primary}
                />
                <Text style={[styles.moreLabel, { color: palette.text }]}>
                  {t("mail:actions.replyAll", { defaultValue: "Reply All" })}
                </Text>
              </Pressable>

              <Pressable
                onPress={() => closeThen(() => setMoveModalVisible(true))}
                style={({ pressed }) => [
                  styles.moreRow,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <Ionicons
                  name="folder-outline"
                  size={20}
                  color={palette.moveIndigo}
                />
                <Text style={[styles.moreLabel, { color: palette.text }]}>
                  {t("mail:actions.moveToFolder", {
                    defaultValue: "Move to folder",
                  })}
                </Text>
              </Pressable>

              <Pressable
                onPress={() => closeThen(() => void handleToggleFlag("starred"))}
                style={({ pressed }) => [
                  styles.moreRow,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <Ionicons
                  name={summary.isStarred ? "star" : "star-outline"}
                  size={20}
                  color={
                    summary.isStarred ? palette.starAmber : palette.textMuted
                  }
                />
                <Text style={[styles.moreLabel, { color: palette.text }]}>
                  {summary.isStarred
                    ? t("mail:actions.unstar", { defaultValue: "Unstar" })
                    : t("mail:actions.star", { defaultValue: "Star" })}
                </Text>
              </Pressable>

              <Pressable
                onPress={() => closeThen(() => void handleToggleFlag("read"))}
                style={({ pressed }) => [
                  styles.moreRow,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <Ionicons
                  name={
                    summary.isRead
                      ? "mail-unread-outline"
                      : "mail-open-outline"
                  }
                  size={20}
                  color={palette.textMuted}
                />
                <Text style={[styles.moreLabel, { color: palette.text }]}>
                  {summary.isRead
                    ? t("mail:actions.markUnread", {
                        defaultValue: "Mark unread",
                      })
                    : t("mail:actions.markRead", {
                        defaultValue: "Mark read",
                      })}
                </Text>
              </Pressable>
            </View>
          ) : null
        }
      </BottomSheetModal>

      <MoveFolderModal
        visible={moveModalVisible}
        accountId={summary?.accountId ?? null}
        excludeFolderId={summary?.folderId ?? null}
        onSelectFolder={(folder) => void handleMove(folder)}
        onClose={() => setMoveModalVisible(false)}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  centered: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    gap: 12,
  },
  headerRightActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 2,
  },
  headerBlock: {
    paddingHorizontal: 16,
    paddingTop: 4,
    paddingBottom: 10,
    gap: 8,
  },
  subject: {
    fontSize: 20,
    fontWeight: "700",
    lineHeight: 27,
  },
  replyNoteRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    marginTop: -2,
  },
  replyNoteText: {
    fontSize: 12,
    fontWeight: "500",
  },
  senderRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 11,
    paddingVertical: 2,
  },
  senderAvatar: {
    width: 38,
    height: 38,
    borderRadius: 19,
    alignItems: "center",
    justifyContent: "center",
  },
  senderAvatarText: {
    fontSize: 15,
    fontWeight: "600",
  },
  senderMetaCol: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  metaRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  sender: {
    flex: 1,
    fontSize: 15,
    fontWeight: "600",
  },
  dateText: {
    fontSize: 12,
    flexShrink: 0,
  },
  recipientSummaryRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
  },
  recipients: {
    flexShrink: 1,
    fontSize: 13,
  },
  detailMetaCard: {
    borderRadius: 14,
    paddingHorizontal: 12,
    paddingVertical: 10,
    gap: 7,
  },
  detailMetaRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 10,
  },
  detailMetaLabel: {
    width: 60,
    fontSize: 12,
    fontWeight: "600",
    lineHeight: 18,
  },
  detailMetaValue: {
    flex: 1,
    fontSize: 12,
    lineHeight: 18,
  },
  detailAccountWrap: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  detailAccountBar: {
    width: 3,
    height: 11,
    borderRadius: 1.5,
  },
  threadStripWrap: {
    flexGrow: 0,
    marginBottom: 8,
  },
  threadStrip: {
    paddingHorizontal: 16,
    gap: 8,
  },
  threadChip: {
    paddingHorizontal: 10,
    paddingVertical: 6,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    maxWidth: 180,
  },
  threadChipText: {
    fontSize: 12,
    fontWeight: "600",
  },
  infoBanner: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
    marginHorizontal: 14,
    marginBottom: 8,
    paddingHorizontal: 12,
    paddingVertical: 9,
    borderRadius: 14,
  },
  infoText: {
    flex: 1,
    fontSize: 12,
    lineHeight: 17,
  },
  attachmentsWrap: {
    flexGrow: 0,
    marginBottom: 8,
  },
  attachmentsStrip: {
    paddingHorizontal: 14,
    gap: 8,
  },
  attachmentCard: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 10,
    paddingVertical: 8,
    borderRadius: 14,
    maxWidth: 260,
  },
  attachmentMain: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    flexShrink: 1,
  },
  attachmentIconBadge: {
    width: 34,
    height: 34,
    borderRadius: 10,
    alignItems: "center",
    justifyContent: "center",
  },
  attachmentTextWrap: {
    flexShrink: 1,
    gap: 1,
  },
  attachmentName: {
    fontSize: 13,
    fontWeight: "600",
  },
  attachmentSize: {
    fontSize: 11,
  },
  attachmentShareBtn: {
    width: 32,
    height: 32,
    borderRadius: 16,
    alignItems: "center",
    justifyContent: "center",
  },
  bodyContainer: {
    flex: 1,
  },
  webView: {
    flex: 1,
  },
  errorText: {
    fontSize: 14,
    textAlign: "center",
  },
  floatingDock: {
    position: "absolute",
    left: 0,
    right: 0,
    alignItems: "center",
    zIndex: 40,
  },
  moreSheetCard: {
    paddingHorizontal: 14,
  },
  moreSheetList: {
    gap: 2,
  },
  moreRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 14,
    paddingHorizontal: 10,
    paddingVertical: 14,
    borderRadius: 12,
  },
  moreLabel: {
    fontSize: 15,
    fontWeight: "600",
  },
});
