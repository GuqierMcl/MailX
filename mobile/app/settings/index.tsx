import React from "react";
import {
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery } from "@tanstack/react-query";
import { Stack, useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  DefaultNetworkRoute,
  E2eeSyncStatus,
  LanguagePreference,
  RemoteImagePolicy,
  SwipeAction,
  SyncWindow,
  ThemeMode,
} from "@mailx/generated/accounts";

import type { MobileSettingsSection } from "@/features/settings/settings-helpers";
import { mobileClient } from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

type IoniconName = keyof typeof Ionicons.glyphMap;

interface MenuItemConfig {
  section: MobileSettingsSection;
  icon: IoniconName;
  iconColor?: string;
  label: string;
  value?: string;
}

const APP_VERSION = "0.1.0";

export default function SettingsMenuScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const { ready, settings, accounts } = useMailxApp();

  const current = settings?.settings;

  const e2eeStatusQuery = useQuery({
    queryKey: ["e2eeSync"],
    queryFn: () => mobileClient.e2eeSyncStatus(),
    enabled: ready,
  });

  const e2eeSummary = (status: E2eeSyncStatus | undefined): string => {
    if (!status || status.phase === "unconfigured") {
      return t("settings:mobile.e2ee.phaseUnconfigured", {
        defaultValue: "Off",
      });
    }
    switch (status.phase) {
      case "locked":
        return t("settings:mobile.e2ee.phaseLocked", { defaultValue: "Locked" });
      case "syncing":
        return t("settings:mobile.e2ee.phaseSyncing", {
          defaultValue: "Syncing…",
        });
      case "debouncing":
        return t("settings:mobile.e2ee.phasePending", {
          defaultValue: "Pending",
        });
      case "error":
        return t("settings:mobile.e2ee.phaseError", {
          defaultValue: "Needs attention",
        });
      default:
        return t("settings:mobile.e2ee.phaseIdle", { defaultValue: "Synced" });
    }
  };

  const languageSummary = (pref: LanguagePreference | undefined): string => {
    switch (pref) {
      case "zh-CN":
        return "简体中文";
      case "en":
        return "English";
      default:
        return t("settings:mobile.languageSystem", { defaultValue: "System" });
    }
  };

  const networkSummary = (route: DefaultNetworkRoute | undefined): string => {
    if (!route || route.kind === "system") {
      return t("settings:mobile.routeSystem", { defaultValue: "System" });
    }
    if (route.kind === "direct") {
      return t("settings:mobile.routeDirect", { defaultValue: "Direct" });
    }
    return t("settings:mobile.routeCustom", { defaultValue: "Custom proxy" });
  };

  const themeSummary = (mode: ThemeMode | undefined): string => {
    switch (mode) {
      case "light":
        return t("settings:mobile.themeLight", { defaultValue: "Light" });
      case "dark":
        return t("settings:mobile.themeDark", { defaultValue: "Dark" });
      default:
        return t("settings:mobile.themeSystem", { defaultValue: "System" });
    }
  };

  const syncWindowSummary = (win: SyncWindow | undefined): string => {
    switch (win) {
      case "days90":
        return t("settings:mobile.windowDays90", { defaultValue: "90 days" });
      case "year1":
        return t("settings:mobile.windowYear1", { defaultValue: "1 year" });
      case "all":
        return t("settings:mobile.windowAll", { defaultValue: "All" });
      default:
        return t("settings:mobile.windowDays30", { defaultValue: "30 days" });
    }
  };

  const undoSendSummary = (seconds: number | undefined): string => {
    if (!seconds || seconds <= 0) {
      return t("settings:mobile.undoOff", { defaultValue: "Off" });
    }
    return t("settings:mobile.undoSeconds", {
      seconds,
      defaultValue: `${seconds}s`,
    });
  };

  const swipeShortLabel = (action: SwipeAction | undefined): string => {
    switch (action) {
      case "archive":
        return t("settings:mobile.swipeArchive", { defaultValue: "Archive" });
      case "read":
        return t("settings:mobile.swipeRead", { defaultValue: "Read" });
      case "star":
        return t("settings:mobile.swipeStar", { defaultValue: "Star" });
      case "snooze":
        return t("settings:mobile.swipeSnooze", { defaultValue: "Snooze" });
      case "delete":
        return t("settings:mobile.swipeDelete", { defaultValue: "Delete" });
      case "setAside":
        return t("settings:mobile.swipeSetAside", { defaultValue: "Set aside" });
      default:
        return t("settings:mobile.swipeNone", { defaultValue: "Off" });
    }
  };

  const remoteImageSummary = (policy: RemoteImagePolicy | undefined): string => {
    switch (policy) {
      case "automatic":
        return t("settings:mobile.remoteImagesAuto", { defaultValue: "Always" });
      case "never":
        return t("settings:mobile.remoteImagesNever", { defaultValue: "Never" });
      default:
        return t("settings:mobile.remoteImagesAsk", { defaultValue: "Ask" });
    }
  };

  const appItems: MenuItemConfig[] = [
    {
      section: "general",
      icon: "options-outline",
      label: t("settings:mobile.sections.general", { defaultValue: "General" }),
      value: languageSummary(current?.general.language),
    },
    {
      section: "network",
      icon: "globe-outline",
      label: t("settings:mobile.sections.network", { defaultValue: "Network" }),
      value: networkSummary(current?.network.route),
    },
    {
      section: "appearance",
      icon: "color-palette-outline",
      label: t("settings:mobile.sections.appearance", {
        defaultValue: "Appearance",
      }),
      value: themeSummary(current?.appearance.theme),
    },
    {
      section: "syncBackup",
      icon: "cloud-outline",
      label: t("settings:mobile.sections.syncBackup", {
        defaultValue: "Sync & Backup",
      }),
      value: e2eeSummary(e2eeStatusQuery.data),
    },
  ];

  const mailItems: MenuItemConfig[] = [
    {
      section: "receiving",
      icon: "file-tray-full-outline",
      label: t("settings:mobile.sections.receiving", {
        defaultValue: "Receiving",
      }),
      value: syncWindowSummary(current?.mail.syncWindow),
    },
    {
      section: "compose",
      icon: "paper-plane-outline",
      label: t("settings:mobile.sections.compose", { defaultValue: "Compose" }),
      value: undoSendSummary(current?.compose.undoSendSeconds),
    },
    {
      section: "enhancements",
      icon: "sparkles-outline",
      label: t("settings:mobile.sections.enhancements", {
        defaultValue: "Enhancements",
      }),
      value: `${swipeShortLabel(current?.mail.swipeLeft)} · ${swipeShortLabel(current?.mail.swipeRight)}`,
    },
    {
      section: "security",
      icon: "shield-checkmark-outline",
      label: t("settings:mobile.sections.security", {
        defaultValue: "Privacy & Security",
      }),
      value: remoteImageSummary(current?.security.remoteImages),
    },
  ];

  const renderMenuRow = ({
    icon,
    iconColor,
    label,
    value,
    onPress,
  }: {
    icon: IoniconName;
    iconColor?: string;
    label: string;
    value?: string;
    onPress: () => void;
  }) => (
    <Pressable
      onPress={onPress}
      accessibilityRole="button"
      accessibilityLabel={value ? `${label}, ${value}` : label}
      style={({ pressed }) => [
        styles.menuRow,
        pressed ? { backgroundColor: palette.surfaceMuted } : undefined,
      ]}
    >
      <View style={styles.rowLeft}>
        <Ionicons
          name={icon}
          size={20}
          color={iconColor ?? palette.textMuted}
        />
        <Text
          style={[styles.rowTitle, { color: palette.text }]}
          numberOfLines={1}
        >
          {label}
        </Text>
      </View>
      <View style={styles.rowRight}>
        {value ? (
          <Text
            style={[styles.rowValue, { color: palette.textSubtle }]}
            numberOfLines={1}
          >
            {value}
          </Text>
        ) : null}
        <Ionicons
          name="chevron-forward"
          size={17}
          color={palette.textSubtle}
        />
      </View>
    </Pressable>
  );

  return (
    <View style={[styles.container, { backgroundColor: palette.canvas }]}>
      <Stack.Screen
        options={{
          title: t("settings:title", { defaultValue: "Settings" }),
        }}
      />

      <ScrollView
        contentContainerStyle={[
          styles.content,
          { paddingBottom: Math.max(insets.bottom, 16) + 28 },
        ]}
      >
        {/* Top standalone Accounts entry */}
        <View style={[styles.groupCard, { backgroundColor: palette.surface }]}>
          {renderMenuRow({
            icon: "mail-outline",
            iconColor: palette.primary,
            label: t("accounts:manageAccounts", { defaultValue: "Accounts" }),
            value: String(accounts.length),
            onPress: () => router.push("/accounts"),
          })}
        </View>

        {/* Application group */}
        <View style={styles.groupBlock}>
          <Text style={[styles.groupHeading, { color: palette.textSubtle }]}>
            {t("settings:mobile.groupApp", { defaultValue: "Application" })}
          </Text>
          <View style={[styles.groupCard, { backgroundColor: palette.surface }]}>
            {appItems.map((item) => (
              <React.Fragment key={item.section}>
                {renderMenuRow({
                  icon: item.icon,
                  iconColor: item.iconColor,
                  label: item.label,
                  value: item.value,
                  onPress: () => router.push(`/settings/${item.section}`),
                })}
              </React.Fragment>
            ))}
          </View>
        </View>

        {/* Mail group */}
        <View style={styles.groupBlock}>
          <Text style={[styles.groupHeading, { color: palette.textSubtle }]}>
            {t("settings:mobile.groupMail", { defaultValue: "Mail" })}
          </Text>
          <View style={[styles.groupCard, { backgroundColor: palette.surface }]}>
            {mailItems.map((item) => (
              <React.Fragment key={item.section}>
                {renderMenuRow({
                  icon: item.icon,
                  iconColor: item.iconColor,
                  label: item.label,
                  value: item.value,
                  onPress: () => router.push(`/settings/${item.section}`),
                })}
              </React.Fragment>
            ))}
          </View>
        </View>

        {/* Bottom About entry (aligned with Desktop settings footer) */}
        <View style={[styles.groupCard, { backgroundColor: palette.surface }]}>
          {renderMenuRow({
            icon: "information-circle-outline",
            label: t("settings:mobile.sections.about", {
              defaultValue: "About",
            }),
            value: `v${APP_VERSION}`,
            onPress: () => router.push("/settings/about"),
          })}
        </View>
      </ScrollView>
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  content: {
    paddingHorizontal: 16,
    paddingTop: 10,
    gap: 18,
  },
  groupBlock: {
    gap: 8,
  },
  groupHeading: {
    fontSize: 12,
    fontWeight: "600",
    paddingHorizontal: 8,
    letterSpacing: 0.3,
  },
  groupCard: {
    borderRadius: 18,
    padding: 6,
    gap: 2,
  },
  menuRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    minHeight: 48,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 12,
    gap: 12,
  },
  rowLeft: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    flexShrink: 1,
  },
  rowTitle: {
    fontSize: 16,
    fontWeight: "500",
  },
  rowRight: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    flexShrink: 1,
    maxWidth: "48%",
  },
  rowValue: {
    fontSize: 14,
    flexShrink: 1,
  },
});
