# MAILX-GMAIL-UI-01 · 实施报告

## 1. 结论

Gmail 账号侧栏不再出现 `[Gmail]` / `[Google Mail]` 容器：`buildFolderTree` / `partitionFolderTree` 增加了
一个仅影响展示层的 `flattenGmailNamespace` 选项，隐藏该容器并把其直接子节点提升到容器所在的位置（账号根）。
`Folder` 对象（`id`、`parentId`、`name`、`role`、`selectable`、`systemProtected`、`virtualSummary`…）完全不变，
`parentId` 仍指向真实的 `[Gmail]` 容器行；没有任何数据库、迁移、LIST 解析或同步代码改动。

改动文件（共 8 个，全部为前端 + 文档）：

```
docs/architecture/ui-design.md                     |   1 +     侧栏规范补充 Gmail 命名空间扁平化说明
frontend/src/features/mail/folder-tree.ts          |  98 +-   展示树：选项、识别、分组、拖拽守卫
frontend/src/features/mail/folder-tree.test.ts     | 117 +-   10 个展示树/隐藏/同名/稳定性用例
frontend/src/features/mail/mail-sidebar.tsx        |  16 +-   账号树传入 Gmail 选项 + 排序守卫
frontend/src/features/mail/mail-rail.tsx           |   3 +-   图标栏账号菜单传入选项
frontend/src/features/mail/move-to-folder-dialog.tsx |  6 +-  新增 flattenGmailNamespace prop
frontend/src/features/mail/workbench.tsx           |   3 +-   为移动对话框计算 Gmail 标记
frontend/src/features/mail/folder-operations.test.tsx | 92 +-  更新既有用例 + 3 个侧栏/对话框用例
```

## 2. Gmail 虚拟容器识别（Phase 1）

`frontend/src/features/mail/folder-tree.ts`：

```ts
export type FolderTreeOptions = { flattenGmailNamespace?: boolean }

const GMAIL_NAMESPACE_NAMES: ReadonlySet<string> = new Set(['[gmail]', '[google mail]'])

export function isGmailNamespaceContainer(folder: Folder, children: readonly Folder[]): boolean {
  return !folder.selectable                         // \Noselect
    && Boolean(folder.systemProtected)              // 受保护的 Gmail 命名空间
    && GMAIL_NAMESPACE_NAMES.has(folder.name.trim().toLowerCase())  // [Gmail] / [Google Mail]
    && children.length > 0                          // \HasChildren（列表里确有直接子文件夹）
}
```

- **Provider 判定不在名字里猜**：调用方用既有 `isGmailAccount(account)`
  （`folder-capabilities.ts`，比对 `imap.host` 是否精确等于 `imap.gmail.com` / `imap.googlemail.com`，
  与 core `providers::for_imap_host` 的 Gmail 命名空间判定一致）计算布尔值并通过 `flattenGmailNamespace`
  传入；其他账号不会得到该选项。
- 四个条件缺一不可：仅名称是 `[Gmail]` 但未受保护（`systemProtected: false`）→ 不隐藏；可选的 `[Gmail]`
  → 不隐藏；没有子文件夹 → 不隐藏（也无从提升）；普通 `\Noselect` 容器名不是这两个 → 不隐藏。
- 前端 `Folder` DTO 没有原始 IMAP `attributes` 数组（`\Noselect` 已折算为 `selectable = false`），
  `\HasChildren` 以“当前列表中确有 `parentId === 容器 id` 的子文件夹”作为等价判定。

## 3. Display Folder Tree（Phase 2）

`groupFoldersByDisplayParent(folders, flattenGmailNamespace)` 取代了 `partitionFolderTree` 与
`buildFolderTree` 里各写一遍的 `byParent` 构建：

1. 先按既有规则算“存储父级”：`folder.parentId` 且该 id 在本列表里，否则视为根（原有行为）。
2. 当 `flattenGmailNamespace` 为真，找出所有 `isGmailNamespaceContainer(folder, children)` 的容器 id。
3. 建展示分组 `byParent`：
   - 容器本身**不加入**任何分组（从展示树消失）；
   - 其他文件夹的展示父级 = 存储父级；若其父级是已扁平化的容器（可嵌套，循环保护），上溯到容器的父级。
4. 树节点仍返回**同一个 `folder` 对象**（`node.folder === 原对象`）：`id`、`parentId`、`name`、`role`、
   `selectable`、`flags` 全部保持存储值；同步/选择/操作继续走真实 `folder.id`。

`partitionFolderTree` 的隐藏逻辑不变：隐藏一个被提升的子文件夹时，只把它（连同它自己的真实子树）放进
`hidden`，其他 Gmail 子文件夹仍留在 `visible`（测试覆盖）。

## 4. 交互与边界（Phase 3/4）

| 场景 | 行为 |
| --- | --- |
| Gmail 标准账号 | `[Gmail]` 隐藏，7 个子文件夹（草稿 / 已发送 / 垃圾邮件 / 已删除 / 所有邮件 / 已加星标 / 重要）按角色与名称排序显示在账号根 |
| `[Google Mail]` 命名空间 | 同样的条件与行为 |
| 普通 IMAP 的 `\Noselect` 容器 | 保持原有层级（不传选项，或名称不匹配/非 Gmail 时都不动） |
| `[Gmail]/Project` 这类用户目录 | 容器去掉后 `Project` 直接显示，folder ID 与 `parentId` 不变 |
| 同名文件夹（根级 `Project` 与 `[Gmail]/Project`） | 两个独立节点，按各自 `id` 区分，不合并、不覆盖 |
| 隐藏一个被提升的子文件夹 | 仅隐藏它与其子树；其余 Gmail 系统文件夹不受影响 |
| 服务器目录刷新 / 重新 LIST | 相同的输入得到相同的展示树（纯函数，无缓存状态） |
| 右键菜单 | `[Gmail]` 不再渲染，因此没有针对容器的任何菜单；子文件夹菜单正常，所有动作使用真实 `folder.id` |
| 重命名 / 删除 | `client.renameFolder(folder.id, …)` / `client.deleteFolder(folder.id, strategy)`；Gmail 仍走既有的“移除标签 / moveToTrash”文案与策略 |
| 选择与邮件列表 | `onSelect(folder)` 传入原 `folder` 对象 → `mailbox { kind: 'folder', folder }` → 列表用 `folder.id` 拉取，`remote_name` 只在 core 内使用 |
| 同级拖拽排序 | 展示列表内各节点真实 `parentId` 不一致时不提供拖拽（`siblingsShareStoredParent`），避免 `reorderFolders(accountId, null, …)` 把 `[Gmail]` 子项当根级同级而被 core 拒绝；普通账号/普通子列表行为不变 |
| 图标栏（`mail-rail`）账号菜单 | 同样用 `flattenGmailNamespace` 构建树，菜单与完整侧栏一致 |
| “移动到文件夹”对话框 | 新增可选 prop `flattenGmailNamespace`（`workbench.tsx` 按目标账号 `isGmailAccount(...)` 传入）；容器行消失，目标子项作为根级行显示 |
| 其他 `buildFolderTree` 调用 | `save-to-local-dialog.tsx` / `settings/local-folders-pane.tsx` 仅处理本地文件夹，未改 |

### 辅助信息

`folderPathLabel(folder, foldersById)` 走真实 `parentId` 链，仍会给出 `[Gmail] / 草稿`；它只出现在隐藏文件夹
与置顶文件夹的 tooltip 等辅助位置（任务允许“如有必要，在辅助信息中展示完整路径”）。

## 5. 修改前后 UI 结构对比

修改前（Gmail 账号侧栏）：

```
谷歌
├─ 收件箱
├─ 已归档
└─ [Gmail]                       (Noselect 容器，可展开)
   ├─ 草稿
   ├─ 已发送
   ├─ 垃圾邮件
   ├─ 已删除
   ├─ 所有邮件
   ├─ 已加星标
   └─ 重要
```

修改后：

```
谷歌
├─ 收件箱
├─ 已归档
├─ 草稿
├─ 已发送
├─ 垃圾邮件
├─ 已删除
├─ 所有邮件
├─ 已加星标
└─ 重要
```

其他账号（IMAP 的 `\Noselect` 容器、非 Gmail 文件夹）原样不变；本地“已归档 / 已延后”行仍紧跟收件箱。

## 6. 数据库与数据不变性验证

| 验收项 | 结果 |
| --- | --- |
| SQLite `folders` 表结构变化 | 无（无任何 `.sql` / migrations / `core/src/storage` 改动） |
| 数据库迁移 | 无 |
| `remote_name` 修改 | 无（前端 `Folder` 根本没有该字段；core 未改） |
| `parent_remote_name` / 父子关系修改 | 无（`interpret` 未改；前端只建展示分组的本地 Map，不改 `folder.parentId`） |
| folder ID 修改 | 无（`id` 是 core 生成并透传；测试断言节点 `folder === 原对象`） |
| IMAP LIST 解析 | 未触碰 |
| 邮件同步 / UID 管理 | 未触碰（无 `core/`、`host-rpc/`、`server/` 改动） |
| 文件夹 CRUD 核心实现 | 未触碰 |

本次工作树改动文件（`git status --short` 仅下列，均为前端展示层 + 文档）：

```
 M docs/architecture/ui-design.md
 M frontend/src/features/mail/folder-operations.test.tsx
 M frontend/src/features/mail/folder-tree.test.ts
 M frontend/src/features/mail/folder-tree.ts
 M frontend/src/features/mail/mail-rail.tsx
 M frontend/src/features/mail/mail-sidebar.tsx
 M frontend/src/features/mail/move-to-folder-dialog.tsx
 M frontend/src/features/mail/workbench.tsx
?? docs/audit/
```

## 7. 编译与检查

| 命令 | 结果 |
| --- | --- |
| `frontend: tsc -b --pretty false`（typecheck） | 通过 |
| `frontend: eslint <8 个改动文件>` | 通过（0 问题） |
| `vitest run src/features/mail/folder-tree.test.ts src/features/mail/folder-operations.test.tsx` | 35 passed |
| `vitest run`（全量前端） | 238 文件 / 3150 用例全部通过 |

（测试环境说明与逐条对应见 `TEST_REPORT.md`。）

## 8. 未解决问题与已知取舍

1. **Gmail 账号根级不再支持同级拖拽排序**：展示列表混有真实父级为 `null`（INBOX）与 `[Gmail]`（子项）的节点，
   core 的 `reorder_folders` 只接受同一真实父级下的 `folderIds`。本专项选择禁用该列表的拖拽（不改变 core），
   而不是让调用失败或改写真实父子关系。其他账号与普通子文件夹列表的排序保持原样。
2. **旧版隐藏过 `[Gmail]` 容器的用户**：容器行此后不再显示，其自身的 `hidden` 偏好不再影响子项；子项各自
   的 `hidden` 偏好照常生效。若希望“隐藏容器即隐藏整组”，需要另行设计（本次未做）。
3. **`Folder` DTO 无 `attributes`**：`\HasChildren` 用“列表里确有子文件夹”等价判断；如果某次 LIST 只有容器
   而子项尚未入库，容器会照常显示（没有可提升的子项），下一次刷新子项到来后自动扁平——无持久状态，结果稳定。
4. **图标栏账号菜单 / 移动到文件夹对话框**：已透传选项，但 UI 级测试只覆盖完整侧栏与移动对话框
   （图标栏依赖更重的 Workbench 夹具，未单独加例；逻辑相同，`buildFolderTree` 单元测试覆盖）。
5. **`folderPathLabel`**：tooltip 仍显示 `[Gmail] / 草稿` 的真实路径，属有意保留的辅助信息。

## 9. 人工验收

真实 Gmail 账号已在本机打包的桌面版（`bun run tauri build` 产出的 `MailX.app`，macOS arm64）上人工验收通过：
侧栏不再显示 `[Gmail]` 容器，7 个系统文件夹直接显示在账号根下；`[Gmail]` 容器的右键菜单/隐藏入口随之消失，
子文件夹的右键菜单、选择与隐藏仍正常。
