---
name: release
description: 'MailX 桌面端与自托管服务端主版本发版工作流（v* 标签与根 CHANGELOG.md）。当用户要求准备或发布桌面端/服务端新版本、根据上次 v* tag 汇总根 CHANGELOG、或调用 /release 时使用；移动端独立发版请改用 release-mobile skill。'
---

# MailX 桌面端 / 服务端主版本发版工作流

本 Skill 对应 [发版流程](../../../docs/development/release.md)（桌面端 `v*` 标签与根 `CHANGELOG.md`，服务端镜像随正式 Release 自动触发）。**移动端独立发版（`mobile-v*` 标签与 `mobile/CHANGELOG.md`）请使用 `release-mobile` Skill，不要在本流程中改动 `mobile/package.json` 或 `mobile/CHANGELOG.md`。** 普通 PR 禁止修改 `CHANGELOG.md`，所有面向桌面端与自托管服务端用户的更新日志都在发版 PR 中一次性汇总生成。

## 执行步骤

### 1. 同步 `main` 并检查 CI 状态

```sh
git switch main && git pull --ff-only origin main
gh run list -R GuqierMcl/MailX --branch main --workflow ci.yml --limit 3
```

确认最新 `main` 的 `CI result` 已通过（若仍在运行，可先继续准备草稿，但合并发版 PR 前需等待它变绿，以确保合并后只跑轻量检查）。

同时在切发版分支前检查一次扩展语言词条缺口：

```sh
bun run i18n:check --report
```

日常 PR 仅强制校验 `zh-CN` / `en`，若 `zh-TW`、`ja` 等扩展语言自上次发版以来积累了未翻译词条（回退条目），应**先开一个独立的 `chore(i18n)` PR 补齐并合入 `main`**，再切 `release/vX.Y.Z` 分支（切勿把 `locales/` 改动塞进发版 PR，否则会破坏轻量 `Release PR checks`）。

### 2. 收集上一个版本标签以来的改动

运行收集脚本，获取 `<上一个 v* tag>..HEAD` 的提交、PR 标题、正文摘要与改动区域：

```sh
bun run release:collect
```

（若只需本地离线查看，可加 `--no-gh`；如需结构化输出，可加 `--json`。移动端（`mobile-ffi` / `mobile`）走独立的 `mobile-v*` 发版与 `mobile/CHANGELOG.md`，脚本会自动将只改动移动端及其专属架构文档的提交标记为 `[unreleased-host-only]` / JSON `unreleasedHostOnly: true`；自托管 `server` 的面向用户改动随 `v*` 纳入根 `CHANGELOG.md`。连续发多个预发布版时，脚本默认只收集上一个预发布 tag 以来的增量提交，应把新条目合并/追加到现有 `[Unreleased]` 中；如需从上一个正式版整体重整，显式传 `--from vX.Y.Z`。）

### 3. 确定版本号方案

若用户未指定升级类型，根据收集到的变更体量建议 `patch`、`minor`、`major` 或预发布（`prepatch` / `preminor` / `premajor` / `pre` / `release`），并向用户确认：

- **patch**：常规修复、中小体验优化或 1–3 个独立小功能；
- **minor**：成批重量级新能力、显著界面/导航改版或多项新架构模块；
- **预发布（alpha / beta / rc）**：**不轮换 `CHANGELOG.md`**——只更新 `## [Unreleased]`，禁止手工新建 `## [x.y.z-beta.1]` 这类预发布小节；`bun run version:bump` 会保留 `[Unreleased]` 不动（发布说明取自 `[Unreleased]` 并自动附带预发布提示），直到最终 `bun run version:bump release` 转为正式版时再一次性归并为 `## [x.y.z] - 日期`；
- 禁止跳过 `bun run version:bump` / `version:set` 手工改版本号。

### 4. 起草 `CHANGELOG.md` 的 `[Unreleased]` 条目

按以下规则将收集结果整理成用户可读的中英双语条目，写入 `CHANGELOG.md` 的 `## [Unreleased]` 下：

1. **严格只写用户可见变化**：
   - 必须跳过：CI / 工作流、测试、重构、代码格式化、开发脚本、Agent Skill / 协作文档、内部文档、不带来用户行为变化的依赖升级，以及所有带 `[unreleased-host-only]`（`unreleasedHostOnly: true`）标记的移动端专属提交（**严禁**将 `mobile-ffi` / `mobile` 独立发版的变更写入根 `CHANGELOG.md`）；自托管 `server` 的面向用户变化可随桌面端一并写入根 `CHANGELOG.md`；
   - 从“用户在使用 MailX 时能感知到什么变化”出发来写，不暴露内部模块名、函数名或实现细节。
2. **同类合并**：同一功能拆成多个 PR 时，优先合并为 1 条精炼条目，末尾附上所有相关 PR 的完整链接，例如 `([#253](https://github.com/GuqierMcl/MailX/pull/253), [#272](https://github.com/GuqierMcl/MailX/pull/272))`。
3. **固定分类与顺序**（空分类省略）：
   - `### 🚀 Feature`
   - `### ✨ Optimization`
   - `### 🩹 Fixed`
   - `### 🔐 Security`
   - `### 🔄 Changed`
4. **双语格式**：每条以 `- ` 开头，英文在前、中文在后，用 ` / ` 分隔，末尾附完整 Markdown PR 链接。不确定界面名称时，查阅 `locales/en/` 与 `locales/zh-CN/` 保持与 App 内用词一致。
5. **不写内部细节**：数据库迁移编号与表结构只记在 `docs/architecture/database-migrations.md`，不写进 `CHANGELOG.md`。

若用户希望先审阅文案，先展示草稿并确认后再继续下一步；若用户已明确要求直接发版，可直接进入第 5 步。

### 5. 创建发版分支、升版并校验

```sh
git switch -c release/vX.Y.Z
# 将第 4 步定稿的条目写入 CHANGELOG.md 的 ## [Unreleased] 下
bun run version:bump <patch|minor|major|...> --dry-run
bun run version:bump <patch|minor|major|...>
bun run version:check --release
bun run version:test
bun run release:notes
git diff --stat && git diff --check
```

确认 `git diff --stat` **只包含版本文件与 `CHANGELOG.md`**，这样发版 PR 才会命中轻量 CI（`Release PR checks`）。

### 6. 提交、开 PR 并合并

```sh
git commit -am "chore(release): vX.Y.Z"
git push -u origin release/vX.Y.Z
gh pr create -R GuqierMcl/MailX --base main --head release/vX.Y.Z \
  --title "chore(release): vX.Y.Z" \
  --body "Release MailX vX.Y.Z."
```

等待发版 PR 的 CI（`Release PR checks`、`Website`、`CI result`）和基准 `main` 的 `CI result` 均通过后，使用 squash 合并并删除远程分支：

```sh
gh pr merge <PR号> -R GuqierMcl/MailX --squash --delete-branch
```

### 7. 等待 `main` 轻量 CI 通过并推送标签

```sh
git switch main && git pull --ff-only origin main
bun run version:check --release
# 等待该合并提交在 main 上的 CI result 通过后再打标签
git tag -a vX.Y.Z -m "MailX X.Y.Z"
git push origin vX.Y.Z
git branch -d release/vX.Y.Z
```

获取触发的 `Release` 工作流链接并汇报给用户：

```sh
gh run list -R GuqierMcl/MailX --workflow release.yml --limit 1 --json databaseId,status,displayTitle,url
```

**重要**：推送标签只会创建**草稿 Release**；绝不替用户点击正式发布（不勾 Pre-release 发布即向所有带更新器的用户推送更新），提醒用户在构建完成后核对草稿安装包与 `SHA256SUMS.txt` 再决定发布。正式发布后，`.github/workflows/publish-server-image.yml` 会自动为该 `v*` 标签构建并推送 `ghcr.io/guqiermcl/mailx-server` 多架构镜像（非预发布且为 Latest Release 时同步更新 `:X.Y` 与 `:latest`），随后自动按相同摘要同步至 CNB 国内镜像 `docker.cnb.cool/nieex/mailx/mailx-server`，发布完成后提醒用户确认该工作流通过。
