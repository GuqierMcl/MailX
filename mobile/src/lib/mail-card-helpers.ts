import type {
  EmailRecipients,
  EmailSummary,
  Folder,
  ListDensity,
  MailTag,
  PreviewLines,
  SelectedEmail,
  TagIndicatorStyle,
  ThreadGroup,
} from "@mailx/generated/accounts";

import {
  DARK_PALETTE,
  DEFAULT_TAG_COLOR_HEX,
  DEFAULT_TAG_COLOR_RGB,
  LIGHT_PALETTE,
  TAG_COLOR_PRESETS,
} from "@/theme/tokens";

export const MAX_ROW_TAG_DOTS = 4;

export interface ResolvedRowTags {
  primary: MailTag | null;
  overflow: number;
}

export interface ResolvedRowTagDisplay {
  mode: TagIndicatorStyle;
  primary: MailTag | null;
  dots: MailTag[];
  overflow: number;
}

/**
 * Mirrors Desktop `EmailRowTags`: keeps tag ordering, excludes `activeTagId`
 * inside that tag's own view, and returns at most one visible tag pill + `+N`.
 */
export function resolveRowTags(
  tagIds: readonly string[] | undefined,
  tagsById: ReadonlyMap<string, MailTag> | undefined,
  activeTagId?: string | null,
): ResolvedRowTags {
  if (!tagIds || tagIds.length === 0 || !tagsById || tagsById.size === 0) {
    return { primary: null, overflow: 0 };
  }
  const visible: MailTag[] = [];
  for (const id of tagIds) {
    if (activeTagId && id === activeTagId) continue;
    const tag = tagsById.get(id);
    if (tag) visible.push(tag);
  }
  if (visible.length === 0) {
    return { primary: null, overflow: 0 };
  }
  return {
    primary: visible[0],
    overflow: visible.length - 1,
  };
}

/**
 * Mirrors PR #863 3-way list tag indicator (`dotAndName` / `dotOnly` / `hidden`):
 * - `hidden`: omitted from mail lists (still shown in reading pane)
 * - `dotOnly`: up to 4 side-by-side colored dots + `+N`
 * - `dotAndName`: 1 borderless light-tinted micro-pill + `+N`
 */
export function resolveRowTagDisplay(
  tagIds: readonly string[] | undefined,
  tagsById: ReadonlyMap<string, MailTag> | undefined,
  activeTagId?: string | null,
  style: TagIndicatorStyle = "dotAndName",
): ResolvedRowTagDisplay {
  if (
    style === "hidden" ||
    !tagIds ||
    tagIds.length === 0 ||
    !tagsById ||
    tagsById.size === 0
  ) {
    return { mode: style, primary: null, dots: [], overflow: 0 };
  }
  const visible: MailTag[] = [];
  for (const id of tagIds) {
    if (activeTagId && id === activeTagId) continue;
    const tag = tagsById.get(id);
    if (tag) visible.push(tag);
  }
  if (visible.length === 0) {
    return { mode: style, primary: null, dots: [], overflow: 0 };
  }
  if (style === "dotOnly") {
    return {
      mode: "dotOnly",
      primary: null,
      dots: visible.slice(0, MAX_ROW_TAG_DOTS),
      overflow: Math.max(0, visible.length - MAX_ROW_TAG_DOTS),
    };
  }
  return {
    mode: "dotAndName",
    primary: visible[0],
    dots: [],
    overflow: visible.length - 1,
  };
}

export type TagCheckState = "checked" | "indeterminate" | "unchecked";

export interface TagTargetLike {
  id: string;
  tagIds?: readonly string[];
}

/** Picks the first unused tag preset color, cycling once all presets are used. */
export function nextTagColor(tags: readonly Pick<MailTag, "color">[]): string {
  const used = new Set(tags.map((tag) => tag.color.trim().toLowerCase()));
  for (const preset of TAG_COLOR_PRESETS) {
    if (!used.has(preset)) return preset;
  }
  return TAG_COLOR_PRESETS[tags.length % TAG_COLOR_PRESETS.length];
}

export function computeTagCheckState(
  tagId: string,
  targets: readonly TagTargetLike[],
): TagCheckState {
  if (targets.length === 0) return "unchecked";
  let hits = 0;
  for (const target of targets) {
    if (target.tagIds?.includes(tagId)) hits += 1;
  }
  if (hits === 0) return "unchecked";
  if (hits === targets.length) return "checked";
  return "indeterminate";
}

export function buildTagToggleDiff(
  tagId: string,
  targets: readonly TagTargetLike[],
): { addTagIds: string[]; removeTagIds: string[] } {
  const state = computeTagCheckState(tagId, targets);
  if (state === "checked") {
    return { addTagIds: [], removeTagIds: [tagId] };
  }
  return { addTagIds: [tagId], removeTagIds: [] };
}

export interface SidebarTagCountsDisplay {
  unreadText: string | null;
  totalText: string | null;
}

/**
 * Mirrors PR #863 dual-weight sidebar tag counts:
 * - unread > 0: emphasized unread + muted `/ total`
 * - unread === 0 && total > 0: muted total only
 * - total === 0: blank
 */
export function formatSidebarTagCounts(
  unreadCount: number,
  totalCount: number,
): SidebarTagCountsDisplay {
  if (totalCount <= 0) {
    return { unreadText: null, totalText: null };
  }
  if (unreadCount > 0) {
    return {
      unreadText: String(unreadCount),
      totalText: `/ ${totalCount}`,
    };
  }
  return {
    unreadText: null,
    totalText: String(totalCount),
  };
}

export function totalSetAsideCount(
  folders: readonly Folder[],
  accountId?: string | null,
): number {
  let total = 0;
  for (const folder of folders) {
    if (!folder.selectable || folder.role !== "inbox") continue;
    if (accountId && folder.accountId !== accountId) continue;
    total += folder.setAsideCount ?? 0;
  }
  return total;
}

export function totalSetAsideUnreadCount(
  folders: readonly Folder[],
  accountId?: string | null,
): number {
  let total = 0;
  for (const folder of folders) {
    if (!folder.selectable || folder.role !== "inbox") continue;
    if (accountId && folder.accountId !== accountId) continue;
    total += folder.setAsideUnreadCount ?? 0;
  }
  return total;
}

export function canSnoozeOrSetAside(
  email: Pick<EmailSummary, "folderId" | "localOnly" | "snoozedUntil">,
  foldersById: ReadonlyMap<string, Folder>,
  isSetAsideView = false,
): boolean {
  if (email.localOnly) return false;
  if (email.snoozedUntil || isSetAsideView) return true;
  const folder = foldersById.get(email.folderId);
  return folder?.role === "inbox";
}

export function parseHexRgb(
  color: string | null | undefined,
): { r: number; g: number; b: number } | null {
  if (!color) return null;
  const match = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(
    color.trim(),
  );
  if (!match) return null;
  return {
    r: parseInt(match[1], 16),
    g: parseInt(match[2], 16),
    b: parseInt(match[3], 16),
  };
}

function clampByte(v: number): number {
  return Math.max(0, Math.min(255, Math.round(v)));
}

function readableTintedText(
  rgb: { r: number; g: number; b: number },
  isDark: boolean,
): string {
  if (isDark) {
    // Lift toward white so deep blues/purples stay legible on dark surfaces.
    const r = clampByte(rgb.r + (255 - rgb.r) * 0.42);
    const g = clampByte(rgb.g + (255 - rgb.g) * 0.42);
    const b = clampByte(rgb.b + (255 - rgb.b) * 0.42);
    return `rgb(${r}, ${g}, ${b})`;
  }
  // Darken slightly so bright amber/cyan stay legible on white surfaces.
  const r = clampByte(rgb.r * 0.78);
  const g = clampByte(rgb.g * 0.78);
  const b = clampByte(rgb.b * 0.78);
  return `rgb(${r}, ${g}, ${b})`;
}

export interface TagPillColors {
  bg: string;
  text: string;
  dot: string;
}

export function getTagPillColors(color: string, isDark: boolean): TagPillColors {
  const rgb = parseHexRgb(color) ?? DEFAULT_TAG_COLOR_RGB;
  const dot = parseHexRgb(color) ? color.trim() : DEFAULT_TAG_COLOR_HEX;
  return {
    bg: isDark
      ? `rgba(${rgb.r}, ${rgb.g}, ${rgb.b}, 0.24)`
      : `rgba(${rgb.r}, ${rgb.g}, ${rgb.b}, 0.13)`,
    text: readableTintedText(rgb, isDark),
    dot,
  };
}

export interface AccountInlineColors {
  bar: string;
  text: string;
}

export function getAccountInlineColors(
  color: string | null | undefined,
  isDark: boolean,
  fallbackText: string,
): AccountInlineColors {
  const rgb = parseHexRgb(color);
  if (!rgb) {
    return {
      bar: isDark
        ? DARK_PALETTE.accountNeutralBar
        : LIGHT_PALETTE.accountNeutralBar,
      text: fallbackText,
    };
  }
  return {
    bar: color!.trim(),
    text: readableTintedText(rgb, isDark),
  };
}

export interface MailRowMetrics {
  paddingVertical: number;
  avatarSize: number;
  mailboxBadgeSize: number;
  contentGap: number;
  previewLinesCount: number;
  previewMinHeight: number;
}

export function getMailRowMetrics(
  density: ListDensity,
  previewLines: PreviewLines,
): MailRowMetrics {
  const previewLinesCount =
    previewLines === "none"
      ? 0
      : previewLines === "one"
        ? 1
        : previewLines === "three"
          ? 3
          : 2;

  const densitySpec =
    density === "compact"
      ? {
          paddingVertical: 7,
          avatarSize: 34,
          mailboxBadgeSize: 16,
          contentGap: 1.5,
        }
      : density === "comfortable"
        ? {
            paddingVertical: 13,
            avatarSize: 40,
            mailboxBadgeSize: 18,
            contentGap: 4,
          }
        : {
            paddingVertical: 10,
            avatarSize: 38,
            mailboxBadgeSize: 18,
            contentGap: 2.5,
          };

  return {
    ...densitySpec,
    previewLinesCount,
    previewMinHeight: previewLinesCount * 18,
  };
}

/**
 * Desktop divider rule (`docs/architecture/ui-design.md`): draw a subtle inset
 * divider between two adjacent rows only when `listDividers` is on, the next
 * item is another row (not a date header or list end), and neither adjacent
 * row is currently selected.
 */
export function shouldShowRowDivider(opts: {
  listDividers: boolean;
  currentSelected: boolean;
  nextIsRow: boolean;
  nextSelected: boolean;
}): boolean {
  return (
    opts.listDividers &&
    opts.nextIsRow &&
    !opts.currentSelected &&
    !opts.nextSelected
  );
}

export interface SentRecipientParts {
  full: string;
  prefix: string;
  primaryName: string;
  suffix: string;
}

const SENTINEL = "\u0000";

/**
 * Formats Sent-folder recipient summaries into `{ prefix, primaryName, suffix }`
 * so search highlighting only highlights the actual recipient name, never
 * localized boilerplate such as `"致："` or `"To: "`.
 */
export function formatSentRecipientsLabel(
  to: EmailRecipients,
  labels: {
    noRecipients: string;
    single: (name: string) => string;
    many: (name: string, total: number, more: number) => string;
  },
): SentRecipientParts {
  const first = to.addresses[0];
  if (!first) {
    return {
      full: labels.noRecipients,
      prefix: labels.noRecipients,
      primaryName: "",
      suffix: "",
    };
  }
  const primaryName = first.name?.trim() || first.address || labels.noRecipients;
  const template =
    to.total > 1
      ? labels.many(SENTINEL, to.total, to.total - 1)
      : labels.single(SENTINEL);
  const idx = template.indexOf(SENTINEL);
  if (idx < 0) {
    return {
      full: template,
      prefix: template,
      primaryName: "",
      suffix: "",
    };
  }
  const prefix = template.slice(0, idx);
  const suffix = template.slice(idx + SENTINEL.length);
  return {
    full: `${prefix}${primaryName}${suffix}`,
    prefix,
    primaryName,
    suffix,
  };
}

export interface ThreadParticipantDisplayItem {
  key: string;
  label: string;
  hasUnread: boolean;
  insertEllipsisBefore: boolean;
}

export interface ResolvedThreadParticipants {
  items: ThreadParticipantDisplayItem[];
  trailingEllipsis: boolean;
}

/**
 * Resolves the avatar label & color seed for a mail list row.
 * - Sent folder: leads with the primary recipient.
 * - Non-sent collapsed conversation: leads with `threadGroup.counterpart`
 *   (newest external participant) so replying doesn't turn every avatar into self.
 * - Single message: leads with `email.from`.
 */
export function resolveRowCounterpart(
  email: EmailSummary,
  isSentFolder: boolean,
): { label: string; seed: string; address: string | null } {
  if (isSentFolder && email.to.addresses.length > 0) {
    const primary = email.to.addresses[0];
    const label = primary.name?.trim() || primary.address || "(Unknown)";
    return {
      label,
      seed: primary.address || label,
      address: primary.address?.trim() || null,
    };
  }
  if (email.threadGroup?.counterpart) {
    const cp = email.threadGroup.counterpart;
    const label = cp.name?.trim() || cp.address || "(Unknown)";
    return {
      label,
      seed: cp.address || label,
      address: cp.address?.trim() || null,
    };
  }
  const label = email.from?.name?.trim() || email.from?.address || "(Unknown)";
  return {
    label,
    seed: email.from?.address || label,
    address: email.from?.address?.trim() || null,
  };
}

/**
 * Mirrors Desktop `EmailCard`'s participant chain for a collapsed thread row:
 * picks up to 3 participants (`[first, ...last2]` when > 3) and marks where an
 * ellipsis separates hidden middle participants.
 */
export function resolveThreadParticipants(
  threadGroup: ThreadGroup | null | undefined,
  meLabel: string,
): ResolvedThreadParticipants | null {
  if (!threadGroup || threadGroup.participants.length === 0) {
    return null;
  }
  const picked =
    threadGroup.participants.length > 3
      ? [threadGroup.participants[0], ...threadGroup.participants.slice(-2)]
      : threadGroup.participants;
  const hasMore = threadGroup.participantCount > picked.length;
  const items: ThreadParticipantDisplayItem[] = picked.map((p, idx) => ({
    key: `${idx}:${p.isSelf ? "self" : p.address.toLowerCase()}`,
    label: p.isSelf ? meLabel : p.name?.trim() || p.address || "(Unknown)",
    hasUnread: p.hasUnread,
    insertEllipsisBefore: hasMore && picked.length > 1 && idx === 1,
  }));
  return {
    items,
    trailingEllipsis: hasMore && picked.length <= 1,
  };
}

/**
 * Returns all in-scope messages represented by a single list row (a collapsed
 * conversation row expands to `threadGroup.members`; single rows project to 1 item).
 */
export function resolveRowMembers(email: EmailSummary): SelectedEmail[] {
  if (email.threadGroup && email.threadGroup.members.length > 0) {
    return email.threadGroup.members;
  }
  return [
    {
      id: email.id,
      accountId: email.accountId,
      folderId: email.folderId,
      isRead: email.isRead,
      isStarred: email.isStarred,
      archived: email.archived,
      localOnly: email.localOnly,
      snoozed: Boolean(email.snoozedUntil),
      tagIds: email.tagIds,
      senderAddress: email.from?.address,
    },
  ];
}

/** Whether every in-scope member represented by a list row is currently selected. */
export function isRowSelected(
  selectedIds: ReadonlySet<string>,
  email: EmailSummary,
): boolean {
  const members = resolveRowMembers(email);
  return members.length > 0 && members.every((m) => selectedIds.has(m.id));
}

/** Toggles selection for all in-scope members of a list row. */
export function toggleRowSelectionIds(
  selectedIds: ReadonlySet<string>,
  email: EmailSummary,
): Set<string> {
  const next = new Set(selectedIds);
  const members = resolveRowMembers(email);
  if (isRowSelected(selectedIds, email)) {
    for (const member of members) {
      next.delete(member.id);
    }
  } else {
    for (const member of members) {
      next.add(member.id);
    }
  }
  return next;
}

/** Collects up to `limit` unique in-scope member IDs across the listed rows. */
export function selectAllRowMemberIds(
  emails: readonly EmailSummary[],
  limit = 500,
): Set<string> {
  const next = new Set<string>();
  for (const email of emails) {
    for (const member of resolveRowMembers(email)) {
      if (next.size >= limit) return next;
      next.add(member.id);
    }
  }
  return next;
}

/** Keep only previously selected members present in the current loaded rows. */
export function retainSelectedIds(
  emails: readonly EmailSummary[],
  selectedIds: Set<string>,
): Set<string> {
  if (!selectedIds.size) return selectedIds;
  const members = collectSelectedMembers(emails, selectedIds);
  if (members.length === selectedIds.size) return selectedIds;
  return new Set(members.map((member) => member.id));
}

/** Collects unique selected `SelectedEmail` entries across the listed rows. */
export function collectSelectedMembers(
  emails: readonly EmailSummary[],
  selectedIds: ReadonlySet<string>,
): SelectedEmail[] {
  const seen = new Set<string>();
  const selected: SelectedEmail[] = [];
  for (const email of emails) {
    for (const member of resolveRowMembers(email)) {
      if (selectedIds.has(member.id) && !seen.has(member.id)) {
        seen.add(member.id);
        selected.push(member);
      }
    }
  }
  return selected;
}
