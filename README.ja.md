<div align="center">

<img src="branding/logo.svg" alt="MailX ロゴ" width="112" />

# MailX

ローカルファースト・AI ネイティブのメールクライアント。軽量かつ高速で、すべての受信トレイをひとつにまとめます。

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue?style=flat-square&labelColor=1f1f22)](LICENSE)
[![Release](https://img.shields.io/github/v/release/GuqierMcl/MailX?include_prereleases&sort=semver&style=flat-square&labelColor=1f1f22)](https://github.com/GuqierMcl/MailX/releases)
[![Platform: Windows | macOS | Linux | Docker](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Docker-lightgrey?style=flat-square&labelColor=1f1f22)](https://github.com/GuqierMcl/MailX/releases)
<br />
[![QQ Group: 1138217299](https://img.shields.io/badge/QQ%20Group-1138217299-EB1923?style=flat-square&labelColor=1f1f22&logo=qq&logoColor=white)](https://qm.qq.com/cgi-bin/qm/qr?k=JfCPgFID_a8pNhHt0PzKquApQippCvja&jump_from=webapi&authKey=KOzWMJX8g6iKKoSgEgH45G/JN0qgKW7bV8xAlxIugNcCjFHvV9oYyBrDXG09Wa2n)
[![Discord: Join](https://img.shields.io/badge/Discord-Join-5865F2?style=flat-square&labelColor=1f1f22&logo=discord&logoColor=white)](https://discord.gg/QqDvZ4yDGV)
[![LINUX DO: Community](https://img.shields.io/badge/LINUX%20DO-Community-1C7ED6?style=flat-square&labelColor=1f1f22)](https://linux.do/t/topic/3360423/1)
<br />
[![AtomGit](https://atomgit.com/GuqierMcl/MailX/star/new_badge.svg)](https://atomgit.com/GuqierMcl/MailX)

[English](README.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | 日本語

[公式サイト](https://mailxapp.com/en/) · [ドキュメント](https://mailxapp.com/en/docs/) · [リリース](https://github.com/GuqierMcl/MailX/releases)

</div>

<img src="docs/assets/screenshots/en/inbox-light.webp" alt="MailX メインウィンドウ（ライト）" width="860">

<img src="docs/assets/screenshots/en/inbox-dark.webp" alt="MailX メインウィンドウ（ダーク）" width="860">

## 主な特徴

### 統合受信トレイと確実な送受信

- **すべてのアカウントを 1 つの受信トレイに** — 必要なだけメールボックスを追加し、まとめて閲覧できます。Gmail、iCloud、Outlook、Microsoft 365、セルフホスト Exchange、QQ Mail、163 はプリセットからすぐに設定でき、その他の IMAP/SMTP サーバーも手動で追加できます。POP3 メールボックスも受信専用または送信サーバー付きで手動追加できます。
- **軽量かつ高速** — Rust コアとシステムの WebView 上で動作し、ブラウザーエンジンを同梱しません。ネットワーク応答を待たず、ローカルキャッシュから即座に起動します。
- **安心の作成・送信フロー** — 独立した作成ウィンドウでリッチテキスト、添付ファイル、スクリーンショット貼り付け、下書きの自動保存に対応します。送信はキューを経由し、送信取り消し、一時的な失敗の自動再試行、サーバー側で受理済みの可能性があるメールの二重送信防止を備えています。
- **デスクトップになじむ操作感** — IMAP IDLE による即時受信、新着通知、アプリアイコンの未読バッジ、バックグラウンド動作、ログイン時起動、アプリ内アップデート、ライト／ダークテーマ、そして簡体字中国語・英語・繁体字中国語・日本語インターフェースに対応しています。

### 内蔵 AI とインライン翻訳

- **AI ネイティブ** — 内蔵アシスタントが全アカウントを横断して返信が必要なメールを見つけ、返信案の作成や整理を支援します。操作内容の説明や元メールの引用を行い、変更前に確認を求めるほか、ローカル MCP サーバー経由でお好みの外部 AI ツールとも連携できます。
- **レイアウトを保つインライン翻訳** — 元のレイアウトを崩さずに閲覧中のメールを翻訳します。組み込みサービスのほか、自身の DeepL、Microsoft、Google キーも利用でき、同意するまで内容は送信されません。

### ローカルファーストと安全な閲覧

- **ローカルファースト** — メール、下書き、添付ファイルはすべてローカルに保存され、ローカル全文検索に対応します。MailX アカウント、クラウド中継、テレメトリー収集はありません。
- **安全な閲覧** — メール本文はアプリ本体へアクセスできない分離サンドボックス内でレンダリングされ、リモート画像は許可するまでブロックされます。

## スクリーンショット

**閲覧**

| ライト | ダーク |
| :---: | :---: |
| <img src="docs/assets/screenshots/en/reading-light.webp" alt="メール閲覧（ライト）" width="430"> | <img src="docs/assets/screenshots/en/reading-dark.webp" alt="メール閲覧（ダーク）" width="430"> |

**ホーム（Now）**

| ライト | ダーク |
| :---: | :---: |
| <img src="docs/assets/screenshots/en/now-light.webp" alt="ホーム画面（ライト）" width="430"> | <img src="docs/assets/screenshots/en/now-dark.webp" alt="ホーム画面（ダーク）" width="430"> |

**アシスタント会話**

| ライト | ダーク |
| :---: | :---: |
| <img src="docs/assets/screenshots/en/chat-light.webp" alt="アシスタント会話（ライト）" width="430"> | <img src="docs/assets/screenshots/en/chat-dark.webp" alt="アシスタント会話（ダーク）" width="430"> |

**作成画面と AI リライト**

| ライト | ダーク |
| :---: | :---: |
| <img src="docs/assets/screenshots/en/compose-light.webp" alt="作成ウィンドウ（ライト）" width="430"> | <img src="docs/assets/screenshots/en/compose-dark.webp" alt="作成ウィンドウ（ダーク）" width="430"> |

## 対応メールサービス

以下のサービスには専用の追加プリセットがあり、サーバー設定が自動で入力されます：

- **ブラウザーサインイン（OAuth）：** Outlook、Microsoft 365（グローバル版および 21Vianet 運営の中国版）
- **パスワード／アプリパスワード／認証コード：** Gmail、iCloud メール、Exchange（セルフホスト）、QQ Mail、163 Mail、126 Mail、Yeah Mail、LINUX DO Mail、139 Mail、189 Mail、Sina Free Mail、Feishu Mail、Lark Mail、Alibaba Cloud Mail、Alibaba Mail（企業向け）、Yahoo Mail、Yandex Mail

<p align="center">
  <img src="frontend/src/assets/providers/gmail.svg" alt="Gmail" height="28">
  <img src="frontend/src/assets/providers/icloud-mail.png" alt="iCloud Mail" height="28">
  <img src="frontend/src/assets/providers/outlook.svg" alt="Outlook" height="28">
  <img src="frontend/src/assets/providers/microsoft.svg" alt="Microsoft 365" height="28">
  <img src="frontend/src/assets/providers/exchange.png" alt="Microsoft Exchange" height="28">
  <img src="frontend/src/assets/providers/qqmail.png" alt="QQ Mail" height="28">
  <img src="frontend/src/assets/providers/netease-163.png" alt="NetEase 163 Mail" height="28">
  <img src="frontend/src/assets/providers/netease-126.png" alt="NetEase 126 Mail" height="28">
  <img src="frontend/src/assets/providers/netease-yeah.png" alt="NetEase Yeah Mail" height="28">
  <img src="frontend/src/assets/providers/linuxdo.svg" alt="LINUX DO Mail" height="28">
  <img src="frontend/src/assets/providers/mail-139.png" alt="139 Mail" height="28">
  <img src="frontend/src/assets/providers/mail-189.png" alt="189 Mail" height="28">
  <img src="frontend/src/assets/providers/sina-mail.png" alt="Sina Free Mail" height="28">
  <img src="frontend/src/assets/providers/feishu.png" alt="Feishu Mail" height="28">
  <img src="frontend/src/assets/providers/lark.png" alt="Lark Mail" height="28">
  <img src="frontend/src/assets/providers/alimail.png" alt="Alibaba Mail" height="28">
  <img src="frontend/src/assets/providers/yahoo-mail.png" alt="Yahoo Mail" height="28">
  <img src="frontend/src/assets/providers/yandex-mail.png" alt="Yandex Mail" height="28">
</p>

Gmail · iCloud Mail · Outlook · Microsoft 365 · Exchange（セルフホスト） · QQ Mail · 163 Mail · 126 Mail · Yeah Mail · LINUX DO Mail · 139 Mail · 189 Mail · Sina Free Mail · Feishu Mail · Lark Mail · Alibaba Cloud Mail · Alibaba Mail（企業向け） · Yahoo Mail · Yandex Mail

この一覧にない IMAP/SMTP 対応メールサービスも、サーバー設定を手動で入力して追加できます。各サービスの設定手順と前提条件は[アカウント設定ガイド（英語）](docs/guides/README.md)（[簡体字中国語](docs/guides/zh-CN/README.md)）を参照してください。

<sub>プロバイダー名およびロゴは各所有者の商標であり、サービスの識別目的でのみ表示しています。</sub>

## ダウンロード

公開済みビルドは [Releases](https://github.com/GuqierMcl/MailX/releases) ページからダウンロードできます：

| プラットフォーム | ファイル |
| --- | --- |
| macOS（Apple Silicon） | `MailX_<version>_macos-arm64.dmg` |
| macOS（Intel） | `MailX_<version>_macos-x64.dmg` |
| Windows（x64） | `MailX_<version>_windows-x64-setup.exe` |
| Windows（ARM64） | `MailX_<version>_windows-arm64-setup.exe` |
| Linux（x64） | `.AppImage`、`.deb` または `.rpm`（`linux-x64`） |
| Linux（ARM64） | `.AppImage`、`.deb` または `.rpm`（`linux-arm64`） |

Windows ARM64 および Linux パッケージの有無は各リリースの配布ファイルを確認してください。macOS 版は macOS 11 以降、Linux x64 / ARM64 版は Ubuntu 22.04、Debian 12、Deepin 23、openKylin 2.0 以降（`glibc 2.35+`）が必要です。

macOS ビルドは Developer ID で署名・公証済みのため、ダウンロード後そのまま開けます。Windows および Linux ビルドはコード署名未対応のため初回起動時に OS の警告が表示される場合がありますが、各リリースのインストール手順に起動方法を記載しています。macOS、Windows、AppImage 版はアプリ内アップデートに対応しています。すべてのプラットフォームでの動作検証が完了しているわけではありません。

### Homebrew（macOS）

Apple Silicon または Intel Mac では [Homebrew](https://brew.sh/) で公証済み macOS アプリをインストールできます：

```sh
brew install --cask mailx
```

アカウント設定、送信、MCP、アップグレード時の注意点は[スタートガイド（英語）](docs/guides/README.md)（[簡体字中国語](docs/guides/zh-CN/README.md)）を参照してください。

### ソースからビルド

前提環境：

- [Bun](https://bun.sh/)（[package.json](package.json) に固定されたバージョン）
- rustup 経由の Rust（[rust-toolchain.toml](rust-toolchain.toml) に固定されたツールチェーン）
- [Tauri のプラットフォーム依存関係](https://v2.tauri.app/start/prerequisites/)

```sh
bun install --frozen-lockfile
bun run desktop:dev           # 開発モードでデスクトップアプリを起動
bun run desktop:dev:isolated  # 独立したデータ・パスワード・アプリ ID で起動
# プロジェクトの更新署名キーなしでローカル向けの未署名インストーラーをビルド
bun tauri build --config '{"bundle":{"createUpdaterArtifacts":false}}'
bun run check                 # バージョン・i18n・生成型・型チェック・Lint・テスト・ビルド・Rust チェックを実行
```

コマンド一覧の詳細は [docs/development/README.md](docs/development/README.md) を参照してください。

## セルフホスト MailX Server

自身のサーバーや NAS 上で個人用 MailX ワークスペースを常時稼働させ、どのブラウザーからでも同じ統合受信トレイにアクセスできます。エンドツーエンド暗号化同期を使ってデスクトップ版とアカウント設定を共有することも可能です。

専用フォルダーに [`compose.yml`](compose.yml) をダウンロードし、1 コマンドで起動できます（中国本土では `.env` に `MAILX_IMAGE=docker.cnb.cool/nieex/mailx/mailx-server:latest` を設定すると高速に取得できます）：

```sh
curl -fsSLO https://raw.githubusercontent.com/GuqierMcl/MailX/main/compose.yml
docker compose up -d
```

ブラウザーで `http://localhost:8080` を開いてオーナーアカウントを作成してください。HTTPS リバースプロキシ、NAS 権限設定、サーバー添付エクスポート、リモート MCP、バックアップについては[セルフホストガイド（英語）](https://mailxapp.com/en/docs/self-hosting/)（[Markdown ソース](docs/guides/en/self-hosting.md)）、サーバーアーキテクチャやソース実行については [`server/README.md`](server/README.md) を参照してください。

## プライバシーとデータ

| データ種別 | 保存先または送信先 | 制御方法 |
| --- | --- | --- |
| メール・下書き・添付ファイル | ローカルデータベースおよびファイル（キャッシュ自体は未暗号化） | MailX アカウント、クラウド中継、テレメトリーなし |
| パスワード・API キー | システムキーチェーン（Keychain / 資格情報マネージャー / Secret Service） | アプリ内に再表示しない |
| メール接続・アップデート確認 | 利用中のメールサーバー（Outlook / Microsoft 365 用の `login.microsoftonline.com` および Microsoft Graph `graph.microsoft.com` への HTTPS 接続、Microsoft 365 中国版［21Vianet 運営］を選択した際の `login.partner.microsoftonline.cn`・`microsoftgraph.chinacloudapi.cn`・`partner.outlook.cn`・`smtp.partner.outlook.cn` への接続、デスクトップ版で独自の Desktop OAuth クライアントを使って Gmail にサインインする際の Google OAuth `accounts.google.com` / `oauth2.googleapis.com` への HTTPS 接続、同期・送信・オンデマンド閲覧［メールにカーソルを合わせた際や開封時の事前接続を含む］、およびデスクトップ版／セルフホスト Web 版で任意有効化できる最近の受信トレイ先読みを含む）。GitHub（既定）または CNB ミラー（起動時・毎時のアップデート確認と到達不能時の自動フォールバック、ならびにネットワークまたは同期とバックアップ設定で手動接続テストを実行した際の GitHub ハンドシェイク確認）。セルフホストサーバーではサーバープロセスも GitHub（既定）または CNB を確認して新バージョンを通知のみ実施（既定でオン、「設定 → サーバー」でオフ可能） | アプリ既定およびアカウント別／機能別の SOCKS5/HTTP プロキシ（直接接続へのフォールバックなし）。先読みや自動ダウンロードはオフにでき、アップデート元は「MailX について」で切替可能、サーバーの更新確認も設定からオフ可能 |
| リモート画像・送信者アバター | 外部画像ホスト。アバター取得では Gravatar（送信者アドレスのハッシュ）および DuckDuckGo / Google（個人ドメイン以外の送信者ドメインアイコン）を使用 | リモート画像は既定で確認あり。アバター検索は既定でオン、設定でオフ可能 |
| OpenPGP 鍵の検索 | 対象アドレスのメールドメインおよび keys.openpgp.org（検索対象アドレスを送信） | 手動検索時のみ実行。選択したアカウントのプロキシを使用 |
| 翻訳 | 選択した翻訳サービス（件名と本文テキストのみ） | 同意後にのみ送信。保存した翻訳はローカルに保持 |
| エンドツーエンド暗号化による設定同期・バックアップ | 選択したストレージバックエンド（WebDAV / S3 / GitHub Gist / Gitee / Gitea / GitLab / CNB）またはローカル `.mailxbak` ファイル | 既定でオフ。アップロード前にデバイス上でエンドツーエンド暗号化。メール本文・下書き・OAuth トークンは同期対象外。非 OAuth パスワードと API キーはオプトイン（既定オフ）。デスクトップ版ではトークンを保存せずローカル `gh` CLI を任意再利用可能。専用プロキシは直接接続にフォールバックしない |
| AI アシスタント・要約 | 自分で設定したモデルプロバイダー（またはローカル Ollama） | 初回同意後にのみ送信。添付ファイル本体や画像データは送信しない |
| セルフホストの外部通知 | Webhook、Feishu グループボット、Bark、ntfy、Telegram ボット、WeCom グループボットに新着件数と定型文を送信できます。Webhook にはイベント種別とランダムな配信 ID も含まれます | 既定でオフ。アカウントを選択し、通知先ごとに有効にします。テスト時はサンプルを送信します。ページを閉じたりログアウトしたりしても配信されます。アプリ既定のプロキシを使用します |
| セルフホストのブラウザープッシュ | ブラウザーのプッシュサービスは件数、通知種別、ランダム ID を暗号化した署名付きリクエストを受け取ります。送信元 IP、時刻、サイズはサービスから確認でき、ワークスペースのメイン HTTPS アドレスも伝わります | セッションとアカウントごとに許可します。任意の確認コード通知には原文の読み取りが必要になる場合があります。ロック画面からログイン状況がわかるおそれがあります |
| ローカル MCP サーバー | 接続されたローカル MCP クライアント | 既定でオフ（オフで即座に権限取消）。ゴミ箱への移動権限も既定オフ（確認ダイアログで個別に有効化、ゴミ箱移動のみ許可し空にする操作や完全削除は不可、MCP をオフにすると自動リセット） |

- **送信メールの画像はメール本体に含まれます。** 本文に挿入した画像はメッセージと一緒に送信されるため、表示時に外部画像サーバーからダウンロードする必要はありません。
- **AI の詳細：** 同意後、入力したプロンプトと対象メール／下書きの本文・件名・送信者・宛先・日時・添付ファイル名が、設定したプロバイダーへ送信されます（許可したメールボックス範囲内のみ）。AI 設定を開くと [models.dev](https://models.dev) から公開モデルカタログも取得します。会話履歴と要約はローカルに保存され、同意は設定からいつでも取り消せます。
- **MCP の詳細：** 有効化すると、接続されたローカルクライアントは全アカウントへのアクセス、下書き管理、ローカルファイルの添付、添付ファイルのエクスポート、およびメッセージごとの確認なしの直接送信を行えます（クライアントがメール内容を独自の AI プロバイダーへ転送する場合があります）。ゴミ箱への移動は既定オフで個別の確認ダイアログが必要であり、ゴミ箱を空にする操作や完全削除は常に禁止され、MCP サーバーをオフにすると自動でリセットされます。

セルフホストサーバーでは、メール・設定・暗号化されたメールボックス認証情報がインスタンスのディスクに保存されます。サインイン方法、ネットワークアクセス、バックアップはオーナーが管理します。サーバーは既定でメールアカウントとは別の接続を使って MailX のリリースマニフェストを確認し、新バージョンの通知のみを行います（**設定 → サーバー**でオフ可能）。詳細は[プライバシーガイド（英語）](docs/guides/en/privacy.md)（[簡体字中国語](docs/guides/zh-CN/privacy.md)）を参照してください。

## 既知の制限事項

- アーカイブはこのデバイス内でのみ有効です。任意のサーバーフォルダーへの移動やローカル下書きのサーバー同期は未実装で、ローカルの送信済みコピーもアップロードされません。
- 初回同期は直近 30 日間から開始し、各フォルダー最新 1,000 件ずつヘッダーを取得します（キャッシュ済みメールは保持されます）。検索対象はローカルに保存された内容に限られるため、未閲覧の本文がヒットしない場合があり、添付ファイルはファイル名のみが検索対象です。
- Gmail など他プロバイダーのブラウザーサインインは今後対応予定です。セルフホスト Web 版はローカルストレージを使うシングルインスタンス構成です。

## ドキュメント

設計・開発ドキュメントは中国語で記述されています。ユーザーガイド、コントリビューションガイド、セキュリティポリシー、行動規範は英語と簡体字中国語で提供されています。

| 対象 | ドキュメント |
| --- | --- |
| **ユーザー向け** | [オンラインドキュメント（英語）](https://mailxapp.com/en/docs/) · [スタートガイド（英語）](docs/guides/README.md)（[簡体字中国語](docs/guides/zh-CN/README.md)） · [プライバシー（英語）](docs/guides/en/privacy.md) |
| **開発者向け** | [ドキュメント一覧](docs/README.md) · [アーキテクチャ概要](docs/architecture/overview.md) · [製品スコープ](docs/product/README.md) · [AI 設計](docs/ai-runtime/README.md) · [開発ガイド](docs/development/README.md) · [ロードマップ](docs/roadmap/README.md) |

## コントリビューション

コントリビューションを歓迎します。はじめに [CONTRIBUTING.md](CONTRIBUTING.md)（[簡体字中国語](CONTRIBUTING.zh-CN.md)）を読み、[行動規範](CODE_OF_CONDUCT.md)（[簡体字中国語](CODE_OF_CONDUCT.zh-CN.md)）を遵守してください。セキュリティ上の問題を報告する場合は [SECURITY.md](SECURITY.md) に従い非公開でご連絡ください。

## コントリビューター

MailX に貢献してくださったすべての皆さまに感謝します！

<a href="https://github.com/GuqierMcl/MailX/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=GuqierMcl/MailX" alt="MailX コントリビューター" />
</a>

## Star History

<a href="https://www.star-history.com/#GuqierMcl/MailX&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=GuqierMcl/MailX&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=GuqierMcl/MailX&type=Date" />
    <img alt="MailX Star History" src="https://api.star-history.com/svg?repos=GuqierMcl/MailX&type=Date" />
  </picture>
</a>

## ライセンス

MailX は [Apache License 2.0](LICENSE) の下で公開されています。

Copyright 2026 GuqierMcl and MailX contributors.
