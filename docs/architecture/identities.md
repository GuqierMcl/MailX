# 邮箱别名（发件地址）

状态：**第一期已实现（仅自动测试）**（[#263](https://github.com/GuqierMcl/MailX/issues/263)），真实服务商发信待验，见[验证指引](../development/validation.md#发件地址)。第二期 [#264](https://github.com/GuqierMcl/MailX/issues/264)、第三期 [#265](https://github.com/GuqierMcl/MailX/issues/265) 为规划。代码位于 `core/src/identities/`（类型与回复匹配）、`core/src/accounts/identities.rs`、`core/src/storage/identities.rs`、`desktop/src/identities.rs`、`frontend/src/features/accounts/sender-addresses.tsx` 与 `frontend/src/features/composer/sender-picker.tsx`。

同一个邮箱往往有多个可以收发的地址：服务商提供的别名（iCloud、Outlook.com、QQ 英文 / Foxmail 地址）、自有域名的其他地址、Gmail 已验证的“用此地址发信”。MailX 把它们称为账号的**发件地址**：主地址就是账号的邮箱地址，其余是用户添加的别名。

## 1. 调研（2026-12-02）

| 客户端 | 配置 | 回复时的发件地址 | 备注 |
| --- | --- | --- | --- |
| Spark | 账号设置 → 别名：名称 + 地址，须先在服务商开通 | 文档未说明 | Gmail 别名可从服务器同步；可设新邮件默认地址 |
| Apple Mail | iCloud 别名在 iCloud 网页管理（最多 9 个，含标签与显示名） | 未查证 | 客户端内多地址设置未查到官方说明 |
| Thunderbird | 账号下多个“身份”：名称、地址、回复地址、签名、发信服务器 | 依次匹配 To / Cc 与投递头（`Delivered-To`、`Envelope-To`、`X-Original-To`）→ 通配 → 默认身份 | 源码 `MailUtils.getBestIdentity` |
| Gmail | “用此地址发信”：名称、回复地址、签名，可单独 SMTP；需验证 | 可选“用收信地址回复” | 未验证地址会被改写或退信 |
| Fastmail / JMAP | Identity：名称、地址（可 `*@域名`）、回复地址、密送、签名 | 支持通配与 `+` 子地址 | 列表由服务器下发 |
| Exchange | 代理地址默认只收不发 | — | 发信需“代表发送 / 以其身份发送”权限 |

结论：数据结构参考 JMAP Identity；回复匹配参考 Thunderbird；界面上别名挂在账号下面，写信时在发件人一行切换。

## 2. 范围与分期

| 期 | 内容 |
| --- | --- |
| 第一期 | 手动添加具体地址的别名，每个别名可设发件人名称、回复地址、默认签名、在写信选择框中隐藏；账号的新邮件默认地址；写信选择；回复 / 转发自动匹配（含 `+` 子地址）；回复全部排除自己的全部地址；统一“自己的地址”；服务器拒绝发件地址的提示；MCP 只读与选用 |
| 第二期 | `*@域名` 通配；自动密送；阅读区显示“发给：某别名”；从已发送邮件发现用过的地址并建议添加 |
| 第三期 | 每个地址单独 SMTP（外部地址）；从服务商导入（Gmail sendAs、Microsoft、JMAP）；每个地址单独的已发送文件夹 |

不做：按别名筛选收件箱；在 MailX 里替用户到服务商开通别名。

## 3. 数据（迁移 v46）

- `sender_identities`：`id`、`account_id`（账号删除时级联删除）、`address`、`sender_name`（可空，空时用账号的发件人名称）、`reply_to`（可空，单个地址）、`hidden`、`is_default`、`created_at`、`updated_at`。同一账号内地址不分大小写唯一；每个账号最多一行 `is_default = 1`。
- `identity_signatures`：只存覆盖，结构同 `account_signatures`（`mode` 为 `none` / `specific`）；没有行表示跟随账号的签名设置，签名被删除时该行级联删除。
- 主地址不存行，始终是 `accounts.email_address`，名称、签名都沿用账号设置；没有别名被设为默认时它就是默认。别名地址不能与主地址相同。
- `drafts.sender_address`：草稿选用的发件地址，`NULL` 表示主地址（跟随账号地址变化）。

校验：地址用发信的本地校验器（`valid_address`）；名称规则与 `senderName` 相同（去首尾空白、最多 128 个字符、无控制字符）；回复地址同样校验；每个账号最多 100 个别名。

## 4. 发信

- 保存草稿时，传入与草稿当前相同的地址视为不变，即使别名已删除也照常保存（写信区每次保存都带上整份状态），写信区此时提示重新选择发件人。
- 入队时按草稿的 `sender_address` 在本账号的发件地址中查找（不分大小写）。找不到（别名已删除或改了地址）返回 `senderUnavailable`，草稿不变，界面请用户重新选择；不会悄悄改用主地址。
- `From` 用所选地址和它的有效名称；别名设了回复地址时写 `Reply-To`。SMTP `MAIL FROM` 与 `From` 相同，与 Thunderbird、Apple Mail 一致：退信回到别名，域名对齐更好。`Message-ID` 的域名随之取自所选地址。快照冻结后不再受别名的名称、回复地址修改影响；但排队中的项在发送前若发件地址已不属于账号（别名被删除或主地址改变），与原有的账号地址变化一样按 `accountChanged` 失败，草稿回到可编辑。
- 自建 Exchange 账号上传同一份 MIME，`From` 是否生效取决于服务器授予的发送权限。
- 服务器在 `MAIL FROM` 阶段以 5xx 拒绝（不是大小限制，也不是可能表示邮箱已满的裸 `552`）时，失败原因记为 `senderRejected`，界面提示“服务器不接受这个发件地址”，并建议到服务商确认已开通。这类拒绝常见于要求发件地址等于登录名的服务商。服务商把未验证地址改写为主地址时 SMTP 没有信号，只在用户指南中说明。

## 5. 写信时的默认地址

- 新邮件：请求指定的地址 → 账号默认地址（默认别名，否则主地址）。
- 回复、回复全部、转发：按以下顺序在原邮件所属账号的发件地址中匹配，第一个命中即用：
  1. 原邮件的发件人是自己的某个地址（回复自己发出的信）；
  2. 依次为 `To`、`Cc`、`Delivered-To`、`X-Original-To`、`Envelope-To` 中的每个地址：先完全匹配（不分大小写），再去掉本地部分 `+` 之后的标签后匹配；
  3. 账号默认地址。

  To / Cc 排在投递头之前：外部转发进来的邮件，`Delivered-To` 往往是主邮箱。投递头从已缓存的原始 MIME 读取（回复本就要求正文已缓存），同步时不额外拉取信头。隐藏的别名照常参与匹配。`+` 子地址命中时用别名本身的地址回复，不暴露标签。
- 回复全部排除本账号的全部发件地址（含 `+` 子地址形式），以免把自己加回收件人。
- 切换发件地址时，签名在用户没有手动改过的前提下联动到新地址的默认签名：别名有覆盖用覆盖，否则用账号的签名设置。

## 6. “自己的地址”

概览往来统计、联系人补全等识别“自己”的地方统一使用所有账号的主地址与全部别名。

## 7. 界面

- **账号管理 → 发件地址**：第一行是主地址（显示发件人名称，不能删除），下面是别名。每个别名可编辑名称、回复地址、签名、是否在写信时隐藏，可设为默认、删除。添加时说明“需要先在邮箱服务商那里开通这个地址”；别名域名与账号不同时淡色提示服务商可能拒发。
- **写信发件人**：选择框按账号分组。没有别名的账号与原来一样是一项（账号名称加 `名称 <地址>`）；有别名的账号以账号名称为组标题，下面每个地址一项。隐藏的地址不列出（当前选中的除外）。只有一个地址可选时不可展开。触发按钮显示账号名称与当前地址。身份列表尚未读到或读取失败时，每个账号只提供主地址，写信不受影响。

## 8. 接口

应用接口（详见[应用契约](../contracts/app-api.md#发件地址)）：

- `identities_list` → 全部账号的发件地址（`SenderIdentity[]`，主地址 `id` 为 `null`、`isPrimary = true`）。
- `identity_save`：新增（不带 `id`）或修改别名；`identity_delete`；`identity_set_default`（`identityId = null` 设回主地址）。均返回最新列表。
- 草稿：`Draft.senderAddress`（`null` 为主地址）；`CreateDraftRequest` / `CreateDraftFromRequest` 可选 `senderAddress`，省略时按第 5 节选择；`accountId` 为空而多个账号都有该地址时返回 `validation`（字段 `senderAddress`），需指定账号；幂等比较时地址不分大小写、忽略首尾空白；`UpdateDraftRequest.senderAddress` 省略时保持（更换账号时改用新账号默认地址），`null` 或传主地址本身都表示主地址。

MCP 与内置 AI：`accounts_list` 返回每个账号的 `senderAddresses` 与 `defaultSenderAddress`；`draft_create`、`draft_reply`、`draft_update` 可带 `senderAddress`，必须属于授权范围内账号的发件地址。不提供新增或修改别名的工具：任意设置发件地址等于可冒充任何地址发信，只能由用户在界面上操作。

## 9. 验证

见[验证指引](../development/validation.md)中“发件地址”一节：自动测试覆盖存储约束、匹配顺序、回复全部排除、入队冻结的 `From` / `Reply-To` / `MAIL FROM`、别名删除后的 `senderUnavailable`、`MAIL FROM` 拒绝的分类与 MCP 授权；真实服务商发信需手测。
