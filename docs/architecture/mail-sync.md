# 账号、同步与发信

状态：**文件夹与邮件头同步、按需正文、IMAP IDLE、标记 / 删除写回、本机归档和 SMTP 发送已有实现**。IMAP 与 SMTP 均经账号路由；平台与服务商证据见[验证指引](../development/validation.md)。账号配置详见[账号配置](account-configuration.md)，状态与参数可随验证修订。

## 已实现：文件夹同步

- `MailxCore` 为每个账号运行一个 tokio 后台任务：读取同步计划 → 不持存储锁完成 IMAP 登录、`ID`（服务器提供时）和完整 `LIST "" *` → 短事务写入目录。目录首次及每 10 分钟到期后刷新；只有匹配 tagged OK 的完整结果可触发删除对账，逐目录 STATUS 失败不影响目录发现。
- 凭证只用于其确认时的端点；服务器、TLS、用户名或代理变化后报告 `credentialUntrusted`，不会把旧密码发往新端点。
- 登录失败区分断线、服务器暂时拒绝与凭证失效：从等待问候语到登录完成，连接在两次回复之间或半条回复处断开都归为 `network`（STARTTLS 协商中断线同样如此，不再当作服务器不支持）；IMAP 登录收到 `[UNAVAILABLE]`、`[SERVERBUG]`、`[INUSE]`、`[LIMIT]`、`[OVERQUOTA]`、常见的临时限流 / 服务不可用文字（无永久认证失败码），或服务器用 `BYE` 代替问候语时归为可重试的 `serverBusy`（重试规则见下文“服务器限制登录时的共用冷却”），OAuth 令牌端点限流或暂不可用时相同；没有这类信号的 `BAD` 与无法解析的回复仍为可重试的 `protocol`。以上都不误报密码错误；确属密码认证拒绝（`authentication`）时，若该账号在当前 `mailboxSourceId` 下此前已成功同步过，允许最多 2 次拉长间隔的保守自动重试（30 秒 → 2 分钟，期间不受窗口聚焦或自动后台信号提前打断，重试成功同时自动恢复推送监听与写回），连续耗尽后才停为 `willRetry=false`；首次配号或从未同步成功的账号仍首次即停。服务器证书被系统拒绝（`certificate`）时同步状态保留固定分类 `certificateProblem`（不含域名与原始平台诊断）：若账号此前已成功同步过且不属于严重异常（已吊销 `revoked`、签名无效 `badSignature`、用途不符 `wrongPurpose`），则因 TLS 在证书校验失败时于发送任何凭证之前中止，允许最多 4 次有界退避重试（15 秒 → 60 秒 → 3 分钟 → 5 分钟，不受窗口聚焦打断，但响应手动刷新与网络恢复）以平滑度过服务商证书轮换或公共 Wi-Fi 认证期，耗尽后才停为 `willRetry=false`；严重异常与从未同步过的新账号仍首次即停。处于 `certificate` 停止态的账号支持通过用户显式手动刷新（`sync_refresh`，不含 AI/MCP 的 `accounts_refresh_sync`）、账号设置里「检查连接」验证收信通过后的自动恢复，以及（非严重异常且非手动同步模式时）系统网络恢复在线触发单次尝试恢复。凭证缺失 / 不受信任、服务器不支持 STARTTLS 与 OAuth 刷新端点确认授权失效时不自动重试，直到账号被修改；网络、代理、TLS 与超时按 §2 退避重试。当 OAuth grant 本身仍有效（未出现 `invalid_grant` 等授权失效），但 IMAP 认证阶段收到服务端 `NO` / `BAD` 拒绝（`OAuthRejected`）时，先受 30 秒刷新冷却约束尝试刷新一次并重连，若仍被拒则按指数退避有界重试（最多 `MAX_OAUTH_REJECTION_RETRIES` 轮），耗尽预算后才停为 `signInRequired`；若此后用户手动刷新且本地 OAuth refresh token 仍可用，同步与 IDLE 工作线程可直接重启恢复。对处于 `authentication` 停止态的账号，用户显式手动刷新（`sync_refresh`，不含前后台切换、网络恢复及 AI/MCP 的 `accounts_refresh_sync`）也会以单次尝试模式重启新任务世代（待首轮认证通过后再拉起推送监听，避免单次点击并发两次登录），若仍被拒则立即停回 `willRetry=false`。明确的服务商安全策略拒绝（`providerPolicy`）也停止头部同步与标记写回，保留缓存和待写队列；处理后手动同步或修改连接可建立新任务世代，前后台切换及新增标记不解除暂停，旧任务迟到结果不能阻止新世代。
- 角色识别顺序：INBOX 名称 → SPECIAL-USE 属性 → 顶层（或 INBOX 下）的常见名称；每个角色只分配给一个文件夹。层级由服务器分隔符得出，`INBOX.Sent` 这类系统文件夹与收件箱并列显示。
- 文件夹按账号的 `mailboxSourceId` 隔离：切换服务器后旧列表不再显示，旧服务器迟到的结果会被丢弃；同一服务器名称在多次同步间保持本地 ID。
- 尚未实现：OBJECTID 改名识别、NOTIFY；服务商矩阵尚未验证。

## 已实现：所有可选文件夹邮件头同步

- `SyncManager` 按账号调度，账号间并发、暂不设全局账号并发上限；每账号正常使用一条连接，收件箱先、其余目录按稳定顺序串行处理。同步拆为**快轨**与**慢轨**双层：快轨仅对账 `INBOX` 与当前聚焦/点选的远端目录（跳过 `LIST` / 全目录遍历），慢轨每 5 分钟以上或手动刷新、目录树 10 分钟到期刷新时轮巡全部可选目录；快轨不重置非目标目录的 `FolderSyncState`，并保留未参与快轨目录已有的账号级部分失败状态。每目录先 `STATUS` 更新计数（服务器支持 `CONDSTORE` 时顺带请求 `HIGHESTMODSEQ`，若被非标服务器拒绝则在同连接自动回退 4 字段）；若 `UIDVALIDITY`、`UIDNEXT`、`MESSAGES`、`UNSEEN` 与 `HIGHESTMODSEQ` 均与该目录上次完整处理时相同，且距上次完整处理不足 10 分钟，则跳过 `EXAMINE`、`SEARCH` 与标志对账（服务器不返回 `UIDNEXT` 时从不跳过；若上次完整处理中 `UID SEARCH UNSEEN` 已将陈旧的 `STATUS` 未读数修正为实际匹配数，快速跳过期间继续保持修正后的未读计数）。`STATUS` 快照只保存在同步任务内存中，任务启动、手动刷新、休眠唤醒或某目录本轮失败后，下一轮总是完整处理；IMAP IDLE 收到变更推送后也会跳过收件箱的快速跳过，立即对账收件箱标志。
- **可配置的检查新邮件频率与后台稳态轮询**：应用提供全局设置 `mail.syncInterval`（`seconds30`、`minute1` 默认、`minutes3`、`minutes5`、`minutes15`、`manual`）与单账号可选覆盖 `Account.syncInterval`（迁移 0084，`null` 跟随全局）。桌面端驻留后台或托盘时按有效频率对收件箱保活快检，**不再因安静而指数退避拉长到 10 分钟**：无实时推送通道的账号（Microsoft Graph，或推送未在线的 IMAP / Exchange EWS）在 `seconds30` / `minute1` 下前台分别每 15 / 20 秒、后台严格每 30 / 60 秒运行快轨，`minutes3` 以上前后台均按所选周期运行；推送通道在线（`IdleHealth::Live`，包括 IMAP IDLE 与 Exchange EWS Streaming Notifications）时新信靠推送秒级唤醒，同时仍保留前台 ≥ 60 秒、后台 ≥ 2 分钟的轻量 `INBOX` 快检以兜底不推跨端 `\Seen` 变更的服务商。设为 `manual`（仅手动）时关闭自动轮询与常驻推送，启动不自动联网，仅响应手动刷新、点选目录与发信后对账。窗口从后台回到前台时，冷却 3 秒（`FRONT_WAKE_MIN_GAP`）后立即运行一次快轨收敛已读状态（`manual` 除外）；侧栏切换到任意可选远端目录经 `sync_focus_folder` 纳入快轨并触发 15 秒冷却的即时同步；前端捕获系统网络恢复在线经 `sync_network_online`（核心 3 秒节流）打断瞬时失败长退避并重连断线中的推送监视任务。
- **同步连接跨轮复用**（`core/src/sync/held.rs`）：IMAP 同步线程一轮结束后保留已登录的连接给下一轮使用，历史回填也用这条连接，避免每十几秒登录一次。
  - 只对声明 `UNSELECT` 的服务器保留。上一轮最后读取的目录仍处于打开状态，服务器可能用旧视图回答它的 `STATUS`，漏掉新邮件；因此等待下一轮之前先用 `UNSELECT` 离开该目录，也避免服务器以目录正在使用为由拒绝删除或重命名。`CLOSE` 会清除带 `\Deleted` 的邮件，从不使用。没有 `UNSELECT` 的服务器仍每轮登录一次。
  - 下一轮开始时先发 `NOOP` 确认连接仍可用（上一轮之后没有等待就继续时改发 `UNSELECT`）。这两条命令 5 秒内没有成功应答、连接已断开，或当前应使用的代理与建立连接时不同，就改用新连接，不记为失败。系统网络恢复在线后直接新建连接。
  - 最多空闲保留 4 分钟，短于路由器和代理常见的 5 分钟空闲超时，因此不发保活命令；下一轮在 4 分钟以后、账号为仅手动同步或本轮失败时立即登出。
  - 服务器因连接数过多拒绝该账号的任一后台连接或正文连接时，同步连接立即登出让出名额，之后 10 分钟内每轮结束就登出。
- **服务器限制登录时的共用冷却**（`core/src/sync/sign_in.rs`）：同步、历史回填、IDLE、正文、预览、写回、已发送副本和验证码读取各自登录，但共用同一份账号级状态。
  - 任一连接收到 `serverBusy`（连接数过多除外）后，该账号的后台登录暂停 20 秒；暂停结束后再次被拒则依次为 40、80、160 秒，最长 5 分钟，各加不超过 25% 的随机量。同一次暂停内的多次拒绝只算一次，任一登录成功即清零。
  - 暂停期间后台登录直接按 `serverBusy` 处理，不连接服务器，也不写 `imap_login_failure`。暂停结束后先由一条连接试登录，其余等它的结果。
  - 用户正在等待的登录（打开正文、读取附件）不受暂停影响，但被拒后不再连续重试。手动刷新和修改账号设置立即解除暂停。文件夹操作和“检查连接”直接登录，不参与这份状态。
  - 同步线程在暂停期间不因窗口聚焦、推送、网络恢复或 AI / MCP 刷新提前重试；仅手动同步的账号只在期间有新请求时，于暂停结束后重试。IDLE、写回和已发送副本等到暂停结束，不累计各自的失败次数或尝试次数；历史回填留到下一轮，不标记失败。离线下载按网络问题暂停整个账号，不隔离单封邮件。
  - 因连接数过多被拒时不暂停其他连接，被拒的连接按自己的退避重试，其中同步线程至少等 20 秒。
- **锁屏和休眠**：锁屏时窗口失去焦点，算后台，继续按有效频率运行快轨；休眠时系统不执行同步，唤醒后到期的轮询恢复。IDLE 另有睡眠检测与主动重连，见下节；不提供睡眠中收信。
- 同步 LIST 中全部可选文件夹，包括已发送、草稿、归档、垃圾邮件、回收站和自定义目录；不可选容器仅显示层级。使用 `EXAMINE` 和 `BODY.PEEK[HEADER.FIELDS (DATE SUBJECT FROM TO CC REPLY-TO MESSAGE-ID CONTENT-TYPE CONTENT-DISPOSITION IN-REPLY-TO REFERENCES)]`（另加端点兼容策略声明的字段），同时读取 UID、FLAGS、INTERNALDATE、RFC822.SIZE 与 BODYSTRUCTURE；不读取正文或附件内容，不发送 SELECT、STORE 或其他写命令。
- STATUS 以 tagged OK 完成但没有可匹配数据（例如服务器把中文目录名返回成 `???`），或缺少请求的计数时，改用原始目录名执行只读 EXAMINE，从 EXISTS 取得总数，再用完整的 `UID SEARCH UNSEEN` 结果计算全目录未读数；不使用无法匹配的 STATUS 行，也不把 EXAMINE 的 `[UNSEEN n]` 序号当作计数。完整处理复用这次 EXAMINE 与未读 UID 列表，不再重复发送 `UID SEARCH UNSEEN`；取得的 UIDVALIDITY、UIDNEXT 与计数仍参与上述快速跳过判断。此路径只接受命令完整成功，不对拒绝或损坏连接降级。
- 目录名本身带空格或特殊字符时（例如 `Deleted Messages`），服务器可能把请求里的目录名不加引号地回显在 STATUS 响应里（`* STATUS Deleted Messages (MESSAGES 0 ...)`），裸名与其后的计数列表无法区分，任何客户端都读不回来。这类目录不再走 STATUS 快速路径，直接用只读 EXAMINE 打开并用完整的 `UID SEARCH UNSEEN` 计算未读数，行为与上面的 STATUS 兼容路径一致；名称可作为单个 atom 传输的目录不受影响。
- 各类 `UID SEARCH`（窗口、旗标、未读、历史回填、UID 确认与移动找回）优先采用显式 SEARCH 结果。RFC 3501 要求无匹配时也返回空的 `* SEARCH`，但部分服务器（如 iCloud）在有邮件的目录里无匹配时只回匹配的 tagged OK。作为通用客户端，MailX 把省略 SEARCH 响应的匹配 tagged OK 视作无匹配，与显式空 SEARCH 同样处理，包括据此标记本地缓存已删除和提交零未读计数。唯一例外是搜索期间出现与当前选择不同的 UIDVALIDITY：此时结果可能属于另一代目录，仍视为失败，不清理缓存也不覆盖计数。命令被拒绝、tag 不匹配或连接中断仍按失败处理。
- 明确消费完成的单目录命令拒绝（`NO` / `BAD`）记为 `folderUnavailable`，保留缓存并在同一连接继续其他目录；STATUS 及其兼容路径失败时保留上次计数，新发现目录显示计数未知。若收件箱及其他正常目录本轮成功，仅个别**非收件箱**目录被服务器以完整 `NO` / `BAD` 拒绝，该失败隔离在对应目录的 `FolderSyncState` 内（打开该目录时就近提示），不将整个账号置为失败，也不打断自适应安静退避；其中在 `EXAMINE` 阶段被拒的非收件箱目录在当前目录刷新周期（10 分钟）内跳过常规轮询，直到下次 `LIST` 刷新或手动同步 / 休眠唤醒时再重新探测。`INBOX` 被拒、整轮无任何目录成功，以及超时、EOF、BYE 或不完整响应仍使账号报失败；传输中断会丢弃旧连接并退避重连，从下一未处理目录继续，避免一直卡在首个坏目录。认证 / 信任失败及明确的服务商安全策略拒绝仍停止整个账号。
- **连接失效时的目录重试**：一轮之内连接被服务器关闭或返回无法使用的响应（协议错误、EOF、BYE、超时）时，先丢弃该连接并按退避重连，再在新连接上把刚才失败的目录重读一次；只有再次失败才记为目录失败并让账号报失败。其中命令中途的 EOF / `BYE` / TCP 重置等流断开统一归类为可重试的 `network`（I/O 超时归类为 `timeout`），不再误报为“无法识别的回复”（`protocol`）；仅真正无法解析或违反协议的响应保持 `protocol`。每轮最多这样重试一次，因此服务器关闭空闲连接造成的一次性断连不会再让整轮同步失败，也不需要用户做任何操作。目录失败事件同时记录客户端自己构造的命令动词（如 `STATUS`、`UID SEARCH`），用于定位是哪一步出的问题；不记录服务器原文、参数或文件夹名。
- `mail-parser` 启用 `full_encoding`，解码 UTF-8、GBK、GB2312、GB18030 等编码的主题和地址显示名。收件时间依次取 INTERNALDATE、Date 头和同步时间，保存为 UTC 毫秒时间；缺失或损坏字段按空值兜底，不记录原始邮件头。
- 头部同步读取 `In-Reply-To` 与 `References` 并存入 `messages`（迁移 0027），写入批次之后立即尝试归并会话（`conversation_id`，账号内）：先按 `References` / `In-Reply-To`（取最近 20 个引用；命中被引用的邮件，也命中引用了同一根邮件的兄弟邮件，根邮件未缓存时同样成立），再对没有任何线索头部的邮件做主题兜底，兜底只接受 30 天内、同一对象之间、至少一封己方发出且一封对方发来的双向往来（≤20 封）；单向通知即使主题相同也不成会话。归并失败只留下无会话的邮件，不影响同步。会话规则变化时递增 `threading_version`（迁移 0028 清空旧值），后台按批（每批 200 封、批间释放服务锁、先旧后新）对旧版本的邮件重新归并，出错不影响使用，下次启动继续。已缓存邮件通过 `policy_key` 升级（`default:v2`、`qq:v2`）逐文件夹补抓这两个头部，见[邮箱服务商兼容层](provider-compatibility.md#33-存储与恢复)。
- 附件标志来自 BODYSTRUCTURE：附件 disposition，或 multipart 下既非 text / multipart 且非 inline 的叶子部分，视为有附件；纯文本、HTML、multipart/alternative 中的正文部分不因此成为附件。头部同步本身不建立附件记录或正文预览。
- 邮件与游标存入 `messages` / `folder_sync_cursors`，经 `emails_list` / `emails_get` 提供本地只读查询。任意目录可搜索、筛选未读和分页；统一收件箱只汇总 inbox 角色。逐目录提交后更新数据版本，前端刷新受影响的查询，无关目录结果不会打断当前分页和选中。
- **瞬时失败的展示节流**：可自愈的失败（`network`、`proxy`、`tls`、`timeout`、`serverBusy` 以及处于有界自动重试期的 `authentication` / `certificate` 且 `willRetry=true`）不立即打扰用户。核心在 `AccountSyncState` 与 `FolderSyncState` 上带 `failure_since`（本轮连续失败的起始时间，成功一轮后清空），前端按“该轮失败已持续 30 秒”决定是否显示：侧栏感叹号、统一收件箱 / 列表的空态与“同步异常”一行、Now 页的同步汇总都等满半分钟才出现，期间按“正在同步”呈现。需要人处理的失败（已停止的认证 / 证书失败 `willRetry=false`、重新登录、服务商策略、凭证缺失 / 不受信任、不支持的服务器、存储与协议错误）立即显示。设置页与账号头部不受节流约束，始终说明正在重试；手动同步的重试结果同样照常显示。隐藏的失败仍写入诊断日志。前端实现见 `frontend/src/features/accounts/sync-quiet.ts`。
- 每目录状态区分等待、同步、成功和失败；数量受限通过 coverage 单独表示，不能将未完整覆盖一律显示为“正在同步”。缺主题显示“（无主题）”，缺摘要不留摘要行，详情按需下载正文，成功后更新纯文本摘要。
- 新增 / 删除目录在下一次完整目录刷新后体现；无 OBJECTID 时改名按旧目录消失、新目录出现处理。目录变为不可选后隐藏旧消息；外部移动按源目录删除、目标新增对账，按各自窗口最终收敛，不保证跨目录瞬时一致。
- 标记读取对这类服务器的处理：`UID FETCH <set> (UID FLAGS)` 正常完成却始终不返回任何 FLAGS（2925 实测）时，保留这些邮件上次已知的状态，目录本轮照常完成，只带一条可重试的 `flagsIncomplete` 提示；不重连，避免把账号推入登录失败。若服务器因批次中包含已彻底删除的 UID 而对 `UID FETCH <set> (UID FLAGS)` 返回 tagged `NO`（飞书企业邮箱 / `go-imap` 实测），先用 `UID SEARCH UID <set>` 核对仍在远端的 UID；仅当确有 UID 已消失时将消失项标为已删除并对剩余 UID 重试拉取标记，若全部 UID 仍在远端则仍按 `folderUnavailable` 失败处理。见[应用 API](../contracts/app-api.md)。

尚未实现：同步窗口之外的历史回填、同步窗口设置、CONDSTORE / QRESYNC 与 Gmail 标签语义。附件保存、标记写回、IDLE 和发信已有实现，分别见本文后续章节及[写信与发送](sending.md)。

## 已实现：按需正文

- 打开缺少正文的邮件时，按账号路由建立只读正文会话并 EXAMINE 目录、核对 UIDVALIDITY，不改变已读标记。同账号正文请求仍由 `Semaphore(1)` 串行，健康会话在完成后最多空闲保留 5 分钟（从最近一次下载或预热起算）；来源或账号 revision 不匹配、超时或连接不可用时丢弃。复用会话中已选中同一目录与代际时跳过重复 EXAMINE；空闲断连立即新建会话，不占用新连接的三次重试预算。
- 空闲会话由每账号唯一的维护任务照看：每 30 秒在持有该账号正文闸门时发一次 `NOOP`（单次上限 5 秒），既防止服务器与 NAT / 代理表把连接判为空闲而断开，也提前发现已断开的连接；失败、超时或连接不再干净即关闭，不重连。维护期间到达的下载等这一个往返后复用该连接。复用前若该连接超过 45 秒未应答（如睡眠唤醒、切网后保活未能按时进行），先发同样受 5 秒上限约束的 `NOOP` 探测，失败时直接新建会话且不计入重试次数，避免在静默断开的连接上等满正文 FETCH 预算。账号修改、删除与核心退出会同时取消维护任务并关闭空闲会话。
- Microsoft Graph 账号同样为正文下载保留最多一条空闲 HTTPS 连接，空闲期限与上面相同，账号修改、删除与核心退出时一并关闭；其他 Graph 请求（同步、写回、发信）仍各自建连，不使用这条连接。复用前核对来源、账号 revision、服务器和当时生效的代理，任一项变化就新建连接，代理失败不回退直连。HTTP 没有 `NOOP`，因此不做保活探测：连接已被关闭时，同一请求立即改用新连接重发；3 秒内没有任何响应时，另开一条新连接并行请求，先响应的为准。重发只用于这个只读的正文 GET，不占用重试次数。
- 预热：`emails_warm_body_session { emailId }` 只是提示，立即返回，从不下载正文、不改变已读状态。核心仅对 IMAP 与 Microsoft Graph 账号、且该邮件仍需下载正文或同目录前后两封内有缺正文的邮件时，在后台按账号路由建连并 EXAMINE 该目录（建连与 EXAMINE 各受 10 秒上限），成功后作为空闲会话停放并交给维护任务；Graph 账号只建立 HTTPS 连接（上限 10 秒），不发送任何请求或令牌；账号已有空闲会话、正在进行的下载或另一个预热时不做任何事。预热建连期间持有该账号正文闸门，期间到达的下载会等待并复用这条连接。桌面前端在指针停留在缺正文的列表行约 150 毫秒后，以及阅读区打开的邮件正文就绪后发出该提示。
- 普通邮件直接用 `UID FETCH <uid> (UID BODY.PEEK[])` 下载完整 MIME。带附件且大小至少 96 KiB，或任何邮件大小至少 256 KiB 时，先读取 `BODYSTRUCTURE`；只有可延迟附件的编码体积合计至少 64 KiB，才合并抓取根头、正文和内联部件并把大附件写成内部占位（合成前先经 MIME 解析校验，异常立即回退完整原文）。整封超过 `MAX_MESSAGE_BYTES`（100 MiB）的 IMAP 邮件同样先走这条 `BODYSTRUCTURE` 局部计划——完整回退在发出 `BODY.PEEK[]` 之前就按已知大小拒绝——因此大附件邮件仍能读到正文与附件元数据；EWS / Graph 只能下载完整 MIME，超限时直接记为 `tooLarge`。被拒绝、语法不支持、嵌套 `MESSAGE/RFC822` / `MESSAGE/GLOBAL`、`MULTIPART/ENCRYPTED` / `MULTIPART/SIGNED` 与 PGP / S/MIME 加密签名载荷或可延迟附件不足阈值时，同一会话回退完整原文。用户显式触发重新拉取正文时拉取完整原文（已知整封超限的 IMAP 邮件除外，仍沿用局部读取策略）；按需缓存中的附件、OpenPGP 解密验签与 `.eml` 导出、转发和本地复制在需要完整原文时自动升级（升级失败时复用 `preserve_ready_cache` 保留已有可读局部缓存，已脱离远端的局部缓存拒绝导出或转发 0 字节占位附件），正文读取、内联图片与搜索无需等待大附件。超过 `MAX_MESSAGE_BYTES` 的 IMAP 邮件无法升级完整原文，其中的延迟附件因此改为单段按需读取：按合成占位时的 `X-MailX-Section` 段路径发 `UID FETCH <uid> (UID BODY.PEEK[<section>])`，只取该段并用占位头里的 `Content-Type` / `Content-Transfer-Encoding` 解码（缓冲单段上限 `MAX_ATTACHMENT_SECTION_BYTES` 256 MiB），不下载整封原文；拿不到段路径（非 IMAP、非延迟占位或已脱离远端）时回退原来的完整升级。转发与编辑为新草稿在整封无法升级时也用这条单段路径取回延迟附件（`forwarded_files_with_deferred`），回复只读正文，不受影响。同一条段路径还能边收边解码写盘：`attachment_content_streaming` 把 base64 / 7bit / 8bit / binary 的非文本附件按块异步交给调用方（桌面保存与 Web 端下载走这条，流式单段受 `MAX_STREAMED_ATTACHMENT_SECTION_BYTES` 硬上限保护），不再把整段载荷读进内存；text/* 要经 MIME 解析器做字符集转换、quoted-printable 也只走缓冲解码，仍按单段上限 256 MiB 处理。前台与完整补齐下载期间通过 `CoreEvent::BodyDownloadProgress`（`mailx://body-download-progress`）节流推送字节进度与完成标记，后台预取保持静默。
- 其他连接写回已读状态时，服务器可能在正文前后单独推送 FLAGS。下载连接跳过这类通知，继续等待目标 UID 的完整正文和匹配的成功响应。如果只收到标记通知就结束，保留可重试的协议错误。
- 同一邮件的请求共享结果。来源、账号 revision、可选目录、UIDVALIDITY、present 与任务代际在开始、提交和读取时验证；账号修改会取消旧任务。网络、MIME 解析和 blob I/O 不持全局服务锁。
- 已知 RFC822.SIZE 超过 100 MiB 时，EWS / Graph 与需要完整原文的 IMAP 请求不发 FETCH；IMAP 的正文读取按上一段的 `BODYSTRUCTURE` 局部计划进行，完整回退在 `BODY.PEEK[]` 之前按已知大小拒绝。接收层在超限 literal 预分配前拒绝，累计 payload 同样受限。正文 FETCH 预算为 `max(30s, size / 64 KiB/s)`，最多 10 分钟；未知大小用 10 分钟硬上限，其余命令仍为 30 秒。
- 下载完成后净化并缓存正文、附件元数据和摘要，HTML 只经隔离协议提供。失败持久化受控原因码（包括 `providerPolicy`），界面保留手动重试；`tooLarge` 仍为永久失败（不再自动重试）。对于整封超过 100 MiB 的 IMAP 邮件，升级时迁移 0079 一次性清掉旧版本留下的 `tooLarge` 标记以便重新尝试 `BODYSTRUCTURE` 局部读取；后台离线整封下载或整封导出遇到尚未打开过的超限 IMAP 邮件时，只记录 `offline_failure = 'tooLarge'`（或重置回 `missing`）而不把 `body_state` 置为 `failed`，只有前台确实尝试 `BODYSTRUCTURE` 仍无法局部读取时才落为永久 `tooLarge`。EWS / Graph 只能下载完整 MIME，超限时直接记为永久 `tooLarge`。缓存、图片与隔离边界见[存储设计](storage-search.md)和[网络安全](network-security.md)。

### 全局提前下载离线邮件与按文件夹离线保存

- **全局时间窗口（`mail.offlineWindow`）与单账号覆盖（`Account.offlineWindow`，迁移 0093）**：全局可选 `off`（默认，仅打开时加载）、`days7`、`days30`、`days90`、`year1`、`all`，单个支持按需正文的远端账号（IMAP / Microsoft Graph / Exchange）可通过 `Account.offlineWindow`（`null` 表示跟随全局，非空覆盖）独立指定时间范围或单独关闭（例如仅工作邮箱全量离线、个人邮箱关闭）；读取旧配置文件时，缺失 `offlineWindow` 且旧字段 `prefetchInboxBodies: true` 自动迁移为 `days30` 并清理旧字段。开启后，按每个账号的有效窗口并入该账号串行离线队列，作用于所有支持按需正文的常规远端文件夹（**跳过**虚拟镜像目录、本地 / POP3 目录、已暂停同步目录，以及默认跳过 `junk` / `trash`），按 **收件箱 → 显式 `keep_offline` / 一次性下载 → 已发送 → 其余文件夹** 的优先级、每文件夹内按 `received_at DESC` 下载完整原文（`is_partial = 0`，受 `MAX_MESSAGE_BYTES` 100 MiB 保护，保留已读 / 星标与远程图片策略）。窗口命中的邮件保持 `body_retention = 'cache'`，不污染单夹 `keep_offline` 状态；全局窗口改为 `off` 时仅取消跟随全局账号中未被前台阅读合并（`flight.interruptible == true`）的 `window_only` 飞行任务，不打断显式开启单账号覆盖的邮箱；单账号有效窗口改为 `off` 时仅取消该账号对应任务。打开邮件时，若已有可复用的同目录 IMAP 连接且该账号有效 `offlineWindow` 已开启，仍会顺手预取前后各两封未缓存邮件（`ReadMode::Neighbor`）。
- **单夹显式离线保存与一次性离线下载**：本地偏好在 `folder_preferences.keep_offline` 中按文件夹保存（仅本机，不做 E2EE 同步）；只有 `origin = 'remote'`、可选且后端支持按需正文（IMAP / EWS / Microsoft Graph）的文件夹可启用，虚拟镜像目录与本地 / POP3 文件夹拒绝或本来即 `authoritative`、无需下载。设置 `sync_paused = 1` 的文件夹不做离线下载：队列显示暂停原因，恢复后台同步后继续。
- 待下载清单不另建任务表，每次扫描都从数据库推导：`keep_offline = 1`（或一次性下载条目）的文件夹覆盖全部 `remote_state = 'present'`、`sync_link_state = 'linked'`、非永久失败且尚未完整固定的邮件（无时间截断）；仅命中全局 `offlineWindow` 的文件夹按 `received_at >= cutoff` 筛选，且任意完整正文（`body_state = 'ready'` 且 `is_partial = 0`）即算完成。重启、断网或崩溃后自动从本机状态续传；队列在无待下载邮件时退出，成功或部分成功的信头同步轮次、确实存下新邮件的历史回填轮次、以及前台把局部正文落盘后都会唤醒对应账号的离线队列；循环内用 `skipped_in_pass` 避免 `Skipped` 条目 150ms 空转。
- 每账号一个串行离线队列，适度节拍并共享 `BodyManager` 的 `BodyFlights` 去重与 `IdleBodySession` 只读会话复用（复用期内通常每个文件夹只 EXAMINE 一次，空闲会话 5 分钟后释放）。离线模式始终请求完整原文（`BODY.PEEK[]`，`is_partial = 1` 的局部缓存同样升级为完整原文）。永远不改变已读、星标等邮件状态。前台打开同一封邮件复用同一 flight（并清除 `interruptible`，保证取消/切换窗口不会打断前台阅读）；打开同账号另一封需要下载的邮件会抢占可中断的离线任务，离线队列随后重试被抢占的邮件。
- 显式 `keep_offline` / 一次性下载落盘后把 `body_retention` 置为 `pinned`（`authoritative` 永不改写；置为 `pinned` 前再次确认文件夹仍在离线队列中，避免并发清除缓存后又被迟到的提交重新固定）。失败沿用 `BodyFailureCode` 分类：`tooLarge` / `corrupt` / `stale` / `parse` 为永久跳过（`render_stored` 内的意外 panic 同样捕获并归类为 `parse`），界面列出原因且不再重试；局部缓存升级失败时保留可读的局部缓存并记录受控的 `messages.offline_failure` 跳过原因。`protocol` 与 `storage` 采用单邮件两轮尝试 + 会话级隔离（避免单封损坏 UID 或被 Windows 安全软件拦截的个别旧邮件饿死同账号其余邮件与其他文件夹），仅在连续 3 封不同邮件连续失败（真实服务端或磁盘/数据库全局故障）或超出隔离上限时暂停整个账号并按退避重试（且不消耗探针邮件的单邮件重试配额）。`network` / `authentication` / `providerPolicy` 暂停整个账号的离线队列并按退避重试（网络恢复自动唤醒 `network` 暂停队列；用户可在标题栏「同步与离线下载」弹窗点击重试调用 `folders_offline_retry`，或手动刷新账号立即跳过退避恢复）。一次性下载即使已结束，只要存在永久或隔离失败就以仅展示（不入队）的状态保留该文件夹的完成情况与失败原因，直到用户再次发起、后续运行成功或清除缓存。
- 关闭 `keep_offline` 或调小 `offlineWindow` 只停止后续下载，不删除已下载内容。`offline_storage_summary` 统计全部远端文件夹中 `body_state = 'ready'` 且 `body_retention IN ('pinned', 'cache')` 的正文（含局部缓存，不含 `authoritative`）。显式清除某文件夹或全部离线缓存时，只选取远端文件夹中确实持有 `message_bodies` 行、`body_state = 'ready'` 或 `offline_failure IS NOT NULL` 的 `'pinned'` / `'cache'` 行（绝不扫描无正文的 `missing` 信头行，也不触碰 `authoritative` 本地 / POP3 行），删除正文与附件索引行、`body_state` 恢复 `missing`，原 `raw_sha256` 记入 `blob_retirements` 由引用计数回收释放空间，并在同一事务内关闭 `keep_offline`；`folders_offline_clear_all` 会先在 `host-rpc` 中把 `mail.offlineWindow` 重置为 `off` 并同步通知前端与核心，同时将已启用的单账号 `offline_window`（`days7`–`all`）重置回 `NULL`（保留用户显式关闭的 `off`），避免清空后立即重新下载。
- 进度通过节流的 `CoreEvent::OfflineDownload`（`mailx://offline-download`）按账号推送各文件夹的 `done / total / failed / bytes / phase / pauseReason / failureReasons / windowOnly` 及本批新缓存的 `cachedEmailIds`。仅因全局 `offlineWindow` 参与的文件夹在 `pending > 0` 时以 `windowOnly = true` 经单次分组 SQL 汇总出现、完成后自动省略，侧栏文件夹树忽略 `windowOnly = true`；主窗口右上角 `SyncTasksButton` 汇总历史信头回填与活跃/暂停的离线下载进度。`folders_offline_status` 返回同一形状快照，`folders_offline_estimate` 依据已同步信头的 `size` 估算下载量与磁盘剩余空间。
- **远端文件夹导出 `.mbox` 与整夹备份到本地文件夹**：`folders_export_mbox`（桌面端经原生保存对话框流式写 `.part` 原子落盘，Web 端准备完成后经 `GET /api/v1/folders/{id}/export` 流式下载）与 `folders_backup_to_local`（按每批 50 封事务复制为 `local_only` + `authoritative` 并复用同一 `raw_sha256`，保留原件）均复用同一 `BodyManager::fetch_full_outcome` 管线补齐缺正文与 `is_partial = 1` 局部缓存（共享 `BodyFlights` 去重与 `IdleBodySession` 复用，始终只读不改已读 / 星标）。`tooLarge` / `corrupt` / `stale` 单封跳过并汇总原因，瞬时/鉴权失败中止并清理未完成的导出临时文件；取消通过 `folders_transfer_cancel` 与 `CoreEvent::FolderTransfer`（`mailx://folder-transfer`）协调。

### 引用折叠（显示时）

阅读文档在 `mailx-body` 协议提供时，依据 `appearance.foldQuotedReplies`（`always` / `conversationOnly` / `never`，默认 `always`）对回复末尾的“被引用的上一封邮件”折叠，点击“显示引用内容 / Show quoted text”展开；可在“设置 → 邮件 → 收信 → 阅读”中切换为始终折叠、仅对话视图折叠（单封视图默认展开）或从不折叠。折叠只发生在**提供文档时**（`core::mail::render::fold_quotes`，当前视图不折叠时如需对齐译文片段或 L1 跳过旧引用则经 `fold_quotes_for_unwrap` → `unwrap_folded_quotes` 在绑定资源前拆除宿主包裹）：缓存中的 `sanitized_html`、全文搜索文本以及回复 / 转发草稿的引用都不含折叠，草稿预览同样不折叠。折叠控件是宿主生成的原生 `<details><summary>`，不需要脚本；标签来自 MailX 自己的本地化文案（跟随界面语言），不取自邮件内容。

识别为尽力而为，按层依次尝试，取首个通过安全检查的候选：已知容器（`.gmail_quote`、`.gmail_extra`、`.yahoo_quoted`、`blockquote[type=cite]`、Outlook 网页/移动端 `#divRplyFwdMsg` / `#ms-outlook-mobile-body-separator-line`、`#isReplyContent`、`.foxmail_quote` / `.alimail_quote` / `.lark-mail-quote` / `.ntes-mailmaster-quote` 等）；“称呼行（含 `.moz-cite-prefix`、`On … wrote:`、`… 写道：`、`… 寫道：`、德 / 法 / 西 / 日语等）+ blockquote 或带左边框的引用 `<div>`”（含纯文本 `>` 转成的引用）；分隔文字与头部块（`-----Original Message-----`、`—— 原始邮件 ——` / `原始郵件`、连续的 发件人 / 发送时间 / 收件人 / 主题 或 From / Sent / To / Subject 行，兼容中文对齐空格如 `时　间：` / `主　题：` 与繁体标签，并向上吸收紧邻的 `<hr>` / 纯横线分隔行 / Outlook 桌面版 border-top 外层）。安全规则：只折叠**末尾**区域（其后允许存在空白与不可见 / `≤ 2px` 追踪像素 `<img>`，不允许真实正文或可见图片）；区域之前必须仍有可见文字或非追踪像素图片；转发邮件（`Forwarded message`、`转发邮件信息`、`已转发的邮件`、装饰线转发横幅、`FW:` 主题等标记，排除正文中普通提及“已转发”等语义）不折叠；区域之外还有其他引用邮件块时（插入式回复）不折叠，而发件人在新回复正文内主动插入的普通富文本 `<blockquote>` 不阻断末尾明确引用容器的折叠；一封邮件至多折叠一处，其中嵌套的旧引用随之折叠。超过 2 MiB 或任何不确定的情况都原样显示。折叠不改变 CSP、IPC 或链接拦截；点击 `<summary>` 不是导航，由浏览器原生展开。修改净化器放行的属性时递增 `SANITIZER_VERSION`（缓存正文下次打开时本地重建）；修改显示时引用折叠识别规则时递增 `translate::SEGMENTER_VERSION`，让受影响的旧译文缓存按需失效。

## 已实现：列表预览

- 列表预览与正文下载是两条独立通道。前端把当前可见行的 id 交给 `emails_request_previews`，核心为每个账号打开一条独立短连接（同 `open_body_session`：账号路由、TLS、认证和接收预算完全一致，代理失败不回退直连），EXAMINE 目录并核对 UIDVALIDITY，每个目录每批至多 50 个 UID 发一条 `UID FETCH <set> (UID BODY.PEEK[HEADER] BODY.PEEK[TEXT]<0.16384>)`。直接拉取完整 `BODY.PEEK[HEADER]`（受单封 `HEADER_LIMIT = 64 KiB` 约束）可避开部分 IMAP 服务端对 `HEADER.FIELDS (...)` 走过滤索引时漏返回 `Content-Transfer-Encoding` 的问题。PEEK 不改变已读标记。
- 其他连接更新已读或星标状态时，服务器可能在预览批次前后或中间单独推送 FLAGS 通知；预览连接跳过这类通知继续接收本批预览，不因此中止整批或丢弃同账号后续队列；仅收到 FLAGS 通知而无预览数据时对应邮件保持 `missing`，不标记为 `failed`。
- 部分范围不可信：QQ 邮箱等服务器会忽略 `<0.16384>` 并返回完整 TEXT（可能省略 `<0>` 起点标记，直接返回 `BODY[TEXT]`）。核心同时接受 `BODY[TEXT]<0>` 与无起点的 `BODY[TEXT]`（非零起点仍按协议错误拒绝），接受不超过单封上限 `PREVIEW_FALLBACK_BYTES`（1 MiB）的 TEXT，在本地截取前 16 KiB 再提取；超过上限的邮件记为 failed，预览保持空白，直到用户打开邮件下载完整正文。
- 按大小分批：响应预算由本批自身计算——每封取 min(存储的 RFC822.SIZE, 1 MiB)（大小未知按 1 MiB）加头部余量，再加少量协议余量。`size` 超过 1 MiB 的邮件单独成批，不与其他邮件同批；其余邮件同批时，各封 min(size, 1 MiB) 之和（未知按 1 MiB）不超过每批字节上限 `PREVIEW_BATCH_BYTES`（4 MiB），放不下的留在队列里顺延到后面的批次；服务器若遵守范围则代价很小，若忽略则只让这一封 failed（单封批次 `TooLarge` 只记该封为 failed）。若多封批次仍 `TooLarge`（存储的大小有误），逐封单独重试，只有超限的那封 failed，其余照常。
- 抓回的原始头部与截断正文拼成临时 MIME 交给 mail-parser：优先第一个 text/plain，否则 text/html 走与完整渲染相同的净化与纯文本转换，再折叠空白并截断到与正文下载一致的 200 个字符。base64 / quoted-printable 在中途截断时由解析器丢弃不完整的尾部；单层或嵌套未结束的 multipart 先剥离尾部截断的半条分隔行，再由 `render::partial_text` 经未闭合边界修复逻辑按由内向外顺序闭合（若后续嵌套段或内嵌邮件截断在头内，仍保留已完整解析的前序正文段）。对单部件文本邮件，若 `Content-Transfer-Encoding` 写成带引号/参数/注释的非规范形式则规范化后再解码，若完全缺失该头部但正文载荷严格符合 Base64 且按声明字符集解码为无控制符的可读文本，亦自动解码生成摘要。对旧版本已落库的 IMAP 未下载正文（`body_state != 'ready'`、`preview_version = 0`）伪 `ready` 原始 Base64 预览（含 UTF-8 与 GB18030），读取列表与拉取队列时按需惰性隐去并触发一次性重抓覆盖（落库后 `preview_version = 1`），不做阻塞启动的全表回填，也不影响 Graph / EWS 或显式 `7bit` 正文。
- 结果：有文字 → `previewState=ready`；解析成功但没有文字（只有样式、空正文）→ `failed`；网络、认证、代理、超时或服务器错误 → 不写库，行保持 `missing`，该账号尚未开始的队列一并放弃，避免对不通的服务器逐批重试。UIDVALIDITY 已变或邮件已不在服务器上的行同样保持 missing，等头部同步处理。
- 每账号一个“想要的”待处理集合，**最新请求取代尚未开始的旧集合**；运行中的批次会完成。写库时再次核对来源、账号 revision、UIDVALIDITY 与 present，且只更新 `body_state != 'ready'` 的行，完整正文的摘要永远不会被部分抓取覆盖；`body_commit` 总是把 `preview_state` 置为 ready。完成后以 `CoreEvent::Previews` 推送 `{ emailId, preview, previewState }`。
- 预览有自己的闸门，不取正文通道的信号量，所以用户打开邮件时的正文下载不会排在预览之后。读取通道分别为头部同步、按需正文与预览；写回与 IDLE 还会使用独立连接，见下节。账号停用、缺少凭证或连接设置变化时不启动或取消预览任务。

<a id="已实现imap-idle自动测试覆盖经-macos-用户部分手测"></a>

## 已实现：IMAP IDLE

目的：收件箱新邮件在数秒内被发现，而不是等下一轮轮询。IDLE 只负责“叫醒”：监视任务检测到变化后唤醒该账号已有的同步工作线程，真正的同步、对账、通知与存储不变；监视任务本身不读写存储。因此 IDLE 不可用、断开或被关闭时，只是延迟回到原来的轮询，不影响正确性。

- 每个账号一个监视任务（`core/src/sync/idle.rs`），与同步工作线程同生命周期：账号停用或删除、凭证、路由、邮箱来源变化、核心关闭时一并停止或重启，关闭时先发 `DONE` 与 `LOGOUT`（最多等几秒，超时则中止）。连接经账号路由建立，代理失败不直连。
- 连接后要求服务器声明 `IDLE`，随后 `EXAMINE INBOX`（只读，与同步一致）并进入 IDLE。只把 `EXISTS`、`EXPUNGE`、`FETCH`、`RECENT`、`VANISHED` 视为变化，`* OK Still here` 等其他推送忽略。IDLE 自己的收发不经 1 MiB 的累计接收预算（该预算只用于按需正文这类一次性连接）。
- 防抖 1.5 秒：窗口自第一次变化起计，不顺延，一阵连发只唤醒同步一次，长突发的延迟也有上限。
- 每 4 分钟（以本机计时，不被服务器保活重置）发 `DONE` 再重新 IDLE，并在底层 TCP 套接字启用系统级 TCP Keepalive（60 秒空闲探测 / 15 秒间隔），赶在路由器与本地代理常见的 5 分钟 NAT 空闲超时前刷新连接状态或快速感知断流。
- 每次成功（重新）连接后额外唤醒同步一次，补上断线期间可能漏掉的邮件。
- 断开或出错：按指数退避重连，沿用写回队列的退避（服务器限制登录时改为等待账号共用的冷却结束）；连接维持不足 1 分钟不重置退避。变化推送超过每分钟 60 次视为异常，断开并退避。
- 服务商拒绝（`ProviderPolicy`）、密码认证失败、OAuth 授权失效（`SignInRequired`）或凭证缺失：本次运行内停用该账号的 IDLE，不再重连，靠轮询兜底（OAuth 服务端临时拒绝 `OAuthRejected` 先按退避有界重试，超过上限才停用）。服务器不声明 `IDLE`：状态为 `Unsupported`，不重试。账号配置重启后重新尝试。
- 健康状态 `Starting` / `Live` / `Reconnecting` / `Unsupported` / `Disabled` 存在核心内存里，不对外暴露、不持久化。仅 `Live` 时前台轮询间隔由 20 秒拉长到 3 分钟（其他文件夹仍靠轮询）；后台 3–10 分钟不变；非 `Live` 时间隔与此前完全一致。状态变化会叫醒同步线程重算等待，`Live` 掉线后不会留在 3 分钟的等待里。
- 睡眠检测：核心里一个 30 秒的定时器比较墙钟与单调时钟的增量，墙钟多走超过约 60 秒视为机器睡过：立即让所有推送监视任务（IMAP IDLE 与 EWS Streaming Notifications）重连，并唤醒所有非手动模式的同步线程。单调时钟在睡眠期间是否停走因平台而异（macOS / Linux 按预期；Windows 未验证），检测不到时仍靠服务器断线或 TCP 超时后的普通重连。
- Exchange EWS 账号同样纳入 `SyncManager` 的推送监视生命周期（`core/src/sync/ews_push.rs`），通过 `Subscribe` + `GetStreamingEvents` 长流提供收件箱实时推送，并在不支持或受限时自动退回定时轮询，细则见[自建 Exchange（EWS）](exchange-ews.md#流式推送streaming-notifications)。

已知限制：

- 只监视 INBOX；其他文件夹仍靠轮询（前台 3 分钟）。
- 正文连接不是常驻连接。按需正文每账号最多保留一条空闲会话，最近一次下载或预热后 5 分钟内保活，之后关闭；与其他任务同时运行时，每账号仍可能同时使用头部同步、正文、预览、写回和 IDLE 五条连接，其中头部同步的连接在两轮之间也可能保持登录。QQ、163、139 等服务商的并发连接上限未验证，可能触发拒绝；能识别为连接数过多的拒绝会让头部同步的连接让出名额，IDLE 按退避重连。
- 代理或网关可能静默切断空闲 TCP，此时要等 10 分钟的重新 IDLE 或系统层面的超时才发现；睡眠检测与手动刷新能缓解。
- 没有用户可见的开关，也没有界面上的 IDLE 状态。
- 新邮件到达、睡眠唤醒、代理、切网及服务商连接限制的证据见[验证指引](../development/validation.md)。

<a id="pop3-serial-sync"></a>

## 已实现：POP3 收信（单会话串行）

POP3 是独立后端：`MailBackend::Pop3` 的账号由 `Pop3Manager` 启动自己的 worker（`core/src/sync/pop3.rs`），`SyncManager` 从不接管它，因此不会有 IMAP 命令、IDLE 监视或按需正文连接打到 POP3 端点，也不会为该账号建立同步游标。一个账号同时只有一个 worker 和一条会话；每轮结束（无论成败）都关闭连接，不在等待期间占着邮箱。

- **一轮做什么。** 先在不联网时执行该账号到期的本地删除（`execute_local_deletions`，5 秒撤销窗口到期即落库），服务器连不上时本机删除照常生效；再按账号路由与已受信凭证建立连接（TLS 规则见[网络与安全](network-security.md)），读问候、在需要时用 `CAPA` / `STLS` 升级到 TLS、用 `USER` / `PASS` 登录，再读一次 `CAPA` 记录服务器对 `UIDL` / `TOP` 的支持；`STAT` 为 0 且账本为空时按空邮箱收尾；否则 `LIST` 取尺寸，先尝试 `UIDL` 取身份（只有服务器已确认不支持时才跳过），取不到就改用 `TOP <n> 0` 的信头加 `LIST` 尺寸计算指纹；接着与账本对账、逐封抓取新邮件、按策略发 `DELE`、`QUIT`，最后推送新邮件通知并结算一次性首次同步。
- **节奏。** POP3 账号同样遵循全局 `mail.syncInterval` 与单账号 `Account.syncInterval` 覆盖，由于每轮均需重新登录并列出整箱，周期最短保底 60 秒（`seconds30` 按 60 秒执行）；设为 `manual` 时关闭自动定时轮询，仅响应手动刷新、发信/设置变更与到期本地删除。回到前台时对非手动账号按 3 秒最小间隔唤醒，网络恢复在线时即时唤醒非手动账号；有本地删除等待到期时，等待时间缩到撤销窗口结束，不拖到下一个整轮。
- **失败与退避。** 网络、代理、超时、TLS 与证书、协议和服务器拒绝按 1 秒起翻倍、上限 5 分钟退避，成功一轮后计数清零。会话中途失效直接丢弃本次连接，下一轮重新登录并从账本继续。认证被拒、凭证缺失、账号已不是 POP3、或收件箱容器不存在时停止该账号的 worker，直到账号被修改、重建或重新启动；账号被删除或更换后端后不会被迟到的唤醒重新拉起。
- **与 IMAP 的分派边界。** 应用启动、创建账号、修改连接、删除账号四个入口统一按后端启动 / 停止 worker：POP3 启动串行 worker 并停掉 IMAP/EWS worker，其他后端相反。只有 `can_send()` 为真的账号（IMAP、EWS，或配置了 SMTP 的 POP3）才启动发件箱；发件被接受后交给 IMAP 同步管理器的唤醒对 POP3 账号不生效（该账号没有 IMAP worker），因此不会为对账服务器已发送文件夹多开一条连接。
- **正文与所有权。** 每封邮件都用 `RETR` 整封下载，经与 IMAP 相同的渲染与安全检查后写入 `BlobStore`，`sync_link_state = linked`、`body_retention = authoritative`；这是本机唯一副本，不会在按需正文队列里再下载，也不会因为服务器上的副本被删除而失效。超过 100 MiB 的邮件只取 `TOP` 信头：列表里可见、`body_state = failed`（`tooLarge`）、`offline_state = bodyUnavailable`，不写正文也不进入删除队列；服务器不支持 `TOP` 时只记录账本，不建立无正文的邮件行。单封 `RETR` 被服务器拒绝时留待下一轮，不阻塞整箱；取信失败且不可重试时记为 `body_skipped`、不建立本地行，下载成功但本机渲染失败时保留信头与失败原因，两种情况都不会每轮重拉。
- **失败停止的边界。** 认证被拒、凭证缺失、凭证不再受信、账号已不是 POP3、或收件箱容器不存在时停止该账号的 worker；账号被修改、手动刷新或重新启动都会重新拉起它，账号被删除或更换后端后不会被迟到的唤醒重新拉起。
- **身份与去重。** `pop3_uidl_state` 每行代表服务器上的一个身份，不按本地邮件计数。服务器明确不支持 `UIDL` 时改用确定性指纹 `seqfp:<sha256(规范化 Message-ID | Date | From | Subject | size)>`，不把会话内序号写进唯一键；指纹模式下跳过的邮件不会被再次询问。服务器成批重编号且新身份数与消失数相同时，先按 `(Message-ID, size)` 一对一合并并改写身份，保留首次见到的时间与删服计时，避免整箱重下。同一身份被两封邮件同时声明时不发 `DELE`，因为无法确定会删到哪一封。服务器已不再列出、又非本设备删除的记录标为 `gone`，本地副本置为 `detached`；墓碑 90 天后清理。
- **删除服务器副本。** 默认 `keepForever`，从不发送 `DELE`。`deleteAfterFetch` 只删除已完整落盘的邮件；`deleteAfterDays` 按**该邮件首次完整拉取的时间**（`fetched_at`，不是邮件头 `Date`）加当前设置的天数计算，改天数不需要第二个时钟。用户开启「在本机删除时也删除服务器副本」后，本地删除会先写 `deleted_locally_at`，并可把该身份推进到 `delete_pending`。`DELE` 只是请求（RFC 1939 在 `QUIT` 时生效）：本轮只记 `delete_issued`，下一轮 `UIDL` 列表确认其已消失才迁入 `deleted` 并把本地邮件置为 `detached`；列表里仍然存在则视为回滚，退回 `delete_pending`。
- **无 UIDL 的保守确认。** 服务器不支持 `UIDL` 时，删服策略照常生效：`deleteAfterFetch` 在当轮抓取后于同一会话发 `DELE`；`deleteAfterDays` 每轮用 `TOP` 重算指纹并在账本里匹配到同一封后，在那一轮发 `DELE`（只用本轮序号，不记忆旧序号），下一轮同样按指纹确认是否已消失。但**本地删除联动不执行**：没有稳定编号时，无法保证跨轮把「本机删掉的这封」对应到服务器上的同一封，把本地删除推进为删服可能删错邮件，因此这项工作线程只在 `supports_uidl = 1` 时推进。账本照常记录 `deleted_locally_at`，所以 `keepForever` 下也不会重复拉回收件箱。`keepForever` 与联动删信互相矛盾，保存时直接拒绝（字段 `pop3.deleteOnServerWhenDeletedLocally`），工作线程遇到旧数据里同时存在的组合也一律不删服务器副本。
- **一次性首次同步。** 老邮箱的首轮全量拉取可能带来大量未读，默认保留原样。「首次同步把历史邮件标为已读」默认关闭；打开后，这个账号第一轮完整同步结束时把当时已在收件箱的邮件标为已读，只执行一次，之后的邮件保持服务器给的状态。关闭时首轮同样记为已完成（空邮箱也记），因此之后再打开不会追溯处理；首轮因为该选项被标已读的邮件不会同时作为新邮件通知弹出。完成时刻存于 `pop3_connections.initial_sync_completed_at`，保存设置不会改写它，只有切换收件服务器（新的邮箱来源）才清空。
- **能力边界。** POP3 没有服务器文件夹、标记写回和服务器移动：已读与星标只改本机，文件夹只有预置的远端收件箱与本地「已发送」「已删除」；「移动到…」只能移入本机文件夹，立即完成且没有撤销窗口；已发送副本走本机 `local-sent:` 记录；没有发送服务器时账号只收信，不启动发件箱、不出现在发信地址列表。没有按需正文、部分抓取与历史回填，一轮即一个快照。同步轮次内绝不建立第二条 POP3 连接；界面上的连接验证是另一次独立会话。真实服务商的 `UIDL` / `TOP` / `STLS` 支持与删除后的表现尚未手测，见[验证指引](../development/validation.md#pop3-validation)。

## 1. 账号生命周期

账号服务提供创建、查看、修改、移除及独立连接验证。IMAP 与 SMTP 可使用不同主机、用户名与凭证；保存成功不代表连接成功，配置状态仍为 `connectionStatus=unverified`，连接验证结果单独返回。实际配置模型、邮箱来源世代、端点信任及移除契约见[账号配置](account-configuration.md)。

当前用独立的 `AccountSyncState` 表达后台收件同步状态；连接验证分别报告 IMAP 与 SMTP 结果，发送队列另有每次尝试的状态。网络不通与授权被撤销分别处理；一个连接失败不禁止读取本地缓存。保存前与已保存账号的连接测试均已实现，不发送测试邮件。

停用应阻止新任务、关闭连接并按操作类型收尾；删除需显式处理缓存、授权与在途任务，不删除服务端邮件。不能把“停止调度”理解为丢弃已轮换的凭证或已经发生的 SMTP 结果。
统一的 `canRead`、`canSend`、`canSetSeen`、`canSetFlagged`、`supportsIdle` 能力模型仍为后续候选；当前各协议任务依据服务器声明和实际响应处理能力。预设只是建议配置，不能替代实际探测。

## 2. 连接与任务预算

当前账号之间并发，暂不设全局账号并发上限。每账号头部同步使用一条 IMAP 会话，目录与批次串行，并在相邻轮次与历史回填之间复用；正文下载的账号内并发预算保持为 1，并复用最多一条短时空闲会话；列表预览、写回与 IDLE 各有独立通道，因此并行任务仍可能同时使用五条 IMAP 连接。显式连接验证还会建立临时连接。一个账号失败不阻塞其他账号；服务商连接限制仍需实测。

普通 IMAP 命令为 30 秒超时，按需正文使用随大小调整的预算，IDLE 单独维护重连与保活周期。认证、凭证信任与明确服务商策略拒绝会停止相应自动重试；网络故障按各任务的退避规则处理，服务器限制登录时各任务共用一份账号级冷却。SMTP 的会话、串行发送、重试和不确定结果规则见[写信与发送设计](sending.md)，不套用只读任务的重试策略。

## 3. 首次同步与增量同步

当前同步窗口在首次建立游标或 UIDVALIDITY 变化时确定：`window_start` 为当日 UTC 日期减 30 天，之后沿用该起点，**不是每天滚动的最近 30 天**。IMAP `SEARCH SINCE` 使用服务器日期语义，时区边界可能相差一天。

1. 按账号路由登录，必要时刷新文件夹目录；选择全部可选文件夹，收件箱优先，其余稳定遍历。优先用 `STATUS` 更新总数和未读数，再用 `EXAMINE` 获取 UIDVALIDITY；STATUS 完整成功但数据不可用时，改用 `EXAMINE` + `UID SEARCH UNSEEN` 取得计数并复用已打开的目录。RFC 3501 要求 UIDVALIDITY 非零，但个别服务器返回 `0` 或完全不返回（例如新浪的分类文件夹在 STATUS 中报 `0`，EXAMINE 中省略）。与 Thunderbird 一致，两种情况都按代际 `0` 处理：保持不变时正常增量同步，之后变为其他值时与任何 UIDVALIDITY 变化一样重建该目录缓存。服务器若在代际不变时重新编号，客户端无法察觉，这是与其他客户端相同的取舍；兼容路径缺少 EXISTS 或完整未读搜索结果时不覆盖计数。
2. 没有游标或 UIDVALIDITY 改变时，在短事务内将旧代际的 `present` 邮件标记为 `stale`，重建游标，设置固定窗口起点、`highest_uid=0`、`backfill_done=0`。旧代际不再对查询可见。
3. 每轮重新执行完整 `UID SEARCH SINCE <window_start>`，对所有匹配 UID 排序，选取最大的 1,000 个。超过上限时设置 `window_capped=1`；此上限是每轮选择范围，不是本地总记录上限。非空目录同时执行 `UID SEARCH FLAGGED`（服务器拒绝时静默降级），将常规窗口之外的星标邮件按 UID 倒序额外纳入最多 500 封一并抓取，使 30 天前已有的星标邮件也能进入本地星标视图。对收件箱、归档与自定义目录（不含已发送、草稿、垃圾邮件、回收站），当 `STATUS` 报告未读数大于 0（或上述兼容路径已取得未读搜索结果）时，还执行 `UID SEARCH UNSEEN`（服务器拒绝时静默降级并保留 `STATUS` 计数），将当轮常规选择范围之外的未读邮件按 UID 倒序额外纳入最多 500 封一并抓取；若同一 `EXAMINE` 代际下完整的 `UID SEARCH UNSEEN` 匹配数与 `STATUS` 未读数不同（例如服务端摘要计数陈旧或服务端限制了 IMAP 可见时间范围），以搜索结果修正本地文件夹 `unread_count`。如果搜索匹配数超过 EXAMINE 报告的目录总数，保留 STATUS 未读数。先分批复查候选 UID 是否存在，再应用 500 封上限。已缓存的历史未读仍复查 FLAGS。
4. 只抓取选定集合中尚无当前 `present` 记录的 UID，按新到旧每批最多 200 封。每批邮件与按已落库或确认远端已消失的连续区间单调推进的 `highest_uid` 在同一事务提交（低位批次尚未解决时不会跨缺口提前抬高水位，已提交批次的新邮件即时进入本轮到达集合），重复写入保留本地 ID。抓取命令成功但缺少邮件头时，在已选目录定向复查缺失的 UID，复查期间收到不同 UIDVALIDITY 时本轮保持未完成。复查成功且无匹配时继续下一批。仍存在的 UID 缺少邮件头，或复查失败时，保留已提交的批次并等待下一轮。选定集合中仍存在的邮件头全部取得，且删除与 flags 对账成功后，才标记 `backfill_done=1`。取消、断线或写库失败保留已提交批次，下一轮按实际缓存继续，最大 UID 不代表其之前都已缓存。
5. 只有完整 SEARCH 成功后，才把当前代际中 `received_at >= window_start`、却不在**完整搜索结果**中的本地 `present` UID 标记为 `deleted`。不得拿截取后的 1,000 个 UID 判断删除；窗口外缓存（包括取消星标后的旧星标邮件、已读后的旧未读邮件）不因不在常规窗口搜索结果中被标为删除。
6. 对选定集合中已有的 UID，以及本地当前已加星标或（在拉取历史未读的目录中按 UID 倒序最多 500 封）仍为未读的窗口外缓存 UID 重新读取 FLAGS，每条命令最多 500 个 UID，更新已读、星标和原始 flags，使窗口外旧星标在服务端取消、或窗口外旧未读邮件在服务端已读 / 删除后也能收敛。该读取保持只读。命令成功却漏回部分 UID 的有效 FLAGS 时，在同一目录重新搜索这些 UID。只对完整搜索确认已消失的 UID 执行删除对账，对仍存在的 UID 分成较小批次作有上限的重试。仍拿不到 FLAGS 时保留对应缓存，继续同步其他邮件，本轮该目录仍标为未完成。已缓存但后来退出最新 1,000 个集合的普通已读非星标邮件仍保留，头部总量可超过 1,000，不再参与本轮 flags 刷新。
7. 邮件批次、flags、删除与既有游标推进事务核对账号当前 `mailboxSourceId`、文件夹归属与 UIDVALIDITY，任一不匹配就拒绝写入迟到结果。文件夹计数只核对来源与归属，代际初始化事务负责建立或切换 UIDVALIDITY。每目录提交后发布数据版本，整轮全部成功才更新账号成功时间；部分失败保留目录失败信息。worker generation 和账号 revision 在阻塞任务实际取得存储锁后再次校验，已取消任务不能靠排队中的写操作恢复旧结果。

UID 只在文件夹及其 `UIDVALIDITY` 世代内有效，不能拿序号或邮件头 `Message-ID` 当唯一远端主键。[RFC 9051](https://www.rfc-editor.org/rfc/rfc9051.html)。MailX 使用 `(accountId, mailboxSourceId, folderId, uidValidity, uid)` 表达远端位置，本地 `emailId` 是独立 UUID；更换接收来源后建立新来源，即使远端使用相同文件夹名和 UID，也不复用旧映射。

服务端 UID 不连续是正常情况；搜索得到明确的 UID 集合后再抓取，不用 `UIDNEXT - 1000` 推算数量，也不将 UIDNEXT 当作本地已提交进度。IDLE 已用于唤醒收件同步，CONDSTORE / QRESYNC 仍可在后续优化完整搜索和 flags 获取成本。

<a id="已实现删除邮件自动测试覆盖经-macos-用户手测"></a>

## 已实现：删除邮件

- 用户删除后，核心在 `message_deletions` 写一行，邮件立即从所有列表、计数、搜索和详情中隐藏（`VISIBLE_MESSAGES` 过滤），不改 `remote_state`，因此撤销窗口内的头部同步不会让它重新出现。行在 `DELETE_UNDO_WINDOW`（5 秒）后到期；未开始前可整批撤销，邮件原样恢复。
- 语义：不在“已删除”中且账号有可选的 Trash 角色文件夹 → 移到 Trash；已在 Trash 中，或账号没有 Trash → 永久删除，核心要求调用方声明用户已确认（否则 `confirmationRequired`），永久删除同样有撤销窗口。
- 执行由每账号的写回任务承担：先推送已读 / 星标，再领取到期删除（领取后撤销返回 `alreadyDeleting`）。有尚未到期的删除时，写回任务按最早到期时间定时唤醒；应用退出时未执行的删除保留，重启后照常执行。
- 服务器命令按来源文件夹与目标分组，每组再按 UID 分块（与 `UID STORE` 相同，每块最多 100 个 UID 且 UID 集合不超过约 800 字节），每块单独确认：有 `MOVE` 用 `UID MOVE`；否则在 `UIDPLUS` 下用 `UID COPY` + `UID STORE +FLAGS.SILENT (\Deleted)` + `UID EXPUNGE`；永久删除为 `\Deleted` + `UID EXPUNGE`。**从不发送普通 `EXPUNGE`**，它会连带删掉其他客户端标了 `\Deleted` 的邮件；能力不足时不碰服务器，邮件恢复显示并提示。
- 移到 Trash 的 `UID COPY` 每封邮件**最多发送一次**，进度记在 `message_deletions.trash_copy`：发送前以 `synchronous=FULL` 记为“已发出”，服务器确认后记为“已落地”。已落地的行重试时只补发 `\Deleted` + `UID EXPUNGE`；已发出却没收到答复的行（超时、断线、退出或断电）可能已经在 Trash 里，下次写回时不打开文件夹、直接恢复显示并记入诊断日志，不再复制；服务器明确拒绝的 `COPY` 不改动 Trash（RFC 3501 6.4.7），记回“未发出”，可以再试。这样不会因重试在 Trash 中堆积重复副本。
- `SELECT` 后核对 UIDVALIDITY，不一致则不执行、恢复显示；Trash 文件夹消失、账号换了来源世代同样恢复。服务器拒绝按次计数，`MAX_DELETION_ATTEMPTS`（5）次后恢复显示；命令已发出后连接中断（超时、断线）同样计一次，达到上限的行在下次领取时恢复显示。连不上服务器、认证失败等命令尚未发出的失败不计次，邮件保持隐藏直到下次能连上。恢复的数量随 `CoreEvent::Deletions` 的 `givenBack` 推送，前端提示用户。
- IMAP 删除写回在诊断日志中记录 `imap_deletion_failure`（失败的命令：`select` / `uid_move` / `uid_copy` / `uid_store` / `uid_expunge`，结果类别如 `rejected` / `timeout` / `transport`，该命令携带的邮件数，其中重试最多一封的第几次尝试，以及服务器是否声明 `MOVE` / `UIDPLUS`）和 `imap_deletion_given_back`（未请求服务器就恢复显示的原因：能力不足、UIDVALIDITY 变化、此前复制未获答复，以及数量）。账号与轮次只用进程内不透明别名，不记录文件夹名、UID 或服务器原文。
- 成功后源记录变为 `deleted` 墓碑并移出搜索索引，丢弃该邮件仍在排队的标记变更，并唤醒该账号的头部同步刷新 Trash 和计数。移到 Trash 的邮件在 Trash 中是新的本地记录（正文缓存不随之迁移）；不在 Trash 同步窗口内的旧邮件不会出现在 MailX 的 Trash 中。尚未使用 `COPYUID` 保留本地身份。
- 已知竞态：若某轮头部同步在 MOVE 之前取得 UID 列表、在本地记为墓碑之后才写库，该邮件可能短暂重新出现，下一轮对账会再次移除。
- 撤销窗口内被隐藏的未读邮件不计入未读数，期间服务器计数不覆盖本地值。
- 移动到同一账号的其他文件夹见[移动邮件到文件夹](mail-move.md)；服务器归档与“标记为垃圾邮件”尚未实现。本机归档见下节，MCP 已支持批量标记与本机归档。

<a id="已实现本地归档仅本机自动测试覆盖经-macos-用户手测"></a>

## 已实现：本地归档（仅本机）

- 归档不碰服务器：不发 IMAP 命令，不写回；邮件仍在 INBOX。状态存于 `message_archives`（账号、`mailbox_source_id`、归档键、时间），列表与计数在读取时按此过滤。
- 归档键为 `Message-ID` 头（`m:` 前缀），因此 UIDVALIDITY 重置导致邮件行重建、本地 id 改变后仍是已归档；没有 `Message-ID` 的邮件用本地 id（`i:` 前缀），重置后会回到收件箱。记录带邮箱来源，账号指向新来源时旧记录不再生效。新到达的邮件只有在其 `Message-ID` 曾被归档时才显示为已归档，新邮件通知不受影响。
- 只有收件箱角色文件夹的邮件算已归档：邮件被其他客户端移出收件箱后不再属于任何收件箱视图；之后带同一 `Message-ID` 回到收件箱会显示为已归档。共用一个 `Message-ID` 的两封收件箱邮件一起视为已归档。
- 收件箱未读数 = 服务器 `STATUS` 未读数 − 本机已归档的未读邮件（不低于 0），在读取文件夹时计算，库中仍存服务器原值，同步更新不受影响；“已归档”视图的未读数由本地计算。
- 删除已归档邮件走原删除流程；邮件成为 `deleted` 墓碑后不在任何视图出现。
- 已知限制：其他设备和网页版仍在收件箱显示该邮件；服务器侧未读数在其他设备读过后与本机扣减可能短暂不一致；界面尚无多选批量归档（MCP 已支持批量归档），也不支持“同时移到服务器归档文件夹”。

## 已实现：可调历史同步范围与后台增量回填

- 热同步（最近 30 天邮件，外加有界的窗口外星标与未读邮件）始终优先保持与服务器对账。Microsoft Graph 与 Exchange EWS 在热同步中也与 IMAP 对齐：对收件箱、归档与自定义目录在 `unread > 0` 时通过有界过滤查询（最多 500 封）补拉窗口外未读邮件，并在查询未达上限时以实测邮件数校准服务器虚高或含非邮件条目的 `unreadItemCount` / `UnreadCount`；对收件箱、归档、已发送与自定义目录额外补拉最多 500 封窗口外星标邮件（跳过垃圾邮件、废纸篓与草稿），并收敛本地已缓存的窗口外已读 / 取消星标状态。为避免轮询刷爆配额，每个目录在同步 Worker 内存中保留上次对账的 `(server_unread, server_total, effective_unseen)` 快照，计数未变、无 delta 变更且距上次完整对账不足 10 分钟（`FULL_RECONCILE_INTERVAL`）时直接复用校准计数、零额外过滤请求；窗口外补拉条目不触发新邮件通知与收信规则，目录存在待写回未读变更时不缓存预写回快照。在此之外，应用通过全局设置 `mail.syncWindow`（`days30`、`days90`、`year1`、`all`，默认 `days30`）与账号级可选覆盖 `Account.syncWindow`（`null` 表示跟随全局默认；调整走 `update_account_profile`，不重建连接、不重传凭证）控制历史覆盖深度。
- 调大同步范围时，为该账号可选择的非 `junk` / `trash` 文件夹安排后台历史回填；调小范围时保留本机已同步的旧邮件与全文索引，仅停止继续向更早回填及自动对账。
- 历史回填复用账号现有同步 Worker 在热同步轮次间隙分片执行（单次预算切片、每批 200 封），直接使用该轮的 IMAP 连接，收到 IDLE 或手动同步唤醒时立即让路；不开启额外并发连接，不触发新邮件通知，也不置亮侧边栏账号的旋转同步动画。
- IMAP 使用 `EXAMINE` 与 1 天边界重叠的 `UID SEARCH [SINCE <target>] BEFORE <window_start+1d>`（始终搜索至热同步窗口边界并在内存中剔除已缓存 UID）；当此前已完成目标范围回填的目录在常规同步中发现服务端 `EXISTS` 明显大于本机已缓存数且包含窗口外新增邮件（例如在网易 163/126、QQ 邮箱网页端事后将“仅收取最近 30 天”放开为“收取全部邮件”而 `UIDVALIDITY` 不变），自动重置该目录的 `history_covered_since` 并按 `(uid_validity, 远端与本机差额)` 内存水位最多触发一次有界补洞回填（稳态零额外查询，且不覆盖用户主动暂停或取消的回填任务）。Exchange（EWS）使用 `FindItem` 日期范围筛选、`TotalItemsInView` 总数估计与持久化的 `history_cursor_before` 降序游标推进（同时间戳继续翻页，直到该范围拉取完成并写入 `history_covered_since`）。
- 若某一轮头部同步确认的 `history_covered_since` 尚未到达 `'all'`，单账号文件夹列表底部展示最早覆盖日期并支持触发单文件夹再往前加载 90 天（`sync_load_older_folder`，支持 `junk` / `trash` 按需触发）或跳转到账号同步设置；多账号聚合视图底部支持跳转到全局同步范围设置。
- 标题栏右侧仅在存在活跃、已暂停或失败的历史同步任务时显示“同步任务”图标按钮；纯运行中任务延迟 1.5 秒出现、完成后隐藏，使用静止图标配合细进度环，可在弹出面板内按账号暂停、继续、重试或取消（取消同样保留已下载的本地邮件）。

<a id="4-本地变更与恢复写操作为后续设计"></a>

## 4. 本地变更与恢复

当前已实现已读、星标、删除与移动到同账号文件夹的写回，以及仅本机的归档。标记意图存于 `flag_changes`，删除意图与撤销期限存于 `message_deletions`，移动意图存于 `message_moves`（见[移动邮件到文件夹](mail-move.md)），归档存于 `message_archives`。写回前核对账号来源、文件夹与 UIDVALIDITY，服务端 flags 与待写本地意图分开处理。

- 同一邮件的同类待写操作可合并，按账号串行应用；成功后重新读取服务端状态。
- 当前按待写意图应用已读 / 星标，后续同步对账服务端状态；CONDSTORE 条件写尚未实现，不宣称具备跨设备强一致性。
- 远端已删除或 UID 世代变化时失败并提示，不按主题或 `Message-ID` 猜测重放。
- SQLite 写入失败不推进同步游标；磁盘满时停止新增缓存、保留草稿并报告可恢复错误。
- 进程重启恢复未完成的只读同步；发送与写操作按各自状态处理，不把所有任务一律重跑。
- 配置变化后，读取批次与游标仅向匹配来源世代提交；OAuth 刷新按 grant/凭证版本接管，SMTP 结果始终关联原发送尝试。删除准入规则应阻止旧任务复活账号。

## 5. 本地草稿与可靠发送

状态：已有实现。富文本草稿、独立写信窗口、两步发送按钮、附件与内嵌图片、SMTP 会话阶段、重试、撤销发送与已发送副本的细节见[写信与发送设计](sending.md)；本节保留可靠性总纲。真实服务商与平台证据单独记录，不由实现推定全部通过。

草稿以本地为唯一事实来源，含 `accountId`、正文、收件人、附件引用和单调递增 `revision`；IMAP 账号的草稿另由后台任务单向镜像到服务器草稿箱（见[写信与发送设计](sending.md#7-草稿)）。回复 / 全部回复依据原邮件 Reply-To、From 和收件人集合构建，排除当前身份，界面始终展示完整 To / Cc / Bcc。构造邮件时拒绝地址和主题中的头部注入。

写信窗口本身完整展示所用账号、全部收件人、正文与附件，不另弹确认框；发送按钮需两次点击确认，但这只防误触，不是安全边界。MCP / Agent 可凭宿主授予的发送权限直接发信，无需逐封 UI 确认。核心验证当前 revision、账号能力和调用主体授权，固化 MIME 快照与附件摘要，再以 `clientMutationId` 创建唯一队列项。草稿排队后不可原地修改；编辑应先取消队列或另建草稿。

```text
draft → queued → sending → accepted
          │         ├── failed（明确失败）
          │         └── unknown（可能已被服务器接受）
          └── canceled
```

| 状态 | 含义 | 后续行为 |
| --- | --- | --- |
| queued | 用户已确认，等待网络、队列或撤销等待期 | 可取消；按该快照发送；消息内容发出前的临时错误回到此状态并按退避自动重试 |
| sending | 已进入一次 SMTP 尝试 | 禁止并发重复提交；中途取消不保证撤回 |
| accepted | 收到 SMTP 提交成功响应 | 显示“服务器已接受”，不等同收件人已收到 |
| failed | 明确未被接受 / 明确拒绝，或自动重试耗尽 | 标记错误；用户处理后创建新的发送尝试 |
| unknown | DATA 提交后断线，或重启时无法证明是否已接受 | 不自动重发；引导检查已发送后再确认 |
| canceled | 在提交前取消 | 永不发送该队列项 |

应用幂等只能防止自身重复入队，无法使 SMTP 具备跨网络故障的 exactly-once 保证。SMTP 规范对最终响应和超时重试有明确语义，因此本设计保守保留 `unknown`。[RFC 5321](https://www.rfc-editor.org/rfc/rfc5321.html)。

同一 `clientMutationId` 和相同快照返回同一队列结果；键复用但内容不同报 `IDEMPOTENCY_CONFLICT`。新一次人工确认重试使用新键，历史结果不可覆盖。重启后遗留 `sending` 按 `unknown` 处理，除非持久化阶段能证明尚未提交消息内容：写出消息内容前先持久化“正文已开始”标记，没有该标记的 `sending` 回到 `queued`。

任一收件人在 RCPT 阶段被拒绝时，在 DATA 前中止整次发送并报告拒绝名单，不静默只发给部分人。发送被接受后，MailX 本地保留已发送副本；服务器已发送文件夹出现匹配身份时只显示服务器那一份。匹配优先使用原生 `Message-ID`，服务商改写时由[兼容层](provider-compatibility.md)校验原始标识；已有缓存可分批补抓头部，发送结果和服务器副本按任意顺序入库都能对账。需由 MailX 写入服务器副本时，使用独立的持久化任务；重试前查询入队时确定的目标，见[发送设计第 9.10 节](sending.md#910-由-mailx-写入的服务器副本)。副本未匹配、归档失败或不确定均不能触发再次 SMTP 发送。

## 6. 邮件聚合与线程

统一收件箱是各账号 INBOX 已缓存邮件的查询视图，按 `(receivedAt, emailId)` 降序游标分页。当前不做跨文件夹去重；Gmail 标签映射成多个文件夹时，同一内容可能有多个位置，UI 应保留账号和文件夹来源。

会话聚合已有数据层实现（见第 1 节末尾的归并规则）：账号内按 `References` / `In-Reply-To`（含引用同一未缓存根邮件的兄弟邮件）关联；主题兜底只用于双向往来，不能仅凭同主题合并；缺失或无法判断时保持独立，也不跨账号合并正文供 AI 使用。`getConversation` 把同一 `Message-ID` 的多份副本只列一次。线程摘要始终标明实际纳入的邮件集合。

## 7. 完成证据

当前全目录头部同步还需验证目录级拒绝、断线恢复公平性、完整 LIST、Noselect、改名 / 删除和同 UID 跨目录独立；原头部行为继续验证：重复批次不增加远端位置记录、UIDVALIDITY 切换、来源隔离、固定窗口、稳定分页、flags / 删除对账、SEARCH / FETCH 中断、中文多字符集解码及只读命令。前端自动测试与本轮待补证据见[验证指引](../development/validation.md#收件箱邮件头同步的检查与证据)，真实服务商、三平台 CI 结果不能由代码存在推定。

后续完整收发还必须覆盖：重复同步不增加同一远端位置记录、UIDVALIDITY 变化、远端删除对账中断、中文 MIME、附件取消、离线 flags、SMTP 部分拒绝、DATA 后断线、提交后进程崩溃和 Sent 归档失败。完整矩阵见[验证指引](../development/validation.md)。
