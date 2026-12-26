# 移动端宿主（iOS 与 Android）

状态：**MVP / 第一期推进中（未发布 / 测试中：`mobile-ffi/` 与 `mobile/` 已落地 iOS 与 Android 双端 MVP 桥接）**。本文定义 MailX 移动端（iOS / Android）的宿主边界、跨语言通信通道、邮件正文隔离、平台凭据与 TLS 策略，以及移动操作系统下的生命周期管理。

## 1. 目标与总体分层

移动端与桌面端、Web 宿主共用同一个宿主无关的 Rust 核心 `core/`（`MailxCore`）以及共享领域 RPC 层 `host-rpc/`（`mailx-host-rpc`），全仓维持 **Rust + TypeScript** 双语言栈，不在前端重写邮件协议、存储、搜索、净化或 AI 运行时逻辑。

Monorepo 中的移动端工程边界分为两块职责单一的目录：

- `mobile-ffi/`（已入仓，未发布 / 测试中）：极薄的 Rust C-ABI 桥接 crate（产出 iOS `.a` 静态库与 Android `.so` 动态库），依赖 `mailx-host-rpc` 与 `mailx-core`。所有宿主无关的领域命令直接委托给 `mailx-host-rpc`，沿用与桌面端一致的规范命令名与 JSON 参数契约；`mobile-ffi/` 只承载移动端宿主初始化、事件回调转发、`MobileBodyProtocol` 正文二进制协议读取、宿主状态 / 活跃度切换、验证码复制与平台 `SecretStore` 回调，不复制共享 `Args` 结构，也不为桌面专属系统命令添加伪桩。
- `mobile/`（MVP / 第一期，未发布 / 测试中）：基于 Expo（React Native 新架构 + TypeScript）的移动端工作台，内含本地原生模块 `modules/mailx-core-bridge`（已实现 iOS Swift 桥接与 Liquid Glass UI，以及 Android Kotlin 桥接、Android Keystore、隔离 `WebView` 受控拦截、`FileProvider` 与自研拟态控件回退）。
- 共享资产复用：跨边界数据结构统一消费 `mailx-core` 经 `ts-rs` 导出的权威 TypeScript DTO（由 `scripts/generate-types.mjs` 生成与校验），共享领域 RPC 入口直接复用 `frontend/src/lib/core-rpc-client.ts` 的 `createCoreRpcMethods`，界面文本与错误文案直接复用根目录 `locales/{zh-CN,en}/` 并纳入 `scripts/check-i18n.mjs` 门禁。

```text
Mobile UI（MVP / 第一期：Expo Router 原生导航栈 + FlashList + Reanimated + TanStack Query + i18next）
    └── Mobile Client（通过 core-rpc-client.ts 的 createCoreRpcMethods 沿用桌面规范命令名，外加移动宿主专属命令与 CoreEvent 订阅）
         └── 本地 Expo Module（modules/mailx-core-bridge；iOS Swift / Android Kotlin，无手写 C++ JSI 绑定层）
              ├── 控制与事件：C-ABI JSON 命令 + 异步事件回调
              ├── 凭据回调：iOS Keychain / Android Keystore ──→ SecretStore
              └── 正文隔离：原生受限 WebView 拦截正文源 ─→ mailx_body_fetch（复用 core::mail::BodySource）
                   │
                   ▼
             mobile-ffi ──→ mailx-host-rpc ──→ mailx-core（SQLite + BlobStore + 账号级路由 + 邮件协议 + 内置 AI）
```

### 与自托管 Server 的演进关系（账号级混排方向）

移动端前端**不预建**“本地客户端 vs 远程 HTTP 客户端”的双数据源抽象，UI 层始终只查询本机 `MailxCore`。

后续对接自托管 [Web 服务器宿主](web-server.md)时，沿用[本地优先邮件数据模型](local-first-mail-model.md)中的 `MailBackend` 与 `BackendCapabilities` 体系，在 `core` 内将自托管服务端扩展为一种账号后端类型：直连账号经 IMAP / POP3 / EWS 同步，服务端账号经 HTTPS / SSE 与自托管实例同步，两者的数据统一落入手机本机 SQLite 与 `BlobStore`。统一收件箱游标分页、FTS5 全文检索、离线可用性推导（`OfflineState`）、邮件整理队列及内置 AI 工具层均在 Rust 存储层自然混排，移动端界面仅依据账号的 `BackendCapabilities` 裁剪可见操作。

## 2. 跨语言桥接与三条隔离通道

为避免 React Native 升级时常见的 C++ JSI / TurboModule ABI 脆弱性，移动端不采用逐函数 C++ 绑定生成器，而是复用 MailX 成熟的粗粒度命令与事件模型，将跨原生边界收敛为三条通道：

1. **控制与元数据通道（JSON over C-ABI）**
   - 仅导出极少量 C 函数（初始化、命令调用、字符串释放等），所有异常在 FFI 边界通过 `catch_unwind` 拦截并转为结构化错误，禁止 Rust panic 跨越 C-ABI 进入 Swift / JNI。
   - 初始化接口对同一规范化数据目录保持幂等重入，避免开发期前端热重载或原生视图重建触发 `mailx.lock` 的 `AlreadyOpen` 冲突；切换不同数据目录时先释放旧实例以有序排空后台任务并解除文件锁。
   - 业务命令统一经 `mailx-host-rpc` 分发，直接沿用桌面端规范 wire 契约（同一命令名、JSON `Args` 形状与 `ApiResult<T>` JSON 信封），不再为移动端维护改名命令或重复的 `Args` 结构体，也禁止为桌面专属 OS 命令添加伪无操作桩（由 `bun run guardrails:check` 强制校验）。具体而言，`mobile-ffi` 经 `mailx-host-rpc` 统一采用桌面端的复数与包裹式规范命令名及参数形状（例如 `emails_archive`、带 `{ "request": ... }` 的 `settings_update` 等），不再保留早期独立的 `settings_patch` 或单数 `email_*` 变体。信封仅承载轻量元数据（账号、文件夹、邮件摘要分页、设置快照、整理指令、草稿元数据与 AI 运行控制）。`mobile-ffi` 在进入耗时存储或异步网络操作前，仅持短锁克隆 `MailxCore` 与运行时句柄并立即释放全局互斥锁，防止并发请求与正文资源读取互相阻塞。

2. **单向事件流通道（C Callback → Native EventEmitter）**
   - `mobile-ffi` 实现 `mailx_core::EventSink`，将 `CoreEvent`（同步状态推进、列表预览到达、标记与删除写回结果、新邮件到达、发件箱状态变更、内置助手流式输出）序列化后经无捕获 C 函数指针回调至 Swift / Kotlin，再通过 Expo Module 事件发射器推送至 TypeScript。
   - 回调调用前先在锁外复制函数指针，避免回调重入死锁。事件延续核心“仅作刷新提示、不作唯一真源”的契约，前端丢失任意事件后均可通过重新查询或读取运行快照恢复一致状态。

3. **二进制与不可信内容通道（脱离 JSON IPC）**
   - **邮件正文与内联/远程图片**：通过专用的二进制 C-ABI 接口 `mailx_body_fetch` 直接向原生 WebView 协议拦截器返回状态码、MIME 类型、CSP 响应头与原始字节切片，用毕由宿主显式调用配对释放函数回收；HTML 文档与图片字节绝不经过 JSON 序列化或进入应用 JS 线程。
   - **附件与外部文件交换**：附件预览、另存/分享以及写信添加附件均以沙盒受控目录下的文件路径（`file://`）跨边界传递。Rust 直接流式读写沙盒文件，原生层调用 iOS `QLPreviewController` / 系统分享面板或 Android `FileProvider` 打开，不在内存中构造大体积 Base64 字符串。

## 3. 邮件正文隔离与阅读优先

邮件 HTML 属于完全不可信输入，移动端采用独立原生 WebView 容器配合核心短期令牌协议实现与桌面端等价的隔离边界：

- **短期能力令牌与受控协议源**：阅读页请求准备正文时，`mobile-ffi` 复用 `core/src/mail/body_source.rs` 中的共享 `BodySource`、`BODY_TOKEN_LIFETIME`、`prune_body_tokens` 与 `body_dark_css` / `mail_body_css`：校验已缓存正文与净化器版本（`SANITIZER_VERSION`），签发带容量上限与过期时间的随机令牌（`BodyBinding`），并在淘汰或关闭阅读页时主动调用 `release_remote_images()` 取消在途请求与内存缓存。
  - iOS 使用 `WKWebView` + `WKURLSchemeHandler` 拦截 `mailx-body://localhost/...`；
  - Android 使用 `WebView` + `WebViewAssetLoader`（或受控 `shouldInterceptRequest`）服务与核心资源绑定规则匹配的隔离源。
- **零脚本执行与响应头加固**：正文 WebView 显式关闭内容 JavaScript（iOS `allowsContentJavaScript = false`，Android `javaScriptEnabled = false`），使用非持久化站点数据存储（不落盘 Cookie 与 Web Storage），不挂载任何原生 JS Bridge。文档响应附带严格 CSP（`default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src data: <受控正文源>; font-src data:; form-action 'none'; base-uri 'none'`）、`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer` 与 `Cache-Control: no-store`。
- **外链拦截与二次校验**：正文中的链接经 `bind_resources` 改写为受控 `/link/<emailId>/<index>?token=<token>` 路由。原生导航委托拦截一切导航请求：仅放行当前受控文档首载；遇到绑定链接点击时立即取消 WebView 内导航，将 `(emailId, token, index)` 回传宿主，经 Rust 核对活跃绑定与数据库原始允许链接后，交由系统外部浏览器或邮件路由打开；其余任何协议与子帧跳转一律拒绝。
- **远程图片隐私策略**：默认不解析、不请求远程图片 URL；仅在用户安全性设置允许或用户在单封阅读页显式点击加载时，才绑定 `/remote/` 槽位并由 `core` 按账号路由与实际光栅格式校验下载。
- **移动端视口适配与阅读优先**：原生阅读容器负责处理固定宽版 HTML 表格邮件在窄屏下的自适应初始缩放与双指自由缩放，并注入跟随应用浅/深色外观的基础阅读样式。阅读页中的所有附加功能（验证码提取横幅、邮件翻译、AI 摘要、日程与待办识别）严格遵循[阅读优先](reading-first.md)，各自独立包裹错误边界，任何附加能力失败只能自行隐藏并写入诊断日志，不得影响信头、正文与附件的基本阅读操作。

## 4. 凭据存储、网络路由与全平台 TLS

### 系统凭据库

`mobile-ffi` 不在本地文件或 SQLite 中保存密码、授权码、OAuth 令牌或 AI 密钥，而是通过宿主启动时注册的平台回调实现 `mailx_core::secrets::SecretStore`：

- **iOS**：基于 `Security.framework` Keychain（`kSecClassGenericPassword`，访问级别设为首次解锁后本机可用且不随备份迁移到其他设备 `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`）。
- **Android**：基于 Android Keystore 主密钥保护的加密键值存储。
- **故障闭合与脱敏**：未注册平台凭据回调时 `mailx_init` 直接以 `SecretStoreUnavailable` 拒绝启动；系统凭据库处于锁屏未解锁状态时精确映射为 `SecretStoreLocked`，所有底层状态码转换均剥离原始错误文本，防止密钥碎片进入日志。不提供任何向前端读取明文凭据的接口。

### 账号路由与自定义服务器危险选项

移动端复用 `core` 的统一出站连接器：IMAP、POP3、SMTP、Exchange EWS、OAuth、远程图片、翻译与 AI 请求均严格遵循对应账号或服务的路由配置，自定义 SOCKS5 / HTTP CONNECT 代理连接失败时直接报错，绝不回退直连。

通用协议与自建服务器的危险选项（明文不加密、信任系统拒绝的单个证书指纹）遵循[网络与安全](network-security.md#用户自定义服务器的危险选项)：只能由用户在移动端配置界面亲手阅读醒目警告并确认开启，仅作用于单个账号的单个端点并在界面持续展示风险标记；预设入口、OAuth 与自动发现一律不开放此类选项。

### 全平台统一 TLS 栈与 Android OpenSSL 根证书注入

移动端与桌面端保持完全一致的双层 TLS 协商策略（`core/src/net/mod.rs`）：所有端点默认优先使用 `rustls`（`ring` 密码学实现 + `rustls-platform-verifier` 系统信任库校验）；仅当对端邮件服务器拒绝了 `rustls` 提供的全部协议或密码套件参数（例如仅支持传统 `DHE-RSA` 套件的邮局）时，才沿原路由回退一次平台 TLS（`TlsStack::Platform`），且一旦某端点曾通过 `rustls` 握手成功便在进程生命周期内锁定 `rustls` 以防降级攻击。

各移动平台的底层装配方式如下：

- **iOS**：`rustls-platform-verifier` 与 `tokio-native-tls` 均直接使用系统内置的 `Security.framework`（Secure Transport），自动继承 iOS 系统与描述文件信任锚点，无额外原生库体积开销。
- **Android**：
  1. 应用进程启动时通过 JNI 完成 `rustls-platform-verifier` 的 Android 上下文初始化，使默认 `rustls` 路径直接调用 Android 系统证书校验器。
  2. 为使 `TlsStack::Platform` 回退路径在 Android 上同样可用且兼容老旧邮件服务器，仅在 `target_os = "android"` 目标下开启 `native-tls` 的 `vendored` 特性，静态链接裁剪后的 OpenSSL（单架构分发增量控制在约 1～2 MB 量级）。
  3. **系统根证书信任链同步**：静态编译的 OpenSSL 在 Android 上默认不存在标准 `/etc/ssl/certs` 捆绑文件。Android 原生初始化阶段须同时从系统默认 `X509TrustManager`（覆盖系统预置 CA 与用户安装的受信任 CA）导出根证书并注入 `core` 的平台 TLS 连接器构造流程，确保回退握手与 `rustls` 一样严格执行系统级证书链验证与主机名核对，同时保留单端点用户显式信任证书指纹（`CertificatePin`）的精确比对语义。

## 5. 移动端生命周期、后台同步与通知

移动操作系统会激进挂起和回收后台应用进程，移动端宿主不能假设进程常驻或长连接不断开，须按以下状态机协同 `MailxCore`：

1. **前台活跃态（`Activity::Active`）**
   - 应用处于前台可见状态时置为 `Active`，唤醒各账号同步工作线程进行即时增量对账，并在支持的服务商上维持收件箱 IMAP IDLE 连接以获得实时到达体验。

2. **退入后台与短时排空（`Activity::Background`）**
   - 应用退至后台或锁屏时立即切换为 `Background`。
   - 若此时发件箱存在尚未完成传输的邮件，或写回队列存在待提交的标记、移动及撤销窗口已到期的删除操作，原生层向系统申请短时后台执行配额（iOS `UIApplication.beginBackgroundTask`，Android 短时后台任务）等待当前事务排空；排空完成或即将耗尽系统配额前主动中止常驻监听连接并安全挂起工作线程，避免进程被系统冻结导致套接字半开错误或数据库锁悬挂。

3. **系统周期后台拉取与通知**
   - 在未接入远程推送中继的纯本地模式下，移动端通过 iOS `BGAppRefreshTask` 与 Android `WorkManager` 注册周期后台刷新任务。
   - 系统唤醒应用时，核心执行**带严格时间预算的单轮轻量增量同步**（仅拉取收件箱最新邮件头，不启动常驻 IDLE 或大规模历史回填），根据本轮产生的 `CoreEvent::NewMail` 结合用户通知设置（总开关、按账号静音、是否显示预览）触发系统本地通知。
   - 若新到达邮件被核心本地规则唯一识别出验证码，通知附带原生“复制验证码”快捷操作（遵循用户在“增强”中的复制后清理偏好）。
   - 用户指南与设置界面如实说明移动系统后台调度的非实时特性（实际唤醒间隔由系统电量与使用习惯决定）。

4. **不开放的能力边界**
   - 本地 MCP 服务、发现文件与 `mcp-bridge` sidecar 属于桌面端（及受控 Web 宿主远程 MCP）能力，移动端不监听本地进程间 MCP 套接字，也不打包 `mcp-bridge`。

## 6. 界面架构与分阶段交付

### 界面与交互规范

移动端界面遵循[移动端界面设计语言](mobile-ui-design.md)，延续[界面设计语言](ui-design.md)的核心原则，适配单屏触控与双端系统规范：

- **色彩与层次**：复用画布与内容区的语义色阶、浅深色主题跟随及无多余贯穿分割线原则；统一收件箱保留左侧固定宽度的未读蓝点列、星标琥珀色标记与多账号竖向标识色条。
- **原生导航与流畅手势**：使用 Expo Router 构建基于平台原生导航栈（iOS 原生边缘侧滑返回与标题折叠、Android 预测式返回手势）的页面层级；主视图聚焦高频路径（邮件列表与文件夹抽屉、「此刻」概览与内置 AI 对话、本地搜索、设置）。邮件列表采用虚拟化组件（`@shopify/flash-list`）配合运行在原生 UI 线程的手势动画（`react-native-gesture-handler` + `react-native-reanimated`）与触觉反馈，支持左右滑动快捷整理及底部 5 秒撤销提示条。
- **OAuth 登录**：邮箱 OAuth 授权通过系统安全认证会话（iOS `ASWebAuthenticationSession`、Android Custom Tabs）加应用专属回调协议或受控重定向完成，不在应用内嵌普通 WebView 中输入第三方账号密码。

### 分阶段实施顺序

1. **阶段一（Rust 移动端底座与门禁，已入仓、未发布）**：主仓已落地 `mobile-ffi/`（复用 `mailx-host-rpc` 与 `core::mail::BodySource`）、Android `native-tls`（`vendored`）条件配置与系统 CA 注入接口、跨端 `ts-rs` 类型共享机制，以及 CI 中的 `mobile-ffi` 单测、Clippy、多宿主门禁和 macOS iOS 目标交叉编译检查。
2. **阶段二（双端阅读与整理 MVP / 第一期，iOS 与 Android 均已落地，未发布 / 测试中）**：在 `mobile/` 中基于 Expo（React Native 新架构）落地原生体验。**阶段 2A（iOS MVP）**已完成 Swift `MailxCoreBridge`、`createCoreRpcMethods` 对接、iOS Keychain 接入、账号添加与连接验证、统一收件箱与滑动抽屉文件夹、滑动标记/归档/删除与撤销、隔离 `WKWebView` 正文阅读（自动缩放与浅深主题）、`attachments_export_to_cache` + QuickLook/分享预览、验证码快捷复制、Liquid Glass 原生质感控件、`bun run mobile:ios:rust` 及 `Mobile TypeScript checks` 门禁；**阶段 2B（Android MVP）**已补齐 `mobile-ffi` Android JNI 桥接与 `rustls-platform-verifier` 上下文初始化、系统 `X509TrustManager` 根证书注入、Kotlin `MailxCoreBridge`、Android Keystore（AES-256-GCM，禁用云备份与设备迁移）、隔离 `WebView` 受控虚拟源拦截正文阅读、`FileProvider` 附件预览与分享、`bun run mobile:android:rust` 构建脚本及 CI Android 目标交叉编译检查，交付双端基础收阅闭环。
3. **阶段三（写信、内置 AI 与后台体验，推进中）**：已落地基础写信闭环（阶段 3.1：新邮件 / 回复 / 全部回复 / 转发底部弹窗、基于 TipTap DOM 的基础富文本编辑与可折叠引用、收件人联想与发件账号/签名切换、沙盒文件与图片附件 `attachments_add_files`、本地草稿自动保存与发件箱队列/撤销发送/失败重试管理）；OAuth 浏览器登录、「此刻」页面与内置 AI 流式对话及邮件摘要/翻译入口、系统后台周期拉取与本地新邮件通知按后续阶段继续迭代。
4. **阶段四（服务端账号级混排）**：在 `core` 内实现对接自托管 `server/` 的账号后端与推送唤醒衔接，支持本地直连账号与自托管服务端账号在同一移动端工作台内混排协同。
