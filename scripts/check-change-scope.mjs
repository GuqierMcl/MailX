import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { changedFiles, changeScope, platformScope, removedRust } from "./lib/change-scope.mjs";
import { gitIn } from "./lib/release-pr.mjs";

// bun scripts/check-change-scope.mjs <range>     e.g. base...head
// Run in a checkout of the range's head. Prints the files, then `scope=`, `website=`,
// `site-only=` and `platform=` lines for CI, which treats a failed run as a change
// that needs every check.
const [range] = process.argv.slice(2);
if (!range) {
  console.error("用法：bun scripts/check-change-scope.mjs <range>");
  process.exit(2);
}
const files = changedFiles(gitIn(process.cwd()), range);
for (const file of files) console.log(`  ${JSON.stringify(file)}`);
const { scope, website, siteOnly } = changeScope(files);
const read = (file) => {
  const path = join(process.cwd(), file);
  return existsSync(path) ? readFileSync(path, "utf8") : null;
};
const platform = platformScope(files, read, removedRust(gitIn(process.cwd()), range));
console.log(`scope=${scope}\nwebsite=${website}\nsite-only=${siteOnly}\nplatform=${platform}`);
