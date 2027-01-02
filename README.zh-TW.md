<div align="center">

<img src="branding/logo.svg" alt="MailX Logo" width="112" />

# MailX

本機優先的 AI 原生郵件用戶端——極速輕量，優雅彙整你的所有信箱。

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue?style=flat-square&labelColor=1f1f22)](LICENSE)
[![Release](https://img.shields.io/github/v/release/GuqierMcl/MailX?include_prereleases&sort=semver&style=flat-square&labelColor=1f1f22)](https://github.com/GuqierMcl/MailX/releases)
[![Platform: Windows | macOS | Linux | Docker](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Docker-lightgrey?style=flat-square&labelColor=1f1f22)](https://github.com/GuqierMcl/MailX/releases)
<br />
[![QQ 群: 1138217299](https://img.shields.io/badge/QQ%20%E7%BE%A4-1138217299-EB1923?style=flat-square&labelColor=1f1f22&logo=qq&logoColor=white)](https://qm.qq.com/cgi-bin/qm/qr?k=JfCPgFID_a8pNhHt0PzKquApQippCvja&jump_from=webapi&authKey=KOzWMJX8g6iKKoSgEgH45G/JN0qgKW7bV8xAlxIugNcCjFHvV9oYyBrDXG09Wa2n)
[![Discord: Join](https://img.shields.io/badge/Discord-Join-5865F2?style=flat-square&labelColor=1f1f22&logo=discord&logoColor=white)](https://discord.gg/QqDvZ4yDGV)
[![LINUX DO: Community](https://img.shields.io/badge/LINUX%20DO-Community-1C7ED6?style=flat-square&labelColor=1f1f22)](https://linux.do/t/topic/3360423/1)
<br />
[![AtomGit](https://atomgit.com/GuqierMcl/MailX/star/new_badge.svg)](https://atomgit.com/GuqierMcl/MailX)

[English](README.md) | [简体中文](README.zh-CN.md) | 繁體中文 | [日本語](README.ja.md)

[官網](https://mailxapp.com/zh-CN/) · [文件](https://mailxapp.com/zh-CN/docs/) · [發布版本](https://github.com/GuqierMcl/MailX/releases)

</div>

<img src="docs/assets/screenshots/zh-CN/inbox-light.webp" alt="MailX 主視窗（淺色）" width="860">

<img src="docs/assets/screenshots/zh-CN/inbox-dark.webp" alt="MailX 主視窗（深色）" width="860">

## 特色

### 統一收件匣與可靠收發

- **所有信箱，一個收件匣** —— 多個帳號匯入同一個收件匣。Gmail、iCloud、Outlook、Microsoft 365、自架 Exchange、QQ、163 等服務商開箱即可加入，其餘支援 IMAP/SMTP 的信箱手動填寫伺服器即可連線；僅支援 POP3 的舊信箱亦可手動加入（可只收信，或另填寄信伺服器）。
- **極速輕量** —— Rust 核心運行在系統 WebView 上，不捆綁瀏覽器核心；開啟應用程式直接進入本機快取，無需等待網路請求。
- **撰寫與寄送皆可靠** —— 獨立撰寫視窗支援富文本、附件、貼上螢幕截圖與即時儲存草稿；每封郵件皆經由傳送佇列寄出，支援傳送復原、符合條件的失敗自動重試，且不會自動重寄伺服器可能已收到的郵件。
- **桌面原生體驗** —— 支援 IMAP IDLE 即時收信、系統通知與圖示未讀徽章、背景執行、開機自動啟動、應用程式內更新、淺色／深色主題，以及簡體中文、英文、繁體中文與日文介面。

### 內建 AI 與原位翻譯

- **AI 原生** —— 內建助手跨帳號找出需要回覆的郵件、起草回覆並協助整理；它會說明操作、引用具體郵件並在修改前徵求同意，也可透過本機 MCP 連接你自己的 AI 工具。
- **原位翻譯** —— 翻譯正在閱讀的郵件並保留原有版面，可開箱使用或填入自己的 DeepL、Microsoft、Google 金鑰；同意之前不會傳送任何內容。

### 本機優先與安全閱讀

- **本機優先** —— 郵件、草稿與附件均儲存在本機，支援本機全文搜尋；沒有 MailX 帳號、雲端中轉或遙測收集。
- **安全閱讀** —— 內文在隔離沙箱中算繪，無法存取應用程式本身；遠端圖片預設不載入，等你允許後才顯示。

## 螢幕截圖

**閱讀郵件**

| 淺色 | 深色 |
| :---: | :---: |
| <img src="docs/assets/screenshots/zh-CN/reading-light.webp" alt="閱讀郵件（淺色）" width="430"> | <img src="docs/assets/screenshots/zh-CN/reading-dark.webp" alt="閱讀郵件（深色）" width="430"> |

**此刻**

| 淺色 | 深色 |
| :---: | :---: |
| <img src="docs/assets/screenshots/zh-CN/now-light.webp" alt="此刻（淺色）" width="430"> | <img src="docs/assets/screenshots/zh-CN/now-dark.webp" alt="此刻（深色）" width="430"> |

**AI 對話**

| 淺色 | 深色 |
| :---: | :---: |
| <img src="docs/assets/screenshots/zh-CN/chat-light.webp" alt="AI 對話（淺色）" width="430"> | <img src="docs/assets/screenshots/zh-CN/chat-dark.webp" alt="AI 對話（深色）" width="430"> |

**撰寫郵件與 AI 改寫**

| 淺色 | 深色 |
| :---: | :---: |
| <img src="docs/assets/screenshots/zh-CN/compose-light.webp" alt="撰寫視窗（淺色）" width="430"> | <img src="docs/assets/screenshots/zh-CN/compose-dark.webp" alt="撰寫視窗（深色）" width="430"> |

## 支援的信箱

MailX 為以下信箱服務提供獨立新增入口，伺服器設定會自動填好：

- **瀏覽器登入（OAuth）：** Outlook、Microsoft 365（全球版與中國版 · 世紀互聯）
- **密碼／授權碼／應用程式專用密碼：** Gmail、iCloud 信箱、Exchange（自架伺服器）、QQ 信箱、163 信箱、126 信箱、Yeah 信箱、LINUX DO 信箱、139 信箱、189 信箱、新浪免費信箱、飛書信箱、Lark 信箱、阿里雲信箱、阿里企業信箱、Yahoo 信箱、Yandex 信箱

<p align="center">
  <img src="frontend/src/assets/providers/gmail.svg" alt="Gmail" height="28">
  <img src="frontend/src/assets/providers/icloud-mail.png" alt="iCloud 信箱" height="28">
  <img src="frontend/src/assets/providers/outlook.svg" alt="Outlook" height="28">
  <img src="frontend/src/assets/providers/microsoft.svg" alt="Microsoft 365" height="28">
  <img src="frontend/src/assets/providers/exchange.png" alt="Microsoft Exchange" height="28">
  <img src="frontend/src/assets/providers/qqmail.png" alt="QQ 信箱" height="28">
  <img src="frontend/src/assets/providers/netease-163.png" alt="網易 163 信箱" height="28">
  <img src="frontend/src/assets/providers/netease-126.png" alt="網易 126 信箱" height="28">
  <img src="frontend/src/assets/providers/netease-yeah.png" alt="網易 Yeah 信箱" height="28">
  <img src="frontend/src/assets/providers/linuxdo.svg" alt="LINUX DO 信箱" height="28">
  <img src="frontend/src/assets/providers/mail-139.png" alt="139 信箱" height="28">
  <img src="frontend/src/assets/providers/mail-189.png" alt="189 信箱" height="28">
  <img src="frontend/src/assets/providers/sina-mail.png" alt="新浪免費信箱" height="28">
  <img src="frontend/src/assets/providers/feishu.png" alt="飛書信箱" height="28">
  <img src="frontend/src/assets/providers/lark.png" alt="Lark 信箱" height="28">
  <img src="frontend/src/assets/providers/alimail.png" alt="阿里信箱" height="28">
  <img src="frontend/src/assets/providers/yahoo-mail.png" alt="Yahoo 信箱" height="28">
  <img src="frontend/src/assets/providers/yandex-mail.png" alt="Yandex 信箱" height="28">
</p>

Gmail · iCloud 信箱 · Outlook · Microsoft 365 · Exchange（自架伺服器） · QQ 信箱 · 163 信箱 · 126 信箱 · Yeah 信箱 · LINUX DO 信箱 · 139 信箱 · 189 信箱 · 新浪免費信箱 · 飛書信箱 · Lark 信箱 · 阿里雲信箱 · 阿里企業信箱 · Yahoo 信箱 · Yandex 信箱

不在此列但支援 IMAP/SMTP 的信箱，手動填寫伺服器同樣可以新增；僅提供 POP3 的舊信箱亦可手動新增，可以只收信，也可以另填寄信伺服器。各服務的設定方式與前提條件見[新增帳號指南](docs/guides/zh-CN/README.md)（[English](docs/guides/README.md)）。

<sub>服務商名稱與 Logo 為其各自所有者的商標，僅用於識別服務商。</sub>

## 下載

已發布版本位於 [Releases](https://github.com/GuqierMcl/MailX/releases) 頁面：

| 平台 | 檔案 |
| --- | --- |
| macOS（Apple 晶片） | `MailX_<版本>_macos-arm64.dmg` |
| macOS（Intel） | `MailX_<版本>_macos-x64.dmg` |
| Windows（x64） | `MailX_<版本>_windows-x64-setup.exe` |
| Windows（ARM64） | `MailX_<版本>_windows-arm64-setup.exe` |
| Linux（x64） | `.AppImage`、`.deb` 或 `.rpm`（`linux-x64`） |
| Linux（ARM64） | `.AppImage`、`.deb` 或 `.rpm`（`linux-arm64`） |

Windows ARM64 與 Linux 安裝套件以各版本的發布檔案為準。macOS 安裝檔需 macOS 11 或更新版本；Linux x64 與 ARM64 安裝套件需 Ubuntu 22.04、Debian 12、Deepin 23、openKylin 2.0 或更新版本（`glibc 2.35+`）。

macOS 安裝檔已使用 Developer ID 簽章並公證，下載後可以直接開啟。Windows 與 Linux 安裝檔尚未進行程式碼簽章，系統可能會攔截首次啟動，各版本發布說明裡的安裝說明介紹了開啟方式。macOS、Windows 和 AppImage 版本可在應用程式內自動更新。這些建置尚未在每個平台上逐一驗證。

### Homebrew（macOS）

在 Apple 晶片或 Intel Mac 上透過 [Homebrew](https://brew.sh/) 安裝已公證的 macOS 應用程式：

```sh
brew install --cask mailx
```

新增帳號、寄信、連接 MCP 與升級注意事項見[使用入門](docs/guides/zh-CN/README.md)（[English](docs/guides/README.md)）。

### 從原始碼建置

環境需求：

- [Bun](https://bun.sh/)，版本以 [package.json](package.json) 中的固定設定為準
- 透過 rustup 管理 Rust，首次使用時按 [rust-toolchain.toml](rust-toolchain.toml) 自動安裝指定工具鏈
- [Tauri 平台相依套件](https://v2.tauri.app/start/prerequisites/)

```sh
bun install --frozen-lockfile
bun run desktop:dev           # 以開發模式執行桌面應用程式
bun run desktop:dev:isolated  # 同上，但使用獨立的資料、密碼與應用程式識別
# 無專案更新簽章私鑰時，建置目前平台未簽章的本機安裝檔
bun tauri build --config '{"bundle":{"createUpdaterArtifacts":false}}'
bun run check                 # 執行版本、i18n、型別產生、型別、Lint、測試、建置與 Rust 檢查
```

完整命令列表見 [docs/development/README.md](docs/development/README.md)。

## 自架 MailX Server

在自己的伺服器或 NAS 上持續執行個人工作台，從任意瀏覽器存取同一個統一收件匣，並可透過端對端加密同步與桌面端共用信箱設定。

下載 [`compose.yml`](compose.yml) 到獨立目錄即可一鍵啟動（中國大陸地區可在同目錄 `.env` 中寫入 `MAILX_IMAGE=docker.cnb.cool/nieex/mailx/mailx-server:latest`）：

```sh
curl -fsSLO https://raw.githubusercontent.com/GuqierMcl/MailX/main/compose.yml
docker compose up -d
```

啟動後在瀏覽器開啟 `http://localhost:8080` 建立擁有者帳號。HTTPS 反向代理、NAS 目錄權限、伺服器附件轉存、遠端 MCP 與備份還原見[自架指南](https://mailxapp.com/zh-CN/docs/self-hosting/)（[倉庫原始檔](docs/guides/zh-CN/self-hosting.md)）；伺服器端架構與原始碼執行見 [`server/README.md`](server/README.md)。

## 隱私與資料

| 資料類別 | 儲存或傳送去向 | 控制方式 |
| --- | --- | --- |
| 郵件、草稿與附件 | 本機資料庫與檔案（快取本身未加密） | 無 MailX 帳號、雲端中轉或遙測收集 |
| 密碼與 API 金鑰 | 系統鑰匙圈（Keychain / 憑證管理員 / Secret Service） | 應用程式內不會再次明文顯示 |
| 信箱連線與更新檢查 | 你的郵件伺服器（含 Outlook / Microsoft 365 直連的微軟登入 `login.microsoftonline.com` 與 Microsoft Graph `graph.microsoft.com` HTTPS 介面、選擇 Microsoft 365 中國版（世紀互聯）時直連的 `login.partner.microsoftonline.cn`、`microsoftgraph.chinacloudapi.cn`、`partner.outlook.cn` 與 `smtp.partner.outlook.cn` 官方介面、桌面端使用自建用戶端登入 Gmail 時直連的 Google OAuth `accounts.google.com` / `oauth2.googleapis.com` HTTPS 介面，以及同步、寄信、按需閱讀（含指向或閱讀郵件時提前建立連線）與桌面端和自架網頁版可選的近期收件匣提前下載）；GitHub（預設）或 CNB 鏡像（啟動時與每小時檢查更新，所選來源不可用時自動改用另一來源；以及在網路或同步與備份設定手動點擊連線測試時向 GitHub 發起交握檢查）；自架時伺服器處理程序還會檢查 GitHub（預設）或 CNB 以提示新版本，只提示不下載（預設開啟，可在「設定 → 伺服器」關閉） | 支援應用程式預設與單一帳號／單一功能 SOCKS5/HTTP 代理（失敗直接停止不退回直連）；提前下載與自動下載更新均可關閉，更新來源可在關於頁切換，執行個體擁有者可在伺服器設定中關閉更新檢查 |
| 遠端圖片與寄件者頭像 | 對應圖片服務；頭像查詢向 Gravatar 傳送寄件者地址雜湊，向 DuckDuckGo 或 Google 傳送非個人信箱寄件者網域 | 遠端圖片預設先詢問；頭像查詢預設開啟，可在設定中關閉 |
| 線上查詢 OpenPGP 公鑰 | 該地址所屬的郵件網域與 keys.openpgp.org（傳送所查詢地址） | 僅在你搜尋時；使用所選帳號的代理 |
| 郵件翻譯 | 你選擇的翻譯服務（僅主旨與內文文字） | 僅在你同意後傳送；已儲存譯文留在本機 |
| 端對端加密設定同步與備份 | 你自選的儲存後端（WebDAV / S3 / GitHub Gist / Gitee / Gitea / GitLab / CNB）或本機 `.mailxbak` 檔案 | 預設關閉；所有資料在離開本機前端對端加密，不同步郵件內文、草稿與 OAuth 權杖，非 OAuth 密碼與 API 金鑰預設關閉並可單獨開關；桌面端 GitHub Gist 支援可選複用本機 `gh` 登入狀態且不儲存權杖；支援獨立代理（失敗不退回直連） |
| AI 助手與摘要 | 你自行設定的模型服務商（或本機 Ollama） | 首次傳送前徵求同意；不傳送附件內容和圖片 |
| 自架伺服器外部通知 | Webhook、飛書群組機器人、Bark、ntfy、Telegram Bot 和企業微信群組機器人可接收新信數量和固定文案。Webhook 另含事件類型和隨機投遞識別碼 | 預設關閉，選擇信箱後逐一啟用通知目標。測試時會傳送固定範例。關閉頁面或登出後仍可自動投遞。跟隨應用程式預設代理 |
| 自架伺服器瀏覽器推播 | 瀏覽器推播服務會收到已簽署的請求，數量、提醒類型和隨機識別碼皆以加密方式傳送。服務可看見對外位址、時間和請求大小，並得知工作台的 HTTPS 主站位址 | 依工作階段與信箱授權。選用的驗證碼郵件提示可能需要讀取原文，鎖定畫面可能透露登入活動 |
| 本機 MCP 服務 | 已連線的本機 MCP 用戶端 | 預設關閉，關閉即撤銷權限；移至垃圾桶同樣預設關閉（開啟需彈窗確認，開啟後也僅能移至垃圾桶、不可清空或永久刪除，關閉總開關時同步清零） |

- **寄出的郵件自帶圖片。** 插入內文的圖片會隨郵件一起寄出，顯示這些圖片無需從外部圖片伺服器下載。
- **AI 說明：** 同意後，你的輸入以及相關郵件或草稿的內文、主旨、寄件者、收件者、日期與附件名稱會傳送至你設定的服務商（助手僅可讀取你允許的信箱）。開啟 AI 設定時還會從 [models.dev](https://models.dev) 取得公開的模型目錄；對話與摘要均儲存在本機，可隨時在設定中撤回同意。
- **MCP 說明：** 開啟後，已連線的本機用戶端可存取所有帳號、管理草稿、使用本機檔案附件、匯出郵件附件並直接寄信，無需逐封確認（用戶端可能將郵件內容轉交給其 AI 服務商）。移至垃圾桶預設關閉，須單獨彈窗確認開啟，開啟後仍禁止清空垃圾桶或永久刪除，且關閉 MCP 總開關時自動清零。

自架時，郵件、設定與加密後的信箱憑證儲存在執行個體磁碟上。擁有者管理登入方式、連外連線與備份。伺服器端預設讀取 MailX 發布清單以提示可用版本，檢查使用獨立連線，可在「設定 → 伺服器」關閉。完整說明見[隱私說明](docs/guides/zh-CN/privacy.md)（[English](docs/guides/en/privacy.md)）。

## 已知限制

- 封存僅在本機生效；移動到任意伺服器資料夾、將本機草稿同步到伺服器尚未實作，已寄出的本機副本也不會上傳。
- 首次同步從最近 30 天開始，每輪補齊各資料夾最新的一千封郵件標頭，已快取的郵件會保留。搜尋只涵蓋本機內容，未開啟過的內文可能不在結果中；附件按名稱搜尋，不搜尋檔案內容。
- Gmail 等其他服務商的瀏覽器登入仍在規劃中。自架 Web 採用單一執行個體與本機儲存。

## 文件

架構、開發與契約等設計文件以簡體中文撰寫；使用入門、參與貢獻、安全政策與行為準則提供英文與簡體中文兩版。

| 面向對象 | 文件入口 |
| --- | --- |
| **使用者** | [線上文件](https://mailxapp.com/zh-CN/docs/) · [使用入門（簡體中文）](docs/guides/zh-CN/README.md)（[English](docs/guides/README.md)） · [隱私說明](docs/guides/zh-CN/privacy.md) |
| **開發者** | [文件入口](docs/README.md) · [架構總覽](docs/architecture/overview.md) · [產品範圍](docs/product/README.md) · [AI 設計](docs/ai-runtime/README.md) · [開發指南](docs/development/README.md) · [路線圖](docs/roadmap/README.md) |

## 參與貢獻

歡迎參與貢獻。請先閱讀 [CONTRIBUTING.md](CONTRIBUTING.md)（[简体中文](CONTRIBUTING.zh-CN.md)），並遵守[行為準則](CODE_OF_CONDUCT.md)（[简体中文](CODE_OF_CONDUCT.zh-CN.md)）。回報安全問題時請按 [SECURITY.md](SECURITY.md) 私下提交。

## 貢獻者

感謝所有為 MailX 做出貢獻的朋友！

<a href="https://github.com/GuqierMcl/MailX/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=GuqierMcl/MailX" alt="MailX 貢獻者" />
</a>

## Star 歷史

<a href="https://www.star-history.com/#GuqierMcl/MailX&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=GuqierMcl/MailX&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=GuqierMcl/MailX&type=Date" />
    <img alt="MailX Star 歷史" src="https://api.star-history.com/svg?repos=GuqierMcl/MailX&type=Date" />
  </picture>
</a>

## 授權條款

MailX 採用 [Apache License 2.0](LICENSE) 授權。

Copyright 2026 GuqierMcl and MailX contributors.
