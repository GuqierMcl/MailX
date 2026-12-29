import { changedFiles } from "./lib/change-scope.mjs";
import { checkChangelogPrPolicy } from "./lib/changelog.mjs";
import { gitIn } from "./lib/release-pr.mjs";

// bun scripts/check-changelog-pr.mjs <base> <head> <kind> [labels-json]
// Exits 0 when the PR satisfies the CHANGELOG policy, 1 otherwise.
const [base, head, kind = "code", labelsJson = "[]"] = process.argv.slice(2);
if (!base || !head) {
  console.error("用法：bun scripts/check-changelog-pr.mjs <base> <head> <kind> [labels-json]");
  process.exit(2);
}

let labels = [];
try {
  const parsed = JSON.parse(labelsJson || "[]");
  if (Array.isArray(parsed)) labels = parsed;
} catch {
  labels = [];
}

const files = changedFiles(gitIn(process.cwd()), `${base}...${head}`);
const verdict = checkChangelogPrPolicy({
  files,
  isRelease: kind === "release",
  isMobileRelease: kind === "mobile-release",
  labels,
});

if (!verdict.allowed) {
  console.error(verdict.reason);
  process.exit(1);
}
console.log(verdict.reason);
