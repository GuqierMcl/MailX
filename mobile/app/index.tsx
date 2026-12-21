import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Platform,
  Pressable,
  RefreshControl,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { FlashList } from "@shopify/flash-list";
import {
  useInfiniteQuery,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  DraftSummary,
  EmailListQuery,
  EmailSummary,
  Folder,
  MarkReadScope,
  OutboxItem,
} from "@mailx/generated/accounts";

import {
  GlassButton,
  GlassPillGroup,
  GlassSurface,
} from "@/components/glass/GlassPrimitives";
import { FolderDrawer } from "@/features/mail/FolderDrawer";
import {
  MailRow,
  normalizeMobileSwipeAction,
  type SupportedMobileSwipeAction,
} from "@/features/mail/MailRow";
import { MoveFolderModal } from "@/features/mail/MoveFolderModal";
import { UndoToast } from "@/features/mail/UndoToast";
import { canAccountSend } from "@/lib/compose-helpers";
import {
  buildGroupedMailRows,
  type DateGroupKey,
  type MailListRowItem,
} from "@/lib/date-groups";
import { formatMobileError } from "@/lib/errors";
import {
  generateUuidV4,
  MailxApiError,
  mobileClient,
} from "@/lib/mobile-client";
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
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const queryClient = useQueryClient();
  const {
    ready,
    initializing,
    initError,
    retryInit,
    accounts,
    syncStates,
    settings,
    scope,
    setScope,
    undoToast,
    showToast,
  } = useMailxApp();

  const [drawerOpen, setDrawerOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchText, setSearchText] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [refreshing, setRefreshing] = useState(false);

  // Multi-select batch state
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const selectionMode = selectedIds.size > 0;
  const [moveModalVisible, setMoveModalVisible] = useState(false);
  const [busyActionId, setBusyActionId] = useState<string | null>(null);

  const previewDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    const timer = setTimeout(() => {
      setDebouncedSearch(searchText.trim());
    }, 240);
    return () => clearTimeout(timer);
  }, [searchText]);

  // Clear selection when scope/search/filter changes
  useEffect(() => {
    setSelectedIds(new Set());
  }, [scope, debouncedSearch, unreadOnly]);

  const accountsById = useMemo(() => {
    const map = new Map(accounts.map((acc) => [acc.id, acc]));
    return map;
  }, [accounts]);

  const baseQuery = useMemo<Omit<EmailListQuery, "cursor">>(() => {
    const q: Omit<EmailListQuery, "cursor"> = {
      accountIds: null,
      folderId: null,
      folderRole: null,
      excludeFolderRoles: [],
      archive: null,
      text: debouncedSearch || null,
      unread: unreadOnly ? true : null,
      keepIds: [],
      starred: null,
      hasAttachment: null,
      fromAddress: null,
      groupSenders: false,
      receivedAfter: null,
      receivedBefore: null,
      limit: PAGE_SIZE,
    };

    if (scope.kind === "unifiedInbox") {
      q.folderRole = "inbox";
    } else if (scope.kind === "starred") {
      q.starred = true;
      q.excludeFolderRoles = ["trash", "junk"];
    } else if (scope.kind === "archived") {
      q.archive = "only";
      if (scope.accountId) q.accountIds = [scope.accountId];
    } else if (scope.kind === "folder") {
      q.accountIds = [scope.accountId];
      q.folderId = scope.folderId;
    }

    return q;
  }, [scope, debouncedSearch, unreadOnly]);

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

  const emailsQuery = useInfiniteQuery({
    queryKey: ["emails", baseQuery],
    queryFn: ({ pageParam }) =>
      mobileClient.emailsList({
        ...baseQuery,
        cursor: (pageParam as string | null) ?? null,
      }),
    initialPageParam: null as string | null,
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
    enabled: ready && accounts.length > 0 && !isDraftsScope && !isOutboxScope,
  });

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

  const activeOutboxItems = useMemo(
    () => activeOutboxQuery.data ?? [],
    [activeOutboxQuery.data],
  );
  const attentionOutboxItems = useMemo(
    () =>
      activeOutboxItems.filter(
        (item) =>
          item.state === "failed" ||
          item.state === "unknown" ||
          (item.state === "accepted" && item.copyStatus === "failed"),
      ),
    [activeOutboxItems],
  );
  const hasSendableAccount = useMemo(
    () => accounts.some(canAccountSend),
    [accounts],
  );
  const filteredDrafts = useMemo(() => {
    const list = draftsQuery.data ?? [];
    if (!debouncedSearch) return list;
    const needle = debouncedSearch.toLowerCase();
    return list.filter(
      (draft) =>
        draft.subject.toLowerCase().includes(needle) ||
        draft.preview.toLowerCase().includes(needle) ||
        draft.to.some(
          (addr) =>
            addr.address.toLowerCase().includes(needle) ||
            (addr.name ?? "").toLowerCase().includes(needle),
        ),
    );
  }, [draftsQuery.data, debouncedSearch]);

  const emails = useMemo(
    () => emailsQuery.data?.pages.flatMap((page) => page.items) ?? [],
    [emailsQuery.data],
  );

  const groupByDate = settings?.settings.appearance.groupByDate ?? true;
  const weekStartsOn = settings?.settings.appearance.weekStartsOn ?? "monday";
  const showDividers = settings?.settings.appearance.listDividers ?? false;
  const showOfflineMarker =
    settings?.settings.appearance.showOfflineMarker ?? true;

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

  const isAnySyncing = useMemo(
    () => Object.values(syncStates).some((s) => s.phase === "syncing"),
    [syncStates],
  );

  const headerTitle = useMemo(() => {
    if (scope.kind === "unifiedInbox") {
      return t("mail:unifiedInbox", { defaultValue: "All Inboxes" });
    }
    if (scope.kind === "starred") {
      return t("mail:starred", { defaultValue: "Starred" });
    }
    if (scope.kind === "archived") {
      return t("mail:archived", { defaultValue: "Archived" });
    }
    if (scope.kind === "drafts") {
      return t("mail:localDrafts", { defaultValue: "Drafts" });
    }
    if (scope.kind === "outbox") {
      return t("mail:outbox", { defaultValue: "Outbox" });
    }
    return scope.folderName;
  }, [scope, t]);

  const refreshAll = useCallback(async () => {
    setRefreshing(true);
    try {
      if (scope.kind === "drafts") {
        await queryClient.invalidateQueries({ queryKey: ["drafts"] });
        return;
      }
      if (scope.kind === "outbox") {
        await queryClient.invalidateQueries({ queryKey: ["outbox"] });
        return;
      }
      const targetIds =
        scope.kind === "folder"
          ? [scope.accountId]
          : accounts.map((a) => a.id);
      await Promise.allSettled(
        targetIds.map((id) => mobileClient.accountsRefreshSync(id)),
      );
      await queryClient.invalidateQueries({ queryKey: ["emails"] });
      await queryClient.invalidateQueries({ queryKey: ["folders"] });
      await queryClient.invalidateQueries({ queryKey: ["outbox"] });
    } finally {
      setRefreshing(false);
    }
  }, [accounts, scope, queryClient]);

  const invalidateMail = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ["emails"] });
    void queryClient.invalidateQueries({ queryKey: ["folders"] });
    void queryClient.invalidateQueries({ queryKey: ["drafts"] });
    void queryClient.invalidateQueries({ queryKey: ["outbox"] });
  }, [queryClient]);

  const handleOpenCompose = useCallback(() => {
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    const rawPreferredId =
      scope.kind === "folder"
        ? scope.accountId
        : scope.kind === "drafts"
          ? scope.accountId
          : undefined;
    const preferredAccount = rawPreferredId
      ? accountsById.get(rawPreferredId)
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
  }, [accountsById, router, scope]);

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

  const handleRetryFailedOutboxItem = useCallback(
    async (item: OutboxItem) => {
      if (busyActionId) return;
      setBusyActionId(item.id);
      try {
        if (item.state === "queued") {
          if (item.attempts > 0) {
            await mobileClient.outboxRetryNow(item.id);
          } else {
            await mobileClient.outboxSendNow(item.id);
          }
        } else if (item.state === "failed" && item.draftId) {
          const draft = await mobileClient.draftGet(item.draftId);
          await mobileClient.outboxQueueSend({
            draftId: draft.id,
            expectedRevision: draft.revision,
            clientMutationId: generateUuidV4(),
          });
        } else if (item.state === "accepted" && item.copyStatus === "failed") {
          await mobileClient.outboxRetrySentCopy(item.id);
          invalidateMail();
          showToast(
            t("mail:outboxView.copyRetried", {
              defaultValue: "Retrying Sent copy",
            }),
          );
          return;
        }
        invalidateMail();
        showToast(
          t("mail:outboxView.requeued", {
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
        showToast(formatMobileError(error, t));
      } finally {
        setBusyActionId(null);
      }
    },
    [busyActionId, invalidateMail, router, showToast, t],
  );

  const handleDeleteOutboxItem = useCallback(
    (item: OutboxItem) => {
      if (busyActionId) return;
      Alert.alert(
        t("mail:outboxView.deleteConfirmTitle", {
          defaultValue: "Remove outbox item & draft?",
        }),
        t("mail:outboxView.deleteConfirmMessage", {
          defaultValue:
            "Removing this outbox item also permanently deletes its draft.",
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
        ],
      );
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
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(email.id)) next.delete(email.id);
      else next.add(email.id);
      return next;
    });
  }, []);

  const handleRowPress = useCallback(
    (email: EmailSummary) => {
      if (selectionMode) {
        handleToggleSelection(email);
        return;
      }
      router.push(`/email/${encodeURIComponent(email.id)}`);
    },
    [selectionMode, handleToggleSelection, router],
  );

  const executeDelete = useCallback(
    async (ids: string[], confirmedPermanent = false) => {
      try {
        const result = await mobileClient.emailDelete(ids, {
          confirmedPermanent,
          partial: ids.length > 1,
        });
        invalidateMail();
        setSelectedIds(new Set());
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
                onPress: () => void executeDelete(ids, true),
              },
            ],
          );
          return;
        }
        showToast(formatMobileError(error, t));
      }
    },
    [invalidateMail, showToast, t],
  );

  const handleSwipeAction = useCallback(
    async (email: EmailSummary, action: SupportedMobileSwipeAction) => {
      try {
        switch (action) {
          case "read":
            await mobileClient.emailSetFlag(email.id, "read", !email.isRead);
            invalidateMail();
            break;
          case "star":
            await mobileClient.emailSetFlag(
              email.id,
              "starred",
              !email.isStarred,
            );
            invalidateMail();
            break;
          case "archive": {
            const outcome = email.archived
              ? await mobileClient.emailUnarchive([email.id])
              : await mobileClient.emailArchive([email.id]);
            invalidateMail();
            showToast(
              email.archived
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
          case "delete":
            await executeDelete([email.id], false);
            break;
        }
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      }
    },
    [executeDelete, invalidateMail, showToast, t],
  );

  const selectedEmails = useMemo(
    () => emails.filter((e) => selectedIds.has(e.id)),
    [emails, selectedIds],
  );

  const selectedAccountId = useMemo(() => {
    const uniqueAccounts = new Set(selectedEmails.map((e) => e.accountId));
    return uniqueAccounts.size === 1 ? selectedEmails[0]?.accountId ?? null : null;
  }, [selectedEmails]);

  const handleBatchFlag = async (flag: "read" | "starred") => {
    const ids = Array.from(selectedIds);
    if (ids.length === 0) return;
    const wanted =
      flag === "read"
        ? selectedEmails.some((e) => !e.isRead)
        : selectedEmails.some((e) => !e.isStarred);
    try {
      await mobileClient.emailsSetFlag(ids, flag, wanted);
      invalidateMail();
      setSelectedIds(new Set());
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleBatchArchive = async () => {
    const ids = Array.from(selectedIds);
    if (ids.length === 0) return;
    const isArchivedScope = scope.kind === "archived";
    try {
      const outcome = isArchivedScope
        ? await mobileClient.emailUnarchive(ids, true)
        : await mobileClient.emailArchive(ids, true);
      invalidateMail();
      setSelectedIds(new Set());
      showToast(
        isArchivedScope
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
    const ids = Array.from(selectedIds);
    setMoveModalVisible(false);
    if (ids.length === 0) return;
    try {
      const moved = await mobileClient.emailMove(ids, target.id, true);
      invalidateMail();
      setSelectedIds(new Set());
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
    let markScope: MarkReadScope | null = null;
    if (scope.kind === "unifiedInbox") {
      markScope = { kind: "unifiedRole", role: "inbox" } as unknown as MarkReadScope;
    } else if (scope.kind === "folder") {
      markScope = { kind: "folder", folderId: scope.folderId } as unknown as MarkReadScope;
    } else if (scope.kind === "archived") {
      markScope = {
        kind: "archived",
        accountId: scope.accountId ?? null,
      } as unknown as MarkReadScope;
    }
    if (!markScope) return;

    try {
      const outcome = await mobileClient.mailMarkScopeRead(markScope);
      if (Platform.OS === "ios") {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      }
      invalidateMail();
      if (outcome.changedCount > 0) {
        showToast(
          t("mail:markedAllRead", {
            count: outcome.changedCount,
            defaultValue: `Marked ${outcome.changedCount} read`,
          }),
        );
      }
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleViewableItemsChanged = useRef(
    ({ viewableItems }: { viewableItems: { item: MailListRowItem }[] }) => {
      const missingIds = viewableItems
        .map((v) => v.item)
        .filter(
          (item): item is Extract<MailListRowItem, { kind: "email" }> =>
            item.kind === "email" && item.email.previewState === "missing",
        )
        .map((item) => item.email.id);

      if (missingIds.length === 0) return;
      if (previewDebounceRef.current) {
        clearTimeout(previewDebounceRef.current);
      }
      previewDebounceRef.current = setTimeout(() => {
        void mobileClient.emailRequestPreviews(missingIds).catch(() => undefined);
      }, 250);
    },
  ).current;

  if (initializing) {
    return (
      <View style={[styles.centered, { backgroundColor: palette.surface }]}>
        <ActivityIndicator size="large" color={palette.primary} />
      </View>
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
          active
          onPress={retryInit}
          label={t("common:retry", { defaultValue: "Retry" })}
          accessibilityLabel={t("common:retry", { defaultValue: "Retry" })}
          icon={<Ionicons name="refresh" size={16} color={palette.primary} />}
        />
      </View>
    );
  }

  const showAccountIndicator =
    accounts.length > 1 && scope.kind !== "folder";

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
            <GlassButton
              compact
              onPress={() => setSelectedIds(new Set())}
              label={t("common:done", { defaultValue: "Done" })}
              accessibilityLabel={t("common:done", { defaultValue: "Done" })}
            />
            <Text style={[styles.headerTitle, { color: palette.text }]}>
              {t("mail:selectedCount", {
                count: selectedIds.size,
                defaultValue: `${selectedIds.size} selected`,
              })}
            </Text>
            <GlassButton
              compact
              onPress={() =>
                setSelectedIds(new Set(emails.slice(0, 500).map((e) => e.id)))
              }
              label={t("mail:selectAll", { defaultValue: "All" })}
              accessibilityLabel={t("mail:selectAll", { defaultValue: "All" })}
            />
          </View>
        ) : (
          <View style={styles.headerRow}>
            <GlassButton
              compact
              onPress={() => setDrawerOpen(true)}
              accessibilityLabel={t("mail:openFolders", {
                defaultValue: "Open folders",
              })}
              icon={<Ionicons name="menu" size={20} color={palette.text} />}
            />

            <View style={styles.titleCenter}>
              <Text
                style={[styles.headerTitle, { color: palette.text }]}
                numberOfLines={1}
              >
                {headerTitle}
              </Text>
              {isAnySyncing ? (
                <ActivityIndicator size="small" color={palette.primary} />
              ) : null}
            </View>

            <GlassPillGroup spacing={6}>
              {!isOutboxScope ? (
                <GlassButton
                  compact
                  active={searchOpen || Boolean(debouncedSearch)}
                  onPress={() => {
                    if (searchOpen) {
                      setSearchText("");
                      setDebouncedSearch("");
                      setSearchOpen(false);
                    } else {
                      setSearchOpen(true);
                    }
                  }}
                  accessibilityLabel={t("common:search", {
                    defaultValue: "Search",
                  })}
                  icon={
                    <Ionicons
                      name={searchOpen ? "close" : "search"}
                      size={18}
                      color={
                        searchOpen || debouncedSearch
                          ? palette.primary
                          : palette.text
                      }
                    />
                  }
                />
              ) : null}
              <GlassButton
                compact
                onPress={() => router.push("/settings")}
                accessibilityLabel={t("settings:title", {
                  defaultValue: "Settings",
                })}
                icon={
                  <Ionicons
                    name="settings-outline"
                    size={18}
                    color={palette.text}
                  />
                }
              />
            </GlassPillGroup>
          </View>
        )}

        {/* Search input bar */}
        {searchOpen && !selectionMode && !isOutboxScope ? (
          <GlassSurface borderRadius={16} style={styles.searchBar}>
            <Ionicons name="search" size={16} color={palette.textSubtle} />
            <TextInput
              value={searchText}
              onChangeText={setSearchText}
              placeholder={t("mail:searchPlaceholder", {
                defaultValue: "Search local mail…",
              })}
              placeholderTextColor={palette.textSubtle}
              style={[styles.searchInput, { color: palette.text }]}
              autoFocus
              returnKeyType="search"
              clearButtonMode="while-editing"
            />
          </GlassSurface>
        ) : null}

        {/* Filter pills */}
        {accounts.length > 0 &&
        !selectionMode &&
        !isDraftsScope &&
        !isOutboxScope ? (
          <View style={styles.filterRow}>
            <GlassPillGroup spacing={8}>
              <GlassButton
                compact
                active={!unreadOnly}
                onPress={() => setUnreadOnly(false)}
                label={t("mail:filters.all", { defaultValue: "All" })}
                accessibilityLabel={t("mail:filters.all", {
                  defaultValue: "All",
                })}
              />
              <GlassButton
                compact
                active={unreadOnly}
                onPress={() => setUnreadOnly(true)}
                label={t("mail:filters.unread", { defaultValue: "Unread" })}
                accessibilityLabel={t("mail:filters.unread", {
                  defaultValue: "Unread",
                })}
              />
            </GlassPillGroup>

            {scope.kind !== "starred" ? (
              <GlassButton
                compact
                onPress={() => void handleMarkScopeRead()}
                accessibilityLabel={t("mail:actions.markAllRead", {
                  defaultValue: "Mark all read",
                })}
                icon={
                  <Ionicons
                    name="checkmark-done-outline"
                    size={17}
                    color={palette.textMuted}
                  />
                }
              />
            ) : null}
          </View>
        ) : null}
      </View>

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
          <View style={styles.outboxAlertActions}>
            {attentionOutboxItems.some(
              (item) =>
                (item.state === "failed" && item.draftId) ||
                (item.state === "accepted" && item.copyStatus === "failed"),
            ) ? (
              <Pressable
                disabled={busyActionId !== null}
                onPress={() => void handleRetryAllFailedOutbox()}
                style={[
                  styles.bannerActionBtn,
                  { backgroundColor: palette.surface },
                  busyActionId !== null ? { opacity: 0.5 } : undefined,
                ]}
              >
                <Text
                  style={[
                    styles.bannerActionText,
                    { color: palette.destructive },
                  ]}
                >
                  {t("common:retry", { defaultValue: "Retry" })}
                </Text>
              </Pressable>
            ) : null}
            <Pressable
              onPress={() => setScope({ kind: "outbox" })}
              style={[
                styles.bannerActionBtn,
                { backgroundColor: palette.destructive },
              ]}
            >
              <Text style={[styles.bannerActionText, { color: "#ffffff" }]}>
                {t("mail:outboxView.view", { defaultValue: "View" })}
              </Text>
            </Pressable>
          </View>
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
          <Pressable
            onPress={() =>
              setScope({
                kind: "drafts",
                accountId:
                  scope.kind === "folder" ? scope.accountId : undefined,
              })
            }
            style={[
              styles.bannerActionBtn,
              { backgroundColor: palette.selectionBg },
            ]}
          >
            <Text
              style={[styles.bannerActionText, { color: palette.primary }]}
            >
              {t("mail:draftsView.openLocalDrafts", {
                defaultValue: "View Drafts",
              })}
            </Text>
          </Pressable>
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
            active
            onPress={() => router.push("/accounts/add")}
            label={t("accounts:addAccount", { defaultValue: "Add account" })}
            accessibilityLabel={t("accounts:addAccount", {
              defaultValue: "Add account",
            })}
            icon={<Ionicons name="add" size={18} color={palette.primary} />}
          />
        </View>
      ) : isDraftsScope ? (
        draftsQuery.isLoading ? (
          <View style={styles.centered}>
            <ActivityIndicator color={palette.primary} />
          </View>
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
            {filteredDrafts.map((draft) => {
              const acc = accountsById.get(draft.accountId);
              const recipientsLabel =
                draft.to.length > 0
                  ? draft.to.map((r) => r.name || r.address).join(", ")
                  : t("mail:draftsView.noRecipients", {
                      defaultValue: "(No recipients)",
                    });
              return (
                <Pressable
                  key={draft.id}
                  onPress={() =>
                    router.push({
                      pathname: "/compose",
                      params: { draftId: draft.id },
                    })
                  }
                  style={({ pressed }) => [
                    styles.cardRow,
                    {
                      backgroundColor: pressed
                        ? palette.surfaceMuted
                        : palette.canvas,
                      borderColor: palette.listDivider,
                    },
                  ]}
                >
                  <View style={styles.cardHeaderRow}>
                    <View style={styles.cardTitleGroup}>
                      <View
                        style={[
                          styles.draftBadge,
                          { backgroundColor: palette.selectionBg },
                        ]}
                      >
                        <Text
                          style={[
                            styles.draftBadgeText,
                            { color: palette.primary },
                          ]}
                        >
                          {t("mail:draftsView.badge", {
                            defaultValue: "Draft",
                          })}
                        </Text>
                      </View>
                      <Text
                        style={[styles.cardPrimaryText, { color: palette.text }]}
                        numberOfLines={1}
                      >
                        {recipientsLabel}
                      </Text>
                    </View>
                    <Pressable
                      disabled={busyActionId !== null}
                      onPress={() => handleDeleteDraft(draft)}
                      hitSlop={8}
                      accessibilityLabel={t("mail:actions.delete", {
                        defaultValue: "Delete",
                      })}
                    >
                      <Ionicons
                        name="trash-outline"
                        size={17}
                        color={palette.textSubtle}
                      />
                    </Pressable>
                  </View>
                  <Text
                    style={[styles.cardSubject, { color: palette.text }]}
                    numberOfLines={1}
                  >
                    {draft.subject.trim() ||
                      t("mail:noSubject", { defaultValue: "(No subject)" })}
                  </Text>
                  {draft.preview.trim() ? (
                    <Text
                      style={[
                        styles.cardPreview,
                        { color: palette.textMuted },
                      ]}
                      numberOfLines={1}
                    >
                      {draft.preview.trim()}
                    </Text>
                  ) : null}
                  {accounts.length > 1 && acc ? (
                    <Text
                      style={[
                        styles.cardAccountText,
                        { color: palette.textSubtle },
                      ]}
                      numberOfLines={1}
                    >
                      {acc.emailAddress}
                    </Text>
                  ) : null}
                </Pressable>
              );
            })}
          </ScrollView>
        )
      ) : isOutboxScope ? (
        activeOutboxQuery.isLoading ? (
          <View style={styles.centered}>
            <ActivityIndicator color={palette.primary} />
          </View>
        ) : activeOutboxItems.length === 0 ? (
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
            {activeOutboxItems.map((item) => {
              const isCopyFailed =
                item.state === "accepted" && item.copyStatus === "failed";
              const isCopyPending =
                item.state === "accepted" && item.copyStatus === "pending";
              const isAttention =
                item.state === "failed" ||
                item.state === "unknown" ||
                isCopyFailed;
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
                      : isCopyFailed
                        ? t("mail:outboxView.stateCopyFailed", {
                            defaultValue: "Sent · Copy Failed",
                          })
                        : isCopyPending
                          ? t("mail:outboxView.stateCopyPending", {
                              defaultValue: "Sent · Saving Copy",
                            })
                          : t("mail:outboxView.stateQueued", {
                              defaultValue: "Queued",
                            });
              const recipientsText =
                item.recipients.join(", ") ||
                t("mail:draftsView.noRecipients", {
                  defaultValue: "(No recipients)",
                });

              return (
                <View
                  key={item.id}
                  style={[
                    styles.cardRow,
                    {
                      backgroundColor: palette.canvas,
                      borderColor: isAttention
                        ? palette.destructive
                        : palette.listDivider,
                    },
                  ]}
                >
                  <View style={styles.cardHeaderRow}>
                    <View
                      style={[
                        styles.draftBadge,
                        {
                          backgroundColor: isAttention
                            ? palette.destructiveBg
                            : palette.selectionBg,
                        },
                      ]}
                    >
                      <Text
                        style={[
                          styles.draftBadgeText,
                          {
                            color: isAttention
                              ? palette.destructive
                              : palette.primary,
                          },
                        ]}
                      >
                        {stateLabel}
                      </Text>
                    </View>
                    {item.state === "sending" || isCopyPending || isItemBusy ? (
                      <ActivityIndicator size="small" color={palette.primary} />
                    ) : null}
                  </View>

                  <Text
                    style={[styles.cardPrimaryText, { color: palette.text }]}
                    numberOfLines={1}
                  >
                    {recipientsText}
                  </Text>
                  <Text
                    style={[styles.cardSubject, { color: palette.text }]}
                    numberOfLines={1}
                  >
                    {item.subject.trim() ||
                      t("mail:noSubject", { defaultValue: "(No subject)" })}
                  </Text>

                  {item.error ? (
                    <Text
                      style={[
                        styles.outboxErrorDetail,
                        { color: palette.destructive },
                      ]}
                    >
                      {item.error.text || item.error.reason}
                    </Text>
                  ) : isCopyFailed && item.copyError ? (
                    <Text
                      style={[
                        styles.outboxErrorDetail,
                        { color: palette.destructive },
                      ]}
                    >
                      {item.copyError}
                    </Text>
                  ) : item.state === "unknown" ? (
                    <Text
                      style={[
                        styles.outboxErrorDetail,
                        { color: palette.destructive },
                      ]}
                    >
                      {t("mail:outboxView.unknownHint", {
                        defaultValue:
                          "Connection dropped after submission. Check Sent before deciding.",
                      })}
                    </Text>
                  ) : null}

                  <View style={styles.outboxCardActions}>
                    {item.state === "queued" ? (
                      <>
                        <Pressable
                          disabled={busyActionId !== null}
                          onPress={() => void handleRetryFailedOutboxItem(item)}
                          style={[
                            styles.outboxBtn,
                            { backgroundColor: palette.selectionBg },
                            busyActionId !== null ? { opacity: 0.5 } : undefined,
                          ]}
                        >
                          <Text
                            style={[
                              styles.outboxBtnText,
                              { color: palette.primary },
                            ]}
                          >
                            {t("mail:outboxView.sendNow", {
                              defaultValue: "Send now",
                            })}
                          </Text>
                        </Pressable>
                        <Pressable
                          disabled={busyActionId !== null}
                          onPress={() => void handleCancelAndEditOutbox(item)}
                          style={[
                            styles.outboxBtn,
                            { backgroundColor: palette.surfaceMuted },
                            busyActionId !== null ? { opacity: 0.5 } : undefined,
                          ]}
                        >
                          <Text
                            style={[
                              styles.outboxBtnText,
                              { color: palette.text },
                            ]}
                          >
                            {t("mail:outboxView.cancelAndEdit", {
                              defaultValue: "Cancel & Edit",
                            })}
                          </Text>
                        </Pressable>
                        <Pressable
                          disabled={busyActionId !== null}
                          onPress={() => handleDeleteOutboxItem(item)}
                          style={[
                            styles.outboxBtn,
                            { backgroundColor: palette.destructiveBg },
                            busyActionId !== null ? { opacity: 0.5 } : undefined,
                          ]}
                        >
                          <Text
                            style={[
                              styles.outboxBtnText,
                              { color: palette.destructive },
                            ]}
                          >
                            {t("mail:actions.delete", {
                              defaultValue: "Delete",
                            })}
                          </Text>
                        </Pressable>
                      </>
                    ) : null}

                    {item.state === "failed" ? (
                      <>
                        {item.draftId ? (
                          <Pressable
                            disabled={busyActionId !== null}
                            onPress={() =>
                              void handleRetryFailedOutboxItem(item)
                            }
                            style={[
                              styles.outboxBtn,
                              { backgroundColor: palette.selectionBg },
                              busyActionId !== null ? { opacity: 0.5 } : undefined,
                            ]}
                          >
                            <Text
                              style={[
                                styles.outboxBtnText,
                                { color: palette.primary },
                              ]}
                            >
                              {t("common:retry", { defaultValue: "Retry" })}
                            </Text>
                          </Pressable>
                        ) : null}
                        {item.draftId ? (
                          <Pressable
                            disabled={busyActionId !== null}
                            onPress={() =>
                              router.push({
                                pathname: "/compose",
                                params: { draftId: item.draftId! },
                              })
                            }
                            style={[
                              styles.outboxBtn,
                              { backgroundColor: palette.surfaceMuted },
                              busyActionId !== null ? { opacity: 0.5 } : undefined,
                            ]}
                          >
                            <Text
                              style={[
                                styles.outboxBtnText,
                                { color: palette.text },
                              ]}
                            >
                              {t("mail:outboxView.editDraft", {
                                defaultValue: "Edit draft",
                              })}
                            </Text>
                          </Pressable>
                        ) : null}
                        <Pressable
                          disabled={busyActionId !== null}
                          onPress={() => handleDeleteOutboxItem(item)}
                          style={[
                            styles.outboxBtn,
                            { backgroundColor: palette.destructiveBg },
                            busyActionId !== null ? { opacity: 0.5 } : undefined,
                          ]}
                        >
                          <Text
                            style={[
                              styles.outboxBtnText,
                              { color: palette.destructive },
                            ]}
                          >
                            {t("mail:actions.delete", {
                              defaultValue: "Delete",
                            })}
                          </Text>
                        </Pressable>
                      </>
                    ) : null}

                    {isCopyFailed ? (
                      <Pressable
                        disabled={busyActionId !== null}
                        onPress={() => void handleRetryFailedOutboxItem(item)}
                        style={[
                          styles.outboxBtn,
                          { backgroundColor: palette.selectionBg },
                          busyActionId !== null ? { opacity: 0.5 } : undefined,
                        ]}
                      >
                        <Text
                          style={[
                            styles.outboxBtnText,
                            { color: palette.primary },
                          ]}
                        >
                          {t("mail:outboxView.retryCopy", {
                            defaultValue: "Retry Sent copy",
                          })}
                        </Text>
                      </Pressable>
                    ) : null}

                    {item.state === "unknown" ? (
                      <>
                        <Pressable
                          disabled={busyActionId !== null}
                          onPress={() =>
                            void handleResolveUnknownOutbox(item, "markSent")
                          }
                          style={[
                            styles.outboxBtn,
                            { backgroundColor: palette.surfaceMuted },
                            busyActionId !== null ? { opacity: 0.5 } : undefined,
                          ]}
                        >
                          <Text
                            style={[
                              styles.outboxBtnText,
                              { color: palette.text },
                            ]}
                          >
                            {t("mail:outboxView.markSent", {
                              defaultValue: "Mark Sent",
                            })}
                          </Text>
                        </Pressable>
                        <Pressable
                          disabled={busyActionId !== null}
                          onPress={() =>
                            void handleResolveUnknownOutbox(item, "resend")
                          }
                          style={[
                            styles.outboxBtn,
                            { backgroundColor: palette.selectionBg },
                            busyActionId !== null ? { opacity: 0.5 } : undefined,
                          ]}
                        >
                          <Text
                            style={[
                              styles.outboxBtnText,
                              { color: palette.primary },
                            ]}
                          >
                            {t("mail:outboxView.resend", {
                              defaultValue: "Resend",
                            })}
                          </Text>
                        </Pressable>
                      </>
                    ) : null}
                  </View>
                </View>
              );
            })}
          </ScrollView>
        )
      ) : emailsQuery.isLoading ? (
        <View style={styles.centered}>
          <ActivityIndicator color={palette.primary} />
        </View>
      ) : rows.length === 0 ? (
        <View style={[styles.centered, styles.errorPad]}>
          <Ionicons
            name="file-tray-outline"
            size={44}
            color={palette.textSubtle}
          />
          <Text style={[styles.emptyTitle, { color: palette.text }]}>
            {debouncedSearch
              ? t("mail:noSearchResults", { defaultValue: "No matching mail" })
              : t("mail:emptyFolder", { defaultValue: "No messages here" })}
          </Text>
          <GlassButton
            compact
            onPress={() => void refreshAll()}
            label={t("common:refresh", { defaultValue: "Refresh" })}
            accessibilityLabel={t("common:refresh", {
              defaultValue: "Refresh",
            })}
            icon={<Ionicons name="refresh" size={15} color={palette.text} />}
          />
        </View>
      ) : (
        <FlashList
          data={rows}
          keyExtractor={(item) => item.id}
          getItemType={(item) => item.kind}
          onViewableItemsChanged={handleViewableItemsChanged}
          viewabilityConfig={{ itemVisiblePercentThreshold: 30 }}
          onEndReached={() => {
            if (emailsQuery.hasNextPage && !emailsQuery.isFetchingNextPage) {
              void emailsQuery.fetchNextPage();
            }
          }}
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
          renderItem={({ item }) => {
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
            return (
              <MailRow
                email={item.email}
                group={item.group}
                account={accountsById.get(item.email.accountId)}
                showAccountIndicator={showAccountIndicator}
                showDivider={showDividers}
                showOfflineMarker={showOfflineMarker}
                selectionMode={selectionMode}
                selected={selectedIds.has(item.email.id)}
                swipeLeftAction={swipeLeftAction}
                swipeRightAction={swipeRightAction}
                onPress={handleRowPress}
                onLongPress={handleToggleSelection}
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

      {/* Floating Liquid Glass multi-select action dock */}
      {selectionMode ? (
        <View
          pointerEvents="box-none"
          style={[
            styles.floatingDock,
            { bottom: Math.max(insets.bottom, 12) + 8 },
          ]}
        >
          <GlassPillGroup spacing={10}>
            <GlassButton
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
            <GlassButton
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
            <GlassButton
              onPress={() => void handleBatchArchive()}
              accessibilityLabel={t("mail:actions.archive", {
                defaultValue: "Archive",
              })}
              icon={
                <Ionicons
                  name="archive-outline"
                  size={20}
                  color={palette.archiveTeal}
                />
              }
            />
            {selectedAccountId ? (
              <GlassButton
                onPress={() => setMoveModalVisible(true)}
                accessibilityLabel={t("mail:actions.moveToFolder", {
                  defaultValue: "Move",
                })}
                icon={
                  <Ionicons
                    name="folder-outline"
                    size={20}
                    color={palette.moveIndigo}
                  />
                }
              />
            ) : null}
            <GlassButton
              destructive
              onPress={() =>
                void executeDelete(Array.from(selectedIds), false)
              }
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
          </GlassPillGroup>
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
          <Pressable
            onPress={handleOpenCompose}
            accessibilityRole="button"
            accessibilityLabel={t("mail:compose", { defaultValue: "Compose" })}
            style={({ pressed }) => [
              styles.composeFabPressable,
              pressed ? styles.composeFabPressed : undefined,
            ]}
          >
            <GlassSurface
              borderRadius={28}
              isInteractive
              style={styles.composeFabSurface}
            >
              <Ionicons
                name="create-outline"
                size={24}
                color={palette.primary}
              />
            </GlassSurface>
          </Pressable>
        </View>
      ) : null}

      <UndoToast bottomOffset={selectionMode ? 72 : 12} />

      <FolderDrawer
        visible={drawerOpen}
        onClose={() => setDrawerOpen(false)}
        onOpenAddAccount={() => router.push("/accounts/add")}
        onOpenAccounts={() => router.push("/accounts")}
        onOpenSettings={() => router.push("/settings")}
      />

      <MoveFolderModal
        visible={moveModalVisible}
        accountId={selectedAccountId}
        excludeFolderId={scope.kind === "folder" ? scope.folderId : null}
        onSelectFolder={(folder) => void handleBatchMove(folder)}
        onClose={() => setMoveModalVisible(false)}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  centered: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    gap: 12,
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
    justifyContent: "space-between",
    gap: 10,
  },
  titleCenter: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 6,
  },
  headerTitle: {
    fontSize: 17,
    fontWeight: "700",
  },
  searchBar: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 12,
    height: 40,
  },
  searchInput: {
    flex: 1,
    fontSize: 15,
    paddingVertical: 6,
  },
  filterRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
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
  outboxAlertActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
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
  bannerActionBtn: {
    paddingHorizontal: 10,
    paddingVertical: 6,
    borderRadius: 10,
  },
  bannerActionText: {
    fontSize: 12,
    fontWeight: "700",
  },
  cardRow: {
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 14,
    paddingVertical: 12,
    gap: 5,
  },
  cardHeaderRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  cardTitleGroup: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  draftBadge: {
    paddingHorizontal: 7,
    paddingVertical: 2,
    borderRadius: 6,
  },
  draftBadgeText: {
    fontSize: 11,
    fontWeight: "700",
  },
  cardPrimaryText: {
    flex: 1,
    fontSize: 14,
    fontWeight: "600",
  },
  cardSubject: {
    fontSize: 15,
    fontWeight: "600",
  },
  cardPreview: {
    fontSize: 13,
  },
  cardAccountText: {
    fontSize: 11,
    marginTop: 2,
  },
  outboxErrorDetail: {
    fontSize: 12,
    lineHeight: 17,
    marginTop: 2,
  },
  outboxCardActions: {
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    gap: 8,
    marginTop: 6,
  },
  outboxBtn: {
    paddingHorizontal: 11,
    paddingVertical: 6,
    borderRadius: 10,
  },
  outboxBtnText: {
    fontSize: 12,
    fontWeight: "600",
  },
  composeFabWrap: {
    position: "absolute",
    right: 20,
    zIndex: 35,
  },
  composeFabPressable: {
    shadowColor: "#000000",
    shadowOpacity: 0.16,
    shadowRadius: 10,
    shadowOffset: { width: 0, height: 4 },
    elevation: 6,
  },
  composeFabPressed: {
    transform: [{ scale: 0.94 }],
  },
  composeFabSurface: {
    width: 56,
    height: 56,
    alignItems: "center",
    justifyContent: "center",
  },
});
