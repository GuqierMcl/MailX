import React, { useCallback, useLayoutEffect, useMemo, useRef } from "react";
import {
  Image,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import * as Haptics from "expo-haptics";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import Animated, {
  cancelAnimation,
  runOnJS,
  useAnimatedStyle,
  useSharedValue,
  withSpring,
} from "react-native-reanimated";
import { useTranslation } from "react-i18next";

import type {
  Account,
  EmailSummary,
  ListDensity,
  MailboxLabel,
  MailTag,
  PreviewLines,
  SwipeAction,
  TagIndicatorStyle,
} from "@mailx/generated/accounts";

import { FailureBoundary } from "@/components/FailureBoundary";
import { findMobileProvider } from "@/features/accounts/providers";
import {
  HighlightedSnippet,
  HighlightedText,
} from "@/features/mail/HighlightedText";
import {
  computeMailRowSwipeTranslation,
  MAIL_ROW_SWIPE_ACTIVE_X,
  MAIL_ROW_SWIPE_COMMIT_OFFSET,
  MAIL_ROW_SWIPE_DISABLED_FAIL_X,
  MAIL_ROW_SWIPE_FAIL_Y,
  nextMailRowSwipeArmedDirection,
  resolveCommittedMailRowSwipeDirection,
  type MailRowSwipeArmedDirection,
  type MailRowSwipeDirection,
} from "@/lib/mail-row-swipe";
import { SenderAvatar } from "@/features/mail/SenderAvatar";
import type { ListVerificationCodesController } from "@/features/mail/useListVerificationCodes";
import { VerificationCodeChip } from "@/features/mail/VerificationCodeChip";
import {
  getAvatarInitial,
  getTintedAvatarColors,
} from "@/lib/avatar";
import {
  effectiveInboxTime,
  formatMobileMailTime,
  formatScheduledWakeTime,
  type DateGroupKey,
} from "@/lib/date-groups";
import {
  formatSentRecipientsLabel,
  getAccountInlineColors,
  getMailRowMetrics,
  getTagPillColors,
  parseHexRgb,
  resolveRowCounterpart,
  resolveRowTagDisplay,
  resolveThreadParticipants,
} from "@/lib/mail-card-helpers";
import type { HighlightTerm } from "@/lib/search-highlight";
import { useMailxTheme } from "@/theme/theme-context";
import { DEFAULT_TAG_COLOR_HEX } from "@/theme/tokens";

export type SupportedMobileSwipeAction =
  | "read"
  | "archive"
  | "star"
  | "snooze"
  | "setAside"
  | "delete";

export function normalizeMobileSwipeAction(
  action: SwipeAction | undefined,
  fallback: SupportedMobileSwipeAction,
): SupportedMobileSwipeAction | null {
  switch (action) {
    case "none":
      return null;
    case "read":
    case "archive":
    case "star":
    case "snooze":
    case "setAside":
    case "delete":
      return action;
    default:
      return fallback;
  }
}

export interface MailRowProps {
  email: EmailSummary;
  group: DateGroupKey;
  groupByDate: boolean;
  account?: Account;
  showAccountIndicator: boolean;
  mailboxLabel: MailboxLabel;
  listDensity: ListDensity;
  previewLines: PreviewLines;
  showDividerAfter: boolean;
  showOfflineMarker: boolean;
  isSentFolder?: boolean;
  isSnoozedView?: boolean;
  isSetAsideView?: boolean;
  isArchivedView?: boolean;
  tagIndicator?: TagIndicatorStyle;
  tagsById?: ReadonlyMap<string, MailTag>;
  activeTagId?: string | null;
  highlightTerms?: readonly HighlightTerm[];
  verificationCodes?: ListVerificationCodesController;
  selectionMode: boolean;
  selected: boolean;
  swipeLeftAction: SupportedMobileSwipeAction | null;
  swipeRightAction: SupportedMobileSwipeAction | null;
  onPress: (email: EmailSummary) => void;
  onLongPress: (email: EmailSummary) => void;
  onToggleSelect?: (email: EmailSummary) => void;
  onSwipeAction: (
    email: EmailSummary,
    action: SupportedMobileSwipeAction,
  ) => void;
}

function senderLabel(email: EmailSummary): string {
  return email.from?.name?.trim() || email.from?.address || "(Unknown)";
}

export function MailRow({
  email,
  group,
  groupByDate,
  account,
  showAccountIndicator,
  mailboxLabel,
  listDensity,
  previewLines,
  showDividerAfter,
  showOfflineMarker,
  isSentFolder = false,
  isSnoozedView = false,
  isSetAsideView = false,
  isArchivedView = false,
  tagIndicator = "dotAndName",
  tagsById,
  activeTagId = null,
  highlightTerms,
  verificationCodes,
  selectionMode,
  selected,
  swipeLeftAction,
  swipeRightAction,
  onPress,
  onLongPress,
  onToggleSelect,
  onSwipeAction,
}: MailRowProps) {
  const { t, i18n } = useTranslation();
  const { palette } = useMailxTheme();
  const translateX = useSharedValue(0);
  const anchorX = useSharedValue(0);
  const armedDirection = useSharedValue<MailRowSwipeArmedDirection>(0);
  const didActivate = useSharedValue(false);
  const swipeSuppressUntilRef = useRef(0);

  const metrics = getMailRowMetrics(listDensity, previewLines);
  const threadGroup = email.threadGroup ?? null;
  const hasServerMember =
    threadGroup && threadGroup.members.length > 0
      ? threadGroup.members.some((member) => !member.localOnly)
      : !email.localOnly;
  const rowLocalOnly = !hasServerMember && email.localOnly;
  const sentParts = isSentFolder
    ? formatSentRecipientsLabel(email.to, {
        noRecipients: t("mail:draftsView.noRecipients", {
          defaultValue: "(No recipients)",
        }),
        single: (name) =>
          t("mail:sentToSingle", { name, defaultValue: `To: ${name}` }),
        many: (name, total, more) =>
          t("mail:sentToMany", {
            name,
            total,
            more,
            defaultValue: `To: ${name} & ${more} more`,
          }),
      })
    : null;
  const plainSender = senderLabel(email);
  const {
    label: avatarLabel,
    seed: avatarSeed,
    address: counterpartAddress,
  } = resolveRowCounterpart(email, isSentFolder);
  const threadParticipants = !isSentFolder
    ? resolveThreadParticipants(
        threadGroup,
        t("mail:reader.me", { defaultValue: "Me" }),
      )
    : null;
  const threadCount =
    threadGroup && threadGroup.total > 1 ? threadGroup.total : null;

  const showSnoozedTime = Boolean(isSnoozedView && email.snoozedUntil);
  const timeText = showSnoozedTime
    ? formatScheduledWakeTime(email.snoozedUntil, i18n.language)
    : formatMobileMailTime({
        isoDate: effectiveInboxTime(email.receivedAt, email.snoozeAwakenedAt),
        group,
        groupByDate,
        locale: i18n.language,
        labels: {
          justNow: t("mail:justNow", { defaultValue: "Just now" }),
          minutesAgo: (count) =>
            t("mail:minutesAgo", { count, defaultValue: `${count}m ago` }),
          yesterday: t("mail:yesterday", { defaultValue: "Yesterday" }),
        },
      });

  const isUnread = threadGroup ? threadGroup.unread > 0 : !email.isRead;
  const showReplied =
    !rowLocalOnly && !(isSentFolder && threadGroup) && Boolean(email.isReplied);
  const showForwardedOnly =
    !rowLocalOnly && !showReplied && Boolean(email.isForwarded);
  const effectiveSwipeLeft =
    rowLocalOnly && swipeLeftAction !== "delete" ? null : swipeLeftAction;
  const effectiveSwipeRight =
    rowLocalOnly && swipeRightAction !== "delete" ? null : swipeRightAction;
  const showPriority = Boolean(email.isPriority && !email.isBlocked);
  const showAccountName =
    showAccountIndicator && mailboxLabel === "name" && Boolean(account);
  const showAccountBar =
    showAccountIndicator && mailboxLabel === "bar" && Boolean(account?.color);
  const showAccountIcon =
    showAccountIndicator &&
    mailboxLabel === "icon" &&
    Boolean(account) &&
    !selected;

  const accountInlineColors = showAccountName
    ? getAccountInlineColors(account?.color, palette.isDark, palette.textSubtle)
    : null;
  const tagDisplay = resolveRowTagDisplay(
    email.tagIds,
    tagsById,
    activeTagId,
    tagIndicator,
  );
  const primaryTag = tagDisplay.primary;
  const primaryTagColors = primaryTag
    ? getTagPillColors(primaryTag.color, palette.isDark)
    : null;

  const canShowOtpChip =
    !selectionMode && !rowLocalOnly && Boolean(verificationCodes);

  const showOfflineBadge =
    showOfflineMarker && email.offlineState === "offlineReady";
  const subjectText =
    email.subject?.trim() ||
    t("mail:noSubject", { defaultValue: "(No subject)" });

  const renderAccountBadge = () => {
    if (!showAccountIcon || !account) return null;
    const badgeSize = metrics.mailboxBadgeSize;
    const provider = findMobileProvider(account.providerId);
    const hasLogo = account.useProviderIcon !== false && Boolean(provider.logo);
    const ringColor = account.color ?? palette.border;
    const badgeColors = getTintedAvatarColors(
      account.emailAddress || account.displayName,
      palette.isDark,
    );

    return (
      <View
        pointerEvents="none"
        style={[
          styles.accountBadgeOuter,
          {
            width: badgeSize + 2,
            height: badgeSize + 2,
            borderRadius: (badgeSize + 2) / 2,
            backgroundColor: palette.surface,
          },
        ]}
      >
        <View
          style={[
            styles.accountBadgeInner,
            {
              width: badgeSize,
              height: badgeSize,
              borderRadius: badgeSize / 2,
              borderColor: ringColor,
              backgroundColor: hasLogo ? palette.logoBadgeBg : badgeColors.bg,
            },
          ]}
        >
          {hasLogo ? (
            <Image
              source={provider.logo!}
              style={{
                width: badgeSize - 5,
                height: badgeSize - 5,
                borderRadius:
                  provider.logoShape === "launcher"
                    ? Math.round((badgeSize - 5) * 0.24)
                    : 0,
              }}
              resizeMode="contain"
            />
          ) : (
            <Text
              style={[
                styles.accountBadgeInitial,
                {
                  color: badgeColors.fg,
                  fontSize: Math.max(8, Math.round(badgeSize * 0.5)),
                },
              ]}
            >
              {getAvatarInitial(account.displayName || account.emailAddress)}
            </Text>
          )}
        </View>
      </View>
    );
  };

  const canSwipeLeft = Boolean(effectiveSwipeLeft);
  const canSwipeRight = Boolean(effectiveSwipeRight);
  const swipeTargetRef = useRef({
    email,
    effectiveSwipeLeft,
    effectiveSwipeRight,
    onSwipeAction,
  });
  swipeTargetRef.current = {
    email,
    effectiveSwipeLeft,
    effectiveSwipeRight,
    onSwipeAction,
  };

  const markSwipeActive = useCallback(() => {
    swipeSuppressUntilRef.current = Number.POSITIVE_INFINITY;
  }, []);

  const markSwipeFinished = useCallback(() => {
    swipeSuppressUntilRef.current = Date.now() + 180;
  }, []);

  const fireThresholdHaptic = useCallback(() => {
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
  }, []);

  const commitSwipe = useCallback((direction: MailRowSwipeDirection) => {
    const target = swipeTargetRef.current;
    const action =
      direction === "right"
        ? target.effectiveSwipeRight
        : target.effectiveSwipeLeft;
    if (!action) return;
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    }
    target.onSwipeAction(target.email, action);
  }, []);

  useLayoutEffect(() => {
    cancelAnimation(translateX);
    translateX.value = 0;
    anchorX.value = 0;
    armedDirection.value = 0;
    didActivate.value = false;
    swipeSuppressUntilRef.current = 0;
  }, [
    anchorX,
    armedDirection,
    canSwipeLeft,
    canSwipeRight,
    didActivate,
    email.id,
    selectionMode,
    translateX,
  ]);

  const panGesture = useMemo(() => {
    let gesture = Gesture.Pan()
      .maxPointers(1)
      .failOffsetY([-MAIL_ROW_SWIPE_FAIL_Y, MAIL_ROW_SWIPE_FAIL_Y]);

    if (canSwipeLeft && canSwipeRight) {
      gesture = gesture.activeOffsetX([
        -MAIL_ROW_SWIPE_ACTIVE_X,
        MAIL_ROW_SWIPE_ACTIVE_X,
      ]);
    } else if (canSwipeLeft) {
      gesture = gesture
        .activeOffsetX(-MAIL_ROW_SWIPE_ACTIVE_X)
        .failOffsetX(MAIL_ROW_SWIPE_DISABLED_FAIL_X);
    } else if (canSwipeRight) {
      gesture = gesture
        .activeOffsetX(MAIL_ROW_SWIPE_ACTIVE_X)
        .failOffsetX(-MAIL_ROW_SWIPE_DISABLED_FAIL_X);
    }

    return gesture
      .onStart((event) => {
        cancelAnimation(translateX);
        anchorX.value = event.translationX;
        armedDirection.value = 0;
        didActivate.value = true;
        runOnJS(markSwipeActive)();
      })
      .onUpdate((event) => {
        const next = computeMailRowSwipeTranslation(
          event.translationX - anchorX.value,
          canSwipeLeft,
          canSwipeRight,
        );
        translateX.value = next;
        const nextArmed = nextMailRowSwipeArmedDirection(
          next,
          armedDirection.value,
        );
        if (nextArmed !== armedDirection.value) {
          armedDirection.value = nextArmed;
          if (nextArmed !== 0) {
            runOnJS(fireThresholdHaptic)();
          }
        }
      })
      .onEnd((event) => {
        const direction = resolveCommittedMailRowSwipeDirection(
          translateX.value,
          event.velocityX,
          canSwipeLeft,
          canSwipeRight,
        );
        if (direction) {
          runOnJS(commitSwipe)(direction);
        }
      })
      .onFinalize(() => {
        armedDirection.value = 0;
        if (translateX.value !== 0) {
          translateX.value = withSpring(0, {
            damping: 28,
            stiffness: 340,
            mass: 0.8,
          });
        }
        if (didActivate.value) {
          didActivate.value = false;
          runOnJS(markSwipeFinished)();
        }
      });
  }, [
    anchorX,
    armedDirection,
    canSwipeLeft,
    canSwipeRight,
    commitSwipe,
    didActivate,
    fireThresholdHaptic,
    markSwipeActive,
    markSwipeFinished,
    translateX,
  ]);

  const cardAnimatedStyle = useAnimatedStyle(() => ({
    transform: [{ translateX: translateX.value }],
  }));

  const leftPaneAnimatedStyle = useAnimatedStyle(() => ({
    opacity: translateX.value > 0.5 ? 1 : 0,
  }));

  const rightPaneAnimatedStyle = useAnimatedStyle(() => ({
    opacity: translateX.value < -0.5 ? 1 : 0,
  }));

  const leftActionIconAnimatedStyle = useAnimatedStyle(() => {
    const progress = Math.min(
      1,
      Math.max(0, translateX.value / MAIL_ROW_SWIPE_COMMIT_OFFSET),
    );
    const scale =
      0.86 + progress * 0.16 + (armedDirection.value === 1 ? 0.06 : 0);
    return { transform: [{ scale }] };
  });

  const rightActionIconAnimatedStyle = useAnimatedStyle(() => {
    const progress = Math.min(
      1,
      Math.max(0, -translateX.value / MAIL_ROW_SWIPE_COMMIT_OFFSET),
    );
    const scale =
      0.86 + progress * 0.16 + (armedDirection.value === -1 ? 0.06 : 0);
    return { transform: [{ scale }] };
  });

  const renderActionPane = (
    action: SupportedMobileSwipeAction,
    align: "left" | "right",
  ) => {
    let bg = palette.primary;
    let iconName: keyof typeof Ionicons.glyphMap = "mail-open-outline";
    let label = "";

    switch (action) {
      case "read":
        bg = palette.unreadDot;
        iconName = email.isRead ? "mail-unread-outline" : "mail-open-outline";
        label = email.isRead
          ? t("mail:actions.markUnread", { defaultValue: "Unread" })
          : t("mail:actions.markRead", { defaultValue: "Read" });
        break;
      case "archive":
        bg = palette.archiveTeal;
        iconName = "archive-outline";
        label = email.archived
          ? t("mail:actions.unarchive", { defaultValue: "Inbox" })
          : t("mail:actions.archive", { defaultValue: "Archive" });
        break;
      case "star":
        bg = palette.starAmber;
        iconName = email.isStarred ? "star-outline" : "star";
        label = email.isStarred
          ? t("mail:actions.unstar", { defaultValue: "Unstar" })
          : t("mail:actions.star", { defaultValue: "Star" });
        break;
      case "snooze":
        bg = palette.snoozeOrange;
        iconName = "time-outline";
        label = t("mail:snooze.title", { defaultValue: "Snooze" });
        break;
      case "setAside":
        bg = palette.setAsideViolet;
        iconName = isSetAsideView ? "file-tray-outline" : "bookmark-outline";
        label = isSetAsideView
          ? t("mail:snooze.unsetAside", { defaultValue: "Inbox" })
          : t("mail:snooze.setAside", { defaultValue: "Set aside" });
        break;
      case "delete":
        bg = palette.destructive;
        iconName = "trash-outline";
        label = t("mail:actions.delete", { defaultValue: "Delete" });
        break;
    }

    return (
      <View
        style={[
          styles.swipeAction,
          {
            backgroundColor: bg,
            alignItems: align === "left" ? "flex-start" : "flex-end",
          },
        ]}
      >
        <Animated.View
          style={[
            styles.swipeActionInner,
            align === "left"
              ? leftActionIconAnimatedStyle
              : rightActionIconAnimatedStyle,
          ]}
        >
          <Ionicons name={iconName} size={20} color={palette.onBrand} />
          <Text
            style={[styles.swipeActionLabel, { color: palette.onBrand }]}
            numberOfLines={1}
          >
            {label}
          </Text>
        </Animated.View>
      </View>
    );
  };

  const pressedBg = palette.rowPressBg;

  const rowBody = (
    <Pressable
      onPress={() => {
        if (Date.now() < swipeSuppressUntilRef.current) return;
        onPress(email);
      }}
      onLongPress={() => {
        if (Date.now() < swipeSuppressUntilRef.current) return;
        if (Platform.OS === "ios") {
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
        }
        onLongPress(email);
      }}
      delayLongPress={320}
      style={({ pressed }) => [
        styles.row,
        {
          paddingVertical: metrics.paddingVertical,
          backgroundColor: selected
            ? palette.selectionBg
            : pressed
              ? pressedBg
              : palette.surface,
          borderColor: selected ? palette.selectionBorder : "transparent",
        },
      ]}
      accessibilityRole={selectionMode ? "checkbox" : "button"}
      accessibilityState={selectionMode ? { checked: selected } : undefined}
      accessibilityLabel={`${isUnread ? "Unread, " : ""}${sentParts ? sentParts.full : plainSender}, ${subjectText}`}
    >
      {/* Account color bar on leading edge (`mailboxLabel === "bar"`) */}
      {showAccountBar && account?.color ? (
        <View
          pointerEvents="none"
          style={[
            styles.accountBar,
            { backgroundColor: account.color },
          ]}
        />
      ) : null}

      {/* Pure 12pt unread-dot narrow strip centered vertically with the avatar */}
      <View style={styles.unreadColumn}>
        {isUnread ? (
          <View
            style={[styles.unreadDot, { backgroundColor: palette.unreadDot }]}
          />
        ) : null}
      </View>

      {/* Vertically centered tappable sender avatar (direct entry to multi-select) */}
      <View style={styles.avatarSlot}>
        <Pressable
          onPress={(ev) => {
            if (Date.now() < swipeSuppressUntilRef.current) return;
            ev.stopPropagation?.();
            if (Platform.OS === "ios") {
              void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
            }
            (onToggleSelect ?? onLongPress)(email);
          }}
          hitSlop={6}
          accessibilityRole="checkbox"
          accessibilityState={{ checked: selected }}
          accessibilityLabel={sentParts ? sentParts.full : plainSender}
          style={({ pressed }) => [
            styles.avatar,
            pressed ? styles.avatarPressed : undefined,
          ]}
        >
          <SenderAvatar
            accountId={email.accountId}
            address={counterpartAddress}
            label={avatarLabel}
            seed={avatarSeed}
            size={metrics.avatarSize}
            fontSize={listDensity === "compact" ? 13.5 : 15}
            selected={selected}
          />
        </Pressable>
        {renderAccountBadge()}
      </View>

      {/* Main text content */}
      <View style={[styles.content, { gap: metrics.contentGap }]}>
        {/* Line 1: Sender / Recipient + inline account tag + status markers + calm timestamp */}
        <View style={styles.topLine}>
          <View style={styles.senderStream}>
            {sentParts ? (
              <Text
                style={[
                  styles.sender,
                  isUnread ? styles.senderUnread : styles.senderRead,
                  { color: palette.text },
                ]}
                numberOfLines={1}
              >
                {sentParts.prefix}
                {sentParts.primaryName ? (
                  <HighlightedText
                    text={sentParts.primaryName}
                    terms={highlightTerms}
                  />
                ) : null}
                {sentParts.suffix}
              </Text>
            ) : threadParticipants ? (
              <Text
                style={[styles.sender, { color: palette.text }]}
                numberOfLines={1}
              >
                {threadParticipants.items.map((participant, idx) => (
                  <React.Fragment key={participant.key}>
                    {idx > 0 ? (
                      <Text
                        style={[
                          styles.senderRead,
                          { color: palette.textMuted },
                        ]}
                      >
                        {", "}
                      </Text>
                    ) : null}
                    {participant.insertEllipsisBefore ? (
                      <Text
                        style={[
                          styles.senderRead,
                          { color: palette.textMuted },
                        ]}
                      >
                        {"…, "}
                      </Text>
                    ) : null}
                    <HighlightedText
                      text={participant.label}
                      terms={highlightTerms}
                      style={
                        participant.hasUnread
                          ? styles.senderUnread
                          : styles.senderRead
                      }
                    />
                  </React.Fragment>
                ))}
                {threadParticipants.trailingEllipsis ? (
                  <Text
                    style={[styles.senderRead, { color: palette.textMuted }]}
                  >
                    {", …"}
                  </Text>
                ) : null}
              </Text>
            ) : (
              <HighlightedText
                text={plainSender}
                terms={highlightTerms}
                style={[
                  styles.sender,
                  isUnread ? styles.senderUnread : styles.senderRead,
                  { color: palette.text },
                ]}
                numberOfLines={1}
              />
            )}

            {threadCount !== null ? (
              <View
                accessibilityLabel={t("mail:threadCountBadge", {
                  count: threadCount,
                  defaultValue: `${threadCount} messages`,
                })}
                style={[
                  styles.threadCountBadge,
                  {
                    backgroundColor:
                      (threadGroup?.unread ?? 0) > 0
                        ? palette.selectionBg
                        : palette.subtlePillBg,
                  },
                ]}
              >
                <Text
                  style={[
                    styles.threadCountText,
                    {
                      color:
                        (threadGroup?.unread ?? 0) > 0
                          ? palette.controlActiveText
                          : palette.textMuted,
                      fontWeight: (threadGroup?.unread ?? 0) > 0 ? "600" : "500",
                    },
                  ]}
                  numberOfLines={1}
                >
                  {threadCount}
                </Text>
              </View>
            ) : null}

            {showAccountName && account && accountInlineColors ? (
              <View style={styles.accountInline}>
                <View
                  style={[
                    styles.accountInlineBar,
                    { backgroundColor: accountInlineColors.bar },
                  ]}
                />
                <Text
                  style={[
                    styles.accountInlineText,
                    { color: accountInlineColors.text },
                  ]}
                  numberOfLines={1}
                >
                  {account.displayName || account.emailAddress}
                </Text>
              </View>
            ) : null}

            {rowLocalOnly ? (
              <Ionicons
                name="phone-portrait-outline"
                size={12}
                color={palette.textSubtle}
                style={styles.inlineMarkerIcon}
              />
            ) : null}

            {email.archived && !isArchivedView ? (
              <Text
                style={[styles.archivedTag, { color: palette.textSubtle }]}
                numberOfLines={1}
              >
                {t("mail:archivedMarker", { defaultValue: "Archived" })}
              </Text>
            ) : null}

            {email.snoozePending ? (
              <View
                style={[
                  styles.snoozePendingBadge,
                  { backgroundColor: palette.warningBg },
                ]}
              >
                <Ionicons
                  name="time-outline"
                  size={10.5}
                  color={palette.warning}
                />
                <Text
                  style={[
                    styles.snoozePendingText,
                    { color: palette.warning },
                  ]}
                  numberOfLines={1}
                >
                  {t("mail:snoozeAwakenedBadge", { defaultValue: "Snoozed" })}
                </Text>
              </View>
            ) : null}
          </View>

          <View style={styles.timeWrap}>
            {showSnoozedTime ? (
              <Ionicons
                name="time-outline"
                size={12}
                color={palette.primary}
              />
            ) : null}
            <Text
              style={[
                styles.time,
                {
                  color: showSnoozedTime
                    ? palette.primary
                    : palette.textSubtle,
                },
              ]}
              numberOfLines={1}
            >
              {timeText}
            </Text>
          </View>
        </View>

        {/* Line 2: Desktop-aligned subject token order */}
        <View style={styles.subjectLine}>
          {showReplied ? (
            <Ionicons
              name="return-up-back"
              size={13}
              color={palette.repliedIcon}
              style={styles.subjectPrefixIcon}
            />
          ) : showForwardedOnly ? (
            <Ionicons
              name="return-up-forward"
              size={13}
              color={palette.forwardedIcon}
              style={styles.subjectPrefixIcon}
            />
          ) : null}

          {showPriority ? (
            <Ionicons
              name="flash"
              size={12}
              color={palette.priorityIcon}
              style={styles.subjectPrefixIcon}
            />
          ) : null}

          {email.isStarred ? (
            <Ionicons
              name="star"
              size={13}
              color={palette.starAmber}
              style={styles.subjectPrefixIcon}
            />
          ) : null}

          {tagDisplay.mode === "dotOnly" && tagDisplay.dots.length > 0 ? (
            <View style={styles.tagGroup}>
              {tagDisplay.dots.map((tag) => {
                const dotColor = parseHexRgb(tag.color)
                  ? tag.color.trim()
                  : DEFAULT_TAG_COLOR_HEX;
                return (
                  <View
                    key={tag.id}
                    style={[styles.tagDotOnly, { backgroundColor: dotColor }]}
                  />
                );
              })}
              {tagDisplay.overflow > 0 ? (
                <View
                  style={[
                    styles.tagOverflowPill,
                    { backgroundColor: palette.subtlePillBg },
                  ]}
                >
                  <Text
                    style={[
                      styles.tagOverflowText,
                      { color: palette.textSubtle },
                    ]}
                  >
                    +{tagDisplay.overflow}
                  </Text>
                </View>
              ) : null}
            </View>
          ) : primaryTag && primaryTagColors ? (
            <View style={styles.tagGroup}>
              <View
                style={[
                  styles.tagPill,
                  { backgroundColor: primaryTagColors.bg },
                ]}
              >
                <View
                  style={[
                    styles.tagDot,
                    { backgroundColor: primaryTagColors.dot },
                  ]}
                />
                <Text
                  style={[
                    styles.tagPillText,
                    { color: primaryTagColors.text },
                  ]}
                  numberOfLines={1}
                >
                  {primaryTag.name}
                </Text>
              </View>
              {tagDisplay.overflow > 0 ? (
                <View
                  style={[
                    styles.tagOverflowPill,
                    { backgroundColor: palette.subtlePillBg },
                  ]}
                >
                  <Text
                    style={[
                      styles.tagOverflowText,
                      { color: palette.textSubtle },
                    ]}
                  >
                    +{tagDisplay.overflow}
                  </Text>
                </View>
              ) : null}
            </View>
          ) : null}

          <HighlightedText
            text={subjectText}
            terms={highlightTerms}
            style={[
              styles.subject,
              { color: isUnread ? palette.text : palette.textMuted },
            ]}
            numberOfLines={1}
          />

          {email.hasAttachment ? (
            <Ionicons
              name="attach-outline"
              size={14}
              color={palette.textSubtle}
              style={styles.trailingIcon}
            />
          ) : null}

          {previewLines === "none" && canShowOtpChip && verificationCodes ? (
            <FailureBoundary key={email.id} area="verificationCodeChip">
              <VerificationCodeChip
                emailId={email.id}
                isRead={email.isRead}
                verification={verificationCodes}
              />
            </FailureBoundary>
          ) : null}

          {showOfflineBadge ? (
            <Ionicons
              name="checkmark-circle"
              size={13}
              color={palette.offlineGreen}
              style={styles.offlineIcon}
            />
          ) : null}
        </View>

        {/* Line 3: Preview row (omitted cleanly when `previewLines === "none"`) */}
        {previewLines !== "none" ? (
          <View
            style={[
              styles.previewRow,
              { minHeight: metrics.previewMinHeight },
            ]}
          >
            {canShowOtpChip && verificationCodes ? (
              <FailureBoundary key={email.id} area="verificationCodeChip">
                <VerificationCodeChip
                  emailId={email.id}
                  isRead={email.isRead}
                  verification={verificationCodes}
                />
              </FailureBoundary>
            ) : null}

            {email.matchSnippet && email.matchSnippet.length > 0 ? (
              <HighlightedSnippet
                segments={email.matchSnippet}
                previewLines={previewLines}
                style={[styles.preview, { color: palette.textSubtle }]}
                numberOfLines={metrics.previewLinesCount}
              />
            ) : email.preview?.trim() ? (
              <HighlightedText
                text={email.preview.trim()}
                terms={highlightTerms}
                previewLines={previewLines}
                style={[styles.preview, { color: palette.textSubtle }]}
                numberOfLines={metrics.previewLinesCount}
              />
            ) : (
              <Text
                style={[styles.preview, { color: palette.textSubtle }]}
                numberOfLines={metrics.previewLinesCount}
              >
                {email.previewState === "missing"
                  ? t("mail:previewLoading", { defaultValue: "…" })
                  : " "}
              </Text>
            )}
          </View>
        ) : null}
      </View>
    </Pressable>
  );

  const divider = showDividerAfter ? (
    <View
      style={[
        styles.divider,
        {
          marginLeft: 32 + metrics.avatarSize + 11,
          backgroundColor: palette.listDivider,
        },
      ]}
    />
  ) : null;

  if (selectionMode || (!effectiveSwipeLeft && !effectiveSwipeRight)) {
    return (
      <View>
        {rowBody}
        {divider}
      </View>
    );
  }

  return (
    <View>
      <GestureDetector gesture={panGesture} touchAction="pan-y">
        <View style={styles.swipeContainer}>
          {effectiveSwipeRight ? (
            <Animated.View
              pointerEvents="none"
              style={[styles.swipeBackdrop, leftPaneAnimatedStyle]}
            >
              {renderActionPane(effectiveSwipeRight, "left")}
            </Animated.View>
          ) : null}
          {effectiveSwipeLeft ? (
            <Animated.View
              pointerEvents="none"
              style={[styles.swipeBackdrop, rightPaneAnimatedStyle]}
            >
              {renderActionPane(effectiveSwipeLeft, "right")}
            </Animated.View>
          ) : null}
          <Animated.View
            style={[{ backgroundColor: palette.surface }, cardAnimatedStyle]}
          >
            {rowBody}
          </Animated.View>
        </View>
      </GestureDetector>
      {divider}
    </View>
  );
}

const styles = StyleSheet.create({
  row: {
    flexDirection: "row",
    alignItems: "center",
    marginHorizontal: 8,
    paddingLeft: 6,
    paddingRight: 10,
    borderRadius: 12,
    borderWidth: 1.5,
  },
  accountBar: {
    position: "absolute",
    left: 2,
    top: "22%",
    bottom: "22%",
    width: 3,
    borderRadius: 2,
  },
  unreadColumn: {
    width: 12,
    marginRight: 6,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  unreadDot: {
    width: 8,
    height: 8,
    borderRadius: 4,
  },
  avatarSlot: {
    position: "relative",
    marginRight: 11,
    flexShrink: 0,
  },
  avatar: {
    alignItems: "center",
    justifyContent: "center",
  },
  avatarPressed: {
    opacity: 0.78,
    transform: [{ scale: 0.94 }],
  },
  avatarText: {
    fontWeight: "600",
  },
  accountBadgeOuter: {
    position: "absolute",
    right: -3,
    bottom: -2,
    alignItems: "center",
    justifyContent: "center",
  },
  accountBadgeInner: {
    borderWidth: 1.5,
    alignItems: "center",
    justifyContent: "center",
    overflow: "hidden",
  },
  accountBadgeInitial: {
    fontWeight: "700",
  },
  content: {
    flex: 1,
    minWidth: 0,
  },
  topLine: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  senderStream: {
    flex: 1,
    minWidth: 0,
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  sender: {
    flexShrink: 1,
    fontSize: 15,
  },
  senderUnread: {
    fontWeight: "600",
  },
  senderRead: {
    fontWeight: "400",
  },
  threadCountBadge: {
    borderRadius: 5,
    paddingHorizontal: 5,
    paddingVertical: 1,
    flexShrink: 0,
    alignItems: "center",
    justifyContent: "center",
  },
  threadCountText: {
    fontSize: 11,
    lineHeight: 14,
    fontVariant: ["tabular-nums"],
  },
  accountInline: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
    flexShrink: 2,
    maxWidth: "42%",
  },
  accountInlineBar: {
    width: 2,
    height: 11,
    borderRadius: 1,
    flexShrink: 0,
  },
  accountInlineText: {
    fontSize: 12,
    fontWeight: "400",
    flexShrink: 1,
  },
  inlineMarkerIcon: {
    flexShrink: 0,
  },
  archivedTag: {
    fontSize: 11,
    fontWeight: "400",
    flexShrink: 0,
  },
  snoozePendingBadge: {
    flexDirection: "row",
    alignItems: "center",
    gap: 3,
    paddingHorizontal: 5,
    paddingVertical: 1,
    borderRadius: 4,
    flexShrink: 0,
  },
  snoozePendingText: {
    fontSize: 10.5,
    fontWeight: "500",
  },
  timeWrap: {
    flexDirection: "row",
    alignItems: "center",
    gap: 3,
    flexShrink: 0,
  },
  time: {
    fontSize: 12,
    fontWeight: "400",
    fontVariant: ["tabular-nums"],
  },
  subjectLine: {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    minWidth: 0,
  },
  subjectPrefixIcon: {
    flexShrink: 0,
  },
  tagGroup: {
    flexDirection: "row",
    alignItems: "center",
    gap: 3,
    flexShrink: 0,
  },
  tagPill: {
    height: 17,
    maxWidth: 88,
    paddingHorizontal: 5,
    borderRadius: 4,
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
  },
  tagDot: {
    width: 5.5,
    height: 5.5,
    borderRadius: 3,
    flexShrink: 0,
  },
  tagDotOnly: {
    width: 7,
    height: 7,
    borderRadius: 3.5,
    flexShrink: 0,
  },
  tagPillText: {
    fontSize: 11,
    fontWeight: "500",
  },
  tagOverflowPill: {
    height: 17,
    paddingHorizontal: 4,
    borderRadius: 4,
    alignItems: "center",
    justifyContent: "center",
  },
  tagOverflowText: {
    fontSize: 10,
    fontWeight: "500",
    fontVariant: ["tabular-nums"],
  },
  subject: {
    flex: 1,
    minWidth: 0,
    fontSize: 13.5,
    fontWeight: "400",
  },
  trailingIcon: {
    flexShrink: 0,
  },
  offlineIcon: {
    flexShrink: 0,
    marginLeft: 2,
  },
  previewRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 6,
  },
  preview: {
    flex: 1,
    minWidth: 0,
    fontSize: 13,
    lineHeight: 18,
  },
  divider: {
    height: StyleSheet.hairlineWidth,
    marginRight: 18,
    borderRadius: 1,
  },
  swipeContainer: {
    overflow: "hidden",
    position: "relative",
  },
  swipeBackdrop: {
    ...StyleSheet.absoluteFill,
  },
  swipeAction: {
    flex: 1,
    justifyContent: "center",
    paddingHorizontal: 22,
  },
  swipeActionInner: {
    alignItems: "center",
    gap: 3,
  },
  swipeActionLabel: {
    fontSize: 11,
    fontWeight: "600",
  },
});
