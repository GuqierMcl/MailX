import { createContext, useContext, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import type { AccountIcon } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { accountInitial, accountTextColor } from './account-color'
import { presetAccountIconById } from './account-icon-presets'
import { logoShapeClass, providerOf } from './providers'

const AccountIconSourceContext = createContext<MailxClient | null>(null)

/** Provides `MailxClient` so any `AccountAvatar` below can load custom uploaded icons. */
export function AccountIconSourceProvider({ client, children }: {
  client: MailxClient
  children: ReactNode
}) {
  return (
    <AccountIconSourceContext.Provider value={client}>
      {children}
    </AccountIconSourceContext.Provider>
  )
}

function CustomAccountIconImage({ client, accountId, hash, fallback }: {
  client: MailxClient
  accountId: string
  hash: string
  fallback: ReactNode
}) {
  const query = useQuery({
    queryKey: ['account-icon', accountId, hash],
    queryFn: () => client.getAccountIcon(accountId),
    staleTime: Infinity,
    gcTime: 60 * 60 * 1000,
  })
  if (!query.data) return <>{fallback}</>
  return (
    <img
      src={`data:${query.data.mimeType};base64,${query.data.data}`}
      alt=""
      aria-hidden
      className="block size-full rounded-full object-cover"
    />
  )
}

/**
 * Displays an account's avatar with priority:
 * 1. Custom icon (`custom` uploaded image, `preset` vector icon, or `emoji`)
 * 2. Bundled provider mark when `useProviderIcon` is enabled
 * 3. Account initial + identification color
 *
 * An optional identification color forms a thin border around image marks
 * unless `showColorRing` is false (e.g. when a leading AccountBar shows color).
 */
export function AccountAvatar({
  accountId,
  displayName,
  color,
  providerId,
  useProviderIcon = true,
  icon = null,
  showColorRing = true,
  className,
}: {
  accountId?: string
  displayName: string
  color: string | null
  providerId?: string | null
  useProviderIcon?: boolean
  icon?: AccountIcon | null
  showColorRing?: boolean
  className?: string
}) {
  const client = useContext(AccountIconSourceContext)
  const provider = providerOf(providerId ?? null)

  // 1. Custom uploaded image (BlobStore-backed, fetched via React Query)
  if (icon?.kind === 'custom') {
    const ringColor = showColorRing ? color : null
    const fallback = (
      <span
        style={color ? { backgroundColor: color, color: accountTextColor(color) } : undefined}
        className={cn(
          'inline-flex size-full items-center justify-center rounded-full',
          !color && 'bg-muted text-muted-foreground',
        )}
      >
        {accountInitial(displayName)}
      </span>
    )
    return (
      <span
        aria-hidden
        data-slot="account-avatar"
        data-icon-kind="custom"
        style={ringColor ? { borderColor: ringColor } : undefined}
        className={cn(
          'inline-flex size-6 shrink-0 items-center justify-center overflow-hidden rounded-full text-xs font-medium select-none',
          ringColor ? 'border-[1.5px] p-px' : 'bg-muted/40 ring-1 ring-border/60 ring-inset',
          className,
        )}
      >
        {accountId && client ? (
          <CustomAccountIconImage client={client} accountId={accountId} hash={icon.hash} fallback={fallback} />
        ) : fallback}
      </span>
    )
  }

  // 2. Built-in curated vector icon (uses identification color as solid fill)
  if (icon?.kind === 'preset') {
    const presetIcon = presetAccountIconById(icon.id)
    if (presetIcon) {
      return (
        <span
          aria-hidden
          data-slot="account-avatar"
          data-icon-kind="preset"
          data-icon-id={icon.id}
          style={color ? { backgroundColor: color, color: accountTextColor(color) } : undefined}
          className={cn(
            'inline-flex size-6 shrink-0 items-center justify-center rounded-full text-xs font-medium select-none',
            !color && 'bg-muted text-foreground ring-1 ring-border ring-inset',
            className,
          )}
        >
          <HugeiconsIcon icon={presetIcon} className="size-[56%]" strokeWidth={1.9} />
        </span>
      )
    }
  }

  // 3. Emoji icon
  if (icon?.kind === 'emoji' && icon.value.trim()) {
    const ringColor = showColorRing ? color : null
    return (
      <span
        aria-hidden
        data-slot="account-avatar"
        data-icon-kind="emoji"
        style={ringColor ? { borderColor: ringColor } : undefined}
        className={cn(
          'inline-flex size-6 shrink-0 items-center justify-center rounded-full bg-muted/70 text-xs leading-none select-none',
          ringColor ? 'border-[1.5px]' : 'ring-1 ring-border/70 ring-inset',
          className,
        )}
      >
        <span className="leading-none text-[0.85em]">{icon.value}</span>
      </span>
    )
  }

  // 4. Default: bundled provider logo (when enabled) or account initial
  const logo = useProviderIcon ? provider.logo : undefined
  const ringColor = logo ? (showColorRing ? color : null) : color
  return (
    <span
      aria-hidden
      data-slot="account-avatar"
      style={ringColor ? logo ? { borderColor: ringColor } : { backgroundColor: ringColor, color: accountTextColor(ringColor) } : undefined}
      className={cn(
        'inline-flex size-6 shrink-0 items-center justify-center rounded-full text-xs font-medium select-none',
        logo ? ringColor && 'border-[1.5px] p-px'
          : ringColor ? '' : 'bg-muted text-muted-foreground ring-1 ring-border ring-inset',
        className,
      )}
    >
      {logo ? <img src={logo} alt="" aria-hidden className={cn('block size-full object-contain', logoShapeClass(provider))} /> : accountInitial(displayName)}
    </span>
  )
}
