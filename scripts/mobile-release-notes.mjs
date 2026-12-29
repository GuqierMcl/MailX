import { MOBILE_CHANGELOG_FILE, releaseNotes } from "./lib/changelog.mjs";
import { MOBILE_TAG_PREFIX, readMobileVersion } from "./lib/mobile-version.mjs";
import { repoRoot } from "./lib/version.mjs";

// bun run mobile:release:notes [version]   prints the mobile GitHub Release body to stdout
try {
  const raw = process.argv[2] ?? readMobileVersion(repoRoot);
  const version = raw.replace(new RegExp(`^${MOBILE_TAG_PREFIX}`), "").replace(/^v/, "");
  process.stdout.write(
    releaseNotes(repoRoot, version, {
      changelogFile: MOBILE_CHANGELOG_FILE,
      footerFile: ".github/mobile-release-install-notes.md",
    }),
  );
} catch (error) {
  console.error(error.message);
  process.exit(1);
}
