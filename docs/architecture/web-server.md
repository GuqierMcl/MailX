# Web 服务器宿主

状态：**已入仓（测试 / 未发布，Tier 2 排在桌面端迭代之后）**。实现位于 `server/`，部署参数、反代和备份流程见[自托管指南](../guides/zh-CN/self-hosting.md)。

> **演进方向（Accepted / Planned）**：MailX 主打个人本地优先、AI 原生邮件工作台，`mailx-server` 定位为**个人单用户自托管工作台**（与桌面端同构，多身份视图通过「空间」区分，`.mailxbak` 与端到端同步 1:1 对齐）。下文记录当前已入仓的过渡实现；正式发布前计划**移除多用户管理与多租户 `TenantManager`**（取消自动创建外部新用户、多用户角色管理与按租户空闲回收，收敛为进程内常驻唯一 `MailxCore` 实例以保障 7×24 后台 IMAP IDLE、定时同步与提醒），同时**保留本地密码（可选 TOTP、会话管理）、可选 OIDC 统一登录与远程 MCP 的外部 OIDC 鉴权**——将 OIDC 收敛为由主人绑定的单用户外部身份（严格匹配 `issuer` 与 `subject`，所有登录方式最终访问同一账号与同一份数据）。后续不再扩展多用户或多租户能力；迁移时尽量保留原用户 ID 与数据关联，兼顾当前仅通过 OIDC 登录的单用户实例平滑过渡。详见 [ADR 0006](../adr/0006-server-multi-client-backend.md#2026-12-修订收敛为单用户自托管实例)。

## 宿主生命周期与租户隔离

`mailx-server serve` 先校验配置和主密钥，再初始化认证库、租户管理器和主监听器，按配置启用独立的正文监听器。主监听器提供静态工作台（对 `index.html`、`/oauth/authorize` 及 SPA 回退 HTML 返回 `Cache-Control: no-cache`，对带内容指纹的 `/assets/*` 返回 `public, max-age=31536000, immutable`，对其余根级静态图标与 manifest 返回 `public, max-age=3600, stale-while-revalidate=86400`）、`/api/v1`、SSE 事件和可选的远程 MCP。健康和就绪探针位于主监听器。进程关闭时停止接收新连接，排空租户运行时。

认证数据库位于 `/data/auth/mailx-auth.sqlite3`，保存 Web 用户、会话和 MCP 授权记录。经认证的用户 ID 决定 `/data/users/<UUID>/` 下的租户目录，目录边界校验拒绝路径穿越和越界符号链接。每个租户独占自己的 SQLite、附件、设置、凭证库、同步与发送队列、事件和正文令牌。服务按需初始化租户，限制同时活跃的运行时数，回收满足条件的空闲运行时。当前部署使用单实例和本地磁盘。

`vault.enc` 实现 core 的 `SecretStore`。每个用户的密钥从 32 字节 `MAILX_MASTER_KEY` 经 HKDF-SHA256 派生，XChaCha20-Poly1305 使用随机 24 字节 nonce，并将用户 ID 作为附加认证数据。写入以临时文件和原子替换完成。认证失败的文件拒绝读取和覆盖。认证库内的 TOTP 密钥也使用主密钥派生的密钥保护。邮件数据库、正文和附件需要由部署方保护存储及备份。

## Web 认证

仅在 `local` 或 `both` 模式下且认证库的 `users` 表为空时，`setupRequired` 才为 `true`，网页允许创建本地管理员。首个完成本地注册的用户成为管理员并自动登录。通过 OIDC 创建用户也会关闭网页注册。部署者应在完成首次注册前限制实例的访问范围。

服务使用 Argon2id 保存密码哈希。Web 初始化默认启用两步验证（TOTP），用户可明确选择跳过。启用时，浏览器在本地生成二维码，用户扫码并验证 6 位动态验证码后获得 8 个一次性恢复码。本地登录先验证邮箱和密码，仅在启用 TOTP 时再验证动态验证码或未使用的恢复码。

OIDC 模式通过 Discovery、Authorization Code + PKCE S256、`state`（与发起浏览器的短期事务 Cookie 常量时间绑定，仅在校验非空授权码与匹配浏览器绑定后一次性消费并清理该事务 Cookie）、`nonce`、JWKS 和令牌声明验证身份，首次登录按签发者与 subject 建立用户映射。可通过 `MAILX_OIDC_ALLOWED_SUBS` 限制允许登录的 subject。

主站用 `HttpOnly`、`SameSite=Lax` 的 Cookie 标识认证库中的可撤销会话，HTTPS 下启用 `Secure`。初始化、OIDC 登录和普通本地登录的会话有效期为 12 小时。本地登录时勾选「在此浏览器保持登录 30 天」（默认不勾选）才签发 30 天会话。到期时间在签发时固定，访问不会续期，服务重启后有效会话仍可用。业务请求通过会话查找租户。浏览器 Web 登录、邮箱供应商授权与远程 MCP 授权各自使用独立凭据。

### 本地认证与会话接口

`GET /api/v1/auth/session` 返回的 `expiresAt` 为会话到期时间（Unix 秒），未登录时为 `null`。下列 POST 均校验请求来源，登录后的安全操作还要求本地会话及匹配的 `X-CSRF-Token`。

| POST 路径（相对 `/api/v1/auth`） | 请求体 | 行为 |
| --- | --- | --- |
| `/local/setup/prepare` → `/local/setup/complete` | `{email, displayName?, password}` → `{prepareToken, totpCode}` | 默认引导流程，先准备二维码，验证新密钥的动态验证码后创建管理员。 |
| `/local/setup` | `{email, displayName?, password, enableTotp?}` | 单步创建管理员。`enableTotp` 默认 `true`，返回绑定信息和恢复码。显式传 `false` 时 `totpSecret` 和 `otpauthUri` 为 `null`，`recoveryCodes` 为空数组。 |
| `/local/login` | `{email, password, rememberMe?, totpCode?}` | `rememberMe` 默认 `false`。收到 `totp_required` 后沿用登录信息和期限选择，补交 `totpCode`。 |
| `/totp/enable/prepare` | `{password}` | 核验密码，返回绑定当前会话的 `prepareToken` 和新二维码所需的绑定信息。 |
| `/totp/enable/complete` | `{prepareToken, totpCode}` | 验证新密钥的动态验证码，启用 TOTP 并签发 8 个恢复码。 |
| `/totp/disable` | `{password, totpCode}` | 关闭 TOTP，原恢复码失效。 |
| `/totp/recovery-codes/regenerate` | `{password, totpCode}` | 用 8 个新恢复码替换整组旧码。 |
| `/sessions/revoke-others` | `{password, totpCode?}` | 撤销该用户除当前会话外的所有 Web 会话。 |

准备二维码时只在内存中暂存注册信息。`prepareToken` 有效期为 15 分钟，服务重启或连续验证失败 5 次后需重新扫码。初始化和账户安全页的绑定凭据失效时返回 HTTP 403（`invalid_prepare_token`）。待扫码的首次注册请求最多保留 16 个，达到上限时新请求返回 HTTP 429（`rate_limited`），已签发的二维码可继续使用。创建管理员时，在同一 SQLite 写事务内复查 `users` 表是否为空、写入凭据并签发会话。提交成功后关闭注册，后续初始化请求返回 HTTP 409（`setup_unavailable`）。

本地登录与已登录用户的安全操作分别按账号及账号与 IP 组合限流。关闭 TOTP、重新生成恢复码和退出其他会话均须核验当前密码。已启用 TOTP 时还须提供新的动态验证码或未使用的恢复码。启用或关闭 TOTP 成功后，服务端轮换当前会话 Cookie 和 CSRF 令牌，保留原到期时间，并撤销该用户的其他 Web 会话。

升级时请同步更新服务端和 Web 静态文件。服务忽略旧数据目录中的 `auth/local-setup.token`。自定义客户端应从注册请求中移除 `setupToken` 字段，携带该字段的请求会收到 HTTP 422。旧版客户端向 `/totp/recovery-codes/regenerate` 提交 `{}` 时会收到 HTTP 422，原有恢复码的状态保持不变。自定义客户端须按上表提交当前密码和验证码。

初始化、启用 TOTP 和重新生成恢复码的响应包含 `recoveryCodesVersion`。`GET /api/v1/auth/totp/status` 返回同一批次标识和剩余可用数量。更换整组恢复码时标识随之变化，使用单个恢复码时标识保持稳定。未启用 TOTP 时标识为 `null`。浏览器在首次展示、恢复焦点、页面重新可见或收到恢复码变更通知时核对批次，核对通过后才展示恢复码和保存操作。

本机命令 `reset-local-admin` 以 `--email` 指定的新邮箱更新唯一本地管理员，保留用户 ID，在同一事务中重置密码、重新启用 TOTP、替换恢复码并撤销该管理员的所有 Web 会话。本地凭据为空时创建独立账号，存在多条时中止并提示核对。回退到强制使用 TOTP 的旧版前，须在当前版本启用 TOTP。

### 局域网 HTTP 与浏览器能力

默认单端口部署可同时供局域网 HTTP 直连和 HTTPS 反向代理使用。写请求按配置的访问源列表或请求 Host 校验来源。`effective_cookie_secure` 在显式访问源全部为 HTTPS 时始终启用 Secure，其余情况下依据 HTTPS Origin 或可信代理转发的 HTTPS 协议标记设置。

初始化、登录和账户安全界面在 HTTP 下提示连接未加密。HTTP 下同样可选择保持登录 30 天，勾选时额外提示会话 Cookie 可能被截获。

浏览器可能将回环 HTTP 视为安全上下文，因此工作台按实际能力选择实现。`randomUuid()` 优先使用原生方法，缺失时通过 `crypto.getRandomValues()` 生成 UUID v4。`writeClipboardText()` 在原生复制不可用或失败时尝试临时文本框复制，随后恢复焦点和选区。系统通知先检查浏览器安全上下文，再读取 API 支持情况和权限。

## 共享领域 RPC 边界

主站的 `/api/v1/rpc/{command}` 端点（`server/src/api/rpc.rs`）在 `RpcScope::Main` 下将所有宿主无关的领域命令直接委托给 `mailx-host-rpc`，与桌面端及前端 `frontend/src/lib/core-rpc-client.ts` 保持同一规范 wire 契约，不在 `server/` 中复制共享 `Args` 结构体或分发分支。

`server/src/api/rpc.rs` 只处理服务端 / Web 专属命令（例如 OAuth 设备码流程、租户隔离正文令牌存储、远程 MCP 设置、页内写信状态跟踪与 Web 验证码复制）。本地文件夹管理（新建、改名、删除、保存到本地与撤销导入）已由 `mailx-host-rpc` 统一开放，浏览器宿主通过 `POST /api/v1/folders/{id}/import`（`field.chunk()` 边收边落盘至租户临时目录并受 100 文件 / 64 MiB 限额保护）、`GET /api/v1/emails/{id}/export`（`.eml`）和 `GET /api/v1/folders/{id}/export`（逐封流式 `mboxrd`）补齐浏览器文件导入导出（前端 `BROWSER.localFolders = 'full'`）。桌面专属 OS 能力（窗口外观、托盘、开机自启、原生目录选择器、应用内更新、本地 MCP Agent 配置、原生日历等）不在 `server/` 中暴露伪无操作桩，前端统一通过 `frontend/src/lib/host/capabilities.ts` 按宿主能力门控；上述边界由 `bun run guardrails:check` 在 CI 中强制校验。

## 邮件正文隔离

默认由主端口的 `/body/*` 路由提供正文，通过 CSP 沙箱隔离来源并禁用脚本。启用独立正文源时，`body_server` 通过第二个监听器提供正文、内联资源、图片代理和外链确认，并复用 `core/src/mail/body_source.rs` 中的共享 `mailx_core::mail::BodySource`、`BODY_TOKEN_LIFETIME`、`body_dark_css` / `mail_body_css` 与 `prune_body_tokens`。浏览器经主站请求与邮件和签发会话绑定的短期正文令牌，并在隔离 iframe 中访问正文源。正文令牌在自身有效期和签发会话有效期中较早的时间到期，重试图片时换发的令牌也受同一会话期限限制。退出其他会话时，服务端仅清理已撤销会话的正文令牌及待确认链接。正文源通过令牌关联的会话哈希复查认证库，命令行重置后，旧令牌请求返回 HTTP 404。正文源不使用会话 Cookie。响应包含严格 CSP、`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer` 和 `Cache-Control: private, no-store`。零配置单端口模式仅允许同源页面嵌入正文。显式配置访问源时，`frame-ancestors` 使用允许的主站源列表。独立正文源在未显式配置访问源时使用默认主站源。

MIME 内容经过净化后，由 `bind_resources_with_prefix` 在服务端重写资源地址。单端口模式使用根相对的 `/body/` 路径，独立正文源使用配置的 HTTP(S) 前缀。绑定只接受与当前正文令牌匹配的资源路由，涵盖 CID、相对 MIME 部件 `PartIndex` 和远程图片。服务端逐次校验正文令牌与资源绑定。桌面宿主使用自身的自定义协议绑定。双域名部署时为两个监听器配置不同的 HTTPS 源。

## 远程 MCP 与邮箱授权

远程 `/mcp` 使用 Streamable HTTP，接受租户令牌和所选 OAuth 模式的 Bearer 凭据，拒绝浏览器会话 Cookie。实例开关和租户 MCP 设置共同控制工具访问，MCP 和 Web 共享租户的 core 和工具层。

内置 OAuth 2.1 AS 发布授权服务器元数据。公开客户端和动态注册客户端须使用 PKCE S256。用户在主站同意页授权，服务验证回调地址并绑定授权码、令牌和 RFC 8707 `resource`，资源为主站的 `/mcp`。DCR 使用 RFC 7591，只有显式启用后才公开，所有回调 URI 的主机必须精确匹配允许名单。手动注册客户端由登录用户管理。外部模式根据 OIDC 签发者验证 Bearer 身份。RFC 9728 PRM 在 `/.well-known/oauth-protected-resource/mcp` 公布资源与授权服务器，Bearer 质询包含其地址。

Web 连接支持设备码的邮箱时使用 RFC 8628。在供应商官网完成设备授权后，服务端轮询并保存邮箱凭据。目前 Microsoft 个人邮箱预设支持这条路径。

## 实例开关与出站策略

远程 MCP、MCP OAuth、DCR、全局内网出站和自定义出站代理默认关闭。远程 MCP 启用时必须显式选择 `builtin` 或 `external_oidc`。DCR 仅适用于已开启的内置 OAuth，并要求非空的 `MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS`。关闭远程 MCP 时，其传输、授权页及发现入口返回 404。会话接口发布开关状态，登录后提供主机名单。Web 账户安全和 MCP 设置持续显示这些值。

邮件协议、OIDC 及共享 HTTP 客户端在连接前检查已解析地址。实例管理员可通过 `MAILX_ALLOWED_PRIVATE_HOSTS` 逐一开放受信主机，或通过 `MAILX_ALLOW_PRIVATE_OUTBOUND` 广泛授权私有地址及回环地址。IPv4、IPv6 链路本地地址和已知 EC2 IPv6 元数据地址仍被拦截。自定义出站代理需实例管理员显式允许，并由相应账号或服务设置指定。服务检查代理自身的地址，向代理传递已检查的目标 IP，TLS 仍验证原主机名。远程邮件图片沿用独立的公网资源限制。详见[网络与安全](network-security.md)。

以主机名给出的目标被本地 TUN 代理映射到 fake-IP 网段（`198.18.0.0/15`、`2001:2::/48`）时，托管出站策略接受该地址：认证的仍是原主机名的 TLS 证书，映射本身不能让连接指向未经验证的对端。目标直接写成字面地址时仍拒绝，链路本地与元数据地址不论是否在名单中都不放行。

## 声明式实例品牌标识与 `/custom/*` 静态资源

自托管或衍生部署（参见 `TRADEMARKS.md`）可通过纯声明式环境变量配置实例品牌名称（`MAILX_BRAND_NAME`）、页面标题（`MAILX_APP_TITLE`）、描述（`MAILX_APP_DESCRIPTION`）以及只读静态目录（`MAILX_CUSTOM_STATIC_DIR`，挂载到主站 `/custom/*`）下的浅色 / 深色图标、`apple-touch-icon` 与社交分享预览图。`server/src/web_branding.rs` 在启动期完成路径规范化、图片扩展名校验、拒绝符号链接、白名单文件加载与 8 位 SHA-256 内容指纹（`?v=<hex>`）拼接、`index.html` `<head>` 与 `site.webmanifest` 元数据渲染，并通过 `GET /api/v1/auth/session` 的可选 `branding` 字段驱动初始化页、登录页、OAuth 授权页、引导页、浏览器通知与工作台顶栏左上角品牌标识（Web 工作台默认展示 `MailX`，侧栏折叠为窄轨时自动收起文字）；主站 `/custom/*` 仅按白名单提供已配置的静态图片并强制下发 `Content-Security-Policy: default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; sandbox` 与 `X-Content-Type-Options: nosniff`，服务端从不注入任何 `<script>` 或 `<style>` 标签，隔离的 `body_server` 源也不挂载 `/custom/*`。
