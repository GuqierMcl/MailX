import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { RULE_SUMMARY, scanDiff, scanText } from "./lib/sensitive-info.mjs";

// bun scripts/check-sensitive-info.mjs [base] [head]
// Scans the added lines of `base...head` (default: origin/main...HEAD) and, when
// CI provides GITHUB_EVENT_PATH, the PR title and body for sensitive information.
// Exits 0 when clean, 1 when something is found, 2 on usage / git errors.
// Matched text is never printed: CI logs are public.
const [base = "origin/main", head = "HEAD"] = process.argv.slice(2);

let diff = "";
try {
  diff = execFileSync(
    "git",
    ["diff", "--unified=0", "--no-color", "--no-ext-diff", `${base}...${head}`],
    { encoding: "utf8", maxBuffer: 128 * 1024 * 1024, stdio: ["ignore", "pipe", "pipe"] },
  );
} catch (error) {
  console.error(`无法读取 ${base}...${head} 的 diff：${error.message.split("\n")[0]}`);
  process.exit(2);
}

const { findings, scanned, files } = scanDiff(diff);

/** PR title / body are only available from the event payload in CI. */
const textFindings = [];
const eventPath = process.env.GITHUB_EVENT_PATH;
if (eventPath && existsSync(eventPath)) {
  try {
    const payload = JSON.parse(readFileSync(eventPath, "utf8"));
    const pr = payload.pull_request;
    for (const [label, text] of [["title", pr?.title], ["body", pr?.body]]) {
      if (typeof text !== "string" || text.length === 0) continue;
      for (const finding of scanText(text)) textFindings.push({ ...finding, label });
    }
  } catch {
    // A payload we cannot read only means the PR text was not checked here.
  }
}

if (findings.length === 0 && textFindings.length === 0) {
  console.log(
    `Sensitive information check passed: ${scanned} added lines across ${files} files` +
      `${textFindings.length === 0 && eventPath ? " and the PR title/body" : ""}.`,
  );
  process.exit(0);
}

for (const { file, line, rule } of findings) {
  console.log(`::error file=${file},line=${line}::${RULE_SUMMARY[rule]}`);
  console.log(`${file}:${line}: ${RULE_SUMMARY[rule]}`);
}
for (const { label, line, rule } of textFindings) {
  console.log(`::error::PR ${label} line ${line}: ${RULE_SUMMARY[rule]}`);
  console.log(`PR ${label} line ${line}: ${RULE_SUMMARY[rule]}`);
}

console.log(
  "\n敏感信息检查未通过：请先移除上面位置的内容（本检查不回显原文），" +
    "并人工复核邮箱地址、真实邮件内容、截图与日志。详见 docs/development/validation.md#pr-敏感信息检查。",
);
process.exit(1);
