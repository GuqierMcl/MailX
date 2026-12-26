# 邮箱服务商预设候选

LINUX DO 邮箱、新浪免费邮箱、中国电信 189 邮箱（个人）、飞书邮箱（中国版）、Lark 邮箱（国际版）、阿里云邮箱、阿里企业邮箱、Yahoo 邮箱（国际版）和 Yandex 邮箱已有独立添加入口，适用的账号范围见下表。预设存在不代表真实收发已经通过验收。其余服务商仍为候选，Fastmail 暂缓。

## 已采用的预设

| 服务商与首轮范围 | IMAP / SMTP（均为隐式 TLS） | 为什么先选、用户需要做什么 |
| --- | --- | --- |
| LINUX DO 邮箱：`@linux.do` | `mail.linux.do:993` / `mail.linux.do:465` | 服务端（Dovecot / Mailu）当前仅提供 `AUTH=PLAIN` / `AUTH=LOGIN`，不提供 IMAP/SMTP XOAUTH2 或邮件 OAuth scope，故采用密码类预设。使用完整 `@linux.do` 地址和邮箱密码（开启两步验证时用应用专用密码，非论坛主站密码）；如网络受限可在高级设置将 SMTP 改为 `587` STARTTLS。[Webmail](https://webmail.linux.do/) |
| 新浪免费邮箱：`@sina.com`、`@sina.cn` | `.com`：`imap.sina.com:993` / `smtp.sina.com:465`；`.cn`：`imap.sina.cn:993` / `smtp.sina.cn:465` | 复用现有授权码流程即可覆盖两个国内个人邮箱域。网页端要同时开启 IMAP4/SMTP、生成客户端授权码；仅生成授权码不够。两个域分别指定、分别验证，不能混用端点，VIP 不在此轮。[服务器表](https://help.sina.com.cn/comquestiondetail/view/158/) · [授权码说明](https://help.sina.com.cn/comquestiondetail/view/1566/) |
| 中国电信 189 个人邮箱：`@189.cn` | `imap.189.cn:993` / `smtp.189.cn:465` | 沿用标准协议与密码类凭证；需在网页端开启 IMAP/SMTP，并在「设置 → 安全」生成客户端专用密码（只显示一次，可停用）。默认完整地址登录，高级设置可分别修改 IMAP / SMTP 用户名以兼容号码等登录名。不包含电信企业邮箱，拒绝子域、形似域和 `@189.com`。[电信客户端帮助](https://help.189.cn/client/client.html) |
| 飞书邮箱：中国版、飞书实际托管的成员邮箱 | `imap.feishu.cn:993` / `smtp.feishu.cn:465` | 管理员允许第三方客户端后，成员在飞书桌面端按设备生成专用密码。邮件组不能这样登录；在飞书里绑定外部邮箱也不表示由飞书托管。[飞书客户端配置](https://www.feishu.cn/hc/zh-CN/articles/902478147400-在第三方邮箱客户端登录飞书邮箱) |
| Lark 邮箱：国际版、Lark 实际托管的成员邮箱 | `imap.larksuite.com:993` / `smtp.larksuite.com:465` | 用 `lark` 独立于飞书的 `feishu`；不按公司域名自动分流。管理员放行第三方客户端后，成员在 Lark 桌面端生成设备专用密码。邮件组及仅绑定的外部邮箱不在范围内。[Lark 客户端配置](https://www.larksuite.com/hc/en-US/articles/378111206512-log-in-to-lark-mail-through-a-third-party-email-client) |
| 阿里云邮箱：`@aliyun.com` | `imap.aliyun.com:993` / `smtp.aliyun.com:465` | 覆盖国内主流个人邮箱域。需在网页端（`mail.aliyun.com`）开启 IMAP/SMTP，启用三方客户端安全密码后须填写 16 位安全密码。[端点与端口说明](https://help.aliyun.com/zh/document_detail/36576.html) |
| 阿里企业邮箱：阿里云托管的企业自定义域名 | `imap.qiye.aliyun.com:993` / `smtp.qiye.aliyun.com:465`（默认通用节点，可在高级设置改香港/海外/旧版 `mxhichina.com` 节点） | 管理员需放行第三方客户端和相关协议，开启或强制要求三方客户端安全密码时须填 16 位安全密码。独立于 `@aliyun.com` 入口。[端点与版本](https://help.aliyun.com/zh/document_detail/36576.html) · [管理员访问策略](https://help.aliyun.com/zh/document_detail/606337.html) |
| Yahoo 邮箱（国际版）：`@yahoo.com`、`@ymail.com`、`@rocketmail.com`、`@myyahoo.com` 及国际地区 Yahoo 域（不含 Yahoo! JAPAN） | `imap.mail.yahoo.com:993` / `smtp.mail.yahoo.com:465` | 需在常规浏览器会话开启两步验证并生成 16 位应用专用密码（不能填主账号密码）。明确拦截 `@yahoo.co.jp` / `@yahoo.jp` / `@ymail.ne.jp` 并引导至手动配置；Yahoo 邮件 OAuth 权限需商务审批，不纳入此轮。[国际版配置](https://help.yahoo.com/kb/imap-settings-sln4075.html) · [应用密码说明](https://help.yahoo.com/kb/generate-third-party-passwords-sln15241.html) · [开发者准入](https://senders.yahooinc.com/developer/developer-access/) · [日本版配置](https://support.yahoo-net.jp/PccMail/s/article/H000007321) |
| Yandex 邮箱：`@yandex.com`、`@yandex.ru`、`@ya.ru` 等个人域及 Yandex 360 自定义域名 | `imap.yandex.com:993` / `smtp.yandex.com:465`（允许在高级设置改为 `imap.ya.ru` / `imap.yandex.ru` 等节点） | Yandex 默认关闭第三方客户端：须先在 `mail.yandex.com` 网页端「设置 → 邮件客户端」启用 IMAP 与应用密码，再在 Yandex ID 开启两步验证并创建「邮件（Mail）」16 位应用密码（修改主密码后旧应用密码失效）。[Yandex 官方客户端配置](https://yandex.com/support/yandex-360/customers/mail/en/mail-clients/others) |

## 接着选哪家

| 候选 | 建议端点（IMAP / SMTP，隐式 TLS） | 决定排期的条件 |
| --- | --- | --- |
| 腾讯企业邮（企业微信邮箱） | `imap.exmail.qq.com:993` / `smtp.exmail.qq.com:465` | 先做境内普通成员邮箱，独立于个人 QQ / Foxmail 入口。用完整企业邮箱地址；开启安全登录时用客户端专用密码。腾讯另列境外主机，不在失败后自动切换。拿到可测试的组织账号时，可复用飞书入口的企业域处理。[腾讯云《腾讯企业邮》“邮件客户端配置”](https://main.qcloudimg.com/raw/document/product/pdf/613_46019_cn.pdf#page=25) |

**Fastmail（暂缓）**：不提供专用预设。后续重新评估时可从 `@fastmail.com` 主账号开始：官方端点为 `imap.fastmail.com:993` / `smtp.fastmail.com:465`，需有邮件权限的应用专用密码；Basic 套餐不支持第三方客户端。[服务器、登录名与套餐](https://www.fastmail.help/hc/en-us/articles/1500000278342-Server-names-and-ports)

另一个海外个人邮箱候选是 **GMX.com**：先在网页设置开启 POP3/IMAP 同步，可为 MailX 生成应用密码；IMAP 为 `imap.gmx.com:993`，SMTP 是 `mail.gmx.com:465`，不是 `smtp.gmx.com`。先限 `@gmx.com`，不把其他地区域名或 mail.com 视为同一预设。[GMX 端点](https://support.gmx.com/pop-imap/imap/server.html) · [协议开关](https://support.gmx.com/pop-imap/toggle.html) · [应用密码](https://support.gmx.com/security/2fa/application-specific-passwords.html)

**不按普通固定预设排期：** [Zoho Mail](https://www.zoho.com/mail/help/imap-access.html) 的准确端点依账号类型和数据中心而变，新注册免费套餐没有 IMAP，需先设计如何按账号选对端点；[Proton Mail](https://proton.me/support/imap-smtp-and-pop3-setup) 的桌面双向收发依赖付费套餐与本机 Bridge，不是填入两台公网服务器即可接入。

## 从候选到可用预设

- **个人域和托管域分开处理。** [新建账号校验](../../frontend/src/features/accounts/account-draft.ts)对个人邮箱按已登记后缀匹配；飞书和 Lark 允许用户在明确选择托管商后填写企业成员地址，但各自只预填本服务的固定主机。不从公司域拼接服务器地址，不向其他主机试密码，不覆盖已保存的配置与路由。
- **先用手动入口跑通一封往返邮件。** 每个拟宣称支持的域、套餐或租户类型都应有真实账号：核对收发两端登录、文件夹与正文、已读或星标写回；发送到独立测试收件箱，确认送达并回复，再检查 MailX 是否收到回复、已发送副本是否重复。另测支持时的 IDLE 或轮询、凭证撤销或管理员禁用后的提示。具体条件见[验证指引](../development/validation.md)，结果记当次 PR，不以“测试连接”代替投递。
- **没有证据就不加品牌特判。** 初期沿用[标准兼容策略](../architecture/provider-compatibility.md)；图标按[服务商图标规范](../../frontend/src/assets/providers/README.md)取官方原件，找不到合适原件时用通用邮件图标和名称。
