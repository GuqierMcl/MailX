import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import { ArrowLeft01Icon, ArrowRight01Icon } from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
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
import { reportFailureTo } from '@/lib/report-failure'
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
import { BackupTourContext, useBackupTour } from '@/features/mail-backup/tour-state'
import { PracticeTour } from '@/features/mail-backup/practice-tour'
import { BackupTour, TourButton } from '@/features/mail-backup/tour'
import { useReadingCacheAvailable } from '@/features/mail-backup/cache-impact'
import { OfflineStoragePane } from './offline-storage-pane'
import { ReceivingPane } from './receiving-pane'
import { CategoriesPane } from './categories-pane'
import { TagsPane } from './tags-pane'
import { McpPane } from './mcp-pane'
import { webTransport } from '@/lib/host/env'
import { useExportSearch } from '@/features/attachment-export/api'
import { useExportNavigation } from './use-export-navigation'
import { WebServerPane } from './web-server-pane'
import { SyncBackupPane } from './sync-backup-pane'
import { AboutPane } from './about-pane'
import { ShortcutsPane } from './shortcuts-pane'
import { WebAccountPane } from '@/features/web-auth/web-account-security'
import { SettingsLoginAlertSlot } from '@/features/web-auth/login-alerts'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { cn } from '@/lib/utils'
import { SettingsSurface } from './settings-layout'
import { SETTINGS_SEARCH_ENTRIES, type SettingsSearchEntry } from './settings-search-index'
import { SettingsAnchorContext, useSettingsSearch } from './settings-search-state'
import { SettingsSearchField, SettingsSearchResults } from './settings-search-ui'
import { settingsSectionNameKey, visibleSettingsNavGroups, type SettingsSection } from './settings-sections'

export type { SettingsSection } from './settings-sections'

/** How long a setting located from search stays highlighted, and how long we wait for a lazy page to render it. */
const SETTINGS_ANCHOR_FLASH_CLASS = 'settings-anchor-flash'
const SETTINGS_ANCHOR_FLASH_MS = 1800
const SETTINGS_ANCHOR_WAIT_MS = 4000

/** Where the dialog opens. */
export type SettingsTarget = { section: SettingsSection; backup?: { accountId: string; folderId?: string }; exportTasks?: { jobId?: string }; contactsTab?: ContactsTab; ruleDraft?: MailRulePrefill; appearanceSection?: 'sidebar'; anchor?: string }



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
  const web = Boolean(webSession)
  const groups = visibleSettingsNavGroups({ web }).map((group) => ({
    id: group.id,
    heading: t(`settings:${group.headingKey}`),
    items: group.items.map((item) => ({ id: item.id, name: t(`settings:${item.nameKey}`), icon: item.icon })),
  }))

  const [section, setSection] = useState<SettingsSection>('general')
  const [contactsTabRequest, setContactsTabRequest] = useState<{ tab: ContactsTab; nonce: number; ruleDraft?: MailRulePrefill } | undefined>(undefined)
  const [appearanceFocusRequest, setAppearanceFocusRequest] = useState<{ section: 'sidebar'; nonce: number } | undefined>(undefined)
  const [anchorJump, setAnchorJump] = useState<{ anchor: string; nonce: number } | null>(null)
  const mainRef = useRef<HTMLDivElement>(null)
  const [exportContent, setExportContent] = useState<HTMLDivElement | null>(null)
  const exportsNav = useExportNavigation(mainRef, setExportContent)
  const searchInputRef = useRef<HTMLInputElement>(null)

  // Web-only and desktop-only pages or controls are not offered where they cannot render.
  const exportSearch = useExportSearch(webTransport && !!target)
  const showReadingCache = useReadingCacheAvailable(client, !!target)
  const searchEntries = useMemo(() => SETTINGS_SEARCH_ENTRIES.filter((entry) => {
    if (entry.id.startsWith('server.exports')) return exportSearch
    if (entry.section === 'webAccount' || entry.section === 'server') return Boolean(webSession)
    if (entry.section === 'diagnostics') return supports('diagnosticLogs')
    if (entry.id === 'receiving.offlineWindow' && supports('mailBackups')) return false
    if (entry.requiresReadingCache && !showReadingCache) return false
    if (entry.capability && !supports(entry.capability)) return false
    return true
  }), [webSession, exportSearch, showReadingCache])
  const search = useSettingsSearch(searchEntries, (entry: SettingsSearchEntry) => {
    if (entry.id.startsWith('server.exports')) exportsNav.fromSearch(entry.id)
    else exportsNav.reset()
    setSection(entry.section)
    setContactsTabRequest((prev) => (
      entry.contactsTab ? { tab: entry.contactsTab, nonce: (prev?.nonce ?? 0) + 1 } : undefined
    ))
    setAppearanceFocusRequest(undefined)
    setAnchorJump((prev) => ({ anchor: entry.id, nonce: (prev?.nonce ?? 0) + 1 }))
  }, web)

  // Reset the view whenever the dialog is opened with a new target.
  const [openedFor, setOpenedFor] = useState<SettingsTarget | null>(null)
  const [openNonce, setOpenNonce] = useState(0)
  if (target !== openedFor) {
    setOpenedFor(target)
    if (target?.section === 'server' && target.exportTasks && webTransport && webSession) {
      exportsNav.setPage({ tab: 'jobs', jobId: target.exportTasks.jobId })
    } else exportsNav.reset()
    if (target) {
      setOpenNonce((nonce) => nonce + 1)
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
      setAnchorJump((prev) => (
        target.anchor
          ? { anchor: target.anchor, nonce: (prev?.nonce ?? 0) + 1 }
          : null
      ))
      search.clear()
    }
  }
  const prevSectionRef = useRef(section)
  useLayoutEffect(() => {
    const sectionChanged = prevSectionRef.current !== section
    prevSectionRef.current = section
    if (!sectionChanged || anchorJump || appearanceFocusRequest || exportsNav.page) return
    if (mainRef.current) mainRef.current.scrollTop = 0
  }, [section, anchorJump, appearanceFocusRequest, exportsNav.page])
  const exportPageKey = exportsNav.page ? `${exportsNav.page.tab}:${exportsNav.page.jobId ?? ''}` : ''
  const paneResetKey = `${openNonce}|${section}|${exportPageKey}|${contactsTabRequest?.nonce ?? 0}`
  const selectSection = (next: SettingsSection) => {
    if (next === 'server' && exportsNav.page) exportsNav.back()
    else exportsNav.reset()
    setSection(next)
    setContactsTabRequest(undefined)
    setAppearanceFocusRequest(undefined)
    setAnchorJump(null)
    search.clear()
  }
  // Links inside a page end the search like the navigation does; otherwise the
  // results would keep covering the navigation for a page they did not open.
  const openContactsTab = (tab: ContactsTab) => {
    exportsNav.reset()
    setContactsTabRequest((prev) => ({ tab, nonce: (prev?.nonce ?? 0) + 1 }))
    setSection('contacts')
    setAppearanceFocusRequest(undefined)
    setAnchorJump(null)
    search.clear()
  }

  // Leaving exports unmounts the tabs. Only an export search should react to
  // that ref changing, or a jump back to an ordinary setting scrolls twice.
  const exportAnchorRoot = anchorJump?.anchor.startsWith('server.exports') ? exportContent : undefined

  // Scroll to the setting a search result points at and flash it once. Panes that
  // load their settings asynchronously mount the anchor later, so keep watching
  // the pane until it appears (bounded), instead of guessing a delay.
  useEffect(() => {
    if (!anchorJump) return
    // The download can take longer than the anchor wait. Start looking once the
    // management tabs mount and ignore the server overview hidden behind them.
    const container = exportAnchorRoot === undefined ? mainRef.current : exportAnchorRoot
    if (!container) return
    let flashTimer = 0
    let waitTimer = 0
    let observer: MutationObserver | null = null
    const findAnchor = () => {
      for (const candidate of container.querySelectorAll<HTMLElement>('[data-settings-anchor]')) {
        if (candidate.dataset.settingsAnchor === anchorJump.anchor) return candidate
      }
      return null
    }
    const flash = (target: HTMLElement) => {
      target.scrollIntoView?.({ block: 'center' })
      target.classList.add(SETTINGS_ANCHOR_FLASH_CLASS)
      flashTimer = window.setTimeout(() => target.classList.remove(SETTINGS_ANCHOR_FLASH_CLASS), SETTINGS_ANCHOR_FLASH_MS)
    }
    const existing = findAnchor()
    if (existing) {
      flash(existing)
    } else {
      observer = new MutationObserver(() => {
        const target = findAnchor()
        if (!target) return
        observer?.disconnect()
        observer = null
        window.clearTimeout(waitTimer)
        flash(target)
      })
      observer.observe(container, { childList: true, subtree: true })
      waitTimer = window.setTimeout(() => {
        observer?.disconnect()
        observer = null
      }, SETTINGS_ANCHOR_WAIT_MS)
    }
    return () => {
      window.clearTimeout(flashTimer)
      window.clearTimeout(waitTimer)
      observer?.disconnect()
      for (const el of container.querySelectorAll(`.${SETTINGS_ANCHOR_FLASH_CLASS}`)) el.classList.remove(SETTINGS_ANCHOR_FLASH_CLASS)
    }
  }, [anchorJump, exportAnchorRoot])

  const showTour = !!target && section === 'offlineStorage' && supports('mailBackups') && !!client.backups
  const tour = useBackupTour(showTour)
  const highlight = tour.active && !tour.active.position.menu && !tour.active.position.practice && !tour.active.position.library
  const sectionName = exportsNav.page ? t('settings:exports.title') : t(`settings:${settingsSectionNameKey(section, web)}`)
  const searchStatus = !search.expanded
    ? ''
    : search.hits.length === 0
      ? t('settings:searchNoResults')
      : t('settings:searchResultCount', { count: search.hits.length })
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
    <Dialog open={target !== null} onOpenChange={(open, details) => {
      if (open) return
      if (tour.active) {
        details.cancel()
        if (details.reason === 'escape-key') tour.active.close()
        return
      }
      if (details.reason === 'escape-key') {
        if (search.expanded) {
          details.cancel()
          search.clear()
          return
        }
        if (exportsNav.page) {
          details.cancel()
          setAnchorJump(null)
          exportsNav.stepBack()
          return
        }
      }
      onClose()
    }}>
      <DialogContent className="flex h-[min(680px,calc(100dvh-4rem))] flex-col gap-0 overflow-hidden rounded-2xl p-0 md:max-w-[780px] lg:max-w-[900px]">
        <BackupTourContext.Provider value={tour.active}>
        <DialogDescription className="sr-only">{t('settings:dialogDescription')}</DialogDescription>
        {/* Narrow windows turn the side navigation into a top strip instead of hiding it. */}
        <SidebarProvider
          style={{ '--sidebar-width': '13.5rem' } as CSSProperties}
          className="settings-sidebar grid min-h-0 flex-1 grid-cols-1 grid-rows-[auto_minmax(0,1fr)_auto] md:grid-cols-[var(--sidebar-width)_minmax(0,1fr)] md:grid-rows-[minmax(0,1fr)_auto]"
        >
          <Sidebar collapsible="none"
            className={cn('relative flex h-auto w-full shrink-0 flex-col border-b md:col-start-1 md:row-start-1 md:h-full md:w-(--sidebar-width) md:border-b-0',
              highlight && 'max-md:h-0 max-md:overflow-hidden max-md:border-0')}>
            <SidebarHeader className="flex shrink-0 flex-row items-center gap-2 py-2.5 pr-12 pl-4 md:flex-col md:items-stretch md:gap-2 md:px-4 md:pt-5 md:pb-2">
              <DialogTitle className="shrink-0 text-base font-semibold">{t('settings:title')}</DialogTitle>
              <SettingsSearchField state={search} inputRef={searchInputRef} statusText={searchStatus} />
            </SidebarHeader>
            <div className="relative flex min-h-0 min-w-0 flex-1">
              <nav
                ref={navRef}
                role="navigation"
                aria-label={t('settings:title')}
                aria-hidden={search.expanded || undefined}
                inert={search.expanded || undefined}
                onScroll={updateFade}
                style={navFadeMask(fade)}
                className="base-ui-disable-scrollbar flex min-h-0 min-w-0 flex-1 flex-row overflow-x-auto overflow-y-hidden md:flex-col md:overflow-x-hidden md:overflow-y-auto"
              >
                <div className="flex w-max md:w-full md:flex-col md:pb-2">
                  {groups.map((group) => (
                    <SidebarGroup key={group.id} className="w-auto shrink-0 py-2 md:w-full md:px-2.5 md:pt-2.5 md:pb-1" data-testid={`settings-nav-group-${group.id}`}>
                      {/* The strip in narrow windows has no room for headings. */}
                      <SidebarGroupLabel className="hidden md:flex">{group.heading}</SidebarGroupLabel>
                      <NavMenu items={group.items} section={section} onSelect={selectSection} />
                    </SidebarGroup>
                  ))}
                </div>
              </nav>
              {/* In the wide layout the results cover the navigation; in the narrow strip they cover the nav strip and drop over the page without moving it. */}
              {search.expanded && (
                <div
                  data-testid="settings-search-panel"
                  className="absolute inset-x-0 top-0 z-30 max-h-[min(60dvh,22rem,calc(100dvh-8rem))] overflow-y-auto rounded-b-xl border border-t-0 bg-popover shadow-lg md:inset-0 md:z-10 md:max-h-none md:rounded-none md:border-0 md:bg-sidebar md:shadow-none"
                >
                  <SettingsSearchResults state={search} />
                </div>
              )}
            </div>
          </Sidebar>
          <SettingsSurface className={cn('md:col-start-2 md:row-span-2 md:row-start-1', highlight && 'max-md:pb-(--tour-height)')}>
            <header className="flex shrink-0 items-center gap-2 px-6 pt-5 pb-3 md:pt-6 md:pr-12 md:pb-4">
              {exportsNav.page && (
                <button type="button" autoFocus aria-label={t('settings:exports.backToServer')}
                  onClick={() => selectSection('server')}
                  className="-ml-1.5 inline-flex size-7 items-center justify-center rounded-md text-muted-foreground hover:bg-muted/70 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">
                  <HugeiconsIcon icon={ArrowLeft01Icon} size={18} aria-hidden />
                </button>
              )}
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
              {showTour && <TourButton trigger={tour.trigger} start={() => { search.clear(); setAnchorJump(null); tour.start() }} />}
            </header>
            {webSession && target && <SettingsLoginAlertSlot key={webSession.sessionGeneration} />}
            <SettingsAnchorContext.Provider value={anchorJump}>
            {/* `relative` keeps visually hidden text inside this scroller. Without it that text stretches the
                clipped surface around it, and jumping to a setting scrolls the whole page out of view. */}
            <div ref={mainRef} data-slot="settings-detail-scroll" className="relative flex min-h-0 flex-1 flex-col overflow-y-auto">
              {/* A page that fails to render must not take the dialog, or the way to the other pages, with it. */}
              <FailureBoundary area="app" onFailure={reportFailureTo(client)} resetKey={paneResetKey} fallback={(retry) => (
                <>{tour.active && !tour.active.position.practice && <BackupTour status="error" />}
                <ErrorNotice layout="centered" message={t('settings:pageFailed')} detail={t('settings:pageFailedDetail')}
                  actionLabel={t('settings:retry')} onAction={retry} /></>
              )}>
                {section === 'webAccount' && webSession && <WebAccountPane onNavigate={selectSection} />}
                {section === 'server' && webSession && (
                  <WebServerPane
                    client={client}
                    exportsNav={{
                      ...exportsNav,
                      open: (initial) => {
                        setAnchorJump(null)
                        search.clear()
                        exportsNav.open(initial)
                      },
                    }}
                    onNavigate={selectSection}
                  />
                )}
                {section === 'general' && <GeneralPane client={client} />}
                {section === 'network' && <NetworkPane client={client} onNavigate={selectSection} onOpenAccounts={onOpenAccounts} />}
                {section === 'appearance' && <AppearancePane client={client} focusRequest={appearanceFocusRequest} />}
                {section === 'now' && <NowPane client={client} />}
                {section === 'shortcuts' && <ShortcutsPane client={client} />}
                {section === 'notifications' && (
                  <NotificationsPane
                    client={client}
                    onManageMutedSenders={() => openContactsTab('muted')}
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
                {section === 'offlineStorage' && <OfflineStoragePane client={client} focus={target?.backup} onNavigate={selectSection} />}
                {section === 'categories' && (
                  <CategoriesPane
                    client={client}
                    onNavigate={(nextSection, options) => {
                      if (nextSection === 'contacts' && options?.contactsTab) openContactsTab(options.contactsTab)
                      else selectSection(nextSection)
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
              </FailureBoundary>
            </div>
            </SettingsAnchorContext.Provider>
          </SettingsSurface>
          <footer className={cn('min-w-0 bg-sidebar px-2.5 pt-2 pb-3 md:col-start-1 md:row-start-2', highlight && 'max-md:hidden')}>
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
        {tour.active?.position.practice && <PracticeTour topic={tour.active.position.topic} close={tour.active.close}
          leave={menu => tour.active && tour.active.go({ ...tour.active.position, practice: false, menu })} />}
        </BackupTourContext.Provider>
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
