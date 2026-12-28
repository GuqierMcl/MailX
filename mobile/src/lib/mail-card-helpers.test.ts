import { describe, expect, test } from "bun:test";

import type {
  EmailSummary,
  Folder,
  MailTag,
  SelectedEmail,
  ThreadGroup,
} from "@mailx/generated/accounts";

import {
  buildTagToggleDiff,
  canSnoozeOrSetAside,
  collectSelectedMembers,
  computeTagCheckState,
  formatSentRecipientsLabel,
  formatSidebarTagCounts,
  getAccountInlineColors,
  getMailRowMetrics,
  getTagPillColors,
  isRowSelected,
  nextTagColor,
  parseHexRgb,
  resolveRowCounterpart,
  resolveRowMembers,
  resolveRowTagDisplay,
  resolveRowTags,
  resolveThreadParticipants,
  selectAllRowMemberIds,
  shouldShowRowDivider,
  toggleRowSelectionIds,
  totalSetAsideCount,
  totalSetAsideUnreadCount,
} from "./mail-card-helpers";

function makeTag(id: string, name: string, color: string): MailTag {
  return {
    id,
    name,
    color,
    sortOrder: 0,
    unreadCount: 0,
    totalCount: 1,
  } as unknown as MailTag;
}

describe("mail-card-helpers", () => {
  test("resolveRowTags keeps order, hides activeTagId, and computes overflow", () => {
    const t1 = makeTag("t1", "Work", "#2563eb");
    const t2 = makeTag("t2", "Urgent", "#dc2626");
    const t3 = makeTag("t3", "Later", "#16a34a");
    const map = new Map<string, MailTag>([
      ["t1", t1],
      ["t2", t2],
      ["t3", t3],
    ]);

    expect(resolveRowTags(["t1", "t2", "t3"], map)).toEqual({
      primary: t1,
      overflow: 2,
    });
    expect(resolveRowTags(["t1", "t2", "t3"], map, "t1")).toEqual({
      primary: t2,
      overflow: 1,
    });
    expect(resolveRowTags(["t1"], map, "t1")).toEqual({
      primary: null,
      overflow: 0,
    });
    expect(resolveRowTags(undefined, map)).toEqual({
      primary: null,
      overflow: 0,
    });
  });

  test("parseHexRgb and color helpers produce safe colors for valid and null inputs", () => {
    expect(parseHexRgb("#2563eb")).toEqual({ r: 37, g: 99, b: 235 });
    expect(parseHexRgb("invalid")).toBeNull();
    expect(parseHexRgb(null)).toBeNull();

    const tagLight = getTagPillColors("#2563eb", false);
    expect(tagLight.dot).toBe("#2563eb");
    expect(tagLight.bg).toBe("rgba(37, 99, 235, 0.13)");

    const tagFallback = getTagPillColors("not-a-color", true);
    expect(tagFallback.dot).toBe("#2563eb");

    const accNeutral = getAccountInlineColors(null, false, "#6B7280");
    expect(accNeutral.text).toBe("#6B7280");
    expect(accNeutral.bar).toBe("rgba(17, 24, 39, 0.24)");

    const accColored = getAccountInlineColors("#16a34a", true, "#A1A1AA");
    expect(accColored.bar).toBe("#16a34a");
  });

  test("getMailRowMetrics maps density and preview lines accurately", () => {
    expect(getMailRowMetrics("compact", "none")).toEqual({
      paddingVertical: 7,
      avatarSize: 34,
      mailboxBadgeSize: 16,
      contentGap: 1.5,
      previewLinesCount: 0,
      previewMinHeight: 0,
    });
    expect(getMailRowMetrics("default", "two")).toEqual({
      paddingVertical: 10,
      avatarSize: 38,
      mailboxBadgeSize: 18,
      contentGap: 2.5,
      previewLinesCount: 2,
      previewMinHeight: 36,
    });
    expect(getMailRowMetrics("comfortable", "three").previewMinHeight).toBe(54);
  });

  test("shouldShowRowDivider hides dividers around selected rows and boundaries", () => {
    expect(
      shouldShowRowDivider({
        listDividers: true,
        currentSelected: false,
        nextIsRow: true,
        nextSelected: false,
      }),
    ).toBe(true);
    expect(
      shouldShowRowDivider({
        listDividers: false,
        currentSelected: false,
        nextIsRow: true,
        nextSelected: false,
      }),
    ).toBe(false);
    expect(
      shouldShowRowDivider({
        listDividers: true,
        currentSelected: true,
        nextIsRow: true,
        nextSelected: false,
      }),
    ).toBe(false);
    expect(
      shouldShowRowDivider({
        listDividers: true,
        currentSelected: false,
        nextIsRow: true,
        nextSelected: true,
      }),
    ).toBe(false);
    expect(
      shouldShowRowDivider({
        listDividers: true,
        currentSelected: false,
        nextIsRow: false,
        nextSelected: false,
      }),
    ).toBe(false);
  });

  test("formatSentRecipientsLabel splits prefix, recipient name, and suffix cleanly", () => {
    const labels = {
      noRecipients: "(No recipients)",
      single: (name: string) => `致：${name}`,
      many: (name: string, total: number) => `致：${name} 等 ${total} 人`,
    };
    expect(
      formatSentRecipientsLabel(
        {
          addresses: [{ name: "Alice", address: "alice@example.com" }],
          total: 1,
        },
        labels,
      ),
    ).toEqual({
      full: "致：Alice",
      prefix: "致：",
      primaryName: "Alice",
      suffix: "",
    });
    expect(
      formatSentRecipientsLabel(
        {
          addresses: [{ name: "Bob", address: "bob@example.com" }],
          total: 3,
        },
        labels,
      ),
    ).toEqual({
      full: "致：Bob 等 3 人",
      prefix: "致：",
      primaryName: "Bob",
      suffix: " 等 3 人",
    });
    expect(
      formatSentRecipientsLabel({ addresses: [], total: 0 }, labels),
    ).toEqual({
      full: "(No recipients)",
      prefix: "(No recipients)",
      primaryName: "",
      suffix: "",
    });
  });

  test("resolveRowCounterpart prefers recipient in Sent and thread counterpart in grouped inbox rows", () => {
    const baseEmail = {
      id: "e1",
      accountId: "acc-1",
      folderId: "fld-1",
      subject: "Hello",
      from: { name: "Me", address: "me@example.com" },
      to: {
        addresses: [{ name: "Carol", address: "carol@example.com" }],
        total: 1,
      },
      preview: "",
      receivedAt: "2026-12-25T10:00:00Z",
      isRead: true,
      isStarred: false,
      hasAttachment: false,
      bodyState: "ready",
      previewState: "ready",
      offlineState: "offlineReady",
      pendingChanges: false,
      localOnly: false,
      archived: false,
      matchSnippet: null,
      senderGroup: null,
      threadGroup: {
        conversationId: "conv-1",
        total: 2,
        unread: 0,
        participants: [],
        participantCount: 2,
        counterpart: { name: "Alice", address: "alice@example.com" },
        members: [],
      },
    } as unknown as EmailSummary;

    expect(resolveRowCounterpart(baseEmail, false)).toEqual({
      label: "Alice",
      seed: "alice@example.com",
      address: "alice@example.com",
    });
    expect(resolveRowCounterpart(baseEmail, true)).toEqual({
      label: "Carol",
      seed: "carol@example.com",
      address: "carol@example.com",
    });
  });

  test("resolveThreadParticipants formats participant chain with self label and ellipsis", () => {
    expect(resolveThreadParticipants(null, "我")).toBeNull();

    const shortGroup: ThreadGroup = {
      conversationId: "c1",
      total: 3,
      unread: 1,
      participantCount: 2,
      participants: [
        { name: "Alice", address: "a@example.com", isSelf: false, hasUnread: false },
        { name: "Self", address: "me@example.com", isSelf: true, hasUnread: true },
      ],
      members: [],
    };
    expect(resolveThreadParticipants(shortGroup, "我")).toEqual({
      items: [
        { key: "0:a@example.com", label: "Alice", hasUnread: false, insertEllipsisBefore: false },
        { key: "1:self", label: "我", hasUnread: true, insertEllipsisBefore: false },
      ],
      trailingEllipsis: false,
    });

    const longGroup: ThreadGroup = {
      conversationId: "c2",
      total: 6,
      unread: 1,
      participantCount: 5,
      participants: [
        { name: "Alice", address: "a@example.com", isSelf: false, hasUnread: false },
        { name: "Bob", address: "b@example.com", isSelf: false, hasUnread: false },
        { name: "Carol", address: "c@example.com", isSelf: false, hasUnread: false },
        { name: "Dave", address: "d@example.com", isSelf: false, hasUnread: true },
      ],
      members: [],
    };
    expect(resolveThreadParticipants(longGroup, "Me")).toEqual({
      items: [
        { key: "0:a@example.com", label: "Alice", hasUnread: false, insertEllipsisBefore: false },
        { key: "1:c@example.com", label: "Carol", hasUnread: false, insertEllipsisBefore: true },
        { key: "2:d@example.com", label: "Dave", hasUnread: true, insertEllipsisBefore: false },
      ],
      trailingEllipsis: false,
    });
  });

  test("selection helpers expand, toggle, and collect threadGroup members accurately", () => {
    const member1: SelectedEmail = {
      id: "m1",
      accountId: "acc-1",
      folderId: "fld-1",
      isRead: false,
      isStarred: false,
      archived: false,
      localOnly: false,
    };
    const member2: SelectedEmail = {
      id: "m2",
      accountId: "acc-1",
      folderId: "fld-1",
      isRead: true,
      isStarred: false,
      archived: false,
      localOnly: true,
    };
    const groupedRow = {
      id: "m1",
      accountId: "acc-1",
      folderId: "fld-1",
      subject: "PR",
      from: { name: "Alice", address: "a@example.com" },
      to: { addresses: [], total: 0 },
      preview: "",
      receivedAt: "2026-12-25T10:00:00Z",
      isRead: false,
      isStarred: false,
      hasAttachment: false,
      bodyState: "ready",
      previewState: "ready",
      offlineState: "offlineReady",
      pendingChanges: false,
      localOnly: false,
      archived: false,
      matchSnippet: null,
      senderGroup: null,
      threadGroup: {
        conversationId: "c1",
        total: 2,
        unread: 1,
        participantCount: 2,
        participants: [],
        members: [member1, member2],
      },
    } as unknown as EmailSummary;

    const singleRow = {
      ...groupedRow,
      id: "s1",
      threadGroup: undefined,
    } as unknown as EmailSummary;

    expect(resolveRowMembers(groupedRow)).toEqual([member1, member2]);
    expect(resolveRowMembers(singleRow).map((m) => m.id)).toEqual(["s1"]);

    const selected1 = toggleRowSelectionIds(new Set(), groupedRow);
    expect(Array.from(selected1)).toEqual(["m1", "m2"]);
    expect(isRowSelected(selected1, groupedRow)).toBe(true);
    expect(isRowSelected(new Set(["m1"]), groupedRow)).toBe(false);

    const deselected = toggleRowSelectionIds(selected1, groupedRow);
    expect(deselected.size).toBe(0);

    const all = selectAllRowMemberIds([groupedRow, singleRow], 2);
    expect(Array.from(all)).toEqual(["m1", "m2"]);

    const collected = collectSelectedMembers(
      [groupedRow, singleRow],
      new Set(["m1", "m2", "s1"]),
    );
    expect(collected.map((m) => m.id)).toEqual(["m1", "m2", "s1"]);
  });

  test("PR #863 3-way tagIndicator, tri-state picker diff, dual-weight tag counts, and setAside helpers", () => {
    const tags = [
      makeTag("t1", "Work", "#2563eb"),
      makeTag("t2", "VIP", "#0d9488"),
      makeTag("t3", "Ops", "#16a34a"),
      makeTag("t4", "Tax", "#d97706"),
      makeTag("t5", "Later", "#ea580c"),
    ];
    const tagsById = new Map(tags.map((t) => [t.id, t]));
    const ids = tags.map((t) => t.id);

    expect(
      resolveRowTagDisplay(ids, tagsById, null, "hidden"),
    ).toEqual({ mode: "hidden", primary: null, dots: [], overflow: 0 });

    const dotOnly = resolveRowTagDisplay(ids, tagsById, null, "dotOnly");
    expect(dotOnly.dots.length).toBe(4);
    expect(dotOnly.overflow).toBe(1);

    const dotAndName = resolveRowTagDisplay(ids, tagsById, "t1", "dotAndName");
    expect(dotAndName.primary?.id).toBe("t2");
    expect(dotAndName.overflow).toBe(3);

    expect(nextTagColor([makeTag("a", "A", "#2563eb")])).toBe("#0d9488");

    const targets = [
      { id: "e1", tagIds: ["t1", "t2"] },
      { id: "e2", tagIds: ["t1"] },
    ];
    expect(computeTagCheckState("t1", targets)).toBe("checked");
    expect(computeTagCheckState("t2", targets)).toBe("indeterminate");
    expect(computeTagCheckState("t3", targets)).toBe("unchecked");
    expect(buildTagToggleDiff("t1", targets)).toEqual({
      addTagIds: [],
      removeTagIds: ["t1"],
    });
    expect(buildTagToggleDiff("t2", targets)).toEqual({
      addTagIds: ["t2"],
      removeTagIds: [],
    });

    expect(formatSidebarTagCounts(0, 0)).toEqual({
      unreadText: null,
      totalText: null,
    });
    expect(formatSidebarTagCounts(0, 5)).toEqual({
      unreadText: null,
      totalText: "5",
    });
    expect(formatSidebarTagCounts(2, 5)).toEqual({
      unreadText: "2",
      totalText: "/ 5",
    });

    const inboxFolder = {
      id: "f-inbox",
      accountId: "acc-1",
      role: "inbox",
      selectable: true,
      setAsideCount: 3,
      setAsideUnreadCount: 1,
    } as unknown as Folder;
    const sentFolder = {
      id: "f-sent",
      accountId: "acc-1",
      role: "sent",
      selectable: true,
      setAsideCount: 99,
      setAsideUnreadCount: 99,
    } as unknown as Folder;
    expect(totalSetAsideCount([inboxFolder, sentFolder])).toBe(3);
    expect(totalSetAsideUnreadCount([inboxFolder, sentFolder])).toBe(1);
    const foldersById = new Map([
      [inboxFolder.id, inboxFolder],
      [sentFolder.id, sentFolder],
    ]);
    expect(
      canSnoozeOrSetAside(
        { folderId: "f-inbox", localOnly: false, snoozedUntil: undefined },
        foldersById,
      ),
    ).toBe(true);
    expect(
      canSnoozeOrSetAside(
        { folderId: "f-sent", localOnly: false, snoozedUntil: undefined },
        foldersById,
      ),
    ).toBe(false);
    expect(
      canSnoozeOrSetAside(
        { folderId: "f-inbox", localOnly: true, snoozedUntil: undefined },
        foldersById,
      ),
    ).toBe(false);
  });
});
