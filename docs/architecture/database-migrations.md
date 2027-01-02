# 应用数据库版本化迁移与启动

状态：**Implemented（迁移与启动准入）**。应用启动时自动完成本地数据库准备，成功后才开放业务界面和账号操作；覆盖 v1 兼容、有序迁移、启动准入和失败重试。完整生产清单以 [migrations.rs](../../core/src/storage/migrations.rs) 及其引用的编号 SQL 为准，本页说明迁移与恢复机制，不重复维护最新 schema 版本号。备份恢复工具与完整升级保障仍是后续工作。

## 1. 目标与范围

数据库是 MailX 自己的应用数据库。生产路径是以产品名命名的 `MailX` 数据目录（见 `desktop/src/storage_location.rs`），核心接受宿主注入的 user-data-dir；数据库名和系统凭据 service（`MailX`）都不依赖应用 identifier。

本轮实现：

- 不可变的编号 SQL、显式有序迁移清单、历史校验及整批单事务执行。
- 已有 v1 数据库兼容，新数据库自动初始化，重复启动不重复执行迁移。
- 桌面启动主动准备核心；前端和后端都以核心就绪为业务准入条件；跨版本迁移持续超过 3 秒时显示延迟升级提示，并将 `migration_started` / `migration_finished` / `migration_failed` 实时写入本地诊断日志。
- CI 自动校验大表迁移 DML 执行计划（拦截关联大表扫描）与 2.5 万封合成邮件升级性能门禁。

本轮暂缓：迁移前离线文件快照、备份恢复入口、完整历史升级和故障注入矩阵、损坏数据库修复、自动降级与迁移取消。邮件连接、同步、发送和 OAuth 授权不属于本方案的实现范围。

目录锁、checksum、拒绝更高版本数据库和整批事务原子性继续作为核心语义保留。单事务整批回滚避免了升级中途失败或强关导致停留在中间版本、阻断旧版打开，也不引入启动期大库文件拷贝开销；仍不替代未来的完整备份恢复方案。

### 自托管实例的附件转存记录

[转存记录](../../server/src/attachment_export/schema.sql)保存在 Server 实例库，独立于 Core 邮件数据库及其编号迁移。包含[转存服务](web-server.md#可选的附件转存)的 Server 在启动时用一个事务创建表和索引。准备失败时仅停用本次启动的转存服务。

每个未删除位置按实际父目录标识和文件名唯一登记，包含尚未收尾的删除。发布日志也对这两项做唯一约束，避免同名中断后混淆归属。目录改名后需重新选择，重新占用目录项时旧位置退出清理范围。写入、发布和删除记录用于同版本中断恢复。`cancelling` 只继续清理，`shelved` 保留到用户主动恢复。请配对备份实例数据和主密钥，单独备份转存目录，并在独立环境中验证恢复。

## 2. 参考与取舍

以下结论来自固定提交的公开源码审阅，不是这些项目的运行验证：

| 参考 | 已观察的设计 | MailX 的取舍 |
| --- | --- | --- |
| [DBX 启动界面](https://github.com/t8y2/dbx/blob/a7d6b80e2cdbec2a3a8b8c62b9f31498eaefeee4/apps/desktop/src/StartupGate.vue#L14-L28)、[业务 IPC 拦截](https://github.com/t8y2/dbx/blob/a7d6b80e2cdbec2a3a8b8c62b9f31498eaefeee4/src-tauri/src/migration_gate.rs#L52-L64) | 安全迁移完成前不加载业务 App，后端另行拒绝业务命令 | 采用界面与后端共同控制准入；其凭证迁移向导、备份流程不引入本轮 |
| [DBX 表结构初始化](https://github.com/t8y2/dbx/blob/a7d6b80e2cdbec2a3a8b8c62b9f31498eaefeee4/crates/dbx-core/src/persistence/storage.rs#L2489-L2517) | 建表后检查字段，按需补列 | MailX 使用明确的版本序列，避免把字段存在性检查作为通用迁移历史 |
| [Yaak 迁移器](https://github.com/mountain-loop/yaak/blob/277bbe1baa9bba6f4dfe166a1ff9b1ba2c1f5331/crates/yaak-models/src/migrate.rs#L9-L65)、[数据库插件初始化](https://github.com/mountain-loop/yaak/blob/277bbe1baa9bba6f4dfe166a1ff9b1ba2c1f5331/crates-tauri/yaak-app-client/src/models_ext.rs#L132-L161) | rusqlite、编译嵌入的编号 SQL、逐步事务；初始化成功后发布服务 | 沿用 rusqlite 和核心自持存储；保留 MailX 的 checksum 与更高版本拒绝策略，不采用 Yaak 放宽历史校验的做法 |
| [Tauri 官方 SQL 插件](https://github.com/tauri-apps/plugins-workspace/blob/738c323cfc41fc1bb248991de9620383de788d4d/plugins/sql/src/lib.rs#L168-L240) | `preload` 在插件初始化时等待迁移，失败返回启动错误 | 采用启动时准备服务的原则；本轮不引入 SQL 插件，不向前端开放 SQL，也不改用其默认的 app-config 目录 |

宿主负责启动顺序与界面准入，core 负责数据库生命周期。迁移模块不依赖 Tauri，未来其他宿主可以复用同一入口。

## 3. 模块职责与文件组织

当前布局如下：

```text
core/src/storage/
  mod.rs                               # 目录锁、连接配置与存储操作
  migrations.rs                        # 有序清单、历史检查、事务执行
  migrations/
    0001_account_configuration.sql     # 旧 schema.sql 原样迁入
    0002_folders.sql                   # 文件夹缓存
    ...                               # 按功能追加，历史 SQL 不改写
desktop/src/
  state.rs                             # 启动状态、服务所有权、单次初始化/重试
  commands.rs                          # 状态接口、业务准入及既有来源检查
frontend/src/features/startup/
  ...                                  # 启动状态展示，Ready 后挂载业务页面
```

迁移描述由 Rust 静态清单提供：`version`、`description`、`sql`，并声明该版本完成后必须存在的业务表。SQL 使用 `include_str!` 嵌入二进制，校验值按当前原始 UTF-8 字节计算 SHA-256。清单从版本 1 开始连续递增，禁止重复、乱序或缺号；运行时验证清单，不通过悄悄排序掩盖错误。

新增迁移必须同时新增 SQL 和清单条目。运行时不扫描磁盘 SQL 目录，不下载迁移，不接受前端提供的 SQL、文件路径或目标版本。显式修改 Rust 清单使新增文件进入编译依赖。

### 既有迁移的兼容机制

以下记录解释已引入迁移的兼容行为，不是完整或最新的迁移清单。新增迁移继续以代码登记的顺序为准。

`0010_image_proxy_dns.sql` 为 `network_routes` 增加默认 0 的 `image_proxy_dns`，约束非 custom 路由不得启用；既有账号升级后保持受限策略。

`0011_account_removal.sql` 新建删除收据、已移除创建请求与待清理凭证引用三表，不修改已有账号或凭证。

`0012_account_provider_icon.sql` 为 `accounts` 增加 `use_provider_icon INTEGER NOT NULL DEFAULT 1 CHECK (use_provider_icon IN (0, 1))`，已有账号升级后默认启用服务商图标；此资料偏好不推进连接 `revision`，连接提交与 journal 恢复保留用户已保存的选择。

`0013_draft_attachments.sql` 新建草稿附件表，草稿删除时级联删除。

`0014_outbox_snapshot_blob.sql` 重建 `outbox`（SQLite 不能就地放宽 NOT NULL），新增快照哈希、字节数与释放时间三列，`mime` 改为可空；只搬结构，旧行的字节由 `Storage::open` 中的非 SQL 外迁步骤写成 blob 后再清空，见第 4.4 节。

`0015_account_smtp_size_limit.sql` 为 `accounts` 增加可空的 `smtp_size_limit`（字节，CHECK 大于 0），保存服务器在 `EHLO` 声明的 `SIZE`，只用于写信窗口的上限提示。

`0016_preview_state.sql` 为 `messages` 增加 `preview_state`（`missing` / `ready` / `failed`，默认 `missing`），已缓存正文的行升级为 `ready`。

`0017_inline_image_content_id.sql` 为 `draft_attachments` 建 `(draft_id, content_id) WHERE inline = 1` 部分唯一索引；`inline = 1` 与 `content_id` 非空成对由核心写入路径保证（SQLite 不能给已有表补 `CHECK`，不为此重建表）。

`0018_outbox_sent_copy_list.sql` 为 `outbox` 增加可空的 `preview` 与 `attachment_count`，入队时写入；已有的 `accepted` 行由启动时的非 SQL 外迁从未释放的快照补齐（与第 4.4 节同一模式，可重复执行）。

`0019_search_index.sql` 新建 FTS5 trigram 表 `search_fts`、映射表 `search_docs` 与状态表 `search_index_state`，并在 `messages`、`outbox` 上建删除触发器；已有数据不在迁移中写入，由启动后的后台任务分批补建（存储与搜索 5.1）。

`0020_message_deletions.sql` 新建删除队列，保存撤销窗口、服务器目标与重试状态。

`0021_message_archives.sql` 新建仅本机的归档表，按账号来源和 Message-ID（缺失时用本地 ID）保存状态。

`0022_draft_origin.sql` 为草稿增加 `user` / `mcp` / `ai` 来源，已有草稿默认 `user`；`ai` 是预留来源，不表示内置 AI 已接入。

`0023_attachment_origin.sql` 重建附件表，保留原顺序和引用并允许 `mcp` / `ai` 来源，同时重建 blob 和内嵌 Content-ID 索引。

`0024_sent_copy_identity.sql` 为 `messages` 增加可空的 `original_message_id` 和默认空串的 `sent_identity_policy`，分别保存服务商兼容层校验的原始标识和已处理策略版本；原生 `message_id_header` 保留。迁移本身不联网，不根据主题或时间回填身份。启动补做已有缓存的标准 `Message-ID` 对账；需要扩展头部的旧已发送缓存由启动后的同步按持久化策略标记分批补抓，每个已发送文件夹每轮最多 200 个，失败或重启可继续。规则与保护条件见[邮箱服务商兼容层](provider-compatibility.md#33-存储与恢复)。

`0025_oauth_bindings.sql` 为 `auth_profiles` 增加可空的 `oauth_binding_json`，新建 `oauth_client_registrations` 保存服务商的客户端登记；同时为 `outbox` 增加 `retry_started_at`（已尝试过投递的行以 `first_queued_at` 回填）与 `authorization_blocked_at`，用于手动重试重新计时和等待邮箱授权时不消耗投递次数。

`0026_contact_aggregations.sql` 新建全局的 `contact_aggregations`，按小写邮箱地址保存联系人聚合规则，并为 `messages` 建立按小写发件人地址与时间排序的索引。

`0027_conversation_threading.sql` 为 `messages` 增加可空的 `in_reply_to`、`references_header` 与 `conversation_id`，并建立按账号和会话的部分索引。迁移本身不联网；同步策略版本随之升为 `default:v2` / `qq:v2`，已缓存邮件的这两个邮件头由启动后的同步按文件夹分批补抓（每个文件夹每轮最多 200 封），失败或重启可继续。

`0028_conversation_rethread.sql` 为 `messages` 增加默认 0 的 `threading_version`，清空按旧规则计算的 `conversation_id`，并为待重建的行建部分索引。会话是可再生的派生数据：启动后由后台任务按当前规则分批重建（每批 200 封），期间无法识别的邮件按单封显示。规则见[邮件同步](mail-sync.md)。

`0029_message_translations.sql` 新建 `message_translations`，按（邮件、目标语言、是否含引用）保存译文：正文原始哈希、净化版本与分段版本、所用服务、源语言、译后主题、每段译文（JSON 数组）与是否部分翻译；邮件删除时级联删除。行只在这三项版本与当前邮件一致时被使用，因此正文或算法变化后无需清理任务即自然失效。译文属于邮件派生的敏感数据，设计见[邮件翻译](translation.md)。

`0030_starred_unread_index.sql` 为「此刻」概况的星标未读统计建立部分索引。

`0031_cursor_history_complete.sql` 为 `folder_sync_cursors` 增加 `history_complete`，并按已完成且未被截断的游标回填。

`0032_assistant_conversations.sql` 新建 `assistant_conversations`、`assistant_conversation_accounts` 与 `assistant_messages`，保存与内置助手的聊天记录（见[存储与搜索](storage-search.md#助手对话记录)）。账号 id 不做外键：移除账号的事务显式删除涉及它的对话。

`0033_sender_name_index.sql` 为 `messages` 建立 `(from_address, from_name)` 覆盖索引，收件人补全据此读取去重后的发件地址与显示名，不扫描邮件行；不新增表，不改已有数据。

历史 SQL 字节不变，旧配置快照缺少代理字段时默认关闭，旧账号快照或 journal 缺少 `useProviderIcon` 时默认开启。邮件联网在启动准入后进行。备份恢复与完整升级保障仍是后续工作。

### EWS 配置与标识映射

`0034_exchange_ews.sql` 为账号增加默认 `imapSmtp` 的 `mail_backend`，新增真实 EWS 连接表、按来源和文件夹隔离的 ItemId 映射以及本地 UID 分配状态。旧账号端点、认证引用和来源 ID 不变化，不重建 `mail_connections` 或历史 SQL。EWS 不产生假的 IMAP/SMTP 行，删除账号或文件夹时一起清理其映射；恢复日志继续接受旧账号 JSON。

### 邮件摘要缓存

`0035_message_summaries.sql` 新建 `message_summaries`，保存内置助手对邮件的摘要：主键为 `(message_id, style, language)`，`message_id` 外键引用 `messages(id)` 并随邮件级联删除；`language` 是翻译目标语言代码或 `original`。每行记录 `source_sha256`（主题、发件人、接收时间与正文文字的哈希）与 `prompt_version`，两者任一与当前不一致就视为过期，不需要清理迁移。不改已有表与数据。设置页可清除全部摘要（见 [AI Runtime](../ai-runtime/README.md#4-运行生命周期)）。

### 未读发件人索引

`0036_unread_sender_index.sql` 为 `messages` 建立部分索引 `messages_unread_by_sender`（`folder_id, lower(from_address)`，仅 `is_read = 0` 的行），「此刻」概况按发件地址汇总收件箱未读时只读未读行，不扫描整个收件箱；不新增表，不改已有数据。

### 历史同步范围与后台回填状态

`0037_history_sync.sql` 为 `accounts` 增加可空的 `sync_window`（单账号同步范围覆盖，空值表示跟随全局设置），并为 `folder_sync_cursors` 增加历史回填的目标日期、已覆盖起点、游标边界、已拉取/总计封数、任务状态（`idle` / `running` / `paused` / `completed` / `failed`）与受控失败码。已有账号与游标保持为空和 `idle`，不重抓或隐藏既有缓存。

### 日程与待办提取缓存及操作状态

`0038_action_items.sql` 新建 `message_action_extractions` 与 `message_action_states`，均外键引用 `messages(id)` 并随邮件级联删除，不改已有表与数据。前者按 `message_id` 缓存内置 AI 提取的日程与待办 JSON 及 `source_sha256`、`prompt_version`（随清除摘要缓存一并清理）；后者按 `(message_id, item_key)` 记录本机 `added` / `dismissed` 操作状态（设计见[日程与待办识别](action-items.md)）。

### 删除队列接受 UIDVALIDITY 代际 0

`0039_zero_uid_validity.sql` 重建 `message_deletions`，把 `uid_validity` 的约束从 `> 0` 放宽为 `>= 0`，使返回 UIDVALIDITY `0` 的目录中的邮件也能排队删除。其余列、约束、默认值与两个索引不变，已有待删除记录原样保留。

### 全局发信签名、内嵌图片与账号默认绑定

`0040_signatures.sql` 新建 `signatures`、`signature_images` 与 `account_signatures` 三张表，不改已有表与数据。`signature_images` 外键引用 `signatures(id)` 级联删除，其 `blob_hash` 纳入启动时的 blob GC 集合；`account_signatures` 以 `account_id` 为主键，同时外键引用 `accounts(id)` 与 `signatures(id)` 级联删除，删除账号或删除签名时自动清理默认绑定。

`0041_signature_default_mode.sql` 为 `signatures` 增加 `is_default`（配合部分唯一索引保证至多一个全局默认签名），并重建 `account_signatures` 增加 `mode`（`none` / `specific`；未记录行即表示跟随全局默认签名），已有行保留为 `specific`。

### 移动到其他文件夹的队列

`0042_message_moves.sql` 新建 `message_moves`，记录用户请求、尚未在服务器上完成的移动（源位置、目标文件夹、首次执行前读取的目标 UIDVALIDITY / UIDNEXT、撤销期限与重试次数），不改已有表与数据。外键引用 `messages(id)`、`accounts(id)` 与源、目标 `folders(id)`，均级联删除。行为见[移动邮件到文件夹](mail-move.md)。

### 不加密连接与信任证书

`0043_connection_security.sql` 重建 `mail_connections`：`tls` 的取值增加 `none`，新增可空的 `trusted_certificate`（64 位小写十六进制，`tls = 'none'` 时必须为空）。SQLite 不能原地修改 CHECK 约束，因此先建新表、原样复制全部行再替换；已有连接的值不变，新列为空。没有其他表引用 `mail_connections`。旧版本读不了使用 `none` 或信任证书的账号；只用 TLS 且未信任证书的账号不受影响。行为见[网络与安全](network-security.md)。

### 自建 Exchange 信任证书

`0044_ews_trusted_certificate.sql` 为 `ews_connections` 新增可空的 `trusted_certificate`（64 位小写十六进制，仅 `https` 地址可填）。已有行为空。`http` 地址不需要迁移，`url` 列本身没有协议约束。旧版本读不了使用信任证书或 `http` 地址的 Exchange 账号。

### 发信模板

`0045_templates.sql` 新建四张表，不改已有数据：`templates`（名称、仅新邮件使用的主题、正文 HTML 与纯文本、排序）；`template_files`（模板的文件，`inline = 1` 时为带 `content_id` 的内嵌图片，`inline = 0` 留给以后的模板附件，CHECK 保证两者成对；`blob_hash` 纳入启动时的 blob GC 集合）；`template_defaults`（`new` / `reply` / `forward` 各至多一个全局默认，回复全部没有自己的行，跟随回复）；`account_templates`（主键 `(account_id, kind)`，`mode` 为 `none` / `specific`，未记录即跟随默认）。外键引用 `templates(id)` 与 `accounts(id)` 级联删除。

同一迁移给 `drafts` 增加可空的 `template_id`（引用 `templates(id)`，删除模板时置空）与 `untouched_fingerprint`。后者是应用生成草稿内容（创建或套用模板）时，主题、签名块以外的正文文字与 `cid:` 图片数的 64 位 FNV-1a 指纹，忽略空白；草稿仍与它一致时视为用户还没写任何内容。已有草稿两列为空，行为不变。旧版本忽略新列，可以正常读取草稿。

### 发件地址（别名）

`0046_sender_identities.sql` 新建 `sender_identities`（账号的别名：地址、可空的发件人名称与回复地址、`hidden`、`is_default`；`(account_id, lower(address))` 唯一，每个账号至多一行 `is_default = 1`，随账号级联删除）与 `identity_signatures`（别名的签名覆盖，结构同 `account_signatures`，未记录即跟随账号，签名删除时级联删除）。主地址不存行，仍是 `accounts.email_address`。同一迁移给 `drafts` 增加可空的 `sender_address`，`NULL` 表示主地址；已有草稿为空，行为不变。旧版本忽略新表与新列，用别名的草稿在旧版本中会按主地址发出。

### 模板带来的草稿附件

`0047_template_files.sql` 给 `draft_attachments` 增加 `from_template`（`0` / `1`，默认 `0`），标记模板套用时复制进草稿的普通附件，切换模板时只替换这些附件。表是 STRICT 表，用 `ADD COLUMN` 加带 CHECK 的列即可，不需要重建；已有附件都是 `0`。模板自己的普通附件存在 `0045` 建的 `template_files` 里（`inline = 0`）。旧版本忽略这一列，能正常读取。

### 发件地址第二期（通配、自动密送与建议）

`0052_identity_templates.sql` 新建 `identity_templates`（`identity_id`、`kind`、`mode`、`template_id`），每个别名的每种草稿类型最多一行，只存覆盖；没有行表示跟随账号，模板删除时级联删除该行。旧版本忽略这张表，能正常读取。

`0048_identity_bcc_and_suggestions.sql` 给 `accounts` 增加可空的 `reply_to TEXT`，并给 `accounts` 和 `sender_identities` 分别增加 `bcc TEXT NOT NULL DEFAULT '[]'`。已有主地址的回复地址为 `NULL`，主地址与别名的自动密送均为空列表。`sender_identities` 新增带 0/1 约束的 `is_wildcard INTEGER NOT NULL DEFAULT 0`。已有行的地址和默认设置照旧，含 `*` 的地址继续按字面匹配。保存通配别名时才将 `*@domain` 与标记 1 一并写入，地址唯一索引沿用 v46。发件箱的信封 JSON 可记录冻结时的发件人名称 `fromName`，并新增 `fromWildcard`，旧信封缺少此字段时按 `false` 读取。信封追加自动密送时，`explicitRecipientCount` 记录草稿收件人在数组中占的长度，显示收件人数、预览和统计时只读取这一段；旧信封的收件人均来自草稿。新表 `identity_suggestion_dismissals` 以 `(account_id, address)` 为主键，地址按小写写入，`created_at` 记录忽略时间，删除账号时级联清除。

### 别名单独的 SMTP 服务器

`0049_identity_smtp.sql` 新建 `identity_smtp`。每个别名至多一行，保存 `identity_id`、`account_id`、`host`、`port`、`tls`、`username`、可空的 `trusted_certificate` 和唯一的 `auth_profile_id`。组合外键保证别名和密码认证配置都属于同一账号。密码只在 SecretStore 中，`auth_profiles` 保存其引用与受信端点。已有别名没有对应行，继续使用账号服务器。

原有 `credential_journal` 可记录账号配置快照或单个别名服务器的写入意图。更新账号连接只替换账号收发使用的认证配置。迁移保留 `secret_gc` 中的待清理项，并解除对账号移除收据的外键依赖，使仍存在的账号也可在移除别名服务器时登记待清理的密码。

### 已发送副本的目标与写入进度

`0050_sent_copy_targets.sql` 在 `accounts` 和 `sender_identities` 增加可空的 `sent_folder`。发件箱用 `copy_folder_id` 和 `copy_source_id` 记录入队时的目标和邮箱来源。目标没有删除时置空的外键，以免丢失用户原先的选择。`copy_status`、`copy_error`、`copy_attempts` 和 `copy_next_attempt_at` 保存独立于 SMTP 的写入状态与重试进度。`copy_uid_validity`、`copy_uid` 保存远端匹配凭据。部分索引覆盖已接受且待写入的行。旧地址沿用默认值，旧发件箱项为 `notNeeded`；升级不会补写历史邮件。

### 已发送副本的目标文件夹身份

`0051_sent_copy_generation.sql` 增加 `copy_remote_name` 和 `copy_target_uid_validity`。有待写入的 IMAP 副本在入队时记录已知目标名和 UIDVALIDITY，尚未知的世代在首次远端检查时固定。升级 v50 时用已有 APPENDUID 或目标文件夹的已知世代补齐；升级前从未记录过的历史世代无法追溯。v50 迁移及其校验和保持原样。

### 签名的编辑来源

`0053_signature_editor_mode.sql` 为 `signatures` 增加 `editor_mode TEXT NOT NULL DEFAULT 'visual'`（`visual` / `source`），记录签名由可视化编辑器还是 HTML 源码编辑器保存。已有签名都记为 `visual`，继续按写信区白名单清洗；旧版本忽略这一列，能正常读取，保存时按可视化签名处理。保存请求省略该字段时，更新保留库中原值，新建记为 `visual`。

### 本地优先所有权、统一本地铸号器与退役日志

`0054_local_first_ownership.sql` 在不重建 `accounts` 与 `messages` 根表的前提下增量扩展本地优先字段与侧表：

- 为 `accounts` 增加 `protocol_kind TEXT` 并以既有 `mail_backend` 回填；读路径统一经 `COALESCE(protocol_kind, mail_backend)` 解析，后续新增协议或本机容器时在旧列 `mail_backend` 写 `'imapSmtp'` 占位。
- 为 `folders` 增加 `origin TEXT NOT NULL DEFAULT 'remote'`（`remote` / `local`），同步枚举、历史回填与 `replace_folders` 仅处理 `origin = 'remote'` 文件夹。
- 新建 `folder_seq(folder_id, generation, highest_uid)` 作为非 UID 协议与本机文件夹的唯一单调铸号器；将 `ews_folder_state` 中已有的 EWS 水位迁入 `folder_seq`（`generation = 1`），并清空保留 `ews_folder_state` 为空表（不 `DROP`），保证每次启动的 `verify_required_tables` 对历史迁移 `0034` 持续通过。
- 为 `messages` 增加 `sync_link_state`（`linked` / `detached` / `local_only`，默认 `linked`）与 `body_retention`（`cache` / `pinned` / `authoritative`，默认 `cache`），并为 `message_bodies(raw_sha256)` 建立索引。
- 新建 `blob_retirements(raw_sha256, reason, retired_at)` 记录正常业务删除产生的待回收哈希，供启动时 `recover_bodies()` 区分确认退役文件与需移入 `blobs/orphans/<YYYYMMDD>/` 隔离区的异常孤儿文件。

该迁移只加列、加表与加索引，已有账号、邮件与缓存保持原义；旧版应用按 `user_version` 前向迁移规则拒绝打开更高版本数据库。

### 搜索正文覆盖统计部分索引

`0055_search_docs_body_index.sql` 为 `search_docs` 建立部分索引 `search_docs_with_body`（`email_id`，仅 `has_body = 1` 的行），使邮件列表 `email_coverage` 统计已索引正文数量时直接读取有正文的索引项，避免在多文件夹视图下全扫 `messages` 或仅含信头的 `search_docs` 行；不新增表，不改已有数据。

### 本地导入批次

`0056_import_batches.sql` 新增 `import_batches(id, account_id, folder_id, created_at, finished_at, undone_at, total_count, imported_count, duplicate_count, failed_count)`，并为 `messages` 增加可空的 `import_batch_id`（`REFERENCES import_batches ON DELETE SET NULL`，删除批次历史不会删除邮件），建立 `messages(import_batch_id)` 部分索引。`.eml` / mbox 导入在同一本机容器内按 `raw_sha256` 去重；撤销批次删除该批次创建的全部邮件，并把不再被任何消息引用的正文哈希写入 `blob_retirements`，由启动清理统一回收。该迁移只加表与可空列，旧版应用按前向规则拒绝打开更高版本数据库。

### 发件箱定时发送时间

`0057_outbox_scheduled_at.sql` 为 `outbox` 增加可空的 `scheduled_at TEXT`，用于记录定时发送邮件的目标时间（RFC 3339 UTC），与撤销发送延迟及自动重试退避使用的 `not_before` 区分开来。已有发件箱行保持为 `NULL`，行为不变；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 邮件延后提醒（仅本机）

`0058_message_snoozes.sql` 新建 `message_snoozes(account_id, mailbox_source_id, archive_key, snoozed_at, snoozed_until, awakened_at, reminder_dismissed)` 及部分索引 `message_snoozes_due(snoozed_until)`（仅 `snoozed_until IS NOT NULL` 的行）。键与 `message_archives` 对齐，按账号、邮箱来源和 `Message-ID`（无头时按本地 id）标识收件箱邮件，跨 `UIDVALIDITY` 重置保留，账号删除时级联清理。活跃延后期间 `snoozed_until` 非空；到期唤醒后置空 `snoozed_until`、写入 `awakened_at` 并保持 `reminder_dismissed = 0`，以便邮件回到收件箱“今天”顶部并显示待处理提醒，打开或操作后置 `reminder_dismissed = 1` 且保留 `awakened_at`。不改已有表与数据；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### POP3 连接、服务器副本策略与身份账本

`0059_pop3.sql` 新增两张侧表，不重建 `accounts` 与 `messages`：

- `pop3_connections` 保存 POP3 收信端点（`host`、`port`、`tls`、`username`、`trusted_certificate`）与 `auth_profile_id`，并保存服务器副本策略：`leave_on_server_policy`（`keepForever` / `deleteAfterFetch` / `deleteAfterDays`，默认 `keepForever`）、`leave_on_server_days`（只在 `deleteAfterDays` 时存在，1–3650，其他策略必须为空）、`delete_on_server_when_deleted_locally`（默认 0），以及 `CAPA` 探测结果 `supports_uidl` / `supports_top`（可空，`NULL` 表示尚未探测）。`account_id` 为主键并随账号级联删除；`(account_id, auth_profile_id)` 复合外键指向 `auth_profiles`，可延迟到事务提交时校验。`trusted_certificate` 与 `0043` / `0044` 同规则（64 位小写十六进制，仅 `tls <> 'none'` 可填）。可选 SMTP 服务器仍写入 `mail_connections(protocol = 'smtp')`；`accounts.mail_backend` 保留其历史 CHECK，新后端在 `accounts.protocol_kind` 记 `pop3`，旧列写 `'imapSmtp'` 占位。已有账号不受影响；旧版应用读不了 POP3 账号，并按前向迁移规则拒绝打开更高版本数据库。
- `pop3_uidl_state` 每个服务器邮件身份一行：`uidl`（`UIDL` 值或 `seqfp:` 指纹）、`uidl_kind`、尺寸、`Message-ID` 头、可空的本地 `message_id`（本地邮件最终删除时置空）、状态机（`seen` / `fetched` / `body_skipped` / `delete_pending` / `delete_issued` / `deleted` / `gone`）、首次与最近见到的时间、`fetched_at`、`deleted_locally_at`、`server_delete_after`、`delete_issued_at`、`server_deleted_at` 与 `last_error`；`UNIQUE(account_id, mailbox_source_id, uidl)`，并建两个部分索引（待删账本、按本地邮件反查）。迁移只建表与索引，不写入任何行；移除账号或切换收件来源时级联或显式清理。

### 首次同步历史已读选项

`0060_pop3_first_sync.sql` 为 `pop3_connections` 增加 `mark_history_read_on_first_sync INTEGER NOT NULL DEFAULT 0 CHECK (… IN (0, 1))` 与可空的 `initial_sync_completed_at TEXT`。前者是一次性的首轮历史已读选项，属于用户设置，随连接一起保存；后者记录首次完整同步完成的时刻，只有同步轮次写入，连接保存与输入校验都会丢弃客户端提交的值，无该值表示首轮尚未完成。判定只读 `initial_sync_completed_at`，选项关闭时首轮同样会写入该时刻，因此之后再打开选项不会影响已经到达的邮件；切换到另一个收件服务器等于新的邮箱来源，该时刻随旧来源一起清空。迁移会给已有 UIDL 记录（即已经完成过同步）的账号补写该时刻，避免升级后才打开选项时把整箱旧邮件一次性标为已读；没有任何同步记录的账号保持未完成。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 全局发件人规则（仅本机）

`0061_sender_rules.sql` 新建 `sender_rules(address, is_priority, is_blocked, updated_at)` STRICT 表（主键为按 ASCII 小写规范化的精确邮箱地址 `address`）与两个部分索引 `idx_sender_rules_priority`、`idx_sender_rules_blocked`。表级 `CHECK` 约束保证 `is_priority` 与 `is_blocked` 均只取 `0 / 1` 且不能同时为 `1`（互斥）。当某地址的两项标记均关闭时删除对应行。规则跨账号生效且仅影响本机阅读、未读角标、通知与检索行为，不改服务器文件夹或邮件状态，也不改动已有表与数据；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 本地智能邮件分类与发件人主列表选项

`0062_mail_categories.sql` 为 `sender_rules` 增加可空的 `category_override`（`personal` / `notifications` / `newsletters`）与默认 0 的 `show_in_main_list`，并建立覆盖两者的部分索引 `sender_rules_categories`；同时为 `messages` 增加默认 `'personal'` 的 `detected_category`、默认 0 的 `is_code_candidate` 及按账号/文件夹/分类排序的索引 `messages_detected_category`。迁移会直接在 SQLite 内对既有已缓存邮件主题与发件人模式回填 `is_code_candidate` 与 `detected_category`，无需联网重抓邮件头；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 本地邮件标签（仅本机）

`0063_mail_tags.sql` 新建 `mail_tags(id, name, color, sort_order, created_at, updated_at)` 与 `message_tags(account_id, mailbox_source_id, archive_key, tag_id, created_at)`（`WITHOUT ROWID`）两张 STRICT 表，以及 `mail_tags_order`、`message_tags_by_tag` 两个索引。标签名称唯一性在核心事务中按 Unicode 小写不区分大小写校验，颜色限定 `#rrggbb`；删除标签或移除账号时通过外键 `ON DELETE CASCADE` 自动清理关联行，绝不删除邮件。绑定键 `(account_id, mailbox_source_id, archive_key)` 与 `message_archives` / `message_snoozes` 保持一致（有 `Message-ID` 时使用 `m:<message_id_header>`，无头普通邮件使用 `i:<message_id>`，无头本机已发送副本使用 `o:<outbox_id>`），使标签跨文件夹移动、本机归档、`UIDVALIDITY` 重置持续保留；`reconcile_sent_copies` 核对服务商重写 `Message-ID` 的已发送副本时会自动把旧键标签迁移到新键。迁移不改已有表与数据；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 快速退订信头（`List-Unsubscribe`）

`0064_list_unsubscribe.sql` 为 `messages` 表增加可空列 `list_unsubscribe TEXT`，保存经过有界校验规范化的 RFC 2369 `List-Unsubscribe` 退订目标（仅保留合法 `http(s)://` 与 `mailto:`）。新同步的邮件头、已下载正文与导入邮件直接写入该列；迁移前已缓存正文但该列为空的旧邮件会在 `get_email` 读取时按需从本机原始 MIME 头部前缀（最多 64 KiB）惰性提取并回填，失败时静默降级为无退订入口，不影响邮件阅读。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 端到端加密配置同步与本地备份元数据

`0065_e2ee_sync.sql` 新建五张 `STRICT` 侧表及两个索引（`e2ee_sync_records_dirty`、`e2ee_sync_records_kind`），不改已有业务表与数据：

- `e2ee_sync_state`（`singleton = 1` 单行表）：保存本机同步 `device_id`、`vault_id`、远端后端与选项 `config_json`、本机 HLC 水位 `last_hlc`、已同步水位 `last_synced_hlc`、远端 `ETag` 与最近同步状态统计。未启用同步时不写入任何行。
- `e2ee_sync_records`：按 `record_key`（`<kind>:<record_id>`）记录可同步配置项的 HLC 逻辑时钟、软删除墓碑（`deleted` / `deleted_at_ms`）、待推送脏标记 `dirty` 与载荷指纹 `payload_hash`。
- `e2ee_sync_passthrough`：原样暂存更高版本客户端写入、当前版本未知 `kind` 或更高 `schemaVersion` 的加密记录信封，写回远端时无损透传。
- `e2ee_sync_pending`：暂存父实体（如所属账号）尚未到达的子记录密文信封，待父实体同步到位后重放落库。
- `e2ee_sync_blob_cache`：跟踪签名与模板内嵌图片加密块（`blob_id`、`plain_sha256`、`remote_present`）的远端存在状态，避免重复上传。

所有邮箱密码、API 密钥、同步口令及远端存储访问令牌仍保存在系统 `SecretStore` 中，不落入 SQLite；信封格式与合并规则见[端到端加密配置同步与本地备份](e2ee-sync.md)。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 联系人聚合范围与自定义显示名称

`0066_contact_aggregation_scopes.sql` 重建全局表 `contact_aggregations`，将主键由 `address` 扩展为 `(address, sender_name_key)`（`sender_name_key = ''` 表示整地址聚合，非空值表示按 ASCII 小写规范化发件人名称的单发件人聚合），新增可空列 `sender_name`（仅非空 `sender_name_key` 允许非空，表级 `CHECK` 约束保证成对）与 `custom_name`（仅允许 `NULL` 或非空文本）；已有 v65 规则原样迁入为整地址聚合（`sender_name_key = ''`、`sender_name = NULL`、`custom_name = NULL`）。同一迁移在 `messages` 上建立表达式索引 `messages_by_sender_scope`（`(lower(from_address), lower(trim(COALESCE(from_name, ''), ' ' || char(9, 10, 13))), received_at DESC, id DESC)`），用于共用地址多发件人检测与单发件人视图过滤。同一邮箱地址下整地址规则与单发件人子规则由核心事务保持互斥。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### OpenPGP 密钥

`0067_openpgp_keys.sql` 新建三张 STRICT 表：`openpgp_keys(fingerprint, public_key, secret_key, secret_ref, imported_at, updated_at)` 以大写十六进制指纹为主键，`CHECK` 保证 `secret_key` 与 `secret_ref` 同时为空或同时存在；`openpgp_key_addresses(address, fingerprint)` 与 `openpgp_sender_keys(address, fingerprint, encrypt_by_default, sign_by_default, updated_at)`（两个默认值列为 0 / 1，默认 0）以外键引用 `openpgp_keys` 并 `ON DELETE CASCADE`，各有按指纹的索引。私钥以 OpenPGP S2K 加密保存，口令在系统凭据库，见 [OpenPGP](openpgp.md)。不改动已有表与数据。

### 历史默认直连路由升级为跟随应用默认

`0068_account_route_inherit.sql` 将升级前（尚无应用级网络路由设置时由界面默认写入的）`network_routes` 中 `kind = 'direct'` 的行一次性更新为 `'inherit'`，并将 `e2ee_sync_state.config_json` 中 `$.route.kind = 'direct'` 的同步传输路由一并更新为 `'inherit'`，与 `settings.json` 对旧版翻译、AI 路由的升级策略对齐。已配置自定义代理（`custom` / `proxy`）的账号与同步后端保持不变，不推进 `accounts.revision` 或 `network_routes.revision`，也不访问系统凭据库；迁移完成后用户新保存的 `'direct'`（保持直连）不会被再次覆盖。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### Microsoft Graph 连接、远端邮件映射与增量游标

`0069_microsoft_graph.sql` 为 `MailBackend::Graph`（`accounts.protocol_kind = 'graph'`，`accounts.mail_backend` 写 `'imapSmtp'` 占位）新增三张 `STRICT` 侧表及一个索引，不重建 `accounts` 与 `messages`：

- `graph_connections(account_id, base_url, auth_profile_id)`：保存 Microsoft Graph REST 根地址与 OAuth `auth_profiles` 引用，删除账号时随外键级联清理，复合外键 `(account_id, auth_profile_id)` 指向 `auth_profiles(account_id, id)`。
- `graph_items(account_id, mailbox_source_id, folder_id, item_id, change_key, uid)` 与索引 `idx_graph_items_account_folder_uid`：将每个文件夹内的 Graph 远端消息 ID 映射为由 `folder_seq` 在 `PROXY_GENERATION` 下单调铸造的本地 `uid`；删除邮件后保留映射以免本地 UID 复用。
- `graph_folder_cursors(folder_id, account_id, mailbox_source_id, delta_link, next_link, backfill_cutoff, updated_at)`：保存每个文件夹的增量 `@odata.deltaLink`、未完页的 `@odata.nextLink` 与历史回填边界；遇到 `410 Gone` / `syncStateNotFound` 时仅清零 `delta_link` / `next_link` 而不删除 `graph_items`。

旧版已保存的 Microsoft OAuth IMAP/SMTP 账号（`microsoft-personal-v1` / `microsoft-work-v1`）保持原样继续工作；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 局部正文缓存

`0070_partial_message_bodies.sql` 为 `message_bodies` 增加 `is_partial INTEGER NOT NULL DEFAULT 0 CHECK (is_partial IN (0, 1))`、`upgraded_from_sha256 TEXT` 与 `upgraded_from_size INTEGER`。已有正文保留为完整缓存，按需下载的局部正文标记为 `1`。当局部正文原地透明升级为完整缓存且净化 HTML 与链接未变时，记录升级前的局部哈希与大小（并同步迁移匹配的 `message_translations.raw_sha256`），避免当前已打开的阅读器 `BodyBinding` 或译文缓存失效；后续显式重拉会清空该字段。读取大附件、解密签名校验或导出原文等操作需要完整缓存时，会按[正文同步规则](mail-sync.md#已实现按需正文)补齐原文。

### 账号特殊文件夹角色手动映射

`0071_folder_role_overrides.sql` 为 `folders` 增加可空列 `detected_role TEXT CHECK (detected_role IS NULL OR detected_role IN ('inbox', 'sent', 'drafts', 'archive', 'junk', 'trash', 'other'))`，用既有 `origin = 'remote'` 文件夹的 `role` 一次性回填 `detected_role`，并新建 STRICT 侧表 `account_folder_role_overrides(account_id, mailbox_source_id, role, folder_id, updated_at)`（主键 `(account_id, mailbox_source_id, role)`，`role` 限定为 `archive` / `sent` / `drafts` / `junk` / `trash`，`UNIQUE(account_id, mailbox_source_id, folder_id)` 防止同一文件夹同时持有多个手动覆盖，外键引用 `accounts(id)` 与 `folders(id)` 均 `ON DELETE CASCADE`）。每次文件夹列表同步（`replace_folders`）或离线调整映射后均在事务内按 `detected_role` 与 `account_folder_role_overrides` 重算生效的 `folders.role`，使已有同步、删除、清空、归档与已发送查询自动遵循手动映射；若被指定的远端文件夹在服务器上被删除，级联删除该覆盖行并自动回退至服务器自动识别结果。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 侧栏文件夹本地偏好与排序

`0072_folder_preferences.sql` 新建 STRICT 侧表 `folder_preferences(folder_id, pinned_position, pinned_alias, hidden, sync_paused, sort_order, updated_at)`，主键 `folder_id` 外键引用 `folders(id) ON DELETE CASCADE`，并为非空 `pinned_position` 建立部分索引 `idx_folder_preferences_pinned`。仅在某文件夹存在非默认偏好时保留行（全恢复默认时自动清理稀疏行），从而在目录重命名或 `MigrateLocalFolders` 迁移来源时完整保留偏好、删除目录或账号时自动级联清理。其中 `sync_paused = 1` 使远端目录跳过后台自动轮询与历史回填、改为打开时按需同步（与虚拟镜像目录共享唤醒通路，但不改变 `Folder.on_demand_sync` 的虚拟镜像语义，也不影响已缓存邮件的跨目录检索与标签）。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 本地通讯录、联系人分组与补全抑制

`0073_contacts.sql` 新建六张 `STRICT` 表及三个辅助索引，不改动已有邮件、账号与发件人规则表：

- `address_books(id, kind, account_id, name, read_only, remote_id, sync_token, created_at, updated_at)`：地址簿容器表，`kind` 限定为 `local` / `carddav` / `graph` / `ews`，`CHECK` 约束保证仅 `local` 类型 `account_id` 为空、其余远端类型绑定 `accounts(id)` 并 `ON DELETE CASCADE`；迁移预置唯一本地默认通讯录 `local-default`。
- `contacts(id, book_id, uid, display_name, company, title, phone, notes, is_starred, source, vcard_extra, remote_etag, created_at, updated_at)` 及索引 `idx_contacts_book_name`：按地址簿保存联系人主体，约束 `(id, book_id)` 与 `(book_id, uid)` 唯一，`vcard_extra` 保留导入的未映射 vCard 扩展属性。
- `contact_emails(contact_id, book_id, address, label, is_primary, position)` 及索引 `idx_contact_emails_address`：保存规范化 ASCII 小写邮箱，`UNIQUE(book_id, address)` 保证同一地址簿内每个邮箱唯一归属一位联系人，外键 `(contact_id, book_id)` 指向 `contacts(id, book_id)` 并 `ON DELETE CASCADE`。
- `contact_groups(id, book_id, name, sort_order, created_at, updated_at)` 与 `contact_group_members(group_id, contact_id, book_id, added_at)`（含索引 `idx_contact_group_members_contact`）：保存同地址簿内的联系人分组与成员关系，均随父实体级联删除。
- `contact_suggestion_suppressions(address, created_at)`：记录用户明确从自动补全与往来候选中移除的小写邮箱地址。

该迁移不改已有表与数据，设计边界见[联系人与通讯录设计](contacts.md)；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 按文件夹离线保存与局部缓存跳过原因

`0074_folder_offline.sql` 为 `folder_preferences` 增加 `keep_offline INTEGER NOT NULL DEFAULT 0 CHECK (keep_offline IN (0, 1))`，记录本机按文件夹的离线保存开关（不参与 E2EE 同步，仍随文件夹删除级联清理）。同时为 `messages` 增加可空列 `offline_failure TEXT CHECK (offline_failure IS NULL OR offline_failure IN ('tooLarge', 'corrupt', 'stale'))`：当 `is_partial = 1` 的可读局部缓存升级完整原文遇到永久失败、又必须保留局部缓存时，用它单独记录离线跳过原因，避免破坏 `body_state = 'ready'` 的阅读状态。完整原文下载成功、清除离线缓存或之后成功重试时清空该列。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 待删除邮件的废纸篓复制进度

`0075_deletion_trash_copy.sql` 为 `message_deletions` 增加 `trash_copy INTEGER NOT NULL DEFAULT 0 CHECK (trash_copy IN (0, 1, 2))`：0 为尚未发出，1 为 `UID COPY` 已发出但没有收到答复，2 为服务器已确认复制。该列只在 IMAP 服务器没有 `MOVE`、用 `UID COPY` + `\Deleted` + `UID EXPUNGE` 移到 Trash 时变化；值 1 在发出 `COPY` 前以 `synchronous=FULL` 写入。写回时值为 1 的行不打开文件夹、直接恢复显示并记入诊断日志，值为 2 的行只补发 `\Deleted` + `UID EXPUNGE`，因此重试不会在 Trash 中留下第二份副本（见[删除邮件](mail-sync.md#已实现删除邮件自动测试覆盖经-macos-用户手测)）。升级时已排队的删除取默认值 0，照常执行；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 邮件已回复与已转发状态标记

`0076_message_response_flags.sql` 为 `messages` 增加 `is_replied INTEGER NOT NULL DEFAULT 0 CHECK (is_replied IN (0, 1))` 与 `is_forwarded INTEGER NOT NULL DEFAULT 0 CHECK (is_forwarded IN (0, 1))`，并用已缓存的 `messages.flags`（`\Answered`、`$Forwarded` / `Forwarded`）以及同账号已发送文件夹中 `in_reply_to` 匹配的记录一次性回填历史状态；其中已发送 `in_reply_to` 回填以 `folders(role = 'sent')` 驱动 `messages_by_folder` 再按 `messages_by_message_id` 定位目标邮件，避免在大缓存邮箱上触发全表关联扫描；`verify_history` 同时接受优化后的 SQL 校验和与 `v0.9.7` 首发的原始 `0076` 校验和，使已完成 `v0.9.7` 迁移与停留在 `0075` 待继续迁移的数据库均可直接打开。同时重建 `flag_changes` 表保留既有待写回记录，并将 `flag` 约束扩展为 `('seen', 'flagged', 'answered', 'forwarded')`，用于发信送达后向服务器异步写回 `\Answered` / `$Forwarded` 或 MAPI 扩展属性（服务器不支持时静默降级为 `local` 保留在本机）。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 「等你回复」的本机忽略标记

`0077_reply_dismissals.sql` 新建仅本机使用的 `message_reply_dismissals` 表，主键为 `(account_id, mailbox_source_id, archive_key)`（身份键同 `message_archives` / `message_snoozes`，优先 `m:<Message-ID>`，缺失时 `i:<id>`），随账号级联删除，记录用户在「此刻 → 等你回复」中标记为“无需回复”的邮件。该表不改动邮件服务器状态，升级无历史回填；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 邮件模板预设收件人

`0078_template_recipients.sql` 为 `templates` 增加 `to_addresses`、`cc_addresses`、`bcc_addresses`（均为 `TEXT NOT NULL DEFAULT '[]'`，JSON 编码的 `MailAddress[]`），为 `drafts` 增加 `template_recipients`（`TEXT NOT NULL DEFAULT '{}'`，JSON 编码的 `DraftTemplateRecipients`，记录当前套用模板实际新写入各栏的小写邮箱地址，用于切换/清除模板时精准替换模板带入的地址，以及在未改动新草稿中区分模板预设收件人与用户手动添加的收件人）。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 重新尝试被旧版本判定为过大的 IMAP 正文

`0079_retry_oversize_bodies.sql` 只重置 `accounts` 中 IMAP 账号下 `body_state = 'failed'` 且 `body_failure = 'tooLarge'` 的邮件：把 `body_state` 改回 `missing` 并清空 `body_failure`，让解析器在打开这些邮件时重新走 `BODYSTRUCTURE` 局部读取。它不改变表结构，也不删除或改写任何邮件行、标签、星标、已读状态或本地副本；EWS / Graph 账号的 `tooLarge` 保持不变（它们只能下载完整 MIME，仍为永久失败）。旧版应用按前向迁移规则拒绝打开更高版本数据库。

`0080_contact_aggregation_subject.sql` 为 `contact_aggregations` 添加非空布尔列 `group_by_subject`，仅接受 0 或 1，默认 0。已有规则保持原有的整发件人聚合模式；主题聚合模式按各规则独立保存。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 收信自动化规则与单封邮件规则分类覆盖

`0081_mail_rules.sql` 做纯 $O(1)$ DDL 结构变更（无历史扫描与回填），为 `messages` 增加可空列 `rule_category TEXT CHECK (rule_category IS NULL OR rule_category IN ('personal', 'notifications', 'newsletters'))`（在聚焦收件箱有效分类计算中优先级高于 `sender_rules.category_override` 与 `detected_category`），并新建三张 `STRICT` 表及对应索引：

- `mail_rules(id, name, enabled, sort_order, account_id, match_mode, conditions_json, skip_inbox, move_to_folder_id, move_to_folder_remote_name, mark_read, mark_starred, mute_notification, move_to_trash, set_category, stop_processing, hit_count, last_hit_at, created_at, updated_at)`：保存收信自动化规则；`account_id` 为 `NULL` 表示跨所有账号，非空时绑定 `accounts(id) ON DELETE CASCADE`；`move_to_folder_id` 外键引用 `folders(id) ON DELETE SET NULL`，并与远端服务器路径 `move_to_folder_remote_name` 配合支持多设备端到端加密同步后惰性解析远端目录；`hit_count` 与 `last_hit_at` 仅统计本机命中情况，不参与同步。
- `mail_rule_tags(rule_id, tag_id)`（`WITHOUT ROWID`）：规则与本地标签多对多关联表，随规则或标签删除自动级联清理；端到端同步合并同名重复标签时同步迁移关联。
- `mail_rule_applied(account_id, mailbox_source_id, archive_key, applied_at)`（`WITHOUT ROWID`）：记录已由增量到达钩子评估过的收件箱邮件幂等键（同 `message_archives` / `message_tags`），避免同一封新邮件在重同步、文件夹重拉或用户手动移回收件箱时重复触发自动规则。

迁移不改动已有邮件行与表数据；旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 列表预览解码代数标记

`0082_preview_version.sql` 做纯 $O(1)$ DDL 结构变更（无历史扫描与回填），为 `messages` 增加 `preview_version INTEGER NOT NULL DEFAULT 0`。新写入或重抓成功的预览（`preview_commit`、`body_commit` 及带正文的新建/更新行）写入 `1`；升级前既有 IMAP 邮件保持 `0`，仅在列表分页、验证码来源读取或预览队列命中 `body_state != 'ready'` 且疑似未解码原始 Base64 的旧缓存时触发一次惰性隐藏与重抓自愈，随后升至 `1` 不再重复请求（同时避免误伤 Microsoft Graph / EWS 或显式 `7bit` 含字面 Base64 的正文）。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 对话归组 v2、本机已发送回显与回复脱离草稿元数据

`0083_conversation_threading_v2.sql` 不对 `messages` 做任何 DDL 或 DML 扫描，新增：

- `outbox` 三列 `conversation_id TEXT`、`in_reply_to TEXT`、`references_header TEXT` 及部分索引 `outbox_by_conversation(account_id, conversation_id) WHERE conversation_id IS NOT NULL AND state = 'accepted' AND server_copy_message_id IS NULL AND deleted_locally_at IS NULL`（迁移瞬间新增列全为 `NULL`，索引构建不写入任何条目），用于未对账的本机已发送副本即时加入会话与策略切换时重算归组。
- `drafts` 四列 `source_subject TEXT`、`reply_in_reply_to TEXT`、`reply_references TEXT`、`thread_detached INTEGER NOT NULL DEFAULT 0 CHECK (thread_detached IN (0, 1))`，保存回复原主题、原始线索头备份与脱离原对话标记，支持修改回复主题后在「保持原对话 / 作为新对话」之间无损来回切换。
- 单例表 `threading_state(id, generation, rule_version, policy, rebuild_done, cursor_account_id, cursor_received_at, cursor_id)`（初始行 `(1, 2, 2, 'keep', 0, '', '', '')`），记录当前会话规则代数、主题变更归组策略（`keep` / `split`）与可断点续传的后台分批重算游标；启动 `StartupReady` 后由持久化后台工作协程在 `messages_pending_rethread` 与 `messages_by_account` 上增量推进并在完成后广播 `MailStateChanged`。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 单账号检查新邮件频率覆盖

`0084_sync_interval.sql` 做纯 $O(1)$ DDL 结构变更（无历史扫描与回填），为 `accounts` 增加可空列 `sync_interval TEXT CHECK (sync_interval IS NULL OR sync_interval IN ('seconds30', 'minute1', 'minutes3', 'minutes5', 'minutes15', 'manual'))`。`NULL` 表示跟随全局设置 `mail.syncInterval`（默认 `minute1`），单独设置后随账号资料写入并参与端到端加密同步（旧设备记录缺省按 `NULL` 兼容）。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 批量发送子域分类的后台重算

`0085_category_backfill.sql` 新建单行 `STRICT` 状态表 `category_backfill_state(id, version, done, cursor)` 并写入初始行，不改动 `messages`，也不做阻塞启动的回填。收件分类规则新增「批量发送子域」判定（只匹配注册域之前的标签，如 `message.example.com`、`notify.example.com`、`news.example.com`；`.com.cn` / `.co.uk` 等多段后缀按启发式取 eTLD+1）后，`StartupReady` 后的后台任务用 `messages` 已保存的发件地址与 `in_reply_to`（去空白后非空视为回信，保持与实时入库一致的回信保护语义）按当前发件人规则（本地部分与批量发送子域）分批重算，经 `cursor` 断点续跑、完成后把 `done` 置 1；已提交批次实际改写行数大于 0 时，在完成、间隔达到节流窗口或后续批次异常退出前发射 `MailStateChanged`（`source = user`、`kind = senderRule`）让列表、汇总行与角标刷新。重算只在行仍为 `personal` 且新规则判定为 `notifications` / `newsletters` 时升级，从不降级既有分类，也不覆盖用户手动分类与邮件规则，也不重算主题与信头特征（它们到达时已判定，且 `List-Id`、`Precedence`、`Auto-Submitted` 等从未持久化）。`version` 列与 `storage::category_backfill::VERSION` 对应：以后调整子域词表或显示名解码只需在 Rust 中递增该常量，启动时的 `ensure_category_backfill_version` 会把状态重置为 `done = 0`、`cursor = ''`，无需新增 SQL 迁移，也不扫描 `messages`。`VERSION = 2` 起，同一趟任务还会解码 `from_name` 与 `to_addresses` / `cc_addresses` / `reply_to_addresses` 里紧贴明文的 RFC 2047 编码字并刷新该邮件的搜索索引；首批事务同时把 `contact_aggregations` 中以未解码名称保存的规则换成解码后的名称，解码后的名称已有规则时保留已有的一条。含待修名称的批次超过 10 ms 会提前结束，下一批从游标继续。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 回复 / 转发独立默认签名

`0086_signature_reply_defaults.sql` 做纯 $O(1)$ DDL 结构变更（不改动 `messages` 或既有签名表），新建三张 `STRICT` 表及对应 `signature_id` 索引：

- `signature_reply_default(id, mode, signature_id)`：单行表（`id = 1`），记录全局回复 / 转发默认签名覆盖（`none` / `specific`，缺行表示 `followNew` 跟随全局新邮件默认）。
- `account_reply_signatures(account_id, mode, signature_id)`：按账号记录回复 / 转发默认签名覆盖（`followGlobal` / `sameAsNew` / `none` / `specific`，缺行表示 `auto`：该账号覆写了新邮件签名时沿用其新邮件签名，否则跟随全局回复默认）。
- `identity_reply_signatures(identity_id, mode, signature_id)`：按发件别名记录回复 / 转发默认签名覆盖（`followAccount` / `sameAsNew` / `none` / `specific`，缺行表示 `auto`：该别名覆写了新邮件签名时沿用其新邮件签名，否则跟随账号回复默认）。

三张表均通过独立外键 `ON DELETE CASCADE` 引用 `signatures(id)`（以及账号 / 别名主键），删除某份仅用于回复的签名时只级联清理回复默认行，不影响账号或别名的新邮件签名绑定。端到端加密同步以独立记录类型 `signature_reply_binding`（`compose_assets` 分类）同步，旧版本客户端安全跳过未知记录类型。旧版应用按前向迁移规则拒绝打开更高版本数据库。

`0087_account_custom_icon.sql` 做纯 $O(1)$ DDL 结构变更（无历史扫描与回填），为 `accounts` 增加四个可空列 `custom_icon TEXT`、`icon_blob_hash TEXT`、`icon_blob_mime TEXT`、`icon_blob_size INTEGER`。`custom_icon` 为 `NULL` 时沿用原有的服务商图标 / 首字母规则；为 `preset:<id>` 时展示内置精选矢量图标；为 `emoji:<value>` 时展示表情图标；为 `blob` 时引用 `BlobStore` 中经后端归一化（光栅图裁切缩放至 `128×128` PNG 并去除 EXIF，SVG 经 `valid_svg` 校验）的用户上传图片，替换或清除时旧 `icon_blob_hash` 进入 `blob_retirements` 延迟回收，`BlobStore` 启动恢复与 GC 均保护当前引用的 `accounts.icon_blob_hash`。自定义图标随账号记录参与端到端加密同步及 `.mailxbak` 备份（自定义图片复用现有 blob / inline_blob 通道，旧设备记录缺省按 `NULL` 兼容）。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 统一提醒追踪与发件关注回复

`0088_unified_reminders_and_watch_reply.sql` 做纯 $O(1)$ 结构变更（不扫描 `messages` 等大表）：

- 为 `message_snoozes` 新增可空列 `notified_at TEXT`，用于记录到期系统提醒已投递的时刻，避免离线/关机后重启漏提醒或重复弹窗；同时将升级前已到期唤醒的历史行一次性标为 `notified_at = awakened_at`，并建立部分索引 `message_snoozes_pending_reminder` 加速待处理提醒查询。
- 新建 STRICT 表 `message_reply_watches(account_id, mailbox_source_id, archive_key, watched_at, due_at, overdue_at, notified_at, reminder_dismissed)` 及两个部分索引 `message_reply_watches_due`、`message_reply_watches_overdue`，按 `(account_id, mailbox_source_id, archive_key)` 跟踪发件的「关注回复」截止时间、超期状态、已通知时刻与确认状态；当收到对方回复、用户发送跟进回复、手动结束关注或归档/删除邮件时清理对应行。绑定键沿用 `message_archives` / `message_snoozes` 规则，`reconcile_sent_copies` 核对服务商重写 `Message-ID` 或将本机发件副本合并为服务器已发送副本时自动迁移关联键。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 邮件暂放（仅本机）

`0089_message_set_aside.sql` 做纯 $O(1)$ DDL 结构变更（不扫描或改动 `messages` 等大表），新建 STRICT 表 `message_set_aside(account_id, mailbox_source_id, archive_key, set_aside_at)`（主键 `(account_id, mailbox_source_id, archive_key)`，外键 `account_id REFERENCES accounts(id) ON DELETE CASCADE`）与索引 `message_set_aside_ordered(account_id, mailbox_source_id, set_aside_at DESC)`。键与 `message_archives` / `message_snoozes` 对齐，跨 `UIDVALIDITY` 重置保留，与本机归档和活跃延后互斥（互相切换时自动清理旧状态并在撤销时对称恢复）；不修改服务器文件夹或 `\Seen` 状态。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 自定义邮件分类与单封分类覆盖

`0090_custom_mail_categories.sql` 做纯 $O(1)$ 结构变更与轻量配置表转换（完全不触碰或扫描 `messages` 大表）：
- 新建 STRICT 表 `mail_categories(id, is_builtin, name, icon, color, sort_order, enabled, fold_in_focused, mute_notifications, auto_rule_json, created_at, updated_at)` 与顺序索引 `mail_categories_order`，并预置三个系统内置分类行（`personal`、`notifications`、`newsletters`），通过 `CHECK` 保障 `personal` 始终启用、不折叠且不静音。
- 新建 STRICT `WITHOUT ROWID` 表 `message_category_overrides(account_id, mailbox_source_id, archive_key, category_id, updated_at)` 与 `message_assigned_categories(account_id, mailbox_source_id, archive_key, source, category_id, updated_at)`（`source IN ('rule', 'auto')`），主键键结构与 `message_tags` / `message_set_aside` 一致（跨 `UIDVALIDITY` 重置与文件夹移动保留），外键 `category_id REFERENCES mail_categories(id) ON DELETE CASCADE` 保证删除自定义分类时自动清理覆盖与自动归类记录且绝不删除邮件。
- 原地重建轻量配置表 `sender_rules` 与 `mail_rules`（连同 `mail_rule_tags` 一并无损迁移并重建全部索引），将 `category_override` 与 `set_category` 的旧三枚举 `CHECK` 放宽为任意 1–64 字符非空分类 ID，使发件人规则与收信规则可直接指向自定义分类。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 存储查询与启动恢复性能索引

`0091_storage_performance_indexes.sql` 做纯 $O(1)$ 结构变更（严格不触碰或扫描 `messages`、`message_bodies`、`message_parts`、`search_docs`、`search_fts`、`ews_items` 等大表）：

- 在小表 `drafts` 上建立部分索引 `drafts_by_source_email` 与 `drafts_by_account_source_email`，避免删除邮件时 `ON DELETE SET NULL` 全表扫描草稿；在 `outbox` 上建立 `outbox_unreconciled_sent` 并放宽 `outbox_by_conversation` 覆盖范围；在 `folder_sync_cursors` 上建立 `folder_sync_cursors_active_history` 并新增可空列 `sent_identity_policy_done`；在 `blob_retirements` 上建立 `blob_retirements_by_time` 加速批量清理。
- 新建 STRICT `WITHOUT ROWID` 表 `body_inflight(message_id)` 与单行状态表 `storage_perf_state(id, legacy_fetching_swept)`，使正常启动的正文恢复仅处理在途行（$O(1)$），升级后遗留的 `'fetching'` 行扫描与 `BlobStore` 全量孤儿清理由 `StartupReady` 后的统一后台维护任务异步完成。
- 新建 STRICT `WITHOUT ROWID` 倒排引用表 `message_thread_refs(account_id, ref_message_id, message_id)`（附按 `message_id` 索引），并为 `threading_state` 新增 `refs_version`、`refs_backfill_done`、`refs_cursor_id` 列；新写入与头刷新实时维护引用关系，历史行由后台分批任务按主键游标补齐，完成后消除对话串接对 `references_header` 的全账号扫描。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 自动发件人聚合豁免标记

`0092_contact_aggregation_exemptions.sql` 做纯 $O(1)$ 结构变更（不触碰或扫描 `messages` 等大表），为配置表 `contact_aggregations` 新增列 `exempt INTEGER NOT NULL DEFAULT 0 CHECK (exempt IN (0, 1))`。已有手动聚合规则默认为 `0`；开启全局「自动聚合同一联系人的邮件」后，用户右键取消聚合的联系人以 `exempt = 1` 记录豁免状态，使这些联系人保持展开显示且可单步撤销或随时恢复。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 单账号离线缓存时间范围覆盖

`0093_account_offline_window.sql` 做纯 $O(1)$ DDL 结构变更（不触碰或扫描 `messages` 等大表），为 `accounts` 表增加可空列 `offline_window TEXT CHECK (offline_window IS NULL OR offline_window IN ('off', 'days7', 'days30', 'days90', 'year1', 'all'))`。`NULL` 表示跟随全局设置 `mail.offlineWindow`（默认 `off`），单独设置后按账号独立解析后台离线正文下载范围与温热预取资格，并在 E2EE 端到端加密同步中由默认关闭的 `E2eeSyncCategories.offlineCache` 开关控制（经独立记录 `pref_offline` 与 `account_offline` 传输）。旧版应用按前向迁移规则拒绝打开更高版本数据库。

### 0094 邮件识别、操作核验和原文恢复

以下变更由 `0094_mail_identity_and_content.sql` 在同一事务内完成。

#### 标记操作和位置版本

为 `flag_changes` 增加 `operation_version`，新建按邮件主键关联的 `message_versions`，记录位置和内容版本。未变化的历史邮件没有版本行，读取时两个版本都为零。直接给 SQLite 的 STRICT `messages` 加列，即便默认值是常量，也会触发逐行检查。此处只建立空表，邮件删除时外键级联清理。写事务通过单行表 `flag_operation_clock` 递增操作版本。迁移时只为旧的待写回项按操作时间、`message_id`、`flag` 排序编号，时钟从最后一个编号继续。未重试项使用 `updated_at`。旧客户端在失败重试时也会更新此字段，因此重试项采用保留下来的 `created_at`。若同一项在重试前已被改过多次，旧库无法还原最后一次人工操作的确切时间。旧任务晚领取或进入移动核验都不会抢占新操作的版本。位置、来源或绑定状态变化时，触发器递增原记录的位置版本，避免旧请求在同一记录移回原处后被接受。

版本只在本地数据库内比较。旧版程序拒绝打开升级后的库。需要回退时先停机并单独保留升级后新增的内容，再恢复升级前的完整数据库、原文和配套密钥。

#### 移动回执与批次结果

扩展 `message_moves` 的执行方式、步骤、尝试标识、位置版本及逐项回执。升级只遍历现存移动队列，旧任务的位置版本初始为零，保留原到期时间和目标边界。已领取且没有回执的旧任务标为 `unknown`，先核验，禁止盲目重发。`message_move_batches` 只按仍在队列中的项目建立摘要，约束各状态数量之和等于实际入队数。退出执行队列时在同一事务内更新摘要和结果版本。

`message_move_resolutions` 保存待核验与未解决的原件、历史坐标、回执和证据版本。目录编号仅为历史信息。核验行插入时触发器撤下同一批次的执行行，并将原邮件解除绑定。核验行的非空主键直接决定隔离状态。`folders.move_retention` 为内部保留目录标记，每个账号来源至多一个。旧邮件默认不隔离，升级不扫描历史邮件。旧版程序无法打开升级后的库，回退需恢复完整快照并单独保护新增数据。

#### 核验原件另存回执

新建独立的请求回执表和来源索引，不回填旧数据。原件结案、摘要清理或目标删除均保留已完成的请求标识，避免断线重试重复创建本地副本。移除账号或切换收信来源时清理对应回执，已经提交的本地副本仍归本地邮箱。回退时需单独保存升级后新增的本地邮件及其原文。

#### 移动复核

在核验表登记源位置、回执目标及目标游标是否已出现，增加按账号来源读取待复核项、按目标查找证据与回收已结束摘要的索引。升级不读取原文。

用批次、原件 ID 的复合索引替换执行队列的单列批次索引。只为当前队列建索引，批次明细从执行和核验两边按原件 ID 顺序合并。后台每次最多清理 16 个已结束且无需提醒的批次，每个来源保留最近 100 个。

#### 服务商身份和内容复核

按位置保存可选服务商编号和冲突标记。新建 `message_content_pending`，项目变化在同一事务写入待复核记录、推进 `message_versions`、撤下旧部件和搜索正文。再次变化时即使仍待复核也要推进版本。完整正文提交后删除待复核记录，保留版本，旧请求仍会失效。两个新表都从空表开始，原文文件和已有引用不变。

为进入核验的 Exchange 邮件保存当时的项目、版本与后续映射变动。核验记录结束时级联清理。在途任务表增加重建标记。升级只从移动队列、在途任务定位可能中断重建的固定原文，其余早期版本遗留任务由后台扫描续办。恢复读取前检查原文引用、实际文件和内容有效性。

补齐解除隔离、同一目录重号消失及最后一条编号记录离开时的跨标签游标失效。按受影响的对象或同来源信头判断，不重算整库。升级登记一次后台整理修复，按原记录核对旧绑定，保留已有编号侧决定。后台按批次提交游标，存储暂不可用时释放锁后最多退避重试三次。失败只记录错误码和是否重试。连续失败时保留游标，下次启动续跑，其他维护仍可执行。

编号在同一目录中重复时，按记录产生的整理和解除决定留在原记录。后台按旧键继续核对既有绑定，消除歧义不把记录决定扩散到其他位置。

Graph 和 EWS 普通同步与历史回填在映射事务内比较可用的主题、信头、预览摘要、大小和附件状态。缺字段不抹掉既有证据，冲突只使对应旧原文待复核。首次遇到旧记录时按已有元数据比较，不扫描或批量重下历史邮件。

保存后删除在原队列事务内登记位置、内容、账号版本与指定副本。领取前跨账号核对同批尚未完成的原件和副本，任一项失效时将整批剩余任务标为不可执行。写回前在服务锁外复验对应副本摘要，再在锁内核对批次、版本与副本归属。已发送命令按原件身份和回执结算，原任务终结时移除依据。旧队列没有区分普通删除与保存后删除，保留撤销和已有记录，到期按无法核实退回，需重新确认。新普通删除不需要本地副本。

目录的可选性、角色或全部邮件属性改变时，只核对该目录参与的跨标签关系。新增空目录和计数更新不再重置分页，列表不用为每页扫描目录。

对象视图、删除选择、旧整理修复与分页版本见[存储与搜索](storage-search.md)。升级前后的文件和数据库要成套恢复。

### 0095 自托管邮件备份

[0095_mail_backup.sql](../../core/src/storage/migrations/0095_mail_backup.sql) 为邮件库增加一次编号迁移。普通本地副本、离线固定、阅读缓存和旧文件夹离线开关不会变成独立备份或自动策略。附件转存库按自己的建库流程保存历史副本引用。

- **归属与原文。** 集合绑定当前来源，保留不含凭证的历史来源、独立副本、目录归属、投递版本、部件、搜索索引和轮次回执。账号移除或换源时，在同一事务内解除绑定、撤销当前位置关联并递增来源版本。已保存的备份可继续读取。登记和执行中的原文引用会阻止回收，移除临时引用或副本时重新登记退役摘要。回收按批核对所有引用并记录进度。
- **范围与调度。** 按来源、请求标识与参数摘要受理手动任务，按目录、代际与 UID 分页。冻结位置发生变化时保留工作项及完整原文引用。无法区分原始时间与同步时间的邮件保持日期未知。只对明确跳过的 POP3 收信记下缺口。自动策略保存范围、版本及暂停状态，调度按来源记录限流、失败重试、周期核对游标和轮次汇总。阅读只复用有效关联的正常副本。
- **移动与恢复。** 保存已核实的 IMAP 移动回执、原投递及版本。相同内容版本出现不同字节时保留首次原件及冲突证据。争议投递和已确认目标随原件暂持，清理后按实际保存的投递阻止旧任务回写。恢复时核对来源、原投递、内容版本及原文，避免重复副本。历史路径、相同摘要和移动记录本身都不授予原信读取或删除权限。
- **清理与回收站。** 预览按期限保留清单及逐份风险依据。恢复仅针对原批次，不会重建账号或恢复策略。回收站默认永久保留，自动删除需要有效的原件证据，账号、位置、内容或期限改变后须重新核实。新建批次按状态增量统计，按批次和原文摘要的首末引用增减存储字节。未建立汇总的旧批次沿用清单和副本计算。实际释放空间只归属于放弃最后引用的批次。

**升级与回退。** 空库和历史校验通过的上游库依次执行待应用的迁移。已完成合并版 0094 的库只需执行 0095。旧开发库使用了不同的 0094 和后续编号，无法直接升级。请保留原程序、数据库、邮件原文、配置和配套密钥，使用原版本读取整套实例。不要改写迁移记录、校验和或版本号。

## 4. 版本与执行规则

### 4.1 沿用 v1 记录格式

继续使用当前两处记录：

```sql
PRAGMA user_version;
SELECT version, checksum FROM schema_migrations ORDER BY version;
```

`schema_migrations(version, checksum)` 是已执行历史，`user_version` 是末个已提交版本；两者必须一致。描述保存在静态清单中，不为增加历史记录的时间、描述或耗时字段另建无业务必要的迁移。

现有 `schema.sql` 原字节迁入 `0001_account_configuration.sql`，包括空白和换行。保留原 checksum 算法，不重新格式化、正规化或重写初始 SQL。v1 SQL 已包含创建 `schema_migrations` 的语句，执行器不能提前创建同名表。

数据库版本与应用发布版本、账号 `revision`、凭证 `generation` 分别管理。一次程序发布可以没有数据库迁移。

### 4.2 打开数据库

1. 校验内置迁移清单，取得 user-data-dir 的现有独占锁，再打开数据库。
2. 启用连接级外键与 busy timeout，读取 `user_version` 和可用的迁移历史。
3. 版本为 0 且不存在用户定义的 schema 对象时，认定为空库；非空无版本数据库拒绝打开，不自动接管或重建。
4. 已有库的历史必须完整匹配内置清单的前缀。版本和 checksum 逐项相同，末项等于 `user_version`。更高版本、未知版本、缺项、缺表、校验不符或两处版本不一致，均返回 `storageIncompatible`。
5. 完整历史通过检查后，设置 WAL；若有待执行迁移则在 `synchronous=FULL` 下按清单顺序执行完毕，随后切换为稳态默认 `synchronous=NORMAL`（不可逆外部副作用屏障经 RAII 守卫临时提升至 `FULL`）。所有已应用项先校验完，再开始新迁移。
6. 存储准备成功后，继续已有 `AccountService::open` 的凭证 journal 恢复；全部必要准备成功才返回服务。

自 0094 起，正常打开与只读候选库检查还会核对邮件身份相关的关键列、指定索引、视图、触发器和标记操作时钟。迁移事务在提交前检查本批新建的必需结构，失败时回滚。检查只读取结构和单行时钟，不扫描邮件。

checksum 证明迁移文件与已记录历史一致，不代表已经检测出所有人为改表或数据库损坏。完整结构审计和健康检查不在本轮内。

### 4.3 整批原子迁移与性能红线

同一次启动待执行的全部迁移（`applied + 1 ..= latest`）共用一个外层 `BEGIN IMMEDIATE` 事务：在事务内依次对每一步执行 SQL → 写入该版本及 checksum → 更新 `user_version`，全部完成后一次性 `COMMIT`；随后无论成功还是失败，均在 autocommit 状态下将 `synchronous` 恢复为稳态 `NORMAL`。空库初始化同样在单事务内完成。

任一步失败或进程中途被强关，SQLite 会将整批未提交迁移的 DDL、DML、`schema_migrations` 行与 `user_version` 一并原子回滚到升级前的版本（不留中间态，也不在启动期做全库文件物理拷贝），避免旧版应用因版本号前进而报 `storageIncompatible`。

对已有库（`applied > 0`）执行跨版本升级时，在开启迁移事务前即实时写入脱敏诊断事件 `migration_started`（含 `from_version`、`to_version`），提交后写入 `migration_finished`（含 `elapsed_ms`）；任意步骤失败（含空库 `from_version = 0` 初始化失败）或批次提交失败则写入 `migration_failed`（含 `failed_version`、`elapsed_ms`），确保强关或失败均可从诊断日志定位版本区间。

**性能与架构红线**：阻塞启动的编号 SQL 迁移原则上只做 $O(1)$ 结构变更（建表、建索引、`ALTER TABLE ADD COLUMN ... DEFAULT ...`）和轻量配置表转换，禁止对 `messages`、`message_bodies`、`message_parts`、`search_docs`、`pop3_uidl_state` 等大表编写无索引关联扫描或耗时回填；历史邮件派生状态优先由 `StartupReady` 后的后台分批任务（如 `spawn_search_backfill`、`spawn_rethread_backfill`）或读取时按需惰性回填。`core/src/storage/migrations.rs` 单测自动对所有大表 DML 运行 `EXPLAIN QUERY PLAN` 巡检并跑 2.5 万封合成邮件升级基准测试。

迁移 SQL 只负责该版本的结构或数据变更，不得自行 `BEGIN` / `COMMIT` / `ROLLBACK`，不得自行改写迁移历史和 `user_version`，也不得关闭外键、执行不能纳入该事务的 `VACUUM` 等操作。v1 创建历史表是兼容现有数据库的明确特例。迁移不读写 SecretStore、不访问网络；未来涉及秘密格式变化时另行设计跨存储协议。

发布后只追加迁移，不修改旧 SQL（极端性能缺陷的语义等价重写须在 `verify_history` 保留已发布版本的原始校验和，如 `0076` 对 `v0.9.7` 原始校验和的兼容）。后续若改变持久化 journal 的结构，还必须兼容或迁移旧 journal 内容，不能只改业务表后让启动恢复无法读取已有意图。

### 4.4 非 SQL 的启动外迁

有的数据变更无法在一段 SQL 里完成，因为它要把字节写进迁移事务之外的文件（内容寻址 blob 存储：临时文件、同步、原子重命名）。v14 起 `Storage::open` 在迁移之后、启动恢复和任何 worker 之前运行一个外迁步骤（`Storage::migrate_outbox_snapshots`），把 `outbox.mime` 里的旧快照写成 blob，再在短事务里写入哈希与大小并清空该列。

规则：

- 外迁是**幂等**的：字节先落盘并同步，之后才更新行；崩溃时这一行要么仍是旧行，要么已经是新行，下次启动继续，不会重复写或丢失。已经迁移过的行不再选中。
- 外迁不清空、不改写迁移历史与 `user_version`，也不替迁移做结构变更；结构仍由编号 SQL 负责。
- 外迁失败使启动进入 `Failed`（可重试），不开放业务；不会带着半迁移的数据继续发送。
- 外迁必须排在启动 GC 之前：GC 把新写入的哈希当作存活引用，顺序颠倒会删掉刚外迁的 blob。
- 新增这类步骤时，在本文档记录它的顺序、幂等依据与失败表现，并同步 `core/src/storage/mod.rs` 的 `open` 顺序。

## 5. 桌面启动与服务所有权

Tauri 宿主在启动装配时立即建立 `Initializing` 状态并主动启动准备任务；无需前端请求来触发。应用窗口可以先显示启动页，账号界面保持未挂载。只在应用 `setup` 中派发任务后立即返回，不足以保证业务未提前进入，因此必须实现明确的状态控制。

```mermaid
flowchart TD
    A[宿主启动：Initializing] --> B[后台取得目录锁并打开数据库]
    B --> C[校验历史并执行待应用迁移]
    C --> D[恢复必要的凭证 journal]
    D --> E[发布完整服务：Ready]
    E --> F[挂载账号界面并允许业务调用]
    B -->|失败| G[Failed：显示启动错误]
    C -->|失败| G
    D -->|失败| G
    G -->|允许且用户重试| A
```

`AccountService::open` 和所有 SQLite / 凭据库操作在阻塞工作线程运行。状态查询使用短时状态锁，不等待初始化持有的长时间锁；只有完整服务可用时才原子发布 `Ready` 与服务引用。业务执行继续串行访问同一个服务。

`Ready` 表示本地核心完成必要准备，不表示邮箱联网、密码有效或系统凭据库以后永远可用。已有 journal 中不影响配置可用性的旧凭证延迟清理失败，继续采用当前非阻断语义；不增加“启动时读取全部密码”的全面凭据探测。必要 journal 恢复遇到凭据库不可用时进入 `Failed`，解锁后可以重试。

### 状态转换与重试

| 状态 | 服务与调用规则 | 允许的后续变化 |
| --- | --- | --- |
| `Initializing` | 不暴露半初始化服务，业务 IPC 立即拒绝 | `Ready` 或 `Failed` |
| `Ready` | 唯一服务持有目录锁；业务可调用 | 本轮运行期间不重新初始化 |
| `Failed` | 本次临时连接与目录锁在工作结束后释放，保存脱敏错误 | 允许的手动重试转为 `Initializing` |

同一进程最多一个初始化任务。状态切换和任务派发由宿主协调；重复重试请求在 `Initializing` 时返回当前状态，在 `Ready` 时也只返回状态，不再打开数据库。任务执行完成或确认失败前，不允许启动下一次尝试；后台任务 panic / JoinError 也必须转为 `Failed`，不能永远显示加载。

普通账号命令不再懒初始化，不排队等待启动完成后悄悄执行。退出时不派发新重试；服务与目录锁遵循进程生命周期释放，不靠删除锁文件解除占用。

## 6. 启动 IPC 与前端边界

以下接口已使用现有 `ApiResult<T>` 封装并注册到 Tauri；`StartupStatus` 与错误类型由 core 生成 TypeScript 契约，状态转换和服务所有权仍由 desktop 管理。

| MailxClient 方法 | Tauri 命令 | 行为 |
| --- | --- | --- |
| `getStartupStatus()` | `app_get_startup_status`，无参数 | 返回当前快照，不触发初始化 |
| `retryStartup()` | `app_retry_startup`，无参数 | 按状态允许启动一次重试，立即返回当前快照，不等待迁移完成 |

快照采用互斥类型，`revision` 在当前宿主进程内每次状态转换（含已有库跨版本迁移步进）单调递增：

```ts
type StartupMigrationStatus = {
  fromVersion: number;
  toVersion: number;
  currentVersion: number;
};

type StartupStatus =
  | { state: "initializing"; revision: number; migration?: StartupMigrationStatus }
  | { state: "ready"; revision: number }
  | { state: "failed"; revision: number; error: AppError; canRetry: boolean };
```

`Failed` 是成功取得的启动状态，不是状态查询本身通信失败。`canRetry` 由宿主决定：读写暂不可用、目录被占用、凭据库暂不可用等错误允许用户处理原因后重试；历史或版本不兼容不提供原地重试，也不提供跳过迁移按钮。即使客户端直接调用重试命令，`canRetry=false` 时也只返回原状态，不派发任务。任务异常按固定 `internal` 错误处理，可手动重试；没有自动循环重试。

两个启动命令只允许本地可信 main 窗口，沿用 URL / capability / 参数解析检查。业务准入放在共用宿主执行入口，账号和邮件业务命令在 `Initializing` / `Failed` 时返回 `coreNotReady`；前端通过状态接口获取原因。各业务命令仍按主窗口 / 写信窗口能力分别授权，来源校验在准入检查前执行。客户端不能自报 Ready、选择目录或访问迁移表及 SQL。

前端启动边界先查询快照，只在 `Initializing` 时以约 500 ms 间隔继续查询，同时最多一个状态请求在途；达到 `Ready` 或 `Failed` 后停止。重试命令返回 `Initializing` 后恢复轮询；如果重试响应丢失，先重新查询快照，不盲目再次派发重试。查询传输失败显示通信错误并提供再次查询，不误报迁移失败或就绪。旧响应按 `revision` 丢弃；组件卸载使在途响应失效。WebView 刷新重新读快照，不能重新触发建库。本轮不增加依赖一次性事件的通知机制。

`Ready` 前不挂载账号页面、不执行账号列表 effect；常规启动（及升级前 3 秒内）仅展示呼吸 Logo，不显示假进度；仅当已有库跨版本升级持续超过 3 秒时，Logo 下方才渐显步骤计数（如 `2/3`）与“请勿关闭窗口”提示。失败页展示固定脱敏原因、按 `canRetry` 显示重试操作，用户也可关闭窗口退出。界面不展示 SQL、原始错误堆栈、绝对路径、凭证或账号内容。普通浏览器的开发模式使用合成 mock，生产构建提示需要桌面应用；两者均不打开桌面数据库或访问真实凭据。

当前同步、正文与预览下载、发送队列和本地 MCP 已接入宿主生命周期，均在本地核心准备完成后启动；数据库准备失败时不启动邮件任务或 MCP 服务。后续新增后台任务沿用同一准入条件。

## 7. 实施顺序与基本验收

实施顺序：先迁移模块及 v1 兼容，再宿主主动初始化和业务准入，随后接入生成的启动 DTO / IPC 与前端启动边界，最后同步实际行为文档。当前账号读写语义保持不变。

| 基本验收 | 要证明的结果 |
| --- | --- |
| 新目录启动 | 自动按生产清单建库，核心就绪后才开放业务页面 |
| 已有 v1 启动 | 使用保留的 v1 样本及合成账号，原 checksum、账号 ID、配置、凭证引用和待恢复 journal 保持兼容 |
| 多步与重复启动 | 测试清单验证按序执行与重开不重复；生产清单只因实际结构变更追加版本 |
| 整批升级原子性 | 一例中途失败证明待执行整批迁移的 SQL、历史行和 `user_version` 一并回滚至升级前版本，且 `synchronous` 恢复为 `NORMAL` |
| 慢迁移门禁 | 所有生产迁移对大表的 DML 通过 `EXPLAIN QUERY PLAN` 巡检（拒绝退化的 `v0.9.7` 关联查询样本），且 2.5 万封合成邮件跨版本升级在预算内完成 |
| 迁移诊断与提示 | 已有库升级实时记录 `migration_started` / `migration_finished`（失败记 `migration_failed`），前端超过 3 秒才展示升级提示 |
| 历史拒绝 | 现有 checksum / 更高版本保护继续通过，并检查历史缺项或两处版本不一致时不会继续迁移 |
| 启动准入 | 可控的慢初始化和失败状态下，账号组件未挂载，直接业务 IPC 也不能调用服务；成功后才可用 |
| 重试与刷新 | 并发点击只有一个任务；状态查询保持响应，异常可进入 Failed，WebView 刷新不重复初始化 |

上述是迁移执行器及启动边界的最小正确性验证，不是完整的历史升级、平台或灾难恢复矩阵。测试使用独立临时目录和合成数据；已有真实用户数据库不作为测试输入。实际实现完成前不标记这些验收已通过。

## 8. 后续扩展

一致性备份与恢复、版本发布升级矩阵、数据库损坏诊断、长迁移进度及大数据量性能另行设计。不得把本轮逐步事务成功表述为“已具备完整升级保障”。相关长期要求仍见[存储与搜索](storage-search.md#6-迁移与恢复)；凭证恢复遵循[账号配置的一致性协议](account-configuration.md#4-sqlite-与凭据库的一致性)。
