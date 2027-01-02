---
title: Privacy
description: What MailX keeps on your computer, what it connects to, and when it sends anything.
sidebar:
  order: 90
---

MailX has no mail server of its own. The desktop app stores mail and passwords on your own computer. MailX collects no usage data.

## Kept on your computer

- **Mail**: message lists, downloaded messages, drafts and attachments are stored locally. MailX does not encrypt these files itself, so protect your computer with a password. A POP3 mailbox downloads every message whole; whether the server keeps its copy is up to the setting you choose, and deleting the server copy leaves this device's copy in place.
- **Attachments you open or copy directly**: when you open a non-image attachment with the system default app or copy an attachment to the clipboard on desktop, MailX writes a temporary copy inside `opened-attachments` in its own data folder (leaving your download folder untouched). Regular copies are automatically removed 30 days after the last open or copy. Attachments from encrypted messages require confirmation first, are saved as **decrypted plaintext** (with clipboard history exclusion requested when copying), and are automatically removed after 24 hours. MailX does not encrypt these temporary files itself, so protect your computer with a password and enable disk encryption where available.
- **Passwords and keys**: kept in the system's own password store (macOS Keychain, Windows Credential Manager or the Secret Service on Linux) and never shown again.
- **AI chats, email summaries and translations**: stored locally.

Verification codes are recognized locally. Automatically copying incoming codes is off by default; enabling it replaces the system clipboard. Clipboard history and other apps with clipboard access may retain the text. Cross-device clipboard tools handle transmission and storage under their own settings and privacy policies. MailX does not connect directly to keyboard services or revoke copies on other devices.

## What MailX connects to

| Connection | When | What is sent |
| --- | --- | --- |
| Your mail provider | Signing in, receiving and sending mail, downloading recent inbox messages if enabled, and connecting ahead of time when you point at a message that is not downloaded yet or read a message (sign-in only, no mail is downloaded) | Your sign-in details and your mail |
| Microsoft sign-in and mail service | Adding an Outlook or Microsoft 365 account (Global, or China operated by 21Vianet), staying signed in, syncing or sending mail, and connecting ahead of time when you point at a message that is not downloaded yet or read a message (only the connection is opened, nothing is sent) | Sign-in details and your mail (directly to Microsoft's global service `login.microsoftonline.com` / `graph.microsoft.com` or, when selected, 21Vianet's China service `login.partner.microsoftonline.cn` / `microsoftgraph.chinacloudapi.cn` / `partner.outlook.cn` / `smtp.partner.outlook.cn`; your password is typed only in the browser, and any optional client secret and sign-in tokens stay in this computer's password store and are never uploaded by end-to-end encrypted settings sync) |
| Google sign-in service (desktop, optional) | Only when you choose to sign in to Gmail on desktop with your own Google Cloud OAuth client, and when keeping that sign-in active | Sign-in authorization details (your password is typed only in the browser; your client secret and sign-in tokens stay in this computer's password store and are never uploaded by end-to-end encrypted settings sync) |
| GitHub or CNB | On desktop, checking for and downloading updates at launch and while running (GitHub by default, or CNB if selected under Settings → About; falls back to the other source if unreachable; automatic download can be turned off). On a self-hosted MailX Server, the server checks for a new version at startup and while running (on by default; it only reads the release manifest and never downloads or installs; you can turn checks off in **Settings → Server**). Also running a connectivity check to GitHub only when you click the test button in Settings → Network or Settings → Sync & Backup | No mail content or account data |
| A translation service | After you agree to and use translation | The subject and text of the message |
| The AI provider you add | After you agree to and use AI | See below |
| models.dev | Opening AI settings | Downloads the public list of AI providers and models and their icons; no mail content or keys |
| Pictures in mail | Asks first by default (can always allow specific senders, domains, or all) | A request to the website that hosts the picture |
| Sender avatars | On by default (can be turned off under Settings → Privacy & Security) | A hash of the sender's address to Gravatar; the sender's domain to DuckDuckGo or Google |
| End-to-end encrypted settings sync (optional) | Only after you configure it under Settings → Sync & Backup | Sends end-to-end encrypted configuration, account order and folder preferences, contacts, signatures, templates, categories, tags, rules, and OpenPGP public keys only to the storage you choose (WebDAV, S3, GitHub Gist, Gitee, Gitea, GitLab, or CNB); on desktop, GitHub Gist can optionally reuse your local GitHub CLI (`gh`) sign-in without saving a token. Mail content, drafts, AI chat history, and OAuth tokens are never uploaded; non-OAuth passwords, API keys, and OpenPGP personal secret keys stay off by default |
| OpenPGP key lookup | Only when you search in Settings › Mail Encryption | The address you look up, to its own mail domain and to keys.openpgp.org |

## What AI sends

MailX asks before the first use. After that, to do what you ask, it sends what you type and, from the mail or drafts involved, the text, subject, sender, recipients, date and attachment names. The assistant searches and reads mail to answer you, so several messages may be involved; in Settings you choose which mailboxes it may read. The contents of attachments and pictures are not sent.

If you turn on summarizing emails as you open them, or always summarize certain senders, that mail is sent when you open it. Both are off by default.

With a model that runs on your computer, such as Ollama, mail goes only to that model. Magpie also runs locally, but it may forward requests to the upstream services you configured, so those requests may leave your computer. You can take back your agreement at any time in Settings.

Each mail account can have its own proxy. If the proxy cannot be reached, MailX stops; it never quietly connects without it.

Read and star state on a POP3 mailbox stays on this computer and is not written back to your provider, so other devices will not see those changes. If you turn off encryption for a POP3 account, the receiving password and the full messages it downloads travel in plain text, and MailX asks you to confirm that when you add or edit the connection.

## Letting other AI tools use your mail

MailX can let other AI tools on this computer read and handle your mail. This is off by default. Once on, connected tools can access all accounts, manage drafts, add and export attachments, and send mail directly without asking for each message; they may pass mail content to their own AI provider. Moving received mail to Trash is also off by default and requires a separate confirmation dialog; even when enabled, connected tools can only move messages outside Trash into each account’s Trash folder and can never empty Trash or permanently delete mail. You can turn off either permission in Settings at any time (turning off MCP also clears the Trash permission so re-enabling requires confirming again).

## When you self-host MailX Server

External notifications are off by default. Your selected Webhook, Feishu group bot, Bark gateway, ntfy service, Telegram bot or WeCom group bot receives the text rendered from your template. Include `{{count}}` to show the eligible new mail count. Webhooks also receive the count, an event type and a random delivery ID. Services see the outgoing IP address and request time and may retain messages. Subscribers with access to the ntfy topic and chat members can read alerts and Bark devices may show them on a lock screen. MailX encrypts full addresses, chat IDs, device keys and bot credentials in the instance authentication database. Plain HTTP can expose addresses, credentials and text. Tests send one sample to the saved destination. Delivery continues after you close the page or sign out. A request in progress may finish after you disable the destination.

External notifications and browser push follow the app default route in **Settings → Network**. With a custom proxy, receivers see the proxy’s outgoing address, and the proxy sees the destination hostname and connection time. Allowed private destinations are always reached directly. A proxy failure never falls back to a direct connection.

Browser push is off by default. When you opt in, your browser contacts its push service. The instance encrypts the endpoint, subscription keys and private signing key at rest. It sends signed requests to the endpoint. The service can see request timing, size, lifetime and the outgoing IP address. It also learns the workspace’s main HTTPS address so it can contact the operator about delivery problems. Without a main address, MailX uses the HTTPS address where that browser registered. By default the encrypted payload contains the protocol version, alert type, count and random display ID. Signing out, session expiry and revocation stop new requests for that login and site.

With **Alert only** or **Show code**, the instance may fetch candidate messages from your mailbox and check them locally. Only browsers authorized to show codes can receive a code and expiry time in an encrypted single-message alert. The six external channels receive no recognition results. Lock screens, notification history and paired devices can expose the code. Copying overwrites the clipboard and clipboard history or sync tools may retain a copy.

**Off** keeps your permission. Select **Revoke permission** under **Verification codes** or revoke the subscription to withdraw it. Turning off **Show notification contents** clears verification permissions on all devices. Pushes already submitted may still arrive. Existing notifications and clipboard contents cannot be recalled remotely.

The instance stores the owner's mail, drafts, attachments and settings on disk. It encrypts mailbox credentials in a vault. Protect the storage containing message bodies and attachments, the master key and full backups. Mailbox device authorization connects to your mail provider.

Use your email address and password for local sign-in. When you enable two-factor authentication (TOTP), your browser generates the QR code locally. The server encrypts the authenticator key and stores hashes of your password and recovery codes. Linking OIDC takes you to the identity provider you choose. The server exchanges an authorization code with the provider, verifies the ID token, stores the bound issuer and subject, and encrypts any client secret.

Your browser uses a cookie to keep you signed in. Sessions last 12 hours after setup or sign-in through an identity provider. Local sign-in defaults to 12 hours, with an optional 30-day session. Activity never extends the expiry time. The 30-day option also works over HTTP, where passwords, verification codes, and cookies can be intercepted. **Settings → Account & Security** shows when your session expires. Verify your local credentials there to sign out other browsers.

The instance stores sign-in time, method, full source IP, browser and operating system categories, device type, last activity, expiry and optional session name in its authentication database. The IP depends on the trusted proxy configuration. Browser details are estimates. MailX keeps sign-in history for 90 days, including grouped failures and session endings, which can include the session name. Sign-ins from before the feature was installed are omitted. If an existing session ends after the upgrade, its record uses the IP collected at sign-in, when available. The history omits raw user-agent strings, passwords, verification codes and session credentials. In-app alerts use a per-session delivery position. No device fingerprint, location lookup or external notification service is used. Protect backups containing these records.

The server makes mailbox, image, translation and AI connections for the browser workspace. It also checks MailX release addresses (GitHub first, falling back to CNB) to announce new versions; it only reads the release manifest, never uses mailbox credentials or account proxies, and you can turn checks off in **Settings → Server**. Optional remote MCP clients can access mail tools once the owner enables both remote access and tool permissions. If you enable token introspection, the server sends the access token for validation and the separate introspection client credentials to the provider's introspection endpoint. The instance's private-network exceptions and proxy settings govern outgoing connections. See [Self-hosting](/en/docs/self-hosting/) for setup and backup details.

When you enable attachment exports, the server saves selected attachments as ordinary files in the folder you specify. File and folder permissions control who can read them. If you use a network share, check its permissions too. The instance keeps original attachment names, saved names, relative folders, source identifiers, checksums and job records. Setting locations aside or hiding tasks keeps the files in place. Deleting messages leaves these files in place. Protect and back up the export folder separately.
