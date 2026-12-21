# 移动邮件到文件夹

状态：第一期 **Implemented**（自动测试覆盖，真实服务商与三平台未验证，验收见[验证指引](../development/validation.md#mail-move-validation)）；本地直通移动（Phase 4 T10）**Implemented**（自动测试覆盖）；POP3 从本机「已删除」恢复（Phase 4 T12）**Implemented**（自动测试覆盖）；第二、三期 **Planned**。本页描述把邮件移到同一账号另一个文件夹的行为、数据模型与验收要求。删除、本机归档的现有行为见[邮件同步](mail-sync.md#已实现删除邮件自动测试覆盖经-macos-用户手测)。

## 1. 目标与范围

第一期解决两件事：用户可以把邮件移到任意服务器文件夹；移到“已删除”的邮件可以移回收件箱（过了删除的撤销时间也可以）。

第一期包含：

- IMAP、Exchange（EWS）与 Microsoft Graph 账号，同一账号、同一邮箱来源内的移动；单封与多选（每次最多 500 封，与删除一致）。IMAP 走 `UID MOVE` 或 `UID COPY` + `UID STORE` + `UID EXPUNGE`，EWS 走 SOAP `MoveItem`（并用返回的新 `ItemId` 经 `ews_assign` 原地改键），Microsoft Graph 走 `POST /me/messages/{id}/move`。
- 点“移动”后邮件**立即显示在目标文件夹**，并保留本地身份：已下载的正文、附件信息、翻译、摘要、待办和会话归属都不丢。
- 5 秒撤销窗口，到期后由写回任务在服务器执行。
- 入口：右键菜单、多选标题栏、阅读区工具栏的“移动到…”，快捷键 `V`；“已删除”中的邮件（单封与多选）另有“移回收件箱”。POP3 账号的这条入口走第 5.7 节的恢复路径；本机容器没有收件箱，不提供它。
- MCP 可将同账号、同源文件夹的邮件移到普通 IMAP 文件夹，包括服务器端归档文件夹。具体参数和结果核对见[整理工具说明](mail-organize-tools.md#移至服务器文件夹)。

后续范围见第 12 节分期：跨账号移动、服务器执行后再撤销（“移回原文件夹”）、拖到侧栏和 Gmail 专用规则。

## 2. 参考做法

调研了 Thunderbird 桌面版（comm-central `nsImapMailFolder.cpp`、`nsImapUndoTxn.cpp`）、Thunderbird for Android / K-9（`MessagingController.kt`、`UidCopyResponse.kt`）与 FairEmail（`EntityOperation.java`、`Core.java`）：

- 服务器命令三家一致：有 `MOVE` 用 `UID MOVE`，否则 `COPY` + `\Deleted` + `EXPUNGE`。
- 本地都是先生效：Thunderbird 在目标文件夹插入临时记录，同步拿到真实邮件后按 Message-ID **改键而不替换**；K-9 直接把本地记录移到目标文件夹，再用 `COPYUID` 改写 UID；FairEmail 隐藏原邮件、在目标插入无 UID 的副本，执行后在目标按 Message-ID 搜索新 UID。
- Thunderbird 支持服务器执行后撤销：先按 `COPYUID`，没有时按 Message-ID 找回目标中的邮件再移回。

MailX 采用 K-9 的“移动本地记录、用 `COPYUID` 改写位置”为主路径，FairEmail 的“在目标按 Message-ID 搜索”为兜底，但收紧搜索条件（第 5.3 节）。与 Thunderbird 不同，MailX 在缺少 `UIDPLUS` 时**仍不发送普通 `EXPUNGE`**。

## 3. 用户可见行为

1. 用户在列表、阅读区或多选栏选“移动到…”（或按 `V`），弹出文件夹选择器：顶部是该账号最近用过的目标（最多 3 个），下面是可搜索的文件夹树；方向键选择，回车确认，`Esc` 关闭。
2. 确认后邮件立刻从当前列表消失并出现在目标文件夹；侧栏两个文件夹的未读数随之变化。Toast：“已移到「目标」”，带“撤销”，在撤销期限到时关闭。
3. 撤销期限内点“撤销”，邮件回到原文件夹，什么都没发生过。
4. 期限过后写回任务在服务器上移动。成功后用户感受不到变化（邮件本来就已显示在目标中）。
5. 服务器无法完成时（能力不足、文件夹变了、多次被拒），邮件回到原文件夹，并提示“有 N 封邮件没能移动，已放回原处”。
6. 在“已删除”中，邮件的右键菜单和阅读区工具栏有“移回收件箱”（多选栏同样提供），等于移动到该账号的收件箱；POP3 账号走专门的恢复路径（5.7），邮件保留原日期显示在收件箱，列表只刷新、不自动跳转。若服务器上已经没有这封邮件的副本，提示保留在本机。

**本机容器没有收件箱。** 本机容器的结构性文件夹只有「已删除」，用户自建文件夹都是普通文件夹，因此本机容器里的邮件没有“移回收件箱”这个动作，也不为它新建收件箱：从本机「已删除」找回邮件用“移动到…”，目标可以是任意本机文件夹。本机账号的邮件从不属于某个服务器，也就没有“恢复服务器关联”可言。

可选目标：同一账号中可选择（selectable）的文件夹，排除当前所在文件夹和“草稿”角色文件夹。不能移动：本机已发送副本、草稿文件夹中的邮件、正在删除或正在移动的邮件。

## 4. 数据模型

新增迁移 `message_moves`（编号以实现时 `core/src/storage/migrations.rs` 为准，并记入[数据库迁移文档](database-migrations.md)）：

```sql
-- 用户请求、尚未在服务器上完成的移动。一行让邮件立即显示在目标文件夹；
-- started = 0 时可撤销。成功后行被删除，messages 行改写到目标位置；
-- 最终失败时行被删除，邮件回到原文件夹。
CREATE TABLE message_moves (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    batch_id TEXT NOT NULL,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    uid_validity INTEGER NOT NULL CHECK (uid_validity >= 0),
    uid INTEGER NOT NULL CHECK (uid > 0),
    target_folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    -- 首次执行前读取的目标文件夹 UIDVALIDITY / UIDNEXT，用于兜底搜索与重试。
    target_uid_validity INTEGER,
    target_uid_next INTEGER,
    due_at TEXT NOT NULL,
    started INTEGER NOT NULL DEFAULT 0 CHECK (started IN (0, 1)),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    created_at TEXT NOT NULL
) STRICT;

CREATE INDEX message_moves_account_due ON message_moves(account_id, due_at);
CREATE INDEX message_moves_batch ON message_moves(batch_id);
CREATE INDEX message_moves_target ON message_moves(target_folder_id);
```

`messages` 表结构不变。移动期间 `messages` 行仍记录服务器上的**原位置**（`folder_id`、`uid_validity`、`uid`），这样源文件夹同步不会把它当新邮件重抓，写回也知道该对哪个 UID 下命令。“显示在哪个文件夹”由 `message_moves` 决定（第 6 节）。

不复用 `message_deletions`：删除有永久删除分支和独立的结果事件，第一期不改变删除行为。两者的服务器执行代码共用（第 5 节）。

## 5. 生命周期与服务器执行

```
schedule ──(撤销)──> 取消，行删除
   │ due_at 到期
claim(started=1) ──> 服务器执行 ──> 改键落地，行删除
                          │
                          ├─ 被拒：attempts+1，达到上限 ──> 退回原文件夹
                          └─ 不可能执行 ──> 立即退回原文件夹
```

### 5.1 安排（`schedule_move`）

一个事务内：校验每封邮件可见、不在删除或移动中、来自游标认可的 UID 世代；目标属于同一账号和来源、可选、不是当前文件夹、不是草稿角色；源文件夹不是草稿角色。插入 `message_moves`；未读邮件从源文件夹 `unread_count` 减 1、目标加 1（只对已知计数）。入参语义同删除：去重后 1–500 个，`partial` 为 true 时跳过不可处理的邮件并返回 `skippedIds`。

### 5.2 领取与执行

写回任务每轮顺序：已读 / 星标 → 移动 → 删除。领取规则与删除相同（到期或此前已领取；源文件夹、目标文件夹或世代已变化的行直接退回）。

按（源文件夹、源 UIDVALIDITY、目标文件夹）分组执行：

1. 能力检查：既无 `MOVE` 又无 `UIDPLUS` 时不碰服务器，整组退回。
2. 首次执行时 `EXAMINE` 目标，把 UIDVALIDITY 与 UIDNEXT 写入 `target_uid_validity` / `target_uid_next` 后再下命令；重试沿用已保存的值，不重新读取。
3. `SELECT` 源文件夹，核对 UIDVALIDITY 与只读状态（同删除）。重试的行先 `UID SEARCH UID` 确认哪些还在源中：已不在的视为上次已移动，直接进入 5.3，不再下命令。
4. 有 `MOVE` 用 `UID MOVE`；否则 `UID COPY` + `UID STORE +FLAGS.SILENT (\Deleted)` + `UID EXPUNGE`。
5. 从命令响应读取 `COPYUID`：`MOVE` 的在未加标签的 `OK` 响应中（RFC 6851），`COPY` 的在带标签的完成响应中（RFC 4315）。`Session::checked_command` 两处都读取，`uid_move` / `uid_copy` 返回 `CopyUid`。

### 5.3 确定新 UID

对每封邮件按顺序尝试：

1. **`COPYUID`**：源 UID 集合与目标 UID 集合按顺序一一对应；目标 UIDVALIDITY 必须等于第 2 步保存的值。
2. **兜底搜索**：邮件有 `Message-ID` 头且保存了 `target_uid_next` 时，`EXAMINE` 目标并执行 `UID SEARCH UID <target_uid_next>:* HEADER Message-ID "<值>"`。**恰好一个结果**才采用；零个或多个都不猜。
3. 都不成立：按删除的方式处理，源记录变为 `deleted` 墓碑，等目标同步把邮件作为新记录带回（与当前删除到 Trash 的行为相同，本机缓存不随之迁移）。

UID 下界只用移动前记录的 `UIDNEXT`，因此不会认领移动前就在目标里、恰好同一 Message-ID 的邮件。这符合[同步设计](mail-sync.md#4-本地变更与恢复写操作为后续设计)中“不按 Message-ID 猜测重放”的原则：这里只用于在确定范围内识别刚由本次命令产生的邮件。

### 5.4 改键落地（`finish_moves`）

一个事务内，对每封确定了新 UID 的邮件：

1. 目标文件夹的游标必须存在，且 UIDVALIDITY 等于目标 UIDVALIDITY；否则按 5.3 第 3 步处理。
2. 若目标位置 `(target_folder_id, uidvalidity, new_uid)` 已有记录（目标同步抢先抓到了这封邮件），删除那条新记录（级联清理其缓存与索引）。
3. `UPDATE messages SET folder_id = 目标, uid_validity = 目标, uid = 新 UID`，本地 id 不变。
4. 删除 `message_moves` 行；刷新该邮件的搜索索引行。
5. 目标是收件箱角色时，删除该邮件的本机归档记录，保证移回收件箱的邮件可见。

落地后，唤醒该账号的头部同步刷新两个文件夹的计数。改键后的 UID 已在目标中“缓存为存在”，目标同步不会再把它当作新邮件抓取，也不会触发新邮件通知。

### 5.5 失败与重启

- 服务器拒绝按次计数，达到上限（与删除相同，5 次）后退回；网络、认证失败不计次，邮件保持在目标显示，直到能连上。
- 应用退出时未执行的行保留，重启后照常执行。已开始但未落地的行重启后重新执行：源 UID 若已不存在，`UID MOVE` 不产生 `COPYUID`，此时 5.3 的兜底搜索使用已保存的 `target_uid_next`，仍能找回新 UID。
- 退回时恢复未读数（目标减 1、源加 1）。

### 5.6 本地直通移动（本地文件夹）

目标是同一账号的本地文件夹（`folders.origin = 'local'`：本机容器的文件夹，或 POP3 账号预置的本地「已发送」「已删除」）时没有服务器可等，也不进入 `message_moves`：

1. 只允许拥有本地文件夹的账号（POP3、本机容器）把邮件移入本地文件夹；IMAP / Exchange 账号的目标为本地文件夹时返回 `unsupported`。
2. 在同一事务内校验邮件可见、属于同一账号和来源、不在删除或移动中、不在草稿中、不在目标里。
3. 从目标文件夹 `folder_seq` 分配新 `uid`（`uid_validity = 1`），`UPDATE messages SET folder_id, uid_validity, uid`，`messages.id` 不变；`message_bodies`、`message_parts`、`conversation_id` 与 `search_docs` 都不重建。
4. `sync_link_state` 由 `linked` 改为 `detached`：这一行不再指向服务器上的副本；`local_only` 保持不变。POP3 邮件移入本地「已删除」时，同时在该邮件的 `pop3_uidl_state` 行写入 `deleted_locally_at`，供删服策略使用。
5. 离开或进入收件箱时清除本机归档记录；目标不是收件箱时清除孤立的延后记录。
6. 两个文件夹的计数在同一事务内按各自的 `messages` 行重算；不转移未读数，因为它们本来就来自行本身。

不做的事：没有撤销窗口（邮件已落到最终位置，无法凭服务器状态还原），不产生 `mailx://moves` 事件，不唤醒任何 worker。接口返回 `EmailMove.undoable = false`，`undoUntil` 为执行时刻。

此后该 POP3 账号再次同步时，服务器仍列出原 UIDL：账本里这一行仍是 `fetched` 且 `message_id` 指向已移动的行，因此不会重抓。把邮件移入本地 Trash 后账本还带 `deleted_locally_at`，删服策略（T9）据此决定是否发 `DELE`。

### 5.7 POP3 从本机「已删除」恢复（Phase 4 T12）

POP3 没有服务器文件夹，也没有服务器移动；它的远端 Inbox 是唯一服务器文件夹，本地「已发送」「已删除」都在本机。因此“移回收件箱”不能走服务器路径，也不能算普通本地移动（目标 `origin = 'remote'`）。做法是在 `schedule_move` 里单独放行一条恢复路径，同样不进入 `message_moves`、不唤醒 worker：

1. 只对 POP3 账号、目标为该账号远端 Inbox 的请求生效；POP3 的任何其它远端目标、IMAP / Exchange 的本地文件夹仍按原规则返回 `unsupported`。
2. 其余校验与本地直通相同：邮件可见、同一账号和来源、不在删除或移动中、不在草稿中、不在目标里；跨账号为 `validation`，不可见为 `notFound`。
3. 从 Inbox 的 `folder_seq` 分配新 `uid`（`uid_validity = 1`），`messages.id` 与 `folder_id` 改写，`message_bodies`、`message_parts`、`conversation_id`、`search_docs` 都不重建；清除本机归档与孤立的延后记录；两个文件夹按各自的行重算计数。邮件保留原 `received_at`，因此按时间排序回到它原本的位置。
4. 账本决定与服务器的关联状态（`pop3_uidl_state` 中 `message_id` 指向该邮件的行）：
   - 行处于 `seen` / `fetched` / `body_skipped`：服务器仍列出该 UIDL，清空 `deleted_locally_at`，`sync_link_state` 改回 `linked`。该 UIDL 仍在账本的已知集合里，本轮与后续同步都不会重复下载，也不会产生第二条记录。
   - 行处于 `delete_pending`：撤回本地删联动产生的 `DELE` 意图，回退为 `fetched`，`delete_issued_at` 清空，`sync_link_state` 改回 `linked`。账号自身选择的删服策略（`deleteAfterFetch` / `deleteAfterDays`）是用户的决定，下一轮领取仍会按它把邮件放回 `delete_pending`。
   - 行处于 `delete_issued` / `deleted` / `gone`，或已无账本行：服务器上没有副本可再指向。邮件仍回到 Inbox，但 `sync_link_state` 保持 `detached`，只保留在本机；接口在 `EmailMove.serverCopiesGone` 中给出数量，前端提示“服务器上已没有副本，只保留在本机”。不用 `local_only`：那是导入与本机副本的标记，会让邮件失去删除、星标等服务器邮件的操作。
5. 不做撤销：邮件已落到最终位置，没有服务器状态可以还原；接口返回 `undoable = false`。恢复成功后前端只刷新列表，给一条轻提示“已移回收件箱”，保留邮件原日期，不自动跳转定位。

## 6. 本地显示

移动中的邮件按目标文件夹显示。`emails_list` 与 `emails_select` 的普通分支排除移动中的邮件（`NOT_MOVING`），另加一个 `MOVING_MESSAGES` 分支：从 `message_moves` 连接目标文件夹做范围过滤，`folder_sync_cursors` 仍按源 `m.folder_id`、`m.uid_validity` 连接，确保源世代失效时邮件照常隐藏。摘要中的 `folderId` 输出目标文件夹（`shown_folder!`），详情因此一致。移动中的邮件不参与发件人聚合行；它们只存在几秒，落地后回到普通分支。“此刻”页的统计与会话中的角色判断仍按源文件夹，这几秒内的差异可以接受。

另外核对过、不经过列表查询的地方：

- `storage/folders.rs` 的已归档计数：按源位置计算，几秒后落地即一致；
- `storage/messages.rs` 中 `update_folder_counts` 的“有待写变更时不覆盖未读数”判断：源或目标有移动中的未读邮件时，不用服务器计数覆盖本地未读数；
- `storage/flag_changes.rs`：移动中的邮件的已读 / 星标变更等落地后再写回；
- 头部同步的 `mark_deleted`：跳过移动中的邮件；
- `storage/archives.rs`、`storage/deletions.rs`：正在移动的邮件不能被归档或删除；已发送副本对账不排除移动中的邮件，按源位置照常进行；
- 正文下载身份（`BODY_IDENTITY`）：移动未执行前仍从源位置下载；执行后、落地前下载会因身份不符被丢弃，用户重试即可。

## 7. 与其他功能的交互

| 功能 | 规则 |
| --- | --- |
| 已读 / 星标 | 移动中仍可改，变更照常记入 `flag_changes`，未读数按目标文件夹增减；写回任务跳过正在移动的邮件，有邮件落地的一轮结束后立即再跑一轮，对新位置写回。 |
| 删除 | 正在移动的邮件不能删除，也不能再次移动（按不可处理的邮件返回 `notFound`，partial 时跳过）。 |
| 本机归档 | 正在移动的邮件不能归档；移入收件箱时清除归档记录（5.4）。 |
| 新邮件通知 | 改键落地不是新到达，不通知；目标同步在落地前先存下的副本（Message-ID 与已开始的移动相同）也不通知；落到 5.3 第 3 步时，目标同步按现有规则处理。 |
| 头部同步 | 源文件夹同步时，移动中邮件的 UID 仍是缓存中的“存在”；服务器执行后源 UID 消失，标记删除时跳过有 `message_moves` 行的邮件，由写回负责落地。 |
| 会话 | `conversation_id` 不变。 |
| 草稿 | 草稿引用的原邮件（`source_email_id`）id 不变；5.4 第 2 步删除的抢先记录若被草稿引用，按现有外键置空。 |
| 账号删除 / 换来源 | 外键级联删除移动行；领取时来源不符的行退回。 |

## 8. 接口

均只开放给主窗口，结构与删除对齐：

- `moveEmails(emailIds, targetFolderId, partial?)` → `emails_move`，`{ emailIds, targetFolderId, partial }`，返回 `EmailMove { batchId, undoUntil, undoable, serverCopiesGone, skippedIds }`。
- `undoMove(batchId)` → `emails_undo_move`，`{ batchId }`；已开始返回 `alreadyMoving`（新增错误码），已完成或已退回返回 `notFound`。
- 事件 `mailx://moves`：`MessagesMoved { accountId, moved, givenBack }`，前端刷新列表与侧栏，`givenBack > 0` 时提示。
- 错误：目标不属于同一账号、不可选、是草稿或就是当前文件夹 → `validation`；邮件不可见、已在删除或移动中 → `notFound`（非 partial）；Exchange 账号 → `unsupported`。

MCP 的 `mail_move` 复用该移动队列，限制同账号、同源文件夹和普通 IMAP 文件夹。权限、参数与回读方式见[邮件整理工具](mail-organize-tools.md#移至服务器文件夹)。

## 9. 前端

- 文件夹选择器为自有浮层组件，样式与命令面板一致；文件夹树复用侧栏数据，只列出可选目标，显示层级缩进与角色图标。最近目标按账号存本机（`localStorage`），只存文件夹 id。
- 快捷键 `V`（单键快捷键，受“单键快捷键”设置控制，写信区内不触发），加入快捷键列表与帮助。
- 多选时，所选邮件来自多个账号则“移动到…”不可用，悬停说明“只能移动同一账号的邮件”。
- 撤销 Toast、退回提示与错误提示遵循[错误提示规范](ui-design.md#错误提示)；界面文字中英文同步，按简短直白的原则写。
- “移到收件箱”的轻提示是“已移回收件箱”；有邮件在服务器上已无副本时，同一条提示补一句“N 封在服务器上已没有副本，只保留在本机”。
- 本机容器的“已删除”只给“移动到…”，不给“移回收件箱”：本机容器没有收件箱（第 3 节）。
- 移动后若当前打开的邮件被移走，阅读区与删除一样切到下一封。

## 10. 服务商兼容

- 能力判断只看 `MOVE` / `UIDPLUS` 能力，不按品牌分支。
- Gmail：IMAP 中文件夹是标签，`MOVE` 等于换标签。从“所有邮件”移出时，Gmail 只是加标签，源中仍有这封邮件；MailX 改键后源同步会把它重新抓回来，结果与服务器一致。是否需要专门规则，待真实账号验证后按[服务商兼容层](provider-compatibility.md)决定。
- 国内服务商（QQ、网易、139、新浪等）的 `MOVE` / `UIDPLUS` / `COPYUID` 支持情况未知，需逐家实测并记入验证指引。

## 11. 测试清单

存储层：

- 安排后邮件在目标可见、源不可见；未读数两边同时变化；撤销恢复原状。
- 校验：跨账号、草稿、当前文件夹、不可选目标、本机已发送副本、正在删除 / 移动的邮件、旧世代；partial 跳过。
- 落地改键：本地 id、正文缓存、翻译、摘要、待办、会话保持；目标已有抢先记录时被替换；目标为收件箱时清除归档记录。
- 退回：次数上限、不可执行、文件夹消失、世代变化；未读数恢复。
- 源同步不把移动中邮件标为删除；目标同步不把改键后的邮件当新邮件。

写回（模拟 IMAP 服务器，沿用 `writeback.rs` 现有测试方式）：

- `MOVE` + `COPYUID`（未加标签的 `OK`）、`COPY` + `UIDPLUS` + `COPYUID`（带标签的完成响应）、只有 `MOVE` 无 `COPYUID` 时的兜底搜索（恰好一个 / 零个 / 多个结果）、两者都没有时不发命令。
- 从不发送普通 `EXPUNGE`；重启后重试使用已保存的 `UIDNEXT`。
- 移动中的已读 / 星标在落地后写到新位置。

前端：选择器的键盘操作与过滤、`V` 快捷键、多账号多选禁用、撤销 Toast、退回提示、“移回收件箱”入口只在“已删除”中出现（单封与多选）；POP3 恢复：单封与批量都落到远端 Inbox、恢复提示、服务器已无副本时的说明、本机容器不显示该入口。

手测（写进验证指引的验收清单）：至少一个支持 `MOVE` + `UIDPLUS` 的服务商与一个国内服务商；移动、撤销、移回收件箱、离线移动后联网、移动过程中退出再启动；POP3 账号的本地 Trash → 收件箱恢复（含 `keepForever` 与本地删联动两种策略），并确认下一轮同步不重复拉取。

## 12. 分期

| 期 | 内容 |
| --- | --- |
| 第一期（本稿） | 第 1–11 节。 |
| 第二期 | 服务器执行后的撤销与“移回原文件夹”（记录原文件夹，按新 UID 移回）；删除到“已删除”改走同一流程以保留本地身份；Exchange `MoveItem`（已实现，同邮箱内返回新 ItemId）。 |
| 第三期 | 拖到侧栏文件夹与顶部视图（已实现：整张邮件行与头像均可拖拽，仅排除右上角快捷操作按钮；拖动时临时展开可放置的源账号与本地文件夹并在松手后无痕恢复，悬停「更多」或折叠父文件夹亦临时展开；支持单封与多选拖入同账号服务器目录、置顶目录、本机容器互移、顶部及单账号「收件箱 / 已删除 / 垃圾邮件 / 归档 / 星标」与「标签」、POP3 废纸篓拖回收件箱，以及在线账号拖入本地文件夹安全复制归档；跨在线账号禁放）、Gmail 兼容规则、跨账号移动（复制 + 删除）。 |

## 13. 需同步更新的文档

[应用接口](../contracts/app-api.md)（新命令、事件与错误码）、[邮件同步](mail-sync.md)（移动小节与第 4 节）、[数据库迁移](database-migrations.md)、[实施路线图](../roadmap/README.md)、[验证指引](../development/validation.md)、中英文用户指南（`docs/guides/zh-CN/`、`docs/guides/en/` 中阅读与整理相关页面，删除“尚不支持移动到任意服务器文件夹”）、`CHANGELOG.md` 的 `[Unreleased]`。
