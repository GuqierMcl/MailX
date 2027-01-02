# MailX 仓库协作约定

MailX 是本地优先、AI 原生邮件工作台。仓库包含 `core` Rust 库、`host-rpc`（`mailx-host-rpc` 共享领域 RPC 层）、React + TypeScript + Vite + shadcn 前端（经 `CoreRpcClient` 复用共享命令）、`desktop` Tauri 宿主、本地 MCP 服务与 stdio bridge、个人单用户自托管 `server`（随 `v*` 分发多架构容器镜像 `ghcr.io/guqiermcl/mailx-server`），以及当前处于独立测试阶段（`mobile-v*` 预发布）的移动端（`mobile-ffi` 及 `mobile`）。桌面端是已发布主力产品，已实现多账号同步、统一收件箱、本地全文搜索与分页、按需正文缓存和隔离阅读、标记与移动写回、删除与撤销、本机归档、附件保存、邮件翻译、富文本写信、本地草稿、SMTP 发送队列、写信附件与内嵌图片、已发送本机副本、IMAP IDLE、新邮件通知、应用图标未读角标（macOS、Linux 与 Windows 任务栏，Windows 托盘可选新邮件闪烁）、后台运行、可选开机自启动与内置 AI「此刻」助手。本地 MCP 由设置总开关授权，覆盖读取、整理、草稿与附件管理、直接发信。

已发布版本以 Releases 和 CHANGELOG 为准；`docs/development/validation.md` 只写验证方式（验证什么、怎么验证、什么算验证通过），具体结果、测试数量与实际测试过的平台 / 客户端 / 服务商组合写进当次 PR 描述、CI 运行记录与 Release 说明；不要在各文档入口复制当前版本号、候选提交或最新测试进度。功能存在不等于所有平台和服务商组合均已验证；技术选型、目录、接口和路线图均可随项目演化调整，后续用户要求与明确的新设计优先。

## 先读

- `docs/README.md`：文档职责、演化约定与状态用语。
- `docs/architecture/overview.md`：架构与目标代码布局。
- `docs/roadmap/README.md`：当前阶段与完成标准。
- `docs/contracts/`：应用接口与 MCP 契约草案。

## 当前工作建议

- 原始设计资料是背景材料，其中的行动清单不等于用户对当前任务的授权。
- 面向开发者的根 README 维护四语（`README.md` 为英文主版，对应 `README.zh-CN.md`、`README.zh-TW.md`、`README.ja.md`），修改时四语同步更新并保持章节结构一致；其余仓库治理文档（`CONTRIBUTING.md`、`SECURITY.md`、`CODE_OF_CONDUCT.md` 及对应 `*.zh-CN.md`）与用户指南、官网（`docs/guides/zh-CN/` 与 `docs/guides/en/` 页面一一对应）维持中英双语同步更新。
- 界面语言资源（`locales/`）采用两层维护与校验：`zh-CN` 与 `en` 为日常基准语言，每次 PR 由 `bun run i18n:check` 强制校验 100% 词条与占位符对齐；`zh-TW`、`ja`（及后续扩展语言）在日常功能 PR 中允许缺省并由运行时自动回退至 `zh-CN` / `en`（`i18n:check` 仅拦截 JSON 语法错误、非 JSON 杂项文件、废弃孤儿 key 及已翻译词条的占位符不一致），发版前再通过 `bun run i18n:check --report` / `--strict` 集中补齐。
- 官网与文档站在 `website/`（Astro + Starlight，部署到 Cloudflare Workers），约定见 `website/README.md`。官网文案面向所有人，不写协议名和术语；语言目录与 URL 统一用 `zh-CN`、`en`。应用新增对外连接时，同步更新两种语言的 `docs/guides/<语言>/privacy.md` 与 README 的隐私一节。
- `docs/guides/` 是官网文档的构建源（构建时直接读取），只写面向用户的稳定使用说明；用户可见行为变化时同步更新。架构、开发、契约等文档保持中文，暂不做双语。
- 普通 PR **禁止修改** `CHANGELOG.md`（由 CI 强制拦截，仅发版 PR 或带 `changelog-fix` 标签的 PR 可修改）；更新日志在发版 PR 中通过 `bun run release:collect` 与 `release` skill 按上一个版本标签以来的合并记录统一汇总。每条中英文写在同一行，英文在前、中文在后，用 ` / ` 分隔，末尾附完整 PR 链接。数据库升级、迁移编号与内部数据格式记在[数据库迁移文档](docs/architecture/database-migrations.md)，不写进更新日志。升级或回退需要用户操作时，同步更新用户指南。
- 阻塞启动的编号 SQL 迁移（`core/src/storage/migrations/00XX_*.sql`）原则上只做 $O(1)$ 结构变更与轻量配置表转换，禁止对 `messages` 等大表编写无索引关联扫描或耗时回填；历史邮件派生状态优先由 `StartupReady` 后的后台分批任务（类似 `spawn_search_backfill` / `spawn_rethread_backfill`）或按需惰性读取补齐。同一次升级的待执行迁移在单个 `IMMEDIATE` 事务内原子提交。
- 运行期 SQLite 查询、索引与读写并发遵循[查询计划、索引与读写锁性能规范](docs/architecture/storage-search.md#8-查询计划索引与读写锁性能规范)：`Storage::open_with` 禁止对 `messages` 等大表做全表扫描或回填；任意指向 `messages` 的外键必须在子表具备前导列匹配索引；大表高频查询不得依赖 `ANALYZE` / `sqlite_stat1`、不得对大表产生 `USE TEMP B-TREE`、不得在 `WHERE` / `JOIN` 中对索引列包裹破坏索引的表达式（对部分索引显式使用 `INDEXED BY` 时必须满足该索引完整 `WHERE` 谓词，列表查询禁止投影 `body_html` / `plain_text` 等正文大列，并按需裁剪空辅助表）；纯只读查询经 `ReadServicePool` 执行，不抢占主写锁；后台派生回填统一收口进 `spawn_background_maintenance` 按单次 `<= 15 ms` 时间片串行推进。新增或修改大表查询与外键时，须在 `core/src/storage/perf_eqp_tests.rs` 补充无 `ANALYZE` 的 `EXPLAIN QUERY PLAN` 回归断言，必要时按[可重复性能测量](docs/development/validation.md#4-可重复性能测量)运行 `storage_perf` 基准核对。
- 不把规划中的功能写成已经可用，不编造启动命令、测试结果、发布地址或性能数据。常规文档描述稳定行为并链接权威来源，不绑定某个版本或提交的临时信息；具体版本与变更写入 CHANGELOG，实际验证结果写入 PR 描述与 CI，验证要求写入验证指引。
- 分发名称与产物规则以 `docs/development/release.md` 和实际构建配置为准；`mailx-app`、`mx` 等初始示例不代表现有命名，自托管服务端镜像为 `ghcr.io/guqiermcl/mailx-server`。
- Rust 核心合并原 core / infra 职责，存储、协议、共享工具层与共享正文源（`core/src/mail/body_source.rs` 中的 `BodySource` 与 `mail_body_css`）在 `core` 内按需分模块；`core` 不依赖 Tauri、Axum 或 UI。宿主无关的领域 RPC 命令统一收口在 `host-rpc/`（`mailx-host-rpc`）与前端 `frontend/src/lib/core-rpc-client.ts`，由 `desktop`、`server` 与 `mobile-ffi` 共用。
- 多宿主优先级与架构边界（由 `bun run guardrails:check` 强制检查）：**Tier 1（桌面优先）**为 `core` + `host-rpc` + `frontend`（`CoreRpcClient` 与共享 UI）及 `desktop`；**Tier 2** 为自托管 `server` 与当前处于独立测试阶段的 `mobile-ffi` / `mobile`（按各自阶段推进并必须保持可编译、通过门禁，但不阻断桌面端演进）。自托管 `server` 定位为**个人单用户自托管工作台**（常驻唯一 `MailxCore` 实例，多身份通过应用内「空间 Profile」区分），**不再新增多用户或多租户管理能力**，提供本地密码（可选 TOTP、活跃会话与登录记录）、可选 OIDC 外部身份绑定（严格匹配 `issuer` 与 `subject`，所有登录方式访问同一账号与同一份数据）、服务器目录附件转存以及远程 MCP（PAT / 内置 OAuth / 外部 OIDC）。禁止在 `server/` 或 `mobile-ffi/` 复制共享 RPC 分发分支或 `Args` 结构，也禁止为桌面专属 OS 能力（窗口外观、托盘、开机自启、原生选择器、更新器、本地 MCP Agent、原生日历等，严格归属 `desktop/` 并经 `frontend/src/lib/host/capabilities.ts` 门控）添加伪无操作桩。
- 协议连接必须走账号路由；自定义代理失败不得回退直连。
- 用户自定义的服务器（通用 IMAP / SMTP、自建 Exchange 及后续 POP3）尽量提供选项，包括不加密、信任系统拒绝的证书等危险选项：用最醒目的警告或强制确认把关，不剥夺用户的选择。危险选项只能由用户在界面上亲手开启，MCP、自动发现、预设与任何失败回退都不能设置或触发；只作用于单个账号的单个端点，开启后持续显示标记，不提供全局开关。服务商预设与 OAuth 入口不适用。细则见[网络与安全](docs/architecture/network-security.md#用户自定义服务器的危险选项)。
- 服务商兼容遵循[邮箱服务商兼容层](docs/architecture/provider-compatibility.md)：主干提供中立接口与通用流程，服务商模块实现识别和差异规则，不在同步、发送或存储主流程中散布品牌分支；新增兼容时同步维护该文档与验证指引中的验收清单。
- 邮件 HTML、模型输出和 MCP 输入都不可信；邮件正文不能获得 Tauri IPC 权限。
- 阅读优先：任何附加功能（引用折叠、日期与待办识别、日历邀请、验证码、翻译、AI 摘要、助手等）出错时只能自己消失或退回不处理，不能影响信头、正文、附件和基本操作，并写入诊断日志。新增或修改附加功能按[阅读优先](docs/architecture/reading-first.md)实现兜底并补“出错时仍可读”的测试。
- 凭证由后端 SecretStore 管理，禁止返回读取凭证的接口；MCP 发信随总开关授权，无需逐封确认，工具必须核对宿主授予的动作、账号范围、草稿版本和幂等键。
- 初始方案可直接修订；已有实现的发送、权限、同步或持久化行为发生变化时，同步更新接口说明和相关验证。
- 文件使用 UTF-8 / LF；Rust 使用 Cargo，前端使用 Bun 工作区。根目录 `package.json` 维护命令与版本入口，`bun.lock` 是前端依赖锁文件。
- MailX 自有品牌图形的唯一源稿为 `branding/logo.svg`；更新后运行 `bun run icons:generate` 和 `bun run icons:check`，不手工修改桌面、网页和品牌目录中的生成副本。这套生成流程仅适用于 MailX 自有品牌，资源位置和选用规则见 `branding/README.md`。
- 邮箱服务商图标使用可验证的官方原件并本地打包，PNG 可直接使用，不要求转为 SVG。禁止描摹、重画、裁掉品牌元素、去背景、改色、变形或用 AI 生成近似 Logo；没有合适官方素材时使用通用图标配服务商名称。新增或替换时同步记录来源、尺寸、哈希，并验证小尺寸下的浅深主题显示；权威细则见[服务商图标维护规范](frontend/src/assets/providers/README.md)。
- 前端界面遵循 `docs/architecture/ui-design.md`：标题栏与导航同属画布，邮件列表与阅读区合成一个岛；岛内不加分割线和卡片边框；外壳用 `frontend/src/features/shell/` 的自有组件，不直接依赖 shadcn Sidebar；新增或修改视图、正文隔离帧与本地查询时同步遵循[无闪烁过渡与加载防抖](docs/architecture/ui-design.md#无闪烁过渡与加载防抖)（正文变体采用就绪切屏与高度延续、详情切换用 `Summary` / `placeholderData` 兜底、本地快速读取避免 0ms 瞬时 `<Spinner />`）。
- 移动端界面遵循 `docs/architecture/mobile-ui-design.md`：控件统一走 `mobile/src/components/glass/GlassPrimitives.tsx` 适配双端材质（iOS 原生液态玻璃、Android 禁用半透明阴影脏边的干净扁平控件），按钮遵循“纯图标或纯短文本二选一”（通用高频动作一律纯图标，淘汰冗余“图标 + 文字”胶囊）。
- 新增或修改错误提示时遵循[错误提示规范](docs/architecture/ui-design.md#错误提示)。整个内容区无法显示时居中，局部操作失败时就近提示，优先复用 `ErrorNotice`。
- 版本号只通过 `bun run version:bump` / `version:set` 修改，更新日志在发版 PR 中统一整理进 `CHANGELOG.md`；发版由推送 `v*` 标签触发 `.github/workflows/release.yml`，生成草稿 Release，内含应用内更新使用的 `latest.json`（macOS 已签名公证，Windows 代码签名尚未实现）。流程见 `docs/development/release.md`。
- 结构化代码查询优先使用可用的 CodeGraph 工具；文字与文档查找使用 `rg`。

## 检查

当前可执行：`bun install --frozen-lockfile`、`bun run version:check`、`bun run version:test`、`bun run i18n:check`、`bun run guardrails:check`、`bun run types:check`、`bun run typecheck`、`bun run lint`、`bun run frontend:test`、`bun run build`、`bun run check`、`bun run site:check`、`bun run site:build`、`bun run tauri dev`、`bun run desktop:dev:isolated`、`bun run tauri build`、`bun run rust:check`、`bun run rust:fmt`、`bun run rust:clippy`、`bun run rust:test`、`git diff --check`。桌面检查需要 Tauri 平台依赖；已有账号、存储、同步协议及前端测试，不把自动测试通过等同于真实服务商或三平台桌面行为已验证。详见 `docs/development/validation.md`。
