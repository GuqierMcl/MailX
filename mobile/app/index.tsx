import React, {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  ActivityIndicator,
  Alert,
  BackHandler,
  Image,
  Platform,
  Pressable,
  RefreshControl,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { FlashList } from "@shopify/flash-list";
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { useRouter } from "expo-router";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import { runOnJS } from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  ConversationMode,
  DraftSummary,
  EmailPage,
  EmailSummary,
  Folder,
  ListDensity,
  MailboxLabel,
  MailTag,
  MarkReadScope,
  OutboxItem,
  PreviewLines,
  TagIndicatorStyle,
} from "@mailx/generated/accounts";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import {
  GlassButton,
  GlassDockAction,
  GlassDockCapsule,
  GlassPillGroup,
} from "@/components/glass/GlassPrimitives";
import { findMobileProvider } from "@/features/accounts/providers";
import { FolderDrawer } from "@/features/mail/FolderDrawer";
import { MailFilterSheet } from "@/features/mail/MailFilterSheet";
import { MailListSkeleton } from "@/features/mail/MailListSkeleton";
import {
  MailRow,
  normalizeMobileSwipeAction,
  type SupportedMobileSwipeAction,
} from "@/features/mail/MailRow";
import { MoveFolderModal } from "@/features/mail/MoveFolderModal";
import { OutboxDetailSheet } from "@/features/mail/OutboxDetailSheet";
import { SnoozeSheet } from "@/features/mail/SnoozeSheet";
import { TagFormSheet, TagPickerSheet } from "@/features/mail/TagPickerSheet";
import { UndoToast } from "@/features/mail/UndoToast";
import { useEmailPagination } from "@/features/mail/useEmailPagination";
import { useListVerificationCodes } from "@/features/mail/useListVerificationCodes";
import { getAvatarInitial, getTintedAvatarColors } from "@/lib/avatar";
import { canAccountSend } from "@/lib/compose-helpers";
import {
  buildGroupedMailRows,
  classifyDateGroup,
  formatMobileMailTime,
  formatScheduledWakeTime,
  type DateGroupKey,
  type MailListRowItem,
} from "@/lib/date-groups";
import {
  accountFolderLabel,
  countsUnread,
  partitionFolderTree,
} from "@/lib/folder-tree";
import { classifyAccountAttention } from "@/lib/e2ee-sync-helpers";
import { formatMobileError } from "@/lib/errors";
import {
  patchSidebarSettingsPreservingAll,
  resolveMobileAccountScopeSpec,
} from "@/lib/sidebar-helpers";
import {
  createManualSyncSession,
  isManualSyncSessionSettled,
  nextManualSyncWakeDelayMs,
  type ManualSyncSession,
} from "@/lib/sync-status";
import {
  collectSelectedMembers,
  getAccountInlineColors,
  getMailRowMetrics,
  isRowSelected,
  resolveRowMembers,
  retainSelectedIds,
  selectAllRowMemberIds,
  shouldShowRowDivider,
  toggleRowSelectionIds,
} from "@/lib/mail-card-helpers";
import {
  generateUuidV4,
  MailxApiError,
  mobileClient,
} from "@/lib/mobile-client";
import {
  classifyOutboxActions,
  filterVisibleOutboxItems,
  formatOutboxCopyError,
  formatOutboxErrorReason,
  formatOutboxRecipientsPreview,
  getOutboxHeldReason,
  isAttentionOutboxItem,
} from "@/lib/outbox-helpers";
import {
  buildScopedEmailListQuery,
  countActiveMailListFilters,
  effectiveAccountArchiveMode,
  EMPTY_MAIL_LIST_FILTERS,
  isArchivedOrInArchiveFolder,
  resolveScopeDisplayTitle,
  sanitizeMailListFiltersForScope,
  toggleMailFilterTagId,
  type MailListFilters,
} from "@/lib/search-query";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

const PAGE_SIZE = 40;

function dateGroupLabel(
  group: DateGroupKey,
  t: (k: string, opts?: Record<string, unknown>) => string,
): string {
  switch (group) {
    case "today":
      return t("mail:dateGroups.today", { defaultValue: "Today" });
    case "yesterday":
      return t("mail:dateGroups.yesterday", { defaultValue: "Yesterday" });
    case "thisWeek":
      return t("mail:dateGroups.thisWeek", { defaultValue: "This Week" });
    case "lastWeek":
      return t("mail:dateGroups.lastWeek", { defaultValue: "Last Week" });
    case "earlier":
      return t("mail:dateGroups.earlier", { defaultValue: "Earlier" });
  }
}

export default function InboxScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t, i18n } = useTranslation();
  const { palette } = useMailxTheme();
  const queryClient = useQueryClient();
  const {
    ready,
    bootstrapped,
    initError,
    retryInit,
    accounts,
    syncStates,
    settings,
    patchSettings,
    scope,
    setScope,
    undoToast,
    showToast,
  } = useMailxApp();

  const [drawerOpen, setDrawerOpen] = useState(false);
  const [accountScopeSheetVisible, setAccountScopeSheetVisible] =
    useState(false);
  const [localRefreshing, setLocalRefreshing] = useState(false);
  const [manualSyncSession, setManualSyncSession] =
    useState<ManualSyncSession | null>(null);
  const [manualSyncClock, setManualSyncClock] = useState(() => Date.now());
  const refreshing = localRefreshing || manualSyncSession !== null;
  const syncStatesRef = useRef(syncStates);
  syncStatesRef.current = syncStates;
  const [listFilters, setListFilters] = useState<MailListFilters>(
    EMPTY_MAIL_LIST_FILTERS,
  );
  const [filterSheetVisible, setFilterSheetVisible] = useState(false);

  // Multi-select batch state
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [moveModalVisible, setMoveModalVisible] = useState(false);
  const [batchMoreVisible, setBatchMoreVisible] = useState(false);
  const [snoozeRequest, setSnoozeRequest] = useState<{
    ids: string[];
    currentUntil: string | null;
    isSetAside: boolean;
    clearSelection?: boolean;
  } | null>(null);
  const [tagPickerRequest, setTagPickerRequest] = useState<{
    ids: string[];
    targets: { id: string; tagIds?: readonly string[] }[];
    clearSelection?: boolean;
  } | null>(null);
  const [tagFormState, setTagFormState] = useState<{
    mode: "create" | "edit";
    tag?: MailTag;
  } | null>(null);
  const [managedTag, setManagedTag] = useState<MailTag | null>(null);
  const [selectedOutboxId, setSelectedOutboxId] = useState<string | null>(null);
  const [busyActionId, setBusyActionId] = useState<string | null>(null);

  const previewDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const otpDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (previewDebounceRef.current) clearTimeout(previewDebounceRef.current);
      if (otpDebounceRef.current) clearTimeout(otpDebounceRef.current);
    },
    [],
  );

  // Clear selection and transient list filters when scope changes
  useEffect(() => {
    setSelectedIds(new Set());
    setListFilters(EMPTY_MAIL_LIST_FILTERS);
    setFilterSheetVisible(false);
    setAccountScopeSheetVisible(false);
    setManualSyncSession(null);
  }, [scope]);

  const accountsById = useMemo(() => {
    const map = new Map(accounts.map((acc) => [acc.id, acc]));
    return map;
  }, [accounts]);

  const remoteAccounts = useMemo(
    () => accounts.filter((acc) => acc.authentication.kind !== "local"),
    [accounts],
  );

  const folderQueries = useQueries({
    queries: accounts.map((account) => ({
      queryKey: ["folders", account.id],
      queryFn: () => mobileClient.foldersList(account.id),
      enabled: ready,
    })),
  });

  const foldersByAccount = useMemo(() => {
    const map = new Map<string, Folder[]>();
    accounts.forEach((account, index) => {
      map.set(account.id, folderQueries[index]?.data ?? []);
    });
    return map;
  }, [accounts, folderQueries]);

  const partitionedByAccount = useMemo(() => {
    const map = new Map<string, ReturnType<typeof partitionFolderTree>>();
    for (const account of accounts) {
      map.set(
        account.id,
        partitionFolderTree(foldersByAccount.get(account.id) ?? []),
      );
    }
    return map;
  }, [accounts, foldersByAccount]);

  const tagsQuery = useQuery({
    queryKey: ["tags"],
    queryFn: () => mobileClient.tagsList(),
    enabled: ready && accounts.length > 0,
  });

  const tagsById = useMemo(
    () => new Map((tagsQuery.data ?? []).map((tag) => [tag.id, tag])),
    [tagsQuery.data],
  );

  const conversationMode: ConversationMode =
    settings?.settings.appearance.conversationMode ?? "listAndReader";
  const groupConversations = conversationMode === "listAndReader";

  const effectiveFilters = useMemo(
    () => sanitizeMailListFiltersForScope(listFilters, scope),
    [listFilters, scope],
  );
  const activeFilterCount = useMemo(
    () => countActiveMailListFilters(effectiveFilters, scope),
    [effectiveFilters, scope],
  );

  useEffect(() => {
    setSelectedIds(new Set());
  }, [scope, groupConversations, effectiveFilters]);

  const allFolders = useMemo(
    () => folderQueries.flatMap((q) => q.data ?? []),
    [folderQueries],
  );
  const serverArchiveAccountIds = useMemo(() => {
    if (scope.kind !== "archived") return [];
    const mailSettings = settings?.settings.mail;
    const scopedAccounts = scope.accountId
      ? accounts.filter((a) => a.id === scope.accountId)
      : accounts;
    return scopedAccounts
      .filter((account) => {
        if (effectiveAccountArchiveMode(account.id, mailSettings) !== "server") {
          return false;
        }
        return allFolders.some(
          (folder) =>
            folder.accountId === account.id &&
            folder.origin === "remote" &&
            folder.selectable &&
            Boolean(folder.serverArchiveTarget),
        );
      })
      .map((account) => account.id);
  }, [accounts, allFolders, scope, settings]);

  const useServerArchive = useMemo(() => {
    if (scope.kind !== "archived" || serverArchiveAccountIds.length === 0) {
      return false;
    }
    if (scope.accountId) return true;
    const serverSet = new Set(serverArchiveAccountIds);
    const localModeArchivedCount = allFolders.reduce(
      (sum, folder) =>
        serverSet.has(folder.accountId) ? sum : sum + folder.archivedCount,
      0,
    );
    return localModeArchivedCount === 0;
  }, [allFolders, scope, serverArchiveAccountIds]);

  const baseQuery = useMemo(
    () =>
      buildScopedEmailListQuery({
        scope,
        unreadOnly: effectiveFilters.unreadOnly,
        starredOnly: effectiveFilters.starredOnly,
        hasAttachmentOnly: effectiveFilters.hasAttachmentOnly,
        tagIds: effectiveFilters.tagIds,
        groupConversations,
        serverArchive: useServerArchive,
        serverArchiveAccountIds,
        limit: PAGE_SIZE,
      }),
    [
      scope,
      effectiveFilters,
      groupConversations,
      useServerArchive,
      serverArchiveAccountIds,
    ],
  );

  const isDraftsScope = scope.kind === "drafts";
  const isOutboxScope = scope.kind === "outbox";
  const isRemoteDraftsFolder =
    scope.kind === "folder" && scope.folderRole === "drafts";
  const draftsScopeAccountId =
    scope.kind === "drafts"
      ? (scope.accountId ?? null)
      : isRemoteDraftsFolder
        ? scope.accountId
        : null;

  const onPagesLoaded = useCallback((pages: readonly EmailPage[]) => {
    setSelectedIds((ids) =>
      ids.size ? retainSelectedIds(pages.flatMap((page) => page.items), ids) : ids,
    );
  }, []);
  const emailsQuery = useEmailPagination(
    "list",
    baseQuery,
    ready && accounts.length > 0 && !isDraftsScope && !isOutboxScope,
    onPagesLoaded,
  );
  const { canAct, beginAction } = emailsQuery;
  const selectionMode = !emailsQuery.recovering && selectedIds.size > 0;
  // A sheet opened for the old selection must not submit just the remaining IDs.
  useLayoutEffect(() => {
    setMoveModalVisible(false);
    setBatchMoreVisible(false);
    setSnoozeRequest(null);
    setTagPickerRequest(null);
  }, [canAct, selectedIds]);

  // Android hardware / gesture back closes multi-select cleanly
  useEffect(() => {
    if (Platform.OS !== "android" || !selectionMode) return;
    const sub = BackHandler.addEventListener("hardwareBackPress", () => {
      setSelectedIds(new Set());
      return true;
    });
    return () => sub.remove();
  }, [selectionMode]);

  const activeOutboxQuery = useQuery({
    queryKey: ["outbox", "active"],
    queryFn: () => mobileClient.outboxList({ accountId: null, includeAll: false }),
    enabled: ready && accounts.length > 0,
  });

  const draftsQuery = useQuery({
    queryKey: ["drafts", draftsScopeAccountId],
    queryFn: () => mobileClient.draftsList(draftsScopeAccountId),
    enabled:
      ready && accounts.length > 0 && (isDraftsScope || isRemoteDraftsFolder),
  });

  const allDraftsForScopeQuery = useQuery({
    queryKey: ["drafts", null],
    queryFn: () => mobileClient.draftsList(null),
    enabled:
      ready &&
      isDraftsScope &&
      draftsScopeAccountId !== null &&
      remoteAccounts.length > 1,
  });

  const draftCountsByAccount = useMemo(() => {
    if (!isDraftsScope) return null;
    const source =
      draftsScopeAccountId === null
        ? draftsQuery.data
        : allDraftsForScopeQuery.data;
    if (!source) return null;
    const counts = new Map<string, number>();
    for (const draft of source) {
      counts.set(draft.accountId, (counts.get(draft.accountId) ?? 0) + 1);
    }
    return counts;
  }, [
    allDraftsForScopeQuery.data,
    draftsQuery.data,
    draftsScopeAccountId,
    isDraftsScope,
  ]);

  const activeOutboxItems = useMemo(
    () => filterVisibleOutboxItems(activeOutboxQuery.data ?? []),
    [activeOutboxQuery.data],
  );
  const visibleOutboxItems = useMemo(() => {
    if (scope.kind === "outbox" && scope.accountId) {
      return activeOutboxItems.filter((item) => item.accountId === scope.accountId);
    }
    return activeOutboxItems;
  }, [activeOutboxItems, scope]);
  const selectedOutboxItem = useMemo(
    () =>
      selectedOutboxId
        ? (activeOutboxItems.find((item) => item.id === selectedOutboxId) ?? null)
        : null,
    [activeOutboxItems, selectedOutboxId],
  );
  const attentionOutboxItems = useMemo(
    () => activeOutboxItems.filter(isAttentionOutboxItem),
    [activeOutboxItems],
  );
  const hasSendableAccount = useMemo(
    () => accounts.some(canAccountSend),
    [accounts],
  );
  const filteredDrafts = useMemo(() => draftsQuery.data ?? [], [draftsQuery.data]);

  const emails = useMemo(
    () => emailsQuery.data?.pages.flatMap((page) => page.items) ?? [],
    [emailsQuery.data],
  );

  const groupByDate = settings?.settings.appearance.groupByDate ?? true;
  const weekStartsOn = settings?.settings.appearance.weekStartsOn ?? "monday";
  const showDividers = settings?.settings.appearance.listDividers ?? false;
  const showOfflineMarker =
    settings?.settings.appearance.showOfflineMarker ?? true;
  const listDensity: ListDensity =
    settings?.settings.appearance.listDensity ?? "default";
  const previewLines: PreviewLines =
    settings?.settings.appearance.previewLines ?? "two";
  const mailboxLabel: MailboxLabel =
    settings?.settings.appearance.mailboxLabel ?? "name";

  const verificationCodes = useListVerificationCodes(
    ready && accounts.length > 0 && !isDraftsScope && !isOutboxScope,
  );
  const previewLinesRef = useRef<PreviewLines>(previewLines);
  previewLinesRef.current = previewLines;
  const requestOtpVisibleRef = useRef(verificationCodes.requestVisible);
  requestOtpVisibleRef.current = verificationCodes.requestVisible;

  const swipeLeftAction = normalizeMobileSwipeAction(
    settings?.settings.mail.swipeLeft,
    "archive",
  );
  const swipeRightAction = normalizeMobileSwipeAction(
    settings?.settings.mail.swipeRight,
    "read",
  );

  const rows = useMemo(
    () => buildGroupedMailRows(emails, groupByDate, weekStartsOn),
    [emails, groupByDate, weekStartsOn],
  );

  const headerTitle = useMemo(
    () => resolveScopeDisplayTitle(scope, t),
    [scope, t],
  );

  const scopeAccountId = useMemo(() => {
    switch (scope.kind) {
      case "folder":
        return scope.accountId;
      case "unread":
      case "starred":
      case "snoozed":
      case "setAside":
      case "archived":
      case "drafts":
      case "outbox":
        return scope.accountId ?? null;
      default:
        return null;
    }
  }, [scope]);

  const accountScopeSpec = useMemo(
    () =>
      resolveMobileAccountScopeSpec({
        scope,
        remoteAccounts,
        foldersByAccount,
        partitionedByAccount,
        draftCountsByAccount,
        activeOutboxItems,
        allAccountsLabel: t("mail:accountScope.allAccounts", {
          defaultValue: "All accounts",
        }),
        resolveFolderLabel: (folder) => accountFolderLabel(folder, t),
      }),
    [
      activeOutboxItems,
      draftCountsByAccount,
      foldersByAccount,
      partitionedByAccount,
      remoteAccounts,
      scope,
      t,
    ],
  );

  const invalidateMail = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ["emails"] });
    void queryClient.invalidateQueries({ queryKey: ["folders"] });
    void queryClient.invalidateQueries({ queryKey: ["tags"] });
    void queryClient.invalidateQueries({ queryKey: ["drafts"] });
    void queryClient.invalidateQueries({ queryKey: ["outbox"] });
  }, [queryClient]);

  // Keep native pull-to-refresh active until manually woken sync rounds settle
  // (routine background / IDLE sync never sets `manualSyncSession`).
  useEffect(() => {
    if (!manualSyncSession) return;
    const now = Date.now();
    if (isManualSyncSessionSettled(manualSyncSession, syncStates, now)) {
      setManualSyncSession(null);
      invalidateMail();
      return;
    }
    const delay = nextManualSyncWakeDelayMs(manualSyncSession, syncStates, now);
    if (delay === null) {
      setManualSyncSession(null);
      invalidateMail();
      return;
    }
    const timer = setTimeout(() => {
      setManualSyncClock(Date.now());
    }, delay);
    return () => clearTimeout(timer);
  }, [invalidateMail, manualSyncClock, manualSyncSession, syncStates]);

  const refreshAll = useCallback(async () => {
    if (scope.kind === "drafts") {
      setLocalRefreshing(true);
      try {
        await queryClient.invalidateQueries({ queryKey: ["drafts"] });
      } finally {
        setLocalRefreshing(false);
      }
      return;
    }
    if (scope.kind === "outbox") {
      setLocalRefreshing(true);
      try {
        await queryClient.invalidateQueries({ queryKey: ["outbox"] });
      } finally {
        setLocalRefreshing(false);
      }
      return;
    }

    const candidates = scopeAccountId
      ? [accountsById.get(scopeAccountId)].filter((acc): acc is NonNullable<typeof acc> => Boolean(acc))
      : accounts;
    const eligibleIds = candidates
      .filter(
        (acc) =>
          acc.authentication.kind !== "local" &&
          classifyAccountAttention(acc).kind === "ok",
      )
      .map((acc) => acc.id);

    if (eligibleIds.length === 0) {
      setLocalRefreshing(true);
      try {
        await queryClient.invalidateQueries({ queryKey: ["emails"] });
        await queryClient.invalidateQueries({ queryKey: ["folders"] });
        await queryClient.invalidateQueries({ queryKey: ["tags"] });
        await queryClient.invalidateQueries({ queryKey: ["outbox"] });
      } finally {
        setLocalRefreshing(false);
      }
      return;
    }

    const now = Date.now();
    setManualSyncClock(now);
    setManualSyncSession(
      createManualSyncSession(eligibleIds, syncStatesRef.current, now),
    );
    await Promise.allSettled(
      eligibleIds.map((id) => mobileClient.accountsRefreshSync(id)),
    );
  }, [accounts, accountsById, queryClient, scope.kind, scopeAccountId]);

  const handleOpenCompose = useCallback(() => {
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    const preferredAccount = scopeAccountId
      ? accountsById.get(scopeAccountId)
      : undefined;
    const preferredAccountId =
      preferredAccount && canAccountSend(preferredAccount)
        ? preferredAccount.id
        : undefined;
    router.push(
      preferredAccountId
        ? { pathname: "/compose", params: { accountId: preferredAccountId } }
        : "/compose",
    );
  }, [accountsById, router, scopeAccountId]);

  const handleDeleteDraft = useCallback(
    (draft: DraftSummary) => {
      if (busyActionId) return;
      Alert.alert(
        t("mail:draftsView.deleteConfirmTitle", {
          defaultValue: "Delete draft?",
        }),
        t("mail:draftsView.deleteConfirmMessage", {
          defaultValue: "This unsent draft cannot be recovered after deletion.",
        }),
        [
          {
            text: t("common:cancel", { defaultValue: "Cancel" }),
            style: "cancel",
          },
          {
            text: t("mail:actions.delete", { defaultValue: "Delete" }),
            style: "destructive",
            onPress: () => {
              setBusyActionId(draft.id);
              void mobileClient
                .draftDelete(draft.id)
                .then(() => {
                  invalidateMail();
                  showToast(
                    t("mail:draftsView.deleted", {
                      defaultValue: "Draft deleted",
                    }),
                  );
                })
                .catch((error: unknown) => {
                  showToast(formatMobileError(error, t));
                })
                .finally(() => setBusyActionId(null));
            },
          },
        ],
      );
    },
    [busyActionId, invalidateMail, showToast, t],
  );

  const handleSendOrRetryQueuedOutbox = useCallback(
    async (item: OutboxItem, mode: "sendNow" | "retryNow") => {
      if (busyActionId) return;
      setBusyActionId(item.id);
      try {
        if (mode === "retryNow") {
          await mobileClient.outboxRetryNow(item.id);
        } else {
          await mobileClient.outboxSendNow(item.id);
        }
        invalidateMail();
        showToast(
          mode === "retryNow"
            ? t("mail:outboxView.requeued", {
                defaultValue: "Re-queued for sending",
              })
            : t("mail:outboxView.sendingNowToast", {
                defaultValue: "Sending now",
              }),
        );
      } catch (error: unknown) {
        invalidateMail();
        if (error instanceof MailxApiError && error.code === "alreadySending") {
          showToast(
            t("mail:outboxView.alreadySending", {
              defaultValue: "Sending has already started",
            }),
          );
        } else {
          showToast(formatMobileError(error, t));
        }
      } finally {
        setBusyActionId(null);
      }
    },
    [busyActionId, invalidateMail, showToast, t],
  );

  const handleRetryFailedOutboxItem = useCallback(
    async (item: OutboxItem) => {
      if (busyActionId) return;
      setBusyActionId(item.id);
      try {
        if (item.state === "failed" && item.draftId) {
          const draft = await mobileClient.draftGet(item.draftId);
          await mobileClient.outboxQueueSend({
            draftId: draft.id,
            expectedRevision: draft.revision,
            clientMutationId: generateUuidV4(),
          });
          invalidateMail();
          showToast(
            t("mail:outboxView.requeued", {
              defaultValue: "Re-queued for sending",
            }),
          );
        } else if (item.state === "accepted" && item.copyStatus === "failed") {
          await mobileClient.outboxRetrySentCopy(item.id);
          invalidateMail();
          showToast(
            t("mail:outboxView.copyRetried", {
              defaultValue: "Retrying Sent copy",
            }),
          );
        }
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      } finally {
        setBusyActionId(null);
      }
    },
    [busyActionId, invalidateMail, showToast, t],
  );

  const handleCancelScheduledOutbox = useCallback(
    async (item: OutboxItem) => {
      if (busyActionId) return;
      setBusyActionId(item.id);
      try {
        await mobileClient.outboxCancel(item.id);
        invalidateMail();
        showToast(
          t("mail:outboxView.scheduleCanceled", {
            defaultValue: "Scheduled send canceled and moved back to Drafts",
          }),
        );
      } catch (error: unknown) {
        invalidateMail();
        if (error instanceof MailxApiError && error.code === "alreadySending") {
          showToast(
            t("mail:outboxView.alreadySending", {
              defaultValue: "Sending has already started",
            }),
          );
        } else {
          showToast(formatMobileError(error, t));
        }
      } finally {
        setBusyActionId(null);
      }
    },
    [busyActionId, invalidateMail, showToast, t],
  );

  const handleCancelAndEditOutbox = useCallback(
    async (item: OutboxItem) => {
      if (busyActionId) return;
      setBusyActionId(item.id);
      try {
        const cancelled = await mobileClient.outboxCancel(item.id);
        invalidateMail();
        if (cancelled.draftId) {
          router.push({
            pathname: "/compose",
            params: { draftId: cancelled.draftId },
          });
        }
      } catch (error: unknown) {
        invalidateMail();
        if (error instanceof MailxApiError && error.code === "alreadySending") {
          showToast(
            t("mail:outboxView.alreadySending", {
              defaultValue: "Sending has already started",
            }),
          );
        } else {
          showToast(formatMobileError(error, t));
        }
      } finally {
        setBusyActionId(null);
      }
    },
    [busyActionId, invalidateMail, router, showToast, t],
  );

  const handleEditFailedOutbox = useCallback(
    (item: OutboxItem) => {
      if (!item.draftId) return;
      router.push({
        pathname: "/compose",
        params: { draftId: item.draftId },
      });
    },
    [router],
  );

  const handleDeleteOutboxItem = useCallback(
    (item: OutboxItem) => {
      if (busyActionId) return;
      const isQueued = item.state === "queued";
      const title = isQueued
        ? t("mail:outboxView.deleteQueuedTitle", {
            defaultValue: "Delete this scheduled message?",
          })
        : t("mail:outboxView.deleteConfirmTitle", {
            defaultValue: "Remove outbox item & draft?",
          });
      const message = isQueued
        ? t("mail:outboxView.deleteQueuedDescription", {
            defaultValue:
              "Scheduled sending will be canceled, and both the message and its draft will be permanently deleted.",
          })
        : item.draftId
          ? t("mail:outboxView.deleteConfirmMessage", {
              defaultValue:
                "Removing this outbox item also permanently deletes its draft.",
            })
          : t("mail:outboxView.deleteFailedNoDraftDescription", {
              defaultValue:
                "This item will be permanently removed from the outbox.",
            });
      Alert.alert(title, message, [
        {
          text: t("common:cancel", { defaultValue: "Cancel" }),
          style: "cancel",
        },
        {
          text: t("mail:actions.delete", { defaultValue: "Delete" }),
          style: "destructive",
          onPress: () => {
            setBusyActionId(item.id);
            const op =
              item.state === "failed"
                ? mobileClient.outboxDeleteFailed(item.id)
                : mobileClient.outboxDelete(item.id);
            void op
              .then(() => {
                invalidateMail();
                showToast(
                  t("mail:outboxView.deleted", {
                    defaultValue: "Outbox item removed",
                  }),
                );
              })
              .catch((error: unknown) => {
                showToast(formatMobileError(error, t));
              })
              .finally(() => setBusyActionId(null));
          },
        },
      ]);
    },
    [busyActionId, invalidateMail, showToast, t],
  );

  const handleResolveUnknownOutbox = useCallback(
    async (item: OutboxItem, resolution: "markSent" | "resend") => {
      if (busyActionId) return;
      setBusyActionId(item.id);
      try {
        await mobileClient.outboxResolveUnknown({
          id: item.id,
          resolution,
          clientMutationId: generateUuidV4(),
        });
        invalidateMail();
        showToast(
          resolution === "markSent"
            ? t("mail:outboxView.markedSent", {
                defaultValue: "Marked as sent",
              })
            : t("mail:outboxView.requeued", {
                defaultValue: "Re-queued for sending",
              }),
        );
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      } finally {
        setBusyActionId(null);
      }
    },
    [busyActionId, invalidateMail, showToast, t],
  );

  const confirmResolveUnknownResend = useCallback(
    (item: OutboxItem) => {
      if (busyActionId) return;
      Alert.alert(
        t("mail:outboxView.resendConfirmTitle", {
          defaultValue: "Are you sure this message was not sent?",
        }),
        t("mail:outboxView.resendConfirmMessage", {
          defaultValue:
            "If the server already received it, the recipient may get two copies. Resending reuses the same Message-ID.",
        }),
        [
          {
            text: t("common:cancel", { defaultValue: "Cancel" }),
            style: "cancel",
          },
          {
            text: t("mail:outboxView.resend", { defaultValue: "Resend" }),
            style: "destructive",
            onPress: () => void handleResolveUnknownOutbox(item, "resend"),
          },
        ],
      );
    },
    [busyActionId, handleResolveUnknownOutbox, t],
  );

  const handleRetryAllFailedOutbox = useCallback(async () => {
    if (busyActionId) return;
    const retryable = attentionOutboxItems.filter(
      (item) =>
        (item.state === "failed" && item.draftId) ||
        (item.state === "accepted" && item.copyStatus === "failed"),
    );
    if (retryable.length === 0) {
      setScope({ kind: "outbox" });
      return;
    }
    setBusyActionId("retry-all");
    try {
      for (const item of retryable) {
        if (item.state === "failed" && item.draftId) {
          const draft = await mobileClient.draftGet(item.draftId);
          await mobileClient.outboxQueueSend({
            draftId: draft.id,
            expectedRevision: draft.revision,
            clientMutationId: generateUuidV4(),
          });
        } else if (item.state === "accepted" && item.copyStatus === "failed") {
          await mobileClient.outboxRetrySentCopy(item.id);
        }
      }
      showToast(
        t("mail:outboxView.requeued", {
          defaultValue: "Re-queued for sending",
        }),
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    } finally {
      invalidateMail();
      setBusyActionId(null);
    }
  }, [attentionOutboxItems, busyActionId, invalidateMail, setScope, showToast, t]);

  const handleToggleSelection = useCallback((email: EmailSummary) => {
    if (canAct()) setSelectedIds((prev) => toggleRowSelectionIds(prev, email));
  }, [canAct]);

  const handleRowPress = useCallback(
    (email: EmailSummary) => {
      if (selectionMode) {
        handleToggleSelection(email);
        return;
      }
      router.push(
        useServerArchive
          ? `/email/${encodeURIComponent(email.id)}?serverArchive=1`
          : `/email/${encodeURIComponent(email.id)}`,
      );
    },
    [selectionMode, handleToggleSelection, router, useServerArchive],
  );

  const executeDelete = useCallback(
    async (ids: string[], confirmation?: () => boolean) => {
      if (confirmation && !confirmation()) return;
      const stillValid = confirmation ?? beginAction(ids);
      if (!stillValid) return;
      try {
        const result = await mobileClient.emailDelete(ids, {
          confirmedPermanent: Boolean(confirmation),
          partial: ids.length > 1,
        });
        invalidateMail();
        if (canAct()) setSelectedIds(new Set());
        showToast(
          result.permanent
            ? t("mail:deletedPermanently", { defaultValue: "Deleted permanently" })
            : t("mail:movedToTrash", { defaultValue: "Moved to Trash" }),
          result.permanent
            ? undefined
            : {
                onUndo: async () => {
                  await mobileClient.emailUndoDelete(result.batchId);
                  invalidateMail();
                },
              },
        );
      } catch (error: unknown) {
        if (
          error instanceof MailxApiError &&
          error.code === "confirmationRequired"
        ) {
          if (!stillValid()) return;
          Alert.alert(
            t("mail:permanentDeleteTitle", {
              defaultValue: "Delete permanently?",
            }),
            t("mail:permanentDeleteMessage", {
              defaultValue:
                "These messages cannot be recovered after permanent deletion.",
            }),
            [
              {
                text: t("common:cancel", { defaultValue: "Cancel" }),
                style: "cancel",
              },
              {
                text: t("mail:actions.delete", { defaultValue: "Delete" }),
                style: "destructive",
                onPress: () => void executeDelete(ids, stillValid),
              },
            ],
          );
          return;
        }
        showToast(formatMobileError(error, t));
      }
    },
    [beginAction, canAct, invalidateMail, showToast, t],
  );

  const handleSwipeAction = useCallback(
    async (email: EmailSummary, action: SupportedMobileSwipeAction) => {
      const members = resolveRowMembers(email);
      if (!canAct(members.map((member) => member.id))) return;
      const serverMembers = members.filter((member) => !member.localOnly);
      try {
        switch (action) {
          case "read": {
            if (serverMembers.length === 0) return;
            const wanted = serverMembers.some((member) => !member.isRead);
            if (serverMembers.length === 1) {
              await mobileClient.emailSetFlag(
                serverMembers[0].id,
                "read",
                wanted,
              );
            } else {
              await mobileClient.emailsSetFlag(
                serverMembers.map((member) => member.id),
                "read",
                wanted,
              );
            }
            invalidateMail();
            break;
          }
          case "star": {
            if (serverMembers.length === 0) return;
            const anyStarred = serverMembers.some((member) => member.isStarred);
            if (anyStarred) {
              const starredIds = serverMembers
                .filter((member) => member.isStarred)
                .map((member) => member.id);
              if (starredIds.length === 1) {
                await mobileClient.emailSetFlag(starredIds[0], "starred", false);
              } else {
                await mobileClient.emailsSetFlag(starredIds, "starred", false);
              }
            } else {
              await mobileClient.emailSetFlag(
                serverMembers[0].id,
                "starred",
                true,
              );
            }
            invalidateMail();
            break;
          }
          case "archive": {
            if (serverMembers.length === 0) return;
            const serverIds = serverMembers.map((member) => member.id);
            const unarchiving =
              scope.kind === "archived" ||
              (scope.kind === "folder" && scope.folderRole === "archive") ||
              serverMembers.every((member) =>
                isArchivedOrInArchiveFolder(member, allFolders, useServerArchive),
              );
            const outcome = unarchiving
              ? await mobileClient.emailUnarchive(
                  serverIds,
                  serverIds.length > 1,
                )
              : await mobileClient.emailArchive(
                  serverIds,
                  serverIds.length > 1,
                );
            invalidateMail();
            showToast(
              unarchiving
                ? t("mail:movedToInbox", { defaultValue: "Moved to Inbox" })
                : t("mail:archivedSuccess", { defaultValue: "Archived" }),
              outcome.undoToken
                ? {
                    onUndo: async () => {
                      await mobileClient.emailUndoArchive(outcome.undoToken!);
                      invalidateMail();
                    },
                  }
                : undefined,
            );
            break;
          }
          case "snooze": {
            if (serverMembers.length === 0) return;
            const ids = serverMembers.map((member) => member.id);
            if (!beginAction(ids)) return;
            setSnoozeRequest({
              ids,
              currentUntil: email.snoozedUntil ?? null,
              isSetAside: scope.kind === "setAside",
            });
            break;
          }
          case "setAside": {
            if (serverMembers.length === 0) return;
            const serverIds = serverMembers.map((member) => member.id);
            const unsetting = scope.kind === "setAside";
            const outcome = unsetting
              ? await mobileClient.emailUnsetAside(
                  serverIds,
                  serverIds.length > 1,
                )
              : await mobileClient.emailSetAside(
                  serverIds,
                  serverIds.length > 1,
                );
            invalidateMail();
            if (outcome.changedCount > 0) {
              showToast(
                unsetting
                  ? outcome.changedCount > 1
                    ? t("mail:snooze.unsetAsideBatch", {
                        count: outcome.changedCount,
                        defaultValue: `Returned ${outcome.changedCount} messages to Inbox`,
                      })
                    : t("mail:snooze.unsetAsideDone", {
                        defaultValue: "Returned to Inbox",
                      })
                  : outcome.changedCount > 1
                    ? t("mail:snooze.setAsideBatch", {
                        count: outcome.changedCount,
                        defaultValue: `Set aside ${outcome.changedCount} messages`,
                      })
                    : t("mail:snooze.setAsideDone", {
                        defaultValue: "Set aside",
                      }),
                outcome.undoToken
                  ? {
                      onUndo: async () => {
                        await mobileClient.emailUndoSetAside(outcome.undoToken!);
                        invalidateMail();
                      },
                    }
                  : undefined,
              );
            } else {
              showToast(
                t("mail:snooze.onlyInboxHint", {
                  defaultValue:
                    "Only messages in Inbox can be snoozed or set aside",
                }),
              );
            }
            break;
          }
          case "delete":
            await executeDelete(members.map((member) => member.id));
            break;
        }
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      }
    },
    [
      allFolders,
      beginAction,
      canAct,
      executeDelete,
      invalidateMail,
      scope,
      showToast,
      t,
      useServerArchive,
    ],
  );

  const selectedMembers = useMemo(
    () => collectSelectedMembers(emails, selectedIds),
    [emails, selectedIds],
  );

  const selectedAccountId = useMemo(() => {
    const uniqueAccounts = new Set(selectedMembers.map((m) => m.accountId));
    return uniqueAccounts.size === 1
      ? (selectedMembers[0]?.accountId ?? null)
      : null;
  }, [selectedMembers]);

  const canUseSelection = () =>
    selectedMembers.length === selectedIds.size && canAct([...selectedIds]);

  const handleBatchFlag = async (flag: "read" | "starred") => {
    if (!canUseSelection()) return;
    const serverMembers = selectedMembers.filter((member) => !member.localOnly);
    if (serverMembers.length === 0) {
      setSelectedIds(new Set());
      return;
    }
    const wanted =
      flag === "read"
        ? serverMembers.some((member) => !member.isRead)
        : serverMembers.some((member) => !member.isStarred);
    try {
      await mobileClient.emailsSetFlag(
        serverMembers.map((member) => member.id),
        flag,
        wanted,
      );
      invalidateMail();
      if (canAct()) setSelectedIds(new Set());
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleBatchArchive = async () => {
    if (!canUseSelection()) return;
    const serverMembers = selectedMembers.filter((member) => !member.localOnly);
    if (serverMembers.length === 0) {
      setSelectedIds(new Set());
      return;
    }
    const ids = serverMembers.map((member) => member.id);
    const unarchiving =
      scope.kind === "archived" ||
      (scope.kind === "folder" && scope.folderRole === "archive") ||
      serverMembers.every((member) =>
        isArchivedOrInArchiveFolder(member, allFolders, useServerArchive),
      );
    try {
      const outcome = unarchiving
        ? await mobileClient.emailUnarchive(ids, true)
        : await mobileClient.emailArchive(ids, true);
      invalidateMail();
      if (canAct()) setSelectedIds(new Set());
      showToast(
        unarchiving
          ? t("mail:movedToInbox", { defaultValue: "Moved to Inbox" })
          : t("mail:archivedSuccess", { defaultValue: "Archived" }),
        outcome.undoToken
          ? {
              onUndo: async () => {
                await mobileClient.emailUndoArchive(outcome.undoToken!);
                invalidateMail();
              },
            }
          : undefined,
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleBatchMove = async (target: Folder) => {
    if (!canUseSelection()) return;
    const serverMembers = selectedMembers.filter((member) => !member.localOnly);
    setMoveModalVisible(false);
    if (serverMembers.length === 0) {
      setSelectedIds(new Set());
      return;
    }
    const ids = serverMembers.map((member) => member.id);
    try {
      const moved = await mobileClient.emailMove(ids, target.id, true);
      invalidateMail();
      if (canAct()) setSelectedIds(new Set());
      showToast(
        t("mail:movedToFolder", {
          folder: target.name,
          defaultValue: `Moved to ${target.name}`,
        }),
        moved.undoable
          ? {
              onUndo: async () => {
                await mobileClient.emailUndoMove(moved.batchId);
                invalidateMail();
              },
            }
          : undefined,
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleMarkScopeRead = async () => {
    try {
      let changedCount = 0;
      if (scope.kind === "unread") {
        const targetIds = scope.accountId
          ? [scope.accountId]
          : accounts.map((a) => a.id);
        const results = await Promise.all(
          targetIds.map((accountId) =>
            mobileClient.mailMarkScopeRead({
              kind: "account",
              accountId,
            }),
          ),
        );
        changedCount = results.reduce((sum, res) => sum + res.changedCount, 0);
      } else {
        let markScope: MarkReadScope | null = null;
        if (scope.kind === "unifiedInbox") {
          markScope = { kind: "unifiedRole", role: "inbox" };
        } else if (
          scope.kind === "unified" &&
          scope.role !== "sent"
        ) {
          markScope = { kind: "unifiedRole", role: scope.role };
        } else if (
          scope.kind === "folder" &&
          scope.folderRole !== "sent" &&
          scope.folderRole !== "drafts"
        ) {
          markScope = { kind: "folder", folderId: scope.folderId };
        } else if (scope.kind === "archived") {
          markScope = {
            kind: "archived",
            accountId: scope.accountId ?? null,
          };
        } else if (scope.kind === "tag") {
          markScope = { kind: "tag", tagId: scope.tagId };
        }
        if (!markScope) return;
        const outcome = await mobileClient.mailMarkScopeRead(markScope);
        changedCount = outcome.changedCount;
      }

      if (Platform.OS === "ios") {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      }
      invalidateMail();
      if (changedCount > 0) {
        showToast(
          t("mail:markedAllRead", {
            count: changedCount,
            defaultValue: `Marked ${changedCount} read`,
          }),
        );
      }
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleViewableItemsChanged = useRef(
    ({ viewableItems }: { viewableItems: { item: MailListRowItem }[] }) => {
      const visibleEmails = viewableItems
        .map((v) => v.item)
        .filter(
          (item): item is Extract<MailListRowItem, { kind: "email" }> =>
            item.kind === "email",
        );

      if (previewLinesRef.current !== "none") {
        const missingIds = visibleEmails
          .filter((item) => item.email.previewState === "missing")
          .map((item) => item.email.id);

        if (missingIds.length > 0) {
          if (previewDebounceRef.current) {
            clearTimeout(previewDebounceRef.current);
          }
          previewDebounceRef.current = setTimeout(() => {
            void mobileClient
              .emailRequestPreviews(missingIds)
              .catch(() => undefined);
          }, 250);
        }
      }

      const otpTargets = visibleEmails
        .filter((item) => !item.email.localOnly)
        .map((item) => ({
          emailId: item.email.id,
          bodyState: item.email.bodyState,
        }));
      if (otpDebounceRef.current) {
        clearTimeout(otpDebounceRef.current);
      }
      otpDebounceRef.current = setTimeout(() => {
        requestOtpVisibleRef.current(otpTargets);
      }, 250);
    },
  ).current;

  const scopeAccount = useMemo(
    () => (scopeAccountId ? accountsById.get(scopeAccountId) ?? null : null),
    [accountsById, scopeAccountId],
  );

  const actionableUnreadCount = useMemo(() => {
    const allFolders = folderQueries.flatMap((q) => q.data ?? []);
    if (
      scope.kind === "unifiedInbox" ||
      (scope.kind === "unified" && scope.role === "inbox")
    ) {
      let sum = 0;
      let known = false;
      for (const f of allFolders) {
        if (countsUnread(f) && !f.hidden && f.countsKnown && f.role === "inbox") {
          known = true;
          sum += f.unreadCount;
        }
      }
      return known ? sum : null;
    }
    if (
      scope.kind === "unified" &&
      (scope.role === "junk" || scope.role === "trash")
    ) {
      let sum = 0;
      let known = false;
      for (const f of allFolders) {
        if (f.selectable && !f.hidden && f.countsKnown && f.role === scope.role) {
          known = true;
          sum += f.unreadCount;
        }
      }
      return known ? sum : null;
    }
    if (scope.kind === "unread") {
      let sum = 0;
      let known = false;
      for (const f of allFolders) {
        if (scope.accountId && f.accountId !== scope.accountId) continue;
        if (countsUnread(f) && !f.hidden && f.countsKnown) {
          known = true;
          sum += f.unreadCount;
        }
      }
      return known ? sum : null;
    }
    if (scope.kind === "archived") {
      let sum = 0;
      let hasAny = false;
      for (const f of allFolders) {
        if (scope.accountId && f.accountId !== scope.accountId) continue;
        hasAny = true;
        sum += f.archivedUnreadCount;
      }
      return hasAny ? sum : null;
    }
    if (scope.kind === "folder") {
      const folder = allFolders.find((f) => f.id === scope.folderId);
      if (!folder || !folder.countsKnown) {
        return null;
      }
      return folder.role === "sent" || folder.role === "drafts"
        ? 0
        : folder.unreadCount;
    }
    return null;
  }, [folderQueries, scope]);

  const openDrawerFromEdge = useCallback(() => {
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    setDrawerOpen(true);
  }, []);

  const leftEdgeSwipeGesture = useMemo(
    () =>
      Gesture.Pan()
        .maxPointers(1)
        .activeOffsetX(18)
        .failOffsetX(-10)
        .failOffsetY([-10, 10])
        .onEnd((event) => {
          if (event.translationX > 36 || event.velocityX > 350) {
            runOnJS(openDrawerFromEdge)();
          }
        }),
    [openDrawerFromEdge],
  );

  const activeTagId = scope.kind === "tag" ? scope.tagId : null;
  const isSnoozedView = scope.kind === "snoozed";
  const isSetAsideView = scope.kind === "setAside";
  const isArchivedView = scope.kind === "archived";
  const tagIndicator: TagIndicatorStyle =
    settings?.settings.appearance.tagIndicator ?? "dotAndName";
  const listExtraData = useMemo(
    () => ({
      selectedIds,
      selectionMode,
      mailboxLabel,
      tagIndicator,
      listDensity,
      previewLines,
      showDividers,
      showOfflineMarker,
      groupByDate,
      tagsById,
      activeTagId,
      otpVersion: verificationCodes.versionKey,
    }),
    [
      selectedIds,
      selectionMode,
      mailboxLabel,
      tagIndicator,
      listDensity,
      previewLines,
      showDividers,
      showOfflineMarker,
      groupByDate,
      tagsById,
      activeTagId,
      verificationCodes.versionKey,
    ],
  );

  if (!bootstrapped && !initError) {
    return (
      <View style={[styles.container, { backgroundColor: palette.surface }]} />
    );
  }

  if (initError) {
    return (
      <View
        style={[
          styles.centered,
          styles.errorPad,
          { backgroundColor: palette.surface },
        ]}
      >
        <Ionicons
          name="alert-circle-outline"
          size={42}
          color={palette.destructive}
        />
        <Text style={[styles.emptyTitle, { color: palette.text }]}>
          {t("common:startupFailed", { defaultValue: "Unable to start MailX" })}
        </Text>
        <Text style={[styles.emptyBody, { color: palette.textMuted }]}>
          {initError}
        </Text>
        <GlassButton
          variant="primary"
          onPress={retryInit}
          label={t("common:retry", { defaultValue: "Retry" })}
          accessibilityLabel={t("common:retry", { defaultValue: "Retry" })}
        />
      </View>
    );
  }

  const isSentFolder =
    (scope.kind === "folder" && scope.folderRole === "sent") ||
    (scope.kind === "unified" && scope.role === "sent");

  const supportsMarkAllRead =
    scope.kind !== "starred" &&
    scope.kind !== "snoozed" &&
    scope.kind !== "setAside" &&
    !isDraftsScope &&
    !isOutboxScope &&
    !isSentFolder &&
    !(scope.kind === "folder" && scope.folderRole === "drafts");

  const showMarkAllRead =
    accounts.length > 0 &&
    supportsMarkAllRead &&
    (actionableUnreadCount !== null
      ? actionableUnreadCount > 0
      : emails.some((e) => !e.isRead));
  const showFilterButton =
    accounts.length > 0 && !isDraftsScope && !isOutboxScope;
  const showSearchButton = accounts.length > 0 && !isOutboxScope;
  const rightHeaderCount =
    (showMarkAllRead ? 1 : 0) +
    (showFilterButton ? 1 : 0) +
    (showSearchButton ? 1 : 0);
  const leftButtonWidth = 36;
  const rightButtonsWidth =
    rightHeaderCount === 0
      ? 0
      : rightHeaderCount * 36 + (rightHeaderCount - 1) * 5;
  const titleBalanceBasis = Math.max(0, rightButtonsWidth - leftButtonWidth);

  const filterButtonEl = showFilterButton ? (
    <GlassButton
      key="filter"
      compact
      variant="nav"
      active={activeFilterCount > 0}
      onPress={() => {
        if (Platform.OS === "ios") {
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        }
        setFilterSheetVisible(true);
      }}
      accessibilityLabel={
        activeFilterCount > 0
          ? t("mail:filterSheet.buttonActiveLabel", {
              count: activeFilterCount,
              defaultValue: `Filter (${activeFilterCount} active)`,
            })
          : t("mail:filterSheet.buttonLabel", { defaultValue: "Filter" })
      }
      icon={
        <View style={styles.filterIconWrap}>
          <Ionicons
            name={activeFilterCount > 0 ? "filter" : "filter-outline"}
            size={18}
            color={
              activeFilterCount > 0 ? palette.controlActiveText : palette.text
            }
          />
          {activeFilterCount > 0 ? (
            <View
              style={[
                styles.filterActiveDot,
                { backgroundColor: palette.primary },
              ]}
            />
          ) : null}
        </View>
      }
    />
  ) : null;

  const markAllReadButtonEl = showMarkAllRead ? (
    <GlassButton
      key="mark-read"
      compact
      variant="nav"
      onPress={() => void handleMarkScopeRead()}
      accessibilityLabel={t("mail:actions.markAllRead", {
        defaultValue: "Mark all read",
      })}
      icon={
        <Ionicons
          name="checkmark-done-outline"
          size={18}
          color={palette.text}
        />
      }
    />
  ) : null;

  const searchButtonEl = showSearchButton ? (
    <GlassButton
      key="search"
      compact
      variant="nav"
      onPress={() => {
        if (Platform.OS === "ios") {
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        }
        router.push("/search");
      }}
      accessibilityLabel={t("common:search", {
        defaultValue: "Search",
      })}
      icon={<Ionicons name="search" size={19} color={palette.text} />}
    />
  ) : null;

  const rightHeaderButtons = [
    markAllReadButtonEl,
    filterButtonEl,
    searchButtonEl,
  ].filter(Boolean);

  const showAccountIndicator =
    accounts.length > 1 && !scopeAccount;
  const draftMetrics = getMailRowMetrics(listDensity, previewLines);

  return (
    <View style={[styles.container, { backgroundColor: palette.surface }]}>
      {/* Floating top chrome with Liquid Glass buttons */}
      <View
        style={[
          styles.topBar,
          {
            paddingTop: insets.top + 6,
            backgroundColor: palette.surface,
          },
        ]}
      >
        {selectionMode ? (
          <View style={styles.headerRow}>
            <View style={styles.headerSideLeft}>
              <GlassButton
                compact
                variant="nav"
                onPress={() => setSelectedIds(new Set())}
                accessibilityLabel={t("common:done", { defaultValue: "Done" })}
                icon={<Ionicons name="close" size={20} color={palette.text} />}
              />
            </View>
            <Text
              style={[
                styles.headerTitle,
                styles.selectionTitle,
                { color: palette.text },
              ]}
              numberOfLines={1}
            >
              {t("mail:selectedCount", {
                count: selectedIds.size,
                defaultValue: `${selectedIds.size} selected`,
              })}
            </Text>
            <View style={styles.headerSideRight}>
              <GlassButton
                compact
                onPress={() =>
                  canAct() && setSelectedIds(selectAllRowMemberIds(emails, 500))
                }
                label={t("mail:selectAll", { defaultValue: "All" })}
                accessibilityLabel={t("mail:selectAll", { defaultValue: "All" })}
              />
            </View>
          </View>
        ) : (
          <View style={styles.headerRow}>
            <View style={styles.headerSideLeft}>
              <GlassButton
                compact
                variant="nav"
                onPress={() => setDrawerOpen(true)}
                accessibilityLabel={t("mail:openFolders", {
                  defaultValue: "Open folders",
                })}
                icon={<Ionicons name="menu" size={20} color={palette.text} />}
              />
            </View>

            <View
              style={[
                styles.headerBalanceSpacer,
                { flexBasis: titleBalanceBasis },
              ]}
            />

            <View style={styles.titleBlock}>
              {accountScopeSpec ? (
                <Pressable
                  onPress={() => {
                    if (Platform.OS === "ios") {
                      void Haptics.impactAsync(
                        Haptics.ImpactFeedbackStyle.Light,
                      );
                    }
                    setAccountScopeSheetVisible(true);
                  }}
                  hitSlop={{ top: 6, bottom: 6, left: 12, right: 12 }}
                  accessibilityRole="button"
                  accessibilityLabel={t(
                    "mail:accountScope.switchTriggerLabel",
                    {
                      current: accountScopeSpec.currentSubtitle,
                      defaultValue: `Mailbox scope: ${accountScopeSpec.currentSubtitle}, tap to switch`,
                    },
                  )}
                  style={({ pressed }) => [
                    styles.titleTrigger,
                    pressed
                      ? { backgroundColor: palette.controlBg }
                      : undefined,
                  ]}
                >
                  <Text
                    style={[styles.headerTitle, { color: palette.text }]}
                    numberOfLines={1}
                  >
                    {headerTitle}
                  </Text>
                  <View style={styles.accountSubtitleRow}>
                    {accountScopeSpec.currentColor ? (
                      <View
                        style={[
                          styles.accountSubtitleBar,
                          { backgroundColor: accountScopeSpec.currentColor },
                        ]}
                      />
                    ) : null}
                    <Text
                      style={[
                        styles.accountSubtitleText,
                        { color: palette.textSubtle },
                      ]}
                      numberOfLines={1}
                    >
                      {accountScopeSpec.currentSubtitle}
                    </Text>
                    <Ionicons
                      name="chevron-down"
                      size={11}
                      color={palette.textSubtle}
                    />
                  </View>
                </Pressable>
              ) : (
                <View style={styles.titleTrigger}>
                  <Text
                    style={[styles.headerTitle, { color: palette.text }]}
                    numberOfLines={1}
                  >
                    {headerTitle}
                  </Text>
                  {scopeAccount ? (
                    <View style={styles.accountSubtitleRow}>
                      {scopeAccount.color ? (
                        <View
                          style={[
                            styles.accountSubtitleBar,
                            { backgroundColor: scopeAccount.color },
                          ]}
                        />
                      ) : null}
                      <Text
                        style={[
                          styles.accountSubtitleText,
                          { color: palette.textSubtle },
                        ]}
                        numberOfLines={1}
                      >
                        {scopeAccount.displayName || scopeAccount.emailAddress}
                      </Text>
                    </View>
                  ) : null}
                </View>
              )}
            </View>

            <View style={styles.headerTrailingSpacer} />

            <View style={styles.headerSideRight}>
              {rightHeaderButtons.length >= 2 ? (
                <GlassPillGroup spacing={5}>
                  {rightHeaderButtons}
                </GlassPillGroup>
              ) : (
                rightHeaderButtons
              )}
            </View>
          </View>
        )}
      </View>

      {/* Conditional Active Filter Summary Strip (zero height when no filters active) */}
      {showFilterButton && !selectionMode && activeFilterCount > 0 ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          style={styles.activeFilterStrip}
          contentContainerStyle={styles.activeFilterStripContent}
        >
          <GlassPillGroup spacing={6}>
            {effectiveFilters.unreadOnly ? (
              <GlassButton
                compact
                active
                onPress={() =>
                  setListFilters((prev) => ({ ...prev, unreadOnly: false }))
                }
                label={t("mail:filters.unread", { defaultValue: "Unread" })}
                accessibilityLabel={t("mail:filterSheet.unreadOnly", {
                  defaultValue: "Unread only",
                })}
              />
            ) : null}
            {effectiveFilters.starredOnly ? (
              <GlassButton
                compact
                active
                onPress={() =>
                  setListFilters((prev) => ({ ...prev, starredOnly: false }))
                }
                label={t("mail:nav.starred", { defaultValue: "Starred" })}
                accessibilityLabel={t("mail:filterSheet.starredOnly", {
                  defaultValue: "Starred only",
                })}
              />
            ) : null}
            {effectiveFilters.hasAttachmentOnly ? (
              <GlassButton
                compact
                active
                onPress={() =>
                  setListFilters((prev) => ({
                    ...prev,
                    hasAttachmentOnly: false,
                  }))
                }
                label={t("mail:searchView.hasAttachment", {
                  defaultValue: "Has attachment",
                })}
                accessibilityLabel={t("mail:filterSheet.hasAttachmentOnly", {
                  defaultValue: "Has attachments",
                })}
              />
            ) : null}
            {effectiveFilters.tagIds.map((tagId) => {
              const tag = tagsById.get(tagId);
              if (!tag) return null;
              return (
                <GlassButton
                  key={tagId}
                  compact
                  active
                  onPress={() =>
                    setListFilters((prev) => ({
                      ...prev,
                      tagIds: toggleMailFilterTagId(prev.tagIds, tagId),
                    }))
                  }
                  label={tag.name}
                  accessibilityLabel={tag.name}
                />
              );
            })}
          </GlassPillGroup>
          <GlassButton
            compact
            variant="ghost"
            onPress={() => setListFilters(EMPTY_MAIL_LIST_FILTERS)}
            label={t("common:clear", { defaultValue: "Clear" })}
            accessibilityLabel={t("mail:filterSheet.clearFilters", {
              defaultValue: "Clear filters",
            })}
          />
        </ScrollView>
      ) : null}

      {/* Failed / Unknown Outbox Top Attention Banner */}
      {accounts.length > 0 &&
      !isOutboxScope &&
      attentionOutboxItems.length > 0 ? (
        <View
          style={[
            styles.outboxAlertBanner,
            {
              backgroundColor: palette.destructiveBg,
              borderColor: palette.destructive,
            },
          ]}
        >
          <Ionicons
            name="warning-outline"
            size={18}
            color={palette.destructive}
          />
          <Text
            style={[styles.outboxAlertText, { color: palette.destructive }]}
            numberOfLines={2}
          >
            {t("mail:outboxView.failedBanner", {
              count: attentionOutboxItems.length,
              defaultValue: `${attentionOutboxItems.length} message(s) need attention`,
            })}
          </Text>
          <GlassPillGroup spacing={6}>
            {attentionOutboxItems.some(
              (item) =>
                (item.state === "failed" && item.draftId) ||
                (item.state === "accepted" && item.copyStatus === "failed"),
            ) ? (
              <GlassButton
                compact
                destructive
                disabled={busyActionId !== null}
                onPress={() => void handleRetryAllFailedOutbox()}
                label={t("common:retry", { defaultValue: "Retry" })}
                accessibilityLabel={t("common:retry", { defaultValue: "Retry" })}
              />
            ) : null}
            <GlassButton
              compact
              variant="primary"
              destructive
              onPress={() => setScope({ kind: "outbox" })}
              label={t("mail:outboxView.view", { defaultValue: "View" })}
              accessibilityLabel={t("mail:outboxView.view", {
                defaultValue: "View",
              })}
            />
          </GlassPillGroup>
        </View>
      ) : null}

      {/* Remote Drafts folder hint linking to local MailX drafts */}
      {accounts.length > 0 &&
      isRemoteDraftsFolder &&
      (draftsQuery.data?.length ?? 0) > 0 ? (
        <View
          style={[
            styles.localDraftsBanner,
            {
              backgroundColor: palette.surfaceMuted,
              borderColor: palette.border,
            },
          ]}
        >
          <Ionicons
            name="document-text-outline"
            size={17}
            color={palette.primary}
          />
          <Text
            style={[styles.localDraftsBannerText, { color: palette.text }]}
            numberOfLines={1}
          >
            {t("mail:draftsView.localHint", {
              count: draftsQuery.data!.length,
              defaultValue: `${draftsQuery.data!.length} unsent local draft(s)`,
            })}
          </Text>
          <GlassButton
            compact
            active
            onPress={() =>
              setScope({
                kind: "drafts",
                accountId:
                  scope.kind === "folder" ? scope.accountId : undefined,
              })
            }
            label={t("mail:draftsView.openLocalDrafts", {
              defaultValue: "View Drafts",
            })}
            accessibilityLabel={t("mail:draftsView.openLocalDrafts", {
              defaultValue: "View Drafts",
            })}
          />
        </View>
      ) : null}

      {/* Main mail list, drafts list, outbox list, or empty state */}
      {accounts.length === 0 ? (
        <View style={[styles.centered, styles.errorPad]}>
          <Ionicons
            name="mail-open-outline"
            size={48}
            color={palette.textSubtle}
          />
          <Text style={[styles.emptyTitle, { color: palette.text }]}>
            {t("accounts:emptyTitle", { defaultValue: "Welcome to MailX" })}
          </Text>
          <Text style={[styles.emptyBody, { color: palette.textMuted }]}>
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
          />
        </View>
      ) : isDraftsScope ? (
        draftsQuery.isLoading ? (
          <MailListSkeleton />
        ) : filteredDrafts.length === 0 ? (
          <View style={[styles.centered, styles.errorPad]}>
            <Ionicons
              name="document-text-outline"
              size={44}
              color={palette.textSubtle}
            />
            <Text style={[styles.emptyTitle, { color: palette.text }]}>
              {t("mail:draftsView.empty", { defaultValue: "No local drafts" })}
            </Text>
          </View>
        ) : (
          <ScrollView
            style={styles.flexOne}
            contentContainerStyle={{
              paddingTop: 4,
              paddingBottom: insets.bottom + 96,
            }}
            refreshControl={
              <RefreshControl
                refreshing={refreshing}
                onRefresh={() => void refreshAll()}
                tintColor={palette.primary}
              />
            }
          >
            {filteredDrafts.map((draft, idx) => {
              const acc = accountsById.get(draft.accountId);
              const firstRecipient = draft.to[0];
              const recipientsLabel =
                draft.to.length > 0
                  ? draft.to.map((r) => r.name || r.address).join(", ")
                  : t("mail:draftsView.noRecipients", {
                      defaultValue: "(No recipients)",
                    });
              const avatarSeed =
                firstRecipient?.address ||
                firstRecipient?.name ||
                acc?.emailAddress ||
                draft.id;
              const avatarLabel =
                firstRecipient?.name || firstRecipient?.address || "D";
              const avatarColors = getTintedAvatarColors(
                avatarSeed,
                palette.isDark,
              );
              const draftGroup = classifyDateGroup(
                draft.updatedAt,
                new Date(),
                weekStartsOn,
              );
              const draftTime = formatMobileMailTime({
                isoDate: draft.updatedAt,
                group: draftGroup,
                groupByDate: false,
                locale: i18n.language,
                labels: {
                  justNow: t("mail:justNow", { defaultValue: "Just now" }),
                  minutesAgo: (count) =>
                    t("mail:minutesAgo", {
                      count,
                      defaultValue: `${count}m ago`,
                    }),
                  yesterday: t("mail:yesterday", { defaultValue: "Yesterday" }),
                },
              });
              const accInline =
                showAccountIndicator && acc
                  ? getAccountInlineColors(
                      acc.color,
                      palette.isDark,
                      palette.textSubtle,
                    )
                  : null;
              const showDraftDivider = shouldShowRowDivider({
                listDividers: showDividers,
                currentSelected: false,
                nextIsRow: idx < filteredDrafts.length - 1,
                nextSelected: false,
              });
              const draftPressedBg = palette.rowPressBg;

              return (
                <View key={draft.id}>
                  <Pressable
                    onPress={() =>
                      router.push({
                        pathname: "/compose",
                        params: { draftId: draft.id },
                      })
                    }
                    style={({ pressed }) => [
                      styles.draftListRow,
                      {
                        paddingVertical: draftMetrics.paddingVertical,
                        backgroundColor: pressed
                          ? draftPressedBg
                          : "transparent",
                      },
                    ]}
                  >
                    {showAccountIndicator &&
                    mailboxLabel === "bar" &&
                    acc?.color ? (
                      <View
                        pointerEvents="none"
                        style={[
                          styles.draftAccountEdgeBar,
                          { backgroundColor: acc.color },
                        ]}
                      />
                    ) : null}

                    <View
                      style={[
                        styles.draftAvatar,
                        {
                          width: draftMetrics.avatarSize,
                          height: draftMetrics.avatarSize,
                          borderRadius: draftMetrics.avatarSize / 2,
                          backgroundColor: avatarColors.bg,
                        },
                      ]}
                    >
                      {firstRecipient ? (
                        <Text
                          style={[
                            styles.draftAvatarText,
                            { color: avatarColors.fg },
                          ]}
                        >
                          {getAvatarInitial(avatarLabel)}
                        </Text>
                      ) : (
                        <Ionicons
                          name="document-text-outline"
                          size={17}
                          color={avatarColors.fg}
                        />
                      )}
                    </View>

                    <View
                      style={[
                        styles.draftContent,
                        { gap: draftMetrics.contentGap },
                      ]}
                    >
                      <View style={styles.draftTopLine}>
                        <View style={styles.draftTitleStream}>
                          <View
                            style={[
                              styles.draftBadge,
                              { backgroundColor: palette.controlActiveBg },
                            ]}
                          >
                            <Text
                              style={[
                                styles.draftBadgeText,
                                { color: palette.controlActiveText },
                              ]}
                            >
                              {t("mail:draftsView.badge", {
                                defaultValue: "Draft",
                              })}
                            </Text>
                          </View>
                          <Text
                            style={[
                              styles.draftPrimaryText,
                              { color: palette.text },
                            ]}
                            numberOfLines={1}
                          >
                            {recipientsLabel}
                          </Text>
                          {showAccountIndicator &&
                          mailboxLabel === "name" &&
                          acc &&
                          accInline ? (
                            <View style={styles.draftAccountInline}>
                              <View
                                style={[
                                  styles.draftAccountInlineBar,
                                  { backgroundColor: accInline.bar },
                                ]}
                              />
                              <Text
                                style={[
                                  styles.draftAccountInlineText,
                                  { color: accInline.text },
                                ]}
                                numberOfLines={1}
                              >
                                {acc.displayName || acc.emailAddress}
                              </Text>
                            </View>
                          ) : null}
                        </View>
                        <Text
                          style={[
                            styles.draftTimeText,
                            { color: palette.textSubtle },
                          ]}
                          numberOfLines={1}
                        >
                          {draftTime}
                        </Text>
                      </View>

                      <Text
                        style={[
                          styles.draftSubjectText,
                          { color: palette.textMuted },
                        ]}
                        numberOfLines={1}
                      >
                        {draft.subject.trim() ||
                          t("mail:noSubject", { defaultValue: "(No subject)" })}
                      </Text>

                      {previewLines !== "none" && draft.preview.trim() ? (
                        <Text
                          style={[
                            styles.draftPreviewText,
                            { color: palette.textSubtle },
                          ]}
                          numberOfLines={draftMetrics.previewLinesCount}
                        >
                          {draft.preview.trim()}
                        </Text>
                      ) : null}
                    </View>

                    <GlassButton
                      compact
                      variant="nav"
                      disabled={busyActionId !== null}
                      onPress={() => handleDeleteDraft(draft)}
                      accessibilityLabel={t("mail:actions.delete", {
                        defaultValue: "Delete",
                      })}
                      icon={
                        <Ionicons
                          name="trash-outline"
                          size={17}
                          color={palette.textSubtle}
                        />
                      }
                    />
                  </Pressable>
                  {showDraftDivider ? (
                    <View
                      style={[
                        styles.draftRowDivider,
                        {
                          marginLeft: 20 + draftMetrics.avatarSize + 11,
                          backgroundColor: palette.listDivider,
                        },
                      ]}
                    />
                  ) : null}
                </View>
              );
            })}
          </ScrollView>
        )
      ) : isOutboxScope ? (
        activeOutboxQuery.isLoading ? (
          <View style={styles.centered}>
            <ActivityIndicator color={palette.primary} />
          </View>
        ) : visibleOutboxItems.length === 0 ? (
          <View style={[styles.centered, styles.errorPad]}>
            <Ionicons
              name="paper-plane-outline"
              size={44}
              color={palette.textSubtle}
            />
            <Text style={[styles.emptyTitle, { color: palette.text }]}>
              {t("mail:outboxView.empty", { defaultValue: "Outbox is empty" })}
            </Text>
          </View>
        ) : (
          <ScrollView
            style={styles.flexOne}
            contentContainerStyle={{
              paddingHorizontal: 14,
              paddingTop: 6,
              paddingBottom: insets.bottom + 96,
              gap: 10,
            }}
            refreshControl={
              <RefreshControl
                refreshing={refreshing}
                onRefresh={() => void refreshAll()}
                tintColor={palette.primary}
              />
            }
          >
            {visibleOutboxItems.map((item) => {
              const actions = classifyOutboxActions(item);
              const heldReason = getOutboxHeldReason(item, t);
              const isItemBusy = busyActionId === item.id;
              const stateLabel =
                item.state === "sending"
                  ? t("mail:outboxView.stateSending", {
                      defaultValue: "Sending",
                    })
                  : item.state === "failed"
                    ? t("mail:outboxView.stateFailed", {
                        defaultValue: "Failed",
                      })
                    : item.state === "unknown"
                      ? t("mail:outboxView.stateUnknown", {
                          defaultValue: "Needs Confirmation",
                        })
                      : actions.isCopyFailed
                        ? t("mail:outboxView.stateCopyFailed", {
                            defaultValue: "Sent · Copy Failed",
                          })
                        : actions.isCopyPending
                          ? t("mail:outboxView.stateCopyPending", {
                              defaultValue: "Sent · Saving Copy",
                            })
                          : actions.canRetryNow
                            ? t("mail:outboxView.stateRetryLater", {
                                defaultValue: "Retrying later",
                              })
                            : actions.isScheduled && !heldReason
                              ? t("mail:outboxView.stateScheduled", {
                                  time: formatScheduledWakeTime(
                                    item.scheduledAt!,
                                    i18n.language || "zh-CN",
                                    new Date(),
                                  ),
                                  defaultValue: `Scheduled · ${formatScheduledWakeTime(
                                    item.scheduledAt!,
                                    i18n.language || "zh-CN",
                                    new Date(),
                                  )}`,
                                })
                              : t("mail:outboxView.stateQueued", {
                                  defaultValue: "Queued",
                                });
              const recipientsText = formatOutboxRecipientsPreview(
                item,
                t("mail:draftsView.noRecipients", {
                  defaultValue: "(No recipients)",
                }),
                (names, count) =>
                  t("mail:outboxView.recipientsMore", {
                    names,
                    count,
                    defaultValue: `${names} (${count} total)`,
                  }),
              );
              const outboxAccount = accountsById.get(item.accountId);
              const firstOutboxRecipient =
                item.recipients[0] || outboxAccount?.emailAddress || item.id;
              const outboxAvatarColors = getTintedAvatarColors(
                firstOutboxRecipient,
                palette.isDark,
              );
              const localizedFailureSummary = item.error
                ? formatOutboxErrorReason(item.error.reason, t)
                : null;
              const localizedCopyError = actions.isCopyFailed
                ? formatOutboxCopyError(item.copyError, t)
                : null;

              return (
                <Pressable
                  key={item.id}
                  onPress={() => setSelectedOutboxId(item.id)}
                  accessibilityRole="button"
                  style={({ pressed }) => [
                    styles.cardRow,
                    {
                      backgroundColor: pressed
                        ? palette.rowPressBg
                        : palette.surfaceMuted,
                      borderColor: actions.isAttention
                        ? palette.controlDestructiveBorder
                        : palette.cardBorder,
                    },
                  ]}
                >
                  <View style={styles.outboxTopLine}>
                    <View
                      style={[
                        styles.outboxAvatar,
                        { backgroundColor: outboxAvatarColors.bg },
                      ]}
                    >
                      <Text
                        style={[
                          styles.outboxAvatarText,
                          { color: outboxAvatarColors.fg },
                        ]}
                      >
                        {getAvatarInitial(firstOutboxRecipient)}
                      </Text>
                    </View>

                    <View style={styles.outboxMetaCol}>
                      <View style={styles.cardHeaderRow}>
                        <Text
                          style={[
                            styles.cardPrimaryText,
                            { color: palette.text },
                          ]}
                          numberOfLines={1}
                        >
                          {recipientsText}
                        </Text>
                        <View
                          style={[
                            styles.draftBadge,
                            {
                              backgroundColor: actions.isAttention
                                ? palette.controlDestructiveBg
                                : actions.isScheduled || actions.isHeld
                                  ? palette.warningBg
                                  : palette.controlActiveBg,
                            },
                          ]}
                        >
                          <Text
                            style={[
                              styles.draftBadgeText,
                              {
                                color: actions.isAttention
                                  ? palette.destructive
                                  : actions.isScheduled || actions.isHeld
                                    ? palette.snoozeOrange
                                    : palette.controlActiveText,
                              },
                            ]}
                            numberOfLines={1}
                          >
                            {stateLabel}
                          </Text>
                        </View>
                        {item.state === "sending" ||
                        actions.isCopyPending ||
                        isItemBusy ? (
                          <ActivityIndicator
                            size="small"
                            color={palette.primary}
                          />
                        ) : null}
                      </View>
                      <Text
                        style={[styles.cardSubject, { color: palette.textMuted }]}
                        numberOfLines={1}
                      >
                        {item.subject.trim() ||
                          t("mail:noSubject", { defaultValue: "(No subject)" })}
                      </Text>
                    </View>
                  </View>

                  {item.state === "failed" && localizedFailureSummary ? (
                    <View
                      style={[
                        styles.outboxErrorBox,
                        { backgroundColor: palette.destructiveBg },
                      ]}
                    >
                      <Text
                        style={[
                          styles.outboxErrorDetail,
                          { color: palette.destructive },
                        ]}
                        numberOfLines={2}
                      >
                        {localizedFailureSummary}
                        {item.error?.rejected.length
                          ? ` · ${t("mail:outboxView.rejectedCountHint", {
                              count: item.error.rejected.length,
                              defaultValue: `${item.error.rejected.length} recipient(s) rejected`,
                            })}`
                          : item.error?.text && item.error.reason !== "unknown"
                            ? ` (${item.error.smtpCode ? `${item.error.smtpCode} ` : ""}${item.error.text})`
                            : ""}
                      </Text>
                    </View>
                  ) : heldReason ? (
                    <View
                      style={[
                        styles.outboxErrorBox,
                        { backgroundColor: palette.warningBg },
                      ]}
                    >
                      <Text
                        style={[
                          styles.outboxErrorDetail,
                          { color: palette.warning },
                        ]}
                        numberOfLines={2}
                      >
                        {heldReason}
                      </Text>
                    </View>
                  ) : actions.canRetryNow && item.nextAttemptAt ? (
                    <View
                      style={[
                        styles.outboxErrorBox,
                        { backgroundColor: palette.warningBg },
                      ]}
                    >
                      <Text
                        style={[
                          styles.outboxErrorDetail,
                          { color: palette.warning },
                        ]}
                        numberOfLines={2}
                      >
                        {t("mail:outboxView.nextRetryDetail", {
                          reason: localizedFailureSummary
                            ? `${localizedFailureSummary}. `
                            : "",
                          time: formatScheduledWakeTime(
                            item.nextAttemptAt,
                            i18n.language || "zh-CN",
                            new Date(),
                          ),
                          defaultValue: `${
                            localizedFailureSummary
                              ? `${localizedFailureSummary}. `
                              : ""
                          }Next attempt: ${formatScheduledWakeTime(
                            item.nextAttemptAt,
                            i18n.language || "zh-CN",
                            new Date(),
                          )}`,
                        })}
                      </Text>
                    </View>
                  ) : actions.isCopyFailed && localizedCopyError ? (
                    <View
                      style={[
                        styles.outboxErrorBox,
                        { backgroundColor: palette.destructiveBg },
                      ]}
                    >
                      <Text
                        style={[
                          styles.outboxErrorDetail,
                          { color: palette.destructive },
                        ]}
                        numberOfLines={2}
                      >
                        {localizedCopyError}
                      </Text>
                    </View>
                  ) : item.state === "unknown" ? (
                    <View
                      style={[
                        styles.outboxErrorBox,
                        { backgroundColor: palette.destructiveBg },
                      ]}
                    >
                      <Text
                        style={[
                          styles.outboxErrorDetail,
                          { color: palette.destructive },
                        ]}
                        numberOfLines={2}
                      >
                        {t("mail:outboxView.unknownHint", {
                          defaultValue:
                            "Connection dropped after submission. Check Sent before deciding.",
                        })}
                      </Text>
                    </View>
                  ) : null}

                  <GlassPillGroup spacing={8} style={styles.outboxCardActions}>
                    {item.state === "queued" ? (
                      <>
                        {actions.canRetryNow ? (
                          <GlassButton
                            compact
                            active
                            disabled={busyActionId !== null}
                            onPress={() =>
                              void handleSendOrRetryQueuedOutbox(
                                item,
                                "retryNow",
                              )
                            }
                            label={t("mail:outboxView.retryNow", {
                              defaultValue: "Retry now",
                            })}
                            accessibilityLabel={t("mail:outboxView.retryNow", {
                              defaultValue: "Retry now",
                            })}
                          />
                        ) : actions.canSendNow ? (
                          <GlassButton
                            compact
                            active
                            disabled={busyActionId !== null}
                            onPress={() =>
                              void handleSendOrRetryQueuedOutbox(
                                item,
                                "sendNow",
                              )
                            }
                            label={t("mail:outboxView.sendNow", {
                              defaultValue: "Send now",
                            })}
                            accessibilityLabel={t("mail:outboxView.sendNow", {
                              defaultValue: "Send now",
                            })}
                          />
                        ) : null}
                        {actions.canCancelAndEdit ? (
                          <GlassButton
                            compact
                            disabled={busyActionId !== null}
                            onPress={() => void handleCancelAndEditOutbox(item)}
                            label={t("mail:outboxView.cancelAndEdit", {
                              defaultValue: "Cancel & Edit",
                            })}
                            accessibilityLabel={t(
                              "mail:outboxView.cancelAndEdit",
                              {
                                defaultValue: "Cancel & Edit",
                              },
                            )}
                          />
                        ) : null}
                        {actions.canDelete ? (
                          <GlassButton
                            compact
                            destructive
                            disabled={busyActionId !== null}
                            onPress={() => handleDeleteOutboxItem(item)}
                            accessibilityLabel={t("mail:actions.delete", {
                              defaultValue: "Delete",
                            })}
                            icon={
                              <Ionicons
                                name="trash-outline"
                                size={16}
                                color={palette.destructive}
                              />
                            }
                          />
                        ) : null}
                      </>
                    ) : null}

                    {item.state === "failed" ? (
                      <>
                        {actions.canEditFailed ? (
                          <GlassButton
                            compact
                            active
                            disabled={busyActionId !== null}
                            onPress={() => handleEditFailedOutbox(item)}
                            label={t("mail:outboxView.editAndResend", {
                              defaultValue: "Edit & Resend",
                            })}
                            accessibilityLabel={t(
                              "mail:outboxView.editAndResend",
                              {
                                defaultValue: "Edit & Resend",
                              },
                            )}
                          />
                        ) : null}
                        {actions.canRetryFailed ? (
                          <GlassButton
                            compact
                            disabled={busyActionId !== null}
                            onPress={() =>
                              void handleRetryFailedOutboxItem(item)
                            }
                            label={t("common:retry", { defaultValue: "Retry" })}
                            accessibilityLabel={t("common:retry", {
                              defaultValue: "Retry",
                            })}
                          />
                        ) : null}
                        <GlassButton
                          compact
                          destructive
                          disabled={busyActionId !== null}
                          onPress={() => handleDeleteOutboxItem(item)}
                          accessibilityLabel={t("mail:actions.delete", {
                            defaultValue: "Delete",
                          })}
                          icon={
                            <Ionicons
                              name="trash-outline"
                              size={16}
                              color={palette.destructive}
                            />
                          }
                        />
                      </>
                    ) : null}

                    {actions.canRetrySentCopy ? (
                      <GlassButton
                        compact
                        active
                        disabled={busyActionId !== null}
                        onPress={() => void handleRetryFailedOutboxItem(item)}
                        label={t("mail:outboxView.retryCopy", {
                          defaultValue: "Retry Sent copy",
                        })}
                        accessibilityLabel={t("mail:outboxView.retryCopy", {
                          defaultValue: "Retry Sent copy",
                        })}
                      />
                    ) : null}

                    {actions.canResolveUnknown ? (
                      <>
                        <GlassButton
                          compact
                          disabled={busyActionId !== null}
                          onPress={() =>
                            void handleResolveUnknownOutbox(item, "markSent")
                          }
                          label={t("mail:outboxView.markSent", {
                            defaultValue: "Mark Sent",
                          })}
                          accessibilityLabel={t("mail:outboxView.markSent", {
                            defaultValue: "Mark Sent",
                          })}
                        />
                        <GlassButton
                          compact
                          destructive
                          disabled={busyActionId !== null}
                          onPress={() => confirmResolveUnknownResend(item)}
                          label={t("mail:outboxView.resend", {
                            defaultValue: "Resend",
                          })}
                          accessibilityLabel={t("mail:outboxView.resend", {
                            defaultValue: "Resend",
                          })}
                        />
                      </>
                    ) : null}
                  </GlassPillGroup>
                </Pressable>
              );
            })}
          </ScrollView>
        )
      ) : emailsQuery.isLoading ? (
        <MailListSkeleton />
      ) : emailsQuery.stopped || emailsQuery.recoveryFailed ? (
        <View style={[styles.centered, styles.errorPad]}>
          <Text style={[styles.emptyTitle, { color: palette.text }]}>
            {emailsQuery.stopped
              ? t("mail:groupingChanged")
              : formatMobileError(emailsQuery.error, t)}
          </Text>
          <GlassButton
            compact
            active
            onPress={() => void emailsQuery.retry()}
            label={t("common:retry")}
            accessibilityLabel={t("common:retry")}
          />
        </View>
      ) : rows.length === 0 ? (
        <ScrollView
          style={styles.flexOne}
          contentContainerStyle={[
            styles.centered,
            styles.errorPad,
            styles.emptyScrollContent,
          ]}
          refreshControl={
            <RefreshControl
              refreshing={refreshing}
              onRefresh={() => void refreshAll()}
              tintColor={palette.primary}
            />
          }
        >
          <Ionicons
            name={activeFilterCount > 0 ? "filter-outline" : "file-tray-outline"}
            size={44}
            color={palette.textSubtle}
          />
          <Text style={[styles.emptyTitle, { color: palette.text }]}>
            {activeFilterCount > 0
              ? t("mail:filterSheet.emptyFilteredTitle", {
                  defaultValue: "No messages match your filters",
                })
              : t("mail:emptyFolder", { defaultValue: "No messages here" })}
          </Text>
          {activeFilterCount > 0 ? (
            <GlassButton
              compact
              active
              onPress={() => setListFilters(EMPTY_MAIL_LIST_FILTERS)}
              label={t("mail:filterSheet.clearFilters", {
                defaultValue: "Clear filters",
              })}
              accessibilityLabel={t("mail:filterSheet.clearFilters", {
                defaultValue: "Clear filters",
              })}
            />
          ) : (
            <GlassButton
              compact
              disabled={refreshing}
              onPress={() => void refreshAll()}
              label={t("common:refresh", { defaultValue: "Refresh" })}
              accessibilityLabel={t("common:refresh", {
                defaultValue: "Refresh",
              })}
            />
          )}
        </ScrollView>
      ) : (
        <FlashList
          data={rows}
          extraData={listExtraData}
          keyExtractor={(item) => item.id}
          getItemType={(item) => item.kind}
          onViewableItemsChanged={handleViewableItemsChanged}
          viewabilityConfig={{ itemVisiblePercentThreshold: 30 }}
          onEndReached={emailsQuery.loadMore}
          onEndReachedThreshold={0.4}
          contentContainerStyle={{
            paddingBottom: insets.bottom + (selectionMode ? 96 : 88),
          }}
          refreshControl={
            <RefreshControl
              refreshing={refreshing}
              onRefresh={() => void refreshAll()}
              tintColor={palette.primary}
            />
          }
          renderItem={({ item, index }) => {
            if (item.kind === "header") {
              return (
                <View style={styles.groupHeader}>
                  <Text
                    style={[
                      styles.groupHeaderText,
                      { color: palette.textSubtle },
                    ]}
                  >
                    {dateGroupLabel(item.group, t)}
                  </Text>
                </View>
              );
            }
            const nextRow = rows[index + 1];
            const isSelected = isRowSelected(selectedIds, item.email);
            const showDividerAfter = shouldShowRowDivider({
              listDividers: showDividers,
              currentSelected: isSelected,
              nextIsRow: nextRow?.kind === "email",
              nextSelected:
                nextRow?.kind === "email"
                  ? isRowSelected(selectedIds, nextRow.email)
                  : false,
            });
            return (
              <MailRow
                email={item.email}
                group={item.group}
                groupByDate={groupByDate}
                account={accountsById.get(item.email.accountId)}
                showAccountIndicator={showAccountIndicator}
                mailboxLabel={mailboxLabel}
                listDensity={listDensity}
                previewLines={previewLines}
                showDividerAfter={showDividerAfter}
                showOfflineMarker={showOfflineMarker}
                isSentFolder={isSentFolder}
                isSnoozedView={isSnoozedView}
                isSetAsideView={isSetAsideView}
                isArchivedView={isArchivedView}
                tagIndicator={tagIndicator}
                tagsById={tagsById}
                activeTagId={activeTagId}
                verificationCodes={verificationCodes}
                selectionMode={selectionMode}
                selected={isSelected}
                swipeLeftAction={swipeLeftAction}
                swipeRightAction={swipeRightAction}
                onPress={handleRowPress}
                onLongPress={handleToggleSelection}
                onToggleSelect={handleToggleSelection}
                onSwipeAction={(email, action) =>
                  void handleSwipeAction(email, action)
                }
              />
            );
          }}
          ListFooterComponent={
            emailsQuery.isFetchingNextPage ? (
              <View style={styles.footerLoader}>
                <ActivityIndicator size="small" color={palette.primary} />
              </View>
            ) : null
          }
        />
      )}

      {/* Unified floating capsule multi-select action dock */}
      {selectionMode ? (
        <View
          pointerEvents="box-none"
          style={[
            styles.floatingDock,
            { bottom: Math.max(insets.bottom, 12) + 8 },
          ]}
        >
          <GlassDockCapsule>
            <GlassDockAction
              onPress={() => void handleBatchFlag("read")}
              accessibilityLabel={t("mail:actions.markRead", {
                defaultValue: "Toggle read",
              })}
              icon={
                <Ionicons
                  name="mail-open-outline"
                  size={20}
                  color={palette.text}
                />
              }
            />
            <GlassDockAction
              onPress={() => void handleBatchFlag("starred")}
              accessibilityLabel={t("mail:actions.star", {
                defaultValue: "Toggle star",
              })}
              icon={
                <Ionicons
                  name="star-outline"
                  size={20}
                  color={palette.starAmber}
                />
              }
            />
            <GlassDockAction
              onPress={() => void handleBatchArchive()}
              accessibilityLabel={(() => {
                const serverSelected = selectedMembers.filter(
                  (member) => !member.localOnly,
                );
                const isUnarchiving =
                  scope.kind === "archived" ||
                  (scope.kind === "folder" &&
                    scope.folderRole === "archive") ||
                  (serverSelected.length > 0 &&
                    serverSelected.every((member) =>
                      isArchivedOrInArchiveFolder(
                        member,
                        allFolders,
                        useServerArchive,
                      ),
                    ));
                return isUnarchiving
                  ? t("mail:actions.unarchive", { defaultValue: "Unarchive" })
                  : t("mail:actions.archive", { defaultValue: "Archive" });
              })()}
              icon={
                <Ionicons
                  name="archive-outline"
                  size={20}
                  color={palette.archiveTeal}
                />
              }
            />
            <GlassDockAction
              destructive
              onPress={() => {
                if (selectedMembers.length !== selectedIds.size) return;
                void executeDelete(selectedMembers.map((member) => member.id));
              }}
              accessibilityLabel={t("mail:actions.delete", {
                defaultValue: "Delete",
              })}
              icon={
                <Ionicons
                  name="trash-outline"
                  size={20}
                  color={palette.destructive}
                />
              }
            />
            <GlassDockAction
              onPress={() => {
                if (beginAction([...selectedIds])) setBatchMoreVisible(true);
              }}
              accessibilityLabel={t("mail:actions.more", {
                defaultValue: "More actions",
              })}
              icon={
                <Ionicons
                  name="ellipsis-horizontal"
                  size={20}
                  color={palette.text}
                />
              }
            />
          </GlassDockCapsule>
        </View>
      ) : null}

      {/* Floating Liquid Glass Compose FAB */}
      {hasSendableAccount && !selectionMode ? (
        <View
          pointerEvents="box-none"
          style={[
            styles.composeFabWrap,
            {
              bottom:
                Math.max(insets.bottom, 14) + (undoToast ? 70 : 12),
            },
          ]}
        >
          <GlassButton
            floating
            borderRadius={28}
            onPress={handleOpenCompose}
            accessibilityLabel={t("mail:compose", { defaultValue: "Compose" })}
            contentStyle={styles.composeFabSurface}
            icon={
              <Ionicons
                name="pencil-outline"
                size={22}
                color={palette.primary}
              />
            }
          />
        </View>
      ) : null}

      {/* Left-edge swipe-right strip to open FolderDrawer with one thumb */}
      {!drawerOpen && !selectionMode ? (
        <GestureDetector gesture={leftEdgeSwipeGesture}>
          <View
            style={[
              styles.leftEdgeSwipeZone,
              { top: insets.top + 48 },
            ]}
          />
        </GestureDetector>
      ) : null}

      <UndoToast bottomOffset={selectionMode ? 72 : 12} />

      <FolderDrawer
        visible={drawerOpen}
        onClose={() => setDrawerOpen(false)}
        onOpenAddAccount={() => router.push("/accounts/add")}
        onOpenAccounts={() => router.push("/accounts")}
        onOpenSettings={() => router.push("/settings")}
        onCreateTag={() => setTagFormState({ mode: "create" })}
        onManageTag={(tag) => setManagedTag(tag)}
      />

      <MailFilterSheet
        visible={filterSheetVisible}
        onClose={() => setFilterSheetVisible(false)}
        scope={scope}
        filters={effectiveFilters}
        tags={tagsQuery.data ?? []}
        onChange={setListFilters}
        onReset={() => setListFilters(EMPTY_MAIL_LIST_FILTERS)}
      />

      <MoveFolderModal
        visible={moveModalVisible}
        accountId={selectedAccountId}
        excludeFolderId={scope.kind === "folder" ? scope.folderId : null}
        onSelectFolder={(folder) => void handleBatchMove(folder)}
        onClose={() => setMoveModalVisible(false)}
      />

      {/* Multi-select More Actions Sheet */}
      <BottomSheetModal
        visible={batchMoreVisible}
        onClose={() => setBatchMoreVisible(false)}
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
        cardStyle={styles.sheetCard}
      >
        {({ closeThen }) => {
          const openForSelection = (open: () => void) =>
            closeThen(() => {
              if (canUseSelection()) open();
            });
          const serverMembers = selectedMembers.filter((m) => !m.localOnly);
          return (
            <View style={styles.sheetList}>
              {serverMembers.length > 0 ? (
                <Pressable
                  onPress={() =>
                    openForSelection(() =>
                      setSnoozeRequest({
                        ids: serverMembers.map((m) => m.id),
                        currentUntil:
                          serverMembers.length === 1 && serverMembers[0].snoozed
                            ? "active"
                            : null,
                        isSetAside: scope.kind === "setAside",
                        clearSelection: true,
                      }),
                    )
                  }
                  style={({ pressed }) => [
                    styles.sheetRow,
                    pressed
                      ? { backgroundColor: palette.surfaceMuted }
                      : undefined,
                  ]}
                >
                  <Ionicons
                    name="time-outline"
                    size={20}
                    color={palette.snoozeOrange}
                  />
                  <Text style={[styles.sheetLabel, { color: palette.text }]}>
                    {t("mail:actions.snoozeOrSetAside", {
                      defaultValue: "Snooze / Set aside",
                    })}
                  </Text>
                </Pressable>
              ) : null}

              {selectedMembers.length > 0 ? (
                <Pressable
                  onPress={() =>
                    openForSelection(() =>
                      setTagPickerRequest({
                        ids: selectedMembers.map((m) => m.id),
                        targets: selectedMembers.map((m) => ({
                          id: m.id,
                          tagIds: m.tagIds,
                        })),
                        clearSelection: true,
                      }),
                    )
                  }
                  style={({ pressed }) => [
                    styles.sheetRow,
                    pressed
                      ? { backgroundColor: palette.surfaceMuted }
                      : undefined,
                  ]}
                >
                  <Ionicons
                    name="pricetag-outline"
                    size={20}
                    color={palette.primary}
                  />
                  <Text style={[styles.sheetLabel, { color: palette.text }]}>
                    {t("mail:actions.tag", { defaultValue: "Tags" })}
                  </Text>
                </Pressable>
              ) : null}

              {selectedAccountId ? (
                <Pressable
                  onPress={() => openForSelection(() => setMoveModalVisible(true))}
                  style={({ pressed }) => [
                    styles.sheetRow,
                    pressed
                      ? { backgroundColor: palette.surfaceMuted }
                      : undefined,
                  ]}
                >
                  <Ionicons
                    name="folder-outline"
                    size={20}
                    color={palette.moveIndigo}
                  />
                  <Text style={[styles.sheetLabel, { color: palette.text }]}>
                    {t("mail:actions.moveToFolder", {
                      defaultValue: "Move to folder",
                    })}
                  </Text>
                </Pressable>
              ) : null}
            </View>
          );
        }}
      </BottomSheetModal>

      <SnoozeSheet
        visible={Boolean(snoozeRequest)}
        onClose={() => setSnoozeRequest(null)}
        currentUntil={
          snoozeRequest?.currentUntil && snoozeRequest.currentUntil !== "active"
            ? snoozeRequest.currentUntil
            : snoozeRequest?.currentUntil === "active"
              ? new Date(Date.now() + 86_400_000).toISOString()
              : null
        }
        isSetAside={Boolean(snoozeRequest?.isSetAside)}
        weekStartsOn={settings?.settings.appearance.weekStartsOn ?? "monday"}
        onPickDate={(date) => {
          if (!snoozeRequest || !canAct(snoozeRequest.ids)) return;
          const { ids, clearSelection } = snoozeRequest;
          void mobileClient
            .emailSnooze(ids, date.toISOString(), ids.length > 1)
            .then((outcome) => {
              invalidateMail();
              if (clearSelection && canAct()) setSelectedIds(new Set());
              if (outcome.changedCount > 0) {
                showToast(
                  outcome.changedCount > 1
                    ? t("mail:snooze.snoozedBatch", {
                        count: outcome.changedCount,
                        defaultValue: `Snoozed ${outcome.changedCount} messages`,
                      })
                    : t("mail:snooze.snoozedDone", { defaultValue: "Snoozed" }),
                  outcome.undoToken
                    ? {
                        onUndo: async () => {
                          await mobileClient.emailUndoSnooze(outcome.undoToken!);
                          invalidateMail();
                        },
                      }
                    : undefined,
                );
              } else {
                showToast(
                  t("mail:snooze.onlyInboxHint", {
                    defaultValue:
                      "Only messages in Inbox can be snoozed or set aside",
                  }),
                );
              }
            })
            .catch((error: unknown) => showToast(formatMobileError(error, t)));
        }}
        onSetAside={() => {
          if (!snoozeRequest || !canAct(snoozeRequest.ids)) return;
          const { ids, clearSelection } = snoozeRequest;
          void mobileClient
            .emailSetAside(ids, ids.length > 1)
            .then((outcome) => {
              invalidateMail();
              if (clearSelection && canAct()) setSelectedIds(new Set());
              if (outcome.changedCount > 0) {
                showToast(
                  outcome.changedCount > 1
                    ? t("mail:snooze.setAsideBatch", {
                        count: outcome.changedCount,
                        defaultValue: `Set aside ${outcome.changedCount} messages`,
                      })
                    : t("mail:snooze.setAsideDone", {
                        defaultValue: "Set aside",
                      }),
                  outcome.undoToken
                    ? {
                        onUndo: async () => {
                          await mobileClient.emailUndoSetAside(
                            outcome.undoToken!,
                          );
                          invalidateMail();
                        },
                      }
                    : undefined,
                );
              } else {
                showToast(
                  t("mail:snooze.onlyInboxHint", {
                    defaultValue:
                      "Only messages in Inbox can be snoozed or set aside",
                  }),
                );
              }
            })
            .catch((error: unknown) => showToast(formatMobileError(error, t)));
        }}
        onUnsetAside={
          snoozeRequest?.isSetAside
            ? () => {
                if (!canAct(snoozeRequest.ids)) return;
                const { ids, clearSelection } = snoozeRequest;
                void mobileClient
                  .emailUnsetAside(ids, ids.length > 1)
                  .then((outcome) => {
                    invalidateMail();
                    if (clearSelection && canAct()) setSelectedIds(new Set());
                    showToast(
                      outcome.changedCount > 1
                        ? t("mail:snooze.unsetAsideBatch", {
                            count: outcome.changedCount,
                            defaultValue: `Returned ${outcome.changedCount} messages to Inbox`,
                          })
                        : t("mail:snooze.unsetAsideDone", {
                            defaultValue: "Returned to Inbox",
                          }),
                      outcome.undoToken
                        ? {
                            onUndo: async () => {
                              await mobileClient.emailUndoSetAside(
                                outcome.undoToken!,
                              );
                              invalidateMail();
                            },
                          }
                        : undefined,
                    );
                  })
                  .catch((error: unknown) =>
                    showToast(formatMobileError(error, t)),
                  );
              }
            : undefined
        }
        onUnsnooze={
          snoozeRequest?.currentUntil
            ? () => {
                if (!canAct(snoozeRequest.ids)) return;
                const { ids, clearSelection } = snoozeRequest;
                void mobileClient
                  .emailUnsnooze(ids, ids.length > 1)
                  .then((outcome) => {
                    invalidateMail();
                    if (clearSelection && canAct()) setSelectedIds(new Set());
                    showToast(
                      t("mail:snooze.unsnoozedDone", {
                        defaultValue: "Snooze canceled",
                      }),
                      outcome.undoToken
                        ? {
                            onUndo: async () => {
                              await mobileClient.emailUndoSnooze(
                                outcome.undoToken!,
                              );
                              invalidateMail();
                            },
                          }
                        : undefined,
                    );
                  })
                  .catch((error: unknown) =>
                    showToast(formatMobileError(error, t)),
                  );
              }
            : undefined
        }
      />

      <TagPickerSheet
        visible={Boolean(tagPickerRequest)}
        onClose={() => setTagPickerRequest(null)}
        tags={tagsQuery.data ?? []}
        targets={tagPickerRequest?.targets ?? []}
        onApplyDiff={async (addTagIds, removeTagIds) => {
          if (!tagPickerRequest || !canAct(tagPickerRequest.ids)) return;
          await mobileClient.emailSetTags(
            {
              emailIds: tagPickerRequest.ids,
              addTagIds,
              removeTagIds,
            },
            tagPickerRequest.ids.length > 1,
          );
          // Update local picker targets optimistically while query invalidates
          invalidateMail();
          if (!canAct()) return;
          setTagPickerRequest((prev) =>
            prev
              ? {
                  ...prev,
                  targets: prev.targets.map((target) => {
                    const nextSet = new Set(target.tagIds ?? []);
                    for (const id of addTagIds) nextSet.add(id);
                    for (const id of removeTagIds) nextSet.delete(id);
                    return { ...target, tagIds: Array.from(nextSet) };
                  }),
                }
              : null,
          );
        }}
        onCreateAndApply={async (name, color) => {
          if (!tagPickerRequest) return;
          const stillValid = beginAction(tagPickerRequest.ids);
          if (!stillValid) return;
          const created = await mobileClient.tagCreate({ name, color });
          if (!stillValid()) {
            void queryClient.invalidateQueries({ queryKey: ["tags"] });
            return;
          }
          await mobileClient.emailSetTags(
            {
              emailIds: tagPickerRequest.ids,
              addTagIds: [created.id],
              removeTagIds: [],
            },
            tagPickerRequest.ids.length > 1,
          );
          invalidateMail();
          if (!canAct()) return;
          setTagPickerRequest((prev) =>
            prev
              ? {
                  ...prev,
                  targets: prev.targets.map((target) => ({
                    ...target,
                    tagIds: Array.from(
                      new Set([...(target.tagIds ?? []), created.id]),
                    ),
                  })),
                }
              : null,
          );
        }}
      />

      <TagFormSheet
        visible={Boolean(tagFormState)}
        mode={tagFormState?.mode ?? "create"}
        initialName={tagFormState?.tag?.name ?? ""}
        initialColor={tagFormState?.tag?.color}
        existingTags={tagsQuery.data ?? []}
        onClose={() => setTagFormState(null)}
        onSubmit={async ({ name, color }) => {
          if (tagFormState?.mode === "edit" && tagFormState.tag) {
            const updated = await mobileClient.tagUpdate({
              id: tagFormState.tag.id,
              name,
              color,
            });
            invalidateMail();
            if (scope.kind === "tag" && scope.tagId === updated.id) {
              setScope({
                kind: "tag",
                tagId: updated.id,
                tagName: updated.name,
                tagColor: updated.color,
              });
            }
            showToast(
              t("mail:tags.updatedToast", { defaultValue: "Tag updated" }),
            );
          } else {
            await mobileClient.tagCreate({ name, color });
            invalidateMail();
            showToast(
              t("mail:tags.createdToast", { defaultValue: "Tag created" }),
            );
          }
        }}
      />

      {/* Drawer Long-Press Tag Management Sheet */}
      <BottomSheetModal
        visible={Boolean(managedTag)}
        onClose={() => setManagedTag(null)}
        title={managedTag?.name}
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
        cardStyle={styles.sheetCard}
      >
        {({ closeThen }) => {
          if (!managedTag) return null;
          const currentSidebar = settings?.settings.layout.sidebar;
          const pinnedTagIds = currentSidebar?.pinnedTagIds ?? [];
          const isPinned = pinnedTagIds.includes(managedTag.id);
          return (
            <View style={styles.sheetList}>
              <Pressable
                onPress={() =>
                  closeThen(() => {
                    const nextPinnedTagIds = isPinned
                      ? pinnedTagIds.filter((id) => id !== managedTag.id)
                      : [...pinnedTagIds, managedTag.id];
                    const nextOrder = isPinned
                      ? (currentSidebar?.pinnedOrder ?? []).filter(
                          (tok) => tok !== `tag:${managedTag.id}`,
                        )
                      : [
                          ...(currentSidebar?.pinnedOrder ?? []),
                          `tag:${managedTag.id}`,
                        ];
                    void patchSettings({
                      layout: {
                        sidebar: patchSidebarSettingsPreservingAll(
                          currentSidebar,
                          {
                            pinnedTagIds: nextPinnedTagIds,
                            pinnedOrder: nextOrder,
                          },
                        ),
                      },
                    }).catch((error: unknown) =>
                      showToast(formatMobileError(error, t)),
                    );
                  })
                }
                style={({ pressed }) => [
                  styles.sheetRow,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <Ionicons
                  name={isPinned ? "pin" : "pin-outline"}
                  size={20}
                  color={palette.primary}
                />
                <Text style={[styles.sheetLabel, { color: palette.text }]}>
                  {isPinned
                    ? t("mail:tags.unpinTag", { defaultValue: "Unpin" })
                    : t("mail:tags.pinTag", { defaultValue: "Pin to sidebar" })}
                </Text>
              </Pressable>

              {managedTag.unreadCount > 0 ? (
                <Pressable
                  onPress={() =>
                    closeThen(() => {
                      void mobileClient
                        .mailMarkScopeRead({
                          kind: "tag",
                          tagId: managedTag.id,
                        })
                        .then((res) => {
                          invalidateMail();
                          if (res.changedCount > 0) {
                            showToast(
                              t("mail:markedAllRead", {
                                count: res.changedCount,
                                defaultValue: `Marked ${res.changedCount} read`,
                              }),
                            );
                          }
                        })
                        .catch((error: unknown) =>
                          showToast(formatMobileError(error, t)),
                        );
                    })
                  }
                  style={({ pressed }) => [
                    styles.sheetRow,
                    pressed
                      ? { backgroundColor: palette.surfaceMuted }
                      : undefined,
                  ]}
                >
                  <Ionicons
                    name="checkmark-done-outline"
                    size={20}
                    color={palette.textMuted}
                  />
                  <Text style={[styles.sheetLabel, { color: palette.text }]}>
                    {t("mail:tags.markTagRead", {
                      defaultValue: "Mark all read",
                    })}
                  </Text>
                </Pressable>
              ) : null}

              <Pressable
                onPress={() =>
                  closeThen(() =>
                    setTagFormState({ mode: "edit", tag: managedTag }),
                  )
                }
                style={({ pressed }) => [
                  styles.sheetRow,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <Ionicons
                  name="create-outline"
                  size={20}
                  color={palette.textMuted}
                />
                <Text style={[styles.sheetLabel, { color: palette.text }]}>
                  {t("mail:tags.editTag", { defaultValue: "Edit tag" })}
                </Text>
              </Pressable>

              <Pressable
                onPress={() =>
                  closeThen(() => {
                    const target = managedTag;
                    Alert.alert(
                      t("mail:tags.deleteTagConfirmTitle", {
                        name: target.name,
                        defaultValue: `Delete tag "${target.name}"?`,
                      }),
                      t("mail:tags.deleteTagConfirmMessage", {
                        defaultValue:
                          "This removes the tag from all messages without deleting any mail.",
                      }),
                      [
                        {
                          text: t("common:cancel", { defaultValue: "Cancel" }),
                          style: "cancel",
                        },
                        {
                          text: t("mail:actions.delete", {
                            defaultValue: "Delete",
                          }),
                          style: "destructive",
                          onPress: () => {
                            void mobileClient
                              .tagDelete(target.id)
                              .then(() => {
                                invalidateMail();
                                if (
                                  scope.kind === "tag" &&
                                  scope.tagId === target.id
                                ) {
                                  setScope({ kind: "unified", role: "inbox" });
                                }
                                showToast(
                                  t("mail:tags.deletedToast", {
                                    defaultValue: "Tag deleted",
                                  }),
                                );
                              })
                              .catch((error: unknown) =>
                                showToast(formatMobileError(error, t)),
                              );
                          },
                        },
                      ],
                    );
                  })
                }
                style={({ pressed }) => [
                  styles.sheetRow,
                  pressed
                    ? { backgroundColor: palette.destructiveBg }
                    : undefined,
                ]}
              >
                <Ionicons
                  name="trash-outline"
                  size={20}
                  color={palette.destructive}
                />
                <Text
                  style={[styles.sheetLabel, { color: palette.destructive }]}
                >
                  {t("mail:tags.deleteTag", { defaultValue: "Delete tag" })}
                </Text>
              </Pressable>
            </View>
          );
        }}
      </BottomSheetModal>

      {/* Top-Bar Quick Account Scope Switcher Sheet (mirrors desktop AccountScopeSubtitle) */}
      <BottomSheetModal
        visible={accountScopeSheetVisible && accountScopeSpec !== null}
        onClose={() => setAccountScopeSheetVisible(false)}
        title={headerTitle}
        subtitle={t("mail:accountScope.sheetTitle", {
          defaultValue: "Switch mailbox",
        })}
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
        cardStyle={styles.sheetCard}
      >
        {accountScopeSpec ? (
          <ScrollView
            style={styles.scopeSheetScroll}
            showsVerticalScrollIndicator={false}
          >
            <View
              style={[
                styles.scopeSheetTray,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              {accountScopeSpec.options.map((option) => {
                const isSelected =
                  (accountScopeSpec.selectedAccountId ?? null) ===
                  option.accountId;
                const provider = option.account
                  ? findMobileProvider(option.account.providerId)
                  : null;
                const showEmailSubtitle = Boolean(
                  option.subtitle &&
                    option.subtitle.trim().toLowerCase() !==
                      option.label.trim().toLowerCase(),
                );
                const avatarColors = option.account
                  ? getTintedAvatarColors(
                      option.account.emailAddress || option.account.displayName,
                      palette.isDark,
                    )
                  : null;

                return (
                  <Pressable
                    key={option.accountId ?? "__all__"}
                    onPress={() => {
                      if (Platform.OS === "ios") {
                        void Haptics.impactAsync(
                          Haptics.ImpactFeedbackStyle.Light,
                        );
                      }
                      if (!isSelected) {
                        setScope(option.target);
                      }
                      setAccountScopeSheetVisible(false);
                    }}
                    accessibilityRole="radio"
                    accessibilityState={{ checked: isSelected }}
                    style={({ pressed }) => [
                      styles.scopeSheetRow,
                      pressed
                        ? { backgroundColor: palette.rowPressBg }
                        : undefined,
                    ]}
                  >
                    {option.accountId === null ? (
                      <View
                        style={[
                          styles.scopeAllIconBadge,
                          { backgroundColor: palette.controlBg },
                        ]}
                      >
                        <Ionicons
                          name="layers-outline"
                          size={16}
                          color={
                            isSelected ? palette.primary : palette.textMuted
                          }
                        />
                      </View>
                    ) : (
                      <View style={styles.scopeAccountLeading}>
                        {option.color ? (
                          <View
                            style={[
                              styles.scopeAccountBar,
                              { backgroundColor: option.color },
                            ]}
                          />
                        ) : (
                          <View style={styles.scopeAccountBarSpacer} />
                        )}
                        {option.account?.useProviderIcon !== false &&
                        provider?.logo ? (
                          <View
                            style={[
                              styles.scopeLogoWrap,
                              { backgroundColor: palette.logoBadgeBg },
                            ]}
                          >
                            <Image
                              source={provider.logo}
                              style={[
                                styles.scopeLogoImg,
                                provider.logoShape === "launcher"
                                  ? styles.scopeLogoLauncher
                                  : undefined,
                              ]}
                              resizeMode="contain"
                            />
                          </View>
                        ) : (
                          <View
                            style={[
                              styles.scopeInitialAvatar,
                              {
                                backgroundColor:
                                  avatarColors?.bg ?? palette.controlBg,
                              },
                            ]}
                          >
                            <Text
                              style={[
                                styles.scopeInitialText,
                                {
                                  color: avatarColors?.fg ?? palette.text,
                                },
                              ]}
                            >
                              {getAvatarInitial(option.label)}
                            </Text>
                          </View>
                        )}
                      </View>
                    )}

                    <View style={styles.scopeRowTextCol}>
                      <Text
                        style={[
                          styles.scopeRowLabel,
                          {
                            color: isSelected
                              ? palette.controlActiveText
                              : palette.text,
                            fontWeight: isSelected ? "600" : "500",
                          },
                        ]}
                        numberOfLines={1}
                      >
                        {option.label}
                      </Text>
                      {showEmailSubtitle ? (
                        <Text
                          style={[
                            styles.scopeRowSubtitle,
                            { color: palette.textSubtle },
                          ]}
                          numberOfLines={1}
                        >
                          {option.subtitle}
                        </Text>
                      ) : null}
                    </View>

                    {option.badge ? (
                      <Text
                        style={[
                          styles.scopeRowBadge,
                          {
                            color: isSelected
                              ? palette.controlActiveText
                              : palette.textSubtle,
                          },
                        ]}
                      >
                        {option.badge}
                      </Text>
                    ) : null}

                    <Ionicons
                      name={isSelected ? "checkmark-circle" : "ellipse-outline"}
                      size={20}
                      color={
                        isSelected ? palette.primary : palette.controlBorder
                      }
                    />
                  </Pressable>
                );
              })}
            </View>
          </ScrollView>
        ) : null}
      </BottomSheetModal>

      {/* Outbox Queue Item Detail & Resolution Sheet */}
      <OutboxDetailSheet
        visible={selectedOutboxItem !== null}
        item={selectedOutboxItem}
        account={
          selectedOutboxItem
            ? accountsById.get(selectedOutboxItem.accountId)
            : undefined
        }
        busy={busyActionId !== null}
        onClose={() => setSelectedOutboxId(null)}
        onSendNow={(item) => void handleSendOrRetryQueuedOutbox(item, "sendNow")}
        onRetryNow={(item) =>
          void handleSendOrRetryQueuedOutbox(item, "retryNow")
        }
        onCancelSchedule={(item) => void handleCancelScheduledOutbox(item)}
        onCancelAndEdit={(item) => void handleCancelAndEditOutbox(item)}
        onEditFailed={handleEditFailedOutbox}
        onRetryFailed={(item) => void handleRetryFailedOutboxItem(item)}
        onRetrySentCopy={(item) => void handleRetryFailedOutboxItem(item)}
        onMarkUnknownSent={(item) =>
          void handleResolveUnknownOutbox(item, "markSent")
        }
        onConfirmUnknownResend={confirmResolveUnknownResend}
        onDelete={handleDeleteOutboxItem}
        onOpenAccountSettings={(accountId) =>
          router.push({
            pathname: "/accounts/add",
            params: { editId: accountId },
          })
        }
      />
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  leftEdgeSwipeZone: {
    position: "absolute",
    left: 0,
    bottom: 0,
    width: 18,
    zIndex: 25,
  },
  centered: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    gap: 12,
  },
  emptyScrollContent: {
    flexGrow: 1,
  },
  errorPad: {
    paddingHorizontal: 28,
  },
  emptyTitle: {
    fontSize: 18,
    fontWeight: "700",
    textAlign: "center",
  },
  emptyBody: {
    fontSize: 14,
    textAlign: "center",
    lineHeight: 20,
    marginBottom: 4,
  },
  topBar: {
    paddingHorizontal: 14,
    paddingBottom: 8,
    gap: 10,
  },
  headerRow: {
    flexDirection: "row",
    alignItems: "center",
    minHeight: 40,
    gap: 8,
  },
  headerSideLeft: {
    flexShrink: 0,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "flex-start",
  },
  headerSideRight: {
    flexShrink: 0,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "flex-end",
  },
  headerBalanceSpacer: {
    flexGrow: 1,
    flexShrink: 1000,
    minWidth: 0,
  },
  headerTrailingSpacer: {
    flexGrow: 1,
    flexShrink: 1000,
    flexBasis: 0,
    minWidth: 0,
  },
  filterIconWrap: {
    width: 22,
    height: 22,
    alignItems: "center",
    justifyContent: "center",
    position: "relative",
  },
  filterActiveDot: {
    position: "absolute",
    top: 1,
    right: 0,
    width: 6,
    height: 6,
    borderRadius: 3,
  },
  activeFilterStrip: {
    flexGrow: 0,
    flexShrink: 0,
  },
  activeFilterStripContent: {
    paddingHorizontal: 14,
    paddingBottom: 8,
    gap: 6,
    alignItems: "center",
  },
  titleBlock: {
    flexShrink: 1,
    alignItems: "center",
    justifyContent: "center",
    minWidth: 0,
  },
  titleTrigger: {
    alignItems: "center",
    justifyContent: "center",
    paddingHorizontal: 6,
    paddingVertical: 2,
    borderRadius: 10,
    maxWidth: "100%",
  },
  selectionTitle: {
    flex: 1,
    textAlign: "center",
  },
  accountSubtitleRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 4,
    marginTop: 1,
    maxWidth: "100%",
  },
  accountSubtitleBar: {
    width: 3,
    height: 10,
    borderRadius: 1.5,
  },
  accountSubtitleText: {
    fontSize: 11,
    fontWeight: "500",
    flexShrink: 1,
  },
  headerTitle: {
    flexShrink: 1,
    fontSize: 17,
    fontWeight: "700",
  },
  scopeSheetScroll: {
    maxHeight: 380,
  },
  scopeSheetTray: {
    borderRadius: 16,
    overflow: "hidden",
    marginBottom: 8,
  },
  scopeSheetRow: {
    minHeight: 52,
    paddingHorizontal: 14,
    paddingVertical: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  scopeAllIconBadge: {
    width: 28,
    height: 28,
    borderRadius: 8,
    alignItems: "center",
    justifyContent: "center",
    marginLeft: 6,
  },
  scopeAccountLeading: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  scopeAccountBar: {
    width: 3,
    height: 16,
    borderRadius: 1.5,
  },
  scopeAccountBarSpacer: {
    width: 3,
  },
  scopeLogoWrap: {
    width: 28,
    height: 28,
    borderRadius: 8,
    alignItems: "center",
    justifyContent: "center",
  },
  scopeLogoImg: {
    width: 19,
    height: 19,
  },
  scopeLogoLauncher: {
    borderRadius: 4,
  },
  scopeInitialAvatar: {
    width: 28,
    height: 28,
    borderRadius: 14,
    alignItems: "center",
    justifyContent: "center",
  },
  scopeInitialText: {
    fontSize: 12,
    fontWeight: "700",
  },
  scopeRowTextCol: {
    flex: 1,
    minWidth: 0,
    gap: 1,
  },
  scopeRowLabel: {
    fontSize: 15,
  },
  scopeRowSubtitle: {
    fontSize: 12,
  },
  scopeRowBadge: {
    fontSize: 13,
    fontWeight: "600",
    fontVariant: ["tabular-nums"],
  },
  sheetCard: {
    paddingHorizontal: 14,
  },
  sheetList: {
    gap: 2,
    paddingBottom: 6,
  },
  sheetRow: {
    minHeight: 48,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 12,
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
  },
  sheetLabel: {
    fontSize: 15,
    fontWeight: "500",
  },
  groupHeader: {
    paddingHorizontal: 22,
    paddingTop: 14,
    paddingBottom: 4,
  },
  groupHeaderText: {
    fontSize: 12,
    fontWeight: "600",
    letterSpacing: 0.2,
  },
  footerLoader: {
    paddingVertical: 18,
    alignItems: "center",
  },
  floatingDock: {
    position: "absolute",
    left: 0,
    right: 0,
    alignItems: "center",
    zIndex: 40,
  },
  flexOne: {
    flex: 1,
  },
  outboxAlertBanner: {
    flexDirection: "row",
    alignItems: "center",
    marginHorizontal: 14,
    marginBottom: 8,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    gap: 8,
  },
  outboxAlertText: {
    flex: 1,
    fontSize: 13,
    fontWeight: "600",
  },
  localDraftsBanner: {
    flexDirection: "row",
    alignItems: "center",
    marginHorizontal: 14,
    marginBottom: 8,
    paddingHorizontal: 12,
    paddingVertical: 9,
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    gap: 8,
  },
  localDraftsBannerText: {
    flex: 1,
    fontSize: 13,
    fontWeight: "500",
  },
  draftListRow: {
    flexDirection: "row",
    alignItems: "center",
    marginHorizontal: 8,
    paddingLeft: 12,
    paddingRight: 8,
    borderRadius: 12,
    gap: 11,
  },
  draftAccountEdgeBar: {
    position: "absolute",
    left: 2,
    top: "22%",
    bottom: "22%",
    width: 3,
    borderRadius: 2,
  },
  draftAvatar: {
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  draftAvatarText: {
    fontSize: 15,
    fontWeight: "600",
  },
  draftContent: {
    flex: 1,
    minWidth: 0,
  },
  draftTopLine: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  draftTitleStream: {
    flex: 1,
    minWidth: 0,
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  draftPrimaryText: {
    flexShrink: 1,
    fontSize: 15,
    fontWeight: "500",
  },
  draftAccountInline: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
    flexShrink: 2,
    maxWidth: "38%",
  },
  draftAccountInlineBar: {
    width: 2,
    height: 11,
    borderRadius: 1,
    flexShrink: 0,
  },
  draftAccountInlineText: {
    fontSize: 12,
    fontWeight: "400",
    flexShrink: 1,
  },
  draftTimeText: {
    fontSize: 12,
    fontWeight: "400",
    fontVariant: ["tabular-nums"],
    flexShrink: 0,
  },
  draftSubjectText: {
    fontSize: 13.5,
    fontWeight: "400",
  },
  draftPreviewText: {
    fontSize: 13,
    lineHeight: 18,
  },
  draftRowDivider: {
    height: StyleSheet.hairlineWidth,
    marginRight: 18,
    borderRadius: 1,
  },
  cardRow: {
    borderRadius: 16,
    borderWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 14,
    paddingVertical: 13,
    gap: 8,
  },
  outboxTopLine: {
    flexDirection: "row",
    alignItems: "center",
    gap: 11,
  },
  outboxAvatar: {
    width: 36,
    height: 36,
    borderRadius: 18,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  outboxAvatarText: {
    fontSize: 14,
    fontWeight: "600",
  },
  outboxMetaCol: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  cardHeaderRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  draftBadge: {
    paddingHorizontal: 7,
    paddingVertical: 2.5,
    borderRadius: 7,
    flexShrink: 0,
  },
  draftBadgeText: {
    fontSize: 11,
    fontWeight: "600",
  },
  cardPrimaryText: {
    flex: 1,
    fontSize: 15,
    fontWeight: "600",
  },
  cardSubject: {
    fontSize: 13.5,
    fontWeight: "400",
  },
  outboxErrorBox: {
    paddingHorizontal: 10,
    paddingVertical: 8,
    borderRadius: 10,
  },
  outboxErrorDetail: {
    fontSize: 12.5,
    lineHeight: 17,
  },
  outboxCardActions: {
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    justifyContent: "flex-end",
    gap: 8,
    marginTop: 2,
  },
  composeFabWrap: {
    position: "absolute",
    right: 20,
    zIndex: 35,
  },
  composeFabSurface: {
    width: 56,
    height: 56,
    alignItems: "center",
    justifyContent: "center",
  },
});
