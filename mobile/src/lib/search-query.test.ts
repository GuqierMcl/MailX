import { describe, expect, test } from "bun:test";

import {
  buildScopedEmailListQuery,
  buildSearchEmailQuery,
  countActiveMailListFilters,
  defaultSearchScopeMode,
  effectiveAccountArchiveMode,
  EMPTY_MAIL_LIST_FILTERS,
  isArchivedOrInArchiveFolder,
  isDraftsSearchScope,
  MAX_RECENT_QUERY_LENGTH,
  MAX_RECENT_SEARCHES,
  recordRecentSearchPure,
  removeRecentSearchPure,
  sanitizeMailListFiltersForScope,
  toggleMailFilterTagId,
} from "./search-query";

describe("search-storage pure helpers", () => {
  test("trims, ignores blanks, deduplicates case-insensitively, and caps length", () => {
    expect(recordRecentSearchPure(["Invoice"], "   ")).toEqual(["Invoice"]);
    expect(recordRecentSearchPure(["Invoice", "Flight"], "  invoice ")).toEqual([
      "invoice",
      "Flight",
    ]);

    let list: string[] = [];
    for (let i = 0; i < MAX_RECENT_SEARCHES + 4; i += 1) {
      list = recordRecentSearchPure(list, `query-${i}`);
    }
    expect(list.length).toBe(MAX_RECENT_SEARCHES);
    expect(list[0]).toBe(`query-${MAX_RECENT_SEARCHES + 3}`);

    const longInput = "a".repeat(MAX_RECENT_QUERY_LENGTH + 25);
    const withLong = recordRecentSearchPure([], longInput);
    expect(withLong[0]?.length).toBe(MAX_RECENT_QUERY_LENGTH);
  });

  test("removes matching recent search entry case-insensitively", () => {
    expect(
      removeRecentSearchPure(["Invoice", "Receipt", "Hotel"], "receipt"),
    ).toEqual(["Invoice", "Hotel"]);
  });
});

describe("search-query helpers", () => {
  test("picks default scope mode based on active mailbox view", () => {
    expect(defaultSearchScopeMode({ kind: "unifiedInbox" })).toBe("all");
    expect(defaultSearchScopeMode({ kind: "unified", role: "inbox" })).toBe(
      "all",
    );
    expect(defaultSearchScopeMode({ kind: "unified", role: "sent" })).toBe(
      "current",
    );
    expect(
      defaultSearchScopeMode({
        kind: "folder",
        accountId: "acc-1",
        folderId: "fld-1",
        folderName: "Receipts",
      }),
    ).toBe("current");
    expect(defaultSearchScopeMode({ kind: "drafts" })).toBe("current");
    expect(isDraftsSearchScope({ kind: "drafts" }, "current")).toBe(true);
    expect(isDraftsSearchScope({ kind: "drafts" }, "all")).toBe(false);
  });

  test("builds global all-mail search query excluding junk and trash", () => {
    const q = buildSearchEmailQuery({
      scope: {
        kind: "folder",
        accountId: "acc-1",
        folderId: "fld-1",
        folderName: "Work",
      },
      scopeMode: "all",
      text: "  invoice  ",
      unreadOnly: true,
      starredOnly: false,
      hasAttachmentOnly: true,
    });
    expect(q.accountIds).toBeNull();
    expect(q.folderId).toBeNull();
    expect(q.folderRole).toBeNull();
    expect(q.excludeFolderRoles).toEqual(["junk", "trash"]);
    expect(q.archive).toBe("include");
    expect(q.snooze).toBe("include");
    expect(q.text).toBe("invoice");
    expect(q.unread).toBe(true);
    expect(q.starred).toBeNull();
    expect(q.hasAttachment).toBe(true);
  });

  test("builds narrowed current-scope search query for folder, tag, and trash", () => {
    const folderQ = buildSearchEmailQuery({
      scope: {
        kind: "folder",
        accountId: "acc-1",
        folderId: "fld-1",
        folderName: "Work",
      },
      scopeMode: "current",
      text: "Q4",
      unreadOnly: false,
      starredOnly: true,
      hasAttachmentOnly: false,
    });
    expect(folderQ.accountIds).toEqual(["acc-1"]);
    expect(folderQ.folderId).toBe("fld-1");
    expect(folderQ.archive).toBe("include");
    expect(folderQ.starred).toBe(true);
    expect(folderQ.text).toBe("Q4");

    const tagQ = buildSearchEmailQuery({
      scope: { kind: "tag", tagId: "tag-1", tagName: "Finance" },
      scopeMode: "current",
      text: "",
      unreadOnly: false,
      starredOnly: false,
      hasAttachmentOnly: true,
    });
    expect(tagQ.tagId).toBe("tag-1");
    expect(tagQ.text).toBeNull();
    expect(tagQ.hasAttachment).toBe(true);

    const trashQ = buildSearchEmailQuery({
      scope: { kind: "unified", role: "trash" },
      scopeMode: "current",
      text: "old",
      unreadOnly: false,
      starredOnly: false,
      hasAttachmentOnly: false,
    });
    expect(trashQ.folderRole).toBe("trash");
    expect(trashQ.excludeFolderRoles).toEqual([]);
    expect(trashQ.groupConversations).toBeUndefined();
  });

  test("attaches groupConversations only when requested on non-search scoped queries", () => {
    const grouped = buildScopedEmailListQuery({
      scope: { kind: "unified", role: "inbox" },
      groupConversations: true,
    });
    expect(grouped.groupConversations).toBe(true);

    const ungrouped = buildScopedEmailListQuery({
      scope: { kind: "unified", role: "inbox" },
      groupConversations: false,
    });
    expect(ungrouped.groupConversations).toBeUndefined();

    const searched = buildScopedEmailListQuery({
      scope: { kind: "unified", role: "inbox" },
      text: "release",
      groupConversations: true,
    });
    expect(searched.groupConversations).toBeUndefined();
  });

  test("supports setAside scope, excludes setAside in unread, and passes tagIds in search", () => {
    const setAsideQ = buildScopedEmailListQuery({
      scope: { kind: "setAside", accountId: "acc-2" },
    });
    expect(setAsideQ.folderRole).toBe("inbox");
    expect(setAsideQ.accountIds).toEqual(["acc-2"]);
    expect(setAsideQ.setAside).toBe("only");

    const unreadQ = buildScopedEmailListQuery({
      scope: { kind: "unread" },
    });
    expect(unreadQ.setAside).toBe("exclude");

    const multiTagSearch = buildSearchEmailQuery({
      scope: { kind: "unified", role: "inbox" },
      scopeMode: "all",
      text: "",
      unreadOnly: false,
      starredOnly: false,
      hasAttachmentOnly: false,
      tagIds: ["t1", "t2", "t1"],
    });
    expect(multiTagSearch.tagIds).toEqual(["t1", "t2"]);
    expect(multiTagSearch.setAside).toBe("include");
  });

  test("sanitizes, counts, toggles, and applies list filters across mailbox scopes", () => {
    expect(toggleMailFilterTagId(["t1"], "t2")).toEqual(["t1", "t2"]);
    expect(toggleMailFilterTagId(["t1", "t2"], "t1")).toEqual(["t2"]);

    const raw = {
      unreadOnly: true,
      starredOnly: true,
      hasAttachmentOnly: true,
      tagIds: ["t1", "t2", "t1"],
    };

    const inboxSanitized = sanitizeMailListFiltersForScope(raw, {
      kind: "unifiedInbox",
    });
    expect(inboxSanitized).toEqual({
      unreadOnly: true,
      starredOnly: true,
      hasAttachmentOnly: true,
      tagIds: ["t1", "t2"],
    });
    expect(countActiveMailListFilters(raw, { kind: "unifiedInbox" })).toBe(5);
    expect(
      countActiveMailListFilters(EMPTY_MAIL_LIST_FILTERS, {
        kind: "unifiedInbox",
      }),
    ).toBe(0);

    // Scope-redundant dimensions are stripped automatically
    expect(
      sanitizeMailListFiltersForScope(raw, { kind: "unread" }),
    ).toEqual({
      unreadOnly: false,
      starredOnly: true,
      hasAttachmentOnly: true,
      tagIds: ["t1", "t2"],
    });
    expect(countActiveMailListFilters(raw, { kind: "unread" })).toBe(4);

    expect(
      sanitizeMailListFiltersForScope(raw, { kind: "starred" }),
    ).toEqual({
      unreadOnly: true,
      starredOnly: false,
      hasAttachmentOnly: true,
      tagIds: ["t1", "t2"],
    });
    expect(countActiveMailListFilters(raw, { kind: "starred" })).toBe(4);

    const tagScope = {
      kind: "tag" as const,
      tagId: "t1",
      tagName: "To Reply",
    };
    expect(sanitizeMailListFiltersForScope(raw, tagScope)).toEqual({
      unreadOnly: true,
      starredOnly: true,
      hasAttachmentOnly: true,
      tagIds: ["t2"],
    });
    expect(countActiveMailListFilters(raw, tagScope)).toBe(4);

    // Scoped list query merges all active filters cleanly
    const filteredInbox = buildScopedEmailListQuery({
      scope: { kind: "unified", role: "inbox" },
      unreadOnly: true,
      starredOnly: true,
      hasAttachmentOnly: true,
      tagIds: ["t1", "t2", "t1"],
      groupConversations: true,
    });
    expect(filteredInbox.folderRole).toBe("inbox");
    expect(filteredInbox.unread).toBe(true);
    expect(filteredInbox.starred).toBe(true);
    expect(filteredInbox.hasAttachment).toBe(true);
    expect(filteredInbox.tagIds).toEqual(["t1", "t2"]);
    expect(filteredInbox.groupConversations).toBe(true);

    const filteredTag = buildScopedEmailListQuery({
      scope: tagScope,
      unreadOnly: true,
      starredOnly: false,
      hasAttachmentOnly: true,
      tagIds: ["t1", "t2"],
    });
    expect(filteredTag.tagId).toBe("t1");
    expect(filteredTag.tagIds).toEqual(["t2"]);
    expect(filteredTag.unread).toBe(true);
    expect(filteredTag.starred).toBeNull();
    expect(filteredTag.hasAttachment).toBe(true);

    const filteredFolder = buildScopedEmailListQuery({
      scope: {
        kind: "folder",
        accountId: "acc-1",
        folderId: "fld-1",
        folderName: "Receipts",
      },
      starredOnly: true,
      hasAttachmentOnly: true,
      tagIds: [],
    });
    expect(filteredFolder.accountIds).toEqual(["acc-1"]);
    expect(filteredFolder.folderId).toBe("fld-1");
    expect(filteredFolder.starred).toBe(true);
    expect(filteredFolder.hasAttachment).toBe(true);
    expect(filteredFolder.tagIds).toBeUndefined();
  });

  test("resolves server archive mode, archive folder membership, and serverArchive queries", () => {
    expect(
      effectiveAccountArchiveMode("ACC-1", {
        archiveMode: "local",
        accountArchiveModes: { "acc-1": "server" },
      }),
    ).toBe("server");
    expect(
      effectiveAccountArchiveMode("acc-2", {
        archiveMode: "server",
        accountArchiveModes: { "acc-2": "local" },
      }),
    ).toBe("local");

    const folders = [
      {
        id: "f-inbox",
        origin: "remote" as const,
        selectable: true,
        role: "inbox" as const,
      },
      {
        id: "f-arch",
        origin: "remote" as const,
        selectable: true,
        role: "archive" as const,
        serverArchiveTarget: true,
      },
      {
        id: "f-all",
        origin: "remote" as const,
        selectable: true,
        role: "other" as const,
        allMail: true,
        serverArchiveTarget: true,
      },
    ];
    expect(
      isArchivedOrInArchiveFolder(
        { archived: true, folderId: "f-inbox", localOnly: false },
        folders,
      ),
    ).toBe(true);
    expect(
      isArchivedOrInArchiveFolder(
        { archived: false, folderId: "f-arch", localOnly: false },
        folders,
      ),
    ).toBe(true);
    expect(
      isArchivedOrInArchiveFolder(
        { archived: false, folderId: "f-all", localOnly: false },
        folders,
        false,
      ),
    ).toBe(false);
    expect(
      isArchivedOrInArchiveFolder(
        { archived: false, folderId: "f-all", localOnly: false },
        folders,
        true,
      ),
    ).toBe(true);
    expect(
      isArchivedOrInArchiveFolder(
        { archived: false, folderId: "f-arch", localOnly: true },
        folders,
        true,
      ),
    ).toBe(false);

    const unifiedServerArchive = buildScopedEmailListQuery({
      scope: { kind: "archived" },
      serverArchive: true,
      serverArchiveAccountIds: ["acc-1"],
    });
    expect(unifiedServerArchive.serverArchive).toBe(true);
    expect(unifiedServerArchive.archive).toBeNull();
    expect(unifiedServerArchive.accountIds).toEqual(["acc-1"]);

    const searchServerArchive = buildSearchEmailQuery({
      scope: { kind: "archived", accountId: "acc-1" },
      scopeMode: "current",
      text: "receipt",
      unreadOnly: false,
      starredOnly: false,
      hasAttachmentOnly: false,
      serverArchive: true,
      serverArchiveAccountIds: ["acc-1"],
    });
    expect(searchServerArchive.serverArchive).toBe(true);
    expect(searchServerArchive.archive).toBeNull();
    expect(searchServerArchive.accountIds).toEqual(["acc-1"]);
    expect(searchServerArchive.text).toBe("receipt");
  });
});
