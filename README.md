<div align="center">

<img src="branding/logo.svg" alt="MailX logo" width="112" />

# MailX

The local-first, AI-native email client—lightweight, fast, and built to unite all your inboxes effortlessly.

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue?style=flat-square&labelColor=1f1f22)](LICENSE)
[![Release](https://img.shields.io/github/v/release/GuqierMcl/MailX?include_prereleases&sort=semver&style=flat-square&labelColor=1f1f22)](https://github.com/GuqierMcl/MailX/releases)
[![Platform: Windows | macOS | Linux | Docker](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Docker-lightgrey?style=flat-square&labelColor=1f1f22)](https://github.com/GuqierMcl/MailX/releases)
<br />
[![QQ Group: 1138217299](https://img.shields.io/badge/QQ%20Group-1138217299-EB1923?style=flat-square&labelColor=1f1f22&logo=qq&logoColor=white)](https://qm.qq.com/cgi-bin/qm/qr?k=JfCPgFID_a8pNhHt0PzKquApQippCvja&jump_from=webapi&authKey=KOzWMJX8g6iKKoSgEgH45G/JN0qgKW7bV8xAlxIugNcCjFHvV9oYyBrDXG09Wa2n)
[![Discord: Join](https://img.shields.io/badge/Discord-Join-5865F2?style=flat-square&labelColor=1f1f22&logo=discord&logoColor=white)](https://discord.gg/QqDvZ4yDGV)
[![LINUX DO: Community](https://img.shields.io/badge/LINUX%20DO-Community-1C7ED6?style=flat-square&labelColor=1f1f22)](https://linux.do/t/topic/3360423/1)
<br />
[![AtomGit](https://atomgit.com/GuqierMcl/MailX/star/new_badge.svg)](https://atomgit.com/GuqierMcl/MailX)

English | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | [日本語](README.ja.md)

[Website](https://mailxapp.com/en/) · [Docs](https://mailxapp.com/en/docs/) · [Releases](https://github.com/GuqierMcl/MailX/releases)

</div>

<img src="docs/assets/screenshots/en/inbox-light.webp" alt="MailX main window (light)" width="860">

<img src="docs/assets/screenshots/en/inbox-dark.webp" alt="MailX main window (dark)" width="860">

## Features

### Unified Inbox & Reliable Sending

- **Every account, one inbox** — Add as many mailboxes as you like and read them together. Gmail, iCloud, Outlook, Microsoft 365, self-hosted Exchange, QQ Mail, and 163 work out of the box; any other IMAP/SMTP server can be added manually. POP3 mailboxes can be added manually too, receive-only or with their own outgoing server.
- **Fast and light** — Built on a Rust core and the system WebView, with no bundled browser engine. MailX opens straight into locally cached mail without waiting on the network.
- **Writing and sending you can trust** — A dedicated composer window supports rich text, attachments, pasted screenshots, and continuous draft saving. Sends go through a queue with optional undo, automatic retries for eligible failures, and protection against resending mail the server may already have accepted.
- **At home on your desktop** — IMAP IDLE for prompt inbox updates, new-mail notifications, an unread badge on the app icon, background operation, launch at login, in-app updates, light/dark themes, and Simplified Chinese, English, Traditional Chinese, and Japanese interfaces.

### Built-in AI & Translation

- **AI native** — The built-in assistant finds what needs a reply across all accounts, drafts responses, and helps tidy your inbox. It explains its actions, cites source messages, and asks before making changes—or you can connect your own tools via the local MCP server.
- **Translate in place** — Translate messages without disturbing their layout, either out of the box or with your own DeepL, Microsoft, or Google key. Nothing is sent until you agree.

### Local-First & Safe Reading

- **Local first** — Mail, drafts, and attachments live on your computer, with local full-text search and zero MailX accounts, cloud relays, or telemetry.
- **Safe reading** — Message bodies render in an isolated sandbox that cannot reach the app, and remote images stay blocked until you allow them.

## Screenshots

**Reading**

| Light | Dark |
| :---: | :---: |
| <img src="docs/assets/screenshots/en/reading-light.webp" alt="Reading a message (light)" width="430"> | <img src="docs/assets/screenshots/en/reading-dark.webp" alt="Reading a message (dark)" width="430"> |

**Now**

| Light | Dark |
| :---: | :---: |
| <img src="docs/assets/screenshots/en/now-light.webp" alt="The Now page (light)" width="430"> | <img src="docs/assets/screenshots/en/now-dark.webp" alt="The Now page (dark)" width="430"> |

**Assistant conversation**

| Light | Dark |
| :---: | :---: |
| <img src="docs/assets/screenshots/en/chat-light.webp" alt="An assistant conversation (light)" width="430"> | <img src="docs/assets/screenshots/en/chat-dark.webp" alt="An assistant conversation (dark)" width="430"> |

**Composing, with AI rewriting**

| Light | Dark |
| :---: | :---: |
| <img src="docs/assets/screenshots/en/compose-light.webp" alt="The composer window (light)" width="430"> | <img src="docs/assets/screenshots/en/compose-dark.webp" alt="The composer window (dark)" width="430"> |

## Supported Mailboxes

MailX includes dedicated setup entries for these services, with server settings filled in automatically:

- **Browser sign-in (OAuth):** Outlook, Microsoft 365 (Global & China operated by 21Vianet)
- **Password / app-specific password / authorization code:** Gmail, iCloud Mail, Exchange (self-hosted), QQ Mail, 163 Mail, 126 Mail, Yeah Mail, LINUX DO Mail, 139 Mail, 189 Mail, Sina Free Mail, Feishu Mail, Lark Mail, Alibaba Cloud Mail, Alibaba Mail (Enterprise), Yahoo Mail, Yandex Mail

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

Gmail · iCloud Mail · Outlook · Microsoft 365 · Exchange (self-hosted) · QQ Mail · 163 Mail · 126 Mail · Yeah Mail · LINUX DO Mail · 139 Mail · 189 Mail · Sina Free Mail · Feishu Mail · Lark Mail · Alibaba Cloud Mail · Alibaba Mail (Enterprise) · Yahoo Mail · Yandex Mail

Mailboxes that are not on this list but support IMAP and SMTP can still be added by entering their server settings by hand. Setup details and requirements for each service are in the [account setup guide](docs/guides/README.md).

<sub>Provider names and logos are trademarks of their respective owners and are shown only to identify the service.</sub>

## Download

Published builds are on the [Releases](https://github.com/GuqierMcl/MailX/releases) page:

| Platform | File |
| --- | --- |
| macOS (Apple silicon) | `MailX_<version>_macos-arm64.dmg` |
| macOS (Intel) | `MailX_<version>_macos-x64.dmg` |
| Windows (x64) | `MailX_<version>_windows-x64-setup.exe` |
| Windows (ARM64) | `MailX_<version>_windows-arm64-setup.exe` |
| Linux (x64) | `.AppImage`, `.deb` or `.rpm` (`linux-x64`) |
| Linux (ARM64) | `.AppImage`, `.deb` or `.rpm` (`linux-arm64`) |

Check each release for available Windows ARM64 and Linux packages. macOS builds require macOS 11 or later. Linux x64 and ARM64 packages require Ubuntu 22.04, Debian 12, Deepin 23, openKylin 2.0, or later (`glibc 2.35+`).

The macOS build is signed with a Developer ID and notarized, so it opens normally after download. The Windows and Linux builds are not code-signed yet, so your system may block the first launch; the install notes in each release explain how to open them. The macOS, Windows and AppImage builds can update themselves from within the app. These builds have not been verified on every platform yet.

### Homebrew (macOS)

Install the notarized macOS app with [Homebrew](https://brew.sh/) on Apple silicon or Intel:

```sh
brew install --cask mailx
```

For account setup, sending, MCP and upgrade precautions, see the [getting started guide](docs/guides/README.md).

### Build from source

Prerequisites:

- [Bun](https://bun.sh/), using the version pinned in [package.json](package.json)
- Rust via rustup, which installs the toolchain pinned in [rust-toolchain.toml](rust-toolchain.toml)
- [Tauri platform dependencies](https://v2.tauri.app/start/prerequisites/)

```sh
bun install --frozen-lockfile
bun run desktop:dev           # run the desktop app in development mode
bun run desktop:dev:isolated  # same, with its own data, passwords and app identity
# Build unsigned local installers without the project's updater signing key
bun tauri build --config '{"bundle":{"createUpdaterArtifacts":false}}'
bun run check                 # run version, i18n, generated types, typecheck, lint, test, build and Rust checks
```

See [docs/development/README.md](docs/development/README.md) for the full list of commands.

## Self-host MailX Server

Run your personal MailX workspace continuously on your own server or NAS, access the same unified inbox from any browser, and share mailbox settings with Desktop via end-to-end encrypted sync.

Download [`compose.yml`](compose.yml) into a dedicated folder and start in one step (in mainland China, set `MAILX_IMAGE=docker.cnb.cool/nieex/mailx/mailx-server:latest` in `.env` for faster pulls):

```sh
curl -fsSLO https://raw.githubusercontent.com/GuqierMcl/MailX/main/compose.yml
docker compose up -d
```

Open `http://localhost:8080` in your browser to create the owner account. For HTTPS reverse proxies, NAS permissions, server attachment exports, remote MCP, and backups, see the [Self-hosting guide](https://mailxapp.com/en/docs/self-hosting/) ([markdown source](docs/guides/en/self-hosting.md)); for server architecture and running from source, see [`server/README.md`](server/README.md).

## Privacy & Data

| Data | Where it lives or goes | Control |
| --- | --- | --- |
| Mail, drafts & attachments | Local database & files (unencrypted cache) | No MailX account, cloud relay, or telemetry |
| Passwords & API keys | System keychain (Keychain / Credential Manager / Secret Service) | Never displayed back in the app |
| Self-hosted notifications | Webhooks, Feishu group bots, Bark, ntfy, Telegram bots and WeCom group bots can receive a new mail count and fixed text. Webhooks also receive an event type and a random delivery ID | Off by default. Select mailboxes and enable each destination. Tests send a sample. Delivery continues after sign-out. Follows the app default proxy |
| Browser push on a self-hosted server | The browser’s push service receives a signed request with an encrypted count, alert type and random ID. It can observe the outgoing address, timing and size and learns the workspace’s main HTTPS address | Opt in per session and mailbox. Optional verification alerts may require fetching message content and reveal login activity on a locked device |
| Mail connections & updates | Your mail servers (including Microsoft identity `login.microsoftonline.com` and Microsoft Graph `graph.microsoft.com` over HTTPS for Outlook / Microsoft 365, Microsoft 21Vianet China endpoints `login.partner.microsoftonline.cn`, `microsoftgraph.chinacloudapi.cn`, `partner.outlook.cn`, and `smtp.partner.outlook.cn` when you select Microsoft 365 China operated by 21Vianet, Google OAuth `accounts.google.com` / `oauth2.googleapis.com` over HTTPS when using your own Desktop OAuth client for Gmail on desktop, plus sync, send, on-demand reading including connecting ahead of time when you point at or read a message, and optional recent inbox prefetch on desktop and self-hosted web); GitHub (default) or CNB mirror (launch & hourly update checks, with automatic fallback when unreachable; plus a handshake-only check to GitHub when you run the manual connectivity test in Network or Sync & Backup settings); on a self-hosted server, the server process checks GitHub (default) or CNB for a newer version and only announces it (on by default; you can turn checks off in **Settings → Server**) | Application default and per-account / per-feature SOCKS5/HTTP proxy (no direct fallback); prefetch and auto-download can be disabled, the update source can be switched in About, and the owner can turn off server update checks in Settings |
| Remote images & avatars | External image hosts; Gravatar (sender address hash) and DuckDuckGo / Google (non-personal sender domain icon) for sender avatars | Remote images ask first; avatar lookups are on by default and can be turned off in Settings |
| OpenPGP key lookup | The address's own mail domain and keys.openpgp.org (the address looked up) | Only when you search; uses the chosen account's proxy |
| Translation | Your chosen translation service (subject & body text only) | Sent only after you agree; saved translations stay local |
| End-to-end encrypted config sync & backup | Your chosen storage backend (WebDAV / S3 / GitHub Gist / Gitee / Gitea / GitLab / CNB) or local `.mailxbak` file | Off by default; encrypted on-device before upload; mail bodies, drafts, and OAuth tokens never sync; non-OAuth passwords & API keys are opt-in (off by default); optional desktop GitHub CLI (`gh`) reuse without storing tokens; dedicated proxy never falls back to direct |
| AI assistant & summaries | Your configured model provider (or local Ollama) | Sent only after first-time consent; attachments & image contents are never sent |
| Local MCP server | Connected local MCP clients | Off by default; disabling revokes access; Trash permission is also off by default (requires a confirmation dialog to enable; moves to Trash only, never empties Trash or permanently deletes mail, and resets when MCP turns off) |

- **Mail you send carries its own images.** Pictures inserted into the body travel inside the message; displaying them does not require downloading from an external image server.
- **AI details:** After consent, your prompt along with the text, subject, sender, recipients, date, and attachment names of involved mail or drafts are sent to the provider you configured (scoped to the mailboxes you allow). Opening AI settings also fetches a public model catalog from [models.dev](https://models.dev). Chats and summaries stay on this computer, and consent can be withdrawn in Settings.
- **MCP details:** Enabling MCP grants connected local clients access to all accounts, draft management, local file attachments, attachment export, and direct sending without per-message confirmation (a client may forward mail content to its AI provider). Moving mail to Trash stays off by default, requires a separate confirmation dialog, never allows emptying Trash or permanent deletion, and clears automatically when the MCP server is turned off.

On a self-hosted server, MailX stores mail, settings and encrypted mailbox credentials on the instance disk. The owner manages sign-in, network access and backups. By default the server reads the MailX release manifest to announce available versions. It uses a separate connection from mailbox accounts. Turn checks off in **Settings → Server**. See the [privacy guide](docs/guides/en/privacy.md) for the full breakdown.

## Known Limitations

- Archive is local to this computer. Moving messages to arbitrary server folders and synchronizing local drafts to the server are not implemented, and local sent copies do not upload.
- Initial synchronization starts with a fixed 30-day window and fills up to the newest 1,000 messages per folder per round, retaining previously cached messages. Search covers local content; unopened message bodies may be missing from results, and attachments are searched by name, not by their contents.
- Browser sign-in for Gmail and other providers is planned. Self-hosted Web deployments run as a single instance with local storage.

## Documentation

Design and development documentation is written in Chinese; the user guide, contributing, security, and conduct documents are available in both English and Chinese.

| Audience | Documents |
| --- | --- |
| **Users** | [Online docs](https://mailxapp.com/en/docs/) · [Getting started](docs/guides/README.md) ([简体中文](docs/guides/zh-CN/README.md)) · [Privacy](docs/guides/en/privacy.md) |
| **Contributors** | [Documentation index](docs/README.md) · [Architecture overview](docs/architecture/overview.md) · [Product scope](docs/product/README.md) · [AI design](docs/ai-runtime/README.md) · [Development guide](docs/development/README.md) · [Roadmap](docs/roadmap/README.md) |

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first; all participants are expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md). To report a security issue, follow [SECURITY.md](SECURITY.md) and report it privately.

## Contributors

Thanks to everyone who has contributed to MailX!

<a href="https://github.com/GuqierMcl/MailX/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=GuqierMcl/MailX" alt="MailX contributors" />
</a>

## Star History

<a href="https://www.star-history.com/#GuqierMcl/MailX&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=GuqierMcl/MailX&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=GuqierMcl/MailX&type=Date" />
    <img alt="MailX Star History" src="https://api.star-history.com/svg?repos=GuqierMcl/MailX&type=Date" />
  </picture>
</a>

## License

MailX is licensed under the [Apache License 2.0](LICENSE).

Copyright 2026 GuqierMcl and MailX contributors.
