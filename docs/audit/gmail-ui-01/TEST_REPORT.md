# MAILX-GMAIL-UI-01 · 测试报告

## 1. 测试环境与命令

- 目录：`frontend/`，vitest `5.0.5`，TypeScript `tsc -b`。
- 运行器：Node.js v24.24.0（非 hardened runtime，可加载 `@rolldown/binding-darwin-arm64`；应用自带的
  带 hardened runtime 的 node 会因 library validation 拒绝加载该 .node）。

| 命令 | 结果 |
| --- | --- |
| `./node_modules/.bin/tsc -b --pretty false` | 通过（无输出） |
| `./node_modules/.bin/eslint src/features/mail/folder-tree.ts src/features/mail/folder-tree.test.ts src/features/mail/mail-sidebar.tsx src/features/mail/mail-rail.tsx src/features/mail/move-to-folder-dialog.tsx src/features/mail/workbench.tsx src/features/mail/folder-operations.test.tsx` | 通过（0 问题） |
| `./node_modules/.bin/vitest run src/features/mail/folder-tree.test.ts src/features/mail/folder-operations.test.tsx` | **2 files / 35 tests passed** |
| `./node_modules/.bin/vitest run`（全量前端） | **238 files / 3150 tests passed** |
| `bun run guardrails:check` | 通过（433 Rust files; 212/212 shared RPC commands in parity） |
| `bun run i18n:check` | 通过（4591 messages across 16 namespaces and 2 languages） |

未运行 Rust 侧测试：本专项没有改任何 Rust / SQL / migration 文件（`git status --short` 见实施报告 §6）。

## 2. 新增 / 调整的用例

### `frontend/src/features/mail/folder-tree.test.ts` — `Gmail namespace flattening (display only)`（10 个）

| 用例 | 覆盖点 |
| --- | --- |
| `recognizes only the protected, non-selectable [Gmail] container that groups children` | 识别条件：名称 `[Gmail]` / `[Google Mail]`、`selectable === false`、`systemProtected`、确有子节点；可选文件夹 / 未受保护 / 无子节点 / 其他名字都不算 |
| `hides [Gmail], lifts its children to the root and leaves every folder record untouched` | 容器消失；7 个子文件夹按顺序出现在根级；`node.folder === 原对象`；`parentId` 仍为 `gmail-root`、`name` / `role` 不变；账号未读合计与未扁平树相同 |
| `flattens the [Google Mail] namespace the same way` | 另一种命名空间名称 |
| `leaves the tree alone for accounts that are not Gmail` | 不传选项（非 Gmail）时层级原样、7 个子节点仍在容器下 |
| `keeps a plain IMAP Noselect container nested` | 普通 `\Noselect` 容器即使传了选项也不扁平 |
| `does not hide a folder named [Gmail] that is selectable or not provider-protected` | 仅靠名字（`selectable` / `systemProtected` 缺失）不得隐藏 |
| `keeps same-named folders apart after flattening` | 根级 `Project` 与 `[Gmail]/Project` 同时存在、id 不同、不合并 |
| `hides only a hidden lifted folder and its own subtree` | `partitionFolderTree`：隐藏一个被提升的子文件夹 → `hidden` 仅它与其子树，其余 Gmail 文件夹仍在 `visible` |
| `produces the same tree whenever the folder list refreshes` | 用全新的 folder 数组（模拟再一次 LIST 刷新）建树，结果与首次完全相同 |
| `stops sibling drag sorting for a list that mixes stored parents` | `siblingsShareStoredParent` 对混合真实父级的扁平根级列表返回 `false`，对同父级列表为 `true` |

### `frontend/src/features/mail/folder-operations.test.tsx`（更新 1 + 新增 2）

| 用例 | 覆盖点 |
| --- | --- |
| `allows managing user \Noselect containers while hiding the [Gmail] namespace container`（原用例更新） | 用户自建 `\Noselect` 容器仍可新建子文件夹 / 重命名 / 删除；Gmail 账号里 `[Gmail]` 容器不再出现，子项 `All Mail` 出现在账号根 |
| `shows lifted Gmail folders at the root and keeps their stored ids for select, rename and delete`（新增） | 在 `MailSidebar`（Gmail 账号）中：容器不可见；`草稿` / `已发送` / `Project` 在根级；点击 `草稿` → `onSelect({kind:'folder', folder: drafts})`（原对象）；右键 `Project` 重命名 → `client.renameFolder('gmail-project', 'Projects')`；右键删除 → `client.deleteFolder('gmail-project', 'moveToTrash')`；结束后 `JSON.stringify(folders)` 与开始时完全相同（未改写任何 folder 字段） |
| `flattens the Gmail namespace in MoveToFolderDialog`（新增） | `flattenGmailNamespace` 传入后对话框列出被提升的子文件夹、不含 `[Gmail]` |

## 3. 验收表对应（任务 Phase 5 表）

| 测试项目 | 预期结果 | 用例位置 | 结果 |
| --- | --- | --- | --- |
| Gmail 标准命名空间 | 隐藏 `[Gmail]` | folder-tree: `hides [Gmail]…`；folder-operations: 两个 Gmail 侧栏用例 | 通过 |
| Gmail 子文件夹 | 正确提升至根目录 | folder-tree: `hides [Gmail]…`（断言根级顺序）；folder-operations: `shows lifted Gmail folders…` | 通过 |
| Google Mail 命名空间 | 正确扁平化 | folder-tree: `flattens the [Google Mail] namespace…` | 通过 |
| 普通 IMAP Noselect 容器 | 保留原有层级 | folder-tree: `keeps a plain IMAP Noselect container nested` / `leaves the tree alone for accounts that are not Gmail` | 通过 |
| 无 Noselect 的 Gmail 文件夹 | 不被误隐藏 | folder-tree: `does not hide a folder named [Gmail] that is selectable or not provider-protected` | 通过 |
| 同名文件夹 | 独立保留 | folder-tree: `keeps same-named folders apart after flattening` | 通过 |
| 隐藏子文件夹 | 仅隐藏指定子树 | folder-tree: `hides only a hidden lifted folder and its own subtree` | 通过 |
| 文件夹选择 | folder ID 正确 | folder-operations: `shows lifted Gmail folders…` → `onSelect` 收到原 `drafts` 对象（`id === 'gmail-drafts'`） | 通过 |
| 邮件同步 | `remote_name` 正确 | 无 core/storage 改动（`git status` 仅前端 + 文档）；测试断言 `node.folder` 为同一对象、`parentId` / `name` / `role` 不变 | 通过（静态+断言） |
| 刷新文件夹列表 | 结果稳定 | folder-tree: `produces the same tree whenever the folder list refreshes` | 通过 |
| 文件夹重命名 | 目标路径正确 | folder-operations: `renameFolder('gmail-project', 'Projects')` | 通过 |
| 文件夹删除 | 不误操作其他文件夹 | folder-operations: `deleteFolder('gmail-project', 'moveToTrash')`，仅该 id | 通过 |

## 4. “必须验证”逐项

| 要求 | 证据 |
| --- | --- |
| 不发生数据库写入 | 本专项未触碰 `core/`、`host-rpc/`、`server/`、任何 `.sql` / migrations；前端只做内存 Map 与树构建，无 RPC 写入（除用户点开的 rename/delete 用例里对 mock client 的预期调用） |
| 不发生父子关系重建 | `groupFoldersByDisplayParent` 只返回新的 `Map<string\|null, Folder[]>`，不写 `folder.parentId`；`folder-tree.test.ts` 断言 `node.folder === 原对象`、`parentId === 'gmail-root'` |
| 不发生文件夹 ID 变化 | 同上；`folder-operations.test.tsx` 断言 rename / delete / select 用的都是原始 `id` |
| 不发生同步目标变化 | 无 core/sync 改动；`Folder` 的 `name` / `role` / 其它字段不变（测试断言） |

## 5. 回归

- **全量前端测试**：`238 files / 3150 tests passed`（含原有全部 Gmail 相关测试：`folder-operations.test.tsx`
  的 Gmail 标签删除文案、`sync-guidance`、账号等）。
- **typecheck**：`tsc -b --pretty false` 无错误。
- **eslint**：改动的 7 个源文件 0 问题。
- **既有断言更新**：原 `allows managing user \Noselect containers while protecting [Gmail]` 断言 `[Gmail]`
  容器右键菜单无新建/重命名/删除；扁平化后该容器不再渲染，此断言改为“容器不存在 + 子项在根级”。
  受保护命名空间的 core 规则（`is_protected_namespace_folder`）未改，依旧生效（只是 UI 不再提供该入口）。

## 6. 人工验收

- 真实 Gmail 账号已在本机打包的桌面版（`bun run tauri build` 产出的 `MailX.app`，macOS arm64）上人工验收通过：
  侧栏不再显示 `[Gmail]` 容器，7 个系统文件夹直接显示在账号根下。

## 7. 未覆盖 / 遗留

- `mail-rail.tsx`（图标栏账号菜单）透传了同一选项，逻辑与侧栏一致，但未单写 UI 用例。
