import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Keyboard,
  KeyboardAvoidingView,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { Stack, useFocusEffect, useLocalSearchParams, useRouter } from "expo-router";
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
  AnimatedChevron,
  AnimatedCollapsible,
} from "@/components/AnimatedCollapsible";
import { GlassButton } from "@/components/glass/GlassPrimitives";
import {
  FormTextFieldRow,
  ProviderLogoBadge,
  SettingsGroup,
  SettingsSegmentedRow,
  SettingsSwitchRow,
} from "@/components/settings/SettingsPrimitives";
import {
  findMobileProvider,
  groupMobileProviders,
  resolveEditAccountId,
  type MobileMailProvider,
} from "@/features/accounts/providers";
import { MobileOAuthSignInCard } from "@/features/accounts/MobileOAuthSignInCard";
import { isMobileOAuthProviderId } from "@/features/accounts/oauth-helpers";
import { confirmAccountDestroy } from "@/lib/confirm-account-destroy";
import { formatMobileError } from "@/lib/errors";
import {
  generateUuidV4,
  MailxApiError,
  mobileClient,
} from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";
import {
  ACCOUNT_COLOR_PRESETS,
  DEFAULT_ACCOUNT_COLOR,
} from "@/theme/tokens";

const ACCOUNT_COLORS = ACCOUNT_COLOR_PRESETS;

interface AccountFormValues {
  selectedProvider: MobileMailProvider;
  displayName: string;
  senderName: string;
  emailAddress: string;
  color: string | null;
  imapHost: string;
  imapPort: string;
  imapTls: TlsMode;
  imapUser: string;
  imapTrustedCert: string | undefined;
  smtpHost: string;
  smtpPort: string;
  smtpTls: TlsMode;
  smtpUser: string;
  smtpTrustedCert: string | undefined;
  confirmPlaintextRisk: boolean;
  showAdvanced: boolean;
  routeKind: "inherit" | "direct" | "custom";
  proxyKind: ProxyKind;
  proxyHost: string;
  proxyPort: string;
  proxyUser: string;
}

function deriveAccountFormValues(acc: Account): AccountFormValues {
  let imapHost = "";
  let imapPort = "993";
  let imapTls: TlsMode = "implicit";
  let imapUser = "";
  let imapTrustedCert: string | undefined = undefined;
  let smtpHost = "";
  let smtpPort = "465";
  let smtpTls: TlsMode = "implicit";
  let smtpUser = "";
  let smtpTrustedCert: string | undefined = undefined;
  let confirmPlaintextRisk = false;
  let showAdvanced = false;

  if ("imap" in acc && "smtp" in acc) {
    imapHost = acc.imap.host;
    imapPort = String(acc.imap.port);
    imapTls = acc.imap.tls;
    imapUser = acc.imap.username;
    imapTrustedCert = acc.imap.trustedCertificate;
    smtpHost = acc.smtp.host;
    smtpPort = String(acc.smtp.port);
    smtpTls = acc.smtp.tls;
    smtpUser = acc.smtp.username;
    smtpTrustedCert = acc.smtp.trustedCertificate;
    const trustConfirmed =
      acc.authentication.kind === "password" &&
      acc.authentication.imap.trust === "trusted" &&
      acc.authentication.smtp.trust === "trusted";
    if (acc.imap.tls === "none" || acc.smtp.tls === "none") {
      confirmPlaintextRisk = trustConfirmed;
      if (!trustConfirmed) {
        showAdvanced = true;
      }
    }
  }

  let routeKind: "inherit" | "direct" | "custom" = "inherit";
  let proxyKind: ProxyKind = "socks5";
  let proxyHost = "";
  let proxyPort = "1080";
  let proxyUser = "";
  if (acc.route.kind === "custom") {
    routeKind = "custom";
    proxyKind = acc.route.proxyKind;
    proxyHost = acc.route.host;
    proxyPort = String(acc.route.port);
    proxyUser = acc.route.authentication?.username ?? "";
  } else if (acc.route.kind === "direct") {
    routeKind = "direct";
  }

  return {
    selectedProvider: findMobileProvider(acc.providerId),
    displayName: acc.displayName,
    senderName: acc.senderName ?? "",
    emailAddress: acc.emailAddress,
    color: acc.color ?? null,
    imapHost,
    imapPort,
    imapTls,
    imapUser,
    imapTrustedCert,
    smtpHost,
    smtpPort,
    smtpTls,
    smtpUser,
    smtpTrustedCert,
    confirmPlaintextRisk,
    showAdvanced,
    routeKind,
    proxyKind,
    proxyHost,
    proxyPort,
    proxyUser,
  };
}

export default function AddEditAccountScreen() {
  const { editId } = useLocalSearchParams<{ editId?: string | string[] }>();
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t, i18n } = useTranslation();
  const { palette } = useMailxTheme();
  const { accounts, showToast } = useMailxApp();
  const queryClient = useQueryClient();
  const isZh = i18n.language.startsWith("zh");

  const resolvedEditId = useMemo(() => resolveEditAccountId(editId), [editId]);
  const isEditingAccount = resolvedEditId !== null;
  const e2eeStatusQuery = useQuery({
    queryKey: ["e2ee-sync-status"],
    queryFn: () => mobileClient.e2eeSyncStatus(),
    enabled: isEditingAccount,
    staleTime: 30_000,
  });
  const accountSyncActive = Boolean(
    e2eeStatusQuery.data?.backend !== null &&
      e2eeStatusQuery.data?.categories.accounts,
  );
  const cachedAccount = useMemo(
    () =>
      resolvedEditId
        ? (accounts.find((item) => item.id === resolvedEditId) ?? null)
        : null,
    [accounts, resolvedEditId],
  );
  const initialFormRef = useRef<AccountFormValues | null | undefined>(undefined);
  if (initialFormRef.current === undefined) {
    initialFormRef.current = cachedAccount
      ? deriveAccountFormValues(cachedAccount)
      : null;
  }
  const initialForm = initialFormRef.current;

  const [existing, setExisting] = useState<Account | null>(cachedAccount);
  const [selectedProvider, setSelectedProvider] =
    useState<MobileMailProvider | null>(initialForm?.selectedProvider ?? null);
  const seededAccountIdRef = useRef<string | null>(cachedAccount?.id ?? null);
  const activeEditIdRef = useRef<string | null>(resolvedEditId);
  const submittingRef = useRef(false);
  const oauthCreateRequestIdRef = useRef<{
    sessionId: string;
    requestId: string;
  } | null>(null);
  const [oauthCardResetKey, setOauthCardResetKey] = useState(0);
  const [reloadNonce, setReloadNonce] = useState(0);

  // Common form fields
  const [displayName, setDisplayName] = useState(
    initialForm?.displayName ?? "",
  );
  const [senderName, setSenderName] = useState(initialForm?.senderName ?? "");
  const [emailAddress, setEmailAddress] = useState(
    initialForm?.emailAddress ?? "",
  );
  const [password, setPassword] = useState("");
  const [smtpPassword, setSmtpPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [showAdvanced, setShowAdvanced] = useState(
    initialForm?.showAdvanced ?? false,
  );
  const [color, setColor] = useState<string | null>(
    initialForm ? initialForm.color : DEFAULT_ACCOUNT_COLOR,
  );

  // Generic IMAP/SMTP server fields
  const [imapHost, setImapHost] = useState(initialForm?.imapHost ?? "");
  const [imapPort, setImapPort] = useState(initialForm?.imapPort ?? "993");
  const [imapTls, setImapTls] = useState<TlsMode>(
    initialForm?.imapTls ?? "implicit",
  );
  const [imapUser, setImapUser] = useState(initialForm?.imapUser ?? "");
  const [imapTrustedCert, setImapTrustedCert] = useState<string | undefined>(
    initialForm?.imapTrustedCert,
  );

  const [smtpHost, setSmtpHost] = useState(initialForm?.smtpHost ?? "");
  const [smtpPort, setSmtpPort] = useState(initialForm?.smtpPort ?? "465");
  const [smtpTls, setSmtpTls] = useState<TlsMode>(
    initialForm?.smtpTls ?? "implicit",
  );
  const [smtpUser, setSmtpUser] = useState(initialForm?.smtpUser ?? "");
  const [smtpTrustedCert, setSmtpTrustedCert] = useState<string | undefined>(
    initialForm?.smtpTrustedCert,
  );

  // Dangerous plaintext confirmation (custom servers only)
  const [confirmPlaintextRisk, setConfirmPlaintextRisk] = useState(
    initialForm?.confirmPlaintextRisk ?? false,
  );

  // Route / Proxy fields
  const [routeKind, setRouteKind] = useState<"inherit" | "direct" | "custom">(
    initialForm?.routeKind ?? "inherit",
  );
  const [proxyKind, setProxyKind] = useState<ProxyKind>(
    initialForm?.proxyKind ?? "socks5",
  );
  const [proxyHost, setProxyHost] = useState(initialForm?.proxyHost ?? "");
  const [proxyPort, setProxyPort] = useState(initialForm?.proxyPort ?? "1080");
  const [proxyUser, setProxyUser] = useState(initialForm?.proxyUser ?? "");
  const [proxyPass, setProxyPass] = useState("");

  // Verification & submit state
  const [verifying, setVerifying] = useState(false);
  const [verificationReport, setVerificationReport] =
    useState<DraftConnectionVerification | null>(null);
  const verificationAbortRef = useRef<AbortController | null>(null);
  const [saving, setSaving] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  // Mobile OAuth creation state
  const [oauthVerified, setOauthVerified] = useState<{
    sessionId: string;
    emailAddress: string;
  } | null>(null);
  const [oauthSessionActive, setOauthSessionActive] = useState(false);
  const [consumedOAuthSessionId, setConsumedOAuthSessionId] = useState<
    string | null
  >(null);

  const groupedProviders = useMemo(() => groupMobileProviders(), []);

  const clearTransientFormState = useCallback(() => {
    verificationAbortRef.current?.abort();
    verificationAbortRef.current = null;
    setVerifying(false);
    setVerificationReport(null);
    setFormError(null);
    setPassword("");
    setSmtpPassword("");
    setProxyPass("");
    setShowPassword(false);
    setOauthVerified(null);
    setOauthSessionActive(false);
    setConsumedOAuthSessionId(null);
    oauthCreateRequestIdRef.current = null;
  }, []);

  const applyAccountFormValues = useCallback(
    (acc: Account) => {
      const values = deriveAccountFormValues(acc);
      clearTransientFormState();
      seededAccountIdRef.current = acc.id;
      setExisting(acc);
      setSelectedProvider(values.selectedProvider);
      setDisplayName(values.displayName);
      setSenderName(values.senderName);
      setEmailAddress(values.emailAddress);
      setColor(values.color);
      setImapHost(values.imapHost);
      setImapPort(values.imapPort);
      setImapTls(values.imapTls);
      setImapUser(values.imapUser);
      setImapTrustedCert(values.imapTrustedCert);
      setSmtpHost(values.smtpHost);
      setSmtpPort(values.smtpPort);
      setSmtpTls(values.smtpTls);
      setSmtpUser(values.smtpUser);
      setSmtpTrustedCert(values.smtpTrustedCert);
      setConfirmPlaintextRisk(values.confirmPlaintextRisk);
      setShowAdvanced(values.showAdvanced);
      setRouteKind(values.routeKind);
      setProxyKind(values.proxyKind);
      setProxyHost(values.proxyHost);
      setProxyPort(values.proxyPort);
      setProxyUser(values.proxyUser);
    },
    [clearTransientFormState],
  );

  // Abort any in-flight verification on unmount
  useEffect(() => {
    return () => {
      verificationAbortRef.current?.abort();
    };
  }, []);

  // Dismiss keyboard if an OAuth session locks route inputs while a proxy field has focus
  useEffect(() => {
    if (oauthSessionActive) {
      Keyboard.dismiss();
    }
  }, [oauthSessionActive]);

  // Reset cleanly whenever resolvedEditId switches (Account A -> Account B or Edit -> Add)
  useEffect(() => {
    if (activeEditIdRef.current === resolvedEditId) return;
    activeEditIdRef.current = resolvedEditId;
    clearTransientFormState();
    if (!resolvedEditId) {
      seededAccountIdRef.current = null;
      setExisting(null);
      setSelectedProvider(null);
      setDisplayName("");
      setSenderName("");
      setEmailAddress("");
      setColor(DEFAULT_ACCOUNT_COLOR);
      setImapHost("");
      setImapPort("993");
      setImapTls("implicit");
      setImapUser("");
      setImapTrustedCert(undefined);
      setSmtpHost("");
      setSmtpPort("465");
      setSmtpTls("implicit");
      setSmtpUser("");
      setSmtpTrustedCert(undefined);
      setConfirmPlaintextRisk(false);
      setShowAdvanced(false);
      setRouteKind("inherit");
      setProxyKind("socks5");
      setProxyHost("");
      setProxyPort("1080");
      setProxyUser("");
      return;
    }
    if (cachedAccount && cachedAccount.id === resolvedEditId) {
      applyAccountFormValues(cachedAccount);
    } else {
      seededAccountIdRef.current = null;
      setExisting(null);
      setSelectedProvider(null);
    }
  }, [applyAccountFormValues, cachedAccount, clearTransientFormState, resolvedEditId]);

  // Seed immediately if cached accounts become available after mount
  useEffect(() => {
    if (!cachedAccount || cachedAccount.id !== resolvedEditId) return;
    if (seededAccountIdRef.current === cachedAccount.id) return;
    applyAccountFormValues(cachedAccount);
  }, [applyAccountFormValues, cachedAccount, resolvedEditId]);

  // Refresh authoritative account snapshot from core when editing
  useEffect(() => {
    if (!resolvedEditId) return;
    let cancelled = false;
    // Account changes and explicit retries clear their own errors. A refresh
    // after saving the profile must retain any connection/revision error.
    void mobileClient
      .accountsGet(resolvedEditId)
      .then((acc) => {
        if (cancelled) return;
        setExisting(acc);
        setSelectedProvider(findMobileProvider(acc.providerId));
        if (seededAccountIdRef.current !== acc.id) {
          applyAccountFormValues(acc);
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) setFormError((current) => current ?? formatMobileError(err, t));
      });
    return () => {
      cancelled = true;
    };
  }, [applyAccountFormValues, reloadNonce, resolvedEditId, t]);

  const chooseProvider = (provider: MobileMailProvider) => {
    if (isEditingAccount) return;
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    clearTransientFormState();
    setSelectedProvider(provider);
    setDisplayName("");
    setEmailAddress("");
    setImapTrustedCert(undefined);
    setSmtpTrustedCert(undefined);
    setConfirmPlaintextRisk(false);
    setShowAdvanced(provider.id === null);
    setSenderName("");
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

  const isProtectedProtocolAccount = Boolean(
    existing &&
      ("backend" in existing || existing.authentication.kind === "oauth2"),
  );
  const isOAuthCreateFlow = Boolean(
    !existing &&
      selectedProvider?.authMode === "oauth" &&
      isMobileOAuthProviderId(selectedProvider.id),
  );
  const canReauthorizeMobileOAuth = Boolean(
    existing &&
      existing.authentication.kind === "oauth2" &&
      isMobileOAuthProviderId(existing.providerId),
  );
  const oauthNeedsReauth = Boolean(
    existing &&
      existing.authentication.kind === "oauth2" &&
      existing.authentication.state === "needsReauthorization",
  );
  const existingSeparateAuth =
    existing?.authentication.kind === "password" &&
    existing.authentication.mode === "separate";
  const existingImapNeedsPassword =
    existing?.authentication.kind === "password" &&
    (!existing.authentication.imap.passwordConfigured ||
      existing.authentication.imap.trust === "needsConfirmation");
  const existingSmtpNeedsPassword =
    existing?.authentication.kind === "password" &&
    (!existing.authentication.smtp.passwordConfigured ||
      existing.authentication.smtp.trust === "needsConfirmation");
  const existingProxyNeedsPassword =
    existing?.route.kind === "custom" &&
    Boolean(
      existing.route.authentication &&
        (!existing.route.authentication.passwordConfigured ||
          existing.route.authentication.trust === "needsConfirmation"),
    );
  const existingMissingPassword =
    existing?.authentication.kind === "password" &&
    (!existing.authentication.imap.passwordConfigured ||
      !existing.authentication.smtp.passwordConfigured ||
      (existing.route.kind === "custom" &&
        Boolean(
          existing.route.authentication &&
            !existing.route.authentication.passwordConfigured,
        )));
  const existingNeedsSecurityConfirm =
    existing?.authentication.kind === "password" &&
    (existing.authentication.imap.trust === "needsConfirmation" ||
      existing.authentication.smtp.trust === "needsConfirmation" ||
      (existing.route.kind === "custom" &&
        existing.route.authentication?.trust === "needsConfirmation"));
  const effectiveProviderId = existing
    ? existing.providerId
    : (selectedProvider?.id ?? null);
  const isCustomServer = effectiveProviderId === null;
  const usesPlaintext =
    isCustomServer && (imapTls === "none" || smtpTls === "none");
  const showHeroWarning = Boolean(
    (oauthNeedsReauth && canReauthorizeMobileOAuth) ||
      (existing && "backend" in existing && !canReauthorizeMobileOAuth) ||
      existingMissingPassword ||
      existingNeedsSecurityConfirm,
  );
  const heroProtocolSubtitle = (() => {
    if (existing && "backend" in existing) {
      switch (existing.backend) {
        case "ews":
          return "Exchange (EWS)";
        case "pop3":
          return "POP3 · SMTP";
        case "graph":
          return "Microsoft Graph";
        case "local":
          return "Local";
      }
    }
    if (existing?.authentication.kind === "oauth2") {
      return "OAuth · IMAP · SMTP";
    }
    if (isOAuthCreateFlow) {
      return "OAuth 2.0 · Microsoft Graph";
    }
    return "IMAP · SMTP";
  })();

  const credentialLabel = (() => {
    if (!selectedProvider) {
      return t("accounts:credPassword", { defaultValue: "Password" });
    }
    switch (selectedProvider.credentialKind) {
      case "authorizationCode":
        return t("accounts:credAuthCode", { defaultValue: "Auth code" });
      case "appPassword":
        return t("accounts:credAppPassword", { defaultValue: "App password" });
      case "clientPassword":
        return t("accounts:credClientPassword", {
          defaultValue: "Client pass",
        });
      default:
        return t("accounts:credPassword", { defaultValue: "Password" });
    }
  })();

  const tlsOptions = useMemo(
    () =>
      [
        { value: "implicit" as TlsMode, label: "SSL/TLS" },
        { value: "startTls" as TlsMode, label: "STARTTLS" },
        {
          value: "none" as TlsMode,
          label: t("accounts:tlsNone", { defaultValue: "None" }),
          destructive: true,
        },
      ] as const,
    [t],
  );

  // Provider presets only expose encrypted transport modes (plaintext is custom-server only).
  const presetTlsOptions = useMemo(
    () =>
      [
        { value: "implicit" as TlsMode, label: "SSL/TLS" },
        { value: "startTls" as TlsMode, label: "STARTTLS" },
      ] as const,
    [],
  );

  const formatTlsLabel = (mode: TlsMode) =>
    mode === "implicit"
      ? "SSL/TLS"
      : mode === "startTls"
        ? "STARTTLS"
        : t("accounts:tlsNone", { defaultValue: "None" });

  const buildRouteInput = (): RouteInput | null => {
    if (routeKind === "inherit") return { kind: "inherit" };
    if (routeKind === "direct") return { kind: "direct" };
    const pPort = Number.parseInt(proxyPort, 10);
    if (!proxyHost.trim() || !Number.isFinite(pPort)) {
      setFormError(
        t("accounts:proxyRequired", {
          defaultValue: "Please fill in valid proxy host and port.",
        }),
      );
      return null;
    }
    if (proxyUser.trim() && existingProxyNeedsPassword && !proxyPass) {
      setFormError(
        t("accounts:proxyPasswordRequired", {
          defaultValue:
            "Please re-enter the proxy password to confirm it on this device.",
        }),
      );
      return null;
    }
    const preserveImageProxyDns =
      existing?.route.kind === "custom" ? existing.route.imageProxyDns : false;
    return {
      kind: "custom",
      proxyKind,
      host: proxyHost.trim(),
      port: pPort,
      dns: "proxy",
      imageProxyDns: preserveImageProxyDns,
      // Core preserves imageProxyDns automatically when the proxy endpoint is unchanged,
      // and requires explicit user re-confirmation if the proxy endpoint changes.
      confirmImageProxyDns: false,
      authentication: proxyUser.trim()
        ? {
            username: proxyUser.trim(),
            password: proxyPass
              ? { action: "replace", value: proxyPass }
              : { action: "keep" },
          }
        : null,
    };
  };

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
    const needPrimaryPassword = existingSeparateAuth
      ? existingImapNeedsPassword
      : !existing || existingImapNeedsPassword || existingSmtpNeedsPassword;
    if (needPrimaryPassword && !password.trim()) {
      setFormError(
        t("accounts:passwordRequired", {
          defaultValue: "Please enter your password or authorization code.",
        }),
      );
      return null;
    }
    if (existingSeparateAuth && existingSmtpNeedsPassword && !smtpPassword.trim()) {
      setFormError(
        t("accounts:smtpPasswordRequired", {
          defaultValue: "Please enter the separate SMTP password.",
        }),
      );
      return null;
    }
    if (usesPlaintext && !confirmPlaintextRisk) {
      setFormError(
        t("accounts:plaintextRequiredError", {
          defaultValue:
            "Plaintext selected. Review the warning and enable the risk confirmation toggle first.",
        }),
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

    const route = buildRouteInput();
    if (!route) return null;

    const secretUpdate = password.trim()
      ? ({ action: "replace", value: password } as const)
      : ({ action: "keep" } as const);
    const smtpSecretUpdate = smtpPassword.trim()
      ? ({ action: "replace", value: smtpPassword } as const)
      : ({ action: "keep" } as const);

    return {
      emailAddress: trimmedEmail,
      providerId: effectiveProviderId,
      imap: {
        host: imapHost.trim(),
        port: parsedImapPort,
        tls: isCustomServer
          ? imapTls
          : imapTls === "none"
            ? "implicit"
            : imapTls,
        username: imapUser.trim() || trimmedEmail,
        ...(isCustomServer && imapTrustedCert
          ? { trustedCertificate: imapTrustedCert }
          : {}),
      },
      smtp: {
        host: smtpHost.trim(),
        port: parsedSmtpPort,
        tls: isCustomServer
          ? smtpTls
          : smtpTls === "none"
            ? "implicit"
            : smtpTls,
        username: smtpUser.trim() || trimmedEmail,
        ...(isCustomServer && smtpTrustedCert
          ? { trustedCertificate: smtpTrustedCert }
          : {}),
      },
      authentication: existingSeparateAuth
        ? {
            kind: "password",
            mode: "separate",
            imapPassword: secretUpdate,
            smtpPassword: smtpSecretUpdate,
          }
        : {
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
    const proto = protocol.toUpperCase();
    Alert.alert(
      t("accounts:trustCertTitle", {
        proto,
        defaultValue: `Trust this ${proto} certificate? (High risk)`,
      }),
      `${t("accounts:trustCertBody", {
        defaultValue:
          "Applies only to this endpoint of this account. Verify certificate details:",
      })}\n\nSubject: ${cert.subject}\nIssuer: ${cert.issuer}\nSHA-256: ${cert.sha256}`,
      [
        {
          text: t("common:cancel", { defaultValue: "Cancel" }),
          style: "cancel",
        },
        {
          text: t("accounts:trustCertConfirm", {
            defaultValue: "Trust exact fingerprint",
          }),
          style: "destructive",
          onPress: () => {
            if (protocol === "imap") setImapTrustedCert(cert.sha256);
            else setSmtpTrustedCert(cert.sha256);
          },
        },
      ],
    );
  };

  const handleCreateOAuthAccount = async () => {
    if (!oauthVerified || saving || submittingRef.current) return;
    submittingRef.current = true;
    setFormError(null);
    const name =
      displayName.trim() || oauthVerified.emailAddress.split("@")[0] || "Mail";
    const trimmedSenderName = senderName.trim() || null;

    if (
      !oauthCreateRequestIdRef.current ||
      oauthCreateRequestIdRef.current.sessionId !== oauthVerified.sessionId
    ) {
      oauthCreateRequestIdRef.current = {
        sessionId: oauthVerified.sessionId,
        requestId: generateUuidV4(),
      };
    }
    const requestId = oauthCreateRequestIdRef.current.requestId;

    setSaving(true);
    try {
      await mobileClient.oauthCreate({
        sessionId: oauthVerified.sessionId,
        requestId,
        profile: {
          displayName: name,
          color,
          senderName: trimmedSenderName,
          useProviderIcon: true,
          syncWindow: null,
          syncInterval: null,
          offlineWindow: null,
        },
      });
      setConsumedOAuthSessionId(oauthVerified.sessionId);
      oauthCreateRequestIdRef.current = null;
      showToast(t("accounts:added", { defaultValue: "Account added" }));
      await queryClient.invalidateQueries({ queryKey: ["accounts"] });
      await queryClient.invalidateQueries({ queryKey: ["identities"] });
      await queryClient.invalidateQueries({ queryKey: ["folders"] });
      await queryClient.invalidateQueries({ queryKey: ["emails"] });
      router.back();
    } catch (error: unknown) {
      if (
        error instanceof MailxApiError &&
        error.code === "oauthSessionExpired"
      ) {
        setOauthVerified(null);
        setOauthSessionActive(false);
        oauthCreateRequestIdRef.current = null;
        setOauthCardResetKey((n) => n + 1);
      }
      setFormError(formatMobileError(error, t));
    } finally {
      submittingRef.current = false;
      setSaving(false);
    }
  };

  // A native alert may outlive its screen or the form it was opened for.
  const edit = useRef<AbortController | null>(null);
  useFocusEffect(useCallback(() => {
    const controller = new AbortController();
    edit.current = controller;
    return () => controller.abort();
  }, [
    resolvedEditId, existing?.id, existing?.revision, existing?.mailboxSourceId,
    displayName, senderName, color, emailAddress, effectiveProviderId,
    imapHost, imapPort, imapTls, imapUser, imapTrustedCert, password,
    smtpHost, smtpPort, smtpTls, smtpUser, smtpTrustedCert, smtpPassword,
    confirmPlaintextRisk, routeKind, proxyKind, proxyHost, proxyPort, proxyUser, proxyPass,
  ]));

  const askDestroy = (operation: "remove" | "switch", affected: number) =>
    new Promise<boolean>((resolve) => {
      Alert.alert(
        t(operation === "remove" ? "accounts:destroyRemoveTitle" : "accounts:destroySwitchTitle"),
        t("accounts:destroyWarning", { account: existing?.emailAddress, affected }),
        [
          { text: t("common:cancel"), style: "cancel", isPreferred: true, onPress: () => resolve(false) },
          { text: t("accounts:destroyContinue"), style: "destructive", onPress: () => resolve(true) },
        ],
        { cancelable: true, onDismiss: () => resolve(false) },
      );
    });

  const handleSave = async () => {
    if (saving || submittingRef.current) return;
    setFormError(null);
    const name =
      displayName.trim() || emailAddress.trim().split("@")[0] || "Mail";
    const trimmedSenderName = senderName.trim() || null;

    if (existing && isProtectedProtocolAccount) {
      submittingRef.current = true;
      setSaving(true);
      try {
        await mobileClient.accountsUpdateProfile({
          accountId: existing.id,
          profile: {
            displayName: name,
            color,
            senderName: trimmedSenderName,
            useProviderIcon: existing.useProviderIcon,
            syncWindow: existing.syncWindow ?? null,
            syncInterval: existing.syncInterval ?? null,
            offlineWindow: existing.offlineWindow ?? null,
          },
        });
        showToast(t("accounts:saved", { defaultValue: "Account updated" }));
        await queryClient.invalidateQueries({ queryKey: ["accounts"] });
        await queryClient.invalidateQueries({ queryKey: ["identities"] });
        await queryClient.invalidateQueries({ queryKey: ["folders"] });
        await queryClient.invalidateQueries({ queryKey: ["emails"] });
        router.back();
      } catch (error: unknown) {
        setFormError(formatMobileError(error, t));
      } finally {
        submittingRef.current = false;
        setSaving(false);
      }
      return;
    }

    const connection = buildConnectionInput();
    if (!connection) return;

    const signal = edit.current?.signal;
    submittingRef.current = true;
    setSaving(true);
    try {
      if (existing) {
        if (!signal || signal.aborted || existing.id !== resolvedEditId) return;
        const updatedProfile = await mobileClient.accountsUpdateProfile({
          accountId: existing.id,
          profile: {
            displayName: name,
            color,
            senderName: trimmedSenderName,
            useProviderIcon: existing.useProviderIcon,
            syncWindow: existing.syncWindow ?? null,
            syncInterval: existing.syncInterval ?? null,
            offlineWindow: existing.offlineWindow ?? null,
          },
        });
        const request = {
          accountId: existing.id,
          expectedRevision: updatedProfile.revision,
          connection,
        };
        let saved: boolean;
        try {
          saved = await confirmAccountDestroy(
            signal,
            (confirmAuthoritativeDestroy) => mobileClient.accountsUpdateConnection({
              ...request, confirmAuthoritativeDestroy,
            }),
            (affected) => askDestroy("switch", affected),
          );
        } catch (error) {
          if (!signal.aborted) {
            setFormError([t("accounts:profileSaved"), formatMobileError(error, t)].join(" "));
          }
          await queryClient.invalidateQueries({ queryKey: ["accounts"] });
          if (activeEditIdRef.current === existing.id) setReloadNonce((n) => n + 1);
          return;
        }
        if (!saved) {
          await queryClient.invalidateQueries({ queryKey: ["accounts"] });
          if (activeEditIdRef.current === existing.id) {
            setReloadNonce((n) => n + 1);
            if (!signal.aborted) showToast(t("accounts:profileOnlySaved"));
          }
          return;
        }
        if (!signal.aborted) showToast(t("accounts:saved", { defaultValue: "Account updated" }));
      } else {
        await mobileClient.accountsCreate({
          requestId: generateUuidV4(),
          config: {
            displayName: name,
            color,
            senderName: trimmedSenderName,
            useProviderIcon: true,
            syncWindow: null,
            syncInterval: null,
            offlineWindow: null,
            ...connection,
          },
        });
        showToast(t("accounts:added", { defaultValue: "Account added" }));
      }
      await queryClient.invalidateQueries({ queryKey: ["accounts"] });
      await queryClient.invalidateQueries({ queryKey: ["identities"] });
      await queryClient.invalidateQueries({ queryKey: ["folders"] });
      await queryClient.invalidateQueries({ queryKey: ["emails"] });
      if (!signal?.aborted) router.back();
    } catch (error: unknown) {
      if (!signal?.aborted) setFormError(formatMobileError(error, t));
    } finally {
      submittingRef.current = false;
      setSaving(false);
    }
  };

  const handleRemoveExisting = () => {
    const signal = edit.current?.signal;
    if (!existing || existing.id !== resolvedEditId || removing || submittingRef.current || !signal || signal.aborted) return;
    Alert.alert(
      t("accounts:removeConfirmTitle", { defaultValue: "Remove account?" }),
      accountSyncActive
        ? t("accounts:removeConfirmBodySynced", {
            account: existing.emailAddress,
            defaultValue: `Remove ${existing.emailAddress} and its local cache from this device (mail on the server is not affected)? Cross-device account sync is enabled, so this removal will also sync to your cloud configuration vault.`,
          })
        : t("accounts:removeConfirmBody", {
            account: existing.emailAddress,
            defaultValue: `Remove ${existing.emailAddress} and its local cache from this device? Mail on the server is not affected.`,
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
            if (signal.aborted || submittingRef.current) return;
            submittingRef.current = true;
            setRemoving(true);
            void confirmAccountDestroy(
              signal,
              (confirmAuthoritativeDestroy) => mobileClient.accountsRemove({
                accountId: existing.id,
                expectedRevision: existing.revision,
                confirmAuthoritativeDestroy,
              }),
              (affected) => askDestroy("remove", affected),
            )
              .then(async (removed) => {
                if (!removed) return;
                await queryClient.invalidateQueries({ queryKey: ["accounts"] });
                await queryClient.invalidateQueries({ queryKey: ["folders"] });
                await queryClient.invalidateQueries({ queryKey: ["emails"] });
                if (signal.aborted) return;
                showToast(
                  t("accounts:removed", { defaultValue: "Account removed" }),
                );
                router.back();
              })
              .catch((err: unknown) => {
                if (!signal.aborted) setFormError(formatMobileError(err, t));
              })
              .finally(() => {
                submittingRef.current = false;
                setRemoving(false);
              });
          },
        },
      ],
    );
  };

  const formatDomainBadge = (hint: string) => {
    if (hint === "custom") {
      return t("accounts:customDomainBadge", { defaultValue: "Manual" });
    }
    if (hint === "organization") {
      return t("accounts:orgDomainBadge", { defaultValue: "Custom domain" });
    }
    return hint;
  };

  const renderProviderSection = (
    title: string,
    items: readonly MobileMailProvider[],
  ) => (
    <SettingsGroup title={title}>
      {items.map((provider) => (
        <Pressable
          key={provider.id ?? "generic"}
          onPress={() => chooseProvider(provider)}
          accessibilityRole="button"
          accessibilityLabel={isZh ? provider.nameZh : provider.nameEn}
          style={({ pressed }) => [
            styles.providerRow,
            pressed ? { backgroundColor: palette.rowPressBg } : undefined,
          ]}
        >
          <ProviderLogoBadge provider={provider} size={36} />
          <Text
            style={[styles.providerName, { color: palette.text }]}
            numberOfLines={1}
          >
            {isZh ? provider.nameZh : provider.nameEn}
          </Text>
          <View style={styles.providerRight}>
            <Text
              style={[styles.providerDomain, { color: palette.textSubtle }]}
              numberOfLines={1}
            >
              {formatDomainBadge(provider.domainHint)}
            </Text>
            <Ionicons
              name="chevron-forward"
              size={16}
              color={palette.textSubtle}
            />
          </View>
        </Pressable>
      ))}
    </SettingsGroup>
  );

  const canGoBackToPicker =
    Boolean(selectedProvider) && !existing && !isEditingAccount;

  return (
    <KeyboardAvoidingView
      style={[styles.container, { backgroundColor: palette.canvas }]}
      behavior={Platform.OS === "ios" ? "padding" : undefined}
    >
      <Stack.Screen
        options={{
          title:
            existing || isEditingAccount
              ? t("accounts:editAccount", { defaultValue: "Edit account" })
              : selectedProvider
                ? isZh
                  ? selectedProvider.nameZh
                  : selectedProvider.nameEn
                : t("accounts:addAccount", { defaultValue: "Add account" }),
          headerLeft: () =>
            canGoBackToPicker ? (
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
            ) : (
              <GlassButton
                compact
                variant="nav"
                inNativeHeader
                onPress={() => router.back()}
                accessibilityLabel={t("common:close", {
                  defaultValue: "Close",
                })}
                icon={<Ionicons name="close" size={20} color={palette.text} />}
              />
            ),
        }}
      />

      {isEditingAccount && !selectedProvider ? (
        <View
          style={[
            styles.editLoadingWrap,
            { paddingBottom: Math.max(insets.bottom, 16) + 28 },
          ]}
        >
          {formError ? (
            <View style={styles.editErrorWrap}>
              <View
                style={[
                  styles.errorBox,
                  { backgroundColor: palette.destructiveBg },
                ]}
              >
                <Ionicons
                  name="alert-circle-outline"
                  size={18}
                  color={palette.destructive}
                />
                <Text style={[styles.errorText, { color: palette.destructive }]}>
                  {formError}
                </Text>
              </View>
              <GlassButton
                variant="primary"
                onPress={() => {
                  setFormError(null);
                  setReloadNonce((n) => n + 1);
                }}
                label={t("common:retry", { defaultValue: "Retry" })}
                accessibilityLabel={t("common:retry", {
                  defaultValue: "Retry",
                })}
              />
            </View>
          ) : (
            <ActivityIndicator size="small" color={palette.primary} />
          )}
        </View>
      ) : !selectedProvider ? (
        <ScrollView
          contentContainerStyle={[
            styles.scrollContent,
            { paddingBottom: Math.max(insets.bottom, 16) + 28 },
          ]}
        >
          {renderProviderSection(
            t("accounts:groupPopular", { defaultValue: "Popular Mailboxes" }),
            groupedProviders.popular,
          )}
          {renderProviderSection(
            t("accounts:groupEnterprise", {
              defaultValue: "Global & Workspace",
            }),
            groupedProviders.enterprise,
          )}
          {renderProviderSection(
            t("accounts:groupCustom", { defaultValue: "Custom Server" }),
            groupedProviders.custom,
          )}
        </ScrollView>
      ) : (
        <ScrollView
          contentContainerStyle={[
            styles.scrollContent,
            { paddingBottom: Math.max(insets.bottom, 16) + 32 },
          ]}
          keyboardShouldPersistTaps="handled"
        >
          {/* Provider Identity & Setup Guidance Card */}
          <View
            style={[styles.providerHero, { backgroundColor: palette.surface }]}
          >
            <View style={styles.providerHeroTop}>
              <ProviderLogoBadge
                provider={selectedProvider}
                accountColor={color}
                showColorDot
                size={42}
              />
              <View style={styles.flex1}>
                <Text
                  style={[styles.providerHeroTitle, { color: palette.text }]}
                  numberOfLines={1}
                >
                  {isZh ? selectedProvider.nameZh : selectedProvider.nameEn}
                </Text>
                <Text
                  style={[
                    styles.providerHeroSubtitle,
                    { color: palette.textSubtle },
                  ]}
                  numberOfLines={1}
                >
                  {heroProtocolSubtitle}
                </Text>
              </View>
            </View>
            <View
              style={[
                styles.helpCallout,
                {
                  backgroundColor: showHeroWarning
                    ? palette.destructiveBg
                    : palette.surfaceMuted,
                },
              ]}
            >
              <Ionicons
                name={
                  showHeroWarning
                    ? "warning-outline"
                    : "information-circle-outline"
                }
                size={17}
                color={showHeroWarning ? palette.warning : palette.primary}
                style={styles.helpIcon}
              />
              <Text style={[styles.helpText, { color: palette.textMuted }]}>
                {existing?.authentication.kind === "oauth2"
                  ? canReauthorizeMobileOAuth
                    ? oauthNeedsReauth
                      ? t("accounts:syncedOauthNeedsSignInHint", {
                          defaultValue:
                            "This Microsoft account needs sign-in on this device (OAuth tokens are never synced across devices). Sign in below to activate mail sync.",
                        })
                      : t("accounts:oauthConnectedMobileHint", {
                          defaultValue:
                            "Connected with Microsoft OAuth 2.0. You can sign in again below whenever you need to refresh permissions.",
                        })
                    : t("accounts:syncedCustomOauthMobileHint", {
                        defaultValue:
                          "This account uses a desktop custom OAuth client (loopback callback). Reauthorizing custom OAuth clients is not supported on mobile; you can edit its profile, remove it, or add Gmail with a 16-character App Password.",
                      })
                  : isProtectedProtocolAccount
                    ? t("accounts:syncedDesktopProtocolHint", {
                        defaultValue:
                          "This account uses a desktop-configured protocol (EWS / POP3 / Local). Protocol connection settings are preserved read-only on mobile; you can edit its profile or remove it.",
                      })
                    : existingNeedsSecurityConfirm
                      ? t("accounts:syncedPlaintextConfirmHint", {
                          defaultValue:
                            "This synced account requires security confirmation (plaintext transport or updated endpoint). Review the warning below, confirm the toggle if applicable, and re-enter the affected password(s) before saving.",
                        })
                      : existingMissingPassword
                        ? t("accounts:syncedMissingPasswordHint", {
                            defaultValue:
                              "This account was imported without its password. Enter your password or authorization code below to start syncing.",
                          })
                        : isZh
                          ? selectedProvider.helpZh
                          : selectedProvider.helpEn}
              </Text>
            </View>
          </View>

          {/* Microsoft OAuth Sign-In (New Account) or Reauthorization (Existing / Synced Account) */}
          {isOAuthCreateFlow &&
          selectedProvider &&
          isMobileOAuthProviderId(selectedProvider.id) ? (
            <MobileOAuthSignInCard
              key={`create-${selectedProvider.id}-${oauthCardResetKey}`}
              mode="create"
              providerId={selectedProvider.id}
              getRouteInput={buildRouteInput}
              consumedSessionId={consumedOAuthSessionId}
              onSessionActiveChange={setOauthSessionActive}
              onVerified={(sessionId, verifiedEmail) => {
                setOauthVerified({ sessionId, emailAddress: verifiedEmail });
                setEmailAddress(verifiedEmail);
                setDisplayName((prev) =>
                  prev.trim() ? prev : verifiedEmail.split("@")[0] || "",
                );
                setFormError(null);
              }}
              onReset={() => {
                setOauthVerified(null);
                oauthCreateRequestIdRef.current = null;
                setEmailAddress("");
                setFormError(null);
              }}
              onSwitchProvider={(targetId) => {
                chooseProvider(findMobileProvider(targetId));
              }}
            />
          ) : canReauthorizeMobileOAuth &&
            existing &&
            isMobileOAuthProviderId(existing.providerId) ? (
            <MobileOAuthSignInCard
              key={`reauth-${existing.id}`}
              mode="reauthorize"
              providerId={existing.providerId}
              account={existing}
              onReauthorized={async (updated) => {
                setExisting(updated);
                showToast(
                  t("accounts:oauthReauthSuccess", {
                    defaultValue: "Reauthorized successfully, resuming sync",
                  }),
                );
                await queryClient.invalidateQueries({ queryKey: ["accounts"] });
                await queryClient.invalidateQueries({
                  queryKey: ["identities"],
                });
                await queryClient.invalidateQueries({ queryKey: ["folders"] });
                await queryClient.invalidateQueries({ queryKey: ["emails"] });
              }}
            />
          ) : null}

          {/* Account Credentials & Accent Color */}
          {!isOAuthCreateFlow || oauthVerified ? (
          <SettingsGroup
            title={t("accounts:sectionCredentials", {
              defaultValue: "Account & Credentials",
            })}
          >
            <FormTextFieldRow
              label={t("accounts:displayName", { defaultValue: "Name" })}
              value={displayName}
              onChangeText={setDisplayName}
              placeholder={t("accounts:displayNamePlaceholder", {
                defaultValue: "e.g. Work",
              })}
              autoCapitalize="words"
            />

            <FormTextFieldRow
              label={t("accounts:senderName", { defaultValue: "Sender name" })}
              value={senderName}
              onChangeText={setSenderName}
              placeholder={t("accounts:senderNamePlaceholder", {
                defaultValue: "Name shown to recipients (optional)",
              })}
              autoCapitalize="words"
            />

            {!isProtectedProtocolAccount && !isOAuthCreateFlow ? (
              <>
                <FormTextFieldRow
                  label={t("accounts:emailAddress", { defaultValue: "Email" })}
                  value={emailAddress}
                  onChangeText={setEmailAddress}
                  placeholder={`you@${
                    selectedProvider.domainHint === "custom" ||
                    selectedProvider.domainHint === "organization"
                      ? "example.com"
                      : selectedProvider.domainHint
                  }`}
                  keyboardType="email-address"
                />

                <FormTextFieldRow
                  label={
                    existingSeparateAuth
                      ? t("accounts:imapPasswordLabel", {
                          defaultValue: "IMAP pass",
                        })
                      : credentialLabel
                  }
                  value={password}
                  onChangeText={setPassword}
                  placeholder={
                    existing &&
                    (existingSeparateAuth
                      ? !existingImapNeedsPassword
                      : !existingImapNeedsPassword && !existingSmtpNeedsPassword)
                      ? t("accounts:passwordKeepPlaceholder", {
                          defaultValue: "Leave blank to keep current",
                        })
                      : "••••••••••••"
                  }
                  secureTextEntry={!showPassword}
                  trailing={
                    <Pressable
                      onPress={() => setShowPassword((prev) => !prev)}
                      hitSlop={10}
                      accessibilityRole="button"
                      accessibilityLabel={
                        showPassword
                          ? t("accounts:hidePassword", {
                              defaultValue: "Hide password",
                            })
                          : t("accounts:showPassword", {
                              defaultValue: "Show password",
                            })
                      }
                    >
                      <Ionicons
                        name={showPassword ? "eye-off-outline" : "eye-outline"}
                        size={19}
                        color={palette.textMuted}
                      />
                    </Pressable>
                  }
                />

                {existingSeparateAuth ? (
                  <FormTextFieldRow
                    label={t("accounts:smtpPasswordLabel", {
                      defaultValue: "SMTP pass",
                    })}
                    value={smtpPassword}
                    onChangeText={setSmtpPassword}
                    placeholder={
                      existing && !existingSmtpNeedsPassword
                        ? t("accounts:passwordKeepPlaceholder", {
                            defaultValue: "Leave blank to keep current",
                          })
                        : "••••••••••••"
                    }
                    secureTextEntry={!showPassword}
                  />
                ) : null}
              </>
            ) : null}

            <View style={styles.colorFieldRow}>
              <Text
                style={[styles.colorFieldLabel, { color: palette.textMuted }]}
              >
                {t("accounts:accountColor", { defaultValue: "Accent color" })}
              </Text>
              <View style={styles.colorSwatches}>
                {ACCOUNT_COLORS.map((hex) => {
                  const active = color === hex;
                  return (
                    <Pressable
                      key={hex ?? "none"}
                      onPress={() => {
                        if (Platform.OS === "ios") {
                          void Haptics.selectionAsync();
                        }
                        setColor(hex);
                      }}
                      hitSlop={4}
                      accessibilityRole="radio"
                      accessibilityState={{ checked: active }}
                      style={[
                        styles.colorSwatch,
                        {
                          backgroundColor: hex ?? palette.surfaceMuted,
                          borderColor:
                            hex === null
                              ? active
                                ? palette.primary
                                : palette.border
                              : "transparent",
                          borderWidth: hex === null ? 1.5 : 0,
                        },
                      ]}
                    >
                      {active ? (
                        <Ionicons
                          name="checkmark"
                          size={15}
                          color={hex ? palette.onBrand : palette.text}
                        />
                      ) : null}
                    </Pressable>
                  );
                })}
              </View>
            </View>
          </SettingsGroup>
          ) : null}

          {/* Server Settings: Collapsible for presets, Always Expanded for Custom Server */}
          {!isProtectedProtocolAccount ? (
            <>
              {!isOAuthCreateFlow ? (
                !isCustomServer ? (
            <SettingsGroup>
              <Pressable
                onPress={() => {
                  if (Platform.OS === "ios") {
                    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                  }
                  setShowAdvanced((prev) => !prev);
                }}
                accessibilityRole="button"
                accessibilityState={{ expanded: showAdvanced }}
                style={({ pressed }) => [
                  styles.expandRow,
                  pressed ? { backgroundColor: palette.rowPressBg } : undefined,
                ]}
              >
                <View style={styles.flex1}>
                  <Text style={[styles.expandTitle, { color: palette.text }]}>
                    {t("accounts:advancedServersTitle", {
                      defaultValue: "Advanced server settings",
                    })}
                  </Text>
                  <Text
                    style={[
                      styles.expandSubtitle,
                      { color: palette.textSubtle },
                    ]}
                  >
                    {t("accounts:advancedServersSubtitle", {
                      defaultValue: "Custom IMAP/SMTP username, host & port",
                    })}
                  </Text>
                </View>
                <AnimatedChevron
                  open={showAdvanced}
                  color={palette.textMuted}
                  variant="down-up"
                />
              </Pressable>

              <AnimatedCollapsible open={showAdvanced}>
                <View style={styles.advancedBody}>
                  <Text
                    style={[styles.subGroupCap, { color: palette.textSubtle }]}
                  >
                    IMAP
                  </Text>
                  <FormTextFieldRow
                    label={t("accounts:hostLabel", { defaultValue: "Host" })}
                    value={imapHost}
                    onChangeText={setImapHost}
                    placeholder="imap.example.com"
                  />
                  <FormTextFieldRow
                    label={t("accounts:portLabel", { defaultValue: "Port" })}
                    value={imapPort}
                    onChangeText={setImapPort}
                    placeholder="993"
                    keyboardType="number-pad"
                  />
                  <FormTextFieldRow
                    label={t("accounts:usernameLabel", {
                      defaultValue: "Username",
                    })}
                    value={imapUser}
                    onChangeText={setImapUser}
                    placeholder={t("accounts:usernameOptionalPlaceholder", {
                      defaultValue: "Defaults to email address",
                    })}
                  />
                  <SettingsSegmentedRow
                    label={t("accounts:encryptionLabel", {
                      defaultValue: "Encryption",
                    })}
                    value={imapTls === "none" ? "implicit" : imapTls}
                    options={presetTlsOptions}
                    onChange={setImapTls}
                  />

                  <Text
                    style={[
                      styles.subGroupCap,
                      styles.subGroupCapSpaced,
                      { color: palette.textSubtle },
                    ]}
                  >
                    SMTP
                  </Text>
                  <FormTextFieldRow
                    label={t("accounts:hostLabel", { defaultValue: "Host" })}
                    value={smtpHost}
                    onChangeText={setSmtpHost}
                    placeholder="smtp.example.com"
                  />
                  <FormTextFieldRow
                    label={t("accounts:portLabel", { defaultValue: "Port" })}
                    value={smtpPort}
                    onChangeText={setSmtpPort}
                    placeholder="465"
                    keyboardType="number-pad"
                  />
                  <FormTextFieldRow
                    label={t("accounts:usernameLabel", {
                      defaultValue: "Username",
                    })}
                    value={smtpUser}
                    onChangeText={setSmtpUser}
                    placeholder={t("accounts:usernameOptionalPlaceholder", {
                      defaultValue: "Defaults to email address",
                    })}
                  />
                  <SettingsSegmentedRow
                    label={t("accounts:encryptionLabel", {
                      defaultValue: "Encryption",
                    })}
                    value={smtpTls === "none" ? "implicit" : smtpTls}
                    options={presetTlsOptions}
                    onChange={setSmtpTls}
                  />
                </View>
              </AnimatedCollapsible>
            </SettingsGroup>
          ) : (
            <>
              <SettingsGroup
                title={t("accounts:imapSection", {
                  defaultValue: "Incoming Server (IMAP)",
                })}
              >
                <FormTextFieldRow
                  label={t("accounts:hostLabel", { defaultValue: "Host" })}
                  value={imapHost}
                  onChangeText={setImapHost}
                  placeholder="imap.example.com"
                />
                <FormTextFieldRow
                  label={t("accounts:portLabel", { defaultValue: "Port" })}
                  value={imapPort}
                  onChangeText={setImapPort}
                  placeholder="993"
                  keyboardType="number-pad"
                />
                <FormTextFieldRow
                  label={t("accounts:usernameLabel", {
                    defaultValue: "Username",
                  })}
                  value={imapUser}
                  onChangeText={setImapUser}
                  placeholder={t("accounts:usernameOptionalPlaceholder", {
                    defaultValue: "Defaults to email address",
                  })}
                />
                <SettingsSegmentedRow
                  label={t("accounts:encryptionLabel", {
                    defaultValue: "Encryption",
                  })}
                  value={imapTls}
                  options={tlsOptions}
                  onChange={(mode) => {
                    setImapTls(mode);
                    if (mode === "none") setConfirmPlaintextRisk(false);
                  }}
                />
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
                      {t("accounts:pinnedCertImap", {
                        fp: imapTrustedCert.slice(0, 16),
                        defaultValue: `Pinned IMAP certificate: ${imapTrustedCert.slice(0, 16)}…`,
                      })}
                    </Text>
                    <GlassButton
                      compact
                      variant="ghost"
                      destructive
                      onPress={() => setImapTrustedCert(undefined)}
                      label={t("common:clear", { defaultValue: "Clear" })}
                      accessibilityLabel={t("common:clear", {
                        defaultValue: "Clear",
                      })}
                    />
                  </View>
                ) : null}
              </SettingsGroup>

              <SettingsGroup
                title={t("accounts:smtpSection", {
                  defaultValue: "Outgoing Server (SMTP)",
                })}
              >
                <FormTextFieldRow
                  label={t("accounts:hostLabel", { defaultValue: "Host" })}
                  value={smtpHost}
                  onChangeText={setSmtpHost}
                  placeholder="smtp.example.com"
                />
                <FormTextFieldRow
                  label={t("accounts:portLabel", { defaultValue: "Port" })}
                  value={smtpPort}
                  onChangeText={setSmtpPort}
                  placeholder="465"
                  keyboardType="number-pad"
                />
                <FormTextFieldRow
                  label={t("accounts:usernameLabel", {
                    defaultValue: "Username",
                  })}
                  value={smtpUser}
                  onChangeText={setSmtpUser}
                  placeholder={t("accounts:usernameOptionalPlaceholder", {
                    defaultValue: "Defaults to email address",
                  })}
                />
                <SettingsSegmentedRow
                  label={t("accounts:encryptionLabel", {
                    defaultValue: "Encryption",
                  })}
                  value={smtpTls}
                  options={tlsOptions}
                  onChange={(mode) => {
                    setSmtpTls(mode);
                    if (mode === "none") setConfirmPlaintextRisk(false);
                  }}
                />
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
                      {t("accounts:pinnedCertSmtp", {
                        fp: smtpTrustedCert.slice(0, 16),
                        defaultValue: `Pinned SMTP certificate: ${smtpTrustedCert.slice(0, 16)}…`,
                      })}
                    </Text>
                    <GlassButton
                      compact
                      variant="ghost"
                      destructive
                      onPress={() => setSmtpTrustedCert(undefined)}
                      label={t("common:clear", { defaultValue: "Clear" })}
                      accessibilityLabel={t("common:clear", {
                        defaultValue: "Clear",
                      })}
                    />
                  </View>
                ) : null}

                {usesPlaintext ? (
                  <View
                    style={[
                      styles.dangerBox,
                      { backgroundColor: palette.destructiveBg },
                    ]}
                  >
                    <Text
                      style={[
                        styles.dangerTitle,
                        { color: palette.destructive },
                      ]}
                    >
                      {t("accounts:plaintextDangerTitle", {
                        defaultValue: "Dangerous: Unencrypted connection",
                      })}
                    </Text>
                    <Text style={[styles.dangerBody, { color: palette.text }]}>
                      {t("accounts:plaintextDangerBody", {
                        defaultValue:
                          "Passwords and mail travel in plaintext and can be intercepted. Only enable on a trusted private network.",
                      })}
                    </Text>
                    <SettingsSwitchRow
                      label={t("accounts:plaintextConfirmLabel", {
                        defaultValue:
                          "I understand the risk and confirm plaintext",
                      })}
                      value={confirmPlaintextRisk}
                      onValueChange={setConfirmPlaintextRisk}
                    />
                  </View>
                ) : null}
              </SettingsGroup>
            </>
          )
              ) : null}

          {/* Account Network Route */}
          <View
            pointerEvents={
              isOAuthCreateFlow && oauthSessionActive ? "none" : "auto"
            }
            accessibilityElementsHidden={
              isOAuthCreateFlow && oauthSessionActive
            }
            importantForAccessibility={
              isOAuthCreateFlow && oauthSessionActive
                ? "no-hide-descendants"
                : "auto"
            }
            style={
              isOAuthCreateFlow && oauthSessionActive
                ? styles.routeLockedWrap
                : undefined
            }
          >
          <SettingsGroup
            title={t("accounts:networkRouteLabel", {
              defaultValue: "Network route",
            })}
            footer={
              isOAuthCreateFlow && oauthSessionActive
                ? t("accounts:oauthRouteLockedHint", {
                    defaultValue:
                      "This network route is bound to the active sign-in session. Change or reset sign-in first to edit the route.",
                  })
                : undefined
            }
          >
            <SettingsSegmentedRow
              value={routeKind}
              options={[
                {
                  value: "inherit",
                  label: t("accounts:routeInherit", {
                    defaultValue: "Default",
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
              ]}
              onChange={setRouteKind}
            />

            <AnimatedCollapsible open={routeKind === "custom"}>
              <View style={styles.proxySection}>
                <SettingsSegmentedRow
                  label={t("settings:mobile.proxyProtocol", {
                    defaultValue: "Proxy protocol",
                  })}
                  value={proxyKind}
                  options={[
                    { value: "socks5", label: "SOCKS5" },
                    { value: "httpConnect", label: "HTTP CONNECT" },
                  ]}
                  onChange={setProxyKind}
                />
                <FormTextFieldRow
                  label={t("settings:mobile.proxyHost", {
                    defaultValue: "Proxy host",
                  })}
                  value={proxyHost}
                  onChangeText={setProxyHost}
                  placeholder="127.0.0.1"
                />
                <FormTextFieldRow
                  label={t("settings:mobile.proxyPort", {
                    defaultValue: "Port",
                  })}
                  value={proxyPort}
                  onChangeText={setProxyPort}
                  placeholder="1080"
                  keyboardType="number-pad"
                />
                <FormTextFieldRow
                  label={t("accounts:usernameLabel", {
                    defaultValue: "Username",
                  })}
                  value={proxyUser}
                  onChangeText={setProxyUser}
                  placeholder={t("settings:mobile.proxyUsername", {
                    defaultValue: "Username (optional)",
                  })}
                />
                <FormTextFieldRow
                  label={t("accounts:credPassword", {
                    defaultValue: "Password",
                  })}
                  value={proxyPass}
                  onChangeText={setProxyPass}
                  placeholder={
                    existingProxyNeedsPassword
                      ? "••••••••••••"
                      : existing?.route.kind === "custom" &&
                          existing.route.authentication?.passwordConfigured
                        ? t("accounts:passwordKeepPlaceholder", {
                            defaultValue: "Leave blank to keep current",
                          })
                        : t("settings:mobile.proxyPassword", {
                            defaultValue: "Password (optional)",
                          })
                  }
                  secureTextEntry
                />
              </View>
            </AnimatedCollapsible>
          </SettingsGroup>
          </View>
            </>
          ) : existing ? (
            <SettingsGroup
              title={t("accounts:readonlyConnectionSection", {
                defaultValue: "Connection Details (Read-Only)",
              })}
            >
              {((): React.ReactNode => {
                const detailRows: Array<{ label: string; value: string }> = [
                  {
                    label: t("accounts:emailAddress", { defaultValue: "Email" }),
                    value: existing.emailAddress,
                  },
                  {
                    label: t("accounts:readonlyProtocolLabel", {
                      defaultValue: "Protocol",
                    }),
                    value: heroProtocolSubtitle,
                  },
                ];

                if (existing.authentication.kind === "oauth2") {
                  detailRows.push({
                    label: t("accounts:readonlyAuthStatusLabel", {
                      defaultValue: "Authorization",
                    }),
                    value: oauthNeedsReauth
                      ? t("accounts:oauthStatusNeedsReauth", {
                          defaultValue: "Sign-in required",
                        })
                      : t("accounts:oauthStatusConnected", {
                          defaultValue: "Connected",
                        }),
                  });
                }

                if ("backend" in existing) {
                  if (existing.backend === "ews") {
                    detailRows.push({
                      label: t("accounts:readonlyEwsUrlLabel", {
                        defaultValue: "EWS URL",
                      }),
                      value: existing.ews.url,
                    });
                    detailRows.push({
                      label: t("accounts:usernameLabel", {
                        defaultValue: "Username",
                      }),
                      value: existing.ews.username,
                    });
                  } else if (existing.backend === "pop3") {
                    detailRows.push({
                      label: "POP3",
                      value: `${existing.pop3.host}:${existing.pop3.port} · ${formatTlsLabel(existing.pop3.tls)}`,
                    });
                    detailRows.push({
                      label: t("accounts:usernameLabel", {
                        defaultValue: "Username",
                      }),
                      value: existing.pop3.username,
                    });
                    detailRows.push({
                      label: "SMTP",
                      value: existing.smtp
                        ? `${existing.smtp.host}:${existing.smtp.port} · ${formatTlsLabel(existing.smtp.tls)}`
                        : t("accounts:pop3ReceiveOnly", {
                            defaultValue: "Receive-only (no SMTP)",
                          }),
                    });
                  }
                } else {
                  detailRows.push({
                    label: "IMAP",
                    value: `${existing.imap.host}:${existing.imap.port} · ${formatTlsLabel(existing.imap.tls)}`,
                  });
                  detailRows.push({
                    label: "SMTP",
                    value: `${existing.smtp.host}:${existing.smtp.port} · ${formatTlsLabel(existing.smtp.tls)}`,
                  });
                }

                const routeSummary =
                  existing.route.kind === "custom"
                    ? `${existing.route.proxyKind === "socks5" ? "SOCKS5" : "HTTP CONNECT"} · ${existing.route.host}:${existing.route.port}`
                    : existing.route.kind === "direct"
                      ? t("settings:mobile.routeDirect", {
                          defaultValue: "Direct",
                        })
                      : t("accounts:routeInherit", { defaultValue: "Default" });
                detailRows.push({
                  label: t("accounts:networkRouteLabel", {
                    defaultValue: "Network route",
                  }),
                  value: routeSummary,
                });

                return detailRows.map((row, idx) => (
                  <View
                    key={`${row.label}-${idx}`}
                    style={[
                      styles.readonlyRow,
                      idx > 0
                        ? {
                            borderTopWidth: StyleSheet.hairlineWidth,
                            borderTopColor: palette.listDivider,
                          }
                        : undefined,
                    ]}
                  >
                    <Text
                      style={[
                        styles.readonlyLabel,
                        { color: palette.textMuted },
                      ]}
                    >
                      {row.label}
                    </Text>
                    <Text
                      selectable
                      style={[styles.readonlyValue, { color: palette.text }]}
                    >
                      {row.value}
                    </Text>
                  </View>
                ));
              })()}
            </SettingsGroup>
          ) : null}

          {/* Connection Diagnostics */}
          {verificationReport ? (
            <SettingsGroup
              title={t("accounts:verificationResultTitle", {
                defaultValue: "Connection diagnostics",
              })}
              cardPadding={12}
            >
              {(["imap", "smtp"] as const).map((proto) => {
                const entry = verificationReport[proto];
                const ok = entry.status === "verified";
                return (
                  <View key={proto} style={styles.verifyRow}>
                    <Ionicons
                      name={ok ? "checkmark-circle" : "alert-circle"}
                      size={19}
                      color={ok ? palette.offlineGreen : palette.destructive}
                    />
                    <View style={styles.flex1}>
                      <Text style={[styles.verifyTitle, { color: palette.text }]}>
                        {proto.toUpperCase()} ·{" "}
                        {ok
                          ? t("accounts:protoVerified", {
                              defaultValue: "Verified",
                            })
                          : t("accounts:protoFailed", {
                              defaultValue: "Connection or auth failed",
                            })}
                        {entry.code ? ` (${entry.code})` : ""}
                      </Text>
                      {isCustomServer && entry.certificate ? (
                        <Pressable
                          onPress={() =>
                            confirmTrustCert(proto, entry.certificate!)
                          }
                          style={styles.inspectCertBtn}
                        >
                          <Text
                            style={[
                              styles.inspectCertText,
                              { color: palette.warning },
                            ]}
                          >
                            {t("accounts:inspectRefusedCert", {
                              defaultValue:
                                "Inspect refused certificate & trust pin →",
                            })}
                          </Text>
                        </Pressable>
                      ) : null}
                    </View>
                  </View>
                );
              })}
            </SettingsGroup>
          ) : null}

          {formError ? (
            <View
              style={[
                styles.errorBox,
                { backgroundColor: palette.destructiveBg },
              ]}
            >
              <Ionicons
                name="alert-circle-outline"
                size={18}
                color={palette.destructive}
              />
              <Text
                selectable
                style={[styles.errorText, { color: palette.destructive }]}
              >
                {formError}
              </Text>
            </View>
          ) : null}

          {/* Full-width Balanced Submit Bar */}
          {isOAuthCreateFlow ? (
            oauthVerified ? (
              <View style={styles.submitRow}>
                <GlassButton
                  variant="primary"
                  disabled={saving}
                  onPress={() => void handleCreateOAuthAccount()}
                  label={
                    saving
                      ? t("accounts:oauthAdding", { defaultValue: "Adding…" })
                      : t("accounts:oauthCreateButton", {
                          defaultValue: "Add account",
                        })
                  }
                  accessibilityLabel={t("accounts:oauthCreateButton", {
                    defaultValue: "Add account",
                  })}
                  icon={
                    saving ? (
                      <ActivityIndicator
                        size="small"
                        color={palette.primaryText}
                      />
                    ) : undefined
                  }
                  style={styles.submitPrimary}
                />
              </View>
            ) : null
          ) : (
            <View style={styles.submitRow}>
              {!isProtectedProtocolAccount ? (
                verifying ? (
                  <GlassButton
                    onPress={handleCancelVerification}
                    label={t("common:cancel", { defaultValue: "Cancel" })}
                    accessibilityLabel={t("common:cancel", {
                      defaultValue: "Cancel",
                    })}
                    icon={
                      <ActivityIndicator size="small" color={palette.primary} />
                    }
                    style={styles.submitSecondary}
                  />
                ) : (
                  <GlassButton
                    disabled={saving || removing}
                    onPress={() => void handleTestConnection()}
                    label={t("accounts:testConnection", {
                      defaultValue: "Verify",
                    })}
                    accessibilityLabel={t("accounts:testConnection", {
                      defaultValue: "Verify",
                    })}
                    style={styles.submitSecondary}
                  />
                )
              ) : null}

              <GlassButton
                variant="primary"
                disabled={saving || verifying || removing}
                onPress={() => void handleSave()}
                label={
                  saving
                    ? t("common:saving", { defaultValue: "Saving…" })
                    : t("common:save", { defaultValue: "Save" })
                }
                accessibilityLabel={t("common:save", { defaultValue: "Save" })}
                icon={
                  saving ? (
                    <ActivityIndicator
                      size="small"
                      color={palette.primaryText}
                    />
                  ) : undefined
                }
                style={styles.submitPrimary}
              />
            </View>
          )}

          {/* Edit-mode Danger Zone */}
          {existing ? (
            <View style={styles.dangerSectionWrap}>
              <SettingsGroup
                title={t("accounts:dangerZoneSection", {
                  defaultValue: "Danger zone",
                })}
              >
                <Pressable
                  disabled={removing || saving}
                  onPress={handleRemoveExisting}
                  accessibilityRole="button"
                  accessibilityLabel={t("accounts:removeAccountAction", {
                    defaultValue: "Remove account from device",
                  })}
                  style={({ pressed }) => [
                    styles.dangerActionRow,
                    pressed
                      ? { backgroundColor: palette.destructiveBg }
                      : undefined,
                  ]}
                >
                  {removing ? (
                    <ActivityIndicator
                      size="small"
                      color={palette.destructive}
                    />
                  ) : (
                    <Ionicons
                      name="trash-outline"
                      size={19}
                      color={palette.destructive}
                    />
                  )}
                  <Text
                    style={[
                      styles.dangerActionText,
                      { color: palette.destructive },
                    ]}
                  >
                    {t("accounts:removeAccountAction", {
                      defaultValue: "Remove account from device",
                    })}
                  </Text>
                </Pressable>
              </SettingsGroup>
            </View>
          ) : null}
        </ScrollView>
      )}
    </KeyboardAvoidingView>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  scrollContent: {
    paddingHorizontal: 16,
    paddingTop: 12,
    gap: 18,
  },
  providerRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingHorizontal: 12,
    paddingVertical: 11,
    borderRadius: 12,
  },
  providerName: {
    flex: 1,
    fontSize: 15.5,
    fontWeight: "500",
  },
  providerRight: {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    flexShrink: 1,
    maxWidth: "42%",
  },
  providerDomain: {
    fontSize: 13,
    flexShrink: 1,
  },
  providerHero: {
    borderRadius: 18,
    padding: 14,
    gap: 12,
  },
  providerHeroTop: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
  },
  providerHeroTitle: {
    fontSize: 16.5,
    fontWeight: "700",
  },
  providerHeroSubtitle: {
    fontSize: 12.5,
    marginTop: 2,
  },
  helpCallout: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 8,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 12,
  },
  helpIcon: {
    marginTop: 1,
    flexShrink: 0,
  },
  helpText: {
    flex: 1,
    fontSize: 13,
    lineHeight: 19,
  },
  colorFieldRow: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 12,
    paddingVertical: 10,
    gap: 10,
  },
  colorFieldLabel: {
    width: 96,
    fontSize: 14.5,
    fontWeight: "500",
    flexShrink: 0,
  },
  colorSwatches: {
    flex: 1,
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    gap: 9,
  },
  colorSwatch: {
    width: 28,
    height: 28,
    borderRadius: 14,
    alignItems: "center",
    justifyContent: "center",
  },
  expandRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
    paddingHorizontal: 12,
    paddingVertical: 12,
    borderRadius: 12,
  },
  expandTitle: {
    fontSize: 15.5,
    fontWeight: "500",
  },
  expandSubtitle: {
    fontSize: 12.5,
    marginTop: 2,
  },
  advancedBody: {
    paddingTop: 4,
    paddingBottom: 4,
    gap: 2,
  },
  subGroupCap: {
    fontSize: 12,
    fontWeight: "700",
    letterSpacing: 0.4,
    paddingHorizontal: 12,
    paddingTop: 6,
    paddingBottom: 2,
  },
  subGroupCapSpaced: {
    paddingTop: 12,
  },
  proxySection: {
    paddingTop: 4,
    gap: 2,
  },
  riskBadge: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
    marginHorizontal: 10,
    marginVertical: 4,
    paddingHorizontal: 12,
    paddingVertical: 8,
    borderRadius: 12,
  },
  riskText: {
    flex: 1,
    fontSize: 12.5,
    fontWeight: "600",
  },
  dangerBox: {
    marginHorizontal: 8,
    marginVertical: 6,
    padding: 12,
    borderRadius: 14,
    gap: 6,
  },
  dangerTitle: {
    fontSize: 13.5,
    fontWeight: "700",
  },
  dangerBody: {
    fontSize: 12.5,
    lineHeight: 18,
  },
  verifyRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 10,
    paddingVertical: 4,
  },
  verifyTitle: {
    fontSize: 14,
    fontWeight: "600",
  },
  inspectCertBtn: {
    marginTop: 6,
  },
  inspectCertText: {
    fontSize: 13,
    fontWeight: "600",
  },
  errorBox: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 8,
    paddingHorizontal: 14,
    paddingVertical: 11,
    borderRadius: 14,
  },
  errorText: {
    flex: 1,
    fontSize: 13.5,
    lineHeight: 19,
    fontWeight: "500",
  },
  submitRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    marginTop: 2,
  },
  submitSecondary: {
    flex: 1,
  },
  submitPrimary: {
    flex: 1.25,
  },
  dangerSectionWrap: {
    marginTop: 8,
  },
  dangerActionRow: {
    minHeight: 48,
    paddingHorizontal: 12,
    paddingVertical: 11,
    borderRadius: 12,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 8,
  },
  dangerActionText: {
    fontSize: 15.5,
    fontWeight: "600",
  },
  flex1: {
    flex: 1,
    minWidth: 0,
  },
  readonlyRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    justifyContent: "space-between",
    paddingHorizontal: 14,
    paddingVertical: 11,
    gap: 12,
  },
  readonlyLabel: {
    fontSize: 13.5,
    minWidth: 74,
  },
  readonlyValue: {
    flex: 1,
    fontSize: 13.5,
    textAlign: "right",
    lineHeight: 19,
  },
  routeLockedWrap: {
    opacity: 0.55,
  },
  editLoadingWrap: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    paddingHorizontal: 20,
  },
  editErrorWrap: {
    width: "100%",
    maxWidth: 360,
    alignItems: "center",
    gap: 14,
  },
});
