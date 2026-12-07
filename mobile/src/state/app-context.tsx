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
import { MailxThemeProvider } from "@/theme/theme-context";

export type MailboxScope =
  | { kind: "unifiedInbox" }
  | { kind: "starred" }
  | { kind: "archived"; accountId?: string }
  | { kind: "folder"; accountId: string; folderId: string; folderName: string };

export interface UndoToastState {
  id: string;
  message: string;
  undoLabel?: string;
  onUndo?: () => Promise<void>;
}

interface MailxAppContextValue {
  ready: boolean;
  initializing: boolean;
  initError: string | null;
  retryInit: () => void;
  hostStatus: MobileHostStatus | null;
  accounts: Account[];
  syncStates: Record<string, AccountSyncState>;
  settings: SettingsSnapshot | null;
  patchSettings: (patch: SettingsPatch) => Promise<SettingsSnapshot>;
  scope: MailboxScope;
  setScope: (scope: MailboxScope) => void;
  undoToast: UndoToastState | null;
  showToast: (
    message: string,
    options?: { undoLabel?: string; onUndo?: () => Promise<void> },
  ) => void;
  dismissToast: () => void;
}

const MailxAppContext = createContext<MailxAppContextValue | null>(null);

export function MailxAppProvider({ children }: { children: React.ReactNode }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();

  const [initializing, setInitializing] = useState(true);
  const [initError, setInitError] = useState<string | null>(null);
  const [hostStatus, setHostStatus] = useState<MobileHostStatus | null>(null);
  const [initAttempt, setInitAttempt] = useState(0);
  const [scope, setScope] = useState<MailboxScope>({ kind: "unifiedInbox" });
  const [syncStateMap, setSyncStateMap] = useState<
    Record<string, AccountSyncState>
  >({});
  const [undoToast, setUndoToast] = useState<UndoToastState | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const dismissToast = useCallback(() => {
    if (toastTimerRef.current) {
      clearTimeout(toastTimerRef.current);
      toastTimerRef.current = null;
    }
    setUndoToast(null);
  }, []);

  const showToast = useCallback(
    (
      message: string,
      options?: { undoLabel?: string; onUndo?: () => Promise<void> },
    ) => {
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
      toastTimerRef.current = setTimeout(() => {
        setUndoToast((prev) => (prev?.id === id ? null : prev));
        toastTimerRef.current = null;
      }, 5000);
    },
    [],
  );

  // Initialize native MailxCore once (idempotent across Fast Refresh)
  useEffect(() => {
    let cancelled = false;
    setInitializing(true);
    setInitError(null);

    mobileClient
      .init()
      .then(async (status) => {
        if (cancelled) return;
        setHostStatus(status);
        await mobileClient.setActivity("foreground").catch(() => undefined);
        const states = await mobileClient.syncStates().catch(() => []);
        if (!cancelled) {
          const map: Record<string, AccountSyncState> = {};
          for (const state of states) {
            map[state.accountId] = state;
          }
          setSyncStateMap(map);
          setInitializing(false);
        }
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setInitError(formatMobileError(error, t));
        setInitializing(false);
      });

    return () => {
      cancelled = true;
    };
  }, [initAttempt, t]);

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
          const state = (event as { state?: AccountSyncState }).state;
          if (state?.accountId) {
            setSyncStateMap((prev) => ({
              ...prev,
              [state.accountId]: state,
            }));
            if (state.phase === "idle" || state.phase === "failed") {
              void queryClient.invalidateQueries({ queryKey: ["emails"] });
              void queryClient.invalidateQueries({ queryKey: ["folders"] });
            }
          }
          break;
        }
        case "previews": {
          const items = (
            event as { items?: { emailId: string; preview: string }[] }
          ).items;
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
        case "newMail": {
          void queryClient.invalidateQueries({ queryKey: ["emails"] });
          void queryClient.invalidateQueries({ queryKey: ["folders"] });
          break;
        }
        case "accountRemoved": {
          void queryClient.invalidateQueries({ queryKey: ["accounts"] });
          void queryClient.invalidateQueries({ queryKey: ["folders"] });
          void queryClient.invalidateQueries({ queryKey: ["emails"] });
          setScope({ kind: "unifiedInbox" });
          break;
        }
        default:
          break;
      }
    });
    return unsubscribe;
  }, [ready, queryClient]);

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
      initializing,
      initError,
      retryInit,
      hostStatus,
      accounts: accountsQuery.data ?? [],
      syncStates: syncStateMap,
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
      initializing,
      initError,
      retryInit,
      hostStatus,
      accountsQuery.data,
      syncStateMap,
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
