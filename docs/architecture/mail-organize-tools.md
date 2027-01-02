# 整理邮件与 MCP 工具扩展

状态：**Implemented** · 2026-11-03。本批在共享工具层新增五个工具并增强搜索、阅读；使用现有 MCP 总开关统一开放，不增加整理开关或逐次确认。接口仍可演化，已有自动测试；用户于 2026-11-04 确认既有工具手测通过，不能据此推定三平台全部通过。验证方式见[验证指引](../development/validation.md#28-mcp-整理工具扩展2026-11-03)。

## 1. 范围与授权

新增 `mail_flags`、`mail_archive`（带 `archive` 布尔值，同时负责取消归档）、`accounts_refresh_sync` 和仅 MCP 可见的 `show_in_app`（给 `draftId` 时打开草稿）。不增加 `get_grant_scope`。内部新增 `mail:organize`、`mail:archive`、`mail:sync` 动作并纳入 `Grant::mcp_default()`；账号范围、每次执行检查与入口可见性保持。未来内置 Agent 使用自己的 Run 授权，不自动继承 MCP 默认授权。

MCP 开启时全部本机连接获得相同默认授权，客户端自报名称仅用于显示和审计。现有已开启的 MCP 升级后也获得本批能力。开启说明与服务端 instructions 明确说明已读 / 星标与服务器归档模式下的归档可能写回服务器、暂放与本地标签仅本机生效。关闭总开关后拒绝新调用并断开连接；已提交的操作不自动撤销。

本批不提供清空垃圾箱、永久删除或修改账号 / 凭证 / 设置的工具；将非废纸篓邮件移入废纸篓由单独的 `mail_trash` 工具承担，且默认关闭，需用户在设置页显式开启。直接发信与读取本机文件作为附件由后续[发送与附件工具](mail-send-tools.md)批次提供。既有草稿删除是单独的本地草稿操作，仍受 revision / open / locked 检查约束。

## 2. 工具接口

工具层 ID 对外加 `mailx_` 前缀。字段使用 camelCase，拒绝未知字段，可选值推荐省略（工具层 `Option` 字段同时兼容严格 JSON Schema 客户端传入的 `null` 并视为省略）。

### 批量已读与星标

`mail_flags({ emailIds, isRead?, isStarred? })`：1–50 个不同 ID，至少指定一个标志；先验证完整输入，再执行。两个字段都是设置目标值，不使用 toggle。

返回 `results[]`，每项包含 `emailId`，以及本次请求的 `isRead` / `isStarred` 结果。各字段分别返回 `status: queued | unchanged | localOnly | failed`；失败带稳定 `errorCode`。范围外与不存在的资源都为 `notFound`，不含服务器诊断或路径。允许逐封、逐字段部分成功；已读入队、星标仅本机时不能合并成一个含糊的 ok。queued 表示本地状态已提交、等待后台写回，不表示服务器已确认。

core 批量入口复用标记存储与后台写回队列，聚合本次状态事件。单封界面调用也触发相同刷新事件。

### 归档与取消归档

`mail_archive({ emailIds, archive })`：`archive` 必填，true 归档、false 恢复 / 移回收件箱；1–50 个不同 ID；工具上限独立于 core 的 500 个目标上限。先检查所有资源的账号范围，存储在同一事务中验证全部目标；任一目标不可操作时整批不执行。`archive: true` 支持当前可见 INBOX 邮件；`archive: false` 支持已本机归档的 INBOX 邮件，以及位于账号服务器归档目标文件夹（含 Gmail `\All`）中的可见邮件；均不支持本机已发送副本、草稿、删除墓碑或旧服务器世代。

行为遵循账号当前的有效归档模式（`mail.archiveMode` 与单账号覆盖 `mail.accountArchiveModes`）：处于 `local` 模式（默认）或账号无可用服务器归档目标时，只改变本机 `message_archives` 状态、不向服务器发送命令；处于 `server` 模式且存在服务器归档目标时，排队写入 `message_moves` 将邮件移至服务器归档目标（`archive: false` 时移回远端收件箱）。工具注解已统一为 `Annotations::ORGANIZES_MAIL`（`writesServerData: true`、`openWorld: true`、`idempotent: true`）；仅本机生效的 `mail_set_aside` 与 `mail_tags` 继续保留 `Annotations::LOCAL_ARCHIVE`。

返回 `processedCount`（有效请求目标数，包含已经处于目标状态的目标）与 `changedCount`（本次实际改变状态的可见邮件数）。本机归档模式下，同一账号 / 邮箱来源下相同 Message-ID 的 INBOX 副本共享归档状态，因此后者可能超过输入 ID 数；重复操作的 `changedCount` 为零。

core 返回真实变更回执；MCP 结果不包含界面撤销凭据。可信宿主通过状态事件获得短期撤销 token。撤销回执同时覆盖本机归档键与本次入队的服务器移动批次（`move_batch_ids`）：撤销前先原子核对所有移动批次均未开始写回，再一并取消移动并恢复本机归档状态，保留原本就已归档的邮件；后续对同一键的状态变更或服务器移动已启动会使旧回执失效，不能覆盖用户新操作。回执限量、限时、仅本进程有效，不作为持久历史；归档本身正常持久化。显式取消归档与精确撤销是不同操作。

### 移至服务器文件夹

`mail_move({ targetFolderId, emailIds, accountId?, sourceFolderId? })` 同时对 MCP 与内置 Agent 开放，由 `mail:move` 和账号范围授权。一次请求处理同账号、同源文件夹的 1–50 封邮件，目标由 `mail_folders` 提供；`accountId` 与 `sourceFolderId` 可省略，省略时由工具层从目标文件夹与源邮件自动推导并校验全部邮件同源同账号。经 `MoveMode::Tool` 支持普通 IMAP / EWS / Microsoft Graph 的收件箱、归档、普通自建文件夹及从废纸篓恢复移出（亦支持本机文件夹间移动），始终排除以垃圾邮件（Junk）或废纸篓（Trash）作为目标，且禁止从垃圾邮件移出（移入废纸篓须经单独的 `mail_trash` 工具）。对有独立服务器归档文件夹的账号，可用该文件夹作为目标。

本地批次在事务中核对原位置并入队，随后逐封落地。返回 `batchId, undoUntil` 表示已入队。移动中的邮件乐观显示在目标文件夹，`pendingChanges` 为 true。只有 MCP 结果把排队中的移动计入 `pendingChanges`；桌面端的同名字段只反映已读、星标写回，移动中的邮件打开后照常自动标为已读。检查结果时用 `mail_search`、`archive:include` 和精确源、目标文件夹定位原邮件，等待待写回状态消失。写回可能退回原处。同步窗口不足或状态不确定时先核对服务器。底层语义及失败恢复见[移动到文件夹](mail-move.md)。

### 移入废纸篓（可选开启）

`mail_trash({ emailIds })` 仅对 MCP 开放，由单独权限 `mail:trash` 授权；不进入 `Grant::mcp_default()`，仅在 MCP 总开关开启且用户于“设置 → MCP”弹窗确认开启 `mcp.allowTrash`（默认 `false`）后可见并可调用，设置页面在开启期间持续显示醒目提示。开启后也只能将邮件移入废纸篓，始终不能清空废纸篓或永久删除；关闭 MCP 总开关时自动将 `mcp.allowTrash` 重置为 `false`，且总开关关闭期间界面仍允许将残留的开启状态拨回关闭。工具注解标记 `destructiveHint: true` 与 `writesServerData: true`。

单批接受 1–50 个非重复邮件 ID，且故意不暴露 `permanent` 或 `confirmed` 参数；底层复用 `storage/deletions` 队列（跨 IMAP、Gmail 与 Exchange），固定传 `confirmed_permanent = false, partial = false`。对废纸篓外的可见邮件，入队移至账号 `Trash` 文件夹并返回 `batchId, undoUntil`（支持撤销窗口，不会执行 `EXPUNGE`）；若批次中任意邮件已在废纸篓中，或所在账号缺少废纸篓文件夹，整批原子拒绝并报 `invalidInput`，绝不触发永久删除。

### 刷新同步

`accounts_refresh_sync({ accountId })`：先检查账号范围，再请求该账号正常同步任务刷新，返回 `accountId, accepted, syncStatus, userActionRequired`；不等候整轮完成。同步状态继续通过 `accounts_list` 查询，不增加重复的状态工具。

core 既有 `accounts_refresh_sync` 是人工恢复入口，可能重启因服务商策略而停止的任务，不能直接用在工具中。自动化入口只唤醒正常任务，遇到服务商策略、认证或凭据问题停止状态不重启，不涉及 SMTP 或发送重试。网络访问继续使用账号路由，自定义代理失败不回退直连。

### 在应用中打开草稿

`show_in_app({ draftId })`（`emailId` 与 `draftId` 恰好给一个）：仅 MCP，`mail:read`。检查草稿所属账号和存在性，再交宿主打开或聚焦已有写信窗口；不修改或发送草稿。宿主固定 `fresh=false`，保留退出检查和 Windows 异步建窗要求。缺少宿主支持时返回 unavailable。

## 3. 搜索与阅读

`mail_search` 增加 `starred?: boolean` 和 `archive?: exclude | only | include`。归档筛选复用 `EmailListQuery.archive`；省略时普通列表排除本机归档，有效文本搜索包含归档。`folderRole: archive` 始终表示服务器目录，不表示本机归档。

星标筛选进入 core SQL，在排序和分页前生效；本机已发送副本不带星标，合并查询分支使用一致语义，不能对已经分页的结果再过滤。

搜索结果补充 `folderId`、`isStarred`、`archived`、`pendingChanges`、`localOnly`。顶层增加 `coverage`，说明本地同步窗口、头部与正文索引覆盖；没有搜索结果不证明整个服务器邮箱为空。阅读结果同步提供邮件状态，读取仍不自动标已读，未缓存正文仍需显式 download。

## 4. 事件、提示与审计

core 在实际提交后发 `MailStateChanged`，包含账号与邮件引用、操作类型、来源、真实变更数量及可选撤销凭据。批量调用聚合事件，前端刷新列表、阅读详情和目录计数；不依赖后台 FlagWriteBack 才更新本地显示。

MCP / AI 归档与取消归档通过事件显示本机操作提示和精确撤销；界面自身操作也使用同一回执撤销机制，并避免重复 Toast。撤销凭据只经可信主窗口命令使用，不作为 MCP 工具开放。失效、过期或冲突时提示失败，不进行不完整恢复。

工具注解分别表达写本地、写服务器、幂等性及是否访问外部系统。它们不代替授权检查。审计记录主体、资源引用、结果和 requestId，不记录邮件内容；记录上限覆盖单批 50 个目标及其账号。

## 5. 本批之外

会话读取、附件文字提取、发件箱操作和发送确认不在本批。文件夹未读 / 总数已经由 mail_folders 提供；附件信息与字节读取已有 core 支撑，另存为对话框属于桌面宿主。

## 6. 验证

自动验证覆盖输入上限、未知字段、两个入口授权与账号范围、逐字段部分成功、星标 SQL 分页、归档全有或全无、重复操作与共享 Message-ID、撤销不影响原状态与后续变更、事件聚合、工具注解、MCP 默认授权、界面刷新和提示，以及同步策略停止状态。真实 MCP 客户端与桌面三平台手测的结果单独记录，不由自动测试推定。
