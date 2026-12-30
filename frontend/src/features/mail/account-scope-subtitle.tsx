import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon } from '@hugeicons/core-free-icons'
import { useTranslation } from 'react-i18next'
import type { Account } from '@/generated/accounts'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { AccountBar, AccountTag } from '@/features/accounts/account-mark'
import { t } from '@/i18n'

export type HeaderScopeAccount = Pick<Account, 'displayName' | 'color'> & { emailAddress?: string }

export type AccountScopeOption = {
  /** `null` represents all accounts in the active workspace / profile. */
  accountId: string | null
  label: string
  subtitle?: string | null
  color?: string | null
  badge?: string | null
}

export type AccountScopeControl = {
  selectedAccountId: string | null
  options: AccountScopeOption[]
  onSelect: (accountId: string | null) => void
}

/**
 * Second-line account scope subtitle shown beneath a list heading.
 * Degrades to static text when only a single account (or a folder-scoped view) is available;
 * becomes a compact account-scope dropdown when 2+ eligible accounts can be switched in place.
 */
export function AccountScopeSubtitle({
  account,
  accountName,
  scopeControl,
}: {
  account?: HeaderScopeAccount | null
  accountName?: string
  scopeControl?: AccountScopeControl
}) {
  useTranslation(['mail', 'profiles'])

  const accountChoices = scopeControl
    ? scopeControl.options.filter((option) => option.accountId !== null)
    : []
  const allOption = scopeControl?.options.find((option) => option.accountId === null) ?? null
  const interactive = Boolean(scopeControl && accountChoices.length >= 2)

  const content = account ? (
    <AccountTag
      name={account.displayName}
      color={account.color}
      title={account.emailAddress || account.displayName}
      variant="inline"
      showFallbackBar={false}
      className={interactive ? 'min-w-0 text-[11px] leading-tight' : 'max-w-full self-start text-[11px] leading-tight'}
    />
  ) : accountName ? (
    <span
      className={interactive ? 'min-w-0 truncate font-normal' : 'max-w-full min-w-0 self-start truncate text-[11px] leading-tight font-normal text-muted-foreground'}
      title={accountName}
    >
      {accountName}
    </span>
  ) : null

  if (!content) return null
  if (!interactive || !scopeControl) return content

  const currentLabel = account?.displayName ?? accountName ?? allOption?.label ?? t('profiles:allAccounts')

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={(
          <button
            type="button"
            data-slot="account-scope-trigger"
            aria-label={t('mail:switchAccountScope', { current: currentLabel })}
            className="-ml-1 inline-flex max-w-full min-w-0 cursor-pointer items-center gap-0.5 self-start rounded px-1 py-0.5 text-[11px] leading-tight text-muted-foreground transition-colors hover:bg-foreground/6 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none data-popup-open:bg-foreground/6 data-popup-open:text-foreground"
          />
        )}
      >
        {content}
        <HugeiconsIcon icon={ArrowDown01Icon} className="size-3 shrink-0 opacity-70" aria-hidden />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-60 max-w-[calc(100vw-1.5rem)]">
        <DropdownMenuRadioGroup
          value={scopeControl.selectedAccountId ?? ''}
          onValueChange={(value) => scopeControl.onSelect(value || null)}
        >
          {allOption && (
            <DropdownMenuRadioItem closeOnClick indicatorPosition="start" value="">
              <AccountBar color={allOption.color ?? null} className="h-3.5 w-[3px]" />
              <span className="min-w-0 flex-1 truncate">{allOption.label}</span>
              {allOption.badge && (
                <span className="ml-2 shrink-0 text-[11px] text-muted-foreground tabular-nums">{allOption.badge}</span>
              )}
            </DropdownMenuRadioItem>
          )}
          {allOption && accountChoices.length > 0 && <DropdownMenuSeparator />}
          {accountChoices.map((option) => {
            const showSubtitle = Boolean(
              option.subtitle && option.subtitle.trim().toLowerCase() !== option.label.trim().toLowerCase(),
            )
            const fullTitle = showSubtitle ? `${option.label} <${option.subtitle}>` : option.label
            return (
              <DropdownMenuRadioItem
                key={option.accountId!}
                closeOnClick
                indicatorPosition="start"
                value={option.accountId!}
                title={fullTitle}
              >
                <AccountBar color={option.color ?? null} className="h-3.5 w-[2.5px]" />
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate leading-tight">{option.label}</span>
                  {showSubtitle && (
                    <span className="truncate text-[10px] leading-tight text-muted-foreground">{option.subtitle}</span>
                  )}
                </span>
                {option.badge && (
                  <span className="ml-2 shrink-0 text-[11px] text-muted-foreground tabular-nums">{option.badge}</span>
                )}
              </DropdownMenuRadioItem>
            )
          })}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
