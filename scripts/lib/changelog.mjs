// CHANGELOG.md in Keep a Changelog layout: `## [Unreleased]` on top, one
// `## [x.y.z] - date` section per stable release, link definitions at the end.
//
// Prereleases never get a section of their own. Their notes are whatever sits
// under Unreleased, and the stable release folds all of it into one section.
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { isPrerelease } from "./version.mjs";

export const CHANGELOG_FILE = "CHANGELOG.md";
export const MOBILE_CHANGELOG_FILE = "mobile/CHANGELOG.md";
export const MOBILE_TAG_PREFIX = "mobile-v";
export const CHANGELOG_FIX_LABEL = "changelog-fix";
export const CHANGELOG_CATEGORIES = [
  "### 🚀 Feature",
  "### ✨ Optimization",
  "### 🩹 Fixed",
  "### 🔐 Security",
  "### 🔄 Changed",
];
const HEADING = /^## \[([^\]]+)\].*$/gm;
// Where a section ends: the next section, or the link definitions at the end.
const SECTION_END = /^(?:## \[|\[[^\]]+\]:\s)/m;
const TRAILING_LINKS = /\(\s*\[[^\]]+\]\(https?:\/\/[^\s)]+\)(?:\s*,\s*\[[^\]]+\]\(https?:\/\/[^\s)]+\))*\s*\)$/;

const headings = (text) => [...text.matchAll(HEADING)];

/** Trimmed text under `## [name]`, or null when there is no such section. */
export function sectionBody(text, name) {
  const heading = headings(text).find((match) => match[1] === name);
  if (!heading) return null;
  const rest = text.slice(heading.index + heading[0].length);
  const end = rest.search(SECTION_END);
  return (end < 0 ? rest : rest.slice(0, end)).trim();
}

/** A section counts as written once it holds at least one list item. */
export const hasEntries = (body) =>
  body !== null && /^\s*[-*] \S/m.test(body.replace(/<!--[\s\S]*?-->/g, ""));

/** Fold Unreleased into a dated section for `version` and refresh the links. */
export function stampRelease(text, version, date, repoUrl, options = {}) {
  const { tagPrefix = "v", changelogLabel = CHANGELOG_FILE } = options;
  if (isPrerelease(version)) throw new Error("预发布版不生成更新日志小节");
  if (!hasEntries(sectionBody(text, "Unreleased"))) {
    throw new Error(`${changelogLabel} 的 [Unreleased] 下没有任何条目；先补写更新内容（或用 --no-changelog 跳过）`);
  }
  if (sectionBody(text, version) !== null) {
    throw new Error(`${changelogLabel} 已存在 [${version}] 小节`);
  }

  const stamped = text.replace(/^## \[Unreleased\].*$/m, `## [Unreleased]\n\n## [${version}] - ${date}`);
  const previous = headings(stamped)
    .map((match) => match[1])
    .filter((name) => /^\d+\.\d+\.\d+$/.test(name))
    .find((name) => name !== version);
  const currentTag = `${tagPrefix}${version}`;
  const previousTag = previous ? `${tagPrefix}${previous}` : null;
  const links =
    `[Unreleased]: ${repoUrl}/compare/${currentTag}...HEAD\n` +
    `[${version}]: ${previousTag ? `${repoUrl}/compare/${previousTag}...${currentTag}` : `${repoUrl}/releases/tag/${currentTag}`}`;
  return /^\[Unreleased\]:.*$/m.test(stamped)
    ? stamped.replace(/^\[Unreleased\]:.*$/m, links)
    : `${stamped.replace(/\n*$/, "")}\n\n${links}\n`;
}

/** Format problems within a single changelog section body. */
export function sectionFormatProblems(body, name, options = {}) {
  const { changelogLabel = CHANGELOG_FILE } = options;
  const problems = [];
  const cleaned = body.replace(/<!--[\s\S]*?-->/g, "");
  let lastCategoryIndex = -1;
  const seenCategories = new Set();

  for (const rawLine of cleaned.split("\n")) {
    const line = rawLine.trim();
    if (!line) continue;

    if (line.startsWith("### ")) {
      const idx = CHANGELOG_CATEGORIES.indexOf(line);
      if (idx < 0) {
        problems.push(
          `${changelogLabel} 的 [${name}] 包含不支持的分类标题 "${line}"（仅允许：${CHANGELOG_CATEGORIES.join("、")}）`,
        );
        continue;
      }
      if (seenCategories.has(line)) {
        problems.push(`${changelogLabel} 的 [${name}] 包含重复的分类标题 "${line}"`);
        continue;
      }
      if (idx < lastCategoryIndex) {
        problems.push(
          `${changelogLabel} 的 [${name}] 分类标题 "${line}" 顺序错误（必须按 ${CHANGELOG_CATEGORIES.join(" → ")} 排列）`,
        );
      }
      seenCategories.add(line);
      lastCategoryIndex = idx;
      continue;
    }

    if (/^[-*] \S/.test(line)) {
      const content = line.slice(2).trim();
      const preview = content.length > 60 ? `${content.slice(0, 60)}...` : content;
      const splitIdx = content.indexOf(" / ");
      if (splitIdx <= 0 || !content.slice(splitIdx + 3).trim()) {
        problems.push(`${changelogLabel} 的 [${name}] 条目缺少中英双语分隔符 " / "："${preview}"`);
      }
      if (!TRAILING_LINKS.test(content)) {
        problems.push(
          `${changelogLabel} 的 [${name}] 条目末尾缺少完整的 Markdown PR / Issue 链接（如 ([#123](https://...))）："${preview}"`,
        );
      }
    }
  }

  return problems;
}

/** Reasons this version cannot be released from the current changelog. */
export function releaseProblems(text, version, options = {}) {
  const { changelogLabel = CHANGELOG_FILE } = options;
  const name = isPrerelease(version) ? "Unreleased" : version;
  const body = sectionBody(text, name);
  if (!hasEntries(body)) {
    return [`${changelogLabel} 的 [${name}] 小节没有任何条目（以 "- " 开头的列表项）`];
  }
  return sectionFormatProblems(body, name, { changelogLabel });
}

/**
 * Policy check for pull requests: regular PRs must not edit CHANGELOG.md or
 * mobile/CHANGELOG.md. Desktop release PRs may edit CHANGELOG.md, mobile
 * release PRs may edit mobile/CHANGELOG.md, and PRs carrying the
 * `changelog-fix` label are exempted.
 */
export function checkChangelogPrPolicy({
  files,
  isRelease = false,
  isMobileRelease = false,
  labels = [],
}) {
  const hasRoot = files.includes(CHANGELOG_FILE);
  const hasMobile = files.includes(MOBILE_CHANGELOG_FILE);
  if (!hasRoot && !hasMobile) {
    return { allowed: true, reason: "CHANGELOG files unchanged" };
  }
  if (labels.some((label) => String(label).toLowerCase() === CHANGELOG_FIX_LABEL)) {
    return { allowed: true, reason: `Exempted by "${CHANGELOG_FIX_LABEL}" label` };
  }
  const blocked = [];
  if (hasRoot && !isRelease) blocked.push(CHANGELOG_FILE);
  if (hasMobile && !isMobileRelease) blocked.push(MOBILE_CHANGELOG_FILE);
  if (blocked.length === 0) {
    const allowedList = [hasRoot && CHANGELOG_FILE, hasMobile && MOBILE_CHANGELOG_FILE]
      .filter(Boolean)
      .join(", ");
    return { allowed: true, reason: `Release PR may update ${allowedList}` };
  }
  const target = blocked.join(" / ");
  return {
    allowed: false,
    reason:
      `Regular pull requests must not edit ${target}. Release notes are compiled during the corresponding release PR from merged PRs since the last tag. ` +
      `(Add the "${CHANGELOG_FIX_LABEL}" label only for standalone historical changelog fixes.)\n` +
      `普通 PR 请勿修改 ${target}。更新日志会在对应发版 PR 中根据上一个版本标签以来的合并记录统一汇总。（仅修复历史日志错字时可添加 "${CHANGELOG_FIX_LABEL}" 标签豁免。）`,
  };
}

const PRERELEASE_NOTICE =
  "> **预发布版本 / Prerelease**: 仍在开发中，功能不完整，也未经真实邮件服务商的完整兼容性验证。请勿用于唯一的邮箱工作流。 / still in development, incomplete, and not fully verified against real mail providers. Do not use it as your only mailbox workflow.";

/** The GitHub Release body for `version`. */
export function releaseNotes(dir, version, options = {}) {
  const {
    changelogFile = CHANGELOG_FILE,
    footerFile = ".github/release-install-notes.md",
  } = options;
  const text = readFileSync(resolve(dir, changelogFile), "utf8");
  const prerelease = isPrerelease(version);
  const problems = releaseProblems(text, version, { changelogLabel: changelogFile });
  if (problems.length) throw new Error(problems.join("\n"));

  const parts = [];
  if (prerelease) parts.push(PRERELEASE_NOTICE);
  parts.push(sectionBody(text, prerelease ? "Unreleased" : version));
  const link = new RegExp(`^\\[${version.replace(/\./g, "\\.")}\\]:\\s+(\\S+)`, "m").exec(text)?.[1];
  if (link && link.includes("/compare/")) parts.push(`**完整变更 / Full changelog**：${link}`);

  const footer = footerFile ? resolve(dir, footerFile) : null;
  if (footer && existsSync(footer)) parts.push(`---\n\n${readFileSync(footer, "utf8").trim()}`);
  return `${parts.join("\n\n")}\n`;
}
