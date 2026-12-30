---
title: Using the AI assistant
description: Connect an AI provider or local model to ask about your mail, summarize long messages and help you write.
---

AI in MailX is completely optional. If you don't add a provider, AI stays off and everything else works as usual. Before MailX sends any mail content to an AI provider for the first time, it asks for your consent, which you can revoke anytime in Settings.

## Step 1: Connect an AI provider

You can connect AI during the last step of the welcome guide, or anytime later from **Settings → Integrations → AI**, the **Connect AI** strip at the bottom of **Now**, or by pressing `Cmd/Ctrl + J`:

1. Pick a popular cloud provider, choose a local **Ollama / LM Studio / Magpie** service, or search the catalog and **Custom** endpoints.
2. For preset cloud providers, just paste your API key (local services need no key) and click **Connect**; expand the customization or advanced section if you need to change the name, base URL, protocol, or add custom HTTP headers.
3. Pick your **Default model**. In the welcome guide or quick setup dialog you can review the disclosure and optionally enable AI translation in one step, or save first and approve consent when you first use AI. In Settings you can also click **Test** to send one short test message (no mail content is sent).

In the provider list, click **Fetch models** (the refresh icon) anytime to fetch and cache the latest API models. Click **Models** to open the provider's model manager — or click the **Parameters** button right next to any selected model under **Models & reasoning** — to add custom models or customize display names, context windows, max output tokens, Temperature, Top P, tool calling, and reasoning support (including for manually typed model IDs), and test individual models inline. The model picker opens immediately from cached and preset models without blocking on unresponsive APIs.

Under **Models & reasoning**, configure separate models and reasoning levels for **Assistant chat**, **Summaries & writing** (email summaries, Now overview, action items, and writing help), and **Translation**. When a model supports turning reasoning off, summaries/writing and translation request **Off** by default while chat follows the provider default. For custom models whose reasoning capabilities aren't advertised automatically, declare them under the provider's **Models** tab. Your provider can adjust the requested level.

:::tip[Want to keep your mail completely on your own computer?]
Connect a local model service such as **Ollama** or **LM Studio**. No key is required, and your mail never leaves your machine.
:::

## Ask about your mail

With the assistant turned on, you can chat with it to find, organize or draft replies:

- **Where to open it**: type directly in the box at the bottom of **Now**, or click the assistant button at the bottom right of any mail page (`Cmd/Ctrl + J`) to open the side panel.
- **Dynamic suggested questions & `@` mentions**: on **Now** or when hovering the bottom-right assistant button, MailX locally suggests questions tailored to your awaiting replies, upcoming events, unread mail, attachments, or current selection (nothing is sent until you click). Type `@` in the chat box to search and reference local contacts, cached emails, folders, drafts, tags, or saved incoming rules inline (accounts excluded from AI are never suggested).
- **On-demand daily briefing**: click **Expand daily briefing** under the summary line on **Now** to generate a 3–5 bullet briefing with clickable email references on demand (never runs until you click).
- **What you can ask**: try "Which emails need a reply today?", "Check this week's calendar events and tasks from mail", "Snooze this email until next Monday at 9 AM", "Remind me if there is no reply to my sent quote in 3 days", "Move these project emails into their folder or copy a backup to Local Folders", or "Draft a polite decline to Alex". You can also choose **Ask AI to create a rule for similar mail** from an email's right-click menu or the reader's `···` menu—or describe a rule in one sentence at the top of the incoming mail rule editor—to draft, dry-run, and manage incoming rules. Moving mail (within a 60-second undo window), snooze, reply-watch, reminder dismissal, and local event/task status updates performed in chat support one-click Undo (status updates stay local to MailX and never write to external system calendars). Emails, folders, drafts, contacts, and rules the assistant mentions appear as cards you can click to jump right to them.
- **Edit and retry**: hover over any chat message to copy it, edit your own message in place, regenerate the last reply, or continue a reply that was stopped.
- **History**: chats stay on your computer. Click the clock icon to revisit or continue past conversations, or turn off saving and clear history in Settings. When a chat grows long or searches many emails, the assistant automatically condenses earlier context so you can keep going smoothly.

:::note[Safety boundaries]
- Under **Settings → Integrations → AI → Assistant**, choose which mailboxes the assistant is allowed to read, and add custom instructions (such as how to address you) under **Chat & permissions**.
- The assistant **cannot delete mail directly**. Whenever it wants to send an email, create a folder, copy mail to Local Folders, or create, update, delete, or run an incoming mail rule, it shows a confirmation card first (rule cards include a live dry-run preview of your Inbox, risk notices, and an optional unchecked checkbox to apply the rule to matching Inbox mail immediately). Nothing takes effect until you confirm.
:::

## Summarize an email

Open an email and click **AI summary** (the sparkle icon) in the reading toolbar:

1. Pick a style (**Brief**, **Detailed** or **Key points**, which highlights any to-dos) and a language.
2. Click **Summarize**. The summary appears above the message, where you can copy it, regenerate it, collapse it to one line, or click **Ask more** to continue in the assistant panel.
3. Summaries are saved locally, so reopening the email shows the summary right away without sending it again.

If you want emails from specific senders — or all longer emails — to summarize automatically when opened, turn that on in the summary panel or under **Settings → Integrations → AI → Email summaries** (off by default).

## Write and polish with AI

In the compose window, click **AI writing** (the sparkle icon) in the toolbar or press `Cmd/Ctrl + J` in the body:

- **Draft**: type a few notes and let AI turn them into a full email (replies match the language of the message you're answering by default).
- **Rewrite**: select text (or leave nothing selected to use everything you wrote) and choose **Polish**, **More formal**, **Friendlier**, **More concise**, **Expand**, **Translate into…** or your own request.
- **Proofread**: highlights removed and added words clearly so you can check every change.

Results appear in a preview card right below your text and never alter your draft on their own. Click **Accept** when you're happy (one Undo restores your earlier text), or choose **Insert below**, **Try again** or **Discard**. Quoted original messages and pictures are never sent or modified.

<details>
<summary><strong>Use a proxy just for AI</strong></summary>

AI connects directly by default and does not use your mailbox proxies. Open **Advanced** at the bottom of **Settings → Integrations → AI** to configure an AI-only proxy, then enable it per provider. If the proxy fails, requests stop with an error and never quietly connect directly.

</details>
