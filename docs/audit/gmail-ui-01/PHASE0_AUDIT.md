# MAILX-GMAIL-UI-01 Phase 0 · 源码审计

状态：完成（审计对象为本次改动前的 `main` 工作树）。

## 1. 结论

Gmail 的 `[Gmail]` / `[Google Mail]` 容器是服务器 `LIST` 返回的真实 IMAP 文件夹（`\Noselect \HasChildren`），
已经以 `selectable = false`、`systemProtected = true` 的形式存在于 `Folder` 前端数据里。前端文件夹树只按
`folder.parentId` 建树，不知道 Provider；因此侧栏、图标栏账号菜单与“移动到文件夹”对话框都把它当成普通
可展开节点显示。

可以在**纯前端展示层**完成扁平化：建树前把“Gmail 命名空间容器”从展示分组里剔除，并把它的直接子节点
改挂到容器所在的位置（账号根）。`Folder` 对象本身不改写，`id` / `parentId` / `name` / `role` 保持原值，
所有后续 RPC（选择、同步、重命名、删除、移动、标记已读）都继续用真实 `folder.id`。

不需要、也没有改动 core / storage / database / IMAP LIST 代码（见 `IMPLEMENTATION_REPORT.md` 的文件清单）。

## 2. 涉及文件（源码审计）

| 文件 | 角色 |
| --- | --- |
| `frontend/src/features/mail/folder-tree.ts` | 展示树构建：`buildFolderTree`、`partitionFolderTree`、`countedUnread`、`countsUnread`、`folderMarkReadStats`、`findFolderNode`、`folderPathLabel`、`folderSubtreeHasInbox`、折叠/展开的本地存储（`loadCollapsed` / `loadExpanded`） |
| `frontend/src/features/mail/mail-sidebar.tsx` | 构建每账号的 `fullAccountTrees` 与 `partitionedTrees`；渲染账号树、已归档/已延后本机行、隐藏文件夹区、右键菜单、同级拖拽排序 |
| `frontend/src/features/mail/mail-rail.tsx` | 图标栏侧栏：账号下拉菜单同样用 `buildFolderTree` 列出完整文件夹树 |
| `frontend/src/features/mail/move-to-folder-dialog.tsx` | “移动到文件夹…”对话框：`buildFolderTree` + `flatten` 列出目标树（容器行作为标题，不可选） |
| `frontend/src/features/mail/workbench.tsx` | 调用 `MoveToFolderDialog`，持有 `accounts` 与 `moveEmail.picker.request` |
| `frontend/src/features/mail/folder-capabilities.ts` | `isGmailAccount(account)`：`imap.host` 精确等于 `imap.gmail.com` / `imap.googlemail.com`（与 core `providers::for_imap_host` 一致） |
| `frontend/src/features/mail/mailbox.ts` | `folderLabel(folder)`：inbox/sent/junk/trash 用统一名称，`drafts` / `archive` / `other` 用服务器名 |
| `frontend/src/features/mail/folder-dialogs.tsx` | 删除对话框按 `isGmailAccount` 选择 Gmail 的“移除标签”文案与 `moveToTrash` 策略（既有行为，未改） |
| `frontend/src/generated/accounts.ts` | `Folder` 类型（见 §4） |
| 其他 `buildFolderTree` 调用：`save-to-local-dialog.tsx`、`settings/local-folders-pane.tsx` | 只处理 `origin === 'local'` 的本机文件夹，与 Gmail 命名空间无关，未改 |

### 未改动的模块（任务约束）

`core/src/sync/folders.rs`（IMAP LIST → `FolderRecord`，角色与父子关系计算）、`core/src/storage/folders.rs`
（`system_protected` / `virtual_summary` 等标志、`folders` 表）、`core/src/providers/gmail.rs`（`[Gmail]`
保护命名空间）、数据库 schema 与迁移、同步/UID 逻辑、文件夹 CRUD 核心实现。它们的代码路径本次零改动。

## 3. 当前调用链（改造前）

```
core: folders list (LIST "" "*") + role/attributes  →  前端 Folder[] (folders_list / mailx://folders 事件)
        │
        ▼
frontend/src/features/mail/workbench.tsx  folders
        │
        ├── mail-sidebar.tsx
        │     ├─ fullAccountTrees    = buildFolderTree(accountFolders)            ← 账号未读合计、findFolderNode
        │     ├─ partitionedTrees    = partitionFolderTree(accountFolders)        ← 侧栏可见/隐藏树
        │     ├─ FolderItem 渲染     folderLabel(folder)、ROLE_ICONS[folder.role]
        │     │    ├─ 点击        → onSelect(folder) → mailbox { kind: 'folder', folder } → listEmails(folderId)
        │     │    ├─ 右键        → FolderContextMenu → onFolderAction(folder, 'rename'|'delete'|'newSubfolder'|…)
        │     │    └─ 拖拽排序    → useSortable(group = siblingGroupKey) → client.reorderFolders(accountId, parentId, ids)
        │     └─ 隐藏            → folder.hidden（持久化偏好）→ partitioned.hidden
        ├── mail-rail.tsx        = buildFolderTree(accountFolders)                  ← 图标栏账号菜单
        └── move-to-folder-dialog.tsx = flatten(buildFolderTree(accountFolders))      ← “移动到文件夹”
```

关键事实：

- 树**只**由 `folder.parentId` 决定（`buildFolderTree` / `partitionFolderTree` 里先建 `byParent`）。
  父级缺失的文件夹按根级处理（既有行为）。
- 侧栏隐藏（`folder.hidden`）由 `partitionFolderTree` 把整棵隐藏子树放进 `hidden`，不提升其子节点。
- 同级拖拽排序的 `siblingParentId` 来自**展示树**（根为 `null`，子级为父 `folder.id`），结束时
  `client.reorderFolders(accountId, parentId, nextIds)`。core 的 `reorder_folders`
  （`core/src/storage/folders.rs`）要求传入的 `folderIds` 全是该真实父级下的同级文件夹，否则
  `AppError::validation("folderIds")`。
- 右键菜单与所有操作都拿渲染时的 `folder` 对象，不拼路径；`renameFolder(folder.id)` /
  `deleteFolder(folder.id, strategy)` / `createFolder(accountId, name, parent?.id)` 都直接用真实 folder ID。

## 4. 数据结构（前端）

`Folder`（`frontend/src/generated/accounts.ts`，由 core `Folder` 生成）与本次相关的字段：

| 字段 | 语义 |
| --- | --- |
| `id` | 本地 folder ID，所有 RPC 用它 |
| `accountId` | 所属账号 |
| `parentId` | 真实父文件夹 ID（`null` 为根） |
| `name` | 展示名（服务器名解码后的最后一段；`[Gmail]` 容器就是 `[Gmail]`） |
| `role` | `inbox` / `drafts` / `sent` / `archive` / `junk` / `trash` / `other`（core 按 SPECIAL-USE 与常见名推断） |
| `selectable` | `false` 对应 IMAP `\Noselect` |
| `systemProtected` | 服务商受保护命名空间（Gmail `[Gmail]`）、虚拟汇总目录、特殊用途目录或 INBOX 为 `true` |
| `virtualSummary` | `\All` / `\Flagged` / `\Important` 等虚拟汇总目录 |
| `onDemandSync` | `\Flagged` / `\Important` 镜像目录 |
| `hidden` / `sortOrder` / `pinnedPosition` / `pinnedAlias` / `syncPaused` / `keepOffline` | 本地侧栏偏好 |

**没有** `remote_name` 与 IMAP `attributes` 数组：`remote_name` 只在 core / SQLite 内（`folders.remote_name`），
前端没有读写它的接口；`\Noselect` 已折算为 `selectable = false`，`\HasChildren` 在前端以
“当前文件夹列表里确有子文件夹（`parentId === 容器 id`）”判定（没有子项也就没有可提升的东西）。

`FolderNode = { folder, children, unreadWithChildren, junkUnread, countsKnown }`；
`PartitionedFolderTree = { visible, hidden, hiddenCount }`。

Gmail 账号在本机数据库里实际形态（`mailx.sqlite3`，`folders` 表）：

```
remote_name              name      role    selectable  attributes                     parent
INBOX                    INBOX     inbox   1           [\HasNoChildren]               —
[Gmail]                  [Gmail]   other   0           [\HasChildren, \Noselect]      —
[Gmail]/&g0l6Pw-         草稿      drafts  1           [\Drafts, \HasNoChildren]      [Gmail]
[Gmail]/&XfJT0ZCuTvY-    已发邮件  sent    1           [\Sent, \HasNoChildren]        [Gmail]
[Gmail]/&V4NXPpCuTvY-    垃圾邮件  junk    1           [\Junk, \HasNoChildren]        [Gmail]
[Gmail]/&XfJSIJZkkK5O9g- 已删除邮件 trash  1           [\Trash, \HasNoChildren]       [Gmail]
[Gmail]/&YkBnCZCuTvY-    所有邮件  other   1           [\All, \HasNoChildren]         [Gmail]
[Gmail]/&XfJSoGYfaAc-    已加星标  other   1           [\Flagged, \HasNoChildren]     [Gmail]
[Gmail]/&kc2JgQ-         重要      other   1           [\Important, \HasNoChildren]   [Gmail]
```

## 5. 改造位置（最小改动）

| 位置 | 改动 |
| --- | --- |
| `folder-tree.ts` | 新增 `FolderTreeOptions { flattenGmailNamespace }`、`isGmailNamespaceContainer(folder, children)`、`groupFoldersByDisplayParent(...)`、`siblingsShareStoredParent(nodes)`；`buildFolderTree` 与 `partitionFolderTree` 增加可选 `options` 参数，内部统一用 `groupFoldersByDisplayParent` 代替原来内联的 `byParent` 构建 |
| `mail-sidebar.tsx` | `fullAccountTrees` / `partitionedTrees` 传入 `{ flattenGmailNamespace: isGmailAccount(account) }`；根级与子级的 `siblingSortable` 增加 `siblingsShareStoredParent(...)` 守卫 |
| `mail-rail.tsx` | 账号菜单的 `buildFolderTree(own, { flattenGmailNamespace: isGmailAccount(account) })` |
| `move-to-folder-dialog.tsx` | 新增可选 prop `flattenGmailNamespace`，透传给 `buildFolderTree` |
| `workbench.tsx` | 用本次移动的目标账号计算 `isGmailAccount(...)` 传给对话框 |
| `folder-tree.test.ts` / `folder-operations.test.tsx` | 新增 11 个针对性用例（见 `TEST_REPORT.md`） |

`folderLabel`、`ROLE_ICONS`、`countedUnread` / `countsUnread`、`folderMarkReadStats`、右键菜单、
删除对话框、拖拽移动邮件等均不需要改。

## 6. 潜在回归风险与对策

1. **同级拖拽排序串组**：Gmail 根级展示把 `parentId = null` 的 INBOX 与 `parentId = [Gmail].id` 的子项
   混在同一列表。若仍允许排序，`reorderFolders(accountId, null, [混入子项])` 会被 core 以
   `validation("folderIds")` 拒绝。对策：列表里各节点的真实 `parentId` 不一致时不提供同级拖拽
   （`siblingsShareStoredParent`，测试 `stops sibling drag sorting for a list that mixes stored parents`）。
   代价：Gmail 账号根级拖拽排序不可用（之前可以在 INBOX 与 `[Gmail]` 两个节点间排序）。
2. **旧数据里用户曾隐藏 `[Gmail]` 容器**：扁平化后容器不再显示，容器自身的 `hidden` 标记不再影响其子项；
   子项各自的 `hidden` 生效（测试 `hides only a hidden lifted folder and its own subtree`）。
3. **`folderPathLabel` 仍给出 `[Gmail] / 草稿`**：它走真实 `parentId` 链（`foldersById` 含原始 folder），
   只用于提示/辅助信息，符合“辅助信息可展示完整路径”。
4. **未读数与 `countsKnown`**：`unreadWithChildren` 由子节点重新计算；`countsUnread` 已排除
   junk/trash/drafts/sent 与 `virtualSummary`，测试断言扁平前后账号未读合计一致。
5. **“移动到文件夹”过滤器**：`move-to-folder-dialog` 里
   `.filter(({ folder }) => targets.has(folder.id) || accountFolders.some(child => child.parentId === folder.id))`
   依据真实 `parentId` 找“只有容器的标题行”；扁平后 `[Gmail]` 不再在树里，子项直接用 `targets.has` 保留。
6. **非 Gmail 账号与普通 `\Noselect` 容器**：只有调用方显式传 `flattenGmailNamespace` 才生效；条件同时要求
   `systemProtected`、不可选、名称匹配、有子文件夹。测试覆盖“普通 Noselect 容器保留原层级”“同名但
   未受保护的 [Gmail] 容器不隐藏”“可选的 [Gmail] 文件夹不隐藏”。
7. **`Folder` 对象不变性**：`groupFoldersByDisplayParent` 只建新 Map，不改写 folder；树节点返回同一个
   `folder` 引用。UI 侧测试用 `JSON.stringify(folders)` 前后相等断言无改写。

## 7. 范围外、不建议本次做的事

- 不改 core 的 `interpret` / `folders` 表（例如把 `[Gmail]` 的 `parent_id` 置空）。那会重写父子关系与
  迁移存量数据，正是任务明确禁止的事。
- 不改 Gmail `virtualSummary`（所有邮件/已加星标/重要）的展示策略：本次只去掉容器这一层。
