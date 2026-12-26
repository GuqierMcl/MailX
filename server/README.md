# mailx-server

MailX 的个人自托管 Web 宿主：同一进程为浏览器工作台提供 HTTP API 与 SSE，为远程 Agent 提供可选的 Streamable HTTP MCP，并通过沙箱隔离邮件正文，可选用独立正文源。账号、同步、检索、草稿、发送与工具逻辑全部来自 `core/`，宿主无关领域命令由 `host-rpc/`（`mailx-host-rpc`）统一分发，本包只负责认证、运行时生命周期、传输与部署边界。

状态：**测试中 / 暂未正式发布（Tier 2，排在桌面端迭代之后）**，单实例部署可运行测试。本包定位为与桌面端 1:1 对齐的**个人单用户自托管实例**（多身份通过应用内「空间」区分）；当前代码中的多用户自动建号、多用户角色与多租户 `TenantManager` 属于未发布测试阶段的过渡实现，计划在正式发布前移除并收敛为进程内常驻唯一 `MailxCore`（不再新增多用户或多租户能力），同时保留本地密码（可选 TOTP、会话管理）、可选 OIDC（收敛为单用户 `issuer` + `subject` 身份绑定，所有登录方式访问同一账号与同一份数据）以及远程 MCP 外部 OIDC 鉴权，迁移时尽量保留原用户 ID 与数据关联。部署与备份见[自托管指南](../docs/guides/zh-CN/self-hosting.md)，宿主设计见 [Web 服务器宿主](../docs/architecture/web-server.md)，验证方式见[验证指引](../docs/development/validation.md)；实际验证结果记录在当次 PR 与 CI。

## 1. 边界

本包承担：

- 实例级认证库、Web 会话、CSRF / Origin 校验、OIDC 身份映射；
- 租户运行时装配与回收，每个租户独占一个 `MailxCore`；
- 主站 API、SSE、静态工作台，以及独立的正文源；
- 远程 MCP 的传输、令牌校验与 OAuth 授权服务器；
- 实例开关、出站策略装配、健康探针与部署配置。

本包不承担：

- 邮件协议、存储、搜索、草稿、发件队列与工具实现（都在 `core/`）；
- 共享领域 RPC 命令的分发与参数定义（在 `host-rpc/`，本包不复制共享分支或 `Args` 结构）；
- 桌面专属 OS 能力（窗口外观、托盘、开机自启、原生选择器、更新器、本地 MCP Agent、原生日历等；前端通过 `frontend/src/lib/host/capabilities.ts` 门控，不在本包添加伪无操作桩）。

两个数据目录各有一个写入实例，服务器不与桌面共享 SQLite 或凭证。多租户是物理隔离：`/data/users/<UUID>/` 下的目录边界经过规范化和越界符号链接校验。

## 2. 模块

| 路径 | 职责 |
| --- | --- |
| `src/lib.rs` | 库目标入口，向集成测试暴露 `api::router`、`body_server::router`、状态与配置模块 |
| `src/main.rs` | 二进制入口：子命令（`serve`、`healthcheck`、`reset-local-admin`）、运行时与信号处理、监听器装配、有序关闭 |
| `src/config.rs` | 从环境变量构造 `ServerConfig`，失败即拒绝启动；`MAILX_*_FILE` 由 `env_loader` 展开 |
| `src/state.rs` | 进程内共享状态：配置、认证库（经 `run_auth` / `run_oauth_auth` 卸载到阻塞线程）、OIDC、租户管理器、MCP 会话与 OAuth 限流器 |
| `src/tenant_manager.rs` | 租户运行时的按需打开、并发去重、容量上限、空闲回收与关闭；SSE 广播通道 |
| `src/secret_store.rs` | 实现 core 的 `SecretStore`：`vault.enc`，按用户派生密钥的 XChaCha20-Poly1305，用户 ID 作为附加认证数据 |
| `src/auth/` | 实例认证库与身份：Argon2id、TOTP、恢复码、OIDC 登录与 Bearer 校验、会话 Cookie 与 CSRF |
| `src/auth/mcp_oauth.rs` | 内置 OAuth 2.1 授权服务器的状态机（客户端、授权码、令牌、刷新） |
| `src/api/mod.rs` | `/api/v1` 主路由、鉴权、SSE、上传与二进制响应、静态资源；REST 形状 JSON 路由经 `rpc_response` 复用 RPC 分发 |
| `src/api/rpc.rs` | 在 `RpcScope::Main` 下将共享领域命令委托给 `mailx-host-rpc`，仅保留 Web / 服务端专属端点（设备码 OAuth、正文令牌、远程 MCP 开关、页内写信、Web 验证码复制） |
| `src/body_server.rs` | 正文令牌库与正文源的 HTTP 处理：复用 `mailx_core::mail::BodySource` 提供内联资源、图片代理、外链确认 |
| `src/mcp_http.rs` | 远程 MCP 的 Streamable HTTP 传输、会话注册与工具调用，复用 `mailx_mcp_server::wire::to_tool` |
| `src/mcp_oauth_http.rs` | OAuth 发现、授权页、令牌、撤销、DCR 等 HTTP 端点 |

## 3. 运行时

启动顺序：校验配置与主密钥 → 打开认证库 → 构造租户管理器 → 绑定主监听器及按需启用的正文监听器 → 进入服务。任一环节失败即退出，不以降级配置继续运行。

请求路径：

- 工作台请求经主站会话 Cookie 解析出用户，再取该用户的租户运行时；业务命令统一走 `POST /api/v1/rpc/{command}`。
- 正文请求经短期正文令牌（绑定邮件、租户与签发会话）进入对应运行时，不使用会话 Cookie，并下发严格 CSP 与 `nosniff`。
- 远程 MCP 请求经实例令牌或 OAuth Bearer 解析出用户和授权范围，拒绝会话 Cookie。

租户按需打开，同一用户的并发首次访问只初始化一次；活跃运行时数量受 `MAILX_MAX_ACTIVE_USERS` 限制，空闲超过 `MAILX_IDLE_EVICT_SECS` 会被回收。收到 `SIGTERM` / `SIGINT` 后停止接收新连接、排空两个监听器，再依次关闭租户运行时。

实例级状态（限流器、MCP 会话、正文令牌、SSE 广播）都在进程内存中，因此当前只支持单实例部署；跨节点与共享存储的重新评估条件见 [ADR 0006](../docs/adr/0006-server-multi-client-backend.md)。

## 4. 磁盘布局

```text
/data/
  auth/
    mailx-auth.sqlite3        # 实例级：用户、身份、会话、MCP 令牌、OAuth 授权、审计
  users/<UUID>/
    mailx.sqlite3             # 租户邮件、草稿、队列与设置引用
    vault.enc                 # 租户凭证库，主密钥派生
    settings.json             # 应用偏好
    image-cache/              # 远程图片缓存
    ...                       # 附件与正文 blob，由 core 管理
```

`/data` 与主密钥必须一起备份、一起恢复；缺少主密钥时 `vault.enc` 按损坏处理并拒绝覆盖。容器以 UID/GID 10001 运行。

## 5. 配置

配置只来自环境变量，未知或非法值导致启动失败。密钥类变量支持 `MAILX_*_FILE` 从只读文件读取首行。

默认以单端口运行，可通过 `http://<服务器 IP>:8080` 访问。首次启动时，服务端会在数据目录中生成并保存主密钥，也可通过 `MAILX_MASTER_KEY` 或 `MAILX_MASTER_KEY_FILE` 提供。访问源、可信代理与独立正文源的配置见[自托管指南](../docs/guides/zh-CN/self-hosting.md)。

认证、MCP、内网出站与代理相关的变量较多，完整清单和默认值以[自托管指南](../docs/guides/zh-CN/self-hosting.md#环境变量)为准，不在本文件重复维护。默认关闭的开关（远程 MCP、DCR、全局内网出站、自定义代理）只能由实例管理员通过环境变量开启。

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

允许本地登录且实例中还没有任何用户时，可在工作台初始化页填写邮箱和密码。请在开放访问前完成注册。首个完成本地注册的用户会成为唯一的本地管理员并自动登录。默认启用 TOTP，扫码验证后保存 8 个一次性恢复码，也可明确选择跳过。多用户托管需要 OIDC。要加载真实前端，先 `bun run build`，再设置 `MAILX_STATIC_DIR=frontend/dist`；未设置时只有 API，没有静态工作台。

初始化和 OIDC 登录的会话有效期为 12 小时。本地登录默认 12 小时，可选择保持登录 30 天。会话保存在认证库中，重启服务后仍按原定时间到期。所有用户均可在「账户与安全」查看到期时间，本地账号还可退出其他会话。启用或关闭 TOTP 会撤销其他会话，并轮换当前会话的 Cookie 和 CSRF 令牌，保留原到期时间。详见[本地认证与会话接口](../docs/architecture/web-server.md#本地认证与会话接口)。

`healthcheck` 子命令向本机监听端口发起请求，供容器健康检查使用。`reset-local-admin` 可补建本地管理员，或将唯一管理员的登录邮箱改为 `--email` 指定的地址，重置密码和 TOTP，生成新恢复码并撤销该管理员的所有 Web 会话。如有多个本地管理员，命令会停止并提示核对。用法见 `mailx-server --help`。回退到要求 TOTP 的旧版前，请先在当前版本启用 TOTP。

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

现有自动测试分两层：`src/` 内的单元测试覆盖配置解析、凭证库、认证库、OAuth 状态机与租户管理器；`tests/http_boundaries.rs` 用真实的 `AppState` 和临时数据目录驱动 `api::router` 与 `body_server::router`，覆盖匿名访问被拒、写请求的会话绑定 CSRF 与 Origin 校验、租户之间设置与运行时不串数据、远程 MCP 在关闭时不挂载、正文源即失败也带隔离响应头，以及处理器不得直接阻塞调用 `state.auth` 的静态检查。认证与正文令牌的更多组合仍靠手工验证，结果写进 PR 描述。
