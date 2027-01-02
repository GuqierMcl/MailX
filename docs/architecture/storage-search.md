# 存储、搜索与备份

状态：**账号、邮件缓存、草稿、发送队列、邮件整理与本地全文搜索已有实现 / 备份工具为 Planned**。存储使用 `rusqlite`，迁移清单以 [migrations.rs](../../core/src/storage/migrations.rs) 为准，升级语义见[数据库迁移与启动](database-migrations.md)。本文描述数据边界与一致性规则，具体平台、服务商和搜索测试结果见[验证指引](../development/validation.md)。

## 1. 所有权与目录

桌面使用以产品名命名的 `MailX` user-data-dir（Tauri `app_data_dir()` 的同级目录，不含 identifier）；路径由宿主注入，不在仓库或当前工作目录存生产数据。未来 Web 使用容器 `/data`。每个目录加实例锁，桌面、server 和 MCP bridge 不得各自打开独立写入核心。SQLite 位于本地磁盘，不能把运行中的数据库放在 NFS / SMB 共享目录。

```text
user-data-dir/
  mailx.sqlite3             # 账号、邮件缓存、草稿、发送队列、整理状态与全文索引
  mailx.sqlite3-wal / -shm  # SQLite 管理的运行文件
  mailx.lock                # 核心实例持有的文件锁
  blobs/<前两位>/<SHA-256>  # 原始 MIME、草稿附件与发送快照
  image-cache/              # 已验证的远程图片与头像，可清理
  settings.json             # 应用偏好，不存邮箱凭证
```

正文 blob 按内容哈希保存，临时文件与最终文件在同一文件系统；不保存主题或文件名作为路径。

密钥不在该 SQLite 中明文保存。桌面存系统凭据库，后续服务端计划用外部注入主密钥保护独立密钥库，详见[网络与安全](network-security.md)。正文和附件首版默认不做应用层整体加密，磁盘与备份的加密由部署者承担。

WAL 允许并发读取但仍只有一个写入者，且依赖本机共享内存。核心持有单个主写入 `AccountService`（串行化写事务与目录文件锁）及有界只读 WAL 快照连接池 `ReadServicePool`（默认 4 条 `PRAGMA query_only = ON` 连接，参见 [ADR 0007](../adr/0007-wal-read-snapshot-pool.md)），宿主在阻塞线程调用；网络 I/O 不持存储锁，列表、全文搜索、概览与常规邮件读取在后台同步 `BEGIN IMMEDIATE` 写事务期间直接命中一致快照而不排队。[SQLite WAL 文档](https://www.sqlite.org/wal.html)。

## 2. 当前表与后续邮件模型

账号相关 ID 使用 UUID 字符串，时间当前存 UTC RFC 3339 文本。`accounts`、`mail_connections`、`auth_profiles`、`network_routes` 的关系与字段见[账号配置](account-configuration.md)；`create_requests` 记录不含秘密的创建幂等信息，`credential_journal` 记录可恢复的配置快照与秘密引用，`schema_migrations` 记录版本及 checksum。当前没有旧草案中的账号级单一 `auth_kind` 或混合接收/发送配置字段。

`accounts.use_provider_icon`（v12）以 0 / 1 保存是否使用可用服务商图标的资料偏好，默认 1。已有账号升级后和缺少此字段的旧账号快照 / journal 均默认启用。更新此偏好不推进连接 `revision`、不修改凭证或重启同步；连接更新与 journal 恢复不覆盖已保存的偏好。

### 已建邮件表

| 表 | 实际字段与结构 | 关键约束 |
| --- | --- | --- |
| `folders`（v2） | id、account_id、mailbox_source_id、remote_name、parent_id、name、delimiter、role、selectable、attributes、unread_count、total_count、uid_next、uid_validity、synced_at | `UNIQUE(account_id, mailbox_source_id, remote_name)`；v3 增加 `folders_identity(id, account_id, mailbox_source_id)` 唯一索引 |
| `folder_sync_cursors`（v3） | folder_id、uid_validity、window_start、window_capped、backfill_done、highest_uid、updated_at | folder_id 是主键，外键引用 folders 并级联删除；`highest_uid` 为 IMAP 专用水位，非 UID 协议改由 `folder_seq` 维护 |
| `folder_seq`（v54） | folder_id、generation、highest_uid | folder_id 外键引用 folders 并级联删除；非 UID 协议（EWS、POP3）与本机文件夹的唯一单调本地铸号器，`highest_uid` 只增不减；POP3 预置的三个文件夹都以代理代际 `1` 建于此处 |
| `pop3_connections`（v59，v60 加两列） | account_id、host、port、tls、username、auth_profile_id、trusted_certificate、supports_uidl、supports_top、leave_on_server_policy、leave_on_server_days、delete_on_server_when_deleted_locally、mark_history_read_on_first_sync、initial_sync_completed_at | account_id 为主键并随账号级联删除；复合外键指向同账号的 `auth_profiles`（可延迟）；`trusted_certificate` 为 64 位小写十六进制且仅 `tls <> 'none'` 可填；天数只在 `deleteAfterDays` 时存在（1–3650），其他策略必须为空；策略默认 `keepForever` 且不联动删信 |
| `pop3_uidl_state`（v59） | id、account_id、mailbox_source_id、uidl、uidl_kind、size、message_id_header、message_id、state、first_seen_at、last_seen_at、fetched_at、deleted_locally_at、server_delete_after、delete_issued_at、server_deleted_at、last_error | `UNIQUE(account_id, mailbox_source_id, uidl)`；`message_id` 引用 `messages` 并 `ON DELETE SET NULL`；`state` 为 `seen` / `fetched` / `body_skipped` / `delete_pending` / `delete_issued` / `deleted` / `gone`；部分索引 `pop3_uidl_pending_delete` 与 `pop3_uidl_by_message` |
| `messages`（v3，v24 增加已发送身份，v54 增加链接与留存维度） | id、account_id、mailbox_source_id、folder_id、uid_validity、uid、message_id_header、original_message_id、sent_identity_policy、subject、from_name、from_address、to_addresses、cc_addresses、reply_to_addresses、received_at、sent_at、size、is_read、is_flagged、flags、has_attachment、remote_state、sync_link_state、body_retention、updated_at | `UNIQUE(folder_id, uid_validity, uid)`；复合外键引用 folders 的 id / account_id / mailbox_source_id 并级联删除；`sync_link_state` 区分 `linked` / `detached` / `local_only`，`body_retention` 区分 `cache` / `pinned` / `authoritative` |

`folders.origin`（v54）区分远端镜像目录（`remote`）与本机目录（`local`）；同步枚举、历史回填与 `replace_folders` 仅作用于 `origin = 'remote'` 目录。`folders.synced_at` 记录最后一次成功 STATUS 计数观测的时间；新发现且尚无计数的远端目录使用空串。LIST-only 更新保留旧计数和此时间，`Folder.countsKnown` 由可选目录且（`origin = 'local'` 或 `synced_at` 非空）派生，未知计数不能当成服务器真实零值。

### POP3 账号的存储

POP3 账号与 IMAP/EWS、本机容器共用 `folders` / `messages` / `folder_seq`，不建游标行：

- 每个 POP3 账号预置三个文件夹：`origin = 'remote'`、`role = 'inbox'` 的收件箱（`remote_name = 'INBOX'`，同步的唯一目标），以及 `origin = 'local'` 的「已发送」「已删除」（`role = 'sent'` / `'trash'`，`remote_name = 'local:<folder_id>'`）。三者都在 `folder_seq` 中有一行，代际为代理代际 `1`；本地文件夹的 uid 由它单调分配，收件箱同样不使用 `folder_sync_cursors`。应用启动时按后端补齐缺失的容器，创建账号与迁移后都能修复。结构性本地文件夹不可删除；删除账号时级联清理邮件、`folder_seq` 与 POP3 侧表。
- 拉取下来的邮件一律为 `sync_link_state = 'linked'`、`body_retention = 'authoritative'`：正文已完整落盘，本机是唯一可读副本，底层 blob 缺失或校验失败时标为 `corrupt` 而不触发联网重拉。`remote_state` 仍只表达本地行存活态（`present` / `deleted` / `stale`），**`remote_state = 'present'` 不代表服务器仍有副本**，判断远端存在性必须看 `sync_link_state`。
- 服务器副本被删除（到期删服、本设备联动删除、或服务器侧被别处删除）后，本地邮件保持 `present`，`sync_link_state` 转为 `'detached'`；邮件继续可读、可搜索、可导出，不再参与任何服务器操作。移入账号本地文件夹（含本地「已删除」）时从目标 `folder_seq` 重铸 `uid`、保持 `messages.id`，同时置 `detached`。
- `pop3_uidl_state.deleted_locally_at` 记录用户在本机删除（或移入本地文件夹）该服务器邮件身份的时间。它有两个作用：`keepForever` 下阻止下一轮把服务器上的同一封重新拉回收件箱；开启联动删信、服务器支持 `UIDL` 且正文已完整落盘时，把该身份推进为 `delete_pending`。它是服务器身份的时间戳，不随本地邮件行删除而消失；`message_id` 被置空后仍保留，直到服务器也确认删除并超过墓碑保留期。
- 账本的 `fetched_at` 是该邮件首次完整拉取的时间，也是 `deleteAfterDays` 唯一的计时起点（不使用 `Date` 头）；`delete_issued_at` 与 `server_deleted_at` 分别记录发出 `DELE` 与下一轮确认消失的时间，`deleted` / `gone` 两种终态都保留 `last_seen_at` 以便清理。

以上为 `STRICT` 表；布尔字段使用 0 / 1 CHECK，`remote_state` 限定为三种值：

- `present`：本地行仍存活。读路径的统一可见条件是：消息属于账号当前 `mailbox_source_id`、位于 `selectable = 1` 的文件夹，且没有对应的 `message_move_resolutions` 记录、没有被 `message_deletions` 中的待删除记录隐藏；不再要求 `folder_sync_cursors` 存在或 UIDVALIDITY 与游标一致，因此同步文件夹与无游标的本机文件夹共用同一套列表、会话、概览、正文、归档、联系人、发件身份建议与删除/撤销语义。代际切换由 `ensure_generation` 在**同一事务**内完成：先将旧代际 `remote_state` 置为 `stale` 并清除其搜索索引，再写入新 UIDVALIDITY 游标；任何失败都会整体回滚。
- `deleted`：窗口内完整 UID SEARCH 成功后确认位置已不存在；保留本地行但不展示，不等同于只设置了服务端 `\Deleted` 标记。
- `stale`：UIDVALIDITY 改变后失效的旧代际；保留本地行但不展示，不把旧 UID 套用到新邮件。

移动结果未知时保留最后一次确认的 `remote_state`。查询直接用 `message_move_resolutions.message_id` 非空主键判断是否隔离，隔离期间即使原件仍是 `present` 也不参与普通列表、搜索、移动、标记、删除、规则、正文读取及导出。重放旧坐标的信头只登记首次重现，不能覆盖原行或恢复关联。批量清理可释放普通缓存，保留隔离中明确固定的原文。

本地邮件 id 为 UUID，重复写入同一 `(folder_id, uid_validity, uid)` 使用 upsert 且保留 id。收件人、抄送、回复地址保存为 `{ name: string | null, address: string }` 的 JSON 数组，flags 保存为字符串 JSON 数组。邮件时间为固定 UTC 毫秒格式 `YYYY-MM-DDTHH:MM:SS.sssZ`，字典序与时间序一致。账号与文件夹的查询索引都包含 `remote_state, received_at DESC, id DESC`。

迁移 0094 新建空表 `message_provider_identities`，按本地邮件 ID 保存账号、来源、编号类型、值与冲突位。关联查找走账号、来源、类型、值、记录 ID 联合索引。Gmail 编号使用无损十进制文本。新位置与编号同事务提交，缺号和能力降级保留旧证据。同类编号冲突保留原值并停止自动关联。删除位置时外键级联清理。升级不扫描旧邮件。正常同步每次按 UID 向前检查最多 32 个旧位置，操作前优先检查选中项，网络返回后复核来源、配置版本、文件夹代际及位置版本。回退时恢复升级前的配套数据库、文件和密钥快照，先单独保留升级后新增内容。

以 `message_versions` 和 `message_content_pending` 分别保存内容版本和待复核状态，读取缺失的版本行时按零处理。EWS 与 Graph 已有项目更新或丢失版本时，同一事务暂停旧正文、搜索正文及部件读取，保留原始文件引用。重绑项目还会推进位置版本。确认移动仅延续投递关系，新位置的内容需要重新核实。相同版本重放和单独标记更新不重复推进。迟到的下载不能发布，完整原文复核成功后重建部件和搜索索引。

建立有效位置和对象成员视图。同目录同号异常、来源过期、待删除和隔离位置不参与联动。用选中 ID 关联暂时隐藏的标签，撤销时恢复，远端任务只领取选中位置。

区分对象、位置和本机发件整理键。历史信头绑定从整理表按主键每批读取至多 32 项，无法确定归属时保留原值，收到相关信头或补号再核对。操作版本保护撤销与明确解除。旧标签同步格式仅支持唯一往返的信头。

在账号来源内记录分组版本。信头、补号和已发送修复按当前小批次比较分组关系，不为孤立补号推进版本。跨标签取页与版本检查共享读事务，游标不传服务商编号。联系人附件只按有效对象及部件去重。

`original_message_id` 是[服务商兼容层](provider-compatibility.md)校验后的补充身份，`sent_identity_policy` 是该次处理使用的策略版本，空串表示旧头部待处理。已发送对账优先使用原生 `message_id_header`；补充身份还核对冻结发件地址，并不得覆盖同账号已有的原生关联。对账仅匹配当前来源、可选已发送文件夹中 `remote_state = 'present'` 且没有待删除记录的邮件；按冻结目标写入的副本仍核对目标 UIDVALIDITY。对账只释放 `accepted` 项的快照，事务内同步移除本机搜索索引。

游标的 `window_start` 是首次同步或 UIDVALIDITY 切换时的 UTC 当日减 30 天，代际内保持不变。`window_capped` 表示完整搜索匹配超过每轮 1,000 封上限；`backfill_done` 表示当轮选中的 UID 头部均已抓取，且删除与 flags 对账成功，不能用 `highest_uid` 推断所有历史已完成。文件夹 STATUS 更新的 UIDNEXT / UIDVALIDITY 与已提交的邮件同步游标分开存储，避免目录刷新覆盖旧代际判断依据。

### 正文缓存（v4）

`messages` 追加 body_state（missing / fetching / ready / failed）、body_failure 和 preview。
`message_bodies` 以 message_id 为主键，保存 raw_sha256（v54 建索引）、raw_size、plain_text、sanitized_html、sanitizer_version、links、remote_images_blocked、truncated、fetched_at、is_partial（v69，1 表示按需局部正文缓存，0 表示完整 RFC 5322 MIME）以及 upgraded_from_sha256 / upgraded_from_size（局部透明升级后为在途阅读器保留的旧摘要）；`message_parts` 以 (message_id, part_index) 为主键，保存 content_id、filename、mime_type、size、is_inline，另有 CID 索引。两表随 messages 级联删除。`body_retention = 'authoritative'` 表示本地唯一真源副本：一旦落盘就绪后若底层 blob 缺失或校验失败，直接标记为永久失败 `body_failure = 'corrupt'`（`offline_state = 'bodyUnavailable'`）并记录诊断事件，绝不回退 `missing` 触发联网重拉。净化版本由 [SANITIZER_VERSION](../../core/src/mail/render.rs) 定义，版本落后的结果可从本地 blob 按需重建；重建同样验证当前身份，不触发网络下载。没有 text/plain 部分的邮件，plain_text 由净化后的 HTML 按块级元素分行生成（段落、`<br>`、表格行断行，列表项带 `- `，`<pre>` 保留换行，空行最多一个）；若 text/plain 部分实际是完整 HTML 文档（如模板把整封 HTML 误写入纯文本部分），该纯文本不作为可读正文，plain_text 同样由净化后的 HTML 生成。HTML 部分把整封 HTML 文档包在 `<pre>` 内（与上例同源的双份模板）时，净化前先去这一层 `<pre>` 外壳，避免整封邮件按预格式化文本排版；只包裹完整 HTML 文档（以 `<html` 或 `<!doctype html` 开头并以 `</html>` 结尾）的 `<pre>` 才会被去壳，普通代码块不受影响。部分模板把分隔线等空元素写成 XML 式自闭合标签（如 `<div style="height:3px"/>`）；HTML 解析会忽略非空元素上的 `/`，导致后续整封正文被嵌进这个固定高度的容器并在自适应阅读器中裁切，因此净化前会把这类自闭合标签改写为显式空元素（`<div ...></div>`）。列表预览与 `partial_text` 仍折叠为单行。旧缓存按净化版本在读取时重建，不主动全量回填。

### 邮件译文缓存

`message_translations`（迁移 0029）保存邮件翻译结果，键为（message_id、target_language、include_quotes），并记录正文原始哈希、净化版本与分段版本，三者不一致时不使用。译文是邮件派生的敏感数据：随邮件或账号删除，可在设置中清除，不进入全文索引，也不整体加密。详见[邮件翻译](translation.md#8-存储与失效)。

### 助手对话记录

`assistant_conversations`（迁移 0032）每个对话一行：标题、创建与更新时间、用户消息数；`assistant_messages` 按（对话、序号）保存其消息行，角色为 `user`、`assistant`、`tool` 或每条回复之后的 `end`，内容是核心写入的 JSON（模型历史、带界面活动的工具结果、回复如何结束）；`assistant_conversation_accounts` 记录对话涉及的账号。两张子表随对话级联删除。选择消息按行而不是整段 JSON，是因为工具结果可达数万字符、每轮只需追加几行；序号让重试可以幂等地覆盖尾部。只保留最新 100 个对话，写入时在同一事务里清理多出的；移除账号的事务删除涉及该账号的对话。内容含邮件正文片段，与邮件缓存同样属于本机敏感数据，不进入全文索引、不上传。设计见 [AI Runtime](../ai-runtime/README.md#4-运行生命周期)。

### 远程图片缓存

远程图片不建表、不写入邮件 blob。成功验证后的图片同时保存在阅读绑定的内存和 `image-cache/` 磁盘缓存中。当前阅读按 URL 复用，成功图片累计最多 64 MiB，超限返回明确错误；磁盘键按账号、邮箱来源、连接版本与 URL 隔离并哈希，TTL 为 30 天。磁盘缓存与头像共用容量管理，超过 200 MiB 时淘汰至 160 MiB，长时间未使用的项会清理。

命中任一级缓存仍须检查当前邮件身份与图片许可。切换邮件、关闭阅读、隐藏或文档意外重载时，UI 释放阅读令牌与内存缓存；收紧图片策略同样撤销绑定，在途请求不能恢复已撤销的访问。再次打开可复用磁盘字节，但仍遵守 ask / automatic / never 策略。重试仅重取失败资源，保留当前阅读中成功的图片。远程图片缓存不新增数据库迁移；原始 MIME 与 CID 的持久化行为不变，详见[远程图片设计](remote-image-loading.md)。

### 已建草稿、发送与整理状态

| 表 | 核心字段 | 关键约束 |
| --- | --- | --- |
| drafts | id, account_id, revision, client_mutation_id, create_canonical, to_addresses, cc_addresses, bcc_addresses, subject, body_text, body_html, in_reply_to, references_header, updated_at, origin | `origin`（迁移 v22）为 `user` / `mcp` / `ai`，NOT NULL 默认 `user`，由宿主在创建时写入，之后不变；UI 创建为 `user`、MCP 创建为 `mcp`，`ai` 为后续预留；unique(account_id, client_mutation_id) 保证创建幂等，更新使用乐观锁 |
| draft_attachments | draft_id, id, blob_hash, file_name, media_type, size, inline, content_id, origin, created_at | 添加时复制进 blob；草稿删除时级联删除；入队前校验哈希。`origin` 支持 `user` / `forwarded` / `mcp` / `ai`（v23 扩展）。内嵌图片以 `inline = 1` 和 `content_id` 表示，正文用 `cid:` 引用；v17 建部分唯一索引，v23 重建时保留。未被正文引用的内嵌记录按[发信设计](sending.md) 16.11 的规则清理 |
| outbox | id, draft_id, account_id, client_mutation_id, message_id, snapshot_hash, snapshot_size, snapshot_released_at, subject, recipients_preview, recipient_count, state, accepted_at, server_copy_message_id, deleted_locally_at, resolution 等；v18 加 preview, attachment_count | unique(account_id, client_mutation_id)；快照存为 blob（发信设计第 16.6 节），服务器副本对上后释放（第 16.7 节）。尚未对上的 `accepted` 行在已发送角色文件夹的列表中作为本机副本出现（已实现，见发信设计第 9 节） |
| flag_changes | message_id, flag, wanted, state, attempts, created_at, updated_at | 按邮件与标记保存最新意图，`pending` 等待写回，`local` 为服务器不支持时的本地状态 |
| message_deletions | message_id, batch_id, account_id, mailbox_source_id, folder_id, uid_validity, uid, target_folder_id, permanent, due_at, started, attempts, trash_copy | v20；删除立即隐藏、撤销窗口后由写回任务执行；始终核对来源与 UID 身份。`trash_copy`（v75）记录无 `MOVE` 时移到 Trash 的 `UID COPY` 进度，保证每封最多复制一次 |
| message_archives | account_id, mailbox_source_id, archive_key, archived_at | v21 创建，v103 起按精确整理键保存，本地归档不操作服务器 |

### 后续模型（尚未建表）

接收附件当前用 `message_parts` 元数据与原始 MIME，blob 用哈希文件和各业务表引用，写回使用 `flag_changes` / `message_deletions`；尚未建立独立 `attachments`、`blobs` 或通用 `pending_mutations` 表，也不要求为初始模型预建这些表。

| 表 | 核心字段 | 关键约束 |
| --- | --- | --- |
| ai_runs | id, kind, provider_id, model, state, context_refs, context_hash, input_revision, result, error_code | 原始完整提示词默认不另存 |
| mcp_grants | client_id, account_scope, action_scope, expires_at, revoked_at | 后续逐客户端授权时启用，首版本地 MCP 只用开关与统一授权；随时可撤销；不存邮箱凭证 |
| audit_events | id, time, actor_id, account_id, action, resource_id, outcome, request_id | 不记录正文、地址列表、OTP、密钥 |

Web 将主人凭据、会话、TOTP 恢复码、OIDC 绑定、实例设置和 MCP 授权保存在独立的[实例认证库](web-server.md)中。模型提供商配置由 `AiService` 管理，配置保存在设置文件，凭证本身交给 `SecretStore`（见[AI 服务商与模型配置](ai-providers.md)）。

## 3. 事务与文件一致性

邮件批次、flags、删除与既有游标推进事务核对账号当前来源、文件夹归属和 UIDVALIDITY。文件夹计数更新核对来源与归属，代际初始化事务负责建立或切换 UIDVALIDITY。批次邮件与最高已处理 UID 原子提交，数据库失败不推进游标；账号切换服务器、文件夹删除或代际切换后的迟到写入被拒绝。来源切换后读取立即排除旧来源，目录清理或删除文件夹时通过外键级联删除对应邮件和游标。

- 当前连接设置外键校验和 `busy_timeout`，启用 WAL 与默认 `synchronous=NORMAL` 以降低高频同步、标记和索引更新的落盘写放大；待执行 schema 迁移及涉及不可逆外部副作用的持久屏障（SMTP `DATA` 发送前的 `outbox.data_started_at` 与 `250 OK` 后的 `accept` 提交、IMAP 已发送副本 `APPEND` 前的 `copy_attempts` 认领、POP3 `DELE`/`QUIT` 删信账本认领与标记、保存至本机文件夹权威副本、IMAP 首次移动锚点、IMAP 移到废纸篓 `UID COPY` 前的 `trash_copy` 标记，以及跨 `SecretStore` 的 `credential_journal` / `secret_gc` / 别名发信 / OpenPGP 密钥 / 端到端同步凭据提交）均通过顶层 RAII 守卫临时提升至 `synchronous=FULL` 后恢复原级别（见 [ADR 0002](../adr/0002-stack-and-storage.md)）。
- 网络、MIME 大文件解析和模型请求不能占用数据库事务；主写连接与只读快照连接池（`ReadServicePool`）的 `rusqlite` 调用均隔离到宿主阻塞执行器，避免阻塞异步任务。
- 另存和整夹复制先验证原文并同步文件和必要目录，在目标事务中复核选择时的位置、内容版本、完整引用和文件存活状态。每份副本独立持有原文、附件索引和搜索记录。移动核验另存只使用该批次允许读取的原件。已提交的副本不会随源位置清理消失。保存后删除还要逐项验证副本可读，并在删除事务内复核原件、目标和取消状态。
- 文件夹占用按缓存引用统计，跨目录的总占用按原文摘要去重。清缓存只报告已清理的位置，解除引用并登记待回收文件。回收时逐一排除其他邮件及草稿、发件箱等引用，仅计入实际移除的文件字节。
- 完整原文在实际交付前按长度和 SHA-256 校验，校验与解析在数据库写锁外进行。读取失败保留已有引用。仅当已有引用的文件缺失或确认损坏，且允许从有效位置重新取回时，才使用与该引用长度和摘要都相符的字节原子修复。临时读写错误、符号链接、不同字节或没有可核实引用的异常文件均不能触发覆盖。
- 当前 blob 先写临时文件、同步并原子重命名，文件持久化后短事务写入正文、parts、preview 与 ready；已存在哈希复用。正常业务删除（移除账号、删除目录、本地永久删除、草稿/模板/签名与已发送快照释放）在同一事务内将待回收哈希记入 `blob_retirements`（v54）。启动持目录独占锁、后台任务开始前执行 `recover_bodies()`：清理 `.mailx-blob-*.tmp` 临时文件；对未引用且命中 `blob_retirements` 的哈希直接删除并清除退役票据（容忍文件已不存在，并同步结算仍被其他记录共享引用的退役票据）；对未登记退役记录的孤儿哈希文件不直接删除，而是原子移入 `blobs/orphans/<YYYYMMDD>/` 隔离区并记录诊断事件，满 30 天后再清理（若 `message_bodies` 与分片目录同时为空则跳过隔离区清理）；全程不跟随符号链接。运行期自动淘汰、配额与 LRU 仍保持关闭。
- 正文提交与对应全文索引在同一事务更新；已有数据的索引由后台分批补建。索引是派生数据，可以重建。
- 后续 GC 不删除被草稿、outbox 或备份引用的 blob；写信附件落地后，启动 GC 把 `draft_attachments` 与尚未释放的 outbox 快照算作存活引用（内嵌图片的记录同样算，包括暂未被正文引用、尚待清理的）。已发送快照在服务器对上后只清空引用，文件由下次启动 GC 回收。磁盘满时不清理用户未发送草稿来给邮件缓存腾空间。

## 4. 缓存边界

当前每轮从固定窗口内选 UID 最大的 1,000 封补齐头部，并额外按 UID 倒序补抓有界的窗口外星标邮件（最多 500 封）与收件箱 / 归档 / 自定义目录的窗口外未读邮件（最多 500 封），每批最多 200 封；之前已缓存的头部不会因为退出最新 1,000 封集合而淘汰，因此总缓存可能超过 1,000。删除对账检查窗口内完整 SEARCH 结果，flags 对账覆盖当轮选定集合以及已缓存的窗口外星标与（上述目录最多 500 封）未读邮件（FLAGS 抓取缺失并经 UID 搜索确认消失时同步标记删除）；其余普通窗口外旧缓存保留，不参与自动删除或 flags 对账，可能保留服务端后来删除的旧邮件。显式清理与缓存配额设置尚未实现。

后续正文和接收附件拟使用 LRU 配额，初始合计 2 GiB，可配置。草稿（含写信附件）、待发送与尚未对上服务器的已发送 MIME 快照、用户固定的离线内容不参与自动淘汰，单独显示占用。缓存被淘汰后 `bodyState=missing`，同步状态不能仍宣称可离线阅读。

当前按需正文实现：完整原始 MIME 上限 100 MiB，既检查 RFC822.SIZE，也在接收层按超限 literal 预分配之前拒绝；IMAP 上超过该上限的邮件仍可按 `BODYSTRUCTURE` 局部读取正文并把大附件写成占位（不下载整封原文），占位附件再按合成的 `X-MailX-Section` 段路径单独 `BODY.PEEK[<section>]` 按需拉取（单段上限 `MAX_ATTACHMENT_SECTION_BYTES` 256 MiB）；EWS / Graph 与仍需要完整原文的操作按 `tooLarge` 失败；单个解码正文保留最多 20 MiB，超限按 UTF-8 边界截断并明确标记 truncated，不假装完整。20 MiB 是保留正文上限，不是解析器总内存上限。MIME 深度上限 30，内嵌资源单件上限 50 MiB；附件元数据来自已缓存 MIME，桌面可经另存为对话框保存，不自动解压或执行。原始 MIME 按内容哈希写入 blobs，迁移 v4 为正文 / MIME 部分建表，派生 HTML 带净化版本；文件同步与原子重命名先于数据库引用，启动恢复遗留 fetching 并清理孤立 blob。原始 MIME 的运行期配额与 LRU 尚不实现；实际验收与服务商覆盖见验证策略。

## 5. 邮件查询与本地全文搜索

`emails_list` 查询**本地缓存中当前可见的邮件与本机已发送副本**，查询由 `AccountService` 校验后交给 Storage；账号与文件夹作用域在 SQL 中限定，不先跨账号搜索再在界面隐藏。当前支持 `accountIds`、`folderId` 或 `folderRole`、`unread`、`starred`、`hasAttachment`、`text`（全字段）以及定向字段检索 `fromQuery`、`toQuery`、`subjectQuery`、`bodyQuery`、`attachmentQuery`、`receivedAfter` / `receivedBefore` 等筛选。统一收件箱使用 `folderRole=inbox`，详情用 `emails_get`；完整参数和错误见[应用 API](../contracts/app-api.md#2-当前邮件分页与查询)。

`text` 与各定向字段查询均走本地全文搜索（5.1）：`text` 检索主题、人员、预览、已缓存正文与附件名，`fromQuery` / `toQuery` 经 FTS5 `people` 列预筛选后再在发件人 / 收件人（`To` + `Cc`）字段上精确消歧，`subjectQuery` / `bodyQuery` / `attachmentQuery` 直接定向检索对应 FTS5 列；用户文本一律不作为 SQL 或 FTS 表达式执行。时间范围左闭右开，RFC 3339 参数先转为 UTC 毫秒格式。查询默认每页 50 条，上限 200；前端请求 100 条，按 `(receivedAt DESC, id DESC)` 游标分页并防抖搜索，丢弃过期响应。

已实现（发信设计第 9.3 节）：查询范围包含已发送角色文件夹时，在同一查询里 `UNION ALL` 合并 outbox 中尚未对上服务器的 `accepted` 行，排序时间取 `accepted_at`，ID 为 `local-sent:<outbox id>`，沿用同一游标；本机副本同样进入全文索引（正文取快照纯文本），文本搜索与定向字段检索均与服务器邮件一致。

返回 `coverage { headersComplete, windowCapped, bodiesComplete, indexedBodies, syncedAfter, syncedBefore }`（`indexedBodies` 见 5.1；仅在携带 `text` 或 `bodyQuery` 涉及正文检索时统计，普通列表浏览及纯信头/附件名字段搜索返回 `0`）：对账号 / 文件夹作用域内的全部当前可选文件夹，存在游标、`backfill_done=1` 且 `window_capped=0` 才认为头部窗口完整；无匹配文件夹或任一文件夹未同步时为 false。`syncedAfter` 为涉及游标中最晚的固定窗口起点（UTC 日期），无游标时为 null；`syncedBefore=null`，`bodiesComplete=false`。`windowCapped=true` 表示至少一个匹配目录的窗口超过本轮选取上限；coverage 不表达当前任务是否正在运行。

完整性声明的是这些文件夹的**同步窗口**，不声明整箱历史已缓存；文本、未读、附件或时间过滤不缩小计算完整性的文件夹范围。即使查询请求窗口之前的时间，`headersComplete=true` 也不能证明那段历史完整，应结合 `syncedAfter` 理解结果。邮件摘要的 preview / bodyState 来自缓存列，`previewState` 区分摘要状态；`pendingChanges` 由是否存在 `pending` 标记写回记录派生，本机已发送副本为 false。详情返回缓存纯文本、HTML 存在标志、截断和远程图片计数，以及非内联附件元数据。

全文搜索见 5.1（2026-10-30 确认，第一批已实现，尚未手测）。向量索引、云端 embedding 和自然语言转 SQL 不在本阶段范围内。

计算摘要的离线状态时，只有 `body_state = 'ready'` 的邮件需要按 `message_id` 查 `message_bodies.is_partial`。列表、会话和批量选择都不预先扫描正文表来判断全库是否存在局部缓存。

### 5.1 本地全文搜索（第一批已实现，尚未手测）

只做**本地**搜索：索引与查询都在本机 SQLite 里完成，不调用服务商的 IMAP `SEARCH`，搜不到本地没有的邮件。仓库锁定的 `libsqlite3-sys` 0.37 打包 SQLite 3.51.3 并开启 FTS5，trigram 分词器（3.34 起内置）可直接使用，不引入新依赖。参考 [SQLite FTS5 文档](https://www.sqlite.org/fts5.html)。

**F0 结论**：Apple Silicon 上 5 万封、30% 有正文时，三字及以上的词 7–20 ms，短词 LIKE 遇到常见词约 1 ms、罕见词需全表扫描约 250 ms；索引约占所收文本的 4.5–4.8 倍。第一批只收已缓存正文，体积随打开过的邮件增长；第二批下载正文前需要重新评估磁盘占用。

**分批**

| 分批 | 内容 |
| --- | --- |
| 第一批（F0–F4 + 结构化字段检索） | 索引已有数据：头部、预览、已缓存正文、附件名、本机已发送副本；全字段与定向字段（发件人、收件人、主题、正文、附件名）查询、短词作用域内回退、定向命中片段与覆盖说明 |
| 第二批（规划） | 同步窗口内后台下载正文文本部分，只写入索引，让正文搜索覆盖最近的邮件 |
| 不做 | 服务商端 `SEARCH`、相关度排序、向量 / 语义搜索 |

**索引结构**

- 一张 FTS5 表，`tokenize = 'trigram case_sensitive 0 remove_diacritics 1'`，每封邮件一行，列为：`subject`、`people`（发件人、收件人、抄送的显示名与地址）、`preview`、`body`（已缓存纯文本，最多 64 KiB，按 UTF-8 字符边界截断）、`attachments`（附件文件名）。表保存内容，供 `snippet()` 与短词退回使用（F0 实测：无内容表省约四分之一体积，但不能用 `snippet()` 与 LIKE；`detail=column` 会拒绝带引号的多 trigram 词，均不采用）。
- 写入索引与查询前都做**宽度折叠**：全角 ASCII（U+FF01–U+FF5E）转为半角、全角空格（U+3000）转为普通空格，使"ＡＢＣ１２３"与"abc123"互相匹配；trigram 本身不折叠宽度。实现为小函数，不引入新依赖。
- FTS 行用整数 rowid，经映射表关联到邮件 ID（服务器邮件的 `messages.id`，本机已发送副本的 `local-sent:<outbox id>`），映射表带外键或由同一事务维护，邮件消失时随之删除。
- 索引是派生数据：版本号记在状态表里，分词器、列或截断规则变化时整表重建；健康检查发现不一致时也重建，不影响邮件数据本身。

**维护**

- 与数据写入**同一事务**更新索引：头部入库与更新（主题、地址）、预览写入、正文缓存写入、附件元数据写入、邮件删除与来源代际切换、账号删除；本机已发送副本在入队冻结时写入（正文取快照纯文本），对上服务器、从本机移除或快照释放时删除。
- 升级后的已有数据由启动后的后台任务分批补建（每批数百封），记录进度、可中断续做；补建期间照常可搜，结果的覆盖说明反映已索引的数量。

**查询**

- `text` 及各定向字段（`fromQuery`、`toQuery`、`subjectQuery`、`bodyQuery`、`attachmentQuery`）均按 Unicode 空白拆成词，所有词都须命中（AND）；双引号括起来的部分作为一个整体匹配。单字段最多 16 个词、总长 256 个字符，跨字段总词数上限 32，超出返回 `validation`。用户文本一律按字面量处理，不作为 FTS 查询语法执行。
- 长度不少于 3 个字符的词用 FTS5 列过滤 `MATCH`（`subject : "..."`、`{preview body} : "..."`、`attachments : "..."`、`people : "..."`，每个词包成双引号字符串、内部引号加倍；`fromQuery` / `toQuery` 在 FTS `people` 预筛后再经确定性标量函数在 `from_name`/`from_address` 或 `to_addresses`/`cc_addresses` JSON 值上精确消歧，不误命中 JSON 键名）；少于 3 个字符的短词退回定向列匹配，纯短词查询改走作用域内关联 `EXISTS` 探测 `search_docs(email_id)` + `search_fts(rowid)`，避免扫描整张 FTS 表。
- `snippet()` **只对当前页的结果计算**且严格按查询列定向提取：仅在涉及 `text` 或 `bodyQuery` 时从正文列提取、仅在涉及 `text` 或 `attachmentQuery` 时从附件名列提取，纯主题或收发件人搜索不生成正文片段。
- 与现有作用域、未读、星标、附件、时间筛选及 `(receivedAt DESC, id DESC)` 游标组合，仍按时间排序；本机已发送副本同样参与。
- 正文或附件名命中时，摘要带命中片段：由 `snippet()` 取得，以纯文本分段返回（普通段与命中段），前端渲染高亮，不返回 HTML。

**覆盖说明**

- `coverage` 仅在涉及 `text` 或 `bodyQuery` 时统计作用域内已收进索引的正文数，界面在结果上方说明"N 封邮件的正文已收进索引"，不暗示整箱正文都被搜索过；`bodiesComplete` 仍为 false；纯信头/附件名字段搜索返回 `0` 且不显示正文索引提示。

**分步（第一批）**

| 步骤 | 内容 | 主要验证 |
| --- | --- | --- |
| F0（已完成） | 探针 `core/tests/fts_probe.rs`（`#[ignore]`）：1 万 / 5 万封合成数据下 trigram 查询、短词 LIKE 退回的耗时与索引体积，中英混排、全角半角、大小写、变音符号 | F0 探针的原始结果保存在当次 PR 描述；据此加入宽度折叠、片段分两步、混合查询先 MATCH |
| F1 | 迁移、索引表与映射表、同事务维护、后台补建、版本与重建 | 各写入路径都更新索引、删除不留残行、补建可续做、重建幂等 |
| F2 | 查询：拆词与引号、转义、短词退回、筛选与游标组合、命中片段、覆盖计数 | 注入与特殊字符、两字中文词、混合词、分页连续 |
| F3 | 宿主与前端：命中片段高亮、覆盖提示、文案 | 高亮不经 HTML、覆盖提示随范围变化 |
| F4 | 测试与文档 | 自动检查；真实邮箱上的中文搜索手测 |

**实现情况**（F1–F3 已实现，自动测试通过，尚未在真实窗口与邮箱上手测）

- 迁移 v19：`search_fts`（FTS5，上述五列与分词参数）、`search_docs(rowid, email_id UNIQUE, has_body)` 映射表、`search_index_state`（版本、补建游标与本机副本补建标志）。`messages` 与 `outbox` 上的 `AFTER DELETE` 触发器删除对应索引行，文件夹与账号的级联删除也不会留下残行。
- 同事务维护：头部入库与更新、远端删除、来源代际切换（过期文件夹）、预览写入、正文缓存写入（含附件名与人员）；本机已发送副本在接受时按 `LOCAL_COPIES` 同一规则写入，对上服务器、从本机移除或快照释放时删除。只改已读 / 星标的写入不涉及索引文本，不更新。
- 后台补建：应用启动后在请求路径之外分批运行，记录游标、可续做；版本不符时清空后经同一补建重建。
- 仅当搜索条件中的 `text` 或 `bodyQuery` 涉及正文时才统计覆盖数。指定 `folderId` 时，从 `messages_by_folder` 取该目录内仍存在的邮件，按 ID 查询 `search_docs_with_body` 部分索引。跨目录搜索保留从已索引正文集合出发的查询方式。两条路径都按当前账号、邮箱来源和可选目录限定范围，排除待删除邮件。即使关键词没有命中，仍返回作用域内准确的 `indexedBodies`。
- 查询错误：超过 16 个词或 256 个字符返回 `validation`（字段 `text`）。命中片段只对当前页计算，短词命中由 Rust 在正文首次出现处前后约 40 个字符取片段；私用区标记字符 U+E000 / U+E001 在写入索引前去掉。
- 界面：命中片段替代列表行的预览，命中段用淡色底的 `<mark>`，只以文本节点渲染；搜索时结果上方一行说明已索引正文数，与"同步范围受限"的提示合并为一行；搜索框最多 256 个字符，超限错误给出明确文案。

## 6. 迁移与恢复

当前由宿主启动任务取得目录锁，再检查 `user_version` 与 `schema_migrations` 中的 SHA-256 checksum；编号 SQL 按 [migrations.rs](../../core/src/storage/migrations.rs) 登记的顺序在单个即时事务内执行本次升级的全部待处理迁移，可从兼容的已有版本升级，重复启动不会重跑。较新 schema、校验不符或非空无版本数据库均拒绝继续，保留原数据。核心打开与账号写入前还恢复凭证更新 journal 和移除后的凭证清理意图，具体步骤见[账号配置的一致性协议](account-configuration.md#4-sqlite-与凭据库的一致性)。

桌面端在启动时检测到数据库损坏，可在独立副本上修复索引。需要逐表重建时，[离线修复](../../core/src/storage/repair.rs)先在同一读事务核对源库迁移历史和读取数据。按源版本初始化临时库，复制已有移动核验结构时暂停目标连接的业务触发器，避免把历史记录当成新的移动交接。恢复触发器和外键后再执行待处理迁移。

移动任务、回执和核验凭据须完整复制，当前任务的位置、邮箱来源、核验隔离和批次计数须一致。核验记录可以指向已消失的历史目录。如果 IMAP 移动已复制邮件或已标记删除，下一步仍可能移除原件。此时还须完整复制邮件记录和服务商身份表，确保原有的身份冲突仍能阻止移除。无法确认这些条件时停止替换，保留原库。

深度重建可能只读回删除任务，丢失本地副本的核验凭据。因此，替换前在临时库退回全部待删除邮件，包含已领取或正在重试的请求。关联标签解除隐藏，按可核实的记录恢复未读数，本地和 POP3 目录按实际邮件重算。镜像目录缺失的统计等待同步校正。重建完成后不重发旧请求，已发生的远端操作无法撤回。健康检查、单纯修复索引和正常版本升级不执行这一步。Server 绑定库不使用此修复入口。

已发送身份迁移不访问网络。启动时用已有缓存补做标准 `Message-ID` 对账；同步按 `sent_identity_policy` 为每个已发送文件夹每轮最多补抓 200 个旧 UID 的头部，包括已缓存但在常规窗口之外的 UID。成功处理后保存策略标记，失败不记完成，重启可继续；策略版本变化会重新获取。接受发送和用户 `markSent` 时也反查缓存，以覆盖服务器副本先到的顺序。未匹配项保留快照，整个恢复过程不会重新发送邮件，详见[兼容层的存储与恢复](provider-compatibility.md#33-存储与恢复)。

账号移除使用一个事务核对连接 revision 与无 `sending` 项，再清除配置及其全部来源的缓存、草稿和发件记录。v11 的 `account_removals`、`removed_create_requests` 与 `secret_gc` 保存可重试收据、禁止创建请求重放的墓碑和不含秘密的清理引用；凭证删除失败不恢复已移除账号。共享 blob 只删除数据库引用，下次启动 GC 再回收孤立文件，不在运行中执行全局 GC；已保存到用户选择路径的附件不受账号移除影响。

[数据库迁移与启动方案](database-migrations.md)记录迁移核心和启动准入；升级前备份、恢复入口和完整故障矩阵仍是后续要求。

以下为后续升级和邮件数据恢复要求：迁移在任何同步任务启动前执行，每个迁移在支持的事务边界内完成。升级前创建一致性备份；不支持直接降级打开更高版本数据库，提示恢复兼容备份。迁移失败保持原数据可恢复，禁止删除数据库重建作为通用修复手段。

健康检查覆盖 `integrity_check`、外键校验、FTS 一致性和 blob 引用缺失。修复优先重建派生索引或重新获取可下载缓存，不损坏草稿、发送历史和凭证引用。

## 7. 备份协议（后续）

备份方案优先采用停机路径：暂停并等待任务退出 → 关闭所有数据库连接 → 复制完整数据目录 → 输出版本、文件清单与校验和。不能只复制运行中的 `mailx.sqlite3`，也不能把备份目录直接放回当前运行目录覆盖。

后续在线备份采用 SQLite Backup API 生成数据库快照，同时冻结 blob 删除并复制快照引用的不可变文件；两者都完成后才能标记备份成功。[SQLite Backup API](https://www.sqlite.org/backup.html)。

恢复到新目录，校验清单和 schema 兼容性后再切换。桌面系统凭据库不随数据目录备份，恢复后需重新授权；Web 主密钥须独立保管，丢失时只能重新配置凭证。每个发布版本至少演练一次“新目录恢复并读取草稿”的流程。

## 8. 查询计划、索引与读写锁性能规范

MailX 面向数万至十万级本地缓存邮件，且单库采用 SQLite WAL（单写多读）架构。所有新增或修改 `core/src/storage/` 表结构、查询与后台维护任务的改动，须遵守以下五项工程红线：

### 8.1 启动路径与外键级联索引

- **启动路径 $O(1)$**：`Storage::open_with` 与阻塞启动的编号 SQL 迁移（`00XX_*.sql`）禁止对 `messages`、`message_bodies`、`message_parts`、`search_docs` 等无界大表做全表扫描或回填。历史状态清理或派生数据补齐统一延后至 `StartupReady` 后的后台维护任务（如 `body_inflight` 活跃小表用于 $O(1)$ 启动恢复，旧库残留由 `sweep_legacy_fetching_bodies` 后台一次性清扫）。
- **外键必有前导列索引**：任意指向 `messages`（及可能触发大表级联扫描的 `folders` / `accounts` / `drafts`）的外键约束，子表必须提供前导列覆盖该外键列的索引或主键（允许 `WHERE fk_col IS NOT NULL` 的部分索引）；否则每次 `DELETE FROM messages` 或目录清理都会退化为对子表的全表 `SCAN`。该约束由 `core/src/storage/perf_eqp_tests.rs` 中的全表自动化测试在 CI 中强制校验。

### 8.2 无 `ANALYZE` 统计信息下的确定性查询计划

- **不依赖 `sqlite_stat1`**：生产库与新建库均可能未运行 `ANALYZE`。所有面向大表的高频查询（邮件列表、文件夹计数、对话聚合、标签/联系人/分类筛选、概览、离线队列、已发送对账、退役 blob 回收等）必须在**未执行 `ANALYZE`** 的空库上仍选中预期索引，且不得对大表产生 `USE TEMP B-TREE FOR ORDER BY` 或 `SCAN messages`。
- **合理钉死驱动索引**：当查询规划器在无统计信息下可能误选低选择度索引或颠倒 `JOIN` 顺序时，使用显式 `INDEXED BY`、`CROSS JOIN` 或一元 `+` 抑制低效索引，确保驱动顺序确定。
- **部分索引谓词约束**：对部分索引使用 `INDEXED BY` 时，SQL `WHERE` 条件必须显式包含该部分索引定义的完整 `WHERE` 谓词，否则 SQLite 会在 `prepare` 阶段直接报错（`cannot use index`）。
- **回归断言**：新增或修改大表查询路径时，须在 `core/src/storage/perf_eqp_tests.rs` 补充无 `ANALYZE` 的 `EXPLAIN QUERY PLAN` 断言。

### 8.3 表达式可索引性、空表裁剪与轻量列投影

- **不破坏索引列**：`WHERE` 与 `JOIN` 条件中禁止对已建索引列套用无对应表达式索引的函数（如 `COALESCE(...)`、`substr(...)`、未建索引的 `lower(...)`）或非等价改写，避免索引退化为全表扫描。JSON 数组类筛选（如收件人 / 抄送人）应先走可下推的轻量预过滤（注意转义字符与 Unicode 转义直通），再对少量候选行精确解析，不得直接在大表全量行上执行 `json_each(...)`。
- **空辅助表按需裁剪**：主列表与计数查询涉及可选辅助表（如 `message_deletions`、`message_moves`、`message_archives`、`message_snoozes`、`message_set_aside`、`sender_rules`、`contact_aggregations`、`category_overrides` 等）时，先通过轻量存在性探测（如 `QueryTablePresence`、`CategoryQueryPlan`）判断表是否为空；空表分支直接裁剪对应的 `NOT EXISTS` / `JOIN` 子查询与 `CASE` 表达式，避免为未启用功能付出每行探测成本。
- **列表不投影大列**：列表页、计数、候选项与预取查询禁止在 SQL 中 `SELECT` `body_html`、`plain_text`、`sanitized_html` 等大字段（例如 `draft_list` 在 SQL 层做截断预览与空白判断），正文大列仅在详情读取等单封路径按需拉取。

### 8.4 读写连接分离（`ReadServicePool`）

- 所有纯只读查询（列表、搜索、计数、概览、详情、正文准备、草稿列表、联系人、分类与设置读取等）一律走只读快照池 `ReadServicePool`（`PRAGMA query_only = ON`），禁止为图方便直接锁主写入 `AccountService`。
- 禁止在主写锁或 SQLite 写事务内执行网络 I/O、大 MIME 解析、远程图片下载或 AI 请求；写事务只做已准备数据的短时落库。

### 8.5 后台派生维护串行与时间片预算

- 后台派生数据维护（FTS 索引补建、历史会话重串、旧 `fetching` 清扫、退役 blob 清理等）不得各自起独立无协调循环争抢唯一写锁，统一收口在 `spawn_background_maintenance` 内串行轮转执行。
- 每次写事务应控制在约 `<= 15 ms` 的小批次时间片内（小批量提交后主动让出写锁），并设置 `PRAGMA busy_timeout`，避免后台补建导致前台标记、删除、发信或同步入库出现秒级卡顿。
