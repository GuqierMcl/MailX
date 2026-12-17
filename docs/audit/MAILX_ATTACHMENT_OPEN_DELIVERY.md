# 附件直接打开与本地存储交付报告

专项：MAILX-ATTACHMENT-OPEN-02 · 分支：`pr/attachment-open` · 基线：`origin/main` 910cc3b3 · 功能提交：`3d63af51` · 文档提交：`51c6a0b4`

本报告只写实际完成与实测结果。编译通过不等于平台验收通过；Windows 与 Linux 没有真实运行环境，逐项标注为未验证。

## 1. 提交组织

| 提交 | 内容 |
| --- | --- |
| `74e91958` | 附件直接打开入口与数据目录副本 |
| `de25ff3a` | 按附件分目录、定期清理、可执行类型先确认 |
| `3d63af51` | 统一本地副本存储、设置与生命周期、跨平台只读、风险识别移到前端、OpenPGP 兼容、文档与中英文案 |

本报告与三份审计文档随文档提交一并入库。分支不含 `pr/diagnostics`（#603）与正文预取（`601dadf5`）改动，`#597`、`#598`、`#600` 已在上游 main 中。

## 2. 实际修改文件（53 个，+2820 / −51）

核心：

- `core/src/app/attachment_store.rs`（新增）：副本身份、目录、写入、复用、清理、占用、只读。
- `core/src/mail/attachment_risk.rs`（新增）：扩展名 / MIME / 文件签名联合判定。
- `core/src/settings.rs`、`core/src/settings/tests.rs`：`AttachmentStorageSettings`、校验、修复与迁移。
- `core/src/app/attachments.rs`：公开附件 id 的 part 序号解析。
- `core/src/app.rs`、`core/src/lib.rs`、`core/src/error.rs`、`core/src/mail/mod.rs`、`core/examples/export_types.rs`：导出与 `attachmentOpenFailed` 错误码。

桌面宿主：

- `desktop/src/commands.rs`：`attachments_open` 重写，新增 6 个附件存储命令（信息、清理、只读同步、打开目录、选择目录、恢复默认目录）。
- `desktop/src/attachment_storage.rs`（新增）：启动与每 24 小时清理。
- `desktop/src/state.rs`：副本存储实例。
- `desktop/src/attachment_save.rs`：移除被核心取代的临时目录清理与扩展名判定。
- `desktop/src/main.rs`、`desktop/build.rs`、`desktop/src/window_access.rs`、`desktop/capabilities/main.json`：注册与 ACL。

前端：

- `frontend/src/features/mail/attachment-open-dialog.tsx`（新增）：风险确认对话框。
- `frontend/src/features/settings/attachment-storage-settings.tsx`（新增）：收信页里的附件存储设置行，含存储位置选择。
- `attachment-list.tsx`、`reader-card-parts.tsx`、`email-view.tsx`、`openpgp/openpgp-panel.tsx`：打开流程与解密附件入口。
- `mailx-client.ts`、`mock-client.ts`、`test-fixtures.ts`、`capabilities.ts`、`generated/accounts.ts`、`settings-dialog.tsx`、`settings-queries.ts`。

文案与文档：`locales/{zh-CN,en}/{mail,settings,errors}.json`、`docs/contracts/app-api.md`、`docs/architecture/openpgp.md`、`docs/guides/{zh-CN,en}/{settings,privacy}.md`。

## 3. 核心架构

统一业务核心（`core`，不含任何 `cfg(target_os)` 业务分支）：

- 身份：`AttachmentCopyKey`，普通附件 `p<partIndex>`、解密附件 `d<index>`，目录 `<emailId>/<part>/<filename>`；邮件 id 只接受字母、数字、`-`、`_`，文件名拒绝分隔符与 `..`。
- 写入：同目录临时文件 + `sync_all` + `rename`；目标为符号链接或目录时拒绝；替换失败（Windows 占用）改用带序号的兄弟文件，不先删旧文件。
- 复用：大小与记录一致即复用同一路径，否则原路径原子覆盖。
- 生命周期：`index.json` 记录文件名、最后成功打开时间、大小、只读状态；不使用文件 mtime。
- 清理：`cleanup(retention_days, now)`，跳过被占用副本，清理后移除空目录，兼清理旧版本单层目录。
- 只读：Unix 用 `0o444` / `0o644`，Windows 用只读属性；删除前先清除只读位，因此 MailX 仍能清理自己的副本。

宿主适配层（`desktop`）：系统默认应用打开、目录创建与在文件管理器中显示、启动与每日调度、IPC 边界与窗口白名单。所有系统调用都在 Rust 侧，前端只传身份。

## 4. 设置与数据迁移

- `AppSettings.attachments = { autoCleanup, retentionDays, readOnly, autoDownload, autoDownloadMaxBytes, directory }`，默认 `true` / `30` / `true` / `true` / `10 MiB` / 空（空表示宿主数据目录：macOS 应用支持、Windows 应用数据、Linux XDG 数据目录）。`readOnly` 始终为 `true`，不提供关闭入口。`directory` 必须是绝对路径，否则拒绝或加载时回落默认；更换目录会把已记录的副本移动到新位置，被占用的副本留在原处并报告数量。界面放在「设置 → 邮件 → 收信 → 附件」，与附件显示设置同组。
- `retentionDays` 只接受 7 / 30 / 90 / 180 / 365：提交其他值返回 `validation`（字段 `attachments.retentionDays`），手工编辑文件中的非法值加载时回到 30，类型不符的开关被丢弃并回落默认值。
- 旧设置文件缺少该节时按默认值补，无需数据库迁移，`CURRENT_VERSION` 仍为 1。
- 关闭自动清理后：启动检查与每日调度整体短路，不删除任何副本；「清理过期副本」仍只删除已超过保留期限的文件。

## 5. OpenPGP 兼容结果

- 复用现有 `openpgp_decrypted_attachment(email_id, index)`，未改动 `core/src/app/openpgp/*` 与 `core/src/openpgp/*`。
- 解密附件使用 `d<index>` 独立目录键，与同封邮件外层实体的 `p<partIndex>` 不冲突。
- 解密与完整性校验失败时不写任何文件（含 `.part` 临时文件），因为落盘发生在解密成功之后。
- 内联 PGP 的数据模型没有独立附件，前端不提供打开入口；打开请求只接受 PGP/MIME 的附件索引，其余返回 `notFound`。
- 明文落盘影响已写入用户指南「附件存储」、中英文隐私说明与 `docs/architecture/openpgp.md`，并区分 TLS、OpenPGP、钥匙串、本地明文副本与磁盘加密五种机制。

## 6. 安全测试结果（自动测试）

`cargo test -p mailx-core`：2389 通过 / 0 失败 / 3 忽略；`cargo test -p mailx-desktop`：318 通过 / 0 失败 / 3 忽略。

| 场景 | 覆盖 | 结果 |
| --- | --- | --- |
| 不同邮件同名附件互不覆盖 | `two_attachments_with_the_same_name_never_share_a_copy` | 通过 |
| 解密附件与普通附件身份隔离 | `a_decrypted_attachment_never_collides_with_a_stored_one` | 通过 |
| 重复打开复用同一副本 | `opening_the_same_attachment_again_reuses_its_copy` | 通过 |
| 大小变化时原路径原子覆盖 | `a_changed_size_replaces_the_copy_in_place` | 通过 |
| 路径穿越与非法身份拒绝 | `an_unsafe_name_or_identity_is_refused` | 通过 |
| 过期清理与保留期限 | `expired_copies_are_removed_and_recent_ones_kept`、`cleanup_keeps_everything_inside_the_window` | 通过 |
| 最后成功打开时间决定生命周期 | `the_last_open_is_what_keeps_a_copy_alive` | 通过 |
| 只读生效、MailX 仍可清理 | `read_only_protects_copies_and_mailx_can_still_clear_them` | 通过 |
| 未受保护的副本在请求保护时重写 | `an_unprotected_copy_is_rewritten_when_protection_is_requested` | 通过 |
| 索引丢失只丢记录不丢副本 | `a_corrupt_index_only_loses_the_records`、`the_index_survives_a_restart` | 通过 |
| 可执行扩展名、签名伪装、MIME 伪装 | `attachment_risk` 模块 5 项测试 | 通过 |
| 保留期限非法值拒绝与修复 | `attachment_retention_outside_the_choices_is_rejected_and_repaired` | 通过 |
| 设置默认值与持久化 | `attachment_storage_defaults_on_old_files_and_persists_choices` | 通过 |
| 自定义存储位置校验与修复 | `attachment_directory_must_be_absolute_and_is_repaired` | 通过 |
| 更换目录时移动副本与记录 | `moving_the_store_carries_the_copies_and_their_records` | 通过 |
| 前端：打开、风险确认、取消不打开 | `attachment-list.test.tsx` 三项（新增两项） | 通过（26 项） |

## 7. 各平台构建与运行结果

| 平台 | 构建 | 实际运行测试 |
| --- | --- | --- |
| macOS arm64（开发机） | `cargo check`、`cargo test`、`cargo clippy`、`bun run typecheck`、`bun run lint`、`bun run desktop:build` 全部通过；产出 `MailX.app`（73.28 MiB）与 `MailX_0.9.4_aarch64.dmg`（26.49 MiB） | **未做人工界面验证**：自动测试全部通过，但附件打开的端到端点击、系统程序拉起、Finder 交互仍需人工确认 |
| macOS x64 | 未在本机构建 | 未验证 |
| Windows x64 / arm64 | 未在本地构建 | 未验证（依赖 CI 的编译与自动测试） |
| Linux x64 / arm64 | 未在本地构建 | 未验证（依赖 CI 的编译与自动测试） |

打包说明：本机构建已生成 `.app`、`.dmg` 与更新包 `.tar.gz`，仅更新包签名步骤因未设置 `TAURI_SIGNING_PRIVATE_KEY` 而跳过，不影响本地运行；`.app` 未签名，仅用于本机试用。

前端检查实测：`bun run typecheck`、`bun run lint`、`bun run i18n:check`、`bun run types:check`、`bun run guardrails:check` 通过；`frontend:test` 共 3046 项，3041 项通过，5 项失败中有 3 项（翻译文案、关于页键盘激活）在 `origin/main` 的干净工作树上以同样方式失败，属于本机 ICU / jsdom 环境差异，与本专项无关；另外 2 项是本专项造成的导航断言与解密附件按钮断言，已修正后通过。

因此下列验收项本轮**只能算代码与自动测试通过，不能算平台验收通过**：三平台默认应用打开、三平台只读语义、Windows 文件占用时的替换、Linux 桌面关联缺失时的错误提示。

## 8. 已知问题与限制

1. Windows 上「只读属性 + 占用」的组合只有在真实机器上才能确认替换与删除的最终行为，当前只有代码路径与注释说明。
2. 内联 PGP 没有独立附件解密能力，界面不提供入口；这是现有数据模型的边界。
3. 旧版本单层目录（`opened-attachments/<id>/`）没有生命周期记录，清理沿用目录时间戳作为一次性迁移路径，已在代码中注明。
4. 前端检查已在本机全部执行，`frontend:test` 剩余 3 项失败在 `origin/main` 上同样失败，属本机环境差异，非本专项引入。
5. `AttachmentOpenOutcome` 与附件存储命令的返回值是桌面专属 DTO，未加入 ts-rs 生成列表，前端在 `mailx-client.ts` 中手写同名类型。

## 9. 未完成事项

- Windows、Linux（含 arm64）的真实功能验证。
- macOS 上的人工端到端验证：打开 PDF / Office / 图片、被占用文件替换、系统无默认应用时的提示。
- 手动清理与 24 小时调度在长时间运行下的观察（当前只验证了单次清理逻辑）。

## 10. PR 差异检查

- 相对 `origin/main`：53 个文件、+2820 / −51。
- 不含 `CHANGELOG.md`、`.temp/`、诊断日志与正文预取改动；`git diff --name-only` 复核通过。
- 依赖、锁文件与构建配置未变；`cargo fmt --all` 与 `git diff --check` 通过。
