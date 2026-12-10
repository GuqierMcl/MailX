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

## Running in the background and launch at login

Under **Settings → General**:

- **When closing the main window**: asks by default whether to keep running in the background or quit, or you can set a fixed choice. Staying in the background keeps new-mail alerts and external AI tool connections working.
- **Background power saving**: off by default. When enabled, the main window hides immediately and frees its memory once drafts are saved and pending work finishes. Reopening it in the meantime brings back the same window. If saving fails, your edits stay in the window for you to review when you return. A silent start loads the interface on demand.
- **Launch at login**: off by default. When enabled, you can also turn on **Start silently** so MailX starts quietly in the background.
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
- **What syncs**: mailbox account settings, sender aliases, signatures with inline images, email templates, local tags, contact and sender rules, and app preferences. Mail messages, drafts, and OAuth sign-in tokens are never uploaded; OAuth accounts sync their mailbox profile and simply ask you to sign in again on a new device.
- **Passwords and custom-connection safeguards**: non-OAuth mailbox passwords and AI or translation keys are **not** synced by default—you can opt in anytime and clear remote secrets whenever you like. Custom unencrypted connections or self-signed certificates imported onto a new device require your confirmation again before connecting.
- **Quiet background sync, sync now, and restore from remote**: changes sync automatically after a short pause, and you can also click **Sync now** to merge anytime or **Restore from remote** to replace selected local items with the remote vault (a local safety snapshot is saved automatically first, and local mail, archives, and drafts are never deleted). The top-right title bar stays quiet when healthy and fades in a cloud sync indicator only while syncing, on sync error, or when auto-sync needs unlocking. Joining an existing sync vault or restoring a `.mailxbak` file always shows a preview first and saves a local safety backup beforehand.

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
