import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { SquareLock02Icon, SquareUnlock02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuGroup, DropdownMenuLabel, DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { cn } from '@/lib/utils'
import type { ComposeOpenPgp } from './use-compose-openpgp'

/**
 * Footer menu with the Encrypt and Sign switches, shown when the sender has a
 * personal key, or while protection is on so it can always be turned off.
 */
export function OpenPgpSendMenu({ openPgp, disabled }: { openPgp: ComposeOpenPgp; disabled?: boolean }) {
  useTranslation('composer')
  if (!openPgp.status?.senderKey && !openPgp.encrypt && !openPgp.sign) return null
  const label = openPgp.encrypt
    ? (openPgp.sign ? t('composer:openpgp.encryptedSigned') : t('composer:openpgp.encrypted'))
    : (openPgp.sign ? t('composer:openpgp.signed') : t('composer:openpgp.off'))
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button type="button" variant="ghost" size="sm" disabled={disabled}
            className={cn('h-8 gap-1.5 px-2.5 text-sm font-normal', openPgp.encrypt || openPgp.sign ? 'text-foreground' : 'text-muted-foreground hover:text-foreground')}
            aria-label={t('composer:openpgp.menu', { state: label })} title={t('composer:openpgp.menu', { state: label })} />
        }
      >
        <HugeiconsIcon icon={openPgp.encrypt ? SquareLock02Icon : SquareUnlock02Icon} className="size-4 shrink-0" aria-hidden="true" />
        <span className="truncate">{label}</span>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" side="top" className="min-w-52">
        <DropdownMenuGroup>
          <DropdownMenuLabel>OpenPGP</DropdownMenuLabel>
          <DropdownMenuCheckboxItem checked={openPgp.encrypt} onCheckedChange={(checked: boolean) => openPgp.setEncrypt(checked)}>
            {t('composer:openpgp.encrypt')}
          </DropdownMenuCheckboxItem>
          <DropdownMenuCheckboxItem checked={openPgp.sign} onCheckedChange={(checked: boolean) => openPgp.setSign(checked)}>
            {t('composer:openpgp.sign')}
          </DropdownMenuCheckboxItem>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <p className="max-w-60 px-2 py-1.5 text-xs text-muted-foreground">{t('composer:openpgp.hint')}</p>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/** Names the recipients encrypted mail cannot reach, above the footer. */
export function OpenPgpMissingKeys({ openPgp }: { openPgp: ComposeOpenPgp }) {
  useTranslation('composer')
  if (!openPgp.encrypt || openPgp.missing.length === 0) return null
  return (
    <div role="alert" data-slot="openpgp-missing-keys"
      className="mx-3 flex shrink-0 flex-wrap items-center gap-x-2 gap-y-0.5 rounded-lg bg-muted/50 py-1.5 pr-1 pl-3 text-xs">
      <span className="min-w-0 flex-1">
        {t('composer:openpgp.missingKeys', { count: openPgp.missing.length, addresses: openPgp.missing.join(', ') })}
      </span>
      <Button type="button" variant="ghost" size="sm" className="hover:bg-muted" onClick={() => openPgp.setEncrypt(false)}>
        {t('composer:openpgp.turnOffEncryption')}
      </Button>
    </div>
  )
}
