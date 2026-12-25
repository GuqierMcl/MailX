# 开发指南

本文说明开发环境、命令与模块边界。普通浏览器运行 `bun run dev` 时工作台使用合成 mock 数据，仅用于界面开发；真实邮件与凭证经 Tauri 宿主访问共享核心，数据保存在用户数据目录的 SQLite 与 blob 文件中，凭证由系统凭据库保存。能力范围见[产品说明](../product/README.md)与[路线图](../roadmap/README.md)，服务商兼容性及平台体验的实际证据见[验证指引](validation.md)。

## 1. 环境与目录

- 安装 Git 与通过 rustup 管理的 Rust。仓库 `rust-toolchain.toml` 指定工具链版本、rustfmt 和 Clippy，首次运行 Cargo 时 rustup 会按需安装。
- 安装 [Bun](https://bun.sh/)。根目录 `package.json` 记录当前包管理器版本，前端依赖统一从仓库根目录安装。
- 构建桌面端需对应平台的 [Tauri 前置依赖](https://v2.tauri.app/start/prerequisites/)：Windows 的 MSVC 构建工具与 WebView2、macOS 的 Xcode 工具链、Linux 的 WebKitGTK 等。
- 仅开发 `core/` 不需要 Tauri、WebView 或系统 GUI 依赖；桌面开发需要 Tauri 前置依赖。Tauri CLI 作为 `frontend/` 工作区的开发依赖安装，由根目录脚本统一调用。

仓库顶层目录：`core/` 是共享 Rust 核心，`host-rpc/` 是多宿主共用的宿主无关领域 RPC 分发层，`frontend/` 是 React + TypeScript + Vite + shadcn 前端工程，`desktop/` 是 Tauri 桌面宿主（已发布主力产品），`mcp-server/` 提供宿主内的本地 MCP 服务与共享工具描述符转换，`mcp-bridge/` 提供随应用打包的 stdio bridge，`server/` 是多用户自托管 Web 宿主与远程 MCP（测试 / 未发布，Tier 2），`mobile-ffi/` 是移动端 C-ABI 桥接（测试 / 未发布，Tier 2）。根目录 `package.json` 是命令入口和工作区版本入口，`bun run version:check` 校验根目录、`frontend/package.json` 与 Cargo workspace 的版本一致。

根 Cargo workspace 包含 `core/`、`host-rpc/`、`desktop/`、`mcp-server/`、`mcp-bridge/`、`server/` 和 `mobile-ffi/`；前端工作区位于 `frontend/`，公共 Rust 包元数据与依赖版本在根 `Cargo.toml` 管理，`Cargo.lock` 跟踪 Rust 解析结果，`bun.lock` 跟踪前端解析结果。Cargo 包暂不发布到 crates.io；当前版本以根 `package.json` 为入口，并经 `version:check` 核对各包和 Cargo.lock。已发布版本以 GitHub Releases 为准。

## 2. 已有开发命令

以下命令均在仓库根目录执行：

```sh
# 安装前端依赖；按根目录 bun.lock 复现版本
bun install --frozen-lockfile

# 前端开发服务器
bun run dev

# 前端 + Tauri 桌面开发环境（Bun shorthand）
bun tauri dev

# 使用独立开发配置（数据、凭据、identifier 均与已安装版分开）；首次可加 -- --copy-installed 复制已安装版数据
bun run desktop:dev:isolated

# 前端静态资源构建
bun run build

# 本机构建未签名的桌面安装包；未持有更新签名私钥时关闭更新包生成
# 各平台只构建自己支持的格式，对外发布由发版工作流产出，见 release.md
bun run tauri build --config '{"bundle":{"createUpdaterArtifacts":false}}'

# 版本入口校验：根 package.json、frontend/package.json、Cargo workspace、Cargo.lock
bun run version:check

# 版本进位 / 直接设置（只改文件）、发版脚本测试、预览发布说明；流程见 release.md
bun run version:bump pre --dry-run
bun run version:set 0.2.0-alpha.1 --dry-run
bun run version:test
bun run release:notes

# 独立检查核心，不构建桌面 GUI
cargo check -p mailx-core --locked

# Rust 检查
bun run rust:check
bun run rust:fmt
bun run rust:clippy
bun run rust:test
# 与 CI 相同的方式运行测试并列出慢测试，需先安装 cargo-nextest
bun run rust:test:ci

# 服务器包（测试 / 未发布，Tier 2）：不依赖 Tauri、WebView 或 frontend/dist
bun run server:check
bun run server:test
# 本地启动；数据目录与主密钥由环境变量给出，见 server/README.md
bun run server:run
# 构建容器镜像（等价于 docker build -t mailx-server:local .）
bun run server:image

# 前端检查
bun run typecheck
bun run lint

# 中英文资源检查：逻辑消息、复数、插值参数及 Rust 共享子集
bun run i18n:check

# 一次执行版本、资源、生成类型漂移、前端类型 / lint / 测试 / build 和 Rust check
bun run check

# 前端账号组件与客户端测试
bun run frontend:test

# 核心账号及存储测试
cargo test -p mailx-core --locked

# 本地验证码识别探测（合成邮件，无账号与网络访问）
bun run otp:probe --eml tests/fixtures/verification-code/sample.eml

# 生成 Rust DTO 对应的 TypeScript，并检查提交产物漂移
bun run types:generate
bun run types:check

# 变更检查
git diff --check
```

展示用的虚构数据集（`frontend/src/lib/mock-showcase.ts`）供截图使用，默认数据集不受影响。普通浏览器运行 `bun run dev` 时在地址后加 `?seed=showcase`；桌面开发版的数据来自真实核心，需要毛玻璃等原生窗口效果时，用 `VITE_MAILX_SEED=showcase bun run desktop:dev:isolated` 启动，才会改用同一份 mock 后端（只影响开发构建，生产构建不读这个变量，`bun run tauri build` 也不会设置它）。数据集里的人物、机构与域名均为虚构：非服务商地址只用 `example.*` 保留域名，Gmail、Outlook、iCloud、QQ、163 等服务商地址统一使用 `alex.morgan.demo` 这类 demo 用户名，避免撞上真实邮箱。

`bun run dev`（也可写作 `bun dev`）只启动 Vite；`bun tauri dev`（等价于 `bun run tauri dev`）由根脚本调用 Tauri CLI，并通过 `desktop/tauri.conf.json` 启动 Vite 和桌面宿主。`bun run build` 只生成 `frontend/dist`；`bun tauri build` 会先构建该目录，再编译桌面 release 二进制。由于 Tauri 在编译时检查 `frontendDist`，单独执行 `cargo check --workspace` 前也需要先执行 `bun run build`，并先执行 `bun run mcp:sidecar -- --placeholder` 放好 MCP bridge 占位文件（`desktop/binaries/`，Tauri 编译时要求其存在）；`bun run check` 包含前端构建和 Rust 检查，`bun run rust:*` 中的 check / clippy / test 只自动准备 bridge 占位文件。`bun tauri dev` / `bun tauri build` 会先通过 `scripts/mcp-sidecar.mjs` 构建并放置真实的 bridge。当前 `bundle.active=true`，本机安装包输出到 `target/release/bundle/`；默认还会生成更新包，缺少更新签名私钥时构建会失败，本地使用上方关闭 `createUpdaterArtifacts` 的命令。对外安装包由 `.github/workflows/release.yml` 在推送版本标签后构建：macOS 安装包使用 Developer ID 签名并公证，Windows 与 Linux 尚未做操作系统代码签名，各平台更新包均已签名，流程见[发版流程](release.md)。

当前桌面前端先通过 `MailxClient → app_get_startup_status` 等启动 IPC 等待宿主 Ready，再进入账号导航和邮件工作台；应用偏好可在核心启动失败时单独读取。账号配置经 `accounts_* IPC → AccountService` 完成读写，保存配置本身不访问邮箱服务器，连接测试与同步另行触发。普通浏览器的 `bun run dev` 使用合成 mock，语言等预览设置可保存在浏览器，但没有系统凭据及真实核心能力；生产构建在普通浏览器打开时会显示需要桌面应用。两者均不是桌面已保存配置的替代后端。

桌面数据目录是以产品名命名的 `MailX`（Tauri `app_data_dir()` 的同级，不含 identifier；macOS 为 `~/Library/Application Support/MailX`），包含 `mailx.sqlite3`、`mailx.lock` 与应用偏好 `settings.json`，不写入仓库或当前工作目录；系统凭据 service 固定为 `MailX`。应用标识（`com.mailxapp.desktop`）仍决定 Tauri 的 WebView 存储、缓存和窗口位置文件的位置，这些可重建。`bun run tauri dev` 与已安装版共用同一数据目录、凭据和 identifier：已安装版运行时，单实例插件（按 identifier 识别）会让开发版把已安装版的窗口调到前台后直接退出；不运行已安装版时，开发版会读写真实数据，较新的迁移还会升级数据库，使旧版本无法打开。日常开发建议用 `bun run desktop:dev:isolated`：它把 `MAILX_DATA_DIR` 设为与 `MailX` 同级的 `MailX-dev`（已设置 `MAILX_DATA_DIR` 时用该值），凭据 service 随之变为 `MailX.MailX-dev`，并以 `--config` 把 identifier 覆盖为 `com.mailxapp.desktop.dev`，因此单实例锁、WebView 存储和窗口位置也与已安装版分开，两者可以同时运行；只改其中一项不足以隔离（数据目录按产品名定位，与 identifier 无关）。首次使用可加 `-- --copy-installed` 复制已安装版的数据：数据库用 `VACUUM INTO` 取一份一致快照（已安装版运行时也可以），另复制 `settings.json`、`blobs/` 与 `image-cache/`，不复制锁文件、MCP 端点与窗口状态；目标目录非空时拒绝，需加 `--replace` 才会清空重建，`--copy-only` 只复制不启动。密码与密钥保存在系统凭据库，不会被复制，需在开发配置里重新输入或重新登录。复制出的账号连的仍是真实邮箱：在开发版里标记、删除或发信同样作用于服务器。需要隔离的临时配置（冒烟测试、试验）时设置环境变量 `MAILX_DATA_DIR` 为一个绝对路径：数据改放该目录，凭据 service 同时改为 `MailX.<目录名>`，不会读到或覆盖正式密码。测试通过宿主/核心显式注入隔离临时目录；不要用真实邮箱或秘密做公开测试样本。

正常 Tauri 开发和构建使用 `frontend/dist`，不再在 `desktop/` 内维护另一份前端资源。Tauri 生成的 schema 与命令权限文件忽略提交，由 `build.rs` 重新生成。`git diff --check` 不覆盖未跟踪文件，新文件需额外检查。

### macOS 开发签名与钥匙串授权

`bun run tauri dev`、`bun run desktop:dev` 和 `bun run desktop:dev:isolated` 在 macOS 上自动使用固定的本机开发签名身份。首次启动时，`scripts/macos-dev-signing.mjs` 生成自签名代码签名证书和独立的签名钥匙串，保存在 `~/Library/Application Support/MailX/development-signing`；以后在不同工作树和清理构建目录后继续复用。无需 Developer ID，签名私钥不进入仓库。

`scripts/tauri.mjs` 通过 Cargo runner 在每次 debug 构建完成后签名、验证，再启动桌面程序，包括 Tauri watch 自动重编译后的启动。runner 的 shell 脚本签名后用 `exec` 替换为应用，使 Tauri 在重编译和退出时能直接管理应用进程。代码身份要求同时绑定 `com.mailxapp.desktop.dev` 和固定证书指纹，因此二进制内容变化后仍具有相同的钥匙串访问身份。首次使用已有 vault 时可能需要授权一次；钥匙串已解锁且授权已保存、签名证书不变时，后续重新构建可以继续使用这份授权。该身份仅用于开发代码签名，不会改变 Tauri 的应用 identifier、数据目录或凭证 service；日常开发和智能体调试仍建议通过 `bun run desktop:dev:isolated` 启动。

macOS 的启动入口转发 `SIGINT` / `SIGTERM` 到独立的子进程组；直接启动和隔离入口均支持智能体在没有终端时停止整个开发会话，包含桌面应用、Cargo 和 Vite。

独立签名钥匙串只保存开发签名身份，邮件密码与密钥仍由现有系统 `SecretStore` 管理。证书、钥匙串或配置缺失、损坏、过期时，脚本会报错并保留现有身份，不会自动重新生成；显式更换开发身份后，需要重新授权已有凭证。不要把该目录作为可随意删除的构建缓存。

开发签名流程只接受 debug 桌面程序，拒绝 `tauri dev --release` 和自定义 runner；release 构建使用 `bun run tauri build`。直接 `cargo run` 或绕过仓库脚本启动不会自动执行开发签名。Windows、Linux 和正式发布签名流程保持原有行为。

默认脚本测试不操作系统钥匙串。macOS 上可显式运行合成凭证测试：

```sh
MAILX_TEST_MACOS_KEYCHAIN=1 bun test ./scripts/macos-dev-signing.test.mjs
```

该测试使用临时签名身份与合成凭证，检查不同构建保持相同代码身份且无需交互读取钥匙串，并清理临时钥匙串。实际执行结果与桌面验证范围见[验证指引](validation.md)；设计细节见[系统凭据库](../architecture/secret-vault.md#8-macos-开发构建的稳定代码身份)。

### 中英文文本维护

共享译文放在根目录 `locales/{zh-CN,en}/`，前端通过 `i18next + react-i18next` 使用，Rust 编译时嵌入通知与引用模板子集。新增界面文案、Tooltip、读屏标签或错误映射时，同步补齐两种语言；模块配置保存语义 key，React 组件订阅语言变化，避免将译文冻结在模块初始化时。运行 `bun run i18n:check`、类型检查及受影响的行为测试；新增设置 DTO 还需生成并检查类型漂移。根 `check` 与前端 CI 已包含资源门禁。

设置、跨窗口同步和引用模板的改动须同步[应用 API](../contracts/app-api.md)、[桌面与 Web](../architecture/desktop-web.md)及[验证指引](validation.md)；详细规则见[中英文文本适配](../architecture/internationalization.md)。本版只适配文本，不重构日期 / 时间、数字、文件大小、列表连接或排序。浏览器 mock 适合检查文案与基本交互，不能据此宣称真实 Tauri 多窗口、系统通知或三平台验收通过。

## 3. 包边界

MailX 自有 Logo 的唯一设计源文件为 `branding/logo.svg`。更新后执行 `bun run icons:generate`，会同步品牌素材、桌面图标和网页图标；`bun run icons:check` 验证派生资源与源稿一致。这套工具仅适用于 MailX 自有品牌，在其设计资源变更时运行，无需加入每次应用构建。详见[品牌资源说明](../../branding/README.md)。

- **core**：账号、认证与路由配置、SQLite / blob 存储、IMAP 同步与正文缓存、全文搜索、草稿与附件、发件队列、删除 / 本机归档及共享工具服务。可直接依赖协议和数据库库，不依赖 Tauri、Axum 或 UI。
- **host-rpc**：多宿主共用的宿主无关领域 RPC 分发与参数契约，由 `desktop`、`server`、`mobile-ffi` 共用并与 `frontend/src/lib/core-rpc-client.ts` 对齐。
- **desktop**：Tauri 生命周期、窗口、受限 IPC、用户数据目录和系统凭据库装配，以及后台同步、发送、通知、更新器、自动启动与本地 MCP 生命周期。IPC 负责适配核心调用，不承载邮件业务。
- **frontend**：React + TypeScript + Vite + shadcn（Mira preset）；账号业务界面由 shadcn 组件组成，缺少组件时按现有配置安装。MailxClient 隔离传输，Rust DTO 生成 TypeScript，表单状态与应用契约分别维护。
- **mcp-server**：本地 IPC 监听、握手认证和 MCP 工具适配（含共享 `wire::to_tool` 转换），调用共享核心工具服务；由宿主授予动作和账号范围。
- **mcp-bridge**：连接外部客户端 stdio 与运行中 MailX 的本地 IPC，随桌面包以 `mailx-mcp` 发布；不直接访问邮件数据库或凭证。
- **server**：个人自托管 Web 宿主（测试 / 未发布，Tier 2）。支持本地密码登录（可选 TOTP）、可选 OIDC 统一登录、主站 API / SSE、独立正文源、远程 MCP（内置 OAuth 与外部 OIDC）；共享领域命令经 `host-rpc` 透传，复用 `core` 的邮件与工具能力。当前代码仍存留过渡期多用户与租户运行时回收，计划在正式发布前移除多租户 `TenantManager` 并将 OIDC 收敛为单用户外部身份绑定、常驻唯一 `MailxCore`（不再扩展多用户或多租户管理能力）。见 [`server/README.md`](../../server/README.md)。
- **mobile-ffi**：移动端 C-ABI 桥接（测试 / 未发布，Tier 2），经 `host-rpc` 复用共享领域命令。

不预建空 trait、Repository 层或每种技术的独立 crate。需要多个实现、平台适配或故障注入时再引入明确接口。

## 4. 开发与发布协作

1. 按[发布前检查](release.md#发布前检查)整理文档、升级说明和候选安装包验收；版本号通过版本脚本统一修改。
2. 按[验证指引](validation.md)中的检查方法与缺口安排回归和手测，明确平台、客户端、服务商及路由组合；不能用自动回归替代平台体验结论。
3. 后续能力与优先级依照[路线图](../roadmap/README.md)推进；落地后同步产品范围、接口与相关架构文档。

## 5. 增加邮箱预设

候选格式包含 providerId、匹配域名、IMAP / SMTP 主机端口、TLS 模式、认证方法、用户名模板、开通说明、官方来源、核验日期和已验证能力。没有来源或测试证据时标记 experimental。

服务商图标使用可验证的官方原件并随前端本地打包，PNG 可直接使用，不要求转为 SVG；禁止自行描摹、重画或改动品牌元素，没有合适官方素材时使用通用图标配名称。新增或替换图标时，按[服务商图标维护规范](../../frontend/src/assets/providers/README.md)同步记录来源、尺寸、哈希，并验证小尺寸下的浅深主题显示。

读取可信内置预设后允许用户查看、修改并测试，不能仅凭邮箱域名自动连接任意远程发现结果。测试覆盖收信与发信两个方向、失败提示和网络路由。连接配置、OAuth 注册信息和账号授权在不同层管理，真实凭证不得放进资源文件。

详细验收方法见[验证指引](validation.md)，任务依赖见[路线图](../roadmap/README.md)。设计、命名和选型均可根据后续验证继续调整。
