import { t } from '@/i18n'
import { supports } from '@/lib/host/capabilities'
import type { IconSvgElement } from '@hugeicons/react'
import { Mail01Icon } from '@hugeicons/core-free-icons'
import qqmailLogo from '@/assets/providers/qqmail.png'
import netease163Logo from '@/assets/providers/netease-163.png'
import netease126Logo from '@/assets/providers/netease-126.png'
import neteaseYeahLogo from '@/assets/providers/netease-yeah.png'
import linuxdoLogo from '@/assets/providers/linuxdo.svg'
import mail139Logo from '@/assets/providers/mail-139.png'
import mail189Logo from '@/assets/providers/mail-189.png'
import sinaMailLogo from '@/assets/providers/sina-mail.png'
import feishuLogo from '@/assets/providers/feishu.png'
import larkLogo from '@/assets/providers/lark.png'
import alimailLogo from '@/assets/providers/alimail.png'
import yahooMailLogo from '@/assets/providers/yahoo-mail.png'
import yandexMailLogo from '@/assets/providers/yandex-mail.png'
import icloudMailLogo from '@/assets/providers/icloud-mail.png'
import gmailLogo from '@/assets/providers/gmail.svg'
import outlookLogo from '@/assets/providers/outlook.svg'
import microsoftLogo from '@/assets/providers/microsoft.svg'
import exchangeLogo from '@/assets/providers/exchange.png'
import type { ConnectionConfig } from '@/generated/accounts'

type PresetServers = {
  imap: Omit<ConnectionConfig, 'username'>
  smtp: Omit<ConnectionConfig, 'username'>
}

export type ProviderPreset = PresetServers & (
  | {
      domains: readonly string[]
      /** Optional custom domain validator for regional families or explicit exclusions; returns an error message when rejected. */
      validateDomain?: (domain: string) => string | null
      serversByDomain?: Readonly<Partial<Record<string, PresetServers>>>
      fixedEndpoint?: never
    }
  /** Explicit selection for organization/custom domains; set `fixedEndpoint` to pin endpoints during setup. */
  | { domains: 'organization'; validateDomain?: never; serversByDomain?: never; fixedEndpoint?: boolean }
)

/** Guidance for a preset that signs in with a provider-issued client secret or mailbox password. */
export type ProviderSetup = {
  credentialKind: 'password' | 'authorizationCode' | 'appPassword' | 'clientPassword'
  title: string
  description: string
  emailHint: string
  emailPlaceholder: string
  emailRequired: string
  credentialHint: string
  rangeHint?: string
  authenticationHelp: string
  providerPolicyHelp?: string
}

/**
 * Guidance for a provider that signs in through the browser. The user gives
 * only the address; servers and sign-in rules come from the host's reviewed
 * list, never from the page.
 */
export type SignInSetup = {
  title: string
  description: string
  emailHint: string
  emailPlaceholder: string
  /** Short help shown under the entry in the provider list. */
  help: string
}

/**
 * Optional desktop-only browser sign-in backed by a user-supplied OAuth client
 * (currently Gmail Desktop app credentials from Google Cloud Console).
 */
export type CustomOAuthSetup = {
  signIn: SignInSetup
  clientIdPlaceholder: string
  clientSecretPlaceholder: string
}

/**
 * A mail provider MailX knows how to add, and how to label afterwards. The
 * add-account list, the account manager and the connection dialog all read
 * this list; presets and setup guidance stay with the provider's entry.
 */
export type MailProvider = {
  /** Stored as the account's `providerId`; `null` is a manually configured server. */
  id: string | null
  name: string
  /** The address suffix people recognize, e.g. `gmail.com`. */
  domain: string
  /** A short, localized explanation shown beside the provider's name. */
  description: string
  /** Alternate names and terms people may search for. */
  searchAliases?: readonly string[]
  /** A bundled logo URL, e.g. an imported local PNG; `icon` is the fallback. */
  logo?: string
  /**
   * `launcher`: the logo is an official app launcher icon, published as a
   * full-bleed square that platforms always show with rounded corners. The
   * file stays unmodified; only its display gets the same rounding.
   */
  logoShape?: 'launcher'
  /** The provider's mark; the generic mail icon stands in until it has one. */
  icon: IconSvgElement
  /** Defaults for a new account only; saved connections always keep their values. */
  preset?: ProviderPreset
  /** Localized guidance; its presence enables the compact credential form. */
  setup?: ProviderSetup
  /** Present for providers that sign in in the browser instead of with a password. */
  signIn?: SignInSetup
  /** Present for providers that also offer desktop-only BYO OAuth browser sign-in. */
  customOAuth?: CustomOAuthSetup
  /** The explicit self-hosted Exchange or POP3 path; independent from browser OAuth. */
  connectionKind?: 'ews' | 'pop3'
}

export const GENERIC_PROVIDER: MailProvider = {
  id: null,
  name: 'IMAP/SMTP',
  // Works with any server, so it names no single suffix.
  get domain() { return t('accounts:otherProvider') },
  get description() { return t('accounts:genericProviderDescription') },
  searchAliases: ['manual', 'custom', 'other', '手动', '自定义', '其他邮箱'],
  icon: Mail01Icon,
}

export const EXCHANGE_PROVIDER: MailProvider = {
  id: 'exchange-self-hosted',
  get name() { return t('accounts:exchangeProviderName') },
  get domain() { return t('accounts:exchangeProviderDomain') },
  get description() { return t('accounts:exchangeProviderDescription') },
  searchAliases: ['Exchange', 'EWS', 'NTLM', 'self-hosted', '自建', '企业邮箱'],
  logo: exchangeLogo,
  icon: Mail01Icon,
  connectionKind: 'ews',
}

/**
 * Receive-only mailboxes and providers whose older service only offers POP3.
 * SMTP is optional: without it the account can read but never send.
 */
export const POP3_PROVIDER: MailProvider = {
  id: 'pop3',
  name: 'POP3',
  get domain() { return t('accounts:pop3ProviderDomain') },
  get description() { return t('accounts:pop3ProviderDescription') },
  searchAliases: ['POP3', 'POP', 'receive only', 'incoming only', '只收信', '收信', '旧邮箱'],
  icon: Mail01Icon,
  connectionKind: 'pop3',
}

const QQ_DOMAINS = ['qq.com', 'vip.qq.com', 'foxmail.com'] as const

export const QQ_PROVIDER: MailProvider = {
  id: 'qq',
  get name() { return t('accounts:qqProviderName') },
  domain: QQ_DOMAINS.join(' / '),
  get description() { return t('accounts:qqProviderDescription') },
  searchAliases: ['qq', 'foxmail', '腾讯', '腾讯邮箱', 'QQ邮箱', 'VIP邮箱'],
  logo: qqmailLogo,
  icon: Mail01Icon,
  preset: {
    domains: QQ_DOMAINS,
    imap: { host: 'imap.qq.com', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.qq.com', port: 465, tls: 'implicit' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'authorizationCode',
      title: t('accounts:qqSetupTitle'),
      description: t('accounts:qqSetupDescription'),
      emailHint: t('accounts:qqEmailHint'),
      emailPlaceholder: 'you@qq.com',
      emailRequired: t('accounts:qqEmailRequired'),
      credentialHint: t('accounts:qqAuthorizationCodeHint'),
      rangeHint: t('accounts:qqRangeHint'),
      authenticationHelp: t('accounts:qqAuthenticationHelp'),
    }
  },
}

function neteaseProvider(id: string, domain: '163.com' | '126.com' | 'yeah.net', logo: string): MailProvider {
  const brand = domain === 'yeah.net' ? 'yeah.net' : domain.split('.')[0]
  return {
    id,
    get name() { return t('accounts:neteaseProviderName', { brand }) },
    domain,
    get description() { return t('accounts:neteaseProviderDescription', { domain }) },
    searchAliases: ['网易', '网易邮箱', 'NetEase', brand],
    logo,
    icon: Mail01Icon,
    preset: {
      domains: [domain],
      imap: { host: `imap.${domain}`, port: 993, tls: 'implicit' },
      smtp: { host: `smtp.${domain}`, port: 465, tls: 'implicit' },
    },
    get setup(): ProviderSetup {
      return {
        credentialKind: 'authorizationCode',
        title: t('accounts:neteaseSetupTitle', { brand }),
        description: t('accounts:neteaseSetupDescription'),
        emailHint: t('accounts:neteaseEmailHint', { domain }),
        emailPlaceholder: `you@${domain}`,
        emailRequired: t('accounts:providerEmailRequired', { domains: `@${domain}` }),
        credentialHint: t('accounts:neteaseAuthorizationCodeHint'),
        rangeHint: t('accounts:neteaseRangeHint'),
        authenticationHelp: t('accounts:neteaseAuthenticationHelp'),
        providerPolicyHelp: t('accounts:neteaseProviderPolicyHelp'),
      }
    },
  }
}

export const NETEASE_163_PROVIDER = neteaseProvider('netease163', '163.com', netease163Logo)
export const NETEASE_126_PROVIDER = neteaseProvider('netease126', '126.com', netease126Logo)
export const NETEASE_YEAH_PROVIDER = neteaseProvider('neteaseYeah', 'yeah.net', neteaseYeahLogo)

export const LINUXDO_PROVIDER: MailProvider = {
  id: 'linuxdo',
  get name() { return t('accounts:linuxdoProviderName') },
  domain: 'linux.do',
  get description() { return t('accounts:linuxdoProviderDescription') },
  searchAliases: ['LINUX DO', 'LinuxDo', 'linux.do', 'L站', 'mail.linux.do', 'webmail.linux.do'],
  logo: linuxdoLogo,
  icon: Mail01Icon,
  preset: {
    domains: ['linux.do'],
    imap: { host: 'mail.linux.do', port: 993, tls: 'implicit' },
    smtp: { host: 'mail.linux.do', port: 465, tls: 'implicit' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'password',
      title: t('accounts:linuxdoSetupTitle'),
      description: t('accounts:linuxdoSetupDescription'),
      emailHint: t('accounts:linuxdoEmailHint'),
      emailPlaceholder: 'you@linux.do',
      emailRequired: t('accounts:providerEmailRequired', { domains: '@linux.do' }),
      credentialHint: t('accounts:linuxdoPasswordHint'),
      authenticationHelp: t('accounts:linuxdoAuthenticationHelp'),
    }
  },
}

export const MAIL_139_PROVIDER: MailProvider = {
  id: '139',
  get name() { return t('accounts:mail139ProviderName') },
  domain: '139.com',
  get description() { return t('accounts:mail139ProviderDescription') },
  searchAliases: ['139', '139邮箱', '中国移动', '移动邮箱', 'China Mobile', 'CMCC'],
  logo: mail139Logo,
  icon: Mail01Icon,
  preset: {
    domains: ['139.com'],
    imap: { host: 'imap.139.com', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.139.com', port: 465, tls: 'implicit' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'authorizationCode',
      title: t('accounts:mail139SetupTitle'),
      description: t('accounts:mail139SetupDescription'),
      emailHint: t('accounts:mail139EmailHint'),
      emailPlaceholder: 'you@139.com',
      emailRequired: t('accounts:providerEmailRequired', { domains: '@139.com' }),
      credentialHint: t('accounts:mail139AuthorizationCodeHint'),
      authenticationHelp: t('accounts:mail139AuthenticationHelp'),
    }
  },
}

export const MAIL_189_PROVIDER: MailProvider = {
  id: '189',
  get name() { return t('accounts:mail189ProviderName') },
  domain: '189.cn',
  get description() { return t('accounts:mail189ProviderDescription') },
  searchAliases: ['189', '189邮箱', '中国电信', '电信邮箱', '天翼邮箱', '天翼', 'China Telecom', 'Telecom', 'mail.189.cn'],
  logo: mail189Logo,
  icon: Mail01Icon,
  preset: {
    domains: ['189.cn'],
    imap: { host: 'imap.189.cn', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.189.cn', port: 465, tls: 'implicit' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'clientPassword',
      title: t('accounts:mail189SetupTitle'),
      description: t('accounts:mail189SetupDescription'),
      emailHint: t('accounts:mail189EmailHint'),
      emailPlaceholder: 'you@189.cn',
      emailRequired: t('accounts:providerEmailRequired', { domains: '@189.cn' }),
      credentialHint: t('accounts:mail189ClientPasswordHint'),
      authenticationHelp: t('accounts:mail189AuthenticationHelp'),
      providerPolicyHelp: t('accounts:mail189ProviderPolicyHelp'),
    }
  },
}

const ICLOUD_DOMAINS = ['icloud.com', 'me.com', 'mac.com'] as const

export const ICLOUD_PROVIDER: MailProvider = {
  id: 'icloud',
  get name() { return t('accounts:icloudProviderName') },
  domain: ICLOUD_DOMAINS.join(' / '),
  get description() { return t('accounts:icloudProviderDescription') },
  searchAliases: ['iCloud', 'Apple', '苹果', '苹果邮箱'],
  logo: icloudMailLogo,
  icon: Mail01Icon,
  preset: {
    domains: ICLOUD_DOMAINS,
    imap: { host: 'imap.mail.me.com', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.mail.me.com', port: 587, tls: 'startTls' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'appPassword',
      title: t('accounts:icloudSetupTitle'),
      description: t('accounts:icloudSetupDescription'),
      emailHint: t('accounts:icloudEmailHint'),
      emailPlaceholder: 'you@icloud.com',
      emailRequired: t('accounts:icloudEmailRequired'),
      credentialHint: t('accounts:icloudAppPasswordHint'),
      authenticationHelp: t('accounts:icloudAuthenticationHelp'),
    }
  },
}

export const GMAIL_PROVIDER: MailProvider = {
  id: 'gmail',
  get name() { return t('accounts:gmailProviderName') },
  domain: 'gmail.com / Google Workspace',
  get description() {
    return t(supports('customOAuthClient') ? 'accounts:gmailProviderDescription' : 'accounts:gmailProviderDescriptionAppPassword')
  },
  searchAliases: ['Gmail', 'Google', 'googlemail.com', 'Google Workspace', 'Workspace', '谷歌', '谷歌邮箱'],
  logo: gmailLogo,
  icon: Mail01Icon,
  preset: {
    domains: 'organization',
    imap: { host: 'imap.gmail.com', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.gmail.com', port: 465, tls: 'implicit' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'appPassword',
      title: t('accounts:gmailSetupTitle'),
      description: t('accounts:gmailSetupDescription'),
      emailHint: t('accounts:gmailEmailHint'),
      emailPlaceholder: 'you@gmail.com',
      emailRequired: t('accounts:gmailEmailRequired'),
      credentialHint: t('accounts:gmailAppPasswordHint'),
      authenticationHelp: t('accounts:gmailAuthenticationHelp'),
    }
  },
  get customOAuth(): CustomOAuthSetup {
    return {
      signIn: {
        title: t('accounts:gmailOAuthSignInTitle'),
        description: t('accounts:gmailOAuthSignInDescription'),
        emailHint: t('accounts:gmailOAuthEmailHint'),
        emailPlaceholder: 'you@gmail.com',
        help: t('accounts:gmailOAuthHelp'),
      },
      clientIdPlaceholder: t('accounts:oauthClientIdPlaceholder'),
      clientSecretPlaceholder: t('accounts:oauthClientSecretPlaceholder'),
    }
  },
}

const SINA_COM_SERVERS: PresetServers = {
  imap: { host: 'imap.sina.com', port: 993, tls: 'implicit' },
  smtp: { host: 'smtp.sina.com', port: 465, tls: 'implicit' },
}
const SINA_SERVERS_BY_DOMAIN = {
  'sina.com': SINA_COM_SERVERS,
  'sina.cn': {
    imap: { host: 'imap.sina.cn', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.sina.cn', port: 465, tls: 'implicit' },
  },
} satisfies Record<string, PresetServers>
const SINA_DOMAINS = Object.keys(SINA_SERVERS_BY_DOMAIN)

/** Display-only rounding for official launcher icons; other logos keep their own shape. */
export function logoShapeClass(provider: Pick<MailProvider, 'logoShape'>): string | undefined {
  // Close to the corner radius iOS and Android apply to launcher icons.
  return provider.logoShape === 'launcher' ? 'rounded-[22.5%]' : undefined
}

export const SINA_PROVIDER: MailProvider = {
  id: 'sina',
  get name() { return t('accounts:sinaProviderName') },
  domain: SINA_DOMAINS.join(' / '),
  get description() { return t('accounts:sinaProviderDescription') },
  searchAliases: ['Sina', '新浪', '新浪邮箱', '新浪免费邮'],
  logo: sinaMailLogo,
  logoShape: 'launcher',
  icon: Mail01Icon,
  preset: { domains: SINA_DOMAINS, ...SINA_COM_SERVERS, serversByDomain: SINA_SERVERS_BY_DOMAIN },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'authorizationCode',
      title: t('accounts:sinaSetupTitle'),
      description: t('accounts:sinaSetupDescription'),
      emailHint: t('accounts:sinaEmailHint'),
      emailPlaceholder: 'you@sina.com',
      emailRequired: t('accounts:sinaEmailRequired'),
      credentialHint: t('accounts:sinaAuthorizationCodeHint'),
      authenticationHelp: t('accounts:sinaAuthenticationHelp'),
    }
  },
}

// An organization's address may look the same on either service. Only the
// explicitly selected preset determines where its dedicated password is used.
const HOSTED_MAIL = {
  feishu: { serverDomain: 'feishu.cn', logo: feishuLogo, searchAliases: ['Feishu', '飞书', '飞书邮箱', '企业邮箱'] },
  lark: { serverDomain: 'larksuite.com', logo: larkLogo, searchAliases: ['Lark Suite', '飞书国际版', '国际版飞书', '企业邮箱'] },
} as const

function hostedMailProvider(id: keyof typeof HOSTED_MAIL): MailProvider {
  const { serverDomain, logo, searchAliases } = HOSTED_MAIL[id]
  return {
    id,
    get name() { return t(`accounts:${id}ProviderName`) },
    get domain() { return t('accounts:organizationDomain') },
    get description() { return t(`accounts:${id}ProviderDescription`) },
    searchAliases: [...searchAliases, serverDomain],
    logo,
    icon: Mail01Icon,
    preset: {
      domains: 'organization',
      fixedEndpoint: true,
      imap: { host: `imap.${serverDomain}`, port: 993, tls: 'implicit' },
      smtp: { host: `smtp.${serverDomain}`, port: 465, tls: 'implicit' },
    },
    get setup(): ProviderSetup {
      return {
        credentialKind: 'appPassword',
        title: t(`accounts:${id}SetupTitle`),
        description: t(`accounts:${id}SetupDescription`),
        emailHint: t(`accounts:${id}EmailHint`),
        emailPlaceholder: 'you@company.com',
        emailRequired: t(`accounts:${id}EmailRequired`),
        credentialHint: t(`accounts:${id}AppPasswordHint`),
        authenticationHelp: t(`accounts:${id}AuthenticationHelp`),
        providerPolicyHelp: t(`accounts:${id}ProviderPolicyHelp`),
      }
    },
  }
}

export const FEISHU_PROVIDER = hostedMailProvider('feishu')
export const LARK_PROVIDER = hostedMailProvider('lark')

export const ALIYUN_PROVIDER: MailProvider = {
  id: 'aliyun',
  get name() { return t('accounts:aliyunProviderName') },
  domain: 'aliyun.com',
  get description() { return t('accounts:aliyunProviderDescription') },
  searchAliases: ['Aliyun', 'AliMail', 'Alibaba', 'mail.aliyun.com', '阿里邮箱', '阿里云'],
  logo: alimailLogo,
  logoShape: 'launcher',
  icon: Mail01Icon,
  preset: {
    domains: ['aliyun.com'],
    imap: { host: 'imap.aliyun.com', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.aliyun.com', port: 465, tls: 'implicit' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'appPassword',
      title: t('accounts:aliyunSetupTitle'),
      description: t('accounts:aliyunSetupDescription'),
      emailHint: t('accounts:aliyunEmailHint'),
      emailPlaceholder: 'you@aliyun.com',
      emailRequired: t('accounts:aliyunEmailRequired'),
      credentialHint: t('accounts:aliyunAppPasswordHint'),
      authenticationHelp: t('accounts:aliyunAuthenticationHelp'),
      providerPolicyHelp: t('accounts:aliyunProviderPolicyHelp'),
    }
  },
}

export const ALIYUN_QIYE_PROVIDER: MailProvider = {
  id: 'aliyun-qiye',
  get name() { return t('accounts:aliyunQiyeProviderName') },
  get domain() { return t('accounts:organizationDomain') },
  get description() { return t('accounts:aliyunQiyeProviderDescription') },
  searchAliases: ['Aliyun', 'AliMail', 'Alibaba', 'qiye.aliyun.com', 'mxhichina.com', '阿里邮箱', '阿里云企业邮箱', '万网企业邮箱', '企业邮箱'],
  logo: alimailLogo,
  logoShape: 'launcher',
  icon: Mail01Icon,
  preset: {
    domains: 'organization',
    imap: { host: 'imap.qiye.aliyun.com', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.qiye.aliyun.com', port: 465, tls: 'implicit' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'appPassword',
      title: t('accounts:aliyunQiyeSetupTitle'),
      description: t('accounts:aliyunQiyeSetupDescription'),
      emailHint: t('accounts:aliyunQiyeEmailHint'),
      emailPlaceholder: 'you@company.com',
      emailRequired: t('accounts:aliyunQiyeEmailRequired'),
      credentialHint: t('accounts:aliyunQiyeAppPasswordHint'),
      authenticationHelp: t('accounts:aliyunQiyeAuthenticationHelp'),
      providerPolicyHelp: t('accounts:aliyunQiyeProviderPolicyHelp'),
    }
  },
}

const YAHOO_DOMAINS = ['yahoo.com', 'ymail.com', 'rocketmail.com', 'myyahoo.com'] as const
const YAHOO_JAPAN_DOMAINS = new Set(['yahoo.co.jp', 'yahoo.jp', 'ymail.ne.jp'])
const YAHOO_REGIONAL_DOMAIN = /^yahoo\.(?:[a-z]{2}|(?:co|com)\.[a-z]{2})$/

function validateYahooDomain(domain: string): string | null {
  if (YAHOO_JAPAN_DOMAINS.has(domain)) return t('accounts:yahooJapanUnsupported')
  if ((YAHOO_DOMAINS as readonly string[]).includes(domain) || (!domain.endsWith('.jp') && YAHOO_REGIONAL_DOMAIN.test(domain))) return null
  return t('accounts:yahooEmailRequired')
}

export const YAHOO_PROVIDER: MailProvider = {
  id: 'yahoo',
  get name() { return t('accounts:yahooProviderName') },
  domain: 'yahoo.com / ymail.com / rocketmail.com',
  get description() { return t('accounts:yahooProviderDescription') },
  searchAliases: ['Yahoo', 'Yahoo Mail', 'ymail', 'rocketmail', 'myyahoo', 'mail.yahoo.com', '雅虎', '雅虎邮箱'],
  logo: yahooMailLogo,
  icon: Mail01Icon,
  preset: {
    domains: YAHOO_DOMAINS,
    validateDomain: validateYahooDomain,
    imap: { host: 'imap.mail.yahoo.com', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.mail.yahoo.com', port: 465, tls: 'implicit' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'appPassword',
      title: t('accounts:yahooSetupTitle'),
      description: t('accounts:yahooSetupDescription'),
      emailHint: t('accounts:yahooEmailHint'),
      emailPlaceholder: 'you@yahoo.com',
      emailRequired: t('accounts:yahooEmailRequired'),
      credentialHint: t('accounts:yahooAppPasswordHint'),
      authenticationHelp: t('accounts:yahooAuthenticationHelp'),
      providerPolicyHelp: t('accounts:yahooProviderPolicyHelp'),
    }
  },
}

export const YANDEX_PROVIDER: MailProvider = {
  id: 'yandex',
  get name() { return t('accounts:yandexProviderName') },
  domain: 'yandex.com / yandex.ru / ya.ru / Yandex 360',
  get description() { return t('accounts:yandexProviderDescription') },
  searchAliases: ['Yandex', 'Yandex Mail', 'Yandex 360', 'yandex.ru', 'ya.ru', 'yandex.by', 'yandex.kz', 'mail.yandex.com'],
  logo: yandexMailLogo,
  logoShape: 'launcher',
  icon: Mail01Icon,
  preset: {
    domains: 'organization',
    imap: { host: 'imap.yandex.com', port: 993, tls: 'implicit' },
    smtp: { host: 'smtp.yandex.com', port: 465, tls: 'implicit' },
  },
  get setup(): ProviderSetup {
    return {
      credentialKind: 'appPassword',
      title: t('accounts:yandexSetupTitle'),
      description: t('accounts:yandexSetupDescription'),
      emailHint: t('accounts:yandexEmailHint'),
      emailPlaceholder: 'you@yandex.com',
      emailRequired: t('accounts:yandexEmailRequired'),
      credentialHint: t('accounts:yandexAppPasswordHint'),
      authenticationHelp: t('accounts:yandexAuthenticationHelp'),
      providerPolicyHelp: t('accounts:yandexProviderPolicyHelp'),
    }
  },
}

// The ids are the host's reviewed provider ids and are also stored as the
// account's `providerId`. Outlook uses Microsoft's product icon; the work entry
// uses the Microsoft logo, as Microsoft's sign-in guidance asks for work or
// school accounts (see assets/providers/README.md).
export const MICROSOFT_PERSONAL_PROVIDER: MailProvider = {
  id: 'microsoft-personal',
  get name() { return t('accounts:microsoftPersonalProviderName') },
  get domain() { return 'outlook.com / hotmail.com / live.com' },
  get description() { return t('accounts:microsoftPersonalProviderDescription') },
  searchAliases: ['Outlook', 'Hotmail', 'Live', 'MSN', 'Microsoft', '微软'],
  logo: outlookLogo,
  icon: Mail01Icon,
  get signIn(): SignInSetup {
    return {
      title: t('accounts:microsoftPersonalSignInTitle'),
      description: t('accounts:microsoftPersonalSignInDescription'),
      emailHint: t('accounts:microsoftPersonalEmailHint'),
      emailPlaceholder: 'you@outlook.com',
      help: t('accounts:microsoftHelp'),
    }
  },
}

export const MICROSOFT_WORK_PROVIDER: MailProvider = {
  id: 'microsoft-work',
  get name() { return t('accounts:microsoftWorkProviderName') },
  get domain() { return t('accounts:microsoftWorkDomain') },
  get description() { return t('accounts:microsoftWorkProviderDescription') },
  searchAliases: ['Exchange', 'Office 365', 'Microsoft 365', 'Microsoft', '微软', '企业邮箱', '世纪互联', '21Vianet', '中国版', 'partner.outlook.cn', 'chinacloudapi'],
  logo: microsoftLogo,
  icon: Mail01Icon,
  get signIn(): SignInSetup {
    return {
      title: t('accounts:microsoftWorkSignInTitle'),
      description: t('accounts:microsoftWorkSignInDescription'),
      emailHint: t('accounts:microsoftWorkEmailHint'),
      emailPlaceholder: 'you@company.com',
      help: t('accounts:microsoftHelp'),
    }
  },
}

export const PROVIDERS: MailProvider[] = [
  GMAIL_PROVIDER, ICLOUD_PROVIDER, MICROSOFT_PERSONAL_PROVIDER, MICROSOFT_WORK_PROVIDER,
  QQ_PROVIDER, NETEASE_163_PROVIDER, NETEASE_126_PROVIDER, NETEASE_YEAH_PROVIDER,
  LINUXDO_PROVIDER, MAIL_139_PROVIDER, MAIL_189_PROVIDER,
  SINA_PROVIDER, FEISHU_PROVIDER, LARK_PROVIDER, ALIYUN_PROVIDER, ALIYUN_QIYE_PROVIDER,
  YAHOO_PROVIDER, YANDEX_PROVIDER,
  EXCHANGE_PROVIDER, POP3_PROVIDER, GENERIC_PROVIDER,
]

const CREDENTIAL_TEXT_KEYS = {
  password: {
    shared: 'accounts:sharedPasswordLabel', incoming: 'accounts:incomingPassword', outgoing: 'accounts:outgoingPassword',
    placeholder: 'accounts:enterPassword', help: 'accounts:providerPolicyHelpLink',
  },
  authorizationCode: {
    shared: 'accounts:authorizationCode', incoming: 'accounts:incomingAuthorizationCode', outgoing: 'accounts:outgoingAuthorizationCode',
    placeholder: 'accounts:enterAuthorizationCode', help: 'accounts:getAuthorizationCode',
  },
  appPassword: {
    shared: 'accounts:appPassword', incoming: 'accounts:incomingAppPassword', outgoing: 'accounts:outgoingAppPassword',
    placeholder: 'accounts:enterAppPassword', help: 'accounts:getAppPassword',
  },
  clientPassword: {
    shared: 'accounts:clientPasswordLabel', incoming: 'accounts:incomingClientPassword', outgoing: 'accounts:outgoingClientPassword',
    placeholder: 'accounts:enterClientPassword', help: 'accounts:getClientPassword',
  },
} as const

/** Shared form and recovery copy follows credential metadata, not provider names. */
export function providerCredentialText(setup?: ProviderSetup) {
  const keys = CREDENTIAL_TEXT_KEYS[setup?.credentialKind ?? 'password']
  return { shared: t(keys.shared), incoming: t(keys.incoming), outgoing: t(keys.outgoing), placeholder: t(keys.placeholder), help: t(keys.help) }
}

/** Address errors use only the preset's reviewed domains and localized guidance. */
export function providerEmailRequired(provider: MailProvider, emailAddress?: string): string {
  const preset = provider.preset
  if (preset && preset.domains !== 'organization' && preset.validateDomain && emailAddress) {
    const domain = /^[^\s@]+@([^\s@]+)$/.exec(emailAddress.trim())?.[1].toLowerCase()
    if (domain) {
      const error = preset.validateDomain(domain)
      if (error) return error
    }
  }
  const domains = preset?.domains
  return provider.setup?.emailRequired ?? (domains && domains !== 'organization'
    ? t('accounts:providerEmailRequired', { domains: domains.map((domain) => `@${domain}`).join(' / ') })
    : t('accounts:invalidEmail'))
}

/** Local filtering keeps the registry's order and follows the current UI language. */
export function filterProviders(providers: readonly MailProvider[], query: string): MailProvider[] {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean)
  return providers.filter((provider) => {
    const searchable = [provider.name, provider.domain, provider.description, ...(provider.searchAliases ?? [])]
      .join(' ').toLowerCase()
    return terms.every((term) => searchable.includes(term))
  })
}

/**
 * The provider an account was added with. An id this build does not know
 * (e.g. written by a newer version) still gets a label instead of failing.
 */
export function providerOf(providerId: string | null): MailProvider {
  return PROVIDERS.find((provider) => provider.id === providerId)
    ?? { ...GENERIC_PROVIDER, id: providerId, name: providerId ?? GENERIC_PROVIDER.name }
}
