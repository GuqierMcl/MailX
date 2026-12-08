import { describe, expect, test } from "bun:test";
import {
  classifyAreas,
  extractPrNumber,
  extractPrSummary,
  formatCollectedMarkdown,
  isUnreleasedHostOnly,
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

  test("classifyAreas groups files into coarse areas including multi-host paths", () => {
    expect(
      classifyAreas([
        "core/src/lib.rs",
        "host-rpc/src/accounts.rs",
        "server/src/main.rs",
        "Dockerfile",
        ".dockerignore",
        "compose.example.yaml",
        "mobile-ffi/src/lib.rs",
        "mobile/App.tsx",
        "frontend/src/App.tsx",
        "locales/en/mail.json",
        "docs/guides/zh-CN/reading.md",
        ".github/workflows/ci.yml",
      ]),
    ).toEqual(["ci/scripts", "core", "frontend", "guides", "host-rpc", "locales", "mobile", "server"]);
  });

  test("isUnreleasedHostOnly detects commits restricted to unreleased hosts", () => {
    expect(isUnreleasedHostOnly([])).toBe(false);
    expect(
      isUnreleasedHostOnly([
        "server/src/main.rs",
        "Dockerfile",
        ".dockerignore",
        "compose.example.yaml",
        "docs/architecture/web-server.md",
      ]),
    ).toBe(true);
    expect(
      isUnreleasedHostOnly([
        "mobile-ffi/src/lib.rs",
        "mobile/modules/mailx-core/ios/MailxCoreModule.swift",
        "docs/architecture/mobile.md",
      ]),
    ).toBe(true);
    expect(isUnreleasedHostOnly(["server/src/main.rs", "core/src/lib.rs"])).toBe(false);
    expect(isUnreleasedHostOnly(["server/src/main.rs", "host-rpc/src/lib.rs"])).toBe(false);
    expect(isUnreleasedHostOnly(["server/src/main.rs", "frontend/src/App.tsx"])).toBe(false);
    expect(isUnreleasedHostOnly(["mobile-ffi/src/lib.rs", "desktop/src/main.rs"])).toBe(false);
    expect(isUnreleasedHostOnly(["server/src/main.rs", "locales/en/mail.json"])).toBe(false);
    expect(isUnreleasedHostOnly(["server/src/main.rs", "mcp-server/src/handler.rs"])).toBe(false);
    expect(isUnreleasedHostOnly(["server/src/main.rs", "docs/guides/en/index.md"])).toBe(false);
    expect(isUnreleasedHostOnly(["docs/architecture/overview.md"])).toBe(false);
  });

  test("formatCollectedMarkdown renders readable summary and annotates unreleased-host-only items", () => {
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
          unreleasedHostOnly: false,
          summary: "Swipe inbox messages.",
        },
        {
          shortSha: "def5678",
          subject: "feat(server): add healthcheck (#310)",
          prNumber: 310,
          prTitle: "feat(server): add healthcheck",
          prUrl: "https://github.com/GuqierMcl/MailX/pull/310",
          labels: ["platform:server"],
          areas: ["server"],
          unreleasedHostOnly: true,
          summary: "Add Docker healthcheck subcommand.",
        },
      ],
    });
    expect(md).toContain("# Release changes (v0.6.0..HEAD)");
    expect(md).toContain("## [#281](https://github.com/GuqierMcl/MailX/pull/281) feat(mail): swipe\n");
    expect(md).toContain("**Summary**: Swipe inbox messages.");
    expect(md).toContain(
      "## [#310](https://github.com/GuqierMcl/MailX/pull/310) feat(server): add healthcheck [unreleased-host-only]\n",
    );
  });
});
