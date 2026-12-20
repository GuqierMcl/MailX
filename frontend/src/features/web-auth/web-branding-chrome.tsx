import { useContext } from 'react'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import { cn } from '@/lib/utils'
import type { WebBrandingMetadata } from './auth-api'
import { WebInstanceSecurityContext } from './web-instance-security-context'

export function WebBrandMark({
  branding,
  width,
  height,
  className,
  fallbackDefaultLogo = true,
}: {
  branding?: WebBrandingMetadata | null
  width: number
  height: number
  className?: string
  fallbackDefaultLogo?: boolean
}) {
  const light = branding?.iconUrl?.trim() || null
  const dark = branding?.iconDarkUrl?.trim() || null
  if (light && dark && light !== dark) {
    return (
      <>
        <img src={light} alt="" width={width} height={height} draggable={false} data-brand-icon="light" className={cn('shrink-0 object-contain dark:hidden', className)} />
        <img src={dark} alt="" width={width} height={height} draggable={false} data-brand-icon="dark" className={cn('hidden shrink-0 object-contain dark:block', className)} />
      </>
    )
  }
  const url = light ?? dark ?? (fallbackDefaultLogo ? `${import.meta.env.BASE_URL}logo.svg` : null)
  return url ? (
    <img src={url} alt="" width={width} height={height} draggable={false} data-brand-icon={light || dark ? 'custom' : 'default'} className={cn('shrink-0 object-contain', className)} />
  ) : null
}

export function WebWorkbenchTitleBarBrand() {
  const branding = useContext(WebInstanceSecurityContext)?.branding
  const brandName = branding?.brandName?.trim() || null
  if (!brandName && !branding?.iconUrl?.trim() && !branding?.iconDarkUrl?.trim()) return null
  return (
    <TitleBarActions side="leading" order={-100}>
      <div data-slot="web-title-bar-brand" data-window-no-drag="" className="flex items-center gap-2 px-1.5 text-xs font-semibold tracking-tight text-foreground select-none">
        <WebBrandMark branding={branding} width={18} height={18} fallbackDefaultLogo={false} className="size-4.5 rounded-[4px]" />
        {brandName && <span className="max-w-44 truncate">{brandName}</span>}
      </div>
    </TitleBarActions>
  )
}
