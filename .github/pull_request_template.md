## What changed

<!-- Behaviour change, motivation and open limitations. English or Chinese is fine. / 行为变化、动机与未解决的限制。中英文均可。不要包含真实凭证、真实邮件内容或带真实地址的日志。 -->

## Release note

<!-- Optional: one sentence describing the user-facing change (or "none" for internal/docs-only changes). Do NOT edit CHANGELOG.md in regular PRs — CI blocks non-release PRs that touch CHANGELOG.md, and release notes are compiled in the release PR. / 可选：用一句话说明用户可见变化（纯内部或文档改动填 none）。普通 PR 请勿修改 CHANGELOG.md（CI 会拦截），更新日志会在发版 PR 中统一汇总。 -->

## Verification

<!-- Which checks ran, see docs/development/validation.md; state honestly what did not run. / 执行了哪些检查，见 docs/development/validation.md；未执行的请如实说明。 -->

- [ ] `git diff --check`
- [ ] Relevant frontend / Rust checks (`bun run check`, `bun run rust:test`, …)
- [ ] Sync, sending, HTML, permission or migration changes include failure-path verification and updated docs / 涉及同步、发送、HTML、权限或迁移时，已补充故障路径验证并更新相关文档
- [ ] `CHANGELOG.md` is untouched (regular PRs must not edit it; use the `Release note` section above instead) / 未修改 `CHANGELOG.md`（普通 PR 禁止编辑，如需说明用户可见变化请填写上方 `Release note`）
- [ ] Bilingual documents updated together: `README.md` / `README.zh-CN.md`, `CONTRIBUTING`, `SECURITY`, `CODE_OF_CONDUCT` (English is the primary version), `docs/guides/` (Chinese is the primary version) / 双语文档已同步更新：前者以英文版为准，用户指南以中文版为准
