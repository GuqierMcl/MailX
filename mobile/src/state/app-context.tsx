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
  EmailPage,
  FolderRole,
  SettingsPatch,
  SettingsSnapshot,
} from "@mailx/generated/accounts";

import { applyLanguagePreference } from "@/i18n";
import { formatMobileError } from "@/lib/errors";
import {
  mobileClient,
  type CoreEventPayload,
  type MobileHostStatus,
} from "@/lib/mobile-client";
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
}

const MailxAppContext = createContext<MailxAppContextValue | null>(null);

export function MailxAppProvider({ children }: { children: React.ReactNode }) {
  const { t } = useTranslation();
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

  const dismissToast = useCallback((expectedId?: string) => {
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
  }, []);

  const showToast = useCallback(
    (message: string, options?: ShowToastOptions) => {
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
    },
    [],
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
        default:
          break;
      }
    });
    return unsubscribe;
  }, [ready, queryClient, applySyncState]);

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

  const value = useMemo<MailxAppContextValue>(
    () => ({
      ready,
      bootstrapped,
      initializing,
      initError,
      retryInit,
      hostStatus,
      accounts: accountsQuery.data ?? [],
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
    }),
    [
      ready,
      bootstrapped,
      initializing,
      initError,
      retryInit,
      hostStatus,
      accountsQuery.data,
      syncStateMap,
      syncQuietNow,
      syncDataEpoch,
      settingsQuery.data,
      patchSettings,
      scope,
      undoToast,
      showToast,
      dismissToast,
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
