---
title: Appearance, notifications & shortcuts
description: Customize theme and layout, control notifications and background behavior, and view keyboard shortcuts.
---

Press `Cmd + ,` (macOS) or `Ctrl + ,` (Windows / Linux), or open **Settings** from the app menu, to tailor MailX to your workflow. Click **MailX and the version number** at the bottom left of Settings to see updates and project information.

To find a setting quickly, type a title, description or category into the **Search settings** box at the top of the settings navigation (Pinyin initials work for Chinese, and either language can be searched from the other interface). Results list concrete settings with their category; click a result or press Enter to jump to that section, scroll to the setting and briefly highlight it. Your search text stays, so you can go on to the other results; in a narrow window the list folds away first, and clicking the search box brings it back. Press Esc or the clear button in the search box to clear the search and return to the normal navigation.

## Self-hosted workspace

- **Account & Security** shows when your session expires. Change the local password, manage two-factor authentication and recovery codes, or sign out other browsers.
- **Server** shows the version, startup status, body origin and source of the master key. Configure access origins, trusted proxies, outbound connections, OIDC, remote MCP and update checks. After changing access settings, sign in at the confirmation address and confirm within five minutes.
- **MCP** manages tool permissions, clients and personal access tokens. Confirm the primary origin and choose an authorization mode in **Server**, then grant tool access and the optional permission to move messages to Trash.

See [Self-hosting](/en/docs/self-hosting/) for setup and [Migration](/en/docs/self-hosting-migration/) for restoring settings and mail from an earlier installation.

## Appearance and layout

Under **Settings → Appearance**:

- **Theme, app icon, and accent color**: follow your system theme or pick light/dark mode, choose freely between the black and white app icons (applied immediately to active windows, Dock, or system tray on desktop; installed Windows builds also update Start Menu and pinned taskbar shortcuts—if an already-pinned taskbar icon stays cached by Windows, re-pin it or reopen MailX), and pick a custom accent color.
- **Window translucency** (macOS desktop only) is on by default, letting the background show through the sidebar and title bar in windowed mode. Entering full screen or turning this off switches to a steady solid color, and leaving full screen restores your preference. Changes apply immediately to the main window and separate compose windows.
- **Sidebar**: under **Interactive motion**, choose **Full** (default: hover icon animations and sliding selection), **Selection only**, or **Off** (expand/collapse transitions remain active, and system Reduce Motion is always respected); under **Folder hierarchy**, choose **Standard** (default: guide lines, with the arrow at the end of the row) or **Compact** (no guide lines, tighter indentation, and the arrow before the folder icon); below that, drag items or use the per-row quick actions to organize **Now**, **Inbox**, **Unread**, **Starred**, **Drafts**, **Sent**, **Contacts**, **Archive**, **Junk**, and **Trash** across **Fixed at top** (stays fixed above the scrolling list), **Main list**, **More**, or **Hidden** in any order (you can also right-click any entry in the sidebar to move it; Inbox always stays visible in Fixed at top or Main list, hidden entries remain reachable from the command palette `Cmd/Ctrl + K`, and you can reset to defaults in one click).
- **Message list**: switch between **Split view** and **Single pane**, toggle **Group by date**, pick the **First day of the week**, adjust **List density** (Compact / Default / Comfortable), toggle **Show dividers**, set **Message preview lines**, and choose whether multi-account views identify each mailbox by name, a leading color bar, or a small account icon.
- **Fonts and sizes**: interface text (interface font size `14`–`20 px` and interface font) and message text (message font size `12`–`20 px` and message font) are configured separately, use sensible defaults out of the box, and can each be reset in one click. Open **Interface font** or **Message font** to search and pick any installed family, or go back to **Default font**. If the font list cannot be read, you can still type family names, separated by commas.
- **Now**: bring back hidden sections, or switch to a fixed order and drag sections where you want them.
- **Local tags**: under **Settings → Mail → Tags**, create tags, edit their names and colors, delete tags (without deleting mail), and reorder them for the sidebar by dragging or using the arrow buttons.

## Notifications and unread badge

Under **Settings → Notifications**:

- **Show notification contents**: shows “Sender · Account name”, subjects and quick-copy verification code buttons on single-message alerts so multi-account arrivals are easy to tell apart. Turn this off if you prefer private notifications on lock screens or during screen sharing.
- **Mute by account or sender**: silence an entire account’s new-mail notifications, verification code prompts, and tray flashing under **Settings → Notifications → By account**, in **Settings → Accounts**, or from the account’s right-click menu in the sidebar. You can also click a sender’s address in a message header and turn off **New mail notifications** to mute a single sender, or jump directly from **Settings → Notifications → Muted senders** to **Settings → Rules** to manage **Incoming rules**, **Priority**, **Categories**, **Grouped**, **Muted**, and **Blocked** rules.
- **New mail notification scope**: choose under **Settings → Notifications** whether alerts fire for **All new mail** (default), **Main list only** (silencing folded Notifications and Newsletters), or **Priority senders only** (which also limits tray flashing; automatic verification code copying runs independently when enabled).
- **Inbox view and unread count scope**: under **Settings → Mail → Receiving**, choose between **Focused List** (default) and **Simple List**, and optionally turn on **Count only main-list mail in unread badges** (off by default) to exclude folded Notifications and Newsletters from sidebar Inbox unread counts and the app icon badge.
- **Check for new mail interval**: under **Settings → Mail → Receiving**, choose the global **Check for new mail** interval (Every 30 seconds, Every 1 minute by default, Every 3 / 5 / 15 minutes, or Manual only), or override it per account under **Settings → Accounts**. While running in the background, your inbox stays on the chosen cadence for new mail and cross-device read state convergence; choosing **Manual only** turns off automatic polling and push until you refresh or open a folder.
- **App icon badge**: shows the unified inbox unread count. Turn it off, pick which accounts count, or choose whether to **Include due reminders** (on by default without double-counting unread mail) under **Settings → Notifications → App icon badge**. On macOS it appears on the Dock icon and on supported Linux desktops on the launcher icon. On Windows it appears on the taskbar button ("9+" past nine), and the tray icon gets a blue dot; hover over it to see the count. In the self-hosted Web app, you can enable browser notifications and display the unread count in the browser tab title (for example, `(3) MailX`).
- **Reminders & follow-ups**: due snoozed messages and overdue reply watches are reminders you scheduled yourself, so they bypass priority-only filters, muted accounts/senders, and foreground suppression. Under **Settings → Notifications → Reminders & follow-ups**, toggle **Send system notifications** (including startup catch-up if missed while closed; Windows and macOS native notifications also include **Snooze 1 hour** and **Got it / End watch** quick actions), **In-app top reminder banner**, and Windows **Flash tray icon**.
- **Flash the tray icon (Windows)**: off by default. When on, the tray icon flashes when new mail arrives while MailX is in the background, and stops once you open the main window or handle those new messages from notifications (or once they are read, archived, moved out of Inbox, or deleted on another device and synced). Windows 11 hides tray icons by default; to see the dot and the flashing at a glance, turn MailX on under **Windows Settings → Personalization → Taskbar → Other system tray icons**.
- **Notification quick actions (Windows and macOS)**: **Star**, **Mark read**, and **Archive** are enabled by default; you can also add **Delete** or uncheck any button. Buttons appear only on single new-mail notifications when **Show notification contents** is enabled (and are previewed by **Send test notification** without touching real mail). **Delete** only moves mail to Trash and never deletes permanently. On macOS, hover over a notification to reveal the action button, or an **Options** menu when multiple actions are selected; verification-code notifications on macOS keep a single **Copy code** button for one-click copying even when quick actions are enabled.

## Network and proxy

Under **Settings → Network**, you can manage MailX’s default connection mode and see or override routes for email accounts, translation, AI services, and Sync & Backup in one place:

- **Application default route**: choose from three modes; changes take effect immediately:
  - **Default** (default choice): follows your operating system’s static proxy settings and bypass rules, connecting directly when no static proxy is enabled. If your network relies only on a PAC script, choose **Custom proxy** instead.
  - **Direct connection**: ignores the operating system’s static proxy and connects directly; system-level virtual network adapters (TUN) still handle traffic at the OS level.
  - **Custom proxy**: specify a proxy host, port, optional sign-in credentials, and whether remote message images may load through it. MailX never silently falls back to a direct connection if a proxy fails.
- **Connectivity test**: click the test button under **Default**, **Custom proxy**, or any feature’s dedicated proxy settings to verify reachability on the spot. Results show whether a system proxy was detected, the timing for each stage, and the failure reason, without sending any mail or account data. This test only verifies the HTTPS 443 path; mail sync uses each account’s own mail server ports, so use **Connection check** in account details to verify the actual incoming and outgoing servers. Post-sign-in and sync connection failures show route- and endpoint-aware guidance (for example, a proxy node that allows 443 but blocks mail ports, a restricted direct connection, or a certificate check failure) along with **Check connection** and **Change network route** actions.
- **Per-feature overrides**: mail translation and AI services follow the application default by default, and can be switched to **Direct connection** or a dedicated proxy under **Settings → Network**. Individual email accounts (including browser sign-in accounts) can override their route inside the collapsed **Advanced** section at the bottom of the account’s detail page. Sync & Backup manages its own connection route in its own settings and displays a summary on the Network page.
- **Cross-device sync (off by default)**: when cloud sync is set up, you can opt in to syncing **Network & proxy routes** from **Settings → Network** or **Settings → Sync & Backup**. Sync & Backup’s own connection route always stays local to prevent sync lockout, and proxy passwords sync only when sensitive credentials sync is also enabled.

## Running in the background and launch at login

Under **Settings → General**:

- **When closing the main window**: asks by default whether to keep running in the background or quit, or you can set a fixed choice. Staying in the background keeps new-mail alerts and external AI tool connections working.
- **Background power saving**: off by default. When enabled, the main window hides immediately and frees its memory once drafts are saved and pending work finishes. Reopening it in the meantime brings back the same window. If saving fails, your edits stay in the window for you to review when you return. A silent start loads the interface on demand.
- **Graphics compatibility mode (Linux)** is off by default. Try it if the graphics process repeatedly crashes when you close a window. It applies only to this device and may make scrolling and switching views less smooth. Quit MailX completely and reopen it after changing this setting.
- **Launch at login**: off by default. When enabled, you can also turn on **Start silently** so MailX starts quietly in the background.
- **Default email app**: check the current status under **Settings → General → Default email app** and register MailX as the system default mail handler. Clicking email (`mailto:`) links in other apps opens a prefilled MailX draft with recipients, subject, and body; when your compose mode is set to a new window and MailX is in the background tray, only the standalone composer window appears without pulling the main window over your browser. On Windows, clicking the button opens System Settings → Default apps so you can pick MailX (status refreshes automatically when you return); on macOS, a native confirmation sheet switches it directly. MailX never prompts on startup to become your default mail app.
- **Menu bar icon (macOS)**: on by default; click to open the menu. With the menu bar icon enabled, **Show unread count in the menu bar** is on by default to keep the unread count next to the menu bar icon whenever there is unread mail while retaining the Dock icon and Cmd+Tab (following your **Notifications → App icon badge** settings), and can be turned off if preferred; you can also turn on **Hide from Dock while running in the background** so closing the main window removes MailX from the Dock and Cmd+Tab while showing the configured unread count in the menu bar. Choose **Open MailX** from the menu or launch the app again to restore the window.

## Email signatures

When you create or edit a signature under **Settings → Sending**, you can pick one of two editing modes:

- **Visual**: the same simple editor you use when writing, good for text, links and ordinary pictures. A short light-blue divider is added above visual signatures by default (skipped if one is already present); you can turn this off under **Settings → Sending → Global default signatures**.
- **HTML source**: write or paste HTML directly, good for layouts from an online signature generator or copied from another mail app. Tables and common inline styles (colors, fonts, spacing, borders and so on) are kept, so the sent message looks the way you wrote it.

A few things to know about source signatures:

- While writing a message, a source signature is one read-only block: you can delete it as a whole or swap it for another signature, but you can't edit inside it. To change it, edit it in Settings.
- Switching a source signature back to Visual discards its tables and custom styles, and they can't be recovered once saved. MailX asks you to confirm first.
- Pictures embedded directly in the code are turned into the signature's inline images when you save. Pictures that point to a web address are not kept; download them and add them to the signature instead.
- Scripts, hidden content and floating positioning, which are unsafe or could cover the message, are removed automatically.

## Sync and backup

Under **Settings → Sync & Backup**, you can keep your MailX configuration in sync across devices or save offline encrypted backup files (`.mailxbak`):

- **Bring your own storage**: connect your own storage service—WebDAV (such as Nutstore or Nextcloud), S3-compatible object storage, GitHub Gist, Gitee, Gitea, GitLab, or CNB—and protect your data with a sync passphrase encrypted on your device before anything leaves your computer. On desktop, GitHub Gist can also leave the token blank to reuse your local GitHub CLI (`gh`) sign-in without saving a token. Once connected, click **Edit** anytime to view or update your connection details, token, sync proxy, or switch storage providers, or click **Disconnect** directly to unbind this device. You can also export and restore local `.mailxbak` encrypted backups without connecting any cloud storage.
  - For **Nutstore (Jianguoyun) WebDAV**, use a third-party app password generated under Account Info → Security Options (not your login password), and create the target top-level folder (such as `mailx`) in Nutstore first or point the URL to an existing folder.
  - For code hosting providers, create a minimal-scope access token: `gist` for GitHub, `gists` for Gitee, `write:repository` for Gitea, `write_repository` for GitLab, and `repo-code:rw` for CNB.
- **What syncs**: organized into **Everyday configuration & personal data** (on by default: accounts, sender aliases, account order, special folder roles, and pinned/ordered folders; contacts, groups, sender grouping rules, and hidden suggestions; custom categories, tags and per-message tag bindings, sender rules, and incoming mail rules; signatures and templates; app preferences including Profiles, sidebar navigation layout and per-account Archived placement, Now backdrop, and muted senders/badge exclusions; and OpenPGP public keys plus per-address default encrypt/sign settings) and **Opt-in across devices** (off by default: sensitive credentials including non-OAuth mailbox passwords, API keys, and OpenPGP personal secret keys; network and proxy routes; and offline download ranges, while Sync & Backup’s own connection route always stays local). Mail bodies, drafts, local archives, AI chat history, window geometry and local paths, local MCP toggles, and OAuth tokens are never uploaded; OAuth accounts sync their mailbox profile and simply ask you to sign in again on a new device.
- **Passwords, private keys, and custom-connection safeguards**: non-OAuth mailbox passwords, AI or translation keys, and OpenPGP personal secret keys are **not** synced by default—you can opt in anytime under **Sensitive credentials & keys** and clear remote secrets whenever you like (clearing cloud secrets never deletes local passwords or OpenPGP private keys; synced OpenPGP secret keys are re-protected on each receiving device with a fresh local secret-store passphrase). Server certificate fingerprints you explicitly trusted on one device (such as a corporate self-signed certificate) sync with your encrypted settings and only ask again if the certificate or server endpoint changes, whereas unencrypted (plaintext) connections still require your confirmation on each new device before connecting.
- **First-time setup and recovery key**: when initializing a new sync vault on an empty remote location, the passphrase you choose derives encryption keys locally (separate from your storage login). Right after the vault is created, MailX displays the 24 English words that make up your recovery key so you can copy them or save them to a text file (desktop asks where to save; the web app downloads it); you can also view it anytime later via **View recovery key**. On other devices joining that vault, switch to **Connect existing vault** to unlock and merge with your sync passphrase—or choose **24-word recovery key** right in the setup modal if you forgot your passphrase (pasting the exported text file or numbered words is supported) to verify the remote vault and set a new passphrase. When already connected (locked or unlocked), you can also click **Reset with recovery key** (or switch from **Change passphrase**) to set a new passphrase without re-encrypting synced data. For a manual `.mailxbak` export, save the passphrase you choose for that file separately. The recovery key is as important as the passphrase: it unlocks all synced data, so keep it offline and never screenshot or share it. It keeps working after you reset the passphrase with it.
- **Quiet background sync, sync now, and restore from remote**: changes sync automatically after a short pause, and you can also click **Sync now** to merge anytime or **Restore from remote** to replace selected local items with the remote vault (MailX first tries to save a local settings snapshot and keeps your mail, archives and drafts). The top-right title bar stays quiet when healthy and fades in a cloud sync indicator only while syncing, on sync error, or when auto-sync needs unlocking. When you first join an existing vault with no mail accounts on this device, unlocking it immediately merges the selected settings. If you already have accounts, MailX shows a merge preview first. You can also preview a `.mailxbak` file before restoring it. When you confirm a merge or import, MailX attempts to save a local settings snapshot.

## Mail storage and backup (self-hosted Web)

Choose **Take a tour** beside the heading (a question mark on narrow screens). Five steps cover choosing a mailbox and scope, checking coverage, deciding how to back up and finding copies. Open **More tours** for automatic backups, search and export, troubleshooting, cleanup and restore, the reading cache or reconnecting a mailbox. Esc dismisses an open calendar or list first, then exits the tour. Reopening starts at step one.

Use **Settings → Mail storage and backup** to manage reading prefetch and [automatic backup](self-hosting.md) separately. Receiving and account settings link to the same page. Use Backup overview to switch mailboxes or browse a historical source. Back up now runs once. Apply selected scope updates the saved policy. Choose a default prefetch window and optional mailbox overrides. Clearing a folder keeps prefetch enabled. Clearing all resets both the default and overrides. Review affected accounts and sync preferences first. Both actions preserve backups and local POP3 originals. Automatic backup settings apply only to this instance.

## Offline storage (desktop)

Under **Settings → Mail → Offline storage**, manage both where MailX keeps your local data and how much space cached message bodies use:

- **Data storage location (desktop)**: see the active data folder and mode (Default / Custom / Portable) and open it in your file manager. Standard installs can click **Change folder…** to move your mail database, cached bodies and attachments, settings, and offline copies to another drive, or switch directly to an existing MailX data folder (helpful after reinstalling your OS). Migration runs automatically after a clean restart before the core opens, verifies integrity, and keeps the previous folder intact until you confirm whitelist cleanup. Prefer a local non-synced folder rather than a real-time cloud-sync directory so background sync locks do not corrupt the local database. If a custom external drive is disconnected on startup, MailX never silently creates an empty database in the default folder—it offers Retry, Choose data folder, and Restore default location right on the startup screen; if local database or search index corruption is detected on startup, the startup screen also offers an automatic backup-and-repair option. Portable builds always store data in the adjacent `data` folder.
  - If repair requires rebuilding the database, MailX cancels queued message deletions, including requests that started but have no known outcome. It cannot undo actions already completed on the mail server. Sync first, then check the originals, Trash and local copies before deciding whether to delete again. If MailX cannot safely recover message move records, it stops the repair and keeps the original database.
- **Offline cache usage**: see how much space all cached remote message bodies on this computer take up (including content cached automatically via **Download messages for offline reading** and content saved with a folder's right-click **Offline → Keep this folder offline** or **Download offline bodies now**), including total usage, message count, and usage by folder.
- **Clear all offline cache**: deletes all cached remote message bodies, turns off keep-offline for every folder, and resets global and enabled per-account **Download messages for offline reading** settings to **On open only** to free local space; the mail itself stays in your mailbox and is not deleted.
- **Cross-device sync (off by default)**: per-folder keep-offline switches and cached message bodies always stay on this computer; global and per-account **Download messages for offline reading** ranges also stay local by default and can be opted into cloud sync anytime under **Settings → Offline storage** or **Settings → Sync & Backup**.

## OpenPGP keys

Under **Settings → Mail Encryption** you can keep your OpenPGP keys in MailX, the same kind of keys Thunderbird, GnuPG and other OpenPGP apps use. This protects the mail itself; it is separate from the passphrase under **Sync & Backup**, which encrypts synced settings.

- **Create key…**: makes a new key for one of your addresses. ECC (Curve25519) is recommended; RSA is there for contacts on old software. Choose how long it stays valid (three years by default). If the address has no personal key yet, the new key becomes it.
- **Import keys…**: paste a key block, or choose a key file (`.asc`, `.gpg`, `.pgp` or `.key`). MailX shows which keys it found; untick the ones you don't want. A file can hold several keys, and both your own keys (with their secret key) and your contacts' public keys can be imported.
- **Find key online…**: looks up a contact's public key by email address, first at their own mail domain, then at keys.openpgp.org, using the connection settings of one of your accounts. Nothing is looked up unless you search. Compare the fingerprint with your contact before relying on a key you found.
- **Secret key password**: if your secret key is protected, enter its current password once. MailX then protects the key with its own password kept in your system's credential store, and does not save yours.
- **Personal keys**: choose which of your keys belongs to each of your addresses, and whether new messages from that address start encrypted or signed.
- **Details and sharing**: click a key to see its fingerprint, algorithm, expiry date and subkeys. Use the copy button to copy its public key and send it to others.
- **Change expiry…, Back up secret key…, Revoke…**: for your own keys. A backup is saved to a file you choose, protected with a new password you type twice; you need both the file and the password to restore the key. Revoking is permanent: the key can still open old mail, but contacts stop using it once they get your updated public key. After changing the expiry or revoking, copy and share the public key again.
- **Delete**: deleting a key with a secret key asks you to confirm. Without a backup you can no longer read mail encrypted to that key.

### Reading encrypted mail

When you open a message encrypted with OpenPGP, either as an encrypted attachment (PGP/MIME, what Thunderbird sends) or a `-----BEGIN PGP MESSAGE-----` block in the text, MailX decrypts it with your imported secret key and shows it in place of the encrypted content:

- A line above the text says whether it was signed and by whom. A signature from a key whose address is not the sender's, or from an expired or revoked key, is marked with a warning. A key you haven't imported is shown as unknown.
- Files inside the encrypted message are listed below it and can be saved one by one.
- Formatted messages keep their formatting and the pictures inside them. Pictures from the internet are never loaded in a decrypted message, and it can't be translated.
- The decrypted content is not saved anywhere: it is not searchable, and it is decrypted again each time you open the message.
- If none of your keys fits, MailX says which key the message was encrypted to and shows the message as it arrived.

- If only part of a message's text is encrypted, only that part is shown, with a note that the rest wasn't encrypted.

Signed messages that are not encrypted show the same signature line above the message. A signature only counts when it covers everything the message shows; a signed block next to other text or a formatted version is not reported as signed.

To send encrypted or signed mail, see [Writing mail](/en/docs/writing/#encrypting-and-signing).

## Diagnostic logs

Under **Settings → About → Diagnostic logs**, MailX summarizes the errors it records automatically so you can attach diagnostics to a report:

- **Recorded logs and recent errors**: the page shows the number of recorded events, how many are errors, space used, the time of the latest error, and the 10 most recent errors (such as sync failures, message body load failures, interface render failures or internal errors). The exported file holds every record.
- **Export diagnostic logs**: click **Export diagnostic logs** and choose where to save the `mailx-diagnostics-<date>-<time>.jsonl` file. It contains the current and older diagnostic records in time order and can be attached to a report; cancelling the save dialog writes nothing.
- **Fields included and excluded**: the export contains only time, app version, a random session ID, event type and fixed error codes, allowlisted response Content-Type values, an anonymous numeric account ID and backend type (IMAP / Exchange / POP3), timings and byte/retry counts, source error locations and interface area names. It never contains email addresses, account display names, passwords, authorization codes, sync passphrases, AI keys, message subjects or bodies, attachments, verification codes, folder names, raw server replies, or model input and output. Logs stay on this device, are never uploaded automatically, and records older than 30 days are removed automatically.

## Keyboard shortcuts

When you are not typing in a text box in the main window, press `?` anytime to see every shortcut:

| Shortcut | Action |
| --- | --- |
| `J` / `↓` | Next message |
| `K` / `↑` | Previous message |
| `Enter` / `O` | Open the first message |
| `/` | Search mail |
| `⌘K` (Mac) · `Ctrl+K` (Windows and Linux) | Open the command palette to search mail or switch profiles |
| `⌘1–6` (Mac) · `Ctrl+1–6` (Windows and Linux) | Switch to the profile assigned to that number in the desktop app |
| `E` | Archive (or move back to inbox) |
| `P` | Set aside (or return to inbox) |
| `V` | Move to folder |
| `L` | Tag message |
| `S` | Add or remove star |
| `U` | Mark read or unread |
| `#` / `Delete` | Delete message |
| `R` / `A` / `F` | Reply / Reply all / Forward |
| `Cmd/Ctrl + A` | Select all messages in the list |
| `Cmd/Ctrl + B` | Collapse or expand the sidebar |
| `Cmd/Ctrl + J` | Open or close the AI assistant (or AI writing menu while composing) |
| `Cmd/Ctrl + P` | Print the current message or expanded conversation (or Save as PDF) |
| `Cmd/Ctrl + ,` | Open Settings |
| `Esc` | Return to list / exit selection / stop AI reply |
| `?` | Show all shortcuts |

:::tip
If you use voice input or assistive tools and want to avoid accidental presses, turn off single-key shortcuts under **Settings → Keyboard shortcuts**. Shortcuts with `Cmd/Ctrl` and `Esc` keep working.
:::
