---
title: Self-host MailX Server
description: Build and run MailX Server, set up two HTTPS origins, and back up and restore your data.
sidebar:
  label: Self-hosting
---

MailX Server hosts the browser workspace for multiple users. Each user gets a separate mailbox store, including server-persisted local folders with `.eml`/`.mbox` browser import (up to 100 files and 64 MiB per upload; keep reverse-proxy body limits at least `64m`) and streaming `.eml`/`.mbox` downloads. Run one instance on a machine with persistent local storage and give it two HTTPS origins, one for the workspace and one for isolated mail content.

## Deploy with Compose

From the repository root, prepare the bind mounts on the Linux host. The container runs as UID and GID 10001. Generate the key once and keep a separate protected copy.

```sh
umask 077
mkdir -p mailx-data secrets
(set -C; openssl rand -hex 32 > secrets/mailx-master-key)
sudo chown 10001:10001 mailx-data secrets/mailx-master-key
sudo chmod 0400 secrets/mailx-master-key
```

Create a `.env` file beside `compose.example.yaml` with your origins and the proxy peer address as seen by the container. The example peer below must be replaced with the actual address, such as the Docker bridge gateway for a host proxy. Publish only ports 80 and 443 at the proxy.

```dotenv
MAILX_PUBLIC_ORIGIN=https://mail.example.com
MAILX_BODY_ORIGIN=https://mail-body.example.net
MAILX_TRUSTED_PROXIES=172.17.0.1/32
```

```sh
docker compose -f compose.example.yaml up -d --build
docker compose -f compose.example.yaml ps
docker compose -f compose.example.yaml exec mailx cat /data/auth/local-setup.token
```

With local sign-in enabled, enter the one-time token on the workspace setup page and save your TOTP recovery codes. Local mode creates a single administrator account: once the token is used, there is no way to add a local account, and multi-user hosting requires OIDC. For OIDC, register `https://mail.example.com/api/v1/auth/oidc/callback` at the identity provider and configure its issuer and client ID. Set the following options on the `mailx` service under `environment` and recreate the container when you change them.

## Environment variables

| Variable | Purpose and default |
| --- | --- |
| `MAILX_BIND`, `MAILX_BODY_BIND` | Listen on `0.0.0.0:8080` and `0.0.0.0:8081` by default. Compose publishes each port on the host loopback. |
| `MAILX_PUBLIC_ORIGIN`, `MAILX_BODY_ORIGIN` | Bare, distinct public HTTPS origins. Without explicit values the binary uses HTTP loopback and the listener ports. |
| `MAILX_TRUSTED_PROXIES` | Comma-separated peer IPs or CIDRs trusted for `X-Forwarded-For`. Defaults to loopback. Use the narrowest range and overwrite incoming forwarding headers at the public proxy. |
| `MAILX_DATA_DIR`, `MAILX_STATIC_DIR` | Persistent data and built frontend. The image uses `/data` and `/app/static`. |
| `MAILX_MASTER_KEY_FILE` or `MAILX_MASTER_KEY` | Required 32-byte key in hex, Base64 or Base64url. The file form reads a read-only secret mounted outside `/data`. |
| `MAILX_AUTH_MODE` | `local`, `oidc` or `both`. Defaults to `local`, or `both` when OIDC is configured. `local` creates one administrator account and cannot add local users; multi-user hosting needs OIDC. |
| `MAILX_OIDC_ISSUER`, `MAILX_OIDC_CLIENT_ID`, `MAILX_OIDC_CLIENT_SECRET_FILE` | HTTPS issuer, client ID and optional client secret file. `MAILX_OIDC_CLIENT_SECRET` also accepts the secret directly. |
| `MAILX_OIDC_REDIRECT_URI`, `MAILX_OIDC_SCOPES` | Defaults to the main origin plus `/api/v1/auth/oidc/callback`, and `openid profile email`. |
| `MAILX_OIDC_PROVIDER_NAME`, `MAILX_OIDC_ROLE_CLAIM`, `MAILX_OIDC_ALLOWED_SUBS` | Display name, optional role claim and comma-separated allowed subjects. An empty subject list admits identities from the configured issuer. |
| `MAILX_MAX_ACTIVE_USERS`, `MAILX_IDLE_EVICT_SECS` | Active runtime limit and idle eviction threshold. Default to 64 and 1800 seconds. |
| `MAILX_REMOTE_MCP_ENABLED`, `MAILX_MCP_OAUTH_MODE` | Default to `false` and `disabled` (`none` is equivalent). Remote MCP requires an explicit choice of `builtin` or `external_oidc`. |
| `MAILX_MCP_OAUTH_SCOPES` | External OIDC resource scopes. Defaults to the configured OIDC scopes. |
| `MAILX_MCP_OAUTH_DCR_ENABLED`, `MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS` | DCR is off by default. Enabling it requires remote MCP, built-in OAuth and a nonempty comma-separated list of exact callback hosts. |
| `MAILX_ALLOWED_PRIVATE_HOSTS`, `MAILX_ALLOW_PRIVATE_OUTBOUND` | Exact hostnames or IPs allowed to reach private addresses, and a broad private-network opt-in. Default to an empty list and `false`. Link-local and known EC2 IPv6 metadata addresses remain blocked. |
| `MAILX_ALLOW_CUSTOM_PROXIES` | Defaults to `false`. Enable it for trusted SOCKS5 or HTTP CONNECT proxies configured on the relevant account or service. A private proxy also needs a private host exception. |
| `MAILX_BRAND_NAME`, `MAILX_APP_TITLE`, `MAILX_APP_DESCRIPTION` | Optional instance brand name (shown on sign-in, OAuth consent, the browser title bar, and TOTP issuer labels), document title (defaults to the brand name), and meta description. |
| `MAILX_CUSTOM_STATIC_DIR` | Optional read-only directory served under `/custom/*` on the main origin (mount as `:ro` in containers) for same-origin icons and social preview images. |
| `MAILX_CUSTOM_ICON_URL`, `MAILX_CUSTOM_ICON_DARK_URL`, `MAILX_CUSTOM_APPLE_TOUCH_ICON_URL`, `MAILX_CUSTOM_OG_IMAGE_URL` | Optional same-origin `/custom/*` image paths (such as `/custom/icon.webp`); require `MAILX_CUSTOM_STATIC_DIR` and receive automatic `?v=` content-hash query strings at startup for immutable caching. |
| `MAILX_CUSTOM_LAUNCHER_LINKS` | Optional JSON array of up to 12 suite navigation links (`name`, `url`, and optional `description` / `descriptionEn`; `url` restricted to HTTPS or loopback), rendered as an app switcher on sign-in and in the browser title bar. |

### Enable optional access

To expose remote MCP, set `MAILX_REMOTE_MCP_ENABLED=true` and choose the OAuth mode explicitly. Use `builtin` for MailX's own consent page, or configure an OIDC issuer and choose `external_oidc`. Then enable MCP for the user in Web Settings. Copy the endpoint from the MCP settings page.

For dynamic registration, additionally set `MAILX_MCP_OAUTH_DCR_ENABLED=true` in built-in mode and set `MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS` to your clients' exact callback hostnames. Each callback must use HTTPS or loopback HTTP. The list uses exact host matching without wildcards or implicit subdomains.

For private mail, identity or AI endpoints, set `MAILX_ALLOWED_PRIVATE_HOSTS` to just the trusted hosts. Use the broad setting only on an instance whose users you trust to reach its private network. Enable custom proxies separately. Web Account & Security and MCP Settings show the instance's current choices.

### Network compatibility

A local TUN proxy such as Clash/Mihomo or sing-box resolves IMAP, SMTP and remote-image hosts into its own fake-IP ranges (`198.18.0.0/15`, `2001:2::/48`). MailX accepts those addresses only when the target is given as a hostname: TLS still verifies the certificate for that name, so the mapping cannot redirect the connection to an unverified peer. A target written as a literal fake-IP address is still rejected, and link-local and cloud metadata addresses stay blocked.

Where the proxy offers a SOCKS5 or HTTP CONNECT endpoint, configure it on the account or service instead and let the proxy resolve the name, rather than relying on the fake-IP range.

## Terminate TLS on two origins

Point both DNS names to the reverse proxy. Keep its upstreams separate. Do not share cookies between origins, log body URLs containing temporary tokens, or strip MailX's isolation headers. Serve both origins over HTTPS and preserve the host and scheme when forwarding.

### Caddy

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

### Nginx

Supply certificates for both DNS names using your certificate manager.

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

server {
    listen 443 ssl;
    server_name mail-body.example.net;
    ssl_certificate /etc/letsencrypt/live/mail-body.example.net/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/mail-body.example.net/privkey.pem;
    access_log off;

    location / {
        proxy_pass http://127.0.0.1:8081;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto https;
    }
}
```

## Back up and restore

Stop MailX before copying `/data` for a consistent snapshot of SQLite, attachments and credentials. Include `auth/mailx-auth.sqlite3`, each `users/<UUID>/mailx.sqlite3`, its `vault.enc`, and all other files under `/data`. Keep the matching master key in a separate protected backup. An online SQLite backup with the SQLite `.backup` command is consistent for one database, but it does not capture attachments or provide a whole-instance snapshot. Avoid copying an individual SQLite file while it is being written.

```sh
docker compose -f compose.example.yaml stop mailx
sudo tar -czf mailx-data-backup.tar.gz mailx-data
sudo chmod 0600 mailx-data-backup.tar.gz
docker compose -f compose.example.yaml start mailx
```

To restore, stop the target instance, extract the archive into an empty data directory, restore its ownership for UID/GID 10001 and mount the matching master key. Preserve the user directory names and restore the authentication database together with tenant data. Start once and verify sign-in, a known message and attachment, and a mailbox connection.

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
