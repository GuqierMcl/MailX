import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Certificate01Icon, SquareLock02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { cn } from '@/lib/utils'
import type { ComposeSmime } from './use-compose-smime'

export function SmimeSendMenu({ smime, disabled }: { smime: ComposeSmime; disabled?: boolean }) {
  useTranslation('composer')
  const label = smime.mode === 'signAndEncrypt' ? t('composer:smime.signAndEncrypt')
    : smime.mode === 'encrypt' ? t('composer:smime.encrypt')
      : smime.mode === 'sign' ? t('composer:smime.sign') : t('composer:smime.off')
  const menuLabel = t('composer:smime.menu', { state: label })
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={<Button type="button" variant="ghost" size="sm" disabled={disabled}
        className={cn('h-8 max-w-44 gap-1.5 px-2.5 text-sm font-normal', smime.mode === 'off' ? 'text-muted-foreground hover:text-foreground' : 'text-foreground')}
        aria-label={menuLabel} title={menuLabel} />}>
        <HugeiconsIcon icon={smime.mode === 'encrypt' || smime.mode === 'signAndEncrypt' ? SquareLock02Icon : Certificate01Icon} className="size-4 shrink-0" aria-hidden />
        <span className="truncate">S/MIME · {label}</span>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" side="top" className="w-64">
        <DropdownMenuGroup>
          <DropdownMenuLabel>S/MIME</DropdownMenuLabel>
        </DropdownMenuGroup>
        {(['off', 'sign', 'encrypt', 'signAndEncrypt'] as const).map((mode) => (
          <DropdownMenuItem key={mode} onClick={() => smime.setMode(mode)}>{t(`composer:smime.${mode}`)}</DropdownMenuItem>
        ))}
        <DropdownMenuSeparator />
        <div className="grid grid-cols-2 items-center gap-2 p-2 text-xs">
          <span>{t('composer:smime.digest')}</span>
          <Select value={smime.digest} onValueChange={(value: string | null) => value && smime.setDigest(value as ComposeSmime['digest'])}>
            <SelectTrigger className="h-7"><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem value="sha256">SHA-256</SelectItem>
              <SelectItem value="sha384">SHA-384</SelectItem>
              <SelectItem value="sha512">SHA-512</SelectItem>
            </SelectContent>
          </Select>
          <span>{t('composer:smime.cipher')}</span>
          <Select value={smime.cipher} onValueChange={(value: string | null) => value && smime.setCipher(value as ComposeSmime['cipher'])}>
            <SelectTrigger className="h-7"><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem value="aes128Cbc">AES-128-CBC</SelectItem>
              <SelectItem value="aes256Cbc">AES-256-CBC</SelectItem>
            </SelectContent>
          </Select>
        </div>
        <p className="px-3 pb-2 text-xs text-muted-foreground">{t('composer:smime.hint')}</p>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

export function SmimeMissingCertificates({ smime }: { smime: ComposeSmime }) {
  useTranslation('composer')
  if (smime.mode === 'off' || smime.mode === 'sign' || smime.missing.length === 0) return null
  return <div role="alert" className="mx-3 rounded-lg bg-muted/50 px-3 py-2 text-xs">{t('composer:smime.missing', { addresses: smime.missing.join(', ') })}</div>
}
