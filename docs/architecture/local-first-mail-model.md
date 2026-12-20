# 本地优先邮件数据模型演进

状态：**Implemented（Phase 0–4）**。本页定义 MailX 从“以 IMAP 镜像为中心”演进为“本地优先、协议无关”的核心邮件数据模型设计，服务于离线所有权管理、本机文件夹与 `.eml` / `.mbox` 导入导出，以及其后接入的 POP3 收信。读路径去游标耦合、所有权与 `folder_seq`、本机容器、导入导出与 POP3 均已按本设计落地；第 3–5 节保留设计时的约束与真值表，个别条目实现时采用了更保守的取舍，已在相应位置注明。当前已有表结构与迁移历史见[存储、搜索与备份](storage-search.md)和[数据库迁移与启动](database-migrations.md)。

## 1. 背景与现状约束

MailX 现有邮件存储已实现多账号同步、按需正文缓存（`BlobStore` 内容寻址）、全文搜索、会话聚合、本地归档、标记写回、删除撤销与文件夹移动，但底层隐含了多项 IMAP 镜像假设：

- **读路径强绑定同步游标**：列表、会话、概览、正文、归档、移动中视图与已发送对账查询普遍执行 `INNER JOIN folder_sync_cursors ON folder_id AND uid_validity`（`core/src/storage/messages.rs`、`core/src/storage/bodies.rs`、`core/src/storage/deletions.rs`、`core/src/storage/archives.rs`、`core/src/storage/messages/sent_copies.rs`；注：`search_index.rs` 本身不 JOIN 游标），导致没有同步游标的本机邮件无法进入统一管线。
- **历史完整性假设所有可同步文件夹都有游标、且每个账号都有 Inbox**：
  - `core/src/storage/messages.rs` 中的 `possibly_incomplete` 与 `email_coverage` 将“缺少 `folder_sync_cursors` 行 / 窗口截断 / 回填未完成”判定为不完整；
  - `core/src/storage/messages/overview.rs` 中的 `overview_history_complete` 额外要求全库每个账号都必须拥有 `role = 'inbox'` 文件夹。若直接引入无游标账号或无 Inbox 的本机容器，会触发全局误报。
- **远端存在性与本地生命周期混用**：`messages.remote_state`（`present` / `deleted` / `stale`）同时表达“服务器仍存在”与“本地仍可见”。对 IMAP/EWS 镜像模式成立，但与 POP3（拉取后服务器删除）及本地导入邮件冲突。
- **同步入口、文件夹刷新与代际重置无来源护栏**：`core/src/storage/messages.rs` 的 `sync_folders` 枚举账号下全部 `selectable = 1` 文件夹；`core/src/storage/folders.rs` 的 `replace_folders` 无 `origin` 过滤，会级联删除不在远端列表里的文件夹；`core/src/storage/messages.rs` 的 `ensure_generation` 会将旧代际全部标为 `stale` 并归零序号。若触及本机文件夹或 POP3 预置本地 Sent/Trash，会导致同步空转报错甚至静默清空本地数据。
- **正文存储缺少所有权与永久失败语义**：`body_state` 仅表达按需缓存是否已拉取，未区分可淘汰缓存与本地唯一真源；`core/src/storage/bodies.rs` 将所有 `failed` 视为可重试，导致超限邮件（`tooLarge`）或损坏本地副本被反复重试。
- **根表重建成本极高**：`accounts` 与 `messages` 各被十余张表通过外键引用，且 `messages` 挂有多个索引与 FTS 删除触发器；仓库历史迁移从未在 `PRAGMA foreign_keys = ON` 下重建根表。

因此，本设计明确**不推倒重建 `accounts` 或 `messages` 表**，**不引入与现有归档/撤销队列重叠的新大状态机**，也**不在本轮重构 `outbox` 的 `local-sent:` 对账机制**，而是通过**零根表重建的增量演进**完成解耦。

## 2. 核心设计原则

1. **先立类型、能力与静态检查护栏，再解耦读路径**：引入统一的 Rust `MailBackend` 枚举（`ImapSmtp | Ews | Pop3 | Local`）、`Generation(u32)` newtype 与代理代际常量 `PROXY_GENERATION = Generation(1)`（与 `core/src/storage/ews.rs` 对齐，避开真实服务器已占用的 `0`；全仓结构体字段替换按需渐进推进）以及 `BackendCapabilities`，并用可执行 CI 静态检查禁止在白名单外的全工作区 Rust 代码**及 SQL 字符串**中裸引用 `accounts.mail_backend` 或越界比较 `uid_validity`（临时业务白名单在 Phase 2 结束时强制清空）。
2. **严格区分“同步水位”与“本地铸号器”**：
   - `folder_sync_cursors` 只表达服务器同步水位（IMAP / EWS 使用；EWS 保留游标行以兼容 `ews::current()`，但停止写入其 `highest_uid` 列）；本机容器与 POP3 **不伪造**游标行。
   - 新建统一的 `folder_seq` 承担非 UID 协议（EWS、POP3）与本机文件夹的唯一本地单调铸号职责；迁移时将 `ews_folder_state` 数据迁入 `folder_seq`，**但不执行 `DROP TABLE ews_folder_state`**（保留为空的退役表），确保每次启动的 `verify_required_tables`（`core/src/storage/migrations.rs`）与历史迁移 34 完全兼容。
3. **最小正交维度**：保留 `messages.remote_state`（`present` / `deleted` / `stale`）作为唯一的本地记录存活态；收件箱本地归档继续由 `message_archives` 表达（仅适用于带 `role = 'inbox'` 的账号，本机容器不适用），撤销窗口继续由 `message_deletions` 表达，废纸篓继续由 `role = 'trash'` 文件夹表达。仅增量新增 `sync_link_state` 与 `body_retention` 两列。
4. **本机存储作为一等容器**：引入 `protocol_kind = 'local'` 的本机容器账号（参考 Thunderbird Local Folders），独立承接用户自定义本机文件夹、`.eml` / `.mbox` 导入与远程账号备份迁移；POP3 账号内仅预置 `origin = 'local'` 的 Sent / Trash 与 `origin = 'remote'` 的 Inbox。
5. **可撤销回收优于高水位猜意图**：对 `BlobStore` 孤儿回收采用“隔离区 + 退役日志”而非易误报的高水位计数拦截，保证正常大批量删账号/撤销导入与意外恢复旧库都能安全处理。

## 3. 数据模型演进与增量 Schema 草案

以下 DDL 均为**纯前向增量迁移（只加列、加表与加索引，不 `DROP` 既有已发布表、不重建 `accounts` 或 `messages`）**；实际迁移编号在各阶段实现时按 `core/src/storage/migrations.rs` 顺序分配。

### 3.1 账号协议类型、本机容器创建模型与 POP3 连接

`accounts.mail_backend` 带有 `CHECK (mail_backend IN ('imapSmtp', 'ews'))`，`mail_connections.protocol` 带有 `CHECK (protocol IN ('imap', 'smtp'))`。为避免重建根表并摆脱 SQLite 枚举锁死：

- 在 `accounts` 上增量增加 `protocol_kind TEXT`，合法性由 Rust `MailBackend` 严格校验；读路径统一通过单点解析函数 `COALESCE(protocol_kind, mail_backend)` 读取。新类型账号（`local`、`pop3`）写入旧列 `'imapSmtp'` 占位。
- **账号连接与认证类型扩展（`core/src/accounts/types.rs`）**：
  - `MailConnection`（`#[serde(untagged, deny_unknown_fields)]`）新增两个带按变体字面量 `backend` 判别标签的变体（与 `EwsBackend` 保持一致，`MailBackend` 作为领域层统一枚举，避免空对象歧义）：
    - `Local { backend: "local" }`（配幂等内部入口 `ensure_local_account()`）；
    - `Pop3 { backend: "pop3", pop3: Pop3Connection, smtp: Option<SmtpConnection> }`。
  - `AccountAuthenticationSummary` 新增 `Local`（无凭据）与 `Pop3`（POP3 + 可选 SMTP 凭据摘要）变体；`AccountConfigInput` 将 `authentication` 与 `route` 调整为 `Option`（或为 `Local` 提供独立内部创建入参），由校验层对非 `Local` 账号强制必填。
  - `same_mailbox_source`（`core/src/accounts/mod.rs`）补齐分支：`Local` 恒返回 `true`（永不触发来源切换）；`Pop3` 按规范化 `(host, port, username)` 判定来源是否一致。
  - **持久化、切换守卫与草稿连接波及点**：
    - `protocol_kind` 的实际落库在 `core/src/storage/mod.rs` 的 `commit`（`INSERT INTO accounts` / `UPDATE accounts`）及 `MailConnection` 持久化匹配分支完成（`Local` 跳过连接表写入；`Pop3` 写 `pop3_connections` + 可选 SMTP `mail_connections`）。
    - `core/src/accounts/mod.rs`（后端切换守卫、端点组合、认证摘要、连接改写）、`core/src/storage/mod.rs`、`core/src/accounts/sync_plan.rs` 中全部 `is_ews()` 判定统一替换为 `MailBackend` 比较/穷尽匹配，禁止任何 `ImapSmtp / Ews / Pop3 / Local` 之间的跨后端原地切换。
    - `core/src/accounts/draft_connection.rs` 补齐 `Local`（无收发端点）与 `Pop3`（`receive()` 返回 POP3、`submit()` 视是否配置 SMTP 返回可选端点）的穷尽匹配。
  - `RemoveAccountRequest` 与 `UpdateConnectionRequest` 新增显式确认承载字段 `confirm_authoritative_destroy: bool`（默认 `false`），`UpdateConnectionRequest` 额外提供 `local_folder_source_policy`（`'reject' | 'migrateLocalFolders' | 'destroyAll'`，默认 `'reject'`），规则明确：任何会销毁 `authoritative` 邮件的路径（含 `destroyAll` 或 `migrateLocalFolders` 后远端仍遗留未迁移的 `authoritative` 邮件）均必须同时携带 `confirm_authoritative_destroy = true`；若 `migrateLocalFolders` 完整保留了全部 `authoritative` 邮件则无需销毁确认。
- **本机容器创建与后台 Worker 全生命周期分派（`core/src/accounts/mod.rs`、`core/src/app.rs`）**：
  - `create` 在 `MailConnection::Local` 时跳过 `validate_connection`、`validate_create_secrets`，不写 `auth_profiles`、`mail_connections`、`network_routes` 与 SecretStore，经 `storage/mod.rs` 写入 `accounts`（`protocol_kind = 'local'`、`mailbox_source_id = 'local'`）并预置不可删除的本地 `Trash` 文件夹（不建 `Inbox`）。
  - **抽象统一的 `start_workers(account)` 与 `retire_workers(account)`**，在 `core/src/app.rs` 的全部 4 个生命周期入口（**应用启动 `open`、创建 `create_account`、修改连接 `update_connection`、删除 `remove_account`**）统一按 `MailBackend` 分派，并确保 `remove_account` 停止并等待全部类型 worker 退出：
    - `ImapSmtp` / `Ews` -> 启动/停止现有 `SyncManager`（IMAP/EWS 远端同步与写回 worker）；
    - `Pop3` -> 启动/停止独立的单会话串行 `Pop3SyncWorker`（绝不启动 IMAP worker）；
    - `Local` -> 启动/停止无网络、无凭据的轻量 `LocalMaintenanceWorker`（直接调用无网络本地删除执行入口 `execute_local_deletions()` 消费 5 秒撤销窗口到期的 `message_deletions` 队列与导入批次收敛，不复用依赖 `sync_plan`/`ews_plan` 的 `writeback::run_round`）。
  - **发件箱启动与唤醒按账号实际能力门控**：启动循环与创建入口的 `outbox.start` 仅在 `account.can_send()`（如 `ImapSmtp`、`Ews`，或已配置 `smtp` 的 `Pop3`）时启动；`outbox.on_accepted`（`core/src/app.rs`）对 POP3 账号不调用 `SyncManager::wake`（POP3 无服务端已发送文件夹对账）。
  - UI 发信账号选择器与同步控制按能力过滤；MCP 继续通过 `AccountScope` 按 `account_id` 独立授权或屏蔽。
- **POP3 连接与删服策略存储**：
  - 仿照 `ews_connections` 新建 `pop3_connections`；发信直接复用 `mail_connections(protocol = 'smtp')`，账号级网络路由自动继承 `network_routes`（自定义代理失败不回退直连）。
  - 信任证书字段命名与 CHECK 严格对齐 `0043_connection_security.sql` 与 `0044_ews_trusted_certificate.sql`（`trusted_certificate`，64 位小写十六进制 SHA-256，且仅 `tls <> 'none'` 允许设置）；不加密与信任证书危险选项沿用[网络与安全](network-security.md#用户自定义服务器的危险选项)仅允许用户在界面手动开启。
  - 删服策略持久化在 `pop3_connections` 中，默认最安全档位 **`keepForever` + `delete_on_server_when_deleted_locally = 0`**，任何删服策略仅由用户在账号设置界面手动开启。服务器不支持 `UIDL` 时**仍然允许**用户选择 `deleteAfterFetch` / `deleteAfterDays` 与本地删联动：账号和邮件属于用户，MailX 不代为决定，但界面必须在该策略被选中时明确提示风险（见下）。库级 CHECK 只约束事实而非选择：`deleteAfterDays` 必须带 1–3650 的天数，其他策略不得带天数；`supports_uidl` 只记录探测结果，探测永远不会改写用户已选的策略。

```sql
ALTER TABLE accounts ADD COLUMN protocol_kind TEXT
    CHECK (protocol_kind IS NULL OR length(protocol_kind) > 0);

CREATE TABLE pop3_connections (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    host TEXT NOT NULL,
    port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    tls TEXT NOT NULL CHECK (tls IN ('implicit', 'startTls', 'none')),
    username TEXT NOT NULL,
    auth_profile_id TEXT NOT NULL,
    trusted_certificate TEXT CHECK (
        trusted_certificate IS NULL OR (
            tls <> 'none'
            AND length(trusted_certificate) = 64
            AND trusted_certificate NOT GLOB '*[^0-9a-f]*'
        )
    ),
    supports_uidl INTEGER CHECK (supports_uidl IS NULL OR supports_uidl IN (0, 1)),
    supports_top INTEGER CHECK (supports_top IS NULL OR supports_top IN (0, 1)),
    leave_on_server_policy TEXT NOT NULL DEFAULT 'keepForever'
        CHECK (leave_on_server_policy IN ('keepForever', 'deleteAfterFetch', 'deleteAfterDays')),
    leave_on_server_days INTEGER CHECK (
        (leave_on_server_policy = 'deleteAfterDays' AND leave_on_server_days BETWEEN 1 AND 3650)
        OR (leave_on_server_policy <> 'deleteAfterDays' AND leave_on_server_days IS NULL)
    ),
    delete_on_server_when_deleted_locally INTEGER NOT NULL DEFAULT 0
        CHECK (delete_on_server_when_deleted_locally IN (0, 1)),
    FOREIGN KEY(account_id, auth_profile_id) REFERENCES auth_profiles(account_id, id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;
```

### 3.2 文件夹来源、命名键与统一本地铸号器

```sql
ALTER TABLE folders ADD COLUMN origin TEXT NOT NULL DEFAULT 'remote'
    CHECK (origin IN ('remote', 'local'));

CREATE TABLE folder_seq (
    folder_id TEXT PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL CHECK (generation >= 0),
    highest_uid INTEGER NOT NULL DEFAULT 0 CHECK (highest_uid BETWEEN 0 AND 4294967295)
) STRICT;
```

- **迁移收口（保留旧表、不 DROP）**：建立 `folder_seq` 时将 `ews_folder_state` 全部数据迁入（`generation = 1`）并清空 `ews_folder_state` 保留为退役空表，**不执行 `DROP TABLE ews_folder_state`**（否则会触发 `core/src/storage/migrations.rs` 中迁移 34 的 `verify_required_tables` 导致下次启动返回 `storageIncompatible`）。同步改造 `core/src/storage/ews.rs` 与 `core/src/storage/ews/tests.rs` 全部改读改写 `folder_seq`，并规定 EWS 停止更新 `folder_sync_cursors.highest_uid`（该列收口为 IMAP 专用），使 `folder_seq` 成为非 UID 文件夹唯一铸号权威。`ews_items` 的 `UNIQUE(folder_id, uid)` 继续保留作为防越界断言。
- **本机文件夹 `remote_name` 规则**：`folders.remote_name` 为 `NOT NULL` 且带 `UNIQUE(account_id, mailbox_source_id, remote_name)`。本机文件夹固定写入不透明稳定键 `'local:' || folder_id`（不作 modified UTF-7 解码、不展示给用户、不发往服务器），用户重命名只改 `folders.name`，从根源避免改名唯一键冲突；应用层同父级下禁止重名。
- **树结构完整性**：`folders.parent_id` 无外键约束，本机文件夹删除父级、重挂载必须在应用层同一事务内处理递归删除或重挂到根并防环；本机容器与 POP3 预置的 `role = 'trash'` / `role = 'sent'` 为结构性文件夹，禁止删除。
- **分配器单调不回退**：`folder_seq.highest_uid` 只增不减，即便文件夹被搬空也不归零，避免与历史 tombstone 冲突。

### 3.3 邮件正交状态列与索引补充

```sql
ALTER TABLE messages ADD COLUMN sync_link_state TEXT NOT NULL DEFAULT 'linked'
    CHECK (sync_link_state IN ('linked', 'detached', 'local_only'));

ALTER TABLE messages ADD COLUMN body_retention TEXT NOT NULL DEFAULT 'cache'
    CHECK (body_retention IN ('cache', 'pinned', 'authoritative'));

CREATE INDEX message_bodies_raw_sha256 ON message_bodies (raw_sha256);
```

- `body_retention` 优先级固定为 **`authoritative > pinned > cache`**：
  - `authoritative` 是“本地唯一副本”的事实标记，仅能由后端写入路径（POP3 `RETR`、`.eml`/`.mbox` 导入、跨账号迁移副本）设置，任何用户操作、MCP 或清理器均不得降级。
  - `pinned` 由“离线保存此文件夹”与一次性离线下载写入（`folder_preferences.keep_offline`，迁移 0074）：完整原文（`body_state = 'ready'` 且 `message_bodies.is_partial = 0`）落盘后该邮件置为 `pinned`，不参与将来的自动缓存淘汰；不覆盖 `authoritative`，二者不混用。用户显式清除某文件夹或全部离线缓存时，`pinned` 降回 `cache`、删除对应 `message_bodies` 与 `message_parts` 行、将正文状态恢复为 `missing`，并在同一事务内把原 `raw_sha256` 写入 `blob_retirements`，由现有退役回收路径释放磁盘空间。
  - `cache` 为存量 IMAP/EWS 默认值；**自动缓存淘汰器仍默认关闭**，升级后不会静默删除任何存量离线正文。淘汰器只允许淘汰 `cache`，不得淘汰 `pinned` 或 `authoritative`；启用前仍需同步更新双语用户指南。

### 3.4 导入批次与 Blob 退役日志

```sql
CREATE TABLE import_batches (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    source_kind TEXT NOT NULL CHECK (source_kind IN ('eml', 'mbox')),
    started_at TEXT NOT NULL,
    finished_at TEXT,
    total_count INTEGER NOT NULL DEFAULT 0 CHECK (total_count >= 0),
    imported_count INTEGER NOT NULL DEFAULT 0 CHECK (imported_count >= 0),
    skipped_count INTEGER NOT NULL DEFAULT 0 CHECK (skipped_count >= 0),
    failed_count INTEGER NOT NULL DEFAULT 0 CHECK (failed_count >= 0)
) STRICT;

ALTER TABLE messages ADD COLUMN import_batch_id TEXT REFERENCES import_batches(id) ON DELETE SET NULL;

CREATE TABLE blob_retirements (
    raw_sha256 TEXT NOT NULL,
    reason TEXT NOT NULL,
    retired_at TEXT NOT NULL,
    PRIMARY KEY (raw_sha256, reason, retired_at)
) WITHOUT ROWID, STRICT;
```

- 导入批次支持进度上报、断点可观测与一键“撤销本次导入”（按 `import_batch_id` 删除该批导入的全部消息，含导入后被移动或加星的邮件，界面撤销前明示受影响条数）；同账号内按 `message_bodies.raw_sha256` 索引去重，默认跳过重复邮件并汇总报告。
- `blob_retirements` 在 `recover_bodies()` 消费并清理对应孤儿 blob 后即删除已消费条目，避免退役日志无限增长；为应对“磁盘 `unlink` 已成功但 DB 删行前崩溃”的窗口，`recover_bodies()` 容忍目标 blob 文件已不存在（`NotFound`）并直接清除对应退役记录；同时在每轮 `recover_bodies()` 结束时一并清除仍命中 `referenced` 的退役记录（例如跨账号共享同一 `raw_sha256` 时删掉其中一个账号留下的记录），防止残留票据在日后异常恢复时误触发直接删除。

### 3.5 POP3 专属状态表

借鉴 Thunderbird `popstate.dat` 按 UIDL 记账防止重复拉取的经验，同时针对 Thunderbird 在 UIDL 漂移重下和 `DELE` 断线回滚上的已知痛点，采用代理主键 + 显式状态机作为 MailX 的自有增强方案：

```sql
CREATE TABLE pop3_uidl_state (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    uidl TEXT NOT NULL,
    uidl_kind TEXT NOT NULL CHECK (uidl_kind IN ('uidl', 'fingerprint')),
    size INTEGER,
    message_id_header TEXT,
    message_id TEXT REFERENCES messages(id) ON DELETE SET NULL,
    state TEXT NOT NULL CHECK (state IN (
        'seen', 'fetched', 'body_skipped',
        'delete_pending', 'delete_issued', 'deleted', 'gone'
    )),
    first_seen_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    fetched_at TEXT,
    deleted_locally_at TEXT,
    server_delete_after TEXT,
    delete_issued_at TEXT,
    server_deleted_at TEXT,
    last_error TEXT,
    UNIQUE (account_id, mailbox_source_id, uidl)
) STRICT;

CREATE INDEX pop3_uidl_pending_delete
    ON pop3_uidl_state (account_id, mailbox_source_id, server_delete_after)
    WHERE state IN ('fetched', 'delete_pending') AND server_delete_after IS NOT NULL;
```

- **两段删服确认（MailX 针对 RFC 1939 `DELE` 仅在 `QUIT` 生效的增强）**：本轮发出 `DELE` 仅记 `delete_issued` 与 `delete_issued_at`；只有下一轮 `UIDL` 列表确认其已从服务器消失，才迁入 `deleted` 并写 `server_deleted_at`，同时将对应 `messages.sync_link_state` 置为 `'detached'`（`remote_state` 保持 `'present'`）。
- **UIDL 漂移合并（吸取 Thunderbird 整箱重下的教训）**：当已知 UIDL 成批消失且出现同数量新 UIDL 时，先按 `(message_id_header, size)` 匹配并原地更新 `uidl`（不丢失 `first_seen_at` 与删服计时），未命中再按新邮件拉取。
- **无 UIDL 时的稳定指纹身份与删服风险提示**：CAPA 探测结果持久化到 `pop3_connections.supports_uidl` / `supports_top`；探测只写这两个字段，**不改写用户已选的删服策略**。当 `supports_uidl = 0`（`uidl_kind = 'fingerprint'`）时，**严禁将易位移的会话内消息序号写入 `uidl` 唯一键**，改为由 `TOP <n> 0`（若 `supports_top = 0` 则跳过该邮件、不为其计算身份，也绝不为取头部而读整封正文）加 `LIST` 尺寸计算确定性指纹 `seqfp:<sha256(normalized Message-ID | Date | From | Subject | size)>` 存入 `uidl` 列。无 UIDL 模式**允许**用户开启 `deleteAfterFetch` / `deleteAfterDays`，因为服务器与邮件都属于用户；MailX 的职责是把后果说清楚：账号设置在选中会删信的策略时显示明确提示——该服务器不支持 UIDL，删除后无法用稳定编号确认，可能出现重复拉取或删错邮件。删服执行本身仍受数据安全底线约束（见 §4.4 第 3 条），指纹模式下 `DELE` 只按本轮 `RETR` 成功的会话序号发出，不跨轮记忆序号。**实现比本节草案更保守**：`delete_on_server_when_deleted_locally` 只在 `supports_uidl = 1` 时推进为 `delete_pending`，无 UIDL 时本机删除只写 `deleted_locally_at`、不删服务器副本（无法跨轮确认为同一封）；按天删除仍按每轮重算的指纹执行。
- **不依赖游标的通用落库入口与职责边界**：现有 `store_message_batch`（`core/src/storage/messages.rs`）通过 `current_target` 强校验 `folder_sync_cursors`。因为 POP3 与本机容器不伪造游标行，须新增独立的无游标落库入口 `store_sequenced_message_batch(batch, BatchDefaults { sync_link_state, body_retention })`（按 `folder_seq.generation` 校验代际、从 `folder_seq` 分配单调 `uid`、在单事务内写入 `messages` 并更新文件夹计数；FTS 刷新、会话聚合与事件派发由调用方按单封或批次粒度显式调用）。POP3 传入 `linked + authoritative`，本机导入传入 `local_only + authoritative`，互不混淆。
- **墓碑清理**：`deleted_locally_at` 防止本地删除后重复拉取；对服务器侧也已不存在的记录按过期窗口（如 90 天）定期清理；来源切换后旧 `mailbox_source_id` 的 `pop3_uidl_state` 记录在切换事务内一并清理，避免无界累积。

## 4. 状态语义、真值表与核心不变量

### 4.1 `sync_link_state × remote_state` 合法组合真值表

- `remote_state` 表达**本地行存活态**（`present` 可见 / `deleted` 墓碑 / `stale` 旧代际）。
- `sync_link_state` 表达**与远端的链接态**（`linked` / `detached` / `local_only`）。

| `remote_state` | `sync_link_state` | 合法性 | 产生路径 | 列表可见 |
| --- | --- | --- | --- | --- |
| `present` | `linked` | 合法 | IMAP/EWS 同步；POP3 拉取后服务器仍有副本 | 是 |
| `present` | `detached` | 合法 | POP3 到期删服或远端消失，本地完整保留 | 是 |
| `present` | `local_only` | 合法 | 本机新建、`.eml`/`.mbox` 导入、跨账号迁移副本 | 是 |
| `deleted` | `linked` | 合法 | IMAP/EWS 删除写回成功后的墓碑 | 否 |
| `deleted` | `detached` | 合法 | 远端已无 + 用户本地永久删除 | 否 |
| `deleted` | `local_only` | 合法 | 本机邮件永久删除 | 否 |
| `stale` | `linked` | 合法 | `ensure_generation` 代际切换 | 否 |
| `stale` | `detached` | 允许但不应产生 | — | 否 |
| `stale` | `local_only` | **禁止** | — | — |

核心状态规则：
- `stale` 仅由 `ensure_generation()` 在同一事务内写入，且严格限定 `origin = 'remote'` 且 `supports_backfill = true` 的文件夹；对本机文件夹调用 `ensure_generation()` 必须直接拒绝。
- `local_only` 为写入即终态，永不转为 `linked` 或 `stale`；`detached` 只能从 `linked` 迁入，不可插入时直写。
- `remote_state = 'present'` 不代表服务器仍有副本，任何判断“远端是否存在”的逻辑必须检查 `sync_link_state = 'linked'`。

### 4.2 删除队列与 5 秒撤销窗口交互

所有后端统一复用 `message_deletions`（保留 5 秒撤销窗口与前端 Undo 契约），是否需要联网由以下公式唯一判定：

```text
needs_server = capabilities.supports_server_delete
               && remote_state == 'present'
               && sync_link_state == 'linked'
```

| 时刻 | `message_deletions` | 列表可见 | `remote_state` | `sync_link_state` |
| --- | --- | --- | --- | --- |
| 入队 | 存在，`started = 0` | 否 | `present` | 不变 |
| 撤销（`due_at` 前） | 删除队列行 | 是 | `present` | 不变 |
| 到期，本地永久删（`!needs_server`） | 执行后删行 | 否 | `deleted` | 不变 |
| 到期，本机邮件移入 Trash（`!needs_server`，`local_only`） | 执行后删行 + 走同容器移动 | Trash 内可见 | `present` | 保持 `local_only` |
| 到期，POP3 邮件移入本地 Trash（`!needs_server`，`linked`） | 执行后删行 + 走同容器移动 + 写 `deleted_locally_at` | Trash 内可见 | `present` | `linked -> detached` |
| 到期，远端删除成功（`needs_server`） | 删行 | 否 | `deleted` | 不变 |
| 到期，远端最终失败（`needs_server`） | 删行 | 是 | `present` | 不变 |
| 到期，远端已无此信 | 标不可写回并删行 | 视本地策略 | `present` / `deleted` | `linked -> detached` |

- 非 IMAP 后端（EWS / POP3 / local）中，`message_deletions` 的 `(uid_validity, uid)` 仅用于本地行定位，协议寻址由对应适配器按 `message_id` 反查协议侧表（`ews_items`、`pop3_uidl_state`）。
- IMAP/EWS 移入远端 Trash 走 `needs_server = true` 路径，不受上述 `!needs_server` 分支影响。
- **领取与执行分流**：`claim_due_deletions`（`core/src/storage/deletions.rs`）对 `!needs_server`（无游标/本地文件夹）记录按 `(folder_id, account_id, mailbox_source_id)` 判定 `usable`，**不再要求 `c.uid_validity = d.uid_validity`**（避免本机删除被误判 `abandoned` 退回列表）；同时将本地直通删除抽取为无网络入口 `execute_local_deletions()`，在 `writeback::run_round` 构建 IMAP/EWS `WritePlan` 之前优先执行，并由 `LocalMaintenanceWorker` 直接调用。
- 删除与移动严格互斥：存在在途删除队列行时拒绝移动，存在在途移动队列行时拒绝删除。

### 4.3 派生离线状态（只读计算属性，不落库）

`BlobStore` 在 `message_bodies.is_partial = 0` 时保存完整原始 RFC 5322 MIME；`message_bodies.truncated = 1` 仅表示渲染提取出的文本/HTML 超长被截断，**不代表原始 MIME 不完整**。当大附件邮件按需缓存为局部正文（`is_partial = 1`）时，正文可读但大附件尚未落盘，因此不标为 `offline_ready`（`linked` 时保持 `headers_only`，已 `detached` 时降为 `body_unavailable`），直至补齐完整原文（`is_partial = 0`）后转为 `offline_ready`。对外 DTO 暴露计算属性 `offline_state`（落地时同步更新 `docs/contracts/app-api.md`）。

为保证 0 迁移且不破坏现有数据库字符串与 MCP 错误映射（`core/src/mail/mod.rs` 的 `BodyFailureCode` 与 `core/src/storage/bodies.rs`），Phase 0 先按现有 7 个枚举值完成归类，Phase 2 仅增量补充本地损坏码 `corrupt`：

| 类别 | 对应 `BodyFailureCode` 数据库值 | 说明 |
| --- | --- | --- |
| 永久失败（不重试） | `tooLarge`、`corrupt`（Phase 2 新增） | 超出 `MAX_MESSAGE_BYTES` 或本地 `authoritative` 原文损坏；IMAP 的 `tooLarge` 例外，打开时仍尝试 `BODYSTRUCTURE` 局部读取 |
| 代际失效（不重试） | `stale` | 旧代际行失效（MCP 仍映射 `NotFound`），不应在旧行上重试 |
| 瞬时失败（可重试） | `network`、`authentication`、`providerPolicy`、`protocol`、`storage` | 联网或凭据/服务端恢复后允许按需重试 |

| `body_state` | `body_failure` | `sync_link_state` | `offline_state` | 允许重试 |
| --- | --- | --- | --- | --- |
| `ready` | — | 任意 | `offline_ready` | — |
| `missing` / `fetching` / `failed` | 空或瞬时类 | `linked` | `headers_only`（`fetching` 附加载态） | 是 |
| 非 `ready` | 永久类或 `stale` | 任意 | `body_unavailable` | 否 |
| 非 `ready` | 空或瞬时类 | `detached` | `body_unavailable` | 否 |
| 非 `ready` | 任意 | `local_only` | `body_unavailable` + 诊断日志 | 否 |

列表中的离线标记直接使用 `offline_state = offline_ready` 判定，呈现规则与例外见 Phase 3 的交互约定。

### 4.4 必须锁死的 7 条核心不变量

1. **孤儿回收采用隔离区 + 退役日志**：
   - 未来的缓存淘汰器只允许淘汰 `body_retention = 'cache'` 的 `message_bodies` 行，严禁直接删磁盘文件；`pinned` 与 `authoritative` 不参与自动淘汰。
   - 启动时的 `recover_bodies()` 不再直接 `unlink` 未引用 blob：正常业务删除路径（删账号、删文件夹、撤销导入批次）在事务内写入 `blob_retirements`，GC 仅直接删除命中退役日志的孤儿；无退役记录的孤儿原子 `rename` 到 `blobs/orphans/<YYYYMMDD>/` 并写诊断日志，30 天后再清理。若 `message_bodies` 与磁盘 blob 同时异常归零则跳过清理。
2. **`authoritative` 永不静默降级或级联销毁**：
   - `authoritative` 邮件一旦 `body_state = 'ready'`，磁盘缺失或校验失败时直接返回 `body_unavailable(corrupt)`，**绝不**回退 `missing` 触发联网重拉。
   - 删除包含 `authoritative` 邮件的账号（`RemoveAccountRequest`），或编辑账号连接配置（`UpdateConnectionRequest`）导致切换 `mailbox_source_id` 时，若未携带显式确认字段 `confirm_authoritative_destroy: true`（或未选 `migrateLocalFolders`），后端返回专用确认错误码并附受影响计数，前端弹窗引导用户先迁移到本机容器或显式确认后二次提交。
   - **本地文件夹跨 `mailbox_source_id` 迁移的完整事务**：因 `messages` 持有指向 `folders(id, account_id, mailbox_source_id)` 的复合外键且无 `ON UPDATE CASCADE`，当 `local_folder_source_policy = 'migrateLocalFolders'` 时，必须在单写事务开头执行 `PRAGMA defer_foreign_keys = ON`（事务级自动恢复），随后原子更新 `accounts.mailbox_source_id` 以及受保留 `origin = 'local'` 文件夹关联的 **`folders`、`messages`、`message_deletions`、`message_moves`** 的 `mailbox_source_id`（`pop3_uidl_state` 与旧来源远端文件夹保持归属旧来源，不跨服务器继承）。事务提交时由 SQLite 统一校验全部延迟外键。
3. **未完整落盘绝不删服（POP3 数据安全底线）**：
   - POP3 只允许 `body_state = 'ready'` 的邮件进入 `delete_pending`；因超过 `MAX_MESSAGE_BYTES` 仅拉 `TOP` 信头标 `tooLarge` 的邮件、以及没能完整落盘的邮件都不进入删除队列，并在界面提示服务器副本仍保留。这条底线与 `supports_uidl` 无关：无 UIDL 服务器同样允许用户选择删服，只是身份依赖指纹、风险由界面明示。
   - 指纹模式（`uidl_kind = 'fingerprint'`）下 `DELE` 只使用本轮 `RETR` 成功的会话序号，不跨轮记忆；每轮以新一轮 `LIST`/`TOP` 结果重新计算身份后再决定发不发 `DELE`。
   - POP3 邮件**永不进入** `core/src/sync/bodies.rs` 的按需正文下载队列，`RETR` 只在串行同步会话内执行，确保单会话期间不产生第二条 POP3 连接。
   - **POP3 邮件移入本地文件夹（含本地 Trash）后的 UIDL 与链接态规则**：当 POP3 邮件从远端 Inbox（`origin = 'remote'`）移入账号本地 Trash（`origin = 'local'`）时，在同一事务内从目标文件夹 `folder_seq` 重铸 `uid`（保持 `messages.id`），将 `messages.sync_link_state` 置为 `'detached'`，并在 `pop3_uidl_state` 中记录 `deleted_locally_at = now`（防止 `keepForever` 下轮同步重复拉回 Inbox）；若账号显式开启了 `delete_on_server_when_deleted_locally = 1` **且服务器支持 UIDL**，则同步把该 UIDL 状态推进为 `'delete_pending'` 交由下轮 POP3 同步发 `DELE`（无 UIDL 时只记录 `deleted_locally_at`，见 §3.5）。此后在本地 Trash 永久清空该邮件时，因 `sync_link_state = 'detached'`（`needs_server = false`），仅本地落盘 tombstone，不会误删 `keepForever` 服务器上的副本。
4. **同步入口护栏、能力短路与完整性口径**：
   - **所有可同步文件夹枚举与刷新入口**——包括 `sync_folders`（`core/src/storage/messages.rs`）、backfill 文件夹选择、远端 `update_folder_counts` 调用方与 `folders::replace_folders()`——均必须按 `AND origin = 'remote'` 与账号 `supports_sync` 过滤，严禁把本机容器或 POP3 本地 Sent/Trash 纳入远端同步计划或级联删除。
   - flag / delete / move 三条写回路径统一按能力短路：对 `!capabilities.supports_flag_writeback` 的账号直接更新 `messages.is_read` / `is_flagged` 与本地文件夹未读数，**不插入 `pending` 的 `flag_changes` 行**，避免冻结未读计数。
   - `possibly_incomplete`、`email_coverage`（`core/src/storage/messages.rs`）与 `overview_history_complete`（`core/src/storage/messages/overview.rs`）均按 `supports_backfill` 与账号能力过滤；无 Inbox 的本机容器账号不得使全局“历史已完整”恒为 false。
5. **同容器移动重铸序号、跨账号移动先建后删**：
   - 同容器本地移动（含移入本地 Trash）必须在单事务内从目标文件夹 `folder_seq` 分配新 `uid`（`uid_validity = 1`），**保持 `messages.id` 不变**，同步更新两文件夹计数；不经过 `message_moves`，`message_bodies`、`message_parts`、`search_docs` 与 `conversation_id` 零重建。
   - 跨账号迁移/备份必须**先提交目标行再处理源行**：若源正文未就绪先拉齐，再在同一事务内新建目标 `messages` 行（`local_only` + `authoritative`、`original_message_id` 留痕）、复用同一 `raw_sha256` 复制 `message_bodies` 与 `message_parts`、刷新 `search_index` 与 `conversations`。
6. **本机容器隔离与无 SMTP 回复路由**：
   - 本机容器固定 `mailbox_source_id = 'local'`、无凭据与网络连接、不建 `role = 'inbox'`（预置不可删的 `Trash`，可选 `Archive`/`Other`），天然不污染统一收件箱与未读角标；MCP 按 `AccountScope` 独立控制。
   - 在无发信能力账号中回复/转发时，草稿 `account_id` 按优先级路由：前端显式指定 > 源邮件 `To`/`Cc` 命中的本机发信身份 > 默认发信账号 > 首个可发信账号；无可用账号时明确报错。
7. **导入批处理、超限保护与可自救备份**：
   - **超限拒绝与先落盘顺序**：本地导入前先校验原始字节大小；超过 `MAX_MESSAGE_BYTES`（100 MiB）的单封邮件**整封拒绝**并计入 `import_batches.failed_count` 与诊断日志（源文件留存磁盘，绝不写入无正文的 `local_only` 行）。正常邮件严格遵循 **先写入并 fsync `BlobStore` -> MIME 渲染 -> 单 SQLite 事务插入 `messages`（`body_state = 'ready'`、`local_only`、`authoritative`）+ `message_bodies` + `message_parts` + `search_index`** 的崩溃安全顺序。
   - **附件与阅读兜底**：本机/导入邮件的附件读取直接走 `BlobStore` + `render::attachment_content`，永不触发网络拉取；导入解析、POP3 同步或附件解码异常遵循[阅读优先](reading-first.md)兜底并写入诊断日志。
   - **批处理与备份往返**：`.eml` / `.mbox`（按 mboxrd 规范流式逐封读取）按 500–2000 封分批提交事务、批量刷新 FTS 与会话聚合；日期优先级 `Date` > mbox `From ` 行 > 文件 mtime > 导入时刻（统一转为 UTC 毫秒文本）。`.eml` 导出直读 `BlobStore` 原文保证 SHA-256 往返一致；整文件夹 mboxrd 导出随 Phase 3 一并落地，并已在 Phase 4B 扩展至远端文件夹导出（`folders_export_mbox`，缺正文 / 局部正文先经 `BodyManager` 补齐再流式写出）与整夹备份到本地容器（`folders_backup_to_local`，分批事务复制为 `local_only` + `authoritative` 并复用 `raw_sha256`），均以 mboxrd 自身往返测试（含 `From ` / `>From ` 行无损还原）为准，不以 Thunderbird 历史 mbox 实现为参照。

## 5. 后端能力矩阵（`BackendCapabilities`）

| 能力字段 | `imapSmtp` | `ews` | `pop3` | `local` |
| --- | --- | --- | --- | --- |
| `ownership_mode` | `mirror` | `mirror` | `pull_and_own` | `local_only` |
| `supports_sync` | 是 | 是 | 是 | 否 |
| `supports_backfill` | 是 | 是 | 否 | 否 |
| `supports_send` | 是（SMTP） | 是（EWS） | 视账号配置（静态默认否，配 SMTP 后为是） | 否 |
| `supports_sent_copy_append` | 是 | 否（服务端自动落 Sent） | 否（走 `local-sent:` 本机副本） | 否 |
| `supports_server_folders` | 是 | 是 | 否（预置本地 Sent/Trash） | 否 |
| `supports_flag_writeback` | 是（视 `can_flag`） | 是 | 否（仅本地） | 否（仅本地） |
| `supports_server_move` | 是 | 否（待支持） | 否（仅本地） | 否（仅本地） |
| `supports_server_delete` | 是 | 是 | 否（删服由串行 worker 自己的两段 `DELE` 执行，从不进入 IMAP/EWS 写回计划；见 §3.5） | 否（仅本地） |
| `supports_on_demand_body` | 是 | 是 | 否（同步即 `RETR`） | 否（入库即就绪） |
| `single_session_only` | 否 | 否 | 是 | 不适用 |

## 6. 五阶段实施路线与验收清单

顺序存在两条硬依赖：**Phase 1 的完整性判定修复必须先于 Phase 3**；**Phase 2 的同步入口与 `replace_folders` 护栏必须先于 Phase 4**。全阶段迁移均遵循[数据库迁移与启动](database-migrations.md)的前向演进原则，**只加列/加表、不 `DROP` 既有已发布表**。

### Phase 0：类型与能力护栏（0 数据库迁移）
- **范围**：
  - 引入 Rust `MailBackend` 枚举、`Generation(u32)` newtype、常量 `PROXY_GENERATION = Generation(1)` 与 `BackendCapabilities` 骨架（全仓结构体字段替换留待后续阶段渐进推进，避免在 Phase 0 引入大范围机械改动）。
  - 落地 §4.3 的现有 `BodyFailureCode` 7 枚举值归类映射（永久 / `stale` / 瞬时），保持现有数据库字符串与 MCP 映射不变。
  - 落地可执行的 CI 静态检查脚本，覆盖全工作区 **Rust 代码与 SQL 字符串**，禁止在白名单外裸引用 `accounts.mail_backend` 或越界比较 `uid_validity`；将 `accounts/sent_copies.rs` 的发信副本目标核对下沉至 `storage/outbox.rs`、将 `app/verification_codes.rs` 的代际核对下沉至 `imap/body.rs`，登记剩余 5 处遗留点（`accounts/alias_smtp.rs`、`storage/alias_smtp.rs`、`storage/mod.rs`、`storage/moves.rs`、`storage/outbox.rs`）进临时白名单，**并约定 Phase 2 结束时必须清空该临时白名单（仅保留 `storage/mod.rs` 的单点 `COALESCE(protocol_kind, mail_backend)` 与持久化映射）且由 CI 强制门禁**。
- **兼容说明**：0 数据库迁移，与旧版完全兼容。
- **验收**：`rust:check` / `rust:clippy` / `rust:test` 全绿；白名单检查脚本可捕获 Rust 与 SQL 中的违规比较并放行合法白名单。

### Phase 1：读路径去游标耦合与完整性修复（0 数据库迁移）
- **范围**：
  - 移除 `VISIBLE_MESSAGES`、`MOVING_MESSAGES`、`bodies.rs`、`deletions.rs`、`archives.rs`、`sent_copies.rs` 对 `folder_sync_cursors` 的 `INNER JOIN`。
  - `possibly_incomplete`、`email_coverage` 与 `overview_history_complete` 改为按 `supports_backfill` 与账号能力判定。
  - flag / delete / move 写回入口统一按能力短路：`claim_due_deletions`（`core/src/storage/deletions.rs`）对无游标/本地删除取消 `c.uid_validity = d.uid_validity` 强校验防止误标 `abandoned`；抽取无网络入口 `execute_local_deletions()` 并在 `writeback::run_round` 构建远端 `WritePlan` 之前优先执行（Phase 1 先以 fake backend 验收）；`!supports_flag_writeback` 直接本地落盘，不写入 `pending` 的 `flag_changes`。
  - 同 PR 同步更新 `docs/architecture/storage-search.md` 中对 `remote_state = 'present'` 可见性口径的描述。
- **兼容说明**：0 数据库迁移，与旧版完全兼容。
- **验收**：
  - `UIDVALIDITY` 重置与旧代际标 `stale` 强原子性测试通过。
  - 构造无 `folder_sync_cursors` 记录的文件夹与消息，列表、会话、阅读、归档、星标、5 秒撤销删除、**联系人聚合（`contacts.rs`）、发件身份建议（`identity_suggestions.rs`）、概览计数（`overview.rs`）与 `email_coverage`** 全链路回归通过。
  - 无游标文件夹的删除队列在 `claim_due_deletions` 中不会被判为 `abandoned`，`execute_local_deletions()` 在无 IMAP/EWS 计划时直接落库。
  - 合成一个无 `role = 'inbox'` 的账号后，全局 `overview_history_complete` 不回归为 false；本地/无写回能力消息标已读/星标不产生 `flag_changes` 行且未读数正常更新。

### Phase 2：离线所有权、统一铸号器与回收安全（迁移 A）
- **范围**：
  - 增量新增 `accounts.protocol_kind`、`folders.origin`、`messages.sync_link_state`、`messages.body_retention`、`folder_seq`、`message_bodies(raw_sha256)` 索引、`blob_retirements`；将 `ews_folder_state` 数据迁入 `folder_seq` 后**保留为空表（不 `DROP`）**，改造 `core/src/storage/ews.rs` 与 `core/src/storage/ews/tests.rs` 切到 `folder_seq`，并停止在 EWS 路径写 `folder_sync_cursors.highest_uid`。
  - 在 `core/src/storage/mod.rs` 的 `commit`（`INSERT`/`UPDATE accounts`）落库 `protocol_kind` 并收口唯一的 `COALESCE(protocol_kind, mail_backend)` 读取入口；替换 Phase 0 登记的全部 `mail_backend` 遗留直比较点（含 `outbox.rs` 改按 `supports_sent_copy_append` 判定、`moves.rs` 改按 `supports_server_move` 判定）与 `is_ews()` 后端切换守卫为 `MailBackend` 单点解析或能力判断，**并清空 Phase 0 的临时白名单**。
  - 为 `sync_folders`、backfill 选择、远端 `update_folder_counts` 调用方及 `replace_folders` 两处删除全部加上 `AND origin = 'remote'` 护栏；`ensure_generation` 拒绝本机文件夹。
  - `recover_bodies()` 升级为隔离区（`blobs/orphans/<YYYYMMDD>/`，30 天清理）+ `blob_retirements` 退役日志（消费即删、容忍文件已 `NotFound`，并在每轮结束时同步清除仍命中 `referenced` 的共享哈希记录）；新增 `BodyFailureCode::Corrupt`（同步更新前端 `EmailDetail.body_failure` TS 联合类型）；对外 DTO 仅暴露计算属性 `offline_state`（暂不暴露 `body_retention`）。
  - 为 `RemoveAccountRequest` 与 `UpdateConnectionRequest` 增加 `confirm_authoritative_destroy` 与 `local_folder_source_policy`；落地 `authoritative` 保护、账号删除拦截，以及 `PRAGMA defer_foreign_keys = ON` 下的 `folders` / `messages` / `message_deletions` / `message_moves` 完整来源迁移事务。
- **兼容说明**：纯前向增量迁移（只加不删，保留 `ews_folder_state`），不破坏 `verify_required_tables`；旧版应用按前向迁移约定受 `user_version` 准入控制。
- **验收**：
  - 旧库平滑升级且不重建 `accounts` / `messages`；**迁移后关闭并连续启动打开数据库两次，`verify_required_tables` 均通过**；EWS 现有测试迁移后全绿；Phase 0 SQL 白名单清空后 CI 绿灯。
  - 本机/本地文件夹（`origin = 'local'`）不出现在 `sync_folders` 及任何同步/backfill 计划中；`replace_folders` 执行后完好存活。
  - `truncated = 1` 长邮件仍判 `offline_ready`；永久失败（`tooLarge`、`corrupt`）与 `stale` 判 `body_unavailable` 且不再触发 `bodies.rs` 自动重试。
  - 未登记孤儿进入 `orphans/` 而非直接删除；命中 `blob_retirements` 的孤儿（含文件已缺失的崩溃恢复场景）被清理且对应退役记录同步移除，仍被其他记录共享引用的退役条目一并结算清除。
  - 含 `authoritative` 邮件的账号删除与来源切换在 `confirm_authoritative_destroy = false` 时返回确认错误码，带 `true` 后成功执行；**选择 `migrateLocalFolders` 切换来源后无外键错误，本地文件夹及其中邮件仍可见，且已入队的本地删除到期仍可执行**。

### Phase 3：本机容器与 `.eml` / `.mbox` 导入导出（迁移 B）
- **范围**：
  - 新增 `import_batches` 与 `messages.import_batch_id`。
  - 落地 `MailConnection::Local { backend: "local" }`、`AccountAuthenticationSummary::Local`、`same_mailbox_source` 本地分支、`storage/mod.rs` 与 `draft_connection.rs` 的 `Local` 分支及 `ensure_local_account()`；在 `core/src/app.rs` 的 `open` / `create_account` / `update_connection` / `remove_account` 四处统一接入 `start_workers` / `retire_workers`，为本机容器挂接直接调用 `execute_local_deletions()` 的无网络 **`LocalMaintenanceWorker`**；落地嵌套文件夹树维护（删父级、防环、不可删 Trash、同父级禁重名）。
  - 实现不依赖游标的通用落库入口 `store_sequenced_message_batch`（导入传 `local_only + authoritative`）、同容器移动（重铸目标 `folder_seq`、保持 `messages.id` 不变）与跨账号零拷贝迁移；明确本机/导入邮件附件走 `BlobStore` + `render::attachment_content` 直接读取。
  - 实现 `.eml` 与流式 mboxrd 批量导入（先校验 `MAX_MESSAGE_BYTES` 超限整封拒绝、先落盘 fsync 再插库、SHA-256 去重、批次进度与一键撤销）、无损 `.eml` 与整文件夹 mboxrd 导出；补齐无 SMTP 账号的回复/转发路由与[阅读优先](reading-first.md)诊断日志兜底。
  - 落地本地文件夹 CRUD 与侧栏按需显示（没有本地文件夹时不出现分组）、删除文件夹先移入本机「已删除」的兜底流程；新增同账号「保存到本地文件夹…」复制入口（新 `local_only + authoritative` 行、复用 `raw_sha256`、可选删除原信）与列表离线标记组件。
- **兼容说明**：纯前向增量迁移（只加表与可空列）。
- **验收**：
  - 创建本机容器及应用重启后均不写 `auth_profiles` / `mail_connections`，不启动远端同步或发件箱 worker，仅运行无网络的 `LocalMaintenanceWorker`；**本机邮件删除在 5 秒撤销窗口到期后确实落库（移入 Trash 或标 `deleted`，不被 `claim_due_deletions` 放弃）**；带 `confirm_authoritative_destroy = true` 删除本机容器时 `LocalMaintenanceWorker` 正常退出。
  - 零远端绑定邮件跑通导入 -> 列表 -> 搜索 -> 会话 -> 隔离阅读 -> 附件（无网络请求）-> 同容器移动（验证 `search_docs.rowid` 与 `conversation_id` 不变）-> 5 秒撤销与到期落库 -> `.eml` SHA-256 往返一致导出 -> **mboxrd 导出再导入后原始正文与 `From ` / `>From ` 行完全一致**。
  - 超过 `MAX_MESSAGE_BYTES` 的导入文件被整封拒绝、计入 `failed_count`、写诊断日志且不留下无正文的 `local_only` 行；单封畸形邮件解析失败不阻塞整批导入。
  - 导入历史邮件不污染统一收件箱与未读角标；撤销导入批次清理消息并写入 `blob_retirements`。
  - 跨账号迁移后删除源远程账号并重启执行 `recover_bodies()`，本机副本原文与附件仍完整可读。
  - 新装或升级后侧栏没有空的「本地文件夹」分组，创建第一个本地文件夹后出现，删除最后一个后隐藏；删除本地文件夹时邮件移入「已删除」，清空「已删除」才永久删除并写入 `blob_retirements`。
  - 「移动到…」与「保存到本地文件夹…」是两个独立入口：前者只保留一份；后者产生新邮件行（`local_only` + `authoritative`、复用 `raw_sha256`）且原信不动，勾选“保存后从原位置删除”走 5 秒撤销；MCP 对应两个独立动作。
  - 列表离线标记只在 `offline_state = offline_ready` 时显示，`headers_only` / `body_unavailable` 不显示，发件人分组行不显示，`local_only` 行与电脑图标同时显示；Tooltip 与读屏文案一致。

#### 交互约定（本地文件夹与列表离线标记）

以下四条是本地文件夹的首期产品交互约定，实施时同步更新 `docs/contracts/app-api.md` 与双语用户指南。界面统一叫「本地文件夹」；下文其余章节的“本机文件夹 / 本机容器”是同一底层实体的架构用语（`protocol_kind = 'local'`）。

1. **本地文件夹默认按需开启。** 新装或升级后侧栏不常驻空的「本地文件夹」分组；只有用户首次创建本地文件夹、通过「保存到本地文件夹…」新建，或在设置中开启后，侧栏才出现该分组。创建入口放在设置里的本地文件夹管理与「移动到… / 保存到本地文件夹…」对话框中，不依赖一个常驻空栏来发现功能。移除最后一个本地文件夹后分组随之隐藏，容器与数据保留，直到用户在设置中显式删除本机容器。
2. **删除本地文件夹先兜底到「已删除」。** 删除文件夹（含子文件夹）时，其中的邮件在同一事务内移入本机容器的「已删除」（`origin = 'local'` 的 Trash），保持 `messages.id` 不变并从目标文件夹 `folder_seq` 重铸 `uid`；只有用户清空「已删除」时才真正删除并写入 `blob_retirements`。删除确认文案写明“邮件会先移到已删除，清空已删除后才永久删除”；删除「已删除」本身时按永久删除流程二次确认。容器没有可用「已删除」时，删除文件夹入口不可用并说明原因。本机容器的「已删除」是结构性文件夹，禁止删除。
3. **「移动到…」与「保存到本地文件夹…」是两个独立入口。**
   - 「移动到…」：同账号内移动（含移入本地文件夹），只保留一份；同容器按目录 4.4 第 5 条重铸序号，跨文件夹按 `message_moves` 走写回或本地直通。
   - 「保存到本地文件夹…」：复制一份到所选本地文件夹，原邮件留在原位置。对话框提供“保存后从原位置删除”复选项，默认关闭；勾选后走 5 秒撤销删除队列。源正文未缓存时先拉齐整封再复制；源为 `local_only` 且目标在同一容器时只提供「移动到…」，避免产生重复副本。
   - 两个入口在右键菜单、命令面板与阅读区工具栏中分别列出，不合并为一个入口加模式开关；MCP 对应两个独立动作，权限与 `AccountScope` 一致。
4. **列表离线标记。**
   - 形式：主题行最右侧固定位置（与首行时间右边缘对齐）的一枚 14px 淡绿色圆形勾（`CircleCheckIcon`），与附件图标同尺寸；浅色主题 `text-emerald-600/70`、深色主题 `text-emerald-400/70`，不使用底色或文字。用圆形勾而不是裸勾，避免被读成“已读”或多选选中；也不使用下载、硬盘一类偏技术风的图标。
   - 含义：仅当 `offlineState === 'offlineReady'` 时显示，表示整封原始 RFC 5322 MIME 已在本机 `BlobStore`，正文与附件都可离线打开、搜索、导出和移动。`headersOnly` 与 `bodyUnavailable` 不显示；这两种状态在阅读区已有对应提示，列表不重复加警告图标。
   - “完整”的口径：只指整封原始 RFC 5322 MIME（信头、正文、内嵌图片、全部附件）已落盘且可校验读取；摘要、翻译、日程与待办、搜索索引、会话聚合、缩略图等派生数据不计入。IMAP 正文按 `BODY.PEEK[]` 抓整封，附件已包含在原文中，因此 `body_state = ready` 即可判定为完整。
   - 与「仅在本机」的关系：`localOnly` 邮件同样显示这个勾，因为它回答“是否完整在本机”；电脑图标回答“服务器上有没有副本”，两者含义不同，可以同时出现。
   - 语义边界：勾只表示“整封已完整在本机”，不表示已读、已发送或同步成功；未读仍只由左侧蓝点表达，选中仍只由右上角选中勾表达。
   - 位置细节：附件图标紧随主题文字末尾，离线图标固定锚定在主题行最右侧（`ml-auto`，与上方时间戳右对齐，不随主题长短横向移动），长主题截断时顺序仍为 `[主题…][附件][离线]`；主题截断不影响图标；发件人分组行不显示（分组混合多封邮件，无法代表单封状态）；多选模式保留，纯信息性、不可点击，不进入 Tab 序列。
   - 悬停：有 Tooltip，文案“正文和附件已完整保存在本机，可离线阅读和导出”（英文 “The message and its attachments are saved on this device — readable and exportable offline”）；`role="img"` 使用短句“已完整保存在本机”作为读屏标签。
   - 列表面板与阅读区共用同一判定。后续若引入附件懒加载或按需抓取，必须先把“完全离线”重新定义为正文与附件都已落盘，再显示该标记。

### Phase 4：接入 POP3（迁移 C）
- **范围**：
  - 落地 `MailConnection::Pop3 { backend: "pop3", pop3, smtp }`、`AccountAuthenticationSummary::Pop3`、`same_mailbox_source` POP3 分支、`storage/mod.rs`（持久化 `pop3_connections` + 可选 SMTP）与 `draft_connection.rs` 的 `Pop3` 分支及独立 `Pop3SyncPlan`；在 `open` / `create_account` / `update_connection` / `remove_account` 四处统一通过 `start_workers` / `retire_workers` 分派独立 `Pop3SyncWorker`（绝不启动 IMAP worker），按 `account.can_send()` 门控 `outbox`，并确保 `outbox.on_accepted` 不对 POP3 调用 `SyncManager::wake`。
  - 新增 `pop3_connections`（含 `trusted_certificate`、三种删服策略与 `leave_on_server_days`、本地删联动、`supports_uidl` / `supports_top` 探测结果；CAPA 探测只写探测字段，不改写策略）与 `pop3_uidl_state`（`uidl_kind IN ('uidl', 'fingerprint')`，来源切换时清理旧来源账本）；预置 `origin = 'remote'` 的 Inbox 与 `origin = 'local'` 的 Sent / Trash（使 `local-sent:` 本机副本可见）。
  - 复用无游标落库入口 `store_sequenced_message_batch`（传入 `linked + authoritative`）；实现单会话短连接串行调度（`CAPA -> UIDL/LIST -> RETR -> DELE -> QUIT`、锁箱退避），并明确 POP3 邮件永不进入按需 `BodyManager` 队列。
  - 实现 `RETR` 全文落盘为 `authoritative`、超大邮件 `TOP` 落头标 `tooLarge`（不进入删除队列）、两段 `DELE`/`QUIT` 确认与 `detached` 迁移、POP3 邮件移入本地 Trash 时的 `detached` + `deleted_locally_at` 联动规则、UIDL 漂移按 `(message_id_header, size)` 合并，以及无 UIDL 时基于 `TOP` + `size` 的确定性指纹身份（删服照常允许，设置界面给出风险提示）。
  - POP3 异常与单封解析失败遵循[阅读优先](reading-first.md)兜底并写入诊断日志。
- **兼容说明**：纯前向增量迁移（只加侧表）。
- **验收**：
  - 伪造 POP3 服务器集成测试覆盖：创建/读取带或不带 SMTP 的 POP3 账号（不带 SMTP 时不启动 `outbox`，绝不启动 IMAP worker）、三种删服策略（`keepForever` / `deleteAfterFetch` / `deleteAfterDays`）+ 本地删联动开关、UIDL 增量拉取、**无 UIDL 服务器插入新邮件致序号后移不重拉**、UIDL 漂移去重、中途断线不误标删除、到期删服后本地 `detached` 仍可读、**`keepForever` 下移入本地 Trash 后不重复拉回 Inbox 且清空 Trash 不误删服务器副本**、本地删除不重拉、超大邮件不死循环且不删服、代理失败不回退直连、单会话独占退避、**同步期间无第二条并发 POP3 连接**。
  - 真实 POP3 服务商验证矩阵补充至[验证指引](../development/validation.md)。

## 7. 落地时需同步更新的文档

- `docs/architecture/storage-search.md`：同步新增列、侧表、`folder_seq` 与隔离区回收机制。
- `docs/architecture/database-migrations.md`：同步各阶段新增迁移的升级语义与回退注意事项。
- `docs/architecture/mail-sync.md`：同步 `BackendCapabilities`、非回填后端完整性语义与 POP3 单会话调度。
- `docs/architecture/network-security.md`：同步 POP3 自定义服务器危险选项与网络路由继承。
- `docs/architecture/provider-compatibility.md`：同步 POP3 服务商兼容差异与验证清单。
- `docs/contracts/app-api.md`：同步 `offline_state` 计算属性、本机容器、导入批次与导出契约。
- `docs/guides/zh-CN/` 与 `docs/guides/en/`：在 Phase 3 / Phase 4 用户可见功能落地时双语同步本地文件夹、导入导出与 POP3 说明。

## 8. 风险与未决问题

- **跨账号归档后的重复展示**：用户从 IMAP 复制/归档到本机容器后，源邮件仍在远端，后续可基于 `original_message_id` / `Message-ID` 评估是否提供跨账号折叠展示选项。
- **POP3 首次同步未读洪泛**：老邮箱首次 POP3 全量拉取可能带来大量未读，已确认由用户自行选择。账号提供默认关闭的“首次同步把历史邮件标为已读”选项：首次完整同步结束时把当时已在服务器上的邮件标为已读，只生效一次，之后到达的邮件不受影响；关闭时首轮同样记为已完成，因此之后再打开不会追溯处理。
- **离线保存与自动缓存淘汰策略**：按文件夹 `keep_offline` 与一次性离线下载已落地（完整原文落盘后置 `pinned`，清除缓存经 `blob_retirements` 回收）；自动缓存淘汰器与按账号/文件夹的离线空间上限策略仍留待后续版本单独设计，当前保持默认关闭。
