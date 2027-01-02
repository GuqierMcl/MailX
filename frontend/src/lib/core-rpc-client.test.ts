import { describe, expect, it, vi } from 'vitest'
import { HOST_EVENTS, MailxClientError, createCoreRpcMethods, type RpcTransport } from './core-rpc-client'
import type { ConnectionInput } from '@/generated/accounts'
import { mockMissingRandomUUID, uuidV4Pattern } from '@/test/crypto'

function createMockTransport() {
  const call = vi.fn<(command: string, args?: Record<string, unknown>, signal?: AbortSignal) => Promise<unknown>>()
  const listeners = new Map<string, Set<(payload: unknown) => void>>()
  const subscribe = vi.fn<(event: string, listener: (payload: unknown) => void) => () => void>((event, listener) => {
    let set = listeners.get(event)
    if (!set) {
      set = new Set()
      listeners.set(event, set)
    }
    set.add(listener)
    return () => {
      set?.delete(listener)
    }
  })
  const transport: RpcTransport = {
    call: <T>(...params: [command: string, args?: Record<string, unknown>, signal?: AbortSignal]) =>
      call(...params) as Promise<T>,
    subscribe: <T>(event: string, listener: (payload: T) => void) =>
      subscribe(event, listener as (payload: unknown) => void),
  }
  const emit = (event: string, payload: unknown) => {
    listeners.get(event)?.forEach((fn) => fn(payload))
  }
  return { transport, call, subscribe, emit }
}

describe('createCoreRpcMethods', () => {
  it('preserves move and intent versions and a stable save request across retries', async () => {
    const { transport, call } = createMockTransport()
    const rpc = createCoreRpcMethods(transport)
    const batch = { accountId: 'a', batchId: 'b', version: '9007199254740993' }
    const original = { batch, emailId: 'e' }
    const save = { original, targetFolderId: 'folder', requestId: 'request' }
    const discard = { original, flag: 'seen', operation: '9007199254740995' }
    await rpc.moveBatches({ accountId: 'a', before: null })
    await rpc.moveDetails({ batch, after: null })
    await rpc.claimMoveNotice(batch)
    await rpc.recheckMove(original)
    await rpc.saveMoveOriginal(save)
    await rpc.saveMoveOriginal(save)
    await rpc.discardMoveFlag(discard)
    await rpc.clearMovePin(original)
    expect(call.mock.calls).toEqual([
      ['emails_move_batches', { request: { accountId: 'a', before: null } }],
      ['emails_move_details', { request: { batch, after: null } }],
      ['emails_claim_move_notice', { request: batch }],
      ['emails_recheck_move', { request: original }],
      ['emails_save_move_original', { request: save }],
      ['emails_save_move_original', { request: save }],
      ['emails_discard_move_flag', { request: discard }],
      ['emails_clear_move_pin', { request: original }],
    ])
  })

  it('delegates shared domain RPC methods cleanly over the supplied transport', async () => {
    const { transport, call } = createMockTransport()
    call.mockResolvedValue(undefined)
    const rpc = createCoreRpcMethods(transport)

    await rpc.listAccounts()
    await rpc.getAccount('acc-1')
    await rpc.listFolders('acc-1')
    await rpc.getEmailHeaderInsights('mail-1')
    await rpc.setFlag('mail-1', 'read', true)
    await rpc.archiveInboxCategory({ category: 'notifications', accountId: 'acc-1', focusedOnly: true })
    await rpc.migrateLocalArchives('acc-1')
    await rpc.migrateLocalArchives({ accountIds: ['acc-1', 'acc-2'] })
    await rpc.listSubscriptions({ accountId: 'acc-1' })
    await rpc.unsubscribeOneClick({ accountId: 'acc-1', senderAddress: 'digest@news.example.com', emailId: 'mail-1' })
    await rpc.setSubscriptionState({ accountId: 'acc-1', senderAddress: 'digest@news.example.com', state: 'unsubscribed', method: 'manualMarked' })
    await rpc.cleanupSubscriptions({ targets: [{ accountId: 'acc-1', senderAddress: 'digest@news.example.com' }], action: 'archive' })
    await rpc.listMailTags()
    await rpc.createMailTag({ name: 'To reply', color: '#d97706' })
    await rpc.updateMailTag({ id: 'tag-1', name: 'Follow up' })
    await rpc.deleteMailTag('tag-1')
    await rpc.reorderMailTags(['tag-2', 'tag-1'])
    await rpc.listMailCategories()
    await rpc.createMailCategory({ name: 'Research', icon: 'academic', color: '#7c3aed' })
    await rpc.updateMailCategory({ id: 'cat-1', name: 'Papers', foldInFocused: false })
    await rpc.deleteMailCategory('cat-1')
    await rpc.reorderMailCategories(['personal', 'cat-1', 'notifications'])
    await rpc.setEmailsCategory({ emailIds: ['mail-1'], category: 'cat-1' })
    await rpc.restoreEmailsCategory({ entries: [{ emailId: 'mail-1', category: null }] })
    await rpc.listMailRules()
    await rpc.upsertMailRule({
      id: null,
      name: 'Receipts',
      enabled: true,
      accountId: null,
      matchMode: 'all',
      conditions: [{ field: 'subject', op: 'contains', values: ['Invoice'] }],
      actions: {
        tagIds: ['tag-1'],
        skipInbox: true,
        moveToFolderId: null,
        markRead: false,
        markStarred: false,
        muteNotification: true,
        moveToTrash: false,
        setCategory: null,
      },
      stopProcessing: true,
    })
    await rpc.deleteMailRule('rule-1')
    await rpc.reorderMailRules(['rule-2', 'rule-1'])
    await rpc.previewMailRule({ ruleId: 'rule-1', draft: null, includeArchived: false })
    await rpc.runMailRule({ ruleId: 'rule-1', draft: null, includeArchived: true })
    await rpc.generateMailRuleDraft({ instruction: 'Mute GitHub mail' })
    await rpc.setEmailTags({ emailIds: ['mail-1'], addTagIds: ['tag-1'], removeTagIds: [] }, true)
    await rpc.setSenderRule('alice@example.com', true, false)
    await rpc.setSenderRule('news@example.com', false, false, { categoryOverride: 'newsletters', showInMainList: true })
    await rpc.suggestContacts('alice')
    await rpc.suggestContacts('alice', 5)
    await rpc.suggestContacts('team', 8, true)
    await rpc.listContacts()
    await rpc.mergeContacts({ targetId: 'c-1', sourceIds: ['c-2'], displayName: 'Alice', primaryAddress: 'alice@acme.io', company: 'Acme', title: 'CTO', phone: '', notes: '', isStarred: true })
    await rpc.importContactsCsv('Name,Email\nAlice,alice@acme.io\n')
    await rpc.exportContactsCsv(['c-1'])
    await rpc.listContactStats(['acc-1'])
    await rpc.listCorrespondentAttachments({ addresses: ['alice@acme.io'], accountIds: ['acc-1'], limit: 10 })
    await rpc.listOrganizationPeers({ addresses: ['alice@acme.io'], company: 'Acme', excludeContactId: 'c-1', limit: 6 })
    await rpc.getEmailContext({ emailId: 'mail-1', focusAddress: 'alice@acme.io' })
    await rpc.extractContactSignature(['alice@acme.io'])
    await rpc.extractContactSignatureAi(['alice@acme.io'])
    await rpc.setContactAutoSavePreference({ autoSaveContacts: true })
    await rpc.translateEmail('mail-1')
    await rpc.translateEmail('mail-1', 'en')
    await rpc.queueSend({ draftId: 'd-1', expectedRevision: 2, clientMutationId: 'm-1' })
    await rpc.resolveUnknown({ id: 'o-1', resolution: 'markSent', clientMutationId: 'c-1' })

    expect(call.mock.calls).toEqual([
      ['accounts_list'],
      ['accounts_get', { accountId: 'acc-1' }],
      ['folders_list', { accountId: 'acc-1' }],
      ['emails_header_insights', { emailId: 'mail-1' }],
      ['emails_set_flag', { emailId: 'mail-1', flag: 'read', wanted: true }],
      ['emails_archive_category', { category: 'notifications', accountId: 'acc-1', focusedOnly: true }],
      ['emails_migrate_local_archives', { accountId: 'acc-1' }],
      ['emails_migrate_local_archives', { accountIds: ['acc-1', 'acc-2'] }],
      ['subscriptions_list', { request: { accountId: 'acc-1' } }],
      ['subscriptions_unsubscribe_one_click', { request: { accountId: 'acc-1', senderAddress: 'digest@news.example.com', emailId: 'mail-1' } }],
      ['subscriptions_set_state', { request: { accountId: 'acc-1', senderAddress: 'digest@news.example.com', state: 'unsubscribed', method: 'manualMarked' } }],
      ['subscriptions_cleanup', { request: { targets: [{ accountId: 'acc-1', senderAddress: 'digest@news.example.com' }], action: 'archive' } }],
      ['tags_list'],
      ['tags_create', { request: { name: 'To reply', color: '#d97706' } }],
      ['tags_update', { request: { id: 'tag-1', name: 'Follow up' } }],
      ['tags_delete', { id: 'tag-1' }],
      ['tags_reorder', { request: { tagIds: ['tag-2', 'tag-1'] } }],
      ['categories_list'],
      ['categories_create', { request: { name: 'Research', icon: 'academic', color: '#7c3aed' } }],
      ['categories_update', { request: { id: 'cat-1', name: 'Papers', foldInFocused: false } }],
      ['categories_delete', { id: 'cat-1' }],
      ['categories_reorder', { request: { categoryIds: ['personal', 'cat-1', 'notifications'] } }],
      ['emails_set_category', { request: { emailIds: ['mail-1'], category: 'cat-1' } }],
      ['emails_restore_category', { request: { entries: [{ emailId: 'mail-1', category: null }] } }],
      ['rules_list'],
      ['rules_upsert', {
        request: {
          id: null,
          name: 'Receipts',
          enabled: true,
          accountId: null,
          matchMode: 'all',
          conditions: [{ field: 'subject', op: 'contains', values: ['Invoice'] }],
          actions: {
            tagIds: ['tag-1'],
            skipInbox: true,
            moveToFolderId: null,
            markRead: false,
            markStarred: false,
            muteNotification: true,
            moveToTrash: false,
            setCategory: null,
          },
          stopProcessing: true,
        },
      }],
      ['rules_delete', { id: 'rule-1' }],
      ['rules_reorder', { request: { ruleIds: ['rule-2', 'rule-1'] } }],
      ['rules_preview', { request: { ruleId: 'rule-1', draft: null, includeArchived: false } }],
      ['rules_run', { request: { ruleId: 'rule-1', draft: null, includeArchived: true } }],
      ['rules_ai_draft', { request: { instruction: 'Mute GitHub mail' } }],
      ['emails_set_tags', { emailIds: ['mail-1'], addTagIds: ['tag-1'], removeTagIds: [], partial: true }],
      ['contacts_set_sender_rule', { address: 'alice@example.com', isPriority: true, isBlocked: false }],
      ['contacts_set_sender_rule', { address: 'news@example.com', isPriority: false, isBlocked: false, categoryOverride: 'newsletters', showInMainList: true }],
      ['contacts_suggest', { query: 'alice' }],
      ['contacts_suggest', { query: 'alice', limit: 5 }],
      ['contacts_suggest', { query: 'team', limit: 8, includeGroups: true }],
      ['contacts_list'],
      ['contacts_merge', { request: { targetId: 'c-1', sourceIds: ['c-2'], displayName: 'Alice', primaryAddress: 'alice@acme.io', company: 'Acme', title: 'CTO', phone: '', notes: '', isStarred: true } }],
      ['contacts_import_csv', { csvText: 'Name,Email\nAlice,alice@acme.io\n' }],
      ['contacts_export_csv', { contactIds: ['c-1'] }],
      ['contacts_list_stats', { accountIds: ['acc-1'] }],
      ['contacts_list_attachments', { addresses: ['alice@acme.io'], accountIds: ['acc-1'], limit: 10 }],
      ['contacts_list_org_peers', { addresses: ['alice@acme.io'], company: 'Acme', excludeContactId: 'c-1', limit: 6 }],
      ['contacts_email_context', { emailId: 'mail-1', focusAddress: 'alice@acme.io' }],
      ['contacts_extract_signature', { addresses: ['alice@acme.io'] }],
      ['contacts_ai_extract_signature', { addresses: ['alice@acme.io'] }],
      ['contacts_set_auto_save_preference', { autoSaveContacts: true }],
      ['translation_translate', { emailId: 'mail-1' }],
      ['translation_translate', { emailId: 'mail-1', targetLanguage: 'en' }],
      ['outbox_queue_send', { draftId: 'd-1', expectedRevision: 2, clientMutationId: 'm-1' }],
      ['outbox_resolve_unknown', { id: 'o-1', choice: 'markSent', clientMutationId: 'c-1' }],
    ])
  })

  it('forwards scheduledAt and openpgp protection options in queueSend without adding absent fields', async () => {
    const { transport, call } = createMockTransport()
    call.mockResolvedValue(undefined)
    const rpc = createCoreRpcMethods(transport)

    await rpc.queueSend({ draftId: 'd-1', expectedRevision: 1, clientMutationId: 'm-1' })
    await rpc.queueSend({
      draftId: 'd-1',
      expectedRevision: 1,
      clientMutationId: 'm-2',
      scheduledAt: '2027-01-01T00:00:00.000Z',
    })
    await rpc.queueSend({
      draftId: 'd-1',
      expectedRevision: 1,
      clientMutationId: 'm-3',
      openpgp: { encrypt: true, sign: true },
    })
    await rpc.queueSend({
      draftId: 'd-1',
      expectedRevision: 1,
      clientMutationId: 'm-4',
      scheduledAt: '2027-01-01T00:00:00.000Z',
      openpgp: { encrypt: true, sign: false },
    })

    expect(call.mock.calls).toEqual([
      ['outbox_queue_send', { draftId: 'd-1', expectedRevision: 1, clientMutationId: 'm-1' }],
      [
        'outbox_queue_send',
        {
          draftId: 'd-1',
          expectedRevision: 1,
          clientMutationId: 'm-2',
          scheduledAt: '2027-01-01T00:00:00.000Z',
        },
      ],
      [
        'outbox_queue_send',
        {
          draftId: 'd-1',
          expectedRevision: 1,
          clientMutationId: 'm-3',
          openpgp: { encrypt: true, sign: true },
        },
      ],
      [
        'outbox_queue_send',
        {
          draftId: 'd-1',
          expectedRevision: 1,
          clientMutationId: 'm-4',
          scheduledAt: '2027-01-01T00:00:00.000Z',
          openpgp: { encrypt: true, sign: false },
        },
      ],
    ])
  })

  it('forwards AbortSignal and cancels saved account and alias SMTP verification attempts', async () => {
    mockMissingRandomUUID()
    const { transport, call } = createMockTransport()
    let finishVerify!: (value: unknown) => void
    call.mockImplementation((command) => {
      if (command === 'accounts_verify_connection' || command === 'identities_verify_smtp') {
        return new Promise((resolve) => {
          finishVerify = resolve
        })
      }
      return Promise.resolve(undefined)
    })

    const rpc = createCoreRpcMethods(transport)
    const controller = new AbortController()
    const pending = rpc.verifyAccountConnection('acc-9', 4, controller.signal)
    const [verifyCmd, verifyArgs, passedSignal] = call.mock.calls[0]
    const verificationId = (verifyArgs as { request: { verificationId: string } }).request.verificationId

    expect(verifyCmd).toBe('accounts_verify_connection')
    expect(passedSignal).toBe(controller.signal)
    expect(verificationId).toMatch(uuidV4Pattern)

    controller.abort()
    expect(call).toHaveBeenLastCalledWith('accounts_cancel_verification', {
      request: { accountId: 'acc-9', verificationId },
    })

    finishVerify({ accountId: 'acc-9', revision: 4 })
    await expect(pending).rejects.toMatchObject({ name: 'AbortError' })

    const smtpController = new AbortController()
    const smtpPending = rpc.verifyIdentitySmtp({ accountId: 'acc-9', identityId: 'id-1' }, smtpController.signal)
    const smtpArgs = call.mock.lastCall![1] as { request: { verificationId: string } }
    expect(smtpArgs.request.verificationId).toMatch(uuidV4Pattern)
    expect(smtpArgs.request.verificationId).not.toBe(verificationId)
    smtpController.abort()
    expect(call).toHaveBeenLastCalledWith('accounts_cancel_verification', {
      request: { accountId: 'acc-9', verificationId: smtpArgs.request.verificationId },
    })
    finishVerify({ status: 'failed' })
    await expect(smtpPending).rejects.toMatchObject({ name: 'AbortError' })
  })

  it('cancels draft verification on abort and rejects mismatched verification receipts', async () => {
    mockMissingRandomUUID()
    const connection: ConnectionInput = {
      emailAddress: 'user@example.com',
      providerId: null,
      imap: { host: 'imap.example.com', port: 993, tls: 'implicit', username: 'user@example.com' },
      smtp: { host: 'smtp.example.com', port: 465, tls: 'implicit', username: 'user@example.com' },
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'secret' } },
      route: { kind: 'direct' },
    }

    const { transport, call } = createMockTransport()
    call.mockResolvedValueOnce({ verificationId: 'wrong-id' })
    const rpc = createCoreRpcMethods(transport)
    await expect(rpc.verifyDraftConnection(connection)).rejects.toBeInstanceOf(MailxClientError)

    let finishDraft!: (value: unknown) => void
    call.mockImplementation((command) => {
      if (command === 'accounts_verify_draft_connection') {
        return new Promise((resolve) => {
          finishDraft = resolve
        })
      }
      return Promise.resolve(undefined)
    })

    const controller = new AbortController()
    const pending = rpc.verifyDraftConnection(connection, controller.signal)
    const draftArgs = call.mock.lastCall![1] as { request: { verificationId: string } }
    expect(draftArgs.request.verificationId).toMatch(uuidV4Pattern)
    controller.abort()
    expect(call).toHaveBeenLastCalledWith('accounts_cancel_draft_verification', {
      request: { verificationId: draftArgs.request.verificationId },
    })
    finishDraft({ verificationId: draftArgs.request.verificationId })
    await expect(pending).rejects.toMatchObject({ name: 'AbortError' })
  })

  it('wires core event subscriptions through transport.subscribe and unsubscribes cleanly', () => {
    const { transport, subscribe, emit } = createMockTransport()
    const rpc = createCoreRpcMethods(transport)

    const onSync = vi.fn()
    const onOutbox = vi.fn()
    const stopSync = rpc.onSyncState(onSync)
    const stopOutbox = rpc.onOutbox(onOutbox)

    expect(subscribe).toHaveBeenCalledWith(HOST_EVENTS.syncState, onSync)
    expect(subscribe).toHaveBeenCalledWith(HOST_EVENTS.outbox, onOutbox)

    emit(HOST_EVENTS.syncState, { accountId: 'acc-1' })
    emit(HOST_EVENTS.outbox, { id: 'o-1', state: 'queued' })
    expect(onSync).toHaveBeenCalledWith({ accountId: 'acc-1' })
    expect(onOutbox).toHaveBeenCalledWith({ id: 'o-1', state: 'queued' })

    stopSync()
    stopOutbox()
    emit(HOST_EVENTS.syncState, { accountId: 'acc-2' })
    emit(HOST_EVENTS.outbox, { id: 'o-2', state: 'accepted' })
    expect(onSync).toHaveBeenCalledTimes(1)
    expect(onOutbox).toHaveBeenCalledTimes(1)
  })
})
