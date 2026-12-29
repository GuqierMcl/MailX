import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { MOBILE_CHANGELOG_FILE, releaseProblems } from "./lib/changelog.mjs";
import {
  MOBILE_TAG_PREFIX,
  checkMobileVersion,
  isPrerelease,
} from "./lib/mobile-version.mjs";
import { repoRoot } from "./lib/version.mjs";

// bun run mobile:version:check
// bun run mobile:version:check --release
// bun run mobile:version:check --tag mobile-v0.1.0-beta.1
const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const tagIndex = args.indexOf("--tag");
const tag = tagIndex >= 0 ? args[tagIndex + 1] : undefined;

const fail = (lines) => {
  console.error(lines.join("\n"));
  process.exit(1);
};

if (tagIndex >= 0 && !tag) {
  fail([`--tag 需要一个标签名，例如 --tag ${MOBILE_TAG_PREFIX}0.1.0-beta.1`]);
}

let result;
try {
  result = checkMobileVersion(repoRoot);
} catch (error) {
  fail([error.message]);
}

if (!result.ok) {
  fail(["Mobile version mismatch:", ...result.problems.map((p) => `  ${p}`)]);
}

const problems = [];
if (tag !== undefined && tag !== `${MOBILE_TAG_PREFIX}${result.version}`) {
  problems.push(
    `标签 ${tag} 与移动端版本 ${MOBILE_TAG_PREFIX}${result.version} 不一致`,
  );
}
if (flag("--release") && problems.length === 0) {
  const changelog = readFileSync(resolve(repoRoot, MOBILE_CHANGELOG_FILE), "utf8");
  problems.push(
    ...releaseProblems(changelog, result.version, {
      changelogLabel: MOBILE_CHANGELOG_FILE,
    }),
  );
}
if (problems.length > 0) fail(problems);

const kind = isPrerelease(result.version) ? "prerelease" : "stable";
console.log(
  `MailX Mobile version ${result.version} (${kind}; iOS ${result.meta.marketingVersion} build ${result.meta.buildCode}, Android ${result.meta.version} code ${result.meta.buildCode})`,
);
