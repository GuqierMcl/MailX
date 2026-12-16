## 安装说明

- **macOS**：下载 `.dmg`，打开后把 MailX 拖入“应用程序”，也可以通过 Homebrew 运行 `brew install --cask mailx` 安装。安装包使用 Developer ID 签名并已公证，首次打开不需要右键或解除隔离。从更早的未签名版本升级时，钥匙串会请求一次读取旧密码的授权，选择“始终允许”即可，之后升级不再询问。
- **Windows**：安装包尚未做代码签名，SmartScreen 提示时点击“更多信息” → “仍要运行”。
- **Linux**：选择与设备架构对应的 `linux-x64` 或 `linux-arm64`，需 Ubuntu 22.04、Debian 12、Deepin 23、openKylin 2.0 或更新版本（glibc 2.35+）。`.AppImage` 先执行 `chmod +x`（若系统缺少 `libfuse2`，可安装后运行或附加 `--appimage-extract-and-run` 参数），也可使用 `.deb` 或 `.rpm`。

请用同目录的 `SHA256SUMS.txt` 核对下载文件。
