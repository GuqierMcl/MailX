import React, { useEffect, useMemo, useState } from "react";
import {
  Dimensions,
  Image,
  Modal,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQueries, useQuery } from "@tanstack/react-query";
import {
  Gesture,
  GestureDetector,
  GestureHandlerRootView,
} from "react-native-gesture-handler";
import Animated, {
  Easing,
  interpolate,
  runOnJS,
  useAnimatedStyle,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type { Account, Folder, FolderRole } from "@mailx/generated/accounts";

import {
  GlassButton,
  GlassPillGroup,
} from "@/components/glass/GlassPrimitives";
import { findMobileProvider } from "@/features/accounts/providers";
import { mobileClient } from "@/lib/mobile-client";
import { useMailxApp, type MailboxScope } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

const DRAWER_WIDTH = Math.min(Math.round(Dimensions.get("window").width * 0.82), 330);
const OPEN_DURATION = 260;
const CLOSE_DURATION = 220;

function folderIcon(role: FolderRole): keyof typeof Ionicons.glyphMap {
  switch (role) {
    case "inbox":
      return "file-tray-outline";
    case "sent":
      return "paper-plane-outline";
    case "drafts":
      return "document-text-outline";
    case "trash":
      return "trash-outline";
    case "junk":
      return "alert-circle-outline";
    case "archive":
      return "archive-outline";
    default:
      return "folder-outline";
  }
}

function localizedFolderName(
  folder: Folder,
  t: (k: string, o?: Record<string, unknown>) => string,
): string {
  switch (folder.role) {
    case "inbox":
      return t("mail:folders.inbox", { defaultValue: "Inbox" });
    case "sent":
      return t("mail:folders.sent", { defaultValue: "Sent" });
    case "drafts":
      return t("mail:folders.drafts", { defaultValue: "Drafts" });
    case "trash":
      return t("mail:folders.trash", { defaultValue: "Trash" });
    case "junk":
      return t("mail:folders.junk", { defaultValue: "Junk" });
    case "archive":
      return t("mail:folders.archive", { defaultValue: "Archive" });
    default:
      return folder.name;
  }
}

export function FolderDrawer({
  visible,
  onClose,
  onOpenAddAccount,
  onOpenSettings,
  onOpenAccounts,
}: {
  visible: boolean;
  onClose: () => void;
  onOpenAddAccount: () => void;
  onOpenSettings: () => void;
  onOpenAccounts: () => void;
}) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const insets = useSafeAreaInsets();
  const { accounts, syncStates, scope, setScope } = useMailxApp();

  const [mounted, setMounted] = useState(visible);
  const translateX = useSharedValue(-DRAWER_WIDTH);

  useEffect(() => {
    if (visible) {
      setMounted(true);
      translateX.value = -DRAWER_WIDTH;
      translateX.value = withTiming(0, {
        duration: OPEN_DURATION,
        easing: Easing.out(Easing.cubic),
      });
    } else if (mounted) {
      translateX.value = withTiming(
        -DRAWER_WIDTH,
        {
          duration: CLOSE_DURATION,
          easing: Easing.in(Easing.cubic),
        },
        (finished) => {
          if (finished) {
            runOnJS(setMounted)(false);
          }
        },
      );
    }
  }, [visible, mounted, translateX]);

  const panGesture = useMemo(
    () =>
      Gesture.Pan()
        .activeOffsetX([-10, 10])
        .failOffsetY([-24, 24])
        .onUpdate((event) => {
          const clamped = Math.min(0, Math.max(-DRAWER_WIDTH, event.translationX));
          translateX.value = clamped;
        })
        .onEnd((event) => {
          const shouldClose =
            translateX.value < -DRAWER_WIDTH * 0.32 || event.velocityX < -450;
          if (shouldClose) {
            runOnJS(onClose)();
          } else {
            translateX.value = withTiming(0, {
              duration: 180,
              easing: Easing.out(Easing.cubic),
            });
          }
        }),
    [onClose, translateX],
  );

  const drawerAnimatedStyle = useAnimatedStyle(() => ({
    transform: [{ translateX: translateX.value }],
  }));

  const scrimAnimatedStyle = useAnimatedStyle(() => ({
    opacity: interpolate(translateX.value, [-DRAWER_WIDTH, 0], [0, 1]),
  }));

  const folderQueries = useQueries({
    queries: accounts.map((account) => ({
      queryKey: ["folders", account.id],
      queryFn: () => mobileClient.foldersList(account.id),
      enabled: mounted,
    })),
  });

  const draftsQuery = useQuery({
    queryKey: ["drafts", null],
    queryFn: () => mobileClient.draftsList(null),
    enabled: mounted && accounts.length > 0,
  });

  const outboxQuery = useQuery({
    queryKey: ["outbox", "active"],
    queryFn: () => mobileClient.outboxList({ accountId: null, includeAll: false }),
    enabled: mounted && accounts.length > 0,
  });

  const draftCount = draftsQuery.data?.length ?? 0;
  const activeOutbox = outboxQuery.data ?? [];
  const hasOutboxAttention = activeOutbox.some(
    (item) =>
      item.state === "failed" ||
      item.state === "unknown" ||
      (item.state === "accepted" && item.copyStatus === "failed"),
  );

  const foldersByAccount = useMemo(() => {
    const map = new Map<string, Folder[]>();
    accounts.forEach((account, index) => {
      const folders = folderQueries[index]?.data ?? [];
      map.set(
        account.id,
        folders.filter((f) => f.selectable),
      );
    });
    return map;
  }, [accounts, folderQueries]);

  const selectScope = (next: MailboxScope) => {
    setScope(next);
    onClose();
  };

  if (!mounted) return null;

  const renderPrimaryRow = (
    label: string,
    icon: keyof typeof Ionicons.glyphMap,
    active: boolean,
    onPress: () => void,
    badge?: number,
    badgeTone?: "default" | "warning",
  ) => (
    <Pressable
      onPress={onPress}
      style={[
        styles.navItem,
        active ? { backgroundColor: palette.selectionBg } : undefined,
      ]}
    >
      <Ionicons
        name={icon}
        size={19}
        color={
          active
            ? palette.primary
            : badgeTone === "warning"
              ? palette.destructive
              : palette.textMuted
        }
      />
      <Text
        style={[
          styles.navItemLabel,
          { color: active ? palette.primary : palette.text },
        ]}
        numberOfLines={1}
      >
        {label}
      </Text>
      {badge && badge > 0 ? (
        <Text
          style={[
            styles.badgeText,
            {
              color:
                badgeTone === "warning"
                  ? palette.destructive
                  : palette.textSubtle,
            },
          ]}
        >
          {badge}
        </Text>
      ) : null}
    </Pressable>
  );

  const renderAccountSection = (account: Account) => {
    const provider = findMobileProvider(account.providerId);
    const sync = syncStates[account.id];
    const folders = foldersByAccount.get(account.id) ?? [];

    return (
      <View key={account.id} style={styles.accountSection}>
        <View style={styles.accountHeader}>
          {provider.logo ? (
            <Image
              source={provider.logo}
              style={[
                styles.providerLogo,
                provider.logoShape === "launcher"
                  ? styles.launcherLogo
                  : undefined,
              ]}
              resizeMode="contain"
            />
          ) : (
            <View
              style={[
                styles.colorDot,
                { backgroundColor: account.color || palette.primary },
              ]}
            />
          )}
          <View style={styles.accountTitleWrap}>
            <Text
              style={[styles.accountName, { color: palette.text }]}
              numberOfLines={1}
            >
              {account.displayName}
            </Text>
            <Text
              style={[styles.accountEmail, { color: palette.textSubtle }]}
              numberOfLines={1}
            >
              {account.emailAddress}
            </Text>
          </View>
          {sync?.phase === "syncing" ? (
            <Ionicons name="sync" size={14} color={palette.primary} />
          ) : sync?.phase === "failed" ? (
            <Ionicons name="warning" size={14} color={palette.destructive} />
          ) : null}
        </View>

        {folders.map((folder) => {
          const isActive =
            scope.kind === "folder" && scope.folderId === folder.id;
          return (
            <View key={folder.id}>
              {renderPrimaryRow(
                localizedFolderName(folder, t),
                folderIcon(folder.role),
                isActive,
                () =>
                  selectScope({
                    kind: "folder",
                    accountId: account.id,
                    folderId: folder.id,
                    folderName: localizedFolderName(folder, t),
                    folderRole: folder.role,
                  }),
                folder.countsKnown ? folder.unreadCount : undefined,
              )}
            </View>
          );
        })}
      </View>
    );
  };

  return (
    <Modal
      visible={mounted}
      transparent
      animationType="none"
      statusBarTranslucent
      onRequestClose={onClose}
    >
      <GestureHandlerRootView style={styles.modalRoot}>
        <Animated.View style={[styles.scrim, scrimAnimatedStyle]}>
          <Pressable style={StyleSheet.absoluteFill} onPress={onClose} />
        </Animated.View>

        <GestureDetector gesture={panGesture}>
          <Animated.View
            style={[
              styles.drawer,
              drawerAnimatedStyle,
              {
                width: DRAWER_WIDTH,
                backgroundColor: palette.canvas,
                paddingTop: insets.top + 12,
                paddingBottom: insets.bottom + 14,
              },
            ]}
          >
            <View style={styles.drawerHeader}>
              <Text style={[styles.brand, { color: palette.text }]}>MailX</Text>
              <GlassButton
                compact
                onPress={onClose}
                accessibilityLabel={t("common:close", {
                  defaultValue: "Close",
                })}
                icon={<Ionicons name="close" size={18} color={palette.text} />}
              />
            </View>

            <ScrollView
              style={styles.scroll}
              contentContainerStyle={styles.scrollContent}
              showsVerticalScrollIndicator={false}
            >
              {renderPrimaryRow(
                t("mail:unifiedInbox", { defaultValue: "All Inboxes" }),
                "mail-outline",
                scope.kind === "unifiedInbox",
                () => selectScope({ kind: "unifiedInbox" }),
              )}
              {renderPrimaryRow(
                t("mail:starred", { defaultValue: "Starred" }),
                "star-outline",
                scope.kind === "starred",
                () => selectScope({ kind: "starred" }),
              )}
              {renderPrimaryRow(
                t("mail:archived", { defaultValue: "Archived" }),
                "archive-outline",
                scope.kind === "archived",
                () => selectScope({ kind: "archived" }),
              )}
              {renderPrimaryRow(
                t("mail:localDrafts", { defaultValue: "Drafts" }),
                "document-text-outline",
                scope.kind === "drafts",
                () => selectScope({ kind: "drafts" }),
                draftCount > 0 ? draftCount : undefined,
              )}
              {activeOutbox.length > 0
                ? renderPrimaryRow(
                    t("mail:outbox", { defaultValue: "Outbox" }),
                    hasOutboxAttention
                      ? "alert-circle-outline"
                      : "paper-plane-outline",
                    scope.kind === "outbox",
                    () => selectScope({ kind: "outbox" }),
                    activeOutbox.length,
                    hasOutboxAttention ? "warning" : "default",
                  )
                : null}

              {accounts.map(renderAccountSection)}
            </ScrollView>

            <View style={styles.footer}>
              <GlassPillGroup spacing={8}>
                <GlassButton
                  compact
                  onPress={() => {
                    onClose();
                    onOpenAddAccount();
                  }}
                  label={t("accounts:addAccount", {
                    defaultValue: "Add account",
                  })}
                  accessibilityLabel={t("accounts:addAccount", {
                    defaultValue: "Add account",
                  })}
                  icon={<Ionicons name="add" size={16} color={palette.text} />}
                />
                <GlassButton
                  compact
                  onPress={() => {
                    onClose();
                    onOpenAccounts();
                  }}
                  accessibilityLabel={t("accounts:manageAccounts", {
                    defaultValue: "Accounts",
                  })}
                  icon={
                    <Ionicons
                      name="people-outline"
                      size={16}
                      color={palette.text}
                    />
                  }
                />
                <GlassButton
                  compact
                  onPress={() => {
                    onClose();
                    onOpenSettings();
                  }}
                  accessibilityLabel={t("settings:title", {
                    defaultValue: "Settings",
                  })}
                  icon={
                    <Ionicons
                      name="settings-outline"
                      size={16}
                      color={palette.text}
                    />
                  }
                />
              </GlassPillGroup>
            </View>
          </Animated.View>
        </GestureDetector>
      </GestureHandlerRootView>
    </Modal>
  );
}

const styles = StyleSheet.create({
  modalRoot: {
    flex: 1,
  },
  scrim: {
    position: "absolute",
    top: 0,
    right: 0,
    bottom: 0,
    left: 0,
    backgroundColor: "rgba(0, 0, 0, 0.36)",
  },
  drawer: {
    position: "absolute",
    top: 0,
    bottom: 0,
    left: 0,
    paddingHorizontal: 14,
    shadowColor: "#000000",
    shadowOpacity: 0.22,
    shadowRadius: 18,
    shadowOffset: { width: 4, height: 0 },
    elevation: 16,
  },
  drawerHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 6,
    marginBottom: 14,
  },
  brand: {
    fontSize: 22,
    fontWeight: "700",
    letterSpacing: -0.4,
  },
  scroll: {
    flex: 1,
  },
  scrollContent: {
    paddingBottom: 16,
    gap: 2,
  },
  navItem: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 12,
  },
  navItemLabel: {
    flex: 1,
    fontSize: 15,
    fontWeight: "500",
  },
  badgeText: {
    fontSize: 13,
    fontWeight: "600",
  },
  accountSection: {
    marginTop: 18,
    gap: 2,
  },
  accountHeader: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 10,
    paddingBottom: 6,
  },
  providerLogo: {
    width: 22,
    height: 22,
  },
  launcherLogo: {
    borderRadius: 5,
  },
  colorDot: {
    width: 12,
    height: 12,
    borderRadius: 6,
  },
  accountTitleWrap: {
    flex: 1,
    minWidth: 0,
  },
  accountName: {
    fontSize: 13,
    fontWeight: "700",
  },
  accountEmail: {
    fontSize: 11,
  },
  footer: {
    paddingTop: 12,
    alignItems: "flex-start",
  },
});
