---
title: Backup, upgrade & recovery
description: Update MailX Server images, back up and restore your data volume, and recover owner sign-in or site access.
sidebar:
  label: Backup, upgrade & recovery
---

## Upgrade MailX Server

MailX Server checks for newer releases hourly by default and shows a notice in the title bar (you can turn this off under **Settings → Server**). Back up your data directory first, then pull and restart in your `compose.yml` directory:

```sh
docker compose pull
docker compose up -d
```

## Back up and restore an instance

Stop the server before archiving `/data` so `auth/`, `mail/`, and the auto-generated `auth/master.key` stay consistent. If you use an external master key file, back it up separately as well:

```sh
docker compose stop mailx
umask 077
sudo tar -czf mailx-data-backup.tar.gz mailx-data
docker compose start mailx
```

**To restore**: stop the destination instance, extract the archive into a fresh empty folder so `/data/auth` and `/data/mail` sit directly under the mount with matching UID/GID ownership, supply the matching master key, and run `docker compose up -d`.

:::tip[Share settings with MailX Desktop]
To reuse mailbox accounts, signatures, templates, and rules between Desktop and MailX Server without copying volumes, connect both to the same encrypted vault under **Settings → Sync & Backup** or use a `.mailxbak` file.
:::

## Restore notifications and roll back a version

Encrypted sync and preference imports can change mute rules. The instance authentication database holds external targets, encrypted credentials, the Web Push signing identity and browser grants. Restore it with the complete volume and matching key. A restart discards queued deliveries, retries and click mappings. New arrivals can trigger alerts again. Older alerts may open the inbox.

1. Before a rollback, disable each destination under **Settings → Server → External notifications**. Under **Settings → Notifications**, disable this browser and revoke other subscriptions. Check the receivers and keep a consistent volume backup. To remove the local registration, unsubscribe first, then unregister `/mailx-push.js` through the browser’s service worker controls for this site.
2. Isolate a restored copy and restrict outbound access before starting it. A backup can contain grants revoked since it was taken. Check that the older version opens the data safely. Review workspace origins, sessions, mailboxes and recipients. Allow only one instance to deliver. After upgrading again, review and test each target before enabling it.
3. Emergency owner reset pauses external notifications and revokes old sessions. Register browsers again after password or two-step verification changes. If notification preferences were damaged, repair them, reconfirm paused targets and enable each desired channel separately. Review verification alerts for each mailbox.

Messages already accepted by a service can still arrive. After deleting a destination in MailX, revoke bots, tokens or device keys at the provider as needed. Manage chat history, phone subscriptions and ntfy history at the receiving service.

## Emergency recovery commands

Run these commands from a trusted terminal on the deployment host. If you started MailX with `docker run`, replace `docker compose exec mailx` with `docker exec mailx`.

### Reset owner password and 2FA

If you forget your local password or lose your authenticator device, run this against the running container:

```sh
docker compose exec mailx /app/entrypoint.sh reset-owner --email owner@example.com
```

- Revokes all active Web sessions, prints a one-time temporary password, resets two-factor authentication, and suspends OIDC sign-in (also turning off external-OIDC remote MCP).
- Save the temporary password and recovery codes immediately, then sign in and set a new password under **Settings → Account & Security**.
- If the container is stopped, run `docker compose run --rm --no-deps mailx reset-owner --email owner@example.com` instead.

### Recover workbench access

If a confirmed domain expires or a reverse proxy change locks you out, stop the server and reset the origin back to loopback:

```sh
docker compose stop mailx
docker compose run --rm --no-deps mailx recover-access --origin http://127.0.0.1:8080
docker compose start mailx
```

This clears additional origins and trusted proxies, suspends OIDC, and disables remote MCP. Open `http://127.0.0.1:8080` locally (or via SSH port forwarding), sign in, and configure your new domain under **Settings → Server**.

## Advanced operations

### Headless owner provisioning

To create the owner before exposing any port (for automated deployments or Kubernetes init containers), run this before your first `up`:

```sh
docker compose run --rm --no-deps mailx init-owner --email owner@example.com
```

- Exits `0` on first creation and prints a one-time random password (for automation, mount a secret file and pass `--password-file <path>`, along with optional `--public-origin` and `--trusted-proxy` flags).
- Exits `3` idempotently when the instance already has a matching owner email (keeping existing credentials and settings); exits `1` or `2` on validation or lock errors—do not start the server in that case.
- Two-factor authentication starts off for CLI-provisioned owners; change the initial password and enable 2FA after first sign-in.

### Build multi-arch images

To build and push `linux/amd64` and `linux/arm64` images yourself from the repository root:

```sh
docker buildx build --platform linux/amd64,linux/arm64 \
  --tag registry.example.com/team/mailx-server:custom --push .
```
