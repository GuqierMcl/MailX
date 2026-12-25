import { act, renderHook, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Draft } from '@/generated/accounts'
import { MailxClientError, type MailxClient } from '@/lib/mailx-client'
import { AUTOSAVE_DELAY_MS, subjectFromAttachmentName, useDraftEditor } from './use-draft-editor'

const account = exampleAccount()
const draft: Draft = {
  id: 'draft-one', accountId: account.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null,
  to: [], cc: [], bcc: [], subject: 'Original', bodyHtml: '<p>Original</p>', bodyText: 'Original',
  inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null, createdAt: '2026-10-23T00:00:00Z', updatedAt: '2026-10-23T00:00:00Z', revision: 1, attachments: [],
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (cause: unknown) => void
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail })
  return { promise, resolve, reject }
}

function setup() {
  const client = testClient([account])
  client.getDraft.mockResolvedValue(draft)
  client.updateDraft.mockImplementation(async (request) => ({ ...draft, ...request, accountId: request.accountId ?? draft.accountId, revision: request.expectedRevision + 1 }))
  const listeners = new Set<Parameters<MailxClient['onAccountRemoved']>[0]>()
  client.onAccountRemoved.mockImplementation((listener) => { listeners.add(listener); return () => { listeners.delete(listener) } })
  const remove = (draftIds = [draft.id]) => act(() => {
    listeners.forEach((listener) => listener({ accountId: account.id, draftIds, credentialsPending: false }))
  })
  return { client, remove }
}

afterEach(() => vi.useRealTimers())

describe('draft editor account removal', () => {
  it('rejects a late initial load after the draft was removed', async () => {
    const { client, remove } = setup()
    const load = deferred<Draft>()
    client.getDraft.mockReturnValue(load.promise)
    const { result } = renderHook(() => useDraftEditor(client, draft.id))
    remove()
    await act(async () => load.resolve(draft))
    expect(result.current.gone).toBe(true)
    expect(result.current.fields).toBeNull()
    expect(result.current.isAvailable()).toBe(false)
  })

  it('cancels pending autosave and makes flush and baseline restore inert', async () => {
    const { client, remove } = setup()
    const { result } = renderHook(() => useDraftEditor(client, draft.id))
    await waitFor(() => expect(result.current.fields).not.toBeNull())
    vi.useFakeTimers()
    act(() => result.current.update({ subject: 'Unsaved' }))
    remove()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS + 1)
      expect(await result.current.flush()).toEqual({ ok: false })
      await result.current.restoreBaseline()
      await result.current.remove()
      result.current.retry()
    })
    expect(client.updateDraft).not.toHaveBeenCalled()
    expect(client.deleteDraft).not.toHaveBeenCalled()
  })

  it('does not reload or restore the draft when an in-flight save rejects after removal', async () => {
    const { client, remove } = setup()
    const save = deferred<Draft>()
    client.updateDraft.mockReturnValue(save.promise)
    const notice = vi.fn()
    const { result } = renderHook(() => useDraftEditor(client, draft.id, notice))
    await waitFor(() => expect(result.current.fields).not.toBeNull())
    act(() => result.current.update({ subject: 'Unsaved' }))
    let flushed!: ReturnType<typeof result.current.flush>
    let restored!: ReturnType<typeof result.current.restoreBaseline>
    act(() => { flushed = result.current.flush(); restored = result.current.restoreBaseline() })
    remove()
    await act(async () => {
      save.reject(new MailxClientError({ code: 'conflict', message: 'x', field: null }))
      expect(await flushed).toEqual({ ok: false })
      await restored
    })
    expect(client.updateDraft).toHaveBeenCalledTimes(1)
    expect(client.getDraft).toHaveBeenCalledTimes(1)
    expect(notice).not.toHaveBeenCalled()
    expect(result.current.gone).toBe(true)
  })

  it('does not accept canonical content from a save that completes after removal', async () => {
    const { client, remove } = setup()
    const save = deferred<Draft>()
    client.updateDraft.mockReturnValue(save.promise)
    const { result } = renderHook(() => useDraftEditor(client, draft.id))
    await waitFor(() => expect(result.current.fields).not.toBeNull())
    act(() => result.current.update({ bodyHtml: '<p>Unsaved</p>' }))
    let flushed!: ReturnType<typeof result.current.flush>
    act(() => { flushed = result.current.flush() })
    remove()
    await act(async () => {
      save.resolve({ ...draft, bodyHtml: '<p>Late canonical body</p>', revision: 2 })
      await flushed
    })
    expect(result.current.fields?.bodyHtml).toBe('<p>Unsaved</p>')
    expect(result.current.revision()).toBe(1)
    expect(result.current.gone).toBe(true)
  })

  it('uses actual deleted draft IDs even when the editor still names the removed account', async () => {
    const { client, remove } = setup()
    const { result } = renderHook(() => useDraftEditor(client, draft.id))
    await waitFor(() => expect(result.current.fields).not.toBeNull())
    remove(['another-draft'])
    act(() => result.current.update({ subject: 'Still editable' }))
    await act(async () => { expect(await result.current.flush()).toEqual({ ok: true }) })
    expect(client.updateDraft).toHaveBeenCalledTimes(1)
    expect(result.current.isAvailable()).toBe(true)
  })

  it('tracks reply threadDetached in changed() and restores it on restoreBaseline()', async () => {
    const replyDraft: Draft = {
      ...draft,
      kind: 'reply',
      sourceEmailId: 'orig-1',
      sourceSubject: 'Original',
      subject: 'Re: Changed topic',
      threadDetached: false,
    }
    const client = testClient([account])
    client.getDraft.mockResolvedValue(replyDraft)
    client.updateDraft.mockImplementation(async (request) => ({
      ...replyDraft,
      ...request,
      accountId: request.accountId ?? replyDraft.accountId,
      threadDetached: request.detachThread ?? replyDraft.threadDetached,
      revision: request.expectedRevision + 1,
    }))
    const { result } = renderHook(() => useDraftEditor(client, replyDraft.id))
    await waitFor(() => expect(result.current.fields).not.toBeNull())
    expect(result.current.changed()).toBe(false)

    act(() => result.current.setReplyThreadDetached(true))
    await waitFor(() => expect(client.updateDraft).toHaveBeenCalledWith(expect.objectContaining({ detachThread: true })))
    expect(result.current.changed()).toBe(true)

    await act(async () => { await result.current.restoreBaseline() })
    expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({
      subject: 'Re: Changed topic',
      detachThread: false,
    }))
  })
})

describe('draft editor saving while the user keeps typing', () => {
  const SAVE_MS = 200

  /**
   * Resolves with the answer of `flush`, or `stuck` when it is still going after far more microtasks than it needs.
   * An endless microtask loop blocks every timer, so it would hang the test run rather than fail it; `stop` ends it.
   */
  async function settle(flush: Promise<{ ok: boolean }>, stop: () => void): Promise<{ ok: boolean } | 'stuck'> {
    const answers: { ok: boolean }[] = []
    void flush.then((answer) => { answers.push(answer) })
    for (let turn = 0; turn < 1000 && answers.length === 0; turn += 1) await Promise.resolve()
    if (answers.length > 0) return answers[0]
    stop()
    return 'stuck'
  }

  /** Types, then types again while that autosave is being written; both are saved before the second pause ends. */
  async function typeDuringAutosave() {
    const { client, remove } = setup()
    client.updateDraft.mockImplementation((request) => new Promise((resolve) => {
      setTimeout(() => resolve({ ...draft, ...request, accountId: request.accountId ?? draft.accountId, revision: request.expectedRevision + 1 }), SAVE_MS)
    }))
    const { result } = renderHook(() => useDraftEditor(client, draft.id))
    await waitFor(() => expect(result.current.fields).not.toBeNull())
    vi.useFakeTimers()
    act(() => result.current.update({ bodyHtml: '<p>one</p>' }))
    await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
    expect(client.updateDraft).toHaveBeenCalledTimes(1)
    act(() => result.current.update({ bodyHtml: '<p>two</p>' }))
    await act(async () => { await vi.advanceTimersByTimeAsync(SAVE_MS * 2) })
    expect(client.updateDraft).toHaveBeenCalledTimes(2)
    // The second pause ends with nothing left to write.
    await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
    expect(client.updateDraft).toHaveBeenCalledTimes(2)
    return { client, remove, result }
  }

  it('still answers flush after an autosave that had nothing to write', async () => {
    const { remove, result } = await typeDuringAutosave()
    await act(async () => { expect(await settle(result.current.flush(), remove)).toEqual({ ok: true }) })
    expect(result.current.hasUnsavedChanges()).toBe(false)
  })

  it('keeps saving later edits after an autosave that had nothing to write', async () => {
    const { client, result } = await typeDuringAutosave()
    act(() => result.current.update({ bodyHtml: '<p>three</p>' }))
    await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS + SAVE_MS) })
    expect(client.updateDraft).toHaveBeenCalledTimes(3)
    expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ bodyHtml: '<p>three</p>', expectedRevision: 3 }))
    expect(result.current.status).toBe('saved')
  })

  it('ends flush when the queue locks the draft before the newest edit is written', async () => {
    const { client, remove } = setup()
    const save = deferred<Draft>()
    client.updateDraft.mockReturnValue(save.promise)
    const { result } = renderHook(() => useDraftEditor(client, draft.id))
    await waitFor(() => expect(result.current.fields).not.toBeNull())
    act(() => result.current.update({ subject: 'Being written' }))
    let flushed!: ReturnType<typeof result.current.flush>
    act(() => { flushed = result.current.flush() })
    act(() => result.current.update({ subject: 'Typed too late' }))
    act(() => client.onDrafts.mock.calls[0]?.[0]({ draftId: draft.id, accountId: account.id, change: 'locked' }))
    await act(async () => {
      save.resolve({ ...draft, subject: 'Being written', revision: 2 })
      // The newest edit cannot be written any more, and the answer says so.
      expect(await settle(flushed, remove)).toEqual({ ok: false })
    })
    expect(client.updateDraft).toHaveBeenCalledTimes(1)
    expect(result.current.isLocked()).toBe(true)
  })
})

describe('auto-filling subject from attachment filename', () => {
  it('strips single and compound archive extensions while keeping leading-dot filenames intact', () => {
    expect(subjectFromAttachmentName('Q3 预算汇报.pdf')).toBe('Q3 预算汇报')
    expect(subjectFromAttachmentName('logs-2026.tar.gz')).toBe('logs-2026')
    expect(subjectFromAttachmentName('backup.TAR.ZST')).toBe('backup')
    expect(subjectFromAttachmentName('archive.tar.bz2')).toBe('archive')
    expect(subjectFromAttachmentName('release.tar.xz')).toBe('release')
    expect(subjectFromAttachmentName('.env')).toBe('.env')
    expect(subjectFromAttachmentName('.tar.gz')).toBe('.tar.gz')
    expect(subjectFromAttachmentName('..pdf')).toBe('..pdf')
    expect(subjectFromAttachmentName('C:\\Users\\Alice\\合同终稿.v2.docx')).toBe('合同终稿.v2')
    expect(subjectFromAttachmentName('/tmp/README')).toBe('README')
    expect(subjectFromAttachmentName('   ')).toBe('')
  })

  it('fills an empty subject on a new draft when adding or dropping regular attachments', async () => {
    const blankNew: Draft = { ...draft, kind: 'new', subject: '', bodyHtml: '', bodyText: '' }
    const client = testClient([account])
    client.getDraft.mockResolvedValue(blankNew)
    client.updateDraft.mockImplementation(async (request) => ({
      ...blankNew,
      ...request,
      accountId: request.accountId ?? blankNew.accountId,
      revision: request.expectedRevision + 1,
    }))
    client.addAttachments.mockResolvedValue({
      ...blankNew,
      revision: 2,
      attachments: [
        { id: 'att-1', fileName: '季度复盘.tar.gz', mediaType: 'application/gzip', size: 120, origin: 'user', inline: false, contentId: null, fromTemplate: false },
        { id: 'att-2', fileName: '附表.xlsx', mediaType: 'application/vnd.ms-excel', size: 80, origin: 'user', inline: false, contentId: null, fromTemplate: false },
      ],
    })
    const { result } = renderHook(() => useDraftEditor(client, blankNew.id))
    await waitFor(() => expect(result.current.fields).not.toBeNull())

    await act(async () => { await result.current.addAttachments() })
    expect(result.current.fields?.subject).toBe('季度复盘')

    // Subsequent attachment drops do not overwrite the already-filled subject.
    client.addDroppedAttachments.mockResolvedValue({
      draft: {
        ...blankNew,
        revision: 4,
        attachments: [
          { id: 'att-1', fileName: '季度复盘.tar.gz', mediaType: 'application/gzip', size: 120, origin: 'user', inline: false, contentId: null, fromTemplate: false },
          { id: 'att-3', fileName: '另一份文件.pdf', mediaType: 'application/pdf', size: 90, origin: 'user', inline: false, contentId: null, fromTemplate: false },
        ],
      },
      inserted: [],
      attachedInstead: 0,
    })
    await act(async () => { await result.current.addDroppedAttachments('drop-1', 'attachment') })
    expect(result.current.fields?.subject).toBe('季度复盘')
  })

  it('does not auto-fill subject for inline images or reply/forward drafts', async () => {
    const blankNew: Draft = { ...draft, kind: 'new', subject: '', bodyHtml: '', bodyText: '' }
    const client = testClient([account])
    client.getDraft.mockResolvedValue(blankNew)
    client.addInlineImages.mockResolvedValue({
      draft: {
        ...blankNew,
        revision: 2,
        attachments: [
          { id: 'img-1', fileName: 'screenshot.png', mediaType: 'image/png', size: 40, origin: 'user', inline: true, contentId: 'cid-1', fromTemplate: false },
        ],
      },
      inserted: [{ attachmentId: 'img-1', contentId: 'cid-1', fileName: 'screenshot.png' }],
    })
    const { result } = renderHook(() => useDraftEditor(client, blankNew.id))
    await waitFor(() => expect(result.current.fields).not.toBeNull())
    await act(async () => { await result.current.addInlineImages() })
    expect(result.current.fields?.subject).toBe('')

    const blankReply: Draft = { ...draft, id: 'draft-reply', kind: 'reply', subject: '', bodyHtml: '', bodyText: '' }
    const replyClient = testClient([account])
    replyClient.getDraft.mockResolvedValue(blankReply)
    replyClient.addAttachments.mockResolvedValue({
      ...blankReply,
      revision: 2,
      attachments: [
        { id: 'att-r1', fileName: '合同.pdf', mediaType: 'application/pdf', size: 100, origin: 'user', inline: false, contentId: null, fromTemplate: false },
      ],
    })
    const { result: replyResult } = renderHook(() => useDraftEditor(replyClient, blankReply.id))
    await waitFor(() => expect(replyResult.current.fields).not.toBeNull())
    await act(async () => { await replyResult.current.addAttachments() })
    expect(replyResult.current.fields?.subject).toBe('')
  })
})
