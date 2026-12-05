import { describe, expect, test } from "bun:test";
import { resolve } from "node:path";
import {
  TEMPORARY_MAIL_BACKEND_ALLOWLIST,
  checkBackendGuardrails,
  collectWorkspaceRustFiles,
} from "./lib/backend-guardrails.mjs";

const repoRoot = resolve(import.meta.dirname, "..");

describe("backend guardrails", () => {
  test("current repository passes guardrail checks with no stale allowlist entries", () => {
    const files = collectWorkspaceRustFiles(repoRoot);
    const result = checkBackendGuardrails(files);
    expect(result.violations).toEqual([]);
    expect(result.staleAllowlist).toEqual([]);
    expect(result.ok).toBe(true);
    expect(TEMPORARY_MAIL_BACKEND_ALLOWLIST.size).toBe(0);
    expect(files.some((file) => file.path.startsWith("desktop/src/"))).toBe(true);
    expect(files.some((file) => file.path.startsWith("mcp-server/src/"))).toBe(true);
  });

  test("rejects bare SQL mail_backend selects, parameterized filters, and literals outside allowlist", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/app/new_feature.rs",
          content: [
            'const Q1: &str = "SELECT a.mail_backend FROM accounts a";',
            'const Q2: &str = "SELECT id FROM accounts WHERE mail_backend = ?1";',
            'const Q3: &str = "SELECT CASE mail_backend WHEN \'ews\' THEN 1 END FROM accounts";',
          ].join("\n"),
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(false);
    expect(result.violations).toHaveLength(3);
    expect(result.violations.every((v) => v.rule === "mail-backend-raw-comparison")).toBe(true);
  });

  test("rejects Rust backend string comparisons and match arms while allowing unrelated 'local' strings", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/accounts/new_check.rs",
          content: [
            'fn check(backend: &str) -> bool { backend == "imapSmtp" }',
            'fn arm(b: &str) -> u8 { match b { "ews" => 1, _ => 0 } }',
            'fn macro_arm(b: &str) -> bool { matches!(b, "pop3") }',
            'fn local_cmp(b: &str) -> bool { "local" == b }',
          ].join("\n"),
        },
        {
          path: "desktop/src/mcp_clients/example.rs",
          content: 'fn transport(kind: Option<&str>) -> bool { matches!(kind, Some("local" | "remote")) }\n',
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(false);
    expect(result.violations.map((v) => `${v.path}:${v.line}`)).toEqual([
      "core/src/accounts/new_check.rs:1",
      "core/src/accounts/new_check.rs:2",
      "core/src/accounts/new_check.rs:3",
      "core/src/accounts/new_check.rs:4",
    ]);
  });

  test("rejects single-line, multi-line, and RHS uid_validity comparisons in Rust and SQL", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/tools/mail.rs",
          content: [
            "fn lhs(uid_validity: u32) -> bool { uid_validity == 1 }",
            "fn rhs(identity: Id) -> bool { 1 == identity.uid_validity }",
            "fn multiline_lhs(s: S, expected: u32) -> bool {",
            "    s.examine()",
            "        .uid_validity",
            "        != expected",
            "}",
            "fn multiline_rhs(expected: u32, id: Id) -> bool {",
            "    expected",
            "        != id.uid_validity",
            "}",
            'const NULLIF_SQL: &str = "SELECT NULLIF(f.uid_validity, 0) FROM folders f";',
          ].join("\n"),
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(false);
    expect(result.violations.map((v) => v.line)).toEqual([1, 2, 5, 10, 12]);
  });

  test("distinguishes SQL SET uid_validity assignment from WHERE uid_validity filter on the same line", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/app/sql_edge.rs",
          content: [
            'const OK_SET: &str = "UPDATE folder_sync_cursors SET uid_validity = ?1 WHERE folder_id = ?2";',
            'const BAD_WHERE: &str = "UPDATE messages SET is_read = 1 WHERE uid_validity = ?1";',
            'const BOTH: &str = "UPDATE folders SET uid_validity = ?1 WHERE uid_validity = ?2";',
            'const OK_SUBQUERY_THEN_SET: &str = "UPDATE folders SET total_count = (SELECT COUNT(*) FROM messages WHERE remote_state = \'present\'), uid_validity = ?1 WHERE id = ?2";',
            'const BAD_SET_SUBQUERY_WHERE: &str = "UPDATE folders SET total_count = (SELECT COUNT(*) FROM messages WHERE uid_validity = ?1) WHERE id = ?2";',
          ].join("\n"),
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(false);
    expect(result.violations.map((v) => v.line)).toEqual([2, 3, 5]);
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
          content:
            'fn clean() {}\n\n#[cfg(test)]\n#[allow(\n    dead_code,\n)]\npub(crate) mod tests {\n    const BRACE: &str = "}";\n    fn t(b: &str) { assert!(b == "ews"); }\n}\n',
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
    expect(TEMPORARY_MAIL_BACKEND_ALLOWLIST.size).toBe(0);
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

  test("preserves exact line numbers across non-BMP characters and code after inline #[cfg(test)] mod", () => {
    const result = checkBackendGuardrails(
      [
        {
          path: "core/src/app/unicode_edge.rs",
          content: [
            "// 🚀📬 non-BMP comment",
            'const EMOJI: &str = "🧪✨";',
            "#[cfg(test)]",
            "mod inline_tests {",
            '    fn ignored(b: &str) -> bool { b == "ews" }',
            "}",
            'fn prod_after_test(b: &str) -> bool { b == "pop3" }',
          ].join("\n"),
        },
      ],
      { mailBackendAllowlist: new Set(), checkStaleAllowlist: false },
    );
    expect(result.ok).toBe(false);
    expect(result.violations).toHaveLength(1);
    expect(result.violations[0].line).toBe(7);
  });
});
