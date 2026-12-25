import { describe, expect, test } from "bun:test";

import type { MailTag } from "@mailx/generated/accounts";

import {
  formatSentRecipientsLabel,
  getAccountInlineColors,
  getMailRowMetrics,
  getTagPillColors,
  parseHexRgb,
  resolveRowTags,
  shouldShowRowDivider,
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
});
