# 应用服务 API

状态：**启动状态、账号、收发连接诊断、文件夹、同步状态与邮件读取及按需正文接口已有实现 / 其余 Draft，均未冻结对外兼容承诺** · 2026-10-28。桌面通过受限 Tauri IPC 查询邮件、按需下载正文和打开外链；HTML 仅由隔离协议提供。HTTP 尚未开放，MCP 经共享工具层提供受限接口；收发登录诊断与固定服务商帮助链接仅向主窗口开放。Rust 类型位于 `core/src/accounts/types.rs`、`core/src/mail/mod.rs`、`core/src/error.rs` 和 `core/src/startup.rs`，`ts-rs` 生成 `frontend/src/generated/accounts.ts` 与 `startup.ts`。真实服务商验证另见[验证指引](../development/validation.md)。

## 1. 通用结构

请求中的 JSON 字段使用 `camelCase`，ID 为 UUID 字符串，时间为 UTC RFC 3339。UID 等远端标识留在核心内部，前端只使用稳定的本地 ID。权限主体由宿主注入，客户端不能提交 `actor=admin`。

应用响应统一为互斥结果，传输状态另外保留：

```ts
type ApiResult<T> =
  | { ok: true; data: T; requestId: string }
  | { ok: false; error: AppError; requestId: string };

type AppError = {
  code: string;
  message: string;
  field: string | null; // 参数错误的字段名；不包含原输入值
};

type Page<T> = { items: T[]; nextCursor: string | null };
type BodyState = "missing" | "fetching" | "ready" | "failed";
```

当前账号、文件夹和邮件响应使用上述 `ApiResult<T>` 结构，宿主生成响应 `requestId`；创建请求中的 `request.requestId` 则是客户端幂等键，两者用途不同。邮件分页实际返回下述 `EmailPage`，额外包含覆盖信息。

未来成功 HTTP 返回对应 2xx，失败使用合理的 4xx / 5xx，不能始终返回 200。Tauri adapter 和 HTTP adapter 将响应转换为同一前端结果类型。MCP 使用自己的 JSON-RPC / tool result 封装，复用 `AppError.code` 而非套一层 HTTP 状态。

## 2. 当前邮件分页与查询

| MailxClient 方法 | Tauri 命令与参数 | 核心入口 | 成功结果 |
| --- | --- | --- | --- |
| `listEmails(query)` | `emails_list`，`{ query }` | `MailxCore::list_emails` → `AccountService::list_emails` | `EmailPage` |
| `getEmail(emailId)` | `emails_get`，`{ emailId }` | `MailxCore::get_email_async` → `MailxCore::get_email` → `AccountService::get_email` | `EmailDetail` |
| `getConversation(emailId)` | `emails_get_conversation`，`{ emailId }` | `MailxCore::mail_conversation` → `AccountService::mail_conversation` | `ConversationPage { messages, possiblyIncomplete }`，按接收时间升序；支持以 `local-sent:<outboxId>` 为入口，并自动并入同会话未对账的本机已发送副本；无会话的邮件只返回自身；会话只在同一账号内，按 `References` / `In-Reply-To`（含引用同一未缓存根邮件的兄弟邮件，在 `mail.subjectChangeThreading === 'split'` 时同时要求规范化基主题一致）归并并按活动代数做连通分量合并，无线索头部时仅对 30 天内同一对象之间的双向往来（己方与对方各至少一封，≤20 封）按主题兜底，单向通知不成会话；规则或策略变化由 `threading_state` 触发可唤醒的后台分批重建并在完成后发出 `MailStateChanged`；同一 `Message-ID` 的多份副本只列一份（优先打开的那份，其次服务器非已发送副本，其次服务器已发送副本，再次本机已发送副本）；排除垃圾邮件与回收站副本（打开的邮件本身除外）；邮件不存在或不可见返回 `notFound` |

两个命令与账号、文件夹读取使用同一主窗口来源与启动 Ready 准入，参数结构拒绝未知顶层字段。不访问网络，不下载正文，也不改变已读或星标（对于本地已缓存但 `SANITIZER_VERSION` 过期的含附件或 HTML 邮件，`emails_get` 会先从本地原始 MIME 缓存重建派生元数据再返回，同样不访问网络）。宿主没有通用 SQL、路径或读凭证参数。

### 查询参数

```json
{
  "query": {
    "accountIds": ["00000000-0000-4000-8000-000000000001"],
    "folderId": null,
    "folderRole": "inbox",
    "text": "invoice",
    "unread": true,
    "hasAttachment": null,
    "receivedAfter": "2026-10-01T00:00:00Z",
    "receivedBefore": "2026-11-01T00:00:00Z",
    "limit": 100,
    "cursor": null
  }
}
```

- `accountIds` 为 null 或省略时查询所有本地账号，空数组返回空结果；数组元素必须为有效 UUID。当前只有受信本地 UI 入口，未来 HTTP / MCP 再与宿主授权账号范围取交集。
- `folderId` 指定本地文件夹 UUID；`folderRole` 在选定账号间按角色匹配，`inbox` 即统一收件箱；`serverArchive?: boolean`（可选）设为 `true` 时按各账号的服务器归档目标文件夹（`Folder.serverArchiveTarget`）查询已同步的服务器归档邮件（对 Gmail 自动定位 `\All` / `\AllMail` 并按 `label_display_links` 排除仍挂有 `inbox` / `sent` / `drafts` / `trash` / `junk` 副本的邮件，同时在撤销窗口内对移向 `\All` 的 `MOVING_MESSAGES` 与既有 `\All` 副本去重）。`serverArchive: true` 与 `folderId`、`folderRole` 互斥，同时传入返回 `validation`；`folderId` 与 `folderRole` 同样互斥。
- `excludeFolderRoles` 可省略（默认空数组，不排除），列出的角色所在文件夹不出现在结果中；侧栏“星标”用 `{ starred: true, archive: 'include', excludeFolderRoles: ['junk', 'trash'] }`。它只缩小结果，显式的 `folderRole` 不受影响；MCP 工具在未指定文件夹时也用它排除垃圾邮件与已删除。
- 侧栏“未读”沿用当前分组（或展开选中的单个账号）的 `accountIds`，不指定文件夹或角色，设置 `unread: true`、`excludeFolderRoles: ['junk', 'trash', 'drafts', 'sent']`，并显式将 `archive`、`snooze`、`blocked` 设为 `exclude`。搜索预览、列表和全选沿用该范围。批量已读仅提交选中的邮件 ID，不调用账号级全部已读。
- 跨目录查询（未指定 `folderId` 与 `folderRole`，且非仅延后）跳过 IMAP 虚拟镜像目录。Gmail 在分页和全选之前按授权范围内的命中位置选代表，依次优先收件箱、自定义目录、所有邮件和已发送。同一文件夹出现多个同号 UID 时各自保留。只有同来源同信头整组缺号时，才按非空 `Message-ID` 跨标签折叠展示。部分缺号、不同编号和普通 IMAP 副本各自保留。正文只命中一个位置时仍能找到邮件。仅可靠的对象关系可以联动标记和删除，远端只写入选中位置。
- 跨标签分页的 `cursor` 包含授权来源与分组版本的摘要。分组失效或缺少摘要返回 `validation`，字段为 `cursorGrouping`。丢弃旧页，最多自动重取一次首页，原选项按 ID 复核。再次变化时提示刷新。跨页收集失败应中止整次操作。单目录不需要分组摘要。
- `unread=true` 仅未读，false 仅已读，null 不限；`keepIds`（可省略，默认空数组，最多 500 个有效邮件 ID，否则返回 `validation`，字段 `keepIds`）中的邮件不受 `unread` 限制，其他条件照常生效，用于“未读”视图里已打开的邮件读后仍留在列表，直到视图改变；`hasAttachment` 同样按 true / false / null 筛选。`starred` 按 true / false / null 筛选星标，核心 SQL 在分页前处理，本机已发送副本不带星标；标记写回见后文。
- `text` 为全字段本地全文搜索，同时支持五个可选的定向字段检索参数：`fromQuery`（发件人显示名或邮箱子串）、`toQuery`（收件人 `To`/`Cc` 显示名或邮箱子串，含本机已发送副本收件人）、`subjectQuery`（仅主题）、`bodyQuery`（仅已缓存正文与预览）及 `attachmentQuery`（仅附件文件名）（[存储与搜索 5.1](../architecture/storage-search.md#51-本地全文搜索第一批已实现尚未手测)）：各字段均按 Unicode 空白拆词，所有词须同时命中，双引号括起的部分作为整体；单字段最多 16 个词、256 个字符，跨字段总词数上限 32，超出返回 `validation`（对应字段名）；空白文本视为不限。全角 ASCII 与半角互相匹配；不少于 3 个字符的词用 FTS5 trigram 分列 `MATCH`，少于 3 个字符的短词在作用域内按列匹配；`fromQuery` / `toQuery` 经 FTS `people` 预筛后在发件人 / 收件人字段上精确消歧；用户文本不作为 SQL 或 FTS 表达式执行，不调用服务商搜索。`EmailSummary.matchSnippet` 为命中片段 `SnippetSegment[] | null`（`{ text, hit }` 纯文本分段，无 HTML，按查询列定向在正文或附件名命中时给出，纯主题或收发件人搜索不生成片段），`coverage.indexedBodies` 仅在携带 `text` 或 `bodyQuery` 时统计作用域内已收进索引的正文数，普通浏览列表及纯信头 / 附件名搜索返回 `0`。
- `fromAddress` 只列发件地址等于它的邮件，不区分大小写（ASCII 小写，与 SQLite `lower()` 一致）；去除首尾空白后须非空、不超过 320 个字符、含 `@` 且无控制字符，否则返回 `validation`（字段 `fromAddress`）。本机已发送副本按入队时冻结的信封发件地址匹配。只按完整地址匹配，不按域名，也不合并同一个人的多个地址。
- `groupSenders`（缺省 false）为 true 时，有聚合规则的发件人（见下文“联系人聚合”）的邮件在列表中按发件人或该发件人下的主题折叠；存在 `text`、任意定向搜索字段或 `fromAddress` 时被忽略（搜索和单个联系人视图从不折叠）。
- `groupConversations`（可选，缺省 false）为 true 时，将同账号同会话的邮件在列表中折叠为一行（仅保留当前查询范围内的最新代表邮件，并在该页结果上附带 `EmailSummary.threadGroup: ThreadGroup`：`{ conversationId, total, unread, participants, participantCount, counterpart?, members }`；`members` 严格限于当前查询范围内的可见邮件，便于列表行动作仅操作范围内副本而不误伤已发送副本；当整段会话（含跨文件夹与本机已发送副本）中的最新非空基主题改变了规范化基主题或代表行无有效主题时，代表行的 `subject` 同步更新为该最新主题）。在搜索（含定向字段搜索）、单联系人 / 往来人视图、已延后、已屏蔽以及垃圾邮件 / 已删除视图中自动忽略。
- `receivedAfter` / `receivedBefore` 为 RFC 3339 时间，规范化为 UTC 毫秒格式后按左闭右开区间过滤；无效时间返回 `validation`。
- `limit` 为 null 或省略时默认 50，有效范围 1–200；工作台请求 100。越界返回 `validation`。
- `cursor` 为 null 时从第一页开始，否则原样传回服务端提供的游标。更改查询条件后须清空游标重新开始；游标不是权限凭据。

仅返回 `remote_state=present`、账号当前 `mailboxSourceId` 下、与文件夹游标 UIDVALIDITY 一致的记录。排序为 `(receivedAt DESC, id DESC)`，下一页条件为 `(received_at, id) < (r, i)`；客户端将游标作为不透明字符串原样传回。服务端内部以无填充 base64url 编码 `{"r": receivedAt, "i": id}`，需要跨标签分组时另含摘要字段 `g`。该场景缺少摘要或摘要过期时返回 `validation`，字段为 `cursorGrouping`。无法解码、字段结构错误、时间或 ID 无效均返回 `validation`，最后一页 `nextCursor=null`。

### 列表和覆盖信息

```ts
type EmailPage = {
  items: EmailSummary[];
  nextCursor: string | null;
  coverage: {
    headersComplete: boolean;
    windowCapped: boolean;
    bodiesComplete: boolean;
    syncedAfter: string | null;
    syncedBefore: string | null;
  };
};
```

`EmailSummary` 包含 id、accountId、folderId、subject、from、preview、receivedAt、isRead、isStarred、isReplied?、isForwarded?、hasAttachment、bodyState、previewState、offlineState、pendingChanges。`preview` 为纯文本前 200 个 Unicode 字符，尚无时为空；`previewState` 为 missing / ready / failed：ready 表示 `preview` 已就绪（来自正文下载或列表预览的部分抓取，完整正文的摘要总是覆盖部分抓取的结果），failed 表示已取到邮件开头但没有可显示文字，不再自动重试，missing 表示尚未取过（含临时失败）；`bodyState` 为 missing / fetching / ready / failed；`offlineState` 为只读派生属性 `offlineReady | headersOnly | bodyUnavailable`（`bodyState=ready` 且 `is_partial=0` 时为 `offlineReady`，不受渲染截断 `EmailBody.truncated` 影响；`bodyState=ready` 但 `is_partial=1` 的按需局部缓存在远端仍关联时为 `headersOnly`、已脱离远端时为 `bodyUnavailable`，待补齐完整原文后转为 `offlineReady`；未就绪但远端仍关联且可按需拉取或重试为 `headersOnly`；永久失败 `tooLarge`/`corrupt`、代际失效 `stale` 或已脱离远端但未缓存正文为 `bodyUnavailable`，不再触发自动下载或展示重试按钮）；`pendingChanges=false`，`isRead` / `isStarred` 来自服务器的 Seen / Flagged，`isReplied` / `isForwarded` 反映该邮件是否已回复或已转发（来自服务器标记同步、同账号已发送关联或本机发信送达确认，且不因后续拉取被抹掉）；附件标志来自 MIME 结构，不表示附件内容已缓存。缺主题保持空字符串，由 UI 显示“（无主题）”。

已发送副本（发信设计第 9 节，已实现，macOS 用户手测通过）：`EmailSummary` 新增 `to`（`EmailRecipients { addresses, total }`，最多 3 个地址与总数；已发送角色文件夹的列表行据此显示“致：收件人”）与 `localOnly`（本机已发送副本为 true）。本机副本的 `id` 为 `local-sent:<outbox id>`，恒为已读、无星标、`bodyState=ready`、`pendingChanges=false`；`emails_get`、正文准备、附件保存、回复与转发按 ID 前缀改从快照读取；`emails_fetch_body` 直接返回已就绪，`emails_request_previews` 忽略本机副本，`emails_set_flag` 对其返回 `validation`。本机副本的收件人 `name` 为空。没有已发送角色文件夹的账号不返回本机副本。新增 `outbox_remove_local_copy { emailId }` → `ApiResult<null>`（仅主窗口）：写入 `deleted_locally_at` 并释放快照，不影响服务器，重复调用无副作用；ID 必须是 `local-sent:` 加小写标准 UUID，否则 `validation`（字段 `emailId`），不是可移除的本机副本时 `notFound`。移除成功后宿主向主窗口发出 `mailx://sent-copies` 事件（`SentCopiesChanged { accountId }`），显示已发送的列表据此重新获取。

已发送对账由共享核心完成，不新增 UI 或 MCP 入参：同账号当前来源的服务器副本以原生 `Message-ID` 优先匹配，并允许[服务商兼容层](../architecture/provider-compatibility.md)提供经校验的原始标识。匹配后查询只返回服务器那封，原本的 `local-sent:` ID 不再可读取；发送结果先后顺序及旧缓存的头部补抓不改变 `EmailSummary` / `EmailDetail` 的结构，也不会重新发送邮件。

`coverage` 按查询的账号 / 文件夹作用域汇总当前可选文件夹游标，不计入 Noselect 容器：

- 至少有一个匹配文件夹，且每个都存在游标、`backfill_done=1`、`window_capped=0` 时，`headersComplete=true`。任一文件夹尚未同步、抓取未完成或窗口超过 1,000 封上限时为 false；不存在匹配文件夹时同样为 false。
- `syncedAfter` 是这些游标中最晚的固定 `window_start`，格式为 UTC 日期 `YYYY-MM-DD`；无游标时为 null。起点是各文件夹首次同步或代际切换当日减 30 天，之后不每日滚动。
- `windowCapped=true` 表示至少一个匹配目录达到每轮 1,000 封选取上限；它与是否仍在同步分别表达。
- `syncedBefore=null`、`bodiesComplete=false`。头部完整性只声明同步窗口，不表示整箱历史完整；文本、未读、附件与时间筛选不改变参与计算的文件夹范围。查询窗口之前的历史时，必须结合 `syncedAfter` 解读结果。

任意可选文件夹使用相同的列表、搜索、未读筛选及分页。空状态依据实际目录同步状态区分等待、同步、失败和成功空目录；覆盖数量受限单独提示，不能从 `headersComplete=false` 推断正在同步。搜索和未读筛选保留各自空提示；打开缺少正文的详情会自动请求一次下载，失败后仅手动重试。相关目录数据版本变化后刷新已加载结果并保留仍有效的选中；无关目录通知不重置当前分页。切换查询后丢弃旧请求结果。

### 详情与错误

`emails_get` 接受本地 `emailId` UUID，只能读取与列表相同可见范围中的邮件；返回 summary、to、cc、replyTo、body、bodyFailure 与 attachments。正文未就绪时 body 为 null；就绪时返回纯文本和安全元数据，attachments 来自非内联 MIME 部分。hasAttachment 仍来自远端结构，不能据此生成附件下载链接。此读取命令本身不触发网络下载；UI 单独调用 emails_fetch_body。

非法查询、游标、时间或 UUID 返回 `validation`；邮件不存在、已删除、旧来源或旧 UIDVALIDITY 不可见时返回 `notFound`。数据库错误使用现有 `storageUnavailable` 等脱敏错误；启动未 Ready 使用 `coreNotReady`，宿主来源或负载错误沿用受控 IPC 边界。无网络访问，因此这两个读取命令不报告 IMAP 登录错误；后台错误通过同步状态单独表达。

### 按需正文与外链

| MailxClient 方法 | Tauri 命令与参数 | 成功结果 |
| --- | --- | --- |
| `fetchBody(emailId, options?)` | `emails_fetch_body`，`{ emailId, force?: boolean }` | 最新 `EmailDetail`；`force: true` 时仅对支持按需正文的远端关联邮件（IMAP / EWS）重新向服务器拉取原文，若已有本机 `ready` 正文则重拉失败时保持本机正文不变，仅在本次返回 DTO 上附带瞬时 `bodyFailure` |
| `requestPreviews(emailIds)` | `emails_request_previews`，`{ emailIds: string[] }`（仅 main 窗口） | null；立即返回，结果经 `mailx://email-previews` 推送 |
| `warmBodySession(emailId)` | `emails_warm_body_session`，`{ emailId }`（仅 main 窗口） | null；立即返回。只是提示核心提前建立 IMAP 或 Microsoft Graph 正文连接，从不下载正文；该邮件及其同目录前后邻居都不缺正文、账号已有空闲连接或下载、其他类型的账号或 ID 无效时忽略，不返回错误详情。见[按需正文](../architecture/mail-sync.md#已实现按需正文) |
| `onEmailPreviews(listener)` | `mailx://email-previews`，`{ items: [{ emailId, preview, previewState }] }` | 取消监听函数 |
| `onInboxBodiesCached(listener)`（桌面可选） | `mailx://inbox-bodies-cached`，`string[]`（仅 main 窗口） | 取消监听函数；正文已写入本机缓存的邮件 ID，用于刷新列表和详情 |
| `prepareBody(emailId, loadRemoteImages?, translation?)` | `emails_prepare_body`，`{ emailId, loadRemoteImages?: boolean, translation?: string }`；`translation` 是译文的目标语言，见[邮件翻译](#邮件翻译主窗口) | `{ documentToken }` |
| `printEmails(items)` | `emails_print`，`{ items: [{ emailId, loadRemoteImages?, translation?, comparisonLayout?, comparisonStyle?, openpgpDecrypted? }] }`（`1..=50` 封；桌面端仅 `main` 窗口调用并在独立无 IPC 权限的 `print-{token}` 隔离窗口加载 `BODY_ORIGIN/print/{token}`，Web 端返回 `printToken` 供新标签页访问 `/body/print/{token}`）；始终浅色纸张排版（不注入深色反色滤镜），CSP 为 `sandbox allow-scripts allow-modals` + 静态 `sha256` 宿主打印脚本 + `frame-ancestors 'none'`，并在服务端每次读取打印文档前复核成员与 OpenPGP 私钥有效性（解密明文仅驻留内存，不落盘） | `{ printToken }` |
| `prepareDraftBody(draftId, expectedRevision)` | `drafts_prepare_body`，`{ draftId, expectedRevision }`（仅 main 窗口） | `{ documentToken }`，绑定当前已保存的草稿版本 |
| `releaseBody(emailId, documentToken)` | `emails_release_body`，`{ emailId, documentToken }` | null；幂等释放本次阅读 |
| `bodyDelivered(emailId, documentToken)` | `emails_body_delivered`，`{ emailId, documentToken }`（仅 main 窗口） | `boolean`：该令牌最近一次文档请求是否已由协议返回（每次请求开始时先清除，复用的令牌重新加载失败时返回 false）；令牌已释放、过期或撤销时返回 `notFound` |
| `imageStatus(emailId, documentToken)` | `emails_image_status`，`{ emailId, documentToken }` | `RemoteImageStatus[]`：`{ index, group, role, loading, error }`；仅含当前获准文档中已尝试的远程图片 |
| `retryImages(emailId, documentToken)` | `emails_retry_images`，`{ emailId, documentToken }` | `{ documentToken }`，复用成功图片、清理失败状态、撤销旧令牌 |
| `bodyLinks(emailId, documentToken)` | `emails_body_links`，`{ emailId, documentToken }` | `{ documentToken, links: [{ emailId, index, url }] }` |
| `bodyImagePreview({ emailId, documentToken, source })`（桌面可选） | `emails_preview_body_image`，`{ emailId, documentToken, source }`（仅 main 窗口） | 经过栅格解码校验的静态图像二进制响应（`ArrayBuffer`），`source` 为 `part` / `partIndex` / `remote` / `data`；远程图复核文档授权、远程图片策略与屏蔽状态 |
| `copyBodyImage({ emailId, documentToken, source })`（桌面可选） | `emails_copy_body_image`，`{ emailId, documentToken, source }`（仅 main 窗口） | `null`；复核文档令牌与图片策略后解码受限 RGBA8 位图写入系统剪贴板 |
| `saveBodyImage({ emailId, documentToken, source })`（桌面可选） | `emails_save_body_image`，`{ emailId, documentToken, source }`（仅 main 窗口） | `AttachmentSaveOutcome`；始终弹出系统原生保存对话框（预填推断文件名与校验后扩展名），原子写入并返回不透明 `revealToken`；`part` / `partIndex` 指向因分辨率或文件过大而未显示的内嵌图片时，写入邮件里的原始字节，预览与复制对这类图片仍返回 `notFound` |
| `copyBodyImageUrl({ emailId, documentToken, index })`（桌面可选） | `emails_copy_body_image_url`，`{ emailId, documentToken, index }`（仅 main 窗口） | `null`；仅从本地净化缓存解析指定远程图片槽位的原始 `http(s)` 地址并写入系统剪贴板，不发起网络请求（拦截占位块亦可用） |
| `copyText(text)`（桌面可选） | `clipboard_write_text`，`{ text }`（仅 main 窗口） | `null`；将纯文本（非空且不超过 2 MiB）写入系统剪贴板 |
| `attachmentImagePreview(emailId, attachmentId)`（桌面可选） | `attachments_preview_image`，`{ emailId, attachmentId }`（仅 main 窗口） | 经过栅格解码校验的静态 JPEG/PNG 图像二进制响应（`ArrayBuffer`），拒绝 SVG、HTML 与脚本伪装文件 |
| `openAttachment(emailId, attachmentId, { confirm? })` / `openOpenPgpAttachment(emailId, index, { confirm? })`（桌面可选） | `attachments_open`，`{ emailId, attachmentId \| decryptedIndex, confirm }`（仅 main 窗口） | `{ status: 'opened', fileName }` 或 `{ status: 'confirmationRequired', fileName, mimeType, risk, decrypted }`；前端不传路径。宿主先从核心读取并校验字节（元数据先于任何写盘），再用系统默认程序打开临时只读副本（写入宿主数据目录 `opened-attachments/<emailId>/<p{partIndex} \| d{index}>/<filename>`，不同邮件与解密附件互不覆盖，拒绝符号链接；本机已发送副本的 `local-sent:` 前缀在目录名中写作 `local-sent-`，因为 Windows 文件名不能含冒号）。可执行类型（综合扩展名、MIME 与文件签名）或 OpenPGP 解密附件在写盘前返回 `confirmationRequired`，前端确认后带 `confirm: true` 再调用；取消则不写盘、不打开。启动及每小时检查并自动清理过期副本（普通副本 30 天，解密明文副本 1 天） |
| `copyAttachment(emailId, attachmentId, { confirm? })` / `copyOpenPgpAttachment(emailId, index, { confirm? })`（桌面可选，需 `osClipboardFiles` 能力） | `attachments_copy`，`{ emailId, attachmentId \| decryptedIndex, confirm }`（仅 main 窗口） | `{ status: 'copied', fileName }` 或 `{ status: 'confirmationRequired', fileName, decrypted }`；前端不传路径。宿主先从核心读取字节，将可读写副本（Unix 下权限 `0600`）写入 `opened-attachments/<emailId>/<cp{partIndex} \| dc{index}>/<filename>`（目录名规则同上；与只读打开副本隔离，避免粘贴到文件管理器后继承只读属性，拒绝符号链接），并将文件路径引用写入系统剪贴板（Windows 写入前先清空旧格式，OpenPGP 解密附件写入前先返回 `confirmationRequired`，确认后写入并请求排除系统剪贴板历史 / 监控）。过期清理与打开副本共用（普通 30 天、解密明文 1 天） |
| `requestLink(identity)` | `links_request`，`{ emailId, index, documentToken }` | null；旧编号兼容入口，生产模式拒绝 |
| `openLink(grant)` | `links_open`，`{ emailId, index, documentToken, requestId }` | null |
| `copyLink(identity)` | `links_copy`，`{ emailId, index, documentToken }` | null；仅主窗口可调用，按活跃文档令牌解析真实 http / https / mailto 地址并写入系统剪贴板 |
| `openContextLink(identity)` | `links_open_context`，`{ emailId, index, documentToken }` | null；仅主窗口可调用，正文链接点击（左键 / Cmd / Ctrl / 中键）或右键菜单点击“打开链接”时按活跃文档令牌解析真实 http / https / mailto 地址并交给系统打开 |
| `openExternalLink(url)` | `links_open_external`，`{ url: string }` | `null`；打开应用自身展示的网页链接（AI 回复、邮件摘要、写信 AI、帮助、关于页与更新说明），只接受带主机名、不含用户名密码的 http / https，由系统浏览器打开；主窗口与写信窗口均可调用。邮件正文链接不走这里，只走 `links_open` / `links_open_context` |

`EmailBody = { text: string | null, hasHtml: boolean, truncated: boolean, remoteImagesBlocked: number }`。
`EmailDetail` 另含可选 `unsubscribe?: { webUrl: string | null, mailtoUrl: string | null } | null`，由核心从 `List-Unsubscribe` 信头提取并仅保留合法的明文 `http(s)://`（不含内嵌凭证）与带有效收件人的 `mailto:`；非法或缺失时省略。阅读区在发件人右侧展示轻量「退订」按钮，点击先弹窗展示目标域名与链接或退订邮箱，用户确认后经 `openExternalLink` 或应用内写信草稿执行，不发起静默后台请求。
`bodyFailure` 为 null 或 `tooLarge | corrupt | stale | network | authentication | providerPolicy | protocol | storage`。`corrupt` 表示本机唯一真源（`authoritative`）邮件的本地原始 MIME 缺失或校验失败，属于不可联网重试的永久失败；`providerPolicy` 表示服务商以明确的安全策略信号拒绝访问，只保存固定原因，不保存服务端原文；已缓存正文仍可读取，瞬时失败下载由用户处理后手动重试。
`AttachmentSummary` 包含 id、filename、mimeType、size、isInline；邮件未给出附件名时 filename 为空字符串，界面按当前语言显示占位名，核心不生成面向用户的文本；本轮不提供附件保存接口。
HTML、原始 MIME、凭证及文件路径不经 IPC 返回。

正文界面自动选择格式：hasHtml 为 true 时显示隔离的 HTML，否则显示纯文本；不提供格式切换或“重新加载正文”按钮。缺失正文仍自动下载，下载失败时保留“重试”入口。

下载使用独立的账号路由连接、EXAMINE 和 UID BODY.PEEK[]，不改变服务端已读状态。同一邮件共享 flight，每账号正文串行，账号之间无全局限额。已缓存正文只读本地数据；失败通常以 bodyState=failed 的成功详情返回，前端不能仅靠 Promise rejection 判断失败。邮件不可见时返回 notFound，存储不可写时返回受控错误，不假称已保存失败状态。

每次 HTML 阅读先 prepare，随后用 `new URL(convertFileSrc('', 'mailx-body'))` 设置 pathname `/document/<emailId>` 和 token 查询参数。带静态脚本哈希白名单的 opaque sandbox iframe（`sandbox="allow-scripts"`，无 `allow-same-origin`）只访问该文档；协议 GET 不创建或重绑令牌。离开本次阅读时调用 release，删除令牌、待处理链接授权并释放远程图片内存；迟到的 prepare 结果同样释放，重复 release 无副作用。已确认送达（`bodyDelivered` 为 true）的收件邮件文档在离开后最多保留 30 秒：在此期间回到同一封、同一远程图片决定、同一译文且未重新加载或重新下载正文的阅读直接复用该令牌，不再 prepare；超时、被同一变体的新文档取代、超出 8 份保留上限或令牌签发已满 10 分钟时才 release。复用的文档加载未送达时按上述规则释放并重新 prepare，重试从不复用。草稿预览与 OpenPGP 解密正文不复用。WebView 在 iframe 中显示自身错误页时同样触发 `load`，所以正文 iframe 首次 `load` 后前端调用 `bodyDelivered` 核对文档是否真的返回：未返回时释放旧令牌、重新 prepare 一次；再次未返回则以居中提示替换 iframe，提供重试。协议响应的 `frame-ancestors` 固定为本构建的应用来源（`tauri://localhost`、`http://tauri.localhost`，调试构建另含 `http://localhost:5173`），不随请求读取窗口地址。令牌有效期 30 分钟、最多 128 个，作为清理后备，各自独立；来源、revision、目录、UIDVALIDITY、present 和净化版本变化会令旧绑定失效。桌面保存账号连接成功后还会主动撤销该账号的文档和待处理链接授权，并取消旧阅读的排队/网络图片请求。

**引用折叠**：邮件（非草稿）的 HTML 文档在提供时，依据 `settings.appearance.foldQuotedReplies`（`always` / `conversationOnly` / `never`，默认 `always`）决定是否把回复末尾的被引用邮件折叠到原生 `<details class="mailx-quote">` 中，`<summary>` 为宿主按界面语言生成的“显示引用内容 / Show quoted text”。桌面端与自托管 Web 端在对话视图请求正文文档时附带无权能展示提示 `?conversation=1`（移动端随 `emails_prepare_body` 传入可选 `inConversation: boolean`），当模式为 `conversationOnly` 时仅在对话视图折叠、单封视图直接展开；当当前视图不折叠时（`never`，或单封视图下的 `conversationOnly`），若启用了译文或 L1 动作识别，仍先经 `fold_quotes_for_unwrap` 临时包裹以保持译文分段缓存与 L1 跳过旧引用的一致性，再在资源绑定前经 `unwrap_folded_quotes` 拆除宿主包裹，且不触碰发件人自带 `<details>`。该处理只在显示时进行，在资源绑定之前完成，不改写缓存的净化结果，回复 / 转发草稿与草稿预览不受影响。识别为尽力而为，无法识别、转发邮件、插入式回复或整封都是引用时原样显示（规则见 `docs/architecture/mail-sync.md`）。接口、令牌、CSP 与链接拦截均无变化。

草稿预览先调用 `prepareDraftBody`，再以草稿 UUID 作为正文身份加载 `/document/<draftId>?token=…`；`releaseBody` 和链接事件里的 `emailId` 字段在这条路径上同样传草稿 UUID。令牌内部区分邮件与草稿来源，并绑定草稿所属账号、账号连接 revision 和已保存的草稿 `revision`，不能靠同形 UUID 在两类来源间切换。准备时版本不匹配返回 `conflict`；后续正文、内嵌图片和链接读取均复核草稿存在性与版本，草稿保存、删除或账号连接版本变化 / 移除后旧绑定失效，并返回 `notFound`。主窗口收到草稿变更事件后重新获取草稿，并按新版本准备和释放预览；切换草稿、隐藏和意外重载沿用邮件正文的生命周期规则。

草稿 HTML 由核心把已有受限格式转换为发信 HTML，再经过阅读端净化与资源绑定；正文在 opaque sandbox 内显示，不进入具有 IPC 权限的 DOM。预览保留标题、强调、列表、引用、对齐、固定色板和本地 `cid:` 图片，按正文主题设置显示；不加载远程图片。内嵌图片通过同一令牌下的图片资源读取，`inline_image_preview` 仍仅向写信窗口开放。普通附件在正文外只显示元数据，继续编辑和删除仍由主窗口工具栏提供；此读取流程不修改草稿或触发发送。

`mailx://link-request` 载荷为 `{ emailId, index, url, documentToken, requestId }`。桌面端启用静态宿主脚本时，正文内对已绑定 `/link/` 与 `/action/` 锚点的左键、Cmd/Ctrl 点击与中键点击由 `<head>` 静态脚本直接 `preventDefault` 并经 `mailx:body-link-click`（仅含 `{ kind, index }`，不含 `documentToken` 或真实 URL）通知主窗口，主窗口核验 `origin === 'null'`、`source` 与当前可见活跃令牌后调用 `links_open_context`（或触发对应 L1 动作条目，尚未 `load` 时按需拉取 `listDocumentActions`），避免被慢速远程图片阻塞 `iframe.onload` 或触发 WebView2 子帧导航中止未完成加载；无脚本回退路径（如单端口 Web 与兼容模式）保留原生导航回调取消 WebView 跳转 / 协议 204 后备与 `mailx://link-request` → `links_open` 链路。UI 只接受当前已就绪、可见文档的事件，立即提交身份与一次性 requestId 给 links_open，不提交 URL，不再显示编号列表或逐次确认弹窗。右键正文任意位置（或按上下文菜单键）时，正文静态宿主脚本一律阻止 WebView 原生菜单，并向主窗口上报 `{ x, y, selection, link, image, blockedRemoteIndex }`（纯坐标、选区文本与槽位索引，绝不传递 `documentToken`、`emailId` 或外部图片 URL）；主窗口据此弹出统一的 `BodyContextMenu`（主窗口纯文本回退正文与 OpenPGP 解密纯文本亦经 `PlainBodySurface` 接入同一套菜单）：命中文本选区、链接、图片（支持 `<a><img></a>` 复合命中与受阻远程图片占位块）时对象操作置顶、底部精简保留回复/全部回复/转发，空白处展示阅读辅助（全选、加载远程图片、翻译、深色模式浅色原稿、重新获取正文）与常用邮件操作（不含发件人管理项；草稿预览仅展示文档与对象操作）。链接与图片操作均仅向宿主提交 `{ emailId, documentToken, ... }` 索引，由宿主复核活跃绑定后再写入系统剪贴板、交由系统打开或弹出原生另存为对话框，绝不向剪贴板泄露内部 `mailx-body` 地址与文档令牌。右键命中 L1 识别高亮（`/action/`）时不提供网页链接操作，可在对应条目就绪时提供“添加到日历或待办…”。点击“全选”时主窗口向 iframe 发送 `mailx:body-select-all` 并在正文容器内选中全部文本。悬停通过链接 title 显示真实地址。重复事件、切换邮件、隐藏或文档意外重载后的旧事件均被丢弃。旧编号接口保留内部兼容，生产模式返回空列表且拒绝 links_request。

远程图片策略来自 `settings.security.remoteImages`：`ask`（默认）、`automatic`、`never`，配合同节下的 `trustedImageSenders`（小写精确邮箱数组，最多 500 项）与 `trustedImageDomains`（去前导 `@` 的小写域名数组，最多 500 项）。`ask` 下，若发件人未处于本机屏蔽且命中发件人或域名白名单则直接放行；否则在 HTML 正文上方显示单行提示，拆分按钮主操作「加载图片」只授权当前打开，下拉提供「始终信任该发件人 / 始终信任该域名」（须先成功保存设置再放行）；关闭仅隐藏本次提示，重新打开重新询问。`never` 与本机已屏蔽发件人始终拦截且不显示提示。CID 和已验证 data 图片不受策略影响。prepare 的 loadRemoteImages 默认 false，只有可信主窗口可提交；never 即使收到 true 仍不放行。图片协议每次检查当前策略和文档授权，仅当设置收紧（如切换为 `never`、由 `automatic` 收紧或移除白名单条目）时撤销已有授权。

正文只包含 `/remote/<emailId>/<index>?token=…`，原始图片 URL 不交给 WebView。Rust 根据净化结果解析索引，按账号路由加载，成功图片在当前阅读内存（总量最多 64 MiB）及账号 / 来源 / 连接版本隔离的磁盘缓存中复用。读取始终校验当前身份与显示授权，关闭阅读或收紧策略取消等待/网络任务。支持 `<img src>` 与旧式表格 `background`（`table` / `thead` / `tbody` / `tfoot` / `tr` / `td` / `th`）的 http/https（含 // 地址），两者共用同一顺序的远程图片槽位，每封最多 32 个资源、输入最多 8 MiB、总等待 30 秒、至多 3 次重定向；声明任一边不超过 2 像素且另一边未声明更大尺寸（大于 2 像素或正的百分比 / 相对长度，或为 0 尺寸）的槽位、被显式隐藏且任一边不超过 2 像素的槽位，以及隐藏且未声明任何尺寸的 `<img>`（带非空 `alt`、声明了 >2px 或正相对长度的 `min-` / `max-` 尺寸，或图片 / 隐藏祖先带 `class` / `id` 且保留的 `<style>` 能改 `display` / `visibility` / `opacity` 时仍按正常图片加载）仍计入序号与 `remoteImagesBlocked`，因此只含追踪像素的邮件仍可能显示加载图片提示，但放行后也不会发起请求或生成状态与失败诊断；可见的 600×2、`100%`×2 与 1×240 这类一边不超过 2 像素而另一边更大的图、隐藏且声明了 >2px 或正相对长度且无 ≤2px 边的图以及隐藏的旧式表格 `background` 槽位仍走正常加载；远程格式和账号代理策略见[网络与安全](../architecture/network-security.md)。CSS URL、srcset、正文内联 SVG 等继续移除。详情缓存沿用 email(id) 前缀并增加来源 / revision / generation，下载结束刷新详情和已加载列表页并保留有效选中。

图片状态与重试仅向可信主窗口开放，要求当前文档 token、邮件身份和当前图片许可同时有效。`index` 为当前文档的资源序号，`group` 用首个相同资源的序号标识重复项，`role`（`decorative | content | important`）由宿主从已净化的正文推断，仅用于阅读反馈。状态不携带源地址、替代文本、响应文字或认证信息。错误枚举为 `targetBlocked | proxyPolicyRequired | dns | connect | proxy | tls | httpStatus | notFound | unsupportedType | invalidImage | tooLarge | timeout | cancelled`。重试继承当前阅读授权和成功图片内存，返回独立新绑定与令牌；旧令牌随后释放，失败资源可重新获取，成功资源不重新联网；尚在加载或冷却期内不能重试。未授权/失效文档不提供诊断。

## 3. 当前账号操作

| MailxClient 方法 | Tauri 命令与参数 | 核心服务 | 成功结果 |
| --- | --- | --- | --- |
| `listAccounts()` | `accounts_list`，无参数 | `AccountService::list` | `Account[]` |
| `getAccount(accountId)` | `accounts_get`，`{ accountId }` | `AccountService::get` | `Account` |
| `createAccount(request)` | `accounts_create`，`{ request: { requestId, config } }` | `AccountService::create` | `Account` |
| `updateConnection(request)` | `accounts_update_connection`，`{ request: { accountId, expectedRevision, connection, confirmAuthoritativeDestroy?, localFolderSourcePolicy? } }` | `AccountService::update_connection` | `Account` |
| `updateProfile(request)` | `accounts_update_profile`，`{ request: { accountId, profile } }` | `AccountService::update_profile` | `Account` |
| `updateAccountRoute(request)` | `accounts_update_route`，`{ request: { accountId, expectedRevision, route } }` | `AccountService::update_route` | `Account`（适用于全部非本地账号，含 OAuth2、IMAP/SMTP、POP3、Exchange；推进 `revision` 与 `routeRevision` 并立即重启同步与发件任务） |
| `networkProxyPassword()` | `network_proxy_password`，`{}` | `MailxCore::network_proxy_password` | `NetworkProxyPasswordState { configured }` |
| `setNetworkProxyPassword(password)` | `network_set_proxy_password`，`{ password }` | `MailxCore::set_network_proxy_password` | `NetworkProxyPasswordState { configured }`（存入 `mailx/network/proxy-password`，递增 `defaultRouteRevision` 并重启继承默认路由的账号） |
| `removeNetworkProxyPassword()` | `network_remove_proxy_password`，`{}` | `MailxCore::remove_network_proxy_password` | `NetworkProxyPasswordState { configured }` |
| `testNetworkRoute(request)` | `network_test_route`，`{ request: NetworkRouteTestInput }` | `MailxCore::test_network_route` | `NetworkRouteTestResult`（向 `github.com:443` 分步探测系统静态代理或自定义 SOCKS5 / HTTP CONNECT 代理连通性，返回检测到的非敏感系统代理摘要、各阶段状态 / 耗时与分类错误，不回显凭据或代理原始响应头） |

账号分两部分，各自一个修改请求，生命周期不同：

- **资料**（`profile`：`displayName`、`color`、`senderName`、`useProviderIcon`、`syncWindow`、`syncInterval`、`offlineWindow`）只影响显示、发件人署名或账号级同步与离线缓存策略。`senderName` 是收件人在 `From` 中看到的名字，保存时去首尾空白，空值或 `null` 清除；含控制字符（含 CR / LF，防头部注入）或超过 128 个字符返回 `validation`，`field` 为 `senderName`；省略等同 `null`。`useProviderIcon` 是是否使用可用服务商图标的布尔偏好，默认 `true`。`syncWindow`（可空 `SyncWindow`）、`syncInterval`（可空 `SyncInterval`：`seconds30` / `minute1` / `minutes3` / `minutes5` / `minutes15` / `manual`）与 `offlineWindow`（可空 `OfflineWindow`：`off` / `days7` / `days30` / `days90` / `year1` / `all`）在为 `null` 时跟随全局 `mail.syncWindow` / `mail.syncInterval` / `mail.offlineWindow`。修改资料不推进 `revision`、不修改凭证、不重启连接；以最后一次写入为准，不做乐观锁；若修改了 `syncInterval`，宿主立即重算该账号的同步周期与推送监听启停；若修改了 `offlineWindow`，宿主立即按该账号有效窗口唤醒离线队列或取消未合并的窗口飞行任务。`color` 为 `#rrggbb`（规范为小写）或 `null`，空字符串等同 `null`。
- **连接**（`connection`：`emailAddress`、可空 `providerId`、`imap` / `smtp`、`authentication`、`route`）决定 MailX 如何访问邮箱。修改必须匹配 `expectedRevision`，成功后推进 `revision`，宿主立即重启该账号的同步与正文下载，旧连接不会沿用。若修改连接导致 `mailboxSourceId` 切换且旧来源下存在本机目录里的邮件、远端目录中仅在本机保留的邮件或尚未解决的移动记录，可传入 `localFolderSourcePolicy`（`'reject' | 'migrateLocalFolders'`，默认 `'reject'`）与 `confirmAuthoritativeDestroy`（默认 `false`）；未确认销毁受影响的本机邮件或移动记录时返回 `authoritativeDestroyConfirmationRequired`（`affectedCount` 为受影响的邮件数，同一封邮件只计一次），移动结果未解决的邮件不能随本机目录迁移，选择 `migrateLocalFolders` 时核心在单事务内将 `origin = 'local'` 目录及其邮件、待执行本地删除同步迁移至新来源。修改连接及其 journal 恢复不会改动资料，已关闭的 `useProviderIcon` 也保持关闭。

创建仍是一个请求：`config` 同时包含资料字段（`displayName`、可省略的 `color`、`senderName` 与 `useProviderIcon`）和全部连接字段；省略 `useProviderIcon` 时使用 `true`。连接配置为 `{ host, port, tls, username, trustedCertificate? }`，TLS 为 `implicit`、`startTls` 或用户确认后的 `none`；`trustedCertificate` 是用户信任的服务器证书 SHA-256（64 位小写十六进制），`none` 时不得携带，格式不符返回 `validation`（字段 `imap.trustedCertificate` / `smtp.trustedCertificate`）。连接验证结果的 `code` 为 `certificate` 时，`certificate` 字段带回被拒绝证书的摘要；界面确认后把其中的 `sha256` 写入对应端点的 `trustedCertificate` 再保存。密码认证分 `shared` 和 `separate`；秘密输入必须使用 `keep` / `replace`，完整语义见[账号配置](../architecture/account-configuration.md)。普通创建 / 修改接口中的 OAuth2 输入仍返回 `unsupported`；可信宿主的专用授权会话接口见下文。

创建和修改连接中的 `imap.username` / `smtp.username` 仍为字符串字段，各自去掉首尾空白（Unicode `White_Space` 加 `U+FEFF`，前后端一致）后，空字符串使用本次有效 `emailAddress`，非空值保留大小写。核心先完成规范化，再计算创建请求的幂等身份、邮箱来源与凭证信任；读取 DTO 返回实际保存的有效用户名。因此留空和明确填写同一邮箱地址的创建请求等价。保存后用户名不随邮箱地址自动变化；再次留空保存才按新的邮箱地址解析。有效登录身份改变时，现有来源及凭证确认规则继续适用；SMTP 按已保存的显式凭证类型选择密码认证或 XOAUTH2。

`Account` 返回账号与来源 ID、连接配置的 `revision`、名称、`color`、`senderName` 与 `useProviderIcon`、非敏感配置、凭证是否已配置及信任状态、路由及版本、UTC 时间。已有数据库账号升级后、旧账号快照或 journal 缺少 `useProviderIcon` 时，默认值均为 `true`。没有密码或秘密引用；`connectionStatus` 当前只能是 `unverified`。主机变化不会隐式扩大旧凭证的信任，也不会执行自动连接测试。

命令仅授权本地可信 main 窗口，并由宿主再次检查来源 URL。原始 IPC 负载在受控边界反序列化，畸形参数只返回固定脱敏错误，不透传可能包含输入值的解析异常。客户端不能自报管理员或指定秘密引用；认证配置之间的账号归属由后端生成关系并由数据库复合外键约束。不存在读取秘密、任意 SQL、客户端指定数据库目录或通用主机文件访问接口。原骨架的 `core_info` 已移除。

创建使用 UUID `requestId` 去重：账号尚处初始 revision 且配置及秘密一致才返回原账号；重复键对应不同内容或已被编辑的账号时返回 `idempotencyConflict`。修改连接必须匹配 `expectedRevision`，不匹配返回 `conflict`；前端重新加载供用户处理，不静默覆盖。修改资料只校验账号存在，`expectedRevision` 不参与。

### OAuth 专用宿主命令

以下命令仅可信 main 窗口且核心 Ready 时可调用，不授予正文、写信窗口或 MCP。内置静态受信注册为 `microsoft-personal` 与 `microsoft-work`（其中 `microsoft-work` 另支持 `cloud: "china21Vianet"` 世纪互联中国版云环境，使用用户或管理员在 `portal.azure.cn` 注册的 GUID `clientId`、可选组织 `tenant` 与可选 `clientSecret`，桌面浏览器 PKCE 与自托管 Web / 移动端设备授权均可用）；桌面端另支持受固定服务商策略约束的 `gmail`（必须携带用户自己的桌面应用 `customClient: { clientId, clientSecret }`）；Web 端设备授权入口（`begin_oauth_account_device` / `begin_oauth_reauthorization_device`）始终对 `gmail` 与 `customClient` 返回 `unsupported`；其他 `providerId`（含空与任意 URL）返回 `unsupported`，不会绑定端口、读取代理凭证或打开浏览器。

| Tauri 命令 | 输入 | 结果 |
| --- | --- | --- |
| `accounts_oauth_begin` | `{ request: { providerId, route, customClient?: { clientId, clientSecret }, cloud?: "global" \| "china21Vianet", clientId?, tenant?, clientSecret? } }` | 新账号：宿主直接打开受信授权 URL（Web 端返回设备码提示），仅返回 `{ sessionId }`；没有邮箱地址，`route` 也成为新账号的路由。`customClient` 仅 `gmail` 接受且必填；`cloud: "china21Vianet"` 仅 `microsoft-work` 接受，必填 GUID `clientId`（可选 `tenant` 默认 `organizations`，禁止 `common` / `consumers`；可选 `clientSecret`） |
| `accounts_oauth_finish` | `{ request: { sessionId } }` | 等待回调、交换和 `id_token` 检查，再用候选地址向邮件服务器求证；返回 `OAuthSignInResult`：`{ kind: "verified", emailAddress }` 或 `{ kind: "needsMailbox", suggestion: string \| null }`。已登录的会话保留最多 15 分钟 |
| `accounts_oauth_confirm_mailbox` | `{ request: { sessionId, emailAddress } }` | 只用会话里已有的 token 求证用户填写的地址，不再打开浏览器；成功返回 `verified`，被拒返回 `oauthMailboxRefused`（累计 5 次后会话作废，之后为 `oauthSessionExpired`） |
| `accounts_oauth_create` | `{ request: { sessionId, requestId, profile: { displayName, color, senderName, useProviderIcon } } }` | 从邮箱已确认的会话创建账号并返回 `Account`；服务器、登录名和路由来自会话与受信注册，不接受调用方提供。资料校验失败时会话保留以便重试，成功后会话与 token 立即丢弃 |
| `accounts_oauth_reauthorize` | `{ request: { providerId, accountId, expectedRevision, customClient?: { clientId, clientSecret }, clientId?, tenant?, clientSecret?: { action: "keep" \| "clear" \| "replace", value? } } }` | 固定当前 OAuth 账号目标并打开受信授权 URL，仅返回 `{ sessionId }`。`gmail` 省略 `customClient` 时复用本机凭据库已保存的 `clientSecret`（缺失返回 `secretMissing`）；`ms-cn-byo-v1:*` 世纪互联账号默认继承已保存的 `clientId`、`tenant` 与可选 `clientSecret`（公共客户端跨设备同步后无需任何密钥即可一键重授权），也允许在同云环境、同主体与同邮箱前提下更换 `clientId` / `tenant` / `clientSecret` |
| `accounts_oauth_reauthorize_finish` | `{ request: { sessionId } }` | 等待回调，用账号自己的地址求证，核对稳定身份后更新凭证并返回 `Account` |
| `accounts_oauth_cancel` | `{ request: { sessionId } }` | 取消等待中的监听 / 交换，或丢弃已登录的会话及其 token；重复取消无副作用 |
| `accounts_oauth_token_verify` | `{ request: { providerId, cloud?: "global" \| "china21Vianet", emailAddress, clientId, refreshToken, clientSecret?, protocol, tenant?, route } }` | 验证已有 Microsoft OAuth 刷新令牌与客户端 ID（`cloud: "china21Vianet"` 仅支持 `microsoft-work` 并锁定世纪互联官方端点；自动或按指定协议探测 Graph / IMAP 权限并完成规范刷新与邮箱求证），将已验证授权放入 15 分钟就绪会话，返回 `OAuthTokenVerificationResult { sessionId, emailAddress, providerId, protocol, canWrite, canSend }`，供随后调用 `accounts_oauth_create` 创建账号 |
| `accounts_oauth_token_create` | `{ request: { requestId, providerId, cloud?: "global" \| "china21Vianet", emailAddress, clientId, refreshToken, clientSecret?, protocol, tenant?, route, profile } }` | 一步验证并创建导入令牌账号（供批量导入使用），带 `requestId` 幂等重放与已删除创建墓碑冲突检查，返回 `CreatedOAuthTokenAccount { account, protocol, canWrite, canSend }` |
| `accounts_oauth_token_reauthorize` | `{ request: { accountId, expectedRevision, clientId, refreshToken, clientSecret: { action: "keep" \| "clear" \| "replace", value? }, tenant?, cloud? } }` | 仅适用于 `reauthorization: "importedToken"` 的既有账号；自动继承并锁定原账号云环境（全球版或世纪互联中国版）与原协议（Graph 或 IMAP/SMTP），验证同主体与同邮箱后原地轮换令牌、可选更换 `clientId` / `clientSecret` / 能力档位，保留本地缓存与 `mailboxSourceId`，返回 `CreatedOAuthTokenAccount` |

调用方不提供授权 / token URL、PKCE 秘密、回调内容、已验证主体、邮箱地址（先于登录）或 IMAP / SMTP 服务器：创建账号时核心用已确认的邮箱和受信注册项的服务器与登录名生成配置，前端只提供网络路由、资料及（`gmail` 桌面端所需的 `customClient` 或 `microsoft-work` 世纪互联所需的 `clientId` / 可选 `tenant` / 可选 `clientSecret`）客户端凭据；导入令牌接口仅接受 `microsoft-personal` / `microsoft-work`（世纪互联仅 `microsoft-work`）的 `clientId`、`refreshToken`、可选 `clientSecret` / `tenant` 与协议偏好，端点与主机仍由后端服务商策略锁死。用户键入的邮箱在邮件服务器用该会话的 token 打开它之前不被信任。`configuration.targetMailboxResource` 是已验证邮箱目标，不能作为 token resource 配置；`configuration.customClientId` 仅对自建客户端或导入令牌账号返回非机密的 `clientId`，`clientSecret` 永不返回；`configuration.reauthorization`（`"browser" | "importedToken"`）、`configuration.canSend` 与 `configuration.canWrite` 表达重授权方式与经验证的发信/写回能力。会话最多八个，等待浏览器最长五分钟，已登录的会话再保留最多十五分钟；每个会话的结果只可消费一次，到期自动清理监听任务和未消费的授权结果（含 token），不依赖前端再次调用。`ConfirmOAuthMailbox`、`CreateOAuthAccount`、`OAuthSignInResult` 的类型由 Rust DTO 生成。`configuration.issuer` 是验证器返回的已验证 issuer（多租户端点下因租户而异），不是注册项常量。账号摘要的 `authentication` 现在显式带 `kind`：`password` 保留原密码摘要，`oauth2` 使用 `configuration`、`state=connected | needsReauthorization` 和 `imap` / `smtp` 的 `{ id, generation, credentialConfigured, trust }`；所有结果均无 token。旧密码快照可读，写出带 `kind=password`。当前 OAuth 连接编辑不可用；专用重授权接口核对预期 revision 与稳定身份，账号设置的“重新登录”调用它。 授权会话的回调路径与授权地址附加参数（`prompt`、`login_hint`、`nonce`）完全由受信注册项决定，调用方不可提供。管理员关闭协议时，同步与验证报告 `providerPolicy`，发信失败原因为 `providerPolicy`，均不含服务器文字。授权错误使用固定结构化码：`oauthNetwork`、`oauthProxy`、`oauthTls`、`oauthTimeout`、`oauthRateLimited`、`oauthServerUnavailable`、`oauthAuthorizationDenied`、`oauthSessionExpired`、`oauthInvalidResponse`、`oauthReauthorizationRequired`，以及邮箱连通性校验与身份区分码：`oauthMailboxRefused`（该邮箱无法用这次登录打开）、`oauthMailboxNetwork` / `oauthMailboxProxy` / `oauthMailboxTls` / `oauthMailboxTimeout`（浏览器授权已完成后，邮件协议端口建连失败）、`oauthUsePersonalEntry`（个人账号入了工作条目）、`oauthUseOrganizationEntry`（工作或学校账号入了个人条目），不透传回调、URL、token 或服务端文字；网络与临时服务错误不会被报告为表单参数错误。

### 桌面窗口命令

自定义标题栏使用两个仅属于桌面宿主的命令，不经过核心服务，也不受 Ready 检查影响，启动中和启动失败时标题栏仍可操作：

| 命令与参数 | 结果 |
| --- | --- |
| `window_get_chrome`，无参数 | `{ platform, leading, trailing, state, translucent }`：平台、标题内容前后要绘制的按钮、`{ maximized, fullscreen, focused }`、窗口是否支持系统材质（目前仅 macOS 为 true） |
| `window_perform`，`{ action }` | `action` 为 `minimize` / `toggleMaximize` / `toggleFullscreen` / `close` / `startDragging` / `titleBarDoubleClick` |
| `window_set_theme`，`{ theme, windowTranslucency? }` | `theme` 为 `system` / `light` / `dark`；只作用于调用窗口。macOS 上传入布尔值 `windowTranslucency` 时启用或移除系统材质，省略时保持原状 |

状态变化通过 `mailx://window-state` 事件推送，定向到变化所属的窗口（main 或各写信窗口）。`titleBarDoubleClick` 由宿主按系统偏好执行：macOS 读取“连按窗口标题栏”设置，Linux 读取 GtkSettings 的 `gtk-titlebar-double-click`，Windows 切换最大化。Linux 按钮布局来自 `gtk-decoration-layout`；macOS 保留系统红绿灯。这两个命令对 main 和写信窗口都开放，且只作用于调用它的窗口；写信窗口的双击偏好与 Linux 按钮布局与 main 完全相同。

### 写信窗口与发送命令（发信步骤 4a）

桌面应用菜单只向受信的 main 和 composer 提供以下宿主命令。邮件与草稿操作在目标窗口内继续调用各自已有的接口。

| 命令 | 作用 |
| --- | --- |
| `app_menu_update { groups }` | 发布调用窗口的本地化菜单、快捷键及可用状态；macOS 在窗口切换时选用前台窗口的菜单。 |
| `app_menu_windows` | 返回受信窗口的 `{ label, title, focused }[]`。收到 `mailx://app-menu-windows-changed` 后重新读取。 |
| `app_menu_focus_window { label }` | 显示、还原并聚焦指定的受信窗口。 |
| `app_menu_main_action { id }` | 仅接受设置、关于、更新、账号、指南、快捷键、三个主题、新建邮件及退出的固定动作。跨窗口转发须等主窗口订阅完成并报告 ready，提前调用返回 `coreNotReady`。退出直接进入现有的草稿保存流程。 |

窗口分两类：`main` 与 `composer-<uuid>`（后缀必须是小写连字符格式的 UUID，`composer-x`、大写、无连字符、带花括号都被拒绝）。每个命令先过 Tauri capability（`capabilities/main.json`、`capabilities/composer.json`），再过宿主侧的 `window_access` 白名单；两者页面来源检查一样严格（打包内页面或调试构建的 `localhost:5173`，URL 不得带用户名或密码，路径与查询不限）。任何拒绝都是同一个脱敏的 `validation`（字段 `caller`）。传给核心的主体由窗口类别决定，请求里没有任何主体字段：main 为 `Caller::MainWindow`，composer 为 `Caller::Composer`。

| 命令 | main | composer | 说明 |
| --- | --- | --- | --- |
| `accounts_list`、`settings_get`、`window_get_chrome`、`window_perform`、`window_set_theme` | 是 | 是 | 窗口命令只作用于调用窗口 |
| `translation_status`、`translation_translate`、`translation_cancel`、`translation_clear`、`translation_clear_all`、`translation_cache_stats`、`translation_keys`、`translation_set_key`、`translation_remove_key`、`translation_proxy_password`、`translation_set_proxy_password`、`translation_remove_proxy_password`、`translation_test` | 是 | 否 | 仅 main 的 capability（`capabilities/main.json`）授予；写信窗口没有这些权限，见“邮件翻译（主窗口）” |
| `contacts_suggest { query, limit? }` | 是 | 是 | 收件人补全，只读本机已缓存的邮件，见“收件人补全” |
| `drafts_get`、`drafts_update`、`drafts_delete` | 是 | 仅自己的草稿 | 草稿 id 必须等于窗口标签里的 id，否则拒绝。`drafts_delete` 接受 `{ id, expectedRevision? }`。版本可省略，传入时必须为 `u32`，显式 `null` 返回校验错误。Web 编辑器关闭或丢弃时传入看到的版本，核心在同一个写锁内核对版本并删除，其他页面已保存时返回 `conflict`。列表确认删除可只传 ID。回复类草稿在 `Draft` 中携带可选 `sourceSubject`（来源邮件原主题）与 `threadDetached`（是否脱离原对话），`UpdateDraftRequest` 接受可选 `detachThread?: boolean` 无损清空或恢复回复串联头（`in_reply_to` / `references_header`） |
| `drafts_prepare_body { draftId, expectedRevision }` | 是 | 否 | 为已保存版本创建只读正文令牌；HTML、内嵌图片及链接使用隔离正文协议，见“按需正文与外链” |
| `attachments_add { request: { draftId, expectedRevision } }`、`attachments_remove { request: { draftId, attachmentId, expectedRevision } }` | 是（主窗口内写信） | 仅自己的草稿 | 见下一行说明 |
| `attachments_add_dropped { request: { draftId, expectedRevision, dropId, placement } }` | 是（内嵌写信） | 仅自己的草稿 | 请求里没有本地路径：`attachments_add` 由宿主打开系统多选对话框（取消返回 `null`），`attachments_add_dropped` 认领宿主收到的系统文件拖放（见下方 `composer://files-dropped`）：`dropId` 必须是该窗口最近一次已松手的拖放，否则返回 `null`；`placement` 为 `attachment` 或 `inline`，返回 `{ draft, inserted, attachedInstead }`，`inline` 时正文拒收的图片（`unsupportedImage`）改为附件并计入 `attachedInstead`。`attachments_add` 返回最新 `Draft`；均已入队的草稿返回 `draftLocked`，revision 不符返回 `conflict`，超限返回 `attachmentTooLarge` / `tooManyAttachments` |
| `attachments_add_clipboard { request: { draftId, expectedRevision } }` | 是（内嵌写信） | 仅自己的草稿 | 请求里没有本地路径：宿主直接读取系统剪贴板文件列表（`arboard`），跳过文件夹并计数；按文件头把正文支持的内嵌图片存为内嵌图片并返回 `inserted`，其余普通文件（含正文拒收的图片）作为普通附件添加，返回 `ClipboardFilesAdded \| null`（`{ draft: Draft \| null, inserted: InlineImage[], folders: number }`；剪贴板无文件列表时返回 `null`，仅含文件夹时 `draft` 为 `null`、`inserted` 为空）。锁定、冲突、超限错误码同 `attachments_add` |
| `attachments_add_bytes` | 是（内嵌写信） | 仅自己的草稿 | 粘贴虚拟非图片文件字节用。请求体为原始文件字节；请求头 `x-mailx-draft-id`、`x-mailx-expected-revision`（十进制）、`x-mailx-file-name`（百分号编码的 UTF-8），返回最新 `Draft`；缺少或无效请求头、非原始请求体返回 `validation`（字段 `request`），超过 `maxTotalBytes` 返回 `attachmentTooLarge` |
| `attachments_policy { accountId }` | 是 | 是 | 返回 `AttachmentPolicy { maxTotalBytes, maxCount, serverLimitMb }`；`serverLimitMb` 只是提示，核心在添加与入队时仍然裁决 |
| `drafts_create { request }`、`drafts_create_from { request }`、`drafts_list { accountId? }` | 是 | 否 | 创建在 main 完成；`drafts_create` 由宿主读取 `compose.defaultAccountId` 传给核心；`drafts_create_from` 由宿主读取当前 `effectiveLocale` 生成引用头，若来源邮件属于不可发信容器或账号（如本机文件夹 `local` 或未启用 SMTP 的 POP3），核心回退按指定 `senderAddress` 或 `compose.defaultAccountId` 解析可发信账号，无任何可发信账号时返回 `notFound`；`CreateDraftFromRequest` 可选带 `quotedText`（仅 `reply` / `replyAll`、非空白且不超过 1 MB），传入时仅引用所选纯文本片段并纳入幂等指纹；`kind: "new"` 表示再次编辑（以指定邮件为蓝本创建全新新邮件草稿，保留收件人、主题、正文、内嵌图片与附件，不加引用和串联头，默认不套新建模板与默认签名） |
| `outbox_queue_send { draftId, expectedRevision, clientMutationId, scheduledAt? }` | 是（主窗口内写信，任意草稿） | 仅自己的草稿 | 宿主读取 `compose.undoSendSeconds`（携带 `scheduledAt` 时直接以该时间作为 `notBefore`，不叠加撤销窗口）；主体按窗口为 `MainWindow` 或 `Composer`，核心两者都接受 |
| `outbox_list { accountId?, includeAll? }`、`outbox_get { id }`、`outbox_cancel { id }`、`outbox_retry_now { id }`、`outbox_send_now { id }` | 是 | 否 | `outbox_send_now` 仅作用于 `queued` 项：清除 `scheduledAt`、改写冻结快照 `Date` 头为当前时间并唤醒立即发送（`sending` 返回 `alreadySending`） |
| `outbox_delete { id }` → `ApiResult<null>` | 是 | 否 | 删除未发出的 `queued` 或活跃 `failed` 项（含定时发送），连同草稿、快照及该草稿的其他 `failed` / `canceled` 项；已开始发送报 `alreadySending`，草稿已重新入队报 `draftLocked`，已被新发送取代的旧失败项或其他状态报 `conflict`，不存在报 `notFound` |
| `outbox_delete_failed { id }` → `ApiResult<null>` | 是 | 否 | 只删 `failed` 项，连同草稿及该草稿的其他 `failed` / `canceled` 项；草稿已不存在时只删这一行。不是 `failed` 为 `conflict`，草稿已重新入队为 `draftLocked`，不存在为 `notFound`。只发 `mailx://drafts`（`deleted`），不发 outbox 事件，以免被当成新的失败；主窗口收到草稿删除时同时刷新发件箱 |
| `outbox_resolve_unknown { id, choice, clientMutationId }` | 是 | 否 | `choice` 为 `markSent` / `resend`；核心接受 `Composer` 与 `MainWindow`，MCP / 模型仍为 `forbidden` |
| `composer_open { draftId, fresh?, scheduledAt? }` | 是 | 否 | 草稿必须存在；创建或聚焦 `composer-{draftId}`。`fresh: true`（草稿刚为这个窗口创建）使页面 URL 带 `&fresh=1`，关闭时选择“不保存”会删除草稿；省略即 false。可选 `scheduledAt`（RFC 3339）用于内联写信弹出新窗口时保留尚未提交的定时时间 |
| `composer_focus { draftId }` | 是 | 否 | 返回 `bool`：已有 `composer-{draftId}` 窗口时取消最小化并聚焦，返回 `true`；没有则返回 `false`，不创建窗口、不检查草稿是否存在。主窗口内写信打开草稿前用它保证一份草稿只在一处编辑（[发信设计 17.7](../architecture/sending.md#177-写信打开方式)）。非规范 id 为 `validation`（字段 `draftId`） |
| `composer_set_inline { draftId: string \| null }` | 是 | 否 | 同步命令，按调用顺序生效。报告主窗口内嵌写信区当前显示的草稿（`null` 为没有）；宿主只保存最近一次报告。工具层（MCP 与内置助手）把它与有写信窗口的草稿同样视为正在编辑：修改、删除、发送和增删附件返回 `draftOpen`，`draft_list` 的 `open` 为 `true`。主窗口每次加载时先报告 `null`，清除上一次页面遗留的值。非规范 id 为 `validation`（字段 `draftId`） |
| `composer_close { force }` | 否 | 是 | 销毁调用窗口；草稿由前端先写出，宿主只负责关闭 |
| 其余全部命令（账号修改、邮件 / 正文 / 链接 / 图片 / 附件、同步、设置修改、通知） | 是 | 否 | 与此前一致 |

返回值与错误沿用 `ApiResult`；错误码 `bodyNotCached`、`draftLocked`、`forbidden`、`alreadySending`、`conflict`、`idempotencyConflict` 原样透传。核心调用都在阻塞线程上执行。

内嵌图片（已实现，macOS 用户手测通过；设计见[发信设计 16.11](../architecture/sending.md#1611-第二批内嵌图片)）的命令如下，权限与上表的 `attachments_add` 相同（main 可用于主窗口内写信，composer 仅自己的草稿）：

| 命令 | 说明 |
| --- | --- |
| `inline_images_add { request: { draftId, expectedRevision } }` | 宿主打开只列 PNG / JPEG / GIF / WebP / AVIF / BMP / ICO 的系统对话框（可多选），取消返回 `null`；成功返回 `{ draft, inserted: InlineImage[] }`，`InlineImage { attachmentId, contentId, fileName }` 按选择顺序排列，前端据此在光标处插入 `cid:` 图片。整批在一个事务内写入，任一文件不合格则整批不存 |
| `inline_images_add_bytes` | 粘贴用。请求体为一张图片的原始字节；请求头 `x-mailx-draft-id`、`x-mailx-expected-revision`（十进制）、`x-mailx-file-name`（百分号编码的 UTF-8）。返回同上（`inserted` 只有一项）；缺少或无效请求头、JSON 请求体返回 `validation`（字段 `request`） |
| `inline_image_preview { draftId, attachmentId }` | 只读，直接返回原始字节响应（不走 `ApiResult` 包装）：核心校验后的原生格式预览图，失败时以序列化的 `AppError` 拒绝，找不到或不是内嵌图片为 `notFound` |

- 接受 PNG（含 APNG）、JPEG、GIF、WebP、AVIF、BMP、ICO（按文件头判断），其余格式（如 SVG、TIFF）、单边超过 32,768 像素或总像素超过 3,600 万以及结构损坏返回 `unsupportedImage`；修订号、锁定与超限沿用 `conflict`、`draftLocked`、`attachmentTooLarge` / `tooManyAttachments`。
- `DraftAttachmentSummary` 增加 `inline: boolean` 与 `contentId: string | null`（内嵌图片的 Content-ID，不带尖括号；普通附件为 `false` / `null`）；附件栏只列 `inline: false` 的项，合计大小仍包含内嵌图片。
- 新增附件或内嵌图片时，核心在同一事务里删除已保存正文未引用的内嵌图片；前端在每次新增前先保存正文。
- 草稿 `bodyHtml` 白名单放行 `<img src="cid:…" alt width height>`，`src` 只认 `<32 位小写十六进制>@<域名>` 的 Content-ID 格式，其他图片仍被去掉。
- 应用 CSP 的 `img-src` 增加 `blob:`，供编辑器显示预览。

前端用法（4b）：主窗口创建草稿时，`drafts_create` 的 `accountId` 在浏览单个账号的文件夹时传该账号，在统一收件箱等跨账号视图中，未固定默认发件账号且阅读区打开着邮件时传该邮件所属账号，其余情况（含草稿 / 发件箱视图）传 `null`（由宿主按 `compose.defaultAccountId` 解析）；`drafts_create_from` 遇 `bodyNotCached` 时先调用 `emails_fetch_body`，成功后用**同一个** `clientMutationId` 重试一次；写信窗口的每次保存都带上次保存的 `expectedRevision`，`conflict` 后重新 `drafts_get`，不静默合并。`mailx://notification-open` 的载荷可带 `outboxId`，主窗口据此选中发件箱项。

回复 / 转发的语言由宿主读取设置后传给 `create_draft_from_localized`，请求不增加客户端可指定的 locale 字段。引用头标签、句子和图片替代文字的占位标签使用创建时的有效语言，并按现有路径转义；图片 alt 保留原值、不再次解析模板参数，整个占位计入既有 512 KiB 引用上限。原邮件、主题前缀识别、线程字段和日期格式沿用现状。引用内容创建后作为草稿内容固化，语言切换不重写已有草稿，也不改变草稿 revision、dirty 状态或发送确认进度；相同 mutation 重放保留首次创建的语言。

事件：`mailx://outbox`（载荷 `OutboxChanged`）与 `mailx://drafts`（载荷 `DraftChanged`）发给 main，并发给受影响草稿的 `composer-{draftId}`（若该窗口存在）。`mailx://app-closing` 在明确退出应用时发给每个写信窗口；`mailx://composer-close-requested` 在系统要求关闭某写信窗口时发给它，两者载荷均为 `{ generation: number }`。保存或明确放弃后调用 `composer_close({ force: false, generation })`，取消时调用 composer 专属的 `composer_cancel_close({ generation })`（整应用退出时若因写信窗口保存失败而取消，宿主会恢复本轮隐藏的窗口与托盘并聚焦该写信窗口）。`mailx://app-close-cancelled` 的同形载荷撤销这一轮关闭；迟到确认不能关闭新一轮窗口。普通关闭不强制超时销毁；整应用退出触发后先立即隐藏可见窗口与托盘并静默收尾，最多等待 30 秒，未能安全完成时取消退出、恢复窗口与托盘并聚焦主窗口说明，详见[后台运行与退出](../architecture/desktop-lifecycle.md)。

**邮件签名（[发信设计](../architecture/sending.md) 17.9）。** 命令：`signatures_list`（两种窗口）、`signatures_save` / `signatures_delete` / `signatures_set_default` / `signatures_set_account_default`（仅 main）、`signatures_add_image` / `signatures_add_image_bytes` / `signatures_image_preview`（仅 main）、`drafts_apply_signature`（两种窗口，写信窗口只能指定自己的草稿）。除预览外都返回完整的 `SignaturesState { signatures, accountDefaults, replyDefault, accountReplyDefaults }`，改动后向所有窗口发 `mailx://signatures-changed`（载荷同上）。

- `signatures_list` 返回 `SignaturesState`；`Signature` 包含 `id`、`name`、`bodyHtml`（已清洗的 HTML fragment）、`bodyText`（只读派生的纯文本）、`editorMode`（始终返回，`"visual"` 或 `"source"`）、`images`（`SignatureImage[]`）、`isDefault`、`createdAt`、`updatedAt`。`replyDefault`（`GlobalReplySignatureMode`：`followNew` / `none` / `specific`）控制全局回复 / 转发默认签名；`accountReplyDefaults` 记录按账号的回复 / 转发覆盖（`AccountReplySignatureMode`：`auto` / `followGlobal` / `sameAsNew` / `none` / `specific`，未列出的账号为 `auto`）；`SenderIdentity.replySignature`（`IdentityReplySignature`：`auto` / `followAccount` / `sameAsNew` / `none` / `specific`）控制别名的回复 / 转发默认签名。`signatures_set_default` 传入 `replySelection` 时更新全局回复默认，否则按 `signatureId` 更新全局新邮件默认；`signatures_set_account_default` 支持分别或同时更新 `selection` 与 `replySelection`。草稿创建（新邮件 vs 回复 / 全部回复 / 转发）与写信区切换发件人按同一规则解析有效签名。
- `signatures_save { request: SaveSignatureRequest }` 创建（`id` 为 `null`）或更新签名。`SaveSignatureRequest` 包含 `id`（可选）、`name`、`bodyHtml`、`editorMode`（可选，省略时更新保留原值、新建 `visual`，避免旧客户端降级源码签名）、`stagedImages`（`StagedSignatureImage[]`）。核心按 `editorMode` 应用对应 profile（`visual` 用写信白名单，`source` 用签名 profile），只保留 `bodyHtml` 引用的图片。签名内容不超过 256 KiB，最多 10 张内嵌图片、总计 5 MiB，全局最多 50 个签名。错误字段：`signature.id`、`signature.name`、`signature.bodyHtml`、`signatures.limit`；超过图片数量返回 `tooManyAttachments`，超过单张或总大小返回 `attachmentTooLarge`。
- `signatures_add_image` 打开系统文件选择（可多选，取消返回 `null`），返回 `StagedSignatureImage[]`；`signatures_add_image_bytes` 接收粘贴字节（请求头 `x-mailx-file-name`，百分号编码的 UTF-8），返回单个 `StagedSignatureImage { id, fileName, mediaType, size, contentId, blobHash }`。接受 PNG（含 APNG）/ JPEG / GIF / WebP / AVIF / BMP / ICO，单张不超过 5 MiB，单边不超过 32,768 像素且总像素不超过 3,600 万；文件超过 5 MiB 返回 `attachmentTooLarge`，格式不受支持、尺寸超限或结构损坏返回 `unsupportedImage`。
- `drafts_apply_signature` 把草稿签名块替换为指定签名（`null` 移除签名），同一事务更新正文与 revision；`conflict` / `draftLocked` 与模板切换相同。
- 草稿 `bodyHtml` 中签名块格式为 `<div data-mailx-signature="UUID" data-mailx-signature-mode="source|visual">...</div>`；`mode` 属性告知前端与核心该块用哪套 profile。当 `compose.signatureDivider` 为 `true`（默认）时，非空可视化签名若开头没有分隔线（`<hr>` 或 `--` / 连续横线文本行），核心会在签名块内部最前面自动前置 `<hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px">`，切换或清空签名时随签名块一并替换或移除；源码签名不受影响。可视化签名块可编辑，源码签名块在写信区只读、整块可删除。保存草稿时，核心对源码块 inner HTML 应用签名 profile（表格、受控内联样式），对块外严格；发出时剥离 `data-mailx-*` 并给源码块包装 `white-space:normal`。签名块删除后，存储的 `editorMode` 兜底使旧草稿保留表格。

**发信模板（[发信设计](../architecture/sending.md) 17.10）。** 命令：`templates_list`（两种窗口）、`templates_save` / `templates_delete` / `templates_set_default` / `templates_set_account_default` / `templates_image_preview`（仅 main）、`templates_save_from_draft` 与 `drafts_apply_template`（两种窗口，写信窗口只能指定自己的草稿）。除预览外都返回完整的 `TemplatesState { templates, defaults, accountDefaults }`，改动后向所有窗口发 `mailx://templates-changed`（载荷同上）。模板编辑器的图片沿用 `signatures_add_image` / `signatures_add_image_bytes` 暂存，保存时只留下正文引用的图片。

- `SetDefaultTemplateRequest { kind, templateId | null }` 只接受 `new` / `reply` / `forward`，`replyAll` 返回 `validation`（`field` 为 `kind`）。`SetAccountTemplateRequest { accountId, kind, selection }` 的 `selection` 为 `followDefault` / `none` / `specific`。账号某类型的有效模板：自己的设置，否则（回复全部）与该账号的回复相同，否则全局默认；核心 `TemplatesState::effective_template_id` 与前端 `effectiveTemplateId` 规则一致。
- `CreateDraftRequest` 与 `CreateDraftFromRequest` 增加可选 `template: DraftTemplateSelection`（`default` / `none` / `specific`）。`default` 在请求自带正文（MCP 或 AI 给了 `bodyHtml`）时不套用；`specific` 放在自带正文之上。模板放在最前面，签名和引用原文在它下面；新邮件的主题为空时取模板主题，回复和转发保留生成的主题。模板图片按草稿复制并换成草稿自己的 Content-ID。再次编辑（`CreateDraftFromRequest.kind = new`）默认不套用新建模板和默认签名（显式 `specific` 仍生效）。
- `ApplyDraftTemplateRequest { draftId, expectedRevision, templateId | null }` 把签名块与引用（回复的引用开头、转发分隔行）以上的内容换成模板，`null` 换成一个空行，同一事务更新正文、主题、模板图片与 revision，`conflict` / `draftLocked` 与签名切换相同。新邮件的主题为空，或仍是上一个模板给的主题且草稿未改动时，跟随新模板。
- `SaveTemplateFromDraftRequest { draftId, name }` 保存签名与引用以上的内容和其中的图片；新邮件同时保存主题。调用前前端先保存正文。
- `Draft` 增加 `templateId` 与 `untouchedFingerprint`。应用生成内容（无自带正文的创建、套用模板）时核心写入指纹，普通保存不改它。指纹覆盖主题、签名以外的正文文字、`cid:` 图片数、模板附件 / 预设收件人数、表格单元格数以及签名以外的受控富文本格式（如 `data-color`、`data-highlight`、`data-font`、`data-size`、`u`/`s`、`data-align`、`data-indent`、`data-first-indent`、`data-bg`、分隔线属性），仅修改颜色等格式也会被视为已改动；应用自动重填位于着色 `<span>` 内的变量时指纹不变。草稿与指纹一致即“未改动”：无收件人、无普通附件的未改动草稿算空白（不进草稿列表，关闭时直接删除，启动时清理），写信区切换模板也无需确认。前端 `untouchedFingerprint`（`draft-html.ts`）与核心 `untouched_fingerprint` 用同一规则和共享测试向量。
- 错误字段：`template.name`、`template.subject`、`template.to`、`template.cc`、`template.bcc`、`template.recipients`、`template.bodyHtml`、`templates.limit`（最多 100 个模板）。
- 变量、附件与预设收件人（[发信设计](../architecture/sending.md) 17.10 / 17.11）：`Template` 增加 `to` / `cc` / `bcc`（`MailAddress[]`）、`attachments: TemplateAttachment[]` 与 `variables: TemplateVariable[]`。`SaveTemplateRequest` 增加可选 `to` / `cc` / `bcc`、`keptAttachments`（要保留的现有附件 id；省略表示全部保留）和 `stagedAttachments`；后者由仅主窗口可用的 `templates_add_attachments` 选取文件并暂存（取消时返回 `null`），文件类型以内容为准。`SaveTemplateFromDraftRequest` 增加 `includeAttachments` 与可选 `includeRecipients`（默认 `false`）。`Draft` 增加可选 `templateRecipients: DraftTemplateRecipients { to, cc, bcc }`（记录由当前模板新写入各栏的小写邮箱地址，切换或清除模板时仅替换这些地址；`drafts_update` 保存时自动裁掉已被用户删除的地址）。`DraftAttachmentSummary` 增加 `fromTemplate`。`drafts_update` 保存时，如果“收件人”一栏有人，核心会填上还在等收件人的变量，所以返回的 `bodyHtml` 可能与请求不同；前端按已有规则接受规范化后的正文。未改动指纹在有模板附件或模板带入收件人时会分别多算对应数量（均为空时与之前相同），前后端共用测试向量。

`composer://files-dropped` 在系统文件拖到 main 或写信窗口上时发给该窗口，载荷 `FileDragEvent { dropId, phase, position, files, folders, images }`：`phase` 为 `enter` / `over` / `drop` / `leave`；`position` 是窗口内的 CSS 像素坐标（`leave` 时为 `null`）；`files` 是可添加的普通文件数，`folders` 是被略过的文件夹等条目数，`images` 表示全部文件按扩展名看都是正文可显示的图片。载荷不含路径。同一次拖动从进入到松手沿用一个 `dropId`，新的拖动替换窗口里未认领的上一次。

### 文件夹与同步状态

| 命令与参数 | 结果 |
| --- | --- |
| `folders_list`，`{ accountId }` | `Folder[]`：该账号当前服务器身份（`mailboxSourceId`）下的文件夹，含 `parentId` 层级、生效角色、`origin`（`remote` 服务器文件夹 / `local` 本地文件夹）、`selectable`（`false` 对应 IMAP `\Noselect` 分组）、可选 `noInferiors`（不可创建子文件夹）、`systemProtected`（如 Gmail `[Gmail]` 命名空间等受保护系统分组）、`virtualSummary`（`\All` / `\Flagged` / `\Important` 等虚拟汇总目录，不显示目录未读数且不计入父目录与账号总未读数）、`allMail`（是否具备 `\All` / `\AllMail` 属性）、`serverArchiveTarget`（是否为该账号当前解析出的服务器归档目标文件夹：优先可选远端 `role = 'archive'`，否则在服务商兼容层声明 `uses_all_mail_for_archive()` 如 Gmail 时回退至可选远端 `\All` 目录）、`onDemandSync`（`\Flagged` / `\Important` 等纯镜像目录，跳过后台自动轮询并在直接打开时按需同步）、`roleOverridden`（是否由用户手动指定特殊文件夹角色）、`pinnedPosition` / `pinnedAlias`（侧栏置顶顺序与可选显示简称）、`hidden`（是否在默认侧栏树中隐藏）、`syncPaused`（用户是否暂停该远端目录的后台自动同步，改为点开时按需同步）、`keepOffline`（用户是否要求离线保存该远端目录；仅本机设置，不做 E2EE 同步）、`sortOrder`（同级本地自定义排序）、`countsKnown` 与未读 / 总数；countsKnown=false 时计数未知 |
| `folders_create`，`{ accountId, name, parentId? }` | `Folder`：在本地容器或远端账号（IMAP / Exchange EWS / Microsoft Graph）下新建文件夹，可选嵌套在 `parentId` 下；本地文件夹离线即时完成，IMAP 走 RFC 3501 modified UTF-7 `CREATE`（遇 `INBOX.` 个人前缀按需回退）并尽力 `SUBSCRIBE`，EWS 走 `CreateFolder`（`IPF.Note`），Microsoft Graph 走 `POST /me/mailFolders`（或 `/childFolders`）并初始化 `folder_seq`。POP3、`noInferiors` 或受保护命名空间返回 `unsupported`，重名返回 `folderAlreadyExists`，非法名称或含分隔符返回 `validation`（`folder.name` / `folder.delimiter`） |
| `folders_rename`，`{ folderId, name }` | `Folder`：就地重命名用户创建的本机或远端（IMAP / EWS / Microsoft Graph）文件夹，保留 `folders.id`、正文缓存、同步游标、标签、翻译、摘要与待写回记录，并同步改写子树的 IMAP `remote_name` 前缀（Graph 走 `PATCH /me/mailFolders/{id}`）；系统角色文件夹、`INBOX` 与受保护命名空间返回 `unsupported`，重名返回 `folderAlreadyExists` |
| `folders_delete`，`{ folderId, strategy }` | `FolderDeletion { folderId, deletedFolderIds, movedMessages, trashFolderId }`：按 `strategy`（`moveToTrash` / `permanent`）删除用户创建的本机或远端（IMAP / EWS / Microsoft Graph）文件夹子树（最深子目录优先）。`moveToTrash` 下标准 IMAP 会经 `UID SEARCH ALL` 将全量服务器邮件（含超过 30 天未缓存的历史邮件）移入 `Trash` 后再 `DELETE`，Graph 会先将子树全部服务器邮件按 20 条分批 `$batch` `POST /me/messages/{id}/move` 移入 `deleteditems` 再执行 `DELETE /me/mailFolders/{id}`，Gmail 则按兼容层仅删除标签而不误删“所有邮件”；系统角色文件夹、受保护命名空间或存在正在执行的写回任务时拒绝 |
| `folders_empty`，`{ folderId }` | `FolderEmptyOutcome { folderId, deletedCount }`：永久清空本机废纸篓（含本机容器与 POP3 本机废纸篓）或远端（IMAP / EWS / Microsoft Graph）废纸篓 / 垃圾邮件文件夹，并回收本机正文 blob 与搜索索引。IMAP 要求服务器声明 `UIDPLUS`（经 `UID SEARCH ALL` 分批 `UID STORE +FLAGS.SILENT (\Deleted)` + `UID EXPUNGE`，绝不使用裸 `EXPUNGE` 或 `CLOSE`），EWS 走 `EmptyFolder`（`HardDelete`，保留 `ews_items` 映射避免重用本地 UID），Graph 走分页枚举 + 20 条分批 `/$batch` `DELETE /me/messages/{id}`（含 `429`/`503` 重试与逐条回退，清空 `graph_folder_cursors` 游标并保留 `graph_items`）；非废纸篓 / 垃圾邮件文件夹或无 `UIDPLUS` 返回 `unsupported` |
| `folders_role_overrides_get`，`{ accountId }` | `AccountFolderRoles { accountId, roles: FolderRoleEntry[] }`：读取该账号 5 个可手动映射角色（`archive` / `sent` / `drafts` / `junk` / `trash`）的当前生效、自动识别与手动覆盖文件夹 ID；POP3 与本机容器返回 `unsupported` |
| `folders_role_overrides_set`，`{ accountId, role, folderId? }` | `AccountFolderRoles`：离线保存或清除（`folderId = null`）指定特殊角色的文件夹映射，在同一事务内按 `detected_role` 与覆盖表重算 `folders.role`（覆盖时将原自动识别持有者降级为 `other`）并刷新未读角标；拒绝 `inbox`/`other`、不可选文件夹、收件箱、虚拟镜像目录与非远端文件夹（`unsupported`） |
| `folders_preferences_set`，`{ folderId, pinned?, pinnedAlias?, hidden?, syncPaused?, keepOffline? }` | `Folder`：离线更新单个文件夹的侧栏偏好（置顶 / 取消置顶并压缩序号、置顶简称 1–120 字或空串清空、隐藏 / 显示、暂停 / 恢复后台同步、开启 / 关闭离线保存）。拒绝置顶 `\Noselect` 容器、拒绝隐藏或暂停 `inbox`（及包含 `inbox` 的祖先）、拒绝暂停本地 / POP3 / 虚拟镜像目录、拒绝为本地 / POP3 / 虚拟镜像 / 不可选目录开启离线保存（`unsupported`）；`keepOffline` 仅接受 `origin = 'remote'` 且后端支持按需正文（IMAP / EWS / Microsoft Graph）的可选文件夹。恢复后台同步时立即唤醒该账号同步 worker；`keepOffline` / `syncPaused` 变化会通知该账号的离线下载队列。关闭 `keepOffline` 只停止后续下载，不删除已下载正文 |
| `folders_offline_status`，`{}` | `FolderOfflineStatus[]`：当前保留离线状态或持有已固定离线正文的文件夹进度快照，含 `folderId`、`accountId`、`keepOffline`、可选 `windowOnly`（仅因全局离线时间窗口参与且未显式开启单夹离线时为 `true`）、`phase`（`idle` / `downloading` / `paused` / `complete`）、可选 `pauseReason`（`syncPaused` / `network` / `authentication` / `providerPolicy` / `protocol` / `storage`）、`done`、`total`、`failed`、`bytes`、`estimatedBytes`、`fetchPositions`、`networkRequests`、`unknownSizeRequests` 与 `failureReasons[{ code, count }]`；完整实时更新经 `mailx://offline-download` 推送同一形状的 `OfflineDownload { accountId, folders, cachedEmailIds? }`（`cachedEmailIds` 为本批新缓存/固定的邮件 ID） |
| `folders_offline_estimate`，`{ folderId }` | `FolderOfflineEstimate { folderId, accountId, keepOffline, total, ready, pending, failed, estimatedBytes, fetchPositions, networkRequests, unknownSizeRequests, failureReasons?, diskFreeBytes, historyComplete }`：位置数按保留要求计算。显式离线时未固定的完整缓存仍为待办。`fetchPositions` 计需联网的位置，`networkRequests` 计合并后的完整请求，`unknownSizeRequests` 计其中未知大小的请求，`estimatedBytes` 仅计已知字节。无法补取的位置单列失败原因。另返回磁盘剩余空间与 `folder_sync_cursors` 的历史回填完成状态；不回填历史，不支持按需正文的文件夹返回 `unsupported` |
| `folders_offline_download`，`{ folderId }` | `FolderOfflineEstimate`：把该文件夹当前已知且未离线的邮件排进同一离线队列（一次性动作，不改变 `keepOffline`），立即返回估算；进度经 `mailx://offline-download` 推送 |
| `folders_offline_retry`，`{ accountId }` | `FolderOfflineStatus[]`：立即唤醒该账号暂停或空闲中的离线下载队列，重置退避计数并清空会话级单邮件隔离记录后重新扫描；进度经 `mailx://offline-download` 推送 |
| `folders_offline_clear`，`{ folderId }` | `Folder`：仅用户显式调用。清除该远端文件夹中所有已缓存正文（含 `pinned` 与 `cache` 中存在正文行、`body_state = 'ready'` 或 `offline_failure` 的记录），删除正文与附件索引行、`body_state` 恢复 `missing`、`body_retention` 恢复 `cache`、`offline_failure` 置空、原 blob 哈希写入 `blob_retirements` 交由退役回收路径释放磁盘空间，并关闭该文件夹 `keepOffline`；不改动仅有信头的 `missing` 行或 `authoritative` 内容 |
| `folders_offline_clear_all`，`{}` | `OfflineStorageSummary { totalBytes, totalMessages, folders }`：仅用户显式调用。先将 `mail.offlineWindow` 重置为 `off` 并广播设置更新，再将活跃的单账号 `offline_window` 覆盖（`days7`–`all`）重置回 `null`（保留显式 `off`），清除所有远端文件夹中已缓存的 `pinned` 与 `cache` 正文（跳过无正文的 `missing` 行与 `authoritative` 本地 / POP3 行）并关闭全部文件夹的 `keepOffline`，返回清除后的存储摘要 |
| `folders_offline_storage`，`{}` | `OfflineStorageSummary { totalBytes, totalMessages, folders: FolderOfflineStorage[] }`：设置页离线存储区块读取远端文件夹中全部已缓存正文（`pinned` + `cache`，不含 `authoritative`）的总占用与按文件夹占用。`totalBytes` 按原文摘要去重，每个文件夹的 `bytes` 按引用统计，清缓存返回的是剩余引用的统计，文件可能仍被本地副本等使用或等待回收。`FolderOfflineStorage` 含 `folderId`、`accountId`、`folderName`、`accountName`、`keepOffline`、`bytes`、`messages` |
| `MailSettings.syncInterval` | `SyncInterval`：`seconds30` \| `minute1`（默认）\| `minutes3` \| `minutes5` \| `minutes15` \| `manual`。控制各账号默认收信频率（账号级 `Account.syncInterval` 非空时覆盖全局值）。`manual` 停止后台自动定时同步与推送监听，仅响应显式刷新、点选目录或发信后跟进；POP3 在非 `manual` 模式下对自动轮询施加 60 秒下限 |
| `MailSettings.offlineWindow` | `OfflineWindow`：`off`（默认，仅打开时加载）\| `days7` \| `days30` \| `days90` \| `year1` \| `all`。全局默认离线下载范围（单个支持按需正文的远端账号可通过 `Account.offlineWindow` 非空覆盖）；替代旧字段 `prefetchInboxBodies`（加载旧配置时若缺失 `offlineWindow` 且旧字段为 `true`，自动迁移为 `days30` 并清理旧字段）。跨设备 E2EE 同步由默认关闭的 `E2eeSyncCategories.offlineCache` 控制（独立记录 `pref_offline` 与 `account_offline`）。`FolderOfflineStatus` 新增可选 `windowOnly`（仅因离线时间窗口参与且未显式开启单夹离线时为 `true`，仅在 `pending > 0` 时出现），`OfflineDownload` 新增可选 `cachedEmailIds`（本批新缓存/固定的邮件 ID） |
| `MailSettings.archiveMode` / `accountArchiveModes` | `archiveMode`: `ArchiveMode`（`local` 默认 \| `server`）；`accountArchiveModes`: `Record<string, ArchiveMode>`（按账号 UUID 覆盖全局策略，删除账号时自动清理）。两者写入 `settings.json`（不新增数据库迁移）并纳入 E2EE `PREF_MAIL` 跨设备同步，保存后经 `MailxCore::set_archive_policy` 实时生效，旧版升级默认保持 `local` 不静默移动服务器邮件 |
| `folders_export_mbox`，`{ folderId, jobId? }` | `FolderExportOutcome { status: "saved" \| "ready" \| "cancelled", filename, totalCount, exportedCount, skippedCount, bytesWritten, failureReasons? }`：仅主窗口可调用，不向 MCP / 内置 AI 开放。支持本地与远端可选非虚拟镜像文件夹（IMAP / EWS / Microsoft Graph / POP3）：缺正文或局部正文（`is_partial = 1`）先经 `BodyManager` 完整补齐（复用 `BodyFlights`、`BODY.PEEK[]`，不改已读/星标）；进度经 `mailx://folder-transfer`（`FolderTransferProgress`）推送。桌面端先弹出系统保存对话框再流式写入同目录 `.part` 临时文件并在完成后原子重命名，取消或出错自动删除临时文件；自托管 Web 端返回 `ready` 后直接通过 `GET /api/v1/folders/{id}/export` 流式下载到浏览器。永久失败（`tooLarge` / `corrupt` / `stale`）单封跳过并写入 `failureReasons`；瞬时失败中止并返回错误 |
| `folders_backup_to_local`，`{ folderId, jobId? }` | `FolderBackupOutcome { status: "complete" \| "cancelled", targetFolder, totalCount, backedUpCount, skippedCount, failureReasons? }`：仅主窗口可调用，不向 MCP / 内置 AI 开放。在本地容器顶层新建同名文件夹（同级重名按 ` (2)`、` (3)`… 自动编号），先补齐远端缺失 / 局部正文，再按每批 50 封事务复制为 `local_only` + `authoritative` 并复用同一 `raw_sha256`，原邮件保持不动；取消前未提交任何批次时不会留下空文件夹，已有批次提交后取消则保留已完成部分并返回 `targetFolder` |
| `folders_transfer_cancel`，`{ jobId }` | `boolean`：请求取消指定 UUID 的文件夹导出或备份任务（支持在任务登记前提前写入有界取消标记） |
| `folders_pinned_reorder`，`{ folderIds }` | 无数据：按槽位保序重排 `folderIds` 中的置顶目录，未出现在参数中的置顶目录（如当前邮箱分组之外的账号）保持原槽位不变 |
| `folders_reorder`，`{ accountId, parentId?, folderIds }` | 无数据：仅在本地重排同一父目录下的兄弟文件夹显示顺序（不修改服务器目录路径，隐藏兄弟保留原相对槽位）；跨父级或重复 ID 返回 `validation` |
| `folders_order_reset`，`{ accountId, parentId? }` | 无数据：清除该账号（或指定 `parentId` 下）的本地自定义排序，恢复默认角色与名称排序并清理稀疏偏好行 |
| `folders_create_local`，`{ name, parentId? }` | `Folder`：在本机容器中新建文件夹，首次调用会创建容器（不写凭证、连接或路由）。`parentId` 须为同容器内可选的本机文件夹；同父级重名（不区分大小写）、空名或名称过长返回 `validation`，父级不存在返回 `notFound` |
| `folders_rename_local`，`{ folderId, name }` | `Folder`：重命名用户创建的本机文件夹；结构性「已删除」返回 `unsupported`，名称规则与新建相同 |
| `folders_delete_local`，`{ folderId }` | `LocalFolderDeletion`：删除本机文件夹及其子文件夹，邮件在同一事务内移入本机「已删除」，保持 `messages.id` 不变并从目标 `folder_seq` 重铸 `uid`；只有清空「已删除」才永久删除。结构性「已删除」、没有可用「已删除」或对远端文件夹调用时返回 `unsupported`；删除或移动已在进行时返回 `alreadyDeleting` / `alreadyMoving` |
| `local_import`，`{ folderId }` | `LocalImportReport \| null`：打开原生文件选择器，把 `.eml` / mbox 文件导入本机文件夹；取消返回 `null`。批次记录导入 / 重复 / 失败数量，可用 `local_import_undo` 整体撤销；单个文件内解析失败不阻塞整批 |
| `local_import_undo`，`{ batchId }` | `number`：删除该批次导入的邮件，并把不再被引用的正文哈希写入 `blob_retirements`；重复撤销返回 `validation` |
| `local_export_message`，`{ emailId }` | `"saved" \| "cancelled"`：把完整原文写入用户选择的 `.eml`；正文未完整缓存时返回 `bodyNotCached` |
| `local_export_folder`，`{ folderId }` | `"saved" \| "cancelled"`：把本机文件夹中正文完整的邮件按 mboxrd 写入用户选择的文件，`From ` / `>From ` 行无损往返 |
| `refreshSync(accountId)` | `sync_refresh`，`{ accountId }` | 无数据；让该账号的同步 worker 立即开始下一轮完整同步，跳过等待或退避（含认证冷却期）。账号不存在返回 `notFound`；处于 `providerPolicy`、`authentication` 或 refresh token 仍可用的 `signInRequired` 停止态时，由人工点击显式重启新世代尝试恢复（`authentication` 仅单次尝试，不并发拉起推送监听）；凭证缺失 / 不受信任、证书被拒等需改设置的停止态不会被唤醒，也不报错。重复请求合并为一次 |
| `focusSyncFolder(folderId)` | `sync_focus_folder`，`{ folderId: string \| null }` | `boolean`；向同步调度器报告主窗口当前选中的远端可选文件夹（切回全部收件箱 / 本地视图时传 `null`），供快速轮次附带检查并在切换文件夹时按需点检一次（触发点检返回 `true`，传 `null`、非可选远端目录或处于冷却节流窗口内时返回 `false`） |
| `notifyNetworkOnline()` | `sync_network_online`，无参数 | 无数据；通知宿主网络已恢复（由核心做 3 秒节流），打破瞬时退避唤醒同步 worker 并促使处于 `reconnecting` 状态的推送监听立即重连；不解除硬失败阻塞，也不为 `manual` 账号自动拉取 |
| `sync_states`，无参数 | `AccountSyncState[]`：每个账号的 `phase`（`syncing` / `idle` / `failed`）、`lastSyncedAt`、`failure`、来源 / 运行版本和每目录状态 |

状态变化通过定向到 main 窗口的 `mailx://sync-state` 事件推送，载荷仍是单个 `AccountSyncState`，`sync_states` 返回同形状快照：

- `mailboxSourceId`：当前邮箱来源；`generation`：本进程内账号 worker 重启版本；`sequence`：本代任务内递增的状态版本。前端按当前账号来源及版本拒绝旧快照，包括初始查询与事件的竞态。
- `folderRevision`：成功提交目录列表后的版本；`folders` 为当前可选目录的状态快照。
- 每个 `FolderSyncState` 包含 `folderId`、`phase`（waiting / syncing / idle / failed）、`lastSyncedAt`、`failure` 和 `dataRevision`。只有可见数据实际变化（新增、恢复、删除或标志变化的邮件，目录计数，代际切换与覆盖状态）时才递增版本，未变化的轮次不递增；某步失败前已提交的变化同样会递增版本。前端仅刷新相关查询及目录计数，并把短时间内多个目录的变化合并为一次重载，范围包括目录树、打开的邮件与它的会话（见 `frontend/src/lib/query-client.ts` 的 `MAIL_AFTER_SYNC`）；统一收件箱只响应 inbox，消息内容仍从本地缓存查询。事件不列出受影响的邮件：同步可能替换、删除或重新编号正在阅读的那一封，前端以重读 `emails_get` 是否返回 `notFound` 判断它是否还在。
- 目录状态与数据 coverage 各有职责：同步失败保留已有缓存；`windowCapped` 说明窗口超限；尚未获得有效服务器计数时用 `countsKnown=false` 表示。计数优先来自 STATUS；STATUS 完整成功但目录名无法匹配或计数缺失时，核心可用原始目录名的只读 EXAMINE + 完整 UID SEARCH UNSEEN 取得计数，成功后同样标为已知，失败保留上次计数。
- IMAP 搜索以匹配的 tagged OK 完成却省略 SEARCH 响应时视为无匹配，与显式空 SEARCH 相同；在未读计数路径中可令 `countsKnown=true` 并提交零计数。只有搜索期间出现与当前选择不同的 UIDVALIDITY 时仍按同步失败处理，不能作为删除本地记录或覆盖计数的依据。
- IMAP 的 FLAGS 抓取成功却漏回部分邮件时，核心在同一目录重新核对漏回的 UID，确认已消失才将它从本地目录移除。这项定向核对要求显式的 SEARCH 结果。仍存在的 UID 在较小批次内有限重试。若仍有邮件缺少 FLAGS，保留这些邮件上次已知的状态并继续同步其他邮件；该目录照常视为同步完成，下一轮再核对，同时在 `failure` 中带可重试的 `failure.code = "flagsIncomplete"` 与“部分邮件状态暂未更新”，不因此整轮失败或重连（2925 对只含 UID 与 FLAGS 的 `UID FETCH` 可能整条不回）。
- 账号 `lastSyncedAt` 在整轮同步成功时推进；当收件箱或其他目录成功完成、仅个别非 `INBOX` 目录被服务器以完整 `NO`/`BAD` 拒绝时，该目录在 `FolderSyncState` 中记为 `failed`（`failure.code = "folderUnavailable"`）并在当前目录刷新周期内冷却跳过（`EXAMINE` 被拒时，直到下次 `LIST` 刷新或手动刷新重探），账号整体仍保持 `idle` 并推进 `lastSyncedAt`；`INBOX` 失败、整轮无任何目录成功或其他传输 / 协议错误仍使账号保持 `failed`，不得宣称账号整轮成功。目录状态为运行态，重启后重建；窗口、邮件和最后已知计数仍持久化。

`failure.code = "serverBusy"` 表示服务器在登录时限流或暂时不可用（`willRetry=true`）。同一账号的后台连接共用一段冷却时间，冷却结束后自动重试，`sync_refresh` 会立即解除；AI / MCP 的刷新请求不会。细则见[邮件同步](../architecture/mail-sync.md)。登录途中断线为 `network`，两者都不代表凭证有误。

`failure.willRetry=false`（登录被拒、凭证需重新确认或缺失、服务器不支持所需连接能力）停止账号自动重试，直到配置修改；其中曾成功同步过的账号遇到 `authentication` 时先执行最多 2 次保守间隔重试（30 秒、2 分钟）后才停为 `willRetry=false`，且停后允许用户显式手动同步以单次尝试重启恢复（前后台切换、网络恢复、新增标记与 MCP / AI `accounts_refresh_sync` 均不自动解除停止状态）。`providerPolicy` 同样停止自动同步与标记写回，但在用户处理服务商安全策略后，允许显式手动同步重启对应账号任务；修改连接也可恢复。缓存及待写标记保留，普通单目录的完整命令拒绝仍会在后续轮次重试，不使其他目录停摆。账号修改后启动新 generation，旧来源、旧配置 revision 或旧 generation 的排队写操作和状态通知会被拒绝。事件和查询继续遵循 main 窗口来源与启动 Ready 准入，没有新增写操作或读取凭证接口。

### 桌面登录启动

| MailxClient | Tauri IPC | 返回 |
| --- | --- | --- |
| `getAutostart()` | `autostart_get`，无参数 | `{ enabled: boolean, available: boolean }` |
| `setAutostart(enabled)` | `autostart_set`，`{ enabled: boolean }` | 重新读取后的同形快照 |

仅本地可信 main 可调用，composer / 正文 / MCP 均不可访问；不要求邮件核心 Ready。路径、启动命令、参数由宿主固定，输入拒绝额外字段。操作按进程互斥串行执行，系统注册是事实来源，应用启动和普通设置保存不写系统启动项。开发或隔离运行查询返回 `available=false, enabled=false`，修改返回 `unsupported`。系统读取、写入或读回确认失败使用固定错误 `storageUnavailable`、`field: "autostart"`，不暴露原生错误或路径。

`general.singleKeyShortcuts` 默认 true，控制主窗口的单键邮件快捷键（`j`、`e`、`s` 等）；旧文件缺少或存量值不是布尔值时补 true，保存的 false 保留。带修饰键的快捷键与 Esc 不受影响。这是设置文件扩展，无邮件数据库迁移。

`general.startupView` 为 `now`（默认）或 `inbox`，决定主窗口启动时打开全部收件箱还是「此刻」页面（[此刻页面](../architecture/now-page.md#2-入口)）；旧文件缺少该字段或存量值不是这两个取值时按 `now` 加载，保留其他合法设置；IPC 提交未知取值时整个请求反序列化失败，不落盘。这是设置文件扩展，无邮件数据库迁移。

`general.downloadDirectory`（默认 `null`）与 `general.askDownloadLocation`（默认 `true`）控制附件保存位置：`downloadDirectory` 仅能由主窗口通过宿主原生目录选择器命令 `settings_pick_download_directory` / `settings_clear_download_directory` 修改，常规 `settings_update` 补丁携带的该字段会被核心忽略；首次设定目录时自动将 `askDownloadLocation` 置为 `false`，替换目录保留原偏好，清除目录则恢复 `true`。旧文件缺少或类型非法时独立恢复为默认值。这是设置文件扩展，无邮件数据库迁移。

`general.silentStart` 默认 false，属于已有设置快照与事件协议。关闭自启动后保留该偏好但不生效；手动打开显示窗口。静默仅适用于收到固定登录启动标记、系统启动项启用且后台恢复入口可用的本次启动。平台机制、外部系统限制与路径变化见[桌面生命周期](../architecture/desktop-lifecycle.md#登录自动启动与静默启动)。

### 桌面默认邮件应用（`mailto:`）

| MailxClient | Tauri IPC | 返回 |
| --- | --- | --- |
| `getDefaultMailClient()` | `default_mail_get`，无参数 | `{ isDefault: boolean, available: boolean, opensSystemSettings: boolean }` |
| `setDefaultMailClient()` | `default_mail_set`，无参数 | 同形快照（Windows 侧打开系统默认应用设置页后重读） |

仅本地可信 main 窗口可调用，composer / 正文 / MCP 均不可访问；不要求邮件核心 Ready。输入拒绝额外字段，不接受调用方传入路径或命令。开发构建、浏览器预览和 `MAILX_DATA_DIR` 隔离配置返回 `available=false, isDefault=false`，调用修改返回 `unsupported`。读取或修改失败统一返回受控错误 `storageUnavailable`、`field: "defaultMail"`，不暴露原生错误或本机路径。

外部系统唤起的 `mailto:` URL 在桌面宿主入口（冷启动 argv、单实例二次唤起、macOS `RunEvent::Opened`）统一过滤与限量缓存，并按 RFC 6068 规则（`mailx_core::parse_mailto_url`，与前端 `mailto.ts` 共享测试向量，忽略 `attach` 等危险参数）预填草稿；当 `compose.openMode` 为 `window` 时直接创建草稿并打开独立写信窗口而不拉起后台主窗口，当 `compose.openMode` 为 `floating` 或 `inline` 时派发至主窗口内打开；发件账号仅从可发信账号（`Account::can_send()`）中按默认账号 / 最近发信 / 首个可发信顺序解析；无可用发信账号或链接非法时回退唤醒主窗口并提示用户。

### 应用偏好设置

| MailxClient 方法 | Tauri 命令与参数 | 核心组件 | 成功结果 |
| --- | --- | --- | --- |
| `getSettings()` | `settings_get`，无参数 | `SettingsStore::get` | `SettingsSnapshot` |
| `updateSettings(settings)` | `settings_update`，`{ request: SettingsPatch }` | `SettingsStore::patch` | `SettingsSnapshot` |
| `onSettingsChanged(listener)` | `mailx://settings-changed`，`{ revision }` | 桌面宿主在保存成功后广播 | `Promise<取消监听函数>`；Promise 完成表示监听已注册 |

偏好只需要数据目录，由宿主单独打开并复用 `SettingsStore`，不受 Ready 检查影响；核心启动失败时语言、外观仍可读取和修改。打开失败（目录不可用等）不缓存，下次调用重试。`settings_get` 和设置变更事件对本地可信 main 与合法 `composer-<uuid>` 窗口开放，`settings_update` 仍只允许 main；邮件正文 iframe 和其他窗口无权访问。

`AppSettings` 另含 `translation`（见“邮件翻译”）。`AppSettings` 包含 `general`、`mail`、`appearance`、`security`、`layout`、`notifications`（见文末“新邮件通知”）、`badge`（见文末“应用图标未读角标”）、`compose` 与 `now`（见下一段）。`mail.markVerificationMailReadAfterCopy` 为布尔值，默认 false，旧文件缺少或手工编辑为非布尔值时回到 false，IPC 非布尔值拒绝；由“设置 → 邮件 → 增强”修改，开启后仅在专用验证码复制成功时将未读邮件标为已读（见“验证码识别与复制”）。`mail.trashVerificationMailAfterCopy` 为布尔值，默认 false，旧文件缺少 `mail` 时补默认值；由“设置 → 邮件 → 增强”修改，开启后仅在专用验证码复制成功时安排可撤销的移到 Trash，不授权永久删除（见“验证码识别与复制”）。`mail.autoMarkAsRead` 为布尔值，默认 true，旧文件缺少或手工编辑为非布尔值时回到 true；`mail.autoMarkAsReadDelaySeconds` 为无符号整数，仅允许 `0 | 1 | 2 | 3 | 5`（默认 `0`，即立即标为已读），旧文件缺少、非无符号整数或不在允许集合时回到 `0`，IPC 提交非法值返回 `validation`（`field` 为 `mail.autoMarkAsReadDelaySeconds`）；两者由“设置 → 邮件 → 收信 → 阅读”中的同一下拉项统一配置（选“从不”写入 `autoMarkAsRead: false`，选具体秒数写入 `autoMarkAsRead: true` 与对应秒数）。`mail.markReadOnArchiveOrDelete` 为布尔值，默认 false，旧文件缺少或手工编辑为非布尔值时回到 false；由“设置 → 邮件 → 收信 → 阅读”修改，开启后用户在界面上归档收件箱邮件或将未读邮件移入已删除时，在同一事务内顺带将其标为已读（不作用于 MCP 归档或需要二次确认的永久删除）。`mail.subjectChangeThreading`（`keep` / `split`，默认 `keep`）决定回复修改主题后继续归入原对话还是拆分为新对话；非法值提交返回 `validation`（`field` 为 `mail.subjectChangeThreading`），变更、加密同步应用或备份导入后自动唤醒后台分批重算。`compose.defaultAccountId`（字符串，空表示未设置）是统一收件箱等无账号上下文时新建邮件的默认发件账号，设置存储没有数据库，不校验该账号是否存在，草稿创建时再解析（空值或账号不存在时用上次发信的账号，即 `outbox` 中最新一条非 `canceled` 队列项的账号；从未发信则退回核心原始顺序的第一个账号，即创建时间与 id 顺序；显示排序不参与此选择）；`compose.undoSendSeconds` 只能取 0 / 5 / 10 / 20 / 30 / 60（默认 0，立即发送），其他值提交返回 `validation`，`field` 为 `compose.undoSendSeconds`，手工编辑文件中的非法值加载时回到 0，旧文件缺少该节时补默认值。`compose.openMode`（`ComposeOpenMode`）为 `window`（新窗口，桌面端默认）、`floating`（应用内非模态悬浮小窗，自托管 Web 端默认并将存储中的 `window` 运行时映射为 `floating`）或 `inline`（阅读区内嵌），设计见[写信与发送 17.7](../architecture/sending.md#177-写信打开方式)；其他值提交返回 `validation`，`field` 为 `compose.openMode`，手工编辑文件中的非法值加载时回到 `window`，旧文件缺少该字段时按 `window` 处理。`compose` 节按整节替换，提交时须带上 `openMode`，省略即回到 `window`。`compose.collapseHeader`（布尔值，默认 true）控制写信时光标进入正文后是否把发件人、收件人、抄送和密送行收成一行摘要行（见[写信与发送 17.2](../architecture/sending.md#172-信头布局)），关闭后这些行始终保持展开；旧文件缺少该项时按 true 处理，手工编辑为非布尔值时回到 true。`compose.signatureDivider`（布尔值，默认 true）控制创建草稿或切换签名时是否在非空可视化签名上方（签名块内部）自动前置浅蓝短分隔线（`<hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px">`，开头已有分隔线时不重复添加；源码签名不受影响）；旧文件缺少该项时按 true 处理，手工编辑为非布尔值时回到 true。`layout.navWidth` 是左侧导航栏宽度（CSS 像素，默认 256，范围 220–420）；越界提交返回 `validation`，`field` 为 `layout.navWidth`，手工编辑文件中的越界值加载时钳制到范围内，旧文件缺少该节时补默认值。前端在拖动或键盘调整结束后才保存，不随每个像素写盘。`layout.navCollapsed`（默认 false）记录侧栏是否收成图标栏，下次启动恢复；窄窗口自动收成图标栏不修改该值。`layout.listWidth` 是邮件列表（阅读区左侧）的宽度，同样是 CSS 像素，默认 420，范围 300–2000，越界提交返回 `validation`，`field` 为 `layout.listWidth`，手工编辑的越界值加载时钳制，旧文件缺该项时补默认值；它只在启动时作为列表的初始宽度使用，窗口过窄时列表与阅读区按比例缩小。前端的 `layout` 更新只提交变化的字段；`LayoutSettingsPatch` 的每个字段均可选，核心在设置锁内逐字段与当前值合并，因此侧栏宽度、列表宽度与账号显示顺序在不同窗口先后保存也不会相互覆盖。`layout.readerCollapsed`（默认 false）记录阅读区是否折叠，下次启动恢复，旧文件缺该项时按展开处理。宽度与折叠类布局变化由前端抖动写入（停止 500ms 后一次提交），账号顺序在放下时提交一次，核心不需要为此提供额外接口。`security.remoteImages` 为 `ask | automatic | never`，默认 ask；`security.senderAvatars` 默认 true，开启时允许 `getAvatar` 访问 Gravatar 与域名图标服务（见文末）；旧文件缺少该节或该字段，或手工编辑为非布尔值时自动补默认值 true。`appearance` 包含 `theme`（`system` / `light` / `dark`）、`accentColor`（空字符串或 `#rrggbb`）、`interfaceFont` 与 `mailFont`（均为空字符串或逗号分隔的字体名；后者只用于邮件正文文档的基础字体，由桌面宿主在生成正文文档时读取，邮件自带样式优先）和 `mailTheme`（`follow` / `light`，默认 `follow`。应用为深色时，桌面阅读器保留已有深底浅字的邮件原色，其余正文反色显示，图片保持原色。`light` 使用白色阅读画布和原始邮件配色）和 `interfaceFontSize`（界面根字号，CSS 像素整数，默认 `16`，范围 `14`–`20`）与 `mailFontSize`（邮件正文基础字号，CSS 像素整数，默认 `14`，范围 `12`–`20`；越界提交分别返回 `validation` 且 `field` 为 `appearance.interfaceFontSize` / `appearance.mailFontSize`，手工编辑文件中的越界整数加载时钳制到范围内、非非负整数回退各自默认值，旧文件的 `fontSize` 预设加载时自动迁移为对应历史像素值 `small` → `15` / `13`、`default` → `16` / `14`、`large` → `17` / `16`），以及 `listDensity`（`compact` / `default` / `comfortable`，默认 `default`：邮件、草稿与发件箱列表的行间距与行内留白密度；旧文件缺少该项时取默认值），以及 `listDividers`（布尔值，默认 `false`：是否在邮件、草稿与发件箱列表相邻行之间显示分割线；旧文件缺少该项或手工编辑为非布尔值时取 `false`），以及 `previewLines`（`none` / `one` / `two` / `three`，默认 `one`：邮件列表每行显示的正文预览行数，`none` 不显示预览，其余取值始终按行数预留固定高度（每行 1rem），没有预览的邮件也留出同样的空白，使列表每行等高；旧文件缺少该项时取默认值），以及 `mailboxLabel`（`name` / `bar` / `icon`，默认 `name`：跨账号视图里邮件、草稿与发件箱行用带竖向色条的账号名称、行首色条还是头像上的小徽标标出所属邮箱；旧文件缺少该项时取默认值）、`tagIndicator`（`dotAndName` / `dotOnly` / `hidden`，默认 `dotAndName`：控制邮件列表行上标签的显示形式——圆点加名称、仅最多 4 颗圆点加 `+N`、或列表隐藏而仅阅读区展示；非法值提交返回 `validation`，`field` 为 `appearance.tagIndicator`，手工编辑文件中的非法值加载时回到默认，旧文件缺少该项时取默认值）和 `conversationMode`（`readerOnly` / `listAndReader` / `off`，默认 `listAndReader`：控制对话视图仅在阅读区生效、同时在列表与阅读区生效，或完全关闭；非法值提交返回 `validation`，`field` 为 `appearance.conversationMode`，手工编辑的文件里无效值加载时回到默认，旧文件缺少该项时取默认值）和 `threadOrder`（`oldestFirst` / `newestFirst`，默认 `oldestFirst`：对话视图里最新一封显示在下方还是上方，只影响界面排列，核心会话查询仍按接收时间升序返回；非法值提交返回 `validation`，`field` 为 `appearance.threadOrder`，手工编辑的文件里无效值加载时回到默认，旧文件缺少该项时取默认值）、`threadExpand`（`all` / `unreadAndLatest`，默认 `all`：打开对话时默认全部展开短会话或仅展开未读与最新/当前点选邮件；非法值提交返回 `validation`，`field` 为 `appearance.threadExpand`，手工编辑的文件里无效值加载时回到默认，旧文件缺少该项时取默认值）、`collapseLongThreads`（布尔值，默认 `true`：超过 16 封的长对话中是否将连续的旧邮件折叠为一行展开按钮；关闭后全部平铺列出，仍受同时展开 16 封卡片上限保护；旧文件缺少该项或手工编辑为非布尔值时回到 `true`）、`foldQuotedReplies`（`QuoteFoldMode`：`always` / `conversationOnly` / `never`，默认 `always`：阅读收到的回复邮件时将末尾引用的历史原文收起为“显示引用内容”折叠按钮——支持始终折叠、仅对话视图折叠或从不折叠；展开显示不影响正文缓存、全文搜索、草稿或译文/L1 引用边界识别；旧版布尔配置 `true` / `false` 自动兼容映射为 `always` / `never`，非法值提交返回 `validation` 且 `field` 为 `appearance.foldQuotedReplies`，旧文件缺少该项或手工编辑为非法值时回到 `always`）以及 `attachmentPosition`（`bottom` / `top`，默认 `bottom`：阅读区附件列表显示在正文下方或正文上方，选 `top` 时同步隐藏信头中的重复附件按钮；非法值提交返回 `validation`，`field` 为 `appearance.attachmentPosition`，手工编辑的文件里无效值加载时回到默认，旧文件缺少该项时取默认值）。纯文本正文由核心转义后生成 HTML，识别 http(s) 链接并把 `>` 引用渲染为嵌套引用块，与 HTML 正文走同一净化与隔离路径。空字符串表示内置默认值；字体列表按用户顺序回退，前端末尾补 `sans-serif`。更新在核心锁内合并，`layout` 按提交的字段更新，其他设置节按提交的整节替换；返回完整规范形式：颜色转小写，字体名去首尾空白和成对引号并丢弃空项。非法字体字符、超过 16 个字体或单个超过 64 个字符返回 `validation`，`field` 为 `appearance.accentColor` / `appearance.interfaceFont` / `appearance.mailFont`。

邮箱分组存于本机设置的 `profiles` 节。补丁可以更新分组列表、当前分组，或同时更新两者。`activeProfileId: null` 表示“全部账号”。每个分组记录 `id`、`name`、`color`、`accountIds` 和可空的 `defaultSenderAccountId`。可选补丁字段 `shortcutSlots` 按数字 1–6 保存分组 ID，对应 macOS 的 ⌘1–6 和 Windows / Linux 的 Ctrl+1–6。每个分组最多占一位，已释放的位置保留为 `null`，重排不改变绑定。旧设置首次读取时按已保存顺序为头六个分组分配快捷键。删除分组只修改偏好。当前分组由主窗口用于构造显式查询和批量操作范围，MCP 授权独立生效。

开启[加密偏好同步](../architecture/e2ee-sync.md)后，分组定义与快捷键会跨设备同步，账号引用会映射到本机邮箱。切换分组只改变本机的 `activeProfileId`。从 `.mailxbak` 导入分组时，恢复备份中仍有效的选择，否则回到“全部账号”。

`now`（`NowSettings`，设计见[「此刻」页面 4.3](../architecture/now-page.md#43-模块与排布)）记录「此刻」页的模块偏好：`arrangement`（`auto` 默认 / `fixed`，序列化为 camelCase）、`order`（固定顺序的模块 id 数组，空表示默认顺序）、`hidden`（永久隐藏的模块 id 数组）。模块 id 由界面定义，核心不认识具体模块：保存时丢弃格式不对的项（小写字母开头的 ASCII 字母串，最长 32 字符），去重并保持顺序，每个数组最多 32 项，**不认识但格式正确的 id 保留**，使降级后再升级不丢设置，不返回 `validation`。旧文件缺少该节时补默认值；手工编辑的文件里类型错误的字段单独回到默认值（与 `badge` 相同）。该节随 `settings_update` 的 `now` 整节替换，由“设置 → 外观 → 此刻”修改，页面上的“不再显示”也写入 `hidden`；“今天先不看”只存在本机 `localStorage`（`mailx.now.snoozed`），不进入设置文件。

`appearance.windowTranslucency` 是布尔值，默认及旧配置缺省或手工编辑为非法类型时回退为 `true`。仅 macOS 桌面端显示此开关，控制窗口模式下的毛玻璃效果，主窗口和独立写信窗口共用该偏好；进入全屏时前端会自动切换为不透明画布，不修改已保存的偏好。

`appearance.groupByDate` 是布尔值，默认 `true`。`appearance.weekStartsOn` 是 `WeekStartsOn`，取 `monday`（默认）、`tuesday`、`wednesday`、`thursday`、`friday`、`saturday` 或 `sunday`。`appearance.sidebarMotion` 是 `SidebarMotion`，取 `full`（全部，默认：悬停动态图标与追光 + 滑动选中）、`selection`（仅滑动选中）或 `off`（关闭，仍保留文件夹与侧边栏展开/收起过渡）；非法值提交返回 `validation`，`field` 为 `appearance.sidebarMotion`，手工编辑文件中的非法值加载时回到 `full`。`appearance.sidebarFolderStyle` 是 `SidebarFolderStyle`，取 `standard`（默认：引导线与行尾箭头）或 `compact`（无引导线、紧凑缩进、箭头在图标左侧）；非法值提交返回 `validation`，`field` 为 `appearance.sidebarFolderStyle`，手工编辑文件中的非法值加载时回到 `standard`。旧设置文件缺少这些字段时分别补默认值，外观设置提交时随 `appearance` 整节保存。日期分组字段仅用于前端展示，邮件查询及游标继续按原顺序分页。日期边界与显示规则见[界面设计](../architecture/ui-design.md#邮件列表按日期分组)。

`layout.assistantWidth` 是 AI 对话岛的宽度，320–560（默认 380）；越界返回 `validation`，加载时钳制到范围内，旧文件缺少该字段时补默认值。

`layout.readingMode` 取 `split`（分屏视图，默认）或 `single`（单栏视图）。设置文件缺少该字段或其值无效时，加载为 `split`。通过现有 `LayoutSettingsPatch` 提交该字段，非法值返回 `validation`，`field` 为 `layout.readingMode`。`layout.listWidth` 与 `layout.readerCollapsed` 独立保存，用于恢复分屏视图。

`layout.accountOrder` 是账号 id 的有序数组（默认 `[]`），仅控制本机界面的账号显示顺序，不改变核心账号查询顺序、草稿已有发件账号或默认发件规则。账号管理列表、邮件侧栏、命令面板、写信发件账号选择及相关设置列表共用该偏好；其他可信窗口通过现有设置事件读取最新顺序。显示时先按已记录且仍存在的 id 排列，再按原始顺序追加未记录账号；重复、未知或已删除的 id 不产生额外行。空数组及旧文件缺少该字段时沿用原始顺序。提交最多 256 个条目，每项去首尾空白并解析为 UUID，转为规范小写形式，保留首次出现的顺序去重，绝不按 id 排序；非法 UUID、字段类型错误或超限返回 `validation`，`field` 为 `layout.accountOrder`，不落盘。手工编辑文件中的非法列表加载时只将此字段清为 `[]`，保留其他合法设置。设置存储不访问账号数据库，保存时不检查账号是否存在。

`layout.sidebar`（`SidebarSettings`）记录侧边栏及收起态图标栏顶部导航项的分区与排序：`header`（顶部固定，位于「写邮件」下方且不随下方列表滚动）、`main`（主列表）、`more`（收进「更多」）与 `hidden`（隐藏，仍可通过命令面板跳转），四者均默认为 `[]`（表示全部未分配条目按内置默认分区与顺序显示：默认 `header` 为 `now`、`inbox`，`main` 为 `unread`、`starred`、`drafts`、`sent`、`contacts`，`more` 为 `archived`、`junk`、`trash`）；同时向后兼容地扩展下方分组布局与置顶标签状态：`sections`（下方分组顺序，默认 `["pinned", "tags", "mailboxes", "localFolders"]`，保留未知合法 ID 以便跨版本兼容）、`collapsedSections`（已折叠的下方分组 ID 列表，默认 `[]`，用于持久化 `pinned` / `tags` / `mailboxes` 的折叠状态；`localFolders` 沿用本机账号树展开状态）、`hideTagsSection`（布尔值，默认 `false`，关闭后隐藏侧栏「标签」分组）、`pinnedTagIds`（置顶到「已置顶」区的本地标签 UUID 列表，默认 `[]`）以及 `pinnedOrder`（统一「已置顶」区的混合排序键列表，形如 `folder:<id>` 与 `tag:<id>`，默认 `[]`）。条目 id 由界面定义，核心保存时丢弃格式不合法的项（小写字母开头的 ASCII 字母串，最长 32 字符；`pinnedTagIds` 校验为规范小写 UUID；`pinnedOrder` 仅接受 `folder:` / `tag:` 前缀键并去重），按 `header → main → more → hidden` 优先级跨区去重（总计最多 32 项），剥离出现在 `more` / `hidden` 中的 `"inbox"`（确保收件箱始终直接可见），并保留格式正确但当前版本不认识的 id 以便降级后升级不丢失配置；通过 `LayoutSettingsPatch` 逐字段合并，旧文件缺少这些字段时补各自默认值，手工编辑文件中的非法类型仅重置受损字段，不影响其他合法设置。

`general: { language }` 的 `language` 有效值为 `system | zh-CN | en`，通用设置页提供“跟随系统 / 简体中文 / English”。`SettingsPatch` 的各设置节（含 `mail` 与 `translation`）均为可选，未提交的节保留；`layout` 使用 `LayoutSettingsPatch` 在核心锁内逐字段合并，其他提交的节仍整节替换，其局部修改由前端在发送前与最新已提交值合并。

`general.autoUpdate` 是默认 true 的布尔值，控制桌面自动下载及自动包的退出安装；启动和定时检查固定开启。旧文件缺少新字段且有合法 `general.autoCheckUpdates` 时迁移其布尔值，保留原 false；新字段优先，均缺少时为 true，保存只输出 `autoUpdate`。设置保存成功后宿主按 revision 应用策略：关闭时取消自动下载并解除自动包的退出安装，手动下载的同意不受影响；重新开启可恢复已暂停的自动下载。这是设置文件扩展，不涉及邮件数据库迁移。

语言兼容规则区分三种情况：没有设置文件时默认 `system`；已有合法 v1 文件缺少 `general` 或 `general.language` 时补 `zh-CN`，保留升级前的显示语言；文件中的非法语言字段回到 `system`，保留其他合法设置。IPC 提交不支持的语言返回 `validation`、`field: "general.language"`，不落盘也不改变当前设置。这是设置文件扩展，无邮件数据库迁移。

`SettingsSnapshot` 为 `{ settings, stored, recovered, effectiveLocale, revision }`。`effectiveLocale` 只取 `zh-CN | en`，由偏好与宿主启动时读取的系统语言派生，不持久化、不能提交；中文标签（含简繁体和地区变体）映射到 `zh-CN`，英文、其他语言或读取失败使用 `en`，显式语言优先。系统语言的运行期变化在下次重启生效。`stored=false` 表示磁盘上尚无设置文件；`recovered=true` 表示原文件无法使用，已改名为 `settings.json.bak`，下次保存成功后清除。文件格式、损坏处理与前端首帧缓存见[桌面与 Web](../architecture/desktop-web.md#应用偏好)。

`revision` 是当前宿主进程内的设置版本，从 0 开始，在同一把设置锁内随成功保存递增，失败不递增，不写入文件。所有读取、保存响应与事件补读通过前端统一接收入口，拒绝旧版本覆盖；语言在保存成功后应用，失败保留原语言。各可信窗口先等待监听注册，再首次读取；保存成功后宿主发送 `{ revision }` 失效通知，窗口重新读取完整快照，重新聚焦时补读并重试失败的订阅。事件不承载设置值或凭证，也不替代查询事实。

### 桌面应用内更新

更新由 desktop 管理，不访问账号凭据或账号代理；网络、缓存、重试与退出安装规则见[更新器设计](../architecture/updater.md)。下面命令仅允许本地可信 main 调用，使用 `ApiResult`，拒绝未知参数；composer、正文与 MCP 没有更新权限。

| MailxClient 方法 | Tauri 命令与参数 | 成功结果 |
| --- | --- | --- |
| `getUpdateState()` | `updater_get_state`，空对象 | `UpdateSnapshot` |
| `acknowledgeUpdateInstalled(version)` | `updater_acknowledge_installed`，`{ version: string }` | `null`；清除匹配版本的一次性提示标记 `installedUpdateVersion`（保留 `installedUpdate` 供应用内查看当前版本更新说明），重复确认或版本不匹配时无效果 |
| `checkForUpdates()` | `updater_check`，空对象 | 检查后的 `UpdateSnapshot`；自动更新开启时可能已进入 downloading 或 ready |
| `downloadUpdate()` | `updater_download`，空对象 | 启动手动下载或失败重试后的 `UpdateSnapshot` |
| `cancelUpdate()` | `updater_cancel`，空对象 | 取消下载后的 `UpdateSnapshot`；该版本在本次进程中暂停自动下载 |
| `restartToUpdate()` | `updater_restart`，空对象 | 发起优雅退出后的 `UpdateSnapshot`，不表示安装已完成 |
| `onUpdateState(listener)` | `mailx://updater-state` | 取消监听函数；事件携带同形 `UpdateSnapshot` |

`UpdateSnapshot` 平铺包含 `canInstall: boolean`、`installOnQuit: boolean`、可选的 `installedUpdateVersion?: string`、可选的 `installedUpdate?: { version, current, notes, date }` 与状态字段：

- `phase` 为 `idle | checking | available | downloading | ready | failed`。
- available / downloading / ready 携带 `version` 与 `current`、`notes: string | null`、`date: number | null`；date 为 Unix 秒，notes 按不可信文本处理。
- downloading 额外携带 `downloaded: number`、`total: number | null`，未知总量不显示虚假百分比。
- failed 携带 `stage: check | download | install`。check 的 version 为 null，没有目标说明；download / install 保留目标 version 与完整说明，重试调用 `downloadUpdate()` 重新准备更新。
- `canInstall` 反映安装能力：macOS、Windows、AppImage 为 true，deb / rpm 为 false；false 时不展示下载、安装或重启控件，调用下载返回 `unsupported`。
- `installOnQuit` 只在 ready 且当前包已安排退出安装时为 true；自动更新已关闭且包来自自动下载时为 false。前端按此显示“稍后（退出时安装）”或“稍后”，不能只凭 ready 推定安装授权。手动下载包仍保留该次同意。
- `installedUpdateVersion?: string` 是待提示的已安装版本，独立于新一轮更新的 `phase` 和 `version`。主窗口展示后调用 `acknowledgeUpdateInstalled`，成功确认后快照省略该字段。

界面先订阅再查询，拒绝晚于新事件返回的旧初始快照，手动检查响应也不覆盖已经到达的新事件；任何带目标版本的手动结果都可打开详情。自动下载直接进入 downloading，不先推送 available 通知；ready 和上次未完成安装的提示按版本、阶段在本次运行中去重。

后台检查期间收到 `downloadUpdate()` 时保留手动下载意图并显示 checking，检查成功后按手动来源准备目标包，不丢弃点击或被自动策略提前消费；检查失败显示 check 错误。显式下载与正在进行的自动传输重叠时复用该传输，并将同意来源转为手动，后续关闭自动更新不会中止它。

`restartToUpdate()` 在没有就绪包时返回 `validation`，有在途发送时返回 `alreadySending`。成功只是进入现有安全退出协调器，保存失败、取消或超时会取消该轮退出及重启标记，后台隐藏不触发安装。安装尝试未完成且下次仍运行旧版时，宿主恢复 `failed / install`，同一目标不自动重试；跨进程恢复缓存必须先获取新发布清单并重新验签。

#### 自托管 Web 端（只提示，不安装）

`mailx-server` 通过 `/api/v1/rpc/{command}` 提供 `updater_get_state` 和 `updater_check`。与实例设置使用同一会话、CSRF 与来源校验，独立于邮件核心。默认启动约 5 秒后由服务端读取 `latest.json`（GitHub 优先、CNB 回退），随后每小时检查一次。自动检查失败时静默等待下一轮。关闭实例版本检查立即取消在途请求，自动与手动检查均停止，状态为 `idle`。检查规则与网络边界见[更新器设计](../architecture/updater.md)。

| MailxClient 方法 | 服务端 RPC 命令 | 成功结果 |
| --- | --- | --- |
| `getUpdateState()` | `updater_get_state`，空对象 | `UpdateSnapshot`，`canInstall: false`、`installOnQuit: false` |
| `checkForUpdates()` | `updater_check`，空对象 | 手动检查完成后的 `UpdateSnapshot`；关闭检查时返回 `idle` |
| `downloadUpdate()` / `cancelUpdate()` / `restartToUpdate()` / `acknowledgeUpdateInstalled()` | 不实现 | 服务端返回 `unsupported`；Web 端 `canInstall: false` 不会调用 |

- `UpdateSnapshot` 与桌面端同形（camelCase 平铺），但 `canInstall` 恒为 `false`，`phase` 只会是 `idle`、`checking`、`available` 或 `failed`（`stage: check`、`version: null`）；不出现 `downloading`、`ready`、`installedUpdateVersion` 或 `installedUpdate`。`available` 携带 `version`、`current`、`notes: string | null`、`date: number | null`。手动检查失败只向调用方返回 `failed / check`，全局快照保留已公告的 `available`；已有 `available` 时重新检查不会把全局状态改成 `checking`。
- `onUpdateState(listener)` 在 Web 端不接收服务端推送：客户端在启动读取、窗口聚焦、页面重新可见及每 5 分钟拉取 `updater_get_state`，仅在快照变化时通知（快照仍为 `checking` 时约 3 秒后补拉一次）；手动检查先发出本地的 `checking` 快照，再直接使用 `updater_check` 的返回值，期间暂停后台轮询。
- 浏览器端不直接访问 GitHub 或 CNB；不自动下载、不自动安装；发现新版本时不弹自动 toast、不自动打开弹窗，只显示标题栏更新图标，并在「设置 → 关于」显示只读状态与手动「检查更新」。

### 自托管 Web 实例管理

已登录的 Web 主人通过 `POST /api/v1/rpc/{command}` 管理实例，提交当前会话的 `X-CSRF-Token` 并接受来源检查。管理接口独立于邮箱启动状态。返回值使用标准 `{ok, requestId, data}` 或带 `error` 的错误响应。

| 命令 | 参数 | 结果 |
| --- | --- | --- |
| `instance_get_settings` | `{}` | 当前修订号、版本检查开关、运行版本、启动状态、主密钥来源标记、正文源及网络和远程访问策略 |
| `instance_update_settings` | `{revision, updateCheckEnabled}` | 保存后的设置快照。版本不匹配返回 HTTP 409 和 `revision_conflict`，参数不合法返回 400 |
| `instance_update_network` | `{revision, allowPrivateOutbound, allowedPrivateHosts, allowCustomProxies}` | 新连接使用保存后的权限，主机名单由精确主机名和 IP 组成 |
| `instance_update_mcp` | `{revision, remoteMcp}` | 更新远程传输及授权模式，返回当前设置。启用前需确认主站，工具授权由 `mcp_set_enabled` 单独管理 |
| `instance_begin_access` | `{revision, access}` | 产生五分钟候选。原地址仍可使用，返回确认入口和截止时间 |
| `instance_confirm_access` | `{revision, id}` | 同一浏览器在确认地址使用本地密码及已启用的第二因素重新登录后生效 |
| `instance_cancel_access` | `{revision, id}` | 清除待确认的访问设置 |
| `instance_begin_oidc` | `{revision, proof, config}` | 本地会话通过复验后返回 `{authorizationUrl}` 并设置五分钟事务 Cookie，浏览器在本页前往提供商 |
| `instance_confirm_oidc` | `{revision, id}` | 发起绑定的本地会话在主站确认已验证的候选身份，返回最新快照 |
| `instance_cancel_oidc` | `{revision, id}` | 原会话取消候选并保留正式绑定 |
| `instance_unbind_oidc` | `{revision, proof}` | 本地会话复验后解除绑定，清除客户端密钥与 OIDC 会话 |
| `instance_list_notification_targets` | `{}` | 返回 `{targets, available}`。目标含独立修订号、名称、状态、暂停原因、脱敏目的地、固定模板、来源、最近结果和丢弃数。核心故障时可读配置，动态状态不可用 |
| `instance_save_notification_target` | `{id?, revision?, name, sources, destination, template, confirmHttp, proof}` | 新建或更新后返回 `{id, revision}`。变更后转停用，暂停中的目标保留暂停。原样保存保留状态与版本 |
| `instance_enable_notification_target` | `{id, revision, proof}` | 核验来源后启用，后续新信才可投递 |
| `instance_disable_notification_target` | `{id, revision}` | 停用并取消待发项。传输中的请求可能完成 |
| `instance_reconfirm_notification_target` | `{id, revision, proof}` | 复核暂停目标后转停用，启用需单独操作 |
| `instance_delete_notification_target` | `{id, revision, proof}` | 同事务删除目标、来源与加密配置 |
| `instance_test_notification_target` | `{id, revision, proof}` | 校验已保存的启用或停用目标，以固定样例调度一次测试，返回 `{result}`。只有 `accepted` 表示接收端已接受 |

外部通知使用独立的目标版本，过期写入返回 HTTP 409 和 `revision_conflict`。来源为 `{accountId, mailboxSourceId}` 数组，重建邮箱后需重新选择。模板 `{title,text}` 只替换 `{{count}}`。Webhook 的 `destination` 为 `{kind:"webhook", url, token}`。地址与凭据使用 `{action:"keep"}`、`{action:"replace",value}` 或可选字段的 `{action:"clear"}`。更换地址时需重新提供凭据或清除。HTTP 目的地需明确确认，普通启停沿用已验证的确认。目标与凭据仅保存在实例认证库。

Webhook 向保存的地址发送 `POST`，使用 `Content-Type: application/json`。配置令牌时附加 `Authorization: Bearer <token>`。请求体只含以下五个字段。

```json
{
  "event": "newMail",
  "deliveryId": "446db263-7a67-42de-a157-eaffb1a29991",
  "title": "MailX",
  "text": "收到 3 封新邮件",
  "count": 3
}
```

`event` 为 `newMail` 或 `test`。自动通知的 `count` 是本次投递的合格邮件数，范围为 1 到 500。测试固定为 2，标题前增加 `[Test] `。接收端应按 `deliveryId` 去重，处理后返回完整的 HTTP 2xx 响应，建议使用空正文的 204。MailX 不跟随重定向。每个目标的每次投递单独生成 UUID，同次自动重试沿用原 ID 和内容。仅在确定尚未发出或明确限流时重试，含首次最多三次，截止时间为到达后五分钟。响应超时、断开或服务端错误等结果未知的请求不自动重发。测试仅尝试一次。

机器人和单设备目标沿用上述密文字段编辑协议。飞书为 `{kind:"feishu",url,signingKey}`，企业微信为 `{kind:"wecom",url}`，Telegram 为 `{kind:"telegram",token,chatId}`（十进制字符串），Bark 为 `{kind:"bark",url,deviceKey}`。更换聊天或网关时重新提供凭据。测试与自动请求共享机器人限额。默认代理缺少密码时结果为 `proxyPassword`，出站策略不允许目标或自定义代理时为 `blocked`。平台返回的最短等待时间也约束后续批次和同一机器人的其他目标，等待不会延长投递期限。平台业务回执由对应适配器判定，聊天不匹配或回执不完整时结果为未知。

ntfy 使用 `{kind:"ntfy",url,topic,token}`。更换服务时重新提供主题，更换服务或主题时重新提供或清除令牌。每个目标向服务根地址发布一次 JSON，响应的消息 ID、事件类型和主题共同确认接受。

Bark 按标准 APNs 通知整包 4096 字节校验，ntfy 按服务默认 JSON 请求上限 8192 字节校验。两者均检查最大计数和测试标记，超过上限时返回 `validation`，字段分别为 `barkPayload` 和 `ntfyPayload`。启动检查发现超限的未暂停目标时，暂停原因记为 `payloadTooLarge`。仍可读取脱敏摘要并在原接收端沿用 `keep`，修正后重新确认再启用。

浏览器推送命令均使用正式会话、当前主站来源和 CSRF。身份为 `{publicKey,keyVersion}`。绑定为 `{id,revision,origin,deviceLabel?,expiresAt,sources}`，截止时间取订阅和会话的较早值，单位为 Unix 毫秒。每个来源含 `accountId`、`mailboxSourceId`、`verificationMode` 和供旧页面读取的 `verificationHint`（启用识别时为真）。仅当前会话及入口可见来源的授权上限 `verificationGrant` 和绑定的端点摘要 `endpointHash`（SHA-256 十六进制）。

模式和上限由低至高为 `off`、`hint`、`code`。写入的 `sources` 仅含邮箱与来源标识。登记、更新和改档都要核对来源。相同订阅材料下保留未替换的已选来源，新来源默认关闭。旧版登记的 `verificationHint` 最多授权提示。按供应商或整台设备操作时，页面一次提交明确的来源列表。改档是绑定版本上的原子操作，版本冲突返回 409，刷新后由用户决定是否重做。

| 命令 | 请求与结果 |
| --- | --- |
| `instance_get_web_push` | 空对象，返回 `{identity,current,others,available}`。身份和当前绑定可为空 |
| `instance_prepare_web_push` | 空对象，幂等准备签名身份并返回公钥和版本 |
| `instance_register_web_push` | 提交 `{proof,sources,keyVersion,subscription:{endpoint,p256dh,auth},expirationTime?}`，更新带原 `id,revision`。公钥和订阅密钥采用无填充 base64url。返回绑定 |
| `instance_set_web_push_verification_mode` | 提交 `{id,revision,endpointHash,sources,mode,workerVersion?,proof?,revoke?}`，返回本机绑定。提升上限时提交一次本地证明，`code` 要求活动 Worker 确认版本 2。普通降低保留上限，`off` 配 `revoke:true` 同时清除上限 |
| `instance_reduce_web_push_verification_mode` | 提交 `{id,revision,sources,mode}`，仅对其他绑定执行。限 `hint` 和 `off`，每个来源的当前模式和上限分别取原值与请求值的较低者。返回更新的远端绑定 |
| `instance_test_web_push` | 提交 `{id,revision,proof}`，仅测试当前浏览器，返回 `{result}`。推送服务拒绝签名时为 `pushIdentity` |
| `instance_revoke_web_push` | 提交 `{id,revision}`，撤销指定绑定，返回空对象 |
| `instance_ack_web_push_focus` | 提交 `{displayId}`，返回 `{accepted}`，聚焦静默窗口严格小于 500 毫秒 |
| `instance_claim_web_notice` | 提交 `{displayId}`，首次合格领取返回 `{count}`，失效时数量为空 |
| `instance_resolve_web_push_click` | 提交 `{displayId}`，返回 `{accountId,emailId}`，只有可见未读单封可定位，失效时两项均为空 |
| `instance_prepare_web_push_copy` | 提交 `{displayId}`，可复制时返回 `{emailId,recognitionId}`。仅符合条件的 v2 通知等待投递回执时返回 `{emailId:null,recognitionId:null,pending:true,expiresAt}`，截止时间沿用原通知的 Unix 毫秒值。其他不可用状态只返回两个空标识。可重复检查，不消费操作 |
| `instance_complete_web_push_copy` | 剪贴板写入成功后提交 `{displayId,recognitionId}`。服务端复验后一次性消费操作，返回 `VerificationCodeCopyOutcome`。已失效或重复确认返回 409 |

已接管或无法确认的新信在对应 SSE 连接上仅发布 `mailx-notice`，载荷为 `{version:1,decision,displayId?}`。决策为 `push`、`countOnly` 或 `silent`。其他未覆盖的浏览器仍使用 `mailx-state`。普通推送的加密载荷为 `{version:1,kind,count,displayId}`，类型为 `newMail`、`verificationMail` 或 `test`。

仅对已授权展示且命中唯一有效结果的单封，使用 `{version:2,kind:"verificationCode",count:1,displayId,code,expiresAt}`。码值为含数字的 4 至 8 位 ASCII 字母数字串，保留前导零。截止时间为 Unix 毫秒。Worker 拒绝字段或类型异常的消息，过期或剩余时间超过五分钟时只显示数量。通知操作、URL 和页面消息只携带动作和展示标识。

`access` 包含 `publicOrigin`、`additionalOrigins`、`trustedProxies`。主站留空表示自动同源，此时额外来源为空。浏览器地址只接受 HTTP(S) 的协议、主机和可选端口。可信代理为 IP 或 CIDR 数组。`pendingAccess` 为 `null` 或 `{id, access, confirmationOrigin, expiresAt, remainingMs, canConfirm}`，截止时间使用 Unix 秒，`remainingMs` 表示服务端剩余的确认毫秒数。网页按单调时钟倒计时。`canConfirm` 和确认提交都要求完成本地登录的会话、目标入口、实际对端及协议符合候选设置。候选到期或重启后自动丢弃。

`remoteMcp` 使用 `mode` 区分三种配置。`disabled` 仅含模式。`builtin` 的 `dcrAllowedHosts` 为 `null` 或非空精确主机数组。`external_oidc` 需要已验证的 OIDC 绑定，`introspectionClientId` 为 `null` 或与登录客户端不同的 ID。外部模式写入时还须在 `remoteMcp` 内传入 `introspectionSecret`。`{action: "replace", value}` 设置密钥，客户端 ID 未变时用 `{action: "keep"}` 保留，ID 为 `null` 时用 `{action: "clear"}` 清除。快照仅返回客户端 ID。

`config` 包含 `issuer`、`clientId`、`providerName`、`scopes` 和 `clientSecret`。范围用空格分隔，必须包含 `openid`。密钥用 `{action: "replace", value}` 设置或更新，用 `{action: "clear"}` 选择公开客户端，发行方和客户端 ID 一致时可用 `{action: "keep"}` 沿用已保存的密钥。`proof` 与本地账户安全操作使用同一份凭据结构。

`oidcCallbackUrl` 由已确认的 HTTPS 或回环 HTTP 主站生成。`GET /api/v1/auth/oidc/login` 发起登录，`GET /api/v1/auth/oidc/callback` 根据一次性事务处理登录或绑定。`oidc` 为 `null` 或 `{issuer, subject, clientId, providerName, scopes, clientSecretSet, verified}`。回调验证成功后，发起会话的 `pendingOidc` 包含相同的身份与客户端摘要、`id` 和 `remainingMs`。候选在超时、会话失效、其他设置提交或服务重启后失效。提供商发现失败返回 HTTP 503 和 `oidc_unavailable`。

每次持久配置变更都推进修订号并返回最新快照。冲突或候选失效返回 HTTP 409 和 `revision_conflict`，字段校验失败返回 HTTP 400、`validation` 和相关 `field`。

### 后续应用操作草案

启动状态查询 `app_get_startup_status`、手动重试 `app_retry_startup`、`StartupStatus` 和 `coreNotReady` 错误已按[数据库迁移与启动方案](../architecture/database-migrations.md#6-启动-ipc-与前端边界)注册并生成。账号、文件夹和邮件操作通过宿主的 Ready 检查；这不是前端可修改的权限状态。

下表描述后续应用能力和拟定 HTTP 映射；不存在对应 HTTP 端点。邮件列表、详情与按需正文已通过上文桌面命令提供，其他操作仍未实现；当前接口不因此开放网络访问。

| 应用操作 | 主要输入 → 输出 | 拟定 HTTP 映射 |
| --- | --- | --- |
| `accounts.test` | accountId → 收 / 发测试结果 | POST `/api/v1/accounts/{id}/test` |
| `accounts.reauthorize` | accountId / authProfileId / expectedRevision → 受控授权流程 | POST `/api/v1/accounts/{id}/reauthorize` |
| `emails.list`（桌面 `emails_list` 已有） | 结构化过滤 / 游标 → EmailPage | GET `/api/v1/emails` |
| `emails.search` | query / 过滤 / 游标 → Page + coverage | POST `/api/v1/search` |
| `emails.read`（桌面 `emails_get`） | emailId → 正文缓存状态、纯文本、附件元信息 | GET `/api/v1/emails/{id}` |
| `emails.fetchBody` | emailId → jobId | POST `/api/v1/emails/{id}/fetch` |
| `emails.setFlags` | emailId / flags / clientMutationId → mutationId | PATCH `/api/v1/emails/{id}/flags` |
| `attachments.fetch` | attachmentId → jobId | POST `/api/v1/attachments/{id}/fetch` |
| `attachments.download` | attachmentId → 受控流 / 本地保存结果 | GET `/api/v1/attachments/{id}/content` |
| `drafts.create` | accountId / 内容 / clientMutationId → draftId / revision | POST `/api/v1/drafts` |
| `drafts.createFrom` | emailId / new · reply · replyAll · forward / clientMutationId → draftId / revision（核心生成收件人、主题、引用与串联头；`new` 为再次编辑：保留原收件人、主题、正文与附件，不加引用和串联头） | POST `/api/v1/emails/{id}/drafts` |
| `drafts.list` / `drafts.get` / `drafts.delete` | 账号过滤 / draftId → 草稿摘要 / 草稿 / 结果，DELETE 可带 `expectedRevision` 查询参数 | GET / DELETE `/api/v1/drafts` / `…/{id}` |
| `drafts.update` | draftId / expectedRevision / 内容 → revision | PATCH `/api/v1/drafts/{id}` |
| `drafts.queueSend` | draftId / expectedRevision / clientMutationId → outboxId / state | POST `/api/v1/drafts/{id}/send` |
| `outbox.list` / `outbox.get` / `outbox.cancel` | 过滤 / outboxId → 状态；`cancel` 仅对 `queued` 生效，已开始发送返回 `alreadySending` | GET / POST `/api/v1/outbox` / `…/{id}` / `…/cancel` |
| `outbox.retryNow` | outboxId → 状态（只对 `queued` 立即尝试） | POST `/api/v1/outbox/{id}/retry` |
| `outbox.resolveUnknown` | outboxId / markSent · resend / clientMutationId → 状态（`resend` 是用户明确确认的新尝试） | POST `/api/v1/outbox/{id}/resolve` |
| `sync.request` | accountId / folderId? → jobId | POST `/api/v1/sync` |
| `jobs.get` / `jobs.cancel` | jobId → job 状态 | GET / POST `/api/v1/jobs/{id}` / `…/cancel` |
| `ai.start` / `ai.get` / `ai.cancel` | Run 请求 / runId → Run 快照 | POST / GET `/api/v1/ai/runs` / `…/{id}` / `…/{id}/cancel` |

Web OAuth、附件上传和后续设置细分接口在对应实现任务中补充，不通过万能 `execute_sql` 或文件路径接口临时绕过边界。附件 Web 下载需检查所属账号和安全 `Content-Disposition`；正文读取默认不改变已读标记，标记由显式操作触发。

## 4. 邮件写操作一致性

**草稿核心、桌面 IPC 与写信界面已实现；MCP 已由共享工具层开放，HTTP 未开放**（发信步骤 1，`core/src/drafts/`、`MailxCore::draft_create` / `create_draft_from` / `get_draft` / `draft_list` 等）。`draft_create(request, default_account_id)`、`create_draft_from`、`get_draft`、`draft_list(account_id?)`（按 `updatedAt`、`id` 倒序）、`draft_update`、`draft_delete` 均已有单元测试；DTO 为 `Draft`、`DraftSummary`、`CreateDraftRequest`、`CreateDraftFromRequest`、`UpdateDraftRequest`，已生成到 `frontend/src/generated/accounts.ts`。版本冲突复用 `conflict`（尚未单设 `REVISION_CONFLICT`）；`clientMutationId` 重放返回同一草稿，同键不同内容为 `idempotencyConflict`。`create_draft_from` 不下载正文：正文未缓存时返回新增的错误码 `bodyNotCached`，调用方先 `fetchBody` 再重试。校验失败的 `field` 为 `draft.to` / `draft.cc` / `draft.bcc` / `draft.subject` / `draft.bodyHtml` / `draft.bodyText` / `draft.recipients`。收件人总数不超过 100，主题不超过 998 字节，输入 HTML 不超过 2 MiB，核心派生纯文本不超过 1 MiB。发件箱的 core 层见下。

<a id="发件地址"></a>**发件地址（别名）。** 规则见[邮箱别名](../architecture/identities.md)。`identities_list` → `SenderIdentity[]`（两个窗口）：按账号创建顺序，每个账号先是主地址（`id: null`、`isPrimary: true`、`senderName` 即账号的发件人名称、`signature: { mode: "followAccount" }`），再是别名（按添加顺序）；`isDefault` 标记新邮件默认地址，每个账号恰有一个。仅主窗口：`identities_save { request: SaveIdentityRequest { accountId, id?, address, senderName?, replyTo?, signature?, hidden?, bcc? } }`（不带 `id` 为新增；省略 `bcc` 时新建为空、修改时保留原列表；传 `[]` 清空。其余可选项按空值、`followAccount`、`false` 保存）、`identities_delete { id }`、`identities_set_default { request: { accountId, identityId | null } }`（`null` 设回主地址），均返回最新的完整列表，并向两个窗口广播 `mailx://identities-changed`（载荷同返回值）。`isWildcard` 标记用户已启用的通配别名；迁移前已有的 `*@domain` 仍为具体地址，`replyTo` 和 `bcc` 分别返回该发件地址自己的回复地址与自动密送列表。主地址的 `isWildcard` 为 `false`。`address` 可填 `*@合法域名`；通配别名不能设为新邮件默认值。自动密送最多 5 个不同地址，格式或数量不符返回 `validation`（字段 `bcc`）。具体地址与回复地址按发信的地址校验，去首尾空白；地址与本账号主地址或其他别名相同（不分大小写）、格式不符或别名已达 100 个返回 `validation`（字段 `address` / `replyTo`）；`senderName` 规则同账号资料（字段 `senderName`）；账号、别名或签名不存在返回 `notFound`。删除签名时，指定它的别名回到 `followAccount`。

仅主窗口可调用 `identities_save_primary { request: SavePrimaryIdentityRequest { accountId, replyTo?, bcc? } }`。省略的字段保留原值；`replyTo` 传 `null` 或空白字符串清除回复地址，`bcc` 传 `[]` 清空自动密送。校验规则和错误字段与别名相同，成功时返回完整发件地址列表并广播 `mailx://identities-changed`。主地址的名称和签名仍由账号设置管理。

每个地址的 `SenderIdentity.sentFolder` 为同账号当前来源的文件夹 ID，或为 `null`（默认）。`identities_save` 与 `identities_save_primary` 均接受可选的 `sentFolder`，省略保留原值，传 `null` 清除。文件夹必须可选，不能是垃圾箱或垃圾邮件；无效选择返回 `validation`，字段为 `sentFolder`。

发件箱项的 `copyStatus` 为 `notNeeded | pending | written | failed`，`copyError` 为固定原因码或 `null`。例如 `noFolder` 表示默认目标尚未找到，`sourceChanged` 表示来源已变更，`folderUnavailable` 表示原目标已失效。已接受邮件可通过主窗口命令 `outbox_retry_sent_copy { id }` 重试失败的 IMAP 写入，返回更新后的 `OutboxItem`。它不会再次提交邮件。IMAP 写入前核对目标的远端名称与 UIDVALIDITY，同名文件夹重建后报 `folderUnavailable`。待写入或写入失败的副本保留快照；写入任务确认成功后才参与后台对账。Exchange 默认 `sentitems` 可跨来源变更使用，指定文件夹时仍须核对来源。

主窗口可以为 IMAP / SMTP 账号的具体别名或通配别名设置单独的发信服务器。Exchange 账号返回 `unsupported`。主地址仍通过账号连接设置修改。`SenderIdentity.smtp` 在主地址和未设置服务器的别名上为 `null`，有配置时为 `{ host, port, tls, username, trustedCertificate?, passwordConfigured, trust }`。`trust` 表示密码是否可用于当前端点，证书指纹另存于 `trustedCertificate`。

| 主窗口命令 | 请求与结果 |
| --- | --- |
| `identities_save_smtp` | `{ request: { accountId, identityId, smtp: ConnectionConfig, password: SecretUpdate } }`。首次设置须用 `replace`；之后可用 `keep`。用户名为空时采用别名地址。选择明文或保存证书指纹须由用户确认。返回完整发件地址列表并广播 `mailx://identities-changed`。 |
| `identities_remove_smtp` | `{ request: { accountId, identityId } }`。移除服务器与对应凭证，返回完整列表并广播同一事件。仍在队列中的邮件下次尝试使用账号服务器。 |
| `identities_verify_smtp` | `{ request: { accountId, identityId, verificationId } }`。按账号路由测试已保存的 SMTP 登录后退出，返回账号连接诊断使用的 `ProtocolVerification`（含失败阶段、原因和可用的证书信息）。取消使用 `accounts_cancel_verification`。 |

每次投递按当前发件地址归属选择服务器。有单独配置时，连接、代理、证书或登录失败都记录到该次投递，不能改用账号服务器。MCP 的 `accounts_list` 只返回地址，以上三个命令均不对 MCP 开放。写信确认发送时，有独立服务器的别名只检查该服务器的密码与端点信任。账号和别名更换明文端点的主机或端口后，界面要求重新确认。SMTP 错误文本保存前清除凭证及其认证编码。

`identities_list` 从凭据库核对 `passwordConfigured`，条目已丢失时返回 `false`，凭据库暂不可读时返回错误。修改已经提交后仍会广播最新列表。如果此时凭据库暂不可读，返回值和广播中的 `passwordConfigured` 按已保存的凭证配置填写。实际验证与投递始终检查凭证是否存在且可用于当前端点。

草稿带 `senderAddress: string | null`（`DraftSummary` 同），`null` 为账号主地址。`CreateDraftRequest.senderAddress?` 省略时用账号默认地址；`accountId` 为 `null` 而给了地址时，先找主地址或具体别名，再找覆盖该域名的通配别名，命中层有多个账号时返回 `validation`（字段 `senderAddress`）；`clientMutationId` 重放比较地址时不分大小写、忽略首尾空白。`CreateDraftFromRequest.senderAddress?` 省略时按原邮件匹配（发件人是自己的地址、To、Cc、`Delivered-To`、`X-Original-To`、`Envelope-To`，含 `+` 子地址），原邮件 From 只靠域名命中通配时，还须是已发送文件夹中的邮件、本机已发送副本，或 From 在本账号的已接受发送记录中。其他来信继续匹配收件人，具体地址都未命中时再按域名匹配通配别名，仍未命中才用默认地址。回复全部排除主地址、具体别名及本次发件地址，保留同域其他收件人。`UpdateDraftRequest.senderAddress?` 省略为保持（`accountId` 换了账号时改用新账号默认地址），`null` 为主地址，传主地址本身也存为 `null`；传入与草稿当前相同的地址视为不变，别名已删除时照常保存，入队时才拒绝。地址不属于草稿的账号时，以上请求与入队都返回新错误码 `senderUnavailable`，不会改用主地址。签名为 `default` 时先看别名自己的签名设置，再看账号的。

草稿只保存具体发件地址。通配命中时沿用该地址，取通配别名的名称、回复地址、签名和自动密送。主地址和别名各用自己的回复地址和自动密送。入队时自动密送进入冻结的信封，与 To/Cc/Bcc 忽略大小写去重。草稿和 MIME 头均不附加自动密送。发件箱及本机已发送副本的收件人数和预览只计算显式 To/Cc/Bcc。本机已发送副本的发件人取自冻结的信封及当时的发件人名称（如有）。

`EmailDetail.receivedAs` 为命中的收信别名，去掉 `+` 标签。优先检查 To、Cc；账号有别名且具体地址尚未命中时，才读取已缓存原文的投递头；主地址、无匹配或计算失败均为 `null`。失败时记诊断日志，邮件详情照常返回。

仅主窗口可调用 `identities_suggestions {}` 或 `identities_dismiss_suggestion { accountId, address }`。两者都返回当前的 `IdentitySuggestion[]`，元素为 `{ accountId, address, count, lastSentAt }`。建议来自已同步的已发送邮件，排除账号已拥有、已忽略和格式不合规的地址。每个账号按次数、最近发送时间降序取前 5 条。忽略只作用于指定账号。已发送文件夹内容或身份配置变化时刷新建议；身份配置变化时重新获取邮件详情。

`CreateDraftRequest` 与 `UpdateDraftRequest` 的正文只有 `bodyHtml: string`，不接受 `bodyText`（未知字段被拒绝）。`Draft` 返回核心净化后的 `bodyHtml` 与只读派生的 `bodyText`。`Draft` 与 `DraftSummary` 带 `origin`（`user` / `mcp` / `ai`，创建者标记；`ai` 预留给 MailX 内置 AI）：只由宿主在创建时写入，`CreateDraftRequest` / `CreateDraftFromRequest` 没有该字段（带上会因未知字段被拒绝），更新不改变它，回复与转发草稿恒为 `user`，旧数据库行迁移后为 `user`；核心内部另有带来源参数的创建入口供工具层使用，目前没有任何调用方会创建 `mcp` 或 `ai` 草稿。前端对 `mcp` / `ai` 草稿在草稿列表行与写信窗口顶部分别显示淡色“由 MCP 创建”“由 AI 创建”；目前没有任何入口创建 `ai` 草稿。`Draft.attachments` 为必有数组，元素是 `DraftAttachmentSummary { id, fileName, mediaType, size, origin }`（`origin` 为 `user` / `forwarded` / `mcp` / `ai`；不含路径或字节），`draft_update` 不修改它，只能经上面的附件命令增删；附件命令各使 `revision` 加 1。转发预填的附件可能让草稿超限，草稿照常保存，发送时入队返回 `attachmentTooLarge` / `tooManyAttachments`。核心使用独立于阅读端的 HTML 白名单，删除样式、事件属性、图片与非 http/https/mailto 链接；支持 h1–h3；段落和标题仅接受 `data-align="center|right"` 与 `data-indent="1".."6"`（列表项 `<li>` 内忽略 `data-indent`），`span.data-color` 与 `mark.data-highlight` 仅接受第 15 节的固定色板名，非法颜色包装去掉标签保留文字；`hr` 接受 `data-align="center|right"`、`data-rule-color`（仅 hex、`rgb()` 或不透明 `rgba()`，规范化为 `#rrggbb`）、`data-rule-width`（1–4096 px 或 1–100 %）与 `data-rule-height`（1–10 px）。**签名块是唯一例外**：顶层 `<div data-mailx-signature="UUID" data-mailx-signature-mode="source|visual">` 内的表格、`font` / `center` 和受控内联样式（见上文“邮件签名”）会保留，块外仍按严格白名单处理；嵌套在普通内容里的签名块失去标记并按普通内容清洗。块的 `mode` 属性缺失时，核心按存储的源码签名 id 兜底，已删除签名的旧草稿仍保留表格。纯文本保留标题文字、段落、嵌套列表、引用和链接地址，忽略对齐、块级缩进与颜色；表格单元格以空格分隔、行以换行分隔；出站 HTML 由核心把受限属性转换为固定内联样式（其中 `data-indent` 转为 `margin:0 0 0 {2*n}em`）。详见[富文本设计](../architecture/sending.md#14-富文本写信已实现)。HTML 不超过 2 MiB，派生纯文本不超过 1 MiB，超限分别返回 `draft.bodyHtml` / `draft.bodyText` 校验错误。

v9 为旧草稿增加可空 `body_html`；读取旧草稿时由核心把纯文本按行转义为段落，下次保存落盘。回复 / 转发使用缓存原文并降级复杂格式，不加载外部资源。新入队邮件固定为 `multipart/alternative`（纯文本在前、HTML 在后）；迁移不重建已入队的 MIME 快照。

兼容旧草稿：旧纯文本经 HTML 转义可能超过 2 MiB；更新请求正文与核心当前返回值完全一致时，复用已保存的正文，只更新其他字段，不重新套用新正文限额，也不截断内容。新建或实际修改正文仍执行完整净化与限额校验。

`expectedRevision` 不匹配报 `conflict`，客户端加载最新草稿供用户处理，不静默覆盖。`clientMutationId` 用于本地创建 / 入队幂等，作用域为账号及操作类型；重复键带不同请求内容报冲突。MCP 创建草稿也使用该机制。

桌面 `drafts.queueSend` 仍只允许 `composer-*` 写信窗口操作自己的草稿。MCP / Agent 经共享发送工具进入核心，核对宿主授权、账号范围、草稿版本与幂等键，无需逐封 UI 确认；入队时按设置 `compose.undoSendSeconds` 写入 `notBefore`。发送结果按[发信状态机](../architecture/mail-sync.md#5-本地草稿与可靠发送)与[写信与发送设计](../architecture/sending.md)解释；未来错误的重试提示从不授权对 `unknown` SMTP 结果自动重发。

**发件箱核心、桌面 IPC 与界面已实现；MCP 工具见[发送与附件工具](../architecture/mail-send-tools.md)，HTTP 未开放**（`core/src/send/`）。`MailxCore` 方法：

- `queue_send(caller, QueueSendRequest { draftId, expectedRevision, clientMutationId, scheduledAt? }, undo_send_seconds) -> OutboxItem`：`caller` 由宿主提供，`Caller::Composer` / `MainWindow`（主窗口内写信）/ `Mcp` / `Model` 都可入队；工具发送经 `queue_send_scoped` 同时检查首次请求和幂等重放的账号范围；`undo_send_seconds` 只能是 0 / 5 / 10 / 20 / 30 / 60（`validation`，字段 `undoSendSeconds`）；可选 `scheduledAt` 须为未来且不超过 366 天的 RFC 3339 时间戳（`validation`，字段 `scheduledAt`），给出时 `notBefore` 直接取 `scheduledAt` 而不叠加撤销窗口，MIME `Date` 头按 `scheduledAt` 写入。版本不符 `conflict`，没有收件人 `validation`（字段 `draft.recipients`），草稿已被队列占用 `draftLocked`。同一 `clientMutationId` 且同草稿同版本与同 `scheduledAt` 返回同一项；其他内容 `idempotencyConflict`。发件人地址、名称与回复地址取入队时草稿所选发件地址的当前值（别名未设名称时用账号的发件人名称），`MAIL FROM` 与 `From` 相同，Message-ID 此时生成并使用该地址的域名；地址已不属于账号时返回 `senderUnavailable`。排队中的项在发送前若发件地址已不属于账号（主地址改变或别名被删除），按 `accountChanged` 失败。
- `list_outbox(account_id?, include_all)`：默认包含 `queued` / `sending` / `failed` / 未处理的 `unknown`，以及副本写入等待中或失败的 `accepted` 项；`include_all` 加上 `accepted`、`canceled` 与已处理的 `unknown`。新到旧。`outbox_read(id)`。条目 `OutboxItem` 不含 MIME、正文，只有 `senderEmailAddress`（入队时冻结的 SMTP 发件地址，不随账号设置变化）、主题、最多 3 个收件人与总数、状态、时间（含可空的 `scheduledAt`）、尝试次数、`error { reason, smtpCode, text, rejected[] }`、`serverReply`、`serverCopyMessageId`（已对上的服务器副本，按 Message-ID 匹配后写入；尚未对上的 `accepted` 项作为本机副本出现在已发送文件夹列表中，见发信设计第 9 节）、`resolution`、`supersededBy`。
- `outbox_delete(id)` / `outbox_delete_failed(id)`：见上表；`draft_delete` 与 `accepted` 删除草稿时同样带走该草稿的 `failed` / `canceled` 行。
- `outbox_cancel(id)`：仅 `queued`；`sending` 返回 `alreadySending`，其他状态 `conflict`。`outbox_send_now(id)`：仅 `queued`，清除 `scheduledAt`、改写快照 `Date` 头为当前时间、重置 `notBefore` 并唤醒 worker（`sending` 返回 `alreadySending`，其他状态 `conflict`）。`retry_outbox_now(id)`：仅 `queued`，清除退避等待并唤醒（等待期内的 `notBefore` 不跳过，要提前发请用 `outbox_send_now` 或撤销后重新入队）。`resolve_unknown(caller, { id, resolution: markSent | resend, clientMutationId })`：接受 `Caller::Composer` 与 `Caller::MainWindow`（两者都是交互 UI；`Mcp` / `Model` 为 `forbidden`），只对未处理的 `unknown` 生效，`resend` 返回新项。
- 新错误码：`draftLocked`、`forbidden`、`alreadySending`（均已生成到 `ErrorCode`）。`unknown` 永不自动重发。
- `error.reason` 中 `senderRejected` 表示服务器在 `MAIL FROM` 阶段以 5xx 拒绝且不是大小限制（裸 `552` 仍为 `server`），通常是发件地址未在服务商开通；确定失败，不重试。`messageTooLarge` 表示服务器明确以 `5.3.4` / `5.2.3` 拒绝（`MAIL FROM` 或正文之后的最终回复）；只有 `552`、没有增强状态码时仍是 `server`（正文前）或 `rejectedAfterData`（正文后）。后两者以及 `messageTooLarge` 都是确定失败（`failed`），不会变成 `unknown`。服务器最近一次在 `EHLO` 声明的 `SIZE` 记在账号上，经附件的 `AttachmentPolicy.serverLimitMb` 提供撰写提示。
- 新事件：`CoreEvent::Outbox(OutboxChanged { accountId, outboxId, draftId, state, attempts, nextAttemptAt, errorReason })` 在每次状态变化（含入队、取走、重试排队、恢复）后发出；`CoreEvent::DraftChanged { draftId, accountId, change: created | updated | deleted | locked | unlocked }` 在草稿创建、保存、删除以及队列锁定、释放、接受后删除时发出。载荷不含地址、主题和正文。桌面宿主已转发为 `mailx://outbox` / `mailx://drafts`（见“写信窗口与发送命令”）。

## 5. 事件

### 当前：核心事件出口

列表预览：`emails_request_previews` 的参数是列表当前需要预览的**完整**邮件 id 集合，新请求取代每个账号尚未开始的旧请求（已在进行的批次会完成），所以滚动时前端只需发最新可见行。已是 ready / failed、已不可见或已过期的 id 被忽略；账号被停用、缺凭证等不可用时不抓取。结果以 `mailx://email-previews` 推送给 main，`previewState` 为 ready（带 `preview`）、failed（`preview` 为空）或 missing（`preview` 为空）：missing 项表示“这一次尝试没有得到预览，之后可以再次请求”，由网络、认证、代理、超时或服务器错误（当前批次与该账号被放弃的剩余队列）、UIDVALIDITY 变化、服务器未返回对应 UID 触发，不写库，行保持 missing；仅因被新请求取代而丢弃的 id 不推送任何事件。前端应据此停止显示“加载中”，并自行限制对同一 id 的重试频率。事件只是提示，列表重新读取得到同样的数据。命令不返回错误详情，且不占用正文下载通道。

核心不再按事件种类各开一个回调，而是只有一个出口：宿主在 `MailxCore::open` 时传入一个 `EventSink`（实现 `emit(&CoreEvent)`；普通闭包即可），由宿主决定每种事件送到哪里。`CoreEvent` 现有七种（`Outbox`、`DraftChanged` 见上文发件箱，`Assistant` 见“AI 助手”）：

| 事件 | 含义 | 桌面宿主的去向 |
| --- | --- | --- |
| `Sync(AccountSyncState)` | 账号同步状态变化 | `mailx://sync-state`，前端据修订号重新读取 |
| `FlagWriteBack(FlagWriteBack)` | 一轮已读 / 星标写回结束 | `mailx://flags` |
| `NewMail(NewMail)` | 收件箱有新的未读邮件 | 系统通知（见文末“新邮件通知”）；Windows 可选托盘闪烁（见“托盘图标闪烁”） |
| `Previews(EmailPreviews)` | 一批列表预览抓取完成 | `mailx://email-previews`，仅 main 窗口 |
| `Outbox(OutboxChanged)` | 发送队列项状态变化 | `mailx://outbox`；进入 `accepted` / `failed` / `unknown` 且主窗口不在前台时发系统通知 |
| `DraftChanged(DraftChanged)` | 草稿创建 / 保存 / 删除，或被队列锁定 / 释放 | `mailx://drafts` |
| `Assistant(AssistantEvent)` | 助手运行的状态、文字、工具活动与确认请求 | `mailx://assistant`；聊天、概述与摘要只发给 main 窗口，写作运行发给持有该草稿的写信窗口，否则 main（见“AI 写作”） |
| `AssistantConversationsChanged(ConversationsChanged)` | 已保存的助手对话有变化（保存了一轮、删除、清除、账号移除带走了一些） | `mailx://assistant-conversations`，仅 main 窗口 |
| `OfflineDownload(OfflineDownload)` | 按文件夹离线下载的节流进度快照（`accountId` 与该账号各文件夹的 `FolderOfflineStatus`：`done / total / failed / bytes / phase / pauseReason / failureReasons`） | `mailx://offline-download`，仅 main 窗口 |

事件在核心的工作线程上发出，宿主必须很快返回，送不到可以丢：事件只是提示，真实数据始终以查询为准。以后加事件种类只需扩展枚举，宿主 `match` 未处理的分支即可，不改 `open` 的签名。Server 在进程内接收新信候选，独立完成授权复核、排队和投递。

### 当前：宿主设置事件

`mailx://settings-changed` 由桌面宿主在 `settings_update` 成功后发出，不是 `CoreEvent` 的新增分支。载荷为 `SettingsChanged { revision: number }`，只定向给通过来源与角色校验的 main 和 composer 窗口。失败不发事件；监听注册、查询和版本接收规则见上文“应用偏好设置”。

### 后续：事件流草案

```ts
type DomainEvent = {
  streamEpoch: string; // 每次核心进程启动变化
  seq: number;        // 当前 epoch 内单调递增
  type: string;
  resourceId?: string;
  accountId?: string;
  revision?: number;
  occurredAt: string;
};
```

事件类型初案：`account.changed`、`sync.progress`、`emails.changed`、`draft.changed`、`outbox.changed`、`job.changed`、`ai.delta`、`ai.completed`。AI 增量额外带 runId、chunkSeq 和文本，只发给该运行的授权订阅者；普通事件不带正文。

Tauri 事件与 Web SSE 都是可丢失通知，不提供可靠消息队列语义。Web 首次建连后补读账号树、同步状态与活动列表。发现 epoch 变化、序号缺口或重连时读取快照。恢复期间按请求和事件顺序丢弃过期快照，保留编辑器中尚未保存的输入。UI 列表按账号批量失效，不能每封邮件触发一次全库查询。AI delta 不保证重放，以 Run 的累积输出恢复。

## 6. 当前错误与后续分类

当前 `AppError.code` 使用下列 camelCase 值，`message` 为固定脱敏文本，`field` 为可空字段名。当前没有 `retryable` 或任意 `details` 对象。

| code | 含义 / 处理 |
| --- | --- |
| `validation` | 输入无效，按 field 修改；秘密原值不进入错误 |
| `notFound` | 账号不存在，或邮件不存在 / 不属于当前可见来源和代际 |
| `conflict` / `idempotencyConflict` | 加载最新配置或处理重复创建请求 |
| `unsupported` | 当前不支持该认证方式，例如 OAuth2 |
| `storageUnavailable` / `storageIncompatible` | 读写失败或 schema/校验不兼容；保留原数据 |
| `alreadyOpen` | 数据目录已被另一核心实例持有 |
| `secretStoreLocked` / `secretStoreUnavailable` | 解锁或恢复系统凭据库后重试，不降级明文 |
| `secretMissing` | 凭证条目确认不存在，需要重新输入 |
| `coreNotReady` | 核心尚未完成启动，读取启动状态或重试初始化 |
| `internal` | 脱敏内部故障 |

MailxClient 额外表达 `hostUnavailable`（普通浏览器无桌面宿主）与 `transport`（通信失败）；不展示原始 IPC 异常。以下大写代码及 HTTP 映射是未来邮件功能的原始分类草案，尚未加入当前生成的错误枚举，实施时统一命名与验证。

首版中英文界面按稳定的 `code`、`field` 与操作上下文生成受控错误文本，不匹配或解析中文 `message` 来决定行为。startup、同步、正文、图片、附件、草稿和发件箱采用对应映射；未知代码显示当前语言的通用提示。兼容的固定脱敏 `message` 继续保留，不直接作为可翻译界面文案；外部邮件与已脱敏服务器诊断不是翻译资源。

| code | 含义 / 处理 | HTTP |
| --- | --- | --- |
| `INVALID_ARGUMENT` / `SEARCH_QUERY_TOO_SHORT` | 修正输入 | 400 |
| `UNAUTHENTICATED` | 应用 Session / MCP 授权无效 | 401 |
| `PERMISSION_DENIED` | 未授予相应动作 | 403 |
| `NOT_FOUND` | 资源不存在，或不可向当前主体披露其存在 | 404 |
| `REVISION_CONFLICT` / `IDEMPOTENCY_CONFLICT` | 刷新版本或修正重复键 | 409 |
| `AUTH_REQUIRED` / `AUTH_FAILED` | 邮箱或模型需重新配置，不是 Web 登录失败 | 422 |
| `CAPABILITY_UNAVAILABLE` / `BODY_NOT_CACHED` | 能力缺失或先触发获取任务 | 422 |
| `LIMIT_EXCEEDED` / `RATE_LIMITED` | 超大小或速率，遵循 retryAfter | 413 / 429 |
| `PROXY_UNREACHABLE` / `TLS_FAILED` / `NETWORK_TIMEOUT` | 网络路由或握手问题 | 502 / 504 |
| `STORAGE_FULL` / `CORE_UNAVAILABLE` | 本地资源或核心服务不可用 | 503 |
| `SEND_OUTCOME_UNKNOWN` | 可能已提交，需人工核查 | 409 |
| `CANCELED` / `INTERNAL` | 取消 / 脱敏内部故障 | 409 / 500 |

未知内部异常不原样泄漏路径、SQL、凭证或正文。未来若增加 `details`，按错误类型白名单输出，例如 `retryAfterMs`、`currentRevision`，禁止直接序列化底层异常对象。

### 发件人头像与图片缓存

`getAvatar(accountId, address)` 对应 `avatars_get`，`{ accountId, address }`，返回 `AvatarImage { mimeType, data, kind }`（`data` 为 base64，`kind` 为 `photo` 或 `icon`）或 `null`。`security.senderAvatars`（默认 true）为 false 时宿主直接返回 null，不发任何请求。

开启后的查找顺序（缓存优先，重启后已缓存的头像不再先联网）：
0. 先读本地缓存：发件人的照片缓存，其次（非个人邮箱域名时）上述域名候选的已缓存网站图标；命中即返回，不发任何请求。已缓存的网站图标优先于刷新 Gravatar，图标需等 7 天过期后才会重新查找 Gravatar。
1. Gravatar：规范化（去空白、转小写）地址的 SHA-256，`https://www.gravatar.com/avatar/<hash>?s=96&d=404`，`kind` 为 `photo`。
2. 发件域名不属于常见个人邮箱（核心内置名单，含子域名匹配，另加用户已配置账号的域名）时，取域名的网站图标，`kind` 为 `icon`：依次尝试发件域名与其可注册父域名（用常见二级后缀的启发式判断，非公共后缀表），每个域名先 DuckDuckGo（`icons.duckduckgo.com/ip3/<domain>.ico`）、失败再 Google（`www.google.com/s2/favicons?domain=<domain>&sz=128`）。只接受由小写字母、数字、连字符组成的 ASCII 域名。个人邮箱域名跳过这一步，避免所有 Gmail 发件人都显示 Google 标志。

披露范围：Gravatar 得知地址的哈希，图标服务得知发件域名明文。所有请求经该账号路由，复用远程图片的地址策略、重定向与解码约束；显式开启 `imageProxyDns` 的自定义代理可代解析 HTTPS 域名，未开启时拒绝，不回退直连。头像的 `senderAvatars` 开关独立于正文图片许可。最大 3 个头像查找在途，其余排队；缓存读取前后、排队结束和网络前后核对账号来源及连接版本，旧结果不能覆盖当前账号。前端先显示首字母头像，获得照片或图标后覆盖。

远程图片下载：每次连接 HTTPS 图片源时通过 TLS ALPN 协商协议。服务端选择 h2 时使用 HTTP/2，选择 http/1.1 或未协商时使用 HTTP/1.1。明文 HTTP 仅使用 HTTP/1.1。默认端口的 HTTP 域名先尝试 HTTPS（10 秒子预算），普通直连失败才尝试原 URL；代理域名只走 HTTPS，不回退明文。每跳复检，HTTPS 重定向不降级。类型以真实内容为准，允许缺失或任意误标的 Content-Type 后进入受支持格式的有界解码；有效 JPEG 返回已验证原字节，其余栅格/受限 SVG 转静态 PNG，输出最多 16 MiB。HTML 错误页和未知格式不会因图片响应头而放行。详细格式与限额见[网络与安全](../architecture/network-security.md)。CID / data 的声明类型规则保持独立。

图片缓存：数据目录 `image-cache/` 保存已校验的 PNG/JPEG，文件名为键的 SHA-256，不以 URL、发件地址或域名命名。正文、头像与域名图标的键均包含账号、邮箱来源、连接版本和解码缓存版本；不读取旧的全局 URL/地址缓存。命中仍校验当前授权与身份，代理/图片策略更改后不能跨版本复用。单条最多 16 MiB，总量上限约 200 MiB，超限按最近使用时间清理到约 160 MiB；头像和图标保留 7 天，正文图片保留 30 天，超过 60 天未使用的条目启动时清理。头像查找步骤只有在其尝试的全部地址都明确返回 404 或 410（`ImageFetchError::NotFound`）时才记为“未命中”并保留 24 小时：Gravatar 为其唯一地址，域名图标按候选域名逐个判断（DuckDuckGo 与 Google 都 404）；未命中标记是文件名为键的 SHA-256 的极小文件，与图片同目录、同样计入容量并随缓存清理，期间不再请求该步骤，过期后重新查找。超时、DNS、连接、代理、TLS、403/429/5xx、无效或超限图片等一律不记未命中，下次仍会重试，避免短暂断网被当作没有头像；正文失败只在当前阅读中合并，可显式重试。磁盘缓存失败不影响已经成功解码的图片显示。

`clearImageCache()` 对应 `image_cache_clear`，无参数、无数据：删除磁盘与内存中的全部缓存条目，包括头像未命中标记。应用自身 CSP 的 `img-src` 为显示头像增加了 `data:`；邮件正文所在的隔离文档不受影响。

### 附件保存

附件内容不经过 IPC 返回。核心提供与宿主无关的两个接口，各宿主决定交付方式：

- `attachment_info(emailId, attachmentId)` → `{ fileName, mimeType, size }`；`attachment_content(emailId, attachmentId)` → 同样的 `info` 加解码后的字节。字节通常从本地保存的原始邮件取；整封超过 `MAX_MESSAGE_BYTES` 的 IMAP 邮件正文以局部缓存存在时，延迟附件没有本地字节，改为按需只从服务器拉取该 MIME 段（`BODY.PEEK[<section>]`，单段上限 256 MiB）再解码；宿主改用 `attachment_content_streaming` 按块写盘（桌面另存为、Web 下载），该段载荷不再整块进入内存。邮件正文尚未下载时返回 `notFound`。附件 id 沿用详情里列出的 `<emailId>:<部件序号>`，只接受该邮件列出的非内联附件：正文、内联图片、容器部件、其他邮件的 id、格式不对或越界的 id 一律 `notFound`。返回字节前会再核对原始邮件仍是读取时的那一份，已删除或重新同步的邮件不会放出内容。
- `fileName` 由核心清洗，是单个路径分量：先解码发件方直接拼在明文后、MIME 解析器没有识别的 RFC 2047 编码字（单次调用只扫描一轮、不递归展开，不完整或无效的保持原样），再只取最后一段（`/`、`\` 都当分隔符）；`< > : " / \ | ? *`、控制字符以及能让扩展名视觉反转的文字方向控制符变为 `_`；去掉开头结尾的点和空格；Windows 设备名（`CON`、`NUL`、`COM1`……含带扩展名的 `NUL.txt`）前加 `_`；长度不超过 200 字节且在字符边界截断，保留扩展名；没有可用名字时用 `attachment`，并按声明的类型补常见扩展名。`mimeType` 只是发件人的声明，宿主不得据此决定打开或渲染方式，列表界面也不显示它。文本类附件由 MIME 解析器按声明的字符集转成 UTF-8，其他类型是传输解码后的原样字节。

桌面宿主的 `attachments_save` 接受单个附件 `{ emailId, attachmentId, prompt? }` 或 ZIP 选择 `{ emailId, attachmentIds, prompt? }`。ZIP 从一份本地原文快照读取非内嵌附件，清洗文件名，重名时添加序号，采用 Stored 格式，所选附件解码后合计上限 20 MiB。**请求里始终没有路径**；当 `!prompt` 且 `general.downloadDirectory` 可用且 `!general.askDownloadLocation` 时，宿主直接原子写入该目录并自动编号防覆盖（不覆盖已有文件、不穿过符号链接）；若配置的目录不存在或不可写，自动回退弹出系统保存对话框并在结果中标记 `fallbackFromMissingDirectory: true`。弹出保存对话框时，若默认目录有效会将其设为初始目录；用户输入的文件名没有扩展名时补上建议文件名的扩展名，补全后的名称已被占用则自动编号（对话框只确认过用户输入的名称）；写入仍走同目录临时文件原子重命名并拒绝符号链接与目录。返回值形如 `{ status: 'saved', revealToken?, usedDefaultDirectory, fallbackFromMissingDirectory }` 或 `{ status: 'cancelled' }`。Web 端不写入宿主可见的位置：浏览器下载由页面发起，客户端既不能选择目录，也无法得知文件最终落在哪里，因此只返回 `{ status: 'downloaded' }`，界面据此显示“已开始下载”而不是“已保存”，也不提供“在文件夹中显示”。前端凭不透明令牌调用主窗口命令 `attachments_reveal`（`{ token }`）在系统文件管理器中定位文件，绝不直接传递路径，也不自动执行附件。文件系统相关的错误统一为固定文案的 `storageUnavailable`，不带路径。桌面主窗口另提供只读二进制预览命令 `attachments_preview_image`（`{ emailId, attachmentId }`）与 `emails_preview_body_image`（`{ emailId, documentToken, source }`），由核心按像素解码并重编码为安全静态 JPEG/PNG 返回，供应用内大图灯箱通过 `blob:` 渲染，拒绝 SVG 与伪造扩展名文件。

服务器宿主将通过 HTTP 下载提供同一份内容：响应使用 `Content-Disposition: attachment` 与 `X-Content-Type-Options: nosniff`，内容类型一律 `application/octet-stream`，文件名用同一个清洗结果；该宿主尚未实现。

附件元数据和保存都只在正文下载后可用。列表里的 `hasAttachment` 在正文下载前来自邮件头估算（`multipart/mixed`、非文本单体或 `attachment` 处置都算有），所以估算可能偏多也可能偏少；正文下载提交的同一个事务里，它被改写为实际结果——存在任何非内联部件即为 true。已校正（正文为 ready）的邮件，之后邮件头同步在它被删除又重新出现时不会把它冲回估算值；没有下载过正文的邮件，仍用新邮件头的估算。因此“有附件”筛选对已打开过的邮件是准确的，对其余邮件只是估算。

### 已读与星标

`setFlag(emailId, flag, wanted)` 对应 `emails_set_flag`，`{ emailId, flag: 'read' | 'starred', wanted }`，返回 `'unchanged' | 'queued' | 'localOnly'`。先改本地：邮件在列表里立即显示新值，同时在同一个事务里记一条待同步变更，**不等服务器**。`unchanged` 表示已经是这个值；`queued` 表示稍后写回；`localOnly` 表示该文件夹的服务器不保存星标，这个星标只留在本机，是最终状态。只对可见邮件有效，已删除、不存在或已被新一代服务器取代的邮件返回 `notFound`。

**本地为准。** 一封邮件的某个标记只要还有未完成的变更（或是仅本机的星标），后台头部同步拿到的服务器值就不会覆盖它，否则刚点完的星标会闪回去；原始 `flags` 列表仍然跟随服务器。`EmailSummary.pendingChanges` 现在是真实值：存在尚未发出的变更时为 true，仅本机的星标不算。每封邮件的每个标记只保留最后一次操作。同一核心的多个会话按本地提交顺序生效。连续加星、取消、再次加星时，第一笔回执不能确认第三笔操作或消耗其重试次数。

**写回。** 每个账号有一个独立的写回任务，和头部同步并列，**用自己的连接**：同步连接用只读的 `EXAMINE`，写入需要 `SELECT`，两者不混用，同步的只读保证不变。它与同步走同一条账号路由与凭据信任检查（自定义代理失败不回退直连）。流程：`SELECT` 文件夹，读 `PERMANENTFLAGS`，核对服务器返回的 UIDVALIDITY 与本地一致（不一致说明文件夹被重建，UID 已不是同一封邮件，不写入），再用 `UID STORE` 逐封设置，且要服务器回报 flags 才算确认。RFC 3501 只建议（SHOULD）回报，Outlook 等服务器在标记本来就有（例如已在其他设备上读过）时不回报，所以没收到这封邮件的回报时再发一次 `UID FETCH <uid> (UID FLAGS)` 查服务器现在的标记，结果和想要的一致即算确认；查不到这封邮件、确认的是别的 UID、或标记仍不对，都当作没写成。只会发送 `\Seen` 和 `\Flagged` 两个标记。收到 NO / BAD（连接仍可用）的变更留在队列里，按 5 秒起指数退避重试，上限 10 分钟，单条失败 12 次后不再自动重试；用户新的操作会唤醒任务并重置计数。登录被拒或凭据不可信时停止，避免锁号。

**不支持星标的服务商。** 服务器的 `PERMANENTFLAGS` 不含 `\Flagged`（例如 2925），或从未声明、而 STORE 被拒绝时，将该文件夹记为不可存星标。本次领取且版本仍匹配的星标转为“仅本机”，后续新星标直接保存在本机，已读仍照常同步。核心通过 `mailx://flags` 事件（`FlagWriteBack { accountId, sent, localOnlyStars }`）告知宿主，前端据此提示用户一次；取消星标不提示。

**文件夹未读数。** 改已读 / 未读时，核心在同一个事务里给邮件所在文件夹的 `unread_count` 加减 1（只对已知的计数；未知计数保持未知，不凭空造数；不会小于 0；邮件值没变则不动；星标不影响它），所以侧栏和列表立刻一致，也没有额外请求。头部同步取得的服务器计数在该文件夹还有未发出的“已读”变更时**不覆盖**本地未读数，因为服务器此时数的还是旧状态，否则数字会先降后弹回；总数仍跟随服务器。变更确认后，下一轮同步自然取到服务器的数。不会再发出的变更不算“未发出”：失败满 12 次已停止自动重试的，以及邮件已不在服务器上的，都不再阻止采用服务器计数，否则未读数会永远停在本地值。

服务器计数来自各协议的文件夹摘要：IMAP 的 `STATUS (UNSEEN)`（或 `EXAMINE` 兼容路径同时返回的未读 UID）、Microsoft Graph 的 `unreadItemCount` 以及 Exchange EWS 的 `UnreadCount`。收件箱、归档和“其他”这类面向用户的文件夹，只要服务端报出未读数，IMAP 同步会执行一次普通的 `UID SEARCH UNSEEN`，Graph 与 EWS 也会执行有界（最多 500 封）的未读邮件过滤查询，以实际命中的邮件数校准该文件夹的 `unread_count`——服务端摘要计数虚高（例如已读过、已过期或含非邮件条目仍被计入）时，这个值可以比服务端摘要数**小**，同步会把文件夹的 `unread_count` 校到实测命中数，并在计数未变且 10 分钟内的静默轮次复用内存快照以避免额外请求。服务器拒绝未读搜索或过滤查询时保留服务端摘要数，其余流程照常。窗口外的历史未读（收件箱 / 归档 / 其他）与历史星标（收件箱 / 归档 / 已发送 / 其他）均按最新 500 封同步，超过 500 封时角标按服务端总量 / `@odata.count` 兜底。

**垃圾邮件、草稿、已发送与已删除的显示。** 垃圾邮件文件夹不显示数字，有未读时只显示一个圆点（`aria-label="有未读邮件"`）；垃圾邮件、草稿、已发送和已删除文件夹的未读数都不计入账号行，也不计入折叠父文件夹的汇总，折叠的父文件夹在其下有未读垃圾邮件时显示圆点以免被折叠藏起来。“全部收件箱”本来只汇总收件箱角色，不受影响。

**自动已读。** 前端在邮件详情显示出来之后才把它标为已读，只经过列表而没打开的邮件保持未读；已读、有待同步变更的邮件不处理。界面按钮作用于当前打开的邮件，列表多选时作用于所选邮件（见“批量处理”）；共享工具层另提供最多 50 封的批量已读 / 星标操作，分别报告每个字段的写回结果。

### 删除

`deleteEmails(emailIds, confirmedPermanent)` 对应 `emails_delete`，`{ emailIds, confirmedPermanent }`，返回 `EmailDeletion { batchId, undoUntil, permanent }`；`undoDelete(batchId)` 对应 `emails_undo_delete`，`{ batchId }`。两者只开放给主窗口。

- **先隐藏、后执行。** 调用成功时邮件已从列表、计数、搜索和详情中消失（详情返回 `notFound`），服务器操作在 `undoUntil`（RFC 3339，UTC，当前为调用后 5 秒）之后才由写回任务执行。前端的撤销 Toast 应在 `undoUntil` 时关闭。
- **去向。** 不在“已删除”中、且账号有可选的 Trash 文件夹 → 移到 Trash，`permanent=false`；已在 Trash 中或账号没有 Trash → 永久删除，`permanent=true`。永久删除必须传 `confirmedPermanent: true`，否则整批拒绝并返回 `confirmationRequired`，不隐藏任何邮件；前端应在删除前弹出确认框，收到该错误时同样补问。
- **撤销。** 写回任务开始执行前可以整批撤销，邮件原样恢复；开始后返回 `alreadyDeleting`；批次已完成或已退回返回 `notFound`。
- **输入。** `emailIds` 去重后为 1 到 500 个，否则 `validation`；任一邮件不可见、已在删除中或来自旧的 UID 世代，整批返回 `notFound`。本机已发送副本不是服务器邮件，仍用 `outbox_remove_local_copy`。
- **结果事件。** 写回任务每轮有删除完成或退回时，主窗口收到 `mailx://deletions`：`MessagesDeleted { accountId, deleted, givenBack }`。前端据此刷新列表；`givenBack > 0` 表示有邮件未能在服务器上删除（服务器缺少 `UIDPLUS` / `MOVE`、UIDVALIDITY 变化、Trash 消失或多次被拒），已恢复显示，需要提示用户。
- 未读数：隐藏的未读邮件立即从所在文件夹的 `unread_count` 中扣除，撤销或退回时加回；期间头部同步不以服务器计数覆盖。
- 服务器命令、降级规则与已知限制见[邮件同步](../architecture/mail-sync.md#已实现删除邮件自动测试覆盖经-macos-用户手测)。

### 移动到文件夹

`moveEmails(emailIds, targetFolderId, partial?)` 对应 `emails_move`，`{ emailIds, targetFolderId, partial }`，返回 `EmailMove { batchId, undoUntil, undoable, serverCopiesGone, skippedIds }`；`undoMove(batchId)` 对应 `emails_undo_move`，`{ batchId }`。两者只开放给主窗口。

- **先显示、后执行。** 调用成功时邮件已出现在目标文件夹（列表、计数、详情中的 `folderId` 都是目标），`emailId` 不变；服务器移动在 `undoUntil`（调用后 5 秒）之后由写回任务执行。
- **目标。** 同一账号、同一邮箱来源中可选的文件夹，不能是草稿角色，也不能是邮件当前所在的文件夹；否则 `validation`，目标不存在为 `notFound`。
- **服务器文件夹与本地文件夹。** 目标是服务器文件夹时，账号必须支持服务器移动（IMAP、Exchange EWS、Microsoft Graph）。目标是本账号自己的本地文件夹（本机容器的文件夹，或 POP3 账号的本地「已发送」「已删除」）时立即移动，不排队：在同一事务内从目标 `folder_seq` 重铸 `uid`（`uid_validity = 1`），保持 `messages.id`，把 `sync_link_state` 置为 `detached`，更新两个文件夹的计数，并按需写入 `pop3_uidl_state.deleted_locally_at`。此时返回 `undoable = false`，`undoUntil` 为执行时刻，前端不显示撤销。IMAP / Exchange / Graph 账号的本地文件夹（若有残留）返回 `unsupported`。
- **POP3 移回收件箱。** POP3 账号没有服务器文件夹，唯一的服务器文件夹是远端 Inbox；目标为该账号远端 Inbox 时走专门的恢复路径，立即完成、不排队：从 Inbox 的 `folder_seq` 重铸 `uid`（`uid_validity = 1`），保持 `messages.id`、正文、会话与搜索索引，重算两个文件夹的计数。`pop3_uidl_state` 中该邮件的行处于 `seen` / `fetched` / `body_skipped` 时清空 `deleted_locally_at` 并恢复 `linked`（下一轮与后续同步不重复拉取）；`delete_pending` 回退为 `fetched` 并恢复 `linked`；`delete_issued` / `deleted` / `gone` 或无账本行时保持 `detached`，邮件只在本地，`serverCopiesGone` 计入这些邮件的数量。POP3 的其它远端目标返回 `unsupported`。本机容器没有收件箱，不提供该动作。
- **输入。** `emailIds` 去重后 1 到 500 个，否则 `validation`；任一邮件不可见、正在删除或移动时整批 `notFound`（非 partial）；邮件不属于目标的账号为 `validation`。partial 语义同删除。服务器移动还会拒绝来自旧 `uid_validity` 世代的邮件；本地移动不依赖游标。
- **撤销。** `undoable = true` 时，执行开始前可整批撤销；开始后返回 `alreadyMoving`；已完成或已退回返回 `notFound`。服务器执行后不能撤销（后续规划）。本地移动没有撤销窗口。
- **结果事件。** 主窗口收到 `mailx://moves` 的 `MessagesMoved { accountId, moved, givenBack, pending, unresolved }`。`moved`、`givenBack` 仅统计本轮已提交的确认和退回。`pending`、`unresolved` 表示待核验和未解决项的变化，单独变化也会触发刷新。事件可以丢失或重复，批次结果以持久摘要的最新版本为准。本地移动不产生该事件。
- 移动中的邮件不能删除、归档或再次移动；已读与星标照常修改，落地后写回到新位置。规则与服务器命令见[移动邮件到文件夹](../architecture/mail-move.md)。

### 移动结果与本地恢复

以下命令仅在主窗口开放，参数统一为 `{ request }`。Server 使用当前登录实例，移动桥接沿用共享分发，MCP 不增加工具。所有版本号用十进制字符串传递。批次键由 `accountId`、`batchId` 与 `version` 组成，原件键再加上原邮件的 `emailId`。命令重新校验当前来源和归属，失效或无权限的原件统一返回 `notFound`。

| 命令 | request | 返回与限制 |
| --- | --- | --- |
| `emails_move_batches` | `MoveBatchQuery` | 按更新时间和批次 ID 倒序返回 50 条摘要。首次传 `before: null`，后续沿用 `next`。各项互斥，计数和等于实际入队数。 |
| `emails_move_details` | `MoveDetailQuery` | 按批次版本返回仍在执行或核验的项目。首次传 `after: null`。完整性字段反映本地缓存记录，另存时校验文件。 |
| `emails_claim_move_notice` | `MoveBatchKey` | 仅当前版本首次领取成功返回 true。刷新、重连和重复通知不重复领取。 |
| `emails_recheck_move` | `MoveOriginal` | 新排入复核返回 true，合并请求返回 false。只查询元数据。 |
| `emails_save_move_original` | `SaveMoveOriginal` | 校验完整本地原文，保存到本机文件夹，返回独立副本 ID。响应丢失时用同一请求 UUID 重试。副本已移除返回 null，原件和其他关联保持不变。 |
| `emails_discard_move_flag` | `DiscardMoveFlag` | 仅放弃指定类型和操作版本的待同步意图，实际移除返回 true。 |
| `emails_clear_move_pin` | `MoveOriginal` | 用户确认后清除此原件的固定内容，保留其他引用和未同步意图。普通批量清理跳过该项。 |

核验明细的 `actionIds` 列出原件仍有关联的待办。解除一条关联时沿用 `mail_set_action_item_status`，提交 `{ emailId, itemId, status: "pending", moveBatch }`。带批次键时只允许解除该版本原件上已有的指定关联。普通请求不能修改隔离原件。删除草稿、发送成功或解除待办后重新检查保护条件。旧位置仍未知时继续隔离。

查看核验原件时在 `emails_prepare_body` 或 Web 正文准备请求中传 `moveBatch`（批次键）。邮件 ID 必须属于该批次的当前核验明细。沿用宿主隔离令牌和正文源，资源读取重新核对本地引用及版本。只展示已缓存的部分，禁用远图、翻译、邻信预取及普通正文回退。局部内容不能另存。

### 保存到本地文件夹

`saveEmailsToLocal(emailIds, targetFolderId, deleteOriginal)` 对应 `emails_save_to_local`，`{ emailIds, targetFolderId, deleteOriginal }`，返回 `LocalFolderSave { copiedIds, deletion, deletionFailed? }`；只开放给主窗口。

- **复制而非移动。** 每封邮件在目标本地文件夹产生一条新行（新 `messages.id`，`local_only` + `authoritative`），复用源邮件的 `raw_sha256` 正文与附件，原邮件保持不动；`copiedIds` 按输入顺序。
- **正文完整。** 源正文未缓存时先抓齐整封 RFC 5322 MIME 再复制；抓取失败整批返回错误且不落库。目标必须是可选的本机文件夹（不能是「已删除」），否则 `validation`；源已在同一本机容器时为 `unsupported`，应改用「移动到…」。
- **可选删除原信。** `deleteOriginal: true` 时复制成功后按删除流程把原邮件移入各自账号的「已删除」，返回的 `deletion` 带 `batchId`、`undoUntil` 与 `permanent`，撤销窗口内可用 `emails_undo_delete`；原邮件已在「已删除」时整批返回 `confirmationRequired`（那是永久删除，需要单独确认），复制也不会发生。
- **保存与删除分别报告。** 复制前核对位置、内容版本及原文文件。全部副本持久提交并重新验证可读后，在删除事务内复核原件、目标副本和删除条件。位置变化、进入废纸篓或删除入队失败时保留已提交的 `copiedIds`，返回 `deletion: null` 与 `deletionFailed: true`。界面提示核对副本，保留原件，不自动重试。
- **两个独立入口。** 右键菜单、阅读区工具栏（位于 `···` 更多菜单内）与多选工具栏分别提供「移动到…」与「保存到本地文件夹…」，本机容器内的邮件只提供移动。
- **Web 宿主 HTTP 端点。** `folders_create`、`folders_rename`、`folders_delete`、`folders_empty`、`folders_role_overrides_get`、`folders_role_overrides_set`、`folders_preferences_set`、`folders_offline_status`、`folders_offline_estimate`、`folders_offline_download`、`folders_offline_retry`、`folders_offline_clear`、`folders_offline_clear_all`、`folders_offline_storage`、`folders_pinned_reorder`、`folders_reorder`、`folders_order_reset`、`folders_create_local`、`folders_rename_local`、`folders_delete_local`、`emails_save_to_local` 与 `local_import_undo` 经 `/api/v1/rpc/{command}` 走共享 `mailx-host-rpc`；文件导入导出由 `mailx-server` 的 3 个专用端点承担（需已登录会话，写接口校验 `Origin` 与 `X-CSRF-Token`，资源按当前实例的邮件库查询）：

| 端点 | 方法与输入 | 成功响应与边界 |
| --- | --- | --- |
| `/api/v1/folders/{id}/import` | `POST` `multipart/form-data`（字段 `files`，仅限用户创建的本地文件夹） | 流式写入实例邮件目录下的批次临时目录并清理，返回 `ApiResult<LocalImportReport>`；最多 100 个文件（`MAX_IMPORT_FILES`），总请求体上限 64 MiB |
| `/api/v1/emails/{id}/export` | `GET` | `message/rfc822` 原文 `.eml` 附件下载，带 `nosniff`、`private, no-store` 与安全 `Content-Disposition` |
| `/api/v1/folders/{id}/export` | `GET`，支持本地和可选中的在线文件夹 | `application/mbox` 流式导出正文已完整落盘的邮件。在线文件夹先调用 `folders_export_mbox` 补齐内容，核对跳过项，在返回 `ready` 后发起下载。 |

### 自托管 Web 附件转存

主站 `/api/v1/attachment-exports` 下的实例专属 HTTP 接口。认证、Origin、CSRF 与其他 Web 写操作一致，JSON 请求最多 64 KiB。响应沿用 API 信封，转存业务错误的 `code` 为 `attachment_export`，`field` 为错误类型。下表为相对路径。

Linux 和 macOS 目标提供下表接口，包括在 Windows 宿主机上运行的 Linux 容器。其他目标（含 Windows 原生 Server）只提供经过会话验证的 `GET /settings`，返回 `supported: false`，Web 隐藏转存入口。

支持转存时，`mounted` 表示服务能否打开转存根目录并通过路径检查。本地目录、容器卷和网络共享目录使用同一判断。启用前另行检测所选目录。若目标目录不支持无覆盖改名，检测和启用请求返回 HTTP 503 与 `field: unsupported`，原设置不变。

| 方法和路径 | 输入与结果 |
| --- | --- |
| GET、PATCH `/settings` | 读回 `settings, mounted, problem`。修改传 `revision, enabled, folder, independent`，folder 为目录 ID。版本冲突返回 409。 |
| GET、POST `/directories` | 查询传 `id, name, offset`。空 ID 表示根，名称仅过滤当前层。返回 `items, trail, hasMore`，每页 20 个目录，层级和目录均含 ID 与相对路径。浏览只读，未登记的目录 ID 仅在当前实例进程的有限缓存中有效，失效后需重新浏览。保存设置、收藏、创建目录或提交任务会登记所选目录。创建传 `parent, name`，限单级目录。转存或删除仍然保留的名称返回 409，文件操作繁忙时返回 `busy`。POST `/directories/test` 传 `id` 测试发布并返回 `hardLinks`。 |
| GET `/directories/favorites`、PUT 或 DELETE `/directories/{id}/favorite` | 收藏列表返回 `id, path, problem`。增删仅改变当前实例收藏，失效目录可取消收藏。 |
| POST `/jobs` | `requestId` 为 UUID，另传 `revision, emailId, attachmentIds`。省略 `folders` 跟随默认目录，显式传入时限 1 至 32 个不同目录，最多 1000 个保存位置。同一请求号携带不同内容返回 409，接受后返回 `id`。响应不明时按原请求号读取详情，仅在用户确认后按原号和原参数重试。 |
| GET `/jobs/summary` | `active` 为未结束任务数，`attention` 为包含等待或失败位置的可见任务数，按任务去重。`latest` 为最新任务 ID，无任务时为 null。 |
| GET `/jobs` | 可选 `cursor, group, status, hidden, account, folderId, folder, name, migration, since, until`。按创建时间及同秒入队顺序倒序，`group` 可选 `active, attention, finished, shelved`，`hidden=true` 单独查已移出。目录 ID 精确匹配，名称匹配附件原名、安全名或实际目标名。返回 `items, next, hasMore, accounts, attention`，每页 20 个任务，下页传回 `next`。`attention` 统计应用邮箱、目录、文件名、位置状态、日期和类型筛选后仍有等待或失败位置的可见任务数，按任务去重，忽略 `cursor, group, hidden`。`group=attention` 要求同一保存位置同时匹配筛选条件和等待或失败状态。`group=shelved` 同样要求匹配位置已搁置。每个任务统计所有位置，含 `cancelling, shelved, unverified, cancellable, fallback` 等数量。 |
| GET `/jobs/{id}` | 传可选 `after`（上页末明细 ID）和 `status`，返回 `job, items, hasMore`，每批 50 个位置。明细包含 `id, attachment, originalName, base, name, path, folder, status, kind, error, location, oldPath, oldName, source, cancellable, unverified, canShelve`。`originalName` 仅供展示和检索，邮件未提供原名时使用安全名 `base`。`status` 筛选接受 `queued, running, waiting, done, failed, cancelled, cancelling, shelved, unverified, active, attention`。`kind` 可为 `copy, link, existing, fallback`。待核验重试先核实实际编号目标。 |
| POST `/jobs/{id}/cancel`、`/jobs/{id}/retry` | JSON 对象 `{}` 操作整个任务，`itemIds` 指定本任务的明细 ID，要求非空且不重复。仅取消尚能安全取消的位置或重排失败位置，返回 `id, changed, skipped`。有效选择无适用项时 `changed` 为 0，停用转存后重试返回 409。已登记写入的位置进入 `cancelling`，核对并清理临时文件后才变为 `cancelled`。目录被替换时清理转为失败，保留取消意图，重试只继续清理。 |
| POST `/jobs/{id}/shelve`、`/jobs/{id}/unshelve` | 必传非空且不重复的 `itemIds`，均须属于本任务。带发布记录的失败或等待位置，以及带中断写入记录的失败位置可搁置，以 `canShelve` 为准。搁置保留记录，停止自动处理及提醒。恢复到 `failed` 和 `unverified`，由用户手动重试。返回 `id, changed, skipped`。 |
| POST `/jobs/batch` | `ids` 为 1 至 20 个不同任务 ID，`action` 为 `retry, cancel, hide, restore`。按任务返回 `id, changed, skipped`，重试和取消按位置计数，移出和恢复按任务计数。含未完成、待核验或已搁置位置的任务不可移出。移出保留任务、请求号和文件。 |
| GET `/migrations/{id}/cleanup-candidates` | 返回该迁移全部符合条件的旧位置 `id, label`，独立于详情翻页。删除时重新核验。 |
| GET `/files` | 可选 `offset, account, folder, folderId, locationId, name, since, until`，任务和文件时间范围均为 Unix 秒，左闭右开。目录及位置 ID 精确匹配。返回 `items, accounts, hasMore`，每页 20 个位置，只读记录，返回 `checked=false, shared=null`。邮箱选项包含 `id, name, local`。 |
| POST `/files/verify` | 传 `id`，返回同 GET `/files` 的单个核验结果。`checked=true` 表示检查已执行，结合 `problem` 判断结果。正常位置成功时 `shared` 表示当前硬链接数大于 1。删除中断时 `recovery` 为 `staged, original, missing, blocked` 之一，分别表示已隔离、在原位、两处均缺失和无法确认。 |
| POST `/migrations/preview`、`/migrations` | 预览传 `revision, folder, independent`，返回有效数量、字节、跳过项与 `token`。提交传 `destination`（同预览参数）、`requestId, token`，核对后原子切换并排队。 |
| POST `/files/preview-delete` | 传入当前选中的 `ids`，最多 20 个。`last` 列出在所选位置以外无法核实其他完好副本的记录 ID。`interrupted` 列出上次删除中断的记录 ID。 |
| POST `/files/delete`、`/migrations/{id}/cleanup` | `ids` 为位置 ID 数组，`proof` 包含 `password` 和可选 `totpCode`。普通删除最多 20 项，另传预览的 `last` 和 `interrupted` 数组，后者省略视为空。若出现未经确认的最后位置或中断列表变化，返回 409 和 `field: review`，整批未删除，需重新预览并确认。迁移清理最多 1000 项，仅限本次成功迁移的旧默认位置，新位置必须仍有效。复验后逐项返回 `id, error`。 |
| POST `/files/{id}/restore` | 仅传新的 `proof`，恢复一个中断位置。复验原位或将隔离文件移回未占用的原名，无文件和身份不符时拒绝。返回包含一项 `id, error` 的数组。 |

SSE 的 `attachment-export` 事件仅触发重查，`settings: true` 提示更新设置和收藏，`files: true` 提示复核保存位置。浏览器在事件流首次接通和重连时补读。在途读取和翻页完成后合并处理期间收到的通知，启动页尚无事件流时轮询设置与任务。

### 归档（本机与服务器模式）

`archiveEmails(emailIds)` 对应 `emails_archive`，`unarchiveEmails(emailIds)` 对应 `emails_unarchive`，参数均为 `{ emailIds, partial? }`，返回 `ArchiveOutcome { processedCount, changedCount, undoToken, skippedIds }`（无变化时 `undoToken` 为 `null`）；`migrateLocalArchives(scope?)` 对应 `emails_migrate_local_archives`（`{ accountId?, accountIds? }`，二者互斥；`accountIds` 用于空间 Profile 下的统一归档视图隔离，经 `host-rpc` 由主窗口、`server` 与 `mobile-ffi` 共享），返回 `MigrateLocalArchivesOutcome { movedCount, remainingCount }`。

- **策略路由。** 根据全局 `mail.archiveMode` 与单账号覆盖 `mail.accountArchiveModes` 决定各账号生效模式：
  - **`local`（默认）**：沿用纯本机归档语义（写入 `message_archives`，只改本机收件箱显示，不向服务器发任何命令）。
  - **`server`**：收件箱邮件归档时，若账号存在可选服务器归档目标（`serverArchiveTarget`，标准 IMAP / EWS / Graph 使用 `role = 'archive'`，Gmail 通过服务商兼容层自动定位 `\All` / `\AllMail`），按源文件夹排队写入 `message_moves`（普通操作 5 秒撤销窗口，内置 AI 为 60 秒，收信规则立即到期）；若账号暂缺服务器归档目标（或为 POP3 / 本地容器），自动回退为本机归档。取消归档（`emails_unarchive`）同时支持本机归档键恢复与将处于服务器归档目标文件夹中的邮件移回该账号的远端收件箱（同样排队写入 `message_moves` 并带撤销窗口）。`emails_archive_category` 与收信规则的 `skipInbox` 动作均遵循同一生效归档策略。
- **范围与输入。** `emailIds` 去重后为 1 到 500 个，否则 `validation`；归档仅接受可见收件箱邮件，取消归档接受已本机归档的收件箱邮件以及处于账号服务器归档目标中的可见邮件（均不含本机已发送副本 `localOnly`、正在删除或正在移动的邮件）。非 `partial` 模式下任一目标不可处理则整批返回 `notFound` 且不改状态；重复归档已归档邮件不报错。
- **统一撤销。** `ArchiveUndoRegistry` 的撤销回执同时记录本机归档键与本次入队的服务器移动批次 `move_batch_ids`；调用 `emails_undo_archive` 时先原子核对所有 `move_batch_ids` 均尚未开始写回，再一并取消移动批次并恢复本机归档状态（若任一服务器移动已开始写回则返回冲突错误，不做半拉子恢复）。
- **旧本机归档迁移。** `emails_migrate_local_archives` 将处于 `server` 模式且具备服务器归档目标的账号（传 `accountId` 或 `accountIds` 时限定对应账号范围，二者不可同时传入）中现存的本机归档收件箱邮件（单次最多 500 封）在单事务内排队移至服务器归档目标；在途移动期间原 `message_archives` 记录会被列表查询自动隐藏并在服务器落地（`finish_landing`）时原子清理，若移动被取消或失败回退则无损保留原本机归档状态。返回本次入队数 `movedCount` 与剩余待迁移数 `remainingCount`。
- **列表与服务器归档视图。** `EmailListQuery.archive`（`exclude` / `only` / `include`）继续控制本机归档筛选，`EmailSummary.archived` 仍严格表示本机归档（不因邮件位于服务器归档文件夹而置 `true`）。服务器归档视图改由 `EmailListQuery.serverArchive: true` 查询：当选定账号范围内存在采用 `server` 归档模式且具备 `serverArchiveTarget` 的账号时，工作台归档视图默认展示 **服务器** 归档内容（含 Gmail `\All` 去重后的归档邮件）；当范围内同时存在旧本机归档或 `local` 模式账号时显示 **本机 / 服务器** 切换，存在可迁移旧本机归档时展示一键迁移提示。侧栏归档入口的未读数和“全部标为已读”仍只针对本机归档。
- **未读数与身份。** 本机归档的收件箱未读扣减（`Folder.unreadCount` / `archivedCount` / `archivedUnreadCount`）及账号/来源绑定规则不变；服务器归档移动期间由 `message_moves` 实时调整源/目标未读数并在落地后与服务器同步收敛。见[邮件同步](../architecture/mail-sync.md#已实现本地归档仅本机自动测试覆盖经-macos-用户手测)与[移动邮件到文件夹](../architecture/mail-move.md)。

### 延后提醒（仅本机）

`snoozeEmails(emailIds, snoozedUntil, partial?)` 对应 `emails_snooze`，`unsnoozeEmails(emailIds, partial?)` 对应 `emails_unsnooze`，`undoSnooze(undoToken)` 对应 `emails_undo_snooze`，`acknowledgeSnooze(emailIds)` 对应 `emails_acknowledge_snooze`；均只开放给主窗口，返回 `SnoozeOutcome { processedCount, changedCount, undoToken, skippedIds }`。延后**仅在本机生效，不改动服务器文件夹或 `\Seen` 已读状态**。

- **范围与互斥。** 仅收件箱角色（`inbox`）中的可见非本机副本邮件可延后，且 `snoozedUntil` 必须是晚于当前时间的 RFC 3339 时间戳。延后已归档邮件会清除其归档记录（撤销时一并恢复）；归档、移动或删除会清除对应延后记录。同一会话收到更新的收件箱回复时，同会话内兄弟收件箱邮件的活跃延后自动解除。
- **列表与计数。** `EmailListQuery.snooze`：`exclude` 隐藏活跃延后邮件，`only` 仅列活跃延后邮件并按 `snoozedUntil` 升序排列，`include` 两者都列；缺省除全文搜索外为 `exclude`，搜索缺省为 `include`。`Folder.unreadCount` 扣除活跃延后的未读邮件（同步更新 OS 应用图标未读角标），`Folder.snoozedCount` / `snoozedUnreadCount` 仅在大于 0 时返回。
- **到期唤醒与不跳位。** 后台 `SnoozeManager` 在启动时及每个到期点唤醒 `snoozed_until <= now` 的记录：清空 `snoozed_until`、记录 `awakened_at` 并保留 `reminder_dismissed = 0`，发送 `MailStateChanged(kind: "snoozeAwakened")` 与 `CoreEvent::SnoozeDue`（桌面端转发为 `mailx://snooze-due` 并按通知设置合并派发系统通知）。收件箱按 `MAX(received_at, awakened_at)` 排序，使到期邮件浮到“今天”顶部但保留原始 `receivedAt`；打开或标记邮件调用 `acknowledgeSnooze` 消除 `snoozePending` 提示而不清除 `awakened_at`，确保邮件不会跳回旧日期位置。

### 暂放（仅本机）

`setAsideEmails(emailIds, partial?)` 对应 `emails_set_aside`，`unsetAsideEmails(emailIds, partial?)` 对应 `emails_unset_aside`，`undoSetAside(undoToken)` 对应 `emails_undo_set_aside`（由 `host-rpc` 统一分发，主窗口、`server` 与 `mobile-ffi` 共用），返回 `SetAsideOutcome { processedCount, changedCount, undoToken, skippedIds }` 并广播 `MailStateChanged(kind: "setAside" | "unsetAside" | "undoSetAside")`。暂放**仅在本机生效，不改动服务器文件夹或 `\Seen` 已读状态，也不设提醒时间**。

- **范围与互斥。** 仅收件箱角色（`inbox`）中的可见非本机副本邮件可暂放。暂放与本机归档（`message_archives`）和延后（`message_snoozes`）互斥：暂放已归档或已延后的邮件会清除原状态（撤销时一并恢复）；归档、延后、移动或删除会清除对应暂放记录（归档与延后的撤销同样对称恢复原暂放状态）。
- **列表与计数。** `EmailListQuery.setAside`（`SetAsideScope`）：`exclude` 隐藏暂放邮件，`only` 仅列暂放邮件，`include` 两者都列；缺省除全文搜索外为 `exclude`，搜索缺省为 `include`。`Folder.unreadCount` 扣除暂放中的未读邮件（同步更新应用图标未读角标），`Folder.setAsideCount` / `setAsideUnreadCount` 仅在大于 0 时返回；`EmailSummary.setAside` 与 `SelectedEmail.setAside` 在邮件处于暂放状态时返回 `true`。`MarkReadScope` 支持 `{ kind: 'setAside', accountId: string | null }`，同时收件箱的 `folder` / `account` / `unifiedRole: inbox` / `inboxCategory` 全部标已读与分类批量归档均排除暂放邮件。`SwipeAction` 新增 `setAside`。

### 本地邮件标签（仅本机）

`listMailTags()` 对应 `tags_list`，`createMailTag(request)` 对应 `tags_create`，`updateMailTag(request)` 对应 `tags_update`，`deleteMailTag(id)` 对应 `tags_delete`，`reorderMailTags(tagIds)` 对应 `tags_reorder`，`setEmailTags(request, partial?)` 对应 `emails_set_tags`（由 `host-rpc` 统一分发，主窗口、`server` 与 `mobile-ffi` 共用）。标签**仅保存在本机，不改动邮件服务器**。

- **模型与校验。** `MailTag { id, name, color, sortOrder, unreadCount, totalCount, createdAt, updatedAt }`；名称去首尾空白后 1–64 字符、不含控制字符且跨标签按 Unicode 小写唯一（重名返回 `conflict`）；颜色为 `#rrggbb` 十六进制（复用账号 8 色板）。删除标签只移除标签及绑定记录，绝不删除邮件。
- **跨账号绑定、多标签筛选与同步。** `emails_set_tags` 接受去重后 1–500 个邮件 ID（支持普通同步邮件、本地文件夹邮件与 `local-sent:` 本机已发送副本）、`addTagIds` 与 `removeTagIds`，返回 `SetEmailTagsOutcome { processedCount, changedCount, skippedIds }` 并广播 `MailStateChanged(kind: "tags")`。`EmailSummary.tagIds` 与 `SelectedEmail.tagIds` 按标签 `sortOrder` 排列。`EmailListQuery.tagId` 按单个标签筛选，`EmailListQuery.tagIds`（最多 20 个去重规范 UUID，与 `tagId` 合并按交集 AND 语义过滤）支持多标签组合筛选跨账号可见邮件（标签视图包含收件箱、已归档、延后、普通文件夹、已发送及本机已发送副本，排除垃圾邮件、废纸篓与已屏蔽发件人；`listMailTags` 的 `unreadCount` / `totalCount` 与该视图口径一致）。`MAIL_TAG`（标签定义）与 `MESSAGE_TAG`（按可移植账号与 RFC `Message-ID` 绑定的非本机邮件标签关联，支持同步与 tombstone 删除）均归属端到端加密同步与 `.mailxbak` 备份的 `organize` 分类。
- **整理撤销与同步。** 分类回执的 `previousOverrides` 项和助手标签回执携带 `undoVersion` 十进制字符串。分类撤销原样回传对应项，标签撤销通过 `emails_set_tags` 传回该版本和原始 ID。位置对应的整理键已变或同一项已被修改时返回 `conflict`。普通标签编辑省略版本。同步和备份仍只交换能唯一往返的账号、信头与标签，服务商编号仅在本机使用。歧义、缺失或换源时挂起，暂不导出不生成删除记录。
- **按标签全部标为已读。** `MarkReadScope` 新增 `{ kind: 'tag', tagId }`，在单一事务中将匹配标签视图口径的未读非本机副本邮件标为已读并排队写回服务器。

### 批量处理（主窗口）

邮件列表的多选操作复用上面的删除与归档命令，另加批量标记与“全选”查询。均只开放给主窗口；共享工具层（MCP）的整批校验语义不变。

- **跳过不可处理的邮件。** `emails_delete`、`emails_archive`、`emails_unarchive` 新增可选参数 `partial: boolean`（缺省 false，即原来的整批语义）。为 true 时，不可处理的邮件（不可见、已在删除中、来自旧 UID 世代；归档时还包括非收件箱邮件和本机已发送副本）被跳过，其余照常处理，跳过的 id 按输入顺序放进结果的 `skippedIds`；全部被跳过时返回 `notFound`，不改任何状态。`EmailDeletion` 与 `ArchiveOutcome` 新增 `skippedIds: string[]`，非 partial 调用恒为空数组。删除的撤销批次与归档的撤销回执只包含实际处理的邮件。partial 删除中只要有一封需要永久删除而未传 `confirmedPermanent: true`，仍整批返回 `confirmationRequired`。
- **批量标记。** `setFlags(emailIds, flag, wanted)` 对应 `emails_set_flags`，`{ emailIds, flag: 'read' | 'starred', wanted }`，`emailIds` 去重后 1 到 500 个，否则 `validation`。返回 `FlagBatchOutcome { results: [{ emailId, outcome: 'unchanged' | 'queued' | 'localOnly' | 'failed', code }] }`，按输入顺序逐封报告（重复 id 只报一次），`code` 仅在 failed 时为错误码（如 `notFound`）；一封失败不影响其他邮件。本机已发送副本报告为 failed（`notFound`）。
- **按范围全部标为已读。** `markScopeRead(scope)` 对应 `emails_mark_scope_read`（仅主窗口允许），`{ scope: MarkReadScope, accountIds?: string[] | null }`，不受单次 500 封选择上限限制，在单一事务内把匹配范围内已同步且可见的未读邮件标为已读，立即更新文件夹未读数并排队写回服务器，同时消除命中邮件的延后到期提醒标记，返回 `MarkScopeReadOutcome { changedCount }` 并广播一次 `mailx://mail-state-changed`（`kind: 'flags'`）。`MarkReadScope` 支持五种范围：`{ kind: 'folder', folderId }`（递归包含子文件夹，含 `\Noselect` 容器下的可选子文件夹；收件箱排除本机已归档和活跃延后邮件；草稿与已发送返回 `validation`；显式指定垃圾邮件或已删除时仅标该文件夹树）、`{ kind: 'account', accountId }`（该账号下除垃圾邮件、已删除、草稿、已发送与活跃延后外的所有普通文件夹及本机已归档未读）、`{ kind: 'archived', accountId: string | null }`（单个或全部账号的本机已归档未读）、`{ kind: 'unifiedRole', role }`（跨账号统一视图，仅允许 `inbox`、`archive`、`junk`、`trash`）、`{ kind: 'inboxCategory', category: MailCategory, accountId: string | null, focusedOnly?: boolean }`（单个或全部账号收件箱中该有效分类的未读邮件；`focusedOnly: true` 时仅处理被折叠的非主列表邮件，用于主列表分类汇总行的右键清理）。
- **按分类批量归档。** `archiveInboxCategory(request)` 对应 `emails_archive_category`（主窗口、`server` RPC 与 `mobile-ffi` 一致支持），参数 `ArchiveInboxCategoryRequest { category: MailCategory, accountId?: string, accountIds?: string[] | null, focusedOnly?: boolean }`，拒绝未知字段；按各账号生效归档策略处理匹配收件箱分类的全部可见邮件（`server` 模式且有归档目标时排队移动，否则本机归档），返回带 `undoToken` 的 `ArchiveOutcome` 并支持 `undoArchive(undoToken)` 撤销。`focusedOnly: true` 仅归档主列表中被折叠的邮件，`focusedOnly: false` 归档分类子视图中的全部可见邮件。
- **全选。** `selectEmails(query)` 对应 `emails_select`，`{ query: EmailListQuery }`，返回 `EmailSelection { items: SelectedEmail[], truncated }`：与 `emails_list` 相同条件和顺序（最新在前）下的前 500 封，忽略 `limit` 与 `cursor`；`truncated` 表示还有更多。`SelectedEmail` 为 `{ id, accountId, folderId, isRead, isStarred, archived, localOnly }`，只用于判断按钮状态和确认永久删除，不含主题、地址和正文。

标记已读与分类归档的 `accountIds` 会和原有文件夹或单账号条件取交集。省略或传 `null` 保留原有范围，空数组处理零封邮件。`listMailTags(accountIds?)` 保留标签定义，使用相同的账号范围计算数量。

### 邮件概况（主窗口，「此刻」页面使用）

[此刻页面](../architecture/now-page.md#4-内容统计层无需-ai)的统计层由 core 一次只读查询提供，前端不自行拼装多处数据。

| MailxClient 方法 | Tauri 命令与参数 | 核心入口 | 成功结果 |
| --- | --- | --- | --- |
| `getMailOverview(query)` | `emails_overview`，`{ query: MailOverviewQuery }` | `MailxCore::mail_overview`（`core/src/app/overview.rs`） | `MailOverview` |

- **参数。** `MailOverviewQuery { since: string | null, dayStarts?: string[], accountIds?: string[] | null }` 拒绝未知字段。`accountIds` 为空数组时统计零个账号，省略或传 `null` 时统计所有账号。所有计数、排序及条数限制都在筛选账号之后计算。`since` 为 RFC 3339 时间（页面“上次查看时间”），规范化为 UTC 毫秒形式；不可解析返回 `validation`，`field` 为 `since`。`null` 表示不需要新邮件一节，`newMail` 返回空（`total` 为 0）；首次使用时统计起点（如本地今天零点）由调用方决定。验证码与附件的时间窗口以 core 的系统时钟为准，调用方不能指定“现在”。`dayStarts` 为本机最近 14 天每天零点（RFC 3339，升序，最后一个为今天零点，不晚于现在），由调用方按本机时区计算，core 不需要知道时区，夏令时当天为 23 或 25 小时；数量、格式、顺序不符或晚于现在返回 `validation`，`field` 为 `dayStarts`。省略时不返回 `activity`。
- **结果。** `MailOverview { newMail, starredUnread, priorityUnread, focusedUnread, categoryUnread, categoryUnreads, unreadSenders, verificationCodes, codeCandidates, recentAttachments, snoozes?, actionItems?, awaitingReplies?, activity?, generatedAt }`，`generatedAt` 为计算时 core 的时钟（RFC 3339）。
  - `focusedUnread?: EmailSummary[]`：聚焦收件箱主列表口径下最新的未读收件箱邮件（至多 6 封），供「此刻」页面在开启聚焦收件箱时展示高优先待处理邮件。
  - `categoryUnread?: CategoryUnreadCounts { notifications, newsletters }`：向后兼容的内置「通知」与「订阅」未读数汇总。
  - `categoryUnreads?: CategoryUnreadItem[]`（`{ category: MailCategory, unread }`）：按分类 `sortOrder` 排列的所有已启用非 `personal` 分类（含内置与自定义分类）的收件箱未读数，供「此刻」页面渲染动态分类未读胶囊。
  - `newMail: { total, accounts: [{ accountId, count }], latest: EmailSummary[], senders: OverviewSender[] }`：`since` 之后（不含等于）到达的收件箱邮件，所有账号；`accounts` 只列有新邮件的账号，按账号 id 排序；`latest` 为最新 5 封，最新在前。`senders` 按发件地址（ASCII 小写）汇总这些邮件（与 `total` 同一范围与过滤，已读的也算，不含本机归档），按封数从多到少、再按最近到达排序，最多 5 位；没有 `since` 时为空。
  - `OverviewSender { address, name, count, unsubscribe?, sampleAccountId? }`：`address` 为小写地址，`name` 为计入邮件中最近一封非空的显示名（来自发件人，不可信，按纯文本显示），`count` 为封数；`unsubscribe` 由 `messages.list_unsubscribe` 列解析出合法退订目标（无 `.eml` 读取），`sampleAccountId` 为对应账号 id（优先取携带 `unsubscribe` 的邮件所属账号）。
  - `unreadSenders: OverviewSender[]`：统一收件箱（不含本机归档）里按发件地址汇总的未读邮件，只列未读不少于 3 封的发件人，按未读从多到少、再按最近到达排序，最多 5 位；不依赖 `since`。「一键清理」据此显示；标为已读不需要新接口：页面用 `emails_select`（`folderRole: inbox`、`archive: exclude`、`unread: true`、`fromAddress`）取出该发件人的未读邮件 id（至多 500 封），再走既有的 `emails_set_flags` 批量写回，撤销则把同一批 id 标回未读。
  - `starredUnread`：星标且未读的邮件数，范围同星标视图（含本机归档，不含垃圾邮件与已删除）。收件箱未读数来自文件夹树，这里不重复提供。
  - `priorityUnread`：来自优先发件人（`sender_rules.is_priority = 1`）的收件箱未读邮件数（不含本机归档、延后中与已屏蔽发件人）。
  - `verificationCodes: [{ emailId, accountId, folderId, from, code, receivedAt }]`：最近 15 分钟内收件箱邮件中由[验证码识别](../architecture/verification-codes.md)的 `detect(主题, 正文)` 返回唯一结果（`Found`）的，最多 3 条，最新在前。正文已缓存时用缓存的纯文本正文，否则用已保存的预览；从不为此下载正文。缓存正文超过识别预算（64 KiB）、歧义、未找到或识别出错的邮件静默跳过；最多检查最近 50 封。验证码不写日志，`OverviewCode` 的调试输出隐藏码值。
  - `recentAttachments: [{ email: EmailSummary, fileNames, attachments?: AttachmentSummary[] }]`：最近 7 天带附件（`hasAttachment`）的收件箱邮件，最多 5 封，最新在前；`fileNames` 与 `attachments` 为已下载正文中非内嵌附件的文件名与元数据（`id`、`filename`、`mimeType`、`size`，按部件顺序，每封最多 20 个），正文未下载时为空数组。文件名来自发件人，按纯文本显示。
  - `snoozes?: OverviewSnoozes { awakened: EmailSummary[], dueTodayCount, activeCount, nextDueAt }`：无到期唤醒且无活跃延后时省略；`awakened` 为至多 5 封到期未确认提醒的收件箱延后邮件，`dueTodayCount` / `activeCount` / `nextDueAt` 为当前账号范围内尚未到期的活跃延后统计。
  - `actionItems?: OverviewActionItem[]`（`{ email: EmailSummary, item: DetectedActionItem }`）：至多 6 条来自近 14 天可见收件箱的待处理日程（今日至未来 7 天）与待办，合并有界 L0 `.ics` 解析（至多 10 封已缓存且 `<= 2 MiB` 的邮件）与已缓存的 L2 AI 提取结果（至多 20 封），过滤已添加、已忽略与已取消项。
  - `awaitingReplies?: AwaitingReplyItem[]`（`{ email: EmailSummary, draftId? }`）：至多 5 封近 14 天内已读、个人分类、直接 `To:` 给自己地址/别名的收件箱邮件，排除自动发件地址、含退订头、同会话已有更新消息、发件箱已有回复及已标记「无需回复」的邮件；存在未发送回复草稿时附带 `draftId`。配套共享 RPC `emails_set_reply_dismissed`（`setReplyDismissed(emailIds, dismissed)`，仅主窗口、`server`、`mobile-ffi` 共用）写入或撤销本机 `message_reply_dismissals`（迁移 `0076`）。
  - `verificationCodes` 每项另带 `bodyState`，供页面向共用的验证码识别请求可复制结果。
  - `codeCandidates: [{ emailId, accountId, folderId, from, receivedAt, bodyState }]`：同一 15 分钟窗口内（同样只查最近 50 封）、主题通过 `verification_code::is_candidate_subject`（回复 / 转发主题不算）、但本次没有出现在 `verificationCodes` 的收件箱邮件，最新在前，最多 5 条，可见性与本机归档规则同其他概况查询。这是新邮件还没有预览和缓存正文时的情形：概况从不下载正文，页面把候选和 `verificationCodes` 一起交给共用的验证码识别（`allowFetch: true`，core 可为像验证码的主题下载正文），识别返回 `ready` 才显示为验证码。候选不带主题与正文，只含页面定位邮件所需的字段。
  - `activity?: { days: [{ start, received }], receivedLastWeek, receivedPreviousWeek, sentLastWeek, sentPreviousWeek, previousWeekComplete, topContacts: [{ address, name, count }], today: { received, unread } }`（仅在传入 `dayStarts` 时返回）：第 i 天为 `[dayStarts[i], dayStarts[i+1])`，今天为 `[dayStarts[13], 现在]`；前 7 天为第 0–6 天，近 7 天为第 7–13 天。`days` 为每天收到的收件箱邮件数，含本机归档。发信数与“已发送”视图同口径：已发送角色文件夹的邮件加未与服务器副本对上的本机已发送副本，对上后只算一次。`previousWeekComplete` 仅当每个账号都有收件箱，且每个收件箱和已发送文件夹的当前代际都完成过一轮未超同步上限的同步（游标 `history_complete`，迁移 0031，后续每轮进行期间保持不变）、同步窗口起点不晚于 `dayStarts[0]` 前一天时为真。`topContacts` 最多 3 人：近 7 天收到其来信数加你发给对方的邮件数（每封按收件人计，同一封中重复的地址只算一次），只算本机缓存中你发过信的地址，不含自己账号的地址，地址按 ASCII 小写合并，按数量、最近往来时间排序，`name` 为最近一次出现的显示名。`today.received` / `today.unread` 为今天收到的收件箱邮件（不含本机归档）及其中未读数。
- **范围与隔离。** 所有统计与 `emails_list` 走同一可见行条件：账号当前邮箱来源（`mailbox_source_id`）、文件夹当前 UIDVALIDITY generation、服务器上仍存在、未在本机删除、文件夹可选，且排除本地已屏蔽发件人（`sender_rules.is_blocked = 1`）的来信。“收件箱邮件”指收件箱角色文件夹中未在本机归档的邮件，垃圾邮件、已删除、已发送等其他角色不计入；本机已发送副本不参与。草稿、发件箱与同步问题已有各自接口，这里不提供。
- **代价。** 只读本地数据库、不访问网络、不改变已读或星标；每项都有上限，可在每次同步事件后调用。星标未读计数使用部分索引 `messages_starred_unread`（迁移 0030），未读发件人汇总使用部分索引 `messages_unread_by_sender`（迁移 0036）。命令只开放给主窗口，与 `emails_list` 相同的来源与启动 Ready 准入。
- **TypeScript。** 类型由 Rust 生成（`MailOverviewQuery`、`MailOverview`、`NewMailOverview`、`OverviewSender`、`AccountMailCount`、`OverviewCode`、`RecentAttachment`、`OverviewActivity`、`DayActivity`、`OverviewContact`、`TodayActivity`）；`mock-client` 按同样范围规则从模拟数据计算，验证码只认模拟数据自己的措辞。

### Web 复制待办文本

浏览器的 `copyActionItemText(input)` 先调用共享 RPC `mail_format_action_item_text`，参数为 `{ request: ActionItemExportInput }`。该命令仅返回核心层清洗和格式化后的纯文本。浏览器写入剪贴板成功后，通过 `mail_set_action_item_status` 提交 `{ emailId, itemId, status: "added" }`。服务端确认保存后，Web 客户端返回 `added`，阅读区据此更新本地显示。格式化或写入剪贴板失败时保留待办原状态。交互见[日程与待办](../architecture/action-items.md)。

### 联系人聚合（主窗口）

用户可以把某个发件地址，或共用通知地址下的某一位发件人（`address + senderName`）“聚合”：之后在收件箱和自定义文件夹（`role: other`）中，匹配该规则的邮件默认折叠成一行。自定义文件夹内按当前 `folderId` 分组，点开发件人行或主题行时保留该文件夹和筛选条件，用 `fromAddress` 和可选的 `fromSenderName` 限定发件人。直接查看联系人的往来邮件仍可跨文件夹。规则保存在本机 `contact_aggregations` 表（迁移 0026、0066、0080），对所有账号生效，同一地址下“整地址聚合”与“单发件人子聚合”互斥（设置整地址聚合时自动合并取代该地址原有单发件人子规则，设置单发件人子规则时自动移除该地址的整地址规则）。MCP 搜索通过 `fromAddress` 复用精确发件人筛选，但不使用界面的发件人聚合显示；接口见 [MCP 契约](mcp.md)。

- **折叠行。** `groupSenders: true` 且无 `text`、无 `fromAddress` 时，默认将匹配同一聚合规则的邮件折叠为一行，这一行就是通过本次查询全部条件的该规则最新一封邮件（`id`、主题、标记、`receivedAt`、预览均取自它），并带 `EmailSummary.senderGroup: SenderGroup | null`，`SenderGroup { address, senderName?, subject?, displayName?, customName?, total, unread }`（`address` 为规范化地址，`senderName` 仅在单发件人规则时存在，`displayName` 优先取 `customName`，其次取单发件人名或单发件人地址的最新发件人名，多发件人整地址规则未设自定义名时回退为 `address`；`total` / `unread` 为通过所有筛选条件的邮件数与其中未读数）。因此“未读”页只在组内有未读邮件时才显示折叠行，且行为其最新未读邮件。折叠行与普通行按 `(receivedAt DESC, id DESC)`（以其最新邮件为准）混排并共用同一游标，分页无重复、无遗漏，包括时间戳相同的情况。本机已发送副本从不折叠。
- **主题模式。** 新规则默认 `groupBySubject: false`，更新时省略则保留旧值。开启后仅在该规则内按去首尾 ASCII 空格的主题逐字分组，区分大小写和回复前缀，不按收件地址分组。仅两封以上返回带 `senderGroup.subject` 的汇总行。单封、空白及不合法主题保持普通行。展开时使用相同的账号、文件夹及筛选范围，传入 `fromAddress`、规则的可选 `fromSenderName` 和 `exactSubject`，不再折叠。`exactSubject` 须与 `fromAddress` 同传，去除首尾 ASCII 空格后不得全为空白、含控制字符或超过 998 个 Unicode 标量。
- **全选和选未读。** `selectEmails` 排除实际折叠的组，保留独立行。普通列表执行“选未读”时传入 `unread: true, selectUnreadOnly: true`，按原列表计算分组后仅选未读单封。在未读视图中全选则仅传 `unread: true`，先过滤再计算分组。
- **规则列表。** `listContactAggregations()` 对应 `contacts_list_aggregations`（无参数），返回 `ContactAggregation[]`，`ContactAggregation { address, name: string | null, senderName?, customName?, displayName?, multiSenderAddress?, groupBySubject?, messageCount, latestReceivedAt: string | null, createdAt }`：`messageCount` 为所有账号中命中该规则且在垃圾邮件和已删除邮件之外的可见邮件数（与联系人视图一致），按 `displayName` 不区分大小写排序。
- **设置规则。** `setContactAggregation(address, aggregated, options?)` 对应 `contacts_set_aggregation`，`{ address, senderName?, aggregated: boolean, customName?, groupBySubject?: boolean }`，返回被本次写入替换或移除的原规则列表 `SavedContactAggregation[]`（含 groupBySubject，供撤销恢复原规则、模式及自定义名）；地址校验同 `fromAddress`，`senderName` 与 `customName` 拒绝控制字符及超长内容（`customName` 最长 120 字符）。
- **重命名规则。** `renameContactAggregation(address, customName, senderName?)` 对应 `contacts_rename_aggregation`，`{ address, senderName?, customName?: string | null }`，更新或清空（留空 / `null`）已有聚合规则的本机 `customName`，返回更新后的 `ContactAggregation`；规则不存在时返回 `notFound`。
- **共用地址检测。** `inspectContactAggregation(address, senderName?)` 对应 `contacts_inspect_aggregation`，`{ address, senderName? }`，返回 `ContactSenderPreview { address, distinctSenderNames, distinctSenderCount, isSharedAddress, existingSubRuleCount, hasAddressRule }`，用于前端在聚合与“查看此联系人的邮件”时识别多发件人或共用通知代发地址，避免静默扩大范围。
- **TypeScript。** `EmailListQuery` 支持 `fromAddress: string | null`、`fromSenderName?: string | null`（必须与 `fromAddress` 搭配，否则 `validation`）与 `groupSenders: boolean`；`mock-client` 按同样语义实现。以上命令只开放给主窗口，参数拒绝未知字段。

### 发件人规则与自定义智能分类（主窗口 / 共享 RPC）

用户可在本机自由管理邮件分类（保留内置 `personal` / `notifications` / `newsletters` 并支持自定义分类），并为精确发件邮箱设置「优先」「已屏蔽」「自定义分类」与「在主列表中显示」；分类目录、单封手动覆盖与自动归类结果保存在 `mail_categories`、`message_category_overrides`、`message_assigned_categories` 表（迁移 0090），发件人规则保存在 `sender_rules` 表（迁移 0061、0062、0090），均只在本机生效、不改动服务器邮箱内容。

- **自定义分类共享命令（`host-rpc` 统一分发）。**
  - `listMailCategories(request?)` 对应 `categories_list`，参数 `{ request?: ListMailCategoriesRequest { accountId?, accountIds? } }`，按 `sortOrder ASC` 返回 `MailCategoryDef[]`（含 `id, isBuiltin, name, icon, color, sortOrder, enabled, foldInFocused, muteNotifications, autoRule?, inboxUnreadCount, inboxTotalCount, createdAt, updatedAt`）。
  - `createMailCategory(request)` 对应 `categories_create`，`{ request: CreateMailCategoryRequest { name, icon, color, foldInFocused?, muteNotifications?, autoRule?, applyToExisting? } }`，校验名称（1–64 字符、非保留 ID、不与现有分类重名）、16 种语义图标、`#rrggbb` 颜色；可选配置轻量自动归类规则（`CategoryAutoRule { sendersAndDomains, subjectKeywords, accountIds }`）并在 `applyToExisting: true` 时追溯重算当前收件箱邮件，返回 `MailCategoryDef` 并广播 `mailx://mail-state-changed`（`kind: 'categories'`）。
  - `updateMailCategory(request)` 对应 `categories_update`，`{ request: UpdateMailCategoryRequest { id, name?, icon?, color?, enabled?, foldInFocused?, muteNotifications?, autoRule?, applyToExisting? } }`；内置 `personal` 不可停用、不可折叠、不可静音或配置自动规则；停用分类时其下邮件在查询层自动回落至 `personal`。
  - `deleteMailCategory(id)` 对应 `categories_delete`，`{ id }`，仅允许删除自定义分类（内置分类返回 `validation`）；级联清理该分类的手动覆盖、自动归类记录并将关联的 `sender_rules.category_override` / `mail_rules.set_category` 置空，绝不删除邮件。
  - `reorderMailCategories(categoryIds)` 对应 `categories_reorder`，`{ request: { categoryIds } }`，调整显示顺序（`personal` 始终固定首位）并返回排序后的 `MailCategoryDef[]`。
  - `setEmailsCategory(request)` 对应 `emails_set_category`，`{ request: { emailIds, category: MailCategory | null } }`（去重后 1–500 封），写入或清除单封邮件的最高优先级手动分类覆盖（`message_category_overrides`），返回 `SetEmailsCategoryOutcome { processedCount, changedCount, previousOverrides }` 供前端撤销。
  - `restoreEmailsCategory(request)` 对应 `emails_restore_category`，`{ request: { entries: PreviousEmailCategoryOverride[] } }`，按原值恢复单封覆盖以完成撤销。
- **五层有效分类优先级。** 单封邮件的有效分类按以下顺序解析（跳过已停用分类，最终回落为 `personal`）：`message_category_overrides`（单封手动覆盖） > `message_assigned_categories('rule')` / 旧 `messages.rule_category`（收信规则指定） > `sender_rules.category_override`（发件人覆盖） > `message_assigned_categories('auto')`（分类轻量自动规则） > `messages.detected_category`（离线启发式检测） > `personal`。新邮件增量同步（IMAP / Graph / EWS / POP3）与历史检测回填（`category_backfill_state`，迁移 0085）均协同工作；当有效分类的 `muteNotifications = true` 时抑制新邮件桌面通知。`MAIL_CATEGORY` 归属端到端加密同步与 `.mailxbak` 备份的 `organize` 分类。
- **规则快照。** `listSenderRules()` 对应 `contacts_list_sender_rules`（无参数），返回 `SenderRulesSnapshot { rules: SenderRule[], ownAddresses: string[] }`。`SenderRule { address, name, isPriority, isBlocked, categoryOverride?, detectedCategory?, showInMainList?, messageCount, latestReceivedAt, updatedAt }` 统计该地址在垃圾邮件与已删除之外的可见来信数、自动推断分类、最近显示名与最近收信时间；`ownAddresses` 为当前账号地址列表，供界面禁用己方地址的屏蔽入口。
- **设置规则。** `setSenderRule(address, isPriority, isBlocked, options?)` 对应 `contacts_set_sender_rule`，`{ address, isPriority, isBlocked, categoryOverride?: MailCategory | null, showInMainList?: boolean, clearMessageOverrides?: boolean }`，返回变更前的 `SenderRuleState`（用于撤销）；`clearMessageOverrides: true` 用于从单封改分类升格到发件人规则时一并清理该发件人的历史单封手动覆盖。地址须为规范化后的精确邮箱（不含空白或通配符 `*`，含单 `@` 与合法域名，否则 `validation`）；`isPriority` 与 `isBlocked` 互斥（同为真返回 `validation`）；禁止屏蔽己方地址（`ownAddresses`，失败返回 `validation`）；屏蔽或手动设为 `personal` 时自动清空 `showInMainList`；全部标记归零且无分类覆盖时删除记录。真实状态变化时广播 `mailx://mail-state-changed`（`kind: 'senderRule'`）；屏蔽发件人时宿主同时清除已打开阅读文档的远程图片授权并停止触发新邮件通知、验证码提取与自动复制。
- **聚焦列表、分栏列表与分类查询。** `EmailListQuery` 支持 `category?: MailCategory | null`（可用于聚焦子视图、分栏标签以及带分类条件的搜索）与 `focusedInbox?: boolean`（以及 `priority?: boolean | null`、`blocked?: BlockedScope | null`）。`EmailSummary` 携带 `category?: MailCategory`、`categoryGroup?: CategoryGroup | null`（`{ category, total, unread, senders }`，`senders` 为最多 3 位最近发件人显示名）、`isPriority` 与 `isBlocked`。
  - 当收件箱视图开启 `focusedInbox: true`（无搜索、无日期边界、无 `priority` 筛选与 `fromAddress`）时，主列表直接透出满足以下任一条件的邮件（不重复计入折叠行）：有效分类为 `personal` 或该分类设置了 `foldInFocused = false`、发件人设置了 `showInMainList` 或 `isPriority`、存在未消除的到期延后提醒（`snoozePending`）、或为 15 分钟内到达的验证码候选邮件（过期后自动折叠回 `notifications`）。其余所有已启用且 `foldInFocused = true` 的分类（内置或自定义）各自折叠为 1 条 `CategoryGroup` 汇总行，按各自最新被折叠邮件的时间 `(receivedAt DESC, id DESC)` 动态混排，与普通行共用同一游标。
  - `selectEmails` 在 `focusedInbox: true` 下只选中主列表独立行，不含被折叠的分类邮件；进入分类子视图或分栏标签（`category: <id>`、`focusedInbox: false`）后支持常规联系人聚合、多选与批量操作。
- **设置与未读/通知口径。** `MailSettings.inboxView`（`InboxView`: `focused | split | simple`，默认 `focused`；读取旧配置文件时若缺失 `inboxView` 且 `focusedInbox: false`，自动迁移为 `simple` 并清理旧字段）与 `unreadCountsMainListOnly`（默认 `false`；开启时收件箱 `Folder.unreadCount` 与应用图标角标排除被折叠的非主列表分类未读）。`EmailListQuery.focusedInbox` 保留为存储查询参数，表示是否折叠分类汇总行。`NotificationSettings` 新增 `scope`（`all | mainList | priorityOnly`，默认 `all`，向后兼容旧配置 `priorityOnly: true`）。`NewMailMessage` 附带 `inMainList`，供桌面端在 `scope: 'mainList'` 下仅对主列表新邮件派发系统通知。`mock-client` 按同等语义实现。

### 收信自动化规则（主窗口 / 共享 RPC）

用户可在「设置 → 规则 → 收信规则」或邮件右键 / 阅读区 `···` 菜单中创建按优先级顺序执行的收信自动化规则，保存在 `mail_rules` / `mail_rule_tags` / `mail_rule_applied` 表（迁移 0081）。规则通过 `host-rpc` 共享命令管理（写信窗口拒绝调用）；同时通过共享工具层向内置 AI 助手与 MCP 开放 `rules_list`、`rules_preview`、`rules_upsert`、`rules_delete`、`rules_run`（不开放 `rules_reorder`），其中内置助手对写操作与立即执行始终强制经确认卡审批，MCP 涉及 `moveToTrash` 须已开启 `mcp.allowTrash`（`mail:trash`）。

- **命令。**
  - `listMailRules()` 对应 `rules_list`（无参数），按 `sortOrder ASC` 返回 `MailRule[]`（含 `id, name, enabled, sortOrder, accountId, matchMode, conditions, actions, stopProcessing, hitCount, lastHitAt, unresolvedFolderName, createdAt, updatedAt`）。
  - `upsertMailRule(request)` 对应 `rules_upsert { request: UpsertMailRuleRequest }`，创建或更新规则；校验非空名称、1–10 条条件（每条文本条件至少 1 个关键词，最多 20 个）、至少 1 项动作、单账号目录归属（IMAP / Graph / EWS 仅允许同账号可选自定义远端目录，POP3 仅允许用户创建的本机目录，跨账号规则不允许移入文件夹，`moveToTrash` 与 `moveToFolderId` 互斥）。变更后广播 `MailStateChangeKind::Rules` 以便主窗口实时刷新。
  - `deleteMailRule(id)` 对应 `rules_delete { id }`，删除规则并返回 `boolean`（不撤回已处理邮件），广播 `MailStateChangeKind::Rules`。
  - `reorderMailRules(ruleIds)` 对应 `rules_reorder { request: { ruleIds } }`，更新规则执行优先级并返回排序后的 `MailRule[]`，广播 `MailStateChangeKind::Rules`。
  - `previewMailRule(request)` 对应 `rules_preview { request: RunMailRuleRequest }`，对已保存规则（`ruleId`）或未保存草稿（`draft`）在收件箱（默认排除已归档，可设 `includeArchived: true`）执行只读试运行，返回 `MailRulePreview { totalMatched, actionableCount, capped, samples }`（最多 5 条示例，单次执行上限 500 封）。
  - `runMailRule(request)` 对应 `rules_run { request: RunMailRuleRequest }`，对最新的至多 500 封匹配收件箱邮件执行规则，返回 `MailRuleRunOutcome { matchedCount, appliedCount, capped }` 并广播 `mailx://mail-state-changed` 与唤醒写回。
  - `generateMailRuleDraft(request)` 对应 `rules_ai_draft { request: AiMailRuleDraftRequest }`，供新建 / 编辑规则弹窗的一句话自然语言生成与增量微调表单使用：复用 `AssistantPurpose::Summary` 模型与内容外发同意门禁（未同意时返回 `{ needsConsent: true, draft: null }`），仅向模型发送当前表单草稿与允许访问的账号 / 文件夹 / 标签 / 分类元数据（不发送收件箱正文），返回结构化 `AiMailRuleGeneratedDraft`（含待新建标签名 `newTagNames`，仅在用户点击保存时真正创建）。
- **匹配与级联语义。** 仅基于信头匹配（`from`、`recipient` 覆盖 `To/Cc`、`subject`、`attachment`），不触发后台正文下载，不支持正则；文本条件支持多关键词数组（正向算子命中任一即成立，`notContains` 要求全部均未出现）。增量收信（IMAP / Graph / EWS / POP3 首轮同步完成后）中，已屏蔽发件人（`sender_rules.is_blocked = 1`）优先短路跳过全部收信规则；多条规则连续命中且未启用 `stopProcessing` 时，排他动作（目录移动 / 移入废纸篓、`setCategory`）以先命中者为准，叠加动作（标签、已读、标星、静音、跳过收件箱）累积生效；执行异常隔离并写入 `mail_rule_execution_failure` 诊断事件，不阻断收信与阅读。
- **同步与备份。** `MAIL_RULE` 归属端到端加密同步与 `.mailxbak` 备份的 `organize` 分类：同步规则主体、标签关联与远端目录名（另一台设备在目录同步后惰性解析），排除本机统计字段（`hitCount`、`lastHitAt`）与不可移植的 POP3 本机目录 ID。

### OpenPGP（主窗口）

设计见 [OpenPGP](../architecture/openpgp.md)。除 `openpgp_compose_status`（写信窗口也可用）外只开放给主窗口，参数拒绝未知字段；Web 宿主经 `/api/v1/rpc/{command}` 提供同名命令；MCP 与内置助手没有对应工具，经它们发信时不加密、不签名。没有返回私钥或保护口令的命令；私钥备份只以用户新设口令保护的文件写出。

- **状态。** `openPgpState()` 对应 `openpgp_state`（无参数），返回 `OpenPgpState { keys: OpenPgpKeyInfo[], ownAddresses: string[], senderKeys: OpenPgpSenderKey[] }`。`keys` 含私钥者在前，再按主用户 ID 排序；`ownAddresses` 为账号地址与非通配别名（小写、去重、排序）；`OpenPgpSenderKey { address, fingerprint, encryptByDefault, signByDefault }`。`OpenPgpKeyInfo` 含 `fingerprint`（大写十六进制）、`keyId`、`version`、`algorithm`（如 `RSA 3072`、`EdDSA Ed25519`）、`createdAt`、`expiresAt`、`status`（`valid | expired | revoked`）、`userIds`（主用户 ID 在前，`OpenPgpUserId { value, name, email, primary, revoked }`）、`subkeys`、`canEncrypt`、`canSign`、`hasSecret`、`importedAt`。
- **预览导入。** `previewOpenPgpImport(source)` 对应 `openpgp_preview_import { source }`，`source` 为 `{ kind: 'armored', text }` 或 `{ kind: 'file', base64 }`，不写入任何内容。返回 `OpenPgpImportPreview { candidates: OpenPgpImportCandidate[], skipped }`，`OpenPgpImportCandidate { key, secretLocked, existing: 'none' | 'public' | 'secret' }`。解码后超过 4 MiB 或超过 200 个密钥返回 `openPgpKeyTooLarge`；没有可用密钥返回 `openPgpNoKeys`；base64 无效返回 `validation`（字段 `source`）。
- **导入。** `importOpenPgpKeys(request)` 对应 `openpgp_import { request: { source, fingerprints, passphrase } }`。`fingerprints` 为预览中勾选的指纹（不区分大小写，允许空格），为空或含数据中没有的指纹返回 `validation`（字段 `fingerprints`）。所选私钥受口令保护而 `passphrase` 为 `null` 返回 `openPgpPassphraseRequired`，口令错误返回 `openPgpWrongPassphrase`，两种情况都不写入任何内容。返回 `OpenPgpImportResult { outcomes: OpenPgpImportOutcome[], state }`，`OpenPgpImportOutcome { fingerprint, change: 'added' | 'updated' | 'unchanged', secretAdded }`。
- **删除。** `deleteOpenPgpKey({ fingerprint, confirmSecret })` 对应 `openpgp_delete_key`；含私钥的密钥须 `confirmSecret: true`，否则返回 `confirmationRequired`。不存在返回 `notFound`。同时删除该密钥的地址索引、个人密钥绑定和系统凭据库中的保护口令。返回新的 `OpenPgpState`。
- **导出公钥。** `exportOpenPgpPublicKey(fingerprint)` 对应 `openpgp_export_public_key { fingerprint }`，返回 ASCII armor 公钥文本（只含自签名）。
- **个人密钥。** `setOpenPgpSenderKey({ address, fingerprint })` 对应 `openpgp_set_sender_key`。`address` 须为 `ownAddresses` 之一（去首尾空白、不区分大小写），否则 `validation`（字段 `address`）；`fingerprint` 为 `null` 时清除绑定，否则须为已存且含私钥、未吊销的密钥（无私钥或已吊销返回 `validation`，字段 `fingerprint`；不存在返回 `notFound`）。返回新的 `OpenPgpState`。
- **解密邮件。** `decryptOpenPgpMessage(emailId)` 对应 `openpgp_decrypt_message { emailId }`，只读本机已下载的原始邮件，不访问网络、不写入任何数据。正文未下载返回 `bodyNotCached`；邮件不存在或期间被改动返回 `notFound`；凭据库锁定或不可用返回 `secretStoreLocked` / `secretStoreUnavailable`；加密数据损坏、缺少完整性保护或解密后超过 100 MiB 返回 `openPgpDecryptFailed`。成功返回 `OpenPgpMessageResult`：`{ status: 'notEncrypted' }`（既未加密也未签名）；`{ status: 'signed', signature }`（只签名，`multipart/signed` 或明文签名块）；`{ status: 'noSecretKey', encryption, recipientKeyIds }`；或 `{ status: 'decrypted', message: OpenPgpDecryptedMessage }`。`OpenPgpDecryptedMessage { encryption: 'pgpMime' | 'inline', decryptedWith, subject, text, hasHtml, hasUnencryptedText, truncated, attachments: OpenPgpDecryptedAttachment[], signature }`，`subject` 为受保护主题，`text` 为纯文本（HTML 已转为文本；内联 PGP 只含加密块的内容，`hasUnencryptedText` 表示块外另有未受保护的文字），`hasHtml` 表示可用 `prepareOpenPgpBody` 在隔离正文中显示，`OpenPgpDecryptedAttachment { index, fileName, mimeType, size }`（不含签名部分）。`signature` 为 `OpenPgpSignatureStatus`：`unsigned`、`verified { fingerprint, signer, keyStatus, signerAddresses, matchesSender }`、`unknownKey { keyId }` 或 `invalid { fingerprint }`（`fingerprint` 为空表示签名部分无法解析）。
- **保存解密附件。** `saveOpenPgpAttachment(emailId, index, options?)` 在桌面对应 `attachments_save { emailId, decryptedIndex, prompt? }`，与普通附件共用默认目录、另存对话框与“在文件夹中显示”；Web 对应 `GET /api/v1/emails/{id}/openpgp/attachments/{index}/download`。每次保存都重新解密；`index` 不是解密后列出的附件、或邮件不是 PGP/MIME 时返回 `notFound`。
- **解密正文。** `prepareOpenPgpBody(emailId)` 对应 `openpgp_prepare_body { emailId }`，返回 `{ documentToken }`，与 `emails_prepare_body` 共用正文协议的地址、释放与链接确认；文档只在宿主内存中，不加载远程图片、不翻译、不识别待办。邮件不是 PGP/MIME、没有 HTML 或无法解密时返回 `notFound`，界面改为显示 `text`。
- **生成密钥。** `generateOpenPgpKey({ address, name, algorithm, expiresInDays })` 对应 `openpgp_generate_key`；`algorithm` 为 `curve25519 | rsa3072 | rsa4096`，`expiresInDays` 为 1–36500 或 `null`（永不过期）。地址不是自己的、名称含尖括号或换行、天数越界均返回 `validation`。返回 `OpenPgpGenerateResult { fingerprint, state }`；地址没有个人密钥时自动绑定。
- **更改有效期。** `setOpenPgpExpiry({ fingerprint, expiresInDays })` 对应 `openpgp_set_expiry`；没有私钥或已吊销返回 `validation`（字段 `fingerprint`），保护口令缺失返回 `secretMissing`。返回新的 `OpenPgpState`。
- **吊销。** `revokeOpenPgpKey({ fingerprint, reason, confirm })` 对应 `openpgp_revoke_key`；`reason` 为 `noReason | superseded | compromised | retired`，`confirm` 须为 `true`，否则 `confirmationRequired`。吊销后解除该密钥的个人密钥绑定。返回新的 `OpenPgpState`。
- **默认加密 / 签名。** `setOpenPgpSenderDefaults({ address, encryptByDefault, signByDefault })` 对应 `openpgp_set_sender_defaults`；地址须为自己的且已有个人密钥，否则 `validation`（字段 `address`）。
- **备份私钥。** `saveOpenPgpSecretKeyBackup({ fingerprint, passphrase })` 在桌面对应 `attachments_save { openpgpBackup: { fingerprint, passphrase } }`，总是弹出保存对话框，返回 `AttachmentSaveOutcome`；Web 对应 `POST /api/v1/openpgp/keys/backup`（JSON 请求体，返回 `application/octet-stream` 下载）。口令少于 8 个字符或密钥没有私钥返回 `validation`。文件为用该口令保护的 ASCII armor 私钥。
- **在线查找。** `lookupOpenPgpKey({ accountId, address })` 对应 `openpgp_lookup_key`，经该账号的网络路由依次请求 WKD（高级、直接）与 keys.openpgp.org，不写入。返回 `{ status: 'notFound' }` 或 `{ status: 'found', source: 'wkd' | 'keysOpenpgpOrg', armored, preview }`；导入用 `importOpenPgpKeys({ source: { kind: 'armored', text: armored }, … })`。地址无效返回 `validation`，账号不存在返回 `notFound`，全部来源都连不上返回 `openPgpLookupFailed`。
- **写信状态。** `openPgpComposeStatus({ accountId, senderAddress, recipients })` 对应 `openpgp_compose_status`（主窗口与写信窗口），返回 `OpenPgpComposeStatus { senderKey, encryptByDefault, signByDefault, recipients: OpenPgpRecipientKey[] }`，`OpenPgpRecipientKey { address, fingerprint }`（小写、去重，`fingerprint` 为 `null` 表示没有可用公钥）。超过 1000 个收件人返回 `validation`。
- **加密 / 签名发送。** `QueueSendRequest` 新增可选 `openpgp: { encrypt, sign }`，见[写信与发送命令](#写信窗口与发送命令发信步骤-4a)与 [OpenPGP](../architecture/openpgp.md#10-写信)。发件地址没有可用个人密钥返回 `openPgpSenderKeyMissing`，加密时有收件人（含自动密送）没有可用公钥返回 `openPgpRecipientKeyMissing`，均不入队。
- **TypeScript。** 类型由 Rust 生成；`mock-client` 用 `mock-openpgp.ts` 模拟（不解析也不生成真实密钥，在线查找只对 `@example.com` 地址找到密钥，解密总是返回 `notEncrypted`）。界面出错记录新增区域 `openPgp`。

### 收件人补全（主窗口与写信窗口）

写信时收件人、抄送、密送输入框的候选，设计见[写信与发送 17.4](../architecture/sending.md#174-收件人自动补全)。候选全部来自本机已缓存的邮件，不新建需要同步维护的联系人表。MCP 的 `mail_contacts` 复用同一规则，并在候选、统计与排序之前限制授权账号，见 [MCP 契约](mcp.md)。

- **命令。** `suggestContacts(query, limit?)` 对应 `contacts_suggest { query: string, limit?: number }`，返回按相关度排序的 `ContactSuggestion[]`，`ContactSuggestion { name: string | null, nameMatch?: [number, number], address, ... }`：`address` 为 ASCII 小写；`name` 取该地址最近一次出现的非空显示名（去首尾空白，不可信文本），命中名称时 `nameMatch` 返回 UTF-16 `[start, end)` 高亮区间。`limit` 默认 8，取值 1–20，否则 `validation`（字段 `limit`）；`query` 去首尾空白后为空时返回空列表，超过 320 个字符返回 `validation`（字段 `query`）。主窗口与写信窗口都可调用，参数拒绝未知字段。
- **来源。** 收到的邮件的发件人：所有账号的可见邮件，垃圾邮件和已删除邮件除外（与联系人视图一致，本机归档的仍计入）；本人发出的邮件的收件人：已发送角色文件夹中邮件的收件人与抄送，以及尚未匹配到服务器副本的本机已发送副本的 SMTP 收件人（含密送）。排除本人所有账号的地址，以及本地部分含 `noreply`、`no-reply`、`donotreply`、`do-not-reply`、`mailer-daemon`、`postmaster`（不区分大小写）的地址。
- **匹配。** 不区分大小写：邮箱地址任意子串，或名称中任一词的开头（以空白、`.`、`-`、`_` 分词，查询可跨词，如 `alice l`）；名称含中日韩文字时支持子串匹配，以及离线汉字拼音首字母与全拼 / 前缀拼音匹配（含多音字与 `ü` 的 `v`/`u` 输入变体）。匹配的名称就是返回的 `name`，较早用过的其他名称不参与匹配。
- **排序。** 先按匹配位置分档：第 0 档为名称（或已保存联系人的公司）命中、整串地址前缀、`@` 后域名前缀、`@domain` 前缀，或本地部分按 `.` / `-` / `_` / `+` 切分的片段前缀；第 1 档为本地部分内部子串；第 2 档为域名内部或跨 `@` 子串。已保存联系人在同档内按星标、主邮箱、是否写过信、交互分数、显示名与地址排序；历史往来地址在同档内给本人写过信的在前，再按分数降序（每封发给该地址的邮件算 3，同一封邮件里同时出现在收件人和抄送只算一次；每封收到的邮件算 1）、最近往来时间降序、地址升序。
- **代价。** 只读本地数据库，不访问网络。先取可能匹配的地址：发件人一侧从覆盖索引 `messages_by_sender_name`（迁移 0032）读取去重后的（地址，显示名），已发送一侧先对收件人列表去重，再按地址子串（`instr`）与名称词首做 SQL 预筛（名称含中日韩文字或非普通空格的空白时退回包含匹配；查询含 ASCII 字母时额外放行含汉字的名称交由核心做拼音匹配；查询含有大小写的非 ASCII 字符时只用其中最长一段无大小写差异的文字做包含预筛）。随后统计已发送邮件，只为写过信的地址统计收到的邮件（走 `messages_by_sender`）；仅当写过信的候选中第 0 档匹配已满剩余名额时才跳过其余地址的收信统计，避免写过信的第 1 / 2 档子串命中遮蔽未写过信的第 0 档前缀或姓名命中。精确匹配与分档排序在核心内完成。一次 10 万封合成邮件的本机计时记录在测试 `contact_suggestions_timing`（默认忽略）中，短查询可能超过 50ms。
- **TypeScript。** 类型由 Rust 生成（`ContactSuggestion`）；`mock-client` 按同样规则从模拟数据计算。

### 邮件翻译（主窗口）

把已缓存的邮件正文经用户选定的翻译服务翻译，设计见[邮件翻译](../architecture/translation.md)。状态：已实现，仅有自动测试；DeepL 与 Google Cloud 没有用真实密钥调用过，两个免设置通道只用固定测试句子探测过，见[验证指引](../development/validation.md#translation-validation)。命令只开放给主窗口，参数拒绝未知字段。

| MailxClient 方法 | Tauri 命令与参数 | 成功结果 |
| --- | --- | --- |
| `translationStatus(emailId)` | `translation_status`，`{ emailId }` | `TranslationStatus`；只读本地，不联网、不下载正文 |
| `translateEmail(emailId, targetLanguage?)` | `translation_translate`，`{ emailId, targetLanguage?: string }` | `TranslationStatus`；完成后 `translation` 有值 |
| `cancelTranslation(emailId)` | `translation_cancel`，`{ emailId }` | null；取消该邮件进行中的翻译，被取消的调用返回 `translationCancelled` |
| `clearTranslation(emailId)` | `translation_clear`，`{ emailId }` | null；删除该邮件的缓存译文 |
| `clearTranslations()` | `translation_clear_all`，`{}` | null |
| `translationCacheStats()` | `translation_cache_stats`，`{}` | `TranslationCacheStats` |
| `translationKeys()` | `translation_keys`，`{}` | `TranslationKeyState[]` |
| `setTranslationKey(provider, key)` | `translation_set_key`，`{ provider, key }` | `TranslationKeyState[]`（更新后的状态） |
| `removeTranslationKey(provider)` | `translation_remove_key`，`{ provider }` | `TranslationKeyState[]` |
| `translationProxyPassword()` | `translation_proxy_password`，`{}` | `TranslationProxyPasswordState { configured }` |
| `setTranslationProxyPassword(password)` | `translation_set_proxy_password`，`{ password }` | `TranslationProxyPasswordState`（更新后的状态）；不去首尾空白，空值、控制字符、超过 16384 字节返回 `validation`（字段 `translation.route.password`） |
| `removeTranslationProxyPassword()` | `translation_remove_proxy_password`，`{}` | `TranslationProxyPasswordState` |
| `testTranslation()` | `translation_test`，`{}` | `TranslationTest` |

宿主处理这些命令时始终使用**已保存**的设置和当前界面语言，调用方不能在命令里传入服务、路由或同意状态。没有任何命令返回密钥或代理密码。代理密码只存在于凭据库（`mailx/translation/proxy-password`）；路由里的 `username` 非空时，翻译与测试请求才读取它并登录代理，没存密码时使用空密码，凭据库不可用时请求以对应错误失败，不会不登录就发出。

```ts
// microsoftFree / googleFree 是两个免设置通道（浏览器内置翻译所用，非官方），没有密钥。
// ai 是 AI 设置里的模型，没有翻译密钥，同意绑定到连接，见下文。
type TranslationProviderId = "deepl" | "microsoft" | "google" | "microsoftFree" | "googleFree" | "ai";

type TranslationStatus = {
  emailId: string;
  targetLanguage: string;          // 已解析：显式目标，否则设置值；auto 跟随界面语言
  detectedLanguage: string | null; // 本机检测出的主语言代码，未知为 null
  detectionReliable: boolean;
  suggested: boolean;              // 是否显示“这封邮件是……”提示
  autoTranslate: boolean;          // 命中“总是翻译”且已同意当前服务，应自动翻译
  translation: TranslationInfo | null; // 存在当前有效的缓存译文时有值
};
type TranslationInfo = {
  provider: TranslationProviderId;
  sourceLanguage: string | null;   // 服务报告的源语言（小写）
  subject: string | null;          // 译后主题
  partial: boolean;                // 部分内容因 50,000 字符预算、单段过大或 5000 段上限保持原文
};
type TranslationCacheStats = { count: number; bytes: number };
type TranslationKeyState = { provider: TranslationProviderId; configured: boolean };
type TranslationTest = { translated: string }; // 固定英文句子的译文，最多 200 字符
```

- `translationStatus` 在未选服务、所选的需要密钥的服务没有保存密钥（免设置服务无需密钥；`ai` 则是没有可用的翻译模型或默认模型）、邮件为本机已发送副本、正文尚未缓存或缓存的净化版本过旧时，`suggested` 与 `autoTranslate` 为 false 或语言未知；`translation` 仅在缓存键（邮件、目标语言、是否含引用、正文哈希、净化版本、分段版本）全部匹配时有值。
- `translateEmail` 的检查顺序：设置校验、服务已选（`translationNotConfigured`）、需要密钥的服务已保存密钥（`translationNotConfigured`，免设置服务跳过这一步；`ai` 为有可用模型，否则同样 `translationNotConfigured`）、已同意当前服务（`translationConsentRequired`；`ai` 另要求同意的连接与当前使用的一致，见 `consentedAi`）、目标语言有效（`validation`，字段 `target`）、正文已缓存（`bodyNotCached`）、大小（`translationTooLarge`）。同一邮件再次翻译会取消上一次；全应用最多 2 个并行。本机已发送副本返回 `validation`（字段 `emailId`）。
- `testTranslation` 只翻译一句固定英文，用于检查密钥（如果该服务有密钥）、区域与网络，不含邮件内容，不要求同意，免设置服务无需密钥也可测试；目标语言为 `auto` 时译成简体中文。
- `translationKeys` 只返回三个需要密钥的服务（`deepl`、`microsoft`、`google`）的状态；对 `microsoftFree` / `googleFree` 调用 `setTranslationKey` 或 `removeTranslationKey` 返回 `validation`（字段 `translation.provider`）。
- `setTranslationKey` 去掉首尾空白，拒绝空值、控制字符与超过 512 字符，返回 `validation`（字段 `translation.key`），错误中不含密钥原值。密钥存入 SecretStore 的 `mailx/translation/<provider>`。
- `prepareBody` 的 `translation` 为译文目标语言（必须是 26 种目标之一，否则 `validation`，字段 `target`）。宿主按当前邮件正文身份读取缓存译文，并在引用折叠之后、资源绑定之前应用；译文取自当前已保存的“翻译引用内容”设置。没有当前有效的缓存译文时不签发令牌，准备返回 `notFound`，协议请求也返回 404，不会退回提供原文。译文文档使用自己的文档令牌，其余绑定与 `releaseBody` 规则不变；草稿预览不支持译文。

`settings.translation`（`TranslationSettings`，通过现有 `settings_update` 的 `translation` 节整节替换，其余设置事件与快照规则不变）：

| 字段 | 取值 / 默认 | 说明 |
| --- | --- | --- |
| `provider` | `deepl` / `microsoft` / `google` / `microsoftFree` / `googleFree` / `ai` / `null`，默认 `microsoftFree` | 所选翻译服务；`null` 表示用户关闭了翻译。设置文件里显式保存的 `null` 保持关闭，字段缺失或值未知时取默认 |
| `microsoftRegion` | 字符串，默认 `""`，最多 40 字符 | Azure 资源区域，仅 Microsoft 使用，空表示全局资源 |
| `route` | `{ kind: "direct" }`（默认）或 `{ kind: "proxy", proxyKind, host, port, username }` | 翻译专用路由；不使用邮箱账号的代理；`username` 默认 `""`（旧文件缺省时同），空表示不登录，非空时与存放在凭据库的代理密码一起登录，规则同账号代理用户名（非空白、最多 255 字节、无控制字符）；代理失败或拒绝登录不回退直连 |
| `targetLanguage` | `auto`（默认，跟随界面语言）或 26 种目标之一 | `zh-Hans`、`zh-Hant`、`en`、`ja`、`ko`、`fr`、`de`、`es`、`pt`、`it`、`ru`、`nl`、`pl`、`tr`、`ar`、`id`、`uk`、`sv`、`da`、`fi`、`cs`、`el`、`hu`、`ro`、`bg`、`nb` |
| `suggest` | 布尔，默认 true | 是否显示邮件语言提示 |
| `neverSuggest` | 小写语言码数组，默认 `[]`，最多 64 项 | 不再提示的语言 |
| `alwaysTranslate` | 小写语言码数组，默认 `[]`，最多 64 项 | 打开时自动翻译的语言；与 `neverSuggest` 不能重叠 |
| `includeQuotes` | 布尔，默认 false | 是否翻译已折叠的引用内容 |
| `consentedProvider` | 服务 id 或 `null` | 用户已同意向其发送邮件文字的服务；与 `provider` 不同时同意无效 |
| `consentedAi` | `{ connectionId, baseUrl }` 或 `null`，默认 `null` | `consentedProvider = ai` 时同意所覆盖的 AI 连接；`ai` 只有在它与当前实际使用的连接（翻译模型，否则默认模型，所在的连接）的 ID 与规范化接口地址都一致时才算已同意，换连接或改接口地址要重新同意，换模型、换密钥不用；非法值返回 `validation`（字段 `translation.consentedAi`），文件里的非法值只丢弃该字段 |

校验失败返回 `validation`，字段如 `translation.targetLanguage`、`translation.neverSuggest`、`translation.alwaysTranslate`、`translation.microsoftRegion`、`translation.route.host`、`translation.route.port`、`translation.route.username`，不落盘。旧文件缺少该节时使用默认值；文件中类型或取值非法的单个字段回到默认并保留其余设置；非法的 `route.username` 只回到空，代理本身保留。这是设置文件扩展。

翻译缓存表 `message_translations`（迁移 0029）见[存储与搜索](../architecture/storage-search.md)与[数据库迁移](../architecture/database-migrations.md)。

新增错误码（camelCase，固定脱敏文本）：

| code | 含义 / 处理 |
| --- | --- |
| `translationNotConfigured` | 翻译已关闭，或所选的需要密钥的服务未保存密钥，到设置中完成 |
| `translationConsentRequired` | 需先同意向所选服务发送邮件文字，由界面询问后保存 `consentedProvider` |
| `translationKeyRejected` | 服务拒绝了密钥，重新填写 |
| `translationQuotaExceeded` | 服务额度用尽 |
| `translationRateLimited` | 请求过于频繁，稍后重试 |
| `translationNetwork` | 无法连接翻译服务 |
| `translationProxy` | 无法通过所设代理连接，不回退直连 |
| `translationTimeout` | 单个请求超过 30 秒 |
| `translationUnavailable` | 服务端暂时故障（5xx）；免设置通道还包括 401 / 403 / 404 / 410（通道拒绝或已迁移） |
| `translationInvalidResponse` | 服务返回的内容无法使用（条数不符、过长或无法解析） |
| `translationLanguageUnsupported` | 所选服务不支持该目标语言 |
| `translationTooLarge` | 邮件正文过大（净化 HTML 超过 2 MiB） |
| `translationCancelled` | 翻译已被取消 |

### AI 服务商与模型（主窗口）

设计见 [AI 服务商与模型配置](../architecture/ai-providers.md)。状态：已实现，仅有自动测试，没有调用过真实服务商；目前只有邮件翻译使用模型（见“邮件翻译”）。命令只开放给主窗口，参数拒绝未知字段。AI 设置保存在设置文件的 `ai` 字段，不在 `AppSettings` 类型里，`settings_update` 不接受也不改动它；前端经 `ai_state` 读取，经下列命令修改。

| MailxClient 方法 | Tauri 命令与参数 | 成功结果 |
| --- | --- | --- |
| `aiState()` | `ai_state`，`{}` | `AiState` |
| `aiSaveConnection(input)` | `ai_save_connection`，`SaveAiConnection`（`id` 为 null 表示新建；`providerId`、`name`、`protocol`、`baseUrl`、`useProxy`、`apiKey`、可选 `headers`、`verify`） | `SavedAiConnection { state, connectionId, models }`；`apiKey` 为 null 不改密钥、空串清除；`headers` 省略时不改动自定义请求头，值存入 `SecretStore`；`verify` 为真时先获取接口模型列表并写入本地缓存，失败不保存（`404` / `405` 除外）；未检查或接口不支持列表时 `models` 为 null |
| `aiRemoveConnection(id)` | `ai_remove_connection`，`{ id }` | `AiState`；同时删除该连接的密钥、自定义请求头与本地模型缓存，清空指向它的已选模型 |
| `aiSaveModel(request)` | `ai_save_model`，`{ request: SaveAiModel }` | `AiState`；在连接下新增自定义模型或更新单模型参数覆盖，并同步活跃 `AiModelRef` 快照 |
| `aiRemoveModel(connectionId, modelId)` | `ai_remove_model`，`{ connectionId, modelId }` | `AiState`；移除自定义模型或清除参数覆盖，并重新同步活跃 `AiModelRef` 快照 |
| `aiSetDefaultModel(model)` | `ai_set_default_model`，`{ model: AiModelRef \| null }` | `AiState`；连接必须存在 |
| `aiSetTranslationModel(model)` | `ai_set_translation_model`，`{ model: AiModelRef \| null }` | `AiState`；`null` 表示翻译跟随默认模型；连接必须存在（否则 `aiNotConfigured`） |
| `aiSetRoute(route)` | `ai_set_route`，`{ route: ServiceRoute }` | `AiState` |
| `aiSetProxyPassword(password)` | `ai_set_proxy_password`，`{ password }` | `AiState` |
| `aiRemoveProxyPassword()` | `ai_remove_proxy_password`，`{}` | `AiState` |
| `aiCatalog(refresh)` | `ai_catalog`，`{ refresh }` | `AiCatalog`；`refresh` 为真时联网刷新 models.dev 目录 |
| `aiListModels(connectionId, source)` | `ai_list_models`，`{ connectionId, source }` | `AiModel[] \| null`；`provider` 实时获取并更新本地缓存（`404` / `405` 返回 null）；`local` 零网络读取自定义模型 + 本地缓存（无缓存回退预设目录）；`catalog` 仅查询本机目录；`custom` 仅返回自定义配置 |
| `aiTest(connectionId, modelId)` | `ai_test`，`{ connectionId, modelId }` | `AiTestResult { latencyMs }`；发送固定英文句子 |
| `aiProviderIcon(providerId)` | `ai_provider_icon`，`{ providerId }` | `AiProviderIcon \| null` |

```ts
type AiProtocol = "openaiCompatible" | "anthropic";
type AiConnectionState = {         // 连接加 hasKey；没有任何接口返回密钥
  id: string; providerId: string; name: string; protocol: AiProtocol;
  baseUrl: string; useProxy: boolean; hasKey: boolean;
};
type AiState = {
  connections: AiConnectionState[]; // 最多 20 个
  defaultModel: AiModelRef | null;
  translationModel: AiModelRef | null; // 翻译用的模型，null 跟随默认模型
  route: ServiceRoute;              // AI 专用代理，类型与翻译路由相同
  proxyPasswordSet: boolean;
};
type AiModelRef = { connectionId: string; modelId: string; name: string; contextLength: number | null; outputLength: number | null; toolCall?: boolean | null };  // toolCall：模型是否支持工具调用，选择时取自目录；缺省或 null 为未知（按支持处理）
type AiModelSource = "provider" | "catalog" | "local" | "custom";
type AiModel = { id: string; name: string; contextLength: number | null; outputLength: number | null; toolCall: boolean | null; ownedBy?: string; source: AiModelSource };  // ownedBy 来自接口的 owned_by，仅用于展示与搜索，不影响请求路由
type AiCatalog = { providers: AiCatalogProvider[]; updatedAt: string | null; stale: boolean; refreshError: ErrorCode | null };
type AiCatalogProvider = { id: string; name: string; protocol: AiProtocol; baseUrl: string; builtIn: boolean; local?: boolean };
type AiProviderIcon = { mimeType: "image/svg+xml"; data: string }; // data 为 SVG 文本的 base64
```

- 翻译、AI 与同步与备份共用 `ServiceRoute`（`{ kind: "inherit" } | { kind: "direct" } | { kind: "proxy", proxyKind, host, port, username }`，默认 `inherit` 跟随 `AppSettings.network.route`）。应用默认网络路由为 `AppSettings.network`（`{ route: { kind: "system" } | { kind: "direct" } | { kind: "custom", proxyKind, host, port, username, imageProxyDns } }`），经 `settings_update` 修改后立即生效；E2EE 同步类别新增默认关闭的 `E2eeSyncCategories.networkRoutes`。
- 密钥必须是可打印 ASCII，最长 4096 字节，可以为空（本机 Ollama、LM Studio、Magpie 不需要）；接口地址只接受带主机的 `http` / `https`，不带账号、查询参数或片段；名称 1–64 字符。校验失败返回 `validation`，错误中不含密钥原值。密钥存入 `SecretStore` 的 `mailx/ai/<connectionId>/api-key`，代理密码为 `mailx/ai/proxy-password`。
- 图标 `data` 只能作为 CSS 遮罩使用，不能插入为标记。
- 服务商返回的原文不传给界面，只返回固定错误码：`aiNotConfigured`（连接不存在）、`aiKeyRejected`（401 / 403）、`aiQuotaExceeded`（402）、`aiModelNotFound`（测试调用 404）、`aiRateLimited`（429）、`aiRequestRejected`（其他 3xx / 4xx，含不跟随的重定向）、`aiUnavailable`（5xx）、`aiNetwork`、`aiProxy`（代理失败，不回退直连）、`aiTimeout`、`aiInvalidResponse`。

### AI 助手（主窗口）

设计见 [AI Runtime](../ai-runtime/README.md) 与[内置 AI 工具权限](../architecture/ai-permissions.md)。状态：**已实现，仅有自动测试**，没有调用过真实服务商；界面已接入：设置页“助手”、「此刻」AI 概述句与「此刻」对话（含确认卡与撤销）、阅读区邮件摘要与写信窗口的 AI 写作。下列助手命令只开放给主窗口（`window_access` 与 capabilities 两层，写信窗口与邮件正文框架调用一律按 `validation` 拒绝），参数拒绝未知字段；写信窗口的 AI 写作是另一组命令，见下文“AI 写作”。运行只保存在内存里，应用重启后不恢复；聊天记录（对话）按设置保存在本机，见下文“已保存的对话”。助手设置（开关、模型、可用账号、整理 / 草稿 / 发信方式、自定义指令、保存对话记录、邮件摘要 `summary`）经普通的 `settings_update` 修改，`SettingsPatch.assistant` 可用；其中 `consented` 一项**不能**经设置修改：`settings_update` 与整体替换都忽略补丁里的值，保持已存的同意，只有下表的两个同意命令能改它。

| MailxClient 方法 | Tauri 命令与参数 | 成功结果 |
| --- | --- | --- |
| `assistantStart(request)` | `assistant_start`，`{ request: StartRun }` | `RunSnapshot`（启动那一刻的快照） |
| `assistantCancel(runId)` | `assistant_cancel`，`{ runId }` | 空；已结束的运行保持原样 |
| `assistantSnapshot(runId)` | `assistant_snapshot`，`{ runId }` | `RunSnapshot`；结束后保留十分钟（最多 20 个），之后 `notFound` |
| `assistantRespond(runId, requestId, approved)` | `assistant_respond`，`{ runId, requestId, approved }` | 空 |
| `assistantGrantConsent(purpose?)` | `assistant_grant_consent`，`{ purpose?: "chat" \| "summary" }` | `AiConsent`（默认 `"chat"`，也可为单独配置的摘要与写作模型连接授权） |
| `assistantRevokeConsent()` | `assistant_revoke_consent`，`{}` | 空；同时取消所有进行中的运行；核心未就绪时也能执行 |
| `assistantEmailSummary(emailId)` | `assistant_email_summary`，`{ emailId }` | `CachedEmailSummary \| null`：该邮件正文未变时保存的最新一条摘要（任一篇幅与语言）；没有则 `null`。不需要同意、不请求模型。`assistantDisabled`、`validation`（`emailId`）、`notFound`（含账号被助手排除）、`bodyNotCached` |
| `assistantClearEmailSummaries()` | `assistant_clear_email_summaries`，`{}` | 删除的摘要条数（数字）；只清除已保存的摘要，不取消进行中的运行 |
| `onAssistantEvent(listener)` | 事件 `mailx://assistant` | `AssistantEvent`；聊天、概述与摘要的运行只发给主窗口，写作运行发给持有该草稿的窗口（见“AI 写作”） |
| `assistantListConversations({ limit?, cursor? })` | `assistant_list_conversations`，`{ limit?, cursor? }` | `ConversationList`，最新在前；`limit` 1–100（默认 50）；`validation`（`limit`、`cursor`） |
| `assistantGetConversation(conversationId)` | `assistant_get_conversation`，`{ conversationId }` | `ConversationDetail`；`notFound` |
| `assistantDeleteConversation(conversationId)` | `assistant_delete_conversation`，`{ conversationId }` | 空；该对话有运行时先取消；`notFound` |
| `assistantClearConversations()` | `assistant_clear_conversations`，`{}` | 空；删除全部已保存的对话并取消进行中的聊天运行 |
| `onAssistantConversationsChanged(listener)` | 事件 `mailx://assistant-conversations` | `ConversationsChanged`，只发给主窗口 |

撤销整理没有专门命令，界面直接用已有的 `emails_undo_archive` 与 `emails_set_flags`，见下文“撤销整理”。

```ts
type StartRun = { kind: RunKind };
type RunKind =
  | { type: "nowSummary"; since: string | null; dayStarts?: string[]; accountIds?: string[] | null; fresh?: boolean; occasion?: Occasion }  // 参数同 emails_overview（传入 accountIds 时在核心侧与助手排除账号取交集并参与缓存键区分，交集为空时返回 assistantDisabled）；邮件概况由核心自己算，界面不传邮件内容。fresh 为 true（「重新生成」）时跳过 30 分钟缓存、重新请求模型，新答案替换缓存项；省略为 false。occasion 是今天的节日或节气（可省略），界面按预设句的同一规则算出：节日按界面语言，节气只在中文界面发送；核心把它变成一行事实，缓存键随之不同
  | { type: "nowBriefing"; since: string | null; dayStarts?: string[]; accountIds?: string[] | null; fresh?: boolean; occasion?: Occasion }  // 按需展开的「此刻」今日简报，参数与隐私/范围过滤规则同 nowSummary，复用 Summary 同意与 30 分钟独立命名空间缓存；仅发送本地概况元数据（不含正文、附件与验证码），流式返回 3–5 条 Markdown 要点并可内联 [主题](mailx://email/<id>) 引用
  | { type: "chat"; conversationId?: string; message: string;          // 不带 conversationId 即新对话；message 1–20000 字符
      context?: ChatContext;                                           // 用户正在看的内容，只用于本次运行
      regenerate?: boolean; continuation?: boolean;                    // 见下方“重做、继续与编辑”：两者都要 conversationId，且 message 必须为空
      edit?: number }                                                  // 用 message 改写第 edit 条用户消息（从 0 数）
                                                                       // ChatContext = { type: "email"; emailId } | { type: "emails"; emailIds }（1–20 个）
                                                                       //             | { type: "draft"; draftId }；格式不对为 validation（field 为 context）。
                                                                       // 邮件或草稿在助手可用账号之外或不存在时按“没有上下文”处理，不报错。
  | { type: "emailSummary"; emailId: string; style?: SummaryStyle;     // 总结一封邮件：一次模型调用，不带工具；style、language 省略时取设置 assistant.summary 中保存的值
      language?: SummaryLanguage; fresh?: boolean };                   // fresh 为 true（“重新生成”）时跳过缓存并替换缓存项，省略为 false
  | { type: "composeAssist"; draftId: string; task: ComposeTask };     // 写信的 AI 写作：一次模型调用，不带工具，只读这份草稿；界面只提交草稿 id 与用户自己的文字，结果不写入草稿（见“AI 写作”）
type ComposeTask = { type: "draft"; instruction: string; language?: string }  // 按说明起草；language 为翻译目标语言代码，省略时跟随被回复邮件的语言
  | { type: "rewrite"; text: string; style: RewriteStyle }             // 改写用户自己的文字（Markdown），最多 20,000 字符
  | { type: "proofread"; text: string };                               // 只改拼写、语法与标点
type RewriteStyle = "polish" | "formal" | "friendly" | "concise" | "expand"   // 润色 / 更正式 / 更友好 / 更简洁 / 展开写
  | { type: "translate"; code: string }                                // 翻译成翻译目标语言列表中的一种
  | { type: "custom"; instruction: string };                           // 自定义说明，最多 2,000 字符
type SummaryStyle = "brief" | "detailed" | "points";                    // 1–2 句 / 一小段 / 要点列表（有待办时末尾一行加粗的“待办”）
type SummaryLanguage = { mode: "interface" } | { mode: "original" } | { mode: "fixed"; code: string };  // code 取自翻译的目标语言
type CachedEmailSummary = { style: SummaryStyle; language: string;     // language 为翻译目标语言代码，或 "original"
                            text: string; createdAt: string };         // text 是不可信的模型输出，按 Markdown 显示、不渲染原始 HTML                                         // 用户正在看的内容，只用于本次运行
type ComposeAssistState = { usable: boolean; consented: boolean; service: string };
// usable：助手已开启且有可用模型；consented：已同意向该模型所属连接发送内容；service：连接名，用于询问。
// 只读设置，不需要同意、不请求模型；没有可用模型时三者分别为 false、false、""。
// 封闭列表，与前端 calendar.ts 的 id 一致，不是自由文本；其他值在反序列化时就被拒绝（validation）
type Occasion =
  | "newYear" | "springFestival" | "lantern" | "dragonBoat" | "qixi" | "midAutumn"
  | "xiaohan" | "dahan" | "lichun" | "yushui" | "jingzhe" | "chunfen" | "qingming" | "guyu" | "lixia" | "xiaoman" | "mangzhong" | "xiazhi"
  | "xiaoshu" | "dashu" | "liqiu" | "chushu" | "bailu" | "qiufen" | "hanlu" | "shuangjiang" | "lidong" | "xiaoxue" | "daxue" | "dongzhi";
type RunState = "awaitingConsent" | "running" | "awaitingConfirmation" | "completed" | "failed" | "canceled";
type RunSnapshot = {
  runId: string; kind: RunKindTag; state: RunState;   // RunKindTag = "nowSummary" | "nowBriefing" | "chat" | "emailSummary" | "composeAssist" | "extractActionItems"
  text: string;                     // 模型到目前为止写的全部文字
  tools: ToolActivity[];            // 按调用顺序，同一 callId 只留最新一条
  reasoning: RunReasoning[];        // 模型的思考，一段一段按顺序（每轮模型请求可有一段，例如工具调用前后各一段）
  toolsAvailable: boolean;          // 本次运行是否带工具；所选模型已知不支持工具调用时的对话为 false（只能凭对话内容回答，界面可轻提示），「此刻」概述、邮件摘要与写作帮助恒为 false
  error: ErrorCode | null;          // failed 时的固定错误码
  finishedReason: "stop" | "limit" | "length" | null;
  seq: number;                      // 快照包含的最后一个事件序号
  conversationId: string | null;    // 对话才有
  pending: PendingConfirmation | null; // 仅在 awaitingConfirmation 时非空
  completedAt: string | null;       // 结束（completed / failed / canceled）的时间，RFC 3339 UTC；缓存的「此刻」概述为原始生成时间
};
type RunReasoning = {
  text: string;                     // 可读的思考文字；服务商只给了加密 / 脱敏思考时为空
  startedAt: string;                // RFC 3339 UTC
  durationMs: number | null;        // 进行中为 null；运行结束时仍未结束的一段按结束时刻补上
  textOffset: number;               // 开始时 text 的长度（UTF-16 码元）
  toolsBefore: number;              // 开始前已经开始的工具调用数（tools 里的前几项）
};
type ToolActivity = { callId: string; name: string; status: "running" | "done" | "failed" | "denied"; summary: ToolActivitySummary };
type ToolActivitySummary =
  | { type: "pending" } | { type: "found"; count: number } | { type: "read"; emailIds: string[] }
  | { type: "changed"; count: number; emailIds: string[]; undo: ToolUndo | null }
  | { type: "draft"; draftId: string; subject: string } | { type: "outbox"; outboxId: string }
  | { type: "done" } | { type: "denied" } | { type: "error"; code: string };
type AssistantEvent = { runId: string; seq: number; kind: AssistantEventKind };  // seq 每个运行从 1 起逐个加一
type AssistantEventKind =
  | { type: "state"; state: RunState }
  | { type: "text"; delta: string }
  | { type: "reasoning"; segment: number; delta: string }      // 思考文字；某个 segment（运行内从 0 起）的第一条事件即开启这一段，delta 可为空
  | { type: "reasoningEnd"; segment: number; durationMs: number } // 这一段结束（随后是文字、工具调用或本轮结束）
  | { type: "tool"; callId: string; name: string; status: ToolStatus; summary: ToolActivitySummary }
  | { type: "confirm"; requestId: string; callId: string; request: ConfirmationRequest }
  | { type: "finished"; reason: "stop" | "limit" | "length" }
  | { type: "failed"; code: ErrorCode };
```

**运行状态。** 同意有效时直接进入 `running`；没有同意时 `assistantStart` 返回已经结束的 `awaitingConsent` 快照，什么都没有发给服务商，界面询问用户、调用 `assistantGrantConsent` 后再启动一次。运行中每次向模型请求前核心都会重新检查开关与同意，撤销同意或关闭助手立即停止运行。`running ⇄ awaitingConfirmation` 之间来回，最终是 `completed`（`finishedReason`：`stop` 模型答完、`limit` 工具轮数到上限、`length` 输出被截断；`nowSummary` 运行不会以 `length` 结束：被截断的概述句按 `failed` / `aiInvalidResponse` 处理，不缓存）、`failed`（`error` 为固定错误码）或 `canceled`（取消时已输出的文字保留）。同时最多 2 个进行中的运行，一个对话同时只有一个运行。「此刻」概述同样的输入（事实、观察与 `occasion`）、模型、提示词版本与语言在 30 分钟内命中缓存（此前几句概述只在新运行时附给模型，不进缓存键），直接返回 `completed` 快照，没有事件；请求带 `fresh: true` 时不查缓存，照常运行，完成后的答案替换缓存项（被取消、失败或被截断的不写缓存）。

**邮件摘要。** `emailSummary` 运行总结一封邮件：核心按 `emailId` 经工具层的 `mail_read`（正文最多 24,000 字符）读取，助手的“可用账号”照常生效，因此范围外或不存在的邮件返回 `notFound`，正文尚未下载返回 `bodyNotCached`（这两种错误由 `assistantStart` 直接返回，不创建运行；没有同意时先返回 `awaitingConsent`，不读邮件）；邮件内容作为不可信的 `<email>` 数据交给模型，只做一次不带工具的请求，事件与快照与其他运行相同。`style`、`language` 省略时取设置 `assistant.summary` 中保存的值；`{ mode: "interface" }` 按界面语言，`{ mode: "original" }` 用邮件自己的语言。同意规则与其他运行相同：没有同意时返回 `awaitingConsent` 快照。结果按（邮件、篇幅、语言）缓存，仅当 `source_sha256`（主题、发件人、接收时间、正文文字的哈希）与提示词版本都未变时有效（迁移 `0035`）；未带 `fresh` 且命中时直接返回 `completed` 快照，没有事件。因输出上限结束（`finishedReason` 为 `length`）的摘要照常展示，但不写缓存；写缓存失败被忽略；缓存随邮件一起删除。`assistantEmailSummary` 供界面在打开邮件时取已保存的摘要，不经运行。

**无工具的模型。** 助手模型的 `toolCall` 为 `false` 时，对话请求不带 `tools`，系统提示改用不含工具的版本，`RunSnapshot.toolsAvailable` 为 `false`；`null`（未知）与 `true` 照常带工具。服务商因 tools 参数拒绝请求时，核心无法从状态码可靠判断原因，仍按通用错误码返回，不单设错误码。

**事件与快照。** 事件按 `seq` 顺序到达；前端可以随时用 `assistantSnapshot` 重新取得状态（包括待确认的请求），再接收 `seq` 更大的事件，忽略小于等于快照 `seq` 的。事件只含模型输出的文字与思考、结构化的工具摘要和固定错误码；提示词、邮件正文与服务商原文不会出现。思考文字按段（`reasoning` / `reasoningEnd`）到达，界面据 `textOffset` 与 `toolsBefore`（实时则按到达时的文字长度与工具数）把每一段放在文字和工具行之间；快照的 `reasoning` 含全部段落，恢复时据此重建。签名、加密思考等回传数据只在核心里，不出现在事件与快照中（见 [AI Runtime](../ai-runtime/README.md) 的“思考的捕获与回传”）。「此刻」概述的运行也可能带思考事件，界面不显示。

**确认。** 工具的处理方式取自助手设置（见 [ai-permissions](../architecture/ai-permissions.md#2-操作类别)）。需要询问时运行进入 `awaitingConfirmation`，依次发出 `state` 事件与 `confirm` 事件，`RunSnapshot.pending` 同时有值；循环此时不执行该调用，也不再请求模型。一次只有一个待确认请求；同一轮里的多个工具调用按顺序处理，各自暂停。

```ts
type PendingConfirmation = { requestId: string; callId: string; request: ConfirmationRequest };
type ConfirmationRequest = { action: ConfirmAction; tool: string; details: ConfirmationDetails };
type ConfirmAction = "send" | "cancelSend" | "organize" | "aiDraft" | "userDraft";
type ConfirmationDetails =
  | { type: "send"; accountName: string; accountAddress: string; to: MailAddress[]; cc: MailAddress[]; bcc: MailAddress[];
      subject: string; bodyPreview: string;            // 纯文本正文的前 300 个字符
      attachments: { fileName: string; size: number }[]; // 不含内嵌图片
      warnings: ("newRecipient" | "notInConversation" | "hasAttachments")[] }
  | { type: "outbox"; retry: boolean; senderAddress: string; subject: string; recipients: string[]; recipientCount: number } // 重试排队的发送，或取消排队
  | { type: "organize"; change: OrganizeChange; count: number; subjects: string[] }  // count 为目标中存在且在范围内的邮件数，subjects 最多 5 个
  | { type: "draft"; subject: string; origin: "user" | "mcp" | "ai"; change: ConfirmDraftChange };
type OrganizeChange = { type: "archive" } | { type: "unarchive" } | { type: "flags"; isRead: boolean | null; isStarred: boolean | null } | { type: "refresh" };
type ConfirmDraftChange = { type: "create" } | { type: "update"; fields: string[] } | { type: "delete" }
  | { type: "attachmentAdded"; fileName: string } | { type: "attachmentRemoved"; fileName: string };
```

- 请求由核心根据**当前数据**生成（草稿、发件箱项、邮件的现状），不使用模型对自己操作的描述；模型参数只决定查哪条记录。新建草稿时没有记录可查，`draft_create` 显示模型给出的主题，`draft_reply` 显示被回复邮件的主题。目标记录不存在或不在可用账号内时不弹确认，模型直接得到 `notFound` 类错误结果。
- 发信的 `warnings`：`newRecipient`——某个收件人（含抄送、密送）在该账号的本地缓存里从未出现在任何邮件的发件人、收件人、抄送，或本机已发送副本的收件人中；`notInConversation`——某个收件人不在本次运行中已读取或搜索到的邮件地址里；`hasAttachments`——有非内嵌附件。
- `assistantRespond` 只对该运行当前的 `requestId` 有效，且只能答一次。`approved: true` 时核心按**原参数**执行该调用（设置开关与账号范围会重新检查；草稿在这期间被改过时，工具自己返回 `conflict`，发信不会发出）；`false` 时模型收到“用户拒绝”的结果，该调用的活动状态为 `denied`。
- 10 分钟没有回应按拒绝处理（活动 `denied`，模型被告知用户没有及时回应）。取消运行或撤销同意时，等待中的请求随运行结束，运行为 `canceled`。
- 同一次运行（即同一条用户消息）里，被拒绝（含超时）的同一工具与同一参数不再弹出确认：模型直接得到“已拒绝”的结果。用户发出新消息后重新询问。
- 不认识的工具名从不执行也不询问，按 `denied` 处理。
- 错误：`notFound`（运行不存在）；`conflict`（运行不在等待、请求 id 不是当前待确认的那个、已被回应、已超时或已取消）。

**撤销整理。** 整理类工具直接执行成功后，`tool` 事件（与快照）里的 `ToolActivitySummary.changed.undo` 带有撤销所需的数据，只经由这条通向主窗口的事件到达界面，不进入模型看到的任何文字：

```ts
type ToolUndo =
  | { type: "archive"; token: string }                  // 归档与取消归档：一次性令牌，交给 emails_undo_archive
  | { type: "flags"; restore: FlagRestore[] };          // 标记已读 / 星标：调用前的值
type FlagRestore = { emailId: string; isRead: boolean | null; isStarred: boolean | null }; // 只含这次调用真正改动的字段
```

- 归档令牌就是核心整理服务发出的 `undoToken`，沿用其规则：10 分钟有效，对同一批邮件做过后续操作即失效，用过即作废；界面调用 `emails_undo_archive`，过期返回 `notFound` 时撤销按钮消失。
- 标记按 `restore` 分组：把 `isRead` 相同的邮件合成一次 `emails_set_flags(ids, "read", value)`，星标同理；这是写回原值，不检查之间是否有别的修改。
- 因此没有 `assistant_undo` 命令：核心不保存撤销数据，不增加状态，撤销与用户自己的整理共用同一条路径与事件。助手自己的整理同样会发出 `MailStateChanged`（`source: "ai"`，含 `undoToken`），列表据此刷新；工具事件里的 `undo` 只是把令牌与这次对话里的那一行对上。

**邮件摘要设置。** `assistant.summary` 为 `EmailSummarySettings { auto, senders, style, language, collapsed }`，默认 `{ false, [], "brief", { mode: "interface" }, false }`。`senders` 是小写地址，最多 500 个，重复项合并；`language` 为 `fixed` 时 `code` 必须有效。校验失败为 `validation`，`field` 为 `assistant.summary.senders` 或 `assistant.summary.language`；手写损坏的设置文件按字段修复，只丢弃有问题的字段。

**重做、继续与编辑。** 聊天运行可以改动已有的对话，而不只是追加一句（`features/ai/chat-messages.tsx` 的消息操作）。三个字段互斥，同时给出多个返回 `validation`（`field` 为 `edit`），都要求 `conversationId`。

- `regenerate: true`（`message` 必须为空）：丢弃最后一条用户消息之后的回复，重新回答这条消息。对话里没有用户消息返回 `validation`（`field` 为 `conversationId`）。
- `edit: n`（`message` 为改后的文字，规则同普通消息）：第 `n` 条用户消息（从 0 数）连同它之后的所有消息被移除，换成 `message`，再回答它。`n` 超出用户消息条数返回 `validation`（`field` 为 `edit`）。
- `continuation: true`（`message` 必须为空）：最后一条是助手回复时接着写下去（用户手动停止，或因长度上限被截断时），历史照旧；最后一条不是助手回复返回 `validation`。

重做和编辑要移除的部分里只要有一次改信、写草稿或发信的调用就返回 `conflict`：变动已经发生，不能从历史里抹掉；只读调用不妨碍。运行没能开始（例如运行数已满）时对话原样放回；开始之后，被移除的部分不再恢复，新的内容保存时从被移除的第一行写起，覆盖存储里的旧行。这些请求与普通消息一样受 `assistantBusy`、`assistantContextFull` 和同意校验约束，未同意时快照为 `awaitingConsent`，对话不变。`context` 照常只用于这次运行。

**已保存的对话。** 设置 `assistant.saveHistory`（默认 `true`，旧文件按 `true` 读取）决定聊天是否保存在本机（迁移 `0032`，设计见 [AI Runtime](../ai-runtime/README.md#4-运行生命周期)）。关闭只停止保存新的轮次，已有记录保留，直到用户删除；关闭期间的对话之后也不补存。四个命令只开放给主窗口，参数拒绝未知字段。`StartRun` 的聊天带已保存对话的 `conversationId` 时继续它：不在内存里就从本机读入，历史原样发给模型；不存在（含涉及的账号已被移除）返回 `notFound`，已有约 400 条消息返回 `assistantContextFull`。

```ts
type ConversationList = { items: ConversationSummary[]; nextCursor: string | null };  // 不透明游标；最新在前，最多保留 100 个
type ConversationSummary = { id: string; title: string; updatedAt: string; messageCount: number }; // title：第一条用户消息折成一行、最多 60 字符；messageCount：用户消息数
type ConversationDetail = { id: string; title: string; createdAt: string; updatedAt: string; turns: ChatTurn[] };
type ChatTurn =
  | { role: "user"; text: string; at: string }
  | { role: "assistant"; text: string;                 // 这条回复里模型写的全部文字（多步拼接，与实时的 RunSnapshot.text 相同）
      tools: ChatTurnTool[];                           // 按调用顺序；摘要里的 changed.undo 恒为 null
      reasoning: ChatTurnReasoning[];                  // 思考的各段，按顺序；旧记录为空
      confirmations: ChatTurnConfirmation[];           // 用户答过的确认，只有一行结果
      state: "completed" | "failed" | "canceled";      // 应用在回复中途退出的，读回来是 canceled
      finishedReason: FinishedReason | null;           // completed 时
      error: ErrorCode | null;                         // failed 时
      at: string };
type ChatTurnTool = { callId: string; name: string; status: ToolStatus; summary: ToolActivitySummary; textOffset: number };
type ChatTurnReasoning = { text: string; durationMs: number; textOffset: number; toolsBefore: number }; // text 为空：只有脱敏思考
type ChatTurnConfirmation = { callId: string; tool: string; action: ConfirmAction; outcome: "approved" | "denied" | "expired"; textOffset: number };
type ConversationsChanged = { conversationId: string | null; change: "saved" | "deleted" | "cleared" };
```

- `textOffset` 是该调用开始时回复文字已有的长度，按 UTF-16 码元计（与 `String.length` 一致），界面据此把工具行、思考行和确认行放回与实时相同的位置；思考段同一位置上的先后由 `toolsBefore` 决定（它之前已经开始的 `tools` 项数）；同一调用的确认与工具共用 `callId`，实时界面里带确认卡的工具不单独成行，读回来的做法相同。
- 保存的内容见 AI Runtime 第 4 节：不含撤销数据与待确认的请求；撤销令牌与旧标志在重启后失效，读回来的整理活动没有撤销按钮。回复里的邮件、文件夹与规则引用（`mailx://email/<id>`、`mailx://folder/<id>`、`mailx://rule/<id>`）就在 `text` 里，对应对象之后被删除时界面按普通文字处理。`assistant_respond` 另支持可选 `runRuleNow?: boolean`（仅在批准 `rules_upsert` 确认卡且用户显式勾选时立即对当前允许账号的收件箱执行一次规则）。
- 保存发生在一轮完整的工具往返之后和回复结束时；运行报告 `completed` / `failed` / `canceled`（被取消的在保存完成后释放对话）之前，正常结束的回复已经写入，所以界面收到结束事件后立刻查询列表就能看到它。
- `AssistantConversationsChanged` 是与 `AssistantEvent` 无关的核心事件，只表示“列表可能变了，请重新查询”：保存一轮（`saved`，带对话 id）、删除（`deleted`）、清除全部（`cleared`，`conversationId` 为 `null`）；移除账号后也发一条 `cleared`（涉及该账号的对话已在同一事务里删除）。事件可以丢，列表以查询为准。
- 涉及的账号取自工具调用的参数与结果里的 `accountId` / `accountIds`；只列出账号不算。

**同意规则。** 同意绑定“连接 id 与规范化的服务地址”（`AiConsent`，与翻译共用类型）：换连接或改地址需要重新同意，换模型、换密钥不需要。`assistantGrantConsent` 记录当前助手模型（`assistant.model`，缺省跟随 `ai.defaultModel`）所属连接，没有可用模型时返回 `aiNotConfigured`。同意只能由这两个命令设置与撤销；设置读取里 `assistant.consented` 可见，但写入会被忽略。

**错误码。** `assistantStart` 的失败：`assistantDisabled`（助手在设置里关闭）、`aiNotConfigured`（没有可用的模型或连接）、`assistantBusy`（已有 2 个进行中的运行，或该对话已有运行）、`notFound`（`conversationId` 不存在）、`validation`（`message` 为空或过长，`since` / `dayStarts` 无效，`occasion` 不在列表内）、`coreNotReady`。运行失败时快照的 `error` 为固定码：上述 `assistantDisabled`、`aiNotConfigured`，以及 `assistantContextFull`（对话接近模型上下文的八成，请新开对话）、`aiKeyRejected`、`aiQuotaExceeded`、`aiModelNotFound`、`aiRateLimited`、`aiRequestRejected`、`aiUnavailable`、`aiNetwork`、`aiProxy`（代理失败不回退直连）、`aiTimeout`、`aiInvalidResponse`、`internal`；含义同上文 AI 服务商一节，服务商原文不外传。工具失败不使运行失败：它是对应活动的 `failed` 状态与 `error` 摘要（`code` 为工具层固定码），同时作为错误结果交给模型。

### AI 写作（写信窗口与主窗口）

设计见[AI 交互界面 5.3](../architecture/ai-chat-ui.md#53-写信窗口的-ai-写作)与 [AI Runtime](../ai-runtime/README.md#2-两类运行)。状态：**已实现，仅有自动测试与浏览器预览**，未在桌面实机与真实服务商上验证。主窗口的内嵌写信区与每个写信窗口都可调用下列命令；写信窗口只能处理自己的草稿（草稿 id 必须等于窗口标签里的 id，否则拒绝，规则与 `drafts_get` 相同），主窗口可以跟随任意写作运行。参数拒绝未知字段。

| MailxClient 方法 | Tauri 命令与参数 | 成功结果 |
| --- | --- | --- |
| `composeAssistState()` | `compose_assist_state`，`{}` | `ComposeAssistState`；只读设置与连接名，不需要同意、不请求模型 |
| `composeAssistGrantConsent()` | `compose_assist_grant_consent`，`{}` | `AiConsent`；与助手的同意是同一条，绑定连接而不是窗口 |
| `composeAssistStart(draftId, task)` | `compose_assist_start`，`{ request: { draftId, task } }` | `RunSnapshot`（启动那一刻的快照） |
| `composeAssistCancel(runId)` | `compose_assist_cancel`，`{ runId }` | 空；已结束的运行保持原样 |
| `composeAssistSnapshot(runId)` | `compose_assist_snapshot`，`{ runId }` | `RunSnapshot`；结束后保留十分钟（最多 20 个），之后 `notFound` |

- 运行状态、事件与快照与其他运行相同；`RunKindTag` 为 `composeAssist`，`toolsAvailable` 恒为 `false`。没有同意时 `composeAssistStart` 返回已结束的 `awaitingConsent` 快照，什么都没有发给服务商；批准后重新启动一次。
- 草稿在助手“可用账号”之外或不存在时，`composeAssistStart` 直接返回 `notFound`，不创建运行。`draftId` 为空或过长、`task.text` 为空或超过 20,000 字符、说明为空或超过 2,000 字符、`task.language` / `task.style` 中的语言无效时为 `validation`，`field` 为 `draftId` / `task.text` / `task.instruction` / `task.language` / `task.style`。
- `compose_assist_cancel` 与 `compose_assist_snapshot` 只接受属于调用方草稿的写作运行：写信窗口只能跟随自己草稿的运行，主窗口可以跟随任意写作运行；其他运行的 id 按 `notFound` 处理，不区分“不存在”与“不可见”。
- 结果只是供编辑器预览的 Markdown。采用时由界面作为一次编辑器的编辑写入草稿，核心从不写草稿；被取消或失败的运行不会改动草稿。

**事件路由。** `AssistantEvent` 在 core 中另带一个只给宿主的 `draftId`（`Option<String>`，序列化时跳过、不生成到界面类型）：写作运行的事件由宿主发给持有该草稿的窗口——它的写信窗口，否则主窗口的内嵌写信区；其他运行仍只发给主窗口。界面收到的 `AssistantEvent` 与 `mailx://assistant` 载荷形状不变。

### 全局提示（Toast）

所有短提示都经由 `@/components/ui/toast` 的 `toast.info / success / error`，可在 React 之外调用，唯一的出口 `Toaster` 挂在应用根部、启动闸门之外，核心启动失败时也能提示。位置只有一处常量（`VIEWPORT_POSITION`），默认右下角。普通提示自动消失（信息 5 秒、成功 3 秒、错误 8 秒），最多同时显示 4 条；错误以 `role="alert"` 立即播报，其余走礼貌的 live region。关闭按钮在鼠标悬停或键盘聚焦进入提示后才对辅助技术可见，这是 Base UI 的设计。

### 新邮件通知

宿主通过进程内回调 `EventSink::on_new_mail` 接收一次通知候选和本轮收信的 `NewMailEvidence`。默认实现发出一次原有的 `CoreEvent::NewMail`。邮箱来源取自同步任务，收信规则、分类静音或主列表查询回退时标记受影响邮件的判定不完整。启用规则时，同一账号和邮箱来源内按整理键跳过的已处理邮件没有本轮判定证据。整理键使用可信的服务商对象标识或本地记录标识，仅有相同的 `Message-ID` 不足以判定为同一封邮件。同步或恢复写入分类、发件人规则、收信规则后，通过进程内的 `EventSink::on_synced_notification_rules_changed` 通知 Server 作废之前的候选。回调在账号锁内执行，宿主不得重入核心，默认实现无操作。POP3 首轮可能在写入完成标记前发出宿主事件，该轮邮件也标记为不完整。依赖可靠判定的投递须逐封检查并复核来源。附加信息只在回调期间有效，桌面、移动和 SSE 使用原有载荷。独立的 `on_inbox_arrivals` 仍接收通知静音前的可见未读邮件。

**判定在核心。** IMAP 头部同步以每个文件夹此前见过的最大 UID 为界，只考虑本轮新存入且 UID 更高的邮件。首次同步、UIDVALIDITY 变化后的整夹重建和补齐历史邮件都不触发通知。IMAP、Graph 和 EWS 只保留最近 24 小时收到的未读收件箱邮件。POP3 的 Server 自动投递要求首次收信已完成，之后按增量收取的新邮件判断，不按邮件头时间额外过滤 24 小时以前的邮件。首轮为空的收件箱完成之后，下一封到达的邮件可以通知。新邮件按“账号 × 同步轮次 × 文件夹”合并成一个 `NewMail { accountId, accountName, count, messages }`，`messages` 保留本轮全部到达邮件（发件人、主题、时间、邮件 id），供宿主从完整候选中识别验证码；普通摘要仍只列最新的 3 封发件人。已经入库的新邮件即使这一轮后面失败也会通知：游标已越过它们，以后不会再出现。

**设置也在核心，所有宿主一致。** `notifications` 设置节：`enabled`（默认开）、`showPreview`（默认开）、`whenFocused`（默认关）、`sound`（`system | chime | ding | droplet | bubble | marimba | sparkle | knock | chord | none`，默认 `system`）、`mutedAccounts`（账号 id 列表）、`trayFlash`（默认关，见下文“托盘图标闪烁”）。核心的 `NewMail::for_delivery(&settings)` 统一套用前三项中与内容相关的规则：总开关关闭或账号被静音时什么都不发；关闭预览时把 `messages` 清空，宿主只收到数量等摘要信息。Server 的外部通知模板始终只支持固定文字和数量，浏览器验证码提示还需单独授权。桌面以当前 `effectiveLocale` 调用 `NewMail::summary_localized(locale)` 生成标题和正文：一封时保留发件人与主题，多封时生成当前语言的账号摘要；空主题、计数和摘要模板来自共享资源。`summary()` 保留默认中文的兼容入口。`mutedAccounts` 保存时去空白、排序、去重，含空项或控制字符返回 `validation`（`field` 为 `notifications.mutedAccounts`）；手工编辑出的非法列表加载时整体清空。

**桌面宿主。** Linux 使用 `tauri-plugin-notification`；macOS（打包 `.app` 且 macOS 11+）使用原生 `UNUserNotificationCenter`（`objc2-user-notifications`）统一发送全部通知，包括无按钮通知、单封新邮件快捷操作、到期提醒快捷操作以及验证码复制 / 撤销通知，并由 `UNUserNotificationCenterDelegate` 的 `willPresentNotification:` 控制前台展示与系统提示音；未打包的 macOS 开发二进制（`tauri dev`、`cargo test`）自动回退到 `tauri-plugin-notification` + `mac-notification-sys`（由 `desktop/src/notifications/foreground.m` 为旧 delegate 补上 `shouldPresentNotification:`）。Windows 使用 WinRT Toast 协议激活（原生路径失败时退回插件）。窗口可见、未最小化且处于焦点时，除非开启 `whenFocused`，否则不弹通知（未读数照常更新）。提示音：`system` 由系统通知自带的默认提示音播放；`chime / ding / droplet / bubble / marimba / sparkle / knock / chord` 是 MailX 自带的短音效，在本机合成（几个正弦音加包络，没有音频文件），通知本身静音，由应用经默认输出设备播放，两者不会同时响；`none` 静音。点击通知本体时窗口被带到前台，并向页面发 `mailx://notification-open`（`{ accountId, emailId | null }`）：只有一封邮件时在阅读区打开它（不改动列表所在的邮箱；当前页面没有阅读区时，例如“此刻”、草稿和发件箱，先切到统一收件箱），多封时切到该账号的收件箱。关闭预览时通知不指向具体邮件，测试通知也同步隐藏快捷操作按钮。

| MailxClient 方法 | Tauri 命令与参数 | 结果 |
| --- | --- | --- |
| `testNotification()` | `notifications_test`，无参数 | 按已保存的设置发送一条示例通知（忽略“前台时不通知”） |
| `previewSound(sound)` | `notifications_preview_sound`，`{ sound }` | 播放 MailX 自带音效；`system` 与 `none` 不播放 |
| `onNotificationOpen(listener)` | 事件 `mailx://notification-open` | 通知被点击 |

**普通通知与快捷操作的平台差异（来自系统实现，尚未在全部真机组合确认）。** macOS：打包 `.app`（macOS 11+）启动时向 `UNUserNotificationCenter` 一次性预注册中英文全量 `UNNotificationCategory`（单封新邮件快捷操作的 15 种非空子集、到期提醒的「延后 1 小时 / 已知悉或结束关注」、以及验证码单按钮「复制验证码」与「撤销」），请求标识直接携带本次运行内有效的随机 UUID 令牌（与 Windows 共用最多 256 条 `OpenTargets`），单全局 delegate 异步回报点击与后台动作，无线程堆积；首次发通知或点击测试通知时按需请求系统通知权限；删除按钮标记为 `Destructive`，应用运行中点击快捷按钮均在后台静默执行而不唤起主窗口；退出后点击通知中心旧通知本体会启动应用，点击旧快捷动作令牌因已过期不会执行破坏性操作。未打包的开发模式（`tauri dev`）自动回退到 `mac-notification-sys`，以“终端”名义发出并最多同时等待 32 条点击线程，真实快捷操作效果以打包版本为准。Windows：与验证码通知共用按用户注册的协议激活，通知的启动参数只带一个本次运行内有效的随机标识（最多记住 256 条），在屏幕上或操作中心里点击都由正在运行的实例打开对应内容；标识已失效时只把窗口带到前台；MailX 没在运行时点击正文会正常启动它，点击旧快捷动作静默退出。Linux：取决于通知服务器，部分服务器不支持声音提示或点击回报；自带音效走 ALSA。

### 托盘图标闪烁

`notifications.trayFlash`（默认关，旧文件缺少该字段时为关）只在 Windows 生效。`NewMail` 到达时，若该开关开、`NewMail::for_delivery` 认为这批邮件会被通知（总开关开、账号未静音），且主窗口不在前台，宿主让托盘图标在当前图标与透明图之间每 500 ms 交替闪烁；已在闪烁时不重复开始，开始前在主线程上再确认一次主窗口不在前台，托盘图标不存在或图形无法生成时不开始。闪烁不受 `whenFocused` 影响，也与是否实际弹出通知无关。以下任一情况停止并恢复静态图标：主窗口获得焦点、被显示或重建后显示（从托盘、通知或菜单打开，即使没有焦点变化事件）、每次切换时发现主窗口已在前台或托盘图标已不存在、未读角标的数字变为 0、设置保存后 `trayFlash` 或通知总开关为关。所有图标变更在主线程依次执行，避免闪烁与停止交错。`app_get_lifecycle` 的 `trayFlashAvailable`（仅 Windows 为 true）决定设置页“新邮件通知”分组是否显示“托盘图标闪烁”开关；浏览器预览没有桌面宿主时显示，带 `?platform=` 的预览按所选平台取值。实现见 `desktop/src/tray.rs`。

### 应用图标未读角标

**数字与设置在核心，所有宿主一致。** `badge` 设置节：`enabled`（默认开）、`excludedAccounts`（不计入的账号 id 列表，默认空）。旧文件缺少该节时补默认值；`excludedAccounts` 与 `notifications.mutedAccounts` 规则相同：保存时去空白、排序、去重，含空项或控制字符返回 `validation`（`field` 为 `badge.excludedAccounts`），手工编辑出的非法列表加载时整体清空，类型错误的字段单独回到默认值。账号删除后列表中残留的 id 不再匹配任何账号，不影响计数。设置在所有平台保存。

`MailxCore::badge_count(&BadgeSettings) -> u32` 只读本地数据：各账号可选择的收件箱（`role = inbox`）`unreadCount` 之和，即侧边栏统一收件箱显示的同一个数，已扣除本机归档与等待删除的未读邮件；`countsKnown = false` 的收件箱不计入，避免用猜测显示偏小的数；`excludedAccounts` 中的账号不计入；`enabled = false` 时为 0。

**桌面宿主。** `desktop/src/badge.rs` 在后台按需重算，不依赖前端，主窗口隐藏时照常更新。触发：核心就绪、设置保存（`emit_settings_changed`）、`Sync`、`FlagWriteBack`、`MailStateChanged`（本机与 MCP 的已读、归档、取消归档及其撤销）、`Deletions`、`NewMail`、`AccountRemoved`，以及没有核心事件的本机删除、撤销删除和验证码复制后的清理与撤销。多次触发合并为一次：触发后等待约 300 ms 再在阻塞线程池读取，数字未变时不调用系统接口；核心未就绪或设置读取失败时保持图标原样。macOS 与 Linux 上计数为 0 时调用 `set_badge_count(None)` 清除，否则传入实际数字，由系统绘制。Windows 没有系统角标：宿主把数字画成 32×32 的红底白字图标（1–9，超过 9 显示“9+”），用任务栏叠加图标（`set_overlay_icon`）放在主窗口按钮上，为 0 时清除；叠加图标跟随任务栏按钮，窗口隐藏或释放后按钮消失，因此宿主记住最后的数字，主窗口每次显示或获得焦点时重新设置；主窗口不存在时本次应用视为未成功，下次重算时重试。同一个数字还驱动 Windows 托盘图标：大于 0 时图标右上角加蓝点，提示文字为“MailX · N 封未读”（随界面语言），为 0 时恢复原图标与“MailX”。图形在 `desktop/src/unread_icons.rs` 中由代码绘制，不另存美术资源；托盘图标按系统小图标尺寸（`SM_CXSMICON`，启动时读取）从 256px 应用图标按面积平均缩小后再加蓝点，不交给系统缩放，避免 Logo 笔画糊掉。`app_get_lifecycle` 的 `badgeAvailable` 告诉前端本平台能否显示角标（macOS、Linux、Windows 均为 true），设置页据此决定是否显示“应用图标角标”分组；浏览器预览没有桌面宿主时显示该分组，带 `?platform=` 的预览按所选平台取值。

Linux 使用 Tauri / tao 的 Unity LauncherEntry 实现：需要系统能加载 `libunity`，且桌面报告 Unity 启动器接口在运行；Tauri 按 `<productName>.desktop`（即 `MailX.desktop`）定位启动器条目。它与安装包生成的 desktop 文件名是否一致、哪些桌面环境实际显示，尚未实机确认，见[验证指引](../development/validation.md)。

### 验证码识别与复制（主窗口）

列表、阅读区和原生通知共用 `MailxCore` 的识别缓存与复制服务。UI 查询不套用通知的未读、INBOX 或短时间窗口规则；当前可见的已读、历史与归档邮件也可提供结果。未缓存正文只为疑似主题执行受限读取；已缓存正文可补充普通主题的识别。本机已发送副本和草稿不在此入口范围内。算法、1 MiB / 4 秒读取预算与缓存身份见[验证码识别](../architecture/verification-codes.md#7-共享识别状态与界面)。

| MailxClient 方法 | Tauri 命令与参数 | 结果 |
| --- | --- | --- |
| `getVerificationCode(emailId, allowFetch)` | `emails_verification_code_status`，`{ emailId, allowFetch }` | `VerificationCodeStatus { emailId, state, code, recognitionId }` |
| `copyVerificationCode(emailId, recognitionId)` | `emails_copy_verification_code`，`{ emailId, recognitionId }` | `VerificationCodeCopyOutcome { emailId, accountId, markedRead, cleanup, deletion }` |
| `undoVerificationCodeDelete(batchId)` | `emails_undo_verification_code_delete`，`{ batchId }` | `null`；在原有撤销期限内取消该次复制安排的清理 |
| `onVerificationCodeCopied(listener)` | `mailx://verification-code-copied` | 通知入口复制完成的 `VerificationCodeCopyOutcome`，不含码值；UI 自己发起的复制使用响应，不重复推送 |
| `onVerificationCodeChanged(listener)` | `mailx://verification-code-changed` | `{ emailIds }`；识别结果可用、通知清理或撤销后失效相应查询 |

三个命令均通过主窗口权限与来源检查，不向 composer、邮件正文 iframe 或 MCP 开放。`state` 为 `unchecked | ready | notFound | ambiguous | unavailable`；只有 `ready` 携带码值和识别凭据。凭据绑定当前邮件身份及原始正文版本，失效后需重读状态；前端不提交码值、清理开关或永久删除确认。

复制服务在核心服务锁内验证身份、调用宿主剪贴板回调，再根据实际写入时的 `mail.markVerificationMailReadAfterCopy` 与 `mail.trashVerificationMailAfterCopy` 分别决定是否标为已读与安排清理。返回成功只表示剪贴板写入成功，`markedRead` 表示本次是否把原本未读的邮件标为已读，清理单独表达：`disabled` 为未开启，`queued` 携带 `EmailDeletion`，`unavailable` 为无 Trash 或已在 Trash，`failed` 为复制成功但清理未完成。复制失败不改已读状态也不进入删除队列；删除排队始终拒绝永久删除。应用内 Toast 与原生通知撤销共用后端 5 秒期限，后台提示和失效行为见[复制后清理](../architecture/verification-codes.md#8-复制后标为已读移到已删除与撤销)。

Web 端先以 `allowFetch: false` 查询当前识别结果。仅当状态为 `ready`、码值非空且 `emailId` 和 `recognitionId` 均与点击时一致时，才尝试写入浏览器剪贴板。写入成功后再调用 `emails_copy_verification_code`，由服务端复核识别凭据并按设置处理邮件。

### 验证码通知（桌面）

`mail.autoCopyVerificationCodes` 为布尔值，默认 false，缺失或磁盘值非法时按 false 处理，IPC 非布尔值拒绝；通过邮件增强设置保存。启用后，可信桌面宿主在 `EventSink::on_inbox_arrivals` 收到真正新到达且未屏蔽的未读收件箱邮件时调用识别服务，再用 `copy_new_verification_code` 在核心服务锁内复核近期、未读 INBOX 和识别凭据后写入系统剪贴板。此路径完全独立于通知总开关、通知范围、账号 / 发件人 / 分类 / 收信规则静音通知，不提供任意文本写剪贴板的 IPC 或 MCP，不触发复制后清理；设置撤销、批次预算、重复抑制与顺序规则见[新邮件自动复制](../architecture/verification-codes.md#9-新邮件自动复制)。

允许通知内容预览时，宿主对真正新到达、主题疑似验证码的近期未读收件箱邮件进行本地识别。`MailxCore::notification_verification_code(email_id)` 是可信宿主使用的内部应用服务，最多 8 秒、2 个并发、完整 MIME 1 MiB；按账号路由只读获取且不改正文缓存或已读状态。下载后核对当前来源、revision、UIDVALIDITY 与邮件可见性。通知专用方法不直接对前端暴露；主窗口使用上面的共享状态与复制命令，没有新增 MCP 工具。

桌面每批最多探测 5 封、总等待上限 8 秒，识别成功后逐封通知并从普通摘要中移除，同批只响一次；失败、歧义、超限或超时沿用普通通知。Windows / macOS 提供显式复制按钮，Linux 只在通知文字中突出验证码。通知总开关、账号静音、前台通知与隐藏预览均适用；隐藏预览不抓取或显示验证码。

原生复制参数为当前进程的短期 UUID，动作最多有效 5 分钟，成功后消费；该参数绑定共享识别凭据。`notification_code_is_current(account_id, email_id)` 与最新通知设置共同复核动作，已读邮件可以复制，已删除、过旧或来源失效的邮件不能复制；撤销设置和最终副作用由宿主共享修订号与互斥边界。复制不激活窗口，正文点击继续打开邮件；Windows 通过专用协议和单实例转发支持通知中心激活，旧 token 在冷启动时不恢复。平台实现、预算和实测缺口见[验证码识别](../architecture/verification-codes.md#6-桌面通知接入)。

### 发送结果通知（桌面）

`Outbox` 事件把某项带入 `accepted`、`failed`、`unknown` 时，若主窗口不在前台（或用户开了“窗口在前台也通知”）且通知总开关为开，宿主发系统通知，标题分别对应“已发送”“发送失败”“可能已发送，需要确认”的当前语言译文。仅当设置 `notifications.showPreview` 为开时才读取并显示主题（无主题使用当前语言的占位文本）；关闭时正文为空，也不读取主题。`accepted` 静音，另两种用所选提示音。点击通知聚焦主窗口，并发送 `mailx://notification-open`，载荷 `{ accountId, emailId: null, outboxId }`（新邮件通知该字段为 `null`），主窗口据此选中发件箱项。

新邮件、发送结果和测试通知都按生成时的有效语言取资源；切换语言不撤回、不重发已显示的系统通知。通知过滤、隐私和声音规则沿用现状。共享文本与预览隐藏有自动测试，三平台真实通知显示和点击仍需按[验证指引](../development/validation.md#8-新邮件通知的手动验证)分别记录。

### 界面出错记录（主窗口）

| 方法 | 命令与参数 | 返回 |
| --- | --- | --- |
| `reportUiFailure(area)` | `diagnostics_report_ui_failure`，`{ area: UiArea }` | `null` |
| `getDiagnosticsOverview()` | `diagnostics_overview`，`{}` | `DiagnosticsOverview` |
| `exportDiagnostics()` | `diagnostics_export`，`{}` | `LocalSaveOutcome`（`saved` / `cancelled`） |

界面的某个区域渲染失败、换成兜底内容时调用，宿主写入一条 `ui_failure` 诊断事件。只接受固定的区域名（`UiArea`），不接受错误消息或调用栈，因为它们可能带出邮件内容。前端用 `reportFailureTo(client)` 调用，失败时忽略，不影响界面。

桌面主窗口的**设置 → 诊断日志**使用后两条命令，均只向主窗口开放，并要求宿主能力 `diagnosticLogs`（Web 宿主不可用，返回 `unsupported`）。`DiagnosticsOverview` 含 `{ fileCount, totalBytes, entryCount, errorCount, lastRecordedAt, lastErrorAt, recentErrors }`；`recentErrors` 最多 10 条、最新的在前，每项只含 `{ timestamp, event, detail }`，`detail` 是固定错误码、界面区域名、surface 或源码位置，不含错误消息或服务器文本。`exportDiagnostics` 先由宿主读取数据目录 `logs/` 中已有的当前文件与最多四份历史记录（按时间先后、只取已换行的完整行），再打开系统保存对话框，默认文件名 `mailx-diagnostics-YYYYMMDD-HHMMSS.jsonl`，用户取消返回 `cancelled`；不接受调用方提供的路径、内容或筛选条件。字段范围与隐私边界见[网络与安全](../architecture/network-security.md#8-日志和诊断)。

### 收发连接诊断与服务商帮助

`linuxdo`、`sina`、`189`、`feishu`、`lark`、`aliyun`、`aliyun-qiye`、`yahoo`、`yandex` 均是使用既有 `password/shared` 的 IMAP/SMTP 预设，不是新的认证或连接类型。LINUX DO 邮箱（`linuxdo`）精确匹配 `@linux.do` 并预填 `mail.linux.do`（端口 `993` / `465`，隐式 TLS）；新浪免费邮在新建时按 `sina.com` / `sina.cn` 选择各自明确登记的端点；189 邮箱（`189`）精确匹配 `@189.cn` 个人邮箱并预填 `imap.189.cn` / `smtp.189.cn`（允许用户在高级设置分别修改 IMAP / SMTP 登录用户名），不包含中国电信企业邮箱；飞书中国版（`feishu`）和国际版 Lark（`lark`）由用户显式选择，分别连接 `imap.feishu.cn` / `smtp.feishu.cn` 和 `imap.larksuite.com` / `smtp.larksuite.com`，不从企业邮箱地址推导服务商，也不跨服务重试；阿里云邮箱（`aliyun`）精确匹配 `@aliyun.com` 并预填 `imap.aliyun.com` / `smtp.aliyun.com`，阿里企业邮箱（`aliyun-qiye`）接受企业自定义域名并默认预填 `imap.qiye.aliyun.com` / `smtp.qiye.aliyun.com`（允许用户在高级设置修改为区域或旧版节点）；Yahoo 邮箱（`yahoo`）匹配国际版 Yahoo 域并显式拒绝 Yahoo! JAPAN（`@yahoo.co.jp` / `@yahoo.jp` / `@ymail.ne.jp`），预填 `imap.mail.yahoo.com` / `smtp.mail.yahoo.com`；Yandex 邮箱（`yandex`）接受个人后缀及 Yandex 360 自定义域名并默认预填 `imap.yandex.com` / `smtp.yandex.com`（允许用户在高级设置修改为 `imap.ya.ru` 等节点）。端口均为 993 / 465 隐式 TLS。各地址和凭证要求见[接入评估](../reference/mail-provider-preset-candidates.md)。验证和保存使用同一份表单配置；重开已保存账号不会重新套用预设。

QQ / Foxmail 使用 `providerId=qq`，网易 163 / 126 / yeah.net 分别使用 `netease163` / `netease126` / `neteaseYeah`，均复用既有 `password/shared` 认证。预设只为新账号填充端点：QQ 为 `imap.qq.com:993`、`smtp.qq.com:465`；网易分别为 `imap.163.com:993` / `smtp.163.com:465`、`imap.126.com:993` / `smtp.126.com:465`、`imap.yeah.net:993` / `smtp.yeah.net:465`，均为隐式 TLS。默认登录名为本次完整邮箱地址，授权码作为密码类秘密处理。已保存的端点、独立用户名、路由与凭证不会被预设覆盖；`providerId` 不授予新端点信任。原通用配置账号不自动迁移，VIP、企业及其他网易域名不套用这三个免费邮箱预设。

139 邮箱使用 `providerId=139`，仅精确匹配 `139.com`，默认 `imap.139.com:993` / `smtp.139.com:465` 隐式 TLS，沿用同一认证、路由和诊断流程。用户名默认完整邮箱地址，可在高级设置分别改为手机号等明确登录名；不自动轮换身份。向导说明需要先开启 IMAP/SMTP、使用客户端授权码，新生成授权码有效期为 90 天且以官方页面日期为准，广电号码暂不能开启授权码。普通认证失败只提供到期、撤销、服务开关与登录名的排查引导，不声称已精确识别原因；不新增自动续期、认证类型、数据库迁移或协议特判。已有用户手测反馈，逐平台、登录名、收发场景及别名的完整兼容证据仍待补充，见[接入评估](../reference/139-mail-integration.md)。

| MailxClient 方法 | Tauri 命令与参数 | 结果 |
| --- | --- | --- |
| `verifyAccountConnection(accountId, expectedRevision, signal?)` | `accounts_verify_connection`，`{ request: { accountId, expectedRevision, verificationId } }` | `AccountConnectionVerification` |
| adapter 的 AbortSignal 处理 | `accounts_cancel_verification`，`{ request: { accountId, verificationId } }` | 无数据；只取消对应尝试 |
| `openProviderHelp(providerId)` | `accounts_open_provider_help`，`{ providerId }` | 无数据；仅接受 `qq`、`netease163`、`netease126`、`neteaseYeah`、`139`、`189`、`icloud`、`gmail`、`sina`、`feishu`、`lark`、`aliyun`、`aliyun-qiye`、`yahoo`、`yandex`，由系统浏览器打开对应的固定官方客户端凭证指引 |

上述命令只向受信主窗口开放，诊断和取消还要求核心 Ready；写信窗口和邮件正文不能调用。两个 ID 均为 UUID，verificationId 由 adapter 为每次尝试新建；未知顶层字段被拒绝。帮助命令不接受客户端 URL，未知 providerId 返回固定参数错误，不扩大任意外链打开权限。

核心在准备登录计划和返回报告前检查账号连接 revision；开始时版本不同或检查期间连接已更新则返回 `conflict`。网络操作前释放账号存储锁；IMAP 与 SMTP 均经过已保存账号路由、凭证端点信任和 TLS 校验，自定义代理失败不回退直连。同账号最多一个诊断，重复尝试返回 `conflict`；取消按账号与 verificationId 隔离，支持取消请求先于诊断注册到达，不让旧取消中止新尝试。

整次调用共用 45 秒预算，覆盖计划准备、两协议并行探测和最终版本核对。取消或超时丢弃在途网络会话；准备/版本核对的等待也受同一预算和取消信号控制。已经进入系统凭据库的同步操作不能强制中断，但它恢复后会检查取消/期限，不继续发起新网络请求。

IMAP 仅建立有界会话、LOGIN、CAPABILITY、按能力发送 ID、NOOP 和退出；不执行 LIST、FETCH 或写标记。SMTP 复用正式发信的 TLS/EHLO/AUTH 路径，认证后只 QUIT，不执行 MAIL、RCPT、DATA。诊断不创建草稿或发送队列项，不改变 `connectionStatus=unverified`，也不持久化成功结论。

```ts
type ProtocolVerification = {
  status: 'verified' | 'failed';
  stage: 'configuration' | 'connection' | 'tls' | 'authentication' | 'mailbox' | 'complete';
  code: 'credentialUntrusted' | 'credentialMissing' | 'secretStore' | 'network' | 'proxy'
    | 'tls' | 'timeout' | 'authentication' | 'providerPolicy' | 'authUnavailable' | 'serverBusy' | 'protocol'
    | 'cancelled' | 'unsupported' | 'configuration' | null;
};
type AccountConnectionVerification = {
  accountId: string;
  revision: number;
  imap: ProtocolVerification;
  smtp: ProtocolVerification;
};
```

成功项为 `verified/complete/null`；失败项只包含固定阶段和原因码，不包含服务端原始回复、目录名、邮件或秘密。网页根据当前语言显示消息。QQ 与网易按各自官方规则提供认证失败排查步骤；明确的 IMAP `Unsafe Login` 信号归为 `providerPolicy`，提供安全策略引导。未开服务、错误或撤销授权码在缺少明确信号时仍只是通用认证拒绝，不自动细分或断言凭证无效。

报告仅对这次探测的配置版本有效。切换账号、关闭界面、取消或连接版本变化都会取消旧尝试并丢弃迟到结果。收信和发信结果分别展示，“登录验证通过”明确不代表实际邮件投递或完整服务商兼容通过。

### 添加前测试登录

添加向导可调用独立的草稿配置验证，无需先保存账号；适用于手动配置及全部已实现服务商。现有已保存账号的验证接口与 revision 校验保持不变。

| MailxClient 方法 | Tauri 命令与参数 | 结果 |
| --- | --- | --- |
| `verifyDraftConnection(connection, signal?)` | `accounts_verify_draft_connection`，`{ request: { verificationId, connection: ConnectionInput } }` | `DraftConnectionVerification` |
| adapter 的 AbortSignal 处理 | `accounts_cancel_draft_verification`，`{ request: { verificationId } }` | 无数据；仅取消对应草稿尝试 |

```ts
type DraftConnectionVerification = {
  verificationId: string;
  imap: ProtocolVerification;
  smtp: ProtocolVerification;
};
```

两个命令仅可信 main 窗口且核心 Ready 时开放；写信窗口及正文不能调用。`verificationId` 是 adapter 为每次尝试生成的 UUID，返回 ID 不匹配按固定通信错误处理。输入使用创建时的字段规范化与校验，只支持本次提供的密码类秘密，shared、separate 和代理凭证均必须使用 `replace`；`keep` 返回固定字段错误，OAuth 仍不支持。

后端纯内存准备 IMAP / SMTP 登录计划，不获取 AccountService 锁、不读写数据库、不访问 SecretStore、不创建临时账号或后台同步。两协议按当前输入的独立端点/登录名/凭证及同一所选路由执行，TLS 校验和代理失败不回退直连的规则不变。`inherit` 沿用当前应用默认直连；图片代理 DNS 许可不用于邮件登录。

一次探测共享 45 秒总预算，涵盖参数准备、两协议网络探测及收尾；两协议并行并分别返回固定结果。复用上述 IMAP LOGIN/CAPABILITY/可选 ID/NOOP/退出和 SMTP EHLO/AUTH/QUIT，不获取目录、邮件或标记，不进入发件队列，不更新持久化连接状态。未保存尝试使用独立单一在途槽，不占用已有账号诊断；并发返回 `conflict`。取消支持先于注册到达，按尝试 ID 隔离，不能用旧取消影响新请求；超时、取消均关闭在途会话。响应只含固定阶段和原因，不回传凭据、端点或原始服务端文字。

测试是可选操作，成功只证明本次登录探测，不证明实际投递。字段变化、下一步、返回、关闭或卸载会取消并丢弃旧报告；测试完成和取消保留本地表单输入以便修正或保存，退出/最终提交继续遵循已有秘密清理规则。浏览器 mock 返回合成结果，不连接邮箱服务商。

### 自建 Exchange（EWS）账号与自动发现

账号的连接字段为互斥分支：旧格式继续使用顶层 `imap` / `smtp`，EWS 使用 `backend: "ews"` 和 `ews: { url, username, trustedCertificate? }`：`url` 为 `https`，或用户确认后的 `http`；`trustedCertificate` 只能与 `https` 同用，格式与 IMAP / SMTP 相同，否则返回 `validation`（字段 `ews.url` / `ews.trustedCertificate`）。验证结果的 `ews.code` 为 `certificate` 时同样带回证书摘要。创建和连接更新沿用同一接口，EWS 只接受 `password/shared` 的 `SecretUpdate`。返回的认证摘要为 `{ kind: "ewsNtlm", credential: AuthenticationSummary }`，没有 IMAP/SMTP 占位端点；已保存账号禁止直接切换协议。旧账号、恢复日志及创建请求 canonical 的兼容边界见[Exchange 接入](../architecture/exchange-ews.md)。

`accounts_discover_ews_settings` 仅授权受信主窗口，参数为 `{ request: DiscoverEwsSettings }`：

```ts
type DiscoverEwsSettings = {
  emailAddress: string;
  route: RouteInput;
  targetGrant: string | null;
  username: string | null;
  password: string | null;
};
type EwsSettingsDiscovery = {
  status: "found" | "authRequired" | "confirmationRequired" | "notFound"
    | "rejected" | "network" | "proxy" | "tls" | "timeout" | "unsupported" | "protocol";
  endpoint: { url: string; username: string } | null;
  source: string | null;
  targetGrant: string | null;
};
```

首次发现不带密码。需要认证或目标确认时，核心返回一次性、不透明的 `targetGrant`；后续请求必须匹配授权邮箱和具体目标，授权有短有效期、不得重放。发现不持久化凭据，不扩大到响应中的其他目标。网络失败返回固定类别，自定义代理失败不直连。接口不向 composer、邮件正文 iframe 或 MCP 开放。

已有账号和草稿连接验证报告都可增加 `ews: ProtocolVerification`。存在该字段时展示单条 Exchange 结果，旧 `imap` / `smtp` 字段只作为兼容结构、不表示进行了这两种协议验证；它们标为不支持。无 `ews` 字段的旧账号报告语义不变。EWS 验证只认证并执行只读操作，不发送邮件。

发件箱 `serverReply.code` 对 SMTP 保持数字，对 EWS 为 `null`，不伪造 SMTP 返回码。旧持久化数字记录仍可读取，accepted/failed/unknown 状态语义不变。

### POP3 账号、服务器副本策略与首次同步选项

POP3 使用互斥连接分支 `backend: "pop3"`：`pop3: { host, port, tls, username, trustedCertificate?, leaveOnServer, leaveOnServerDays?, deleteOnServerWhenDeletedLocally, markHistoryReadOnFirstSync, initialSyncCompletedAt?, supportsUidl?, supportsTop? }`，可选的 `smtp: { host, port, tls, username, trustedCertificate? }`。没有 SMTP 时账号只收信。密码认证使用独立形状 `{ kind: "password", mode: "pop3", password: SecretUpdate, smtpPassword: SecretUpdate | null }`：收信与发信是两个秘密，配置了 SMTP 时 `smtpPassword` 必填，否则必须为空；POP3 不接受 OAuth 或其他密码模式，其他后端也不接受 `mode: "pop3"`，两种情况都返回 `validation`（字段 `authentication`）。返回的认证摘要为 `{ kind: "pop3", pop3: { id, generation, credentialConfigured, trust }, smtp? }`，没有 SMTP 时省略 `smtp`；摘要不含密码。

```ts
type LeaveOnServerPolicy = "keepForever" | "deleteAfterFetch" | "deleteAfterDays";
type Pop3Connection = {
  host: string; port: number; tls: TlsMode; username: string; trustedCertificate?: string;
  leaveOnServer: LeaveOnServerPolicy; leaveOnServerDays?: number;
  deleteOnServerWhenDeletedLocally: boolean;
  markHistoryReadOnFirstSync: boolean;
  initialSyncCompletedAt?: string; // 只读：同步轮次写入，输入被丢弃
  supportsUidl?: boolean;         // 只读：CAPA 探测结果，输入被丢弃
  supportsTop?: boolean;          // 只读：同上
};
```

服务器副本策略（产品定案）：

- **按天删除以首次完整拉取为起点。** `deleteAfterDays` 从该邮件第一次完整下载到本机的时间（`fetched_at`）起算，使用保存时的当前天数；改天数立即按新值生效，不需要重新同步，也不看邮件头 `Date`。
- **默认保留全部副本，且不与联动删信并存。** `leaveOnServer` 默认 `keepForever`、`deleteOnServerWhenDeletedLocally` 默认 `false`。`deleteAfterDays` 必须携带 1–3650 的 `leaveOnServerDays`，其他策略不准携带（字段 `pop3.leaveOnServerDays`）。`keepForever` 与 `deleteOnServerWhenDeletedLocally = true` 互相矛盾，同样返回 `validation`（字段 `pop3.deleteOnServerWhenDeletedLocally`），工作线程遇到旧数据里的这种组合也不会删服务器副本。
- **无 UIDL 仍允许用户删服，但联动删信不执行。** 服务器不支持 `UIDL` 时，`deleteAfterFetch` 与 `deleteAfterDays` 照常生效（按天删除在每轮用指纹重新匹配后发出 `DELE`），但「在本机删除时也删除服务器副本」不会把邮件推进为删服——没有稳定编号就无法跨轮确认为同一封。界面在选中会删信的策略时显示风险提示（`supportsUidl === false` 且策略不是 `keepForever`），保存本身不被拒绝。
- **首次同步默认保留未读，选项只生效一次。** `markHistoryReadOnFirstSync` 默认 `false`；打开后，账号第一轮完整同步结束时把当时已在收件箱的邮件标为已读，只执行一次。关闭时首轮同样写入完成时刻，因此之后再打开不会追溯处理。`initialSyncCompletedAt` 非空表示机会已经用过，界面据此禁用开关；客户端提交该字段会被忽略，切换收信服务器（新的邮箱来源）时它随旧来源清空。

`supportsUidl` / `supportsTop` 是服务器事实而非设置：由同步轮次在 `CAPA` 后写入，连接保存与输入校验都会丢弃客户端提交的值；`supportsUidl` 为 `false` 后同步改用指纹身份，探测永远不会改写用户已选的删服策略。

POP3 的服务器副本策略与首次同步选项没有独立的设置命令：界面通过 `accounts_update_connection` 提交完整连接（`expectedRevision`、密码用 `keep`），成功后推进 `revision` 并重连。`.pop3` 端点校验字段沿用 IMAP：`pop3.host`、`pop3.port`、`pop3.username`、`pop3.trustedCertificate`（`none` 时不得携带，格式不符返回 `validation`）。`initialSyncCompletedAt`、`supportsUidl`、`supportsTop` 即使出现在请求里也不会被保存：完成时刻由输入校验清空，探测结果只由同步轮次写入；请求中的未知字段仍被拒绝。

连接验证（`accounts_verify_draft_connection` / `accounts_verify_account_connection`）对 POP3 复用既有报告结构：`imap` 槽承载收信服务器结果，`smtp` 槽承载可选的发信服务器结果；没有 SMTP 时 `smtp.status` 为 `failed`、`code = unsupported`（阶段 `configuration`），这只表示没有可验证的发信端点，不代表收信失败。`imap.status = verified` 表示问候、`CAPA` 与 `USER` / `PASS` 登录成功，验证只登录并 `QUIT`，不读邮件、不改状态。`certificate` 结果同样带回被拒证书摘要，用户把其中的 `sha256` 写入 `pop3.trustedCertificate`（或 `smtp.trustedCertificate`）再保存。持久化的同步状态、新邮件通知与失败分类见[邮件同步](../architecture/mail-sync.md#pop3-serial-sync)。

POP3 账号的本地文件夹（预置的「已发送」「已删除」）在列表中照常出现，`folders_list` 等读取接口不做特殊处理；「移动到…」「保存到本地文件夹…」与删除规则见下文对应章节，POP3 邮件移入本地文件夹时同时写入 `pop3_uidl_state.deleted_locally_at`。收信服务器变更属于新邮箱来源，旧来源中只在本机的邮件未确认销毁时返回 `authoritativeDestroyConfirmationRequired`（附 `affectedCount`），与 EWS / IMAP 相同；界面在 POP3 连接表单里用 `confirmAuthoritativeDestroy: true` 二次提交。

### 移除本机账号

`MailxClient.removeAccount(request)` 调用主窗口专用 `accounts_remove`，参数为 `{ request: { accountId, expectedRevision } }`。UUID 和版本由 core 校验，未知字段被拒绝，启动必须 Ready；写信窗口、邮件正文、HTTP 和 MCP 没有此操作权限。

```ts
type RemoveAccountRequest = { accountId: string; expectedRevision: number; confirmAuthoritativeDestroy?: boolean };
type AccountRemoval = { accountId: string; draftIds: string[]; credentialsPending: boolean };
```

`MailxCore::remove_account` 在与发送领取共享的服务锁和删除事务内检查连接版本、队列状态与本地唯一邮件保护。有 `sending` 项返回 `alreadySending`，版本不匹配返回 `conflict`；账号包含未删除的 `authoritative` 邮件或尚未解决的移动记录，且 `confirmAuthoritativeDestroy` 未设为 `true` 时返回 `authoritativeDestroyConfirmationRequired`（附 `affectedCount`），以上均不修改数据；未知账号且无删除收据为 `notFound`。成功清除该账号所有来源的配置、邮件引用、草稿与发件记录，保留删除收据和创建请求墓碑；以同一账号 ID 和原版本重试返回原来的 `draftIds`，凭证待清理状态按当时结果返回。旧创建请求 ID 返回 `idempotencyConflict`。

该操作不联系服务商、不发送 IMAP 删除命令，也不撤回已提交邮件或撤销服务商授权码。终态和 `unknown` 发件记录随账号清除，确认文案必须始终说明邮件可能已经送达。有在途 SMTP 时拒绝移除，不强制中断后声称发送已撤销。

提交后退休同步/写回、正文、空闲发信和诊断任务，撤销正文令牌、外链确认和远程图片权限。core 发 `AccountRemoved`，desktop 向可信 main/composer 窗口广播 `mailx://account-removed`，载荷为 `AccountRemoval`，随后发各实际删除草稿的 `mailx://drafts` Deleted 事件。前端 `onAccountRemoved` 清理查询与选择，写信窗口以 `draftIds` 判断自身是否应停止保存并直接关闭；不以打开窗口时的旧账号猜测。

同一事务还会删除涉及该账号的已保存助手对话（见“AI 助手”一节的“已保存的对话”），核心随后再发一条 `AssistantConversationsChanged`（`cleared`）。

`credentialsPending=true` 表示本机移除已提交，但部分 SecretStore 删除尚未完成；提示待清理并允许应用后续重试，不能作为账号删除失败重试创建。缓存文件、共享引用和恢复边界见[账号配置](../architecture/account-configuration.md#6-操作与后台任务契约)。


## 桌面主窗口关闭与后台运行

已实现，平台真机验证范围见[验证指引](../development/validation.md)。仅 main 可调用下列命令，仍使用来源校验与 `ApiResult`；不向邮件正文或写信窗口开放应用退出控制。

| 命令 | 参数 | 返回数据 |
| --- | --- | --- |
| `app_get_lifecycle` | 空对象 | `{ platform, backgroundAvailable, badgeAvailable, trayFlashAvailable, closeRequestId, releaseRequestId, quitting, quitRequestId, quitTimedOut, revision }` |
| `app_resolve_close` | `{ requestId, action: "background" \| "quit" \| "cancel", remember: boolean }` | `null` |
| `app_quit` | 空对象 | `null`；发起真正退出，不询问关窗偏好，立即隐藏可见窗口与托盘并在后台完成收尾 |
| `app_cancel_quit` | `{ generation?: number \| null }` | `null`；指定代际时仅取消该轮，否则取消当前尚未提交的退出（主窗口保存失败回滚时使用，并恢复隐藏窗口与聚焦主窗口） |
| `app_confirm_quit` | `{ generation: number }` | `null`；主窗口确认该轮设置写入完成，不销毁主窗口 |
| `app_confirm_background_release` | `{ generation: number }` | `null`。隐藏的主窗口确认保存及待处理任务已完成，缓冲后在主线程复核编号、窗口可见性和后台入口。重开窗口会撤销本轮编号，迟到的确认不能释放窗口。 |
| `app_cancel_background_release` | `{ generation?: number \| null }` | `null`。保存失败时撤销本轮释放，保留原窗口和编辑内容。 |
| `app_desktop_ready` | `{ ready: boolean }` | `null`；工作台已注册托盘动作监听 |

`mailx://lifecycle` 向 main 推送同形快照；先订阅再读快照，按 revision 丢弃旧结果。closeRequestId 为 null 或当前待处理请求的编号，重复关窗不建立第二个弹窗。过期或重复提交返回 conflict。后台不可用时不能选择 background；能力在保存期间消失也保留窗口。取消不写偏好；勾选记住后选择后台或退出才原子更新 `general.closeBehavior`，并发送既有 settings-changed 事件。保存失败保留弹窗，不隐藏也不退出。

`general.closeBehavior` 为 `ask`（默认）、`background`、`quit`；`general.showMenuBarIcon` 与 `general.showMenuBarUnreadCount` 均默认 true，均仅 macOS 使用（后者开启且菜单栏图标可见、存在未读角标数时，在保留 Dock 图标的同时于菜单栏图标旁常显未读数）。旧文件自动补默认值，已经保存的 `false` 仍保留，设置仅影响下一次关窗。macOS 默认通过 Dock 恢复。`general.hideDockInBackground` 默认 false，开启后仅在菜单栏入口可用时隐藏 Dock；Windows/Linux 需要托盘入口，Linux 还检查 AppIndicator 运行库与当前桌面宿主。运行库加载失败时主窗口仍可使用，`backgroundAvailable` 为 false。已记住 background 但当前不可用时重新询问，保留原偏好，不静默退出。

`general.linuxGraphicsCompatibility` 为本机图形兼容模式，默认 false，关闭时可省略。仅 Linux 桌面显示，在完全退出并重启后生效。开启时请求 WebKit 避开 DMA-BUF 渲染路径，显式设置的 WebKit 渲染环境变量优先。该偏好不随跨设备同步传输。

`mailx://desktop-action` 定向发送给主工作台。托盘动作载荷为 `"settings"` 或 `"compose"`，应用菜单跨窗口转发的载荷为 `{ menuCommand: id }`，两者复用同一订阅和 ready 确认。主窗口收到转发后按当前界面状态执行命令，操作不可用时给出提示。托盘的打开窗口、立即同步和退出由 Rust 宿主执行。普通最小化保留平台原生行为，关窗隐藏不暂停收发任务。


### MCP 整理工具的本地状态事件（2026-11-03）

`CoreEvent::MailStateChanged` 由 desktop 转发为 `mailx://mail-state-changed`，包含 `accountIds, emailIds, source, kind, changedCount, undoToken`。账号与邮件引用只用于刷新，不含正文；emailIds 是有界提示，前端同时刷新列表、详情和目录计数，不能只依赖提示列表覆盖全部共享 Message-ID 副本。source 为 user / mcp / ai；kind 为 flags / archive / unarchive / undoArchive / snooze / unsnooze / undoSnooze / snoozeAwakened / watchReply / unwatchReply / undoWatchReply / reminderDue / reminderDismissed / tags。

### 统一提醒与关注回复（多宿主共享 RPC 与事件）

延后提醒（`snooze`）与发件关注回复（`watchReply`）统一纳入提醒通道，通过 `host-rpc` 向桌面端、自托管服务端与移动端提供共享命令：

| MailxClient 方法 | 共享 RPC 命令 | 行为 |
| --- | --- | --- |
| `watchReplyEmails(emailIds, dueAt, partial?)` | `emails_watch_reply` | 为已发送 / 本机发件副本开启或修改关注回复截止时间（RFC 3339 UTC，未来 1 年内），返回精确撤销令牌 |
| `unwatchReplyEmails(emailIds, partial?)` | `emails_unwatch_reply` | 取消或结束关注回复，返回精确撤销令牌 |
| `undoWatchReply(undoToken)` | `emails_undo_watch_reply` | 撤销最近一次关注回复变更 |
| `listReminders(accountIds?)` | `reminders_list` | 返回 `RemindersSnapshot`（当前到期列表 `due`、未到期计数 `upcomingCount` 与按账号汇总 `accounts`） |
| `dismissReminders({ reminderIds, emailIds })` | `reminders_dismiss` | 显式确认已到期的延后提醒或结束超期关注回复 |
| `snoozeReminder(reminderId, until)` | `reminders_snooze` | 将到期提醒再次延后至指定时间 |

写信入队请求 `QueueSendRequest` 增加可选字段 `watchReplyUntil`（必须在 `scheduledAt ?? now` 之后且不超过 1 年），发件箱投递并在服务器副本核对（含服务商重写 `Message-ID`）时自动延续关注；取消定时发件或删除发件箱项时自动清理未发出的关注。列表查询 `EmailListQuery` 新增 `reminderFilter`（`all` / `due` / `snoozed` / `watching`）供「提醒与跟进」统一视图使用，以及 `includeOverdueWatches` 供收件箱置顶展示超期未获回复发件（受 `mail.resurfaceOverdueWatchInInbox` 控制，默认开启）。

后台提醒调度循环将到达截止时间的延后邮件与关注回复汇总为 `CoreEvent::RemindersDue`（desktop 转发为 `mailx://reminders-due`），并通过持久化的 `notified_at` 保证离线/关机后重启补发一次。提醒通知独立于被动新邮件过滤（不受 `priorityOnly`、账号静音、发件人静音及前台静默抑制限制），由 `notifications.remindersEnabled`、`notifications.remindersInAppBanner`、`notifications.remindersTrayFlash`（Windows）与 `badge.includeReminders`（默认开启，自动避免与未读邮件重复计数）控制；Windows 原生提醒通知在允许预览时提供「延后 1 小时」与「已知悉 / 结束关注」快捷操作按钮。

UI、MCP / AI 的归档或取消归档都使用精确撤销回执；Agent 变更经事件显示提示，UI 自己的调用使用返回回执避免重复提示。可选 undoToken 经主窗口 `emails_undo_archive` 命令（`{ undoToken }`，返回空）调用核心 `undo_archive`，只恢复该批次真实改变的归档键。已有状态不反转；后续对同一键的操作、账号来源改变、回执过期或重复使用使撤销失败。内存回执最多 100 条，有效 10 分钟，重启失效；token 不出现在 MCP 结果中。正常归档数据仍持久化。

共享工具层已提供 `show_in_app`（给 `draftId`）：先检查账号范围，再经宿主打开 / 聚焦已有草稿，固定 fresh=false，保留退出与异步建窗检查。该工具不发送或删除草稿。
