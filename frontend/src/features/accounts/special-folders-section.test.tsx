import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import type { Folder } from '@/generated/accounts'
import { exampleAccount, testClient } from './test-fixtures'
import { SpecialFoldersDisclosure } from './special-folders-section'

function makeFolder(overrides: Partial<Folder> & { id: string; accountId: string; name: string }): Folder {
  return {
    parentId: null,
    role: 'other',
    origin: 'remote',
    selectable: true,
    countsKnown: true,
    unreadCount: 0,
    totalCount: 0,
    archivedCount: 0,
    archivedUnreadCount: 0,
    ...overrides,
  }
}

describe('SpecialFoldersDisclosure', () => {
  it('stays collapsed by default and loads folders & overrides only when expanded', async () => {
    const account = exampleAccount({ id: 'acc-1' })
    const folders: Folder[] = [
      makeFolder({ id: 'f-inbox', accountId: account.id, name: 'INBOX', role: 'inbox' }),
      makeFolder({ id: 'f-sent', accountId: account.id, name: 'Sent', role: 'sent' }),
      makeFolder({ id: 'f-sent-cn', accountId: account.id, name: '已发送', role: 'other' }),
      makeFolder({ id: 'f-parent', accountId: account.id, name: 'Work', role: 'other' }),
      makeFolder({ id: 'f-child', accountId: account.id, parentId: 'f-parent', name: 'Archive2026', role: 'other' }),
      makeFolder({ id: 'f-nested-inbox', accountId: account.id, parentId: 'f-parent', name: 'Inbox', role: 'other' }),
      makeFolder({ id: 'f-all-mail', accountId: account.id, name: 'All Mail', role: 'other', virtualSummary: true, systemProtected: true }),
      makeFolder({ id: 'f-starred', accountId: account.id, name: 'Starred', role: 'other', onDemandSync: true }),
    ]
    const client = testClient([account])
    client.listFolders = vi.fn().mockResolvedValue(folders)
    client.getFolderRoleOverrides = vi.fn().mockResolvedValue({
      accountId: account.id,
      roles: [
        { role: 'archive', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'sent', effectiveFolderId: 'f-sent', detectedFolderId: 'f-sent', overrideFolderId: null },
        { role: 'drafts', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'junk', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'trash', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
      ],
    })
    client.setFolderRoleOverride = vi.fn().mockResolvedValue({
      accountId: account.id,
      roles: [
        { role: 'archive', effectiveFolderId: 'f-child', detectedFolderId: null, overrideFolderId: 'f-child' },
        { role: 'sent', effectiveFolderId: 'f-sent', detectedFolderId: 'f-sent', overrideFolderId: null },
        { role: 'drafts', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'junk', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'trash', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
      ],
    })
    const onChanged = vi.fn()

    render(<SpecialFoldersDisclosure client={client} account={account} disabled={false} onChanged={onChanged} />)

    // Collapsed initially: zero RPC calls.
    expect(client.listFolders).not.toHaveBeenCalled()
    expect(client.getFolderRoleOverrides).not.toHaveBeenCalled()

    await userEvent.click(screen.getByRole('button', { name: /特殊文件夹/ }))

    await waitFor(() => expect(client.getFolderRoleOverrides).toHaveBeenCalledWith(account.id))
    expect(await screen.findByText('自动识别（Sent）')).toBeInTheDocument()

    // Open Archive selector, verify hierarchical path, nested "Work / Inbox" is included,
    // and virtual summary/mirror/protected/root INBOX folders are excluded.
    await userEvent.click(screen.getByLabelText('归档'))
    expect(await screen.findByRole('option', { name: 'Work / Archive2026' })).toBeInTheDocument()
    expect(screen.getByRole('option', { name: 'Work / Inbox' })).toBeInTheDocument()
    expect(screen.queryByRole('option', { name: 'All Mail' })).not.toBeInTheDocument()
    expect(screen.queryByRole('option', { name: 'Starred' })).not.toBeInTheDocument()
    expect(screen.queryByRole('option', { name: 'INBOX' })).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('option', { name: 'Work / Archive2026' }))
    await waitFor(() => expect(client.setFolderRoleOverride).toHaveBeenCalledWith(account.id, 'archive', 'f-child'))
    expect(onChanged).toHaveBeenCalled()
  })

  it('shows inline ErrorNotice with retry when loading fails', async () => {
    const account = exampleAccount({ id: 'acc-err' })
    const client = testClient([account])
    client.getFolderRoleOverrides = vi.fn().mockRejectedValue(new Error('storage offline'))

    render(<SpecialFoldersDisclosure client={client} account={account} disabled={false} />)
    await userEvent.click(screen.getByRole('button', { name: /特殊文件夹/ }))

    expect(await screen.findByText('无法加载特殊文件夹设置')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '重试加载' })).toBeInTheDocument()
  })

  it('offers one-click Create Archive folder when server archive mode is active without a target folder', async () => {
    const account = exampleAccount({ id: '11111111-1111-1111-1111-111111111111' })
    const folders: Folder[] = [
      makeFolder({ id: 'f-inbox', accountId: account.id, name: 'INBOX', role: 'inbox' }),
    ]
    const client = testClient([account])
    const baseSettings = await client.getSettings()
    client.getSettings = vi.fn().mockResolvedValue({
      ...baseSettings,
      settings: {
        ...baseSettings.settings,
        mail: {
          ...baseSettings.settings.mail,
          archiveMode: 'server',
        },
      },
    })
    client.listFolders = vi.fn().mockResolvedValue(folders)
    client.getFolderRoleOverrides = vi.fn().mockResolvedValue({
      accountId: account.id,
      roles: [
        { role: 'archive', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'sent', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'drafts', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'junk', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'trash', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
      ],
    })
    const createdArchive = makeFolder({
      id: 'f-created-archive',
      accountId: account.id,
      name: 'Archive',
      role: 'other',
    })
    client.createFolder = vi.fn().mockResolvedValue(createdArchive)
    client.setFolderRoleOverride = vi.fn().mockResolvedValue({
      accountId: account.id,
      roles: [
        { role: 'archive', effectiveFolderId: createdArchive.id, detectedFolderId: null, overrideFolderId: createdArchive.id },
        { role: 'sent', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'drafts', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'junk', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'trash', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
      ],
    })

    render(<SpecialFoldersDisclosure client={client} account={account} disabled={false} />)
    await userEvent.click(screen.getByRole('button', { name: /特殊文件夹/ }))

    const createBtn = await screen.findByRole('button', { name: '新建归档文件夹' })
    await userEvent.click(createBtn)

    await waitFor(() => expect(client.createFolder).toHaveBeenCalledWith(account.id, 'Archive', null))
    await waitFor(() => expect(client.setFolderRoleOverride).toHaveBeenCalledWith(account.id, 'archive', createdArchive.id))
  })

  it('hides Create Archive folder for read-only OAuth accounts without folder write scope', async () => {
    const readOnlyAccount = exampleAccount({
      id: '22222222-2222-2222-2222-222222222222',
      authentication: {
        kind: 'oauth2',
        configuration: {
          providerId: 'gmail',
          issuer: 'https://accounts.google.com',
          clientRegistrationId: 'reg-1',
          authorizationSubject: null,
          targetMailboxResource: null,
          canSend: false,
          canWrite: false,
        },
        state: 'connected',
        imap: { id: 'auth-a', generation: 1, credentialConfigured: true, trust: 'trusted' },
        smtp: { id: 'auth-a', generation: 1, credentialConfigured: true, trust: 'trusted' },
      },
    })
    const client = testClient([readOnlyAccount])
    const baseSettings = await client.getSettings()
    client.getSettings = vi.fn().mockResolvedValue({
      ...baseSettings,
      settings: {
        ...baseSettings.settings,
        mail: {
          ...baseSettings.settings.mail,
          archiveMode: 'server',
        },
      },
    })
    client.listFolders = vi.fn().mockResolvedValue([
      makeFolder({ id: 'f-inbox', accountId: readOnlyAccount.id, name: 'INBOX', role: 'inbox' }),
    ])
    client.getFolderRoleOverrides = vi.fn().mockResolvedValue({
      accountId: readOnlyAccount.id,
      roles: [
        { role: 'archive', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'sent', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'drafts', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'junk', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
        { role: 'trash', effectiveFolderId: null, detectedFolderId: null, overrideFolderId: null },
      ],
    })

    render(<SpecialFoldersDisclosure client={client} account={readOnlyAccount} disabled={false} />)
    await userEvent.click(screen.getByRole('button', { name: /特殊文件夹/ }))

    await waitFor(() => expect(client.getFolderRoleOverrides).toHaveBeenCalledWith(readOnlyAccount.id))
    expect(screen.queryByRole('button', { name: '新建归档文件夹' })).not.toBeInTheDocument()
  })
})
