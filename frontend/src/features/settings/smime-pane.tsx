import { useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Copy01Icon, Delete02Icon, FileImportIcon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import type { SmimeCertificateInfo, SmimeCredentialFormat } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { smimeKeys } from '@/lib/query-client'
import { SettingsGroup, SettingsLoadError } from './settings-layout'

async function fileBase64(file: File): Promise<string> {
  if (file.size > 8 * 1024 * 1024) throw new Error('too large')
  const bytes = new Uint8Array(await file.arrayBuffer())
  let binary = ''
  for (let index = 0; index < bytes.length; index += 8192) binary += String.fromCharCode(...bytes.subarray(index, index + 8192))
  return btoa(binary)
}

export function SmimePane({ client }: { client: MailxClient }) {
  useTranslation()
  const queryClient = useQueryClient()
  const query = useQuery({ queryKey: smimeKeys.state, queryFn: () => client.smimeState() })
  const [name, setName] = useState('')
  const [format, setFormat] = useState<SmimeCredentialFormat>('pem')
  const [trustCa, setTrustCa] = useState(false)
  const [password, setPassword] = useState('')
  const [certificate, setCertificate] = useState<File | null>(null)
  const [privateKey, setPrivateKey] = useState<File | null>(null)
  const [removing, setRemoving] = useState<SmimeCertificateInfo | null>(null)
  const certificateInput = useRef<HTMLInputElement>(null)
  const keyInput = useRef<HTMLInputElement>(null)
  const invalidate = () => queryClient.invalidateQueries({ queryKey: smimeKeys.all })
  const importMutation = useMutation({
    mutationFn: async () => {
      if (!certificate) throw new Error('missing certificate')
      return client.importSmimeCertificate({ source: {
        name: name.trim() || certificate.name,
        format,
        certificateBase64: await fileBase64(certificate),
        ...(privateKey ? { privateKeyBase64: await fileBase64(privateKey) } : {}),
        password: password || null,
        trustCa,
      } })
    },
    onSuccess: () => {
      setPassword(''); setCertificate(null); setPrivateKey(null)
      if (certificateInput.current) certificateInput.current.value = ''
      if (keyInput.current) keyInput.current.value = ''
      toast.success(t('settings:smime.imported'))
      void invalidate()
    },
  })
  const deleteMutation = useMutation({
    mutationFn: (certificate: SmimeCertificateInfo) => client.deleteSmimeCertificate(certificate.id, certificate.hasPrivateKey),
    onSuccess: () => { setRemoving(null); void invalidate() },
  })
  if (query.isPending) return null
  if (query.isError) return <SettingsLoadError error={query.error} onRetry={() => void query.refetch()} disabled={query.isFetching} />
  const copyCertificate = async (certificate: SmimeCertificateInfo) => {
    try {
      await navigator.clipboard.writeText((await client.exportSmimeCertificate(certificate.id)).pemChain)
      toast.success(t('settings:smime.copied'))
    } catch (cause) { toast.error(errorText(cause)) }
  }
  return (
    <>
      <SettingsGroup title={t('settings:smime.title')} description={t('settings:smime.description')}>
        <div className="grid gap-4 py-4 sm:grid-cols-2">
          <div className="space-y-2 sm:col-span-2">
            <Label htmlFor="smime-name">{t('settings:smime.name')}</Label>
            <Input id="smime-name" value={name} onChange={(event) => setName(event.target.value)} maxLength={120} />
          </div>
          <div className="space-y-2">
            <Label htmlFor="smime-format">{t('settings:smime.format')}</Label>
            <Select value={format} onValueChange={(value: string | null) => {
              if (!value) return
              setFormat(value as SmimeCredentialFormat); setCertificate(null); setPrivateKey(null); setPassword('')
              if (certificateInput.current) certificateInput.current.value = ''
              if (keyInput.current) keyInput.current.value = ''
            }}>
              <SelectTrigger id="smime-format"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem value="pem">PEM</SelectItem>
                <SelectItem value="der">DER</SelectItem>
                <SelectItem value="pfx">PFX / P12</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <label className="flex items-center gap-2 self-end pb-2 text-sm">
            <Switch checked={trustCa} onCheckedChange={(checked) => { setTrustCa(checked); setPrivateKey(null); setPassword(''); if (keyInput.current) keyInput.current.value = '' }} /> {t('settings:smime.trustCa')}
          </label>
          <div className="space-y-2">
            <Label htmlFor="smime-certificate">{t('settings:smime.certificate')}</Label>
            <Input ref={certificateInput} id="smime-certificate" type="file" accept={format === 'pfx' ? '.pfx,.p12' : format === 'der' ? '.der,.cer' : '.pem,.crt'} onChange={(event) => setCertificate(event.target.files?.[0] ?? null)} />
          </div>
          {format !== 'pfx' && !trustCa && (
            <div className="space-y-2">
              <Label htmlFor="smime-key">{t('settings:smime.privateKey')}</Label>
              <Input ref={keyInput} id="smime-key" type="file" accept={format === 'der' ? '.der,.key' : '.pem,.key'} onChange={(event) => setPrivateKey(event.target.files?.[0] ?? null)} />
            </div>
          )}
          {format !== 'der' && !trustCa && (
            <div className="space-y-2">
              <Label htmlFor="smime-password">{t('settings:smime.password')}</Label>
              <Input id="smime-password" type="password" autoComplete="off" value={password} onChange={(event) => setPassword(event.target.value)} />
            </div>
          )}
          <div className="sm:col-span-2">
            <Button onClick={() => importMutation.mutate()} disabled={!certificate || importMutation.isPending}>
              <HugeiconsIcon icon={FileImportIcon} strokeWidth={2} /> {t('settings:smime.import')}
            </Button>
          </div>
          {importMutation.isError && <div className="sm:col-span-2"><ErrorNotice message={t('settings:smime.importFailed')} detail={errorText(importMutation.error)} /></div>}
        </div>
        <ul className="divide-y border-t">
          {(query.data ?? []).map((certificate) => (
            <li key={certificate.id} className="flex items-start gap-3 py-3">
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2"><span className="truncate text-sm font-medium">{certificate.name}</span>
                  {certificate.trustCa && <Badge variant="secondary">CA</Badge>}
                  {certificate.hasPrivateKey && <Badge variant="secondary">{t('settings:smime.privateKeyBadge')}</Badge>}
                </div>
                <p className="truncate text-xs text-muted-foreground">{certificate.emailAddresses.join(', ') || certificate.subject}</p>
                <p className="font-mono text-[11px] break-all text-muted-foreground">{certificate.fingerprintSha256}</p>
                <p className="text-xs text-muted-foreground">{t('settings:smime.expires')}: {new Date(certificate.notAfter).toLocaleDateString()}</p>
              </div>
              <Button variant="ghost" size="icon-sm" aria-label={t('settings:smime.copy')} onClick={() => void copyCertificate(certificate)}><HugeiconsIcon icon={Copy01Icon} /></Button>
              <Button variant="ghost" size="icon-sm" aria-label={t('settings:smime.delete')} onClick={() => setRemoving(certificate)}><HugeiconsIcon icon={Delete02Icon} /></Button>
            </li>
          ))}
        </ul>
      </SettingsGroup>
      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader><AlertDialogTitle>{t('settings:smime.delete')}</AlertDialogTitle>
            <AlertDialogDescription>{removing?.hasPrivateKey ? t('settings:smime.deleteSecretHint') : t('settings:smime.deleteHint')}</AlertDialogDescription>
          </AlertDialogHeader>
          {deleteMutation.isError && <ErrorNotice message={t('settings:smime.delete')} detail={errorText(deleteMutation.error)} />}
          <AlertDialogFooter><AlertDialogCancel>{t('composer:action.cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={deleteMutation.isPending} onClick={() => removing && deleteMutation.mutate(removing)}>{t('settings:smime.delete')}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
