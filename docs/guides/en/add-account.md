---
title: Add an account
description: Connect your personal or work mailboxes to MailX and manage existing accounts.
---

You do not need a MailX account. Just add the email accounts you already use.

## Add your first mailbox

1. On first launch, MailX opens a welcome guide — click **Get started** (you can add more accounts anytime from **Accounts** in the sidebar, or reopen the guide under **Settings → About**).
2. Choose your email provider.
3. Follow the sign-in prompt or enter your email address and client password, and optionally click **Test login** to verify the connection.
4. Give the mailbox a name, icon and color tag, then click **Finish**. MailX starts syncing in the background right away and lets you optionally connect an AI model or skip straight to your mail.

:::tip[Why can't I use my regular webmail password?]
To protect your account, providers like Gmail, iCloud, QQ and 163 require a separate **app password** or **authorization code** for desktop mail apps. It is only used for sending and receiving mail, separate from your main password, and can be replaced anytime.
:::

## Provider setup guides

Open your provider below to see how to get your sign-in details:

<details>
<summary><strong>Outlook / Microsoft 365 (including China operated by 21Vianet; browser sign-in or existing token)</strong></summary>

- Choose **Outlook** for a personal `@outlook.com`, `@hotmail.com` or `@live.com` address.
- Choose **Microsoft 365** for a work or school address. Under **Cloud environment** at the top of the setup step, keep **Global (default)** for standard Microsoft 365, or switch to **China (operated by 21Vianet)** if your organization's mailbox is hosted on Microsoft 365 operated by 21Vianet in China (`login.partner.microsoftonline.cn` / `partner.outlook.cn`).

Two sign-in methods are available at the top of the setup step on both desktop and self-hosted web:

**Option 1: Browser sign-in (recommended)**

- **Global (default)**: click **Sign in in browser**, finish signing in on Microsoft's page, then return to MailX, give the mailbox a name and click **Done**. You do not need to enable extra client toggles in Outlook web settings, and personal vs. work/school accounts are recognized automatically; new accounts follow MailX's application default network setting (including your system proxy).
- **China (operated by 21Vianet)**: because 21Vianet operates an independent directory from global Microsoft 365, enter an **Application (client) ID** registered in `portal.azure.cn`:
  1. Open `portal.azure.cn` → **Microsoft Entra ID → App registrations → New registration**, choose organizational directory accounts, and under **Mobile and desktop applications** add redirect addresses `http://localhost` and `http://127.0.0.1` (optionally also add custom redirect address `mailx://oauth/callback` for mobile browser sign-in, and turn on **Allow public client flows** under **Authentication** if you want to sign in with a one-time device code on self-hosted web or mobile).
  2. Under **API permissions → Add a permission → Microsoft Graph → Delegated permissions**, select `User.Read`, `Mail.ReadWrite`, `Mail.Send`, and `offline_access` (grant admin consent if required by your organization).
  3. Copy the **Application (client) ID** from the **Overview** page into MailX (for single-tenant apps, also enter your tenant ID or domain; leave blank for `organizations`; public clients need no Client Secret), then click **Sign in in browser**. When synced to another device with end-to-end encrypted settings sync, a public-client account can click **Sign in again** directly without re-entering the Client ID or tenant, or click **Change client** to update it.

If MailX cannot open the mailbox:

- For a personal Outlook account, make sure the Microsoft account has an active Outlook mailbox and check `account.live.com/activity` in case a recent sign-in needs confirmation.
- If you use a proxy or VPN, make sure your network can reach the selected cloud's Microsoft sign-in and mail services.
- For a work or school account, ask your organization's administrator to approve the app's mail access.

**Option 2: Existing OAuth token (single account or batch import)**

If you are migrating existing Microsoft credentials (`Client ID` and `Refresh Token`), switch to **Existing OAuth token** at the top (select **China (operated by 21Vianet)** above first for 21Vianet mailboxes):

- **Single account**: enter the email address, Client ID, and Refresh Token (or paste a full credential line such as `email----ClientID----RefreshToken` to auto-fill; any plaintext password column is discarded automatically). Expand **Advanced settings** if you need to choose a specific connection mode, enter a confidential Client Secret, or specify a single-tenant domain/ID.
- **Batch import**: click **Batch import…** at the top right (or paste multiple lines into a single field and click the switch banner). Paste lines or load a `.txt` file (up to 256 KB and 50 accounts per batch); column order is detected automatically and any plaintext password columns are stripped immediately. You can optionally assign all imported accounts to an existing or new Profile.
- **Read-only or receive-only tokens**: if a token only grants receive permissions (without sending or server writeback), MailX still lets you add and read the mailbox while clearly labeling the limitation and omitting it from the composer sender list.
- **Update token**: if an imported token expires, is revoked, or needs to be entered on another device after encrypted settings sync, click **Update token** at the bottom of the account page to replace the refresh token or Client ID in place (preserving the account's Global or China 21Vianet cloud environment) while keeping your local mail, archives, and rules.

</details>

<details>
<summary><strong>Gmail</strong></summary>

Both personal `@gmail.com` / `@googlemail.com` addresses and custom-domain work or school mailboxes hosted on Google Workspace can use the **Gmail** entry. On desktop, you can choose between two sign-in methods at the top of the setup step:

**Option 1: App password (fastest; works on both desktop and self-hosted web)**

1. Turn on [2-Step Verification](https://support.google.com/accounts/answer/185839) for your Google Account.
2. Create a 16-character password on Google's [App passwords](https://support.google.com/accounts/answer/185833) page.
3. Choose **Gmail** in MailX, enter your full email address and paste that password (without spaces). If the outgoing connection cannot connect on the default port `465`, open **Advanced settings** and switch the outgoing port to `587` with its matching security option.

Changing your Google Account password turns off existing app passwords; generate a new one and update it in MailX.

**Option 2: Browser sign-in with your own Google Cloud OAuth client (desktop app only)**

If you use Advanced Protection, security-key-only 2-Step Verification, or a work/school account whose organization disables app passwords, switch to **Browser sign-in (Custom OAuth)** in the desktop app:

1. Open Google Cloud Console, create or select a project, and configure the **OAuth consent screen**: choose **Internal** for a Google Workspace organization account, or **External** for a personal `@gmail.com` account.
2. Personal External projects start in **Testing** status, where Google expires sign-ins every 7 days. Click **Publish App** on the OAuth consent screen to keep sign-in active (no Google verification review is needed for personal use — click **Advanced → Go to app** once during your first sign-in).
3. Under **Credentials → Create credentials → OAuth client ID**, select Application type **Desktop app** (not Web application).
4. Download the JSON file and click **Import client_secret.json** in MailX (or paste the Client ID and Client Secret directly), then click **Sign in in browser** to finish.

Later, you can click **Sign in again** in account settings without re-entering your client credentials, or click **Change client** to switch to a different Google Cloud client while keeping your local mail, archives, and rules. Your client secret stays in this computer's password store and is never uploaded by settings sync.

If Gmail opens in your browser but MailX cannot connect or suddenly stops syncing, your proxy node is likely blocking mail ports (`993` / `465` / `587`) or routing them directly—see [Troubleshooting & FAQ](/en/docs/troubleshooting/#gmail-opens-in-my-browser-so-why-cant-mailx-connect-or-why-did-syncing-suddenly-stop).

</details>

<details>
<summary><strong>iCloud Mail</strong></summary>

1. Make sure you have an `@icloud.com`, `@me.com` or `@mac.com` address and two-factor authentication turned on for your Apple Account.
2. Visit `account.apple.com` and create an app-specific password under **Sign-In and Security → App-Specific Passwords**.
3. Choose **iCloud** in MailX and enter your iCloud Mail address and that password.

Changing or resetting your Apple Account password revokes app-specific passwords; create a new one and update it in MailX.

</details>

<details>
<summary><strong>LINUX DO Mail</strong></summary>

1. Make sure your `@linux.do` mailbox is active and you can sign in on `webmail.linux.do`.
2. Choose **LINUX DO Mail** in MailX and enter your full `@linux.do` address and mailbox password (or an app-specific password if two-factor authentication is enabled; not your forum login password).
3. MailX fills in `mail.linux.do` (`993` IMAP / `465` SMTP, implicit TLS). If your network blocks port `465`, open **Advanced settings** and switch SMTP to port `587` with `STARTTLS`.

</details>

<details>
<summary><strong>QQ Mail, 163 / 126 / Yeah / 139 Mail</strong></summary>

1. Sign in to your provider's webmail in a browser and open its settings.
2. Turn on email client access and generate an **authorization code**.
3. Choose the provider in MailX, enter your full email address and paste the authorization code as the password.

</details>

<details>
<summary><strong>189 Mail</strong></summary>

1. Sign in to 189 Mail webmail and confirm IMAP/SMTP is enabled.
2. Open **Settings → Security → Generate client-specific password**. Scan the QR code with the phone bound to the mailbox (turn off Wi-Fi and use mobile data), enter a purpose, then copy the password. It is shown only once; you can disable it later in the same place.
3. Choose **189 Mail** in MailX and enter your full `@189.cn` address and that client-specific password. To use another login name, edit the IMAP and SMTP usernames separately in **Advanced settings**. China Telecom enterprise mailboxes need **Manual setup**.

</details>

<details>
<summary><strong>Sina Mail</strong></summary>

Choose **Sina Free Mail** for a free `@sina.com` or `@sina.cn` address. In Sina webmail, [turn on client access and generate an authorization code](https://help.sina.com.cn/comquestiondetail/view/1566/) (both steps are needed), then enter your address and code in MailX. For Sina VIP mailboxes, use **Manual setup**.

</details>

<details>
<summary><strong>Feishu Mail / Lark Mail</strong></summary>

If Feishu or Lark hosts your company mailbox, choose **Feishu Mail (China)** or **Lark Mail (International)** even if your address uses your company's domain:

1. Ask your administrator to allow third-party mail clients.
2. In the Feishu or Lark desktop app, open **Settings → Mail → Third-party email client login** and generate a device-specific password.
3. Enter your full member email address and that password in MailX.

</details>

<details>
<summary><strong>Alibaba Cloud Mail / Alibaba Mail (Enterprise)</strong></summary>

Choose **Alibaba Cloud Mail** for an `@aliyun.com` address, or **Alibaba Mail (Enterprise)** for a custom organization domain hosted by Alibaba Mail:

1. Sign in to webmail (`mail.aliyun.com` or `qiye.aliyun.com`) and make sure client access is enabled (for enterprise accounts, your administrator must allow third-party mail clients).
2. If **third-party client security password** is turned on or enforced, open **Settings → Account & Security → Account Security** in webmail and generate a 16-character security password.
3. Enter your full email address and password in MailX (use the 16-character security password when enabled). If your enterprise tenant uses Hong Kong, Singapore, or legacy `mxhichina.com` servers, update the hosts in **Advanced settings**.

</details>

<details>
<summary><strong>Yahoo Mail (International)</strong></summary>

Supports `@yahoo.com`, `@ymail.com`, `@rocketmail.com`, `@myyahoo.com` and international regional Yahoo domains (excludes Yahoo! JAPAN, which uses separate servers):

1. Open [Yahoo Account Security](https://login.yahoo.com/account/security) in a regular browser window (avoid private browsing) and turn on two-step verification.
2. Under **App passwords**, generate a 16-character app password.
3. Enter your full email address and that 16-character app password in MailX, rather than your regular password. For Yahoo! JAPAN (`@yahoo.co.jp` / `@ymail.ne.jp`), choose **Manual setup** instead.

</details>

<details>
<summary><strong>Yandex Mail / Yandex 360</strong></summary>

Supports personal `@yandex.com`, `@yandex.ru`, `@ya.ru` addresses as well as custom organization domains hosted on Yandex 360:

1. Sign in to Yandex Mail webmail (`mail.yandex.com`), open **Settings → Email clients**, enable external client access and app passwords, and save.
2. Turn on two-factor authentication in Yandex ID, then open **Security → App passwords** and create a 16-character password for **Mail** (changing your main password revokes existing app passwords).
3. Enter your full email address and that app password in MailX. If you need `imap.ya.ru` or another Yandex host, update it in **Advanced settings**.

</details>

<details>
<summary><strong>Exchange (self-hosted)</strong></summary>

For a company-hosted Exchange mailbox, choose **Exchange (self-hosted)**. Enter your email address and click **Find server**, or enter the server address from your administrator, then enter your login name (such as `DOMAIN\user`) and password. If you need a proxy, set it before clicking **Find server**.

If the server certificate can't be verified (common with self-signed certificates), the login test also offers **View certificate**, and you can trust it for this account only. If the server only has an `http://` address, you can enter it; you'll be asked to confirm using no encryption before testing or saving.

</details>

<details>
<summary><strong>Receive-only legacy mailboxes (POP3)</strong></summary>

If your provider only offers POP3, choose **POP3** and enter the incoming server, port, encryption, username and password. A POP3 mailbox only receives by default: it cannot send, reply or forward, and it does not appear in the sender list. To send from it, turn on **Send with SMTP** in the form and fill in the outgoing server and password.

Until you turn it on, the form keeps reminding you that the mailbox only receives. You can make it a sender later by editing the connection.

POP3 works differently from IMAP, so it is worth knowing this before you rely on it:

- **Downloading is saving.** Each message is downloaded whole to this computer, so opening it needs no network. MailX does not keep a separate snippet, so bookmarking, search and export all use the complete message already on this device.
- **New mail is checked on your chosen schedule.** POP3 has no push: MailX signs in to check for new mail according to the global or per-account **Check for new mail** interval (with a 1-minute minimum for automatic polling, plus an immediate check when you return to the app; choosing **Manual only** checks only when you refresh). The first download of an old mailbox goes message by message and can take a while.
- **The folders are fixed.** The account has an Inbox, Sent and Trash, and cannot show other folders on the server the way IMAP does. Read and star state only changes on this computer and is not written back to the server.
- **Organizing is local.** **Move to…** only moves messages into folders on this device, and it happens at once with no undo. Moving between accounts is still not supported.
- **Changing the receiving server deletes mail that exists only here.** If messages in this account are only on this computer (for example, their server copies were deleted), MailX asks before switching to another receiving server, and the messages cannot be recovered after you confirm.

**Server copy** (in the settings for an existing account): what happens to the server's copy after download — **Keep on server** (the default), **Delete after download**, or **Delete after a number of days**. The days are counted from the moment a message was first fully downloaded here, and changing the number takes effect at once. A deleted server copy cannot be recovered; mail already downloaded here is unaffected. If the server does not support `UIDL`, the settings remind you that deleting there may re-download messages or delete the wrong one.

- **Delete the server copy when I delete it here**: unavailable while the policy keeps every copy, because then a local delete would have no server copy to remove. When on, deleting a message here (or emptying Trash) also deletes the same message on the server; a server without `UIDL` does not run this, so that it cannot delete the wrong message.
- **Mark history as read on first sync**: off by default. When on, the end of this account's first complete sync marks the mail that was already on the server as read, once. Mail arriving afterwards keeps the state the server gave it. Once that first sync has finished, the option can no longer change anything. An old mailbox can arrive with a lot of unread mail on its first download; this option is for exactly that. Leave it off if you do not need it.

Both the server-copy choices and the one-time option live under **Server copy** and **First sync** in the account's settings; click save when you are done.

</details>

<details>
<summary><strong>Other mailboxes (Manual setup)</strong></summary>

If your provider is not listed, choose **Manual setup** and enter the incoming (IMAP) and outgoing (SMTP) server addresses, ports and encryption settings provided by your mail service.

- **Certificate can't be verified**: if testing the login or verifying the connection says the server certificate can't be verified, click **View certificate** to see who it was issued to, which addresses it is valid for, when it is valid and its fingerprint. For a hosted organization mailbox whose **Valid for** list names the mail provider's domain, you can also switch the server address to that matching provider hostname; if you're sure it is your mail server (you can check the fingerprint with your administrator), click **Trust this certificate**. MailX then accepts this one certificate for this account only, and asks again if it changes. If the certificate is revoked, badly signed or not meant for servers, the dialog says it has a serious problem; someone is more likely impersonating the server, and you have to tick a confirmation before you can trust it.
- **Server without encryption**: you can set Connection security to **None** after confirming in a dialog. Your password and mail then travel in plain text, so others on the same network may see them. Only use it if the server really does not support encryption.

Older versions of MailX can't read an account that uses no encryption or a trusted certificate.

</details>

## Managing existing accounts

Open **Accounts** in the sidebar to adjust any mailbox:

- **Name and look**: change the display name, sender name, icon and color tag (handy for telling mailboxes apart in the unified inbox). Changes save automatically.
- **Sending addresses**: add aliases to a mailbox to send from them; replies also use the address a message was sent to. You can make an alias the default for new mail, or keep it out of the sender list. Set the alias up with your email provider first; see [Writing and sending](writing.md).
- **Reply-to and automatic Bcc.** Edit the primary address or an alias to set where replies go and up to five addresses that always get a blind copy. Each sending address keeps its own settings. To send from different addresses at a domain your provider has enabled, add `*@example.com` as an alias and enter the specific address when composing. The default for new messages must be a specific address.
- **Outgoing server.** For an alias on an IMAP/SMTP account, edit the address and choose **Set up separately**. Enter the server, port, encryption, username and password supplied by your provider, then save. Use **Verify login** on the alias row to check the saved connection. If login fails, MailX reports the failure without switching servers. To use the account server again, edit the alias, choose **Remove separate server**, confirm and save.
- **Sent copy.** Edit the primary address or an alias and choose a folder under **Sent copy**. You can choose a mail folder in this account, including Archive. Choose **Default** to restore the usual behavior for that address.
- **Addresses from Sent mail.** The sending addresses section suggests addresses found in the mailbox’s synced Sent folder. **Add** opens a form with the address filled in. Review it and save to enable the alias, or choose **Dismiss** to hide the suggestion for that account.
- **Check or update sign-in**: use **Verify connection** and **Edit connection** (or **Sign in again** for browser sign-in accounts, **Update token** for imported OAuth token accounts) at the bottom of the page. Updating an expired password or token keeps all your mail and settings intact.
- **Per-account proxy**: each mailbox can have its own proxy. If the proxy cannot be reached, MailX stops rather than quietly connecting directly.
- **Status indicators**: an amber exclamation mark means a temporary network issue that MailX will retry on its own; a red mark means sync has stopped — open the account to see why and how to fix it.
- **Remove account**: click **Remove account** in red at the bottom left to remove the account and its local cache from this computer. Mail on your provider's server is not deleted.
- **Server copy (POP3)**: keep mail on the server after download, delete it after download, or delete it after a number of days. A deleted server copy cannot be recovered; mail already downloaded here is unaffected.
- **Delete the server copy when I delete it here (POP3)**: unavailable while the policy keeps every copy, because then a local delete would have no server copy to remove.
- **Mark history as read on first sync (POP3)**: off by default. When on, the end of this account's first complete sync marks the mail that was already on the server as read, once. Mail arriving afterwards keeps the state the server gave it. Once that first sync has finished, the option can no longer change anything.
