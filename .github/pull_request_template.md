## What changed

<!-- Behaviour change, motivation and open limitations. English or Chinese is fine. / 行为变化、动机与未解决的限制。中英文均可。不要包含真实凭证、真实邮件内容或带真实地址的日志。 -->

## Verification

<!-- Which checks ran, see docs/development/validation.md; state honestly what did not run. / 执行了哪些检查，见 docs/development/validation.md；未执行的请如实说明。 -->

- [ ] `git diff --check`
- [ ] Relevant frontend / Rust checks (`bun run check`, `bun run rust:test`, …)
- [ ] Shared domain RPC commands live in `host-rpc` + `CoreRpcClient` (no per-host duplication or fake desktop stubs; `bun run guardrails:check` passes) / 共享领域 RPC 命令统一放在 `host-rpc` 与 `CoreRpcClient`（无跨宿主重复分发或伪桌面桩；`bun run guardrails:check` 通过）
- [ ] Hosts verified are stated clearly above (`Desktop`, `Browser mock`, `Self-hosted server`, `mobile-ffi`, …) and anything not verified is noted honestly / 已在上方明确说明实际验证过的宿主（`Desktop`、`Browser mock`、自托管 `server`、`mobile-ffi` 等），未验证项已如实注明
- [ ] Sync, sending, HTML, permission or migration changes include failure-path verification and updated docs / 涉及同步、发送、HTML、权限或迁移时，已补充故障路径验证并更新相关文档
- [ ] Sensitive information check: ran `bun run sensitive:check` and reviewed the diff, commit messages and PR title/body for real addresses, phone numbers, credentials, mail content or local user paths / 已完成敏感信息检查：运行 `bun run sensitive:check`，并复核 diff、提交信息与 PR 标题 / 正文没有真实地址、手机号、凭证、邮件内容或带用户名的本机路径
- [ ] `CHANGELOG.md` is untouched (regular PRs must not edit it; release notes are compiled in the release PR) / 未修改 `CHANGELOG.md`（普通 PR 禁止编辑，更新日志会在发版 PR 中统一汇总）
- [ ] Bilingual documents updated together: `README.md` / `README.zh-CN.md`, `CONTRIBUTING`, `SECURITY`, `CODE_OF_CONDUCT` (English is the primary version), `docs/guides/` (Chinese is the primary version) / 双语文档已同步更新：前者以英文版为准，用户指南以中文版为准
