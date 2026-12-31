---
title: Troubleshooting & FAQ
description: Fix connection issues, understand local search, back up your data and report problems.
---

## A mailbox won't connect or stopped syncing

If an account shows a red exclamation mark, open **Accounts** in the sidebar, pick the mailbox and click **Verify connection** at the bottom. MailX will show which step failed. Common causes:

1. **Expired app password or code**: changing your webmail password on Gmail or iCloud revokes old app passwords. Generate a new one and update it in MailX.
2. **Client access not enabled**: providers like QQ, 163 and Sina require turning on client access in webmail settings; work mailboxes (Feishu, Lark, Microsoft 365) may require administrator approval.
3. **Network or proxy issue**: check your connection mode under **Settings → Network** (follow system proxy by default, stay direct, or custom proxy) and run the connectivity test; if the account uses its own proxy, make sure that proxy is reachable too. MailX never falls back to a direct connection when a proxy fails. If receiving works but sending can't connect, your proxy line or network may block the ports used to send mail (such as `465` and `587`), or your system proxy may not match your proxy app's routing rules—try switching to a line that allows sending, checking the mode under **Settings → Network**, or confirming with your proxy provider or network administrator.
4. **Server certificate can't be verified**: common with company mail servers or hosted organization mailboxes accessed via a custom domain alias whose certificate names the provider's domain, or with self-signed certificates. Click **View certificate** in the result to either switch to a matching provider hostname listed under **Valid for** or, once you're sure, trust it for this account only. See [Add an account](/en/docs/add-account/).

## Gmail opens in my browser, so why can't MailX connect or why did syncing suddenly stop?

MailX does not include a built-in proxy. Opening Gmail in a web browser uses the regular web port (`443`), while an email client must connect over dedicated mail ports (`imap.gmail.com:993` for receiving, and `smtp.gmail.com:465` or `587` for sending). Being able to open Gmail in a browser therefore does not guarantee that your proxy or network allows mail ports.

If Gmail fails to connect—or worked for a few hours and then suddenly stopped syncing—check these two points first:

1. **Your proxy node blocks mail ports (`993` / `465` / `587`) (most common)**: many proxy and VPN exit nodes block mail ports by default to prevent spam. Your local proxy accepts the connection, but the remote node immediately drops it during the encrypted handshake. If your proxy switches nodes automatically, syncing can work on one node and fail as soon as it moves to another. Switch manually to a different region or node that allows mail ports (check your proxy provider's notes), then click **Verify connection** in the account's details in MailX. If receiving works while sending fails, open **Advanced settings** for the account and try switching the outgoing port between `465` and `587`.
2. **Proxy routing rules or TUN (virtual interface) mode**: open the **Connections / Logs** view in your proxy app and check how `imap.gmail.com:993` and `smtp.gmail.com:465` (or `587`) are routed—make sure they are not matched to `DIRECT` or `REJECT`. Note that when **TUN mode** is enabled in your proxy app, it captures traffic at the operating-system level, so switching between Direct, System proxy, and Custom proxy inside MailX will still route through the same exit node; change the node or rule inside your proxy app instead.

:::tip
The connectivity test under **Settings → Network** checks the HTTPS (`443`) path only; passing it confirms the proxy itself is reachable, not that mail ports are open. Use **Verify connection** in the account's details to test the actual mail ports. You can also assign a dedicated proxy for Gmail alone under **Advanced** at the bottom of the account's details.
:::

## Why can't I find very old emails in search?

To keep MailX fast and light on disk space, each folder's first sync downloads the most recent **30 days** of mail, and search only checks **content already stored on this computer** (unopened older bodies and text inside attachments are not searched). For older archives, check your provider's webmail.

## A sent email says "uncertain outcome"

This means the network dropped at a critical moment and MailX cannot tell whether the server accepted the message. To avoid sending a duplicate, MailX will not retry automatically. Check with the recipient or your provider's webmail Sent folder first, then retry manually from the **Outbox** if needed.

## Linux reports a WebKitWebProcess crash when I close the window

If you can still open MailX from the tray, turn off **Background power saving** under **Settings → General**. Keep MailX running in the background when you close the main window. Try closing and reopening the window a few times. This keeps the interface in memory while hidden, so MailX still receives mail but uses more memory.

To keep background power saving on, try enabling **Graphics compatibility mode** under **Settings → General**. Quit MailX completely and reopen it. If scrolling becomes noticeably slower, turn the option off and restart MailX.

If this only happens with the AppImage, quit MailX from the tray and compare it with the same version packaged for your distribution. When reporting the issue, include your desktop environment, graphics hardware, package type and the time of the crash so the diagnostic logs can be checked. Avoid posting memory dumps publicly because they can contain email content.

## Why does my whole Windows PC's internet slow down while MailX runs in the background?

MailX uses almost no bandwidth in the background and never changes your system network or proxy settings. If browsers, downloads and other apps across Windows are capped to a crawl (for example around 1 MB/s) whenever MailX is open or minimized to the tray—and return to full speed as soon as you quit—a pre-installed "game network booster" utility is likely mistaking MailX's hardware-accelerated window for a running game and throttling all other traffic on your PC (common with Network Boost in Lenovo Vantage or Legion Space, ASUS GameFirst, HP OMEN Gaming Hub, MSI LAN Manager, and Intel Killer Intelligence Center).

Either of the following fixes it:

1. **Turn off game network prioritization (recommended)**: open your laptop or motherboard control center and turn off Network Boost / game traffic prioritization, or remove MailX from its boosted list. This also prevents throttling and unnecessary discrete GPU wakeups while the main window is open.
2. **Turn on Background power saving in MailX**: enable **Background power saving** under **Settings → General** (see [Appearance, notifications & shortcuts](/en/docs/settings/)). Closing the main window into the background then releases the interface memory and graphics resources so booster tools no longer misclassify it, while new-mail alerts and external AI tool connections keep working.

## After an update, launching from a shortcut says local data is incompatible

If you previously installed MailX to a custom folder, a cross-version update may have left two copies of the program on disk (for example, the older copy in your custom folder and the newer copy in the default `%LOCALAPPDATA%\MailX` folder). Opening an older shortcut then runs the older binary against local data that was already upgraded by the newer version.

Your local mail data (in `%APPDATA%\MailX`) is intact. Either of the following fixes it:

1. **Keep using your custom folder (recommended)**: download and run the latest MailX installer manually, select the folder you want to keep, and remove the redundant copy from the other folder.
2. **Use the newer copy in the default folder**: update your desktop or Start menu shortcut target to `%LOCALAPPDATA%\MailX\mailx-desktop.exe` (and remove the old program files from the older folder).

## Where is my data stored? How do I back it up?

MailX updates your local data automatically after an upgrade, and older versions may not open data prepared by a newer version. To keep a rollback copy before upgrading:

1. **Quit MailX completely** first (don't just close the window into the background).
2. Copy the entire data folder (not just a single database file):

| System | Default data folder |
| --- | --- |
| macOS | `~/Library/Application Support/MailX` |
| Windows | `%APPDATA%\MailX` |
| Linux | `~/.local/share/MailX` (or `MailX` inside `XDG_DATA_HOME`) |

:::note
Passwords and authorization codes live in your operating system's password store, so copying this folder does not copy credentials. It is intended for rolling back on the same computer rather than migrating to another machine.
:::

## How to report a problem

Open **Settings → About** for direct links to [GitHub Issues](https://github.com/GuqierMcl/MailX/issues). When reporting a problem, please include:

- your MailX version and operating system;
- which mail or AI provider you are using;
- what you did and what happened.

If diagnostic logs are helpful, open **Settings → App → Diagnostic logs** (or use the entry on the **About** page) to see the latest errors, then click **Export diagnostic logs**, choose a location and attach the resulting file to your report. The file is named like `mailx-diagnostics-20261216-211500.jsonl` and contains only diagnostic fields such as time, version, fixed error codes, an anonymous account ID and where an error happened — no passwords, email addresses or message contents. Records older than 30 days are removed automatically. You can also inspect `diagnostics.jsonl` in the `logs/` subfolder of your data directory directly.

:::caution
Never post passwords, authorization codes, real mail content or personal email addresses in public issues. To report a security vulnerability, use the repository's private security channel.
:::
