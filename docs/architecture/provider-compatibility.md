# 邮箱服务商兼容层

本文是服务商差异的模块边界与扩展约定。共享核心提供协议、同步、发送和持久化的主流程；具体服务商对标准行为的偏差，由独立兼容模块解释并通过中立接口交回主流程。新增兼容能力时更新本文对应规则，真实服务商与平台的验证证据统一记录在[验证指引](../development/validation.md)。

## 1. 职责与依赖

服务商兼容规则属于 Rust core。桌面写信、本地 MCP 和后续宿主共享同一套行为，不在 UI、IPC 或工具层分别补偿。

| 层 | 职责 | 边界 |
| --- | --- | --- |
| 通用主流程 | 账号范围、网络路由、协议操作、同步计划、发送状态机、事务、持久化和事件 | 通过中立接口调用兼容能力，不散布按服务商品牌分支的判断 |
| 兼容接口与分派 | 提供主流程所需的最小输入 / 输出类型，根据可信账号连接信息选择实现，并提供标准默认行为 | 只按实际需求增加扩展点，不预建未使用的插件框架 |
| 具体服务商模块 | 服务商识别、已知偏差的解释、兼容证据的提取与校验 | 不持有数据库、凭证或网络连接，不自行重发、写回或删除数据 |
| UI 与工具层 | 展示核心返回的结果并继续使用既有应用服务 | 不依据服务商重写邮件身份，不自行合并已发送列表 |

发现有证据的服务商行为偏差时，优先在服务商模块中解释，并按需增加中立扩展点。遵循标准行为的账号继续使用默认策略，无需为新增前端预设建立空模块。通用主流程描述“需要什么结果”，服务商实现描述“怎样从该服务商的响应得到结果”。前端的服务商入口、图标与账号显示资料不是证明服务器行为的证据。

LINUX DO 邮箱、新浪免费邮、189 邮箱、飞书邮箱（中国版）、Lark 邮箱（国际版）、阿里云邮箱、阿里企业邮箱、Yahoo 邮箱（国际版）和 Yandex 邮箱均沿用标准协议策略。新浪 IMAP 端点只提供 rustls 不支持的旧式套件，经通用的 TLS 回退连接，见[第 7 节](#7-连接-tls-实现)。LINUX DO 邮箱（`linuxdo`）仅精确匹配 `@linux.do` 并默认预填 `mail.linux.do:993` / `mail.linux.do:465`（隐式 TLS）；新浪按地址后缀选择预先登记的端点；189 邮箱（`189`）仅精确匹配 `@189.cn` 个人邮箱并默认预填 `imap.189.cn:993` / `smtp.189.cn:465`（允许在高级设置分别修改 IMAP / SMTP 登录用户名），不包含中国电信企业邮箱；飞书与 Lark 接受企业自有域名，但分别使用用户所选服务商的固定端点；阿里云邮箱（`aliyun`）精确匹配 `@aliyun.com` 并预填 `imap.aliyun.com:993` / `smtp.aliyun.com:465`，阿里企业邮箱（`aliyun-qiye`）接受企业自定义域名并默认预填 `imap.qiye.aliyun.com:993` / `smtp.qiye.aliyun.com:465`（允许在高级设置改为香港/海外/旧版节点）；Yahoo 邮箱（`yahoo`）匹配国际版 Yahoo 域（`@yahoo.com`、`@ymail.com`、`@rocketmail.com`、`@myyahoo.com` 及常见国际地区后缀，显式排除 `@yahoo.co.jp` / `@yahoo.jp` / `@ymail.ne.jp`）并预填 `imap.mail.yahoo.com:993` / `smtp.mail.yahoo.com:465`；Yandex 邮箱（`yandex`）接受个人域与 Yandex 360 自定义域名并默认预填 `imap.yandex.com:993` / `smtp.yandex.com:465`（允许在高级设置改为 `imap.ya.ru` 等节点）。失败时不向另一个服务提交凭证，已有账号也不因地址后缀被重新归类。不以品牌标识在 core 中改变已发送副本、同步或连接路由；此外，通用 IMAP 文件夹角色识别（`core/src/sync/folders.rs`）已按品牌中立规则覆盖 `\Spam` 属性以及顶层 `Bulk` / `Bulk Mail` 与常见俄文系统目录名（`Отправленные`、`Черновики`、`Удаленные` / `Удалённые`、`Спам`、`Архив`）的兜底识别，不建立 Yahoo 或 Yandex 专属模块。端点、凭证与范围见[接入评估](../reference/mail-provider-preset-candidates.md)。

无匹配时省略 SEARCH 响应（iCloud 在有邮件的目录里即如此）的容错属于通用 IMAP 同步规则：匹配的 tagged OK 视作无匹配，只有搜索期间 UIDVALIDITY 变化时仍按失败处理。规则适用于各 IMAP 端点，不建立 iCloud 专属模块，详见[邮件同步](mail-sync.md)。

同步对每个文件夹先读 `STATUS`；服务器以完整 `NO`/`BAD` 拒绝该命令时，改为直接打开文件夹（`EXAMINE`）读取计数与未读 UID，只有打开也失败才判定该文件夹同步失败。部分服务商只拒绝 `STATUS` 而允许打开文件夹，另一些企业邮箱（如阿里企业邮箱、遵循 RFC 4314 ACL 的服务端）会在 `LIST` 中返回未标 `\Noselect` 的层级容器或仅可见不可读目录，对 `STATUS` 与 `EXAMINE` 均返回完整 `NO`/`BAD`。对非 `INBOX` 目录的这类拒绝，通用主流程将失败隔离到该目录自身的 `FolderSyncState`（`folderUnavailable`）并在当前 `LIST` 周期内冷却跳过，直到下次目录刷新或手动同步再重探，不拖累账号整体同步状态与轮询节奏；这同样是通用 IMAP 容错，不建立服务商专属模块。协议类与目录拒绝类的文件夹失败会在诊断日志中记录客户端构建的命令动词与文件夹别名，不记录文件夹名称或服务商原文。

针对部分 IMAP 服务端在 `UID EXPUNGE` 与复合（逗号分隔）UID 集合上的非标准实现，核心协议层还提供两项与品牌无关的通用容错：

- **非正数 `* -<n> EXPUNGE` 响应容错**：部分服务端在 `UID EXPUNGE` / `UID MOVE` 范围跨过缺失 UID 时会返回带负序号的未加标签响应（如 `* -1 EXPUNGE`）。接收层在正文门控连接以及认证后的普通命令流（分块、感知 literal 边界、不触碰 literal 字节）上持续按行边界严格匹配 `^\* -[0-9]{1,20} EXPUNGE *?\r\n$`（ASCII 大小写不敏感）并归一化为 `* 0 EXPUNGE\r\n`（RFC 3501 合法序号恒为 `>= 1`，零不会与有效序号冲突）；若多 UID 范围触发了非正序号或跨空洞提前中止，会话会核对 `UIDVALIDITY` 与剩余 UID 并按单 UID 补清，确保不中断连接也不误删新代际邮件。
- **复合 UID 集合拆分为无间隔连续段及自适应降级**：若服务商声明 `supports_compound_uid_sets() = false`，会话在 `UID STORE`、`UID EXPUNGE`、`UID FETCH`（含头部、标志与正文预览）、`UID MOVE`、`UID COPY` 与 `UID SEARCH UID` 中直接按最大无间隔连续段（单 UID 或 `start:end`，不含逗号）发送；对未登记端点默认继续发送 RFC 复合集合（零额外 RTT），当 `UID EXPUNGE` / `UID MOVE` 仅部分生效或未生效（例如服务端忽略或截断逗号后段）且无逗号分段的 `UID SEARCH UID` 证实剩余 UID 仍在、`UID COPY` 返回的 `COPYUID` 少于请求数且补拷命中、或复合 `UID STORE` / `UID FETCH`（头部拉取及 `Retry` 阶段标志重试）漏回结果时，在当前会话内自动切换为连续段模式并补做缺失段（正文预览按 `supports_compound_uid_sets() = false` 直接分批发送）。文件夹结构变更与清空失败统一记录 `folder_operation_failure` 诊断事件，仅含操作类别、协议后端、固定错误码与客户端构建的命令动词，不含目录名或服务器原文。

## 2. 共同约束

- 协议连接始终通过账号路由，兼容规则不能绕过代理、TLS、凭证管理或宿主授予的账号范围；自定义代理失败仍不得回退直连。
- SMTP 回复、IMAP 头部和邮件正文均是不可信输入。兼容解析需要限制格式与长度，拒绝缺失、畸形或歧义证据；不得把服务器原文直接暴露给用户或写入普通诊断日志。
- 兼容能力不得改变发送队列的可靠性规则。已接受发送的副本没有匹配成功，不代表 SMTP 发送失败，也不能触发重新发送。`unknown` 不得因猜测匹配而被自动确认为已发送。
- 不以主题、显示名称或相近时间猜测两封邮件相同。只有明确的关联证据才能隐藏本机副本并释放其快照；证据不足时保留本机副本。
- 对账的幂等性、数据来源隔离与事务由主流程保证。服务商模块只能提供经校验的证据，不能自行改变邮件的远端身份或本地 UUID。
- 通用测试验证主流程与边界，服务商模块使用不含真实邮件和个人信息的固定样例验证兼容规则；自动测试与真实服务商验收分别记录。
- 正文内嵌图片按真实字节识别，不按服务商分支。通用声明（`application/octet-stream` 等）、`image/*` 别名、被正文引用却标成附件的段、大小写不一致的 Content-ID、相对文件名或 `Content-Location` 引用都走同一套通用规则；无法完整解码或声明为其他类型的段仍然拒绝。企业微信 / 腾讯企业邮发往已发送副本的样本中，内嵌 PNG 曾声明为 `application/octet-stream`；该类差异用不含真实邮件信息的合成样例覆盖，见[验证指引](../development/validation.md)。

## 3. 已发送副本的扩展范围

SMTP 接受发送后保留本机快照，IMAP 同步到服务器副本后再对账。标准实现以本账号已发送文件夹中的 `Message-ID` 为关联证据；兼容层用于解释服务商改写该标识时仍可确定验证的关联信息。

对账只改变 MailX 对本机副本的展示和快照引用，不合并两条远端位置，不删除服务器邮件，也不增加 IMAP `APPEND` 或 SMTP 请求。桌面与 MCP 查询由同一存储结果决定是否显示 `localOnly` 副本，详细列表与阅读行为见[写信与发送](sending.md#9-已发送副本)。

本机发送结果和服务器副本可能按任意顺序进入数据库。主流程需要在两侧状态变化后都能对账，并能重新处理已有缓存；不能把一次头部下载当作唯一的对账机会。已记录的匹配应保持幂等，不能恢复已释放的快照。

### 3.1 中立接口

`core/src/mail/compatibility.rs` 定义 `ProviderCompatibility`，`core/src/providers/` 负责注册和具体实现。主流程只消费以下能力：

| 接口 | 用途 |
| --- | --- |
| `policy_key` | 标识当前兼容策略及版本，判断缓存头部是否需要重新处理 |
| `extra_header_fields` | 声明标准邮件头之外需要获取的字段，由既有 IMAP 头部通道按账号路由读取 |
| `original_message_id` | 从已获取的头部提取并校验原始邮件标识；没有确定证据时返回空 |
| `folder_delete_preserves_messages` | 标识该服务商删除 IMAP 文件夹是否仅移除标签而保留原邮件（默认 `false`；Gmail 为 `true`） |
| `is_protected_namespace_folder` | 标识服务商托管命名空间容器（如 `[Gmail]` / `[Google Mail]` 及其子路径），禁止在其下建子目录、重命名或删除 |
| `uses_overlapping_label_folders` | 标识该 IMAP 端点的多个文件夹映射自同一底层邮件库（同一封邮件以标签投影到多个目录，`\Seen` / `\Flagged` 与移入废纸篓跨标签共享；默认 `false`，Gmail 为 `true`） |
| `supports_compound_uid_sets` | 标识该 IMAP 端点能否正确处理逗号分隔的复合 UID 集合（默认 `true`；`imap.qq.com` 为 `false`，会话直接按无间隔连续段发送；未登记的同内核端点仍由核心自适应降级兜底） |
| 会话线索（`In-Reply-To`、`References`） | 不是服务商扩展点：这两个标准头部属于所有端点的基础头部集合，由 `parse_header` 解析后随头部入库，供会话归并使用（`storage/conversations.rs`）。引入时两种策略的 `policy_key` 都升到 v2（`default:v2`、`qq:v2`），已缓存邮件因此按下文补抓一次；归并只在同一账号内进行，不依据服务商品牌分支 |

策略根据实际 IMAP 连接端点选择。未知端点采用标准默认实现，不请求服务商扩展头部，也不启用其他服务商的规则；不能只凭账号邮箱后缀、UI 的 `providerId` 或用户选择的图标启动兼容行为。

iCloud 预设的 `imap.mail.me.com` 端点当前沿用标准默认策略，以原生 `Message-ID` 对账；没有已验证的 iCloud 专属身份规则，也未建立空的 iCloud 兼容模块。iCloud 无匹配时省略 SEARCH 响应，由上文的通用规则处理。若真实账号显示出协议或副本差异，再按本页边界补充证据与适配，不能将品牌分支散入同步、发送或存储主流程。

Gmail 模块位于 `core/src/providers/gmail.rs`，仅对实际 IMAP 主机名精确等于 `imap.gmail.com` 或 `imap.googlemail.com` 的账号启用（不区分 ASCII 大小写），头部 `policy_key` 仍保持 `default:v2`（不触发既有缓存重抓）。Gmail 以标签模拟文件夹，模块通过 `folder_delete_preserves_messages() = true` 声明删除用户文件夹时仅移除标签而无需先把邮件移入 `[Gmail]/Trash`（邮件保留在 All Mail 中），通过 `is_protected_namespace_folder` 保护 `[Gmail]` 与 `[Google Mail]` 命名空间容器及其系统子路径不被用户新建子目录、重命名或删除，并通过 `uses_overlapping_label_folders() = true` 声明重叠标签模型：主流程据此在跨目录视图与全选（未读、星标、全文搜索、联系人、标签、MCP）中按同账号、同来源与非空 `Message-ID` 合并展示一份代表副本（优先级：`INBOX` > 自定义目录 > `\All` > `Sent`，不合并无 `Message-ID`、同目录多 UID 或会话回复），并在本地标已读/星标与删除落盘时联动更新同源兄弟副本（仍仅向服务器发单次写回）。此外，带标准 `\All` / `\Flagged` / `\Important` 属性的虚拟汇总目录在所有 IMAP 账号上统一不计入未读总数，`\Flagged` / `\Important` 镜像目录跳过后台自动轮询与回填并在用户直接打开时按需同步。其余归档和已发送副本语义持续按真实账号验证演进，见 [Gmail 接入评估](../reference/gmail-integration.md#待验证的-gmail-语义)。

### 3.2 QQ 邮箱

QQ 模块位于 `core/src/providers/qq.rs`，仅对实际 IMAP 主机名精确等于 `imap.qq.com` 的账号启用，比较不区分 ASCII 大小写。后缀相似的其他主机不匹配。

该模块额外读取 `X-OQ-MSGID`，要求头部只出现一次，且值为带尖括号的单个 ASCII dot-atom `Message-ID`（与 MailX 生成格式一致）；折行、注释和带引号的旧式语法不参与匹配。重复字段、多个标识、缺失或畸形值都不作为关联证据。服务器原生 `Message-ID` 保持原值并优先匹配；QQ 保存的原始标识仅作为补充证据，不覆盖服务器邮件身份。同时通过 `supports_compound_uid_sets() = false` 提示 IMAP 会话在 `imap.qq.com` 上直接将非连续 UID 拆分为无间隔连续段发送（避免先发送逗号集合再触发自适应降级）；使用同内核但主机名不同的端点（如 `imap.foxmail.com`、腾讯企业邮及自定义域名）不扩大模块匹配范围，由第 1 节的通用 `* -<n> EXPUNGE` 容错与复合 UID 集合自适应降级自动恢复。

补充标识匹配还要求服务器邮件的 `from_address` 与 outbox 中冻结的 SMTP 信封发件地址一致。如果服务器原生 `Message-ID` 已对应同账号的任何 outbox 行，就不再用补充标识去匹配另一行；不能让一封服务器邮件的扩展头部覆盖其已有的原生关联。

这项规则解决服务商给已发送副本重新分配 `Message-ID` 的情况。规则按端点启用，不等于所有使用该端点的账号类型和别名均经过真实收发验证；具体范围以[验证指引](../development/validation.md)为准。

### 3.3 存储与恢复

对账只考虑同一账号、当前邮箱来源和当前 `UIDVALIDITY` 的服务器邮件，还必须属于该发件箱项的目标文件夹（默认按已发送角色），且可选、远端状态为 `present`，且没有待处理的删除记录。只有已接受的 outbox 行可以匹配并释放快照；`sending`、`queued`、未处理的 `unknown` 不因头部证据自动改变发送状态。

已发送副本先查原生信头。多条记录同头时，只有精确的 APPENDUID 回执才能进一步区分位置。无原生匹配时，服务商改写的标识也必须指向唯一候选。候选仍有歧义，或现有标签和提醒无法安全转交时，保留本机快照及其搜索记录，等待后续对账。原生和改写副本同时存在时只向原生目标转交一次。

旧版按信头保存的标签和提醒由后台分批核对。发件状态变化、重发和回复也在各自事务内核对旧绑定。未确认的投递可以阻止另一次投递认领同一信头。已明确解除的提醒或标签不会因后台重跑恢复。已收到的回复按原提醒时间判断，回复早于后台整理完成时也能结清对应提醒。

迁移 `0024_sent_copy_identity.sql` 为 `messages` 增加 `original_message_id` 和 `sent_identity_policy`：前者保存经校验的补充标识，后者保存已处理的 `policy_key`，空串表示旧头部尚未按当前策略处理。服务器原生标识仍保存在 `message_id_header`，不会被补充标识替换。

已有已发送缓存缺少当前策略的头部时，通过既有同步通道按每个文件夹（不限已发送角色，会话线索头部也需要补抓收件箱等文件夹）、每轮最多补抓 200 个旧 UID；已缓存但不在常规同步窗口内的 UID 也参与。`policy_key` 变化后重新获取，成功处理即持久化策略标记，即使没有提取出合法补充标识也不反复抓取。失败不写完成标记，后续同步重试；重启后按持久化标记继续。补抓不下载正文、不改变已读状态、不触发发送。

头部入库、SMTP 接受和用户 `markSent` 的事务都执行对账：头部入库处理服务器副本后到，接受路径反查已缓存的服务器身份，处理服务器副本先到；启动时还会对已有缓存补做标准 `Message-ID` 的历史对账。头部入库和同步对账限定当前文件夹，接受与启动对账按账号检查当前所有合格的目标文件夹。

同步每轮都会重新对账当前目标文件夹的缓存，包括 `STATUS` 未变而跳过完整同步的轮次，使撤销删除后重新可见的邮件、刚被识别为已发送角色的文件夹都能补做匹配。完整同步先提交本轮已确认的远端删除，再写入新头部或补抓身份并对账，避免用本轮已确认消失的服务器副本释放快照。匹配与快照引用释放在同一事务内提交，随后由既有事件刷新查询结果。未匹配的行继续保留本机副本，不因升级或补抓失败释放内容。

## 4. OAuth 身份与授权策略边界

`core/src/auth/` 提供与品牌无关的授权码 / PKCE、一次性 loopback 会话、按账号路由的 token HTTP（含可选 `client_secret` 与默认目标省略 `scope`）、grant 刷新协调、按 resource / scopes 隔离的 access token 缓存及 XOAUTH2。内置静态 OAuth 服务商列表包含 Microsoft 的两个条目（见 4.1），桌面端另支持受固定策略约束的 Gmail 自建 Desktop OAuth 客户端（见 4.2）；通用实现及本地受控测试不代表任何实际邮箱服务商已通过真实账号验证。

边界划分：`core/src/auth/` 只放与服务商无关的流程、数据类型和 `OAuthProvider` trait（注册项、身份验证器、可选的拒绝分类钩子）；服务商的客户端 ID、端点、主机、scope 与租户规则只写在 `core/src/providers/`，由 `providers/oauth.rs` 的列表和唯一查找函数提供。同步、发信和存储主流程不出现品牌分支。同一客户端 ID 可有多个注册项（端点不同），以注册项标识区分。

未来服务商适配器负责受信 issuer、固定授权 / token 端点、精确的 IMAP / SMTP host、port、TLS 与登录身份规则、允许的 resource / scope 目标、客户端注册策略以及身份响应的后端验证，输出稳定主体和目标邮箱证据。应用客户端注册项与账号 grant 分开存储；当前没有开放 BYOA 或任意端点配置，授权会话绑定监听器前、创建、恢复和重新授权时，均须校验邮件端点与登录身份策略；恢复持久化客户端项时还必须与受信策略核对端点、客户端 / 注册标识和允许目标，不能仅凭同名 provider 信任数据库中的 URL。邮箱别名、共享邮箱和委派授权必须由适配器明确验证，不由前端传入 subject 证明。

主流程持有凭证与存储，负责有界 HTTP、TLS、代理失败不回退、scope / 到期检查、轮换落盘、grant generation 和移除 / 重授权竞态。具体适配器不自行复制 refresh token、启动独立刷新任务或绕过账号路由；浏览器授权网页的网络路径与后端账号代理分别处理。MCP 不开放客户端注册、授权会话或 token 配置能力。
### 4.1 Microsoft（`core/src/providers/microsoft.rs` 与 `core/src/providers/microsoft/token_import.rs`）

Microsoft 的全部知识（客户端 ID、端点、主机、声明、错误码、已有令牌探测与能力映射）只在这组文件及其测试里，经 `providers/oauth.rs` 列出；`auth/`、同步、发信与存储保持品牌中立，前端和桌面宿主只通过 `providerId` 与共享命令访问。

- **两个入口，默认走 Microsoft Graph，同时兼容旧版 IMAP/SMTP 注册项与世纪互联中国版云环境。** `microsoft-personal`（界面“Outlook”）与 `microsoft-work`（界面“Microsoft 365”）的全球版新登录注册项为 `microsoft-personal-graph-v1` / `microsoft-work-graph-v1`，统一使用 `https://login.microsoftonline.com/common/oauth2/v2.0/{authorize,token,devicecode}` 与 `MailEndpointPolicy::Graph { graph_base_url: "https://graph.microsoft.com/v1.0" }`，创建 `MailBackend::Graph`（`backend: "graph"`）账号。旧版已保存的 `microsoft-personal-v1`（`/consumers/` + `smtp-mail.outlook.com:587`）与 `microsoft-work-v1`（`/organizations/` + `smtp.office365.com:587`）IMAP/SMTP 注册项保留在 `legacy_providers()` 中，通过 `providers::oauth::lookup_registration` 继续支持刷新令牌、策略校验与重新授权。回调均为 `http://127.0.0.1:{port}`，无路径（`redirectPath` 为空）。
- **世纪互联运营的 Microsoft 365（中国版，`cloud = "china21Vianet"`，仅限 `microsoft-work`）。** 在同一 `microsoft-work` 入口提供云环境切换（`global` 默认 vs `china21Vianet`；显式拒绝 `microsoft-personal` + `china21Vianet` 组合），完全锁死世纪互联官方端点、绝不接受调用方自定义 URL：
  - **自建世纪互联 Entra 客户端浏览器 PKCE 与设备码登录（`ms-cn-byo-v1:*`）**：接受用户在 `portal.azure.cn` 注册的 36 位 GUID `Client ID`、可选组织 `Tenant`（默认 `organizations`，允许非消费者租户 GUID 或多标签域名，显式拒绝 `common`、`consumers` 与个人消费者 `CONSUMER_TENANT`）以及可选 `Client Secret`（公共客户端默认无密钥，不强制填写密钥；提供密钥时以机密客户端模式保存在 `SecretStore`）。授权/令牌/设备码端点锁死 `https://login.partner.microsoftonline.cn/{authority}/oauth2/v2.0/{authorize,token,devicecode}`，邮件端点锁死 `https://microsoftgraph.chinacloudapi.cn/v1.0`（请求 `offline_access openid profile email https://microsoftgraph.chinacloudapi.cn/{User.Read,Mail.ReadWrite,Mail.Send}`）。确定性注册 ID 为 `ms-cn-byo-v1:{pub|sec}:{authority}:{hash16}`，由 `reconstruct_trusted_registration` 跨重启、同机/跨设备 E2EE 同步还原（`MailConnection::Graph` wire 结构零改动、零 SQLite 迁移，本地持久化于 `graph_connections.base_url`；公共客户端同步到设备 B 后可直接一键“重新登录”而无需重填 `Client ID` 或 `Tenant`），且 `adapt_registration` 严禁将其改写或降级为全球版 `microsoft-work-graph-v1`。
- **已有 OAuth 令牌登录与批量导入（全球版 `ms-token-v1:*` 与世纪互联中国版 `ms-token-cn-v1:work:*`）。** 在 `microsoft-personal` / `microsoft-work` 入口支持导入已有 `Client ID` + `Refresh Token`（含可选 `Client Secret` 与可选租户 ID/域名），不开放任意 OAuth 端点或邮件服务器：全球版锁死 `https://login.microsoftonline.com/{authority}/oauth2/v2.0/token`、`https://graph.microsoft.com/v1.0` 或 `outlook.office365.com:993` + `smtp-mail.outlook.com:587` / `smtp.office365.com:587`，注册 ID 保持 `ms-token-v1:{personal|work}:{g-rws|g-rs|g-rw|g-r|i-rws|i-r}:{pub|sec}:{authority}:{hash16}` 完全向后兼容；世纪互联中国版（仅 `microsoft-work`）锁死 `https://login.partner.microsoftonline.cn/{authority}/oauth2/v2.0/token`（禁止 `consumers` / `common`）、`https://microsoftgraph.chinacloudapi.cn/v1.0`（`https://microsoftgraph.chinacloudapi.cn/...` 作用域）或 `partner.outlook.cn:993`（隐式 TLS）+ `smtp.partner.outlook.cn:587`（STARTTLS，`https://partner.outlook.cn/{IMAP.AccessAsUser.All,SMTP.Send}` 作用域），注册 ID 为 `ms-token-cn-v1:work:{g-rws|g-rs|g-rw|g-r|i-rws|i-r}:{pub|sec}:{authority}:{hash16}`，均由 `reconstruct_trusted_registration` 跨重启与跨设备 E2EE 恢复重建，原地更新令牌（`reauthorize_oauth_token_account`）自动锁定原账号云环境、禁止跨云轮换。
  - **权威目录与 AADSTS 分类探测**：单次验证限时 60 秒且上限 6 次令牌端点请求；全球版未显式指定租户时按账号类型依次探测 `/consumers`、`/organizations`、`/common`，世纪互联中国版仅探测 `/organizations` 与遇到 `AADSTS50194` 时的邮箱域名目录（绝不探测 `/consumers` 或 `/common`）；全球版遇到 `AADSTS9002331` 自动回退 `/consumers`；`AADSTS65001` / `70000` / `70011` 允许在 `Auto` 模式下从 Graph 回退到 IMAP/SMTP，而 `AADSTS70008` / `700082` / `50173` / `700084` 立即判为令牌过期中止；`AADSTS7000218` / `7000215` / `7000222` 报 `clientSecret` 校验错，`AADSTS9002327`（SPA 应用）报 `clientId` 校验错，`AADSTS90072` / `900382`（不支持云环境）报 `unsupported`。全过程透传最新轮换的 `refresh_token`，不保存或透传 `error_description`。
  - **6 种能力档位与强制规范化刷新**：覆盖 `g-rws`（Graph 读写发）、`g-rs`（Graph 读发）、`g-rw`（Graph 读写无发）、`g-r`（Graph 只读）、`i-rws`（IMAP+SMTP）、`i-r`（仅 IMAP）；仅含 `Mail.ReadBasic`（不支持 `/$value` MIME）被拒绝。`Auto` 模式按能力优先排序（读写发 > 读发 > 读写 > 只读），同级优先 Graph。选定档位后，**必须**用最终 `registration.scopes` 再执行一次规范 `exchange_refresh_for_registration`，保证后续运行期 `TokenManager::refresh_owned` 精确匹配不会误清令牌。
  - **确定性主体与邮箱所有权校验**：Graph 账号以 `GET /v1.0/me/mailFolders/inbox?$select=id` 证明收件箱访问并以 `graph-inbox:{inbox_id}` 作为稳定主体，同时利用可选 `id_token`、`GET /v1.0/me` 及（路径编码安全的）`GET /v1.0/users/{encoded}/mailFolders/inbox` 进行一致性拒否校验（当令牌不含 `id_token` 且无 `User.Read` 时，收件箱访问经 Graph 实证，邮箱地址文本由用户声明）；IMAP 账号经 `imap::prove_mailbox_access` 以 XOAUTH2 求证并以 `imap-mailbox:{email_lower}` 作为稳定主体。
  - **权限裁剪与原地更新令牌**：`OAuth2Configuration` 暴露 `reauthorization: "importedToken"`、`can_send`、`can_write`，在 `Account::can_send`、`Storage::account_backend_in`、`outbox.rs` 与写回层按实际授权裁剪发信与服务端写回能力，只读/仅收信令牌仍可完整同步与阅读。原地更新（`reauthorize_oauth_token_account`）在保持同一 `(cloud, providerId, protocol, subject, mailbox)` 的前提下允许轮换 `client_id`、`client_secret`（`keep` / `clear` / `replace`）与能力档位并保留本地缓存。
- **作用域与权限。** 全球版新 Graph 注册项请求 `offline_access openid profile email https://graph.microsoft.com/User.Read https://graph.microsoft.com/Mail.ReadWrite https://graph.microsoft.com/Mail.Send`；世纪互联中国版 Graph 注册项请求 `offline_access openid profile email https://microsoftgraph.chinacloudapi.cn/User.Read https://microsoftgraph.chinacloudapi.cn/Mail.ReadWrite https://microsoftgraph.chinacloudapi.cn/Mail.Send`，均不设 `resource`；授权请求带 `prompt=select_account` 与 `login_hint`。旧版全球 IMAP/SMTP 兼容注册项沿用 `https://outlook.office.com/IMAP.AccessAsUser.All` 与 `https://outlook.office.com/SMTP.Send`（世纪互联令牌导入 IMAP/SMTP 使用 `https://partner.outlook.cn/IMAP.AccessAsUser.All` 与 `https://partner.outlook.cn/SMTP.Send`）。
- **身份验证、云隔离与自动归类。** 先用通用 `id_token` 解析（`aud`、`exp`、`nonce`），严格按云环境隔离 `iss`：全球版必须精确等于 `https://login.microsoftonline.com/{tid}/v2.0`，世纪互联中国版必须精确等于 `https://login.partner.microsoftonline.cn/{tid}/v2.0`（且拒绝消费者租户 `9188040d-6c67-4c5b-b112-36a304b66dad`，绝不跨云互认 `iss`），`tid` 与 `oid` 为标准写法的 GUID，绑定主体为 `{tid}/{oid}`。新 Graph 登录中，`MicrosoftGraphVerifier::check` 沿账号路由调用对应云 `base_url` 的 `GET /me?$select=mail,userPrincipalName,otherMails` 并过滤 `#EXT#` 合成 UPN 作为候选地址；仅全球内置 `/common/` 注册项在 `finalize_exchange`（新账号、非重新授权）按 `tid == 9188040d-6c67-4c5b-b112-36a304b66dad` 自动归类为 `microsoft-personal-graph-v1` 或 `microsoft-work-graph-v1`，世纪互联注册项保持 `ms-cn-byo-v1:*` 不变；`prove_mailbox` 调用 `GET /me/mailFolders/inbox?$select=id` 证明邮箱可用。旧版 IMAP/SMTP 账号重新授权沿用 `MicrosoftLegacyVerifier` 与 IMAP XOAUTH2 求证。
- **Microsoft Graph 收发与安全边界（`core/src/graph/`）。** 所有请求经账号路由与 rustls 发送，Bearer 令牌严格锁定 `base_url` 同源（跨源 `@odata.nextLink` / `@odata.deltaLink` 立即拒绝）；401 经 `ProtocolCredential::reject()` 至多触发一次刷新重试；文件夹通过 `$batch`（带单请求回退）解析系统角色，邮件经 `/messages/delta` 增量同步（遇到 `410 Gone` / `syncStateNotFound` 仅重置游标并保留 `graph_items` 本地 UID 映射），并对面向用户的目录按内存快照节流（10 分钟周期或计数 / delta 变化触发）补拉最多 500 封窗口外未读与星标邮件、以实测未读邮件数校准虚高的 `unreadItemCount`（遇到 `400 InefficientFilter` 自动回退无 `$orderby` / `$count` 的普通 `$filter`，仍被拒则静默降级保留原计数），正文按需流式拉取 `GET /me/messages/{id}/$value`，并在同一账号的正文下载之间复用一条连接（见[按需正文](mail-sync.md#已实现按需正文)）；发信对 Base64 `<= 4 MiB` 邮件走 `POST /me/sendMail`（`text/plain` 原始 MIME 并按信封补写 `Bcc:`），对超大附件非 OpenPGP 邮件走草稿 + `createUploadSession` + 320 KiB 对齐分片 `PUT`（`validate_upload_url` 按当前 `GraphClient` 的 `base_url` 云环境严格隔离受信任 HTTPS 主机后缀：全球版仅信任 `microsoft.com` / `office.com` / `office365.com` / `live.com`，世纪互联中国版仅信任 `chinacloudapi.cn` / `outlook.cn` / `partner.microsoftonline.cn`，绝不跨云互信，且严禁向预签名上传地址附带 `Authorization` 头，发前失败自动清理草稿）。
- **管理员关闭 SMTP AUTH（仅旧版 IMAP/SMTP）。** 仅 SMTP `535` 且增强状态 `5.7.139` 归为“管理员已关闭此协议”。
- **Windows 凭据大小。** Microsoft refresh token 常超过 1000 个字符，Windows 由桌面端与服务商无关的分条目包装存放，见[凭据库](secret-vault.md#7-oauth-凭证的大小限制)。
- **自动化验证与实测边界。** Graph 协议客户端、OAuth 自动归类、旧版兼容、增量同步、写回与大附件分片上传均有本地回环 Mock 自动化测试覆盖；真实微软个人/组织租户各组合的实测情况见[验证指引](../development/validation.md)和[接入评估](../reference/microsoft-integration.md)。

### 4.2 Gmail（`core/src/providers/gmail.rs`）

Gmail OAuth 仅参数化用户按账号独立提供的 Google Cloud 桌面应用凭据（`client_id` + `client_secret`），服务商固定策略与身份校验全部集中于 `core/src/providers/gmail.rs`，经 `providers/oauth.rs` 的 `is_custom_client_provider` 与 `reconstruct_trusted_registration` 暴露；不开放任意自定义 OAuth 端点或邮件服务器，也不向 MCP 或 Web 端 Device Flow 开放。

- **固定端点与协议。** 授权端点锁死为 `https://accounts.google.com/o/oauth2/v2/auth`，token 端点锁死为 `https://oauth2.googleapis.com/token`，`device_authorization_endpoint` 为 `None`（Google Device Flow 禁止 `https://mail.google.com/`）；邮件端点锁死为 `imap.gmail.com:993` 与 `smtp.gmail.com:465`（均隐式 TLS、`MailLoginPolicy::Mailbox`），复用既有 IMAP/SMTP XOAUTH2 与 `GmailCompatibility`。
- **作用域与授权参数。** 请求 `openid email https://mail.google.com/`；授权请求固定附带 `access_type=offline` 与 `prompt=consent select_account`（确保二次登录与重授权均下发 `refresh_token`），支持 `login_hint`；默认目标的 `grant_type=refresh_token` 省略 `scope` 并携带 `client_secret`。
- **客户端凭据隔离与轮换。** 校验 `client_id` 须以 `.apps.googleusercontent.com` 结尾并生成确定性 `gmail-custom-v1-<sha256前16位>` 注册 ID；`client_secret` 仅随该账号的 `TokenSet` 保存在 `SecretStore`（不写入 SQLite `oauth_client_registrations`、诊断日志、读取 DTO 或 E2EE 同步），遇到 `invalid_grant` 时仅清空 `refresh_token` 而保留 `client_secret`，支持同机一键重授权；重授权在 `(provider_id, issuer, subject, mailbox)` 完全一致时允许更换 `(client_id, client_secret)`。
- **身份验证与 E2EE 恢复。** `GmailOAuthVerifier` 解析 OIDC `id_token`，同时接受 `https://accounts.google.com` 与 `accounts.google.com` 并统一归一化为 `https://accounts.google.com`，以 Google 全局 `sub` 为稳定主体、`email` 为候选邮箱，并经 `imap::prove_mailbox_access` 向 `imap.gmail.com:993` 求证。跨设备 E2EE 同步通过 `reconstruct_trusted_registration` 按固定策略与 `binding.client_id` 还原注册项，设备 B 自动呈现 `needsReauthorization` 与预填的 `customClientId`（`credentialConfigured = false`），由用户补填或导入客户端密钥后重新授权。

## 5. 自建 Exchange 与 EWS

EWS 是独立邮件协议后端，实现在 `core/src/ews/`，通过账号的实际连接类型分派；不是依据微软品牌或邮箱后缀激活的 IMAP 兼容规则。独立「Exchange（自建服务器）」入口与 Microsoft 365 的 OAuth / IMAP/SMTP 入口分开。发现结果只是待选端点，不能自动授予密码信任。

EWS 使用共用账号路由、SecretStore、消息缓存和发送队列。协议实现提供目录、邮件和 MIME 操作；事务、来源校验、重试、撤销及副本对账由应用服务负责。暂不依赖专有邮件头猜测已发送副本身份，证据不足时保留本机快照。架构和限制见[Exchange EWS 接入](exchange-ews.md)，实测范围见[验证指引](../development/validation.md#exchange-ews-validation)。

## 6. AI 服务商：只按协议适配

本文的服务商模块针对邮箱。AI 连接只区分两种协议（OpenAI 兼容、Anthropic 兼容），流式客户端与智能体循环里没有按 AI 服务商品牌分支的判断；目录里的服务商 id 只用于名称、图标和默认地址。

- **思考（推理）按协议处理。** OpenAI 兼容读 `delta.reasoning_content` 或字符串形式的 `delta.reasoning`，Anthropic 读 `thinking` / `redacted_thinking` 块。回传规则是“服务器发来什么就原样发回什么，别的不加”：OpenAI 兼容用收到时的同一字段名放回那条助手消息，从没发过思考的服务器收不到这个字段；Anthropic 的思考块连同签名与 `data` 原样放回原位置。只回传给产生它的同一协议、连接、地址与模型。细节见 [AI Runtime](../ai-runtime/README.md) 第 3 节。
- **按声明请求思考等级。** 连接自报的能力优先于目录。OpenAI 兼容协议按声明发送开关或强度，DashScope 按服务商 ID 使用 `enable_thinking`。Anthropic 使用小于输出上限的思考预算。带字段的请求遇到 400 或 422 后按原请求重试一次，成功后在本次运行中记住该来源、模型和档位的降级。
- 真实服务商的实测结果写入[验证指引](../development/validation.md)；自动测试只覆盖协议样例。

## 7. 连接 TLS 实现

邮件协议连接默认使用 rustls，证书按操作系统信任库验证（`core/src/net/mod.rs`）。rustls 有意不实现有限域 DHE 和静态 RSA 密钥交换。少数服务器只提供这两类套件（例如新浪与 139 邮箱的 IMAP），rustls 与其没有共同的协议参数。这类连接改由系统 TLS 完成：macOS 为 Secure Transport，Windows 为 SChannel，Linux 为 OpenSSL。这是与服务商无关的通用规则，core 中没有按服务商或主机名登记的 TLS 例外。

IMAP、SMTP 与 POP3 建连时按以下规则选择（`net::with_tls_fallback`）：

1. 先用 rustls。仅当握手因协商或验签不兼容而终止——服务器回 `handshake_failure`、`insufficient_security`、`protocol_version` 告警，rustls 判定对方不兼容（`PeerIncompatible`），或证书信任已通过（系统信任或命中用户显式信任的指纹）但 rustls（`webpki` / `ring`）因证书格式或签名算法限制（如 X.509 v1、RSA-1024、ECDSA P-521、SHA-1 握手签名等）拒绝握手签名——才从建立连接开始用系统 TLS 重试一次，STARTTLS 的明文阶段也重新进行。证书本身被拒绝（`certificate`）、超时、连接中断（握手完成前连接被关闭或重置，报告为连接失败）、代理失败和其他握手错误都不重试。
2. 结果按端点（小写主机名、端口）记在进程内存中，不持久化。重试成功的端点在本次运行内直接使用系统 TLS，正文连接、IDLE 和重连不再先失败一次；重试失败不记录，下次仍从 rustls 开始。
3. 用 rustls 成功过的端点在本次运行内不再回退。

约束如下：

- 两次尝试都走同一账号路由，代理失败不回退直连。
- 系统库按系统信任库验证证书，最低 TLS 1.2；非证书握手错误与 rustls 一样只返回脱敏的通用原因。未信任端点在系统 TLS 握手失败时，核心会沿同一路由执行一次仅提取对端证书的独立探测（读完立即断开、绝不返回流或发送凭证），解析可辨识的证书问题后返回 `certificate`；端点保存了用户信任的证书时，系统库跳过自身校验，握手后按 SHA-256 指纹比对，只接受那一张证书（见[网络与安全](network-security.md)）。
- EWS 与 HTTPS（图片、翻译、AI、OAuth）只用 rustls，不经过回退。
- 降级风险：主动攻击者可伪造告警或异常握手签名，把本次运行内尚未用 rustls 成功连接过的端点推向系统 TLS，从而在服务器支持时协商没有前向保密的套件。证书与握手签名仍由系统验证，攻击者无法冒充服务器。
- Linux 安装包因此依赖系统 `libssl3`（DEB `libssl3t64 | libssl3`，RPM `libssl.so.3()(64bit)`）。

Windows 上能否回退成功取决于系统启用的套件。Windows 11 默认启用静态 RSA（`TLS_RSA_*`），未启用 `TLS_DHE_RSA_*`，与上述服务器协商的是静态 RSA，没有前向保密。Windows Server 2022 起默认只启用 TLS 1.3 与 ECDHE 套件，这类服务器在其上无法连接；手动禁用静态 RSA 的客户端也是如此。若 Windows 11 日后默认禁用静态 RSA 而服务器仍未支持 ECDHE，需要改用其他 TLS 实现。真实端点的检查方式见[验证指引](../development/validation.md)。

## 8. POP3 服务商差异与已知限制

<a id="pop3-provider-differences"></a>

POP3 是独立邮件协议后端（`core/src/pop3/`），按账号的实际连接类型分派，不是依据品牌或邮箱后缀激活的 IMAP 兼容规则；入口是「POP3」，与手动 IMAP/SMTP 分开。协议差异集中在这几处，主流程不出现品牌分支：

- **身份依赖服务器能力。** 有 `UIDL` 时以它作为服务器邮件的稳定编号；`CAPA` 未声明、或声明了但命令被拒时，先按「未探测到不支持」继续尝试，命令确认拒绝后才记为 `supports_uidl = 0`，改用 `TOP <n> 0` 信头加 `LIST` 尺寸的确定性指纹。探测结果只写 `supports_uidl` / `supports_top`，不改写用户已选的删服策略。没有 `TOP` 的服务器无法只读信头：指纹模式下既算不出身份，也不为取头部而读整封正文，这些邮件每轮被直接跳过，不建立本地行也不记账；有 `UIDL` 时超大邮件同样取不到信头，只记一条 `body_skipped` 账本，不建立无正文的本地行。
- **删除是两段确认。** `DELE` 只在 `QUIT` 时由服务器提交，MailX 在下一轮的列表里确认后才把账本记为已删除；中途断线或 `QUIT` 失败时服务器回滚，账本退回待删除。没有 `UIDL` 时按天删除仍跨轮执行（每轮用指纹重新匹配，`DELE` 只用本轮序号），但「本机删除时也删除服务器副本」不执行：没有稳定编号时无法跨轮确认为同一封。
- **收信即完整落盘。** 每封 `RETR` 全文写入本机后才是本机邮件；没有按需正文、部分抓取或历史回填。超过 100 MiB 的邮件只取信头并标为 `tooLarge`，不进入删除队列。
- **服务商适配点目前只有标准默认。** 邮件头按收信主机选择既有兼容策略（与 IMAP 使用同一张表），但 POP3 没有扩展头部补抓通道，也没有已发送文件夹、服务器文件夹、标记写回或服务器移动，因此 QQ 等品牌的已发送副本规则、目录命名规则都不适用于 POP3 账号。尚未为任何 POP3 服务商登记专属规则；遇到有证据的差异时按本文边界新增，不把品牌判断散进同步、存储或发送主流程。

已知限制：

- 只支持 `USER` / `PASS`。没有 APOP、`SASL` / `AUTH` 或 OAuth，因此只能用密码类凭证；不加密时密码与邮件明文传输，确认文案必须说明。
- 没有 IDLE，新邮件按前台 60 秒、后台 10 分钟的轮次发现；老邮箱首轮要逐封下载，可能持续较长时间，期间仍然只有一条连接。
- 没有服务器文件夹与服务器移动；预置的「已发送」「已删除」是本机文件夹，`local-sent:` 副本也只在本机。
- 已读与星标只改本机，不写回服务器，其他客户端看不到。
- 没有发送服务器时账号只收信，不能回复、转发或出现在发信地址列表；配置 SMTP 后才可以发信。
- 删除天数从该邮件首次完整拉取的时间算起，与邮件的 `Date` 头无关；修改天数立即按新值计算，不需要重新同步。
- 同一封邮件被服务器重新编号（UIDL 漂移）且新旧数量一致时按 `(Message-ID, size)` 合并；仅一方有 `Message-ID` 或尺寸不同则视为新邮件，可能重复下载。
- 服务器证书、TLS 套件与代理规则与其他邮件协议相同，见第 7 节与[网络与安全](network-security.md)；POP3 的 `STLS` 必须由服务器声明，否则按不支持处理。

真实 POP3 服务商的支持情况（`UIDL` / `TOP` / `STLS`、单封大小限制、删除后的网页端表现）尚未手测，验收方法见[验证指引](../development/validation.md#pop3-validation)。

## 9. IMAP 位置编号

连接在登录后按实际端点和完整能力名选择一种 FETCH 属性。Gmail 与 Googlemail 的 IMAP 端点声明 `X-GM-EXT-1` 时优先读取 `X-GM-MSGID`。其余声明 `OBJECTID` 的连接读取区分大小写的 `EMAILID`。仅声明 `OBJECTID+` 时保持普通信头请求。账号名称、域名后缀、信头、会话编号与文件夹编号都不能提供这种证据。

单封缺号、重复或无效值不影响其他信头。扩展请求遭拒或响应无法解析时，本轮停用扩展，连接可用时重取普通信头，必要时通过原账号路由重连。认证、网络和策略错误走原有错误处理。存量补号只读已知 UID 的编号，不取正文。补号失败不追加信头请求。新一轮重新检查能力。

Gmail 对象编号可确认同一来源内的标签关系。标准内容编号只能为内容复用和移动核对提供证据。EWS、Graph 使用各自的项目映射，POP3 使用本地投递。
