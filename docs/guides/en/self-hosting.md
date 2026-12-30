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
