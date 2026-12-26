import React, { useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Image,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQueryClient } from "@tanstack/react-query";
import { Stack, useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type { Account } from "@mailx/generated/accounts";

import {
  GlassButton,
  GlassPillGroup,
} from "@/components/glass/GlassPrimitives";
import { findMobileProvider } from "@/features/accounts/providers";
import { formatMobileError } from "@/lib/errors";
import { mobileClient } from "@/lib/mobile-client";
import { resolveMobileAccountSyncDisplay } from "@/lib/sync-status";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

export default function AccountsScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const queryClient = useQueryClient();
  const { accounts, syncStates, syncQuietNow, showToast } = useMailxApp();

  const [verifyingId, setVerifyingId] = useState<string | null>(null);

  const handleVerifySaved = async (account: Account) => {
    if (verifyingId) return;
    setVerifyingId(account.id);
    try {
      const report = await mobileClient.verifyAccountConnection(
        account.id,
        account.revision,
      );
      const ok =
        report.imap.status === "verified" && report.smtp.status === "verified";
      Alert.alert(
        ok
          ? t("accounts:verifySuccess", { defaultValue: "Connection OK" })
          : t("accounts:verifyFailed", { defaultValue: "Connection issues" }),
        `IMAP: ${report.imap.status}${report.imap.code ? ` (${report.imap.code})` : ""}\nSMTP: ${report.smtp.status}${report.smtp.code ? ` (${report.smtp.code})` : ""}`,
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    } finally {
      setVerifyingId(null);
    }
  };

  const handleRemove = (account: Account) => {
    Alert.alert(
      t("accounts:removeConfirmTitle", { defaultValue: "Remove account?" }),
      t("accounts:removeConfirmBody", {
        account: account.emailAddress,
        defaultValue: `Remove ${account.emailAddress} and its local cache from this device? Mail on the server is not affected.`,
      }),
      [
        {
          text: t("common:cancel", { defaultValue: "Cancel" }),
          style: "cancel",
        },
        {
          text: t("common:delete", { defaultValue: "Remove" }),
          style: "destructive",
          onPress: () => {
            void mobileClient
              .accountsRemove({
                accountId: account.id,
                expectedRevision: account.revision,
                confirmAuthoritativeDestroy: false,
              })
              .then(() => {
                void queryClient.invalidateQueries({ queryKey: ["accounts"] });
                void queryClient.invalidateQueries({ queryKey: ["emails"] });
                showToast(
                  t("accounts:removed", { defaultValue: "Account removed" }),
                );
              })
              .catch((err: unknown) => showToast(formatMobileError(err, t)));
          },
        },
      ],
    );
  };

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
          styles.list,
          { paddingBottom: Math.max(insets.bottom, 16) + 24 },
        ]}
      >
        {accounts.length === 0 ? (
          <View style={styles.empty}>
            <Text style={[styles.emptyText, { color: palette.textMuted }]}>
              {t("accounts:emptyTitle", { defaultValue: "No accounts configured" })}
            </Text>
            <GlassButton
              variant="primary"
              onPress={() => router.push("/accounts/add")}
              label={t("accounts:addAccount", { defaultValue: "Add account" })}
              accessibilityLabel={t("accounts:addAccount", {
                defaultValue: "Add account",
              })}
            />
          </View>
        ) : (
          accounts.map((account) => {
            const provider = findMobileProvider(account.providerId);
            const sync = syncStates[account.id];
            const syncDisplay = resolveMobileAccountSyncDisplay(
              sync,
              syncQuietNow,
            );
            const verifying = verifyingId === account.id;
            return (
              <View
                key={account.id}
                style={[styles.card, { backgroundColor: palette.surface }]}
              >
                <View style={styles.cardTop}>
                  {provider.logo ? (
                    <Image
                      source={provider.logo}
                      style={[
                        styles.logo,
                        provider.logoShape === "launcher"
                          ? styles.launcherLogo
                          : undefined,
                      ]}
                      resizeMode="contain"
                    />
                  ) : (
                    <View
                      style={[
                        styles.colorCircle,
                        { backgroundColor: account.color || palette.primary },
                      ]}
                    >
                      <Ionicons name="mail" size={16} color={palette.onBrand} />
                    </View>
                  )}

                  <View style={styles.info}>
                    <Text
                      style={[styles.name, { color: palette.text }]}
                      numberOfLines={1}
                    >
                      {account.displayName}
                    </Text>
                    <Text
                      style={[styles.email, { color: palette.textMuted }]}
                      numberOfLines={1}
                    >
                      {account.emailAddress}
                    </Text>
                    {syncDisplay.kind === "stopped" ? (
                      <Text
                        style={[styles.errText, { color: palette.destructive }]}
                        numberOfLines={2}
                      >
                        {t(`errors:${syncDisplay.failure.code}`, {
                          defaultValue: syncDisplay.failure.message,
                        })}
                      </Text>
                    ) : syncDisplay.kind === "retrying" ? (
                      <Text
                        style={[styles.errText, { color: palette.warning }]}
                        numberOfLines={2}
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
                        style={[styles.statusText, { color: palette.primary }]}
                      >
                        {t("mail:syncing", { defaultValue: "Syncing…" })}
                      </Text>
                    ) : (
                      <Text
                        style={[styles.statusText, { color: palette.textSubtle }]}
                      >
                        {t("accounts:connected", { defaultValue: "Connected" })}
                      </Text>
                    )}
                  </View>
                </View>

                <View style={styles.actions}>
                  <GlassPillGroup spacing={8}>
                    <GlassButton
                      compact
                      disabled={verifying}
                      onPress={() => void handleVerifySaved(account)}
                      accessibilityLabel={t("accounts:testConnection", {
                        defaultValue: "Verify connection",
                      })}
                      icon={
                        verifying ? (
                          <ActivityIndicator
                            size="small"
                            color={palette.primary}
                          />
                        ) : (
                          <Ionicons
                            name="shield-checkmark-outline"
                            size={17}
                            color={palette.text}
                          />
                        )
                      }
                    />
                    <GlassButton
                      compact
                      onPress={() =>
                        router.push(
                          `/accounts/add?editId=${encodeURIComponent(account.id)}`,
                        )
                      }
                      accessibilityLabel={t("common:edit", {
                        defaultValue: "Edit",
                      })}
                      icon={
                        <Ionicons
                          name="create-outline"
                          size={17}
                          color={palette.text}
                        />
                      }
                    />
                    <GlassButton
                      compact
                      destructive
                      onPress={() => handleRemove(account)}
                      accessibilityLabel={t("common:delete", {
                        defaultValue: "Remove",
                      })}
                      icon={
                        <Ionicons
                          name="trash-outline"
                          size={17}
                          color={palette.destructive}
                        />
                      }
                    />
                  </GlassPillGroup>
                </View>
              </View>
            );
          })
        )}
      </ScrollView>
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  list: {
    padding: 16,
    gap: 12,
    paddingBottom: 40,
  },
  empty: {
    paddingTop: 64,
    alignItems: "center",
    gap: 14,
  },
  emptyText: {
    fontSize: 15,
  },
  card: {
    borderRadius: 18,
    padding: 16,
    gap: 14,
  },
  cardTop: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
  },
  logo: {
    width: 34,
    height: 34,
  },
  launcherLogo: {
    borderRadius: 8,
  },
  colorCircle: {
    width: 34,
    height: 34,
    borderRadius: 17,
    alignItems: "center",
    justifyContent: "center",
  },
  info: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  name: {
    fontSize: 16,
    fontWeight: "700",
  },
  email: {
    fontSize: 13,
  },
  statusText: {
    fontSize: 12,
    marginTop: 2,
  },
  errText: {
    fontSize: 12,
    marginTop: 2,
  },
  actions: {
    flexDirection: "row",
    justifyContent: "flex-end",
  },
});
