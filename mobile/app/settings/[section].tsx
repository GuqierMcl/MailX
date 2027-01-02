import React, { useEffect, useMemo, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Image,
  KeyboardAvoidingView,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import Constants from "expo-constants";
import { Stack, useLocalSearchParams } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import markBlack from "@mailx/branding-png/mark-black-512.png";
import markWhite from "@mailx/branding-png/mark-white-512.png";
import wordmarkBlack from "@mailx/branding-png/wordmark-black-512.png";
import wordmarkWhite from "@mailx/branding-png/wordmark-white-512.png";
import type {
  AccountSignatureMode,
  ConversationMode,
  DefaultNetworkRoute,
  GlobalReplySignatureMode,
  LanguagePreference,
  ListDensity,
  MailboxLabel,
  MailTheme,
  NetworkRouteTestResult,
  OfflineWindow,
  PreviewLines,
  ProxyKind,
  QuoteFoldMode,
  RemoteImagePolicy,
  Signature,
  SignatureEditorMode,
  SwipeAction,
  SyncWindow,
  TagIndicatorStyle,
  ThemeMode,
  ThreadExpand,
  ThreadOrder,
  WeekStartsOn,
} from "@mailx/generated/accounts";

import { AnimatedCollapsible } from "@/components/AnimatedCollapsible";
import { BottomSheetModal } from "@/components/BottomSheetModal";
import { GlassButton } from "@/components/glass/GlassPrimitives";
import {
  FormTextFieldRow,
  ProviderLogoBadge,
  SettingsGroup,
  SettingsPickerSheet,
  SettingsSegmentedRow,
  SettingsSwitchRow,
  SettingsValueRow,
  type SettingsIoniconName,
  type SettingsPickerOption,
} from "@/components/settings/SettingsPrimitives";
import { findMobileProvider } from "@/features/accounts/providers";
import {
  isMobileSettingsSection,
  offlineExceedsSync,
  parseProxyPort,
  parseTrustedImageInput,
  UNDO_SECONDS_OPTIONS,
  type MobileSettingsSection,
} from "@/features/settings/settings-helpers";
import { SyncBackupSection } from "@/features/settings/SyncBackupSection";
import {
  accountSupportsSending,
  formatSignatureSingleLinePreview,
  htmlToEditablePlainText,
  plainTextToHtml,
  signatureNeedsSourceMode,
} from "@/lib/compose-helpers";
import { formatBytes } from "@/lib/date-groups";
import { formatMobileError } from "@/lib/errors";
import { mobileClient } from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";
import mobilePackage from "../../package.json";

const APP_VERSION =
  (Constants.expoConfig?.extra?.mobileVersion as string | undefined) ??
  Constants.expoConfig?.version ??
  mobilePackage.version;
const APP_BUILD_NUMBER =
  (Constants.expoConfig?.extra?.buildCode as number | undefined) ??
  Constants.expoConfig?.ios?.buildNumber ??
  Constants.expoConfig?.android?.versionCode ??
  null;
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

const SIG_NONE_VALUE = "__none__";
const SIG_FOLLOW_VALUE = "__follow__";

type ActivePicker =
  | null
  | "previewLines"
  | "syncWindow"
  | "offlineWindow"
  | "defaultSender"
  | "undoSend"
  | "swipeLeft"
  | "swipeRight"
  | "sigGlobalNew"
  | "sigGlobalReply";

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

  const [activePicker, setActivePicker] = useState<ActivePicker>(null);
  const [sigAccountPickerId, setSigAccountPickerId] = useState<string | null>(
    null,
  );
  const [sigEditorVisible, setSigEditorVisible] = useState(false);
  const [editingSignature, setEditingSignature] = useState<Signature | null>(
    null,
  );
  const [sigName, setSigName] = useState("");
  const [sigMode, setSigMode] = useState<SignatureEditorMode>("visual");
  const [sigContent, setSigContent] = useState("");
  const [sigSetDefault, setSigSetDefault] = useState(false);
  const [sigSaving, setSigSaving] = useState(false);
  const [sigDeleting, setSigDeleting] = useState(false);
  const [sigError, setSigError] = useState<string | null>(null);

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

  const signaturesQuery = useQuery({
    queryKey: ["signatures"],
    queryFn: () => mobileClient.signaturesList(),
    enabled: section === "compose",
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
        return t("settings:mobile.swipeSetAside", {
          defaultValue: "Set aside",
        });
      default:
        return t("settings:mobile.swipeNone", { defaultValue: "Off" });
    }
  };

  const swipeVisual = (
    action: SwipeAction,
  ): { icon: SettingsIoniconName; color: string; destructive?: boolean } => {
    switch (action) {
      case "archive":
        return { icon: "archive-outline", color: palette.archiveTeal };
      case "read":
        return { icon: "mail-open-outline", color: palette.unreadDot };
      case "star":
        return { icon: "star-outline", color: palette.starAmber };
      case "snooze":
        return { icon: "time-outline", color: palette.snoozeOrange };
      case "setAside":
        return { icon: "bookmark-outline", color: palette.setAsideViolet };
      case "delete":
        return {
          icon: "trash-outline",
          color: palette.destructive,
          destructive: true,
        };
      default:
        return { icon: "remove-circle-outline", color: palette.textSubtle };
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

  const previewLinesLabel = (lines: PreviewLines): string => {
    switch (lines) {
      case "none":
        return t("settings:mobile.previewNone", { defaultValue: "None" });
      case "one":
        return t("settings:mobile.previewOne", { defaultValue: "1 line" });
      case "three":
        return t("settings:mobile.previewThree", { defaultValue: "3 lines" });
      default:
        return t("settings:mobile.previewTwo", { defaultValue: "2 lines" });
    }
  };

  const undoSecondsLabel = (sec: number): string =>
    sec === 0
      ? t("settings:mobile.undoOff", { defaultValue: "Off" })
      : t("settings:mobile.undoSeconds", {
          seconds: sec,
          defaultValue: `${sec}s`,
        });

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

  const sendableAccounts = useMemo(
    () => accounts.filter(accountSupportsSending),
    [accounts],
  );

  const signaturesState = signaturesQuery.data;
  const signaturesList = signaturesState?.signatures ?? [];
  const globalDefaultSignature = useMemo(
    () => signaturesList.find((sig) => sig.isDefault) ?? null,
    [signaturesList],
  );
  const globalReplyMode: GlobalReplySignatureMode = signaturesState
    ?.replyDefault ?? { mode: "followNew" };

  const openNewSignatureEditor = () => {
    setEditingSignature(null);
    setSigName("");
    setSigMode("visual");
    setSigContent("");
    setSigSetDefault(signaturesList.length === 0);
    setSigError(null);
    setSigEditorVisible(true);
  };

  const openEditSignatureEditor = (sig: Signature) => {
    const needsSource = signatureNeedsSourceMode(sig);
    setEditingSignature(sig);
    setSigName(sig.name);
    setSigMode(needsSource ? "source" : "visual");
    setSigContent(
      needsSource ? sig.bodyHtml : htmlToEditablePlainText(sig.bodyHtml),
    );
    setSigSetDefault(sig.isDefault);
    setSigError(null);
    setSigEditorVisible(true);
  };

  const handleSwitchSigEditorMode = (nextMode: SignatureEditorMode) => {
    if (nextMode === sigMode) return;
    if (nextMode === "source") {
      setSigContent(plainTextToHtml(sigContent));
      setSigMode("source");
      return;
    }
    const hasRisk =
      editingSignature !== null && signatureNeedsSourceMode(editingSignature);
    if (hasRisk || /<[a-z]/i.test(sigContent)) {
      Alert.alert(
        t("settings:mobile.signaturesSwitchVisualTitle", {
          defaultValue: "Switch to plain text?",
        }),
        t("settings:mobile.signaturesSwitchVisualBody", {
          defaultValue:
            "Converting HTML source to plain text will drop tables, custom styles, and inline images.",
        }),
        [
          {
            text: t("common:cancel", { defaultValue: "Cancel" }),
            style: "cancel",
          },
          {
            text: t("settings:mobile.signaturesSwitchVisualConfirm", {
              defaultValue: "Convert",
            }),
            style: "destructive",
            onPress: () => {
              setSigContent(htmlToEditablePlainText(sigContent));
              setSigMode("visual");
            },
          },
        ],
      );
      return;
    }
    setSigContent(htmlToEditablePlainText(sigContent));
    setSigMode("visual");
  };

  const handleSaveSignature = async () => {
    if (sigSaving) return;
    const trimmedName = sigName.trim();
    if (!trimmedName) {
      setSigError(
        t("settings:mobile.signaturesNameRequired", {
          defaultValue: "Please enter a signature name.",
        }),
      );
      return;
    }
    setSigError(null);
    setSigSaving(true);
    try {
      const bodyHtml =
        sigMode === "source" ? sigContent : plainTextToHtml(sigContent);
      let nextState = await mobileClient.signatureSave({
        id: editingSignature?.id ?? null,
        name: trimmedName,
        bodyHtml,
        editorMode: sigMode,
        stagedImages: [],
      });
      const savedSig = editingSignature
        ? nextState.signatures.find((s) => s.id === editingSignature.id)
        : nextState.signatures.find(
            (s) =>
              s.name === trimmedName &&
              !signaturesList.some((prev) => prev.id === s.id),
          ) ?? nextState.signatures[nextState.signatures.length - 1];
      if (savedSig) {
        const wasDefault = editingSignature?.isDefault ?? false;
        if (sigSetDefault && !savedSig.isDefault) {
          nextState = await mobileClient.signatureSetDefault({
            signatureId: savedSig.id,
          });
        } else if (!sigSetDefault && wasDefault) {
          nextState = await mobileClient.signatureSetDefault({
            signatureId: null,
          });
        }
      }
      queryClient.setQueryData(["signatures"], nextState);
      setSigEditorVisible(false);
      showToast(
        t("settings:mobile.signaturesSaved", {
          defaultValue: "Signature saved",
        }),
      );
    } catch (error: unknown) {
      setSigError(formatMobileError(error, t));
    } finally {
      setSigSaving(false);
    }
  };

  const handleDeleteSignature = () => {
    if (!editingSignature || sigDeleting) return;
    const target = editingSignature;
    const inUse =
      target.isDefault ||
      (globalReplyMode.mode === "specific" &&
        globalReplyMode.signatureId === target.id) ||
      (signaturesState?.accountDefaults ?? []).some(
        (item) =>
          item.selection.mode === "specific" &&
          item.selection.signatureId === target.id,
      );
    Alert.alert(
      t("settings:mobile.signaturesDeleteConfirmTitle", {
        name: target.name,
        defaultValue: `Delete "${target.name}"?`,
      }),
      inUse
        ? t("settings:mobile.signaturesDeleteInUseBody", {
            defaultValue:
              "This signature is currently set as a default. Deleting it will clear those default bindings.",
          })
        : t("settings:mobile.signaturesDeleteBody", {
            defaultValue: "This signature will be permanently removed.",
          }),
      [
        {
          text: t("common:cancel", { defaultValue: "Cancel" }),
          style: "cancel",
        },
        {
          text: t("common:delete", { defaultValue: "Delete" }),
          style: "destructive",
          onPress: () => {
            setSigDeleting(true);
            void mobileClient
              .signatureDelete(target.id)
              .then((nextState) => {
                queryClient.setQueryData(["signatures"], nextState);
                setSigEditorVisible(false);
                showToast(
                  t("settings:mobile.signaturesDeleted", {
                    defaultValue: "Signature deleted",
                  }),
                );
              })
              .catch((error: unknown) => {
                setSigError(formatMobileError(error, t));
              })
              .finally(() => setSigDeleting(false));
          },
        },
      ],
    );
  };

  const handleSetGlobalNewSignature = async (value: string) => {
    try {
      const nextState = await mobileClient.signatureSetDefault({
        signatureId: value === SIG_NONE_VALUE ? null : value,
      });
      queryClient.setQueryData(["signatures"], nextState);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleSetGlobalReplySignature = async (value: string) => {
    try {
      const replySelection: GlobalReplySignatureMode =
        value === SIG_FOLLOW_VALUE
          ? { mode: "followNew" }
          : value === SIG_NONE_VALUE
            ? { mode: "none" }
            : { mode: "specific", signatureId: value };
      const nextState = await mobileClient.signatureSetDefault({
        signatureId: null,
        replySelection,
      });
      queryClient.setQueryData(["signatures"], nextState);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleSetAccountSignature = async (
    accountId: string,
    value: string,
  ) => {
    try {
      const selection: AccountSignatureMode =
        value === SIG_FOLLOW_VALUE
          ? { mode: "followDefault" }
          : value === SIG_NONE_VALUE
            ? { mode: "none" }
            : { mode: "specific", signatureId: value };
      const nextState = await mobileClient.signatureSetAccountDefault({
        accountId,
        selection,
      });
      queryClient.setQueryData(["signatures"], nextState);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const sigGlobalNewValue = globalDefaultSignature?.id ?? SIG_NONE_VALUE;
  const sigGlobalNewLabel = globalDefaultSignature
    ? globalDefaultSignature.name
    : t("settings:mobile.signaturesNone", { defaultValue: "None" });

  const sigGlobalReplyValue =
    globalReplyMode.mode === "followNew"
      ? SIG_FOLLOW_VALUE
      : globalReplyMode.mode === "none"
        ? SIG_NONE_VALUE
        : signaturesList.some((s) => s.id === globalReplyMode.signatureId)
          ? globalReplyMode.signatureId
          : SIG_FOLLOW_VALUE;

  const sigGlobalReplyLabel = (() => {
    if (sigGlobalReplyValue === SIG_FOLLOW_VALUE) {
      return t("settings:mobile.signaturesFollowNew", {
        defaultValue: "Same as new mail",
      });
    }
    if (sigGlobalReplyValue === SIG_NONE_VALUE) {
      return t("settings:mobile.signaturesNone", { defaultValue: "None" });
    }
    return (
      signaturesList.find((s) => s.id === sigGlobalReplyValue)?.name ??
      t("settings:mobile.signaturesFollowNew", {
        defaultValue: "Same as new mail",
      })
    );
  })();

  const accountOverrideMap = useMemo(
    () =>
      new Map(
        (signaturesState?.accountDefaults ?? []).map((item) => [
          item.accountId,
          item.selection,
        ]),
      ),
    [signaturesState?.accountDefaults],
  );

  const accountSigValueFor = (accountId: string): string => {
    const sel = accountOverrideMap.get(accountId);
    if (!sel || sel.mode === "followDefault") return SIG_FOLLOW_VALUE;
    if (sel.mode === "none") return SIG_NONE_VALUE;
    return signaturesList.some((s) => s.id === sel.signatureId)
      ? sel.signatureId
      : SIG_FOLLOW_VALUE;
  };

  const accountSigLabelFor = (accountId: string): string => {
    const val = accountSigValueFor(accountId);
    if (val === SIG_FOLLOW_VALUE) {
      return t("settings:mobile.signaturesFollowGlobal", {
        defaultValue: "Follow default",
      });
    }
    if (val === SIG_NONE_VALUE) {
      return t("settings:mobile.signaturesNone", { defaultValue: "None" });
    }
    return (
      signaturesList.find((s) => s.id === val)?.name ??
      t("settings:mobile.signaturesFollowGlobal", {
        defaultValue: "Follow default",
      })
    );
  };

  const sigGlobalNewOptions: SettingsPickerOption<string>[] = [
    {
      value: SIG_NONE_VALUE,
      label: t("settings:mobile.signaturesNone", { defaultValue: "None" }),
      icon: "remove-circle-outline",
      iconColor: palette.textSubtle,
    },
    ...signaturesList.map((sig) => ({
      value: sig.id,
      label: sig.name,
      description: formatSignatureSingleLinePreview(
        sig,
        t("settings:mobile.signaturesImageOnly", {
          defaultValue: "[Image signature]",
        }),
      ),
      icon: "create-outline" as const,
      iconColor: palette.primary,
    })),
  ];

  const sigGlobalReplyOptions: SettingsPickerOption<string>[] = [
    {
      value: SIG_FOLLOW_VALUE,
      label: t("settings:mobile.signaturesFollowNew", {
        defaultValue: "Same as new mail",
      }),
      description: globalDefaultSignature
        ? globalDefaultSignature.name
        : t("settings:mobile.signaturesNone", { defaultValue: "None" }),
      icon: "sparkles-outline",
      iconColor: palette.primary,
    },
    {
      value: SIG_NONE_VALUE,
      label: t("settings:mobile.signaturesNone", { defaultValue: "None" }),
      icon: "remove-circle-outline",
      iconColor: palette.textSubtle,
    },
    ...signaturesList.map((sig) => ({
      value: sig.id,
      label: sig.name,
      description: formatSignatureSingleLinePreview(
        sig,
        t("settings:mobile.signaturesImageOnly", {
          defaultValue: "[Image signature]",
        }),
      ),
      icon: "create-outline" as const,
      iconColor: palette.primary,
    })),
  ];

  const sigAccountOptions: SettingsPickerOption<string>[] = [
    {
      value: SIG_FOLLOW_VALUE,
      label: t("settings:mobile.signaturesFollowGlobal", {
        defaultValue: "Follow default",
      }),
      description: sigGlobalNewLabel,
      icon: "sparkles-outline",
      iconColor: palette.primary,
    },
    {
      value: SIG_NONE_VALUE,
      label: t("settings:mobile.signaturesNone", { defaultValue: "None" }),
      icon: "remove-circle-outline",
      iconColor: palette.textSubtle,
    },
    ...signaturesList.map((sig) => ({
      value: sig.id,
      label: sig.name,
      description: formatSignatureSingleLinePreview(
        sig,
        t("settings:mobile.signaturesImageOnly", {
          defaultValue: "[Image signature]",
        }),
      ),
      icon: "create-outline" as const,
      iconColor: palette.primary,
    })),
  ];

  const activeSigAccount = sigAccountPickerId
    ? sendableAccounts.find((a) => a.id === sigAccountPickerId) ?? null
    : null;

  if (!current) {
    return (
      <View style={[styles.container, { backgroundColor: palette.canvas }]}>
        <Stack.Screen options={{ title: sectionTitle }} />
      </View>
    );
  }

  const selectedSenderAccount = sendableAccounts.find(
    (acc) => acc.id === current.compose.defaultAccountId,
  );
  const selectedSenderId = selectedSenderAccount?.id ?? "";
  const syncWindow: SyncWindow = current.mail.syncWindow ?? "days30";
  const offlineWindow: OfflineWindow = current.mail.offlineWindow ?? "off";
  const trustedSenders = current.security.trustedImageSenders ?? [];
  const trustedDomains = current.security.trustedImageDomains ?? [];
  const hasStoredProxyPw = proxyPasswordQuery.data?.configured ?? false;

  const previewLinesOptions: SettingsPickerOption<PreviewLines>[] = [
    {
      value: "none",
      label: previewLinesLabel("none"),
      icon: "remove-outline",
      iconColor: palette.textSubtle,
    },
    {
      value: "one",
      label: previewLinesLabel("one"),
      icon: "reorder-two-outline",
      iconColor: palette.primary,
    },
    {
      value: "two",
      label: previewLinesLabel("two"),
      icon: "reorder-three-outline",
      iconColor: palette.primary,
    },
    {
      value: "three",
      label: previewLinesLabel("three"),
      icon: "reorder-four-outline",
      iconColor: palette.primary,
    },
  ];

  const syncWindowOptions: SettingsPickerOption<SyncWindow>[] =
    SYNC_WINDOWS.map((win) => ({
      value: win,
      label: windowLabel(win),
      icon: "calendar-outline",
      iconColor: palette.primary,
    }));

  const offlineWindowOptions: SettingsPickerOption<OfflineWindow>[] =
    OFFLINE_WINDOWS.map((win) => ({
      value: win,
      label: windowLabel(win),
      icon: win === "off" ? "cloud-offline-outline" : "cloud-download-outline",
      iconColor: win === "off" ? palette.textSubtle : palette.primary,
    }));

  const senderPickerOptions: SettingsPickerOption<string>[] = [
    {
      value: "",
      label: t("settings:mobile.defaultSenderAuto", {
        defaultValue: "Automatic",
      }),
      description: t("settings:mobile.defaultSenderHint", {
        defaultValue: "Used when composing from cross-account views.",
      }),
      icon: "sparkles-outline",
      iconColor: palette.primary,
    },
    ...sendableAccounts.map((acc) => ({
      value: acc.id,
      label: acc.displayName,
      description: acc.emailAddress,
      leading: (
        <ProviderLogoBadge
          provider={findMobileProvider(acc.providerId)}
          accountColor={acc.color}
          showColorDot
          size={32}
        />
      ),
    })),
  ];

  const undoSecondsOptions: SettingsPickerOption<number>[] =
    UNDO_SECONDS_OPTIONS.map((sec) => ({
      value: sec,
      label: undoSecondsLabel(sec),
      icon: sec === 0 ? "flash-outline" : "timer-outline",
      iconColor: sec === 0 ? palette.textSubtle : palette.primary,
    }));

  const swipePickerOptions: SettingsPickerOption<SwipeAction>[] =
    SWIPE_OPTIONS.map((action) => {
      const visual = swipeVisual(action);
      return {
        value: action,
        label: swipeLabel(action),
        icon: visual.icon,
        iconColor: visual.color,
        destructive: visual.destructive,
      };
    });

  const closeLabel = t("common:close", { defaultValue: "Close" });

  return (
    <KeyboardAvoidingView
      style={[styles.container, { backgroundColor: palette.canvas }]}
      behavior={Platform.OS === "ios" ? "padding" : undefined}
    >
      <Stack.Screen options={{ title: sectionTitle }} />

      <ScrollView
        contentContainerStyle={[
          styles.content,
          { paddingBottom: Math.max(insets.bottom, 16) + 28 },
        ]}
        keyboardShouldPersistTaps="handled"
      >
        {section === "general" ? (
          <SettingsGroup
            title={t("settings:mobile.languageTitle", {
              defaultValue: "Interface language",
            })}
            footer={t("settings:mobile.languageHint", {
              defaultValue:
                "Changes take effect immediately across menus and messages.",
            })}
          >
            <SettingsSegmentedRow<LanguagePreference>
              value={current.general.language}
              options={[
                {
                  value: "system",
                  label: t("settings:mobile.languageSystem", {
                    defaultValue: "System",
                  }),
                },
                { value: "zh-CN", label: "简体中文" },
                { value: "en", label: "English" },
              ]}
              onChange={(language) =>
                void update({ general: { ...current.general, language } })
              }
            />
          </SettingsGroup>
        ) : null}

        {section === "network" ? (
          <>
            <SettingsGroup
              title={t("settings:mobile.networkRouteTitle", {
                defaultValue: "Default network route",
              })}
              footer={t("settings:mobile.networkRouteHint", {
                defaultValue:
                  "Used by accounts on the default route and remote image fetches; custom proxies never fall back to direct.",
              })}
            >
              <SettingsSegmentedRow<DefaultNetworkRoute["kind"]>
                value={routeMode}
                options={[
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
                ]}
                onChange={handleSelectRouteMode}
              />

              <AnimatedCollapsible open={routeMode === "custom"}>
                <View style={styles.proxyFields}>
                  <SettingsSegmentedRow<ProxyKind>
                    label={t("settings:mobile.proxyProtocol", {
                      defaultValue: "Proxy protocol",
                    })}
                    value={proxyKind}
                    options={[
                      { value: "socks5", label: "SOCKS5" },
                      { value: "httpConnect", label: "HTTP CONNECT" },
                    ]}
                    onChange={(kind) => {
                      setProxyKind(kind);
                      setNetworkTestResult(null);
                    }}
                  />

                  <FormTextFieldRow
                    label={t("settings:mobile.proxyHost", {
                      defaultValue: "Proxy host",
                    })}
                    value={proxyHost}
                    onChangeText={(text) => {
                      setProxyHost(text);
                      setNetworkError(null);
                    }}
                    placeholder="127.0.0.1"
                  />

                  <FormTextFieldRow
                    label={t("settings:mobile.proxyPort", {
                      defaultValue: "Port",
                    })}
                    value={proxyPort}
                    onChangeText={(text) => {
                      setProxyPort(text);
                      setNetworkError(null);
                    }}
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
                    secureTextEntry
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

                  <SettingsSwitchRow
                    label={t("settings:mobile.imageProxyDns", {
                      defaultValue: "Resolve image hostnames via proxy",
                    })}
                    subtitle={t("settings:mobile.imageProxyDnsHint", {
                      defaultValue:
                        "Prevents local DNS leaks when loading remote images.",
                    })}
                    value={imageProxyDns}
                    onValueChange={setImageProxyDns}
                  />
                </View>
              </AnimatedCollapsible>
            </SettingsGroup>

            {networkError ? (
              <View
                style={[
                  styles.noticeBox,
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
                  {networkError}
                </Text>
              </View>
            ) : null}

            {networkTestResult ? (
              <SettingsGroup cardPadding={14}>
                <View style={styles.noticeHeader}>
                  <Ionicons
                    name={
                      networkTestResult.ok
                        ? "checkmark-circle"
                        : "alert-circle"
                    }
                    size={18}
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
              </SettingsGroup>
            ) : null}

            {routeMode === "custom" ? (
              <View style={styles.actionRow}>
                <GlassButton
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
                      <ActivityIndicator size="small" color={palette.primary} />
                    ) : undefined
                  }
                  style={styles.actionBtnFlex}
                />
                <GlassButton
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
                  style={styles.actionBtnPrimary}
                />
              </View>
            ) : routeMode === "system" ? (
              <View style={styles.actionRow}>
                <GlassButton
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
                      <ActivityIndicator size="small" color={palette.primary} />
                    ) : undefined
                  }
                  style={styles.actionBtnFlex}
                />
              </View>
            ) : null}
          </>
        ) : null}

        {section === "appearance" ? (
          <>
            <SettingsGroup
              title={t("settings:mobile.themeCardTitle", {
                defaultValue: "Theme & Reading",
              })}
            >
              <SettingsSegmentedRow<ThemeMode>
                label={t("settings:mobile.themeLabel", {
                  defaultValue: "Theme",
                })}
                value={current.appearance.theme}
                options={[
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
                ]}
                onChange={(theme) =>
                  void update({
                    appearance: { ...current.appearance, theme },
                  })
                }
              />

              <SettingsSegmentedRow<MailTheme>
                label={t("settings:mobile.mailThemeLabel", {
                  defaultValue: "Mail body theme",
                })}
                value={current.appearance.mailTheme}
                options={[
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
                ]}
                onChange={(mailTheme) =>
                  void update({
                    appearance: { ...current.appearance, mailTheme },
                  })
                }
              />
            </SettingsGroup>

            <SettingsGroup
              title={t("settings:mobile.listCardTitle", {
                defaultValue: "Mail list",
              })}
            >
              <SettingsSegmentedRow<ListDensity>
                label={t("settings:mobile.listDensityLabel", {
                  defaultValue: "List density",
                })}
                value={current.appearance.listDensity}
                options={[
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
                ]}
                onChange={(listDensity) =>
                  void update({
                    appearance: { ...current.appearance, listDensity },
                  })
                }
              />

              <SettingsValueRow
                icon="reorder-three-outline"
                label={t("settings:mobile.previewLinesLabel", {
                  defaultValue: "Preview lines",
                })}
                valueLabel={previewLinesLabel(current.appearance.previewLines)}
                onPress={() => setActivePicker("previewLines")}
              />

              <SettingsSegmentedRow<MailboxLabel>
                label={t("settings:mobile.mailboxLabelTitle", {
                  defaultValue: "Mailbox indicator",
                })}
                value={current.appearance.mailboxLabel}
                options={[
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
                ]}
                onChange={(mailboxLabel) =>
                  void update({
                    appearance: { ...current.appearance, mailboxLabel },
                  })
                }
              />

              <SettingsSegmentedRow<TagIndicatorStyle>
                label={t("settings:mobile.tagIndicatorLabel", {
                  defaultValue: "Tags in mail list",
                })}
                value={current.appearance.tagIndicator ?? "dotAndName"}
                options={[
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
                ]}
                onChange={(tagIndicator) =>
                  void update({
                    appearance: { ...current.appearance, tagIndicator },
                  })
                }
              />

              <SettingsSegmentedRow<WeekStartsOn>
                label={t("settings:mobile.weekStartsOn", {
                  defaultValue: "Week starts on",
                })}
                value={current.appearance.weekStartsOn ?? "monday"}
                options={[
                  {
                    value: "monday",
                    label: t("settings:mobile.weekMonday", {
                      defaultValue: "Monday",
                    }),
                  },
                  {
                    value: "sunday",
                    label: t("settings:mobile.weekSunday", {
                      defaultValue: "Sunday",
                    }),
                  },
                  {
                    value: "saturday",
                    label: t("settings:mobile.weekSaturday", {
                      defaultValue: "Saturday",
                    }),
                  },
                ]}
                onChange={(weekStartsOn) =>
                  void update({
                    appearance: { ...current.appearance, weekStartsOn },
                  })
                }
              />

              <SettingsSwitchRow
                label={t("settings:mobile.listDividers", {
                  defaultValue: "Show list dividers",
                })}
                value={current.appearance.listDividers}
                onValueChange={(listDividers) =>
                  void update({
                    appearance: { ...current.appearance, listDividers },
                  })
                }
              />

              <SettingsSwitchRow
                label={t("settings:mobile.showOfflineMarker", {
                  defaultValue: "Show offline ready badge",
                })}
                value={current.appearance.showOfflineMarker}
                onValueChange={(showOfflineMarker) =>
                  void update({
                    appearance: { ...current.appearance, showOfflineMarker },
                  })
                }
              />

              <SettingsSwitchRow
                label={t("settings:mobile.groupByDate", {
                  defaultValue: "Group by date",
                })}
                value={current.appearance.groupByDate ?? true}
                onValueChange={(groupByDate) =>
                  void update({
                    appearance: { ...current.appearance, groupByDate },
                  })
                }
              />
            </SettingsGroup>

            <SettingsGroup
              title={t("settings:mobile.conversationCardTitle", {
                defaultValue: "Conversation view",
              })}
            >
              <SettingsSegmentedRow<ConversationMode>
                label={t("settings:mobile.conversationModeLabel", {
                  defaultValue: "Grouping",
                })}
                value={current.appearance.conversationMode ?? "listAndReader"}
                options={[
                  {
                    value: "listAndReader",
                    label: t("settings:mobile.conversationModeListAndReader", {
                      defaultValue: "List & reader",
                    }),
                  },
                  {
                    value: "readerOnly",
                    label: t("settings:mobile.conversationModeReaderOnly", {
                      defaultValue: "Reader only",
                    }),
                  },
                  {
                    value: "off",
                    label: t("settings:mobile.conversationModeOff", {
                      defaultValue: "Off",
                    }),
                  },
                ]}
                onChange={(conversationMode) =>
                  void update({
                    appearance: { ...current.appearance, conversationMode },
                  })
                }
              />

              <AnimatedCollapsible
                open={
                  (current.appearance.conversationMode ?? "listAndReader") !==
                  "off"
                }
              >
                <View>
                  <SettingsSegmentedRow<ThreadOrder>
                    label={t("settings:mobile.threadOrderLabel", {
                      defaultValue: "Message order",
                    })}
                    value={current.appearance.threadOrder ?? "oldestFirst"}
                    options={[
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
                    ]}
                    onChange={(threadOrder) =>
                      void update({
                        appearance: { ...current.appearance, threadOrder },
                      })
                    }
                  />

                  <SettingsSegmentedRow<ThreadExpand>
                    label={t("settings:mobile.threadExpandLabel", {
                      defaultValue: "Default expansion",
                    })}
                    value={
                      current.appearance.threadExpand ?? "unreadAndLatest"
                    }
                    options={[
                      {
                        value: "unreadAndLatest",
                        label: t("settings:mobile.threadExpandUnreadAndLatest", {
                          defaultValue: "Unread & latest",
                        }),
                      },
                      {
                        value: "all",
                        label: t("settings:mobile.threadExpandAll", {
                          defaultValue: "Expand all",
                        }),
                      },
                    ]}
                    onChange={(threadExpand) =>
                      void update({
                        appearance: { ...current.appearance, threadExpand },
                      })
                    }
                  />

                  <SettingsSwitchRow
                    label={t("settings:mobile.collapseLongThreadsLabel", {
                      defaultValue: "Collapse middle messages",
                    })}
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
              </AnimatedCollapsible>

              <SettingsSegmentedRow<QuoteFoldMode>
                label={t("settings:mobile.foldQuotedRepliesLabel", {
                  defaultValue: "Fold quoted text",
                })}
                value={current.appearance.foldQuotedReplies ?? "always"}
                options={[
                  {
                    value: "always",
                    label: t("settings:mobile.foldQuotedRepliesAlways", {
                      defaultValue: "Always",
                    }),
                  },
                  {
                    value: "conversationOnly",
                    label: t(
                      "settings:mobile.foldQuotedRepliesConversationOnly",
                      {
                        defaultValue: "Threads",
                      },
                    ),
                  },
                  {
                    value: "never",
                    label: t("settings:mobile.foldQuotedRepliesNever", {
                      defaultValue: "Off",
                    }),
                  },
                ]}
                onChange={(foldQuotedReplies) =>
                  void update({
                    appearance: { ...current.appearance, foldQuotedReplies },
                  })
                }
              />
            </SettingsGroup>
          </>
        ) : null}

        {section === "syncBackup" ? <SyncBackupSection /> : null}

        {section === "receiving" ? (
          <>
            <SettingsGroup
              title={t("settings:mobile.readingStateTitle", {
                defaultValue: "Reading state",
              })}
            >
              <SettingsSwitchRow
                label={t("settings:mobile.autoMarkAsRead", {
                  defaultValue: "Mark as read when opened",
                })}
                value={current.mail.autoMarkAsRead ?? true}
                onValueChange={(autoMarkAsRead) =>
                  void update({ mail: { ...current.mail, autoMarkAsRead } })
                }
              />

              <SettingsSwitchRow
                label={t("settings:mobile.markReadOnArchiveOrDelete", {
                  defaultValue: "Mark read on archive or delete",
                })}
                value={current.mail.markReadOnArchiveOrDelete}
                onValueChange={(markReadOnArchiveOrDelete) =>
                  void update({
                    mail: { ...current.mail, markReadOnArchiveOrDelete },
                  })
                }
              />
            </SettingsGroup>

            <SettingsGroup
              title={t("settings:mobile.syncAndOfflineTitle", {
                defaultValue: "Sync & Offline cache",
              })}
              footer={
                offlineExceedsSync(offlineWindow, syncWindow)
                  ? t("settings:mobile.offlineExceedsSyncHint", {
                      defaultValue:
                        "Offline cache only covers messages within your sync window.",
                    })
                  : undefined
              }
              footerTone="warning"
            >
              <SettingsValueRow
                icon="calendar-outline"
                iconColor={palette.primary}
                label={t("settings:mobile.syncWindowLabel", {
                  defaultValue: "Default sync window",
                })}
                valueLabel={windowLabel(syncWindow)}
                onPress={() => setActivePicker("syncWindow")}
              />

              <SettingsValueRow
                icon="cloud-download-outline"
                iconColor={palette.primary}
                label={t("settings:mobile.offlineWindowLabel", {
                  defaultValue: "Background offline cache",
                })}
                valueLabel={windowLabel(offlineWindow)}
                onPress={() => setActivePicker("offlineWindow")}
              />
            </SettingsGroup>
          </>
        ) : null}

        {section === "compose" ? (
          <>
            <SettingsGroup
              title={t("settings:mobile.defaultSenderTitle", {
                defaultValue: "Default sender account",
              })}
              footer={t("settings:mobile.defaultSenderHint", {
                defaultValue: "Used when composing from cross-account views.",
              })}
            >
              <SettingsValueRow
                icon={selectedSenderAccount ? undefined : "sparkles-outline"}
                iconColor={palette.primary}
                leading={
                  selectedSenderAccount ? (
                    <ProviderLogoBadge
                      provider={findMobileProvider(
                        selectedSenderAccount.providerId,
                      )}
                      accountColor={selectedSenderAccount.color}
                      showColorDot
                      size={30}
                    />
                  ) : undefined
                }
                label={t("settings:mobile.defaultSenderTitle", {
                  defaultValue: "Default sender account",
                })}
                subtitle={selectedSenderAccount?.emailAddress}
                valueLabel={
                  selectedSenderAccount
                    ? selectedSenderAccount.displayName
                    : t("settings:mobile.defaultSenderAuto", {
                        defaultValue: "Automatic",
                      })
                }
                onPress={() => setActivePicker("defaultSender")}
              />
            </SettingsGroup>

            <SettingsGroup
              title={t("settings:mobile.undoSendTitle", {
                defaultValue: "Undo send",
              })}
              footer={t("settings:mobile.undoSendHint", {
                defaultValue:
                  "Holds outgoing mail briefly in Outbox so you can cancel and edit.",
              })}
            >
              <SettingsValueRow
                icon="timer-outline"
                iconColor={palette.primary}
                label={t("settings:mobile.undoSendTitle", {
                  defaultValue: "Undo send",
                })}
                valueLabel={undoSecondsLabel(current.compose.undoSendSeconds)}
                onPress={() => setActivePicker("undoSend")}
              />
            </SettingsGroup>

            {/* Email Signatures */}
            <SettingsGroup
              title={t("settings:mobile.signaturesTitle", {
                defaultValue: "Email signatures",
              })}
              footer={
                signaturesList.length === 0
                  ? t("settings:mobile.signaturesEmptyHint", {
                      defaultValue:
                        "Create reusable signatures to append automatically when composing or replying.",
                    })
                  : undefined
              }
            >
              {signaturesQuery.isPending ? (
                <View style={styles.sigLoadingRow}>
                  <ActivityIndicator size="small" color={palette.primary} />
                </View>
              ) : (
                <>
                  {signaturesList.map((sig) => {
                    const preview = formatSignatureSingleLinePreview(
                      sig,
                      t("settings:mobile.signaturesImageOnly", {
                        defaultValue: "[Image signature]",
                      }),
                    );
                    const isReplyDefault =
                      globalReplyMode.mode === "specific" &&
                      globalReplyMode.signatureId === sig.id &&
                      !sig.isDefault;
                    return (
                      <Pressable
                        key={sig.id}
                        onPress={() => openEditSignatureEditor(sig)}
                        accessibilityRole="button"
                        accessibilityLabel={sig.name}
                        style={({ pressed }) => [
                          styles.sigRow,
                          pressed
                            ? { backgroundColor: palette.rowPressBg }
                            : undefined,
                        ]}
                      >
                        <View style={styles.flex1}>
                          <View style={styles.sigTitleRow}>
                            <Text
                              style={[styles.sigName, { color: palette.text }]}
                              numberOfLines={1}
                            >
                              {sig.name}
                            </Text>
                            {sig.isDefault ? (
                              <View
                                style={[
                                  styles.sigBadge,
                                  { backgroundColor: palette.controlActiveBg },
                                ]}
                              >
                                <Text
                                  style={[
                                    styles.sigBadgeText,
                                    { color: palette.controlActiveText },
                                  ]}
                                >
                                  {t("settings:mobile.signaturesDefaultBadge", {
                                    defaultValue: "Default",
                                  })}
                                </Text>
                              </View>
                            ) : isReplyDefault ? (
                              <View
                                style={[
                                  styles.sigBadge,
                                  { backgroundColor: palette.surfaceMuted },
                                ]}
                              >
                                <Text
                                  style={[
                                    styles.sigBadgeText,
                                    { color: palette.textMuted },
                                  ]}
                                >
                                  {t(
                                    "settings:mobile.signaturesReplyDefaultBadge",
                                    { defaultValue: "Reply" },
                                  )}
                                </Text>
                              </View>
                            ) : null}
                          </View>
                          {preview ? (
                            <Text
                              style={[
                                styles.sigPreview,
                                { color: palette.textSubtle },
                              ]}
                              numberOfLines={1}
                            >
                              {preview}
                            </Text>
                          ) : null}
                        </View>
                        <Ionicons
                          name="chevron-forward"
                          size={16}
                          color={palette.textSubtle}
                        />
                      </Pressable>
                    );
                  })}

                  <Pressable
                    onPress={openNewSignatureEditor}
                    accessibilityRole="button"
                    accessibilityLabel={t("settings:mobile.signaturesAdd", {
                      defaultValue: "New signature",
                    })}
                    style={({ pressed }) => [
                      styles.sigAddRow,
                      pressed
                        ? { backgroundColor: palette.rowPressBg }
                        : undefined,
                    ]}
                  >
                    <Ionicons
                      name="add-circle-outline"
                      size={19}
                      color={palette.primary}
                    />
                    <Text
                      style={[styles.sigAddText, { color: palette.primary }]}
                    >
                      {t("settings:mobile.signaturesAdd", {
                        defaultValue: "New signature",
                      })}
                    </Text>
                  </Pressable>
                </>
              )}
            </SettingsGroup>

            {signaturesList.length > 0 ? (
              <SettingsGroup
                title={t("settings:mobile.signaturesDefaultsTitle", {
                  defaultValue: "Default signature rules",
                })}
              >
                <SettingsValueRow
                  icon="mail-outline"
                  iconColor={palette.primary}
                  label={t("settings:mobile.signaturesNewMail", {
                    defaultValue: "New messages",
                  })}
                  valueLabel={sigGlobalNewLabel}
                  onPress={() => setActivePicker("sigGlobalNew")}
                />
                <SettingsValueRow
                  icon="arrow-undo-outline"
                  iconColor={palette.primary}
                  label={t("settings:mobile.signaturesReplyForward", {
                    defaultValue: "Replies & forwards",
                  })}
                  valueLabel={sigGlobalReplyLabel}
                  onPress={() => setActivePicker("sigGlobalReply")}
                />
                <SettingsSwitchRow
                  label={t("settings:mobile.signaturesDivider", {
                    defaultValue: "Insert “-- ” divider before signature",
                  })}
                  value={current.compose.signatureDivider ?? true}
                  onValueChange={(signatureDivider) =>
                    void update({
                      compose: { ...current.compose, signatureDivider },
                    })
                  }
                />
              </SettingsGroup>
            ) : null}

            {signaturesList.length > 0 && sendableAccounts.length > 1 ? (
              <SettingsGroup
                title={t("settings:mobile.signaturesPerAccountTitle", {
                  defaultValue: "Per-account signatures",
                })}
              >
                {sendableAccounts.map((acc) => (
                  <SettingsValueRow
                    key={acc.id}
                    leading={
                      <ProviderLogoBadge
                        provider={findMobileProvider(acc.providerId)}
                        accountColor={acc.color}
                        showColorDot
                        size={30}
                      />
                    }
                    label={acc.displayName}
                    subtitle={acc.emailAddress}
                    valueLabel={accountSigLabelFor(acc.id)}
                    onPress={() => setSigAccountPickerId(acc.id)}
                  />
                ))}
              </SettingsGroup>
            ) : null}
          </>
        ) : null}

        {section === "enhancements" ? (
          <>
            <SettingsGroup
              title={t("settings:mobile.swipesTitle", {
                defaultValue: "Inbox swipe gestures",
              })}
            >
              <SettingsValueRow
                icon={swipeVisual(current.mail.swipeLeft).icon}
                iconColor={swipeVisual(current.mail.swipeLeft).color}
                label={t("settings:mobile.swipeLeft", {
                  defaultValue: "Swipe left",
                })}
                valueLabel={swipeLabel(current.mail.swipeLeft)}
                onPress={() => setActivePicker("swipeLeft")}
              />

              <SettingsValueRow
                icon={swipeVisual(current.mail.swipeRight).icon}
                iconColor={swipeVisual(current.mail.swipeRight).color}
                label={t("settings:mobile.swipeRight", {
                  defaultValue: "Swipe right",
                })}
                valueLabel={swipeLabel(current.mail.swipeRight)}
                onPress={() => setActivePicker("swipeRight")}
              />
            </SettingsGroup>

            <SettingsGroup
              title={t("settings:mobile.verificationCodesTitle", {
                defaultValue: "Verification codes",
              })}
            >
              <SettingsSwitchRow
                label={t("settings:mobile.markOtpReadAfterCopy", {
                  defaultValue: "Mark verification mail as read after copy",
                })}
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

              <SettingsSwitchRow
                label={t("settings:mobile.trashOtpAfterCopy", {
                  defaultValue: "Move verification mail to Trash after copy",
                })}
                value={current.mail.trashVerificationMailAfterCopy}
                onValueChange={(trashVerificationMailAfterCopy) =>
                  void update({
                    mail: {
                      ...current.mail,
                      trashVerificationMailAfterCopy,
                    },
                  })
                }
              />
            </SettingsGroup>
          </>
        ) : null}

        {section === "security" ? (
          <>
            <SettingsGroup
              title={t("settings:mobile.remoteImagesTitle", {
                defaultValue: "Remote images",
              })}
            >
              <SettingsSegmentedRow<RemoteImagePolicy>
                value={current.security.remoteImages}
                options={[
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
                ]}
                onChange={(remoteImages) =>
                  void update({
                    security: { ...current.security, remoteImages },
                  })
                }
              />

              <SettingsSwitchRow
                label={t("settings:mobile.senderAvatarsLabel", {
                  defaultValue: "Show sender avatars",
                })}
                subtitle={t("settings:mobile.senderAvatarsHint", {
                  defaultValue:
                    "Online lookup is required. The lookup service can learn whose messages you receive.",
                })}
                value={current.security.senderAvatars ?? true}
                onValueChange={(senderAvatars) =>
                  void update({
                    security: { ...current.security, senderAvatars },
                  })
                }
              />

              <View style={styles.cacheRow}>
                <Text style={[styles.cacheLabel, { color: palette.text }]}>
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
                      <ActivityIndicator size="small" color={palette.primary} />
                    ) : undefined
                  }
                />
              </View>
            </SettingsGroup>

            <SettingsGroup
              title={t("settings:mobile.trustedSourcesTitle", {
                defaultValue: "Trusted senders & domains",
              })}
              footer={t("settings:mobile.trustedSourcesHint", {
                defaultValue:
                  "When policy is Ask, messages from these addresses or domains load remote images automatically.",
              })}
              cardPadding={12}
            >
              <View style={styles.trustedAddRow}>
                <View
                  style={[
                    styles.trustedInputWrap,
                    { backgroundColor: palette.surfaceMuted },
                  ]}
                >
                  <TextInput
                    value={trustedInput}
                    onChangeText={(text) => {
                      setTrustedInput(text);
                      if (trustedError) setTrustedError(null);
                    }}
                    placeholder={t(
                      "settings:mobile.trustedSourcesPlaceholder",
                      {
                        defaultValue: "e.g. news@example.com or example.com",
                      },
                    )}
                    placeholderTextColor={palette.textSubtle}
                    autoCapitalize="none"
                    autoCorrect={false}
                    keyboardType="email-address"
                    returnKeyType="done"
                    onSubmitEditing={() => void handleAddTrustedSource()}
                    style={[styles.trustedInput, { color: palette.text }]}
                  />
                </View>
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
                <Text
                  style={[styles.trustedError, { color: palette.destructive }]}
                >
                  {trustedError}
                </Text>
              ) : null}

              {trustedDomains.length === 0 && trustedSenders.length === 0 ? (
                <Text
                  style={[styles.trustedEmpty, { color: palette.textSubtle }]}
                >
                  {t("settings:mobile.trustedSourcesEmpty", {
                    defaultValue: "No trusted senders or domains yet",
                  })}
                </Text>
              ) : (
                <View style={styles.trustedList}>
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
                        variant="ghost"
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
                        variant="ghost"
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
            </SettingsGroup>
          </>
        ) : null}

        {section === "about" ? (
          <>
            {/* Brand Hero Card */}
            <View
              style={[styles.aboutHero, { backgroundColor: palette.surface }]}
            >
              <View
                style={[
                  styles.aboutMarkBadge,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                <Image
                  source={palette.isDark ? markWhite : markBlack}
                  style={styles.aboutMarkImage}
                  resizeMode="contain"
                />
              </View>
              <View
                style={styles.aboutBrandRow}
                accessible
                accessibilityRole="header"
                accessibilityLabel={t("settings:mobile.aboutAppTitle", {
                  defaultValue: "MailX Mobile",
                })}
              >
                <Image
                  source={palette.isDark ? wordmarkWhite : wordmarkBlack}
                  style={styles.aboutWordmarkImage}
                  resizeMode="contain"
                />
                <View
                  style={[
                    styles.aboutEditionBadge,
                    { backgroundColor: palette.surfaceMuted },
                  ]}
                >
                  <Text
                    style={[
                      styles.aboutEditionText,
                      { color: palette.textMuted },
                    ]}
                  >
                    Mobile
                  </Text>
                </View>
              </View>
              <View
                style={[
                  styles.versionPill,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                <Text
                  selectable
                  style={[styles.versionPillText, { color: palette.textMuted }]}
                >
                  v{APP_VERSION}
                </Text>
              </View>

              <View
                style={[
                  styles.aboutMetaTray,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                {APP_BUILD_NUMBER !== null ? (
                  <View style={styles.infoRow}>
                    <Text
                      style={[styles.infoLabel, { color: palette.textMuted }]}
                    >
                      {t("settings:mobile.aboutBuildNumber", {
                        defaultValue: "Build",
                      })}
                    </Text>
                    <Text
                      selectable
                      style={[styles.infoValue, { color: palette.text }]}
                    >
                      {String(APP_BUILD_NUMBER)}
                    </Text>
                  </View>
                ) : null}
                <View style={styles.infoRow}>
                  <Text
                    style={[styles.infoLabel, { color: palette.textMuted }]}
                  >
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
                  <Text
                    style={[styles.infoLabel, { color: palette.textMuted }]}
                  >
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
            </View>

            <SettingsGroup
              title={t("settings:mobile.aboutProjectTitle", {
                defaultValue: "Project & Feedback",
              })}
            >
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
                          defaultValue: "View version changelog and downloads",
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
                        ? { backgroundColor: palette.rowPressBg }
                        : undefined,
                    ]}
                  >
                    <View
                      style={[
                        styles.linkIconBadge,
                        { backgroundColor: palette.surfaceMuted },
                      ]}
                    >
                      <Ionicons
                        name={item.icon}
                        size={18}
                        color={palette.textMuted}
                      />
                    </View>
                    <View style={styles.flex1}>
                      <Text
                        style={[styles.linkTitle, { color: palette.text }]}
                      >
                        {title}
                      </Text>
                      <Text
                        style={[
                          styles.linkSubtitle,
                          { color: palette.textSubtle },
                        ]}
                      >
                        {desc}
                      </Text>
                    </View>
                    <Ionicons
                      name="open-outline"
                      size={16}
                      color={palette.textSubtle}
                    />
                  </Pressable>
                );
              })}
            </SettingsGroup>
          </>
        ) : null}
      </ScrollView>

      {/* Crafted Bottom Single-Select Picker Sheets */}
      <SettingsPickerSheet<PreviewLines>
        visible={activePicker === "previewLines"}
        onClose={() => setActivePicker(null)}
        title={t("settings:mobile.previewLinesLabel", {
          defaultValue: "Preview lines",
        })}
        value={current.appearance.previewLines}
        options={previewLinesOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(previewLines) =>
          void update({ appearance: { ...current.appearance, previewLines } })
        }
      />

      <SettingsPickerSheet<SyncWindow>
        visible={activePicker === "syncWindow"}
        onClose={() => setActivePicker(null)}
        title={t("settings:mobile.syncWindowLabel", {
          defaultValue: "Default sync window",
        })}
        value={syncWindow}
        options={syncWindowOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(next) =>
          void update({ mail: { ...current.mail, syncWindow: next } })
        }
      />

      <SettingsPickerSheet<OfflineWindow>
        visible={activePicker === "offlineWindow"}
        onClose={() => setActivePicker(null)}
        title={t("settings:mobile.offlineWindowLabel", {
          defaultValue: "Background offline cache",
        })}
        value={offlineWindow}
        options={offlineWindowOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(next) =>
          void update({ mail: { ...current.mail, offlineWindow: next } })
        }
      />

      <SettingsPickerSheet<string>
        visible={activePicker === "defaultSender"}
        onClose={() => setActivePicker(null)}
        title={t("settings:mobile.defaultSenderTitle", {
          defaultValue: "Default sender account",
        })}
        subtitle={t("settings:mobile.defaultSenderHint", {
          defaultValue: "Used when composing from cross-account views.",
        })}
        value={selectedSenderId}
        options={senderPickerOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(defaultAccountId) =>
          void update({
            compose: { ...current.compose, defaultAccountId },
          })
        }
      />

      <SettingsPickerSheet<number>
        visible={activePicker === "undoSend"}
        onClose={() => setActivePicker(null)}
        title={t("settings:mobile.undoSendTitle", {
          defaultValue: "Undo send",
        })}
        subtitle={t("settings:mobile.undoSendHint", {
          defaultValue:
            "Holds outgoing mail briefly in Outbox so you can cancel and edit.",
        })}
        value={current.compose.undoSendSeconds}
        options={undoSecondsOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(undoSendSeconds) =>
          void update({
            compose: { ...current.compose, undoSendSeconds },
          })
        }
      />

      <SettingsPickerSheet<SwipeAction>
        visible={activePicker === "swipeLeft"}
        onClose={() => setActivePicker(null)}
        title={t("settings:mobile.swipeLeft", { defaultValue: "Swipe left" })}
        value={current.mail.swipeLeft}
        options={swipePickerOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(swipeLeft) =>
          void update({ mail: { ...current.mail, swipeLeft } })
        }
      />

      <SettingsPickerSheet<SwipeAction>
        visible={activePicker === "swipeRight"}
        onClose={() => setActivePicker(null)}
        title={t("settings:mobile.swipeRight", { defaultValue: "Swipe right" })}
        value={current.mail.swipeRight}
        options={swipePickerOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(swipeRight) =>
          void update({ mail: { ...current.mail, swipeRight } })
        }
      />

      <SettingsPickerSheet<string>
        visible={activePicker === "sigGlobalNew"}
        onClose={() => setActivePicker(null)}
        title={t("settings:mobile.signaturesNewMail", {
          defaultValue: "New messages",
        })}
        value={sigGlobalNewValue}
        options={sigGlobalNewOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(next) => void handleSetGlobalNewSignature(next)}
      />

      <SettingsPickerSheet<string>
        visible={activePicker === "sigGlobalReply"}
        onClose={() => setActivePicker(null)}
        title={t("settings:mobile.signaturesReplyForward", {
          defaultValue: "Replies & forwards",
        })}
        value={sigGlobalReplyValue}
        options={sigGlobalReplyOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(next) => void handleSetGlobalReplySignature(next)}
      />

      <SettingsPickerSheet<string>
        visible={activeSigAccount !== null}
        onClose={() => setSigAccountPickerId(null)}
        title={
          activeSigAccount?.displayName ??
          t("settings:mobile.signaturesPerAccountTitle", {
            defaultValue: "Account signature",
          })
        }
        subtitle={activeSigAccount?.emailAddress}
        value={
          activeSigAccount
            ? accountSigValueFor(activeSigAccount.id)
            : SIG_FOLLOW_VALUE
        }
        options={sigAccountOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(next) => {
          if (activeSigAccount) {
            void handleSetAccountSignature(activeSigAccount.id, next);
          }
        }}
      />

      {/* Signature Create / Edit Sheet */}
      <BottomSheetModal
        visible={sigEditorVisible}
        dismissible={!sigSaving && !sigDeleting}
        onClose={() => {
          setSigEditorVisible(false);
        }}
        title={
          editingSignature
            ? t("settings:mobile.signaturesEditTitle", {
                defaultValue: "Edit signature",
              })
            : t("settings:mobile.signaturesNewTitle", {
                defaultValue: "New signature",
              })
        }
        closeAccessibilityLabel={closeLabel}
      >
        {() => (
          <ScrollView
            contentContainerStyle={styles.sigSheetContent}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
          >
              <View style={styles.sigFieldBlock}>
                <Text
                  style={[styles.sigFieldLabel, { color: palette.textMuted }]}
                >
                  {t("settings:mobile.signaturesNameLabel", {
                    defaultValue: "Name",
                  })}
                </Text>
                <View
                  style={[
                    styles.sigInputWrap,
                    { backgroundColor: palette.surfaceMuted },
                  ]}
                >
                  <TextInput
                    value={sigName}
                    onChangeText={(val) => {
                      setSigName(val);
                      if (sigError) setSigError(null);
                    }}
                    placeholder={t("settings:mobile.signaturesNamePlaceholder", {
                      defaultValue: "e.g. Work, Personal",
                    })}
                    placeholderTextColor={palette.textSubtle}
                    maxLength={120}
                    style={[styles.sigNameInput, { color: palette.text }]}
                  />
                </View>
              </View>

              <View style={styles.sigFieldBlock}>
                <SettingsSegmentedRow<SignatureEditorMode>
                  label={t("settings:mobile.signaturesBodyLabel", {
                    defaultValue: "Content",
                  })}
                  value={sigMode}
                  options={[
                    {
                      value: "visual",
                      label: t("settings:mobile.signaturesModeText", {
                        defaultValue: "Plain text",
                      }),
                    },
                    {
                      value: "source",
                      label: t("settings:mobile.signaturesModeHtml", {
                        defaultValue: "HTML source",
                      }),
                    },
                  ]}
                  onChange={handleSwitchSigEditorMode}
                />
                {sigMode === "source" ? (
                  <Text
                    style={[styles.sigModeHint, { color: palette.textSubtle }]}
                  >
                    {t("settings:mobile.signaturesSourceHint", {
                      defaultValue:
                        "Editing raw HTML preserves custom styles, links, and inline images.",
                    })}
                  </Text>
                ) : null}
                <View
                  style={[
                    styles.sigTextareaWrap,
                    { backgroundColor: palette.surfaceMuted },
                  ]}
                >
                  <TextInput
                    value={sigContent}
                    onChangeText={(val) => {
                      setSigContent(val);
                      if (sigError) setSigError(null);
                    }}
                    placeholder={
                      sigMode === "source"
                        ? "<p>Best regards,<br>Your Name</p>"
                        : t("settings:mobile.signaturesBodyPlaceholder", {
                            defaultValue: "Best regards,\nYour Name",
                          })
                    }
                    placeholderTextColor={palette.textSubtle}
                    multiline
                    textAlignVertical="top"
                    autoCapitalize={sigMode === "source" ? "none" : "sentences"}
                    autoCorrect={sigMode !== "source"}
                    style={[
                      styles.sigTextarea,
                      sigMode === "source" ? styles.sigMonoText : undefined,
                      { color: palette.text },
                    ]}
                  />
                </View>
              </View>

              <View
                style={[
                  styles.sigDefaultCard,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                <SettingsSwitchRow
                  label={t("settings:mobile.signaturesSetAsDefault", {
                    defaultValue: "Default for new messages",
                  })}
                  value={sigSetDefault}
                  onValueChange={setSigSetDefault}
                />
              </View>

              {sigError ? (
                <View
                  style={[
                    styles.noticeBox,
                    { backgroundColor: palette.destructiveBg },
                  ]}
                >
                  <Ionicons
                    name="alert-circle"
                    size={17}
                    color={palette.destructive}
                  />
                  <Text
                    style={[styles.errorText, { color: palette.destructive }]}
                  >
                    {sigError}
                  </Text>
                </View>
              ) : null}

              <View style={styles.sigSheetActions}>
                {editingSignature ? (
                  <GlassButton
                    destructive
                    disabled={sigSaving || sigDeleting}
                    onPress={handleDeleteSignature}
                    label={t("common:delete", { defaultValue: "Delete" })}
                    accessibilityLabel={t("common:delete", {
                      defaultValue: "Delete",
                    })}
                    style={styles.sigDeleteBtn}
                  />
                ) : null}
                <GlassButton
                  variant="primary"
                  disabled={sigSaving || sigDeleting}
                  onPress={() => void handleSaveSignature()}
                  label={
                    sigSaving
                      ? t("common:saving", { defaultValue: "Saving…" })
                      : t("common:save", { defaultValue: "Save" })
                  }
                  accessibilityLabel={t("common:save", {
                    defaultValue: "Save",
                  })}
                  style={styles.sigSaveBtn}
                />
              </View>
          </ScrollView>
        )}
      </BottomSheetModal>
    </KeyboardAvoidingView>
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
  proxyFields: {
    paddingTop: 4,
    gap: 2,
  },
  inlineEnd: {
    alignItems: "flex-end",
    paddingHorizontal: 8,
  },
  noticeBox: {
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
  noticeHeader: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    marginBottom: 4,
  },
  noticeTitle: {
    fontSize: 14.5,
    fontWeight: "600",
  },
  noticeLine: {
    fontSize: 13,
    lineHeight: 19,
  },
  actionRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  actionBtnFlex: {
    flex: 1,
  },
  actionBtnPrimary: {
    flex: 1.2,
  },
  cacheRow: {
    minHeight: 50,
    paddingHorizontal: 12,
    paddingVertical: 8,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
  },
  cacheLabel: {
    fontSize: 15.5,
    fontWeight: "500",
    flex: 1,
  },
  trustedAddRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  trustedInputWrap: {
    flex: 1,
    height: 38,
    borderRadius: 12,
    paddingHorizontal: 12,
    justifyContent: "center",
  },
  trustedInput: {
    fontSize: 15,
    paddingVertical: 0,
  },
  trustedError: {
    fontSize: 12.5,
    paddingTop: 4,
    paddingHorizontal: 2,
  },
  trustedEmpty: {
    fontSize: 13,
    paddingTop: 8,
    paddingHorizontal: 2,
  },
  trustedList: {
    gap: 6,
    paddingTop: 8,
  },
  trustedRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
    paddingLeft: 12,
    paddingRight: 4,
    paddingVertical: 5,
    borderRadius: 12,
  },
  trustedLeft: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    flex: 1,
    minWidth: 0,
  },
  trustedText: {
    fontSize: 14,
    fontWeight: "500",
    flexShrink: 1,
  },
  domainBadge: {
    paddingHorizontal: 7,
    paddingVertical: 2,
    borderRadius: 6,
  },
  domainBadgeText: {
    fontSize: 11,
    fontWeight: "600",
  },
  aboutHero: {
    borderRadius: 18,
    paddingHorizontal: 16,
    paddingTop: 24,
    paddingBottom: 16,
    alignItems: "center",
    gap: 8,
  },
  aboutMarkBadge: {
    width: 64,
    height: 64,
    borderRadius: 18,
    alignItems: "center",
    justifyContent: "center",
    marginBottom: 2,
  },
  aboutMarkImage: {
    width: 36,
    height: 36,
  },
  aboutBrandRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 8,
  },
  aboutWordmarkImage: {
    width: 72,
    height: 23,
  },
  aboutEditionBadge: {
    paddingHorizontal: 7,
    paddingVertical: 2,
    borderRadius: 6,
  },
  aboutEditionText: {
    fontSize: 12,
    fontWeight: "600",
    letterSpacing: 0.1,
  },
  versionPill: {
    paddingHorizontal: 10,
    paddingVertical: 3,
    borderRadius: 999,
    marginBottom: 8,
  },
  versionPillText: {
    fontSize: 12.5,
    fontWeight: "600",
    fontVariant: ["tabular-nums"],
  },
  aboutMetaTray: {
    width: "100%",
    borderRadius: 14,
    paddingHorizontal: 14,
    paddingVertical: 10,
    gap: 8,
  },
  infoRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
  },
  infoLabel: {
    fontSize: 13.5,
  },
  infoValue: {
    fontSize: 13.5,
    fontWeight: "600",
    fontVariant: ["tabular-nums"],
  },
  linkRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingHorizontal: 12,
    paddingVertical: 11,
    borderRadius: 12,
  },
  linkIconBadge: {
    width: 32,
    height: 32,
    borderRadius: 9,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  linkTitle: {
    fontSize: 15,
    fontWeight: "500",
  },
  linkSubtitle: {
    fontSize: 12.5,
    marginTop: 1,
  },
  flex1: {
    flex: 1,
    minWidth: 0,
  },
  sigLoadingRow: {
    paddingVertical: 18,
    alignItems: "center",
    justifyContent: "center",
  },
  sigRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 12,
    paddingVertical: 11,
    borderRadius: 12,
  },
  sigTitleRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  sigName: {
    fontSize: 15.5,
    fontWeight: "600",
    flexShrink: 1,
  },
  sigBadge: {
    paddingHorizontal: 7,
    paddingVertical: 2,
    borderRadius: 6,
  },
  sigBadgeText: {
    fontSize: 11,
    fontWeight: "600",
  },
  sigPreview: {
    fontSize: 12.5,
    marginTop: 2,
  },
  sigAddRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 12,
    paddingVertical: 12,
    borderRadius: 12,
  },
  sigAddText: {
    fontSize: 15,
    fontWeight: "600",
  },
  sigSheetContent: {
    paddingHorizontal: 16,
    paddingBottom: 14,
    gap: 14,
  },
  sigFieldBlock: {
    gap: 6,
  },
  sigFieldLabel: {
    fontSize: 13,
    fontWeight: "600",
    paddingHorizontal: 4,
  },
  sigInputWrap: {
    borderRadius: 12,
    paddingHorizontal: 12,
    height: 44,
    justifyContent: "center",
  },
  sigNameInput: {
    fontSize: 15.5,
    paddingVertical: 0,
  },
  sigModeHint: {
    fontSize: 12,
    lineHeight: 17,
    paddingHorizontal: 4,
  },
  sigTextareaWrap: {
    borderRadius: 14,
    paddingHorizontal: 12,
    paddingVertical: 10,
  },
  sigTextarea: {
    minHeight: 120,
    maxHeight: 220,
    fontSize: 15,
    lineHeight: 21,
    paddingVertical: 0,
  },
  sigMonoText: {
    fontFamily: Platform.OS === "ios" ? "Menlo" : "monospace",
    fontSize: 13,
    lineHeight: 19,
  },
  sigDefaultCard: {
    borderRadius: 14,
    padding: 4,
  },
  sigSheetActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingTop: 4,
  },
  sigDeleteBtn: {
    flex: 1,
  },
  sigSaveBtn: {
    flex: 1.4,
  },
});
