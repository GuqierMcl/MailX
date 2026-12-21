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

## 6. vCard / CSV 导入导出、合并、E2EE 同步与 AI / MCP 工具

- **vCard 与 CSV**：
  - vCard 导入支持 vCard 2.1 / 3.0 / 4.0（含折行展开与 UTF-8 Quoted-Printable 解码），限制输入体积（最大 10 MiB、最多 5,000 张名片）；按邮箱命中已有联系人时合并补齐缺失字段与新增邮箱；无合法邮箱的条目跳过。导出生成标准 UTF-8 vCard 4.0（CRLF、75 字节安全折行）并回写 `vcard_extra`。
  - CSV 导入导出（`core/src/contacts/csv.rs`）支持 RFC 4180、UTF-8 BOM 及 MailX / Google / Outlook / Apple / Foxmail 常见中英文表头自动映射，复用邮箱归并去重规则；导出附带 UTF-8 BOM 兼容 Excel 中文显示，桌面端走原生保存对话框（`contacts_save_csv_file`），Web 端回退浏览器下载。
- **重复联系人合并（`contacts_merge`）**：
  - 支持多选 ≥ 2 位联系人或在详情页命中同名/同企业域名近似候选时一键合并；
  - 事务内无损汇总多邮箱、分组与 `vcard_extra`，先删除被吸收源联系人行避免触碰 `UNIQUE(book_id, address)` 约束，并在 `MailxCore::merge_contacts` 中同步向 `e2ee_sync` 写入保留联系人的更新标记与所有被吸收源联系人 ID 的删除墓碑。
- **同公司 / 同企业域名脉络与邮件签名提取**：
  - `core/src/contacts/org.rs` 自动排除常见公共消费邮箱域名（Gmail、QQ、163、Outlook、iCloud 等），按相同公司名或相同企业域名聚合「同组织联系人」（`contacts_list_org_peers`）。
  - `core/src/contacts/signature_extract.rs` 纯本地离线分析最近已缓存来信的去引用尾部签名区（包在 `diagnostics::addon` 中），提取电话、公司与职位建议；编辑名片时，若内置 AI 可用且账号未被排除，可由用户手动触发 `contacts_ai_extract_signature`（严格执行 AI 外发同意与 `excluded_accounts` 范围校验，仅回填表单草稿由用户确认保存）。
- **E2EE 配置同步**：新增 `contact_group` 与 `contact` 两种记录类型，归属 `categories.organize`，仅同步 `local-default` 本地数据；拓扑排序保证 `contact_group` 先于 `contact` 应用，跨设备同邮箱自然键冲突时自动合并并清理旧 UUID 同步记录。
- **AI / MCP 工具**：
  - 既有 `mail_contacts`（MCP 侧 `mailx_mail_contacts`）升级为优先返回已保存联系人并继续对历史邮件候选严格执行 `AccountScope` 隔离；
  - 新增只读工具 `contacts_search`（MCP 侧 `mailx_contacts_search`，要求 `Action::MailRead`，纳入内置助手 `READ_TOOLS`），支持按姓名、邮箱、公司、职位、备注、星标或分组查询通讯录与分组（中文字段支持离线拼音首字母与全拼 / 前缀拼音匹配，含多音字与 `ü` 的 `v`/`u` 变体）。
  - **范围说明**：已保存联系人与分组属于用户本机地址簿（`local-default`），不归属单个邮箱账号，因此返回时不做 `AccountScope` 过滤；基于邮件历史聚合的候选地址始终按调用方 `AccountScope` 隔离。

## 7. 界面、关联上下文侧栏与设置入口

- **联系人工作台（可调宽双栏）**：保持主侧栏 `NavRail` 不动，主岛内采用 `ResizablePanelGroup` 双栏（左栏宽度保存在 `settings.layout.contactsListWidth`）。
  - **左栏两层紧凑顶栏**：首行 `h-12` 左侧以「联系人 ▾」（或当前分组名）Popover 统一管理分组筛选、回车新建、重命名、删除与群发；右侧提供「选择（多选）」「···（导入/导出 vCard 与 CSV）」「+ 新建」；多选时首行原地切换为批量操作栏（批量入组、合并、导出所选、删除 / 往来批量存为联系人与隐藏）。次行含搜索框、`全部 / 星标 / 往来` 胶囊与排序菜单（按姓名中英文拼音 A–Z、最近往来、往来频次、按公司/域名）。列表采用 `@tanstack/react-virtual` 虚拟滚动、无分割线分组头、头像点击进入多选、悬停渐变快捷操作与键盘导航；已隐藏的补全地址收纳于「往来」视图底部弹窗。
  - **右栏名片详情与原地编辑**：顶部柔和圆角名片卡支持原地平滑切换编辑态（预设邮箱标签+自定义、Popover 分组多选与回车新建分组、手动 AI 签名提取），下方模块保持可见；浏览态展示可忽略的重复合并提示与离线签名提取建议；规则与加密区支持原地开关优先发件人、分类、通知静音、邮件聚合、屏蔽与跳转 OpenPGP 设置；下方展示同组织联系人、带收发方向的往来邮件以及基于 `message_parts` 的真实非内嵌往来附件文件卡片（支持图片灯箱预览、打开与另存为）。
  - **跨工作台打通**：`Workbench` 记忆联系人会话状态，点往来邮件或「查看全部」进入对应往来视图并带 `← 联系人：姓名` 返回入口；阅读区 `AddressChip` 名片支持直接跳转编辑完整资料与离线签名补全；命令面板支持直接搜索联系人与分组。
- **阅读区关联上下文侧栏（`ContextInspector`）**：以当前打开邮件（或会话焦点卡片）为锚点，由 `contacts_email_context` 提供「本封参与人（含个人备注与同组织联系人）」「同组其他讨论（交集 ≥ 2 位非本机参与人，排除当前会话）」「与焦点人的方向性收发往来」及「近期共享附件」四板块；顶栏按钮与单键 `I` 开关（状态记于 `settings.layout.contextInspectorOpen`），宽屏右侧停靠、窄屏或已开 AI 助手时自动转为浮动抽屉；点击关联邮件原地打开且顶部保留 `← 回到锚点邮件` 回退栈。整体包裹在 `FailureBoundary(area="contextInspector")` 中严格遵守阅读优先。
- 原「设置 → 联系人」更名为 **设置 → 规则**（Rules）；「设置 → 发信」保留默认关闭的自动加入联系人开关；远端服务商通讯录协议同步（CardDAV / Graph / EWS）仍属后续独立阶段。
