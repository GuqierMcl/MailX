# 0007：有界只读 SQLite WAL 快照连接池（ReadServicePool）

状态：**Accepted**

## 背景

MailX 使用单文件本地 SQLite WAL 数据库（`mailx.sqlite3`）持久化账号、邮件头、全文索引（FTS5 `trigram`）、草稿、发送队列与整理状态（参见 [0002](0002-stack-and-storage.md) 与[存储、搜索与备份](../architecture/storage-search.md)）。

尽管 SQLite WAL 在存储引擎层原生支持「单写多读」（一个 `BEGIN IMMEDIATE` 写事务进行时，只读连接可并发读取已提交的一致 WAL 快照），此前 `MailxCore` 内所有读写调用共用同一把 `Arc<Mutex<AccountService>>` 与单条 `rusqlite::Connection`。当后台 IMAP / EWS / POP3 同步任务执行 `store_message_batch`（批量写入邮件头并同事务刷新 FTS5 `search_fts`）或后台补建索引持有该互斥锁时，前端的收件箱分页（`list_emails`）、全文搜索、目录未读徽标（`mail_folders` / `badge_count`）、Now 概览（`mail_overview`）和打开邮件详情（`get_email`）都会在应用层互斥锁上串行排队，导致同步高峰期 UI 列表与搜索尾延迟明显抬升。

## 决策

1. **单写入者 + 有界只读 WAL 快照池（`1 Writer + 4 Readers`）**
   - 保留原有 `Arc<Mutex<AccountService>>` 作为唯一写入服务，继续独占持有 `mailx.lock` 目录锁并串行化所有写事务、迁移与恢复逻辑。
   - 在 `MailxCore::open_with` 完成迁移与启动恢复后，初始化有界只读连接池 `ReadServicePool`（默认 4 个槽位，通过 `Mutex<Vec<AccountService>>` + `Condvar` 借出与归还，借出期间不持池互斥锁；调试构建附带同线程同池嵌套借出断言以防自死锁）。
   - 每次借出（`checkout`）立即执行缓存语句 `BEGIN DEFERRED`，归还（`ReadServiceGuard::drop`）统一执行 `ROLLBACK` 释放 WAL read-mark，确保单次多语句只读调用（如邮件详情+正文、草稿+附件、列表+标签/稍后处理）共享单一原子 WAL 快照而不会在并发写入期间出现跨语句读撕裂。
   - 每条只读连接设置 `busy_timeout = 5s`、`PRAGMA foreign_keys = ON`、`PRAGMA query_only = ON`、`PRAGMA temp_store = MEMORY`、`PRAGMA cache_size = -16000`（单连接有界 16 MiB 私有页缓存），并在非 Windows 平台最佳努力启用 `PRAGMA mmap_size = 268435456`（256 MiB 共享操作系统只读内存映射，避免 5 万封以上大库下并发 `pread` vnode 锁争用；Windows 保持 `mmap_size = 0` 以避免 `MapViewOfFile` 引发的截断冲突或不可捕获页错误闪退），从 SQLite VDBE 层拒绝任何意外的数据或 schema 修改，同时与主写入服务共享不可变 `BlobStore`、`SecretStore`、诊断回调、一次性异常去重集合（`reported_local_body_anomalies`）以及 OAuth 运行态内存表。

2. **无锁嵌套的惰性写修复回退（`NeedsWriteRepair`）**
   - `Storage::get_email` 包含两处罕见的一次性写修复分支：`body_retention = 'authoritative'` 底层 blob 损坏时标记 `body_failure = 'corrupt'`，以及旧版本（pre-v64）邮件首次打开时回填 `messages.list_unsubscribe`。
   - 只读快照路径（`prepare_email_read_snapshot` / `conversation_page_snapshot`）遇到上述两处分支时立即返回 `Ok(None)`，由 `MailxCore` **先释放只读槽位（`ReadServiceGuard`）**，再回退到主写入 `self.accounts()?` 完成一次性修复，严禁 `readers -> service` 锁嵌套。
   - 依赖主服务写锁或完整恢复上下文的 `accounts_list` / `get_account` 以及全部写接口继续走 `self.accounts()?`。

3. **确定性关闭生命周期**
   - `Closing::drop` 同时等待后台任务结束以及 `service` 与 `readers` 的额外强引用归零；且 `MailxCore` 将 `readers` 声明在 `service` 之前，确保 4 条只读连接在 `service` 仍持有 `mailx.lock` 期间先全部关闭，最后由主读写连接完成 WAL 收尾并释放目录锁，目录可被紧接着重新打开。

## 后果

- **收益**：在 5 万封邮件 + FTS5 `trigram` 索引且后台持续提交 `store_message_batch` 写事务的高争用基准下，UI 并发列表、全文检索与详情读取不再等待写锁，并发读吞吐与 P95 / P99 尾延迟显著改善，同时多条昂贵 FTS5 / 概览查询可跨 4 个只读槽位真正并行执行。
- **代价与边界**：每个打开的 `MailxCore` 实例额外维护 4 条本地 SQLite 连接句柄及各自的小型语句缓存；`PRAGMA query_only = ON` 保证了只读路径误调写语句会在测试与运行期立即暴露，而不会绕过单写入者不变量。
