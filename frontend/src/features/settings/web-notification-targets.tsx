import { useContext, useEffect, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { knownChannel } from '@/features/external-notifications/destination'
import { httpWarningKey, notificationError, resultKey, type NotificationError } from '@/features/external-notifications/notification-model'
import { TargetDialog, type TargetAction } from '@/features/external-notifications/target-dialog'
import { listNotificationTargets, updateNotificationTarget, type NotificationUpdate } from '@/features/web-auth/notification-api'
import { WebInstanceSecurityContext, WebSessionContext, type WebSession } from '@/features/web-auth/web-instance-security-context'
import type { MailxClient } from '@/lib/mailx-client'
import { SettingsDisclosure, SettingsRow } from './settings-layout'

export function WebNotificationTargets({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const session = useContext(WebSessionContext)
  const security = useContext(WebInstanceSecurityContext)
  if (!session || !security?.csrfToken || security.confirmationOnly) return null
  return <SettingsDisclosure title={t('externalNotifications.title')}
    anchor="server.notifications" childAnchors={['server.notifications']}>
    <Targets key={session.instanceId + '/' + session.sessionGeneration} client={client} session={session} token={security.csrfToken} />
  </SettingsDisclosure>
}

function channelFor(instanceId: string) {
  try {
    return new BroadcastChannel('mailx-notification-targets-' + instanceId)
  } catch {
    return null
  }
}

function Targets({ client, session, token }: { client: MailxClient; session: WebSession; token: string }) {
  const { t } = useTranslation(['settings', 'common'])
  const { instanceId, sessionGeneration, owner } = session
  const cache = useQueryClient()
  const query = useQuery({
    queryKey: ['web-notification-targets', instanceId, sessionGeneration],
    queryFn: ({ signal }) => listNotificationTargets(token, signal),
    gcTime: 0, staleTime: 0, retry: false, refetchOnWindowFocus: true,
    // A post-write read must settle even if connectivity drops before refetch.
    networkMode: 'always', refetchOnReconnect: true,
  })
  const [operation, setOperation] = useState<TargetAction | null>(null)
  const [busy, setBusy] = useState(false)
  const [failure, setFailure] = useState<NotificationError | null>(null)
  const [tested, setTested] = useState<{ id: string; revision: number; result: string } | null>(null)
  const { refetch } = query
  useEffect(() => {
    const channel = channelFor(instanceId)
    const refresh = () => {
      const filter = { queryKey: ['web-notification-targets', instanceId, sessionGeneration], exact: true }
      // Cancel even the first read if a deletion won the race with it.
      void cache.cancelQueries(filter)
      void cache.invalidateQueries(filter)
    }
    if (!channel) {
      window.addEventListener('focus', refresh)
      return () => window.removeEventListener('focus', refresh)
    }
    channel.onmessage = ({ data }) => { if (Number.isSafeInteger(data)) refresh() }
    return () => channel.close()
  }, [cache, instanceId, sessionGeneration])

  function open(next: TargetAction | null) {
    setFailure(null)
    setOperation(next)
  }

  async function submit(update: NotificationUpdate) {
    if (busy) return
    setBusy(true)
    setFailure(null)
    setTested(null)
    try {
      const result = await updateNotificationTarget(token, update)
      if ('result' in result) {
        if (update.command === 'instance_test_notification_target') {
          setTested({ id: update.input.id, revision: update.input.revision, result: result.result })
        }
      } else {
        const channel = channelFor(instanceId)
        channel?.postMessage(result.revision)
        channel?.close()
      }
      setOperation(null)
    } catch (error) {
      setFailure(notificationError(error))
    } finally {
      try {
        await refetch()
      } catch {
        setFailure(previous => previous ?? 'externalNotifications.readFailed')
      } finally {
        setBusy(false)
      }
    }
  }

  const snapshot = operation?.target
  const data = query.data
  const conflict = snapshot && data?.targets.find(row => row.id === snapshot.id)?.revision !== snapshot.revision
  const unavailable = !data?.available
  const blocked = !!conflict || failure === 'externalNotifications.conflict' || failure === 'externalNotifications.unconfirmed'
    || query.isError || (unavailable && operation?.action !== 'delete')
  const error = query.isError ? 'externalNotifications.readFailed' : conflict ? 'externalNotifications.conflict'
    : failure ?? (data?.available === false ? 'externalNotifications.unavailable' : null)
  return <>
    <SettingsRow stack label={t('externalNotifications.manage')} description={t('externalNotifications.hint')}>
      <Button size="sm" disabled={busy || unavailable || query.isError} onClick={() => open({ action: 'save' })}>
        {t('externalNotifications.add')}
      </Button>
      <Button size="sm" variant="outline" disabled={busy || query.isFetching} onClick={() => {
        setFailure(null)
        setTested(null)
        void refetch()
      }}>{t('externalNotifications.refresh')}</Button>
    </SettingsRow>
    {query.isPending && <Delayed><p role="status" className="pb-3 text-xs">{t('common:loading')}</p></Delayed>}
    {!operation && error && <ErrorNotice message={t(error)} />}
    {data?.targets.map(target => {
      const { id, revision, state, destination } = target
      const disabled = busy || query.isError
      const remove = <Button size="sm" variant="destructive" disabled={disabled} onClick={() => open({ action: 'delete', target })}>{t('externalNotifications.delete')}</Button>
      if (!knownChannel(destination.kind)) {
        return <SettingsRow key={id} stack label={target.name || t('externalNotifications.unnamed')}
          description={t('externalNotifications.unsupportedChannel')}>{remove}</SettingsRow>
      }
      const paused = state === 'paused'
      const testResult = tested?.id === id && tested.revision === revision ? tested.result : null
      return <SettingsRow key={id} stack label={<span className="wrap-anywhere">
        {target.name || t('externalNotifications.unnamed')} · {t(`externalNotifications.${state}`)}
      </span>} description={<>
        <span className="block wrap-anywhere">
          {t(`externalNotifications.channels.${destination.kind}`)} · {destination.origin || t('externalNotifications.results.configuration')}
          {destination.signingKeySet && ' · ' + t('externalNotifications.signed')}
          {destination.kind === 'ntfy' && destination.origin && ' · ' + t(destination.tokenSet ? 'externalNotifications.ntfyAuthenticated' : 'externalNotifications.ntfyPublic')}
        </span>
        {destination.origin.startsWith('http://') && <span className="block text-destructive">
          {t(httpWarningKey(destination.kind))}
        </span>}
        {paused && <span className="block">{t(resultKey(target.pauseReason))}</span>}
        {!unavailable && target.lastResult && <span className="block">{t('externalNotifications.last', { result: t(resultKey(target.lastResult, destination.kind)) })}</span>}
        {!unavailable && target.dropped > 0 && <span className="block">{t('externalNotifications.dropped', { total: target.dropped })}</span>}
        {testResult && <span role="status" className="block">{t('externalNotifications.testResult', { result: t(resultKey(testResult, destination.kind)) })}</span>}
      </>}>
        <Button size="sm" variant="outline" disabled={disabled || unavailable} onClick={() => open({ action: 'save', target })}>{t('externalNotifications.edit')}</Button>
        {!paused && <Button size="sm" variant="outline" disabled={disabled || unavailable} onClick={() => open({ action: 'test', target })}>
          {t('externalNotifications.test')}
        </Button>}
        {state === 'enabled' ? <Button size="sm" variant="outline" disabled={disabled}
          onClick={() => void submit({ command: 'instance_disable_notification_target', input: { id, revision } })}>
          {t('externalNotifications.disable')}
        </Button> : <Button size="sm" variant="outline" disabled={disabled || unavailable || !target.template}
          onClick={() => open({ action: paused ? 'reconfirm' : 'enable', target })}>
          {t(paused ? 'externalNotifications.reconfirm' : 'externalNotifications.enable')}
        </Button>}
        {remove}
      </SettingsRow>
    })}
    {operation && <TargetDialog operation={operation} client={client} totpEnabled={owner.totpEnabled} busy={busy}
      failure={error} blocked={blocked} submit={submit} close={() => open(null)} reload={() => {
        open(null)
        void refetch()
      }} />}
  </>
}
