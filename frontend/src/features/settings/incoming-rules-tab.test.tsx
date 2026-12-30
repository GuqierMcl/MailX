import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { render as baseRender, screen, waitFor } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import type { MailRule, MailTag } from '@/generated/accounts'
import { createQueryClient } from '@/lib/query-client'
import { removedByUser } from '@/features/mail/own-removals'
import { IncomingRulesTab } from './incoming-rules-tab'
import { normalizeRuleSubject, type MailRulePrefill } from './mail-rule-utils'

function sampleRule(overrides: Partial<MailRule> = {}): MailRule {
  return {
    id: '00000000-0000-4000-8000-000000000001',
    name: '财务发票自动分流',
    enabled: true,
    sortOrder: 0,
    accountId: null,
    matchMode: 'all',
    conditions: [
      { field: 'subject', op: 'contains', values: ['发票', 'Invoice'] },
    ],
    actions: {
      tagIds: ['tag-finance'],
      skipInbox: true,
      moveToFolderId: null,
      markRead: false,
      markStarred: false,
      muteNotification: true,
      moveToTrash: false,
      setCategory: null,
    },
    stopProcessing: true,
    hitCount: 12,
    lastHitAt: '2026-10-18T08:00:00.000Z',
    unresolvedFolderName: null,
    createdAt: '2026-10-01T00:00:00.000Z',
    updatedAt: '2026-10-18T08:00:00.000Z',
    ...overrides,
  }
}

function renderTab(options: {
  rules?: MailRule[]
  tags?: MailTag[]
  pendingDraft?: { draft: MailRulePrefill; nonce: number } | null
  aiConfigured?: boolean
  excludedAiAccounts?: string[]
} = {}) {
  const account = exampleAccount({ id: 'acc-1', displayName: '工作邮箱', emailAddress: 'me@example.com' })
  const client = testClient([account])
  if (options.excludedAiAccounts?.length) {
    const baseGetSettings = client.getSettings.getMockImplementation()
    client.getSettings.mockImplementation(async () => {
      const snap = await baseGetSettings!()
      return {
        ...snap,
        settings: {
          ...snap.settings,
          assistant: {
            ...snap.settings.assistant,
            excludedAccounts: options.excludedAiAccounts!,
          },
        },
      }
    })
  }
  if (options.aiConfigured) {
    client.aiState.mockResolvedValue({
      connections: [{
        id: 'conn-1',
        providerId: 'openai',
        name: 'OpenAI',
        protocol: 'openaiCompatible',
        baseUrl: 'https://api.openai.com/v1',
        useProxy: false,
        hasKey: true,
      }],
      defaultModel: {
        connectionId: 'conn-1',
        modelId: 'gpt-4.1',
        name: 'GPT-4.1',
        contextLength: 128000,
        outputLength: 4096,
      },
      translationModel: null,
      route: { kind: 'direct' },
      proxyPasswordSet: false,
    })
  }
  let currentRules = [...(options.rules ?? [])]
  const tags: MailTag[] = options.tags ?? [{
    id: 'tag-finance',
    name: '财务',
    color: '#2563eb',
    sortOrder: 0,
    unreadCount: 0,
    totalCount: 0,
    createdAt: '2026-10-01T00:00:00.000Z',
    updatedAt: '2026-10-01T00:00:00.000Z',
  }]

  client.listMailRules.mockImplementation(async () => currentRules)
  client.listMailTags.mockResolvedValue(tags)
  client.upsertMailRule.mockImplementation(async (request) => {
    const saved: MailRule = {
      id: request.id ?? '00000000-0000-4000-8000-000000000099',
      name: request.name,
      enabled: request.enabled,
      sortOrder: currentRules.length,
      accountId: request.accountId,
      matchMode: request.matchMode,
      conditions: request.conditions,
      actions: request.actions,
      stopProcessing: request.stopProcessing,
      hitCount: 0,
      lastHitAt: null,
      unresolvedFolderName: null,
      createdAt: '2026-10-18T10:00:00.000Z',
      updatedAt: '2026-10-18T10:00:00.000Z',
    }
    const idx = currentRules.findIndex((r) => r.id === saved.id)
    if (idx >= 0) currentRules[idx] = saved
    else currentRules = [...currentRules, saved]
    return saved
  })
  client.reorderMailRules.mockImplementation(async (ruleIds) => {
    const byId = new Map(currentRules.map((r) => [r.id, r]))
    currentRules = ruleIds.map((id, sortOrder) => ({ ...byId.get(id)!, sortOrder }))
    return currentRules
  })

  const queryClient = createQueryClient()
  baseRender(
    <QueryClientProvider client={queryClient}>
      <IncomingRulesTab client={client} pendingDraft={options.pendingDraft ?? null} />
      <Toaster />
    </QueryClientProvider>,
  )
  return { client }
}

afterEach(() => vi.restoreAllMocks())

describe('incoming mail rules tab', () => {
  it('strips reply/forward prefixes for subject suggestions', () => {
    expect(normalizeRuleSubject('Re: 回复：Fwd: 10月账单发票')).toBe('10月账单发票')
  })

  it('lists rules with hit stats, unresolved folder badge, priority reorder, and manual preview/run', async () => {
    const r1 = sampleRule()
    const r2 = sampleRule({
      id: '00000000-0000-4000-8000-000000000002',
      name: '账单归档',
      sortOrder: 1,
      accountId: 'acc-1',
      hitCount: 0,
      lastHitAt: null,
      unresolvedFolderName: 'Archive2026',
    })
    const { client } = renderTab({ rules: [r1, r2] })
    client.previewMailRule.mockResolvedValue({
      totalMatched: 3,
      actionableCount: 3,
      capped: false,
      samples: [{
        id: 'msg-1',
        accountId: 'acc-1',
        from: { name: 'AWS Billing', address: 'billing@aws.com' },
        subject: 'Invoice #1024',
        receivedAt: '2026-10-18T09:00:00.000Z',
      }],
    })
    // A rule may move any message to Trash, including the open one.
    const known: boolean[] = []
    client.runMailRule.mockImplementation(async () => {
      known.push(removedByUser(client, { id: 'any', folderId: 'inbox' }))
      return { matchedCount: 3, appliedCount: 3, capped: false }
    })

    expect(await screen.findByText('财务发票自动分流')).toBeInTheDocument()
    expect(screen.getByText(/本机已命中 12 次/)).toBeInTheDocument()
    expect(screen.getByText('目标文件夹待同步：Archive2026')).toBeInTheDocument()

    // Reorder first rule downward.
    await userEvent.click(screen.getByRole('button', { name: '下移规则 财务发票自动分流' }))
    await waitFor(() => expect(client.reorderMailRules).toHaveBeenCalledWith([r2.id, r1.id]))

    // Open manual preview & execute.
    await userEvent.click(screen.getByRole('button', { name: '对现有收件箱运行规则 财务发票自动分流' }))
    expect(await screen.findByText('共匹配 3 封邮件，本次将处理最新的 3 封。')).toBeInTheDocument()
    expect(screen.getByText('Invoice #1024')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '立即应用（3 封）' }))
    await waitFor(() => expect(client.runMailRule).toHaveBeenCalledWith({
      ruleId: r1.id,
      draft: null,
      includeArchived: false,
    }))
    expect(known).toEqual([true])
  })

  it('constrains rule preview dialog width when sample subjects and senders are very long', async () => {
    const r1 = sampleRule()
    const { client } = renderTab({ rules: [r1] })
    const longSender = `very-long-automated-notification-sender-${'x'.repeat(120)}@example.com`
    const longSubject = `unbreakable_subject_${'A'.repeat(240)}`
    client.previewMailRule.mockResolvedValue({
      totalMatched: 70,
      actionableCount: 70,
      capped: false,
      samples: [{
        id: 'msg-long',
        accountId: 'acc-1',
        from: { name: longSender, address: longSender },
        subject: longSubject,
        receivedAt: '2026-10-18T09:00:00.000Z',
      }],
    })
    client.runMailRule.mockResolvedValue({ matchedCount: 70, appliedCount: 70, capped: false })

    await userEvent.click(await screen.findByRole('button', { name: '对现有收件箱运行规则 财务发票自动分流' }))
    const subjectEl = await screen.findByText(longSubject)
    const senderEl = screen.getByText(longSender)
    const dialogContent = subjectEl.closest('[data-slot="dialog-content"]')
    const sampleRow = subjectEl.closest('li')

    expect(dialogContent).not.toBeNull()
    expect(dialogContent).toHaveClass('grid-cols-1')
    expect(sampleRow).toHaveClass('min-w-0')
    expect(senderEl).toHaveClass('min-w-0', 'truncate')
    expect(subjectEl).toHaveClass('truncate')

    expect(screen.getByRole('button', { name: '取消' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '立即应用（70 封）' }))
    await waitFor(() => expect(client.runMailRule).toHaveBeenCalledWith({
      ruleId: r1.id,
      draft: null,
      includeArchived: false,
    }))
  })

  it('creates a multi-keyword rule with smart stopProcessing default and supports prefill subject chip', async () => {
    const { client } = renderTab({
      pendingDraft: {
        nonce: 1,
        draft: {
          accountId: 'acc-1',
          senderAddress: 'billing@aws.com',
          senderName: 'AWS Billing',
          subjectSuggestion: '10月云账单',
        },
      },
    })

    // Dialog opens automatically with prefilled name and 1-click subject chip.
    const nameInput = await screen.findByLabelText('规则名称')
    expect(nameInput).toHaveValue('AWS Billing')
    const stopSwitch = screen.getByRole('switch', { name: '命中后停止匹配后续规则' })
    expect(stopSwitch).toHaveAttribute('aria-checked', 'false')

    // Clicking the subject suggestion chip adds a subject condition.
    await userEvent.click(screen.getByRole('button', { name: '添加当前主题条件' }))
    expect(screen.getByText('10月云账单')).toBeInTheDocument()

    // Checking Skip Inbox automatically flips smart default stopProcessing -> true.
    await userEvent.click(screen.getByText('跳过收件箱（本机归档）'))
    expect(stopSwitch).toHaveAttribute('aria-checked', 'true')

    // Select a tag and save.
    await userEvent.click(screen.getByRole('button', { name: '财务' }))
    await userEvent.click(screen.getByRole('button', { name: '保存' }))

    await waitFor(() => expect(client.upsertMailRule).toHaveBeenCalledWith(expect.objectContaining({
      name: 'AWS Billing',
      accountId: 'acc-1',
      stopProcessing: true,
      conditions: [
        { field: 'from', op: 'equals', values: ['billing@aws.com'] },
        { field: 'subject', op: 'contains', values: ['10月云账单'] },
      ],
      actions: expect.objectContaining({
        tagIds: ['tag-finance'],
        skipInbox: true,
      }),
    })))
  })

  it('hides the AI natural-language bar in MailRuleDialog when AI is not configured', async () => {
    renderTab({
      aiConfigured: false,
      pendingDraft: { nonce: 1, draft: { accountId: 'acc-1', senderAddress: 'a@b.com' } },
    })
    await screen.findByLabelText('规则名称')
    expect(screen.queryByPlaceholderText('用一句话描述你想自动处理的邮件，或继续微调当前表单…')).not.toBeInTheDocument()
  })

  it('hides the AI natural-language bar in MailRuleDialog when the rule account is excluded from AI', async () => {
    renderTab({
      aiConfigured: true,
      excludedAiAccounts: ['acc-1'],
      pendingDraft: { nonce: 2, draft: { accountId: 'acc-1', senderAddress: 'secret@b.com' } },
    })
    await screen.findByLabelText('规则名称')
    expect(screen.queryByPlaceholderText('用一句话描述你想自动处理的邮件，或继续微调当前表单…')).not.toBeInTheDocument()
  })

  it('fills rule form via AI with consent retry, inline dry-run preview, and creates pending new tags only on Save', async () => {
    const { client } = renderTab({
      aiConfigured: true,
      pendingDraft: { nonce: 1, draft: { accountId: 'acc-1', senderAddress: 'billing@aws.com' } },
    })
    client.generateMailRuleDraft
      .mockResolvedValueOnce({ needsConsent: true, draft: null })
      .mockResolvedValueOnce({
        needsConsent: false,
        draft: {
          name: 'AWS 账单归档',
          accountId: 'acc-1',
          matchMode: 'all',
          conditions: [{ field: 'from', op: 'domainEquals', values: ['aws.com'] }],
          tagIds: ['tag-finance'],
          newTagNames: ['云账单'],
          skipInbox: true,
          moveToFolderId: null,
          markRead: true,
          markStarred: false,
          muteNotification: true,
          moveToTrash: false,
          setCategory: null,
          stopProcessing: true,
        },
      })
    client.previewMailRule.mockResolvedValue({
      totalMatched: 4,
      actionableCount: 4,
      capped: false,
      samples: [],
    })
    client.createMailTag.mockResolvedValue({
      id: 'tag-cloud-new',
      name: '云账单',
      color: '#10b981',
      sortOrder: 1,
      unreadCount: 0,
      totalCount: 0,
      createdAt: '2026-10-18T10:00:00.000Z',
      updatedAt: '2026-10-18T10:00:00.000Z',
    })

    const aiInput = await screen.findByPlaceholderText('用一句话描述你想自动处理的邮件，或继续微调当前表单…')
    await userEvent.type(aiInput, '把 AWS 账单打上财务和云账单标签并跳过收件箱')
    await userEvent.click(screen.getByRole('button', { name: '生成表单' }))

    // First attempt requires consent -> grant consent for 'summary' -> retries generateMailRuleDraft.
    const agreeButton = await screen.findByRole('button', { name: '同意' })
    await userEvent.click(agreeButton)

    await waitFor(() => expect(client.assistantGrantConsent).toHaveBeenCalledWith('summary'))
    await waitFor(() => expect(client.generateMailRuleDraft).toHaveBeenCalledTimes(2))
    expect(await screen.findByLabelText('规则名称')).toHaveValue('AWS 账单归档')
    expect(await screen.findByText('待新建：#云账单')).toBeInTheDocument()
    expect(await screen.findByText('试运行预览：当前收件箱将匹配 4 封邮件')).toBeInTheDocument()

    // Pending tag has NOT been created yet!
    expect(client.createMailTag).not.toHaveBeenCalled()

    // Opening the preview dialog while pendingNewTags exist disables Run Now so no partial/fabricated mutation runs.
    await userEvent.click(screen.getByRole('button', { name: '查看样本并执行' }))
    expect(await screen.findByText('请先保存规则以创建待新建的标签，再对现有收件箱执行。')).toBeInTheDocument()
    const runBtn = screen.getByRole('button', { name: /立即应用/ })
    expect(runBtn).toBeDisabled()
    expect(client.runMailRule).not.toHaveBeenCalled()
    // Close preview dialog, then Cancel the rule dialog -> still zero tags created.
    const cancelBtns = screen.getAllByRole('button', { name: '取消' })
    await userEvent.click(cancelBtns[cancelBtns.length - 1]!)
    await userEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(client.createMailTag).not.toHaveBeenCalled()
    expect(client.upsertMailRule).not.toHaveBeenCalled()

    // Reopen via New Rule button, generate again, and click Save -> pending tag is created and included in upsertMailRule.
    client.generateMailRuleDraft.mockResolvedValueOnce({
      needsConsent: false,
      draft: {
        name: 'AWS 账单归档',
        accountId: 'acc-1',
        matchMode: 'all',
        conditions: [{ field: 'from', op: 'domainEquals', values: ['aws.com'] }],
        tagIds: ['tag-finance'],
        newTagNames: ['云账单'],
        skipInbox: true,
        moveToFolderId: null,
        markRead: true,
        markStarred: false,
        muteNotification: true,
        moveToTrash: false,
        setCategory: null,
        stopProcessing: true,
      },
    })
    await userEvent.click(screen.getByRole('button', { name: '新建规则' }))
    const aiInput2 = await screen.findByPlaceholderText('用一句话描述你想自动处理的邮件，或继续微调当前表单…')
    await userEvent.type(aiInput2, 'AWS 账单')
    await userEvent.click(screen.getByRole('button', { name: '生成表单' }))
    await screen.findByText('待新建：#云账单')
    expect(client.createMailTag).not.toHaveBeenCalled()

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.createMailTag).toHaveBeenCalledWith(expect.objectContaining({ name: '云账单' })))
    await waitFor(() => expect(client.upsertMailRule).toHaveBeenCalledWith(expect.objectContaining({
      name: 'AWS 账单归档',
      actions: expect.objectContaining({
        tagIds: ['tag-finance', 'tag-cloud-new'],
      }),
    })))
  })
})
