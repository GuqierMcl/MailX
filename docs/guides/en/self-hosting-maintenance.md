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

Upgrading keeps pinned originals, local mail and POP3 originals. Existing per-folder downloads do not enable automatic backup. After upgrading, review coverage and choose folders under **Settings → Mail storage and backup**. To roll back, stop the server and restore the complete pre-upgrade data directory and its matching master key. Older versions reject a newer mail database. Switching images alone cannot undo changes to your data.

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
