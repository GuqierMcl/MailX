import { describe, expect, test } from "bun:test";

import type {
  Account,
  Folder,
  FolderRole,
  OutboxItem,
  SidebarSettings,
} from "@mailx/generated/accounts";

import { partitionFolderTree } from "@/lib/folder-tree";
import type { MailboxScope } from "@/state/app-context";

import {
  computeDrawerAutoReveal,
  computeScopeSelectionKey,
  isAccountOwningScope,
  isMobileSidebarSectionCollapsed,
  patchSidebarSettingsPreservingAll,
  resolveMobileAccountScopeSpec,
  resolveMobileSidebarLayout,
  resolveMobileSidebarSections,
  setMobileSidebarSectionCollapsed,
  sortAccountsForDisplay,
} from "./sidebar-helpers";

function makeAccount(
  id: string,
  displayName: string,
  emailAddress: string,
  overrides: Partial<Account> = {},
): Account {
  return {
    id,
    mailboxSourceId: `src-${id}`,
    displayName,
    emailAddress,
    senderName: displayName,
    color: "#3b82f6",
    providerId: "gmail",
    useProviderIcon: true,
    imap: {
      host: "imap.gmail.com",
      port: 993,
      tls: "implicit",
      username: emailAddress,
    },
    smtp: {
      host: "smtp.gmail.com",
      port: 465,
      tls: "implicit",
      username: emailAddress,
    },
    authentication: {
      kind: "password",
      imap: { hasPassword: true, trust: "none" },
      smtp: { hasPassword: true, trust: "none" },
    },
    route: { kind: "inherit" },
    ...overrides,
  } as Account;
}

function makeFolder(
  id: string,
  accountId: string,
  name: string,
  role: FolderRole,
  overrides: Partial<Folder> = {},
): Folder {
  return {
    id,
    accountId,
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

describe("sortAccountsForDisplay", () => {
  test("sorts by layout.accountOrder, deduplicates repeated IDs, and preserves unlisted accounts stably", () => {
    const a = makeAccount("a", "A", "a@example.com");
    const b = makeAccount("b", "B", "b@example.com");
    const c = makeAccount("c", "C", "c@example.com");
    const d = makeAccount("d", "D", "d@example.com");

    expect(
      sortAccountsForDisplay([a, b, c, d], ["c", "a", "c"]).map((x) => x.id),
    ).toEqual(["c", "a", "b", "d"]);
    expect(sortAccountsForDisplay([a, b], [])).toEqual([a, b]);
    expect(sortAccountsForDisplay([a, b], undefined)).toEqual([a, b]);
  });
});

describe("sidebar layout & section persistence helpers", () => {
  test("resolves desktop sidebar zones for mobile while skipping desktop-only items and keeping inbox visible", () => {
    const settings: SidebarSettings = {
      header: ["now", "inbox"],
      main: ["starred", "archived", "contacts"],
      more: ["inbox", "unread", "junk"],
      hidden: ["inbox", "trash"],
    };
    const resolved = resolveMobileSidebarLayout(settings);
    expect(resolved.top).toEqual(["inbox", "starred", "archived", "drafts", "sent"]);
    expect(resolved.more).toEqual(["unread", "junk"]);
    expect(resolved.hidden).toEqual(["trash"]);
  });

  test("resolves section order and toggles collapsedSections while preserving desktop fields", () => {
    const initial: SidebarSettings = {
      header: ["now", "inbox"],
      main: ["unread", "contacts"],
      more: ["archived", "junk", "trash"],
      hidden: [],
      sections: ["mailboxes", "pinned"],
      pinnedTagIds: ["11111111-1111-4111-8111-111111111111"],
      pinnedOrder: ["tag:11111111-1111-4111-8111-111111111111"],
      archivedPlacement: { "acc-1": "folder-sent" },
    };

    expect(resolveMobileSidebarSections(initial)).toEqual([
      "mailboxes",
      "pinned",
      "tags",
      "localFolders",
    ]);
    expect(isMobileSidebarSectionCollapsed(initial, "mailboxes")).toBe(false);

    const collapsed = setMobileSidebarSectionCollapsed(
      initial,
      "mailboxes",
      true,
    );
    expect(isMobileSidebarSectionCollapsed(collapsed, "mailboxes")).toBe(true);
    expect(collapsed.header).toEqual(["now", "inbox"]);
    expect(collapsed.main).toEqual(["unread", "contacts"]);
    expect(collapsed.archivedPlacement).toEqual({ "acc-1": "folder-sent" });
    expect(collapsed.pinnedTagIds).toEqual([
      "11111111-1111-4111-8111-111111111111",
    ]);

    const expanded = setMobileSidebarSectionCollapsed(
      collapsed,
      "mailboxes",
      false,
    );
    expect(expanded.collapsedSections).toBeUndefined();
    expect(
      patchSidebarSettingsPreservingAll(collapsed, { hideTagsSection: true })
        .archivedPlacement,
    ).toEqual({ "acc-1": "folder-sent" });
  });
});

describe("single-shot drawer auto-reveal helpers", () => {
  test("produces stable selection keys and identifies account-owned scopes", () => {
    expect(computeScopeSelectionKey({ kind: "unifiedInbox" })).toBe(
      "unified:inbox",
    );
    expect(computeScopeSelectionKey({ kind: "unified", role: "inbox" })).toBe(
      "unified:inbox",
    );
    const folderScope: MailboxScope = {
      kind: "folder",
      accountId: "acc-1",
      folderId: "f-inbox",
      folderName: "Inbox",
      folderRole: "inbox",
    };
    expect(computeScopeSelectionKey(folderScope)).toBe("folder:acc-1:f-inbox");
    expect(isAccountOwningScope(folderScope, "acc-1")).toBe(true);
    expect(isAccountOwningScope(folderScope, "acc-2")).toBe(false);
    expect(
      isAccountOwningScope({ kind: "archived", accountId: "acc-1" }, "acc-1"),
    ).toBe(true);
    expect(
      isAccountOwningScope({ kind: "unified", role: "inbox" }, "acc-1"),
    ).toBe(false);
  });

  test("reveals account and mailboxes section for an account folder, or pinned section when pinned", () => {
    const scope: MailboxScope = {
      kind: "folder",
      accountId: "acc-1",
      folderId: "f-inbox",
      folderName: "Inbox",
      folderRole: "inbox",
    };
    expect(
      computeDrawerAutoReveal({
        scope,
        moreItems: ["archived", "junk", "trash"],
        pinnedFolderIds: new Set(),
        pinnedTagIds: new Set(),
        remoteAccountCount: 2,
        localAccountIds: new Set(),
      }),
    ).toEqual(["account:acc-1", "section:mailboxes"]);

    expect(
      computeDrawerAutoReveal({
        scope,
        moreItems: ["archived", "junk", "trash"],
        pinnedFolderIds: new Set(["f-inbox"]),
        pinnedTagIds: new Set(),
        remoteAccountCount: 2,
        localAccountIds: new Set(),
      }),
    ).toEqual(["section:pinned"]);
  });

  test("reveals more when selecting an item currently placed in more", () => {
    expect(
      computeDrawerAutoReveal({
        scope: { kind: "unified", role: "trash" },
        moreItems: ["archived", "junk", "trash"],
        pinnedFolderIds: new Set(),
        pinnedTagIds: new Set(),
        remoteAccountCount: 2,
        localAccountIds: new Set(),
      }),
    ).toEqual(["more"]);
  });
});

describe("resolveMobileAccountScopeSpec", () => {
  const work = makeAccount("acc-work", "Work", "work@example.com", {
    color: "#2563eb",
  });
  const personal = makeAccount(
    "acc-personal",
    "Personal",
    "me@example.com",
    { color: "#16a34a" },
  );

  const workFolders = [
    makeFolder("w-inbox", "acc-work", "INBOX", "inbox", {
      unreadCount: 5,
      archivedUnreadCount: 2,
      snoozedCount: 1,
    }),
    makeFolder("w-sent", "acc-work", "Sent", "sent"),
    makeFolder("w-all", "acc-work", "All Mail", "other", {
      virtualSummary: true,
      unreadCount: 99,
    }),
  ];
  const personalFolders = [
    makeFolder("p-inbox", "acc-personal", "INBOX", "inbox", {
      unreadCount: 3,
      archivedUnreadCount: 0,
      snoozedCount: 0,
    }),
    makeFolder("p-sent", "acc-personal", "Sent", "sent"),
  ];

  const foldersByAccount = new Map<string, Folder[]>([
    ["acc-work", workFolders],
    ["acc-personal", personalFolders],
  ]);
  const partitionedByAccount = new Map([
    ["acc-work", partitionFolderTree(workFolders)],
    ["acc-personal", partitionFolderTree(personalFolders)],
  ]);

  const resolveFolderLabel = (f: Folder) => f.name;

  test("returns null when only a single remote account exists or in non-switchable scopes", () => {
    expect(
      resolveMobileAccountScopeSpec({
        scope: { kind: "unified", role: "inbox" },
        remoteAccounts: [work],
        foldersByAccount,
        partitionedByAccount,
        activeOutboxItems: [],
        allAccountsLabel: "全部账号",
        resolveFolderLabel,
      }),
    ).toBeNull();

    expect(
      resolveMobileAccountScopeSpec({
        scope: { kind: "tag", tagId: "t1", tagName: "VIP" },
        remoteAccounts: [work, personal],
        foldersByAccount,
        partitionedByAccount,
        activeOutboxItems: [],
        allAccountsLabel: "全部账号",
        resolveFolderLabel,
      }),
    ).toBeNull();

    expect(
      resolveMobileAccountScopeSpec({
        scope: {
          kind: "folder",
          accountId: "acc-work",
          folderId: "w-custom",
          folderName: "Receipts",
          folderRole: "other",
        },
        remoteAccounts: [work, personal],
        foldersByAccount,
        partitionedByAccount,
        activeOutboxItems: [],
        allAccountsLabel: "全部账号",
        resolveFolderLabel,
      }),
    ).toBeNull();
  });

  test("builds Inbox switcher with aggregate unread counts and per-account folder targets", () => {
    const spec = resolveMobileAccountScopeSpec({
      scope: { kind: "unified", role: "inbox" },
      remoteAccounts: [work, personal],
      foldersByAccount,
      partitionedByAccount,
      activeOutboxItems: [],
      allAccountsLabel: "全部账号",
      resolveFolderLabel,
    });
    expect(spec !== null).toBe(true);
    expect(spec?.selectedAccountId).toBeNull();
    expect(spec?.currentSubtitle).toBe("全部账号");
    expect(spec?.options.map((o) => [o.accountId, o.label, o.badge])).toEqual([
      [null, "全部账号", "8"],
      ["acc-work", "Work", "5"],
      ["acc-personal", "Personal", "3"],
    ]);
    expect(spec?.options[1].target).toEqual({
      kind: "folder",
      accountId: "acc-work",
      folderId: "w-inbox",
      folderName: "INBOX",
      folderRole: "inbox",
    });
  });

  test("excludes Gmail virtualSummary folders from Unread switcher counts", () => {
    const spec = resolveMobileAccountScopeSpec({
      scope: { kind: "unread", accountId: "acc-work" },
      remoteAccounts: [work, personal],
      foldersByAccount,
      partitionedByAccount,
      activeOutboxItems: [],
      allAccountsLabel: "全部账号",
      resolveFolderLabel,
    });
    expect(spec?.selectedAccountId).toBe("acc-work");
    expect(spec?.currentSubtitle).toBe("Work");
    expect(spec?.options.map((o) => [o.accountId, o.badge])).toEqual([
      [null, "8"],
      ["acc-work", "5"],
      ["acc-personal", "3"],
    ]);
  });

  test("hides 0-count non-selected accounts in Snoozed and Outbox, degrading to null when < 2 remain", () => {
    expect(
      resolveMobileAccountScopeSpec({
        scope: { kind: "snoozed" },
        remoteAccounts: [work, personal],
        foldersByAccount,
        partitionedByAccount,
        activeOutboxItems: [],
        allAccountsLabel: "全部账号",
        resolveFolderLabel,
      }),
    ).toBeNull();

    // Selecting the 0-count account keeps both eligible (selected + non-zero)
    const snoozedWithSelectedZero = resolveMobileAccountScopeSpec({
      scope: { kind: "snoozed", accountId: "acc-personal" },
      remoteAccounts: [work, personal],
      foldersByAccount,
      partitionedByAccount,
      activeOutboxItems: [],
      allAccountsLabel: "全部账号",
      resolveFolderLabel,
    });
    expect(snoozedWithSelectedZero?.options.map((o) => o.accountId)).toEqual([
      null,
      "acc-work",
      "acc-personal",
    ]);

    const outboxItems = [
      { id: "o1", accountId: "acc-work" } as OutboxItem,
      { id: "o2", accountId: "acc-personal" } as OutboxItem,
    ];
    const outboxSpec = resolveMobileAccountScopeSpec({
      scope: { kind: "outbox" },
      remoteAccounts: [work, personal],
      foldersByAccount,
      partitionedByAccount,
      activeOutboxItems: outboxItems,
      allAccountsLabel: "全部账号",
      resolveFolderLabel,
    });
    expect(outboxSpec?.options.map((o) => [o.accountId, o.badge])).toEqual([
      [null, "2"],
      ["acc-work", "1"],
      ["acc-personal", "1"],
    ]);
  });
});
