# Getting Started with MailX

English | [简体中文](zh-CN/README.md)

This page covers the basics of the desktop app. Published installers are listed in [Releases](https://github.com/GuqierMcl/MailX/releases); verification scope is described in the [validation guidance](../development/validation.md), and upcoming features in the [roadmap](../roadmap/README.md).

## Application menu

On macOS, use the menu bar at the top of the screen. On Windows, open the down-chevron immediately to the left of the minimize button. Both menus group commands under MailX, File, Edit, View, Message, Window and Help. Open **MailX → Settings** with **Cmd+,** on macOS or **Ctrl+,** on Windows, including from a separate compose window.

The menu follows the active window. To attach a file while writing, choose **File → Add Attachment**. To return to an open draft, choose it from **Window**. **MailX → Quit MailX** exits the app after pending drafts are saved. Closing a window follows your usual close-window preference.

## Install and add an account

1. Pick the installer for your platform in Releases and open it as described in that release's install notes. macOS has separate Apple silicon and Intel builds, and can also be installed with Homebrew via `brew install --cask mailx`. Windows has an x64 installer. On Linux, check each release for available x64 and ARM64 packages; they support Ubuntu 22.04, Debian 12, Deepin 23, openKylin 2.0, or later. The macOS build is signed and notarized, so it opens normally; the Windows and Linux builds are not code-signed yet. You can check your download against the `SHA256SUMS.txt` of the same release.
2. Choose your provider in **Add account**. For Gmail, iCloud, QQ Mail / Foxmail, 163, 126, yeah.net, LINUX DO, 139, 189, Sina Mail, Feishu Mail, Lark Mail, Alibaba Cloud Mail, Alibaba Mail (Enterprise), Yahoo Mail and Yandex Mail, enable client access as required and get the password or authorization code issued for an email client. Outlook and Microsoft 365 use browser sign-in instead. For another IMAP / SMTP service, choose manual setup and enter its servers and ports. A legacy mailbox that only offers POP3 can be added manually too: it receives only by default, and you can add an outgoing server if you need one.
3. Add the account in MailX with its address and client credential; if you need a proxy, set SOCKS5 or HTTP CONNECT for that account. You can test incoming and outgoing sign-in before saving and see each result. A successful sign-in test only means authentication works — confirm actual delivery with a test recipient of your own.
4. After saving, wait for the sync. By default, Compose, Now, and Inbox stay fixed at the top of the sidebar, followed by Unread, Starred, Drafts, Sent, and Contacts across all accounts, with Archive, Junk and Trash under More (right-click any entry or open Settings → Appearance → Sidebar to customize placement, visibility, and order); with several accounts, hover a row and use its arrow to list each account. Each account is collapsed below that; open it to see all of its folders, including Inbox and Sent. An account's unread count adds up its inbox and other ordinary folders; unread mail in Junk, Trash, Drafts and Sent is not counted, and those folders show no number either — Junk shows a dot instead when something in it is unread. When you choose a folder for one account, that account's name appears beside the message list heading. To give the mail more room, collapse the sidebar from the title bar or with Cmd/Ctrl+B: it becomes a narrow column of icons with the same places and custom layout, tooltips that show unread counts, and menus for More and each account. Your choice is remembered. If the provider refuses the connection, check that client access is enabled, that the authorization code is valid, and your network routing.

### Gmail

Turn on [2-Step Verification](https://support.google.com/accounts/answer/185839) for your Google Account, then create an [app password](https://support.google.com/accounts/answer/185833) on the App passwords page of your Google Account. Google shows a 16-character password in groups; remove the spaces when you paste it into MailX. IMAP is always on for personal Gmail; for Google Workspace work or school accounts, your administrator must allow IMAP access and app passwords.

Choose Gmail for `@gmail.com`, `@googlemail.com`, or a custom-domain address hosted on Google Workspace. MailX fills in `imap.gmail.com:993` and `smtp.gmail.com:465` by default, both with implicit TLS, sharing the app password with your full email address as both usernames. If your network cannot connect to `smtp.gmail.com:465` (implicit TLS), open Advanced settings and switch SMTP to port `587` with `STARTTLS`. If Gmail opens in your browser but MailX cannot connect or suddenly stops syncing, the proxy exit node is likely blocking mail ports (`993` / `465` / `587`) or routing them as `DIRECT` / `REJECT` (and when TUN mode is enabled, all system traffic goes through the proxy regardless of MailX's route setting); switch to a node that allows mail ports, check your proxy app's connection logs, and re-test with **Verify connection** in the account's details—see [Troubleshooting & FAQ](en/troubleshooting.md).

Changing your Google Account password turns off all app passwords; create a new one and update the account connection in MailX. If you use only security keys for 2-Step Verification, have Advanced Protection, or use a work or school account whose organization disables app passwords (or relies only on external SSO), switch to **Browser sign-in (Custom OAuth)** in the desktop app under Gmail and import or enter your own Google Cloud Console **Desktop app** client credentials (for personal External projects, click **Publish App** to avoid Testing mode's 7-day expiry). Gmail uses labels, so the same message can appear in several folders; how this shows up in MailX hasn't been fully checked with real accounts.

### iCloud Mail

First [create an iCloud Mail address](https://support.apple.com/guide/icloud/create-a-primary-icloudcom-email-address-mmdd8d1c5c/icloud) if you do not already have one. Enable two-factor authentication for your Apple Account, then generate an [app-specific password](https://support.apple.com/en-us/102654) at `account.apple.com` under Sign-In and Security → App-Specific Passwords. Enter that password in MailX; use your iCloud Mail address rather than an unrelated email address used to sign in to your Apple Account.

Choose iCloud for an `@icloud.com`, `@me.com` or `@mac.com` address. MailX fills in `imap.mail.me.com:993` with implicit TLS and `smtp.mail.me.com:587` with STARTTLS, sharing the app-specific password. Both usernames default to your full email address. If incoming sign-in fails, Advanced settings lets you change only the IMAP username to the part before `@`, as [Apple's server guide](https://support.apple.com/en-us/102525) suggests; keep the full address for SMTP.

Changing or resetting your Apple Account password revokes all app-specific passwords. Generate a new one and update the account connection in MailX to restore access. Apple Account authorization sign-in is not available in MailX. Use manual IMAP / SMTP setup for an iCloud+ custom domain; aliases have no separate sender selector, and MailX does not automatically merge addresses that share one mailbox. Mail Drop is not available, so Apple's ordinary message-size limit still applies to attachments and inline images.

### LINUX DO Mail

Choose **LINUX DO Mail** for an `@linux.do` mailbox (prefills `mail.linux.do:993` and `mail.linux.do:465`, implicit TLS). Enter your full `@linux.do` address and mailbox password (or an app-specific password if 2FA is enabled; not your forum login password). If your network cannot reach port `465`, open **Advanced settings** and switch SMTP to port `587` with `STARTTLS`.

### 189 Mail

Choose **189 Mail** for a personal `@189.cn` mailbox (prefills `imap.189.cn:993` and `smtp.189.cn:465`, implicit TLS). China Telecom enterprise mail is not included; use manual setup for those addresses.

In 189 Mail webmail, confirm IMAP/SMTP is enabled, then open **Settings → Security → Generate client-specific password**. Verify by scanning with the phone bound to the mailbox (turn off Wi-Fi and use mobile data), enter a purpose, and copy the password; it is shown only once. Disable the entry in webmail to revoke it. Enter your full email address and client-specific password in MailX, following the [official 189 Mail client guide](https://help.189.cn/client/client.html). If you need a different login name, edit the IMAP and SMTP usernames separately in Advanced settings.

### Sina Free Mail

Choose **Sina Free Mail** for a free `@sina.com` or `@sina.cn` mailbox. In Sina webmail, [enable IMAP4/SMTP and generate a client authorization code](https://help.sina.com.cn/comquestiondetail/view/1566/). You need both: a code alone does not enable access. Enter the code in MailX, not your webmail password.

Use the same entry for either address. For `@sina.cn`, MailX fills in `imap.sina.cn` and `smtp.sina.cn`; for `@sina.com`, it uses `imap.sina.com` and `smtp.sina.com`. Both use ports 993 and 465 with implicit TLS. VIP mailboxes have [different servers](https://help.sina.com.cn/comquestiondetail/view/158/); use manual setup for those.

### Feishu Mail (China)

Choose this entry if **Feishu hosts your organization's mailbox**, even when the address ends in your company's domain. Ask your administrator to allow third-party email clients. In the Feishu desktop app, open **Settings → Mail → Third-party email client login**, generate a [dedicated password](https://www.feishu.cn/hc/zh-CN/articles/902478147400-在第三方邮箱客户端登录飞书邮箱) for the device and enter it in MailX with your full member address.

MailX uses `imap.feishu.cn:993` and `smtp.feishu.cn:465` with implicit TLS regardless of the address suffix. Mailing lists cannot sign in. For a linked external mailbox, choose its actual provider. For a mailbox hosted by Lark, choose **Lark Mail (International)** instead.

### Lark Mail (International)

Choose **Lark Mail (International)** if Lark hosts your organization's mailbox. Your administrator must allow third-party email clients. In the **Lark desktop app**, open **Settings → Mail → Third-party email client login** and [generate a dedicated password for this device](https://www.larksuite.com/hc/en-US/articles/378111206512-log-in-to-lark-mail-through-a-third-party-email-client). Enter your full member email address and that password in MailX. A mailing list is not a member mailbox; for an external mailbox merely linked in Lark, choose its actual provider.

Lark uses `imap.larksuite.com:993` and `smtp.larksuite.com:465`, both with implicit TLS. The end of your email address does not determine which service hosts it. MailX uses the entry you chose and never tries your password against the other service if sign-in fails.

### Alibaba Cloud Mail & Alibaba Mail (Enterprise)

Choose **Alibaba Cloud Mail** for an `@aliyun.com` mailbox (`imap.aliyun.com:993` and `smtp.aliyun.com:465`, implicit TLS), or **Alibaba Mail (Enterprise)** for a custom organization domain hosted by Alibaba Mail (prefills `imap.qiye.aliyun.com:993` and `smtp.qiye.aliyun.com:465`, implicit TLS). Enterprise tenants using Hong Kong, Singapore, or legacy `mxhichina.com` servers can update the hosts in Advanced settings.

Confirm IMAP/SMTP is enabled in webmail (`mail.aliyun.com` or `qiye.aliyun.com`; enterprise tenants require administrator approval for third-party clients). If third-party client security password is enabled or enforced, generate a 16-character security password under **Settings → Account & Security → Account Security** and enter it in MailX. See the [official Alibaba Mail server and client guide](https://help.aliyun.com/zh/document_detail/36576.html).

### Yahoo Mail (International)

Choose **Yahoo Mail** for `@yahoo.com`, `@ymail.com`, `@rocketmail.com`, `@myyahoo.com`, or international regional Yahoo addresses (prefills `imap.mail.yahoo.com:993` and `smtp.mail.yahoo.com:465`, implicit TLS). Yahoo! JAPAN (`@yahoo.co.jp` / `@ymail.ne.jp`) uses separate servers; choose manual setup for those.

Turn on two-step verification in [Yahoo Account Security](https://login.yahoo.com/account/security) using a regular browser window, then generate a 16-character [app password](https://help.yahoo.com/kb/generate-third-party-passwords-sln15241.html) (brand-new accounts or private browsing sessions may temporarily be unable to create app passwords). Enter your full email address and app password in MailX, not your main account password.

### Yandex Mail (and Yandex 360)

Choose **Yandex Mail** for `@yandex.com`, `@yandex.ru`, `@ya.ru` personal addresses or custom domains hosted on Yandex 360 (prefills `imap.yandex.com:993` and `smtp.yandex.com:465`, implicit TLS; you can switch to `imap.ya.ru` in Advanced settings if needed).

Yandex disables third-party IMAP access by default: first sign in to webmail (`mail.yandex.com`), open **Settings → Email clients**, and enable `imap.yandex.com` IMAP access and app passwords. Then enable two-factor authentication in Yandex ID and create a 16-character **Mail** app password (changing your main password revokes existing app passwords). See the [official Yandex mail client guide](https://yandex.com/support/yandex-360/customers/mail/en/mail-clients/others).

### Microsoft (Outlook / Microsoft 365)

Two entries sign in through your browser, so MailX never sees your password. Choose **Outlook** for a personal Outlook.com, Hotmail or Live address. Choose **Microsoft 365** for a work or school address. You don't type your address first: change the network settings if you need to, then click **Sign in in browser**. MailX opens the Microsoft sign-in page; finish signing in there and come back. You can cancel while MailX is waiting.

MailX learns your address from the sign-in and checks that the mail server really opens that mailbox. If it can't (for example, you signed in with an alias or a different sign-in name), it asks you for the account's email address and checks that one with the sign-in you already have, without opening the browser again. You get five tries. Then give the mailbox a name and click **Done**. Going back or closing the window drops the sign-in, and it expires on its own after 15 minutes.

If you pick the wrong entry, MailX tells you which one to use. If it says it couldn't open the mailbox, check the address first. For Outlook.com, make sure IMAP is turned on in Outlook settings. For work or school mail, your administrator may need to approve MailX or allow IMAP and SMTP for your mailbox. MailX can't work around an organization that turned either one off, and it doesn't keep asking you to sign in again in that case.

If your sign-in expires or is withdrawn, open the account in MailX and click **Sign in again**; your mail and settings stay as they are. For a company-hosted Exchange server, use the separate Exchange (self-hosted) entry described below.

Outlook has been tested with a personal Outlook.com account; the Microsoft 365 entry hasn't been tested with a real work or school account yet. Shared mailboxes and China-operated Microsoft 365 aren't supported.

### Exchange (self-hosted)

Choose **Exchange (self-hosted)** for a company-hosted mailbox that exposes EWS over HTTPS with NTLMv2. Enter the mailbox address and choose **Find server**, or enter the HTTPS EWS URL supplied by your administrator (typically `https://mail.example.com/EWS/Exchange.asmx`). Configure the account's proxy before discovery if needed. IMAP/SMTP and Microsoft 365 browser sign-in remain separate choices.

Discovery may find a server that needs authentication before it can return settings. Check the displayed target, enter your login name (`DOMAIN\user` or the UPN supplied by your administrator) and password, and continue on the same form. A different destination is shown before credentials can be used there. If discovery fails, keep the entered details and use manual setup. **Test connection** checks authentication and a read operation; it does not send a message or prove delivery.

The account uses polling, downloads message bodies and attachments when needed, and supports read/starred changes, deletion with undo, and the shared sending queue. Existing local mail remains available offline. A successful send means Exchange accepted the message; when acceptance is uncertain, MailX does not automatically resend. The sync window and coverage limits are the same bounded local-cache model described below; incomplete listings never prove a server deletion.

The HTTPS certificate is verified against the operating system by default; if it can't be verified, you can view it and trust it for this account only. If the server only has an `http://` address, you can use it after confirming no encryption. Basic, Kerberos-only, shared/delegated mailboxes, EWS OAuth and DNS SRV discovery are not offered. Negotiate is supported when the server accepts NTLM through it; Kerberos-only authentication is not supported. Exchange deployments, extended protection and enterprise proxies require validation; see the [validation guidance](../development/validation.md#exchange-ews-validation). To use a different mail protocol, add a new account of that type.

## Manage accounts

If account settings cannot load, select **Retry loading** in the center of the account pane. Connection or sign-in errors appear in the form, alongside any steps needed to recover.

Open **Accounts** in the sidebar to manage a mailbox. The header shows the account's name, address and when it last synced. If a mailbox has a problem, its list entry has the same small exclamation mark as the sidebar's Accounts entry, red when sync has stopped and amber when MailX will retry on its own. A brief network drop does not show it at once: a retryable failure stays quiet until it has lasted half a minute, and clears by itself when sync recovers. A stopped sync, credentials that need confirming, or a sign-in that has to be renewed are shown in the header; the buttons to fix them are at the bottom of the page.

The name, sender name, provider icon and identification color save as you change them. Pick a preset color, none, or the rainbow swatch at the end to choose any color from the system color picker. **Remove account**, in red, sits at the bottom left; **Verify connection** and **Edit connection** (or **Sign in again** for browser sign-in accounts) sit at the bottom right and stay in view while you scroll. Verifying checks the saved sign-in without sending mail: the connection method line says whether both sides passed, and if one did not, the connection details open with the reason under that server. Passing means sign-in works, not that delivery has been tested. The details (servers, credentials, network route) are folded otherwise.

## Now

**Now**, just below Compose in the sidebar, greets you and sums up your mailbox: what needs attention (an account whose sync stopped, sends that failed or may not have gone out), local drafts, verification codes from the last 15 minutes with a copy button, your inbox (mail that arrived since you last looked at Now, unread and starred unread counts, and your newest unread messages), recent activity (mail received each day over the last two weeks, how the last seven days compare with the seven before, mail you sent, the people you write with most, and today's mail), recent attachments (folded into one line until you open them), and when your mailboxes last synced. After you have been away for three hours or more and mail came in, "While you were away" lists who wrote most; when one sender has three or more unread messages, "Clean up" lets you mark all of them as read in one go (you can undo it from the message that appears) or look at them first. Click any item to open it. When there is little to show, the page sits in the middle of the window. Everything on the page is worked out on this computer and nothing is sent anywhere. Verification codes are found only in previews and message bodies already on this computer, so some may be missed. MailX opens on Now; to open on the inbox instead, choose it under Settings → General → Open at startup.

Every section except what needs attention has a "···" button at the right of its title. Choose "Hide for today" to hide the section until tomorrow, or until it has something new; choose "Don't show again" to hide it for good, and undo it from the message that appears. Under Settings → Now you can turn hidden sections back on, or change "Module order" to "Fixed" and drag the sections into the order you like; the default, "Automatic", follows the time of day and what is in your mailbox.

## Reading, search and organizing

The first sync of each folder starts from the last 30 days and fills up to the newest 1,000 message headers in that window per round, keeping previously cached history. This is not a full download of the mailbox. Unread mail older than that is brought in too (the newest 500), so an old unread message still appears in the unread view. Accounts that support IMAP IDLE listen for inbox changes; other folders and accounts without IDLE keep polling.

Automatic sync runs quietly: account rows keep their unread counts without a loading animation. Use the refresh button immediately to the right of the sidebar toggle in the title bar to refresh all accounts, or the refresh button on an account row to refresh just that account. When you refresh manually, only the refresh button you use shows progress. A newly added account shows a subdued text hint while first fetching browsable content; accounts with cached content do not repeat that hint on normal startup. A sync problem that lasts shows a static warning so you can check the account.

When the sync warning says some message statuses could not be updated, MailX keeps the last known read and starred status for the affected messages. Other mail continues syncing, and MailX checks the missing statuses again on a later sync.

Opening a message downloads and caches its body, so cached content can be read offline later. If a message body or draft preview cannot be displayed, select **Retry** in the center of the body area. In the Unread view, a message you open stays in the list after it is marked read, until you switch mailbox, filter or search. Search looks at message headers, previews, cached bodies and attachment names on this computer; bodies that were never downloaded are not fully searchable, and attachment contents are not searched. Results do not represent everything on the server.

Choose **Mail layout** under **Settings → Appearance → Message list**. **Split view** is the default and shows the list and reader side by side. Drag the handle to adjust their widths. In **Single pane**, opening a message gives the reader the whole mail area beside the sidebar. Use the back button or press Esc to return to where you were in the list. MailX remembers your layout on this computer.

Message lists and their search results group mail by local date by default into **Today**, **Yesterday**, **This week**, **Last week**, and **Earlier**. Today and Yesterday take priority, so on Monday a message from Sunday appears under Yesterday. Under **Settings → Appearance → Message list**, use **First day of the week** to choose any day of the week (Monday by default), or turn off **Group by date** to return to a continuous list.

When a message is part of a back-and-forth, the reader shows the whole conversation: the open message is shown in full, and the other messages in the conversation, including your own replies from Sent, appear as one-line rows above and below it. Click a row to read that message; you stay in the same conversation. A conversation opens at the first unread message, or at the newest one when everything is read, so the latest reply is in view without scrolling to the bottom. Under **Settings → Mail → Receiving → Reading** you can put the newest message at the top instead; by default it stays at the bottom. Long conversations fold the rest into an "earlier" or "newer" row. Use Single and Conversation at the top of the reader to switch back to one message at a time. MailX links messages by their reply information, so mail from some senders or older mail may still appear on its own; if this computer has not downloaded all of a conversation, the reader says so.

Hover or focus a message with the keyboard to show quick actions in the upper right, in place of the time: star, mark read or unread, archive or move back to inbox, and, set apart at the far end, delete. They work the same whatever the body preview setting. A click made right after the pointer enters a row opens the message instead of hitting a button that is still fading in. After a mouse click, moving the pointer away hides the actions again. A starred message keeps a small yellow star beside its subject. The narrow strip at the left of each row shows a blue dot for unread messages and stays empty for read ones. The reading toolbar has the same read-status ring: an empty ring means read, and a ring with a blue dot means unread. Local sent copies offer a confirmed removal from this device instead. In views that span several accounts, each row names its mailbox after the sender; under Settings → Appearance → Message list, Show mailbox as lets you use a small account icon on the sender's avatar instead.

Right-click a message in the list to open a menu with the same actions in one place: Open, Reply, Reply all, Forward, Mark as read or unread, Add or remove star, Archive or Move back to inbox where archiving is available, and Delete. A local sent copy offers only Open, Reply, Reply all, Forward and Remove from this device. Right-clicking does not open the message; the row stays highlighted while the menu is open. While you are selecting several messages, right-click does nothing; use the buttons at the top instead. With the keyboard, Shift+F10 or the Menu key opens the menu for the focused message, and Esc closes it.

The same menu can show all mail from the message's sender: choose Show mail from this contact, and the message list switches to that contact's mail across your folders, leaving out Junk and Trash. Use the back button at the top of the list, Esc or the mouse's back button to return to where you were. Choose Group mail from this contact to fold all of that contact's mail into a single row in your inboxes; the row shows how many messages there are and how many are unread, and clicking it opens the contact's mail. Searching always lists messages one by one. Grouped rows cannot be picked when selecting several messages. To stop grouping, right-click the row or a message from the contact, or go to Settings → Rules, which lists every grouped contact. Grouping matches the sender's email address, applies to all accounts, and is kept on this computer only.

The open message, draft or outbox item keeps a blue selection background after the pointer leaves, with separate tones for light and dark themes. Custom accent colors also tint the selection background; nearly gray, very light or very dark colors use the default blue highlight instead so it stays distinct, while your main accent color stays as set. Hovering another row keeps the open item highlighted.

Read and starred states write back to the server. Archive only removes the message from the inbox on this computer; find it under More → Archive or under Archived in the account, and it is unchanged for other clients. The server's own archive folder is listed under its account as Archive, separate from the local Archived. Delete first offers a short undo window, then moves the message to the server's Trash; in Trash, or when the account has no such folder, a confirmation permanently deletes it. Move to… moves messages to any server folder of the same account, again with a short undo window, and mail in Trash can be moved back to the inbox. Moving between accounts, and moving in Exchange accounts, are not supported yet.

To act on several messages at once, click a sender's avatar, click Select above the message list, or Cmd/Ctrl-click or Shift-click a message. Selected messages get a blue outline and a check mark on the avatar. Click to add or remove a message, Shift-click to select a run of messages, or use Select all to pick every message in the current list, up to 500 at a time. The buttons at the top then mark the selection read or unread, star it, archive it or delete it. Deleting and archiving can be undone; messages that could not be handled stay selected so you can see which ones. Click Done or press Esc to finish.

When a reply ends with the earlier message it quotes, MailX folds that quoted text behind a Show quoted text button so the new part stands out; click it to expand. MailX recognizes the quoting styles of common mail apps; quotes it cannot recognize, replies written between quoted lines, and forwarded messages are shown in full as before. Folding only changes how the message is displayed: replying or forwarding still includes the full original.

Keyboard shortcuts work in the main window when you are not typing in a field: J or ↓ opens the next message and K or ↑ the previous one; Enter or O opens the first message; / opens search and ? lists every shortcut. On the open message, E archives (or moves back to the inbox), # or Delete deletes, S stars, U marks read or unread, and R, A and F reply, reply to all and forward; after archiving or deleting, the next message opens. While selecting several messages, E, #, S and U act on the selection. If you use voice input or assistive tools, turn off single-key shortcuts under Settings → Keyboard shortcuts; shortcuts with Cmd/Ctrl and Esc keep working.

Remote images ask first by default, and attachments can be saved as local files. MailX does not encrypt the mail cache or attachments as a whole; on a shared computer rely on the operating system account and disk protection.

Once images are allowed, the reader shows a notice if an important image such as a cover fails, or if at least three different content images fail and they account for half or more of the content images checked. Missing tracking pixels and spacers stay out of this count. To inspect an individual failure or retry loading images, open the image status control beside the message time.

## Translate messages

MailX can translate the message you are reading, keeping its layout: paragraphs, lists, tables, bold text, links and inline images stay where they were. The subject is translated too. Translation works out of the box with Microsoft Translate, which needs no sign-up and no key. It uses an online translation service, not an AI assistant, and it is not built into MailX; if you have connected an AI model (see AI below), you can also choose that. If you want something steadier, you can switch to a service with a key of your own. This feature is new and has only been checked with automated tests, a few test sentences and a preview with sample data, not yet by hand on every system.

### Choose a service

Microsoft Translate and Google Translate need no setup. They use the same channel as the translator built into the Edge and Chrome browsers. That channel is not something Microsoft or Google officially offers to other apps, so it can stop working or slow down at any time, and neither company makes any promise about it. If it fails, the line above the message offers Retry and "Use another service". Google Translate usually needs a proxy in mainland China. For something steadier, choose a service with your own key.

To use an AI model instead, first connect a provider under Settings → Integrations → AI, then choose "AI model" as the Translation service. It uses your default model unless you pick another under "Model" ("Same as default" follows the default model). If no model is ready, the button offers "Open AI settings". Models can be slower than the other services and can make mistakes, and sample tests with real models have not been done yet.

To use your own key:

1. Open Settings → Translation and, under Translation service, choose DeepL, Microsoft Translator or Google Cloud Translation from the "Use your own key" group. You need a key from the service you choose; get it from that service's own website. For Microsoft Translator there is also an optional Region, which is the region you picked when you created the resource; leave it empty for a global resource.
2. Paste the key and click Save. MailX keeps it securely on this device and never shows it again; the row then says Saved, and you can Replace or Remove it. Use Test to translate a short sample sentence and check that the key and connection work (it also works for the no-setup services, which have no key). The test does not send any of your mail.
3. Under Translating, choose what to translate into: "Same as the app language" (the default) or one of 26 languages.

### Translate and switch back

Open a message and click the translate button in the reading toolbar, just after the read and star buttons. The small arrow beside it opens a menu: Translate to (pick another language), Translate again, and Translation settings…. You can also choose Translate this message in the command palette. The original stays readable while the translation runs, and you can cancel. Click the button again to go back to the original, and again for the translation. Both versions stay loaded, so switching is instant and each remembers where you scrolled. If a translation fails, the reason and a Retry button appear in the line above the message.

If you turned translation off ("Don't translate"), or chose a service with your own key and have not saved one yet, the button tells you ("No translation service is set up yet") and offers Open settings. Only messages that have been downloaded and have a formatted (HTML) body can be translated.

The first time you use a service, MailX asks "Send this message to …?" before anything is sent, and you can Cancel. For Microsoft Translate and Google Translate the question also says that this is the channel browsers use, not an official service for other apps, so it may stop working, and that your text goes to Microsoft or Google. Switching to another service asks again. For an AI model it asks before the first message is sent to that provider, and again if you switch to a different provider. While you stay in MailX, it remembers for each message whether you were viewing the translation and whether you closed the hint; this is not kept after you quit.

### The language hint

Once a service is ready (the no-setup services always are), a message that looks like it is in a language other than yours gets a line above it, for example "This message is in French" with a Translate to … button. Its More menu lets you choose "Always translate …" or "Don't suggest translating …" for that language, and the close button hides the hint for this message only. The same two choices are in the toolbar menu. The language is detected on your computer; nothing is sent until you translate. Short messages and mixed-language messages may not be recognized, and Simplified and Traditional Chinese are not told apart. Under Settings → Translation → Foreign-language mail you can turn the hint off ("Offer to translate").

### Translate automatically by language

Choose "Always translate …" for a language, and messages in that language are translated automatically as soon as you open them, which sends their text to the translation service you agreed to. Settings → Translation → Foreign-language mail lists the languages you set to "Always translate" and "Don't offer for", and you can add or remove languages there. A language can only be in one of the two lists.

### What is sent and what is not

MailX sends the message's subject and text to the service you chose (Microsoft, Google, the one whose key you saved, or your AI model's provider), and only after you agree. It does not send attachments, pictures, link addresses or your mailbox passwords. Quoted earlier messages at the end of a reply are not translated unless you turn on "Translate quoted earlier messages" (off by default). Code and plain web or email addresses are left as they are. What each service does with your text is governed by that service's own terms, so check them before you use it for private mail. The no-setup services have no terms and no data-processing statement for this use, so for private or sensitive mail prefer a service with your own key and terms you have read.

### Use a proxy for translation

Translation connects directly by default. Most people never need to change this, so it sits in the "Advanced" group at the bottom of Settings → Translation, which is folded until you open it; while it is folded, it shows the current connection ("Direct connection" or "Through proxy host:port") next to its title. Open it and choose "Through a proxy" under "Connection" (SOCKS5 or HTTP) to use a proxy only for translation. If your proxy asks you to sign in, fill in "Username" and "Password"; they are optional, and most proxies on this computer do not need them. The password is kept on this device, is never shown again, and is only used together with a username. The proxy you set on a mail account is not used for translation. If the proxy cannot connect or does not accept the sign-in, translation fails with an error and never quietly connects directly.

### Saved translations

Finished translations are kept on this computer so reopening a message does not send it again; they are removed when you delete the message or its account. Settings → Translation → Saved translations shows how many messages are saved and how much space they use, and Clear removes them all. There is no button to remove a single message's saved translation; "Translate again" in the toolbar menu replaces it with a new translation of that message. Saved translations are not encrypted, so treat them like your mail cache.

### Limits

- Very long messages are only partly translated: MailX sends at most 50,000 characters of a message and leaves the rest in the original language, and the line above the message says "This message is long, so only the first part was translated". A message whose body is larger than 2 MiB is not translated.
- A message must be downloaded before it can be translated. Plain-text messages can be translated too; a message with an empty body has nothing to translate.
- Sent copies that exist only on this computer cannot be translated, and neither can drafts while you write them.
- If a service drops a link or picture from a paragraph, MailX keeps that paragraph in the original language.
- Translation is not available to MCP clients, and a side-by-side view is not available.

## AI

Settings → Integrations → AI connects MailX to AI model providers. Translation can use a model (choose "AI model" under Translation), the assistant can write the summary line on the Now page, it can summarize the email you are reading, and it can help you write in the composer. Nothing you read or write is sent to a model unless you agree to it.

### Add a provider

1. Open Settings → Integrations → AI and choose "Add provider" under "Providers".
2. Pick a provider from the list, or choose Custom and enter the address and API type yourself (OpenAI-compatible or Anthropic-compatible).
3. Enter your API key and choose "Connect". MailX asks the provider for its list of models. If the provider does not offer a list, you can still choose a preset or type a model ID. If the request fails for another reason, you see why, and "Save anyway" keeps the connection without verifying it.

The key is kept on this device and is never shown again. MailX shows which host the key is sent to. Local services such as Ollama, LM Studio, and Magpie run on this computer and need no key. xAI uses an official developer API key; X or Grok subscription tokens cannot be used for this connection. Magpie runs locally but may forward model requests to the upstream services you configure, so those requests may leave your computer.

### Default model and Test

Under "Default model", choose **From API** for the models listed by your connections, or **Presets** to browse the cached catalog for those providers, even when a model list cannot be fetched. Custom connections without a matching catalog only have the API list and manual entry. You can type a model ID in either view. If a gateway such as Magpie reports upstream providers, the picker groups its models by upstream and shows their full IDs to distinguish models with the same name.

Presets are not verified on the connection. "Test" sends one short fixed sentence (no mail content) and shows how long the reply took, or why it failed. The assistant and translation use the same picker and follow the default unless you choose another model.

### Use a proxy for AI

AI connects directly by default. Under "Advanced" you can set a proxy (SOCKS5 or HTTP, with an optional username and password) used only for AI; then choose per provider whether it goes through it. The proxy you set on a mail account is not used. If the proxy fails, the request fails and never connects directly.

### Assistant

Under "Assistant" in the same page you can turn the assistant on or off, pick the model it uses (it follows the default model unless you choose another), and choose which mailboxes it may read.

With a model set up, the Now page offers "Summarize with AI" next to its summary line. The first time, MailX asks whether the subjects, senders and text of your mail may be sent to that provider; attachments and images are not sent. After you agree, the line is written by the model, marked with a small sparkle, and you can hover it to see when it was written or write it again. If anything goes wrong, the usual line stays, with a small button next to it to try again. To take back your agreement, choose "Revoke" under "Sending mail content"; switching to a provider at another address asks again.

### Chat with the assistant

With the assistant on and a model set up, the bottom of the Now page has a box: "Ask about your mail". Ask it to find, sum up or sort mail, write a draft or send one. Enter sends; Shift+Enter starts a new line; the same button stops a reply. The page switches to the conversation; "Back" returns to the overview and keeps the conversation while MailX runs, and "New chat" starts over. The clock button next to it opens History: past chats, newest first, to reopen and continue or delete one. Chats are saved on this computer; Settings → Integrations → AI → Chat & permissions can turn saving off and clear them all. You can also choose "Ask AI" in the command palette.

### Ask about what you are reading

With the assistant on, mail pages show a small "Ask about your mail" button at the bottom right. It follows what you have on screen and gently rotates through example prompts: open a message and it starts with "Ask about this email", pick several in the list and it starts with "Ask about the selected emails", write or preview a draft and it starts with "Ask about this draft". Choose it (or press Cmd/Ctrl+J) and the assistant opens in its own panel beside the mail; the list and the message share the space as in single-column reading until you close it. The panel can be widened by dragging its left edge, and on a narrow window it floats over the mail. A label above the box shows what your next message will be about; choose "Leave this out" to ask without it. The conversation is the same one as on the Now page: opening the Now page keeps it, and "Ask AI" in the command palette opens the panel too. Cmd/Ctrl+J closes it again. Esc inside the panel stops a reply but never closes the mail beside it.

What the assistant does shows in the conversation: when the model thinks before it answers, a line shows "Thinking" and the seconds so far, then "Thought for 12 seconds"; click it to read what it thought (it starts collapsed, and some providers send no readable thinking, in which case only the time shows); searches and reads as short lines, archiving or marking with an Undo, drafts as cards you can open. Mail and folders it mentions show as cards or small labels; click one to open it. Replies can contain headings, lists, task lists, tables and code blocks; a code block has a copy button, and links open in your browser. It cannot delete mail. Under Settings → Integrations → AI → Chat & permissions you choose whether sorting mail and its own drafts happen directly or ask first, and whether sending asks every time (the default) or sends directly; you can also add custom instructions such as how to address you. When it wants to send, a card shows the sender, recipients, subject, the start of the text and attachments, with a note when a recipient is new or did not come up in the conversation; nothing is sent until you choose Send, and the usual undo-send delay still applies. Models that cannot use tools only answer questions.

### Summarize an email

With the assistant on and a model set up, the reading toolbar has an "AI summary" button (a sparkle), next to the translate button. It opens a small panel: choose a style (Brief is one or two sentences, Detailed is a short paragraph, Key points is a list, with a bold "To do" line when the email asks something of you) and a language (App language, Email's language, or a specific language), then press "Summarize" or Enter. The summary appears in a card above the message text and streams in as it is written; "Stop" ends it early. The card can copy the summary, Regenerate it, "Ask more" (opens the assistant panel about this email), Collapse to one line (MailX remembers this) or close it for this email only. If it fails, the card says so with Retry, or "Open AI settings" when no model is ready. Only the message you have open is summarized, not the whole conversation, and the message must be downloaded and in a mailbox the assistant may read; otherwise the button is not offered.

The first time, the card asks before anything is sent ("Summarizing sends this email to …"); choose Allow, which is the same agreement as for the assistant, and the summary starts. The subject, sender, date and text of that email go to the provider; attachments and pictures do not. Summaries are kept on this computer, so reopening an email shows its summary at once without sending it again; a summary is only reused while the email is unchanged, and Regenerate replaces it. Kept summaries are not encrypted, like the rest of your mail cache, and they are removed with the email or its account.

Nothing is summarized without a click unless you ask for it. In the summary panel, "Always summarize mail from …" makes that sender's mail summarize itself whenever you open it. Under Settings → Integrations → AI → Email summaries, "Summarize emails as you open them" (off by default) does it for every email with a text of at least 200 characters, which sends each opened email to the model; "Always summarize these senders" lists the addresses you added, with a button to remove each; and "Clear summaries" deletes every kept summary and shows how many it removed. This feature has only been checked with automated tests and a preview with sample data, not yet by hand on the desktop app or with real AI providers. Reply suggestions and summaries of a whole conversation are not available yet.

### Write with AI

With the assistant on and a model set up, the writing toolbar has an "AI writing" button (a sparkle). It offers Draft… (say what to write), Rewrite (Polish, More formal, Friendlier, More concise, Expand, Translate into… or Your own request…) and Proofread. Select text first to get a small bubble above it with Rewrite and Proofread; with nothing selected, they use everything you wrote above the quoted original. In an empty body a "Draft with AI" hint sits at the cursor. Cmd/Ctrl+J in the body opens the same menu, and starts a draft when the body is empty.

The answer streams into a card right after your text and shows exactly what would go into the draft, in the draft's own styles. Editing inside the text being rewritten closes the card. Choose "Accept" to replace your text in one step (Undo brings the earlier wording back), "Insert below" to keep both, "Try again" to ask for another version and compare earlier ones with the arrows, "Discard" to leave the draft as it was, or "Ask more" to carry on about this draft in the assistant panel (main window only). Enter accepts; Esc stops or discards. Proofread shows its changes: removed words struck through, added words underlined, with a count; when nothing needs fixing, the card says so.

A draft's language follows the email you are answering by default; you can pick another language in the card before generating. Rewriting keeps the language you wrote in, and Translate into… uses the same languages as translation.

The quoted original of a reply, a forward's original and pictures are never sent for rewriting or changed. If your selection reaches into the quote or includes a picture, the card explains why and nothing is sent. AI writing changes nothing in the draft by itself: it runs only when you ask, and its answer stays a preview until you accept it.

The first time, the card asks before anything is sent ("Writing help sends this draft and the email it answers to …"); Allow is the same agreement as for the assistant. The text you selected or wrote and the draft's headers (sender, recipients, subject) go to the provider; when drafting, the email it answers is read too, up to 8,000 characters. Attachments and pictures are not sent. This feature has only been checked with automated tests and a preview with sample data, not yet by hand on the desktop app or with real AI providers. Subject suggestions, a check before sending and saved custom instructions are not available yet.

## Composing and sending

New mail, reply, reply all and forward open in a separate compose window by default on Desktop; under Settings → Sending → Open composer in you can also choose **Floating** (the Web default — a draggable, resizable, minimizable card that stays open while you browse other mail) or **Reading pane**. Hold Shift while clicking Compose, a reply button or Continue editing to switch once (Desktop: New window ↔ Floating, Reading pane → New window; Web: Floating ↔ Reading pane). Only one in-window composer is open at a time: reading-pane drafts save automatically when opening another email or mailbox, while a floating composer stays open across views. Drafts save locally as you type.

Choose the sending account by its name; the address recipients see is shown in small text. As you type a recipient, MailX suggests people from mail already on this computer; use the arrow keys and Enter or Tab to pick one. Drag an address between To, Cc and Bcc, or right-click it to move, copy or remove it. Cmd/Ctrl+Alt+C and Cmd/Ctrl+Alt+B show Cc and Bcc. When you start writing the body, the sender and recipients fold into one line; click it to change them. In a reply, the quoted original is folded into a ··· button. If the message mentions an attachment but none is added, the first press of Send reminds you, and you can add one or send anyway. You can attach files, insert pictures, or paste screenshots and copied images directly into the body; select an inline image and drag its corner handle to resize it. Attachments and inline images together default to a 20 MiB limit, and providers may impose a lower one. Drafts do not sync to other clients.

Open Drafts in the sidebar and select a draft to preview its saved formatting and inline images in the reading pane. The preview follows your message theme setting and updates after the draft saves; file attachments are listed separately. Use Continue editing to reopen the draft, or Delete to discard the draft.

Check the recipients, sending account, body and attachments, then confirm sending with the second click as prompted. For an undo window, choose 5, 10, 20 or 30 seconds in Settings → Sending; the default waits not at all. Undo only applies to items still waiting in the queue and cannot recall mail the server has accepted.

The outbox shows queued, failed and unknown outcomes. An unknown outcome means the server may have accepted the message, and MailX will not resend it on its own; check the recipient or the provider's Sent folder first, then decide whether to retry manually. The server accepting an SMTP submission does not mean the recipient received the message.

The Sent folder shows a local copy until MailX matches it to the provider's saved copy, then shows only the server copy. QQ Mail may assign a new message identifier; MailX also checks the original identifier preserved by QQ to avoid showing both copies. Existing duplicates are reconciled as mail headers sync, without sending the message again. If no match can be confirmed, the local copy stays. Whether the provider saves sent mail automatically depends on its behaviour; MailX does not upload local copies to the server yet.

## Connecting external AI clients (MCP)

MailX includes a local MCP server, separate from its built-in AI assistant. MCP is off by default.

1. Open Settings → MCP, turn it on and read the authorization confirmation. The master switch gives connected local clients reading, mail organizing, draft and local file attachment management, attachment export, and direct sending for all accounts, **with no per-message send confirmation**.
2. Under Connect an agent, choose your client. Claude Code, Codex, OpenCode, Hermes, Kimi Code, ZCode and Antigravity use personal configurations; Cursor and Trae open their official import flow, which you finish in the client. Existing unrelated settings are preserved. A conflicting MailX entry requires an explicit replacement.
3. Reload the client if needed, then use Check MailX connection to check the bridge and tool list. Configuration added and a successful check do not mean the client is connected: actual sessions appear in the server's connected-client list, using names reported by the clients.
4. Keep MailX running. MCP keeps working when the main window is closed and the app stays in the background. Fully quitting the app or turning MCP off makes the client connection unavailable. Turning MCP off does not cancel queued sends; handle those in the outbox.

The MCP icon in the top-right title bar appears while the server is enabled. Its green dot appears when a client is connected and disappears after all clients disconnect.

DeepSeek Harness has a dedicated configuration and documentation link. Add a local stdio server in Harness settings using the command and arguments under Manual setup, or use its Cordis YAML configuration with your personal profile. MailX does not automatically edit the Harness configuration tree. ZCode writes the `mcp.servers.mailx` entry in `~/.zcode/cli/config.json`; send `/reload` in an open ZCode task after setup. Other compatible clients can use Copy client configuration under Manual configuration; Codex, OpenCode, Hermes and ZCode should use their own row's format.

Setup errors appear beside the affected client; connection-check errors appear below that check. Retrying clears the previous result. Check configurations reads the current client configuration again and clears old setup feedback. If you move MailX or its data directory, use setup again and review any replacement request. Remove deletes only the matching MailX entry in the selected personal configuration; for clients using an import flow, manage removal in that client.

Setup retains a backup beside an existing client configuration. If MailX stops unexpectedly during a configuration update and the original file is missing, restore it from that backup. Concurrent edits are not automatically merged; an editor that keeps an old file open may save into the backup.

Clients can search exact sender addresses, inspect locally known conversations, find recipient suggestions from cached correspondence and paginate drafts. Received attachments can be exported to MailX's local export directory; each export creates a new file and returns its location for a client on the same computer. Exported files remain on disk until you remove them. Search and conversation results describe local coverage and may omit older or uncached server history.

A client may send the mail it reads to the AI service it uses, so choose clients and models with your privacy in mind. There is no per-client or per-account authorization yet. Moving received mail to Trash is off by default, requires a confirmation dialog to enable, and even when enabled can only move messages outside Trash into Trash (never empty Trash or delete mail permanently; turning off MCP clears this permission and turning it off is always allowed). How compatibility of clients, platforms and tools is verified is described in the [validation guidance](../development/validation.md).

## Verification codes

### Copy in MailX

When MailX recognizes one verification code in a message, a compact quick-copy code badge appears directly at the start of the message preview line in the list (or at the end of the subject line when previews are hidden)—highlighted softly on unread mail and muted on read mail—so you can read or copy it with one click while keeping all standard hover quick actions (star, read, archive, and delete). Copying from the badge does not open the message or (by default) mark it read. Sender groups, category groups, local sent copies, and multi-select rows do not offer a single-message copy badge.

The reading pane shows a compact verification-code bar above the message, with the code and a **Copy code** button. A successful copy briefly shows **Copied**. This also works for recognized codes in older, read or archived mail, even when system notifications are off. MailX cannot tell whether the sender still accepts an old code. Unsupported formats or several possible codes do not offer a quick-copy answer.

### Copy from notifications

When notification contents are enabled, MailX can recognize codes in recent incoming messages and show each matching message separately. On Windows and macOS, choose **Copy code** on the system notification without opening the MailX window. Clicking the notification itself opens the message. Linux shows the code prominently in the notification text; use the MailX window to copy it.

MailX must remain running, including in the background. A notification's copy shortcut is available for up to five minutes and becomes unavailable after use, restart, account removal or disabling the relevant notifications. Open the email if the shortcut is unavailable. The operating system controls where the button appears and may require you to expand or hover over the notification.

**Settings → Notifications → Show notification contents** controls senders, subjects and codes in system notifications. Turning it off also disables their code buttons; account muting and the foreground notification setting apply. It does not disable copying inside MailX. Recognition happens locally and may briefly read a candidate message from your mail provider without marking it read. A copied code uses the system clipboard and may be retained by clipboard history or system sync.

### Mark as read or move mail to Trash after copying

Under **Settings → Mail → Enhancements**, **Mark email as read after copying a code** and **Move email to Trash after copying a code** are both off by default. Turn either on to apply the behavior to the list, Now page, reading pane, and system notification copy buttons. Ordinary text selection and copying (as well as automatic arrival copying) do not trigger these settings.

The email moves to the account's Trash only after copying succeeds, with a short **Undo** action. In MailX this appears in the copy result notice; a background notification copy provides a system Undo notification. The undo window is five seconds and does not restart when a notice is shown. If copying fails, the email stays. If copying succeeds but cleanup fails, MailX reports the two results separately.

This option never permanently deletes an email. If the message is already in Trash, or the account has no Trash folder, it is copied and kept. If a background Undo notice cannot be prepared, MailX tries to cancel cleanup; if cleanup has already started or cancellation fails, it tells you to check the email's state in MailX.

## App icon badge

MailX shows the unread count of the unified inbox on its app icon: in the Dock on macOS, in the launcher or dock on Linux, and on the taskbar button on Windows ("9+" past nine), where the tray icon also gets a blue dot. It is the same number the sidebar shows for the unified inbox, and it keeps updating while MailX runs in the background. Accounts whose unread count is not known yet are left out until it is. Turn it off, or choose which accounts are counted, under **Settings → Notifications → App icon badge**.

On Linux the badge appears only where the desktop shows launcher counts, for example KDE Plasma, or GNOME with Dash to Dock or Ubuntu Dock. On Windows the taskbar number shows while the main window has a taskbar button; when MailX runs in the background, the blue dot on the tray icon remains, and hovering over it shows the count.

On Windows and Linux desktops with a system tray, you can also turn on **Flash the tray icon** under **Settings → Notifications**. It is off by default. When on, the tray icon flashes when new mail arrives while MailX is in the background, and stops once you open the main window. It follows the same rules as notifications: nothing flashes while notifications are off or for muted accounts. The icon stays in place and switches between visible and transparent every half second. Windows 11 hides tray icons by default; turn MailX on under **Windows Settings → Personalization → Taskbar → Other system tray icons** to see it at a glance.

## Background operation, launch at login and updates

Closing the main window can keep MailX in the background or quit; it asks each time by default, and you can change that in General settings. On macOS, the Dock and menu bar icons are available by default, and **Show unread count in the menu bar** is on by default to display the unread count beside the menu bar icon whenever there is unread mail while keeping the Dock icon and Cmd+Tab (you can turn it off in General settings); if you enable **Hide from Dock in the background**, the menu bar icon also shows the unread count while MailX is hidden in the background. Choose **Open MailX** from its menu to restore the main window. Launch at login and start silently are both off by default; start silently only applies when the app starts automatically at login. When the system or desktop environment has no usable background entry, the main window appears instead of running with no way to get back.

Manage updates in **Settings → About**. MailX checks for updates shortly after launch and periodically while running, even if you turn off automatic updates.

- **Check for updates.** Select **Check for updates** to check now. If MailX is already up to date, a brief notification confirms it.
- **Update source:** Defaults to **GitHub**, with **CNB** available as a mirror. MailX falls back to the other source when the selected one is unreachable; release notes and project links stay on GitHub.
- **Automatic updates (default):** When the download finishes, select **Restart now** or keep working and let the update install when you quit MailX fully. Hiding the window does not install the update, and MailX never restarts on its own. **Cancel download** pauses automatic downloads for that version until you relaunch, download manually, or turn automatic updates off and back on.
- **Manual updates:** With automatic updates off, select **Update now** to review the release notes, then **Download update** to start downloading. Turning off automatic updates stops automatic downloads and unschedules their installation on quit; updates you chose to download still install on quit.
- **Installation result:** After a successful update, the main window shows the installed version once. **Release notes** opens that version's release notes right inside MailX (matching Simplified Chinese or English interface languages, with a link to the GitHub release), and you can revisit them under **Settings → About → What's new**. If installation did not complete, you can retry or download the installer from GitHub.

macOS, Windows and the AppImage support in-app updates. On deb / rpm, update from the release page or through the package manager you used to install MailX. System code signing and update package signing are two different things, and the installers may still trigger a first-run prompt from the system.

## About and feedback

Choose **About** in the **App** group in Settings to see your version and update options. Scroll down the menu if needed, or scroll across the top menu in a narrow window. The links in About open the [GitHub repository](https://github.com/GuqierMcl/MailX), [problem-report template](https://github.com/GuqierMcl/MailX/issues/new?template=bug_report.md), [feature-request template](https://github.com/GuqierMcl/MailX/issues/new?template=feature_request.md) and [release history](https://github.com/GuqierMcl/MailX/releases) in your system browser. If a link cannot be opened, use **Copy link** to open it yourself.

To report a problem or suggest a feature, sign in to GitHub if needed, fill in the template and submit it there. MailX does not automatically fill in your version or system details; include the information requested by the template.

### Local diagnostic logs

MailX writes diagnostic logs in the `logs/` subfolder of its data directory. On macOS the default is `~/Library/Application Support/MailX/logs/`. If you set `MAILX_DATA_DIR`, look in the `logs/` subfolder of that directory. MailX keeps the current `diagnostics.jsonl` and up to four previous files, `diagnostics.1.jsonl` through `diagnostics.4.jsonl`, at up to 1 MiB each.

MailX records app and mail core startup, sync failures, retries and recovery, the step and fixed reason of failed sign-ins, how much new mail arrived and whether it was announced, selected IMAP response counts, and where in the program an error happened as it runs. These logs remain available after a restart and stay on this device unless you share them. They contain no credentials, email addresses, folder names, message contents or raw server replies.

Under **Settings → Diagnostic logs** you can see how much has been recorded and the latest errors, then click **Export diagnostic logs**, choose a location and attach the resulting `mailx-diagnostics-*.jsonl` file to a report. The page lists the fields included in the export (time, version, random session ID, event and fixed error codes, anonymous account ID and backend type, timings and counts, error location or interface area) and what is not included (email addresses, passwords and authorization codes, message contents, folder names, raw server replies, and so on).

## Upgrading and keeping your data

MailX prepares your local data automatically when you first launch it after an update. Older versions may be unable to open data prepared by a newer version. To roll back, keep a copy of the data from before the update.

On macOS, the first upgrade from an earlier unsigned build to a signed one asks the system for keychain access once, to read the passwords MailX saved. Choose “Always Allow”; later updates do not ask again.

To keep a rollback copy before upgrading, **quit MailX completely** first, then copy the entire MailX data directory, including the database, any SQLite side files, settings and blob files — do not copy only `mailx.sqlite3`:

| Platform | Default data directory |
| --- | --- |
| macOS | `~/Library/Application Support/MailX` |
| Windows | `%APPDATA%\MailX` |
| Linux | `~/.local/share/MailX` (or the directory set by `XDG_DATA_HOME`) |

Passwords and authorization codes live in the system credential store, so copying the data directory does not copy credentials and is not a verified cross-machine migration or full restore. Automatic backup and one-click restore are not available yet; restoring an old backup can also involve mail that was already sent, so do not overwrite a working installation with an old copy.

If something goes wrong, describe the version, system, provider and steps in [Issues](https://github.com/GuqierMcl/MailX/issues), using made-up addresses and test mail; do not attach passwords, authorization codes, real mail or full private logs. Report security vulnerabilities through the private [security channel](../../SECURITY.md).
