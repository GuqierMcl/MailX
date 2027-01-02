---
title: Connect other AI tools
description: Let other AI tools on your computer (such as Claude Code, Cursor or Codex) read and handle your mail locally.
---

In addition to the built-in assistant, MailX can expose a local connection (MCP) so other AI tools on your computer — such as Claude Code, Codex, Cursor, OpenCode, Hermes, Trae, Kimi Code, ZCode or Antigravity — can search your mail, organize messages, prepare drafts or send email.

This feature is **off by default**.

:::caution[Read before turning this on]
Once the master switch is on, connected local AI tools can:
- read mail and conversations across all your accounts, mark read, star, archive locally (including batch-archiving by Inbox category) or set aside locally, adjust message categories and create or update Inbox categories, snooze Inbox mail, set watch-for-reply reminders on your own sent mail, list or dismiss reminders, list mail calendar events/tasks and update their MailX local status (never writing to external calendars), create folders in your mail accounts, move messages between ordinary folders, copy backups into Local Folders (keeping originals intact), and list, preview, create, update, delete, or run incoming mail rules;
- create and edit drafts, create or update reusable email templates, attach local files and export received attachments to your computer;
- **send mail directly, without asking you to confirm each message**.

They **cannot delete mail by default (nor create or run incoming rules that move mail to Trash), read only plain text and extracted safe links by default (not the original HTML layout), and can never delete or empty any folder**; if you want an external tool to clear unwanted messages or inspect sanitized HTML layout (for example, complex billing tables), you can separately confirm and turn on **Allow external agents to move mail to Trash** or **Allow external agents to read email HTML bodies** after enabling MCP (a reminder stays visible while on). Even when enabled, tools can only move messages outside Trash into each account’s Trash folder and **can never empty Trash or delete mail permanently**, and any HTML returned has scripts and remote tracking image URLs stripped first. Keep in mind that external tools may pass the mail they read to their own AI provider, so only connect tools you trust.
:::

## How to turn it on and connect

1. Open **Settings → MCP**, turn on the switch and review the authorization prompt.
2. Under **Connect an agent**, pick your tool:
   - **Claude Code, Codex, OpenCode, Hermes, Kimi Code, ZCode, Antigravity**: MailX adds itself to your personal configuration while keeping your existing settings. For ZCode, send `/reload` in an open task.
   - **Cursor, Trae**: opens the tool's official import flow so you can confirm inside that app.
   - **Other MCP-compatible tools**: expand manual configuration and copy the command or snippet into your tool.
3. Reload the tool if needed, then click **Check MailX connection** to confirm setup.

## Good to know

- **Keep MailX running**: external tools stay connected even when you close the main window and leave MailX in the background. Quitting MailX completely or turning MCP off disconnects them right away.
- **Connection indicator**: while enabled, an MCP icon appears in the top-right title bar, with a green dot whenever a tool is connected.
- **Turn off anytime**: toggle MCP off under **Settings → MCP** to stop access immediately. Any message already queued in the Outbox must be canceled there.
- **Control account scope and connections**: under **Settings → MCP**, uncheck any account you want hidden from external tools (newly added accounts are accessible by default). On desktop you can also adjust the concurrent connection limit (default 32; idle tools release their slot after 3 minutes and reconnect transparently on the next request) and inspect privacy-safe in-memory recent tool activity (no mail content or arguments stored).
- **Exported attachments**: files exported by an external tool stay on your computer until you remove them.
