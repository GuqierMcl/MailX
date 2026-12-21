import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import { MailsIcon } from '@hugeicons/core-free-icons'
import type { Account } from '@/generated/accounts'
import { AccountTag } from '@/features/accounts/account-mark'
import { t } from '@/i18n'

/**
 * What the detail/reader pane shows while items are being picked: how many,
 * optional per-account counts, and optional calm actions.
 */
export function SelectionSummary({
  items,
  accounts = [],
  icon = MailsIcon,
  label,
  actions,
}: {
  items: ReadonlyArray<{ accountId?: string | null }>
  accounts?: readonly Account[]
  icon?: IconSvgElement
  label?: string
  actions?: ReactNode
}) {
  useTranslation()
  const perAccount = accounts
    .map((account) => ({ account, count: items.filter((item) => item.accountId === account.id).length }))
    .filter((row) => row.count > 0)
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
      <HugeiconsIcon icon={icon} className="size-10 text-muted-foreground" aria-hidden />
      <p className="text-base font-medium">{label ?? t('mail:selectionSummary', { count: items.length })}</p>
      {perAccount.length > 0 && (
        <div className="flex max-w-md flex-wrap items-center justify-center gap-2">
          {perAccount.map(({ account, count }) => (
            <AccountTag
              key={account.id}
              variant="pill"
              name={account.displayName}
              color={account.color}
              count={count}
              title={account.emailAddress}
            />
          ))}
        </div>
      )}
      {actions && (
        <div className="mt-1 flex flex-wrap items-center justify-center gap-2">
          {actions}
        </div>
      )}
    </div>
  )
}
