---
title: Self-host MailX Server
description: Run MailX Server on a single port with zero configuration, complete unified onboarding and backup restore, or enable optional dual-origin hardening.
sidebar:
  label: Self-hosting
---

MailX Server keeps your mail in sync on your own computer or NAS. Open the same workspace in multiple browsers, connect several mailboxes and use Spaces to separate personal and work mail. Use persistent local storage.

## Quick start (zero-config single port)

**The first person to register owns the instance.** Restrict access to the deployer until setup is complete and start with an empty data directory. When moving from an older test installation, keep the original volume and matching master key and configure the new instance from scratch on a fresh volume. Check the [migration guide](/en/docs/self-hosting-migration/) for data held only on the old site before switching.

Install Docker on the host or NAS. Check the release notes for an image that explicitly supports single-owner registration. If that feature has yet to ship, start from a source revision containing it.

### Start with Compose

For a prebuilt image, copy `compose.example.yaml` to a new deployment directory. Set `MAILX_IMAGE` in a `.env` file next to it to the verified image name with its tag or digest. For example, to use the local image below, write `MAILX_IMAGE=mailx-server:single-owner`. Run this command in the deployment directory.

```sh
docker compose -f compose.example.yaml up -d --no-build
```

To start from source, run the following command at the repository root. The first build downloads dependencies. Both options store data in `mailx-data/` next to the Compose file.

```sh
docker compose -f compose.example.yaml up -d --build
```

### Start with Docker

You can also use Docker directly with a named volume called `mailx-data`. For this local image, first run `docker build -t mailx-server:single-owner .` at the repository root. If you have a prebuilt image, replace the last line with its full reference and skip the build.

```sh
docker run -d --name mailx --restart unless-stopped \
  -p 8080:8080 -v mailx-data:/data \
  mailx-server:single-owner
```

### Finish setup in the browser

1. **Create the owner account.** Open `http://<your-host>:8080` and enter your email address, an optional display name, and a password.
2. **Set up two-factor authentication.** Two-factor authentication (TOTP) is selected by default. Scan the QR code with an authenticator app, enter the 6-digit code, and save the 8 single-use recovery codes. You can also clear the checkbox and enable it later in Account & Security.
3. **Connect mailboxes or restore a backup.** MailX signs you in automatically after registration. Add and authorize your mailboxes. If you already use encrypted sync, open **Settings → Sync & Backup** at the top right to retrieve mailbox settings from your existing vault first. For an offline backup, click **Restore from .mailxbak backup** below the mailbox form.

Each instance has one owner. Sign in with your local password, add multiple mail accounts and switch between Spaces. By default the container stores a 32-byte master key at `/data/auth/master.key` (permissions `0600`). Back it up together with `/data`. The main port serves message bodies in an isolated sandbox by default. Manage access origins, proxies, network permissions, sign-in and remote MCP under **Settings → Server**. Changes persist across restarts.

### Headless owner provisioning (optional)

To register before opening any ports, prepare the image and run this command in a trusted terminal before `up`. Use the same volume, master key and service identity as the server. You can use an empty volume or an instance where the database exists but registration has not finished.

```sh
docker compose -f compose.example.yaml run --rm --no-deps mailx \
  init-owner --email owner@example.com
```

Save the randomly generated initial password when the command prints it. It appears only once. For automated deployments, mount a password file readable only by the service user and pass `--password-file <path>`. MailX reads the first UTF-8 line and prints no password. You can set a display name with `--display-name`, specify the primary site with `--public-origin https://mail.example.com` and repeat `--trusted-proxy <IP or CIDR>` for each trusted proxy. An explicit list replaces the default loopback addresses.

| Exit code | Meaning and next step |
| --- | --- |
| `0` | The owner was created. Start the server. |
| `3` | The instance passed validation and the existing owner's email matches. Start the server. The command still validates inputs and reads supplied files. It keeps the existing password and settings without comparing passwords. |
| `1` | Check for an email mismatch, a running server, invalid configuration, or a problem with the key or volume. Fix the issue before retrying. |
| `2` | Check the command arguments against `mailx-server --help`. |

If `init-owner` exits with `1` and reports a permissions error, check that the service user can create files in `auth/` and `mail/` and read and write the existing databases and SQLite sidecar files (`-wal`, `-shm`, `-journal`). Fix the mount or permissions and retry on the same volume. Keep the sidecar files. They may contain data that the main database does not yet hold.

Registration can fail after MailX creates `/data/auth/instance.sqlite3`. Use the exit code to decide whether to start the server. In Kubernetes, an init container can run this script each time a Pod is created. Use the same image, volume, key and identity as the server, mount the password file and stop the previous server first.

```sh
rc=0
/app/entrypoint.sh init-owner --email owner@example.com \
  --password-file /run/secrets/mailx_owner_password || rc=$?
case "$rc" in
  0|3) exit 0 ;;
  *) exit "$rc" ;;
esac
```

With Compose, run `docker compose -f compose.example.yaml up -d` after exit code `0` or `3`. Command-line provisioning leaves two-factor authentication off. After the first sign-in, change the initial password and enable two-factor authentication in **Settings → Account & Security**. Link an OIDC identity in the browser if needed.

### Sign-in and account security

MailX ignores leading and trailing whitespace in local owner passwords during setup, sign-in, password changes and identity checks. Internal spaces count. New passwords must be 8 to 256 bytes in UTF-8 after trimming.

To sign in with a local account, enter your email address and password. If two-factor authentication is on, enter the current 6-digit code from your authenticator app or an unused recovery code.

Local sign-in lasts 12 hours unless you select **Stay signed in on this browser for 30 days**. This box is unchecked by default. Select it only on a trusted device. Sessions created during setup or through an identity provider (OIDC) last 12 hours. Sessions survive server restarts and expire on schedule even if you keep using MailX.

If the workspace fails to start after you sign in, you can retry or sign out from the error page.

Whether you sign in with a local password or OIDC, **Settings** opens to **Account & Security** by default. Here you can see when your session expires, change your local password, manage two-factor authentication, and sign out other browsers.

- Select **Change local password**, enter your current password and type the new password twice. If two-factor authentication is on, enter a fresh code from your app or an unused recovery code. Changing your password signs out all other sessions. Your current session keeps its original expiry time.
- To **enable two-factor authentication**, enter your current password, scan the new QR code, enter the code from your app, and save the 8 recovery codes. Turning two-factor authentication on or off signs you out of all other browsers and keeps the original expiry time in this browser.
- To **disable two-factor authentication, regenerate recovery codes, or sign out other sessions**, enter your current password. If two-factor authentication is on, also enter a fresh code from your app or an unused recovery code. Regenerating codes invalidates the entire previous set immediately.

### Review sign-ins and sign out other browsers

Open **Settings → Account & Security → Active sessions**. Your current session appears first, followed by other sessions in order of recent activity. Tabs sharing a sign-in cookie share a session. Copy the sign-in IP or select **Edit name** to label this sign-in with up to 32 characters. Clear the field to remove the name. Signing in again creates a new session. Details unavailable before an upgrade show as unrecorded.

The count next to the heading includes your current session. The list shows up to five sessions by default. For example, if you have eight sessions, select **Show 3 more sessions** at the bottom to see all eight. Select **Show fewer sessions** to return to the first five. Refreshing the list keeps it expanded. Reopening **Account & Security** restores the default view.

Select **Refresh list** to update both the sessions and the sign-in summary. **Sign out other sessions** covers every other session when the server processes your request, including collapsed entries and sessions opened while you were confirming. You stay signed in here. The count in the confirmation updates with the list. The result shows how many sessions actually ended. The button disappears from the list when only your current session remains.

If a session ends while you edit its name, you can still copy your draft. If the connection drops or MailX cannot confirm a name change or sign-out within 10 seconds, check the latest list before trying again. MailX never resubmits the change automatically.

Session times use your local time zone. In a narrow settings panel, select **Details** to see when a session started and when it expires. You can still copy the sign-in IP and check the last activity time with the details collapsed.

If you forgot to sign out on a borrowed computer, open MailX on your phone. Check the time, browser and IP, select **Sign out this session**, then verify your local password and second factor if enabled. If you are unsure which session it is, select **Sign out other sessions**. Previously downloaded content may remain visible. Further access requires signing in again. Remote MCP grants and background mail sync continue working.

When another browser signs in, one visible tab per existing session displays an in-app alert. Sign-ins missed while offline are grouped on return. Select **View sign-in history** in the workspace or **View history** below the heading in Settings. If history is open, the alert appears below the list. When editing a session name or entering a password, close that dialog to see the alert. A new sign-in can come from a familiar device. If you do not recognize it, sign out other sessions, change your local password and check your identity provider account if using OIDC.

**Sign-in history** starts when you install a version with this feature. It covers successful and failed sign-ins, rate limits, sign-outs, revocations and expirations over the last 90 days. Earlier sign-ins are omitted. Existing sessions stay valid and their endings appear in history. **Original sign-in IP** identifies the session that ended. For example, if you use your phone to sign out a borrowed computer, the record shows the IP the computer used to sign in.

Filter by time, event type or method. Failed attempts are grouped by source, method and reason in five-minute intervals. Excess sources appear under “Other sources”. Filters and the seven-day count use the last attempt in each group, so a group can include attempts from just under five minutes before the cutoff. Rate limits, verification for account changes, canceled OIDC sign-ins and provider outages are excluded from failures.

Choose **View all records** to review the last 90 days. Select the failed sign-in count to see only failures from the last seven days. **×N** shows how many attempts a record represents. The count at the bottom refers to records. Use the copy button next to a recorded IP address to copy it.

Records are grouped by local date. The date stays visible as you scroll. The list hides the date heading when all matching records have loaded and are from today. Select **Load more** to see older records or **Reset** to restore the default filters. If there are no matches, you can also select **Clear filters**.

When new records match your filters, select **Show new records** to return to the first page. Your reading position stays in place until you refresh, and your filters stay selected.

### Access over a local network

Open `http://<server IP>:8080` on a device on the same network to add accounts, send and receive mail, and copy text. The setup, sign-in, and account security pages warn you when the connection is unencrypted. The 30-day option also works over HTTP. Use it only on a trusted device and a trusted private network. Anyone who intercepts your session cookie could access your mailbox until the session expires. Use HTTPS to protect passwords, verification codes, and session cookies from interception.

Some browsers restrict system notifications. You can still check the unread count in the browser tab, or connect over HTTPS and grant notification permission. You can use the local address and an HTTPS reverse proxy at the same time.

### NAS bind mounts and `PUID` / `PGID`

The entrypoint uses `gosu` to run MailX as the service user. Only after that user validates the inputs does the entrypoint create a missing data directory or set ownership of an empty one. For an existing mount, use the numeric UID and GID that already own the data. The default is `10001:10001`. If your container drops `CHOWN`, assign the empty directory to the service user before starting it.

```sh
docker run -d --name mailx \
  -p 8080:8080 \
  -e PUID=1000 -e PGID=1000 \
  -v /vol1/docker/mailx:/data \
  mailx-server:single-owner
```

If you start the container as a non-root user via `docker run --user <uid>:<gid>`, the entrypoint skips ownership changes and executes the server directly. Give that user read/write access to the data directory and read access to any external key.

## Environment variables

Recreate the container after changing deployment settings. Server options such as `MAILX_BIND` support a matching `_FILE` variable. The first line of the file takes precedence, with leading and trailing whitespace removed. Choose a single master key source. The entrypoint reads `PUID` and `PGID`. Compose reads `MAILX_IMAGE`.

| Variable | Purpose and default |
| --- | --- |
| `PUID`, `PGID` | Service UID and GID (default `10001`). Use a matching owner for existing bind mounts. |
| `MAILX_BIND`, `MAILX_BODY_BIND` | The main listener defaults to `0.0.0.0:8080`. Setting either `MAILX_BODY_BIND` or `MAILX_BODY_ORIGIN` starts a separate body listener, by default on `0.0.0.0:8081`. |
| `MAILX_BODY_ORIGIN` | The URL the browser uses to reach the separate body origin. Setting just the body listener defaults to `http://127.0.0.1:<body-port>`. Specify a reachable origin for access from another device. |
| `MAILX_DATA_DIR`, `MAILX_STATIC_DIR` | Persistent data and built frontend. The image uses `/data` and `/app/static`. A blank data directory value or first line in its file prevents startup. |
| `MAILX_MASTER_KEY_FILE` or `MAILX_MASTER_KEY` | Optional 32-byte key in hex, Base64, or Base64url. When both are absent, a key is auto-generated and saved to `/data/auth/master.key`. Mount a read-only secret outside `/data` if you want the key stored separately from data. |

Start the server with `mailx-server` or `mailx-server serve`. The `serve` command takes no extra arguments. The data directory comes from the first line of `MAILX_DATA_DIR_FILE`, then `MAILX_DATA_DIR`, and defaults to `data` in the current directory outside Docker. An explicit `--data-dir` takes precedence for `init-owner`, `reset-owner` and `recover-access`. The last two require a directory argument or environment setting. Avoid symbolic links and unresolved `..` components.

Both the data directory and the file named by `MAILX_DATA_DIR_FILE` can contain internal spaces. If the literal path with leading or trailing whitespace exists, MailX stops with an error to avoid selecting the wrong instance. It trims the whitespace only when the literal path does not exist.

### External master key and branding

Choose the key source before starting with an empty volume. For an external key, put just the key in a file readable by the service user. Enable the read-only mount under `volumes` and `MAILX_MASTER_KEY_FILE` under `environment` in the Compose example. Supply the same key for every rebuild and restore. If the key is missing, the pairing fails or the data layout is invalid, check the mounts and backup.

Set `MAILX_BRAND_NAME`, `MAILX_APP_TITLE` and `MAILX_APP_DESCRIPTION` for custom text. Merge this example into the `mailx` service in Compose, keeping the existing data mount.

```yaml
volumes:
  - ./mailx-data:/data
  - ./brand:/brand:ro
environment:
  MAILX_CUSTOM_STATIC_DIR: /brand
  MAILX_CUSTOM_ICON_URL: /custom/icon.png
```

Save the icon as `brand/icon.png`. The main site serves only explicitly configured images. Use `MAILX_CUSTOM_ICON_DARK_URL`, `MAILX_CUSTOM_APPLE_TOUCH_ICON_URL` and `MAILX_CUSTOM_OG_IMAGE_URL` for a dark icon, Apple touch icon and link preview. Each path starts with `/custom/` and each image can be up to 16 MiB.

## Manage the server in your browser

### Link an OIDC identity

1. Sign in with your local password. Confirm an HTTPS primary origin under **Settings → Server → Access and reverse proxies**. Loopback addresses also support HTTP. For a private identity provider, allow the required hosts under **Network permissions** first.
2. On the primary site, open **Settings → Server → OIDC sign-in**. Copy the callback URL and register it as a redirect URI with your provider. The application must support the authorization code flow with PKCE S256. A typical callback URL is `https://mail.example.com/api/v1/auth/oidc/callback`.
3. Enter the issuer, client ID, display name and scopes (default `openid profile email`). Enter the client secret for a confidential client or leave it blank for a public client. Verify your local password and second factor if enabled, then sign in with your provider.
4. Return to the same browser within five minutes. Check the issuer and subject before confirming. On your next visit to the primary site, use your local password or the provider button. Only the linked subject can sign in through that provider, even if another identity has the same email address.

Sign in with your local password to change or unlink the identity. The current link stays active until you confirm the replacement. Changing or unlinking the identity signs out its OIDC sessions. You can always use your local password if the provider is unavailable.

### Enable remote MCP

1. Confirm the primary origin under **Settings → Server → Access and reverse proxies**. On the primary site, open **Settings → Server → Remote MCP**. Remote access starts off. Choose a mode and select **Save remote MCP** to apply it immediately.
2. With **Built-in OAuth**, register clients manually in MCP settings. For dynamic client registration (DCR), enable it and enter each allowed callback hostname or IP address on its own line. Use HTTPS for callbacks. Loopback addresses also support HTTP. List each subdomain explicitly.
3. For **External OIDC**, link your identity first. Ask your provider to issue `at+jwt` access tokens with the primary site's `/mcp` URL as the audience and `mcp:tools` in the scope. For opaque tokens, enable **Token introspection** and enter a separate client ID and secret. The provider must advertise an introspection endpoint and return an active Bearer token status, the linked issuer and subject, audience, expiry and scope.
4. Open **Settings → MCP**, review the permissions and turn on **Allow MCP tools**. Moving messages to Trash requires separate permission. Both modes support personal access tokens (PATs). Copy a new token when it appears and store it securely. You can revoke it from the list at any time.

Leaving built-in mode invalidates its OAuth grants. Removing a callback host or disabling DCR requires affected dynamic clients to register again. Changing the primary site or confirming or unlinking an OIDC identity turns off external mode. Reauthorize clients and establish new sessions when you enable it again.

If your client reports `coreNotReady`, wait for the workbench to start, then reconnect. If you still cannot connect, sign in on the web to check the startup status. If startup failed, retry from the error page. You can keep using your existing token as long as it is valid.

### Outbound network access

Open **Settings → Server → Outbound network access** and enter one exact hostname or IP per line for private mail, identity or AI services. Broad private access and custom proxies default to off. For a private SOCKS5 or HTTP CONNECT proxy, allow its host, enable custom proxies and select the proxy for the relevant account or service. Saved changes apply to new connections. Existing connections use the new policy on reconnect. Remote message images retain their public-address checks.

### Update notice

About 5 seconds after startup, the server checks whether a newer release than the running server version exists, then checks hourly while running. The check runs in the server process and only reads MailX's release manifest (GitHub first, falling back to the CNB mirror). It never uses account credentials or account proxies, the browser never contacts those addresses directly, and failures stay silent until the next round. When a newer version is found, the update icon in the Web title bar shows a notice; click it to read the release notes and open the GitHub release page in a new tab. Users can also check manually in **Settings → About**.

Open **Settings → Server** to see the running version, startup status, body origin and whether the instance uses an external master key. Version checks are on by default. Turning them off cancels any check in progress and stops scheduled and manual checks immediately. The choice survives a restart. If another browser saves first, reload the settings before editing again. You can also open Server settings from the startup error page. To install a release, update the container image or server binary.

### Network compatibility

A local TUN proxy such as Clash/Mihomo or sing-box resolves IMAP, SMTP and remote-image hosts into its own fake-IP ranges (`198.18.0.0/15`, `2001:2::/48`). MailX accepts those addresses only when the target is given as a hostname: TLS still verifies the certificate for that name, so the mapping cannot redirect the connection to an unverified peer. A target written as a literal fake-IP address is still rejected, and link-local and cloud metadata addresses stay blocked.

Where the proxy offers a SOCKS5 or HTTP CONNECT endpoint, configure it on the account or service instead and let the proxy resolve the name, rather than relying on the fake-IP range.

## Reverse proxy and optional dual-origin hardening

### Single-origin reverse proxy (recommended for most setups)

Forward HTTPS requests to `127.0.0.1:8080`. Preserve the browser's `Host` including any non-default port. Overwrite `X-Forwarded-Proto` and `X-Forwarded-For` with the actual protocol and client address. Disable buffering for live events, preserve MailX's isolation headers and exclude `/body/` URLs with temporary tokens from logs. Web imports accept up to 100 files and a total request size of 64 MiB. Leave room for multipart fields and allow the entire request through your proxy.

1. Under **Settings → Server → Access and reverse proxies**, configure trusted proxies. MailX trusts loopback by default. With container networking, enter the proxy IP as seen by the server or the smallest necessary CIDR. If the proxy appears as `::ffff:172.18.0.1`, you can enter it as shown. MailX saves it as `172.18.0.1`.
2. Automatic same-origin access is the default. To pin an address, enter a primary origin such as `https://mail.example.com` with just the scheme, hostname and optional port. To keep LAN access, list each additional origin on its own line.
3. Save, open the confirmation link in a new tab and sign in with your local password and any enabled second factor. Confirm within five minutes or cancel on the original page. A timeout or server restart restores the last confirmed settings.

Changing the primary origin ends pending OIDC sign-ins and revokes OAuth grants for the old resource. Update the provider's callback URL, verify sign-in again and reauthorize clients.

#### Caddy

```text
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

### Dual-origin hardening (optional)

To isolate message bodies on a separate domain, set `MAILX_BODY_ORIGIN=https://mail-body.example.net` and publish port `8081` to your reverse proxy. After startup, confirm `https://mail.example.com` as the primary origin in the browser. The primary and additional origins must differ from the body origin. Route the dedicated body hostname only to the body listener. Add the proxy address to the trusted proxies in Server settings and configure the proxy to overwrite `X-Forwarded-Proto`.

```text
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

### Upgrade an existing single-owner instance

Stop the server and back up the entire instance and matching key. If the primary site, an additional origin or the body origin uses port `0`, change it to a real port on the previous version and confirm access before upgrading. The new version cannot open settings that contain port `0` in a saved primary or additional origin, even with `recover-access`. If the data directory or the file named by `MAILX_DATA_DIR_FILE` has leading or trailing whitespace in its name, rename it while the server is stopped and update the mounts and environment variables.

Use an ASCII owner email address. The part before `@` cannot start or end with a dot or contain consecutive dots. Each domain label can contain letters, digits and hyphens, with no leading or trailing hyphen. If the old address fails these rules or the old password included significant leading or trailing whitespace, update the credentials before upgrading. If you cannot sign in, use `reset-owner` as described below with a valid email address. This revokes all Web sessions and resets two-factor authentication.

### Recover owner access

Use a trusted terminal and the registered instance. For a running Compose service, replace the example address with the email you want to use for sign-in. If you started MailX with Docker directly, replace `docker compose -f compose.example.yaml exec mailx` with `docker exec mailx`.

```sh
docker compose -f compose.example.yaml exec mailx /app/entrypoint.sh reset-owner --email owner@example.com
```

The command uses the mounted data and matching key, revokes all Web sessions, resets the local password and enables two-factor authentication. Save the temporary password and recovery codes shown once. Add the new key to your authenticator. Sign in and replace the temporary password in **Settings → Account & Security → Change local password**.

The reset suspends the OIDC binding and cancels pending OIDC sign-ins and binding requests. If remote MCP uses external OIDC, the reset also disables remote MCP and clears its token introspection credentials. Verify the binding again under **Settings → Server**, then reconfigure and enable remote MCP as needed. Personal access tokens and built-in OAuth grants are retained. Review them and revoke any access you no longer need.

If damaged owner credentials prevent startup, stop the service and run `docker compose -f compose.example.yaml run --rm --no-deps mailx reset-owner --email owner@example.com` with the same configuration, mounts and image. Restart the service after recovery. If the mailbox migration history is damaged, restore a complete matching backup first.

### Recover the workbench address

If a confirmed domain expires or a proxy change blocks access, stop the service on the deployment host and back up the entire instance. The example uses loopback port 8080 on the browser device. For a remote server, forward a local port to MailX over SSH and substitute that local port below. Use the original Compose project, image and master key.

```sh
docker compose -f compose.example.yaml stop mailx
docker compose -f compose.example.yaml run --rm --no-deps mailx recover-access --origin http://127.0.0.1:8080
docker compose -f compose.example.yaml start mailx
```

The command accepts an HTTP loopback address, clears additional origins and trusted proxies, suspends OIDC sign-in, disables remote MCP and revokes built-in OAuth authorization codes and tokens. Restrict access to the port during recovery. Open the specified address, sign in locally and set your new primary site in **Settings → Server**. For an HTTPS reverse proxy, configure it to overwrite `X-Forwarded-Proto` and save its direct peer address as a trusted proxy together with the new primary site. Sign in at the new address and confirm the change. Verify OIDC again, enable remote MCP and reauthorize clients as needed.

### Back up and restore the entire instance

Stop MailX before copying the entire `/data` volume. Preserve `auth/instance.lock`, `auth/instance.sqlite3`, `auth/master.key` for an automatically generated key, `mail/mailx-<uuid>.sqlite3`, `mail/vault.enc`, settings and attachments together. Here `<uuid>` is the instance ID. Keep the original filenames of the database and its journals. Restore the complete volume from a single backup. Back up any external master key separately. The service checks the layout and key pairing before opening the instance.

With the default Compose directory, run the following commands in your deployment directory. Choose a fresh filename for each backup and check that you can read the archive before storing it securely.

```sh
docker compose -f compose.example.yaml stop mailx
umask 077
sudo tar -czf - mailx-data > mailx-data-backup.tar.gz
docker compose -f compose.example.yaml start mailx
```

For a named Docker volume, stop the service with `docker stop mailx`, use a volume backup tool to archive all of `mailx-data` and restart with `docker start mailx`.

For a same-version restore, stop the destination instance and extract the archive into a new empty directory. Check that the mount exposes `/data/auth` and `/data/mail` directly. Restore ownership for the configured UID and GID. Supply the matching external key if used. Start the service and verify sign-in, a known message and attachment, and the mailbox connection.

To share mailbox settings, signatures and rules between MailX Desktop and a self-hosted instance, connect to the same encrypted vault under **Settings → Sync & Backup** or use an offline `.mailxbak` file. Older volumes use an incompatible layout. See the [migration guide](/en/docs/self-hosting-migration/).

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
