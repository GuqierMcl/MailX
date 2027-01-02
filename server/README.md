# mailx-server

MailX 的个人自托管 Web 宿主：同一进程为浏览器工作台提供 HTTP API 与 SSE，为远程 Agent 提供可选的 Streamable HTTP MCP，并通过沙箱隔离邮件正文，可选用独立正文源。账号、同步、检索、草稿、发送与工具逻辑全部来自 `core/`，宿主无关领域命令由 `host-rpc/`（`mailx-host-rpc`）统一分发，本包只负责认证、运行时生命周期、传输与部署边界。

MailX Server 是个人单用户自托管实例。主人通过本地密码和可选的 TOTP 登录，可在工作台内连接多个邮箱并使用空间。OIDC 仅允许与绑定的发行方和主体完全匹配的身份登录。部署与备份见[自托管指南](../docs/guides/zh-CN/self-hosting.md)，旧版测试实例推荐用空卷重新部署。复用加密同步库、手动迁移和回退见[迁移指南](../docs/guides/zh-CN/self-hosting-migration.md)，宿主设计见 [Web 服务器宿主](../docs/architecture/web-server.md)，验证方式见[验证指引](../docs/development/validation.md)。

## 1. 边界

本包承担：

- 实例级认证库、Web 会话、CSRF / Origin 校验、OIDC 身份绑定；
- 启动并维护实例唯一的常驻 `MailxCore`，管理事件和有序关闭。
- 主站 API、SSE、静态工作台，以及独立的正文源；
- 远程 MCP 的传输、令牌校验与 OAuth 授权服务器；
- 可选的[附件转存](src/attachment_export/mod.rs)，将选中的邮件附件直接写入服务器上指定的目录，与实例数据分开存放。
- 实例开关、出站策略装配、健康探针与部署配置。

本包不承担：

- 邮件协议、存储、搜索、草稿、发件队列与工具实现（都在 `core/`）；
- 共享领域 RPC 命令的分发与参数定义（在 `host-rpc/`，本包不复制共享分支或 `Args` 结构）；
- 桌面专属 OS 能力（窗口外观、托盘、开机自启、原生选择器、更新器、本地 MCP Agent、原生日历等；前端通过 `frontend/src/lib/host/capabilities.ts` 门控，不在本包添加伪无操作桩）。

每个数据目录由一个服务进程写入。桌面与服务端分别维护 SQLite 和凭据。

## 2. 模块

| 路径 | 职责 |
| --- | --- |
| `src/lib.rs` | 库目标入口，向集成测试暴露 `api::router`、`body_server::router`、状态与配置模块 |
| `src/main.rs` | 二进制入口，处理 `serve`、`healthcheck`、`init-owner`、`reset-owner`、`recover-access` 子命令、运行时与信号处理、监听器装配和有序关闭 |
| `src/config.rs` | 从环境变量构造 `ServerConfig`，失败即拒绝启动；`MAILX_*_FILE` 由 `env_loader` 展开 |
| `src/auth/settings.rs`、`src/api/instance.rs` | 实例配置与修订号、已登录的管理接口、提交后应用设置 |
| `src/state.rs` | 进程内共享状态：配置、认证库（经 `run_auth` / `run_oauth_auth` 卸载到阻塞线程）、OIDC、实例生命周期、MCP 会话与 OAuth 限流器 |
| `src/instance.rs` | 初始化和校验目录、实例标识与密钥，供服务和本机恢复命令共用 |
| `src/lifecycle.rs`、`src/instance_runtime.rs` | 串行启动、故障重试与关闭，装配邮件核心、工具、AI、设置和 SSE |
| `src/secret_store.rs` | 实现 core 的 `SecretStore`：`vault.enc`，使用实例专属密钥的 XChaCha20-Poly1305，实例 ID 作为附加认证数据 |
| `src/auth/` | 实例认证库与身份：Argon2id、TOTP、恢复码、OIDC 登录、PAT 与内置 OAuth、会话 Cookie 与 CSRF |
| `src/auth/schema.sql` | 空卷初始化使用的完整认证库定义，实例、主人、外部身份绑定和实例设置各限一行 |
| `src/auth/mcp_oauth.rs` | 内置 OAuth 2.1 授权服务器的状态机（客户端、授权码、令牌、刷新） |
| `src/api/mod.rs` | `/api/v1` 主路由、鉴权、SSE、上传与二进制响应、静态资源；REST 形状 JSON 路由经 `rpc_response` 复用 RPC 分发 |
| `src/api/rpc.rs` | 在 `RpcScope::Main` 下将共享领域命令委托给 `mailx-host-rpc`，仅保留 Web / 服务端专属端点（设备码 OAuth、正文令牌、远程 MCP 开关、页内写信、Web 验证码复制） |
| `src/body_server.rs` | 正文令牌库与正文源的 HTTP 处理：复用 `mailx_core::mail::BodySource` 提供内联资源、图片代理、外链确认 |
| `src/mcp_http.rs` | 远程 MCP 的 Streamable HTTP 传输、会话注册与工具调用，复用 `mailx_mcp_server::wire::to_tool` |
| `src/auth/remote.rs`、`src/mcp_http/authorization.rs`、`src/auth/oidc/access_token.rs` | 远程模式设置、按请求核验工具权限、控制流式连接期限与撤销，验证外部访问令牌 |
| `src/mcp_oauth_http.rs` | OAuth 发现、授权页、令牌、撤销、DCR 等 HTTP 端点 |

## 3. 运行时

启动时先解析部署参数，安装网络策略并绑定监听器。校验实例和密钥后，待注册实例提供初始化页，已有主人则主动打开唯一工作台。

请求路径：

- 工作台使用会话 Cookie 认证，业务命令经 `POST /api/v1/rpc/{command}` 使用就绪的核心。
- 正文请求经短期令牌绑定邮件和签发会话，并下发严格 CSP 与 `nosniff`。
- 远程 MCP 在主站以 PAT、内置 OAuth 或绑定身份的外部访问令牌验证请求。工具操作还须通过工作台授权，携带浏览器会话的请求会被拒绝。见 [MCP 契约](../docs/contracts/mcp.md#5-远程扩展边界)。

所有浏览器共用同一核心。主人注册提交后，服务立即调度启动。浏览器退出后，同步、定时发送与提醒继续运行。`GET /api/v1/healthz` 表示进程存活。认证库可用且处于待注册或核心运行状态时，`GET /api/v1/readyz` 返回 200。核心启动中或故障时，业务与就绪探针返回 503，登录、注销、启动诊断和重试保持可用。关停时先撤销就绪，结束长连接及正文授权，再排空 HTTP 并收尾发件队列和 OAuth。

同一数据卷只允许运行一个服务进程。MCP 会话、OAuth 限流器、正文令牌和 SSE 广播都在进程内存中，登录限流和 Web 会话保存在认证库。跨节点与共享存储的重新评估条件见 [ADR 0006](../docs/adr/0006-server-multi-client-backend.md)。

## 4. 磁盘布局

```text
/data/
  auth/
    instance.sqlite3          # 实例、主人、会话、授权与审计
    instance.lock             # 服务进程独占锁
    master.key                # 自动生成时保存在此处
  mail/
    mailx-<uuid>.sqlite3       # 邮件、草稿、队列与设置引用
    vault.enc                 # 加密邮箱凭据
    settings.json             # 应用偏好
    image-cache/              # 远程图片缓存
    ...                       # 附件与正文 blob，由 core 管理
```

附件转存可使用服务器本机磁盘、独立数据盘或已挂载的网络共享目录，无需 NAS。Windows 和 macOS 上的 Docker Desktop、Linux 主机及兼容的 NAS 均可运行 Linux 镜像，将专用可读写目录挂载到容器的 `/exports`。原生 Linux 和 macOS 部署通过 `MAILX_EXPORT_DIR` 指定绝对路径。Windows 原生 Server 暂不提供附件转存。

服务不创建转存根目录，也不调整目录权限。启用前会在所选目录检测读写、目录同步和无覆盖改名。检测失败时保留原设置，普通下载仍可用。正式使用前先试存附件，重新挂载后核对目录和文件标识是否稳定。转存文件需独立备份。记录与恢复见[转存实例表](../docs/architecture/database-migrations.md#自托管实例的附件转存记录)，启用、迁移与清理见[服务器附件转存](../docs/guides/zh-CN/self-hosting-export.md)。

停机后将整个 `/data` 与主密钥一起备份、恢复。保留所有文件的原名，`<uuid>` 代表实例 UUID。密钥缺失、配对失败或布局无效会阻止启动。服务启动、重试和 `reset-owner` 都核验邮件库中的实例 UUID。邮件库首次打开成功后，实例要求 `mail/mailx-<uuid>.sqlite3` 完整且与认证库配对。容器默认使用 UID/GID 10001。

## 5. 配置

监听器、目录和密钥等部署项由启动环境指定，支持的文件来源由 `env_loader` 逐项解析。实例设置保存在认证库中，核心启动故障时可从诊断页访问。

默认以单端口运行，可通过 `http://<服务器 IP>:8080` 访问。首次启动时，服务端会在数据目录中生成并保存主密钥，也可通过 `MAILX_MASTER_KEY` 或 `MAILX_MASTER_KEY_FILE` 提供。访问源、可信代理与独立正文源的配置见[自托管指南](../docs/guides/zh-CN/self-hosting.md)。

在「设置 → 服务端」修改访问地址、可信反向代理、网络访问权限、OIDC 统一登录、远程 MCP 和版本检查。主站变更须在新地址重新登录后确认。全局内网出站和自定义代理默认关闭。部署参数和可选访问方式见[自托管指南](../docs/guides/zh-CN/self-hosting.md#常用环境变量)。

## 6. 本地运行

```sh
# 只检查本包，不需要 Tauri、WebView 或 frontend/dist
cargo check -p mailx-server --locked

# 单元与 HTTP 边界集成测试
cargo test -p mailx-server --locked

# 启动并复用数据目录中的主密钥
export MAILX_DATA_DIR="$PWD/.mailx-server-dev"
cargo run -p mailx-server --locked -- serve
```

首次使用时，可在工作台初始化页填写邮箱和密码。请在开放访问前完成注册。首个完成本地注册的用户会成为唯一的主人并自动登录。默认启用 TOTP，扫码验证后保存 8 个一次性恢复码，也可明确选择跳过。要加载真实前端，先 `bun run build`，再设置 `MAILX_STATIC_DIR=frontend/dist`；未设置时只有 API，没有静态工作台。

初始化和 OIDC 登录的会话有效期为 12 小时。本地登录默认 12 小时，可选择保持登录 30 天。会话保存在认证库中，重启服务后仍按原定时间到期。主人可在「账户与安全」查看到期时间、修改本地密码、管理两步验证和恢复码、退出其他会话。修改本地凭据时，两种登录方式均须复验当前本地密码及已启用的第二因素。修改密码或启停 TOTP 会撤销其他会话，并轮换当前会话的 Cookie 和 CSRF 令牌，保留原到期时间。详见[本地认证与会话接口](../docs/architecture/web-server.md#本地认证与会话接口)。

「活跃会话」支持备注、单独退出和批量退出。「登录记录」展示 90 天内的安全事件。工作台通过事件流获知其他浏览器的新登录，重新连接后补报。升级前备份完整数据目录和配套主密钥。首次打开可写认证库时，服务端在事务内增建会话详情和失败汇总表，保留已有会话的到期时间。升级前的登录不会补录到历史、摘要或提醒中。升级后实际发生的退出和到期仍会记录，缺失的来源保持为空。无需清库或更换密钥。如需恢复，停止服务后将升级前的完整备份及配对密钥恢复到独立目录，使用对应旧版本核对。

使用本地密码登录已确认的主站后，可以[绑定一个 OIDC 身份](../docs/guides/zh-CN/self-hosting-access.md#绑定-oidc-统一登录可选)。回调验证与主人确认完成后，新绑定生效。更换或解除绑定会撤销先前的 OIDC 会话。

`recover-access --origin http://127.0.0.1:8080` 在停机并取得实例独占锁后恢复回环访问。两个恢复命令都接受 `--data-dir` 或部署环境中的数据目录，校验有效邮件库快照的迁移记录。操作步骤见[备份与恢复](../docs/guides/zh-CN/self-hosting-maintenance.md#备份与恢复整个实例)。

直接运行或使用无参数的 `serve` 启动服务。数据目录优先取 `MAILX_DATA_DIR_FILE` 首行，再取 `MAILX_DATA_DIR`。两者均未配置时，本机使用 `data`，镜像默认设置了 `/data`。`init-owner`、`reset-owner` 和 `recover-access` 优先使用显式指定的 `--data-dir`，后两个命令缺少目录来源时会拒绝执行。

停机后可用 `init-owner --email owner@example.com` 在空卷或待注册实例上创建主人。命令以服务用户读取 `--password-file` 指定文件的 UTF-8 首行，未指定时仅在提交成功后输出一次随机初始密码。Web 和命令行都忽略本地密码首尾的空白和 U+FEFF，创建或修改时按处理后的 UTF-8 长度检查 8 至 256 字节。主人、可选的 `--public-origin`、可重复的 `--trusted-proxy` 和审计记录在同一事务内写入。首次登录后请修改密码、启用 TOTP，按需在网页绑定 OIDC。

自动部署每次启动前均可执行该命令。退出码 `0` 表示创建成功，`3` 表示实例校验通过且主人邮箱一致，此时保留原密码和配置。`1` 表示配置、实例、锁或邮箱不匹配等错误，`2` 表示参数用法错误。只在 `0` 或 `3` 时启动服务。建库后注册仍可能回滚，不能用数据库文件是否存在判断注册状态。详见[离线预置](../docs/guides/zh-CN/self-hosting-maintenance.md#离线预置主人账号)。

`healthcheck` 按 `MAILX_BIND` 或 `MAILX_BIND_FILE` 访问主监听器的 `/api/v1/healthz`。通配地址使用对应 IPv4 或 IPv6 回环地址。`reset-owner` 仅对已注册且密钥匹配的实例重置主人凭据、TOTP 和恢复码，并撤销全部 Web 会话。请在本机保存一次性输出的临时密码、验证器密钥和 8 个恢复码，添加新的验证器条目后登录网页并修改密码。参数见 `mailx-server --help`。

`reset-owner` 同时暂停 OIDC 绑定并清除进行中的登录与绑定事务。使用外部 OIDC 的远程 MCP 会关闭，内省凭据随之清除。重新验证绑定后，可在主站重新配置远程 MCP。请核查保留的个人访问令牌和内置 OAuth 授权，撤销不再需要的访问。

### 后台新信提醒

实例就绪后接收已核验的增量新信。外部通知支持 Webhook、飞书群机器人、Bark、ntfy、Telegram Bot 与企业微信群机器人。Web Push 另按会话、工作台来源和邮箱授权。默认只发数量。可按浏览器、供应商或单个邮箱开启验证码提示或显示并复制。仅授权显示的单封浏览器推送可携带加密码值，外部渠道不接收识别结果。目标、签名身份和订阅保存在实例认证库，队列与展示关联仅在内存中保留。重启后重新检查授权，从新到达邮件继续。参见[自托管入门](../docs/guides/zh-CN/self-hosting.md)、[通知链路](../docs/architecture/web-server.md#常驻收信与通知)和[出站策略](../docs/architecture/network-security.md)。

## 7. 新增能力落在哪里

1. 业务规则与数据变化写在 `core/`，并提供宿主持有的应用服务入口。
2. 宿主无关的共享领域命令统一写在 `host-rpc/`（`mailx-host-rpc`）并在前端 `frontend/src/lib/core-rpc-client.ts` 对齐（由 `bun run guardrails:check` 校验），`src/api/rpc.rs` 自动经 `mailx_host_rpc::dispatch` 透传，不要在 `server/` 中复制共享分支或参数结构。只有服务端 / Web 专属命令落在 `src/api/rpc.rs`。
3. 只有非 RPC 形状才用独立路由：SSE、multipart 上传、二进制下载、OAuth 回调、MCP 与健康探针。可为普通 JSON 实现的路由不要另开一条。
4. REST 形状的 JSON 路由只解码输入，然后经 `api::rpc_response` 交给 `rpc::dispatch`（进而复用 `mailx-host-rpc`），不要重写一遍业务流程；带凭证的请求（如创建账号）除外，它们刻意不可序列化。
5. 认证库只有一个 SQLite 连接，且 Argon2id 故意很慢。处理器一律经 `AppState::run_auth` / `AppState::run_oauth_auth`（内部 `spawn_blocking`）调用，不要在 async 上下文里直接碰 `state.auth`；`handlers_do_not_call_the_auth_store_directly` 会拦住回退。
6. 新事件只需在 `core` 里给 `CoreEvent` 加变体并实现 `wire_name()`，各宿主与传输直接取这个名字；同时同步前端 `HOST_EVENTS`。
7. 新的实例开关加到 `config.rs`，同步自托管指南、Web 设置页展示和 `docs/architecture/web-server.md`。
8. 设置变更的共享副作用统一放在 `host-rpc/src/settings.rs`（`apply_settings_patch`），各宿主仅通过 `HostRpcContext` 回调撤销缓存并广播事件。

## 8. 检查

```sh
bun run server:check      # cargo check -p mailx-server --locked
bun run server:test       # cargo test -p mailx-server --locked
bun run guardrails:check  # host-rpc 对齐与后端分层门禁
bun run rust:fmt
bun run rust:clippy       # 含本包
```

`src/` 内的单元测试覆盖配置解析、凭证库、认证库、OAuth 状态机与常驻运行时；`tests/http_boundaries.rs` 用真实的 `AppState` 和临时数据目录驱动 `api::router` 与 `body_server::router`，覆盖匿名访问被拒、写请求的会话绑定 CSRF 与 Origin 校验、同一主人多会话共享数据及不同实例之间的隔离、远程 MCP 开关与授权撤销、正文源即失败也带隔离响应头，以及处理器不得直接阻塞调用 `state.auth` 的静态检查。`tests/outbound.rs` 独立运行使用真实连接的回环测试，按实例生存期串行验证进程级出站策略、POP3 收信、SMTP 投递、OIDC 登录及外部 MCP 授权。
