# 参与 MailX

[English](CONTRIBUTING.md) | 简体中文

当前已建立 Rust 邮件核心、React + TypeScript + Vite + shadcn 前端、Tauri 桌面宿主与本地 MCP 服务，收发、阅读、搜索、整理和草稿附件管理已有实现。请先阅读[文档入口](docs/README.md)、[架构总览](docs/architecture/overview.md)和[路线图](docs/roadmap/README.md)，区分现有能力、手测证据与后续规划。

## 工作方式

1. 选择一个里程碑内可独立验证的任务，说明预期行为和验收证据。
2. 功能实现与对应架构、契约、测试说明一起提交。接口变动先明确调用方与兼容影响。
3. 文档中区分初始设想、后续设计与已实现行为。启动草案可以被新方案替代，不要求后续实现机械遵从；只有代码和验证证据齐备后才能标记为已实现。
4. 提交前检查 `git diff --check`，复核相对链接和敏感信息；Rust 改动执行格式、Clippy、测试和相关构建，详见[验证指引](docs/development/validation.md)。

## 工程约定

- Rust 使用 Cargo 与仓库固定工具链，提交 `Cargo.lock`；前端使用 Bun 工作区，提交根目录 `bun.lock`。浏览器 mock 用于界面开发，真实收发和系统能力需通过桌面宿主验证。
- Rust 核心合并业务与通用实现，不单设 infra 包；不依赖 Tauri 或 Axum。桌面 UI 与 MCP 共用核心应用服务，HTTP 宿主后续接入。
- Rust 内部使用 `snake_case`，跨边界 JSON 使用 `camelCase`；结构化错误和权限在核心服务统一处理。
- 凭证、邮箱正文、真实附件、模型提示词原文和本地连接配置不得进入提交、日志或测试快照。测试邮件使用合成数据。
- 涉及同步、发送、HTML、权限和迁移的改动，应包含故障路径验证；普通文档排版修改无需新增测试。
- 阅读优先：附加功能（引用折叠、日期与待办识别、日历邀请、验证码、翻译、AI 摘要、助手等）出错时只能自己消失或退回不处理，信头、正文、附件和基本操作必须照常可用，错误写入诊断日志。按[阅读优先](docs/architecture/reading-first.md)实现，并补一条“该功能出错时邮件仍可读”的测试。
- `README.md` 与 `README.zh-CN.md` 必须同时更新，保持章节结构一致；`CONTRIBUTING`、`SECURITY`、`CODE_OF_CONDUCT` 同样规则，以英文版为准。用户指南在 `docs/guides/zh-CN/` 与 `docs/guides/en/` 中页面一一对应，以中文版为准。
- 提交消息使用 Conventional Commits，例如 `docs(architecture): define mailbox sync lifecycle`。
- 普通 PR **禁止修改** `CHANGELOG.md`（由 CI 拦截，以避免并发 PR 频繁冲突）。涉及用户可见改动时，可在 PR 描述的 `Release note` 一节中简要说明；更新日志会在发版 PR 中根据上一个版本标签以来的合并记录统一汇总。数据库升级和表结构细节记在[数据库迁移文档](docs/architecture/database-migrations.md)。升级或回退需要用户操作时，同步更新用户指南。版本号只通过 `bun run version:bump` 或 `bun run version:set` 修改。发版步骤见[发版流程](docs/development/release.md)。

PR 描述说明行为变化、验证结果和未解决限制。初始方案调整时更新对应文档即可；重大选型可通过 [ADR](docs/adr/README.md)保留取舍理由，不需要为了改变启动草案建立额外审批流程。

## 开源与安全

项目仓库为 [GuqierMcl/MailX](https://github.com/GuqierMcl/MailX)，采用 [Apache License 2.0](LICENSE)。提交的贡献按该许可证授权。参与项目即表示同意遵守[行为准则](CODE_OF_CONDUCT.md)。

- 安全问题请按 [SECURITY.md](SECURITY.md) 私下报告，不要开公开 Issue。
- 任何 Issue、PR、日志和截图中都不要粘贴真实凭证、真实邮件内容或带真实地址的完整日志；复现请使用合成数据。
