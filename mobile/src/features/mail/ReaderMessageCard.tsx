import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { useTranslation } from "react-i18next";

import type {
  Account,
  AttachmentSummary,
  EmailDetail,
  EmailSummary,
  MailAddress,
  MailTag,
} from "@mailx/generated/accounts";

import {
  AnimatedChevron,
  AnimatedCollapsible,
} from "@/components/AnimatedCollapsible";
import { FailureBoundary } from "@/components/FailureBoundary";
import { GlassButton } from "@/components/glass/GlassPrimitives";
import {
  classifyAttachmentKind,
  formatMiddleEllipsisFilename,
  getAttachmentVisuals,
  getAvatarInitial,
  getTintedAvatarColors,
} from "@/lib/avatar";
import {
  createMobileHeightGuard,
  getCachedMobileBodyHeight,
  makeBodyHeightCacheKey,
  setCachedMobileBodyHeight,
} from "@/lib/conversation-state";
import {
  classifyDateGroup,
  formatBytes,
  formatMobileMailTime,
} from "@/lib/date-groups";
import { formatMobileError } from "@/lib/errors";
import { getTagPillColors } from "@/lib/mail-card-helpers";
import {
  bodyOriginPrefixForPlatform,
  mobileClient,
  type PreparedMobileBody,
} from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";
import { MailxBodyView } from "../../../modules/mailx-core-bridge";

function formatAddress(addr: MailAddress): string {
  return addr.name?.trim()
    ? `${addr.name.trim()} <${addr.address}>`
    : addr.address;
}

export function ReaderTagChips({
  tagIds,
  tagsById,
}: {
  tagIds?: readonly string[];
  tagsById?: ReadonlyMap<string, MailTag>;
}) {
  const { palette } = useMailxTheme();
  if (!tagIds || tagIds.length === 0 || !tagsById || tagsById.size === 0) {
    return null;
  }
  const resolved: MailTag[] = [];
  for (const id of tagIds) {
    const tag = tagsById.get(id);
    if (tag) resolved.push(tag);
  }
  if (resolved.length === 0) return null;

  return (
    <View style={styles.tagChipsRow}>
      {resolved.map((tag) => {
        const colors = getTagPillColors(tag.color, palette.isDark);
        return (
          <View
            key={tag.id}
            style={[styles.tagChip, { backgroundColor: colors.bg }]}
          >
            <View style={[styles.tagDot, { backgroundColor: colors.dot }]} />
            <Text
              style={[styles.tagChipText, { color: colors.text }]}
              numberOfLines={1}
            >
              {tag.name}
            </Text>
          </View>
        );
      })}
    </View>
  );
}

export interface CollapsedMessageCardProps {
  message: EmailSummary;
  isOwnSender: boolean;
  distinctSubject: string | null;
  onExpand: (message: EmailSummary) => void;
}

export function CollapsedMessageCard({
  message,
  isOwnSender,
  distinctSubject,
  onExpand,
}: CollapsedMessageCardProps) {
  const { t, i18n } = useTranslation();
  const { palette } = useMailxTheme();

  const senderDisplay = isOwnSender
    ? t("mail:reader.me", { defaultValue: "Me" })
    : message.from.name?.trim() || message.from.address || "(Unknown)";
  const avatarColors = getTintedAvatarColors(
    message.from.address || senderDisplay,
    palette.isDark,
  );
  const group = classifyDateGroup(message.receivedAt, new Date(), "monday");
  const timeText = formatMobileMailTime({
    isoDate: message.receivedAt,
    group,
    groupByDate: false,
    locale: i18n.language,
    labels: {
      justNow: t("mail:justNow", { defaultValue: "Just now" }),
      minutesAgo: (count) =>
        t("mail:minutesAgo", { count, defaultValue: `${count}m ago` }),
      yesterday: t("mail:yesterday", { defaultValue: "Yesterday" }),
    },
  });
  const isUnread = !message.isRead;
  const previewText =
    message.preview?.trim() ||
    message.subject?.trim() ||
    t("mail:noSubject", { defaultValue: "(No subject)" });
  const borderColor = palette.isDark
    ? "rgba(255, 255, 255, 0.07)"
    : "rgba(17, 24, 39, 0.06)";

  return (
    <Pressable
      onPress={() => {
        if (Platform.OS === "ios") {
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        }
        onExpand(message);
      }}
      accessibilityRole="button"
      accessibilityLabel={`${isUnread ? "Unread, " : ""}${senderDisplay}, ${timeText}, ${previewText}`}
      style={({ pressed }) => [
        styles.collapsedCard,
        {
          backgroundColor: palette.surface,
          borderColor,
        },
        pressed ? styles.cardPressed : undefined,
      ]}
    >
      <View
        style={[styles.collapsedAvatar, { backgroundColor: avatarColors.bg }]}
      >
        <Text style={[styles.collapsedAvatarText, { color: avatarColors.fg }]}>
          {getAvatarInitial(message.from.name?.trim() || message.from.address)}
        </Text>
      </View>

      <View style={styles.collapsedContent}>
        <View style={styles.collapsedTopRow}>
          <Text
            style={[
              styles.collapsedSender,
              isUnread
                ? styles.collapsedSenderUnread
                : styles.collapsedSenderRead,
              { color: palette.text },
            ]}
            numberOfLines={1}
          >
            {senderDisplay}
          </Text>

          <View style={styles.collapsedMetaRight}>
            {!message.localOnly && message.isReplied ? (
              <Ionicons
                name="return-up-back"
                size={12}
                color={
                  palette.isDark
                    ? "rgba(167, 139, 250, 0.85)"
                    : "rgba(124, 58, 237, 0.80)"
                }
              />
            ) : !message.localOnly && message.isForwarded ? (
              <Ionicons
                name="return-up-forward"
                size={12}
                color={
                  palette.isDark
                    ? "rgba(251, 146, 60, 0.85)"
                    : "rgba(234, 88, 12, 0.80)"
                }
              />
            ) : null}
            {message.isStarred ? (
              <Ionicons name="star" size={12} color={palette.starAmber} />
            ) : null}
            {message.hasAttachment ? (
              <Ionicons
                name="attach-outline"
                size={13}
                color={palette.textSubtle}
              />
            ) : null}
            <Text
              style={[styles.collapsedTime, { color: palette.textSubtle }]}
              numberOfLines={1}
            >
              {timeText}
            </Text>
            {isUnread ? (
              <View
                style={[
                  styles.collapsedUnreadDot,
                  { backgroundColor: palette.unreadDot },
                ]}
              />
            ) : null}
          </View>
        </View>

        <View style={styles.collapsedPreviewRow}>
          {distinctSubject ? (
            <View
              style={[
                styles.distinctSubjectChip,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <Text
                style={[
                  styles.distinctSubjectText,
                  { color: palette.textMuted },
                ]}
                numberOfLines={1}
              >
                {distinctSubject}
              </Text>
            </View>
          ) : null}
          <Text
            style={[styles.collapsedPreview, { color: palette.textSubtle }]}
            numberOfLines={1}
          >
            {previewText}
          </Text>
        </View>
      </View>
    </Pressable>
  );
}

/**
 * Compact borderless OTP row designed to sit inside the unified in-card
 * `ReaderStatusBand` without stacking heavy boxes. Always wrap in `<FailureBoundary>`.
 */
function CardOtpStrip({
  emailId,
  onEmailTrashed,
}: {
  emailId: string;
  onEmailTrashed?: (id: string) => void;
}) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const { settings, showToast } = useMailxApp();
  const queryClient = useQueryClient();
  const [copied, setCopied] = useState(false);
  const [busy, setBusy] = useState(false);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    },
    [],
  );

  const statusQuery = useQuery({
    queryKey: ["otpStatus", emailId],
    queryFn: () => mobileClient.verificationCodeStatus(emailId, true),
    retry: false,
  });

  const data = statusQuery.data;
  if (!data || data.state !== "ready" || !data.code || !data.recognitionId) {
    return null;
  }

  const handleCopy = async () => {
    if (busy || !data.recognitionId) return;
    setBusy(true);
    try {
      const trashAfterCopy =
        settings?.settings.mail.trashVerificationMailAfterCopy ?? false;
      const markReadAfterCopy =
        settings?.settings.mail.markVerificationMailReadAfterCopy ?? false;
      const res = await mobileClient.verificationCodeCopy(
        emailId,
        data.recognitionId,
        trashAfterCopy,
        markReadAfterCopy,
      );
      mobileClient.copyToClipboard(res.code);
      if (Platform.OS === "ios") {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      }
      setCopied(true);
      if (timerRef.current) clearTimeout(timerRef.current);
      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        setCopied(false);
      }, 1800);

      if (res.outcome.cleanup === "queued" && res.outcome.deletion) {
        const batchId = res.outcome.deletion.batchId;
        void queryClient.invalidateQueries({ queryKey: ["emails"] });
        void queryClient.invalidateQueries({ queryKey: ["folders"] });
        showToast(
          t("mail:verificationCode.copiedAndTrashed", {
            defaultValue: "Code copied and moved to Trash",
          }),
          {
            onUndo: async () => {
              await mobileClient.verificationCodeUndoDelete(batchId);
              void queryClient.invalidateQueries({ queryKey: ["emails"] });
              void queryClient.invalidateQueries({ queryKey: ["folders"] });
            },
          },
        );
        onEmailTrashed?.(emailId);
      } else {
        if (res.outcome.markedRead) {
          void queryClient.invalidateQueries({ queryKey: ["emails"] });
          void queryClient.invalidateQueries({ queryKey: ["folders"] });
          void queryClient.invalidateQueries({
            queryKey: ["emailDetail", emailId],
          });
          void queryClient.invalidateQueries({
            queryKey: ["conversation"],
          });
        }
        showToast(
          t("mail:verificationCode.copiedToast", {
            code: res.code,
            defaultValue: `Copied code ${res.code}`,
          }),
        );
      }
    } catch {
      // Reading-first: absorb failures silently without affecting message reading.
    } finally {
      setBusy(false);
    }
  };

  return (
    <View style={styles.statusBandRow}>
      <View style={styles.otpLeft}>
        <Text style={[styles.otpLabel, { color: palette.textMuted }]}>
          {t("mail:verificationCode.label", {
            defaultValue: "Verification code",
          })}
        </Text>
        <Text selectable style={[styles.otpCode, { color: palette.text }]}>
          {data.code}
        </Text>
      </View>

      <GlassButton
        compact
        active={!copied}
        disabled={busy}
        onPress={() => void handleCopy()}
        accessibilityLabel={
          copied
            ? t("mail:verificationCode.copied", { defaultValue: "Copied" })
            : t("mail:verificationCode.copy", { defaultValue: "Copy code" })
        }
        icon={
          <Ionicons
            name={copied ? "checkmark" : "copy-outline"}
            size={16}
            color={copied ? palette.offlineGreen : palette.controlActiveText}
          />
        }
      />
    </View>
  );
}

export interface ExpandedMessageCardProps {
  summary: EmailSummary;
  initialDetail?: EmailDetail | null;
  isThreadMode: boolean;
  isActive: boolean;
  showActiveHighlight: boolean;
  canCollapse: boolean;
  isOwnSender: boolean;
  distinctSubject?: string | null;
  account?: Account | null;
  folderName?: string | null;
  tagsById?: ReadonlyMap<string, MailTag>;
  showCardTags?: boolean;
  onActivate: () => void;
  onCollapse?: () => void;
  onSwitchToThread?: () => void;
  onAutoMarkRead: (summary: EmailSummary) => (() => void) | void;
  onRespond: (emailId: string, mode: "reply" | "replyAll" | "forward") => void;
  onEmailTrashed?: (emailId: string) => void;
}

export function ExpandedMessageCard({
  summary,
  initialDetail = null,
  isThreadMode,
  isActive,
  showActiveHighlight,
  canCollapse,
  isOwnSender,
  distinctSubject = null,
  account = null,
  folderName = null,
  tagsById,
  showCardTags = false,
  onActivate,
  onCollapse,
  onSwitchToThread,
  onAutoMarkRead,
  onRespond,
  onEmailTrashed,
}: ExpandedMessageCardProps) {
  const { t, i18n } = useTranslation();
  const { palette, mailBodyDark } = useMailxTheme();
  const { settings, showToast } = useMailxApp();
  const queryClient = useQueryClient();

  const [headerExpanded, setHeaderExpanded] = useState(false);
  const [loadRemoteImages, setLoadRemoteImages] = useState(false);
  const [prepared, setPrepared] = useState<PreparedMobileBody | null>(null);
  const [bodyBusy, setBodyBusy] = useState(false);
  const [bodyError, setBodyError] = useState<string | null>(null);
  const [bodyRetryNonce, setBodyRetryNonce] = useState(0);
  const [attachmentBusyId, setAttachmentBusyId] = useState<string | null>(null);

  const cacheKey = makeBodyHeightCacheKey(
    summary.id,
    mailBodyDark,
    loadRemoteImages,
  );
  const [bodyHeight, setBodyHeight] = useState<number>(
    () => getCachedMobileBodyHeight(cacheKey) ?? 132,
  );
  const tokenRef = useRef<string | null>(null);
  const preparedForIdRef = useRef<string | null>(null);
  const heightGuardRef = useRef(createMobileHeightGuard());
  const lastBodyWrapWidthRef = useRef<number | null>(null);

  const detailQuery = useQuery({
    queryKey: ["emailDetail", summary.id],
    queryFn: () => mobileClient.emailGet(summary.id),
    initialData:
      initialDetail && initialDetail.summary.id === summary.id
        ? initialDetail
        : undefined,
  });

  const detail = detailQuery.data ?? null;
  const liveSummary = detail?.summary ?? summary;

  useEffect(() => {
    const cached = getCachedMobileBodyHeight(cacheKey);
    if (cached !== null) {
      setBodyHeight(cached);
    }
  }, [cacheKey]);

  useEffect(() => {
    heightGuardRef.current.reset();
  }, [prepared?.bodyUrl]);

  useEffect(() => {
    return onAutoMarkRead(liveSummary);
    // Re-run only when message identity/readability or the callback changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveSummary.id, liveSummary.isRead, liveSummary.localOnly, onAutoMarkRead]);

  // Release any active token when this card unmounts.
  useEffect(
    () => () => {
      if (tokenRef.current) {
        const old = tokenRef.current;
        tokenRef.current = null;
        preparedForIdRef.current = null;
        void mobileClient.emailReleaseBody(old).catch(() => undefined);
      }
    },
    [],
  );

  // Fetch body if needed and prepare isolated document token for this card.
  // For in-place reloads on the same message (remote images or dark mode),
  // keep the previous token alive until the replacement token is ready.
  useEffect(() => {
    let cancelled = false;

    const releasePrevious = () => {
      if (tokenRef.current) {
        const old = tokenRef.current;
        tokenRef.current = null;
        void mobileClient.emailReleaseBody(old).catch(() => undefined);
      }
    };

    const run = async () => {
      setBodyBusy(true);
      setBodyError(null);
      if (
        preparedForIdRef.current !== null &&
        preparedForIdRef.current !== summary.id
      ) {
        preparedForIdRef.current = null;
        setPrepared(null);
        releasePrevious();
      }

      try {
        let current = await mobileClient.emailGet(summary.id);
        if (current.summary.bodyState !== "ready") {
          current = await mobileClient.emailFetchBody(summary.id);
          queryClient.setQueryData(["emailDetail", summary.id], current);
        }
        if (cancelled) return;

        const prep = await mobileClient.emailPrepareBody({
          emailId: summary.id,
          loadRemoteImages,
          originPrefix: bodyOriginPrefixForPlatform(Platform.OS),
          darkMode: mailBodyDark,
        });
        if (cancelled) {
          void mobileClient.emailReleaseBody(prep.token).catch(() => undefined);
          return;
        }
        const previousToken = tokenRef.current;
        tokenRef.current = prep.token;
        preparedForIdRef.current = summary.id;
        setBodyError(null);
        setPrepared(prep);
        if (previousToken && previousToken !== prep.token) {
          void mobileClient.emailReleaseBody(previousToken).catch(() => undefined);
        }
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
    };
  }, [summary.id, bodyRetryNonce, loadRemoteImages, mailBodyDark, queryClient, t]);

  const handleLinkPress = async (
    emailId: string,
    token: string,
    index: number,
  ) => {
    onActivate();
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
    onActivate();
    if (attachmentBusyId) return;
    setAttachmentBusyId(att.id);
    try {
      const exported = await mobileClient.attachmentExportToCache(
        liveSummary.id,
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

  const localeTag = i18n.language.startsWith("zh") ? "zh-CN" : "en-US";
  const senderDisplay =
    isOwnSender && isThreadMode
      ? t("mail:reader.me", { defaultValue: "Me" })
      : liveSummary.from.name?.trim() || liveSummary.from.address;
  const senderAvatarColors = useMemo(
    () =>
      getTintedAvatarColors(
        liveSummary.from.address || senderDisplay,
        palette.isDark,
      ),
    [liveSummary.from.address, senderDisplay, palette.isDark],
  );

  const distinctReplyTo = useMemo(() => {
    if (!detail?.replyTo?.length) return [];
    const fromLower = liveSummary.from.address.trim().toLowerCase();
    return detail.replyTo.filter(
      (addr) => addr.address.trim().toLowerCase() !== fromLower,
    );
  }, [detail?.replyTo, liveSummary.from.address]);

  const recipientSummaryText = useMemo(() => {
    const all = detail
      ? [...detail.to, ...detail.cc]
      : liveSummary.to.addresses;
    if (all.length === 0) return "";
    const shown = all
      .slice(0, 2)
      .map((r) => r.name?.trim() || r.address)
      .join(", ");
    const totalCount = detail ? all.length : Math.max(all.length, liveSummary.to.total);
    const overflow = totalCount - Math.min(2, all.length);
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
  }, [detail, liveSummary.to, t]);

  const recipientCount = detail
    ? detail.to.length + detail.cc.length
    : liveSummary.to.total;

  const shortDateText = useMemo(
    () =>
      new Date(liveSummary.receivedAt).toLocaleString(localeTag, {
        month: "short",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      }),
    [localeTag, liveSummary.receivedAt],
  );

  const fullDateText = useMemo(
    () =>
      new Date(liveSummary.receivedAt).toLocaleString(localeTag, {
        year: "numeric",
        month: "short",
        day: "numeric",
        weekday: "short",
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      }),
    [localeTag, liveSummary.receivedAt],
  );

  const replyForwardNote = useMemo(() => {
    if (isThreadMode || liveSummary.localOnly) return null;
    if (liveSummary.isReplied && liveSummary.isForwarded) {
      return {
        icon: "return-up-back" as const,
        color: palette.isDark
          ? "rgba(167, 139, 250, 0.85)"
          : "rgba(124, 58, 237, 0.80)",
        text: t("mail:repliedAndForwardedNote", {
          defaultValue: "You replied and forwarded this message",
        }),
      };
    }
    if (liveSummary.isReplied) {
      return {
        icon: "return-up-back" as const,
        color: palette.isDark
          ? "rgba(167, 139, 250, 0.85)"
          : "rgba(124, 58, 237, 0.80)",
        text: t("mail:repliedNote", {
          defaultValue: "You replied to this message",
        }),
      };
    }
    if (liveSummary.isForwarded) {
      return {
        icon: "return-up-forward" as const,
        color: palette.isDark
          ? "rgba(251, 146, 60, 0.85)"
          : "rgba(234, 88, 12, 0.80)",
        text: t("mail:forwardedNote", {
          defaultValue: "You forwarded this message",
        }),
      };
    }
    return null;
  }, [isThreadMode, liveSummary, palette.isDark, t]);

  const cardBorderColor =
    isThreadMode && showActiveHighlight && isActive
      ? palette.selectionBorder
      : palette.isDark
        ? "rgba(255, 255, 255, 0.08)"
        : "rgba(17, 24, 39, 0.06)";
  const cardBorderWidth =
    isThreadMode && showActiveHighlight && isActive
      ? 1.5
      : StyleSheet.hairlineWidth;

  const locationSummary = [
    account?.displayName?.trim() || account?.emailAddress?.trim() || null,
    folderName,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <View
      style={[
        styles.expandedCard,
        {
          backgroundColor: palette.surface,
          borderColor: cardBorderColor,
          borderWidth: cardBorderWidth,
        },
      ]}
    >
      {/* Compact 2-line card header */}
      <Pressable
        onPress={() => {
          onActivate();
          if (isThreadMode && canCollapse && onCollapse) {
            if (Platform.OS === "ios") {
              void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
            }
            onCollapse();
          } else {
            setHeaderExpanded((prev) => !prev);
          }
        }}
        style={({ pressed }) => [
          styles.cardHeader,
          pressed ? styles.cardPressed : undefined,
        ]}
      >
        <View
          style={[
            styles.senderAvatar,
            { backgroundColor: senderAvatarColors.bg },
          ]}
        >
          <Text
            style={[styles.senderAvatarText, { color: senderAvatarColors.fg }]}
          >
            {getAvatarInitial(
              liveSummary.from.name?.trim() || liveSummary.from.address,
            )}
          </Text>
        </View>

        <View style={styles.senderMetaCol}>
          <View style={styles.metaTopRow}>
            <View style={styles.senderNameWrap}>
              <Text
                style={[styles.senderName, { color: palette.text }]}
                numberOfLines={1}
              >
                {senderDisplay}
              </Text>
              {liveSummary.isPriority && !liveSummary.isBlocked ? (
                <Ionicons
                  name="flash"
                  size={12}
                  color={
                    palette.isDark
                      ? "rgba(251, 191, 36, 0.85)"
                      : "rgba(217, 119, 6, 0.85)"
                  }
                />
              ) : null}
              {liveSummary.localOnly ? (
                <Ionicons
                  name="phone-portrait-outline"
                  size={12}
                  color={palette.textSubtle}
                />
              ) : null}
            </View>

            <View style={styles.headerTimeGroup}>
              {isThreadMode && !liveSummary.localOnly && liveSummary.isReplied ? (
                <Ionicons
                  name="return-up-back"
                  size={12}
                  color={
                    palette.isDark
                      ? "rgba(167, 139, 250, 0.85)"
                      : "rgba(124, 58, 237, 0.80)"
                  }
                />
              ) : isThreadMode &&
                !liveSummary.localOnly &&
                liveSummary.isForwarded ? (
                <Ionicons
                  name="return-up-forward"
                  size={12}
                  color={
                    palette.isDark
                      ? "rgba(251, 146, 60, 0.85)"
                      : "rgba(234, 88, 12, 0.80)"
                  }
                />
              ) : null}
              {liveSummary.isStarred ? (
                <Ionicons name="star" size={12} color={palette.starAmber} />
              ) : null}
              <Text
                style={[styles.dateText, { color: palette.textSubtle }]}
                numberOfLines={1}
              >
                {shortDateText}
              </Text>
            </View>
          </View>

          {/* Tapping the recipient line toggles details without collapsing a thread card */}
          <Pressable
            onPress={(ev) => {
              ev.stopPropagation?.();
              onActivate();
              setHeaderExpanded((prev) => !prev);
            }}
            hitSlop={6}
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
            style={styles.recipientSummaryRow}
          >
            <Text
              style={[styles.recipients, { color: palette.textMuted }]}
              numberOfLines={1}
            >
              {recipientSummaryText || liveSummary.from.address}
            </Text>
            <AnimatedChevron
              open={headerExpanded}
              size={13}
              color={palette.textSubtle}
              variant="down-up"
            />
          </Pressable>
        </View>
      </Pressable>

      {/* Distinct subject chip if this message changed subject mid-thread */}
      {isThreadMode && distinctSubject ? (
        <View style={styles.cardSubMetaIndent}>
          <Text
            selectable
            style={[styles.distinctCardHeading, { color: palette.textMuted }]}
          >
            {distinctSubject}
          </Text>
        </View>
      ) : null}

      {/* Single-mode replied/forwarded status note + inline "View conversation" link */}
      {replyForwardNote ? (
        <View style={[styles.cardSubMetaIndent, styles.replyNoteRow]}>
          <Ionicons
            name={replyForwardNote.icon}
            size={13}
            color={replyForwardNote.color}
          />
          <Text style={[styles.replyNoteText, { color: palette.textSubtle }]}>
            {replyForwardNote.text}
          </Text>
          {onSwitchToThread ? (
            <Pressable
              onPress={onSwitchToThread}
              hitSlop={6}
              accessibilityRole="button"
            >
              <Text
                style={[styles.viewConversationLink, { color: palette.primary }]}
              >
                {t("mail:reader.viewConversation", {
                  defaultValue: "View conversation",
                })}
              </Text>
            </Pressable>
          ) : null}
        </View>
      ) : null}

      {/* Per-card tags inside multi-message threads */}
      {showCardTags && liveSummary.tagIds && liveSummary.tagIds.length > 0 ? (
        <View style={styles.cardSubMetaIndent}>
          <FailureBoundary key={liveSummary.id} area="cardTags">
            <ReaderTagChips tagIds={liveSummary.tagIds} tagsById={tagsById} />
          </FailureBoundary>
        </View>
      ) : null}

      {/* Keep distinct Reply-To visible even when header details are collapsed */}
      {!headerExpanded && distinctReplyTo.length > 0 ? (
        <View style={styles.cardSubMetaIndent}>
          <Text
            selectable
            style={[styles.replyToHint, { color: palette.textSubtle }]}
            numberOfLines={1}
          >
            {t("mail:header.replyTo", { defaultValue: "Reply-To" })}:{" "}
            {distinctReplyTo.map(formatAddress).join(", ")}
          </Text>
        </View>
      ) : null}

      {/* Expandable two-column details grid (outside collapse trigger) */}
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
                {formatAddress(liveSummary.from)}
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

            {locationSummary ? (
              <View style={styles.detailMetaRow}>
                <Text
                  style={[
                    styles.detailMetaLabel,
                    { color: palette.textSubtle },
                  ]}
                >
                  {t("mail:reader.location", { defaultValue: "Location" })}
                </Text>
                <View style={styles.detailAccountWrap}>
                  {account?.color ? (
                    <View
                      style={[
                        styles.detailAccountBar,
                        { backgroundColor: account.color },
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
                    {locationSummary}
                  </Text>
                </View>
              </View>
            ) : null}
          </View>
        ) : null}
      </AnimatedCollapsible>

      {/* Unified soft status band (collapses to 0px height when both slots are empty) */}
      <View
        style={[
          styles.statusBand,
          { backgroundColor: palette.surfaceMuted },
        ]}
      >
        <FailureBoundary key={liveSummary.id} area="cardOtpStrip">
          <CardOtpStrip
            emailId={liveSummary.id}
            onEmailTrashed={onEmailTrashed}
          />
        </FailureBoundary>

        {showRemoteBanner ? (
          <View style={styles.statusBandRow}>
            <Ionicons
              name="shield-checkmark-outline"
              size={16}
              color={palette.textMuted}
            />
            <Text style={[styles.remoteText, { color: palette.textMuted }]}>
              {t("mail:remoteImagesBlocked", {
                defaultValue:
                  "Remote images are blocked to protect your privacy.",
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
      </View>

      {/* Auto-height isolated WebView body */}
      <View
        style={styles.bodyWrap}
        onLayout={(ev) => {
          const width = Math.round(ev.nativeEvent.layout.width);
          if (width <= 0) return;
          if (
            lastBodyWrapWidthRef.current !== null &&
            Math.abs(width - lastBodyWrapWidthRef.current) > 1
          ) {
            heightGuardRef.current.noteWidthChange();
          }
          lastBodyWrapWidthRef.current = width;
        }}
      >
        {bodyBusy && !prepared ? (
          <View style={[styles.bodyPlaceholder, { height: bodyHeight }]}>
            <ActivityIndicator color={palette.primary} />
          </View>
        ) : bodyError ? (
          <View style={styles.bodyErrorBox}>
            <Text style={[styles.errorText, { color: palette.textMuted }]}>
              {bodyError}
            </Text>
            <GlassButton
              compact
              active
              onPress={() => {
                setPrepared(null);
                setBodyError(null);
                setBodyRetryNonce((n) => n + 1);
              }}
              label={t("common:retry", { defaultValue: "Retry" })}
              accessibilityLabel={t("common:retry", { defaultValue: "Retry" })}
            />
          </View>
        ) : (
          <MailxBodyView
            autoHeight
            style={[styles.bodyWebView, { height: bodyHeight }]}
            bodyUrl={prepared?.bodyUrl ?? null}
            darkMode={mailBodyDark}
            bottomInset={0}
            onContentHeightChange={(ev) => {
              const result = heightGuardRef.current.accept(ev.nativeEvent.height);
              if (!result.accept) return;
              setCachedMobileBodyHeight(cacheKey, result.height);
              setBodyHeight((prev) =>
                Math.abs(prev - result.height) >= 1 ? result.height : prev,
              );
            }}
            onLinkPress={(ev) => {
              const { emailId, token, index } = ev.nativeEvent;
              void handleLinkPress(emailId, token, index);
            }}
            onBodyError={(ev) => {
              setPrepared(null);
              setBodyError(ev.nativeEvent.message);
            }}
          />
        )}
      </View>

      {/* In-card semantic attachments list */}
      {visibleAttachments.length > 0 ? (
        <View style={styles.attachmentsList}>
          {visibleAttachments.map((att) => {
            const busy = attachmentBusyId === att.id;
            const kind = classifyAttachmentKind(att.filename, att.mimeType);
            const visuals = getAttachmentVisuals(kind, palette.isDark);
            const displayFilename = formatMiddleEllipsisFilename(
              att.filename,
              28,
            );
            return (
              <View
                key={att.id}
                style={[
                  styles.attachmentRow,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                <Pressable
                  onPress={() => void handleAttachment(att, "preview")}
                  style={({ pressed }) => [
                    styles.attachmentMain,
                    pressed ? styles.cardPressed : undefined,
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
                <GlassButton
                  compact
                  variant="ghost"
                  onPress={() => void handleAttachment(att, "share")}
                  accessibilityLabel={t("common:share", {
                    defaultValue: "Share",
                  })}
                  icon={
                    <Ionicons
                      name="share-outline"
                      size={17}
                      color={palette.textMuted}
                    />
                  }
                />
              </View>
            );
          })}
        </View>
      ) : null}

      {/* Per-card compact icon-only quick-respond strip ONLY in multi-message thread mode */}
      {isThreadMode ? (
        <View style={styles.cardQuickReplyRow}>
          <GlassButton
            compact
            variant="ghost"
            onPress={() => {
              onActivate();
              onRespond(liveSummary.id, "reply");
            }}
            accessibilityLabel={t("mail:actions.reply", {
              defaultValue: "Reply",
            })}
            icon={
              <Ionicons
                name="arrow-undo-outline"
                size={18}
                color={palette.textMuted}
              />
            }
          />
          {recipientCount > 1 ? (
            <GlassButton
              compact
              variant="ghost"
              onPress={() => {
                onActivate();
                onRespond(liveSummary.id, "replyAll");
              }}
              accessibilityLabel={t("mail:actions.replyAll", {
                defaultValue: "Reply All",
              })}
              icon={
                <Ionicons
                  name="people-outline"
                  size={18}
                  color={palette.textMuted}
                />
              }
            />
          ) : null}
          <GlassButton
            compact
            variant="ghost"
            onPress={() => {
              onActivate();
              onRespond(liveSummary.id, "forward");
            }}
            accessibilityLabel={t("mail:actions.forward", {
              defaultValue: "Forward",
            })}
            icon={
              <Ionicons
                name="arrow-redo-outline"
                size={18}
                color={palette.textMuted}
              />
            }
          />
        </View>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  tagChipsRow: {
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    gap: 6,
  },
  tagChip: {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    paddingHorizontal: 8,
    paddingVertical: 3,
    borderRadius: 6,
    maxWidth: 160,
  },
  tagDot: {
    width: 6,
    height: 6,
    borderRadius: 3,
    flexShrink: 0,
  },
  tagChipText: {
    fontSize: 12,
    fontWeight: "500",
    flexShrink: 1,
  },
  collapsedCard: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 14,
    paddingVertical: 12,
    borderRadius: 16,
    borderWidth: StyleSheet.hairlineWidth,
  },
  collapsedAvatar: {
    width: 34,
    height: 34,
    borderRadius: 17,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  collapsedAvatarText: {
    fontSize: 14,
    fontWeight: "600",
  },
  collapsedContent: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  collapsedTopRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  collapsedSender: {
    flex: 1,
    minWidth: 0,
    fontSize: 14.5,
  },
  collapsedSenderUnread: {
    fontWeight: "600",
  },
  collapsedSenderRead: {
    fontWeight: "500",
  },
  collapsedMetaRight: {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    flexShrink: 0,
  },
  collapsedTime: {
    fontSize: 12,
    fontVariant: ["tabular-nums"],
  },
  collapsedUnreadDot: {
    width: 7,
    height: 7,
    borderRadius: 3.5,
  },
  collapsedPreviewRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    minWidth: 0,
  },
  distinctSubjectChip: {
    paddingHorizontal: 6,
    paddingVertical: 1,
    borderRadius: 4,
    maxWidth: "42%",
    flexShrink: 0,
  },
  distinctSubjectText: {
    fontSize: 11,
    fontWeight: "500",
  },
  collapsedPreview: {
    flex: 1,
    minWidth: 0,
    fontSize: 13,
  },
  expandedCard: {
    borderRadius: 16,
    overflow: "hidden",
  },
  cardPressed: {
    opacity: 0.78,
  },
  cardHeader: {
    flexDirection: "row",
    alignItems: "center",
    gap: 11,
    paddingHorizontal: 14,
    paddingTop: 13,
    paddingBottom: 9,
  },
  senderAvatar: {
    width: 38,
    height: 38,
    borderRadius: 19,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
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
  metaTopRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  senderNameWrap: {
    flex: 1,
    minWidth: 0,
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
  },
  senderName: {
    flexShrink: 1,
    fontSize: 15,
    fontWeight: "600",
  },
  headerTimeGroup: {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    flexShrink: 0,
  },
  dateText: {
    fontSize: 12,
    fontVariant: ["tabular-nums"],
  },
  recipientSummaryRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
    alignSelf: "flex-start",
    maxWidth: "100%",
  },
  recipients: {
    flexShrink: 1,
    fontSize: 13,
  },
  cardSubMetaIndent: {
    paddingLeft: 63,
    paddingRight: 14,
    paddingBottom: 6,
  },
  distinctCardHeading: {
    fontSize: 12.5,
    fontWeight: "500",
  },
  replyNoteRow: {
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    gap: 5,
  },
  replyNoteText: {
    fontSize: 12,
    fontWeight: "400",
  },
  viewConversationLink: {
    fontSize: 12,
    fontWeight: "500",
    marginLeft: 2,
  },
  replyToHint: {
    fontSize: 12,
  },
  detailMetaCard: {
    marginHorizontal: 12,
    marginBottom: 8,
    borderRadius: 12,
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
    width: 56,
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
  statusBand: {
    marginHorizontal: 12,
    borderRadius: 12,
    overflow: "hidden",
  },
  statusBandRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
    paddingHorizontal: 12,
    paddingVertical: 9,
  },
  otpLeft: {
    flexDirection: "row",
    alignItems: "baseline",
    gap: 8,
    flex: 1,
    minWidth: 0,
  },
  otpLabel: {
    fontSize: 12.5,
    fontWeight: "500",
  },
  otpCode: {
    fontSize: 17,
    fontWeight: "700",
    fontFamily: Platform.OS === "ios" ? "Menlo" : "monospace",
    letterSpacing: 1,
  },
  remoteText: {
    flex: 1,
    fontSize: 12,
    lineHeight: 17,
  },
  bodyWrap: {
    width: "100%",
  },
  bodyPlaceholder: {
    width: "100%",
    alignItems: "center",
    justifyContent: "center",
  },
  bodyErrorBox: {
    paddingHorizontal: 20,
    paddingVertical: 24,
    alignItems: "center",
    justifyContent: "center",
    gap: 12,
  },
  errorText: {
    fontSize: 13.5,
    textAlign: "center",
  },
  bodyWebView: {
    width: "100%",
  },
  attachmentsList: {
    paddingHorizontal: 12,
    paddingTop: 2,
    paddingBottom: 12,
    gap: 8,
  },
  attachmentRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingLeft: 10,
    paddingRight: 6,
    paddingVertical: 8,
    borderRadius: 12,
  },
  attachmentMain: {
    flex: 1,
    minWidth: 0,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  attachmentIconBadge: {
    width: 34,
    height: 34,
    borderRadius: 10,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  attachmentTextWrap: {
    flex: 1,
    minWidth: 0,
    gap: 1,
  },
  attachmentName: {
    fontSize: 13,
    fontWeight: "600",
  },
  attachmentSize: {
    fontSize: 11,
  },
  cardQuickReplyRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "flex-end",
    paddingHorizontal: 10,
    paddingBottom: 8,
    gap: 2,
  },
});
