import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { AccountSyncState, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { mockResync } from '@/test/resync'
import { Workbench } from './workbench'
import { expandAccount } from '@/test/sidebar'

const account = exampleAccount()

function folder(id: string, overrides: Partial<Folder> = {}): Folder {
  return { id, accountId: account.id, parentId: null, name: id, role: 'other', selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0, ...overrides }
}

function desktopLike(folders: Folder[] = [], states: AccountSyncState[] = []) {
  const client = testClient([account])
  let emit: (state: AccountSyncState) => void = () => undefined
  client.listFolders.mockResolvedValue(folders)
  client.listSyncStates.mockResolvedValue(states)
  client.listEmails.mockResolvedValue({ items: [], nextCursor: null, coverage: { headersComplete: false, bodiesComplete: false, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false } })
  client.onSyncState.mockImplementation((listener) => {
    emit = listener
    return () => undefined
  })
  return { client, emit: (state: AccountSyncState) => act(() => emit(state)) }
}

const failed: AccountSyncState = exampleSyncState({
  accountId: account.id,
  phase: 'failed',
  lastSyncedAt: null,
  failure: { code: 'authentication', message: '服务器拒绝了登录，请检查用户名和密码或授权码。', detail: 'login rejected: Invalid credentials', willRetry: false },
})

describe('folder sync in the workbench', () => {
  it('shows server folders under their system names', async () => {
    const { client } = desktopLike([folder('INBOX', { role: 'inbox' }), folder('Sent Messages', { role: 'sent' }), folder('Receipts')])
    render(<Workbench client={client} />)
    await expandAccount(account.displayName)
    const tree = within(screen.getByRole('button', { name: account.displayName }).closest('li')!)
    expect(tree.getByRole('button', { name: '已发送' })).toBeInTheDocument()
    expect(tree.getByRole('button', { name: '收件箱' })).toBeInTheDocument()
    expect(tree.getByRole('button', { name: 'Receipts' })).toBeInTheDocument()
    expect(screen.queryByText('Sent Messages')).not.toBeInTheDocument()
  })

  it('says folders are syncing before the first listing arrives, then refetches when it does', async () => {
    const { client, emit } = desktopLike()
    render(<Workbench client={client} />)
    const hint = await screen.findByText('正在同步文件夹…')
    expect(hint).toHaveAttribute('role', 'status')
    expect(hint.querySelector('svg')).toBeNull()

    client.listFolders.mockResolvedValue([folder('INBOX', { role: 'inbox', unreadCount: 2 })])
    emit(exampleSyncState({ folderRevision: 1, folders: [exampleFolderSyncState('INBOX')] }))
    expect(await screen.findByRole('button', { name: '收件箱' })).toBeInTheDocument()
    expect(screen.queryByText('正在同步文件夹…')).not.toBeInTheDocument()
  })

  it('explains a failed sync on the account row', async () => {
    const { client } = desktopLike([], [failed])
    render(<Workbench client={client} />)
    const action = await screen.findByRole('button', { name: /^同步失败：邮箱服务器拒绝了账号登录/ })
    expect(screen.getByText('暂无文件夹')).toBeInTheDocument()
    await userEvent.hover(action)
    expect(await screen.findByText('login rejected: Invalid credentials', {}, { timeout: 3000 })).toBeInTheDocument()
    expect(screen.getByText('修改账号设置或手动同步后会重新尝试。')).toBeInTheDocument()
  })

  it('accepts restarted counters and discards snapshots pending across a second reconnect', async () => {
    const { client, emit } = desktopLike([], [{ ...failed, generation: 7, sequence: 80 }])
    const reconnect = mockResync(client)
    render(<Workbench client={client} />)
    const failure = { name: /^同步失败：邮箱服务器拒绝了账号登录/ }
    await screen.findByRole('button', failure)
    let finishOld!: (states: AccountSyncState[]) => void
    client.listSyncStates.mockReturnValueOnce(new Promise((resolve) => { finishOld = resolve }))
      .mockResolvedValueOnce([exampleSyncState()])
    act(reconnect)
    await act(async () => reconnect())
    expect(screen.queryByRole('button', failure)).toBeNull()

    await act(async () => finishOld([{ ...failed, generation: 7, sequence: 81 }]))
    expect(screen.queryByRole('button', failure)).toBeNull()
    emit({ ...failed, sequence: 2 })
    expect(await screen.findByRole('button', failure)).toBeVisible()
  })

  it('explains a provider policy refusal without implying that editing credentials alone will fix it', async () => {
    const policyFailure: AccountSyncState = {
      ...failed,
      failure: { code: 'providerPolicy', message: 'PRIVATE_SYNTHETIC_SERVER_RESPONSE', detail: null, willRetry: false },
    }
    const { client } = desktopLike([], [policyFailure])
    render(<Workbench client={client} />)
    const action = await screen.findByRole('button', { name: /^同步失败：.*服务商/ })
    expect(screen.getByText('暂无文件夹')).toBeInTheDocument()
    await userEvent.hover(action)
    expect(await screen.findByText('按服务商指引处理后，可手动同步此账号重试。', {}, { timeout: 3000 })).toBeInTheDocument()
    expect(screen.queryByText('修改账号设置后会重新尝试。')).not.toBeInTheDocument()
    expect(screen.queryByText('PRIVATE_SYNTHETIC_SERVER_RESPONSE')).not.toBeInTheDocument()
    expect(client.refreshSync).not.toHaveBeenCalled()
  })

  it('tells the user inbox headers are syncing', async () => {
    const { client } = desktopLike([folder('INBOX', { role: 'inbox' })], [exampleSyncState({ phase: 'syncing', folders: [exampleFolderSyncState('INBOX', { phase: 'syncing' })] })])
    render(<Workbench client={client} />)
    expect(await screen.findByText('正在同步邮件…')).toBeInTheDocument()
    await waitFor(() => expect(client.listEmails).toHaveBeenCalled())
  })

  it('shows unknown counts instead of a verified zero', async () => {
    const { client } = desktopLike([folder('INBOX', { role: 'inbox', countsKnown: false }), folder('Unknown', { countsKnown: false })])
    render(<Workbench client={client} />)
    await expandAccount(account.displayName)
    const count = screen.getByRole('button', { name: 'Unknown' }).closest('li')!.querySelector('[aria-label="未读数待刷新"]')
    expect(count).toHaveTextContent('—')
    expect(count).not.toHaveTextContent('0')
  })
})
