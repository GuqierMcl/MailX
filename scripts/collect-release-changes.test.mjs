import { describe, expect, test } from "bun:test";
import {
  classifyAreas,
  extractPrNumber,
  extractPrSummary,
  formatCollectedMarkdown,
} from "./lib/release-collect.mjs";

describe("release-collect helpers", () => {
  test("extractPrNumber parses squash-merge suffixes and merge commits", () => {
    expect(extractPrNumber("feat(mail): add swipe actions (#281)")).toBe(281);
    expect(extractPrNumber("Merge pull request #42 from user/branch")).toBe(42);
    expect(extractPrNumber("chore: tweak formatting")).toBeNull();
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
          summary: "Swipe inbox messages.",
        },
      ],
    });
    expect(md).toContain("# Release changes (v0.6.0..HEAD)");
    expect(md).toContain("## [#281](https://github.com/GuqierMcl/MailX/pull/281) feat(mail): swipe");
    expect(md).toContain("**Summary**: Swipe inbox messages.");
  });
});
