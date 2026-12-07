# Web 服务器宿主

状态：**Implemented**。实现位于 `server/`，部署参数、反代和备份流程见[自托管指南](../guides/zh-CN/self-hosting.md)。

## 宿主生命周期与租户隔离

`mailx-server serve` 先校验配置和主密钥，再初始化认证库、租户管理器和两个 Axum 监听器。主监听器提供静态工作台、`/api/v1`、SSE 事件和可选的远程 MCP。健康和就绪探针位于主监听器。进程关闭时停止接收新连接，排空租户运行时。

认证数据库位于 `/data/auth/mailx-auth.sqlite3`，保存 Web 用户、会话和 MCP 授权记录。经认证的用户 ID 决定 `/data/users/<UUID>/` 下的租户目录，目录边界校验拒绝路径穿越和越界符号链接。每个租户独占自己的 SQLite、附件、设置、凭证库、同步与发送队列、事件和正文令牌。服务按需初始化租户，限制同时活跃的运行时数，回收满足条件的空闲运行时。当前部署使用单实例和本地磁盘。

`vault.enc` 实现 core 的 `SecretStore`。每个用户的密钥从 32 字节 `MAILX_MASTER_KEY` 经 HKDF-SHA256 派生，XChaCha20-Poly1305 使用随机 24 字节 nonce，并将用户 ID 作为附加认证数据。写入以临时文件和原子替换完成。认证失败的文件拒绝读取和覆盖。认证库内的 TOTP 密钥也使用主密钥派生的密钥保护。邮件数据库、正文和附件需要由部署方保护存储及备份。

## Web 认证

本地模式通过数据目录中的一次性引导令牌创建管理员。服务使用 Argon2id 保存密码哈希，登录使用 TOTP 或一次性恢复码。管理员恢复通过本机维护命令办理。OIDC 模式通过 Discovery、Authorization Code + PKCE S256、`state`、`nonce`、JWKS 和令牌声明验证身份，首次登录按签发者与 subject 建立用户映射。可通过 `MAILX_OIDC_ALLOWED_SUBS` 限制允许登录的 subject。

主站通过 HttpOnly、SameSite=Lax Cookie 持有可撤销服务端会话，HTTPS 时启用 Secure。写请求校验 Origin 和 CSRF 令牌，业务请求通过会话查找租户。浏览器 Web 登录、邮箱供应商授权与远程 MCP 授权各自使用独立凭据。

## 独立邮件正文源

`body_server` 从第二个监听器服务正文、内联资源、图片代理和外链确认。浏览器经主站请求与邮件绑定的短期正文令牌，并在隔离 iframe 中访问正文源。正文源不使用会话 Cookie。响应包含严格 CSP、`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer` 和 `Cache-Control: private, no-store`，嵌入方限定为配置的主站源。

正文文档与正文资源使用不同的 CSP。资源响应（内联部件、远程图片、链接确认、错误页）保持 `script-src 'none'` 与 `sandbox allow-same-origin`，不执行任何代码。文档响应是唯一例外：`sandbox allow-scripts`（opaque origin，没有同源访问）加 `script-src 'sha256-…'`，只放行与桌面端共用的静态链接右键拦截脚本；图片限定为 `data:` 与本文档自己的路径前缀（`/part/`、`/partindex/`、`/remote/`），因为 opaque origin 下 `'self'` 不再匹配。正文先经净化，邮件无法再引入第二个脚本；白名单脚本不读取也不发送文档令牌，父窗口按 `event.source` 认帧。右键命中绑定链接时，父窗口只提交 `{ emailId, index, documentToken }` 给 RPC，由服务端重新核验活跃绑定、按核心的固定地址表解析真实目标，再返回或执行；浏览器没有宿主剪贴板，复制走页面自己的剪贴板 API，写入的是服务端解析出的真实地址，不会是正文源地址或文档令牌。

MIME 内容经过净化后，由 `bind_resources_with_prefix` 在服务端重写资源地址。绑定只接受受控 HTTP(S) 前缀下与当前正文令牌匹配的资源路由，涵盖 CID、相对 MIME 部件 `PartIndex` 和远程图片。服务端逐次校验正文令牌与资源绑定。桌面宿主使用自身的自定义协议绑定。部署时为两个监听器配置不同 HTTPS 源。

## 远程 MCP 与邮箱授权

远程 `/mcp` 使用 Streamable HTTP，接受租户令牌和所选 OAuth 模式的 Bearer 凭据，拒绝浏览器会话 Cookie。实例开关和租户 MCP 设置共同控制工具访问，MCP 和 Web 共享租户的 core 和工具层。

内置 OAuth 2.1 AS 发布授权服务器元数据。公开客户端和动态注册客户端须使用 PKCE S256。用户在主站同意页授权，服务验证回调地址并绑定授权码、令牌和 RFC 8707 `resource`，资源为主站的 `/mcp`。DCR 使用 RFC 7591，只有显式启用后才公开，所有回调 URI 的主机必须精确匹配允许名单。手动注册客户端由登录用户管理。外部模式根据 OIDC 签发者验证 Bearer 身份。RFC 9728 PRM 在 `/.well-known/oauth-protected-resource/mcp` 公布资源与授权服务器，Bearer 质询包含其地址。

Web 连接支持设备码的邮箱时使用 RFC 8628。在供应商官网完成设备授权后，服务端轮询并保存邮箱凭据。目前 Microsoft 个人邮箱预设支持这条路径。

## 实例开关与出站策略

远程 MCP、MCP OAuth、DCR、全局内网出站和自定义出站代理默认关闭。远程 MCP 启用时必须显式选择 `builtin` 或 `external_oidc`。DCR 仅适用于已开启的内置 OAuth，并要求非空的 `MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS`。关闭远程 MCP 时，其传输、授权页及发现入口返回 404。会话接口发布开关状态，登录后提供主机名单。Web 账户安全和 MCP 设置持续显示这些值。

邮件协议、OIDC 及共享 HTTP 客户端在连接前检查已解析地址。实例管理员可通过 `MAILX_ALLOWED_PRIVATE_HOSTS` 逐一开放受信主机，或通过 `MAILX_ALLOW_PRIVATE_OUTBOUND` 广泛授权私有地址及回环地址。IPv4、IPv6 链路本地地址和已知 EC2 IPv6 元数据地址仍被拦截。自定义出站代理需实例管理员显式允许，并由相应账号或服务设置指定。服务检查代理自身的地址，向代理传递已检查的目标 IP，TLS 仍验证原主机名。远程邮件图片沿用独立的公网资源限制。详见[网络与安全](network-security.md)。

以主机名给出的目标被本地 TUN 代理映射到 fake-IP 网段（`198.18.0.0/15`、`2001:2::/48`）时，托管出站策略接受该地址：认证的仍是原主机名的 TLS 证书，映射本身不能让连接指向未经验证的对端。目标直接写成字面地址时仍拒绝，链路本地与元数据地址不论是否在名单中都不放行。
