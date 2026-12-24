import React from "react";
import {
  Pressable,
  ScrollView,
  StyleSheet,
  Switch,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { Stack, useRouter } from "expo-router";
import { useTranslation } from "react-i18next";

import type {
  MailTheme,
  RemoteImagePolicy,
  SwipeAction,
  ThemeMode,
} from "@mailx/generated/accounts";

import {
  GlassButton,
  GlassPillGroup,
} from "@/components/glass/GlassPrimitives";
import { formatMobileError } from "@/lib/errors";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

const SWIPE_OPTIONS: SwipeAction[] = ["archive", "read", "star", "delete", "none"];

export default function SettingsScreen() {
  const router = useRouter();
  const { t, i18n } = useTranslation();
  const { palette } = useMailxTheme();
  const { settings, patchSettings, hostStatus, accounts, showToast } =
    useMailxApp();
  const isZh = i18n.language.startsWith("zh");

  const current = settings?.settings;

  const update = async (patch: Parameters<typeof patchSettings>[0]) => {
    try {
      await patchSettings(patch);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const swipeLabel = (action: SwipeAction): string => {
    switch (action) {
      case "archive":
        return isZh ? "归档" : "Archive";
      case "read":
        return isZh ? "已读" : "Read";
      case "star":
        return isZh ? "星标" : "Star";
      case "delete":
        return isZh ? "删除" : "Delete";
      default:
        return isZh ? "关闭" : "Off";
    }
  };

  if (!current) {
    return (
      <View style={[styles.container, { backgroundColor: palette.canvas }]} />
    );
  }

  return (
    <View style={[styles.container, { backgroundColor: palette.canvas }]}>
      <Stack.Screen
        options={{
          title: t("settings:title", { defaultValue: "Settings" }),
        }}
      />

      <ScrollView contentContainerStyle={styles.content}>
        {/* Accounts section */}
        <Pressable
          onPress={() => router.push("/accounts")}
          style={[styles.cardRow, { backgroundColor: palette.surface }]}
        >
          <View style={styles.rowLeft}>
            <Ionicons name="mail-outline" size={20} color={palette.primary} />
            <Text style={[styles.rowTitle, { color: palette.text }]}>
              {t("accounts:manageAccounts", { defaultValue: "Accounts" })}
            </Text>
          </View>
          <View style={styles.rowRight}>
            <Text style={{ color: palette.textSubtle }}>{accounts.length}</Text>
            <Ionicons
              name="chevron-forward"
              size={18}
              color={palette.textSubtle}
            />
          </View>
        </Pressable>

        {/* General: Language */}
        <View style={[styles.card, { backgroundColor: palette.surface }]}>
          <Text style={[styles.sectionTitle, { color: palette.text }]}>
            {isZh ? "语言" : "Language"}
          </Text>
          <GlassPillGroup spacing={8}>
            {(
              [
                { value: "system", label: isZh ? "跟随系统" : "System" },
                { value: "zh-CN", label: "简体中文" },
                { value: "en", label: "English" },
              ] as const
            ).map((opt) => (
              <GlassButton
                key={opt.value}
                compact
                active={current.general.language === opt.value}
                onPress={() =>
                  void update({
                    general: { ...current.general, language: opt.value },
                  })
                }
                label={opt.label}
                accessibilityLabel={opt.label}
              />
            ))}
          </GlassPillGroup>
        </View>

        {/* Appearance */}
        <View style={[styles.card, { backgroundColor: palette.surface }]}>
          <Text style={[styles.sectionTitle, { color: palette.text }]}>
            {isZh ? "外观" : "Appearance"}
          </Text>

          <Text style={[styles.subLabel, { color: palette.textMuted }]}>
            {isZh ? "主题" : "Theme"}
          </Text>
          <GlassPillGroup spacing={8}>
            {(
              [
                { value: "system", label: isZh ? "跟随系统" : "System" },
                { value: "light", label: isZh ? "浅色" : "Light" },
                { value: "dark", label: isZh ? "深色" : "Dark" },
              ] as { value: ThemeMode; label: string }[]
            ).map((opt) => (
              <GlassButton
                key={opt.value}
                compact
                active={current.appearance.theme === opt.value}
                onPress={() =>
                  void update({
                    appearance: { ...current.appearance, theme: opt.value },
                  })
                }
                label={opt.label}
                accessibilityLabel={opt.label}
              />
            ))}
          </GlassPillGroup>

          <Text style={[styles.subLabel, { color: palette.textMuted }]}>
            {isZh ? "邮件正文外观" : "Mail body theme"}
          </Text>
          <GlassPillGroup spacing={8}>
            {(
              [
                { value: "follow", label: isZh ? "跟随应用" : "Follow app" },
                { value: "light", label: isZh ? "始终浅色" : "Always light" },
              ] as { value: MailTheme; label: string }[]
            ).map((opt) => (
              <GlassButton
                key={opt.value}
                compact
                active={current.appearance.mailTheme === opt.value}
                onPress={() =>
                  void update({
                    appearance: { ...current.appearance, mailTheme: opt.value },
                  })
                }
                label={opt.label}
                accessibilityLabel={opt.label}
              />
            ))}
          </GlassPillGroup>

          <View style={styles.switchRow}>
            <Text style={[styles.switchLabel, { color: palette.text }]}>
              {isZh ? "按日期分组" : "Group by date"}
            </Text>
            <Switch
              value={current.appearance.groupByDate}
              onValueChange={(groupByDate) =>
                void update({
                  appearance: { ...current.appearance, groupByDate },
                })
              }
            />
          </View>

          <View style={styles.switchRow}>
            <Text style={[styles.switchLabel, { color: palette.text }]}>
              {isZh ? "显示列表分割线" : "Show list dividers"}
            </Text>
            <Switch
              value={current.appearance.listDividers}
              onValueChange={(listDividers) =>
                void update({
                  appearance: { ...current.appearance, listDividers },
                })
              }
            />
          </View>

          <View style={styles.switchRow}>
            <Text style={[styles.switchLabel, { color: palette.text }]}>
              {isZh ? "显示离线完整标记" : "Show offline ready badge"}
            </Text>
            <Switch
              value={current.appearance.showOfflineMarker}
              onValueChange={(showOfflineMarker) =>
                void update({
                  appearance: { ...current.appearance, showOfflineMarker },
                })
              }
            />
          </View>
        </View>

        {/* Security & Privacy */}
        <View style={[styles.card, { backgroundColor: palette.surface }]}>
          <Text style={[styles.sectionTitle, { color: palette.text }]}>
            {isZh ? "隐私与安全" : "Privacy & Security"}
          </Text>
          <Text style={[styles.subLabel, { color: palette.textMuted }]}>
            {isZh ? "远程图片" : "Remote images"}
          </Text>
          <GlassPillGroup spacing={8}>
            {(
              [
                { value: "ask", label: isZh ? "询问" : "Ask" },
                { value: "automatic", label: isZh ? "自动加载" : "Always" },
                { value: "never", label: isZh ? "永不加载" : "Never" },
              ] as { value: RemoteImagePolicy; label: string }[]
            ).map((opt) => (
              <GlassButton
                key={opt.value}
                compact
                active={current.security.remoteImages === opt.value}
                onPress={() =>
                  void update({
                    security: { ...current.security, remoteImages: opt.value },
                  })
                }
                label={opt.label}
                accessibilityLabel={opt.label}
              />
            ))}
          </GlassPillGroup>
        </View>

        {/* Mail Interactions */}
        <View style={[styles.card, { backgroundColor: palette.surface }]}>
          <Text style={[styles.sectionTitle, { color: palette.text }]}>
            {isZh ? "邮件手势与增强" : "Mail gestures & enhancements"}
          </Text>

          <Text style={[styles.subLabel, { color: palette.textMuted }]}>
            {isZh ? "左滑动作" : "Swipe left"}
          </Text>
          <ScrollView horizontal showsHorizontalScrollIndicator={false}>
            <GlassPillGroup spacing={6}>
              {SWIPE_OPTIONS.map((action) => (
                <GlassButton
                  key={`left-${action}`}
                  compact
                  active={current.mail.swipeLeft === action}
                  onPress={() =>
                    void update({
                      mail: { ...current.mail, swipeLeft: action },
                    })
                  }
                  label={swipeLabel(action)}
                  accessibilityLabel={`Swipe left ${action}`}
                />
              ))}
            </GlassPillGroup>
          </ScrollView>

          <Text style={[styles.subLabel, { color: palette.textMuted }]}>
            {isZh ? "右滑动作" : "Swipe right"}
          </Text>
          <ScrollView horizontal showsHorizontalScrollIndicator={false}>
            <GlassPillGroup spacing={6}>
              {SWIPE_OPTIONS.map((action) => (
                <GlassButton
                  key={`right-${action}`}
                  compact
                  active={current.mail.swipeRight === action}
                  onPress={() =>
                    void update({
                      mail: { ...current.mail, swipeRight: action },
                    })
                  }
                  label={swipeLabel(action)}
                  accessibilityLabel={`Swipe right ${action}`}
                />
              ))}
            </GlassPillGroup>
          </ScrollView>

          <View style={styles.switchRow}>
            <Text style={[styles.switchLabel, { color: palette.text }]}>
              {isZh
                ? "复制验证码后标为已读"
                : "Mark verification mail as read after copy"}
            </Text>
            <Switch
              value={current.mail.markVerificationMailReadAfterCopy}
              onValueChange={(markVerificationMailReadAfterCopy) =>
                void update({
                  mail: { ...current.mail, markVerificationMailReadAfterCopy },
                })
              }
            />
          </View>

          <View style={styles.switchRow}>
            <Text style={[styles.switchLabel, { color: palette.text }]}>
              {isZh
                ? "复制验证码后移到已删除"
                : "Move verification mail to Trash after copy"}
            </Text>
            <Switch
              value={current.mail.trashVerificationMailAfterCopy}
              onValueChange={(trashVerificationMailAfterCopy) =>
                void update({
                  mail: { ...current.mail, trashVerificationMailAfterCopy },
                })
              }
            />
          </View>

          <View style={styles.switchRow}>
            <Text style={[styles.switchLabel, { color: palette.text }]}>
              {isZh
                ? "归档或删除时自动标为已读"
                : "Mark read on archive or delete"}
            </Text>
            <Switch
              value={current.mail.markReadOnArchiveOrDelete}
              onValueChange={(markReadOnArchiveOrDelete) =>
                void update({
                  mail: { ...current.mail, markReadOnArchiveOrDelete },
                })
              }
            />
          </View>
        </View>

        {/* Version footer */}
        <View style={styles.footer}>
          <Text style={[styles.footerText, { color: palette.textSubtle }]}>
            MailX Mobile 0.1.0 · Core {hostStatus?.coreVersion ?? "—"}
          </Text>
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
    padding: 16,
    gap: 14,
    paddingBottom: 48,
  },
  cardRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    padding: 16,
    borderRadius: 18,
  },
  rowLeft: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  rowTitle: {
    fontSize: 16,
    fontWeight: "600",
  },
  rowRight: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  card: {
    padding: 16,
    borderRadius: 18,
    gap: 12,
  },
  sectionTitle: {
    fontSize: 15,
    fontWeight: "700",
  },
  subLabel: {
    fontSize: 12,
    fontWeight: "600",
  },
  switchRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
    paddingTop: 2,
  },
  switchLabel: {
    flex: 1,
    fontSize: 14,
  },
  footer: {
    alignItems: "center",
    paddingTop: 8,
  },
  footerText: {
    fontSize: 12,
  },
});
