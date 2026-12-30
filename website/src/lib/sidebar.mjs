/**
 * The guide's sidebar, by page id without its language; titles come from
 * each page. Listed by hand because Starlight's autogeneration only looks in
 * its own content directory. guides.test.ts checks that every page is listed
 * and exists in both languages.
 */
export const sidebar = [
  {
    label: '开始使用',
    translations: { en: 'Getting Started' },
    items: ['docs', 'docs/install', 'docs/add-account'],
  },
  {
    label: '日常使用',
    translations: { en: 'Everyday Mail' },
    items: ['docs/reading', 'docs/writing', 'docs/contacts'],
  },
  {
    label: '翻译与 AI',
    translations: { en: 'Translation & AI' },
    items: ['docs/translation', 'docs/ai', 'docs/external-ai'],
  },
  {
    label: '自托管服务端',
    translations: { en: 'Self-Hosting' },
    items: [
      'docs/self-hosting',
      'docs/self-hosting-access',
      'docs/self-hosting-export',
      'docs/self-hosting-maintenance',
      'docs/self-hosting-migration',
    ],
  },
  {
    label: '设置、隐私与帮助',
    translations: { en: 'Settings, Privacy & Help' },
    items: ['docs/settings', 'docs/privacy', 'docs/troubleshooting'],
  },
]
