import { readdirSync, readFileSync } from "node:fs";
import { relative, resolve } from "node:path";

/**
 * Temporary Phase 0 allowlist for legacy direct `mail_backend` comparisons in
 * Rust and SQL. Every entry here must be replaced by `MailBackend` single-point
 * resolution or `BackendCapabilities` in Phase 2, emptying this set.
 */
export const TEMPORARY_MAIL_BACKEND_ALLOWLIST = new Set([
  "core/src/accounts/alias_smtp.rs",
  "core/src/accounts/sent_copies.rs",
  "core/src/storage/alias_smtp.rs",
  "core/src/storage/mod.rs",
  "core/src/storage/moves.rs",
  "core/src/storage/outbox.rs",
]);

/**
 * Modules allowed to compare raw `uid_validity` values (protocol, storage, and
 * sync layers). Business, app, account, and tool layers must not inspect raw
 * `uid_validity` directly.
 */
export const UID_VALIDITY_ALLOWED_PREFIXES = [
  "core/src/imap/",
  "core/src/send/worker/copies.rs",
  "core/src/storage/",
  "core/src/sync/",
];

const MAIL_BACKEND_SQL_COMPARISON =
  /\bmail_backend\s*(?:=|!=|<>)\s*['"]|\bmail_backend\s+(?:NOT\s+)?IN\s*\(|\bmail_backend\s+IS\s+/i;

const MAIL_BACKEND_RUST_COMPARISON =
  /(?:==|!=)\s*"(?:imapSmtp|ews|pop3|local)"|"(?:imapSmtp|ews|pop3|local)"\s*(?:==|!=)/;

const UID_VALIDITY_RUST_COMPARISON = /\buid_validity\s*(?:==|!=|<>|>=|<=|>|<)/;

const UID_VALIDITY_SQL_COMPARISON = /\buid_validity\s*(?:=|!=|<>|>=|<=|>|<)\s*(?:\?\d*|['"\d]|[a-z_]+\.)/i;
const SQL_SET_ASSIGNMENT = /\bSET\b[^;]*\buid_validity\s*=/i;

function normalizePath(filePath) {
  return filePath.replace(/\\/g, "/");
}

export function isTestFile(filePath) {
  const normalized = normalizePath(filePath);
  return (
    normalized.endsWith("/tests.rs") ||
    normalized.endsWith("_tests.rs") ||
    normalized.includes("/tests/")
  );
}

function stripCfgTestTail(content) {
  const lines = content.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    if (!/^\s*#\[cfg\(test\)\]\s*$/.test(lines[index])) continue;
    const next = (lines[index + 1] ?? "").trim();
    if (/^mod\s+[a-zA-Z0-9_]+\s*\{/.test(next)) {
      return lines.slice(0, index);
    }
  }
  return lines;
}

function isUidValidityAllowed(filePath) {
  const normalized = normalizePath(filePath);
  return UID_VALIDITY_ALLOWED_PREFIXES.some((prefix) =>
    prefix.endsWith("/") ? normalized.startsWith(prefix) : normalized === prefix,
  );
}

export function collectCoreRustFiles(repoRoot) {
  const coreSrc = resolve(repoRoot, "core/src");
  const files = [];
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const fullPath = resolve(dir, entry.name);
      const relPath = normalizePath(relative(repoRoot, fullPath));
      if (entry.isDirectory()) {
        if (relPath === "core/src/storage/migrations") continue;
        walk(fullPath);
      } else if (entry.isFile() && entry.name.endsWith(".rs") && !isTestFile(relPath)) {
        files.push({ path: relPath, content: readFileSync(fullPath, "utf8") });
      }
    }
  };
  walk(coreSrc);
  files.sort((a, b) => a.path.localeCompare(b.path));
  return files;
}

export function checkBackendGuardrails(
  files,
  {
    mailBackendAllowlist = TEMPORARY_MAIL_BACKEND_ALLOWLIST,
    checkStaleAllowlist = true,
  } = {},
) {
  const violations = [];
  const matchedAllowlist = new Set();

  for (const file of files) {
    const filePath = normalizePath(file.path);
    if (isTestFile(filePath) || filePath.startsWith("core/src/storage/migrations/")) {
      continue;
    }

    const lines = stripCfgTestTail(file.content);
    for (let index = 0; index < lines.length; index += 1) {
      const line = lines[index];
      const trimmed = line.trim();
      if (trimmed.startsWith("//")) continue;

      const lineNumber = index + 1;

      if (MAIL_BACKEND_SQL_COMPARISON.test(line) || MAIL_BACKEND_RUST_COMPARISON.test(line)) {
        if (mailBackendAllowlist.has(filePath)) {
          matchedAllowlist.add(filePath);
        } else {
          violations.push({
            rule: "mail-backend-raw-comparison",
            path: filePath,
            line: lineNumber,
            text: trimmed,
          });
        }
      }

      if (!isUidValidityAllowed(filePath)) {
        const hasRustComparison = UID_VALIDITY_RUST_COMPARISON.test(line);
        const hasSqlComparison =
          UID_VALIDITY_SQL_COMPARISON.test(line) && !SQL_SET_ASSIGNMENT.test(line);
        if (hasRustComparison || hasSqlComparison) {
          violations.push({
            rule: "uid-validity-raw-comparison",
            path: filePath,
            line: lineNumber,
            text: trimmed,
          });
        }
      }
    }
  }

  const staleAllowlist = [];
  if (checkStaleAllowlist) {
    for (const allowed of mailBackendAllowlist) {
      if (!matchedAllowlist.has(allowed)) {
        staleAllowlist.push(allowed);
      }
    }
    staleAllowlist.sort();
  }

  return {
    ok: violations.length === 0 && staleAllowlist.length === 0,
    violations,
    staleAllowlist,
  };
}
