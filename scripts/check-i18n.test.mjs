import { afterEach, describe, expect, it } from 'bun:test'
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import { checkI18n } from './check-i18n.mjs'

const tempDirs = []

async function createFixture(tree) {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'mailx-i18n-test-'))
  tempDirs.push(dir)
  for (const [relPath, content] of Object.entries(tree)) {
    const fullPath = path.join(dir, relPath)
    await mkdir(path.dirname(fullPath), { recursive: true })
    const raw = typeof content === 'string' ? content : JSON.stringify(content, null, 2)
    await writeFile(fullPath, raw, 'utf8')
  }
  return dir
}

function minimalBaseTree(overrides = {}) {
  return {
    'zh-CN/common.json': { close: '关闭', greet: '你好 {{name}}', items_other: '{{count}} 项' },
    'en/common.json': { close: 'Close', greet: 'Hello {{name}}', items_one: '{{count}} item', items_other: '{{count}} items' },
    'zh-CN/desktop.json': { open: '打开', compose: '写信', sync: '同步', settings: '设置', quit: '退出', unread: '{count} 封未读' },
    'en/desktop.json': { open: 'Open', compose: 'Compose', sync: 'Sync', settings: 'Settings', quit: 'Quit', unread: '{count} unread' },
    'zh-TW/common.json': { close: '關閉', greet: '你好 {{name}}', items_other: '{{count}} 項' },
    'zh-TW/desktop.json': { open: '開啟', compose: '撰寫', sync: '同步', settings: '設定', quit: '結束', unread: '{count} 封未讀' },
    'ja/common.json': { close: '閉じる', greet: 'こんにちは {{name}}', items_other: '{{count}} 件' },
    'ja/desktop.json': { open: '開く', compose: '作成', sync: '同期', settings: '設定', quit: '終了', unread: '未読 {count} 件' },
    ...overrides,
  }
}

afterEach(async () => {
  while (tempDirs.length) {
    await rm(tempDirs.pop(), { recursive: true, force: true })
  }
})

describe('check-i18n two-tier validation', () => {
  it('allows missing keys in extended locales by default and rejects them in strict mode', async () => {
    const dir = await createFixture(
      minimalBaseTree({
        'zh-CN/common.json': { close: '关闭', greet: '你好 {{name}}', items_other: '{{count}} 项', brandNew: '新功能' },
        'en/common.json': {
          close: 'Close',
          greet: 'Hello {{name}}',
          items_one: '{{count}} item',
          items_other: '{{count}} items',
          brandNew: 'New feature',
        },
        'zh-TW/desktop.json': { open: '開啟' },
      }),
    )

    const relaxed = await checkI18n({ directory: dir, strict: false })
    expect(relaxed.ok).toBe(true)
    expect(relaxed.errors).toEqual([])
    expect(relaxed.extended).toEqual([
      {
        language: 'zh-TW',
        translated: 4,
        total: 10,
        missing: [
          'common.json:brandNew',
          'desktop.json:compose',
          'desktop.json:sync',
          'desktop.json:settings',
          'desktop.json:quit',
          'desktop.json:unread',
        ],
      },
      {
        language: 'ja',
        translated: 9,
        total: 10,
        missing: ['common.json:brandNew'],
      },
    ])

    const strict = await checkI18n({ directory: dir, strict: true })
    expect(strict.ok).toBe(false)
    expect(strict.errors).toContain('zh-TW:common.json:brandNew: missing translation')
    expect(strict.errors).toContain('ja:common.json:brandNew: missing translation')
  })

  it('strictly enforces 100% key parity between zh-CN and en', async () => {
    const dir = await createFixture(
      minimalBaseTree({
        'zh-CN/common.json': { close: '关闭', greet: '你好 {{name}}', items_other: '{{count}} 项', onlyZh: '仅中文' },
      }),
    )

    const result = await checkI18n({ directory: dir, strict: false })
    expect(result.ok).toBe(false)
    expect(result.errors).toContain('en:common.json:onlyZh: missing translation')
  })

  it('catches orphan keys, placeholder mismatches, invalid JSON, non-JSON files, and broken desktop placeholders in extended locales', async () => {
    const dir = await createFixture(
      minimalBaseTree({
        'zh-TW/common.json': {
          close: '關閉',
          greet: '你好 {{wrong}}',
          items_other: '{{count}} 項',
          staleOrphan: '已刪除的鍵',
        },
        'zh-TW/desktop.json': {
          open: '開啟',
          unread: '沒有佔位符',
        },
        'ja/common.json': '{ broken json',
        'ja/GLOSSARY.md': '# should not be here\n',
      }),
    )

    const result = await checkI18n({ directory: dir, strict: false })
    expect(result.ok).toBe(false)
    expect(result.errors).toContain('zh-TW:common.json:greet: different parameters')
    expect(result.errors).toContain('zh-TW:common.json:staleOrphan: unknown key not in base locales')
    expect(result.errors).toContain('zh-TW:desktop.json:unread: missing {count} placeholder')
    expect(result.errors.some((e) => e.startsWith('ja:common.json: invalid JSON'))).toBe(true)
    expect(result.errors).toContain('ja:GLOSSARY.md: unexpected non-JSON file')
  })

  it('validates the repository locales directory cleanly in both default and strict modes', async () => {
    const relaxed = await checkI18n({ strict: false })
    expect(relaxed.ok).toBe(true)
    expect(relaxed.errors).toEqual([])
    expect(relaxed.total).toBeGreaterThan(6000)

    const strict = await checkI18n({ strict: true })
    expect(strict.ok).toBe(true)
    expect(strict.errors).toEqual([])
  })
})
