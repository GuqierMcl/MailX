---
title: Reverse proxy & access security
description: Put MailX Server behind HTTPS, manage sign-in sessions, and optionally enable OIDC and remote MCP.
sidebar:
  label: Reverse proxy & security
---

On a trusted LAN you can open `http://<server-ip>:8080` directly. For internet access, browser notifications, and protecting passwords and session cookies in transit, place MailX Server behind an HTTPS reverse proxy.

## Set up an HTTPS reverse proxy

Forward requests to `127.0.0.1:8080`, preserve `Host`, overwrite `X-Forwarded-Proto` and `X-Forwarded-For`, disable buffering for live events, and allow at least `70m` request bodies (Web mail imports accept up to 64 MiB).

### Caddy

```text
mail.example.com {
    reverse_proxy 127.0.0.1:8080 {
        header_up X-Forwarded-For {http.request.remote.host}
    }
}
```

### Nginx

```nginx
server {
    listen 443 ssl;
    server_name mail.example.com;
    ssl_certificate /etc/letsencrypt/live/mail.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/mail.example.com/privkey.pem;
    client_max_body_size 70m;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_buffering off;
        proxy_read_timeout 3600s;
    }
}
```

### Confirm the origin in the browser

1. Open **Settings → Server → Access and reverse proxies** and add your proxy's direct IP or smallest CIDR under trusted proxies (only loopback is trusted by default).
2. To pin your public URL, enter `https://mail.example.com` as the primary origin. If you also want to keep LAN access, add it under additional origins.
3. Save, open the confirmation link in a new tab, sign in with your local password, and confirm within **5 minutes**. Unconfirmed changes roll back automatically.

:::tip[Optional: dual-origin body isolation]
Single-origin mode already renders message bodies inside an isolated sandbox, which fits most setups. To isolate bodies on a separate domain, set `MAILX_BODY_ORIGIN=https://mail-body.example.net` and proxy port `8081` to that hostname.
:::

## Sign-in and session security

- **Session lifetime**: local password and OIDC sessions last **12 hours** by default. On a trusted device, you can select **Stay signed in on this browser for 30 days** (sessions survive server restarts).
- **Password & 2FA**: under **Settings → Account & Security**, change your local password, toggle TOTP two-factor authentication, or regenerate recovery codes. Credential changes automatically sign out other browsers.
- **Active sessions & sign-in history**: label browsers, review sign-in IPs, or click **Sign out other sessions** at any time. New sign-ins from other browsers trigger an in-app alert, and the server keeps **90 days** of security events.

## Link OIDC sign-in (optional)

You can link one external OIDC identity for quick sign-in while keeping your local password available as a fallback:

1. Sign in with your local password on your confirmed HTTPS primary site, open **Settings → Server → OIDC sign-in**, and copy the callback URL (such as `https://mail.example.com/api/v1/auth/oidc/callback`) into your provider (authorization code flow with PKCE S256).
2. Enter the issuer URL, Client ID, display name, and optional Client Secret, verify your local password, and sign in with your provider.
3. Return to the same browser within **5 minutes** to confirm. Only the exact linked `issuer` and `subject` can sign in through that provider.

## Enable remote MCP (optional)

Remote MCP starts off. Once enabled, remote AI clients can access your mail tools over HTTPS Streamable HTTP:

1. Open **Settings → Server → Remote MCP**, choose **Built-in OAuth** or **External OIDC**, and save.
2. Open **Settings → MCP**, review the scope, and turn on **Allow MCP tools** (moving messages to Trash requires a separate toggle).
3. Register an OAuth client (or enable dynamic client registration with an allowed callback host list), or issue a personal access token (PAT) that you can revoke anytime.

## Outbound network & private hosts

By default, MailX Server blocks connections to private network addresses and keeps custom proxies off. To reach private mail servers, a local identity provider, LAN AI models (such as Ollama), or a private SOCKS5 / HTTP proxy, add each allowed hostname or IP under **Settings → Server → Outbound network access**.

When running behind a local TUN proxy (such as Clash/Mihomo or sing-box), MailX accepts fake-IP addresses resolved from hostnames; where available, prefer configuring an explicit SOCKS5 or HTTP CONNECT proxy directly on the account or service.

## Connections for background alerts

- **Open the workspace.** You can configure [external notifications](self-hosting.md#receive-new-mail-alerts-with-the-page-closed) over a LAN, overlay network, other private network or public connection. HTTP exposes sign-in credentials and destination settings in transit. Web Push requires a secure browser context. Use trusted HTTPS, including on an encrypted overlay where a plain HTTP page still faces browser restrictions. Proxy `/mailx-push.js` at the workspace root, preserve the JavaScript type and cache revalidation, and forward SSE promptly.
- **Deliver from the server.** Allow each private receiver by hostname or IP, including overlay hosts in `100.64.0.0/10`. Confirm cleartext delivery separately for each HTTP webhook, Bark or ntfy destination. Use an HTTPS hostname with a matching certificate for TUN-mapped addresses. Push endpoints require HTTPS. Specify the final destination directly as redirects are rejected.
- **Deliver through a proxy.** If the server cannot reach Telegram or a push service directly, turn on custom proxies in **Settings → Server → Network access**, allow the proxy there if it is on a private network, then set the app default route to a custom proxy in **Settings → Network**. Notifications have no separate proxy setting. Allowed private destinations are still reached directly, so a private service available only through the proxy cannot receive them. The proxy resolves HTTPS hostnames. The server must be able to resolve HTTP destinations to a public address. A proxy failure counts as not sent and never falls back to a direct connection.
- **Receive on a device.** The workspace can stay private. Both the server and browser need access to the browser’s push service. Phones using ntfy also need access to their subscription server. Away from the LAN, reconnect to the workspace to read mail from an alert.
