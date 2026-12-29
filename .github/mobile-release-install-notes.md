## 移动端安装说明 / Mobile Installation

- **Android**：下载 `MailX-Mobile_<版本>_android-arm64.apk`（支持 ARM64 Android 7.0 / API 24+ 真机）。中国大陆用户也可通过 [CNB 国内镜像](https://cnb.cool/NIEEX/MailX/-/releases) 下载，或使用 Obtainium 订阅本仓库 Releases 跟踪更新。安装包使用 MailX 官方发布密钥签名（证书 SHA-256 指纹：`BA:33:33:71:0E:73:83:24:09:E5:0D:2B:BE:93:F2:43:9E:3E:E2:34:47:C0:A9:50:47:B1:EC:73:B1:F5:61:14`）。
- **iOS**：通过 Apple **TestFlight** 分发（不提供侧载 `.ipa`）。内部测试成员可在 TestFlight App 中直接更新；外部公开测试链接待首次 Beta 审核通过后补充。
- **账号与测试提示**：支持标准 IMAP / SMTP 密码及应用专用密码 / 授权码（如 iCloud、QQ、163、Fastmail、自建邮局及开启 16 位应用专用密码的 Gmail）与 Microsoft OAuth 2.0（Outlook.com / Microsoft 365）；桌面端同步过来的自定义 Loopback OAuth 客户端在移动端会自动静默挂起。测试阶段建议在邮件服务商保留邮件原件。

请用同目录的 `SHA256SUMS.txt` 核对下载的 Android 安装包。
