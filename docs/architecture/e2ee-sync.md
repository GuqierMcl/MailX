# 端到端加密同步与备份

状态：**Implemented（桌面端、移动端与共享核心已实现）**。本文定义 MailX 跨设备端到端加密（E2EE）配置同步与离线加密备份（`.mailxbak`）的架构、密码学信封、冲突收敛、后端适配、静默调度与设置页交互。移动端复用全部 12 条 `mailx-host-rpc` 共享云同步命令与系统凭据库（iOS Keychain / Android Keystore），切入后台与退出时执行有界防抖冲刷（`flush_e2ee_sync_on_exit`），并通过沙盒缓存 + 系统分享面板 / 文件选择器完成 `.mailxbak` 离线备份导出与恢复。

本方案面向 **Layer 1（用户配置、写信资产、整理规则与可选凭据）**，采用零托管（BYOS，用户自选 WebDAV / S3 兼容存储 / GitHub Gist / Gitee / Gitea / GitLab / CNB）架构，服务端只保存端到端密文，无法读取任何明文配置或密码。

## 1. 目标、非目标与参考取舍

### 1.1 目标

- 跨桌面端与移动端设备，通过用户自选的普通对象/文件/代码仓库后端，端到端加密同步 MailX Layer 1 配置与资产，并提供离线加密备份文件（`.mailxbak`）的导出与恢复。
- 严格隔离**本机凭据域**与**同步加密域**：操作系统凭据库（`SecretStore`）的本机保护材料永不出机；跨机凭据是否同步由用户显式开关控制。
- 静默后台运行：应用启动、恢复前台、低频探测与本地变更防抖自动同步，不打扰日常阅读与写信；任何同步错误只影响同步状态本身，不阻塞收信、阅读、搜索与发信（遵循[阅读优先](reading-first.md)）。
- 严格遵循 MailX 网络与安全红线：同步拥有本机专属的独立网络路由，代理失败绝不回退直连；自建同步后端的危险选项与账号的危险连接选项均遵守[网络与安全](network-security.md#用户自定义服务器的危险选项)。

### 1.2 非目标（本期不做）

- **不同步邮件正文、邮件头缓存、文件夹游标与全文索引**：邮件内容由各设备经 IMAP / POP3 / Exchange EWS 直接与邮箱服务商同步或本机重建。
- **不同步 OAuth `refresh_token`**：多服务商启用 Refresh Token Rotation，多机共享会导致互相吊销；本期 OAuth 账号仅同步元数据与配置，新设备落地后由用户重新登录授权。
- **不同步邮件级本机增值状态（Layer 2）**：本机归档（`message_archives`）、邮件标签绑定（`message_tags`）、稍后提醒（`message_snoozes`）、待办勾选（`message_action_states`）与写信草稿（`drafts`）留待后续阶段按跨设备邮件锚点单独扩展。
- **不提供 MailX 官方托管云同步服务**：不引入账号体系或中心化同步服务器。

### 1.3 参考 `dbx` 与 `motty` 的取舍

以下设计吸收了本地优先工具 `t8y2/dbx` 与 `t8y2/motty` 在配置同步与备份上的成熟经验，并针对邮件客户端的安全边界做了裁剪：

| 维度 | `dbx` / `motty` 的成熟做法 | MailX 的采用与调整 |
| --- | --- | --- |
| 密钥边界 | `dbx`：本机 `SecretStore` 密钥绝不出机；跨机用独立 Sync Passphrase + Argon2id + AEAD 信封（AAD 绑定上下文）；未开启凭据同步时强制脱敏 | **完整采用**，并升级为 `Passphrase → KEK → key_slots → DEK → Per-Record Key` 两级密钥，支持无痛改口令与未来扩展恢复密钥 |
| 同步模型 | `motty`：共享目标文件 + **记录级 HLC（混合逻辑时钟）合并** + **90 天删除墓碑** + WebDAV `ETag`/`If-Match` 乐观锁（兼容弱 ETag 退回 WebDAV `If` 头、无 ETag 回退、跨主机 302 限制）；`dbx`：WebDAV 规范目录尾斜杠 `MKCOL`、支持 `.zip` 快照兼容严格 WebDAV | **完整采用记录级 HLC + 90 天墓碑 + 共享同步文档**（天然兼容 GitHub Gist / Gitee 且契合低频小体积 Layer 1）；仅将二进制资产（签名图、模板附件）在 WebDAV/S3 上拆分为内容寻址加密 Blob |
| 恢复前兜底 | `motty`：导入或恢复前保留本地安全备份副本 | **采用**：导入 `.mailxbak` 或已有邮箱时首次接入同步库，尝试保存本机配置快照 |
| 同步范围与本地项 | `motty`：窗口布局、标签页、字体、快捷键、路径与云凭据留在本机；`dbx`：凭据同步可选 | **采用**：提供 5 组显式分类开关；将凭据与非敏感配置拆成独立记录，避免关闭凭据开关的设备误删远端凭据 |
| 恢复密钥 | `motty` / `dbx` 均未强绑独立 Recovery Key，单靠 Sync Passphrase | **已实现**：把 `DEK` 编码为 24 个英文单词的恢复密钥，忘记口令时用它重设口令；不新增密钥槽位，因此不改变同步文档格式 |

---

## 2. 数据分层与实体边界

### 2.1 绝对不同步（Local-Only 红线）

下列数据**永远不进入**同步载荷与 `.mailxbak`：

1. **邮件协议缓存与派生数据**：`messages`、`message_bodies`、`message_parts`、`folders`、`folder_sync_cursors`、`ews_items`、`ews_folder_state`、`pop3_uidl_state`、`search_docs`、`search_index_state`、`message_translations`、`message_summaries`、`message_action_extractions`、`import_batches`、`blob_retirements`。
2. **未完成副作用队列**：`outbox`（**严禁跨机同步，防止重复发信或破坏 `unknown` 状态**）、`flag_changes`、`message_deletions`、`message_moves`、`create_requests`、`account_removals`、`credential_journal`、`secret_gc`。
3. **本机宿主与机器绑定状态**：
   - 窗口尺寸与分栏像素宽度（`layout.{nav_width, nav_collapsed, list_width, reader_collapsed, reading_mode, assistant_width, contacts_list_width, context_inspector_open}`、`sidebar.collapsed_sections`）、桌面生命周期偏好（`general.{auto_update, update_source, close_behavior, release_ui_in_background, linux_graphics_compatibility, show_menu_bar_icon, show_menu_bar_unread_count, hide_dock_in_background, silent_start}`）、宿主通知与角标投放方式（`notifications.{enabled, show_preview, when_focused, sound, tray_flash, actions, reminders_*}`、`badge.enabled`）、开机自启动；
   - `settings.mcp`（MCP 总开关、`allowTrash`、`readHtml`、`maxConnections`、`excludedAccounts` 与发现路径——遵循本机显式授权边界）；
   - 云同步后端自身配置、云端 Token/密码、同步口令/DEK、同步专用网络路由；
   - 本机文件路径（导出目录、附件保存目录等）与 AI 助手历史对话（`assistant_conversations`）。
4. **邮件账号的明文连接生效态**：按[网络与安全](network-security.md#用户自定义服务器的危险选项)，IMAP / SMTP / POP3 / 自建 Exchange 的 `none` / `http://`（不加密明文传输）**不能通过同步或导入静默生效**；用户在任一设备亲手确认的加密连接单张证书指纹（`trustedCertificate`）则在端到端加密认证信封内按精确端点同步。详见第 2.3 节。

### 2.2 可同步范围（9 组显式分类开关）

Layer 1 所有核心表均已使用稳定 `TEXT` UUID 或自然键（`address` / `(account_id, remote_name)` / `fingerprint`）为主键，天然适配跨设备记录级同步。用户在「设置 → 同步与备份」中可独立开关以下 9 个分类（界面分为“常规配置与个人数据”与“按需跨设备共享”两组）：

| 分类开关 | 默认值 | 涵盖的 RecordKind 与底层实体 | 说明 |
| --- | --- | --- | --- |
| **邮箱账号与文件夹结构**（`accounts`） | 开启 | `account`、`pref_account_order`（`layout.account_order`）、`sender_identity`、`identity_dismissal`、`sent_folder_target`（账号与别名指定已发送目录）、`folder_role_override`（特殊文件夹角色覆盖）、`folder_pref`（`folder_preferences` 置顶/别名/隐藏/排序/暂停同步，**不含 `keep_offline`**） | 仅含脱敏元数据与端点配置，不含任何密码或 Token；OAuth 账号同步到新设备后标为“需重新登录”；文件夹引用按 `remote_name` 同步，远端目录尚未拉取前暂存 `e2ee_sync_pending` |
| **联系人与通讯录**（`contacts`） | 开启（老配置缺省继承 `organize`） | `contact_group`、`contact`（`local-default` 本地通讯录）、`contact_aggregation`（`contact_aggregations` 发件人聚合规则与自动聚合豁免）、`contact_suppression`（`contact_suggestion_suppressions` 补全隐藏地址） | 聚合规则与补全隐藏地址均按小写地址 HMAC 做外层 `recordId` 保护隐私 |
| **分类、标签与自动化规则**（`organize`） | 开启 | `mail_category`（自定义/内置邮件分类与自动规则）、`mail_tag`（标签定义）、`message_tag`（按 `account_id + Message-ID` HMAC 的单封邮件标签绑定）、`sender_rule`（优先/屏蔽/分类覆盖）、`mail_rule`（收件自动化规则） | 邮件级暂存/提醒/待办勾选与本机归档暂不纳入 |
| **签名与模板**（`composeAssets`） | 开启 | `signature`（`signatures` + `signature_images` 元数据）、`signature_binding`（`account_signatures`、`identity_signatures`）、`signature_reply_binding`、`template`（`templates` + `template_files` 元数据）、`template_binding` | 内嵌图片与模板附件按内容哈希引用（WebDAV/S3 走独立加密 Blob；Gist/Gitee/Git 后端受体积上限约束） |
| **应用偏好与工作台视图**（`preferences`） | 开启 | `pref_general`（剔除桌面生命周期与路径）、`pref_appearance`、`pref_mail`（剔除离线窗口）、`pref_security`、`pref_compose`、`pref_profiles`、`pref_account_groups`（侧栏自定义账号分组与顶层混排顺序，剔除本机展开/折叠态）、`pref_sidebar`（侧栏导航编排、可移植置顶顺序与账号内虚拟「已归档」排序位置，剔除折叠态）、`pref_alert_rules`（通知静音发件人/账号、通知范围与角标排除账号）、`pref_translation`、`pref_assistant`、`pref_now`（含氛围背景模式与场景）、`pref_ai` | 仅同步跨设备有意义的字段，剔除本机窗口像素宽度、宿主通知/更新开关、MCP 与本地路径 |
| **OpenPGP 公钥与加密偏好**（`openpgp`） | 开启 | `openpgp_key`（`openpgp_keys.public_key` 按指纹无损合并）、`openpgp_sender_key`（`openpgp_sender_keys` 个人密钥绑定与默认加密/签名开关） | 仅含公钥与绑定偏好；若目标设备尚未持有对应私钥，`openpgp_sender_key` 暂存 `e2ee_sync_pending` 不误删远端绑定 |
| **敏感凭据与服务密钥**（`secrets`） | **关闭**（需用户显式开启） | `secret_account`、`secret_identity_smtp`、`secret_ai`、`secret_translation`、`secret_network`（需同时开启网络代理分类）、`secret_openpgp`（OpenPGP 个人私钥，接收设备以新生成的随机 256 位口令重新加密存入本机 `SecretStore`） | **独立于业务记录存储**；不含 OAuth `refresh_token`；关闭该开关的设备既不读取也不写入/删除远端 `secret_*` 记录；「清除云端凭据」发出的 `secret_openpgp` 墓碑不会删除本机已保存的 OpenPGP 私钥 |
| **网络代理配置**（`networkRoutes`） | **关闭**（需用户显式开启） | `pref_network`（默认网络代理路由设置）及账号/翻译/AI 路由字段 | 始终不同步“同步与备份”自身的专用网络路由 |
| **离线下载时间范围**（`offlineCache`） | **关闭**（需用户显式开启） | `pref_offline`（全局 `mail.offlineWindow`）、`account_offline`（单账号 `accounts.offline_window` 覆盖） | 默认关闭以免大容量主机配置撑满小容量设备；单文件夹 `keep_offline` 与已缓存正文始终仅保存在本机；`.mailxbak` 本地加密备份默认保留以便换机恢复 |

`pref_profiles` 保存分组定义和固定快捷键 `shortcutSlots`。分组 ID 跨设备不变；邮箱成员和默认发件账号通过账号别名映射到本机账号。已删除或本机尚不存在的邮箱不会出现在本机分组中；默认发件账号不可用时回退到自动选择。云同步保留本机的 `activeProfileId`，仅在所选分组已删除时回到“全部账号”。离线 `.mailxbak` 则会保存选中的分组，恢复时选中仍然存在的分组，否则回到“全部账号”。

`pref_account_groups`（`pref_account_groups:singleton`）独立保存侧栏「邮箱」区的自定义 `accountGroups` 与顶层 `accountTreeOrder`（不混入 `pref_sidebar`，旧版本客户端经 `passthrough_records` 原样加密透传而不会丢失）。同步时经 `account_id_aliases` 将成员与顶层账号键映射到本机账号 UUID，并通过 `StoredAccountGroupsProjection` 保留本机尚未同步到的云端账号成员关系，以免多端编辑互踩丢失；各分组展开 / 折叠状态始终留在本机 `localStorage`，不上传云端。

> **关于 `secret_*` 与配置记录拆分的意义**：若设备 A 开启了“凭据与 API 密钥”，设备 B 关闭了该开关，当设备 B 修改了某账号显示名或 AI 模型列表并触发推送时，由于 `secret_*` 是独立记录，设备 B 只合并并透传远端已有的 `secret_*` 记录（不解密、不改写、不写墓碑），**绝不会把设备 A 同步的加密凭据清空**。仅当用户显式执行“清除远端已同步凭据”操作时，才为 `secret_*` 写入删除墓碑。

### 2.3 账号危险连接选项与 OAuth 落地规则

当一台新设备从远端同步或从 `.mailxbak` 导入账号时：

1. **OAuth 账号**：同步载荷中 `auth_profiles.kind = oauth` 永不携带 `refresh_token` / `access_token`。导入到新设备后，该账号进入 `needs_reauth` 状态（后台同步任务暂停，账号列表与「设置 → 同步与备份」展示“需在本机重新登录”提示），待用户走完本机 OAuth 授权后恢复正常。
2. **自定义服务器的明文连接与证书指纹**：
   - **不加密明文传输（`connectionSecurity = none` / `http://`）**：**不会在同步或导入的新设备上静默启动明文连接**；落地后该端点进入 `needs_security_confirmation`（`CredentialTrust::NeedsConfirmation`）状态并暂停连接，需用户在当前设备的账号设置中显式确认后才生效。
   - **已确认的单张证书指纹（`trustedCertificate`）**：用户在任一设备通过证书确认弹窗亲手固定下来的 64 位小写十六进制 SHA-256 指纹，随端到端加密且受 AEAD / HMAC 认证的同步载荷（`certificatePinsSynced = true`）与 `.mailxbak` 同步到同一同步库的其他设备；落地时严格校验 64 位小写十六进制格式并拒绝 OAuth 与明文端点携带指纹，既避免多设备重复确认或配置变更后的同步死循环，也保持跨设备精确指纹固定（证书续期/替换或端点变更时仍会拦截并询问）。收到旧版客户端剥离了指纹的记录（`certificatePinsSynced = false`）时，按单端点 `(host, port, tls)`（EWS 为 `https://` URL，忽略用户名与 POP3 运行态探测字段）保留本机已有指纹。
3. **本机环回代理提示**：若同步过来的账号 `network_routes` 指向 `127.0.0.1` / `localhost` / `::1`，允许同步结构保留，但若连接失败时在诊断文案中明确提示代理来自跨设备配置，遵循“代理失败绝不回退直连”。

---

## 3. 密码学与信封规范

MailX workspace（[server/Cargo.toml](file:///C:/Users/Guqier/orca/workspaces/MailX/doliolid/server/Cargo.toml)）已包含 `argon2`、`chacha20poly1305`、`hkdf`、`sha2`、`getrandom`、`zeroize`、`subtle`，均无额外 C/CMake 工具链依赖，可提升至根 `Cargo.toml` workspace 依赖供 `core` 复用。

### 3.1 双密钥域与两级密钥层次

- **本机凭据域**：继续由各宿主注入的 `SecretStore`（macOS / iOS Keychain、Windows Credential Manager、Linux Secret Service、Android Keystore、Web `vault.enc`）管理。本机保护密钥**永不**导出或写入同步载荷。
- **同步加密域**：由用户设置的 **Sync Passphrase** 保护，采用 **KEK + DEK 两级密钥**：

```text
Sync Passphrase (UTF-8, NFC 规范化前不做破坏性裁剪) + slot.salt (16B CSPRNG)
        │
        ▼ Argon2id (默认 m = 65536 KiB, t = 3, p = 1, output = 32B)
   Slot KEK (32B, Zeroizing)
        │
        ▼ XChaCha20-Poly1305 解包 slot.wrappedDek (AAD = vaultId || slotId || slotKind || formatVersion)
   Vault DEK (32B 随机密钥，初始化 Vault 时生成一次)
        │
        ├─ HKDF-SHA256(salt = recordKey, info = "mailx-e2ee-sync-rec-v1")  ──▶ Record Key (32B)
        │       └── XChaCha20-Poly1305 (24B random nonce) ──▶ 单条记录 ciphertext
        │
        └─ HKDF-SHA256(salt = blobId,    info = "mailx-e2ee-sync-blob-v1") ──▶ Blob Key (32B)
                └── XChaCha20-Poly1305 (24B random nonce) ──▶ 加密二进制资产 blob
```

关键安全属性：

1. **无痛更换同步口令**：`keySlots` 为数组（目前只放 1 个 `kind: "passphrase"` 槽位）。修改同步口令只需生成新 `salt`、派生新 `KEK` 重新包装现有 `DEK` 并更新 `keySlots`，**无需下载和重加密所有记录与 Blob**。恢复密钥走同一条重包装路径：它直接还原 `DEK`，不占用额外槽位，也不改变文档格式（见 §3.3）。
2. **本机静默自动同步缓存**：用户输入一次 Sync Passphrase 解包出 `DEK` 后，仅将 **`DEK`（非明文口令）** 存入本机 `SecretStore`（键名 `mailx/e2ee-sync/vault-dek/<vault_id>`），重启后即可自动静默同步。用户可随时“锁定同步”（清除本机缓存的 DEK，需重新输入口令解锁）。
3. **严格 AAD 绑定与文档级完整性校验**：
   - 每条记录的 AAD 固定为规范字节串：`mailx-sync-rec-v1\0{vaultId}\0{kind}\0{id}\0{hlc}\0{deleted}\0{schemaVersion}`。
   - 即使攻击者控制了 WebDAV/S3/Gist 后端，也无法将一条记录的密文嫁接到另一条记录、伪造删除标记、篡改 HLC 时间戳或跨 Vault 重放。
   - 文档顶层附加 `documentMacB64 = HMAC-SHA256(metaKey, canonical(formatVersion, vaultId, tombstoneGcWatermarkHlc, appVersion, createdAtMs, sourceKind, sorted(recordKey, hlc, deleted, sha256(ciphertext))))`，防止恶意存储端做**文档级删减（静默删掉某条记录）**、篡改诊断头信息或**篡改 `tombstoneGcWatermarkHlc` 水位**。
   - **Fail-Closed**：文档级 MAC 或任意记录解密/认证失败时，拒绝应用并保持本地数据完整，绝不静默丢弃或用损坏结果覆盖本地数据。
4. **元数据最小化**：
   - 同步记录的逻辑 `id` 若本身是敏感信息（如 `sender_rule` 的主键是邮箱地址 `alice@example.com`），远端键名不放明文地址，而是使用 `HMAC-SHA256(metaKey, "sender_rule:" || address)` 截断/十六进制编码作为 `recordId`（`metaKey = HKDF(DEK, info="mailx-e2ee-sync-meta-v1")`），明文地址只在加密载荷内保存。
   - UUID 类主键（`accounts.id`、`signatures.id` 等）本身无语义，可直接作为 `recordId`。
5. **凭据脱敏与内存安全**：所有密钥字节使用 `zeroize::Zeroizing` 包装并在作用域结束后清零；未开启“凭据与 API 密钥”同步时，打包流程根本不调用 `SecretStore::get` 读取邮箱/AI/翻译密钥。

### 3.2 共享同步文档格式（`mailx-sync-v1`）

共享同步文档同时用于云端主文件（如 WebDAV/S3 的 `mailx-sync.v1.json` 或启用兼容模式时的 `mailx-sync.v1.zip`，Gist/Gitee 的 `mailx-sync.v1.json`）与离线备份包（`.mailxbak`）：

```json
{
  "format": "mailx-sync",
  "formatVersion": 1,
  "vaultId": "0194f1c2-...",
  "appVersion": "0.8.0",
  "createdAtMs": 1796800000000,
  "sourceKind": "cloudSync",
  "tombstoneGcWatermarkHlc": "0000000000000-0000-00000000",
  "updatedAtMs": 1796810000000,
  "updatedByDevice": "dev_7f2a9c10",
  "documentMacB64": "...",
  "keySlots": [
    {
      "id": "slot_primary",
      "kind": "passphrase",
      "kdf": {
        "alg": "argon2id",
        "mKiB": 65536,
        "t": 3,
        "p": 1,
        "saltB64": "..."
      },
      "nonceB64": "...",
      "wrappedDekB64": "..."
    }
  ],
  "records": {
    "account:550e8400-e29b-41d4-a716-446655440000": {
      "kind": "account",
      "id": "550e8400-e29b-41d4-a716-446655440000",
      "schemaVersion": 1,
      "hlc": "1796810000123-0000-dev_7f2a9c10",
      "deleted": false,
      "deletedAtMs": null,
      "nonceB64": "...",
      "ciphertextB64": "..."
    }
  },
  "inlineBlobs": {
    "<blob_id>": {
      "nonceB64": "...",
      "ciphertextB64": "..."
    }
  }
}
```

> 说明：
> - **WebDAV / S3**：`inlineBlobs` 为空，二进制资产存于同目录下 `blobs/<blob_id>.enc`（二进制头 `MXB1` + 24B nonce + ciphertext，AAD 绑定 `vaultId || blobId || plainSha256`）。
> - **GitHub Gist / Gitee**：小体积签名图可写入 `inlineBlobs`（或按需拆为独立 Gist 文件 `blob_<id>.b64`），并受严格体积预算限制（见第 5.3 节）。
> - **离线 `.mailxbak`**：默认采用标准 ZIP 容器封装 `sync.json` + `blobs/<blob_id>.enc`，便于任意大小签名图与模板附件无损离线导出与恢复。
> - **诊断元数据与业务解耦**：`appVersion`（纯 SemVer，无 OS/主机名指纹）、`createdAtMs`、`sourceKind`（`cloudSync` / `manualBackup` / `safetySnapshot`）与 `updatedByDevice` 均纳入 `documentMacB64` 认证且**严格只作排障与界面展示**（包括测试连接头部探测、设置页状态对账、合并与恢复预览弹窗）；任何协议兼容拦截与数据迁移逻辑**只依据 `formatVersion` 与每条记录的 `schemaVersion`**，严禁按 `appVersion` 分支。

### 3.3 恢复密钥

恢复密钥是 **`DEK` 本身的可读形式**，不是额外的密钥材料：用 BIP39 英文词表把 32 字节 `DEK` 编码为 24 个单词（256 位熵 + 8 位校验和）。它带来三个直接结果：

- **不改变格式**：同步文档、`.mailxbak` 与 `key_slots` 都不新增字段，`formatVersion` 不变，老版本客户端仍能读写同一份文档。
- **按需派生、从不落盘**：用户点「查看恢复密钥」并再次输入同步口令后，核心从解锁的 `DEK` 现算这 24 个词；同一个库每次得到同样的词，数据库、`SecretStore` 与日志里都没有它的副本。
- **重设口令 = 重包装密钥槽**：`decode_recovery_key` 还原 `DEK` 后，先以 `validate_remote_document` 校验文档 MAC，再走与「修改同步口令」相同的 `push_rewrapped_slot` 路径。记录一条都不用重加密。

安全性说明：

- 恢复密钥与同步口令同级：持有它即可解开全部同步数据，且**绕过 Argon2id**，因此强度完全依赖 256 位熵。界面上按口令级警告处理，文件内容只含词组与说明，不含 `vaultId` 等内部标识。
- 词表固定英文、大小写与空白不敏感，校验和错误、词数不足或生僻词都会得到 `SyncRecoveryKeyInvalid`，而不是含糊的「口令错误」。
- **用恢复密钥重设口令后，恢复密钥继续有效**（与 Cryptomator 一致）。要作废它只能更换 `DEK` 并重新加密全部记录与 Blob，代价极高，本期不做；文档与界面明确写出这一点。
- 导入他人恢复密钥不会破坏本地数据：MAC 校验失败即 `SyncRecoveryKeyInvalid`，不会写出坏密钥槽，也不会覆盖远端文档。

RPC 层面新增 `e2ee_sync_recovery_key`（查看）与 `e2ee_sync_reset_passphrase`（重设），`e2ee_backup_preview` / `e2ee_backup_import` 的 `passphrase` 改为可选并新增 `recoveryKey`，二者**恰好提供一个**；同时提供时返回 `validation`。两处口令字段都以 `SecretValue` 传入，不进入任何返回值或诊断日志。

---

## 4. HLC、记录合并与边界处理

### 4.1 混合逻辑时钟（HLC）

参考 `motty`，每条记录携带严格全序的 HLC：`{physical_ms: u64, logical: u16, device_id: String}`，编码为固定宽度字典序字符串 `"{physical_ms:013}-{logical:04}-{device_id}"`：

- **本地写入推进（Tick）**：取 `pt = now_utc_ms()`；若 `pt > last.physical_ms` 则 `(pt, 0, self_device_id)`，否则 `(last.physical_ms, last.logical + 1, self_device_id)`。
- **收到远端记录合并（Receive）**：`max_pt = max(now_utc_ms(), last.physical_ms, remote.physical_ms)`，按标准 HLC 规则递增 `logical`。
- **时钟漂移护栏**：若远端记录的 `physical_ms` 超前本机系统时间超过 **24 小时**，拒绝用其污染本机 HLC 推进并记入同步告警（防止某台设备系统时间错误设到 2099 年导致此后所有修改永远败诉）。
- **比较顺序**：先比 `physical_ms`，再比 `logical`，最后按 `device_id` 字典序兜底，保证任意两台设备在完全无中心协调的情况下收敛到一致结果。

### 4.2 90 天删除墓碑与过期设备防“诈尸”

- 删除任意可同步实体时，不直接从 `records` 中移除，而是将对应条目更新为 `deleted: true`、`deletedAtMs: now_ms`、`ciphertextB64: ""`（仍计入 AAD 认证防伪造），并推进 HLC。
- 当 `now_ms - deletedAtMs > 90 天` 时，允许同步客户端在推送时清理该墓碑，并同步推进文档头的 `tombstoneGcWatermarkHlc = max(watermark, purged_record.hlc)`。
- **过期离线设备保护**：若某台长期离线设备的本机 `last_synced_hlc < remote.tombstoneGcWatermarkHlc`（说明它可能错过已经被 GC 掉的删除墓碑），**禁止静默把本地旧记录直接推回远端复活**；先以远端为准标记差异并提示用户确认（仅保留确认需要恢复的项）。

### 4.3 合并顺序、引用完整性与前向兼容

单轮同步执行严格的 **Pull → Merge → Apply → Push** 流程：

1. **Fail-Closed 全量前置校验与拓扑顺序应用**：在写入任何 Blob、SQLite 表、系统凭据或 `settings.json` 之前，先调用 `prevalidate_wire_payloads` 完整解密并按线格式、领域约束与暂存 `AppSettings::normalized()` 校验本轮所有待应用的远端记录；任意单条记录损坏或解码失败即立即返回 `SyncCorruptData` 且保证本地状态零副作用。通过校验后，先写入二进制 Blob，再按依赖拓扑顺序逐条写入各实体的 SQLite 事务，最后将全部偏好单例合并进单次原子 `settings.json` 写入并同步凭据至 `SecretStore`：
   `accounts / connections / auth_profiles / routes` → `sender_identities / identity_smtp` → `signatures` / `templates` → `account_signatures` / `identity_signatures` / `signature_reply_default` / `account_reply_signatures` / `identity_reply_signatures` / `template_defaults` / `account_templates` / `identity_templates` → `mail_tags` → `sender_rules` → `settings.json` 偏好组。
   若因分类开关差异（例如关闭了“账号配置”但开启了“签名与模板”）导致某条绑定记录引用的父实体在本机不存在，该绑定记录保留在 `sync_pending_records` 中且不影响其他记录应用；对于已经被远端墓碑删除但仍保留本机缓存邮件的 OAuth 账号，`account_attention_lists` 在云同步状态统计中自动将其排除，并在另一台设备重新添加同一邮箱时通过非歧义去重键无损重绑远端 UUID。
2. **首次接入双已有设备去重**：
   - 首次接入已有 Vault 时，若本机没有可同步的邮箱账号，解锁后直接按所选分类合并。若已有账号，下载并解密远端元数据做**预检（Dry-Run Preview）**，向用户展示摘要（远端账号数/签名数/规则数）并检测潜在重复账号（按规范化 `email_address + protocol + host` 匹配但 `account.id` 不同）。
   - 提供清晰选择：**智能合并（推荐，重复账号保留本机 UUID 或对齐远端 UUID 后统一绑定） / 以远端覆盖本机配置 / 以本机覆盖远端**。
   - 本机已有可同步的邮箱账号时，首次合并前会尝试保存本机加密配置快照。从远端恢复或导入 `.mailxbak` 前也会尝试保存快照。快照存放在 `<data-dir>/sync-backups/`，最多保留最近 3 份。
3. **跨版本双向兼容与未知字段无损透传**：
   - `formatVersion > SUPPORTED_FORMAT_VERSION`：立即 **fail-closed** 停止同步，提示“远端同步格式版本较新，请升级 MailX 后再试”，绝不覆盖远端文件。
   - 单条记录出现当前版本不认识的 `kind` 或高于本机支持的 `schemaVersion`：本机跳过应用，但在 `sync_passthrough_records` 表中原样保留其原始密文信封；本机推送合并文档时**原样带回**，避免旧版客户端顺手抹掉新版客户端新增的数据类型。
   - **已知偏好记录内的增量字段前向兼容（Opaque JSON Preservation）**：针对全部偏好单例（`pref_*`、`account_order`），按静态已知字段表（涵盖全部 `skip_serializing_if` 可选字段）提取未知顶层键并按记录类型整体持久化到 `StoredSyncConfig::pref_opaque_fields`（下次应用同一记录时整份替换，支持远端删除键）；`project_pref_record_bytes` 直接按结构体字段声明顺序序列化 JSON（并在末尾确定性追加未知键），确保升级不触发全量重推、与旧客户端不因键排序差异产生 HLC 回弹，也不复活已清空字段。
   - **已发布旧客户端线格式兼容与枚举演进规则**：`pref_appearance` 通过字段顺序一致的线格式投影让 `foldQuotedReplies` 在三态下始终写出布尔值（`Always` 为 `true` + `quoteFoldMode: "always"`、`ConversationOnly` 为 `true` + `quoteFoldMode: "conversationOnly"`、`Never` 为 `false` 且省略 `quoteFoldMode`），确保已发布的 `mobile-v0.1.0-beta.1`（`bool` 反序列化）在全部三态下均可无错拉取；同时 `quoteFoldMode: "always"` 使新端能够准确区分“新版显式将 `ConversationOnly` 改回 `Always`”与“旧版 `beta.1` 回推无 `quoteFoldMode` 的 `true`”（仅后者保留本机 `ConversationOnly`，避免旧端降级）；未升级的桌面端/服务端 `v0.10.0` 在升级前会将 `ConversationOnly` 暂按 `Always` 处理，且拉取/首次接入遇到不同线编码但语义等价的远端 `pref_appearance` 时直接复用远端密文信封、不触发 HLC 递增或无意义回推。读取端同时兼容布尔、字符串与 `quoteFoldMode` 键，并在收到省略新字段（如 `windowTranslucency`、`ambientMode`、`archivedPlacements`）的旧客户端写入时保留本机值（旧版客户端因不持有新字段会产生至多一次有界回写后收敛）。非向后兼容的枚举语义变更必须递增 `schema_version`；对于同一 `schema_version` 内未来客户端新增的未知**字符串**枚举变体（涵盖顶层偏好枚举及嵌套的 `AiProtocol`、`ThinkingLevel`、`ServiceRoute` / `DefaultNetworkRoute`、`AiThinkingOverride` 与离散等待秒数/目标语言白名单），读取端宽容处理而非以 `FatalFailure` 永久暂停同步——其中未知 `AiProtocol` 连接（连同指向它的 `defaultModel`/`translationModel` 与 `secret_ai:<id>` 凭据）经 `StoredSyncConfig::ai_opaque` 无损透传保存，不会在本机后续同步或编辑 AI 设置时被抹除或误发凭据墓碑；其余标量/枚举级字段回退会在本机 `settings.json` 中落盘为当前版本合法默认值，仅当用户随后在旧版本客户端显式修改该偏好分组时才会以回退值写回远端。`pref_sidebar` 的 `pinnedItems` 与 `archivedPlacements` 均逐项宽容解码，忽略未来新增的未知变体。

---

## 5. 远端存储抽象与后端适配

在 `core/src/e2ee_sync/transport/` 中定义统一的异步抽象与共享传输基座：

- **单传输实例 HTTP/1.1 Keep-Alive 连接池（`SyncHttpPool`）**：按 `(scheme, host, port, certificate_pin)` 隔离复用同一 `NetRoute` 下的长连接，降低多步探测/拉取/推送的 TLS 握手开销；仅在 `ready()` 失败、`try_send_request` 尚未发出请求体或 RFC 幂等方法（`GET` / `HEAD` / `PROPFIND` / `MKCOL` / `PUT`）遇到过期长连接断开时自动重建连接，绝不重发中途断开的 `POST` / `PATCH` 非幂等写请求；对 `PUT` / `POST` / `PATCH` / `MKCOL` 显式补齐 `Content-Length`（含空请求体 `0`）以兼容严格反向代理与 WebDAV 服务器。
- **统一限流识别与退避（`SyncRateLimited`）**：统一识别 7 家后端的 `429 Too Many Requests`、`503 SlowDown` / `RequestLimitExceeded` 与携带 `Retry-After` / `X-RateLimit-Remaining: 0` / 明确限流正文的 `403`（绝不将 `401` 或普通权限 `403` 误判为限流），向上传递 `Retry-After` 秒数供调度器按瞬态限流退避，不触发致命暂停。
- **全路径 CAS 重试闭环**：不仅常规同步循环，修改同步口令、恢复密钥重设口令（`push_rewrapped_slot`，同时防范并发口令槽位变更）与清除云端凭据（`clear_remote_secrets`，每轮单调推进远端凭据 HLC）均走统一 `MAX_CONFLICT_RETRIES` 乐观锁重试闭环，并在确认重拉后 ETag 未变化时安全降级规避损坏条件代理的假 `412`；若操作期间远端含未应用记录，自动清空本地远端水位以确保下次同步完整拉取。
- **结构化零 PII 诊断事件**：同步、连接测试、改口令、清凭据、远端恢复与备份导入失败时发射 `DiagnosticEvent::E2eeSyncFailure`，后续恢复时发射 `DiagnosticEvent::E2eeSyncRecovery`，仅记录后端枚举、操作阶段、固定 `ErrorCode` 与耗时，不含 URL、路径、仓库名、邮箱、证书或 ETag。

```rust
pub trait SyncTransport: Send + Sync {
    fn supports_external_blobs(&self) -> bool;
    fn test_access(&self) -> BoxFuture<'_, Result<(), SyncTransportError>>;
    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>>;
    fn probe_with_hint<'a>(
        &'a self,
        known_etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<RemoteProbe, SyncTransportError>>;
    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>>;
    fn put_document<'a>(
        &'a self,
        bytes: Vec<u8>,
        condition: PutCondition<'a>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>>;
    fn get_blob<'a>(
        &'a self,
        blob_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, SyncTransportError>>;
    fn put_blob<'a>(
        &'a self,
        blob_id: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<(), SyncTransportError>>;
}
```

### 5.1 WebDAV 适配器（吸收 `dbx` 与 `motty` 的兼容经验）

面向 Nextcloud、坚果云、群晖、Nginx DAV、OpenList / AList、InfiniCLOUD 等常见服务：

- **按需目录创建与坚果云 `409` 兼容**（吸取 `dbx` `#6448` 与 `motty` 经验）：集合目录路径统一以单个 `/` 结尾；已确认父目录存在或携带 `IfMatch` 更新现有文件时跳过前置 `MKCOL`（同样按需缓存 `blobs/` 目录确认状态），避免在坚果云等限流严格的 WebDAV 上每次同步产生冗余 `MKCOL 409`；当 `PUT` 返回 `404` / `409` 时经 `PROPFIND Depth: 0` 核实父目录是否真实存在——父目录确实缺失才自动创建并重试或返回 `SyncDirectoryMissing`，父目录已存在时对 `IfMatch 404` 映射为 `Conflict`、对瞬态 `409` 映射为可重试 `Unavailable`。读取端（`GET`/`HEAD`）遇到未创建父目录返回的 `409` 视作远端尚未初始化。
- **乐观锁与 ETag 兼容**（吸取 `motty` 经验）：
  - 首次创建（`PutCondition::CreateNew`）发送 `If-None-Match: *`，并在服务端对不存在路径误返 `412` 时经 `probe` 二次确认后回退；
  - 强 ETag（`"..."`）使用标准 `If-Match: <etag>`；
  - 弱 ETag（`W/"..."`，如 Apache `mod_dav` / InfiniCLOUD）完整保留 `W/` 前缀写入 WebDAV `If: ([W/"..."])` 条件头；
  - `HEAD` 返回 `405` 或缺失 `ETag` 响应头时，经 `PROPFIND Depth: 0` 解析 `207 Multi-Status` XML 中的 `<getetag>`；
  - 写入收到 `412 Precondition Failed` 时在最外层 CAS 循环（同步、改口令、重设口令、清凭据统一复用）自动重拉、重合并并重试（最多 3 次）；若重拉后 ETag 与前一次完全一致（损坏的条件写代理），下一次重试才降级为 `PutCondition::Unconditional`，不在传输层内部盲目无条件覆写。
- **重定向安全边界**（吸取 `motty` AList 302 经验）：同源 `301/302/307/308` 最多跟随 5 跳；非 `GET` 的跨主机重定向一律拒绝（`RedirectBlocked`）；跨主机 `GET` 下载（如 AList / OpenList 302 CDN 直链）先通过 `PROPFIND` 获取 `<getetag>`，**剥离 `Authorization` 与 `Cookie` 请求头**后仅跟随 HTTPS（或显式开启允许 HTTP 时）下载，下载完成后复核 `<getetag>`。
- **`.zip` 容器兼容**（吸取 `dbx` Zotero/严格 WebDAV 经验）：当用户配置的远端路径以 `.zip` 结尾时，自动将 `sync.json` 打包为 `application/zip` 上传，下载时按魔数自动识别 JSON 或 ZIP。

### 5.2 S3 兼容存储适配器

面向 Cloudflare R2、Backblaze B2、MinIO、阿里云 OSS、腾讯云 COS、AWS S3：

- 复用 `core` 现有 `hyper` + `core/src/net/` + `SyncHttpPool`，手写轻量 **AWS Signature Version 4（SigV4）**，不引入重型 AWS SDK。
- 空 Region 默认回退 `us-east-1`（避免 MinIO / AWS S3 / OSS 拒绝 `auto`；Cloudflare R2 同时接受 `auto` 与 `us-east-1`）。
- 表单默认启用 **Path-Style**；同时当 Bucket 名含 `.` 或大写、Endpoint 为 IP / `localhost`、或域名为 `*.r2.cloudflarestorage.com`（通配证书不覆盖双级子域）时自动强制 Path-Style；Virtual-Hosted 模式下若 Endpoint 主机名已带 `<bucket>.` 前缀则不重复拼接。
- `test_access` 同时将 `416 Range Not Satisfiable`（0 字节对象上的 `Range: bytes=0-0` 探测）视作可达；`test_access` 与 `GET` 收到 `404` 时解析 S3 XML `<Code>`，严格区分 `NoSuchBucket`（映射 `SyncResourceNotFound`）与 `NoSuchKey`（远端尚未初始化）。
- 支持条件写（`If-None-Match: *` / `If-Match`），同时将 S3 `409 Conflict`（如 `ConditionalRequestConflict`）与 `IfMatch` 下的 `404 NoSuchKey` 统一映射为 `Conflict` 触发 CAS 重试；仅当服务端返回 `501` 或 `400` 且错误码为 `NotImplemented` / `UnsupportedHeader` 时经 `HEAD` 复核 ETag 后优雅降级；若网关 `PUT 200` 未回传 `ETag`，清空本机远端水位以迫使下次探测重新拉取（避免 `PUT` 后额外 `probe()` 误将并发他机写入的 ETag 记为本机版本）。
- 二进制资产独立存放于 `<prefix>/blobs/<blob_id>.enc`，幂等上传。

### 5.3 GitHub Gist / Gitee 代码片段适配器

- 使用个人访问令牌（PAT，写入 `SecretStore`，最小权限仅需 `gist` / `gists` scope）与私有 Gist/Snippet ID（支持粘贴完整 URL 自动提取 ID，留空则首次同步自动创建私密片段并回填 ID），并支持可选自定义 `apiUrl`（如 GitHub Enterprise Server）。
- **Gitee API v5 兼容**：鉴权通过 `access_token` 查询参数传递（并在同域 `gitee.com` 截断大文件 `raw_url` 下载时附带，绝不向第三方域名泄露）；`PATCH` 更新固定携带 `description`；响应解析兼容单元素数组 `[{...}]` 与字符串化 `files` 字段。
- **连接测试、轻量探测与版本校验**：留空 ID 时 `test_access` 请求 `GET /gists?per_page=1` 真实校验令牌与代理；已填写 ID 遇到 `404` 返回 `SyncResourceNotFound`（不误报连接成功）；GitHub 模式下 `probe_with_hint`（当本地水位为 40 位十六进制提交 SHA）与 `PATCH` 前的 `IfMatch` 优先请求轻量端点 `GET /gists/{id}/commits?per_page=1` 比对最新提交版本，避免每次前台探测与推送前置校验重复下载整份 Gist 正文（历史版本回退 `GET /gists/{id}`）；Gitee 按文件内容 SHA-256 校验并发修改。
- **桌面端 GitHub CLI（`gh`）免存令牌**：桌面宿主向 `CloudSyncManager` 注入 `GithubCliTokenResolver`；当 GitHub Gist 留空访问令牌时，按需静默执行 `gh auth token --hostname <host>`（Windows 附加 `CREATE_NO_WINDOW`、3 秒超时、关闭 stdin）仅在内存中获取令牌，不落盘；实际 Gist 请求仍经 MailX 独立 `NetRoute` 发起。
- **体积与资产约束**：
  - GitHub Gist API 对单文件超过 ~1 MiB 会截断内容（需走 `raw_url`），Gitee 限制更严格；
  - 因此在单文件后端（Gist / Gitee / Gitea / GitLab / CNB）下：小体积签名内嵌图（单图 ≤ 256 KiB、所有内联资产总计 ≤ 2 MiB）随 `inlineBlobs` 同步；超出上限的模板大附件或图片**不会导致整次同步失败**，而是跳过该二进制附件上传、同步其余全部文本与元数据，并在同步状态区给出清晰提示（建议改用 WebDAV 或 S3 同步大附件）。

### 5.4 Gitea / GitLab / CNB 私有仓库单文件提交适配器

三者采用统一交互模型（访问令牌 + 可选服务器地址 + 已有私密仓库 `owner/repo` + 文件路径 `mailx/mailx-sync.v1.json`，支持直接粘贴仓库完整 URL 并自动清理 `/api/v1`、`/api/v4`、`api.cnb.*` 及网页路径后缀），每次同步形成一次 Git 提交，旧版本保留在仓库历史中：

- **Gitea（兼 Forgejo / Gogs）**：默认 `https://gitea.com`，令牌仅需 `write:repository`，走 `/api/v1/repos/{owner}/{repo}/contents/{filepath}`（`Authorization: token <PAT>`）。在单传输实例内缓存仓库元数据（`default_branch` / `empty`，并在向空仓库首次写入成功后自动失效缓存）；`probe()` 优先请求父目录列表获取目标文件 `sha`（不下载 Base64 正文与 `/raw/`），仅在大目录未命中时回退单文件元数据；当 `fetch_document` 遇到大文件内联 `content` 为空且 `size > 0` 时自动回退 `/raw/` 下载；利用文件 `sha` 实现原生乐观锁 CAS（`409`/`422` 触发自动重拉合并）。
- **GitLab 项目**：默认 `https://gitlab.com`，令牌仅需 `write_repository`，优先使用 `Authorization: Bearer <token>` 调用 `/api/v4/projects/{encoded_repo}/repository/files/{encoded_path}` 并缓存项目默认分支，写入前校验远端文件是否存在以准确选择 `POST`/`PUT` 并携带 `last_commit_id`；先判限流（`429` 或限流 `403` 直接返回 `RateLimited`，不误走回退），仅在权限不足类 `403`（如仅具 `write_repository` scope）时自动无缝回退至内置 `GitSmartHttpTransport`（`oauth2:<token>`）。
- **CNB 仓库**：默认 `https://cnb.cool`，令牌仅需 `repo-code:rw`。采用 `core` 内置的**纯 Rust 内存级 Git Smart HTTP v1 传输器**（`transport/git_http.rs`，基于 `flate2` + `sha1` 与 `SyncHttpPool`，`upload-pack` 响应上限提升至 128 MiB），无需安装外部 `git` 客户端也不在磁盘建立临时克隆目录；兼容 `0001`/`0002`/`ERR ` pkt-line 与标准 `receive-pack` 能力行格式（`\0 report-status agent=MailX ...`，无尾换行）；`test_access` 直接验证 `git-receive-pack` 写权限；在 `refs_map` 中按准确分支名匹配、`fetch_document` 顺带缓存单次 `RepoSnapshot`（供随后 `put_document` 在远端分支头未变化时直接复用、免去第二次 `git-upload-pack` 并在取出后立即释放内存），采用目标文件 **Git Blob OID** 做文件级 CAS（先校验 `CreateNew`/`IfMatch` 条件再执行同内容短回路，保留普通文件 `100644`/`100755` 权限位；同一仓库其他文件产生无关提交时自动重试保留，静态权限/保护分支拒绝则直接报鉴权或不可用错误）。

### 5.5 离线加密备份（`.mailxbak`）

- 与云同步复用同一套 `mailx-sync-v1` 序列化、加密信封、脱敏规则与拓扑应用引擎，确保**零重复逻辑**。
- 导出时独立输入本次备份密码（不依赖是否启用了云同步），可选是否包含敏感凭据；写入目标由桌面宿主经系统“另存为”对话框选定，采用临时文件 + 原子替换。
- 导入时先校验魔数、版本、解密并输出预检报告（包含新增/更新数量、需重登 OAuth 账号、需确认危险连接账号），用户确认后自动生成本地安全快照再事务性应用。

---

## 6. 网络路由、危险选项与安全边界

1. **独立同步路由（`ServiceRoute`）**：
   - 复用 [settings.rs](file:///C:/Users/Guqier/orca/workspaces/MailX/doliolid/core/src/settings.rs#L825-L925) 中 AI 与翻译已使用的 `ServiceRoute`（`Direct` 或 `Custom { proxy_kind, host, port, username }`，代理密码存 `SecretStore` 键 `mailx/e2ee-sync/proxy-password`）。
   - 所有云同步 HTTP/HTTPS 流量必须经 `core/src/net/` 建立连接；**代理失败绝不静默回退直连**，不借用任何邮箱账号代理。
   - 同步路由配置本身属于本机专属，不参与跨设备同步。
2. **自建后端的危险选项**：
   - 仅对用户自定义端点的 **WebDAV**、**S3 兼容存储**，以及填写了**非官方自建域名**的 GitHub Enterprise / Gitee / Gitea / GitLab / CNB 实例开放，沿用[用户自定义服务器的危险选项](network-security.md#用户自定义服务器的危险选项)：
     - 默认强制 HTTPS + 操作系统信任库校验；
     - 允许用户在界面显式确认开启**不加密 HTTP**（例如局域网内自建 WebDAV/MinIO/Gitea）或**信任单张证书**（保存 SHA-256 指纹，证书变更即重新失败询问；已吊销/签名无效证书需更强勾选确认）；
     - 同步后端端点（URL / 主机 / 端口）变化时自动撤销旧危险确认；开启后表单与状态区持续显示醒目标记；不提供全局开关。
   - 官方托管域名（`github.com` / `api.github.com`、`gitee.com`、`gitea.com`、`gitlab.com`、`cnb.cool` / `cnb.build` 及空默认地址）强制标准 HTTPS，前后端均禁止开启任何危险选项。
   - 说明：尽管端到端密文在 HTTP 传输下本身仍受 AEAD 保护，但 HTTP 会明文暴露 WebDAV Basic Auth / S3 请求元信息，确认弹窗文案必须如实告知此风险。
3. **凭据与日志边界**：
   - 任何云端 Token、WebDAV 密码、S3 Secret Key、同步口令、DEK 与待同步邮箱密码均以 `SecretValue` 经写入型接口传入后端，**永不经读取接口回传前端**，永不写入诊断日志（`logs/`）或错误详情。
   - 诊断日志只记录同步后端类型、阶段（probe/pull/merge/push）、耗时、记录计数与固定错误码，不记录 URL、Bucket 名、Gist ID、账号邮箱或服务器原文。

---

## 7. 静默后台同步调度与本地存储

### 7.1 `CloudSyncScheduler` 状态机

调度器驻留于 `core`（由宿主注入 `tokio` 运行时，与现有 `SyncManager` 平行），仅在同步已配置、已启用自动同步且本机 `SecretStore` 已解锁 DEK 时自动运行：

```text
业务写入 (SQLite 短事务标脏 / settings.json 保存)
        │  发送内存信号 DirtySignal (非阻塞)
        ▼
  ┌──────────────────────────────────────────────────────────┐
  │                 CloudSyncScheduler                       │
  │                                                          │
  │  Idle ──(DirtySignal)──▶ Debouncing                      │
  │                              │  • 静默防抖：10s (有新变更重置) │
  │                              │  • 最长等待：30s (防止饥饿)   │
  │                              ▼                           │
  │                           Running (Single-Flight)        │
  │                              │  • 运行期间新变更置 pending   │
  │                              │  • Pull → Merge → Apply → Push │
  │                              ▼                           │
  │                    (pending ? 再进 10s 防抖 : Idle)       │
  └──────────────────────────────────────────────────────────┘
```

完整触发矩阵：

| 触发源 | 行为 | 设计目的 |
| --- | --- | --- |
| **冷启动** | 启动后延迟 **5 秒**执行一次同步（先 `probe` + 有本地 `dirty` 则合并推送） | 避开冷启动窗口渲染与首轮 IMAP 连接高峰 |
| **本地配置变更** | **Debounce 10 秒 / Max-Wait 30 秒** 后触发一次同步 | 连续调整多个设置或反复编辑签名时自动合批，避免请求风暴与 Gist 版本膨胀 |
| **前台低频轮询** | 窗口在前台时每 **15 分钟**调用一次 `probe_with_hint()`（仅查 `ETag` / 提交版本，仅当两侧均无 ETag 时才回退 `updated_at` 比对） | 远端无变化时几乎零流量、零解密开销；发现变化再拉取合并，规避 1 秒时间戳精度碰撞 |
| **前台唤醒** | 窗口从后台/休眠切回前台，且距上次同步超过 **2 分钟**，执行一次 `probe_with_hint()` | 切到另一台电脑工作时迅速感知刚刚同步的配置 |
| **应用退出** | 若仍有未推 `dirty` 变更处于防抖等待期，立即冲刷并设 **3 秒超时** | 尽力送出临关闭前的改动；超时绝不卡死退出，`dirty` 已持久化在 SQLite，下次启动自动补推 |
| **用户手动触发** | 「设置 → 同步与备份」点“立即同步”，取消等待立即执行并重置退避 | 即时反馈 |
| **失败退避** | 网络/5xx 按 `30s → 2m → 10m → 30m` 指数退避；`SyncRateLimited` 优先遵循服务端 `Retry-After`（裁剪至 `30s..=3600s`）作为瞬态退避；`401/403`、口令不匹配、`formatVersion` 过高则停止自动重试并暴露需人工处理状态 | 不刷爆远端限额、不弹窗打扰读信 |

### 7.2 本地 SQLite 同步元数据表（新增迁移草案）

严格遵守[数据库迁移与启动](database-migrations.md)（持锁短事务内完成本地读写，**持锁期间绝不做网络 I/O**）：

- `e2ee_sync_state`（单行配置与水位表）：
  - `device_id TEXT NOT NULL`（首次生成并持久化，不随导出迁出）
  - `vault_id TEXT`
  - `last_hlc TEXT NOT NULL`（本机单调推进的最新 HLC）
  - `last_remote_etag TEXT` / `last_remote_updated_at TEXT`
  - `last_synced_hlc TEXT`（用于比对远端 `tombstoneGcWatermarkHlc`）
  - `last_sync_at TEXT`、`last_error_code TEXT`
- `e2ee_sync_records`（本地记录跟踪与墓碑表）：
  - `record_key TEXT PRIMARY KEY`（`{kind}:{record_id}`）
  - `kind TEXT NOT NULL`、`record_id TEXT NOT NULL`
  - `hlc TEXT NOT NULL`
  - `deleted INTEGER NOT NULL CHECK (deleted IN (0, 1))`
  - `deleted_at_ms INTEGER`
  - `dirty INTEGER NOT NULL CHECK (dirty IN (0, 1))`
  - `payload_hash TEXT`（避免无实际变化的重复标脏与推送）
- `e2ee_sync_passthrough`（前向兼容透传表）：
  - `record_key TEXT PRIMARY KEY`、`envelope_json TEXT NOT NULL`、`hlc TEXT NOT NULL`
- `e2ee_sync_pending`（乱序或缺失父实体时的暂存表）：
  - `record_key TEXT PRIMARY KEY`、`kind TEXT NOT NULL`、`envelope_json TEXT NOT NULL`、`hlc TEXT NOT NULL`
- `e2ee_sync_blob_cache`（已上传/已同步远端 Blob 索引，避免重复上传同一内容哈希）：
  - `blob_id TEXT PRIMARY KEY`、`plain_sha256 TEXT NOT NULL`、`remote_present INTEGER NOT NULL`

业务写操作（保存账号、改签名、改标签、改发件人规则等）在**同一 SQLite 事务内**以 `SyncOrigin::LocalUser` 更新对应 `e2ee_sync_records`（推进 HLC 并置 `dirty = 1`），事务提交后再发送内存信号唤醒 `CloudSyncScheduler`；`settings.json` 保存成功后同样标脏对应偏好组记录。

### 7.3 防同步回环与业务模块热联动

- **防回环（`SyncOrigin::RemoteApply`）**：拉取并应用远端记录时，写库和更新 `settings.json` 必须走 `SyncOrigin::RemoteApply` 路径——直接记录远端 `hlc` 与 `payload_hash` 并保持 `dirty = 0`，**绝不触发 `DirtySignal`**，避免“拉取 → 应用 → 标脏 → 再次推送”的死循环。
- **净变更检查**：防抖到期准备推送时，若重新计算的 `payload_hash` 与上次已同步值一致（例如用户在 10 秒窗口内把开关改了又改回），直接清脏并跳过网络写请求。
- **应用后热联动**：
  - 账号/连接/路由/凭据因远端拉取发生变化后，通知 `SyncManager` 启动新就绪账号或重建受影响账号连接；落入 `needs_reauth` / `needs_security_confirmation` 的账号显式保持暂停。
  - 偏好组因远端拉取更新后，经 `SettingsStore` 正常递增快照修订号并广播 `SettingsChanged`（同步刷新主窗口与所有已打开的写信窗口）；签名、模板、标签、发件人规则同步发出对应领域刷新事件。

---

## 8. 代码落位、RPC 契约与设置页界面

### 8.1 仓库模块落位（遵循 Tier 1 边界）

```text
core/src/e2ee_sync/
  mod.rs                # CloudSyncService 门面与对外 DTO（ts-rs）
  crypto.rs             # Argon2id / HKDF / XChaCha20-Poly1305 / key_slots / AAD / Blob 加密
  hlc.rs                # HLC 时钟、编码、比较与漂移护栏
  model.rs              # SyncDocument / SyncRecord / RecordKind / 分类开关 / 脱敏边界
  collector.rs          # 从 SQLite / settings.json / SecretStore 采集与拓扑应用 Layer 1 实体
  merge.rs              # 记录级 HLC 合并、90 天墓碑、首次去重预检与前向透传
  backup.rs             # 离线 .mailxbak ZIP 导出 / 预检 / 恢复与本地安全快照
  scheduler.rs          # CloudSyncScheduler（Debounce / Max-Wait / 轮询 / 退避 / 退出冲刷）
  transport/
    mod.rs              # SyncTransport trait 与统一错误分类
    webdav.rs           # WebDAV（尾斜杠 MKCOL / 弱 ETag If 头 / 302 限制 / .zip 兼容）
    s3.rs               # 轻量 SigV4 S3 兼容客户端
    gist.rs             # GitHub Gist / Gitee Snippet 客户端
    gitea.rs            # Gitea / Forgejo 仓库文件客户端
    gitlab.rs           # GitLab 仓库文件客户端
    cnb.rs              # CNB 仓库文件客户端
    git_http.rs         # 仓库文件后端共享 HTTP 辅助
host-rpc/               # 注册宿主无关的 e2ee_sync_* 领域 RPC 命令
desktop/                # 承载系统文件保存/打开对话框（.mailxbak 路径选择）与窗口焦点/退出钩子
mobile-ffi/             # 承载移动端沙盒 `.mailxbak` 导出/预览/导入桥接与后台/退出有界冲刷
frontend/src/features/settings/
  sync-backup-pane.tsx  # 桌面端「设置 → 同步与备份」主面板
mobile/src/features/settings/
  SyncBackupSection.tsx # 移动端「设置 → 同步与备份」主面板
mobile/src/lib/
  e2ee-sync-helpers.ts  # 移动端同步后端校验、恢复密钥规整与跨端账号状态辅助
```

> **多宿主门控**：核心同步/备份命令归口 `host-rpc` 与 `CoreRpcClient`。桌面端（Tier 1）完整开放；`server/`（自托管 Web 宿主）与浏览器预览模式通过 `frontend/src/lib/host/capabilities.ts` 按宿主策略门控，不写伪无操作桩（遵循 `bun run guardrails:check`）。

### 8.2 核心 RPC 命令草案（均不返回任何密钥明文）

| 命令 | 职责 |
| --- | --- |
| `e2ee_sync_status` | 返回配置摘要（脱敏）、后端类型、分类开关、自动同步开关、当前状态（`unconfigured` / `locked` / `idle` / `debouncing` / `syncing` / `error`）、待推送变更数、上次同步时间、待处理事项（需重登 OAuth 数 / 需确认安全数 / Gist 跳过附件数） |
| `e2ee_sync_save_config` | 保存同步后端、分类开关、自动同步开关、独立 `ServiceRoute` 与危险选项确认；凭据字段按写入型 `SecretValue` 进 `SecretStore` |
| `e2ee_sync_test_connection` | 经指定同步路由探测远端连通性、鉴权状态、证书摘要（用于信任单张证书弹窗）与远端是否已存在 Vault |
| `e2ee_sync_setup_or_unlock` | 输入 Sync Passphrase（或可选 24 词 `recoveryKey` + 新 Sync Passphrase）：若远端为空则初始化新 Vault（提供 `recoveryKey` 时若远端为空直接报错）；首次接入已有 Vault 时用口令或恢复密钥解包 DEK，本机已有账号则返回预检报告并等待确认，确认后再重包装口令槽（恢复密钥路径）并合并，空实例直接应用。应用时将 DEK 缓存在 `SecretStore` |
| `e2ee_sync_change_passphrase` | 验证旧口令（或已解锁状态）后，用新口令重包装 `key_slots` 中的 `wrappedDek` 并推送更新 |
| `e2ee_sync_recovery_key` | 用当前同步口令解锁后，返回 `DEK` 的恢复密钥（24 个单词）；不落盘、不缓存 |
| `e2ee_sync_reset_passphrase` | 用恢复密钥还原 `DEK` 并通过文档 MAC 校验后，设新口令并重包装密钥槽；本机随即保持解锁 |
| `e2ee_sync_lock` / `e2ee_sync_disconnect` | 锁定（清除本机缓存 DEK）或断开同步配置（可选是否保留本地数据，默认绝不删除本地业务数据） |
| `e2ee_sync_run_now` | 立即触发一次同步（绕过防抖并重置退避） |
| `e2ee_sync_clear_remote_secrets` | 显式为所有 `secret_*` 记录写入删除墓碑并推送，清空远端已同步凭据 |
| `e2ee_backup_export` / `e2ee_backup_preview` / `e2ee_backup_import` | 离线 `.mailxbak` 加密导出、解密预检、应用恢复（桌面端文件路径由原生对话框产出） |

同步状态变化通过核心事件总线推送 `e2eeSyncChanged` 事件，前端实时刷新状态徽章，无需轮询。

### 8.3 「设置 → 同步与备份」界面结构

位于设置弹窗导航的「同步与备份」（`sync-backup-pane.tsx`），遵循[界面设计语言](ui-design.md)的无分割线留白分组与 `ErrorNotice` 错误提示规范：

1. **状态总览与操作条**
   - 状态徽章（未配置 / 需要解锁口令 / 已同步 · 刚刚 / 等待同步 · N 项变更 / 同步中 / 同步异常）+ 上次同步时间 + 当前后端摘要。
   - 快捷动作：**立即同步**、**解锁**（锁定时出现）、**暂停/恢复自动同步**。
   - **待本机处理提示条**（仅存在时显示）：列出跨机同步进来需要本机操作的账号（“N 个 OAuth 账号需要重新登录”“M 个自建服务器需要确认连接安全”），一键跳转对应账号设置；若使用 Gist/Gitee 且有超大附件被跳过，此处温和提示。
2. **远端同步配置**
   - 后端切换：WebDAV / S3 兼容 / GitHub Gist / Gitee（凭据输入框为写入型，已保存时显示“已配置”占位与清除按钮）。
   - **测试连接**按钮；自建 WebDAV / S3 按需触发危险选项显式确认弹窗，并在开启后持续显示安全提示标。
   - 折叠的**网络路由**区：直接复用 `frontend/src/features/settings/proxy-rows.tsx`。
   - **同步加密口令**区：初始化/解锁入口、修改同步口令、锁定本机、重置/断开同步。
3. **同步范围与时机**
   - 5 个分类开关：**账号配置**、**凭据与 API 密钥**（默认关闭，下方标注“不含 OAuth 登录态，新设备需重新登录”并提供“清除远端已同步凭据”次要操作）、**签名与模板**、**标签与发件人规则**、**应用偏好**。
   - **自动静默同步**开关（说明修改后延迟合批静默同步，不打扰阅读）。
4. **本地加密备份（`.mailxbak`）**
   - **导出加密备份**：弹窗输入备份密码 + 勾选是否含敏感凭据 → 原生保存对话框。
   - **从备份恢复**：选择 `.mailxbak` → 输入密码 → 展示预检差异与合并方式 → 自动保存本地安全快照后恢复。

### 8.4 主界面右上角同步动态图标

当存在活跃的云同步任务（`syncing`，含防抖触发的后台自动同步与手动触发同步）时，在主窗口标题栏右上角展示一个醒目的同步动态指示图标：

- **插槽与排序**：经 `TitleBarActions` 挂载于 `trailing` 插槽（位于明暗模式按钮左侧，与 MCP 状态图标、更新提示按钮同属条件指示组并固定 `order`，与左侧 `leading` 的“全部邮箱刷新按钮”清晰区分）。
- **按需出现与防闪烁**：仅在存在活跃同步任务时显示，空闲（`idle`）或未配置（`unconfigured`）时完全隐藏，不常驻占用标题栏空间；设约 400ms 最短展示时长，避免极快完成的轻量同步造成视觉闪烁。
- **高亮区分色与动效**：采用独立于其他状态标识的高亮色（例如浅色 `cyan-600` / 深色 `cyan-400` 等高辨识青蓝高亮色，刻意与绿色 MCP 已连接点、蓝色邮件未读点、琥珀色星标和红色错误区分）配旋转/动态同步图标；尊重 `prefers-reduced-motion`（系统开启减少动态效果时保持静态高亮图标）。
- **交互与故障隔离**：使用带 `data-window-no-drag` 的 `IconButton`，悬停 Tooltip 显示当前同步状态（如“正在同步配置…”），点击直接打开「设置 → 同步与备份」；带纯状态无障碍标签，且包裹在 `FailureBoundary` 内确保异常不影响主窗口与阅读体验。

---

## 9. 分期实施与验证要求

### 9.1 分期路线

- **Phase 1：密码学信封 + Layer 1 采集/应用 + 离线 `.mailxbak`**
  - 将 `argon2`、`chacha20poly1305`、`hkdf`、`getrandom`、`subtle` 提升至 workspace 依赖；
  - 实现 `crypto.rs`、`model.rs`、`collector.rs`、`backup.rs`（含 OAuth 剥离、危险选项落地待确认、凭据脱敏、本地安全快照）；
  - 跑通 `.mailxbak` 导出、预检、导入全套单测与「设置 → 同步与备份」的备份区块。
- **Phase 2：HLC 增量引擎 + 静默调度器 + WebDAV & S3 后端**
  - 新增 SQLite 同步元数据迁移与业务写路径标脏；
  - 实现 `hlc.rs`、`merge.rs`（含 90 天墓碑、首次去重预检、前向透传）、`scheduler.rs`；
  - 实现 `webdav.rs`（尾斜杠 `MKCOL`、弱 ETag `If`、302 边界、`.zip` 兼容）与 `s3.rs`（SigV4 + Blob 存储），接入独立 `ServiceRoute` 与危险选项确认；
  - 接入 `host-rpc` 与完整「设置 → 同步与备份」UI。
- **Phase 3：GitHub Gist / Gitee 后端与三平台收尾**
  - 实现 `gist.rs`（小资产内联 + 体积上限降级提示 + `updated_at` 轻量探测）；
  - 补齐中英双语文案（`locales/{zh-CN,en}/`）、用户指南与隐私声明同步更新（新增 WebDAV/S3/Gist/Gitee 对外连接时必须同步更新 `docs/guides/{zh-CN,en}/privacy.md` 与双语 README 隐私一节）；
  - 在 `docs/development/validation.md` 补充真实后端与多设备实机验证清单。

### 9.2 关键自动测试与验证边界

- **密码学与安全回归**：错误口令拒绝、密文/AAD 任意 1-bit 篡改 fail-closed、跨 Record/跨 Vault 重放拒绝、修改口令不重加密记录仍可解密、未开启凭据同步时密文解密后绝不含任何密码或 API Key、OAuth `refresh_token` 永不出现在同步载荷、账号危险连接选项同步后绝不静默生效、诊断日志脱敏校验。
- **恢复密钥回归**：`DEK` → 24 词 → `DEK` 往返一致（大小写与空白不敏感）、词数不足 / 生僻词 / 校验和错误均返回 `SyncRecoveryKeyInvalid`、他库恢复密钥被文档 MAC 拒绝且不写坏密钥槽、用它重设口令后旧口令失效而新口令可解锁、重设后同步记录无需重加密即可解密、恢复密钥在重设后仍显示同一组词、`.mailxbak` 用恢复密钥预览与导入成功。模拟多设备离线编辑同一/不同实体并按 HLC 收敛、90 天墓碑删除传播与 GC 后过期设备拦截、WebDAV `412` 冲突重拉重试、弱 ETag 退回 `If` 头、`MKCOL` 尾斜杠与 `.zip` 兼容、未知 `RecordKind` 前向透传不丢失、代理失败绝不回退直连。
- **调度器测试（`tokio::time::pause`）**：连续变更在 10s Debounce 内合并为 1 次同步、持续变更在 30s Max-Wait 触发不饥饿、Running 期间新变更触发补推、退出 3s 超时不阻塞、同步失败不阻塞邮件阅读与发信。
- **真实环境验收（不以自动测试替代）**：需在真实 WebDAV（如 Nextcloud / 坚果云 / OpenList / 群晖）、S3 兼容服务（如 R2 / MinIO）、GitHub Gist / Gitee 与 Windows / macOS / Linux 双机间实测首次合并、静默同步、改口令与 `.mailxbak` 跨平台导入导出，结果记入对应 PR 与 Release 说明。
