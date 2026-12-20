// Heuristics behind the pull-request sensitive-information check.
//
// Pure functions: callers pass text in and get findings back as rule keys, never
// the matched text, so CI logs and summaries cannot repeat what was leaked.
// The rules only cover patterns that are almost always a leak; e-mail addresses,
// mail content and anything else personal stay a manual PR-review item (the
// repository legitimately contains many synthetic addresses on real domains).

/** User names that are obviously placeholders, never a person's account. */
const PLACEHOLDER_USERS = new Set([
  "test",
  "user",
  "users",
  "runner",
  "example",
  "shared",
  "mock",
  "preview",
  "someone",
  "me",
  "a",
  "ab",
  "x",
]);

/** Phone numbers already used as synthetic fixtures throughout the repository. */
const PLACEHOLDER_PHONES = new Set(["13800138000", "13900001111", "13800001111", "13800009999"]);

/** Human-readable summary of each rule (never includes the matched text). */
export const RULE_SUMMARY = {
  "local-path": "home directory path exposing a user name / 暴露用户名的主目录路径",
  secret: "credential, token or private key / 凭证、token 或私钥",
  phone: "phone number that looks real / 疑似真实手机号",
};

/** Matches `/Users/<name>/`, `/home/<name>/` and `C:\Users\<name>\`; capture 1 is the user name. */
const LOCAL_PATH = /(?<![\w.-])(?:\/Users\/([\w.-]+)(?=\/)|(?<![\w.-])\/home\/([\w.-]+)(?=\/)|[A-Za-z]:[\\/]Users[\\/]([\w.-]+)(?=[\\/]))/g;

/** Common credential shapes: GitHub tokens, `sk-…` API keys, AWS keys, PEM private keys. */
const SECRET = /\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|sk-[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16})\b|-----BEGIN [A-Z ]*PRIVATE KEY-----/;

/** Mainland China mobile numbers, without a leading country code. */
const PHONE = /(?<!\d)1[3-9]\d{9}(?!\d)/g;

/**
 * Returns the rule keys a single line of text violates (empty when it looks
 * clean). The matched text is deliberately not returned.
 */
export function scanLine(line) {
  const rules = [];

  for (const match of line.matchAll(LOCAL_PATH)) {
    const user = (match[1] ?? match[2] ?? match[3] ?? "").toLowerCase();
    if (!PLACEHOLDER_USERS.has(user)) {
      rules.push("local-path");
      break;
    }
  }

  if (SECRET.test(line)) rules.push("secret");

  for (const match of line.matchAll(PHONE)) {
    if (!PLACEHOLDER_PHONES.has(match[0])) {
      rules.push("phone");
      break;
    }
  }

  return rules;
}

/** Scans a multi-line text (for example a PR body) and keeps 1-based line numbers. */
export function scanText(text) {
  const findings = [];
  text.split(/\r?\n/).forEach((line, index) => {
    for (const rule of scanLine(line)) findings.push({ rule, line: index + 1 });
  });
  return findings;
}

/**
 * Parses a unified diff (`git diff --unified=0`) into its added lines, each
 * with the path of the file and its line number in the new file. `+++`/`---`
 * headers and removed lines are skipped.
 */
export function addedLines(diff) {
  const added = [];
  let file = null;
  let nextLine = 0;

  for (const line of diff.split(/\r?\n/)) {
    if (line.startsWith("+++ ")) {
      const ref = line.slice(4).trim();
      file = ref === "/dev/null" ? null : ref.replace(/^b\//, "");
      continue;
    }
    if (line.startsWith("--- ")) continue;
    if (line.startsWith("@@ ")) {
      const match = /\+(\d+)/.exec(line);
      nextLine = match ? Number(match[1]) : 0;
      continue;
    }
    if (line.startsWith("+") && !line.startsWith("+++")) {
      if (file) added.push({ file, line: nextLine, text: line.slice(1) });
      nextLine += 1;
      continue;
    }
    if (line.startsWith("-")) continue;
    if (line.startsWith(" ") && file) nextLine += 1;
  }

  return added;
}

/** Lock files change with every dependency bump and never hold project text. */
const SKIPPED_FILES = [/^bun\.lock$/, /^Cargo\.lock$/];

/**
 * Scans the added lines of a unified diff. Returns the findings (file, line,
 * rule) and how much was looked at; the added text itself is never returned.
 */
export function scanDiff(diff) {
  const findings = [];
  const files = new Set();
  let scanned = 0;

  for (const { file, line, text } of addedLines(diff)) {
    if (SKIPPED_FILES.some((pattern) => pattern.test(file))) continue;
    files.add(file);
    scanned += 1;
    for (const rule of scanLine(text)) findings.push({ file, line, rule });
  }

  return { findings, scanned, files: files.size };
}
