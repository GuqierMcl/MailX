import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useContext, useEffect, useRef, useState, type CSSProperties } from 'react'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import { AiMagicIcon, ArrowLeft01Icon, ArrowRight01Icon, CloudSyncIcon, ComputerIcon, FilterHorizontalIcon, GlobalIcon, HardDriveDownloadIcon, HardDriveIcon, InboxIcon, KeyboardIcon, LanguagesIcon, Layers01Icon, MagicWand01Icon, McpServerIcon, Notification03Icon, PaintBoardIcon, PencilEdit02Icon, ServerStack01Icon, Shield01Icon, SquareLock02Icon, SunriseIcon, Tag01Icon, UserIcon } from '@hugeicons/core-free-icons'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import {
  Sidebar,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
} from '@/components/ui/sidebar'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { DiagnosticsPane } from './diagnostics-pane'
import { SecurityPane } from './security-pane'
import { EncryptionPane } from './encryption-pane'
import { AiPane } from './ai-pane'
import { TranslationPane } from './translation-pane'
import { AppearancePane } from './appearance-pane'
import { NotificationsPane } from './notifications-pane'
import { NowPane } from './now-pane'
import { ComposePane } from './compose-pane'
import { ContactsPane, type ContactsTab } from './contacts-pane'
import type { MailRulePrefill } from './mail-rule-utils'
import { GeneralPane } from './general-pane'
import { NetworkPane } from './network-pane'
import { MailEnhancementsPane } from './mail-enhancements-pane'
import { LocalFoldersPane } from './local-folders-pane'
import { OfflineStoragePane } from './offline-storage-pane'
import { ReceivingPane } from './receiving-pane'
import { CategoriesPane } from './categories-pane'
import { TagsPane } from './tags-pane'
import { McpPane } from './mcp-pane'
import { WebServerPane } from './web-server-pane'
import { SyncBackupPane } from './sync-backup-pane'
import { AboutPane } from './about-pane'
import { ShortcutsPane } from './shortcuts-pane'
import { WebAccountPane } from '@/features/web-auth/web-account-security'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { cn } from '@/lib/utils'

/** `about` has no entry in the navigation; it opens from the MailX name and version at its foot. */
export type SettingsSection = 'webAccount' | 'server' | 'general' | 'network' | 'appearance' | 'now' | 'shortcuts' | 'notifications' | 'diagnostics' | 'receiving' | 'compose' | 'contacts' | 'mailEnhancements' | 'localFolders' | 'offlineStorage' | 'categories' | 'tags' | 'security' | 'encryption' | 'translation' | 'ai' | 'mcp' | 'syncBackup' | 'about'
/** Where the dialog opens. */
export type SettingsTarget = { section: SettingsSection; contactsTab?: ContactsTab; ruleDraft?: MailRulePrefill; appearanceSection?: 'sidebar' }



type SettingsDialogProps = {
  client: MailxClient
  target: SettingsTarget | null
  onClose: () => void
  onOpenAccounts?: () => void
  onReplayOnboarding?: () => void
  onViewContact?: (person: { address: string; senderName?: string | null; name: string | null }) => void
}

/** Application preferences. Email accounts have their own dialog. */
export function SettingsDialog({ client, target, onClose, onOpenAccounts, onReplayOnboarding, onViewContact }: SettingsDialogProps) {
  useTranslation()
  const webSession = useContext(WebSessionContext)
  type NavItem = { id: SettingsSection; name: string; icon: IconSvgElement }
  const GROUPS: { id: string; heading: string; items: NavItem[] }[] = [
    {
      id: 'app',
      heading: t('settings:groupApp'),
      items: [
        ...(webSession ? [
          { id: 'webAccount' as const, name: t('settings:webAccountNav'), icon: UserIcon },
          { id: 'server' as const, name: t('settings:webServer.title'), icon: ServerStack01Icon },
        ] : []),
        { id: 'general', name: t('settings:general'), icon: ComputerIcon },
        { id: 'network', name: t('settings:networkNav'), icon: GlobalIcon },
        { id: 'appearance', name: t('settings:appearance'), icon: PaintBoardIcon },
        { id: 'now', name: t('settings:now'), icon: SunriseIcon },
        { id: 'shortcuts', name: t('settings:shortcuts'), icon: KeyboardIcon },
        { id: 'notifications', name: t('settings:notifications'), icon: Notification03Icon },
      ],
    },
    {
      id: 'mail',
      heading: t('settings:groupMail'),
      items: [
        { id: 'receiving', name: t('settings:receiving'), icon: InboxIcon },
        { id: 'compose', name: t('settings:compose'), icon: PencilEdit02Icon },
        { id: 'mailEnhancements', name: t('settings:mailEnhancements'), icon: MagicWand01Icon },
        { id: 'translation', name: t('settings:translation'), icon: LanguagesIcon },
        { id: 'contacts', name: t('settings:contacts'), icon: FilterHorizontalIcon },
        { id: 'categories', name: t('settings:categories'), icon: Layers01Icon },
        { id: 'tags', name: t('settings:tags'), icon: Tag01Icon },
        { id: 'localFolders', name: t('settings:localFolders'), icon: HardDriveIcon },
        { id: 'offlineStorage', name: t('settings:offlineStorageNav'), icon: HardDriveDownloadIcon },
        { id: 'security', name: t('settings:security'), icon: Shield01Icon },
        { id: 'encryption', name: t('settings:encryption'), icon: SquareLock02Icon },
      ],
    },
    { id: 'integrations', heading: t('settings:groupIntegrations'), items: [
      { id: 'ai', name: t('settings:ai'), icon: AiMagicIcon },
      { id: 'mcp', name: t('settings:mcp'), icon: McpServerIcon },
      { id: 'syncBackup', name: t('settings:syncBackupNav'), icon: CloudSyncIcon },
    ] },
  ]
  const [section, setSection] = useState<SettingsSection>('general')
  const [contactsTabRequest, setContactsTabRequest] = useState<{ tab: ContactsTab; nonce: number; ruleDraft?: MailRulePrefill } | undefined>(undefined)
  const [appearanceFocusRequest, setAppearanceFocusRequest] = useState<{ section: 'sidebar'; nonce: number } | undefined>(undefined)

  // Reset the view whenever the dialog is opened with a new target.
  const [openedFor, setOpenedFor] = useState<SettingsTarget | null>(null)
  if (target !== openedFor) {
    setOpenedFor(target)
    if (target) {
      setSection(target.section)
      setContactsTabRequest((prev) => (
        target.contactsTab || target.ruleDraft
          ? {
              tab: target.contactsTab ?? 'incoming',
              nonce: (prev?.nonce ?? 0) + 1,
              ...(target.ruleDraft ? { ruleDraft: target.ruleDraft } : {}),
            }
          : undefined
      ))
      setAppearanceFocusRequest((prev) => (
        target.appearanceSection
          ? { section: target.appearanceSection, nonce: (prev?.nonce ?? 0) + 1 }
          : undefined
      ))
    }
  }
  const selectSection = (next: SettingsSection) => {
    setSection(next)
    setContactsTabRequest(undefined)
    setAppearanceFocusRequest(undefined)
  }

  const sectionName = section === 'about'
    ? t('settings:about')
    : section === 'diagnostics'
      ? t('settings:diagnosticLogs')
      : GROUPS.flatMap((group) => group.items).find((item) => item.id === section)?.name
  const navRef = useRef<HTMLElement>(null)
  const [fade, setFade] = useState({ top: false, bottom: false })
  const updateFade = () => {
    const el = navRef.current
    if (!el) return
    const top = el.scrollTop > 1
    const bottom = el.scrollTop + el.clientHeight < el.scrollHeight - 1
    setFade((prev) => (prev.top === top && prev.bottom === bottom ? prev : { top, bottom }))
  }
  useEffect(() => {
    if (!target) return
    const el = navRef.current
    if (!el) return
    updateFade()
    const observer = new ResizeObserver(updateFade)
    observer.observe(el)
    for (const child of el.children) observer.observe(child)
    return () => observer.disconnect()
  }, [target])

  return (
    <Dialog open={target !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="flex h-[min(680px,calc(100dvh-4rem))] flex-col gap-0 overflow-hidden rounded-2xl p-0 md:max-w-[780px] lg:max-w-[900px]">
        <DialogDescription className="sr-only">{t('settings:dialogDescription')}</DialogDescription>
        {/* Narrow windows turn the side navigation into a top strip instead of hiding it. */}
        <SidebarProvider
          style={{ '--sidebar-width': '13.5rem' } as CSSProperties}
          className="settings-sidebar grid min-h-0 flex-1 grid-cols-1 grid-rows-[auto_minmax(0,1fr)_auto] md:grid-cols-[var(--sidebar-width)_minmax(0,1fr)] md:grid-rows-[minmax(0,1fr)_auto]"
        >
          <Sidebar collapsible="none"
            className="h-auto w-full shrink-0 flex-row items-center border-b pr-12 md:col-start-1 md:row-start-1 md:h-full md:w-(--sidebar-width) md:flex-col md:items-stretch md:border-b-0 md:pr-0">
            <SidebarHeader className="shrink-0 px-4 py-3 md:px-4 md:pt-5 md:pb-2">
              <DialogTitle className="text-base font-semibold">{t('settings:title')}</DialogTitle>
            </SidebarHeader>
            <nav
              ref={navRef}
              role="navigation"
              aria-label={t('settings:title')}
              onScroll={updateFade}
              style={navFadeMask(fade)}
              className="base-ui-disable-scrollbar flex min-h-0 min-w-0 flex-1 flex-row overflow-x-auto overflow-y-hidden md:flex-col md:overflow-x-hidden md:overflow-y-auto"
            >
              <div className="flex w-max md:w-full md:flex-col md:pb-2">
                {GROUPS.map((group) => (
                  <SidebarGroup key={group.id} className="w-auto shrink-0 py-2 md:w-full md:px-2.5 md:pt-2.5 md:pb-1" data-testid={`settings-nav-group-${group.id}`}>
                    {/* The strip in narrow windows has no room for headings. */}
                    <SidebarGroupLabel className="hidden md:flex">{group.heading}</SidebarGroupLabel>
                    <NavMenu items={group.items} section={section} onSelect={selectSection} />
                  </SidebarGroup>
                ))}
              </div>
            </nav>
          </Sidebar>
          <main className="flex min-h-0 min-w-0 transform-gpu flex-col overflow-hidden bg-(--settings-canvas) md:col-start-2 md:row-span-2 md:row-start-1">
            <header className="flex shrink-0 items-center gap-2 px-6 pt-5 pb-3 md:pt-6 md:pr-12 md:pb-4">
              {section === 'diagnostics' && (
                <button
                  type="button"
                  aria-label={t('settings:about')}
                  onClick={() => selectSection('about')}
                  className="-ml-1.5 inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted/70 hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                >
                  <HugeiconsIcon icon={ArrowLeft01Icon} size={18} strokeWidth={2} aria-hidden />
                </button>
              )}
              <h2 className="text-lg font-semibold tracking-tight">{sectionName}</h2>
            </header>
            <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
              {section === 'webAccount' && webSession && <WebAccountPane onNavigate={selectSection} />}
              {section === 'server' && webSession && <WebServerPane onNavigate={selectSection} />}
              {section === 'general' && <GeneralPane client={client} />}
              {section === 'network' && <NetworkPane client={client} onNavigate={selectSection} onOpenAccounts={onOpenAccounts} />}
              {section === 'appearance' && <AppearancePane client={client} focusRequest={appearanceFocusRequest} />}
              {section === 'now' && <NowPane client={client} />}
              {section === 'shortcuts' && <ShortcutsPane client={client} />}
              {section === 'notifications' && (
                <NotificationsPane
                  client={client}
                  onManageMutedSenders={() => {
                    setContactsTabRequest((prev) => ({ tab: 'muted', nonce: (prev?.nonce ?? 0) + 1 }))
                    setSection('contacts')
                  }}
                />
              )}
              {section === 'diagnostics' && supports('diagnosticLogs') && <DiagnosticsPane client={client} />}
              {section === 'receiving' && <ReceivingPane client={client} onNavigate={selectSection} />}
              {section === 'compose' && <ComposePane client={client} />}
              {section === 'contacts' && (
                <ContactsPane
                  client={client}
                  initialTabRequest={contactsTabRequest}
                  onViewContact={onViewContact}
                  onManageCategories={() => selectSection('categories')}
                />
              )}
              {section === 'mailEnhancements' && <MailEnhancementsPane client={client} />}
              {section === 'localFolders' && <LocalFoldersPane client={client} />}
              {section === 'offlineStorage' && <OfflineStoragePane client={client} onNavigate={selectSection} />}
              {section === 'categories' && (
                <CategoriesPane
                  client={client}
                  onNavigate={(nextSection, options) => {
                    if (nextSection === 'contacts' && options?.contactsTab) {
                      setContactsTabRequest((prev) => ({ tab: options.contactsTab!, nonce: (prev?.nonce ?? 0) + 1 }))
                      setSection('contacts')
                    } else {
                      selectSection(nextSection)
                    }
                  }}
                />
              )}
              {section === 'tags' && <TagsPane client={client} />}
              {section === 'security' && <SecurityPane client={client} />}
              {section === 'encryption' && <EncryptionPane client={client} />}
              {section === 'translation' && <TranslationPane client={client} onNavigate={selectSection} />}
              {section === 'ai' && <AiPane client={client} assistantChat onNavigate={selectSection} />}
              {section === 'mcp' && <McpPane client={client} onNavigate={selectSection} />}
              {section === 'syncBackup' && <SyncBackupPane client={client} />}
              {section === 'about' && (
                <AboutPane
                  client={client}
                  onReplayOnboarding={onReplayOnboarding}
                  onOpenDiagnostics={supports('diagnosticLogs') ? () => selectSection('diagnostics') : undefined}
                />
              )}
            </div>
          </main>
          <footer className="min-w-0 bg-sidebar px-2.5 pt-2 pb-3 md:col-start-1 md:row-start-2">
            <button
              type="button"
              aria-label={t('settings:about')}
              aria-current={section === 'about' ? 'page' : undefined}
              onClick={() => selectSection('about')}
              className={cn(
                'group/about flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left outline-none transition-colors hover:bg-sidebar-accent focus-visible:ring-2 focus-visible:ring-sidebar-ring',
                (section === 'about' || section === 'diagnostics') && 'bg-primary text-primary-foreground hover:bg-primary/90',
              )}
            >
              <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                <span className={cn('text-sm font-medium', (section === 'about' || section === 'diagnostics') ? 'text-primary-foreground' : 'text-sidebar-foreground/80')}>MailX</span>
                <span className={cn('text-xs break-all tabular-nums', (section === 'about' || section === 'diagnostics') ? 'text-primary-foreground/80' : 'text-muted-foreground')}>{__APP_VERSION__}</span>
              </span>
              <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} aria-hidden className={cn('size-4 shrink-0', (section === 'about' || section === 'diagnostics') ? 'text-primary-foreground/80' : 'text-muted-foreground')} />
            </button>
          </footer>
        </SidebarProvider>
      </DialogContent>
    </Dialog>
  )
}

function navFadeMask({ top, bottom }: { top: boolean; bottom: boolean }): CSSProperties | undefined {
  if (!top && !bottom) return undefined
  const stops = `${top ? 'transparent, black 20px' : 'black, black'}, ${bottom ? 'black calc(100% - 20px), transparent' : 'black, black'}`
  const gradient = `linear-gradient(to bottom, ${stops})`
  return { maskImage: gradient, WebkitMaskImage: gradient }
}

function NavMenu({ items, section, onSelect }: { items: { id: SettingsSection; name: string; icon: IconSvgElement }[]; section: SettingsSection; onSelect: (section: SettingsSection) => void }) {
  return (
    <SidebarGroupContent>
      <SidebarMenu className="flex-row gap-0.5 md:flex-col">
        {items.map((item) => (
          <SidebarMenuItem key={item.id} className="shrink-0">
            <SidebarMenuButton isActive={item.id === section} onClick={() => onSelect(item.id)} className="h-8.5 gap-2.5 rounded-lg px-2.5 text-[0.8125rem]">
              <HugeiconsIcon icon={item.icon} />
              <span>{item.name}</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
        ))}
      </SidebarMenu>
    </SidebarGroupContent>
  )
}
