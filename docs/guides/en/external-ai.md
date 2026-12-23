---
title: Connect other AI tools
description: Let other AI tools on your computer (such as Claude Code, Cursor or Codex) read and handle your mail locally.
---

In addition to the built-in assistant, MailX can expose a local connection (MCP) so other AI tools on your computer — such as Claude Code, Codex, Cursor, OpenCode, Hermes, Trae, Kimi Code or ZCode — can search your mail, organize messages, prepare drafts or send email.

This feature is **off by default**.

:::caution[Read before turning this on]
Once the master switch is on, connected local AI tools can:
- read mail and conversations across all your accounts, mark read, star, archive locally, create folders in your mail accounts, or move messages between ordinary server folders;
- create and edit drafts, attach local files and export received attachments to your computer;
- **send mail directly, without asking you to confirm each message**.

They **cannot delete mail by default, and can never delete or empty any folder**; if you want an external tool to clear unwanted messages, you can separately confirm and turn on **Allow external agents to move mail to Trash** after enabling MCP (a reminder stays visible while on). Even when enabled, tools can only move messages outside Trash into each account’s Trash folder and **can never empty Trash or delete mail permanently**. Keep in mind that external tools may pass the mail they read to their own AI provider, so only connect tools you trust.
:::

## How to turn it on and connect

1. Open **Settings → MCP**, turn on the switch and review the authorization prompt.
2. Under **Connect an agent**, pick your tool:
   - **Claude Code, Codex, OpenCode, Hermes, Kimi Code, ZCode**: MailX adds itself to your personal configuration while keeping your existing settings. For ZCode, send `/reload` in an open task.
   - **Cursor, Trae**: opens the tool's official import flow so you can confirm inside that app.
   - **Other MCP-compatible tools**: expand manual configuration and copy the command or snippet into your tool.
3. Reload the tool if needed, then click **Check MailX connection** to confirm setup.

## Good to know

- **Keep MailX running**: external tools stay connected even when you close the main window and leave MailX in the background. Quitting MailX completely or turning MCP off disconnects them right away.
- **Connection indicator**: while enabled, an MCP icon appears in the top-right title bar, with a green dot whenever a tool is connected.
- **Turn off anytime**: toggle MCP off under **Settings → MCP** to stop access immediately. Any message already queued in the Outbox must be canceled there.
- **Exported attachments**: files exported by an external tool stay on your computer until you remove them.

## Assistant previews without mailbox access

To generate a summary or a reply from text supplied by an app, leave the mail server off. Configure and approve your assistant model in MailX first. In **Settings → MCP → Assistant text preview**, enable **Allow previews for this session**, confirm, then choose **Copy assistant-only configuration**. Use that configuration in your client. The title bar indicator and automatic setup described above apply to the mail server. Settings shows the preview status and the names reported by connected clients. If preview is offline, check the preview switch. Leave the mail server off if you only need previews.

The separate desktop **Assistant text preview** switch lets apps running as your OS user send supplied text to your approved assistant model. Repeated calls may incur charges. The preview endpoint cannot read mail, save drafts or send. It remains active in the background until switched off or MailX quits. Turn off both switches to stop both services. Requests already submitted to the provider cannot be recalled.
