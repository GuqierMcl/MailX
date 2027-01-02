import {
  AiMagicIcon,
  CloudSyncIcon,
  ComputerIcon,
  FilterHorizontalIcon,
  GlobalIcon,
  HardDriveDownloadIcon,
  HardDriveIcon,
  InboxIcon,
  KeyboardIcon,
  LanguagesIcon,
  Layers01Icon,
  MagicWand01Icon,
  McpServerIcon,
  Notification03Icon,
  PaintBoardIcon,
  PencilEdit02Icon,
  ServerStack01Icon,
  Shield01Icon,
  SquareLock02Icon,
  SunriseIcon,
  Tag01Icon,
  UserIcon,
} from '@hugeicons/core-free-icons'
import type { IconSvgElement } from '@hugeicons/react'

/**
 * Every settings page there is, whether or not it has a left-navigation entry.
 * The left navigation, the page titles and the settings search index all read
 * this one definition so a new page cannot silently miss one of them.
 */
export const SETTINGS_SECTION_IDS = [
  'webAccount',
  'server',
  'general',
  'network',
  'appearance',
  'now',
  'shortcuts',
  'notifications',
  'receiving',
  'compose',
  'mailEnhancements',
  'translation',
  'contacts',
  'categories',
  'tags',
  'localFolders',
  'offlineStorage',
  'security',
  'encryption',
  'ai',
  'mcp',
  'syncBackup',
  'diagnostics',
  'about',
] as const

export type SettingsSection = (typeof SETTINGS_SECTION_IDS)[number]

export type SettingsNavNameKey =
  | 'webAccountNav'
  | 'webServer.title'
  | 'general'
  | 'networkNav'
  | 'appearance'
  | 'now'
  | 'shortcuts'
  | 'notifications'
  | 'receiving'
  | 'compose'
  | 'mailEnhancements'
  | 'translation'
  | 'contacts'
  | 'categories'
  | 'tags'
  | 'localFolders'
  | 'mailStorageNav'
  | 'offlineStorageNav'
  | 'security'
  | 'encryption'
  | 'ai'
  | 'mcp'
  | 'syncBackupNav'

export type SettingsGroupHeadingKey = 'groupApp' | 'groupMail' | 'groupIntegrations'

export type SettingsNavItem = {
  id: SettingsSection
  nameKey: SettingsNavNameKey
  icon: IconSvgElement
  /** `webAccount` only exists in the self-hosted Web app's session. */
  webOnly?: boolean
}

export type SettingsNavGroup = {
  id: string
  headingKey: SettingsGroupHeadingKey
  items: readonly SettingsNavItem[]
}

/** The left navigation of the settings dialog: the single source for grouping and order. */
export const SETTINGS_NAV_GROUPS: readonly SettingsNavGroup[] = [
  {
    id: 'app',
    headingKey: 'groupApp',
    items: [
      { id: 'webAccount', nameKey: 'webAccountNav', icon: UserIcon, webOnly: true },
      { id: 'server', nameKey: 'webServer.title', icon: ServerStack01Icon, webOnly: true },
      { id: 'general', nameKey: 'general', icon: ComputerIcon },
      { id: 'network', nameKey: 'networkNav', icon: GlobalIcon },
      { id: 'appearance', nameKey: 'appearance', icon: PaintBoardIcon },
      { id: 'now', nameKey: 'now', icon: SunriseIcon },
      { id: 'shortcuts', nameKey: 'shortcuts', icon: KeyboardIcon },
      { id: 'notifications', nameKey: 'notifications', icon: Notification03Icon },
    ],
  },
  {
    id: 'mail',
    headingKey: 'groupMail',
    items: [
      { id: 'receiving', nameKey: 'receiving', icon: InboxIcon },
      { id: 'compose', nameKey: 'compose', icon: PencilEdit02Icon },
      { id: 'mailEnhancements', nameKey: 'mailEnhancements', icon: MagicWand01Icon },
      { id: 'translation', nameKey: 'translation', icon: LanguagesIcon },
      { id: 'contacts', nameKey: 'contacts', icon: FilterHorizontalIcon },
      { id: 'categories', nameKey: 'categories', icon: Layers01Icon },
      { id: 'tags', nameKey: 'tags', icon: Tag01Icon },
      { id: 'localFolders', nameKey: 'localFolders', icon: HardDriveIcon },
      { id: 'offlineStorage', nameKey: 'offlineStorageNav', icon: HardDriveDownloadIcon },
      { id: 'security', nameKey: 'security', icon: Shield01Icon },
      { id: 'encryption', nameKey: 'encryption', icon: SquareLock02Icon },
    ],
  },
  {
    id: 'integrations',
    headingKey: 'groupIntegrations',
    items: [
      { id: 'ai', nameKey: 'ai', icon: AiMagicIcon },
      { id: 'mcp', nameKey: 'mcp', icon: McpServerIcon },
      { id: 'syncBackup', nameKey: 'syncBackupNav', icon: CloudSyncIcon },
    ],
  },
]

/** Pages reached from elsewhere (the About footer, the About page) rather than the navigation. */
export type SettingsOffNavNameKey = 'diagnosticLogs' | 'about'

export type SettingsSectionNameKey = SettingsNavNameKey | SettingsOffNavNameKey

const OFF_NAV_NAME_KEYS: Partial<Record<SettingsSection, SettingsOffNavNameKey>> = {
  diagnostics: 'diagnosticLogs',
  about: 'about',
}

function hostNameKey(item: SettingsNavItem, web: boolean): SettingsNavNameKey {
  return web && item.id === 'offlineStorage' ? 'mailStorageNav' : item.nameKey
}

/** Groups to render for this host; the Web-only account page only shows in a Web session. */
export function visibleSettingsNavGroups({ web }: { web: boolean }): SettingsNavGroup[] {
  return SETTINGS_NAV_GROUPS
    .map((group) => ({ ...group, items: group.items.filter((item) => !item.webOnly || web)
      .map((item) => ({ ...item, nameKey: hostNameKey(item, web) })) }))
    .filter((group) => group.items.length > 0)
}

export function settingsSectionNameKey(section: SettingsSection, web = false): SettingsSectionNameKey {
  for (const group of SETTINGS_NAV_GROUPS) {
    for (const item of group.items) {
      if (item.id === section) return hostNameKey(item, web)
    }
  }
  return OFF_NAV_NAME_KEYS[section] ?? 'about'
}

/** The group heading a section sits under, or `null` for pages outside the navigation. */
export function settingsSectionGroupKey(section: SettingsSection): SettingsGroupHeadingKey | null {
  for (const group of SETTINGS_NAV_GROUPS) {
    if (group.items.some((item) => item.id === section)) return group.headingKey
  }
  return null
}
