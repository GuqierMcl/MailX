import React from "react";
import {
  ActivityIndicator,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import * as Haptics from "expo-haptics";
import { Stack, useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import { GlassButton } from "@/components/glass/GlassPrimitives";
import {
  ProviderLogoBadge,
  SettingsGroup,
} from "@/components/settings/SettingsPrimitives";
import { findMobileProvider } from "@/features/accounts/providers";
import { classifyAccountAttention } from "@/lib/e2ee-sync-helpers";
import { resolveMobileAccountSyncDisplay } from "@/lib/sync-status";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

export default function AccountsScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const { accounts, syncStates, syncQuietNow } = useMailxApp();

  return (
    <View style={[styles.container, { backgroundColor: palette.canvas }]}>
      <Stack.Screen
        options={{
          title: t("accounts:manageAccounts", { defaultValue: "Accounts" }),
          headerRight: () => (
            <GlassButton
              compact
              active
              variant="nav"
              inNativeHeader
              onPress={() => router.push("/accounts/add")}
              accessibilityLabel={t("accounts:addAccount", {
                defaultValue: "Add account",
              })}
              icon={<Ionicons name="add" size={22} color={palette.primary} />}
            />
          ),
        }}
      />

      <ScrollView
        contentContainerStyle={[
          styles.content,
          { paddingBottom: Math.max(insets.bottom, 16) + 28 },
        ]}
      >
        {accounts.length === 0 ? (
          <View style={styles.empty}>
            <View
              style={[
                styles.emptyBadge,
                { backgroundColor: palette.surface },
              ]}
            >
              <Ionicons
                name="mail-open-outline"
                size={28}
                color={palette.primary}
              />
            </View>
            <Text style={[styles.emptyTitle, { color: palette.text }]}>
              {t("accounts:emptyTitle", { defaultValue: "Welcome to MailX" })}
            </Text>
            <Text style={[styles.emptyDesc, { color: palette.textMuted }]}>
              {t("accounts:emptyDescription", {
                defaultValue:
                  "Add a mail account to start syncing your local-first inbox.",
              })}
            </Text>
            <GlassButton
              variant="primary"
              onPress={() => router.push("/accounts/add")}
              label={t("accounts:addAccount", { defaultValue: "Add account" })}
              accessibilityLabel={t("accounts:addAccount", {
                defaultValue: "Add account",
              })}
              style={styles.emptyCta}
            />
          </View>
        ) : (
          <SettingsGroup
            footer={t("accounts:listHint", {
              defaultValue:
                "Tap an account to edit servers, credentials, routing, or remove it.",
            })}
          >
            {accounts.map((account) => {
              const provider = findMobileProvider(account.providerId);
              const sync = syncStates[account.id];
              const syncDisplay = resolveMobileAccountSyncDisplay(
                sync,
                syncQuietNow,
              );
              const attention = classifyAccountAttention(account);
              const attentionStatus =
                attention.kind === "missingPassword"
                  ? {
                      text: t("accounts:statusMissingPassword", {
                        defaultValue: "Password needed",
                      }),
                      color: palette.warning,
                    }
                  : attention.kind === "needsSecurityConfirm"
                    ? {
                        text: t("accounts:statusNeedsSecurityConfirm", {
                          defaultValue: "Security confirmation needed",
                        }),
                        color: palette.warning,
                      }
                    : attention.kind === "oauthReauth"
                      ? {
                          text: t("accounts:statusOauthReauth", {
                            defaultValue: "Sign-in required",
                          }),
                          color: palette.warning,
                        }
                      : attention.kind === "unsupportedMobileOauth"
                        ? {
                            text: t("accounts:statusUnsupportedMobileOauth", {
                              defaultValue: "Not supported on mobile (OAuth)",
                            }),
                            color: palette.textSubtle,
                          }
                        : attention.kind === "desktopProtocol"
                        ? {
                            text: t("accounts:statusDesktopProtocol", {
                              defaultValue: "Desktop protocol (read-only)",
                            }),
                            color: palette.textSubtle,
                          }
                        : null;

              return (
                <Pressable
                  key={account.id}
                  onPress={() => {
                    if (Platform.OS === "ios") {
                      void Haptics.impactAsync(
                        Haptics.ImpactFeedbackStyle.Light,
                      );
                    }
                    router.push({
                      pathname: "/accounts/add",
                      params: { editId: account.id },
                    });
                  }}
                  accessibilityRole="button"
                  accessibilityLabel={`${account.displayName}, ${account.emailAddress}`}
                  style={({ pressed }) => [
                    styles.accountRow,
                    pressed
                      ? { backgroundColor: palette.rowPressBg }
                      : undefined,
                  ]}
                >
                  <ProviderLogoBadge
                    provider={provider}
                    accountColor={account.color}
                    showColorDot
                    size={40}
                  />

                  <View style={styles.info}>
                    <View style={styles.nameRow}>
                      <Text
                        style={[styles.name, { color: palette.text }]}
                        numberOfLines={1}
                      >
                        {account.displayName}
                      </Text>
                      {attention.protocolBadge ? (
                        <View
                          style={[
                            styles.protocolBadge,
                            { backgroundColor: palette.surfaceMuted },
                          ]}
                        >
                          <Text
                            style={[
                              styles.protocolBadgeText,
                              { color: palette.textMuted },
                            ]}
                          >
                            {attention.protocolBadge}
                          </Text>
                        </View>
                      ) : null}
                    </View>
                    <Text
                      style={[styles.email, { color: palette.textMuted }]}
                      numberOfLines={1}
                    >
                      {account.emailAddress}
                    </Text>

                    <View style={styles.statusRow}>
                      {attentionStatus ? (
                        <>
                          <View
                            style={[
                              styles.statusDot,
                              { backgroundColor: attentionStatus.color },
                            ]}
                          />
                          <Text
                            style={[
                              styles.statusText,
                              { color: attentionStatus.color },
                            ]}
                            numberOfLines={1}
                          >
                            {attentionStatus.text}
                          </Text>
                        </>
                      ) : (
                        <>
                          {syncDisplay.kind === "syncing" ? (
                            <ActivityIndicator
                              size="small"
                              color={palette.primary}
                              style={styles.syncSpinner}
                            />
                          ) : (
                            <View
                              style={[
                                styles.statusDot,
                                {
                                  backgroundColor:
                                    syncDisplay.kind === "stopped"
                                      ? palette.destructive
                                      : syncDisplay.kind === "retrying"
                                        ? palette.warning
                                        : palette.offlineGreen,
                                },
                              ]}
                            />
                          )}

                          {syncDisplay.kind === "stopped" ? (
                            <Text
                              style={[
                                styles.statusText,
                                { color: palette.destructive },
                              ]}
                              numberOfLines={1}
                            >
                              {t(`errors:${syncDisplay.failure.code}`, {
                                defaultValue: syncDisplay.failure.message,
                              })}
                            </Text>
                          ) : syncDisplay.kind === "retrying" ? (
                            <Text
                              style={[
                                styles.statusText,
                                { color: palette.warning },
                              ]}
                              numberOfLines={1}
                            >
                              {t("accounts:syncRetrying", {
                                reason: t(`errors:${syncDisplay.failure.code}`, {
                                  defaultValue: syncDisplay.failure.message,
                                }),
                                defaultValue: `Retrying: ${syncDisplay.failure.message}`,
                              })}
                            </Text>
                          ) : syncDisplay.kind === "syncing" ? (
                            <Text
                              style={[
                                styles.statusText,
                                { color: palette.primary },
                              ]}
                              numberOfLines={1}
                            >
                              {t("mail:syncing", { defaultValue: "Syncing…" })}
                            </Text>
                          ) : (
                            <Text
                              style={[
                                styles.statusText,
                                { color: palette.textSubtle },
                              ]}
                              numberOfLines={1}
                            >
                              {t("accounts:connected", { defaultValue: "Connected" })}
                            </Text>
                          )}
                        </>
                      )}
                    </View>
                  </View>

                  <Ionicons
                    name="chevron-forward"
                    size={17}
                    color={palette.textSubtle}
                  />
                </Pressable>
              );
            })}
          </SettingsGroup>
        )}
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
    paddingTop: 12,
    gap: 18,
  },
  empty: {
    paddingTop: 64,
    paddingHorizontal: 24,
    alignItems: "center",
    gap: 10,
  },
  emptyBadge: {
    width: 60,
    height: 60,
    borderRadius: 18,
    alignItems: "center",
    justifyContent: "center",
    marginBottom: 4,
  },
  emptyTitle: {
    fontSize: 18,
    fontWeight: "700",
    textAlign: "center",
  },
  emptyDesc: {
    fontSize: 14,
    lineHeight: 20,
    textAlign: "center",
  },
  emptyCta: {
    marginTop: 8,
  },
  accountRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 13,
    paddingHorizontal: 12,
    paddingVertical: 12,
    borderRadius: 13,
  },
  info: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  nameRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  name: {
    fontSize: 16,
    fontWeight: "600",
    flexShrink: 1,
  },
  protocolBadge: {
    paddingHorizontal: 6,
    paddingVertical: 1.5,
    borderRadius: 6,
  },
  protocolBadgeText: {
    fontSize: 10.5,
    fontWeight: "700",
    letterSpacing: 0.2,
  },
  email: {
    fontSize: 13.5,
  },
  statusRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    marginTop: 2,
  },
  statusDot: {
    width: 6,
    height: 6,
    borderRadius: 3,
    flexShrink: 0,
  },
  syncSpinner: {
    transform: [{ scale: 0.62 }],
    width: 12,
    height: 12,
  },
  statusText: {
    fontSize: 12,
    flex: 1,
  },
});
