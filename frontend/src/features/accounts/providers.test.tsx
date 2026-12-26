import { act, render, screen } from '@/test/render'
import { i18n } from '@/i18n'
import { describe, expect, it } from 'vitest'
import { ProviderBadge, ProviderIcon } from './provider-badge'
import { ALIYUN_PROVIDER, ALIYUN_QIYE_PROVIDER, FEISHU_PROVIDER, filterProviders, GENERIC_PROVIDER, GMAIL_PROVIDER, ICLOUD_PROVIDER, LARK_PROVIDER, LINUXDO_PROVIDER, MAIL_139_PROVIDER, MAIL_189_PROVIDER, MICROSOFT_PERSONAL_PROVIDER, MICROSOFT_WORK_PROVIDER, NETEASE_126_PROVIDER, NETEASE_163_PROVIDER, NETEASE_YEAH_PROVIDER, POP3_PROVIDER, PROVIDERS, providerOf, QQ_PROVIDER, SINA_PROVIDER, YAHOO_PROVIDER, YANDEX_PROVIDER } from './providers'

describe('mail providers', () => {
  it('puts Gmail first, iCloud second and manual setup last in the default provider list', () => {
    expect(PROVIDERS[0]).toBe(GMAIL_PROVIDER)
    expect(PROVIDERS[1]).toBe(ICLOUD_PROVIDER)
    expect(PROVIDERS.at(-1)).toBe(GENERIC_PROVIDER)
  })

  it('lists each new provider once ahead of the manual paths without moving existing presets', () => {
    expect(PROVIDERS.map((provider) => provider.id)).toEqual([
      'gmail', 'icloud', 'microsoft-personal', 'microsoft-work', 'qq', 'netease163', 'netease126', 'neteaseYeah', 'linuxdo', '139', '189',
      'sina', 'feishu', 'lark', 'aliyun', 'aliyun-qiye', 'yahoo', 'yandex', 'exchange-self-hosted', 'pop3', null,
    ])
  })

  it('offers POP3 as its own receive-first entry next to the manual paths', () => {
    expect(POP3_PROVIDER.connectionKind).toBe('pop3')
    expect(POP3_PROVIDER.preset).toBeUndefined()
    expect(POP3_PROVIDER.signIn).toBeUndefined()
    // Receive-only is the default; SMTP is an explicit choice inside its form.
    expect(providerOf('pop3')).toBe(POP3_PROVIDER)
    expect(filterProviders(PROVIDERS, 'POP3')).toEqual([POP3_PROVIDER])
  })

  it.each([
    ['SINA.COM', SINA_PROVIDER], ['sina.cn', SINA_PROVIDER], ['新浪免费邮', SINA_PROVIDER],
    ['linux.do', LINUXDO_PROVIDER], ['LinuxDo', LINUXDO_PROVIDER], ['L站', LINUXDO_PROVIDER],
    ['189.cn', MAIL_189_PROVIDER], ['189邮箱', MAIL_189_PROVIDER], ['中国电信', MAIL_189_PROVIDER],
    ['飞书邮箱', FEISHU_PROVIDER], ['Feishu', FEISHU_PROVIDER], ['feishu.cn', FEISHU_PROVIDER],
    ['lark', LARK_PROVIDER], ['LARKSUITE.COM', LARK_PROVIDER], ['飞书国际版', LARK_PROVIDER],
    ['mail.aliyun.com', ALIYUN_PROVIDER], ['阿里云邮箱', ALIYUN_PROVIDER],
    ['qiye.aliyun.com', ALIYUN_QIYE_PROVIDER], ['mxhichina.com', ALIYUN_QIYE_PROVIDER], ['阿里企业邮箱', ALIYUN_QIYE_PROVIDER],
    ['yahoo.com', YAHOO_PROVIDER], ['ymail.com', YAHOO_PROVIDER], ['rocketmail', YAHOO_PROVIDER], ['雅虎邮箱', YAHOO_PROVIDER],
    ['yandex.com', YANDEX_PROVIDER], ['yandex.ru', YANDEX_PROVIDER], ['ya.ru', YANDEX_PROVIDER], ['Yandex 360', YANDEX_PROVIDER],
  ])('finds the preset for %s and resolves its persistent ID', (query, provider) => {
    expect(filterProviders(PROVIDERS, query)).toEqual([provider])
    expect(providerOf(provider.id)).toBe(provider)
  })

  it('resolves the two regional provider IDs independently', () => {
    expect(providerOf('feishu')).toBe(FEISHU_PROVIDER)
    expect(providerOf('lark')).toBe(LARK_PROVIDER)
  })

  it.each([SINA_PROVIDER, FEISHU_PROVIDER, LARK_PROVIDER, ALIYUN_PROVIDER, ALIYUN_QIYE_PROVIDER, YAHOO_PROVIDER, YANDEX_PROVIDER, LINUXDO_PROVIDER, MAIL_189_PROVIDER])('renders a provider name and decorative icon for $id', (provider) => {
    const { container } = render(<><ProviderIcon provider={provider} /><ProviderBadge providerId={provider.id} /></>)
    expect(screen.getByText(provider.name)).toBeInTheDocument()
    // This assertion also works after a bundled mark replaces the generic icon.
    expect(container.querySelectorAll('svg[aria-hidden], img[aria-hidden]')).toHaveLength(2)
  })

  it.each([
    [SINA_PROVIDER, /sina-mail\.png$/],
    [FEISHU_PROVIDER, /\/feishu\.png$/],
    [LARK_PROVIDER, /\/lark\.png$/],
    [ALIYUN_PROVIDER, /\/alimail\.png$/],
    [ALIYUN_QIYE_PROVIDER, /\/alimail\.png$/],
    [YAHOO_PROVIDER, /\/yahoo-mail\.png$/],
    [YANDEX_PROVIDER, /\/yandex-mail\.png$/],
    [MAIL_189_PROVIDER, /\/mail-189\.png$/],
  ] as const)('uses the local $0.id mark without cropping in the picker and badge', (provider, filename) => {
    const { container } = render(<><ProviderIcon provider={provider} /><ProviderBadge providerId={provider.id} /></>)
    const images = container.querySelectorAll('img')
    expect(images).toHaveLength(2)
    for (const image of images) {
      expect(image).toHaveAttribute('src', expect.stringMatching(filename))
      expect(image.getAttribute('src')).not.toMatch(/^https?:/)
      expect(image).toHaveClass('object-contain')
    }
  })

  it('searches the localized descriptions in both languages', async () => {
    const previous = i18n.language
    try {
      await act(async () => { await i18n.changeLanguage('en') })
      expect(filterProviders(PROVIDERS, 'China-hosted work mail')).toEqual([FEISHU_PROVIDER])
      expect(FEISHU_PROVIDER.name).toBe('Feishu Mail (China)')
      expect(LARK_PROVIDER.name).toBe('Lark Mail (International)')
      expect(filterProviders(PROVIDERS, 'Lark')).toEqual([LARK_PROVIDER])
      expect(SINA_PROVIDER.name).toBe('Sina Free Mail')
      expect(ALIYUN_PROVIDER.name).toBe('Alibaba Cloud Mail')
      expect(ALIYUN_QIYE_PROVIDER.name).toBe('Alibaba Mail (Enterprise)')
      expect(LINUXDO_PROVIDER.name).toBe('LINUX DO Mail')
      expect(MAIL_189_PROVIDER.name).toBe('189 Mail')
      expect(YAHOO_PROVIDER.name).toBe('Yahoo Mail')
      expect(YANDEX_PROVIDER.name).toBe('Yandex Mail')
      await act(async () => { await i18n.changeLanguage('zh-CN') })
      expect(filterProviders(PROVIDERS, '中国版托管企业邮箱')).toEqual([FEISHU_PROVIDER])
      expect(FEISHU_PROVIDER.name).toBe('飞书邮箱（中国版）')
      expect(LARK_PROVIDER.name).toBe('Lark 邮箱（国际版）')
      expect(SINA_PROVIDER.name).toBe('新浪免费邮箱')
      expect(ALIYUN_PROVIDER.name).toBe('阿里云邮箱')
      expect(ALIYUN_QIYE_PROVIDER.name).toBe('阿里企业邮箱')
      expect(LINUXDO_PROVIDER.name).toBe('LINUX DO 邮箱')
      expect(MAIL_189_PROVIDER.name).toBe('189 邮箱')
      expect(YAHOO_PROVIDER.name).toBe('Yahoo 邮箱')
      expect(YANDEX_PROVIDER.name).toBe('Yandex 邮箱')
      expect(filterProviders(PROVIDERS, '阿里邮箱')).toEqual([ALIYUN_PROVIDER, ALIYUN_QIYE_PROVIDER])
    } finally {
      await act(async () => { await i18n.changeLanguage(previous) })
    }
  })

  it.each([MICROSOFT_PERSONAL_PROVIDER, MICROSOFT_WORK_PROVIDER, LINUXDO_PROVIDER])('shows the bundled official logo, unaltered, for $id', (provider) => {
    const { container } = render(<><ProviderIcon provider={provider} /><ProviderBadge providerId={provider.id} /></>)
    const images = container.querySelectorAll('img')
    expect(images).toHaveLength(2)
    for (const image of images) {
      expect(image).toHaveAttribute('src', provider.logo)
      expect(image).toHaveClass('object-contain')
      expect(image.getAttribute('src')).not.toMatch(/^https?:/)
    }
    expect(MICROSOFT_PERSONAL_PROVIDER.logo).not.toBe(MICROSOFT_WORK_PROVIDER.logo)
  })

  it('lists the two Microsoft entries right after Gmail and iCloud with their official logos', () => {
    expect(PROVIDERS.slice(2, 4)).toEqual([MICROSOFT_PERSONAL_PROVIDER, MICROSOFT_WORK_PROVIDER])
    expect([MICROSOFT_PERSONAL_PROVIDER.id, MICROSOFT_WORK_PROVIDER.id]).toEqual(['microsoft-personal', 'microsoft-work'])
    for (const provider of [MICROSOFT_PERSONAL_PROVIDER, MICROSOFT_WORK_PROVIDER]) {
      expect(provider.logo).toBeTruthy()
      expect(provider.preset).toBeUndefined()
      expect(provider.setup).toBeUndefined()
      expect(provider.signIn?.help).toContain('IMAP')
    }
  })

  it.each([
    ['outlook', MICROSOFT_PERSONAL_PROVIDER], ['Hotmail', MICROSOFT_PERSONAL_PROVIDER], ['live', MICROSOFT_PERSONAL_PROVIDER], ['msn', MICROSOFT_PERSONAL_PROVIDER],
    ['exchange', MICROSOFT_WORK_PROVIDER], ['office 365', MICROSOFT_WORK_PROVIDER], ['企业邮箱', MICROSOFT_WORK_PROVIDER],
  ])('finds the Microsoft entry for %s', (query, provider) => {
    expect(filterProviders(PROVIDERS, query)).toContain(provider)
  })

  it('finds both Microsoft entries by the company name', () => {
    expect(filterProviders(PROVIDERS, '微软')).toEqual([MICROSOFT_PERSONAL_PROVIDER, MICROSOFT_WORK_PROVIDER])
  })

  it('labels a manually configured account as IMAP/SMTP', () => {
    expect(providerOf(null)).toBe(GENERIC_PROVIDER)
    render(<ProviderBadge providerId={null} />)
    expect(screen.getByText('IMAP/SMTP')).toBeInTheDocument()
  })

  it('still labels a provider this build does not know', () => {
    expect(providerOf('future-mail')).toMatchObject({ id: 'future-mail', name: 'future-mail' })
  })

  it.each(['qq', 'QQ.COM', 'foxmail', 'FOXMAIL.COM', '腾讯邮箱'])('finds the shared QQ/Foxmail entry when searching for %s', (query) => {
    expect(filterProviders(PROVIDERS, query)).toEqual([QQ_PROVIDER])
    expect(providerOf('qq')).toBe(QQ_PROVIDER)
  })

  it.each([
    ['163', NETEASE_163_PROVIDER], ['163.COM', NETEASE_163_PROVIDER],
    ['126', NETEASE_126_PROVIDER], ['126.COM', NETEASE_126_PROVIDER],
    ['yeah', NETEASE_YEAH_PROVIDER], ['YEAH.NET', NETEASE_YEAH_PROVIDER],
  ])('finds the distinct NetEase mailbox for %s', (query, provider) => {
    expect(filterProviders(PROVIDERS, query)).toEqual([provider])
    expect(providerOf(provider.id)).toBe(provider)
    render(<ProviderBadge providerId={provider.id} />)
    expect(screen.getByText(provider.name)).toBeInTheDocument()
  })

  it('finds all NetEase mailboxes by their shared name without including QQ or manual setup', () => {
    expect(filterProviders(PROVIDERS, '网易')).toEqual([NETEASE_163_PROVIDER, NETEASE_126_PROVIDER, NETEASE_YEAH_PROVIDER])
  })

  it.each(['139', '139.COM', '中国移动', '移动邮箱', 'China Mobile', 'CMCC'])('finds the personal 139 entry for %s', (query) => {
    expect(filterProviders(PROVIDERS, query)).toEqual([MAIL_139_PROVIDER])
    expect(providerOf('139')).toBe(MAIL_139_PROVIDER)
  })

  it('shows the Sina launcher icon with rounded corners in the picker and badge only', () => {
    const { container } = render(<><ProviderIcon provider={SINA_PROVIDER} /><ProviderBadge providerId="sina" /><ProviderIcon provider={MAIL_139_PROVIDER} /></>)
    const [icon, badge, other] = [...container.querySelectorAll('img')]
    expect(icon).toHaveClass('rounded-[22.5%]')
    expect(badge).toHaveClass('rounded-[22.5%]')
    expect(other).not.toHaveClass('rounded-[22.5%]')
  })

  it('rounds the Yandex launcher icon while keeping Yahoo transparent rounded corners untouched', () => {
    const { container } = render(<><ProviderIcon provider={YANDEX_PROVIDER} /><ProviderBadge providerId="yandex" /><ProviderIcon provider={YAHOO_PROVIDER} /><ProviderBadge providerId="yahoo" /></>)
    const [yandexIcon, yandexBadge, yahooIcon, yahooBadge] = [...container.querySelectorAll('img')]
    expect(yandexIcon).toHaveClass('rounded-[22.5%]')
    expect(yandexBadge).toHaveClass('rounded-[22.5%]')
    expect(yahooIcon).not.toHaveClass('rounded-[22.5%]')
    expect(yahooBadge).not.toHaveClass('rounded-[22.5%]')
  })

  it('uses reviewed TLS endpoints and a bundled 139 mark', () => {
    expect(MAIL_139_PROVIDER.preset).toEqual({
      domains: ['139.com'],
      imap: { host: 'imap.139.com', port: 993, tls: 'implicit' },
      smtp: { host: 'smtp.139.com', port: 465, tls: 'implicit' },
    })
    const { container } = render(<><ProviderIcon provider={MAIL_139_PROVIDER} /><ProviderBadge providerId="139" /></>)
    const images = container.querySelectorAll('img')
    expect(images).toHaveLength(2)
    for (const image of images) {
      expect(image).toHaveAttribute('src', MAIL_139_PROVIDER.logo)
      expect(image.getAttribute('src')).not.toMatch(/^https?:/)
    }
    expect(screen.getByText('139 邮箱')).toBeInTheDocument()
  })

  it('uses reviewed TLS endpoints, a bundled mark and client-specific password guidance for 189 Mail', () => {
    expect(MAIL_189_PROVIDER.preset).toEqual({
      domains: ['189.cn'],
      imap: { host: 'imap.189.cn', port: 993, tls: 'implicit' },
      smtp: { host: 'smtp.189.cn', port: 465, tls: 'implicit' },
    })
    expect(MAIL_189_PROVIDER.setup?.credentialKind).toBe('clientPassword')
    const { container } = render(<><ProviderIcon provider={MAIL_189_PROVIDER} /><ProviderBadge providerId="189" /></>)
    const images = container.querySelectorAll('img')
    expect(images).toHaveLength(2)
    for (const image of images) {
      expect(image).toHaveAttribute('src', MAIL_189_PROVIDER.logo)
      expect(image).toHaveClass('object-contain')
      expect(image.getAttribute('src')).not.toMatch(/^https?:/)
    }
    expect(screen.getByText('189 邮箱')).toBeInTheDocument()
  })

  it.each(['iCloud', 'ICLOUD.COM', 'ME.COM', 'MAC.COM', 'Apple', '苹果邮箱'])('finds the iCloud entry for %s', (query) => {
    expect(filterProviders(PROVIDERS, query)).toEqual([ICLOUD_PROVIDER])
    expect(providerOf('icloud')).toBe(ICLOUD_PROVIDER)
  })

  it('uses the iCloud TLS endpoints and a bundled official Mail mark', () => {
    expect(ICLOUD_PROVIDER.preset).toEqual({
      domains: ['icloud.com', 'me.com', 'mac.com'],
      imap: { host: 'imap.mail.me.com', port: 993, tls: 'implicit' },
      smtp: { host: 'smtp.mail.me.com', port: 587, tls: 'startTls' },
    })
    const { container } = render(<><ProviderIcon provider={ICLOUD_PROVIDER} /><ProviderBadge providerId="icloud" /></>)
    const images = container.querySelectorAll('img')
    expect(images).toHaveLength(2)
    for (const image of images) {
      expect(image).toHaveAttribute('src', ICLOUD_PROVIDER.logo)
      expect(image).toHaveClass('object-contain')
      expect(image.getAttribute('src')).not.toMatch(/^https?:/)
    }
    expect(container.querySelector('svg')).toBeNull()
    expect(screen.getByText('iCloud 邮箱')).toBeInTheDocument()
  })

  it.each(['Gmail', 'GMAIL.COM', 'googlemail.com', 'Google', 'Google Workspace', 'Workspace', '谷歌邮箱'])('finds the Gmail entry for %s', (query) => {
    expect(filterProviders(PROVIDERS, query)).toEqual([GMAIL_PROVIDER])
    expect(providerOf('gmail')).toBe(GMAIL_PROVIDER)
  })

  it('uses the Gmail TLS endpoints, app-password copy and a bundled official mark', () => {
    expect(GMAIL_PROVIDER.preset).toEqual({
      domains: 'organization',
      imap: { host: 'imap.gmail.com', port: 993, tls: 'implicit' },
      smtp: { host: 'smtp.gmail.com', port: 465, tls: 'implicit' },
    })
    expect(FEISHU_PROVIDER.preset?.fixedEndpoint).toBe(true)
    expect(LARK_PROVIDER.preset?.fixedEndpoint).toBe(true)
    expect(GMAIL_PROVIDER.preset?.fixedEndpoint).toBeUndefined()
    expect(GMAIL_PROVIDER.setup?.credentialKind).toBe('appPassword')
    const { container } = render(<><ProviderIcon provider={GMAIL_PROVIDER} /><ProviderBadge providerId="gmail" /></>)
    const images = container.querySelectorAll('img')
    expect(images).toHaveLength(2)
    for (const image of images) {
      expect(image).toHaveAttribute('src', GMAIL_PROVIDER.logo)
      expect(image).toHaveClass('object-contain')
      expect(image.getAttribute('src')).not.toMatch(/^https?:/)
    }
    expect(screen.getByText('Gmail')).toBeInTheDocument()
  })

  it('gives 163, 126 and yeah.net distinct bundled logos in the provider list', () => {
    const providers = [NETEASE_163_PROVIDER, NETEASE_126_PROVIDER, NETEASE_YEAH_PROVIDER]
    const { container } = render(<>{providers.map((provider) => <ProviderIcon key={provider.id} provider={provider} />)}</>)
    const sources = [...container.querySelectorAll('img')].map((image) => image.getAttribute('src'))
    expect(sources).toHaveLength(3)
    expect(sources.every((source) => source && !/^https?:/.test(source))).toBe(true)
    expect(new Set(sources).size).toBe(3)
  })

  it('uses a bundled logo when the provider supplies one', () => {
    const { container } = render(<ProviderIcon provider={{ ...GENERIC_PROVIDER, logo: '/bundled-provider.svg' }} />)
    expect(container.querySelector('img')).toHaveAttribute('src', '/bundled-provider.svg')
    expect(container.querySelector('img')).toHaveAttribute('alt', '')
    expect(container.querySelector('svg')).not.toBeInTheDocument()
  })
})
