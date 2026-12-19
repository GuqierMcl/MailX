import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ComputerIcon,
  LanguagesIcon,
  Moon02Icon,
  Sun03Icon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import type { ThemeMode } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import { t } from '@/i18n'
import { applyLanguage, type SupportedLocale } from '@/i18n/locale'
import { applyAppearance, cacheAppearance, cachedAppearance } from '@/lib/appearance'
import { cn } from '@/lib/utils'
import { recordPreauthLanguage, recordPreauthTheme } from './preauth-preferences'

const THEME_ORDER: ThemeMode[] = ['system', 'light', 'dark']
const THEME_ICONS = { system: ComputerIcon, light: Sun03Icon, dark: Moon02Icon }

/**
 * Quiet language and color-mode controls for standalone Web authentication and
 * OAuth consent pages, where the main workbench title bar and settings dialog
 * are not mounted yet.
 */
export function WebPageControls({ persistPreauthChoice = false }: { persistPreauthChoice?: boolean }) {
  const { i18n } = useTranslation()
  const [langOpen, setLangOpen] = useState(false)
  const [theme, setTheme] = useState<ThemeMode>(() => cachedAppearance().theme)

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === 'mailx.appearance') {
        const next = cachedAppearance()
        setTheme(next.theme)
        applyAppearance(next)
      }
    }
    window.addEventListener('storage', onStorage)
    return () => window.removeEventListener('storage', onStorage)
  }, [])

  const themeLabels: Record<ThemeMode, string> = {
    system: t('settings:system'),
    light: t('settings:light'),
    dark: t('settings:dark'),
  }
  const nextTheme = THEME_ORDER[(THEME_ORDER.indexOf(theme) + 1) % THEME_ORDER.length]!
  const themeAriaLabel = t('settings:themeToggle', {
    current: themeLabels[theme],
    next: themeLabels[nextTheme],
  })

  const handleCycleTheme = () => {
    const updated = { ...cachedAppearance(), theme: nextTheme }
    cacheAppearance(updated)
    applyAppearance(updated)
    const schemeMeta = document.querySelector('meta[name="color-scheme"]')
    if (schemeMeta) {
      schemeMeta.setAttribute(
        'content',
        nextTheme === 'light' || nextTheme === 'dark' ? nextTheme : 'light dark',
      )
    }
    if (persistPreauthChoice) {
      recordPreauthTheme(nextTheme)
    }
    setTheme(nextTheme)
  }

  const handleSelectLanguage = (code: SupportedLocale) => {
    setLangOpen(false)
    applyLanguage(code, code)
    if (persistPreauthChoice) {
      recordPreauthLanguage(code)
    }
  }

  return (
    <TooltipProvider>
      <div
        data-slot="web-page-controls"
        className="fixed top-3 right-3 z-20 flex items-center gap-1 select-none"
      >
        <Popover open={langOpen} onOpenChange={setLangOpen}>
          <PopoverTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="sm"
                aria-label={t('onboarding:language')}
                className="h-8 gap-1.5 px-2.5 text-xs text-muted-foreground hover:text-foreground"
              />
            }
          >
            <HugeiconsIcon icon={LanguagesIcon} strokeWidth={1.9} className="size-3.5" aria-hidden="true" />
            <span>{i18n.language.startsWith('zh') ? '中文' : 'EN'}</span>
          </PopoverTrigger>
          <PopoverContent align="end" className="w-36 p-1">
            {(['zh-CN', 'en'] as const).map((code) => {
              const active = i18n.language === code
              return (
                <button
                  key={code}
                  type="button"
                  onClick={() => handleSelectLanguage(code)}
                  className={cn(
                    'flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-xs transition-colors hover:bg-muted',
                    active && 'font-medium text-foreground',
                  )}
                >
                  <span>{code === 'zh-CN' ? '简体中文' : 'English'}</span>
                  {active && <HugeiconsIcon icon={Tick02Icon} className="size-3.5" aria-hidden="true" />}
                </button>
              )
            })}
          </PopoverContent>
        </Popover>

        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={themeAriaLabel}
                onClick={handleCycleTheme}
              >
                <HugeiconsIcon icon={THEME_ICONS[theme]} strokeWidth={2} aria-hidden="true" />
              </Button>
            }
          />
          <TooltipContent side="bottom">{themeAriaLabel}</TooltipContent>
        </Tooltip>
      </div>
    </TooltipProvider>
  )
}
