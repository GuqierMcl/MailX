---
title: Contacts and address book
description: Manage your local address book, correspondents, groups and vCard import/export, and use contact names while composing and reading.
---

Your contacts live on this computer and work alongside your existing accounts and mail — no extra server connection is needed.

## Open Contacts

Click **Contacts** at the top of the sidebar to open the address book workspace:

- The left column lists **All contacts**, **Starred**, **Correspondents** (collected automatically) and your custom **groups**;
- The search box filters by name, notes, email, company and group;
- The right column shows the selected contact's card, related rules, OpenPGP public key status, and the mail and attachments you have exchanged with them.

## Saved contacts and correspondents

- **Saved contacts**: click **New contact** to add a name, one or more email addresses (with an optional label and primary address), company, title, phone, notes, star and groups. One email address can belong to only one contact.
- **Correspondents** are collected automatically from mail already cached on this device and never become formal contacts until you save them. Your own addresses, `noreply`-style addresses, saved contacts and blocked senders are left out. Select one to **Save as contact**, **Show correspondence**, or **Don't suggest again**, which hides an address you often mistype from autocomplete and this list; hidden addresses can be restored from the bottom of the Correspondents view.

## Groups and vCard

- **Groups** organize contacts and work as mailing lists: click **+** in the Groups section to create one and tick groups when editing a contact; hover a group row to rename, delete, or **Compose to group** directly. Typing a group's name in the composer expands it into its members at once (and hides groups whose members are already in your recipients).
- Use the import and export buttons at the top right of the workspace to import vCard files (`.vcf`, versions 2.1 / 3.0 / 4.0) or export your contacts as vCard 4.0. Importing an address that already exists merges into that contact and fills in missing fields instead of creating a duplicate. Extended fields from external vCards that the app does not show are preserved and written back on export.

## Contact names in mail

- Addresses saved in your address book show your saved contact name in mail lists, the reading pane, conversation cards, **Now**, command-palette mail search, and composer suggestions, and the avatar initial follows that name too.
- To prevent spoofing, the reading-pane header and contact card always keep the real email address visible. When the original header name differs from your local name, the card notes the **original name**, along with any saved company, title, and notes. Unsaved strangers never borrow a saved contact's name.
- Click a sender address in the reading pane to open their contact card, where you can **Save as contact** or **Edit display name**. In a contact's details panel, you can copy any email address directly, click any row under **Correspondence** or **Attachments** to open that message, or choose **Show all** to browse bidirectional mail (including local Sent copies).

## Automatically adding new recipients

Under **Settings → Sending** you can turn on **Automatically add new recipients to contacts after sending** (off by default):

- Once enabled, after you send from the composer and the undo-send countdown ends, new recipients not in your address book are added to your local contacts as delivery begins; undoing the send writes nothing. Your own addresses and `noreply`-style addresses are skipped. Mail sent by AI or external tools never triggers it.
- While the switch is off, composing to a new address shows a non-blocking hint under the header with **Turn on** and **Don't show again** options. It never stops you from sending.

## Rules, encryption and sync

- The existing priority / category / grouping / mute / blocked per-sender rules are still keyed by email address and live under **Settings → Rules**; a contact's details also show the rules and whether an OpenPGP public key is saved for its addresses.
- With the **Tags & sender rules** category of encrypted preferences sync enabled, your local contacts and groups sync in encrypted form to your other devices; correspondents are recomputed from each device's own cached mail and are not synced.
