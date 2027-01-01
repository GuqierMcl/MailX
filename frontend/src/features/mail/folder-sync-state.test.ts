import { describe, expect, it } from 'vitest'
import type { Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState } from '@/features/accounts/test-fixtures'
import { acceptsSyncState, folderSyncStatus, mergeSyncState } from './folder-sync-state'

const account = exampleAccount()
/** Old enough that a retryable failure is past the quiet window. */
const OLD = '2026-10-18T08:00:00.000Z'
const network = { code: 'network' as const, message: '无法连接到邮件服务器。', detail: null, willRetry: true }
const sent: Folder = { id: 'sent', accountId: account.id, name: 'Sent', role: 'sent', parentId: null, selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0 }

describe('folder sync state snapshots', () => {
  it('rejects another source and snapshots from older tasks or sequences', () => {
    const previous = exampleSyncState({ generation: 5, sequence: 8 })
    expect(acceptsSyncState(account, previous, exampleSyncState({ mailboxSourceId: 'old-source', generation: 99, sequence: 99 }))).toBe(false)
    expect(acceptsSyncState(account, previous, exampleSyncState({ mailboxSourceId: null, generation: 99, sequence: 99 }))).toBe(false)
    expect(acceptsSyncState(account, previous, exampleSyncState({ generation: 4, sequence: 99 }))).toBe(false)
    expect(acceptsSyncState(account, previous, exampleSyncState({ generation: 5, sequence: 8 }))).toBe(false)
    expect(acceptsSyncState(account, previous, exampleSyncState({ generation: 6, sequence: 1 }))).toBe(true)
    expect(acceptsSyncState(account, previous, exampleSyncState({ generation: 5, sequence: 9 }))).toBe(true)
  })

  it('does not apply a different folder failure to an already completed folder', () => {
    const state = exampleSyncState({
      phase: 'failed', failure: { code: 'protocol', message: '部分目录失败', detail: null, willRetry: true },
      folders: [exampleFolderSyncState('inbox', { phase: 'failed' }), exampleFolderSyncState('sent')],
    })
    expect(folderSyncStatus([sent], { [account.id]: state }, true)).toEqual({ phase: 'idle', failure: null, windowCapped: true })
  })

  it('shows an account failure when a folder could not start', () => {
    const state = exampleSyncState({
      phase: 'failed', failure: { code: 'authentication', message: '请检查账号设置。', detail: null, willRetry: false }, failureSince: OLD,
      folders: [exampleFolderSyncState('sent', { phase: 'waiting' })],
    })
    expect(folderSyncStatus([sent], { [account.id]: state }, false)).toEqual({ phase: 'failed', failure: '邮箱服务器拒绝了账号登录，请检查密码或授权码。', windowCapped: false })
  })

  it('treats local folders as idle because they never sync', () => {
    const local: Folder = { ...sent, id: 'local-1', name: '资料', role: 'other', origin: 'local' }
    expect(folderSyncStatus([local], {}, false)).toEqual({ phase: 'idle', failure: null, windowCapped: false })
  })

  it('shows a completed empty scope for an account without an inbox', () => {
    expect(folderSyncStatus([], { [account.id]: exampleSyncState() }, false).phase).toBe('idle')
  })

  it('reads a young retryable failure as still syncing rather than replacing the rows', () => {
    const state = exampleSyncState({
      phase: 'failed',
      failure: network,
      failureSince: new Date(Date.now() - 1_000).toISOString(),
      folders: [exampleFolderSyncState('sent', { phase: 'failed', failure: network, failureSince: new Date(Date.now() - 1_000).toISOString() })],
    })
    expect(folderSyncStatus([sent], { [account.id]: state }, false)).toEqual({ phase: 'syncing', failure: null, windowCapped: false })
  })

  it('shows a retryable failure once it has outlasted the quiet window', () => {
    const state = exampleSyncState({
      phase: 'failed',
      failure: network,
      failureSince: OLD,
      folders: [exampleFolderSyncState('sent', { phase: 'failed', failure: network, failureSince: OLD })],
    })
    expect(folderSyncStatus([sent], { [account.id]: state }, false)).toEqual({ phase: 'failed', failure: '网络连接失败，请稍后重试。', windowCapped: false })
  })

  it('shows folderUnavailable immediately for the rejected folder while keeping inbox idle', () => {
    const inbox: Folder = { ...sent, id: 'inbox', name: 'INBOX', role: 'inbox' }
    const shared: Folder = { ...sent, id: 'shared', name: 'Shared', role: 'other' }
    const unavailable = { code: 'folderUnavailable' as const, message: '邮件服务器拒绝访问此文件夹。', detail: null, willRetry: true }
    const state = exampleSyncState({
      phase: 'idle',
      failure: null,
      folders: [
        exampleFolderSyncState('inbox', { phase: 'idle' }),
        exampleFolderSyncState('shared', { phase: 'failed', failure: unavailable, failureSince: new Date(Date.now() - 1_000).toISOString() }),
      ],
    })
    expect(folderSyncStatus([inbox], { [account.id]: state }, false)).toEqual({ phase: 'idle', failure: null, windowCapped: false })
    expect(folderSyncStatus([shared], { [account.id]: state }, false)).toEqual({ phase: 'failed', failure: '邮箱服务器拒绝访问此文件夹。', windowCapped: false })
  })
})

describe('mergeSyncState', () => {
  it('folds a single-folder delta onto the snapshot the window holds', () => {
    const previous = exampleSyncState({
      generation: 2, sequence: 5, folderRevision: 3,
      folders: [exampleFolderSyncState('inbox', { dataRevision: 4 }), exampleFolderSyncState('sent', { dataRevision: 1 })],
    })
    const delta = exampleSyncState({
      generation: 2, sequence: 6, folderRevision: 3,
      folders: [exampleFolderSyncState('inbox', { dataRevision: 5, phase: 'syncing' })],
    })
    const merged = mergeSyncState(previous, delta)
    expect(merged.sequence).toBe(6)
    expect(merged.folders).toEqual([
      exampleFolderSyncState('inbox', { dataRevision: 5, phase: 'syncing' }),
      exampleFolderSyncState('sent', { dataRevision: 1 }),
    ])
  })

  it('appends folders the snapshot has not seen yet', () => {
    const previous = exampleSyncState({ generation: 2, sequence: 5, folders: [exampleFolderSyncState('inbox')] })
    const merged = mergeSyncState(previous, exampleSyncState({ generation: 2, sequence: 6, folders: [exampleFolderSyncState('sent')] }))
    expect(merged.folders.map((folder) => folder.folderId)).toEqual(['inbox', 'sent'])
  })

  it('starts from the new state when there is no previous snapshot or the generation changed', () => {
    const previous = exampleSyncState({ generation: 2, sequence: 5, folders: [exampleFolderSyncState('inbox')] })
    expect(mergeSyncState(undefined, previous)).toBe(previous)
    const nextGeneration = exampleSyncState({ generation: 3, sequence: 1, folders: [exampleFolderSyncState('archive')] })
    expect(mergeSyncState(previous, nextGeneration)).toBe(nextGeneration)
    const otherSource = exampleSyncState({ mailboxSourceId: 'source-b', generation: 2, sequence: 6, folders: [] })
    expect(mergeSyncState(previous, otherSource)).toBe(otherSource)
  })
})
