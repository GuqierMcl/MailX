# 联系人与通讯录设计（第一期）

状态：**Implemented（第一期本地优先通讯录）**。本文记录 MailX 联系人领域的本地优先模型、vCard 3.0 / 4.0 兼容、收件人补全与发信自动入库、本地备注名覆盖与反钓鱼边界、双向往来查询、E2EE 配置同步以及 AI / MCP 工具边界。远端服务商通讯录同步（CardDAV、Microsoft Graph Contacts、Exchange EWS Contacts）属于后续阶段，本文仅预留容器与字段槽位。

## 1. 设计目标与分层原则

MailX 将**「人（Contact）」**与**「按邮箱地址生效的邮件规则（Sender Rules）」**解耦并通过小写邮箱地址自然关联：

1. **多地址簿容器预留**：顶层通过 `address_books` 管理目录容器。第一期内置唯一本地通讯录 `local-default`（`kind = 'local'`，`account_id = NULL`），为后续按账号路由接入 CardDAV / Graph / EWS 地址簿与只读企业目录预留零重构槽位。
2. **正式通讯录与自动往来分离**：
   - **已保存联系人（`contacts` + `contact_emails`）**：由用户手动新建、从阅读区名片保存、vCard 导入，或在用户显式开启「发信后自动加入联系人」后沉淀的正式记录；同一地址簿内每个邮箱地址唯一归属一位联系人，避免多源冲突与显示名歧义。
   - **往来联系人（自动收集视图）**：基于本地缓存邮件与发件箱动态聚合（排除本机发件地址、`noreply` 类地址、已保存联系人、已屏蔽发件人以及用户明确剔除的历史地址 `contact_suggestion_suppressions`），不污染正式通讯录，可随时一键存为正式联系人或隐藏补全。
3. **字段克制 + vCard 无损透传**：界面只呈现高频字段（显示名、多邮箱与标签、电话、公司/职位、分组、星标与备注）；导入外部 `.vcf` 时未映射的非大体积扩展属性以 JSON 数组形式保留在 `vcard_extra` 中（单人上限 16 KiB），导出时无损写回。
4. **多宿主与阅读优先**：全部存储、校验、vCard 解析、往来查询与补全收敛在 `core` 与 `host-rpc`，供桌面、Web 与移动端桥接共用；阅读区名片始终包裹在 `FailureBoundary(area="contactCard")` 中，异常只降级为纯文本地址，不影响阅读。

## 2. 数据模型（`0073_contacts.sql`）

- `address_books(id, kind, account_id, name, read_only, remote_id, sync_token, created_at, updated_at)`：默认预置 `local-default`；`kind = 'local'` 时 `account_id` 必为空，其余远端类型必绑定 `accounts(id)` 并随账号级联删除。
- `contacts(id, book_id, uid, display_name, company, title, phone, notes, is_starred, source, vcard_extra, remote_etag, created_at, updated_at)`：`id` 为 UUID，`UNIQUE(book_id, uid)`；`source` 取值 `manual` / `auto_sent` / `import` / `remote`。
- `contact_emails(contact_id, book_id, address, label, is_primary, position)`：`address` 规范化为精确 ASCII 小写邮箱，`UNIQUE(book_id, address)` 保证同地址簿内邮箱唯一归属，外键级联删除。
- `contact_groups(id, book_id, name, sort_order, created_at, updated_at)` 与 `contact_group_members(group_id, contact_id, book_id, added_at)`：分组名称在同一地址簿内按 Unicode 小写去重；写信输入分组名时可在前端一次性展开为多个标准收件人胶囊。
- `contact_suggestion_suppressions(address, created_at)`：用户明确从自动补全与往来候选中移除的历史地址；用户日后显式保存该地址为正式联系人时自动清除对应抑制行。

## 3. 显示名覆盖与防钓鱼边界

- 只要邮箱命中本地已保存联系人，邮件列表、已发送收件人摘要、对话折叠行、「此刻」卡片与写信补全优先显示本地保存的 `displayName`（头像首字母同步采用该名称，头像底色仍按邮箱地址哈希稳定计算）。
- **反钓鱼原则**：阅读区信头对他人来信始终同时露出真实邮箱地址，不因本地备注名覆盖而隐藏 `<address>`；名片浮层在邮件头原始 `From` 名称与本地备注名不一致时，额外展示一行弱化的原始邮件头显示名以保持透明。

## 4. 发信自动入库与撤销发送配合

- `ComposeSettings` 新增默认关闭的 `autoSaveContacts` 与 `autoSaveContactsPromptDismissed`（通过既有 `PREF_COMPOSE` 纳入 E2EE 配置同步）。
- 写信界面当两项均为 `false` 且收件人中出现不在正式通讯录内的新有效地址（排除本机发件地址与 `noreply` 类地址）时，在底部工具栏上方显示非阻塞单行轻提示（`开启` / `不再提示`），绝不阻断发送。
- 当开关开启且邮件由写信界面发起（排除 MCP / 内置 AI 调用发信），自动入库只在撤销发送窗口结束后、发件箱任务首次由 `queued` 提交进入 `sending`（`attempts == 1`）时执行；撤销发送不会把错填地址写入通讯录，且自动入库失败只写诊断日志，不阻断投递。

## 5. 双向往来查询

- `EmailListQuery` 新增 `correspondentAddresses`（最多 32 个规范化邮箱，与 `fromAddress` / `fromSenderName` 互斥）。
- `Storage::list_emails` 与 `Storage::select_emails` 通过索引友好的 `UNION` 子查询合并三类往来：对方发来的邮件（命中 `messages_by_sender`）、已发送目录中 `To` / `Cc` 包含对方的邮件（命中 `messages_by_folder`）、已移出已发送目录但由本机地址发给对方的邮件，并结合 `LOCAL_COPIES` 的显式收件人（`EXPLICIT_RECIPIENT`）。天然复用 `hasAttachment`、关键词搜索、未读筛选、`PageCursor` 游标分页与 Gmail 多标签去重。
- 带有 `fromSenderName` 的共用通知地址子视图（如 `noreply@github.com` 按作者查看）保留原有的单向精确匹配，不误混入无关发件人。

## 6. vCard 导入导出、E2EE 同步与 AI / MCP 工具

- **vCard**：导入支持 vCard 2.1 / 3.0 / 4.0（含折行展开与 UTF-8 Quoted-Printable 解码），限制输入体积（最大 10 MiB、最多 5,000 张名片）；按邮箱命中已有联系人时合并补齐缺失字段与新增邮箱；无合法邮箱的条目跳过。导出生成标准 UTF-8 vCard 4.0（CRLF、75 字节安全折行）并回写 `vcard_extra`。
- **E2EE 配置同步**：新增 `contact_group` 与 `contact` 两种记录类型，归属 `categories.organize`，仅同步 `local-default` 本地数据；拓扑排序保证 `contact_group` 先于 `contact` 应用，跨设备同邮箱自然键冲突时自动合并并清理旧 UUID 同步记录。
- **AI / MCP 工具**：
  - 既有 `mail_contacts`（MCP 侧 `mailx_mail_contacts`）升级为优先返回已保存联系人并继续对历史邮件候选严格执行 `AccountScope` 隔离；
  - 新增只读工具 `contacts_search`（MCP 侧 `mailx_contacts_search`，要求 `Action::MailRead`，纳入内置助手 `READ_TOOLS`），支持按姓名、邮箱、公司、职位、备注、星标或分组查询通讯录与分组。
  - **范围说明**：已保存联系人与分组属于用户本机地址簿（`local-default`），不归属单个邮箱账号，因此返回时不做 `AccountScope` 过滤；基于邮件历史聚合的候选地址始终按调用方 `AccountScope` 隔离。

## 7. 界面与设置入口（批次 2 / 3）

- 左侧导航栏（完整侧栏与折叠图标栏）在「此刻」下方提供一级 **联系人** 入口，打开独立工作台：全部联系人 / 星标 / 往来联系人 / 自定义分组、搜索、新建与编辑、vCard 导入导出；右侧显示名片资料、关联的发件人规则与 OpenPGP 公钥状态，以及基于 `correspondentAddresses` 的往来邮件与往来附件面板（可跳转到完整往来邮件视图）。
- 原「设置 → 联系人」（重要 / 分类 / 邮件聚合 / 静音通知 / 已屏蔽五类按发件人规则）更名为 **设置 → 规则**（英文 Rules）；「设置 → 发信」新增默认关闭的自动加入联系人开关。
- 写信界面在开关关闭、未点过「不再提示」且收件人包含未保存的新邮箱（排除自己的地址与 `noreply` 类地址）时显示非阻塞轻提示；收件人补全请求携带 `includeGroups`，选中分组建议时一次展开为多个收件人胶囊。
- 阅读区 `AddressChip` 名片浮层：未保存地址可一键保存为联系人；已保存地址可原地编辑备注名，并在原邮件头名称与本地备注名不一致时显示「原名：…」。阅读区信头对他人来信同时显示本地名称与真实 `<address>`；对话折叠行、邮件列表与已发送收件人摘要同样优先显示本地保存名称。
- 界面改动遵循阅读优先与简洁原则：名片浮层仍包裹在 `FailureBoundary(area="contactCard")` 中，附加功能出错只降级为纯文本地址；不涉及远端服务商通讯录协议同步（CardDAV / Graph / EWS 属于第二期）。
