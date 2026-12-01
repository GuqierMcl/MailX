import { useState } from 'react'
import type { Account, MailHubConnectionConfig } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { changeDraft, draftToRoute, initialDraft } from './account-draft'
import { PasswordField, RouteFields, TextField } from './connection-form'

export function MailHubConnect({ client, requestId, color, onBack, onCreated, onDirty, onBusy }: {
  client: MailxClient
  requestId: string
  color: string | null
  onBack: () => void
  onCreated: (account: Account) => void
  onDirty: (dirty: boolean) => void
  onBusy: (busy: boolean) => void
}) {
  const [draft, setDraft] = useState(() => initialDraft(null))
  const [origin, setOrigin] = useState('')
  const [token, setToken] = useState('')
  const [verified, setVerified] = useState<MailHubConnectionConfig | null>(null)
  const [name, setName] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<ClientFailure | null>(null)
  const edited = () => { setVerified(null); setError(null); onDirty(true) }

  return <form className="flex min-h-0 flex-1 flex-col" onSubmit={async (event) => {
    event.preventDefault()
    if (busy || !origin.trim() || !token.trim() || (verified && !name.trim())) return
    setBusy(true)
    onBusy(true)
    setError(null)
    try {
      const connection = { origin: origin.trim(), token: token.trim(), route: draftToRoute(draft) }
      if (!verified) {
        const instance = await client.verifyMailHub(connection)
        setName(new TextEncoder().encode(instance.name.trim()).length <= 120 ? instance.name.trim() || 'MailHub' : 'MailHub')
        setVerified(instance)
      } else {
        const account = await client.createMailHub({ requestId, connection, profile: {
          displayName: name.trim(), color, senderName: null, useProviderIcon: false, syncWindow: null,
        } })
        setToken('')
        onDirty(false)
        onCreated(account)
      }
    } catch (cause) { setError(clientFailure(cause)) }
    finally { setBusy(false); onBusy(false) }
  }}>
    <fieldset disabled={busy} className="min-h-0 flex-1 space-y-4 overflow-y-auto px-6 py-4">
      <p className="text-sm text-muted-foreground">{t('accounts:mailHubHint')}</p>
      <TextField id="mailHubOrigin" label={t('accounts:mailHubOrigin')} placeholder="https://mail.example.com" value={origin} onChange={(value) => { setOrigin(value); edited() }} />
      <PasswordField id="mailHubToken" label={t('accounts:mailHubToken')} value={{ replace: true, value: token }} canKeep={false} error={null} onChange={({ value }) => { setToken(value); edited() }} />
      <RouteFields draft={draft} change={(key, value) => { setDraft((current) => changeDraft(current, key, value)); edited() }} error={error} oldProxyAuth={null} />
      {verified && <>
        <div role="status" className="break-all text-sm"><strong>{t('accounts:mailHubVerified')}</strong> <span>{verified.name} · {verified.origin}</span></div>
        <TextField id="displayName" label={t('accounts:accountName')} value={name} onChange={setName} error={error} />
      </>}
      {error && <ErrorNotice message={errorText(error)} />}
    </fieldset>
    <footer className="flex justify-end gap-3 border-t px-6 py-3.5">
      <Button type="button" variant="outline" onClick={onBack} disabled={busy}>{t('accounts:back')}</Button>
      <Button type="submit" disabled={!client.available || busy || !origin.trim() || !token.trim() || (!!verified && !name.trim())}>{t(verified ? 'accounts:addAccount' : 'accounts:connectionCheck')}</Button>
    </footer>
  </form>
}

export function MailHubRotate({ client, account, disabled, onSaved }: {
  client: MailxClient
  account: Account
  disabled: boolean
  onSaved: (account: Account) => void
}) {
  const [open, setOpen] = useState(false)
  const [token, setToken] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<ClientFailure | null>(null)
  const close = () => { setOpen(false); setToken(''); setError(null) }
  return <>
    <Button variant="outline" size="sm" disabled={disabled || !client.available} onClick={() => setOpen(true)}>{t('accounts:mailHubRotate')}</Button>
    <Dialog open={open} onOpenChange={(next) => { if (!next && !busy) close() }}>
      <DialogContent showCloseButton={!busy}>
        <DialogTitle>{t('accounts:mailHubRotate')}</DialogTitle>
        <DialogDescription>{t('accounts:mailHubRotateHint')}</DialogDescription>
        <form className="space-y-4" onSubmit={async (event) => {
          event.preventDefault()
          if (busy || !token.trim()) return
          setBusy(true)
          setError(null)
          try {
            const saved = await client.rotateMailHub({ accountId: account.id, expectedRevision: account.revision, token: token.trim() })
            close()
            onSaved(saved)
          } catch (cause) { setError(clientFailure(cause)) }
          finally { setBusy(false) }
        }}>
          <fieldset disabled={busy}>
            <PasswordField id="mailHubNewToken" label={t('accounts:mailHubToken')} value={{ replace: true, value: token }} canKeep={false} error={null} onChange={({ value }) => setToken(value)} />
          </fieldset>
          {error && <ErrorNotice message={errorText(error)} />}
          <Button type="submit" disabled={busy || !token.trim()}>{t('accounts:mailHubRotate')}</Button>
        </form>
      </DialogContent>
    </Dialog>
  </>
}
