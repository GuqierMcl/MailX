# MailX Mobile 更新日志

本文件记录 **MailX 移动端（iOS / Android）** 的用户可见变更，独立于根仓库桌面端 `CHANGELOG.md`。遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 约定，版本规则为 SemVer（标签格式 `mobile-vX.Y.Z` / `mobile-vX.Y.Z-(alpha|beta|rc).N`）。

<!--
普通 PR 请勿修改本文件（由 CI 门禁拦截；仅移动端发版 PR 或带 `changelog-fix` 标签的历史错字修复 PR 可修改）。
移动端发版前运行 `bun run mobile:release:collect` 汇总上一个 `mobile-v*` 标签以来的相关提交与 PR，整理面向移动端用户的中英双语条目写入下方 `## [Unreleased]`：
- 按固定分类顺序编写（无内容的分类不写）：
  `### 🚀 Feature` → `### ✨ Optimization` → `### 🩹 Fixed` → `### 🔐 Security` → `### 🔄 Changed`
- 每条以 `- ` 开头，英文在前、中文在后，用 ` / ` 分隔，末尾附完整 PR 链接，例如：
  `- Support swipe actions in inbox. / 支持收件箱滑动整理。 ([#123](https://github.com/GuqierMcl/MailX/pull/123))`
-->

## [Unreleased]

### 🚀 Feature

- Launch MailX Mobile for iOS and Android with a shared local-first engine, iOS Liquid Glass and Android clean controls, unified inbox, folder drawer, and conversation view. / 推出 iOS 与 Android 双端 MailX 移动端，基于共享本地优先引擎提供双端原生质感界面、统一收件箱、文件夹抽屉与对话视图。 ([#414](https://github.com/GuqierMcl/MailX/pull/414), [#684](https://github.com/GuqierMcl/MailX/pull/684), [#832](https://github.com/GuqierMcl/MailX/pull/832), [#843](https://github.com/GuqierMcl/MailX/pull/843), [#891](https://github.com/GuqierMcl/MailX/pull/891))
- Support Microsoft OAuth 2.0 sign-in for Outlook and Microsoft 365 alongside IMAP/SMTP presets (Gmail App Password, iCloud, QQ, 163, 126, Fastmail, Yahoo, Yandex, 189, LINUX DO) and custom servers with per-account proxy routing. / 支持 Outlook 与 Microsoft 365 的 Microsoft OAuth 2.0 登录，以及多款邮箱服务商预设（Gmail 应用专用密码、iCloud、QQ、163、126、Fastmail、Yahoo、Yandex、189、LINUX DO）与支持按账号独立代理路由的自定义 IMAP/SMTP 服务器。 ([#600](https://github.com/GuqierMcl/MailX/pull/600), [#671](https://github.com/GuqierMcl/MailX/pull/671), [#829](https://github.com/GuqierMcl/MailX/pull/829), [#902](https://github.com/GuqierMcl/MailX/pull/902), [#921](https://github.com/GuqierMcl/MailX/pull/921))
- Support rich-text email composing, reply/forward quote folding, inline CID images, file and photo attachments, Chinese Pinyin recipient suggestions, local drafts, scheduled send, undo send, and outbox recovery. / 支持富文本写信、回复/转发引用折叠、内嵌图片、文件与相册附件、中文拼音与首字母收件人联想、本地草稿、定时发送、撤销发送与发件箱异常恢复。 ([#694](https://github.com/GuqierMcl/MailX/pull/694), [#698](https://github.com/GuqierMcl/MailX/pull/698), [#891](https://github.com/GuqierMcl/MailX/pull/891), [#902](https://github.com/GuqierMcl/MailX/pull/902))
- Support swipe actions with undo, local archive, snooze, "Set aside" parking, tags, full-text local search with keyword highlighting, one-tap verification code copy (with optional mark-as-read), configurable auto-mark-as-read delay, and optional reply quote folding. / 支持滑动快捷整理与撤销、本机归档、稍后提醒、「搁置」暂存、标签管理、带关键词高亮的本地全文搜索、验证码一键复制（支持复制后自动标为已读）、打开邮件延迟标为已读及引用折叠开关。 ([#808](https://github.com/GuqierMcl/MailX/pull/808), [#843](https://github.com/GuqierMcl/MailX/pull/843), [#848](https://github.com/GuqierMcl/MailX/pull/848), [#871](https://github.com/GuqierMcl/MailX/pull/871), [#891](https://github.com/GuqierMcl/MailX/pull/891), [#914](https://github.com/GuqierMcl/MailX/pull/914))
- Support end-to-end encrypted configuration sync across devices (WebDAV, S3, GitHub Gist, Gitee, Gitea, GitLab, CNB), 24-word recovery keys, `.mailxbak` offline encrypted backups, and per-account offline cache windows. / 支持跨设备端到端加密配置同步（WebDAV、S3、GitHub Gist、Gitee、Gitea、GitLab、CNB）、24 词恢复密钥、`.mailxbak` 离线加密备份导出与恢复，以及按账号配置离线缓存窗口。 ([#653](https://github.com/GuqierMcl/MailX/pull/653), [#891](https://github.com/GuqierMcl/MailX/pull/891), [#926](https://github.com/GuqierMcl/MailX/pull/926))

### ✨ Optimization

- Improve new mail arrival responsiveness, cross-client read status reconciliation, and flicker-free reader transitions. / 提升新邮件到达响应速度、跨客户端已读状态对账及时性，并消除阅读页切换时的显示闪烁。 ([#776](https://github.com/GuqierMcl/MailX/pull/776), [#874](https://github.com/GuqierMcl/MailX/pull/874))

### 🩹 Fixed

- Filter unauthenticated or desktop-only synced accounts out of compose senders and explain oversized inline images in place. / 写信发件人列表自动过滤尚未就绪或仅桌面端支持的同步账号，并在超出显示上限的内嵌图片原位说明原因。 ([#786](https://github.com/GuqierMcl/MailX/pull/786), [#924](https://github.com/GuqierMcl/MailX/pull/924))

### 🔐 Security

- Isolate untrusted email HTML inside zero-JavaScript native WebViews with short-lived capability tokens and store credentials exclusively in iOS Keychain and Android Keystore (with Android cloud backup disabled). / 使用关闭 JavaScript 的独立原生 WebView 与短期能力令牌隔离不可信邮件 HTML，并将凭据仅保存在 iOS 钥匙串与禁用云备份的 Android Keystore 中。 ([#414](https://github.com/GuqierMcl/MailX/pull/414), [#684](https://github.com/GuqierMcl/MailX/pull/684))
