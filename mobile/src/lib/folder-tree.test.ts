import { describe, expect, test } from "bun:test";

import type { Folder, FolderRole } from "@mailx/generated/accounts";

import {
  ARCHIVED_AT_START,
  accountFolderIcon,
  accountFolderLabel,
  archivedItemToken,
  countedUnread,
  countsUnread,
  findAncestorFolderIds,
  flattenMoveDestinationFolders,
  partitionFolderTree,
  pinnedFolderLabel,
  resolveAccountRootEntries,
} from "./folder-tree";

function makeFolder(
  id: string,
  name: string,
  role: FolderRole,
  overrides: Partial<Folder> = {},
): Folder {
  return {
    id,
    accountId: "acc-1",
    parentId: null,
    name,
    role,
    origin: "remote",
    selectable: true,
    countsKnown: true,
    unreadCount: 0,
    totalCount: 0,
    archivedCount: 0,
    archivedUnreadCount: 0,
    ...overrides,
  };
}

describe("countsUnread & countedUnread", () => {
  test("excludes junk, trash, drafts, sent, non-selectable, and virtualSummary", () => {
    expect(countsUnread(makeFolder("1", "INBOX", "inbox", { unreadCount: 3 }))).toBe(true);
    expect(countedUnread(makeFolder("1", "INBOX", "inbox", { unreadCount: 3 }))).toBe(3);

    expect(countsUnread(makeFolder("2", "Junk", "junk", { unreadCount: 5 }))).toBe(false);
    expect(countsUnread(makeFolder("3", "Trash", "trash", { unreadCount: 2 }))).toBe(false);
    expect(countsUnread(makeFolder("4", "Drafts", "drafts", { unreadCount: 1 }))).toBe(false);
    expect(countsUnread(makeFolder("5", "Sent", "sent", { unreadCount: 4 }))).toBe(false);
    expect(
      countsUnread(makeFolder("6", "All Mail", "other", { virtualSummary: true, unreadCount: 9 })),
    ).toBe(false);
    expect(
      countsUnread(makeFolder("7", "Container", "other", { selectable: false, unreadCount: 9 })),
    ).toBe(false);
    expect(countedUnread(makeFolder("2", "Junk", "junk", { unreadCount: 5 }))).toBe(0);
  });
});

describe("partitionFolderTree", () => {
  test("sorts by sortOrder first, then ROLE_ORDER, then localized name", () => {
    const folders: Folder[] = [
      makeFolder("f-z", "Zeta", "other"),
      makeFolder("f-trash", "Deleted Items", "trash"),
      makeFolder("f-sent", "Sent Messages", "sent"),
      makeFolder("f-inbox", "INBOX", "inbox"),
      makeFolder("f-a", "Alpha", "other"),
      makeFolder("f-custom-top", "PinnedTop", "other", { sortOrder: 0 }),
    ];

    const { visible } = partitionFolderTree(folders);
    expect(visible.map((n) => n.folder.id)).toEqual([
      "f-custom-top",
      "f-inbox",
      "f-sent",
      "f-trash",
      "f-a",
      "f-z",
    ]);
  });

  test("rolls up nested unread totals, propagates junkUnread, and omits hidden subtrees", () => {
    const folders: Folder[] = [
      makeFolder("work", "Work", "other", { unreadCount: 2 }),
      makeFolder("work-sub", "Sub", "other", { parentId: "work", unreadCount: 4 }),
      makeFolder("work-junk", "SpamSub", "junk", { parentId: "work", unreadCount: 7 }),
      makeFolder("hidden-root", "Secret", "other", { hidden: true, unreadCount: 10 }),
      makeFolder("hidden-child", "SecretChild", "other", {
        parentId: "hidden-root",
        unreadCount: 5,
      }),
      makeFolder("orphan", "Orphan", "other", { parentId: "missing-parent", unreadCount: 1 }),
    ];

    const { visible, hiddenCount } = partitionFolderTree(folders);
    expect(hiddenCount).toBe(1);
    expect(visible.map((n) => n.folder.id)).toEqual(["orphan", "work"]);

    const workNode = visible.find((n) => n.folder.id === "work");
    expect(workNode?.unreadWithChildren).toBe(6); // 2 + 4, excluding junk (7)
    expect(workNode?.junkUnread).toBe(true);
    expect(workNode?.children.length).toBe(2);
  });
});

describe("accountFolderLabel, accountFolderIcon & findAncestorFolderIds", () => {
  const t = (key: string) => {
    const map: Record<string, string> = {
      "mail:nav.inbox": "收件箱",
      "mail:nav.sent": "已发送",
      "mail:nav.junk": "垃圾邮件",
      "mail:nav.trash": "已删除",
    };
    return map[key] ?? key;
  };

  test("localizes inbox/sent/junk/trash while keeping server names for drafts/archive", () => {
    expect(accountFolderLabel(makeFolder("1", "INBOX", "inbox"), t)).toBe("收件箱");
    expect(accountFolderLabel(makeFolder("2", "Sent Messages", "sent"), t)).toBe("已发送");
    expect(accountFolderLabel(makeFolder("3", "Spam", "junk"), t)).toBe("垃圾邮件");
    expect(accountFolderLabel(makeFolder("4", "Deleted", "trash"), t)).toBe("已删除");
    expect(accountFolderLabel(makeFolder("5", "Drafts", "drafts"), t)).toBe("Drafts");
    expect(accountFolderLabel(makeFolder("6", "Archive", "archive"), t)).toBe("Archive");

    expect(accountFolderIcon("inbox")).toBe("file-tray-outline");
    expect(accountFolderIcon("drafts")).toBe("folder-outline");
    expect(accountFolderIcon("archive")).toBe("folder-outline");
  });

  test("uses custom pinnedAlias when set", () => {
    const folder = makeFolder("1", "INBOX", "inbox", { pinnedAlias: "主收件" });
    expect(pinnedFolderLabel(folder, t)).toBe("主收件");
  });

  test("finds ancestor folder IDs and guards against parent cycles", () => {
    const folders: Folder[] = [
      makeFolder("a", "A", "other"),
      makeFolder("b", "B", "other", { parentId: "a" }),
      makeFolder("c", "C", "other", { parentId: "b" }),
      makeFolder("cyc1", "Cyc1", "other", { parentId: "cyc2" }),
      makeFolder("cyc2", "Cyc2", "other", { parentId: "cyc1" }),
    ];

    expect(findAncestorFolderIds(folders, "c")).toEqual(["b", "a"]);
    expect(findAncestorFolderIds(folders, "cyc1")).toEqual(["cyc2"]);
  });

  test("flattenMoveDestinationFolders preserves depth, marks current folder, and descends non-selectable parents", () => {
    const folders: Folder[] = [
      makeFolder("inbox", "INBOX", "inbox"),
      makeFolder("ns", "Labels", "other", { selectable: false }),
      makeFolder("proj", "Projects", "other", { parentId: "ns" }),
      makeFolder("proj-sub", "Q4", "other", { parentId: "proj" }),
    ];

    const flattened = flattenMoveDestinationFolders(folders, "inbox");
    expect(
      flattened.map((item) => ({
        id: item.folder.id,
        depth: item.depth,
        isCurrent: item.isCurrent,
      })),
    ).toEqual([
      { id: "inbox", depth: 0, isCurrent: true },
      { id: "proj", depth: 0, isCurrent: false },
      { id: "proj-sub", depth: 1, isCurrent: false },
    ]);
  });
});

describe("resolveAccountRootEntries", () => {
  test("places virtual Archived right after Inbox by default, or at __start__, or after a custom root folder", () => {
    const folders: Folder[] = [
      makeFolder("inbox", "INBOX", "inbox"),
      makeFolder("sent", "Sent", "sent"),
      makeFolder("trash", "Trash", "trash"),
      makeFolder("work", "Work", "other"),
    ];
    const part = partitionFolderTree(folders);

    // Default: right after inbox
    const def = resolveAccountRootEntries(
      "acc-1",
      part.visible,
      part.fullRootFolders,
      folders,
    );
    expect(def.map((e) => e.key)).toEqual([
      "inbox",
      archivedItemToken("acc-1"),
      "sent",
      "trash",
      "work",
    ]);

    // Before all root folders
    const atStart = resolveAccountRootEntries(
      "acc-1",
      part.visible,
      part.fullRootFolders,
      folders,
      ARCHIVED_AT_START,
    );
    expect(atStart.map((e) => e.key)).toEqual([
      archivedItemToken("acc-1"),
      "inbox",
      "sent",
      "trash",
      "work",
    ]);

    // After Sent
    const afterSent = resolveAccountRootEntries(
      "acc-1",
      part.visible,
      part.fullRootFolders,
      folders,
      "sent",
    );
    expect(afterSent.map((e) => e.key)).toEqual([
      "inbox",
      "sent",
      archivedItemToken("acc-1"),
      "trash",
      "work",
    ]);
  });

  test("falls back to nearest visible predecessor when anchor folder is hidden, and to Inbox when deleted", () => {
    const folders: Folder[] = [
      makeFolder("inbox", "INBOX", "inbox", { sortOrder: 0 }),
      makeFolder("sent", "Sent", "sent", { sortOrder: 1 }),
      makeFolder("hidden-anchor", "Hidden", "other", {
        sortOrder: 2,
        hidden: true,
      }),
      makeFolder("work", "Work", "other", { sortOrder: 3 }),
    ];
    const part = partitionFolderTree(folders);

    const hiddenFallback = resolveAccountRootEntries(
      "acc-1",
      part.visible,
      part.fullRootFolders,
      folders,
      "hidden-anchor",
    );
    expect(hiddenFallback.map((e) => e.key)).toEqual([
      "inbox",
      "sent",
      archivedItemToken("acc-1"),
      "work",
    ]);

    const deletedFallback = resolveAccountRootEntries(
      "acc-1",
      part.visible,
      part.fullRootFolders,
      folders,
      "deleted-id",
    );
    expect(deletedFallback.map((e) => e.key)).toEqual([
      "inbox",
      archivedItemToken("acc-1"),
      "sent",
      "work",
    ]);
  });
});
