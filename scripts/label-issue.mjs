import { existsSync, readFileSync } from "node:fs";
import { inferIssueLabels, LABEL_CATALOG } from "./lib/issue-labels.mjs";

const API_VERSION = "2022-11-28";
const TOKEN = process.env.GITHUB_TOKEN || "";
const REPO = process.env.GITHUB_REPOSITORY || "";

if (!TOKEN || !REPO) {
  console.error("GITHUB_TOKEN and GITHUB_REPOSITORY are required.");
  process.exit(1);
}

function loadIssue() {
  const eventPath = process.env.GITHUB_EVENT_PATH;
  if (eventPath && existsSync(eventPath)) {
    return JSON.parse(readFileSync(eventPath, "utf8")).issue || null;
  }
  return null;
}

async function githubApi(path, init = {}) {
  const res = await fetch(`https://api.github.com${path}`, {
    ...init,
    headers: {
      Accept: "application/vnd.github+json",
      Authorization: `Bearer ${TOKEN}`,
      "X-GitHub-Api-Version": API_VERSION,
      "Content-Type": "application/json",
      ...(init.headers || {}),
    },
  });
  if (!res.ok) {
    const text = await res.text();
    const err = new Error(`GitHub API ${init.method || "GET"} ${path} failed (${res.status}): ${text}`);
    err.status = res.status;
    throw err;
  }
  return res.status === 204 ? null : res.json();
}

async function ensureLabelExists(name) {
  const meta = LABEL_CATALOG[name];
  if (!meta) return;
  try {
    await githubApi(`/repos/${REPO}/labels`, {
      method: "POST",
      body: JSON.stringify({
        name,
        color: meta.color,
        description: meta.description,
      }),
    });
    console.log(`Created label: ${name}`);
  } catch (error) {
    // 422 already_exists is expected when the label is already defined.
    if (error.status !== 422) throw error;
  }
}

async function main() {
  const issue = loadIssue();
  if (!issue || issue.pull_request) {
    console.log("Not an issue event; skipping.");
    return;
  }

  const existingLabels = (issue.labels || []).map((l) => (typeof l === "string" ? l : l.name)).filter(Boolean);
  const toAdd = inferIssueLabels({
    title: issue.title || "",
    body: issue.body || "",
    existingLabels,
  });

  if (toAdd.length === 0) {
    console.log(`Issue #${issue.number}: no new labels to add.`);
    return;
  }

  for (const label of toAdd) {
    await ensureLabelExists(label);
  }

  await githubApi(`/repos/${REPO}/issues/${issue.number}/labels`, {
    method: "POST",
    body: JSON.stringify({ labels: toAdd }),
  });
  console.log(`Issue #${issue.number}: added labels [${toAdd.join(", ")}]`);
}

await main();
