import type { IconSvgElement } from '@hugeicons/react'
import {
  Airplane01Icon,
  Briefcase01Icon,
  Calendar03Icon,
  FavouriteIcon,
  File01Icon,
  Folder01Icon,
  Invoice01Icon,
  Megaphone01Icon,
  Message01Icon,
  Mortarboard02Icon,
  News01Icon,
  Notification03Icon,
  Shield01Icon,
  ShoppingBag01Icon,
  SourceCodeIcon,
  UserIcon,
} from '@hugeicons/core-free-icons'
import { ACCOUNT_COLORS } from '@/features/accounts/account-color'
import type { CategoryAutoRule, CategoryIcon, MailCategory, MailCategoryDef } from '@/generated/accounts'
import { t } from '@/i18n'

export const CATEGORY_COLOR_PRESETS = ACCOUNT_COLORS

export const CATEGORY_ICON_LIST: { id: CategoryIcon; icon: IconSvgElement; labelKey: string }[] = [
  { id: 'user', icon: UserIcon, labelKey: 'mail:categoryIconUser' },
  { id: 'notification', icon: Notification03Icon, labelKey: 'mail:categoryIconNotification' },
  { id: 'news', icon: News01Icon, labelKey: 'mail:categoryIconNews' },
  { id: 'academic', icon: Mortarboard02Icon, labelKey: 'mail:categoryIconAcademic' },
  { id: 'briefcase', icon: Briefcase01Icon, labelKey: 'mail:categoryIconBriefcase' },
  { id: 'finance', icon: Invoice01Icon, labelKey: 'mail:categoryIconFinance' },
  { id: 'calendar', icon: Calendar03Icon, labelKey: 'mail:categoryIconCalendar' },
  { id: 'code', icon: SourceCodeIcon, labelKey: 'mail:categoryIconCode' },
  { id: 'shopping', icon: ShoppingBag01Icon, labelKey: 'mail:categoryIconShopping' },
  { id: 'travel', icon: Airplane01Icon, labelKey: 'mail:categoryIconTravel' },
  { id: 'heart', icon: FavouriteIcon, labelKey: 'mail:categoryIconHeart' },
  { id: 'shield', icon: Shield01Icon, labelKey: 'mail:categoryIconShield' },
  { id: 'document', icon: File01Icon, labelKey: 'mail:categoryIconDocument' },
  { id: 'chat', icon: Message01Icon, labelKey: 'mail:categoryIconChat' },
  { id: 'megaphone', icon: Megaphone01Icon, labelKey: 'mail:categoryIconMegaphone' },
  { id: 'folder', icon: Folder01Icon, labelKey: 'mail:categoryIconFolder' },
]

const ICON_BY_KEY: Record<CategoryIcon, IconSvgElement> = Object.fromEntries(
  CATEGORY_ICON_LIST.map((item) => [item.id, item.icon]),
) as Record<CategoryIcon, IconSvgElement>

export function categoryIconElement(icon: CategoryIcon | undefined | null): IconSvgElement {
  return (icon && ICON_BY_KEY[icon]) || Folder01Icon
}

export function builtinCategoryDefaultName(id: MailCategory): string {
  if (id === 'personal') return t('mail:categoryPersonal')
  if (id === 'notifications') return t('mail:categoryNotifications')
  if (id === 'newsletters') return t('mail:categoryNewsletters')
  return id
}

export function categoryDisplayName(
  category: Pick<MailCategoryDef, 'id' | 'isBuiltin' | 'name'> | MailCategory,
  categoriesById?: ReadonlyMap<string, MailCategoryDef>,
): string {
  if (typeof category === 'string') {
    const def = categoriesById?.get(category)
    if (def) {
      return def.name.trim() || builtinCategoryDefaultName(def.id)
    }
    return builtinCategoryDefaultName(category)
  }
  return category.name.trim() || builtinCategoryDefaultName(category.id)
}

export function defaultBuiltinCategories(): MailCategoryDef[] {
  return [
    {
      id: 'personal',
      isBuiltin: true,
      name: '',
      icon: 'user',
      color: '#2563eb',
      sortOrder: 0,
      enabled: true,
      foldInFocused: false,
      muteNotifications: false,
      inboxUnreadCount: 0,
      inboxTotalCount: 0,
      createdAt: '1970-01-01T00:00:00.000Z',
      updatedAt: '1970-01-01T00:00:00.000Z',
    },
    {
      id: 'notifications',
      isBuiltin: true,
      name: '',
      icon: 'notification',
      color: '#d97706',
      sortOrder: 10,
      enabled: true,
      foldInFocused: true,
      muteNotifications: false,
      inboxUnreadCount: 0,
      inboxTotalCount: 0,
      createdAt: '1970-01-01T00:00:00.000Z',
      updatedAt: '1970-01-01T00:00:00.000Z',
    },
    {
      id: 'newsletters',
      isBuiltin: true,
      name: '',
      icon: 'news',
      color: '#16a34a',
      sortOrder: 20,
      enabled: true,
      foldInFocused: true,
      muteNotifications: false,
      inboxUnreadCount: 0,
      inboxTotalCount: 0,
      createdAt: '1970-01-01T00:00:00.000Z',
      updatedAt: '1970-01-01T00:00:00.000Z',
    },
  ]
}

export const CATEGORY_STARTER_PRESETS: {
  key: string
  icon: CategoryIcon
  color: string
  get name(): string
}[] = [
  { key: 'research', icon: 'academic', color: '#7c3aed', get name() { return t('mail:categoryStarterResearch') } },
  { key: 'finance', icon: 'finance', color: '#0891b2', get name() { return t('mail:categoryStarterFinance') } },
  { key: 'work', icon: 'briefcase', color: '#2563eb', get name() { return t('mail:categoryStarterWork') } },
  { key: 'travel', icon: 'travel', color: '#db2777', get name() { return t('mail:categoryStarterTravel') } },
]

export function nextCategoryColor(categories: Pick<MailCategoryDef, 'color'>[]): string {
  const used = new Set(categories.map((c) => c.color.toLowerCase()))
  return (CATEGORY_COLOR_PRESETS.find((preset) => !used.has(preset.value)) ?? CATEGORY_COLOR_PRESETS[categories.length % CATEGORY_COLOR_PRESETS.length]).value
}

const PUBLIC_MAILBOX_DOMAINS = new Set([
  'gmail.com', 'googlemail.com', 'outlook.com', 'hotmail.com', 'live.com', 'msn.com',
  'icloud.com', 'me.com', 'mac.com', 'yahoo.com', 'yahoo.co.jp', 'ymail.com',
  'qq.com', 'foxmail.com', '163.com', '126.com', 'yeah.net', 'sina.com', 'sohu.com', 'aliyun.com', '139.com', '189.cn',
  'proton.me', 'protonmail.com', 'fastmail.com', 'zoho.com', 'gmx.com', 'gmx.de', 'web.de', 'aol.com', 'yandex.ru', 'mail.ru',
])

export function extractSenderDomain(address: string): string | null {
  const trimmed = address.trim().toLowerCase()
  const at = trimmed.lastIndexOf('@')
  if (at <= 0 || at === trimmed.length - 1) return null
  const domain = trimmed.slice(at + 1)
  return domain.includes('.') ? domain : null
}

export function isPublicMailboxDomain(domain: string): boolean {
  const normalized = domain.trim().toLowerCase().replace(/^@/, '')
  return PUBLIC_MAILBOX_DOMAINS.has(normalized)
}

export function hasAutoRuleContent(rule: CategoryAutoRule | null | undefined): boolean {
  if (!rule) return false
  return rule.sendersAndDomains.length > 0 || rule.subjectKeywords.length > 0 || rule.accountIds.length > 0
}
