# 参与 MailX

[English](CONTRIBUTING.md) | 简体中文

MailX 包含 Rust 邮件核心（`core/`）、宿主无关的共享领域 RPC 层（`host-rpc/`）、React + TypeScript + Vite + shadcn 前端（`frontend/`，经 `CoreRpcClient` 调用共享命令）、Tauri 桌面宿主（`desktop/`）与本地 MCP 服务。桌面端是当前已发布的主力产品，收发、阅读、搜索、整理、内置 AI 与本地 MCP 均已实现；自托管服务端（`server/`）与移动端 C-ABI 桥接（`mobile-ffi/`）也在工作区内，目前处于测试 / 未发布阶段。请先阅读[文档入口](docs/README.md)、[架构总览](docs/architecture/overview.md)和[路线图](docs/roadmap/README.md)，区分现有能力、手测证据与后续规划。

## 工作方式

1. 选择一个里程碑内可独立验证的任务，说明预期行为和验收证据。
2. 功能实现与对应架构、契约、测试说明一起提交。接口变动先明确调用方与兼容影响。
3. 文档中区分初始设想、后续设计与已实现行为。启动草案可以被新方案替代，不要求后续实现机械遵从；只有代码和验证证据齐备后才能标记为已实现。
4. 提交前检查 `git diff --check`，复核相对链接和敏感信息；Rust 与跨宿主 RPC 改动需执行格式、Clippy、测试、门禁（`bun run guardrails:check`）和相关构建，详见[验证指引](docs/development/validation.md)。

## 多宿主优先级与 PR 边界

MailX 采用共享核心、多宿主架构，并以桌面端为主力演进主线：

- **Tier 1（功能 PR 必需范围）**：`core` + `host-rpc` + `frontend`（`CoreRpcClient` 与共享 UI），在桌面端及自动化检查上完成验证。外部贡献者实现邮件领域功能时，**不需要**同步编写移动端界面或自托管专属管理页。
- **Tier 2（暂停推进 / 按里程碑对齐）**：自托管（`server`）与移动端（`mobile-ffi` / 未来 `mobile`）目前处于未发布 / 测试阶段，功能迭代排在桌面端之后。它们只需保持可编译并通过仓库门禁；提交大型独立的 `server` 或 `mobile` 功能 PR 前，请先开 Issue 对齐。
- **架构红线（由 `bun run guardrails:check` 强制校验）**：
  - 宿主无关的领域命令统一放在 `host-rpc/`（`mailx-host-rpc`）和 `frontend/src/lib/core-rpc-client.ts`，禁止在 `server/` 或 `mobile-ffi/` 中复制粘贴 `Args` 结构或重复编写共享命令分发分支。
  - 桌面专属 OS 能力（窗口外观、托盘、开机自启、原生文件选择器、应用内更新、本地 MCP Agent 配置、原生日历等）严格留在 `desktop/` 中，并通过 `frontend/src/lib/host/capabilities.ts` 按能力门控，禁止在 `server/` 或 `mobile-ffi/` 中添加伪无操作桩（no-op stub）。
- **Conventional Commit / PR 标题作用域**：共享产品能力使用领域作用域（`mail`、`accounts`、`compose`、`sync`、`ai`、`mcp`、`ui`、`rpc`）；仅影响单一宿主的 PR 使用明确的宿主作用域（`desktop`、`server`、`web`、`mobile`）。

## 工程约定

- Rust 使用 Cargo 与仓库固定工具链，提交 `Cargo.lock`；前端使用 Bun 工作区，提交根目录 `bun.lock`。浏览器 mock 用于界面开发，真实收发和系统能力需通过桌面宿主验证。
- Rust 核心合并业务与通用实现（包含 `core/src/mail/body_source.rs` 中的共享阅读正文源 `BodySource`），不单设 infra 包，也不依赖 Tauri 或 Axum。宿主无关的领域 RPC 命令统一收口在 `host-rpc`（`mailx-host-rpc`），由桌面端、`server` 与 `mobile-ffi` 共用；MCP 与内置助手复用核心应用服务和共享工具层。
- Rust 内部使用 `snake_case`，跨边界 JSON 使用 `camelCase`；结构化错误和权限在核心服务统一处理。
- 凭证、邮箱正文、真实附件、模型提示词原文和本地连接配置不得进入提交、日志或测试快照。测试邮件使用合成数据。
- 涉及同步、发送、HTML、权限和迁移的改动，应包含故障路径验证；普通文档排版修改无需新增测试。
- 阅读优先：附加功能（引用折叠、日期与待办识别、日历邀请、验证码、翻译、AI 摘要、助手等）出错时只能自己消失或退回不处理，信头、正文、附件和基本操作必须照常可用，错误写入诊断日志。按[阅读优先](docs/architecture/reading-first.md)实现，并补一条“该功能出错时邮件仍可读”的测试。
- `README.md` 与 `README.zh-CN.md` 必须同时更新，保持章节结构一致；`CONTRIBUTING`、`SECURITY`、`CODE_OF_CONDUCT` 同样规则，以英文版为准。用户指南在 `docs/guides/zh-CN/` 与 `docs/guides/en/` 中页面一一对应，以中文版为准。
- 提交消息遵循上述作用域约定的 Conventional Commits，例如 `docs(architecture): define mailbox sync lifecycle` 或 `feat(mail): improve thread preview`。
- 普通 PR **禁止修改** `CHANGELOG.md`（由 CI 拦截，以避免并发 PR 频繁冲突）；更新日志会在发版 PR 中根据上一个版本标签以来的合并记录统一汇总。数据库升级和表结构细节记在[数据库迁移文档](docs/architecture/database-migrations.md)。升级或回退需要用户操作时，同步更新用户指南。版本号只通过 `bun run version:bump` 或 `bun run version:set` 修改。发版步骤见[发版流程](docs/development/release.md)。

PR 描述说明行为变化、验证结果和未解决限制。初始方案调整时更新对应文档即可；重大选型可通过 [ADR](docs/adr/README.md)保留取舍理由，不需要为了改变启动草案建立额外审批流程。

## 开源与安全

项目仓库为 [GuqierMcl/MailX](https://github.com/GuqierMcl/MailX)，采用 [Apache License 2.0](LICENSE)。提交的贡献按该许可证授权。参与项目即表示同意遵守[行为准则](CODE_OF_CONDUCT.md)。

- 安全问题请按 [SECURITY.md](SECURITY.md) 私下报告，不要开公开 Issue。
- 任何 Issue、PR、日志和截图中都不要粘贴真实凭证、真实邮件内容或带真实地址的完整日志；复现请使用合成数据。
- 每个 PR 打开前都要做敏感信息检查：运行 `bun run sensitive:check`，再逐项复核 diff、提交信息与 PR 标题 / 正文，确认没有真实邮箱地址、手机号、凭证或 token、真实邮件内容，以及带用户名的本机路径（如 `/Users/<name>/…`）。`sensitive` CI 任务对 PR 的 diff 与文本运行同一脚本，它只拦截高置信度模式，其余仍以 PR 模板里的检查项为准。测试数据一律使用合成占位；如果发现了敏感信息，请私下告知维护者，不要发在公开评论里。
