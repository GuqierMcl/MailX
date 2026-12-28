import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { sortAccountsForDisplay } from '@/features/accounts/account-order'
import { loadMailTree } from '@/features/mail/mail-tree'
import type { AiState, AssistantMode, AssistantSendMode, AssistantSettings } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { assistantKeys, mailKeys, settingsKeys } from '@/lib/query-client'
import { SettingsGroup, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateAssistant } from './settings-queries'

/** What the core accepts for `assistant.instructions`. */
export const INSTRUCTIONS_MAX = 2000
/** The counter shows once the text is within this many characters of the limit. */
const COUNTER_FROM = INSTRUCTIONS_MAX - 200

type Update = ReturnType<typeof useUpdateAssistant>

const hostOf = (baseUrl: string) => {
  try { return new URL(baseUrl).host } catch { return baseUrl }
}

/**
 * Settings → Integrations → AI → Assistant (ai-runtime §7). Everything except the consent goes
 * through the normal settings write; the consent has its own commands and is only revoked here.
 * `chat` shows the rows only the chat uses (what the assistant may do, custom instructions); the
 * app turns it on now that the chat exists, so no setting appears that changes nothing.
 */
export function AssistantGroup({ client, ai, chat = false }: { client: MailxClient; ai: AiState; chat?: boolean }) {
  useTranslation()
  const settings = useSettings(client)
  const update = useUpdateAssistant(client)
  const assistant = settings.data?.settings.assistant
  if (!assistant) return null
  const off = !assistant.enabled
  return <>
    <SettingsGroup title={t('settings:assistant')}>
      <SettingsRow label={t('settings:assistantEnabled')} description={t('settings:assistantEnabledDescription')} htmlFor="assistant.enabled" anchor="ai.enabled">
        <Switch id="assistant.enabled" checked={assistant.enabled} onCheckedChange={(enabled) => update.mutate({ enabled })} />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['enabled']} />
      <ConsentRow client={client} ai={ai} assistant={assistant} off={off} />
      <AccountsRow client={client} assistant={assistant} off={off} update={update} />
      <SettingsSaveError update={update} fields={['excludedAccounts']} />
    </SettingsGroup>
    <SettingsGroup title={t('settings:assistantSummaryGroup')}>
      <SummaryRows client={client} assistant={assistant} off={off} update={update} />
      <SettingsSaveError update={update} fields={['summary']} />
    </SettingsGroup>
    {/* Only the chat uses these. */}
    {chat && (
      <SettingsGroup title={t('settings:assistantChatAndPermissions')}>
        <ModeRow id="assistant.organize" anchor="ai.organize" label={t('settings:assistantOrganize')} description={t('settings:assistantOrganizeDescription')}
          value={assistant.organize} off={off} onChange={(organize) => update.mutate({ organize })} />
        <ModeRow id="assistant.aiDrafts" anchor="ai.aiDrafts" label={t('settings:assistantAiDrafts')} description={t('settings:assistantAiDraftsDescription')}
          value={assistant.aiDrafts} off={off} onChange={(aiDrafts) => update.mutate({ aiDrafts })} />
        <SettingsSaveError update={update} fields={['organize', 'aiDrafts']} />
        <SendRow assistant={assistant} off={off} update={update} />
        <SettingsSaveError update={update} fields={['send']} />
        <InstructionsRow key={assistant.instructions} assistant={assistant} off={off} update={update} />
        <SettingsSaveError update={update} fields={['instructions']} />
        <HistoryRow client={client} assistant={assistant} off={off} update={update} />
        <SettingsSaveError update={update} fields={['saveHistory', 'readHtml']} />
      </SettingsGroup>
    )}
  </>
}

/** Consent is asked where it is first needed; here it can only be taken back. */
function ConsentRow({ client, ai, assistant, off }: { client: MailxClient; ai: AiState; assistant: AssistantSettings; off: boolean }) {
  useTranslation()
  const queryClient = useQueryClient()
  const [failure, setFailure] = useState<string | null>(null)
  const { consented, summaryConsented } = assistant
  const describe = (entry: NonNullable<AssistantSettings['consented']>) =>
    ai.connections.find((connection) => connection.id === entry.connectionId)?.name ?? hostOf(entry.baseUrl)
  const services = [consented, summaryConsented]
    .filter((entry): entry is NonNullable<AssistantSettings['consented']> => Boolean(entry))
    .map(describe)
    .filter((name, index, arr) => arr.indexOf(name) === index)
  const service = services.length > 0 ? services.join(' · ') : null
  const hasAny = consented !== null || Boolean(summaryConsented)
  const revoke = () => {
    setFailure(null)
    client.assistantRevokeConsent().then(
      () => queryClient.invalidateQueries({ queryKey: settingsKeys.all }),
      (error: unknown) => setFailure(errorText(error)),
    )
  }
  return <SettingsRow label={t('settings:assistantConsent')}>
    <div className="flex min-w-0 max-w-full flex-col items-end gap-1">
      <div className="flex min-w-0 max-w-full items-center gap-3">
        <span
          title={service ?? undefined}
          className={service ? 'min-w-0 max-w-52 truncate text-sm text-muted-foreground select-text' : 'text-sm text-muted-foreground'}
        >{service ? t('settings:assistantConsentGiven', { service }) : t('settings:assistantConsentNone')}</span>
        {hasAny && <Button variant="outline" size="sm" className="shrink-0" disabled={off} onClick={revoke}>{t('settings:assistantConsentRevoke')}</Button>}
      </div>
      {failure && <span role="alert" className="max-w-72 text-right text-xs text-destructive">{failure}</span>}
    </div>
  </SettingsRow>
}

/** Unticking a mailbox hides it from the assistant; a ticked one is simply not in the list. */
function AccountsRow({ client, assistant, off, update }: { client: MailxClient; assistant: AssistantSettings; off: boolean; update: Update }) {
  useTranslation()
  const settings = useSettings(client)
  const accounts = useQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client), select: (tree) => tree.accounts })
  const list = sortAccountsForDisplay(accounts.data ?? [], settings.data?.settings.layout.accountOrder ?? [])
  if (list.length === 0) return null
  const excluded = new Set(assistant.excludedAccounts)
  const toggle = (id: string, allowed: boolean) => {
    const next = new Set(excluded)
    if (allowed) next.delete(id)
    else next.add(id)
    update.mutate({ excludedAccounts: [...next].sort() })
  }
  return <SettingsRow label={t('settings:assistantAccounts')} description={t('settings:assistantAccountsDescription')} stack anchor="ai.accounts">
    <div role="group" aria-label={t('settings:assistantAccounts')} className="flex w-full min-w-0 flex-col items-start gap-2">
      {list.map((account) => {
        const label = account.authentication.kind === 'local' ? t('mail:localFolders') : account.displayName
        return (
          <label key={account.id} className="flex max-w-full min-w-0 items-center gap-2 text-sm">
            <Checkbox checked={!excluded.has(account.id)} disabled={off} aria-label={label}
              onCheckedChange={(allowed) => toggle(account.id, allowed)} />
            <AccountAvatar accountId={account.id} displayName={label} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} icon={account.icon} className="size-5 shrink-0 text-[10px]" />
            <span className="truncate">{label}</span>
          </label>
        )
      })}
    </div>
  </SettingsRow>
}

/**
 * Email summaries in the reader: the automatic switch, the senders always summarized (added from the
 * summary panel, removed here) and the summaries kept on this device.
 */
function SummaryRows({ client, assistant, off, update }: { client: MailxClient; assistant: AssistantSettings; off: boolean; update: Update }) {
  useTranslation()
  const { summary } = assistant
  const [cleared, setCleared] = useState<number | null>(null)
  const [clearing, setClearing] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  useEffect(() => {
    if (cleared === null) return
    const timer = setTimeout(() => setCleared(null), 2000)
    return () => clearTimeout(timer)
  }, [cleared])
  const clear = () => {
    setFailure(null)
    setClearing(true)
    client.assistantClearEmailSummaries().then(
      (count) => { setClearing(false); setCleared(count) },
      (error: unknown) => { setClearing(false); setFailure(errorText(error)) },
    )
  }
  const remove = (address: string) => update.mutate({ summary: { ...summary, senders: summary.senders.filter((item) => item !== address) } })
  return <>
    <SettingsRow label={t('settings:assistantAutoSummary')} description={t('settings:assistantAutoSummaryDescription')} htmlFor="assistant.summary.auto" anchor="ai.summaryAuto">
      <Switch id="assistant.summary.auto" checked={summary.auto} disabled={off} onCheckedChange={(auto) => update.mutate({ summary: { ...summary, auto } })} />
    </SettingsRow>
    {summary.senders.length > 0 && (
      <SettingsRow label={t('settings:assistantSummarySenders')} description={t('settings:assistantSummarySendersDescription')}>
        <ul aria-label={t('settings:assistantSummarySenders')} className="flex max-h-48 w-64 flex-col gap-1 overflow-y-auto">
          {summary.senders.map((address) => (
            <li key={address} className="flex min-w-0 items-center gap-1 text-sm">
              <span className="min-w-0 flex-1 truncate select-text" title={address}>{address}</span>
              <Button variant="ghost" size="icon-sm" className="size-6 text-muted-foreground" disabled={off}
                aria-label={t('settings:assistantSummarySenderRemove', { address })} onClick={() => remove(address)}>
                <HugeiconsIcon icon={Cancel01Icon} />
              </Button>
            </li>
          ))}
        </ul>
      </SettingsRow>
    )}
    <SettingsRow label={t('settings:assistantSummaryCache')} description={t('settings:assistantSummaryCacheDescription')}>
      <div className="flex flex-col items-end gap-1.5">
        {cleared !== null
          ? <span role="status" className="text-sm text-muted-foreground">{t('settings:assistantSummaryCacheCleared', { count: cleared })}</span>
          : <Button variant="outline" size="sm" disabled={off || clearing} onClick={clear}>{t('settings:assistantSummaryCacheClear')}</Button>}
        {failure && <span role="alert" className="max-w-72 text-right text-xs text-destructive">{failure}</span>}
      </div>
    </SettingsRow>
  </>
}

function ModeRow({ id, label, description, value, off, onChange, anchor }: { id: string; label: string; description: string; value: AssistantMode; off: boolean; onChange: (mode: AssistantMode) => void; anchor?: string }) {
  useTranslation()
  const items: Record<AssistantMode, string> = { direct: t('settings:assistantModeDirect'), ask: t('settings:assistantModeAsk') }
  return <SettingsRow label={label} description={description} htmlFor={id} anchor={anchor}>
    <Select value={value} items={items} disabled={off} onValueChange={(mode: AssistantMode | null) => mode && onChange(mode)}>
      <SelectTrigger id={id} className="w-36"><SelectValue /></SelectTrigger>
      <SelectContent>{Object.entries(items).map(([mode, text]) => <SelectItem key={mode} value={mode}>{text}</SelectItem>)}</SelectContent>
    </Select>
  </SettingsRow>
}

/** Sending is the one choice that needs a reminder of what it means. */
function SendRow({ assistant, off, update }: { assistant: AssistantSettings; off: boolean; update: Update }) {
  useTranslation()
  const items: Record<AssistantSendMode, string> = { confirm: t('settings:assistantSendConfirm'), direct: t('settings:assistantSendDirect') }
  return <SettingsRow label={t('settings:assistantSend')} htmlFor="assistant.send" anchor="ai.send">
    <div className="flex flex-col items-end gap-1.5">
      <Select value={assistant.send} items={items} disabled={off} onValueChange={(send: AssistantSendMode | null) => send && update.mutate({ send })}>
        <SelectTrigger id="assistant.send" className="w-36"><SelectValue /></SelectTrigger>
        <SelectContent>{Object.entries(items).map(([mode, text]) => <SelectItem key={mode} value={mode}>{text}</SelectItem>)}</SelectContent>
      </Select>
      {assistant.send === 'direct' && <p className="max-w-56 text-right text-xs text-muted-foreground">{t('settings:assistantSendDirectHint')}</p>}
    </div>
  </SettingsRow>
}

/** Saved when the field loses focus, not on every key. The counter appears only near the limit. */
function InstructionsRow({ assistant, off, update }: { assistant: AssistantSettings; off: boolean; update: Update }) {
  useTranslation()
  const [value, setValue] = useState(assistant.instructions)
  const length = Array.from(value).length
  const commit = () => { if (value !== assistant.instructions) update.mutate({ instructions: value }) }
  return <SettingsRow label={t('settings:assistantInstructions')} description={t('settings:assistantInstructionsDescription')} htmlFor="assistant.instructions" anchor="ai.instructions">
    <div className="flex w-64 flex-col items-end gap-1">
      <Textarea id="assistant.instructions" className="min-h-24 resize-y" value={value} disabled={off} maxLength={INSTRUCTIONS_MAX} spellCheck={false}
        onChange={(event) => setValue(event.target.value)} onBlur={commit} />
      {length >= COUNTER_FROM && <span className="text-xs text-muted-foreground tabular-nums">{t('settings:assistantInstructionsCount', { length, max: INSTRUCTIONS_MAX })}</span>}
    </div>
  </SettingsRow>
}

/**
 * Whether chats are kept on this computer. Turning it off only stops saving new ones; what is already
 * saved stays until it is deleted, here or in the history panel. Clearing asks in place, not in a dialog.
 */
function HistoryRow({ client, assistant, off, update }: { client: MailxClient; assistant: AssistantSettings; off: boolean; update: Update }) {
  useTranslation()
  const queryClient = useQueryClient()
  const [phase, setPhase] = useState<'idle' | 'asking' | 'clearing' | 'done'>('idle')
  const [failure, setFailure] = useState<string | null>(null)
  useEffect(() => {
    if (phase !== 'done') return
    const timer = setTimeout(() => setPhase('idle'), 2000)
    return () => clearTimeout(timer)
  }, [phase])
  const clear = () => {
    setFailure(null)
    setPhase('clearing')
    client.assistantClearConversations().then(
      () => { setPhase('done'); void queryClient.invalidateQueries({ queryKey: assistantKeys.all }) },
      (error: unknown) => { setPhase('idle'); setFailure(errorText(error)) },
    )
  }
  return <>
  <SettingsRow label={t('settings:assistantReadHtml')} description={t('settings:assistantReadHtmlDescription')} htmlFor="assistant.readHtml" anchor="ai.readHtml">
    <Switch id="assistant.readHtml" checked={assistant.readHtml} disabled={off} onCheckedChange={(readHtml) => update.mutate({ readHtml })} />
  </SettingsRow>
  <SettingsRow label={t('settings:assistantSaveHistory')} description={t('settings:assistantSaveHistoryDescription')} htmlFor="assistant.saveHistory" anchor="ai.saveHistory">
    <div className="flex flex-col items-end gap-2">
      <Switch id="assistant.saveHistory" checked={assistant.saveHistory} disabled={off} onCheckedChange={(saveHistory) => update.mutate({ saveHistory })} />
      {phase === 'asking' ? (
        <div role="group" aria-label={t('settings:assistantClearHistoryAsk')} className="flex items-center gap-2">
          <span className="text-sm text-muted-foreground">{t('settings:assistantClearHistoryAsk')}</span>
          <Button variant="ghost" size="sm" autoFocus onClick={() => setPhase('idle')}>{t('ai:cancel')}</Button>
          <Button variant="destructive" size="sm" onClick={clear}>{t('settings:assistantClearHistoryConfirm')}</Button>
        </div>
      ) : phase === 'done' ? (
        <span role="status" className="text-sm text-muted-foreground">{t('settings:assistantClearHistoryDone')}</span>
      ) : (
        <Button variant="outline" size="sm" disabled={off || phase === 'clearing'} onClick={() => setPhase('asking')}>{t('settings:assistantClearHistory')}</Button>
      )}
      {failure && <span role="alert" className="max-w-72 text-right text-xs text-destructive">{failure}</span>}
    </div>
  </SettingsRow>
  </>
}
