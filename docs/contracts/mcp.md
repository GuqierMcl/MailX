# MCP 初始设计

状态：**本地及自托管远程 MCP 已实现 / 契约未冻结**。本地服务端、stdio bridge、桌面生命周期与状态接口，以及设置页、标题栏状态图标、客户端接入、连接诊断和 sidecar 分发均已有实现。工具与内置 Agent 的设计共用工具层，见 [ADR 0004](../adr/0004-shared-tool-layer.md) 与[工具层与调用入口](../architecture/agent-tools.md)；平台和客户端证据见[验证指引](../development/validation.md)。

## 1. 角色与协议

MailX 提供 MCP Server，外部 Agent 是 Client。MCP 只是工具层的一种入口：工具定义和处理函数与内置 Agent 共用，MCP 只列出显式声明对外可见的工具。内置 Agent 在进程内直接调用工具层，不经 MCP；MailX 也没有连接第三方 MCP Server 的能力，因此暂不把产品称作“双向 MCP”。

MCP 服务实现驻留在核心所在进程：桌面版由桌面核心托管，服务端版由服务进程托管同一份实现，两者只在传输与认证上不同。

传输以 stdio 与后续 Streamable HTTP 为方向，后者替代早期独立 HTTP+SSE 传输。初次联调以官方 `2025-11-25` 规范作为可复现参考，实际支持版本由 SDK 与目标客户端共同验证并在 initialize 中协商，不把该参考版本称为永远最新。M0 原型中 `rmcp` 3.8 对 `2025-11-25`、`2025-06-18`、`2024-11-05` 按请求版本应答，对无状态的 `2026-07-28` 或未知版本回落为 `2025-11-25`；Claude Code 2.1.316 实测使用无状态的 `2026-07-28`（见第 9 节“协议版本与客户端联调”）。[MCP 传输规范](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)。

## 2. 桌面连接与授权

### 启用与生命周期

MCP 默认关闭，在设置的“MCP”页用“开启 MCP 服务器”开关启用；开启时弹出确认，说明外部 Agent 将能读取全部账号的本地邮件和草稿，创建、修改和删除草稿，并可标记邮件、本机归档 / 取消归档、在同一 IMAP 账号内移动服务器邮件、请求刷新同步、打开草稿、直接发信、查询 / 取消发送任务、使用本机文件作为附件及导出收到的附件；默认不能删除邮件（将非废纸篓中的邮件移入废纸篓需由用户在“设置 → MCP”单独开启确认，且始终禁止清空废纸篓或永久删除）。发信无需逐封确认，不增加独立发送开关。开关状态保存在本机设置中，下次启动 MailX 时按该状态自动启动。

MCP 服务随 MailX 进程运行：关窗行为为“在后台运行”时，关闭窗口不影响 MCP；从托盘或菜单真正退出 MailX，或关闭开关时，服务停止并断开所有连接。之后 bridge 返回 `CORE_UNAVAILABLE` 和启动应用的提示。

### 桥接、发现与认证

建议独立桥接程序由客户端以 stdio 启动，`mailx-mcp` 仅为暂用名称，正式可执行程序名称待定。它连接已运行的桌面核心，不打开 SQLite，也不另起同步器；bridge 只依赖异步运行时与 JSON 解析，不链接 core。

核心在 macOS / Linux 监听 Unix domain socket（socket 文件 `0600`，所在目录仅当前用户可访问），在 Windows 监听 named pipe（ACL 限定当前用户 SID），并写出发现文件：协议版本、连接端点、随机 token、进程 id 与核心实例 id。socket 优先放在数据目录内；macOS `sun_path` 可用 103 字节，默认路径约为 65 字节加用户名长度，超过约 100 字节时改用当前用户专属的临时目录（macOS `$TMPDIR/mailx-<uid>/`，Linux `$XDG_RUNTIME_DIR`）。socket 所在目录由宿主显式创建为 `0700`，core 不会替宿主设置目录权限。绑定前必须已持有单实例锁，否则第二个实例会删除第一个实例的 socket。发现文件固定位于数据目录内，端点写绝对路径，经临时文件加重命名原子写入，权限 `0600`；退出或关闭开关时只删除 instanceId 相同的文件。进程崩溃会留下过期发现文件，bridge 连接被拒时按核心不可用处理。token 由密码学安全随机数生成，每次启动服务时重新生成，关闭开关即作废。Windows 版需要 `unsafe` 构造安全描述符，而工作区禁止 `unsafe`，因此 IPC 代码放在单独配置 lint 的 crate 中（见第 8 节）。

bridge 读取发现文件后连接核心，先发送一行握手（bridge 协议版本与 token），核心以常量时间比较校验，通过后 bridge 只在 stdio 与 IPC 之间转发 MCP 消息；initialize、版本协商和工具调用都由核心中的 MCP 服务实现处理。握手版本与 MCP 协议版本分开，bridge 因此基本不随工具变化更新。

唯一例外是核心不可用：发现文件缺失、连接被拒或握手失败时，bridge 对收到的第一个请求回 JSON-RPC 错误（携带 `CORE_UNAVAILABLE` 与“请先启动 MailX 并开启 MCP”的提示），对通知不回应，同时向 stderr 写说明并以非零状态退出。M0 中只退出不回应时，客户端只能看到连接关闭，看不到原因。bridge 为此只解析到能回填请求 `id` 的程度。

限制（详见第 9 节）：握手行不超过 512 字节、5 秒内完成，否则直接关闭；单条 MCP 消息不超过 32 MiB。`rmcp` 对超长消息只丢弃、不回错误，客户端会一直等待；已实现超限即关闭该连接。并发会话上限默认 32（可在 4..=64 间配置，见第 9 节）。

客户端在调用中途断开时，正在执行的工具调用会跑完（工具层是阻塞调用），不会写一半草稿；如需可取消的工具，需在工具层另行设计。

### 首版授权（有意简化）

首版不做逐客户端配对。开启 MCP 后，同一操作系统用户下能读取发现文件的进程都可以连接。所有连接获得下表所列的默认授权，范围为全部账号，包括用户自己写的草稿。客户端在 initialize 中自报的名称与版本只用于状态展示和审计。核心为每个连接派生 RequestContext，bridge 输入不能自报额外权限。

这意味着开启期间，本机同一用户的任何程序都能读取全部本地邮件。对应的缓解是：默认关闭、开启前确认、主界面常驻运行状态图标、关闭开关立即断开连接并作废 token。逐客户端配对、账号范围与单独撤销留作后续，届时扩展授权记录即可，工具层与 RequestContext 的检查位置不变。

### 状态

核心向宿主报告 MCP 状态：已关闭、运行中（当前已连接的各会话及其客户端自报标签，按连接先后排列）、启动失败（稳定错误码，例如端点被占用或无法写出发现文件）。设置页与标题栏状态图标都读取这一状态，界面规则见 [UI 设计](../architecture/ui-design.md)。

### 客户端接入与诊断

客户端接入由桌面宿主 `desktop/src/mcp_clients/` 负责，不进入 core，也不让前端提交任意配置文件路径。各适配器复用当前安装的 bridge 与当前数据目录的 `--discovery` 参数；配置中不放发现 token、账号凭据或邮件内容。默认接入用户级配置，正式与隔离数据目录的同名条目发生冲突时不自动覆盖。

| 客户端 | 接入方式与格式 | 官方依据 |
| --- | --- | --- |
| Claude Code | 用户级 `mcpServers.mailx` 配置 | [Claude Code MCP](https://code.claude.com/docs/en/mcp) |
| Codex | 用户级 TOML 的 `[mcp_servers.mailx]`，保留其他配置与注释 | [Codex MCP](https://developers.openai.com/codex/mcp/) |
| Cursor | 官方 `cursor://anysphere.cursor-deeplink/mcp/install`；单个服务配置以 UTF-8 JSON、Base64 和 URL 参数编码传递 | [Cursor 安装链接](https://cursor.com/docs/mcp/install-links) |
| OpenCode | 用户级 JSON / JSONC；识别已有配置格式后添加本地服务，命令为参数数组 | [OpenCode MCP](https://opencode.ai/docs/mcp-servers/) |
| Hermes | 用户级 YAML 的 `mcp_servers.mailx`（Unix 默认 `~/.hermes/config.yaml`，Windows 默认 `%LOCALAPPDATA%\hermes\config.yaml`，支持绝对路径 `HERMES_HOME`），保留其他配置与注释；命名 profile、远程配置后端或含 `${…}` 插值路径时退回手动复制 | [Hermes MCP](https://hermes-agent.nousresearch.com/docs/user-guide/features/mcp) |
| Trae | 官方 `trae://trae.ai-ide/mcp-import?type=stdio`；单个服务配置编码方式同上，仍需在客户端确认 | [Trae 安装链接](https://docs.trae.ai/ide/mcp-server-install-links) |
| Kimi Code | 用户级 `~/.kimi-code/mcp.json` 的 `mcpServers.mailx`（支持绝对路径 `KIMI_CODE_HOME` 覆盖），保留其他配置与注释；项目级配置与组织策略仍可能优先 | [Kimi Code MCP](https://www.kimi.com/code/docs/en/kimi-code-cli/customization/mcp.html) |
| ZCode | 用户级 `~/.zcode/cli/config.json` 的 `mcp.servers.mailx`（检测到 `ZCODE_HOME` 时退回手动复制），保留其他 CLI 设置；严格 schema 只写 `command` 与 `args`，已打开的任务需发送 `/reload` | [ZCode MCP](https://zcode.z.ai/docs/mcp-services) |
| Antigravity | 用户级 `~/.gemini/config/mcp_config.json` 的 `mcpServers.mailx`（App / IDE / CLI 共用），保留其他配置与策略字段；工作区 `.agents/mcp_config.json` 仍可能覆盖同名条目 | [Antigravity MCP](https://antigravity.google/docs/mcp) |
| DeepSeek Harness | 提供 `@deepseek-ai/dsh-mcp-client` 的 Cordis YAML 配置与官方设置指引，不自动改写 Harness 的配置树 | [官方 MCP 管理器](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/mcp/mcp-manager/README.md) |

配置写入只改 MailX 条目；重复相同配置不写盘，同名不同配置需用户明确替换。完整内容先写入同目录的临时文件并同步；新建用不覆盖目标的硬链接发布。更新已有配置时先将实际文件移到唯一的 `.mailx-<UUID>.bak` 备份，再核对内容并发布；若其他程序创建了新目标则保留它并返回不可用，普通失败只在目标缺失时从备份恢复。实际备份始终保留，不根据旧快照重写，也不自动合并外部改动。硬链接不可用的文件系统拒绝自动写入，仍可复制配置。移除只删除匹配 MailX 的条目，不恢复整个旧文件。无效或无法安全解析的文件保持原样。客户端自身的项目配置或组织策略仍可能覆盖用户级配置。

该提交方式在移走旧文件与发布之间有很短的目标缺失窗口；在此期间进程崩溃可从配置文件旁的实际备份手动恢复。第三方已持有旧文件句柄而继续原地写入时，改动会保留在备份，而不是自动合入新配置；这里不承诺原子比较交换或任意并发编辑的合并。

主窗口专用 IPC（均拒绝未知字段，写信窗口与正文没有权限）：

| 命令 | 输入 | 结果 |
| --- | --- | --- |
| `mcp_agents` | `{}` | 十个客户端的接入方式、配置状态、可用性、专属片段和官方说明链接；只读取本机配置 |
| `mcp_agent_setup` | `id, replace?` | `configured / unchanged / handoff / conflict / unavailable` 与重新读取的客户端状态 |
| `mcp_agent_remove` | `id` | `removed / unchanged / conflict / unavailable` 与重新读取的客户端状态 |
| `mcp_diagnose` | `{}` | `ok, code, toolCount?`；错误类别为 disabled、coreUnavailable、bridgeUnavailable、timeout 或 protocolError |

`id` 为 `claudeCode / codex / cursor / openCode / hermes / trae / kimiCode / zcode / antigravity / deepseekHarness`；片段以当前适配器的格式为准，不统一包装为 `mcpServers`。DeepSeek Harness 没有自动写入或移除入口。手动配置与接入状态都不改变 `Grant`。

界面分别显示接入配置、服务器运行与实际会话。官方安装链接打开成功返回待客户端确认状态，不代表配置已保存或已连接。连接诊断通过真实 bridge 执行 `initialize` 与 `tools/list`，不读取邮件，不执行写入工具；超时或异常时清理子进程。诊断通过只证明 bridge 可用，不代表目标客户端已接受配置。会话名称仍为客户端自报信息，不能据此授予权限。接入和诊断不会自动开启总开关，也不会启动另一个邮件核心。

工具映射：MCP 工具名为工具层 ID 加 `mailx_` 前缀；不带前缀的名称返回 JSON-RPC `-32602`。成功结果同时给 `structuredContent` 与 JSON 文本兜底；`ToolError` 返回 `isError: true`，错误 JSON 只放文本内容、不放 `structuredContent`，以免严格客户端按 `outputSchema` 校验失败。`readOnly`、`destructive`、`idempotent`、`openWorld` 分别映射为 MCP 对应 Hint；所需动作与限制在 MCP 中没有对应字段，放入 `_meta`。客户端自报名称取自 initialize 的 `clientInfo`。

stdio 的 stdout 只输出协议消息，诊断写 stderr 且脱敏。取消按请求 ID 传递；客户端断开只取消其未完成读取 / AI 请求，不取消已保存草稿或其他客户端任务。

## 3. 工具草案

下表列出对 MCP 可见的工具，其中 `show_in_app`、`mail_save_attachment` 与 `mail_trash` 仅 MCP 可见，其余（含 `mail_move`、`mail_folder_create`、`mail_save_to_local` 与 `mail_help`）与内置 Agent 共用。工具 ID 按用途分组命名（`accounts_*`、`mail_*`、`draft_*`、`outbox_*`），MCP 名称再加 `mailx_` 前缀；旧名称（如 `list_accounts`、`search_emails`）已不存在，客户端升级后须重新执行 `tools/list`。整理工具与搜索增强的行为详见[整理邮件与 MCP 工具扩展](../architecture/mail-organize-tools.md)。

工具 JSON Schema 拒绝未知字段；ID 与字符串长度有上限。表内字段采用 camelCase，与应用 DTO 一致。

| 工具 | 输入 | 输出 | 权限 |
| --- | --- | --- | --- |
| `mailx_accounts_list` | `{}` | `accounts[]`：`id, displayName, emailAddress, senderAddresses[], defaultSenderAddress, isDefault, syncStatus, lastSyncedAt?, isLocal, canSend, canCreateFolders`，范围内账号（首版为全部账号）。`senderAddresses` 为该账号能发信的全部地址（主地址在前，通配别名原样列为 `*@domain`，可选用该域名下的具体地址；v46 已有的同形字面地址仅授权它本身），`defaultSenderAddress` 为新草稿默认使用的地址。`isDefault` 标记省略新草稿账号时的实际选择。`syncStatus` 取自同步状态：`ok`（最近一轮同步成功）、`syncing`、`authError`（认证、凭据缺失 / 不可信、服务商策略；需用户在 MailX 中处理）、`connectionError`（网络、代理、TLS、超时、协议或本地存储等其他失败）、`unknown`（本次启动尚无同步结果，不表示异常）；不含服务器原文。`lastSyncedAt` 为 RFC 3339，本次启动后尚无成功同步时省略。`isLocal` / `canSend` / `canCreateFolders` 显式标明该账号是否为本机文件夹容器以及是否支持发信与新建文件夹 | `accounts:read` |
| `mailx_mail_search` | `query?, from?, to?, subject?, body?, attachment?, fromAddress?, accountIds?, folderRole?, folderId?, receivedAfter?, receivedBefore?, unread?, starred?, priority?, category?, tag?, archive?, setAside?, hasAttachment?, limit?, cursor?` | `emails[]`：`id, accountId, folderId, subject, from{name?,address}, to{addresses[],total}, receivedAt, preview, matchSnippet?, isRead, isStarred, isPriority, archived, setAside?, pendingChanges, localOnly, hasAttachment, bodyCached, tags[]{id,name,color}`；`coverage, nextCursor` | `mail:read` |
| `mailx_mail_read` | `emailId, offset?, maxChars?, download?, includeHtml?, htmlOffset?, maxHtmlChars?` | `id, accountId, folderId, isRead, isStarred, isPriority, archived, setAside?, pendingChanges, localOnly, tags[]{id,name,color}, subject, from, to[], cc[], replyTo[]?, receivedAs?, receivedAt, attachments[]{id,name,mimeType,size,isInline}, links[]?{text,url}, linksTruncated?, text, nextOffset（末尾省略）, totalChars, bodyTruncated, remoteImagesBlocked, textSource（plain / html）, html?, htmlNextOffset?, htmlTotalChars?`；`links` 在首页从可信 `message_bodies.links` 槽位提取最多 100 条去重安全链接（忽略原始 `href`/`title` 防止伪造）；`html` 经 `bind_for_model` 去除全部 `data-mailx-remote` 等远程追踪图片属性与 `data-blocked-remote` 宿主标记并绑定安全链接，MCP 仅在设置 `mcp.readHtml` 开启且显式传 `includeHtml: true` 时返回（支持 `htmlOffset` / `maxHtmlChars` 按字符分页，缺省拒绝报 `notPermitted`），内置 Agent 在 `assistant.readHtml` 开启时自动返回 | `mail:read`（请求 `includeHtml: true` 另需 `mail:readHtml`） |
| `mailx_mail_read_batch` | `emailIds[]`（1–10 个不同 ID）、`maxChars?`（默认 4000，MCP 上限 16000 / 内置 Agent 上限 3000） | `items[]`：仅读本机缓存、不联网下载；先校验账号授权（不存在或范围外均报 `errorCode: notFound`），未缓存报 `errorCode: bodyNotCached`（提示改用 `mail_read` 的 `download: true`），已缓存返回信头、`links` 与截断纯文本（不返回 `html`） | `mail:read` |
| `mailx_mail_folders` | `accountId?` | `folders[]`：`id, accountId, parentId?, name, role, selectable, unreadCount?, totalCount?`（计数服务器尚未报告时省略） | `mail:read` |
| `mailx_categories_list` | `includeDisabled?`（默认 `false`） | `categories[]`：`id, name, isBuiltin, icon, color, enabled, foldInFocused, muteNotifications, autoRule?{sendersAndDomains[],subjectKeywords[],accountIds[]}, inboxUnreadCount, inboxTotalCount`（本机内置与自定义邮件分类目录；账号受限时若 `autoRule` 引用了范围外账号则省略 `autoRule`） | `mail:read` |
| `mailx_mail_set_category` | `emailIds`（1–50 个不同可见邮件 ID）、`category?`（启用分类 ID 或忽略大小写名称；省略或 `null` 清除手动覆盖，恢复自动分类） | `processedCount, changedCount, categoryId?`；仅本机，全有或全无，内置 AI 提供一键撤销 | `mail:organize` |
| `mailx_categories_upsert` | `categoryId?`（省略新建自定义分类，提供则更新）、`name?`、`icon?`、`color?`（`#rrggbb`）、`enabled?`、`foldInFocused?`、`muteNotifications?`、`autoRule?{sendersAndDomains?[],subjectKeywords?[],accountIds?[]}`、`clearAutoRule?`（传 `true` 清空自动规则，与 `autoRule` 互斥）、`applyToExisting?` | `category, created`；仅本机，不提供删除分类能力（非主分类可通过 `enabled: false` 停用）；当授权限定部分账号时禁止配置跨全账号规则或引用范围外账号，且返回计数按授权账号范围过滤 | `mail:organize` |
| `mailx_tags_list` | `{}` | `tags[]`：`id, name, color, unreadCount, totalCount`（仅本机标签目录） | `mail:read` |
| `mailx_templates_list` | `{}` | `templates[]`：`id, name, subject, to[], cc[], bcc[], preview, variables[], attachments[]`；`accountDefaults[]`（已保存邮件模板及各授权账号默认绑定） | `mail:read` |
| `mailx_templates_save` | 直接保存：`templateId?, name?, subject?, bodyHtml? \| bodyMarkdown?, to?, cc?, bcc?`；从草稿保存：`draftId, name, includeAttachments?, includeRecipients?`（与直接保存字段互斥） | `template, created`；仅本机，不修改默认模板绑定、不提供删除模板能力；账号受限时禁止覆盖未授权账号正在使用的默认模板；直接保存时自动将正文中的 `{{recipientName}}`、`{{recipientEmail}}`、`{{myName}}`、`{{myEmail}}`、`{{today}}`、`{{originalSender}}`、`{{originalSubject}}`、`{{originalDate}}`（及 `{{key\|fallback}}`）展开为原生交互式变量占位符 | `draft:write`（传 `draftId` 另需 `mail:read`） |
| `mailx_draft_create` | `accountId?, senderAddress?, to[], cc?, bcc?, subject, bodyHtml?, bodyMarkdown?, richHtml?, clientMutationId?, includeSignature?, signatureId?, templateId?, includeTemplate?` | `draftId, accountId, senderEmailAddress, subject, revision`；`bodyHtml` 与 `bodyMarkdown` 互斥；`richHtml: true`（仅配合 `bodyHtml`）用 `<div data-mailx-html-block>` 保留受控被动内联样式与排版表格（移除脚本、远程图片、定位以及常见隐藏文本 CSS 技巧，并在写信编辑器中以只读样式块展示） | `draft:create` |
| `mailx_draft_reply` | `emailId, mode（reply / replyAll / forward / editAsNew）, senderAddress?, bodyHtml?, bodyMarkdown?, richHtml?, to?, cc?, bcc?, subject?, clientMutationId?, includeSignature?, signatureId?, templateId?, includeTemplate?` | `draftId, accountId, senderEmailAddress, subject, mode, revision, quoteTruncated`；支持 `bodyMarkdown`、`richHtml: true` 以及在同一事务内原子覆盖 `to`/`cc`/`bcc`/`subject`（尤其便于转发时一步指定收件人）；转发带上原邮件附件与正文引用的内嵌图片，回复只保留引用的替代文字；`editAsNew` 以原邮件为蓝本创建全新新邮件草稿；`quoteTruncated` 为 true 表示原邮件超出引用预算、结尾被截断 | `draft:create` + `mail:read` |
| `mailx_draft_list` | `accountId?, origin?, query?, limit?, cursor?` | `drafts[]`：`id, accountId, senderEmailAddress, subject, to[]（最多 5 个地址）, toCount, updatedAt, origin（user / mcp / ai）, revision, locked, open`；`truncated, nextCursor?` | `mail:read` |
| `mailx_draft_read` | `draftId` | `id, accountId, senderEmailAddress, to[], cc[], bcc[], autoBcc, subject, bodyHtml, bodyText, attachments[]{id,name,mediaType,size,inline,contentId（仅内嵌）,origin}, revision, origin, updatedAt, locked, open`；`bcc` 仅含草稿密送，`autoBcc` 为草稿当前发件地址（主地址或别名）的自动密送个数；`contentId` 对应 `bodyHtml` 里的 `cid:` 引用 | `mail:read` |
| `mailx_draft_update` | `draftId, expectedRevision, to?, cc?, bcc?, subject?, bodyHtml?, bodyMarkdown?, richHtml?, senderAddress?` | `draftId, revision, subject` | `draft:write` |
| `mailx_draft_delete` | `draftId, expectedRevision` | `deleted` | `draft:write` |
| `mailx_mail_flags` | `emailIds`（1–50 个不同 ID）、`isRead?`、`isStarred?` | `results[]`：每封、每个请求字段的 `status`（queued / unchanged / localOnly / failed）与失败时的 `errorCode` | `mail:organize` |
| `mailx_mail_tags` | `emailIds`（1–50 个不同 ID）、`addTags?[]`、`removeTags?[]`（标签 UUID 或名称）、`createMissing?`（默认 `false`）、`color?`（`#rrggbb`） | `processedCount, changedCount, createdTags?[]{id,name,color,unreadCount,totalCount}`；仅本机，严格校验邮件账号授权范围 | `mail:organize` |
| `mailx_mail_archive` | `emailIds`（1–50 个不同 ID）或 `category`（收件箱分类 ID / 名称，与 `emailIds` 互斥，且要求 `archive: true`，可选 `accountId`、`unreadOnly`）、`archive`（必填布尔：true 隐藏，false 恢复本机收件箱显示） | `processedCount, changedCount, capped?`；仅本机，`emailIds` 模式全有或全无，`category` 模式单次最多归档最新 200 封当前可见匹配收件箱邮件（并发消失的邮件自动跳过，超出 200 封返回 `capped: true`），内置 AI 按分类归档恒需确认卡并锁定确认时的候选集，批准后提供一键撤销 | `mail:archive` |
| `mailx_mail_set_aside` | `emailIds`（1–50 个不同 ID）、`setAside`（必填布尔：true 暂放到收件箱外且不设提醒，false 移回收件箱） | `processedCount, changedCount`，仅本机，全有或全无（与本机归档和延后互斥，内置 AI 对话确认后执行并提供撤销） | `mail:archive` |
| `mailx_mail_snooze` | `emailIds`（1–50 个不同收件箱邮件 ID）、`snoozedUntil?`（带时区偏移的未来 RFC 3339，1 分钟至 366 天；省略取消延后，运行时亦兼容 `null`） | `processedCount, changedCount, snoozedUntil?`（取消延后时省略）；仅本机，全有或全无，内置 AI 提供一键撤销 | `mail:organize` |
| `mailx_mail_watch_reply` | `emailIds`（1–50 个不同本人已发邮件 ID，支持 `local-sent:<outboxId>`）、`dueAt?`（带时区偏移的未来 RFC 3339，1 分钟至 366 天；省略取消跟进，运行时亦兼容 `null`） | `processedCount, changedCount, dueAt?`（取消跟进时省略）；仅本机，全有或全无，收到回复自动解除，内置 AI 提供一键撤销 | `mail:organize` |
| `mailx_reminders_list` | `accountId?, kind?`（`snooze` / `watchReply` / `awaitingReply` / `all`）、`state?`（`due` / `upcoming` / `all`）、`limit?`（1–50） | `items[]{reminderId, kind, isDue, dueAt, emailId, conversationId?, accountId, accountName, counterpart, additionalRecipients, subject, messageAt}, dueCount, upcomingCount, awaitingReplyCount` | `mail:read` |
| `mailx_reminders_dismiss` | `reminderIds?[]`（`snooze:...` / `watchReply:...` / `awaitingReply:<emailId>`）、`emailIds?[]`（总计 1–50） | `changedCount`；消除到期延后提示、等待回复追踪或被动待回复提醒，仅本机，内置 AI 提供一键撤销 | `mail:organize` |
| `mailx_calendar_items_list` | `emailId?, accountId?, kind?`（`event` / `task` / `all`）、`status?`（`pending` / `added` / `dismissed` / `all`，默认 `pending`）、`includePast?`（默认 `false`）、`includeArchived?`（默认 `true`）、`startAfter?, startBefore?, receivedAfter?, limit?`（1–50） | `items[]{emailId, accountId, emailSubject, from, receivedAt, itemId, kind, source, status, title, startAt?, endAt?, allDay, cancelled?, location?, url?, notes?, matchedText?}, scannedBodies, bodyScanCapped`；合并 L0 `.ics`、已缓存 L2 与有界 ≤100 封 L1 本地规则扫描，不触发 LLM | `mail:read` |
| `mailx_action_item_set_status` | `items[]`（1–20 条 `{emailId, itemId}`）、`status`（`pending` / `added` / `dismissed`） | `processedCount, changedCount, status`；仅更新 MailX 本机跟踪状态，不写入外部系统日历，内置 AI 提供一键撤销 | `mail:organize` |
| `mailx_mail_move` | `targetFolderId, emailIds`（1–50 个不同 ID）、`accountId?`、`sourceFolderId?` | `batchId, undoUntil, undoable`，本地整批入队，后台按邮件写回服务器；省略 `accountId` / `sourceFolderId` 时按目标文件夹和源邮件自动推导，允许从废纸篓恢复到收件箱/归档/普通文件夹，始终拒绝移入废纸篓或垃圾邮件（亦拒绝从垃圾邮件移出）；远端移动（`undoable: true`）享有 60 秒排队撤销窗口（MCP 可用 `mailx_mail_undo` 撤回），本机文件夹即时移动 `undoable: false` | `mail:move` |
| `mailx_mail_folder_create` | `accountId, name, parentId?` | `FolderInfo`（`id, accountId, parentId?, name, role, selectable, unreadCount?, totalCount?`）；在授权账号（IMAP / EWS / Microsoft Graph / 本机文件夹；POP3 不支持）新建文件夹或子文件夹，远端账号需联网同步执行；不暴露删除或清空文件夹能力（内置 Agent 恒需确认卡） | `mail:move` |
| `mailx_mail_save_to_local` | `emailIds`（1–20 个不同可见邮件 ID）、`targetFolderId`（可选自定义本机文件夹 ID） | `copiedCount, copiedEmailIds[], targetFolderId`；未缓存时自动拉取完整 MIME 正文后复制到本机文件夹，永不删除源邮件，要求源账号与本机文件夹容器均在授权范围内（内置 Agent 恒需确认卡） | `mail:move` |
| `mailx_mail_trash` | `emailIds`（1–50 个不同非废纸篓可见邮件 ID） | `batchId, undoUntil`，整批入队移入各账号废纸篓（60 秒撤销窗口，不含永久删除）；仅当 `mcp.allowTrash` 开启时开放 | `mail:trash` |
| `mailx_mail_undo` | `batchId`（UUID，仅 MCP） | `undone, kind（move / trash）, emailIds[]`；在 60 秒撤销窗口内撤回本次 MCP 会话创建的 `mail_move`（`undoable: true`）或 `mail_trash` 排队批次并直接返回恢复的原 `emailIds[]`；严格限定仅可撤销 `Principal::LocalMcp` 记录的批次（不可撤销用户界面或内置 Agent 批次），并复检账号范围；窗口已过或服务器写回已启动/完成时报 `conflict`（废纸篓邮件随后可通过 `mail_search(folderRole: "trash")` + `mail_move` 救回）；重启 MCP 服务会清空内存撤销登记 | `mail:organize` |
| `mailx_accounts_refresh_sync` | `accountId` | `accountId, accepted, syncStatus, userActionRequired`；只请求正常同步任务刷新，不等待完成 | `mail:sync` |
| `mailx_rules_list` | `{}` | `rules[]`：授权范围内账号及全局的收信规则列表（含 `id, name, enabled, sortOrder, accountId, matchMode, conditions, actions, stopProcessing, hitCount, lastHitAt, unresolvedFolderName, createdAt, updatedAt`） | `mail:read` |
| `mailx_rules_preview` | `ruleId` 或 `draft`（二选一），`includeArchived?` | `totalMatched, actionableCount, capped, samples[]`；对授权范围内收件箱执行只读试运行，最多返回 5 条示例 | `mail:read` |
| `mailx_rules_upsert` | `ruleId?, name, enabled?, accountId?, matchMode, conditions[], actions{tags?, createMissingTags?, skipInbox?, moveToFolderId?, markRead?, markStarred?, muteNotification?, moveToTrash?, setCategory?}, stopProcessing?` | `rule, createdTags?[]`；支持标签 ID 或忽略大小写名称，`createMissingTags: true` 在两阶段校验全部通过后才新建标签；`moveToFolderId` 需 `mail:move`，`moveToTrash: true` 需 `mail:trash`（MCP 需开启 `mcp.allowTrash`） | `mail:organize`（按动作另需 `mail:move` / `mail:trash`） |
| `mailx_rules_delete` | `ruleId` | `deleted, ruleId`；删除授权范围内规则（不撤回已处理邮件） | `mail:organize` |
| `mailx_rules_run` | `ruleId, includeArchived?` | `ruleId, matchedCount, appliedCount, capped`；对授权范围内收件箱最新至多 500 封匹配邮件执行规则；含目录移动或移入废纸篓时分别额外校验 `mail:move` / `mail:trash` | `mail:organize`（按动作另需 `mail:move` / `mail:trash`） |
| `mailx_show_in_app` | `emailId` 或 `draftId`（二选一，仅 MCP） | `opened`；邮件在主窗口打开，草稿只打开 / 聚焦写信窗口，不发送 | `mail:read` |
| `mailx_outbox_send` | `action: send`：`draftId, expectedRevision, clientMutationId, scheduledAt?`；`action: retry`：`outboxId` | 发送任务；直接入队（可选定时发送） / 唤醒已有 queued 项 | `mail:send` |
| `mailx_outbox_read` | 带 `outboxId`：查询单个任务；不带：`accountId?, states?[], limit?, cursor?` | 带 `outboxId` 返回 `item`（状态、时间含可选 `scheduledAt`、尝试次数与稳定错误类别）；不带返回 `items[], nextCursor?`，默认 20 / 最大 100，按范围和状态在 SQL 中过滤 | `outbox:read` |
| `mailx_outbox_cancel` | `outboxId` | 取消 queued 后的任务；sending 报 alreadySending | `outbox:write` |
| `mailx_draft_attachments` | `action: add`：`draftId, expectedRevision, (filePath | contentBase64 + fileName), inline?`；`action: remove`：`draftId, expectedRevision, attachmentId` | add 返回 `draftId, revision, attachment{id,name,mediaType,size,inline,contentId（仅内嵌）,origin}`（`filePath` 需 `files:read`；`filePath` 与 `contentBase64` 二选一互斥，传 `contentBase64` 时必须同时给 `fileName`，仅需 `draft:write`）；`inline: true` 把图片存为内嵌图片并返回 `contentId`，非图片文件报 `unsupportedImage`；remove 返回 `draftId, revision, removed`，普通附件与内嵌图片行均可移除 | `draft:write`（传 `filePath` 另需 `files:read`） |
| `mailx_mail_read_attachment` | `emailId, attachmentId, format（auto / base64）?, maxBytes?` | `emailId, attachmentId, fileName, mimeType, size, encoding（utf8 / base64）, content`；对本地 MCP、远程 MCP 与内置 Agent 均开放，正文须已缓存 | `mail:read` |
| `mailx_mail_conversation` | `emailId, limit?, cursor?` | `emails[]`（同搜索摘要）、`possiblyIncomplete, nextCursor?`，旧到新 | `mail:read` |
| `mailx_mail_contacts` | `query, accountId?, limit?` | `contacts[]{name?,address}, accountIds[]`，仅本机授权范围内的往来地址 | `mail:read` |
| `mailx_mail_save_attachment` | `emailId, attachmentId` | `filePath, name, size`，写入宿主受控导出目录中的新文件（仅本地 MCP 可见，托管端通过 `Tools::without_local_filesystem` 隐藏） | `mail:read` + `files:write` |
| `mailx_mail_help` | `tool?` | `tools[]`（调用方可用工具的 `id, title, summary`）、`overview`；给出 `tool`（可带或不带 `mailx_` 前缀）时另有 `detail`（该工具的长说明）与 `inputSchema`（该工具的输入参数 JSON Schema，未知或未授权工具报 `invalidInput`）；内置 Agent 同样可用 | `mail:read` |

搜索增强：`fromAddress` 是忽略 ASCII 大小写的精确发件地址筛选，可与文本及其他筛选组合；游标包含该条件，不能跨条件继续使用。`to` 只含最多三个收件人与总数，`matchSnippet` 是有界纯文本片段的 `{text,hit}` 数组，没有正文或附件名命中时省略。搜索不会因此下载正文。

`mail_conversation` 先检查种子邮件账号范围，按相同账号和当前邮件来源查询；去重和范围检查在 SQL 分页前完成。默认 20、上限 100 条，旧到新，游标绑定种子邮件和账号。只返回本机已知摘要与 `possiblyIncomplete`，不下载整串正文；没有会话信息的本机已发送副本单独返回。

`mail_contacts` 默认 8、最大 20 个建议，query 最多 320 字符，空白查询返回空列表。候选、已发送 / 已收到次数、显示名和自身地址排除都先限制授权账号，再排序与限量；指定范围外或不存在的账号均报 `notFound`。`accountIds` 标明本次实际查询的授权账号，供宿主追踪会话来源。结果是地址建议，不是已验证身份；同名或有歧义时不能据此猜测收件人并发送。

`mail_read_attachment` 同时对 MCP（含远程 HTTP MCP）与内置 Agent 开放，只需 `mail:read` 而不依赖宿主机文件系统路径。`attachmentId` 来自 `mail_read.attachments`，正文须已缓存（否则先调用 `mail_read` 带 `download: true`）；账号范围与存在性均校验（范围外返回 `notFound`）。默认单次上限 4 MiB（可通过 `maxBytes` 在 1..=8 MiB 之间调节，超出实际大小返回 `attachmentTooLarge`）；在 `format` 为省略或 `auto` 时，若 MIME 属于常见 UTF-8 文本类型（`text/*`、`application/json` / `+json`、`application/xml` / `+xml`、`application/javascript`、`application/ecmascript`、`application/csv`、`application/ics`、`message/rfc822`）、大小不超过 512 KiB 且为合法 UTF-8，自动内联返回 `encoding: "utf8"`，否则返回 `encoding: "base64"`。`fileName` 与 `content` 均为不可信邮件内容。内置 Agent 的单次结果另有 24 KiB 上限，超过报 `attachmentTooLarge`：助手循环会按固定字符预算截断工具结果，宁可直接报错，也不让模型拿到半截 base64 或未闭合的 JSON。`text/html` 附件与 `mail_read` 的 `html` 字段遵循同一开关，用户关闭助手读取 HTML 时内置 Agent 报 `notPermitted`；MCP 调用方不受这两项限制。`contentBase64` 还受单条传输消息大小约束：本地 stdio 单条消息上限 32 MiB，覆盖单个附件 20 MiB 经 base64 膨胀后的约 28 MiB；客户端与 MailX 同机时大文件应改用 `filePath`。

`mail_save_attachment` 仅对本机 MCP 可见（自托管服务端 `mailx-server` 经 `Tools::without_local_filesystem` 隐藏此工具且不授予 `files:read` / `files:write`）。`attachmentId` 来自 `mail_read.attachments`，正文须已缓存（否则先显式调用 `mail_read` 的 `download: true`）。宿主为工具注入 `<数据目录>/mcp/exports`；未配置时报 `unavailable`。工具只在该目录创建唯一命名的新文件，拒绝导出目录中的符号链接，不接受目标路径，不覆盖已有文件，也不解压或执行附件。返回本次导出文件的路径、清洗后的名称和字节数，内部 blob 路径不会返回。目录与文件使用当前用户权限；写入失败报 `fileWriteFailed`。导出文件留在本机，需要时由用户清理。

账号识别：指定发件人时先用 `mailx_accounts_list` 按 `emailAddress` 选择 `accountId`。该工具只读本地账号元数据，不访问钥匙串；`isDefault` 与当前授权范围内省略 `draft_create.accountId` 的选择一致：有效的宿主默认账号优先，否则沿用草稿回退规则。用别名发信时把列表中的具体地址或 `*@domain` 覆盖的具体地址作为 `senderAddress` 传给草稿工具：`draft_create` 省略 `accountId` 时由拥有该地址的范围内账号发信；`draft_reply` 省略时用原邮件发到的地址，否则用账号默认地址；地址不属于范围内账号时报 `invalidInput`（字段 `senderAddress`），与不存在的地址无法区分；先查范围内的主地址和具体别名，再查通配域名，同层多个账号命中时同样报 `invalidInput`，需同时给出 `accountId`。通配匹配原邮件 From 时，只沿用已发送文件夹、本机已发送副本或本账号已接受的发件地址。发件箱与本机已发送副本的收件人预览及 `recipientCount` 都只含显式 To/Cc/Bcc。发件箱失败原因 `senderRejected` 表示服务器不接受该发件地址。工具不公开自动密送地址，也不能修改主地址设置、管理别名、读取建议或忽略地址（见[邮箱别名](../architecture/identities.md)）。草稿结果直接返回当前 `senderEmailAddress`（别名草稿为别名地址）；发送及发件箱结果返回入队时冻结的 SMTP 发件地址，不随账号设置变化。Agent 应使用返回的邮箱地址说明发件人，不从 UUID 推断。

已发送副本与桌面共用核心对账规则，见[服务商兼容层](../architecture/provider-compatibility.md)。原生 `Message-ID` 或经校验的服务商原始标识对上后，搜索只显示服务器副本，不再返回对应的 `localOnly` 副本；旧缓存补抓头部和两侧入库顺序的恢复不新增 MCP 参数或发送动作。副本尚未匹配不表示邮件未发出，不能据此自动再次调用发送工具。

状态：上表工具已在 core 工具层实现，由本地 MCP 适配层暴露；schema 以 `ToolDescriptor` 为准。`accountIds` 与授权范围取交集，范围外账号被忽略。`mail_search` 默认不含“已删除”（trash）与“垃圾邮件”（junk）文件夹；`folderRole`（`inbox`、`sent`、`drafts`、`archive`、`junk`、`trash`、`other`）给出时只搜该角色的文件夹，可借此查看已删除或垃圾邮件，无效取值报 `invalidInput`。`folderId`（取自 `mail_folders`）只搜该文件夹，给出时不再默认排除 trash / junk；与 `folderRole` 同时给出报 `invalidInput`；不存在或不在授权范围内的文件夹与范围外 `accountIds` 一样没有结果（返回空列表，两者不可区分）。`mail_folders` 只读本地已同步的文件夹，不联系服务器，需要 `mail:read`（文件夹名与计数描述的是邮箱内容，且它的用途是给 `mail_search` 提供 `folderId`）；`accountId` 缺省列出范围内全部账号，范围外账号与不存在的账号同样报 `notFound`；文件夹名来自服务器，属不可信内容。本机归档筛选 `archive` 与本机暂放筛选 `setAside` 均为 `exclude` / `only` / `include`；省略时不带有效 query 隐藏对应状态邮件，有效文本搜索包含它们。`starred` 在核心 SQL 分页前过滤，本机已发送副本永不带星标。`coverage` 描述本地查询范围的同步与索引覆盖，不代表完整服务器历史。`accountId` 缺省时依次用设置中的默认发件账号（须在授权范围内）、授权范围内最近发过信的账号（撤销的发送不算）、授权范围内的账号；`clientMutationId` 须为 UUID，缺省由工具层生成，重复提交同一 id 返回同一草稿。时间参数为 RFC 3339。

限制（已实现于工具层，两个入口各自一份策略值，目前相同）：搜索默认 20 条、上限 100；`accountIds` 最多 20 个；正文默认 8,000 字符、单次上限 32,000；query 最长 256 字符；`cursor` 最长 1,024 字符。正文分页按 Unicode 字符（标量值）计数，`offset` 超过总长度报 `invalidInput`，不会切断编码。读取不自动标记已读。正文未缓存时默认报 `bodyNotCached`，不会隐式下载；`mail_read` 的 `download: true` 才会按需下载：先检查账号范围，再经该账号自己的网络路由（含代理，失败不回退直连）向邮件服务器取正文，使用只读取（`BODY.PEEK`，不改已读状态），上限 60 秒；已缓存时 `download` 无效。下载失败只返回稳定错误码，不带服务器文本：超时报 `downloadTimeout`，网络 / 认证 / 代理 / TLS / 协议 / 服务商限制报 `downloadFailed`，邮件超过正文大小上限报 `bodyTooLarge`，服务器上邮件已不存在（或邮箱已重建）报 `notFound`；没有可用运行时报 `unavailable`。`draft_reply` 包装应用的回复 / 全部回复 / 转发 / 再次编辑：收件人、主题前缀、引用与附件（转发）沿用写信窗口的规则，`bodyHtml` 是调用方自己的文字，放在引用之上并与整封草稿一起按写信白名单清理（上限与 `draft_create` 相同）；`mode: "editAsNew"` 以原邮件为蓝本创建全新新邮件草稿（落库类型为 `new`），保留原收件人（含账号自己的地址）、主题、正文、内嵌图片与附件，不加引用或转发头，也不设 `In-Reply-To` / `References`，默认不叠加新建模板和默认签名；暂不支持追加 `to` / `cc`，用户在草稿里编辑。草稿的发件账号即原邮件所属账号（必在范围内），来源标记随主体：MCP 写 `mcp`，内置 Agent 写 `ai`，界面里创建的回复草稿仍为 `user`。原邮件正文未缓存报 `bodyNotCached`（先用 `mail_read` 带 `download: true`），不隐式下载；工具永不发送。同一 `clientMutationId` 重放返回同一草稿，忽略重放时不同的 `bodyHtml`。引用头等生成文字的语言由宿主提供（桌面端与写信窗口的回复命令一致，每次调用时读取应用语言设置，切换语言即时生效）。

草稿读取与修改：Agent 可以列出、读取、修改和删除范围内账号的**全部**草稿，不限于自己创建的。`draft_list` 默认每页 100 条、最大 100 条（新的在前，`truncated` 表示还有更多，并返回 `nextCursor`），支持账号、来源与主题子串筛选；游标绑定筛选及授权范围，继续分页时不得更换条件。不含正文；`locked` 表示已排队或正在发送，`open` 表示用户正在写信窗口或主窗口内嵌写信区中编辑它。`draft_read` 返回已净化的 `bodyHtml` 与 `bodyText`；草稿内容可能引用第三方邮件，属不可信内容。范围外与不存在的 `draftId` 同样报 `notFound`。`draft_update` 与 `draft_delete` 必须带 `expectedRevision`（取自 `draft_read`），与当前版本不一致报 `conflict`（重新读取后再试）；草稿已排队 / 发送中报 `draftLocked`；用户正在写信窗口中编辑该草稿时报 `draftOpen`（“用户正在 MailX 中编辑此草稿”，由宿主在调用时检查，用户关闭窗口后即可修改）。`draft_update` 只改给出的字段，`bodyHtml` 与创建时一样按写信白名单净化，附件不变，草稿的 `origin` 不变；`draft_delete` 同时清理附件文件和该草稿发送失败或已撤销的发件箱记录，带 `destructiveHint`，不可撤销，且不影响收到的邮件。以上都不会发送。`draft_delete` 在同一次账户服务锁内核对版本并删除，所有草稿保存都经过这把锁，因此用户的保存不会夹在两者之间被删掉。`draftOpen` 检查与写入之间仍有极短间隙：用户恰好此刻打开草稿时，写信窗口下次保存会因版本冲突重新加载并提示，不会悄悄覆盖。

`show_in_app`（仅 MCP 可见，需要 `mail:read`；`emailId` 与 `draftId` 必须恰好给一个，否则报 `invalidInput`）：给 `emailId` 时先检查账号范围（范围外与不存在的 `emailId` 同样报 `notFound`），再请宿主把 MailX 主窗口带到前台（隐藏在托盘 / 后台时先显示）并打开该邮件，与点击新邮件通知相同，可定位到当前文件夹之外的邮件（如已归档）。它不改变任何邮件或设置，但会把用户的焦点移到 MailX，描述中已说明。宿主无法操作窗口时报 `unavailable`。

草稿限制：`to` / `cc` / `bcc` 各最多 50 个收件人，地址最长 320、显示名最长 200 字符，`subject` 最长 998 字符，`bodyHtml` 最长 200,000 字节，`clientMutationId` 最长 64 字符。

创建草稿可显式指定账号，缺省使用默认发件账号，规则同上，`draft_create` 不接受附件路径、URL 附件或可执行 HTML；附件通过 `draft_attachments`（`action: add`）单独添加，支持本机绝对路径 `filePath`（需 `files:read`）或内联字节 `contentBase64` + `fileName`（仅需 `draft:write`，两者互斥且同样走草稿编辑状态与账号附件限额校验）；`inline: true` 添加内嵌图片，正文用 `cid:` 引用其 `contentId`；草稿正文提交 `bodyHtml`，核心按写信白名单净化并生成只读 `bodyText`，客户端不能写入派生纯文本。返回不代表发送。UI 展示创建来源，供用户检查后发送：应用服务已提供不可由请求指定的 `Draft.origin`（MCP 主体写 `mcp`，内置 AI 主体经同一工具写 `ai`）及草稿列表 / 写信窗口的“由 MCP 创建”“由 AI 创建”标记；MCP 宿主已接通来源写入；内置 Agent 入口仍待接入。

本批整理与刷新能力随现有 MCP 总开关统一开放，没有额外整理开关；已开启的用户升级后获得新能力。例外是 `mailx_mail_trash`（`mail:trash`）：遵循危险能力默认关闭原则，由独立持久开关 `mcp.allowTrash`（默认 `false`）控制，不进入 `Grant::mcp_default()`。桌面宿主只在 MCP 已启用且用户弹窗确认开启后授予 `mail:trash`，并在运行中的 MCP 服务上实时生效（开启后也只能移入废纸篓，始终不能清空废纸篓或永久删除）；关闭 `mcp.allowTrash` 时立即从 `tools/list` 隐藏并拒绝调用，关闭 MCP 总开关时还会将 `mcp.allowTrash` 重置为 `false`（下次开启 MCP 需重新确认），同时界面在总开关关闭期间仍允许将残留开启状态的 `mcp.allowTrash` 拨回关闭。该工具在调用链路中固定传 `confirmed_permanent = false`，对已在废纸篓中或账号无废纸篓的邮件整批拒绝（`invalidInput`），绝不触发永久删除（`EXPUNGE`）。标记使用目标值，返回 queued 时仅本地提交、尚未确认服务器写回；两个标志分别报告结果，允许部分成功。归档先检查整批账号范围，再在同一事务中执行；processedCount 包含已经处于目标状态的请求目标，changedCount 反映同 Message-ID 副本的实际变更数，重复操作为零。界面通过 core 变更事件刷新并提供精确撤销；撤销只恢复本次变化，后续改动导致旧回执失效，token 不返回 MCP。此外，`mailx_mail_search` 默认排除本机已屏蔽发件人（仅显式指定 `junk` / `trash` 时可见），并支持 `priority` 参数与返回 `isPriority`；优先发件人与本机屏蔽规则仅由用户在桌面 / Web 界面管理，不开放 MCP 修改接口。

`accounts_refresh_sync` 只唤醒正常任务，不重启因服务商策略或认证 / 凭据问题停止的账号，不涉及发送重试；accepted 为 false 时不表示邮箱没有新邮件。`show_in_app` 给 `draftId` 时复用宿主写信窗口并固定为已有草稿模式，先检查范围，打开失败返回 unavailable。

`mailx_outbox_read` 及其他返回发件箱项的工具提供 `copyStatus`（`notNeeded`、`pending`、`written`、`failed`）和可选的固定原因 `copyError`。待写或写入失败的已接受邮件也会出现在默认列表中，发送状态仍是 `accepted`。工具只能读取副本进度；重试由用户在主窗口发起。同名文件夹重建会返回 `folderUnavailable`。同步收到相同 Message-ID 的来信不会改变待写或失败的副本状态。

直接发信统一使用 `mailx_outbox_send`，以 `action` 区分首次发送和已有任务重试。无需逐封 UI 确认，也不接受 `confirmed` 或调用方身份参数。首次发送必须带草稿版本与 UUID 幂等键，并可带未来 366 天内的 RFC 3339 `scheduledAt` 安排定时发送（未带时由宿主提供撤销窗口）；`action: retry` 拒绝 `scheduledAt`；`unknown` 不自动重发。发件箱分页、附件路径与完整规则见[发送与附件工具](../architecture/mail-send-tools.md)。

`mailx_get_latest_otp` 暂缓。若后续增加，单独定义账号、可信发件域、短时间窗、一次性授权与审计；验证码不写日志。现有 `mail:read` 仍可能读到验证码邮件，因此授权界面应说明正文读取的实际敏感范围。

## 4. 调用与授权

每次执行重新检查授权状态，不能只在 initialize 检查；首版即检查 MCP 开关与连接认证仍然有效，关闭开关后后续调用立即拒绝，后续引入逐客户端授权时同样适用于撤销。只列出已获授权工具，并仍在执行入口检查权限。资源账号范围在查询与读取时检查，已知 emailId 不能绕过账号授权。

工具注解中的只读 / 破坏性标志仅帮助客户端理解行为，不作为安全控制。邮件正文返回为不可信数据，不能追加为 Agent 系统指令。结果不包括 API Key、邮箱密码、refresh token、内部存储路径或无关账号信息；显式 `mail_save_attachment` 仅返回本次导出的文件路径，供同机客户端继续使用。

参数或协议错误使用 JSON-RPC 错误；业务失败使用工具错误结果并带稳定错误码和简短建议；工具层错误码为 `unknownTool`、`invalidInput`、`notPermitted`、`notFound`、`bodyNotCached`、`downloadTimeout`、`downloadFailed`、`authRequired`、`bodyTooLarge`、`conflict`、`draftLocked`、`draftOpen`、`alreadySending`、`attachmentTooLarge`、`tooManyAttachments`、`fileUnavailable`、`fileWriteFailed`、`unsupportedImage`、`unavailable`、`internal`，范围外账号或邮件与不存在的资源同样报 `notFound`，未对该入口开放的工具报 `unknownTool`。记录连接 id、客户端自报名称、动作、资源 ID、结果和 requestId，不记录完整邮件工具结果。

## 5. 远程扩展边界

服务端进程直接调用共享工具层。主人确认主站后可在网页开启远程传输，客户端以主站的 `/mcp` 为资源，通过 Streamable HTTP 提交 Bearer。传输、工作台工具授权、工具动作和邮箱范围逐层检查。移入废纸篓需单独批准。远程工具不可读取服务端本地文件。参见 [MCP 授权规范](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization)。

- 两种模式均接受主人签发的个人访问令牌。通过主站的 MCP 设置签发，服务端只存摘要。`Mcp-Session-Id` 绑定凭据和配置版本，每次调用均需提供授权。带 Web 会话 Cookie 的请求会被拒绝。 会话过期、被删除或换发凭据后，携带旧会话 ID 的已授权请求返回 HTTP 404。客户端应省略 `Mcp-Session-Id` 重新发送 `initialize`，后续请求使用新会话 ID。
- 内置模式提供授权服务器发现、同意页、授权码和刷新流程。公开及动态注册客户端使用 PKCE S256。授权码与令牌绑定主站资源、客户端和授权范围。动态注册验证每个回调的精确主机名。缩小名单会使受影响的注册及授权失效。
- 内置模式每次成功刷新都会消费原刷新令牌，仅在授权范围仍包含 `offline_access` 时签发新的刷新令牌。同一客户端针对同一资源重放已消费的刷新令牌时，服务端撤销该令牌族并记录一次重放审计。主动撤销访问令牌或刷新令牌也会撤销整个令牌族。此后用该族的刷新令牌请求刷新会返回 `invalid_grant`，不再触发撤销通知或记录重放。该客户端的其他独立授权仍然有效。
- 主站同意页读取 `/api/v1/mcp/oauth/authorize-context` 后，在 `authorize-decision` 的批准请求中原样提交 `consentRevision`。工具开关变更或客户端授权被撤销后，过期批准返回 409。仍有效的客户端可重新加载上下文并再次确认。已撤销的手动客户端重新加载时返回 400，需重新注册。服务端在签发和交付时复核授权。
- PKCE 的 `S256` 挑战为 SHA-256 摘要的无填充 Base64url 编码，校验串为 43 至 128 个 RFC 7636 允许的字符。动态客户端有待兑换授权码时即可在设置中查看并撤销。撤销端点缺少 `token` 或仅传空白时返回 `400 invalid_request`，未知令牌按 RFC 7009 返回 200。
- 外部模式只接受绑定身份的访问令牌。JWT 必须使用 `at+jwt` 或 `application/at+jwt` 类型并通过发行方 JWKS 验签，检查 `iat`。不透明令牌使用独立客户端向发现的内省端点验证 `active: true` 和 `token_type: Bearer`。两者都必须精确匹配 `iss`、`sub`，`aud` 包含主站的 `/mcp`，`exp` 有效且 `scope` 包含 `mcp:tools`。`iat` 和 `nbf` 如存在，最多可领先服务器时间 60 秒，且须早于 `exp`。`exp` 必须严格晚于当前时间。Web ID Token 无工具权限。
- `reset-owner` 暂停 OIDC 绑定。外部模式下，实例关闭远程 MCP、清除内省凭据并断开该入口的事件流。重新验证身份后需手动启用。个人访问令牌和内置 OAuth 授权独立保留，主人可按需撤销。

资源发现地址为 `/.well-known/oauth-protected-resource/mcp`。凭据缺失或失效返回 401，工具或范围受限返回 403。停用后传输、发现、授权及预检均返回 404。到期或本地撤销会终止相关事件流。不透明令牌在流存续期间从上次内省发起时起计时，每十秒复验，验证超时则断开。签名令牌离线验证，有效期内由发行方撤销时可通过关闭外部模式立即中止访问。

`/mcp` 的 GET、POST 和 DELETE 请求校验 Bearer 时，若身份服务暂时无法验证令牌，返回 HTTP 503，`error.code` 为 `unavailable`。凭据和授权范围校验通过后，若邮件核心正在启动、启动失败或正在关停，返回 HTTP 503 和 `{"ok":false,"error":{"code":"coreNotReady","message":"MailX mail runtime is temporarily unavailable"}}`。两种响应均带 `Cache-Control: no-store` 和远程 MCP 的跨域响应头。MCP 请求不会触发核心启动或重试。核心就绪后可用仍有效的凭据重新连接。

## 6. 分发

stdio bridge 作为 Tauri sidecar（`bundle.externalBin = ["binaries/mailx-mcp"]`）随安装包分发，版本与应用一致。

- **构建**：`scripts/mcp-sidecar.mjs` 构建 `mailx-mcp-bridge`（cargo 二进制名同为 `mailx-mcp-bridge`）并复制为 `desktop/binaries/mailx-mcp-<target triple>[.exe]`（该目录已加入 `.gitignore`）。`beforeDevCommand` 以 debug、`beforeBuildCommand` 以 release 调用它，并遵循 Tauri 提供的 `TAURI_ENV_TARGET_TRIPLE` / `TAURI_ENV_DEBUG`；`universal-apple-darwin` 会构建两个 macOS 架构后用 `lipo` 合并。Tauri 的 build script 在文件缺失时就会失败，因此 `bun run rust:check` / `rust:clippy` / `rust:test` 先放置一个空占位文件（`--placeholder`，只用于编译检查，不会进入安装包）。发布工作流在各自原生三元组的 runner 上运行 `tauri build`，由 `beforeBuildCommand` 取得正确的 bridge，无需另设步骤；当前不构建 universal 包。
- **命名**：cargo 二进制叫 `mailx-mcp-bridge`，随包分发的 sidecar / 客户端命令叫 `mailx-mcp`。两者故意不同：`tauri-build` 会把 sidecar 去掉三元组后复制到 `target/<profile>/mailx-mcp`，若 cargo 二进制同名，空占位文件会覆盖真实 bridge（Windows CI 因此出现 `%1 is not a valid Win32 application`）。后端发现 bridge 为空文件时按“找不到 bridge”处理。
- **运行时位置**：Tauri 把外部程序放在主程序旁（macOS `MailX.app/Contents/MacOS/mailx-mcp`，Windows 安装目录，deb / rpm 为 `/usr/bin`），`tauri dev` 同样复制到调试程序旁。后端按“主程序所在目录下的 `mailx-mcp`”解析。
- **AppImage**：挂载路径每次启动都变，不能写进客户端配置。检测到环境变量 `APPIMAGE` 时，后端把 bridge 复制到 `<数据目录>/mcp/bin/mailx-mcp`（目录 `0700`，文件 `0755`，先写临时文件再改名；内容与打包版不同才覆盖），并返回该稳定路径。
- **复制客户端配置**：命令 `mcp_client_config`（仅主窗口）返回 `{ command, args, display }`，`args` 恒为 `["--discovery", "<发现文件绝对路径>"]`，因为数据目录可能被用户改过。前端复制的 JSON 为 `{"mcpServers":{"mailx":{"command":…,"args":[…]}}}`（缩进两格）。`command` 与 `args` 里都是完整绝对路径（客户端直接启动命令，不做 `~` / `%USERPROFILE%` 展开）；Windows 上路径经 `dunce` 规范化，能不带 `\\?\` 前缀表示时去掉该前缀，避免部分客户端（尤其基于 Node 的）无法启动。`display = { command, discovery }` 只用于界面显示：路径位于用户主目录内时以 `~` 代替主目录（按路径分量匹配，Windows 上不区分大小写并保留平台分隔符），其他路径原样返回；复制内容不使用它。该命令不读取 token。

后续可提供 npm 薄启动器，供客户端配置 `npx` 一类命令：启动器只读取桌面应用写出的发现信息，定位并执行应用自带的 bridge，不打包原生程序，也不实现 MCP 逻辑。包名、npm scope 和是否发布均未决定。不安装桌面应用即可使用的场景属于远程 MCP，不由该启动器解决。

## 7. 参考做法（2026-11-02 调研）

- **Orca**（Electron）：应用运行时监听 `0600` 的 Unix socket / Windows named pipe，消息为按行 JSON 并限制大小、连接数与空闲时间；把端点、随机 token、进程 id 与运行实例 id 写入用户数据目录中的元数据文件，CLI 读取后连接，退出时只清除属于本实例的文件。MailX 的本地 IPC 与发现文件参照这一模式。
- **JetBrains IDE**：在设置中以一个开关启用内置 MCP Server，启用时确认访问范围，提供复制配置与自动写入客户端配置；文档未描述额外认证，等同信任同一用户的本机进程。MailX 首版授权与设置页参照这一取舍。
- **dbx**（Tauri + Rust）：独立 MCP 可执行程序与桌面共用核心 crate，直接读取本地数据，界面类动作经桌面端桥接；内置 AI 工具与 MCP 工具分别实现。MailX 不采用直接读库（核心是单一写入方），也不采用两套工具实现。

以上为调研时对公开仓库与文档的阅读结论，可能随上游变化。

## 8. M0 原型结论（2026-11-02）

在仓库外的临时 crate 中验证：真实 `MailxCore`（临时数据目录）→ 工具层 → 手写 `rmcp` `ServerHandler` → Unix socket + token 握手 → bridge → `rmcp` 客户端。macOS 上 initialize、工具列表、`mailx_accounts_list`、`mailx_mail_search`、输入错误与未知工具均按预期返回；两个客户端并发会话互不影响；`lsof` 显示 bridge 进程只持有标准输入输出与 socket，没有打开数据目录或 SQLite。

- **SDK**：`rmcp` ~3.8（固定次版本），`default-features = false, features = ["server"]`。在 core 之上只新增约 7 个包，不引入 axum、hyper、reqwest、tower；类型多为 `#[non_exhaustive]`，需用构造器，跨小版本时有 API 变化，应锁定小版本。
- **crate 布局**：core 不依赖 `rmcp`，只保留工具层。新增 MCP 适配 crate（适配层、IPC 监听、发现文件、握手，自带 lint 配置以容纳 Windows 的 `unsafe`），由桌面宿主链接；新增 bridge 可执行 crate，只依赖异步运行时与 JSON 解析。crate 名称尚未决定。
- **Windows**：tokio named pipe 支持 `first_pipe_instance`、`reject_remote_clients` 与自定义安全属性，配合 `windows-sys` 可把 DACL 限定为当前用户 SID。只查了 API，未编译、未运行。
- **未验证**：Windows 与 Linux 运行、崩溃后的过期发现文件清理、并发连接上限、其他 MCP 客户端（Cursor、Claude Desktop 等）联调（M0 时的结论；macOS 上 Inspector CLI 与 Claude Code 的联调见第 9 节）。

## 9. 后端实现状态（2026-11-02）

以下为已实现部分。crate 与可执行程序名称仍是候选，不是冻结的命名决定。

**crate 与二进制**

- `mcp-server/`（crate `mailx-mcp-server`，库）：手写 `rmcp` `ServerHandler`、IPC 监听、握手、发现文件、状态。自带 `[lints.rust] unsafe_code = "deny"`，仅 Windows 命名管道模块以 `#![allow(unsafe_code)]` 放行，每个 `unsafe` 块都有 SAFETY 注释。公开接口：`McpServer::start(McpConfig { data_dir, tools }) -> Result<McpHandle, McpStartError>`、`McpHandle::{stop, status, subscribe}`、`McpStatus`、`McpFailureCode`、`StderrAudit`。可重复启停。
- `mcp-bridge/`（crate `mailx-mcp-bridge`，cargo 二进制 `mailx-mcp-bridge`，随包名称 `mailx-mcp`）：只依赖 tokio 与 `serde_json`，不链接 core，只读取发现文件。
- 桌面：`desktop/src/mcp.rs`；设置项 `mcp.enabled`（`AppSettings.mcp`，默认 `false`，只能经 `SettingsStore::set_mcp_enabled` 修改，通用设置保存不会改变它）；命令 `mcp_get_status`、`mcp_set_enabled`（沿用现有 `<模块>_<动词>` 命名）；事件 `mailx://mcp-status-changed`。

**端点与权限**

- Unix：首选 socket 放在数据目录下专用子目录 `<数据目录>/mcp/mcp.sock`；该子目录显式创建为 `0700` 并校验是真实目录、属主为当前用户，socket `chmod 0600`；数据目录本身只在缺失时创建，权限从不修改。残留 socket 若无人应答则删除，有人应答则报 `endpointInUse`，非 socket 文件不删除。完整 socket 路径超过 100 字节时改用 `$TMPDIR/mailx-<uid>/mcp-<数据目录哈希>.sock`（macOS）或 `$XDG_RUNTIME_DIR/mailx/`（Linux，缺失时 `/tmp/mailx-<uid>/`）；回退目录必须属于当前用户，否则报 `permissionDenied`。发现文件记录最终绝对路径。
- Windows：管道名 `\\.\pipe\mailx-mcp-<instanceId>`，`first_pipe_instance(true)`、`reject_remote_clients(true)`，DACL 为 `D:P(A;;GA;;;<当前用户 SID>)`，在接受连接前先创建下一个实例。仅编译层面核对，未在 Windows 上运行。
- 发现文件 `mcp-discovery.json`：`{version, endpoint, token, pid, instanceId}`，临时文件加重命名，Unix `0600`；停止时仅当 `instanceId` 相同才删除。token 为 `getrandom` 取 32 字节、十六进制，每次启动重新生成。

**握手与限制**

- 握手行 `{"bridge":1,"token":"…"}`，逐字节读取（不消耗 MCP 字节）、≤512 字节、5 秒；比较用 `subtle` 常量时间；失败回 `{"ok":false}` 并关闭。
- 单条 MCP 消息 ≤32 MiB。超限的请求**得不到 JSON-RPC 错误**：未解析就不知道 `id`，而 `rmcp` 3.8 只丢弃不回错。服务端在 `rmcp` 之前加了读取包装，超限即结束该会话，客户端看到连接关闭（而不是无限等待）。
- 并发会话上限默认 32（`DEFAULT_MAX_CONNECTIONS`），可在设置 `mcp.maxConnections` 中于 `4..=64` 间实时调整；握手前同时在途未认证连接由独立的 `MAX_INFLIGHT = 32` 信号量限制并在握手结束后立即释放，确保最多 64 个已认证会话全部可达。握手通过但已满时回 `{"ok":false,"reason":"busy","maxConnections":N}` 并关闭，bridge 向客户端返回 JSON-RPC `-32002`（`MCP_CONNECTION_LIMIT`）而非误报 `CORE_UNAVAILABLE`。
- 账号范围控制：可在 `mcp.excludedAccounts` 中排除特定账号（默认全部账号，新添加的账号默认可访问；排除列表在关闭/重开 MCP 时保留）；每次调用均经 `ReadServicePool` 动态计算授权范围，查询失败时 fail-closed 拒绝。自托管远程 MCP 缩减排除列表（扩大访问范围）时会同时轮换 OAuth 同意修订号。
- 活动记录与远程客户端状态：桌面端与自托管服务端均维护仅存内存、最多 50 条的隐私安全活动环形缓冲（`McpActivityLog`：时间、客户端标签、工具名、触及资源数、成功/固定错误码，绝不记录邮件内容与参数），关闭 MCP 时清空。自托管远程 MCP 的 `mcp_get_status` 实时报告未过期的活跃客户端列表，并与 `notifications/tools/list_changed`（改由独立目录变更事件触发）解耦。
- 每次工具列出与调用都重新检查服务器是否仍启用；停止时先使 token 作废（删除发现文件），再断开全部会话、移除 socket，`stop()` 等待完成。
- 能力声明 `tools.listChanged: true`。`mcp.allowTrash` 变化时，服务端向所有已登记会话推送 `notifications/tools/list_changed`，值未变化则不发；客户端据此重新执行 `tools/list`，无需重连。会话在 `initialize` 完成或首次 `tools/list` 时登记，登记前不会收到推送（此时客户端也还没有工具列表缓存）。
- 工具映射按第 2 节：`mailx_` 前缀、`outputSchema` 透传、`readOnlyHint`、`destructiveHint`（仅 `draft_delete`）、`idempotentHint`、`openWorldHint`、`_meta` 中的 `mailx/requiredActions`、`mailx/limits`、`mailx/writesLocalData`、`mailx/writesServerData`；`call_tool` 经 `spawn_blocking(Tools::call)`；`Principal::LocalMcp` 的连接 id 每连接新生成，客户端名取自 `RequestContext::client_info()`：会话式客户端为 `initialize` 的 `clientInfo.name`，无状态客户端为每个请求 `params._meta["io.modelcontextprotocol/clientInfo"].name`；审计取 `name` 而不是展示用的 `title`（稳定标识，审计更易检索）；状态里的展示标签则优先取非空 `title`、否则取 `name`（二者都去控制字符、截断 64 字符），二者都是客户端自报、不可信，只用于展示与审计、绝不作身份依据；界面直接显示名称，不加“自行报告”之类的限定语（面向非技术用户的措辞决定，安全规则不变）；`initialize` 完成、`list_tools` 与 `call_tool` 都会把本会话的标签写入状态；会话结束即从状态中移除，未自报身份的会话标签为 `null`（界面显示“未知客户端”）。界面显示当前已连接的客户端，不再保留“最近连接”。授权为 `Grant::mcp_with(allow_trash, read_html).with_accounts(resolve_mcp_account_scope(...))`。
- 审计：`StderrAudit` 每次调用向 stderr 写一行（工具 id、主体、客户端名、请求 id、资源个数、结果），不含参数与内容。桌面宿主目前只有 stderr 这一种日志通道。

**协议版本与客户端联调（2026-11-02）**

- Claude Code 2.1.316 使用无状态协议 `2026-07-28`：先发 `server/discover`，**不发** `initialize`，并在每个请求的 `params._meta` 带 `io.modelcontextprotocol/protocolVersion` 与 `io.modelcontextprotocol/clientInfo`（`name`、`title`、`version` 等）。经 bridge 可用，bridge 只转发字节，无需改动。
- `server/discover`：`rmcp` 3.8 的 `ServerHandler` 有默认的 `discover` 实现，`_meta` 带 `protocolVersion` 与 `clientCapabilities` 时正常应答（`supportedVersions` 含 `2026-07-28`，服务端信息在 `result._meta["io.modelcontextprotocol/serverInfo"]`）。缺这些 `_meta` 的 `server/discover` 由 `rmcp` 内部的统一入口（blanket `Service` 实现，先于任何 handler 方法）校验并回 `-32602`；`ServerHandler` 无法覆盖这一步，要改只能自己包一层 `Service`，我们没有这么做。实测 Claude Code 容忍这个错误，并继续用 `_meta` 调用 `tools/list` 与 `tools/call`。
- 测试 `stateless_client_without_initialize_gets_its_name_from_request_meta` 覆盖：带 `_meta` 的 discover 成功、不带的回 `-32602`、不 initialize 直接 `tools/list` / `tools/call` 成功且状态里出现客户端名、无 `clientInfo` 时匿名调用仍成功。
- 当次联调结果（仅 macOS）：MCP Inspector CLI 与 Claude Code 2.1.316 各自成功调用了四个工具。2026-11-04 用户另反馈 Windows 上 MCP 使用正常，未记录具体客户端与逐项工具范围；Linux 和其他客户端组合仍无明确记录。
- 重启与断线（Claude Code 实测）：MailX 重启或关闭 MCP 开关时，bridge 按设计退出；Claude Code 随即把该服务器标为断开，旧连接上进行中的调用以“Connection closed”失败，用户需用 `/mcp` 重新连接。
- 并发（Claude Code 实测）：在同一条存活连接上，经 bridge 并行发起 4 个 `tools/call` 均成功。

**状态码**（`McpFailureCode`，camelCase）：`endpointInUse`、`endpointCreateFailed`、`permissionDenied`、`discoveryWriteFailed`、`tokenUnavailable`、`acceptFailed`。`McpStatus` 序列化为 `{"state":"off"}`、`{"state":"running","clients":[{"label":"Claude Code"},{"label":null}]}`、`{"state":"failed","code":…}`。

**桌面生命周期**：单实例插件最先注册，第二个实例在到达 `setup` 前就退出，因此只有持锁进程会启动服务。服务在 core 就绪后（就绪回调）按 `mcp.enabled` 启动；开关切换后即时启停；`RunEvent::Exit` 时停止（先于更新器的收尾），后台模式下关窗不影响服务。崩溃遗留的 socket 与发现文件由下一次启动清理，bridge 连接被拒时按核心不可用处理。`Tools` 的默认账号来自写信设置里的默认账号。

**bridge**：`mailx-mcp [--discovery <路径>]`；发现文件优先级为 `--discovery`、环境变量 `MAILX_MCP_DISCOVERY`、`MAILX_DATA_DIR/mcp-discovery.json`、再按平台默认数据目录（macOS `~/Library/Application Support/MailX`，Windows `%APPDATA%\MailX`，其他 `$XDG_DATA_HOME` 或 `~/.local/share` 下的 `MailX`）。这一默认值**复制自** `desktop/src/storage_location.rs`，两处需同步修改。核心不可用时对第一个带 `id` 的请求回 JSON-RPC 错误：`code = -32001`，`message` 以 `CORE_UNAVAILABLE:` 开头并附中英文提示，`data = {"code":"CORE_UNAVAILABLE","reason":…}`，`reason` 为 `discoveryMissing`、`discoveryInvalid`、`connectFailed`、`handshakeRejected` 之一；达到连接数上限时回 `code = -32002`、`data = {"code":"MCP_CONNECTION_LIMIT","reason":"connectionLimitReached","maxConnections":N}`；通知不回应；等待至多 30 秒；stderr 写一行说明。连接后采用单行上限 32 MiB 的有界行转发并追踪双向在途请求 ID：无在途请求且闲置 180 秒（测试可用 `MAILX_MCP_IDLE_SECS` / `MAILX_MCP_IDLE_MS` 覆盖）后主动关闭上游 IPC 连接以释放服务端会话名额，保持 stdio 存活；下次收到客户端消息时重新读取 `mcp-discovery.json` 建立新连接，对有状态会话自动重放缓存的 `initialize`（内部合成 ID 并校验 `protocolVersion`）+ `notifications/initialized` 并向客户端发送 `notifications/tools/list_changed`（无状态 `2026-07-28` 客户端跳过重放）；若闲置后重连遇到满载或核心不可用，对当次请求返回 `-32002` / `-32001` 并继续保持 bridge 存活待下次重试。stdin 到达 EOF 即视为客户端结束（命名管道没有半关闭）：bridge 刷新写端，给服务端最多 2 秒（`DRAIN_GRACE`）送完剩余回复，然后丢弃 IPC 连接并以 `0` 退出，服务端随连接断开释放会话；服务端在活跃连接上先关闭时（例如用户关闭 MCP）先对所有在途客户端请求回 `-32001`（`CORE_UNAVAILABLE`），再立即以 `0` 退出，即使客户端仍保持 stdin 打开；bridge 以 `shutdown_background` 结束运行时，不等待无法取消的 stdin 阻塞读取（核心不可用路径同样适用）。退出码：`0` 正常结束，`64` 参数错误，`69` 启动时核心不可用或满载。

**设置页与分发**：设置 → MCP 页保留开关（开启前确认）、运行状态与错误、已连接客户端、复制配置和默认折叠的手动配置；访问范围与能力边界集中在开启确认中说明；标题栏状态图标见 [UI 设计](../architecture/ui-design.md)。命令 `mcp_client_config` 的实现与 AppImage 复制逻辑在 `desktop/src/mcp_sidecar.rs`，有自动测试。

**手测范围与剩余缺口**：平台、客户端、sidecar 分发和工具组合的记录集中维护于[验证指引](../development/validation.md#mcp-send-attachments)，不由后端自动测试推定完整桌面行为已验收。
