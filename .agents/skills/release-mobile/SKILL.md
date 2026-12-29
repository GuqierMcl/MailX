---
name: release-mobile
description: 'MailX 移动端（iOS / Android）独立发版工作流（mobile-v* 标签与 mobile/CHANGELOG.md）。当用户要求准备或发布移动端测试版/正式版、根据上次 mobile-v* tag 汇总移动端更新日志、或调用 /release-mobile 时使用；自动收集移动端相关提交与 PR、生成中英双语更新日志、升版开轻量发版 PR 并按流程打 mobile-v* 标签触发 Android 签名 APK 与 iOS TestFlight 构建。'
---

# MailX 移动端独立发版工作流

本 Skill 对应 [发版流程 · 移动端独立发版](../../../docs/development/release.md#11-移动端独立发版mobile-v)。移动端（iOS / Android）使用独立的版本号（`mobile/package.json`）、独立的更新日志（`mobile/CHANGELOG.md`）、独立的标签前缀（`mobile-v*`）与独立发版工作流（`.github/workflows/release-mobile.yml`），**绝不修改根 `package.json`、Cargo workspace 版本或根 `CHANGELOG.md`，也不会触发桌面端 `latest.json` 自动更新**。

普通 PR 禁止修改 `mobile/CHANGELOG.md`，所有面向移动端用户的更新日志都在移动端发版 PR 中一次性汇总生成。

## 执行步骤

### 1. 同步 `main` 并检查 CI 状态

```sh
git fetch origin main
# 若当前 worktree 可切换 main 则切至 main；若 main 已被其他 worktree 占用，可直接基于 origin/main 建发版分支
gh run list -R GuqierMcl/MailX --branch main --workflow ci.yml --limit 3
```

确认最新 `origin/main` 的 `CI result` 已通过（若仍在运行，可先起草日志，但合并发版 PR 前需等待它变绿，以确保合并到 `main` 后只跑 1 分钟轻量检查）。

### 2. 收集上一个 `mobile-v*` 标签以来的移动端相关改动

运行移动端收集脚本，自动筛出 `<上一个 mobile-v* tag>..HEAD` 中影响移动端的提交与 PR（无历史 `mobile-v*` 标签时会自动回溯至首次引入 `mobile/package.json` 的提交）：

```sh
bun run mobile:release:collect
```

（离线查看可加 `--no-gh`；结构化输出可加 `--json`；如需覆盖起始 ref 可显式传 `--from <ref>`。）

脚本会将提交分为两类：
- **`[mobile-direct]`**：直接修改了 `mobile/`、`mobile-ffi/` 或移动端 Rust 构建脚本的提交；
- **`[shared]`**：只修改了共享层（`core/`、`host-rpc/`、`locales/`、`frontend/src/generated/`、`frontend/src/lib/core-rpc-client.ts`、`frontend/src/assets/providers/`、`branding/mobile/`）的提交。

### 3. 确定移动端版本号方案

检查当前移动端版本与衍生构建号：

```sh
bun run mobile:version:check
```

若用户未指定升级类型，根据收集到的变更体量建议并向用户确认：

- **预发布阶段（`alpha` / `beta` / `rc`）**：
  - 首次从 `0.1.0-alpha.1` 进入 Beta：`bun run mobile:version:bump pre beta` → `0.1.0-beta.1`；
  - 同阶段递增：`bun run mobile:version:bump pre` → `0.1.0-beta.2`；
  - 预发布版**不轮换 `mobile/CHANGELOG.md`**——所有条目统一维护在 `## [Unreleased]` 下，禁止手工新建 `## [0.1.0-beta.1]` 小节；连续发多个预发布版时，将本次新增条目追加/合并到现有 `## [Unreleased]` 中；
- **转正 / 正式版升级**：`bun run mobile:version:bump release` 或 `patch | minor | major`，脚本会自动将 `[Unreleased]` 归并为 `## [x.y.z] - 日期` 并更新底部 `mobile-v*` 对比链接；
- 禁止跳过 `bun run mobile:version:bump` / `mobile:version:set` 手工编辑 `mobile/package.json`（iOS 纯数字 `CFBundleShortVersionString`、Android `versionName` 与双端单调递增 `buildCode` 均由 `mobile/app.config.js` 自动派生，严禁硬编码）。

### 4. 起草 `mobile/CHANGELOG.md` 的 `[Unreleased]` 条目

按以下规则将收集结果整理成移动端用户可读的中英双语条目，写入 `mobile/CHANGELOG.md` 的 `## [Unreleased]` 下：

1. **严格只写移动端用户可见变化**：
   - 必须跳过：CI / 工作流、测试、重构、开发脚本、Agent Skill、文档、不带来行为变化的依赖升级，以及纯桌面端/服务端改动；
   - 对于 `[shared]` 提交，**必须核对移动端界面是否已接入对应能力**（例如仅桌面端 UI 消费的新设置或桌面菜单改动不得写入 `mobile/CHANGELOG.md`，而底层 IMAP/SMTP/Graph 同步修复、正文字体/净化修复、E2EE 同步增强等移动端真实受益的改动应写入）。
2. **同类合并**：同一功能拆成多个 PR 时，合并为 1 条精炼条目并列出所有相关 PR 的完整链接，例如 `([#902](https://github.com/GuqierMcl/MailX/pull/902), [#921](https://github.com/GuqierMcl/MailX/pull/921))`。
3. **固定分类与顺序**（空分类省略）：
   - `### 🚀 Feature`
   - `### ✨ Optimization`
   - `### 🩹 Fixed`
   - `### 🔐 Security`
   - `### 🔄 Changed`
4. **双语格式与用词一致**：每条以 `- ` 开头，英文在前、中文在后，用 ` / ` 分隔，末尾附完整 Markdown PR 链接。不确定移动端界面名称时，同时查阅 `mobile/src/i18n/mobile-catalog.ts` 与 `locales/{en,zh-CN}/` 保持与 App 内用词一致。
5. **不写内部细节**：数据库迁移编号与内部表结构只记在 `docs/architecture/database-migrations.md`，不写进 `mobile/CHANGELOG.md`。

若用户希望先审阅文案，先展示草稿并确认后再继续下一步；若用户已明确要求直接发版，可直接进入第 5 步。

### 5. 创建移动端发版分支、升版并校验

```sh
git switch -c release/mobile-vX.Y.Z origin/main
# 将第 4 步定稿的条目写入 mobile/CHANGELOG.md 的 ## [Unreleased] 下
bun run mobile:version:bump <pre beta|pre|release|patch|...> --dry-run
bun run mobile:version:bump <pre beta|pre|release|patch|...>
bun run mobile:version:check --release
bun run version:test
bun run mobile:release:notes
git diff --stat && git diff --check
```

确认 `git diff --stat` **只包含 `mobile/package.json` 与 `mobile/CHANGELOG.md`**，这样 PR 与合并后的 `main` 才会命中 1 分钟轻量 CI（`Release PR checks`）。

### 6. 提交、开 PR 并合并

```sh
git commit -am "chore(mobile): release mobile-vX.Y.Z"
git push -u origin release/mobile-vX.Y.Z
gh pr create -R GuqierMcl/MailX --base main --head release/mobile-vX.Y.Z \
  --title "chore(mobile): release mobile-vX.Y.Z" \
  --body "Release MailX Mobile mobile-vX.Y.Z."
```

等待发版 PR 的轻量 CI（`Release PR checks`、`CI result`）和基准 `main` 的 `CI result` 均通过后，使用 squash 合并并清理分支：

```sh
gh pr merge <PR号> -R GuqierMcl/MailX --squash
git push origin --delete release/mobile-vX.Y.Z || true
```

### 7. 等待 `main` 轻量 CI 通过并推送 `mobile-v*` 标签

```sh
git fetch origin main
# 确认合并提交在 main 上的 CI result 已变绿（约 1 分钟）
gh run list -R GuqierMcl/MailX --branch main --workflow ci.yml --limit 3
git tag -a mobile-vX.Y.Z -m "MailX Mobile X.Y.Z" origin/main
git push origin mobile-vX.Y.Z
```

获取触发的 `Release Mobile` 工作流链接并汇报给用户：

```sh
gh run list -R GuqierMcl/MailX --workflow release-mobile.yml --limit 1 --json databaseId,status,displayTitle,url
```

**重要**：
- 推送 `mobile-v*` 标签会自动完成：① 构建并校验正式签名 Android `arm64-v8a` APK；② 构建并校验签名 iOS `.ipa` 并自动上传至 **App Store Connect（仅进入 Internal TestFlight，不会自动推给外部测试者）**；③ 在 GitHub 创建带 **`Draft` + `Pre-release`** 标记的草稿 Release（绝不改动桌面端依赖的仓库 `Latest` 指针）。
- **绝不替用户点击 Publish release 或开启外部 TestFlight 分发**：提醒用户在构建完成后，先在安卓真机下载草稿 APK 冒烟、在 iPhone TestFlight 内部测试装新构建冒烟，确认无误后再：① 在 GitHub Releases 点 **Publish release**（保持 Pre-release 勾选；会自动触发 CNB 国内镜像同步）；② 在 App Store Connect 中将该构建加入外部测试组（External Testing）。
