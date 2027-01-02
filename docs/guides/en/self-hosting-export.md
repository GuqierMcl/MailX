---
title: Save attachments on the server
description: Save email attachments directly to a dedicated folder or NAS share on your server.
sidebar:
  label: Attachment export
---

With attachment export enabled, you can save email attachments directly to a disk or mounted NAS share on your server from any phone or desktop browser—no local download needed.

## 1. Mount an export folder

Prepare a dedicated folder **separate from `/data`**, grant read/write access to the service user (default `10001:10001` or your `PUID`/`PGID`), add the mount to `compose.yml` under `volumes`, and recreate the container:

```yaml
volumes:
  - ./mailx-data:/data
  - type: bind
    source: /srv/mailx-attachments
    target: /exports
    bind:
      create_host_path: false
```

- **Native server**: on Linux and macOS, set `MAILX_EXPORT_DIR` to an absolute path. Native Windows server does not support server-side exports yet—use Docker or download attachments in your browser.

:::note[Folder compatibility check]
Before enabling exports, MailX verifies read/write access, directory sync, and no-overwrite atomic renames. Some NFS or desktop VM shared folders fail the rename check; if so, switch to a local host directory or a compatible mount. Try saving one test attachment (including non-ASCII characters if you use them) first.
:::

## 2. Enable exports and pick a default folder

1. Open **Settings → Server → Attachment export** and click **Configure attachment export**.
2. In **Folders**, pick or create a subfolder, set it as the default folder, and enable exports (export buttons stay hidden in messages until enabled).
3. In **Settings**, choose how files are stored:
   - **Prefer hard links (default)**: saving the same attachment to multiple folders shares disk space, automatically falling back to copying across filesystems.
   - **Always make independent copies**: every saved destination gets its own copy so edits stay isolated.

## 3. Save and manage files

- **One-click or multi-folder export**: click **Save on server** in a message to use the default folder, or **Save to folders…** to pick multiple subfolders. Existing files are never overwritten—duplicates are numbered automatically.
- **Background jobs & cleanup**: jobs keep running after you close the tab. Check **Tasks** and **Files** under **Settings → Server → Attachment export** to track progress, retry failures, change the default folder (with optional migration), or remove exported files (removal and restoration require local password verification).
- When exporting a backup attachment, MailX checks the backup again before renaming the temporary file. If the server restarts and the backup is no longer available, the pending export stops. Files already renamed and verified stay in place, and MailX restores their job records.
- **Separate backups**: exported files live independently from your mail database—back up your export folder separately from `/data`.
