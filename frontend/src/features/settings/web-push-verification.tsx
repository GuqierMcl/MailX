import { useQuery } from '@tanstack/react-query'
import { useRef, useState } from 'react'
import { ArrowDown01Icon, ArrowRight01Icon, MoreHorizontalIcon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Delayed } from '@/components/ui/delayed'
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuRadioGroup, DropdownMenuRadioItem,
  DropdownMenuSeparator, DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { sortAccountsForDisplay } from '@/features/accounts/account-order'
import { ProviderIcon } from '@/features/accounts/provider-badge'
import { GENERIC_PROVIDER, PROVIDERS, type MailProvider } from '@/features/accounts/providers'
import { loadMailTree } from '@/features/mail/mail-tree'
import { verificationModes, type PushBinding, type PushSource, type VerificationMode } from '@/features/web-auth/web-push-api'
import type { Account } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { SettingsRow, SettingsSegmentedControl } from './settings-layout'
import { useSettings } from './settings-queries'

export type VerificationChange = { scope: string; sources: PushSource[]; mode: VerificationMode; revoke?: boolean }
type Controls = {
  disabled: boolean
  preview: boolean
  remote: boolean
  onChange: (change: VerificationChange, trigger: HTMLElement | null) => void
}

type Mailbox = { account: Account; source: PushSource }

function groupMailboxes(accounts: Account[], sources: PushSource[]) {
  const groups = new Map<MailProvider, Mailbox[]>()
  for (const account of accounts) {
    if (account.authentication.kind === 'local') continue
    const source = sources.find(item => item.accountId === account.id && item.mailboxSourceId === account.mailboxSourceId)
    if (!source) continue
    // A custom address can use any service. Never infer a provider from its domain.
    const provider = PROVIDERS.find(item => item.id === account.providerId) ?? GENERIC_PROVIDER
    const group = groups.get(provider) ?? []
    group.push({ account, source })
    groups.set(provider, group)
  }
  return groups
}

function sharedMode(sources: PushSource[]) {
  const first = sources[0]?.verificationMode ?? 'off'
  return sources.every(source => source.verificationMode === first) ? first : 'mixed'
}

type Scope = Controls & { scope: string; sources: PushSource[] }

function hasGrant(source: PushSource) {
  return source.verificationGrant && source.verificationGrant !== 'off'
}

function AllModes({ scope, sources, disabled, preview, onChange }: Scope) {
  const { t } = useTranslation('settings')
  const mode = sharedMode(sources)
  const group = useRef<HTMLDivElement>(null)
  return <div role="group" aria-label={scope} className="flex flex-col gap-1.5">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <div className="flex items-center gap-2 font-medium">
        {scope}
        {mode === 'mixed' && <span className="text-muted-foreground">{t('webPush.modes.mixed')}</span>}
      </div>
      <div ref={group} className="flex max-w-full items-center gap-1">
        <SettingsSegmentedControl ariaLabel={scope} disabled={disabled} value={mode === 'mixed' ? null : mode}
          options={verificationModes.map(value => ({ value, label: t(`webPush.modes.${value}`), disabled: !preview && value !== 'off' }))}
          onChange={value => {
            const radios = group.current?.querySelectorAll<HTMLElement>('[role="radio"]')
            onChange({ scope, sources, mode: value }, radios?.[verificationModes.indexOf(value)] ?? null)
          }} />
        {sources.some(hasGrant) && <DropdownMenu>
          <DropdownMenuTrigger disabled={disabled} aria-label={t('webPush.more', { scope })}
            render={<Button variant="ghost" size="icon" />}><HugeiconsIcon icon={MoreHorizontalIcon} /></DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-auto">
            <DropdownMenuItem variant="destructive" disabled={disabled} onClick={() => onChange({ scope, sources, mode: 'off', revoke: true }, null)}>
              {t('webPush.revokeGrant')}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>}
      </div>
    </div>
    {mode === 'mixed' && <p className="text-muted-foreground">{t('webPush.mixedHelp')}</p>}
  </div>
}

function ModeMenu({ scope, sources, disabled, preview, remote, onChange }: Scope) {
  const { t } = useTranslation('settings')
  const trigger = useRef<HTMLButtonElement>(null)
  const mode = sharedMode(sources)
  const label = t(`webPush.modes.${mode}`)
  function change(mode: VerificationMode, revoke?: boolean) {
    onChange({ scope, sources, mode, revoke }, trigger.current)
  }
  return <DropdownMenu>
    <DropdownMenuTrigger ref={trigger} disabled={disabled} aria-label={t('webPush.modeFor', { scope, mode: label })}
      render={<Button variant="ghost" className="justify-end gap-1.5" />}>
      {label}<HugeiconsIcon icon={ArrowDown01Icon} aria-hidden className="size-3.5 text-muted-foreground" />
    </DropdownMenuTrigger>
    <DropdownMenuContent align="end" className="w-auto min-w-36">
      {remote ? <>
        {/* A remote Off mode can still have a retained grant. Never offer a remote increase. */}
        <DropdownMenuItem disabled={disabled} onClick={() => change('hint')}>{t('webPush.hideCodes')}</DropdownMenuItem>
        <DropdownMenuItem disabled={disabled} variant="destructive" onClick={() => change('off')}>{t('webPush.stopRecognition')}</DropdownMenuItem>
      </> : <>
        <DropdownMenuRadioGroup value={mode} onValueChange={(value: VerificationMode) => { if (value !== mode) change(value) }}>
          {verificationModes.map(value => <DropdownMenuRadioItem key={value} value={value} closeOnClick
            disabled={disabled || (!preview && value !== 'off')}>{t(`webPush.modes.${value}`)}</DropdownMenuRadioItem>)}
        </DropdownMenuRadioGroup>
        {sources.some(hasGrant) && <>
          <DropdownMenuSeparator />
          <DropdownMenuItem variant="destructive" disabled={disabled} onClick={() => change('off', true)}>
            {t('webPush.revokeGrant')}
          </DropdownMenuItem>
        </>}
      </>}
    </DropdownMenuContent>
  </DropdownMenu>
}

export function WebPushVerification({ client, sources, ...controls }: Controls & {
  client: MailxClient; sources: PushSource[]
}) {
  const { t } = useTranslation(['settings', 'common'])
  const tree = useQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client), staleTime: 0, refetchOnWindowFocus: true })
  const settings = useSettings(client)
  if (tree.isError || settings.isError) return <ErrorNotice message={t('externalNotifications.accountsFailed')}
    actionLabel={t('retry')} actionDisabled={tree.isFetching || settings.isFetching} onAction={() => {
      if (tree.isError) void tree.refetch()
      if (settings.isError) void settings.refetch()
    }} />
  if (!tree.data || !settings.data) return <Delayed><p role="status">{t('common:loading')}</p></Delayed>
  const { layout, notifications } = settings.data.settings
  const accounts = sortAccountsForDisplay(tree.data.accounts, layout.accountOrder)
  const groups = groupMailboxes(accounts, sources)
  const current = Array.from(groups.values()).flatMap(group => group.map(item => item.source))
  const all = t('webPush.allMailboxes', { total: current.length })
  return <div className="flex w-full min-w-0 flex-col gap-1 text-xs leading-relaxed">
    {!notifications.enabled && <p className="text-muted-foreground">{t('externalNotifications.off')}</p>}
    {current.length !== sources.length && <ErrorNotice message={t('externalNotifications.sourceChanged')} />}
    {current.length > 0 && <>
      {controls.remote ? <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-medium">{all}</span>
        <ModeMenu {...controls} scope={all} sources={current} />
      </div> : <AllModes {...controls} scope={all} sources={current} />}
      <div className="mt-1 border-t border-(--settings-divider) pt-1">
        {Array.from(groups, ([provider, mailboxes]) => {
          const name = provider === GENERIC_PROVIDER ? t('webPush.otherProvider') : provider.name
          const scope = t('webPush.provider', { name, total: mailboxes.length })
          return <Collapsible key={provider.id ?? 'other'} className="py-0.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <CollapsibleTrigger className="group/provider inline-flex min-w-0 flex-1 items-center gap-1 rounded-sm py-1.5 text-start wrap-anywhere font-medium focus-visible:ring-2 focus-visible:ring-ring/50">
                <HugeiconsIcon icon={ArrowRight01Icon} aria-hidden className="size-3 shrink-0 transition-transform group-data-[panel-open]/provider:rotate-90" />
                <ProviderIcon provider={provider} className="size-5 shrink-0" /><span>{scope}</span>
              </CollapsibleTrigger>
              <ModeMenu {...controls} scope={scope} sources={mailboxes.map(item => item.source)} />
            </div>
            <CollapsibleContent className="@container/mailboxes ms-2 my-1 flex flex-col gap-2 border-s ps-3">
              {mailboxes.map(({ account, source }) => <div key={account.id} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-2">
                <span className="wrap-anywhere select-text">{account.displayName}</span>
                <span className="col-span-2 row-start-2 text-muted-foreground wrap-anywhere select-text @[20rem]/mailboxes:col-span-1">
                  {account.emailAddress}
                  {'pop3' in account && !account.pop3.initialSyncCompletedAt && <span className="block">{t('externalNotifications.pop3')}</span>}
                  {notifications.mutedAccounts.includes(account.id) && <span className="block">{t('externalNotifications.muted')}</span>}
                </span>
                <div className="col-start-2 row-start-1 justify-self-end @[20rem]/mailboxes:row-end-3">
                  <ModeMenu {...controls} scope={account.emailAddress} sources={[source]} />
                </div>
              </div>)}
            </CollapsibleContent>
          </Collapsible>
        })}
      </div>
    </>}
  </div>
}

type DeviceProps = {
  client: MailxClient
  devices: PushBinding[]
  date: (time: number) => string
  disabled: boolean
  available: boolean
  onRevoke: (device: PushBinding) => void
  onChange: (device: PushBinding, change: VerificationChange) => void
}

function deviceName(device: PushBinding, devices: PushBinding[]) {
  const label = device.deviceLabel || device.origin
  const duplicates = devices.filter(other => other.id !== device.id && (other.deviceLabel || other.origin) === label)
  if (!duplicates.length) return label
  const shortId = device.id.slice(0, 8)
  const id = duplicates.some(other => other.id.startsWith(shortId)) ? device.id : shortId
  return `${label} · ${id}`
}

export function WebPushDevices({ client, devices, date, disabled, available, onRevoke, onChange }: DeviceProps) {
  const { t } = useTranslation('settings')
  const [expanded, setExpanded] = useState<string | null>(null)
  return <SettingsRow stack label={t('webPush.otherDevices', { total: devices.length })}>
    <div className="flex w-full min-w-0 flex-col gap-1 text-xs leading-relaxed">
      {devices.map(device => {
        const name = deviceName(device, devices)
        const mode = t(`webPush.modes.${sharedMode(device.sources)}`)
        const count = t('webPush.mailboxCount', { count: device.sources.length })
        return <Collapsible key={device.id} open={expanded === device.id}
          onOpenChange={open => setExpanded(open ? device.id : null)}>
          <CollapsibleTrigger aria-label={`${name} ${count} ${mode}`}
            className="group/device flex w-full items-center gap-2 rounded-md py-2 text-start hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring/50">
            <HugeiconsIcon icon={ArrowRight01Icon} aria-hidden className="size-3 shrink-0 transition-transform group-data-[panel-open]/device:rotate-90" />
            <span className="min-w-0 flex-1 font-medium wrap-anywhere">{name}</span>
            <span className="text-muted-foreground">{count}</span>
            <span className="min-w-16 text-end font-medium">{mode}</span>
          </CollapsibleTrigger>
          <CollapsibleContent>
            <div role="group" aria-label={name} className="ms-2 flex flex-col gap-2 border-s ps-3 pb-3">
              <div className="flex items-center justify-between gap-2 text-muted-foreground">
                <span className="min-w-0 wrap-anywhere"><span className="select-all">{device.id.slice(0, 8)}</span> · {date(device.expiresAt)}</span>
                <DropdownMenu>
                  <DropdownMenuTrigger disabled={disabled} aria-label={t('webPush.more', { scope: name })}
                    render={<Button variant="ghost" size="icon" />}><HugeiconsIcon icon={MoreHorizontalIcon} /></DropdownMenuTrigger>
                  <DropdownMenuContent align="end" className="w-auto">
                    <DropdownMenuItem variant="destructive" disabled={disabled} onClick={() => onRevoke(device)}>
                      {t('webPush.revoke')}
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
              <p className="text-muted-foreground">{t('webPush.remoteHelp')}</p>
              <WebPushVerification client={client} sources={device.sources} disabled={disabled || !available}
                preview={false} remote onChange={change => onChange(device, change)} />
            </div>
          </CollapsibleContent>
        </Collapsible>
      })}
    </div>
  </SettingsRow>
}
