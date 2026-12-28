import type { Folder, FolderRole } from "@mailx/generated/accounts";

export interface FolderTreeNode {
  folder: Folder;
  children: FolderTreeNode[];
  /**
   * Unread count of this folder and every visible descendant (used when collapsed).
   * Junk, trash, drafts, sent, and virtual summary folders are excluded.
   */
  unreadWithChildren: number;
  /** Whether junk mail inside this folder or below it has unread messages. */
  junkUnread: boolean;
  countsKnown: boolean;
}

export interface PartitionedFolderTree {
  visible: FolderTreeNode[];
  hiddenCount: number;
}

export const UNCOUNTED_ROLES: ReadonlySet<FolderRole> = new Set([
  "junk",
  "trash",
  "drafts",
  "sent",
]);

const ROLE_ORDER: readonly FolderRole[] = [
  "inbox",
  "drafts",
  "sent",
  "archive",
  "junk",
  "trash",
  "other",
];

const folderNameCollator = new Intl.Collator("zh-CN", { numeric: true });

export function countsUnread(folder: Folder): boolean {
  return (
    folder.selectable &&
    !UNCOUNTED_ROLES.has(folder.role) &&
    !folder.virtualSummary
  );
}

export function countedUnread(folder: Folder): number {
  return countsUnread(folder) ? folder.unreadCount : 0;
}

function compareFolders(a: Folder, b: Folder): number {
  if (a.sortOrder != null && b.sortOrder != null && a.sortOrder !== b.sortOrder) {
    return a.sortOrder - b.sortOrder;
  }
  if (a.sortOrder != null) return -1;
  if (b.sortOrder != null) return 1;
  return (
    ROLE_ORDER.indexOf(a.role) - ROLE_ORDER.indexOf(b.role) ||
    folderNameCollator.compare(a.name, b.name)
  );
}

/**
 * Splits one account's folders into a visible nested tree matching desktop's
 * `partitionFolderTree` rules:
 * - Orphan `parentId` folders are promoted to root instead of dropped.
 * - Hidden folders (and their descendants) are omitted unless an inbox lives
 *   inside the subtree, so hidden subtrees never inflate collapsed totals.
 */
export function partitionFolderTree(folders: Folder[]): PartitionedFolderTree {
  const ids = new Set(folders.map((folder) => folder.id));
  const byParent = new Map<string | null, Folder[]>();
  for (const folder of folders) {
    const parent =
      folder.parentId && ids.has(folder.parentId) ? folder.parentId : null;
    const list = byParent.get(parent);
    if (list) {
      list.push(folder);
    } else {
      byParent.set(parent, [folder]);
    }
  }

  const hasInboxInSubtree = (folder: Folder): boolean =>
    folder.role === "inbox" ||
    (byParent.get(folder.id) ?? []).some(hasInboxInSubtree);

  let hiddenCount = 0;

  const buildVisible = (parent: string | null): FolderTreeNode[] => {
    const siblings = (byParent.get(parent) ?? []).slice().sort(compareFolders);
    const result: FolderTreeNode[] = [];
    for (const folder of siblings) {
      if (folder.hidden && !hasInboxInSubtree(folder)) {
        hiddenCount += 1;
        continue;
      }
      const children = buildVisible(folder.id);
      result.push({
        folder,
        children,
        unreadWithChildren:
          countedUnread(folder) +
          children.reduce((sum, child) => sum + child.unreadWithChildren, 0),
        junkUnread:
          (folder.role === "junk" &&
            folder.selectable &&
            folder.countsKnown &&
            folder.unreadCount > 0) ||
          children.some((child) => child.junkUnread),
        countsKnown:
          (!countsUnread(folder) || folder.countsKnown) &&
          children.every((child) => child.countsKnown),
      });
    }
    return result;
  };

  return {
    visible: buildVisible(null),
    hiddenCount,
  };
}

/**
 * Returns ancestor folder IDs from nearest parent upward so selecting a nested
 * subfolder automatically opens its parent nodes. Guards against cycles.
 */
export function findAncestorFolderIds(
  folders: readonly Folder[],
  targetFolderId: string,
): string[] {
  const byId = new Map(folders.map((f) => [f.id, f]));
  const target = byId.get(targetFolderId);
  if (!target) return [];

  const ancestors: string[] = [];
  const seen = new Set<string>([target.id]);
  let parentId = target.parentId;
  while (parentId && !seen.has(parentId)) {
    seen.add(parentId);
    const parent = byId.get(parentId);
    if (!parent || parent.accountId !== target.accountId) break;
    ancestors.push(parent.id);
    parentId = parent.parentId;
  }
  return ancestors;
}

export type AccountFolderIconName =
  | "file-tray-outline"
  | "paper-plane-outline"
  | "alert-circle-outline"
  | "trash-outline"
  | "folder-outline";

/**
 * Desktop disambiguation rule (ui-design.md):
 * Inbox, Sent, Junk, and Trash use unified role icons inside an account tree;
 * server Drafts and Archive folders use the generic folder icon so they never
 * collide visually with MailX's top-level local Drafts and Archive views.
 */
export function accountFolderIcon(role: FolderRole): AccountFolderIconName {
  switch (role) {
    case "inbox":
      return "file-tray-outline";
    case "sent":
      return "paper-plane-outline";
    case "junk":
      return "alert-circle-outline";
    case "trash":
      return "trash-outline";
    case "drafts":
    case "archive":
    default:
      return "folder-outline";
  }
}

/**
 * Desktop disambiguation rule (ui-design.md):
 * Inbox, Sent, Junk, and Trash use unified localized names; server Drafts and
 * Archive folders keep their original server name to avoid clashing with
 * MailX's top-level local Drafts and Archive views.
 */
export function accountFolderLabel(
  folder: Folder,
  t: (key: string, opts?: Record<string, unknown>) => string,
): string {
  switch (folder.role) {
    case "inbox":
      return t("mail:nav.inbox", { defaultValue: "Inbox" });
    case "sent":
      return t("mail:nav.sent", { defaultValue: "Sent" });
    case "junk":
      return t("mail:nav.junk", { defaultValue: "Junk" });
    case "trash":
      return t("mail:nav.trash", { defaultValue: "Trash" });
    case "drafts":
    case "archive":
    default:
      return folder.name;
  }
}

export function pinnedFolderLabel(
  folder: Folder,
  t: (key: string, opts?: Record<string, unknown>) => string,
): string {
  const alias = folder.pinnedAlias?.trim();
  return alias && alias.length > 0 ? alias : accountFolderLabel(folder, t);
}

export interface FlattenedDestinationFolder {
  folder: Folder;
  depth: number;
  isCurrent: boolean;
}

/**
 * Depth-first flattens visible folders for the Move-to-folder bottom sheet,
 * preserving tree indentation while descending through non-selectable
 * namespace containers to reach selectable descendants.
 */
export function flattenMoveDestinationFolders(
  folders: Folder[],
  excludeFolderId?: string | null,
): FlattenedDestinationFolder[] {
  const { visible } = partitionFolderTree(folders);
  const out: FlattenedDestinationFolder[] = [];
  const walk = (nodes: FolderTreeNode[], depth: number) => {
    for (const node of nodes) {
      if (node.folder.selectable) {
        out.push({
          folder: node.folder,
          depth,
          isCurrent: Boolean(
            excludeFolderId && node.folder.id === excludeFolderId,
          ),
        });
      }
      if (node.children.length > 0) {
        walk(node.children, node.folder.selectable ? depth + 1 : depth);
      }
    }
  };
  walk(visible, 0);
  return out;
}
