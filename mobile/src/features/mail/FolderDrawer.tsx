import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  ActivityIndicator,
  Dimensions,
  Image,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { useRouter } from "expo-router";
import {
  Gesture,
  GestureDetector,
  GestureHandlerRootView,
} from "react-native-gesture-handler";
import Animated, {
  Easing,
  interpolate,
  runOnJS,
  useAnimatedStyle,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type { Account, Folder, FolderRole, MailTag } from "@mailx/generated/accounts";

import {
  AnimatedChevron,
  AnimatedCollapsible,
} from "@/components/AnimatedCollapsible";
import {
  GlassButton,
  GlassPillGroup,
} from "@/components/glass/GlassPrimitives";
import { findMobileProvider } from "@/features/accounts/providers";
import { getAvatarInitial, getTintedAvatarColors } from "@/lib/avatar";
import { loadDrawerState, saveDrawerState } from "@/lib/drawer-storage";
import { classifyAccountAttention } from "@/lib/e2ee-sync-helpers";
import {
  accountFolderIcon,
  accountFolderLabel,
  countedUnread,
  countsUnread,
  findAncestorFolderIds,
  partitionFolderTree,
  pinnedFolderLabel,
  type FolderTreeNode,
} from "@/lib/folder-tree";
import {
  formatSidebarTagCounts,
  parseHexRgb,
  totalSetAsideCount,
  totalSetAsideUnreadCount,
} from "@/lib/mail-card-helpers";
import { mobileClient } from "@/lib/mobile-client";
import {
  filterVisibleOutboxItems,
  isAttentionOutboxItem,
} from "@/lib/outbox-helpers";
import { DEFAULT_TAG_COLOR_HEX } from "@/theme/tokens";
import {
  resolveMobileAccountSyncDisplay,
  visibleSyncFailure,
} from "@/lib/sync-status";
import {
  useMailxApp,
  type MailboxScope,
  type UnifiedMailboxRole,
} from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

const DRAWER_WIDTH = Math.min(
  Math.round(Dimensions.get("window").width * 0.84),
  336,
);
const OPEN_DURATION = 260;
const CLOSE_DURATION = 220;

interface AccountSubRow {
  account: Account;
  active: boolean;
  badgeText?: string;
  showJunkDot?: boolean;
  badgeTone?: "default" | "warning";
  onSelect: () => void;
}

function isUnifiedRole(scope: MailboxScope, role: UnifiedMailboxRole): boolean {
  if (role === "inbox" && scope.kind === "unifiedInbox") return true;
  return scope.kind === "unified" && scope.role === role;
}

export function FolderDrawer({
  visible,
  onClose,
  onOpenSettings,
  onOpenAccounts,
  onCreateTag,
  onManageTag,
}: {
  visible: boolean;
  onClose: () => void;
  onOpenAddAccount?: () => void;
  onOpenSettings: () => void;
  onOpenAccounts: () => void;
  onCreateTag?: () => void;
  onManageTag?: (tag: MailTag) => void;
}) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const insets = useSafeAreaInsets();
  const router = useRouter();
  const queryClient = useQueryClient();
  const { accounts, settings, syncStates, syncQuietNow, scope, setScope } =
    useMailxApp();

  const [mounted, setMounted] = useState(visible);
  const pendingAfterCloseRef = React.useRef<(() => void) | null>(null);
  const [refreshingAccountId, setRefreshingAccountId] = useState<string | null>(
    null,
  );

  // Persistent disclosure state (mirrors desktop mailx.sidebar.expanded / collapsed)
  const initialPersisted = useMemo(() => loadDrawerState(), []);
  const [expandedKeys, setExpandedKeys] = useState<Set<string>>(
    () => new Set(initialPersisted.expanded),
  );
  const [collapsedFolders, setCollapsedFolders] = useState<Set<string>>(
    () => new Set(initialPersisted.collapsedFolders),
  );
  const [singleAccountTouched, setSingleAccountTouched] = useState<boolean>(
    Boolean(initialPersisted.singleAccountTouched),
  );
  // Session-only ephemeral auto-reveal for active selection
  const [revealedKeys, setRevealedKeys] = useState<Set<string>>(
    () => new Set(),
  );

  const translateX = useSharedValue(-DRAWER_WIDTH);

  const finishDrawerClose = useCallback(() => {
    setMounted(false);
    const next = pendingAfterCloseRef.current;
    pendingAfterCloseRef.current = null;
    if (next) {
      setTimeout(() => next(), 30);
    }
  }, []);

  const closeDrawerThen = useCallback(
    (afterClose?: () => void) => {
      if (afterClose) {
        pendingAfterCloseRef.current = afterClose;
      }
      onClose();
    },
    [onClose],
  );

  useEffect(() => {
    if (visible) {
      setMounted(true);
      translateX.value = -DRAWER_WIDTH;
      translateX.value = withTiming(0, {
        duration: OPEN_DURATION,
        easing: Easing.out(Easing.cubic),
      });
    } else if (mounted) {
      translateX.value = withTiming(
        -DRAWER_WIDTH,
        {
          duration: CLOSE_DURATION,
          easing: Easing.in(Easing.cubic),
        },
        (finished) => {
          if (finished) {
            runOnJS(finishDrawerClose)();
          }
        },
      );
    }
  }, [visible, mounted, translateX, finishDrawerClose]);

  const panGesture = useMemo(
    () =>
      Gesture.Pan()
        .activeOffsetX([-10, 10])
        .failOffsetY([-24, 24])
        .onUpdate((event) => {
          const clamped = Math.min(0, Math.max(-DRAWER_WIDTH, event.translationX));
          translateX.value = clamped;
        })
        .onEnd((event) => {
          const shouldClose =
            translateX.value < -DRAWER_WIDTH * 0.32 || event.velocityX < -450;
          if (shouldClose) {
            runOnJS(onClose)();
          } else {
            translateX.value = withTiming(0, {
              duration: 180,
              easing: Easing.out(Easing.cubic),
            });
          }
        }),
    [onClose, translateX],
  );

  const drawerAnimatedStyle = useAnimatedStyle(() => ({
    transform: [{ translateX: translateX.value }],
  }));

  const scrimAnimatedStyle = useAnimatedStyle(() => ({
    opacity: interpolate(translateX.value, [-DRAWER_WIDTH, 0], [0, 1]),
  }));

  const folderQueries = useQueries({
    queries: accounts.map((account) => ({
      queryKey: ["folders", account.id],
      queryFn: () => mobileClient.foldersList(account.id),
      enabled: mounted,
    })),
  });

  const outboxQuery = useQuery({
    queryKey: ["outbox", "active"],
    queryFn: () =>
      mobileClient.outboxList({ accountId: null, includeAll: false }),
    enabled: mounted && accounts.length > 0,
  });

  const tagsQuery = useQuery({
    queryKey: ["tags"],
    queryFn: () => mobileClient.tagsList(),
    enabled: mounted && accounts.length > 0,
  });

  const remoteAccounts = useMemo(
    () => accounts.filter((acc) => acc.authentication.kind !== "local"),
    [accounts],
  );
  const localAccounts = useMemo(
    () => accounts.filter((acc) => acc.authentication.kind === "local"),
    [accounts],
  );
  const accountsById = useMemo(
    () => new Map(accounts.map((acc) => [acc.id, acc])),
    [accounts],
  );

  const allFoldersByAccount = useMemo(() => {
    const map = new Map<string, Folder[]>();
    accounts.forEach((account, index) => {
      map.set(account.id, folderQueries[index]?.data ?? []);
    });
    return map;
  }, [accounts, folderQueries]);

  const allFolders = useMemo(
    () => Array.from(allFoldersByAccount.values()).flat(),
    [allFoldersByAccount],
  );

  const partitionedByAccount = useMemo(() => {
    const map = new Map<string, ReturnType<typeof partitionFolderTree>>();
    for (const account of accounts) {
      map.set(
        account.id,
        partitionFolderTree(allFoldersByAccount.get(account.id) ?? []),
      );
    }
    return map;
  }, [accounts, allFoldersByAccount]);

  const activeOutbox = useMemo(
    () => filterVisibleOutboxItems(outboxQuery.data ?? []),
    [outboxQuery.data],
  );
  const hasOutboxAttention = useMemo(
    () => activeOutbox.some(isAttentionOutboxItem),
    [activeOutbox],
  );
  const hasSyncFailure = useMemo(
    () =>
      remoteAccounts.some((acc) => {
        const attention = classifyAccountAttention(acc);
        if (
          attention.kind === "unsupportedMobileOauth" ||
          attention.kind === "desktopProtocol"
        ) {
          return false;
        }
        return Boolean(visibleSyncFailure(syncStates[acc.id], syncQuietNow));
      }),
    [remoteAccounts, syncStates, syncQuietNow],
  );
  const tags: MailTag[] = tagsQuery.data ?? [];

  // Cross-account aggregate metrics (matching desktop MailSidebar)
  const inboxes = useMemo(
    () =>
      allFolders.filter(
        (f) => f.selectable && !f.hidden && !f.virtualSummary && f.role === "inbox",
      ),
    [allFolders],
  );
  const unifiedUnread = useMemo(
    () => inboxes.reduce((sum, f) => sum + f.unreadCount, 0),
    [inboxes],
  );
  const unifiedCountsKnown = useMemo(
    () => inboxes.every((f) => f.countsKnown),
    [inboxes],
  );
  const archivedUnread = useMemo(
    () => inboxes.reduce((sum, f) => sum + f.archivedUnreadCount, 0),
    [inboxes],
  );
  const snoozedTotal = useMemo(
    () => inboxes.reduce((sum, f) => sum + (f.snoozedCount ?? 0), 0),
    [inboxes],
  );
  const showSnoozed = snoozedTotal > 0 || scope.kind === "snoozed";
  const setAsideTotal = useMemo(
    () => totalSetAsideCount(allFolders),
    [allFolders],
  );
  const setAsideUnread = useMemo(
    () => totalSetAsideUnreadCount(allFolders),
    [allFolders],
  );
  const showSetAside = setAsideTotal > 0 || scope.kind === "setAside";
  const sidebarSettings = settings?.settings.layout.sidebar;
  const hideTagsSection = Boolean(sidebarSettings?.hideTagsSection);
  const pinnedTagIdSet = useMemo(
    () => new Set(sidebarSettings?.pinnedTagIds ?? []),
    [sidebarSettings?.pinnedTagIds],
  );
  const tagsById = useMemo(
    () => new Map(tags.map((tag) => [tag.id, tag])),
    [tags],
  );
  const pinnedTags = useMemo(
    () =>
      (sidebarSettings?.pinnedTagIds ?? [])
        .map((id) => tagsById.get(id))
        .filter((tag): tag is MailTag => Boolean(tag)),
    [sidebarSettings?.pinnedTagIds, tagsById],
  );
  const junkUnread = useMemo(
    () =>
      allFolders.some(
        (f) => f.selectable && f.role === "junk" && f.countsKnown && f.unreadCount > 0,
      ),
    [allFolders],
  );

  const pinnedFolders = useMemo(
    () =>
      allFolders
        .filter(
          (f) =>
            f.selectable &&
            f.pinnedPosition != null &&
            accountsById.has(f.accountId),
        )
        .sort(
          (a, b) =>
            (a.pinnedPosition ?? 0) - (b.pinnedPosition ?? 0) ||
            a.id.localeCompare(b.id),
        ),
    [accountsById, allFolders],
  );

  // Disclosure helpers with persistence
  const persistState = useCallback(
    (
      nextExpanded: Set<string>,
      nextCollapsedFolders: Set<string>,
      nextTouched: boolean,
    ) => {
      saveDrawerState({
        expanded: Array.from(nextExpanded),
        collapsedFolders: Array.from(nextCollapsedFolders),
        singleAccountTouched: nextTouched,
      });
    },
    [],
  );

  const isExpanded = useCallback(
    (key: string) => expandedKeys.has(key) || revealedKeys.has(key),
    [expandedKeys, revealedKeys],
  );

  const isAccountExpanded = useCallback(
    (accountId: string) => {
      const key = `account:${accountId}`;
      if (expandedKeys.has(key) || revealedKeys.has(key)) return true;
      // Single remote account defaults open on mobile until user explicitly folds it
      if (
        remoteAccounts.length === 1 &&
        remoteAccounts[0]?.id === accountId &&
        !singleAccountTouched
      ) {
        return true;
      }
      return false;
    },
    [expandedKeys, revealedKeys, remoteAccounts, singleAccountTouched],
  );

  const toggleExpandKey = useCallback(
    (key: string, currentOpen: boolean) => {
      if (Platform.OS === "ios") {
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      }
      const nextOpen = !currentOpen;
      const nextExpanded = new Set(expandedKeys);
      if (nextOpen) nextExpanded.add(key);
      else nextExpanded.delete(key);

      let nextTouched = singleAccountTouched;
      if (
        key.startsWith("account:") &&
        remoteAccounts.length === 1 &&
        key === `account:${remoteAccounts[0]?.id}`
      ) {
        nextTouched = true;
        setSingleAccountTouched(true);
      }

      setExpandedKeys(nextExpanded);
      if (!nextOpen && revealedKeys.has(key)) {
        setRevealedKeys((prev) => {
          const copy = new Set(prev);
          copy.delete(key);
          return copy;
        });
      }
      persistState(nextExpanded, collapsedFolders, nextTouched);
    },
    [
      collapsedFolders,
      expandedKeys,
      persistState,
      remoteAccounts,
      revealedKeys,
      singleAccountTouched,
    ],
  );

  const toggleFolderNode = useCallback(
    (folderId: string) => {
      if (Platform.OS === "ios") {
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      }
      const nextCollapsed = new Set(collapsedFolders);
      if (nextCollapsed.has(folderId)) nextCollapsed.delete(folderId);
      else nextCollapsed.add(folderId);
      setCollapsedFolders(nextCollapsed);
      persistState(expandedKeys, nextCollapsed, singleAccountTouched);
    },
    [collapsedFolders, expandedKeys, persistState, singleAccountTouched],
  );

  // Auto-reveal active selection (matching desktop `revealed` behavior)
  useEffect(() => {
    const keysToReveal: string[] = [];
    if (
      isUnifiedRole(scope, "junk") ||
      isUnifiedRole(scope, "trash") ||
      (scope.kind === "archived" && !scope.accountId)
    ) {
      keysToReveal.push("more");
    } else if (scope.kind === "folder") {
      const inPinned = pinnedFolders.some((f) => f.id === scope.folderId);
      if (!inPinned) {
        keysToReveal.push(`account:${scope.accountId}`);
      }
      const ancestors = findAncestorFolderIds(
        allFoldersByAccount.get(scope.accountId) ?? [],
        scope.folderId,
      );
      if (ancestors.length > 0) {
        setCollapsedFolders((prev) => {
          let changed = false;
          const next = new Set(prev);
          for (const ancId of ancestors) {
            if (next.has(ancId)) {
              next.delete(ancId);
              changed = true;
            }
          }
          return changed ? next : prev;
        });
      }
    } else if (scope.kind === "archived" && scope.accountId) {
      if (!(remoteAccounts.length > 1 && isExpanded("role:archived") && isExpanded("more"))) {
        keysToReveal.push(`account:${scope.accountId}`);
      }
    } else if (scope.kind === "snoozed" && scope.accountId) {
      if (!(remoteAccounts.length > 1 && isExpanded("role:snoozed"))) {
        keysToReveal.push(`account:${scope.accountId}`);
      }
    } else if (scope.kind === "unread" && scope.accountId && remoteAccounts.length > 1) {
      keysToReveal.push("role:unread");
    } else if (scope.kind === "starred" && scope.accountId && remoteAccounts.length > 1) {
      keysToReveal.push("role:starred");
    } else if (scope.kind === "drafts" && scope.accountId && remoteAccounts.length > 1) {
      keysToReveal.push("role:drafts");
    } else if (scope.kind === "outbox" && scope.accountId && remoteAccounts.length > 1) {
      keysToReveal.push("role:outbox");
    }

    if (keysToReveal.length > 0) {
      setRevealedKeys((prev) => {
        const missing = keysToReveal.filter((k) => !prev.has(k));
        if (missing.length === 0) return prev;
        return new Set([...prev, ...missing]);
      });
    }
  }, [allFoldersByAccount, isExpanded, pinnedFolders, remoteAccounts.length, scope]);

  const selectScope = useCallback(
    (next: MailboxScope) => {
      setScope(next);
      onClose();
    },
    [onClose, setScope],
  );

  const handleRefreshAccount = useCallback(
    async (accountId: string) => {
      if (refreshingAccountId === accountId) return;
      setRefreshingAccountId(accountId);
      try {
        await mobileClient.accountsRefreshSync(accountId);
        void queryClient.invalidateQueries({ queryKey: ["folders", accountId] });
        void queryClient.invalidateQueries({ queryKey: ["emails"] });
        void queryClient.invalidateQueries({ queryKey: ["tags"] });
      } catch {
        // Sync state indicator reflects errors automatically.
      } finally {
        setRefreshingAccountId((curr) => (curr === accountId ? null : curr));
      }
    },
    [queryClient, refreshingAccountId],
  );

  // Per-account sub-rows for top cross-account entries (when >= 2 remote accounts)
  const buildRoleAccountChildren = useCallback(
    (role: FolderRole): AccountSubRow[] =>
      remoteAccounts.flatMap((account) => {
        const folder = (allFoldersByAccount.get(account.id) ?? []).find(
          (f) => f.selectable && !f.hidden && f.role === role,
        );
        if (!folder) return [];
        const badgeText =
          role === "inbox"
            ? !folder.countsKnown
              ? "—"
              : folder.unreadCount > 0
                ? String(folder.unreadCount)
                : undefined
            : undefined;
        const showJunkDot =
          role === "junk" && folder.countsKnown && folder.unreadCount > 0;
        return [
          {
            account,
            active: scope.kind === "folder" && scope.folderId === folder.id,
            badgeText,
            showJunkDot,
            onSelect: () =>
              selectScope({
                kind: "folder",
                accountId: account.id,
                folderId: folder.id,
                folderName: accountFolderLabel(folder, t),
                folderRole: folder.role,
              }),
          },
        ];
      }),
    [allFoldersByAccount, remoteAccounts, scope, selectScope, t],
  );

  const unreadByAccount = useMemo<AccountSubRow[]>(
    () =>
      remoteAccounts.map((account) => {
        const tree = partitionedByAccount.get(account.id)?.visible ?? [];
        const unread = tree.reduce((sum, n) => sum + n.unreadWithChildren, 0);
        const known = tree.every((n) => n.countsKnown);
        return {
          account,
          active: scope.kind === "unread" && scope.accountId === account.id,
          badgeText: !known ? "—" : unread > 0 ? String(unread) : undefined,
          onSelect: () =>
            selectScope({ kind: "unread", accountId: account.id }),
        };
      }),
    [partitionedByAccount, remoteAccounts, scope, selectScope],
  );

  const starredByAccount = useMemo<AccountSubRow[]>(
    () =>
      remoteAccounts.map((account) => ({
        account,
        active: scope.kind === "starred" && scope.accountId === account.id,
        onSelect: () => selectScope({ kind: "starred", accountId: account.id }),
      })),
    [remoteAccounts, scope, selectScope],
  );

  const draftsByAccount = useMemo<AccountSubRow[]>(
    () =>
      remoteAccounts.map((account) => ({
        account,
        active: scope.kind === "drafts" && scope.accountId === account.id,
        onSelect: () => selectScope({ kind: "drafts", accountId: account.id }),
      })),
    [remoteAccounts, scope, selectScope],
  );

  const archivedByAccount = useMemo<AccountSubRow[]>(
    () =>
      remoteAccounts.flatMap((account) => {
        const inbox = inboxes.find((f) => f.accountId === account.id);
        if (!inbox) return [];
        return [
          {
            account,
            active: scope.kind === "archived" && scope.accountId === account.id,
            badgeText:
              inbox.archivedUnreadCount > 0
                ? String(inbox.archivedUnreadCount)
                : undefined,
            onSelect: () =>
              selectScope({ kind: "archived", accountId: account.id }),
          },
        ];
      }),
    [inboxes, remoteAccounts, scope, selectScope],
  );

  const snoozedByAccount = useMemo<AccountSubRow[]>(
    () =>
      remoteAccounts.flatMap((account) => {
        const inbox = inboxes.find((f) => f.accountId === account.id);
        const count = inbox?.snoozedCount ?? 0;
        if (
          !inbox ||
          (count === 0 && !(scope.kind === "snoozed" && scope.accountId === account.id))
        ) {
          return [];
        }
        return [
          {
            account,
            active: scope.kind === "snoozed" && scope.accountId === account.id,
            badgeText: count > 0 ? String(count) : undefined,
            onSelect: () =>
              selectScope({ kind: "snoozed", accountId: account.id }),
          },
        ];
      }),
    [inboxes, remoteAccounts, scope, selectScope],
  );

  const setAsideByAccount = useMemo<AccountSubRow[]>(
    () =>
      remoteAccounts.flatMap((account) => {
        const inbox = inboxes.find((f) => f.accountId === account.id);
        const total = inbox?.setAsideCount ?? 0;
        const unread = inbox?.setAsideUnreadCount ?? 0;
        if (
          !inbox ||
          (total === 0 &&
            !(scope.kind === "setAside" && scope.accountId === account.id))
        ) {
          return [];
        }
        return [
          {
            account,
            active: scope.kind === "setAside" && scope.accountId === account.id,
            badgeText:
              unread > 0
                ? String(unread)
                : total > 0
                  ? String(total)
                  : undefined,
            onSelect: () =>
              selectScope({ kind: "setAside", accountId: account.id }),
          },
        ];
      }),
    [inboxes, remoteAccounts, scope, selectScope],
  );

  const outboxByAccount = useMemo<AccountSubRow[]>(
    () =>
      remoteAccounts.flatMap((account) => {
        const items = activeOutbox.filter((item) => item.accountId === account.id);
        if (
          items.length === 0 &&
          !(scope.kind === "outbox" && scope.accountId === account.id)
        ) {
          return [];
        }
        const attention = items.some(
          (item) =>
            item.state === "failed" ||
            item.state === "unknown" ||
            (item.state === "accepted" && item.copyStatus === "failed"),
        );
        return [
          {
            account,
            active: scope.kind === "outbox" && scope.accountId === account.id,
            badgeText: items.length > 0 ? String(items.length) : undefined,
            badgeTone: attention ? "warning" : "default",
            onSelect: () =>
              selectScope({ kind: "outbox", accountId: account.id }),
          },
        ];
      }),
    [activeOutbox, remoteAccounts, scope, selectScope],
  );

  if (!mounted) return null;

  const renderAccountIcon = (account: Account, size = 18) => {
    const provider = findMobileProvider(account.providerId);
    if (account.useProviderIcon !== false && provider.logo) {
      return (
        <Image
          source={provider.logo}
          style={[
            { width: size, height: size },
            provider.logoShape === "launcher"
              ? { borderRadius: Math.round(size * 0.24) }
              : undefined,
          ]}
          resizeMode="contain"
        />
      );
    }
    const colors = getTintedAvatarColors(
      account.emailAddress || account.displayName,
      palette.isDark,
    );
    return (
      <View
        style={[
          styles.accountInitialIcon,
          {
            width: size,
            height: size,
            borderRadius: size / 2,
            backgroundColor: colors.bg,
          },
        ]}
      >
        <Text
          style={[
            styles.accountInitialText,
            { color: colors.fg, fontSize: Math.max(9, Math.round(size * 0.56)) },
          ]}
        >
          {getAvatarInitial(account.displayName || account.emailAddress)}
        </Text>
      </View>
    );
  };

  const renderBadgeOrDot = ({
    badgeText,
    showJunkDot,
    active,
    badgeTone = "default",
  }: {
    badgeText?: string;
    showJunkDot?: boolean;
    active: boolean;
    badgeTone?: "default" | "warning";
  }) => {
    if (showJunkDot) {
      return (
        <View
          style={[styles.junkDot, { backgroundColor: palette.unreadDot }]}
        />
      );
    }
    if (!badgeText) return null;
    return (
      <View
        style={[
          styles.badgePill,
          {
            backgroundColor:
              badgeTone === "warning"
                ? palette.controlDestructiveBg
                : active
                  ? palette.surface
                  : palette.controlBg,
          },
        ]}
      >
        <Text
          style={[
            styles.badgeText,
            {
              color:
                badgeTone === "warning"
                  ? palette.destructive
                  : active
                    ? palette.controlActiveText
                    : palette.textMuted,
            },
          ]}
        >
          {badgeText}
        </Text>
      </View>
    );
  };

  const renderNavRow = ({
    label,
    labelSuffix,
    icon,
    leadingNode,
    active,
    onPress,
    onLongPress,
    badgeText,
    trailingNode,
    showJunkDot,
    badgeTone = "default",
    indent = 0,
    expandKey,
    accountChildren,
  }: {
    label: string;
    labelSuffix?: string;
    icon?: keyof typeof Ionicons.glyphMap;
    leadingNode?: React.ReactNode;
    active: boolean;
    onPress: () => void;
    onLongPress?: () => void;
    badgeText?: string;
    trailingNode?: React.ReactNode;
    showJunkDot?: boolean;
    badgeTone?: "default" | "warning";
    indent?: number;
    expandKey?: string;
    accountChildren?: AccountSubRow[];
  }) => {
    const canExpand =
      Boolean(expandKey) &&
      Boolean(accountChildren) &&
      accountChildren!.length >= 2;
    const expanded = canExpand && expandKey ? isExpanded(expandKey) : false;

    return (
      <View>
        <View style={[styles.navRowWrap, indent > 0 ? { paddingLeft: indent } : undefined]}>
          <Pressable
            onPress={onPress}
            onLongPress={onLongPress}
            style={({ pressed }) => [
              styles.navItem,
              active
                ? { backgroundColor: palette.controlActiveBg }
                : pressed
                  ? { backgroundColor: palette.controlBg }
                  : undefined,
            ]}
          >
            {leadingNode ??
              (icon ? (
                <Ionicons
                  name={icon}
                  size={18}
                  color={
                    active
                      ? palette.controlActiveText
                      : badgeTone === "warning"
                        ? palette.destructive
                        : palette.textMuted
                  }
                />
              ) : null)}
            <View style={styles.navLabelWrap}>
              <Text
                style={[
                  styles.navItemLabel,
                  {
                    color: active ? palette.controlActiveText : palette.text,
                    fontWeight: active ? "600" : "500",
                  },
                ]}
                numberOfLines={1}
              >
                {label}
              </Text>
              {labelSuffix ? (
                <Text
                  style={[
                    styles.navItemSuffix,
                    { color: palette.textSubtle },
                  ]}
                  numberOfLines={1}
                >
                  {labelSuffix}
                </Text>
              ) : null}
            </View>
            {trailingNode ??
              renderBadgeOrDot({ badgeText, showJunkDot, active, badgeTone })}
          </Pressable>

          {canExpand && expandKey ? (
            <Pressable
              onPress={() => toggleExpandKey(expandKey, expanded)}
              hitSlop={6}
              accessibilityRole="button"
              accessibilityState={{ expanded }}
              accessibilityLabel={
                expanded
                  ? t("mail:nav.collapseByAccount", {
                      defaultValue: "Collapse accounts",
                    })
                  : t("mail:nav.expandByAccount", {
                      defaultValue: "Expand by account",
                    })
              }
              style={({ pressed }) => [
                styles.rowChevronBtn,
                pressed ? { backgroundColor: palette.controlBg } : undefined,
              ]}
            >
              <AnimatedChevron
                open={expanded}
                size={14}
                color={palette.textSubtle}
              />
            </Pressable>
          ) : null}
        </View>

        {canExpand && accountChildren ? (
          <AnimatedCollapsible open={expanded} style={styles.subList}>
            {accountChildren.map((child) => (
              <Pressable
                key={child.account.id}
                onPress={child.onSelect}
                style={({ pressed }) => [
                  styles.subNavItem,
                  { paddingLeft: indent + 24 },
                  child.active
                    ? { backgroundColor: palette.controlActiveBg }
                    : pressed
                      ? { backgroundColor: palette.controlBg }
                      : undefined,
                ]}
              >
                {child.account.color ? (
                  <View
                    style={[
                      styles.miniAccountBar,
                      { backgroundColor: child.account.color },
                    ]}
                  />
                ) : null}
                {renderAccountIcon(child.account, 17)}
                <Text
                  style={[
                    styles.subNavLabel,
                    {
                      color: child.active
                        ? palette.controlActiveText
                        : palette.text,
                      fontWeight: child.active ? "600" : "400",
                    },
                  ]}
                  numberOfLines={1}
                >
                  {child.account.displayName}
                </Text>
                {renderBadgeOrDot({
                  badgeText: child.badgeText,
                  showJunkDot: child.showJunkDot,
                  active: child.active,
                  badgeTone: child.badgeTone,
                })}
              </Pressable>
            ))}
          </AnimatedCollapsible>
        ) : null}
      </View>
    );
  };

  const renderFolderTreeNodes = (
    account: Account,
    nodes: FolderTreeNode[],
    depth: number,
  ): React.ReactNode =>
    nodes.map((node) => {
      const { folder, children } = node;
      const hasChildren = children.length > 0;
      const isNodeCollapsed = hasChildren && collapsedFolders.has(folder.id);
      const isActive =
        scope.kind === "folder" && scope.folderId === folder.id;
      const label = accountFolderLabel(folder, t);

      let badgeText: string | undefined;
      let showJunkDot = false;
      if (folder.role === "junk") {
        showJunkDot = isNodeCollapsed
          ? node.junkUnread
          : folder.selectable && folder.countsKnown && folder.unreadCount > 0;
      } else {
        const unread = isNodeCollapsed
          ? node.unreadWithChildren
          : countedUnread(folder);
        const known = isNodeCollapsed
          ? node.countsKnown
          : !countsUnread(folder) || folder.countsKnown;
        if (!known) {
          badgeText = "—";
        } else if (unread > 0) {
          badgeText = String(unread);
        }
      }

      const indentPx = 12 + depth * 14;
      const showPerAccountArchived =
        account.authentication.kind !== "local" &&
        folder.role === "inbox" &&
        folder.selectable;
      const showPerAccountSnoozed =
        showPerAccountArchived &&
        ((folder.snoozedCount ?? 0) > 0 ||
          (scope.kind === "snoozed" && scope.accountId === account.id));
      const showPerAccountSetAside =
        showPerAccountArchived &&
        ((folder.setAsideCount ?? 0) > 0 ||
          (scope.kind === "setAside" && scope.accountId === account.id));

      return (
        <View key={folder.id}>
          <View style={[styles.navRowWrap, { paddingLeft: indentPx }]}>
            {hasChildren ? (
              <Pressable
                onPress={() => toggleFolderNode(folder.id)}
                hitSlop={6}
                accessibilityRole="button"
                accessibilityState={{ expanded: !isNodeCollapsed }}
                style={({ pressed }) => [
                  styles.treeChevronBtn,
                  pressed ? { backgroundColor: palette.controlBg } : undefined,
                ]}
              >
                <AnimatedChevron
                  open={!isNodeCollapsed}
                  size={13}
                  color={palette.textSubtle}
                />
              </Pressable>
            ) : (
              <View style={styles.treeChevronSpacer} />
            )}

            <Pressable
              onPress={() => {
                if (folder.selectable) {
                  selectScope({
                    kind: "folder",
                    accountId: account.id,
                    folderId: folder.id,
                    folderName: label,
                    folderRole: folder.role,
                  });
                } else if (hasChildren) {
                  toggleFolderNode(folder.id);
                }
              }}
              style={({ pressed }) => [
                styles.folderItem,
                isActive
                  ? { backgroundColor: palette.controlActiveBg }
                  : pressed
                    ? { backgroundColor: palette.controlBg }
                    : undefined,
              ]}
            >
              <Ionicons
                name={accountFolderIcon(folder.role)}
                size={17}
                color={
                  isActive ? palette.controlActiveText : palette.textMuted
                }
              />
              <Text
                style={[
                  styles.folderLabel,
                  {
                    color: isActive ? palette.controlActiveText : palette.text,
                    fontWeight: isActive ? "600" : "400",
                    opacity: folder.selectable ? 1 : 0.72,
                  },
                ]}
                numberOfLines={1}
              >
                {label}
              </Text>
              {renderBadgeOrDot({
                badgeText,
                showJunkDot,
                active: isActive,
              })}
            </Pressable>
          </View>

          {showPerAccountArchived ? (
            <View style={[styles.navRowWrap, { paddingLeft: indentPx }]}>
              <View style={styles.treeChevronSpacer} />
              <Pressable
                onPress={() =>
                  selectScope({ kind: "archived", accountId: account.id })
                }
                style={({ pressed }) => [
                  styles.folderItem,
                  scope.kind === "archived" && scope.accountId === account.id
                    ? { backgroundColor: palette.controlActiveBg }
                    : pressed
                      ? { backgroundColor: palette.controlBg }
                      : undefined,
                ]}
              >
                <Ionicons
                  name="archive-outline"
                  size={17}
                  color={
                    scope.kind === "archived" && scope.accountId === account.id
                      ? palette.controlActiveText
                      : palette.textMuted
                  }
                />
                <Text
                  style={[
                    styles.folderLabel,
                    {
                      color:
                        scope.kind === "archived" &&
                        scope.accountId === account.id
                          ? palette.controlActiveText
                          : palette.text,
                      fontWeight:
                        scope.kind === "archived" &&
                        scope.accountId === account.id
                          ? "600"
                          : "400",
                    },
                  ]}
                  numberOfLines={1}
                >
                  {t("mail:nav.archived", { defaultValue: "Archive" })}
                </Text>
                {renderBadgeOrDot({
                  badgeText:
                    folder.archivedUnreadCount > 0
                      ? String(folder.archivedUnreadCount)
                      : undefined,
                  active:
                    scope.kind === "archived" && scope.accountId === account.id,
                })}
              </Pressable>
            </View>
          ) : null}

          {showPerAccountSnoozed ? (
            <View style={[styles.navRowWrap, { paddingLeft: indentPx }]}>
              <View style={styles.treeChevronSpacer} />
              <Pressable
                onPress={() =>
                  selectScope({ kind: "snoozed", accountId: account.id })
                }
                style={({ pressed }) => [
                  styles.folderItem,
                  scope.kind === "snoozed" && scope.accountId === account.id
                    ? { backgroundColor: palette.controlActiveBg }
                    : pressed
                      ? { backgroundColor: palette.controlBg }
                      : undefined,
                ]}
              >
                <Ionicons
                  name="time-outline"
                  size={17}
                  color={
                    scope.kind === "snoozed" && scope.accountId === account.id
                      ? palette.controlActiveText
                      : palette.textMuted
                  }
                />
                <Text
                  style={[
                    styles.folderLabel,
                    {
                      color:
                        scope.kind === "snoozed" &&
                        scope.accountId === account.id
                          ? palette.controlActiveText
                          : palette.text,
                      fontWeight:
                        scope.kind === "snoozed" &&
                        scope.accountId === account.id
                          ? "600"
                          : "400",
                    },
                  ]}
                  numberOfLines={1}
                >
                  {t("mail:nav.snoozed", { defaultValue: "Snoozed" })}
                </Text>
                {renderBadgeOrDot({
                  badgeText:
                    (folder.snoozedCount ?? 0) > 0
                      ? String(folder.snoozedCount)
                      : undefined,
                  active:
                    scope.kind === "snoozed" && scope.accountId === account.id,
                })}
              </Pressable>
            </View>
          ) : null}

          {showPerAccountSetAside ? (
            <View style={[styles.navRowWrap, { paddingLeft: indentPx }]}>
              <View style={styles.treeChevronSpacer} />
              <Pressable
                onPress={() =>
                  selectScope({ kind: "setAside", accountId: account.id })
                }
                style={({ pressed }) => [
                  styles.folderItem,
                  scope.kind === "setAside" && scope.accountId === account.id
                    ? { backgroundColor: palette.controlActiveBg }
                    : pressed
                      ? { backgroundColor: palette.controlBg }
                      : undefined,
                ]}
              >
                <Ionicons
                  name="bookmark-outline"
                  size={17}
                  color={
                    scope.kind === "setAside" && scope.accountId === account.id
                      ? palette.controlActiveText
                      : palette.textMuted
                  }
                />
                <Text
                  style={[
                    styles.folderLabel,
                    {
                      color:
                        scope.kind === "setAside" &&
                        scope.accountId === account.id
                          ? palette.controlActiveText
                          : palette.text,
                      fontWeight:
                        scope.kind === "setAside" &&
                        scope.accountId === account.id
                          ? "600"
                          : "400",
                    },
                  ]}
                  numberOfLines={1}
                >
                  {t("mail:nav.setAside", { defaultValue: "Set aside" })}
                </Text>
                {renderBadgeOrDot({
                  badgeText:
                    (folder.setAsideUnreadCount ?? 0) > 0
                      ? String(folder.setAsideUnreadCount)
                      : (folder.setAsideCount ?? 0) > 0
                        ? String(folder.setAsideCount)
                        : undefined,
                  active:
                    scope.kind === "setAside" && scope.accountId === account.id,
                })}
              </Pressable>
            </View>
          ) : null}

          {hasChildren ? (
            <AnimatedCollapsible open={!isNodeCollapsed}>
              {renderFolderTreeNodes(account, children, depth + 1)}
            </AnimatedCollapsible>
          ) : null}
        </View>
      );
    });

  const renderRemoteAccountSection = (account: Account) => {
    const sync = syncStates[account.id];
    const syncDisplay = resolveMobileAccountSyncDisplay(sync, syncQuietNow);
    const attention = classifyAccountAttention(account);
    const isUnsupportedOnMobile =
      attention.kind === "unsupportedMobileOauth" ||
      attention.kind === "desktopProtocol";
    const needsAccountSetup =
      attention.kind === "oauthReauth" ||
      attention.kind === "missingPassword" ||
      attention.kind === "needsSecurityConfirm";
    const openAccountEdit = () =>
      closeDrawerThen(() =>
        router.push(`/accounts/add?editId=${encodeURIComponent(account.id)}`),
      );
    const ownFolders = allFoldersByAccount.get(account.id) ?? [];
    const tree = partitionedByAccount.get(account.id)?.visible ?? [];
    const isSyncing =
      !isUnsupportedOnMobile &&
      !needsAccountSetup &&
      (syncDisplay.kind === "syncing" || refreshingAccountId === account.id);
    const accountUnread = tree.reduce(
      (sum, node) => sum + node.unreadWithChildren,
      0,
    );
    const accountCountsKnown =
      ownFolders.length === 0 || tree.every((node) => node.countsKnown);
    const open = isAccountExpanded(account.id);
    const badgeText =
      ownFolders.length > 0
        ? !accountCountsKnown
          ? "—"
          : accountUnread > 0
            ? String(accountUnread)
            : undefined
        : undefined;

    return (
      <View key={account.id} style={styles.accountBlock}>
        <View style={styles.accountHeaderRow}>
          {account.color ? (
            <View
              style={[
                styles.accountLeadBar,
                { backgroundColor: account.color },
              ]}
            />
          ) : (
            <View style={styles.accountLeadBarSpacer} />
          )}

          <Pressable
            onPress={() => {
              if (ownFolders.length === 0) return;
              toggleExpandKey(`account:${account.id}`, open);
            }}
            accessibilityRole="button"
            accessibilityState={
              ownFolders.length > 0 ? { expanded: open } : undefined
            }
            accessibilityLabel={
              open
                ? t("mail:drawer.collapseAccount", {
                    defaultValue: "Collapse folders",
                  })
                : t("mail:drawer.expandAccount", {
                    defaultValue: "Expand folders",
                  })
            }
            style={({ pressed }) => [
              styles.accountHeaderBtn,
              pressed && ownFolders.length > 0
                ? { backgroundColor: palette.controlBg }
                : undefined,
            ]}
          >
            {ownFolders.length > 0 ? (
              <AnimatedChevron
                open={open}
                size={14}
                color={palette.textSubtle}
              />
            ) : (
              <View style={styles.emptyChevronSpacer} />
            )}
            {renderAccountIcon(account, 19)}
            <Text
              style={[
                styles.accountName,
                {
                  color: isUnsupportedOnMobile
                    ? palette.textSubtle
                    : palette.text,
                },
              ]}
              numberOfLines={1}
            >
              {account.displayName}
            </Text>
            {renderBadgeOrDot({ badgeText, active: false })}
          </Pressable>

          {isUnsupportedOnMobile ? (
            <Pressable
              onPress={openAccountEdit}
              hitSlop={6}
              accessibilityRole="button"
              accessibilityLabel={t("accounts:statusUnsupportedMobileOauth", {
                defaultValue: "Not supported on mobile (OAuth)",
              })}
              style={({ pressed }) => [
                styles.accountSyncBtn,
                pressed ? { backgroundColor: palette.controlBg } : undefined,
              ]}
            >
              <Ionicons
                name="information-circle-outline"
                size={16}
                color={palette.textSubtle}
              />
            </Pressable>
          ) : needsAccountSetup ? (
            <Pressable
              onPress={openAccountEdit}
              hitSlop={6}
              accessibilityRole="button"
              accessibilityLabel={t("accounts:statusOauthReauth", {
                defaultValue: "Sign-in required",
              })}
              style={({ pressed }) => [
                styles.accountSyncBtn,
                pressed ? { backgroundColor: palette.controlBg } : undefined,
              ]}
            >
              <Ionicons
                name={
                  attention.kind === "oauthReauth"
                    ? "key-outline"
                    : "alert-circle-outline"
                }
                size={16}
                color={palette.warning}
              />
            </Pressable>
          ) : (
            <Pressable
              onPress={() => void handleRefreshAccount(account.id)}
              hitSlop={6}
              accessibilityRole="button"
              accessibilityLabel={t("mail:drawer.refreshAccount", {
                defaultValue: "Sync account",
              })}
              style={({ pressed }) => [
                styles.accountSyncBtn,
                pressed ? { backgroundColor: palette.controlBg } : undefined,
              ]}
            >
              {isSyncing ? (
                <ActivityIndicator
                  size="small"
                  color={palette.primary}
                  style={styles.syncSpinnerScale}
                />
              ) : syncDisplay.kind === "stopped" ? (
                <Ionicons
                  name="alert-circle"
                  size={16}
                  color={palette.destructive}
                />
              ) : syncDisplay.kind === "retrying" ? (
                <Ionicons
                  name="alert-circle"
                  size={16}
                  color={palette.warning}
                />
              ) : (
                <Ionicons
                  name="refresh-outline"
                  size={15}
                  color={palette.textSubtle}
                />
              )}
            </Pressable>
          )}
        </View>

        {ownFolders.length === 0 ? (
          <Text style={[styles.emptyFoldersHint, { color: palette.textSubtle }]}>
            {attention.kind === "unsupportedMobileOauth"
              ? t("accounts:statusUnsupportedMobileOauth", {
                  defaultValue: "Not supported on mobile (OAuth)",
                })
              : attention.kind === "desktopProtocol"
                ? t("accounts:statusDesktopProtocol", {
                    defaultValue: "Desktop protocol (read-only)",
                  })
                : attention.kind === "oauthReauth"
                  ? t("accounts:statusOauthReauth", {
                      defaultValue: "Sign-in required",
                    })
                  : attention.kind === "missingPassword"
                    ? t("accounts:statusMissingPassword", {
                        defaultValue: "Password needed",
                      })
                    : attention.kind === "needsSecurityConfirm"
                      ? t("accounts:statusNeedsSecurityConfirm", {
                          defaultValue: "Security confirmation needed",
                        })
                      : syncDisplay.kind === "stopped" ||
                          syncDisplay.kind === "retrying" ||
                          sync?.phase === "idle"
                        ? t("mail:nav.noFolders", {
                            defaultValue: "No folders",
                          })
                        : t("mail:nav.syncingFolders", {
                            defaultValue: "Syncing folders…",
                          })}
          </Text>
        ) : (
          <AnimatedCollapsible open={open} style={styles.accountTreeWrap}>
            {renderFolderTreeNodes(account, tree, 0)}
          </AnimatedCollapsible>
        )}
      </View>
    );
  };

  const renderLocalAccountSection = (account: Account) => {
    const ownFolders = allFoldersByAccount.get(account.id) ?? [];
    if (!ownFolders.some((f) => f.role !== "trash")) return null;
    const tree = partitionedByAccount.get(account.id)?.visible ?? [];
    const open = isExpanded(`account:${account.id}`);
    return (
      <View key={account.id} style={styles.accountBlock}>
        <Pressable
          onPress={() => toggleExpandKey(`account:${account.id}`, open)}
          style={({ pressed }) => [
            styles.accountHeaderBtn,
            { marginLeft: 7 },
            pressed ? { backgroundColor: palette.controlBg } : undefined,
          ]}
        >
          <AnimatedChevron
            open={open}
            size={14}
            color={palette.textSubtle}
          />
          <Ionicons
            name="folder-outline"
            size={18}
            color={palette.textMuted}
          />
          <Text
            style={[styles.accountName, { color: palette.text }]}
            numberOfLines={1}
          >
            {t("mail:nav.localFoldersGroup", { defaultValue: "Local Folders" })}
          </Text>
        </Pressable>
        <AnimatedCollapsible open={open} style={styles.accountTreeWrap}>
          {renderFolderTreeNodes(account, tree, 0)}
        </AnimatedCollapsible>
      </View>
    );
  };

  const moreOpen = isExpanded("more");

  return (
    <Modal
      visible={mounted}
      transparent
      animationType="none"
      statusBarTranslucent
      onRequestClose={onClose}
    >
      <GestureHandlerRootView style={styles.modalRoot}>
        <Animated.View
          style={[
            styles.scrim,
            { backgroundColor: palette.scrim },
            scrimAnimatedStyle,
          ]}
        >
          <Pressable style={StyleSheet.absoluteFill} onPress={onClose} />
        </Animated.View>

        <GestureDetector gesture={panGesture}>
          <Animated.View
            style={[
              styles.drawer,
              drawerAnimatedStyle,
              {
                width: DRAWER_WIDTH,
                backgroundColor: palette.canvas,
                shadowColor: palette.shadowColor,
                paddingTop: insets.top + 10,
                paddingBottom: Math.max(insets.bottom, 12) + 8,
              },
            ]}
          >
            <View style={styles.drawerHeader}>
              <Text style={[styles.brand, { color: palette.text }]}>MailX</Text>
              <GlassButton
                compact
                variant="nav"
                onPress={onClose}
                accessibilityLabel={t("common:close", {
                  defaultValue: "Close",
                })}
                icon={
                  <Ionicons name="arrow-back" size={19} color={palette.text} />
                }
              />
            </View>

            <ScrollView
              style={styles.scroll}
              contentContainerStyle={styles.scrollContent}
              showsVerticalScrollIndicator={false}
            >
              {/* Top cross-account views (no group label, aligned with desktop MailSidebar) */}
              {renderNavRow({
                label: t("mail:nav.inbox", { defaultValue: "Inbox" }),
                icon: "file-tray-outline",
                active: isUnifiedRole(scope, "inbox"),
                onPress: () => selectScope({ kind: "unified", role: "inbox" }),
                badgeText:
                  inboxes.length > 0 && !unifiedCountsKnown
                    ? "—"
                    : unifiedUnread > 0
                      ? String(unifiedUnread)
                      : undefined,
                expandKey: "role:inbox",
                accountChildren: buildRoleAccountChildren("inbox"),
              })}

              {renderNavRow({
                label: t("mail:nav.unread", { defaultValue: "Unread" }),
                icon: "mail-unread-outline",
                active: scope.kind === "unread" && !scope.accountId,
                onPress: () => selectScope({ kind: "unread" }),
                expandKey: "role:unread",
                accountChildren: unreadByAccount,
              })}

              {renderNavRow({
                label: t("mail:nav.starred", { defaultValue: "Starred" }),
                icon: "star-outline",
                active: scope.kind === "starred" && !scope.accountId,
                onPress: () => selectScope({ kind: "starred" }),
                expandKey: "role:starred",
                accountChildren: starredByAccount,
              })}

              {showSnoozed
                ? renderNavRow({
                    label: t("mail:nav.snoozed", { defaultValue: "Snoozed" }),
                    icon: "time-outline",
                    active: scope.kind === "snoozed" && !scope.accountId,
                    onPress: () => selectScope({ kind: "snoozed" }),
                    badgeText:
                      snoozedTotal > 0 ? String(snoozedTotal) : undefined,
                    expandKey: "role:snoozed",
                    accountChildren: snoozedByAccount,
                  })
                : null}

              {showSetAside
                ? renderNavRow({
                    label: t("mail:nav.setAside", {
                      defaultValue: "Set aside",
                    }),
                    icon: "bookmark-outline",
                    active: scope.kind === "setAside" && !scope.accountId,
                    onPress: () => selectScope({ kind: "setAside" }),
                    badgeText:
                      setAsideUnread > 0
                        ? String(setAsideUnread)
                        : setAsideTotal > 0
                          ? String(setAsideTotal)
                          : undefined,
                    expandKey: "role:setAside",
                    accountChildren: setAsideByAccount,
                  })
                : null}

              {renderNavRow({
                label: t("mail:nav.drafts", { defaultValue: "Drafts" }),
                icon: "document-text-outline",
                active: scope.kind === "drafts" && !scope.accountId,
                onPress: () => selectScope({ kind: "drafts" }),
                expandKey: "role:drafts",
                accountChildren: draftsByAccount,
              })}

              {renderNavRow({
                label: t("mail:nav.sent", { defaultValue: "Sent" }),
                icon: "paper-plane-outline",
                active: isUnifiedRole(scope, "sent"),
                onPress: () => selectScope({ kind: "unified", role: "sent" }),
                expandKey: "role:sent",
                accountChildren: buildRoleAccountChildren("sent"),
              })}

              {activeOutbox.length > 0 || scope.kind === "outbox"
                ? renderNavRow({
                    label: t("mail:outbox", { defaultValue: "Outbox" }),
                    icon: hasOutboxAttention
                      ? "alert-circle-outline"
                      : "send-outline",
                    active: scope.kind === "outbox" && !scope.accountId,
                    onPress: () => selectScope({ kind: "outbox" }),
                    badgeText:
                      activeOutbox.length > 0
                        ? String(activeOutbox.length)
                        : undefined,
                    badgeTone: hasOutboxAttention ? "warning" : "default",
                    expandKey: "role:outbox",
                    accountChildren: outboxByAccount,
                  })
                : null}

              {/* Collapsible "More" disclosure (Archive, Junk [dot only], Trash) */}
              <Pressable
                onPress={() => toggleExpandKey("more", moreOpen)}
                accessibilityRole="button"
                accessibilityState={{ expanded: moreOpen }}
                style={({ pressed }) => [
                  styles.navItem,
                  pressed ? { backgroundColor: palette.controlBg } : undefined,
                ]}
              >
                <Ionicons
                  name="ellipsis-horizontal"
                  size={18}
                  color={palette.textMuted}
                />
                <Text
                  style={[styles.navItemLabel, { color: palette.text }]}
                  numberOfLines={1}
                >
                  {t("mail:nav.more", { defaultValue: "More" })}
                </Text>
                <AnimatedChevron
                  open={moreOpen}
                  size={14}
                  color={palette.textSubtle}
                />
              </Pressable>

              <AnimatedCollapsible open={moreOpen} style={styles.moreGroup}>
                {renderNavRow({
                  label: t("mail:nav.archived", { defaultValue: "Archive" }),
                  icon: "archive-outline",
                  active: scope.kind === "archived" && !scope.accountId,
                  onPress: () => selectScope({ kind: "archived" }),
                  badgeText:
                    archivedUnread > 0 ? String(archivedUnread) : undefined,
                  indent: 14,
                  expandKey: "role:archived",
                  accountChildren: archivedByAccount,
                })}
                {renderNavRow({
                  label: t("mail:nav.junk", { defaultValue: "Junk" }),
                  icon: "alert-circle-outline",
                  active: isUnifiedRole(scope, "junk"),
                  onPress: () =>
                    selectScope({ kind: "unified", role: "junk" }),
                  showJunkDot: junkUnread,
                  indent: 14,
                  expandKey: "role:junk",
                  accountChildren: buildRoleAccountChildren("junk"),
                })}
                {renderNavRow({
                  label: t("mail:nav.trash", { defaultValue: "Trash" }),
                  icon: "trash-outline",
                  active: isUnifiedRole(scope, "trash"),
                  onPress: () =>
                    selectScope({ kind: "unified", role: "trash" }),
                  indent: 14,
                  expandKey: "role:trash",
                  accountChildren: buildRoleAccountChildren("trash"),
                })}
              </AnimatedCollapsible>

              {/* Pinned folders & tags (aligned with desktop sidebar) */}
              {pinnedFolders.length > 0 || pinnedTags.length > 0 ? (
                <View style={styles.sectionBlock}>
                  <Text
                    style={[styles.sectionLabel, { color: palette.textSubtle }]}
                  >
                    {t("mail:nav.pinnedGroup", { defaultValue: "Pinned" })}
                  </Text>
                  {(() => {
                    const folderById = new Map(
                      pinnedFolders.map((f) => [f.id, f]),
                    );
                    const tagById = new Map(pinnedTags.map((tg) => [tg.id, tg]));
                    const orderedTokens = sidebarSettings?.pinnedOrder ?? [];
                    const emitted = new Set<string>();
                    const entries: Array<
                      | { kind: "folder"; folder: Folder }
                      | { kind: "tag"; tag: MailTag }
                    > = [];
                    for (const token of orderedTokens) {
                      if (token.startsWith("folder:")) {
                        const fid = token.slice(7);
                        const f = folderById.get(fid);
                        if (f && !emitted.has(token)) {
                          emitted.add(token);
                          entries.push({ kind: "folder", folder: f });
                        }
                      } else if (token.startsWith("tag:")) {
                        const tid = token.slice(4);
                        const tg = tagById.get(tid);
                        if (tg && !emitted.has(token)) {
                          emitted.add(token);
                          entries.push({ kind: "tag", tag: tg });
                        }
                      }
                    }
                    for (const f of pinnedFolders) {
                      const tok = `folder:${f.id}`;
                      if (!emitted.has(tok)) {
                        emitted.add(tok);
                        entries.push({ kind: "folder", folder: f });
                      }
                    }
                    for (const tg of pinnedTags) {
                      const tok = `tag:${tg.id}`;
                      if (!emitted.has(tok)) {
                        emitted.add(tok);
                        entries.push({ kind: "tag", tag: tg });
                      }
                    }
                    return entries.map((entry) => {
                      if (entry.kind === "tag") {
                        const tag = entry.tag;
                        const isActive =
                          scope.kind === "tag" && scope.tagId === tag.id;
                        const counts = formatSidebarTagCounts(
                          tag.unreadCount,
                          tag.totalCount,
                        );
                        const dotColor = parseHexRgb(tag.color)
                          ? tag.color.trim()
                          : DEFAULT_TAG_COLOR_HEX;
                        return (
                          <View key={`pinned-tag:${tag.id}`}>
                            {renderNavRow({
                              label: tag.name,
                              active: isActive,
                              onPress: () =>
                                selectScope({
                                  kind: "tag",
                                  tagId: tag.id,
                                  tagName: tag.name,
                                  tagColor: tag.color,
                                }),
                              onLongPress: onManageTag
                                ? () => closeDrawerThen(() => onManageTag(tag))
                                : undefined,
                              trailingNode:
                                counts.unreadText || counts.totalText ? (
                                  <View style={styles.dualCountWrap}>
                                    {counts.unreadText ? (
                                      <Text
                                        style={[
                                          styles.dualCountUnread,
                                          {
                                            color: isActive
                                              ? palette.controlActiveText
                                              : palette.text,
                                          },
                                        ]}
                                      >
                                        {counts.unreadText}
                                      </Text>
                                    ) : null}
                                    {counts.totalText ? (
                                      <Text
                                        style={[
                                          styles.dualCountTotal,
                                          {
                                            color: isActive
                                              ? palette.controlActiveText
                                              : palette.textSubtle,
                                          },
                                        ]}
                                      >
                                        {counts.totalText}
                                      </Text>
                                    ) : null}
                                  </View>
                                ) : null,
                              leadingNode: (
                                <View
                                  style={[
                                    styles.tagDot,
                                    { backgroundColor: dotColor },
                                  ]}
                                />
                              ),
                            })}
                          </View>
                        );
                      }
                      const folder = entry.folder;
                      const account = accountsById.get(folder.accountId);
                      const isActive =
                        scope.kind === "folder" && scope.folderId === folder.id;
                      const badgeText =
                        folder.role !== "junk" && countsUnread(folder)
                          ? !folder.countsKnown
                            ? "—"
                            : folder.unreadCount > 0
                              ? String(folder.unreadCount)
                              : undefined
                          : undefined;
                      const showJunkDot =
                        folder.role === "junk" &&
                        folder.countsKnown &&
                        folder.unreadCount > 0;
                      return (
                        <View key={`pinned-folder:${folder.id}`}>
                          {renderNavRow({
                            label: pinnedFolderLabel(folder, t),
                            labelSuffix:
                              remoteAccounts.length > 1 && account?.displayName
                                ? `· ${account.displayName}`
                                : undefined,
                            active: isActive,
                            onPress: () =>
                              selectScope({
                                kind: "folder",
                                accountId: folder.accountId,
                                folderId: folder.id,
                                folderName: accountFolderLabel(folder, t),
                                folderRole: folder.role,
                              }),
                            badgeText,
                            showJunkDot,
                            leadingNode: (
                              <View style={styles.pinnedLead}>
                                {remoteAccounts.length > 1 && account?.color ? (
                                  <View
                                    style={[
                                      styles.miniAccountBar,
                                      { backgroundColor: account.color },
                                    ]}
                                  />
                                ) : null}
                                <Ionicons
                                  name={accountFolderIcon(folder.role)}
                                  size={17}
                                  color={
                                    isActive
                                      ? palette.controlActiveText
                                      : palette.textMuted
                                  }
                                />
                              </View>
                            ),
                          })}
                        </View>
                      );
                    });
                  })()}
                </View>
              ) : null}

              {/* Tags group (dual-weight counts + create & long-press manage) */}
              {!hideTagsSection && (tags.length > 0 || Boolean(onCreateTag)) ? (
                <View style={styles.sectionBlock}>
                  <View style={styles.sectionHeaderRow}>
                    <Text
                      style={[
                        styles.sectionLabel,
                        styles.sectionLabelInline,
                        { color: palette.textSubtle },
                      ]}
                    >
                      {t("mail:nav.tagsGroup", { defaultValue: "Tags" })}
                    </Text>
                    {onCreateTag ? (
                      <Pressable
                        onPress={() => closeDrawerThen(() => onCreateTag())}
                        hitSlop={8}
                        accessibilityRole="button"
                        accessibilityLabel={t("mail:tags.newTagTitle", {
                          defaultValue: "New tag",
                        })}
                        style={({ pressed }) => [
                          styles.sectionAddBtn,
                          pressed
                            ? { backgroundColor: palette.controlBg }
                            : undefined,
                        ]}
                      >
                        <Ionicons
                          name="add"
                          size={16}
                          color={palette.textSubtle}
                        />
                      </Pressable>
                    ) : null}
                  </View>
                  {tags.map((tag) => {
                    const isActive =
                      scope.kind === "tag" && scope.tagId === tag.id;
                    const counts = formatSidebarTagCounts(
                      tag.unreadCount,
                      tag.totalCount,
                    );
                    const dotColor = parseHexRgb(tag.color)
                      ? tag.color.trim()
                      : DEFAULT_TAG_COLOR_HEX;
                    return (
                      <View key={tag.id}>
                        {renderNavRow({
                          label: tag.name,
                          active: isActive,
                          onPress: () =>
                            selectScope({
                              kind: "tag",
                              tagId: tag.id,
                              tagName: tag.name,
                              tagColor: tag.color,
                            }),
                          onLongPress: onManageTag
                            ? () => closeDrawerThen(() => onManageTag(tag))
                            : undefined,
                          trailingNode:
                            counts.unreadText || counts.totalText ? (
                              <View style={styles.dualCountWrap}>
                                {counts.unreadText ? (
                                  <Text
                                    style={[
                                      styles.dualCountUnread,
                                      {
                                        color: isActive
                                          ? palette.controlActiveText
                                          : palette.text,
                                      },
                                    ]}
                                  >
                                    {counts.unreadText}
                                  </Text>
                                ) : null}
                                {counts.totalText ? (
                                  <Text
                                    style={[
                                      styles.dualCountTotal,
                                      {
                                        color: isActive
                                          ? palette.controlActiveText
                                          : palette.textSubtle,
                                      },
                                    ]}
                                  >
                                    {counts.totalText}
                                  </Text>
                                ) : null}
                              </View>
                            ) : null,
                          leadingNode: (
                            <View
                              style={[
                                styles.tagDot,
                                { backgroundColor: dotColor },
                              ]}
                            />
                          ),
                        })}
                      </View>
                    );
                  })}
                </View>
              ) : null}

              {/* Mailboxes group (compact account rows + nested folder trees) */}
              {accounts.length > 0 ? (
                <View style={styles.sectionBlock}>
                  <Text
                    style={[styles.sectionLabel, { color: palette.textSubtle }]}
                  >
                    {t("mail:nav.mailboxesGroup", {
                      defaultValue: "Mailboxes",
                    })}
                  </Text>
                  {remoteAccounts.map(renderRemoteAccountSection)}
                  {localAccounts.map(renderLocalAccountSection)}
                </View>
              ) : null}
            </ScrollView>

            {/* Single-row footer: Accounts on left + Settings on right (Liquid Glass on iOS 26+) */}
            <View style={styles.footer}>
              <GlassPillGroup spacing={8} style={styles.footerRow}>
                <GlassButton
                  compact
                  onPress={() => {
                    onClose();
                    onOpenAccounts();
                  }}
                  style={styles.footerAccountBtn}
                  contentStyle={styles.footerAccountContent}
                  label={t("accounts:manageAccounts", {
                    defaultValue: "Accounts",
                  })}
                  accessibilityLabel={t("accounts:manageAccounts", {
                    defaultValue: "Accounts",
                  })}
                  trailing={
                    hasSyncFailure ? (
                      <View
                        style={[
                          styles.failureBadge,
                          { backgroundColor: palette.controlDestructiveBg },
                        ]}
                      >
                        <Text
                          style={[
                            styles.failureBadgeText,
                            { color: palette.destructive },
                          ]}
                        >
                          !
                        </Text>
                      </View>
                    ) : undefined
                  }
                />
                <GlassButton
                  compact
                  onPress={() => {
                    onClose();
                    onOpenSettings();
                  }}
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
          </Animated.View>
        </GestureDetector>
      </GestureHandlerRootView>
    </Modal>
  );
}

const styles = StyleSheet.create({
  modalRoot: {
    flex: 1,
  },
  scrim: {
    position: "absolute",
    top: 0,
    right: 0,
    bottom: 0,
    left: 0,
  },
  drawer: {
    position: "absolute",
    top: 0,
    bottom: 0,
    left: 0,
    paddingHorizontal: 12,
    shadowOpacity: 0.22,
    shadowRadius: 18,
    shadowOffset: { width: 4, height: 0 },
    elevation: 16,
  },
  drawerHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 8,
    marginBottom: 8,
  },
  brand: {
    fontSize: 21,
    fontWeight: "700",
    letterSpacing: -0.4,
  },
  scroll: {
    flex: 1,
  },
  scrollContent: {
    paddingBottom: 14,
    gap: 2,
  },
  navRowWrap: {
    flexDirection: "row",
    alignItems: "center",
  },
  navItem: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 10,
    paddingVertical: 9,
    borderRadius: 11,
    minWidth: 0,
  },
  navItemLabel: {
    flex: 1,
    fontSize: 15,
    fontWeight: "500",
  },
  rowChevronBtn: {
    width: 32,
    height: 32,
    borderRadius: 10,
    alignItems: "center",
    justifyContent: "center",
    marginLeft: 2,
  },
  subList: {
    gap: 1,
    marginTop: 1,
    marginBottom: 2,
  },
  subNavItem: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingRight: 10,
    paddingVertical: 8,
    borderRadius: 10,
  },
  subNavLabel: {
    flex: 1,
    fontSize: 14,
  },
  moreGroup: {
    gap: 1,
  },
  sectionBlock: {
    marginTop: 14,
    gap: 2,
  },
  sectionLabel: {
    fontSize: 12,
    fontWeight: "600",
    letterSpacing: 0.2,
    paddingHorizontal: 10,
    paddingBottom: 4,
  },
  sectionHeaderRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingRight: 4,
  },
  sectionLabelInline: {
    paddingBottom: 2,
  },
  sectionAddBtn: {
    width: 24,
    height: 24,
    borderRadius: 8,
    alignItems: "center",
    justifyContent: "center",
  },
  navLabelWrap: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    minWidth: 0,
  },
  navItemSuffix: {
    fontSize: 12,
    flexShrink: 1,
  },
  dualCountWrap: {
    flexDirection: "row",
    alignItems: "baseline",
    gap: 2,
    paddingRight: 2,
  },
  dualCountUnread: {
    fontSize: 12,
    fontWeight: "600",
    fontVariant: ["tabular-nums"],
  },
  dualCountTotal: {
    fontSize: 11,
    fontWeight: "500",
    fontVariant: ["tabular-nums"],
  },
  pinnedLead: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  miniAccountBar: {
    width: 3,
    height: 11,
    borderRadius: 1.5,
  },
  tagDot: {
    width: 9,
    height: 9,
    borderRadius: 4.5,
    marginHorizontal: 4,
  },
  accountBlock: {
    gap: 1,
  },
  accountHeaderRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 2,
  },
  accountLeadBar: {
    width: 3,
    height: 16,
    borderRadius: 1.5,
    marginLeft: 2,
    marginRight: 2,
  },
  accountLeadBarSpacer: {
    width: 7,
  },
  accountHeaderBtn: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 6,
    paddingVertical: 8,
    borderRadius: 10,
    minWidth: 0,
  },
  emptyChevronSpacer: {
    width: 14,
  },
  accountInitialIcon: {
    alignItems: "center",
    justifyContent: "center",
  },
  accountInitialText: {
    fontWeight: "700",
  },
  accountName: {
    flex: 1,
    fontSize: 14,
    fontWeight: "600",
  },
  accountSyncBtn: {
    width: 30,
    height: 30,
    borderRadius: 10,
    alignItems: "center",
    justifyContent: "center",
  },
  syncSpinnerScale: {
    transform: [{ scale: 0.72 }],
  },
  emptyFoldersHint: {
    fontSize: 12,
    paddingLeft: 38,
    paddingVertical: 5,
  },
  accountTreeWrap: {
    gap: 1,
    marginBottom: 4,
  },
  treeChevronBtn: {
    width: 24,
    height: 28,
    borderRadius: 8,
    alignItems: "center",
    justifyContent: "center",
  },
  treeChevronSpacer: {
    width: 18,
  },
  folderItem: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 9,
    paddingHorizontal: 8,
    paddingVertical: 8,
    borderRadius: 10,
    minWidth: 0,
  },
  folderLabel: {
    flex: 1,
    fontSize: 14,
  },
  badgePill: {
    paddingHorizontal: 7,
    paddingVertical: 2,
    borderRadius: 999,
    minWidth: 22,
    alignItems: "center",
    justifyContent: "center",
  },
  badgeText: {
    fontSize: 12,
    fontWeight: "600",
  },
  junkDot: {
    width: 7,
    height: 7,
    borderRadius: 3.5,
    marginRight: 4,
  },
  footer: {
    paddingTop: 10,
  },
  footerRow: {
    width: "100%",
  },
  footerAccountBtn: {
    flex: 1,
  },
  footerAccountContent: {
    justifyContent: "flex-start",
    paddingHorizontal: 14,
  },
  failureBadge: {
    marginLeft: "auto",
    minWidth: 19,
    height: 19,
    borderRadius: 9.5,
    alignItems: "center",
    justifyContent: "center",
    paddingHorizontal: 5,
  },
  failureBadgeText: {
    fontSize: 11,
    fontWeight: "700",
  },
});
