import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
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
import { Stack, useLocalSearchParams, useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  EmailSummary,
  Folder,
  ThreadOrder,
} from "@mailx/generated/accounts";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import { FailureBoundary } from "@/components/FailureBoundary";
import {
  GlassButton,
  GlassDockAction,
  GlassDockCapsule,
} from "@/components/glass/GlassPrimitives";
import { MoveFolderModal } from "@/features/mail/MoveFolderModal";
import {
  CollapsedMessageCard,
  ExpandedMessageCard,
  ReaderTagChips,
} from "@/features/mail/ReaderMessageCard";
import { SnoozeSheet } from "@/features/mail/SnoozeSheet";
import { TagPickerSheet } from "@/features/mail/TagPickerSheet";
import { UndoToast } from "@/features/mail/UndoToast";
import {
  buildMobileThreadStream,
  ensureMobileCardExpanded,
  getDistinctCardSubject,
  initialMobileExpandedOrder,
  MAX_MOBILE_EXPANDED_CARDS,
  neighborMessageAfterRemoval,
  orderThreadMessages,
  resolveInitialActiveMessageId,
  toggleMobileExpandedCard,
  type ReaderViewMode,
} from "@/lib/conversation-state";
import { formatMobileError } from "@/lib/errors";
import { accountFolderLabel } from "@/lib/folder-tree";
import { MailxApiError, mobileClient } from "@/lib/mobile-client";
import { isArchivedOrInArchiveFolder } from "@/lib/search-query";
import {
  rememberUserRemovedIds,
  resolveReaderAfterSyncLoss,
  wasRemovedByUser,
} from "@/lib/own-removals";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

export default function EmailReaderScreen() {
  const { id: rawId, serverArchive: rawServerArchive } = useLocalSearchParams<{
    id: string;
    serverArchive?: string;
  }>();
  const initialId = rawId ? decodeURIComponent(rawId) : "";
  const inServerArchiveView = rawServerArchive === "1";
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const { accounts, settings, scope, syncDataEpoch, showToast } = useMailxApp();
  const queryClient = useQueryClient();

  const [activeEmailId, setActiveEmailId] = useState(initialId);
  const [conversationSeedId, setConversationSeedId] = useState(initialId);
  const [viewModeOverride, setViewModeOverride] =
    useState<ReaderViewMode | null>(null);
  const [threadOrderOverride, setThreadOrderOverride] =
    useState<ThreadOrder | null>(null);
  const [expandedOrder, setExpandedOrder] = useState<string[]>(() =>
    initialId ? [initialId] : [],
  );
  const [showAllMiddle, setShowAllMiddle] = useState(false);
  const [moreModalVisible, setMoreModalVisible] = useState(false);
  const [moveModalVisible, setMoveModalVisible] = useState(false);
  const [snoozeSheetVisible, setSnoozeSheetVisible] = useState(false);
  const [tagSheetVisible, setTagSheetVisible] = useState(false);

  const initializedThreadForRef = useRef<string | null>(null);
  const autoMarkedIdsRef = useRef<Set<string>>(new Set());
  const autoMarkTimersRef = useRef<Map<string, ReturnType<typeof setTimeout>>>(
    new Map(),
  );
  const requestedPreviewsRef = useRef<Set<string>>(new Set());
  const ownRemovalsRef = useRef<Map<string, number>>(new Map());
  const lastSyncEpochRef = useRef(syncDataEpoch);
  const previousThreadRef = useRef<EmailSummary[]>([]);
  const notifiedServerRemovalForRef = useRef<string | null>(null);

  const clearAllAutoMarkTimers = useCallback(() => {
    for (const timer of autoMarkTimersRef.current.values()) {
      clearTimeout(timer);
    }
    autoMarkTimersRef.current.clear();
  }, []);

  const cancelAutoMarkTimer = useCallback((id: string, lock = false) => {
    const pending = autoMarkTimersRef.current.get(id);
    if (pending) {
      clearTimeout(pending);
      autoMarkTimersRef.current.delete(id);
    }
    if (lock) autoMarkedIdsRef.current.add(id);
  }, []);

  useEffect(() => {
    clearAllAutoMarkTimers();
    autoMarkedIdsRef.current.clear();
    setActiveEmailId(initialId);
    setConversationSeedId(initialId);
    setViewModeOverride(null);
    setThreadOrderOverride(null);
    setExpandedOrder(initialId ? [initialId] : []);
    setShowAllMiddle(false);
    initializedThreadForRef.current = null;
  }, [clearAllAutoMarkTimers, initialId]);

  const entryDetailQuery = useQuery({
    queryKey: ["emailDetail", initialId],
    queryFn: () => mobileClient.emailGet(initialId),
    enabled: Boolean(initialId),
  });

  const activeDetailQuery = useQuery({
    queryKey: ["emailDetail", activeEmailId],
    queryFn: () => mobileClient.emailGet(activeEmailId),
    enabled: Boolean(activeEmailId) && activeEmailId !== initialId,
  });

  const conversationQuery = useQuery({
    queryKey: ["conversation", conversationSeedId],
    queryFn: () => mobileClient.mailConversation(conversationSeedId),
    enabled: Boolean(conversationSeedId),
  });

  const tagsQuery = useQuery({
    queryKey: ["tags"],
    queryFn: () => mobileClient.tagsList(),
    enabled: accounts.length > 0,
  });

  const threadMessages = useMemo(
    () => conversationQuery.data?.messages ?? [],
    [conversationQuery.data?.messages],
  );
  const isMultiMessage = threadMessages.length > 1;

  const preferredConversationMode =
    settings?.settings.appearance.conversationMode ?? "listAndReader";
  const defaultViewMode: ReaderViewMode =
    isMultiMessage && preferredConversationMode !== "off" ? "thread" : "single";
  const effectiveMode: ReaderViewMode = isMultiMessage
    ? (viewModeOverride ?? defaultViewMode)
    : "single";

  const threadOrder: ThreadOrder =
    threadOrderOverride ??
    settings?.settings.appearance.threadOrder ??
    "oldestFirst";
  const threadExpand =
    settings?.settings.appearance.threadExpand ?? "unreadAndLatest";
  const collapseLongThreads =
    settings?.settings.appearance.collapseLongThreads ?? true;

  // Initialize smart expanded card list once the thread page loads
  useEffect(() => {
    if (!initialId || threadMessages.length === 0) return;
    if (initializedThreadForRef.current === initialId) return;
    initializedThreadForRef.current = initialId;
    const initialExpanded = initialMobileExpandedOrder(
      threadMessages,
      initialId,
      true,
      MAX_MOBILE_EXPANDED_CARDS,
      threadExpand,
    );
    setExpandedOrder(initialExpanded);
    const expandedSet = new Set(initialExpanded);
    setActiveEmailId(
      resolveInitialActiveMessageId(threadMessages, expandedSet, initialId),
    );
  }, [initialId, threadMessages, threadExpand]);

  // Request previews for collapsed thread cards that still lack a preview
  useEffect(() => {
    if (effectiveMode !== "thread" || threadMessages.length <= 1) return;
    const expandedSet = new Set(expandedOrder);
    const missingIds = threadMessages
      .filter(
        (msg) =>
          !expandedSet.has(msg.id) &&
          msg.previewState === "missing" &&
          !requestedPreviewsRef.current.has(msg.id),
      )
      .map((msg) => msg.id);
    if (missingIds.length === 0) return;
    missingIds.forEach((id) => requestedPreviewsRef.current.add(id));
    void mobileClient.emailRequestPreviews(missingIds).catch(() => undefined);
  }, [effectiveMode, expandedOrder, threadMessages]);

  const activeDetail =
    activeEmailId === initialId
      ? (entryDetailQuery.data ?? null)
      : (activeDetailQuery.data ?? entryDetailQuery.data ?? null);

  const activeSummary = useMemo<EmailSummary | null>(() => {
    if (activeDetail && activeDetail.summary.id === activeEmailId) {
      return activeDetail.summary;
    }
    const fromThread = threadMessages.find((msg) => msg.id === activeEmailId);
    if (fromThread) return fromThread;
    return entryDetailQuery.data?.summary ?? threadMessages[0] ?? null;
  }, [activeDetail, activeEmailId, entryDetailQuery.data, threadMessages]);

  const activeAccountId = activeSummary?.accountId ?? null;
  const foldersQuery = useQuery({
    queryKey: ["folders", activeAccountId],
    queryFn: () => mobileClient.foldersList(activeAccountId!),
    enabled: Boolean(activeAccountId),
  });

  const accountsById = useMemo(
    () => new Map(accounts.map((acc) => [acc.id, acc])),
    [accounts],
  );
  const foldersById = useMemo(
    () => new Map((foldersQuery.data ?? []).map((f) => [f.id, f])),
    [foldersQuery.data],
  );
  const tagsById = useMemo(
    () => new Map((tagsQuery.data ?? []).map((tag) => [tag.id, tag])),
    [tagsQuery.data],
  );

  const ownAddresses = useMemo(
    () =>
      new Set(
        accounts.map((acc) => acc.emailAddress.trim().toLowerCase()),
      ),
    [accounts],
  );

  const isOwnMessageSender = useCallback(
    (msg: EmailSummary) =>
      ownAddresses.has(msg.from.address.trim().toLowerCase()),
    [ownAddresses],
  );

  const resolveFolderLabel = useCallback(
    (msg: EmailSummary): string | null => {
      if (msg.archived) {
        return t("mail:nav.archived", { defaultValue: "Archive" });
      }
      if (msg.snoozedUntil) {
        return t("mail:nav.snoozed", { defaultValue: "Snoozed" });
      }
      const folder = foldersById.get(msg.folderId);
      return folder ? accountFolderLabel(folder, t) : null;
    },
    [foldersById, t],
  );

  const settingsLoaded = settings !== null;
  const autoMarkAsRead = settings?.settings.mail.autoMarkAsRead ?? true;
  const rawAutoMarkDelay = settings?.settings.mail.autoMarkAsReadDelaySeconds ?? 0;
  const autoMarkDelayMs = [0, 1, 2, 3, 5].includes(rawAutoMarkDelay)
    ? rawAutoMarkDelay * 1000
    : 0;
  useEffect(() => {
    return () => clearAllAutoMarkTimers();
  }, [clearAllAutoMarkTimers]);

  const handleAutoMarkRead = useCallback(
    (summary: EmailSummary) => {
      if (!settingsLoaded) return;
      if (autoMarkedIdsRef.current.has(summary.id) || summary.localOnly) return;
      if (!autoMarkAsRead || summary.isRead) {
        autoMarkedIdsRef.current.add(summary.id);
        return;
      }
      const run = () => {
        autoMarkTimersRef.current.delete(summary.id);
        autoMarkedIdsRef.current.add(summary.id);
        void mobileClient
          .emailSetFlag(summary.id, "read", true)
          .then(() => {
            void queryClient.invalidateQueries({ queryKey: ["emails"] });
            void queryClient.invalidateQueries({ queryKey: ["folders"] });
            void queryClient.invalidateQueries({
              queryKey: ["emailDetail", summary.id],
            });
            void queryClient.invalidateQueries({
              queryKey: ["conversation", conversationSeedId],
            });
          })
          .catch(() => undefined);
      };
      if (autoMarkDelayMs <= 0) {
        run();
        return;
      }
      const existing = autoMarkTimersRef.current.get(summary.id);
      if (existing) clearTimeout(existing);
      const timer = setTimeout(run, autoMarkDelayMs);
      autoMarkTimersRef.current.set(summary.id, timer);
      return () => {
        clearTimeout(timer);
        if (autoMarkTimersRef.current.get(summary.id) === timer) {
          autoMarkTimersRef.current.delete(summary.id);
        }
      };
    },
    [
      autoMarkAsRead,
      autoMarkDelayMs,
      conversationSeedId,
      queryClient,
      settingsLoaded,
    ],
  );

  const invalidateAll = useCallback(
    (emailId?: string) => {
      void queryClient.invalidateQueries({ queryKey: ["emails"] });
      void queryClient.invalidateQueries({ queryKey: ["folders"] });
      void queryClient.invalidateQueries({ queryKey: ["tags"] });
      void queryClient.invalidateQueries({
        queryKey: ["conversation", conversationSeedId],
      });
      if (emailId) {
        void queryClient.invalidateQueries({
          queryKey: ["emailDetail", emailId],
        });
      }
    },
    [conversationSeedId, queryClient],
  );

  const handleToggleFlag = async (flag: "read" | "starred") => {
    if (!activeSummary) return;
    if (flag === "read") {
      cancelAutoMarkTimer(activeSummary.id, true);
    }
    try {
      const nextValue =
        flag === "read" ? !activeSummary.isRead : !activeSummary.isStarred;
      await mobileClient.emailSetFlag(activeSummary.id, flag, nextValue);
      invalidateAll(activeSummary.id);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const advanceOrBackAfterRemoval = useCallback(
    (removedId: string) => {
      cancelAutoMarkTimer(removedId, true);
      if (effectiveMode === "thread" && threadMessages.length > 1) {
        const nextMsg = neighborMessageAfterRemoval(
          threadMessages,
          removedId,
          threadOrder,
        );
        if (nextMsg) {
          if (removedId === conversationSeedId) {
            setConversationSeedId(nextMsg.id);
          }
          setActiveEmailId(nextMsg.id);
          setExpandedOrder((prev) =>
            ensureMobileCardExpanded(
              prev.filter((id) => id !== removedId),
              nextMsg.id,
            ),
          );
          return;
        }
      }
      if (router.canGoBack()) {
        router.back();
      } else {
        router.replace("/");
      }
    },
    [conversationSeedId, effectiveMode, router, threadMessages, threadOrder],
  );

  useEffect(() => {
    if (threadMessages.length > 0) {
      previousThreadRef.current = threadMessages;
    }
  }, [threadMessages]);

  // PR #857 sync-loss guard: when sync settles and the active message was
  // replaced or removed on the server (not by our own user action), switch to
  // a surviving conversation neighbor or navigate back with a quiet explanation.
  useEffect(() => {
    if (syncDataEpoch === lastSyncEpochRef.current) return;
    lastSyncEpochRef.current = syncDataEpoch;
    if (!activeEmailId) return;

    let cancelled = false;
    void (async () => {
      let activeMissing = false;
      try {
        await mobileClient.emailGet(activeEmailId);
      } catch (error: unknown) {
        if (error instanceof MailxApiError && error.code === "notFound") {
          activeMissing = true;
        }
      }
      if (cancelled || !activeMissing) return;

      let latestMessages: EmailSummary[] = [];
      try {
        const conv = await mobileClient.mailConversation(conversationSeedId);
        latestMessages = conv.messages;
      } catch {
        latestMessages = [];
      }
      if (cancelled) return;

      const resolution = resolveReaderAfterSyncLoss({
        activeId: activeEmailId,
        activeMissing: true,
        previousThreadMessages: previousThreadRef.current,
        latestThreadMessages: latestMessages,
        removedByUser: wasRemovedByUser(ownRemovalsRef.current, activeEmailId),
        threadOrder,
      });
      if (resolution.action === "stay") return;

      if (
        resolution.notifyServerRemoved &&
        notifiedServerRemovalForRef.current !== activeEmailId
      ) {
        notifiedServerRemovalForRef.current = activeEmailId;
        showToast(
          t("mail:reader.removedOnServer", {
            defaultValue: "This message was updated or removed on the server",
          }),
        );
      }
      if (resolution.action === "switch") {
        cancelAutoMarkTimer(activeEmailId, true);
        if (activeEmailId === conversationSeedId) {
          setConversationSeedId(resolution.nextId);
        }
        setActiveEmailId(resolution.nextId);
        setExpandedOrder((prev) =>
          ensureMobileCardExpanded(
            prev.filter((id) => id !== activeEmailId),
            resolution.nextId,
          ),
        );
      } else {
        cancelAutoMarkTimer(activeEmailId, true);
        if (router.canGoBack()) {
          router.back();
        } else {
          router.replace("/");
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [
    syncDataEpoch,
    activeEmailId,
    conversationSeedId,
    cancelAutoMarkTimer,
    router,
    showToast,
    t,
  ]);

  const activeIsArchived = useMemo(
    () =>
      activeSummary
        ? isArchivedOrInArchiveFolder(
            activeSummary,
            foldersQuery.data ?? [],
            inServerArchiveView,
          )
        : false,
    [activeSummary, foldersQuery.data, inServerArchiveView],
  );

  const handleArchive = async () => {
    if (!activeSummary) return;
    const targetId = activeSummary.id;
    const unarchiving = activeIsArchived;
    cancelAutoMarkTimer(targetId, true);
    rememberUserRemovedIds(ownRemovalsRef.current, [targetId]);
    try {
      const outcome = unarchiving
        ? await mobileClient.emailUnarchive([targetId])
        : await mobileClient.emailArchive([targetId]);
      invalidateAll(targetId);
      showToast(
        unarchiving
          ? t("mail:movedToInbox", { defaultValue: "Moved to Inbox" })
          : t("mail:archivedSuccess", { defaultValue: "Archived" }),
        outcome.undoToken
          ? {
              onUndo: async () => {
                await mobileClient.emailUndoArchive(outcome.undoToken!);
                invalidateAll(targetId);
              },
            }
          : undefined,
      );
      advanceOrBackAfterRemoval(targetId);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleDelete = async (confirmedPermanent = false) => {
    if (!activeSummary) return;
    const targetId = activeSummary.id;
    cancelAutoMarkTimer(targetId, true);
    rememberUserRemovedIds(ownRemovalsRef.current, [targetId]);
    try {
      const res = await mobileClient.emailDelete([targetId], {
        confirmedPermanent,
      });
      invalidateAll(targetId);
      showToast(
        res.permanent
          ? t("mail:deletedPermanently", { defaultValue: "Deleted permanently" })
          : t("mail:movedToTrash", { defaultValue: "Moved to Trash" }),
        res.permanent
          ? undefined
          : {
              onUndo: async () => {
                await mobileClient.emailUndoDelete(res.batchId);
                invalidateAll(targetId);
              },
            },
      );
      advanceOrBackAfterRemoval(targetId);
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
              "This message cannot be recovered after permanent deletion.",
          }),
          [
            {
              text: t("common:cancel", { defaultValue: "Cancel" }),
              style: "cancel",
            },
            {
              text: t("mail:actions.delete", { defaultValue: "Delete" }),
              style: "destructive",
              onPress: () => void handleDelete(true),
            },
          ],
        );
        return;
      }
      showToast(formatMobileError(error, t));
    }
  };

  const handleMove = async (target: Folder) => {
    setMoveModalVisible(false);
    if (!activeSummary) return;
    const targetId = activeSummary.id;
    cancelAutoMarkTimer(targetId, true);
    rememberUserRemovedIds(ownRemovalsRef.current, [targetId]);
    try {
      const moved = await mobileClient.emailMove([targetId], target.id);
      invalidateAll(targetId);
      showToast(
        t("mail:movedToFolder", {
          folder: target.name,
          defaultValue: `Moved to ${target.name}`,
        }),
        moved.undoable
          ? {
              onUndo: async () => {
                await mobileClient.emailUndoMove(moved.batchId);
                invalidateAll(targetId);
              },
            }
          : undefined,
      );
      advanceOrBackAfterRemoval(targetId);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleRespond = useCallback(
    (emailId: string, mode: "reply" | "replyAll" | "forward") => {
      router.push({
        pathname: "/compose",
        params: { mode, emailId },
      });
    },
    [router],
  );

  const orderedMessages = useMemo(
    () => orderThreadMessages(threadMessages, threadOrder),
    [threadMessages, threadOrder],
  );

  const expandedSet = useMemo(() => new Set(expandedOrder), [expandedOrder]);

  const streamItems = useMemo(
    () =>
      buildMobileThreadStream(
        orderedMessages,
        expandedSet,
        showAllMiddle,
        collapseLongThreads,
      ),
    [orderedMessages, expandedSet, showAllMiddle, collapseLongThreads],
  );

  const headerSubject =
    (effectiveMode === "thread"
      ? threadMessages.find((m) => m.subject.trim())?.subject.trim() ||
        activeSummary?.subject?.trim()
      : activeSummary?.subject?.trim()) ||
    t("mail:noSubject", { defaultValue: "(No subject)" });

  const headerTagIds = useMemo(() => {
    if (effectiveMode === "single") {
      return activeSummary?.tagIds ?? [];
    }
    const seen = new Set<string>();
    const combined: string[] = [];
    for (const msg of threadMessages) {
      for (const id of msg.tagIds ?? []) {
        if (!seen.has(id)) {
          seen.add(id);
          combined.push(id);
        }
      }
    }
    return combined;
  }, [activeSummary?.tagIds, effectiveMode, threadMessages]);

  const toggleViewMode = () => {
    if (!isMultiMessage) return;
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    setViewModeOverride(effectiveMode === "thread" ? "single" : "thread");
  };

  const toggleThreadOrder = () => {
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    setThreadOrderOverride(
      threadOrder === "oldestFirst" ? "newestFirst" : "oldestFirst",
    );
  };

  return (
    <View style={[styles.container, { backgroundColor: palette.canvas }]}>
      <Stack.Screen
        options={{
          title: "",
          headerRight: () =>
            activeSummary ? (
              <View style={styles.headerRightActions}>
                {isMultiMessage ? (
                  <GlassButton
                    compact
                    inNativeHeader
                    active={effectiveMode === "thread"}
                    onPress={toggleViewMode}
                    label={
                      effectiveMode === "thread"
                        ? t("mail:reader.singleMode", {
                            defaultValue: "Single",
                          })
                        : t("mail:reader.threadModeCount", {
                            count: threadMessages.length,
                            defaultValue: `Thread · ${threadMessages.length}`,
                          })
                    }
                    accessibilityLabel={
                      effectiveMode === "thread"
                        ? t("mail:reader.singleMode", {
                            defaultValue: "Single",
                          })
                        : t("mail:reader.threadModeCount", {
                            count: threadMessages.length,
                            defaultValue: `Thread · ${threadMessages.length}`,
                          })
                    }
                  />
                ) : null}
                <GlassButton
                  compact
                  variant="nav"
                  inNativeHeader
                  onPress={() => void handleToggleFlag("read")}
                  accessibilityLabel={
                    activeSummary.isRead
                      ? t("mail:actions.markUnread", {
                          defaultValue: "Mark unread",
                        })
                      : t("mail:actions.markRead", {
                          defaultValue: "Mark read",
                        })
                  }
                  icon={
                    <Ionicons
                      name={
                        activeSummary.isRead
                          ? "mail-unread-outline"
                          : "mail-open-outline"
                      }
                      size={20}
                      color={
                        activeSummary.isRead ? palette.text : palette.unreadDot
                      }
                    />
                  }
                />
                <GlassButton
                  compact
                  variant="nav"
                  inNativeHeader
                  onPress={() => void handleToggleFlag("starred")}
                  accessibilityLabel={
                    activeSummary.isStarred
                      ? t("mail:actions.unstar", { defaultValue: "Unstar" })
                      : t("mail:actions.star", { defaultValue: "Star" })
                  }
                  icon={
                    <Ionicons
                      name={activeSummary.isStarred ? "star" : "star-outline"}
                      size={20}
                      color={
                        activeSummary.isStarred
                          ? palette.starAmber
                          : palette.text
                      }
                    />
                  }
                />
              </View>
            ) : null,
        }}
      />

      {!activeSummary ? (
        entryDetailQuery.isLoading ? (
          <View style={styles.centered}>
            <ActivityIndicator color={palette.primary} />
          </View>
        ) : (
          <View style={[styles.centered, { paddingHorizontal: 28 }]}>
            <Text style={[styles.errorText, { color: palette.textMuted }]}>
              {entryDetailQuery.error
                ? formatMobileError(entryDetailQuery.error, t)
                : t("mail:emptyFolder", { defaultValue: "Message unavailable" })}
            </Text>
            <GlassButton
              compact
              active
              onPress={() => void entryDetailQuery.refetch()}
              label={t("common:retry", { defaultValue: "Retry" })}
              accessibilityLabel={t("common:retry", { defaultValue: "Retry" })}
            />
          </View>
        )
      ) : (
        <ScrollView
          style={styles.flexOne}
          contentContainerStyle={[
            styles.scrollContent,
            { paddingBottom: Math.max(insets.bottom, 12) + 92 },
          ]}
          keyboardShouldPersistTaps="handled"
        >
          {/* Unified top subject + tag chips + subtle thread meta strip */}
          <View style={styles.subjectBlock}>
            <Text selectable style={[styles.subject, { color: palette.text }]}>
              {headerSubject}
            </Text>

            {headerTagIds.length > 0 ? (
              <FailureBoundary key={activeSummary.id} area="readerTags">
                <ReaderTagChips tagIds={headerTagIds} tagsById={tagsById} />
              </FailureBoundary>
            ) : null}

            {effectiveMode === "thread" && isMultiMessage ? (
              <View style={styles.threadMetaRow}>
                <Text
                  style={[styles.threadMetaText, { color: palette.textSubtle }]}
                >
                  {t("mail:reader.threadMessageCount", {
                    count: threadMessages.length,
                    defaultValue: `${threadMessages.length} messages`,
                  })}
                </Text>
                <GlassButton
                  compact
                  variant="ghost"
                  onPress={toggleThreadOrder}
                  accessibilityLabel={t("mail:reader.toggleThreadOrder", {
                    defaultValue: "Toggle conversation order",
                  })}
                  icon={
                    <Ionicons
                      name="swap-vertical-outline"
                      size={16}
                      color={palette.textMuted}
                    />
                  }
                />
              </View>
            ) : null}
          </View>

          {/* Unified Card Stream (1 card in Single mode; collapsed + expanded cards in Thread mode) */}
          {effectiveMode === "single" ? (
            <ExpandedMessageCard
              key={activeSummary.id}
              summary={activeSummary}
              initialDetail={activeDetail}
              isThreadMode={false}
              isActive
              showActiveHighlight={false}
              canCollapse={false}
              isOwnSender={isOwnMessageSender(activeSummary)}
              account={accountsById.get(activeSummary.accountId) ?? null}
              folderName={resolveFolderLabel(activeSummary)}
              tagsById={tagsById}
              showCardTags={false}
              onActivate={() => setActiveEmailId(activeSummary.id)}
              onSwitchToThread={
                isMultiMessage ? () => setViewModeOverride("thread") : undefined
              }
              onAutoMarkRead={handleAutoMarkRead}
              onRespond={handleRespond}
              onEmailTrashed={advanceOrBackAfterRemoval}
            />
          ) : (
            <FailureBoundary
              key={activeSummary.id}
              area="conversationStream"
              fallback={
                <ExpandedMessageCard
                  key={`fallback:${activeSummary.id}`}
                  summary={activeSummary}
                  initialDetail={activeDetail}
                  isThreadMode={false}
                  isActive
                  showActiveHighlight={false}
                  canCollapse={false}
                  isOwnSender={isOwnMessageSender(activeSummary)}
                  account={accountsById.get(activeSummary.accountId) ?? null}
                  folderName={resolveFolderLabel(activeSummary)}
                  tagsById={tagsById}
                  showCardTags={false}
                  onActivate={() => setActiveEmailId(activeSummary.id)}
                  onAutoMarkRead={handleAutoMarkRead}
                  onRespond={handleRespond}
                  onEmailTrashed={advanceOrBackAfterRemoval}
                />
              }
            >
              <View style={styles.cardStack}>
                {streamItems.map((item) => {
                  if (item.kind === "hidden") {
                    return (
                      <View
                        key={`hidden:${item.startIndex}`}
                        style={styles.hiddenMiddleWrap}
                      >
                        <GlassButton
                          compact
                          onPress={() => setShowAllMiddle(true)}
                          label={t("mail:reader.showHiddenMessages", {
                            count: item.messages.length,
                            defaultValue: `Show ${item.messages.length} middle messages`,
                          })}
                          accessibilityLabel={t(
                            "mail:reader.showHiddenMessages",
                            {
                              count: item.messages.length,
                              defaultValue: `Show ${item.messages.length} middle messages`,
                            },
                          )}
                        />
                      </View>
                    );
                  }

                  const msg = item.message;
                  const expanded = expandedSet.has(msg.id);
                  const distinctSubj = getDistinctCardSubject(
                    msg.subject,
                    headerSubject,
                  );

                  if (!expanded) {
                    return (
                      <CollapsedMessageCard
                        key={msg.id}
                        message={msg}
                        isOwnSender={isOwnMessageSender(msg)}
                        distinctSubject={distinctSubj}
                        onExpand={(target) => {
                          setActiveEmailId(target.id);
                          setExpandedOrder((prev) =>
                            ensureMobileCardExpanded(prev, target.id),
                          );
                        }}
                      />
                    );
                  }

                  return (
                    <ExpandedMessageCard
                      key={msg.id}
                      summary={msg}
                      initialDetail={
                        entryDetailQuery.data?.summary.id === msg.id
                          ? entryDetailQuery.data
                          : null
                      }
                      isThreadMode
                      isActive={msg.id === activeSummary.id}
                      showActiveHighlight={expandedOrder.length > 1}
                      canCollapse={threadMessages.length > 1}
                      isOwnSender={isOwnMessageSender(msg)}
                      distinctSubject={distinctSubj}
                      account={accountsById.get(msg.accountId) ?? null}
                      folderName={resolveFolderLabel(msg)}
                      tagsById={tagsById}
                      showCardTags
                      onActivate={() => setActiveEmailId(msg.id)}
                      onCollapse={() => {
                        setExpandedOrder((prev) =>
                          toggleMobileExpandedCard(prev, msg.id),
                        );
                      }}
                      onAutoMarkRead={handleAutoMarkRead}
                      onRespond={handleRespond}
                      onEmailTrashed={advanceOrBackAfterRemoval}
                    />
                  );
                })}
              </View>
            </FailureBoundary>
          )}
        </ScrollView>
      )}

      {/* Unified floating capsule bottom action dock targeting activeSummary */}
      {activeSummary ? (
        <View
          pointerEvents="box-none"
          style={[
            styles.floatingDock,
            { bottom: Math.max(insets.bottom, 12) + 8 },
          ]}
        >
          <GlassDockCapsule>
            <GlassDockAction
              onPress={() => handleRespond(activeSummary.id, "reply")}
              accessibilityLabel={t("mail:actions.reply", {
                defaultValue: "Reply",
              })}
              icon={
                <Ionicons
                  name="arrow-undo-outline"
                  size={20}
                  color={palette.primary}
                />
              }
            />
            <GlassDockAction
              onPress={() => handleRespond(activeSummary.id, "forward")}
              accessibilityLabel={t("mail:actions.forward", {
                defaultValue: "Forward",
              })}
              icon={
                <Ionicons
                  name="arrow-redo-outline"
                  size={20}
                  color={palette.text}
                />
              }
            />
            <GlassDockAction
              onPress={() => void handleArchive()}
              accessibilityLabel={
                activeIsArchived
                  ? t("mail:actions.unarchive", { defaultValue: "Unarchive" })
                  : t("mail:actions.archive", { defaultValue: "Archive" })
              }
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
              onPress={() => void handleDelete(false)}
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
              onPress={() => setMoreModalVisible(true)}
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

      <UndoToast bottomOffset={76} />

      {/* Secondary More Actions Sheet */}
      <BottomSheetModal
        visible={moreModalVisible}
        onClose={() => setMoreModalVisible(false)}
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
        cardStyle={styles.moreSheetCard}
      >
        {({ closeThen }) =>
          activeSummary ? (
            <View style={styles.moreSheetList}>
              <Pressable
                onPress={() =>
                  closeThen(() => handleRespond(activeSummary.id, "replyAll"))
                }
                style={({ pressed }) => [
                  styles.moreRow,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <Ionicons
                  name="people-outline"
                  size={20}
                  color={palette.primary}
                />
                <Text style={[styles.moreLabel, { color: palette.text }]}>
                  {t("mail:actions.replyAll", { defaultValue: "Reply All" })}
                </Text>
              </Pressable>

              <Pressable
                onPress={() => closeThen(() => setMoveModalVisible(true))}
                style={({ pressed }) => [
                  styles.moreRow,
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
                <Text style={[styles.moreLabel, { color: palette.text }]}>
                  {t("mail:actions.moveToFolder", {
                    defaultValue: "Move to folder",
                  })}
                </Text>
              </Pressable>

              {!activeSummary.localOnly ? (
                <Pressable
                  onPress={() => closeThen(() => setSnoozeSheetVisible(true))}
                  style={({ pressed }) => [
                    styles.moreRow,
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
                  <Text style={[styles.moreLabel, { color: palette.text }]}>
                    {t("mail:actions.snoozeOrSetAside", {
                      defaultValue: "Snooze / Set aside",
                    })}
                  </Text>
                </Pressable>
              ) : null}

              <Pressable
                onPress={() => closeThen(() => setTagSheetVisible(true))}
                style={({ pressed }) => [
                  styles.moreRow,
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
                <Text style={[styles.moreLabel, { color: palette.text }]}>
                  {t("mail:actions.tag", { defaultValue: "Tags" })}
                </Text>
              </Pressable>

              <Pressable
                onPress={() =>
                  closeThen(() => void handleToggleFlag("starred"))
                }
                style={({ pressed }) => [
                  styles.moreRow,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <Ionicons
                  name={activeSummary.isStarred ? "star" : "star-outline"}
                  size={20}
                  color={
                    activeSummary.isStarred
                      ? palette.starAmber
                      : palette.textMuted
                  }
                />
                <Text style={[styles.moreLabel, { color: palette.text }]}>
                  {activeSummary.isStarred
                    ? t("mail:actions.unstar", { defaultValue: "Unstar" })
                    : t("mail:actions.star", { defaultValue: "Star" })}
                </Text>
              </Pressable>

              <Pressable
                onPress={() => closeThen(() => void handleToggleFlag("read"))}
                style={({ pressed }) => [
                  styles.moreRow,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <Ionicons
                  name={
                    activeSummary.isRead
                      ? "mail-unread-outline"
                      : "mail-open-outline"
                  }
                  size={20}
                  color={palette.textMuted}
                />
                <Text style={[styles.moreLabel, { color: palette.text }]}>
                  {activeSummary.isRead
                    ? t("mail:actions.markUnread", {
                        defaultValue: "Mark unread",
                      })
                    : t("mail:actions.markRead", { defaultValue: "Mark read" })}
                </Text>
              </Pressable>

              {isMultiMessage && effectiveMode === "thread" ? (
                <Pressable
                  onPress={() => closeThen(toggleThreadOrder)}
                  style={({ pressed }) => [
                    styles.moreRow,
                    pressed
                      ? { backgroundColor: palette.surfaceMuted }
                      : undefined,
                  ]}
                >
                  <Ionicons
                    name="swap-vertical-outline"
                    size={20}
                    color={palette.textMuted}
                  />
                  <Text style={[styles.moreLabel, { color: palette.text }]}>
                    {threadOrder === "oldestFirst"
                      ? t("mail:reader.orderNewestFirst", {
                          defaultValue: "Newest first (newest at top)",
                        })
                      : t("mail:reader.orderOldestFirst", {
                          defaultValue: "Oldest first (newest at bottom)",
                        })}
                  </Text>
                </Pressable>
              ) : null}
            </View>
          ) : null
        }
      </BottomSheetModal>

      <MoveFolderModal
        visible={moveModalVisible}
        accountId={activeSummary?.accountId ?? null}
        excludeFolderId={activeSummary?.folderId ?? null}
        onSelectFolder={(folder) => void handleMove(folder)}
        onClose={() => setMoveModalVisible(false)}
      />

      <SnoozeSheet
        visible={snoozeSheetVisible}
        onClose={() => setSnoozeSheetVisible(false)}
        currentUntil={activeSummary?.snoozedUntil ?? null}
        isSetAside={scope.kind === "setAside"}
        weekStartsOn={settings?.settings.appearance.weekStartsOn ?? "monday"}
        onPickDate={(date) => {
          if (!activeSummary) return;
          const targetId = activeSummary.id;
          cancelAutoMarkTimer(targetId, true);
          rememberUserRemovedIds(ownRemovalsRef.current, [targetId]);
          void mobileClient
            .emailSnooze([targetId], date.toISOString(), false)
            .then((outcome) => {
              invalidateAll(targetId);
              if (outcome.changedCount > 0) {
                showToast(
                  t("mail:snooze.snoozedDone", { defaultValue: "Snoozed" }),
                  outcome.undoToken
                    ? {
                        onUndo: async () => {
                          await mobileClient.emailUndoSnooze(outcome.undoToken!);
                          invalidateAll(targetId);
                        },
                      }
                    : undefined,
                );
                advanceOrBackAfterRemoval(targetId);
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
          if (!activeSummary) return;
          const targetId = activeSummary.id;
          cancelAutoMarkTimer(targetId, true);
          rememberUserRemovedIds(ownRemovalsRef.current, [targetId]);
          void mobileClient
            .emailSetAside([targetId], false)
            .then((outcome) => {
              invalidateAll(targetId);
              if (outcome.changedCount > 0) {
                showToast(
                  t("mail:snooze.setAsideDone", { defaultValue: "Set aside" }),
                  outcome.undoToken
                    ? {
                        onUndo: async () => {
                          await mobileClient.emailUndoSetAside(
                            outcome.undoToken!,
                          );
                          invalidateAll(targetId);
                        },
                      }
                    : undefined,
                );
                advanceOrBackAfterRemoval(targetId);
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
          scope.kind === "setAside"
            ? () => {
                if (!activeSummary) return;
                const targetId = activeSummary.id;
                cancelAutoMarkTimer(targetId, true);
                rememberUserRemovedIds(ownRemovalsRef.current, [targetId]);
                void mobileClient
                  .emailUnsetAside([targetId], false)
                  .then((outcome) => {
                    invalidateAll(targetId);
                    showToast(
                      t("mail:snooze.unsetAsideDone", {
                        defaultValue: "Returned to Inbox",
                      }),
                      outcome.undoToken
                        ? {
                            onUndo: async () => {
                              await mobileClient.emailUndoSetAside(
                                outcome.undoToken!,
                              );
                              invalidateAll(targetId);
                            },
                          }
                        : undefined,
                    );
                    advanceOrBackAfterRemoval(targetId);
                  })
                  .catch((error: unknown) =>
                    showToast(formatMobileError(error, t)),
                  );
              }
            : undefined
        }
        onUnsnooze={
          activeSummary?.snoozedUntil
            ? () => {
                const targetId = activeSummary.id;
                cancelAutoMarkTimer(targetId, true);
                rememberUserRemovedIds(ownRemovalsRef.current, [targetId]);
                void mobileClient
                  .emailUnsnooze([targetId], false)
                  .then((outcome) => {
                    invalidateAll(targetId);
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
                              invalidateAll(targetId);
                            },
                          }
                        : undefined,
                    );
                    advanceOrBackAfterRemoval(targetId);
                  })
                  .catch((error: unknown) =>
                    showToast(formatMobileError(error, t)),
                  );
              }
            : undefined
        }
      />

      <TagPickerSheet
        visible={tagSheetVisible}
        onClose={() => setTagSheetVisible(false)}
        tags={tagsQuery.data ?? []}
        targets={
          activeSummary
            ? [{ id: activeSummary.id, tagIds: activeSummary.tagIds }]
            : []
        }
        onApplyDiff={async (addTagIds, removeTagIds) => {
          if (!activeSummary) return;
          await mobileClient.emailSetTags(
            {
              emailIds: [activeSummary.id],
              addTagIds,
              removeTagIds,
            },
            false,
          );
          invalidateAll(activeSummary.id);
        }}
        onCreateAndApply={async (name, color) => {
          if (!activeSummary) return;
          const created = await mobileClient.tagCreate({ name, color });
          await mobileClient.emailSetTags(
            {
              emailIds: [activeSummary.id],
              addTagIds: [created.id],
              removeTagIds: [],
            },
            false,
          );
          invalidateAll(activeSummary.id);
        }}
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
  centered: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    gap: 12,
  },
  errorText: {
    fontSize: 14,
    textAlign: "center",
  },
  headerRightActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 2,
  },
  scrollContent: {
    paddingHorizontal: 12,
    paddingTop: 4,
    gap: 10,
  },
  subjectBlock: {
    paddingHorizontal: 4,
    paddingBottom: 2,
    gap: 8,
  },
  subject: {
    fontSize: 20,
    fontWeight: "700",
    lineHeight: 27,
  },
  threadMetaRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    marginTop: -2,
  },
  threadMetaText: {
    fontSize: 12.5,
    fontWeight: "500",
  },
  cardStack: {
    gap: 10,
  },
  hiddenMiddleWrap: {
    alignItems: "center",
    paddingVertical: 2,
  },
  floatingDock: {
    position: "absolute",
    left: 0,
    right: 0,
    alignItems: "center",
    zIndex: 40,
  },
  moreSheetCard: {
    paddingHorizontal: 14,
  },
  moreSheetList: {
    gap: 2,
  },
  moreRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 14,
    paddingHorizontal: 10,
    paddingVertical: 14,
    borderRadius: 12,
  },
  moreLabel: {
    fontSize: 15,
    fontWeight: "600",
  },
});
