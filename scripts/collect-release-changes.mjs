import { execFileSync } from "node:child_process";
import {
  classifyAreas,
  extractPrNumber,
  extractPrSummary,
  formatCollectedMarkdown,
  isUnreleasedHostOnly,
} from "./lib/release-collect.mjs";
import { repoRoot, repositoryUrl } from "./lib/version.mjs";

// bun run release:collect [--from <ref>] [--to <ref>] [--json] [--no-gh]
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

const from = valueOf("--from") ?? git(["describe", "--tags", "--abbrev=0", "--match", "v*"]);
const to = valueOf("--to") ?? "HEAD";
const useGh = !flag("--no-gh");
const asJson = flag("--json");

const urlBase = repositoryUrl(repoRoot);
const repoSlug = /^https:\/\/github\.com\/([^/]+\/[^/]+)$/.exec(urlBase)?.[1] ?? null;

const rawLog = git(["log", "--no-merges", "--format=%H%x1f%h%x1f%s%x1f%an", `${from}..${to}`]);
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

const items = commits.map((commit) => {
  const files = git(["diff-tree", "--no-commit-id", "--name-only", "-r", commit.sha])
    .split("\n")
    .filter(Boolean);
  const prNumber = extractPrNumber(commit.subject);
  const pr = prNumber ? fetchPr(prNumber) : null;
  return {
    sha: commit.sha,
    shortSha: commit.shortSha,
    subject: commit.subject,
    author: commit.author,
    prNumber,
    prTitle: pr?.title ?? null,
    prUrl: pr?.url ?? (prNumber ? `${urlBase}/pull/${prNumber}` : null),
    labels: pr?.labels ?? [],
    areas: classifyAreas(files),
    unreleasedHostOnly: isUnreleasedHostOnly(files),
    summary: pr ? extractPrSummary(pr.body) : null,
  };
});

if (asJson) {
  console.log(JSON.stringify({ from, to, items }, null, 2));
} else {
  process.stdout.write(formatCollectedMarkdown({ from, to, items }));
}
