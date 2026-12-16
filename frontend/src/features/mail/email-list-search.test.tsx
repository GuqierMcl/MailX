import { render, screen, within } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import type { EmailSummary } from '@/generated/accounts'
import { errorText } from '@/i18n/errors'
import { MailxClientError } from '@/lib/mailx-client'
import { EmailList } from './email-list'

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: 'work', folderId: 'inbox', subject: `主题 ${id}`,
    from: { name: 'GitHub', address: 'notifications@github.com' }, preview: `预览 ${id}`, receivedAt: '2026-10-20T00:00:00Z',
    isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

function renderList(emails: EmailSummary[], search: string, indexedBodies = 0, windowCapped = false, sentView = false) {
  render(
    <EmailList
      title="全部收件箱" sentView={sentView} emails={emails} accounts={null} loading={false}
      syncStatus={{ phase: 'idle', failure: null, windowCapped }}
      hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
      filter="all" search={search} indexedBodies={indexedBodies} selectedId={null} previewLines="two"
      onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
    />,
  )
  return within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
}

describe('search snippets in the list', () => {
  it('shows the snippet in place of the preview, marking hits as text', () => {
    const [row] = renderList([email('a', {
      matchSnippet: [{ text: '…合同', hit: false }, { text: '<img src=x onerror=alert(1)>', hit: true }, { text: '已签', hit: false }],
    })], '合同')
    expect(within(row).queryByText('预览 a')).not.toBeInTheDocument()
    const mark = row.querySelector('mark')!
    expect(mark.textContent).toBe('<img src=x onerror=alert(1)>')
    expect(mark).not.toHaveClass('border')
    expect(row.querySelector('img')).toBeNull()
    expect(row.textContent).toContain('…合同<img src=x onerror=alert(1)>已签')
  })

  it('keeps the preview when there is no snippet while highlighting matched subject terms', () => {
    const [row] = renderList([email('a')], '主题')
    const preview = within(row).getByText('预览 a')
    expect(preview).toBeInTheDocument()
    expect(preview.querySelector('mark')).toBeNull()
    const marks = [...row.querySelectorAll('mark')].map((node) => node.textContent)
    expect(marks).toEqual(['主题'])
  })

  it('highlights keywords across sender, subject, and ready preview even when the full body is not cached', () => {
    const [row] = renderList([email('a', {
      from: { name: 'Alice Chen', address: 'alice@example.com' },
      subject: 'Q4 发票确认',
      preview: '请查收 Q4 季度项目 进度及电子发票',
      bodyState: 'missing',
      previewState: 'ready',
      matchSnippet: null,
    })], 'Ｑ４ "项目 进度" alice 发票')
    const marks = [...row.querySelectorAll('mark')]
    expect(marks.map((node) => node.textContent)).toEqual(['Alice', 'Q4', '发票', 'Q4', '项目 进度', '发票'])
    for (const mark of marks) expect(mark).not.toHaveClass('border')
  })

  it('highlights recipient names in sent view without highlighting localized chrome or fallback placeholders', () => {
    const [sentRow, fallbackRow, idleRow] = renderList([
      email('sent', {
        subject: '关于致谢',
        preview: '内容',
        to: { addresses: [{ name: 'Bob', address: 'bob@example.com' }], total: 2 },
      }),
      email('empty', {
        subject: '',
        preview: '',
        bodyState: 'missing',
        previewState: 'missing',
        to: { addresses: [], total: 0 },
      }),
      email('idle', { subject: '普通主题', preview: '普通预览' }),
    ], '致 主题 预览 bob 收件人', 0, false, true)

    // "致" in "致：Bob 等 2 人" is localized chrome and must NOT be highlighted, while "Bob" and subject "致" ARE highlighted.
    expect([...sentRow.querySelectorAll('mark')].map((node) => node.textContent)).toEqual(['Bob', '致'])
    // Fallback placeholders ("(无主题)", "无收件人", "正在加载预览…") must never be highlighted.
    expect(fallbackRow.querySelector('mark')).toBeNull()
    expect(idleRow.querySelectorAll('mark').length).toBeGreaterThan(0)
  })

  it('renders zero marks when search is empty', () => {
    const [row] = renderList([email('a')], '')
    expect(row.querySelector('mark')).toBeNull()
  })
})

describe('search coverage hint', () => {
  it('is shown only while searching, with the indexed count', () => {
    renderList([email('a')], '合同', 12)
    expect(screen.getByText('已在本地索引 12 封邮件的正文中搜索')).toBeInTheDocument()
  })

  it('is absent without search text', () => {
    renderList([email('a')], '', 12)
    expect(screen.queryByText(/已在本地索引/)).not.toBeInTheDocument()
  })

  it('shares one line with the sync window notice instead of stacking two', () => {
    renderList([email('a')], '合同', 3, true)
    expect(screen.getAllByText(/同步覆盖受限/)).toHaveLength(1)
    expect(screen.getByText(/已在本地索引 3 封邮件的正文中搜索 同步覆盖受限/)).toBeInTheDocument()
  })
})

describe('search validation error', () => {
  it('names the limits instead of a generic error', () => {
    const error = new MailxClientError({ code: 'validation', message: 'x', field: 'text' })
    expect(errorText(error)).toBe('搜索内容过长或词太多：最多 16 个词、256 个字符。')
  })
})
