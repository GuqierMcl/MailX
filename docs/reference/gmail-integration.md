# Gmail 接入评估

状态：**应用专用密码预设与桌面端自建 Google OAuth 客户端登录已有实现；官方内置 OAuth 应用未开放**。本文记录 Gmail 的三种接入方式、当前选择与后续条件。实现与验证证据见[验证指引](../development/validation.md#gmail-app-password)，用户说明见[添加账号指南](../guides/zh-CN/add-account.md)。

## 1. 三种登录方式

| 方式 | 客户端 ID | 用户操作 | MailX 状态 |
| --- | --- | --- | --- |
| 应用专用密码 | 不需要 | 开启两步验证，在 Google 账号生成 16 位密码，填入 MailX | 已实现，复用现有密码账号模型（桌面端与 Web 端均可用） |
| 用户自建 OAuth 应用 | 用户自己的 Google Cloud 桌面客户端 | 创建项目、配置同意页、创建「桌面应用（Desktop app）」客户端，填入 Client ID 与 Client Secret（或导入 `client_secret.json`）后在浏览器登录 | 桌面端已实现（每账号独立凭据，复用 IMAP/SMTP XOAUTH2） |
| MailX 官方 OAuth 应用 | MailX 内置客户端 | 在浏览器选择账号并允许 | 未实现，需 Google 审核与年度 CASA 评估 |

后两种共用同一套 OAuth 流程，只是客户端凭据来源不同。应用专用密码与 OAuth 无关，不需要 Google Cloud 项目或审核。

## 2. 应用专用密码预设（当前实现）

- 服务商标识 `gmail`，新建时接受 `@gmail.com`、`@googlemail.com` 及由 Google Workspace 托管的自定义域名合法邮箱地址（沿用 `domains: 'organization'` 校验，不锁死端点）。
- 默认收信 `imap.gmail.com:993` 隐式 TLS，发信 `smtp.gmail.com:465` 隐式 TLS；收发用户名默认完整邮箱地址，共享一份应用专用密码，高级设置允许覆盖端点与凭证（部分网络环境无法连接 465 隐式 TLS 时可切至 `smtp.gmail.com:587` 强制 STARTTLS）。
- 复用 `appPassword` 凭证文案与官方帮助入口（[Google 账号帮助：使用应用专用密码登录](https://support.google.com/accounts/answer/185833)）；桌面与浏览器 mock 只把精确的 `gmail` 映射到该地址。
- 不增加认证类型、协议特判或数据库迁移；`imap.gmail.com` 沿用标准兼容策略。图标为 Google 官网引用的官方 SVG，来源见[图标说明](../../frontend/src/assets/providers/README.md#gmail)。

Google 账号与 Workspace 帮助说明的前提与限制：创建应用专用密码需要开启两步验证；两步验证只配置了安全密钥、开启高级保护，或组织管理员禁用了应用专用密码 / 仅使用外部单点登录时没有此选项；修改 Google 账号密码会撤销已有应用专用密码。个人 Gmail 自 2025 年 1 月起 IMAP 始终开启；Google Workspace 企业 / 学校账号需管理员允许第三方客户端 IMAP 访问与应用专用密码（[Google Workspace 帮助](https://knowledge.workspace.google.com/admin/sync/set-up-gmail-with-a-third-party-email-client)）。

Google 显示的应用专用密码带分组空格。MailX 不改写秘密输入，引导用户粘贴时去掉空格；带空格能否通过以真实账号验证为准。

### 公开端点探测

2026-11-08 15:37（Asia/Shanghai）在本机 macOS 以 Python 标准库连接官方端点，默认信任链验证证书和主机名，只执行 CAPABILITY / EHLO / STARTTLS / QUIT，未登录、未使用凭据：

| 端点 | 结果 |
| --- | --- |
| `imap.gmail.com:993` | 隐式 TLS 成功；登录前公告 `IMAP4REV1 UNSELECT IDLE NAMESPACE QUOTA ID XLIST CHILDREN X-GM-EXT-1 SASL-IR AUTH=XOAUTH2 AUTH=PLAIN AUTH=PLAIN-CLIENTTOKEN AUTH=OAUTHBEARER`，未公告 LOGINDISABLED。 |
| `smtp.gmail.com:465` | 隐式 TLS 成功；公告 `AUTH LOGIN PLAIN XOAUTH2 PLAIN-CLIENTTOKEN OAUTHBEARER XOAUTH`，`SIZE 35882577`。 |
| `smtp.gmail.com:587` | 升级前不公告 AUTH，STARTTLS 后公告与 465 相同。 |

探测只说明端点可达、证书有效、公告了 MailX 已实现的 PLAIN / LOGIN，不代替 MailX 的 rustls 栈、账号路由与真实登录收发验证。`SIZE` 约 34.2 MiB，与 Gmail 面向用户的附件上限是不同层面的数据，不据此调整 MailX 的附件规则。

### 待验证的 Gmail 语义

Gmail 以标签模拟文件夹，同一封邮件可出现在多个 IMAP 文件夹（例如收件箱与 `[Gmail]/All Mail`）。以下行为沿用通用实现，需用真实账号确认后再决定是否在兼容层补充规则，不在主流程加品牌分支：

- 统一视图、搜索和未读数是否因 `All Mail` 等文件夹出现重复。
- 删除移入 `[Gmail]/Trash`、本机归档与 Gmail 归档语义的差异。
- SMTP 发信后 Gmail 自动保存到 `[Gmail]/Sent Mail`，按原生 `Message-ID` 对账是否稳定。
- 星标与 `[Gmail]/Starred` 的对应，IDLE 推送与大附件投递。

## 3. OAuth 的后续条件

需要 OAuth 的场景：让普通用户在浏览器一键登录；覆盖无法生成应用专用密码的账号（管理员禁用应用专用密码或仅使用外部 SSO 的组织账号、高级保护、仅安全密钥）；Google 进一步限制密码类登录。

- IMAP / SMTP 的 XOAUTH2 需要 `https://mail.google.com/` scope（[Gmail XOAUTH2 说明](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol)），属于受限 scope。面向公众的官方应用需通过 Google 验证并接受年度安全评估（[OAuth 应用验证](https://support.google.com/cloud/answer/13464321)）。
- 个人使用（少于 100 个用户）、开发测试状态和组织内部应用可不经验证（[无需验证的情形](https://support.google.com/cloud/answer/13464323)）；未验证应用会显示未验证提示并受 100 用户上限约束。对外部用户处于测试状态的项目，refresh token 7 天过期（[Google OAuth 2.0 说明](https://developers.google.com/identity/protocols/oauth2)）。
- 桌面应用（`Desktop app` / `installed`）支持 `127.0.0.1` 任意端口回调，必须使用 PKCE；尽管 Google 将桌面应用视作公开客户端，其 token 端点（`https://oauth2.googleapis.com/token`）在授权码换取与刷新时**实际强制要求携带 `client_secret`**，且授权请求需带 `access_type=offline` 与 `prompt=consent select_account` 才能稳定返回 `refresh_token`。Google 的 Device Code Flow（`TVs and Limited-Input Devices`）明确封禁 `https://mail.google.com/`，因此自托管 Web 宿主暂不开放 Gmail 自建 OAuth。

桌面端自建 Gmail OAuth 已基于通用 OAuth 基础落地：拆分固定服务商策略（`core/src/providers/gmail.rs` 锁死授权 / token / IMAP / SMTP 端点、scope 与 `GmailOAuthVerifier`）与每账号独立的客户端凭据（`client_secret` 仅存入该账号的 `SecretStore` 载荷，不入库、不跨账号共享、不同步）；支持在同 `(issuer, subject, mailbox)` 下重授权更换客户端，方便轮换项目或未来平滑迁移至官方内置应用。真实 Google 账号与各租户策略组合仍需按[验证指引](../development/validation.md#gmail-app-password)手测留证。
