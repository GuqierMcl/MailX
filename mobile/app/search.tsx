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
  Keyboard,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { FlashList } from "@shopify/flash-list";
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  DraftSummary,
  EmailSummary,
  ListDensity,
  MailboxLabel,
  PreviewLines,
} from "@mailx/generated/accounts";

import {
  GlassButton,
  GlassInputCapsule,
  GlassPillGroup,
} from "@/components/glass/GlassPrimitives";
import { HighlightedText } from "@/features/mail/HighlightedText";
import { MailListSkeleton } from "@/features/mail/MailListSkeleton";
import {
  MailRow,
  normalizeMobileSwipeAction,
  type SupportedMobileSwipeAction,
} from "@/features/mail/MailRow";
import { SnoozeSheet } from "@/features/mail/SnoozeSheet";
import { UndoToast } from "@/features/mail/UndoToast";
import { useEmailPagination } from "@/features/mail/useEmailPagination";
import { useListVerificationCodes } from "@/features/mail/useListVerificationCodes";
import { getAvatarInitial, getTintedAvatarColors } from "@/lib/avatar";
import {
  buildGroupedMailRows,
  classifyDateGroup,
  formatMobileMailTime,
  type DateGroupKey,
  type MailListRowItem,
} from "@/lib/date-groups";
import { formatMobileError } from "@/lib/errors";
import {
  getAccountInlineColors,
  getMailRowMetrics,
  shouldShowRowDivider,
} from "@/lib/mail-card-helpers";
import { MailxApiError, mobileClient } from "@/lib/mobile-client";
import { parseHighlightTerms } from "@/lib/search-highlight";
import {
  buildSearchEmailQuery,
  DEFAULT_SEARCH_PAGE_SIZE,
  defaultSearchScopeMode,
  effectiveAccountArchiveMode,
  isArchivedOrInArchiveFolder,
  isDraftsSearchScope,
  resolveScopeDisplayTitle,
  type SearchScopeMode,
} from "@/lib/search-query";
import {
  addRecentSearch,
  clearRecentSearches,
  loadRecentSearches,
  removeRecentSearch,
} from "@/lib/search-storage";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

const SEARCH_CAPSULE_HEIGHT = 38;
const SEARCH_CAPSULE_RADIUS = 19;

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

export default function SearchScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t, i18n } = useTranslation();
  const { palette } = useMailxTheme();
  const queryClient = useQueryClient();
  const { ready, accounts, settings, scope, showToast } = useMailxApp();

  const inputRef = useRef<React.ComponentRef<typeof TextInput> | null>(null);
  const [searchText, setSearchText] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const [focused, setFocused] = useState(false);
  const [scopeMode, setScopeMode] = useState<SearchScopeMode>(() =>
    defaultSearchScopeMode(scope),
  );
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [starredOnly, setStarredOnly] = useState(false);
  const [hasAttachmentOnly, setHasAttachmentOnly] = useState(false);
  const [selectedTagIds, setSelectedTagIds] = useState<string[]>([]);
  const [snoozeTarget, setSnoozeTarget] = useState<EmailSummary | null>(null);
  const [recentSearches, setRecentSearches] = useState<string[]>(() =>
    loadRecentSearches(),
  );

  const previewDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const otpDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (previewDebounceRef.current) clearTimeout(previewDebounceRef.current);
      if (otpDebounceRef.current) clearTimeout(otpDebounceRef.current);
    },
    [],
  );

  useEffect(() => {
    const timer = setTimeout(() => {
      setDebouncedSearch(searchText.trim());
    }, 200);
    return () => clearTimeout(timer);
  }, [searchText]);

  const handleClose = useCallback(() => {
    Keyboard.dismiss();
    if (router.canGoBack()) {
      router.back();
    } else {
      router.replace("/");
    }
  }, [router]);

  const currentScopeTitle = useMemo(
    () => resolveScopeDisplayTitle(scope, t),
    [scope, t],
  );
  const showCurrentScopeOption = scope.kind !== "outbox";
  const searchingDrafts = isDraftsSearchScope(scope, scopeMode);

  const hasActiveQuery =
    debouncedSearch.length > 0 ||
    (!searchingDrafts &&
      (unreadOnly ||
        starredOnly ||
        hasAttachmentOnly ||
        selectedTagIds.length > 0));

  const accountsById = useMemo(
    () => new Map(accounts.map((acc) => [acc.id, acc])),
    [accounts],
  );

  const tagsQuery = useQuery({
    queryKey: ["tags"],
    queryFn: () => mobileClient.tagsList(),
    enabled: ready && accounts.length > 0,
  });

  const tagsById = useMemo(
    () => new Map((tagsQuery.data ?? []).map((tag) => [tag.id, tag])),
    [tagsQuery.data],
  );

  const highlightTerms = useMemo(
    () => parseHighlightTerms(debouncedSearch),
    [debouncedSearch],
  );

  const folderQueries = useQueries({
    queries: accounts.map((account) => ({
      queryKey: ["folders", account.id],
      queryFn: () => mobileClient.foldersList(account.id),
      enabled: ready,
    })),
  });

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

  const searchEmailQuery = useMemo(
    () =>
      buildSearchEmailQuery({
        scope,
        scopeMode,
        text: debouncedSearch,
        unreadOnly,
        starredOnly,
        hasAttachmentOnly,
        tagIds: selectedTagIds,
        serverArchive: useServerArchive,
        serverArchiveAccountIds,
        limit: DEFAULT_SEARCH_PAGE_SIZE,
      }),
    [
      scope,
      scopeMode,
      debouncedSearch,
      unreadOnly,
      starredOnly,
      hasAttachmentOnly,
      selectedTagIds,
      useServerArchive,
      serverArchiveAccountIds,
    ],
  );

  const emailsQuery = useEmailPagination(
    "search",
    searchEmailQuery,
    ready && accounts.length > 0 && hasActiveQuery && !searchingDrafts,
  );

  const { canAct, beginAction } = emailsQuery;
  useLayoutEffect(() => setSnoozeTarget(null), [canAct]);

  const draftsScopeAccountId =
    scope.kind === "drafts" ? (scope.accountId ?? null) : null;

  const draftsQuery = useQuery({
    queryKey: ["drafts", draftsScopeAccountId],
    queryFn: () => mobileClient.draftsList(draftsScopeAccountId),
    enabled: ready && accounts.length > 0 && searchingDrafts && hasActiveQuery,
  });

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
  const listDensity: ListDensity =
    settings?.settings.appearance.listDensity ?? "default";
  const previewLines: PreviewLines =
    settings?.settings.appearance.previewLines ?? "two";
  const mailboxLabel: MailboxLabel =
    settings?.settings.appearance.mailboxLabel ?? "name";

  const verificationCodes = useListVerificationCodes(
    ready && accounts.length > 0 && hasActiveQuery && !searchingDrafts,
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

  const invalidateMail = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ["emails"] });
    void queryClient.invalidateQueries({ queryKey: ["folders"] });
    void queryClient.invalidateQueries({ queryKey: ["tags"] });
    void queryClient.invalidateQueries({ queryKey: ["drafts"] });
  }, [queryClient]);

  const recordQueryIfNeeded = useCallback((raw: string) => {
    const trimmed = raw.trim();
    if (!trimmed) return;
    setRecentSearches(addRecentSearch(trimmed));
  }, []);

  const handleCommitRecent = useCallback(() => {
    const trimmed = searchText.trim();
    if (trimmed) {
      setDebouncedSearch(trimmed);
      setRecentSearches(addRecentSearch(trimmed));
    }
  }, [searchText]);

  const handleSelectRecent = useCallback((entry: string) => {
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    setSearchText(entry);
    setDebouncedSearch(entry);
    setRecentSearches(addRecentSearch(entry));
  }, []);

  const handleRowPress = useCallback(
    (email: EmailSummary) => {
      recordQueryIfNeeded(searchText);
      Keyboard.dismiss();
      router.push(
        scopeMode === "current" && useServerArchive
          ? `/email/${encodeURIComponent(email.id)}?serverArchive=1`
          : `/email/${encodeURIComponent(email.id)}`,
      );
    },
    [recordQueryIfNeeded, router, scopeMode, searchText, useServerArchive],
  );

  const handleDraftPress = useCallback(
    (draft: DraftSummary) => {
      recordQueryIfNeeded(searchText);
      Keyboard.dismiss();
      router.push({ pathname: "/compose", params: { draftId: draft.id } });
    },
    [recordQueryIfNeeded, router, searchText],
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
    [beginAction, invalidateMail, showToast, t],
  );

  const handleSwipeAction = useCallback(
    async (email: EmailSummary, action: SupportedMobileSwipeAction) => {
      if (!canAct([email.id])) return;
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
            const unarchiving = isArchivedOrInArchiveFolder(
              email,
              allFolders,
              scopeMode === "current" && useServerArchive,
            );
            const outcome = unarchiving
              ? await mobileClient.emailUnarchive([email.id])
              : await mobileClient.emailArchive([email.id]);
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
          case "delete":
            await executeDelete([email.id]);
            break;
          case "snooze":
            if (beginAction([email.id])) setSnoozeTarget(email);
            break;
          case "setAside": {
            const outcome = await mobileClient.emailSetAside([email.id], false);
            invalidateMail();
            if (outcome.changedCount > 0) {
              showToast(
                t("mail:snooze.setAsideDone", { defaultValue: "Set aside" }),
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
                  defaultValue: "Only messages in Inbox can be snoozed or set aside",
                }),
              );
            }
            break;
          }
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
      scopeMode,
      showToast,
      t,
      useServerArchive,
    ],
  );

  const handleViewableItemsChanged = useRef(
    ({ viewableItems }: { viewableItems: Array<{ item: MailListRowItem }> }) => {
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

  const isSentFolder =
    scopeMode === "current" &&
    ((scope.kind === "folder" && scope.folderRole === "sent") ||
      (scope.kind === "unified" && scope.role === "sent"));
  const activeTagId =
    scopeMode === "current" && scope.kind === "tag" ? scope.tagId : null;
  const isSnoozedView = scopeMode === "current" && scope.kind === "snoozed";
  const isSetAsideView = scopeMode === "current" && scope.kind === "setAside";
  const isArchivedView = scopeMode === "current" && scope.kind === "archived";
  const tagIndicator = settings?.settings.appearance.tagIndicator ?? "dotAndName";
  const tagsList = tagsQuery.data ?? [];
  const toggleSearchTag = (tagId: string) => {
    setSelectedTagIds((prev) =>
      prev.includes(tagId) ? prev.filter((id) => id !== tagId) : [...prev, tagId],
    );
  };
  const showAccountIndicator =
    accounts.length > 1 &&
    (scopeMode === "all" ||
      (scope.kind !== "folder" &&
        !(
          (scope.kind === "unread" ||
            scope.kind === "starred" ||
            scope.kind === "snoozed" ||
            scope.kind === "archived" ||
            scope.kind === "drafts") &&
          Boolean(scope.accountId)
        )));

  const placeholderText =
    scopeMode === "all"
      ? t("mail:searchView.placeholderAll", {
          defaultValue: "Search all local mail…",
        })
      : t("mail:searchView.placeholderScoped", {
          scope: currentScopeTitle,
          defaultValue: `Search in ${currentScopeTitle}…`,
        });

  const listExtraData = useMemo(
    () => ({
      debouncedSearch,
      mailboxLabel,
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
      debouncedSearch,
      mailboxLabel,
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

  const draftMetrics = getMailRowMetrics(listDensity, previewLines);

  return (
    <View style={[styles.container, { backgroundColor: palette.surface }]}>
      {/* Top sheet chrome (native vertical pull-down dismiss handled by Stack) */}
      <View
        style={[
          styles.topChrome,
          {
            paddingTop: insets.top + 4,
            backgroundColor: palette.surface,
          },
        ]}
      >
        <View style={styles.grabberWrap} accessible={false}>
          <View
            style={[
              styles.grabber,
              { backgroundColor: palette.sheetGrabber },
            ]}
          />
        </View>

        <View style={styles.searchBarRow}>
          <GlassInputCapsule
            focused={focused}
            height={SEARCH_CAPSULE_HEIGHT}
            borderRadius={SEARCH_CAPSULE_RADIUS}
            style={styles.capsuleInner}
          >
            <Pressable
              onPress={() => inputRef.current?.focus()}
              hitSlop={6}
              accessible={false}
            >
              <Ionicons
                name="search"
                size={17}
                color={palette.textSubtle}
                style={styles.searchIcon}
              />
            </Pressable>

            <TextInput
              ref={inputRef}
              autoFocus
              value={searchText}
              onChangeText={setSearchText}
              onFocus={() => setFocused(true)}
              onBlur={() => setFocused(false)}
              onSubmitEditing={handleCommitRecent}
              placeholder={placeholderText}
              placeholderTextColor={palette.textSubtle}
              style={[styles.input, { color: palette.text }]}
              returnKeyType="search"
              autoCorrect={false}
              autoCapitalize="none"
              clearButtonMode="never"
            />

            {searchText.length > 0 ? (
              <Pressable
                onPress={() => {
                  setSearchText("");
                  setDebouncedSearch("");
                  inputRef.current?.focus();
                }}
                hitSlop={8}
                accessibilityRole="button"
                accessibilityLabel={t("common:clear", {
                  defaultValue: "Clear",
                })}
                style={styles.clearTap}
              >
                <Ionicons
                  name="close-circle"
                  size={17}
                  color={palette.textSubtle}
                />
              </Pressable>
            ) : null}
          </GlassInputCapsule>

          <GlassButton
            compact
            variant="nav"
            onPress={handleClose}
            accessibilityLabel={t("mail:closeSearch", {
              defaultValue: "Close search",
            })}
            icon={<Ionicons name="close" size={20} color={palette.text} />}
          />
        </View>

        {/* Horizontal Text-Only filter chips */}
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          keyboardShouldPersistTaps="handled"
          contentContainerStyle={styles.filterScroll}
        >
          {showCurrentScopeOption ? (
            <GlassPillGroup spacing={6}>
              <GlassButton
                compact
                active={scopeMode === "all"}
                onPress={() => setScopeMode("all")}
                label={t("mail:searchView.allMail", {
                  defaultValue: "All Mail",
                })}
                accessibilityLabel={t("mail:searchView.allMail", {
                  defaultValue: "All Mail",
                })}
              />
              <GlassButton
                compact
                active={scopeMode === "current"}
                onPress={() => setScopeMode("current")}
                label={currentScopeTitle}
                accessibilityLabel={currentScopeTitle}
              />
            </GlassPillGroup>
          ) : null}

          {!searchingDrafts ? (
            <GlassPillGroup spacing={6}>
              <GlassButton
                compact
                active={unreadOnly}
                onPress={() => setUnreadOnly((v) => !v)}
                label={t("mail:filters.unread", { defaultValue: "Unread" })}
                accessibilityLabel={t("mail:filters.unread", {
                  defaultValue: "Unread",
                })}
              />
              <GlassButton
                compact
                active={starredOnly}
                onPress={() => setStarredOnly((v) => !v)}
                label={t("mail:nav.starred", { defaultValue: "Starred" })}
                accessibilityLabel={t("mail:nav.starred", {
                  defaultValue: "Starred",
                })}
              />
              <GlassButton
                compact
                active={hasAttachmentOnly}
                onPress={() => setHasAttachmentOnly((v) => !v)}
                label={t("mail:searchView.hasAttachment", {
                  defaultValue: "Attachments",
                })}
                accessibilityLabel={t("mail:searchView.hasAttachment", {
                  defaultValue: "Attachments",
                })}
              />
            </GlassPillGroup>
          ) : null}

          {!searchingDrafts && tagsList.length > 0 ? (
            <GlassPillGroup spacing={6}>
              {tagsList.map((tag) => {
                const active = selectedTagIds.includes(tag.id);
                return (
                  <GlassButton
                    key={tag.id}
                    compact
                    active={active}
                    onPress={() => toggleSearchTag(tag.id)}
                    label={tag.name}
                    accessibilityLabel={tag.name}
                  />
                );
              })}
            </GlassPillGroup>
          ) : null}
        </ScrollView>
      </View>

      {/* Main Search Body */}
      {!hasActiveQuery ? (
        recentSearches.length > 0 ? (
          <ScrollView
            style={styles.flexOne}
            keyboardShouldPersistTaps="handled"
            keyboardDismissMode="on-drag"
            contentContainerStyle={{
              paddingTop: 6,
              paddingBottom: insets.bottom + 24,
            }}
          >
            <View style={styles.recentHeaderRow}>
              <Text
                style={[styles.recentHeaderText, { color: palette.textSubtle }]}
              >
                {t("mail:searchView.recentTitle", {
                  defaultValue: "Recent Searches",
                })}
              </Text>
              <GlassButton
                compact
                variant="ghost"
                onPress={() => setRecentSearches(clearRecentSearches())}
                label={t("mail:searchView.clearRecent", {
                  defaultValue: "Clear",
                })}
                accessibilityLabel={t("mail:searchView.clearRecent", {
                  defaultValue: "Clear",
                })}
              />
            </View>

            {recentSearches.map((entry) => (
              <View key={entry} style={styles.recentRow}>
                <Pressable
                  onPress={() => handleSelectRecent(entry)}
                  style={({ pressed }) => [
                    styles.recentMainTap,
                    {
                      backgroundColor: pressed
                        ? palette.rowPressBg
                        : "transparent",
                    },
                  ]}
                >
                  <Ionicons
                    name="time-outline"
                    size={17}
                    color={palette.textSubtle}
                  />
                  <Text
                    style={[styles.recentQueryText, { color: palette.text }]}
                    numberOfLines={1}
                  >
                    {entry}
                  </Text>
                </Pressable>
                <GlassButton
                  compact
                  variant="ghost"
                  onPress={() => setRecentSearches(removeRecentSearch(entry))}
                  accessibilityLabel={t("mail:searchView.removeRecent", {
                    defaultValue: "Remove recent search",
                  })}
                  icon={
                    <Ionicons
                      name="close"
                      size={16}
                      color={palette.textSubtle}
                    />
                  }
                />
              </View>
            ))}
          </ScrollView>
        ) : (
          <Pressable style={styles.idleCentered} onPress={Keyboard.dismiss}>
            <Ionicons
              name="search-outline"
              size={38}
              color={palette.textSubtle}
            />
            <Text style={[styles.idleHintText, { color: palette.textMuted }]}>
              {t("mail:searchView.idleHint", {
                defaultValue: "Search subject, sender, recipient, or body",
              })}
            </Text>
          </Pressable>
        )
      ) : searchingDrafts ? (
        draftsQuery.isLoading ? (
          <MailListSkeleton />
        ) : filteredDrafts.length === 0 ? (
          <Pressable style={styles.idleCentered} onPress={Keyboard.dismiss}>
            <Ionicons
              name="document-text-outline"
              size={40}
              color={palette.textSubtle}
            />
            <Text style={[styles.emptyTitle, { color: palette.text }]}>
              {t("mail:noSearchResults", { defaultValue: "No matching mail" })}
            </Text>
          </Pressable>
        ) : (
          <ScrollView
            style={styles.flexOne}
            keyboardShouldPersistTaps="handled"
            keyboardDismissMode="on-drag"
            contentContainerStyle={{
              paddingTop: 4,
              paddingBottom: insets.bottom + 24,
            }}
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
                    onPress={() => handleDraftPress(draft)}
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
                          <HighlightedText
                            text={recipientsLabel}
                            terms={highlightTerms}
                            style={[
                              styles.draftPrimaryText,
                              { color: palette.text },
                            ]}
                            numberOfLines={1}
                          />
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

                      <HighlightedText
                        text={
                          draft.subject.trim() ||
                          t("mail:noSubject", { defaultValue: "(No subject)" })
                        }
                        terms={highlightTerms}
                        style={[
                          styles.draftSubjectText,
                          { color: palette.textMuted },
                        ]}
                        numberOfLines={1}
                      />

                      {previewLines !== "none" && draft.preview.trim() ? (
                        <HighlightedText
                          text={draft.preview.trim()}
                          terms={highlightTerms}
                          previewLines={previewLines}
                          style={[
                            styles.draftPreviewText,
                            { color: palette.textSubtle },
                          ]}
                          numberOfLines={draftMetrics.previewLinesCount}
                        />
                      ) : null}
                    </View>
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
      ) : emailsQuery.isLoading ? (
        <MailListSkeleton />
      ) : emailsQuery.isError || emailsQuery.stopped ? (
        <View style={styles.idleCentered}>
          <Ionicons
            name="alert-circle-outline"
            size={38}
            color={palette.destructive}
          />
          <Text style={[styles.idleHintText, { color: palette.textMuted }]}>
            {emailsQuery.stopped
              ? t("mail:groupingChanged")
              : formatMobileError(emailsQuery.error, t)}
          </Text>
          <GlassButton
            compact
            active
            onPress={() => void emailsQuery.retry()}
            label={t("common:retry", { defaultValue: "Retry" })}
            accessibilityLabel={t("common:retry", { defaultValue: "Retry" })}
          />
        </View>
      ) : rows.length === 0 ? (
        <Pressable style={styles.idleCentered} onPress={Keyboard.dismiss}>
          <Ionicons
            name="search-outline"
            size={40}
            color={palette.textSubtle}
          />
          <Text style={[styles.emptyTitle, { color: palette.text }]}>
            {t("mail:noSearchResults", { defaultValue: "No matching mail" })}
          </Text>
        </Pressable>
      ) : (
        <FlashList
          data={rows}
          extraData={listExtraData}
          keyExtractor={(item) => item.id}
          getItemType={(item) => item.kind}
          keyboardShouldPersistTaps="handled"
          keyboardDismissMode="on-drag"
          onViewableItemsChanged={handleViewableItemsChanged}
          viewabilityConfig={{ itemVisiblePercentThreshold: 30 }}
          onEndReached={emailsQuery.loadMore}
          onEndReachedThreshold={0.4}
          contentContainerStyle={{
            paddingBottom: insets.bottom + 24,
          }}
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
            const showDividerAfter = shouldShowRowDivider({
              listDividers: showDividers,
              currentSelected: false,
              nextIsRow: nextRow?.kind === "email",
              nextSelected: false,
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
                highlightTerms={highlightTerms}
                verificationCodes={verificationCodes}
                selectionMode={false}
                selected={false}
                swipeLeftAction={swipeLeftAction}
                swipeRightAction={swipeRightAction}
                onPress={handleRowPress}
                onLongPress={handleRowPress}
                onToggleSelect={handleRowPress}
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

      <UndoToast bottomOffset={12} />

      <SnoozeSheet
        visible={Boolean(snoozeTarget)}
        onClose={() => setSnoozeTarget(null)}
        currentUntil={snoozeTarget?.snoozedUntil ?? null}
        isSetAside={isSetAsideView}
        weekStartsOn={weekStartsOn}
        onPickDate={(date) => {
          if (!snoozeTarget || !canAct([snoozeTarget.id])) return;
          const targetId = snoozeTarget.id;
          void mobileClient
            .emailSnooze([targetId], date.toISOString(), false)
            .then((outcome) => {
              invalidateMail();
              if (outcome.changedCount > 0) {
                showToast(
                  t("mail:snooze.snoozedDone", { defaultValue: "Snoozed" }),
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
          if (!snoozeTarget || !canAct([snoozeTarget.id])) return;
          const targetId = snoozeTarget.id;
          void mobileClient
            .emailSetAside([targetId], false)
            .then((outcome) => {
              invalidateMail();
              if (outcome.changedCount > 0) {
                showToast(
                  t("mail:snooze.setAsideDone", { defaultValue: "Set aside" }),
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
        onUnsnooze={
          snoozeTarget?.snoozedUntil
            ? () => {
                if (!canAct([snoozeTarget.id])) return;
                const targetId = snoozeTarget.id;
                void mobileClient
                  .emailUnsnooze([targetId], false)
                  .then((outcome) => {
                    invalidateMail();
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
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  flexOne: {
    flex: 1,
  },
  topChrome: {
    paddingBottom: 6,
  },
  grabberWrap: {
    alignItems: "center",
    paddingTop: 2,
    paddingBottom: 8,
  },
  grabber: {
    width: 36,
    height: 4,
    borderRadius: 2,
  },
  searchBarRow: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 14,
    gap: 8,
  },
  capsuleInner: {
    flex: 1,
    minWidth: 0,
    paddingLeft: 12,
    paddingRight: 8,
    gap: 6,
  },
  searchIcon: {
    flexShrink: 0,
  },
  input: {
    flex: 1,
    minWidth: 0,
    height: SEARCH_CAPSULE_HEIGHT,
    fontSize: 15,
    paddingVertical: 0,
    includeFontPadding: false,
  },
  clearTap: {
    width: 24,
    height: 24,
    alignItems: "center",
    justifyContent: "center",
  },
  filterScroll: {
    paddingHorizontal: 14,
    paddingTop: 10,
    paddingBottom: 4,
    gap: 8,
    alignItems: "center",
  },
  recentHeaderRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingLeft: 18,
    paddingRight: 10,
    paddingTop: 6,
    paddingBottom: 2,
  },
  recentHeaderText: {
    fontSize: 12,
    fontWeight: "600",
    letterSpacing: 0.2,
  },
  recentRow: {
    flexDirection: "row",
    alignItems: "center",
    paddingRight: 8,
  },
  recentMainTap: {
    flex: 1,
    minWidth: 0,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingVertical: 11,
    paddingLeft: 18,
    paddingRight: 8,
    borderRadius: 10,
  },
  recentQueryText: {
    flex: 1,
    minWidth: 0,
    fontSize: 15,
  },
  idleCentered: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    paddingHorizontal: 32,
    paddingBottom: 64,
    gap: 10,
  },
  idleHintText: {
    fontSize: 14,
    textAlign: "center",
    lineHeight: 20,
  },
  emptyTitle: {
    fontSize: 16,
    fontWeight: "600",
    textAlign: "center",
  },
  groupHeader: {
    paddingHorizontal: 16,
    paddingTop: 12,
    paddingBottom: 4,
  },
  groupHeaderText: {
    fontSize: 12,
    fontWeight: "600",
    letterSpacing: 0.2,
  },
  footerLoader: {
    paddingVertical: 16,
    alignItems: "center",
  },
  draftListRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    paddingLeft: 20,
    paddingRight: 16,
    gap: 11,
  },
  draftAvatar: {
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
    marginTop: 2,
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
  draftBadge: {
    paddingHorizontal: 6,
    paddingVertical: 1.5,
    borderRadius: 5,
    flexShrink: 0,
  },
  draftBadgeText: {
    fontSize: 11,
    fontWeight: "600",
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
    flexShrink: 1,
    maxWidth: 96,
  },
  draftAccountInlineBar: {
    width: 2.5,
    height: 11,
    borderRadius: 1.25,
    flexShrink: 0,
  },
  draftAccountInlineText: {
    fontSize: 11.5,
    fontWeight: "400",
    flexShrink: 1,
  },
  draftTimeText: {
    fontSize: 12,
    fontVariant: ["tabular-nums"],
    flexShrink: 0,
  },
  draftSubjectText: {
    fontSize: 14,
  },
  draftPreviewText: {
    fontSize: 13,
    lineHeight: 18,
  },
  draftRowDivider: {
    height: StyleSheet.hairlineWidth,
    marginRight: 16,
  },
});
