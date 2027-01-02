---
title: Quick start
description: Start your personal self-hosted MailX Server with Docker Compose and finish setup in your browser.
sidebar:
  label: Quick start
---

MailX Server keeps your mail in sync on your own server or NAS. Open the same workspace from any browser, connect multiple mailboxes, and use Spaces to separate personal and work mail. Each instance is for a single owner—use persistent local storage.

:::caution[Before first launch]
**The first person to register owns the instance.** Restrict port access to yourself until setup is finished, and start with an empty data directory. Moving from an older multi-user test build? See [Migrate from legacy test build](/en/docs/self-hosting-migration/).
:::

## Start with Docker Compose (recommended)

Download [`compose.yml`](https://github.com/GuqierMcl/MailX/blob/main/compose.yml) from the repository root into a dedicated folder and run the command below. It pulls the official image (`ghcr.io/guqiermcl/mailx-server:latest` by default) and stores data in `./mailx-data`:

```sh
docker compose up -d
```

- **Pin a version**: create a `.env` file next to `compose.yml` with `MAILX_IMAGE=ghcr.io/guqiermcl/mailx-server:<version>` (for example `0.10`).
- **Mainland China mirror (CNB)**: for faster pulls in mainland China, set `MAILX_IMAGE=docker.cnb.cool/nieex/mailx/mailx-server:latest` in `.env` (version tags work too, no login required).
- **Build from source**: uncomment `# build: .` in `compose.yml` at the repository root and run `docker compose up -d --build`.

## Start with Docker CLI

You can also run Docker directly with a named volume called `mailx-data` (in mainland China, replace the last line with `docker.cnb.cool/nieex/mailx/mailx-server:latest`):

```sh
docker run -d --name mailx --restart unless-stopped \
  -p 8080:8080 -v mailx-data:/data \
  ghcr.io/guqiermcl/mailx-server:latest
```

## Finish setup in your browser

1. **Create the owner account**: open `http://<your-host>:8080` and enter your email address, an optional display name, and a password (8–256 bytes).
2. **Set up two-factor authentication**: keep TOTP checked, scan the QR code with your authenticator app, enter the 6-digit code, and save the 8 single-use recovery codes.
3. **Connect mailboxes or restore a backup**: MailX signs you in automatically. Add your mailboxes, open **Settings → Sync & Backup** to pull settings from an encrypted sync vault, or import a `.mailxbak` backup below the form.

By default, the container generates a master key at `/data/auth/master.key` (`0600`). Always back it up together with `/data`.

## Keep mail copies on your instance

Open **Settings → Mail storage and backup** and choose a mailbox under **Backup settings**. Choose **Select all mailboxes** to configure current accounts together. Open the selected count to exclude individual mailboxes. Historical sources only let you browse and manage existing copies. **Backups and jobs** shows retained copies, the latest run and automatic backup status for the mailbox in view. Choose **Manage settings** to review the saved policy.

Choose **Take a tour** to try a range and see a live preview. Your selections stay on the page when you exit. Use **More tours** to practice selecting nested folders and multiple mailboxes. **Try finding a message** lets you search the library. A body loads only when you select a copy. The tour disables starting jobs, saving settings, decryption, transfers and downloads. Exit the tour and check your scope before committing changes.

Choose **Try an example** even if you have no backups. For cleanup, open **More tours → How do I clean up or restore copies? → Practice cleanup**. Filtering, preview, restore, retention and permanent deletion all use temporary sample data. Leaving the exercise resets it.

Choose **Back up once** or **Automatic backup**, then pick a start date and folders. A selected day starts at midnight in your current time zone. Each mailbox starts with its saved settings if available. Changing dates keeps each folder selection and vice versa. Expand a mailbox under **Adjust by mailbox** for exceptions. Review each mailbox before confirming and keep the page open until submission finishes. If some requests fail, retry only those requests. Updating a paused policy keeps it paused.

**Use recommended** selects available Inbox, Sent, Archive and ordinary custom folders. Select Drafts, Junk, Trash and special views separately. Clear **Custom and other folders** to exclude those folders. **All folders** includes every eligible folder. If your provider stores archived messages in All Mail, check whether to include it. Some folders may contain the same messages. POP3 supports only the inbox. Select newly added mailboxes and folders separately.

Use the arrow next to **Custom and other folders** to choose individual custom folders. Select standard folders such as Inbox and Archive directly above. A parent path identifies folders that share a name or have a hidden parent. You can search for a path such as Archive/Projects. Check a parent to select the entire group. **Mail directly in this folder** controls only messages in the parent itself. A dash means a partial selection. During search, selecting a parent affects only visible matches.

Coverage divides the number of protected copies by the sum of protected, waiting and failed copies. Check unconfirmed folders, dates and reception gaps separately. Expand **Scope details** for sync counts and estimated downloads.

- **Back up now** runs once with your selection and leaves the automatic policy unchanged. Choose **Back up now** in the folder menu to back up just that folder. **Manage backups** highlights the folder and keeps your draft or saved scope. New mailboxes start with the recommended scope. Each run covers only mail already synced to MailX and continues after you close the browser.
- **Enable automatic backup** uses the scope selected above. To update an existing policy, change the selection and choose **Apply selected scope**. **From now** applies only to automatic backup and starts when the server saves your policy. Select new folders separately.
- Pausing records incoming mail for later processing. Under **More actions**, you can verify copies and fill gaps or confirm that you want to disable automatic backup. Reducing the scope or turning off the policy preserves existing copies. Previous folder downloads stop on upgrade and existing content stays available.

In **Backup tasks**, select a previous run to check progress, cancel a manual run or retry eligible failures. Resume a paused policy before retrying. Older automatic runs cannot retry mail you have since excluded. New automatic runs do not cancel existing work. When you remove a mailbox or replace an incoming connection, review protection both inside and outside the automatic backup scope.

IMAP, EWS and Graph can fetch missing originals for synced messages. Keep the originals on the provider until the backup finishes. POP3 uses only complete messages received locally. Your POP3 settings may delete mail on the server before backup finishes. Check for oversized messages and gaps in reception.

When adding the same mailbox again, choose a previous backup or create a separate one on your first backup. After changing incoming servers or usernames, decide in the connection window or return to settings later. Switching a POP3 source removes the previous local inbox originals and delivery log. Review the number of unprotected messages before confirming. Previous messages keep their original folders. The new source has its own coverage and requires a separate decision to run once or enable automatic backup.

Select a current or historical source and choose **Browse copies** under **Backups and jobs**. When configuring several accounts, **View mailbox** changes only the mailbox you are reviewing. Search by subject, address, body or attachment name. The end date includes the entire day. Download a message or attachment, or select a folder to export it as MBOX. This exports the entire folder regardless of the search text or dates. Check the download in your browser. Encrypted messages stay encrypted in exports. Reading them requires the corresponding private key.

**Original folders** shows current folder names matched by ID within the same mailbox. Use the information icon beside the menu to compare the current name with the saved path. Renaming a folder keeps its copies together. A new folder with the same name is listed separately. **Unmatched** means the folder could not be found in the current mailbox. You can still read and export its copies. Historical mailboxes and folders that cannot be verified show their saved paths.

Under **Manage backups**, choose **Clean up backups** to preview one source, its collection or all backups. If a folder in the adjusted scope is unavailable, update the scope first or keep the current policy and clean up copies separately. Cleanup includes the start day and excludes the end day. If you enter both dates, the end date must be later. You can narrow the scope by original folder or date. Only copies with available originals are selected by default. If the original was deleted or cannot be verified, this could be the only copy left. Review policy changes before confirming. Keeping a policy can bring eligible mail back into the library.

Open **Backup trash** to restore a batch, even after removing an account. A matching delivery with identical content is counted once. Conflicting copies stay in trash. Moving backups to trash keeps their files on disk. Restoring a batch does not upload mail or reverse policy changes.

All mailboxes share one trash retention period. The default is forever. You can choose 7, 30 or 90 days. Each day is 24 hours from the most recent move to trash. Preview how many backups would expire immediately before saving. After expiration, automatic deletion requires a new regular sync that confirms the original is still available, or a fresh check of the local POP3 original. If the original is gone or its status is unknown, the backup stays in trash. Mailboxes with manual sync may have to wait for the next check.

To delete permanently, choose to skip trash during cleanup or select a batch in backup trash. Review the scope and count before acknowledging that recovery will be impossible. Originals and attachments already saved to disk stay intact. Batch history shows the number deleted and the space released separately. Other copies may still use the same file, so the space released may be zero.

Copies and originals can share the same file on disk. Keep a separate [backup of the data volume and master key](/en/docs/self-hosting-maintenance/) so you can recover from disk failure.

## NAS bind mounts and permissions

The container runs as `10001:10001` by default. When binding an existing host directory, pass the owner's `PUID` and `PGID`:

```sh
docker run -d --name mailx --restart unless-stopped \
  -p 8080:8080 \
  -e PUID=1000 -e PGID=1000 \
  -v /vol1/docker/mailx:/data \
  ghcr.io/guqiermcl/mailx-server:latest
```

If you launch with `docker run --user <uid>:<gid>`, grant that user read/write access to the data directory beforehand.

## Environment variables

Recreate the container after changing environment variables. All `MAILX_*` server options also accept a matching `*_FILE` variable (reads the first line—ideal for Docker Secrets).

| Variable | Purpose and default |
| --- | --- |
| `PUID`, `PGID` | Service UID and GID inside the container (default `10001`). |
| `MAILX_BIND` | Main listen address (default `0.0.0.0:8080`). |
| `MAILX_DATA_DIR` | Persistent data directory (`/data` in Docker; `./data` for native runs). |
| `MAILX_EXPORT_DIR` | Optional attachment export root (`/exports` in Docker). |
| `MAILX_MASTER_KEY_FILE` / `MAILX_MASTER_KEY` | Optional 32-byte external master key (hex or Base64); auto-generated at `/data/auth/master.key` when omitted. |
| `MAILX_BODY_ORIGIN`, `MAILX_BODY_BIND` | Optional separate origin and listener (`0.0.0.0:8081`) for dual-origin message body isolation. |

For custom branding, you can also set `MAILX_BRAND_NAME`, `MAILX_APP_TITLE`, `MAILX_CUSTOM_STATIC_DIR` (read-only mount), and `MAILX_CUSTOM_ICON_URL` (starting with `/custom/`).

## Next steps

- [Reverse proxy & access security](/en/docs/self-hosting-access/): enable HTTPS, manage sessions, link OIDC, and turn on remote MCP.
- [Save attachments on the server](/en/docs/self-hosting-export/): save email attachments straight to a server disk or NAS share.
- [Backup, upgrade & recovery](/en/docs/self-hosting-maintenance/): upgrade images, back up and restore data, and run recovery commands.
