import { errorDetail } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { lazy, Suspense, useCallback, useContext, useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { ArrowDown01Icon, Cancel01Icon, Image01Icon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
import { reportFailureTo } from '@/lib/report-failure'
import { writeClipboardText } from '@/lib/clipboard'
import { Delayed } from '@/components/ui/delayed'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Skeleton } from '@/components/ui/skeleton'
import { toast } from '@/components/ui/toast'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import type { DetectedActionItem, RemoteImagePolicy, RemoteImageStatus, SecuritySettings, TranslationComparisonLayout, TranslationComparisonStyle } from '@/generated/accounts'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { mockBackend } from '@/lib/dev-mock'
import { useUpdateSecurityImmediate } from '@/features/settings/settings-queries'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { bodyAutoSizeEnabled, bodyDocumentUrl, bodySandbox, bodyScriptsEnabled } from '@/lib/host'
import { cn } from '@/lib/utils'
import { MAIL_FONT_SIZE_DEFAULT } from '@/lib/appearance'
import { committedSettings } from '@/lib/settings-cache'
import { isSenderTrustedForImages, parseSenderTrustTargets, rememberSessionImageGrant } from './remote-image-trust'
import { useBodyEnvironment } from './use-body-environment'
import { ImageFailures } from './image-failures'
import { ImageDetailsSlot } from './image-status'
import { ImageLightbox, type LightboxImageItem } from './image-lightbox'
import { BodyContextMenu } from './body-context-menu'
import type { ActiveBodyContextMenu } from './body-context-menu-context'
import {
  AUTOSIZE_TIMEOUT_MS,
  FALLBACK_AUTO_HEIGHT,
  bodyHeightCacheKey,
  createHeightGuard,
  dismissAllBodyMenus,
  dismissLegacyWebviewNotice,
  getCachedBodyHeight,
  isLegacyWebviewNoticeDismissed,
  postBodyCollectImages,
  postBodyHeightAck,
  postBodyHeightProbe,
  postBodyHydrateImage,
  postBodySelectAll,
  registerBodyHeightListener,
  rememberBodyHeight,
  subscribeLegacyWebviewNotice,
  type BodyContextMenuLink,
  type BodyContextMenuPayload,
  type BodyHydrateSlot,
  type BodyImageGalleryItem,
  type BodyImageOpenPayload,
  type EmbeddedBodyImageSource,
} from './body-height'
import { bodyTokenKey, claimBodyToken, dropBodyToken, parkBodyToken } from './body-document-tokens'

const DevelopmentBody = import.meta.env.DEV && mockBackend ? lazy(() => import('./development-body')) : null
const PREPARE_AUTO_RETRY_DELAY_MS = 120
const HYDRATION_CONCURRENCY = 4
const WEBVIEW2_DOWNLOAD_URL = 'https://developer.microsoft.com/microsoft-edge/webview2/'

/** The translated variant of the body, which exists only once a translation has been made. */
export type BodyTranslation = {
  /** Target language the document is prepared for. */
  target: string
  /** Changes whenever a new translation replaces the old one. */
  version: number
  /** Whether the translated document is visible. */
  showing: boolean
  /** Compare original and translation (bilingual inline or stacked below). */
  comparing?: boolean
  /** How original and translation are arranged while comparing. */
  comparisonLayout?: TranslationComparisonLayout
  /** Visual distinction applied to translated text only while comparing. */
  comparisonStyle?: TranslationComparisonStyle
  /** The translated document could not be prepared. */
  onFailed: (failure: unknown) => void
}

export function BodyDocument({ client, emailId, senderAddress = null, hasRemoteImages = false, sparseText = false, reloadVersion = 0, forceBlockRemoteImages = false, forceLight = false, autoHeight = false, inConversation = false, immediateSkeleton = false, banner, translated = null, onDocumentActions, onActionItemClick, onHeightChange, onFocus, onMailto }: {
  client: MailxClient; emailId: string; senderAddress?: string | null; hasRemoteImages?: boolean
  /** True when the message body has no readable plain text (e.g. image-only posters). */
  sparseText?: boolean
  /** Incremented after a manual remote body re-fetch to prepare a fresh document and retry images. */
  reloadVersion?: number
  /** Always keep remote images blocked (e.g. for locally blocked senders), overriding user security settings. */
  forceBlockRemoteImages?: boolean
  /** Render the original light palette even when the app is in dark mode (single-message override). */
  forceLight?: boolean
  /** Auto-size the iframe to its rendered content height (used in unified message card stream). */
  autoHeight?: boolean
  /** True when this document is rendered inside Conversation view (drives `conversationOnly` quote folding). */
  inConversation?: boolean
  /** Keep the loading skeleton visible immediately (no fresh delay) when handing off from a body download skeleton. */
  immediateSkeleton?: boolean
  /** A notice shown above the body's own notices, inside the same column. */
  banner?: ReactNode
  translated?: BodyTranslation | null
  onDocumentActions?: (items: DetectedActionItem[]) => void
  onActionItemClick?: (item: DetectedActionItem) => void
  /** Fired whenever the visible auto-sized frame settles on a new pixel height. */
  onHeightChange?: (height: number) => void
  /** Fired when the user clicks or focuses inside the auto-sized body frame. */
  onFocus?: () => void
  /** Fired when a verified `mailto:` link in the body is activated. */
  onMailto?: (mailtoUrl: string) => void
}) {
  const queryClient = useQueryClient()
  const { visible, settings, dark } = useBodyEnvironment(client)
  const [version, setVersion] = useState(0)
  if (!visible) return null
  if (settings.isPending) return <BodySkeleton immediate={immediateSkeleton} />
  // A settings read failure never silently grants remote access, and blocked senders always stay isolated.
  const securitySettings = settings.data?.settings.security
  const policy: RemoteImagePolicy = forceBlockRemoteImages ? 'never' : (securitySettings?.remoteImages ?? 'ask')
  const senderTrusted = !forceBlockRemoteImages && policy === 'ask' && isSenderTrustedForImages(senderAddress, securitySettings)
  // Backend document rendering reads persisted settings rather than optimistic UI edits.
  // Prefer the committed snapshot so toggling an optimistic appearance preference
  // (such as `foldQuotedReplies` or mail typography) waits for persistence before re-fetching.
  const authoritative = committedSettings(queryClient) ?? settings.data?.settings
  const detect = authoritative?.mail.detectActionItems ?? true
  const foldMode = authoritative?.appearance.foldQuotedReplies ?? 'always'
  const foldQuotedReplies = foldMode === 'always' || (foldMode === 'conversationOnly' && inConversation)
  const mailTypography = `${authoritative?.appearance.mailFont ?? ''}:${authoritative?.appearance.mailFontSize ?? MAIL_FONT_SIZE_DEFAULT}`
  // Keep `Reader` mounted across `policy`, `dark`, `forceLight`, `reloadVersion`,
  // `detect`, `foldQuotedReplies`, `inConversation`, and `mailTypography` updates so in-place
  // transitions double-buffer instead of tearing down active iframes or
  // resetting translation state.
  return <Reader key={`${emailId}:${version}`} client={client} emailId={emailId}
    generation={`${version}:${reloadVersion}:${detect}:${foldQuotedReplies}:${inConversation ? 1 : 0}:${mailTypography}`}
    foldQuotedReplies={foldQuotedReplies}
    inConversation={inConversation}
    senderAddress={senderAddress} senderTrusted={senderTrusted} securitySettings={securitySettings}
    policy={policy} dark={dark} forceLight={forceLight}
    hasRemoteImages={hasRemoteImages} sparseText={sparseText} autoHeight={autoHeight} immediateSkeleton={immediateSkeleton} banner={banner} translated={translated}
    onDocumentActions={onDocumentActions} onActionItemClick={onActionItemClick} onHeightChange={onHeightChange} onFocus={onFocus} onMailto={onMailto}
    onReload={() => setVersion((value) => value + 1)} />
}

function Reader({ client, emailId, generation, foldQuotedReplies, inConversation, senderAddress, senderTrusted, securitySettings, policy, dark, forceLight, hasRemoteImages, sparseText, autoHeight, immediateSkeleton, banner, translated, onDocumentActions, onActionItemClick, onHeightChange, onFocus, onMailto, onReload }: {
  client: MailxClient; emailId: string; senderAddress: string | null; senderTrusted: boolean; securitySettings?: SecuritySettings; policy: RemoteImagePolicy; dark: boolean; forceLight: boolean; hasRemoteImages: boolean; sparseText: boolean; autoHeight: boolean; immediateSkeleton: boolean; banner: ReactNode
  /** Changes on an explicit reload or a body downloaded again; documents of an older generation are never reused. */
  generation: string
  /** Whether trailing quoted replies are folded in the rendered document. */
  foldQuotedReplies: boolean
  /** Whether this reader is rendering inside Conversation view. */
  inConversation: boolean
  translated: BodyTranslation | null
  onDocumentActions?: (items: DetectedActionItem[]) => void
  onActionItemClick?: (item: DetectedActionItem) => void
  onHeightChange?: (height: number) => void
  onFocus?: () => void
  onMailto?: (mailtoUrl: string) => void
  onReload: () => void
}) {
  useTranslation()
  const headerSlot = useContext(ImageDetailsSlot)
  const [granted, setGranted] = useState(false)
  const grantImages = useCallback(() => {
    rememberSessionImageGrant(client, emailId)
    setGranted(true)
  }, [client, emailId])
  const [dismissed, setDismissed] = useState(false)
  const [legacyRuntime, setLegacyRuntime] = useState<{ detected: boolean; version: string | null }>({
    detected: false,
    version: null,
  })
  const [legacyNoticeDismissed, setLegacyNoticeDismissed] = useState(() => isLegacyWebviewNoticeDismissed())
  useEffect(() => {
    const sync = () => setLegacyNoticeDismissed(isLegacyWebviewNoticeDismissed())
    const stop = subscribeLegacyWebviewNotice(sync)
    sync()
    return stop
  }, [])
  const handleLegacyRuntimeDetected = useCallback((version: string | null) => {
    setLegacyRuntime((current) => {
      if (current.detected && (current.version || !version)) return current
      return { detected: true, version }
    })
  }, [])
  const update = useUpdateSecurityImmediate(client)
  // The translated document is prepared the first time it is shown, then kept alongside the original.
  const translationKey = translated ? `${translated.target}:${translated.version}` : null
  const [mountedKey, setMountedKey] = useState<string | null>(null)
  const [failedKey, setFailedKey] = useState<string | null>(null)
  const [originalReady, setOriginalReady] = useState(false)
  const [translatedReadyKey, setTranslatedReadyKey] = useState<string | null>(null)
  const [translatedHasPainted, setTranslatedHasPainted] = useState(false)
  if (translated?.showing && mountedKey !== translationKey) setMountedKey(translationKey)
  const translationMounted = translated !== null && mountedKey === translationKey && failedKey !== translationKey
  const wantTranslated = translationMounted && translated.showing
  const translatedVisuallyReady = translatedReadyKey === translationKey || translatedHasPainted
  // Hold the already-painted original on screen while the first translated frame
  // prepares, loads, and measures height, preventing a 140px blank/mask flash.
  const holdingOriginal = wantTranslated && !translatedVisuallyReady && originalReady
  const showTranslated = wantTranslated && !holdingOriginal
  const comparing = showTranslated && Boolean(translated.comparing)
  const comparisonLayout: TranslationComparisonLayout = translated?.comparisonLayout ?? 'inline'
  const comparisonStyle: TranslationComparisonStyle = translated?.comparisonStyle ?? 'quote'
  const stackCompare = autoHeight && comparing && comparisonLayout === 'stacked'
  const inlineBilingualStyle: TranslationComparisonStyle | undefined = wantTranslated && Boolean(translated?.comparing) && comparisonLayout === 'inline'
    ? comparisonStyle
    : undefined
  const showOriginal = !showTranslated || stackCompare
  const prevWantTranslatedRef = useRef(wantTranslated)
  useLayoutEffect(() => {
    if (prevWantTranslatedRef.current !== wantTranslated) {
      prevWantTranslatedRef.current = wantTranslated
      dismissAllBodyMenus()
    }
  }, [wantTranslated])
  const handleTranslatedReadyChange = useCallback((ready: boolean) => {
    if (ready && translationKey) {
      setTranslatedReadyKey(translationKey)
      setTranslatedHasPainted(true)
    } else if (!ready) {
      setTranslatedReadyKey(null)
      setTranslatedHasPainted(false)
    }
  }, [translationKey])
  const documentStack = useRef<HTMLDivElement>(null)
  const measureStack = stackCompare && Boolean(onHeightChange)
  const wasComparing = useRef(false)
  const reportStackHeight = useEffectEvent((height: number) => {
    if (height > 0) onHeightChange?.(height)
  })
  // A conversation card needs the height of both visible documents, not whichever reports last.
  useLayoutEffect(() => {
    const stack = documentStack.current
    const previouslyMeasured = wasComparing.current
    wasComparing.current = measureStack
    if ((!measureStack && !previouslyMeasured) || !stack || typeof ResizeObserver !== 'function') return
    const measure = () => reportStackHeight(stack.offsetHeight)
    measure()
    if (!measureStack) return
    const observer = new ResizeObserver(measure)
    observer.observe(stack)
    return () => observer.disconnect()
  }, [measureStack])
  const reportIndividualHeight = !stackCompare || typeof ResizeObserver !== 'function'
  const allowImages = policy === 'automatic' || (policy === 'ask' && (senderTrusted || granted))
  // Only expose persistent trust actions when authoritative settings were loaded;
  // a settings read error must never overwrite previously saved preferences.
  const canPersistTrust = Boolean(securitySettings)
  const trustTargets = securitySettings ? parseSenderTrustTargets(senderAddress) : null
  const trustSender = () => {
    if (!securitySettings || !trustTargets || update.isPending) return
    const existing = securitySettings.trustedImageSenders ?? []
    const next = existing.some((entry) => entry.trim().toLowerCase() === trustTargets.address)
      ? existing
      : [...existing, trustTargets.address]
    update.mutate({ trustedImageSenders: next })
  }
  const trustDomain = () => {
    if (!securitySettings || !trustTargets || update.isPending) return
    const existing = securitySettings.trustedImageDomains ?? []
    const next = existing.some((entry) => entry.trim().replace(/^@/, '').toLowerCase() === trustTargets.domain)
      ? existing
      : [...existing, trustTargets.domain]
    update.mutate({ trustedImageDomains: next })
  }
  const trustAll = () => {
    if (!securitySettings || update.isPending) return
    update.mutate({ remoteImages: 'automatic' })
  }
  const showRemoteImageControl = policy === 'ask' && !senderTrusted && hasRemoteImages && !granted && !dismissed
  const remoteImagePill = showRemoteImageControl ? (
    <div
      role="group"
      aria-label={t('mail:remoteImagesNotice')}
      className="inline-flex h-6 shrink-0 items-center overflow-hidden rounded-full bg-muted/80 text-xs ring-1 ring-border/50 dark:bg-white/[0.07] dark:ring-white/[0.1]"
    >
      <button
        type="button"
        onClick={(event) => {
          event.stopPropagation()
          grantImages()
        }}
        disabled={update.isPending}
        title={t('mail:containsRemoteImages')}
        className="inline-flex h-full items-center gap-1 pr-1.5 pl-2 text-foreground/90 transition-colors hover:bg-foreground/6 focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none disabled:opacity-50"
      >
        <HugeiconsIcon icon={Image01Icon} className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
        <span className="whitespace-nowrap">{update.isPending ? t('mail:savingEllipsis') : t('mail:loadImages')}</span>
      </button>
      {canPersistTrust && (
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <button
                type="button"
                onClick={(event) => event.stopPropagation()}
                aria-label={t('mail:moreImageLoadOptions')}
                disabled={update.isPending}
                className="inline-flex h-full w-5 items-center justify-center text-muted-foreground transition-colors hover:bg-foreground/6 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none disabled:opacity-50"
              />
            }
          >
            <HugeiconsIcon icon={ArrowDown01Icon} className="size-3" aria-hidden="true" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="min-w-52">
            {trustTargets && (
              <>
                <DropdownMenuItem onClick={trustSender}>
                  {t('mail:alwaysAllowImagesFromSender', { sender: trustTargets.address })}
                </DropdownMenuItem>
                <DropdownMenuItem onClick={trustDomain}>
                  {t('mail:alwaysAllowImagesFromDomain', { domain: trustTargets.domain })}
                </DropdownMenuItem>
                <DropdownMenuSeparator />
              </>
            )}
            <DropdownMenuItem onClick={trustAll}>
              {t('mail:alwaysAllowAllImages')}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      )}
      <button
        type="button"
        onClick={(event) => {
          event.stopPropagation()
          setDismissed(true)
        }}
        aria-label={t('mail:closeRemoteImagesNotice')}
        className="inline-flex h-full w-5 items-center justify-center text-muted-foreground transition-colors hover:bg-foreground/6 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
      >
        <HugeiconsIcon icon={Cancel01Icon} className="size-3" aria-hidden="true" />
      </button>
    </div>
  ) : null

  const effectiveDark = dark && !forceLight
  const [paintedDark, setPaintedDark] = useState(effectiveDark)
  if (!originalReady && !translatedHasPainted && paintedDark !== effectiveDark) {
    setPaintedDark(effectiveDark)
  }
  const lightOverrideFrame = dark && !paintedDark
  const originalClass = autoHeight
    ? cn('flex flex-col', !showOriginal ? 'pointer-events-none invisible absolute inset-x-0 top-0' : 'relative w-full')
    : cn('col-start-1 row-start-1 flex min-h-0 flex-col', showTranslated && 'invisible')
  const translatedClass = autoHeight
    ? cn('flex flex-col', !showTranslated ? 'pointer-events-none invisible absolute inset-x-0 top-0' : 'relative w-full', stackCompare && comparisonStyle === 'tint' && 'rounded-md bg-primary/[0.05]')
    : cn('col-start-1 row-start-1 flex min-h-0 flex-col', !showTranslated && 'invisible')
  const chromePad = autoHeight ? 'px-4' : undefined
  return <div className={cn('flex flex-col gap-2', !autoHeight && 'min-h-0 flex-1')}>
    {remoteImagePill && headerSlot && createPortal(remoteImagePill, headerSlot)}
    {banner && <div className={chromePad}>{banner}</div>}
    {legacyRuntime.detected && !legacyNoticeDismissed && (
      <div className={chromePad}>
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/65 px-2.5 py-1.5 text-xs text-muted-foreground ring-1 ring-border/40 dark:bg-white/[0.05] dark:ring-white/[0.08]"
        >
          <span className="min-w-0 flex-1">
            {legacyRuntime.version
              ? t('mail:legacyWebviewNotice', { version: legacyRuntime.version })
              : t('mail:legacyWebviewNoticeGeneric')}
          </span>
          <div className="flex shrink-0 items-center gap-1">
            <button
              type="button"
              onClick={() => { void client.openExternalLink(WEBVIEW2_DOWNLOAD_URL).catch(() => undefined) }}
              className="rounded px-2 py-0.5 font-medium text-foreground/90 transition-colors hover:bg-foreground/8 focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
            >
              {t('mail:legacyWebviewUpdate')}
            </button>
            <button
              type="button"
              onClick={dismissLegacyWebviewNotice}
              aria-label={t('mail:closeLegacyWebviewNotice')}
              className="inline-flex size-5 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-foreground/8 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
            >
              <HugeiconsIcon icon={Cancel01Icon} className="size-3" aria-hidden="true" />
            </button>
          </div>
        </div>
      </div>
    )}
    {remoteImagePill && !headerSlot && (
      <div className={cn(chromePad, 'flex items-center')}>
        {remoteImagePill}
      </div>
    )}
    {update.isError && !dismissed && !granted && !senderTrusted && (
      <div className={chromePad}>
        <ErrorNotice message={t('mail:settingsSaveFailed')} detail={errorDetail(update.error)} />
      </div>
    )}
    {/* Both documents stay mounted so switching is instant; in auto-height mode the hidden variant sits out-of-flow so it never stretches the card. */}
    <div ref={documentStack} className={cn(stackCompare && 'flex flex-col gap-4', autoHeight ? 'relative' : 'grid min-h-0 flex-1 grid-rows-[minmax(0,1fr)]', lightOverrideFrame && (autoHeight ? 'mx-3 overflow-hidden rounded-lg bg-white' : 'overflow-hidden rounded-lg bg-white'))}>
      {translationMounted && <div className={translatedClass} data-compare-style={stackCompare ? comparisonStyle : undefined} inert={!showTranslated}>
        {stackCompare && (comparisonStyle === 'quote' || comparisonStyle === 'dashed') && (
          <span
            aria-hidden="true"
            data-testid="translation-compare-rail"
            className={cn(
              'pointer-events-none absolute inset-y-2 left-1.5 z-10',
              comparisonStyle === 'quote' ? 'w-0.5 rounded-full bg-primary/45' : 'border-l-2 border-dashed border-primary/45',
            )}
          />
        )}
        {DevelopmentBody ? <Suspense fallback={<BodySkeleton />}><DevelopmentBody translated bilingualStyle={inlineBilingualStyle} autoHeight={autoHeight} onHeightChange={showTranslated && reportIndividualHeight ? onHeightChange : undefined} onFocus={onFocus} /></Suspense> :
          <BodySession client={client} emailId={emailId} generation={`${generation}:tr:${translated.version}`} foldQuotedReplies={foldQuotedReplies} inConversation={inConversation} allowImages={allowImages} hasRemoteImages={hasRemoteImages} sparseText={sparseText}
            canGrantRemoteImages={policy === 'ask' && !senderTrusted && hasRemoteImages && !granted}
            onGrantRemoteImages={grantImages}
            onLegacyRuntimeDetected={handleLegacyRuntimeDetected}
            onReadyChange={handleTranslatedReadyChange}
            onThemePainted={showTranslated ? setPaintedDark : undefined}
            dark={effectiveDark} autoHeight={autoHeight} showing={showTranslated} translation={translated.target} bilingualStyle={inlineBilingualStyle} title={t('mail:htmlBodyTranslated')} onActionItemClick={onActionItemClick} onHeightChange={showTranslated && reportIndividualHeight ? onHeightChange : undefined} onFocus={onFocus} onMailto={onMailto} onReload={onReload}
            onPrepareFailed={(failure) => { setFailedKey(translationKey); translated.onFailed(failure) }} />}
      </div>}
      <div className={originalClass} inert={!showOriginal}>
        <ImageDetailsSlot.Provider value={stackCompare ? null : headerSlot}>
          {DevelopmentBody ? <Suspense fallback={<BodySkeleton />}><DevelopmentBody autoHeight={autoHeight} onHeightChange={showOriginal && reportIndividualHeight ? onHeightChange : undefined} onFocus={onFocus} /></Suspense> :
            <BodySession client={client} emailId={emailId} generation={generation} foldQuotedReplies={foldQuotedReplies} inConversation={inConversation} allowImages={allowImages} hasRemoteImages={hasRemoteImages} sparseText={sparseText}
              canGrantRemoteImages={policy === 'ask' && !senderTrusted && hasRemoteImages && !granted}
              onGrantRemoteImages={grantImages}
              onLegacyRuntimeDetected={handleLegacyRuntimeDetected}
              onReadyChange={setOriginalReady}
              onThemePainted={showOriginal ? setPaintedDark : undefined}
              showing={showOriginal} dark={effectiveDark} autoHeight={autoHeight} immediateSkeleton={immediateSkeleton && !granted} onDocumentActions={onDocumentActions} onActionItemClick={onActionItemClick} onHeightChange={showOriginal && reportIndividualHeight ? onHeightChange : undefined} onFocus={onFocus} onMailto={onMailto} onReload={onReload} />}
        </ImageDetailsSlot.Provider>
      </div>
    </div>
  </div>
}

type BodySessionProps = {
  client: MailxClient; emailId: string; allowImages?: boolean; hasRemoteImages?: boolean; sparseText?: boolean; canGrantRemoteImages?: boolean; onGrantRemoteImages?: () => void; onLegacyRuntimeDetected?: (version: string | null) => void; dark: boolean; autoHeight?: boolean; immediateSkeleton?: boolean; draftRevision?: number
  /** The decrypted HTML of an OpenPGP message, held in memory by the host; never remote images, translation or action items. */
  openpgp?: boolean
  /** Target language of the translated variant of the email body; the original when absent. */
  translation?: string
  /**
   * The reader's document generation. A received message's document that was
   * shown successfully stays reusable for a short while after this session
   * ends, but only for a session of the same generation and variant.
   */
  generation?: string
  /** Whether trailing quoted replies are folded in the rendered document (separates auto-height cache entries). */
  foldQuotedReplies?: boolean
  /** Whether this session is rendered inside Conversation view (passed as a document presentation hint). */
  inConversation?: boolean
  /** Inline bilingual comparison style; only present when comparing in inline mode. */
  bilingualStyle?: TranslationComparisonStyle
  showing?: boolean
  title?: string
  /** Called when the document could not be prepared (the failure also shows in place). */
  onPrepareFailed?: (failure: ClientFailure) => void
  onDocumentActions?: (items: DetectedActionItem[]) => void
  onActionItemClick?: (item: DetectedActionItem) => void
  onHeightChange?: (height: number) => void
  onFocus?: () => void
  onMailto?: (mailtoUrl: string) => void
  /** Reports whether this frame has a visually ready document (loaded, plus measured in auto-height mode). */
  onReadyChange?: (ready: boolean) => void
  /** Reports the dark/light scheme once the iframe actually loads it, keeping outer wrappers in sync. */
  onThemePainted?: (dark: boolean) => void
  onReload: () => void
}

type OutgoingFrame = {
  token: string
  src: string
  dark: boolean
  height: number
}

/** The host binds this read-only session to either a saved draft revision or an email. */
export function BodySession(props: BodySessionProps) {
  // WebAuthGate provides the full session. Rotating it revokes even a loaded document's links.
  const csrfToken = useContext(WebInstanceSecurityContext)?.csrfToken ?? undefined
  const [session, setSession] = useState({ csrfToken, version: 0 })
  if (session.csrfToken !== csrfToken) {
    setSession({ csrfToken, version: session.version + 1 })
  }
  return <BodyFrame key={session.version} {...props} csrfToken={csrfToken} />
}

function BodyFrame({
  client, emailId, csrfToken, generation = '', foldQuotedReplies = true, inConversation = false, allowImages = false, hasRemoteImages = false, sparseText = false,
  canGrantRemoteImages = false, onGrantRemoteImages, onLegacyRuntimeDetected, showing = true, dark,
  autoHeight = false, immediateSkeleton = false, draftRevision, openpgp = false, translation, bilingualStyle, title,
  onPrepareFailed, onDocumentActions, onActionItemClick, onHeightChange, onFocus, onMailto, onReadyChange, onThemePainted, onReload,
}: BodySessionProps & { csrfToken?: string }) {
  useTranslation()
  const effectiveAutoHeight = autoHeight && bodyAutoSizeEnabled()
  const fallbackCapped = autoHeight && !effectiveAutoHeight
  const [documentToken, setDocumentToken] = useState<string | null>(null)
  const [outgoingFrame, setOutgoingFrame] = useState<OutgoingFrame | null>(null)
  const [hasPainted, setHasPainted] = useState(false)
  const [paintedDark, setPaintedDark] = useState(dark)
  const [error, setError] = useState<{ operation: 'prepare' | 'link' | 'images'; cause: ClientFailure } | null>(null)
  const [imageStatuses, setImageStatuses] = useState<RemoteImageStatus[]>([])
  const [imagesSettled, setImagesSettled] = useState(false)
  const [inspection, setInspection] = useState(0)
  const observation = useRef<{ token: string; inspection: number; deadline: number } | null>(null)
  const [frameReady, setFrameReady] = useState(false)
  const [retrying, setRetrying] = useState(false)
  const [cooldown, setCooldown] = useState(false)
  // A new attempt prepares a fresh document when the frame showed an error page
  // instead of the body; the first such failure is retried without asking.
  const [attempt, setAttempt] = useState(0)
  const [frameFailed, setFrameFailed] = useState(false)
  const retriedFrame = useRef(false)
  const retriedPrepare = useRef(false)
  const currentToken = useRef<string | null>(null)
  // When the current document was issued, and the one the host confirmed it
  // served: only a confirmed document is kept for reuse after this session ends.
  const issuedAt = useRef(0)
  const deliveredToken = useRef<string | null>(null)
  const deliveryCheck = useRef(0)
  const reuseKey = draftRevision === undefined && !openpgp ? bodyTokenKey(emailId, allowImages, translation, generation) : null
  const loaded = useRef(false)
  const domReady = useRef(false)
  const active = useRef(false)
  const showingRef = useRef(showing)
  const linkRequestSeq = useRef(0)
  const containerRef = useRef<HTMLDivElement | null>(null)
  const iframeRef = useRef<HTMLIFrameElement | null>(null)
  const guardRef = useRef(createHeightGuard())
  const heightKey = bodyHeightCacheKey(emailId, translation, bilingualStyle, foldQuotedReplies)
  const [cachedInitialHeight] = useState<number | null>(() => (effectiveAutoHeight ? getCachedBodyHeight(client, heightKey) : null))
  const [measuredHeight, setMeasuredHeight] = useState<number | null>(cachedInitialHeight)
  const [tokenMeasured, setTokenMeasured] = useState(() => cachedInitialHeight !== null)
  const [heightClamped, setHeightClamped] = useState(false)
  const [heightTimedOut, setHeightTimedOut] = useState(false)
  const [contextMenu, setContextMenu] = useState<ActiveBodyContextMenu | null>(null)
  const [documentActionItems, setDocumentActionItems] = useState<DetectedActionItem[]>([])
  const [imageGallery, setImageGallery] = useState<{ items: (LightboxImageItem & { raw: BodyImageGalleryItem })[]; initialIndex: number } | null>(null)
  const menuSeq = useRef(0)
  const hydrateModeRef = useRef(false)
  const legacyVersionRef = useRef<string | undefined>(undefined)
  const loadGenRef = useRef(0)
  const attemptedSlotsRef = useRef(new Set<number>())
  const probedSubresourceGenRef = useRef<number | null>(null)
  const hydrationQueueRef = useRef<BodyHydrateSlot[]>([])
  const hydrationInFlightRef = useRef(0)
  const hydrationGenRef = useRef<{ loadGen: number; running: number; sawRemote: boolean }>({
    loadGen: 0,
    running: 0,
    sawRemote: false,
  })
  if (!hasPainted && !frameReady && outgoingFrame === null && paintedDark !== dark) {
    setPaintedDark(dark)
  }
  const [prevShowing, setPrevShowing] = useState(showing)
  if (prevShowing !== showing) {
    setPrevShowing(showing)
    if (!showing && contextMenu !== null) setContextMenu(null)
    if (!showing && imageGallery !== null) setImageGallery(null)
  }
  const [prevBilingualStyle, setPrevBilingualStyle] = useState(bilingualStyle)
  if (prevBilingualStyle !== bilingualStyle) {
    setPrevBilingualStyle(bilingualStyle)
    setFrameReady(false)
    setDocumentActionItems([])
    const cached = effectiveAutoHeight ? getCachedBodyHeight(client, heightKey) : null
    setTokenMeasured(cached !== null)
    if (cached !== null) setMeasuredHeight(cached)
    setHeightClamped(false)
    setHeightTimedOut(false)
  }
  const activeSrc = documentToken
    ? bodyDocumentUrl(emailId, documentToken, { dark, autoSize: effectiveAutoHeight, bilingualStyle, inConversation })
    : ''
  const autoHeightPx = measuredHeight ?? (heightTimedOut ? FALLBACK_AUTO_HEIGHT : 140)
  const outgoingFrameRef = useRef<OutgoingFrame | null>(null)
  const renderedFrameRef = useRef<{
    token: string | null
    src: string
    dark: boolean
    height: number
    ready: boolean
    heightKey: string
    tokenMeasured: boolean
    heightTimedOut: boolean
  }>({
    token: documentToken,
    src: activeSrc,
    dark: paintedDark,
    height: autoHeightPx,
    ready: frameReady,
    heightKey,
    tokenMeasured,
    heightTimedOut,
  })
  useLayoutEffect(() => {
    showingRef.current = showing
    outgoingFrameRef.current = outgoingFrame
    renderedFrameRef.current = {
      token: documentToken,
      src: activeSrc,
      dark: paintedDark,
      height: autoHeightPx,
      ready: frameReady,
      heightKey,
      tokenMeasured,
      heightTimedOut,
    }
  })
  useLayoutEffect(() => {
    // Switching light/dark scheme or bilingual comparison style on the same document
    // reloads the iframe URL without re-calling prepareBody; allow that reload without
    // triggering onReload(), and reset the height guard + hydration slots for fresh load.
    loaded.current = false
    domReady.current = false
    guardRef.current.reset()
    loadGenRef.current += 1
    attemptedSlotsRef.current.clear()
    probedSubresourceGenRef.current = null
    hydrationQueueRef.current = []
    hydrationGenRef.current = { loadGen: loadGenRef.current, running: 0, sawRemote: false }
  }, [dark, bilingualStyle, documentToken])
  const handleLegacyRuntime = useEffectEvent((version: string | null) => {
    onLegacyRuntimeDetected?.(version)
  })
  const refreshRemoteImageStatus = useEffectEvent((token: string, loadGen: number) => {
    if (!allowImages || !hasRemoteImages) return
    void client.imageStatus(emailId, token).then(
      (statuses) => {
        if (!active.current || currentToken.current !== token || loadGenRef.current !== loadGen) return
        setImageStatuses(statuses)
        if (!statuses.some((status) => status.loading)) setImagesSettled(true)
      },
      () => undefined,
    )
  })
  const pumpHydration = useEffectEvent(() => {
    function drain() {
      const token = currentToken.current
      const hydrate = client.hydrateBodyImage
      if (!active.current || !token || !hydrate) return
      const genState = hydrationGenRef.current
      while (hydrationInFlightRef.current < HYDRATION_CONCURRENCY && hydrationQueueRef.current.length > 0) {
        const next = hydrationQueueRef.current.shift()
        if (!next) break
        hydrationInFlightRef.current += 1
        genState.running += 1
        if (next.source.kind === 'remote') genState.sawRemote = true
        void hydrate({ emailId, documentToken: token, source: next.source }).then(
          (hydrated) => {
            if (!active.current || currentToken.current !== token || loadGenRef.current !== genState.loadGen) return
            postBodyHydrateImage(iframeRef.current?.contentWindow, next.slotId, hydrated.dataUrl)
          },
          () => undefined,
        ).finally(() => {
          hydrationInFlightRef.current = Math.max(0, hydrationInFlightRef.current - 1)
          genState.running = Math.max(0, genState.running - 1)
          if (
            active.current
            && currentToken.current === token
            && loadGenRef.current === genState.loadGen
            && genState.running === 0
            && hydrationQueueRef.current.length === 0
            && genState.sawRemote
          ) {
            genState.sawRemote = false
            refreshRemoteImageStatus(token, genState.loadGen)
          }
          if (active.current && hydrationQueueRef.current.length > 0) {
            drain()
          }
        })
      }
    }
    drain()
  })
  const enqueueHydrationSlots = useEffectEvent((slots: BodyHydrateSlot[]) => {
    const token = currentToken.current
    if (!active.current || !token || !client.hydrateBodyImage || slots.length === 0) return
    let added = 0
    for (const slot of slots) {
      if (attemptedSlotsRef.current.has(slot.slotId)) continue
      attemptedSlotsRef.current.add(slot.slotId)
      hydrationQueueRef.current.push(slot)
      added += 1
    }
    if (added > 0) pumpHydration()
  })
  const handleHydrateSlots = useEffectEvent((slots: BodyHydrateSlot[]) => {
    if (!hydrateModeRef.current) return
    enqueueHydrationSlots(slots)
  })
  const handleSubresourceError = useEffectEvent((slot: BodyHydrateSlot) => {
    const token = currentToken.current
    if (!active.current || !token || !client.hydrateBodyImage) return
    if (hydrateModeRef.current) {
      enqueueHydrationSlots([slot])
      return
    }
    const probe = client.bodySubresourceStatus
    const loadGen = loadGenRef.current
    if (!probe || probedSubresourceGenRef.current === loadGen) return
    probedSubresourceGenRef.current = loadGen
    void probe(emailId, token).then(
      (status) => {
        if (!active.current || currentToken.current !== token || loadGenRef.current !== loadGen) return
        if (status.hydrateImages || (status.reactiveFallbackAllowed && status.boundImageSlots > 0 && status.subresourceHits === 0)) {
          hydrateModeRef.current = true
          legacyVersionRef.current = status.legacyWebviewVersion
          handleLegacyRuntime(status.legacyWebviewVersion ?? null)
          enqueueHydrationSlots([slot])
          postBodyCollectImages(iframeRef.current?.contentWindow)
        }
      },
      () => undefined,
    )
  })
  const handleHeightChange = useEffectEvent((height: number) => {
    onHeightChange?.(height)
  })
  const handleFrameFocus = useEffectEvent(() => {
    onFocus?.()
  })
  const handleActionClick = useEffectEvent((item: DetectedActionItem) => {
    onActionItemClick?.(item)
  })
  const handleMailto = useEffectEvent((mailtoUrl: string) => {
    onMailto?.(mailtoUrl)
  })
  const notifyReadyChange = useEffectEvent((ready: boolean) => {
    onReadyChange?.(ready)
  })
  const notifyThemePainted = useEffectEvent((isDark: boolean) => {
    onThemePainted?.(isDark)
  })
  const dismissContextMenu = useCallback(() => {
    menuSeq.current += 1
    setContextMenu(null)
  }, [])
  const openLightboxForItems = useCallback((rawItems: BodyImageGalleryItem[], initialIndex: number) => {
    const token = currentToken.current
    if (!active.current || !showing || document.visibilityState === 'hidden' || !token || !client.bodyImagePreview || rawItems.length === 0) return
    dismissContextMenu()
    const canSave = Boolean(client.saveBodyImage)
    const items = rawItems.map((raw, idx) => ({
      id: `${token}:${idx}:${raw.source.kind}:${'cid' in raw.source ? raw.source.cid : raw.source.index}`,
      label: raw.alt || t('mail:imagePreviewTitle'),
      canSave,
      raw,
    }))
    setImageGallery({ items, initialIndex: Math.min(Math.max(initialIndex, 0), items.length - 1) })
  }, [client.bodyImagePreview, client.saveBodyImage, dismissContextMenu, showing])
  const handleImageOpen = useEffectEvent((payload: BodyImageOpenPayload) => {
    if (!active.current || !showing || document.visibilityState === 'hidden' || !currentToken.current) return
    domReady.current = true
    openLightboxForItems(payload.items, payload.activeIndex)
  })
  const loadBodyImageBytes = useCallback(async (item: LightboxImageItem & { raw: BodyImageGalleryItem }) => {
    const token = currentToken.current
    if (!token || !client.bodyImagePreview) throw new Error('unavailable')
    return client.bodyImagePreview({ emailId, documentToken: token, source: item.raw.source })
  }, [client, emailId])
  const saveBodyImageSource = useCallback(async (source: BodyImageGalleryItem['source'], token: string) => {
    if (!client.saveBodyImage) return
    try {
      const outcome = await client.saveBodyImage({ emailId, documentToken: token, source })
      if (outcome.status === 'saved') {
        const revealToken = outcome.revealToken
        toast.success(t('mail:bodyImageSaved'), {
          action: revealToken
            ? {
                label: t('mail:showInFolder'),
                onClick: () => { void client.revealSavedAttachment(revealToken).catch(() => undefined) },
              }
            : undefined,
        })
      }
    } catch (failure: unknown) {
      if (active.current && currentToken.current === token) {
        toast.error(t('mail:saveBodyImageFailed'), { description: errorDetail(clientFailure(failure)) })
      }
    }
  }, [client, emailId])
  const saveLightboxImage = useCallback(async (item: LightboxImageItem & { raw: BodyImageGalleryItem }) => {
    const token = currentToken.current
    if (!token) return
    await saveBodyImageSource(item.raw.source, token)
  }, [saveBodyImageSource])
  // The dialog opens only after the message was read, so a double click must
  // not ask for a second one.
  const savingOriginal = useRef(false)
  const handleImageSave = useEffectEvent((source: EmbeddedBodyImageSource) => {
    const token = currentToken.current
    if (!active.current || !showing || document.visibilityState === 'hidden' || !token || savingOriginal.current) return
    domReady.current = true
    dismissContextMenu()
    savingOriginal.current = true
    void saveBodyImageSource(source, token).finally(() => { savingOriginal.current = false })
  })
  const handleDismissMenu = useEffectEvent(() => {
    dismissContextMenu()
  })
  const handleLinkClick = useEffectEvent((link: BodyContextMenuLink) => {
    const token = currentToken.current
    if (!active.current || !showing || document.visibilityState === 'hidden' || !token) return
    domReady.current = true
    if (link.kind === 'link') {
      if (!client.openContextLink) return
      const seq = ++linkRequestSeq.current
      const isCurrent = () => active.current && currentToken.current === token && linkRequestSeq.current === seq
      void client.openContextLink({ emailId, index: link.index, documentToken: token }).then(
        (outcome) => {
          if (isCurrent()) {
            setError((current) => current?.operation === 'link' ? null : current)
            if (outcome?.mailto) handleMailto(outcome.mailto)
          }
        },
        (failure: unknown) => {
          if (isCurrent()) setError({ operation: 'link', cause: clientFailure(failure) })
        },
      )
      return
    }
    if (draftRevision !== undefined || openpgp || !onActionItemClick) return
    const existing = documentActionItems[link.index]
    if (existing) {
      handleActionClick(existing)
      return
    }
    void client.listDocumentActions(emailId, token).then(
      (listed) => {
        if (!active.current || currentToken.current !== token) return
        setDocumentActionItems(listed.items)
        if (translation === undefined) onDocumentActions?.(listed.items)
        const matched = listed.items[link.index]
        if (matched && showingRef.current && document.visibilityState !== 'hidden') {
          handleActionClick(matched)
        }
      },
      () => undefined,
    )
  })
  const handleContextMenu = useEffectEvent((payload: BodyContextMenuPayload) => {
    const token = currentToken.current
    if (!active.current || !showing || document.visibilityState === 'hidden' || !token) return
    domReady.current = true
    const rect = iframeRef.current?.getBoundingClientRect()
    const localX = rect && rect.width > 0 ? Math.min(Math.max(payload.x, 0), rect.width) : payload.x
    const localY = rect && rect.height > 0 ? Math.min(Math.max(payload.y, 0), rect.height) : payload.y
    const menuId = ++menuSeq.current
    setContextMenu({
      x: (rect?.left ?? 0) + localX,
      y: (rect?.top ?? 0) + localY,
      selection: payload.selection,
      link: payload.link ? { kind: payload.link.kind, linkKind: payload.link.kind === 'link' ? 'web' : undefined, index: payload.link.index } : null,
      image: payload.image,
      blockedRemoteIndex: payload.blockedRemoteIndex,
      openedAt: new Date(),
      documentToken: token,
    })
    if (payload.link?.kind === 'link' && client.linkKind) {
      const linkIndex = payload.link.index
      void client.linkKind({ emailId, index: linkIndex, documentToken: token }).then(
        (outcome) => {
          if (!outcome || !active.current || currentToken.current !== token || menuSeq.current !== menuId) return
          if (outcome.kind === 'mailto') {
            setContextMenu((current) => (
              current
                && current.documentToken === token
                && current.link?.kind === 'link'
                && current.link.index === linkIndex
                ? { ...current, link: { ...current.link, linkKind: 'mailto' } }
                : current
            ))
          }
        },
        () => undefined,
      )
    }
    if (
      payload.link?.kind === 'action'
      && documentActionItems.length === 0
      && draftRevision === undefined
      && !openpgp
      && onActionItemClick
    ) {
      void client.listDocumentActions(emailId, token).then(
        (listed) => {
          if (active.current && currentToken.current === token) {
            setDocumentActionItems(listed.items)
            if (translation === undefined) onDocumentActions?.(listed.items)
          }
        },
        () => undefined,
      )
    }
  })
  useEffect(() => {
    let live = true
    let retryTimer: ReturnType<typeof setTimeout> | undefined
    const release = (value: string) => { void client.releaseBody(emailId, value).catch(() => undefined) }
    active.current = true
    const seen = new Set<string>()
    const stop = client.onLinkRequest((event) => {
      if (!live || !active.current || !domReady.current || !showingRef.current || document.visibilityState === 'hidden' || event.emailId !== emailId ||
        event.documentToken !== currentToken.current || !event.requestId || seen.has(event.requestId) ||
        !Number.isSafeInteger(event.index) || event.index < 0 || !/^(https?:|mailto:)/i.test(event.url)) return
      seen.add(event.requestId)
      const { emailId: id, index, documentToken, requestId } = event
      const seq = ++linkRequestSeq.current
      const isCurrent = () => live && active.current && currentToken.current === documentToken && linkRequestSeq.current === seq
      void client.openLink({ emailId: id, index, documentToken, requestId }).then(
        (outcome) => {
          if (isCurrent()) {
            setError((current) => current?.operation === 'link' ? null : current)
            if (outcome?.mailto) handleMailto(outcome.mailto)
          }
        },
        (failure: unknown) => {
          if (isCurrent()) setError({ operation: 'link', cause: clientFailure(failure) })
        },
      )
    })
    const seenActions = new Set<string>()
    const stopAction = draftRevision === undefined && !openpgp
      ? client.onActionItemRequest((event) => {
          if (!live || !active.current || !domReady.current || !showingRef.current || document.visibilityState === 'hidden' || event.emailId !== emailId ||
            event.documentToken !== currentToken.current || !event.requestId || seenActions.has(event.requestId)) return
          seenActions.add(event.requestId)
          handleActionClick(event.item)
        })
      : () => undefined
    // Coming back to a message soon reuses the document its last session
    // showed. A retry never does: the last attempt failed.
    let reused = reuseKey !== null && attempt === 0 ? claimBodyToken(client, reuseKey, csrfToken) : null
    if (reused && (reused.token === outgoingFrameRef.current?.token || reused.token === renderedFrameRef.current.token)) {
      // The parked token is still mounted in the DOM (as the active or outgoing iframe);
      // reusing its React key/src would keep the existing DOM node without firing onLoad.
      release(reused.token)
      reused = null
    }
    if (reuseKey !== null && attempt > 0) dropBodyToken(client, reuseKey)
    const preparation = reused
      ? Promise.resolve({
          documentToken: reused.token,
          ...(reused.hydrateImages ? { hydrateImages: reused.hydrateImages } : {}),
          ...(reused.legacyWebviewVersion ? { legacyWebviewVersion: reused.legacyWebviewVersion } : {}),
        })
      : openpgp
      ? client.prepareOpenPgpBody(emailId)
      : draftRevision !== undefined
      ? client.prepareDraftBody(emailId, draftRevision)
      : translation === undefined ? client.prepareBody(emailId, allowImages) : client.prepareBody(emailId, allowImages, translation)
    void preparation.then((prepared) => {
      if (!live) {
        if (reused && reuseKey !== null) {
          parkBodyToken(client, reuseKey, emailId, reused.token, reused.issuedAt, {
            csrfToken,
            hydrateImages: reused.hydrateImages,
            legacyWebviewVersion: reused.legacyWebviewVersion,
          })
        } else release(prepared.documentToken)
        return
      }
      retriedPrepare.current = false
      if (attempt === 0) retriedFrame.current = false
      issuedAt.current = reused?.issuedAt ?? Date.now()
      // A reused document was served before; it stays reusable unless this reload fails.
      deliveredToken.current = reused ? reused.token : null
      hydrateModeRef.current = Boolean(prepared.hydrateImages)
      legacyVersionRef.current = prepared.legacyWebviewVersion
      if (prepared.hydrateImages) {
        handleLegacyRuntime(prepared.legacyWebviewVersion ?? null)
      }
      const prev = renderedFrameRef.current
      if (prev.token && prev.token !== prepared.documentToken && prev.ready && prev.src) {
        const nextOutgoing: OutgoingFrame = {
          token: prev.token,
          src: prev.src,
          dark: prev.dark,
          height: prev.height,
        }
        outgoingFrameRef.current = nextOutgoing
        setOutgoingFrame(nextOutgoing)
      }
      const nextCached = effectiveAutoHeight ? getCachedBodyHeight(client, prev.heightKey) : null
      loaded.current = false
      domReady.current = false
      setFrameReady(false)
      setFrameFailed(false)
      setError(null)
      setImageStatuses([])
      setImagesSettled(false)
      setDocumentActionItems([])
      setHeightClamped(false)
      setHeightTimedOut(false)
      setTokenMeasured(nextCached !== null)
      if (nextCached !== null) setMeasuredHeight(nextCached)
      currentToken.current = prepared.documentToken
      setDocumentToken(prepared.documentToken)
    }).catch((failure: unknown) => {
      if (!live) return
      if (draftRevision === undefined && !openpgp && translation === undefined && !retriedPrepare.current) {
        retriedPrepare.current = true
        retryTimer = setTimeout(() => {
          if (live) setAttempt((value) => value + 1)
        }, PREPARE_AUTO_RETRY_DELAY_MS)
        return
      }
      const cause = clientFailure(failure)
      outgoingFrameRef.current = null
      setOutgoingFrame(null)
      setDocumentToken(null)
      setError({ operation: 'prepare', cause })
      onPrepareFailed?.(cause)
    })
    return () => {
      live = false
      if (retryTimer !== undefined) clearTimeout(retryTimer)
      active.current = false
      hydrationQueueRef.current = []
      stop()
      stopAction()
      const token = currentToken.current
      if (token) {
        if (reuseKey !== null && deliveredToken.current === token) {
          parkBodyToken(client, reuseKey, emailId, token, issuedAt.current, {
            csrfToken,
            hydrateImages: hydrateModeRef.current,
            legacyWebviewVersion: legacyVersionRef.current,
          })
        } else release(token)
      }
      currentToken.current = null
      deliveredToken.current = null
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps -- the failure callback is only read when preparing fails
  }, [client, emailId, allowImages, draftRevision, openpgp, translation, reuseKey, attempt, csrfToken])

  const reloadFrame = () => {
    loaded.current = false
    domReady.current = false
    retriedPrepare.current = false
    guardRef.current.reset()
    outgoingFrameRef.current = null
    setOutgoingFrame(null)
    setHasPainted(false)
    setFrameReady(false)
    setFrameFailed(false)
    setMeasuredHeight(null)
    setTokenMeasured(false)
    setHeightClamped(false)
    setHeightTimedOut(false)
    dismissContextMenu()
    setDocumentActionItems([])
    setImageStatuses([])
    setImagesSettled(false)
    setDocumentToken(null)
    setError(null)
    setAttempt((value) => value + 1)
  }

  useLayoutEffect(() => {
    if (!documentToken) return
    if (effectiveAutoHeight) guardRef.current.reset()
    const source = bodyScriptsEnabled() ? iframeRef.current?.contentWindow : null
    const stopMessages = source
      ? registerBodyHeightListener(source, {
          gestureRect: () => iframeRef.current?.getBoundingClientRect(),
          onHeight: effectiveAutoHeight
            ? ({ height, clamped }) => {
                domReady.current = true
                const verdict = guardRef.current.accept(height)
                if (!verdict.accept) {
                  if (guardRef.current.isLocked()) {
                    setHeightClamped(true)
                    postBodyHeightAck(source, 'auto')
                  }
                  return
                }
                const allowInternalScroll = clamped || verdict.locked
                renderedFrameRef.current.tokenMeasured = true
                setMeasuredHeight(verdict.height)
                setTokenMeasured(true)
                rememberBodyHeight(client, heightKey, verdict.height)
                setHeightClamped(allowInternalScroll)
                if (loaded.current) {
                  setHasPainted(true)
                  outgoingFrameRef.current = null
                  setOutgoingFrame(null)
                }
                postBodyHeightAck(source, allowInternalScroll ? 'auto' : 'hidden')
              }
            : undefined,
          onFocus: effectiveAutoHeight ? () => { handleFrameFocus() } : undefined,
          onLinkClick: (link) => { handleLinkClick(link) },
          onContextMenu: (payload) => { handleContextMenu(payload) },
          onDismissMenu: () => { handleDismissMenu() },
          onImageOpen: (payload) => { handleImageOpen(payload) },
          onImageSave: (source) => { handleImageSave(source) },
          onHydrateSlots: (slots) => { handleHydrateSlots(slots) },
          onSubresourceError: (slot) => { handleSubresourceError(slot) },
        })
      : () => undefined
    const container = effectiveAutoHeight ? containerRef.current : null
    let observer: ResizeObserver | undefined
    if (container && typeof ResizeObserver === 'function') {
      let lastWidth = container.getBoundingClientRect().width
      observer = new ResizeObserver((entries) => {
        const nextWidth = entries[0]?.contentRect.width ?? container.getBoundingClientRect().width
        if (Math.abs(nextWidth - lastWidth) > 1) {
          const prevWidth = lastWidth
          lastWidth = nextWidth
          const wasLocked = guardRef.current.isLocked()
          guardRef.current.noteWidthChange(nextWidth, prevWidth)
          if (wasLocked && !guardRef.current.isLocked()) postBodyHeightProbe(iframeRef.current?.contentWindow)
        }
      })
      observer.observe(container)
    }
    return () => {
      stopMessages()
      observer?.disconnect()
      handleDismissMenu()
    }
  }, [client, effectiveAutoHeight, documentToken, heightKey, dark])

  const visibleContextMenu = showing && contextMenu && contextMenu.documentToken === documentToken ? contextMenu : null

  useLayoutEffect(() => {
    if (!visibleContextMenu) return
    const dismiss = () => dismissContextMenu()
    window.addEventListener('scroll', dismiss, true)
    window.addEventListener('resize', dismiss)
    return () => {
      window.removeEventListener('scroll', dismiss, true)
      window.removeEventListener('resize', dismiss)
    }
  }, [visibleContextMenu, dismissContextMenu])

  useEffect(() => {
    if (!effectiveAutoHeight || !frameReady || tokenMeasured || heightTimedOut || !documentToken) return
    const timer = setTimeout(() => {
      renderedFrameRef.current.heightTimedOut = true
      setHeightTimedOut(true)
      setHasPainted(true)
      outgoingFrameRef.current = null
      setOutgoingFrame(null)
    }, AUTOSIZE_TIMEOUT_MS)
    return () => clearTimeout(timer)
  }, [effectiveAutoHeight, frameReady, tokenMeasured, heightTimedOut, documentToken])

  const currentLoadSettled = Boolean(documentToken) && frameReady && (!effectiveAutoHeight || tokenMeasured || heightTimedOut)
  if (currentLoadSettled && (!hasPainted || outgoingFrame !== null)) {
    if (!hasPainted) setHasPainted(true)
    if (outgoingFrame !== null) setOutgoingFrame(null)
  }
  const visuallyReady = currentLoadSettled || hasPainted || outgoingFrame !== null

  useLayoutEffect(() => {
    notifyReadyChange(visuallyReady)
  }, [visuallyReady])
  useLayoutEffect(() => () => {
    notifyReadyChange(false)
  }, [])
  useLayoutEffect(() => {
    if (showing && hasPainted) notifyThemePainted(paintedDark)
  }, [showing, hasPainted, paintedDark])

  const settledHeight = effectiveAutoHeight
    ? measuredHeight ?? (heightTimedOut ? FALLBACK_AUTO_HEIGHT : null)
    : null

  useEffect(() => {
    if (showing && settledHeight !== null) {
      handleHeightChange(settledHeight)
    }
  }, [showing, settledHeight])

  const checkDelivery = (token: string) => {
    const ticket = ++deliveryCheck.current
    void client.bodyDelivered(emailId, token).catch(() => false).then((delivered) => {
      if (ticket !== deliveryCheck.current || !active.current || currentToken.current !== token) return
      deliveredToken.current = delivered ? token : null
      if (delivered) {
        retriedFrame.current = false
        return
      }
      if (retriedFrame.current) setFrameFailed(true)
      else { retriedFrame.current = true; reloadFrame() }
    })
  }

  // The Web session can survive a server restart, but document grants live
  // only in the issuing process. Keep a confirmed frame and its scroll position.
  const revalidate = useEffectEvent(() => {
    if (!active.current) return
    deliveredToken.current = null
    retriedFrame.current = false
    const token = currentToken.current
    if (token && loaded.current && !frameFailed) checkDelivery(token)
    else reloadFrame()
  })
  useEffect(() => client.onResync(() => revalidate()), [client])

  useEffect(() => {
    if (!cooldown) return
    const timer = setTimeout(() => setCooldown(false), 2000)
    return () => clearTimeout(timer)
  }, [cooldown])

  const retryImages = async () => {
    const previous = currentToken.current
    if (!previous || retrying || cooldown) return
    setRetrying(true)
    setCooldown(true)
    try {
      const prepared = await client.retryImages(emailId, previous)
      if (!active.current || currentToken.current !== previous) {
        void client.releaseBody(emailId, prepared.documentToken).catch(() => undefined)
        return
      }
      const prev = renderedFrameRef.current
      if (prev.token && prev.token !== prepared.documentToken && prev.ready && prev.src) {
        const nextOutgoing: OutgoingFrame = {
          token: prev.token,
          src: prev.src,
          dark: prev.dark,
          height: prev.height,
        }
        outgoingFrameRef.current = nextOutgoing
        setOutgoingFrame(nextOutgoing)
      }
      currentToken.current = prepared.documentToken
      issuedAt.current = Date.now()
      hydrateModeRef.current = hydrateModeRef.current || Boolean(prepared.hydrateImages)
      legacyVersionRef.current = prepared.legacyWebviewVersion ?? legacyVersionRef.current
      if (prepared.hydrateImages) {
        onLegacyRuntimeDetected?.(prepared.legacyWebviewVersion ?? null)
      }
      loaded.current = false
      domReady.current = false
      guardRef.current.reset()
      setFrameReady(false)
      setTokenMeasured(false)
      setHeightTimedOut(false)
      dismissContextMenu()
      setDocumentActionItems([])
      setImageStatuses([])
      setImagesSettled(false)
      setError(null)
      setDocumentToken(prepared.documentToken)
    } catch (failure) {
      if (active.current && currentToken.current === previous) setError({ operation: 'images', cause: clientFailure(failure) })
    } finally {
      if (active.current) setRetrying(false)
    }
  }

  useEffect(() => {
    if (!documentToken || !allowImages || !hasRemoteImages || !showing) return
    let live = true
    let timer: ReturnType<typeof setTimeout> | undefined
    if (observation.current?.token !== documentToken || observation.current.inspection !== inspection) {
      observation.current = { token: documentToken, inspection, deadline: Date.now() + 35_000 }
    }
    const { deadline } = observation.current
    // A late iframe load or IPC reply must not keep already confirmed failures hidden.
    const cutoff = setTimeout(() => setImagesSettled(true), Math.max(0, deadline - Date.now()))
    const poll = async () => {
      try {
        const statuses = await client.imageStatus(emailId, documentToken)
        if (!live) return
        setImageStatuses(statuses)
        const waiting = !frameReady || statuses.some((status) => status.loading)
        setImagesSettled(!waiting || Date.now() >= deadline)
        if (waiting && Date.now() < deadline) {
          timer = setTimeout(() => { void poll() }, 1000)
        } else clearTimeout(cutoff)
      } catch {
        // A released/stale document has no readable diagnostics. Never display
        // raw IPC errors, or continue querying a binding after it was revoked.
      }
    }
    void poll()
    return () => { live = false; clearTimeout(cutoff); if (timer) clearTimeout(timer) }
  }, [client, emailId, documentToken, allowImages, hasRemoteImages, frameReady, showing, inspection])

  const autoHeightReady = measuredHeight !== null || heightTimedOut
  const showMask = effectiveAutoHeight && !autoHeightReady && !hasPainted && outgoingFrame === null
  const delayedAutoHeightSkeleton = useDelayedFlag(showMask, 180)
  const showAutoHeightSkeleton = showMask && (immediateSkeleton || delayedAutoHeightSkeleton)

  if (error?.operation === 'prepare') {
    return <ErrorNotice layout="centered" message={t('mail:bodyPreviewFailed')} detail={errorDetail(error.cause)}
      actionLabel={t('mail:retry')} onAction={onReload} />
  }

  if (frameFailed) {
    return <ErrorNotice layout="centered" message={t('mail:bodyFrameFailed')} detail={t('mail:bodyFrameFailedDetail')}
      actionLabel={t('mail:retry')} onAction={reloadFrame} />
  }

  const surface = paintedDark ? 'bg-[#171717]' : 'bg-white'
  const handleFrameLoad = () => {
    if (loaded.current) { active.current = false; onReload() }
    else {
      loaded.current = true
      domReady.current = true
      setFrameReady(true)
      setPaintedDark(dark)
      if (showing) onThemePainted?.(dark)
      if (!effectiveAutoHeight || renderedFrameRef.current.tokenMeasured || renderedFrameRef.current.heightTimedOut) {
        setHasPainted(true)
        outgoingFrameRef.current = null
        setOutgoingFrame(null)
      }
      if (effectiveAutoHeight) {
        // Re-probe on load in case the initial DOMContentLoaded message fired
        // before the parent listener attached.
        postBodyHeightProbe(iframeRef.current?.contentWindow)
      }
      if (hydrateModeRef.current && client.hydrateBodyImage) {
        postBodyCollectImages(iframeRef.current?.contentWindow)
      }
      if (documentToken) {
        checkDelivery(documentToken)
        const shouldFetchActions = draftRevision === undefined && !openpgp && (
          translation === undefined ? Boolean(onDocumentActions || onActionItemClick) : Boolean(onActionItemClick)
        )
        if (shouldFetchActions) {
          void client.listDocumentActions(emailId, documentToken).then(
            (listed) => {
              if (active.current && currentToken.current === documentToken) {
                setDocumentActionItems(listed.items)
                if (translation === undefined) onDocumentActions?.(listed.items)
              }
            },
            () => undefined,
          )
        }
      }
    }
  }

  const copyMenuLink = () => {
    const target = visibleContextMenu
    dismissContextMenu()
    if (!target || target.link?.kind !== 'link' || !target.documentToken || !active.current || currentToken.current !== target.documentToken) return
    const initialKind = target.link.linkKind ?? 'web'
    void client.copyLink?.({ emailId, index: target.link.index, documentToken: target.documentToken }).then(
      (outcome) => {
        const kind = outcome?.kind ?? initialKind
        toast.success(t(kind === 'mailto' ? 'mail:emailAddressCopied' : 'mail:bodyLinkCopied'))
      },
      (failure: unknown) => {
        if (active.current && currentToken.current === target.documentToken) {
          toast.error(t('mail:copyBodyLinkFailed'), { description: errorDetail(clientFailure(failure)) })
        }
      },
    )
  }

  const openMenuLink = () => {
    const target = visibleContextMenu
    dismissContextMenu()
    if (!target || target.link?.kind !== 'link' || !target.documentToken || !active.current || currentToken.current !== target.documentToken) return
    const seq = ++linkRequestSeq.current
    const isCurrent = () => active.current && currentToken.current === target.documentToken && linkRequestSeq.current === seq
    void client.openContextLink?.({ emailId, index: target.link.index, documentToken: target.documentToken }).then(
      (outcome) => {
        if (isCurrent()) {
          setError((current) => current?.operation === 'link' ? null : current)
          if (outcome?.mailto) onMailto?.(outcome.mailto)
        }
      },
      (failure: unknown) => {
        if (isCurrent()) {
          setError({ operation: 'link', cause: clientFailure(failure) })
        }
      },
    )
  }

  const matchedActionItem = visibleContextMenu?.link?.kind === 'action' && onActionItemClick
    ? documentActionItems[visibleContextMenu.link.index] ?? null
    : null

  const openMenuActionItem = matchedActionItem && onActionItemClick
    ? () => {
        dismissContextMenu()
        onActionItemClick(matchedActionItem)
      }
    : undefined

  const copyMenuSelection = () => {
    const text = visibleContextMenu?.selection ?? ''
    dismissContextMenu()
    if (!text) return
    if (client.copyText) {
      void client.copyText(text).catch(() => {
        toast.error(t('mail:copySelectedTextFailed'))
      })
      return
    }
    void writeClipboardText(text).then((ok) => {
      if (!ok) toast.error(t('mail:copySelectedTextFailed'))
    }, () => {
      toast.error(t('mail:copySelectedTextFailed'))
    })
  }

  const selectAllBodyText = () => {
    dismissContextMenu()
    const win = iframeRef.current?.contentWindow
    if (!win) return
    try {
      win.focus()
    } catch {
      // Ignore focus errors in detached frames.
    }
    postBodySelectAll(win)
  }

  const viewMenuImage = visibleContextMenu?.image && client.bodyImagePreview
    ? () => {
        const img = visibleContextMenu.image
        if (!img) return
        const gallery = img.gallery && img.gallery.length > 0
          ? img.gallery
          : [{ source: img.source, alt: img.alt }]
        const activeIdx = img.gallery && img.gallery.length > 0 ? (img.activeIndex ?? 0) : 0
        openLightboxForItems(gallery, activeIdx)
      }
    : undefined

  const copyMenuImage = visibleContextMenu?.image && client.copyBodyImage
    ? () => {
        const target = visibleContextMenu
        dismissContextMenu()
        if (!target?.image || !target.documentToken || !active.current || currentToken.current !== target.documentToken) return
        const token = target.documentToken
        void client.copyBodyImage?.({ emailId, documentToken: token, source: target.image.source }).then(
          () => {
            toast.success(t('mail:bodyImageCopied'))
          },
          (failure: unknown) => {
            if (active.current && currentToken.current === token) {
              toast.error(t('mail:copyBodyImageFailed'), { description: errorDetail(clientFailure(failure)) })
            }
          },
        )
      }
    : undefined

  const saveMenuImage = visibleContextMenu?.image && client.saveBodyImage
    ? () => {
        const target = visibleContextMenu
        dismissContextMenu()
        if (!target?.image || !target.documentToken || !active.current || currentToken.current !== target.documentToken) return
        void saveBodyImageSource(target.image.source, target.documentToken)
      }
    : undefined

  const copyRemoteImageUrlAt = (index: number, token: string) => {
    void client.copyBodyImageUrl?.({ emailId, documentToken: token, index }).then(
      () => {
        toast.success(t('mail:bodyImageUrlCopied'))
      },
      (failure: unknown) => {
        if (active.current && currentToken.current === token) {
          toast.error(t('mail:copyBodyImageUrlFailed'), { description: errorDetail(clientFailure(failure)) })
        }
      },
    )
  }

  const copyMenuImageUrl = visibleContextMenu?.image?.source.kind === 'remote' && client.copyBodyImageUrl
    ? () => {
        const target = visibleContextMenu
        dismissContextMenu()
        if (!target?.image || target.image.source.kind !== 'remote' || !target.documentToken || !active.current || currentToken.current !== target.documentToken) return
        copyRemoteImageUrlAt(target.image.source.index, target.documentToken)
      }
    : undefined

  const copyBlockedImageUrl = visibleContextMenu?.blockedRemoteIndex !== null && visibleContextMenu?.blockedRemoteIndex !== undefined && client.copyBodyImageUrl
    ? () => {
        const target = visibleContextMenu
        dismissContextMenu()
        if (target?.blockedRemoteIndex === null || target?.blockedRemoteIndex === undefined || !target.documentToken || !active.current || currentToken.current !== target.documentToken) return
        copyRemoteImageUrlAt(target.blockedRemoteIndex, target.documentToken)
      }
    : undefined

  const loadRemoteImagesFromMenu = canGrantRemoteImages && onGrantRemoteImages
    ? () => {
        dismissContextMenu()
        onGrantRemoteImages()
      }
    : undefined

  const sessionPad = autoHeight ? 'px-4' : undefined
  return <div className={cn('flex flex-col gap-2', !autoHeight && 'min-h-0 flex-1')}>
    {error && (
      <div className={sessionPad}>
        <ErrorNotice
          message={t(error.operation === 'link' ? 'mail:openBodyLinkFailed' : 'mail:retryImagesFailed')}
          detail={errorDetail(error.cause)}
          actionLabel={error.operation === 'link' && error.cause.code === 'notFound' ? t('mail:retry') : undefined}
          onAction={error.operation === 'link' && error.cause.code === 'notFound' ? reloadFrame : undefined}
        />
      </div>
    )}
    <FailureBoundary area="imageStatus" onFailure={reportFailureTo(client)} resetKey={documentToken}>
      <div className={cn(sessionPad, 'empty:hidden')}>
        <ImageFailures statuses={imageStatuses} showing={showing} settled={imagesSettled} sparseText={sparseText}
          disabled={retrying || cooldown || imageStatuses.some((status) => status.loading)} onRetry={() => { void retryImages() }}
          onInspect={() => setInspection((value) => value + 1)} />
      </div>
    </FailureBoundary>
    <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={documentToken}>
      <BodyContextMenu
        menu={visibleContextMenu}
        onClose={dismissContextMenu}
        onOpenLink={openMenuLink}
        onCopyLink={copyMenuLink}
        onOpenActionItem={openMenuActionItem}
        onCopySelection={copyMenuSelection}
        onSelectAll={selectAllBodyText}
        onViewImage={viewMenuImage}
        onCopyImage={copyMenuImage}
        onSaveImage={saveMenuImage}
        onCopyImageUrl={copyMenuImageUrl}
        canLoadRemoteImages={canGrantRemoteImages}
        onLoadRemoteImages={loadRemoteImagesFromMenu}
        onCopyBlockedImageUrl={copyBlockedImageUrl}
      />
    </FailureBoundary>
    <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={documentToken}>
      <ImageLightbox
        open={Boolean(imageGallery)}
        onOpenChange={(next) => { if (!next) setImageGallery(null) }}
        items={imageGallery?.items ?? []}
        initialIndex={imageGallery?.initialIndex ?? 0}
        loadBytes={loadBodyImageBytes}
        onSaveItem={client.saveBodyImage ? saveLightboxImage : undefined}
      />
    </FailureBoundary>
    {!documentToken ? (
      <div className={sessionPad} style={effectiveAutoHeight ? { minHeight: `${autoHeightPx}px` } : undefined}>
        <BodySkeleton immediate={immediateSkeleton} />
      </div>
    ) : effectiveAutoHeight ? (
      <div
        ref={containerRef}
        className={cn('relative w-full', showMask && 'overflow-hidden')}
        style={showMask ? { height: `${autoHeightPx}px` } : outgoingFrame ? { minHeight: `${outgoingFrame.height}px` } : undefined}
      >
        {showMask && (
          <div
            data-testid="body-autosize-mask"
            className={cn('pointer-events-none absolute inset-0 z-10 flex flex-col gap-2 overflow-hidden py-1', surface, sessionPad)}
            aria-hidden="true"
          >
            {showAutoHeightSkeleton && (
              <>
                <Skeleton className="h-4 w-4/5" />
                <Skeleton className="h-4 w-3/5" />
                <Skeleton className="h-24 w-full" />
              </>
            )}
          </div>
        )}
        {(outgoingFrame && outgoingFrame.token !== documentToken
          ? [
              { ...outgoingFrame, outgoing: true as const },
              { token: documentToken, src: activeSrc, dark: paintedDark, height: autoHeightPx, outgoing: false as const },
            ]
          : [{ token: documentToken, src: activeSrc, dark: paintedDark, height: autoHeightPx, outgoing: false as const }]
        ).map((item) => (
          <iframe
            key={item.token}
            ref={item.outgoing ? undefined : iframeRef}
            title={item.outgoing ? undefined : (title ?? t('mail:htmlBody'))}
            aria-hidden={item.outgoing ? 'true' : undefined}
            tabIndex={item.outgoing ? -1 : undefined}
            inert={item.outgoing || undefined}
            sandbox="allow-scripts"
            referrerPolicy="no-referrer"
            scrolling={item.outgoing ? 'no' : (!heightClamped && !heightTimedOut ? 'no' : undefined)}
            src={item.src}
            style={{ height: `${item.height}px` }}
            className={cn(
              'block w-full border-0',
              item.dark ? 'bg-[#171717]' : 'bg-white',
              item.outgoing && 'pointer-events-none absolute inset-x-0 top-0 z-10',
            )}
            onLoad={item.outgoing ? undefined : handleFrameLoad}
          />
        ))}
      </div>
    ) : (
      <div className={cn('relative flex min-h-0 w-full flex-col', fallbackCapped ? 'h-[min(65vh,520px)]' : 'flex-1')}>
        {(outgoingFrame && outgoingFrame.token !== documentToken
          ? [
              { ...outgoingFrame, outgoing: true as const },
              { token: documentToken, src: activeSrc, dark: paintedDark, height: autoHeightPx, outgoing: false as const },
            ]
          : [{ token: documentToken, src: activeSrc, dark: paintedDark, height: autoHeightPx, outgoing: false as const }]
        ).map((item) => (
          <iframe
            key={item.token}
            ref={item.outgoing ? undefined : iframeRef}
            title={item.outgoing ? undefined : (title ?? t('mail:htmlBody'))}
            aria-hidden={item.outgoing ? 'true' : undefined}
            tabIndex={item.outgoing ? -1 : undefined}
            inert={item.outgoing || undefined}
            sandbox={bodySandbox()}
            referrerPolicy="no-referrer"
            src={item.src}
            className={cn(
              item.outgoing
                ? 'pointer-events-none absolute inset-0 z-10 h-full w-full border-0'
                : (fallbackCapped ? 'block h-full w-full border-0' : 'min-h-0 w-full flex-1 border-0'),
              item.dark ? 'bg-[#171717]' : 'bg-white',
            )}
            onLoad={item.outgoing ? undefined : handleFrameLoad}
          />
        ))}
      </div>
    )}
  </div>
}

export function BodySkeleton({ immediate = false }: { immediate?: boolean } = {}) {
  useTranslation()
  const skeleton = (
    <div role="status" aria-label={t('mail:loadingBody')} className="flex flex-col gap-3">
      <Skeleton className="h-4 w-2/3" />
      <Skeleton className="h-40 w-full" />
    </div>
  )
  return immediate ? skeleton : <Delayed>{skeleton}</Delayed>
}
