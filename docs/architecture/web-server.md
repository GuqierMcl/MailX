# Web 服务器宿主

状态：**已入仓（测试 / 未发布，Tier 2 排在桌面端迭代之后）**。实现位于 `server/`，部署参数、反代和备份流程见[自托管指南](../guides/zh-CN/self-hosting.md)。

MailX Server 为个人单用户工作台提供自托管服务。主人可使用多个邮箱和空间，通过本地密码、可选 TOTP 或已绑定的 OIDC 身份登录同一工作台。产品定位见 [ADR 0006](../adr/0006-server-multi-client-backend.md#2026-12-修订收敛为单用户自托管实例)。

## 实例生命周期与目录边界

`mailx-server serve` 在读取配置前安装关停信号监听，校验配置后绑定主监听器和可选的独立正文监听器，再检查实例和主密钥。主监听器提供静态工作台（对 `index.html`、`/oauth/authorize` 及 SPA 回退 HTML 返回 `Cache-Control: no-cache`，对带内容指纹的 `/assets/*` 返回 `public, max-age=31536000, immutable`，对其余根级静态图标与 manifest 返回 `public, max-age=3600, stale-while-revalidate=86400`）、`/api/v1`、SSE 事件和可选的远程 MCP。健康和就绪探针位于主监听器。进程关闭时停止接收新连接，关闭事件流、撤销正文授权、排空请求并关闭常驻核心。

认证库位于 `/data/auth/instance.sqlite3`，包含唯一实例标识与主密钥的配对信息。自动生成的密钥保存在 `/data/auth/master.key`，外置密钥与实例配套管理。邮件库和凭据使用固定的 `/data/mail/`。只在空目录创建新实例。已有目录必须符合当前布局，拒绝未知内容、越界链接和缺失或错误的密钥。

旧版测试实例的用户 ID、邮件目录和凭据库相互关联。单用户版使用新的实例 ID，拒绝原地接管旧卷。推荐每人用空卷重新部署、注册本地主人并重配访问和授权。个人邮箱配置可通过已有加密同步库合并，也可手动导入 `.mailxbak`。邮件由服务商重新同步，仅本地留存的内容需单独保存。具体步骤见[迁移指南](../guides/zh-CN/self-hosting-migration.md)。

`auth/instance.lock` 限制同卷并发服务进程。认证库记录邮件库首次打开是否成功，已初始化实例要求完整的 `mail/mailx-<uuid>.sqlite3`。新建邮件库先在同目录的临时文件中初始化核心表，并在 `host_binding` 中写入完整实例 UUID，落盘后仅在目标文件缺失时发布。启动、重试和 `reset-owner` 均校验目录、邮件库的归属和实例凭据。SQLite 以主库文件名派生 WAL、SHM 与回滚日志名。目录检查拒绝其他实例的数据库及伴随文件。增量 WAL 可能只有业务页，恢复时需保留同一时点的整卷文件及其原名。邮件库存在非空 WAL 时同时校验主文件和已提交快照的实例标识。停机校验使用内存中的 WAL 索引并关闭自动写回，在线恢复读取正在运行的实例快照。认证库写入中断需要回滚时，先在权限受限的临时副本上用 SQLite 恢复并校验配对信息，再允许打开原库执行恢复。

首次注册提交后或服务重启时，进程主动打开唯一的 `MailxCore`。发件队列在初始化状态写入成功并确认启动时才开始领取任务，关闭信号先到达时保留待发项。多会话共享工作台，最后一次退出后后台任务继续运行。`/api/v1/healthz` 仅报告进程存活，`/api/v1/readyz` 在认证正常且待注册或运行中时返回 200。启动中、故障或关停时返回 503。已登录的主人可通过 `/api/v1/startup` 和 `/api/v1/startup/retry` 查看状态和重试。相应 RPC 使用同一状态与修订号。已打开的 Web 页面通过 SSE 断线和业务接口的 `coreNotReady` 信号复查服务状态，确认失败后进入诊断页。每次推送事件前核验会话，以覆盖独立进程执行的 `reset-owner`。

流式上传在接收文件前验证会话，读完文件后再次校验当前会话、访问来源、CSRF 和运行状态，再将文件交给核心。慢上传期间允许其他页面退出或撤销会话。

`vault.enc` 实现 core 的 `SecretStore`。凭据库密钥由主密钥和实例标识经 HKDF-SHA256 派生，XChaCha20-Poly1305 使用随机 24 字节 nonce，并将实例标识作为附加认证数据。写入以临时文件和原子替换完成。认证失败的文件拒绝读取和覆盖。认证库内的 TOTP 密钥也使用主密钥派生的密钥保护。邮件数据库、正文和附件需要由部署方保护存储及备份。

## Web 认证

首次本地注册前 `setupRequired` 为 `true`。首个完成注册的人取得实例所有权，注册入口随即关闭。部署者应在完成注册前限制访问。

本地主人邮箱去掉首尾空白并转换为 ASCII 小写。总长度最多 254 字节，`@` 前为不超过 64 字节的 ASCII 点分原子，域名标签为 1 至 63 字节的字母、数字或内部连字符。允许单标签域名。Web、命令行和服务端统一去掉本地密码两端的 Unicode 空白（White_Space）和 U+FEFF，保留内部空白。创建或修改时按剩余的 UTF-8 字节数检查 8 至 256 字节。登录和身份复验只验证处理后的值一次。该规则不适用于邮箱账号密码和 OIDC 客户端密钥。

服务使用 Argon2id 保存密码哈希。Web 初始化默认启用两步验证（TOTP），用户可明确选择跳过。启用时，浏览器在本地生成二维码，用户扫码并验证 6 位动态验证码后获得 8 个一次性恢复码。本地登录先验证邮箱和密码，仅在启用 TOTP 时再验证动态验证码或未使用的恢复码。

主人以本地凭据登录已确认的主站，复验当前密码及已启用的第二因素后发起 OIDC 绑定。候选客户端与密钥只存于内存。绑定和登录分别用一次性事务记录浏览器 Cookie 摘要、`state` 摘要、`nonce` 和 PKCE S256 验证材料。绑定事务额外关联候选编号和发起会话，限时五分钟。回调完成授权码交换、JWKS 验签、发行方、受众、时间和 `nonce` 校验后，仍需原会话确认身份。绑定、密钥密文、修订号、相关会话撤销和审计在同一数据库事务中提交。取消、超时或失败时，原绑定继续生效。

登录时精确匹配已绑定的 `issuer` 和 `subject`。登录页在主站提供相应按钮，本地密码始终可用。更换或解除绑定会撤销原 OIDC 会话并清理进行中的授权事务。

主站用 `HttpOnly`、`SameSite=Lax` 的 Cookie 标识认证库中的可撤销会话，HTTP 和 HTTPS 会话分别使用独立的 Cookie 名称。HTTPS 启用 `Secure`，同一主机试用 HTTPS 时仍可通过原 HTTP 页面撤销。初始化、OIDC 登录和普通本地登录的会话有效期为 12 小时。本地登录时勾选「在此浏览器保持登录 30 天」（默认不勾选）才签发 30 天会话。到期时间在签发时固定，访问不会续期，服务重启后有效会话仍可用。核心就绪后，业务请求可访问同一工作台。浏览器 Web 登录、邮箱供应商授权与远程 MCP 授权各自使用独立凭据。

### 服务端设置

登录后经 [Web 实例管理接口](../contracts/app-api.md#自托管-web-实例管理)读取和保存服务端设置。命令要求有效会话、来源与 CSRF，邮件核心未就绪时也可从故障页使用。匿名会话只提供注册、登录、可用 OIDC 和品牌所需信息。正文源在登录成功后才交付给浏览器。

写入使用认证库 `instance_settings` 的独立修订号。在同一写事务复核当前会话与修订号，变更与审计记录一同提交，成功后应用到进程。过期修订号返回 HTTP 409（`revision_conflict`）。相同值保留修订号，其他标签通过通知重新读取生效值。主密钥来源只显示是否外置。

### 本地认证与会话接口

`GET /api/v1/auth/session` 在登录后返回 `owner`（邮箱、显示名和 TOTP 状态）、`instanceId`、`loginMethod`（`local` 或 `oidc`）、`expiresAt`（Unix 秒）和 `csrfToken`。匿名请求的这些字段为 `null`。浏览器按实例标识保存引导进度。下列 POST 均校验请求来源，登录后的安全操作还要求有效会话和匹配的 `X-CSRF-Token`。两种登录方式共用本地凭据复验。

| POST 路径（相对 `/api/v1/auth`） | 请求体 | 行为 |
| --- | --- | --- |
| `/local/setup/prepare` → `/local/setup/complete` | `{email, displayName?, password}` → `{prepareToken, totpCode}` | 默认引导流程，先准备二维码，验证新密钥的动态验证码后注册主人。 |
| `/local/setup` | `{email, displayName?, password}` | 跳过扫码时仅创建本地密码，返回空恢复码数组。 |
| `/local/login` | `{email, password, rememberMe?, totpCode?}` | `rememberMe` 默认 `false`。收到 `totp_required` 后沿用登录信息和期限选择，补交 `totpCode`。 |
| `/local/password` | `{password, newPassword, totpCode?}` | 复验后修改本地密码，返回 `{session}`。新密码为 8 至 256 个 UTF-8 字节。 |
| `/totp/enable/prepare` | `{password}` | 核验密码，返回绑定当前会话的 `prepareToken` 和新二维码所需的绑定信息。 |
| `/totp/enable/complete` | `{prepareToken, totpCode}` | 验证新密钥的动态验证码，启用 TOTP 并签发 8 个恢复码。 |
| `/totp/disable` | `{password, totpCode}` | 关闭 TOTP，原恢复码失效。 |
| `/totp/recovery-codes/regenerate` | `{password, totpCode}` | 用 8 个新恢复码替换整组旧码。 |
| `/sessions/{id}/revoke` | `{password, totpCode?}` | 复验后撤销单个其他 Web 会话，返回 `{revokedCount}`。 |
| `/sessions/revoke-others` | `{password, totpCode?}` | 复验后撤销执行事务时的所有其他 Web 会话，包括确认期间新增的会话。返回实际撤销的 `{revokedCount}`。 |
| `/login-alerts/claim` | `{}` | 当前会话领取尚未展示的成功登录摘要。无新记录时 `alert` 为 `null`，其他标签页持有领取权时返回 `retryAfter` 秒数。 |
| `/login-alerts/ack` | `{claimId}` | 仅对本会话匹配的领取批次确认，返回 `{acknowledged}`。 |

准备二维码时仅在内存中暂存注册信息。只有准备响应包含 `totpSecret` 和 `otpauthUri`。两种注册完成后均返回 `{session, recoveryCodes, recoveryCodesVersion}`。`prepareToken` 有效期为 15 分钟，服务重启或连续验证失败 5 次后需重新扫码。初始化和账户安全页的绑定凭据失效时返回 HTTP 403（`invalid_prepare_token`）。待扫码的首次注册请求最多保留 16 个，达到上限时新请求返回 HTTP 429（`rate_limited`），已签发的二维码可继续使用。注册主人时，在同一 SQLite 写事务内复查主人是否已注册、写入凭据并签发会话。提交成功后关闭注册，后续初始化请求返回 HTTP 409（`setup_unavailable`）。

本地登录按客户端 IP、归一化邮箱及两者组合分别限流。通过限流检查后，服务端先用唯一主人的密码摘要校验密码，再比对邮箱。安全复验采用独立的实例和 IP 限额。修改密码、关闭 TOTP、重新生成恢复码和退出其他会话均须核验当前密码。已启用 TOTP 时还须提供新的动态验证码或未使用的恢复码。修改密码或启停 TOTP 后，服务端轮换当前会话 Cookie 和 CSRF 令牌，保留原到期时间，并撤销其他 Web 会话。已使用的恢复码、凭据变更和会话轮换随事务一起提交。事务回滚后可使用原凭据重试。若成功响应在会话 Cookie 已更新后中断，页面重新查询服务器会话。会话到期时若无法确认有效身份，页面退出工作台。

以下接口同样位于 `/api/v1/auth`，要求有效 Web 会话。时间为 Unix 秒。访问认证库无需等待邮箱核心启动。

- `GET /sessions` 返回 `{sessions,serverTime}`。可见的安全页每分钟刷新一次，按服务端时间计算其他会话的到期时间。每项包含独立随机管理标识 `id`、`current`、`label`、`browser`、`os`、`deviceType`、`loginIp`、`loginMethod`、`loginAt`、`lastSeenAt` 和 `expiresAt`。当前会话在首位，其余按最后活动倒序。访问时仍按 `owner_sessions` 复查权限和到期时间。
- `PATCH /sessions/{id}` 按 POST 的来源和 CSRF 规则校验，接收 `{label}`。去除首尾空白后最多 32 个 Unicode 码点，拒绝控制字符，空字符串清除备注。成功时返回 `{saved:true}`。目标失效或尝试单独撤销当前会话时返回 HTTP 409（`session_unavailable`）。撤销事务同时核验操作者、目标、密码和已启用的第二因素，提交后清理目标正文授权并通知事件流重新检查。
- `GET /login-history` 接受 `days=1|7|30|90`、`kind=all|success|failure|limited|ended`、`method=all|local|oidc` 和可选 `cursor`。默认最近 90 天和全部类型及方式。返回 `{events,nextCursor,lastLoginAt,failedLastWeek}`，统计独立于筛选。按事件时间和 ID 倒序，每次最多 30 条，下一页原样传回游标。事件含 `id,at,kind,reason,loginMethod,browser,os,loginIp,label,firstAt,count`。同一五分钟内按来源、方式、原因累计失败，最多 64 个明细组，超出部分按方式和原因归入 `*`。进入限流时记事件，登录后的复验错误单独限流。OIDC 计入明确的身份校验失败和未匹配绑定身份的登录，排除取消、登录事务过期、绑定流程和提供方不可用。时间筛选、近七天失败数及清理都按最后一次尝试判断整组归属，边界处最多多计起点前 299 秒内同组的尝试。结束事件的 IP 指向被结束会话的原登录地址。
- `web-login-created` 和 `web-session-changed` 只通过 SSE 发送空对象。可见工作台在登录事件、首次连接、恢复可见或重连时检查新登录。设置和登录记录弹窗内分别提供可操作的提醒位置。其他模态窗口打开时暂缓领取和显示，关闭后重新检查。浏览器的联网标记不作为访问局域网服务的条件。每次成功登录从自己的审计 ID 开始跟踪，轮换当前凭据保留进度。领取权有效 20 秒，领取与确认请求各限时 10 秒，返回的 `alert` 含 `claimId,id,count,at,loginMethod,browser,os,loginIp`。页面展示后确认至该批最后一条，期间新增记录留给下次领取。确认丢失且领取权被接管时可能再次展示。
- 首次打开可写实例时在事务中增建 `web_session_details` 和 `web_login_failure_buckets`。仍有效的旧会话保留原期限并从当前审计位置接收提醒。登录历史、最近登录和提醒共用连接级临时视图 `web_successful_logins`，仅识别 `expiresAt` 为数值的结构化注册、本地登录和 OIDC 登录事件。提醒还排除注册。旧版审计行不改写、不补录，升级后实际发生的结束事件独立入账。登录来源沿用可信代理解析，只保存完整 IP 和粗粒度设备分类。读取历史时仅投影登录和结束事件，过期会话在清理前按实际到期时间归档。查询限定 90 天，启动时以及服务运行期间每小时清理一次过期记录，无需浏览器在线。

Web 端的备注、单独退出和批量退出请求限时 10 秒。网络中断、网关超时或响应缺少有效确认时，保留备注草稿，清空复验输入，刷新会话与摘要，不自动重放。登录记录打开期间，由当前筛选下的每页响应和后台首屏检查提供全局统计，暂停安全页单独轮询。从账户页提醒打开记录时复用同一弹窗。首屏重试成功后丢弃早于本次重试的预览，翻页保留新记录提示。

服务端和 Web 静态文件按同一版本部署。自定义客户端按上表提交字段，未声明的字段会触发 HTTP 422。

初始化、启用 TOTP 和重新生成恢复码的响应包含 `recoveryCodesVersion`。`GET /api/v1/auth/totp/status` 返回同一批次标识和剩余可用数量。更换整组恢复码时标识随之变化，使用单个恢复码时标识保持稳定。未启用 TOTP 时标识为 `null`。浏览器在首次展示、恢复焦点、页面重新可见或收到恢复码变更通知时核对批次，核对通过后才展示恢复码和保存操作。

本机命令 `reset-owner` 校验已注册的实例与密钥，在同一事务中重置密码、重新启用 TOTP、替换恢复码、撤销所有 Web 会话、暂停 OIDC 绑定并清除登录与绑定事务。外部 OIDC 模式同时关闭远程 MCP 并清除内省凭据。服务进程在处理相关请求前按修订号刷新配置。

空实例默认通过网页完成注册。`init-owner` 可在停机时预置主人。服务用户先校验部署配置、邮箱、主站与代理，读取一次可选的密码文件首行。容器以 root 启动时，入口脚本通过 `gosu` 执行服务进程，保留一个只处理目录的子进程。校验成功后，服务进程通过继承的匿名管道发送绝对路径，子进程独立检查路径、仅为缺失或空目录准备属主。管道无需在 `/dev/shm` 中创建文件，只有实际更改目录属主时才需要 `CHOWN`。服务进程等待子进程成功退出后才打开实例。以普通用户运行容器时直接使用现有权限。

建库和注册分别提交，`empty` 状态允许原地重试。`init-owner` 取得独占锁，核对主密钥、实例结构、认证状态、邮件库及迁移记录。服务用户须能在 `auth/` 和 `mail/` 中创建文件。命令检查认证库实际连接是否只读，并以读写方式打开已有邮件库和 SQLite 辅助文件（`-wal`、`-shm`、`-journal`）检查权限，检查本身不创建、截断或删除文件。首次打开邮件库前，`registered` 实例的邮件库文件可以尚未创建。若路径已存在，`init-owner` 必须验证它是有效的邮件库，遇到同名目录或检查失败时拒绝继续。`serve` 保留首次打开失败时的登录和重试流程。

若状态为 `registered` 或 `initialized` 且主人邮箱归一化后相同，则返回 `3`，不比较或更新密码，不写配置、审计或会话。邮箱不匹配、配置错误、锁冲突或实例异常返回 `1`，参数用法错误返回 `2`。无主人时才生成所需的随机密码并计算密码摘要。注册在同一 `IMMEDIATE` 事务内复核主人和空凭据库，写入主人、`registered` 状态、可选的主站与可信代理以及 `cli_init_owner` 审计。提交成功返回 `0`，仅此时输出生成的密码。默认关闭 TOTP，OIDC 由主人登录后在网页绑定。

`recover-access` 需要停机并持有实例锁。三个维护命令均校验已有邮件库的有效快照及迁移记录。恢复访问时指定 HTTP 回环地址，在同一事务中清除额外来源与可信代理、暂停 OIDC 绑定、撤销 OIDC 会话和进行中的授权、关闭远程 MCP 并废止内置 OAuth 授权码与令牌。详见[恢复工作台访问地址](../guides/zh-CN/self-hosting.md#恢复工作台访问地址)。

### 局域网 HTTP 与浏览器能力

默认单端口部署可同时供局域网 HTTP 直连和 HTTPS 反向代理使用。每次写入校验浏览器来源和 Host。显式主站模式下按可信对端提供的协议、主机和端口校验入口。可信代理默认包括 `127.0.0.0/8` 和 `::1`。转发链从右向左找到首个非可信地址作为限流键。重复或无效的转发信息回退到直接连接。HTTPS 入口使用 Secure Cookie。

主站、额外允许源和可信代理共用五分钟候选。仅因候选获得访问权的地址返回 `confirmationOnly: true`，只开放会话、本地登录、退出和确认所需的设置读取、确认与取消。新地址使用本地凭据重新登录，再从同一会话确认。提交时在认证事务中按候选配置复核主站、实际对端和协议。撤销、超时或重启后使用原配置。确认主站变更时在同一事务中暂停原 OIDC 绑定、撤销对应会话、废止待处理的 OIDC 事务、OAuth 授权码和令牌，随后断开旧的 MCP 会话。主站、额外来源或可信代理变化时，原 Web 事件流按入口和实际对端复核，失去权限后断开，正文授权同步清除。仍在准备的正文请求须在登记授权时复核请求开始时的访问配置。独立正文源按完整来源隔离。

初始化、登录和账户安全界面在 HTTP 下提示连接未加密。HTTP 下同样可选择保持登录 30 天，勾选时额外提示会话 Cookie 可能被截获。

浏览器可能将回环 HTTP 视为安全上下文，因此工作台按实际能力选择实现。`randomUuid()` 优先使用原生方法，缺失时通过 `crypto.getRandomValues()` 生成 UUID v4。`writeClipboardText()` 在原生复制不可用或失败时尝试临时文本框复制，随后恢复焦点和选区。系统通知先检查浏览器安全上下文，再读取 API 支持情况和权限。

## 共享领域 RPC 边界

主站的 `/api/v1/rpc/{command}` 端点（`server/src/api/rpc.rs`）在 `RpcScope::Main` 下将所有宿主无关的领域命令直接委托给 `mailx-host-rpc`，与桌面端及前端 `frontend/src/lib/core-rpc-client.ts` 保持同一规范 wire 契约，不在 `server/` 中复制共享 `Args` 结构体或分发分支。

`server/src/api/rpc.rs` 只处理服务端 / Web 专属命令（例如 OAuth 设备码流程、会话绑定的正文令牌存储、远程 MCP 设置、页内写信状态跟踪与 Web 验证码复制）。本地文件夹管理（新建、改名、删除、保存到本地与撤销导入）已由 `mailx-host-rpc` 统一开放，浏览器宿主通过 `POST /api/v1/folders/{id}/import`（`field.chunk()` 边收边落盘至实例邮件目录内的临时文件并受 100 文件 / 64 MiB 限额保护）、`GET /api/v1/emails/{id}/export`（`.eml`）和 `GET /api/v1/folders/{id}/export`（逐封流式 `mboxrd`）补齐浏览器文件导入导出（前端 `BROWSER.localFolders = 'full'`）。桌面专属 OS 能力（窗口外观、托盘、开机自启、原生目录选择器、应用内更新、本地 MCP Agent 配置、原生日历等）不在 `server/` 中暴露伪无操作桩，前端统一通过 `frontend/src/lib/host/capabilities.ts` 按宿主能力门控；上述边界由 `bun run guardrails:check` 在 CI 中强制校验。

## 邮件正文隔离

默认由主端口的 `/body/*` 路由提供正文，通过 CSP 沙箱隔离来源并禁用脚本。启用独立正文源时，`body_server` 通过第二个监听器提供正文、内联资源、图片代理和外链确认，并复用 `core/src/mail/body_source.rs` 中的共享 `mailx_core::mail::BodySource`、`BODY_TOKEN_LIFETIME`、`body_dark_css` / `mail_body_css` 与 `prune_body_tokens`。浏览器经主站请求与邮件和签发会话绑定的短期正文令牌，并在隔离 iframe 中访问正文源。正文令牌在自身有效期和签发会话有效期中较早的时间到期，重试图片时换发的令牌也受同一会话期限限制。退出其他会话时，服务端仅清理已撤销会话的正文令牌及待确认链接。正文源通过令牌关联的会话哈希复查认证库，命令行重置后，旧令牌请求返回 HTTP 404。正文源不使用会话 Cookie。响应包含严格 CSP、`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer` 和 `Cache-Control: private, no-store`。零配置单端口模式仅允许同源页面嵌入正文。显式配置访问源时，`frame-ancestors` 使用允许的主站源列表。独立正文源在自动模式下使用请求的 `Origin`，省略时从与主机匹配的 `Referer` 或可信转发协议、选中的会话 Cookie 和主机推导工作台来源。无法确定来源时使用 `'none'`。

MIME 内容经过净化后，由 `bind_resources_with_prefix` 在服务端重写资源地址。单端口模式使用根相对的 `/body/` 路径，独立正文源使用配置的 HTTP(S) 前缀。绑定只接受与当前正文令牌匹配的资源路由，涵盖 CID、相对 MIME 部件 `PartIndex` 和远程图片。服务端逐次校验正文令牌与资源绑定。桌面宿主使用自身的自定义协议绑定。双域名部署时为两个监听器配置不同的 HTTPS 源。

## 远程 MCP 与邮箱授权

主站的 `/mcp` 使用 Streamable HTTP。每个请求分别校验 PAT、内置 OAuth 或外部 OIDC 访问令牌，并复核工作台工具授权。浏览器会话 Cookie 会导致拒绝。会话 ID 绑定签发凭据和配置版本。工具范围、附件访问与移入废纸篓权限由共享工具层检查。

内置 OAuth 2.1 AS 发布授权服务器元数据。公开客户端和动态注册客户端须使用 PKCE S256。主人在主站同意页授权，服务验证回调地址并绑定授权码、令牌和 RFC 8707 `resource`，资源为主站的 `/mcp`。DCR 使用 RFC 7591，只有显式启用后才公开，所有回调 URI 的主机必须精确匹配允许名单。授权码兑换、刷新和访问均核对同一资源。手动注册客户端由主人管理。Web 登录不能授予工具权限。RFC 9728 PRM 在 `/.well-known/oauth-protected-resource/mcp` 公布资源与授权服务器，Bearer 质询包含其地址。

外部模式用已绑定身份的发行方发布发现信息，验证访问令牌的用途、签名或内省结果、精确主体、受众和时效。仅复用 Discovery 与 JWKS 缓存。每个请求重新检查授权。外部模式的事件流每十秒复查配置，不透明令牌同时重新内省，验证超时即断开。到期、撤销、停用工具或传输、变更主站与可信代理时会终止相应流。详见 [MCP 契约](../contracts/mcp.md#5-远程扩展边界)。

Web 连接支持设备码的邮箱时使用 RFC 8628。在供应商官网完成设备授权后，服务端轮询并保存邮箱凭据。目前 Microsoft 个人邮箱预设支持这条路径。

## 实例开关与出站策略

远程 MCP、DCR、全局内网出站和自定义出站代理默认关闭。主人在服务端设置中选择 `builtin` 或 `external_oidc`，显式确认主站后方可开启。关闭时传输、授权、发现及其预检返回 404。内置模式要求 DCR 使用非空精确回调主机名单，缩小名单时在同一事务内撤销受影响的客户端和授权。

邮件协议、OIDC 和共享 HTTP 客户端在连接前检查解析结果。主人在「设置 → 服务端 → 网络访问权限」中逐一开放受信主机，或允许访问私有及回环地址。IPv4、IPv6 链路本地地址和已知 EC2 IPv6 元数据地址始终受限。自定义代理需单独启用，具体代理由对应账号或服务指定。策略在保存后应用于新连接。远程邮件图片沿用独立的公网资源限制。详见[网络与安全](network-security.md)。

以主机名给出的目标被本地 TUN 代理映射到 fake-IP 网段（`198.18.0.0/15`、`2001:2::/48`）时，托管出站策略接受该地址：认证的仍是原主机名的 TLS 证书，映射本身不能让连接指向未经验证的对端。目标直接写成字面地址时仍拒绝，链路本地与元数据地址不论是否在名单中都不放行。

## 声明式实例品牌标识与 `/custom/*` 静态资源

自托管或衍生部署（参见 `TRADEMARKS.md`）可通过纯声明式环境变量配置实例品牌名称（`MAILX_BRAND_NAME`）、页面标题（`MAILX_APP_TITLE`）、描述（`MAILX_APP_DESCRIPTION`）以及只读静态目录（`MAILX_CUSTOM_STATIC_DIR`，挂载到主站 `/custom/*`）下的浅色 / 深色图标、`apple-touch-icon` 与社交分享预览图。`server/src/web_branding.rs` 在启动期完成路径规范化、图片扩展名校验、拒绝符号链接、白名单文件加载与 8 位 SHA-256 内容指纹（`?v=<hex>`）拼接、`index.html` `<head>` 与 `site.webmanifest` 元数据渲染，并通过 `GET /api/v1/auth/session` 的可选 `branding` 字段驱动初始化页、登录页、OAuth 授权页、引导页、浏览器通知与工作台顶栏左上角品牌标识（Web 工作台默认展示 `MailX`，侧栏折叠为窄轨时自动收起文字）；主站 `/custom/*` 仅按白名单提供已配置的静态图片并强制下发 `Content-Security-Policy: default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; sandbox` 与 `X-Content-Type-Options: nosniff`，服务端从不注入任何 `<script>` 或 `<style>` 标签，隔离的 `body_server` 源也不挂载 `/custom/*`。
