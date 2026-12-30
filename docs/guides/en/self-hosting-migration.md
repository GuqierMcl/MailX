---
title: Migrate a self-hosted instance
description: Set up single-owner MailX Server on a fresh volume, reconnect or sync mail accounts, transfer local mail and prepare for rollback.
sidebar:
  label: Migrate from legacy test build
---

:::note
This page **only applies when moving from an early multi-user test build (0.9.x test instance)** to single-owner MailX Server. For a new deployment, start with [Quick start](/en/docs/self-hosting/). For regular backups and restores, see [Backup, upgrade & recovery](/en/docs/self-hosting-maintenance/).
:::

When moving from an earlier test deployment to single-owner MailX Server, **start with an empty volume and configure the new instance from scratch**. Older versions stored data per user. The new version binds the mail database and credentials to the instance and rejects the old volume even if it had just one user. To restore a backup of the same version, follow the [full-volume restore procedure](/en/docs/self-hosting-maintenance/#back-up-and-restore-an-instance).

**Give each person a separate instance.** One person can keep multiple mailboxes and Spaces in the same workspace. Use a separate persistent volume, master key and site address for each instance. Keep the old installation until everyone has checked their data.

## Recommended approach: Set up a fresh instance

1. **Check the old workspace.** For POP3, [pause retrieval and check deletion settings](#1-inventory-and-freeze-the-old-installation) before the final download. Verify messages and attachments with your mail provider. [Export local folders, local-only POP3 mail and OpenPGP private keys](#3-archive-mail-by-folder) as needed. For local Sent copies, record the old user ID and [extract the copies from the backup](#4-back-up-the-original-instance) after shutdown. Finish or save drafts, check the outbox and pending writes, and confirm delivery outcomes. Record any reminders and local archive status you want to keep.
2. **Prepare for the switch.** If you want to reuse your mailbox settings, finish syncing the old site as described below. Stop the old instance. Keep its image, launch configuration, a consistent copy of the entire volume and the matching master key for rollback.
3. **Configure the server.** Restrict access to registration before startup. If you use a proxy or POP3, [restrict outbound access](#5-start-with-a-fresh-volume) first. Follow the [self-hosting guide](/en/docs/self-hosting/) to deploy into a new directory with an empty volume. Register the local owner first, even if you previously signed in only through OIDC. Set up the site address, trusted proxies, network permissions and routes again. Enable two-factor authentication, link OIDC and authorize remote MCP as needed.
4. **Connect your mailboxes.** Add and authorize each mailbox or retrieve its settings as described below. Keep any outbound restrictions in place until you have [checked routes, server copy settings and deletion policies](#6-restore-data-and-authorize-connections).
5. **Verify your mail.** MailX fetches messages still held by your IMAP or Exchange provider within your sync window. Open a folder and choose **Load older** for older messages. Check recent incoming and sent mail, older messages and attachments. Recover any missing local mail before [switching over or rolling back](#7-verify-switch-over-and-roll-back).

### Optional: Retrieve mailbox settings with Sync & Backup

On the old site, open **Settings → Sync & Backup**, connect your encrypted sync vault, select the categories you want and click **Sync now**. Confirm the sync succeeded, note the storage location and path, and keep your sync passphrase safe. Each person on a shared installation needs a separate vault.

For a vault on a private network, allow its host under **Settings → Server → Network permissions** before connecting. On the first mailbox screen of the new site, open **Settings → Sync & Backup** and connect to the same location and path. Test the connection and confirm that MailX found the existing vault before entering the original sync passphrase. An instance with no mail accounts merges the selected settings immediately. If you already added accounts, review the merge preview first. You can recover mailbox settings, signatures, templates and rules. Mailbox passwords are excluded by default. Enter them when prompted and authorize OAuth mailboxes again.

The vault contains selected personal settings. Server sign-in, instance settings, message bodies, drafts and the outbox stay outside the vault.

## Alternative: Manual migration

Follow these steps to transfer settings offline or save mail held only on the old instance. A `.mailxbak` file contains personal settings. Export mail separately. If you only need local mail, skip the settings export and import.

### 1. Inventory and freeze the old installation

1. Record the old image version and digest, launch settings, mounts, file ownership and master key source. Note the default route and each account or service override, including proxy ports and authentication methods. Keep credentials separately. Retain the original sign-in method, authenticator and unused recovery codes. Have each person sign in to the old site and open `/api/v1/auth/session` in the same browser. Record only their own `data.user.id` for step 4.
2. For each person, list mailboxes, folders, message counts, last delivery time, rules, reminders and pending tasks. Finish or save drafts separately. Check the outbox, pending writes and sent mail. For a delivery with an unknown outcome, verify it with the recipient or provider before resending.
3. Stop editing and sending. **Before the final refresh**, block the old instance's access to POP3 mailboxes at the network boundary. Record each account's server copy policy, retention period, deletion settings and first sync option. Select **Keep on server** and check that **Delete on the server when I delete here** is off. Saving may trigger an immediate reconnect. Verify the change before allowing the last download.
4. Download complete messages and attachments for online folders you need to archive. Refresh each mailbox one last time and wait for sync and pending writes to finish. Record the time and identifier of the last message and reconcile any arrivals since the inventory.
5. Block the old instance's connections to mail providers, including connections through proxies. Keep the workspace and sign-in services accessible. Check the final arrivals again. Flag POP3 messages held only on the old server and local-only copies in Sent.

**If the old site uses OIDC alone**, keep its original origin, callback, provider and client configuration available. Verify sign-in and export for each person. If a backup copy needs sign-in, allow the browser callback and the copy's token exchange with the original provider. If sign-in fails, restore access to the original identity and verify the user ID before switching. The 0.9.13 `reset-local-admin` command only manages the local administrator. Creating an administrator or reusing an email address cannot grant access to an OIDC user's workspace.

### 2. Export each person's encrypted settings

Open **Settings → Sync & Backup** and export a `.mailxbak` file. Store **the passphrase you set for this export** separately. The 24-word recovery key applies only to its cloud sync vault. Check mail accounts, aliases, signatures, templates, tags, rules and preferences. Record network permissions and unencrypted connections you will need to confirm again.

**If any account requires a proxy or uses POP3**, clear **Include non-OAuth mailbox passwords and API keys** when exporting. Manual backups omit network routes. Newly imported accounts inherit the destination's application default route. Import applies any credentials in the file and background mail collection can start immediately. If the preview shows **Contains encrypted credential records**, cancel and export again from the old site.

Before retiring the old instance, select the exported file in **Sync & Backup**, open the import preview with that passphrase, verify the contents and cancel. The Web upload limit is 64 MiB for the entire request, including multipart fields. If the file is near the limit or the preview fails, check the passphrase, file and proxy limits. For an oversized backup, save large template attachments separately and record which templates use them. Step 4 explains how to retrieve files that exist only on the old server. Preserve the full volume as described in step 4. On an isolated copy of the old server, remove those saved attachments, export again and verify the preview. Keep the original backup and reattach the files after restoring. Import each `.mailxbak` as a complete file.

The configuration backup excludes message bodies, drafts, the sending queue, server access settings and reusable OAuth sign-in tokens. Keep a separate list of server settings, OIDC callbacks, MCP clients and scopes for reauthorization.

### 3. Archive mail by folder

- Export local folders to `.mbox` under **Settings → Local folders**. For an online folder, right-click it in the sidebar and select **Export as mbox…**. Check the summary for skipped messages. If you need to reconnect to fetch missing content, repeat the last refresh, freeze and reconciliation afterwards.
- For an ordinary message, choose **Save as .eml…** from its menu. In 0.9.13, neither a folder export nor this action retrieves local-only Sent copies. Count these separately for each account and record dates, subjects and message identifiers. Retrieve them after shutdown in step 4.
- Export the [OpenPGP private keys](/en/docs/settings/#openpgp-keys) you need and store their passphrases separately. Check a sample of attachments and encrypted messages.
- Compare counts and the last message for each folder. Keep the originals. Web uploads accept up to 100 files in a 64 MiB request, including multipart fields. Split large files with an mbox-aware tool at complete message boundaries to preserve MIME bodies and attachments. If a single message exceeds the limit, retain the original separately and record its source, identifier and disposition in your exception list.

### 4. Back up the original instance

Once everyone has finished exporting, stop the old server. Save the complete volume, matching master key, old image and launch configuration from the same point in time. Back up an external key separately. Check that the archive is readable and preserve the original volume. Test sign-in and local mail with a separate copy and the old image on an isolated network. Block sending, receiving and cloud sync, then stop the test instance.

#### Extract local Sent copies from a stopped 0.9.13 instance

An authorized administrator can do this offline for one person at a time. Unpack the full backup in a separate directory. Keep each SQLite database together with its matching `-wal`, `-shm` and other companion files, if present. Use the ID from step 1 to locate `users/<user ID>/` and check for `mailx.sqlite3` and `blobs/`. For other versions, check the corresponding source for the layout and selection criteria first.

This script uses the [0.9.13 `LOCAL_COPIES` selection](https://github.com/GuqierMcl/MailX/blob/v0.9.13/core/src/storage/messages.rs#L3782-L3786) to find local copies visible in the old workspace. If an account's current mailbox source has several selectable Sent folders, it uses the one with the lowest ID. It selects accepted items that still have a snapshot, have no matching server copy and have not been deleted locally. Save it as `export-sent.py` and use Python 3.11 or later.

```python
import hashlib
import json
import re
import shutil
import sqlite3
import sys
from contextlib import closing
from pathlib import Path
from uuid import UUID

source = Path(sys.argv[1]).resolve(strict=True)
output = Path(sys.argv[2]).resolve()
if output.is_relative_to(source):
    raise SystemExit("Choose a destination outside the backup")
output.mkdir(mode=0o700)
query = """
SELECT o.id AS outbox_id, o.account_id, a.email_address, f.id AS folder_id,
       f.name AS folder, o.message_id, o.accepted_at, o.resolution,
       o.snapshot_hash, o.snapshot_size, o.envelope
FROM outbox o JOIN accounts a ON a.id = o.account_id
JOIN folders f ON f.account_id = o.account_id
 AND f.mailbox_source_id = a.mailbox_source_id AND f.role = 'sent' AND f.selectable = 1
 AND f.id = (SELECT MIN(s.id) FROM folders s WHERE s.account_id = o.account_id
             AND s.mailbox_source_id = a.mailbox_source_id AND s.role = 'sent' AND s.selectable = 1)
WHERE o.state = 'accepted' AND o.server_copy_message_id IS NULL AND o.deleted_locally_at IS NULL
  AND o.snapshot_released_at IS NULL AND o.snapshot_hash IS NOT NULL
ORDER BY o.account_id, o.accepted_at, o.id
"""
instance = UUID(sys.argv[3]) if len(sys.argv) > 3 else None
database = source / f"mailx-{instance}.sqlite3" if instance else source / "mailx.sqlite3"
if Path(f"{database}-wal").exists() and not Path(f"{database}-shm").exists():
    raise SystemExit("WAL present but SHM missing. Checkpoint a separate writable copy first.")
uri = database.as_uri() + "?mode=ro"
if not any(Path(str(database) + ext).exists() for ext in ("-wal", "-journal")):
    uri += "&immutable=1"
index = output / "index.part"
count = 0
with closing(sqlite3.connect(uri, uri=True)) as db, index.open("x", encoding="utf-8", newline="\n") as log:
    db.row_factory = sqlite3.Row
    if instance:
        binding = db.execute("SELECT binding FROM host_binding WHERE id = 1").fetchone()
        if not binding or binding[0] != instance.bytes:
            raise SystemExit("Instance ID mismatch")
    for row in db.execute(query):
        entry = dict(row)
        key = str(UUID(entry["outbox_id"]))
        digest = entry["snapshot_hash"]
        if not re.fullmatch("[0-9a-f]{64}", digest):
            raise ValueError(key)
        blob = source / "blobs" / digest[:2] / digest
        if not blob.resolve(strict=True).is_relative_to(source):
            raise ValueError(key)
        eml = output / (key + ".eml")
        with blob.open("rb") as src, eml.open("xb") as dst:
            shutil.copyfileobj(src, dst)
        with eml.open("rb") as saved:
            actual = hashlib.file_digest(saved, "sha256").hexdigest()
        if eml.stat().st_size != entry["snapshot_size"] or actual != digest:
            raise ValueError(key)
        envelope = entry.pop("envelope").encode("utf-8")
        sidecar = output / (key + ".envelope.json")
        sidecar.write_bytes(envelope)
        if sidecar.read_bytes() != envelope:
            raise ValueError(key)
        entry["envelope_sha256"] = hashlib.sha256(envelope).hexdigest()
        log.write(json.dumps(entry, ensure_ascii=False) + "\n")
        count += 1
index.rename(output / "index.jsonl")
print(count)
```

Choose an output location outside the backup that only the user and authorized administrators can read. Replace `USER_ID` with the actual ID. Pass the read-only user directory first and a new output directory second. Run either command below. The one-off container uses a Python image already on the host, the script in the current directory and an existing private directory at `/private`.

```sh
python3 export-sent.py /backup/users/USER_ID /private/sent
```

```sh
docker run --rm -i --pull=never --network none --read-only \
  --mount type=bind,source=/backup/users/USER_ID,target=/source,readonly \
  --mount type=bind,source=/private,target=/output \
  python:3.13-slim-bookworm python - /source /output/sent < export-sent.py
```

- **Verify the originals.** The script copies the MIME bytes from `blobs/<first two digest characters>/<snapshot_hash>`. It reads back each `<outbox_id>.eml` to check `snapshot_size` and SHA-256. On success it prints the total and produces `index.jsonl`. Reconcile by account, folder, `local-sent:<outbox_id>`, `message_id` and `accepted_at`. A `markedSent` resolution records a manual decision. Verify delivery separately.
- **Protect the envelope.** The matching `.envelope.json` holds the original SMTP envelope. The index records its SHA-256. The envelope lists `from` and `recipients`, including blind copies absent from the message headers. When present, `explicitRecipientCount` gives the number of explicit recipients at the start of the list. The remaining entries are automatic blind copies. Encrypt and store the index and envelopes separately. Import only the `.eml` files. Never add blind copies to the headers or resend the messages.
- **Resolve discrepancies.** If a file is missing, verification fails, only `index.part` exists or counts disagree, pause the move. Check the user, backup time, companion files and snapshots. Preserve the originals and record exceptions.

**If a WAL exists but its SHM is missing**, a read-only mount can fail with `unable to open database file`. Make a separate writable copy of the entire stopped user or mail directory. Keep the database and matching WAL together under their original names. With MailX stopped and exclusive access to this copy, save the following as `checkpoint.py` and run `python3 checkpoint.py /work/user/mailx.sqlite3` with the actual database path in the copy. SQLite rebuilds the shared index on open.

```python
import sqlite3
import sys
from contextlib import closing
from pathlib import Path

database = Path(sys.argv[1]).resolve(strict=True)
if not Path(f"{database}-wal").is_file():
    raise SystemExit("Missing WAL")
with closing(sqlite3.connect(database.as_uri() + "?mode=rw", uri=True)) as db:
    if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
        raise SystemExit("Integrity check failed")
    if db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone() != (0, 0, 0):
        raise SystemExit("Checkpoint incomplete")
print("OK")
```

Only after `OK`, mount the processed copy read-only and repeat the export to a fresh directory. On failure, stop and check the backup. Never drop the WAL or force `immutable=1` to bypass recovery.

#### Recover template files from a copy of the old volume

An administrator authorized to handle that person's data can work from an extracted backup of a stopped 0.9.13 instance. Use the user ID from step 1 to find `users/<user ID>/`. Open `mailx.sqlite3` there read-only in a SQLite client. This query lists templates in the order shown in the old settings page, with their bodies and files.

```sql
SELECT t.id, t.name, t.subject, t.body_html, f.id AS file_id,
       f.file_name, f.size, f.inline, f.content_id, f.blob_hash
FROM templates AS t LEFT JOIN template_files AS f ON f.template_id = t.id
ORDER BY t.sort_order, t.created_at, t.id, f.rowid;
```

1. Record the order, template ID, original name, subject and default assignments. On the isolated old copy, use that order to give same-named templates distinct temporary names first. Distinguish same-named files by file ID. View `body_html` as plain text and match each `cid:<content_id>` to every position where the image appears.
2. Skip rows with a null `file_id`. Copy each file from `blobs/<first two digest characters>/<full digest>` inside that user's directory. Keep the original filename in a separate folder per template and file ID. Compare the SHA-256 from `sha256sum` or PowerShell's `Get-FileHash` with the stored digest and verify the byte count. If a file is missing or differs, keep its template intact and check the backup.
3. Once verified, first try removing only regular attachments (`inline = 0`) from the isolated copy and keeping inline images (`inline = 1`). Repeat the export and preview in step 2. After restoring, use the temporary names to reattach the correct files, verify each template and restore its name.
4. If you still need to remove images, record their layout and retain the originals first. The template editor limits each uploaded image to 5 MiB. For larger images, insert them into a new unsent message and use **Template → Save as template…** to recreate the template. Inline images can total up to 10 MiB per template. Verify the body, variables, subject, recipients, attachments and default assignments. Update the associated settings. If account attachment limits or the template count prevent this, retain the originals and record the exception.

### 5. Start with a fresh volume

Follow the [self-hosting guide](/en/docs/self-hosting/) to choose an image that supports single-owner registration. Use a new deployment directory and an empty volume for each person. Give each instance a distinct hostname, such as `alice.example.com` and `bob.example.com`. When mapping ports directly on a shared host, also assign distinct host ports. Browsers send matching session cookies across ports on the same hostname, so changing only the port exposes cookies to other instances.

**Restrict inbound and outbound connections before startup.** Limit registration to the deployer and the owner. Where a proxy is mandatory, use the host firewall or container network to deny outbound connections by default. Allow only the designated proxy and essential infrastructure. Block direct connections to providers. Block POP3 at the proxy too until you check the policy. Background tasks can continue after sign-out.

Register each owner with a local password, including people who previously used OIDC alone. If you enable two-factor authentication, save the new recovery codes and verify sign-in.

### 6. Restore data and authorize connections

1. Check the origins under **Settings → Server**. A trusted LAN can use HTTP and local password sign-in. HTTP traffic is unencrypted. For an HTTPS reverse proxy, check trusted proxies and allowed origins, including any required LAN entry point. After saving, sign in at the confirmation address and confirm within five minutes.
2. Under **Settings → Server → Network permissions**, allow required private hosts. To use a proxy, enable custom proxies and allow any private proxy host explicitly. This grants permission to use the proxy. You can open Settings from the first mailbox screen and configure the application default route in the next step.
3. Where a proxy is mandatory, select **Custom proxy** under **Settings → Network → Application default route**. Save the SOCKS5 or HTTP CONNECT host, port and required proxy authentication. To restore offline settings, use the backup passphrase to preview and import the corresponding `.mailxbak`. If you only need to recover local mail, go straight to checking accounts. Verify the inherited route and service overrides. Saving a route separately for an account with a missing mailbox password may fail. Set the application default to the required proxy first. For a dedicated route, select it in the connection editor before entering the mailbox credentials and save both together.
4. Check the POP3 options below first. Once routes are verified, supply incoming and outgoing passwords, reauthorize OAuth, confirm connection security and restore other service keys. Allow connections one at a time. Keep direct access blocked wherever a proxy is mandatory. Run the account's connection check and refresh it. Compare the destination hosts and ports against proxy and firewall logs. The Network page's HTTPS test only covers port 443. If the proxy fails, pause and check routes and permissions.
5. For single sign-on, confirm the production HTTPS origin first. Register the callback shown in the UI with the provider. Start the link using your local password, confirm the issuer and subject, and test both local and OIDC sign-in.
6. For remote MCP, choose an authorization mode on the confirmed HTTPS site. With built-in OAuth, recreate and authorize clients directly. With external OIDC, link the identity first, then configure access token checks and any separate introspection credentials. Verify the `/mcp` audience and `mcp:tools` scope. Issue new personal access tokens where needed and review tool and Trash permissions under **Settings → MCP**.

#### Check first sync and deletion policies before allowing POP3

Synced and imported mailbox settings carry over the server copy policy and **Mark history as read**. The new instance probes server capabilities again and downloads mail still on the provider from scratch. The first sync completion time and individual download and deletion records stay on the old instance.

1. Keep collection blocked. Check **Keep on server** and verify that linked deletion is off. If a missing password prevents you from correcting the policy separately, fix it on an isolated copy of the old instance, export again and retry on an empty instance.
2. Decide whether to mark history as read before the first complete sync. This is a one-time choice. Even an empty first sync or leaving the option off uses that opportunity. Check the first message count, last arrival, unread state and missing bodies, then refresh again to verify incremental collection.
3. Keep server copies through verification. **Delete after download** can remove originals as early as the first sync once each message has downloaded in full. Retention in days starts at each message's first complete download on the new instance. Changing the number of days affects existing messages. Check UIDL support before enabling linked deletion. Without UIDL, local deletions do not propagate, but deletion after download or after a set number of days can still take effect. Rolling back the volume cannot restore deleted provider copies.

#### Reconcile imports by original message

Wait for each account to finish syncing and identify messages already present. Create destination folders under **Settings → Local folders** and import missing messages in `.mbox` and `.eml` batches. Put local Sent snapshots in a dedicated local archive and retain the mapping to the original account and Sent folder. Import creates local messages only. It does not recreate the outbox or upload messages to the provider's Sent folder.

| Source, folder and batch | Original | Skipped at export | Already synced | Imported | Duplicates | Failed | Destination | Reconciliation |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Example · POP3 local archive, batch 1 | 2 | 0 | 0 | 2 | 0 | 0 | 2 | Last message and attachment verified |
| Example · Same message imported again into empty folder B | 1 | 0 | 0 | 0 | 1 | 0 | 0 | Opened and verified in local folder A |

Import checks the SHA-256 of each raw MIME message across all local folders of the same local account. If you import identical bytes into A and then B, the second import counts a duplicate and adds nothing to B. Record where the message is stored and which original folders contained it. Messages with the same `Message-ID` but different bytes can both be imported. Compare copies synced to online accounts separately. Check the messages you can open in each batch and investigate export skips separately from import failures.

### 7. Verify, switch over and roll back

Verify accounts, folders, tags, rules, signatures, message counts, attachments, reminders, sending and receiving, sign-in and MCP permissions. Resolve discrepancies before opening the new site. Allow only one instance to send and receive for a given mailbox during the switch. Before restoring automatic POP3 deletion, check your backups and which messages would be removed, then enable it per account.

#### Preserve changes since cutover before rolling back

1. Freeze writes, sending and receiving on the new instance. Export new ordinary messages, save drafts separately and record queued deliveries and pending writes. Both individual and folder exports omit local-only Sent copies. Count these per account. In a signed-in browser, open `/api/v1/auth/session` and record only `data.instanceId`.
2. Stop the new instance and back up the entire new volume, matching master key and deployment configuration. Mount a copy of the stopped backup read-only. Replace `INSTANCE_UUID` below with the recorded instance ID and run the script from step 4. It opens `mail/mailx-<uuid>.sqlite3`, verifies `host_binding` and extracts the snapshots from `mail/blobs/` along with their envelopes. If SHM is missing, follow step 4 using the original database filename in a separate writable copy.

   ```sh
   python3 export-sent.py /new-backup/mail /private/rollback-sent INSTANCE_UUID
   ```

3. Compare the full index with the pre-cutover inventory, ordinary exports and the provider's Sent folder by account, acceptance time, Message-ID and snapshot SHA-256. Verify each new message and its delivery status. Resolve discrepancies before starting the old image with its original configuration, complete old volume and matching key. Keep outbound restrictions in place. Check sign-in, proxies and POP3 policies. Follow step 6 to import only missing messages, store envelopes separately and verify counts and attachments before restoring mail flow and access.

#### Recover owner access while the new instance is stopped

If a registered single-owner instance needs a local login reset, stop it and take a backup first. Run a one-off maintenance container from the same deployment directory with the same image version, volume, service user and matching master key. Use a trusted terminal; the commands below assume `compose.yml` in the current directory—adjust the Compose file and login address as needed.

```sh
docker compose stop mailx
docker compose run --rm --no-deps mailx reset-owner --email owner@example.com
```

The command revokes Web sessions, resets the local password and enables two-factor authentication. On success, store the temporary password and recovery codes securely and set up the authenticator with the new secret. Run `docker compose start mailx`, sign in and change the temporary password. Use this command only with a registered single-owner volume.
