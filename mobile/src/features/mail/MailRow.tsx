import React, { useRef } from "react";
import { Platform, Pressable, StyleSheet, Text, View } from "react-native";
import { Ionicons } from "@expo/vector-icons";
import * as Haptics from "expo-haptics";
import ReanimatedSwipeable, {
  type SwipeableMethods,
} from "react-native-gesture-handler/ReanimatedSwipeable";
import { useTranslation } from "react-i18next";

import type {
  Account,
  EmailSummary,
  SwipeAction,
} from "@mailx/generated/accounts";

import {
  getAvatarInitial,
  getTintedAvatarColors,
} from "@/lib/avatar";
import {
  formatEmailListTime,
  type DateGroupKey,
} from "@/lib/date-groups";
import { useMailxTheme } from "@/theme/theme-context";

export type SupportedMobileSwipeAction = "read" | "archive" | "star" | "delete";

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
    case "delete":
      return action;
    default:
      return fallback;
  }
}

interface MailRowProps {
  email: EmailSummary;
  group: DateGroupKey;
  account?: Account;
  showAccountIndicator: boolean;
  showDivider: boolean;
  showOfflineMarker: boolean;
  isSentFolder?: boolean;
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
  account,
  showAccountIndicator,
  showDivider,
  showOfflineMarker,
  isSentFolder = false,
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
  const swipeRef = useRef<SwipeableMethods | null>(null);

  const sentPrimary =
    isSentFolder && email.to.addresses.length > 0
      ? email.to.addresses[0]
      : null;
  const primaryName = sentPrimary
    ? sentPrimary.name?.trim() || sentPrimary.address || "(Unknown)"
    : senderLabel(email);
  const sender =
    sentPrimary && email.to.total > 1
      ? `${primaryName} · ${t("mail:recipientPlusMore", {
          count: email.to.total - 1,
          defaultValue: `+${email.to.total - 1}`,
        })}`
      : primaryName;
  const avatarSeed = sentPrimary
    ? sentPrimary.address || primaryName
    : email.from?.address || primaryName;
  const avatarColors = getTintedAvatarColors(avatarSeed, palette.isDark);
  const timeText = formatEmailListTime(email.receivedAt, group, i18n.language);
  const isUnread = !email.isRead;
  const showReplied = !email.localOnly && Boolean(email.isReplied);
  const showForwardedOnly =
    !email.localOnly && !email.isReplied && Boolean(email.isForwarded);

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
        <View style={styles.swipeActionInner}>
          <Ionicons name={iconName} size={20} color="#FFFFFF" />
          <Text style={styles.swipeActionLabel} numberOfLines={1}>
            {label}
          </Text>
        </View>
      </View>
    );
  };

  const triggerSwipe = (action: SupportedMobileSwipeAction) => {
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    }
    swipeRef.current?.close();
    onSwipeAction(email, action);
  };

  const rowBody = (
    <Pressable
      onPress={() => onPress(email)}
      onLongPress={() => {
        if (Platform.OS === "ios") {
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
        }
        onLongPress(email);
      }}
      delayLongPress={320}
      style={({ pressed }) => [
        styles.row,
        {
          backgroundColor: selected
            ? palette.selectionBg
            : pressed
              ? palette.surfaceMuted
              : palette.surface,
          borderColor: selected ? palette.selectionBorder : "transparent",
          borderWidth: selected ? 1.5 : 0,
          borderRadius: selected ? 14 : 0,
          marginHorizontal: selected ? 8 : 0,
        },
      ]}
      accessibilityRole={selectionMode ? "checkbox" : "button"}
      accessibilityState={selectionMode ? { checked: selected } : undefined}
      accessibilityLabel={`${!email.isRead ? "Unread, " : ""}${sender}, ${email.subject || t("mail:noSubject", { defaultValue: "(No subject)" })}`}
    >
      {/* Account color bar on leading edge in unified multi-account views (ui-design.md) */}
      {showAccountIndicator && account?.color ? (
        <View
          style={[
            styles.accountBar,
            { backgroundColor: account.color },
          ]}
        />
      ) : null}

      {/* Fixed two-slot leading status column: unread dot + replied/forwarded micro-arrow */}
      <View style={styles.unreadColumn}>
        <View style={styles.statusSlotTop}>
          {isUnread ? (
            <View
              style={[styles.unreadDot, { backgroundColor: palette.unreadDot }]}
            />
          ) : null}
        </View>
        <View style={styles.statusSlotBottom}>
          {showReplied ? (
            <Ionicons
              name="return-up-back"
              size={11}
              color={
                palette.isDark
                  ? "rgba(167, 139, 250, 0.88)"
                  : "rgba(124, 58, 237, 0.82)"
              }
            />
          ) : showForwardedOnly ? (
            <Ionicons
              name="return-up-forward"
              size={11}
              color={
                palette.isDark
                  ? "rgba(251, 146, 60, 0.88)"
                  : "rgba(234, 88, 12, 0.82)"
              }
            />
          ) : null}
        </View>
      </View>

      {/* Tappable soft-tinted avatar (direct entry/toggle for multi-select) */}
      <Pressable
        onPress={(ev) => {
          ev.stopPropagation?.();
          if (Platform.OS === "ios") {
            void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
          }
          (onToggleSelect ?? onLongPress)(email);
        }}
        hitSlop={6}
        accessibilityRole="checkbox"
        accessibilityState={{ checked: selected }}
        accessibilityLabel={sender}
        style={({ pressed }) => [
          styles.avatar,
          {
            backgroundColor: selected ? palette.primary : avatarColors.bg,
          },
          pressed ? styles.avatarPressed : undefined,
        ]}
      >
        {selected ? (
          <Ionicons name="checkmark" size={18} color="#FFFFFF" />
        ) : (
          <Text style={[styles.avatarText, { color: avatarColors.fg }]}>
            {getAvatarInitial(primaryName)}
          </Text>
        )}
      </Pressable>

      {/* Main text content */}
      <View style={styles.content}>
        <View style={styles.topLine}>
          <Text
            style={[
              styles.sender,
              isUnread ? styles.senderUnread : styles.senderRead,
              { color: palette.text },
            ]}
            numberOfLines={1}
          >
            {sender}
          </Text>
          <Text
            style={[
              styles.time,
              isUnread ? styles.timeUnread : styles.timeRead,
              {
                color: isUnread
                  ? palette.controlActiveText
                  : palette.textSubtle,
              },
            ]}
          >
            {timeText}
          </Text>
        </View>

        <View style={styles.subjectLine}>
          <Text
            style={[
              styles.subject,
              isUnread ? styles.subjectUnread : styles.subjectRead,
              { color: isUnread ? palette.text : palette.textMuted },
            ]}
            numberOfLines={1}
          >
            {email.subject?.trim() ||
              t("mail:noSubject", { defaultValue: "(No subject)" })}
          </Text>
          <View style={styles.badges}>
            {email.isStarred ? (
              <Ionicons name="star" size={13} color={palette.starAmber} />
            ) : null}
            {email.hasAttachment ? (
              <Ionicons
                name="attach-outline"
                size={14}
                color={palette.textSubtle}
              />
            ) : null}
            {showOfflineMarker && email.offlineState === "offlineReady" ? (
              <Ionicons
                name="checkmark-circle"
                size={13}
                color={palette.offlineGreen}
              />
            ) : null}
          </View>
        </View>

        <Text
          style={[
            styles.preview,
            { color: isUnread ? palette.textMuted : palette.textSubtle },
          ]}
          numberOfLines={2}
        >
          {email.preview?.trim() ||
            (email.previewState === "missing"
              ? t("mail:previewLoading", { defaultValue: "…" })
              : " ")}
        </Text>
      </View>
    </Pressable>
  );

  const divider =
    showDivider && !selected ? (
      <View
        style={[
          styles.divider,
          { backgroundColor: palette.listDivider },
        ]}
      />
    ) : null;

  if (selectionMode || (!swipeLeftAction && !swipeRightAction)) {
    return (
      <View>
        {rowBody}
        {divider}
      </View>
    );
  }

  return (
    <View>
      <ReanimatedSwipeable
        ref={swipeRef}
        friction={2}
        leftThreshold={68}
        rightThreshold={68}
        renderLeftActions={
          swipeRightAction
            ? () => renderActionPane(swipeRightAction, "left")
            : undefined
        }
        renderRightActions={
          swipeLeftAction
            ? () => renderActionPane(swipeLeftAction, "right")
            : undefined
        }
        onSwipeableOpen={(direction) => {
          // `direction` is the swipe direction ("right" reveals left actions, "left" reveals right actions).
          if (direction === "right" && swipeRightAction) {
            triggerSwipe(swipeRightAction);
          } else if (direction === "left" && swipeLeftAction) {
            triggerSwipe(swipeLeftAction);
          }
        }}
      >
        {rowBody}
      </ReanimatedSwipeable>
      {divider}
    </View>
  );
}

const styles = StyleSheet.create({
  row: {
    flexDirection: "row",
    alignItems: "center",
    paddingVertical: 11,
    paddingLeft: 8,
    paddingRight: 16,
    minHeight: 86,
  },
  accountBar: {
    position: "absolute",
    left: 2,
    top: 22,
    bottom: 22,
    width: 3,
    borderRadius: 2,
  },
  unreadColumn: {
    width: 14,
    alignItems: "center",
    justifyContent: "center",
    marginRight: 4,
  },
  statusSlotTop: {
    height: 10,
    alignItems: "center",
    justifyContent: "center",
  },
  statusSlotBottom: {
    height: 12,
    marginTop: 4,
    alignItems: "center",
    justifyContent: "center",
  },
  unreadDot: {
    width: 8,
    height: 8,
    borderRadius: 4,
  },
  avatar: {
    width: 38,
    height: 38,
    borderRadius: 19,
    alignItems: "center",
    justifyContent: "center",
    marginRight: 12,
  },
  avatarPressed: {
    opacity: 0.78,
    transform: [{ scale: 0.94 }],
  },
  avatarText: {
    fontSize: 15,
    fontWeight: "600",
  },
  content: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  topLine: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  sender: {
    flex: 1,
    fontSize: 15,
  },
  senderUnread: {
    fontWeight: "700",
  },
  senderRead: {
    fontWeight: "500",
  },
  time: {
    fontSize: 12,
    flexShrink: 0,
  },
  timeUnread: {
    fontWeight: "600",
  },
  timeRead: {
    fontWeight: "400",
  },
  subjectLine: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  subject: {
    flex: 1,
    fontSize: 14,
  },
  subjectUnread: {
    fontWeight: "600",
  },
  subjectRead: {
    fontWeight: "400",
  },
  badges: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
  },
  preview: {
    fontSize: 13,
    lineHeight: 18,
  },
  divider: {
    height: StyleSheet.hairlineWidth,
    marginLeft: 74,
    marginRight: 16,
  },
  swipeAction: {
    justifyContent: "center",
    paddingHorizontal: 22,
    minWidth: 96,
  },
  swipeActionInner: {
    alignItems: "center",
    gap: 3,
  },
  swipeActionLabel: {
    color: "#FFFFFF",
    fontSize: 11,
    fontWeight: "600",
  },
});
