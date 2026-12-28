import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useState, type FormEvent } from 'react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import type { RemoteImagePolicy } from '@/generated/accounts'
import { parseTrustedImageInput } from '@/features/mail/remote-image-trust'
import type { MailxClient } from '@/lib/mailx-client'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateSecurityImmediate } from './settings-queries'

export function SecurityPane({ client }: { client: MailxClient }) {
  useTranslation()
  const POLICIES: Record<RemoteImagePolicy, string> = { ask: t('settings:ask'), automatic: t('settings:automatic'), never: t('settings:never') }
  const settings = useSettings(client)
  const update = useUpdateSecurityImmediate(client)
  const [input, setInput] = useState('')
  const [inputError, setInputError] = useState<string | null>(null)

  if (settings.isPending) return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  if (settings.isError) return <SettingsLoadError error={settings.error} onRetry={() => void settings.refetch()} disabled={settings.isFetching} />

  const security = settings.data.settings.security
  const trustedSenders = security.trustedImageSenders ?? []
  const trustedDomains = security.trustedImageDomains ?? []

  const addTrustedSource = (event: FormEvent) => {
    event.preventDefault()
    const parsed = parseTrustedImageInput(input)
    if (!parsed) {
      setInputError(t('settings:trustedImageSourceInvalid'))
      return
    }
    setInputError(null)
    if (parsed.kind === 'sender') {
      if (trustedSenders.includes(parsed.value)) {
        setInput('')
      } else {
        update.mutate(
          { trustedImageSenders: [...trustedSenders, parsed.value] },
          { onSuccess: () => setInput('') },
        )
      }
    } else if (trustedDomains.includes(parsed.value)) {
      setInput('')
    } else {
      update.mutate(
        { trustedImageDomains: [...trustedDomains, parsed.value] },
        { onSuccess: () => setInput('') },
      )
    }
  }

  const removeSender = (sender: string) => {
    update.mutate({ trustedImageSenders: trustedSenders.filter((item) => item !== sender) })
  }

  const removeDomain = (domain: string) => {
    update.mutate({ trustedImageDomains: trustedDomains.filter((item) => item !== domain) })
  }

  return <SettingsPage>
    <SettingsGroup title={t('settings:images')}>
      <SettingsRow label={t('settings:remoteImages')} htmlFor="security.remoteImages" description={t('settings:remoteImagesDescription')} anchor="security.remoteImages">
        <Select value={security.remoteImages} items={POLICIES}
          onValueChange={(remoteImages: RemoteImagePolicy | null) => { if (remoteImages) update.mutate({ remoteImages }) }}>
          <SelectTrigger id="security.remoteImages" className="w-36"><SelectValue /></SelectTrigger>
          <SelectContent>{Object.entries(POLICIES).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
        </Select>
      </SettingsRow>
      <SettingsRow label={t('settings:avatars')} htmlFor="security.senderAvatars"
        description={t('settings:avatarsDescription')} anchor="security.avatars">
        <Switch id="security.senderAvatars" checked={security.senderAvatars}
          onCheckedChange={(senderAvatars) => update.mutate({ senderAvatars })} />
      </SettingsRow>
      <SettingsRow label={t('settings:savedImages')} anchor="security.savedImages">
        <ClearImageCache client={client} />
      </SettingsRow>
      <SettingsSaveError update={update} />
    </SettingsGroup>
    <SettingsGroup title={t('settings:trustedImageSources')} anchor="security.trustedImageSources">
      <p className="text-xs text-muted-foreground">{t('settings:trustedImageSourcesDescription')}</p>
      <form onSubmit={addTrustedSource} className="flex items-center gap-2">
        <Input
          value={input}
          onChange={(event) => {
            setInput(event.target.value)
            if (inputError) setInputError(null)
          }}
          placeholder={t('settings:trustedImageSourcePlaceholder')}
          aria-label={t('settings:trustedImageSourceInputLabel')}
          className="h-8 flex-1 text-sm"
          disabled={update.isPending}
        />
        <Button type="submit" variant="outline" size="sm" disabled={update.isPending || !input.trim()}>
          {t('settings:trustedImageSourceAdd')}
        </Button>
      </form>
      {inputError && <p role="alert" className="text-xs text-destructive">{inputError}</p>}
      {trustedSenders.length === 0 && trustedDomains.length === 0 ? (
        <p className="py-1 text-xs text-muted-foreground">{t('settings:trustedImageSourcesEmpty')}</p>
      ) : (
        <ul className="flex flex-col gap-1" aria-label={t('settings:trustedImageSources')}>
          {trustedDomains.map((domain) => (
            <li key={`domain:${domain}`} className="flex items-center justify-between gap-2 rounded-md px-2 py-1.5 text-sm hover:bg-muted/50">
              <div className="flex min-w-0 items-center gap-2">
                <span className="truncate font-mono text-xs select-text" title={`@${domain}`}>@{domain}</span>
                <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
                  {t('settings:trustedImageDomainBadge')}
                </span>
              </div>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="h-7 shrink-0 text-xs"
                disabled={update.isPending}
                aria-label={t('settings:trustedImageSourceRemoveAria', { target: `@${domain}` })}
                onClick={() => removeDomain(domain)}
              >
                {t('settings:trustedImageSourceRemove')}
              </Button>
            </li>
          ))}
          {trustedSenders.map((sender) => (
            <li key={`sender:${sender}`} className="flex items-center justify-between gap-2 rounded-md px-2 py-1.5 text-sm hover:bg-muted/50">
              <div className="flex min-w-0 items-center gap-2">
                <span className="truncate font-mono text-xs select-text" title={sender}>{sender}</span>
                <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
                  {t('settings:trustedImageSenderBadge')}
                </span>
              </div>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="h-7 shrink-0 text-xs"
                disabled={update.isPending}
                aria-label={t('settings:trustedImageSourceRemoveAria', { target: sender })}
                onClick={() => removeSender(sender)}
              >
                {t('settings:trustedImageSourceRemove')}
              </Button>
            </li>
          ))}
        </ul>
      )}
    </SettingsGroup>
  </SettingsPage>
}

function ClearImageCache({ client }: { client: MailxClient }) {
  useTranslation()
  const [state, setState] = useState<'idle' | 'busy' | 'done' | 'failed'>('idle')
  const clear = () => {
    setState('busy')
    client.clearImageCache().then(() => setState('done'), () => setState('failed'))
  }
  return (
    <div className="flex items-center gap-3">
      {state === 'done' && <span role="status" className="text-xs text-muted-foreground">{t('settings:cacheCleared')}</span>}
      {state === 'failed' && <span role="alert" className="text-xs text-destructive">{t('settings:cacheClearFailed')}</span>}
      <Button variant="outline" size="sm" disabled={state === 'busy'} onClick={clear}>{t('settings:clearCache')}</Button>
    </div>
  )
}
