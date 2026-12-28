import { existsSync, readdirSync, readFileSync } from "node:fs";
import { relative, resolve } from "node:path";

/**
 * Temporary Phase 0 allowlist for legacy direct `mail_backend` references in
 * Rust and SQL. Drained to empty in Phase 2 and enforced by CI.
 */
export const TEMPORARY_MAIL_BACKEND_ALLOWLIST = new Set();

const CANONICAL_BACKEND_ENUM_PATHS = new Set(["core/src/accounts/backend.rs"]);

/**
 * Single-point persistence adapter allowed to name the legacy SQL column
 * `mail_backend` (in `SELECT protocol_kind, mail_backend` and `INSERT`/`UPDATE`),
 * while still forbidden from comparing backend string literals directly.
 */
const CANONICAL_BACKEND_PERSISTENCE_PATHS = new Set(["core/src/storage/mod.rs"]);

const WORKSPACE_RUST_SRC_DIRS = [
  "core/src",
  "host-rpc/src",
  "desktop/src",
  "server/src",
  "mcp-server/src",
  "mcp-bridge/src",
  "mobile-ffi/src",
];

export const HOST_RPC_LIB_PATH = "host-rpc/src/lib.rs";
export const FRONTEND_CORE_RPC_CLIENT_PATH = "frontend/src/lib/core-rpc-client.ts";

export const SHARED_RPC_DISPATCH_HOST_PATHS = new Set([
  "server/src/api/rpc.rs",
  "mobile-ffi/src/commands.rs",
]);

const FORBIDDEN_DESKTOP_ONLY_HOST_PREFIXES = ["server/src/", "mobile-ffi/src/"];

/**
 * Desktop-only shell/OS RPC commands that must never be stubbed or handled as
 * RPC match arms in `server/src/` or `mobile-ffi/src/`.
 *
 * `updater_get_state` and `updater_check` are intentionally absent: the server
 * implements them as a real notify-only (`canInstall: false`) update notice
 * that never downloads or installs. Downloading and restarting stay desktop-only.
 */
export const FORBIDDEN_DESKTOP_ONLY_RPC_COMMANDS = new Set([
  "autostart_get",
  "autostart_set",
  "default_mail_get",
  "default_mail_set",
  "storage_get_location",
  "storage_pick_directory",
  "storage_apply_location",
  "storage_cancel_migration",
  "storage_restore_default",
  "storage_cleanup_previous",
  "storage_reveal_directory",
  "storage_repair_database",
  "window_get_chrome",
  "window_perform",
  "window_set_theme",
  "updater_download",
  "updater_restart",
  "mcp_agents",
  "mcp_agent_setup",
  "mcp_agent_remove",
  "mcp_diagnose",
  "notifications_test",
  "notifications_preview_sound",
  "settings_pick_download_directory",
  "settings_clear_download_directory",
  "diagnostics_report_ui_failure",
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

const BARE_MAIL_BACKEND_IDENTIFIER = /\bmail_backend\b/g;

const UNAMBIGUOUS_BACKEND_LITERAL_USAGE =
  /(?:==|!=)\s*"(?:imapSmtp|ews|pop3|graph)"|"(?:imapSmtp|ews|pop3|graph)"\s*(?:==|!=|=>|\|)|\|\s*"(?:imapSmtp|ews|pop3|graph)"|\bmatches!\s*\([^;]*?"(?:imapSmtp|ews|pop3|graph)"/g;

const LOCAL_BACKEND_LITERAL_USAGE =
  /(?:==|!=)\s*"local"|"local"\s*(?:==|!=)|\b(?:match|matches!)\b[^;{]*(?:backend|protocol_kind)[^{;]*\{?[\s\S]{0,200}?"local"/g;

/**
 * A backend column compared against a string literal inside SQL text. The
 * persistence adapter legitimately names the legacy column, but comparing it
 * with a literal would scatter backend branching back into the storage layer,
 * so this pattern applies to that file too.
 */
const BACKEND_SQL_LITERAL_COMPARISON =
  /(?:mail_backend|protocol_kind)\s*=\s*'(?:imapSmtp|ews|pop3|graph|local)'/g;

const RUST_CMP_OP = "(?:==|!=|>=|<=|(?<![=<>-])>(?![=>])|(?<![<>])<(?![=<>-]))";

const UID_VALIDITY_RUST_LHS = new RegExp(
  `\\buid_validity\\b\\s*(?:${RUST_CMP_OP}|\\.\\s*(?:eq|ne|cmp|partial_cmp)\\s*\\()`,
  "g",
);

const UID_VALIDITY_RUST_RHS = new RegExp(
  `${RUST_CMP_OP}\\s*(?:&?\\s*[A-Za-z_][A-Za-z0-9_]*(?:\\s*(?:\\.|::)\\s*|\\s*\\([^()]*\\)\\s*\\.\\s*))*uid_validity\\b`,
  "g",
);

const UID_VALIDITY_RUST_MATCH =
  /\b(?:match|matches!\s*\()\s*(?:&?\s*[A-Za-z_][A-Za-z0-9_]*\s*\.\s*)*uid_validity\b/g;

const UID_VALIDITY_SQL_LHS =
  /([A-Za-z_][A-Za-z0-9_]*\s*\.\s*)?\buid_validity\b\s*(=|!=|<>|>=|<=|(?<![<>])>(?!=)|(?<![<>])<(?![=>]))/gi;

const UID_VALIDITY_SQL_RHS =
  /(?:=|!=|<>|>=|<=|(?<![<>-])>(?!=)|(?<![<>])<(?![=>-]))\s*(?:[A-Za-z_][A-Za-z0-9_]*\s*\.\s*)?\buid_validity\b/gi;

const UID_VALIDITY_SQL_PREDICATE =
  /\buid_validity\b\s+(?:(?:NOT\s+)?(?:IN|BETWEEN)\b|IS\s+(?:NOT\s+)?(?:NULL|\?\d*|TRUE|FALSE)\b)|\b(?:NULLIF|IFNULL|COALESCE)\s*\([^;()]*\buid_validity\b|\bCASE\s+(?:[A-Za-z_][A-Za-z0-9_]*\s*\.\s*)?\buid_validity\b/gi;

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

const INLINE_MOD_START = /^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+[A-Za-z_][A-Za-z0-9_]*\s*\{/;
const CFG_TEST_ATTR = /#\[\s*cfg\s*\(\s*test\s*\)\s*\]/g;
const CHAR_LITERAL =
  /^b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]{1,6}\}|.)|[^'\\\n])'/;

function blankCodeUnits(target, start, end) {
  for (let pos = start; pos < end; pos += 1) {
    if (target[pos] !== "\n") target[pos] = " ";
  }
}

function findInlineCfgTestModRanges(codeOnly) {
  const ranges = [];
  for (const match of codeOnly.matchAll(CFG_TEST_ATTR)) {
    const attrStart = match.index;
    let cursor = attrStart + match[0].length;

    while (cursor < codeOnly.length) {
      while (cursor < codeOnly.length && /\s/.test(codeOnly[cursor])) {
        cursor += 1;
      }
      if (codeOnly[cursor] === "#" && codeOnly[cursor + 1] === "[") {
        cursor += 2;
        let bracketDepth = 1;
        while (cursor < codeOnly.length && bracketDepth > 0) {
          if (codeOnly[cursor] === "[") bracketDepth += 1;
          else if (codeOnly[cursor] === "]") bracketDepth -= 1;
          cursor += 1;
        }
        continue;
      }
      break;
    }

    const modHeader = codeOnly.slice(cursor).match(INLINE_MOD_START);
    if (!modHeader) continue;

    let end = cursor + modHeader[0].length;
    let braceDepth = 1;
    while (end < codeOnly.length && braceDepth > 0) {
      if (codeOnly[end] === "{") braceDepth += 1;
      else if (codeOnly[end] === "}") braceDepth -= 1;
      end += 1;
    }
    ranges.push([attrStart, end]);
  }
  return ranges;
}

function lexRustSource(source) {
  // Split into UTF-16 code units so indices stay 1:1 with `source.length` and `match.index`
  // even when non-BMP characters (e.g. emojis) appear in comments or string literals.
  const codeOnlyChars = source.split("");
  const codeWithStringsChars = source.split("");
  const rawStrings = [];

  let index = 0;
  while (index < source.length) {
    const ch = source[index];
    const next = source[index + 1];

    if (ch === "/" && next === "/") {
      let end = index + 2;
      while (end < source.length && source[end] !== "\n") end += 1;
      blankCodeUnits(codeOnlyChars, index, end);
      blankCodeUnits(codeWithStringsChars, index, end);
      index = end;
      continue;
    }

    if (ch === "/" && next === "*") {
      let end = index + 2;
      let depth = 1;
      while (end < source.length && depth > 0) {
        if (source[end] === "/" && source[end + 1] === "*") {
          depth += 1;
          end += 2;
        } else if (source[end] === "*" && source[end + 1] === "/") {
          depth -= 1;
          end += 2;
        } else {
          end += 1;
        }
      }
      blankCodeUnits(codeOnlyChars, index, end);
      blankCodeUnits(codeWithStringsChars, index, end);
      index = end;
      continue;
    }

    if (ch === "'" || (ch === "b" && next === "'")) {
      const charMatch = source.slice(index).match(CHAR_LITERAL);
      if (charMatch) {
        blankCodeUnits(codeOnlyChars, index, index + charMatch[0].length);
        index += charMatch[0].length;
        continue;
      }
      if (ch === "'") {
        index += 1;
        continue;
      }
    }

    if (ch === "r" || ((ch === "b" || ch === "c") && next === "r")) {
      const rawStart = source.slice(index).match(/^(?:b|c)?r(#*)"/);
      if (rawStart) {
        const prefixLen = rawStart[0].length;
        const closing = `"${rawStart[1]}`;
        const contentStart = index + prefixLen;
        const closePos = source.indexOf(closing, contentStart);
        const end = closePos === -1 ? source.length : closePos + closing.length;
        const contentEnd = closePos === -1 ? source.length : closePos;
        rawStrings.push({
          contentOffset: contentStart,
          content: source.slice(contentStart, contentEnd),
        });
        blankCodeUnits(codeOnlyChars, index, end);
        index = end;
        continue;
      }
    }

    if (ch === '"' || ((ch === "b" || ch === "c") && next === '"')) {
      const prefixLen = ch === '"' ? 1 : 2;
      const contentStart = index + prefixLen;
      let end = contentStart;
      while (end < source.length) {
        if (source[end] === "\\") {
          end += 2;
          continue;
        }
        if (source[end] === '"') {
          break;
        }
        end += 1;
      }
      const contentEnd = end;
      if (end < source.length && source[end] === '"') end += 1;
      rawStrings.push({
        contentOffset: contentStart,
        content: source.slice(contentStart, contentEnd),
      });
      blankCodeUnits(codeOnlyChars, index, end);
      index = end;
      continue;
    }

    index += 1;
  }

  const initialCodeOnly = codeOnlyChars.join("");
  const cfgTestRanges = findInlineCfgTestModRanges(initialCodeOnly);
  for (const [start, end] of cfgTestRanges) {
    blankCodeUnits(codeOnlyChars, start, end);
    blankCodeUnits(codeWithStringsChars, start, end);
  }
  const strings =
    cfgTestRanges.length === 0
      ? rawStrings
      : rawStrings.filter(
          (str) =>
            !cfgTestRanges.some(
              ([start, end]) => str.contentOffset >= start && str.contentOffset < end,
            ),
        );

  return {
    codeOnly: codeOnlyChars.join(""),
    codeWithStrings: codeWithStringsChars.join(""),
    strings,
  };
}

function buildLineLocator(content) {
  const lines = content.split("\n");
  const starts = [0];
  for (let i = 0; i < content.length; i += 1) {
    if (content[i] === "\n") starts.push(i + 1);
  }
  return {
    lineNumberAt(offset) {
      let low = 0;
      let high = starts.length - 1;
      while (low <= high) {
        const mid = (low + high) >> 1;
        if (starts[mid] <= offset) {
          low = mid + 1;
        } else {
          high = mid - 1;
        }
      }
      return Math.max(1, high + 1);
    },
    lineText(lineNumber) {
      return (lines[lineNumber - 1] ?? "").trim();
    },
  };
}

function isSqlSetAssignmentLhs(sql, matchOffset) {
  const stmtStart = sql.lastIndexOf(";", matchOffset);
  const stmtPrefix = sql.slice(stmtStart + 1, matchOffset);
  const topLevelChars = stmtPrefix.split("");
  let inSingleQuote = false;
  let parenDepth = 0;

  for (let i = 0; i < stmtPrefix.length; i += 1) {
    const ch = stmtPrefix[i];
    if (inSingleQuote) {
      topLevelChars[i] = " ";
      if (ch === "'") {
        if (stmtPrefix[i + 1] === "'") {
          if (i + 1 < topLevelChars.length) topLevelChars[i + 1] = " ";
          i += 1;
        } else {
          inSingleQuote = false;
        }
      }
      continue;
    }
    if (ch === "'") {
      inSingleQuote = true;
      topLevelChars[i] = " ";
      continue;
    }
    if (ch === "(") {
      parenDepth += 1;
      topLevelChars[i] = " ";
      continue;
    }
    if (ch === ")") {
      topLevelChars[i] = " ";
      if (parenDepth > 0) parenDepth -= 1;
      continue;
    }
    if (parenDepth > 0) {
      topLevelChars[i] = " ";
    }
  }

  if (inSingleQuote || parenDepth > 0) return false;

  const topLevelPrefix = topLevelChars.join("");
  if (!/\bUPDATE\b/i.test(topLevelPrefix)) return false;
  const setMatches = [...topLevelPrefix.matchAll(/\bSET\b/gi)];
  if (setMatches.length === 0) return false;
  const lastSet = setMatches[setMatches.length - 1];
  const afterSet = topLevelPrefix.slice(lastSet.index + lastSet[0].length);
  if (/\b(?:WHERE|FROM|JOIN|ON|HAVING|WHEN|CASE|RETURNING|SELECT)\b/i.test(afterSet)) {
    return false;
  }
  const afterComma = afterSet.slice(afterSet.lastIndexOf(",") + 1);
  return /^\s*$/.test(afterComma);
}

function isUidValidityAllowed(filePath) {
  const normalized = normalizePath(filePath);
  return UID_VALIDITY_ALLOWED_PREFIXES.some((prefix) =>
    prefix.endsWith("/") ? normalized.startsWith(prefix) : normalized === prefix,
  );
}

export function collectWorkspaceRustFiles(repoRoot) {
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
  for (const relDir of WORKSPACE_RUST_SRC_DIRS) {
    const absDir = resolve(repoRoot, relDir);
    if (existsSync(absDir)) walk(absDir);
  }
  files.sort((a, b) => a.path.localeCompare(b.path));
  return files;
}

export const collectCoreRustFiles = collectWorkspaceRustFiles;

export function parseSharedRpcCommands(source) {
  const { codeWithStrings } = lexRustSource(source);
  const blockMatch = codeWithStrings.match(
    /\bpub\s+const\s+SHARED_RPC_COMMANDS\s*:\s*&\[\s*&str\s*\]\s*=\s*&\[([\s\S]*?)\];/,
  );
  const commands = new Map();
  if (!blockMatch) return commands;

  const listStart = blockMatch.index + blockMatch[0].indexOf(blockMatch[1]);
  for (const match of blockMatch[1].matchAll(/"([a-z][a-z0-9_]*)"/g)) {
    const command = match[1];
    if (!commands.has(command)) {
      commands.set(command, listStart + match.index);
    }
  }
  return commands;
}

function findRustRpcMatchArmLiterals(codeWithStrings) {
  const results = [];
  const seen = new Set();
  const add = (command, offset) => {
    const key = `${command}:${offset}`;
    if (seen.has(key)) return;
    seen.add(key);
    results.push({ command, offset });
  };

  for (const match of codeWithStrings.matchAll(
    /"([a-z][a-z0-9_]*)"(?=\s*(?:=>|\||\bif\b))/g,
  )) {
    add(match[1], match.index);
  }
  for (const match of codeWithStrings.matchAll(/\|\s*"([a-z][a-z0-9_]*)"/g)) {
    const quoteOffset = match.index + match[0].indexOf('"');
    add(match[1], quoteOffset);
  }
  for (const match of codeWithStrings.matchAll(
    /\bmatches!\s*\([^;)]*,\s*"([a-z][a-z0-9_]*)"\s*\)/g,
  )) {
    const quoteOffset = match.index + match[0].indexOf('"');
    add(match[1], quoteOffset);
  }
  for (const match of codeWithStrings.matchAll(
    /\b[A-Za-z0-9_]*(?:command|cmd)[A-Za-z0-9_]*(?:\s*\.\s*[A-Za-z_][A-Za-z0-9_]*\s*\(\s*\))?\s*(?:==|!=)\s*"([a-z][a-z0-9_]*)"/g,
  )) {
    const quoteOffset = match.index + match[0].indexOf('"');
    add(match[1], quoteOffset);
  }
  for (const match of codeWithStrings.matchAll(
    /"([a-z][a-z0-9_]*)"\s*(?:==|!=)\s*(?:&?\s*[A-Za-z_][A-Za-z0-9_]*\s*\.\s*)*&?\s*[A-Za-z0-9_]*(?:command|cmd)[A-Za-z0-9_]*\b/g,
  )) {
    add(match[1], match.index);
  }

  results.sort((a, b) => a.offset - b.offset);
  return results;
}

function stripTsCommentsPreserveOffsets(source) {
  const chars = source.split("");
  let i = 0;
  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];

    if (ch === "/" && next === "/") {
      let end = i + 2;
      while (end < source.length && source[end] !== "\n") end += 1;
      blankCodeUnits(chars, i, end);
      i = end;
      continue;
    }

    if (ch === "/" && next === "*") {
      let end = i + 2;
      while (end < source.length && !(source[end] === "*" && source[end + 1] === "/")) {
        end += 1;
      }
      if (end < source.length) end += 2;
      blankCodeUnits(chars, i, end);
      i = end;
      continue;
    }

    if (ch === "'" || ch === '"' || ch === "`") {
      const quote = ch;
      i += 1;
      while (i < source.length) {
        if (source[i] === "\\") {
          i += 2;
          continue;
        }
        if (source[i] === quote) {
          i += 1;
          break;
        }
        i += 1;
      }
      continue;
    }

    i += 1;
  }
  return chars.join("");
}

export function parseCoreRpcClientCommands(source) {
  const stripped = stripTsCommentsPreserveOffsets(source);
  const calls = [];

  for (const match of stripped.matchAll(/(?<![A-Za-z0-9_$])call\b/g)) {
    let cursor = match.index + match[0].length;
    while (cursor < stripped.length && /\s/.test(stripped[cursor])) cursor += 1;

    if (stripped[cursor] === "<") {
      let depth = 1;
      cursor += 1;
      while (cursor < stripped.length && depth > 0) {
        const ch = stripped[cursor];
        if (ch === "'" || ch === '"') {
          const quote = ch;
          cursor += 1;
          while (cursor < stripped.length) {
            if (stripped[cursor] === "\\") {
              cursor += 2;
              continue;
            }
            if (stripped[cursor] === quote) {
              cursor += 1;
              break;
            }
            cursor += 1;
          }
          continue;
        }
        if (ch === "=" && stripped[cursor + 1] === ">") {
          cursor += 2;
          continue;
        }
        if (ch === "<") depth += 1;
        else if (ch === ">") depth -= 1;
        cursor += 1;
      }
      if (depth !== 0) continue;
      while (cursor < stripped.length && /\s/.test(stripped[cursor])) cursor += 1;
    }

    if (stripped[cursor] !== "(") continue;
    cursor += 1;
    while (cursor < stripped.length && /\s/.test(stripped[cursor])) cursor += 1;

    const quote = stripped[cursor];
    if (quote !== "'" && quote !== '"') continue;
    const cmdStart = cursor + 1;
    const cmdEnd = stripped.indexOf(quote, cmdStart);
    if (cmdEnd === -1) continue;
    const command = stripped.slice(cmdStart, cmdEnd);
    if (/^[a-z][a-z0-9_]*$/.test(command)) {
      calls.push({ command, offset: cursor });
    }
  }

  return calls;
}

export function checkHostRpcGuardrails({
  hostRpcLibSource = null,
  hostFiles = [],
  coreRpcClientSource = null,
} = {}) {
  const violations = [];
  const sharedCommands =
    hostRpcLibSource !== null ? parseSharedRpcCommands(hostRpcLibSource) : null;

  if (hostRpcLibSource !== null && sharedCommands.size === 0) {
    violations.push({
      rule: "host-rpc-manifest-missing",
      path: HOST_RPC_LIB_PATH,
      line: 1,
      text: "Failed to parse SHARED_RPC_COMMANDS from host-rpc/src/lib.rs",
    });
  }

  for (const file of hostFiles) {
    const filePath = normalizePath(file.path);
    if (isTestFile(filePath)) continue;

    const isSharedDispatchHost = SHARED_RPC_DISPATCH_HOST_PATHS.has(filePath);
    const isNonDesktopHost = FORBIDDEN_DESKTOP_ONLY_HOST_PREFIXES.some((prefix) =>
      filePath.startsWith(prefix),
    );
    if (!isSharedDispatchHost && !isNonDesktopHost) continue;

    const locator = buildLineLocator(file.content);
    const { codeWithStrings } = lexRustSource(file.content);
    const armLiterals = findRustRpcMatchArmLiterals(codeWithStrings);
    const recorded = new Set();

    const record = (rule, offset) => {
      const line = locator.lineNumberAt(offset);
      const key = `${rule}:${line}`;
      if (recorded.has(key)) return;
      recorded.add(key);
      violations.push({
        rule,
        path: filePath,
        line,
        text: locator.lineText(line),
      });
    };

    for (const { command, offset } of armLiterals) {
      if (isSharedDispatchHost && sharedCommands?.has(command)) {
        record("host-duplicate-shared-rpc", offset);
      }
      if (isNonDesktopHost && FORBIDDEN_DESKTOP_ONLY_RPC_COMMANDS.has(command)) {
        record("host-forbidden-desktop-rpc", offset);
      }
    }
  }

  const frontendCommandSet = new Set();
  if (coreRpcClientSource !== null) {
    if (sharedCommands === null) {
      violations.push({
        rule: "host-rpc-manifest-missing",
        path: HOST_RPC_LIB_PATH,
        line: 1,
        text: "host-rpc/src/lib.rs is required to verify core-rpc-client.ts command parity",
      });
    } else if (sharedCommands.size > 0) {
      const frontendLocator = buildLineLocator(coreRpcClientSource);
      const frontendCalls = parseCoreRpcClientCommands(coreRpcClientSource);
      const recordedUnknown = new Set();

      for (const { command, offset } of frontendCalls) {
        frontendCommandSet.add(command);
        if (!sharedCommands.has(command)) {
          const line = frontendLocator.lineNumberAt(offset);
          const key = `${command}:${line}`;
          if (!recordedUnknown.has(key)) {
            recordedUnknown.add(key);
            violations.push({
              rule: "frontend-core-rpc-unknown",
              path: FRONTEND_CORE_RPC_CLIENT_PATH,
              line,
              text: frontendLocator.lineText(line),
            });
          }
        }
      }

      const hostLocator = buildLineLocator(hostRpcLibSource);
      for (const [command, offset] of sharedCommands) {
        if (!frontendCommandSet.has(command)) {
          const line = hostLocator.lineNumberAt(offset);
          violations.push({
            rule: "frontend-core-rpc-missing",
            path: HOST_RPC_LIB_PATH,
            line,
            text: `Missing in ${FRONTEND_CORE_RPC_CLIENT_PATH}: "${command}"`,
          });
        }
      }
    }
  }

  return {
    ok: violations.length === 0,
    violations,
    sharedCommandCount: sharedCommands?.size ?? 0,
    frontendCommandCount: frontendCommandSet.size,
  };
}

export function checkBackendGuardrails(
  files,
  {
    mailBackendAllowlist = TEMPORARY_MAIL_BACKEND_ALLOWLIST,
    checkStaleAllowlist = true,
    coreRpcClientSource = null,
    hostRpcLibSource = null,
  } = {},
) {
  const violations = [];
  const matchedAllowlist = new Set();
  const rustFiles = [];
  let resolvedHostRpcLibSource = hostRpcLibSource;
  let resolvedCoreRpcClientSource = coreRpcClientSource;

  for (const file of files) {
    const filePath = normalizePath(file.path);
    if (filePath === FRONTEND_CORE_RPC_CLIENT_PATH) {
      if (resolvedCoreRpcClientSource === null) {
        resolvedCoreRpcClientSource = file.content;
      }
      continue;
    }
    if (filePath === HOST_RPC_LIB_PATH && resolvedHostRpcLibSource === null) {
      resolvedHostRpcLibSource = file.content;
    }
    if (isTestFile(filePath) || filePath.startsWith("core/src/storage/migrations/")) {
      continue;
    }
    rustFiles.push(file);

    const locator = buildLineLocator(file.content);
    const { codeOnly, codeWithStrings, strings } = lexRustSource(file.content);
    const recorded = new Set();
    const fileViolations = [];

    const recordViolation = (rule, offset) => {
      const line = locator.lineNumberAt(offset);
      const key = `${rule}:${line}`;
      if (recorded.has(key)) return;
      recorded.add(key);
      fileViolations.push({
        rule,
        path: filePath,
        line,
        text: locator.lineText(line),
      });
    };

    if (!CANONICAL_BACKEND_ENUM_PATHS.has(filePath)) {
      const backendOffsets = [];
      const regexes = CANONICAL_BACKEND_PERSISTENCE_PATHS.has(filePath)
        ? [
            UNAMBIGUOUS_BACKEND_LITERAL_USAGE,
            LOCAL_BACKEND_LITERAL_USAGE,
            BACKEND_SQL_LITERAL_COMPARISON,
          ]
        : [
            BARE_MAIL_BACKEND_IDENTIFIER,
            UNAMBIGUOUS_BACKEND_LITERAL_USAGE,
            LOCAL_BACKEND_LITERAL_USAGE,
            BACKEND_SQL_LITERAL_COMPARISON,
          ];
      for (const regex of regexes) {
        for (const match of codeWithStrings.matchAll(regex)) {
          backendOffsets.push(match.index);
        }
      }
      if (backendOffsets.length > 0) {
        if (mailBackendAllowlist.has(filePath)) {
          matchedAllowlist.add(filePath);
        } else {
          backendOffsets.sort((a, b) => a - b);
          for (const offset of backendOffsets) {
            recordViolation("mail-backend-raw-comparison", offset);
          }
        }
      }
    }

    if (!isUidValidityAllowed(filePath)) {
      for (const regex of [
        UID_VALIDITY_RUST_LHS,
        UID_VALIDITY_RUST_RHS,
        UID_VALIDITY_RUST_MATCH,
      ]) {
        for (const match of codeOnly.matchAll(regex)) {
          recordViolation("uid-validity-raw-comparison", match.index);
        }
      }

      for (const str of strings) {
        if (!/\buid_validity\b/i.test(str.content)) continue;

        for (const match of str.content.matchAll(UID_VALIDITY_SQL_LHS)) {
          const qualifier = match[1];
          const op = match[2];
          if (!qualifier && op === "=" && isSqlSetAssignmentLhs(str.content, match.index)) {
            continue;
          }
          recordViolation("uid-validity-raw-comparison", str.contentOffset + match.index);
        }

        for (const match of str.content.matchAll(UID_VALIDITY_SQL_RHS)) {
          recordViolation("uid-validity-raw-comparison", str.contentOffset + match.index);
        }

        for (const match of str.content.matchAll(UID_VALIDITY_SQL_PREDICATE)) {
          recordViolation("uid-validity-raw-comparison", str.contentOffset + match.index);
        }
      }
    }

    fileViolations.sort((a, b) => a.line - b.line || a.rule.localeCompare(b.rule));
    violations.push(...fileViolations);
  }

  const hostRpcResult = checkHostRpcGuardrails({
    hostRpcLibSource: resolvedHostRpcLibSource,
    hostFiles: rustFiles,
    coreRpcClientSource: resolvedCoreRpcClientSource,
  });
  violations.push(...hostRpcResult.violations);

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
    sharedCommandCount: hostRpcResult.sharedCommandCount,
    frontendCommandCount: hostRpcResult.frontendCommandCount,
  };
}
