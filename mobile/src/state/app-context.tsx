import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { AppState, type AppStateStatus } from "react-native";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import type {
  Account,
  AccountSyncState,
  E2eeSyncChanged,
  EmailPage,
  FolderRole,
  OutboxChanged,
  OutboxItem,
  SettingsPatch,
  SettingsSnapshot,
} from "@mailx/generated/accounts";

import { applyLanguagePreference } from "@/i18n";
import { formatScheduledWakeTime } from "@/lib/date-groups";
import { formatMobileError } from "@/lib/errors";
import {
  MailxApiError,
  mobileClient,
  type CoreEventPayload,
  type MobileHostStatus,
} from "@/lib/mobile-client";
import {
  classifyQueuedOutboxSend,
  computeUndoCountdownToastDurationMs,
} from "@/lib/schedule-send-presets";
import { sortAccountsForDisplay } from "@/lib/sidebar-helpers";
import {
  acceptsSyncState,
  hasSyncRevisionAdvance,
  nextSyncQuietWakeDelayMs,
} from "@/lib/sync-status";
import { MailxThemeProvider } from "@/theme/theme-context";

export type UnifiedMailboxRole = "inbox" | "sent" | "junk" | "trash";

export type MailboxScope =
  | { kind: "unifiedInbox" }
  | { kind: "unified"; role: UnifiedMailboxRole }
  | { kind: "unread"; accountId?: string }
  | { kind: "starred"; accountId?: string }
  | { kind: "snoozed"; accountId?: string }
  | { kind: "setAside"; accountId?: string }
  | { kind: "archived"; accountId?: string }
  | { kind: "tag"; tagId: string; tagName: string; tagColor?: string }
  | { kind: "drafts"; accountId?: string }
  | { kind: "outbox"; accountId?: string }
  | {
      kind: "folder";
      accountId: string;
      folderId: string;
      folderName: string;
      folderRole?: FolderRole;
    };

export interface UndoToastState {
  id: string;
  message: string;
  undoLabel?: string;
  onUndo?: () => Promise<void>;
}

export interface ShowToastOptions {
  undoLabel?: string;
  onUndo?: () => Promise<void>;
  durationMs?: number;
}

export interface AnnounceQueuedSendCallbacks {
  onReopenDraft: (draftId: string) => void;
  onOpenOutbox: () => void;
}

interface MailxAppContextValue {
  ready: boolean;
  bootstrapped: boolean;
  initializing: boolean;
  initError: string | null;
  retryInit: () => void;
  hostStatus: MobileHostStatus | null;
  accounts: Account[];
  syncStates: Record<string, AccountSyncState>;
  syncQuietNow: number;
  syncDataEpoch: number;
  settings: SettingsSnapshot | null;
  patchSettings: (patch: SettingsPatch) => Promise<SettingsSnapshot>;
  scope: MailboxScope;
  setScope: (scope: MailboxScope) => void;
  undoToast: UndoToastState | null;
  showToast: (message: string, options?: ShowToastOptions) => void;
  dismissToast: (expectedId?: string) => void;
  announceQueuedSend: (
    item: OutboxItem,
    callbacks: AnnounceQueuedSendCallbacks,
  ) => void;
}

const MailxAppContext = createContext<MailxAppContextValue | null>(null);

export function MailxAppProvider({ children }: { children: React.ReactNode }) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();

  const [initializing, setInitializing] = useState(true);
  const [initError, setInitError] = useState<string | null>(null);
  const [hostStatus, setHostStatus] = useState<MobileHostStatus | null>(null);
  const [initAttempt, setInitAttempt] = useState(0);
  const [scope, setScope] = useState<MailboxScope>({
    kind: "unified",
    role: "inbox",
  });
  const [syncStateMap, setSyncStateMap] = useState<
    Record<string, AccountSyncState>
  >({});
  const [syncQuietNow, setSyncQuietNow] = useState(() => Date.now());
  const [syncDataEpoch, setSyncDataEpoch] = useState(0);
  const syncSnapshotsRef = useRef<Record<string, AccountSyncState>>({});
  const accountsByIdRef = useRef<Map<string, Account>>(new Map());
  const removedAccountIdsRef = useRef<Set<string>>(new Set());
  const [undoToast, setUndoToast] = useState<UndoToastState | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const trackedSendRef = useRef<{
    outboxId: string;
    toastId: string;
    countdownTimer: ReturnType<typeof setInterval> | null;
    onOpenOutbox: () => void;
  } | null>(null);

  const clearTrackedSend = useCallback(() => {
    const active = trackedSendRef.current;
    if (active?.countdownTimer) {
      clearInterval(active.countdownTimer);
    }
    trackedSendRef.current = null;
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current) {
        clearTimeout(toastTimerRef.current);
        toastTimerRef.current = null;
      }
      clearTrackedSend();
    };
  }, [clearTrackedSend]);

  const applySyncState = useCallback(
    (state: AccountSyncState) => {
      if (!state?.accountId || removedAccountIdsRef.current.has(state.accountId)) {
        return;
      }
      const knownAccount = accountsByIdRef.current.get(state.accountId);
      const expectedSource = knownAccount
        ? knownAccount.mailboxSourceId
        : undefined;
      const previous = syncSnapshotsRef.current[state.accountId];
      if (!acceptsSyncState(expectedSource, previous, state)) {
        return;
      }
      const { foldersChanged, dataChanged } = hasSyncRevisionAdvance(
        previous,
        state,
      );
      const phaseSettled =
        previous?.phase === "syncing" &&
        (state.phase === "idle" || state.phase === "failed");

      syncSnapshotsRef.current = {
        ...syncSnapshotsRef.current,
        [state.accountId]: state,
      };
      setSyncStateMap(syncSnapshotsRef.current);
      if (state.failure) {
        setSyncQuietNow(Date.now());
      }
      if (foldersChanged || phaseSettled) {
        void queryClient.invalidateQueries({ queryKey: ["folders"] });
      }
      if (dataChanged || foldersChanged || phaseSettled) {
        void queryClient.invalidateQueries({ queryKey: ["emails"] });
        void queryClient.invalidateQueries({ queryKey: ["tags"] });
      }
      if (dataChanged || phaseSettled) {
        void queryClient.invalidateQueries({ queryKey: ["emailDetail"] });
        void queryClient.invalidateQueries({ queryKey: ["conversation"] });
        setSyncDataEpoch((n) => n + 1);
      }
    },
    [queryClient],
  );

  const dismissToast = useCallback(
    (expectedId?: string) => {
      if (
        trackedSendRef.current &&
        (!expectedId || trackedSendRef.current.toastId === expectedId)
      ) {
        if (trackedSendRef.current.countdownTimer) {
          clearInterval(trackedSendRef.current.countdownTimer);
          trackedSendRef.current.countdownTimer = null;
        }
      }
      setUndoToast((prev) => {
        if (!prev) return null;
        if (expectedId && prev.id !== expectedId) {
          return prev;
        }
        if (toastTimerRef.current) {
          clearTimeout(toastTimerRef.current);
          toastTimerRef.current = null;
        }
        return null;
      });
    },
    [],
  );

  const showToastInternal = useCallback(
    (message: string, options?: ShowToastOptions): string => {
      if (toastTimerRef.current) {
        clearTimeout(toastTimerRef.current);
      }
      const id = `${Date.now()}-${Math.random()}`;
      setUndoToast({
        id,
        message,
        undoLabel: options?.undoLabel,
        onUndo: options?.onUndo,
      });
      const durationMs = Math.max(options?.durationMs ?? 5000, 1500);
      toastTimerRef.current = setTimeout(() => {
        setUndoToast((prev) => (prev?.id === id ? null : prev));
        toastTimerRef.current = null;
      }, durationMs);
      return id;
    },
    [],
  );

  const showToast = useCallback(
    (message: string, options?: ShowToastOptions) => {
      clearTrackedSend();
      showToastInternal(message, options);
    },
    [clearTrackedSend, showToastInternal],
  );

  const announceQueuedSend = useCallback(
    (item: OutboxItem, callbacks: AnnounceQueuedSendCallbacks) => {
      clearTrackedSend();
      const classified = classifyQueuedOutboxSend(item);
      const locale = i18n.language || "zh-CN";

      const handleCancelAndReopen = async () => {
        clearTrackedSend();
        try {
          const cancelled = await mobileClient.outboxCancel(item.id);
          void queryClient.invalidateQueries({ queryKey: ["outbox"] });
          void queryClient.invalidateQueries({ queryKey: ["drafts"] });
          if (cancelled.draftId) {
            callbacks.onReopenDraft(cancelled.draftId);
          } else {
            showToastInternal(
              t("compose:sendCancelled", { defaultValue: "Send canceled" }),
            );
          }
        } catch (error: unknown) {
          if (error instanceof MailxApiError && error.code === "alreadySending") {
            showToastInternal(
              t("compose:alreadySending", {
                defaultValue: "Already sending — cannot undo",
              }),
            );
          } else {
            showToastInternal(formatMobileError(error, t));
          }
        }
      };

      if (classified.mode === "scheduled") {
        const formatted = formatScheduledWakeTime(
          classified.scheduledAt,
          locale,
          new Date(),
        );
        showToastInternal(
          t("compose:schedule.scheduledToast", {
            time: formatted,
            defaultValue: `Scheduled for ${formatted}`,
          }),
          {
            undoLabel: t("common:undo", { defaultValue: "Undo" }),
            durationMs: 8000,
            onUndo: handleCancelAndReopen,
          },
        );
        return;
      }

      if (classified.mode === "undoCountdown") {
        const toastId = showToastInternal(
          t("compose:undoSendCountdown", {
            seconds: classified.initialSeconds,
            defaultValue: `Sending in ${classified.initialSeconds}s…`,
          }),
          {
            undoLabel: t("common:undo", { defaultValue: "Undo" }),
            durationMs: computeUndoCountdownToastDurationMs(
              classified.remainingMs,
            ),
            onUndo: handleCancelAndReopen,
          },
        );

        let lastShown = classified.initialSeconds;
        const timer = setInterval(() => {
          const remaining = Math.ceil((classified.sendAtMs - Date.now()) / 1000);
          if (remaining <= 0) {
            if (trackedSendRef.current?.toastId === toastId) {
              if (trackedSendRef.current.countdownTimer) {
                clearInterval(trackedSendRef.current.countdownTimer);
                trackedSendRef.current.countdownTimer = null;
              }
            } else {
              clearInterval(timer);
            }
            setUndoToast((prev) =>
              prev?.id === toastId
                ? {
                    id: toastId,
                    message: t("compose:sending", { defaultValue: "Sending…" }),
                  }
                : prev,
            );
            return;
          }
          if (remaining === lastShown) return;
          lastShown = remaining;
          setUndoToast((prev) =>
            prev?.id === toastId
              ? {
                  ...prev,
                  message: t("compose:undoSendCountdown", {
                    seconds: remaining,
                    defaultValue: `Sending in ${remaining}s…`,
                  }),
                }
              : prev,
          );
        }, 250);

        trackedSendRef.current = {
          outboxId: item.id,
          toastId,
          countdownTimer: timer,
          onOpenOutbox: callbacks.onOpenOutbox,
        };
        return;
      }

      const toastId = showToastInternal(
        t("compose:sending", { defaultValue: "Sending…" }),
        { durationMs: 8000 },
      );
      trackedSendRef.current = {
        outboxId: item.id,
        toastId,
        countdownTimer: null,
        onOpenOutbox: callbacks.onOpenOutbox,
      };
    },
    [clearTrackedSend, i18n.language, queryClient, showToastInternal, t],
  );

  // Initialize native MailxCore once (idempotent across Fast Refresh)
  useEffect(() => {
    let cancelled = false;
    setInitializing(true);
    setInitError(null);
    syncSnapshotsRef.current = {};
    removedAccountIdsRef.current.clear();
    setSyncStateMap({});

    mobileClient
      .init()
      .then((status) => {
        if (cancelled) return;
        // Prefetch local accounts & settings in the same microtask before React re-renders
        void queryClient.prefetchQuery({
          queryKey: ["accounts"],
          queryFn: () => mobileClient.accountsList(),
        });
        void queryClient.prefetchQuery({
          queryKey: ["settings"],
          queryFn: () => mobileClient.settingsGet(),
        });
        setHostStatus(status);
        setInitializing(false);

        // Start foreground sync and hydrate sync indicators asynchronously without blocking first paint
        void mobileClient.setActivity("foreground").catch(() => undefined);
        void mobileClient
          .syncStates()
          .then((states) => {
            if (cancelled) return;
            for (const state of states) {
              applySyncState(state);
            }
          })
          .catch(() => undefined);
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setInitError(formatMobileError(error, t));
        setInitializing(false);
      });

    return () => {
      cancelled = true;
    };
  }, [initAttempt, t, applySyncState, queryClient]);

  const ready = !initializing && !initError && hostStatus !== null;

  const accountsQuery = useQuery({
    queryKey: ["accounts"],
    queryFn: () => mobileClient.accountsList(),
    enabled: ready,
  });

  const settingsQuery = useQuery({
    queryKey: ["settings"],
    queryFn: () => mobileClient.settingsGet(),
    enabled: ready,
  });

  const bootstrapped =
    !initializing &&
    (Boolean(initError) || (accountsQuery.isFetched && settingsQuery.isFetched));

  // Keep account identity map in sync, prune stale mailboxSourceId entries,
  // and idempotently hydrate snapshots when accounts are added or edited.
  useEffect(() => {
    const list = accountsQuery.data;
    if (!list) return;
    let cancelled = false;

    const nextById = new Map<string, Account>();
    for (const acc of list) {
      nextById.set(acc.id, acc);
      removedAccountIdsRef.current.delete(acc.id);
    }
    accountsByIdRef.current = nextById;

    let pruned = false;
    const nextSnapshots: Record<string, AccountSyncState> = {};
    for (const [accountId, snapshot] of Object.entries(syncSnapshotsRef.current)) {
      const account = nextById.get(accountId);
      if (
        removedAccountIdsRef.current.has(accountId) ||
        (account && snapshot.mailboxSourceId !== account.mailboxSourceId)
      ) {
        pruned = true;
        continue;
      }
      nextSnapshots[accountId] = snapshot;
    }
    if (pruned) {
      syncSnapshotsRef.current = nextSnapshots;
      setSyncStateMap(nextSnapshots);
    }

    if (ready && list.length > 0) {
      void mobileClient
        .syncStates()
        .then((states) => {
          if (cancelled) return;
          for (const state of states) {
            applySyncState(state);
          }
        })
        .catch(() => undefined);
    }

    return () => {
      cancelled = true;
    };
  }, [ready, accountsQuery.data, applySyncState]);

  // Single-shot wakeup timer when any transient failure is inside its quiet window
  useEffect(() => {
    const delay = nextSyncQuietWakeDelayMs(syncStateMap, syncQuietNow);
    if (delay === null) return;
    const timer = setTimeout(() => {
      setSyncQuietNow(Date.now());
    }, delay + 25);
    return () => clearTimeout(timer);
  }, [syncStateMap, syncQuietNow]);

  // Sync i18next with stored settings preference
  useEffect(() => {
    const langPref = settingsQuery.data?.settings.general.language;
    if (langPref) {
      void applyLanguagePreference(langPref);
    }
  }, [settingsQuery.data?.settings.general.language]);

  // Follow iOS / Android foreground & background lifecycle
  useEffect(() => {
    if (!ready) return;
    const handleState = (next: AppStateStatus) => {
      if (next === "active") {
        void mobileClient.setActivity("foreground").catch(() => undefined);
      } else if (next === "background") {
        void mobileClient.beginBackgroundDrain(12).catch(() => undefined);
        void mobileClient.setActivity("background").catch(() => undefined);
      }
    };
    const sub = AppState.addEventListener("change", handleState);
    return () => sub.remove();
  }, [ready]);

  // Subscribe to CoreEvent stream from mobile-ffi
  useEffect(() => {
    if (!ready) return;
    const unsubscribe = mobileClient.subscribeEvents((event: CoreEventPayload) => {
      switch (event.type) {
        case "sync": {
          const state =
            (event as { data?: AccountSyncState; state?: AccountSyncState })
              .data ??
            (event as { state?: AccountSyncState }).state;
          if (state?.accountId) {
            applySyncState(state);
          }
          break;
        }
        case "previews": {
          const previewPayload = event as {
            data?: { items?: { emailId: string; preview: string }[] };
            items?: { emailId: string; preview: string }[];
          };
          const items = previewPayload.data?.items ?? previewPayload.items;
          if (items && items.length > 0) {
            const byId = new Map(items.map((item) => [item.emailId, item.preview]));
            queryClient.setQueriesData<{ pages: EmailPage[]; pageParams: unknown[] }>(
              { queryKey: ["emails"] },
              (old) => {
                if (!old?.pages) return old;
                let changed = false;
                const pages = old.pages.map((page) => {
                  const nextItems = page.items.map((email) => {
                    const nextPreview = byId.get(email.id);
                    if (nextPreview !== undefined && email.preview !== nextPreview) {
                      changed = true;
                      return {
                        ...email,
                        preview: nextPreview,
                        previewState: "ready" as const,
                      };
                    }
                    return email;
                  });
                  return changed ? { ...page, items: nextItems } : page;
                });
                return changed ? { ...old, pages } : old;
              },
            );
          }
          break;
        }
        case "mailStateChanged":
        case "snoozeDue":
        case "remindersDue":
        case "newMail":
        case "deletions":
        case "moves":
        case "sentCopies": {
          void queryClient.invalidateQueries({ queryKey: ["emails"] });
          void queryClient.invalidateQueries({ queryKey: ["folders"] });
          void queryClient.invalidateQueries({ queryKey: ["tags"] });
          void queryClient.invalidateQueries({ queryKey: ["emailDetail"] });
          void queryClient.invalidateQueries({ queryKey: ["conversation"] });
          break;
        }
        case "draftChanged": {
          void queryClient.invalidateQueries({ queryKey: ["drafts"] });
          break;
        }
        case "outbox": {
          void queryClient.invalidateQueries({ queryKey: ["outbox"] });
          void queryClient.invalidateQueries({ queryKey: ["drafts"] });
          void queryClient.invalidateQueries({ queryKey: ["emails"] });
          void queryClient.invalidateQueries({ queryKey: ["folders"] });
          const outboxData = (event as { data?: OutboxChanged }).data;
          const tracked = trackedSendRef.current;
          if (outboxData && tracked && tracked.outboxId === outboxData.outboxId) {
            if (outboxData.state === "sending") {
              if (tracked.countdownTimer) {
                clearInterval(tracked.countdownTimer);
                tracked.countdownTimer = null;
              }
              setUndoToast((prev) =>
                prev?.id === tracked.toastId
                  ? {
                      id: tracked.toastId,
                      message: t("compose:sending", { defaultValue: "Sending…" }),
                    }
                  : prev,
              );
            } else if (outboxData.state === "accepted") {
              clearTrackedSend();
              showToastInternal(
                t("compose:sentToast", { defaultValue: "Message sent" }),
                { durationMs: 2600 },
              );
            } else if (outboxData.state === "failed") {
              const openOutbox = tracked.onOpenOutbox;
              clearTrackedSend();
              showToastInternal(
                t("compose:sendFailedToast", {
                  defaultValue: "Send failed — check Outbox",
                }),
                {
                  durationMs: 6500,
                  undoLabel: t("mail:outboxView.view", { defaultValue: "View" }),
                  onUndo: async () => {
                    openOutbox();
                  },
                },
              );
            } else if (outboxData.state === "unknown") {
              const openOutbox = tracked.onOpenOutbox;
              clearTrackedSend();
              showToastInternal(
                t("compose:sendUnknownToast", {
                  defaultValue: "Delivery needs confirmation",
                }),
                {
                  durationMs: 6500,
                  undoLabel: t("mail:outboxView.view", { defaultValue: "View" }),
                  onUndo: async () => {
                    openOutbox();
                  },
                },
              );
            }
          }
          break;
        }
        case "accountRemoved": {
          const removedPayload = event as {
            data?: { accountId?: string };
            accountId?: string;
          };
          const removedId =
            removedPayload.data?.accountId ?? removedPayload.accountId;
          if (removedId) {
            removedAccountIdsRef.current.add(removedId);
            if (removedId in syncSnapshotsRef.current) {
              const nextSnapshots = { ...syncSnapshotsRef.current };
              delete nextSnapshots[removedId];
              syncSnapshotsRef.current = nextSnapshots;
              setSyncStateMap(nextSnapshots);
            }
          }
          void queryClient.invalidateQueries({ queryKey: ["accounts"] });
          void queryClient.invalidateQueries({ queryKey: ["folders"] });
          void queryClient.invalidateQueries({ queryKey: ["tags"] });
          void queryClient.invalidateQueries({ queryKey: ["emails"] });
          void queryClient.invalidateQueries({ queryKey: ["drafts"] });
          void queryClient.invalidateQueries({ queryKey: ["outbox"] });
          setScope({ kind: "unified", role: "inbox" });
          break;
        }
        case "e2eeSync": {
          const e2eeData = (event as { data?: E2eeSyncChanged }).data;
          if (e2eeData?.status) {
            queryClient.setQueryData(["e2eeSync"], e2eeData.status);
          } else {
            void queryClient.invalidateQueries({ queryKey: ["e2eeSync"] });
          }
          const appliedCount = e2eeData?.appliedRecords ?? 0;
          if (
            appliedCount > 0 ||
            typeof e2eeData?.settingsRevision === "number"
          ) {
            void queryClient.invalidateQueries({ queryKey: ["accounts"] });
            void queryClient.invalidateQueries({ queryKey: ["folders"] });
            void queryClient.invalidateQueries({ queryKey: ["emails"] });
            void queryClient.invalidateQueries({ queryKey: ["tags"] });
            void queryClient.invalidateQueries({ queryKey: ["signatures"] });
            void queryClient.invalidateQueries({ queryKey: ["identities"] });
            void queryClient.invalidateQueries({ queryKey: ["settings"] });
            void queryClient.invalidateQueries({ queryKey: ["emailDetail"] });
            void queryClient.invalidateQueries({ queryKey: ["conversation"] });
            void queryClient.invalidateQueries({
              queryKey: ["networkProxyPassword"],
            });
            if (appliedCount > 0) {
              void queryClient.invalidateQueries({ queryKey: ["drafts"] });
              void queryClient.invalidateQueries({ queryKey: ["outbox"] });
            }
          }
          break;
        }
        default:
          break;
      }
    });
    return unsubscribe;
  }, [ready, queryClient, applySyncState, clearTrackedSend, showToastInternal, t]);

  const patchSettings = useCallback(
    async (patch: SettingsPatch) => {
      const updated = await mobileClient.settingsPatch(patch);
      queryClient.setQueryData(["settings"], updated);
      return updated;
    },
    [queryClient],
  );

  const retryInit = useCallback(() => {
    setInitAttempt((n) => n + 1);
  }, []);

  const orderedAccounts = useMemo(
    () =>
      sortAccountsForDisplay(
        accountsQuery.data ?? [],
        settingsQuery.data?.settings.layout.accountOrder,
      ),
    [accountsQuery.data, settingsQuery.data?.settings.layout.accountOrder],
  );

  const value = useMemo<MailxAppContextValue>(
    () => ({
      ready,
      bootstrapped,
      initializing,
      initError,
      retryInit,
      hostStatus,
      accounts: orderedAccounts,
      syncStates: syncStateMap,
      syncQuietNow,
      syncDataEpoch,
      settings: settingsQuery.data ?? null,
      patchSettings,
      scope,
      setScope,
      undoToast,
      showToast,
      dismissToast,
      announceQueuedSend,
    }),
    [
      ready,
      bootstrapped,
      initializing,
      initError,
      retryInit,
      hostStatus,
      orderedAccounts,
      syncStateMap,
      syncQuietNow,
      syncDataEpoch,
      settingsQuery.data,
      patchSettings,
      scope,
      undoToast,
      showToast,
      dismissToast,
      announceQueuedSend,
    ],
  );

  const themeMode = settingsQuery.data?.settings.appearance.theme ?? "system";
  const mailTheme = settingsQuery.data?.settings.appearance.mailTheme ?? "follow";

  return (
    <MailxThemeProvider themeMode={themeMode} mailTheme={mailTheme}>
      <MailxAppContext.Provider value={value}>
        {children}
      </MailxAppContext.Provider>
    </MailxThemeProvider>
  );
}

export function useMailxApp(): MailxAppContextValue {
  const ctx = useContext(MailxAppContext);
  if (!ctx) {
    throw new Error("useMailxApp must be used inside MailxAppProvider");
  }
  return ctx;
}
