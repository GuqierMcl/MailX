import { describe, expect, it } from 'vitest'
import { ensureLocaleLoaded } from '@/i18n'
import { buildSettingsSearchDocuments } from './settings-search-state'
import { filterSettingsSearch, settingsSearchHighlight, type SettingsSearchDocument } from './settings-search'
import { SETTINGS_SEARCH_ENTRIES, type SettingsSearchEntry } from './settings-search-index'

function document(overrides: Partial<SettingsSearchDocument> & Pick<SettingsSearchDocument, 'label'>): SettingsSearchDocument {
  return {
    entry: { id: 'test.entry', section: 'general', labelKey: 'language' } satisfies SettingsSearchEntry,
    description: '',
    category: '',
    group: '',
    keywords: '',
    alternateShort: [],
    alternateLong: [],
    ...overrides,
  }
}

describe('settings search matching', () => {
  it('matches Chinese titles, descriptions and category names', () => {
    const documents = [
      document({ label: '语言', description: '应用界面的显示语言。', category: '通用', group: '应用' }),
      document({ label: '邮件字号', description: '调整邮件正文的字号。', category: '外观', group: '应用' }),
    ]
    expect(filterSettingsSearch(documents, '语言').map((hit) => hit.label)).toEqual(['语言'])
    expect(filterSettingsSearch(documents, '正文').map((hit) => hit.label)).toEqual(['邮件字号'])
    expect(filterSettingsSearch(documents, '外观').map((hit) => hit.label)).toEqual(['邮件字号'])
    expect(filterSettingsSearch(documents, '界面的显示').map((hit) => hit.label)).toEqual(['语言'])
  })

  it('matches English titles, descriptions and category names', () => {
    const documents = [
      document({ label: 'Language', description: 'The language used for the app interface.', category: 'General', group: 'App' }),
      document({ label: 'Message font size', description: 'Adjust the size of message text.', category: 'Appearance', group: 'App' }),
    ]
    expect(filterSettingsSearch(documents, 'language').map((hit) => hit.label)).toEqual(['Language'])
    expect(filterSettingsSearch(documents, 'message text').map((hit) => hit.label)).toEqual(['Message font size'])
    expect(filterSettingsSearch(documents, 'appearance').map((hit) => hit.label)).toEqual(['Message font size'])
  })

  it('matches the other locale too, so English finds Chinese settings and vice versa', () => {
    const chineseDocument = document({
      label: '语言',
      category: '通用',
      group: '应用',
      alternateShort: ['Language', 'General', 'App'],
      alternateLong: ['The language used for the app interface.'],
    })
    expect(filterSettingsSearch([chineseDocument], 'language')).toHaveLength(1)
    expect(filterSettingsSearch([chineseDocument], 'general')).toHaveLength(1)
    expect(filterSettingsSearch([chineseDocument], 'interface')).toHaveLength(1)

    const englishDocument = document({
      label: 'Language',
      category: 'General',
      group: 'App',
      alternateShort: ['语言', '通用', '应用'],
      alternateLong: ['应用界面的显示语言。'],
    })
    expect(filterSettingsSearch([englishDocument], '语言')).toHaveLength(1)
    expect(filterSettingsSearch([englishDocument], '界面')).toHaveLength(1)
  })

  it('matches Chinese setting names by Pinyin initials through the shared matcher', () => {
    const documents = [
      document({ label: '单键快捷键', category: '快捷键', group: '应用' }),
      document({ label: '列表密度', category: '外观', group: '应用' }),
      document({ label: '颜色模式', category: '外观', group: '应用' }),
    ]
    expect(filterSettingsSearch(documents, 'djk').map((hit) => hit.label)).toEqual(['单键快捷键'])
    expect(filterSettingsSearch(documents, 'lbmd').map((hit) => hit.label)).toEqual(['列表密度'])
    expect(filterSettingsSearch(documents, 'ysm').map((hit) => hit.label)).toEqual(['颜色模式'])
    expect(filterSettingsSearch(documents, 'djx')).toEqual([])
  })

  it('does not pinyin-match long descriptions, which would hit almost every sentence', () => {
    const documents = [
      document({
        label: '单键快捷键',
        description: '按单个按键处理邮件，例如 E 归档、S 加星标。',
      }),
    ]
    expect(filterSettingsSearch(documents, 'djk')).toHaveLength(1)
    // “按单个按键处理邮件”的 initials (dgaj) would match if descriptions were scanned for initials.
    expect(filterSettingsSearch(documents, 'dgaj')).toEqual([])
  })

  it('ranks title matches above keyword, category and description matches', () => {
    const documents = [
      document({ label: '发送设置', description: '其他说明', category: '发信', group: '邮件' }),
      document({ label: '通用', description: '包含发送相关的选项', category: '通用', group: '应用' }),
      document({ label: '连接方式', keywords: '发送 代理', category: '网络', group: '应用' }),
      document({ label: '翻译服务', category: '翻译', group: '邮件' }),
    ]
    const labels = filterSettingsSearch(documents, '发送').map((hit) => hit.label)
    expect(labels[0]).toBe('发送设置')
    expect(labels).toContain('连接方式')
    expect(labels).toContain('通用')
    expect(labels).not.toContain('翻译服务')
  })

  it('returns no hits for an empty or whitespace query', () => {
    const documents = [document({ label: '语言', category: '通用' })]
    expect(filterSettingsSearch(documents, '')).toEqual([])
    expect(filterSettingsSearch(documents, '   ')).toEqual([])
  })

  it('highlights literal substrings and pinyin-initial spans', () => {
    expect(settingsSearchHighlight('网络模式', 'wl')).toEqual([0, 2])
    expect(settingsSearchHighlight('Appearance', 'ppea')).toEqual([1, 5])
    expect(settingsSearchHighlight('邮件字号', '字号')).toEqual([2, 4])
    expect(settingsSearchHighlight('邮件字号', 'zzz')).toBeNull()
    expect(settingsSearchHighlight('', 'a')).toBeNull()
  })
})

describe('settings search documents', () => {
  it('uses the host navigation title for every search language', async () => {
    const entries = SETTINGS_SEARCH_ENTRIES.filter(entry => entry.id === 'offlineStorage.total')
    const [desktop] = buildSettingsSearchDocuments(entries, 'zh-CN')
    const [web] = buildSettingsSearchDocuments(entries, 'zh-CN', true)
    expect(desktop.category).toBe('离线存储')
    expect(desktop.alternateShort).toContain('Offline storage')
    expect(web.category).toBe('邮件存储与备份')
    expect(web.alternateShort).toContain('Mail storage and backup')
    expect(buildSettingsSearchDocuments(entries, 'en', true)[0].category).toBe('Mail storage and backup')
    for (const [language, localTitle, backupTitle] of [
      ['zh-TW', '離線儲存', '郵件儲存與備份'],
      ['ja', 'オフラインストレージ', 'メールの保存とバックアップ'],
    ] as const) {
      await ensureLocaleLoaded(language)
      expect(buildSettingsSearchDocuments(entries, language)[0].category).toBe(localTitle)
      const [doc] = buildSettingsSearchDocuments(entries, language, true)
      expect(doc.category).toBe(backupTitle)
      expect(doc.alternateShort).toEqual(expect.arrayContaining(['邮件存储与备份', 'Mail storage and backup']))
    }
  })

  it('builds localized text from the same keys the panes render, with the other language as alternates', () => {
    const entries = SETTINGS_SEARCH_ENTRIES.filter((entry) => entry.id === 'appearance.theme')
    const [zh] = buildSettingsSearchDocuments(entries, 'zh-CN')
    expect(zh.label).toBe('颜色模式')
    expect(zh.category).toBe('外观')
    expect(zh.group).toBe('应用')
    expect(zh.alternateShort).toContain('Color mode')
    expect(zh.alternateShort).toContain('Appearance')

    const [en] = buildSettingsSearchDocuments(entries, 'en')
    expect(en.label).toBe('Color mode')
    expect(en.category).toBe('Appearance')
    expect(en.group).toBe('App')
    expect(en.alternateShort).toContain('颜色模式')
  })

  it('resolves updater-namespaced keys for the About page', () => {
    const entries = SETTINGS_SEARCH_ENTRIES.filter((entry) => entry.id === 'about.autoUpdate')
    const [zh] = buildSettingsSearchDocuments(entries, 'zh-CN')
    const [en] = buildSettingsSearchDocuments(entries, 'en')
    expect(zh.label).not.toBe('')
    expect(en.label).toBe('Automatic updates')
    expect(en.description).not.toBe('')
  })

  it('resolves Traditional Chinese and Japanese labels once their lazy locale bundles load', async () => {
    await Promise.all([ensureLocaleLoaded('zh-TW'), ensureLocaleLoaded('ja')])
    const entries = SETTINGS_SEARCH_ENTRIES.filter((entry) => entry.id === 'appearance.theme')
    const [zhTw] = buildSettingsSearchDocuments(entries, 'zh-TW')
    expect(zhTw.label).toBe('色彩模式')
    expect(zhTw.alternateShort).toContain('Color mode')
    expect(zhTw.alternateShort).toContain('颜色模式')

    const [ja] = buildSettingsSearchDocuments(entries, 'ja')
    expect(ja.label).toBe('カラーモード')
    expect(ja.alternateShort).toContain('Color mode')
    expect(ja.alternateShort).toContain('颜色模式')
  })
})
