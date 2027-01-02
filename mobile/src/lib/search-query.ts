import type {
  ArchiveMode,
  EmailListQuery,
  EmailSummary,
  Folder,
  MailSettings,
} from "@mailx/generated/accounts";

import type { MailboxScope } from "@/state/app-context";

export function effectiveAccountArchiveMode(
  accountId: string,
  mailSettings?: Pick<MailSettings, "archiveMode" | "accountArchiveModes"> | null,
): ArchiveMode {
  return (
    mailSettings?.accountArchiveModes?.[accountId.toLowerCase()] ??
    mailSettings?.accountArchiveModes?.[accountId] ??
    mailSettings?.archiveMode ??
    "local"
  );
}

export function isArchivedOrInArchiveFolder(
  email: Pick<EmailSummary, "archived" | "folderId"> & { localOnly?: boolean },
  folders: readonly Pick<
    Folder,
    "id" | "origin" | "selectable" | "role" | "serverArchiveTarget" | "allMail"
  >[],
  inServerArchiveView = false,
): boolean {
  if (email.localOnly) return false;
  if (email.archived) return true;
  const folder = folders.find((f) => f.id === email.folderId);
  if (!folder || folder.origin !== "remote" || !folder.selectable) {
    return false;
  }
  return (
    folder.role === "archive" ||
    (inServerArchiveView && Boolean(folder.serverArchiveTarget))
  );
}

export type SearchScopeMode = "all" | "current";

export interface MailListFilters {
  unreadOnly: boolean;
  starredOnly: boolean;
  hasAttachmentOnly: boolean;
  tagIds: string[];
}

export const EMPTY_MAIL_LIST_FILTERS: MailListFilters = {
  unreadOnly: false,
  starredOnly: false,
  hasAttachmentOnly: false,
  tagIds: [],
};

export function sanitizeMailListFiltersForScope(
  filters: MailListFilters,
  scope: MailboxScope,
): MailListFilters {
  const excludedTagId = scope.kind === "tag" ? scope.tagId : null;
  const dedupedTags: string[] = [];
  for (const id of filters.tagIds) {
    if (!id || id === excludedTagId || dedupedTags.includes(id)) continue;
    dedupedTags.push(id);
  }
  return {
    unreadOnly: scope.kind === "unread" ? false : filters.unreadOnly,
    starredOnly: scope.kind === "starred" ? false : filters.starredOnly,
    hasAttachmentOnly: filters.hasAttachmentOnly,
    tagIds: dedupedTags,
  };
}

export function countActiveMailListFilters(
  filters: MailListFilters,
  scope: MailboxScope,
): number {
  const s = sanitizeMailListFiltersForScope(filters, scope);
  return (
    (s.unreadOnly ? 1 : 0) +
    (s.starredOnly ? 1 : 0) +
    (s.hasAttachmentOnly ? 1 : 0) +
    s.tagIds.length
  );
}

export function toggleMailFilterTagId(
  tagIds: readonly string[],
  tagId: string,
): string[] {
  if (tagIds.includes(tagId)) {
    return tagIds.filter((id) => id !== tagId);
  }
  return [...tagIds, tagId];
}

export const DEFAULT_SEARCH_PAGE_SIZE = 40;
export const MAX_RECENT_SEARCHES = 10;
export const MAX_RECENT_QUERY_LENGTH = 120;

export function normalizeRecentSearchQuery(raw: string): string {
  return raw.trim().slice(0, MAX_RECENT_QUERY_LENGTH).trim();
}

export function recordRecentSearchPure(
  existing: readonly string[],
  rawQuery: string,
): string[] {
  const normalized = normalizeRecentSearchQuery(rawQuery);
  if (!normalized) return [...existing];
  const lower = normalized.toLowerCase();
  const deduped = existing.filter(
    (entry) => entry.trim().toLowerCase() !== lower,
  );
  return [normalized, ...deduped].slice(0, MAX_RECENT_SEARCHES);
}

export function removeRecentSearchPure(
  existing: readonly string[],
  target: string,
): string[] {
  const lower = target.trim().toLowerCase();
  return existing.filter((entry) => entry.trim().toLowerCase() !== lower);
}

export function defaultSearchScopeMode(scope: MailboxScope): SearchScopeMode {
  if (
    scope.kind === "unifiedInbox" ||
    (scope.kind === "unified" && scope.role === "inbox") ||
    scope.kind === "outbox"
  ) {
    return "all";
  }
  return "current";
}

export function isDraftsSearchScope(
  scope: MailboxScope,
  scopeMode: SearchScopeMode,
): boolean {
  return scopeMode === "current" && scope.kind === "drafts";
}

export function resolveScopeDisplayTitle(
  scope: MailboxScope,
  t: (key: string, opts?: Record<string, unknown>) => string,
): string {
  if (scope.kind === "unifiedInbox") {
    return t("mail:nav.inbox", { defaultValue: "Inbox" });
  }
  if (scope.kind === "unified") {
    if (scope.role === "inbox") {
      return t("mail:nav.inbox", { defaultValue: "Inbox" });
    }
    if (scope.role === "sent") {
      return t("mail:nav.sent", { defaultValue: "Sent" });
    }
    if (scope.role === "junk") {
      return t("mail:nav.junk", { defaultValue: "Junk" });
    }
    return t("mail:nav.trash", { defaultValue: "Trash" });
  }
  if (scope.kind === "unread") {
    return t("mail:nav.unread", { defaultValue: "Unread" });
  }
  if (scope.kind === "starred") {
    return t("mail:nav.starred", { defaultValue: "Starred" });
  }
  if (scope.kind === "snoozed") {
    return t("mail:nav.snoozed", { defaultValue: "Snoozed" });
  }
  if (scope.kind === "setAside") {
    return t("mail:nav.setAside", { defaultValue: "Set aside" });
  }
  if (scope.kind === "archived") {
    return t("mail:nav.archived", { defaultValue: "Archive" });
  }
  if (scope.kind === "drafts") {
    return t("mail:nav.drafts", { defaultValue: "Drafts" });
  }
  if (scope.kind === "outbox") {
    return t("mail:outbox", { defaultValue: "Outbox" });
  }
  if (scope.kind === "tag") {
    return scope.tagName;
  }
  return scope.folderName;
}

export function buildScopedEmailListQuery(args: {
  scope: MailboxScope;
  text?: string | null;
  unreadOnly?: boolean;
  starredOnly?: boolean;
  hasAttachmentOnly?: boolean;
  tagIds?: readonly string[];
  groupConversations?: boolean;
  serverArchive?: boolean;
  serverArchiveAccountIds?: readonly string[] | null;
  limit?: number;
}): Omit<EmailListQuery, "cursor"> {
  const {
    scope,
    unreadOnly = false,
    starredOnly = false,
    hasAttachmentOnly = false,
    tagIds,
    groupConversations = false,
    serverArchive = false,
    serverArchiveAccountIds = null,
    limit = DEFAULT_SEARCH_PAGE_SIZE,
  } = args;
  const trimmedText = args.text?.trim() ?? "";
  const hasSearch = trimmedText.length > 0;
  const excludedTagId = scope.kind === "tag" ? scope.tagId : null;
  const extraTagIds: string[] = [];
  if (tagIds) {
    for (const id of tagIds) {
      if (!id || id === excludedTagId || extraTagIds.includes(id)) continue;
      extraTagIds.push(id);
    }
  }

  const q: Omit<EmailListQuery, "cursor"> = {
    accountIds: null,
    folderId: null,
    folderRole: null,
    excludeFolderRoles: [],
    archive: null,
    text: hasSearch ? trimmedText : null,
    unread: unreadOnly ? true : null,
    keepIds: [],
    starred: starredOnly ? true : null,
    ...(extraTagIds.length > 0 ? { tagIds: extraTagIds } : {}),
    hasAttachment: hasAttachmentOnly ? true : null,
    fromAddress: null,
    groupSenders: false,
    ...(groupConversations && !hasSearch ? { groupConversations: true } : {}),
    receivedAfter: null,
    receivedBefore: null,
    limit,
  };

  if (scope.kind === "unifiedInbox") {
    q.folderRole = "inbox";
    if (hasSearch) {
      q.archive = "include";
      q.snooze = "include";
      q.setAside = "include";
    }
  } else if (scope.kind === "unified") {
    q.folderRole = scope.role;
    if (hasSearch) {
      q.archive = "include";
      q.snooze = "include";
      q.setAside = "include";
    }
  } else if (scope.kind === "unread") {
    q.accountIds = scope.accountId ? [scope.accountId] : null;
    q.unread = true;
    q.excludeFolderRoles = ["junk", "trash", "drafts", "sent"];
    q.archive = "exclude";
    q.snooze = "exclude";
    q.setAside = "exclude";
    q.blocked = "exclude";
  } else if (scope.kind === "starred") {
    q.accountIds = scope.accountId ? [scope.accountId] : null;
    q.starred = true;
    q.excludeFolderRoles = ["trash", "junk"];
    q.archive = "include";
    q.snooze = "include";
    q.setAside = "include";
  } else if (scope.kind === "snoozed") {
    q.folderRole = "inbox";
    q.accountIds = scope.accountId ? [scope.accountId] : null;
    q.snooze = "only";
    q.archive = null;
  } else if (scope.kind === "setAside") {
    q.folderRole = "inbox";
    q.accountIds = scope.accountId ? [scope.accountId] : null;
    q.setAside = "only";
    q.archive = null;
  } else if (scope.kind === "archived") {
    if (serverArchive) {
      q.serverArchive = true;
      q.archive = null;
      q.accountIds = scope.accountId
        ? [scope.accountId]
        : serverArchiveAccountIds && serverArchiveAccountIds.length > 0
          ? [...serverArchiveAccountIds]
          : null;
    } else {
      q.archive = "only";
      q.accountIds = scope.accountId ? [scope.accountId] : null;
    }
  } else if (scope.kind === "tag") {
    q.tagId = scope.tagId;
    q.archive = "include";
    q.snooze = "include";
    q.setAside = "include";
    q.excludeFolderRoles = ["trash", "junk"];
  } else if (scope.kind === "folder") {
    q.accountIds = [scope.accountId];
    q.folderId = scope.folderId;
    if (hasSearch) {
      q.archive = "include";
      q.setAside = "include";
    }
  }

  return q;
}

export function buildSearchEmailQuery(args: {
  scope: MailboxScope;
  scopeMode: SearchScopeMode;
  text: string;
  unreadOnly: boolean;
  starredOnly: boolean;
  hasAttachmentOnly: boolean;
  tagIds?: readonly string[];
  serverArchive?: boolean;
  serverArchiveAccountIds?: readonly string[] | null;
  limit?: number;
}): Omit<EmailListQuery, "cursor"> {
  const {
    scope,
    scopeMode,
    unreadOnly,
    starredOnly,
    hasAttachmentOnly,
    tagIds,
    serverArchive = false,
    serverArchiveAccountIds = null,
    limit = DEFAULT_SEARCH_PAGE_SIZE,
  } = args;
  const trimmedText = args.text.trim();
  const normalizedTagIds =
    tagIds && tagIds.length > 0 ? Array.from(new Set(tagIds)) : [];

  if (
    scopeMode === "all" ||
    scope.kind === "outbox" ||
    scope.kind === "drafts"
  ) {
    return {
      accountIds: null,
      folderId: null,
      folderRole: null,
      excludeFolderRoles: ["junk", "trash"],
      archive: "include",
      snooze: "include",
      setAside: "include",
      text: trimmedText || null,
      unread: unreadOnly ? true : null,
      keepIds: [],
      starred: starredOnly ? true : null,
      ...(normalizedTagIds.length > 0 ? { tagIds: normalizedTagIds } : {}),
      hasAttachment: hasAttachmentOnly ? true : null,
      fromAddress: null,
      groupSenders: false,
      receivedAfter: null,
      receivedBefore: null,
      limit,
    };
  }

  const scoped = buildScopedEmailListQuery({
    scope,
    text: trimmedText || null,
    unreadOnly,
    serverArchive,
    serverArchiveAccountIds,
    limit,
  });

  // Inside search, include archived, snoozed & set-aside items when searching Inbox/Unified/Folder
  if (
    scope.kind === "unifiedInbox" ||
    scope.kind === "unified" ||
    scope.kind === "folder"
  ) {
    scoped.archive = "include";
    scoped.setAside = "include";
    if (scope.kind !== "folder") {
      scoped.snooze = "include";
    }
  }
  if (unreadOnly) scoped.unread = true;
  if (starredOnly) scoped.starred = true;
  if (hasAttachmentOnly) scoped.hasAttachment = true;
  if (normalizedTagIds.length > 0) {
    scoped.tagIds = normalizedTagIds;
  }

  return scoped;
}
