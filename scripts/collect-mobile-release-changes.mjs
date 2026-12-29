import { execFileSync } from "node:child_process";
import {
  classifyAreas,
  extractPrNumber,
  extractPrSummary,
  formatMobileCollectedMarkdown,
  isMobileRelevantChange,
} from "./lib/release-collect.mjs";
import { MOBILE_TAG_PREFIX } from "./lib/mobile-version.mjs";
import { repoRoot, repositoryUrl } from "./lib/version.mjs";

// bun run mobile:release:collect [--from <ref>] [--to <ref>] [--json] [--no-gh]
const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const valueOf = (name) => {
  const idx = args.indexOf(name);
  return idx >= 0 ? args[idx + 1] : undefined;
};

const git = (gitArgs) =>
  execFileSync("git", gitArgs, {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  }).trim();

function resolveDefaultFromRef() {
  try {
    const tag = git(["describe", "--tags", "--abbrev=0", "--match", `${MOBILE_TAG_PREFIX}*`]);
    if (tag) return { from: tag, inclusive: false };
  } catch {
    // No mobile-v* tag exists yet; fall back to the commit that introduced mobile/package.json.
  }
  const firstMobileCommit = git([
    "log",
    "--diff-filter=A",
    "--reverse",
    "--format=%H",
    "--",
    "mobile/package.json",
  ])
    .split("\n")
    .filter(Boolean)[0];
  if (!firstMobileCommit) {
    throw new Error("找不到任何 mobile-v* 标签或 mobile/package.json 初始提交，请通过 --from 手动指定基准 ref");
  }
  return { from: firstMobileCommit, inclusive: true };
}

const explicitFrom = valueOf("--from");
const resolved = explicitFrom
  ? { from: explicitFrom, inclusive: false }
  : resolveDefaultFromRef();
const from = resolved.from;
const to = valueOf("--to") ?? "HEAD";
const useGh = !flag("--no-gh");
const asJson = flag("--json");

const urlBase = repositoryUrl(repoRoot);
const repoSlug = /^https:\/\/github\.com\/([^/]+\/[^/]+)$/.exec(urlBase)?.[1] ?? null;

const range = resolved.inclusive ? `${from}^..${to}` : `${from}..${to}`;
let rawLog = "";
try {
  rawLog = git(["log", "--no-merges", "--format=%H%x1f%h%x1f%s%x1f%an", range]);
} catch {
  // Handle root-commit edge case where `${from}^` does not exist.
  rawLog = git(["log", "--no-merges", "--format=%H%x1f%h%x1f%s%x1f%an", to]);
}

const commits = rawLog
  ? rawLog.split("\n").map((line) => {
      const [sha, shortSha, subject, author] = line.split("\x1f");
      return { sha, shortSha, subject, author };
    })
  : [];

function fetchPr(prNumber) {
  if (!useGh || !repoSlug) return null;
  try {
    const out = execFileSync(
      "gh",
      ["pr", "view", String(prNumber), "-R", repoSlug, "--json", "title,body,url,labels"],
      { cwd: repoRoot, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
    );
    const data = JSON.parse(out);
    return {
      title: data.title ?? null,
      body: data.body ?? "",
      url: data.url ?? `${urlBase}/pull/${prNumber}`,
      labels: Array.isArray(data.labels) ? data.labels.map((l) => l.name).filter(Boolean) : [],
    };
  } catch {
    return null;
  }
}

const items = [];
for (const commit of commits) {
  const files = git(["diff-tree", "--no-commit-id", "--name-only", "-r", commit.sha])
    .split("\n")
    .filter(Boolean);
  const relevance = isMobileRelevantChange(files);
  if (!relevance.relevant) continue;
  const prNumber = extractPrNumber(commit.subject);
  const pr = prNumber ? fetchPr(prNumber) : null;
  items.push({
    sha: commit.sha,
    shortSha: commit.shortSha,
    subject: commit.subject,
    author: commit.author,
    prNumber,
    prTitle: pr?.title ?? null,
    prUrl: pr?.url ?? (prNumber ? `${urlBase}/pull/${prNumber}` : null),
    labels: pr?.labels ?? [],
    areas: classifyAreas(files),
    mobileDirect: relevance.mobileDirect,
    summary: pr ? extractPrSummary(pr.body) : null,
  });
}

if (asJson) {
  console.log(JSON.stringify({ from, to, items }, null, 2));
} else {
  process.stdout.write(formatMobileCollectedMarkdown({ from, to, items }));
}
