import { describe, expect, test } from "bun:test";

import {
  highlightSegments,
  parseHighlightTerms,
  tokenizeSearchQuery,
  trimLeadingToFirstHit,
} from "./search-highlight";

describe("search-highlight", () => {
  test("tokenizes quoted phrases and CJK/ASCII terms", () => {
    expect(tokenizeSearchQuery('"project alpha" 会议　report')).toEqual([
      "project alpha",
      "会议",
      "report",
    ]);
  });

  test("matches full-width ASCII and case-insensitive substrings", () => {
    const terms = parseHighlightTerms("github");
    const segs = highlightSegments("Welcome to ＧｉｔＨｕｂ Mobile", terms);
    expect(segs).toEqual([
      { text: "Welcome to ", hit: false },
      { text: "ＧｉｔＨｕｂ", hit: true },
      { text: " Mobile", hit: false },
    ]);
  });

  test("preserves combining marks and ZWJ emoji boundaries", () => {
    const terms = parseHighlightTerms("e");
    // e + combining acute accent must not split mid-grapheme
    expect(highlightSegments("cafe\u0301", terms)).toBeNull();
  });

  test("returns null when query is empty or has no hit", () => {
    expect(highlightSegments("Hello world", parseHighlightTerms("   "))).toBeNull();
    expect(
      highlightSegments("Hello world", parseHighlightTerms("missing")),
    ).toBeNull();
  });

  test("trims long leading context before first hit on narrow previews", () => {
    const longPrefix =
      "This is a very long introductory paragraph before the actual search term appears in the message body ";
    const trimmed = trimLeadingToFirstHit(
      [
        { text: longPrefix, hit: false },
        { text: "invoice", hit: true },
        { text: " #1042", hit: false },
      ],
      "one",
    );
    expect(trimmed.length).toBe(3);
    expect(trimmed[0]?.text.startsWith("…")).toBe(true);
    expect(trimmed[1]).toEqual({ text: "invoice", hit: true });
    expect((trimmed[0]?.text.length ?? 0) < longPrefix.length).toBe(true);
  });
});
