---
title: Reading and organizing
description: Use Now, the unified inbox, date grouping, conversation view, verification code copying and search.
---

Once your mailboxes are added, MailX syncs your recent mail and brings everything together in one clean workspace.

## Start with Now

**Now**, at the top of the sidebar, gives you a quick overview of your day: anything that needs attention, local drafts, verification codes from the last 15 minutes, new mail and recent activity. Everything on this page is worked out on your computer and never sent anywhere.

- Click any item to jump straight to that email or draft; hover over an unread row to star, mark read or archive in place, or use the per-account unread pills to jump directly into an account's inbox. When Focused Inbox is enabled, unread rows prioritize main-list mail alongside clickable **Notifications** and **Newsletters** unread pills.
- Click **···** at the right of a section's title to **Hide for today** (it comes back automatically when there is something new) or **Don't show again**.
- Under **Settings → Now**, choose or preview the backdrop's ambient scene (automatic by time of day or any of the four fine-line scenes), turn hidden sections back on, or switch the order from Automatic to Fixed and drag sections into the order you prefer.
- Prefer to open straight into your inbox? Change it under **Settings → General → Open at startup**.

## Unified inbox and account folders

- The top of the sidebar brings together **Inbox**, **Starred**, **Drafts** and **Sent** from all your accounts, with Archive, Junk and Trash under **More**.
- Each mailbox is listed below; expand one to browse all of its folders on the server. An account’s unread count adds up its inbox and other ordinary folders; unread mail in Junk, Trash, Drafts and Sent is not counted, and those folders show no number either — Junk shows a dot instead when something in it is unread.
- **Mark all as read from the sidebar**: right-click any folder, local **Archived** view, mailbox account, or top **Inbox / Archive / Junk / Trash** view (or press the Menu key / `Shift+F10`) and choose **Mark all as read**. On a folder, this automatically includes its subfolders; on **Inbox**, it leaves locally **Archived** and **Snoozed** mail untouched; **Drafts** and **Sent** do not show this action. Single folders or per-account Archived views with 50 or fewer known unread messages finish right away with a toast, while larger batches, unknown counts, whole accounts, and cross-account views ask for confirmation first.
- Want more room to read? Click the sidebar toggle in the title bar or press `Cmd/Ctrl + B` to collapse it into a narrow column of icons.
- Each folder's first sync brings in the most recent **30 days** of mail (up to 1,000 messages). Unread mail older than that is brought in too (the newest 500), so an old unread message still appears in the unread view. Messages you open are saved on your computer so you can read them offline later. A pale green check next to a subject means the message and its attachments are fully saved on your computer, so you can read and export them offline.
- On desktop, **Settings → Mail → Enhancements → Download recent inbox messages in advance** is off by default. Turn it on to save small messages (up to 1 MiB including attachments) from the newest 20 in each IMAP or Exchange inbox after syncing. Opening mail takes priority. These downloads preserve unread status and follow your existing remote picture settings when you open the message.
- **Local folders** at the bottom of the sidebar live only on this computer and never touch a server. The group stays hidden until you create the first one. Create, rename or delete them under **Settings → Local folders**, or hover the group title and click **+**. Deleting a folder moves its mail to Trash first; it is deleted for good only when Trash is emptied.
- Under **Settings → Local folders** you can import `.eml` or `.mbox` files; the toast after the import can undo the whole batch. A whole local folder exports losslessly as mbox. For a single message, choose **Save as .eml…** in the right-click menu or the reading pane toolbar.

Swipe across a message with two fingers in any mailbox folder, in Starred or in a contact’s message list. These lists share the same settings. By default, swipe right to toggle read status. Swipe left to archive an inbox message or return a locally archived message to the inbox. A direction is available only when the message supports its assigned action. Local drafts and the Outbox use their own compose actions. The row shows the action as you swipe. A little sideways drift while you scroll vertically leaves the row in place, and the gesture needs a clear horizontal movement. Slide back below the threshold to cancel. You can hold the highlighted action in place and lift your fingers to apply it. Lift-to-apply works on macOS, Windows Precision Touchpads and Linux drivers that report the end of smooth scrolling. If your device reports only scroll movement, swipe to reveal the action, then click it. On Linux, a missing end signal cancels the first preview after a pause. Swipe again to reveal the button. Under **Settings → Mail → Enhancements**, you can assign either direction to read/unread, archive, snooze, delete, star, AI summary or AI translation, or turn it off. AI actions open the message in the reader. For AI translation, select **AI model** in Translation settings.

## Profiles

Create a profile from the switcher at the top of the sidebar, or open **Accounts → Profiles**. Name it and pick the mailboxes to include. An account can belong to several profiles. Choose a default sending account when the group has more than one.

Switch profiles to change which accounts appear in your inbox, search, drafts and Now. Counts and bulk actions follow the selected group. **All Accounts** shows every mailbox, and your last selection is restored when you reopen MailX. Deleting a profile keeps its mailboxes and messages.

In the desktop app, press **⌘1–6** on Mac or **Ctrl+1–6** on Windows and Linux to switch directly to an assigned profile. You can use the shortcut while browsing mail or inside the picker, even when a search has hidden that profile. An open draft keeps its sender and contents. While typing in a draft or another text field outside the picker, these shortcuts are inactive.

The picker starts with **All Accounts**, followed by numbered profiles in shortcut order, then unassigned profiles in their saved order. Switching moves only the checkmark. On Mac, **View → Profiles** uses the same profile order and places **All Accounts** just below the numbered profiles. Opening the picker and pressing Return keeps the current profile. Typing an exact name highlights it without moving any rows. Use the arrow keys to choose another match.

Choose an available number or **None** under **Keyboard Shortcut** when creating or editing a profile in the desktop app. Each number stays with its profile after renaming, reordering, or restarting. Deleting a profile frees its number. In **Accounts → Profiles**, each row shows its mailboxes and any assigned shortcut. Click the row or focus it and press **Return** to edit. To move a profile, choose **Reorder**, use its up or down button, then choose **Done**. Creating from **Manage Profiles** leaves the manager open so you can add another. **All Accounts** has no number.

From the main window, press **Ctrl+K** (**⌘K** on Mac), type the full command such as **Switch to Work**, and press **Return** to switch. Typing just **Work** still searches your mail.

Local folders can be opened from any profile. Your accounts keep syncing and sending queued mail in the background, and alerts follow your existing notification settings. Opening an alert for another account switches the view to **All Accounts**. In a custom profile, the assistant can still use all accounts you've authorized for it.

## Focused Inbox and smart categories

MailX automatically sorts incoming Inbox mail into **Personal**, **Notifications**, and **Newsletters** completely locally on your computer, without uploading anything.

- **Switch modes anytime**: in the unified Inbox or an account's Inbox, click the header title (**Inbox ▾**) to switch between **Focused Inbox** (default) and **Simple list**. You can also toggle it in **Settings → Mail → Enhancements** or via `Cmd/Ctrl + K`.
- **Important mail stays in the main list**: in Focused Inbox, **Notifications** and **Newsletters** fold into at most two summary rows ordered by their newest arrival, while the following messages always remain directly in the main list without being double-counted:
  - **Personal** messages;
  - Messages from senders marked **Show in main list** or **Priority sender**;
  - Awakened **Snoozed** reminders awaiting attention;
  - Recent **verification code** emails received within the last 15 minutes (they fold back into **Notifications** automatically after 15 minutes).
- **Category sub-views and one-click cleanup**: click a **Notifications** or **Newsletters** summary row to browse it with contact grouping, multi-select, and quick actions; press `Esc` or your mouse Back button to step back while restoring your scroll position. Right-click a category summary row in the main list—or use the buttons at the top of the category sub-view—to **Mark all as read** or **Archive all** (with a 5-second undo toast).
- **Customize per sender**: right-click any message and choose **Categorize as → Personal / Notifications / Newsletters**, or open the sender's **contact card** in the reader to change their category, enable **Show in main list**, or **Reset to automatic**. All custom sender rules can also be managed under **Settings → Contacts → Categories**.

## Date grouping, layout and conversations

- **Group by date**: message lists and search results group mail by local date by default into **Today**, **Yesterday**, **This week**, **Last week** and **Earlier** (Today and Yesterday take priority). Under **Settings → Appearance → Message list**, change **First day of the week** or turn off **Group by date** for a flat list.
- **Split view or single pane**: **Split view** (default) shows the list and message side by side; drag the divider to resize. Switch to **Single pane** under **Settings → Appearance → Message list** for focused reading, and press `Esc` to return to the list.
- **Conversations**: back-and-forth replies appear together in one continuous scrollable stream of cards—threads up to 10 messages expand in full by default, while longer threads open the latest and unread messages and fold older middle rows into a single button. A conversation opens at the first unread message, or at the newest one when everything is read, so you no longer scroll to the bottom. Click the sort button in the conversation toolbar—or go to **Settings → Appearance → Conversations**—to put the newest message at the top instead; by default it stays at the bottom. Click any card (including its body) to select it for the top toolbar, reply directly from each card's bottom-right corner, collapse individual cards from their top-right corner, or switch between **Conversation** and **Single** anytime.
- **Folded quotes**: repeated quoted text at the bottom of a reply folds behind a **Show quoted text** button so new writing stands out. Replying or forwarding still includes the full original.

## Find mail by date received

Click the search box in the center of the title bar or press `Cmd/Ctrl + K`. Choose **Today**, **Last 7 days** or **This month**, or type a phrase such as `invoice last month`, `roadmap 2026-10` or `2026-10-01..2026-10-15`. The first option searches by the date in your phrase. Choose the second to find the literal words, such as “last month”. Clicking a message preview opens it and applies the search.

A Chinese month or day without a year uses the current year. If it falls later in your local calendar, MailX uses last year. For example, searching for `12月31日` in early January finds mail from the last day of the previous year. To specify a year explicitly, enter `2025年`. Choosing the literal search keeps any date and keywords already in the search box.

- **Use the calendar**. Open **Choose date…** and click a day to see its messages. Click the month heading to choose a whole month, then the year heading to choose a whole year. Drag between two days to include both and every day between them. With the keyboard, move with the arrow keys, hold Shift and press an arrow to extend the range, and press Enter to search.
- **Filter from the list**. Click a date heading such as **Yesterday** or **Last week** to keep your keywords and unread filter while changing the date. Weeks follow **First day of the week** in Appearance. **Last 7 days** includes today and updates at local midnight.
- **Edit or clear a search**. Reopen the search box and click the date to change it. With the input empty, press Backspace to remove one condition at a time, then Enter to confirm or Esc to discard your edits. The × in the title bar clears all conditions. They carry over when switching mailboxes or folders and clear when you restart the app.
- **Find older messages**. When your dates extend beyond the history on your computer, the results or empty list show where local coverage begins. In an individual account folder you can load older messages, or choose **Adjust sync range**.

## Organizing and bulk actions

Hover over a message (or right-click it) for quick actions:

- **Star / Mark read or unread**: syncs back to your mail server. Unread messages are marked read automatically when opened; to keep them unread until you mark them manually, turn off **Automatically mark messages as read when opened** under **Settings → Mail → Enhancements**. In the same section, you can also enable **Mark as read when archiving or deleting** (off by default) to mark unread mail as read whenever you archive it from Inbox or move it to Trash.
- **Local tags**: press `L`, click the tag icon in the reading pane toolbar, open **Tags** in the right-click menu, or batch-tag selected messages to organize Inbox, Archived, folder, and Sent mail across all accounts. When you have no tags yet, the sidebar stays clean and the tag picker offers three one-click starters (**To reply**, **To do**, **Follow up**) or instant create-and-apply on Enter. Once you have at least one tag, a **Tags** section appears in the sidebar (and collapsed icon rail) with quick right-click actions to mark all read, rename, change color, or delete. Message rows keep a compact single-line tag pill before the subject, and tagged emails show removable tag chips below the subject in the reader. Deleting a tag never deletes mail. Manage all tags and their sidebar order under **Settings → Mail → Tags**.
- **Archive**: clears the message from your inbox; find it later under **More → Archive**.
- **Snooze**: temporarily hide an inbox message until later today, tomorrow morning, this weekend, next Monday morning, or a custom date and time (available from the reading pane toolbar, row hover actions, right-click menu, trackpad swipe, bulk selection, or by pressing `B`). While snoozed, a **Snoozed** entry with its count appears below **Starred** in the sidebar so you can reschedule or unsnooze anytime, and disappears automatically once empty. When due, the message resurfaces at the top of your inbox with a notification (without changing its read status, and it stays in place after you open it). If a new reply arrives in the same conversation earlier, the snoozed message automatically returns to your inbox.
- **Delete**: gives you a brief chance to undo, then moves the message to Trash on the server. Deleting from Trash asks to confirm and removes it permanently.
- **Move to a folder**: choose **Move to…** from the right-click menu or the reading pane toolbar, or press `V`, to move messages to any folder of the same account; folders you used recently come first. For a server folder the message shows in the new folder right away, you can undo for a few seconds, and then it moves on the server; mail in a POP3 inbox can only move into folders on this device, and mail in those folders can move back to the account’s inbox, which happens at once with no undo. In Trash, **Move to Inbox** brings a deleted message back, one message or several; the message keeps its original date, and if the server no longer has a copy you are told it stays on this device only. Local folders have no inbox, so mail in them is recovered with **Move to…**. Moving between accounts, and moving in Exchange accounts, are not supported yet.
- **Save to a local folder**: **Save to local folder…** in the right-click menu or the reading pane toolbar copies the complete message into a local folder and leaves the original where it is. Tick **Delete from the original location after saving** to delete the original with a few seconds to undo. Mail already in a local folder moves between folders with **Move to…**.
- **View or group by contact**: right-click a message and choose **Show mail from this contact** to see all mail from them, or **Group mail from this contact** to fold their messages into one row in your inbox (manage grouped contacts under **Settings → Contacts**).
- **Priority senders**: choose **Mark as priority** from the right-click menu or a contact card to highlight important senders in your message lists and on **Now**. Switch to the **Priority** filter tab at the top of any list to focus on them, and optionally set **New mail notification scope** to **Priority senders only** under **Settings → Notifications**.
- **Local sender blocking**: choose **Block sender** from the right-click menu or at the bottom of a contact card (with immediate undo). Blocked senders are kept locally under **More → Blocked** (as well as their original Junk or Trash folders) and hidden from your inbox, lists, search, unread counts, notifications, and automatic code copying. Remote images stay blocked whenever you view a message from a blocked sender. Unblock anytime from the banner, **Blocked**, or **Settings → Contacts**.
- **Reader contact cards**: click any address in From, To, Cc or Reply-To in a message header or thread details to open a contact card where you can change the sender's category, toggle **Show in main list** for notification or newsletter senders, copy the address, compose to them, view or search related mail, toggle **Priority sender** or **Group mail**, mute **New mail notifications** for that sender, toggle **Auto-summarize** when the AI assistant is enabled, or **Block sender**.
- **Email links in message bodies**: clicking or right-clicking an email link inside a message opens MailX’s composer directly (prefilling recipients, subject and body when provided) or copies the clean email address instead of launching another mail app.
- **Bulk actions**: click a sender's avatar, click **Select** above the list, press `Cmd/Ctrl + A` to select all in the current list, or `Cmd/Ctrl`-click / `Shift`-click to pick up to 500 messages at once, then mark read, star, tag, archive, snooze, move or delete them together.

:::note
**Focused Inbox category rules**, **Local tags**, **Archive**, **Snooze**, **Group mail from this contact**, **Priority senders**, and **Local sender blocking** apply on this computer only and do not move or alter messages in webmail or other apps.
:::

## One-click verification codes

When a sign-in or verification code arrives, you don't need to open the email and highlight it:

- **In the message list**: a **Copy code** button appears right on the row without marking the email as read.
- **At the top of the message**: opening the email shows a compact bar with the code and a copy button.
- **From system notifications**: with notification contents enabled, macOS and Windows let you click **Copy code** right on the notification (while MailX runs in the background).
- **Copy on arrival**: under **Settings → Mail → Enhancements**, enable **Automatically copy incoming verification codes** (off by default). While MailX is running, a unique code recognized in a new email replaces your system clipboard, ready for Ctrl+V on Windows. It also works with the window closed if MailX stays running in the background; quitting stops it. Notification and preview settings do not affect it. When the MailX window is in front, a “Code copied” message appears. Initial synchronization, historical mail and ambiguous results do not trigger a copy.
- **Auto-clean after copying**: under **Settings → Mail → Enhancements**, turn on **Move email to Trash after copying a code** to tidy up after clicking Copy code (includes a 5-second undo and never permanently deletes). Automatic copying on arrival keeps the email and leaves it unread.

Automatic copying replaces your current clipboard; within a batch, the newest successfully recognized code takes priority. If you link your computer and phone through a clipboard tool such as WeChat Input, that tool can relay the text for use through the phone keyboard's suggestions or clipboard. Availability depends on its version, permissions and pairing. MailX cannot guarantee delivery or clear clipboard history or copies on other devices.

## Search, images and attachments

- **Search**: press `/` to search subjects, senders, previews, downloaded message bodies and attachment names on this computer. Unopened older bodies and text inside attachments are not searched.
- **Remote images**: to protect your privacy, images hosted on external websites ask before loading by default.
- **Attachments**: save individual files, choose **Save ZIP** for all attachments, or use **Select files…** to pack a subset (up to 20 MiB per ZIP). By default, MailX asks where to save each time. Under **Settings → General → Downloads**, pick a **Default download folder** and turn off **Ask where to save each file** to save directly there (existing files are never overwritten; duplicates get numbered automatically), while still keeping a per-file Save as icon for exceptions. After saving, use **Show in folder** to locate the file; if the default folder is unavailable, MailX falls back to the system save dialog. Under **Settings → Appearance → Reading pane**, choose the full list (default), a compact summary or a list that opens on hover or click.
