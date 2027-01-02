import type {
  Account,
  Folder,
  OutboxItem,
  SidebarSettings,
} from "@mailx/generated/accounts";

import type { PartitionedFolderTree } from "@/lib/folder-tree";
import type { MailboxScope } from "@/state/app-context";

/**
 * Sorts accounts according to `settings.layout.accountOrder` (mirroring desktop
 * `sortAccountsForDisplay`). Stable for accounts absent from `order`.
 */
export function sortAccountsForDisplay<T extends { id: string }>(
  accounts: readonly T[],
  order?: readonly string[] | null,
): T[] {
  if (!order || order.length === 0) return [...accounts];
  const positions = new Map<string, number>();
  for (const id of order) {
    if (!positions.has(id)) positions.set(id, positions.size);
  }
  return [...accounts].sort(
    (left, right) =>
      (positions.get(left.id) ?? positions.size) -
      (positions.get(right.id) ?? positions.size),
  );
}

export type MobileSidebarItemId =
  | "inbox"
  | "unread"
  | "starred"
  | "drafts"
  | "sent"
  | "archived"
  | "junk"
  | "trash";

export type MobileSidebarSectionId =
  | "pinned"
  | "tags"
  | "mailboxes"
  | "localFolders";

export const DEFAULT_MOBILE_SIDEBAR_SECTIONS: readonly MobileSidebarSectionId[] =
  ["pinned", "tags", "mailboxes", "localFolders"];

const MOBILE_SECTION_ID_SET = new Set<string>(DEFAULT_MOBILE_SIDEBAR_SECTIONS);

export function isMobileSidebarSectionId(
  value: string,
): value is MobileSidebarSectionId {
  return MOBILE_SECTION_ID_SET.has(value);
}

interface MobileSidebarItemSpec {
  id: MobileSidebarItemId;
  defaultZone: "header" | "main" | "more";
  lockedVisible?: boolean;
}

const MOBILE_SIDEBAR_ITEM_SPECS: readonly MobileSidebarItemSpec[] = [
  { id: "inbox", defaultZone: "header", lockedVisible: true },
  { id: "unread", defaultZone: "main" },
  { id: "starred", defaultZone: "main" },
  { id: "drafts", defaultZone: "main" },
  { id: "sent", defaultZone: "main" },
  { id: "archived", defaultZone: "more" },
  { id: "junk", defaultZone: "more" },
  { id: "trash", defaultZone: "more" },
];

const MOBILE_ITEM_ID_SET = new Set<string>(
  MOBILE_SIDEBAR_ITEM_SPECS.map((spec) => spec.id),
);

function isMobileSidebarItemId(value: string): value is MobileSidebarItemId {
  return MOBILE_ITEM_ID_SET.has(value);
}

export interface ResolvedMobileSidebarLayout {
  top: MobileSidebarItemId[];
  more: MobileSidebarItemId[];
  hidden: MobileSidebarItemId[];
}

/**
 * Resolves shared `settings.layout.sidebar` into Mobile's top-level drawer list
 * (`header` + `main` merged into `top`) and collapsible `more` group.
 * Desktop-only items (`now`, `contacts`, or future unknown IDs) are skipped
 * during rendering without being lost when settings are patched.
 */
export function resolveMobileSidebarLayout(
  sidebar?: SidebarSettings | null,
): ResolvedMobileSidebarLayout {
  const zones: Record<"header" | "main" | "more" | "hidden", MobileSidebarItemId[]> = {
    header: [],
    main: [],
    more: [],
    hidden: [],
  };
  const seen = new Set<MobileSidebarItemId>();
  const zoneOrder: readonly ("header" | "main" | "more" | "hidden")[] = [
    "header",
    "main",
    "more",
    "hidden",
  ];

  for (const zone of zoneOrder) {
    const rawIds = sidebar?.[zone] ?? [];
    for (const rawId of rawIds) {
      if (!isMobileSidebarItemId(rawId) || seen.has(rawId)) continue;
      if (rawId === "inbox" && (zone === "more" || zone === "hidden")) continue;
      zones[zone].push(rawId);
      seen.add(rawId);
    }
  }

  for (const spec of MOBILE_SIDEBAR_ITEM_SPECS) {
    if (!seen.has(spec.id)) {
      zones[spec.defaultZone].push(spec.id);
    }
  }

  return {
    top: [...zones.header, ...zones.main],
    more: zones.more,
    hidden: zones.hidden,
  };
}

export function resolveMobileSidebarSections(
  sidebar?: SidebarSettings | null,
): MobileSidebarSectionId[] {
  const result: MobileSidebarSectionId[] = [];
  for (const id of sidebar?.sections ?? []) {
    if (isMobileSidebarSectionId(id) && !result.includes(id)) {
      result.push(id);
    }
  }
  for (const id of DEFAULT_MOBILE_SIDEBAR_SECTIONS) {
    if (!result.includes(id)) {
      result.push(id);
    }
  }
  return result;
}

export function isMobileSidebarSectionCollapsed(
  sidebar: SidebarSettings | undefined | null,
  id: MobileSidebarSectionId,
): boolean {
  return Boolean(sidebar?.collapsedSections?.includes(id));
}

/**
 * Patches `SidebarSettings` while preserving all desktop/E2EE fields
 * (`header`, `main`, `more`, `hidden`, `sections`, `collapsedSections`,
 * `hideTagsSection`, `pinnedTagIds`, `pinnedOrder`, `archivedPlacement`).
 */
export function patchSidebarSettingsPreservingAll(
  previous: SidebarSettings | undefined | null,
  patch: Partial<SidebarSettings>,
): SidebarSettings {
  const next: SidebarSettings = {
    header: patch.header ?? previous?.header ?? [],
    main: patch.main ?? previous?.main ?? [],
    more: patch.more ?? previous?.more ?? [],
    hidden: patch.hidden ?? previous?.hidden ?? [],
  };

  const sections =
    "sections" in patch ? patch.sections : previous?.sections;
  if (sections && sections.length > 0) {
    next.sections = sections;
  }

  const collapsedSections =
    "collapsedSections" in patch
      ? patch.collapsedSections
      : previous?.collapsedSections;
  if (collapsedSections && collapsedSections.length > 0) {
    next.collapsedSections = collapsedSections;
  }

  const hideTagsSection =
    "hideTagsSection" in patch
      ? patch.hideTagsSection
      : previous?.hideTagsSection;
  if (hideTagsSection) {
    next.hideTagsSection = true;
  }

  const pinnedTagIds =
    "pinnedTagIds" in patch ? patch.pinnedTagIds : previous?.pinnedTagIds;
  if (pinnedTagIds && pinnedTagIds.length > 0) {
    next.pinnedTagIds = pinnedTagIds;
  }

  const pinnedOrder =
    "pinnedOrder" in patch ? patch.pinnedOrder : previous?.pinnedOrder;
  if (pinnedOrder && pinnedOrder.length > 0) {
    next.pinnedOrder = pinnedOrder;
  }

  const archivedPlacement =
    "archivedPlacement" in patch
      ? patch.archivedPlacement
      : previous?.archivedPlacement;
  if (archivedPlacement && Object.keys(archivedPlacement).length > 0) {
    next.archivedPlacement = archivedPlacement;
  }

  return next;
}

export function setMobileSidebarSectionCollapsed(
  previous: SidebarSettings | undefined | null,
  id: MobileSidebarSectionId,
  collapsed: boolean,
): SidebarSettings {
  const current = new Set(previous?.collapsedSections ?? []);
  if (collapsed) current.add(id);
  else current.delete(id);
  const arr = Array.from(current);
  return patchSidebarSettingsPreservingAll(previous, {
    collapsedSections: arr.length > 0 ? arr : undefined,
  });
}

/**
 * Canonical key for the currently selected mailbox scope.
 * Auto-reveal runs once per `selectionKey` transition so manually collapsing
 * an active account or section never immediately pops back open.
 */
export function computeScopeSelectionKey(scope: MailboxScope): string {
  switch (scope.kind) {
    case "unifiedInbox":
      return "unified:inbox";
    case "unified":
      return `unified:${scope.role}`;
    case "folder":
      return `folder:${scope.accountId}:${scope.folderId}`;
    case "tag":
      return `tag:${scope.tagId}`;
    case "unread":
    case "starred":
    case "snoozed":
    case "setAside":
    case "archived":
    case "drafts":
    case "outbox":
      return `${scope.kind}:${scope.accountId ?? ""}`;
  }
}

/**
 * Returns true when `scope` is scoped inside the given account's folder tree
 * (used to show a collapsed-state active highlight on the account header row).
 */
export function isAccountOwningScope(
  scope: MailboxScope,
  accountId: string,
): boolean {
  switch (scope.kind) {
    case "folder":
      return scope.accountId === accountId;
    case "archived":
    case "snoozed":
    case "setAside":
      return scope.accountId === accountId;
    default:
      return false;
  }
}

/**
 * Computes which drawer disclosure keys (`more`, `account:<id>`, `role:<kind>`,
 * `section:<id>`) should be revealed when `scope` transitions to a new
 * `selectionKey`.
 */
export function computeDrawerAutoReveal(args: {
  scope: MailboxScope;
  moreItems: readonly MobileSidebarItemId[];
  pinnedFolderIds: ReadonlySet<string>;
  pinnedTagIds: ReadonlySet<string>;
  remoteAccountCount: number;
  localAccountIds: ReadonlySet<string>;
}): string[] {
  const {
    scope,
    moreItems,
    pinnedFolderIds,
    pinnedTagIds,
    remoteAccountCount,
    localAccountIds,
  } = args;
  const moreSet = new Set<string>(moreItems);
  const keys: string[] = [];

  if (scope.kind === "unified") {
    if (moreSet.has(scope.role)) {
      keys.push("more");
    }
    return keys;
  }

  if (scope.kind === "unifiedInbox") {
    return keys;
  }

  if (scope.kind === "tag") {
    keys.push(pinnedTagIds.has(scope.tagId) ? "section:pinned" : "section:tags");
    return keys;
  }

  if (scope.kind === "folder") {
    if (pinnedFolderIds.has(scope.folderId)) {
      keys.push("section:pinned");
    } else {
      keys.push(`account:${scope.accountId}`);
      keys.push(
        localAccountIds.has(scope.accountId)
          ? "section:localFolders"
          : "section:mailboxes",
      );
    }
    return keys;
  }

  if (scope.kind === "archived" && !scope.accountId) {
    if (moreSet.has("archived")) {
      keys.push("more");
    }
    return keys;
  }

  if (
    (scope.kind === "archived" ||
      scope.kind === "snoozed" ||
      scope.kind === "setAside") &&
    scope.accountId
  ) {
    keys.push(`account:${scope.accountId}`);
    keys.push("section:mailboxes");
    return keys;
  }

  if (
    scope.kind === "unread" ||
    scope.kind === "starred" ||
    scope.kind === "drafts"
  ) {
    if (moreSet.has(scope.kind)) {
      keys.push("more");
    }
    if (scope.accountId && remoteAccountCount > 1) {
      keys.push(`role:${scope.kind}`);
    }
    return keys;
  }

  if (scope.kind === "outbox" && scope.accountId && remoteAccountCount > 1) {
    keys.push("role:outbox");
  }

  return keys;
}

export interface MobileAccountScopeOption {
  /** `null` represents all accounts. */
  accountId: string | null;
  account?: Account;
  label: string;
  subtitle?: string | null;
  color?: string | null;
  badge?: string | null;
  target: MailboxScope;
}

export interface MobileAccountScopeSpec {
  selectedAccountId: string | null;
  currentSubtitle: string;
  currentColor: string | null;
  options: MobileAccountScopeOption[];
}

function formatScopeCount(count: number, known: boolean): string | null {
  if (!known) return "—";
  return count > 0 ? String(count) : null;
}

/**
 * Resolves the top-bar quick account scope switcher (mirroring desktop `#951`).
 * Returns `null` when the current view cannot be narrowed by account or fewer
 * than 2 eligible remote accounts exist.
 */
export function resolveMobileAccountScopeSpec(args: {
  scope: MailboxScope;
  remoteAccounts: readonly Account[];
  foldersByAccount: ReadonlyMap<string, readonly Folder[]>;
  partitionedByAccount: ReadonlyMap<string, PartitionedFolderTree>;
  draftCountsByAccount?: ReadonlyMap<string, number> | null;
  activeOutboxItems: readonly OutboxItem[];
  allAccountsLabel: string;
  resolveFolderLabel: (folder: Folder) => string;
}): MobileAccountScopeSpec | null {
  const {
    scope,
    remoteAccounts,
    foldersByAccount,
    partitionedByAccount,
    draftCountsByAccount,
    activeOutboxItems,
    allAccountsLabel,
    resolveFolderLabel,
  } = args;

  if (remoteAccounts.length < 2) return null;

  const remoteAccountIds = new Set(remoteAccounts.map((acc) => acc.id));

  const buildSpec = (
    selectedAccountId: string | null,
    entries: Array<{
      account: Account;
      badge: string | null;
      target: MailboxScope;
    }>,
    allTarget: MailboxScope,
    allBadge: string | null,
  ): MobileAccountScopeSpec | null => {
    if (entries.length < 2) return null;
    const options: MobileAccountScopeOption[] = [
      {
        accountId: null,
        label: allAccountsLabel,
        subtitle: null,
        color: null,
        badge: allBadge,
        target: allTarget,
      },
      ...entries.map(({ account, badge, target }) => ({
        accountId: account.id,
        account,
        label: account.displayName || account.emailAddress,
        subtitle: account.emailAddress,
        color: account.color ?? null,
        badge,
        target,
      })),
    ];

    const activeOption = selectedAccountId
      ? options.find((opt) => opt.accountId === selectedAccountId) ?? options[0]
      : options[0];

    return {
      selectedAccountId: activeOption.accountId,
      currentSubtitle: activeOption.label,
      currentColor: activeOption.color ?? null,
      options,
    };
  };

  // 1. Inbox (Unified Inbox & single-account remote Inbox)
  if (
    scope.kind === "unifiedInbox" ||
    (scope.kind === "unified" && scope.role === "inbox") ||
    (scope.kind === "folder" &&
      scope.folderRole === "inbox" &&
      remoteAccountIds.has(scope.accountId))
  ) {
    const selectedAccountId = scope.kind === "folder" ? scope.accountId : null;
    let allKnown = true;
    let allUnread = 0;
    const entries = remoteAccounts.flatMap((account) => {
      const folder = (foldersByAccount.get(account.id) ?? []).find(
        (f) => f.selectable && !f.hidden && !f.virtualSummary && f.role === "inbox",
      );
      if (!folder) return [];
      if (!folder.countsKnown) allKnown = false;
      allUnread += folder.unreadCount;
      return [
        {
          account,
          badge: formatScopeCount(folder.unreadCount, folder.countsKnown),
          target: {
            kind: "folder",
            accountId: account.id,
            folderId: folder.id,
            folderName: resolveFolderLabel(folder),
            folderRole: folder.role,
          } as MailboxScope,
        },
      ];
    });
    return buildSpec(
      selectedAccountId,
      entries,
      { kind: "unified", role: "inbox" },
      formatScopeCount(allUnread, allKnown),
    );
  }

  // 2. Sent (Unified Sent & single-account remote Sent)
  if (
    (scope.kind === "unified" && scope.role === "sent") ||
    (scope.kind === "folder" &&
      scope.folderRole === "sent" &&
      remoteAccountIds.has(scope.accountId))
  ) {
    const selectedAccountId = scope.kind === "folder" ? scope.accountId : null;
    const entries = remoteAccounts.flatMap((account) => {
      const folder = (foldersByAccount.get(account.id) ?? []).find(
        (f) => f.selectable && !f.hidden && f.role === "sent",
      );
      if (!folder) return [];
      return [
        {
          account,
          badge: null,
          target: {
            kind: "folder",
            accountId: account.id,
            folderId: folder.id,
            folderName: resolveFolderLabel(folder),
            folderRole: folder.role,
          } as MailboxScope,
        },
      ];
    });
    return buildSpec(
      selectedAccountId,
      entries,
      { kind: "unified", role: "sent" },
      null,
    );
  }

  // 3. Unread (reuses visible partitioned tree so virtualSummary & hidden subtrees are excluded)
  if (scope.kind === "unread") {
    let allKnown = true;
    let allUnread = 0;
    const entries = remoteAccounts.map((account) => {
      const visible = partitionedByAccount.get(account.id)?.visible ?? [];
      const known = visible.every((node) => node.countsKnown);
      const unread = visible.reduce(
        (sum, node) => sum + node.unreadWithChildren,
        0,
      );
      if (!known) allKnown = false;
      allUnread += unread;
      return {
        account,
        badge: formatScopeCount(unread, known),
        target: { kind: "unread", accountId: account.id } as MailboxScope,
      };
    });
    return buildSpec(
      scope.accountId ?? null,
      entries,
      { kind: "unread" },
      formatScopeCount(allUnread, allKnown),
    );
  }

  // 4. Starred
  if (scope.kind === "starred") {
    const entries = remoteAccounts.map((account) => ({
      account,
      badge: null,
      target: { kind: "starred", accountId: account.id } as MailboxScope,
    }));
    return buildSpec(
      scope.accountId ?? null,
      entries,
      { kind: "starred" },
      null,
    );
  }

  // 5. Archived (local archive)
  if (scope.kind === "archived") {
    let allUnread = 0;
    const entries = remoteAccounts.flatMap((account) => {
      const inbox = (foldersByAccount.get(account.id) ?? []).find(
        (f) => f.selectable && !f.hidden && !f.virtualSummary && f.role === "inbox",
      );
      if (!inbox) return [];
      allUnread += inbox.archivedUnreadCount;
      return [
        {
          account,
          badge: formatScopeCount(inbox.archivedUnreadCount, true),
          target: { kind: "archived", accountId: account.id } as MailboxScope,
        },
      ];
    });
    return buildSpec(
      scope.accountId ?? null,
      entries,
      { kind: "archived" },
      formatScopeCount(allUnread, true),
    );
  }

  // 6. Snoozed (omit 0-count accounts unless currently selected)
  if (scope.kind === "snoozed") {
    let total = 0;
    const entries = remoteAccounts.flatMap((account) => {
      const inbox = (foldersByAccount.get(account.id) ?? []).find(
        (f) => f.selectable && !f.hidden && !f.virtualSummary && f.role === "inbox",
      );
      if (!inbox) return [];
      const count = inbox.snoozedCount ?? 0;
      total += count;
      if (count === 0 && scope.accountId !== account.id) return [];
      return [
        {
          account,
          badge: formatScopeCount(count, true),
          target: { kind: "snoozed", accountId: account.id } as MailboxScope,
        },
      ];
    });
    return buildSpec(
      scope.accountId ?? null,
      entries,
      { kind: "snoozed" },
      formatScopeCount(total, true),
    );
  }

  // 7. Set aside (omit 0-count accounts unless currently selected)
  if (scope.kind === "setAside") {
    let total = 0;
    let totalUnread = 0;
    const entries = remoteAccounts.flatMap((account) => {
      const inbox = (foldersByAccount.get(account.id) ?? []).find(
        (f) => f.selectable && !f.hidden && !f.virtualSummary && f.role === "inbox",
      );
      if (!inbox) return [];
      const count = inbox.setAsideCount ?? 0;
      const unread = inbox.setAsideUnreadCount ?? 0;
      total += count;
      totalUnread += unread;
      if (count === 0 && scope.accountId !== account.id) return [];
      return [
        {
          account,
          badge: formatScopeCount(unread > 0 ? unread : count, true),
          target: { kind: "setAside", accountId: account.id } as MailboxScope,
        },
      ];
    });
    return buildSpec(
      scope.accountId ?? null,
      entries,
      { kind: "setAside" },
      formatScopeCount(totalUnread > 0 ? totalUnread : total, true),
    );
  }

  // 8. Drafts
  if (scope.kind === "drafts") {
    let total = 0;
    const entries = remoteAccounts.map((account) => {
      const count = draftCountsByAccount?.get(account.id) ?? 0;
      total += count;
      return {
        account,
        badge: draftCountsByAccount ? formatScopeCount(count, true) : null,
        target: { kind: "drafts", accountId: account.id } as MailboxScope,
      };
    });
    return buildSpec(
      scope.accountId ?? null,
      entries,
      { kind: "drafts" },
      draftCountsByAccount ? formatScopeCount(total, true) : null,
    );
  }

  // 9. Outbox (omit 0-count accounts unless currently selected)
  if (scope.kind === "outbox") {
    const countsByAccount = new Map<string, number>();
    for (const item of activeOutboxItems) {
      countsByAccount.set(
        item.accountId,
        (countsByAccount.get(item.accountId) ?? 0) + 1,
      );
    }
    let total = 0;
    const entries = remoteAccounts.flatMap((account) => {
      const count = countsByAccount.get(account.id) ?? 0;
      total += count;
      if (count === 0 && scope.accountId !== account.id) return [];
      return [
        {
          account,
          badge: formatScopeCount(count, true),
          target: { kind: "outbox", accountId: account.id } as MailboxScope,
        },
      ];
    });
    return buildSpec(
      scope.accountId ?? null,
      entries,
      { kind: "outbox" },
      formatScopeCount(total, true),
    );
  }

  return null;
}
