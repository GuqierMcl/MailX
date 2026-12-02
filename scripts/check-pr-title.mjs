import { existsSync, readFileSync } from "node:fs";
import { validatePrTitle } from "./lib/pr-triage.mjs";

let title = process.argv[2];
if (!title) {
  const eventPath = process.env.GITHUB_EVENT_PATH;
  if (eventPath && existsSync(eventPath)) {
    const payload = JSON.parse(readFileSync(eventPath, "utf8"));
    title = payload.pull_request?.title ?? "";
  }
}

const result = validatePrTitle(title);
if (!result.ok) {
  console.error(result.reason);
  process.exit(1);
}
console.log(result.reason);
