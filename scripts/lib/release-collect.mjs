// Helpers for collecting commits and PR metadata between two git refs so a
// release PR can compile CHANGELOG.md in one pass.

const PR_SUFFIX = /\(#(\d+)\)\s*$/;
const MERGE_PR = /^Merge pull request #(\d+)\b/;
const NEXT_HEADING = /^##\s+/m;
const WHAT_CHANGED_HEADING = /^##\s+What\s+changed\s*$/im;

/** Extracts the GitHub PR number from a commit subject, or null if none. */
export function extractPrNumber(subject) {
  const suffix = PR_SUFFIX.exec(subject);
  if (suffix) return Number(suffix[1]);
  const merge = MERGE_PR.exec(subject);
  if (merge) return Number(merge[1]);
  return null;
}

function stripComments(text) {
  return text.replace(/<!--[\s\S]*?-->/g, "").trim();
}

function extractSection(body, headingPattern) {
  if (!body) return null;
  const match = headingPattern.exec(body);
  if (!match) return null;
  const rest = body.slice(match.index + match[0].length);
  const next = rest.search(NEXT_HEADING);
  const raw = next < 0 ? rest : rest.slice(0, next);
  const cleaned = stripComments(raw);
  return cleaned || null;
}

/** Extracts a short summary from `## What changed` or the top of the PR body. */
export function extractPrSummary(body, maxLength = 500) {
  if (!body) return null;
  const candidate = extractSection(body, WHAT_CHANGED_HEADING) ?? stripComments(body);
  if (!candidate) return null;
  const collapsed = candidate.replace(/\r\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
  if (collapsed.length <= maxLength) return collapsed;
  return `${collapsed.slice(0, maxLength).trimEnd()}...`;
}

const SERVER_HOST_FILE = /^(server\/|Dockerfile$|\.dockerignore$|compose(\.[^/]+)?\.ya?ml$)/;
const MOBILE_HOST_FILE = /^(mobile-ffi\/|mobile\/)/;
const MOBILE_DIRECT_FILE = /^(mobile\/|mobile-ffi\/|scripts\/build-mobile-)/;
const MOBILE_SHARED_FILE =
  /^(core\/|host-rpc\/|locales\/|frontend\/src\/generated\/|frontend\/src\/lib\/core-rpc-client\.ts$|frontend\/src\/assets\/providers\/|branding\/mobile\/)/;
const UNRELEASED_HOST_DOC = /^docs\/architecture\/mobile\.md$/;

/** Summarizes changed file paths into coarse repo areas. */
export function classifyAreas(files) {
  const areas = new Set();
  for (const file of files) {
    if (file.startsWith("core/")) areas.add("core");
    else if (file.startsWith("host-rpc/")) areas.add("host-rpc");
    else if (file.startsWith("desktop/")) areas.add("desktop");
    else if (SERVER_HOST_FILE.test(file)) areas.add("server");
    else if (MOBILE_HOST_FILE.test(file)) areas.add("mobile");
    else if (file.startsWith("frontend/")) areas.add("frontend");
    else if (file.startsWith("locales/")) areas.add("locales");
    else if (file.startsWith("mcp-bridge/") || file.startsWith("mcp-server/")) areas.add("mcp");
    else if (file.startsWith("docs/guides/")) areas.add("guides");
    else if (file.startsWith("docs/")) areas.add("docs");
    else if (file.startsWith("website/")) areas.add("website");
    else if (file.startsWith(".github/") || file.startsWith("scripts/")) areas.add("ci/scripts");
    else areas.add("root");
  }
  return [...areas].sort();
}

/**
 * Returns true when every changed file belongs exclusively to hosts that are
 * excluded from the root `v*` release (currently Mobile: `mobile-ffi/`,
 * `mobile/`, or `docs/architecture/mobile.md`, which releases independently
 * under `mobile-v*` tags and `mobile/CHANGELOG.md`).
 */
export function isUnreleasedHostOnly(files) {
  if (!files || files.length === 0) return false;
  return files.every(
    (file) =>
      MOBILE_HOST_FILE.test(file) ||
      UNRELEASED_HOST_DOC.test(file),
  );
}

/**
 * Returns whether a commit's changed files are relevant to MailX Mobile
 * (`mobileDirect` when `mobile/`, `mobile-ffi/`, or mobile Rust build scripts
 * changed; `relevant` when `mobileDirect` or shared core/RPC/locale/provider
 * assets consumed by mobile changed).
 */
export function isMobileRelevantChange(files) {
  if (!files || files.length === 0) {
    return { relevant: false, mobileDirect: false };
  }
  const mobileDirect = files.some((file) => MOBILE_DIRECT_FILE.test(file));
  if (mobileDirect) {
    return { relevant: true, mobileDirect: true };
  }
  const relevant = files.some((file) => MOBILE_SHARED_FILE.test(file));
  return { relevant, mobileDirect: false };
}

/** Formats collected mobile commits/PRs as Markdown for mobile/CHANGELOG.md drafting. */
export function formatMobileCollectedMarkdown({ from, to, items }) {
  const lines = [
    `# MailX Mobile release changes (${from}..${to})`,
    "",
    `Total mobile-relevant commits: ${items.length}`,
    "",
  ];
  for (const item of items) {
    const ref = item.prNumber
      ? `[#${item.prNumber}](${item.prUrl ?? `#${item.prNumber}`})`
      : `\`${item.shortSha}\``;
    const title = item.prTitle ?? item.subject;
    const tag = item.mobileDirect ? " [mobile-direct]" : " [shared]";
    const meta = [];
    if (item.labels?.length) meta.push(`labels: ${item.labels.join(", ")}`);
    if (item.areas?.length) meta.push(`areas: ${item.areas.join(", ")}`);
    lines.push(`## ${ref} ${title}${tag}`);
    if (meta.length) lines.push(`- ${meta.join(" | ")}`);
    if (item.summary) {
      lines.push(`- **Summary**: ${item.summary.replace(/\n+/g, " ")}`);
    }
    lines.push("");
  }
  return `${lines.join("\n").trimEnd()}\n`;
}

/** Formats collected commits/PRs as Markdown for release note drafting. */
export function formatCollectedMarkdown({ from, to, items }) {
  const lines = [
    `# Release changes (${from}..${to})`,
    "",
    `Total commits: ${items.length}`,
    "",
  ];
  for (const item of items) {
    const ref = item.prNumber
      ? `[#${item.prNumber}](${item.prUrl ?? `#${item.prNumber}`})`
      : `\`${item.shortSha}\``;
    const title = item.prTitle ?? item.subject;
    const tag = item.unreleasedHostOnly ? " [unreleased-host-only]" : "";
    const meta = [];
    if (item.labels?.length) meta.push(`labels: ${item.labels.join(", ")}`);
    if (item.areas?.length) meta.push(`areas: ${item.areas.join(", ")}`);
    lines.push(`## ${ref} ${title}${tag}`);
    if (meta.length) lines.push(`- ${meta.join(" | ")}`);
    if (item.summary) {
      lines.push(`- **Summary**: ${item.summary.replace(/\n+/g, " ")}`);
    }
    lines.push("");
  }
  return `${lines.join("\n").trimEnd()}\n`;
}
