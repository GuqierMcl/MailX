import { useFileWrites } from './file-writes'
import { knownOperationError, useOperation } from './use-operations'
import { refreshExports } from './export-sync'
import { useContext, useEffect, useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { toast } from '@/components/ui/toast'
import { localCredentials, trimLocalPassword } from '@/features/web-auth/auth-api'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { checkedRequest, useExportKey } from './api'
import { ExportError } from './folders'

type Target = { id: number; label: string }
type Result = { id: number; error: string | null }

export function Removal({ targets, path, close }: {
  targets: Target[]; path: string; close: (changed: boolean) => void
}) {
  const { t } = useTranslation('settings')
  const session = useContext(WebSessionContext)
  const track = useOperation()
  const writes = useFileWrites()
  const left = useRef(false)
  useEffect(() => {
    left.current = false
    return () => { left.current = true }
  }, [])
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<unknown>()
  const [failed, setFailed] = useState<Result[]>()
  const cache = useQueryClient()
  const key = useExportKey()
  const ids = targets.map(target => target.id)
  const direct = path === 'files/delete'
  const restore = path.endsWith('/restore')
  const [previousLast, setPreviousLast] = useState<number[]>()
  const preview = useQuery({
    queryKey: [...key, 'removal', path, ids], gcTime: 0, enabled: direct, retry: false,
    queryFn: ({ signal }) => checkedRequest<{ last: number[]; interrupted: number[] }>('files/preview-delete', { signal, body: { ids } }, data =>
      [data.last, data.interrupted].every(list => Array.isArray(list) && list.every(id => ids.includes(id)))),
  })
  const last = preview.data?.last ?? []
  const interrupted = preview.data?.interrupted ?? []
  function dismiss() {
    left.current = true
    close(!!failed || pending)
  }
  const blocked = pending || ids.some(id => writes.pending.includes(id)) || (direct && (!preview.isSuccess || preview.isFetching))
  // Never retain the local proof in the query cache or a retryable mutation.
  async function remove(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (blocked) return
    const fields = new FormData(event.currentTarget)
    const { password, totpCode } = localCredentials({
      password: String(fields.get('password') ?? ''),
      totpCode: trimLocalPassword(String(fields.get('code') ?? '')),
    })
    if (!password || (session?.owner.totpEnabled && !totpCode)) {
      const field = event.currentTarget.elements.namedItem(!password ? 'password' : 'code')
      if (field instanceof HTMLInputElement) {
        field.value = ''
        field.reportValidity()
      }
      return
    }
    const finish = writes.begin(ids)
    if (!finish) return
    event.currentTarget.reset()
    setPending(true)
    setError(undefined)
    let changed: number[] = []
    try {
      const action = restore ? 'restoreFile' : direct ? 'remove' : 'cleanup'
      const labels = new Map(targets.map(item => [item.id, item.label]))
      const body = {
        ids: restore ? undefined : ids, last: direct ? last : undefined, interrupted: direct ? interrupted : undefined,
        proof: { password, totpCode: totpCode || null },
      }
      const send = () => checkedRequest<Result[]>(path, { body }, rows => {
        const remaining = new Set(ids)
        return Array.isArray(rows) && rows.length === ids.length && rows.every(row =>
          remaining.delete(row?.id) && (row.error === null || (typeof row.error === 'string' && !!row.error)))
      })
      const result = await track(action, send, rows => ({
        failures: rows.flatMap(item => item.error ? [{ label: labels.get(item.id)!, reason: item.error }] : []),
      }))
      changed = result.filter(item => !item.error).map(item => item.id)
      const errors = result.filter(item => item.error)
      if (!left.current && errors.length < targets.length) toast.success(restore ? t('exports.restored') : t('exports.removed', { total: targets.length - errors.length }))
      void refreshExports(cache, [...key, 'files'])
      void refreshExports(cache, [...key, 'jobs'])
      if (left.current) return
      if (errors.length) setFailed(errors)
      else close(true)
    } catch (cause) {
      if (!knownOperationError(cause)) {
        // The write may have completed. The notice remains while the list rechecks.
        changed = ids
        if (!left.current) close(true)
        return
      }
      if (left.current) return
      setError(cause)
      if (direct && cause.field === 'review') {
        setPreviousLast(last)
        await preview.refetch()
      }
    } finally { finish(changed); setPending(false) }
  }
  return <Dialog open onOpenChange={open => { if (!open) dismiss() }}>
    <DialogContent className="max-h-[90dvh] overflow-auto">
      <DialogTitle>{restore ? t('exports.restoreFile') : t('exports.confirm', { total: targets.length })}</DialogTitle>
      <DialogDescription>{t(restore ? 'exports.restoreHint' : 'exports.verifyHint')}</DialogDescription>
      {path.startsWith('migrations/') && <p>{t('exports.cleanupHint')}</p>}
      {preview.isFetching && <p role="status">{t('exports.checking')}</p>}
      {preview.isError && <ExportError error={preview.error} />}
      {!!last.length && !failed && <p className="font-medium text-destructive">{t('exports.last')} {t('exports.lastCount', { total: last.length })}</p>}
      <ul className="max-h-40 overflow-auto wrap-anywhere">
        {targets.map(target => {
          const failure = failed?.find(item => item.id === target.id)
          if (failed && !failure) return null
          return <li key={target.id} className="py-1"><bdi>{target.label}</bdi>{' '}
            {last.includes(target.id) && <strong className="text-destructive">{t(previousLast && !previousLast.includes(target.id) ? 'exports.newLast' : 'exports.lastMark')}</strong>}{' '}
            {interrupted.includes(target.id) && <span>{t('exports.interrupted')}</span>}
            {failure && <span role="alert" className="text-destructive">
            {t('exports.' + failure.error, { defaultValue: t('exports.storage') })}
          </span>}</li>
        })}
      </ul>
      {pending && <>
        <p role="status">{t('exports.pendingHint')}</p>
        <Button variant="outline" onClick={dismiss}>{t('exports.leavePending')}</Button>
      </>}
      {!pending && !failed && <form onSubmit={remove} className="grid gap-3">
        <Input required type="password" autoComplete="current-password" name="password" placeholder={t('webPasswordPlaceholder')} aria-label={t('webPasswordPlaceholder')} />
        {session?.owner.totpEnabled && <Input required name="code" autoComplete="one-time-code" placeholder={t('webTotpPlaceholder')} aria-label={t('webTotpPlaceholder')} />}
        {!!error && <ExportError error={error} />}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" variant="outline" onClick={dismiss}>{t('exports.cancel')}</Button>
          <Button type="submit" variant={restore ? 'default' : 'destructive'} disabled={blocked}>{t(restore ? 'exports.restoreFile' : interrupted.length ? 'exports.continueRemoval' : 'exports.remove')}</Button>
        </div>
      </form>}
    </DialogContent>
  </Dialog>
}
