import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { emailQuery } from '@/features/mail/format'
import { MailxClientError } from './mailx-client'
import { createMockClient } from './mock-client'
import type { AssistantEvent, ConnectionInput } from '@/generated/accounts'

describe('mock account display preferences', () => {
  beforeEach(() => localStorage.clear())
  afterEach(() => localStorage.clear())

  it('merges layout saves from separate clients while preserving sender resolution', async () => {
    const main = createMockClient()
    const otherWindow = createMockClient()
    const accounts = await main.listAccounts()
    const ids = accounts.map((account) => account.id)
    await main.updateSettings({ layout: { navWidth: 310, listWidth: 550, readerCollapsed: true } })
    await otherWindow.updateSettings({ layout: { readingMode: 'single', accountOrder: [ids[1].toUpperCase(), ` ${ids[0]} `, ids[1]] } })
    const snapshot = await main.updateSettings({ layout: { listWidth: 600 } })
    expect(snapshot.settings.layout).toEqual({ navWidth: 310, navCollapsed: false, listWidth: 600, readerCollapsed: true, readingMode: 'single', assistantWidth: 380, accountOrder: [ids[1], ids[0]] })
    expect(await main.listAccounts()).toEqual(accounts)

    const content = { to: [], cc: [], bcc: [], subject: '', bodyHtml: '' }
    const draft = await main.createDraft({ ...content, accountId: null, clientMutationId: 'display-order-fallback' })
    expect(draft.accountId).toBe(ids[0])
    await main.updateSettings({ compose: { defaultAccountId: ids[1], undoSendSeconds: 0, openMode: 'window' }, layout: { accountOrder: ids } })
    expect((await main.createDraft({ ...content, accountId: null, clientMutationId: 'display-order-default' })).accountId).toBe(ids[1])
    expect((await main.getDraft(draft.id)).accountId).toBe(ids[0])
  })

  it('rejects invalid or oversized orders without persisting a partial update', async () => {
    const client = createMockClient()
    const before = await client.getSettings()
    for (const accountOrder of [['not-a-uuid'], Array.from({ length: 257 }, () => 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa')]) {
      await expect(client.updateSettings({ layout: { navWidth: 330, accountOrder } })).rejects.toMatchObject({ failure: { code: 'validation', field: 'layout.accountOrder' } })
      expect(await client.getSettings()).toEqual(before)
    }
  })

  it('loads a pre-order preview cache with the saved widths and an empty order', async () => {
    const snapshot = await createMockClient().getSettings()
    localStorage.setItem('mailx.mock.settings', JSON.stringify({ ...snapshot, settings: { ...snapshot.settings,
      layout: { navWidth: 330, listWidth: 560, readerCollapsed: true } } }))
    expect((await createMockClient().getSettings()).settings.layout).toEqual({ navWidth: 330, navCollapsed: false, listWidth: 560, readerCollapsed: true, readingMode: 'split', assistantWidth: 380, accountOrder: [] })
  })
})

describe('mock alias server and sent copies', () => {
  it('returns only SMTP configuration and binds a kept credential to its original endpoint', async () => {
    const client = createMockClient()
    const [{ id: accountId }, other] = await client.listAccounts()
    const address = 'alias@company.test'
    const list = await client.saveIdentity({ accountId, address })
    const target = { accountId, identityId: list.find((row) => row.address === address)!.id! }
    const smtp = { host: 'Relay.Example.Test.', port: 465, tls: 'implicit' as const, username: '' }
    const keep = { action: 'keep' as const }
    const replace = { action: 'replace' as const, value: 'preview-secret' }
    await expect(client.saveIdentitySmtp({ ...target, smtp, password: keep })).rejects.toMatchObject({ failure: { field: 'password' } })
    const saved = await client.saveIdentitySmtp({ ...target, smtp, password: replace })
    expect(saved.find((row) => row.id === target.identityId)?.smtp).toEqual({
      ...smtp, host: 'relay.example.test', username: address, passwordConfigured: true, trust: 'trusted',
    })
    expect(JSON.stringify(saved)).not.toContain(replace.value)
    await expect(client.verifyIdentitySmtp(target)).resolves.toMatchObject({ status: 'verified' })
    await client.saveIdentitySmtp({ ...target, smtp: { ...smtp, port: 587 }, password: keep })
    await expect(client.verifyIdentitySmtp(target)).resolves.toMatchObject({ status: 'failed', code: 'credentialUntrusted' })
    await client.saveIdentitySmtp({ ...target, smtp: { ...smtp, port: 587 }, password: replace })
    await expect(client.verifyIdentitySmtp(target)).resolves.toMatchObject({ status: 'verified' })
    await expect(client.removeIdentitySmtp({ ...target, accountId: other.id })).rejects.toMatchObject({ failure: { code: 'notFound' } })
    await client.removeIdentitySmtp(target)
    await expect(client.verifyIdentitySmtp(target)).rejects.toMatchObject({ failure: { code: 'notFound' } })
  })

  it('fails a queued send if a kept alias password no longer trusts the server', async () => {
    vi.useFakeTimers()
    try {
      const client = createMockClient({ sendStepMs: 10 })
      const [{ id: accountId }] = await client.listAccounts()
      const address = 'billing@company.test'
      const rows = await client.saveIdentity({ accountId, address })
      const identityId = rows.find((i) => i.address === address)!.id!
      const smtp = { host: 'relay.example.test', port: 465, tls: 'implicit' as const, username: address }
      await client.saveIdentitySmtp({ accountId, identityId, smtp, password: { action: 'replace', value: 'demo' } })
      const draft = await client.createDraft({ accountId, senderAddress: address, to: [{ address: 'a@example.test', name: null }], cc: [], bcc: [], subject: '', bodyHtml: '', clientMutationId: 'draft' })
      const item = await client.queueSend({ draftId: draft.id, expectedRevision: draft.revision, clientMutationId: 'send' })
      await client.saveIdentitySmtp({ accountId, identityId, smtp: { ...smtp, port: 587 }, password: { action: 'keep' } })
      vi.runAllTimers()
      expect(await client.getOutbox(item.id)).toMatchObject({ state: 'failed', error: { reason: 'credentialUntrusted' }, dataStartedAt: null })
    } finally { vi.useRealTimers() }
  })

  it('validates both identity folder settings and distinguishes omitted from null', async () => {
    const client = createMockClient()
    const [{ id: accountId }, other] = await client.listAccounts()
    const folders = await client.listFolders(accountId)
    const sentFolder = folders.find((f) => f.role === 'archive')!.id
    const address = 'copy@company.test'
    const saved = await client.saveIdentity({ accountId, address, sentFolder })
    const id = saved.find((row) => row.address === address)!.id!
    await client.saveIdentityPrimary({ accountId, sentFolder })
    for (const target of [folders.find((f) => f.role === 'junk')!.id, (await client.listFolders(other.id))[0].id]) {
      await expect(client.saveIdentityPrimary({ accountId, sentFolder: target })).rejects.toMatchObject({ failure: { field: 'sentFolder' } })
      await expect(client.saveIdentity({ accountId, id, address, sentFolder: target })).rejects.toMatchObject({ failure: { field: 'sentFolder' } })
    }
    await client.saveIdentity({ accountId, address, id })
    await client.saveIdentityPrimary({ accountId })
    expect((await client.listIdentities()).filter((i) => i.accountId === accountId).map((i) => i.sentFolder)).toEqual([sentFolder, sentFolder])
    await client.saveIdentity({ accountId, address, id, sentFolder: null })
    await client.saveIdentityPrimary({ accountId, sentFolder: null })
    expect((await client.listIdentities()).filter((i) => i.accountId === accountId).map((i) => i.sentFolder)).toEqual([null, null])
  })

  it('freezes the alias copy choice and retries its failed write independently of delivery', async () => {
    vi.useFakeTimers()
    try {
      const client = createMockClient({ sendStepMs: 10 })
      const [{ id: accountId }] = await client.listAccounts()
      const address = 'alias@company.test'
      const list = await client.saveIdentity({ accountId, address })
      const target = { accountId, identityId: list.find((row) => row.address === address)!.id! }
      await client.saveIdentitySmtp({ ...target, smtp: { host: 'relay.example.test', port: 465, tls: 'implicit', username: '' }, password: { action: 'replace', value: 'demo' } })
      const draft = await client.createDraft({ accountId, senderAddress: address, to: [{ address: 'copyfail@example.com', name: null }], cc: [], bcc: [], subject: '', bodyHtml: '', clientMutationId: 'draft' })
      const item = await client.queueSend({ draftId: draft.id, expectedRevision: draft.revision, clientMutationId: 'send' })
      expect(item.copyStatus).toBe('pending')
      await client.removeIdentitySmtp(target)
      vi.advanceTimersByTime(30)
      expect(await client.listOutbox()).toMatchObject([{ state: 'accepted', copyStatus: 'failed', copyError: 'serverRejected' }])
      await expect(client.retrySentCopy(item.id)).resolves.toMatchObject({ state: 'accepted', copyStatus: 'pending' })
      vi.advanceTimersByTime(10)
      expect(await client.getOutbox(item.id)).toMatchObject({ state: 'accepted', copyStatus: 'written', copyError: null, attempts: 1 })
      expect(await client.listOutbox()).toEqual([])
      await expect(client.retrySentCopy(item.id)).rejects.toMatchObject({ failure: { code: 'conflict' } })
    } finally { vi.useRealTimers() }
  })
})

describe('mock provider help', () => {
  it('opens only the fixed official URL for each supported provider', async () => {
    const open = vi.spyOn(window, 'open').mockReturnValue(null)
    try {
      const client = createMockClient()
      const neteaseHelp = 'https://help.mail.163.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2a5feb28b66796d3b'
      const helpUrls = {
        qq: 'https://help.mail.qq.com/detail/0/1087',
        '139': 'https://help.mail.10086.cn/statichtml/22/Content/1234606.html',
        icloud: 'https://support.apple.com/en-us/102654',
        gmail: 'https://support.google.com/accounts/answer/185833',
        netease163: neteaseHelp,
        netease126: neteaseHelp,
        neteaseYeah: neteaseHelp,
        sina: 'https://help.sina.com.cn/comquestiondetail/view/1566/',
        feishu: 'https://www.feishu.cn/hc/zh-CN/articles/902478147400',
        lark: 'https://www.larksuite.com/hc/en-US/articles/378111206512-log-in-to-lark-mail-through-a-third-party-email-client',
        aliyun: 'https://help.aliyun.com/zh/document_detail/36576.html',
        'aliyun-qiye': 'https://help.aliyun.com/zh/document_detail/36576.html',
        '189': 'https://help.189.cn/client/client.html',
        yahoo: 'https://help.yahoo.com/kb/generate-third-party-passwords-sln15241.html',
        yandex: 'https://yandex.com/support/yandex-360/customers/mail/en/mail-clients/others',
      }
      for (const [providerId, url] of Object.entries(helpUrls)) {
        await client.openProviderHelp(providerId)
        expect(open).toHaveBeenLastCalledWith(url, '_blank', 'noopener,noreferrer')
      }
      for (const providerId of [
        'https://example.com', 'constructor', 'netease', '139.com', '139/../', 'icloud.com', 'icloud/../', 'ICLOUD', 'gmail.com', 'GMAIL', 'google', '',
        '189.cn', '189/../', '189.com', 'MAIL189',
        'SINA', 'sina.com', 'fastmail', 'Fastmail', 'fastmail.com', 'fastmail ',
        'FEISHU', 'feishu/../', 'feishu-intl', 'lark-cn', 'LARK', 'larksuite',
        'ALIYUN', 'aliyun.com', 'qiye.aliyun.com', 'aliyun_qiye',
        'YAHOO', 'yahoo.com', 'yahoo.co.jp', 'ymail.com',
        'YANDEX', 'yandex.com', 'yandex.ru', 'ya.ru',
        helpUrls.sina, helpUrls.feishu, helpUrls.lark, helpUrls.aliyun, helpUrls['189'], helpUrls.yahoo, helpUrls.yandex,
      ]) {
        await expect(client.openProviderHelp(providerId)).rejects.toMatchObject({ failure: { code: 'validation', field: 'providerId' } })
      }
      expect(open).toHaveBeenCalledTimes(Object.keys(helpUrls).length)
    } finally { open.mockRestore() }
  })
})

describe('mock unsaved connection verification', () => {
  function connection(): ConnectionInput {
    return {
      emailAddress: 'synthetic@yeah.net', providerId: 'neteaseYeah',
      imap: { host: 'imap.yeah.net', port: 993, tls: 'implicit', username: 'synthetic@yeah.net' },
      smtp: { host: 'smtp.yeah.net', port: 465, tls: 'implicit', username: 'synthetic@yeah.net' },
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'synthetic-authorization-code' } },
      route: { kind: 'direct' },
    }
  }

  it('returns independent transient reports without creating an account or changing mail, drafts or delivery', async () => {
    const client = createMockClient()
    const accounts = await client.listAccounts()
    const emails = await client.listEmails(emailQuery({}))
    const input = connection()
    const first = await client.verifyDraftConnection(input)
    const second = await client.verifyDraftConnection(input)
    expect(first.verificationId).toMatch(/^[0-9a-f-]{36}$/)
    expect(second.verificationId).not.toBe(first.verificationId)
    expect(first).toMatchObject({
      imap: { status: 'verified', stage: 'complete', code: null },
      smtp: { status: 'verified', stage: 'complete', code: null },
    })
    expect(input).toEqual(connection())
    expect(await client.listAccounts()).toEqual(accounts)
    expect(await client.listEmails(emailQuery({}))).toEqual(emails)
    expect(await client.listDrafts()).toEqual([])
    expect(await client.listOutbox({ includeAll: true })).toEqual([])
  })

  it('requires supplied secrets even if a saved account already has usable credentials', async () => {
    const client = createMockClient()
    const accounts = await client.listAccounts()
    const saved = accounts[0]
    const input = { ...connection(), emailAddress: saved.emailAddress,
      authentication: { kind: 'password' as const, mode: 'shared' as const, password: { action: 'keep' as const } } }
    await expect(client.verifyDraftConnection(input)).rejects.toMatchObject({ failure: { code: 'validation', field: 'sharedPassword' } })
    expect(await client.listAccounts()).toEqual(accounts)
  })

  it('requires an explicit proxy password instead of borrowing one from stored settings', async () => {
    const client = createMockClient()
    const input: ConnectionInput = { ...connection(), route: { kind: 'custom', proxyKind: 'httpConnect', host: 'proxy.example.com', port: 8080,
      dns: 'proxy', imageProxyDns: false, confirmImageProxyDns: false, authentication: { username: 'proxy-user', password: { action: 'keep' } } } }
    await expect(client.verifyDraftConnection(input)).rejects.toMatchObject({ failure: { code: 'validation', field: 'proxyPassword' } })
  })

  it('rejects an already cancelled attempt without changing the account list', async () => {
    const client = createMockClient()
    const accounts = await client.listAccounts()
    const controller = new AbortController()
    controller.abort()
    await expect(client.verifyDraftConnection(connection(), controller.signal)).rejects.toMatchObject({ name: 'AbortError' })
    expect(await client.listAccounts()).toEqual(accounts)
  })
})

describe('mock email pagination', () => {
  it('uses inclusive and exclusive timestamp bounds for both listing and selection', async () => {
    const client = createMockClient()
    const query = emailQuery({ folderRole: 'inbox', limit: 200 })
    const { items } = await client.listEmails(query)
    const times = [...new Set(items.map((item) => Date.parse(item.receivedAt)))]
    const [upper, lower] = times
    // The offset form denotes the same instant as the UTC lower bound.
    const offsetLower = new Date(lower + 8 * 3_600_000).toISOString().replace('Z', '+08:00')
    const bounded = { ...query, receivedAfter: offsetLower, receivedBefore: new Date(upper).toISOString() }
    const expected = items.filter((item) => Date.parse(item.receivedAt) === lower).map((item) => item.id)
    expect(expected.length).toBeGreaterThan(0)
    expect((await client.listEmails(bounded)).items.map((item) => item.id)).toEqual(expected)
    expect((await client.selectEmails(bounded)).items.map((item) => item.id)).toEqual(expected)
  })

  it.each([
    ['receivedAfter', '2026-02-30T01:00:00Z'],
    ['receivedBefore', '2026-10-01'],
    ['receivedAfter', '2026-10-01T00:00:00'],
    ['receivedBefore', 'not a timestamp'],
  ])('rejects invalid %s values in listing and selection', async (field, value) => {
    const client = createMockClient()
    const query = emailQuery({ [field]: value })
    const error = { failure: { code: 'validation', field } }
    await expect(client.listEmails(query)).rejects.toMatchObject(error)
    await expect(client.selectEmails(query)).rejects.toMatchObject(error)
  })

  it('paginates the filtered inbox without duplicating or omitting summaries', async () => {
    const client = createMockClient()
    const query = emailQuery({ folderRole: 'inbox', unread: true, limit: 2 })
    const all = await client.listEmails({ ...query, limit: 200 })
    const ids: string[] = []
    let cursor: string | null = null
    do {
      const page = await client.listEmails({ ...query, cursor })
      expect(page.items.length).toBeLessThanOrEqual(2)
      expect(page.items.every((item) => !item.isRead)).toBe(true)
      ids.push(...page.items.map((item) => item.id))
      cursor = page.nextCursor
    } while (cursor)
    expect(ids.length).toBeGreaterThan(2)
    expect(ids).toEqual(all.items.map((item) => item.id))
    expect(new Set(ids).size).toBe(ids.length)
  })
})

describe('mock account removal', () => {
  const content = { to: [{ name: null, address: 'test@example.com' }], cc: [], bcc: [], subject: 'local', bodyHtml: '<p>draft</p>' }

  it('cancels queued delivery, removes local data and replays the same receipt without touching another account', async () => {
    vi.useFakeTimers()
    try {
      const client = createMockClient()
      const [account, other] = await client.listAccounts()
      const draft = await client.createDraft({ accountId: account.id, ...content, clientMutationId: 'draft' })
      await client.queueSend({ draftId: draft.id, expectedRevision: draft.revision, clientMutationId: 'queue' })
      const otherDraft = await client.createDraft({ accountId: other.id, ...content, clientMutationId: 'other' })
      const removed = vi.fn()
      const unsubscribe = client.onAccountRemoved(removed)
      const request = { accountId: account.id, expectedRevision: account.revision }
      const receipt = await client.removeAccount(request)
      expect(receipt.draftIds).toEqual([draft.id])
      expect(removed).toHaveBeenCalledWith(receipt)
      await vi.runAllTimersAsync()
      expect(await client.listOutbox({ includeAll: true })).toEqual([])
      await expect(client.getDraft(draft.id)).rejects.toMatchObject({ failure: { code: 'notFound' } })
      expect(await client.getDraft(otherDraft.id)).toMatchObject({ accountId: other.id })
      expect((await client.listEmails(emailQuery({}))).items.every((item) => item.accountId !== account.id)).toBe(true)
      await expect(client.removeAccount(request)).resolves.toEqual(receipt)
      await expect(client.removeAccount({ ...request, expectedRevision: account.revision + 1 })).rejects.toMatchObject({ failure: { code: 'conflict' } })
      unsubscribe()
    } finally { vi.useRealTimers() }
  })

  it('rejects removal while sending with no local data loss', async () => {
    vi.useFakeTimers()
    try {
      const client = createMockClient({ sendStepMs: 100 })
      const [account] = await client.listAccounts()
      const draft = await client.createDraft({ accountId: account.id, ...content, clientMutationId: 'draft' })
      await client.queueSend({ draftId: draft.id, expectedRevision: draft.revision, clientMutationId: 'queue' })
      await vi.advanceTimersByTimeAsync(100)
      await expect(client.removeAccount({ accountId: account.id, expectedRevision: account.revision })).rejects.toMatchObject({ failure: { code: 'alreadySending' } })
      expect(await client.getAccount(account.id)).toEqual(account)
      expect(await client.getDraft(draft.id)).toMatchObject({ id: draft.id })
      await vi.runAllTimersAsync()
    } finally { vi.useRealTimers() }
  })
})

describe('mock flag changes', () => {
  it('moves the folder unread number like the core does, and never below zero', async () => {
    const client = createMockClient()
    const [account] = await client.listAccounts()
    const unreadOf = async (folderId: string) =>
      (await client.listFolders(account.id)).find((folder) => folder.id === folderId)!.unreadCount
    const page = await client.listEmails({ ...emailQuery({}), accountIds: [account.id], unread: true, limit: 50 })
    const target = page.items[0]
    const before = await unreadOf(target.folderId)
    expect(await client.setFlag(target.id, 'read', true)).toBe('queued')
    expect(await unreadOf(target.folderId)).toBe(before - 1)
    // The same value again changes nothing, including the number.
    expect(await client.setFlag(target.id, 'read', true)).toBe('unchanged')
    expect(await unreadOf(target.folderId)).toBe(before - 1)
    await client.setFlag(target.id, 'read', false)
    expect(await unreadOf(target.folderId)).toBe(before)
    // A star never moves it.
    await client.setFlag(target.id, 'starred', true)
    expect(await unreadOf(target.folderId)).toBe(before)
  })
})

describe('mock drafts and sending', () => {
  const to = [{ name: null, address: 'a@example.com' }]
  const content = { to, cc: [], bcc: [], subject: '你好', bodyHtml: '正文' }
  const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

  it('creates, updates with revisions and lists drafts', async () => {
    const client = createMockClient()
    const draft = await client.createDraft({ accountId: null, ...content, clientMutationId: 'm1' })
    expect((await client.createDraft({ accountId: null, ...content, clientMutationId: 'm1' })).id).toBe(draft.id)
    expect(draft.revision).toBe(1)
    const saved = await client.updateDraft({ id: draft.id, expectedRevision: 1, accountId: null, ...content, subject: '改' })
    expect([saved.revision, saved.subject]).toEqual([2, '改'])
    await expect(client.updateDraft({ id: draft.id, expectedRevision: 1, accountId: null, ...content })).rejects.toMatchObject({ failure: { code: 'conflict' } })
    expect((await client.listDrafts()).map((row) => row.id)).toEqual([draft.id])
    await client.deleteDraft(draft.id)
    await expect(client.getDraft(draft.id)).rejects.toMatchObject({ failure: { code: 'notFound' } })
  })

  it('walks a queued item through sending to accepted and drops the draft', async () => {
    const client = createMockClient({ sendStepMs: 5 })
    const draft = await client.createDraft({ accountId: null, ...content, clientMutationId: 'm1' })
    const states: string[] = []
    const draftChanges: string[] = []
    client.onOutbox((change) => states.push(change.state))
    client.onDrafts((change) => draftChanges.push(change.change))
    const item = await client.queueSend({ draftId: draft.id, expectedRevision: 1, clientMutationId: 'q1' })
    expect(item.state).toBe('queued')
    expect((await client.queueSend({ draftId: draft.id, expectedRevision: 1, clientMutationId: 'q1' })).id).toBe(item.id)
    await expect(client.updateDraft({ id: draft.id, expectedRevision: 1, accountId: null, ...content })).rejects.toMatchObject({ failure: { code: 'draftLocked' } })
    await wait(60)
    expect(states).toEqual(['queued', 'sending', 'accepted'])
    expect(draftChanges).toEqual(['locked', 'deleted'])
    const done = await client.getOutbox(item.id)
    expect(done.state).toBe('accepted')
    expect(done.serverReply?.text).toContain('simulated')
    expect(await client.listOutbox()).toEqual([])
    expect((await client.listOutbox({ includeAll: true })).map((row) => row.id)).toEqual([item.id])
  })

  it('refuses a send without recipients or with a stale revision', async () => {
    const client = createMockClient()
    const empty = await client.createDraft({ accountId: null, ...content, to: [], clientMutationId: 'm1' })
    await expect(client.queueSend({ draftId: empty.id, expectedRevision: 1, clientMutationId: 'q1' })).rejects.toMatchObject({ failure: { code: 'validation', field: 'draft.recipients' } })
    await expect(client.queueSend({ draftId: empty.id, expectedRevision: 9, clientMutationId: 'q2' })).rejects.toMatchObject({ failure: { code: 'conflict' } })
  })

  it('cancels during the undo window and unlocks the draft', async () => {
    const client = createMockClient({ sendStepMs: 5 })
    await client.updateSettings({ compose: { defaultAccountId: '', undoSendSeconds: 5, openMode: 'window' } })
    const draft = await client.createDraft({ accountId: null, ...content, clientMutationId: 'm1' })
    const draftChanges: string[] = []
    client.onDrafts((change) => draftChanges.push(change.change))
    const item = await client.queueSend({ draftId: draft.id, expectedRevision: 1, clientMutationId: 'q1' })
    expect(new Date(item.notBefore).getTime()).toBeGreaterThan(Date.now() + 4000)
    expect((await client.cancelOutbox(item.id)).state).toBe('canceled')
    await wait(30)
    expect((await client.getOutbox(item.id)).state).toBe('canceled')
    expect(draftChanges).toEqual(['locked', 'unlocked'])
    await expect(client.updateDraft({ id: draft.id, expectedRevision: 1, accountId: null, ...content })).resolves.toMatchObject({ revision: 2 })
    await expect(client.cancelOutbox(item.id)).rejects.toMatchObject({ failure: { code: 'conflict' } })
  })

  it('cannot cancel once sending has begun', async () => {
    const client = createMockClient({ sendStepMs: 20 })
    const draft = await client.createDraft({ accountId: null, ...content, clientMutationId: 'm1' })
    const item = await client.queueSend({ draftId: draft.id, expectedRevision: 1, clientMutationId: 'q1' })
    await wait(30)
    expect((await client.getOutbox(item.id)).state).toBe('sending')
    await expect(client.cancelOutbox(item.id)).rejects.toMatchObject({ failure: { code: 'alreadySending' } })
  })

  it('builds reply and forward drafts from a cached message', async () => {
    const client = createMockClient()
    const [account] = await client.listAccounts()
    const page = await client.listEmails({ ...emailQuery({ folderRole: 'inbox', limit: 1 }), accountIds: [account.id] })
    const reply = await client.createDraftFrom({ emailId: page.items[0].id, kind: 'reply', clientMutationId: 'r1' })
    expect(reply.subject.startsWith('回复：')).toBe(true)
    expect(reply.to).toEqual([page.items[0].from])
    const forward = await client.createDraftFrom({ emailId: page.items[0].id, kind: 'forward', clientMutationId: 'r2' })
    expect(forward.to).toEqual([])
    const original = await client.getEmail(page.items[0].id)
    const editAsNew = await client.createDraftFrom({ emailId: page.items[0].id, kind: 'new', clientMutationId: 'r3' })
    expect(editAsNew.kind).toBe('new')
    expect(editAsNew.subject).toBe(page.items[0].subject)
    expect(editAsNew.to).toEqual(original.to)
    expect(editAsNew.cc).toEqual(original.cc)
    expect(editAsNew.untouchedFingerprint).toBeNull()
    expect(editAsNew.inReplyTo).toBeNull()
    expect(editAsNew.bodyHtml).not.toContain('<blockquote>')
    await expect(client.openComposer(reply.id)).resolves.toBeUndefined()
    await expect(client.openComposer('missing')).rejects.toMatchObject({ failure: { code: 'notFound' } })
    // The preview has no composer windows to bring forward, opened or not.
    await expect(client.focusComposer(reply.id)).resolves.toBe(false)
    await expect(client.focusComposer('missing')).resolves.toBe(false)
  })

  it('simulates failed, unknown and retried sends from the recipient address (browser preview only)', async () => {
    const client = createMockClient({ sendStepMs: 10 })
    const send = async (address: string) => {
      const draft = await client.createDraft({ accountId: null, ...content, to: [{ name: null, address }], clientMutationId: crypto.randomUUID() })
      return client.queueSend({ draftId: draft.id, expectedRevision: 1, clientMutationId: crypto.randomUUID() })
    }
    const failed = await send('fail@example.com')
    const unknown = await send('unknown@example.com')
    const retry = await send('retry@example.com')
    const fine = await send('ok@example.com')
    await wait(60)
    expect(await client.getOutbox(failed.id)).toMatchObject({ state: 'failed', error: { reason: 'recipientsRejected', rejected: [{ address: 'fail@example.com', code: 550 }] } })
    expect(await client.getOutbox(unknown.id)).toMatchObject({ state: 'unknown', error: { reason: 'unknown' } })
    expect(await client.getOutbox(retry.id)).toMatchObject({ state: 'queued', attempts: 1, error: { reason: 'connect' } })
    expect(await client.getOutbox(fine.id)).toMatchObject({ state: 'accepted' })
    // A failed send leaves its draft editable; an unknown one keeps it locked.
    await expect(client.updateDraft({ id: failed.draftId!, expectedRevision: 1, accountId: null, ...content })).resolves.toMatchObject({ revision: 2 })
    await expect(client.updateDraft({ id: unknown.draftId!, expectedRevision: 1, accountId: null, ...content })).rejects.toMatchObject({ failure: { code: 'draftLocked' } })
    // "立即重试" is only for a queued item with a retry scheduled.
    await client.retryOutboxNow(retry.id)
    await wait(60)
    expect((await client.getOutbox(retry.id)).state).toBe('accepted')
    await expect(client.retryOutboxNow(failed.id)).rejects.toMatchObject({ failure: { code: 'conflict' } })
  })
})

describe('showcase seed', () => {
  it('shows one account for every common sign-in kind', async () => {
    const client = createMockClient({ seed: 'showcase' })
    const accounts = await client.listAccounts()
    expect(accounts.map((account) => account.displayName)).toEqual([
      'Work', 'Gmail', 'Outlook', 'iCloud', 'QQ', '163', 'University', 'Studio',
    ])
    expect(accounts.map((account) => account.providerId))
      .toEqual(['microsoft-work', 'gmail', 'microsoft-personal', 'icloud', 'qq', 'netease163', 'exchange-self-hosted', null])
    expect(accounts.map((account) => account.authentication.kind)).toEqual([
      'oauth2', 'password', 'oauth2', 'password', 'password', 'password', 'ewsNtlm', 'password',
    ])
    // Preset providers show their logo; only the manually configured account needs a colour.
    expect(accounts.map((account) => account.color))
      .toEqual([null, null, null, null, null, null, null, '#d97706'])
    expect(accounts.find((account) => account.providerId === 'microsoft-work')).toMatchObject({
      authentication: { kind: 'oauth2', state: 'connected' },
    })
    const campus = accounts.find((account) => account.providerId === 'exchange-self-hosted')!
    expect('ews' in campus && campus.ews).toMatchObject({ url: expect.stringContaining('example.org') })
  })

  it('loads fictitious mail that only uses example domains or demo mailboxes', async () => {
    const client = createMockClient({ seed: 'showcase' })
    const accounts = await client.listAccounts()
    const page = await client.listEmails({ ...emailQuery({ folderRole: 'inbox' }), limit: 200 })
    expect(page.items.length).toBeGreaterThanOrEqual(14)
    expect(page.items.some((item) => item.isStarred)).toBe(true)
    expect(page.items.some((item) => !item.isRead)).toBe(true)
    const addresses = [
      ...accounts.flatMap((account) => 'imap' in account ? [account.emailAddress, account.imap.username, account.smtp.username] : 'ews' in account ? [account.emailAddress, account.ews.username] : [account.emailAddress]),
      ...page.items.map((item) => item.from.address),
    ]
    for (const detail of await Promise.all(page.items.map((item) => client.getEmail(item.id)))) {
      addresses.push(...detail.to.map((to) => to.address))
    }
    // Reserved domains anywhere; on real providers only this demo identity, so no real mailbox is on screen.
    const demo = /^alex([._]morgan)?[._]demo@(gmail|outlook|icloud|qq)\.com$|^alex_morgan_demo@163\.com$/
    for (const address of addresses) expect(address).toMatch(new RegExp(`${demo.source}|@example\\.(com|org|net)$`))
  })

  it('starts the assistant history with chats whose cards open real mail and drafts', async () => {
    const client = createMockClient({ seed: 'showcase' })
    const list = await client.assistantListConversations({ limit: 20 })
    expect(list.items).toHaveLength(4)
    expect(list.items.map((item) => item.messageCount)).toEqual([2, 1, 1, 1])
    const newest = await client.assistantGetConversation(list.items[0].id)
    const turn = (index: number) => {
      const found = newest.turns[index]
      if (found.role !== 'assistant') throw new Error(`expected an assistant turn at ${index}`)
      return found
    }
    expect(newest.turns.map((item) => item.role)).toEqual(['user', 'assistant', 'user', 'assistant'])
    expect(turn(1).reasoning).not.toHaveLength(0)
    expect(turn(1).tools.map((tool) => tool.name)).toEqual(['mail_search', 'mail_read'])
    const links = [...turn(1).text.matchAll(/mailx:\/\/email\/([^)\s]+)/g)].map((match) => match[1])
    expect(links).toHaveLength(4)
    for (const id of links) expect((await client.getEmail(id)).summary.id).toBe(id)
    expect(turn(3).tools.map((tool) => tool.name)).toEqual(['draft_reply'])
    const card = turn(3).tools[0].summary
    if (card.type !== 'draft') throw new Error('expected a draft card')
    expect((await client.getDraft(card.draftId)).subject).toBe('Re: 周六羽毛球，场地订好了')
    const archive = await client.assistantGetConversation(list.items[1].id)
    const archived = archive.turns[1]
    if (archived.role !== 'assistant') throw new Error('expected an assistant turn')
    expect(archived.confirmations).toMatchObject([{ tool: 'mail_archive', outcome: 'approved' }])
    expect(archived.tools.at(-1)?.summary).toMatchObject({ type: 'changed', count: 2 })
  })

  it('leaves the default dataset alone', async () => {
    const accounts = await createMockClient().listAccounts()
    expect(accounts).toHaveLength(2)
  })
})

describe('mock local archive', () => {
  const inboxQuery = (archive: 'only' | null) => emailQuery({ folderRole: 'inbox', archive, limit: 50 })

  it('restores only new changes in a mixed batch and rejects superseded receipts', async () => {
    const client = createMockClient()
    const [first, second] = (await client.listEmails(inboxQuery(null))).items
    await client.archiveEmails([first.id])
    const batch = await client.archiveEmails([first.id, second.id])
    expect(batch).toMatchObject({ processedCount: 2, changedCount: 1 })
    await client.undoArchive(batch.undoToken!)
    expect((await client.getEmail(first.id)).summary.archived).toBe(true)
    expect((await client.getEmail(second.id)).summary.archived).toBe(false)
    const later = await client.archiveEmails([second.id])
    await client.archiveEmails([second.id])
    await expect(client.undoArchive(later.undoToken!)).rejects.toMatchObject({ failure: { code: 'notFound' } })
    expect((await client.getEmail(second.id)).summary.archived).toBe(true)
  })

  it('moves unread mail out of the inbox view and its number into the archived counts', async () => {
    const client = createMockClient()
    const [account] = await client.listAccounts()
    const inboxOf = async () => (await client.listFolders(account.id)).find((folder) => folder.role === 'inbox')!
    const before = await inboxOf()
    const unread = (await client.listEmails(emailQuery({ folderRole: 'inbox', unread: true, accountIds: [account.id], limit: 50 }))).items[0]

    await client.archiveEmails([unread.id, unread.id])
    const after = await inboxOf()
    expect(after.unreadCount).toBe(before.unreadCount - 1)
    expect([after.archivedCount, after.archivedUnreadCount]).toEqual([1, 1])
    expect((await client.listEmails(inboxQuery(null))).items.some((item) => item.id === unread.id)).toBe(false)
    const archived = (await client.listEmails(inboxQuery('only'))).items
    expect(archived.map((item) => item.id)).toEqual([unread.id])
    expect(archived[0].archived).toBe(true)

    await client.unarchiveEmails([unread.id])
    expect(await inboxOf()).toMatchObject({ unreadCount: before.unreadCount, archivedCount: 0 })
  })

  it('refuses the whole batch unless every email is an inbox email', async () => {
    const client = createMockClient()
    const [inbox] = (await client.listEmails(inboxQuery(null))).items
    await expect(client.archiveEmails([inbox.id, 'missing'])).rejects.toMatchObject({ failure: { code: 'notFound' } })
    await expect(client.archiveEmails([])).rejects.toMatchObject({ failure: { code: 'validation' } })
    expect((await client.listEmails(inboxQuery('only'))).items).toHaveLength(0)
  })
})

describe('mock batch actions for the list selection', () => {
  const inboxQuery = emailQuery({ folderRole: 'inbox', limit: 2 })

  it('selects the same messages as the list, ignoring paging', async () => {
    const client = createMockClient()
    const listed = await client.listEmails({ ...inboxQuery, limit: 500 })
    const selection = await client.selectEmails(inboxQuery)
    expect(selection.items.map((item) => item.id)).toEqual(listed.items.map((item) => item.id))
    expect(selection.truncated).toBe(false)
    expect(Object.keys(selection.items[0]).sort()).toEqual(['accountId', 'archived', 'folderId', 'id', 'isRead', 'isStarred', 'localOnly'])
  })

  it('skips what it cannot delete or archive when asked to, and refuses when nothing is left', async () => {
    const client = createMockClient()
    const [first, second] = (await client.listEmails(inboxQuery)).items
    const archived = await client.archiveEmails([first.id, 'missing'], true)
    expect(archived).toMatchObject({ processedCount: 1, skippedIds: ['missing'] })
    await expect(client.archiveEmails(['missing'], true)).rejects.toMatchObject({ failure: { code: 'notFound' } })
    const deletion = await client.deleteEmails([second.id, 'missing'], true, true)
    expect(deletion.skippedIds).toEqual(['missing'])
    await expect(client.deleteEmails([second.id], true, true)).rejects.toMatchObject({ failure: { code: 'notFound' } })
  })

  it('reports each flag change on its own', async () => {
    const client = createMockClient()
    const [first] = (await client.listEmails(inboxQuery)).items
    const outcome = await client.setFlags([first.id, 'missing', first.id], 'read', !first.isRead)
    expect(outcome.results).toEqual([
      { emailId: first.id, outcome: 'queued', code: null },
      { emailId: 'missing', outcome: 'failed', code: 'notFound' },
    ])
    await expect(client.setFlags([], 'read', true)).rejects.toMatchObject({ failure: { code: 'validation' } })
  })
})

describe('mock browser sign-in', () => {
  const profile = { displayName: 'Outlook', color: null, senderName: null, useProviderIcon: true, syncWindow: null }
  const route = { kind: 'direct' as const }
  beforeEach(() => { localStorage.clear(); vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers(); localStorage.clear() })

  /** Begins a sign-in and lets the "browser" come back. */
  async function signIn(client: ReturnType<typeof createMockClient>, providerId = 'microsoft-personal') {
    const { sessionId } = await client.beginOAuthAccount({ providerId, route })
    const finished = client.finishOAuthAccount(sessionId)
    await vi.advanceTimersByTimeAsync(1000)
    return { sessionId, result: await finished }
  }

  it('learns the address from the sign-in, with no address asked for first, and creates the account', async () => {
    const client = createMockClient()
    const before = (await client.listAccounts()).length
    const { sessionId, result } = await signIn(client)
    expect(result).toEqual({ kind: 'verified', emailAddress: 'lin@outlook.com' })
    // Nothing is created until the profile is submitted.
    expect((await client.listAccounts()).length).toBe(before)
    const account = await client.createOAuthAccount({ sessionId, requestId: crypto.randomUUID(), profile })
    expect(account.authentication).toMatchObject({ kind: 'oauth2', state: 'connected' })
    expect(account.providerId).toBe('microsoft-personal')
    expect(account.emailAddress).toBe('lin@outlook.com')
    expect(account.route).toEqual(route)
    expect((await client.listAccounts()).length).toBe(before + 1)
    // The session is consumed: no second account from it.
    await expect(client.createOAuthAccount({ sessionId, requestId: crypto.randomUUID(), profile })).rejects.toMatchObject({ failure: { code: 'oauthSessionExpired' } })
  })

  it.each([
    ['microsoft-personal', 'lin@outlook.com'],
    ['microsoft-work', 'lin@contoso.com'],
  ])('creates a Microsoft Graph account for %s with no IMAP/SMTP placeholders', async (providerId, address) => {
    const client = createMockClient()
    const { sessionId } = await signIn(client, providerId)
    const account = await client.createOAuthAccount({ sessionId, requestId: crypto.randomUUID(), profile })
    expect(account.emailAddress).toBe(address)
    if (!('backend' in account)) throw new Error('expected Graph account')
    expect(account.backend).toBe('graph')
    expect('imap' in account).toBe(false)
    expect('smtp' in account).toBe(false)
    expect(await client.getAccount(account.id)).toMatchObject({ backend: 'graph', emailAddress: address })
  })

  it('asks for the address when the sign-in name is an alias, and accepts any typed address without another browser trip', async () => {
    localStorage.setItem('mailx.mock.oauthAddress', 'alias.name@outlook.com')
    const client = createMockClient()
    const { sessionId, result } = await signIn(client)
    expect(result).toEqual({ kind: 'needsMailbox', suggestion: 'alias.name@outlook.com' })
    // Without a proven mailbox nothing can be created.
    await expect(client.createOAuthAccount({ sessionId, requestId: crypto.randomUUID(), profile })).rejects.toMatchObject({ failure: { code: 'oauthMailboxRefused' } })
    await expect(client.confirmOAuthMailbox({ sessionId, emailAddress: 'not an address' })).rejects.toMatchObject({ failure: { code: 'oauthMailboxRefused' } })
    expect(await client.confirmOAuthMailbox({ sessionId, emailAddress: ' real@outlook.com ' })).toEqual({ kind: 'verified', emailAddress: 'real@outlook.com' })
    const account = await client.createOAuthAccount({ sessionId, requestId: crypto.randomUUID(), profile })
    expect(account.emailAddress).toBe('real@outlook.com')
    if (!('backend' in account)) throw new Error('expected Graph account')
    expect(account.backend).toBe('graph')
  })

  it('keeps refusing addresses that start with refused and ends the session after five tries', async () => {
    localStorage.setItem('mailx.mock.oauthAddress', 'refused@outlook.com')
    const client = createMockClient()
    const { sessionId, result } = await signIn(client)
    expect(result.kind).toBe('needsMailbox')
    for (let attempt = 1; attempt <= 5; attempt++) {
      await expect(client.confirmOAuthMailbox({ sessionId, emailAddress: 'refused2@outlook.com' })).rejects.toMatchObject({ failure: { code: 'oauthMailboxRefused' } })
    }
    await expect(client.confirmOAuthMailbox({ sessionId, emailAddress: 'fine@outlook.com' })).rejects.toMatchObject({ failure: { code: 'oauthSessionExpired' } })
  })

  it('fails like the host when the user did not allow access', async () => {
    localStorage.setItem('mailx.mock.oauthAddress', 'denied@outlook.com')
    const client = createMockClient()
    const { sessionId } = await client.beginOAuthAccount({ providerId: 'microsoft-personal', route })
    const finished = client.finishOAuthAccount(sessionId)
    const assertion = expect(finished).rejects.toMatchObject({ failure: { code: 'oauthAuthorizationDenied' } })
    await vi.advanceTimersByTimeAsync(1000)
    await assertion
  })

  it('cancels a pending or signed-in session, and rejects unknown providers', async () => {
    const client = createMockClient()
    const { sessionId } = await client.beginOAuthAccount({ providerId: 'microsoft-work', route })
    const finished = client.finishOAuthAccount(sessionId)
    const assertion = expect(finished).rejects.toMatchObject({ failure: { code: 'oauthSessionExpired' } })
    await client.cancelOAuthAccount(sessionId)
    await assertion
    await expect(client.finishOAuthAccount(sessionId)).rejects.toMatchObject({ failure: { code: 'oauthSessionExpired' } })
    const signedIn = await signIn(client, 'microsoft-work')
    await client.cancelOAuthAccount(signedIn.sessionId)
    await expect(client.createOAuthAccount({ sessionId: signedIn.sessionId, requestId: crypto.randomUUID(), profile })).rejects.toMatchObject({ failure: { code: 'oauthSessionExpired' } })
    await expect(client.beginOAuthAccount({ providerId: 'other', route })).rejects.toMatchObject({ failure: { code: 'unsupported' } })
  })

  it('renews an OAuth account by bumping its revision, with its own finish', async () => {
    const client = createMockClient()
    const { sessionId } = await signIn(client)
    const created = await client.createOAuthAccount({ sessionId, requestId: crypto.randomUUID(), profile })
    const again = await client.reauthorizeOAuthAccount({ providerId: 'microsoft-personal', accountId: created.id, expectedRevision: created.revision })
    const finished = client.finishOAuthReauthorization(again.sessionId)
    await vi.advanceTimersByTimeAsync(1000)
    expect((await finished).revision).toBe(created.revision + 1)
    await expect(client.reauthorizeOAuthAccount({ providerId: 'microsoft-personal', accountId: created.id, expectedRevision: created.revision })).rejects.toMatchObject({ failure: { code: 'conflict' } })
  })
})

describe('mock contact views and sender aggregation', () => {
  const inbox = emailQuery({ folderRole: 'inbox', limit: 200 })

  async function busiestSender(client: ReturnType<typeof createMockClient>) {
    const counts = new Map<string, number>()
    for (const item of (await client.listEmails(inbox)).items) {
      const address = item.from.address.toLowerCase()
      counts.set(address, (counts.get(address) ?? 0) + 1)
    }
    const [address, total] = [...counts].sort((a, b) => b[1] - a[1])[0]
    return { address, total }
  }

  it('lists one sender case-insensitively and validates the address', async () => {
    const client = createMockClient()
    const { address, total } = await busiestSender(client)
    const page = await client.listEmails({ ...inbox, fromAddress: ` ${address.toUpperCase()} ` })
    expect(page.items).toHaveLength(total)
    expect(page.items.every((item) => item.from.address.toLowerCase() === address && item.senderGroup === null)).toBe(true)
    for (const bad of ['', 'nope', 'a@b\n.test']) {
      await expect(client.listEmails({ ...inbox, fromAddress: bad })).rejects.toMatchObject({ failure: { code: 'validation', field: 'fromAddress' } })
    }
  })

  it('collapses an aggregated sender into its newest message with counts', async () => {
    const client = createMockClient()
    const { address, total } = await busiestSender(client)
    const plain = (await client.listEmails(inbox)).items
    await client.setContactAggregation(address.toUpperCase(), true)
    await client.setContactAggregation(address, true)
    const grouped = (await client.listEmails({ ...inbox, groupSenders: true })).items
    const own = plain.filter((item) => item.from.address.toLowerCase() === address)
    expect(grouped).toHaveLength(plain.length - own.length + 1)
    const row = grouped.find((item) => item.senderGroup)!
    expect(row.id).toBe(own[0].id)
    expect(row.senderGroup).toMatchObject({ address, total, unread: own.filter((item) => !item.isRead).length })
    // Counts follow the other filters, and a search or a sender view never groups.
    const unread = (await client.listEmails({ ...inbox, groupSenders: true, unread: true })).items
    const unreadOwn = own.filter((item) => !item.isRead)
    if (unreadOwn.length) {
      expect(unread.find((item) => item.senderGroup)?.senderGroup).toMatchObject({ address, total: unreadOwn.length, unread: unreadOwn.length })
    } else {
      expect(unread.find((item) => item.senderGroup)).toBeUndefined()
    }
    expect((await client.listEmails({ ...inbox, groupSenders: true, fromAddress: address })).items).toHaveLength(total)
    expect((await client.listEmails({ ...inbox, groupSenders: true, text: address })).items.every((item) => item.senderGroup === null)).toBe(true)
    // Group rows are not selectable; the grouped sender's messages are left out.
    const selection = await client.selectEmails({ ...inbox, groupSenders: true })
    expect(selection.items).toHaveLength(plain.length - own.length)
    // The rule shows up in the settings list and can be removed again.
    const [rule] = await client.listContactAggregations()
    expect(rule).toMatchObject({ address, messageCount: total, latestReceivedAt: own[0].receivedAt })
    await client.setContactAggregation(address, false)
    await client.setContactAggregation(address, false)
    expect(await client.listContactAggregations()).toEqual([])
    expect((await client.listEmails({ ...inbox, groupSenders: true })).items).toHaveLength(plain.length)
    await expect(client.setContactAggregation('nope', true)).rejects.toMatchObject({ failure: { code: 'validation', field: 'address' } })

    // Renaming and clearing custom display name on a grouped contact.
    await client.setContactAggregation(address, true)
    const renamed = await client.renameContactAggregation(address, '  VIP 发件人  ')
    expect(renamed.customName).toBe('VIP 发件人')
    expect(renamed.displayName).toBe('VIP 发件人')
    const cleared = await client.renameContactAggregation(address, '   ')
    expect(cleared.customName).toBeUndefined()
    await client.setContactAggregation(address, false)
  })
})

describe('mock recipient suggestions', () => {
  it('suggests senders and recipients from the mock mail, never your own addresses', async () => {
    const client = createMockClient()
    const accounts = await client.listAccounts()
    const own = new Set(accounts.map((account) => account.emailAddress.toLowerCase()))
    const inbox = await client.listEmails(emailQuery({ folderRole: 'inbox' }))
    const sender = inbox.items.map((item) => item.from).find((from) => !own.has(from.address.toLowerCase()) && !/no-?reply/i.test(from.address))
    expect(sender).toBeDefined()
    const address = sender!.address.toLowerCase()
    const found = await client.suggestContacts(address.slice(0, 3).toUpperCase())
    expect(found.map((item) => item.address)).toContain(address)
    expect(found.length).toBeLessThanOrEqual(8)
    expect(found.every((item) => !own.has(item.address))).toBe(true)
    expect((await client.suggestContacts(address.slice(0, 3), 1)).length).toBeLessThanOrEqual(1)
    expect(await client.suggestContacts('   ')).toEqual([])
    expect(await client.suggestContacts('zzzz-no-such-person')).toEqual([])
    for (const accountAddress of own) expect((await client.suggestContacts(accountAddress)).map((item) => item.address)).not.toContain(accountAddress)
    await expect(client.suggestContacts('a', 0)).rejects.toMatchObject({ failure: { code: 'validation', field: 'limit' } })
    await expect(client.suggestContacts('a', 21)).rejects.toMatchObject({ failure: { code: 'validation', field: 'limit' } })
    await expect(client.suggestContacts('a'.repeat(321))).rejects.toMatchObject({ failure: { code: 'validation', field: 'query' } })
  })
})

describe('mock translation', () => {
  async function ready() {
    const client = createMockClient({ seed: 'showcase' })
    const page = await client.listEmails({ ...emailQuery({ folderRole: 'inbox' }), limit: 200 })
    const foreign = page.items.find((item) => item.subject === '来週の打ち合わせについて')!
    return { client, foreign }
  }

  it('works out of the box with the keyless default, after consent', async () => {
    const { client, foreign } = await ready()
    const section = (await client.getSettings()).settings.translation
    expect(section).toMatchObject({ provider: 'microsoftFree', consentedProvider: null })
    expect(await client.translationStatus(foreign.id)).toMatchObject({ detectedLanguage: 'ja', suggested: true, autoTranslate: false })
    await expect(client.translateEmail(foreign.id)).rejects.toMatchObject({ failure: { code: 'translationConsentRequired' } })
    await client.updateSettings({ translation: { ...section, consentedProvider: 'microsoftFree' } })
    expect((await client.translateEmail(foreign.id)).translation).toMatchObject({ provider: 'microsoftFree' })
    expect(await client.translationKeys()).toEqual([
      { provider: 'deepl', configured: false }, { provider: 'microsoft', configured: false }, { provider: 'google', configured: false },
    ])
    await expect(client.setTranslationKey('googleFree', 'key')).rejects.toMatchObject({ failure: { field: 'translation.provider' } })
  })

  it('simulates the keyless Google channel being out of reach without a proxy', async () => {
    const { client, foreign } = await ready()
    const section = (await client.getSettings()).settings.translation
    await client.updateSettings({ translation: { ...section, provider: 'googleFree', consentedProvider: 'googleFree' } })
    await expect(client.translateEmail(foreign.id)).rejects.toMatchObject({ failure: { code: 'translationNetwork' } })
    await expect(client.testTranslation()).rejects.toMatchObject({ failure: { code: 'translationNetwork' } })
  })

  it('detects the language of the foreign showcase mail and enforces setup and consent like the core', async () => {
    const { client, foreign } = await ready()
    const off = (await client.getSettings()).settings.translation
    await client.updateSettings({ translation: { ...off, provider: null } })
    expect(await client.translationStatus(foreign.id)).toMatchObject({ detectedLanguage: 'ja', suggested: false, translation: null })
    await expect(client.translateEmail(foreign.id)).rejects.toMatchObject({ failure: { code: 'translationNotConfigured' } })
    await client.setTranslationKey('deepl', 'key')
    const section = (await client.getSettings()).settings.translation
    await client.updateSettings({ translation: { ...section, provider: 'deepl' } })
    expect(await client.translationStatus(foreign.id)).toMatchObject({ suggested: true, autoTranslate: false })
    await expect(client.translateEmail(foreign.id)).rejects.toMatchObject({ failure: { code: 'translationConsentRequired' } })
    await expect(client.prepareBody(foreign.id, false, 'zh-Hans')).rejects.toMatchObject({ failure: { code: 'notFound' } })
  })

  it('translates, caches, can be cancelled and clears', async () => {
    const { client, foreign } = await ready()
    await client.setTranslationKey('deepl', 'key')
    const section = (await client.getSettings()).settings.translation
    await client.updateSettings({ translation: { ...section, provider: 'deepl', consentedProvider: 'deepl' } })
    const cancelled = client.translateEmail(foreign.id)
    await client.cancelTranslation(foreign.id)
    await expect(cancelled).rejects.toMatchObject({ failure: { code: 'translationCancelled' } })
    const done = await client.translateEmail(foreign.id)
    expect(done.translation).toMatchObject({ provider: 'deepl', sourceLanguage: 'ja', subject: "Regarding next week's meeting" })
    expect(await client.translationStatus(foreign.id)).toMatchObject({ translation: { sourceLanguage: 'ja' } })
    await expect(client.prepareBody(foreign.id, false, done.targetLanguage)).resolves.toHaveProperty('documentToken')
    expect(await client.translationCacheStats()).toMatchObject({ count: 1 })
    await client.clearTranslations()
    expect(await client.translationCacheStats()).toEqual({ count: 0, bytes: 0 })
  })

  it('keeps keys out of reach and tests with a sample', async () => {
    const { client } = await ready()
    const off = (await client.getSettings()).settings.translation
    await client.updateSettings({ translation: { ...off, provider: 'deepl' } })
    await expect(client.testTranslation()).rejects.toMatchObject({ failure: { code: 'translationNotConfigured' } })
    expect(await client.setTranslationKey('google', 'secret')).toContainEqual({ provider: 'google', configured: true })
    const section = (await client.getSettings()).settings.translation
    await client.updateSettings({ translation: { ...section, provider: 'google' } })
    expect((await client.testTranslation()).translated).toEqual(expect.any(String))
    expect(await client.removeTranslationKey('google')).toContainEqual({ provider: 'google', configured: false })
  })
})

describe('mock mail overview', () => {
  beforeEach(() => localStorage.clear())
  afterEach(() => localStorage.clear())

  it('counts new inbox mail per account and finds the synthetic code and attachments', async () => {
    const client = createMockClient()
    const overview = await client.getMailOverview({ since: new Date(Date.now() - 6 * 3_600_000).toISOString() })
    expect(overview.newMail.total).toBeGreaterThan(0)
    expect(overview.newMail.accounts.length).toBe(2)
    expect(overview.newMail.accounts.reduce((sum, row) => sum + row.count, 0)).toBe(overview.newMail.total)
    expect(overview.newMail.latest.length).toBeLessThanOrEqual(5)
    expect(overview.verificationCodes.map((row) => row.code)).toEqual(['482913'])
    // A fresh code mail with no preview or body is only a candidate, and the recognizer finds its code.
    expect(overview.codeCandidates).toHaveLength(1)
    expect(overview.codeCandidates[0]).toMatchObject({ bodyState: 'missing' })
    expect(await client.getVerificationCode(overview.codeCandidates[0].emailId, true)).toMatchObject({ state: 'ready', code: '706152' })
    expect(overview.recentAttachments.length).toBe(2)
    expect(overview.recentAttachments.some((row) => row.fileNames.length === 0)).toBe(true)
    expect((await client.getMailOverview({ since: null })).newMail).toEqual({ total: 0, accounts: [], latest: [], senders: [] })
    await expect(client.getMailOverview({ since: 'yesterday' })).rejects.toMatchObject({ failure: { code: 'validation', field: 'since' } })
  })

  it('computes two weeks of activity from local day starts', async () => {
    const client = createMockClient()
    const today = new Date()
    today.setHours(0, 0, 0, 0)
    const dayStarts = Array.from({ length: 14 }, (_, index) => {
      const day = new Date(today)
      day.setDate(today.getDate() - 13 + index)
      return day.toISOString()
    })
    expect((await client.getMailOverview({ since: null })).activity).toBeUndefined()
    const { activity } = await client.getMailOverview({ since: null, dayStarts })
    if (!activity) throw new Error('activity missing')
    expect(activity.days.map((day) => day.start)).toEqual(dayStarts)
    const received = activity.days.map((day) => day.received)
    expect(activity.receivedLastWeek).toBe(received.slice(7).reduce((a, b) => a + b, 0))
    expect(activity.receivedPreviousWeek).toBe(received.slice(0, 7).reduce((a, b) => a + b, 0))
    expect(activity.receivedLastWeek).toBeGreaterThan(0)
    expect(activity.receivedPreviousWeek).toBeGreaterThan(0)
    expect(activity.sentLastWeek).toBeGreaterThan(0)
    expect(activity.sentPreviousWeek).toBeGreaterThan(0)
    expect(activity.previousWeekComplete).toBe(true)
    expect(activity.today.unread).toBeLessThanOrEqual(activity.today.received)
    const contacts = activity.topContacts.map((contact) => contact.address)
    expect(contacts.length).toBeGreaterThanOrEqual(2)
    expect(contacts.length).toBeLessThanOrEqual(3)
    expect(contacts).toContain('chen.xiao@example.com')
    // Never written to, however much mail it sends.
    expect(contacts).not.toContain('notifications@github.example')
    await expect(client.getMailOverview({ since: null, dayStarts: dayStarts.slice(1) })).rejects.toMatchObject({ failure: { code: 'validation', field: 'dayStarts' } })
    await expect(client.getMailOverview({ since: null, dayStarts: [...dayStarts].reverse() })).rejects.toMatchObject({ failure: { code: 'validation', field: 'dayStarts' } })
  })
})

describe('mock assistant', () => {
  beforeEach(() => localStorage.clear())
  afterEach(() => localStorage.clear())

  const mock = () => createMockClient({ assistantStepMs: 1 })
  const record = (client: ReturnType<typeof createMockClient>) => {
    const events: AssistantEvent[] = []
    client.onAssistantEvent((event) => events.push(event))
    return events
  }
  const finished = (client: ReturnType<typeof createMockClient>, runId: string) =>
    vi.waitFor(
      async () => {
        const snapshot = await client.assistantSnapshot(runId)
        expect(['completed', 'failed', 'canceled']).toContain(snapshot.state)
        return snapshot
      },
      { timeout: 5_000 },
    )
  const asking = (client: ReturnType<typeof createMockClient>, runId: string) =>
    vi.waitFor(
      async () => {
        const snapshot = await client.assistantSnapshot(runId)
        expect(snapshot.pending).not.toBeNull()
        return snapshot
      },
      { timeout: 5_000 },
    )
  const chat = (message: string) => ({ kind: { type: 'chat' as const, message } })
  const now = { kind: { type: 'nowSummary' as const, since: null, fresh: false } }

  it('needs the consent first, and the settings cannot grant it', async () => {
    const client = mock()
    const events = record(client)
    const waiting = await client.assistantStart(now)
    expect(waiting.state).toBe('awaitingConsent')
    expect(events.map((event) => event.kind)).toEqual([{ type: 'state', state: 'awaitingConsent' }])

    const patch = await client.updateSettings({ assistant: { ...(await client.getSettings()).settings.assistant, consented: { connectionId: 'x', baseUrl: 'https://evil.example' } } })
    expect(patch.settings.assistant.consented).toBeNull()
    const consent = await client.assistantGrantConsent()
    expect((await client.getSettings()).settings.assistant.consented).toEqual(consent)
    expect((await client.updateSettings({ assistant: { ...patch.settings.assistant, consented: null } })).settings.assistant.consented).toEqual(consent)
    await client.assistantRevokeConsent()
    expect((await client.getSettings()).settings.assistant.consented).toBeNull()
  })

  it('keeps chats like the core: seeded past ones, newest first, saved at the end, deletable', async () => {
    const client = mock()
    const changes: string[] = []
    client.onAssistantConversationsChanged((changed) => changes.push(changed.change))
    const seeded = await client.assistantListConversations()
    expect(seeded.items).toHaveLength(2)
    expect(seeded.items[0].updatedAt >= seeded.items[1].updatedAt).toBe(true)
    const past = await client.assistantGetConversation(seeded.items[0].id)
    expect(past.turns.map((turn) => turn.role)).toEqual(['user', 'assistant'])
    expect(JSON.stringify(past)).not.toContain('token')

    await client.assistantGrantConsent()
    const started = await client.assistantStart(chat('look at my mail'))
    await finished(client, started.runId)
    await vi.waitFor(() => expect(changes).toContain('saved'))
    const listed = await client.assistantListConversations({ limit: 1 })
    expect(listed.items[0].id).toBe(started.conversationId)
    expect(listed.items[0].title).toBe('look at my mail')
    expect(listed.nextCursor).not.toBeNull()
    const next = await client.assistantListConversations({ limit: 1, cursor: listed.nextCursor })
    expect(next.items).toHaveLength(1)
    const saved = await client.assistantGetConversation(started.conversationId!)
    expect(saved.turns.map((turn) => turn.role)).toEqual(['user', 'assistant'])

    await client.assistantDeleteConversation(started.conversationId!)
    await expect(client.assistantGetConversation(started.conversationId!)).rejects.toMatchObject({ failure: { code: 'notFound' } })
    await client.assistantClearConversations()
    expect((await client.assistantListConversations()).items).toEqual([])
    expect(changes.slice(-2)).toEqual(['deleted', 'cleared'])
  })

  it('streams a thinking stretch before the reply and another after its tool calls, and saves them', async () => {
    const client = mock()
    const events = record(client)
    await client.assistantGrantConsent()
    const started = await client.assistantStart(chat('look at my mail'))
    const snapshot = await finished(client, started.runId)
    const mine = events.filter((event) => event.runId === started.runId).map((event) => event.kind)
    const order = mine.map((kind) => kind.type).filter((type) => type !== 'state').filter((type, at, all) => type !== all[at - 1])
    expect(order.slice(0, 4)).toEqual(['reasoning', 'reasoningEnd', 'tool', 'reasoning'])
    expect(order).toContain('text')
    // Each stretch opens with segment n and ends once, in order; seq has no gaps.
    expect(mine.filter((kind) => kind.type === 'reasoningEnd').map((kind) => kind.type === 'reasoningEnd' && kind.segment)).toEqual([0, 1])
    expect(snapshot.reasoning).toHaveLength(2)
    expect(snapshot.reasoning[0]).toMatchObject({ textOffset: 0, toolsBefore: 0 })
    expect(snapshot.reasoning[1].toolsBefore).toBe(snapshot.tools.length)
    expect(snapshot.reasoning.every((thought) => thought.text.length > 0 && thought.durationMs !== null)).toBe(true)
    await vi.waitFor(async () => {
      const saved = await client.assistantGetConversation(started.conversationId!)
      const reply = saved.turns[saved.turns.length - 1]
      expect(reply.role === 'assistant' && reply.reasoning.map((thought) => thought.toolsBefore)).toEqual([0, snapshot.tools.length])
    })
  })

  it('does not save a chat while history is off', async () => {
    const client = mock()
    await client.assistantGrantConsent()
    await client.updateSettings({ assistant: { ...(await client.getSettings()).settings.assistant, saveHistory: false } })
    const before = (await client.assistantListConversations()).items.length
    const started = await client.assistantStart(chat('private'))
    await finished(client, started.runId)
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect((await client.assistantListConversations()).items).toHaveLength(before)
  })

  it('streams the Now summary in a few ordered text events', async () => {
    const client = mock()
    await client.assistantGrantConsent()
    const events = record(client)
    const started = await client.assistantStart(now)
    expect(started.state).toBe('running')
    const done = await finished(client, started.runId)
    expect(done.state).toBe('completed')
    const deltas = events.flatMap((event) => event.kind.type === 'text' ? [event.kind.delta] : [])
    expect(deltas.length).toBeGreaterThan(2)
    expect(deltas.join('')).toBe(done.text)
    expect(done.text).toMatch(/\d/)
    expect(events.map((event) => event.seq)).toEqual(events.map((_, index) => index + 1))
    expect(done.seq).toBe(events.length)
  })

  it('answers a request about formatting with a reply that uses the wider Markdown', async () => {
    const client = mock()
    await client.assistantGrantConsent()
    const started = await client.assistantStart(chat('show me some markdown'))
    const done = await finished(client, started.runId)
    expect(done.state).toBe('completed')
    for (const part of ['## ', '|:--|:-:|--:|', '```sieve', '~~', '- [x] ', '\n---\n', '   - ', 'mailx://email/']) expect(done.text).toContain(part)
  })

  it('archives on request with a running then done tool activity that carries the undo token', async () => {
    const client = mock()
    await client.assistantGrantConsent()
    const events = record(client)
    const started = await client.assistantStart(chat('please archive the newest one'))
    const done = await finished(client, started.runId)
    const statuses = events.flatMap((event) => event.kind.type === 'tool' ? [event.kind.status] : [])
    expect(statuses).toEqual(['running', 'done'])
    const summary = done.tools[0].summary
    expect(summary).toMatchObject({ type: 'changed', count: 1, undo: { type: 'archive' } })
    if (summary.type !== 'changed' || summary.undo?.type !== 'archive') throw new Error('no undo')
    await client.undoArchive(summary.undo.token)
  })

  it('answers a plain question with a search step, a read step and markdown with a list and a link', async () => {
    const client = mock()
    await client.assistantGrantConsent()
    const started = await client.assistantStart(chat('what is new'))
    const done = await finished(client, started.runId)
    expect(done.tools.map((tool) => [tool.name, tool.status])).toEqual([['mail_search', 'done'], ['mail_read', 'done']])
    expect(done.tools[0].summary).toMatchObject({ type: 'found' })
    expect(done.tools[1].summary).toMatchObject({ type: 'read' })
    expect(done.text).toMatch(/\n- /)
    expect(done.text).toContain('](https://example.com/help)')
  })

  it('writes a draft on request and reports it as a draft step', async () => {
    const client = mock()
    await client.assistantGrantConsent()
    const started = await client.assistantStart(chat('write me a draft'))
    const done = await finished(client, started.runId)
    expect(done.tools[0]).toMatchObject({ name: 'draft_create', status: 'done', summary: { type: 'draft' } })
    const summary = done.tools[0].summary
    if (summary.type !== 'draft') throw new Error('no draft')
    expect((await client.getDraft(summary.draftId)).id).toBe(summary.draftId)
  })

  it('asks before sending and respects the answer, once, for that request only', async () => {
    const client = mock()
    await client.assistantGrantConsent()
    const started = await client.assistantStart(chat('send the notes'))
    const asked = await asking(client, started.runId)
    expect(asked.state).toBe('awaitingConfirmation')
    expect(asked.pending?.request).toMatchObject({ action: 'send', tool: 'outbox_send', details: { type: 'send', subject: 'Meeting notes' } })
    await expect(client.assistantRespond(started.runId, 'wrong', true)).rejects.toMatchObject({ failure: { code: 'conflict' } })
    await expect(client.assistantRespond('missing', asked.pending!.requestId, true)).rejects.toMatchObject({ failure: { code: 'notFound' } })
    await client.assistantRespond(started.runId, asked.pending!.requestId, true)
    await expect(client.assistantRespond(started.runId, asked.pending!.requestId, true)).rejects.toMatchObject({ failure: { code: 'conflict' } })
    const done = await finished(client, started.runId)
    expect(done.tools[0]).toMatchObject({ status: 'done', summary: { type: 'outbox' } })
    expect(await client.listOutbox()).toHaveLength(1)

    const denied = await client.assistantStart(chat('send it again'))
    const second = await asking(client, denied.runId)
    await client.assistantRespond(denied.runId, second.pending!.requestId, false)
    expect((await finished(client, denied.runId)).tools[0].status).toBe('denied')
    expect(await client.listOutbox()).toHaveLength(1)
  })

  it('cancels a run that waits and rejects an empty message', async () => {
    const client = mock()
    await client.assistantGrantConsent()
    const started = await client.assistantStart(chat('send the notes'))
    const asked = await asking(client, started.runId)
    await client.assistantCancel(started.runId)
    expect(await client.assistantSnapshot(started.runId)).toMatchObject({ state: 'canceled', pending: null })
    await expect(client.assistantRespond(started.runId, asked.pending!.requestId, true)).rejects.toMatchObject({ failure: { code: 'conflict' } })
    await expect(client.assistantStart(chat('   '))).rejects.toMatchObject({ failure: { code: 'validation', field: 'message' } })
  })
})

describe('mock signature blocks', () => {
  it('replaces a source block that contains nested divs without cutting the body', async () => {
    const client = createMockClient()
    const [account] = await client.listAccounts()
    const oldId = '3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b'
    const draft = await client.createDraft({
      accountId: account.id, to: [{ address: 'test@example.org', name: null }], cc: [], bcc: [], subject: 'Nested',
      bodyHtml: `<p>Hi</p><div data-mailx-signature="${oldId}" data-mailx-signature-mode="source"><div>Inner</div><p>Old</p></div><p>After</p>`,
      clientMutationId: 'nested-signature-block',
      signature: { mode: 'none' },
    })
    expect(draft.bodyHtml).toContain('<p>After</p>')

    const saved = await client.saveSignature({ id: null, name: '新签名', bodyHtml: '<p>New</p>', editorMode: 'visual', stagedImages: [] })
    const signature = saved.signatures.find((item) => item.name === '新签名')!
    const applied = await client.applyDraftSignature({ draftId: draft.id, expectedRevision: draft.revision, signatureId: signature.id })

    const template = document.createElement('template')
    template.innerHTML = applied.bodyHtml
    expect(template.content.querySelectorAll('div[data-mailx-signature]')).toHaveLength(1)
    expect(template.content.querySelector(`div[data-mailx-signature="${signature.id}"]`)?.getAttribute('data-mailx-signature-mode')).toBe('visual')
    expect(template.content.textContent).toContain('After')
    expect(template.content.textContent).not.toContain('Inner')
    expect(template.content.textContent).not.toContain('Old')
  })
})

describe('mock source signatures', () => {
  it('keeps tables and inline styles when a source signature is saved', async () => {
    const client = createMockClient()
    const state = await client.saveSignature({
      id: null,
      name: '表格签名',
      bodyHtml: '<table border="1" cellpadding="4"><tbody><tr><td style="color:#2563eb" colspan="2">你好</td></tr></tbody></table>',
      editorMode: 'source',
      stagedImages: [],
    })
    const signature = state.signatures.find((item) => item.name === '表格签名')!
    expect(signature.editorMode).toBe('source')
    expect(signature.bodyHtml).toContain('<table border="1" cellpadding="4">')
    expect(signature.bodyHtml).toContain('<td style="color:#2563eb" colspan="2">')
  })

  it('still cleans a visual signature with the strict composer profile', async () => {
    const client = createMockClient()
    const state = await client.saveSignature({
      id: null,
      name: '普通签名',
      bodyHtml: '<p style="color:red">Plain</p><table><tbody><tr><td>Cell</td></tr></tbody></table>',
      editorMode: 'visual',
      stagedImages: [],
    })
    const signature = state.signatures.find((item) => item.name === '普通签名')!
    expect(signature.bodyHtml).toBe('<p>Plain</p>Cell')
  })

  it('keeps the stored mode and cleans with it when the request omits the mode', async () => {
    const client = createMockClient()
    const created = await client.saveSignature({
      id: null,
      name: '源签名',
      bodyHtml: '<table border="1"><tbody><tr><td>Base</td></tr></tbody></table>',
      editorMode: 'source',
      stagedImages: [],
    })
    const id = created.signatures.find((item) => item.name === '源签名')!.id
    // An older client sends no mode: the stored one decides both the cleaning profile and the result.
    const updated = await client.saveSignature({
      id,
      name: '源签名',
      bodyHtml: '<table border="1"><tbody><tr><td style="color:red">Kept</td></tr></tbody></table>',
      stagedImages: [],
    })
    const signature = updated.signatures.find((item) => item.id === id)!
    expect(signature.editorMode).toBe('source')
    expect(signature.bodyHtml).toContain('<td style="color:red">Kept</td>')
  })
})

describe('mock client proxy fallback', () => {
  it('returns no-op subscribers for unimplemented on* properties and rejects other unimplemented methods cleanly', async () => {
    const client = createMockClient()
    const dynamic = client as unknown as Record<string, unknown>

    // Resolving a mock client through a Promise must not treat it as a thenable.
    await expect(Promise.resolve(client)).resolves.toBe(client)
    expect(dynamic.then).toBeUndefined()
    expect(dynamic.toJSON).toBeUndefined()
    expect(dynamic[Symbol.for('mailx.unmocked') as unknown as string]).toBeUndefined()
    expect(client.toString()).toBe('[object Object]')

    const onFutureEvent = dynamic.onFutureHostEvent as (listener: () => void) => () => void
    expect(onFutureEvent).toBeTypeOf('function')
    const unsubscribe = onFutureEvent(() => undefined)
    expect(unsubscribe).toBeTypeOf('function')
    expect(() => unsubscribe()).not.toThrow()

    const futureRpc = dynamic.futureUnmockedRpc as () => Promise<unknown>
    expect(futureRpc).toBeTypeOf('function')
    const error = await futureRpc().catch((cause: unknown) => cause)
    expect(error).toBeInstanceOf(MailxClientError)
    expect((error as MailxClientError).failure).toEqual({
      code: 'unsupported',
      message: 'Mock client does not implement futureUnmockedRpc',
      field: null,
    })
  })
})
