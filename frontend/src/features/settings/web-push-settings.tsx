import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { ArrowDown01Icon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { toast } from '@/components/ui/toast'
import { ErrorNotice } from '@/components/error-notice'
import { notificationError, resultKey } from '@/features/external-notifications/notification-model'
import { NotificationSources } from '@/features/external-notifications/notification-sources'
import {
  changeBrowserVerification, confirmBrowserPush, preparePushWorker, PushBrowserError, releaseBrowserPush, startBrowserPush, type PendingPush,
} from '@/features/notifications/browser-push'
import {
  browserNotificationPermission, requestBrowserNotificationPermission, type BrowserNotificationPermission,
} from '@/features/notifications/web-notification-model'
import { useWebPushStatus } from '@/features/notifications/web-push-status'
import { WebAuthApiError, type LocalProof } from '@/features/web-auth/auth-api'
import type { NotificationSource } from '@/features/web-auth/notification-api'
import { LocalProofFields } from '@/features/web-auth/local-account-security'
import {
  prepareWebPush, reduceWebPushVerification, revokeWebPush, testWebPush, verificationModes,
  type CurrentBinding, type PushBinding, type PushIdentity,
} from '@/features/web-auth/web-push-api'
import type { MailxClient } from '@/lib/mailx-client'
import { SettingsGroup, SettingsRow } from './settings-layout'
import { useSettings } from './settings-queries'
import { WebPushDevices, WebPushVerification, type VerificationChange } from './web-push-verification'

type Props = { client: MailxClient; syncPermission: (value: BrowserNotificationPermission) => void }
type Action =
  | { mode: 'authorize'; current: CurrentBinding | null; worker: ServiceWorkerRegistration; identity: PushIdentity }
  | { mode: 'confirm'; current: CurrentBinding | null; worker: ServiceWorkerRegistration; pending: PendingPush }
  | { mode: 'test'; current: CurrentBinding }
  | { mode: 'verification'; current: CurrentBinding; change: VerificationChange }

const steps = ['mailboxes', 'permission', 'identity', 'delivery'] as const
type Step = typeof steps[number]

// Match the per-target sample interval in server/src/notifications/scheduler.rs.
const TEST_INTERVAL_MS = 5_000

function PushGuide({ step, hint }: { step: Step; hint: string }) {
  const { t } = useTranslation('settings')
  const index = steps.indexOf(step)
  return <div className="@container flex flex-col gap-2">
    <ol aria-label={t('webPush.guide.title')} className="grid grid-cols-2 gap-2 @[18rem]:grid-cols-4">
      {steps.map((name, position) => <li key={name} aria-current={step === name ? 'step' : undefined}
        className={step === name ? 'font-medium text-foreground' : 'text-muted-foreground'}>
        <span aria-hidden="true" className={`mb-1 block h-1 rounded-full ${position <= index ? 'bg-primary' : 'bg-muted'}`} />
        {t(`webPush.guide.${name}`)}
      </li>)}
    </ol>
    <p role="status">{hint}</p>
  </div>
}

function PushReceipt() {
  const { t } = useTranslation('settings')
  const [answer, setAnswer] = useState<'received' | 'missing' | null>(null)
  if (answer === 'received') return <p role="status">{t('webPush.guide.received')}</p>
  return <div className="flex flex-col gap-2">
    <p role="status">{t(answer === 'missing' ? 'webPush.guide.troubleshoot' : 'webPush.accepted')}</p>
    <div className="flex flex-wrap gap-2">
      <Button size="sm" onClick={() => setAnswer('received')}>{t('webPush.guide.seen')}</Button>
      {!answer && <Button size="sm" variant="outline" onClick={() => setAnswer('missing')}>{t('webPush.guide.missing')}</Button>}
    </div>
  </div>
}

function unconfirmed(error: unknown) {
  return error instanceof WebAuthApiError && (error.code === 'transport' || error.code === 'request_failed')
}

function rejectedProof(error: unknown) {
  return error instanceof WebAuthApiError && ['invalid_credentials', 'invalid_totp', 'totp_required'].includes(error.code)
}

function errorKey(error: unknown) {
  if (error instanceof PushBrowserError) return `webPush.${error.reason}` as const
  if (error instanceof WebAuthApiError) {
    if (error.code === 'revision_conflict') return 'webPush.changed'
    if (unconfirmed(error)) return 'webPush.unconfirmed'
    if (error.field === 'verificationHint') return 'webPush.previewOff'
    if (error.field === 'verificationMode') return 'webPush.workerUpdate'
    if (error.field === 'pushSubscriptions') return 'webPush.tooMany'
  }
  return notificationError(error)
}

function testResult(result: string) {
  if (result === 'accepted' || result === 'expired' || result === 'payload' || result === 'pushIdentity') return `webPush.${result}` as const
  return resultKey(result)
}

export function WebPushSettings(props: Props) {
  const { session, token, query, refresh } = useWebPushStatus({ poll: true })
  const { t } = useTranslation(['settings', 'common'])
  if (!session || !token) return null
  const registered = !!query.data?.current
  return <SettingsGroup title={t('webPush.title')} anchor="notifications.webPush"
    description={!registered && t('webPush.hint')}
    badge={registered && <Popover>
      <PopoverTrigger render={<Button variant="ghost" size="xs" />}>{t('webPush.learn')}</PopoverTrigger>
      <PopoverContent align="start" aria-label={t('webPush.title')} className="max-w-[calc(100vw-2rem)] text-xs leading-relaxed">
        <p>{t('webPush.hint')}</p>
        <p>{t('webPush.lifetime')}</p>
        <p>{t('webPush.contact')}</p>
        <p>{t('webPush.verificationHint')}</p>
        <p>{t('webPush.codeRisk')}</p>
      </PopoverContent>
    </Popover>}>
    {query.isPending && <Delayed><p role="status">{t('common:loading')}</p></Delayed>}
    {query.isError && <ErrorNotice message={t('webPush.readFailed')} actionLabel={t('retry')}
      actionDisabled={query.isFetching} onAction={() => void query.refetch()} />}
    {query.data && <PushPanel key={session.instanceId + '/' + session.sessionGeneration} {...props}
      token={token} deadline={session.expiresAt == null ? null : session.expiresAt * 1000}
      totpEnabled={session.owner.totpEnabled} status={query.data} failed={query.isError} refresh={refresh} />}
  </SettingsGroup>
}

type Status = NonNullable<ReturnType<typeof useWebPushStatus>['query']['data']>

function PushPanel({ client, token, deadline, totpEnabled, status, failed, refresh, syncPermission }: Props & {
  token: string; deadline: number | null; totpEnabled: boolean; status: Status; failed: boolean; refresh: () => Promise<void>
}) {
  const { t, i18n } = useTranslation('settings')
  const settings = useSettings(client)
  const preview = !!settings.data?.settings.notifications.showPreview && !settings.isError
  const [busy, setBusy] = useState(false)
  const [failure, setFailure] = useState<ReturnType<typeof errorKey> | 'webPush.readFailed' | null>(null)
  const [result, setResult] = useState<{
    message: ReturnType<typeof testResult>; id: string; revision: number
  } | null>(null)
  const [action, setAction] = useState<Action | null>(null)
  const [askingPermission, setAskingPermission] = useState(false)
  const permissionRequest = useRef<Promise<BrowserNotificationPermission> | null>(null)
  const [registered, setRegistered] = useState<Pick<PushBinding, 'id' | 'revision'> | null>(null)
  const [waitingForTest, setWaitingForTest] = useState<string | null>(null)
  const feedback = useRef<HTMLDivElement>(null)
  const localFeedback = useRef<HTMLDivElement>(null)
  const returnFocus = useRef<HTMLElement | null>(null)
  const [localChange, setLocalChange] = useState(false)
  const previousMode = useRef<Action['mode'] | undefined>(undefined)
  const [sources, setSources] = useState<NotificationSource[]>([])
  const pending = useRef<PendingPush | null>(null)
  const mounted = useRef(false)
  const { current, others, available, browser } = status
  const localHash = browser.hash
  const capable = browser.capability === 'granted' || browser.capability === 'default'
  const matches = current && browser.hash === current.endpointHash && browser.capability === 'granted'
  const changed = action && (action.current?.id !== current?.id || action.current?.revision !== current?.revision)
  const awaitingPermission = askingPermission && browser.capability === 'default'
  const disabled = busy || awaitingPermission || failed || !available || !capable || !!changed
  const date = (time: number) => t('webPush.until', { date: new Date(time).toLocaleString(i18n.language) })
  const cutoff = Math.min(deadline ?? Infinity, current?.expiresAt ?? Infinity,
    action?.mode === 'confirm' ? action.pending.expiresAt ?? Infinity : browser.expiresAt ?? Infinity)

  useLayoutEffect(() => {
    if (busy) return
    // Reveal the outcome of a local action, leaving the initial settings scroll position alone.
    const previous = previousMode.current
    previousMode.current = action?.mode
    if (localChange) {
      if (action || failure) localFeedback.current?.scrollIntoView({ block: 'nearest' })
      if (!action) {
        const trigger = returnFocus.current
        returnFocus.current = null
        if (trigger && !failure) {
          // The settings dialog restores its own focus when the form unmounts.
          const frame = requestAnimationFrame(() => trigger.focus())
          return () => cancelAnimationFrame(frame)
        }
      }
    } else if (action || previous || result || failure) {
      feedback.current?.scrollIntoView({ block: 'nearest' })
    }
  }, [action, busy, failure, localChange, result])

  useEffect(() => {
    if (!waitingForTest) return
    const timer = window.setTimeout(() => setWaitingForTest(null), TEST_INTERVAL_MS)
    return () => window.clearTimeout(timer)
  }, [waitingForTest])

  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
      permissionRequest.current = null
      if (pending.current?.created) void releaseBrowserPush(token, pending.current.hash).catch(() => {})
    }
  }, [token])

  async function run(operation?: () => Promise<void>, local = false) {
    if (busy) return
    permissionRequest.current = null
    setAskingPermission(false)
    setLocalChange(local)
    setBusy(true)
    setFailure(null)
    setResult(null)
    try {
      await operation?.()
    } catch (error) {
      setFailure(errorKey(error))
    } finally {
      try {
        syncPermission(browserNotificationPermission())
        await refresh()
      } catch {
        setFailure(previous => previous ?? 'webPush.readFailed')
      } finally {
        setBusy(false)
      }
    }
  }

  async function prepare() {
    const identity = await prepareWebPush(token)
    const worker = await preparePushWorker()
    setSources(current?.sources ?? [])
    setAction({ mode: 'authorize', current, worker, identity })
  }

  async function continueSetup() {
    // Site settings can change before Firefox resolves its original prompt.
    // Refresh, cancel or an explicit retry supersedes that pending answer.
    if (browserNotificationPermission() === 'default') {
      const request = requestBrowserNotificationPermission()
      permissionRequest.current = request
      setAskingPermission(true)
      setFailure(null)
      await request
      if (permissionRequest.current !== request) return
    }
    await run(authorize)
  }

  async function authorize() {
    if (action?.mode !== 'authorize') return
    const next = await startBrowserPush(action.worker, action.identity)
    if (!mounted.current) {
      if (next.created) await releaseBrowserPush(token, next.hash)
      return
    }
    pending.current = next
    setAction({ mode: 'confirm', current, worker: action.worker, pending: next })
  }

  async function cancel(local = pending.current) {
    pending.current = null
    setAction(null)
    if (local?.created) await releaseBrowserPush(token, local.hash)
  }

  function changeVerification(change: VerificationChange, trigger: HTMLElement | null) {
    if (!current || !matches || disabled || action || (!preview && change.mode !== 'off')) return
    const rank = verificationModes.indexOf(change.mode)
    if (change.sources.some(source => verificationModes.indexOf(source.verificationGrant ?? 'off') < rank)) {
      setFailure(null)
      setResult(null)
      setLocalChange(true)
      returnFocus.current = trigger
      setAction({ mode: 'verification', current, change })
      return
    }
    void run(async () => {
      await changeBrowserVerification(token, current, change.sources, change.mode, undefined, change.revoke)
    }, true)
  }

  async function submit(proof: LocalProof) {
    if (action?.mode === 'verification') {
      const { sources, mode } = action.change
      // A lost reply must never replay the submitted credentials on refresh.
      try {
        await changeBrowserVerification(token, action.current, sources, mode, proof)
        setAction(null)
      } catch (error) {
        if (!rejectedProof(error)) setAction(null)
        throw error
      }
    } else if (action?.mode === 'test') {
      const reply = await testWebPush(token, action.current, proof)
      setAction(null)
      if (reply.result === 'expired') {
        await releaseBrowserPush(token, action.current.endpointHash)
      } else {
        setWaitingForTest(action.current.id)
      }
      setResult({ message: testResult(reply.result), id: action.current.id, revision: action.current.revision })
    } else if (action?.mode === 'confirm') {
      // Once submitted, only a definite rejection can release a newly created
      // subscription. Unmount or a read before the write commits cannot.
      pending.current = null
      try {
        const binding = await confirmBrowserPush(token, action.pending, action.current, sources, proof)
        setRegistered({ id: binding.id, revision: binding.revision })
        setAction(null)
      } catch (error) {
        if (unconfirmed(error)) {
          setAction(null)
          throw error
        }
        const retryProof = rejectedProof(error)
        if (retryProof && !action.pending.created) throw error
        await cancel(action.pending)
        if (retryProof) {
          setAction({ mode: 'authorize', current: action.current, worker: action.worker, identity: action.pending.identity })
        }
        throw error
      }
    }
  }

  async function revoke(binding: PushBinding) {
    await revokeWebPush(token, binding)
    if (current?.id === binding.id) await releaseBrowserPush(token, current.endpointHash)
  }

  const setup = action?.mode === 'authorize' || action?.mode === 'confirm'
  const verification = action?.mode === 'verification' ? action.change : null
  const invalid = setup ? !sources.length : !!action && (!matches || (!!verification && !preview))
  const showResult = current
    ? result?.id === current.id && result.revision === current.revision
    : result?.message === 'webPush.expired'
  const message = showResult ? result?.message : null
  const accepted = message === 'webPush.accepted'
  const canConfirmDelivery = accepted && matches && !failed && available
  const waiting = waitingForTest === current?.id

  const deliveryStep = registered && current?.id === registered.id && current.revision === registered.revision
  const manageable = matches && !failed && available && !browser.failed
  const compact = manageable && !setup && action?.mode !== 'test' && !deliveryStep && !message && !waiting && (!failure || localChange)

  function guide() {
    if (failed || changed || !capable || !available || browser.failed) return null
    if (setup && !sources.length) return <PushGuide step="mailboxes" hint={t('webPush.guide.choose')} />
    if (awaitingPermission) return <PushGuide step="permission" hint={t('webPush.guide.waiting')} />
    if (action?.mode === 'authorize') {
      const hint = browser.capability === 'granted' ? 'webPush.guide.allowed' : 'webPush.guide.allow'
      return <PushGuide step="permission" hint={t(hint)} />
    }
    if (action?.mode === 'confirm') return <PushGuide step="identity" hint={t('webPush.guide.confirm')} />
    if (!matches || verification) return null
    if (canConfirmDelivery) return <PushReceipt />
    if (message || failure || (!deliveryStep && action?.mode !== 'test')) return null
    return <PushGuide step="delivery" hint={t(action ? 'webPush.testHint' : 'webPush.guide.try')} />
  }

  const cancelAction = <Button type="button" size="sm" variant="outline" disabled={busy}
    onClick={() => void run(cancel, !!verification)}>{t('webPush.cancel')}</Button>
  const confirm = action && action.mode !== 'authorize' && !changed && !(verification && invalid)
    ? <PushConfirmation mode={action.mode} totpEnabled={totpEnabled} disabled={disabled || invalid}
        submit={proof => void run(() => submit(proof), !!verification)} cancel={cancelAction} />
    : cancelAction

  const actions = !action && <>
    {matches && <Button size="sm" variant={deliveryStep ? 'default' : 'outline'} disabled={disabled || waiting} onClick={() => {
      setFailure(null)
      setResult(null)
      setRegistered(null)
      setLocalChange(false)
      setAction({ mode: 'test', current })
    }}>{t('webPush.test')}</Button>}
    {matches && waiting && <span role="status" className="text-xs text-muted-foreground">{t('webPush.guide.interval')}</span>}
    {manageable ? <DropdownMenu>
      <DropdownMenuTrigger disabled={busy} render={<Button variant="outline" size="sm" />}>
        {t('webPush.manage')}<HugeiconsIcon icon={ArrowDown01Icon} aria-hidden />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-auto">
        <DropdownMenuItem disabled={disabled} onClick={() => void run(prepare)}>{t('webPush.edit')}</DropdownMenuItem>
        <DropdownMenuItem disabled={busy} onClick={() => void run()}>{t('webPush.refresh')}</DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem disabled={busy} variant="destructive" onClick={() => void run(() => revoke(current))}>
          {t('webPush.disable')}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu> : <>
      {capable && <Button size="sm" disabled={disabled} onClick={() => void run(prepare)}>
        {t(current ? 'webPush.edit' : 'webPush.setup')}
      </Button>}
      {current && <Button size="sm" variant="outline" disabled={busy || failed}
        onClick={() => void run(() => revoke(current))}>{t('webPush.disable')}</Button>}
      {!current && localHash && <Button size="sm" variant="outline" disabled={busy || failed}
        onClick={() => void run(() => releaseBrowserPush(token, localHash))}>{t('webPush.cleanup')}</Button>}
      <Button size="sm" variant="outline" disabled={busy} onClick={() => void run()}>{t('webPush.refresh')}</Button>
    </>}
  </>

  return <>
    {compact ? <SettingsRow label={t('webPush.active')} description={date(cutoff)}>
      {actions}
    </SettingsRow> : <SettingsRow stack label={t(current ? 'webPush.active' : 'webPush.inactive')}
      description={capable && action ? undefined : t(`webPush.${browser.capability}`)}>
      <div className="flex w-full min-w-0 flex-col gap-2 text-xs leading-relaxed">
        <div ref={feedback} className="flex scroll-my-3 flex-col gap-2 empty:hidden">
          {guide()}
          {failure && (!localChange || (!current && !verification)) && <ErrorNotice message={t(failure)} />}
          {message && !accepted && <p role="status">{t(message)}</p>}
        </div>
        {current && <p>{date(cutoff)}</p>}
        {!current && deadline != null && <p>{t('webPush.loginUntil', { date: new Date(deadline).toLocaleString(i18n.language) })}</p>}
        {!current && <p className="text-muted-foreground">{t('webPush.lifetime')}</p>}
        {!current && <p className="text-muted-foreground">{t('webPush.contact')}</p>}
        {!available && <ErrorNotice message={t('webPush.unavailable')} />}
        {browser.failed && capable && !failure && <ErrorNotice message={t('webPush.subscriptionReadFailed')} />}
        {!current && browser.hash && !action && <p>{t('webPush.orphan')}</p>}
        {(!verification && (changed || (current && !matches && !setup && !browser.failed))) && <ErrorNotice message={t('webPush.changed')} />}
        {setup && <>
          <NotificationSources client={client} sources={sources} disabled={disabled} onChange={setSources} />
          <p className="text-muted-foreground">{t(preview ? 'webPush.newSources' : 'webPush.previewOff')}</p>
        </>}
      </div>
      {actions}
      {action?.mode === 'authorize' && <Button size="sm" disabled={disabled || invalid} onClick={() => void continueSetup()}>
        {t(browser.capability === 'granted' ? 'webPush.guide.continue' : 'webPush.authorize')}
      </Button>}
      {action && !verification && (!capable || awaitingPermission || browser.failed) && <Button size="sm" disabled={busy} onClick={() => void run()}>{t('webPush.refresh')}</Button>}
      {action && !verification && confirm}
    </SettingsRow>}
    {(current || verification) && !setup && <SettingsRow stack label={t('webPush.localModes')}
      description={t(preview ? 'webPush.modeHelp' : 'webPush.previewOff')}>
      <div ref={localFeedback} className="flex w-full scroll-my-3 flex-col gap-2 text-xs leading-relaxed empty:hidden">
        {verification && <>
          <p className="font-medium wrap-anywhere">{t('webPush.authorizeScope', {
            scope: verification.scope, mode: t(`webPush.modes.${verification.mode}`),
          })}</p>
          <p>{t('webPush.verificationHint')}</p>
          {verification.mode === 'code' && <p>{t('webPush.codeRisk')}</p>}
          {!preview && <ErrorNotice message={t('webPush.previewOff')} />}
          {(changed || !matches) && <ErrorNotice message={t('webPush.changed')} />}
        </>}
        {localChange && failure && <ErrorNotice message={t(failure)} />}
        {verification && <div className="flex flex-wrap gap-2">
          {(!capable || browser.failed) && <Button size="sm" disabled={busy} onClick={() => void run(undefined, true)}>{t('webPush.refresh')}</Button>}
          {confirm}
        </div>}
      </div>
      {current && <WebPushVerification client={client} sources={current.sources} disabled={disabled || !matches || !!action}
        preview={preview} remote={false} onChange={changeVerification} />}
    </SettingsRow>}
    {others.length > 0 && <WebPushDevices client={client} devices={others} date={date}
      disabled={busy || failed || !!action} available={available}
      onRevoke={binding => void run(() => revoke(binding))}
      onChange={(binding, { sources, mode }) => {
        if (mode === 'code') return
        void run(async () => {
          await reduceWebPushVerification(token, binding, sources, mode)
          if (mounted.current) toast.success(t(mode === 'hint' ? 'webPush.displayRevoked' : 'webPush.recognitionRevoked'))
        })
      }} />}
  </>
}

function PushConfirmation({ mode, disabled, totpEnabled, submit, cancel }: {
  cancel: ReactNode
  mode: 'test' | 'confirm' | 'verification'; disabled: boolean; totpEnabled: boolean; submit: (proof: LocalProof) => void
}) {
  const { t } = useTranslation('settings')
  const [password, setPassword] = useState('')
  const [code, setCode] = useState('')
  const form = useRef<HTMLFormElement>(null)
  useLayoutEffect(() => {
    // The initiating control may be far below the confirmation form.
    if (mode === 'verification') form.current?.querySelector('input')?.focus()
  }, [mode])
  return <form ref={form} className="flex w-full flex-col items-start gap-2" autoComplete="off" onSubmit={event => {
    event.preventDefault()
    if (disabled) return
    submit({ password, totpCode: totpEnabled ? code.trim() : undefined })
    setPassword('')
    setCode('')
  }}>
    {mode === 'test' && <p className="text-xs">{t(totpEnabled ? 'webPush.guide.freshCode' : 'webPush.proof')}</p>}
    <LocalProofFields password={password} setPassword={setPassword} code={code} setCode={setCode}
      busy={disabled} totpEnabled={totpEnabled} />
    <div className="flex flex-wrap gap-2">
      <Button type="submit" disabled={disabled} size="sm">
        {t(mode === 'test' ? 'webPush.sendTest' : mode === 'verification' ? 'webPush.confirmGrant' : 'webPush.confirm')}
      </Button>
      {cancel}
    </div>
  </form>
}
