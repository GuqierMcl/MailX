# 桌面应用内更新

状态：**Implemented**。本文说明桌面应用内更新的实现与边界。验证方法见[更新验证指引](../development/validation.md#desktop-updates)，实际结果见对应 PR、CI 和 Release 说明。

## 1. 目标与边界

- 桌面版固定检查新版本，默认在后台下载并验签，完成后提醒用户重启；也可在正常退出时安装。不会为了更新自动重启或打断工作。
- 桌面宿主（`desktop/`）负责下载、验签与安装；自托管服务端（`server/`）只检测并提示新版本、展示更新说明，不下载、不安装（见第 11 节）。版本比较、清单解析与快照结构等纯策略位于 `core/src/updater.rs`，由桌面与服务端共用；核心库不访问更新网络，也不感知下载与安装。
- 不包含 Windows 的代码签名。macOS 安装包已使用 Developer ID 签名并公证，见[发版流程](../development/release.md#9-macos-代码签名与公证)；未签名阶段 macOS 更新后会被当作新应用，钥匙串会再请求一次授权这一点只在升级路径的第一个签名版本上出现，之后不再重复。
- “自动更新”只控制自动下载与相应的退出安装，不关闭版本检查；关闭后仍可手动下载。取消下载可暂停本次运行中的该版本，不提供永久“跳过此版本”或独立测试通道。

## 2. 发版规则：Pre-release 标记就是推送开关

- 应用以 GitHub **Latest Release** 为唯一发布权威，并支持在 **官方源（GitHub）**（`https://github.com/GuqierMcl/MailX/releases/latest/download/latest.json`）与 **国内源（CNB）**（`https://cnb.cool/NIEEX/MailX/-/releases/latest/download/latest.json`）之间切换。CNB 仅作为传输镜像单向同步，不作为发布权威；界面中除更新源选择器外，所有发布页与项目链接均固定指向 GitHub。GitHub 的 Latest 是最近一个非草稿、非 pre-release 的 Release，按 Release 所基于提交的时间排序。
- 因此规则只有一条：**发布时不勾 Pre-release = 推送给所有用户**，与版本后缀（`alpha`、`beta`、`rc`）无关。想发一个不推送的测试版，就勾上 Pre-release。
- 发版工作流**不再按后缀自动勾 Pre-release**，草稿默认是普通 Release，由维护者在发布时决定。发布说明开头的“预发布版本”提示仍按后缀显示。
- 更新器只在远端版本按 SemVer **高于**当前版本时提示，所以不会降级；`0.2.0-rc.1 < 0.2.0`，装了 rc 的用户会正常收到正式版。
- **撤回**：发出的版本有严重问题时，把它改回 Pre-release、退回草稿或删除，GitHub Latest 回到上一个版本，同时 CNB 同步工作流也会将该版本在 CNB 标记为 Pre-release 并恢复 CNB 的 `latest` 指向当前 GitHub Latest；后续成功检查时更新目标或移除已撤回的待安装包。已经完成下载的运行中实例可能在下一次检查前退出并安装，因此撤回不保证即时阻止所有安装；已更新的用户不会被降级，仍需发更高版本号的修复版。
- 只维护一条版本线，总在最新 `main` 上打标签，Latest 总会指向最新版本。以后若给旧版本线补发修复，发布时用 `make_latest=false`。
- 已发布的 `v0.1.0-alpha.1`、`v0.1.0-alpha.2` 没有内置更新器公钥，**永远不会自动更新**，这些用户需要手动安装第一个带更新器的版本。

## 3. 签名密钥

- 更新器签名用 Tauri 的 minisign 密钥对。公钥（密钥 ID `B0DE08C9ED9EA8E9`）写入 `desktop/tauri.conf.json` 的 `plugins.updater.pubkey`，随应用发布。
- 私钥与密码只放在 GitHub `release` 环境的 secrets：`TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`，私钥由维护者离线保管。修改密钥配置后需重新验证构建与更新。
- 按[发版流程](../development/release.md#8-更新器签名)记录，`release` 环境的部署分支 / 标签已限制为 **`v*` 标签和 `main` 分支**。构建任务都在这个环境里跑；打开 `createUpdaterArtifacts` 后没有私钥的构建会失败，因此 `workflow_dispatch` 的试跑同样需要它。从 `main` 触发允许，从其他分支触发会被环境拒绝。这是 GitHub 环境设置，代码里不配置。
- 私钥或密码丢失：已安装用户无法再自动更新，只能手动安装带新公钥的版本。更换公钥同理，需要过渡版本。

## 4. 产物与 `latest.json`

- `bundle.createUpdaterArtifacts: true`，构建时为可更新的格式生成更新包和 `.sig` 签名：macOS 的 `app` 目标生成 `.app.tar.gz`，Windows 为 NSIS `-setup.exe`，Linux 为 `.AppImage`。`.deb`、`.rpm` 不能自更新，这部分 Linux 用户仍需手动安装。
- 构建任务的签名 secrets 只在 `environment: release` 下提供；手动触发（`workflow_dispatch`）的试跑也需要签名时同样走该环境。
- 发版工作流生成 `latest.json`，作为 Release 附件上传：

  ```json
  {
    "version": "0.2.0",
    "notes": "<CHANGELOG.md 中该版本的小节，不含安装说明页脚和预发布提示>",
    "pub_date": "2026-11-01T08:00:00Z",
    "platforms": {
      "darwin-aarch64": { "signature": "<.sig 文件内容>", "url": "https://github.com/GuqierMcl/MailX/releases/download/v0.2.0/MailX.app.tar.gz" },
      "darwin-x86_64": { "signature": "…", "url": "…" },
      "windows-x86_64": { "signature": "…", "url": "…" },
      "windows-aarch64": { "signature": "…", "url": "…" },
      "linux-x86_64": { "signature": "…", "url": "…" },
      "linux-aarch64": { "signature": "…", "url": "…" }
    }
  }
  ```

  文件名由 `scripts/release-assets.mjs` 统一改为 `MailX_<版本>_<平台><扩展名>`，平台取发布矩阵的名字，`.sig` 跟随同名。`windows-x86_64` 对应 `_windows-x64-setup.exe`，`windows-aarch64` 对应 `_windows-arm64-setup.exe`，`linux-x86_64` 对应 `_linux-x64.AppImage`，`linux-aarch64` 对应 `_linux-arm64.AppImage`。清单按当前版本的完整文件名匹配，每个更新包和签名都必须齐全。
- 更新说明取自 `notes`：一次请求同时拿到版本与说明，不访问 GitHub API。在网页上修改 Release 正文不会同步到 `notes`，正本仍是 `CHANGELOG.md`。

## 5. 网络路径

- 更新请求由桌面宿主发出，走应用自己的 HTTP 客户端（`tauri-plugin-updater` 内置的 `reqwest`），**统一遵循应用全局默认网络路由 `AppSettings.network.route`，不经过单账号路由，也不读取任何账号代理**。账号代理只服务该账号的邮件协议连接。
- 三种全局模式的行为与「设置 → 网络 → 连通性测试」保持一致：
  - **`system`（默认）**：由 `mailx_core::updater::resolve_updater_route` 复用 `core/src/net/system_proxy.rs` 的跨平台解析逻辑，在 Windows、macOS 与 Linux 上均支持标准代理环境变量（大小写均兼容）与操作系统静态代理（Windows 注册表含 `http=...;https=...;socks=...` 分协议格式、macOS `scutil --proxy` 含 SOCKS 代理与 `ExceptionsList`、Linux GNOME `gsettings`）。解析按目标协议独立选择：`https://` 目标严格按 `HTTPS_PROXY` → `ALL_PROXY` → OS `https` 槽位 → OS `socks` 槽位匹配（绝不回退 `HTTP_PROXY` 或 OS `http` 槽位）；`http://` 目标按 `HTTP_PROXY` → `ALL_PROXY` → OS `http` 槽位 → OS `socks` 槽位匹配；显式 `https://` 代理 URI 保留 `proxy_tls = true`（走 `reqwest` 内置 `rustls` 外层 TLS，绝不降级为明文 `http://`），而裸 `host:port`（如 Windows `https=127.0.0.1:7890`）保持 `proxy_tls = false`。`NO_PROXY` 优先于环境代理且同样适用于 OS 静态代理绕过，回环目标始终直连；损坏或不支持的槽位仅在目标实际命中该槽位时按 fail-closed 拦截，不会连坐封锁被绕过或走其他槽位的请求。
  - **`direct`（保持直连）**：强制调用 `no_proxy()`，忽略环境变量和操作系统静态代理。
  - **`custom`（自定义代理）**：读取全局代理配置与 `SecretStore` 中的 `mailx/network/proxy-password`（HTTP CONNECT 使用 `http://`，SOCKS5 经回环桥接并由远端代理解析目标域名，无需启用 `reqwest/socks` feature）。裸 IPv6 主机自动包裹方括号，非 ASCII 国际化域名经 IDNA Punycode 规范化，用户名与密码按百分号编码并保留与 `core` 一致的用户名空白与密码字符边界。
- **SOCKS5 协议对齐与多槽位回环桥接**：因当前锁定的 `hyper-util 0.1.21` 内置 SOCKS5 客户端存在固定 262 字节发送缓冲溢出（合法 RFC 1929 长账密 + 重定向长域名必现）且仅发送 `[0x05, 0x01, 0x02]` 导致本地免密 SOCKS5 服务端握手失败，桌面端 `desktop/src/updater/socks_bridge.rs` 为更新器实际命中的每个唯一 SOCKS5 端点（覆盖自定义代理、`HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY` 以及 Windows `https=socks5://...` / OS `socks` 等全部槽位）按 `UpdaterProxy` 缓存并启动带随机一次性 `Proxy-Authorization` 校验的本机 `127.0.0.1:0` HTTP CONNECT 回环桥接器，按与 `core/src/net/probe.rs` 一致的 `[0x05, 0x02, 0x00, 0x02]` 协商、完整 255+255 字节 RFC 1929 缓冲及远端域名（`ATYP = 0x03`）透传连接真实 SOCKS5 代理。桥接器隔离未认证连接并发上限（`MAX_ACTIVE_CLIENTS = 16`，超限淘汰最旧未认证连接）与已认证连接信号量、忽略瞬态 `accept()` 错误并通过 `is_alive()` 原子状态标记在失活后由 `UpdaterRouteSlot` 自动重建；路由切换或销毁时立即关闭并中止旧隧道。
- **Fail-closed 与凭据脱敏**：代理不可达、认证失败、SOCKS5 凭据超 RFC 1929 255 字节上限，或自定义代理配置了非空（含纯空白）用户名但 `SecretStore` 中密码缺失、为空、含 NUL/CR/LF 或读取失败时，更新检查/下载直接失败，**绝不无认证发送，也不回退直连**。宿主禁止使用 `UpdaterBuilder::proxy(url)`（避免 `tauri-plugin-updater` 在 `log::debug!` 中输出明文代理 URL），统一经 `UpdaterBuilder::no_proxy().configure_client(...)` 从共享动态路由槽位注入 `reqwest::Proxy`；`System` 兜底阻塞地址使用 `http://127.0.0.1:0`（不触达回环服务）；底层错误文本不进入界面或诊断日志。
- **运行期热切换、云同步/备份联动与重试**：每次检查和下载开始前都会按单调 `settings_revision` 刷新最新设置与代理密码快照；运行期修改 `network.route`、更新/移除全局代理密码，或经 E2EE 云同步（手动同步、首次解锁、重设口令、配置回放、后台定时同步）及 `.mailxbak` 离线备份导入变更配置时，均会联动刷新更新器（若无已验签就绪包则取消旧路由在途检查/下载并切换到新路由，在途手动检查被取消重跑时保留 `manual` 与检查前状态，自动更新被关闭时会取消已就绪自动包的退出安装安排）。手动下载因先保存用户名、暂未保存密码而处于 `Blocked` 失败后，补存密码会自动恢复该次手动下载；其他下载失败后点击“重试”也直接复用已缓存的 `Update` 并走新代理，无需重启或重新检查。
- 只请求 `github.com` 与 `cnb.cool` 的 Release 下载地址（含各自重定向目标，如 `objects.githubusercontent.com`、`asset.cnb.cool`）；不新增其他域名。

## 6. 检查与自动更新设置

| 触发 | 规则 |
| --- | --- |
| 启动检查 | 启动约 5 秒后检查一次；若该次首次检查失败，60 秒后重试一次 |
| 定时检查 | 运行期间每 1 小时一次，间隔从上次检查（含成功的手动检查）完成后计算 |
| 手动检查 | 设置 → 关于 →“检查更新”、应用菜单与命令面板（`Cmd/Ctrl+K`），检查或下载正在进行时不并发启动；已有就绪包时直接打开其详情 |

启动和定时检查始终开启，与“自动更新”无关。自动检查失败静默保留已有状态，等待下一轮；手动检查失败提供原因与重试。发现版本后仍保留定时检查，以便识别被替代或撤回的版本；检查和下载不并发，退出期间不开始新的更新工作。

设置 → 关于提供“更新源”（`general.updateSource`，默认 `github`，可选 `cnb`）与“自动更新”（`general.autoUpdate`，默认 true）：

- **更新源**：优先请求所选源，失败时自动回退到另一源。该选项对 `canInstall=false` 的安装方式（deb / rpm）同样保持可用。运行期切换更新源时，若当前已有完整下载且验签通过的待安装包则保留不重下；否则取消旧源的在途下载、重置重试退避并立即向新源重新检查。
- **自动更新**开启：发现可安装的新版本后后台下载并验签；完成后提醒用户重启，或在正常退出时安装。不会自动重启。
- 关闭：继续检查，只提示可用版本；用户可手动下载。关闭时停止自动发起的在途下载，并取消自动下载包的退出安装安排；已经完整下载的包仍可由用户主动重启安装。
- 用户主动下载表示同意这次更新；其下载和退出安装安排不随自动更新开关关闭而取消。
- 取消下载会暂停本次进程内该版本的自动下载；手动下载或关闭后重新开启自动更新会解除暂停。不把取消算作网络失败。
- 旧设置仅有合法 `autoCheckUpdates` 时迁移其布尔值；原 false 变为 `autoUpdate=false`，原 true 变为 true。新字段优先，缺少新旧字段时取 true；后续保存只写新字段。旧关闭选择保留为手动下载，但自动检查从此固定运行。
- macOS、Windows 与 AppImage 提供自动更新；deb / rpm 的 `canInstall=false`，开关禁用并说明手动安装渠道。

## 7. 下载、缓存与安装

### 7.1 下载与重试

自动更新开启时，从检查结果直接进入下载，不先弹“发现新版本”的通知，也不自动打开更新弹窗。用户可继续使用邮件工作台，通过标题栏入口查看进度与更新说明。关闭自动更新时，用户在弹窗点击“下载更新”才开始下载。

检查请求总预算为 30 秒，按 `[所选源, 备用源]` 逐个单源尝试，单源超时为 15 秒；主源返回合法清单且已是最新（无更新）视为成功，不回退另一源；网络失败、超时、非 2xx 或非合法清单 JSON 时回退另一源。单次完整下载的总超时为 20 分钟，按 `[所选源安装包 URL, 备用源安装包 URL]` 顺序尝试；若主源出现网络/HTTP 错误、连续 15 秒无新字节到达（卡死超时）或验签失败，自动切换备用源重下并重置进度条；用户主动取消、应用退出或本地存储失败不回退。自动下载的临时网络失败最多尝试三次，首个失败后等待 1 分钟，第二个失败后等待 5 分钟；普通定时检查不会重置同一目标的预算。签名校验和本地存储失败不自动重试。达到上限后保留失败状态与手动重试入口，不能无限后台重下或重复弹出错误通知。

### 7.2 完整包缓存

只有下载完整且签名有效的安装包才提交到本地缓存。缓存记录目标版本、下载地址、签名及是否由用户主动下载；部分下载不落为可用包，不支持断点续传。取消或过期下载的迟到结果不能重新提交为已同意安装的更新。

进程重新启动后，先成功获取新的发布清单，再匹配缓存身份并重新验签；同一版本、同一文件名与同一签名的包在 GitHub 与 CNB 镜像间可跨源复用，无须重复下载。离线启动时不会仅凭磁盘缓存恢复可安装状态，后续成功检查才可复用。被替代、撤回或身份不匹配的包不按旧目标安装；具体缓存读写由 `desktop/src/updater/cache.rs` 管理，不触及邮件数据库。

### 7.3 安装与工作保护

下载完成后，用户可选“立即重启”，或“稍后（退出时安装）”。后者只在 `installOnQuit=true` 时显示；关闭自动更新而取消自动包的退出安装安排后，按钮只显示“稍后”。主窗口隐藏到后台不等于退出，不触发安装。

- 主动重启和正常退出安装都走[安全退出协调器](desktop-lifecycle.md#安全退出)：保存所有写信窗口和界面改动，暂停领取新的发送任务，等待在途发送结果落盘；保存失败、用户取消或退出超时则取消该轮退出与更新重启。
- 有邮件正在发送时拒绝主动重启，并在弹窗或通知操作后显示原因。用户仍可继续工作，发送完成后再重启。
- Windows 安装会运行 NSIS 安装程序并结束应用，可能短暂显示安装进度窗口；不承诺各平台安装过程完全不可见。
- **安装结果**以启动时的实际运行版本为准。安装前保存源版本、目标版本及发布说明；仍运行低于目标的版本时，恢复 `failed / install` 并保留说明，只有手动重试才重新准备安装包。运行版本与目标相同且高于源版本时，生成待展示记录；它独立于更新包缓存，可离线恢复，展示后由主窗口按版本确认（`installed-notice.json` 标记已确认并继续保留该版本的发布说明，供应用内离线回看，直到运行版本变更或产生新安装记录）。没有安装记录时不推断升级。
- 定时检查与跨进程缓存核对可以发现目标撤回，但不是下载完成到安装之间的原子撤回保证；运行中已验证的包可能在下一轮成功检查前安装。当前不提供已安装程序或数据库的自动回滚。

## 8. 界面

全部文字中英两套，经过 `i18n:check`。写信窗口不显示任何更新界面，也不能触发检查、下载或安装。

### 8.1 Toast

| 状态 | 提示与操作 |
| --- | --- |
| 有可用版本，需要手动下载或安装 | 显示版本和更新建议。“立即更新”（不支持应用内安装时为“查看更新”）打开版本说明，不直接下载。 |
| 已下载 | 提示重启可完成安装；“立即重启”发起安装流程，失败时说明原因。 |
| 安装未完成 | “查看更新”打开失败详情和重试入口。 |
| 安装成功 | “MailX 已更新至 {{version}}”显示一次，约 8 秒后消失。“更新说明”在存在本地保存的说明时直接打开应用内「已更新至」弹窗（离线可用、按语言显示），无说明时回退在系统浏览器打开该版本的 GitHub Release。 |

前三种提示不会自动关闭；每次运行，同一版本的每个阶段最多提示一次，更新弹窗打开时不另提示。成功提示等工作台就绪且主窗口在前台才展示，静默启动不消费提示。更新通知不主动抢焦点。自托管 Web 版不弹这些自动 toast（见第 11 节）。

### 8.2 更新弹窗

- 手动检查有目标版本时直接打开对应阶段的弹窗，不另弹 toast；没有新版本时在“关于”页显示“已是最新版本”。
- 标题含新版本号，副标题为当前版本 → 新版本，以及跟随应用语言格式化的发布日期（若有）。
- 正文是渲染后的更新说明（见 8.4），可滚动。
- 更新说明、当前版本与发布日期在下载中、就绪、下载或安装失败及重试时持续显示，关闭后重新打开弹窗也保留。宿主查询和状态事件平铺携带 `current`、`notes`、`date`，界面直接读取当前快照，不依赖之前收到过“发现更新”事件；只有 `notes` 为空时显示“这个版本没有提供更新说明。”。检查失败没有目标版本或说明。
- 下载进度（含已下载 / 总大小体积明细，总量未知时显示已下载字节与不确定态进度条）、失败原因和发信阻塞提示独立展示在底栏上方的状态条中；底部按钮区固定左侧“在 GitHub 查看”链接与右侧主次操作按钮：发现时“下载更新”与“稍后”；下载中“后台继续”和“取消下载”；就绪时“立即重启”与按 `installOnQuit` 决定的“稍后（退出时安装）”或“稍后”；失败时“重试”与“稍后”。`canInstall=false` 时只提供说明、GitHub 链接与关闭按钮。
- 提供“在 GitHub 查看”链接，用系统浏览器打开对应 Release 页面。
- 升级完成后还提供应用内「已更新至」说明弹窗，复用同一套本地化说明渲染，支持从成功提示和「设置 → 关于」随时打开。

### 8.3 标题栏图标

- 位置：标题栏右侧 `trailing` 插槽，明暗模式按钮左边；与它**同尺寸的纯图标按钮**，悬停显示提示文字，不展开、不改变宽度，避免标题栏抖动。
- 有目标版本时才出现，失败后也保留处理入口；使用固定语义色（不跟随 `--primary` 石墨或自定义强调色），以便与旁边的常规功能按钮清晰区分：

  | 阶段 | 外观 | 提示文字 |
  | --- | --- | --- |
  | 发现 | 天蓝色上箭头圆圈图标（`text-sky-600 dark:text-sky-400`），右上角天蓝色小圆点（`bg-sky-500 dark:bg-sky-400`） | “MailX 0.2.0 可用” |
  | 下载中 | 同尺寸的天蓝色圆形进度环（`stroke-sky-500 dark:stroke-sky-400`，底环 `stroke-sky-500/20`） | “正在下载 0.2.0（45%）” |
  | 就绪 | 翠绿色上箭头圆圈图标（`text-emerald-600 dark:text-emerald-400`），按钮带柔和淡绿底色（`bg-emerald-500/10`） | “重启以更新到 0.2.0” |
  | 下载或安装失败 | 同一图标改为错误色（`text-destructive`） | “更新至 0.2.0 需要处理” |

- 无闪烁、无脉冲动画；`aria-label` 与提示文字一致，包含版本号。
- 点击任一阶段都打开同一个更新弹窗。
- 不在设置齿轮上加小圆点，同一件事只有一个常驻提示。
- 自托管 Web 版也使用这个标题栏位置，只在 `canInstall: false` 的 `available` 状态显示“发现”外观（见第 11 节）。

### 8.4 更新说明的轻量 Markdown 渲染

- 自行实现，不引入 Markdown 库。支持：`#`–`###` 标题、段落、`- ` / `* ` 列表、`> ` 引用、`**粗体**`、`` `代码` ``、`[文字](https://…)` 形式的链接。其余语法按原文显示。
- 按界面语言拆分双语更新日志：当应用语言为简体中文（`zh-CN`）或英文（`en`）时，自动本地化标准分类标题（`Feature` / `Optimization` / `Fixed` / `Security` / `Changed`），按 ` / ` 提取对应单语条目并将句末 PR 编号链接（支持单个或多个 `([#12](https://…), [#13](https://…))`）弱化展示在行尾；切换界面语言时即时刷新。未来引入其他语言或遇到非双语自由格式内容时，自动回退展示完整双语原文。
- 渲染为 React 元素，**不使用 `dangerouslySetInnerHTML`，原始 HTML 一律按文本显示**。
- 链接只接受 `https:`，点击后由宿主用系统浏览器打开；其他协议（含 `javascript:`、`data:`、`file:`）按纯文本显示。
- `notes` 超过 20 000 字符时截断并提示可在 GitHub 查看完整说明。
- `latest.json` 本身没有签名（签名只覆盖安装包），所以说明按不可信文本处理。

### 8.5 设置 → 关于

- 品牌与当前版本卡片在存在已安装版本的本地说明时提供“本次更新内容”按钮，可直接回看该版本更新日志。下方的“软件更新”区显示状态行：已是最新 / 正在检查 / 有可用更新 / 正在下载（含实时百分比）/ 已下载就绪 / 失败原因；除常驻的“检查更新”按钮外，按阶段并列提供“立即更新 / 查看更新”“查看进度”“立即重启”或“重试”按钮。手动检查确认已是最新版本时，额外弹出一次成功提示。**不显示上次检查时间**。
- 提供“更新源”分段切换（简体中文显示“官方源（GitHub）” / “国内源（CNB）”，英文显示“GitHub” / “CNB”），对不支持应用内安装的方式保持可用；不在更新弹窗内重复放置切换器。
- 提供“自动更新”开关，说明自动下载、退出安装、不会自动重启与关闭后仍检查的行为；不支持应用内安装时禁用并提示使用发布页或原包管理渠道。
- 自托管 Web 版（`!supports('inAppUpdate')`）不显示“更新源”和“自动更新”，保留手动升级提示，并显示只读更新状态与“检查更新”按钮（见第 11 节）。
- 关于页项目链接、更新弹窗“在 GitHub 查看”与更新说明始终固定指向 GitHub，使用通用的 `MailxClient.openExternalLink`（`links_open_external`），由系统浏览器打开，更新器不再提供自己的外链命令；更新说明里哪些链接可点仍按上文只放行 `https:`。界面布局见[界面设计](ui-design.md)。

## 9. 权限与安全

- 更新相关命令只允许主窗口调用，在 `desktop/src/window_access.rs` 的白名单里与现有命令同样处理；邮件正文 WebView 与写信窗口都不能调用。
- 前端不直接使用插件的 JS API，统一经宿主命令和事件，保持与其他功能一致的 IPC 校验方式；不在 capabilities 中授予 `updater:default` 给任何窗口，除非实现时证明必须且仅限主窗口。
- 下载包由插件用内置公钥验签，验签失败拒绝安装并报错。
- 日志与错误信息不包含签名、下载地址以外的敏感内容；不记录 `notes` 全文。

## 10. 验证计划

自动测试、签名产物与实机升级的步骤和通过标准统一见[更新验证指引](../development/validation.md#desktop-updates)。

## 11. 自托管 Web 版（只提示、不安装）

状态：**Implemented**。`mailx-server` 与浏览器前端（`transport === 'http'`）检测新版本并提示，不下载、不安装；所有界面以 `canInstall: false` 分支。`updater_get_state` / `updater_check` 是服务端真实实现的只读命令，不是桌面命令的空桩；`updater_download`、`updater_cancel`、`updater_restart`、`updater_acknowledge_installed` 在服务端返回 `unsupported`。

- **服务端检查**：`server/src/updater.rs` 在服务端进程内持有全局快照（`canInstall: false`、`installOnQuit: false`），各会话共享。只读 `latest.json` 的 `version`、`notes`、`pub_date`，不要求 `platforms`；版本比较、清单解析与快照序列化复用 `core/src/updater.rs`（与桌面端 `is_newer` 同一实现）。只有远端版本按 SemVer 高于当前服务端版本（workspace 的 `CARGO_PKG_VERSION`）时才进入 `available`，不会降级，rc/预发布规则与桌面一致。
- **检查源与网络边界**：与桌面端相同的两个固定地址，GitHub 优先（`https://github.com/GuqierMcl/MailX/releases/latest/download/latest.json`），失败回退 CNB 镜像（`https://cnb.cool/NIEEX/MailX/-/releases/latest/download/latest.json`）。单源超时 15 秒，总预算 30 秒；网络失败、超时、非 2xx 或非法清单时回退另一源，主源返回合法清单后不再请求另一源。只允许 HTTPS 访问上述发布域名及其 Release 资产重定向目标（`objects.githubusercontent.com`、`release-assets.githubusercontent.com`、`github-releases.githubusercontent.com`、`asset.cnb.cool`），最多跟随 5 次重定向；不访问其他域名，不发送任何用户数据，不读取账号凭据、账号代理或账号路由。浏览器端不直接请求 GitHub 或 CNB。
- **调度**：服务启动约 5 秒后检查一次，之后运行期间每 1 小时检查一次；自动检查失败静默（保持 idle 或上一次已发现的版本），等待下一轮。手动检查（`updater_check`）立即触发；检查不并发，进行中的检查被后续手动或自动请求复用，调用方等待其完成并拿到结果快照（最长约 30 秒）。手动检查失败返回 `failed / check` 给调用方，但不会清除已经公告的可用版本（全局状态保留 `available`）；已有 `available` 时的重新检查也不把全局状态改成 `checking`，避免各标签页标题栏图标闪烁。
- **开关** 位于「设置 → 服务端」，实例初始值为开启。保存后由服务端将已提交的配置发布到调度器。关闭即取消在途检查、释放等待者、清空提示，自动与手动检查均停止发出请求，`updater_check` 返回 `idle`。重新开启后由同一调度器恢复检查。
- **RPC 契约**：`updater_get_state`（空参数）返回当前 `UpdateSnapshot`；`updater_check`（空参数）触发一次手动检查并返回完成后的快照。两者只需正常登录会话（与其它 `/api/v1/rpc/{command}` 一样校验会话、CSRF 与来源），各会话共享，核心未就绪时也可访问；不修改账号、设置或邮件数据（`updater_check` 会触发一次服务端版本检查并更新全局快照）。快照与桌面端 `UpdateSnapshot` 同形：`canInstall: false`、`installOnQuit: false`、`phase` 为 `idle | checking | available | failed`；`available` 携带 `version`、`current`、`notes`、`date`（Unix 秒，可空）；`failed` 只有 `stage: "check"` 与 `version: null`。`updater_download`、`updater_cancel`、`updater_restart`、`updater_acknowledge_installed` 在服务端返回 `unsupported`。
- **前端刷新**：浏览器端 `getUpdateState` 调 `updater_get_state`，`checkForUpdates` 调 `updater_check`；`onUpdateState` 在存在订阅时于窗口聚焦、页面重新可见以及每 5 分钟拉取一次 `updater_get_state`，仅在快照变化时通知监听者（聚焦拉取距上次至少 30 秒，避免频繁轮询；快照仍为 `checking` 时约 3 秒后补拉一次）。手动检查会先向监听者发出本地的 `checking` 快照（使关于页显示进行中并禁用按钮），再直接使用 `updater_check` 的返回值；手动检查进行期间后台轮询暂停，避免旧快照抢占结果。
- **界面与不打扰**：只在标题栏原有更新图标位置（`UpdateIndicator`）显示 `available` 提示；点击打开同一个 `UpdateDialog`，因 `canInstall: false` 只显示版本、更新说明、GitHub Release 链接与关闭按钮，不出现下载、重启、进度或取消控件。Web 端发现新版本不弹 toast、不自动打开更新弹窗；提示只出现在标题栏图标，以及用户主动打开「设置 → 关于」时。关于页的自托管分支保留手动升级提示，并显示只读更新状态与「检查更新」按钮。手动检查也受实例版本检查开关控制。
- **GitHub 链接**：复用更新弹窗的「在 GitHub 查看」，通过 `MailxClient.openExternalLink`（Web 端为 `openSafeExternalTab`）在新标签页打开 `https://github.com/GuqierMcl/MailX/releases/tag/v<version>`；更新说明中的链接同样只放行 `https:`。
- **统一版本号的副作用**：只改桌面端的发布也会让服务端用户收到“有新版本”。CHANGELOG 条目可以用 `[桌面端]` / `[服务端]` 前缀，让更新说明里一眼看出与自己有无关系。
