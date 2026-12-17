---
title: Appearance, notifications & shortcuts
description: Customize theme and layout, control notifications and background behavior, and view keyboard shortcuts.
---

Press `Cmd + ,` (macOS) or `Ctrl + ,` (Windows / Linux), or open **Settings** from the app menu, to tailor MailX to your workflow. Click **MailX and the version number** at the bottom left of Settings to see updates and project information.

## Appearance and layout

Under **Settings → Appearance**:

- **Theme and accent color**: follow your system theme or pick light/dark mode, and choose a custom accent color.
- **Message list**: switch between **Split view** and **Single pane**, toggle **Group by date**, pick the **First day of the week**, adjust **List density** (Compact / Default / Comfortable), toggle **Show dividers**, set **Message preview lines**, and choose whether multi-account views identify each mailbox by name, a leading color bar, or a small account icon.
- **Fonts and sizes**: interface text (interface font size `14`–`20 px` and interface font) and message text (message font size `12`–`20 px` and message font) are configured separately, use sensible defaults out of the box, and can each be reset in one click. Open **Interface font** or **Message font** to search and pick any installed family, or go back to **Default font**. If the font list cannot be read, you can still type family names, separated by commas.
- **Now**: bring back hidden sections, or switch to a fixed order and drag sections where you want them.
- **Local tags**: under **Settings → Mail → Tags**, create tags, edit their names and colors, delete tags (without deleting mail), and reorder them for the sidebar by dragging or using the arrow buttons.

## Notifications and unread badge

Under **Settings → Notifications**:

- **Show notification contents**: shows senders, subjects and quick-copy verification code buttons in system notifications. Turn this off if you prefer private notifications on lock screens or during screen sharing.
- **Mute notifications and sender rules**: click a sender’s address in a message header and turn off **New mail notifications** to silence desktop alerts and verification code prompts from that sender; you can also jump directly from **Settings → Notifications → Muted senders** to **Settings → Contacts** to manage **Priority**, **Categories**, **Grouped**, **Muted**, and **Blocked** rules.
- **New mail notification scope**: choose under **Settings → Notifications** whether alerts fire for **All new mail** (default), **Main list only** (silencing folded Notifications and Newsletters), or **Priority senders only** (which also limits tray flashing and automatic verification code copying).
- **Focused Inbox and unread count scope**: under **Settings → Mail → Receiving**, toggle **Enable Focused Inbox** (on by default) and optionally turn on **Count only main-list mail in unread badges** (off by default) to exclude folded Notifications and Newsletters from sidebar Inbox unread counts and the app icon badge.
- **App icon badge**: shows the unified inbox unread count. Turn it off or pick which accounts count under **Settings → Notifications → App icon badge**. On macOS it appears on the Dock icon and on supported Linux desktops on the launcher icon. On Windows it appears on the taskbar button ("9+" past nine), and the tray icon gets a blue dot; hover over it to see the count.
- **Flash the tray icon (Windows)**: off by default. When on, the tray icon flashes when new mail arrives while MailX is in the background, and stops once you open the main window. Windows 11 hides tray icons by default; to see the dot and the flashing at a glance, turn MailX on under **Windows Settings → Personalization → Taskbar → Other system tray icons**.

## Receiving and offline reading

- **Background download (on by default)**: under **Settings → Receiving → Sync and offline**, MailX automatically downloads recent inbox messages — attachments included — to this device after syncing so they are ready to read and open offline. The **background download size limit** defaults to 1 MiB and can be raised to 5 / 10 / 20 MiB; messages above the limit are fetched on demand when opened. The feature can be turned off entirely and applies only to IMAP and Exchange accounts with on-demand body support.
- **Open attachments directly**: click an attachment's file name or its open button while reading a message and MailX opens it with the system default program. The copy lives in `opened-attachments` inside MailX's own data folder, in a folder per message and attachment, so two attachments sharing a file name never overwrite each other and your download folder is never touched; when a copy already exists and its read-only protection is still in effect, opening it again reuses that copy without downloading it again, and only when protection is no longer in effect does MailX download it again and restore protection. Programs and scripts (such as `.exe`, `.command`, or `.sh`, and executables disguised behind another extension) explain the risk and ask every time before they open; cancelling writes and opens nothing. Attachments of an encrypted message open too — the decrypted copy is plaintext and follows the retention window in **Attachment storage** below. Image attachments keep their in-app lightbox preview; the two do not interfere.
- **Local attachments (Settings → Mail → Receiving → Attachments)**: the files MailX saves on this computer when you open an attachment. To keep an attachment somewhere else, use Save as on the attachment; MailX always asks where to put it. It controls auto-download (on by default): when you read a message, attachments up to the chosen size limit are saved to the local attachment folder automatically so opening them later does not download them again; the limit can be 1 / 5 / 10 / 20 / 50 / 100 / 200 MB (200 MB maximum), and larger attachments are downloaded only when opened so they do not take up too much disk space. It also controls automatic cleanup, the retention window (7 / 30 / 90 / 180 / 365 days, 30 by default, counted from the last successful open), read-only protection (always on), and the storage location; it also shows the space used, opens the folder, and removes expired files now. The location defaults to MailX's own data folder (Application Support on macOS, AppData on Windows, the XDG data folder on Linux) and can be changed to another folder; moving it carries the saved attachments along, and ones another program is using stay behind with a note. With automatic cleanup off, MailX never removes a file on its own, and **Remove expired files** still only deletes files past the retention window; files another program is using are skipped and retried later. Read-only protection reduces ordinary mistakes.

## Network and proxy

Under **Settings → Network**, you can manage MailX’s default connection mode and see or override routes for email accounts, translation, AI services, and Sync & Backup in one place:

- **Application default route**: choose from three modes; changes take effect immediately:
  - **Default** (default choice): follows your operating system’s static proxy settings and bypass rules, connecting directly when no static proxy is enabled. If your network relies only on a PAC script, choose **Custom proxy** instead.
  - **Direct connection**: ignores the operating system’s static proxy and connects directly; system-level virtual network adapters (TUN) still handle traffic at the OS level.
  - **Custom proxy**: specify a proxy host, port, optional sign-in credentials, and whether remote message images may load through it. MailX never silently falls back to a direct connection if a proxy fails.
- **Connectivity test**: click the test button under **Default**, **Custom proxy**, or any feature’s dedicated proxy settings to verify reachability on the spot. Results show whether a system proxy was detected, the timing for each stage, and the failure reason, without sending any mail or account data.
- **Per-feature overrides**: mail translation and AI services follow the application default by default, and can be switched to **Direct connection** or a dedicated proxy under **Settings → Network**. Individual email accounts (including browser sign-in accounts) can override their route inside the collapsed **Advanced** section at the bottom of the account’s detail page. Sync & Backup manages its own connection route in its own settings and displays a summary on the Network page.
- **Cross-device sync (off by default)**: when cloud sync is set up, you can opt in to syncing **Network & proxy routes** from **Settings → Network** or **Settings → Sync & Backup**. Sync & Backup’s own connection route always stays local to prevent sync lockout, and proxy passwords sync only when sensitive credentials sync is also enabled.

## Running in the background and launch at login

Under **Settings → General**:

- **When closing the main window**: asks by default whether to keep running in the background or quit, or you can set a fixed choice. Staying in the background keeps new-mail alerts and external AI tool connections working.
- **Background power saving**: off by default. When enabled, the main window hides immediately and frees its memory once drafts are saved and pending work finishes. Reopening it in the meantime brings back the same window. If saving fails, your edits stay in the window for you to review when you return. A silent start loads the interface on demand.
- **Launch at login**: off by default. When enabled, you can also turn on **Start silently** so MailX starts quietly in the background.
- **Default email app**: check the current status under **Settings → General → Default email app** and register MailX as the system default mail handler. Clicking email (`mailto:`) links in other apps opens a prefilled MailX draft with recipients, subject, and body; when your compose mode is set to a new window and MailX is in the background tray, only the standalone composer window appears without pulling the main window over your browser. On Windows, clicking the button opens System Settings → Default apps so you can pick MailX (status refreshes automatically when you return); on macOS, a native confirmation sheet switches it directly. MailX never prompts on startup to become your default mail app.
- **Menu bar icon (macOS)**: click to open the menu. With the menu bar icon enabled, you can also turn on **Hide from Dock while running in the background**. Closing the main window then removes MailX from the Dock and Cmd+Tab. The menu bar shows the configured unread count. Choose **Open MailX** from the menu or launch the app again.

## Email signatures

When you create or edit a signature under **Settings → Sending**, you can pick one of two editing modes:

- **Visual**: the same simple editor you use when writing, good for text, links and ordinary pictures.
- **HTML source**: write or paste HTML directly, good for layouts from an online signature generator or copied from another mail app. Tables and common inline styles (colors, fonts, spacing, borders and so on) are kept, so the sent message looks the way you wrote it.

A few things to know about source signatures:

- While writing a message, a source signature is one read-only block: you can delete it as a whole or swap it for another signature, but you can't edit inside it. To change it, edit it in Settings.
- Switching a source signature back to Visual discards its tables and custom styles, and they can't be recovered once saved. MailX asks you to confirm first.
- Pictures embedded directly in the code are turned into the signature's inline images when you save. Pictures that point to a web address are not kept; download them and add them to the signature instead.
- Scripts, hidden content and floating positioning, which are unsafe or could cover the message, are removed automatically.

## Sync and backup

Under **Settings → Sync & Backup**, you can keep your MailX configuration in sync across devices or save offline encrypted backup files (`.mailxbak`):

- **Bring your own storage**: connect your own storage service—WebDAV (such as Nutstore or Nextcloud), S3-compatible object storage, GitHub Gist, Gitee, Gitea, GitLab, or CNB—and protect your data with a sync passphrase encrypted on your device before anything leaves your computer. On desktop, GitHub Gist can also leave the token blank to reuse your local GitHub CLI (`gh`) sign-in without saving a token. You can also export and restore local `.mailxbak` encrypted backups without connecting any cloud storage.
  - For **Nutstore (Jianguoyun) WebDAV**, use a third-party app password generated under Account Info → Security Options (not your login password), and create the target top-level folder (such as `mailx`) in Nutstore first or point the URL to an existing folder.
  - For code hosting providers, create a minimal-scope access token: `gist` for GitHub, `gists` for Gitee, `write:repository` for Gitea, `write_repository` for GitLab, and `repo-code:rw` for CNB.
- **What syncs**: mailbox account settings, sender aliases, signatures with inline images, email templates, local tags, contact and sender rules, and app preferences. Network and proxy routes are **not** synced by default and can be opted in anytime (Sync & Backup’s own connection route always stays local). Mail messages, drafts, and OAuth sign-in tokens are never uploaded; OAuth accounts sync their mailbox profile and simply ask you to sign in again on a new device.
- **Passwords and custom-connection safeguards**: non-OAuth mailbox passwords and AI or translation keys are **not** synced by default—you can opt in anytime and clear remote secrets whenever you like. Custom unencrypted connections or self-signed certificates imported onto a new device require your confirmation again before connecting.
- **First-time setup and recovery key**: when initializing a new sync vault on an empty remote location, the passphrase you choose derives encryption keys locally (separate from your storage login). Right after the vault is created, MailX displays the 24 English words that make up your recovery key so you can copy them or save them to a text file (desktop asks where to save; the web app downloads it); you can also view it anytime later via **View recovery key**. On other devices joining that vault, enter the same sync passphrase to unlock and merge. If you forget your sync passphrase, click **Forgot your passphrase?** in the unlock window, enter the saved recovery key, and set a new passphrase—synced data does not need to be re-encrypted, and `.mailxbak` backups open with the recovery key too. The recovery key is as important as the passphrase: it unlocks all synced data, so keep it offline and never screenshot or share it. It keeps working after you reset the passphrase with it.
- **Quiet background sync, sync now, and restore from remote**: changes sync automatically after a short pause, and you can also click **Sync now** to merge anytime or **Restore from remote** to replace selected local items with the remote vault (a local safety snapshot is saved automatically first, and local mail, archives, and drafts are never deleted). The top-right title bar stays quiet when healthy and fades in a cloud sync indicator only while syncing, on sync error, or when auto-sync needs unlocking. Joining an existing sync vault or restoring a `.mailxbak` file always shows a preview first and saves a local safety backup beforehand.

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

To send encrypted or signed mail, see [Writing mail](writing.md#encrypting-and-signing).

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
| `V` | Move to folder |
| `L` | Tag message |
| `S` | Add or remove star |
| `U` | Mark read or unread |
| `#` / `Delete` | Delete message |
| `R` / `A` / `F` | Reply / Reply all / Forward |
| `Cmd/Ctrl + A` | Select all messages in the list |
| `Cmd/Ctrl + B` | Collapse or expand the sidebar |
| `Cmd/Ctrl + J` | Open or close the AI assistant (or AI writing menu while composing) |
| `Cmd/Ctrl + ,` | Open Settings |
| `Esc` | Return to list / exit selection / stop AI reply |
| `?` | Show all shortcuts |

:::tip
If you use voice input or assistive tools and want to avoid accidental presses, turn off single-key shortcuts under **Settings → Keyboard shortcuts**. Shortcuts with `Cmd/Ctrl` and `Esc` keep working.
:::
