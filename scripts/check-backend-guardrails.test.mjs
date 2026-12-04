import { describe, expect, test } from "bun:test";
import { resolve } from "node:path";
import {
  TEMPORARY_MAIL_BACKEND_ALLOWLIST,
  checkBackendGuardrails,
  collectCoreRustFiles,
} from "./lib/backend-guardrails.mjs";

const repoRoot = resolve(import.meta.dirname, "..");

describe("backend guardrails", () => {
  test("current repository passes guardrail checks with no stale allowlist entries", () => {
    const files = collectCoreRustFiles(repoRoot);
    const result = checkBackendGuardrails(files);
    expect(result.violations).toEqual([]);
    expect(result.staleAllowlist).toEqual([]);
    expect(result.ok).toBe(true);
  });

  test("rejects raw SQL mail_backend comparisons outside allowlist", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/app/new_feature.rs",
          content: 'const Q: &str = "SELECT id FROM accounts WHERE mail_backend = \'ews\'";\n',
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(false);
    expect(result.violations).toHaveLength(1);
    expect(result.violations[0].rule).toBe("mail-backend-raw-comparison");
  });

  test("rejects raw Rust backend string comparisons outside allowlist", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/accounts/new_check.rs",
          content: 'fn check(backend: &str) -> bool { backend == "imapSmtp" }\n',
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(false);
    expect(result.violations).toHaveLength(1);
    expect(result.violations[0].rule).toBe("mail-backend-raw-comparison");
  });

  test("rejects raw uid_validity comparisons outside sync/storage allowlist", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/tools/mail.rs",
          content: "fn bad(uid_validity: u32) -> bool { uid_validity == 1 }\n",
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(false);
    expect(result.violations).toHaveLength(1);
    expect(result.violations[0].rule).toBe("uid-validity-raw-comparison");
  });

  test("allows uid_validity comparisons in storage and sync modules", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/storage/messages.rs",
          content: "fn ok(a: u32, b: u32) -> bool { a.uid_validity == b }\n",
        },
        {
          path: "core/src/sync/backfill.rs",
          content: "fn ok(a: u32, b: u32) -> bool { a.uid_validity != b }\n",
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(true);
  });

  test("ignores cfg(test) tail and flags stale temporary allowlist entries", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/accounts/cleaned.rs",
          content: 'fn clean() {}\n\n#[cfg(test)]\nmod tests { fn t(b: &str) { assert!(b == "ews"); } }\n',
        },
      ],
      {
        mailBackendAllowlist: new Set(["core/src/accounts/cleaned.rs"]),
        checkStaleAllowlist: true,
      },
    );
    expect(result.ok).toBe(false);
    expect(result.violations).toEqual([]);
    expect(result.staleAllowlist).toEqual(["core/src/accounts/cleaned.rs"]);
    expect(TEMPORARY_MAIL_BACKEND_ALLOWLIST.size).toBeGreaterThan(0);
  });

  test("does not skip production code after top-level #[cfg(test)] mod tests;", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/accounts/example.rs",
          content:
            '#[cfg(test)]\nmod tests;\n\nconst Q: &str = "SELECT mail_backend=\'ews\' FROM accounts";\n',
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(false);
    expect(result.violations).toHaveLength(1);
    expect(result.violations[0].line).toBe(4);
  });
});
