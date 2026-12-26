import React, { useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Image,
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
import { useQueryClient } from "@tanstack/react-query";
import { Stack, useLocalSearchParams, useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  Account,
  CertificateDetails,
  ConnectionInput,
  DraftConnectionVerification,
  ProxyKind,
  RouteInput,
  TlsMode,
} from "@mailx/generated/accounts";

import {
  GlassButton,
  GlassPillGroup,
} from "@/components/glass/GlassPrimitives";
import {
  findMobileProvider,
  MOBILE_PROVIDERS,
  type MobileMailProvider,
} from "@/features/accounts/providers";
import { formatMobileError } from "@/lib/errors";
import { generateUuidV4, mobileClient } from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";
import {
  ACCOUNT_COLOR_PRESETS,
  DEFAULT_ACCOUNT_COLOR,
} from "@/theme/tokens";

const ACCOUNT_COLORS = ACCOUNT_COLOR_PRESETS;

export default function AddEditAccountScreen() {
  const { editId } = useLocalSearchParams<{ editId?: string }>();
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t, i18n } = useTranslation();
  const { palette } = useMailxTheme();
  const { showToast } = useMailxApp();
  const queryClient = useQueryClient();
  const isZh = i18n.language.startsWith("zh");

  const [existing, setExisting] = useState<Account | null>(null);
  const [selectedProvider, setSelectedProvider] =
    useState<MobileMailProvider | null>(editId ? null : null);

  // Common form fields
  const [displayName, setDisplayName] = useState("");
  const [emailAddress, setEmailAddress] = useState("");
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [color, setColor] = useState<string | null>(DEFAULT_ACCOUNT_COLOR);

  // Generic IMAP/SMTP server fields
  const [imapHost, setImapHost] = useState("");
  const [imapPort, setImapPort] = useState("993");
  const [imapTls, setImapTls] = useState<TlsMode>("implicit");
  const [imapUser, setImapUser] = useState("");
  const [imapTrustedCert, setImapTrustedCert] = useState<string | undefined>(
    undefined,
  );

  const [smtpHost, setSmtpHost] = useState("");
  const [smtpPort, setSmtpPort] = useState("465");
  const [smtpTls, setSmtpTls] = useState<TlsMode>("implicit");
  const [smtpUser, setSmtpUser] = useState("");
  const [smtpTrustedCert, setSmtpTrustedCert] = useState<string | undefined>(
    undefined,
  );

  // Dangerous plaintext confirmation (custom servers only)
  const [confirmPlaintextRisk, setConfirmPlaintextRisk] = useState(false);

  // Route / Proxy fields
  const [routeKind, setRouteKind] = useState<"inherit" | "direct" | "custom">(
    "inherit",
  );
  const [proxyKind, setProxyKind] = useState<ProxyKind>("socks5");
  const [proxyHost, setProxyHost] = useState("");
  const [proxyPort, setProxyPort] = useState("1080");
  const [proxyUser, setProxyUser] = useState("");
  const [proxyPass, setProxyPass] = useState("");

  // Verification & submit state
  const [verifying, setVerifying] = useState(false);
  const [verificationReport, setVerificationReport] =
    useState<DraftConnectionVerification | null>(null);
  const verificationAbortRef = useRef<AbortController | null>(null);
  const [saving, setSaving] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  // Load existing account when editing
  useEffect(() => {
    if (!editId) return;
    let cancelled = false;
    void mobileClient
      .accountsGet(decodeURIComponent(editId))
      .then((acc) => {
        if (cancelled) return;
        setExisting(acc);
        setSelectedProvider(findMobileProvider(acc.providerId));
        setDisplayName(acc.displayName);
        setEmailAddress(acc.emailAddress);
        setColor(acc.color ?? null);
        if ("imap" in acc && "smtp" in acc) {
          setImapHost(acc.imap.host);
          setImapPort(String(acc.imap.port));
          setImapTls(acc.imap.tls);
          setImapUser(acc.imap.username);
          setImapTrustedCert(acc.imap.trustedCertificate);
          setSmtpHost(acc.smtp.host);
          setSmtpPort(String(acc.smtp.port));
          setSmtpTls(acc.smtp.tls);
          setSmtpUser(acc.smtp.username);
          setSmtpTrustedCert(acc.smtp.trustedCertificate);
          if (acc.imap.tls === "none" || acc.smtp.tls === "none") {
            setConfirmPlaintextRisk(true);
          }
        }
        if (acc.route.kind === "custom") {
          setRouteKind("custom");
          setProxyKind(acc.route.proxyKind);
          setProxyHost(acc.route.host);
          setProxyPort(String(acc.route.port));
          setProxyUser(acc.route.authentication?.username ?? "");
        } else if (acc.route.kind === "direct") {
          setRouteKind("direct");
        } else {
          setRouteKind("inherit");
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) setFormError(formatMobileError(err, t));
      });
    return () => {
      cancelled = true;
    };
  }, [editId, t]);

  const chooseProvider = (provider: MobileMailProvider) => {
    setSelectedProvider(provider);
    setVerificationReport(null);
    setFormError(null);
    setImapTrustedCert(undefined);
    setSmtpTrustedCert(undefined);
    setConfirmPlaintextRisk(false);
    setShowAdvanced(provider.id === null);
    setImapUser("");
    setSmtpUser("");
    if (provider.servers) {
      setImapHost(provider.servers.imap.host);
      setImapPort(String(provider.servers.imap.port));
      setImapTls(provider.servers.imap.tls);
      setSmtpHost(provider.servers.smtp.host);
      setSmtpPort(String(provider.servers.smtp.port));
      setSmtpTls(provider.servers.smtp.tls);
    } else {
      setImapHost("");
      setImapPort("993");
      setImapTls("implicit");
      setSmtpHost("");
      setSmtpPort("465");
      setSmtpTls("implicit");
    }
  };

  const isCustomServer = selectedProvider?.id === null;
  const usesPlaintext = isCustomServer && (imapTls === "none" || smtpTls === "none");

  const buildConnectionInput = (): ConnectionInput | null => {
    const trimmedEmail = emailAddress.trim();
    if (!trimmedEmail || !trimmedEmail.includes("@")) {
      setFormError(
        t("accounts:emailRequired", {
          defaultValue: "Please enter a valid email address.",
        }),
      );
      return null;
    }
    if (!existing && !password.trim()) {
      setFormError(
        t("accounts:passwordRequired", {
          defaultValue: "Please enter your password or authorization code.",
        }),
      );
      return null;
    }
    if (usesPlaintext && !confirmPlaintextRisk) {
      setFormError(
        isZh
          ? "已选择明文不加密传输，请先阅读警告并手动勾选确认风险。"
          : "Plaintext connection selected. Please review the warning and confirm the risk.",
      );
      return null;
    }

    const parsedImapPort = Number.parseInt(imapPort, 10);
    const parsedSmtpPort = Number.parseInt(smtpPort, 10);
    if (
      !imapHost.trim() ||
      !smtpHost.trim() ||
      !Number.isFinite(parsedImapPort) ||
      !Number.isFinite(parsedSmtpPort)
    ) {
      setFormError(
        t("accounts:serverRequired", {
          defaultValue: "Please fill in valid IMAP and SMTP host/port values.",
        }),
      );
      return null;
    }

    let route: RouteInput =
      routeKind === "inherit" ? { kind: "inherit" } : { kind: "direct" };
    if (routeKind === "custom") {
      const pPort = Number.parseInt(proxyPort, 10);
      if (!proxyHost.trim() || !Number.isFinite(pPort)) {
        setFormError(
          t("accounts:proxyRequired", {
            defaultValue: "Please fill in valid proxy host and port.",
          }),
        );
        return null;
      }
      const preserveImageProxyDns =
        existing?.route.kind === "custom" ? existing.route.imageProxyDns : false;
      route = {
        kind: "custom",
        proxyKind,
        host: proxyHost.trim(),
        port: pPort,
        dns: "proxy",
        imageProxyDns: preserveImageProxyDns,
        confirmImageProxyDns: preserveImageProxyDns,
        authentication: proxyUser.trim()
          ? {
              username: proxyUser.trim(),
              password: proxyPass
                ? { action: "replace", value: proxyPass }
                : { action: "keep" },
            }
          : null,
      };
    }

    const secretUpdate = password.trim()
      ? ({ action: "replace", value: password } as const)
      : ({ action: "keep" } as const);

    return {
      emailAddress: trimmedEmail,
      providerId: selectedProvider?.id ?? null,
      imap: {
        host: imapHost.trim(),
        port: parsedImapPort,
        tls: isCustomServer ? imapTls : (selectedProvider?.servers?.imap.tls ?? "implicit"),
        username: imapUser.trim() || trimmedEmail,
        ...(isCustomServer && imapTrustedCert
          ? { trustedCertificate: imapTrustedCert }
          : {}),
      },
      smtp: {
        host: smtpHost.trim(),
        port: parsedSmtpPort,
        tls: isCustomServer ? smtpTls : (selectedProvider?.servers?.smtp.tls ?? "implicit"),
        username: smtpUser.trim() || trimmedEmail,
        ...(isCustomServer && smtpTrustedCert
          ? { trustedCertificate: smtpTrustedCert }
          : {}),
      },
      authentication: {
        kind: "password",
        mode: "shared",
        password: secretUpdate,
      },
      route,
    };
  };

  const handleTestConnection = async () => {
    setFormError(null);
    const connection = buildConnectionInput();
    if (!connection) return;

    verificationAbortRef.current?.abort();
    const controller = new AbortController();
    verificationAbortRef.current = controller;
    setVerifying(true);
    setVerificationReport(null);

    try {
      const report = await mobileClient.verifyDraftConnection(
        connection,
        controller.signal,
      );
      setVerificationReport(report);
    } catch (error: unknown) {
      if (error instanceof Error && error.name === "AbortError") {
        return;
      }
      setFormError(formatMobileError(error, t));
    } finally {
      if (verificationAbortRef.current === controller) {
        verificationAbortRef.current = null;
      }
      setVerifying(false);
    }
  };

  const handleCancelVerification = () => {
    verificationAbortRef.current?.abort();
  };

  const confirmTrustCert = (
    protocol: "imap" | "smtp",
    cert: CertificateDetails,
  ) => {
    Alert.alert(
      isZh
        ? `信任此 ${protocol.toUpperCase()} 证书？（高风险）`
        : `Trust this ${protocol.toUpperCase()} certificate? (High risk)`,
      `${isZh ? "仅对此账号的此端点生效。请核对证书指纹与主题：" : "Applies only to this endpoint of this account. Verify details:"}\n\nSubject: ${cert.subject}\nIssuer: ${cert.issuer}\nSHA-256: ${cert.sha256}`,
      [
        { text: t("common:cancel", { defaultValue: "Cancel" }), style: "cancel" },
        {
          text: isZh ? "确认信任此指纹" : "Trust exact fingerprint",
          style: "destructive",
          onPress: () => {
            if (protocol === "imap") setImapTrustedCert(cert.sha256);
            else setSmtpTrustedCert(cert.sha256);
          },
        },
      ],
    );
  };

  const handleSave = async () => {
    setFormError(null);
    const connection = buildConnectionInput();
    if (!connection) return;

    const name = displayName.trim() || emailAddress.trim().split("@")[0] || "Mail";
    setSaving(true);
    try {
      if (existing) {
        const updatedProfile = await mobileClient.accountsUpdateProfile({
          accountId: existing.id,
          profile: {
            displayName: name,
            color,
            senderName: existing.senderName ?? null,
            useProviderIcon: true,
            syncWindow: existing.syncWindow ?? null,
            syncInterval: existing.syncInterval ?? null,
          },
        });
        await mobileClient.accountsUpdateConnection({
          accountId: existing.id,
          expectedRevision: updatedProfile.revision,
          connection,
        });
        showToast(t("accounts:saved", { defaultValue: "Account updated" }));
      } else {
        await mobileClient.accountsCreate({
          requestId: generateUuidV4(),
          config: {
            displayName: name,
            color,
            senderName: null,
            useProviderIcon: true,
            syncWindow: null,
            syncInterval: null,
            ...connection,
          },
        });
        showToast(t("accounts:added", { defaultValue: "Account added" }));
      }
      await queryClient.invalidateQueries({ queryKey: ["accounts"] });
      await queryClient.invalidateQueries({ queryKey: ["folders"] });
      await queryClient.invalidateQueries({ queryKey: ["emails"] });
      router.back();
    } catch (error: unknown) {
      setFormError(formatMobileError(error, t));
    } finally {
      setSaving(false);
    }
  };

  return (
    <KeyboardAvoidingView
      style={[styles.container, { backgroundColor: palette.canvas }]}
      behavior={Platform.OS === "ios" ? "padding" : undefined}
    >
      <Stack.Screen
        options={{
          title: existing
            ? t("accounts:editAccount", { defaultValue: "Edit account" })
            : selectedProvider
              ? isZh
                ? selectedProvider.nameZh
                : selectedProvider.nameEn
              : t("accounts:addAccount", { defaultValue: "Add account" }),
          headerLeft: () =>
            selectedProvider && !existing ? (
              <GlassButton
                compact
                variant="nav"
                inNativeHeader
                onPress={() => setSelectedProvider(null)}
                accessibilityLabel={t("common:back", { defaultValue: "Back" })}
                icon={
                  <Ionicons
                    name="chevron-back"
                    size={22}
                    color={palette.text}
                  />
                }
              />
            ) : undefined,
        }}
      />

      {!selectedProvider ? (
        <ScrollView
          contentContainerStyle={[
            styles.pickerContent,
            { paddingBottom: Math.max(insets.bottom, 16) + 28 },
          ]}
        >
          <Text style={[styles.sectionHint, { color: palette.textMuted }]}>
            {t("accounts:chooseProvider", {
              defaultValue: "Choose your mail provider",
            })}
          </Text>
          {MOBILE_PROVIDERS.map((provider) => (
            <Pressable
              key={provider.id ?? "generic"}
              onPress={() => chooseProvider(provider)}
              style={({ pressed }) => [
                styles.providerRow,
                {
                  backgroundColor: pressed
                    ? palette.surfaceMuted
                    : palette.surface,
                },
              ]}
            >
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
                    styles.genericIcon,
                    { backgroundColor: palette.controlActiveBg },
                  ]}
                >
                  <Ionicons
                    name="server-outline"
                    size={18}
                    color={palette.primary}
                  />
                </View>
              )}
              <View style={styles.providerInfo}>
                <Text style={[styles.providerName, { color: palette.text }]}>
                  {isZh ? provider.nameZh : provider.nameEn}
                </Text>
                <Text
                  style={[styles.providerDomain, { color: palette.textSubtle }]}
                >
                  {provider.domainHint}
                </Text>
              </View>
              <Ionicons
                name="chevron-forward"
                size={18}
                color={palette.textSubtle}
              />
            </Pressable>
          ))}
        </ScrollView>
      ) : (
        <ScrollView
          contentContainerStyle={[
            styles.formContent,
            { paddingBottom: Math.max(insets.bottom, 16) + 28 },
          ]}
          keyboardShouldPersistTaps="handled"
        >
          <View
            style={[styles.helpBox, { backgroundColor: palette.surface }]}
          >
            <Text style={[styles.helpText, { color: palette.textMuted }]}>
              {isZh ? selectedProvider.helpZh : selectedProvider.helpEn}
            </Text>
          </View>

          <View style={[styles.card, { backgroundColor: palette.surface }]}>
            <Text style={[styles.fieldLabel, { color: palette.textMuted }]}>
              {t("accounts:displayName", { defaultValue: "Account name" })}
            </Text>
            <TextInput
              value={displayName}
              onChangeText={setDisplayName}
              placeholder={isZh ? "例如：工作邮箱" : "e.g. Work"}
              placeholderTextColor={palette.textSubtle}
              style={[
                styles.input,
                { color: palette.text, borderColor: palette.border },
              ]}
            />

            <Text style={[styles.fieldLabel, { color: palette.textMuted }]}>
              {t("accounts:emailAddress", { defaultValue: "Email address" })}
            </Text>
            <TextInput
              value={emailAddress}
              onChangeText={setEmailAddress}
              placeholder={`you@${selectedProvider.domainHint === "custom" || selectedProvider.domainHint === "organization" ? "example.com" : selectedProvider.domainHint}`}
              placeholderTextColor={palette.textSubtle}
              autoCapitalize="none"
              autoCorrect={false}
              keyboardType="email-address"
              style={[
                styles.input,
                { color: palette.text, borderColor: palette.border },
              ]}
            />

            <Text style={[styles.fieldLabel, { color: palette.textMuted }]}>
              {selectedProvider.credentialKind === "authorizationCode"
                ? isZh
                  ? "客户端授权码"
                  : "Authorization code"
                : selectedProvider.credentialKind === "appPassword"
                  ? isZh
                    ? "应用专用密码"
                    : "App password"
                  : selectedProvider.credentialKind === "clientPassword"
                    ? isZh
                      ? "客户端专用密码"
                      : "Client-specific password"
                    : isZh
                      ? "密码"
                      : "Password"}
            </Text>
            <View
              style={[
                styles.passwordRow,
                { borderColor: palette.border },
              ]}
            >
              <TextInput
                value={password}
                onChangeText={setPassword}
                placeholder={
                  existing
                    ? isZh
                      ? "留空以保留当前密码"
                      : "Leave blank to keep existing"
                    : "••••••••••••"
                }
                placeholderTextColor={palette.textSubtle}
                secureTextEntry={!showPassword}
                autoCapitalize="none"
                autoCorrect={false}
                spellCheck={false}
                style={[styles.passwordInput, { color: palette.text }]}
              />
              <Pressable
                onPress={() => setShowPassword((prev) => !prev)}
                hitSlop={8}
                accessibilityRole="button"
                accessibilityLabel={
                  showPassword
                    ? isZh
                      ? "隐藏密码"
                      : "Hide password"
                    : isZh
                      ? "显示密码"
                      : "Show password"
                }
              >
                <Ionicons
                  name={showPassword ? "eye-off-outline" : "eye-outline"}
                  size={20}
                  color={palette.textMuted}
                />
              </Pressable>
            </View>

            <Text style={[styles.fieldLabel, { color: palette.textMuted }]}>
              {isZh ? "账号标识色" : "Account color"}
            </Text>
            <View style={styles.colorRow}>
              {ACCOUNT_COLORS.map((hex) => {
                const active = color === hex;
                return (
                  <Pressable
                    key={hex ?? "none"}
                    onPress={() => setColor(hex)}
                    style={[
                      styles.colorSwatch,
                      {
                        backgroundColor: hex ?? palette.surfaceMuted,
                        borderColor: active ? palette.text : palette.border,
                        borderWidth: active ? 2.5 : 1,
                      },
                    ]}
                  />
                );
              })}
            </View>
          </View>

          {/* Server settings: always expanded for custom servers, collapsible for presets */}
          {!isCustomServer ? (
            <Pressable
              onPress={() => setShowAdvanced((prev) => !prev)}
              style={[styles.advancedToggle, { backgroundColor: palette.surface }]}
            >
              <Text style={[styles.cardTitle, { color: palette.text }]}>
                {isZh ? "高级设置（自定义收发用户名 / 服务器）" : "Advanced settings (custom username / server)"}
              </Text>
              <Ionicons
                name={showAdvanced ? "chevron-up" : "chevron-down"}
                size={18}
                color={palette.textMuted}
              />
            </Pressable>
          ) : null}

          {isCustomServer || showAdvanced ? (
            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.cardTitle, { color: palette.text }]}>
                IMAP
              </Text>
              <TextInput
                value={imapHost}
                onChangeText={setImapHost}
                placeholder="imap.example.com"
                placeholderTextColor={palette.textSubtle}
                autoCapitalize="none"
                autoCorrect={false}
                style={[
                  styles.input,
                  { color: palette.text, borderColor: palette.border },
                ]}
              />
              <View style={styles.inlineRow}>
                <TextInput
                  value={imapPort}
                  onChangeText={setImapPort}
                  placeholder="993"
                  keyboardType="number-pad"
                  placeholderTextColor={palette.textSubtle}
                  style={[
                    styles.input,
                    styles.portInput,
                    { color: palette.text, borderColor: palette.border },
                  ]}
                />
                <TextInput
                  value={imapUser}
                  onChangeText={setImapUser}
                  placeholder={isZh ? "IMAP 用户名（默认同邮箱）" : "IMAP username (optional)"}
                  autoCapitalize="none"
                  autoCorrect={false}
                  placeholderTextColor={palette.textSubtle}
                  style={[
                    styles.input,
                    styles.flex1,
                    { color: palette.text, borderColor: palette.border },
                  ]}
                />
              </View>
              {isCustomServer ? (
                <GlassPillGroup spacing={6}>
                  {(["implicit", "startTls", "none"] as TlsMode[]).map((mode) => (
                    <GlassButton
                      key={`imap-${mode}`}
                      compact
                      active={imapTls === mode}
                      destructive={mode === "none" && imapTls === "none"}
                      onPress={() => {
                        setImapTls(mode);
                        if (mode === "none") setConfirmPlaintextRisk(false);
                      }}
                      label={
                        mode === "implicit"
                          ? "SSL/TLS"
                          : mode === "startTls"
                            ? "STARTTLS"
                            : isZh
                              ? "不加密"
                              : "None"
                      }
                      accessibilityLabel={`IMAP TLS ${mode}`}
                    />
                  ))}
                </GlassPillGroup>
              ) : null}
              {imapTrustedCert ? (
                <View
                  style={[
                    styles.riskBadge,
                    { backgroundColor: palette.warningBg },
                  ]}
                >
                  <Text
                    style={[styles.riskText, { color: palette.warning }]}
                    numberOfLines={2}
                  >
                    {isZh
                      ? `已固定信任 IMAP 证书指纹：${imapTrustedCert.slice(0, 16)}…`
                      : `Pinned IMAP certificate: ${imapTrustedCert.slice(0, 16)}…`}
                  </Text>
                  <Pressable onPress={() => setImapTrustedCert(undefined)}>
                    <Text style={{ color: palette.destructive, fontWeight: "600" }}>
                      {t("common:clear", { defaultValue: "Clear" })}
                    </Text>
                  </Pressable>
                </View>
              ) : null}

              <Text
                style={[styles.cardTitle, { color: palette.text, marginTop: 12 }]}
              >
                SMTP
              </Text>
              <TextInput
                value={smtpHost}
                onChangeText={setSmtpHost}
                placeholder="smtp.example.com"
                placeholderTextColor={palette.textSubtle}
                autoCapitalize="none"
                autoCorrect={false}
                style={[
                  styles.input,
                  { color: palette.text, borderColor: palette.border },
                ]}
              />
              <View style={styles.inlineRow}>
                <TextInput
                  value={smtpPort}
                  onChangeText={setSmtpPort}
                  placeholder="465"
                  keyboardType="number-pad"
                  placeholderTextColor={palette.textSubtle}
                  style={[
                    styles.input,
                    styles.portInput,
                    { color: palette.text, borderColor: palette.border },
                  ]}
                />
                <TextInput
                  value={smtpUser}
                  onChangeText={setSmtpUser}
                  placeholder={isZh ? "用户名（默认同邮箱）" : "Username (optional)"}
                  autoCapitalize="none"
                  autoCorrect={false}
                  placeholderTextColor={palette.textSubtle}
                  style={[
                    styles.input,
                    styles.flex1,
                    { color: palette.text, borderColor: palette.border },
                  ]}
                />
              </View>
              {isCustomServer ? (
                <GlassPillGroup spacing={6}>
                  {(["implicit", "startTls", "none"] as TlsMode[]).map((mode) => (
                    <GlassButton
                      key={`smtp-${mode}`}
                      compact
                      active={smtpTls === mode}
                      destructive={mode === "none" && smtpTls === "none"}
                      onPress={() => {
                        setSmtpTls(mode);
                        if (mode === "none") setConfirmPlaintextRisk(false);
                      }}
                      label={
                        mode === "implicit"
                          ? "SSL/TLS"
                          : mode === "startTls"
                            ? "STARTTLS"
                            : isZh
                              ? "不加密"
                              : "None"
                      }
                      accessibilityLabel={`SMTP TLS ${mode}`}
                    />
                  ))}
                </GlassPillGroup>
              ) : null}
              {smtpTrustedCert ? (
                <View
                  style={[
                    styles.riskBadge,
                    { backgroundColor: palette.warningBg },
                  ]}
                >
                  <Text
                    style={[styles.riskText, { color: palette.warning }]}
                    numberOfLines={2}
                  >
                    {isZh
                      ? `已固定信任 SMTP 证书指纹：${smtpTrustedCert.slice(0, 16)}…`
                      : `Pinned SMTP certificate: ${smtpTrustedCert.slice(0, 16)}…`}
                  </Text>
                  <Pressable onPress={() => setSmtpTrustedCert(undefined)}>
                    <Text style={{ color: palette.destructive, fontWeight: "600" }}>
                      {t("common:clear", { defaultValue: "Clear" })}
                    </Text>
                  </Pressable>
                </View>
              ) : null}

              {/* Loud warning + explicit confirmation for plaintext custom servers */}
              {usesPlaintext ? (
                <View
                  style={[
                    styles.dangerBox,
                    { backgroundColor: palette.destructiveBg },
                  ]}
                >
                  <Text
                    style={[styles.dangerTitle, { color: palette.destructive }]}
                  >
                    {isZh
                      ? "危险选项：明文传输（不加密）"
                      : "Dangerous: Unencrypted connection"}
                  </Text>
                  <Text
                    style={[styles.dangerBody, { color: palette.text }]}
                  >
                    {isZh
                      ? "密码与邮件内容将以明文在网络上传输，易被窃听或篡改。仅在完全可信的内网环境开启。"
                      : "Your password and mail will travel in plaintext and can be intercepted. Only use on a trusted private network."}
                  </Text>
                  <View style={styles.switchRow}>
                    <Text style={[styles.flex1, { color: palette.text, fontSize: 13 }]}>
                      {isZh
                        ? "我了解风险并确认此端点使用明文传输"
                        : "I understand the risk and confirm plaintext"}
                    </Text>
                    <Switch
                      value={confirmPlaintextRisk}
                      onValueChange={setConfirmPlaintextRisk}
                    />
                  </View>
                </View>
              ) : null}
            </View>
          ) : null}

          {/* Account Proxy Routing */}
          <View style={[styles.card, { backgroundColor: palette.surface }]}>
            <Text style={[styles.cardTitle, { color: palette.text }]}>
              {t("accounts:networkRouteLabel", {
                defaultValue: "Network route",
              })}
            </Text>
            <GlassPillGroup spacing={8}>
              <GlassButton
                compact
                active={routeKind === "inherit"}
                onPress={() => setRouteKind("inherit")}
                label={t("accounts:routeInherit", {
                  defaultValue: "Default",
                })}
                accessibilityLabel={t("accounts:routeInherit", {
                  defaultValue: "Default",
                })}
              />
              <GlassButton
                compact
                active={routeKind === "direct"}
                onPress={() => setRouteKind("direct")}
                label={t("settings:mobile.routeDirect", {
                  defaultValue: "Direct",
                })}
                accessibilityLabel={t("settings:mobile.routeDirect", {
                  defaultValue: "Direct",
                })}
              />
              <GlassButton
                compact
                active={routeKind === "custom"}
                onPress={() => setRouteKind("custom")}
                label={t("settings:mobile.routeCustom", {
                  defaultValue: "Custom proxy",
                })}
                accessibilityLabel={t("settings:mobile.routeCustom", {
                  defaultValue: "Custom proxy",
                })}
              />
            </GlassPillGroup>

            {routeKind === "custom" ? (
              <View style={styles.proxyFields}>
                <GlassPillGroup spacing={8}>
                  {(["socks5", "httpConnect"] as ProxyKind[]).map((kind) => (
                    <GlassButton
                      key={kind}
                      compact
                      active={proxyKind === kind}
                      onPress={() => setProxyKind(kind)}
                      label={kind === "socks5" ? "SOCKS5" : "HTTP CONNECT"}
                      accessibilityLabel={kind}
                    />
                  ))}
                </GlassPillGroup>
                <View style={styles.inlineRow}>
                  <TextInput
                    value={proxyHost}
                    onChangeText={setProxyHost}
                    placeholder="127.0.0.1"
                    autoCapitalize="none"
                    autoCorrect={false}
                    placeholderTextColor={palette.textSubtle}
                    style={[
                      styles.input,
                      styles.flex1,
                      { color: palette.text, borderColor: palette.border },
                    ]}
                  />
                  <TextInput
                    value={proxyPort}
                    onChangeText={setProxyPort}
                    placeholder="1080"
                    keyboardType="number-pad"
                    placeholderTextColor={palette.textSubtle}
                    style={[
                      styles.input,
                      styles.portInput,
                      { color: palette.text, borderColor: palette.border },
                    ]}
                  />
                </View>
                <View style={styles.inlineRow}>
                  <TextInput
                    value={proxyUser}
                    onChangeText={setProxyUser}
                    placeholder={isZh ? "代理用户名（可选）" : "Proxy user (optional)"}
                    autoCapitalize="none"
                    autoCorrect={false}
                    placeholderTextColor={palette.textSubtle}
                    style={[
                      styles.input,
                      styles.flex1,
                      { color: palette.text, borderColor: palette.border },
                    ]}
                  />
                  <TextInput
                    value={proxyPass}
                    onChangeText={setProxyPass}
                    placeholder={isZh ? "代理密码" : "Proxy pass"}
                    secureTextEntry
                    autoCapitalize="none"
                    autoCorrect={false}
                    placeholderTextColor={palette.textSubtle}
                    style={[
                      styles.input,
                      styles.flex1,
                      { color: palette.text, borderColor: palette.border },
                    ]}
                  />
                </View>
              </View>
            ) : null}
          </View>

          {/* Live verification diagnostic output */}
          {verificationReport ? (
            <View style={[styles.card, { backgroundColor: palette.surface }]}>
              <Text style={[styles.cardTitle, { color: palette.text }]}>
                {isZh ? "连接验证结果" : "Verification result"}
              </Text>
              {(["imap", "smtp"] as const).map((proto) => {
                const entry = verificationReport[proto];
                const ok = entry.status === "verified";
                return (
                  <View key={proto} style={styles.verifyRow}>
                    <Ionicons
                      name={ok ? "checkmark-circle" : "alert-circle"}
                      size={18}
                      color={ok ? palette.offlineGreen : palette.destructive}
                    />
                    <View style={styles.flex1}>
                      <Text style={{ color: palette.text, fontWeight: "600" }}>
                        {proto.toUpperCase()}:{" "}
                        {ok
                          ? isZh
                            ? "验证通过"
                            : "Verified"
                          : isZh
                            ? "验证失败"
                            : "Failed"}
                        {entry.code ? ` (${entry.code})` : ""}
                      </Text>
                      {isCustomServer && entry.certificate ? (
                        <Pressable
                          onPress={() =>
                            confirmTrustCert(proto, entry.certificate!)
                          }
                          style={{ marginTop: 6 }}
                        >
                          <Text
                            style={{
                              color: palette.warning,
                              fontWeight: "600",
                              fontSize: 13,
                            }}
                          >
                            {isZh
                              ? "查看并选择是否信任此自签/拒绝证书 →"
                              : "Inspect refused certificate & trust pin →"}
                          </Text>
                        </Pressable>
                      ) : null}
                    </View>
                  </View>
                );
              })}
            </View>
          ) : null}

          {formError ? (
            <Text style={[styles.errorBanner, { color: palette.destructive }]}>
              {formError}
            </Text>
          ) : null}

          {/* Action buttons */}
          <View style={styles.submitRow}>
            <GlassPillGroup spacing={10}>
              {verifying ? (
                <GlassButton
                  onPress={handleCancelVerification}
                  label={t("common:cancel", { defaultValue: "Cancel" })}
                  accessibilityLabel="Cancel verification"
                  icon={
                    <ActivityIndicator size="small" color={palette.primary} />
                  }
                />
              ) : (
                <GlassButton
                  disabled={saving}
                  onPress={() => void handleTestConnection()}
                  label={t("accounts:testConnection", {
                    defaultValue: "Test connection",
                  })}
                  accessibilityLabel="Test connection"
                />
              )}

              <GlassButton
                variant="primary"
                disabled={saving || verifying}
                onPress={() => void handleSave()}
                label={
                  saving
                    ? t("common:saving", { defaultValue: "Saving…" })
                    : t("common:save", { defaultValue: "Save" })
                }
                accessibilityLabel="Save account"
                icon={
                  saving ? (
                    <ActivityIndicator
                      size="small"
                      color={palette.primaryText}
                    />
                  ) : undefined
                }
              />
            </GlassPillGroup>
          </View>
        </ScrollView>
      )}
    </KeyboardAvoidingView>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  pickerContent: {
    padding: 16,
    gap: 10,
    paddingBottom: 40,
  },
  sectionHint: {
    fontSize: 13,
    fontWeight: "600",
    marginBottom: 4,
    paddingHorizontal: 4,
  },
  providerRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingHorizontal: 14,
    paddingVertical: 14,
    borderRadius: 16,
  },
  providerLogo: {
    width: 28,
    height: 28,
  },
  launcherLogo: {
    borderRadius: 6,
  },
  genericIcon: {
    width: 28,
    height: 28,
    borderRadius: 8,
    alignItems: "center",
    justifyContent: "center",
  },
  providerInfo: {
    flex: 1,
  },
  providerName: {
    fontSize: 15,
    fontWeight: "600",
  },
  providerDomain: {
    fontSize: 12,
  },
  formContent: {
    padding: 16,
    gap: 14,
    paddingBottom: 48,
  },
  helpBox: {
    padding: 14,
    borderRadius: 14,
  },
  helpText: {
    fontSize: 13,
    lineHeight: 19,
  },
  card: {
    padding: 16,
    borderRadius: 18,
    gap: 10,
  },
  cardTitle: {
    fontSize: 15,
    fontWeight: "700",
  },
  fieldLabel: {
    fontSize: 12,
    fontWeight: "600",
    marginTop: 2,
  },
  input: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 12,
    paddingHorizontal: 12,
    paddingVertical: 10,
    fontSize: 15,
  },
  passwordRow: {
    flexDirection: "row",
    alignItems: "center",
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 12,
    paddingLeft: 12,
    paddingRight: 10,
  },
  passwordInput: {
    flex: 1,
    paddingVertical: 10,
    fontSize: 15,
  },
  advancedToggle: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 16,
    paddingVertical: 14,
    borderRadius: 16,
  },
  inlineRow: {
    flexDirection: "row",
    gap: 8,
  },
  portInput: {
    width: 84,
  },
  flex1: {
    flex: 1,
  },
  colorRow: {
    flexDirection: "row",
    gap: 10,
    paddingVertical: 4,
  },
  colorSwatch: {
    width: 26,
    height: 26,
    borderRadius: 13,
  },
  proxyFields: {
    gap: 10,
    marginTop: 6,
  },
  riskBadge: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
    padding: 10,
    borderRadius: 10,
  },
  riskText: {
    flex: 1,
    fontSize: 12,
    fontWeight: "600",
  },
  dangerBox: {
    padding: 12,
    borderRadius: 12,
    gap: 8,
    marginTop: 6,
  },
  dangerTitle: {
    fontSize: 13,
    fontWeight: "700",
  },
  dangerBody: {
    fontSize: 12,
    lineHeight: 17,
  },
  switchRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  verifyRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 10,
  },
  errorBanner: {
    fontSize: 13,
    fontWeight: "600",
    paddingHorizontal: 4,
  },
  submitRow: {
    alignItems: "center",
    marginTop: 4,
  },
});
