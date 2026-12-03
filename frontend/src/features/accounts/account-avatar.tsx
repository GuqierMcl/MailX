import { cn } from '@/lib/utils'
import { accountInitial, accountTextColor } from './account-color'
import { logoShapeClass, providerOf } from './providers'

/**
 * A bundled provider mark when enabled, otherwise the account's initial.
 * An optional identification color forms a thin border around the inset mark
 * unless `showColorRing` is false (e.g. when a leading AccountBar shows color).
 */
export function AccountAvatar({ displayName, color, providerId, useProviderIcon = true, showColorRing = true, className }: {
  displayName: string
  color: string | null
  providerId?: string | null
  useProviderIcon?: boolean
  showColorRing?: boolean
  className?: string
}) {
  const provider = providerOf(providerId ?? null)
  const logo = useProviderIcon ? provider.logo : undefined
  const ringColor = logo ? (showColorRing ? color : null) : color
  return (
    <span
      aria-hidden
      data-slot="account-avatar"
      style={ringColor ? logo ? { borderColor: ringColor } : { backgroundColor: ringColor, color: accountTextColor(ringColor) } : undefined}
      className={cn(
        'inline-flex size-6 shrink-0 items-center justify-center rounded-full text-xs font-medium select-none',
        logo ? ringColor && 'border-2 p-px'
          : ringColor ? '' : 'bg-muted text-muted-foreground ring-1 ring-border ring-inset',
        className,
      )}
    >
      {logo ? <img src={logo} alt="" aria-hidden className={cn('block size-full object-contain', logoShapeClass(provider))} /> : accountInitial(displayName)}
    </span>
  )
}
