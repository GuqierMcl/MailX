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
  selectionMode: boolean;
  selected: boolean;
  swipeLeftAction: SupportedMobileSwipeAction | null;
  swipeRightAction: SupportedMobileSwipeAction | null;
  onPress: (email: EmailSummary) => void;
  onLongPress: (email: EmailSummary) => void;
  onSwipeAction: (
    email: EmailSummary,
    action: SupportedMobileSwipeAction,
  ) => void;
}

function senderLabel(email: EmailSummary): string {
  return email.from?.name?.trim() || email.from?.address || "(Unknown)";
}

function avatarInitial(name: string): string {
  const trimmed = name.trim();
  if (!trimmed) return "?";
  return Array.from(trimmed)[0]?.toUpperCase() ?? "?";
}

function avatarColor(seed: string): string {
  const colors = [
    "#2563EB",
    "#0D9488",
    "#7C3AED",
    "#DB2777",
    "#EA580C",
    "#0284C7",
    "#4F46E5",
    "#16A34A",
  ];
  let hash = 0;
  for (let i = 0; i < seed.length; i += 1) {
    hash = (hash * 31 + seed.charCodeAt(i)) | 0;
  }
  return colors[Math.abs(hash) % colors.length];
}

export function MailRow({
  email,
  group,
  account,
  showAccountIndicator,
  showDivider,
  showOfflineMarker,
  selectionMode,
  selected,
  swipeLeftAction,
  swipeRightAction,
  onPress,
  onLongPress,
  onSwipeAction,
}: MailRowProps) {
  const { t, i18n } = useTranslation();
  const { palette } = useMailxTheme();
  const swipeRef = useRef<SwipeableMethods | null>(null);

  const sender = senderLabel(email);
  const timeText = formatEmailListTime(email.receivedAt, group, i18n.language);
  const bgAvatar = account?.color || avatarColor(email.from?.address || sender);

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

      {/* Fixed 12px unread blue dot column (ui-design.md) */}
      <View style={styles.unreadColumn}>
        {!email.isRead ? (
          <View
            style={[styles.unreadDot, { backgroundColor: palette.unreadDot }]}
          />
        ) : null}
      </View>

      {/* Sender avatar or multi-select check */}
      <View
        style={[
          styles.avatar,
          {
            backgroundColor: selected ? palette.primary : bgAvatar,
          },
        ]}
      >
        {selected ? (
          <Ionicons name="checkmark" size={18} color="#FFFFFF" />
        ) : (
          <Text style={styles.avatarText}>{avatarInitial(sender)}</Text>
        )}
      </View>

      {/* Main text content */}
      <View style={styles.content}>
        <View style={styles.topLine}>
          <Text
            style={[styles.sender, { color: palette.text }]}
            numberOfLines={1}
          >
            {sender}
          </Text>
          <Text style={[styles.time, { color: palette.textSubtle }]}>
            {timeText}
          </Text>
        </View>

        <View style={styles.subjectLine}>
          <Text
            style={[styles.subject, { color: palette.text }]}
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
          style={[styles.preview, { color: palette.textMuted }]}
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
  avatarText: {
    color: "#FFFFFF",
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
    fontWeight: "600",
  },
  time: {
    fontSize: 12,
    flexShrink: 0,
  },
  subjectLine: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  subject: {
    flex: 1,
    fontSize: 14,
    fontWeight: "500",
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
