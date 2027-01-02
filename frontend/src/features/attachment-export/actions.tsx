import { createContext, useContext, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { FolderExportIcon } from '@hugeicons/core-free-icons'
import { FailureBoundary } from '@/components/failure-boundary'
import { Button } from '@/components/ui/button'
import { ContextMenuItem } from '@/components/ui/context-menu'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import type { AttachmentSummary } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { formatSize } from '@/features/mail/format'
import { requestSettings } from '@/features/settings/settings-requests'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import { type Folder, useCreatingFolder, useExportSettings, useJobSummary } from './api'
import { ExportError, FolderPicker } from './folders'
import { useExportSync } from './export-sync'
import { type Selection, useSubmission, useSubmissionState } from './use-submission'
import { UnconfirmedSubmission } from './submission'

const Submission = createContext<ReturnType<typeof useSubmissionState> | null>(null)
const Choose = createContext<((value: Selection) => void) | null>(null)

// Keep the dialog outside transient menus, hover cards and the reader itself.
export function ExportHost({ client, children }: { client: MailxClient; children: ReactNode }) {
  const submission = useSubmissionState()
  const { selection, choose } = submission
  return <Submission.Provider value={submission}><Choose.Provider value={choose}>
    {children}
    <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)}>
      <ExportTasks client={client} />
    </FailureBoundary>
    <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={submission.review}>
      <UnconfirmedSubmission state={submission} />
    </FailureBoundary>
    <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={selection}>
      {selection && <Destination selection={selection} close={() => submission.close(selection)} />}
    </FailureBoundary>
  </Choose.Provider></Submission.Provider>
}

function ExportTasks({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const open = () => requestSettings({ section: 'server', exportTasks: {} })
  useExportSync(client)
  const settings = useExportSettings()
  const enabled = Boolean(settings.data?.settings.enabled)
  const jobs = useJobSummary(!!settings.data)
  const busy = jobs.data?.active
  const attention = jobs.data?.attention
  if (!settings.data || (!enabled && !busy && !attention)) return null
  const label = t('exports.jobs') + (busy ? ' · ' + t('exports.running') : '') + (attention ? ' · ' + t('exports.attention') + ' ' + attention : '')
  const icon = <HugeiconsIcon icon={FolderExportIcon} className="size-4" />
  return <TitleBarActions side="trailing" order={-3} overflow={{ id: 'exports', priority: 4, label, icon, onSelect: open }}>
    <Button size="icon-sm" variant="ghost" title={label} aria-label={label} onClick={open} className={busy ? 'relative text-primary' : 'relative'}>
      {icon}{!!attention && <span aria-hidden className="absolute top-0.5 right-0.5 size-2 rounded-full bg-amber-500 ring-1 ring-background" />}
    </Button>
  </TitleBarActions>
}

function Destination({ selection, close }: { selection: Selection; close: () => void }) {
  const { t } = useTranslation(['settings', 'mail'])
  const [targets, setTargets] = useState<Folder[]>([])
  const [files, setFiles] = useState(selection.files)
  const submission = useSubmission(useContext(Submission)!)
  const creating = useCreatingFolder()
  const current = useExportSettings()
  const stale = current.isError || current.data?.settings.revision !== selection.config.revision || !current.data.mounted || !!current.data.problem
  const size = files.reduce((sum, file) => sum + file.size, 0)
  const total = files.length * targets.length
  const invalid = targets.length > 32 || total > 1000
  const estimate = { shared: formatSize(size), copies: formatSize(size * targets.length) }
  return <Dialog open onOpenChange={open => { if (!open) close() }}>
    <DialogContent className="max-h-[90dvh] overflow-auto sm:max-w-lg">
      <DialogTitle>{t('exports.pick')}</DialogTitle>
      <DialogDescription>{t('exports.hint')}</DialogDescription>
      <fieldset disabled={submission.isPending} className="flex min-w-0 flex-col gap-3">
        <div className="max-h-32 overflow-auto">
          {selection.files.map(file => <label key={file.id} className="flex items-center gap-2 py-1 wrap-anywhere">
            {selection.files.length > 1 && <input type="checkbox" checked={files.includes(file)}
              onChange={e => setFiles(e.target.checked ? [...files, file] : files.filter(f => f !== file))} />}
            <bdi>{file.filename || t('mail:unnamedAttachment')}</bdi>
          </label>)}
        </div>
        <FolderPicker current={selection.config.folder} selected={targets} onChange={setTargets} />
        <div role="status" className="space-y-1 text-muted-foreground">
          <p className="font-medium text-foreground">{t('exports.countHint', { files: files.length, folders: targets.length, total })}</p>
          {total > 0 && <p>{files.some(f => !f.size) ? t('exports.unknown') : t(selection.config.independent ? 'exports.spaceCopy' : 'exports.space', estimate)}</p>}
          <p>{selection.config.independent ? t('exports.independent') : t('exports.auto') + ' ' + t('exports.explain')}</p>
          {invalid && <p className="text-destructive">{t('exports.limit')}</p>}
        </div>
        {!!submission.error && <ExportError error={submission.error} />}
        {stale && <p role="alert">{t('exports.stale')}</p>}
        <Button disabled={stale || !total || invalid || creating || submission.isPending} onClick={() => submission.submit({ ...selection, files, folders: targets }, close)}>{t('exports.run')}</Button>
      </fieldset>
    </DialogContent>
  </Dialog>
}
type Props = { backup?: Selection['backup']; client: MailxClient; emailId: string; files: AttachmentSummary[]; selected?: boolean; mode?: 'menu' | 'icon' | 'bar' }
export function ExportActions(props: Props) {
  const choose = useContext(Choose)
  if (!choose || !props.files.length || props.files.some(file => file.isInline)) return null
  return <FailureBoundary area="readingPane" onFailure={reportFailureTo(props.client)} resetKey={props.emailId}>
    <Actions {...props} choose={choose} />
  </FailureBoundary>
}
function Actions({ backup, emailId, files, selected, mode = 'bar', choose }: Props & { choose: (value: Selection) => void }) {
  const { t } = useTranslation('settings')
  const query = useExportSettings()
  const submission = useSubmission(useContext(Submission)!)
  const data = query.data
  if (query.isError || !data?.mounted || data.problem || !data.settings.enabled || !data.settings.folder) return null
  const selection = { backup, emailId, files, config: data.settings }
  const label = selected ? t('exports.selectedFiles', { total: files.length }) : t(files.length > 1 ? 'exports.all' : 'exports.action')
  const title = label + ' · ' + data.settings.folder.path
  const direct = () => submission.submit(selection)
  const pick = () => choose(selection)
  const icon = <HugeiconsIcon icon={FolderExportIcon} className="size-3.5" />
  if (mode === 'menu') return <>
    <ContextMenuItem disabled={submission.isPending} title={title} onClick={direct}>{icon}{label}</ContextMenuItem>
    <ContextMenuItem disabled={submission.isPending} onClick={pick}>{t('exports.pick')}</ContextMenuItem>
  </>
  if (mode === 'icon') return <Button size="icon-xs" variant="ghost" title={t('exports.pick')} aria-label={t('exports.pick')} disabled={submission.isPending} onClick={pick}>{icon}</Button>
  return <div className="flex flex-wrap items-center gap-1">
    <Button size="xs" variant="ghost" title={title} disabled={submission.isPending} onClick={direct}>{icon}{label}</Button>
    <Button size="xs" variant="ghost" disabled={submission.isPending} onClick={pick}>{t('exports.pick')}</Button>
  </div>
}
