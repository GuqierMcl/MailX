import { useContext } from 'react'
import { MailxWordmark } from '@/components/mailx-wordmark'
import { cn } from '@/lib/utils'
import { hasCustomWebBrandName, resolveWebBrandName, type WebBrandingMetadata } from './auth-api'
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
        <img
          src={light}
          alt=""
          width={width}
          height={height}
          draggable={false}
          data-brand-icon="light"
          className={cn('shrink-0 object-contain dark:hidden', className)}
        />
        <img
          src={dark}
          alt=""
          width={width}
          height={height}
          draggable={false}
          data-brand-icon="dark"
          className={cn('hidden shrink-0 object-contain dark:block', className)}
        />
      </>
    )
  }
  const url = light ?? dark ?? (fallbackDefaultLogo ? `${import.meta.env.BASE_URL}logo.svg` : null)
  return url ? (
    <img
      src={url}
      alt=""
      width={width}
      height={height}
      draggable={false}
      data-brand-icon={light || dark ? 'custom' : 'default'}
      className={cn('shrink-0 object-contain', className)}
    />
  ) : null
}

export function WebBrandLabel({
  branding,
  className,
  wordmarkSvgClassName,
}: {
  branding?: WebBrandingMetadata | null
  className?: string
  wordmarkSvgClassName?: string
}) {
  if (hasCustomWebBrandName(branding)) {
    return <span className={className}>{resolveWebBrandName(branding)}</span>
  }
  return <MailxWordmark className={className} svgClassName={wordmarkSvgClassName} />
}

/**
 * Restrained top-left brand anchor rendered inside `ShellLayout`'s leading
 * title-bar slot on self-hosted Web (`WebInstanceSecurityContext` present).
 * Collapses the text label when the left sidebar is folded to its icon rail or
 * on narrow viewports so it stays optically balanced with the toolbar buttons
 * and centered search box, while Desktop stays completely unchanged.
 */
export function WebWorkbenchTitleBarBrand({ folded = false }: { folded?: boolean }) {
  const security = useContext(WebInstanceSecurityContext)
  if (!security) return null
  const branding = security.branding
  const brandName = resolveWebBrandName(branding)
  return (
    <div
      data-slot="web-title-bar-brand"
      data-folded={folded ? 'true' : 'false'}
      data-window-no-drag=""
      className="mr-0.5 flex h-7 items-center gap-2 pr-1.5 pl-1.5 text-xs font-semibold tracking-tight text-foreground select-none"
    >
      <WebBrandMark
        branding={branding}
        width={18}
        height={18}
        className="size-4.5 rounded-[4px]"
      />
      {!folded && (
        hasCustomWebBrandName(branding) ? (
          <span className="hidden max-w-32 truncate md:inline">{brandName}</span>
        ) : (
          <MailxWordmark className="hidden md:inline-flex" svgClassName="h-3" />
        )
      )}
    </div>
  )
}
