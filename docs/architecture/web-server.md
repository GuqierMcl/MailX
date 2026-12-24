# Web 服务器宿主

状态：**已入仓（测试 / 未发布，Tier 2 排在桌面端迭代之后）**。实现位于 `server/`，部署参数、反代和备份流程见[自托管指南](../guides/zh-CN/self-hosting.md)。

## 宿主生命周期与租户隔离

`mailx-server serve` 先校验配置和主密钥，再初始化认证库、租户管理器和主监听器，按配置启用独立的正文监听器。主监听器提供静态工作台（对 `index.html`、`/oauth/authorize` 及 SPA 回退 HTML 返回 `Cache-Control: no-cache`，对带内容指纹的 `/assets/*` 返回 `public, max-age=31536000, immutable`，对其余根级静态图标与 manifest 返回 `public, max-age=3600, stale-while-revalidate=86400`）、`/api/v1`、SSE 事件和可选的远程 MCP。健康和就绪探针位于主监听器。进程关闭时停止接收新连接，排空租户运行时。

认证数据库位于 `/data/auth/mailx-auth.sqlite3`，保存 Web 用户、会话和 MCP 授权记录。经认证的用户 ID 决定 `/data/users/<UUID>/` 下的租户目录，目录边界校验拒绝路径穿越和越界符号链接。每个租户独占自己的 SQLite、附件、设置、凭证库、同步与发送队列、事件和正文令牌。服务按需初始化租户，限制同时活跃的运行时数，回收满足条件的空闲运行时。当前部署使用单实例和本地磁盘。

`vault.enc` 实现 core 的 `SecretStore`。每个用户的密钥从 32 字节 `MAILX_MASTER_KEY` 经 HKDF-SHA256 派生，XChaCha20-Poly1305 使用随机 24 字节 nonce，并将用户 ID 作为附加认证数据。写入以临时文件和原子替换完成。认证失败的文件拒绝读取和覆盖。认证库内的 TOTP 密钥也使用主密钥派生的密钥保护。邮件数据库、正文和附件需要由部署方保护存储及备份。

## Web 认证

本地模式通过数据目录中的一次性引导令牌创建管理员。服务使用 Argon2id 保存密码哈希，登录使用 TOTP 或一次性恢复码。管理员恢复通过本机维护命令办理。OIDC 模式通过 Discovery、Authorization Code + PKCE S256、`state`（与发起浏览器的短期事务 Cookie 常量时间绑定，仅在校验非空授权码与匹配浏览器绑定后一次性消费并清理该事务 Cookie）、`nonce`、JWKS 和令牌声明验证身份，首次登录按签发者与 subject 建立用户映射。可通过 `MAILX_OIDC_ALLOWED_SUBS` 限制允许登录的 subject。

主站通过 HttpOnly、SameSite=Lax Cookie 持有可撤销服务端会话，HTTPS 时启用 Secure。写请求校验 Origin 和 CSRF 令牌，业务请求通过会话查找租户。浏览器 Web 登录、邮箱供应商授权与远程 MCP 授权各自使用独立凭据。

### 局域网 HTTP 与浏览器能力

默认单端口部署可同时供局域网 HTTP 直连和 HTTPS 反向代理使用。写请求按配置的访问源列表或请求 Host 校验来源。`effective_cookie_secure` 在显式访问源全部为 HTTPS 时始终启用 Secure，其余情况下依据 HTTPS Origin 或可信代理转发的 HTTPS 协议标记设置。

初始化、登录和账户安全界面按页面协议提示 HTTP 连接未加密。浏览器可能将回环 HTTP 视为安全上下文，因此工作台按实际能力选择实现。`randomUuid()` 优先使用原生方法，缺失时通过 `crypto.getRandomValues()` 生成 UUID v4。`writeClipboardText()` 在原生复制不可用或失败时尝试临时文本框复制，随后恢复焦点和选区。系统通知先检查浏览器安全上下文，再读取 API 支持情况和权限。

## 共享领域 RPC 边界

主站的 `/api/v1/rpc/{command}` 端点（`server/src/api/rpc.rs`）在 `RpcScope::Main` 下将所有宿主无关的领域命令直接委托给 `mailx-host-rpc`，与桌面端及前端 `frontend/src/lib/core-rpc-client.ts` 保持同一规范 wire 契约，不在 `server/` 中复制共享 `Args` 结构体或分发分支。

`server/src/api/rpc.rs` 只处理服务端 / Web 专属命令（例如 OAuth 设备码流程、租户隔离正文令牌存储、远程 MCP 设置、页内写信状态跟踪与 Web 验证码复制）。本地文件夹管理（新建、改名、删除、保存到本地与撤销导入）已由 `mailx-host-rpc` 统一开放，浏览器宿主通过 `POST /api/v1/folders/{id}/import`（`field.chunk()` 边收边落盘至租户临时目录并受 100 文件 / 64 MiB 限额保护）、`GET /api/v1/emails/{id}/export`（`.eml`）和 `GET /api/v1/folders/{id}/export`（逐封流式 `mboxrd`）补齐浏览器文件导入导出（前端 `BROWSER.localFolders = 'full'`）。桌面专属 OS 能力（窗口外观、托盘、开机自启、原生目录选择器、应用内更新、本地 MCP Agent 配置、原生日历等）不在 `server/` 中暴露伪无操作桩，前端统一通过 `frontend/src/lib/host/capabilities.ts` 按宿主能力门控；上述边界由 `bun run guardrails:check` 在 CI 中强制校验。

## 邮件正文隔离

默认由主端口的 `/body/*` 路由提供正文，通过 CSP 沙箱隔离来源并禁用脚本。启用独立正文源时，`body_server` 通过第二个监听器提供正文、内联资源、图片代理和外链确认，并复用 `core/src/mail/body_source.rs` 中的共享 `mailx_core::mail::BodySource`、`BODY_TOKEN_LIFETIME`、`body_dark_css` / `mail_body_css` 与 `prune_body_tokens`。浏览器经主站请求与邮件绑定的短期正文令牌，并在隔离 iframe 中访问正文源。正文源不使用会话 Cookie。响应包含严格 CSP、`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer` 和 `Cache-Control: private, no-store`。零配置单端口模式仅允许同源页面嵌入正文。显式配置访问源时，`frame-ancestors` 使用允许的主站源列表。独立正文源在未显式配置访问源时使用默认主站源。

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
