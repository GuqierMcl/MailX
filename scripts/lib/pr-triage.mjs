// Pure helpers for PR title validation (Conventional Commits) and
// deterministic PR auto-labeling (area + size).
import { LABEL_CATALOG as ISSUE_LABEL_CATALOG } from "./issue-labels.mjs";

export const PR_LABEL_CATALOG = {
  ...ISSUE_LABEL_CATALOG,
  website: { color: "0e8a16", description: "Website and docs site" },
  ci: { color: "ededed", description: "CI workflows and repository scripts" },
  "size/XS": { color: "0e8a16", description: "Very small change (< 20 lines)" },
  "size/S": { color: "5cb85c", description: "Small change (20-99 lines)" },
  "size/M": { color: "fbca04", description: "Medium change (100-399 lines)" },
  "size/L": { color: "f0ad4e", description: "Large change (400-999 lines)" },
  "size/XL": { color: "d93f0b", description: "Extra-large change (1000+ lines)" },
};

export const ALLOWED_PR_TYPES = [
  "feat",
  "fix",
  "ui",
  "docs",
  "chore",
  "ci",
  "refactor",
  "test",
  "perf",
  "build",
  "style",
  "revert",
];

const CONVENTIONAL_TITLE = new RegExp(
  `^(${ALLOWED_PR_TYPES.join("|")})(?:\\([a-z0-9._/-]+\\))?!?:\\s+\\S`,
);
const GITHUB_REVERT_TITLE = /^Revert\s+".+"$/;

/** Validates that a PR title follows Conventional Commits. */
export function validatePrTitle(title) {
  const trimmed = String(title || "").trim();
  if (CONVENTIONAL_TITLE.test(trimmed) || GITHUB_REVERT_TITLE.test(trimmed)) {
    return { ok: true, reason: `PR title OK: ${trimmed}` };
  }
  return {
    ok: false,
    reason:
      `PR title must follow Conventional Commits: <type>(<optional-scope>): <summary>\n` +
      `Allowed types: ${ALLOWED_PR_TYPES.join(", ")}\n` +
      `Examples: "feat(mail): add swipe actions", "fix(sync): handle empty SEARCH response", "docs: update README"\n` +
      `PR 标题需符合 Conventional Commits 格式（如 "feat(mail): ..."、"fix(sync): ..."、"docs: ..."），因为合并时 PR 标题会直接作为 main 分支的提交信息。`,
  };
}

const AREA_PATH_RULES = [
  {
    label: "area:accounts",
    patterns: [
      /^core\/src\/accounts\/(identities|alias_smtp|oauth|verification|mod|model|removal)\b/,
      /^core\/src\/identities\//,
      /^core\/src\/storage\/(identities|alias_smtp|identity_suggestions)\b/,
      /^host-rpc\/src\/accounts\b/,
      /^desktop\/src\/identities\.rs$/,
      /^frontend\/src\/features\/accounts\//,
    ],
  },
  {
    label: "area:sync",
    patterns: [
      /^core\/src\/sync\//,
      /^core\/src\/imap\//,
      /^core\/src\/ews\//,
      /^core\/src\/accounts\/(sync_plan|moves|messages)\b/,
      /^core\/src\/storage\/(messages|moves)\b/,
      /^host-rpc\/src\/sync\b/,
    ],
  },
  {
    label: "area:compose",
    patterns: [
      /^core\/src\/drafts\//,
      /^core\/src\/send\//,
      /^core\/src\/smtp\//,
      /^core\/src\/accounts\/(drafts|outbox|signatures|templates|sent_copies|attachments)\b/,
      /^core\/src\/storage\/(drafts|outbox|templates|attachments)\b/,
      /^host-rpc\/src\/(drafts|outbox|identities|signatures|templates)\b/,
      /^desktop\/src\/(compose|templates)\.rs$/,
      /^frontend\/src\/features\/(composer|outbox)\//,
    ],
  },
  {
    label: "area:reading",
    patterns: [
      /^core\/src\/mail\//,
      /^core\/src\/translation\//,
      /^core\/src\/verification_codes\//,
      /^core\/src\/storage\/bodies\.rs$/,
      /^host-rpc\/src\/(emails|translation|action_items)\b/,
      /^frontend\/src\/features\/mail\//,
    ],
  },
  {
    label: "area:ai",
    patterns: [
      /^core\/src\/ai\//,
      /^core\/src\/assistant\//,
      /^core\/src\/app\/ai\b/,
      /^host-rpc\/src\/(ai|assistant|compose_assist)\b/,
      /^frontend\/src\/features\/ai\//,
    ],
  },
  {
    label: "area:mcp",
    patterns: [/^mcp-bridge\//, /^mcp-server\//, /^core\/src\/tools\//],
  },
  {
    label: "area:ui",
    patterns: [
      /^frontend\/src\/features\/(shell|settings|now|lifecycle)\//,
      /^frontend\/src\/index\.css$/,
      /^desktop\/src\/(window_chrome|unread_icons|trackpad|app_menu|lifecycle)\.rs$/,
      /^desktop\/src\/trackpad\//,
      /^locales\//,
    ],
  },
  {
    label: "platform:ios",
    patterns: [
      /^mobile-ffi\//,
      /^mobile\/(?!android\/|modules\/mailx-core\/android\/)/,
    ],
  },
  {
    label: "platform:android",
    patterns: [
      /^mobile-ffi\//,
      /^mobile\/(?!ios\/|modules\/mailx-core\/ios\/)/,
    ],
  },
  {
    label: "platform:server",
    patterns: [
      /^server\//,
      /^Dockerfile$/,
      /^\.dockerignore$/,
      /^compose(\.[^/]+)?\.ya?ml$/,
    ],
  },
  {
    label: "website",
    patterns: [/^website\//, /^docs\/guides\//, /^docs\/assets\/screenshots\//],
  },
  {
    label: "documentation",
    patterns: [/^docs\//, /^(README|CONTRIBUTING|SECURITY|CODE_OF_CONDUCT)(\.[^/]+)?\.md$/],
  },
  {
    label: "ci",
    patterns: [/^\.github\//, /^scripts\//],
  },
];

/** Infers area / domain labels from changed file paths. */
export function inferPrAreaLabels(filenames) {
  const matched = [];
  for (const rule of AREA_PATH_RULES) {
    if (filenames.some((file) => rule.patterns.some((re) => re.test(file)))) {
      matched.push(rule.label);
    }
  }
  return matched;
}

const SIZE_IGNORED_PATHS = [
  /^Cargo\.lock$/,
  /^bun\.lock$/,
  /^mobile\/bun\.lock$/,
  /^frontend\/src\/generated\//,
  /^docs\/assets\/screenshots\//,
];

/**
 * Computes a `size/*` label from PR file stats (`{ filename, additions, deletions }`),
 * ignoring lockfiles and generated outputs.
 */
export function inferPrSizeLabel(files) {
  let total = 0;
  for (const file of files) {
    if (SIZE_IGNORED_PATHS.some((re) => re.test(file.filename))) continue;
    total += (file.additions || 0) + (file.deletions || 0);
  }
  if (total < 20) return "size/XS";
  if (total < 100) return "size/S";
  if (total < 400) return "size/M";
  if (total < 1000) return "size/L";
  return "size/XL";
}

/**
 * Plans non-destructive PR label updates:
 * - Adds matched area labels not already present.
 * - Replaces any stale `size/*` label when the PR size changes.
 * - Never removes human-applied non-size labels.
 */
export function planPrLabelUpdates({ files, existingLabels = [] }) {
  const existing = new Set(existingLabels);
  const filenames = files.map((f) => f.filename);
  const areaLabels = inferPrAreaLabels(filenames);
  const sizeLabel = inferPrSizeLabel(files);

  const toAdd = [];
  for (const label of [...areaLabels, sizeLabel]) {
    if (!existing.has(label) && !toAdd.includes(label)) {
      toAdd.push(label);
    }
  }

  const toRemove = existingLabels.filter((label) => label.startsWith("size/") && label !== sizeLabel);
  return { toAdd, toRemove };
}
