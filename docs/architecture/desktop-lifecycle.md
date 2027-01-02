# 桌面关闭、后台运行与退出

状态：**Implemented**。本文说明关窗、后台恢复、退出与登录启动的行为；平台与场景证据见[验证指引](../development/validation.md)。

## 用户选择

所有平台默认“每次询问”。主窗口关闭按钮（含对应窗口关闭快捷键）弹出“关闭 MailX 后如何处理？”；取消不改变偏好，勾选“记住我的选择，不再询问”并选择后台/退出才持久化。设置 → 通用 → 关闭主窗口时可随时改为每次询问、后台或退出，只影响下一次关闭。

| 平台 | 后台选项 | 恢复入口 | 最小化按钮 |
| --- | --- | --- | --- |
| macOS | 关闭窗口并继续运行 | 默认 Dock/Finder，启用后台隐藏 Dock 时使用菜单栏或重新启动 | 原生 Dock 最小化 |
| Windows | 最小化到系统托盘 | 托盘左键或“打开 MailX”，应用快捷方式 | 原生任务栏最小化 |
| Linux | 最小化到系统托盘，限有可用宿主的会话 | 托盘菜单“打开 MailX”，应用启动器 | 遵循窗口管理器 |

macOS 默认保留 Regular 应用身份及 Dock。开启后台隐藏 Dock 时，仅在菜单栏入口可用且其他窗口都已关闭或隐藏时切换为 Accessory。恢复主窗口前切回 Regular。Cmd+H 隐藏整个应用；Cmd+Q、应用/Dock/托盘退出，以及设置中的“退出 MailX”，直接进入退出流程，不再询问后台偏好。关闭写信窗口只处理自己的草稿。

主窗口选择后台时立即隐藏。默认保留当前 WebView。开启后台节能模式时，隐藏的界面保存内嵌草稿、布局并等待进行中的界面任务结束，再按本次关窗编号确认释放。确认后与写信和打印窗口共用 32 ms 缓冲，主线程复核编号、可见性、退出状态与后台入口后提交销毁。若销毁已排队时收到重开请求或发现托盘宿主消失，等旧窗口销毁后再重建。诊断日志的 `window_release` 事件按编号记录释放阶段。等待期间重开会撤销该编号并显示原窗口。保存失败时保留原窗口及编辑内容，重新打开可查看错误。写信窗口不受影响。第二次启动只唤回同一个实例；Dock 重开同时处理主窗口隐藏/最小化状态。通知继续按既有设置运行，未改变后台 3–10 分钟目标轮询间隔，托盘不等于即时推送。

Linux 桌面默认沿用 WebKit 的渲染策略。用户开启本机的 `general.linuxGraphicsCompatibility` 后，宿主在下次启动、初始化图形库前为本进程设置 `WEBKIT_DISABLE_DMABUF_RENDERER=1`，可减轻部分系统关窗时的图形进程崩溃，但可能影响滚动流畅度。启动时只读当前数据目录的配置，配置缺失、不可读或迁移待处理时使用默认渲染。已有 `WEBKIT_DISABLE_DMABUF_RENDERER`、`WEBKIT_FORCE_DMABUF_RENDERER` 或 `WEBKIT_DISABLE_COMPOSITING_MODE` 时保留用户的渲染策略。此开关不修改系统环境或 WebKit 沙箱。

## 托盘与降级

Windows/Linux 创建通知区域入口；macOS 的“在菜单栏显示 MailX”默认开启，用户可以关闭，关闭此图标不影响后台运行。原生菜单提供打开 MailX、写邮件、立即同步、设置、退出 MailX，跟随应用语言。写邮件/设置仅在工作台已订阅动作时可用，避免启动期间丢动作；不提供直接发信操作。

Linux 创建托盘前先初始化托盘后端共用的 AppIndicator 动态库加载器；加载失败只禁用托盘与后台隐藏，不终止主窗口，且本次进程不再重试已失败的加载器。AppImage 显式打包这组动态加载的运行库，不能只依赖主程序的链接依赖扫描。

Linux 的 AppIndicator 对象创建成功不证明有可用宿主。后台操作需要会话 D-Bus 的 `org.kde.StatusNotifierWatcher.IsStatusNotifierHostRegistered` 为真；探测放在 worker，单轮含连接在内最多 750ms，每约 5 秒复查。锁屏探测只查询已有服务，不唤起其他桌面的屏保服务。各请求共用截止时间，锁屏超时仅推迟自动恢复，不影响已确认的托盘状态。托盘单击事件在当前 Linux 后端不可用，所有恢复操作通过菜单提供。宿主消失后恢复可发现窗口但不抢焦点；已知锁屏时延后到解锁，无法确认锁屏状态时保守等待健康探测。用户主动打开不受此限制。

缺少运行库或宿主、创建失败或不可确定时，不允许隐藏最后一个恢复入口；已记住后台偏好则本次重新询问，不静默退出或覆盖偏好。宿主探测不证明图标没有被用户藏入溢出区，应用快捷方式始终是另一恢复入口。Windows 的托盘溢出区、Explorer 重启、Linux 的 GNOME 扩展变化与 Wayland 激活规则需真机验证。

## 应用图标未读角标

macOS 在 Dock 图标（默认开启「在菜单栏显示未读邮件数」时同时在菜单栏常显，关闭该项但后台隐藏 Dock 时改在菜单栏显示）、Linux 在启动器图标、Windows 在任务栏按钮的叠加图标上显示统一收件箱的未读数，Windows 托盘图标另以蓝点提示；数字和设置在核心，桌面在后台按事件重算并合并短时间内的多次变化，主窗口隐藏时照常更新，规则见[应用接口](../contracts/app-api.md#应用图标未读角标)。Windows 的 `set_badge_count` 不生效，改由宿主绘制叠加图标，并在主窗口获得焦点时重新设置。Windows 和有可用托盘的 Linux 桌面共用新邮件追踪与闪烁定时器，每 500 ms 在常态图标和同尺寸透明图之间切换，保留原托盘位置和菜单。浅色和深色图像分别解码并缓存。Linux 的 AppIndicator 后端每次换帧会更新 PNG，优先使用用户运行目录，缺失时使用应用缓存目录。主窗口回到前台后停止，规则见[应用接口](../contracts/app-api.md#托盘图标闪烁)。

Linux 依赖 tao 运行时加载的 `libunity`（Unity LauncherEntry），安装包不携带它；系统缺少该库或桌面不提供 Unity 启动器接口时静默不显示。Tauri 以 `MailX.desktop` 定位启动器条目，与 deb / rpm / AppImage 实际安装的 desktop 文件名是否一致尚待实机核对。

## 安全退出

关窗策略属于 desktop；同步、写回和发送任务仍属于同一个 Rust 核心。隐藏不暂停撤销发送倒计时或已经确认的发送。核心不依赖 Tauri。

明确退出时建立退出代际，先保存并快照可见主窗口与写信窗口的尺寸位置，立即隐藏所有可见窗口（主窗口、独立写信窗口与打印预览窗口；macOS 在存在可见或最小化窗口时同步调用应用隐藏以干净离开全屏空间与前台菜单栏）与系统托盘 / 菜单栏图标（macOS 退出期间不切换 Dock 激活策略，避免后台仅菜单栏模式下退出时 Dock 图标闪现），主窗口不再弹出「正在退出 MailX」进度弹窗，而是在后台静默完成收尾。同时暂停领取新的发件队列项，请求所有写信窗口保存，并等待主窗口刷新防抖布局设置、写出主窗口内写信区的草稿（[发信设计 17.7](sending.md#177-写信打开方式)）及进行中的写操作（只读正文下载不阻塞或取消明确退出）。主窗口在这一轮退出中暂停编辑，按同一代际确认写入完成。已经领取的发送事务继续至结果落盘；所有写信窗口确认关闭且发送空闲后进入不可逆收尾，关闭打印预览窗口并完成 E2EE 同步刷盘与 OAuth 凭据落盘后彻底退出（`RunEvent::Exit` 回写隐藏前的主窗口状态快照，避免插件对隐藏窗口二次采样覆写坐标）。保存失败（含主窗口内写信区写不出草稿，此时写信区保留、提示说明是哪封邮件没保存；或某独立写信窗口写不出草稿）或 30 秒超时立即取消退出，恢复先前隐藏且未进入关闭销毁流程的窗口与托盘图标，并将焦点切至出错窗口（主窗口或失败的写信窗口）展示错误或超时说明，绝不把超时当作放弃草稿。取消后恢复队列领取，迟到的关闭确认不得影响下一轮。

后台退出期间若收到显式用户重开（二次启动单实例唤起、macOS Dock / 原生菜单栏重开、托盘打开、已验证通知点击或 `mailto:`；外部 MCP 调用不会打断或重开退出流程）：在尚未进入不可逆收尾且非更新重启 / 数据目录迁移重启的可取消阶段，立即取消退出、恢复窗口与托盘并继续响应本次打开或 `mailto:`；若已进入不可逆收尾阶段，或当前为已武装的更新重启 / 数据目录迁移重启，则不打断收尾，而是记录退出后重开标记（并保留本次合法 `mailto:` 参数），待旧进程刷盘完毕并释放 `mailx.lock` 后于 `RunEvent::Exit` 自动拉起新实例（仅当下载就绪的更新本身已获授权退出安装或主动更新重启时，才一并安装并重启新版本；未开启退出自动安装时只重启当前版本；Windows 安装器在更新进程内直接拉起新版本时以原有参数重启，不附带此次暂存的 `mailto:`）；若已武装的更新或迁移重启因保存失败或超时取消退出，则同步恢复窗口并将暂存的 `mailto:` 请求重新交回 `mailto::enqueue_or_dispatch` 处理一次，不丢失该次链接。

整应用退出期间不删除空草稿（写信窗口与主窗口内写信区相同），避免另一窗口取消退出时迟到的删除仍破坏数据；隐藏主窗口不影响内嵌写信区；普通写信窗口关闭保留空草稿清理，且没有强制销毁期限。账户移除导致草稿不再存在的强制关闭保留独立路径。更新重启沿用明确退出协调器；取消退出也取消更新重启标记，隐藏不会触发退出时安装。

系统关机、注销、强制终止不能保证运行完整异步退出流程。草稿持续自动保存、发送结果持续落盘，重启按已有协议状态恢复：未开始投递可回队列，可能已送达且无法确认时保留 unknown，不自动重发。后台驻留不提供睡眠中收信、退出后常驻或独立服务。登录启动见下节，IMAP IDLE 的实现边界见同步设计。

实现入口：`desktop/src/lifecycle.rs`、`tray.rs`、`tray_support.rs`、`compose.rs`；前端 `features/lifecycle/`、通用设置和写信窗口关闭协议。接口见[应用 API](../contracts/app-api.md#桌面主窗口关闭与后台运行)。


## 登录自动启动与静默启动

登录自动启动与静默启动已有实现。平台行为、系统策略与异常场景的证据见[验证指引](../development/validation.md#login-autostart)。

设置 → 通用 → 启动提供“开机自启动”与“静默启动”，两项默认关闭。开机自启动指当前用户登录图形桌面后启动 MailX，不是开机前的系统服务。安装、升级、普通启动和设置加载都不创建启动项，只有用户主动开启才写入。关闭时移除当前用户的 MailX 启动项，重复关闭幂等。

开机自启动由系统启动项决定，不保存一个会在下次启动强制重建的 JSON 开关。主窗口通过专用 `autostart_get` / `autostart_set` 查询和操作，重新打开设置、应用重新获得焦点时重读；操作后读回确认，失败也重新读取以反映可能的部分写入。读失败显示状态无法确认并提供重试，不将失败解释为关闭。开发构建、浏览器预览和 `MAILX_DATA_DIR` 隔离配置禁用实际启动项操作。

`general.silentStart` 是普通偏好，默认 false；旧设置补默认，非法存量值只恢复该字段。关闭自启动时静默开关置灰并保留选择，重新开启后继续使用。系统启动项只传固定的 `--mailx-autostart` 参数；只有本次收到该参数、当前启动项仍启用且静默偏好为 true 时才保持主窗口隐藏。手动启动忽略静默偏好，正常显示并聚焦；更新后的主动重启移除该参数。已有实例收到重复登录启动请求不抢焦点，收到普通启动请求则唤回主窗口。

静默启动先隐藏创建主窗口，不经历显示后再隐藏的闪烁；macOS 登录启动关闭框架初始的强制激活动作，手动显示仍显式聚焦。设置与系统状态在 blocking worker 读取，等待首轮托盘检查后才决定是否保持隐藏。macOS 登录启动先以 Accessory 等待偏好与入口就绪，再按设置恢复 Dock 或保留菜单栏入口；Windows 需要成功创建托盘；Linux 还需要首轮 AppIndicator / 桌面宿主检查通过，无恢复入口则显示主窗口，不修改静默偏好。后续托盘宿主消失继续使用现有恢复窗口逻辑。同步、发件队列与 MCP 保持原生命周期。

| 平台 | 当前用户启动项 | 状态与路径处理 |
| --- | --- | --- |
| macOS | `~/Library/LaunchAgents/com.mailxapp.desktop.autostart.plist` | 标准 plist 编码、`RunAtLoad`、绝对可执行文件路径，不配置 `KeepAlive`；读取当前 GUI domain 的 launchctl 禁用状态，只有显式开启才清除该项禁用。运行于安装镜像或非 app bundle 时拒绝注册。 |
| Windows | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `com.mailxapp.desktop.autostart` 值 | 始终只写当前用户，exe 路径加引号并去掉扩展路径前缀；读取 `StartupApproved\Run` 的禁用状态，只在用户显式开启时重新允许。 |
| Linux | `$XDG_CONFIG_HOME/autostart/com.mailxapp.desktop.autostart.desktop`，未设置或非绝对路径时使用 `~/.config` | XDG Exec 参数按规范引用与转义；读取 `Hidden` / `X-GNOME-Autostart-enabled`；AppImage 使用原始 AppImage 路径，不记录临时挂载路径。 |

文件采用同目录临时文件写入、同步后原子替换。只接受固定 bool 输入，不允许前端指定文件、命令或参数；权限与来源校验只向可信 main 开放，composer、正文及 MCP 不可操作。

系统全局策略、macOS 后台项目审批、Linux 桌面环境是否执行 XDG Autostart，仍可能阻止启动，应用的注册查询不能保证系统最终放行。移动 app bundle / AppImage 后需从新位置重新开启以刷新路径；卸载前关闭可移除启动项，直接删除应用可能留下指向旧路径的启动项。

实现：`desktop/src/autostart/`、`autostart.rs`、`lifecycle.rs` 与前端 `autostart-settings.tsx`。

## 系统默认邮件应用与 `mailto:` 唤起

设置 → 通用 → 默认邮件应用提供当前系统默认 `mailto:` 处理器状态检测与一键设置 / 跳转入口，启动时绝不主动弹窗催促修改默认应用。

- **协议声明**：Windows 通过 NSIS `installerHooks`（`desktop/windows/hooks.nsh`）在 `HKCU` 下按微软 Default Programs 规范注册独立 ProgID `MailX.mailto`、`Software\Clients\Mail\MailX\Capabilities\URLAssociations` 与 `Software\RegisteredApplications`（卸载时仅清理自有键，不改动共享的 `Software\Classes\mailto`）；macOS 在 `desktop/Info.plist` 声明 `CFBundleURLTypes`（`mailto`、`Editor`）；Linux 在 `.deb` / `.rpm` 的 `.desktop` 模板（`desktop/linux/mailx.desktop`）声明 `MimeType=x-scheme-handler/mailto;` 与 `Exec={{exec}} %U`，并保留 Tauri 默认模板的 `StartupWMClass={{exec}}`，让 Dock / 任务栏按窗口的 Wayland app_id 或 X11 WM_CLASS（均为 `mailx-desktop`）匹配到该桌面文件和图标（AppImage 包内自带的桌面文件同样由该模板生成）；AppImage 在用户主动点击设置默认时先把 256 px 应用图标写入 `~/.local/share/icons/hicolor/256x256/apps/com.mailxapp.desktop.png`（用户 hicolor 主题已有 `icon-theme.cache` 时，以 `gtk-update-icon-cache --ignore-theme-index` 尽力刷新；没有缓存时不新建，只把 `~/.local/share/icons/hicolor` 的修改时间更新为当前时间，让运行中的 GTK 程序重新扫描。GTK 信任不早于主题目录的缓存并跳过子目录扫描，新建的缓存会挡住其他应用之后放入的图标。失败均忽略），再原子写入 `~/.local/share/applications/com.mailxapp.desktop.desktop`，条目带 `Icon=com.mailxapp.desktop` 与取自 GTK 程序名的 `StartupWMClass`，并对路径执行桌面规范转义（含 `%` 翻倍为 `%%`）。该条目已存在且指向当前 AppImage 时，打包版启动会在后台检查，只补写或修正 `Icon=` 与 `StartupWMClass=` 两行，其余内容（包括用户手工修改）保持不变；图标文件缺失或内容不符时重写图标，不改动系统默认处理程序；指向其他 AppImage 路径的条目仍由设置页提示用户重新设置。
- **状态检测与设置**：主窗口通过 `default_mail_get` / `default_mail_set` 查询与操作，窗口重新获得焦点时自动刷新；macOS 运行时校验 `operatingSystemVersion.majorVersion >= 12` 及 `.app` 安装路径后通过 `NSWorkspace` 检测并触发系统确认框；Windows 只读 `UserChoice\ProgId` 并在用户点击时确保 `HKCU` 注册后打开 `ms-settings:defaultapps`；Linux 经 `xdg-settings` / `xdg-mime` 检测与设置。开发态与 `MAILX_DATA_DIR` 隔离环境禁用实际修改。
- **唤起与防重放**：Windows / Linux 经冷启动 `argv` 与 `single_instance` 捕获 `mailto:`，macOS 经 `RunEvent::Opened` 捕获；`autostart::foreground_environment` 剥离一次性 `mailto:` 参数防止更新器重启重放。`compose.openMode == window` 时在异步任务中调用核心 `parse_mailto_url` 与 `draft_create` 并直接弹出居中独立写信窗口，不把隐藏或最小化的主窗口强行拉至浏览器前（冷启动带 `mailto:` 且具备后台入口时先隐藏创建主窗口，核心初始化失败时自动显露主窗口以展示恢复界面）；`inline` 模式或无可用发信账号 / 链接非法时经 `LifecycleState` 独立有界 FIFO 队列（上限 8 条）唤醒主窗口处理。

实现：`desktop/src/default_mail.rs`、`desktop/src/default_mail/`、`desktop/src/mailto.rs`、`core/src/drafts/mailto.rs` 与前端 `default-mail-settings.tsx`。
