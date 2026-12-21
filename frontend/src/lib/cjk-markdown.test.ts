import { describe, expect, it } from 'vitest'
import { createCjkMarked } from './cjk-markdown'

describe('cjk-markdown', () => {
  const marked = createCjkMarked()
  const inline = (src: string) => marked.parseInline(src, { async: false })

  it.each([
    ['**1.** 整体 UI 较为混乱', '<strong>1.</strong> 整体 UI 较为混乱'],
    ['**2. 客服顾问智能体：**知识库上传稳定性较差', '<strong>2. 客服顾问智能体：</strong>知识库上传稳定性较差'],
    ['1. **智能体：**知识库', '1. <strong>智能体：</strong>知识库'],
    ['**1. 界面：**UI 较为混乱', '<strong>1. 界面：</strong>UI 较为混乱'],
    ['**注意！**请勿关闭', '<strong>注意！</strong>请勿关闭'],
    ['**问题？**尚未解决', '<strong>问题？</strong>尚未解决'],
  ])('parses bold ending with fullwidth CJK punctuation followed by CJK or ASCII: %s', (src, expected) => {
    expect(inline(src)).toBe(expected)
  })

  it.each([
    ['请点击**“确认”**按钮', '请点击<strong>“确认”</strong>按钮'],
    ['请点击**"确认"**按钮', '请点击<strong>&quot;确认&quot;</strong>按钮'],
    ['请查看**（重要）**内容', '请查看<strong>（重要）</strong>内容'],
    ['App**（桌面端）**v1', 'App<strong>（桌面端）</strong>v1'],
    ['**【通知】**明天放假', '<strong>【通知】</strong>明天放假'],
    ['详见**《用户协议》**说明', '详见<strong>《用户协议》</strong>说明'],
    ['请确认**[时间]**后回复', '请确认<strong>[时间]</strong>后回复'],
  ])('parses bold wrapping quotes or brackets adjacent to CJK: %s', (src, expected) => {
    expect(inline(src)).toBe(expected)
  })

  it.each([
    ['**2. Agent:**知识库', '<strong>2. Agent:</strong>知识库'],
    ['上涨了**20%**左右', '上涨了<strong>20%</strong>左右'],
    ['支持**C++**与**C#**开发', '支持<strong>C++</strong>与<strong>C#</strong>开发'],
  ])('parses bold ending with ASCII punctuation/symbols followed by CJK: %s', (src, expected) => {
    expect(inline(src)).toBe(expected)
  })

  it.each([
    ['~~2. 智能体：~~知识库', '<del>2. 智能体：</del>知识库'],
    ['请删除~~“旧方案”~~内容', '请删除<del>“旧方案”</del>内容'],
  ])('parses GFM strikethrough adjacent to CJK punctuation: %s', (src, expected) => {
    expect(inline(src)).toBe(expected)
  })

  it.each([
    ['**中文 *斜体* 加粗**', '<strong>中文 <em>斜体</em> 加粗</strong>'],
    ['**中文*斜体*加粗**', '<strong>中文<em>斜体</em>加粗</strong>'],
    ['*foo**bar**baz*', '<em>foo<strong>bar</strong>baz</em>'],
    ['***2. 智能体：***知识库', '<em><strong>2. 智能体：</strong></em>知识库'],
    ['**2. `code` 智能体：**知识库', '<strong>2. <code>code</code> 智能体：</strong>知识库'],
    ['**[链接](https://example.com)：**说明', '<strong><a href="https://example.com">链接</a>：</strong>说明'],
    ['𠮷**加粗：**𠮷测试', '𠮷<strong>加粗：</strong>𠮷测试'],
    ['**前面加粗𠮷**测试', '<strong>前面加粗𠮷</strong>测试'],
    ['\\***加粗：**知识库', '*<strong>加粗：</strong>知识库'],
    ['**2. 智能体\\***知识库', '<strong>2. 智能体*</strong>知识库'],
  ])('handles nested emphasis, rule-of-3, inline constructs, escapes and astral CJK: %s', (src, expected) => {
    expect(inline(src)).toBe(expected)
  })

  it.each([
    ['2 * 3 * 4', '2 * 3 * 4'],
    ['2 ** 3 ** 2', '2 ** 3 ** 2'],
    ['**　**', '**　**'],
    ['snake_case_name', 'snake_case_name'],
    ['a*"foo"*', 'a*&quot;foo&quot;*'],
    ['**a:**b', '**a:**b'],
    ['`**2. 智能体：**知识库`', '<code>**2. 智能体：**知识库</code>'],
    ['\\*\\*2. 智能体：\\*\\*知识库', '**2. 智能体：**知识库'],
  ])('preserves standard CommonMark non-emphasis behavior: %s', (src, expected) => {
    expect(inline(src)).toBe(expected)
  })
})
