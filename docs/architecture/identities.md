# 邮箱别名（发件地址）

状态：**第一、二期已实现（仅自动测试）**（[#263](https://github.com/GuqierMcl/MailX/issues/263)），真实服务商发信待验，见[验证指引](../development/validation.md#发件地址)。第二期 [#264](https://github.com/GuqierMcl/MailX/issues/264) 包括核心、桌面设置与写信和阅读界面、本地 MCP 接口。第三期 [#265](https://github.com/GuqierMcl/MailX/issues/265) 为规划。代码位于 `core/src/identities/`（类型与回复匹配）、`core/src/accounts/identities.rs`、`core/src/storage/identities.rs`、`desktop/src/identities.rs`、`frontend/src/features/accounts/sender-addresses.tsx` 与 `frontend/src/features/composer/sender-picker.tsx`。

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
| 第二期 | `*@域名` 通配；自动密送；阅读区显示“发给：某别名”；从已发送邮件发现用过的地址并建议添加（见第 9 节） |
| 第三期 | 每个地址单独 SMTP（外部地址）；从服务商导入（Gmail sendAs、Microsoft、JMAP）；每个地址单独的已发送文件夹 |

不做：按别名筛选收件箱；在 MailX 里替用户到服务商开通别名。

## 3. 数据（迁移 v46、v48）

- `sender_identities`：`id`、`account_id`（账号删除时级联删除）、`address`、`sender_name`（可空，空时用账号的发件人名称）、`reply_to`（可空，单个地址）、`hidden`、`is_default`、`created_at`、`updated_at`。同一账号内地址不分大小写唯一；每个账号最多一行 `is_default = 1`。
- `identity_signatures`：只存覆盖，结构同 `account_signatures`（`mode` 为 `none` / `specific`）；没有行表示跟随账号的签名设置，签名被删除时该行级联删除。
- `identity_templates`：每个别名的默认模板覆盖，按草稿类型各一行（`mode` 为 `none` / `specific`）；没有行表示跟随账号的模板设置，模板被删除时该行级联删除（见[发信模板](../architecture/sending.md#1710-发信模板)）。
- 主地址不存行，始终是 `accounts.email_address`，名称、签名、默认模板都沿用账号设置。主地址的回复地址和自动密送分别保存在 `accounts.reply_to` 与 `accounts.bcc`；没有别名被设为默认时它就是默认。别名地址不能与主地址相同。
- `drafts.sender_address`：草稿选用的发件地址，`NULL` 表示主地址（跟随账号地址变化）。

校验：地址用发信的本地校验器（`valid_address`）；名称规则与 `senderName` 相同（去首尾空白、最多 128 个字符、无控制字符）；回复地址同样校验；每个账号最多 100 个别名。

## 4. 发信

- 保存草稿时，传入与草稿当前相同的地址视为不变，即使别名已删除也照常保存（写信区每次保存都带上整份状态），写信区此时提示重新选择发件人。
- 入队时按草稿的 `sender_address` 在本账号的发件地址中查找（不分大小写）。找不到（别名已删除或改了地址）返回 `senderUnavailable`，草稿不变，界面请用户重新选择；不会悄悄改用主地址。
- `From` 用所选地址和它的有效名称；所选地址设了回复地址时写 `Reply-To`，自动密送只进入信封。主地址和每个别名各用自己的回复地址和自动密送；别名这两项为空时就留空。SMTP `MAIL FROM` 与 `From` 相同，与 Thunderbird、Apple Mail 一致：退信回到别名，域名对齐更好。`Message-ID` 的域名随之取自所选地址。入队后的快照保留当时的名称、回复地址和自动密送；但排队中的项在发送前若发件地址已不属于账号（别名被删除或主地址改变），与原有的账号地址变化一样按 `accountChanged` 失败，草稿回到可编辑。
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
- 切换发件地址时，签名在用户没有手动改过的前提下联动到新地址的默认签名：别名有覆盖用覆盖，否则用账号的签名设置。草稿的默认模板按同一顺序解析：先看发件地址自己的覆盖，再看账号，最后看全局默认。 应用签名期间继续编辑草稿时，界面只合入返回的签名块，保留刚输入的主题、收件人和正文。

## 6. “自己的地址”

概览往来统计、联系人补全等识别“自己”的地方统一使用所有账号的主地址与全部别名。

## 7. 界面

- **账号管理 → 发件地址**：第一行是主地址（显示发件人名称，不能删除），下面是别名。每个别名可编辑名称、回复地址、签名、默认模板（新邮件 / 回复 / 回复全部 / 转发）、是否在写信时隐藏，可设为默认、删除。添加时说明“需要先在邮箱服务商那里开通这个地址”；别名域名与账号不同时淡色提示服务商可能拒发。
- **写信发件人**：选择框按账号分组。没有别名的账号与原来一样是一项（账号名称加 `名称 <地址>`）；有别名的账号以账号名称为组标题，下面每个地址一项。隐藏的地址不列出（当前选中的除外）。只有一个地址可选时不可展开。触发按钮显示账号名称与当前地址。身份列表尚未读到或读取失败时，每个账号只提供主地址，写信不受影响。

## 8. 接口

应用接口（详见[应用契约](../contracts/app-api.md#发件地址)）：

- `identities_list` → 全部账号的发件地址（`SenderIdentity[]`，主地址 `id` 为 `null`、`isPrimary = true`）。
- `identities_save_primary { request: { accountId, replyTo?, bcc? } }`：仅主窗口可修改主地址的回复地址与自动密送。省略某项会保留原值；`replyTo` 传 `null` 或空白字符串可清除，`bcc` 传 `[]` 可清除。成功后返回全部发件地址并广播 `mailx://identities-changed`。
- `identities_save`：新增（不带 `id`）或修改别名；`identities_delete`；`identities_set_default`（`identityId = null` 设回主地址）。均返回最新列表。
- 草稿：`Draft.senderAddress`（`null` 为主地址）；`CreateDraftRequest` / `CreateDraftFromRequest` 可选 `senderAddress`，省略时按第 5 节选择；`accountId` 为空而多个账号都有该地址时返回 `validation`（字段 `senderAddress`），需指定账号；幂等比较时地址不分大小写、忽略首尾空白；`UpdateDraftRequest.senderAddress` 省略时保持（更换账号时改用新账号默认地址），`null` 或传主地址本身都表示主地址。

MCP 与内置 AI：`accounts_list` 返回每个账号的 `senderAddresses` 与 `defaultSenderAddress`；`draft_create`、`draft_reply`、`draft_update` 可带 `senderAddress`，必须属于授权范围内账号的发件地址。不提供新增或修改别名的工具：任意设置发件地址等于可冒充任何地址发信，只能由用户在界面上操作。

## 9. 第二期（[#264](https://github.com/GuqierMcl/MailX/issues/264)，已实现，仅自动测试；真实服务商待验）

### 9.1 通配地址

- 别名的地址可以写成 `*@example.com`（保存以 `*@` 开头且域名合法的别名时启用，不分大小写）。它代表“这个域名下的任意地址”，名称、回复地址、签名、默认模板、自动密送、隐藏都与普通别名相同。同一账号内同一域名只能有一个通配别名；通配别名的域名可以与主地址相同。其他位置的 `*` 按普通字符匹配。从 v46 升级（迁移 v48）时保留所有地址的字面含义与默认设置；已有的 `*@domain` 只有再次明确保存为通配别名时才覆盖该域。
- **草稿与发信**：草稿的 `sender_address` 保存选定的具体地址；通配别名须先指定具体邮箱。一个具体地址属于账号，当且仅当它是主地址、某个具体别名，或该地址不含 `*`、通过发信校验且域名与某个通配别名相同。命中多个时优先级为：主地址 → 具体别名 → 通配别名；名称、回复地址、签名、默认模板、自动密送取命中的那一个。入队、排队检查（`fail_changed_sender` 与发送前复核）与 MCP 的地址检查都按这条规则，通配别名删除后，用它派生地址的排队项按 `accountChanged` 失败。发送进程在读取快照后、连接服务器前重新检查当前归属。新邮件默认值须能直接用于发信，因此通配别名不能设为默认；将现有默认别名改成通配前，须先另选默认地址。
- **回复匹配**（第 5 节第 2 步之后加一步）：完全匹配与 `+` 子地址都没命中时，按同样的候选顺序找域名命中通配别名的地址，用该候选地址本身回复（去掉 `+标签`，保留大小写）。若原邮件的 From 仅通过域名命中通配别名，还须满足一项：邮件位于已发送文件夹、是本机已发送副本，或同一账号已有使用该 From 的已接受发送记录。其他来信从 To、Cc 和投递头中选择回复地址。
- **回复全部**排除：主地址、全部具体别名（含 `+` 形式）以及本次选中的发件地址；**不**排除通配域名下的其他地址，以免把同域名的同事删掉。
- **“自己的地址”**（第 6 节）不包含通配域名，只加上实际用通配别名发过信的具体地址（来自本账号已接受的发件箱记录的信封发件人）。信封快照记录发件地址是否由通配别名派生，删除通配别名不影响已经接受的历史。
- **账号之间**：`accountId` 为空时按地址推出账号，先找具体地址（主地址与具体别名）唯一命中，再找通配命中；同一层有多个账号命中时仍返回 `validation`（字段 `senderAddress`）。
- 写信时可在通配域名前输入具体邮箱名。输入期间别名被隐藏、删除或改换域名，界面会取消这次输入，草稿沿用此前选定的地址。

### 9.2 自动密送

- 主地址和每个别名都可单独设置自动密送地址列表（`bcc`），按发信地址校验，不分大小写去重后最多 5 个。新增时省略 `bcc` 表示空列表；编辑时省略则保留，传 `[]` 清空。
- 入队冻结时把它们并入信封收件人（与草稿 Bcc 一样只进 `RCPT`，不写入头部，按不分大小写去重）；不修改草稿内容。已在 To / Cc / Bcc 中的地址不重复。快照冻结后不受之后的修改影响。界面、MCP 及本机已发送副本的收件人列表和人数只反映草稿中的显式收件人。
- 写信区在发件人行下方用淡色小字说明“将自动密送给 x”（多个时写个数），将指针停在提示上或聚焦提示可看全部；不提供在单封信里取消（要取消就改别名设置）。

### 9.3 阅读区“发给：某别名”

- `EmailDetail` 增加 `receivedAs: string | null`：用第 5 节同样的候选顺序（不含“发件人是自己”这一步）在该邮件所属账号的地址中匹配，命中的是别名（具体或通配）时返回实际命中的候选地址（去掉 `+标签`），命中主地址或未命中时为 `null`。没有别名时直接返回 `null`。To / Cc 已命中具体地址时即可确定结果；其余情况仅在正文已缓存时读取投递头。
- 阅读区信头在收件人信息附近用淡色小字显示“发给 sales@example.com”。按[阅读优先](reading-first.md)：计算出错时该字段为 `null` 并写诊断日志，不影响信头、正文与其他操作。

### 9.4 发现用过的地址

- `identities_suggestions` → `IdentitySuggestion[]`（`{ accountId, address, count, lastSentAt }`）：只读本机数据，从各账号已发送文件夹的已同步邮件的 `From` 地址统计，排除已是该账号地址（按 9.1 的归属规则）的、已忽略的、以及格式不合规的；每个账号最多 5 条，按次数、最近时间降序，同分按小写地址排序。时间优先取 `sent_at`，缺失时用 `received_at`。
- 账号设置“发件地址”组底部显示建议：“你用过这些地址发信”，每条可“添加”（打开预填地址的添加弹窗，仍需用户保存）或“忽略”（`identities_dismiss_suggestion { accountId, address }`，存入 `identity_suggestion_dismissals`，随账号删除）。从不自动添加。

### 9.5 数据（迁移 v48）

- `accounts` 增加 `reply_to TEXT`（可空）和 `bcc TEXT NOT NULL DEFAULT '[]'`。升级时已有主地址的回复地址为空，自动密送为空列表。
- `sender_identities` 增加 `bcc TEXT NOT NULL DEFAULT '[]'`（JSON 数组）。通配地址仍存在 `address` 列（`*@domain`），沿用原唯一索引；`is_wildcard INTEGER NOT NULL DEFAULT 0` 只取 0 或 1。升级前的行均为 0，查询和发信按标记判断通配。
- 新表 `identity_suggestion_dismissals(account_id REFERENCES accounts ON DELETE CASCADE, address, created_at, PRIMARY KEY (account_id, address))`，`address` 存小写。

### 9.6 接口变化

- `SenderIdentity` 增加 `bcc: string[]`、`isWildcard: boolean`；`SaveIdentityRequest` 增加可选 `bcc`。主地址的 `replyTo` 和 `bcc` 返回账号上保存的值，使用 `SavePrimaryIdentityRequest` 经 `identities_save_primary` 修改（见第 8 节）。`identities_suggestions`（主窗口）、`identities_dismiss_suggestion`（主窗口，返回最新建议列表）。
- MCP：`accounts_list.senderAddresses` 原样列出 `*@domain`，并说明可用该域名下任意地址作为 `senderAddress`；不暴露自动密送地址列表（`draft_read.autoBcc` 返回当前所选发件地址的自动密送个数，包括主地址）。工具不能修改主地址设置，也不能新增或修改别名、建议或忽略记录。

## 10. 验证

见[验证指引](../development/validation.md)中“发件地址”一节：自动测试覆盖存储约束、匹配顺序、回复全部排除、入队冻结的 `From` / `Reply-To` / `MAIL FROM`、别名删除后的 `senderUnavailable`、`MAIL FROM` 拒绝的分类与 MCP 授权；真实服务商发信需手测。
