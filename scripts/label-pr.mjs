import { existsSync, readFileSync } from "node:fs";
import { planPrLabelUpdates, PR_LABEL_CATALOG } from "./lib/pr-triage.mjs";

const API_VERSION = "2022-11-28";
const TOKEN = process.env.GITHUB_TOKEN || "";
const REPO = process.env.GITHUB_REPOSITORY || "";

if (!TOKEN || !REPO) {
  console.error("GITHUB_TOKEN and GITHUB_REPOSITORY are required.");
  process.exit(1);
}

function loadPullRequest() {
  const eventPath = process.env.GITHUB_EVENT_PATH;
  if (eventPath && existsSync(eventPath)) {
    return JSON.parse(readFileSync(eventPath, "utf8")).pull_request || null;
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

async function fetchPrFiles(prNumber) {
  const files = [];
  for (let page = 1; page <= 10; page++) {
    const batch = await githubApi(`/repos/${REPO}/pulls/${prNumber}/files?per_page=100&page=${page}`);
    files.push(...batch);
    if (batch.length < 100) break;
  }
  return files;
}

async function ensureLabelExists(name) {
  const meta = PR_LABEL_CATALOG[name];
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
    if (error.status !== 422) throw error;
  }
}

async function main() {
  const pr = loadPullRequest();
  if (!pr) {
    console.log("Not a pull_request event; skipping.");
    return;
  }

  const existingLabels = (pr.labels || []).map((l) => (typeof l === "string" ? l : l.name)).filter(Boolean);
  const files = await fetchPrFiles(pr.number);
  const { toAdd, toRemove } = planPrLabelUpdates({ files, existingLabels });

  if (toAdd.length === 0 && toRemove.length === 0) {
    console.log(`PR #${pr.number}: labels already up to date.`);
    return;
  }

  try {
    for (const label of toAdd) {
      await ensureLabelExists(label);
    }
    if (toAdd.length > 0) {
      await githubApi(`/repos/${REPO}/issues/${pr.number}/labels`, {
        method: "POST",
        body: JSON.stringify({ labels: toAdd }),
      });
    }
    for (const label of toRemove) {
      try {
        await githubApi(`/repos/${REPO}/issues/${pr.number}/labels/${encodeURIComponent(label)}`, {
          method: "DELETE",
        });
      } catch (error) {
        if (error.status !== 404) throw error;
      }
    }
    console.log(`PR #${pr.number}: added [${toAdd.join(", ")}], removed [${toRemove.join(", ")}]`);
  } catch (error) {
    // Fork pull_request events receive a read-only GITHUB_TOKEN; do not fail the PR.
    if (error.status === 403) {
      console.log(`Skipping PR labeling due to read-only token (likely fork PR): ${error.message}`);
      return;
    }
    throw error;
  }
}

await main();
