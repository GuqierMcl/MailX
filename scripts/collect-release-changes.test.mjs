import { describe, expect, test } from "bun:test";
import {
  classifyAreas,
  extractPrNumber,
  extractPrSummary,
  extractReleaseNote,
  formatCollectedMarkdown,
} from "./lib/release-collect.mjs";

describe("release-collect helpers", () => {
  test("extractPrNumber parses squash-merge suffixes and merge commits", () => {
    expect(extractPrNumber("feat(mail): add swipe actions (#281)")).toBe(281);
    expect(extractPrNumber("Merge pull request #42 from user/branch")).toBe(42);
    expect(extractPrNumber("chore: tweak formatting")).toBeNull();
  });

  test("extractReleaseNote reads optional section and ignores HTML comments", () => {
    const body = [
      "## What changed",
      "",
      "Added swipe actions.",
      "",
      "## Release note",
      "",
      "<!-- optional hint -->",
      "Swipe inbox rows with a trackpad.",
      "",
      "## Verification",
      "",
      "- bun run check",
    ].join("\n");
    expect(extractReleaseNote(body)).toBe("Swipe inbox rows with a trackpad.");
    expect(extractReleaseNote("## Release note\n\n<!-- only comment -->\n")).toBeNull();
    expect(extractReleaseNote("## What changed\n\nNo note.")).toBeNull();
  });

  test("extractPrSummary prefers What changed and truncates long text", () => {
    const body = "## What changed\n\n<!-- note -->\nLine 1.\n\n## Verification\n\nDone.";
    expect(extractPrSummary(body)).toBe("Line 1.");
    expect(extractPrSummary("a".repeat(600), 20)).toBe(`${"a".repeat(20)}...`);
  });

  test("classifyAreas groups files into coarse areas", () => {
    expect(
      classifyAreas([
        "core/src/lib.rs",
        "frontend/src/App.tsx",
        "locales/en/mail.json",
        "docs/guides/zh-CN/reading.md",
        ".github/workflows/ci.yml",
      ]),
    ).toEqual(["ci/scripts", "core", "frontend", "guides", "locales"]);
  });

  test("formatCollectedMarkdown renders readable summary", () => {
    const md = formatCollectedMarkdown({
      from: "v0.6.0",
      to: "HEAD",
      items: [
        {
          shortSha: "abc1234",
          subject: "feat(mail): swipe (#281)",
          prNumber: 281,
          prTitle: "feat(mail): swipe",
          prUrl: "https://github.com/GuqierMcl/MailX/pull/281",
          labels: ["enhancement"],
          areas: ["frontend", "locales"],
          releaseNote: "Swipe inbox messages.",
          summary: null,
        },
      ],
    });
    expect(md).toContain("# Release changes (v0.6.0..HEAD)");
    expect(md).toContain("## [#281](https://github.com/GuqierMcl/MailX/pull/281) feat(mail): swipe");
    expect(md).toContain("**Release note**: Swipe inbox messages.");
  });
});
