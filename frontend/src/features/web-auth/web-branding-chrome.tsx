import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import { cn } from '@/lib/utils'
import {
  resolveWebBrandName,
  type WebBrandingMetadata,
  type WebLauncherLink,
} from './auth-api'

const LOOPBACK_HOSTS = new Set(['127.0.0.1', 'localhost', '::1', '[::1]'])

function isSafeLauncherHref(raw: string): boolean {
  const trimmed = raw.trim()
  if (!trimmed) return false
  try {
    const parsed = new URL(trimmed)
    if (parsed.protocol === 'https:') return Boolean(parsed.hostname)
    if (parsed.protocol === 'http:') return LOOPBACK_HOSTS.has(parsed.hostname)
    return false
  } catch {
    return false
  }
}

export function WebBrandMark({
  branding,
  size = 'sm',
  className,
}: {
  branding?: WebBrandingMetadata | null
  size?: 'sm' | 'md' | 'lg'
  className?: string
}) {
  const lightUrl = branding?.iconUrl?.trim() || null
  const darkUrl = branding?.iconDarkUrl?.trim() || null
  if (!lightUrl && !darkUrl) return null

  const sizeClass =
    size === 'lg'
      ? 'size-9 rounded-lg'
      : size === 'md'
        ? 'size-5 rounded-[5px]'
        : 'size-4 rounded-[4px]'

  if (lightUrl && darkUrl && lightUrl !== darkUrl) {
    return (
      <>
        <img
          src={lightUrl}
          alt=""
          aria-hidden
          data-brand-icon="light"
          className={cn('shrink-0 object-contain dark:hidden', sizeClass, className)}
        />
        <img
          src={darkUrl}
          alt=""
          aria-hidden
          data-brand-icon="dark"
          className={cn('hidden shrink-0 object-contain dark:block', sizeClass, className)}
        />
      </>
    )
  }

  return (
    <img
      src={lightUrl ?? darkUrl ?? undefined}
      alt=""
      aria-hidden
      data-brand-icon="single"
      className={cn('shrink-0 object-contain', sizeClass, className)}
    />
  )
}

function SuiteGridGlyph() {
  const coords = [3.5, 8, 12.5]
  return (
    <svg aria-hidden viewBox="0 0 16 16" className="size-4" fill="currentColor">
      {coords.flatMap((cy) =>
        coords.map((cx) => <circle key={`${cx}-${cy}`} cx={cx} cy={cy} r={1.25} />),
      )}
    </svg>
  )
}

export function WebSuiteLauncher({
  links,
}: {
  links?: readonly WebLauncherLink[] | null
}) {
  const { t, i18n } = useTranslation('settings')
  const validLinks = (links ?? []).filter(
    (item) => item.name.trim() !== '' && isSafeLauncherHref(item.url),
  )
  if (validLinks.length === 0) return null

  const activeLang = (i18n.resolvedLanguage ?? i18n.language ?? '').toLowerCase()
  const isEnglish = activeLang.startsWith('en')
  const label = t('webSuiteLauncherLabel')

  return (
    <Popover>
      <PopoverTrigger
        render={
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={label}
            title={label}
            data-slot="web-suite-launcher-trigger"
          />
        }
      >
        <SuiteGridGlyph />
      </PopoverTrigger>
      <PopoverContent align="start" sideOffset={8} className="w-72 gap-1.5 p-2">
        <div className="px-1.5 pt-0.5 text-[11px] font-medium text-muted-foreground">
          {label}
        </div>
        <div className="grid grid-cols-2 gap-1">
          {validLinks.map((item) => {
            const desc = isEnglish
              ? item.descriptionEn?.trim() || item.description?.trim()
              : item.description?.trim() || item.descriptionEn?.trim()
            return (
              <a
                key={`${item.name}-${item.url}`}
                href={item.url}
                target="_blank"
                rel="noopener noreferrer"
                className="flex flex-col gap-0.5 rounded-md px-2.5 py-2 text-left transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
              >
                <span className="truncate text-xs font-medium text-foreground">
                  {item.name}
                </span>
                {desc && (
                  <span className="line-clamp-1 text-[11px] text-muted-foreground">
                    {desc}
                  </span>
                )}
              </a>
            )
          })}
        </div>
      </PopoverContent>
    </Popover>
  )
}

export function WebPublicBrandBar({
  branding,
}: {
  branding?: WebBrandingMetadata | null
}) {
  if (!branding?.launcherLinks?.length) return null
  return (
    <div
      data-slot="web-public-brand-bar"
      className="fixed top-3 left-3 z-20 flex items-center gap-1.5"
    >
      <WebSuiteLauncher links={branding.launcherLinks} />
      <WebBrandMark branding={branding} size="md" />
      <span className="text-xs font-medium text-foreground/90">
        {resolveWebBrandName(branding)}
      </span>
    </div>
  )
}

export function WebWorkbenchTitleBarBrand({
  branding,
}: {
  branding?: WebBrandingMetadata | null
}) {
  const customName = branding?.brandName?.trim() || null
  const hasIcon = Boolean(branding?.iconUrl?.trim() || branding?.iconDarkUrl?.trim())
  const hasLauncher = Boolean(branding?.launcherLinks?.length)
  if (!customName && !hasIcon && !hasLauncher) return null

  return (
    <TitleBarActions side="leading" order={-100}>
      <div data-slot="web-titlebar-brand" className="flex items-center gap-1">
        <WebSuiteLauncher links={branding?.launcherLinks} />
        {(hasIcon || customName) && (
          <div className="flex items-center gap-1.5 px-1">
            <WebBrandMark branding={branding} size="sm" />
            {customName && (
              <span className="max-w-44 truncate text-xs font-semibold tracking-tight text-sidebar-foreground">
                {customName}
              </span>
            )}
          </div>
        )}
      </div>
    </TitleBarActions>
  )
}
