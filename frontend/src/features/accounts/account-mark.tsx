import { cn } from '@/lib/utils'
import { accountColorStyle } from './account-color'

type AccountBarProps = {
  color: string | null
  /** Render a neutral muted bar when the account has no identification color. */
  fallback?: boolean
  className?: string
  'data-slot'?: string
  title?: string
}

/**
 * Vertical rounded bar indicating account ownership (never a solid dot, which
 * is reserved exclusively for unread/sync status).
 */
export function AccountBar({ color, fallback = false, className, 'data-slot': dataSlot, title }: AccountBarProps) {
  if (!color && !fallback) return null
  return (
    <span
      aria-hidden
      data-slot={dataSlot ?? 'account-bar'}
      title={title}
      style={accountColorStyle(color)}
      className={cn(
        'inline-block shrink-0 rounded-full',
        color ? 'account-bar' : 'bg-muted-foreground/35',
        className,
      )}
    />
  )
}

type AccountTagProps = {
  name: string
  color: string | null
  detail?: string | null
  count?: number
  title?: string
  variant?: 'inline' | 'pill'
  /** Render a neutral vertical bar in the inline variant when the account has no custom color. */
  showFallbackBar?: boolean
  className?: string
}

/**
 * Compact account ownership label: either an inline vertical bar + tinted name
 * or a softly tinted pill with an inner vertical bar.
 */
export function AccountTag({ name, color, detail, count, title, variant = 'inline', showFallbackBar = true, className }: AccountTagProps) {
  if (variant === 'pill') {
    return (
      <span
        data-slot="account-tag"
        title={title}
        style={accountColorStyle(color)}
        className={cn(
          'inline-flex min-w-0 max-w-full items-center gap-1.5 rounded-md px-1.5 py-0.5 text-xs font-normal',
          color ? 'account-tag-pill' : 'bg-muted/70 text-muted-foreground',
          className,
        )}
      >
        <AccountBar color={color} className="h-2.5 w-[2px]" />
        <span className="truncate">{name}</span>
        {detail && <span className="truncate opacity-75">· {detail}</span>}
        {count !== undefined && <span className="shrink-0 tabular-nums opacity-80">{count}</span>}
      </span>
    )
  }

  return (
    <span
      data-slot="account-tag"
      title={title}
      style={accountColorStyle(color)}
      className={cn('inline-flex min-w-0 items-center gap-1.5 text-xs', className)}
    >
      <AccountBar color={color} fallback={showFallbackBar} className="h-3 w-[2px]" />
      <span className={cn('truncate', color ? 'account-tag-text' : 'text-muted-foreground')}>{name}</span>
      {detail && <span className="truncate text-muted-foreground">· {detail}</span>}
      {count !== undefined && <span className="shrink-0 tabular-nums text-muted-foreground">{count}</span>}
    </span>
  )
}
