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

## Receive new mail alerts with the page closed

Open **Settings → Server → External notifications**, add a target and choose the mailboxes. Wait for POP3 mailboxes to finish their first sync. Titles and bodies accept fixed text and the `{{count}}` placeholder. The preview uses two sample messages.

- **Webhook** — Enter the JSON POST URL and an optional Bearer token.
- **Feishu and WeCom** — Add a custom bot to the group and copy its full URL. For Feishu, supply the signing key if enabled and check keywords, IP restrictions and the instance clock. Everyone in the group can read tests and alerts.
- **Telegram** — Message the bot or add it to the group, then enter its token and the numeric chat ID. Keep the minus sign for group IDs.
- **Bark** — Allow notifications in Bark on your iPhone. Choose a public or self-hosted server and enter its base URL and the device key separately in MailX. Send a test to check the phone.
- **ntfy** — Allow notifications in the Android or iOS app and subscribe to a protected topic with read access. In MailX enter the service root URL, the same topic and a publishing token if required. Others may read or publish to anonymous topics. Check a test alert on the phone. One MailX target covers all subscribers to a topic. Disable publishing in MailX. Unsubscribe, revoke access or manage cached history in ntfy. Phones must be able to reach a self-hosted service. The official iOS app also requires upstream wake-ups for immediate alerts.

Use a Bark gateway at the server root without additional HTTP Basic authentication. MailX checks each Bark notification against 4096 bytes including system fields, and each ntfy request against 8192 bytes including the topic. Escaping and the test prefix also count. If an upgrade pauses a target because the template is too long, edit the target, shorten and save the template, then confirm and enable it again. You can keep the existing credentials if the destination stays the same.

Save the target, choose **Send test** to check the receiver, then enable the target separately. Confirm these actions with your local password and second factor if enabled. The receiver controls what happens after it accepts a request. Automatic delivery follows your notification scope and mute settings, even after you close the page or sign out. Disable a target to stop new deliveries. Requests in progress may still finish. If a target is paused, review your mailboxes, preferences and destination before confirming it again and enabling it.

Prefer HTTPS. HTTP destinations require explicit consent to send data in clear text. Allow private hosts in the server network settings before connecting to them. See the [privacy guide](privacy.md).

### Background push

1. Sign in over trusted HTTPS. Browsers that support Web Push in a regular tab can subscribe there. On iOS or iPadOS 16.4 or later, choose **Add to Home Screen** from the Share menu. Expand the actions if needed. If **Open as Web App** is available, keep it on. Launch from the icon and sign in if prompted. Installation and notification permission are separate steps.
2. Open **Settings → Notifications → Background push**. Select **Set up push** and choose at least one mailbox. If notifications are already allowed, select **Continue registration**. For first-time setup, select **Allow and continue**, then choose **Allow** in any browser and system notification prompts. If a prompt is missing or notifications are blocked, allow notifications in the browser’s site settings and check the browser’s system notification settings. If you launched from the Home Screen or Dock, look for the app in system notification settings. If MailX is still waiting when you return, select **Refresh**, then **Continue registration**. If permission still shows as blocked after refreshing, close and reopen the web app. You can also select **Cancel** to leave setup.
3. Review the selected mailboxes and confirm registration with your local password and two-step code if enabled. Newly registered mailboxes show counts only.
4. Select **Test push**, enter your local password again and use a fresh code if two-step verification is enabled. Select **Send test push**. Once the device displays the MailX sample, select **I saw the test notification**. If only the push service confirms receipt, select **I didn’t see it**. Check your notification center, browser permissions, Do Not Disturb and network connection. Wait at least 5 seconds between tests for the same subscription.

The server includes the workspace’s main HTTPS address in the signature of each push request so the push service can contact the operator about problems. Apple’s service also checks this field. Set an HTTPS main address in **Settings → Server** first. Without one, MailX uses the HTTPS address where that browser registered. If the push service rejects the signature, check the main address, turn push off and register again.

Push on iPhone and iPad has only been tested against a simulation of Apple’s published requirements, not on a real device. After registering, use **Test push** to check that the device receives it.

Push can continue after you close the tab until the earlier of session and subscription expiry, shown under **Valid until**. Quitting the browser or using power saving can delay delivery. Register again after signing out, expiry, a password change or a change to two-step verification. Open **Manage** to select **Manage mailboxes**, **Refresh** or **Disable push**. To remove a different subscription, expand a device under **Other devices** and select **Revoke subscription** from its options menu. Messages already accepted by the push service may still arrive.

#### Choose how verification codes appear

Turn on **Show notification contents** and find **Verification codes**. Use **All mailboxes** to switch every registered mailbox at once. Select the mode beside a provider to change the entire group. Expand the provider to change the mode beside a single mailbox. A group choice replaces individual choices. **Mixed** means the group has different settings. Mailboxes added later start with recognition off.

- **Off** shows counts only and keeps existing permission for quick switching. Choose **Revoke permission** in the options menu for **All mailboxes** or in a provider or mailbox mode menu to clear it.
- **Alert only** flags mail with a recognized verification code.
- **Show code** can display a code for a single message. Summaries can only flag verification mail. Enable this only on trusted devices. Lock screens, watches and notification history may show the code.

Confirm once for the group when increasing permission. Expand a device under **Other devices** and select **Revoke code display** for all mailboxes, a provider or one mailbox, even if the receiving device has temporarily hidden codes. Existing alerts stay on and disabled mailboxes stay off. Select **Turn off and revoke** to stop recognition as well. To show codes again, verify your identity on the receiving device. Turning off **Show notification contents** revokes verification permissions on every device.

Where supported, select **Open and copy** to bring MailX to the foreground. If the alert arrives before the push service confirms delivery, MailX waits up to 12 seconds. Select **Retry copy** if confirmation is still pending. You may need to select **Copy code** after switching windows or when the browser requires a click. Without an action button, open the message from the alert and copy there. The action lasts up to five minutes and requires connectivity, a valid session and an eligible message. Successful copies use your mail settings for marking as read and moving to Trash. You can undo the move from the prompt.

### Check delivery

1. Send a test and check the intended device or chat. For a webhook, verify that the receiver gets JSON with `event` set to `test` and `count` set to 2, then returns HTTP 2xx. The title starts with `[Test]`.
2. Enable the target and close the workspace tab. When an unread message that matches your notification settings arrives in a selected inbox, check the count and destination. Automatic webhooks use `newMail`. Use `deliveryId` to deduplicate retries.
3. If a notification is missing, check the target status, mute rules and browser subscription expiry. Check lock-screen and power-saving behavior separately on your phone. If a test result is unknown, check the receiver before sending another test.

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
