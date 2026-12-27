import React, { useEffect, useState } from "react";
import {
  ActivityIndicator,
  KeyboardAvoidingView,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Switch,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Stack, useLocalSearchParams } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  ConversationMode,
  DefaultNetworkRoute,
  LanguagePreference,
  ListDensity,
  MailboxLabel,
  MailTheme,
  NetworkRouteTestResult,
  OfflineWindow,
  PreviewLines,
  ProxyKind,
  RemoteImagePolicy,
  SwipeAction,
  SyncWindow,
  TagIndicatorStyle,
  ThemeMode,
  ThreadExpand,
  ThreadOrder,
  WeekStartsOn,
} from "@mailx/generated/accounts";

import { AnimatedCollapsible } from "@/components/AnimatedCollapsible";
import {
  GlassButton,
  GlassPillGroup,
} from "@/components/glass/GlassPrimitives";
import {
  isMobileSettingsSection,
  offlineExceedsSync,
  parseProxyPort,
  parseTrustedImageInput,
  type MobileSettingsSection,
} from "@/features/settings/settings-helpers";
import { canAccountSend } from "@/lib/compose-helpers";
import { formatBytes } from "@/lib/date-groups";
import { formatMobileError } from "@/lib/errors";
import { mobileClient } from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

const APP_VERSION = "0.1.0";
const SWIPE_OPTIONS: SwipeAction[] = [
  "archive",
  "read",
  "star",
  "snooze",
  "setAside",
  "delete",
  "none",
];
const SYNC_WINDOWS: SyncWindow[] = ["days30", "days90", "year1", "all"];
const OFFLINE_WINDOWS: OfflineWindow[] = [
  "off",
  "days7",
  "days30",
  "days90",
  "year1",
  "all",
];
const UNDO_SECONDS_OPTIONS = [0, 5, 10, 20, 30] as const;
const WEEK_START_OPTIONS: WeekStartsOn[] = ["monday", "sunday", "saturday"];

const PROJECT_LINKS = [
  {
    key: "github",
    icon: "logo-github" as const,
    url: "https://github.com/GuqierMcl/MailX",
  },
  {
    key: "bug",
    icon: "bug-outline" as const,
    url: "https://github.com/GuqierMcl/MailX/issues/new/choose",
  },
  {
    key: "releases",
    icon: "sparkles-outline" as const,
    url: "https://github.com/GuqierMcl/MailX/releases",
  },
] as const;

export default function SettingsSectionScreen() {
  const { section: rawSection } = useLocalSearchParams<{ section?: string }>();
  const section: MobileSettingsSection = isMobileSettingsSection(rawSection)
    ? rawSection
    : "general";

  const insets = useSafeAreaInsets();
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const queryClient = useQueryClient();
  const { settings, patchSettings, hostStatus, accounts, showToast } =
    useMailxApp();

  const current = settings?.settings;

  // Network form state
  const storedRoute = current?.network.route;
  const [routeMode, setRouteMode] = useState<DefaultNetworkRoute["kind"]>(
    storedRoute?.kind ?? "system",
  );
  const [proxyKind, setProxyKind] = useState<ProxyKind>(
    storedRoute?.kind === "custom" ? storedRoute.proxyKind : "socks5",
  );
  const [proxyHost, setProxyHost] = useState(
    storedRoute?.kind === "custom" ? storedRoute.host : "",
  );
  const [proxyPort, setProxyPort] = useState(
    storedRoute?.kind === "custom" ? String(storedRoute.port) : "",
  );
  const [proxyUser, setProxyUser] = useState(
    storedRoute?.kind === "custom" ? storedRoute.username : "",
  );
  const [proxyPassword, setProxyPassword] = useState("");
  const [imageProxyDns, setImageProxyDns] = useState(
    storedRoute?.kind === "custom" ? storedRoute.imageProxyDns : false,
  );
  const [networkError, setNetworkError] = useState<string | null>(null);
  const [networkSaving, setNetworkSaving] = useState(false);
  const [networkTesting, setNetworkTesting] = useState(false);
  const [networkTestResult, setNetworkTestResult] =
    useState<NetworkRouteTestResult | null>(null);

  // Security trusted-source input state
  const [trustedInput, setTrustedInput] = useState("");
  const [trustedError, setTrustedError] = useState<string | null>(null);
  const [clearingCache, setClearingCache] = useState(false);

  useEffect(() => {
    if (!storedRoute) return;
    setRouteMode(storedRoute.kind);
    if (storedRoute.kind === "custom") {
      setProxyKind(storedRoute.proxyKind);
      setProxyHost(storedRoute.host);
      setProxyPort(String(storedRoute.port));
      setProxyUser(storedRoute.username);
      setImageProxyDns(storedRoute.imageProxyDns);
    }
  }, [storedRoute]);

  const proxyPasswordQuery = useQuery({
    queryKey: ["networkProxyPassword"],
    queryFn: () => mobileClient.networkProxyPassword(),
    enabled: section === "network",
  });

  const sectionTitle = t(`settings:mobile.sections.${section}`, {
    defaultValue: section,
  });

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

  const windowLabel = (win: OfflineWindow | SyncWindow): string => {
    switch (win) {
      case "off":
        return t("settings:mobile.windowOff", { defaultValue: "Off" });
      case "days7":
        return t("settings:mobile.windowDays7", { defaultValue: "7 days" });
      case "days30":
        return t("settings:mobile.windowDays30", { defaultValue: "30 days" });
      case "days90":
        return t("settings:mobile.windowDays90", { defaultValue: "90 days" });
      case "year1":
        return t("settings:mobile.windowYear1", { defaultValue: "1 year" });
      case "all":
        return t("settings:mobile.windowAll", { defaultValue: "All" });
    }
  };

  const weekStartLabel = (day: WeekStartsOn): string => {
    switch (day) {
      case "sunday":
        return t("settings:mobile.weekSunday", { defaultValue: "Sunday" });
      case "saturday":
        return t("settings:mobile.weekSaturday", { defaultValue: "Saturday" });
      default:
        return t("settings:mobile.weekMonday", { defaultValue: "Monday" });
    }
  };

  const handleSelectRouteMode = (mode: DefaultNetworkRoute["kind"]) => {
    setRouteMode(mode);
    setNetworkError(null);
    setNetworkTestResult(null);
    if (mode === "system" || mode === "direct") {
      void update({ network: { route: { kind: mode } } });
    }
  };

  const handleSaveCustomRoute = async () => {
    const trimmedHost = proxyHost.trim();
    const parsedPort = parseProxyPort(proxyPort);
    if (!trimmedHost || parsedPort === null) {
      setNetworkError(
        t("settings:mobile.networkInvalidHostPort", {
          defaultValue: "Enter a valid proxy host and port (1–65535).",
        }),
      );
      return;
    }
    setNetworkError(null);
    setNetworkSaving(true);
    try {
      if (proxyPassword.length > 0) {
        await mobileClient.setNetworkProxyPassword(proxyPassword);
        setProxyPassword("");
        void queryClient.invalidateQueries({
          queryKey: ["networkProxyPassword"],
        });
      }
      await patchSettings({
        network: {
          route: {
            kind: "custom",
            proxyKind,
            host: trimmedHost,
            port: parsedPort,
            username: proxyUser.trim(),
            imageProxyDns,
          },
        },
      });
      showToast(
        t("settings:mobile.networkSaved", {
          defaultValue: "Network route saved",
        }),
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    } finally {
      setNetworkSaving(false);
    }
  };

  const handleClearProxyPassword = async () => {
    try {
      await mobileClient.removeNetworkProxyPassword();
      setProxyPassword("");
      void queryClient.invalidateQueries({
        queryKey: ["networkProxyPassword"],
      });
      showToast(
        t("settings:mobile.proxyPasswordCleared", {
          defaultValue: "Proxy password cleared",
        }),
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleTestNetworkRoute = async () => {
    if (networkTesting) return;
    setNetworkError(null);
    setNetworkTestResult(null);

    if (routeMode === "custom") {
      const trimmedHost = proxyHost.trim();
      const parsedPort = parseProxyPort(proxyPort);
      if (!trimmedHost || parsedPort === null) {
        setNetworkError(
          t("settings:mobile.networkInvalidHostPort", {
            defaultValue: "Enter a valid proxy host and port (1–65535).",
          }),
        );
        return;
      }
      setNetworkTesting(true);
      try {
        const hasStoredPw = proxyPasswordQuery.data?.configured ?? false;
        const password =
          proxyPassword.length > 0
            ? ({ kind: "inline", value: proxyPassword } as const)
            : hasStoredPw
              ? ({ kind: "stored", scope: "network" } as const)
              : ({ kind: "none" } as const);
        const result = await mobileClient.testNetworkRoute({
          kind: "proxy",
          proxyKind,
          host: trimmedHost,
          port: parsedPort,
          username: proxyUser.trim(),
          password,
        });
        setNetworkTestResult(result);
      } catch (error: unknown) {
        setNetworkError(formatMobileError(error, t));
      } finally {
        setNetworkTesting(false);
      }
      return;
    }

    setNetworkTesting(true);
    try {
      const result = await mobileClient.testNetworkRoute({ kind: "system" });
      setNetworkTestResult(result);
    } catch (error: unknown) {
      setNetworkError(formatMobileError(error, t));
    } finally {
      setNetworkTesting(false);
    }
  };

  const handleClearImageCache = async () => {
    if (clearingCache) return;
    setClearingCache(true);
    try {
      await mobileClient.clearImageCache();
      queryClient.removeQueries({ queryKey: ["avatar"] });
      showToast(
        t("settings:mobile.imageCacheCleared", {
          defaultValue: "Remote image cache cleared",
        }),
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    } finally {
      setClearingCache(false);
    }
  };

  const handleAddTrustedSource = async () => {
    if (!current) return;
    const parsed = parseTrustedImageInput(trustedInput);
    if (!parsed) {
      setTrustedError(
        t("settings:mobile.trustedSourcesInvalid", {
          defaultValue: "Enter a valid email address or domain.",
        }),
      );
      return;
    }
    setTrustedError(null);
    const existingSenders = current.security.trustedImageSenders ?? [];
    const existingDomains = current.security.trustedImageDomains ?? [];
    if (parsed.kind === "sender") {
      if (existingSenders.includes(parsed.value)) {
        setTrustedInput("");
        return;
      }
      await update({
        security: {
          ...current.security,
          trustedImageSenders: [...existingSenders, parsed.value],
        },
      });
      setTrustedInput("");
    } else {
      if (existingDomains.includes(parsed.value)) {
        setTrustedInput("");
        return;
      }
      await update({
        security: {
          ...current.security,
          trustedImageDomains: [...existingDomains, parsed.value],
        },
      });
      setTrustedInput("");
    }
  };

  const handleOpenExternalLink = async (url: string) => {
    try {
      const opened = await mobileClient.openExternalUrl(url);
      if (!opened) {
        mobileClient.copyToClipboard(url);
        showToast(
          t("settings:mobile.aboutLinkCopied", {
            defaultValue: "Could not open browser; link copied to clipboard",
          }),
        );
      }
    } catch {
      mobileClient.copyToClipboard(url);
      showToast(
        t("settings:mobile.aboutLinkCopied", {
          defaultValue: "Could not open browser; link copied to clipboard",
        }),
      );
    }
  };

  if (!current) {
    return (
      <View style={[styles.container, { backgroundColor: palette.canvas }]}>
        <Stack.Screen
          options={{
            title: sectionTitle,
          }}
        />
      </View>
    );
  }

  const sendableAccounts = accounts.filter(canAccountSend);
  const selectedSenderId = sendableAccounts.some(
    (acc) => acc.id === current.compose.defaultAccountId,
  )
    ? current.compose.defaultAccountId
    : "";
  const syncWindow: SyncWindow = current.mail.syncWindow ?? "days30";
  const offlineWindow: OfflineWindow = current.mail.offlineWindow ?? "off";
  const trustedSenders = current.security.trustedImageSenders ?? [];
  const trustedDomains = current.security.trustedImageDomains ?? [];
  const hasStoredProxyPw = proxyPasswordQuery.data?.configured ?? false;

  return (
    <KeyboardAvoidingView
      style={[styles.container, { backgroundColor: palette.canvas }]}
      behavior={Platform.OS === "ios" ? "padding" : undefined}
    >
      <Stack.Screen
        options={{
          title: sectionTitle,
        }}
      />

      <ScrollView
        contentContainerStyle={[
          styles.content,
          { paddingBottom: Math.max(insets.bottom, 16) + 28 },
        ]}
        keyboardShouldPersistTaps="handled"
      >
        {section === "general" ? (
          <View style={[styles.card, { backgroundColor: palette.surface }]}>
            <Text style={[styles.sectionTitle, { color: palette.text }]}>
              {t("settings:mobile.languageTitle", {
                defaultValue: "Interface language",
              })}
            </Text>
            <Text style={[styles.hintText, { color: palette.textMuted }]}>
              {t("settings:mobile.languageHint", {
                defaultValue:
                  "Changes take effect immediately across menus and messages.",
              })}
            </Text>
            <GlassPillGroup spacing={8}>
              {(
                [
                  {
                    value: "system",
                    label: t("settings:mobile.languageSystem", {
                      defaultValue: "System",
                    }),
                  },
                  { value: "zh-CN", label: "简体中文" },
                  { value: "en", label: "English" },
                ] as { value: LanguagePreference; label: string }[]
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
        ) : null}

        {section === "network" ? (
          <View style={[styles.card, { backgroundColor: palette.surface }]}>
            <Text style={[styles.sectionTitle, { color: palette.text }]}>
              {t("settings:mobile.networkRouteTitle", {
                defaultValue: "Default network route",
              })}
            </Text>
            <Text style={[styles.hintText, { color: palette.textMuted }]}>
              {t("settings:mobile.networkRouteHint", {
                defaultValue:
                  "Used by accounts on the default route and remote image fetches; custom proxies never fall back to direct.",
              })}
            </Text>

            <GlassPillGroup spacing={8}>
              {(
                [
                  {
                    value: "system",
                    label: t("settings:mobile.routeSystem", {
                      defaultValue: "System",
                    }),
                  },
                  {
                    value: "direct",
                    label: t("settings:mobile.routeDirect", {
                      defaultValue: "Direct",
                    }),
                  },
                  {
                    value: "custom",
                    label: t("settings:mobile.routeCustom", {
                      defaultValue: "Custom proxy",
                    }),
                  },
                ] as { value: DefaultNetworkRoute["kind"]; label: string }[]
              ).map((opt) => (
                <GlassButton
                  key={opt.value}
                  compact
                  active={routeMode === opt.value}
                  onPress={() => handleSelectRouteMode(opt.value)}
                  label={opt.label}
                  accessibilityLabel={opt.label}
                />
              ))}
            </GlassPillGroup>

            <AnimatedCollapsible open={routeMode === "custom"}>
              <View style={styles.proxyFields}>
                <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                  {t("settings:mobile.proxyProtocol", {
                    defaultValue: "Proxy protocol",
                  })}
                </Text>
                <GlassPillGroup spacing={8}>
                  {(["socks5", "httpConnect"] as ProxyKind[]).map((kind) => (
                    <GlassButton
                      key={kind}
                      compact
                      active={proxyKind === kind}
                      onPress={() => {
                        setProxyKind(kind);
                        setNetworkTestResult(null);
                      }}
                      label={kind === "socks5" ? "SOCKS5" : "HTTP CONNECT"}
                      accessibilityLabel={kind}
                    />
                  ))}
                </GlassPillGroup>

                <View style={styles.inlineRow}>
                  <TextInput
                    value={proxyHost}
                    onChangeText={(text) => {
                      setProxyHost(text);
                      setNetworkError(null);
                    }}
                    placeholder={t("settings:mobile.proxyHost", {
                      defaultValue: "Proxy host",
                    })}
                    placeholderTextColor={palette.textSubtle}
                    autoCapitalize="none"
                    autoCorrect={false}
                    style={[
                      styles.input,
                      styles.flex1,
                      { color: palette.text, borderColor: palette.border },
                    ]}
                  />
                  <TextInput
                    value={proxyPort}
                    onChangeText={(text) => {
                      setProxyPort(text);
                      setNetworkError(null);
                    }}
                    placeholder={t("settings:mobile.proxyPort", {
                      defaultValue: "Port",
                    })}
                    placeholderTextColor={palette.textSubtle}
                    keyboardType="number-pad"
                    style={[
                      styles.input,
                      styles.portInput,
                      { color: palette.text, borderColor: palette.border },
                    ]}
                  />
                </View>

                <TextInput
                  value={proxyUser}
                  onChangeText={setProxyUser}
                  placeholder={t("settings:mobile.proxyUsername", {
                    defaultValue: "Username (optional)",
                  })}
                  placeholderTextColor={palette.textSubtle}
                  autoCapitalize="none"
                  autoCorrect={false}
                  style={[
                    styles.input,
                    { color: palette.text, borderColor: palette.border },
                  ]}
                />

                <TextInput
                  value={proxyPassword}
                  onChangeText={setProxyPassword}
                  placeholder={
                    hasStoredProxyPw
                      ? t("settings:mobile.proxyPasswordSaved", {
                          defaultValue: "Password saved (leave blank to keep)",
                        })
                      : t("settings:mobile.proxyPassword", {
                          defaultValue: "Password (optional)",
                        })
                  }
                  placeholderTextColor={palette.textSubtle}
                  secureTextEntry
                  autoCapitalize="none"
                  autoCorrect={false}
                  style={[
                    styles.input,
                    { color: palette.text, borderColor: palette.border },
                  ]}
                />

                {hasStoredProxyPw ? (
                  <View style={styles.inlineEnd}>
                    <GlassButton
                      compact
                      variant="ghost"
                      destructive
                      onPress={() => void handleClearProxyPassword()}
                      label={t("settings:mobile.proxyPasswordClear", {
                        defaultValue: "Clear password",
                      })}
                      accessibilityLabel={t(
                        "settings:mobile.proxyPasswordClear",
                        { defaultValue: "Clear password" },
                      )}
                    />
                  </View>
                ) : null}

                <View style={styles.switchRow}>
                  <View style={styles.switchTextCol}>
                    <Text style={[styles.switchLabel, { color: palette.text }]}>
                      {t("settings:mobile.imageProxyDns", {
                        defaultValue: "Resolve image hostnames via proxy",
                      })}
                    </Text>
                    <Text
                      style={[styles.switchHint, { color: palette.textSubtle }]}
                    >
                      {t("settings:mobile.imageProxyDnsHint", {
                        defaultValue:
                          "Prevents local DNS leaks when loading remote images.",
                      })}
                    </Text>
                  </View>
                  <Switch
                    value={imageProxyDns}
                    onValueChange={setImageProxyDns}
                  />
                </View>
              </View>
            </AnimatedCollapsible>

            {networkError ? (
              <Text
                selectable
                style={[styles.errorText, { color: palette.destructive }]}
              >
                {networkError}
              </Text>
            ) : null}

            {networkTestResult ? (
              <View
                style={[
                  styles.noticeBox,
                  {
                    backgroundColor: networkTestResult.ok
                      ? palette.surfaceMuted
                      : palette.destructiveBg,
                  },
                ]}
              >
                <View style={styles.noticeHeader}>
                  <Ionicons
                    name={
                      networkTestResult.ok
                        ? "checkmark-circle"
                        : "alert-circle"
                    }
                    size={17}
                    color={
                      networkTestResult.ok
                        ? palette.offlineGreen
                        : palette.destructive
                    }
                  />
                  <Text
                    style={[
                      styles.noticeTitle,
                      {
                        color: networkTestResult.ok
                          ? palette.text
                          : palette.destructive,
                      },
                    ]}
                  >
                    {networkTestResult.ok
                      ? t("settings:mobile.networkTestPassed", {
                          defaultValue: "Route test passed",
                        })
                      : t("settings:mobile.networkTestFailed", {
                          defaultValue: "Route test failed",
                        })}
                  </Text>
                </View>
                {networkTestResult.steps.map((step) => (
                  <Text
                    key={step.step}
                    selectable
                    style={[styles.noticeLine, { color: palette.textMuted }]}
                  >
                    {step.step === "proxyConnect"
                      ? t("settings:networkTestStepProxy", {
                          defaultValue: "Proxy connection",
                        })
                      : t("settings:networkTestStepTarget", {
                          target: `${networkTestResult.targetHost}:${networkTestResult.targetPort}`,
                          defaultValue: `${networkTestResult.targetHost}:${networkTestResult.targetPort}`,
                        })}
                    {" · "}
                    {step.status === "passed"
                      ? `${step.durationMs ?? 0}ms`
                      : step.failure
                        ? t(`settings:networkTestFail_${step.failure}`, {
                            defaultValue: step.failure,
                          })
                        : step.status}
                  </Text>
                ))}
              </View>
            ) : null}

            {routeMode === "custom" ? (
              <GlassPillGroup spacing={10} style={styles.actionRow}>
                <GlassButton
                  compact
                  disabled={networkTesting || networkSaving}
                  onPress={() => void handleTestNetworkRoute()}
                  label={
                    networkTesting
                      ? t("settings:mobile.networkTesting", {
                          defaultValue: "Testing…",
                        })
                      : t("settings:mobile.networkTest", {
                          defaultValue: "Test route",
                        })
                  }
                  accessibilityLabel={t("settings:mobile.networkTest", {
                    defaultValue: "Test route",
                  })}
                  icon={
                    networkTesting ? (
                      <ActivityIndicator
                        size="small"
                        color={palette.primary}
                      />
                    ) : undefined
                  }
                />
                <GlassButton
                  compact
                  variant="primary"
                  disabled={networkSaving || networkTesting}
                  onPress={() => void handleSaveCustomRoute()}
                  label={
                    networkSaving
                      ? t("common:saving", { defaultValue: "Saving…" })
                      : t("common:save", { defaultValue: "Save" })
                  }
                  accessibilityLabel={t("common:save", {
                    defaultValue: "Save",
                  })}
                  icon={
                    networkSaving ? (
                      <ActivityIndicator
                        size="small"
                        color={palette.primaryText}
                      />
                    ) : undefined
                  }
                />
              </GlassPillGroup>
            ) : routeMode === "system" ? (
              <View style={styles.actionRow}>
                <GlassButton
                  compact
                  disabled={networkTesting}
                  onPress={() => void handleTestNetworkRoute()}
                  label={
                    networkTesting
                      ? t("settings:mobile.networkTesting", {
                          defaultValue: "Testing…",
                        })
                      : t("settings:mobile.networkTest", {
                          defaultValue: "Test route",
                        })
                  }
                  accessibilityLabel={t("settings:mobile.networkTest", {
                    defaultValue: "Test route",
                  })}
                  icon={
                    networkTesting ? (
                      <ActivityIndicator
                        size="small"
                        color={palette.primary}
                      />
                    ) : undefined
                  }
                />
              </View>
            ) : null}
          </View>
        ) : null}

        {section === "appearance" ? (
          <>
            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.themeCardTitle", {
                  defaultValue: "Theme & Reading",
                })}
              </Text>

              <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                {t("settings:mobile.themeLabel", { defaultValue: "Theme" })}
              </Text>
              <GlassPillGroup spacing={8}>
                {(
                  [
                    {
                      value: "system",
                      label: t("settings:mobile.themeSystem", {
                        defaultValue: "System",
                      }),
                    },
                    {
                      value: "light",
                      label: t("settings:mobile.themeLight", {
                        defaultValue: "Light",
                      }),
                    },
                    {
                      value: "dark",
                      label: t("settings:mobile.themeDark", {
                        defaultValue: "Dark",
                      }),
                    },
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
                {t("settings:mobile.mailThemeLabel", {
                  defaultValue: "Mail body theme",
                })}
              </Text>
              <GlassPillGroup spacing={8}>
                {(
                  [
                    {
                      value: "follow",
                      label: t("settings:mobile.mailThemeFollow", {
                        defaultValue: "Follow app",
                      }),
                    },
                    {
                      value: "light",
                      label: t("settings:mobile.mailThemeLight", {
                        defaultValue: "Always light",
                      }),
                    },
                  ] as { value: MailTheme; label: string }[]
                ).map((opt) => (
                  <GlassButton
                    key={opt.value}
                    compact
                    active={current.appearance.mailTheme === opt.value}
                    onPress={() =>
                      void update({
                        appearance: {
                          ...current.appearance,
                          mailTheme: opt.value,
                        },
                      })
                    }
                    label={opt.label}
                    accessibilityLabel={opt.label}
                  />
                ))}
              </GlassPillGroup>
            </View>

            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.listCardTitle", {
                  defaultValue: "Mail list",
                })}
              </Text>

              <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                {t("settings:mobile.listDensityLabel", {
                  defaultValue: "List density",
                })}
              </Text>
              <GlassPillGroup spacing={8}>
                {(
                  [
                    {
                      value: "compact",
                      label: t("settings:mobile.densityCompact", {
                        defaultValue: "Compact",
                      }),
                    },
                    {
                      value: "default",
                      label: t("settings:mobile.densityDefault", {
                        defaultValue: "Default",
                      }),
                    },
                    {
                      value: "comfortable",
                      label: t("settings:mobile.densityComfortable", {
                        defaultValue: "Comfortable",
                      }),
                    },
                  ] as { value: ListDensity; label: string }[]
                ).map((opt) => (
                  <GlassButton
                    key={opt.value}
                    compact
                    active={current.appearance.listDensity === opt.value}
                    onPress={() =>
                      void update({
                        appearance: {
                          ...current.appearance,
                          listDensity: opt.value,
                        },
                      })
                    }
                    label={opt.label}
                    accessibilityLabel={opt.label}
                  />
                ))}
              </GlassPillGroup>

              <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                {t("settings:mobile.previewLinesLabel", {
                  defaultValue: "Preview lines",
                })}
              </Text>
              <GlassPillGroup spacing={8}>
                {(
                  [
                    {
                      value: "none",
                      label: t("settings:mobile.previewNone", {
                        defaultValue: "None",
                      }),
                    },
                    {
                      value: "one",
                      label: t("settings:mobile.previewOne", {
                        defaultValue: "1 line",
                      }),
                    },
                    {
                      value: "two",
                      label: t("settings:mobile.previewTwo", {
                        defaultValue: "2 lines",
                      }),
                    },
                    {
                      value: "three",
                      label: t("settings:mobile.previewThree", {
                        defaultValue: "3 lines",
                      }),
                    },
                  ] as { value: PreviewLines; label: string }[]
                ).map((opt) => (
                  <GlassButton
                    key={opt.value}
                    compact
                    active={current.appearance.previewLines === opt.value}
                    onPress={() =>
                      void update({
                        appearance: {
                          ...current.appearance,
                          previewLines: opt.value,
                        },
                      })
                    }
                    label={opt.label}
                    accessibilityLabel={opt.label}
                  />
                ))}
              </GlassPillGroup>

              <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                {t("settings:mobile.mailboxLabelTitle", {
                  defaultValue: "Mailbox indicator",
                })}
              </Text>
              <GlassPillGroup spacing={8}>
                {(
                  [
                    {
                      value: "name",
                      label: t("settings:mobile.mailboxLabelName", {
                        defaultValue: "Name",
                      }),
                    },
                    {
                      value: "bar",
                      label: t("settings:mobile.mailboxLabelBar", {
                        defaultValue: "Color bar",
                      }),
                    },
                    {
                      value: "icon",
                      label: t("settings:mobile.mailboxLabelIcon", {
                        defaultValue: "Icon",
                      }),
                    },
                  ] as { value: MailboxLabel; label: string }[]
                ).map((opt) => (
                  <GlassButton
                    key={opt.value}
                    compact
                    active={current.appearance.mailboxLabel === opt.value}
                    onPress={() =>
                      void update({
                        appearance: {
                          ...current.appearance,
                          mailboxLabel: opt.value,
                        },
                      })
                    }
                    label={opt.label}
                    accessibilityLabel={opt.label}
                  />
                ))}
              </GlassPillGroup>

              <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                {t("settings:mobile.tagIndicatorLabel", {
                  defaultValue: "Tags in mail list",
                })}
              </Text>
              <GlassPillGroup spacing={8}>
                {(
                  [
                    {
                      value: "dotAndName",
                      label: t("settings:mobile.tagDotAndName", {
                        defaultValue: "Dot & name",
                      }),
                    },
                    {
                      value: "dotOnly",
                      label: t("settings:mobile.tagDotOnly", {
                        defaultValue: "Dots only",
                      }),
                    },
                    {
                      value: "hidden",
                      label: t("settings:mobile.tagHidden", {
                        defaultValue: "Hidden",
                      }),
                    },
                  ] as { value: TagIndicatorStyle; label: string }[]
                ).map((opt) => (
                  <GlassButton
                    key={opt.value}
                    compact
                    active={
                      (current.appearance.tagIndicator ?? "dotAndName") ===
                      opt.value
                    }
                    onPress={() =>
                      void update({
                        appearance: {
                          ...current.appearance,
                          tagIndicator: opt.value,
                        },
                      })
                    }
                    label={opt.label}
                    accessibilityLabel={opt.label}
                  />
                ))}
              </GlassPillGroup>

              <View style={styles.switchRow}>
                <Text style={[styles.switchLabel, { color: palette.text }]}>
                  {t("settings:mobile.listDividers", {
                    defaultValue: "Show list dividers",
                  })}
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
                  {t("settings:mobile.showOfflineMarker", {
                    defaultValue: "Show offline ready badge",
                  })}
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

              <View style={styles.switchRow}>
                <Text style={[styles.switchLabel, { color: palette.text }]}>
                  {t("settings:mobile.groupByDate", {
                    defaultValue: "Group by date",
                  })}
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

              <AnimatedCollapsible open={current.appearance.groupByDate}>
                <View style={styles.nestedGroup}>
                  <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                    {t("settings:mobile.weekStartsOn", {
                      defaultValue: "Week starts on",
                    })}
                  </Text>
                  <GlassPillGroup spacing={8}>
                    {WEEK_START_OPTIONS.map((day) => (
                      <GlassButton
                        key={day}
                        compact
                        active={current.appearance.weekStartsOn === day}
                        onPress={() =>
                          void update({
                            appearance: {
                              ...current.appearance,
                              weekStartsOn: day,
                            },
                          })
                        }
                        label={weekStartLabel(day)}
                        accessibilityLabel={weekStartLabel(day)}
                      />
                    ))}
                  </GlassPillGroup>
                </View>
              </AnimatedCollapsible>
            </View>
          </>
        ) : null}

        {section === "receiving" ? (
          <>
            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.conversationCardTitle", {
                  defaultValue: "Conversation view",
                })}
              </Text>

              <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                {t("settings:mobile.conversationModeLabel", {
                  defaultValue: "Grouping",
                })}
              </Text>
              <ScrollView
                horizontal
                showsHorizontalScrollIndicator={false}
                style={styles.horizontalScroll}
                contentContainerStyle={styles.horizontalScrollContent}
              >
                <GlassPillGroup spacing={8}>
                  {(
                    [
                      {
                        value: "listAndReader",
                        label: t(
                          "settings:mobile.conversationModeListAndReader",
                          { defaultValue: "List & reader" },
                        ),
                      },
                      {
                        value: "readerOnly",
                        label: t(
                          "settings:mobile.conversationModeReaderOnly",
                          { defaultValue: "Reader only" },
                        ),
                      },
                      {
                        value: "off",
                        label: t("settings:mobile.conversationModeOff", {
                          defaultValue: "Off",
                        }),
                      },
                    ] as { value: ConversationMode; label: string }[]
                  ).map((opt) => (
                    <GlassButton
                      key={opt.value}
                      compact
                      active={
                        (current.appearance.conversationMode ??
                          "listAndReader") === opt.value
                      }
                      onPress={() =>
                        void update({
                          appearance: {
                            ...current.appearance,
                            conversationMode: opt.value,
                          },
                        })
                      }
                      label={opt.label}
                      accessibilityLabel={opt.label}
                    />
                  ))}
                </GlassPillGroup>
              </ScrollView>

              {(current.appearance.conversationMode ?? "listAndReader") !==
              "off" ? (
                <>
                  <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                    {t("settings:mobile.threadOrderLabel", {
                      defaultValue: "Message order",
                    })}
                  </Text>
                  <GlassPillGroup spacing={8}>
                    {(
                      [
                        {
                          value: "oldestFirst",
                          label: t("settings:mobile.threadOrderOldestFirst", {
                            defaultValue: "Oldest first",
                          }),
                        },
                        {
                          value: "newestFirst",
                          label: t("settings:mobile.threadOrderNewestFirst", {
                            defaultValue: "Newest first",
                          }),
                        },
                      ] as { value: ThreadOrder; label: string }[]
                    ).map((opt) => (
                      <GlassButton
                        key={opt.value}
                        compact
                        active={
                          (current.appearance.threadOrder ?? "oldestFirst") ===
                          opt.value
                        }
                        onPress={() =>
                          void update({
                            appearance: {
                              ...current.appearance,
                              threadOrder: opt.value,
                            },
                          })
                        }
                        label={opt.label}
                        accessibilityLabel={opt.label}
                      />
                    ))}
                  </GlassPillGroup>

                  <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                    {t("settings:mobile.threadExpandLabel", {
                      defaultValue: "Default expansion",
                    })}
                  </Text>
                  <GlassPillGroup spacing={8}>
                    {(
                      [
                        {
                          value: "unreadAndLatest",
                          label: t(
                            "settings:mobile.threadExpandUnreadAndLatest",
                            { defaultValue: "Unread & latest" },
                          ),
                        },
                        {
                          value: "all",
                          label: t("settings:mobile.threadExpandAll", {
                            defaultValue: "Expand all",
                          }),
                        },
                      ] as { value: ThreadExpand; label: string }[]
                    ).map((opt) => (
                      <GlassButton
                        key={opt.value}
                        compact
                        active={
                          (current.appearance.threadExpand ??
                            "unreadAndLatest") === opt.value
                        }
                        onPress={() =>
                          void update({
                            appearance: {
                              ...current.appearance,
                              threadExpand: opt.value,
                            },
                          })
                        }
                        label={opt.label}
                        accessibilityLabel={opt.label}
                      />
                    ))}
                  </GlassPillGroup>

                  <View style={styles.switchRow}>
                    <Text style={[styles.switchLabel, { color: palette.text }]}>
                      {t("settings:mobile.collapseLongThreadsLabel", {
                        defaultValue: "Collapse middle messages",
                      })}
                    </Text>
                    <Switch
                      value={current.appearance.collapseLongThreads ?? true}
                      onValueChange={(collapseLongThreads) =>
                        void update({
                          appearance: {
                            ...current.appearance,
                            collapseLongThreads,
                          },
                        })
                      }
                    />
                  </View>
                </>
              ) : null}
            </View>

            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.readingStateTitle", {
                  defaultValue: "Reading state",
                })}
              </Text>

              <View style={styles.switchRow}>
                <Text style={[styles.switchLabel, { color: palette.text }]}>
                  {t("settings:mobile.autoMarkAsRead", {
                    defaultValue: "Mark as read when opened",
                  })}
                </Text>
                <Switch
                  value={current.mail.autoMarkAsRead ?? true}
                  onValueChange={(autoMarkAsRead) =>
                    void update({
                      mail: { ...current.mail, autoMarkAsRead },
                    })
                  }
                />
              </View>

              <View style={styles.switchRow}>
                <Text style={[styles.switchLabel, { color: palette.text }]}>
                  {t("settings:mobile.markReadOnArchiveOrDelete", {
                    defaultValue: "Mark read on archive or delete",
                  })}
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

            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.syncAndOfflineTitle", {
                  defaultValue: "Sync & Offline cache",
                })}
              </Text>

              <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                {t("settings:mobile.syncWindowLabel", {
                  defaultValue: "Default sync window",
                })}
              </Text>
              <ScrollView
                horizontal
                showsHorizontalScrollIndicator={false}
                style={styles.horizontalScroll}
                contentContainerStyle={styles.horizontalScrollContent}
              >
                <GlassPillGroup spacing={8}>
                  {SYNC_WINDOWS.map((win) => (
                    <GlassButton
                      key={win}
                      compact
                      active={syncWindow === win}
                      onPress={() =>
                        void update({
                          mail: { ...current.mail, syncWindow: win },
                        })
                      }
                      label={windowLabel(win)}
                      accessibilityLabel={windowLabel(win)}
                    />
                  ))}
                </GlassPillGroup>
              </ScrollView>

              <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                {t("settings:mobile.offlineWindowLabel", {
                  defaultValue: "Background offline cache",
                })}
              </Text>
              <ScrollView
                horizontal
                showsHorizontalScrollIndicator={false}
                style={styles.horizontalScroll}
                contentContainerStyle={styles.horizontalScrollContent}
              >
                <GlassPillGroup spacing={8}>
                  {OFFLINE_WINDOWS.map((win) => (
                    <GlassButton
                      key={win}
                      compact
                      active={offlineWindow === win}
                      onPress={() =>
                        void update({
                          mail: { ...current.mail, offlineWindow: win },
                        })
                      }
                      label={windowLabel(win)}
                      accessibilityLabel={windowLabel(win)}
                    />
                  ))}
                </GlassPillGroup>
              </ScrollView>

              {offlineExceedsSync(offlineWindow, syncWindow) ? (
                <Text style={[styles.hintText, { color: palette.warning }]}>
                  {t("settings:mobile.offlineExceedsSyncHint", {
                    defaultValue:
                      "Offline cache only covers messages within your sync window.",
                  })}
                </Text>
              ) : null}
            </View>
          </>
        ) : null}

        {section === "compose" ? (
          <>
            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.defaultSenderTitle", {
                  defaultValue: "Default sender account",
                })}
              </Text>
              <Text style={[styles.hintText, { color: palette.textMuted }]}>
                {t("settings:mobile.defaultSenderHint", {
                  defaultValue: "Used when composing from cross-account views.",
                })}
              </Text>

              <View style={styles.optionList}>
                <Pressable
                  onPress={() =>
                    void update({
                      compose: { ...current.compose, defaultAccountId: "" },
                    })
                  }
                  accessibilityRole="radio"
                  accessibilityState={{ checked: selectedSenderId === "" }}
                  style={({ pressed }) => [
                    styles.selectRow,
                    selectedSenderId === ""
                      ? { backgroundColor: palette.controlActiveBg }
                      : pressed
                        ? { backgroundColor: palette.surfaceMuted }
                        : undefined,
                  ]}
                >
                  <Text
                    style={[
                      styles.selectRowTitle,
                      {
                        color:
                          selectedSenderId === ""
                            ? palette.controlActiveText
                            : palette.text,
                      },
                    ]}
                  >
                    {t("settings:mobile.defaultSenderAuto", {
                      defaultValue: "Automatic",
                    })}
                  </Text>
                  {selectedSenderId === "" ? (
                    <Ionicons
                      name="checkmark"
                      size={18}
                      color={palette.controlActiveText}
                    />
                  ) : null}
                </Pressable>

                {sendableAccounts.map((acc) => {
                  const selected = selectedSenderId === acc.id;
                  return (
                    <Pressable
                      key={acc.id}
                      onPress={() =>
                        void update({
                          compose: {
                            ...current.compose,
                            defaultAccountId: acc.id,
                          },
                        })
                      }
                      accessibilityRole="radio"
                      accessibilityState={{ checked: selected }}
                      style={({ pressed }) => [
                        styles.selectRow,
                        selected
                          ? { backgroundColor: palette.controlActiveBg }
                          : pressed
                            ? { backgroundColor: palette.surfaceMuted }
                            : undefined,
                      ]}
                    >
                      <View style={styles.flex1}>
                        <Text
                          style={[
                            styles.selectRowTitle,
                            {
                              color: selected
                                ? palette.controlActiveText
                                : palette.text,
                            },
                          ]}
                          numberOfLines={1}
                        >
                          {acc.displayName}
                        </Text>
                        <Text
                          style={[
                            styles.selectRowSubtitle,
                            { color: palette.textSubtle },
                          ]}
                          numberOfLines={1}
                        >
                          {acc.emailAddress}
                        </Text>
                      </View>
                      {selected ? (
                        <Ionicons
                          name="checkmark"
                          size={18}
                          color={palette.controlActiveText}
                        />
                      ) : null}
                    </Pressable>
                  );
                })}
              </View>
            </View>

            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.undoSendTitle", {
                  defaultValue: "Undo send",
                })}
              </Text>
              <Text style={[styles.hintText, { color: palette.textMuted }]}>
                {t("settings:mobile.undoSendHint", {
                  defaultValue:
                    "Holds outgoing mail briefly in Outbox so you can cancel and edit.",
                })}
              </Text>

              <ScrollView
                horizontal
                showsHorizontalScrollIndicator={false}
                style={styles.horizontalScroll}
                contentContainerStyle={styles.horizontalScrollContent}
              >
                <GlassPillGroup spacing={8}>
                  {UNDO_SECONDS_OPTIONS.map((sec) => {
                    const label =
                      sec === 0
                        ? t("settings:mobile.undoOff", { defaultValue: "Off" })
                        : t("settings:mobile.undoSeconds", {
                            seconds: sec,
                            defaultValue: `${sec}s`,
                          });
                    return (
                      <GlassButton
                        key={sec}
                        compact
                        active={current.compose.undoSendSeconds === sec}
                        onPress={() =>
                          void update({
                            compose: {
                              ...current.compose,
                              undoSendSeconds: sec,
                            },
                          })
                        }
                        label={label}
                        accessibilityLabel={label}
                      />
                    );
                  })}
                </GlassPillGroup>
              </ScrollView>
            </View>
          </>
        ) : null}

        {section === "enhancements" ? (
          <>
            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.swipesTitle", {
                  defaultValue: "Inbox swipe gestures",
                })}
              </Text>

              <Text style={[styles.subLabel, { color: palette.textMuted }]}>
                {t("settings:mobile.swipeLeft", { defaultValue: "Swipe left" })}
              </Text>
              <ScrollView
                horizontal
                showsHorizontalScrollIndicator={false}
                style={styles.horizontalScroll}
                contentContainerStyle={styles.horizontalScrollContent}
              >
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
                {t("settings:mobile.swipeRight", {
                  defaultValue: "Swipe right",
                })}
              </Text>
              <ScrollView
                horizontal
                showsHorizontalScrollIndicator={false}
                style={styles.horizontalScroll}
                contentContainerStyle={styles.horizontalScrollContent}
              >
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
            </View>

            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.verificationCodesTitle", {
                  defaultValue: "Verification codes",
                })}
              </Text>

              <View style={styles.switchRow}>
                <Text style={[styles.switchLabel, { color: palette.text }]}>
                  {t("settings:mobile.markOtpReadAfterCopy", {
                    defaultValue: "Mark verification mail as read after copy",
                  })}
                </Text>
                <Switch
                  value={current.mail.markVerificationMailReadAfterCopy}
                  onValueChange={(markVerificationMailReadAfterCopy) =>
                    void update({
                      mail: {
                        ...current.mail,
                        markVerificationMailReadAfterCopy,
                      },
                    })
                  }
                />
              </View>

              <View style={styles.switchRow}>
                <Text style={[styles.switchLabel, { color: palette.text }]}>
                  {t("settings:mobile.trashOtpAfterCopy", {
                    defaultValue: "Move verification mail to Trash after copy",
                  })}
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
            </View>
          </>
        ) : null}

        {section === "security" ? (
          <>
            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.remoteImagesTitle", {
                  defaultValue: "Remote images",
                })}
              </Text>
              <GlassPillGroup spacing={8}>
                {(
                  [
                    {
                      value: "ask",
                      label: t("settings:mobile.remoteImagesAsk", {
                        defaultValue: "Ask",
                      }),
                    },
                    {
                      value: "automatic",
                      label: t("settings:mobile.remoteImagesAuto", {
                        defaultValue: "Always",
                      }),
                    },
                    {
                      value: "never",
                      label: t("settings:mobile.remoteImagesNever", {
                        defaultValue: "Never",
                      }),
                    },
                  ] as { value: RemoteImagePolicy; label: string }[]
                ).map((opt) => (
                  <GlassButton
                    key={opt.value}
                    compact
                    active={current.security.remoteImages === opt.value}
                    onPress={() =>
                      void update({
                        security: {
                          ...current.security,
                          remoteImages: opt.value,
                        },
                      })
                    }
                    label={opt.label}
                    accessibilityLabel={opt.label}
                  />
                ))}
              </GlassPillGroup>

              <View style={styles.switchRow}>
                <View style={styles.switchTextCol}>
                  <Text style={[styles.switchLabel, { color: palette.text }]}>
                    {t("settings:mobile.senderAvatarsLabel", {
                      defaultValue: "Show sender avatars",
                    })}
                  </Text>
                  <Text
                    style={[styles.switchHint, { color: palette.textMuted }]}
                  >
                    {t("settings:mobile.senderAvatarsHint", {
                      defaultValue:
                        "Online lookup is required. The lookup service can learn whose messages you receive.",
                    })}
                  </Text>
                </View>
                <Switch
                  value={current.security.senderAvatars}
                  onValueChange={(senderAvatars) =>
                    void update({
                      security: {
                        ...current.security,
                        senderAvatars,
                      },
                    })
                  }
                />
              </View>

              <View style={styles.switchRow}>
                <Text style={[styles.switchLabel, { color: palette.text }]}>
                  {t("settings:mobile.imageCacheLabel", {
                    defaultValue: "Cached remote images",
                  })}
                </Text>
                <GlassButton
                  compact
                  disabled={clearingCache}
                  onPress={() => void handleClearImageCache()}
                  label={t("settings:mobile.clearImageCache", {
                    defaultValue: "Clear cache",
                  })}
                  accessibilityLabel={t("settings:mobile.clearImageCache", {
                    defaultValue: "Clear cache",
                  })}
                  icon={
                    clearingCache ? (
                      <ActivityIndicator
                        size="small"
                        color={palette.primary}
                      />
                    ) : undefined
                  }
                />
              </View>
            </View>

            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.trustedSourcesTitle", {
                  defaultValue: "Trusted senders & domains",
                })}
              </Text>
              <Text style={[styles.hintText, { color: palette.textMuted }]}>
                {t("settings:mobile.trustedSourcesHint", {
                  defaultValue:
                    "When policy is Ask, messages from these addresses or domains load remote images automatically.",
                })}
              </Text>

              <View style={styles.inlineRow}>
                <TextInput
                  value={trustedInput}
                  onChangeText={(text) => {
                    setTrustedInput(text);
                    if (trustedError) setTrustedError(null);
                  }}
                  placeholder={t("settings:mobile.trustedSourcesPlaceholder", {
                    defaultValue: "e.g. news@example.com or example.com",
                  })}
                  placeholderTextColor={palette.textSubtle}
                  autoCapitalize="none"
                  autoCorrect={false}
                  keyboardType="email-address"
                  returnKeyType="done"
                  onSubmitEditing={() => void handleAddTrustedSource()}
                  style={[
                    styles.input,
                    styles.flex1,
                    { color: palette.text, borderColor: palette.border },
                  ]}
                />
                <GlassButton
                  compact
                  active
                  disabled={!trustedInput.trim()}
                  onPress={() => void handleAddTrustedSource()}
                  label={t("common:add", { defaultValue: "Add" })}
                  accessibilityLabel={t("common:add", { defaultValue: "Add" })}
                />
              </View>

              {trustedError ? (
                <Text style={[styles.errorText, { color: palette.destructive }]}>
                  {trustedError}
                </Text>
              ) : null}

              {trustedDomains.length === 0 && trustedSenders.length === 0 ? (
                <Text style={[styles.hintText, { color: palette.textSubtle }]}>
                  {t("settings:mobile.trustedSourcesEmpty", {
                    defaultValue: "No trusted senders or domains yet",
                  })}
                </Text>
              ) : (
                <View style={styles.optionList}>
                  {trustedDomains.map((domain) => (
                    <View
                      key={`domain:${domain}`}
                      style={[
                        styles.trustedRow,
                        { backgroundColor: palette.surfaceMuted },
                      ]}
                    >
                      <View style={styles.trustedLeft}>
                        <Text
                          selectable
                          style={[styles.trustedText, { color: palette.text }]}
                          numberOfLines={1}
                        >
                          @{domain}
                        </Text>
                        <View
                          style={[
                            styles.domainBadge,
                            { backgroundColor: palette.surface },
                          ]}
                        >
                          <Text
                            style={[
                              styles.domainBadgeText,
                              { color: palette.textSubtle },
                            ]}
                          >
                            {t("settings:mobile.trustedDomainBadge", {
                              defaultValue: "Domain",
                            })}
                          </Text>
                        </View>
                      </View>
                      <GlassButton
                        compact
                        variant="nav"
                        onPress={() =>
                          void update({
                            security: {
                              ...current.security,
                              trustedImageDomains: trustedDomains.filter(
                                (item) => item !== domain,
                              ),
                            },
                          })
                        }
                        accessibilityLabel={t(
                          "settings:mobile.removeTrustedSource",
                          { defaultValue: "Remove trusted source" },
                        )}
                        icon={
                          <Ionicons
                            name="close"
                            size={16}
                            color={palette.textMuted}
                          />
                        }
                      />
                    </View>
                  ))}

                  {trustedSenders.map((sender) => (
                    <View
                      key={`sender:${sender}`}
                      style={[
                        styles.trustedRow,
                        { backgroundColor: palette.surfaceMuted },
                      ]}
                    >
                      <Text
                        selectable
                        style={[
                          styles.trustedText,
                          styles.flex1,
                          { color: palette.text },
                        ]}
                        numberOfLines={1}
                      >
                        {sender}
                      </Text>
                      <GlassButton
                        compact
                        variant="nav"
                        onPress={() =>
                          void update({
                            security: {
                              ...current.security,
                              trustedImageSenders: trustedSenders.filter(
                                (item) => item !== sender,
                              ),
                            },
                          })
                        }
                        accessibilityLabel={t(
                          "settings:mobile.removeTrustedSource",
                          { defaultValue: "Remove trusted source" },
                        )}
                        icon={
                          <Ionicons
                            name="close"
                            size={16}
                            color={palette.textMuted}
                          />
                        }
                      />
                    </View>
                  ))}
                </View>
              )}
            </View>
          </>
        ) : null}

        {section === "about" ? (
          <>
            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text
                selectable
                style={[styles.aboutAppName, { color: palette.text }]}
              >
                {t("settings:mobile.aboutAppTitle", {
                  defaultValue: "MailX Mobile",
                })}{" "}
                v{APP_VERSION}
              </Text>

              <View style={styles.infoRow}>
                <Text style={[styles.infoLabel, { color: palette.textMuted }]}>
                  {t("settings:mobile.aboutCoreVersion", {
                    defaultValue: "Core version",
                  })}
                </Text>
                <Text
                  selectable
                  style={[styles.infoValue, { color: palette.text }]}
                >
                  {hostStatus?.coreVersion ?? "—"}
                </Text>
              </View>

              <View style={styles.infoRow}>
                <Text style={[styles.infoLabel, { color: palette.textMuted }]}>
                  {t("settings:mobile.aboutDbSize", {
                    defaultValue: "Local database size",
                  })}
                </Text>
                <Text
                  selectable
                  style={[styles.infoValue, { color: palette.text }]}
                >
                  {formatBytes(hostStatus?.sqliteSizeBytes ?? 0)}
                </Text>
              </View>
            </View>

            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.sectionTitle, { color: palette.text }]}>
                {t("settings:mobile.aboutProjectTitle", {
                  defaultValue: "Project & Feedback",
                })}
              </Text>
              <View style={styles.optionList}>
                {PROJECT_LINKS.map((item) => {
                  const title =
                    item.key === "github"
                      ? t("settings:mobile.aboutGithub", {
                          defaultValue: "GitHub Repository",
                        })
                      : item.key === "bug"
                        ? t("settings:mobile.aboutBug", {
                            defaultValue: "Report an issue",
                          })
                        : t("settings:mobile.aboutReleases", {
                            defaultValue: "Release notes",
                          });
                  const desc =
                    item.key === "github"
                      ? t("settings:mobile.aboutGithubDesc", {
                          defaultValue: "Browse source code and progress",
                        })
                      : item.key === "bug"
                        ? t("settings:mobile.aboutBugDesc", {
                            defaultValue:
                              "Report a bug or provider compatibility issue",
                          })
                        : t("settings:mobile.aboutReleasesDesc", {
                            defaultValue:
                              "View version changelog and downloads",
                          });
                  return (
                    <Pressable
                      key={item.key}
                      onPress={() => void handleOpenExternalLink(item.url)}
                      accessibilityRole="link"
                      accessibilityLabel={title}
                      style={({ pressed }) => [
                        styles.linkRow,
                        pressed
                          ? { backgroundColor: palette.surfaceMuted }
                          : undefined,
                      ]}
                    >
                      <Ionicons
                        name={item.icon}
                        size={20}
                        color={palette.textMuted}
                      />
                      <View style={styles.flex1}>
                        <Text
                          style={[styles.selectRowTitle, { color: palette.text }]}
                        >
                          {title}
                        </Text>
                        <Text
                          style={[
                            styles.selectRowSubtitle,
                            { color: palette.textSubtle },
                          ]}
                        >
                          {desc}
                        </Text>
                      </View>
                      <Ionicons
                        name="open-outline"
                        size={17}
                        color={palette.textSubtle}
                      />
                    </Pressable>
                  );
                })}
              </View>
            </View>
          </>
        ) : null}
      </ScrollView>
    </KeyboardAvoidingView>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  content: {
    paddingHorizontal: 16,
    paddingTop: 10,
    gap: 14,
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
    fontSize: 13,
    fontWeight: "500",
    marginTop: 2,
  },
  hintText: {
    fontSize: 13,
    lineHeight: 18,
  },
  errorText: {
    fontSize: 13,
    lineHeight: 18,
  },
  switchRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
    paddingVertical: 2,
  },
  switchTextCol: {
    flex: 1,
    gap: 2,
  },
  switchLabel: {
    fontSize: 15,
    flex: 1,
  },
  switchHint: {
    fontSize: 12,
    lineHeight: 16,
  },
  nestedGroup: {
    gap: 8,
    paddingTop: 4,
  },
  horizontalScroll: {
    overflow: "visible",
  },
  horizontalScrollContent: {
    paddingVertical: 4,
    paddingHorizontal: 2,
  },
  proxyFields: {
    gap: 10,
    paddingTop: 6,
  },
  inlineRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  inlineEnd: {
    alignItems: "flex-end",
  },
  flex1: {
    flex: 1,
  },
  input: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 12,
    paddingHorizontal: 12,
    paddingVertical: 10,
    fontSize: 15,
  },
  portInput: {
    width: 92,
  },
  actionRow: {
    paddingTop: 4,
  },
  noticeBox: {
    borderRadius: 12,
    padding: 12,
    gap: 4,
  },
  noticeHeader: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  noticeTitle: {
    fontSize: 14,
    fontWeight: "600",
  },
  noticeLine: {
    fontSize: 12,
    lineHeight: 17,
  },
  optionList: {
    gap: 4,
  },
  selectRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 12,
    gap: 10,
  },
  selectRowTitle: {
    fontSize: 15,
    fontWeight: "500",
  },
  selectRowSubtitle: {
    fontSize: 12,
    marginTop: 1,
  },
  trustedRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingLeft: 12,
    paddingRight: 6,
    paddingVertical: 6,
    borderRadius: 12,
    gap: 8,
  },
  trustedLeft: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  trustedText: {
    fontSize: 14,
    flexShrink: 1,
  },
  domainBadge: {
    paddingHorizontal: 6,
    paddingVertical: 2,
    borderRadius: 6,
  },
  domainBadgeText: {
    fontSize: 11,
    fontWeight: "600",
  },
  aboutAppName: {
    fontSize: 18,
    fontWeight: "700",
  },
  infoRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
    paddingVertical: 2,
  },
  infoLabel: {
    fontSize: 14,
  },
  infoValue: {
    fontSize: 14,
    fontWeight: "500",
    fontVariant: ["tabular-nums"],
  },
  linkRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingHorizontal: 10,
    paddingVertical: 10,
    borderRadius: 12,
  },
});
