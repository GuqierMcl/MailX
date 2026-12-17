# 附件直接打开与本地存储审计

状态：**审计完成，进入设计确认前** · 专项：MAILX-ATTACHMENT-OPEN-02 · 审计基线：`origin/main` 910cc3b3 + 分支 `pr/attachment-open`（74e91958、de25ff3a）

本文只记录审计到的事实与差距，不改动 OpenPGP 核心实现，也不宣称任何尚未实现的能力。加密相关审计见 [附件加密审计](MAILX_ATTACHMENT_ENCRYPTION_AUDIT.md)，平台矩阵见[跨平台矩阵](MAILX_ATTACHMENT_CROSS_PLATFORM_MATRIX.md)。

## 1. 分支整理报告

### 1.1 整理前

`feat/attachment-preview`（27d58bb7）以 `pr/diagnostics` 为基座，混入了三块互不相关的改动：

| 提交 | 内容 | 处理 |
| --- | --- | --- |
| `d0ddddbb` | `feat(settings): 目录同步失败详情标注失败命令`（PR #603 诊断导出线） | 剥离，不再作为基座 |
| `f160f0a0` | `feat(mail): 附件支持点击后用系统默认程序直接打开` | 保留 |
| `601dadf5` | `feat(mail): 收件箱正文预取默认开启并支持配置大小上限` | 剥离到独立分支 `pr/inbox-prefetch` |
| `7f56949d` | 补 Tauri 权限与错误包装 | 折入功能提交 |
| `27d58bb7` | 副本改存数据目录并按附件复用 | 折入功能提交 |

清理后与 `origin/main` 的差异包含 `desktop/src/diagnostics*`、`core/src/sync/bodies*`、`frontend/.../diagnostics-pane*` 等 51 个文件、+1448 行，其中附件打开只占 15 个文件。

### 1.2 整理后

`pr/attachment-open` 直接基于 `origin/main` 910cc3b3，只含 2 个提交：

| 提交 | 标题 |
| --- | --- |
| `74e91958` | feat(mail): 支持点击附件后用系统默认程序直接打开 |
| `de25ff3a` | fix(mail): 附件打开副本按附件分目录、定期清理并对可执行类型先确认 |

差异共 15 个文件、+356/−9 行，全部与附件打开相关：

```
desktop/build.rs                                   |   1 +
desktop/capabilities/main.json                     |   1 +
desktop/src/attachment_save.rs                     | 153 +++++
desktop/src/commands.rs                            |  86 ++++
desktop/src/main.rs                                |   1 +
desktop/src/window_access.rs                       |   2 +
docs/contracts/app-api.md                          |   3 +-
docs/guides/en/settings.md                         |   5 +
docs/guides/zh-CN/settings.md                      |   5 +
frontend/src/features/accounts/test-fixtures.ts    |   1 +
frontend/src/features/mail/attachment-list.test.tsx|  25 +++
frontend/src/features/mail/attachment-list.tsx     |  66 +++--
frontend/src/lib/mailx-client.ts                   |  12 ++
locales/en/mail.json                               |   2 +
locales/zh-CN/mail.json                            |   2 +
```

- `#597`（d840e8c5）、`#598`（4334ed94）、`#600`（910cc3b3）已在上游 main 中，作为基线自然包含，无需重复 cherry-pick。
- 无锁文件、依赖或构建配置的无意义变化；`CHANGELOG.md` 未改动。
- 仓库根目录 `.temp/` 为未跟踪临时文件，未纳入提交，也未使用 `git add -A`。

## 2. 现有附件读取链路

### 2.1 普通附件

`core/src/app/attachments.rs`：

- `attachment_info(email_id, attachment_id)`：只返回 `AttachmentInfo { file_name, mime_type, size }`，`file_name` 已由 `mail::filename::safe_file_name` 处理为单一安全文件名。
- `attachment_content(email_id, attachment_id)`：从本机原始邮件副本解码出 `AttachmentFile { info, bytes }`，不联网；返回前再次核对 `body_stamp`，邮件被删除或重新同步期间不会交出旧字节。
- 两者都在 `spawn_blocking` 中执行，不占用异步线程。

### 2.2 打开命令

`desktop/src/commands.rs` 的 `attachments_open`（1036–1105）：

1. `authorize(&window, "attachments_open")`：`desktop/src/window_access.rs:206` 与 `:739` 白名单只允许 main 窗口；`desktop/build.rs:142` 与 `capabilities/main.json` 已登记 `allow-attachments-open`。
2. 解析 `AttachmentOpenArgs { emailId, attachmentId }`，**请求里没有路径**。
3. `core.attachment_content(...)` 先取元数据与字节，未知附件在写盘前就失败。
4. `is_risky_attachment(&file.info.file_name)` 命中则弹宿主原生确认框。
5. 写入 `data_dir/opened-attachments/<scratch_folder_name(emailId, attachmentId)>/<file_name>`。
6. `prune_scratch_dirs(root, 20, 7 天)`。
7. `app.opener().open_path(...)` 交给系统默认程序。

## 3. 附件身份

- 稳定标识为 `<emailId>:<partIndex>`，`core/src/app/attachments.rs` 的 `part_index()` 严格校验「以 emailId 开头 + `:` + 纯数字」，其他形态一律 `NotFound`。
- 前端只提交 `{ emailId, attachmentId }`，不能提交路径，也不能提交任意 part 序号之外的标识。
- 目录名 `scratch_folder_name`（`desktop/src/attachment_save.rs`）把 `:` 映射为 `-`，字母数字、`-`、`_` 之外的字节直接拒绝而不是替换，因此不会有两个不同附件被清洗成同一个目录名。

### 3.1 已发现的命名冗余

`attachment_id` 本身已包含 `emailId`，`scratch_folder_name` 又拼了一次，得到形如 `8d3a...-8d3a...-2` 的目录名（见其单元测试）。功能上安全（仍然唯一、仍然稳定），但名称冗长且不利于人工排查。任务书要求「邮件 ID 目录 / 附件 ID 目录」两级结构，本专项将改为 `opened-attachments/<emailId>/<partIndex>/<filename>`，并把 `emailId`、`partIndex` 分别做严格字符校验。

## 4. 同名覆盖与重复打开

- 不同邮件、不同附件的副本放在各自子目录，同名文件互不影响。
- 同一附件重复打开走 `write_replacing_in_dir`：同目录临时文件 + `fs::rename` 覆盖同一路径，因此路径稳定、不会每点一次就多出一份 `报告 (1).pdf`。
- `write_atomically` 在 `symlink_metadata` 阶段拒绝符号链接与目录；临时文件 `create_new(true)`，失败时删除临时文件，不会破坏已有副本。

## 5. 路径与写入安全

| 项 | 现状 | 结论 |
| --- | --- | --- |
| 文件名清洗 | 核心 `safe_file_name` + 宿主 `valid_single_file_name`（拒绝空、`.`、`..`、`/`、`\`、`\0`） | 满足 |
| 路径穿越 | 目录名逐字节白名单校验；文件名拒绝分隔符 | 满足 |
| 符号链接 | `write_atomically` 拒绝目标为符号链接；`prune_scratch_dirs` 只删本功能命名的子目录 | 满足（清理侧仍按目录名匹配，见 §10） |
| 临时文件 + 原子提交 | 同目录 `.name.uuid.part` + `sync_all` + `rename` | 满足 |
| 写入失败回滚 | 失败删除临时文件；已有副本不被触碰 | 满足 |
| 目录替换 | `fs::metadata(directory)` 必须是真实目录 | 满足 |
| Windows 占用替换 | `fs::rename` 目标被其他进程以不共享模式打开时会失败 | **未验证**，需按任务书 4.4 处理 |

`fs::rename` 在 Windows 上会替换已存在的目标文件，但目标被占用时返回错误。当前实现直接返回 `storageUnavailable`，属于「合理失败回退」，但**尚未在 Windows 实测**，也没有「版本化临时副本」的备选路径。

## 6. 系统默认应用打开

- 统一使用 `tauri-plugin-opener` 的 `open_path`：macOS 走 `open`，Windows 走 Shell 关联，Linux 走 `xdg-open` 一类的桌面关联。
- 没有前端拼接命令，没有 `sh -c`，因此没有命令注入面。
- 失败统一映射为 `storageUnavailable`，不带路径，符合错误提示规范。
- 未处理「没有默认应用 / 默认应用已被卸载 / 文件类型不受支持」的区分提示，只给出同一条存储类错误——需要在本专项中补齐可区分的失败原因（不暴露路径）。
- `open_path` 不感知文件是否已被删除：调用前刚写入的路径，正常路径下存在。

## 7. 设置持久化与迁移

`core/src/settings.rs`：

- 文件为 `settings.json`，`CURRENT_VERSION = 1`，`SettingsFile { version, settings }`；版本不符时整份回退到默认值并备份为 `settings.json.bak`。
- 每个设置段都 `#[serde(default)]`，**新增字段不需要提升版本号**：旧文件缺字段即取默认值。
- 读取路径有两道清洗：`repair_*`（按 JSON 键删掉类型不符的值，缺失即回落默认）与 `AppSettings::normalized()`（对客户端提交做字段级校验，返回 `Validation` 且只带字段名）。
- 写入是临时文件 + `rename` + `sync_directory`，与附件写入同一套原子写法。
- 既有先例：`mail.prefetchBodyMaxBytes` 是 `u64`，非法值（0 或非整数）在 `repair` 阶段被删除并回落默认 `DEFAULT_PREFETCH_BODY_MAX_BYTES`。附件存储设置可以完全照此模式实现，不需要数据库迁移。

**没有** `AttachmentStorageSettings`，也没有任何 `auto_cleanup` / `retention_days` / `read_only` 字段。

## 8. 现有清理机制

| 机制 | 位置 | 说明 |
| --- | --- | --- |
| `prune_scratch_dirs(root, 20, 7 天)` | `desktop/src/attachment_save.rs` | 仅在打开附件后触发；按**目录 mtime** 排序，超过 20 个或 7 天未改动的子目录 `remove_dir_all` |
| `RevealStore` 上限 64 | `desktop/src/attachment_save.rs` | 内存中的不透明令牌，与磁盘无关 |
| `image_cache_clear` | 桌面命令 | 图片缓存整体清理，与附件无关 |
| 正文缓存 / 全文索引 | `core/src/storage` | 与附件副本无关 |

结论：

- 生命周期依据是目录 mtime，**不是「最后一次成功打开时间」**，外部程序改动文件会改变 mtime，与任务书 5.3 冲突。
- 只有「打开时顺便清理」，**没有启动检查、没有 24 小时调度**。
- 阈值（20 个 / 7 天）写死，不受用户设置控制。
- `remove_dir_all` 只作用于按 `is_scratch_folder` 命名规则筛出的子目录；但 `is_scratch_folder` 允许任意含 `-` 的名字，误删范围受限但不严格。

## 9. 平台权限现状

- 仅 `write_atomically_private` 在 Unix 下用 `0o600` 创建（用于恢复短语）；Windows 明确注释「ACL 继承自目录，没有可收紧的等价物」。
- 附件副本使用默认权限，**没有只读保护**，Triple 平台均未做。
- 没有跨平台的「文件是否被占用」探测；Unix 上删除打开中的文件通常成功，Windows 上会失败，两者行为不同但当前代码未区分。

## 10. 风险识别现状

- `RISKY_EXTENSIONS`（`desktop/src/attachment_save.rs:189`）包含 `exe/msi/bat/cmd/ps1/sh/command/app/pkg/desktop/...`，大小写不敏感。
- **只看扩展名**：不看 MIME、不看 magic bytes、不看是否可执行权限位；伪装成 `.pdf` 的 ELF/PE/Mach-O 不会被识别。
- 确认框是宿主侧 `MessageDialogButtons::OkCancelCustom` 原生弹窗，**文案写死中文**（「仍要打开」「取消」），未国际化，也不在前端统一风格内。
- 确认发生在写盘之前，取消后既不写文件也不打开——这一点符合任务书。

## 11. CI 与测试覆盖

`.github/workflows/ci.yml`：

- `rust` 作业矩阵：`ubuntu-24.04`（PR 始终全量测试）、`macos-26`、`windows-2025`、`windows-11-arm`。
- PR 在 `platform=false` 时非 Linux 平台只跑 clippy；本专项改动 `desktop/` 与共享 Rust，属于平台相关改动，`platform=true`，四个平台都会跑全量测试。
- 前端作业跑 `typecheck`、`lint`、`frontend:test`、`frontend:build:bundle`；另有 `guardrails:check`、`i18n:check`。
- 现有测试：`desktop/src/attachment_save.rs` 内 5 个附件开相关单元测试（目录名、可执行识别、清理保留/过期、原子写入、符号链接），`frontend/.../attachment-list.test.tsx` 覆盖打开按钮的渲染与调用。

本机环境限制（影响交付报告，不影响代码）：

- 当前开发机仅有 macOS；Windows 与 Linux **没有真实运行环境**，只能依赖 CI 的编译与自动测试，属于「未做人工功能验证」。
- 本机无 `bun`/`node`，前端 `typecheck`/`lint`/`frontend:test` 无法在本地执行，需由 CI 判定。

## 12. 与任务书的差距清单

| # | 任务书要求 | 现状 | 差距 |
| --- | --- | --- | --- |
| 1 | 统一附件存储服务 | 逻辑集中在 `desktop/src/commands.rs` + `attachment_save.rs` | 需抽出可测试的服务边界 |
| 2 | 邮件 ID + 附件稳定 ID 两级目录 | 单层、ID 重复拼接 | 需改造 |
| 3 | 复用有效副本 / 损坏重建 | 覆盖写，不校验完整性 | 需加轻量记录 |
| 4 | `AttachmentStorageSettings` | 不存在 | 需新增并迁移 |
| 5 | 自动清理默认开、默认 30 天、7/30/90/180/365 | 写死 20 个 / 7 天 | 需重写 |
| 6 | 关闭自动清理后不自动删除 | 每次打开都清理 | 冲突 |
| 7 | 启动检查 + 24 小时调度 + 手动清理 | 全部缺失 | 需新增 |
| 8 | 生命周期按最后成功打开时间 | 按目录 mtime | 需新增轻量元数据 |
| 9 | 只读保护（始终开启，三平台） | 缺失 | 需新增 |
| 10 | 风险识别结合 MIME / magic bytes | 仅扩展名 | 需增强 |
| 11 | 前端确认交互（可国际化） | 宿主原生弹窗、写死中文 | 需迁移到前端 |
| 12 | 设置界面（开关、期限、位置、清理、占用） | 缺失 | 需新增 |
| 13 | OpenPGP 解密附件可打开 | 明确排除（`decryptedIndex` 不支持打开） | 需接入现有解密 API |
| 14 | 中英文案与文档 | 只有 `mail:openAttachment` 两条与指南一段 | 需补齐 |
| 15 | 三平台实测 | 仅 macOS 可运行 | 需如实标注 |

## 13. 安全结论

- 现有实现的**路径与写入面是安全的**：请求不含路径、目录名逐字节校验、文件名清洗、临时文件 + 原子重命名、拒绝符号链接与目录、错误不带路径。新实现必须保持这些性质。
- 现有实现的**生命周期与风险面不足**：清理依据错误（mtime）、调度缺失、设置不可控、风险识别只看扩展名、确认不在前端。
- 目录命名冗余属于可读性问题，不构成安全缺陷，但顺手在改造中收敛。
