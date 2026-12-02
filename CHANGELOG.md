# Changelog

This file records user-facing changes to MailX, in English and Chinese on the same line. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

- For a user-facing change, add one line under `## [Unreleased]` in the PR, in one of the five categories below (leave out a category with nothing in it). Every entry starts with `- `. Keep the category headings and their order exactly as listed, emoji included: `### 🚀 Feature`, `### ✨ Optimization`, `### 🩹 Fixed`, `### 🔐 Security`, `### 🔄 Changed`.
- Write entries for users, one sentence per line. Do not list tests, CI, refactors or documentation. End with the PR link, for example `- 修复远程图片加载失败后无法重试 ([#25](https://github.com/GuqierMcl/MailX/pull/25))`.
- Write every entry in both languages on one line, separated by ` / `: English first, then Chinese, then the link or reference. Match the wording the app itself uses. Keep the two halves saying the same thing.
- `Changed` covers incompatible behaviour, user-facing data formats, configuration changes and removed features. Improvements that keep behaviour the same go under `Optimization`.
- Document database upgrades, migration numbers and internal schema changes in the [database migration documentation](docs/architecture/database-migrations.md). Put upgrade and rollback steps for users in the [user guide](docs/guides/README.md#upgrading-and-keeping-your-data).
- Prereleases (alpha / beta / rc) never get a section of their own; their release notes come from `[Unreleased]`. A stable release folds all of it into one dated section via `bun run version:bump`.
- Release steps are in [docs/development/release.md](docs/development/release.md).

## [Unreleased]

### 🚀 Feature

- Each sending address can now use its own default template for new mail, replies, replies to all and forwards, falling back to the account's. / 现在可以为每个发件地址单独设置新邮件、回复、回复全部和转发的默认模板，不设置时跟随账号。 ([#289](https://github.com/GuqierMcl/MailX/pull/289))
- Give an alias its own outgoing server, choose where each address saves sent mail, and retry a failed copy from the Outbox. / 可为别名单独设置发信服务器，为每个发件地址选择已发送副本的文件夹，并在发件箱中重试保存失败的副本。 ([#278](https://github.com/GuqierMcl/MailX/pull/278))
- Swipe on inbox messages with a trackpad and choose separate actions for each direction under Settings → Mail → Enhancements. / 收件箱邮件支持触摸板横滑，可在「设置 → 邮件 → 增强」中分别指定左右滑的操作。 ([#281](https://github.com/GuqierMcl/MailX/pull/281))
- Choose whether a conversation shows the newest message at the bottom (the default) or at the top, under Settings → Appearance → Conversations. / 可在“设置 → 外观 → 对话”中选择对话里的最新邮件显示在最下方（默认）还是最上方。 ([#286](https://github.com/GuqierMcl/MailX/pull/286))
### ✨ Optimization

- Values a template filled in now follow new recipients or a new sender even after you edit the message, shown with a faint dotted underline; a value you edit stays yours. Saving a message as a template turns untouched values back into variables. / 模板填入的内容在修改正文后仍会随新的收件人或发件人更新，并带一条淡下划线；你改过的值保持原样。存为模板时，没改过的内容会还原成变量。 ([#287](https://github.com/GuqierMcl/MailX/pull/287))
- Conversations now open at the first unread message, or at the newest one when everything is read, instead of leaving the latest reply below the fold. / 对话形式下打开会话时停在第一封未读邮件，都已读过时停在最新一封，不再停在最旧一封、还要滚到底。 ([#284](https://github.com/GuqierMcl/MailX/pull/284))
- Inbox trackpad swipes now need a deliberate horizontal gesture: sideways drift while scrolling no longer moves rows, and a short flick no longer triggers an action. / 收件箱触摸板横滑现在需要明确的横向手势：纵向滚动时的轻微漂移不再带动邮件行，短促轻扫也不会误触操作。 ([#288](https://github.com/GuqierMcl/MailX/pull/288))

### 🩹 Fixed

- On macOS non-Retina (1x) displays, the message list no longer flickers in font weight when switching messages, and HTML message bodies match the interface text weight. / 修复 macOS 1x 非高分屏上切换邮件时邮件列表字体粗细偶发闪动，以及 HTML 邮件正文相比界面文字偏粗的问题。 ([#282](https://github.com/GuqierMcl/MailX/pull/282))
- Until you change a message, switching the sender brings in that mailbox's default template, and changing the sender or recipients updates the values a template filled in. / 邮件还没改动时，切换发件人会换成该邮箱的默认模板，修改发件人或收件人会更新模板已填入的内容。 ([#280](https://github.com/GuqierMcl/MailX/pull/280))

## [0.6.0] - 2026-12-02

### 🚀 Feature

- Send from any address at a configured domain, set reply-to and automatic Bcc per sending address, see which alias received a message, and add aliases suggested by Sent mail. / 可使用已配置域名下的任意地址发信，为每个发件地址设置回复地址和自动密送，查看邮件发给了哪个别名，并从已发送邮件的建议中添加别名。 ([#273](https://github.com/GuqierMcl/MailX/pull/273))
- Send from your mailbox's aliases: add them under Accounts → Sending addresses, each with its own sender name, reply-to address and signature, and replies automatically use the address the message was sent to. / 支持用邮箱别名发信：在“账号 → 发件地址”中添加，每个别名可以有自己的发件人名称、回复地址和签名，回复时自动使用对方写信给的地址。 ([#266](https://github.com/GuqierMcl/MailX/pull/266))
- Use MCP to move mail between server folders in the same IMAP account, including its Archive folder. / 可通过 MCP 将邮件移到同一 IMAP 账号的服务器文件夹，包括该账号的归档文件夹。 ([#238](https://github.com/GuqierMcl/MailX/pull/238))
- On Windows, the unread count shows on the taskbar button and the tray icon gets a blue dot, following the app icon badge settings. / Windows 上未读数显示在任务栏图标上，托盘图标同时显示蓝点，沿用“应用图标角标”设置。 ([#258](https://github.com/GuqierMcl/MailX/pull/258))
- On Windows, the tray icon can flash when new mail arrives while MailX is in the background; turn it on under Settings → Notifications. / Windows 上可以让 MailX 在后台收到新邮件时托盘图标闪烁，在“设置 → 通知”中开启。 ([#258](https://github.com/GuqierMcl/MailX/pull/258))
- Templates can use variables such as the recipient's name and today's date, filled in as you write, and can carry attachments. / 模板支持收件人姓名、今天日期等变量，写信时自动填入，还可以带附件。 ([#272](https://github.com/GuqierMcl/MailX/pull/272))
- Email templates: save content you write often, apply it in one click while composing, and set a default for new mail, replies and forwards, per mailbox if you like. / 新增发信模板：把常用内容存成模板，写信时一键套用，新邮件、回复和转发可以分别设置默认模板，也可以按邮箱单独设置。 ([#253](https://github.com/GuqierMcl/MailX/pull/253))
- Adjust message, draft, and outbox list spacing with Compact, Default, and Comfortable density modes under Settings → Appearance → Message list. / 在「设置 → 外观 → 邮件列表」新增「列表密度」（紧凑 / 标准 / 宽松），可调节邮件、草稿与发件箱列表的行间距与留白。 ([#251](https://github.com/GuqierMcl/MailX/pull/251))
- Self-hosted Exchange can trust a server certificate the system refuses, and can use an http:// address after confirming. / 自建 Exchange 可以信任系统无法验证的服务器证书，也可以在确认后使用 http:// 地址。 ([#244](https://github.com/GuqierMcl/MailX/pull/244))
- When the system can't verify a mail server's certificate, you can view it and trust it for that account only; you'll be asked again if it changes. / 邮件服务器的证书无法验证时，可以查看证书并只为这个账号信任它；证书变化后会再次询问。 ([#242](https://github.com/GuqierMcl/MailX/pull/242))
- Incoming and outgoing servers can be set to no encryption after confirming, for servers that don't support it. / 收发服务器可以在确认后设为不加密，用于不支持加密的服务器。 ([#242](https://github.com/GuqierMcl/MailX/pull/242))

### ✨ Optimization

- Enrich the upper sky of the Sea horizon ambient scene on the Now page with sky rays, high clouds, daytime gulls and nighttime stars. / 丰富「此刻」页「海面天光」氛围场景的天空构图，新增天光射线、高空流云以及昼间海鸥与夜间星光。 ([#254](https://github.com/GuqierMcl/MailX/pull/254))
- Settings and account windows have a cleaner card layout with visual previews; About opens from the version at the bottom of the sidebar, Signatures moved into Sending, and Security is now Privacy & Security. / 设置与账号窗口改为更清爽的卡片式布局并加入可视化预览；“关于”改从侧栏底部的版本号进入，“签名”并入“发信”，“安全性”改名为“隐私与安全”。 ([#248](https://github.com/GuqierMcl/MailX/pull/248))
- Button hints now appear only after you rest the pointer on a button for a moment, and then show right away as you move along nearby buttons. / 按钮提示改为鼠标停留片刻后才出现，之后移到相邻按钮会立即显示。 ([#252](https://github.com/GuqierMcl/MailX/pull/252))

### 🩹 Fixed

- In background power saving mode, the main window hides immediately while tasks finish and drafts are saved. / 开启后台节能模式后，关闭主窗口会立即隐藏，待任务结束并保存草稿后再释放内存。 ([#275](https://github.com/GuqierMcl/MailX/pull/275))
- Text color in the signature and template editors now shows on the text and in the color picker. / 签名和模板编辑器中设置的文字颜色现在会显示在文字和取色板上。 ([#270](https://github.com/GuqierMcl/MailX/pull/270))
- The assistant now uses the context window reported by the selected model, so it can continue longer conversations on providers with larger windows. Reselect a model you chose earlier to pick up its window. / 助手现在会使用所选模型报告的上下文长度，支持大窗口的服务商可以继续处理较长的对话。之前选好的模型需要重新选择一次才会生效。 ([#257](https://github.com/GuqierMcl/MailX/pull/257))
- iCloud accounts no longer fail to sync with "The mail server returned an unrecognized response." when a folder has no matching mail, such as no flagged messages. / 修复 iCloud 账号在文件夹里没有符合条件的邮件（例如没有旗标邮件）时同步失败、提示“邮箱服务器返回了无法识别的回复。” ([#261](https://github.com/GuqierMcl/MailX/pull/261))

## [0.5.5] - 2026-12-01

### 🚀 Feature

- Move messages to any folder of the same account from the right-click menu, the reading pane or with `V`, with undo; mail in Trash can be moved back to the inbox. / 支持把邮件移到同一账号的任意文件夹（右键菜单、阅读区或按 `V`），可撤销；“已删除”中的邮件可移回收件箱。 ([#234](https://github.com/GuqierMcl/MailX/pull/234))
- Drag files onto a message to attach them, in its own window or in the main window; pictures dropped on the text go where you let go. / 写信时可以把文件拖进来添加为附件，独立窗口和主窗口内写信都支持；图片拖到正文里会插在松手的位置。 ([#232](https://github.com/GuqierMcl/MailX/pull/232))
- Optionally copy incoming verification codes to your system clipboard automatically, including while MailX runs in the background. / 支持开启收到验证码后自动复制到系统剪贴板，MailX 后台运行时也可使用。 ([#228](https://github.com/GuqierMcl/MailX/pull/228))

### ✨ Optimization

- The default sender option "Follow current mailbox" is now "Automatic": in All inboxes and similar views, new mail is sent from the account of the message you're reading, or the account you last sent from. / 默认发件账号的“跟随当前邮箱”改为“自动”：在“全部收件箱”等地方写新邮件时，用正在看的邮件所属的账号，没打开邮件时用上次发信的账号。 ([#233](https://github.com/GuqierMcl/MailX/pull/233))

### 🩹 Fixed

- Fix MailX not reopening on Windows when launched again from the desktop shortcut after its window was closed to the background with "Release UI memory in background" on; the window stayed hidden and the app stopped responding. / 修复 Windows 上开启“后台运行时释放界面内存”并关闭窗口后，再从桌面快捷方式打开 MailX 时窗口不出现、程序无响应。 ([#241](https://github.com/GuqierMcl/MailX/pull/241))
- Fix the unread count staying above zero after marking as read a message you had already read on another device, mostly with Outlook. / 修复把已在其他设备上读过的邮件标为已读后，未读数一直不归零的问题，多见于 Outlook。 ([#240](https://github.com/GuqierMcl/MailX/pull/240))
- Fix messages that failed to send staying in the Outbox with no way to remove them: they can now be deleted together with their draft, and they no longer come back after the message is sent again. / 修复发送失败的邮件一直留在发件箱里、无法删除：现在可以删除（会连同草稿一起删掉），重新发送成功后也不会再出现。 ([#236](https://github.com/GuqierMcl/MailX/pull/236))
- Fix pictures added to a signature showing "Image missing" and not being saved with it. / 修复在签名中插入的图片显示“图片已丢失”，且保存后签名里没有这张图片。 ([#235](https://github.com/GuqierMcl/MailX/pull/235))
- Fix the AI button in the corner covering the attachments of a message written in the main window; it now hides there, and the AI button in the message toolbar or Cmd/Ctrl+J still opens AI. / 修复主窗口内写信时右下角的 AI 入口挡住附件，写信时它不再显示，可以用写信工具栏的 AI 按钮或 Cmd/Ctrl+J 打开 AI。 ([#232](https://github.com/GuqierMcl/MailX/pull/232))
- Fix clicking a system notification not opening MailX on macOS and Windows, and the message not showing when MailX was on the Now page, Drafts or Outbox. / 修复 macOS 和 Windows 上点击系统通知后没有打开 MailX，以及停在“此刻”、草稿或发件箱时点击通知看不到对应邮件。 ([#230](https://github.com/GuqierMcl/MailX/pull/230))
- Fix links in AI replies and summaries doing nothing when they start with http:// or www., and links in the separate compose window's writing help not opening. / 修复 AI 回复和摘要里以 http:// 或 www. 开头的链接点击没有反应，以及独立写信窗口里写作助手回复中的链接无法打开。 ([#227](https://github.com/GuqierMcl/MailX/pull/227))

## [0.5.4] - 2026-11-29

### 🚀 Feature

- Find mail by date from the search bar, calendar or list headings, and combine a date range with keywords. / 支持从搜索栏、日历或列表日期标题按收件日期查找邮件，也可结合日期范围与关键词搜索。 ([#219](https://github.com/GuqierMcl/MailX/pull/219))

### ✨ Optimization

- Redesign multi-turn email conversations as one continuous scrollable stream of auto-sized cards so you can keep multiple replies open side by side, fold long middle runs, expand or collapse all messages, and act on each card directly. / 重构多轮邮件对话为统一单滚动条的自适应高度卡片流，支持同时展开多封往来对照阅读、折叠长对话中间已读消息、一键全部展开或折叠以及单卡快捷操作。 ([#225](https://github.com/GuqierMcl/MailX/pull/225))
- Extras like summaries, date highlights, verification codes and translation no longer stop an email from showing when they fail; the email shows without them, and the error is written to the diagnostic log. / 摘要、日期高亮、验证码、翻译等附加功能出错时不再影响邮件显示，邮件照常显示、只是少了该功能，错误会写进诊断日志。 ([#220](https://github.com/GuqierMcl/MailX/pull/220))
- If translation, summaries, verification codes or dates and to-dos fail while loading, MailX now keeps the mail list and the email on screen instead of asking you to reload. / 翻译、摘要、验证码或日程与待办加载出错时，邮件列表和正在看的邮件照常显示，不再需要重新加载界面。 ([#224](https://github.com/GuqierMcl/MailX/pull/224))

### 🩹 Fixed

- Fix some Chinese emails showing a blank white body when date and to-do highlighting is on; if highlighting ever fails, the email now shows without it. / 修复开启“在邮件正文中高亮日期和待办”时部分中文邮件正文显示为白屏；高亮出错时正文照常显示，只是不高亮。 ([#220](https://github.com/GuqierMcl/MailX/pull/220))
- Fix some Chinese calendar invites making emails fail to open until MailX was restarted. / 修复部分中文日历邀请导致邮件无法打开、只能重启 MailX 才能恢复。 ([#220](https://github.com/GuqierMcl/MailX/pull/220))
- Fix MailX failing every action until restart after an internal error; later actions now keep working. / 修复 MailX 内部出错一次后所有操作都失败、只能重启的问题，之后的操作现在可以照常进行。 ([#221](https://github.com/GuqierMcl/MailX/pull/221))

## [0.5.3] - 2026-11-29

### 🚀 Feature

- Add email signatures with a global signature library (supporting rich text and local inline images), per-account default signature binding in Settings → Signatures, an editable in-body signature block with quick switching in the composer bottom bar, automatic signature switching when changing the sender account, and MCP / AI draft signature selection. / 新增发信签名功能：提供全局签名库（支持富文本格式与本地内嵌图片）、在「设置 → 签名」中为各账号配置默认签名、写信区正文内可编辑签名块与底栏快捷切换菜单、切换发件账号自动联动默认签名，以及 MCP / 内置 AI 创建草稿时的签名选择支持。 ([#212](https://github.com/GuqierMcl/MailX/pull/212))
- Add a native Windows installer for ARM64 PCs, with in-app updates. / 新增 ARM64 Windows 电脑的原生安装包，支持应用内更新。 ([#213](https://github.com/GuqierMcl/MailX/pull/213))

### ✨ Optimization

- Refine the Settings sidebar navigation with softer contrast, a tighter width, and edge-fade scrolling matching the main window sidebar, and show icon + label for the composer's Attach button alongside the signature selector. / 优化设置弹窗左侧导航栏的底色对比、宽度与边缘渐隐滚动，向主界面侧边栏看齐；写信页底栏的附件按钮展开为图标加文字，与签名按钮风格统一。 ([#212](https://github.com/GuqierMcl/MailX/pull/212))
- Give the local MCP bridge its own icon and the name "MailX MCP Bridge" in Windows Task Manager and Explorer. / 本地 MCP 转发程序在 Windows 任务管理器和资源管理器中显示专属图标与“MailX MCP Bridge”名称。 ([#215](https://github.com/GuqierMcl/MailX/pull/215))

### 🩹 Fixed

- Fix message bodies on Windows sometimes being replaced by a "mailx-body.localhost refused to connect" page; a body that fails to load is now reloaded once automatically, then shows a notice with a Retry button. / 修复 Windows 上邮件正文偶尔被「mailx-body.localhost 拒绝连接」页面替换的问题；正文未能加载时会自动重新加载一次，仍失败则显示带「重试」按钮的提示。 ([#216](https://github.com/GuqierMcl/MailX/issues/216), [#217](https://github.com/GuqierMcl/MailX/pull/217))
- Fix installers bundling an unoptimized build of the local MCP bridge; it is now smaller and faster. / 修复安装包内本地 MCP 转发程序为未优化版本的问题，现在体积更小、运行更快。 ([#214](https://github.com/GuqierMcl/MailX/pull/214))

## [0.5.2] - 2026-11-28

### 🚀 Feature

- Detect calendar events and action items from `.ics` invitations, inline body dates/action phrases, and optional built-in AI extraction, with a unified edit-and-confirm dialog supporting native Apple Calendar & Reminders direct write on macOS and `.ics` / clipboard fallback across platforms. / 新增邮件日程与待办识别（覆盖 `.ics` 邀请、正文日期与强待办短语高亮及可选内置 AI 提取），提供统一编辑确认弹层，支持 macOS 原生直写 Apple 日历与提醒事项，并在其他平台或权限拒绝时平滑回退 `.ics` 唤起与复制待办文本。
- Add configurable history sync ranges (global default and per-account override across 30 days, 90 days, 1 year, or all mail), on-demand "Load older" folder backfill, and a quiet title-bar Sync tasks control across IMAP and Exchange (EWS). / 新增可配置的邮件历史同步范围（支持全局默认与单账号覆盖 30 天、90 天、1 年或全部邮件）、文件夹底部「加载更早」按需回填以及标题栏「同步任务」控制入口，覆盖 IMAP 与 Exchange（EWS）。
- Add an optional "Release UI memory in background" setting (off by default) that releases the main window interface when closing to the background or starting silently, keeping only the mail core running. / 新增可选的「后台运行时释放界面内存」设置（默认关闭），关闭主窗口进入后台或静默启动时释放界面资源，仅保留收信与同步内核。
- Add native ARM64 Linux downloads in AppImage, DEB and RPM formats. / 新增 ARM64 Linux 原生安装包，提供 AppImage、DEB 和 RPM 格式。 ([#198](https://github.com/GuqierMcl/MailX/pull/198))

### ✨ Optimization

- Enrich the Now page with four animated fine-line ambient scenes (with automatic time-of-day switching and preview cards in Settings → Now), sharper activity metrics, multi-account unread pills, inline unread quick actions, and floating hover AI prompt suggestions. / 优化「此刻」页面：新增四套精致线条动态氛围场景（支持按时段自动切换并在「设置 → 此刻」中卡片预览）、升级近况指标展示、增加多账号未读入口、未读行就地快捷操作以及悬停浮现的 AI 快捷提问胶囊。
- Show a sharper Sina Mail icon with rounded corners so it matches the other provider icons. / 新浪邮箱改用更清晰的图标并以圆角显示，与其他服务商图标保持一致。 ([#204](https://github.com/GuqierMcl/MailX/pull/204))
- Refine the startup screen with a minimalist breathing brand icon over the native translucent canvas on macOS and eliminate the initial blank frame before the logo appears. / 优化启动加载页，改为在画布与 macOS 原生毛玻璃材质上展示极简呼吸图标，并消除启动首帧显示图标前的空白闪烁。

### 🩹 Fixed

- Fix Sina Mail and similar accounts repeatedly reporting an unrecognized server response because of a folder the server numbers unusually; that folder now syncs normally. / 修复新浪邮箱等账号因服务器对个别文件夹的编号方式特殊而反复提示“邮箱服务器返回了无法识别的回复”的问题，该文件夹现可正常同步。 ([#203](https://github.com/GuqierMcl/MailX/pull/203))
- Fix Sina Mail, 139 Mail and other mail servers that only support older encryption failing with "Could not establish a secure connection" by automatically retrying with the system's encryption. / 修复新浪邮箱、139 邮箱等仅支持旧式加密的邮件服务器提示“无法建立安全连接”的问题，连接时自动改用系统加密组件重试。 ([#201](https://github.com/GuqierMcl/MailX/pull/201))
- Reconcile IMAP flags immediately on manual refresh and IDLE updates, and fetch existing starred messages from before the 30-day sync window. / 修复手动刷新和 IMAP IDLE 推送时跳过标记同步的问题，并补拉 30 天同步窗口之前已有的星标邮件。

### 🔄 Changed

- Use Ubuntu 24.04 as the baseline for x64 and ARM64 Linux packages. / x64 和 ARM64 Linux 安装包的系统基线统一为 Ubuntu 24.04。 ([#198](https://github.com/GuqierMcl/MailX/pull/198))

## [0.5.1] - 2026-11-27

### 🚀 Feature

- The Now page adds "While you were away" and "Clean up" sections, recent attachments fold into one line, and the automatic order now adapts to time and mailbox state. / 「此刻」页新增“你不在的时候”和“一键清理”，最近的附件折叠成一行，自动排列会随时间和邮箱情况调整。 ([#192](https://github.com/GuqierMcl/MailX/pull/192))
- Chat history can be opened from the Now page, and Now has its own page in Settings. / 可以在「此刻」页直接打开历史对话，设置里「此刻」有了自己的页面。 ([#192](https://github.com/GuqierMcl/MailX/pull/192))
- Group messages by date by default, with a switch to turn grouping off and a choice of which day starts the week. / 邮件列表默认按日期分组，可在设置中关闭分组并选择每周第一天。 ([#190](https://github.com/GuqierMcl/MailX/pull/190))
- Now page sections can be hidden for today or for good, and arranged automatically or in a fixed order. / 「此刻」页的模块可以今天先不看或不再显示，并可选择自动排列或固定顺序。 ([#187](https://github.com/GuqierMcl/MailX/pull/187))
- Hover a message in the assistant to see when it was said and copy it; edit one of your messages in place to ask again from there, ask for another version of the last reply, or let a stopped reply keep writing. / 鼠标停在助手对话中的一条消息上可以看到发送时间，也可以复制；自己的消息可以原位编辑后从那里重新提问，最后一条回复可以重新生成，被停止或截断的回复可以继续生成。

### ✨ Optimization

- Show an image warning in the reader when a key image or a substantial share of content images fails, and keep other failures available in image status. / 阅读区仅在关键图片或大批正文配图加载失败时提示，其他失败可在图片状态中查看。 ([#176](https://github.com/GuqierMcl/MailX/pull/176))

### 🩹 Fixed

- Keep the paragraph style button in the composer toolbar from overlapping the bold button in the English interface. / 修复英文界面下写信工具栏的段落样式按钮与加粗按钮重叠的问题。 ([#178](https://github.com/GuqierMcl/MailX/pull/178))

## [0.5.0] - 2026-11-21

### ✨ Optimization

- Use the MailX icon for the Windows installer. / Windows 安装程序使用 MailX 图标。 ([#174](https://github.com/GuqierMcl/MailX/pull/174))
- Show a toast when a manual update check in About confirms that MailX is up to date. / 在「关于」页手动检查更新时，若已是最新版本，会弹出提示。 ([#173](https://github.com/GuqierMcl/MailX/pull/173))
- Show recovery actions in the center of unavailable mail bodies, draft previews and settings pages, and explain failed operations beside the affected controls. / 邮件正文、草稿预览和设置页无法加载时在内容区中央显示恢复操作，局部操作失败时在对应控件旁说明原因。 ([#173](https://github.com/GuqierMcl/MailX/pull/173))
- Settings briefly shows a scrollbar when the menu does not fit, and About follows Notifications in the App group. / 设置菜单放不下时会短暂显示滚动条，“关于”位于“应用”组的“通知”之后。 ([#166](https://github.com/GuqierMcl/MailX/pull/166))
- Update notices explain the next step and, after a successful in-app update, show the installed version with a link to its release notes. / 更新提示说明下一步操作，并在应用内更新成功后显示已安装的版本和对应的更新说明入口。 ([#166](https://github.com/GuqierMcl/MailX/pull/166))
- A brief network drop no longer shows a sync warning: a failure that MailX will retry stays quiet for its first 30 seconds, and problems that need you still appear at once. / 短暂网络中断不再显示同步异常：会自动重试的失败在最初 30 秒内保持安静，需要处理的同步问题仍然立即提示。 ([#161](https://github.com/GuqierMcl/MailX/pull/161))

### 🚀 Feature

- Rest the pointer on the AI capsule (or focus it) to see three suggested questions picked for what is on screen; choosing one asks it right away. / 鼠标停在 AI 胶囊上（或用键盘聚焦）时会升起三条按当前内容挑选的推荐问题，点一下就直接发问。
- Add setup entries for Sina Free Mail, Feishu Mail (China) and Lark Mail (International), each with its official icon, encrypted server settings and client credential guidance. / 新增新浪免费邮箱、飞书邮箱（中国版）和 Lark 邮箱（国际版）独立添加入口，各自显示官方图标、预填加密收发服务器并指引获取客户端凭证。 ([#168](https://github.com/GuqierMcl/MailX/pull/168))
- Use the macOS menu bar or the down-chevron beside Minimize on Windows to access mail and window commands, and open Settings with Cmd+, or Ctrl+,. / macOS 可从系统菜单栏、Windows 可从最小化按钮左侧的下箭头访问邮件和窗口命令，并可用 ⌘, 或 Ctrl+, 打开设置。 ([#171](https://github.com/GuqierMcl/MailX/pull/171))
- Summarize the email you are reading with AI: choose short, detailed or bullet-point summaries in a chosen language from the reading toolbar, keep them on this computer, and optionally summarize every opened email or always summarize mail from chosen senders (off by default). / 阅读邮件时可用 AI 总结：在阅读区工具栏选择简短、详细或要点摘要和输出语言，摘要保存在本机，还可选择自动总结打开的邮件或总是总结指定发件人的邮件（默认关闭）。 ([#164](https://github.com/GuqierMcl/MailX/pull/164))
- Write emails with AI: draft from an instruction, rewrite your text in a chosen style or proofread it, and accept the answer as one undoable edit; quoted originals and pictures are never sent or changed. / 写信时可用 AI 写作：按说明起草，按所选风格改写文字或进行校对，采用后可用一次撤销还原；引用的原邮件和图片不会被发送或改动。
- Choose AI models from the connection’s API or from presets, and distinguish same-name models on gateways such as Magpie by upstream and full ID. / AI 模型可从接口或预设目录选择，Magpie 等网关的同名模型可按上游和完整 ID 区分。 ([#163](https://github.com/GuqierMcl/MailX/pull/163))
- Forwards now carry the pictures inside the original message, not just its files; replies keep a written note of them instead of a broken image. / 转发现在会带上原邮件正文里的图片，而不只是附件；回复里保留图片的说明文字，不再留空。
- Ask the AI assistant about the email you are reading, the emails you selected or the draft you are writing, from a capsule on mail pages and a panel of its own beside the mail. / 邮件页面右下角新增 AI 胶囊，可就正在阅读的邮件、选中的邮件或正在写的草稿向 AI 助手提问，对话在邮件旁单独的对话岛里展开。
- Add a mail_help tool so MCP clients and the AI assistant can ask how a tool works; reading a mail now says whether its text came from the plain-text part or from HTML, the assistant can optionally read the HTML structure (Settings, off by default), a reply draft reports when the quoted original was cut short, and drafts can take inline pictures. / 新增 mail_help 工具，MCP 客户端与 AI 助手可查询各工具的用法；读取邮件会说明文字来自纯文本还是 HTML，AI 助手可选择读取 HTML 结构（设置项，默认关闭），回复草稿会提示引用的原文是否被截断，草稿可添加内嵌图片。
- Keep rotating local diagnostic logs for startup and mail sync, including failures, sync retries and recovery, and selected IMAP counts. / 新增本地轮转诊断日志，记录启动和同步故障、同步重试与恢复及部分 IMAP 响应计数。 ([#158](https://github.com/GuqierMcl/MailX/pull/158))

### 🩹 Fixed

- Stop MCP clients and the AI assistant from changing, deleting or sending a draft that is open in the main window's composer, as for a composer window. / 修复 MCP 客户端与 AI 助手可以修改、删除或发送正在主窗口内写信区编辑的草稿的问题，现与写信窗口一致。 ([#159](https://github.com/GuqierMcl/MailX/pull/159))
- Stop a mailbox whose server never returns message flags (2925) from failing every sync round and eventually being rejected at sign-in; such mails keep their last known read and starred state. / 修复服务器始终不返回邮件标记的邮箱（2925）每轮同步都失败、最终被服务器拒绝登录的问题；这些邮件保留上次已知的已读和星标状态。
- Keep syncing mail and preserve its last known read and starred status when an IMAP server omits some message flags. / 修复 IMAP 服务器漏回部分邮件状态时同步中断的问题，其他邮件可继续同步，受影响邮件保留上次已知的已读和星标状态。 ([#157](https://github.com/GuqierMcl/MailX/pull/157))
- Fix sync errors for empty folders on IMAP servers that omit empty search results. / 修复部分 IMAP 服务器省略空搜索结果时，空文件夹同步报错的问题。 ([#157](https://github.com/GuqierMcl/MailX/pull/157))

### 🔐 Security

- The macOS app is signed with an Apple Developer ID and notarized, so a downloaded copy opens normally; the first upgrade from an earlier unsigned build asks for keychain access once, and later updates do not. / macOS 版使用 Apple Developer ID 签名并公证，下载后可以直接打开；从未签名版本升级时，系统会请求一次钥匙串授权，之后的升级不再询问。 ([#167](https://github.com/GuqierMcl/MailX/pull/167))

### 🔄 Changed

- MCP and AI assistant tools were renamed and some merged (for example search_emails is now mail_search, archive and unarchive are one mail_archive, and the outbox and draft attachment tools are one each); MCP clients must list the tools again and update any saved tool names. / MCP 与 AI 助手的工具已改名，部分工具合并（例如 search_emails 改为 mail_search，归档与取消归档合并为 mail_archive，发件箱与草稿附件工具各合并为一个）；MCP 客户端需重新获取工具列表，并更新已保存的工具名称。

## [0.4.1] - 2026-11-18

### 🚀 Feature

- Add client-specific MCP setup and connection diagnostics for external agents, with guided import where automatic setup is unavailable. / 新增外部智能体的 MCP 专属接入与连接诊断，无法自动接入时提供导入指引。 ([#148](https://github.com/GuqierMcl/MailX/pull/148))
- Let MCP clients inspect mail conversations, find local correspondents and export received attachments. / MCP 客户端可查看邮件会话、查找本机往来联系人并导出收到的附件。 ([#148](https://github.com/GuqierMcl/MailX/pull/148))
- Show the unread count of the unified inbox on the app icon on macOS and Linux, with a switch and a choice of accounts under Settings → Notifications. / 在 macOS 和 Linux 的应用图标上显示统一收件箱的未读邮件数，可在“设置 → 通知”中关闭或选择计入的账号。 ([#152](https://github.com/GuqierMcl/MailX/pull/152))
- The assistant chat shows when the model is thinking and for how long; click "Thought for N seconds" to read its thinking, collapsed by default and also in saved chats. / 助手对话会显示模型正在思考及思考时长，点击“思考了 N 秒”可查看思考过程，默认收起，已保存的对话同样如此。 ([#151](https://github.com/GuqierMcl/MailX/pull/151))
- Choose Split view or Single pane under Settings → Appearance → Message list to see the list and reader side by side or one at a time. / 在“设置 → 外观 → 邮件列表”中选择“分屏视图”或“单栏视图”，让列表和阅读区并排或轮流显示。 ([#153](https://github.com/GuqierMcl/MailX/pull/153))

### ✨ Optimization

- Reuse a fixed local signing identity for macOS development builds so saved Keychain authorization can survive recompilation. / macOS 开发构建复用固定本机签名身份，让已保存的钥匙串授权在重新编译后继续有效。 ([#150](https://github.com/GuqierMcl/MailX/pull/150))
- Assistant replies now show headings, numbered lists with paragraphs and nested items, task lists, tables, strikethrough and code blocks with their language and a copy button, a small sparkle marks where the reply is still being written, and mail and folder cards in replies have a soft background so each reads as one item. / 助手回复现在可以显示标题、带段落和嵌套项的编号列表、任务清单、表格、删除线，以及标明语言并带复制按钮的代码块；正在生成的回复末尾会有一个小星芒标记，回复中的邮件和文件夹卡片带淡底色，一眼能看出是一个整体。 ([#149](https://github.com/GuqierMcl/MailX/pull/149))
- The Now page AI line now picks one thing worth noticing (a quiet inbox, a busy day, mail piled up while you were away, the time of day or a festival) instead of reciting numbers. / 「此刻」页 AI 问候语改为挑一件值得一提的事来说（安静的收件箱、忙碌的一天、离开期间攒下的邮件、时间或节日），不再罗列数字。 ([#147](https://github.com/GuqierMcl/MailX/pull/147))

- Show the title-bar MCP green dot only while a client is connected. / 标题栏 MCP 仅在有客户端连接时显示绿点。 ([#148](https://github.com/GuqierMcl/MailX/pull/148))

- Show matching agent logos in MCP setup, with light and dark theme support. / MCP 接入列表显示对应智能体 Logo，并适配浅深主题。 ([#148](https://github.com/GuqierMcl/MailX/pull/148))

- Show MCP setup and connection errors beside the relevant action with compact feedback that matches the settings page. / MCP 接入与连接错误改为对应操作旁的轻量行内提示，与设置页风格一致。 ([#148](https://github.com/GuqierMcl/MailX/pull/148))

- Improve MCP search with exact sender filters, matching excerpts and recipient summaries, return draft revisions on creation, and support paginated draft lists. / MCP 搜索支持精确发件人筛选、命中片段与收件人摘要，创建草稿时返回修订号，草稿列表支持分页。 ([#148](https://github.com/GuqierMcl/MailX/pull/148))

### 🩹 Fixed

- The assistant now sends a thinking model's reasoning back with later requests in the same chat, as some servers require when thinking is combined with tool calls, and long thinking is no longer cut off after three minutes. / 助手在同一对话的后续请求中会回传思考模型的推理内容（部分服务器在思考配合工具调用时要求如此），较长的思考也不再在三分钟时被截断。 ([#151](https://github.com/GuqierMcl/MailX/pull/151))
- Fixed the Now page AI line often not appearing with models that think before answering (such as DeepSeek); a failed line can now be retried. / 修复了「此刻」页 AI 问候语在先思考再回答的模型（如 DeepSeek）上经常出不来的问题，生成失败时可以重试。 ([#147](https://github.com/GuqierMcl/MailX/pull/147))
- Selecting a provider near the bottom of the add-account list no longer scrolls the entire dialog upward. / 添加邮箱时，选择服务商列表下方的选项不再导致整个弹窗内容上移。 ([#146](https://github.com/GuqierMcl/MailX/pull/146))

## [0.4.0] - 2026-11-17

### 🚀 Feature

- Add a separate self-hosted Exchange account with HTTPS/NTLMv2, server discovery and manual setup, sharing local mail, drafts and the reliable sending queue; thanks to @Arilt for the initial implementation and server compatibility feedback. / 新增独立的自建 Exchange 账号入口，支持 HTTPS/NTLMv2、服务器自动发现与手动配置，复用本地邮件、草稿和可靠发送队列；感谢 @Arilt 的初版实现与服务器兼容性反馈。 ([#143](https://github.com/GuqierMcl/MailX/pull/143), [#141](https://github.com/GuqierMcl/MailX/pull/141))

- The assistant can write the Now page's summary line with your AI model, after you agree once to send mail content to that provider; Settings → Integrations → AI has a new Assistant group to turn it off, pick its model and choose which mailboxes it may read. / 助手可以用你的 AI 模型为“此刻”页面写概述句（首次需同意向该服务商发送邮件内容）；“设置 → 集成 → AI”新增“助手”一组，可关闭助手、选择模型和可读取的邮箱。 ([#138](https://github.com/GuqierMcl/MailX/pull/138))
- Past chats with the assistant are saved on this computer and can be reopened, continued or deleted from the History button in the conversation; Settings → Integrations → AI → Assistant can turn saving off and clear them all. / 与助手的对话会保存在这台电脑上，可在对话页眉的“历史对话”中重新打开、继续或删除；“设置 → 集成 → AI → 助手”可关闭保存并清除全部对话。
- Chat with the assistant on the Now page: it can find, sum up and sort mail, write drafts and send mail, shows what it did with undo for sorting and the mail or folders it mentions as cards you can open, and asks before sending by default; Settings → Integrations → AI → Assistant now also sets what it may do on its own and custom instructions. / 可以在“此刻”页面和助手对话：查找、总结、整理邮件，起草和发送邮件，对话中显示它做了什么、整理可撤销，提到的邮件和文件夹显示为可点开的卡片，发信默认先确认；“设置 → 集成 → AI → 助手”新增可自行执行的操作与自定义指令。 ([#142](https://github.com/GuqierMcl/MailX/pull/142))
- Recipients are suggested from mail already on this computer as you type, and addresses can be dragged or moved between To, Cc and Bcc. / 输入收件人时根据本机已有邮件推荐联系人，地址可在收件人、抄送和密送之间拖动或移动。 ([#144](https://github.com/GuqierMcl/MailX/pull/144))
- Settings → Sending can open compose in the main window's reading pane instead of a new window; hold Shift when clicking to use the other one once. / “设置 → 发信”可让写信在主窗口阅读区中打开（默认仍为新窗口），点击时按住 Shift 可临时改用另一种方式。 ([#144](https://github.com/GuqierMcl/MailX/pull/144))
- Send reminds you once when the message mentions an attachment but none is added. / 正文提到附件却没有添加时，按发送会先提醒一次。 ([#144](https://github.com/GuqierMcl/MailX/pull/144))

### ✨ Optimization

- Show the official Exchange product logo in account setup and account labels. / 在账号添加入口和账号标识中使用 Exchange 官方产品图标。 ([#143](https://github.com/GuqierMcl/MailX/pull/143))

- The compose header is clearer: the sending account shows its name first with the address in small text, the header folds into one line while you write, the quoted original in a reply folds away, and Cmd/Ctrl+Alt+C / B show Cc and Bcc. / 写信信头更清楚：发件账号以名称为主、地址为小字，写正文时信头收成一行，回复引用的原文默认折叠，Cmd/Ctrl+Alt+C / B 显示抄送和密送。 ([#144](https://github.com/GuqierMcl/MailX/pull/144))
- Update checks now start about five seconds after launch and repeat every hour. / 更新检查改为启动约 5 秒后开始，之后每小时检查一次。 ([#139](https://github.com/GuqierMcl/MailX/pull/139))

## [0.3.0] - 2026-11-14

### 🚀 Feature

- Copy recognized verification codes from the message list, reading pane or Windows/macOS notifications; an optional setting under Enhancements moves the email to Trash after a successful copy, with undo, and defaults to off. / 可从邮件列表、阅读区或 Windows/macOS 通知复制识别到的验证码；“增强”新增默认关闭的选项，可在复制成功后将邮件移到已删除并提供撤销。 ([#133](https://github.com/GuqierMcl/MailX/pull/133))

- AI settings: connect model providers (models.dev catalog, OpenAI-compatible and Anthropic-compatible APIs) and choose a default model. / AI 设置：连接模型服务商（models.dev 目录，兼容 OpenAI 与 Anthropic 接口）并选择默认模型。 ([#126](https://github.com/GuqierMcl/MailX/pull/126))
- Translation can use an AI model from AI settings, with its own model choice. / 翻译可以使用 AI 设置里的模型，并可单独选择模型。 ([#127](https://github.com/GuqierMcl/MailX/pull/127))
- Accounts can use any identification color from the system color picker. / 账号标识颜色可以用系统取色器自定义。 ([#129](https://github.com/GuqierMcl/MailX/pull/129))
- Keyboard shortcuts for mail: J/K to move between messages, E to archive, # to delete, S to star, U for read or unread, R/A/F to reply, reply all or forward, / to search and ? to list them all; single-key shortcuts can be turned off in Settings → Keyboard shortcuts. / 邮件键盘快捷键：J/K 切换邮件，E 归档，# 删除，S 加星标，U 标为已读或未读，R/A/F 回复、全部回复或转发，/ 搜索，? 查看全部；可在“设置 → 快捷键”中关闭单键快捷键。 ([#131](https://github.com/GuqierMcl/MailX/pull/131))
- Now, a new page below Compose, greets you and sums up what needs attention, recent verification codes, your inbox with its newest unread messages, activity over the last two weeks and the people you write with most, recent attachments and sync status, all worked out on this computer; MailX now opens on it, and Settings → General can switch back to the inbox. / 新增“此刻”页面（位于“写邮件”下方），向你问好并汇总需要处理的事、最近的验证码、收件箱与最新未读邮件、近两周的收发近况与往来最多的人、最近的附件和同步状态，均在本机计算；MailX 打开时默认显示该页面，可在“设置 → 通用”中改回收件箱。 ([#135](https://github.com/GuqierMcl/MailX/pull/135))

### ✨ Optimization

- When viewing one account's folder or local archive, its name appears in muted text beside the message list heading. / 查看某个账号的文件夹或本机归档时，邮件列表标题旁会以弱化小字显示邮箱名称。 ([#134](https://github.com/GuqierMcl/MailX/pull/134))
- In the collapsed sidebar, the current account is highlighted only by its button background, with the avatar's selection ring removed. / 折叠侧栏中，当前邮箱仅以按钮背景高亮，移除头像选中圆环。 ([#134](https://github.com/GuqierMcl/MailX/pull/134))
- The message list is tidier: a narrow strip holds only the unread dot, and star, read, archive and delete now appear together in the upper right on hover, for every preview setting. / 邮件列表更紧凑：左侧窄条只放未读蓝点，星标、已读、归档和删除在悬停时统一出现在右上角，对所有预览设置都一样。 ([#128](https://github.com/GuqierMcl/MailX/pull/128))
- New appearance setting to show a message's mailbox as a name or a small icon on the sender's avatar. / 新增外观设置：可把邮件所属邮箱显示为名称，或显示为发件人头像上的小图标。 ([#128](https://github.com/GuqierMcl/MailX/pull/128))
- The account page is tidier: a header with the address and sync status, actions in a fixed bar at the bottom, connection details folded away, shorter check results, and a marker in the account list on the account that has a problem. / 账号页更简洁：顶部显示地址和同步状态，操作固定在底部，连接详情默认折叠，验证结果更简短，账号列表会标出有问题的账号。 ([#129](https://github.com/GuqierMcl/MailX/pull/129))

### 🩹 Fixed

- On macOS 26 and later, the window's close, minimize and zoom buttons now use the current system style and sit in the right place. / 在 macOS 26 及更新版本上，窗口的关闭、最小化和缩放按钮改用当前系统样式，并回到正确位置。 ([#125](https://github.com/GuqierMcl/MailX/pull/125))
- In the desktop app, an account dragged in Email accounts stays under the pointer instead of jumping to the window's top-left corner. / 在桌面应用的邮箱账号中拖动账号时，账号会跟随指针，不再跳到窗口左上角。 ([#130](https://github.com/GuqierMcl/MailX/pull/130))

### 🔄 Changed

- MailX opens on the Now page by default, including after upgrading; choose Inbox under Settings → General → Open at startup to keep the old behaviour. / MailX 默认打开“此刻”页面，升级后也是如此；想保持原来的习惯，可在“设置 → 通用 → 启动时打开”中选择收件箱。 ([#135](https://github.com/GuqierMcl/MailX/pull/135))

## [0.2.1] - 2026-11-12

### 🚀 Feature

- Translate the message you are reading in place, keeping its layout, with no setup (Microsoft Translate by default and Google Translate, which use the channels browsers' built-in translators use and are not official services for other apps, so they may stop working) or with a DeepL, Microsoft Translator or Google Cloud Translation key of your own; nothing is sent until you agree and translate. / 在阅读区原位翻译当前邮件并保留版式：无需设置（默认 Microsoft 翻译，另有 Google 翻译，借用浏览器内置翻译的通道，并非正式开放给其他应用的服务，可能失效），也可用你自己的 DeepL、Microsoft Translator 或 Google Cloud Translation 密钥；你同意并点击翻译之前不会发送任何内容。 ([#118](https://github.com/GuqierMcl/MailX/pull/118))

### ✨ Optimization

- In the Unread view, a message you open stays in the list after it is marked read, until you switch mailbox, filter or search. / 在“未读”视图中打开的邮件标为已读后仍留在列表中，直到切换邮箱、筛选或搜索。 ([#122](https://github.com/GuqierMcl/MailX/pull/122))
- Account names in the sidebar get more room: the unread count, refresh button and refresh spinner share one spot at the end of the row again. / 侧栏账号名称可显示得更完整：未读数、刷新按钮和刷新进度重新共用行尾的同一位置。 ([#122](https://github.com/GuqierMcl/MailX/pull/122))

## [0.2.0] - 2026-11-12

### 🚀 Feature

- Quoted earlier messages at the end of a reply are folded behind Show quoted text when MailX recognizes the quoting style; anything else is shown in full as before. / 回复末尾引用的原邮件在 MailX 能识别其引用格式时会收进“显示引用内容”，其余情况仍完整显示。 ([#114](https://github.com/GuqierMcl/MailX/pull/114))
- Messages that are part of a back-and-forth open as a conversation, with your replies included and a switch back to single messages. / 属于多次往来的邮件会以对话形式打开，包含你自己的回复，并可切换回逐封阅读。 ([#113](https://github.com/GuqierMcl/MailX/pull/113))
- After updating, MailX fetches reply information for cached mail and groups it into conversations in the background. / 更新后，MailX 会在后台为已缓存的邮件补取回复信息并整理成对话。
- Right-click a message and choose Show mail from this contact to list that contact's mail, then go back with the back button, Esc or the mouse's back button. / 右键邮件并选择“查看此联系人的邮件”可列出该联系人的邮件，再用返回按钮、Esc 或鼠标后退键返回。 ([#111](https://github.com/GuqierMcl/MailX/pull/111))
- Group a contact's mail into a single row in your inboxes from the right-click menu, and manage grouped contacts under Settings → Contacts. / 可通过右键菜单将联系人的邮件在收件箱中聚合为一行，并在“设置 → 联系人”中管理已聚合的联系人。 ([#111](https://github.com/GuqierMcl/MailX/pull/111))
- Add Outlook.com, Hotmail, Live and Microsoft 365 mailboxes by signing in in your browser, without a password. / 通过浏览器登录即可添加 Outlook.com、Hotmail、Live 和 Microsoft 365 邮箱，无需密码。 ([#107](https://github.com/GuqierMcl/MailX/pull/107))
- Right-clicking a message in the list opens a menu with open, reply, reply all, forward, read and star, archive and delete actions, without opening the message. / 在邮件列表中右键点击邮件可打开菜单，提供打开、回复、全部回复、转发、已读与星标、归档和删除操作，且不会打开该邮件。 ([#105](https://github.com/GuqierMcl/MailX/pull/105))

### ✨ Optimization

- The 139 Mail provider now uses the clean official blue mail icon without the promotional “AI+” badge. / 139 邮箱服务商现使用不含“AI+”推广信息的官方蓝色邮件图标。
- The About page now shows the MailX logo and version, with GitHub, problem-report and feature-request templates, and release history together below the update controls. / “关于”页现展示 MailX Logo 与版本，并在更新设置下方集中提供 GitHub、问题反馈和功能建议模板及发布记录入口。
- Manual retry starts a fresh delivery retry window, and waiting for mailbox authorization preserves queued messages without spending delivery attempts. / 手动立即重试会重新开始投递重试窗口，等待邮箱授权时保留排队邮件且不消耗投递次数。

### 🔄 Changed

- Update checks now stay on, with default-enabled Automatic updates downloading in the background and prompting for a restart or installing on quit; turning it off keeps manual downloads, and previous disabled preferences are preserved. / 更新检查现固定开启，默认打开的“自动更新”会在后台下载并提醒重启或在退出时安装；关闭后保留手动下载，升级时保留原有关闭偏好。
- Account summaries now distinguish password and OAuth credentials while preserving existing password accounts. / 账号摘要现明确区分密码与 OAuth 凭证，并兼容已有的密码账号。

## [0.1.2] - 2026-11-08

### 🚀 Feature

- A Gmail entry, listed first with iCloud second, fills in encrypted IMAP / SMTP settings for @gmail.com and @googlemail.com, with the official bundled Gmail icon and step-by-step app password guidance. / 新增 Gmail 添加入口并排在服务商列表首位、iCloud 第二，为 @gmail.com 和 @googlemail.com 预填加密收发服务器，采用本地打包的官方 Gmail 图标，并提供应用专用密码的分步指引。 ([#100](https://github.com/GuqierMcl/MailX/pull/100))
- Select several messages from the message list to mark them read or unread, star, archive or delete them together, with undo for delete and archive and failed messages kept selected. / 邮件列表支持多选，可一次标为已读或未读、加星标、归档或删除，删除与归档可撤销，没能处理的邮件保持选中。 ([#101](https://github.com/GuqierMcl/MailX/pull/101))

### ✨ Optimization

- Draft previews show saved rich-text formatting and inline images, follow the message theme and update after saving, with file attachments listed separately. / 草稿预览保留已保存的富文本格式和内嵌图片，跟随正文主题并在保存后更新，普通文件附件单独列出。 ([#98](https://github.com/GuqierMcl/MailX/pull/98))
- A refresh button beside the title-bar sidebar toggle refreshes all accounts, with progress shown only for a manual refresh while automatic sync stays quiet. / 标题栏侧栏折叠按钮右侧新增刷新按钮，可刷新全部邮箱；仅手动刷新显示进度，自动同步保持安静。 ([#98](https://github.com/GuqierMcl/MailX/pull/98))
- Message cards show star, read and archive controls in a left column when previews are enabled, with deletion at the upper right, compact controls when previews are off and a subtle hover or focus fade. / 邮件卡片开启正文预览时，星标、已读与归档操作在左侧竖排，删除保留在右上角；关闭预览时保留紧凑布局，悬停或聚焦时以轻微淡入淡出显示操作。 ([#98](https://github.com/GuqierMcl/MailX/pull/98))
- Message cards bring the read-status dot closer to the avatar, and the reading toolbar uses the same empty ring for read messages and blue-dot ring for unread messages. / 邮件卡片收紧状态点与头像的间距，阅读区工具栏使用相同的空环表示已读、蓝点加环表示未读。 ([#98](https://github.com/GuqierMcl/MailX/pull/98))
- The open message, draft or outbox item keeps a clearer selection background in blue or a custom accent across light and dark themes, falling back to blue for colors that make selection hard to distinguish. / 当前打开的邮件、草稿或发件箱项目持续显示更清晰的蓝色或自定义强调色淡底，适配浅深主题，难以区分选中状态的颜色会回退为蓝色。 ([#98](https://github.com/GuqierMcl/MailX/pull/98))

### 🩹 Fixed

- Message-card quick actions fade out after a mouse click when the pointer leaves, while keyboard focus keeps them available. / 修复鼠标点击已读等快捷操作后按钮不再隐藏的问题，移开鼠标即可淡出，键盘聚焦时仍保持可用。 ([#98](https://github.com/GuqierMcl/MailX/pull/98))

## [0.1.1] - 2026-11-06

### 🚀 Feature

- An iCloud Mail entry fills in encrypted IMAP / SMTP settings for @icloud.com, @me.com and @mac.com, with the official bundled Mail icon, app-specific password guidance and separate username settings. / 新增 iCloud 邮箱添加入口，为 @icloud.com、@me.com 和 @mac.com 预填加密收发服务器，采用本地打包的官方 Mail 图标，提供应用专用密码指引与收发独立用户名设置。

### ✨ Optimization

- The macOS MailX menu bar icon is now enabled by default, and iCloud is the first provider in the account setup list. / macOS 默认开启 MailX 菜单栏图标，iCloud 调整为添加账号服务商列表的第一项。
- Collapsing the sidebar now leaves a column of icons with unread counts, tooltips, and menus for More and each account, and the choice is remembered; a narrow window uses the icon column on its own. / 收起侧栏后保留一列图标，带未读数、悬停提示，以及“更多”和各账号的弹出菜单，选择会被记住；窗口较窄时自动使用图标栏。 ([#95](https://github.com/GuqierMcl/MailX/pull/95))
- The sidebar now groups Inbox, Starred, Drafts and Sent across all accounts at the top, with Archive, Junk and Trash under More and each account listed below a row on demand; accounts below start collapsed and still hold all their folders. / 侧栏顶部按类型汇总所有账号的收件箱、星标、草稿和已发送，归档、垃圾邮件和已删除收在“更多”里，并可按账号展开；下方各账号默认折叠，展开后仍是完整的文件夹。 ([#94](https://github.com/GuqierMcl/MailX/pull/94))
- Automatic sync keeps sidebar account rows quiet and unread counts visible; manual refresh shows progress only on the refresh button you use, newly added accounts get a subdued first-fetch hint, and sync problems keep static warnings. / 自动同步时侧栏账号行保持安静并保留未读数；手动刷新只在使用的刷新按钮上显示进度，新接入账号首次获取内容时显示弱化提示，同步问题继续保留静态警示。

### 🩹 Fixed

- Fixed duplicate local and server copies in Sent when QQ Mail rewrites message identifiers or the server copy syncs before sending finishes; existing duplicates are reconciled during sync without sending again. / 修复 QQ 邮箱重写邮件标识或服务器副本先于发送完成同步时，“已发送”中同时出现本机与服务器副本的问题；已有重复项会在同步时重新对账，无需再次发送。

## [0.1.0] - 2026-11-04

### 🚀 Feature

- Settings have a new, off-by-default launch at login and start silently option; start silently only applies when MailX launches at login, and the main window shows when no background entry is available. / 设置中新增默认关闭的开机自启动与静默启动；静默启动仅在登录时自动启动生效，后台入口不可用时显示主窗口。 ([#87](https://github.com/GuqierMcl/MailX/pull/87))
- Local MCP: the AI assistant can send drafts, query, retry and cancel queued sends, and add or remove local file attachments without confirming each message. / 本地 MCP：AI 助手可直接发送草稿、查询 / 重试 / 取消待发送任务，并添加或移除本机文件附件，无需逐封确认。 ([#86](https://github.com/GuqierMcl/MailX/pull/86))
- Local MCP: the AI assistant can set read and starred in bulk, archive or unarchive locally, request a sync, and open a draft for you to check; search accepts starred and local-archive filters, the UI refreshes, and the archive notice can be undone. The existing MCP master switch grants all of this. / 本地 MCP：AI 助手可批量设置已读和星标、本机归档或取消归档、请求刷新邮件，并打开草稿供你检查；搜索支持星标与本机归档筛选，界面同步刷新，归档提示可撤销。现有 MCP 总开关统一开放这些能力。 ([#85](https://github.com/GuqierMcl/MailX/pull/85))
- The MCP settings page moves the program path and connection-info file path into a collapsed Manual setup section, shows paths under your home directory with a `~` prefix, and offers a button to copy the full path; Copy client configuration still copies full paths. / MCP 设置页的程序路径与连接信息文件路径放入默认折叠的“手动配置”，位于主目录内时显示为 `~` 开头的短路径，并提供复制完整路径的按钮；“复制客户端配置”仍复制完整路径。 ([#83](https://github.com/GuqierMcl/MailX/pull/83))
- Local MCP: the AI assistant can now list, read, edit and delete your drafts, including ones you wrote yourself; edits and deletions check the draft version and are refused while you are editing that draft in a compose window. It can also bring MailX to the front and open a message when you ask. / 本地 MCP：AI 助手现在可以列出、阅读、修改和删除你的草稿（包括你自己写的；修改和删除需核对版本，你正在写信窗口中编辑的草稿会被拒绝），并可在你要求时让 MailX 回到前台并打开某封邮件。 ([#81](https://github.com/GuqierMcl/MailX/pull/81))
- Local MCP: when you explicitly ask, the AI assistant can download a message body that is not saved locally yet (without marking it read), create reply, reply-all and forward drafts (drafts only), list folders and search within a folder such as Trash. / 本地 MCP：AI 助手现在可以在你明确要求时下载尚未保存到本机的邮件正文（不会把邮件标为已读）、为邮件创建回复 / 全部回复 / 转发草稿（只创建草稿），并列出文件夹、按文件夹搜索邮件（如“已删除”）。 ([#80](https://github.com/GuqierMcl/MailX/pull/80))
- A new local MCP server, off by default: after you enable it in Settings → MCP and confirm, programs on this computer such as AI assistants can read local mail from all accounts and work with drafts through the bundled `mailx-mcp`. The settings page shows the running state and connected clients and copies the client configuration in one click, and a status icon appears in the title bar while it runs. Tested with two clients on macOS; other platforms and clients are unverified. / 新增本地 MCP 服务器（默认关闭）：在“设置 → MCP”开启并确认后，本机的 AI 助手等程序可通过随应用附带的 `mailx-mcp` 读取所有账号的本地邮件并处理草稿；设置页显示运行状态、当前已连接的客户端，并可一键复制客户端配置，开启后标题栏出现状态图标。已在 macOS 上与两个客户端联调，其他平台与客户端未验证。 ([#78](https://github.com/GuqierMcl/MailX/pull/78))
- Settings navigation is grouped into App, Mail and Integrations, with About pinned at the bottom. / 设置导航按“应用 / 邮件 / 集成”分组，“关于”固定在底部。 ([#78](https://github.com/GuqierMcl/MailX/pull/78))
- The account list has a drag handle on the left, so you can reorder accounts with a mouse, touch or keyboard; the order is stored locally and applied to the sidebar, the composer and related settings lists. / 账号管理列表左侧新增拖动手柄，可用鼠标、触控或键盘调整账号显示顺序；顺序保存在本机，并同步到侧栏、写信和相关设置列表。 ([#72](https://github.com/GuqierMcl/MailX/pull/72))
- You can archive while reading: the message leaves the inbox on this computer only and the server is not touched. Find it under All archived in the sidebar or Archived under an account, move it back any time, or undo from the notice for a few seconds. Archived mail no longer counts towards the inbox unread count. / 阅读邮件时可以归档：邮件只在本机移出收件箱，不改动服务器；在侧栏“全部已归档”或账号下的“已归档”里查看，可随时移回收件箱，归档后几秒内也可在提示中撤销。收件箱未读数不再计入已归档的邮件。 ([#71](https://github.com/GuqierMcl/MailX/pull/71))
- New mail reaches the inbox almost instantly: mailboxes that support IMAP IDLE keep one long-lived connection and sync and notify as soon as mail arrives; mailboxes that do not support it, or where the provider refuses, keep refreshing at the previous interval. / 收件箱新邮件几乎即时到达：支持 IMAP IDLE 的邮箱保持一条常驻连接，有新邮件时立即同步并通知；不支持或被服务商拒绝时仍按原来的间隔刷新。 ([#70](https://github.com/GuqierMcl/MailX/pull/70))
- You can delete while reading: the message moves to Trash, and is permanently deleted after a confirmation when it is already in Trash or the account has no such folder. The delete can be undone from the notice for a few seconds. When the server does not support safe deletion, the message reappears with the reason. / 阅读邮件时可以删除：邮件会移到“已删除”，已在“已删除”中或账号没有该文件夹时会先确认再永久删除；删除后几秒内可在提示中撤销。服务器不支持安全删除时邮件会恢复显示并提示原因。 ([#69](https://github.com/GuqierMcl/MailX/pull/69))
- Search now covers message bodies and attachment names, not just the subject and sender, and highlights the matching text in results. Search runs locally, and bodies you have opened are added to the local index. / 搜索现在会查找邮件正文和附件名，不只是主题和发件人；结果里会高亮命中的那段文字。搜索在本机完成，已打开过的邮件正文会被收进本地索引。 ([#67](https://github.com/GuqierMcl/MailX/pull/67))
- Mail that was just sent and has no copy on the server yet also appears in Sent, where it can be read, replied to, forwarded or removed locally; the Sent list now shows recipients. / 刚发出、服务器上还没有副本的邮件也会出现在“已发送”里，可以阅读、回复、转发或从本机移除；已发送列表改为显示收件人。 ([#65](https://github.com/GuqierMcl/MailX/pull/65))
- You can insert pictures into a message body: pick one from the toolbar, or paste a screenshot. Pictures travel inside the message and nothing is loaded from outside when the recipient opens it. / 写信时可以在正文中插入图片：点工具栏按钮选择图片，或直接粘贴截图；图片随邮件一起发出，收件人打开时不会向外部加载任何内容。 ([#62](https://github.com/GuqierMcl/MailX/pull/62))
- Message list previews load automatically as rows scroll near the visible area, showing (Loading…) meanwhile; previews are fetched in part and do not mark mail as read. / 邮件列表的预览随行滚动到可视区域附近时自动加载，加载期间显示（加载中）；预览使用部分获取，不会把邮件标为已读。 ([#59](https://github.com/GuqierMcl/MailX/pull/59))
- A 139 Mail entry with the provider logo, encrypted server settings filled in, and guidance on enabling an authorization code, its 90-day validity and account eligibility. / 新增 139 邮箱添加入口，显示服务商图标、预填加密收发服务器，并提供授权码开通、90 天有效期与账号资格说明。 ([#55](https://github.com/GuqierMcl/MailX/pull/55))
- The compose window adds and removes attachments with the paperclip or by dropping files onto it; the attachment bar shows names and sizes and warns when the total size or count limit is exceeded, a draft already in the send queue is read-only, forwarding carries the original attachments, and an oversized message rejected by the server gets a clear message. / 写信窗口可添加和移除附件：用回形针按钮选择文件，或把文件拖入窗口；附件栏显示文件名与大小，超出总大小或数量上限时给出提示，已进入发送队列的草稿只读；转发邮件时自动带上原邮件的附件；服务器因邮件过大拒收时给出明确提示。 ([#49](https://github.com/GuqierMcl/MailX/pull/49))
- Closing the main window can run in the background or quit, asks each time by default, and remembers the choice you can change in General settings; supported by the Windows and Linux tray and an optional macOS menu bar item. / 关闭主窗口时可选择后台运行或退出，默认每次询问，可记住选择并在通用设置修改；支持 Windows/Linux 系统托盘与可选的 macOS 菜单栏入口。 ([#48](https://github.com/GuqierMcl/MailX/pull/48))
- When adding an account you can test the incoming and outgoing sign-in before saving, cancel, change settings and test again, or skip the test and continue. / 添加邮箱时可在保存前测试当前收信与发信登录，支持取消、修改后重测，也可跳过测试继续添加。 ([#44](https://github.com/GuqierMcl/MailX/pull/44))
- NetEase 163 / 126 / yeah.net entries with their provider logos, encrypted server settings filled in, and guidance on client authorization codes. / 新增网易 163 / 126 / yeah.net 邮箱添加入口，显示各自的服务商图标，预填加密收发服务器并提供客户端授权码指引。 ([#44](https://github.com/GuqierMcl/MailX/pull/44))
- The macOS main and compose windows use system vibrancy in their sidebar and title bar, following the app theme. / macOS 主窗口与写信窗口的侧栏与标题栏使用系统毛玻璃材质（跟随应用主题）。 ([#43](https://github.com/GuqierMcl/MailX/pull/43))
- Mailbox list content that overflows fades out at the top and bottom edges to show there is more. / 邮箱列表内容超出时，上下边缘渐隐，提示还有更多内容。 ([#43](https://github.com/GuqierMcl/MailX/pull/43))
- Accounts can be removed from this computer, clearing their local mail, drafts and send records; in-flight send protection, credential cleanup retries and compose-window coordination prevent accidental sending or restoring a removed account. / 账号管理支持移除本机账号，清理本地邮件、草稿和发件记录；发送中保护、凭证清理重试和写信窗口联动避免误发或恢复已移除账号。 ([#42](https://github.com/GuqierMcl/MailX/pull/42))
- A QQ Mail / Foxmail entry covering @qq.com, @vip.qq.com and @foxmail.com, with the QQ Mail logo, server settings filled in and authorization-code guidance; account settings verify incoming and outgoing sign-in separately. / QQ 邮箱 / Foxmail 添加入口：支持 @qq.com、@vip.qq.com 和 @foxmail.com，显示 QQ 邮箱图标，预填收发服务器并提供授权码指引；账号设置支持分别验证收信与发信登录。 ([#42](https://github.com/GuqierMcl/MailX/pull/42))
- A local-first desktop mail workspace preview: signs in to IMAP through the account's routing, syncs folders and message headers, and offers a unified inbox with local header search and paging. / 本地优先的桌面邮件工作台预览：经账号路由登录 IMAP，同步文件夹与邮件头，提供统一收件箱、本地头部搜索与分页。
- Message bodies download on demand and are cached and shown in an isolated reading view; read and starred states write back, attachments save, and new mail raises a notification. / 按需下载并缓存邮件正文，在隔离的阅读视图中显示；支持已读 / 星标写回、附件保存与新邮件通知。
- Rich-text composing (Tiptap, local drafts, replies and forwards, a separate compose window), sending over SMTP through the send queue. / 富文本写信（Tiptap、本地草稿、回复与转发、独立写信窗口），经发送队列通过 SMTP 发信。
- English and Chinese UI with a language setting that can follow the system; the main and compose windows switch together, and new notifications and quoted text in new replies and forwards use the chosen language. / 中英文界面与语言设置：支持跟随系统，主窗口与写信窗口同步切换，新通知及新建回复 / 转发的引用使用所选语言。 ([#29](https://github.com/GuqierMcl/MailX/pull/29))
- In-app updates: checked about 30 seconds after launch and every 6 hours afterwards, and automatic checks can be turned off in settings. When a new version exists a title-bar notice appears, and the dialog shows the release notes with options to download and restart now or install on next quit. Links always open in the system browser. / 应用内更新：启动约 30 秒后和之后每 6 小时检查一次新版本（可在设置中关闭自动检查）；发现新版本时标题栏出现提示，弹窗里可以阅读更新说明、下载并立即重启安装，或选择下次退出时安装。链接一律用系统浏览器打开。

### ✨ Optimization

- MCP draft and send results return the sending address directly, and account lists mark the default sending account, so the AI assistant chooses and describes the right mailbox. / MCP 草稿和发送结果直接返回发件邮箱地址，账号列表标明默认发件账号，方便 AI 助手准确选择和说明使用的邮箱。 ([#86](https://github.com/GuqierMcl/MailX/pull/86))
- The MCP settings page is trimmed to the switch, connection state and client configuration; the About page drops the static privacy text and keeps version and update controls. / 精简 MCP 设置页，只保留开关、连接状态与客户端配置；关于页移除静态隐私说明，保留版本和更新功能。 ([#85](https://github.com/GuqierMcl/MailX/pull/85))
- Accounts added through the QQ, NetEase and 139 entries no longer get an identity colour by default; manual IMAP/SMTP accounts still get one automatically, and every entry lets you pick a colour. / 通过 QQ、网易和 139 等服务商入口添加邮箱时默认不设置标识颜色，手动 IMAP/SMTP 仍自动分配颜色，各入口均可自行选色。 ([#66](https://github.com/GuqierMcl/MailX/pull/66))
- Provider icons now use the official original artwork, keeping the full mark and its colours, and QQ Mail uses its mailbox-specific logo. / 邮箱服务商图标改用官方原始素材，保留完整图形与原有配色，QQ 邮箱使用专属邮箱图标。 ([#64](https://github.com/GuqierMcl/MailX/pull/64))
- Avatars use the local cache first after a restart instead of looking online first, and senders confirmed to have no avatar are not looked up again for 24 hours. / 重启后头像优先使用本地缓存，不再先联网查询；确认没有头像的发件人 24 小时内不再重复查找。 ([#60](https://github.com/GuqierMcl/MailX/pull/60))
- The message list uses virtual scrolling and scrolls more smoothly with many messages; reaching the end of the list loads more and Load more still works after a failure. The preview area reserves a fixed height from the message preview lines setting, so every row has the same height and the list no longer jumps while scrolling. / 邮件列表改用虚拟滚动，邮件很多时滚动更流畅；滚动到接近列表末尾时自动加载更多，加载失败仍可点击“加载更多”重试；列表按“预览行数”设置为预览区预留固定高度，每行等高，滚动时不再跳动。 ([#58](https://github.com/GuqierMcl/MailX/pull/58))
- Full-text search indexes existing mail in the background while search remains available. The index grows on disk as more message bodies are cached. / 全文搜索在后台为已有邮件建立索引，期间搜索仍可使用。缓存的正文越多，索引占用的磁盘空间也越多。 ([#67](https://github.com/GuqierMcl/MailX/pull/67))
- MailX releases its local copy of a sent message once the same message appears in the server's Sent folder. / 同一封邮件出现在服务器的“已发送”文件夹后，MailX 会释放本机副本。 ([#49](https://github.com/GuqierMcl/MailX/pull/49))
- The settings dialog shows MailX and the current version in its bottom-left corner, visible on every settings page. / 设置弹窗左下角显示 MailX 与当前版本号，切换设置页时始终可见。 ([#47](https://github.com/GuqierMcl/MailX/pull/47))
- The identity colour picker has a None option with a cross that hides the colour ring and restores the provider icon to full size. / 标识颜色提供叉号“不标识”选项，选择后隐藏颜色圆环，服务商图标恢复完整大小。 ([#44](https://github.com/GuqierMcl/MailX/pull/44))
- The accent Add account button in account settings is labelled Add account instead of appearing as a hint whenever the dialog opens; accounts using a provider icon keep a transparent avatar background with the colour as a thin ring and more space between icon and ring. / 账号管理的强调色添加按钮显示“添加账号”，不再因打开弹窗自动出现提示；使用服务商图标的账号头像保留透明背景，账号颜色仅显示为细圆环，并增加图标与圆环之间的留白。 ([#44](https://github.com/GuqierMcl/MailX/pull/44))
- 163 / 126 / yeah.net use their own provider icons. / 163 / 126 / yeah.net 使用各自的服务商图标。 ([#44](https://github.com/GuqierMcl/MailX/pull/44))
- The Add account button sits at the top right of the account list in the accent colour, and accounts with a chosen provider use its icon by default, which each account's profile can turn off. / 账号管理的添加按钮移至列表右上角并使用强调色；已选择服务商的账号默认使用服务商图标，可在每个账号的资料中单独关闭。 ([#42](https://github.com/GuqierMcl/MailX/pull/42))
- When adding an account or editing its connection, an empty IMAP / SMTP username falls back to the email address. / 添加账号和修改连接时，IMAP / SMTP 登录用户名留空会使用邮箱地址。 ([#40](https://github.com/GuqierMcl/MailX/pull/40))
- The provider picker when adding an account is a single-line list of logo, name and short description, searchable by name, domain and keyword. / 添加账号的服务商选择改为 Logo、名称与短描述的单行列表，支持按名称、域名和关键词搜索。 ([#40](https://github.com/GuqierMcl/MailX/pull/40))
- The settings window opens on General first so the language is easy to change. / 设置窗口默认打开第一项“通用”，便于调整语言。 ([#29](https://github.com/GuqierMcl/MailX/pull/29))
- On macOS all account passwords are stored in one keychain entry, asking for authorization at most once per launch instead of once per account; old entries migrate on first launch and are cleaned up on the next. / macOS 上所有账号密码合并存放在一个钥匙串条目中，启动时最多只需授权一次，不再每个账号一次；旧条目会在首次启动时迁入、下次启动时清理。

### 🩹 Fixed

- Fixed the top shadow and outline of the main content island being clipped. / 修复主界面内容岛顶部阴影与描边被裁切的问题。 ([#84](https://github.com/GuqierMcl/MailX/pull/84))
- Fixed copied MCP client configuration on Windows carrying a `\\?\` prefix that stopped some clients from launching `mailx-mcp`. / 修复 Windows 上复制的 MCP 客户端配置带有 `\\?\` 前缀，导致部分客户端无法启动 `mailx-mcp` 的问题。 ([#83](https://github.com/GuqierMcl/MailX/pull/83))
- Fixed remote image loading state and Retry loading not working while reading a message. / 修复阅读邮件时远程图片的加载状态与“重试加载”无法使用的问题。 ([#78](https://github.com/GuqierMcl/MailX/pull/78))
- Fixed the Linux AppImage quitting at launch because tray libraries were missing; when tray libraries are unavailable the main window is kept and hiding to the background is disabled. / 修复 Linux AppImage 缺少托盘运行库导致启动退出的问题；托盘运行库不可用时保留主窗口并禁用后台隐藏。 ([#74](https://github.com/GuqierMcl/MailX/pull/74))
- Stopped building the background search index during quit so it no longer keeps using the local database after exit. / 退出时停止后台搜索索引建立，避免退出后继续占用本地数据库。 ([258e825](https://github.com/GuqierMcl/MailX/commit/258e825af4ea4b36128709ea6dfa6c5b759aa034))
- Fixed Linux packages depending on system libraries too new for Ubuntu 22.04 to launch. / 修复 Linux 安装包依赖过新的系统库，导致 Ubuntu 22.04 上无法启动的问题。 ([#73](https://github.com/GuqierMcl/MailX/pull/73))
- Fixed italics not slanting in the compose window: the UI font has no italic glyphs and synthesis was previously disabled, and it is now allowed for message bodies only. / 修复写信窗口中斜体不显示倾斜的问题：界面字体本身没有斜体字形，之前被禁止合成，现在只在正文里允许合成斜体。 ([#53](https://github.com/GuqierMcl/MailX/issues/53))
- Quitting now waits for draft saves and sends in progress, and cancels the quit if a save fails or the wait times out, so force-closing no longer loses unsaved content. / 退出时等待草稿保存和正在进行的发送，保存失败或等待超时会取消退出，避免强制关窗丢失未保存内容。 ([#48](https://github.com/GuqierMcl/MailX/pull/48))
- Fixed release notes being replaced with This version has no release notes while an update downloads; they now stay visible during download and retry after a failure. / 修复下载更新时更新说明被错误替换为“没有提供更新说明”的问题，下载完成和失败重试时也持续显示。 ([#46](https://github.com/GuqierMcl/MailX/pull/46))
- Providers that refuse access with an explicit security policy now show a distinct reason and stop automatic retries; after fixing it you can sync manually, keeping the local cache and pending flag changes. / 邮箱服务商明确以安全策略拒绝访问时显示独立原因，停止自动重试；处理后可手动同步恢复，保留本地缓存与待写标记。 ([#44](https://github.com/GuqierMcl/MailX/pull/44))
- Attachments without a file name show a placeholder in the selected language instead of always Chinese. / 没有文件名的附件在英文界面下也按所选语言显示占位名称，不再固定显示中文。 ([#32](https://github.com/GuqierMcl/MailX/pull/32))

### 🔄 Changed

- Installer names follow the system (`MailX_<版本>_macos-arm64.dmg`, `MailX_<版本>_windows-x64-setup.exe`) so you can pick the right download by operating system. / 下载页的安装包文件名改为按系统命名（如 `MailX_<版本>_macos-arm64.dmg`、`MailX_<版本>_windows-x64-setup.exe`），便于直接按操作系统选择。
- 0.1.0-alpha.1 and 0.1.0-alpha.2 have no in-app updater, so you need to download and install a build with the updater once; in-app updates work from 0.1.0-alpha.3 onwards. / 0.1.0-alpha.1、0.1.0-alpha.2 不含应用内更新，需要手动下载安装带更新器的版本一次；自 0.1.0-alpha.3 起支持应用内更新。
- From 0.1.0-alpha.2 the app identifier is `com.mailxapp.desktop`, the user data directory is `MailX` (macOS: `~/Library/Application Support/MailX`, Windows: `%APPDATA%\MailX`, Linux: `~/.local/share/MailX`) and the system credential entry uses the service name `MailX`. Upgrading from alpha.1 does not move the old directory or credentials automatically; move the data and enter each account password or authorization code again. Anyone on alpha.2 or later does not need to migrate again. / 自 0.1.0-alpha.2 起，应用标识为 `com.mailxapp.desktop`，用户数据目录为 `MailX`（macOS：`~/Library/Application Support/MailX`，Windows：`%APPDATA%\MailX`，Linux：`~/.local/share/MailX`），系统凭据条目使用服务名 `MailX`。从 alpha.1 升级时，旧目录中的数据和旧凭据不会自动迁移，需要迁移数据并重新输入各账号的密码或授权码；已使用 alpha.2 或更新版本的用户无需重复迁移。

[Unreleased]: https://github.com/GuqierMcl/MailX/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/GuqierMcl/MailX/compare/v0.5.5...v0.6.0
[0.5.5]: https://github.com/GuqierMcl/MailX/compare/v0.5.4...v0.5.5
[0.5.4]: https://github.com/GuqierMcl/MailX/compare/v0.5.3...v0.5.4
[0.5.3]: https://github.com/GuqierMcl/MailX/compare/v0.5.2...v0.5.3
[0.5.2]: https://github.com/GuqierMcl/MailX/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/GuqierMcl/MailX/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/GuqierMcl/MailX/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/GuqierMcl/MailX/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/GuqierMcl/MailX/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/GuqierMcl/MailX/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/GuqierMcl/MailX/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/GuqierMcl/MailX/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/GuqierMcl/MailX/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/GuqierMcl/MailX/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/GuqierMcl/MailX/releases/tag/v0.1.0
