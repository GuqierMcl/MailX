import { useEffect, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { toast } from '@/components/ui/toast'
import type { Account, Folder, MoveBatch, MoveItem, MoveOriginal } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { bodyDocumentUrl, bodySandbox } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { formatFullTime } from './format'
import { batchKey, historyQuery, moveHistoryKey, readMoveItems } from './move-history'
import { SaveToLocalDialog } from './save-to-local-dialog'

type Props = { client: MailxClient; account: Account; folders: Folder[] }

export function MoveRecoveryDialog({ client, account, folders, onClose }: Props & { onClose: () => void }) {
  useTranslation()
  const cache = useQueryClient()
  const query = useQuery(historyQuery(client, account))
  const [selected, setSelected] = useState<string | null>(null)
  const batches = query.data ?? []
  const options = batches.map((b) => ({
    value: b.batchId,
    label: `${formatFullTime(b.updatedAt)} · ${t('mail:moveBatchCount', { total: b.total, remaining: b.unresolved + b.pending + b.executing })}`,
  }))
  const active = batches.find((b) => b.batchId === selected) ?? batches.find((b) => b.unresolved || b.pending || b.executing) ?? batches[0]
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent className="max-h-[85dvh] gap-3 overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t('mail:moveHistory')}</DialogTitle>
          <DialogDescription>{account.displayName} · {account.emailAddress}</DialogDescription>
        </DialogHeader>
        {query.isError && <p role="alert">{errorText(query.error)}</p>}
        {query.isSuccess && !active && <p>{t('mail:moveEmpty')}</p>}
        {active && <>
          <Select items={options} value={active.batchId} onValueChange={(value) => setSelected(value)}>
            <SelectTrigger className="w-full min-w-0" aria-label={t('mail:moveBatch')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {options.map(({ value, label }) => (
                <SelectItem key={value} value={value}><span className="whitespace-normal break-words">{label}</span></SelectItem>
              ))}
            </SelectContent>
          </Select>
          <p className="text-sm text-muted-foreground">{t('mail:moveSummary', { ...active })}</p>
          {active.returned > 0 && <p className="text-sm">{t('mail:movePossibleCopy')}</p>}
          {active.unconfirmed > 0 && <p className="text-sm">{t('mail:moveClosed')}</p>}
          <BatchItems key={active.batchId + '/' + active.version} batch={active} client={client} account={account} folders={folders} />
        </>}
        <Button variant="outline" size="sm" className="justify-self-start" disabled={query.isFetching}
          onClick={() => {
            void query.refetch()
            void cache.invalidateQueries({ queryKey: ['move-items', account.id, account.mailboxSourceId] })
          }}>{t('mail:moveRefresh')}</Button>
      </DialogContent>
    </Dialog>
  )
}

function BatchItems({ client, account, folders, batch }: Props & { batch: MoveBatch }) {
  const key = batchKey(account.id, batch)
  const query = useQuery({
    queryKey: ['move-items', account.id, account.mailboxSourceId, batch.batchId, batch.version],
    queryFn: () => readMoveItems(client, key),
    enabled: batch.executing + batch.pending + batch.unresolved > 0,
    gcTime: 0,
  })
  if (query.isError) return <p role="alert">{errorText(query.error)}</p>
  return query.data?.map((item) => <RecoveryItem key={item.emailId} client={client} folders={folders} item={item}
    original={{ batch: key, emailId: item.emailId }} />)
}

function reasonText(reason: string | null) {
  switch (reason) {
    case 'folder_missing': return t('mail:moveFolderMissing')
    case 'source_changed': case 'target_changed': case 'mapping_changed': return t('mail:moveChanged')
    case 'target_conflict': case 'invalid_mapping': return t('mail:moveConflict')
    case 'source_marked': return t('mail:moveMarked')
    case 'waiting_for_cursor': return t('mail:moveWaiting')
    default: return t('mail:moveUnknown')
  }
}

function flagLabel(name: string) {
  switch (name) {
    case 'seen': return t('mail:moveSeen')
    case 'flagged': return t('mail:moveStar')
    case 'answered': return t('mail:moveAnswered')
    default: return t('mail:moveForwarded')
  }
}

function RecoveryItem({ client, folders, item, original }: Omit<Props, 'account'> & { item: MoveItem; original: MoveOriginal }) {
  const cache = useQueryClient()
  const [viewing, setViewing] = useState(false)
  const [saving, setSaving] = useState(false)
  const [confirm, setConfirm] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState<unknown>(null)
  const run = async (action: () => Promise<boolean>, check = false) => {
    if (busy) return
    setBusy(true)
    setProblem(null)
    try {
      const changed = await action()
      if (check) toast.info(t(changed ? 'mail:moveCheckQueued' : 'mail:moveCheckJoined'))
      else if (!changed) toast.info(t('mail:moveChanged'))
    } catch (err) {
      setProblem(err)
    } finally {
      setBusy(false)
      setConfirm(null)
      void cache.invalidateQueries({ queryKey: moveHistoryKey(original.batch.accountId) })
    }
  }
  const action = item.actionIds.find((id) => 'action/' + id === confirm)
  const flag = item.flags.find((f) => f.operation === confirm)
  const refreshFolders = () => { void cache.invalidateQueries({ queryKey: mailKeys.tree() }) }
  return (
    <section className="space-y-2 rounded-lg border p-3 text-sm">
      <h3 className="break-words font-medium">{item.subject || t('mail:noSubject')}</h3>
      {item.state === 'executing' ? <p>{t('mail:moveExecuting')}</p> : <>
        <p>{t(item.state === 'pending' ? 'mail:movePending' : 'mail:moveUnresolved')} · {reasonText(item.reason)}</p>
        <div className="flex flex-wrap gap-2 text-xs text-muted-foreground">
          <span>{t(item.complete ? 'mail:moveComplete' : item.hasBody ? 'mail:movePartialBody' : 'mail:moveHeaderOnly')}</span>
          {item.pinned && <span>{t('mail:movePinned')}</span>}
          {item.actionIds.length > 0 && <span>{t('mail:moveHasAction')}</span>}
          {item.hasDraft && <span>{t('mail:moveHasDraft')}</span>}
        </div>
        <div className="flex flex-wrap gap-2">
          {item.hasBody && <Button size="sm" variant="outline" onClick={() => setViewing(!viewing)}>{t(viewing ? 'mail:moveHide' : 'mail:moveView')}</Button>}
          {item.state === 'unresolved' && <Button size="sm" disabled={busy} onClick={() => void run(() => client.recheckMove(original), true)}>{t('mail:moveCheck')}</Button>}
          {item.complete && <Button size="sm" variant="outline" disabled={busy} onClick={() => setSaving(true)}>{t('mail:moveSave')}</Button>}
          {item.pinned && <Button size="sm" variant="outline" disabled={busy} onClick={() => setConfirm('pin')}>{t('mail:moveClear')}</Button>}
        </div>
        {item.actionIds.map((id) => <div key={id} className="flex flex-wrap items-center gap-2">
          <span className="break-all">{t('mail:moveActionId', { id })}</span>
          <Button size="sm" variant="outline" disabled={busy} onClick={() => setConfirm('action/' + id)}>{t('mail:moveUnlink')}</Button>
        </div>)}
        {action && <div className="space-y-2" role="alert">
          <p className="break-all">{t('mail:moveUnlinkWarning', { id: action })}</p>
          <Button size="sm" variant="destructive" disabled={busy} onClick={() => void run(async () => {
            await client.setActionItemStatus(item.emailId, action, 'pending', original.batch)
            return true
          })}>{t('mail:moveUnlink')}</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirm(null)}>{t('mail:cancel')}</Button>
        </div>}
        {item.flags.map((intent) => <div key={intent.operation} className="flex flex-wrap items-center gap-2">
          <span>{t(intent.wanted ? 'mail:moveSetFlag' : 'mail:moveUnsetFlag', { flag: flagLabel(intent.flag) })}</span>
          <Button size="sm" variant="outline" disabled={busy} onClick={() => setConfirm(intent.operation)}>{t('mail:moveDiscard')}</Button>
        </div>)}
        {(flag || confirm === 'pin') && <div className="space-y-2" role="alert">
          <p>{flag ? t('mail:moveDiscardWarning', { flag: flagLabel(flag.flag) }) : t('mail:moveClearWarning')}</p>
          <Button size="sm" variant="destructive" disabled={busy} onClick={() => void run(() => flag
            ? client.discardMoveFlag({ original, flag: flag.flag, operation: flag.operation })
            : client.clearMovePin(original))}>{t(flag ? 'mail:moveDiscard' : 'mail:moveClear')}</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirm(null)}>{t('mail:cancel')}</Button>
        </div>}
        {problem != null && <p role="alert" className="text-destructive">{errorText(problem)}</p>}
        {viewing && <LocalBody client={client} original={original} />}
        {saving && <SaveToLocalDialog request={{ emailIds: [item.emailId], original }} client={client}
          folders={folders} onClose={() => setSaving(false)} onFoldersChanged={refreshFolders}
          onSaved={() => {
            setSaving(false)
            refreshFolders()
            void cache.invalidateQueries({ queryKey: mailKeys.emailLists() })
            toast.success(t('mail:savedToLocal', { count: 1 }))
          }} />}
      </>}
    </section>
  )
}

function LocalBody({ client, original }: { client: MailxClient; original: MoveOriginal }) {
  const { emailId, batch: { accountId, batchId, version } } = original
  const [token, setToken] = useState<string>()
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    let live = true
    let issued: string | undefined
    const release = (value: string) => { void client.releaseBody(emailId, value).catch(() => undefined) }
    void client.prepareBody(emailId, false, undefined, { accountId, batchId, version }).then(({ documentToken }) => {
      if (!live) return release(documentToken)
      issued = documentToken
      setToken(documentToken)
    }).catch(() => { if (live) setFailed(true) })
    return () => {
      live = false
      if (issued) release(issued)
    }
  }, [client, emailId, accountId, batchId, version])
  if (failed) return <p role="alert">{t('mail:moveBodyMissing')}</p>
  if (!token) return null
  return <iframe className="h-64 w-full rounded-md bg-white" title={t('mail:moveView')} sandbox={bodySandbox()}
    referrerPolicy="no-referrer" src={bodyDocumentUrl(emailId, token, { dark: false, autoSize: false })}
    onLoad={() => void client.bodyDelivered(emailId, token).then((ok) => setFailed(!ok)).catch(() => setFailed(true))} />
}
