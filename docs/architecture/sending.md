# 写信与发送设计

本文记录桌面富文本写信、草稿、MIME / SMTP、发送队列、附件、内嵌图片和已发送本机副本的设计与实现。MCP 经同一队列直接发信并管理普通草稿附件，授权规则见[发送与附件工具](mail-send-tools.md)。平台、服务商、真实输入法与 HTML 呈现的验证范围统一见[验证指引](../development/validation.md)。

本文记录当前发信行为与历史实施拆分；带日期的实施 / 测试记录只证明当时列出的范围，不表示所有后续改动和平台均已验收。详细证据见[验证指引](../development/validation.md)。可靠性语义的总纲仍在[同步与发信](mail-sync.md#5-本地草稿与可靠发送)，本文给出细节，两者冲突时同步修订；后续设计仍可演进。

2026-10-25 文本适配补充：写信、草稿、发件箱、发送状态、工具栏、读屏提示和系统通知已接入中英文资源。本文中的中文界面文案是示例，实际使用当前界面语言；邮件原文、用户输入、日期格式和协议前缀沿用原行为。语言来源、已有草稿及提示的生命周期规则见[中英文文本适配](internationalization.md)，接口与验证见[应用 API](../contracts/app-api.md)和[验证指引](../development/validation.md#2026-10-25-中英文文本适配)。

## 1. 功能范围

| 包含 | 暂缓 |
| --- | --- |
| 新建、回复、全部回复、转发 | 第 14、15 节仍暂缓的格式；网盘链接（第 16.10 节，仅规划） |
| 富文本正文（Tiptap，见第 14 节；原纯文本正文已被取代）；收件人补全、主窗口内写信（第 17 节） | 签名（第 17.9 节）、多身份 / 别名 |
| 本地草稿，编辑时自动保存 | 草稿同步到服务器草稿箱 |
| 发送队列、撤销发送、定时发送、离线排队 | 延迟通知（稍后提醒） |
| 写信附件与转发原邮件普通附件（第 16 节） | 回复 / 转发保留原邮件的内嵌图片 |
| 工具栏插入、粘贴与拖入图片、`cid:` 内嵌发送、等比缩放（第 16.11 节） | 图片裁剪、替换与对齐 |
| 本地已发送副本、按发件地址选择服务器副本文件夹与 IMAP APPEND | 生产 OAuth 服务商接入 |

SMTP 连接器已支持显式 OAuth 凭证的 XOAUTH2，且不向 PLAIN / LOGIN 回退；密码凭证继续使用原有认证机制。OAuth token 在连接前经账号内刷新协调器取得，认证和后续回复均避免持久化服务端回显的 bearer 内容；现有 TLS、路由、信任和 DATA 后不自动重发规则保持适用。生产 OAuth 注册表为空，当前添加账号流程仍只开放密码类认证，不能据此宣称任何 OAuth 服务商可用。

转发包含正文、原邮件的普通附件和正文里引用的内嵌图片：附件在创建草稿时预填，内嵌图片复制为草稿自己的内嵌记录并换用新的 Content-ID，两者都可自行移除。回复与回复全部不重新发送图片，引用里保留替代文字。超限时保留草稿与附件并阻止发送，用户删减后可发送，详见第 16.8 节。

## 2. 写信窗口：独立窗口

### 调研

| 客户端 | 新邮件 | 回复 / 转发 | 能否弹出为新窗口 |
| --- | --- | --- | --- |
| Apple Mail | 独立窗口 | 独立窗口 | 本身即窗口 |
| Thunderbird | 独立窗口 | 独立窗口 | 本身即窗口 |
| 经典版 Outlook | 独立窗口 | 默认在阅读窗格内联 | 可逐封弹出；有"回复与转发在新窗口打开"设置 |
| 新 Outlook / Outlook 网页版 | 主窗口内 | 阅读区内联 | 可逐封弹出；未查到"总是新窗口"设置 |
| Spark Desktop | 主窗口内 | 主窗口内 | 可弹出；有"总是在新窗口打开写信"设置 |
| Gmail 网页版 | 右下角浮动面板（非模态） | 内联 | 可弹出 |

规律：传统桌面客户端以独立窗口为主；Web 出身的现代客户端默认在主窗口内编辑，但都是**非模态**的（内联区或浮动面板），并都提供"弹出到新窗口"。没有主流客户端用遮挡主窗口的模态弹窗写信。

来源（2026-10-23 查阅）：[Spark Desktop 多窗口](https://sparkmailapp.com/help/sending-emails/multi-window-support-in-spark-desktop)、[Outlook 回复与转发](https://support.microsoft.com/en-us/outlook/reply-to-or-forward-an-email-message)、[Outlook 网页版回复设置](https://support.microsoft.com/en-us/office/reply-settings-in-outlook-on-the-web-3adc2c37-ee1e-46f5-98bb-1f0fb02003b3)、Thunderbird 帮助中心的写信窗口说明。Apple Mail 与 Gmail 为常见行为，未逐项查证当前版本。

### 取舍

| | 独立窗口 | 主窗口内（非模态） | 主窗口模态弹窗 |
| --- | --- | --- | --- |
| 写信时参考其他邮件 | 可以，两窗并排 | 受阅读区占用影响 | 不行，被遮挡 |
| 同时写多封 | 自然支持 | 需要标签或切换 | 不支持 |
| 权限隔离 | 可按窗口单独授权（见下） | 与主窗口共享全部权限 | 同左 |
| 实现成本 | 多窗口外壳、标题栏、生命周期 | 需要在岛内设计第二种布局 | 低 |
| 资源 | 每个窗口一个 WebView，首次打开要加载前端 | 无额外 | 无额外 |

模态弹窗直接排除：挡住阅读、易被 `Esc` 误关，也与"画布 + 岛"的设计语言冲突。

### 决定

- **桌面端使用独立窗口**：新建、回复、全部回复、转发都在新窗口里写。理由是参考原邮件、多封并行和按窗口最小授权；这也符合用户的习惯判断。
- **写信组件与宿主无关**：同一个 `Composer` 组件既可以挂在独立窗口里，也可以挂在主窗口的岛内。以后 Web 宿主（无法开系统窗口）和"在阅读区内快速回复"选项复用它，设置"写信打开方式：新窗口 / 主窗口内"见第 17.7 节（默认新窗口）。
- 打开速度和内存占用**实现后实测**，不预设数字；首次打开明显偏慢时，再评估预创建一个隐藏的写信窗口。

### 窗口行为

- 窗口标签为 `composer-{draftId}`，一份草稿最多一个窗口；再次打开同一草稿时聚焦已有窗口。
- 入口：导航顶部的"写邮件"、阅读区工具栏的回复 / 全部回复 / 转发、`Cmd/Ctrl+N`、草稿列表的“继续编辑”、命令面板的“写邮件”（规则见[界面设计](ui-design.md#命令面板)）。
- 外观沿用画布与岛：自有标题栏（窗口标题为邮件主题，空时为"新邮件"），macOS 红绿灯照常；内容是一个岛，上方为发件账号、收件人、抄送 / 密送（默认收起）、主题，下面是富文本编辑区与其上方的格式工具栏（见第 14 节），底部为发送按钮、丢弃和保存状态（见下）。
- 默认尺寸约 760×680，最小 520×420，第一次在主窗口正中弹出：主窗口或所在显示器可用工作区较小时按可用空间缩小，四周留 24 逻辑像素边距，但不小于最小尺寸；已开着写信窗口时每多一个就从正中错开 32 逻辑像素（8 级后循环），始终夹在主窗口所在显示器的可用工作区（`work_area`，避开系统菜单栏、Dock 与任务栏）内。这只是初始位置，窗口可照常拖动和缩放；不记忆尺寸。
- 关闭（系统关闭按钮、自绘关闭按钮、Cmd+W）：
  - 空白草稿（无收件人 / 抄送 / 密送，主题与正文只有空白）：删除并关闭，不询问。
  - 内容与打开窗口时相同且草稿不是为本窗口新建的（从“草稿”列表重新打开）：直接关闭，不询问。
  - 其他情况弹出“要保存这封草稿吗？”（“保存后可以在‘草稿’中继续编辑。”），按钮“不保存”（最左）、“取消”、“保存草稿”（默认焦点）；`Esc` 等于取消。保存草稿：写出后关闭，保存失败时询问“仍要关闭（丢失未保存的修改）/ 取消”。不保存：新建的草稿（写邮件 / 回复 / 转发，宿主 URL 带 `fresh=1`）删除；已有草稿用打开时的内容覆盖回去（取最新 revision），**绝不删除已有草稿**。取消：窗口保持打开。
  - “丢弃”在内容非空时需要确认，行为不变。
  - 底栏左侧是保存状态，右侧依次为“丢弃”和“发送”（最右）。
  - 保存状态为 `idle`（不显示）/ `saving` / `saved` / `failed`：打开任何草稿（新建或重新打开）都从 `idle` 开始，用户改动之前什么都不显示；保存超过约 400 ms 才显示“正在保存…”，更快的保存直接显示“已保存”；内容重新变为空白（无收件人、主题和正文都为空）时回到不显示，因为空白草稿不保留、关闭时删除；失败显示“保存失败”和文字按钮“重试”（再次触发保存，关闭时对失败保存的处理不变）；草稿已进入发送队列只读时显示“已在发送队列中”，不显示保存状态。状态元素保持 `role="status"` / `aria-live="polite"`，并预留固定宽高，出现与消失不会推动右侧按钮；淡入在减少动态效果时关闭。自动保存节奏（约 1 s 防抖）不受影响。
- 关闭主窗口按“每次询问 / 后台运行 / 退出”偏好处理。后台隐藏不关闭写信窗口；明确退出时先保存草稿并等待已开始的发送事务，失败或超时则取消退出，见[后台运行设计](desktop-lifecycle.md)。

**已实现（步骤 4a，宿主与客户端层；界面见步骤 4b）：**

- `composer_open { draftId }`（仅 main）：草稿必须存在；已有 `composer-{draftId}` 窗口则取消最小化并聚焦，否则新建。窗口加载 `index.html?composer={draftId}`，CSP 不变、不需要 `frame-src`；macOS 为 Overlay 标题栏、隐藏标题与红绿灯位置，Windows / Linux 为 `decorations(false)`（与 main 共用 `window_chrome::style_builder`）；尺寸以 760×680、最小 520×420 为首选，主窗口外框或所在显示器可用工作区比它小时按可用空间缩小到留出 24 逻辑像素边距（不低于最小尺寸）；位置取主窗口外框的中点，已开启的写信窗口数每多一个错开 32 逻辑像素（8 级后循环），并夹在主窗口所在显示器的可用工作区（`work_area`，避开系统菜单栏、Dock 与任务栏）内；只设初始位置，窗口保持可移动、可缩放；窗口状态插件只记 main（过滤其余标签）。`on_navigation` 只放行应用页面来源并沿用正文链接拦截。
- 关闭：写信窗口的系统关闭请求被拦截，宿主发送带 generation 的 `mailx://composer-close-requested`；保存或明确放弃后调用 `composer_close`，取消调用 `composer_cancel_close`。普通关闭不再超时强制销毁。主窗口按[后台运行设计](desktop-lifecycle.md)询问、隐藏或退出，隐藏不影响写信窗口。明确退出先暂停领取新的发送项，等待写信窗口保存及已经开始的 SMTP 事务结束；保存失败或用户取消会中止退出，30 秒未完成也取消退出并提示，不强制丢弃草稿或中断 SMTP。
- 与设计的差异：尺寸与位置按主窗口外框的物理像素与缩放换算成逻辑像素，多显示器与缩放下的真实效果待实机验证；`composer_close` 的 `force` 参数保留在契约里但宿主不区分。关闭时“保存失败是否仍关闭”的询问和空草稿自动删除属于前端，已在 4b 实现（见下）。
- 写信窗口不读邮件正文：回复引用和转发内容由核心在创建草稿时生成并写入草稿，所以写信窗口不需要正文相关命令，也没有正文 iframe。

**已实现（步骤 4b，前端界面；自动与手动验证范围见[验证指引](../development/validation.md)）：**

- 写信窗口页面 `ComposerApp` 复用主窗口同一个 `TitleBar`；`Composer` 与宿主无关。保存：停止输入约 1 秒后写出，同一时刻只有一个保存在途，期间的新修改在其后以新 revision 再发；每次都带上次保存的 `expectedRevision`；`conflict` 时重新加载核心里的草稿并提示（本地未保存的修改不合并、不覆盖）；`draftLocked`（含 `mailx://drafts` 的 `locked` 事件）时转只读；`unlocked` 时重新加载，`deleted` 时显示“草稿已不存在”。无效地址不写入草稿（核心会整份拒绝），保留为错误标签并阻止发送。
- 关闭：收到 `composer-close-requested` 后按“窗口行为”处理；收到带 generation 的 `app-closing` 后尝试保存，保存成功才确认关闭。写出失败先取消整应用退出，保留编辑器并提供重试、明确放弃或取消。`app-close-cancelled` 使该轮迟到的保存结果不能关闭窗口。第二次点击发送成功后立即关闭窗口。“丢弃”在内容非空时要确认。
- 转发附件由第 16.8 节的核心预填，写信窗口从 `Draft.attachments` 显示附件，不需要自行读取原邮件或显示旧方案的“不随转发发出”提示。
- 发信凭证不可信或缺失时，发送按钮第一次点击就拒绝并说明，不进入待确认。
- 与设计的差异：窗口原生标题只设置了 `document.title`，宿主没有 `set_title` 命令；点收件人标签可把它放回输入框修改。

### 发件账号

默认用触发写信时的上下文账号：回复 / 转发用原邮件所属账号；在某个账号的文件夹里新建时用该账号；在统一收件箱等跨账号视图新建时用设置中的默认发件账号（`compose.defaultAccountId`）；未设置（设置界面显示为“自动”）或该账号已删除时，阅读区打开着邮件则由前端传该邮件所属账号，否则由核心选上次发信的账号（`outbox` 中最新一条非 `canceled` 队列项的账号，撤销发送不算），从未发过信时用最早添加的账号（按创建时间、id 排序）。`layout.accountOrder` 只控制界面显示顺序，不参与默认发件账号选择。可以在窗口里改选。账号有别名时，发件人选择的是“账号 + 地址”，回复与转发自动匹配原邮件发到的别名，规则见[邮箱别名](identities.md)。

每个账号有自己的**发件人名称**（`senderName`），即收件人看到的名字，如"张三"；它和账号名称（给自己看的标签，如"工作邮箱"）不同，单独保存。发件人名称属于账号资料：在账号管理弹窗的资料里直接编辑并自动保存，添加账号第 3 步（命名）也填写。留空时 `From` 只有地址。改名称不影响已入队的快照。

## 3. 发送按钮：两步确认

不弹确认框。发送按钮本身分两步：

1. **待发送**：按钮显示"发送"（选择定时发送时间后显示"定时发送"）。第一次点击先校验（至少一个收件人、所有地址可解析、账号可用；若设置了定时时间，还会核对时间仍在未来且不超过一年）。校验失败只标出字段，按钮不变。
2. **待确认**：校验通过后立刻写出未保存内容，按钮经过渡动画（宽度与颜色，约 200ms）变为"确认发送"（主题为空时为"无主题，确认发送"；定时发送时分别为"确认定时发送"与"无主题，确认定时发送"）。屏幕阅读器通过 `aria-live` 听到"再次按下以确认发送"或"再次按下以确认定时发送"。
3. **发送**：第二次点击后立即入队，关闭写信窗口。

约束：

- **防双击**：进入待确认后约 200ms 内的点击无效，双击不会直接越过确认。
- **自动退回**：约 4 秒内没有第二次点击、内容有任何修改、按 `Esc` 或窗口失焦，都退回"发送"。
- `Cmd/Ctrl+Enter` 同样需要按两次。
- 系统要求减少动态效果时不播放动画，防双击间隔保留。
- 入队请求携带进入待确认时已保存的 `expectedRevision` 和一个新的 `clientMutationId`；版本冲突时退回并加载最新草稿。

两步按钮是写信窗口的防误触交互。MCP / Agent 的直接发信不经过此按钮，核心核对宿主授权、账号范围、草稿版本和幂等键，复用同一冻结与入队流程；见[发送与附件工具](mail-send-tools.md)。

## 4. SMTP 会话

### 实现：手写会话，lettre 只做 MIME

第 2 步实现在 `core/src/smtp/`（`mod.rs` 会话、`reply.rs` 回复解析与脱敏、`message.rs` MIME、`plan.rs` 失败映射；登录计划在 `accounts/sync_plan.rs` 的 `AccountService::smtp_plan`，紧挨 IMAP 的 `sync_plan`）。

**没有使用 lettre 的 `AsyncSmtpConnection`，改为手写最小客户端**（EHLO / STARTTLS / AUTH PLAIN、LOGIN / MAIL / RCPT / DATA / RSET / QUIT，含多行回复解析和点填充）。原因：

- lettre 的连接把流放进内部 `BufReader<AsyncNetworkStream>`，`starttls` 只接受它自己的 `TlsParameters`，TLS 由 lettre 的 rustls / native-tls 特性完成，等于绕开 `net::upgrade_tls`，IMAP 与 SMTP 就有两套证书验证；启用 lettre 的 TLS 特性还会引入第二套 TLS 依赖。
- 探针阶段的换流方案要求在 `220` 之后从内部缓冲读取器里取回底层流，并确认缓冲区为空；lettre 不暴露这一点，无法做 STARTTLS 注入防御。
- `connect_with_transport` 的 EHLO 与 `send` 把 MAIL / RCPT / DATA 合并为一次调用，拿不到 354 与"正文开始"标记之间的钩子，也不能逐个收集 RCPT 拒绝。

`lettre` 现在是 `mailx-core` 的普通依赖，仅启用 `builder`（`default-features = false`）：用于 MIME 构造、RFC 2047 编码和 `Address` 解析；不启用 `smtp-transport`、`tokio1` 或任何 TLS 特性，不通过 `lettre` 引入 TLS 依赖（系统 TLS 仅由 `core/src/net/` 的通用协商回退按需使用，见[连接 TLS 实现](provider-compatibility.md#7-连接-tls-实现)）。`rcgen` 仍只是开发依赖。

### 会话与探针结论（保留的探针证据）

原探针（直连 / SOCKS5 / HTTP CONNECT、不回退直连、STARTTLS 与隐式 TLS 经 SOCKS5）已由正式测试取代并删除 `smtp_probe.rs`；代理与 TLS 假件移入 `core/src/net/test_support.rs`，假 SMTP 服务器在 `core/src/smtp/fake_server.rs`（仅测试编译，只监听回环地址：127.0.0.1，主机有 IPv6 回环时同一端口也监听 ::1，测试按证书名 `localhost` 连接时不必先等 ::1 被拒）。

### 会话步骤

1. 按账号路由 `net::connect`。465 端口立即升级 TLS（默认 rustls；服务器与 rustls 没有共同的协议参数时，整个连接改由系统 TLS 重试一次，见[连接 TLS 实现](provider-compatibility.md#7-连接-tls-实现)）。
2. 587 端口：读问候语、`EHLO`，服务器必须声明 `STARTTLS`，否则失败（`tlsUnavailable`），绝不明文继续。只有用户为该账号显式选择不加密（`none`）时，读问候语、`EHLO` 后直接认证，不发 `STARTTLS`。发 `STARTTLS` 后，从包装器的共享槽里取出底层流，用 `net::upgrade_tls_on` 升级后放回，再发一次 `EHLO`（若服务器与 rustls 没有共同的协议参数，同样经 `net::with_tls_fallback` 从建连和明文阶段改用系统 TLS 重试一次）。这样 IMAP 和 SMTP 只有一套证书验证；换流的实现：会话持有 `BufReader<BoxedStream>`；收到 `220` 后检查读缓冲为空（非空说明有人在明文里抢跑，按 `protocol` 永久失败，不丢弃也不重放），再 `into_inner()` 取出底层流交给 `net::upgrade_tls_on`，用结果建立新的读取器并重新 `EHLO`；握手前学到的能力一律丢弃。测试用 `TlsSource::Test`（仅 `#[cfg(test)]`，对应 `net::upgrade_tls_with`）注入测试 CA；生产只有 `TlsSource::Platform`，没有任何跳过验证的开关。
3. 认证前核对凭证的受信端点（协议、主机、端口、TLS、用户名）：在建立登录计划时完成（`smtp_plan`，`TrustEndpoint::mail("smtp", ...)`），不符时返回永久失败，**不打开任何连接**。会话按服务器声明选用 `AUTH PLAIN`（优先）或 `LOGIN`；没有声明可用机制为 `authUnavailable`。
4. 服务器声明了 `SIZE` 且快照超出时，在 `MAIL FROM` 之前失败。
5. `MAIL FROM`，然后逐个发 `RCPT TO` 并记录每个地址的结果。只要有一个被拒，就 `RSET` 并整体失败，返回全部被拒地址，**不只发给部分收件人**。
6. `DATA` 收到 354 后，先调用并等待调用方传入的 `DataStarted` 钩子（第 3 步在这里提交 `data_started_at`），成功后才写出正文和结束符；钩子失败则不发任何正文字节并断开，按"正文开始前"的临时失败返回（`dataMarkFailed`）。正文做 CRLF 规范化（裸 LF / CR 都转为 CRLF）和点填充，由会话自己完成并有测试。
7. 收到最终回复：250 记为 `accepted` 并保存回复码；明确的 4xx / 5xx 记为 `failed`；超时、断线或无法解析的回复记为 `unknown`。
8. `QUIT` 尽力而为，失败不影响已记录的结果。

超时按 RFC 5321 的建议上限设置（`Timeouts`，可注入）：问候与各命令 5 分钟、`DATA` 到 354 为 2 分钟、写正文每 16 KiB 一段且 2 分钟内没有任何字节被写出即失败（无进展超时，不设总时长；见第 16.6 节）、正文结束符之后的回复 10 分钟，以减少 `unknown`；连接沿用 `CONNECT_TIMEOUT`。日志只记录阶段、回复码和脱敏错误，从不输出 AUTH 或 DATA 内容。会话本身不写日志；服务器回复文本只保留回复码和脱敏文本（控制字符含 CR / LF 变空格、折叠空白、回显的密码替换为 `[redacted]`、最多 200 字符）。

### 会话结果（`SmtpOutcome`）

| 结果 | 含义 | 第 5 节处理 |
| --- | --- | --- |
| `Transient(原因)` | 正文开始前：连接失败（含 TLS 握手完成前连接被关闭或重置）、代理失败、超时、网络中断、任意 4xx、握手前的协议错误、`dataMarkFailed`、凭证库暂不可用 | 回到 `queued`，退避重试 |
| `Permanent(原因)` | 正文开始前：5xx、`authRejected`、`tlsVerification`、`certificate`（系统拒绝服务器证书，可在账号设置中查看并信任）、`tlsUnavailable`、`authUnavailable`、`messageTooLarge`、`protocol`（含 STARTTLS 后的明文注入）、`credentialUntrusted`、`credentialMissing`、`invalidMessage` | `failed` |
| `RecipientsRejected(列表)` | RCPT 有拒绝：已 `RSET`，未进入 DATA，列表含每个被拒地址与回复码 | `failed`，附全部被拒地址 |
| `Accepted(码, 文本)` | 正文后 2xx | `accepted` |
| `RejectedAfterData(码, 文本)` | 正文后 4xx / 5xx | `failed`，不自动重试 |
| `Unknown(超时 / 断线 / 回复无法解析)` | 正文后没有可用的最终回复，包括写正文时出错 | `unknown`，永不自动重发 |

与设计的差异与限制：

- **代理认证失败与其他代理错误不区分**：`net` 目前把 SOCKS5 / HTTP CONNECT 的失败都报为 `NetError::Proxy(字符串)`，没有结构化原因，所以会话一律按临时失败（`proxy`）处理；第 3 步若要对代理认证失败给出永久失败，需先让 `net` 报告结构化原因。
- `AUTH` 回复 4xx 视为临时服务器错误，5xx 为 `authRejected`。OAuth 账号刷新后的新 token 仍被 5xx 拒绝时记为 `signInRequired`（提示用户重新登录）；领取后才发现需要重新授权也记为可重试的 `signInRequired`。
- `EHLO` 使用地址字面量 `[127.0.0.1]` 作为客户端标识，避免泄露本机主机名；未支持 `SMTPUTF8`，非 ASCII 的信封地址在第 1 步校验时已被拒绝，MIME 必须是纯 ASCII（由 lettre 对非 ASCII 内容做 QP / base64），否则 `invalidMessage`。
- 没有实现 PIPELINING；命令逐条等待回复，以便逐个记录 RCPT 结果。
- 服务器声明 `SIZE` 时，MAIL FROM 附带 `SIZE=` 并在发送前比较；比较的是 MIME 字节数，未计点填充后的开销。

## 5. 状态与重试

状态沿用[发信状态机](mail-sync.md#5-本地草稿与可靠发送)：`queued → sending → accepted / failed / unknown`，另有 `canceled`。细化如下：

| 发生在 | 情况 | 结果 |
| --- | --- | --- |
| 正文开始之前 | 网络错误、超时、代理暂不可达、任意 4xx | 回到 `queued`，按退避自动重试 |
| 正文开始之前 | 5xx、认证失败、证书验证失败、代理认证失败、缺 STARTTLS、凭证需重新确认、超出 SIZE | `failed`，不自动重试 |
| 正文开始之前 | RCPT 有被拒地址 | `failed`，附全部被拒地址 |
| 正文开始之后 | 明确的 4xx / 5xx 最终回复 | `failed`，不自动重试，可由用户重新发送 |
| 正文开始之后 | 没有最终回复 | `unknown`，永不自动重发 |

- 正文开始之前，服务器还没收到任何内容，所以自动重试不会造成重复发送。退避为 30 秒、1、2、5、10 分钟，之后每 30 分钟一次；超过 24 小时转为 `failed`（`retryExhausted`）。应用启动、手动"立即重试"时立即尝试。
- 每次尝试用**当时**的账号路由与凭证；快照只固定内容，不固定路由。
- 账号被删除，或地址 / 服务器来源已被替换时，未发出的队列项转为 `failed`（`accountChanged`），需要用户确认后重新发送，因为快照里的发件人可能已不对应当前账号。
- 同一账号的队列串行发送，每次发送开一个独立连接，和同步、标记写回互不共用。

### 重启恢复

- `sending` 且没有正文开始标记：证明服务器未收到内容，回到 `queued`。
- `sending` 且有正文开始标记：转为 `unknown`。
- `queued`（包括撤销等待期内或定时发送尚未到点时被关闭的）：启动后继续按 `not_before` 排队等待或立即发送已到期的定时邮件，并在发件箱中可见。

### 定时发送

- 写信底栏在签名按钮右侧提供定时发送图标按钮，支持动态预设时间与自定义日期 / 时间，仅修改写信区定时状态而不直接发出；确认定时发送后经同一入队流程写入 `outbox.scheduled_at`（RFC 3339 UTC，须在未来且不超过 366 天）。
- 定时邮件的 `not_before` 直接等于 `scheduled_at`，不再叠加 `undo_send_seconds`；冻结 MIME 的 `Date` 头按 `scheduled_at` 对应的本地偏移写入。
- 仍处于发件箱活动状态（`queued` / `sending` / 未处理的 `unknown`）的草稿不在界面草稿列表重复显示；在发件箱里取消定时（`outbox_cancel`）后会重新出现在草稿箱中。MCP 的草稿分页接口继续返回已锁定草稿（`locked: true`）。
- 到点前可在发件箱查看只读正文与附件预览，并执行重新编辑（取消队列并打开草稿）、取消定时（退回草稿）、立即发送（`outbox_send_now`：清除 `scheduled_at`、把冻结 MIME 的 `Date` 头改写为当前时间、重置 `not_before` 并唤醒 worker）或删除（`outbox_delete`：原子删除排队项、草稿与快照）。若操作时 worker 已领取并进入 `sending`，均返回 `alreadySending`。
- 定时发送由本机发件箱 worker 执行，不依赖第三方服务器：到点时需保持 MailX 运行（可最小化到后台）；若当时未运行，将在下次启动时自动发出。

### `unknown` 的处理

写信内容保持锁定，界面说明"服务器可能已收到这封邮件"。提供三种选择：

- 在已发送中按 Message-ID 查到时显示"已在已发送中找到"，并允许标记为已发出。
- "标记为已发出"。
- "确认未发出，重新发送"：创建一次新的尝试，沿用同一 Message-ID，方便收件方去重。

### 第 3 步的实现（`core/src/send/`、`core/src/storage/outbox.rs`、`core/src/accounts/outbox.rs`）

- OAuth 发送在领取队列项与增加 `attempts` 前取得有效 token；需要重新授权或授权网络暂时不可用时保持 `queued`，记录 `authorizationRequired` / `authorizationUnavailable` 并等待唤醒或有界重试，不消耗 SMTP 尝试次数。只在该账号确有到期项时才检查授权，退出暂停领取期间不刷新 token；凭证缺失、无法解码或不再受信记为 `authorizationRequired`，只有本机存储 / 凭据库暂时故障或授权服务网络不可用才记为 `authorizationUnavailable`。领取后才发现需要重新授权的竞态按可重试失败处理，不让邮件永久失败。恢复授权会发出解除阻塞事件，授权等待时长不计入已开始的 24 小时重试预算。用户主动“立即重试”会重启该预算；明确重新发送创建新行，启动恢复保留原窗口及未结束的授权暂停时段。预检使用账号自身投递通道的授权：Microsoft Graph 账号检查 Graph 授权，其余账号检查 SMTP 授权；Graph 账号没有 SMTP 端点，不能因此被判为需要重新授权。因授权暂停的项保留 `queued` 且没有 `nextAttemptAt`，发件箱据其 `error` 显示原因。
- **每账号一个串行 worker**（`send::worker::OutboxManager`）：循环为“取下一项并解析登录计划（持锁、短事务）→ 不持锁发送 → 短事务记录结果”。启动时、新入队、撤销、立即重试、账号连接更新时唤醒；没有到期项时睡到最早的 `max(not_before, next_attempt_at)`，最长睡 60 秒（系统时钟被调整时不会长期滞留）。账号被删除时 worker 退出。
- **竞争点是一条带条件的 `UPDATE`**：worker 的 `queued → sending` 与 `cancel` 的 `queued → canceled` 都带 `WHERE state = 'queued'`，同一行只能有一个成功；输家得到 `alreadySending`（撤销时已在发送）或 `conflict`（已处于其他状态）。取走时 `attempts` 加一。
- **`DataStarted` 钩子**在 `spawn_blocking` 里写 `data_started_at`，提交后才返回 `Ok`；写失败或该行已不是 `sending` 时返回 `Err`，会话按 `dataMarkFailed` 在正文前停止。
- **结果映射**（`send::schedule`）：`Transient` → `queued`，`next_attempt_at = now + 30s / 1m / 2m / 5m / 10m，之后每 30m`（以第 n 次尝试失败计）；首次实际投递时开始 `retry_started_at`，扣除授权阻塞时段后的重试预算超过 24 小时时转 `failed`，原因码 `retryExhausted`（保留最后一次的服务器回复文本）。`Permanent`、`RecipientsRejected`（全部被拒地址写入 `last_error.rejected`）、`RejectedAfterData` → `failed`；`Accepted` → `accepted`；`Unknown` → `unknown`（原因码 `unknown`，文本为 `timeout` / `connectionLost` / `malformedReply`）。凭证未受信或缺失、认证被拒都是 `Permanent`，不会空转重试。
- **账号变更**：每次取项之前，把信封发件人与当前账号地址（大小写不敏感）不同的 `queued` 项转为 `failed`（`accountChanged`）；取项后若登录计划里的地址又变了，同样失败。只改服务器、用户名、路由或凭证的更新不使项失败，下一次尝试直接用新的计划。账号被删除时队列随外键级联删除（草稿同理）。
- **与第 2 节原文的差异**：`DraftLocked` 用单独的错误码，而不是复用 `conflict`；`drafts` 删除也被锁拒绝。重启恢复在 `MailxCore::open` 里于任何 worker 启动前完成，并为每个变化发出 `Outbox` 事件。
- **`unknown` 的处理**：`resolve_unknown(MarkSent)` 把该行变为 `accepted`（`accepted_at` 为标记时间，无服务器回复，草稿删除）；`Resend` 在同一事务里插入一行新 `queued`（相同 Message-ID、MIME、信封，`attempts` 0，`first_queued_at` 为现在，立即可发），并把旧行标记 `resolution = 'resent'`、`superseded_by` 指向新行。已标记的 `unknown` 不再算“存活”，不锁草稿、不出现在默认的发件箱列表。同一 `clientMutationId` 重放返回同一结果，换一种处理方式返回 `conflict`。`failed` 项的“重新发送”就是对可编辑的草稿再次 `queue_send`，生成新的 Message-ID。

## 6. 撤销发送

- 设置项 `compose.undoSendSeconds`，可选 0 / 5 / 10 / 20 / 30 秒，**默认 0（立即发送）**，与默认发件账号一起放在设置弹窗新增的"发信"页。
- 入队时记录 `notBefore = 入队时间 + N 秒`，等待期间仍是 `queued`。
- 写信窗口在第二次点击后总是立即关闭。主窗口显示提示："正在发送"；N > 0 时显示"将在 N 秒后发送 · 撤销"。**已实现（4b）**：toast 为“将在 N 秒后发送”加“撤销”按钮（N 从 `notBefore` 与当前时间之差向上取整开始，每秒按同一时刻递减倒计时，归零后由后续的“正在发送…”状态收起；基于墙上时钟而非 toast 的悬停暂停计时；N = 0 不显示这条），随后“正在发送…”“已发送”；失败显示“发送失败：<当前语言的受控原因>”、`unknown` 显示“可能已发送，需要确认”，二者带“查看”并在发件箱标出；撤销成功后重新打开写信窗口，`alreadySending` 提示“已开始发送，无法撤销”。上述为中文示例，新提示和系统通知按生成时的有效语言显示；已出现的 toast 沿用原语言，切换不重发提示或重置撤销倒计时。发送成功显示"已发送"，失败或 `unknown` 时提示并在发件箱中标出；主窗口不在前台时，经现有通知通道发系统通知。
- 撤销调用 `outbox.cancel`：仍是 `queued` 时转为 `canceled`，草稿回到可编辑状态并重新打开写信窗口。已开始发送时返回 `alreadySending`，提示"已开始发送，无法撤销"。

## 7. 草稿

- 草稿只存在本地，不同步到服务器草稿箱。
- 编辑时防抖保存（停止输入约 1 秒），每次保存 `revision` 加一；`expectedRevision` 不匹配报 `REVISION_CONFLICT`，加载最新版本由用户处理，不静默覆盖。
- 草稿字段：账号、类型（新建 / 回复 / 全部回复 / 转发）、来源邮件、收件人 / 抄送 / 密送、主题、正文（核心净化的 `body_html` 加由它生成的只读 `body_text`，见第 14 节）、`In-Reply-To`、`References`、时间戳、revision。
- 回复与转发的草稿由核心生成：
  - **收件人**：回复优先 `Reply-To`，否则 `From`；全部回复再加原 `To` 和 `Cc`，去掉自己的地址并去重。
  - **主题**：加 `Re:` / `Fwd:`，已有 `Re:`、`RE:`、`回复：` 等前缀时不重复添加。
  - **引用**：回复在空段落、日期和发件人之后接引用块；转发在空段落和头部块之后接原文。优先使用已缓存 HTML，经发信白名单降级；没有 HTML 时按行转义为段落。规则见第 14 节“回复与转发”。
  - **会话串联**：`In-Reply-To` 取原 `Message-ID`，`References` 取原 `References` 再接上原 `Message-ID`。头部同步不读 `References`，所以从缓存的原始 MIME 中取；尚未下载时，核心不在创建草稿的调用里下载，而是返回 `bodyNotCached`，由调用方先下载正文再重试（实现与本节原文的差异，原因是创建草稿保持纯本地、无网络）。
- **再次编辑（Edit as New）**：`drafts_create_from` 的 `kind` 也接受 `new`，表示以指定邮件为蓝本创建一封全新的新邮件草稿（不新增数据库迁移，落库草稿仍为 `new`）。保留原邮件的收件人（To / Cc，以及原始 MIME 或本机已发送副本信封中的显式 Bcc，包括账号自己的地址）、原主题（不加 `Re:` / `Fwd:`）与原正文（不包引用块、不加转发头）；不写 `In-Reply-To` / `References`，发送时生成全新的 `Message-ID`。同时支持服务器同步的邮件与本机已发送副本（`local-sent:`，见第 9 节）。正文从缓存 HTML 经专门的 `Mode::EditAsNew` 还原 MailX 受控内联样式（文字色与高亮色板、字体、字号、居中和右对齐、段落缩进与首行缩进）为编辑器 `data-*` 属性，其余仍按写信白名单清洗；原普通附件与内嵌图片按转发路径复制（内嵌图换用草稿自己的 Content-ID），附件来源记为 `user` 而不是 `forwarded`。创建时默认不叠加新建邮件默认模板和默认签名（调用方显式指定时仍生效），`untouched_fingerprint` 置空，避免被当作空白新邮件或自动套模板；发件地址优先匹配原邮件 `From` 所属本账号主地址或别名，否则用账号默认地址。界面入口：正文右键菜单、邮件列表行右键菜单（均在回应组末尾）；已发邮件（已发送文件夹、本机已发送副本或发件人为本账号地址）还在阅读区工具栏和卡片底部快捷栏显示，收到的其他邮件只收在工具栏 `···` 更多菜单；命令面板（`Cmd/Ctrl+K`）提供当前邮件的「再次编辑」。MCP 与内置助手的 `draft_reply` 增加 `mode: "editAsNew"`。
- 空白草稿不出现在草稿列表（`draft_list` 过滤），核心启动时删除没有活动发送项的空白草稿（崩溃遗留）。
- 草稿与发件箱列表支持统一多选（复用 `useItemSelection` 与右侧 `SelectionSummary`）：标题行“选择”或 `Cmd/Ctrl` / `Shift` 单击行进入选择态（支持 `Shift` 连选、`Cmd/Ctrl+A` 全选与 `Esc` 退出，切换账号范围自动退出）。草稿支持确认后批量删除（逐封调用 `drafts_delete`，已在发送队列中被 `draftLocked` 锁定的保持选中并提示）；发件箱按状态支持批量取消排队/定时（`outbox_cancel`）、批量立即发送/重试（`outbox_send_now` / `outbox_retry_now`）以及批量删除未发送项（`outbox_delete`，自动保护跳过 `sending` 与 `unknown` 项）。
- 核心对每次草稿变更发出 `DraftChanged`：`created`、`updated`、`deleted`，以及队列的 `locked` / `unlocked`；主窗口据此刷新草稿列表，并在所选草稿被删除时清除选择。
- 已被 `accepted` 的草稿从草稿列表移除；`failed` 后回到可编辑；`unknown` 期间锁定。草稿被删除（用户删除、发件箱删除失败项、或因 `accepted` 删除）时，同一事务删除它名下的 `failed` / `canceled` 行：草稿不在就无法再编辑重发，留着只会成为删不掉的失败项。
- 导航新增本地"草稿"，以及仅在有未完成队列项（`queued`、`sending`、`failed`、`unknown`）时出现的"发件箱"。草稿在岛内列出，阅读区显示预览和"继续编辑"；发件箱的项目在阅读区显示状态和可用操作。**已实现（4b）**：两个视图的行与阅读区见[界面设计](ui-design.md#主窗口的写信入口草稿与发件箱)；发件箱操作为 `queued` → 撤销（成功后重新打开写信窗口）/ 立即重试（仅在已安排下次重试时）、`failed` → 编辑并重新发送（打开草稿）/ 删除（确认对话框，连同草稿删除；草稿已不存在的旧失败项只删这一行）、`unknown` → 标记为已发出 / 确认未发出，重新发送（确认对话框）；失败项若同一草稿已有更新的非失败项（已重新发送），不再列出。`mailx://outbox` / `mailx://drafts` 事件使对应查询失效；系统通知点击携带的 `outboxId` 会选中发件箱项。
- 主窗口的草稿预览按富文本显示已保存内容，保留标题、强调、列表、引用、对齐、文字颜色、高亮和本地内嵌图片；普通附件的名称和大小单独显示。预览跟随正文主题设置，保留“继续编辑 / 删除”，收到草稿保存事件后更新；写信窗口尚未保存的输入不会提前出现在预览中。
- 草稿预览复用发信端 `email_document` 的受限格式转换与阅读端净化，通过主窗口专用的 `drafts_prepare_body` 创建绑定草稿账号和版本的令牌，再由 `mailx-body` 提供 opaque sandbox 文档与本地图片。链接沿用阅读端的点击打开与右键菜单（打开 / 复制真实链接）流程，不授予写信窗口外链或正文权限；不加载远程图片。草稿版本改变、删除或账号移除会令旧正文和资源绑定失效，读取不修改草稿。接口、错误及生命周期见[应用 API](../contracts/app-api.md#按需正文与外链)；平台验证范围以[验证指引](../development/validation.md)为准。

## 8. 邮件构造

- 使用 `lettre` 的 `builder` 生成 MIME（`core/src/smtp/message.rs`，纯函数 `build`）：处理中文主题和地址的编码，拒绝头部注入；构造器自己也拒绝任何头部值里的控制字符（含 CR / LF），不依赖第 1 步的校验已通过。至少需要一个收件人（`draft.recipients`）。
- 头部：`Date`（本地时区；lettre 只能输出 UTC，所以在构造后用 `Date` 头的预编码值替换为本地偏移，格式为 RFC 2822）、`Message-ID`、`From`、`To`、`Cc`、`Subject`、`In-Reply-To`、`References`、`MIME-Version`。正文为 `multipart/alternative`（先 UTF-8 纯文本、后 UTF-8 HTML），传输编码由库按内容选择，见第 14 节。
- `Message-ID` 由我们生成，形如 `<uuid@发件地址的域名>`，入队时保存，供 Sent 对账、串联和 `unknown` 处理使用。
- `Message-ID` 的域名取自发件地址，保留原大小写；`In-Reply-To` / `References` 必须是空格分隔的 `<local@domain>` 令牌，否则拒绝。
- 不添加 `User-Agent` / `X-Mailer`，避免暴露客户端与版本。
- 信封：`MAIL FROM` 为账号地址，`RCPT` 为 To + Cc + Bcc 去重。**Bcc 只进信封，不写入发出的头部。**
- 地址规则：第 1 步的本地校验器（`valid_address`）保留为准，因为它比 lettre 的解析更严格（lettre 接受带引号的本地部分和国际化域名）；构造器另外要求 lettre 也接受该地址，两者都通过才生成。因此没有用 lettre 的 `Address` 替换本地校验器。
- 入队时固定快照：MIME 字节、信封和 Message-ID 与队列项一起持久化，之后每次尝试都发送同一份字节，不重新生成。有附件时正文外层改为 `multipart/mixed`，快照改存 blob 文件，见第 16.5、16.6 节。

## 9. 已发送副本

原则：**服务器没有副本时保留本机副本，服务器对上后释放本地快照**。需要 MailX 写入副本的条件见第 9.10 节。保存与匹配见第 16.7 节；列表与阅读区的展示方案于 2026-10-30 确认（9.1–9.8），实现差异见 9.9。各平台与服务商的实际验证范围见[验证指引](../development/validation.md#22-已发送文件夹中本机副本的-macos-用户手测)。

- 发送被接受（`accepted`）后，入队时固定的 MIME 快照、信封、Message-ID 和接受时间留在本地，作为这封信的本地已发送副本。它不依赖服务商是否保存已发送，也不需要额外网络操作。快照保留到与服务器副本对上为止，之后释放（见下一条与第 16.7 节）；信封、Message-ID 等元数据一直保留。
- 在本账号当前来源的目标文件夹（默认按已发送角色）中找到匹配身份时，本地副本记为"服务器已有"（写入 `server_copy_message_id`），列表只显示服务器那封，并释放本地 MIME 快照。原生 `Message-ID` 优先；服务商改写标识时，由[邮箱服务商兼容层](provider-compatibility.md)校验原始标识作为补充证据，不按主题或时间猜测。服务商不保存已发送或证据不足时，快照继续保留。
- 撤销、失败和未处理的 `unknown` 队列项不是已发送副本，留在发件箱里；用户把 `unknown` 标为已发送（`resolution = 'markedSent'`）后与 `accepted` 同等对待。

### 9.1 哪些算本机副本

满足以下全部条件的 outbox 行，在列表和阅读区里作为"仅本机"的已发送邮件出现：

- `state = 'accepted'`（含 `markedSent`）；
- `server_copy_message_id IS NULL`，即尚未在服务器上对上；
- `deleted_locally_at IS NULL`，即用户没有从本机移除；
- 快照仍在（`snapshot_released_at IS NULL`）。

不往 `messages` 表插行：该表是服务器镜像，`uid` 与 `folder_id` 非空，同步按 UID 删除远端已不存在的邮件、标记按 UID 写回，本机副本混进去会被误删或误写。本机副本只在查询时合并。

### 9.2 补充字段（迁移 v18）

- outbox 新增 `preview`（纯文本前 200 个 Unicode 字符，与 `EmailSummary.preview` 同规则）与 `attachment_count`（普通附件个数，不含内嵌图片），在入队冻结（`commit_send`）时写入。
- 已有行由非 SQL 的启动外迁从快照补齐，与 v14 的快照外迁同一模式，可重复执行；快照已释放的行留空，它们本就不会显示。
- 列表所需的主题、收件人（`recipients_preview`、`recipient_count`）、接受时间、账号和 Message-ID 已在 outbox 中，列表查询不解析 MIME。

### 9.3 列表

- **出现范围**：查询范围包含该账号"已发送"角色的文件夹时合并本机副本——按文件夹查看该文件夹，或按 `folder_role = sent` 跨账号查看。其他文件夹、收件箱与统一收件箱不出现。
- **合并方式**：存储层在同一 SQLite 里对 `messages` 与 outbox 做 `UNION ALL`，两边投影成相同的列；排序时间对本机副本取 `accepted_at`，沿用现有 `(receivedAt DESC, id DESC)` 游标，翻页跨两张表连续。
- **ID**：本机副本的邮件 ID 为 `local-sent:<outbox id>`，与服务器邮件 ID 不会冲突；所有按邮件 ID 的命令按前缀分流。
- **状态与筛选**：本机副本恒为已读、无星标、`pendingChanges = false`、`bodyState = ready`（快照在本地）；"未读""星标"筛选不含它们，"有附件"按 `attachment_count > 0` 判断。
- **搜索**：对本机副本的主题与 `recipients_preview` 做与现有头部搜索相同的参数化 LIKE 子串匹配，不进 FTS、不搜正文。
- **计数**：本机副本不计入未读数。
- **标识**：行上一个淡色图标，Tooltip"仅在本机，服务器上暂未找到副本"。
- **显示收件人**：已发送角色文件夹（含 `folder_role = sent`）里的列表行显示"致：收件人"而不是发件人，服务器同步来的已发送邮件同样适用。`EmailSummary` 新增 `to`（最多 3 个地址与总数），服务器邮件取自已有的 `messages.to_addresses`，本机副本取自 `recipients_preview` / `recipient_count`。

### 9.4 阅读

- `emails_get` 遇到 `local-sent:` 时从快照解析出 `EmailDetail`（发件人、收件人、抄送、主题、日期、Message-ID 与附件列表），`accountId` 为发件账号，`folderId` 为该账号已发送角色文件夹（没有时为空）。
- 正文走现有的 `render(raw)` 与隔离阅读流程，输入换成快照；`cid:` 内嵌图片从同一份 MIME 取，自己发出的图片在这里可见。远程图片策略与普通邮件相同。
- 保存附件复用 `attachment_content(raw, index)`。
- 回复、回复全部、转发用快照拼出 `(detail, raw)`，交给现有的 `create_draft_from_localized`；转发同样预填原附件（第 16.8 节）。
- 已读、星标按钮隐藏；没有移到其他文件夹的操作。

### 9.5 从本机移除

- 新增命令移除本机副本：写入 `deleted_locally_at` ；需要写入服务器的快照保留到成功或匹配后，其余立即释放，不影响服务器，不可撤销，界面先确认。
- 服务商不自动保存已发送时本机副本会一直保留，这是用户唯一的清理方式；删除账号时一并删除。

### 9.6 与服务器副本的交接

- 服务器副本同步下来并对上后，本机副本从列表消失，服务器那封出现。两者不会同时出现，也不会都缺失：匹配与释放在同一事务（第 16.7 节）。
- 服务器副本先于 SMTP 接受结果入库时，接受事务（含用户 `markSent`）反查已有头部，启动也补做标准标识的历史对账；已有缓存缺少当前兼容策略所需字段时，同步按持久化策略标记为每个已发送文件夹每轮补抓最多 200 个旧头部，失败或重启可继续。恢复不重新发送邮件，具体范围与保护条件见[兼容层](provider-compatibility.md#33-存储与恢复)。
- 交接时用户正打开本机副本：阅读区保留已渲染的内容，列表刷新后选中项若已不存在，按现有"选中项消失"的规则处理，不报错。
- 发送被接受约 10 秒后，主动同步一次该账号已发送角色文件夹的头部，加快交接；失败只记日志，不重试、不通知，之后照常随定时同步。

### 9.7 不做

- 账号没有识别出已发送角色文件夹时，不新建本地"已发送"导航项；这类本机副本在任何邮件查询中均不出现，快照仍保留，细节见 9.9。独立的本地"已发送"导航留到以后。
- 未处理的 `unknown` 不作为已发送显示。

### 9.8 实施步骤

S0–S4 已实现；S5 的实际执行结果记入[验证指引](../development/validation.md)。

| 步骤 | 内容 | 主要验证 |
| --- | --- | --- |
| S0 | 迁移 v18（`preview`、`attachment_count`），`commit_send` 写入，启动外迁补历史行 | 迁移重跑、外迁幂等、快照已释放的行不补 |
| S1 | 存储层 `UNION ALL` 列表、搜索与筛选；`EmailSummary` 加 `to` 与 `localOnly` | 游标跨表连续、各筛选、搜索转义、已对上 / 已移除 / 已释放 / `unknown` 不出现 |
| S2 | 核心：本机副本的 `get_email`、正文渲染、附件、回复转发与"从本机移除" | 快照缺失或损坏时报错不崩溃、回复收件人、转发附件、移除后释放 |
| S3 | 宿主：按 ID 前缀分流的命令与正文协议、移除命令的窗口权限、接受后的主动同步 | 主窗口可移除、写信窗口不可；协议仍隔离 |
| S4 | 前端："致：收件人"、本机标识、隐藏标记按钮、移除确认、中英文文案 | 已发送与其他文件夹的行显示、交接时选中项消失 |
| S5 | 文档与验证；真实服务商核对是否重复、多久对上 | 第 6 步逐家记录是否自动保存已发送 |

### 9.9 实现差异与补充

- 没有识别出已发送角色文件夹的账号：`EmailSummary.folderId` 与 `EmailDetail` 的文件夹字段是必填的，本机副本需要挂在一个已发送文件夹上，所以这类账号的本机副本**在任何查询里都不出现**（包括 `folder_role = sent`），只能等识别出已发送文件夹后显示；快照照常保留，从本机移除与 GC 不受影响。有多个已发送角色文件夹时挂在 ID 最小的那个上。
- 发送被接受约 10 秒后的主动同步唤醒的是整个账号的同步（同步管理器没有按单个文件夹触发的入口），不是只同步已发送文件夹；用户手动"标为已发送"时不触发。
- 快照缺失、损坏或无法解析时，读取本机副本返回 `notFound`；启动外迁对读不出快照的行写入空摘要与 0 个附件，不在每次启动重试。
- 回复或转发本机副本时草稿的来源邮件 ID 为空（`messages` 中没有对应行），不影响收件人、引用与转发附件。
- 从本机移除不再借用发送队列事件：核心发出 `CoreEvent::SentCopies { accountId }`，宿主以 `mailx://sent-copies` 转发给主窗口，列表据此重新获取，不会再次弹出"已发送"通知。
- 界面：已发送列表行的头像随第一个收件人；本机标识是行尾、时间前的淡色电脑图标；"从本机移除"位于阅读区工具栏原归档 / 删除占位处，确认框说明不影响服务器且不可撤销；本机副本隐藏已读与星标按钮。

### 9.10 由 MailX 写入的服务器副本

入队时固定目标。使用账号 SMTP 且未指定文件夹的邮件沿用服务商自动保存；使用别名自己的 SMTP 或指定了文件夹时，SMTP 接受后再按账号收信路由登录 IMAP，用 `APPEND` 写入原始 MIME、已读标记和接受时间。Exchange 在提交邮件时用 `SavedItemFolderId` 指定文件夹，默认值为 `sentitems`。

IMAP 写入有单独的持久化状态。暂时失败会退避重试，每次重试先在目标里按 Message-ID 查找，找到即完成写入。永久失败可在主窗口明确重试。文件夹已消失、不可选或来源变化时保留目标与错误，邮件仍为已接受。成功后保留本机快照，直到目标中的服务器邮件同步下来并匹配；若服务器返回 APPENDUID，还可按该文件夹的 UIDVALIDITY 与 UID 匹配。用户先从本机移除时，列表立即隐藏副本，尚待写入或等待人工重试的快照继续保留。

## 10. 存储

下表是草稿与发送队列的存储概览；后文保留各次迁移的落地记录，当前完整清单见[数据库迁移](database-migrations.md)：

| 表 | 内容 |
| --- | --- |
| `drafts` | 第 7 节的字段、`client_mutation_id` |
| `accounts` | 新增 `sender_name`（可空） |
| `outbox` | 每次尝试一行：草稿、账号、`client_mutation_id`、Message-ID、MIME 快照、信封、状态、`not_before`、`data_started_at`、回复码与脱敏错误、重试次数、下次重试时间 |
| `outbox`（续） | `accepted` 行即本地已发送副本：增加 `accepted_at`、`server_copy_message_id`（对上的服务器邮件，可空）、`deleted_locally_at` |

步骤 1 已落地的部分（迁移 v7，`core/src/storage/migrations/0007_drafts.sql`）：

- `drafts` 的收件人为 `{ name, address }` 的 JSON 数组；`source_email_id` 指向 `messages(id)` 并 `ON DELETE SET NULL`，原邮件消失时草稿保留（引用文字与串联头在创建时已复制进草稿），账号删除则级联删除草稿；`(account_id, client_mutation_id)` 唯一。
- 额外的 `create_canonical` 列保存创建请求的规范形式，使同一 `clientMutationId` 的重试返回同一草稿（即使之后已被编辑），内容不同则报 `idempotencyConflict`。
- 默认发件账号由宿主从设置读出后传给 `draft_create(request, default_account_id)`，核心的设置存储与数据库互不依赖。
- 地址校验使用保守的本地校验器（ASCII dot-atom 本地部分 + ASCII 主机名，拒绝引号本地部分与国际化地址）；步骤 2 决定保留它并额外要求 lettre 接受（见第 8 节）。
- `senderName` 上限 128 个字符，拒绝所有控制字符。

步骤 3 当时落地的部分（迁移 v8，`core/src/storage/migrations/0008_outbox.sql`；后续快照外迁与副本匹配见本节末尾和第 9、16 节）：

- `outbox` 为 STRICT 表，带 CHECK：`state` 六种取值、`accepted` 必有 `accepted_at`、`queued` / `canceled` 不能有 `data_started_at`、`resolution` 只能是 `unknown` 行的 `resent` 或 `accepted` 行的 `markedSent`；`(account_id, client_mutation_id)` 唯一。`draft_id` 为 `ON DELETE SET NULL`，账号删除时级联删除。
- 列在设计表之外另有：`queue_canonical`（入队请求的规范形式，用于 `clientMutationId` 重放与 `idempotencyConflict`）、`recipients_preview`（最多 3 个信封收件人）与 `recipient_count`（列表不解析 MIME）、`resolution` / `resolution_mutation_id` / `superseded_by`（`unknown` 的处理，取代 `resolved` 布尔值）。`envelope` 为 `{ from, recipients }`，`last_error` 为 `{ reason, smtpCode, text, rejected[] }`，`server_reply` 为 `{ code, text }`，均只含脱敏文本。
- 索引：`outbox_due`（`queued` 项的下一个到期项，部分索引）、`outbox_by_account`（列表）、`outbox_by_draft`、`outbox_by_message_id`、`outbox_sent`（本地已发送副本，按接受时间倒序，部分索引）。
- 草稿锁：草稿有“存活”项（`queued`、`sending`、未处理的 `unknown`）时，`draft_update` 与 `draft_delete` 返回 `draftLocked`，再次入队同一草稿也返回 `draftLocked`；检查与插入在同一事务中。`accepted` 时同一事务删除草稿及其 `failed` / `canceled` 行；`failed` / `canceled` 时草稿保持原样，即可编辑。
- `accepted` 行保留 `mime`、`envelope`、`accepted_at`、`server_reply`，即本地已发送副本；`server_copy_message_id` 与 `deleted_locally_at` 已建列，由第 5 步使用，本步不读写。

快照已改为内容寻址的 blob 文件（第 16.6 节，迁移 v14）：`outbox` 行只记 `snapshot_hash`、`snapshot_size` 与释放时间 `snapshot_released_at`，`mime` 列可空、新行不再写入，旧行由启动外迁搬进 blob 后清空。草稿附件在 `draft_attachments`（迁移 v13）。

## 11. 权限与宿主

- **已实现（步骤 4a）。** 新增写信窗口专用的 capability（`desktop/capabilities/composer.json`），匹配 `composer-*` 窗口：只包含窗口控制、草稿 / 发送队列命令、读取设置、列出账号（不含凭证），不含账号修改和邮件正文命令。
- 宿主的调用方检查按命令的窗口白名单执行。`outbox_queue_send` 接受 `composer-*` 窗口（只能用于窗口自己的草稿）和主窗口（主窗口内写信，见第 17.7 节）。`resolve_unknown` 也对主窗口开放；核心主体 `Caller::MainWindow` 可以入队和处理 `unknown`。MCP 通过宿主授予的工具上下文入队，不借用窗口身份。具体白名单表见[应用 API](../contracts/app-api.md#写信窗口与发送命令发信步骤-4a)。
- 自定义标题栏的宿主逻辑已改为服务所有应用窗口（`mailx://window-state` 定向到各自窗口）；三个平台的多窗口标题栏需分别验证。
- 草稿与发送队列的变更事件只发给 main 与受影响草稿的写信窗口（`mailx://outbox`、`mailx://drafts`）；窗口之间不直接共享前端状态，以核心为唯一事实来源。

## 12. 实施步骤

步骤编号保留原实施顺序，状态已按当前实现更新；验证列列出检查范围，不表示每个平台与服务商均已通过。

| 步骤 | 内容 | 主要验证 |
| --- | --- | --- |
| 1（已实现） | 迁移；草稿增删改、revision、幂等；回复 / 转发草稿生成 | 核心单元测试 |
| 2（已实现并接入发送队列） | MIME 构造；分阶段 SMTP 会话、STARTTLS 换流、认证前信任检查 | 假 SMTP 服务器注入故障：RCPT 部分拒绝、正文后断线、各阶段 4xx / 5xx、缺 STARTTLS、超时 |
| 3（已实现并接入宿主、界面与 MCP） | 发送队列：撤销等待、退避、重启恢复、撤销与开始发送的竞争、账号变更、事件 | 假时钟 + 假服务器 |
| 4（4a 已实现宿主与客户端层：窗口、capability、命令、事件、通知、生命周期；4b 已实现界面） | 写信窗口、capability、宿主命令、标题栏；`Composer`、两步发送按钮、草稿与发件箱视图、提示、设置项 | 前端组件与交互测试、各平台实机 |
| 5（S0–S4 已实现） | 本地已发送副本的列表合并与阅读，分步见第 9.1–9.8 节；与服务器副本对上已移到第 16.12 节 A5 | 存储与查询测试、各平台与服务商交接矩阵 |
| 6 | 真实服务商自发自收 | 获用户授权后发往测试账号，按服务商记录结果 |
| 7（A0–A7 已实现） | 写信附件、转发原邮件附件、快照改存 blob、已发送快照释放，细分见第 16.12 节 | 见第 16.12 节 |
| 8（I0–I6 已实现） | 写信工具栏插入 / 粘贴图片，`cid:` 内嵌与 MIME / 入队冻结 | 见第 16.11.12、16.12 节 |

每一步都同步更新[应用 API](../contracts/app-api.md)与[验证指引](../development/validation.md)，用测试结果说话，不以测试文件存在宣称通过。

## 13. 已知待定

- 写信窗口首次打开的实测耗时，以及是否需要预创建隐藏窗口。
- 各服务商对 SMTP 发信是否自动保存已发送，以及指定文件夹后是否还在已发送中保留一份，需在第 6 步逐家记录。
- 附件相关的待定项见第 16.13 节。

## 14. 富文本写信（已实现）

2026-10-24 确认：写信编辑器改为富文本，使用 Tiptap；**不再保留纯文本编辑模式**，因为富文本本身就能写纯文本。本节取代第 1 节中"纯文本正文"、第 7 节中"纯文本引用"和第 8 节中"正文为 `text/plain`"的旧描述。

### 选型

- 编辑引擎用 Tiptap（基于 ProseMirror）的开源包：`@tiptap/core`、`@tiptap/react`、`@tiptap/pm`、`@tiptap/starter-kit`、官方 `@tiptap/markdown` 及所需的 MIT 扩展，全部来自公开 npm。Markdown 解析和序列化交给官方扩展，不维护自有语法转换器。
- **不使用**任何 `@tiptap-pro` 包、Tiptap Cloud、AI Toolkit 或需要账号令牌的私有仓库：AI Toolkit 是付费附加项、发布在私有仓库，开源后别人无法构建，也违背"AI 由我们的核心控制"的原则。
- 选型依据：用户已在 Edge（Chromium，对应 Windows 的 WebView2）和 Safari（WebKit，对应 macOS 的 WKWebView）中试过官方示例的中文输入法，均无问题。真实 Tauri 窗口和 Linux（WebKitGTK）仍要手动验证。Squire 体积更小、专为邮件，但输入法相关 issue 未关闭，扩展空间也小；桌面应用不在乎那点体积，所以不选。

### 首版格式

| 包含 | 暂缓 |
| --- | --- |
| 粗体、斜体、下划线、删除线、行内代码；标题 1–3；字体 / 字号 | 标题 4–6 |
| 链接（仅 `http`、`https`、`mailto`）、分隔线、代码块 | 表格、任务列表 |
| 无序列表、有序列表（可嵌套，支持 `Tab` / `Shift+Tab` 与工具栏缩进） | 表情选择、@提及 |
| 引用（可嵌套） | AI 改写与建议修改 |
| 换行、清除格式、撤销 / 重做 | |
| 左 / 居中 / 右对齐、8 色文字与 5 色高亮（第 15 节） | 两端对齐、任意颜色、取色器 |
| 工具栏插入与粘贴图片（第 16.11 节） | 图片缩放、保留原邮件引用中的图片 |

暂缓的格式不在编辑器的结构定义（schema）里，所以粘贴进来的这些内容会在解析时降级为普通文字或被丢弃，而不是原样保留。

### 编辑行为

- **回车即换行，和常见邮件客户端一致**：每一行是一个段落，段落没有上下外边距；空一行就是一个空段落。编辑器里和发出的 HTML 用同样的间距规则。
- **Markdown 输入**（2026-10-25 调整）：支持 `# ` / `## ` / `### ` 标题、`**粗体**` / `__粗体__`、`*斜体*` / `_斜体_`、`~~删除线~~`、`[文字](https://example.com)`；列表和引用保留。使用 Tiptap 的输入快捷规则，行内强调在行首或空白后触发；块级语法在行首加空格触发。转换后直接编辑富文本，可立即退格还原语法或撤销。不新增 Markdown 源码编辑模式，草稿与发信仍使用现有 HTML 流程。
- **快捷键**用 Tiptap 默认值（如 `Cmd/Ctrl+B`、`I`、`U`），工具栏的悬停提示里写明。**换行扩展默认的 `Mod-Enter` 必须去掉**，只保留 `Shift+Enter`，否则会抢走两步发送的 `Cmd/Ctrl+Enter`。
- **链接**：`Cmd/Ctrl+K` 或工具栏按钮打开小浮层，填写或修改地址，也可移除。只接受 `http`、`https`、`mailto`；输入或粘贴网址自动识别成链接；在编辑器里点击链接不跳转，只打开编辑浮层。写信窗口没有打开外部链接的权限，这一点不变。
- **粘贴**：有 HTML 时仍优先使用净化后的富文本；只有纯文本时，通过一层剪贴板接入调用官方 `@tiptap/markdown` 的解析器，语法及空行采用官方行为。解析结果再经过已有邮件 HTML 粘贴过滤；Markdown 链接也使用 `http` / `https` / `mailto` 白名单。不再二次应用强调等粘贴规则。`Cmd/Ctrl+Shift+V` 跳过 Markdown 解析，沿用编辑器的纯文本粘贴行为。
- **官方 Markdown 的当前边界**：只使用已有邮件 schema，不为试用额外加入代码、表格或图片扩展。图片降为替代文字；混合内容中的代码、表格可能被官方解析器忽略，不承诺原文保留；解析结果完全为空时回退到原文。需要完整保留这些语法时使用纯文本粘贴。默认粘贴的段落分隔和连续空行遵循 Markdown 语义，不保证与逐行纯文本粘贴一致。草稿加载 / 保存仍是 HTML，只有剪贴板文本走 Markdown 解析。

### 工具栏

- 放在正文上方、岛内，没有边框和分割线，符合[界面设计](ui-design.md)。
- 全部用现有的 `IconButton`（图标加悬停提示；段落样式额外显示当前类型），格式处于激活状态时显示按下态并带 `aria-pressed`。
- 分组：粗体 / 斜体 / 下划线 / 删除线｜链接｜无序 / 有序列表｜引用｜清除格式。窗口变窄放不下时，靠后的分组收进"更多"菜单。
- 点击工具栏按钮不能让编辑器失去焦点和选区。
- 不做浮在选区旁边的工具栏：它在输入法组合输入时容易闪动或挡住候选框。

### 数据与核心

- **核心是唯一权威**：草稿保存 `body_html`。前端每次提交的 HTML，核心都按下面的白名单重新净化后再存；同时由核心从净化后的 HTML 生成 `body_text`，用于列表预览、空白判断、搜索和发信的纯文本部分。前端和 MCP 都不能直接写 `body_text`。
- **净化白名单**：基础标签为 `p`、`br`、`strong`/`b`、`em`/`i`、`u`、`s`/`strike`/`del`、`a`（仅 `href`，仅 `http`/`https`/`mailto`）、`ul`、`ol`（可带 `start`）、`li`、`blockquote`；标题、颜色、对齐的固定属性见第 15 节，`cid:` 图片及属性见第 16.11.3 节。其余标签去掉标签保留文字（`script`、`style` 等连内容一起删除），未列入白名单的属性（含 `style`、`class`、`on*`）一律删除。实现复用核心已有的 `ammonia`，与阅读端的净化规则分开配置。
- **旧草稿**：迁移 v9 给 `drafts` 加可空的 `body_html`。读取时 `body_html` 为空的旧草稿，由核心把 `body_text` 按行转成段落（转义后包 `<p>`），下次保存时写入 `body_html`。已入队的发送项保存的是 MIME 快照，不受影响。
- **限制**：`body_html` 不超过 2 MiB；生成的 `body_text` 仍受原来的 1 MiB 限制。
  - 兼容例外：旧纯文本草稿在 HTML 转义后可能超过 2 MiB。提交的正文与核心当前返回值逐字节相同时，允许仅修改收件人或主题并复用已保存的正文，仍可直接发送，不截断旧内容；新建或实际修改正文仍受上述限制。v9 的长度限制由应用服务执行，避免数据库约束挡住这类旧草稿的首次保存。

### 纯文本的生成规则

段落一行；空段落一个空行；换行转为换行符；段落内前导空格、连续空格和制表符保留；块元素之间的纯排版空白忽略。无序列表项前加 `- `，有序列表项前加 `1. `、`2. `……，嵌套每层缩进两个空格；引用每行前加 `> `，嵌套叠加；链接写成"文字 <地址>"，文字和地址相同时只写地址；粗体等格式去掉。

### 发出的 HTML 与 MIME

- 正文包含 `multipart/alternative`：先 `text/plain; charset=utf-8`（上面的规则生成），后 HTML；有内嵌图片时 HTML 放在 `multipart/related` 中，普通附件再包外层 `multipart/mixed`，见第 16 节。传输编码由 `lettre` 按内容选择，整封 MIME 仍必须是 ASCII（未支持 SMTPUTF8）。
- HTML 由核心生成一个最小文档：带 `<meta charset="utf-8">`，正文外包一层 `div`，用内联样式设置系统字体、14px、行高 1.5 和 `white-space:pre-wrap`；`p` 内联 `margin:0`，空段落补 `<br>` 保留空行；`blockquote` 内联 `margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex`；列表收紧上下外边距。不使用 `class`、`<style>` 和外部资源。

### 回复与转发

- 引用头按创建草稿时的有效语言生成并固化。桌面宿主读取 `effectiveLocale` 后传给 `create_draft_from_localized`；引用资源由 core 的纯文本函数消费，不由前端改写。切换语言不重写已有引用头，也不改变草稿 revision、dirty、发送确认或编辑器选区；日期字符串及 `Re:` / `Fwd:` 识别沿用现状。
- 回复：开头一个空段落（光标放在这里），然后使用当前语言的引用句（中文为"{日期}，{发件人} 写道："，英文为"On {date}, {sender} wrote:"），再接一个 `blockquote` 装原文。
- 转发：开头一个空段落，然后使用当前语言的转发标题和发件人、日期、主题、收件人标签，再接原文（不放进引用块）。中文标题为"---------- 转发的邮件 ----------"；具体译文由共享 `composeTemplates` 资源维护。
- 原文来源：原邮件有 HTML 时，用阅读端已缓存的 HTML 再过一遍上面的发信白名单，保留段落、强调、链接、列表和引用；标题 h1–h3 保留、h4–h6 降为 h3；原文的对齐、颜色和高亮不保留（第 15 节）；真实数据表格保留结构，而含 `role="presentation"` / `role="none"`、显式无边框布局骨架（`border="0"` 且无表头/边框样式）、1×1 卡片包装或含嵌套表格的外层营销包装壳自动展开为段落（外层剥壳后其内层数据表仍会单独判定并保留）；图片去掉，有非空 `alt` 时按创建语言留下占位文字（中文"[图片：alt]"，英文"[Image: alt]"，模板为共享 `composeTemplates.imageAlt`）。`alt` 保留原值，不再次解释模板参数，整个占位文字经 HTML 转义并受既有 512 KiB 引用上限约束。只有纯文本时按行转段落。
- 引用的原文仍有 512 KiB 上限。

### 安全

- 编辑器从不接收未经净化的 HTML：初始内容来自核心（已按白名单净化），粘贴内容经编辑器结构解析。不使用 `dangerouslySetInnerHTML`，编辑器里没有"原样嵌入 HTML"的节点。
- 写信窗口的 CSP 保持不变（`style-src 'self'`）：设置 `injectCSS: false`，把 Tiptap 需要的几条基础样式写进我们自己的样式表；不加 `'unsafe-inline'`，也不需要 nonce。首版格式都不需要 `style` 属性，所以不受 CSP 影响。
- 编辑器只在写信窗口按需加载（动态导入），引擎不进入主窗口的初始包。识别到写信入口后立即加载，与草稿读取并行；同一 WebView 复用导入请求和已加载组件。加载完成后直接显示编辑器，失败可重试且不重新读取或覆盖草稿。开发模式下 Vite 启动时预热编辑器源码转换，减少第一次打开时的等待；预热不创建编辑器实例。

### 不做

纯文本 / 富文本切换、"默认写信格式"设置、AI 改写与建议修改、写信附件、签名。编辑器封装成一个独立模块，对外只暴露读写内容、选区和焦点等少量接口，为以后的 AI 建议修改留出位置。

## 15. 富文本第二批：标题、对齐、颜色（已实现）

2026-10-24 确认。在第 14 节基础上增加标题、段落对齐、文字颜色和高亮；表格暂缓，图片后来随第 16.11 节实现。本节与第 14 节冲突处以本节为准，第 14 节"首版格式"表已同步当前范围。

### 范围

| 包含 | 仍暂缓 |
| --- | --- |
| 标题 1、标题 2、标题 3 | 标题 4–6 |
| 段落对齐：左、居中、右 | 两端对齐（Firefox 与 `pre-wrap` 冲突，邮件里也少用） |
| 文字颜色：固定色板 8 色 | 任意颜色、取色器 |
| 高亮（文字背景色）：固定色板 5 色 | 任务列表 |
| 数据表格（网格插入、行列增删、合并拆分、表头切换、受控底色、列宽拖拽） | — |

### 核心约束：写信窗口不允许 `style` 属性

写信窗口的 CSP 是 `style-src 'self'`，元素上的 `style` 属性会被拦下。Tiptap 官方的 `Color`（`@tiptap/extension-text-style`）、`TextAlign`（`@tiptap/extension-text-align`）和多色 `Highlight` 都把值写进 `style`，**不能直接使用**。因此：

- **编辑器里**：对齐、颜色、高亮只用固定的 `data-` 属性表示，取值是色板里的名字，不是颜色值。例如 `<p data-align="center">`、`<span data-color="red">`、`<mark data-highlight="yellow">`。实际的颜色由我们自己的样式表按属性值选择器给出，分别为浅色和深色界面配色。
- **核心白名单**只接受这些属性和固定的名字，其他取值一律删除。
- **发出的邮件**由核心把这些属性换成内联样式（邮件客户端只认内联样式），名字和颜色值的对应表是核心里的常量。

可以使用 MIT 包 `@tiptap/extension-heading`（StarterKit 已包含，重新启用即可）、`@tiptap/extension-text-align`、`@tiptap/extension-text-style`、`@tiptap/extension-highlight` 作为基础，但必须重写它们的属性解析与输出（`addAttributes` 的 `parseHTML` / `renderHTML`）改为 `data-` 属性；也可以完全自己写这三个小扩展。两种做法以"编辑器里不出现任何 `style` 属性"为准绳。

### 色板

名字是存储和传输的唯一形式；邮件中的颜色值固定，不随用户的界面主题变化。

| 名字 | 文字色（邮件） | 高亮色（邮件） |
| --- | --- | --- |
| `gray` | `#6b7280` | `#e5e7eb` |
| `red` | `#dc2626` | `#fecaca` |
| `orange` | `#ea580c` | — |
| `yellow` | `#ca8a04` | `#fef08a` |
| `green` | `#16a34a` | `#bbf7d0` |
| `blue` | `#2563eb` | `#bfdbfe` |
| `purple` | `#9333ea` | — |
| `pink` | `#db2777` | — |

- 文字色 8 种，高亮 5 种（`gray`、`red`、`yellow`、`green`、`blue`）。
- 编辑器里的显示色由前端样式表决定，深色界面下要换成可读的亮色；邮件里永远是表中的值。
- 默认文字色不写任何属性（"自动"），这样收件人的深色模式邮件客户端能正常反色。

### 标题

- 三级：`h1`、`h2`、`h3`。编辑器里和邮件中都是较大的粗体，行距与段落一致，上下不加外边距（与"回车即换行"一致）。邮件内联样式：`h1` 为 `font-size:20px`，`h2` 为 `18px`，`h3` 为 `16px`，都加 `margin:0;font-weight:bold`。
- 纯文本生成：标题原样输出一行，不加 `#` 等标记，与普通段落相同。
- 快捷键用 Tiptap 默认 `Cmd/Ctrl+Alt+1/2/3`；行首 `# ` / `## ` / `### ` 自动转换为对应标题（与第 14 节 Markdown 输入一致）。
- 回复与转发：引用原邮件时**不再把标题降为加粗段落**，`h1`–`h3` 保留，`h4`–`h6` 降为 `h3`。

### 对齐

- 只作用于段落和标题；列表项和引用里的段落也可以对齐。属性 `data-align` 取值 `center` 或 `right`；左对齐是默认值，不写属性。
- 邮件里转成 `text-align:center` / `text-align:right`，与该元素原有的内联样式（如 `margin:0`）合并在同一个 `style` 里。
- **不提供对齐快捷键**。Tiptap 默认的 `Cmd/Ctrl+Shift+L/E/R` 必须去掉：应用的 `installBrowserDefaultGuards`（`frontend/src/lib/browser-defaults.ts`）把带修饰键的 `R`（刷新）当作浏览器快捷键拦截，`Cmd/Ctrl+Shift+R` 根本到不了编辑器，只做 L、E 会让三个按钮行为不一致。对齐只用工具栏。
- 纯文本生成忽略对齐。
- 回复与转发：原邮件里的 `align` 属性或 `text-align` 样式**不保留**，避免把原邮件的排版带进来；首版接受这一损失。

### 颜色与高亮

- 文字色：`span`，属性 `data-color`；高亮：`mark`，属性 `data-highlight`。两者可以叠加，也可以和粗体、链接等格式叠加。
- 邮件里：`span` 转为 `style="color:…"`；`mark` 在无祖先文字色时转为 `style="background-color:…;color:inherit"`，位于祖先 `data-color` 内时直接输出具体文字色（`style="background-color:…;color:#…"`），避免过滤 `inherit` 的网页邮箱将高亮内文字回退为浏览器默认黑色；整段带有统一文字色的链接同时在 `<a>` 上输出 `style="color:#…"`，避免邮件客户端用默认链接蓝色覆盖文字颜色。编辑区也同步让带颜色的链接继承文字颜色（含下划线）。
- 纯文本生成忽略颜色和高亮。
- 粘贴：MailX 自身的受控色板属性（`data-color`、`data-highlight`、`data-font`、`data-size`）及精确命中 MailX 色板十六进制值的内联颜色 / 背景色会还原为对应的 `data-*` 属性（仍剥离 `style` 属性与外部任意 CSS，确保编辑器内绝不出现 `style` 属性）；不命中色板的外部颜色与任意 CSS 仍丢弃。
- 回复与转发：原邮件里的颜色同样不保留。
- "清除格式"同时清除颜色、高亮和对齐，不清除标题（标题是块类型，用"正文"按钮恢复）。

### 工具栏

在第 14 节的工具栏上调整，仍然全部用 `IconButton` 加悬停提示（含快捷键），不加边框和分割线：

- 最前面加一个**段落样式**下拉：正文 / 标题 1 / 标题 2 / 标题 3，显示当前块的样式。
- 粗体组后面加**文字颜色**和**高亮**两个按钮，各打开一个小色板浮层：色块 + 名字（悬停提示和读屏使用当前界面语言，如"红色" / "Red"），第一项是"自动"/"无"的对应译文，当前值打勾。存储的颜色名不随语言改变。色板用键盘可以操作（方向键选择、回车确认、`Esc` 关闭），关闭后焦点和选区回到编辑器。
- 列表组前面加**对齐**按钮组：左、居中、右，当前值显示按下态。
- 窄窗口时的收起顺序：先收对齐、引用、撤销重做，再收颜色组；段落样式和粗体组始终可见。

### 安全与数据

- 核心白名单在第 14 节基础上增加：`h1`、`h2`、`h3`、`span`、`mark`；属性只增加 `p`/`h1`/`h2`/`h3` 的 `data-align`（`center`、`right`）、`span` 的 `data-color`（8 个名字）、`mark` 的 `data-highlight`（5 个名字）。`span` 和 `mark` 没有合法属性时去掉标签保留文字。
- 前端粘贴过滤与编辑器结构同步：只放行上述属性和取值，其他一律删除，`style` 属性仍然永远不进入编辑器。
- 不需要新迁移：仍存于 `drafts.body_html`。旧草稿和已入队的发送项不受影响。
- 写信窗口的 CSP 不变，不加 `'unsafe-inline'`。

实现位置：前端 `mail-body-format-extensions.ts`、`mail-format-toolbar.tsx`、`mail-body-editor.tsx`、`rich-fragment-editor.tsx` 与本地样式表；核心 `core/src/drafts/body.rs`。没有新增依赖、数据库迁移或 DTO 字段。自动测试、浏览器预览与未验证范围见[验证指引](../development/validation.md)。

### 富文本扩展：字体、字号与统一工具栏（已实现）

- **跨平台邮件安全字体与离散字号**：沿用 `style-src 'self'` 约束，不在编辑器里使用内联 `style` 属性，而是用固定枚举 `data-font`（8 组跨平台字体栈：`sans`、`serif`、`kai`、`mono`、`arial`、`georgia`、`times`、`verdana`）和 `data-size`（7 档固定像素：`12`、`14`、`16`、`18`、`20`、`24`、`28`）落在 `<span>` 上；默认字体与默认字号不写属性。
- **核心白名单与发信投影**：`core/src/drafts/body.rs` 只放行白名单内的 `data-font` / `data-size` 值，其他值与粘贴/引用来源的字体样式一律丢弃；发出邮件（`Mode::Email`）时展开为跨平台 fallback `font-family` 和 `font-size:Npx` 内联样式，同一 `<span>` 叠加文字颜色、字体、字号时按 `;` 拼接所有声明。纯文本生成忽略字体与字号。
- **统一共享工具栏**：写信区（`MailBodyEditor`）、模板编辑与可视化签名（`RichFragmentEditor`）共用 `MailFormatToolbar`。写信与模板使用完整的格式工具（段落样式、字体、字号、强调、颜色与高亮、链接、图片、对齐、列表与缩进、引用、行内代码 / 代码块、分隔线、清除格式、撤销 / 重做），可视化签名保留精简组合（含字体、字号、强调、文字颜色、链接、图片、分隔线、对齐、清除格式、撤销 / 重做）。混合选区显示“多种字体 / 多种字号”且菜单内不打勾；空光标切换与“清除格式”均正确维护 `storedMarks`；窄容器下按四档容器宽度依次收起至“更多格式”。
- **分隔线、代码与缩进**：白名单新增 `<hr>`、`<code>`、`<pre>`（`MailCodeBlock` 不输出 `class="language-..."`，也不占用写信区的 `Mod+Alt+C` 抄送快捷键）；`<hr>` 另接受受控的 `data-rule-color`（仅 hex、`rgb()` 或不透明 `rgba()`，规范化为 `#rrggbb`）、`data-rule-width`（1–4096 px 或 1–100 %）、`data-rule-height`（1–10 px）与 `data-align="center|right"`，用来保留从其他客户端粘贴来的分隔线的长度、颜色、粗细与对齐（编辑器里由节点视图经 CSSOM 显示，发信时展开为 `border-top:… solid …;width:…;max-width:100%;margin:…`，居中 / 右对齐用 `margin:12px auto` / `margin:12px 0 12px auto`；不带属性时仍是整宽细灰线 `border:none;border-top:1px solid #d1d5db;margin:12px 0`，回复 / 转发引用与纯文本均忽略这些属性；再次编辑已发邮件时由这组固定样式还原）；工具栏的分隔线菜单（写信、模板与可视化签名均提供）可选「整行分隔线」或「短分隔线」（210 px、1 px，默认浅蓝 `#b5c4df`），可从预设色板选色或使用原生取色器自定义颜色，选好后按「应用」才插入或更新；选中已有分隔线时菜单带出它的当前样式；行内代码支持 `Mod+E` 与反引号输入规则，代码块支持围栏输入规则与三次回车 / 方向下键退出；普通段落与标题（`p`、`h1`–`h3`，不含 `<li>` 内段落）沿用 `style-src 'self'` 约束，以离散 `data-indent="1".."6"` 表示 1–6 级块级缩进（发信 `Mode::Email` 展开为 `margin:0 0 0 {2*n}em`，回复/转发引用与纯文本均忽略，`清除格式` 与转为列表时自动清除），支持工具栏缩进按钮、`Mod+]` / `Mod+[` 与缩进段首 `Backspace` 退格减缩进；`Tab` / `Shift+Tab` 保持仅在列表项内触发嵌套与提升，不困住普通段落的键盘焦点切换。发信时由核心输出固定内联样式（`<hr>` 细灰横线、行内 `<code>` 与 `<pre>` 浅灰等宽样式，`<pre>` 内的 `<code>` 不重复叠底色），纯文本将 `<hr>` 输出为 `---`、保留 `<pre>` 缩进与换行。
- **数据表格（写信、模板、MCP 与内置 AI 全链路）**：基于已有 `@tiptap/pm/tables` 实现（零新增依赖），仅在正文与模板中启用；可视化签名与草稿内非源码签名块仍保持不含表格（企业多栏排版签名继续归属源码签名）。
  - **CSP 安全与受控契约**：编辑器和草稿 HTML 仅保存规范结构 `<table><tbody><tr><th|td>...</th|td></tr></tbody></table>` 及受控属性：`colspan`（1–50）、`rowspan`（1–200）、`data-colwidth`（逗号分隔 24–2000 像素列宽）、`data-bg`（6 色柔和底色板：`gray`、`blue`、`green`、`yellow`、`red`、`purple`），单元格对齐归一在格内块级元素的 `data-align` 上，绝不落盘 `style` 属性；编辑器内列宽拖拽与轻量边缘手柄仅通过 CSSOM 更新样式。嵌套表格在草稿与模板中自动拍平，表格内单元格禁止嵌套表格与签名块。
  - **发信投影与再次编辑**：`Mode::Email` 输出保守内联表格样式（`border-collapse:collapse;white-space:normal`、单元格 1px 边框与内边距、`th` 默认 `#f9fafb` 表头底色、显式列宽与底色），空单元格内空段补 `<br>` 防塌陷；`Mode::EditAsNew` 从发信内联样式逆向恢复 `data-colwidth`、`data-bg`、`colspan`、`rowspan` 与对齐。纯文本投影保持同行单元格以空格分隔、行间换行，不因单元格内 `<p>` 拆行或输出空行。未改动指纹与空白草稿判断同步计入签名块外的单元格数，确保新建空表格草稿不会静默丢弃、未改动含表格模板仍算空白。
  - **交互与智能粘贴**：顶部工具栏（`full` / `template` 预设）提供 8×8 网格选择器与表内操作菜单；表内右键（含 `Shift+F10`）打开自定义表格上下文菜单，表外保留系统原生右键菜单以免影响原生富文本粘贴与系统拼写检查；激活单元格时在表外边缘显示轻量行/列手柄与 `+` 快捷按钮（输入法组合期自动隐藏）。表内 `Tab` / `Shift+Tab` 跳转单元格（末格 `Tab` 自动新增一行），`ArrowUp` / `ArrowDown` 支持从首尾表格跳出补段落。粘贴自电子表格（Excel / WPS / Numbers 同时携带 `text/html` 表格与 PNG 位图时优先走 HTML 粘贴）、历史邮件或 GFM Markdown 时自动归一化结构、表头、跨行列与基础强调/对齐，同时剥壳布局表与外链资源；内置 AI 写作同步识别并往返 GFM Markdown 表格。

## 16. 写信附件与内嵌图片

附件方案于 2026-10-28 确认。原 `outbox.mime` 内存储快照与无附件的 `multipart/alternative` 已扩展为本节的 blob 快照与附件 MIME。A0–A3 的落地情况与实现层差异见 16.6 末尾，A4 / A5 见 16.4、16.7 与 16.12，A7 见 16.8；宿主命令、原生对话框与拖放见 16.9 / A6。内嵌图片方案于 2026-10-30 确认，首批（I0–I6）已实现，见 16.11。各平台与服务商的实际测试结果统一记入[验证指引](../development/validation.md)。

### 16.1 范围

| 批次 | 内容 |
| --- | --- |
| 第一批 | 写信附件；转发预填原邮件附件；附件上限与"邮件过大"反馈；入队快照改存 blob 文件；已发送快照在服务器对上后释放 |
| 第二批 | 内嵌图片（只走 `cid:`，见第 16.11 节；其中又分首批与后续，见 16.11.1） |
| 仅规划 | 超过上限时自动上传用户自定义网盘、邮件只带链接（第 16.10 节） |
| 不做 | `data:` 内嵌图片；向 AI 或 MCP 返回附件字节。授权工具可添加本机文件附件，见[发送与附件工具](mail-send-tools.md) |

### 16.2 参考：其他开源客户端

下表据 Thunderbird Android（K-9）、Geary、Mailspring 的相关源码和 Thunderbird 桌面、Delta Chat、终端客户端的公开资料整理，只作取舍依据。

| 客户端 | 写信附件 | 待发队列 | 已发送副本 |
| --- | --- | --- | --- |
| Thunderbird 桌面 | 只记原文件路径，保存或发送时才读 | 完整 MIME 写入本地 mbox 文件夹 "Unsent Messages" | 追加到服务器已发送 |
| Thunderbird Android（K-9） | 按 MIME 分段入库，大于 16 KiB 的段写成磁盘文件 | 发件箱是本地文件夹，存完整邮件 | 移到已发送并追加到服务器 |
| Geary | — | 整封 RFC822 存在 `SmtpOutboxTable` 的列里 | 追加后删除本地行 |
| Delta Chat | 添加时复制进 blobdir，按哈希命名 | 生成好的 MIME 存在 `smtp` 表 | 不长期保留 |
| Mailspring | 复制进应用的 `files/` 目录，草稿只记 ID | 无持久队列，发送时生成 | 依赖服务器 |
| aerc / neomutt / himalaya | 只记路径 | 基本无离线队列 | 追加到服务器 |

取舍结论：

- 有离线队列的客户端都存"能直接发的完整邮件"，重试不重新生成。MailX 保留第 8 节的固定快照。
- 有离线草稿的客户端都把附件复制进来；只记路径在沙箱、跨重启草稿下会失效。MailX 添加时复制进 blob。
- 大块字节不进数据库。MailX 的快照改存 blob 文件，这也是存储设计原本的 `mime_blob_id`。
- 没有客户端把已发送副本永久留在本地。MailX 改为服务器对上后释放快照（第 16.7 节）。

### 16.3 附件进入草稿

- 桌面来源是宿主文件选择对话框、写信窗口拖放与剪贴板粘贴文件（见 16.9），宿主读取字节交给核心，本机路径不进桌面 DTO。MCP 附件工具另接受本机绝对路径并有界读取普通文件，路径不进入结果或错误；规则见[发送与附件工具](mail-send-tools.md)。内嵌图片另有剪贴板位图粘贴这一来源，见 16.11.4。
- 核心收到字节后立即写入现有的内容寻址 blob（SHA-256、临时文件、同步、原子重命名），再写 `draft_attachments` 行；同一内容重复添加只多一行引用，不重复写文件。
- `draft_attachments`：草稿 ID、附件 ID、展示文件名、媒体类型、原始字节数、blob 哈希、是否内嵌（第一批恒为否）、内嵌时的 Content-ID（第二批，见 16.11.2）、来源（`user` / `forwarded` / `mcp` / `ai`）、创建时间。草稿删除时级联删除。
- 文件名保留原名用于展示和 MIME，只去掉控制字符和路径分隔符；不信任客户端提供的媒体类型，按内容嗅探并参考扩展名，识别不了用 `application/octet-stream`。不按类型拦截，服务器拒绝时按第 16.4 节反馈。
- 添加、移除附件和改正文一样提升草稿 `revision`、走乐观并发；草稿被锁定（第 7 节）时拒绝。
- 写信窗口第一批只列出与移除附件，不提供预览或另存。
- 附件工具将本机文件复制到 blob，只返回附件元数据，不向 AI 上下文或 MCP 返回附件字节。

### 16.4 上限与"邮件过大"

- 上限暂定为单封邮件**附件原始字节之和 20 MiB**。base64 编码后整封约为 1.37 倍，20 MiB 附件约 27–28 MiB 的 MIME；单个附件不另设上限。数量上限暂定 20 个。
- 上限按账号解析为 `AttachmentPolicy`：先取默认值，以后按服务商元数据覆盖。服务器在 `EHLO` 声明的 `SIZE` 是实时的权威值，每次发送时记到账号上；写信窗口据此提示"该服务器上限约 X MB"（按 1.37 倍折算，只作提示）。实现：`accounts.smtp_size_limit`（迁移 v15）保存最近一次会话在加密连接上声明的 `SIZE`，`AttachmentPolicy.server_limit_mb` 为折算后的提示值（`SIZE / 1.37` 向下取整成 MB，未学到时为 `null`，强制上限仍是 `max_total_bytes` / `max_count` 的默认值）。`SIZE 0` 是协议写法中的"未声明上限"，不记、不参与比较，也不产生提示。
- 检查分三层：前端在添加时预检，只为体验；核心在添加和入队时校验，是权威；SMTP 会话照第 4 节在 `MAIL FROM` 前按 `SIZE` 比较完整 MIME。
- 服务器拒绝的映射（已实现，只有缺少增强状态码时仍使用通用原因）：

| 时机 | 回复 | 归类 |
| --- | --- | --- |
| `MAIL FROM` 或 `DATA` 之前 | 增强状态码 `5.3.4` 或 `5.2.3` | `Permanent(messageTooLarge)` |
| 正文写完后的最终回复 | 增强状态码 `5.3.4` 或 `5.2.3` | 明确拒绝，原因为 `messageTooLarge` |
| 任意时机 | 只有 `552`、没有增强状态码 | 保持通用服务器原因（`552` 也表示对方邮箱已满） |

- 这几种都是确定失败，不是 `unknown`，不会重复发送。队列项变为 `failed`，草稿重新可编辑；提示写"邮件过大"，已知时带上服务器上限，用户移除附件后可再次发送。以后接入网盘时在这里给出"改用网盘链接"（第 16.10 节）。

### 16.5 MIME 结构

- 没有附件时结构不变，仍是 `multipart/alternative`（纯文本 + HTML），现有测试照常通过。
- 有附件时外层改为 `multipart/mixed`：第一段是原来的 `multipart/alternative`，其后每个附件一段，`Content-Disposition: attachment`，`Content-Transfer-Encoding: base64`，76 列换行。第二批的内嵌图片把 `alternative` 里的 HTML 段换成 `multipart/related`（HTML 加图片），纯文本段不动，见 16.11.7。
- 文件名同时写 RFC 2231 的 `filename*=UTF-8''…` 与 RFC 2047 编码的 `name`，照顾老客户端。中文文件名在国内服务商网页端的显示在第 6 步核对；lettre 的默认输出不满足时自己构造头部。
- 快照仍是纯 ASCII，第 4 节的 `SMTPUTF8` 判定不变。

### 16.6 入队冻结与快照 blob

入队（第 8 节）改为：

1. 在服务锁外读出草稿全部附件 blob，读取时校验哈希。
2. 生成完整 MIME，写成快照 blob。
3. 一个事务内：核对草稿 `revision` 和附件集合未变，插入队列项（快照哈希、字节数），锁定草稿。核对失败就放弃，已写的快照 blob 无人引用，由启动 GC 回收。

之后：

- 草稿在 `accepted` 后照第 8 节删除，`draft_attachments` 级联删除，附件 blob 失去引用。稳定状态下只剩快照这一份字节；入队到发出之间短暂存在附件和快照两份。
- 发送从快照文件读取并校验哈希。快照缺失或损坏时在正文开始前失败（永久失败，不重新生成），不会出现 `unknown`。
- 写出大正文使用"无进展超时"（2 分钟内没写出任何字节即失败），不设总时长上限；等待回复另有超时，见第 4 节。
- blob 回收沿用存储设计：业务删除只删数据库引用，启动 GC 把 `draft_attachments` 与队列项快照都算作存活引用，再回收孤立文件。
- 迁移：迁移脚本重建 `outbox` 表，新增快照哈希与字节数列，`mime` 列改为可空。旧行的字节由启动时一次幂等的外迁步骤写成 blob 后再清空该列，失败可以重跑。`mime` 列暂保留为可空、新行不再写入，留到之后的迁移删除。这超出了[数据库迁移](database-migrations.md)的纯 SQL 步骤，该文档已相应增加第 4.4 节（非 SQL 的启动外迁）并更新版本清单。

**A0–A3 的落地（2026-10-28）**：

- 迁移 v13 `0013_draft_attachments.sql`、v14 `0014_outbox_snapshot_blob.sql`（重建 `outbox`，保留自引用 `superseded_by` 与全部索引）。外迁为 `Storage::migrate_outbox_snapshots`，在 `Storage::open` 里位于迁移之后、启动 GC 与任何 worker 之前；启动 GC 的存活引用现在是 `message_bodies.raw_sha256`、`draft_attachments.blob_hash` 与 `outbox.snapshot_hash` 的并集。
- 附件核心接口：`MailxCore::add_attachment(request, bytes)`、`remove_attachment(request)`、`attachment_policy(account_id)`；请求类型 `AddAttachmentRequest` / `RemoveAttachmentRequest`，返回完整 `Draft`。文件名的清洗与媒体类型嗅探在 `core/src/drafts/attachments.rs`。
- 入队分三段：`AccountService::prepare_send`（持锁读取）→ `SendBuild::freeze`（不持锁：读 blob 并校验哈希、构造 MIME、写快照 blob）→ `commit_send`（一个事务内核对 `revision` 与附件 ID 列表、插入队列项并锁定草稿）。核对不符返回 `conflict`，已写的快照无人引用，留给启动 GC；`Core::queue_send` 按这三段调用。
- 发送从快照文件读取并校验哈希；缺失或损坏时以 `snapshotMissing` 永久失败，正文未开始，不重新生成。`failed` / 已撤销行的快照在该草稿被重新入队时清空并记 `snapshot_released_at`（同一事务）；草稿删除或发件箱删除失败项时这些行随之删除，快照不再被引用，由下次 GC 回收。
- 与本节原文的差异：附件 DTO 命名为 `DraftAttachmentSummary`（`mail::AttachmentSummary` 已用于已缓存邮件的附件）；新增错误码 `attachmentTooLarge` 与 `tooManyAttachments`；`AttachmentPolicy` 的强制上限仍是默认值（单封 20 MiB、20 个），按服务商元数据覆盖尚未做；`SIZE` 已在 A4 落地（见第 16.4 节）。

### 16.7 已发送快照释放

对账使用服务器原生 `Message-ID`，必要时使用兼容层校验过的原始标识；策略与证据规则见[邮箱服务商兼容层](provider-compatibility.md)。存储层只在同账号、当前邮箱来源和 `UIDVALIDITY`、可选的目标文件夹（见第 9.10 节）、远端仍存在且没有待删除记录的服务器邮件中匹配，不按主题或时间猜测。新头部 / 补抓头部入库与 outbox 转为 `accepted` 都执行对账，避免两侧完成顺序造成永久重复。

命中的行写入 `server_copy_message_id`，清空 `snapshot_hash` / `snapshot_size` 并写 `snapshot_released_at`，同时移除本机副本的搜索索引；它们在同一事务中提交。只处理尚未记录服务器副本的 `accepted` 行，重复同步不会改第二次，也不会让已释放的快照复活。`queued`、`sending`、`failed`、`canceled` 与未处理的 `unknown` 都不在匹配范围内。已发送列表仍由第 9 节的查询规则合并。

取代第 9 节原来的"永久留在本地"：

- `accepted` 后保留快照，直到服务器副本的身份对上"服务器已有"；之后清空快照引用、记录释放时间。Message-ID、信封、接受时间、服务器回复和对账记录一直保留。
- 列表本来就只显示服务器那封，释放对用户不可见。
- 服务商不保存已发送时永远对不上，快照一直保留，"服务器没有时本地一定有"成立。
- 代价：对上之后服务器副本再被删除，本地也没有内容了；这和主流客户端一致。
- 有没有附件都按此处理。`queued`、`sending`、`unknown` 的快照绝不释放；`failed` 和已撤销的行的快照在该行从发件箱移除或被重新入队取代时释放。

清理与回收（2026-10-28 补充）：

| 情况 | 处理 | 批次 |
| --- | --- | --- |
| 草稿附件 | 草稿删除后引用随之删除，下次启动 GC 回收文件 | 第一批 |
| `failed` / 已撤销的快照 | 按上一条释放 | 第一批 |
| 已发送快照 | 服务器副本身份对上后释放；原生 Message-ID 与服务商兼容证据见[兼容层](provider-compatibility.md)，列表与阅读见第 9 节 | 第一批 |
| 服务商不自动保存已发送 | 为发件地址指定文件夹，接受后由 MailX 写入；目标中的服务器副本同步后对账释放快照 | 见第 9.10 节 |
| 仍对不上的快照 | 设置页单独显示这部分占用，提供手动清理与"N 天后清理"选项，**默认关闭**；开启即放弃"服务器没有时本地一定有"，由用户主动选择 | 后续 |
| 运行中回收 | 第一批只在启动 GC 回收；之后在释放引用时删除已确认无人引用的文件，须先处理与正在写入的 blob 之间的竞争 | 后续 |

在后续几项落地前，服务商不保存已发送时，带附件的已发送邮件会一直占用本地磁盘，没有总量上限；存储设计中这部分本来就不参与缓存自动淘汰。

### 16.8 转发带原邮件附件

- 转发本来就要求原邮件的原始 MIME 已在本地。创建转发草稿时，核心从中取出非内嵌附件（复用附件保存取字节的路径），解码写入 blob，作为来源为"转发预填"的草稿附件。默认全部带上，用户可像普通附件一样移除。
- 只在首次创建时预填；`create_canonical` 的幂等不变，重复点击转发不会重复添加。
- 超过上限时照常创建草稿，附件栏标出超限并阻止发送，用户移除后可发。
- 原邮件里被 `cid:` 引用的内嵌图片随转发带上（16.11.11 已实现），见下方“转发的内嵌图片”。
- 原方案的"原邮件的 N 个附件不会随转发发出"提示已由附件预填与附件栏取代。

**A7 的落地（2026-10-29，核心）**：`create_draft_from_localized` 在读完原始 MIME、不持锁时调用 `drafts::attachments::forwarded_files`，用新增的 `mail::render::attachment_contents` 一次解析取出全部非内嵌、非正文、非容器的段（与 `attachment_content` 的判定相同），逐段清洗文件名、嗅探类型后写入 blob；`create_draft_from_source` 接收 `SourceMessage`（正文详情、账号地址、头部、预填文件）并在 `storage::drafts::insert_draft_with` 的一个事务里插入草稿与 `origin = 'forwarded'` 的附件行，失败则两者都不留。预填不提升 `revision`，草稿仍是创建请求产生的那一份；重放同一个 `clientMutationId` 在第一步就返回已有草稿，不会再写附件。回复与回复全部不预填。

**超限的选择**：预填不套用 `AttachmentPolicy`——超出 20 MiB 或 20 个时照常建草稿并保留全部附件，由用户在写信窗口删减。为此 `AccountService::prepare_send` 入队时按同一 `AttachmentPolicy` 再校验一次（超出返回 `tooManyAttachments` / `attachmentTooLarge`），这是发送前的权威拦截；此前入队并不复查上限（只有 `add_attachment` 拦截），现在这条路径对所有草稿生效。UI 由此只需显示超限并让用户移除，不需要在预填前裁剪或提示"部分附件未带上"。

### 16.9 宿主与权限

- 写信窗口的 capability 包含 `attachments_add`、`attachments_add_dropped`、`attachments_add_clipboard`、`attachments_add_bytes`、`attachments_remove`、`attachments_policy` 六条命令（已实现）；前五条只作用于本窗口的草稿，`attachments_policy` 只读返回账号的 `AttachmentPolicy`。主窗口为内嵌写信也获得这六条命令，可指定任意草稿（`window_access` 的 `BOTH`，另有测试）。不单设“列出附件”命令：附件列表随 `Draft.attachments` 返回。
- 拖放保持 Tauri 默认的拖放处理开启（它只截获操作系统层面的文件拖入，不影响编辑器内的文本拖动；代价是网页自己的 HTML5 放置目标收不到文件，所以高亮由宿主转发的事件驱动）。宿主在 `watch_close` 里匹配 main 与写信窗口的 `WindowEvent::DragDrop`：进入时按窗口记下路径并生成 `dropId`，略过文件夹等非普通文件，按扩展名判断是否全是图片；进入、移动、松手、离开都以 `composer://files-dropped` 通知页面（坐标换算成 CSS 像素，不含路径）。松手时以松手事件给出的路径为准，标记为可认领；新的拖动替换未认领的上一次，窗口销毁时清除。
- 页面只认写信区域内的拖放：main 里按内嵌写信的区域判断，写信窗口整个窗口都算；不能添加时（草稿只读、正在添加、只有文件夹）不高亮。拖动中区域整体显示“松开以添加附件”；全是图片且落在正文上时改为在落点画插入光标并提示“松开以插入到正文”。松手后用 `attachments_add_dropped { draftId, expectedRevision, dropId, placement }` 认领：宿主先读完全部文件（合计超过上限直接拒绝）。`placement = inline` 时用 `MailxCore::inline_image_supported` 挑出正文能显示的图片，其余文件（含正文拒收的图片）先逐个作为附件加入，图片最后一次批量存为内嵌图片并插在落点（保存期间文档变短时位置截到文档末尾）。图片必须最后加：每次添加都会清掉已保存正文没有引用的内嵌图片，先加的图片还没写进正文。添加中途失败时停在第一个，已加入的保留。失败显示在写信底栏；“已跳过 N 个文件夹”“N 张图片已作为附件添加”这类不影响结果的说明用 Toast。查找落点出错时按附件处理。
- 文件选择对话框由宿主打开，`attachments_add { draftId, expectedRevision }` 不带路径；宿主在阻塞线程读取所选文件（读之前先按总上限拒绝过大的文件），对每个文件各调用一次 `add_attachment`，`expectedRevision` 依次取上一次返回的 revision，返回最后一个 `Draft`，取消对话框返回 `null`；中途失败时已加入的文件保留，页面重新取草稿。前端只拿到 `DraftAttachmentSummary`（附件 ID、文件名、媒体类型、字节数、来源）。
- 剪贴板粘贴本机文件：在文件管理器（Windows 资源管理器、macOS Finder、Linux 文件管理器）复制任意本机文件后，在写信正文区或写信区域空白处（非 `<input>` / `<textarea>` / 其他可编辑区域）按 `Ctrl+V` / `Cmd+V`，桌面端优先调用 `attachments_add_clipboard { draftId, expectedRevision }`，由宿主在阻塞线程经 `arboard` 直接读取系统剪贴板文件列表（路径不跨 IPC）：跳过文件夹等非普通文件并计数；按文件头判断，正文能显示的图片按 `Placement::Inline` 存为内嵌图片并返回 `inserted`，其余普通文件（含正文拒收的图片）作为普通附件添加，结果返回 `{ draft, inserted, folders }`，剪贴板没有有效文件时 `draft` 为 `null` 而 `inserted` 为空；剪贴板中没有系统文件列表时返回 `null`。回退分支仅在系统剪贴板无文件列表时运行（如截图位图、浏览器“复制图片”、虚拟文件字节或自托管 Web 端）：非图片文件走 `attachments_add_bytes`（Web 端复用 `POST /api/v1/drafts/:id/attachments` multipart）添加为普通附件，位图图片走 `inline_images_add_bytes` 插入正文，且先添加普通附件再插内嵌图片以免未引用清理误删刚插入的图片。富文本 HTML、电子表格表格与纯文本粘贴不受拦截。
- 应用 API 的 `Draft` 增加附件列表、`FailureReason` 的 `messageTooLarge` 补充服务器上限，实现时同步[应用 API](../contracts/app-api.md)。

### 16.10 网盘链接（仅规划）

- 附件模型预留 `delivery: Embedded | Link`，在入队冻结时决定每个附件怎么发；MIME 构造只接收决定好的段列表，链接模式在纯文本和 HTML 两部分都插入链接说明。
- 上传等于对外发布，每次发送都要用户明确确认，AI 不能代为确认；网盘凭证进 `SecretStore`；上传走账号路由或单独的路由策略，代理失败不得回退直连。
- 上传在 SMTP 会话之前完成，上传失败即为发送前失败，不会出现 `unknown`。

### 16.11 第二批：内嵌图片

方案于 2026-10-30 确认，首批已实现。本节取代此前的四条草案。原草案写的是"保存时核对 `cid:`，找不到就去掉该图片"；配合"保存时清掉没被引用的图片"会和撤销冲突（删图、自动保存、⌘Z 恢复后只剩一个空引用），改为 16.11.6 的做法。

#### 16.11.1 范围

| 分批 | 内容 |
| --- | --- |
| 已实现 | 工具栏插入图片、粘贴截图 / 浏览器图片 / 文件管理器图片文件、拖到正文区直接内嵌；草稿正文用 `cid:` 引用；发出时用 `multipart/related`；入队只打包被引用的图片；转发保留原邮件内嵌图片；图片等比缩放 |
| 后续 | 图片裁剪、替换与对齐等编辑能力、按服务商上限 |
| 不做 | `data:` 图片、远程图片地址、SVG、自动压缩或重新编码 |

- 拖放进写信窗口的文件按落点区分：图片落在正文区时内嵌，其余情况（16.3、16.9）作为普通附件。
- 发出去的是用户给的**原始字节**，不缩放、不转码；GIF 动画对收件人保留。超过合计上限时沿用 16.4 的"邮件过大"提示。

#### 16.11.2 数据模型

- 复用 v13 已建的 `draft_attachments.inline` 与 `content_id` 两列，不新增列。迁移 v17 只加一个部分唯一索引 `(draft_id, content_id) WHERE inline = 1`。"`inline = 1` 时 `content_id` 非空、否则为空"由核心写入路径保证并有测试；SQLite 不能给已有表补 `CHECK`，不为此重建表。
- Content-ID 在插入时生成：`<32 位小写十六进制随机串>@<发件人地址的域名>`，域名取法与 `new_message_id` 相同，不含本机主机名。之后换发件账号不改已有的 Content-ID，它只是标识，不必与发件域名一致。
- 内嵌图片的来源（`origin`）为"用户添加"或转发保留原图时的"转发预填"。

#### 16.11.3 正文引用与白名单

- 草稿 HTML 里只保存 `<img src="cid:<Content-ID>" alt="…" width="…" height="…">`。`body.rs` 的草稿与发出两种模式把 `img` 加入白名单，`src` 只放行符合 16.11.2 格式的 `cid:`；`data:`、`http(s):`、`file:` 和其他协议的 `src` 连同整个 `<img>` 一起去掉。`alt` 限长 256 字符；`width` / `height` 只接受 1–10000 的整数，界面在用户缩放时按原图比例写入这两个属性。
- 引用模式（回复、转发时清洗原邮件正文）首批不变，原邮件的图片仍变成 alt 文字。
- 由核心从 HTML 生成的纯文本段里，图片写成 `[alt]`，没有 alt 时写 `[文件名]`。
- 草稿 HTML 的 2 MiB 上限不变；`cid:` 引用只有几十个字节，这正是不用 `data:` 的原因。
- 发出模式给每个 `<img>` 补 `style="max-width: 100%; height: auto"`，避免大截图在收件人那边撑破版面。

#### 16.11.4 插入

- **工具栏**：编辑器工具栏加一个图片 `IconButton`（带 Tooltip）。宿主打开只列图片类型的原生选择框，读字节交给核心，路径不出宿主；成功后返回新插入图片的附件 ID、Content-ID 和文件名，前端把图片节点插在光标处。
- **粘贴**：从文件管理器复制的图片文件在桌面端由 `attachments_add_clipboard` 按字节识别并存为内嵌图片，返回的 `inserted` 由前端插在光标处，其他复制文件仍作为普通附件（见 16.9）；不含系统文件路径的内存位图图片（如截图、浏览器“复制图片”）走 `inline_images_add_bytes`，请求体是原始字节，草稿 ID、修订号和文件名放在请求头里，多张时逐张调用。粘贴的 HTML 里的 `<img>`（远程地址或 `data:`）照旧去掉。
- **格式**：先按文件头嗅探，接受 PNG（含 APNG）、JPEG、GIF、WebP、AVIF、BMP、ICO，`Content-Type` 以嗅探结果为准，不看扩展名；再用 `mail::render::images::validate_upload` 校验容器结构与尺寸边界（单边不超过 32,768 像素、总像素不超过 3,600 万，并自动裁剪 JPEG/PNG/GIF/WebP 尾部多余字节）。声明类型必须与字节一致。被拒的图片（如 SVG、TIFF、损坏文件或超尺寸）报 `unsupportedImage`，界面提示改用普通附件添加。SVG 可以带脚本，不作为外发内嵌图片放行。
- 插入走 `begin_change` 的修订号 CAS 与 `DraftLocked` 规则，与普通附件相同；前端沿用 `mutateAttachments` 的串行与修订号推进方式。
- 内嵌图片计入 16.4 的合计字节数与数量上限（只算会发出去的，见 16.11.8）。
- 内嵌图片不在附件栏里列出。`Draft.attachments` 照常返回它们并带 `inline: true`，附件栏过滤掉。

#### 16.11.5 编辑器里的显示

- 编辑器 schema 增加图片节点，属性为 `cid`、`alt`、`width`、`height`；`parseHTML` 只匹配 `img[src^="cid:"]`，其他图片在进入编辑器前就被丢弃。
- 编辑器不直接渲染 `cid:`。NodeView 调 `inline_image_preview` 取预览字节（`tauri::ipc::Response` 原始字节），生成 `blob:` URL 显示；按附件 ID 在窗口内缓存，节点卸载和窗口关闭时 `revokeObjectURL`。
- 预览字节一律是 `validate_upload` 校验后的规范输出（保留原生图片格式与动画），webview 不解码未经核心检查的字节。
- 写信窗口与主窗口共用的应用 CSP 在 `img-src` 加 `blob:`。`blob:` 地址只能由本页脚本生成；阅读区正文 iframe 有自己的 CSP，不受影响。
- 找不到对应记录的图片显示"图片已丢失"占位，不报错（见 16.11.6）。
- 编辑器内图片 `max-width: 100%`，正常显示时无边框和阴影；选中或悬停时显示淡色轮廓和右下角的等比缩放手柄。拖动手柄的宽度限制在当前段落（或单元格）可用宽度和核心允许的 1–10000 像素内，始终保持原图纵横比，松手后一次提交 `width` / `height`，可撤销；手柄获得焦点时左右方向键每次调整 10px（Shift 为 50px），只读草稿不显示或响应手柄。遵循 `ui-design.md`。
- 实现上预览缓存挂在每个编辑器实例上（等同每个窗口）：按附件 ID 缓存取图请求，同一 cid 多次引用只取一次；附件从列表消失、节点卸载或窗口 `pagehide` 时回收 URL。`notFound` 记为丢失，其他失败不缓存、以后可重试。新插入的图片 `alt` 默认取文件名。

#### 16.11.6 引用一致性与清理

- **保存时不删任何附件记录**，只保存 HTML。这样删掉图片后按撤销恢复，引用仍然有效。
- 没被正文引用的内嵌记录只在两个时机清理：一是新增附件或图片时，在同一个 `begin_change` 事务里以**已保存**的 HTML 为准清掉，同时腾出上限额度；二是草稿发送冻结或删除时随草稿一起释放。
- 前一种清理之后再撤销恢复的图片会成为空引用：编辑器显示占位，发送时按 16.11.8 处理。这是有意取舍，换来额度及时释放，不必为撤销历史保留字节。

#### 16.11.7 MIME 结构

```
没有普通附件：alternative( text , related( html , 图片… ) )
有普通附件：  mixed( alternative( text , related( html , 图片… ) ) , 附件… )
```

- 没有内嵌图片时结构与第一批相同（16.5），不多套 `related`。
- 图片段：`Content-Type` 为嗅探出的类型并带 `name`；`Content-Disposition: inline` 加 16.5 同样编码的 `filename`；`Content-ID: <…>`；`Content-Transfer-Encoding: base64`。
- 图片按在正文中首次出现的顺序排列；同一张图被引用多次只发一份。
- `build()` 仍是纯函数，上述三种结构都有单元测试。

#### 16.11.8 入队冻结

- `prepare_send` 解析最终 HTML 的 `cid:` 引用：只把被引用的内嵌记录放进冻结列表（`FrozenDraft.attachment_ids` 一并包含它们），没被引用的不发送。
- HTML 里引用了、却找不到记录的 `cid:`，在发出的 HTML 里连同 `<img>` 删掉，纯文本段同样不写。前端在第一次按发送时统计占位节点，有丢失就在底栏提示"有 N 张图片已丢失，将不会发出"，不阻止发送。
- 入队时的上限复查只计会发出去的内容：全部普通附件加被引用的内嵌图片。
- 其余不变：快照 blob、每次重试发同一份字节、对上服务器副本后释放快照（16.6、16.7）。

#### 16.11.9 宿主与权限

- 新增三条命令，均加入 `COMPOSER_ONLY` 与 `DRAFT_SCOPED`，只作用于本窗口的草稿：
  - `inline_images_add`：打开图片选择框并插入，取消时返回空。
  - `inline_images_add_bytes`：粘贴用，原始请求体。
  - `inline_image_preview`：只读，返回预览字节。
- DTO 不含本机路径；预览命令不返回原始字节，只返回 `validate` 的输出。
- 主窗口不获得这三条命令，另有测试。
- 实现细节：`inline_images_add` 与 `inline_images_add_bytes` 返回常规 `ApiResult` 包装的 `{ draft, inserted }`，`inserted` 为按输入顺序排列的 `InlineImage { attachmentId, contentId, fileName }`；选择框多选时整批交给核心 `add_inline_images`，一个事务内先清理一次未引用记录再全部插入，任一文件不合格则整批不存。`inline_images_add_bytes` 的请求头为 `x-mailx-draft-id`、`x-mailx-expected-revision`、`x-mailx-file-name`（百分号编码的 UTF-8），请求体超过合计上限时在进核心前报 `attachmentTooLarge`。`inline_image_preview` 直接返回原始字节响应，失败时以序列化的 `AppError` 拒绝，不走 `ApiResult` 包装。

#### 16.11.10 安全与隐私

- 发出的正文只引用本邮件内的 `cid:`，收件人打开时不会发起任何外部请求，也就没有追踪像素的口子。
- webview 只解码经核心校验、转码后的预览图；原始字节只进 blob 与 MIME。
- 白名单只认 16.11.2 格式的 Content-ID，粘贴进来的别处 `cid:` 引用在清洗时去掉，不会指向本草稿以外的内容。

#### 16.11.11 转发保留内嵌图片（已实现，转发部分）

- **转发保留原邮件的内嵌图片**：引用正文时，被原邮件引用的图片留在引用里；创建草稿时把这些段复制为新草稿的内嵌记录（`origin = 'forwarded'`），换用发送域名下的新 Content-ID 并改写引用，计入上限。原邮件里的远程图片地址仍不保留，远程图片照旧按阅读区规则处理，不进草稿。
- **实现要点**：`mail::render::inline_contents` 一次解析取出全部内嵌段；`drafts::attachments::forwarded_inline_files` 逐个按内嵌图片规则校验（PNG / JPEG / GIF / WebP、尺寸与像素上限），不合格的跳过、由引用的替代文字代替；`drafts::body::quote` 在转发模式下读出缓存正文里的 `data-mailx-cid` 或 `cid:`，按“原 Content-ID → 新 Content-ID”的映射改写成新引用。草稿表里内嵌行由 `insert_draft_with` 写入 `inline = 1` 与 `content_id`。
- **未做的部分**：回复与回复全部仍不保留图片（引用只留替代文字）；缩放手柄、按服务商上限的裁剪按原计划另行实施。
- **拖到正文区的图片直接内嵌（已实现）**：按 Tauri `DragDrop` 事件给出的落点坐标判断，落在编辑区且全是可接受的图片时内嵌，否则仍作为附件，流程见 16.9。
- **缩放手柄**：只写 `width` / `height`，不重新编码图片。
- **按服务商上限动态调整**：与普通附件共用 16.4、16.10 的计划。

#### 16.11.12 验证

- 核心：白名单（各种 `src` 协议、畸形 Content-ID、属性范围）；三种 MIME 结构；冻结只带被引用的图片、空引用被删、重复引用只发一份；新增时清理未引用记录且不碰已引用的；锁定后拒绝；迁移 v17 与部分唯一索引。
- 宿主：主窗口无权调用三条命令；DTO 不含路径；预览返回的是转码后的字节。
- 前端：图片节点只接受 `cid:`；粘贴截图走字节命令、复制图片文件由宿主内嵌并插入、粘贴 HTML 中的图片被去掉；图片拖动手柄与方向键等比缩放、宽度夹紧、只读禁用、一次提交并可撤销；占位显示；`blob:` URL 回收；中英文文案。
- 手测：Gmail、Outlook、QQ、163、Apple Mail 收信时图片显示在正文中、且不同时出现在附件列表里；自己的"已发送"副本在阅读区正常显示。

### 16.12 实施步骤

| 步骤 | 内容 | 主要验证 |
| --- | --- | --- |
| A0（已实现于核心） | 迁移与外迁：快照改为 blob；GC 纳入草稿附件和快照 | 迁移、外迁幂等与重跑，GC 不误删 |
| A1（已实现并接入宿主与 MCP 工具） | `draft_attachments`、添加和移除附件、`revision` 与锁定 | 重复内容、重名、0 字节、超上限、锁定后拒绝 |
| A2（已实现于核心） | `multipart/mixed` 与文件名编码 | 有无附件两种结构、中文与超长文件名 |
| A3（已实现于核心） | 入队冻结与快照 blob、`accepted` 后释放附件引用 | 入队后删草稿仍能发、重试同一字节、快照损坏在正文前失败 |
| A4（已实现于核心） | SMTP：`5.3.4` / `5.2.3` 映射、记录 `SIZE`、无进展超时 | 模拟服务器在 `MAIL FROM` 与最终回复两处拒绝 |
| A5（已实现于核心） | 按原生 Message-ID 与兼容层校验的身份对上服务器副本（写入 `server_copy_message_id`），对上后释放已发送快照，见第 16.7 节 | 对上、永远对不上、`unknown` 不释放、对上幂等 |
| A6（已实现） | 宿主命令、文件对话框与拖放、写信窗口附件栏 | 主窗口无权调用、DTO 不含路径、中英文文案、各平台手测 |
| A7（已实现于核心） | 转发预填原邮件附件 | 只预填一次、超限可建不可发、内嵌图不带 |

第 6 步真实服务商自发自收时，补带附件与中文文件名的用例。

内嵌图片首批（16.11，I0–I6 已实现；执行证据见当次 PR 描述）：

| 步骤 | 内容 | 主要验证 |
| --- | --- | --- |
| I0 | 迁移 v17：内嵌 Content-ID 的部分唯一索引；核心写入路径保证 `inline` 与 `content_id` 成对 | 迁移重跑、重复 Content-ID 被拒 |
| I1 | 白名单放行 `cid:` 图片、纯文本段写法、发出模式补 `max-width` | 各种 `src` 协议、畸形 Content-ID、属性范围 |
| I2 | 核心添加内嵌图片：嗅探与 `validate`、生成 Content-ID、新增时清理未引用记录 | 不支持的格式、超像素、锁定后拒绝、只清未引用的 |
| I3 | `multipart/related` 结构与图片段头部 | 三种结构、重复引用只发一份、中文文件名 |
| I4 | 入队冻结只带被引用的图片、删掉空引用、上限只计发出内容 | 未引用不发、空引用被删、超限 |
| I5 | 宿主三条命令、CSP 加 `blob:` | 主窗口无权调用、DTO 不含路径、预览是转码后的字节 |
| I6 | 编辑器图片节点与 NodeView、工具栏按钮、粘贴、丢失占位与发送前提示、中英文文案 | 只接受 `cid:`、粘贴两种情况、`blob:` 回收、各平台手测 |

第 6 步自发自收时，补带内嵌图片的用例，核对 16.11.12 列出的服务商显示。

### 16.13 待定

- 数量上限 20 个是否保留。
- 服务商附件上限元数据的来源与维护方式。
- 中文附件名在 163、126 等网页端与常见客户端的显示，第 6 步核对。
- 内嵌图片是否占用 20 个的数量上限，还是只计入合计字节数；首批先按占用写（16.11.4），截图较多的邮件可能先碰到数量上限。
- Outlook 等客户端是否会把 `related` 里的图片同时列为附件，首批手测后决定是否调整图片段的头部。

## 17. 写信体验优化（2026-11-16 确认，实施中）

目标是让写信从“能用”变成“好用”：信头更清楚、收件人更好输、回复更干净、少犯低级错误，并允许在主窗口内写信。界面仍遵循[界面设计](ui-design.md)：岛内不加分割线和卡片边框，靠间距、淡底色、悬停与聚焦态区分；所有动效在减少动态效果时关闭；界面文字按[纯白话原则](ui-design.md#界面文本与语言)简短。本节为本轮（P0）的权威设计，第 17.9 节记录已确认但留待后续的项目。参考客户端：Apple Mail、Spark、Superhuman、Mimestream、新 Outlook、Gmail（2026-11-16 按常见行为整理，未逐项查证当前版本）。

### 17.1 发件账号选择

- **以账号名称为主**。选择框显示：账号头像（复用 `AccountAvatar`，即账号颜色或服务商图标）+ **账号名称**（`displayName`，正常字号）+ 同一行后面的淡色小字邮箱地址；空间不够时先截断邮箱地址，再截断名称。
- 下拉每项两行：上行头像 + **账号名称**；下行淡色小字为收件人实际看到的发件人，即 `发件人名称 <地址>`，没有发件人名称时只写地址。当前选中项带勾。顺序沿用 `layout.accountOrder`。
- 只有一个账号时不显示下拉箭头、不能展开，仍以同样样式显示，读屏可读出“发件人：<账号名称>”。
- MCP / AI 创建草稿的说明从信头上方的单独一行移到发件人行右端，淡色小字“由 MCP 创建” / “由 AI 创建”。

### 17.2 信头布局

- 行序：发件人、收件人、抄送、密送（后两行默认收起）、主题。左侧标签列宽度一致、淡色小字；各行高度一致，只在悬停与聚焦时有淡底色（与现状相同）。
- 主题输入比其他行稍醒目（字号略大、`font-medium`），因为它也是窗口标题。
- “抄送 / 密送”入口留在收件人行右端，悬停提示写出快捷键：`Cmd/Ctrl+Alt+C` 抄送、`Cmd/Ctrl+Alt+B` 密送；按下后展开该行并把焦点放进去，已展开时只移动焦点。不用 `Cmd/Ctrl+Shift+B`，它是编辑器引用的快捷键。
- 快捷键按物理键（`KeyboardEvent.code`）匹配：macOS 上 Option 会改变 `key`（如 `ç`）。在写信区捕获阶段处理，先于正文编辑器；Windows 键盘布局里 `Ctrl+Alt` 作 AltGr 输入字符时（`AltGraph` 修饰键）不拦截。
- 抄送或密送行为空且失去焦点时自动收起（草稿里已有地址的照常展开；删掉草稿原有的最后一个地址时，行在焦点离开后才收起）。通过拖动或右键菜单把某行最后一个地址移走、且焦点不在该行时，该行同样收起。
- 收件人输入框没有焦点时只占最后一行剩下的宽度，标签排满一行时不会在下面留出空行；聚焦后至少保留可输入的宽度，确实放不下才换行。
- **信头收起**：焦点进入正文、且至少有一个收件人、没有无效地址、没有待显示的错误时，发件人与收件人 / 抄送 / 密送行收成一行摘要，主题行保持显示。摘要形如“工作邮箱 → 张三、李四 等 4 人”（抄送 / 密送计入人数），整行可点击，点击或 `Tab` 聚焦后按回车即展开并把焦点放到收件人输入框；焦点回到信头任一字段时也展开。收起与展开用约 150ms 的高度过渡，减少动态效果时直接切换。光标在正文里时，信头收起不得移动正文的滚动位置或让光标跳动。
- 收起的细则（实现时确定）：
  - 只有发件人与收件人 / 抄送 / 密送行算“信头字段”。焦点进入主题**不**展开（主题行收起时仍显示，就是为了不展开也能改）；从正文 `Shift+Tab` 依次到主题、摘要行。
  - 键盘把焦点移进正文时立即收起；**点击**进入正文时，等指针松开且约 400ms 内没有再次按下才收起（期间开始输入则立即收起），否则正文上移会让拖选或双击选中别的文字。
  - 打开时正文已获得焦点（如回复草稿）而直接处于收起状态时，这一次不播放过渡；用户有过指针或键盘操作之后的收起与展开才有过渡。
  - 收起的行设为 `inert`，读屏与 `Tab` 都不会进入；摘要行是按钮，读屏名称为“展开发件人和收件人：<摘要>”。
  - 过渡用 `grid-template-rows` 在 `0fr` / `1fr` 之间变化，不测量高度；正文滚动容器的 `scrollTop` 不变（浏览器实测）。
- 设置项 `compose.collapseHeader`（默认开启，旧设置文件没有该字段时按开启处理）：位于“设置 → 发信 → 写邮件”，标签“编辑正文时收起发件人与收件人”。关闭后不做上述收起，也不显示摘要行，发件人与收件人 / 抄送 / 密送行在正文聚焦和输入时始终保持展开。

### 17.3 收件人标签

- 标签显示名称（地址里带显示名时），否则显示地址；悬停提示（项目 Tooltip）显示完整的“名称 <地址>”。无效地址仍是错误色标签，提示“地址无效”。点击标签放回输入框修改，悬停或聚焦时出现移除按钮（与现状一致）。
- **在收件人、抄送、密送之间拖动标签**，用项目已有的 `@dnd-kit`（指针事件实现；不用 HTML5 原生拖放，Windows 上宿主接管文件拖放后网页收不到原生拖放）。拖动时目标行显示淡底色；拖到收起的抄送 / 密送入口上会展开该行并放入。同一地址在目标行已存在时只保留一个。
- 键盘可达的替代方式：标签的右键菜单（以及聚焦标签后按菜单键）提供“移到收件人 / 移到抄送 / 移到密送”（不显示当前所在行）、“复制地址”和“移除”。
- 粘贴、逗号 / 分号拆分、退格删除最后一个标签等现有行为不变。

### 17.4 收件人自动补全

**核心与接口**

- 新命令 `contacts_suggest { query: string, limit?: number }`，返回 `ContactSuggestion[]`：`{ name: string | null, nameMatch?: [number, number], address: string, ... }`，按相关度排序。`limit` 默认 8、上限 20；`query` 去掉首尾空白后为空时返回空列表，超过 320 字符为 `validation`。参数拒绝未知字段。主窗口与写信窗口可用；不进入 MCP 工具。
- 候选来源全部是本机已有数据：本人发出的邮件的收件人（含抄送 / 密送；服务器已发送文件夹与本机已发送副本）以及收到邮件的发件人（排除垃圾邮件和已删除）。排除本人所有账号的地址，排除常见无需回复地址（本地部分含 `noreply`、`no-reply`、`donotreply`、`do-not-reply`、`mailer-daemon`、`postmaster`，不区分大小写）。
- 匹配：不区分大小写；邮箱地址任意子串，或名称中任一词的开头（以空白、`.`、`-`、`_` 分词）；名称含中日韩文字时支持子串匹配，以及离线汉字拼音首字母与全拼 / 前缀拼音匹配（含常见多音字与 `ü` 的 `v`/`u` 输入变体，如 `lvbu` / `lubu`）。名称命中时 `nameMatch` 返回对应 UTF-16 `[start, end)` 高亮区间。
- 排序：先按匹配位置分档（第 0 档：名称或已保存联系人的公司命中、整串地址前缀、`@` 后的域名前缀、`@domain` 前缀，或本地部分按 `.` / `-` / `_` / `+` 切分的片段前缀；第 1 档：本地部分内部子串；第 2 档：域名内部或跨 `@` 子串）；已保存联系人在同档内按星标、主邮箱、写过信、次数分数、显示名与地址排序；历史往来地址在同档内给本人写过信的在前，再按次数（发出算 3、收到算 1）降序、最近往来时间降序、地址升序。名称取最近一次出现的非空显示名。
- 性能：在 10 万封邮件的本地库里单次查询应在 50ms 内（以自动测试或基准记录为准，不预设实测结论）；必要时为发件地址和已发收件人加索引，不新建需要同步维护的联系人表。

**界面**

- 收件人、抄送、密送输入框都提供补全。输入停止约 80ms 后查询；输入法组合输入期间不查询，组合结束后再查。已在任一收件行里的地址不出现在候选里。
- 候选列表贴在当前行下方弹出，最多 8 项，每项为名称（正常字重）+ 淡色地址；没有名称只显示地址；与输入匹配的部分加粗。没有候选时不显示列表，不显示“无结果”。
- 打开时默认高亮第一项；`↑` / `↓` 移动，`Enter` 或 `Tab` 选中高亮项并生成标签，`Esc` 只关闭列表（不清空输入），鼠标点击选中。输入逗号、分号仍按原样把已输入文字转成标签。`Cmd/Ctrl+Enter` 不被列表拦截。
- 读屏：输入框为 `combobox`，列表为 `listbox`，用 `aria-activedescendant` 指向高亮项。
- 实现细则：
  - 只显示最近一次请求的结果，较早发出、较晚返回的结果直接丢弃；向核心多要被排除的地址个数，过滤后再取前 8 项。排除比较不区分大小写，由写信区把三行的全部地址传给每一行。
  - 列表挂到页面顶层（不被岛的溢出裁掉），固定在当前行文字区下方、与标签左对齐，不遮挡输入框；外观与发件账号下拉一致（同样的浮层底色、圆角、阴影）。有名称时两行（名称 / 淡色地址），否则一行地址；匹配部分加粗（名称词首或中日韩子串 / 拼音命中区间；地址优先高亮开头、`@` 或分隔符后的边界匹配，无边界匹配时回退首个子串）。
  - 按下候选项时阻止默认行为，焦点留在输入框，点击才选中；输入框失去焦点时关闭列表。焦点始终在信头行内，不触发 17.2 的信头收起或展开。
  - 输入法组合期间（`isComposing` 或 `keyCode` 229）不查询，也不处理 `Enter` / `Tab` / 方向键；组合结束后按当前文字查询。
  - `Esc` 只在列表打开时被列表消费（阻止继续传播，不会让发送按钮退回“发送”）；列表未打开时照常传递。`Cmd/Ctrl+Enter` 不选候选，按原行为把已输入文字转成标签并交给发送快捷键。

### 17.5 回复引用折叠

- 仅对回复和全部回复草稿（`Draft.kind` 为 `reply` / `replyAll`）生效，纯前端显示，不改变草稿 HTML、预览和发出的内容。
- 折叠范围：文档中**最后一个顶层引用块**，连同紧挨在它前面的那一个非空段落（核心生成的“在……写道：”）。找不到顶层引用块时不折叠。
- 折叠后在原位置显示一个小的“···”按钮（悬停提示“显示引用的原文”），无边框、淡底色。点击后展开，在本次编辑期间保持展开；键盘方向键或查找把光标移进被折叠的内容时也自动展开。
- 转发不折叠：转发的原文就是邮件的主体。
- 实现：ProseMirror 插件用装饰隐藏这些节点、在原位置放“···”小部件，不改文档结构，所以保存的 HTML 不变（有自动测试比对）。编辑器启动时按草稿类型决定是否折叠。被隐藏的节点会被浏览器自带的光标移动跳过，所以方向键移入时由插件把光标放进引用并展开。编辑改变了引用块的位置或形状（例如删掉引用）时直接展开且不再折叠，不会把另一个块误藏起来。判断范围的规则与 17.6 共用一处实现（`features/composer/reply-quote.ts`）。

### 17.6 忘带附件提醒

- 第一次按发送时，在现有校验之后检查：没有普通附件（内嵌图片不算），而**新邮件的主题**或**本人写的正文**提到了附件，就不进入“确认发送”，显示提示“正文提到了附件，但还没有添加”和两个文字按钮“添加附件”“仍要发送”。
  - 回复、全部回复和转发的主题是沿用原邮件的（如“Re: 合同附件”），不检查主题。
  - 本人写的正文：回复类不含 17.5 定义的回复引用部分；转发只取核心生成的转发信头之前的内容——即第一个文字为转发分隔行（`locales/*/composeTemplates.json` 中 `forwardHeader` 的第一行，如“---------- 转发的邮件 ----------”，两种语言都认）的顶层段落之前；找不到分隔行时检查整个正文。
  - 提示单独占一行，位于附件栏之下、底栏之上，淡底色、无边框，整句完整显示，两个按钮紧跟在文字后（很窄时换行）；淡入，减少动态效果时直接出现。底栏的保存状态与按钮位置不受影响，正文区域相应少一行。
- “添加附件”打开文件选择；添加后提示消失，发送按钮仍在“发送”。“仍要发送”跳过这项检查，按钮直接进入“确认发送”（仍需第二次点击）。修改内容后提示消失，下次按发送重新检查。
- 关键词与界面语言无关、两种语言都查：中文“附件、附上、附带、随信附、见附、所附”；英文按词匹配 `attach`、`attached`、`attachment(s)`、`enclosed`（不区分大小写）。

### 17.7 写信打开方式

- 设置项 `compose.openMode`：`"window"`（新窗口，桌面端**默认**）、`"floating"`（主窗口内非模态悬浮小窗，自托管 Web 端默认且运行时将 `"window"` 映射为 `"floating"`）或 `"inline"`（阅读区内嵌）。位于“设置 → 发信 → 写信”，标签“写信打开方式”；桌面端提供“新窗口 / 悬浮小窗 / 阅读区内”，Web 端提供“悬浮小窗 / 阅读区内”。旧设置文件没有该字段时按 `window` 处理；其他值为 `validation`。
- 适用于所有入口：写邮件、`Cmd/Ctrl+N`、命令面板、回复 / 全部回复 / 转发（按钮、右键菜单、`R` / `A` / `F`）、草稿的“继续编辑”、发件箱的编辑与撤销、撤销发送后重新打开。**按住 `Shift` 点击**写邮件、回复类按钮或“继续编辑”时，本次临时切换打开方式：桌面端为 `window ↔ floating`、`inline → window`；Web 端为 `floating ↔ inline`。
- **悬浮小窗（`floating`）**：桌面端与自托管 Web 共用的非模态悬浮岛（无背景遮罩，`z-40`，不遮挡顶层菜单与弹窗），默认停靠主窗口右下角（约 `560×540`，按视口钳制），支持按住顶栏自由拖动、八向边角缩放、双击顶栏或点最小化收起为右下角紧凑标题条、一键展开为居中大窗/还原小窗，桌面端还提供“在新窗口中打开”。与阅读区内嵌不同，悬浮小窗在切换邮件、切换文件夹或进入「此刻」/「联系人」页时保持打开，可全程边浏览边写；点“关闭”时按相同自动保存协议（空白新建草稿静默删除，其余自动存为草稿并提示“已存为草稿”）。
- **阅读区内嵌（`inline`）**占用阅读区（岛的右侧），新邮件和回复都一样；阅读区折叠时自动展开。写信区顶部右侧有两个图标按钮（桌面端）：“在新窗口中打开”和“关闭”（Web 端只显示“关闭”）。左侧邮件列表照常可用。
- **主窗口内同一时间只有一个写信实例**（悬浮小窗与阅读区内嵌共用单槽位与 `composer_set_inline` 锁）。阅读区内嵌在列表里打开别的邮件、切换邮箱、点“关闭”或从别处再打开写信时，当前内容先保存；悬浮小窗在点“关闭”或再打开另一封主窗口内写信时先保存：空白的新建草稿直接删除；其余保存为草稿并显示提示“已存为草稿”，带“继续编辑”按钮；保存失败时不关闭写信区，并在写信区底栏显示失败与“重试”。`Esc` 不关闭写信区或悬浮窗，也不关闭其后方的阅读区邮件。
- **一份草稿同时只在一个地方编辑**：草稿已在写信窗口中打开时，从主窗口打开它就聚焦那个窗口，而不是再开一个内嵌写信区。“在新窗口中打开”先写出未保存内容，再打开写信窗口（新建的草稿把 `fresh` 一并带过去，以便窗口里不保存直接关闭时仍会删除），然后收起内嵌写信区。
- 发送：第二次点击入队后收起写信区，阅读区回到之前的内容；发送结果的提示与撤销不变。
- 主窗口隐藏到后台不影响内嵌写信区。明确退出应用时，内嵌写信区与写信窗口一样先保存，失败则取消退出并保留编辑器（见[后台运行设计](desktop-lifecycle.md)）。
- 主窗口的单键快捷键在写信区内输入时不触发；`Cmd/Ctrl+Enter` 只在焦点位于写信区内时作用于它。
- 权限取舍：主窗口内写信（阅读区内嵌与悬浮小窗）与主窗口共用 IPC 权限，没有写信窗口那样按窗口最小授权；写信区不渲染邮件正文，正文仍只在隔离 iframe 中显示，所以不扩大不可信内容的权限。为此主窗口获得写信窗口原有的入队与附件命令（`outbox_queue_send`、`attachments_add` / `attachments_remove` / `attachments_policy`、`inline_images_add` / `inline_images_add_bytes` / `inline_image_preview`，可用于任意草稿），核心 `Caller::MainWindow` 可以入队；另加只读的 `composer_focus` 与报告主窗口内草稿的 `composer_set_inline`（见下）。自托管 Web 宿主不能开系统窗口，使用悬浮小窗与阅读区内嵌。

**已实现（前端 `features/outbox/use-inline-composer.ts`、`inline-composer.tsx`、`floating-composer.tsx`、`use-compose.ts`，主窗口工作台接入；只有自动测试，三平台实机未验证）：**

- 设置行在“设置 → 发信 → 写邮件”组（与默认发件账号同组），下拉“新窗口 / 主窗口内”。
- `Shift` 反转只认鼠标点击（事件 `detail > 0`）：导航与图标栏的“写邮件”、阅读区工具栏和右键菜单的回复类项、草稿的“继续编辑”、发件箱的“编辑并重新发送”。键盘激活、`Cmd/Ctrl+N`、`R` / `A` / `F`、命令面板、托盘菜单的“写邮件”和撤销发送后重新打开都按设置。
- 打开内嵌写信区时阅读区展开；在“现在”页（没有阅读区）打开时切到全部收件箱。写信区直接替换阅读区内容，约 200ms 淡入（减少动态效果时关闭），关闭后阅读区重新显示原来的邮件、草稿预览或发件箱项（重新挂载，不保留滚动位置）。多选时写信区优先于多选摘要显示。
- 离开：点列表里的邮件（含 `J` / `K`、命令面板与通知打开的邮件）、切换邮箱 / 草稿 / 发件箱视图、选别的草稿或发送项、“关闭”、再打开一封内嵌写信。列表与导航立即响应，写信区保留到写出完成再消失；切到“现在”页要等保存成功。联系人视图、筛选和搜索不算离开。空白判断与写信窗口相同（收件人、主题、正文都为空且无附件），空白草稿（不论新建与否）直接删除；从草稿重新打开且未改动的直接收起，不提示；草稿内容还没加载出来就离开时（`ComposerController.isLoaded()` 为假），新建的草稿当作空白直接删除，已有草稿直接收起，都不提示；其余提示“已存为草稿”，“继续编辑”按当前设置重新打开。保存失败时写信区保留，另有错误提示“草稿没有保存”，底栏照常显示“保存失败 / 重试”。离开或弹出期间写信区不可编辑。
- 一份草稿一处编辑：主窗口内打开已有草稿前先调用 `composer_focus`，有窗口就聚焦它；要在窗口中打开的草稿正好在内嵌写信区时，按“在新窗口中打开”处理（写出、带上 `fresh` 打开窗口、收起写信区）。从窗口方式打开另一封邮件时，内嵌写信区保持不动。
- 发送后与“丢弃”后立即收起；账号移除删掉这份草稿时直接收起，不保存。草稿在别处被删除后，“关闭”直接收起。
- 退出：主窗口的退出准备（`prepareMainWindowQuit`）等待内嵌写信区写出；失败则取消退出并在“无法完成退出前的保存”里说明，写信区保留。退出期间不删除空白草稿。
- 单键快捷键在写信区内一律不触发（包括焦点在写信区的按钮或收件人标签上），`Esc` 不关闭写信区；写信区打开时，焦点在列表等处按 `E` / `#` / `S` / `U` / `R` / `A` / `F` 也不作用于被遮住的邮件，`J` / `K` 照常移动并离开写信区。
- 与设计的差异：主窗口不接收系统文件拖入，内嵌写信区只能用回形针按钮或粘贴图片添加附件（`attachments_add_dropped` 仍只给写信窗口）。内嵌写信区显示的草稿由主窗口经 `composer_set_inline` 报告给宿主，MCP 与内置助手的工具层把它与写信窗口中的草稿同样视为正在编辑（`draftOpen`），不能修改、删除或发送；写信区遇到其他外部修改时仍按已有的 `conflict` 处理重新加载并提示。

### 17.8 实施与验证

- 核心：`contacts_suggest` 与 `compose.openMode`，契约写入[应用 API](../contracts/app-api.md)。前端：17.1–17.6 在 `features/composer/`，17.7 的内嵌宿主在主窗口工作台与 `features/outbox/use-compose.ts`。
- 自动测试覆盖：补全的匹配、排序与排除规则；选择器的显示；标签拖动与右键移动；信头收起与展开及 `compose.collapseHeader` 关闭时保持展开；引用折叠的范围与展开；附件提醒的关键词、引用排除与“仍要发送”；两种打开方式、`Shift` 反转、离开时保存、弹出到新窗口与退出时保存。
- 实机效果（输入法下的补全、拖动、信头收起的平滑程度、三平台主窗口内写信）按[验证指引](../development/validation.md)另行记录，自动测试通过不代表已实机验证。

### 17.9 后续（已确认方向，未实现）

**P1**

- 签名：**已实现**。采用全局签名库（`signatures` / `signature_images`，本地 `cid:` 内嵌图片）+ 新邮件与回复 / 转发独立默认签名绑定（全局 `signatures.is_default` / `signature_reply_default`、账号 `account_signatures` / `account_reply_signatures`、别名 `identity_signatures` / `identity_reply_signatures`，不自动插入 `-- ` 分隔行）。签名有两种编辑方式：可视化（用写信区的白名单）与 HTML 源码（用单独的签名 profile：表格、`font` / `center`、受控内联样式、`cid:` 内嵌图片）；存储的 `editor_mode` 决定保存时用哪套 profile；设置弹窗「邮件 → 发信」页下方统一管理签名、全局默认及各账号新邮件 / 回复转发默认绑定（列表 + 专注弹窗 + 编辑器模式切换与确认）。草稿内以受控签名块 `<div data-mailx-signature="UUID" data-mailx-signature-mode="source|visual">` 承载（回复 / 转发固定位于引用之前；可视化签名可编辑，平时零边框，悬停或聚焦时左侧淡竖线轻提示；源码签名只读 atom 节点，整块可删除或替换，不能拆开编辑；发出时剥离全部 `data-mailx-*` 并给源码块包装 `white-space:normal`；空白草稿判断与忘带附件提醒排除签名块）。写信区底栏提供「附件」与「签名」图标加文字按钮，支持临时切换、移除或跳转管理，切换发件账号或别名时在未手动改动签名的前提下按当前草稿类型自动联动对应默认签名；MCP 与内置 AI 工具提供只读 `signatures_list` 及创建草稿时的 `includeSignature` / `signatureId` 覆盖。
  - **源码模式清洗规则**：标签额外放行 `table thead tbody tfoot tr td th caption colgroup col hr small font center big sub sup pre`；`table` / `td` / `th` 额外放行 `border cellpadding cellspacing width height align valign bgcolor colspan rowspan nowrap`，`font` 放行 `color size face`，`img` 只认 `cid:`；`div p h1 h2 h3 span table td th tr` 可用 `style` 属性；属性用 cssparser 单独清洗，只保留被动样式（颜色、字体、间距、边框、表格布局、文字对齐与换行），禁止 `position top right bottom left z-index float visibility opacity content cursor filter transform url() image-set() expression behavior -moz-binding display:none var()`；数值上限防止巨型尺寸，并拒绝布局属性上的负值（`margin` / `padding` / `vertical-align` 等不能取负数，只有字距 / 词距可为负）。禁止所有 `class`、`id`、`name`、`on*` 和 `data-mailx-*`（签名块内不提供变量）。
  - **草稿保存**：解析后按顶层节点分区：源码签名块（判定：块的 `data-mailx-signature-mode="source"` 或该 UUID 在存储的源码签名 id 集合中）只对其 inner HTML 应用源码 profile、重建包装 div 并保留 mode 标记；其他顶层节点走现有严格 profile；最后拼接。嵌套签名块失去标记与 profile，视为普通内容。签名块删除后 UUID 不在库里时，属性兜底使旧草稿仍保留表格。引用路径继续用严格 profile，不因源码块放宽。
  - **发信序列化**：源码签名块保留白名单标签、属性和 `style`，剥离全部 `data-mailx-*`，包一层 `<div style="white-space:normal">` 恢复正常空白折叠（邮件外层 `white-space:pre-wrap` 会破坏表格缩进）；`img` 只保留能被已知 `cid:` 解析的，悬空则删除；不注入应用默认样式（`margin:0`、标题字号、空段落 `<br>`、图片 `max-width`）。纯文本：`td` / `th` 之间空格，`tr` 之间换行。
  - **信任决定**：伪造源码块（MCP / AI 写草稿时自带 `data-mailx-signature-mode="source"` 属性）只影响外观，内容仍经源码 profile 清洗（无脚本、无外链资源、无 `position` / `float` / `display:none`、布局属性不接受负值、无变量 chip），不构成权限提升。
  - **前端处理**：签名弹窗增加「可视化 / HTML 源码」模式切换。源码模式是 textarea，接受原始 HTML，保存前用 `stageSourceSignatureImages` 把 `data:image/...;base64,...` 转为暂存图片（解析 → 校验类型 / 大小 → 去重 → `addSignatureImageBytes` → 替换 `src` 为 `cid:`）；服务端只接受 `cid:`，远端 `http(s)` 图片保存时剥离。限制沿用：10 张、单张 5 MiB、总量 5 MiB。转换后又被剥离的暂存 blob 成为孤儿，直到下次启动 GC。写信区源码签名渲染为只读 atom（`SourceSignatureBlock`，用 `renderHTML` 直接返回构造的 `div` 元素并设置 `innerHTML`；`cid:` 图片复用 `InlineImageController` 预览，否则裂图；节点属性保存 `signatureId`、`mode`、`html`），整块可选、可删除，不能拆开编辑。可视化签名打开源码签名时默认进源码模式；切到可视化时必须确认“可视化编辑会丢弃表格 / 样式，保存后不可恢复”，取消则不切换。保存请求的 `editorMode` 可选：省略时更新保留库中原值、新建 visual，避免旧前端在编辑源码签名时把它降级。
- 发信模板：**已实现**，见 17.10。
- 写信区内切换回复类型：回复、全部回复、转发之间直接切换，收件人和引用随之更新，已写的正文保留。
- 发送按钮带下拉菜单：为定时发送、“发送并归档”等预留位置。
- 写信窗口记住上次的尺寸（位置仍居中于主窗口）。
- 拖入文件时显示“松开以添加附件”遮罩，图片另有“插入正文”放置区（需先确认三平台宿主能提供拖动经过的位置）。
- 撤销发送默认值维持 0 秒（2026-11-16 确认不改）。

**P2**

- 写信中的 AI：选中文字后改写、润色、翻译、调整语气，根据原邮件起草回复；以“建议修改”的形式呈现，由用户逐处采纳，不直接覆盖原文。授权与披露沿用[AI 权限](ai-permissions.md)，界面沿用 [AI 交互界面](ai-chat-ui.md)，单独设计后实施。

### 17.10 发信模板

已实现第一期（#223）：模板库、按类型的默认模板、写信区切换与存为模板。变量与模板附件是紧接着的第二期，表结构已为附件留位（`template_files.inline = 0`）。

- **模板是普通正文**：套用后不加标记块，用户可以直接改。模板内容放在“用户写的区域”：从正文开头到第一个签名块；没有签名块时到引用开头（回复为最后一个顶层 `<blockquote>` 及其前面的非空引用说明，转发为分隔行）。顺序固定为模板 → 签名 → 引用原文。模板本身不能含签名块。
- **默认模板**：新邮件、回复、转发各有一个全局默认；回复全部跟随回复。每个账号可以按类型覆盖为指定模板或不使用；回复全部可以单独设置，不设置时与该账号的回复相同。每个发件地址还可以按类型单独覆盖（账号 → 发件地址 → 编辑），优先级为地址 → 账号 → 全局默认；地址的回复全部没单独设置时跟随该地址的回复，再跟随账号。只有一个账号时设置页不显示按账号设置，但发件地址的覆盖始终可用。主地址没有自己的覆盖，始终跟随账号。
- **主题**：模板主题只用于新邮件，且只在主题为空、或仍是上一个模板给的主题且草稿未改动时填入。回复和转发保留生成的主题。
- **未改动判断**：核心在创建草稿和套用模板时记录“未改动指纹”（主题、签名以外的正文文字、`cid:` 图片数、模板附件 / 收件人数、表格单元格数以及签名以外的受控富文本格式，忽略空白）。仅修改文字颜色、高亮、字体、字号、下划线 / 删除线或对齐等格式也会使指纹变化，避免后续切换发件人或收件人时误判未改动而覆盖用户格式。一致时：新草稿算空白（关闭直接删除、不进草稿列表）；在写信区切换模板不弹确认。改过内容后切换会先确认“替换已写的内容？”，签名和引用原文不变。
- **写信区**：底栏“附件”与“签名”之间是“模板”按钮，套用后显示模板名。菜单列出模板（当前项打勾）、不使用模板、存为模板…、管理模板…。存为模板先保存正文，再保存签名与引用以上的内容和图片，新邮件同时保存主题。切换发件人或修改收件人时，只在草稿仍未改动时跟随：换成新发件人的默认模板（先看发件地址自己的覆盖，再看账号；回复全部同样跟随回复），新发件人不用模板则清空；模板不变但用到了“我的名字 / 我的邮箱”（换发件人）或已填的收件人变量（改“收件人”一栏）时，用新值重新套用一次。换发件人立即套用（签名正在跟着切换时，等它完成后紧接着套用），改收件人在变化停 1 秒后套用，套用前先保存发件人和收件人；保存后若已有改动或正在输入，则放弃这次套用。改过内容后不再自动更换，也不弹确认，用户可以从菜单手动切换；签名联动照旧。新邮件未改动时，主题一律视为上一个模板给的，跟着重新套用。
- **设置**：“设置 → 发信”的签名下方是“模板”：列表显示名称、默认用途以及预设收件人 / 主题 / 正文预览；悬停出现“设为默认”（新邮件 / 回复和回复全部 / 转发，可多选）、编辑与删除；模板列表下方直接展示「默认模板」三个全局下拉框（新邮件 / 回复和回复全部 / 转发），无需悬停即可查看或切换全局默认。编辑弹窗与签名共用富文本编辑器（`rich-fragment-editor.tsx`），另有可选预设收件人 / 抄送 / 密送（复用 `RecipientField` 支持联系人与分组联想，默认折叠、有值时自动展开）与可选主题。多个账号时下方“各邮箱模板”按账号打开设置弹窗，四种类型各一个下拉框。
- **预设收件人**：模板可携带可选 `to` / `cc` / `bcc`（按 `To → Cc → Bcc` 顺序不区分大小写去重，合计受 `MAX_RECIPIENTS` 约束，并通过 `composeAssets` 纳入 E2EE 配置同步）。套用时合并去重追加到草稿（不覆盖用户已填或回复/转发自动生成的地址；回复、回复全部与转发额外排除本账号自有地址及当前发件地址）；草稿通过 `template_recipients` 记录本次由模板新写入的小写地址，切换或清除模板时仅替换这些地址；若模板带预设 `to`，合并后立即用于填充 `{{recipientName}}` / `{{recipientEmail}}`。未改动指纹在存在模板带入的收件人时追加 `\x1fr<count>` 项：只自动套用了默认模板（含预设收件人）且未作改动的新邮件仍视为未改动空白，关闭不留草稿；用户添加非模板收件人后草稿不再视为空白，移除任一模板带入的收件人后即视为已改动。存为模板时仅在草稿有收件人时提供「包括收件人、抄送与密送」复选框（默认不勾选）。
- **MCP 与内置 AI**：只读 `templates_list`（模板含可选 `to` / `cc` / `bcc` 与各账号四种类型的有效默认），`draft_create` / `draft_reply` 增加 `templateId` 与 `includeTemplate`；自带正文时默认模板不生效。发件地址的覆盖随 `identities_list` 的 `template` 字段返回，建草稿时按实际发件地址解析。暂不开放写模板和写发件地址的模板设置。
- **第二期**：变量与模板附件已实现，见 17.11。

### 17.11 模板变量与模板附件

- **变量**：收件人姓名、收件人邮箱、我的名字、我的邮箱、今天日期、原发件人、原邮件主题、原邮件日期，共 8 个，只认这一固定列表。模板正文里存为 `<span data-mailx-var="key" data-fallback="…">名称</span>`，标签文字只用于显示，值由 key 决定；默认文字最多 100 个字符、一行。主题是纯文本，存为 `{{key}}`，只能用套用时一定知道的值（今天日期、我的名字、我的邮箱），设置里显示为 `{今天日期}`。
- **取值**：套用时核心把知道的值换成经过转义的文字，外面包 `<span data-mailx-filled>`。写信区用它显示约 1.6 秒的淡色高亮（减少动态效果时不显示），之后去掉这层标记再保存。日期统一为 `YYYY-MM-DD`，原邮件日期为 `YYYY-MM-DD HH:MM`（本机时区）。我的名字和我的邮箱取草稿实际发信用的地址，和 `From` 一致：用别名发信时取别名地址，名字依次取别名的发件人名称、账号的发件人名称、账号名称、邮箱地址（见[发件地址](identities.md)）；别名已被删除时按主地址填。收件人变量只看“收件人”一栏：1 到 3 人时用“、”（名字全是中日韩文字）或“, ”连起来，名字为空时用邮箱 @ 前面的部分；超过 3 人时有默认文字就用默认文字，没有就全部连起来。原邮件变量在新邮件里、或原邮件已不在时，用默认文字，没有就留空。
- **待填**：还没有收件人时，收件人变量留在草稿里，显示为淡琥珀色的“名称 · 待填”。保存草稿时只要“收件人”一栏有人，核心就把它们填上；如果草稿在这之前没被改过，未改动指纹跟着更新，加收件人本身不算改动。点待填标签或按 `Tab` 会选中它并弹出小框，用户可以直接手动填写。发送前如果还有待填的变量，在底栏上方提示“还有 N 处没填”，可选“去填写”（选中第一个）或“仍要发送”。发出的 HTML 和纯文本里，待填变量换成默认文字，没有默认文字就去掉，不留下任何标记。已填入的值保留出处：`<span data-mailx-var="key" data-mailx-value="值">值</span>`。保存草稿时，核心比较文字与记录值：
- 一致时，会随收件人 / 发件人变化的变量（收件人姓名、收件人邮箱、我的名字、我的邮箱）按新的收件人或发件人重填；收件人清空后，收件人变量退回“待填”，保留默认文字。今天日期和原邮件三个变量不重填，只在下一次套用模板时更新。
- 不一致（用户改过）时，去掉变量属性，变成普通文字，从此不再自动更新。比较放在规范化里，所有写正文的入口（写信区、MCP、AI）都适用。
- 未改动指纹对“文字仍等于记录值”的变量不计入，对改过的照常计入，前后端两侧规则一致。
- 发信序列化（HTML 与纯文本）只输出值本身，不带任何变量属性；变量与文字颜色 / 字体 / 字号合并在同一 `<span>` 时，自动填充、重置待填以及写信区手动填写变量均保留这些样式属性。
- 写信区给会变化的变量显示一条淡下划虚线，悬停说明“随收件人或发件人更新，改过之后不再自动更新”；不变化的变量保持普通文字外观。
- “存为模板”时，未改过的值还原成变量（去掉记录值、清空标签文字），新模板下次套用时重新填写。复制、剪切、粘贴时标签保持为变量；AI 写作拒绝改写含待填变量的选区（改写会丢掉它们）。`Tab` 只向后跳、不绕回，过了最后一个标签就回到正常的焦点移动；方向键和退格经过标签时只选中，不弹出小框。存为模板时转发带来的原邮件附件不计入、不保存。
- **编辑**：模板编辑器的工具栏有“插入变量”按钮；在正文里输入 `{{` 也会弹出同一个分组菜单（收件人 / 我 / 原邮件 / 日期，每项附示例值）。变量是不可拆开的小标签，退格整个删除；点击标签可以设置“拿不到时用”的默认文字，设了的标签带一个小圆点。主题输入框里输入 `{{` 时只列出主题能用的变量。签名不提供变量。
- **模板附件**：模板可以带普通附件（最多 20 个、合计 20 MB），和内嵌图片一起存在 `template_files` 表里。套用时复制进草稿，草稿附件标记 `from_template`，附件栏显示“模板”。切换模板只替换带此标记的附件，用户自己加的附件不动；替换确认的文案会提到附件。模板附件算进未改动指纹：只套了模板（含附件）的新邮件仍算空白；移除一个模板附件就算改动。存为模板时，草稿有附件就显示“包括附件（N 个）”，默认勾选。
- **MCP**：`templates_list` 的每个模板多返回 `variables`（key 列表）和 `attachments`（文件名）。仍然只读；写入签名和模板另行设计。
