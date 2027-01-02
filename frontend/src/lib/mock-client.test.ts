import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { emailQuery } from '@/features/mail/format'
import { MailxClientError } from './mailx-client'
import { createMockClient, type Seed } from './mock-client'
import { SHOWCASE_DATASET } from './mock-showcase'
import type { AssistantEvent, ConnectionInput } from '@/generated/accounts'

// Browser-preview mock client contract smoke suite.
// Production behavior is covered by Rust core/host-rpc/server tests and UI tests;
// this file verifies the preview mock's essential state transitions and guards.

describe('mock account preferences, removal and verification', () => {
  beforeEach(() => localStorage.clear())
  afterEach(() => localStorage.clear())

  it('does not advertise the server backup service in the browser preview', () => {
    expect(createMockClient().backups).toBeUndefined()
  })

  it('merges layout saves, validates account order and resolves default sender', async () => {
    const main = createMockClient()
    const otherWindow = createMockClient()
    const accounts = await main.listAccounts()
    const ids = accounts.map((account) => account.id)
    await main.updateSettings({ layout: { navWidth: 310, listWidth: 550, readerCollapsed: true } })
    await otherWindow.updateSettings({ layout: { readingMode: 'single', accountOrder: [ids[1].toUpperCase(), ` ${ids[0]} `, ids[1]] } })
    const snapshot = await main.updateSettings({ layout: { listWidth: 600 } })
    expect(snapshot.settings.layout).toMatchObject({ navWidth: 310, listWidth: 600, readerCollapsed: true, readingMode: 'single', accountOrder: [ids[1], ids[0]] })

    await expect(main.updateSettings({ layout: { navWidth: 330, accountOrder: ['not-a-uuid'] } })).rejects.toMatchObject({
      failure: { code: 'validation', field: 'layout.accountOrder' },
    })

    const content = { to: [], cc: [], bcc: [], subject: '', bodyHtml: '' }
    const draft = await main.createDraft({ ...content, accountId: null, clientMutationId: 'display-order-fallback' })
    expect(draft.accountId).toBe(ids[0])
    await main.updateSettings({ compose: { defaultAccountId: ids[1], undoSendSeconds: 0, openMode: 'window' }, layout: { accountOrder: ids } })
    expect((await main.createDraft({ ...content, accountId: null, clientMutationId: 'display-order-default' })).accountId).toBe(ids[1])
  })

  it('verifies unsaved connections transiently and requires explicit secrets', async () => {
    const client = createMockClient()
    const accounts = await client.listAccounts()
    const input: ConnectionInput = {
      emailAddress: 'synthetic@yeah.net',
      providerId: 'neteaseYeah',
      imap: { host: 'imap.yeah.net', port: 993, tls: 'implicit', username: 'synthetic@yeah.net' },
      smtp: { host: 'smtp.yeah.net', port: 465, tls: 'implicit', username: 'synthetic@yeah.net' },
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'synthetic-authorization-code' } },
      route: { kind: 'direct' },
    }
    const report = await client.verifyDraftConnection(input)
    expect(report).toMatchObject({ imap: { status: 'verified' }, smtp: { status: 'verified' } })
    expect(await client.listAccounts()).toEqual(accounts)

    await expect(client.verifyDraftConnection({
      ...input,
      emailAddress: accounts[0].emailAddress,
      authentication: { kind: 'password', mode: 'shared', password: { action: 'keep' } },
    })).rejects.toMatchObject({ failure: { code: 'validation', field: 'sharedPassword' } })

    const controller = new AbortController()
    controller.abort()
    await expect(client.verifyDraftConnection(input, controller.signal)).rejects.toMatchObject({ name: 'AbortError' })
  })

  it('opens only fixed official provider help URLs and rejects invalid ids', async () => {
    const open = vi.spyOn(window, 'open').mockReturnValue(null)
    try {
      const client = createMockClient()
      await client.openProviderHelp('gmail')
      expect(open).toHaveBeenLastCalledWith('https://support.google.com/accounts/answer/185833', '_blank', 'noopener,noreferrer')
      await client.openProviderHelp('qq')
      expect(open).toHaveBeenLastCalledWith('https://help.mail.qq.com/detail/0/1087', '_blank', 'noopener,noreferrer')
      await client.openProviderHelp('linuxdo')
      expect(open).toHaveBeenLastCalledWith('https://webmail.linux.do/', '_blank', 'noopener,noreferrer')
      await client.openProviderHelp('189')
      expect(open).toHaveBeenLastCalledWith('https://help.189.cn/client/client.html', '_blank', 'noopener,noreferrer')
      for (const bad of ['https://example.com', 'constructor', 'gmail.com', 'linux.do', 'linuxdo/../', '189.cn', '189/../', '']) {
        await expect(client.openProviderHelp(bad)).rejects.toMatchObject({ failure: { code: 'validation', field: 'providerId' } })
      }
      expect(open).toHaveBeenCalledTimes(4)
    } finally {
      open.mockRestore()
    }
  })

  it('removes an account cleanly, replays receipt and blocks removal while sending', async () => {
    vi.useFakeTimers()
    try {
      const client = createMockClient({ sendStepMs: 50 })
      const content = { to: [{ name: null, address: 'test@example.com' }], cc: [], bcc: [], subject: 'local', bodyHtml: '<p>draft</p>' }
      const [account, other] = await client.listAccounts()
      const draft = await client.createDraft({ accountId: account.id, ...content, clientMutationId: 'draft' })
      await client.queueSend({ draftId: draft.id, expectedRevision: draft.revision, clientMutationId: 'queue' })
      await vi.advanceTimersByTimeAsync(50)
      await expect(client.removeAccount({ accountId: account.id, expectedRevision: account.revision })).rejects.toMatchObject({
        failure: { code: 'alreadySending' },
      })
      await vi.runAllTimersAsync()

      const otherDraft = await client.createDraft({ accountId: other.id, ...content, clientMutationId: 'other' })
      const request = { accountId: account.id, expectedRevision: account.revision }
      const receipt = await client.removeAccount(request)
      await expect(client.removeAccount(request)).resolves.toEqual(receipt)
      expect(await client.getDraft(otherDraft.id)).toMatchObject({ accountId: other.id })
      expect((await client.listEmails(emailQuery({}))).items.every((item) => item.accountId !== account.id)).toBe(true)
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('mock alias SMTP, drafts and outbox', () => {
  const to = [{ name: null, address: 'a@example.com' }]
  const content = { to, cc: [], bcc: [], subject: '你好', bodyHtml: '正文' }

  it('binds kept alias SMTP credentials to endpoint and validates sent folder', async () => {
    const client = createMockClient()
    const [{ id: accountId }, other] = await client.listAccounts()
    const folders = await client.listFolders(accountId)
    const archiveFolder = folders.find((f) => f.role === 'archive')!.id
    const address = 'alias@company.test'
    const list = await client.saveIdentity({ accountId, address, sentFolder: archiveFolder })
    const identityId = list.find((row) => row.address === address)!.id!
    const target = { accountId, identityId }
    const smtp = { host: 'Relay.Example.Test.', port: 465, tls: 'implicit' as const, username: '' }

    await expect(client.saveIdentitySmtp({ ...target, smtp, password: { action: 'keep' } })).rejects.toMatchObject({ failure: { field: 'password' } })
    const saved = await client.saveIdentitySmtp({ ...target, smtp, password: { action: 'replace', value: 'preview-secret' } })
    expect(JSON.stringify(saved)).not.toContain('preview-secret')
    await expect(client.verifyIdentitySmtp(target)).resolves.toMatchObject({ status: 'verified' })
    await client.saveIdentitySmtp({ ...target, smtp: { ...smtp, port: 587 }, password: { action: 'keep' } })
    await expect(client.verifyIdentitySmtp(target)).resolves.toMatchObject({ status: 'failed', code: 'credentialUntrusted' })
    await expect(client.removeIdentitySmtp({ ...target, accountId: other.id })).rejects.toMatchObject({ failure: { code: 'notFound' } })
  })

  it('walks drafts through revision conflict, undo cancel, sending lock and simulated outcomes', async () => {
    vi.useFakeTimers()
    try {
      const client = createMockClient({ sendStepMs: 10 })
      const draft = await client.createDraft({ accountId: null, ...content, clientMutationId: 'm1' })
      expect((await client.createDraft({ accountId: null, ...content, clientMutationId: 'm1' })).id).toBe(draft.id)
      const saved = await client.updateDraft({ id: draft.id, expectedRevision: 1, accountId: null, ...content, subject: '改' })
      expect(saved.revision).toBe(2)
      await expect(client.updateDraft({ id: draft.id, expectedRevision: 1, accountId: null, ...content })).rejects.toMatchObject({ failure: { code: 'conflict' } })

      await client.updateSettings({ compose: { defaultAccountId: '', undoSendSeconds: 5, openMode: 'window' } })
      const cancelItem = await client.queueSend({ draftId: draft.id, expectedRevision: 2, clientMutationId: 'q-cancel' })
      expect((await client.cancelOutbox(cancelItem.id)).state).toBe('canceled')

      await client.updateSettings({ compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'window' } })
      const states: string[] = []
      client.onOutbox((change) => states.push(change.state))
      const sendItem = await client.queueSend({ draftId: draft.id, expectedRevision: 2, clientMutationId: 'q-send' })
      await expect(client.updateDraft({ id: draft.id, expectedRevision: 2, accountId: null, ...content })).rejects.toMatchObject({ failure: { code: 'draftLocked' } })
      await vi.runAllTimersAsync()
      expect(states).toEqual(['queued', 'sending', 'accepted'])
      expect((await client.getOutbox(sendItem.id)).state).toBe('accepted')

      const sendTo = async (address: string) => {
        const d = await client.createDraft({ accountId: null, ...content, to: [{ name: null, address }], clientMutationId: crypto.randomUUID() })
        return client.queueSend({ draftId: d.id, expectedRevision: 1, clientMutationId: crypto.randomUUID() })
      }
      const failed = await sendTo('fail@example.com')
      const retry = await sendTo('retry@example.com')
      await vi.advanceTimersByTimeAsync(30)
      expect(await client.getOutbox(failed.id)).toMatchObject({ state: 'failed', error: { reason: 'recipientsRejected' } })
      expect(await client.getOutbox(retry.id)).toMatchObject({ state: 'queued', attempts: 1, error: { reason: 'connect' } })
      await client.retryOutboxNow(retry.id)
      await vi.advanceTimersByTimeAsync(30)
      expect((await client.getOutbox(retry.id)).state).toBe('accepted')
    } finally {
      vi.useRealTimers()
    }
  })

  it('builds reply, forward and edit-as-new drafts from cached email', async () => {
    const client = createMockClient()
    const [account] = await client.listAccounts()
    const page = await client.listEmails({ ...emailQuery({ folderRole: 'inbox', limit: 1 }), accountIds: [account.id] })
    const reply = await client.createDraftFrom({ emailId: page.items[0].id, kind: 'reply', clientMutationId: 'r1' })
    expect(reply.subject.startsWith('回复：')).toBe(true)
    const forward = await client.createDraftFrom({ emailId: page.items[0].id, kind: 'forward', clientMutationId: 'r2' })
    expect(forward.to).toEqual([])
    const editAsNew = await client.createDraftFrom({ emailId: page.items[0].id, kind: 'new', clientMutationId: 'r3' })
    expect(editAsNew.kind).toBe('new')
    expect(editAsNew.inReplyTo).toBeNull()
  })
})

describe('mock mail list, flags, archive, batch selection and overview', () => {
  beforeEach(() => localStorage.clear())
  afterEach(() => localStorage.clear())

  it('paginates inbox with timestamp bounds and rejects invalid timestamps', async () => {
    const client = createMockClient()
    const query = emailQuery({ folderRole: 'inbox', unread: true, limit: 2 })
    const all = await client.listEmails({ ...query, limit: 200 })
    const ids: string[] = []
    let cursor: string | null = null
    do {
      const page = await client.listEmails({ ...query, cursor })
      ids.push(...page.items.map((item) => item.id))
      cursor = page.nextCursor
    } while (cursor)
    expect(ids).toEqual(all.items.map((item) => item.id))
    await expect(client.listEmails(emailQuery({ receivedAfter: 'not a timestamp' }))).rejects.toMatchObject({
      failure: { code: 'validation', field: 'receivedAfter' },
    })
  })

  it('updates folder unread counts, local archive undo and batch operations', async () => {
    const client = createMockClient()
    const [account] = await client.listAccounts()
    const inboxOf = async () => (await client.listFolders(account.id)).find((folder) => folder.role === 'inbox')!
    const before = await inboxOf()
    const [first, second] = (await client.listEmails(emailQuery({ folderRole: 'inbox', unread: true, accountIds: [account.id], limit: 50 }))).items

    expect(await client.setFlag(first.id, 'read', true)).toBe('queued')
    expect(await client.setFlag(first.id, 'read', true)).toBe('unchanged')
    expect((await inboxOf()).unreadCount).toBe(before.unreadCount - 1)
    await client.setFlag(first.id, 'read', false)

    const batch = await client.archiveEmails([first.id, 'missing'], true)
    expect(batch).toMatchObject({ processedCount: 1, skippedIds: ['missing'] })
    await client.undoArchive(batch.undoToken!)
    expect((await client.getEmail(first.id)).summary.archived).toBe(false)

    const flags = await client.setFlags([second.id, 'missing'], 'read', true)
    expect(flags.results).toEqual([
      { emailId: second.id, outcome: 'queued', code: null },
      { emailId: 'missing', outcome: 'failed', code: 'notFound' },
    ])
  })

  it('aggregates contacts, suggests external recipients and computes mail overview', async () => {
    const client = createMockClient()
    const inbox = emailQuery({ folderRole: 'inbox', limit: 200 })
    const plain = (await client.listEmails(inbox)).items
    const counts = new Map<string, number>()
    for (const item of plain) {
      const addr = item.from.address.toLowerCase()
      counts.set(addr, (counts.get(addr) ?? 0) + 1)
    }
    const [address, total] = [...counts].sort((a, b) => b[1] - a[1])[0]
    await client.setContactAggregation(address.toUpperCase(), true)
    const grouped = (await client.listEmails({ ...inbox, groupSenders: true })).items
    expect(grouped.find((item) => item.senderGroup)?.senderGroup).toMatchObject({ address, total })
    expect((await client.renameContactAggregation(address, '  VIP  ')).customName).toBe('VIP')
    await client.setContactAggregation(address, false)

    const accounts = await client.listAccounts()
    const own = new Set(accounts.map((a) => a.emailAddress.toLowerCase()))
    const suggestions = await client.suggestContacts(address.slice(0, 3))
    expect(suggestions.every((item) => !own.has(item.address))).toBe(true)

    const overview = await client.getMailOverview({ since: new Date(Date.now() - 6 * 3_600_000).toISOString() })
    expect(overview.newMail.total).toBeGreaterThan(0)
    expect(overview.verificationCodes.map((row) => row.code)).toEqual(['482913'])
  })

  it('subdivides only matching contact rules by exact subject and preserves selection and undo', async () => {
    const [account, otherAccount] = SHOWCASE_DATASET.accounts.map((a) => a.id)
    const address = 'notice@example.com'
    const make = (subject: string, hoursAgo: number, name = 'Alpha', accountId = account, read = false, from = address): Seed => ({
      account: accountId, from: { name, address: from }, subject, text: 'fixture', hoursAgo, read,
    })
    const fixtures = [
      make(' Report ', 1), make('Report', 2, 'Alpha', otherAccount, true),
      make('Report', 3, 'Beta'), make('Report', 4, 'Beta'),
      make('Report', 5, 'Other', account, false, 'other@example.com'),
      make('report', 6), make('Re: Report', 7), make('', 8), make('  ', 9),
      make('bad\nsubject', 10), make('bad\nsubject', 11),
    ]
    const original = SHOWCASE_DATASET.seeds.splice(0, SHOWCASE_DATASET.seeds.length, ...fixtures)
    let client: ReturnType<typeof createMockClient>
    try { client = createMockClient({ seed: 'showcase' }) } finally { SHOWCASE_DATASET.seeds.splice(0, SHOWCASE_DATASET.seeds.length, ...original) }
    const inbox = emailQuery({ folderRole: 'inbox', groupSenders: true, limit: 200 })
    await client.setContactAggregation(address, true, { senderName: 'Alpha', groupBySubject: true })
    await client.setContactAggregation(address, true, { senderName: 'Beta', groupBySubject: true })
    const grouped = (await client.listEmails(inbox)).items
    expect(grouped.map((item) => item.id)).toEqual(['mock-email-1', 'mock-email-3', 'mock-email-5', 'mock-email-6', 'mock-email-7', 'mock-email-8', 'mock-email-9', 'mock-email-10', 'mock-email-11'])
    expect(grouped[0].senderGroup).toMatchObject({ address, senderName: 'Alpha', subject: 'Report', total: 2, unread: 1 })
    expect(grouped[1].senderGroup).toMatchObject({ address, senderName: 'Beta', subject: 'Report', total: 2, unread: 2 })
    expect(grouped.slice(2).every((item) => !item.senderGroup)).toBe(true)
    const paged: string[] = []
    let cursor: string | null = null
    do {
      const page = await client.listEmails({ ...inbox, limit: 2, cursor })
      paged.push(...page.items.map((item) => item.id))
      cursor = page.nextCursor
    } while (cursor)
    expect(paged).toEqual(grouped.map((item) => item.id))
    expect((await client.selectEmails(inbox)).items.map((item) => item.id)).toEqual(grouped.slice(2).map((item) => item.id))
    expect((await client.selectEmails({ ...inbox, unread: true, selectUnreadOnly: true })).items.map((item) => item.id)).toEqual(grouped.slice(2).map((item) => item.id))
    // An actual unread view groups within its own filter: Alpha's one unread message is selectable.
    expect((await client.selectEmails({ ...inbox, unread: true })).items.map((item) => item.id)).toContain('mock-email-1')
    expect((await client.listEmails({ ...inbox, accountIds: [account] })).items.find((item) => item.id === 'mock-email-1')?.senderGroup).toBeNull()
    const expanded = emailQuery({ folderRole: 'inbox', fromAddress: address, fromSenderName: 'alpha', exactSubject: ' Report ', groupSenders: true })
    expect((await client.listEmails(expanded)).items.map((item) => item.id)).toEqual(['mock-email-1', 'mock-email-2'])
    expect((await client.selectEmails(expanded)).items).toHaveLength(2)
    expect((await client.listEmails({ ...inbox, text: 'fixture' })).items).toHaveLength(11)
    for (const exactSubject of ['', '  ', 'x\ny', 'x'.repeat(999)]) {
      await expect(client.listEmails({ ...expanded, exactSubject })).rejects.toMatchObject({ failure: { code: 'validation', field: 'exactSubject' } })
    }
    await expect(client.listEmails({ ...expanded, fromAddress: null })).rejects.toMatchObject({ failure: { code: 'validation' } })

    const previous = await client.setContactAggregation(address, false, { senderName: 'Alpha' })
    expect(previous).toEqual([{ address, senderName: 'Alpha', groupBySubject: true }])
    await client.setContactAggregation(address, true, previous[0])
    expect((await client.listContactAggregations()).find((rule) => rule.senderName === 'Alpha')).toMatchObject({ groupBySubject: true })
    await client.setContactAggregation(address, true, { senderName: 'Alpha', customName: 'Alerts' })
    expect((await client.listContactAggregations()).find((rule) => rule.senderName === 'Alpha')).toMatchObject({ groupBySubject: true, customName: 'Alerts' })
    await client.setContactAggregation(address, true, { senderName: 'Alpha', groupBySubject: false })
    expect((await client.listEmails(inbox)).items.find((item) => item.senderGroup?.senderName === 'Alpha')?.senderGroup).toMatchObject({ total: 8 })
    const beforeEnable = await client.setContactAggregation(address, true, { senderName: 'Alpha', groupBySubject: true })
    expect(beforeEnable).toEqual([{ address, senderName: 'Alpha', customName: 'Alerts', groupBySubject: false }])
    await client.setContactAggregation(address, true, beforeEnable[0])
    expect((await client.listContactAggregations()).find((rule) => rule.senderName === 'Alpha')?.groupBySubject).toBe(false)
  })

  it('auto-groups senders with 2+ messages, leaves singletons flat, and supports exemptions', async () => {
    const [account] = SHOWCASE_DATASET.accounts.map((a) => a.id)
    const fixtures: Seed[] = [
      { account, from: { name: 'Alice', address: 'alice@example.com' }, subject: 'First', text: 'a', hoursAgo: 3, read: false },
      { account, from: { name: 'Alice', address: 'alice@example.com' }, subject: 'Second', text: 'b', hoursAgo: 1, read: true },
      { account, from: { name: 'Solo', address: 'solo@example.com' }, subject: 'Only one', text: 'c', hoursAgo: 2, read: false },
    ]
    const original = SHOWCASE_DATASET.seeds.splice(0, SHOWCASE_DATASET.seeds.length, ...fixtures)
    let client: ReturnType<typeof createMockClient>
    try { client = createMockClient({ seed: 'showcase' }) } finally { SHOWCASE_DATASET.seeds.splice(0, SHOWCASE_DATASET.seeds.length, ...original) }

    const autoInbox = emailQuery({ folderRole: 'inbox', groupSenders: true, autoGroupSenders: true, limit: 200 })
    const grouped = (await client.listEmails(autoInbox)).items
    expect(grouped).toHaveLength(2)
    expect(grouped[0].senderGroup).toMatchObject({ address: 'alice@example.com', displayName: 'Alice', total: 2, unread: 1 })
    expect(grouped[1].senderGroup).toBeNull()
    expect((await client.selectEmails(autoInbox)).items.map((item) => item.id)).toEqual([grouped[1].id])

    const prev = await client.setContactAggregation('alice@example.com', false, { exempt: true })
    expect(prev).toEqual([])
    expect((await client.listContactAggregations()).find((r) => r.address === 'alice@example.com')?.exempt).toBe(true)
    const expanded = (await client.listEmails(autoInbox)).items
    expect(expanded).toHaveLength(3)
    expect(expanded.every((item) => item.senderGroup === null)).toBe(true)

    const removed = await client.setContactAggregation('alice@example.com', false)
    expect(removed).toEqual([{ address: 'alice@example.com', groupBySubject: false, exempt: true }])
    expect((await client.listEmails(autoInbox)).items).toHaveLength(2)
  })

  it('loads showcase seed with fictitious demo domains, resolvable assistant cards and default dataset unchanged', async () => {
    expect(await createMockClient().listAccounts()).toHaveLength(2)
    const showcase = createMockClient({ seed: 'showcase' })
    const accounts = await showcase.listAccounts()
    expect(accounts.map((a) => a.providerId)).toEqual([
      'microsoft-work', 'gmail', 'microsoft-personal', 'icloud', 'qq', 'netease163', 'exchange-self-hosted', null,
    ])
    const page = await showcase.listEmails({ ...emailQuery({ folderRole: 'inbox' }), limit: 200 })
    const addresses = [
      ...accounts.flatMap((account) => 'imap' in account ? [account.emailAddress, account.imap.username, account.smtp.username] : 'ews' in account ? [account.emailAddress, account.ews.username] : [account.emailAddress]),
      ...page.items.map((item) => item.from.address),
    ]
    const demo = /^alex([._]morgan)?[._]demo@(gmail|outlook|icloud|qq)\.com$|^alex_morgan_demo@163\.com$/
    for (const address of addresses) {
      expect(address).toMatch(new RegExp(`${demo.source}|@example\\.(com|org|net)$`))
    }
    const chats = await showcase.assistantListConversations({ limit: 20 })
    expect(chats.items).toHaveLength(4)
    const newest = await showcase.assistantGetConversation(chats.items[0].id)
    const turn1 = newest.turns[1]
    if (turn1.role !== 'assistant') throw new Error('expected assistant turn')
    const links = [...turn1.text.matchAll(/mailx:\/\/email\/([^)\s]+)/g)].map((match) => match[1])
    expect(links.length).toBeGreaterThan(0)
    for (const id of links) expect((await showcase.getEmail(id)).summary.id).toBe(id)
    const turn3 = newest.turns[3]
    if (turn3.role !== 'assistant' || turn3.tools[0].summary.type !== 'draft') throw new Error('expected draft card')
    expect((await showcase.getDraft(turn3.tools[0].summary.draftId)).id).toBe(turn3.tools[0].summary.draftId)
  })
})

describe('mock OAuth sign-in, translation, assistant, signatures and proxy fallback', () => {
  beforeEach(() => localStorage.clear())
  afterEach(() => { vi.useRealTimers(); localStorage.clear() })

  it('completes OAuth sign-in, alias confirmation, cancel and reauthorization', async () => {
    vi.useFakeTimers()
    const client = createMockClient()
    const profile = { displayName: 'Outlook', color: null, senderName: null, useProviderIcon: true, syncWindow: null, syncInterval: null, offlineWindow: null }
    const route = { kind: 'direct' as const }

    const { sessionId } = await client.beginOAuthAccount({ providerId: 'microsoft-personal', route })
    const finished = client.finishOAuthAccount(sessionId)
    await vi.advanceTimersByTimeAsync(1000)
    expect(await finished).toEqual({ kind: 'verified', emailAddress: 'lin@outlook.com' })
    const account = await client.createOAuthAccount({ sessionId, requestId: crypto.randomUUID(), profile })
    expect('backend' in account && account.backend).toBe('graph')
    await expect(client.createOAuthAccount({ sessionId, requestId: crypto.randomUUID(), profile })).rejects.toMatchObject({
      failure: { code: 'oauthSessionExpired' },
    })

    const renew = await client.reauthorizeOAuthAccount({ providerId: 'microsoft-personal', accountId: account.id, expectedRevision: account.revision })
    const renewed = client.finishOAuthReauthorization(renew.sessionId)
    await vi.advanceTimersByTimeAsync(1000)
    expect((await renewed).revision).toBe(account.revision + 1)

    localStorage.setItem('mailx.mock.oauthAddress', 'alias.name@outlook.com')
    const aliasStart = await client.beginOAuthAccount({ providerId: 'microsoft-personal', route })
    const aliasFinish = client.finishOAuthAccount(aliasStart.sessionId)
    await vi.advanceTimersByTimeAsync(1000)
    expect(await aliasFinish).toEqual({ kind: 'needsMailbox', suggestion: 'alias.name@outlook.com' })
    expect(await client.confirmOAuthMailbox({ sessionId: aliasStart.sessionId, emailAddress: ' real@outlook.com ' })).toEqual({
      kind: 'verified',
      emailAddress: 'real@outlook.com',
    })
    await client.cancelOAuthAccount(aliasStart.sessionId)
    await expect(client.createOAuthAccount({ sessionId: aliasStart.sessionId, requestId: crypto.randomUUID(), profile })).rejects.toMatchObject({
      failure: { code: 'oauthSessionExpired' },
    })

    await expect(client.beginOAuthAccount({ providerId: 'other', route })).rejects.toMatchObject({ failure: { code: 'unsupported' } })

    // Gmail BYO OAuth requires customClient and creates an IMAP/SMTP account with customClientId.
    await expect(client.beginOAuthAccount({ providerId: 'gmail', route })).rejects.toMatchObject({
      failure: { code: 'validation', field: 'customClient.clientId' },
    })
    localStorage.removeItem('mailx.mock.oauthAddress')
    const gmailStart = await client.beginOAuthAccount({
      providerId: 'gmail',
      route,
      customClient: { clientId: 'fixture-demo.apps.googleusercontent.com', clientSecret: 'synthetic-demo' },
    })
    const gmailFinish = client.finishOAuthAccount(gmailStart.sessionId)
    await vi.advanceTimersByTimeAsync(1000)
    expect(await gmailFinish).toEqual({ kind: 'verified', emailAddress: 'lin@gmail.com' })
    const gmailAccount = await client.createOAuthAccount({
      sessionId: gmailStart.sessionId,
      requestId: crypto.randomUUID(),
      profile: { ...profile, displayName: 'Gmail' },
    })
    expect('imap' in gmailAccount && gmailAccount.imap.host).toBe('imap.gmail.com')
    expect(gmailAccount.authentication.kind === 'oauth2' && gmailAccount.authentication.configuration.customClientId).toBe('fixture-demo.apps.googleusercontent.com')
  })

  it('enforces translation consent, caches results and supports cancel/clear', async () => {
    const client = createMockClient({ seed: 'showcase' })
    const page = await client.listEmails({ ...emailQuery({ folderRole: 'inbox' }), limit: 200 })
    const foreign = page.items.find((item) => item.subject === '来週の打ち合わせについて')!
    const section = (await client.getSettings()).settings.translation
    await expect(client.translateEmail(foreign.id)).rejects.toMatchObject({ failure: { code: 'translationConsentRequired' } })

    await client.setTranslationKey('deepl', 'key')
    await client.updateSettings({ translation: { ...section, provider: 'deepl', consentedProvider: 'deepl' } })
    const cancelled = client.translateEmail(foreign.id)
    await client.cancelTranslation(foreign.id)
    await expect(cancelled).rejects.toMatchObject({ failure: { code: 'translationCancelled' } })

    const done = await client.translateEmail(foreign.id)
    expect(done.translation).toMatchObject({ provider: 'deepl', sourceLanguage: 'ja' })
    expect(await client.translationCacheStats()).toMatchObject({ count: 1 })
    await client.clearTranslations()
    expect(await client.translationCacheStats()).toEqual({ count: 0, bytes: 0 })
  })

  it('gates assistant consent, streams replies and requires confirmation before sending', async () => {
    const client = createMockClient({ assistantStepMs: 1 })
    const events: AssistantEvent[] = []
    client.onAssistantEvent((event) => events.push(event))

    const waiting = await client.assistantStart({ kind: { type: 'nowSummary', since: null, fresh: false } })
    expect(waiting.state).toBe('awaitingConsent')
    await client.assistantGrantConsent()

    const started = await client.assistantStart({ kind: { type: 'chat', message: 'send the notes' } })
    const asked = await vi.waitFor(async () => {
      const snap = await client.assistantSnapshot(started.runId)
      expect(snap.pending).not.toBeNull()
      return snap
    }, { timeout: 5_000 })
    expect(asked.state).toBe('awaitingConfirmation')
    await client.assistantRespond(started.runId, asked.pending!.requestId, true)
    const done = await vi.waitFor(async () => {
      const snap = await client.assistantSnapshot(started.runId)
      expect(snap.state).toBe('completed')
      return snap
    }, { timeout: 5_000 })
    expect(done.tools[0]).toMatchObject({ status: 'done', summary: { type: 'outbox' } })
    expect(await client.listOutbox()).toHaveLength(1)
    expect(events.length).toBeGreaterThan(0)
  })

  it('cleans visual vs source signatures and replaces nested signature blocks', async () => {
    const client = createMockClient()
    const [account] = await client.listAccounts()
    const sourceState = await client.saveSignature({
      id: null,
      name: '表格签名',
      bodyHtml: '<table border="1"><tbody><tr><td style="color:#2563eb">你好</td></tr></tbody></table>',
      editorMode: 'source',
      stagedImages: [],
    })
    expect(sourceState.signatures.find((s) => s.name === '表格签名')?.bodyHtml).toContain('<table')

    const visualState = await client.saveSignature({
      id: null,
      name: '普通签名',
      bodyHtml: '<p style="color:red">Plain</p><table><tbody><tr><td>Cell</td></tr></tbody></table>',
      editorMode: 'visual',
      stagedImages: [],
    })
    const visual = visualState.signatures.find((s) => s.name === '普通签名')!
    expect(visual.bodyHtml).toBe('<p>Plain</p>Cell')

    const draft = await client.createDraft({
      accountId: account.id,
      to: [{ address: 'test@example.org', name: null }],
      cc: [],
      bcc: [],
      subject: 'Nested',
      bodyHtml: '<p>Hi</p><div data-mailx-signature="3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b" data-mailx-signature-mode="source"><div>Inner</div></div><p>After</p>',
      clientMutationId: 'nested-signature-block',
      signature: { mode: 'none' },
    })
    const applied = await client.applyDraftSignature({ draftId: draft.id, expectedRevision: draft.revision, signatureId: visual.id })
    expect(applied.bodyHtml).toContain('After')
    expect(applied.bodyHtml).not.toContain('Inner')
  })

  it('applies compose.signatureDivider to visual signatures with dedup and empty-body guards', async () => {
    const client = createMockClient()
    const accounts = await client.listAccounts()
    const account = accounts[0]
    const divider = '<hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px">'

    const saved = await client.saveSignature({
      id: null, name: 'Normal', bodyHtml: '<p>Alice</p>', editorMode: 'visual', stagedImages: [],
    })
    const normalId = saved.signatures.find((s) => s.name === 'Normal')!.id
    const savedEmpty = await client.saveSignature({
      id: null, name: 'Empty', bodyHtml: '<p></p>', editorMode: 'visual', stagedImages: [],
    })
    const emptyId = savedEmpty.signatures.find((s) => s.name === 'Empty')!.id
    const savedBr = await client.saveSignature({
      id: null, name: 'BrDash', bodyHtml: '<p>--<br>Alice</p>', editorMode: 'visual', stagedImages: [],
    })
    const brId = savedBr.signatures.find((s) => s.name === 'BrDash')!.id
    const savedNbsp = await client.saveSignature({
      id: null, name: 'NbspDash', bodyHtml: '<p>--&nbsp;Alice</p>', editorMode: 'visual', stagedImages: [],
    })
    const nbspId = savedNbsp.signatures.find((s) => s.name === 'NbspDash')!.id
    const savedLeadingBr = await client.saveSignature({
      id: null, name: 'LeadingBr', bodyHtml: '<p><br>Alice</p>', editorMode: 'visual', stagedImages: [],
    })
    const leadingBrId = savedLeadingBr.signatures.find((s) => s.name === 'LeadingBr')!.id

    const draft = await client.createDraft({
      accountId: account.id, to: [], cc: [], bcc: [], subject: '', bodyHtml: '<p></p>',
      clientMutationId: 'sig-divider-test', signature: { mode: 'none' },
    })

    const withDivider = await client.applyDraftSignature({ draftId: draft.id, expectedRevision: draft.revision, signatureId: normalId })
    expect(withDivider.bodyHtml).toContain(`${divider}<p>Alice</p>`)

    const emptyApplied = await client.applyDraftSignature({ draftId: draft.id, expectedRevision: withDivider.revision, signatureId: emptyId })
    expect(emptyApplied.bodyHtml).not.toContain('<hr')

    const brApplied = await client.applyDraftSignature({ draftId: draft.id, expectedRevision: emptyApplied.revision, signatureId: brId })
    expect(brApplied.bodyHtml).not.toContain('<hr')

    const nbspApplied = await client.applyDraftSignature({ draftId: draft.id, expectedRevision: brApplied.revision, signatureId: nbspId })
    expect(nbspApplied.bodyHtml).not.toContain('<hr')

    const leadingBrApplied = await client.applyDraftSignature({ draftId: draft.id, expectedRevision: nbspApplied.revision, signatureId: leadingBrId })
    expect(leadingBrApplied.bodyHtml).toContain(`${divider}<p><br>Alice</p>`)

    const current = await client.getSettings()
    await client.updateSettings({ compose: { ...current.settings.compose, signatureDivider: false } })
    const withoutDivider = await client.applyDraftSignature({ draftId: draft.id, expectedRevision: leadingBrApplied.revision, signatureId: normalId })
    expect(withoutDivider.bodyHtml).not.toContain('<hr')
  })

  it('returns no-op subscribers for unimplemented on* properties and rejects other unimplemented methods cleanly', async () => {
    const client = createMockClient()
    const dynamic = client as unknown as Record<string, unknown>

    await expect(Promise.resolve(client)).resolves.toBe(client)
    expect(dynamic.then).toBeUndefined()
    expect(dynamic.toJSON).toBeUndefined()
    expect(dynamic[Symbol.for('mailx.unmocked') as unknown as string]).toBeUndefined()
    expect(client.toString()).toBe('[object Object]')

    const onFutureEvent = dynamic.onFutureHostEvent as (listener: () => void) => () => void
    expect(onFutureEvent).toBeTypeOf('function')
    expect(() => onFutureEvent(() => undefined)()).not.toThrow()

    const futureRpc = dynamic.futureUnmockedRpc as () => Promise<unknown>
    const error = await futureRpc().catch((cause: unknown) => cause)
    expect(error).toBeInstanceOf(MailxClientError)
    expect((error as MailxClientError).failure).toEqual({
      code: 'unsupported',
      message: 'Mock client does not implement futureUnmockedRpc',
      field: null,
    })
  })
})
