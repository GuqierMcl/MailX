import { afterEach, expect, it, vi } from 'vitest'
import { emailQuery } from '@/features/mail/format'
import { createMockClient } from './mock-client'
import { pickRecipientIdentity, resolveSenderIdentity } from './sender-identities'

const content = { to: [{ name: null, address: 'friend@outside.test' }], cc: [], bcc: [], subject: 'Test', bodyHtml: '<p>Hello</p>' }

afterEach(() => vi.useRealTimers())

it('validates partial primary edits and freezes deduplicated envelope-only Bcc', async () => {
  vi.useFakeTimers()
  const client = createMockClient()
  const [{ id: accountId }] = await client.listAccounts()
  const updated = vi.fn()
  client.onIdentitiesChanged(updated)
  const bcc = ['Friend@Outside.test', 'archive@outside.test']
  await client.saveIdentityPrimary({ accountId, replyTo: ' reply@test ', bcc: [...bcc, 'ARCHIVE@outside.test'] })
  const rows = await client.saveIdentityPrimary({ accountId, replyTo: null })
  expect(rows[0]).toMatchObject({ replyTo: null, bcc })
  await expect(client.saveIdentityPrimary({ accountId, bcc: ['bad'] })).rejects.toMatchObject({ failure: { field: 'bcc' } })
  expect(updated).toHaveBeenCalledTimes(2)
  const draft = await client.createDraft({ ...content, accountId, clientMutationId: 'create' })
  const queued = await client.queueSend({ draftId: draft.id, expectedRevision: 1, clientMutationId: 'send' })
  expect(queued).toMatchObject({ recipients: ['friend@outside.test'], recipientCount: 1 })
  expect((await client.getDraft(draft.id)).bcc).toEqual([])
  await client.saveIdentityPrimary({ accountId, bcc: [] })
  expect((await client.getOutbox(queued.id)).recipientCount).toBe(1)
})

it('chooses the concrete owner before wildcard owners and rechecks a frozen wildcard sender', async () => {
  vi.useFakeTimers()
  const client = createMockClient()
  const [first, second] = await client.listAccounts()
  const wildcard = { accountId: first.id, address: '*@team.test', bcc: ['archive@test'] }
  const configured = await client.saveIdentity(wildcard)
  const alias = configured.find((identity) => identity.isWildcard)!
  await expect(client.setDefaultIdentity({ accountId: first.id, identityId: alias.id })).rejects.toMatchObject({ failure: { field: 'identityId' } })
  const senderAddress = 'Sales@Team.test'
  const create = (clientMutationId: string) => client.createDraft({ ...content, accountId: null, senderAddress, clientMutationId })
  const draft = await create('first')
  expect(draft).toMatchObject({ accountId: first.id, senderAddress })
  await client.saveIdentity({ ...wildcard, accountId: second.id })
  await expect(create('ambiguous')).rejects.toMatchObject({ failure: { field: 'senderAddress' } })
  await client.saveIdentity({ accountId: second.id, address: senderAddress })
  expect((await create('exact')).accountId).toBe(second.id)
  const queued = await client.queueSend({ draftId: draft.id, expectedRevision: 1, clientMutationId: 'send' })
  expect(queued).toMatchObject({ senderEmailAddress: senderAddress, recipientCount: 1 })
  await client.deleteIdentity(alias.id!)
  await vi.advanceTimersByTimeAsync(1000)
  expect(await client.getOutbox(queued.id)).toMatchObject({ state: 'failed', error: { reason: 'accountChanged' } })
  await expect(client.updateDraft({ ...content, id: draft.id, accountId: first.id, senderAddress, expectedRevision: 1 })).resolves.toMatchObject({ senderAddress })
})

it('matches concrete, tagged and wildcard recipients for the reader and replies', async () => {
  const client = createMockClient()
  const [account] = await client.listAccounts()
  const configure = (address: string) => client.saveIdentity({ accountId: account.id, address })
  const rows = await configure('*@example.com')
  const email = await client.getEmail('mock-email-1')
  expect(email.receivedAs).toBeNull()
  expect(resolveSenderIdentity(rows, account.id, account.emailAddress)?.isPrimary).toBe(true)
  expect(pickRecipientIdentity(rows, account.id, ['Sales+tag@Example.com'])?.address).toBe('Sales@Example.com')
  const concrete = await configure('sales@example.com')
  expect(pickRecipientIdentity(concrete, account.id, ['Peer@example.com', 'SaleS+tag@Example.com'])?.address).toBe('SaleS@Example.com')

  const sent = (await client.listEmails({ ...emailQuery({ folderRole: 'sent' }), accountIds: [account.id] })).items
    .find((entry) => entry.localOnly && entry.to.total === 3)!
  const detail = await client.fetchBody(sent.id)
  expect(detail.receivedAs).toBe(detail.to[0].address)
  const reply = await client.createDraftFrom({ emailId: sent.id, kind: 'replyAll', senderAddress: detail.receivedAs!, clientMutationId: 'reply' })
  expect(reply.senderAddress).toBe(detail.to[0].address)
  expect(reply.to).toEqual(detail.to.slice(1))
})

it('uses exact literal-star aliases without authorizing other star addresses', async () => {
  const client = createMockClient()
  const [{ id }] = await client.listAccounts()
  const rows = await client.saveIdentity({ accountId: id, address: '*@test' })
  const legacy = rows.map((identity) => ({ ...identity, isWildcard: false }))
  expect(resolveSenderIdentity(legacy, id, '*@test')?.address).toBe('*@test')
  expect(resolveSenderIdentity(legacy, id, 'someone@test')).toBeUndefined()
  const exact = await client.saveIdentity({ accountId: id, address: 'a*b@test' })
  expect(resolveSenderIdentity(exact, id, 'A*B@test')?.isWildcard).toBe(false)
  expect(pickRecipientIdentity(exact, id, ['A*B+tag@test'])?.identity.address).toBe('a*b@test')
  expect(resolveSenderIdentity(exact, id, '*@test')).toBeUndefined()
  expect(resolveSenderIdentity(exact, id, 'another*sender@test')).toBeUndefined()
})

it('answers incoming colleagues and applies the selected alias signature before the quote', async () => {
  const client = createMockClient()
  const email = await client.getEmail('mock-email-1')
  const accountId = email.summary.accountId
  const image = await client.addSignatureImageBytes('logo.png', new Uint8Array([1, 2]))
  const signature = (await client.saveSignature({
    id: null, name: 'Sales', bodyHtml: `<p>Signature<img src="cid:${image.contentId}"></p>`, stagedImages: [image],
  })).signatures[0]
  const settings = { accountId, signature: { mode: 'specific' as const, signatureId: signature.id } }
  await client.saveIdentity({ ...settings, address: '*@example.com' })
  const reply = (senderAddress?: string) => client.createDraftFrom({
    emailId: email.summary.id, kind: 'replyAll', clientMutationId: crypto.randomUUID(), senderAddress,
  })
  expect(await reply()).toMatchObject({ senderAddress: null, to: [email.summary.from] })
  await client.saveIdentity({ ...settings, address: 'sales@example.com' })
  for (const address of ['sales@example.com', 'team@example.com']) {
    const draft = await reply(address)
    expect(draft.senderAddress).toBe(address)
    expect(draft.bodyHtml).toContain(`data-mailx-signature="${signature.id}"`)
    expect(draft.bodyHtml.indexOf('data-mailx-signature')).toBeLessThan(draft.bodyHtml.indexOf('<blockquote>'))
    expect(draft.attachments).toHaveLength(1)
    const [attachment] = draft.attachments
    expect(attachment.contentId).not.toBe(image.contentId)
    expect(draft.bodyHtml).toContain(`cid:${attachment.contentId}`)
    expect(new Uint8Array(await client.inlineImagePreview(draft.id, attachment.id))).toEqual(new Uint8Array([1, 2]))
  }
})

it('derives suggestions from synced Sent messages and remembers dismissals', async () => {
  const client = createMockClient()
  const [account] = await client.listAccounts()
  if (!('imap' in account)) throw new Error('fixture needs IMAP')
  await client.updateConnection({ accountId: account.id, expectedRevision: account.revision, connection: {
    emailAddress: 'changed@new.test', providerId: null, imap: account.imap, smtp: account.smtp,
    authentication: { kind: 'password', mode: 'shared', password: { action: 'keep' } }, route: { kind: 'direct' },
  } })
  const sent = await client.listEmails({ ...emailQuery({ folderRole: 'sent' }), accountIds: [account.id] })
  const synced = sent.items.filter((entry) => !entry.localOnly && entry.from.address === account.emailAddress)
  expect(synced.length).toBeGreaterThan(1)
  expect(await client.listIdentitySuggestions()).toContainEqual({
    accountId: account.id, address: account.emailAddress, count: synced.length, lastSentAt: synced[0].receivedAt,
  })
  const rows = await client.saveIdentity({ accountId: account.id, address: '*@example.com' })
  expect(await client.listIdentitySuggestions()).toEqual([])
  await client.deleteIdentity(rows.find((identity) => identity.isWildcard)!.id!)
  expect(await client.dismissIdentitySuggestion(account.id, account.emailAddress.toUpperCase())).toEqual([])
  expect(await client.listIdentitySuggestions()).toEqual([])
})
