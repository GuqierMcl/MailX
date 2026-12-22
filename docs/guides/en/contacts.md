---
title: Contacts and address book
description: Manage your local address book, correspondents, groups, duplicate merging, signature suggestions, vCard/CSV import & export, and email context while reading.
---

Your contacts live on this computer and work alongside your existing accounts and mail — no extra server connection is needed.

## Open Contacts

Click **Contacts** at the top of the sidebar to open the resizable two-pane address book workspace:

- **List header**: click **Contacts ▾** to filter or manage custom **groups** (create, rename, delete, or compose to a group). On the right, use **Select** for batch actions, **More** to import or export vCard and CSV files, and **New contact**.
- **Search and sorting**: filter by name (including Pinyin initials for Chinese names), notes, email, company, phone, or group (press `/` to focus search). Switch between **All contacts**, **Starred**, and **Correspondents**, and sort by **Name (A–Z)**, **Recent activity**, **Most frequent**, or **Company / domain**.
- **Details pane**: the top profile card switches cleanly into edit mode in place (click **Edit** or press `E`) while keeping rules, organization peers, correspondence, and attachments visible below.

## Saved contacts, correspondents and batch actions

- **Saved contacts**: click **New contact** to add a name, one or more email addresses (with Work/Personal/Other or custom labels and a primary address), company, title, phone, notes, star, and groups (you can also type a new group name right inside the group picker). Each email address belongs to at most one contact.
- **Correspondents**: collected automatically from cached mail on this device without cluttering your saved address book. Your own addresses, `noreply`-style addresses, saved contacts, and blocked senders are excluded. Select one to **Save as contact**, **Show correspondence**, or **Don't suggest again**. Hidden addresses are tucked neatly at the bottom of the Correspondents list where you can restore them anytime.
- **Multi-select and merging duplicates**: click **Select** or a contact's avatar (or `Cmd/Ctrl` / `Shift`-click) to add contacts to a group, export selected contacts, delete them, or **Merge contacts** into one (keeping all email addresses and groups). When viewing a contact with a likely duplicate, a quiet banner lets you review and merge in one step.

## Signature suggestions and same-organization peers

- **Signature suggestions**: when a saved contact is missing a company, title, or phone number, MailX checks recent cached mail from that sender offline and offers a dismissible one-click suggestion to fill in the missing details. While editing a contact, if the built-in AI assistant is enabled, you can also manually click **Extract with AI from recent mail** to prefill the draft fields before saving.
- **Same organization**: other saved contacts and frequent correspondents sharing the same company or work email domain (excluding public consumer domains such as Gmail, Outlook, iCloud, QQ, or 163) are grouped automatically in the contact details pane and the reading context panel.

## Groups and import / export (vCard & CSV)

- **Groups**: manage groups and start group drafts from the **Contacts ▾** menu in the list header, or type a group name directly in the composer to expand all members at once.
- **Import and export**: open the **···** menu in the list header to import or export **vCard (`.vcf`)** and **CSV (`.csv`)** files (common English and Chinese column headers are recognized automatically). Re-importing an existing email merges and fills missing fields instead of creating duplicates; in multi-select mode you can also export only the selected contacts.

## Related context while reading and cross-navigation

- **Related context panel**: while reading any message, click the **Related context** icon in the reader toolbar (or press `I`) to open the side inspector (which floats automatically on narrower windows) anchored on the current message:
  - **People in this message**: consolidates senders and recipients with local names, titles, companies, and personal notes, letting you save contacts or switch focus between participants;
  - **Same-group discussions**: surfaces other recent messages shared by the same group of people;
  - **Correspondence and recent shared files**: filter between All, From them, and Sent by you, and preview, open, or save shared attachments directly.
  - Clicking a related message opens it right in the reader without losing your place in the mail list, with a **Back to anchor** button at the top of the panel to jump right back.
- **Names and return navigation**: saved contact names appear across mail lists, headers, conversation cards, **Now**, and the command palette (`Cmd/Ctrl+K`) while keeping real email addresses visible to prevent spoofing. Opening correspondence from a contact's details shows a **← Contact: Name** back button in the mail list header to return directly to that contact card.

## Automatically adding new recipients

Under **Settings → Sending** you can turn on **Automatically add new recipients to contacts after sending** (off by default):

- Once enabled, after you send from the composer and the undo-send countdown ends, new recipients not in your address book are added to your local contacts as delivery begins; undoing the send writes nothing. Your own addresses and `noreply`-style addresses are skipped. Mail sent by AI or external tools never triggers it.
- While the switch is off, composing to a new address shows a non-blocking hint under the header with **Turn on** and **Don't show again** options. It never stops you from sending.

## Rules, encryption and sync

- The **Rules & encryption** card inside each contact's details lets you toggle priority status, category override, notifications, sender grouping, and blocking in place, check OpenPGP public key status, and jump straight to encryption settings. Full per-sender rule lists remain under **Settings → Rules**.
- With the **Tags & sender rules** category of encrypted preferences sync enabled, your local contacts, groups, and merge updates sync in encrypted form to your other devices; correspondents are recomputed from each device's own cached mail and are not synced.
