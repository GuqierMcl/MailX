# 发版流程

本文记录版本管理、构建、草稿验证与发布流程。工程版本以根 `package.json` 为准，已发布版本与 Latest 以 [Releases](https://github.com/GuqierMcl/MailX/releases) 为准。操作系统代码签名和更新包签名分别说明；应用内更新机制见[更新器设计](../architecture/updater.md)，实际验证范围见[验证指引](validation.md)。

## 发布前检查

每次发布前按候选提交和[验证指引](validation.md)确认以下项目。实际结果记录在当次 PR 描述和 CI 运行记录，发版时在 Release 说明中概括已覆盖的平台、服务商与场景。

- **对外说明**：中英文 README、产品范围与路线图应与实现一致，区分已有能力、已知限制和后续计划。尤其核对搜索覆盖范围、本地与服务器动作的区别，以及 MCP 的授权范围。
- **发布说明与升级**：检查 `[Unreleased]` 是否涵盖面向用户的改动，并核对每条日志是否已附上对应 PR 的完整链接（有对应 PR 但遗漏的应在发版前或发版 PR 中补齐）。内部数据库升级及迁移版本只记在[数据库迁移清单](../architecture/database-migrations.md)。用户需要执行的升级步骤或注意的兼容性限制写进[升级指南](../guides/zh-CN/README.md#升级与数据保留)。跨版本升级前备份数据目录，确认账号、缓存、草稿、附件与发送记录保留。版本脚本只归并日志，升级路径需单独验证。
- **自动检查**：候选提交通过 `bun run check`、Rust 格式 / Clippy / 测试及三平台 CI，并核对 Linux AppImage 启动检查。检查结果应对应实际准备发布的提交。
- **正文边界专项验证**：修改正文 CSP、sandbox、自定义协议、链接拦截或升级 Tauri / Wry 时，按受影响行为和平台安排[专项原生验证](validation.md#body-native-validation)，记录验证方法、实际结果与未覆盖范围。普通前端和 Rust 检查不等同于真实引擎的隔离验证。
- **安装包冒烟**：对草稿中的各平台安装包验证安装启动、登录、同步、阅读、搜索、写信发信与附件、删除撤销、本机归档、退出 / 后台运行，以及 MCP、自启动和本次变更。按平台、客户端和服务商记录范围，未覆盖项明确保留为限制；既有手测或容器启动证据不能替代候选安装包的验证。
- **更新路径**：用带更新器的旧版验证升级后数据可用，检查默认自动下载、关闭开关后手动下载、立即重启与退出时安装。补齐取消、断网重试、缓存恢复和安装失败反馈，按相邻版本和跨度升级分别记录。检查方法见[更新器验证计划](../architecture/updater.md#10-验证计划)。
- **安装说明**：按实际签名状态核对首次启动提示、安装包平台 / 架构、`SHA256SUMS.txt`、各平台更新包与 `.sig`、`latest.json`。更新包验签与操作系统代码签名是两件事。
- **自托管服务端镜像**：正式发布 GitHub Release 后，确认 `.github/workflows/publish-server-image.yml` 通过 `linux/amd64` + `linux/arm64` 原生构建、零配置启动与 `healthcheck` 冒烟，并核对 `ghcr.io/guqiermcl/mailx-server` 与 CNB 国内镜像 `docker.cnb.cool/nieex/mailx/mailx-server` 的 `:<version>`、`:v<version>`（以及非预发布 Latest 对应的 `:X.Y`、`:latest`）标签均可匿名拉取。

从预发布版转为正式版时，用 `bun run version:bump release --dry-run` 预览，再执行 `bun run version:bump release`；它会去掉预发布后缀，并将 `[Unreleased]` 归并为当日的小节。随后运行 `bun run version:check --release` 和 `bun run release:notes`，按下文流程合并发版 PR、打标签、验证草稿，最后发布。

## 1. 版本规则

- 采用 SemVer：`x.y.z`，或带预发布后缀 `x.y.z-alpha.N`、`-beta.N`、`-rc.N`（`N` 从 1 开始）。顺序：`alpha < beta < rc < 正式版`。
- 所有版本号保持一致：根 `package.json`、`frontend/package.json`、`Cargo.toml` 的 `[workspace.package]`，以及 `Cargo.lock` 中各 workspace 成员。版本文件清单由脚本从 `workspaces` 和 Cargo `members` 推导，新增成员（例如 `server`）只要继承 `version.workspace = true` 就自动纳入。
- Windows 只构建 NSIS（`.exe`）。MSI 要求预发布标识为纯数字，`alpha.1` 这类后缀无法打 MSI，所以 `bundle.targets` 里不含 `msi`。

## 2. 版本脚本

脚本只改文件，不提交、不打标签；加 `--dry-run` 只预览。

| 命令 | 示例（当前版本 → 结果） |
| --- | --- |
| `bun run version:bump patch \| minor \| major` | `0.1.0` → `0.1.1` / `0.2.0` / `1.0.0`（仅正式版可用） |
| `bun run version:bump prepatch \| preminor \| premajor <alpha\|beta\|rc>` | `0.1.0` → `0.1.1-alpha.1` / `0.2.0-beta.1` / `1.0.0-rc.1` |
| `bun run version:bump pre` | `0.2.0-alpha.1` → `0.2.0-alpha.2` |
| `bun run version:bump pre beta` | `0.2.0-alpha.2` → `0.2.0-beta.1`（只能往后切，不能退回） |
| `bun run version:bump release` | `0.2.0-rc.2` → `0.2.0` |
| `bun run version:set <版本号>` | 直接设置；不高于当前版本时需 `--force` |

刻意不做的隐式行为：预发布版上执行 `patch` 会报错，而不是悄悄变成正式版。已存在同名标签的版本会被拒绝。

**首次预发布的初始化**：只有从尚未发布的正式工程版本（如 `0.1.0`）切换为更低的预发布版本（如 `0.1.0-alpha.1`）时，才需要 `bun run version:set 0.1.0-alpha.1 --force`。已经处于 alpha / beta / rc 阶段时，用 `bun run version:bump pre` 递增，不重复初始化；可先加 `--dry-run` 预览。实际当前版本以根 `package.json` 和 `version:check` 为准。

## 3. 更新日志

`CHANGELOG.md` 采用 Keep a Changelog 格式，是发布说明的唯一来源。

- **普通 PR 禁止修改 `CHANGELOG.md`**：由 CI（`scripts/check-changelog-pr.mjs`）自动拦截，避免并发 PR 频繁冲突；确需单独修复历史日志错字时，可为 PR 加上 `changelog-fix` 标签豁免。
- **发版 PR 统一汇总**：发版时运行 `bun run release:collect`（或使用项目内置的 `.agents/skills/release/SKILL.md`）收集上一个 `v*` 标签以来的提交与 PR，整理面向用户的中英双语条目写入 `## [Unreleased]`，再由 `bun run version:bump` 归并成版本小节。同一功能的多个 PR 可合并为一条精炼条目并列出全部 PR 链接。
- 按以下固定顺序分到对应分类（没有内容的分类不写）：`### 🚀 Feature`（新功能）、`### ✨ Optimization`（行为不变的改进）、`### 🩹 Fixed`（缺陷修复）、`### 🔐 Security`（HTML 隔离、凭证、权限、代理等加固）、`### 🔄 Changed`（不兼容的行为、数据格式、配置变化与移除的功能）。每条以 `- ` 开头，`bun run version:check --release` 会校验分类标题、顺序、中英 ` / ` 分隔符与末尾完整 PR 链接。
- 条目写给用户看，一行一句；测试、CI、重构、文档等内部改动不写。移动端（`mobile-ffi` / `mobile`）走独立的 `mobile-v*` 发版与 `mobile/CHANGELOG.md`，`bun run release:collect` 会将只改动移动端（`mobile-ffi/`、`mobile/` 或 `docs/architecture/mobile.md`）的提交标记为 `[unreleased-host-only]`（JSON 字段 `unreleasedHostOnly: true`），这类提交**不得写入根 `CHANGELOG.md`**；自托管 `server` 的面向用户改动随 `v*` 一并记录在根 `CHANGELOG.md` 中。结尾带 PR 的完整链接，例如 `([#25](https://github.com/GuqierMcl/MailX/pull/25))`：`#25` 这种简写在 Release 页面里会被 GitHub 自动链接，但在仓库的 `.md` 文件里不会，完整链接两处都可点击。
- **预发布版**不新增小节，发布说明取自 `[Unreleased]`，并自动加上“预发布版本”提示。
- **正式版**：`version:bump` / `version:set` 把 `[Unreleased]` 归并为 `## [x.y.z] - 日期`、留下新的空 `[Unreleased]` 并更新底部对比链接。`[Unreleased]` 为空会被拒绝；确需跳过用 `--no-changelog`。
- 发布说明末尾追加 `.github/release-install-notes.md`（安装说明：macOS 已签名并公证，Windows 未签名与钥匙串过渡提示）。内容随签名状态调整，见第 9 节。
- `bun run version:check --release` 检查日志是否可发布；`bun run release:notes [版本]` 可本地预览将要发布的说明。

## 4. 发布即推送：Pre-release 标记是开关

发版工作流**不再按版本后缀自动勾选 Pre-release**，草稿默认是普通 Release，由维护者在发布时决定。应用内更新只读 GitHub 的 **Latest Release**（`https://github.com/GuqierMcl/MailX/releases/latest/download/latest.json`），而 Latest 是最近一个非草稿、非 Pre-release 的 Release。

- **不勾 Pre-release 直接发布 = 推送给所有已经装了带更新器版本的用户**，与版本号里有没有 `alpha` / `beta` / `rc` 无关。开启自动更新的客户端会后台下载，随后提醒重启或在正常退出时安装；发布前必须按此实际影响验证草稿。
- **想发一个不推送的测试版**：勾上 Pre-release 再发布。之后要让它推送，编辑 Release 取消 Pre-release 即可（Latest 随之指向它）。
- 发布说明开头的“预发布版本”提示仍按后缀显示，和推不推送是两件事。
- 更新器只在远端版本 SemVer **高于**当前版本时提示，所以不会降级（`0.2.0-rc.1 < 0.2.0`）；装了 rc 的用户会正常收到正式版。
- **撤回一个坏版本**：在 Release 页面把它改回 Pre-release（或改回草稿）。Latest 回到上一个版本；客户端在后续成功检查时清理或替换被撤回的目标，跨进程复用缓存也要先核对新清单。已下载的运行中实例仍可能在下一次检查前退出并安装，因此不能把撤回当作即时阻止全部安装的保证；已经更新的用户不会被降级，需继续发布更高版本号的修复版。不要删除已发布的标签。
- 已发布的 `v0.1.0-alpha.1`、`v0.1.0-alpha.2` 发布时还没有内置更新器公钥，**永远不会自动更新**；用过它们的用户要手动安装第一个带更新器的版本（`v0.1.0-alpha.2` 之后的那个）。

## 5. 每次发版的步骤

1. **确认 main 的 CI 是绿的**（合并发版 PR 时 main 最新提交的 `CI result` 已通过，合并后才能只跑轻量检查），运行 `bun run release:collect` 收集上一个版本标签以来的提交与 PR（或直接使用 `release` skill）。
2. **新建发版分支**：`git switch main && git pull --ff-only && git switch -c release/vX.Y.Z`。
3. **汇总日志并改版本**：将整理好的中英双语条目写入 `CHANGELOG.md` 的 `## [Unreleased]` 下，先 `bun run version:bump … --dry-run` 看结果，再去掉 `--dry-run` 执行。
4. **检查**：`git diff`（应只有版本文件和 `CHANGELOG.md`）；`bun run version:check --release`、`bun run version:test`。发版 PR 只要保持这种改动，CI 就只跑这两项轻量检查（见下文“发版 PR 的 CI”）。
5. **提交并开 PR**：`git commit -am "chore(release): vX.Y.Z"`，推送、等 CI 通过、合并。
6. **等 `main` 的 CI 通过后打标签**（必须是合并后的 main，不是 PR 分支）：合并前 `main` 的 CI 已通过时，合并提交在 `main` 上同样只跑轻量检查，约一分钟即可打标签；否则会跑全量 CI，需要等更久。都以 `CI result` 变绿为准。提前推送的标签会被发版工作流拒绝，CI 通过后在 Actions 页重跑该次运行即可。
   ```sh
   git switch main && git pull --ff-only
   bun run version:check --release     # 仍然通过
   git tag -a vX.Y.Z -m "MailX X.Y.Z"
   git push origin vX.Y.Z
   ```
7. **等待构建**：推标签触发 `Release` 工作流（Actions 页）。依次是校验版本、四平台构建、全部成功后创建**草稿** Release。
8. **验证草稿**：在仓库 `Releases` 页找到带 `Draft` 标记的条目，下载各平台安装包，走安装、登录、同步、阅读、发信与本次变更的冒烟；核对文件名中的版本号、`SHA256SUMS.txt`、更新包 / 签名和 `latest.json`。未验证的平台或场景须在发布说明中明确；检查范围见上面的发布前检查。
9. **（可选）修改说明**：草稿的 `Edit`（铅笔）页可改正文，但只改 GitHub 上那份，不会回写 `CHANGELOG.md`。有价值的改动请同步进日志；想让正文重新生成，见第 7 节。
10. **发布**：草稿的 `Edit` 页底部点 **Publish release**（命令行：`gh release edit vX.Y.Z --draft=false`）。**发布前决定要不要勾 Pre-release**：不勾就是推送给所有用户，见第 4 节。工作流不会替你勾。
11. **观察更新**：已装带更新器版本的用户在启动约 5 秒后检查，之后每 1 小时检查，间隔从上次自动检查完成后计算。当前默认开启自动更新，发现版本后先后台下载，完成才提醒重启；关闭自动更新的用户只收到版本提示。用旧版分别验证自动与手动下载、说明与进度、立即重启、正常退出安装和数据保留，记录对应客户端版本与平台。

发版后**不需要**再把版本改成下一个开发版本；`main` 保持在最近发布的版本号，下次发版再改。

### 发版 PR 的 CI

CI 的变更检测把 PR 分成四类：只改文档、只改官网（可同时改文档）、发版、其他改动。前两类由 `scripts/check-change-scope.mjs` 判定，同样使用基准提交上的版本；只改官网时只运行 `Website` 检查，前端和三平台 Rust 检查跳过。发版 PR 的判定由 `scripts/check-release-pr.mjs` 完成（使用基准分支上的版本，PR 不能改变自己的判定方式）：改动的文件只能是版本文件和 `CHANGELOG.md`，版本必须升高，且每个版本文件都必须与在基准提交上运行 `version:bump` / `version:set` 写出的内容一字不差；`Cargo.lock` 中只允许 MailX 自身成员的版本变化。满足时只运行 `Release PR checks`（`version:check --release` 与 `version:test`），前端和三平台 Rust 检查跳过；任何其他改动或判定出错都按普通改动跑全量检查。普通改动在 PR 上的 Rust 检查范围见[验证指引](validation.md#持续集成)，推送到 `main` 时四个平台都运行完整测试。

推送到 `main` 时，只有同时满足以下条件才按发版处理、只跑上述轻量检查：推送前的 `main` 提交在 `main` 上的 `CI result` 最近一次全部为成功；从该提交到本次推送的全部改动按同一脚本（取自推送前的提交）判定为发版。这时代码与一个已通过全量检查的提交完全相同，只有版本号和日志不同，重复跑全量检查没有意义；安装包的编译仍由发版工作流在四个平台上完成。推送前的提交 CI 未完成、失败、被取消、查询出错，或推送中含其他改动时，一律跑全量检查。推送前的提交 CI 已通过、且全部改动都属于官网（`website/`、`docs/guides/`、`docs/assets/screenshots/`）时，`main` 也只跑 `Website` 检查。`main` 上其他只改文档的推送仍跑全量检查。发版工作流在构建前核对标签提交的 `CI result` 已通过。

## 6. 工作流做了什么

`.github/workflows/release.yml`：

Linux x64 与 ARM64 安装包均运行在原生 Ubuntu 24.04 runner（`ubuntu-24.04` / `ubuntu-24.04-arm`）上，通过 `scripts/build-linux-installers.sh` 与 `scripts/lib/linux-builder.Dockerfile` 在同架构 `ubuntu:22.04` 容器中构建，以 **glibc 2.35** 为基线（覆盖 Ubuntu 22.04+、Debian 12+、Deepin 23/25、openKylin 2.0 / 银河麒麟 V11 等系统）。提高系统基线时需验证新基线上的实际启动，并在发布说明里告知旧系统用户先升级操作系统。既有 x64 AppImage 更新器按架构从 Latest 选择产物，无法按用户的 Linux 版本筛选。验证过渡版本时可使用工作流产物或 GitHub Pre-release，避免旧系统提前收到不兼容的自动更新。

Linux 容器构建内部先运行 `bun scripts/prepare-linux-appimage.mjs --out /tmp/tauri-linux-appimage.json`，再把该临时配置传给 `bun run tauri build --config /tmp/tauri-linux-appimage.json`。脚本从 `ubuntu:22.04` 容器的 `pkg-config` 库目录解析 AppIndicator、Ayatana Indicator/Ido 与 dbusmenu 的五个 SONAME，检查 ELF、SONAME 和依赖闭包，并把真实文件复制到 AppImage 的 `usr/lib`。这组库由托盘后端动态加载，普通链接依赖扫描会遗漏；其余依赖和 RPATH 仍由 linuxdeploy 处理。macOS 与 Windows 继续使用原构建命令。

- **触发**：推送 `v*` 标签；或在 Actions 页手动 `Run workflow`（只构建、产物留在该次运行里 7 天，不创建 Release，用来调试工作流）。
- **verify**：标签必须等于仓库版本（`v` + `package.json` 的 `version`）；`CHANGELOG.md` 必须可发布；标签指向的提交必须是 `main` 的祖先，且该提交在 `main` 上的 `CI result` 必须已经通过（发版提交在 `main` 上的判定规则见上文“发版 PR 的 CI”）。版本后缀只决定发布说明中的预发布提示，不设置 GitHub 的 Pre-release 标记。
- **build**：macOS arm64（`macos-26`）、macOS x64（`macos-26-intel`）、Windows x64（`windows-2025`）、Windows ARM64（`windows-11-arm`，Windows 11 客户端，原生构建 `aarch64-pc-windows-msvc`）、Linux x64（`ubuntu-24.04` 宿主机上的 `ubuntu:22.04` 构建容器）、Linux ARM64（`ubuntu-24.04-arm` 宿主机上的 `ubuntu:22.04` 构建容器），都在 GitHub 的 `release` 环境里运行。`bun run tauri build` 生成 `.dmg`、`-setup.exe`、`.deb`、`.rpm`、`.AppImage`，并在 `bundle.createUpdaterArtifacts` 打开时额外生成可自更新的包（macOS `.app.tar.gz`、Windows NSIS `-setup.exe`、Linux `.AppImage`）与各自的 `.sig`。Windows 在标准 NSIS 安装包完成架构校验并收集进 `dist-release/` 后，再通过 `scripts/build-windows-portable.mjs` 启用 `--features portable` 与独立标识 `com.mailxapp.desktop.portable` 编译便携版主程序，与同架构 `mailx-mcp.exe` 一起校验 PE 架构并打包为 `MailX_<版本>_windows-<x64|arm64>-portable.zip`（纳入 `SHA256SUMS.txt` 与 CNB 镜像，不进入 `latest.json` 更新清单）。macOS 包必须用 SDK 26 或更新版本构建：macOS 26 起，用旧 SDK 构建的应用会进入兼容模式，红绿灯的大小和位置与标题栏布局不符。构建后由 `scripts/check-macos-sdk.sh` 用 `otool` 检查 `.app` 内每个可执行文件的 SDK 版本，同时识别 Intel 低部署目标使用的 `LC_VERSION_MIN_MACOSX` 与较新目标的 `LC_BUILD_VERSION`；未知或低于 26 均失败；本地开发构建使用本机的 Xcode 或命令行工具，版本可能与 CI 不同。Windows 构建后由 `scripts/check-windows-binaries.mjs` 读取主程序与 MCP sidecar 的 PE 头，确认 CPU 类型与平台一致（x64 为 `0x8664`，ARM64 为 `0xAA64`；NSIS 安装程序外壳本身始终是 x86，不在检查范围）。Linux 构建后由 `scripts/build-linux-installers.sh --check` 在 `ubuntu:22.04` 容器中执行 `scripts/check-linux-installers.sh`，核对 `.deb` / `.rpm` / `.AppImage` 架构、依赖元数据与全部 ELF 的 `GLIBC_2.35` 上限。收集时统一改为 `MailX_<版本>_<平台><扩展名>`，例如 `MailX_<版本>_macos-arm64.app.tar.gz` 与 `MailX_<版本>_macos-x64.app.tar.gz`。任一平台失败即整体失败。
- **release**：仅标签触发，全部平台成功后，用 `scripts/updater-manifest.mjs` 从收集到的包与 `CHANGELOG.md` 生成 `latest.json`（缺 `darwin-aarch64`、`darwin-x86_64`、`windows-x86_64`、`windows-aarch64`、`linux-x86_64`、`linux-aarch64` 任何一个就直接失败，不发出不完整的清单），再生成 `SHA256SUMS.txt` 并创建草稿 Release。同一标签重跑会替换自己上一次的草稿，已发布的 Release 绝不覆盖。

改动 Linux 打包或 runner 后，先通过手动 Linux AppImage 工作流验证分支上的无签名包。在 main 上手动触发 Release 工作流，核对全部构建及签名产物后再打标签。`release` 环境只允许 main 和 `v*` 标签。

## 7. 出问题时

- **构建失败**：修复走新的 PR。签名失败时会报 `TAURI_SIGNING_PRIVATE_KEY` 之类的错误：检查 `release` 环境的 secrets 是否还在，以及 `…_PASSWORD` 是否与私钥的密码一致。私钥丢失后，已安装用户无法再自动更新，只能发一个内置新公钥的过渡版本。删除标签后在新的 main 提交上重打同名标签：`git push origin :refs/tags/vX.Y.Z && git tag -d vX.Y.Z`，再按第 6 步重新打标签。草稿 Release 会被替换。
- **想改发布说明并重新生成**：改 `CHANGELOG.md` 走 PR 合并，然后同上删标签重打（版本号未发布前可以这样做）。
- **已发布的版本有严重问题**：发一个新的补丁版，**不要复用版本号**，也不要移动已发布的标签。必要时优先把有问题的 Release 改回 Pre-release（同时会自动触发 CNB 镜像同步并尝试把 CNB 的 `latest` 恢复到上一个合法版本），或改回草稿 / 删除，让 `latest` 回退到上一个版本。

## 8. 更新器签名

- 密钥是 Tauri 的 minisign 密钥对。公钥（ID `B0DE08C9ED9EA8E9`）写在 `desktop/tauri.conf.json` 的 `plugins.updater.pubkey`，随应用发布。
- 私钥与密码只放在 GitHub **`release` 环境**的 secrets：`TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`。私钥由维护者离线保管。
- 手动触发（`Run workflow`）的构建同样会进入 `release` 环境并拿到私钥：打开 `createUpdaterArtifacts` 后，没有私钥的构建会失败，所以试跑也离不开这个环境。
- 仓库的 `release` 环境已将部署分支 / 标签限制为 **`v*` 标签和 `main` 分支**。从 `main` 手动试跑可以照常进行，其他分支触发会被环境拒绝。这是 GitHub 环境设置，工作流文件里不配置。
- 第一次接入时先用手动触发（`Run workflow`）跑一遍，确认各平台的 `.sig` 都生成；手动触发只构建并上传本次运行的产物，不建 Release（`latest.json` 在 release 作业里生成，只有标签触发才会运行）。
- 私钥或密码丢失：已安装用户无法再自动更新，只能手动安装一个内置新公钥的版本。更换公钥同理，需要过渡版本。

## 9. macOS 代码签名与公证

macOS 安装包用 Apple Developer ID 签名并公证：Tauri 在构建时对 `.app`、随包的 `mailx-mcp` 和 `.dmg` 签名，并公证 `.app`、把票据装订（staple）到上面；Tauri 不公证 `.dmg`，所以工作流的 `Notarize the disk image` 步骤再用同一把 API 密钥公证 `.dmg` 并装订票据。用户下载的是 `.dmg`，它也带票据时，首次打开不需要联网向 Apple 查询。签名与更新器签名是两件事，见上一节；本文只说明操作系统这一层。

- **凭据**只放在 GitHub **`release` 环境**的 secrets，只有 macOS 构建任务读取：

  | Secret | 内容 |
  | --- | --- |
  | `APPLE_CERTIFICATE` | Developer ID Application 证书与私钥导出的 `.p12`，base64 编码 |
  | `APPLE_CERTIFICATE_PASSWORD` | 导出 `.p12` 时设置的密码 |
  | `APPLE_SIGNING_IDENTITY` | `Developer ID Application: <姓名> (<TEAMID>)` |
  | `APPLE_API_ISSUER` | App Store Connect API 密钥的 Issuer ID |
  | `APPLE_API_KEY` | API 密钥的 Key ID（10 位） |
  | `APPLE_API_PRIVATE_KEY` | `AuthKey_<KeyID>.p8` 文件内容 |

  工作流把 `.p8` 写到 runner 的临时目录并通过 `APPLE_API_KEY_PATH` 指定，文件权限为仅当前用户可读，公证结束后随 runner 销毁。

- **证书有效期**：Developer ID Application 证书约 13 个月到期，到期前需要重新签发并替换前三个 secrets。过期不影响已经签名并公证的版本（签名带安全时间戳），Team ID 不变，用户侧不会感知；但必须在上一个证书过期前完成替换，否则构建会失败。
- **构建后校验**：`release.yml` 的 `Verify the macOS signature and notarization` 步骤要求 `.app` 通过 `codesign --verify --strict`、带有 Developer ID 签名机构、hardened runtime（`codesign` 把它写在 `CodeDirectory` 行内的 `flags=…(runtime)`）与时间戳、通过 `spctl --assess`，内嵌的 `mailx-mcp` 带有同样的签名，`.dmg` 的签名可验证且 Gatekeeper 接受，并且 `.app` 与 `.dmg` 的票据都能通过 `stapler validate`。任何一项不满足即失败，并在日志里写明是哪一项，不发出未签名或公证失败的包。
- **公证等待时间**：公证要排在 Apple 的队列里，耗时不受本仓库控制。首次签名构建在构建约 15 分钟后，又在公证上等了 45 分钟以上，因此构建作业的 `timeout-minutes` 是 90 而不是原先的 60。作业在上限处被取消时，日志的最后一条通常是 `Notarizing …`，这时应确认 Apple 公证服务状态后重跑，而不是当成签名失败处理。
未签名阶段的安装版每次构建都被钥匙串当作新的应用。第一个签名版本仍会让老用户遇到一次钥匙串授权（旧条目由未签名身份创建），选择“始终允许”后，之后的签名版本沿用同一身份，不再询问。发版说明与用户指南要保留这条提示，直到确认老用户都已升级。
- **验证**：签名与公证只能在真实 macOS 上确认，验证方法与通过标准见[验证指引](validation.md)。

## 10. CNB 镜像同步

GitHub 始终是发布与更新的唯一事实源，CNB（`https://cnb.cool/NIEEX/MailX`）作为中国大陆下载与更新镜像单向同步，不阻塞主发布，也不会在草稿阶段提前暴露未验证的安装包：

- **凭据隔离**：`CNB_TOKEN` 放在独立的 GitHub **`cnb-mirror` 环境**中（部署策略仅放行 `main` 分支与 `v*` 标签，需包含仓库代码读写与触发构建权限 `repo-cnb-trigger:rw`），与持有代码签名和更新器私钥的 `release` 环境完全隔离。两个镜像工作流均校验 `github.repository == 'GuqierMcl/MailX'`，防止 fork 误推。
- **代码与标签同步**（`.github/workflows/sync-cnb.yml`）：推送 `v*` 标签、删除分支 / 标签、每 6 小时定时以及手动 `Run workflow` 时，强制单向同步全部分支与标签到 CNB。
- **AtomGit 与 Gitee 代码镜像**（`.github/workflows/sync-atomgit.yml`、`.github/workflows/sync-gitee.yml`）：与 `sync-cnb.yml` 采用相同的触发条件、串行并发锁与全分支/标签强推机制，分别通过独立的 `atomgit-mirror`（`ATOMGIT_TOKEN`）与 `gitee-mirror`（`GITEE_TOKEN`）环境（均仅放行 `main` 与 `v*`）单向同步纯代码到 `https://atomgit.com/GuqierMcl/MailX` 与 `https://gitee.com/GuqierMcl/MailX`，不同步 Release 安装包。
- **Release 与产物同步**（`.github/workflows/sync-cnb-release.yml` + `.cnb.yml` + `scripts/sync-cnb-release.mjs`）：
  - 在 GitHub Release 触发 `published` / `unpublished` / `released` / `edited` / `deleted` 事件时自动运行，或通过 Actions 页手动 `Run workflow`（输入 `tag` 与可选 `overwrite`）补同步历史版本、修复偶发上传失败。草稿本身绝不会同步到 CNB；但将已发布的版本退回草稿或删除时，工作流会自动在 CNB 上将其降级为 `prerelease` 并将 CNB 的 `latest` 恢复为当前 GitHub Latest（未曾镜像到 CNB 的普通草稿编辑会直接跳过，不触发 CNB 构建）。
  - GitHub Actions 先把最新 `main` 与目标标签推到 CNB，再调用 CNB OpenAPI 触发 `.cnb.yml` 中的 `api_trigger_mirror_release` 流水线并轮询等待完成；大文件传输完全在 CNB 构建机内网侧执行（使用 CNB 临时注入的 `$CNB_TOKEN`），避免跨境上传限速。
  - CNB 侧增量拉取 CNB 尚未缓存的二进制包与 `.sig`（以及 `SHA256SUMS.txt`、`latest.json`），核对本地 SHA-256，重写 `latest.json` 下载前缀为 `https://cnb.cool/NIEEX/MailX/-/releases/download/<TAG>/` 并保留原 minisign 签名，同时更新 `SHA256SUMS.txt` 中 `latest.json` 对应行的摘要。
  - 所有二进制包与 `.sig` 确认入库后，最后上传 `SHA256SUMS.txt` 与 `latest.json`；只有当该版本非 Pre-release 且等于 GitHub 当前 Latest 时，才在最后一步将 CNB Release 标记为 `make_latest`。若将原 Latest 改回 Pre-release、退回草稿或删除撤回，工作流会同步将其在 CNB 标记为 `prerelease` 并尝试把 CNB 上已存在的当前 GitHub Latest 恢复为 `latest`。
- **服务端容器镜像同步**（`.github/workflows/publish-server-image.yml` 的 `mirror-cnb` 作业 + `.cnb.yml` 的 `api_trigger_mirror_server_image` + `scripts/sync-cnb-server-image.mjs`）：
  - 在 GHCR 多架构镜像推送、转正或撤回回退完成后自动触发（位于 `cnb-mirror` 环境，常规发布时非阻塞、绝不影响 GHCR 主发布），通过 CNB OpenAPI 触发云端构建并由 CNB 内置临时 `$CNB_TOKEN` 按 GHCR 精确 SHA-256 manifest 摘要原样搬运全部架构与 attestation 层至公开制品库 `docker.cnb.cool/nieex/mailx/mailx-server`（严格校验每层 SHA-256，且始终最后写入 `:latest`）。
  - 如需为历史已发布版本补同步或重试 CNB 镜像，可在 Actions 页手动触发 `Publish server container image` 并勾选 `cnb_only: true`（跳过 Rust 重新编译，直接按 GHCR 已有摘要同步至 CNB）。

## 11. 移动端独立发版（`mobile-v*`）

移动端（`mobile/` 与 `mobile-ffi/`）与桌面端（`v*`）及服务端镜像**完全解耦**，拥有独立的版本号、独立的更新日志、独立的标签与独立凭据环境，高频发布移动端测试包不会消耗桌面端版本号，也不会影响桌面端应用内更新器读取的仓库 `Latest Release`（`latest.json`）：

- **版本与确定性构建号**：
  - 移动端版本唯一真源为 `mobile/package.json`（SemVer：`x.y.z` 或 `x.y.z-(alpha|beta|rc).N`，`N` 范围 `1..299`），通过 `bun run mobile:version:bump` / `mobile:version:set` 修改，由 `bun run mobile:version:check` 校验。
  - `mobile/app.config.js`（借助 `mobile/version-utils.js`）从 `mobile/package.json` 自动派生双端原生元信息，无需手工维护计数器：
    - **iOS `CFBundleShortVersionString`**：剥离预发布后缀的纯数字 `x.y.z`（满足 App Store Connect 规则）；
    - **Android `versionName`**：保留完整 SemVer（如 `0.1.0-beta.1`）；
    - **双端递增构建号（iOS `CFBundleVersion` / Android `versionCode`）**：`major * 10_000_000 + minor * 100_000 + patch * 1_000 + stage`（其中 `alpha.N → N`、`beta.N → 300 + N`、`rc.N → 600 + N`、正式版 `→ 900`），严格单调递增；仅在手动 `workflow_dispatch` 偶发重传时支持传入 `MOBILE_BUILD_NUMBER_OVERRIDE`。
- **独立更新日志与轻量 CI 快车道**：
  - 移动端面向用户的变更记录在 `mobile/CHANGELOG.md`，沿用与根 `CHANGELOG.md` 相同的中英双语 Keep a Changelog 规范及普通 PR 禁改保护（仅移动端发版 PR 或带 `changelog-fix` 标签的 PR 可修改）。
  - 发版前通过 `bun run mobile:release:collect`（或仓库内置的 `.agents/skills/release-mobile/SKILL.md`）汇总上一个 `mobile-v*` 标签以来的 `[mobile-direct]` 与影响移动端的 `[shared]` 提交，整理进 `mobile/CHANGELOG.md` 的 `[Unreleased]`。
  - 仅修改 `mobile/package.json`（与可选 `mobile/CHANGELOG.md`）且版本严格升高的 PR 命中 CI 的 `mobile-release` 快车道，仅运行 `bun run mobile:version:check --release` 与 `bun run version:test`。
- **发版工作流（`.github/workflows/release-mobile.yml`）与凭据隔离**：
  - **凭据环境**：移动端签名与上传凭据全部存放在独立的 GitHub **`mobile-release` 环境**（部署策略仅放行 `main` 分支与 `mobile-v*` 标签），与桌面端 `release` 环境完全隔离：

    | Secret | 用途 |
    | --- | --- |
    | `ANDROID_KEYSTORE_BASE64`、`ANDROID_KEYSTORE_PASSWORD`、`ANDROID_KEY_ALIAS`（可选 `ANDROID_KEY_PASSWORD`） | Android 正式发布签名密钥库（PKCS12；启用 `MAILX_REQUIRE_RELEASE_SIGNING=1` 故障闭合，验证非 `Android Debug` 签名） |
    | `IOS_DIST_CERT_P12_BASE64`、`IOS_DIST_CERT_PASSWORD`、`IOS_SIGNING_IDENTITY` | iOS `Apple Distribution` 证书与私钥（导入隔离临时钥匙串，任务结束即销毁） |
    | `IOS_PROVISIONING_PROFILE_BASE64`、`IOS_PROVISIONING_PROFILE_NAME`、`APPLE_TEAM_ID` | `com.mailxapp.mobile` 的 `App Store Connect` 描述文件与 Team ID（经 `mobile/plugins/with-mailx-ios.js` 仅作用于主 App 目标的 `Release` 配置，不影响 CocoaPods 目标） |
    | `APPLE_API_ISSUER`、`APPLE_API_KEY`、`APPLE_API_PRIVATE_KEY` | App Store Connect API 密钥，用于 `xcrun altool --upload-app` 自动上传 `.ipa` 至 TestFlight |

  - **构建与产物**：
    - **Android（`ubuntu-24.04`）**：编译 `mailx-mobile-ffi`（`--release --arm64-only`），经 `expo prebuild --platform android --clean`（`MAILX_ANDROID_ARCHS=arm64-v8a`）与 `./gradlew assembleRelease` 产出单架构正式签名 APK `MailX-Mobile_<版本>_android-arm64.apk`，校验 `apksigner` 签名与 ABI 切片，并单独归档未裁剪 `.so` 与 R8 `mapping.txt` 符号表（30 天）。
    - **iOS（`xcode-27`）**：编译 `mailx-mobile-ffi`（`--release --device-only`），经 `expo prebuild --platform ios --clean`、`xcodebuild archive` 与 `xcodebuild -exportArchive` 导出签名 `.ipa`，校验 `Apple Distribution` 签名、归档 `.dSYM` 符号表（30 天），并在 `mobile-v*` 标签触发（或手动 `workflow_dispatch` 勾选 `upload_testflight`）时自动上传至 App Store Connect（默认仅进入 **Internal TestFlight**，不会自动推送给外部测试者）。
  - **草稿发布与 CNB 镜像**：
    - `mobile-v*` 标签在双端构建均成功后，自动创建带 **`Draft` + `Pre-release`** 标记的 GitHub Release（挂 `MailX-Mobile_<版本>_android-arm64.apk`、`SHA256SUMS.txt` 与 `.github/mobile-release-install-notes.md`）。`Pre-release` 标记确保移动端发布绝不会抢占桌面端更新器依赖的仓库 `Latest Release`。
    - 维护者在安卓真机下载草稿 APK 冒烟、在 iPhone Internal TestFlight 完成冒烟后，于 GitHub 点击 **Publish release**（保持 Pre-release 勾选；`sync-cnb-release.yml` 会自动将 APK 与 `SHA256SUMS.txt` 镜像至 CNB 国内下载源且保留桌面端 CNB `latest` 不变），并在 App Store Connect 中按需将该构建加入外部测试组（External Testing）。
    - 手动 `workflow_dispatch` 可从 `main` 试跑签名与打包验证，默认不上传 TestFlight 且不创建 GitHub Release。

## 12. 尚未覆盖（后续阶段）

- **代码签名**：Windows Authenticode 尚未接入（开源项目可申请 SignPath Foundation 的免费签名，或购买 OV 证书）。macOS 已签名，但已签名安装包上的钥匙串首次授权仍需在真机按第 9 节确认。

- **应用商店正式上架与自动化**：Android 现阶段通过 GitHub Releases / CNB 镜像分发正式签名 `arm64-v8a` APK（兼容 Obtainium 跟踪更新），Google Play `.aab` 测试轨道与 F-Droid 配方待测试阶段收敛后按需接入；iOS 现阶段通过 TestFlight 分发，正式 App Store 上架素材与审核随正式版推进。

- **自托管 `server` 容器镜像分发**：`server/` 并入根 workspace 共用版本号，面向用户的改动随 `v*` 写入根 `CHANGELOG.md`，容器镜像仍与桌面发版工作流 `release.yml` 解耦，由独立工作流 `.github/workflows/publish-server-image.yml` 负责分发（`ghcr.io/guqiermcl/mailx-server`，`linux/amd64` + `linux/arm64` 原生无 GHA 缓存构建，推送后自动同步相同摘要至 CNB 国内镜像 `docker.cnb.cool/nieex/mailx/mailx-server`）。该工作流仅针对 `v*` 标签在 GitHub Release 正式发布（`published` / `released`，与持有桌面签名私钥的 `release` 环境完全隔离，草稿阶段绝不推送）且通过单架构零配置容器启动与 `healthcheck` 冒烟后发布 `:<version>` 与 `:v<version>`；仅当该版本非 Pre-release、无预发布后缀且为当前 GitHub Latest Release 时才更新 `:X.Y` 与 `:latest`（Pre-release 取消勾选转正时按 manifest 摘要直接将既有版本提升为 `:X.Y` 与 `:latest`；撤回或降级为 Pre-release / 草稿时将 `:latest` 恢复至当前 GitHub Latest；手动 `workflow_dispatch` 开启 `push: true` 时同样核对 `main` 祖先与 `CI result`，开启 `cnb_only: true` 可跳过编译直接补同步已有 GHCR 标签到 CNB）。真实 NAS / 多反向代理组合的完整验收范围另见[验证指引](validation.md)。
