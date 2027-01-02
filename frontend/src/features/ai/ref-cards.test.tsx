import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/render'
import { TooltipProvider } from '@/components/ui/tooltip'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Contact, Draft, EmailDetail, EmailSummary, Folder, MailCategoryDef, MailRule, Template } from '@/generated/accounts'
import * as settingsRequests from '@/features/settings/settings-requests'
import { ChatEnvContext, type ChatEnv } from './chat-env'
import { Markdown } from './markdown-view'

const account = exampleAccount({ displayName: '工作邮箱' })
const MAIL = '3f2b8c1e-5d4a-4c7b-9e10-aa11bb22cc33'
const FOLDER = '9a8b7c6d-1111-4222-8333-444455556666'
const RULE = '77777777-8888-4999-8aaa-bbbbbbbbbbbb'
const DRAFT = '44444444-5555-4666-8777-888888888888'
const CONTACT = '55555555-6666-4777-8888-999999999999'
const CATEGORY = '66666666-7777-4888-8999-aaaaaaaaaaaa'
const TEMPLATE = '88888888-9999-4aaa-8bbb-cccccccccccc'

const categoryItem = (over: Partial<MailCategoryDef> = {}): MailCategoryDef => ({
  id: CATEGORY,
  isBuiltin: false,
  name: '财务账单',
  icon: 'finance',
  color: '#0891b2',
  sortOrder: 30,
  enabled: true,
  foldInFocused: true,
  muteNotifications: false,
  autoRule: {
    sendersAndDomains: ['billing.example.com'],
    subjectKeywords: ['发票'],
    accountIds: [],
  },
  inboxUnreadCount: 2,
  inboxTotalCount: 5,
  createdAt: '2026-10-01T00:00:00Z',
  updatedAt: '2026-10-01T00:00:00Z',
  ...over,
})

const templateItem = (over: Partial<Template> = {}): Template => ({
  id: TEMPLATE,
  name: '每周同步模板',
  subject: '本周进展 - {{today}}',
  to: [],
  cc: [],
  bcc: [],
  bodyHtml: '<p>你好 <span data-mailx-var="recipientName"></span>，以下是本周重点。</p>',
  bodyText: '你好，以下是本周重点。',
  images: [],
  attachments: [],
  variables: ['today', 'recipientName'],
  createdAt: '2026-10-01T00:00:00Z',
  updatedAt: '2026-10-01T00:00:00Z',
  ...over,
})

const draftItem = (over: Partial<Draft> = {}): Draft => ({
  id: DRAFT,
  accountId: account.id,
  senderAddress: null,
  origin: 'ai',
  kind: 'new',
  sourceEmailId: null,
  inReplyTo: null,
  references: null,
  to: [{ name: '李四', address: 'li@example.com' }],
  cc: [],
  bcc: [],
  subject: 'Q4 预算回复草稿',
  bodyHtml: '<p>你好</p>',
  bodyText: '你好',
  attachments: [],
  revision: 1,
  templateId: null,
  untouchedFingerprint: null,
  createdAt: '2026-10-01T00:00:00Z',
  updatedAt: '2026-10-01T00:00:00Z',
  ...over,
})

const contactItem = (over: Partial<Contact> = {}): Contact => ({
  id: CONTACT,
  bookId: 'book-1',
  displayName: '张敏',
  company: '星云科技',
  title: '产品总监',
  phone: '',
  notes: '',
  isStarred: false,
  source: 'manual',
  emails: [{ address: 'min@nebula.example', label: 'work', isPrimary: true }],
  groupIds: [],
  createdAt: '2026-10-01T00:00:00Z',
  updatedAt: '2026-10-01T00:00:00Z',
  ...over,
})

const rule = (over: Partial<MailRule> = {}): MailRule => ({
  id: RULE,
  name: '发票自动归档',
  enabled: true,
  sortOrder: 0,
  accountId: account.id,
  matchMode: 'all',
  conditions: [{ field: 'subject', op: 'contains', values: ['发票'] }],
  actions: {
    tagIds: [],
    skipInbox: true,
    moveToFolderId: null,
    markRead: true,
    markStarred: false,
    muteNotification: false,
    moveToTrash: false,
    setCategory: null,
  },
  stopProcessing: false,
  hitCount: 0,
  lastHitAt: null,
  unresolvedFolderName: null,
  createdAt: '2026-10-01T00:00:00Z',
  updatedAt: '2026-10-01T00:00:00Z',
  ...over,
})

const summary = (over: Partial<EmailSummary> = {}): EmailSummary => ({
  senderGroup: null, id: MAIL, accountId: account.id, folderId: FOLDER, subject: '第三季度账单', from: { name: '王五', address: 'wang@example.com' }, preview: '',
  receivedAt: new Date(Date.now() - 3 * 3600_000).toISOString(), isRead: false, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady',
  pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...over,
})
const detail = (over: Partial<EmailSummary> = {}): EmailDetail => ({ summary: summary(over), to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] })
const folder = (over: Partial<Folder> = {}): Folder => ({
  id: FOLDER, accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox', selectable: true, countsKnown: true, unreadCount: 4, totalCount: 10, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0, ...over,
})

function setup(
  text: string,
  {
    email = detail(),
    folders = [folder()],
    rules = [rule()],
    draft = draftItem(),
    contacts = [contactItem()],
    categories = [categoryItem()],
    templates = [templateItem()],
    withOpenContact = true,
  }: {
    email?: EmailDetail | Error
    folders?: Folder[]
    rules?: MailRule[]
    draft?: Draft | Error
    contacts?: Contact[]
    categories?: MailCategoryDef[]
    templates?: Template[]
    withOpenContact?: boolean
  } = {},
) {
  const client = testClient([account])
  client.getEmail.mockImplementation(async () => { if (email instanceof Error) throw email; return email })
  client.listMailRules.mockResolvedValue(rules)
  client.getDraft.mockImplementation(async () => { if (draft instanceof Error) throw draft; return draft })
  client.listContacts.mockResolvedValue(contacts)
  client.listMailCategories.mockResolvedValue(categories)
  client.listTemplates.mockResolvedValue({ templates, defaults: [], accountDefaults: [] })
  const env: ChatEnv = {
    client, accounts: [account], folders, onOpenEmail: vi.fn(), onOpenDraft: vi.fn(), onOpenFolder: vi.fn(),
    onOpenContact: withOpenContact ? vi.fn() : undefined,
    respond: vi.fn(), retry: vi.fn(), focusInput: vi.fn(),
    undone: new Set(), markUndone: vi.fn(), regenerate: vi.fn(), continueReply: vi.fn(), onEdit: vi.fn(),
  }
  const view = render(<TooltipProvider><ChatEnvContext value={env}><Markdown text={text} onOpenLink={vi.fn()} /></ChatEnvContext></TooltipProvider>)
  return { client, env, unmount: view.unmount }
}

describe('mail and folder references in a reply', () => {
  it('draws a mail card from local data, not from the model\'s label, and opens the mail', async () => {
    const { env } = setup(`[一封别的邮件](mailx://email/${MAIL})`)
    const card = await screen.findByRole('button', { name: '打开邮件：第三季度账单' })
    expect(card).toHaveTextContent('王五')
    expect(card).toHaveTextContent('第三季度账单')
    expect(card).toHaveTextContent('3小时前')
    expect(card.querySelector('[data-slot="unread-dot"]')).toBeInTheDocument()
    expect(screen.queryByText('一封别的邮件')).not.toBeInTheDocument()
    await userEvent.click(card)
    expect(env.onOpenEmail).toHaveBeenCalledWith({ id: MAIL, accountId: account.id })
  })

  it('shows no unread dot for a mail that was read', async () => {
    setup(`[x](mailx://email/${MAIL})`, { email: detail({ isRead: true }) })
    const card = await screen.findByRole('button', { name: '打开邮件：第三季度账单' })
    expect(card.querySelector('[data-slot="unread-dot"]')).not.toBeInTheDocument()
  })

  it('draws a chip inside a sentence', async () => {
    const { env } = setup(`先看[这封](mailx://email/${MAIL})吧。`)
    const chip = await screen.findByRole('button', { name: '打开邮件：第三季度账单' })
    expect(chip.closest('p')).toHaveTextContent(/先看.?第三季度账单吧。/)
    expect(chip).not.toHaveTextContent('王五')
    await userEvent.click(chip)
    expect(env.onOpenEmail).toHaveBeenCalledTimes(1)
  })

  it('falls back to the label as plain text when the mail cannot be found', async () => {
    const { client } = setup(`先看[旧邮件](mailx://email/${MAIL})吧。\n\n[另一封](mailx://email/${MAIL})`, { email: new Error('not found') })
    await waitFor(() => expect(client.getEmail).toHaveBeenCalled())
    expect(await screen.findByText('先看旧邮件吧。')).toBeInTheDocument()
    expect(await screen.findByText('另一封')).toBeInTheDocument()
    expect(screen.queryByRole('button')).not.toBeInTheDocument()
    expect(screen.queryByRole('link')).not.toBeInTheDocument()
  })

  it('draws a folder card with the sidebar\'s name, the account and the unread count, and opens the folder', async () => {
    const { env } = setup(`[随便叫什么](mailx://folder/${FOLDER})`)
    const card = await screen.findByRole('button', { name: '打开文件夹：收件箱' })
    expect(card).toHaveTextContent('收件箱')
    expect(card).toHaveTextContent('工作邮箱')
    expect(card).toHaveTextContent('4')
    await userEvent.click(card)
    expect(env.onOpenFolder).toHaveBeenCalledWith(folder())
  })

  it('omits unread counts on trash, drafts, sent and junk folder cards while showing archive and custom folder counts', async () => {
    const roles = [
      folder({ id: '11111111-1111-4111-8111-111111111111', name: 'Trash', role: 'trash', unreadCount: 9 }),
      folder({ id: '22222222-2222-4222-8222-222222222222', name: '草稿箱', role: 'drafts', unreadCount: 5 }),
      folder({ id: '33333333-3333-4333-8333-333333333333', name: 'Sent', role: 'sent', unreadCount: 4 }),
      folder({ id: '44444444-4444-4444-8444-444444444444', name: 'Junk', role: 'junk', unreadCount: 7 }),
      folder({ id: '55555555-5555-4555-8555-555555555555', name: 'Archive', role: 'archive', unreadCount: 3 }),
      folder({ id: '66666666-6666-4666-8666-666666666666', name: '项目', role: 'other', unreadCount: 6 }),
      folder({ id: '77777777-7777-4777-8777-777777777777', name: '待同步', role: 'other', unreadCount: 8, countsKnown: false }),
    ]
    const markdown = roles.map((item) => `[x](mailx://folder/${item.id})`).join('\n\n')
    setup(markdown, { folders: roles })

    for (const [label, unwanted] of [['已删除', '9'], ['草稿', '5'], ['已发送', '4'], ['垃圾邮件', '7'], ['待同步', '8']] as const) {
      const card = await screen.findByRole('button', { name: `打开文件夹：${label}` })
      expect(card).not.toHaveTextContent(unwanted)
      expect(card).not.toHaveTextContent('—')
    }
    expect(await screen.findByRole('button', { name: '打开文件夹：归档' })).toHaveTextContent('3')
    expect(await screen.findByRole('button', { name: '打开文件夹：项目' })).toHaveTextContent('6')
  })

  it('draws a folder chip inside a sentence', async () => {
    setup(`去[那里](mailx://folder/${FOLDER})看。`)
    const chip = await screen.findByRole('button', { name: '打开文件夹：收件箱' })
    expect(chip.closest('p')).toHaveTextContent('去收件箱看。')
  })

  it('keeps an unknown folder as plain text', () => {
    setup(`[不存在](mailx://folder/${FOLDER})`, { folders: [] })
    expect(screen.getByText('不存在')).toBeInTheDocument()
    expect(screen.queryByRole('button')).not.toBeInTheDocument()
  })

  it('keeps an unselectable folder as plain text', () => {
    setup(`[容器](mailx://folder/${FOLDER})`, { folders: [folder({ selectable: false })] })
    expect(screen.getByText('容器')).toBeInTheDocument()
    expect(screen.queryByRole('button')).not.toBeInTheDocument()
  })

  it('does not look up an id that is not well formed', () => {
    const { client } = setup('[坏的](mailx://email/a/b)和[另一个](mailx://email/../x)')
    expect(client.getEmail).not.toHaveBeenCalled()
    expect(screen.getByText('坏的和另一个')).toBeInTheDocument()
  })

  it('draws a 2-line rule card from local data and navigates to Settings incoming rules with anchor', async () => {
    const reqSpy = vi.spyOn(settingsRequests, 'requestSettings').mockImplementation(() => {})
    setup(`[随便的标签](mailx://rule/${RULE})`, { rules: [rule({ enabled: false })] })
    const card = await screen.findByRole('button', { name: '打开规则：发票自动归档' })
    expect(card).toHaveTextContent('发票自动归档')
    expect(card).toHaveTextContent('工作邮箱')
    expect(card).toHaveTextContent('已停用')
    expect(card).toHaveTextContent('发票')
    expect(screen.queryByText('随便的标签')).not.toBeInTheDocument()

    await userEvent.click(card)
    expect(reqSpy).toHaveBeenCalledWith({
      section: 'contacts',
      contactsTab: 'incoming',
      anchor: `rule:${RULE}`,
    })
    reqSpy.mockRestore()
  })

  it('draws a rule chip inline and falls back to plain text when the rule does not exist', async () => {
    setup(`查看[规则](mailx://rule/${RULE})状态。`)
    const chip = await screen.findByRole('button', { name: '打开规则：发票自动归档' })
    expect(chip.closest('p')).toHaveTextContent('查看发票自动归档状态。')

    const { client } = setup(`[已删规则](mailx://rule/${RULE})`, { rules: [] })
    await waitFor(() => expect(client.listMailRules).toHaveBeenCalled())
    expect(await screen.findByText('已删规则')).toBeInTheDocument()
  })

  it('shows unknown account scope instead of All accounts when a single-account rule targets an account outside the active profile', async () => {
    setup(`[规则](mailx://rule/${RULE})`, { rules: [rule({ accountId: 'other-profile-account' })] })
    const card = await screen.findByRole('button', { name: '打开规则：发票自动归档' })
    expect(card).toHaveTextContent('未知账号')
    expect(card).not.toHaveTextContent('所有账号')
  })

  it('draws a draft card and inline chip from local data and opens the draft', async () => {
    const first = setup(`[随便写的标签](mailx://draft/${DRAFT})`)
    const card = await screen.findByRole('button', { name: '打开草稿：Q4 预算回复草稿' })
    expect(card).toHaveTextContent('Q4 预算回复草稿')
    expect(card).toHaveTextContent('李四')
    expect(card).toHaveTextContent('由 AI 创建的草稿')
    expect(card).toHaveTextContent('工作邮箱')
    expect(screen.queryByText('随便写的标签')).not.toBeInTheDocument()
    await userEvent.click(card)
    expect(first.env.onOpenDraft).toHaveBeenCalledWith(DRAFT)
    first.unmount()

    const second = setup(`继续编辑[这份](mailx://draft/${DRAFT})吧。`)
    const chip = await screen.findByRole('button', { name: '打开草稿：Q4 预算回复草稿' })
    expect(chip.closest('p')).toHaveTextContent('继续编辑Q4 预算回复草稿吧。')
    second.unmount()

    setup(`[不存在的草稿](mailx://draft/${DRAFT})`, { draft: new Error('not found') })
    expect(await screen.findByText('不存在的草稿')).toBeInTheDocument()
  })

  it('draws a contact card and inline chip from local address book and opens the contact', async () => {
    const first = setup(`[某人](mailx://contact/${CONTACT})`)
    const card = await screen.findByRole('button', { name: '查看联系人：张敏' })
    expect(card).toHaveTextContent('张敏')
    expect(card).toHaveTextContent('产品总监 · 星云科技 · min@nebula.example')
    expect(screen.queryByText('某人')).not.toBeInTheDocument()
    await userEvent.click(card)
    expect(first.env.onOpenContact).toHaveBeenCalledWith(CONTACT)
    first.unmount()

    const second = setup(`请联系[这位](mailx://contact/${CONTACT})。`)
    const chip = await screen.findByRole('button', { name: '查看联系人：张敏' })
    expect(chip.closest('p')).toHaveTextContent(/请联系.?张敏。/)
    second.unmount()

    const third = setup(`[未知联系人](mailx://contact/${CONTACT})`, { contacts: [] })
    expect(await screen.findByText('未知联系人')).toBeInTheDocument()
    third.unmount()

    const fourth = setup(`[无跳转回调](mailx://contact/${CONTACT})`, { withOpenContact: false })
    expect(screen.getByText('无跳转回调')).toBeInTheDocument()
    expect(fourth.client.listContacts).not.toHaveBeenCalled()
    expect(document.querySelector('[data-slot="ref-card-placeholder"]')).toBeNull()
    fourth.unmount()
  })

  it('draws a category card and inline chip and navigates to Settings categories with anchor', async () => {
    const reqSpy = vi.spyOn(settingsRequests, 'requestSettings').mockImplementation(() => {})
    const first = setup(`[随便分类](mailx://category/${CATEGORY})`)
    const card = await screen.findByRole('button', { name: '打开分类：财务账单' })
    expect(card).toHaveTextContent('财务账单')
    expect(card).toHaveTextContent('billing.example.com · 发票')
    expect(screen.queryByText('随便分类')).not.toBeInTheDocument()
    await userEvent.click(card)
    expect(reqSpy).toHaveBeenCalledWith({ section: 'categories', anchor: `category:${CATEGORY}` })
    first.unmount()

    const second = setup(`查看[这个分类](mailx://category/${CATEGORY})。`)
    const chip = await screen.findByRole('button', { name: '打开分类：财务账单' })
    expect(chip.closest('p')).toHaveTextContent('查看财务账单。')
    second.unmount()

    const third = setup(`[已删分类](mailx://category/${CATEGORY})`, { categories: [] })
    await waitFor(() => expect(third.client.listMailCategories).toHaveBeenCalled())
    expect(await screen.findByText('已删分类')).toBeInTheDocument()
    third.unmount()
    reqSpy.mockRestore()
  })

  it('draws a template card and inline chip and navigates to Settings compose with anchor', async () => {
    const reqSpy = vi.spyOn(settingsRequests, 'requestSettings').mockImplementation(() => {})
    const first = setup(`[随便模板](mailx://template/${TEMPLATE})`)
    const card = await screen.findByRole('button', { name: '打开模板：每周同步模板' })
    expect(card).toHaveTextContent('每周同步模板')
    expect(card).toHaveTextContent('以下是本周重点')
    expect(screen.queryByText('随便模板')).not.toBeInTheDocument()
    await userEvent.click(card)
    expect(reqSpy).toHaveBeenCalledWith({ section: 'compose', anchor: `template:${TEMPLATE}` })
    first.unmount()

    const second = setup(`使用[模板](mailx://template/${TEMPLATE})起草。`)
    const chip = await screen.findByRole('button', { name: '打开模板：每周同步模板' })
    expect(chip.closest('p')).toHaveTextContent('使用每周同步模板起草。')
    second.unmount()

    const third = setup(`[已删模板](mailx://template/${TEMPLATE})`, { templates: [] })
    await waitFor(() => expect(third.client.listTemplates).toHaveBeenCalled())
    expect(await screen.findByText('已删模板')).toBeInTheDocument()
    third.unmount()
    reqSpy.mockRestore()
  })
})
