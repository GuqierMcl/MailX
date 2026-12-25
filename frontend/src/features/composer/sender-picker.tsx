import { useTranslation } from 'react-i18next'
import { useRef, useState, type RefObject } from 'react'
import { t } from '@/i18n'
import type { Account, SenderIdentity } from '@/generated/accounts'
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger, SelectValue } from '@/components/ui/select'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AccountBar } from '@/features/accounts/account-mark'
import { canSend as canSendFor } from '@/features/accounts/account-status'
import { isValidSenderAddress, resolveSenderIdentity } from '@/lib/sender-identities'

/** The sending address a draft uses: `senderAddress` `null` is the account's primary address. */
export type SenderChoice = { accountId: string; senderAddress: string | null }

/** One address in the list, with what recipients will see. */
type Option = { key: string; account: Account; address: string; name: string | null; primary?: boolean; wildcard?: SenderIdentity }

/** `accountId` and address joined by a character neither can contain. */
const keyOf = (accountId: string, address: string) => `${accountId}\n${address.toLowerCase()}`

/** What recipients see as the sender: `名称 <地址>`, or the address alone. */
function senderLine(option: Option) {
  if (option.wildcard) return t('composer:field.wildcardOption', { domain: option.address.slice(2) })
  return option.name ? `${option.name} <${option.address}>` : option.address
}

/**
 * Every account's addresses in account order, the primary first (identities.md section 7). Hidden aliases are left
 * out unless they are the current choice. Without the identity list yet, each account offers its primary address.
 * Receive-only accounts (a POP3 account without SMTP) are left out: they can never send.
 */
function senderOptions(accounts: Account[], identities: SenderIdentity[] | undefined, current: SenderIdentity | undefined, senderAddress: string | null): Option[] {
  return accounts.filter(canSendFor).flatMap((account) => {
    const own = (identities ?? []).filter((identity) => identity.accountId === account.id && !identity.isPrimary)
    const primary: Option = { key: keyOf(account.id, account.emailAddress), account, address: account.emailAddress, name: account.senderName, primary: true }
    const aliases = own
      .filter((identity) => !identity.hidden || identity === current)
      .flatMap((identity): Option[] => {
        const name = identity.senderName ?? account.senderName
        const option = { key: keyOf(account.id, identity.address), account, address: identity.address, name, wildcard: identity.isWildcard ? identity : undefined }
        if (identity.isWildcard && identity === current && senderAddress) {
          return [{ key: keyOf(account.id, senderAddress), account, address: senderAddress, name }, option]
        }
        return [option]
      })
    return [primary, ...aliases]
  })
}

function Avatar({ account }: { account: Account }) {
  return <AccountAvatar accountId={account.id} displayName={account.displayName} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} icon={account.icon} showColorRing={false} className="size-5 text-[10px]" />
}

/** Vertical color bar, avatar, account name, then the sending address in small muted text; the address gives way first. */
function AccountLine({ account, address }: { account: Account; address: string }) {
  return (
    <span className="flex min-w-0 flex-1 items-center gap-2">
      <AccountBar color={account.color} className="h-3.5 w-[2px]" />
      <Avatar account={account} />
      {/* The name never shrinks while the address can: the address truncates and then disappears first.
          The cap (row minus the avatar) lets the name itself truncate once it is all that is left. */}
      <span className="max-w-[calc(100%-1.75rem)] shrink-0 truncate text-sm">{account.displayName}</span>
      <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">{address}</span>
    </span>
  )
}

type SenderPickerProps = {
  accounts: Account[]
  identities: SenderIdentity[] | undefined
  value: SenderChoice
  current: SenderIdentity | undefined
  wildcard: SenderIdentity | undefined
  onWildcardChange: (identity: SenderIdentity | null) => void
  disabled?: boolean
  labelId: string
  onChange: (next: SenderChoice) => void
  onFocus?: () => void
}

/**
 * The From row's control (sending.md section 17.1, identities.md section 7). Accounts are named by their account
 * name; the list shows each address as recipients will see it. With a single address there is nothing to choose,
 * so it is plain text in the same layout.
 */
export function SenderPicker({ accounts, identities, value, current, wildcard, onWildcardChange, disabled, labelId, onChange, onFocus }: SenderPickerProps) {
  useTranslation('composer')
  const input = useRef<HTMLInputElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const options = senderOptions(accounts, identities, current, value.senderAddress)
  const account = accounts.find((row) => row.id === (wildcard?.accountId ?? value.accountId)) ?? null
  const address = wildcard?.address ?? value.senderAddress ?? account?.emailAddress ?? ''
  const selectedKey = keyOf(account?.id ?? '', address)
  const selected = options.find((option) => option.key === selectedKey)

  // Wait for the list before calling an alias missing: until then only primaries are known.
  const stale = identities !== undefined && value.senderAddress !== null && !selected
  if (account && selected && options.length === 1) {
    return (
      <div role="group" aria-label={t('composer:field.fromAccount', { name: account.displayName })} title={senderLine(selected)}
        data-slot="composer-sender" className="flex h-6 min-w-0 items-center px-2">
        <AccountLine account={account} address={selected.address} />
      </div>
    )
  }

  const groups = accounts
    .map((row) => ({ account: row, options: options.filter((option) => option.account.id === row.id) }))
    .filter((group) => group.options.length > 0)
  return (
    <Select
      value={selected?.key ?? null}
      items={Object.fromEntries(options.map((option) => [option.key, `${option.account.displayName} ${option.address}`]))}
      disabled={disabled || options.length === 0}
      onValueChange={(next: string | null) => {
        const option = options.find((row) => row.key === next)
        if (!option) return
        if (option.wildcard) {
          onWildcardChange(option.wildcard)
        } else {
          onWildcardChange(null)
          onChange({ accountId: option.account.id, senderAddress: option.primary ? null : option.address })
        }
      }}
    >
      <SelectTrigger
        ref={trigger}
        size="sm"
        aria-labelledby={labelId}
        onFocus={onFocus}
        className="min-w-0 max-w-full border-transparent bg-transparent px-2 shadow-none hover:bg-muted/50 dark:bg-transparent dark:hover:bg-muted/50"
      >
        <SelectValue className="min-w-0">{() => (account && (selected || !stale)
          ? <AccountLine account={account} address={wildcard && selected ? senderLine(selected) : address} />
          // The address is no longer one of the account's (the alias was removed): ask for a new sender.
          : <span className={account ? 'text-destructive' : undefined}>{t('composer:field.chooseSender')}</span>)}</SelectValue>
      </SelectTrigger>
      <SelectContent finalFocus={() => input.current ?? trigger.current ?? true} alignItemWithTrigger={false} align="start" className="w-auto min-w-(--anchor-width) max-w-[min(24rem,var(--available-width))]">
        {groups.map((group) => group.options.length === 1
          ? (
            <SelectItem key={group.options[0].key} value={group.options[0].key} className="py-1.5 pr-8">
              <span className="flex min-w-0 flex-col gap-0.5">
                <span className="flex min-w-0 items-center gap-2">
                  <AccountBar color={group.account.color} className="h-3.5 w-[2px]" />
                  <Avatar account={group.account} />
                  <span className="truncate text-sm">{group.account.displayName}</span>
                </span>
                <span className="truncate pl-7 text-xs text-muted-foreground">{senderLine(group.options[0])}</span>
              </span>
            </SelectItem>
          )
          : (
            // An account with aliases: its name heads the group and each address is a row of its own.
            <SelectGroup key={group.account.id}>
              <SelectLabel className="flex min-w-0 items-center gap-2 text-sm text-foreground">
                <AccountBar color={group.account.color} className="h-3.5 w-[2.5px]" />
                <Avatar account={group.account} />
                <span className="truncate">{group.account.displayName}</span>
              </SelectLabel>
              {group.options.map((option) => (
                <SelectItem key={option.key} value={option.key} className="py-1.5 pr-8 pl-9">
                  <span className="truncate text-xs">{senderLine(option)}</span>
                </SelectItem>
              ))}
            </SelectGroup>
          ))}
      </SelectContent>
      {wildcard && (
        <WildcardAddress key={keyOf(wildcard.id!, wildcard.address)} domain={wildcard.address.slice(2)} input={input} disabled={disabled}
          initialLocal={current?.id === wildcard.id ? value.senderAddress?.split('@')[0] ?? '' : ''}
          onCancel={() => { onWildcardChange(null); trigger.current?.focus() }}
          onCommit={(address, focusTrigger) => {
            const owner = resolveSenderIdentity(identities ?? [], wildcard.accountId, address)
            if (!owner) return
            onWildcardChange(null)
            onChange({ accountId: wildcard.accountId, senderAddress: owner.isPrimary ? null : owner.isWildcard ? address : owner.address })
            if (focusTrigger) trigger.current?.focus()
          }} />
      )}
    </Select>
  )
}

function WildcardAddress({ domain, input, initialLocal, disabled, onCommit, onCancel }: {
  domain: string
  input: RefObject<HTMLInputElement | null>
  initialLocal: string
  disabled?: boolean
  onCommit: (address: string, focusTrigger: boolean) => void
  onCancel: () => void
}) {
  const [local, setLocal] = useState(initialLocal)
  const [checked, setChecked] = useState(false)
  const finished = useRef(false)
  const address = `${local}@${domain}`
  const valid = isValidSenderAddress(address)
  const commit = (focusTrigger: boolean) => {
    if (disabled || finished.current) return
    if (valid) {
      finished.current = true
      onCommit(address, focusTrigger)
    } else setChecked(true)
  }
  return (
    <div className="w-full min-w-0 px-2">
      <div className="flex min-w-0 items-center gap-1 text-xs">
        <input ref={input} value={local} disabled={disabled} autoCapitalize="none" autoComplete="off" spellCheck={false}
          aria-label={t('composer:field.wildcardLocal')} placeholder={t('composer:field.wildcardLocal')}
          aria-invalid={checked && !valid} aria-describedby={checked && !valid ? 'composer-sender-error' : undefined}
          onChange={(event) => setLocal(event.target.value)} onBlur={() => commit(false)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return
            if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); finished.current = true; onCancel() }
            if (event.key === 'Enter') { event.preventDefault(); event.stopPropagation(); commit(true) }
          }}
          className="h-7 w-32 min-w-12 rounded border border-input bg-transparent px-1.5 outline-none focus-visible:ring-2 focus-visible:ring-ring/30 aria-invalid:border-destructive" />
        <span className="truncate text-muted-foreground" title={domain}>@{domain}</span>
      </div>
      {checked && !valid && <p role="alert" id="composer-sender-error" className="text-xs text-destructive">{t('composer:validation.wildcardLocal')}</p>}
    </div>
  )
}
