import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { MailCategoryDef } from '@/generated/accounts'
import { testClient } from '@/features/accounts/test-fixtures'
import { CategoriesPane } from './categories-pane'

function initialCategories(): MailCategoryDef[] {
  return [
    {
      id: 'personal', isBuiltin: true, name: '', icon: 'user', color: '#2563eb',
      sortOrder: 0, enabled: true, foldInFocused: false, muteNotifications: false,
      inboxUnreadCount: 2, inboxTotalCount: 5, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
    },
    {
      id: 'notifications', isBuiltin: true, name: '', icon: 'notification', color: '#d97706',
      sortOrder: 10, enabled: true, foldInFocused: true, muteNotifications: false,
      inboxUnreadCount: 1, inboxTotalCount: 3, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
    },
    {
      id: 'newsletters', isBuiltin: true, name: '', icon: 'news', color: '#16a34a',
      sortOrder: 20, enabled: true, foldInFocused: true, muteNotifications: false,
      inboxUnreadCount: 0, inboxTotalCount: 1, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
    },
    {
      id: 'cat-finance', isBuiltin: false, name: '账单', icon: 'finance', color: '#0891b2',
      sortOrder: 30, enabled: true, foldInFocused: true, muteNotifications: true,
      autoRule: { sendersAndDomains: ['@bank.example'], subjectKeywords: ['账单'], accountIds: [] },
      inboxUnreadCount: 1, inboxTotalCount: 4, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
    },
  ]
}

describe('CategoriesPane', () => {
  it('lists built-in and custom categories, creates a custom category, toggles enabled, and deletes a custom category', async () => {
    const user = userEvent.setup()
    const client = testClient()
    let catalog = initialCategories()
    client.listMailCategories.mockImplementation(async () => catalog)
    client.createMailCategory.mockImplementation(async (request) => {
      const created: MailCategoryDef = {
        id: 'cat-research',
        isBuiltin: false,
        name: request.name,
        icon: request.icon,
        color: request.color,
        sortOrder: 40,
        enabled: true,
        foldInFocused: request.foldInFocused ?? true,
        muteNotifications: request.muteNotifications ?? false,
        ...(request.autoRule ? { autoRule: request.autoRule } : {}),
        inboxUnreadCount: 0,
        inboxTotalCount: 0,
        createdAt: '2026-01-02T00:00:00Z',
        updatedAt: '2026-01-02T00:00:00Z',
      }
      catalog = [...catalog, created]
      return created
    })
    client.updateMailCategory.mockImplementation(async (request) => {
      catalog = catalog.map((c) => (c.id === request.id ? { ...c, enabled: request.enabled ?? c.enabled } : c))
      return catalog.find((c) => c.id === request.id)!
    })
    client.deleteMailCategory.mockImplementation(async (id) => {
      catalog = catalog.filter((c) => c.id !== id)
    })

    render(<CategoriesPane client={client} />)

    expect(await screen.findByText('个人')).toBeInTheDocument()
    expect(screen.getByText('账单')).toBeInTheDocument()
    expect(screen.getByText('静音通知')).toBeInTheDocument()
    expect(screen.getByText('自动归类')).toBeInTheDocument()

    // Create a custom category via dialog.
    await user.click(screen.getByRole('button', { name: '新建分类' }))
    const nameInput = await screen.findByLabelText('名称')
    await user.type(nameInput, '学术')
    await user.click(screen.getByRole('button', { name: '创建分类' }))
    await waitFor(() => expect(client.createMailCategory).toHaveBeenCalledWith(
      expect.objectContaining({ name: '学术' }),
    ))
    expect(await screen.findByText('学术')).toBeInTheDocument()

    // Toggle built-in Notifications off.
    const toggleNotif = screen.getByRole('switch', { name: '启用或停用分类「通知」' })
    await user.click(toggleNotif)
    await waitFor(() => expect(client.updateMailCategory).toHaveBeenCalledWith({
      id: 'notifications',
      enabled: false,
    }))

    // Delete custom category '账单' with confirmation dialog.
    await user.click(screen.getByRole('button', { name: '删除「账单」' }))
    await user.click(await screen.findByRole('button', { name: '删除分类' }))
    await waitFor(() => expect(client.deleteMailCategory).toHaveBeenCalledWith('cat-finance'))
  })
})
