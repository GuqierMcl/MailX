---
title: Self-host MailX Server
description: Run MailX Server on a single port with zero configuration, complete unified onboarding and backup restore, or enable optional dual-origin hardening.
sidebar:
  label: Self-hosting
---

MailX Server hosts your personal MailX workspace in a browser on your own machine or NAS, keeping your mail and settings persistently available from any browser (use in-app **Spaces** to separate multiple mailboxes or roles). It includes server-persisted local folders with `.eml`/`.mbox` browser import (up to 100 files and 64 MiB per upload; keep reverse-proxy body limits at least `64m`) and streaming `.eml`/`.mbox` downloads. Run one instance on a machine or NAS with persistent local storage.

MailX Server uses **one port (`8080`)** by default. On first startup it generates and saves a master key. Message bodies render in an isolated sandbox on the same port. You can also enable dual-origin isolation.

## Quick start (zero-config single port)

**The first person to complete local registration becomes the administrator.** Web registration is available only when local sign-in is enabled and the instance has no users. Restrict access to the person deploying MailX until setup is complete. In mixed mode, the first OIDC sign-in also closes Web registration.

Start MailX with Docker:

```sh
docker build -t mailx-server:local .
docker run -d --name mailx -p 8080:8080 -v mailx-data:/data mailx-server:local
```

Or use `compose.example.yaml` from the repository root:

```sh
docker compose -f compose.example.yaml up -d --build
```

1. **Create the administrator account.** Open `http://<your-host>:8080` and enter your email address, an optional display name, and a password.
2. **Set up two-factor authentication.** Two-factor authentication (TOTP) is selected by default. Scan the QR code with an authenticator app, enter the 6-digit code, and save the 8 single-use recovery codes. You can also clear the checkbox and enable it later in Account & Security.
3. **Connect mailboxes or restore a backup.** MailX signs you in automatically after registration. Connect a mailbox or click **Restore from .mailxbak backup** below the mailbox form to import accounts, signatures, tags, and rules from MailX Desktop or another instance.

MailX Server is designed for a single personal owner: you can sign in with the local account or connect your own identity provider (OIDC, such as Authentik or Authelia) for personal single sign-on. Pre-release multi-user hosting options are **planned to be removed in a future update**, converging OIDC to a single-owner identity binding where every sign-in method accesses the same personal data (with a smooth migration path for existing single-user OIDC setups)—avoid deploying one instance for multiple users. By default the container stores a 32-byte master key at `/data/auth/master.key` (permissions `0600`). Back it up together with `/data`.

### Sign-in and account security

To sign in with a local account, enter your email address and password. If two-factor authentication is on, enter the current 6-digit code from your authenticator app or an unused recovery code.

Local sign-in lasts 12 hours unless you select **Stay signed in on this browser for 30 days**. This box is unchecked by default. Select it only on a trusted device. Sessions created during setup or through an identity provider (OIDC) last 12 hours. Sessions survive server restarts and expire on schedule even if you keep using MailX.

If the workspace fails to start after you sign in, you can retry or sign out from the error page.

Open **Settings → Account & Security** to see when your session expires. When the server allows local sign-in, you can also manage two-factor authentication and other browser sessions for your local account here.

- To **enable two-factor authentication**, enter your current password, scan the new QR code, enter the code from your app, and save the 8 recovery codes. Turning two-factor authentication on or off signs you out of all other browsers and keeps the original expiry time in this browser.
- To **disable two-factor authentication, regenerate recovery codes, or sign out other sessions**, enter your current password. If two-factor authentication is on, also enter a fresh code from your app or an unused recovery code. Regenerating codes invalidates the entire previous set immediately.

Existing OIDC users can continue to sign in after the upgrade. To add a local administrator, run `reset-local-admin`. For single sign-on only, set `MAILX_AUTH_MODE=oidc`.

Upgrade the server and Web assets together. If you already had MailX open, reload the page before creating the administrator account or regenerating recovery codes. Existing administrators can sign in as usual.

### Access over a local network

Open `http://<server IP>:8080` on a device on the same network to add accounts, send and receive mail, and copy text. The setup, sign-in, and account security pages warn you when the connection is unencrypted. The 30-day option also works over HTTP. Use it only on a trusted device and a trusted private network. Anyone who intercepts your session cookie could access your mailbox until the session expires. Use HTTPS to protect passwords, verification codes, and session cookies from interception.

Some browsers restrict system notifications. You can still check the unread count in the browser tab, or connect over HTTPS and grant notification permission. You can use the local address and an HTTPS reverse proxy at the same time.

### NAS bind mounts and `PUID` / `PGID`

When binding a host directory on fnOS, Synology, Unraid, or another NAS, the container entrypoint automatically aligns `/data` ownership at startup and drops privileges with `gosu` to the requested UID/GID (default `10001:10001`), so manual `chown` is unnecessary:

```sh
docker run -d --name mailx \
  -p 8080:8080 \
  -e PUID=1000 -e PGID=1000 \
  -v /vol1/docker/mailx:/data \
  mailx-server:local
```

If you start the container as a non-root user via `docker run --user <uid>:<gid>`, the entrypoint skips ownership changes and executes the server directly.

## Environment variables

Defaults work out of the box for most deployments. All variables below are optional; recreate the container after changing them.

| Variable | Purpose and default |
| --- | --- |
| `PUID`, `PGID` | UID and GID used inside the container (default `10001`). Set to your NAS user's ID when using host bind mounts to align `/data` ownership automatically. |
| `MAILX_BIND`, `MAILX_BODY_BIND` | Main server listens on `0.0.0.0:8080` by default. `MAILX_BODY_BIND` (default `0.0.0.0:8081`) is only opened when `MAILX_BODY_ORIGIN` is explicitly set for dual-origin hardening. |
| `MAILX_PUBLIC_ORIGIN`, `MAILX_PUBLIC_ORIGINS` | Optional explicit public origin(s) (single or comma-separated, scheme + host + optional port). When unset, same-Host validation and cookie `Secure` flags adapt dynamically so LAN HTTP, Tailscale, and HTTPS reverse proxies (such as fnOS FN Connect) work together. |
| `MAILX_BODY_ORIGIN` | Optional dedicated origin for isolated mail bodies (dual-origin hardening). When unset, bodies are served on the main port under `/body/*` inside an opaque `sandbox` without `allow-same-origin`. |
| `MAILX_TRUSTED_PROXIES` | Comma-separated peer IPs or CIDRs trusted for `X-Forwarded-For` / `X-Forwarded-Proto`. Defaults to loopback. Use the narrowest range and overwrite incoming forwarding headers at the public proxy. |
| `MAILX_DATA_DIR`, `MAILX_STATIC_DIR` | Persistent data and built frontend. The image uses `/data` and `/app/static`. |
| `MAILX_MASTER_KEY_FILE` or `MAILX_MASTER_KEY` | Optional 32-byte key in hex, Base64, or Base64url. When unset, a key is auto-generated and saved to `/data/auth/master.key`. Mount a read-only secret outside `/data` if you want the key stored separately from data. |
| `MAILX_AUTH_MODE` | `local`, `oidc` or `both`. Defaults to `local`, or `both` when OIDC is configured. `local` creates one local administrator account; multi-user provisioning under `oidc` / `both` is transitional and planned to converge to single-owner identity binding. |
| `MAILX_OIDC_ISSUER`, `MAILX_OIDC_CLIENT_ID`, `MAILX_OIDC_CLIENT_SECRET_FILE` | HTTPS issuer, client ID and optional client secret file. `MAILX_OIDC_CLIENT_SECRET` also accepts the secret directly. |
| `MAILX_OIDC_REDIRECT_URI`, `MAILX_OIDC_SCOPES` | Defaults to the main origin plus `/api/v1/auth/oidc/callback`, and `openid profile email`. |
| `MAILX_OIDC_PROVIDER_NAME`, `MAILX_OIDC_ROLE_CLAIM`, `MAILX_OIDC_ALLOWED_SUBS` | Display name, optional role claim and comma-separated allowed subjects. An empty subject list admits identities from the configured issuer. |
| `MAILX_MAX_ACTIVE_USERS`, `MAILX_IDLE_EVICT_SECS` | Active runtime limit and idle eviction threshold. Default to 64 and 1800 seconds. |
| `MAILX_REMOTE_MCP_ENABLED`, `MAILX_MCP_OAUTH_MODE` | Default to `false` and `disabled` (`none` is equivalent). Remote MCP requires an explicit choice of `builtin` or `external_oidc`. |
| `MAILX_MCP_OAUTH_SCOPES` | External OIDC resource scopes. Defaults to the configured OIDC scopes. |
| `MAILX_MCP_OAUTH_DCR_ENABLED`, `MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS` | DCR is off by default. Enabling it requires remote MCP, built-in OAuth and a nonempty comma-separated list of exact callback hosts. |
| `MAILX_ALLOWED_PRIVATE_HOSTS`, `MAILX_ALLOW_PRIVATE_OUTBOUND` | Exact hostnames or IPs allowed to reach private addresses, and a broad private-network opt-in. Default to an empty list and `false`. Link-local and known EC2 IPv6 metadata addresses remain blocked. |
| `MAILX_ALLOW_CUSTOM_PROXIES` | Defaults to `false`. Enable it for trusted SOCKS5 or HTTP CONNECT proxies configured on the relevant account or service. A private proxy also needs a private host exception. |
| `MAILX_UPDATE_CHECK` | On by default. Set to `off` or `false` to disable all outbound version checks (automatic and manual); the state stays `idle`. Checks only contact MailX's GitHub / CNB release addresses and never use account credentials or account proxies. |

### Enable optional access

To expose remote MCP, set `MAILX_REMOTE_MCP_ENABLED=true` and choose the OAuth mode explicitly. Use `builtin` for MailX's own consent page, or configure an OIDC issuer and choose `external_oidc`. Then enable MCP for the user in Web Settings. Copy the endpoint from the MCP settings page.

For dynamic registration, additionally set `MAILX_MCP_OAUTH_DCR_ENABLED=true` in built-in mode and set `MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS` to your clients' exact callback hostnames. Each callback must use HTTPS or loopback HTTP. The list uses exact host matching without wildcards or implicit subdomains.

For private mail, identity or AI endpoints, set `MAILX_ALLOWED_PRIVATE_HOSTS` to just the trusted hosts. Use the broad setting only on an instance whose users you trust to reach its private network. Enable custom proxies separately. Web Account & Security and MCP Settings show the instance's current choices.

### Update notice

About 5 seconds after startup, the server checks whether a newer release than the running server version exists, then checks hourly while running. The check runs in the server process and only reads MailX's release manifest (GitHub first, falling back to the CNB mirror). It never uses account credentials or account proxies, the browser never contacts those addresses directly, and failures stay silent until the next round. When a newer version is found, the update icon in the Web title bar shows a notice; click it to read the release notes and open the GitHub release page in a new tab. Users can also check manually in **Settings → About**.

The server only notifies; it never downloads or installs automatically. Upgrades are still done by the instance administrator by updating the container image or server binary. For offline deployments or when checks are not wanted, set `MAILX_UPDATE_CHECK=off` to disable all outbound checks (manual checks stay `idle` as well).

### Network compatibility

A local TUN proxy such as Clash/Mihomo or sing-box resolves IMAP, SMTP and remote-image hosts into its own fake-IP ranges (`198.18.0.0/15`, `2001:2::/48`). MailX accepts those addresses only when the target is given as a hostname: TLS still verifies the certificate for that name, so the mapping cannot redirect the connection to an unverified peer. A target written as a literal fake-IP address is still rejected, and link-local and cloud metadata addresses stay blocked.

Where the proxy offers a SOCKS5 or HTTP CONNECT endpoint, configure it on the account or service instead and let the proxy resolve the name, rather than relying on the fake-IP range.

## Reverse proxy and optional dual-origin hardening

### Single-origin reverse proxy (recommended for most setups)

Forward a single HTTPS hostname to `127.0.0.1:8080`, preserve `Host`, `X-Forwarded-Proto`, and `X-Forwarded-For`, and disable proxy buffering for live event streams. Do not log `/body/` URLs containing temporary tokens or strip MailX's isolation headers.

#### Caddy

```caddyfile
mail.example.com {
    reverse_proxy 127.0.0.1:8080 {
        header_up X-Forwarded-For {http.request.remote.host}
    }
}
```

#### Nginx

```nginx
server {
    listen 443 ssl;
    server_name mail.example.com;
    ssl_certificate /etc/letsencrypt/live/mail.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/mail.example.com/privkey.pem;
    client_max_body_size 64m;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_buffering off;
        proxy_read_timeout 3600s;
    }
}
```

### Dual-origin hardening (optional)

For public deployments that require strict cross-origin separation of email HTML, set both `MAILX_PUBLIC_ORIGIN=https://mail.example.com` and `MAILX_BODY_ORIGIN=https://mail-body.example.net`, publish port `8081` to your reverse proxy, and optionally mount an external `MAILX_MASTER_KEY_FILE` outside `/data`:

```caddyfile
mail.example.com {
    reverse_proxy 127.0.0.1:8080 {
        header_up X-Forwarded-For {http.request.remote.host}
    }
}

mail-body.example.net {
    log {
        output discard
    }
    reverse_proxy 127.0.0.1:8081
}
```

## Back up and restore

Run `/app/mailx-server reset-local-admin --data-dir /data --email <admin-email>` inside the container with the original data directory and its matching master key. Use `--email` to specify the email address for future sign-ins. For an existing local administrator, the command preserves the account's mail and settings, revokes all its Web sessions and re-enables two-factor authentication. Set up your authenticator with the new key and securely store the temporary password and new recovery codes printed by the command.

If the instance has no local administrator, the command creates a separate local account. If it finds several local administrators, it stops and asks you to check which account owns the data.

Before rolling back to a version that requires two-factor authentication, enable it for the local administrator in the current version and save the recovery codes.

Stop MailX before copying `/data` for a consistent snapshot of SQLite, attachments, credentials, and the auto-generated master key. Include `auth/mailx-auth.sqlite3`, `auth/master.key` (when not using an external key file), each `users/<UUID>/mailx.sqlite3`, its `vault.enc`, and all other files under `/data`. If you use an external `MAILX_MASTER_KEY_FILE`, back it up in a separate protected location. An online SQLite backup with `.backup` is consistent for one database, but it does not capture attachments or provide a whole-instance snapshot. Avoid copying an individual SQLite file while it is being written.

```sh
docker compose -f compose.example.yaml stop mailx
sudo tar -czf mailx-data-backup.tar.gz mailx-data
sudo chmod 0600 mailx-data-backup.tar.gz
docker compose -f compose.example.yaml start mailx
```

To restore, stop the target instance, extract the archive into an empty data directory, preserve tenant directory names, and restore the authentication database, master key, and tenant data together. On startup the entrypoint aligns directory ownership automatically. Verify sign-in, a known message and attachment, and a mailbox connection.

To migrate personal mail accounts, signatures, tags, and rules between MailX Desktop and a self-hosted instance, you can also export and restore an encrypted `.mailxbak` archive directly under **Sync & Backup** in Settings.

## Build amd64 and arm64 images

Docker Buildx can build each target with the repository's Dockerfile. For a multi-platform push, configure a builder with both platforms available through native workers or emulation, and authenticate to your registry. Replace the image name with a registry and repository you control.

```sh
docker buildx build --platform linux/amd64,linux/arm64 \
  --tag registry.example.com/team/mailx-server:your-tag --push .
docker buildx imagetools inspect registry.example.com/team/mailx-server:your-tag
# Build a single platform into the local image store instead.
docker buildx build --platform linux/arm64 --tag mailx-server:local --load .
```

For a registry image, set `MAILX_IMAGE` in `.env`, then use `docker compose -f compose.example.yaml pull` and `docker compose -f compose.example.yaml up -d --no-build`.
