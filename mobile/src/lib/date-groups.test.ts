import { describe, expect, test } from "bun:test";

import type { EmailSummary } from "@mailx/generated/accounts";

import {
  buildGroupedMailRows,
  classifyDateGroup,
  formatBytes,
  formatMobileMailTime,
} from "./date-groups";

function makeSummary(
  id: string,
  receivedAt: string,
  snoozeAwakenedAt?: string,
): EmailSummary {
  return {
    id,
    accountId: "acc-1",
    folderId: "fld-1",
    subject: `Subject ${id}`,
    from: { name: "Alice", address: "alice@example.com" },
    to: { addresses: [], total: 0 },
    receivedAt,
    snoozeAwakenedAt,
    isRead: false,
    isStarred: false,
    hasAttachment: false,
    bodyState: "notCached",
    offlineState: "headersOnly",
    preview: "Preview text",
    previewState: "ready",
    pendingChanges: false,
    localOnly: false,
    archived: false,
  } as unknown as EmailSummary;
}

describe("date-groups", () => {
  // Wednesday, 2026-12-09 14:00 local time
  const now = new Date(2026, 11, 9, 14, 0, 0);

  test("classifies today, yesterday, thisWeek, lastWeek, and earlier accurately", () => {
    expect(
      classifyDateGroup(new Date(2026, 11, 9, 9, 30).toISOString(), now, "monday"),
    ).toBe("today");
    expect(
      classifyDateGroup(new Date(2026, 11, 8, 22, 0).toISOString(), now, "monday"),
    ).toBe("yesterday");
    // Monday of the same week
    expect(
      classifyDateGroup(new Date(2026, 11, 7, 10, 0).toISOString(), now, "monday"),
    ).toBe("thisWeek");
    // Sunday of last week (under Monday week start)
    expect(
      classifyDateGroup(new Date(2026, 11, 6, 18, 0).toISOString(), now, "monday"),
    ).toBe("lastWeek");
    // Under Sunday week start, 2026-12-06 is in thisWeek!
    expect(
      classifyDateGroup(new Date(2026, 11, 6, 18, 0).toISOString(), now, "sunday"),
    ).toBe("thisWeek");
    expect(
      classifyDateGroup(new Date(2026, 10, 15, 12, 0).toISOString(), now, "monday"),
    ).toBe("earlier");
  });

  test("inserts headers only when group changes, omits when disabled, and respects snoozeAwakenedAt", () => {
    const emails = [
      makeSummary(
        "awakened",
        new Date(2026, 10, 1, 9, 0).toISOString(),
        new Date(2026, 11, 9, 13, 0).toISOString(),
      ),
      makeSummary("1", new Date(2026, 11, 9, 12, 0).toISOString()),
      makeSummary("2", new Date(2026, 11, 9, 8, 0).toISOString()),
      makeSummary("3", new Date(2026, 11, 8, 15, 0).toISOString()),
    ];

    const grouped = buildGroupedMailRows(emails, true, "monday", now);
    expect(grouped.map((r) => r.id)).toEqual([
      "header:today",
      "awakened",
      "1",
      "2",
      "header:yesterday",
      "3",
    ]);

    const flat = buildGroupedMailRows(emails, false, "monday", now);
    expect(flat.map((r) => r.id)).toEqual(["awakened", "1", "2", "3"]);
  });

  test("formats relative and grouped/ungrouped timestamps matching Desktop", () => {
    const labels = {
      justNow: "刚刚",
      minutesAgo: (count: number) => `${count} 分钟前`,
      yesterday: "昨天",
    };

    expect(
      formatMobileMailTime({
        isoDate: new Date(2026, 11, 9, 13, 59, 30).toISOString(),
        group: "today",
        groupByDate: true,
        locale: "zh-CN",
        now,
        labels,
      }),
    ).toBe("刚刚");

    expect(
      formatMobileMailTime({
        isoDate: new Date(2026, 11, 9, 13, 45, 0).toISOString(),
        group: "today",
        groupByDate: true,
        locale: "zh-CN",
        now,
        labels,
      }),
    ).toBe("15 分钟前");

    expect(
      formatMobileMailTime({
        isoDate: new Date(2026, 11, 8, 20, 15, 0).toISOString(),
        group: "yesterday",
        groupByDate: false,
        locale: "zh-CN",
        now,
        labels,
      }),
    ).toBe("昨天");

    expect(
      formatMobileMailTime({
        isoDate: new Date(2026, 11, 8, 20, 15, 0).toISOString(),
        group: "yesterday",
        groupByDate: true,
        locale: "zh-CN",
        now,
        labels,
      }),
    ).toBe("20:15");
  });

  test("formats byte sizes cleanly", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(2048)).toBe("2.0 KB");
    expect(formatBytes(3 * 1024 * 1024)).toBe("3.0 MB");
  });
});
