import { describe, expect, it } from 'vitest'
import {
  buildFieldQueryParams,
  detectTrailingPeopleOperator,
  hasActiveMailSearch,
  mailSearchSearchesBody,
  parseSearchOperators,
  sameMailSearch,
} from './search-operators'

describe('parseSearchOperators', () => {
  it('parses English operators with quoted phrases and boolean flags', () => {
    const parsed = parseSearchOperators('from:alice@example.com to:bob cc:carol subject:"Q4 Report" body:budget filename:quote.pdf has:attachment is:unread is:starred invoice')
    expect(parsed.matched).toBe(true)
    expect(parsed.text).toBe('invoice')
    expect(parsed.fields).toEqual({
      from: 'alice@example.com',
      to: 'bob carol',
      subject: '"Q4 Report"',
      body: 'budget',
      attachment: 'quote.pdf',
      hasAttachment: true,
      unread: true,
      starred: true,
    })
  })

  it('parses Chinese operators with ASCII and full-width colons and curly quotes', () => {
    const parsed = parseSearchOperators('发件人：张三 收件人:李四 抄送：王五 主题：“年度 合同” 正文：审批 附件:报价单.pdf 有附件 状态:未读 状态：星标 补充词')
    expect(parsed.matched).toBe(true)
    expect(parsed.text).toBe('补充词')
    expect(parsed.fields).toEqual({
      from: '张三',
      to: '李四 王五',
      subject: '"年度 合同"',
      body: '审批',
      attachment: '报价单.pdf',
      hasAttachment: true,
      unread: true,
      starred: true,
    })
  })

  it('treats attachment:yes and 附件:有 as hasAttachment', () => {
    expect(parseSearchOperators('附件:有').fields).toEqual({ hasAttachment: true })
    expect(parseSearchOperators('attachment:yes').fields).toEqual({ hasAttachment: true })
  })

  it('preserves unrecognized operators and top-level quoted text verbatim', () => {
    const parsed = parseSearchOperators('category:通知 tag:重要 "from:not-an-op" https://example.com')
    expect(parsed.matched).toBe(false)
    expect(parsed.text).toBe('category:通知 tag:重要 "from:not-an-op" https://example.com')
    expect(parsed.fields).toEqual({})
  })
})

describe('detectTrailingPeopleOperator', () => {
  it('detects trailing from/to/cc and Chinese equivalents', () => {
    expect(detectTrailingPeopleOperator('from:ali')).toEqual({ field: 'from', query: 'ali', prefixText: '' })
    expect(detectTrailingPeopleOperator('合同 发件人：张')).toEqual({ field: 'from', query: '张', prefixText: '合同' })
    expect(detectTrailingPeopleOperator('to:')).toEqual({ field: 'to', query: '', prefixText: '' })
    expect(detectTrailingPeopleOperator('抄送:bob')).toEqual({ field: 'to', query: 'bob', prefixText: '' })
    expect(detectTrailingPeopleOperator('subject:合同')).toBeNull()
    expect(detectTrailingPeopleOperator('from:alice ')).toBeNull()
  })
})

describe('search helpers', () => {
  it('distinguishes active search from body-searching queries', () => {
    const empty = { text: '', date: null, category: null }
    expect(hasActiveMailSearch(empty)).toBe(false)
    expect(mailSearchSearchesBody(empty)).toBe(false)

    const subjectOnly = { text: '', date: null, subject: '合同', hasAttachment: true }
    expect(hasActiveMailSearch(subjectOnly)).toBe(true)
    expect(mailSearchSearchesBody(subjectOnly)).toBe(false)

    const bodyOnly = { text: '', date: null, body: '预算' }
    expect(hasActiveMailSearch(bodyOnly)).toBe(true)
    expect(mailSearchSearchesBody(bodyOnly)).toBe(true)
    expect(buildFieldQueryParams(bodyOnly)).toEqual({ bodyQuery: '预算' })

    expect(sameMailSearch(subjectOnly, { text: '', date: null, subject: '合同', hasAttachment: true })).toBe(true)
    expect(sameMailSearch(subjectOnly, { text: '', date: null, subject: '合同', hasAttachment: false })).toBe(false)
  })
})
