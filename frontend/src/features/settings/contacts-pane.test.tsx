import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { DEFAULT_NOTIFICATIONS } from '@/features/notifications/defaults'
import { render as baseRender, screen, waitFor, within } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import type { ContactAggregation, SenderRule, SenderRulesSnapshot } from '@/generated/accounts'
import { createQueryClient, contactKeys, mailKeys } from '@/lib/query-client'
import { ContactsPane } from './contacts-pane'

const rule = (address: string, name: string | null, overrides: Partial<ContactAggregation> = {}): ContactAggregation =>
  ({ address, name, messageCount: 5, latestReceivedAt: '2020-03-04T08:00:00.000Z', createdAt: '2026-10-01T00:00:00.000Z', ...overrides })

const senderRule = (address: string, name: string | null, overrides: Partial<SenderRule> = {}): SenderRule => ({
  address,
  name,
  isPriority: true,
  isBlocked: false,
  messageCount: 4,
  latestReceivedAt: '2020-03-04T08:00:00.000Z',
  updatedAt: '2026-10-02T00:00:00.000Z',
  ...overrides,
})

function setup(
  aggregations: ContactAggregation[],
  senderSnapshot: SenderRulesSnapshot = { rules: [], ownAddresses: ['me@example.com'] },
  onViewContact?: (person: { address: string; senderName?: string | null; name: string | null }) => void,
) {
  const client = testClient()
  let current = aggregations
  let currentRules = senderSnapshot.rules.map((item) => ({ ...item }))

  client.listContactAggregations.mockImplementation(async () => current)
  client.setContactAggregation.mockImplementation(async (address, aggregated, options) => {
    const key = address.trim().toLowerCase()
    const senderKey = options?.senderName?.trim().toLowerCase() ?? ''
    if (!aggregated) {
      const removed = current.filter((item) => item.address === key && (item.senderName?.trim().toLowerCase() ?? '') === senderKey)
      current = current.filter((item) => !(item.address === key && (item.senderName?.trim().toLowerCase() ?? '') === senderKey))
      return removed.map((item) => ({ address: item.address, ...(item.senderName ? { senderName: item.senderName } : {}), ...(item.customName ? { customName: item.customName } : {}) }))
    }
    if (!senderKey) {
      current = current.filter((item) => item.address !== key)
      current = [...current, rule(key, null, {
        customName: options?.customName?.trim() || undefined,
        groupBySubject: options?.groupBySubject,
        displayName: options?.customName?.trim() || key,
        messageCount: 0,
        latestReceivedAt: null,
      })]
    }
    return []
  })
  client.renameContactAggregation.mockImplementation(async (address, customName, senderName) => {
    const key = address.trim().toLowerCase()
    const senderKey = senderName?.trim().toLowerCase() ?? ''
    const trimmed = customName?.trim() || undefined
    current = current.map((item) => {
      if (item.address !== key || (item.senderName?.trim().toLowerCase() ?? '') !== senderKey) return item
      const nextDisplay = trimmed ?? item.senderName ?? (item.multiSenderAddress ? item.address : item.name) ?? item.address
      return { ...item, customName: trimmed, displayName: nextDisplay }
    })
    return current.find((item) => item.address === key && (item.senderName?.trim().toLowerCase() ?? '') === senderKey)!
  })

  client.listSenderRules.mockImplementation(async () => ({
    rules: currentRules,
    ownAddresses: senderSnapshot.ownAddresses,
  }))
  client.setSenderRule.mockImplementation(async (address, isPriority, isBlocked, options) => {
    const key = address.trim().toLowerCase()
    const existing = currentRules.find((item) => item.address === key)
    const previous = {
      isPriority: existing?.isPriority ?? false,
      isBlocked: existing?.isBlocked ?? false,
      ...(existing?.categoryOverride ? { categoryOverride: existing.categoryOverride } : {}),
      showInMainList: Boolean(existing?.showInMainList),
    }
    const categoryOverride = options?.categoryOverride ?? null
    const showInMainList = Boolean(options?.showInMainList)
    if (!isPriority && !isBlocked && !categoryOverride && !showInMainList) {
      currentRules = currentRules.filter((item) => item.address !== key)
    } else if (existing) {
      existing.isPriority = isPriority
      existing.isBlocked = isBlocked
      existing.categoryOverride = categoryOverride ?? undefined
      existing.showInMainList = showInMainList
    } else {
      currentRules = [
        ...currentRules,
        senderRule(key, null, {
          isPriority,
          isBlocked,
          ...(categoryOverride ? { categoryOverride } : {}),
          showInMainList,
          messageCount: 0,
          latestReceivedAt: null,
        }),
      ]
    }
    return previous
  })

  const queryClient = createQueryClient()
  const invalidate = vi.spyOn(queryClient, 'invalidateQueries')
  baseRender(
    <QueryClientProvider client={queryClient}>
      <ContactsPane client={client} onViewContact={onViewContact} />
      <Toaster />
    </QueryClientProvider>,
  )
  return { client, invalidate }
}

afterEach(() => vi.restoreAllMocks())

describe('contacts settings page', () => {
  it('lists priority and blocked rules across tabs, supports manual input suggestions and validation, and opens contact mail', async () => {
    const onViewContact = vi.fn()
    const { client } = setup(
      [],
      {
        ownAddresses: ['me@example.com'],
        rules: [
          senderRule('vip@example.com', 'Alice', { isPriority: true, isBlocked: false, messageCount: 8 }),
          senderRule('spam@example.com', 'Spammer', { isPriority: false, isBlocked: true, messageCount: 2 }),
        ],
      },
      onViewContact,
    )
    client.suggestContacts.mockResolvedValue([
      { name: 'Carol', address: 'carol@example.com' },
    ])

    // Incoming rules tab is selected initially; switch to Priority tab to inspect priority senders.
    expect(await screen.findByRole('tab', { name: '收信规则' })).toHaveAttribute('aria-selected', 'true')
    const priorityTab = screen.getByRole('tab', { name: '优先 (1)' })
    expect(screen.getByRole('tab', { name: '已屏蔽 (1)' })).toBeInTheDocument()
    await userEvent.click(priorityTab)
    expect(await screen.findByText('Alice')).toBeInTheDocument()
    expect(screen.getByText('vip@example.com')).toBeInTheDocument()

    // Clicking "查看此联系人的邮件" forwards contact to opener.
    await userEvent.click(screen.getByRole('button', { name: '查看此联系人的邮件' }))
    expect(onViewContact).toHaveBeenCalledWith({ address: 'vip@example.com', name: 'Alice' })

    // Invalid / wildcard / malformed domain addresses show inline error without calling setSenderRule.
    const input = screen.getByPlaceholderText('输入完整邮箱地址添加…')
    for (const bad of ['*@example.com', 'a@.com', 'a@b..c']) {
      await userEvent.clear(input)
      await userEvent.type(input, bad)
      await userEvent.click(screen.getByRole('button', { name: '添加' }))
      expect(await screen.findByRole('alert')).toHaveTextContent('暂不支持通配符或整域规则')
    }
    expect(client.setSenderRule).not.toHaveBeenCalled()

    // Autocomplete suggestion adds priority sender immediately.
    await userEvent.clear(input)
    await userEvent.type(input, 'carol')
    const option = await screen.findByRole('button', { name: /carol@example\.com/ })
    await userEvent.pointer({ keys: '[MouseLeft>]', target: option })
    await waitFor(() => expect(client.setSenderRule).toHaveBeenCalledWith('carol@example.com', true, false))

    // Switching to Blocked tab blocks blocking own address and supports unblock.
    await userEvent.click(screen.getByRole('tab', { name: '已屏蔽 (1)' }))
    expect(await screen.findByText('Spammer')).toBeInTheDocument()
    await userEvent.clear(input)
    await userEvent.type(input, 'me@example.com')
    await userEvent.click(screen.getByRole('button', { name: '添加' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('不能屏蔽自己的邮箱地址')
    await userEvent.click(screen.getByRole('button', { name: '解除屏蔽 Spammer' }))
    await waitFor(() => expect(client.setSenderRule).toHaveBeenCalledWith('spam@example.com', false, false))
  })

  it('lists each grouped contact with name, address and message count', async () => {
    setup([rule('wang@example.com', '王芳', { messageCount: 12 }), rule('news@example.com', null, { messageCount: 3, latestReceivedAt: null })])
    await userEvent.click(await screen.findByRole('tab', { name: /邮件聚合/ }))
    const group = await screen.findByRole('group', { name: '邮件聚合' })
    expect(within(group).getByText(/按发件人或主题聚合/)).toBeInTheDocument()
    const items = screen.getAllByRole('listitem')
    expect(items).toHaveLength(2)
    expect(within(items[0]).getByText('王芳')).toBeInTheDocument()
    expect(within(items[0]).getByText('wang@example.com')).toBeInTheDocument()
    expect(within(items[0]).getByText(/^12 封邮件 · 最近 /)).toBeInTheDocument()
    expect(within(items[1]).getByText('news@example.com')).toBeInTheDocument()
    expect(within(items[1]).getByText('3 封邮件')).toBeInTheDocument()
  })

  it('stops grouping a contact and refreshes the page and the lists', async () => {
    const { client, invalidate } = setup([rule('wang@example.com', '王芳'), rule('li@example.com', '李雷')])
    await userEvent.click(await screen.findByRole('tab', { name: /邮件聚合/ }))
    await userEvent.click(await screen.findByRole('button', { name: '取消聚合 王芳' }))
    expect(client.setContactAggregation).toHaveBeenCalledWith('wang@example.com', false)
    await waitFor(() => expect(screen.queryByText('王芳')).not.toBeInTheDocument())
    expect(screen.getByText('李雷')).toBeInTheDocument()
    expect(invalidate).toHaveBeenCalledWith({ queryKey: contactKeys.aggregations() })
    expect(invalidate).toHaveBeenCalledWith({ queryKey: mailKeys.emailLists() })
  })

  it('changes the grouping mode while retaining the rule name', async () => {
    const { client } = setup([rule('wang@example.com', '王芳', { customName: '好友', groupBySubject: true })])
    await userEvent.click(await screen.findByRole('tab', { name: /邮件聚合/ }))
    const mode = await screen.findByRole('combobox', { name: '好友 的聚合粒度' })
    expect(mode).toHaveTextContent('同发件人下按主题分别聚合')
    await userEvent.click(mode)
    await userEvent.click(await screen.findByRole('option', { name: '按发件人合并为一行' }))
    await waitFor(() => expect(client.setContactAggregation).toHaveBeenCalledWith('wang@example.com', true, {
      customName: '好友', groupBySubject: false,
    }))
  })

  it('says so when stopping fails and keeps the contact', async () => {
    const { client } = setup([rule('wang@example.com', '王芳')])
    client.setContactAggregation.mockRejectedValue(new Error('io'))
    await userEvent.click(await screen.findByRole('tab', { name: /邮件聚合/ }))
    await userEvent.click(await screen.findByRole('button', { name: '取消聚合 王芳' }))
    expect((await screen.findAllByText('无法取消聚合')).length).toBeGreaterThan(0)
    expect(screen.getByText('王芳')).toBeInTheDocument()
  })

  it('explains how to add contacts when there are none', async () => {
    setup([])
    await userEvent.click(await screen.findByRole('tab', { name: '邮件聚合' }))
    expect(await screen.findByText('还没有聚合的联系人')).toBeInTheDocument()
    expect(screen.getByText(/在邮件上点右键即可添加/)).toBeInTheDocument()
    expect(screen.queryByRole('listitem')).not.toBeInTheDocument()
  })

  it('shows a retryable error when the rules cannot be read while keeping muted senders available', async () => {
    const client = testClient()
    client.listContactAggregations.mockRejectedValueOnce(new Error('io')).mockResolvedValue([rule('wang@example.com', '王芳')])
    baseRender(<QueryClientProvider client={createQueryClient()}><ContactsPane client={client} /></QueryClientProvider>)

    await userEvent.click(await screen.findByRole('tab', { name: '静音通知' }))
    expect(await screen.findByText('还没有静音的发件人')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('tab', { name: '邮件聚合' }))
    expect(await screen.findByText('无法读取聚合的联系人')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    expect(await screen.findByText('王芳')).toBeInTheDocument()
  })

  it('lists muted senders, resolves known contact names, and lets the user unmute or see save errors', async () => {
    const { client } = setup([rule('wang@example.com', '王芳')])
    await client.updateSettings({
      notifications: {
        ...DEFAULT_NOTIFICATIONS,
        mutedSenders: ['wang@example.com', 'alerts@service.example'],
      },
    })
    client.updateSettings.mockClear()

    await userEvent.click(await screen.findByRole('tab', { name: /静音通知/ }))
    expect(await screen.findByText('alerts@service.example')).toBeInTheDocument()
    const mutedSection = screen.getByRole('group', { name: '静音通知' })
    expect(within(mutedSection).getByText('王芳')).toBeInTheDocument()
    expect(within(mutedSection).getByText('wang@example.com')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '恢复 王芳 的通知' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({
      notifications: expect.objectContaining({ mutedSenders: ['alerts@service.example'] }),
    }))
    await waitFor(() => expect(within(mutedSection).queryByText('wang@example.com')).not.toBeInTheDocument())

    client.updateSettings.mockRejectedValueOnce(new Error('disk full'))
    await userEvent.click(screen.getByRole('button', { name: '恢复 alerts@service.example 的通知' }))
    expect(await within(mutedSection).findByRole('alert')).toHaveTextContent('设置保存失败')
  })

  it('lists custom category rules in the Categories tab and allows resetting to automatic', async () => {
    const { client } = setup([], {
      rules: [
        senderRule('alerts@service.example', 'Service Alerts', {
          isPriority: false,
          categoryOverride: 'notifications',
          detectedCategory: 'notifications',
          showInMainList: true,
        }),
      ],
      ownAddresses: [],
    })
    await userEvent.click(await screen.findByRole('tab', { name: '分类 (1)' }))
    expect(await screen.findByText('Service Alerts')).toBeInTheDocument()
    expect(screen.getByRole('switch', { name: '将 Service Alerts 显示在主列表' })).toBeChecked()

    await userEvent.click(screen.getByRole('button', { name: '恢复 Service Alerts 为自动判断' }))
    await waitFor(() => expect(client.setSenderRule).toHaveBeenCalledWith('alerts@service.example', false, false))
  })

  it('shows sub-sender scope, lets the user edit or clear custom names, and confirms multi-sender manual additions', async () => {
    const onViewContact = vi.fn()
    const { client } = setup([
      rule('notifications@github.com', 'dependabot[bot]', {
        senderName: 'dependabot[bot]',
        displayName: 'dependabot[bot]',
        multiSenderAddress: true,
        messageCount: 4,
      }),
      rule('notifications@github.com', 'Alice', {
        senderName: 'Alice',
        displayName: 'Alice',
        multiSenderAddress: true,
        messageCount: 2,
      }),
    ], undefined, onViewContact)

    await userEvent.click(await screen.findByRole('tab', { name: /邮件聚合/ }))
    const items = await screen.findAllByRole('listitem')
    expect(items).toHaveLength(2)
    expect(within(items[0]).getByText('仅发件人「dependabot[bot]」 · notifications@github.com')).toBeInTheDocument()

    // Clicking "查看此联系人的邮件" passes senderName for sub-sender rules.
    await userEvent.click(within(items[0]).getByRole('button', { name: '查看此联系人的邮件' }))
    expect(onViewContact).toHaveBeenCalledWith({
      address: 'notifications@github.com',
      senderName: 'dependabot[bot]',
      name: 'dependabot[bot]',
    })

    // Rename sub-sender rule and clear back to default.
    await userEvent.click(screen.getByRole('button', { name: '编辑 dependabot[bot] 的显示名称' }))
    const dialog = await screen.findByRole('dialog', { name: '编辑聚合显示名称' })
    const nameInput = within(dialog).getByLabelText('显示名称')
    await userEvent.type(nameInput, '依赖机器人')
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() =>
      expect(client.renameContactAggregation).toHaveBeenCalledWith('notifications@github.com', '依赖机器人', 'dependabot[bot]'),
    )
    expect(await screen.findByText('依赖机器人')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '编辑 依赖机器人 的显示名称' }))
    const dialog2 = await screen.findByRole('dialog', { name: '编辑聚合显示名称' })
    const nameInput2 = within(dialog2).getByLabelText('显示名称')
    await userEvent.clear(nameInput2)
    await userEvent.click(within(dialog2).getByRole('button', { name: '保存' }))
    await waitFor(() =>
      expect(client.renameContactAggregation).toHaveBeenLastCalledWith('notifications@github.com', null, 'dependabot[bot]'),
    )

    // Manually adding a multi-sender address prompts for confirmation and custom name.
    client.inspectContactAggregation.mockResolvedValueOnce({
      address: 'notifications@github.com',
      distinctSenderNames: ['Alice', 'dependabot[bot]'],
      distinctSenderCount: 2,
      isSharedAddress: true,
      existingSubRuleCount: 2,
      hasAddressRule: false,
    })
    const addInput = screen.getByPlaceholderText('输入完整邮箱地址添加…')
    await userEvent.type(addInput, 'notifications@github.com')
    await userEvent.click(screen.getByRole('button', { name: '添加' }))
    const confirmDialog = await screen.findByRole('dialog', { name: '聚合此邮箱地址的全部邮件' })
    expect(within(confirmDialog).getByText(/合并取代现有的 2 条单发件人聚合规则/)).toBeInTheDocument()
    await userEvent.type(within(confirmDialog).getByLabelText('聚合显示名称（可选）'), 'GitHub 全部')
    await userEvent.click(within(confirmDialog).getByRole('button', { name: '确认聚合' }))
    await waitFor(() =>
      expect(client.setContactAggregation).toHaveBeenCalledWith('notifications@github.com', true, { customName: 'GitHub 全部', groupBySubject: false }),
    )
  })

  it('toggles automatic sender grouping and manages excluded contacts in the grouped tab', async () => {
    const { client } = setup([
      rule('boss@example.com', 'Boss', {
        displayName: 'Boss',
        groupBySubject: false,
        exempt: true,
        messageCount: 4,
      }),
    ])
    const base = await client.getSettings()
    let autoGroupSenders = false
    client.getSettings.mockImplementation(async () => ({
      ...base,
      settings: {
        ...base.settings,
        mail: { ...base.settings.mail, autoGroupSenders },
      },
    }))
    client.updateSettings.mockImplementation(async (patch) => {
      if (patch.mail?.autoGroupSenders !== undefined) {
        autoGroupSenders = Boolean(patch.mail.autoGroupSenders)
      }
      return {
        ...base,
        settings: {
          ...base.settings,
          mail: { ...base.settings.mail, autoGroupSenders },
        },
      }
    })

    await userEvent.click(await screen.findByRole('tab', { name: /邮件聚合/ }))
    const toggle = await screen.findByRole('switch', { name: '自动聚合同一联系人的邮件' })
    expect(toggle).not.toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() =>
      expect(client.updateSettings).toHaveBeenCalledWith(
        expect.objectContaining({ mail: expect.objectContaining({ autoGroupSenders: true }) }),
      ),
    )

    // Existing exempted contact is listed under excluded contacts and can be restored.
    expect(await screen.findByText('不自动聚合的联系人')).toBeInTheDocument()
    const restoreBtn = screen.getByRole('button', { name: '恢复自动聚合 Boss' })
    await userEvent.click(restoreBtn)
    await waitFor(() =>
      expect(client.setContactAggregation).toHaveBeenCalledWith('boss@example.com', false),
    )
  })
})
