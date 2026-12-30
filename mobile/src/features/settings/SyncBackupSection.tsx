import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import * as DocumentPicker from "expo-document-picker";
import { useTranslation } from "react-i18next";

import type {
  CertificateDetails,
  E2eeBackendKind,
  E2eeConnectionTestResult,
  E2eeMergePreview,
  E2eeMergeStrategy,
  E2eeSyncCategories,
  E2eeSyncStatus,
  ProxyKind,
  SecretUpdate,
  ServiceRoute,
} from "@mailx/generated/accounts";

import { AnimatedCollapsible } from "@/components/AnimatedCollapsible";
import { BottomSheetModal } from "@/components/BottomSheetModal";
import { GlassButton } from "@/components/glass/GlassPrimitives";
import {
  FormTextFieldRow,
  SettingsGroup,
  SettingsPickerSheet,
  SettingsSegmentedRow,
  SettingsSwitchRow,
  SettingsValueRow,
  type SettingsPickerOption,
} from "@/components/settings/SettingsPrimitives";
import { isMobileOAuthProviderId } from "@/features/accounts/oauth-helpers";
import { parseProxyPort } from "@/features/settings/settings-helpers";
import { formatBytes } from "@/lib/date-groups";
import {
  activeBackendEndpointUrl,
  backendSummaryToKeepInput,
  backendUsesHttpUrl,
  buildBackendConfigInput,
  createBackendFormFromSummary,
  defaultManagedSyncUrl,
  formatBackendShortSummary,
  formatRecoveryKeyDocument,
  isOfficialManagedSyncUrl,
  isSameCredentialScope,
  normalizeRecoveryKeyInput,
  parseRecoveryKeyWords,
  type MobileSyncBackendForm,
} from "@/lib/e2ee-sync-helpers";
import { formatMobileError } from "@/lib/errors";
import { mobileClient } from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

type SyncRouteMode = "inherit" | "direct" | "proxy";
type BackupUnlockMode = "passphrase" | "recoveryKey";

interface PickedBackupFile {
  path: string;
  name: string;
  size: number | null;
}

const BACKEND_KINDS: E2eeBackendKind[] = [
  "webdav",
  "s3",
  "githubGist",
  "gitee",
  "gitea",
  "gitlab",
  "cnb",
];

function formatSyncTimestamp(iso: string | null): string {
  if (!iso) return "";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function SyncBackupSection() {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const queryClient = useQueryClient();
  const { ready, accounts, showToast } = useMailxApp();

  const statusQuery = useQuery({
    queryKey: ["e2eeSync"],
    queryFn: () => mobileClient.e2eeSyncStatus(),
    enabled: ready,
  });

  const status = statusQuery.data;

  // Backend & route editor state
  const [backendEditorOpen, setBackendEditorOpen] = useState(false);
  const [backendKindPickerOpen, setBackendKindPickerOpen] = useState(false);
  const formDirtyRef = useRef(false);
  const reopenBackendEditorRef = useRef(false);
  const [form, setForm] = useState<MobileSyncBackendForm>(() =>
    createBackendFormFromSummary(null),
  );
  const [showSecret, setShowSecret] = useState(false);
  const [routeMode, setRouteMode] = useState<SyncRouteMode>("inherit");
  const [proxyKind, setProxyKind] = useState<ProxyKind>("socks5");
  const [proxyHost, setProxyHost] = useState("");
  const [proxyPort, setProxyPort] = useState("1080");
  const [proxyUsername, setProxyUsername] = useState("");
  const [proxyPassword, setProxyPassword] = useState("");
  const [proxyPasswordDirty, setProxyPasswordDirty] = useState(false);
  const [configError, setConfigError] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] =
    useState<E2eeConnectionTestResult | null>(null);
  const [savingConfig, setSavingConfig] = useState(false);
  const [runningSync, setRunningSync] = useState(false);
  const [busyAction, setBusyAction] = useState(false);

  // Unlock / First-time merge sheet state
  const [unlockSheetOpen, setUnlockSheetOpen] = useState(false);
  const [unlockPassphrase, setUnlockPassphrase] = useState("");
  const [unlockPassphraseConfirm, setUnlockPassphraseConfirm] = useState("");
  const [showUnlockPassphrase, setShowUnlockPassphrase] = useState(false);
  const [unlockBusy, setUnlockBusy] = useState(false);
  const [unlockError, setUnlockError] = useState<string | null>(null);
  const [mergePreview, setMergePreview] = useState<E2eeMergePreview | null>(
    null,
  );
  const [mergeStrategy, setMergeStrategy] =
    useState<E2eeMergeStrategy>("merge");

  // Recovery key view sheet
  const [recoveryViewOpen, setRecoveryViewOpen] = useState(false);
  const [recoveryAuthPassphrase, setRecoveryAuthPassphrase] = useState("");
  const [recoveryWords, setRecoveryWords] = useState<string[] | null>(null);
  const [recoveryFromNewVault, setRecoveryFromNewVault] = useState(false);
  const [recoveryBusy, setRecoveryBusy] = useState(false);
  const [recoveryError, setRecoveryError] = useState<string | null>(null);

  // Change passphrase sheet
  const [changePassOpen, setChangePassOpen] = useState(false);
  const [currentPassInput, setCurrentPassInput] = useState("");
  const [newPassInput, setNewPassInput] = useState("");
  const [newPassConfirmInput, setNewPassConfirmInput] = useState("");
  const [changePassBusy, setChangePassBusy] = useState(false);
  const [changePassError, setChangePassError] = useState<string | null>(null);

  // Reset passphrase with recovery key sheet
  const [resetPassOpen, setResetPassOpen] = useState(false);
  const [resetRecoveryInput, setResetRecoveryInput] = useState("");
  const [resetNewPassInput, setResetNewPassInput] = useState("");
  const [resetNewPassConfirm, setResetNewPassConfirm] = useState("");
  const [resetPassBusy, setResetPassBusy] = useState(false);
  const [resetPassError, setResetPassError] = useState<string | null>(null);

  // Offline .mailxbak export sheet
  const [backupExportOpen, setBackupExportOpen] = useState(false);
  const [backupExportPass, setBackupExportPass] = useState("");
  const [backupExportPassConfirm, setBackupExportPassConfirm] = useState("");
  const [backupExportSecrets, setBackupExportSecrets] = useState(false);
  const [backupExportBusy, setBackupExportBusy] = useState(false);
  const [backupExportError, setBackupExportError] = useState<string | null>(
    null,
  );

  // Offline .mailxbak import sheet
  const [pickedBackup, setPickedBackup] = useState<PickedBackupFile | null>(
    null,
  );
  const [backupUnlockMode, setBackupUnlockMode] =
    useState<BackupUnlockMode>("passphrase");
  const [backupImportPass, setBackupImportPass] = useState("");
  const [backupImportRecovery, setBackupImportRecovery] = useState("");
  const [backupPreview, setBackupPreview] = useState<E2eeMergePreview | null>(
    null,
  );
  const [backupImportStrategy, setBackupImportStrategy] =
    useState<E2eeMergeStrategy>("merge");
  const [backupImportBusy, setBackupImportBusy] = useState(false);
  const [backupImportError, setBackupImportError] = useState<string | null>(
    null,
  );

  const hydrateFromStatus = useCallback((next: E2eeSyncStatus) => {
    setForm(createBackendFormFromSummary(next.backend));
    if (next.route.kind === "proxy") {
      setRouteMode("proxy");
      setProxyKind(next.route.proxyKind);
      setProxyHost(next.route.host);
      setProxyPort(String(next.route.port));
      setProxyUsername(next.route.username);
    } else if (next.route.kind === "direct") {
      setRouteMode("direct");
      setProxyKind("socks5");
      setProxyHost("");
      setProxyPort("1080");
      setProxyUsername("");
    } else {
      setRouteMode("inherit");
      setProxyKind("socks5");
      setProxyHost("");
      setProxyPort("1080");
      setProxyUsername("");
    }
    setProxyPassword("");
    setProxyPasswordDirty(false);
    formDirtyRef.current = false;
  }, []);

  useEffect(() => {
    if (!status) return;
    if (!backendEditorOpen && !formDirtyRef.current) {
      hydrateFromStatus(status);
    }
  }, [backendEditorOpen, hydrateFromStatus, status]);

  const patchForm = useCallback(
    (updater: (prev: MobileSyncBackendForm) => MobileSyncBackendForm) => {
      formDirtyRef.current = true;
      setTestResult(null);
      setConfigError(null);
      setForm(updater);
    },
    [],
  );

  const markRouteEdited = useCallback(() => {
    formDirtyRef.current = true;
    setTestResult(null);
    setConfigError(null);
  }, []);

  const invalidateAllSyncedCaches = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ["e2eeSync"] });
    void queryClient.invalidateQueries({ queryKey: ["accounts"] });
    void queryClient.invalidateQueries({ queryKey: ["folders"] });
    void queryClient.invalidateQueries({ queryKey: ["emails"] });
    void queryClient.invalidateQueries({ queryKey: ["tags"] });
    void queryClient.invalidateQueries({ queryKey: ["signatures"] });
    void queryClient.invalidateQueries({ queryKey: ["identities"] });
    void queryClient.invalidateQueries({ queryKey: ["settings"] });
    void queryClient.invalidateQueries({ queryKey: ["emailDetail"] });
    void queryClient.invalidateQueries({ queryKey: ["conversation"] });
    void queryClient.invalidateQueries({ queryKey: ["networkProxyPassword"] });
  }, [queryClient]);

  const backendLabel = useCallback(
    (kind: E2eeBackendKind): string => {
      switch (kind) {
        case "webdav":
          return "WebDAV";
        case "s3":
          return t("settings:mobile.e2ee.backendS3", {
            defaultValue: "S3-compatible storage",
          });
        case "githubGist":
          return "GitHub Gist";
        case "gitee":
          return t("settings:mobile.e2ee.backendGitee", {
            defaultValue: "Gitee Gist",
          });
        case "gitea":
          return "Gitea / Forgejo";
        case "gitlab":
          return "GitLab";
        case "cnb":
          return "CNB";
      }
    },
    [t],
  );

  const backendOptions = useMemo<SettingsPickerOption<E2eeBackendKind>[]>(
    () =>
      BACKEND_KINDS.map((kind) => ({
        value: kind,
        label: backendLabel(kind),
        description:
          kind === "webdav"
            ? t("settings:mobile.e2ee.backendWebdavDesc", {
                defaultValue: "Nextcloud, Jianguoyun, Synology, OpenList",
              })
            : kind === "s3"
              ? t("settings:mobile.e2ee.backendS3Desc", {
                  defaultValue: "Cloudflare R2, AWS S3, MinIO, OSS",
                })
              : kind === "githubGist" || kind === "gitee"
                ? t("settings:mobile.e2ee.backendGistDesc", {
                    defaultValue: "Private gist storing encrypted config",
                  })
                : t("settings:mobile.e2ee.backendGitDesc", {
                    defaultValue: "Private Git repository file",
                  }),
        icon:
          kind === "webdav"
            ? "folder-open-outline"
            : kind === "s3"
              ? "server-outline"
              : kind === "githubGist"
                ? "logo-github"
                : "git-branch-outline",
        iconColor: palette.primary,
      })),
    [backendLabel, palette.primary, t],
  );

  const buildRoutePayload = (): {
    route: ServiceRoute;
    routePassword: SecretUpdate;
  } | null => {
    if (routeMode === "inherit") {
      return { route: { kind: "inherit" }, routePassword: { action: "keep" } };
    }
    if (routeMode === "direct") {
      return { route: { kind: "direct" }, routePassword: { action: "keep" } };
    }
    const host = proxyHost.trim();
    const port = parseProxyPort(proxyPort);
    if (!host || port === null) {
      setConfigError(
        t("settings:mobile.networkInvalidHostPort", {
          defaultValue: "Enter a valid proxy host and port (1–65535).",
        }),
      );
      return null;
    }
    return {
      route: {
        kind: "proxy",
        proxyKind,
        host,
        port,
        username: proxyUsername.trim(),
      },
      routePassword: proxyPasswordDirty
        ? { action: "replace", value: proxyPassword }
        : { action: "keep" },
    };
  };

  const hasStoredBackendCred = isSameCredentialScope(
    status?.backend ?? null,
    form,
  );
  const hasStoredProxyCred = Boolean(
    status?.route.kind === "proxy" &&
      status.routePasswordConfigured &&
      routeMode === "proxy" &&
      status.route.proxyKind === proxyKind &&
      status.route.host.trim() === proxyHost.trim() &&
      String(status.route.port) === proxyPort.trim() &&
      status.route.username.trim() === proxyUsername.trim(),
  );

  const buildValidatedConfig = () => {
    setConfigError(null);
    const backendRes = buildBackendConfigInput(form, hasStoredBackendCred);
    if (!backendRes.ok) {
      setConfigError(
        t(`settings:mobile.e2ee.validation.${backendRes.errorKey}`, {
          defaultValue: "Please check required storage backend fields.",
        }),
      );
      return null;
    }
    const routeRes = buildRoutePayload();
    if (!routeRes) return null;
    return {
      backend: backendRes.input,
      route: routeRes.route,
      routePassword: routeRes.routePassword,
    };
  };

  const handleConfirmCertificatePin = (cert: CertificateDetails) => {
    Alert.alert(
      t("settings:mobile.e2ee.trustCertTitle", {
        defaultValue: "Trust this server certificate? (High risk)",
      }),
      `${t("settings:mobile.e2ee.trustCertBody", {
        defaultValue:
          "Only this exact certificate fingerprint will be trusted for your sync backend:",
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
            patchForm((prev) => ({
              ...prev,
              allowInsecureHttp: false,
              trustedCert: cert.sha256.toLowerCase(),
            }));
          },
        },
      ],
    );
  };

  const handleTestConnection = async () => {
    if (testing) return;
    const built = buildValidatedConfig();
    if (!built) return;
    setTesting(true);
    setTestResult(null);
    try {
      const result = await mobileClient.e2eeSyncTestConnection(built);
      setTestResult(result);
    } catch (error: unknown) {
      setConfigError(formatMobileError(error, t));
    } finally {
      setTesting(false);
    }
  };

  const openUnlockSheet = () => {
    setUnlockPassphrase("");
    setUnlockPassphraseConfirm("");
    setShowUnlockPassphrase(false);
    setUnlockError(null);
    setMergePreview(null);
    setMergeStrategy("merge");
    setUnlockSheetOpen(true);
  };

  const handleSaveBackendConfig = async (
    sheetCloseThen?: (afterClose?: () => void) => void,
  ) => {
    if (savingConfig || !status) return;
    const built = buildValidatedConfig();
    if (!built) return;
    setSavingConfig(true);
    try {
      const next = await mobileClient.e2eeSyncSaveConfig({
        backend: built.backend,
        categories: status.categories,
        autoSync: status.autoSync,
        route: built.route,
        routePassword: built.routePassword,
      });
      queryClient.setQueryData(["e2eeSync"], next);
      hydrateFromStatus(next);
      showToast(
        t("settings:mobile.e2ee.configSaved", {
          defaultValue: "Sync storage saved",
        }),
      );
      if (sheetCloseThen) {
        sheetCloseThen(() => {
          if (next.phase === "locked") {
            openUnlockSheet();
          }
        });
      } else {
        setBackendEditorOpen(false);
        if (next.phase === "locked") {
          openUnlockSheet();
        }
      }
    } catch (error: unknown) {
      setConfigError(formatMobileError(error, t));
    } finally {
      setSavingConfig(false);
    }
  };

  const persistCurrentSettingsPatch = async (patch: {
    autoSync?: boolean;
    categories?: Partial<E2eeSyncCategories>;
  }) => {
    if (busyAction) return;
    const latest =
      queryClient.getQueryData<E2eeSyncStatus>(["e2eeSync"]) ?? status;
    if (!latest) return;
    const backendInput = latest.backend
      ? backendSummaryToKeepInput(latest.backend)
      : null;
    setBusyAction(true);
    try {
      const next = await mobileClient.e2eeSyncSaveConfig({
        backend: backendInput,
        categories: patch.categories
          ? { ...latest.categories, ...patch.categories }
          : latest.categories,
        autoSync: patch.autoSync ?? latest.autoSync,
        route: latest.route,
        routePassword: { action: "keep" },
      });
      queryClient.setQueryData(["e2eeSync"], next);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    } finally {
      setBusyAction(false);
    }
  };

  const handleToggleCategory = (
    key: keyof E2eeSyncCategories,
    nextValue: boolean,
  ) => {
    if (!status || busyAction) return;
    if (key === "secrets" && nextValue) {
      Alert.alert(
        t("settings:mobile.e2ee.secretsEnableTitle", {
          defaultValue: "Sync passwords & API keys?",
        }),
        t("settings:mobile.e2ee.secretsEnableBody", {
          defaultValue:
            "Mail passwords and API keys will be end-to-end encrypted with your Sync Passphrase before upload. OAuth tokens are never synced.",
        }),
        [
          {
            text: t("common:cancel", { defaultValue: "Cancel" }),
            style: "cancel",
          },
          {
            text: t("settings:mobile.e2ee.secretsEnableConfirm", {
              defaultValue: "Enable",
            }),
            onPress: () =>
              void persistCurrentSettingsPatch({
                categories: { secrets: true },
              }),
          },
        ],
      );
      return;
    }
    void persistCurrentSettingsPatch({
      categories: { [key]: nextValue },
    });
  };

  const isCreatingNewVaultHint = Boolean(
    testResult?.reachable && !testResult.remoteVaultExists,
  );

  const handleSubmitUnlock = async (
    confirmMerge: E2eeMergeStrategy | null,
    sheetCloseThen?: (afterClose?: () => void) => void,
  ) => {
    if (unlockBusy) return;
    if (!unlockPassphrase) {
      setUnlockError(
        t("settings:mobile.e2ee.passphraseRequired", {
          defaultValue: "Please enter your sync passphrase.",
        }),
      );
      return;
    }
    if (
      confirmMerge === null &&
      isCreatingNewVaultHint &&
      unlockPassphrase !== unlockPassphraseConfirm
    ) {
      setUnlockError(
        t("settings:mobile.e2ee.passphraseMismatch", {
          defaultValue: "Passphrases do not match.",
        }),
      );
      return;
    }
    setUnlockError(null);
    setUnlockBusy(true);
    try {
      const outcome = await mobileClient.e2eeSyncSetupOrUnlock({
        passphrase: unlockPassphrase,
        confirmMerge,
      });
      if (outcome.state === "needsMergeConfirmation") {
        setMergePreview(outcome.preview);
        setMergeStrategy("merge");
        return;
      }
      queryClient.setQueryData(["e2eeSync"], outcome.status);
      invalidateAllSyncedCaches();
      setUnlockPassphrase("");
      setUnlockPassphraseConfirm("");
      setMergePreview(null);
      const presentFollowUp = () => {
        if (outcome.createdNewVault && outcome.recoveryKey) {
          setRecoveryWords(outcome.recoveryKey.words);
          setRecoveryFromNewVault(true);
          setRecoveryError(null);
          setRecoveryViewOpen(true);
        } else {
          showToast(
            t("settings:mobile.e2ee.unlockedToast", {
              defaultValue: "Sync unlocked and up to date",
            }),
          );
        }
      };
      if (sheetCloseThen) {
        sheetCloseThen(presentFollowUp);
      } else {
        setUnlockSheetOpen(false);
        presentFollowUp();
      }
    } catch (error: unknown) {
      setUnlockError(formatMobileError(error, t));
    } finally {
      setUnlockBusy(false);
    }
  };

  const handleRunSyncNow = async () => {
    if (runningSync) return;
    setRunningSync(true);
    try {
      const next = await mobileClient.e2eeSyncRunNow();
      queryClient.setQueryData(["e2eeSync"], next);
      invalidateAllSyncedCaches();
      showToast(
        t("settings:mobile.e2ee.syncCompleted", {
          defaultValue: "Sync completed",
        }),
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    } finally {
      setRunningSync(false);
    }
  };

  const handleRestoreFromRemote = () => {
    if (busyAction) return;
    Alert.alert(
      t("settings:mobile.e2ee.restoreRemoteTitle", {
        defaultValue: "Restore from remote vault?",
      }),
      t("settings:mobile.e2ee.restoreRemoteBody", {
        defaultValue:
          "Pulls the latest encrypted snapshot from your cloud storage and reconciles local configuration.",
      }),
      [
        { text: t("common:cancel", { defaultValue: "Cancel" }), style: "cancel" },
        {
          text: t("settings:mobile.e2ee.restoreRemoteAction", {
            defaultValue: "Restore",
          }),
          onPress: () => {
            setBusyAction(true);
            void mobileClient
              .e2eeSyncRestoreFromRemote()
              .then((next) => {
                queryClient.setQueryData(["e2eeSync"], next);
                invalidateAllSyncedCaches();
                showToast(
                  t("settings:mobile.e2ee.restoreCompleted", {
                    defaultValue: "Restored from remote vault",
                  }),
                );
              })
              .catch((error: unknown) => showToast(formatMobileError(error, t)))
              .finally(() => setBusyAction(false));
          },
        },
      ],
    );
  };

  const handleLock = async () => {
    if (busyAction) return;
    setBusyAction(true);
    try {
      const next = await mobileClient.e2eeSyncLock();
      queryClient.setQueryData(["e2eeSync"], next);
      showToast(
        t("settings:mobile.e2ee.lockedToast", {
          defaultValue: "Sync locked on this device",
        }),
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    } finally {
      setBusyAction(false);
    }
  };

  const handleDisconnect = () => {
    if (busyAction) return;
    Alert.alert(
      t("settings:mobile.e2ee.disconnectTitle", {
        defaultValue: "Disconnect sync storage?",
      }),
      t("settings:mobile.e2ee.disconnectBody", {
        defaultValue:
          "Removes cloud sync settings and cached key from this device. Your local mail and remote cloud file will not be deleted.",
      }),
      [
        { text: t("common:cancel", { defaultValue: "Cancel" }), style: "cancel" },
        {
          text: t("settings:mobile.e2ee.disconnectAction", {
            defaultValue: "Disconnect",
          }),
          style: "destructive",
          onPress: () => {
            setBusyAction(true);
            void mobileClient
              .e2eeSyncDisconnect()
              .then((next) => {
                queryClient.setQueryData(["e2eeSync"], next);
                hydrateFromStatus(next);
                setTestResult(null);
                setConfigError(null);
                showToast(
                  t("settings:mobile.e2ee.disconnectedToast", {
                    defaultValue: "Sync disconnected",
                  }),
                );
              })
              .catch((error: unknown) => showToast(formatMobileError(error, t)))
              .finally(() => setBusyAction(false));
          },
        },
      ],
    );
  };

  const handleClearRemoteSecrets = () => {
    if (busyAction) return;
    Alert.alert(
      t("settings:mobile.e2ee.clearSecretsTitle", {
        defaultValue: "Clear synced credentials on remote?",
      }),
      t("settings:mobile.e2ee.clearSecretsBody", {
        defaultValue:
          "Writes deletion tombstones for synced passwords and API keys in your cloud vault. Local passwords on this device are kept.",
      }),
      [
        { text: t("common:cancel", { defaultValue: "Cancel" }), style: "cancel" },
        {
          text: t("common:delete", { defaultValue: "Remove" }),
          style: "destructive",
          onPress: () => {
            setBusyAction(true);
            void mobileClient
              .e2eeSyncClearRemoteSecrets()
              .then((next) => {
                queryClient.setQueryData(["e2eeSync"], next);
                showToast(
                  t("settings:mobile.e2ee.clearSecretsDone", {
                    defaultValue: "Remote credentials cleared",
                  }),
                );
              })
              .catch((error: unknown) => showToast(formatMobileError(error, t)))
              .finally(() => setBusyAction(false));
          },
        },
      ],
    );
  };

  const handleFetchRecoveryKey = async () => {
    if (recoveryBusy) return;
    if (!recoveryAuthPassphrase) {
      setRecoveryError(
        t("settings:mobile.e2ee.passphraseRequired", {
          defaultValue: "Please enter your sync passphrase.",
        }),
      );
      return;
    }
    setRecoveryError(null);
    setRecoveryBusy(true);
    try {
      const res = await mobileClient.e2eeSyncRecoveryKey({
        passphrase: recoveryAuthPassphrase,
      });
      setRecoveryWords(res.words);
      setRecoveryAuthPassphrase("");
    } catch (error: unknown) {
      setRecoveryError(formatMobileError(error, t));
    } finally {
      setRecoveryBusy(false);
    }
  };

  const handleChangePassphrase = async () => {
    if (changePassBusy) return;
    if (!newPassInput) {
      setChangePassError(
        t("settings:mobile.e2ee.passphraseRequired", {
          defaultValue: "Please enter a new passphrase.",
        }),
      );
      return;
    }
    if (newPassInput !== newPassConfirmInput) {
      setChangePassError(
        t("settings:mobile.e2ee.passphraseMismatch", {
          defaultValue: "Passphrases do not match.",
        }),
      );
      return;
    }
    setChangePassError(null);
    setChangePassBusy(true);
    try {
      const next = await mobileClient.e2eeSyncChangePassphrase({
        ...(currentPassInput ? { currentPassphrase: currentPassInput } : {}),
        newPassphrase: newPassInput,
      });
      queryClient.setQueryData(["e2eeSync"], next);
      setChangePassOpen(false);
      setCurrentPassInput("");
      setNewPassInput("");
      setNewPassConfirmInput("");
      showToast(
        t("settings:mobile.e2ee.passphraseChanged", {
          defaultValue: "Sync passphrase updated",
        }),
      );
    } catch (error: unknown) {
      setChangePassError(formatMobileError(error, t));
    } finally {
      setChangePassBusy(false);
    }
  };

  const handleResetPassphrase = async () => {
    if (resetPassBusy) return;
    const normalized = normalizeRecoveryKeyInput(resetRecoveryInput);
    if (parseRecoveryKeyWords(normalized).length !== 24) {
      setResetPassError(
        t("settings:mobile.e2ee.recoveryKeyWordCountError", {
          defaultValue: "Enter all 24 English words of your recovery key.",
        }),
      );
      return;
    }
    if (!resetNewPassInput) {
      setResetPassError(
        t("settings:mobile.e2ee.passphraseRequired", {
          defaultValue: "Please enter a new passphrase.",
        }),
      );
      return;
    }
    if (resetNewPassInput !== resetNewPassConfirm) {
      setResetPassError(
        t("settings:mobile.e2ee.passphraseMismatch", {
          defaultValue: "Passphrases do not match.",
        }),
      );
      return;
    }
    setResetPassError(null);
    setResetPassBusy(true);
    try {
      const next = await mobileClient.e2eeSyncResetPassphrase({
        recoveryKey: normalized,
        newPassphrase: resetNewPassInput,
      });
      queryClient.setQueryData(["e2eeSync"], next);
      invalidateAllSyncedCaches();
      setResetPassOpen(false);
      setResetRecoveryInput("");
      setResetNewPassInput("");
      setResetNewPassConfirm("");
      showToast(
        t("settings:mobile.e2ee.passphraseResetDone", {
          defaultValue: "Passphrase reset and sync unlocked",
        }),
      );
    } catch (error: unknown) {
      void queryClient.invalidateQueries({ queryKey: ["e2eeSync"] });
      setResetPassError(formatMobileError(error, t));
    } finally {
      setResetPassBusy(false);
    }
  };

  const handleExportBackup = async (
    sheetCloseThen?: (afterClose?: () => void) => void,
  ) => {
    if (backupExportBusy) return;
    if (!backupExportPass) {
      setBackupExportError(
        t("settings:mobile.e2ee.passphraseRequired", {
          defaultValue: "Please enter a backup passphrase.",
        }),
      );
      return;
    }
    if (backupExportPass !== backupExportPassConfirm) {
      setBackupExportError(
        t("settings:mobile.e2ee.passphraseMismatch", {
          defaultValue: "Passphrases do not match.",
        }),
      );
      return;
    }
    setBackupExportError(null);
    setBackupExportBusy(true);
    try {
      const exported = await mobileClient.e2eeBackupExportToCache({
        passphrase: backupExportPass,
        includeSecrets: backupExportSecrets,
      });
      setBackupExportPass("");
      setBackupExportPassConfirm("");
      const triggerShare = () => {
        void mobileClient
          .shareFile(exported.path)
          .then((shared) => {
            if (shared) {
              showToast(
                t("settings:mobile.e2ee.backupExportReady", {
                  name: exported.fileName,
                  defaultValue: `Backup ready: ${exported.fileName}`,
                }),
              );
            } else {
              showToast(
                t("settings:mobile.e2ee.backupShareUnavailable", {
                  defaultValue:
                    "Unable to open the system share sheet. Please try again.",
                }),
              );
            }
          })
          .catch((error: unknown) => {
            showToast(formatMobileError(error, t));
          });
      };
      if (sheetCloseThen) {
        sheetCloseThen(triggerShare);
      } else {
        setBackupExportOpen(false);
        triggerShare();
      }
    } catch (error: unknown) {
      setBackupExportError(formatMobileError(error, t));
    } finally {
      setBackupExportBusy(false);
    }
  };

  const handlePickBackupFile = async () => {
    try {
      const res = await DocumentPicker.getDocumentAsync({
        multiple: false,
        copyToCacheDirectory: true,
      });
      if (res.canceled || !res.assets?.length) return;
      const asset = res.assets[0];
      if (!asset?.uri) return;
      setPickedBackup({
        path: asset.uri,
        name: asset.name ?? "backup.mailxbak",
        size: asset.size ?? null,
      });
      setBackupUnlockMode("passphrase");
      setBackupImportPass("");
      setBackupImportRecovery("");
      setBackupPreview(null);
      setBackupImportStrategy("merge");
      setBackupImportError(null);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handlePreviewPickedBackup = async () => {
    if (!pickedBackup || backupImportBusy) return;
    const passphrase =
      backupUnlockMode === "passphrase" ? backupImportPass : undefined;
    const recoveryKey =
      backupUnlockMode === "recoveryKey"
        ? normalizeRecoveryKeyInput(backupImportRecovery)
        : undefined;
    if (backupUnlockMode === "passphrase" && !passphrase) {
      setBackupImportError(
        t("settings:mobile.e2ee.passphraseRequired", {
          defaultValue: "Please enter the backup passphrase.",
        }),
      );
      return;
    }
    if (
      backupUnlockMode === "recoveryKey" &&
      parseRecoveryKeyWords(recoveryKey ?? "").length !== 24
    ) {
      setBackupImportError(
        t("settings:mobile.e2ee.recoveryKeyWordCountError", {
          defaultValue: "Enter all 24 English words of your recovery key.",
        }),
      );
      return;
    }
    setBackupImportError(null);
    setBackupImportBusy(true);
    try {
      const preview = await mobileClient.e2eeBackupPreviewFile({
        path: pickedBackup.path,
        ...(passphrase ? { passphrase } : {}),
        ...(recoveryKey ? { recoveryKey } : {}),
      });
      setBackupPreview(preview);
    } catch (error: unknown) {
      setBackupImportError(formatMobileError(error, t));
    } finally {
      setBackupImportBusy(false);
    }
  };

  const handleImportPickedBackup = async () => {
    if (!pickedBackup || !backupPreview || backupImportBusy) return;
    const passphrase =
      backupUnlockMode === "passphrase" ? backupImportPass : undefined;
    const recoveryKey =
      backupUnlockMode === "recoveryKey"
        ? normalizeRecoveryKeyInput(backupImportRecovery)
        : undefined;
    setBackupImportError(null);
    setBackupImportBusy(true);
    try {
      const outcome = await mobileClient.e2eeBackupImportFile({
        path: pickedBackup.path,
        ...(passphrase ? { passphrase } : {}),
        ...(recoveryKey ? { recoveryKey } : {}),
        strategy: backupImportStrategy,
      });
      invalidateAllSyncedCaches();
      setPickedBackup(null);
      setBackupPreview(null);
      setBackupImportPass("");
      setBackupImportRecovery("");
      showToast(
        t("settings:mobile.e2ee.backupImportDone", {
          count: outcome.appliedRecords,
          defaultValue: `Restored ${outcome.appliedRecords} record(s)`,
        }),
      );
    } catch (error: unknown) {
      setBackupImportError(formatMobileError(error, t));
    } finally {
      setBackupImportBusy(false);
    }
  };

  if (statusQuery.isPending) {
    return (
      <View style={styles.loadingWrap}>
        <ActivityIndicator size="small" color={palette.primary} />
      </View>
    );
  }

  if (statusQuery.isError || !status) {
    return (
      <SettingsGroup cardPadding={14}>
        <View style={styles.errorBanner}>
          <Ionicons
            name="alert-circle-outline"
            size={18}
            color={palette.destructive}
          />
          <Text style={[styles.errorText, { color: palette.destructive }]}>
            {formatMobileError(statusQuery.error, t)}
          </Text>
        </View>
        <GlassButton
          compact
          onPress={() => void statusQuery.refetch()}
          label={t("common:retry", { defaultValue: "Retry" })}
          accessibilityLabel={t("common:retry", { defaultValue: "Retry" })}
        />
      </SettingsGroup>
    );
  }

  const isConfigured = status.phase !== "unconfigured";
  const isUnlocked =
    status.phase === "idle" ||
    status.phase === "debouncing" ||
    status.phase === "syncing" ||
    (status.phase === "error" && Boolean(status.vaultId));

  const phaseDotColor =
    status.phase === "idle"
      ? palette.offlineGreen
      : status.phase === "syncing"
        ? palette.primary
        : status.phase === "error"
          ? palette.destructive
          : status.phase === "locked" || status.phase === "debouncing"
            ? palette.warning
            : palette.textSubtle;

  const phaseTitle = (() => {
    switch (status.phase) {
      case "unconfigured":
        return t("settings:mobile.e2ee.statusNotConfigured", {
          defaultValue: "Not configured",
        });
      case "locked":
        return t("settings:mobile.e2ee.phaseLocked", {
          defaultValue: "Locked — enter passphrase to unlock",
        });
      case "syncing":
        return t("settings:mobile.e2ee.phaseSyncing", {
          defaultValue: "Syncing…",
        });
      case "debouncing":
        return t("settings:mobile.e2ee.phasePendingCount", {
          count: status.pendingChanges,
          defaultValue: `${status.pendingChanges} pending change(s)`,
        });
      case "error":
        return t("settings:mobile.e2ee.phaseError", {
          defaultValue: "Sync error",
        });
      default:
        return t("settings:mobile.e2ee.phaseIdle", { defaultValue: "Synced" });
    }
  })();

  const endpointUrl = activeBackendEndpointUrl(form);
  const officialHost = isOfficialManagedSyncUrl(form.kind, endpointUrl);
  const usesHttp = backendUsesHttpUrl(form.kind, endpointUrl);
  const hasDangerousOptions = Boolean(
    status.backend &&
      (status.backend.allowInsecureHttp || status.backend.trustedCertificate),
  );
  const closeLabel = t("common:close", { defaultValue: "Close" });

  const toggleSecretAccessibilityLabel = showSecret
    ? t("accounts:hidePassword", { defaultValue: "Hide password" })
    : t("accounts:showPassword", { defaultValue: "Show password" });

  const renderBackendForm = (
    sheetCloseThen?: (afterClose?: () => void) => void,
  ) => (
    <View style={styles.formStack}>
      <SettingsValueRow
        icon="cloud-outline"
        iconColor={palette.primary}
        label={t("settings:mobile.e2ee.backendKindLabel", {
          defaultValue: "Storage provider",
        })}
        valueLabel={backendLabel(form.kind)}
        onPress={() => {
          if (sheetCloseThen) {
            reopenBackendEditorRef.current = true;
            sheetCloseThen(() => setBackendKindPickerOpen(true));
          } else {
            setBackendKindPickerOpen(true);
          }
        }}
      />

      {form.kind === "webdav" ? (
        <>
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.webdavUrl", { defaultValue: "URL" })}
            value={form.webdavUrl}
            onChangeText={(webdavUrl) =>
              patchForm((prev) => ({
                ...prev,
                webdavUrl,
                allowInsecureHttp: false,
                trustedCert: "",
              }))
            }
            placeholder="https://dav.example.com/dav/"
            keyboardType="url"
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.remotePath", {
              defaultValue: "File path",
            })}
            value={form.webdavRemotePath}
            onChangeText={(webdavRemotePath) =>
              patchForm((prev) => ({ ...prev, webdavRemotePath }))
            }
            placeholder="mailx/mailx-sync.v1.json"
          />
          <FormTextFieldRow
            label={t("accounts:usernameLabel", { defaultValue: "Username" })}
            value={form.webdavUsername}
            onChangeText={(webdavUsername) =>
              patchForm((prev) => ({ ...prev, webdavUsername }))
            }
            placeholder={t("settings:mobile.proxyUsername", {
              defaultValue: "Username (optional)",
            })}
          />
          <FormTextFieldRow
            label={t("accounts:credPassword", { defaultValue: "Password" })}
            value={form.webdavPassword}
            onChangeText={(webdavPassword) =>
              patchForm((prev) => ({
                ...prev,
                webdavPassword,
                webdavPasswordDirty: hasStoredBackendCred
                  ? webdavPassword.length > 0
                  : true,
              }))
            }
            placeholder={
              form.webdavPasswordDirty && !form.webdavPassword
                ? t("settings:mobile.e2ee.passwordWillClear", {
                    defaultValue: "Saved password will be cleared on save",
                  })
                : hasStoredBackendCred
                  ? t("accounts:passwordKeepPlaceholder", {
                      defaultValue: "Leave blank to keep current",
                    })
                  : "••••••••••••"
            }
            secureTextEntry={!showSecret}
            trailing={
              <Pressable
                onPress={() => setShowSecret((v) => !v)}
                hitSlop={10}
                accessibilityRole="button"
                accessibilityLabel={toggleSecretAccessibilityLabel}
              >
                <Ionicons
                  name={showSecret ? "eye-off-outline" : "eye-outline"}
                  size={19}
                  color={palette.textMuted}
                />
              </Pressable>
            }
          />
          {hasStoredBackendCred && !(form.webdavPasswordDirty && !form.webdavPassword) ? (
            <View style={styles.clearInlineRow}>
              <GlassButton
                compact
                variant="ghost"
                destructive
                onPress={() =>
                  patchForm((prev) => ({
                    ...prev,
                    webdavPassword: "",
                    webdavPasswordDirty: true,
                  }))
                }
                label={t("settings:mobile.e2ee.clearSavedPassword", {
                  defaultValue: "Clear saved password",
                })}
                accessibilityLabel={t(
                  "settings:mobile.e2ee.clearSavedPassword",
                  { defaultValue: "Clear saved password" },
                )}
              />
            </View>
          ) : null}
        </>
      ) : null}

      {form.kind === "s3" ? (
        <>
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.s3Endpoint", {
              defaultValue: "Endpoint",
            })}
            value={form.s3Endpoint}
            onChangeText={(s3Endpoint) =>
              patchForm((prev) => ({
                ...prev,
                s3Endpoint,
                allowInsecureHttp: false,
                trustedCert: "",
              }))
            }
            placeholder="https://<account>.r2.cloudflarestorage.com"
            keyboardType="url"
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.s3Region", {
              defaultValue: "Region",
            })}
            value={form.s3Region}
            onChangeText={(s3Region) =>
              patchForm((prev) => ({ ...prev, s3Region }))
            }
            placeholder="auto / us-east-1"
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.s3Bucket", {
              defaultValue: "Bucket",
            })}
            value={form.s3Bucket}
            onChangeText={(s3Bucket) =>
              patchForm((prev) => ({ ...prev, s3Bucket }))
            }
            placeholder="mailx-sync"
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.s3Prefix", {
              defaultValue: "Prefix",
            })}
            value={form.s3Prefix}
            onChangeText={(s3Prefix) =>
              patchForm((prev) => ({ ...prev, s3Prefix }))
            }
            placeholder="mailx"
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.s3AccessKey", {
              defaultValue: "Access Key",
            })}
            value={form.s3AccessKeyId}
            onChangeText={(s3AccessKeyId) =>
              patchForm((prev) => ({ ...prev, s3AccessKeyId }))
            }
            placeholder="AKIA…"
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.s3SecretKey", {
              defaultValue: "Secret Key",
            })}
            value={form.s3SecretAccessKey}
            onChangeText={(s3SecretAccessKey) =>
              patchForm((prev) => ({
                ...prev,
                s3SecretAccessKey,
                s3SecretDirty: hasStoredBackendCred
                  ? s3SecretAccessKey.length > 0
                  : true,
              }))
            }
            placeholder={
              hasStoredBackendCred
                ? t("accounts:passwordKeepPlaceholder", {
                    defaultValue: "Leave blank to keep current",
                  })
                : "••••••••••••"
            }
            secureTextEntry={!showSecret}
            trailing={
              <Pressable
                onPress={() => setShowSecret((v) => !v)}
                hitSlop={10}
                accessibilityRole="button"
                accessibilityLabel={toggleSecretAccessibilityLabel}
              >
                <Ionicons
                  name={showSecret ? "eye-off-outline" : "eye-outline"}
                  size={19}
                  color={palette.textMuted}
                />
              </Pressable>
            }
          />
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.s3PathStyle", {
              defaultValue: "Use path-style URLs",
            })}
            value={form.s3PathStyle}
            onValueChange={(s3PathStyle) =>
              patchForm((prev) => ({ ...prev, s3PathStyle }))
            }
          />
        </>
      ) : null}

      {form.kind === "githubGist" || form.kind === "gitee" ? (
        <>
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.tokenLabel", {
              defaultValue: "Access Token",
            })}
            value={form.gistToken}
            onChangeText={(gistToken) =>
              patchForm((prev) => ({
                ...prev,
                gistToken,
                gistTokenDirty: hasStoredBackendCred
                  ? gistToken.length > 0
                  : true,
              }))
            }
            placeholder={
              hasStoredBackendCred
                ? t("accounts:passwordKeepPlaceholder", {
                    defaultValue: "Leave blank to keep current",
                  })
                : "ghp_… / token"
            }
            secureTextEntry={!showSecret}
            trailing={
              <Pressable
                onPress={() => setShowSecret((v) => !v)}
                hitSlop={10}
                accessibilityRole="button"
                accessibilityLabel={toggleSecretAccessibilityLabel}
              >
                <Ionicons
                  name={showSecret ? "eye-off-outline" : "eye-outline"}
                  size={19}
                  color={palette.textMuted}
                />
              </Pressable>
            }
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.gistIdLabel", {
              defaultValue: "Gist ID",
            })}
            value={form.gistId}
            onChangeText={(gistId) => patchForm((prev) => ({ ...prev, gistId }))}
            placeholder={t("settings:mobile.e2ee.gistIdPlaceholder", {
              defaultValue: "Optional — auto-created if empty",
            })}
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.gistFilename", {
              defaultValue: "Filename",
            })}
            value={form.gistFilename}
            onChangeText={(gistFilename) =>
              patchForm((prev) => ({ ...prev, gistFilename }))
            }
            placeholder="mailx-sync.v1.json"
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.apiUrlLabel", {
              defaultValue: "API URL",
            })}
            value={form.gistApiUrl}
            onChangeText={(gistApiUrl) =>
              patchForm((prev) => ({
                ...prev,
                gistApiUrl,
                allowInsecureHttp: false,
                trustedCert: "",
              }))
            }
            placeholder={defaultManagedSyncUrl(form.kind)}
            keyboardType="url"
          />
        </>
      ) : null}

      {form.kind === "gitea" || form.kind === "gitlab" || form.kind === "cnb" ? (
        <>
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.repoSlugLabel", {
              defaultValue: "Repository",
            })}
            value={form.repoSlug}
            onChangeText={(repoSlug) =>
              patchForm((prev) => ({
                ...prev,
                repoSlug,
                ...(prev.repoServerUrl.trim()
                  ? {}
                  : { allowInsecureHttp: false, trustedCert: "" }),
              }))
            }
            placeholder="owner/mailx-sync"
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.tokenLabel", {
              defaultValue: "Access Token",
            })}
            value={form.repoToken}
            onChangeText={(repoToken) =>
              patchForm((prev) => ({
                ...prev,
                repoToken,
                repoTokenDirty: hasStoredBackendCred
                  ? repoToken.length > 0
                  : true,
              }))
            }
            placeholder={
              hasStoredBackendCred
                ? t("accounts:passwordKeepPlaceholder", {
                    defaultValue: "Leave blank to keep current",
                  })
                : "Token"
            }
            secureTextEntry={!showSecret}
            trailing={
              <Pressable
                onPress={() => setShowSecret((v) => !v)}
                hitSlop={10}
                accessibilityRole="button"
                accessibilityLabel={toggleSecretAccessibilityLabel}
              >
                <Ionicons
                  name={showSecret ? "eye-off-outline" : "eye-outline"}
                  size={19}
                  color={palette.textMuted}
                />
              </Pressable>
            }
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.remotePath", {
              defaultValue: "File path",
            })}
            value={form.repoFilePath}
            onChangeText={(repoFilePath) =>
              patchForm((prev) => ({ ...prev, repoFilePath }))
            }
            placeholder="mailx/mailx-sync.v1.json"
          />
          <FormTextFieldRow
            label={t("settings:mobile.e2ee.serverUrlLabel", {
              defaultValue: "Server URL",
            })}
            value={form.repoServerUrl}
            onChangeText={(repoServerUrl) =>
              patchForm((prev) => ({
                ...prev,
                repoServerUrl,
                allowInsecureHttp: false,
                trustedCert: "",
              }))
            }
            placeholder={defaultManagedSyncUrl(form.kind)}
            keyboardType="url"
          />
        </>
      ) : null}

      {/* Self-hosted dangerous HTTP confirmation (never shown for official hosts) */}
      {!officialHost && usesHttp ? (
        <View
          style={[
            styles.dangerBox,
            { backgroundColor: palette.destructiveBg },
          ]}
        >
          <Text style={[styles.dangerTitle, { color: palette.destructive }]}>
            {t("settings:mobile.e2ee.insecureHttpTitle", {
              defaultValue: "Dangerous: Plaintext HTTP endpoint",
            })}
          </Text>
          <Text style={[styles.dangerBody, { color: palette.textMuted }]}>
            {t("settings:mobile.e2ee.insecureHttpBody", {
              defaultValue:
                "Storage credentials travel over unencrypted HTTP. Only enable on a trusted local network.",
            })}
          </Text>
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.insecureHttpConfirm", {
              defaultValue: "I understand the risk and allow HTTP",
            })}
            value={form.allowInsecureHttp}
            onValueChange={(allowInsecureHttp) =>
              patchForm((prev) => ({
                ...prev,
                allowInsecureHttp,
                trustedCert: allowInsecureHttp ? "" : prev.trustedCert,
              }))
            }
          />
        </View>
      ) : null}

      {/* Pinned certificate badge */}
      {!officialHost && form.trustedCert ? (
        <View
          style={[styles.riskBadge, { backgroundColor: palette.warningBg }]}
        >
          <Text
            style={[styles.riskText, { color: palette.warning }]}
            numberOfLines={2}
          >
            {t("settings:mobile.e2ee.pinnedCertBadge", {
              fp: form.trustedCert.slice(0, 16),
              defaultValue: `Pinned sync certificate: ${form.trustedCert.slice(0, 16)}…`,
            })}
          </Text>
          <GlassButton
            compact
            variant="ghost"
            destructive
            onPress={() => patchForm((prev) => ({ ...prev, trustedCert: "" }))}
            label={t("common:clear", { defaultValue: "Clear" })}
            accessibilityLabel={t("common:clear", { defaultValue: "Clear" })}
          />
        </View>
      ) : null}

      {/* Sync-dedicated network route */}
      <SettingsSegmentedRow<SyncRouteMode>
        label={t("accounts:networkRouteLabel", {
          defaultValue: "Network route",
        })}
        value={routeMode}
        options={[
          {
            value: "inherit",
            label: t("accounts:routeInherit", { defaultValue: "Default" }),
          },
          {
            value: "direct",
            label: t("settings:mobile.routeDirect", { defaultValue: "Direct" }),
          },
          {
            value: "proxy",
            label: t("settings:mobile.routeCustom", { defaultValue: "Proxy" }),
          },
        ]}
        onChange={(next) => {
          markRouteEdited();
          setRouteMode(next);
        }}
      />

      <AnimatedCollapsible open={routeMode === "proxy"}>
        <View style={styles.proxyFields}>
          <SettingsSegmentedRow<ProxyKind>
            label={t("settings:mobile.proxyProtocol", {
              defaultValue: "Proxy protocol",
            })}
            value={proxyKind}
            options={[
              { value: "socks5", label: "SOCKS5" },
              { value: "httpConnect", label: "HTTP" },
            ]}
            onChange={(next) => {
              markRouteEdited();
              setProxyKind(next);
            }}
          />
          <FormTextFieldRow
            label={t("settings:mobile.proxyHost", {
              defaultValue: "Proxy host",
            })}
            value={proxyHost}
            onChangeText={(val) => {
              markRouteEdited();
              setProxyHost(val);
            }}
            placeholder="127.0.0.1"
          />
          <FormTextFieldRow
            label={t("settings:mobile.proxyPort", { defaultValue: "Port" })}
            value={proxyPort}
            onChangeText={(val) => {
              markRouteEdited();
              setProxyPort(val);
            }}
            placeholder="1080"
            keyboardType="number-pad"
          />
          <FormTextFieldRow
            label={t("accounts:usernameLabel", { defaultValue: "Username" })}
            value={proxyUsername}
            onChangeText={(val) => {
              markRouteEdited();
              setProxyUsername(val);
            }}
            placeholder={t("settings:mobile.proxyUsername", {
              defaultValue: "Username (optional)",
            })}
          />
          <FormTextFieldRow
            label={t("accounts:credPassword", { defaultValue: "Password" })}
            value={proxyPassword}
            onChangeText={(val) => {
              markRouteEdited();
              setProxyPassword(val);
              setProxyPasswordDirty(val.length > 0);
            }}
            placeholder={
              proxyPasswordDirty && !proxyPassword
                ? t("settings:mobile.e2ee.passwordWillClear", {
                    defaultValue: "Saved password will be cleared on save",
                  })
                : hasStoredProxyCred
                  ? t("settings:mobile.proxyPasswordSaved", {
                      defaultValue: "Password saved (leave blank to keep)",
                    })
                  : t("settings:mobile.proxyPassword", {
                      defaultValue: "Password (optional)",
                    })
            }
            secureTextEntry
          />
          {hasStoredProxyCred && !(proxyPasswordDirty && !proxyPassword) ? (
            <View style={styles.clearInlineRow}>
              <GlassButton
                compact
                variant="ghost"
                destructive
                onPress={() => {
                  markRouteEdited();
                  setProxyPassword("");
                  setProxyPasswordDirty(true);
                }}
                label={t("settings:mobile.e2ee.clearSavedPassword", {
                  defaultValue: "Clear saved password",
                })}
                accessibilityLabel={t(
                  "settings:mobile.e2ee.clearSavedPassword",
                  { defaultValue: "Clear saved password" },
                )}
              />
            </View>
          ) : null}
        </View>
      </AnimatedCollapsible>

      {configError ? (
        <View
          style={[
            styles.noticeBox,
            { backgroundColor: palette.destructiveBg },
          ]}
        >
          <Ionicons
            name="alert-circle-outline"
            size={17}
            color={palette.destructive}
          />
          <Text style={[styles.errorText, { color: palette.destructive }]}>
            {configError}
          </Text>
        </View>
      ) : null}

      {testResult ? (
        <View
          style={[
            styles.noticeBox,
            {
              backgroundColor: testResult.reachable
                ? palette.surfaceMuted
                : palette.destructiveBg,
            },
          ]}
        >
          <Ionicons
            name={
              testResult.reachable
                ? "checkmark-circle-outline"
                : "close-circle-outline"
            }
            size={18}
            color={
              testResult.reachable ? palette.offlineGreen : palette.destructive
            }
          />
          <View style={styles.flex1}>
            <Text style={[styles.noticeTitle, { color: palette.text }]}>
              {testResult.reachable
                ? testResult.remoteVaultExists
                  ? t("settings:mobile.e2ee.testRemoteFound", {
                      defaultValue: "Connected — existing remote vault found",
                    })
                  : t("settings:mobile.e2ee.testRemoteEmpty", {
                      defaultValue:
                        "Connected — ready to initialize a new vault",
                    })
                : testResult.error
                  ? t(`errors:${testResult.error.code}`, {
                      defaultValue: testResult.error.message,
                    })
                  : t("settings:mobile.e2ee.testFailed", {
                      defaultValue: "Storage connection test failed",
                    })}
            </Text>
            {testResult.remoteIncompatibleFormat ? (
              <Text
                style={[styles.noticeLine, { color: palette.destructive }]}
              >
                {t("errors:syncVaultIncompatible", {
                  defaultValue:
                    "Remote vault uses a newer format. Please update MailX first.",
                })}
              </Text>
            ) : null}
            {!officialHost && testResult.certificateRejected ? (
              <Pressable
                onPress={() =>
                  handleConfirmCertificatePin(testResult.certificateRejected!)
                }
                accessibilityRole="button"
                accessibilityLabel={t("accounts:inspectRefusedCert", {
                  defaultValue: "Inspect refused certificate & trust pin",
                })}
                style={styles.inspectCertBtn}
              >
                <Text
                  style={[styles.inspectCertText, { color: palette.warning }]}
                >
                  {t("accounts:inspectRefusedCert", {
                    defaultValue: "Inspect refused certificate & trust pin →",
                  })}
                </Text>
              </Pressable>
            ) : null}
          </View>
        </View>
      ) : null}

      <View style={styles.actionRow}>
        <GlassButton
          disabled={testing || savingConfig}
          onPress={() => void handleTestConnection()}
          label={
            testing
              ? t("settings:mobile.networkTesting", {
                  defaultValue: "Testing…",
                })
              : t("settings:mobile.e2ee.testConnection", {
                  defaultValue: "Test connection",
                })
          }
          accessibilityLabel={t("settings:mobile.e2ee.testConnection", {
            defaultValue: "Test connection",
          })}
          style={styles.actionBtnFlex}
        />
        <GlassButton
          variant="primary"
          disabled={savingConfig || testing}
          onPress={() => void handleSaveBackendConfig(sheetCloseThen)}
          label={
            savingConfig
              ? t("common:saving", { defaultValue: "Saving…" })
              : t("common:save", { defaultValue: "Save" })
          }
          accessibilityLabel={t("common:save", { defaultValue: "Save" })}
          style={styles.actionBtnPrimary}
        />
      </View>
    </View>
  );

  const renderMergePreviewSummary = (preview: E2eeMergePreview) => (
    <View
      style={[styles.previewCard, { backgroundColor: palette.surfaceMuted }]}
    >
      <Text style={[styles.previewTitle, { color: palette.text }]}>
        {t("settings:mobile.e2ee.previewSummaryTitle", {
          defaultValue: "Encrypted vault contents",
        })}
      </Text>
      <Text style={[styles.previewStats, { color: palette.textMuted }]}>
        {t("settings:mobile.e2ee.previewCounts", {
          accounts: preview.remoteAccountCount,
          signatures: preview.remoteSignatureCount,
          templates: preview.remoteTemplateCount,
          tags: preview.remoteTagCount,
          rules: preview.remoteRuleCount,
          defaultValue: `${preview.remoteAccountCount} account(s) · ${preview.remoteSignatureCount} signature(s) · ${preview.remoteTemplateCount} template(s) · ${preview.remoteTagCount} tag(s) · ${preview.remoteRuleCount} rule(s)`,
        })}
      </Text>
      <Text style={[styles.previewHint, { color: palette.textSubtle }]}>
        {preview.hasRemoteSecrets
          ? t("settings:mobile.e2ee.previewIncludesSecrets", {
              defaultValue:
                "Includes end-to-end encrypted passwords & API keys",
            })
          : t("settings:mobile.e2ee.previewNoSecrets", {
              defaultValue: "Configuration only (no passwords or API keys)",
            })}
      </Text>
      {preview.duplicateAccountEmails.length > 0 ? (
        <Text style={[styles.previewHint, { color: palette.warning }]}>
          {t("settings:mobile.e2ee.previewDuplicates", {
            emails: preview.duplicateAccountEmails.join(", "),
            defaultValue: `Matching local account(s): ${preview.duplicateAccountEmails.join(", ")}`,
          })}
        </Text>
      ) : null}
      {preview.staleDeviceWarning ? (
        <Text style={[styles.previewHint, { color: palette.destructive }]}>
          {t("settings:mobile.e2ee.previewStaleWarning", {
            defaultValue:
              "This device has been offline past the tombstone window. Choose Prefer Remote if unsure.",
          })}
        </Text>
      ) : null}
    </View>
  );

  const renderStrategyOptions = (
    selected: E2eeMergeStrategy,
    onChange: (next: E2eeMergeStrategy) => void,
    isBackup: boolean,
  ) => {
    const items: {
      value: E2eeMergeStrategy;
      title: string;
      desc: string;
    }[] = [
      {
        value: "merge",
        title: t("settings:mobile.e2ee.strategyMerge", {
          defaultValue: "Smart merge (Recommended)",
        }),
        desc: t("settings:mobile.e2ee.strategyMergeDesc", {
          defaultValue: "Combine local and remote items by newest timestamp.",
        }),
      },
      {
        value: "preferRemote",
        title: isBackup
          ? t("settings:mobile.e2ee.strategyPreferBackup", {
              defaultValue: "Replace with backup",
            })
          : t("settings:mobile.e2ee.strategyPreferRemote", {
              defaultValue: "Prefer remote vault",
            }),
        desc: t("settings:mobile.e2ee.strategyPreferRemoteDesc", {
          defaultValue: "Overwrite conflicting local configuration.",
        }),
      },
      {
        value: "preferLocal",
        title: isBackup
          ? t("settings:mobile.e2ee.strategyKeepLocal", {
              defaultValue: "Keep local on conflicts",
            })
          : t("settings:mobile.e2ee.strategyPreferLocal", {
              defaultValue: "Prefer this device",
            }),
        desc: t("settings:mobile.e2ee.strategyPreferLocalDesc", {
          defaultValue: "Keep local items and only fill missing records.",
        }),
      },
    ];
    return (
      <View
        style={[styles.strategyTray, { backgroundColor: palette.surfaceMuted }]}
      >
        {items.map((item) => {
          const active = selected === item.value;
          return (
            <Pressable
              key={item.value}
              onPress={() => onChange(item.value)}
              accessibilityRole="radio"
              accessibilityState={{ checked: active }}
              style={[
                styles.strategyRow,
                active
                  ? {
                      backgroundColor: palette.isDark
                        ? palette.selectionBg
                        : palette.surface,
                    }
                  : undefined,
              ]}
            >
              <View style={styles.flex1}>
                <Text
                  style={[styles.strategyTitle, { color: palette.text }]}
                  numberOfLines={1}
                >
                  {item.title}
                </Text>
                <Text
                  style={[styles.strategyDesc, { color: palette.textSubtle }]}
                >
                  {item.desc}
                </Text>
              </View>
              <View
                style={[
                  styles.radioDot,
                  active
                    ? {
                        backgroundColor: palette.primary,
                        borderColor: palette.primary,
                      }
                    : { borderColor: palette.border },
                ]}
              >
                {active ? (
                  <Ionicons
                    name="checkmark"
                    size={13}
                    color={palette.onBrand}
                  />
                ) : null}
              </View>
            </Pressable>
          );
        })}
      </View>
    );
  };

  return (
    <>
      {/* 1. Sync Status & Actions */}
      <SettingsGroup
        title={t("settings:mobile.e2ee.statusTitle", {
          defaultValue: "Cloud sync",
        })}
        footer={t("settings:mobile.e2ee.statusFooter", {
          defaultValue:
            "End-to-end encrypted configuration sync using your own storage. Mail bodies, drafts, and OAuth tokens never leave your device.",
        })}
        cardPadding={12}
      >
        <View style={styles.statusHeader}>
          <View style={styles.statusLeft}>
            {status.phase === "syncing" || runningSync ? (
              <ActivityIndicator size="small" color={palette.primary} />
            ) : (
              <View
                style={[
                  styles.statusDot,
                  { backgroundColor: phaseDotColor },
                ]}
              />
            )}
            <View style={styles.flex1}>
              <Text style={[styles.statusTitle, { color: palette.text }]}>
                {phaseTitle}
              </Text>
              {status.backend ? (
                <Text
                  style={[styles.statusSub, { color: palette.textSubtle }]}
                  numberOfLines={1}
                >
                  {formatBackendShortSummary(status.backend)}
                  {status.lastSyncAt
                    ? ` · ${formatSyncTimestamp(status.lastSyncAt)}`
                    : ""}
                </Text>
              ) : null}
            </View>
          </View>
        </View>

        {hasDangerousOptions ? (
          <View
            style={[styles.riskBadge, { backgroundColor: palette.warningBg }]}
          >
            <Text style={[styles.riskText, { color: palette.warning }]}>
              {t("settings:mobile.e2ee.dangerousActiveNotice", {
                defaultValue:
                  "Custom insecure HTTP or pinned certificate is active for this sync backend.",
              })}
            </Text>
          </View>
        ) : null}

        {status.lastError ? (
          <View
            style={[
              styles.noticeBox,
              { backgroundColor: palette.destructiveBg },
            ]}
          >
            <Ionicons
              name="alert-circle-outline"
              size={17}
              color={palette.destructive}
            />
            <Text style={[styles.errorText, { color: palette.destructive }]}>
              {t(`errors:${status.lastError.code}`, {
                defaultValue: status.lastError.message,
              })}
            </Text>
          </View>
        ) : null}

        {(() => {
          if (status.accountsNeedingOauth.length === 0) return null;
          const byId = new Map(accounts.map((acc) => [acc.id, acc]));
          let reauthMobileOauthCount = 0;
          let unsupportedCustomOauthCount = 0;
          for (const accountId of status.accountsNeedingOauth) {
            const matched = byId.get(accountId);
            if (!matched || isMobileOAuthProviderId(matched.providerId)) {
              reauthMobileOauthCount += 1;
            } else {
              unsupportedCustomOauthCount += 1;
            }
          }
          return (
            <>
              {reauthMobileOauthCount > 0 ? (
                <View
                  style={[
                    styles.noticeBox,
                    { backgroundColor: palette.warningBg },
                  ]}
                >
                  <Ionicons
                    name="key-outline"
                    size={17}
                    color={palette.warning}
                  />
                  <Text style={[styles.noticeText, { color: palette.warning }]}>
                    {t("settings:mobile.e2ee.accountsNeedingOauthNotice", {
                      count: reauthMobileOauthCount,
                      defaultValue: `${reauthMobileOauthCount} synced Microsoft account(s) need sign-in under Accounts.`,
                    })}
                  </Text>
                </View>
              ) : null}
              {unsupportedCustomOauthCount > 0 ? (
                <View
                  style={[
                    styles.noticeBox,
                    { backgroundColor: palette.surfaceMuted },
                  ]}
                >
                  <Ionicons
                    name="information-circle-outline"
                    size={17}
                    color={palette.textMuted}
                  />
                  <Text
                    style={[styles.noticeText, { color: palette.textMuted }]}
                  >
                    {t(
                      "settings:mobile.e2ee.accountsUnsupportedCustomOauthNotice",
                      {
                        count: unsupportedCustomOauthCount,
                        defaultValue: `${unsupportedCustomOauthCount} desktop custom OAuth account(s) are not supported on mobile and remain paused automatically.`,
                      },
                    )}
                  </Text>
                </View>
              ) : null}
            </>
          );
        })()}

        {status.accountsNeedingSecurityConfirmation.length > 0 ? (
          <View
            style={[styles.noticeBox, { backgroundColor: palette.warningBg }]}
          >
            <Ionicons
              name="shield-outline"
              size={17}
              color={palette.warning}
            />
            <Text style={[styles.noticeText, { color: palette.warning }]}>
              {t("settings:mobile.e2ee.accountsNeedingSecurityNotice", {
                count: status.accountsNeedingSecurityConfirmation.length,
                defaultValue: `${status.accountsNeedingSecurityConfirmation.length} synced account(s) require plaintext security confirmation in Accounts.`,
              })}
            </Text>
          </View>
        ) : null}

        {status.skippedAttachmentsCount > 0 ? (
          <View
            style={[styles.noticeBox, { backgroundColor: palette.warningBg }]}
          >
            <Ionicons
              name="attach-outline"
              size={17}
              color={palette.warning}
            />
            <Text style={[styles.noticeText, { color: palette.warning }]}>
              {t("settings:mobile.e2ee.skippedAttachmentsNotice", {
                count: status.skippedAttachmentsCount,
                defaultValue: `${status.skippedAttachmentsCount} oversized attachment(s) were skipped due to backend size limits.`,
              })}
            </Text>
          </View>
        ) : null}

        {status.phase === "locked" ? (
          <View style={styles.actionRow}>
            <GlassButton
              variant="primary"
              onPress={openUnlockSheet}
              label={t("settings:mobile.e2ee.unlockAction", {
                defaultValue: "Unlock / Setup",
              })}
              accessibilityLabel={t("settings:mobile.e2ee.unlockAction", {
                defaultValue: "Unlock / Setup",
              })}
              style={styles.actionBtnPrimary}
            />
            <GlassButton
              onPress={() => {
                setResetRecoveryInput("");
                setResetNewPassInput("");
                setResetNewPassConfirm("");
                setResetPassError(null);
                setResetPassOpen(true);
              }}
              label={t("settings:mobile.e2ee.forgotAction", {
                defaultValue: "Recovery key",
              })}
              accessibilityLabel={t("settings:mobile.e2ee.forgotAction", {
                defaultValue: "Recovery key",
              })}
              style={styles.actionBtnFlex}
            />
          </View>
        ) : null}

        {isUnlocked ? (
          <>
            <View style={styles.actionRow}>
              <GlassButton
                variant="primary"
                disabled={runningSync || status.phase === "syncing"}
                onPress={() => void handleRunSyncNow()}
                label={
                  runningSync || status.phase === "syncing"
                    ? t("settings:mobile.e2ee.phaseSyncing", {
                        defaultValue: "Syncing…",
                      })
                    : t("settings:mobile.e2ee.syncNow", {
                        defaultValue: "Sync now",
                      })
                }
                accessibilityLabel={t("settings:mobile.e2ee.syncNow", {
                  defaultValue: "Sync now",
                })}
                style={styles.actionBtnPrimary}
              />
              <GlassButton
                onPress={() => {
                  hydrateFromStatus(status);
                  setTestResult(null);
                  setConfigError(null);
                  setBackendEditorOpen(true);
                }}
                label={t("settings:mobile.e2ee.editBackend", {
                  defaultValue: "Storage",
                })}
                accessibilityLabel={t("settings:mobile.e2ee.editBackend", {
                  defaultValue: "Storage",
                })}
                style={styles.actionBtnFlex}
              />
            </View>
            <SettingsSwitchRow
              label={t("settings:mobile.e2ee.autoSync", {
                defaultValue: "Automatic background sync",
              })}
              value={status.autoSync}
              disabled={busyAction}
              onValueChange={(autoSync) =>
                void persistCurrentSettingsPatch({ autoSync })
              }
            />
          </>
        ) : null}
      </SettingsGroup>

      {/* 2. Inline backend setup when unconfigured, or edit row when locked */}
      {!isConfigured ? (
        <SettingsGroup
          title={t("settings:mobile.e2ee.storageConfigTitle", {
            defaultValue: "Cloud storage backend",
          })}
          cardPadding={10}
        >
          {renderBackendForm()}
        </SettingsGroup>
      ) : status.phase === "locked" ? (
        <SettingsGroup>
          <SettingsValueRow
            icon="cloud-outline"
            iconColor={palette.primary}
            label={t("settings:mobile.e2ee.editBackendRow", {
              defaultValue: "Edit storage connection",
            })}
            valueLabel={formatBackendShortSummary(status.backend)}
            trailingIcon="forward"
            disabled={busyAction}
            onPress={() => {
              hydrateFromStatus(status);
              setTestResult(null);
              setConfigError(null);
              setBackendEditorOpen(true);
            }}
          />
        </SettingsGroup>
      ) : null}

      {/* 3. Sync Categories (7 explicit switches) */}
      {isConfigured ? (
        <SettingsGroup
          title={t("settings:mobile.e2ee.categoriesTitle", {
            defaultValue: "What to sync",
          })}
        >
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.catAccounts", {
              defaultValue: "Accounts & servers",
            })}
            value={status.categories.accounts}
            disabled={busyAction}
            onValueChange={(v) => handleToggleCategory("accounts", v)}
          />
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.catContacts", {
              defaultValue: "Contacts & address book",
            })}
            value={status.categories.contacts}
            disabled={busyAction}
            onValueChange={(v) => handleToggleCategory("contacts", v)}
          />
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.catOrganize", {
              defaultValue: "Categories, tags & rules",
            })}
            value={status.categories.organize}
            disabled={busyAction}
            onValueChange={(v) => handleToggleCategory("organize", v)}
          />
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.catComposeAssets", {
              defaultValue: "Signatures & templates",
            })}
            value={status.categories.composeAssets}
            disabled={busyAction}
            onValueChange={(v) => handleToggleCategory("composeAssets", v)}
          />
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.catPreferences", {
              defaultValue: "App preferences & views",
            })}
            value={status.categories.preferences}
            disabled={busyAction}
            onValueChange={(v) => handleToggleCategory("preferences", v)}
          />
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.catOpenpgp", {
              defaultValue: "OpenPGP public keys & defaults",
            })}
            subtitle={t("settings:mobile.e2ee.catOpenpgpHint", {
              defaultValue: "Private keys sync only when Passwords & API keys is enabled.",
            })}
            value={status.categories.openpgp}
            disabled={busyAction}
            onValueChange={(v) => handleToggleCategory("openpgp", v)}
          />
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.catSecrets", {
              defaultValue: "Passwords & API keys",
            })}
            subtitle={t("settings:mobile.e2ee.catSecretsHint", {
              defaultValue: "Includes OpenPGP private keys; OAuth tokens are excluded.",
            })}
            value={status.categories.secrets}
            disabled={busyAction}
            onValueChange={(v) => handleToggleCategory("secrets", v)}
          />
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.catNetworkRoutes", {
              defaultValue: "Network proxy routes",
            })}
            subtitle={t("settings:mobile.e2ee.catNetworkRoutesHint", {
              defaultValue:
                "Syncs default & account proxy routes; excludes Sync's own route.",
            })}
            value={status.categories.networkRoutes}
            disabled={busyAction}
            onValueChange={(v) => handleToggleCategory("networkRoutes", v)}
          />
          <SettingsSwitchRow
            label={t("settings:mobile.e2ee.catOfflineCache", {
              defaultValue: "Offline cache ranges",
            })}
            subtitle={t("settings:mobile.e2ee.catOfflineCacheHint", {
              defaultValue:
                "Syncs global & per-account offline download ranges (off by default).",
            })}
            value={status.categories.offlineCache}
            disabled={busyAction}
            onValueChange={(v) => handleToggleCategory("offlineCache", v)}
          />
        </SettingsGroup>
      ) : null}

      {/* 4. Vault Security & Management */}
      {isConfigured ? (
        <SettingsGroup
          title={t("settings:mobile.e2ee.securityTitle", {
            defaultValue: "Encryption & device",
          })}
        >
          {isUnlocked ? (
            <>
              <SettingsValueRow
                icon="key-outline"
                iconColor={palette.primary}
                label={t("settings:mobile.e2ee.viewRecoveryKey", {
                  defaultValue: "View 24-word recovery key",
                })}
                valueLabel=""
                trailingIcon="forward"
                disabled={busyAction}
                onPress={() => {
                  setRecoveryWords(null);
                  setRecoveryFromNewVault(false);
                  setRecoveryAuthPassphrase("");
                  setRecoveryError(null);
                  setRecoveryViewOpen(true);
                }}
              />
              <SettingsValueRow
                icon="lock-closed-outline"
                iconColor={palette.primary}
                label={t("settings:mobile.e2ee.changePassphrase", {
                  defaultValue: "Change sync passphrase",
                })}
                valueLabel=""
                trailingIcon="forward"
                disabled={busyAction}
                onPress={() => {
                  setCurrentPassInput("");
                  setNewPassInput("");
                  setNewPassConfirmInput("");
                  setChangePassError(null);
                  setChangePassOpen(true);
                }}
              />
              <SettingsValueRow
                icon="cloud-download-outline"
                iconColor={palette.primary}
                label={t("settings:mobile.e2ee.restoreFromRemote", {
                  defaultValue: "Restore from remote vault",
                })}
                valueLabel=""
                trailingIcon="forward"
                disabled={busyAction}
                onPress={handleRestoreFromRemote}
              />
              <SettingsValueRow
                icon="trash-outline"
                iconColor={palette.destructive}
                label={t("settings:mobile.e2ee.clearRemoteSecrets", {
                  defaultValue: "Clear remote synced credentials",
                })}
                valueLabel=""
                trailingIcon="forward"
                disabled={busyAction}
                onPress={handleClearRemoteSecrets}
              />
              <SettingsValueRow
                icon="lock-open-outline"
                iconColor={palette.warning}
                label={t("settings:mobile.e2ee.lockDevice", {
                  defaultValue: "Lock sync on this device",
                })}
                valueLabel=""
                trailingIcon="forward"
                disabled={busyAction}
                onPress={() => void handleLock()}
              />
            </>
          ) : null}

          <SettingsValueRow
            icon="refresh-outline"
            iconColor={palette.primary}
            label={t("settings:mobile.e2ee.resetWithRecovery", {
              defaultValue: "Reset passphrase with recovery key",
            })}
            valueLabel=""
            trailingIcon="forward"
            disabled={busyAction}
            onPress={() => {
              setResetRecoveryInput("");
              setResetNewPassInput("");
              setResetNewPassConfirm("");
              setResetPassError(null);
              setResetPassOpen(true);
            }}
          />

          <SettingsValueRow
            icon="unlink-outline"
            iconColor={palette.destructive}
            label={t("settings:mobile.e2ee.disconnectAction", {
              defaultValue: "Disconnect sync storage",
            })}
            valueLabel=""
            trailingIcon="forward"
            disabled={busyAction}
            onPress={handleDisconnect}
          />
        </SettingsGroup>
      ) : null}

      {/* 5. Offline Encrypted Backup (.mailxbak) — Always available */}
      <SettingsGroup
        title={t("settings:mobile.e2ee.offlineBackupTitle", {
          defaultValue: "Offline encrypted backup (.mailxbak)",
        })}
        footer={t("settings:mobile.e2ee.offlineBackupFooter", {
          defaultValue:
            "Export or restore an encrypted configuration archive without connecting a cloud storage backend.",
        })}
      >
        <SettingsValueRow
          icon="share-outline"
          iconColor={palette.primary}
          label={t("settings:mobile.e2ee.exportBackup", {
            defaultValue: "Export encrypted backup",
          })}
          valueLabel=""
          trailingIcon="forward"
          onPress={() => {
            setBackupExportPass("");
            setBackupExportPassConfirm("");
            setBackupExportSecrets(false);
            setBackupExportError(null);
            setBackupExportOpen(true);
          }}
        />
        <SettingsValueRow
          icon="document-outline"
          iconColor={palette.primary}
          label={t("settings:mobile.e2ee.importBackup", {
            defaultValue: "Restore from .mailxbak file",
          })}
          valueLabel=""
          trailingIcon="forward"
          onPress={() => void handlePickBackupFile()}
        />
      </SettingsGroup>

      {/* Storage Provider Picker */}
      <SettingsPickerSheet<E2eeBackendKind>
        visible={backendKindPickerOpen}
        onClose={() => {
          setBackendKindPickerOpen(false);
          if (reopenBackendEditorRef.current) {
            reopenBackendEditorRef.current = false;
            setTimeout(() => setBackendEditorOpen(true), 32);
          }
        }}
        title={t("settings:mobile.e2ee.backendKindLabel", {
          defaultValue: "Storage provider",
        })}
        value={form.kind}
        options={backendOptions}
        closeAccessibilityLabel={closeLabel}
        onSelect={(kind) => {
          formDirtyRef.current = true;
          setTestResult(null);
          setConfigError(null);
          setForm(
            createBackendFormFromSummary(
              status.backend?.kind === kind ? status.backend : null,
              kind,
            ),
          );
        }}
      />

      {/* Edit Storage Backend Sheet (when already configured) */}
      <BottomSheetModal
        visible={backendEditorOpen}
        dismissible={!savingConfig && !testing}
        onClose={() => {
          setBackendEditorOpen(false);
          if (!reopenBackendEditorRef.current) {
            formDirtyRef.current = false;
          }
        }}
        title={t("settings:mobile.e2ee.storageConfigTitle", {
          defaultValue: "Cloud storage backend",
        })}
        closeAccessibilityLabel={closeLabel}
        cardStyle={styles.tallSheetCard}
      >
        {({ closeThen }) => (
          <ScrollView
            contentContainerStyle={styles.sheetScroll}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
          >
            {renderBackendForm(closeThen)}
          </ScrollView>
        )}
      </BottomSheetModal>

      {/* Unlock / First-time Merge Confirmation Sheet */}
      <BottomSheetModal
        visible={unlockSheetOpen}
        dismissible={!unlockBusy}
        onClose={() => {
          setUnlockSheetOpen(false);
          setUnlockPassphrase("");
          setUnlockPassphraseConfirm("");
          setShowUnlockPassphrase(false);
          setUnlockError(null);
          setMergePreview(null);
        }}
        title={
          mergePreview
            ? t("settings:mobile.e2ee.mergeTitle", {
                defaultValue: "Choose merge strategy",
              })
            : t("settings:mobile.e2ee.unlockSheetTitle", {
                defaultValue: "Unlock sync vault",
              })
        }
        closeAccessibilityLabel={closeLabel}
        cardStyle={styles.tallSheetCard}
      >
        {({ closeThen }) => (
          <ScrollView
            contentContainerStyle={styles.sheetScroll}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
          >
            {mergePreview ? (
              <>
                {renderMergePreviewSummary(mergePreview)}
                {renderStrategyOptions(
                  mergeStrategy,
                  setMergeStrategy,
                  false,
                )}
                {unlockError ? (
                  <Text
                    style={[
                      styles.inlineError,
                      { color: palette.destructive },
                    ]}
                  >
                    {unlockError}
                  </Text>
                ) : null}
                <GlassButton
                  variant="primary"
                  disabled={unlockBusy}
                  onPress={() =>
                    void handleSubmitUnlock(mergeStrategy, closeThen)
                  }
                  label={
                    unlockBusy
                      ? t("settings:mobile.e2ee.phaseSyncing", {
                          defaultValue: "Syncing…",
                        })
                      : t("settings:mobile.e2ee.confirmMerge", {
                          defaultValue: "Confirm & sync",
                        })
                  }
                  accessibilityLabel={t(
                    "settings:mobile.e2ee.confirmMerge",
                    { defaultValue: "Confirm & sync" },
                  )}
                />
              </>
            ) : (
              <>
                <Text style={[styles.sheetHint, { color: palette.textMuted }]}>
                  {isCreatingNewVaultHint
                    ? t("settings:mobile.e2ee.createVaultHint", {
                        defaultValue:
                          "No vault exists on this storage yet. Choose a strong Sync Passphrase to create a new encrypted vault.",
                      })
                    : t("settings:mobile.e2ee.unlockVaultHint", {
                        defaultValue:
                          "Enter your Sync Passphrase to unlock an existing vault or initialize a new one.",
                      })}
                </Text>
                <View
                  style={[
                    styles.sheetInputRow,
                    { backgroundColor: palette.surfaceMuted },
                  ]}
                >
                  <TextInput
                    value={unlockPassphrase}
                    onChangeText={(val) => {
                      setUnlockPassphrase(val);
                      if (unlockError) setUnlockError(null);
                    }}
                    placeholder={t(
                      "settings:mobile.e2ee.passphrasePlaceholder",
                      { defaultValue: "Sync passphrase" },
                    )}
                    placeholderTextColor={palette.textSubtle}
                    secureTextEntry={!showUnlockPassphrase}
                    autoCapitalize="none"
                    autoCorrect={false}
                    style={[styles.sheetInput, { color: palette.text }]}
                  />
                  <Pressable
                    onPress={() => setShowUnlockPassphrase((v) => !v)}
                    hitSlop={10}
                    accessibilityRole="button"
                    accessibilityLabel={
                      showUnlockPassphrase
                        ? t("accounts:hidePassword", {
                            defaultValue: "Hide password",
                          })
                        : t("accounts:showPassword", {
                            defaultValue: "Show password",
                          })
                    }
                  >
                    <Ionicons
                      name={
                        showUnlockPassphrase
                          ? "eye-off-outline"
                          : "eye-outline"
                      }
                      size={19}
                      color={palette.textMuted}
                    />
                  </Pressable>
                </View>
                {isCreatingNewVaultHint ? (
                  <View
                    style={[
                      styles.sheetInputRow,
                      { backgroundColor: palette.surfaceMuted },
                    ]}
                  >
                    <TextInput
                      value={unlockPassphraseConfirm}
                      onChangeText={(val) => {
                        setUnlockPassphraseConfirm(val);
                        if (unlockError) setUnlockError(null);
                      }}
                      placeholder={t(
                        "settings:mobile.e2ee.confirmPassphrasePlaceholder",
                        { defaultValue: "Confirm passphrase" },
                      )}
                      placeholderTextColor={palette.textSubtle}
                      secureTextEntry={!showUnlockPassphrase}
                      autoCapitalize="none"
                      autoCorrect={false}
                      style={[styles.sheetInput, { color: palette.text }]}
                    />
                  </View>
                ) : null}
                {unlockError ? (
                  <Text
                    style={[
                      styles.inlineError,
                      { color: palette.destructive },
                    ]}
                  >
                    {unlockError}
                  </Text>
                ) : null}
                <GlassButton
                  variant="primary"
                  disabled={unlockBusy}
                  onPress={() => void handleSubmitUnlock(null, closeThen)}
                  label={
                    unlockBusy
                      ? t("settings:mobile.e2ee.unlocking", {
                          defaultValue: "Unlocking…",
                        })
                      : t("settings:mobile.e2ee.unlockConfirm", {
                          defaultValue: "Continue",
                        })
                  }
                  accessibilityLabel={t(
                    "settings:mobile.e2ee.unlockConfirm",
                    { defaultValue: "Continue" },
                  )}
                />
              </>
            )}
          </ScrollView>
        )}
      </BottomSheetModal>

      {/* 24-Word Recovery Key View Sheet */}
      <BottomSheetModal
        visible={recoveryViewOpen}
        dismissible={!recoveryBusy}
        onClose={() => {
          setRecoveryViewOpen(false);
          setRecoveryWords(null);
          setRecoveryAuthPassphrase("");
          setRecoveryError(null);
        }}
        title={t("settings:mobile.e2ee.recoveryKeyTitle", {
          defaultValue: "24-word recovery key",
        })}
        closeAccessibilityLabel={closeLabel}
        cardStyle={styles.tallSheetCard}
      >
        {() => (
          <ScrollView
            contentContainerStyle={styles.sheetScroll}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
          >
            {recoveryWords ? (
              <>
                <View
                  style={[
                    styles.noticeBox,
                    { backgroundColor: palette.warningBg },
                  ]}
                >
                  <Ionicons
                    name="warning-outline"
                    size={18}
                    color={palette.warning}
                  />
                  <Text
                    style={[styles.noticeText, { color: palette.warning }]}
                  >
                    {recoveryFromNewVault
                      ? t("settings:mobile.e2ee.recoveryNewVaultWarning", {
                          defaultValue:
                            "Vault created! Save these 24 words offline now. Anyone with them can unlock all synced data.",
                        })
                      : t("settings:mobile.e2ee.recoveryKeyWarning", {
                          defaultValue:
                            "Keep these 24 words offline. Never upload or share them — they unlock your entire sync vault.",
                        })}
                  </Text>
                </View>

                <View
                  style={[
                    styles.wordGrid,
                    { backgroundColor: palette.surfaceMuted },
                  ]}
                >
                  {recoveryWords.map((word, idx) => (
                    <View
                      key={`${idx}-${word}`}
                      style={[
                        styles.wordChip,
                        { backgroundColor: palette.surface },
                      ]}
                    >
                      <Text
                        style={[styles.wordIdx, { color: palette.textSubtle }]}
                      >
                        {idx + 1}.
                      </Text>
                      <Text
                        selectable
                        style={[styles.wordText, { color: palette.text }]}
                      >
                        {word}
                      </Text>
                    </View>
                  ))}
                </View>

                <GlassButton
                  variant="primary"
                  onPress={() => {
                    mobileClient.copySensitiveToClipboard(
                      formatRecoveryKeyDocument(recoveryWords),
                    );
                    showToast(
                      t("settings:mobile.e2ee.recoveryKeyCopied", {
                        defaultValue: "Recovery key copied",
                      }),
                    );
                  }}
                  label={t("settings:mobile.e2ee.copyRecoveryKey", {
                    defaultValue: "Copy recovery key",
                  })}
                  accessibilityLabel={t(
                    "settings:mobile.e2ee.copyRecoveryKey",
                    { defaultValue: "Copy recovery key" },
                  )}
                />
              </>
            ) : (
              <>
                <Text style={[styles.sheetHint, { color: palette.textMuted }]}>
                  {t("settings:mobile.e2ee.recoveryAuthHint", {
                    defaultValue:
                      "Re-enter your sync passphrase to reveal the 24-word recovery key.",
                  })}
                </Text>
                <View
                  style={[
                    styles.sheetInputRow,
                    { backgroundColor: palette.surfaceMuted },
                  ]}
                >
                  <TextInput
                    value={recoveryAuthPassphrase}
                    onChangeText={(val) => {
                      setRecoveryAuthPassphrase(val);
                      if (recoveryError) setRecoveryError(null);
                    }}
                    placeholder={t(
                      "settings:mobile.e2ee.passphrasePlaceholder",
                      { defaultValue: "Sync passphrase" },
                    )}
                    placeholderTextColor={palette.textSubtle}
                    secureTextEntry
                    autoCapitalize="none"
                    autoCorrect={false}
                    style={[styles.sheetInput, { color: palette.text }]}
                  />
                </View>
                {recoveryError ? (
                  <Text
                    style={[
                      styles.inlineError,
                      { color: palette.destructive },
                    ]}
                  >
                    {recoveryError}
                  </Text>
                ) : null}
                <GlassButton
                  variant="primary"
                  disabled={recoveryBusy}
                  onPress={() => void handleFetchRecoveryKey()}
                  label={t("settings:mobile.e2ee.revealRecoveryKey", {
                    defaultValue: "Reveal recovery key",
                  })}
                  accessibilityLabel={t(
                    "settings:mobile.e2ee.revealRecoveryKey",
                    { defaultValue: "Reveal recovery key" },
                  )}
                />
              </>
            )}
          </ScrollView>
        )}
      </BottomSheetModal>

      {/* Change Passphrase Sheet */}
      <BottomSheetModal
        visible={changePassOpen}
        dismissible={!changePassBusy}
        onClose={() => {
          setChangePassOpen(false);
          setCurrentPassInput("");
          setNewPassInput("");
          setNewPassConfirmInput("");
          setChangePassError(null);
        }}
        title={t("settings:mobile.e2ee.changePassphrase", {
          defaultValue: "Change sync passphrase",
        })}
        closeAccessibilityLabel={closeLabel}
      >
        {() => (
          <ScrollView
            contentContainerStyle={styles.sheetScroll}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
          >
            <View
              style={[
                styles.sheetInputRow,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <TextInput
                value={currentPassInput}
                onChangeText={setCurrentPassInput}
                placeholder={t(
                  "settings:mobile.e2ee.currentPassphrasePlaceholder",
                  { defaultValue: "Current passphrase (optional if unlocked)" },
                )}
                placeholderTextColor={palette.textSubtle}
                secureTextEntry
                autoCapitalize="none"
                autoCorrect={false}
                style={[styles.sheetInput, { color: palette.text }]}
              />
            </View>
            <View
              style={[
                styles.sheetInputRow,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <TextInput
                value={newPassInput}
                onChangeText={(val) => {
                  setNewPassInput(val);
                  if (changePassError) setChangePassError(null);
                }}
                placeholder={t(
                  "settings:mobile.e2ee.newPassphrasePlaceholder",
                  { defaultValue: "New passphrase" },
                )}
                placeholderTextColor={palette.textSubtle}
                secureTextEntry
                autoCapitalize="none"
                autoCorrect={false}
                style={[styles.sheetInput, { color: palette.text }]}
              />
            </View>
            <View
              style={[
                styles.sheetInputRow,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <TextInput
                value={newPassConfirmInput}
                onChangeText={(val) => {
                  setNewPassConfirmInput(val);
                  if (changePassError) setChangePassError(null);
                }}
                placeholder={t(
                  "settings:mobile.e2ee.confirmPassphrasePlaceholder",
                  { defaultValue: "Confirm new passphrase" },
                )}
                placeholderTextColor={palette.textSubtle}
                secureTextEntry
                autoCapitalize="none"
                autoCorrect={false}
                style={[styles.sheetInput, { color: palette.text }]}
              />
            </View>
            {changePassError ? (
              <Text
                style={[styles.inlineError, { color: palette.destructive }]}
              >
                {changePassError}
              </Text>
            ) : null}
            <GlassButton
              variant="primary"
              disabled={changePassBusy}
              onPress={() => void handleChangePassphrase()}
              label={
                changePassBusy
                  ? t("common:saving", { defaultValue: "Saving…" })
                  : t("common:save", { defaultValue: "Save" })
              }
              accessibilityLabel={t("common:save", { defaultValue: "Save" })}
            />
          </ScrollView>
        )}
      </BottomSheetModal>

      {/* Reset Passphrase with Recovery Key Sheet */}
      <BottomSheetModal
        visible={resetPassOpen}
        dismissible={!resetPassBusy}
        onClose={() => {
          setResetPassOpen(false);
          setResetRecoveryInput("");
          setResetNewPassInput("");
          setResetNewPassConfirm("");
          setResetPassError(null);
        }}
        title={t("settings:mobile.e2ee.resetWithRecovery", {
          defaultValue: "Reset passphrase with recovery key",
        })}
        closeAccessibilityLabel={closeLabel}
        cardStyle={styles.tallSheetCard}
      >
        {() => (
          <ScrollView
            contentContainerStyle={styles.sheetScroll}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
          >
            <Text style={[styles.sheetHint, { color: palette.textMuted }]}>
              {t("settings:mobile.e2ee.resetRecoveryHint", {
                defaultValue:
                  "Paste or type your 24-word recovery key, then set a new passphrase. Existing synced data does not need re-encryption.",
              })}
            </Text>
            <View
              style={[
                styles.sheetTextareaWrap,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <TextInput
                value={resetRecoveryInput}
                onChangeText={(val) => {
                  setResetRecoveryInput(val);
                  if (resetPassError) setResetPassError(null);
                }}
                placeholder={t(
                  "settings:mobile.e2ee.recoveryInputPlaceholder",
                  { defaultValue: "24 English words separated by spaces…" },
                )}
                placeholderTextColor={palette.textSubtle}
                multiline
                textAlignVertical="top"
                autoCapitalize="none"
                autoCorrect={false}
                style={[styles.sheetTextarea, { color: palette.text }]}
              />
            </View>
            <View
              style={[
                styles.sheetInputRow,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <TextInput
                value={resetNewPassInput}
                onChangeText={(val) => {
                  setResetNewPassInput(val);
                  if (resetPassError) setResetPassError(null);
                }}
                placeholder={t(
                  "settings:mobile.e2ee.newPassphrasePlaceholder",
                  { defaultValue: "New passphrase" },
                )}
                placeholderTextColor={palette.textSubtle}
                secureTextEntry
                autoCapitalize="none"
                autoCorrect={false}
                style={[styles.sheetInput, { color: palette.text }]}
              />
            </View>
            <View
              style={[
                styles.sheetInputRow,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <TextInput
                value={resetNewPassConfirm}
                onChangeText={(val) => {
                  setResetNewPassConfirm(val);
                  if (resetPassError) setResetPassError(null);
                }}
                placeholder={t(
                  "settings:mobile.e2ee.confirmPassphrasePlaceholder",
                  { defaultValue: "Confirm new passphrase" },
                )}
                placeholderTextColor={palette.textSubtle}
                secureTextEntry
                autoCapitalize="none"
                autoCorrect={false}
                style={[styles.sheetInput, { color: palette.text }]}
              />
            </View>
            {resetPassError ? (
              <Text
                style={[styles.inlineError, { color: palette.destructive }]}
              >
                {resetPassError}
              </Text>
            ) : null}
            <GlassButton
              variant="primary"
              disabled={resetPassBusy}
              onPress={() => void handleResetPassphrase()}
              label={
                resetPassBusy
                  ? t("common:saving", { defaultValue: "Saving…" })
                  : t("settings:mobile.e2ee.resetPassphraseAction", {
                      defaultValue: "Reset passphrase",
                    })
              }
              accessibilityLabel={t(
                "settings:mobile.e2ee.resetPassphraseAction",
                { defaultValue: "Reset passphrase" },
              )}
            />
          </ScrollView>
        )}
      </BottomSheetModal>

      {/* Offline Backup Export Sheet */}
      <BottomSheetModal
        visible={backupExportOpen}
        dismissible={!backupExportBusy}
        onClose={() => {
          setBackupExportOpen(false);
          setBackupExportPass("");
          setBackupExportPassConfirm("");
          setBackupExportError(null);
        }}
        title={t("settings:mobile.e2ee.exportBackup", {
          defaultValue: "Export encrypted backup",
        })}
        closeAccessibilityLabel={closeLabel}
      >
        {({ closeThen }) => (
          <ScrollView
            contentContainerStyle={styles.sheetScroll}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
          >
            <Text style={[styles.sheetHint, { color: palette.textMuted }]}>
              {t("settings:mobile.e2ee.exportBackupHint", {
                defaultValue:
                  "Choose a passphrase to encrypt the .mailxbak file, then save or share it via the system share sheet.",
              })}
            </Text>
            <View
              style={[
                styles.sheetInputRow,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <TextInput
                value={backupExportPass}
                onChangeText={(val) => {
                  setBackupExportPass(val);
                  if (backupExportError) setBackupExportError(null);
                }}
                placeholder={t(
                  "settings:mobile.e2ee.backupPassphrasePlaceholder",
                  { defaultValue: "Backup passphrase" },
                )}
                placeholderTextColor={palette.textSubtle}
                secureTextEntry
                autoCapitalize="none"
                autoCorrect={false}
                style={[styles.sheetInput, { color: palette.text }]}
              />
            </View>
            <View
              style={[
                styles.sheetInputRow,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <TextInput
                value={backupExportPassConfirm}
                onChangeText={(val) => {
                  setBackupExportPassConfirm(val);
                  if (backupExportError) setBackupExportError(null);
                }}
                placeholder={t(
                  "settings:mobile.e2ee.confirmPassphrasePlaceholder",
                  { defaultValue: "Confirm passphrase" },
                )}
                placeholderTextColor={palette.textSubtle}
                secureTextEntry
                autoCapitalize="none"
                autoCorrect={false}
                style={[styles.sheetInput, { color: palette.text }]}
              />
            </View>
            <View
              style={[
                styles.toggleTray,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <SettingsSwitchRow
                label={t("settings:mobile.e2ee.includeSecretsInBackup", {
                  defaultValue: "Include passwords & API keys",
                })}
                value={backupExportSecrets}
                onValueChange={setBackupExportSecrets}
              />
            </View>
            {backupExportError ? (
              <Text
                style={[styles.inlineError, { color: palette.destructive }]}
              >
                {backupExportError}
              </Text>
            ) : null}
            <GlassButton
              variant="primary"
              disabled={backupExportBusy}
              onPress={() => void handleExportBackup(closeThen)}
              label={
                backupExportBusy
                  ? t("settings:mobile.e2ee.exporting", {
                      defaultValue: "Encrypting…",
                    })
                  : t("settings:mobile.e2ee.exportAndShare", {
                      defaultValue: "Export & share",
                    })
              }
              accessibilityLabel={t("settings:mobile.e2ee.exportAndShare", {
                defaultValue: "Export & share",
              })}
            />
          </ScrollView>
        )}
      </BottomSheetModal>

      {/* Offline Backup Import Sheet */}
      <BottomSheetModal
        visible={pickedBackup !== null}
        dismissible={!backupImportBusy}
        onClose={() => {
          setPickedBackup(null);
          setBackupPreview(null);
          setBackupImportPass("");
          setBackupImportRecovery("");
          setBackupImportError(null);
        }}
        title={t("settings:mobile.e2ee.importBackup", {
          defaultValue: "Restore from .mailxbak file",
        })}
        subtitle={
          pickedBackup
            ? `${pickedBackup.name}${pickedBackup.size ? ` · ${formatBytes(pickedBackup.size)}` : ""}`
            : undefined
        }
        closeAccessibilityLabel={closeLabel}
        cardStyle={styles.tallSheetCard}
      >
        {() => (
          <ScrollView
            contentContainerStyle={styles.sheetScroll}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
          >
            {backupPreview ? (
              <>
                {renderMergePreviewSummary(backupPreview)}
                {renderStrategyOptions(
                  backupImportStrategy,
                  setBackupImportStrategy,
                  true,
                )}
                {backupImportError ? (
                  <Text
                    style={[
                      styles.inlineError,
                      { color: palette.destructive },
                    ]}
                  >
                    {backupImportError}
                  </Text>
                ) : null}
                <GlassButton
                  variant="primary"
                  disabled={backupImportBusy}
                  onPress={() => void handleImportPickedBackup()}
                  label={
                    backupImportBusy
                      ? t("settings:mobile.e2ee.importing", {
                          defaultValue: "Restoring…",
                        })
                      : t("settings:mobile.e2ee.confirmImportBackup", {
                          defaultValue: "Restore now",
                        })
                  }
                  accessibilityLabel={t(
                    "settings:mobile.e2ee.confirmImportBackup",
                    { defaultValue: "Restore now" },
                  )}
                />
              </>
            ) : (
              <>
                <SettingsSegmentedRow<BackupUnlockMode>
                  value={backupUnlockMode}
                  options={[
                    {
                      value: "passphrase",
                      label: t("settings:mobile.e2ee.unlockByPassphrase", {
                        defaultValue: "Passphrase",
                      }),
                    },
                    {
                      value: "recoveryKey",
                      label: t("settings:mobile.e2ee.unlockByRecoveryKey", {
                        defaultValue: "24-word key",
                      }),
                    },
                  ]}
                  onChange={(mode) => {
                    setBackupUnlockMode(mode);
                    setBackupImportError(null);
                  }}
                />
                {backupUnlockMode === "passphrase" ? (
                  <View
                    style={[
                      styles.sheetInputRow,
                      { backgroundColor: palette.surfaceMuted },
                    ]}
                  >
                    <TextInput
                      value={backupImportPass}
                      onChangeText={(val) => {
                        setBackupImportPass(val);
                        if (backupImportError) setBackupImportError(null);
                      }}
                      placeholder={t(
                        "settings:mobile.e2ee.backupPassphrasePlaceholder",
                        { defaultValue: "Backup passphrase" },
                      )}
                      placeholderTextColor={palette.textSubtle}
                      secureTextEntry
                      autoCapitalize="none"
                      autoCorrect={false}
                      style={[styles.sheetInput, { color: palette.text }]}
                    />
                  </View>
                ) : (
                  <View
                    style={[
                      styles.sheetTextareaWrap,
                      { backgroundColor: palette.surfaceMuted },
                    ]}
                  >
                    <TextInput
                      value={backupImportRecovery}
                      onChangeText={(val) => {
                        setBackupImportRecovery(val);
                        if (backupImportError) setBackupImportError(null);
                      }}
                      placeholder={t(
                        "settings:mobile.e2ee.recoveryInputPlaceholder",
                        { defaultValue: "24 English words…" },
                      )}
                      placeholderTextColor={palette.textSubtle}
                      multiline
                      textAlignVertical="top"
                      autoCapitalize="none"
                      autoCorrect={false}
                      style={[styles.sheetTextarea, { color: palette.text }]}
                    />
                  </View>
                )}
                {backupImportError ? (
                  <Text
                    style={[
                      styles.inlineError,
                      { color: palette.destructive },
                    ]}
                  >
                    {backupImportError}
                  </Text>
                ) : null}
                <GlassButton
                  variant="primary"
                  disabled={backupImportBusy}
                  onPress={() => void handlePreviewPickedBackup()}
                  label={
                    backupImportBusy
                      ? t("settings:mobile.e2ee.decrypting", {
                          defaultValue: "Decrypting…",
                        })
                      : t("settings:mobile.e2ee.previewBackupAction", {
                          defaultValue: "Inspect backup",
                        })
                  }
                  accessibilityLabel={t(
                    "settings:mobile.e2ee.previewBackupAction",
                    { defaultValue: "Inspect backup" },
                  )}
                />
              </>
            )}
          </ScrollView>
        )}
      </BottomSheetModal>
    </>
  );
}

const styles = StyleSheet.create({
  loadingWrap: {
    paddingVertical: 32,
    alignItems: "center",
    justifyContent: "center",
  },
  statusHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 4,
    paddingBottom: 6,
  },
  statusLeft: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    flex: 1,
    minWidth: 0,
  },
  statusDot: {
    width: 9,
    height: 9,
    borderRadius: 5,
    flexShrink: 0,
  },
  statusTitle: {
    fontSize: 15.5,
    fontWeight: "600",
  },
  statusSub: {
    fontSize: 12.5,
    marginTop: 2,
  },
  formStack: {
    gap: 4,
  },
  proxyFields: {
    paddingTop: 4,
    gap: 2,
  },
  dangerBox: {
    marginVertical: 4,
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
  riskBadge: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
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
  noticeBox: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 8,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 13,
    marginVertical: 3,
  },
  errorBanner: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    marginBottom: 10,
  },
  errorText: {
    flex: 1,
    fontSize: 13,
    lineHeight: 19,
    fontWeight: "500",
  },
  noticeText: {
    flex: 1,
    fontSize: 13,
    lineHeight: 18,
    fontWeight: "500",
  },
  noticeTitle: {
    fontSize: 13.5,
    fontWeight: "600",
  },
  noticeLine: {
    fontSize: 12.5,
    lineHeight: 18,
    marginTop: 3,
  },
  inspectCertBtn: {
    marginTop: 6,
  },
  inspectCertText: {
    fontSize: 13,
    fontWeight: "600",
  },
  actionRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    marginTop: 6,
  },
  actionBtnFlex: {
    flex: 1,
  },
  actionBtnPrimary: {
    flex: 1.3,
  },
  sheetScroll: {
    paddingHorizontal: 16,
    paddingBottom: 16,
    gap: 12,
  },
  tallSheetCard: {
    maxHeight: "86%",
  },
  clearInlineRow: {
    alignItems: "flex-end",
    paddingHorizontal: 12,
    paddingBottom: 4,
  },
  sheetHint: {
    fontSize: 13.5,
    lineHeight: 19,
  },
  sheetInputRow: {
    flexDirection: "row",
    alignItems: "center",
    borderRadius: 12,
    paddingHorizontal: 12,
    height: 44,
    gap: 8,
  },
  sheetInput: {
    flex: 1,
    fontSize: 15,
    paddingVertical: 0,
  },
  sheetTextareaWrap: {
    borderRadius: 14,
    paddingHorizontal: 12,
    paddingVertical: 10,
  },
  sheetTextarea: {
    minHeight: 104,
    maxHeight: 180,
    fontSize: 14.5,
    lineHeight: 21,
    paddingVertical: 0,
  },
  toggleTray: {
    borderRadius: 14,
    padding: 4,
  },
  inlineError: {
    fontSize: 13,
    fontWeight: "500",
    paddingHorizontal: 4,
  },
  previewCard: {
    borderRadius: 14,
    padding: 13,
    gap: 6,
  },
  previewTitle: {
    fontSize: 14.5,
    fontWeight: "700",
  },
  previewStats: {
    fontSize: 13.5,
    lineHeight: 19,
  },
  previewHint: {
    fontSize: 12.5,
    lineHeight: 18,
    fontWeight: "500",
  },
  strategyTray: {
    borderRadius: 16,
    padding: 6,
    gap: 4,
  },
  strategyRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 12,
    paddingVertical: 11,
    borderRadius: 12,
  },
  strategyTitle: {
    fontSize: 14.5,
    fontWeight: "600",
  },
  strategyDesc: {
    fontSize: 12,
    lineHeight: 17,
    marginTop: 2,
  },
  radioDot: {
    width: 21,
    height: 21,
    borderRadius: 11,
    borderWidth: 1.5,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  wordGrid: {
    flexDirection: "row",
    flexWrap: "wrap",
    gap: 8,
    padding: 12,
    borderRadius: 14,
  },
  wordChip: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
    paddingHorizontal: 9,
    paddingVertical: 6,
    borderRadius: 10,
    width: "30.5%",
    elevation: 0,
  },
  wordIdx: {
    fontSize: 11,
    fontVariant: ["tabular-nums"],
  },
  wordText: {
    fontSize: 13,
    fontWeight: "600",
    flexShrink: 1,
  },
  flex1: {
    flex: 1,
    minWidth: 0,
  },
});
