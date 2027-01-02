import { useId, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import { InsecureConnectionNotice } from '@/features/web-auth/insecure-connection-notice'
import { LocalProofFields } from '@/features/web-auth/local-account-security'
import type { NotificationDestination, NotificationTarget, NotificationTemplate, NotificationUpdate } from '@/features/web-auth/notification-api'
import type { MailxClient } from '@/lib/mailx-client'
import { clearSubmitted, destinationDraft, destinationError, destinationOrigin, knownChannel } from './destination'
import { DestinationFields } from './destination-fields'
import { httpWarningKey, templateError, templatePreview, type NotificationError } from './notification-model'
import { NotificationSources } from './notification-sources'

export type TargetAction =
  | { action: 'save'; target?: NotificationTarget }
  | { action: 'test' | 'enable' | 'reconfirm' | 'delete'; target: NotificationTarget }

function TemplatePreview({ template, test }: { template: NotificationTemplate; test: boolean }) {
  const { t } = useTranslation('settings')
  const preview = templatePreview(template, test)
  return <div className="grid gap-1 rounded-md bg-muted p-3 whitespace-pre-wrap wrap-anywhere">
    <span className="text-muted-foreground">{t('externalNotifications.preview')}</span>
    <strong className="font-medium">{preview.title}</strong>
    <span>{preview.text}</span>
  </div>
}

export function TargetDialog({ client, operation, totpEnabled, busy, failure, blocked, submit, close, reload }: {
  client: MailxClient
  operation: TargetAction
  totpEnabled: boolean
  busy: boolean
  failure: NotificationError | null
  blocked: boolean
  submit: (update: NotificationUpdate) => void
  close: () => void
  reload: () => void
}) {
  const { t } = useTranslation(['settings', 'common'])
  const id = useId()
  const { action, target } = operation
  const editing = action === 'save'
  const [name, setName] = useState(target?.name ?? '')
  const [sources, setSources] = useState(target?.sources ?? [])
  const [template, setTemplate] = useState(() => target?.template ?? {
    title: 'MailX', text: t('externalNotifications.sample', { variable: '{{count}}' }),
  })
  const kind = target?.destination.kind
  const supported = kind !== undefined && knownChannel(kind)
  const stored = supported ? target?.destination : undefined
  const [destination, setDestination] = useState<NotificationDestination>(() =>
    destinationDraft(supported ? kind : 'webhook', stored))
  const [confirmHttp, setConfirmHttp] = useState(false)
  const [password, setPassword] = useState('')
  const [code, setCode] = useState('')
  const [invalid, setInvalid] = useState<NotificationError | ReturnType<typeof destinationError>>(null)
  const origin = destinationOrigin(destination, stored)
  const http = origin?.startsWith('http://')
  const topic = destination.kind === 'ntfy' && destination.topic.action === 'replace' ? destination.topic.value : undefined
  const invalidTemplate = templateError(template, destination.kind, topic)
  const disabled = busy || blocked
  const heading = editing ? target ? 'edit' : 'add' : action

  function send(event: FormEvent) {
    event.preventDefault()
    if (disabled) return
    const proof = { password, totpCode: totpEnabled ? code.trim() : undefined }
    let request: NotificationUpdate
    if (action === 'save') {
      if (!name.trim() || [...name.trim()].length > 80 || /\p{Cc}/u.test(name)) return setInvalid('externalNotifications.invalidName')
      const issue = destinationError(destination, origin)
      if (issue) return setInvalid(issue)
      if (http && !confirmHttp) return setInvalid('externalNotifications.confirmHttp')
      if (!sources.length || sources.length > 64) return setInvalid('externalNotifications.invalidSources')
      if (invalidTemplate) return
      request = { command: 'instance_save_notification_target', input: {
        id: target?.id, revision: target?.revision, name: name.trim(), sources, template, destination, confirmHttp, proof,
      } }
      // A replacement must be entered again after a failed write, never kept implicitly.
      setDestination(clearSubmitted(destination))
      setConfirmHttp(false)
    } else {
      request = { command: `instance_${action}_notification_target`, input: { id: target.id, revision: target.revision, proof } }
    }
    setInvalid(null)
    setPassword('')
    setCode('')
    submit(request)
  }

  return <Dialog open onOpenChange={open => { if (!open && !busy) close() }}>
    <DialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto sm:max-w-md" showCloseButton={!busy}>
      <DialogHeader>
        <DialogTitle className="mr-6 wrap-anywhere">{t(`externalNotifications.${heading}`)}{target?.name && ' · ' + target.name}</DialogTitle>
        <DialogDescription>{t(`externalNotifications.${action}Hint`)}</DialogDescription>
      </DialogHeader>
      <form className="flex min-w-0 flex-col gap-3" autoComplete="off" onSubmit={send} onChange={() => setInvalid(null)}>
        <InsecureConnectionNotice />
        {editing && <>
          <div className="grid gap-1.5">
            <Label htmlFor={id}>{t('externalNotifications.name')}</Label>
            <Input id={id} required value={name} disabled={disabled} onChange={event => setName(event.target.value)} />
          </div>
          <DestinationFields value={destination} disabled={disabled} onChange={value => {
            if (value.kind !== destination.kind) {
              setPassword('')
              setCode('')
              setInvalid(null)
            }
            setDestination(value)
            setConfirmHttp(false)
          }} />
        </>}
        {target && !stored && <p>{t('externalNotifications.unsupportedChannel')}</p>}
        {origin && <div className="grid gap-1 wrap-anywhere">
          <span className="font-medium">{!editing && t(`externalNotifications.channels.${destination.kind}`) + ' · '}{t('externalNotifications.route', { origin })}</span>
          {http && <p className="text-destructive">{t(httpWarningKey(destination.kind))}</p>}
          {http && editing && <Label className="items-start py-1 leading-relaxed">
            <Checkbox className="mt-0.5" checked={confirmHttp} disabled={disabled} onCheckedChange={setConfirmHttp} />
            {t('externalNotifications.confirmHttp')}
          </Label>}
        </div>}
        {action !== 'delete' && <>
          <NotificationSources client={client} sources={sources} onChange={editing ? setSources : undefined} disabled={disabled} />
          {editing && <div className="grid gap-1.5">
            <Label htmlFor={id + '-title'}>{t('externalNotifications.subject')}</Label>
            <Input id={id + '-title'} required disabled={disabled} value={template.title}
              onChange={event => setTemplate({ ...template, title: event.target.value })} />
            <Label htmlFor={id + '-text'}>{t('externalNotifications.body')}</Label>
            <Textarea id={id + '-text'} required rows={2} disabled={disabled} value={template.text}
              onChange={event => setTemplate({ ...template, text: event.target.value })} />
            <p className="text-muted-foreground">{t('externalNotifications.templateHint', { variable: '{{count}}' })}</p>
          </div>}
          {invalidTemplate ? <ErrorNotice message={t(invalidTemplate)} /> : <TemplatePreview template={template} test={action === 'test'} />}
          <p className="text-muted-foreground">{t(`externalNotifications.audience.${destination.kind}`)}</p>
          {destination.kind === 'ntfy' && destination.token.action === 'clear' &&
            <p className="text-muted-foreground">{t('externalNotifications.ntfyAnonymous')}</p>}
        </>}
        {!blocked && <LocalProofFields password={password} setPassword={setPassword} code={code} setCode={setCode}
          totpEnabled={totpEnabled} busy={busy} />}
        {blocked ? <ErrorNotice message={t(failure ?? 'externalNotifications.conflict')}
          actionLabel={t('common:reload')} onAction={reload} actionDisabled={busy} /> :
          (invalid || failure) && <ErrorNotice message={t(invalid ?? failure!)} />}
        <DialogFooter>
          <Button type="button" size="sm" variant="outline" disabled={busy} onClick={close}>{t('externalNotifications.cancel')}</Button>
          <Button type="submit" size="sm" disabled={disabled || (editing && !!invalidTemplate)} variant={action === 'delete' ? 'destructive' : 'default'}>
            {busy ? t('mcpAgentWorking') : t(`externalNotifications.${action}`)}
          </Button>
        </DialogFooter>
      </form>
    </DialogContent>
  </Dialog>
}
