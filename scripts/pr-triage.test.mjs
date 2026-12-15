import { describe, expect, test } from "bun:test";
import {
  inferPrAreaLabels,
  inferPrSizeLabel,
  planPrLabelUpdates,
  PR_LABEL_CATALOG,
  validatePrTitle,
} from "./lib/pr-triage.mjs";

describe("pr-triage", () => {
  test("validatePrTitle accepts valid Conventional Commits and GitHub reverts", () => {
    for (const valid of [
      "feat(mail): add configurable trackpad swipe actions",
      "fix(sync): read a SEARCH that only returns OK as no matches",
      "ui(now): enrich upper sky composition",
      "chore(release): v0.6.0",
      "docs: update contributing guide",
      "feat!: drop legacy format",
      'Revert "feat(mail): add swipe actions"',
    ]) {
      expect(validatePrTitle(valid).ok).toBe(true);
    }

    for (const invalid of [
      "fix something",
      "Update README.md",
      "修复了一个问题",
      "feat(mail):missing space",
      "unknown(scope): bad type",
      "feat(Bad Scope): spaces in scope",
    ]) {
      expect(validatePrTitle(invalid).ok).toBe(false);
    }
  });

  test("inferPrAreaLabels maps file paths to MailX areas", () => {
    expect(
      inferPrAreaLabels([
        "core/src/imap/append.rs",
        "frontend/src/features/composer/composer.tsx",
        "mcp-server/src/handler.rs",
        ".github/workflows/ci.yml",
      ]),
    ).toEqual(["area:sync", "area:compose", "area:mcp", "ci"]);

    expect(inferPrAreaLabels(["docs/guides/zh-CN/writing.md"])).toEqual(["website", "documentation"]);
    expect(inferPrAreaLabels(["mobile-ffi/src/lib.rs"])).toEqual([
      "platform:ios",
      "platform:android",
    ]);
    expect(inferPrAreaLabels(["mobile/modules/mailx-core/ios/MailxCoreModule.swift"])).toEqual([
      "platform:ios",
    ]);
    expect(inferPrAreaLabels(["mobile/modules/mailx-core/android/MailxCoreModule.kt"])).toEqual([
      "platform:android",
    ]);
    expect(inferPrAreaLabels(["server/src/main.rs"])).toEqual(["platform:server"]);
    expect(inferPrAreaLabels(["Dockerfile", ".dockerignore", "compose.example.yaml"])).toEqual([
      "platform:server",
    ]);
    expect(inferPrAreaLabels(["compose.yml"])).toEqual(["platform:server"]);
    expect(
      inferPrAreaLabels([
        "host-rpc/src/accounts.rs",
        "host-rpc/src/sync/mod.rs",
        "host-rpc/src/drafts.rs",
        "host-rpc/src/emails.rs",
        "host-rpc/src/compose_assist.rs",
      ]),
    ).toEqual(["area:accounts", "area:sync", "area:compose", "area:reading", "area:ai"]);
    expect(
      inferPrAreaLabels([
        "host-rpc/src/identities.rs",
        "host-rpc/src/outbox.rs",
        "host-rpc/src/signatures.rs",
        "host-rpc/src/templates.rs",
      ]),
    ).toEqual(["area:compose"]);
    expect(
      inferPrAreaLabels(["host-rpc/src/translation.rs", "host-rpc/src/action_items.rs"]),
    ).toEqual(["area:reading"]);
    expect(inferPrAreaLabels(["host-rpc/src/ai.rs", "host-rpc/src/assistant.rs"])).toEqual([
      "area:ai",
    ]);
  });

  test("inferPrSizeLabel ignores lockfiles and generated outputs", () => {
    expect(
      inferPrSizeLabel([
        { filename: "Cargo.lock", additions: 5000, deletions: 2000 },
        { filename: "bun.lock", additions: 3000, deletions: 1000 },
        { filename: "mobile/bun.lock", additions: 4000, deletions: 0 },
        { filename: "frontend/src/generated/accounts.ts", additions: 500, deletions: 100 },
        { filename: "core/src/lib.rs", additions: 10, deletions: 5 },
      ]),
    ).toBe("size/XS");

    expect(inferPrSizeLabel([{ filename: "a.rs", additions: 50, deletions: 10 }])).toBe("size/S");
    expect(inferPrSizeLabel([{ filename: "a.rs", additions: 250, deletions: 50 }])).toBe("size/M");
    expect(inferPrSizeLabel([{ filename: "a.rs", additions: 600, deletions: 100 }])).toBe("size/L");
    expect(inferPrSizeLabel([{ filename: "a.rs", additions: 1000, deletions: 20 }])).toBe("size/XL");
  });

  test("planPrLabelUpdates replaces stale size labels and keeps human labels", () => {
    const plan = planPrLabelUpdates({
      files: [
        { filename: "core/src/ai/client.rs", additions: 120, deletions: 30 },
        { filename: "locales/en/settings.json", additions: 10, deletions: 2 },
      ],
      existingLabels: ["size/XS", "area:ai", "help wanted"],
    });
    expect(plan.toAdd).toEqual(["area:ui", "size/M"]);
    expect(plan.toRemove).toEqual(["size/XS"]);
  });

  test("every label in PR_LABEL_CATALOG has valid hex color and description", () => {
    for (const [name, meta] of Object.entries(PR_LABEL_CATALOG)) {
      expect(name.length).toBeGreaterThan(0);
      expect(meta.color).toMatch(/^[0-9a-f]{6}$/i);
      expect(meta.description.length).toBeGreaterThan(0);
    }
  });
});
