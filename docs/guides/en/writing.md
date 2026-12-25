---
title: Writing and sending
description: Compose messages, manage drafts and attachments, schedule sends, set up undo send, and check the outbox.
---

Click **Compose** at the top of the sidebar — or click Reply, Reply all or Forward on a message — to start writing. To reuse a message you sent (a weekly report or a notice, for example), choose **Edit as New** on it: MailX turns it into a brand-new draft that keeps the original recipients, subject, formatting, inline images and attachments, without quoting the old message or joining its conversation. Received mail can be used as a starting point the same way. Sent messages show the button right in the toolbar and at the bottom of the card; for other messages it is in the right-click menu or under **···** in the toolbar.

## Where you write

- **New window** (Desktop default): opens in a separate compose window, handy for side-by-side reference or multi-monitor setups.
- **Floating** (Web default, also available on Desktop): opens a non-modal floating card at the bottom-right of the main window that you can drag, resize, minimize into a compact bar, or expand to a larger centered editor while continuing to browse and copy from other emails. On Desktop, you can also pop it out into a separate window in one click.
- **Reading pane**: composes inline inside the right-hand reading pane.
- Change your preference anytime under **Settings → Sending → Open composer in**. Hold `Shift` while clicking **Compose**, a reply button, or **Continue editing** to switch once (Desktop: New window ↔ Floating, Reading pane → New window; Web: Floating ↔ Reading pane).

## Recipients, attachments and drafts

- **Pick the sending mailbox**: when you have several accounts, choose which one to send from at the top; small text beneath shows the address recipients will see. Writing from a mailbox starts with that mailbox, and replies and forwards use the original message's mailbox. A new message from unified **Inbox** and similar views starts with the mailbox of the message you're reading, or the one you last sent from when none is open. To always start with one mailbox, choose it under **Settings → Sending → Default sender account**.
- **Send from an alias**: if your mailbox has aliases (an iCloud alias, another address at your own domain), add them under **Accounts → Sending addresses**, then pick one by clicking the sender. Replies use the address the message was sent to; mail sent to a `name+tag@` address is answered from the address without the tag. Each alias can have its own sender name, reply-to address and signature. Set the alias up with your email provider first: if the provider refuses it, sending fails with the reason, and some providers (Gmail, for an unverified address) send from the main address instead.
- **Use an address at your domain.** Select the `*@example.com` entry in the From picker, type the part before `@` (such as `sales`), then press Enter or leave the field. Replies can pick this address automatically. When MailX recognizes a receiving alias, the message header shows **Sent to sales@example.com**. Reply all keeps other people at the same domain.
- **Automatic Bcc.** Expand the From row to see who gets a blind copy. For several addresses, hover over the count to see the list. The setting applies each time you send from that address. To change it, edit the address under **Accounts → Sending addresses**.
- **Recipient suggestions and contacts sidebar**: start typing a name (Chinese names also match full Pinyin or Pinyin initials, such as `zs` or `zhangsan`), group name, or email prefix, and MailX suggests people from your saved contacts, groups, and mail already on your computer. Drag addresses freely between To, Cc and Bcc. When adding or copying many people at once, click the **Contacts sidebar** button in the top-right corner of the composer to open a right-hand contacts panel (remembers its last open state and active tab, and switches to an overlay drawer in narrow panes): browse **Recent**, **People**, and **Groups** tabs—**Recent** lists people you most recently emailed first (covering both saved contacts and unsaved correspondents, filled with recent senders when needed)—filter by name, Pinyin initials, or email, drag individuals or entire groups straight into To, Cc, or Bcc (dropping on a collapsed Cc or Bcc button expands it automatically), or pick the target field and click contacts rapidly to add them—already-added recipients show which field they are in.
- **Header folding while writing**: once the cursor is in the body, the sender, To, Cc and Bcc rows fold into one summary line (for example "Work → Alice, Bob") that opens again when clicked, or focused and confirmed with Enter; the Subject stays visible. To keep these rows in view, turn off **Collapse sender and recipients while editing the body** under **Settings → Sending → Writing** (on by default).
- **Start a new conversation when editing a reply subject**: while replying or replying all, changing the subject reveals a compact **Keep in thread** pill at the right end of the subject line. Click it to switch to **New conversation**, detaching the reply so it starts a separate thread for you and recipients; click it again—or restore the original subject—to re-link it.
- **Formatting**: composing and template editing share the same toolbar, with paragraph styles, fonts and font sizes (the font menu includes common cross-platform fonts such as FangSong, lets you search and pick fonts installed on your computer, and lets you type a font name directly when the font list is unavailable), bold, italic, underline, strikethrough, text color and highlight, alignment, lists and paragraph indentation (use the toolbar indent buttons or press `Ctrl/⌘+]` and `Ctrl/⌘+[` on paragraphs and lists, and `Tab` / `Shift+Tab` inside a list to nest or outdent), first-line indent (the **First-line indent** button starts a body paragraph two characters in, sent that way too; headings and list items do not take one), tables (insert from the grid picker, add or remove rows and columns, merge or split cells, toggle header rows/columns, apply subtle cell shading, drag column borders to resize, use the toolbar menu, right-click menu, or edge handles, press `Tab` to move across cells or add a new row, insert template variables inside cells, and paste tables directly from spreadsheets, past emails, or Markdown), quotes, inline code, code blocks, dividers, links and inline pictures; visual signatures also support choosing fonts and sizes. In narrower panes, extra tools move into **More formatting** on the right. A divider pasted from another mail client keeps its length, thickness, color and alignment, and is sent the same way. The **Divider** menu chooses a **Full-width divider** or a **Short divider**, and a color for it (several presets including light blue, or a custom color); press **Apply** to insert or update it. Selecting an existing divider brings in its current settings.
- **Attachments and pictures**: attach files, insert pictures or paste screenshots directly. You can also drag files from your desktop or a folder onto the message: pictures dropped on the text go where you let go, while other files, and pictures dropped elsewhere, are attached. Folders can't be attached. When composing a new message with an empty subject, attaching or dropping regular files automatically fills the subject with the first file's name (stripping its extension such as `.pdf` or `.tar.gz`), which you can freely edit or clear; existing subjects, inline images, replies, and forwards are never overwritten. Attachments and inline images together default to a **20 MB** limit (your provider may set a lower one).
- **Signatures**: under **Settings → Sending → Signatures**, choose separate defaults for **New mail** and **Replies / forwards** (including None or sharing one signature), override them per account, or configure per alias under **Accounts → Sending addresses**. Visual signatures automatically include a short light-blue divider above them by default (skipped if the signature already starts with one), which you can toggle under **Settings → Sending → Global default signatures**. Switching senders in the composer updates to the matching default for the draft kind, and you can always pick another signature from the **Signature** menu at the bottom.
- **Templates**: save content you write often as a template and apply it from **Template** in the bar at the bottom, then keep editing. Templates can also preset To, Cc, and Bcc recipients (merged on apply without overwriting existing recipients, skipping your own addresses on replies and forwards; switching or clearing templates replaces only the addresses brought in by the previous template). A template's text goes above your signature and the quoted message and never touches them; if you have already written something, MailX asks before replacing it. Switching the sender before you change anything brings in that mailbox's default template. Choose default templates for new mail, replies (reply all follows reply), and forwards directly from the dropdowns under **Settings → Sending → Templates**; with several mailboxes each can have its own, and each sending address can also set its own under **Accounts → Sending addresses**. You can also save a message you are writing with **Template → Save as template…** (optionally including its recipients and attachments). A new message closed with only an untouched template (including its preset recipients and attachments) leaves no draft behind.
  - **Variables**: while editing a template, use **Insert variable** in the toolbar (or type `{{`) to add the recipient's name, today's date, your name, the original subject and more. When you write, they turn into the real values; anything not known yet (no recipient so far) shows as **to fill** and fills in once you add a recipient, or click it to type the value yourself. Values that follow the recipients or the sender carry a faint dotted underline and update when either changes; once you edit a value it stops following. Saving a message as a template turns values you have not edited back into variables. Click a variable in a template to set text to use when its value is unknown, such as “everyone”. If anything is still empty when you send, MailX reminds you.
  - **Attachments**: a template can carry files that come along when you apply it; switching templates replaces only the template's files and keeps the ones you added.
- **Missing attachment reminder**: if your message mentions an attachment and none is added, MailX reminds you on the first click of Send so you can attach one or send anyway.
- **Local drafts**: MailX saves drafts on your computer as you type. Open **Drafts** in the sidebar to preview, continue editing or discard them. Drafts stay on this computer and do not sync to other devices.

## Confirming and undoing a send

MailX adds two safeguards against sending by mistake:

1. **Second-click confirmation**: double-check the recipients, sending mailbox and attachments, then confirm on the second click.
2. **Undo send**: under **Settings → Sending**, set a **5, 10, 20 or 30 second** delay (off by default) so you can cancel before the message leaves your computer.

Under **Settings → Sending** you can also turn on **Automatically add new recipients to contacts after sending** (off by default). When enabled, new recipients you entered in the composer are saved to your local address book once the countdown ends and delivery actually begins (your own addresses and `noreply`-style addresses are skipped); undoing the send writes nothing. While it is off, composing to a new address shows a non-blocking hint under the header with **Turn on** and **Don't show again** choices. Mail sent by AI or external tools never triggers the automatic save.

:::caution
Undo only works while a message is still waiting in the local queue. Once your mail server accepts the message, it cannot be recalled.
:::

## Scheduling a send

To have a message go out at a later time, click the clock button to the right of **Signature** in the bar at the bottom of the composer:

- Choose a quick preset (such as later today, tomorrow morning, tomorrow afternoon, or next Monday morning), or pick a custom date and time up to a year ahead.
- Once a time is chosen, the button on the right changes to **Schedule send**. Confirm on the second click to place the message in **Outbox** until it is due.
- **Outbox** stays visible while scheduled messages are waiting. Open any scheduled message there to preview its content and attachments, or choose **Edit**, **Cancel schedule** (moving it back to Drafts), **Send now**, or **Delete**.

:::note
Scheduled sends run locally in MailX. Keep MailX running (or minimized to the background) so messages go out on time; if MailX is closed at the scheduled time, they are sent the next time you open the app.
:::

## Watch for reply

When sending an important message that needs an answer, turn on **Watch for reply** so nothing slips through the cracks:

- **Enable while composing**: click the **Watch for reply** button next to Schedule send in the composer bottom bar, and pick **In 1 day / In 2 days / In 3 days / In 1 week** or a custom date and time (when combined with Schedule send, presets count from the scheduled send time). Canceling a scheduled send clears the watch automatically.
- **Enable on already-sent mail**: right-click any sent message, use the reading pane toolbar, or open the command palette to start, adjust, or stop watching for a reply at any time.
- **Automatic resolution and reminders**: if someone replies in the same conversation before the deadline—or you send a follow-up reply yourself—the watch clears quietly. If no reply arrives by the deadline, MailX sends a system notification (including startup catch-up if missed while closed), shows a persistent top-center reminder banner and title bar reminder capsule, and resurfaces the message at the top of your Inbox by default (toggleable under **Settings → Mail → Enhancements → Follow-up & reply watch**) so you can write a follow-up, snooze again, or end the watch in one click.

## Encrypting and signing

If the address you send from has a personal OpenPGP key (see [Settings](settings.md#openpgp-keys)), the bottom bar shows an OpenPGP button. Use it to encrypt or sign this message; new messages start with the defaults you chose for the address.

- **Encrypt**: only recipients whose public key you have, and you, can read the message, and its subject is hidden from everyone else. If a recipient has no public key, MailX says who and does not send until you add their key or turn encryption off; it never sends the message unencrypted on its own. Bcc recipients stay hidden from the other recipients.
- **Sign**: recipients with OpenPGP can check that the message is from you and unchanged. Others see an extra `OpenPGP_signature.asc` attachment.
- Encrypted messages have no preview in Outbox and Sent, and their text isn't searchable.
- Messages sent through MCP or the built-in assistant are not encrypted or signed.

## Outbox and Sent

- **Outbox**: shows messages that are queued, scheduled to send later, failed or have an uncertain outcome.
- A message that failed to send can be edited and sent again. If you no longer want to send it, choose **Delete**: the message and its draft are deleted together.
- If a message keeps showing **Waiting to send** in a highlighted color, MailX can't confirm that mailbox's sign-in right now. Select the message to see why. If the sign-in has expired, choose **Sign in again** in account settings and the message continues sending on its own. You don't need to write it again.
- If a message shows an **uncertain outcome**, the connection dropped at a critical moment and your server may already have accepted it. MailX will not resend it on its own — check with the recipient or your provider's webmail Sent folder before retrying manually.
- **Sent**: right after sending, MailX shows a local copy. Once your provider's saved copy syncs back, MailX merges them automatically so you don't see duplicates.

With the default setting, your provider handles the server copy when you use the account’s outgoing server. If an alias has its own outgoing server, MailX saves a copy in the account’s Sent folder. Choosing a folder for any address sends its copy there. Some providers also keep a copy in Sent. The folder choice is fixed when the message enters the Outbox.

If the Outbox shows **Save failed** for a sent copy, the outgoing server has already accepted the message. Choose **Retry** in the main window to save the copy again. The recipient won’t receive another message.
