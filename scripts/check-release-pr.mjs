import { classifyMobileReleaseChange, classifyReleaseChange, gitIn } from "./lib/release-pr.mjs";

// bun scripts/check-release-pr.mjs <base> <head>
// Prints why, then `release`, `mobile-release`, or `code` as the last line.
// CI treats anything other than `release` or `mobile-release` as a code change.
const [base, head] = process.argv.slice(2);
if (!base || !head) {
  console.error("用法：bun scripts/check-release-pr.mjs <base> <head>");
  process.exit(2);
}
const git = gitIn(process.cwd());
const desktop = classifyReleaseChange(git, base, head);
if (desktop.release) {
  console.log(desktop.reason);
  console.log("release");
  process.exit(0);
}
const mobile = classifyMobileReleaseChange(git, base, head);
if (mobile.release) {
  console.log(mobile.reason);
  console.log("mobile-release");
  process.exit(0);
}
console.log(desktop.reason);
console.log("code");
