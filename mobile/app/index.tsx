import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Platform,
  RefreshControl,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { FlashList } from "@shopify/flash-list";
import { useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  EmailListQuery,
  EmailSummary,
  Folder,
  MarkReadScope,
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
import {
  buildGroupedMailRows,
  type DateGroupKey,
  type MailListRowItem,
} from "@/lib/date-groups";
import { formatMobileError } from "@/lib/errors";
import { MailxApiError, mobileClient } from "@/lib/mobile-client";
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

  const emailsQuery = useInfiniteQuery({
    queryKey: ["emails", baseQuery],
    queryFn: ({ pageParam }) =>
      mobileClient.emailsList({
        ...baseQuery,
        cursor: (pageParam as string | null) ?? null,
      }),
    initialPageParam: null as string | null,
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
    enabled: ready && accounts.length > 0,
  });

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
    return scope.folderName;
  }, [scope, t]);

  const refreshAll = useCallback(async () => {
    setRefreshing(true);
    try {
      const targetIds =
        scope.kind === "folder"
          ? [scope.accountId]
          : accounts.map((a) => a.id);
      await Promise.allSettled(
        targetIds.map((id) => mobileClient.accountsRefreshSync(id)),
      );
      await queryClient.invalidateQueries({ queryKey: ["emails"] });
      await queryClient.invalidateQueries({ queryKey: ["folders"] });
    } finally {
      setRefreshing(false);
    }
  }, [accounts, scope, queryClient]);

  const invalidateMail = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ["emails"] });
    void queryClient.invalidateQueries({ queryKey: ["folders"] });
  }, [queryClient]);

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
        {searchOpen && !selectionMode ? (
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
        {accounts.length > 0 && !selectionMode ? (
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

      {/* Main mail list or empty state */}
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
            paddingBottom: insets.bottom + (selectionMode ? 96 : 36),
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
});
