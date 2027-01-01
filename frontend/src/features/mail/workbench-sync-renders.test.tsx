import { act, render, screen } from '@/test/render'
import { describe, expect, it } from 'vitest'
import type { AccountSyncState, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'
import { sidebarRenderStats, workbenchRenderStats } from './workbench-render-stats'

const account = exampleAccount({ emailAddress: 'work@example.com' })
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}

describe('workbench — sync round render count', () => {
  it('renders the workbench at most five times while 30 folders sync', async () => {
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    client.listEmails.mockResolvedValue({
      items: [],
      nextCursor: null,
      coverage: {
        headersComplete: true, bodiesComplete: false, indexedBodies: 0,
        syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false,
      },
    })
    let syncListener: (state: AccountSyncState) => void = () => undefined
    client.onSyncState.mockImplementation((listener) => { syncListener = listener; return () => undefined })
    client.onMailStateChanged.mockImplementation(() => () => undefined)

    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('navigation', { name: '邮箱导航' })
    // Let the initial open (tree, list, settings, sync snapshot) settle.
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 300)) })

    workbenchRenderStats.renders = 0
    sidebarRenderStats.renders = 0
    // One round of 30 folders: each folder goes waiting -> syncing -> idle as a
    // single-folder delta (90 events), the way the core publishes them.
    await act(async () => {
      let sequence = 10
      for (let i = 0; i < 30; i += 1) {
        const folderId = `folder-${i}`
        for (const phase of ['waiting', 'syncing', 'idle'] as const) {
          sequence += 1
          syncListener(exampleSyncState({ sequence, folders: [exampleFolderSyncState(folderId, { phase })] }))
        }
      }
    })
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 100)) })

    // Observed 0 with the scoped/selective subscriptions; the bar is the plan's 5.
    expect(workbenchRenderStats.renders).toBeLessThanOrEqual(5)
    // The sidebar shows sync state, so it redraws on the store publishes — but
    // once per publish at most, never doubled by a Workbench re-render cascade.
    expect(sidebarRenderStats.renders).toBeGreaterThan(0)
    expect(sidebarRenderStats.renders).toBeLessThanOrEqual(90)
  })
})
