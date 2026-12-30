#!/usr/bin/env bun
/**
 * Real Chromium production-bundle scroll benchmark for MailX's virtualized EmailList.
 *
 * Builds an ephemeral production Vite bundle (`NODE_ENV=production`) mounting
 * `<EmailList>` with 5,000 realistic synthetic emails, serves it over localhost,
 * opens it in a local Chromium/Edge/Chrome browser via raw WebSocket CDP, rests
 * the pointer over the list center, and measures:
 *   1. Real CDP `mouseWheel` scroll frame intervals (`requestAnimationFrame` p50/p95/p99/max & dropped-frame %)
 *   2. Deterministic synchronous main-thread scroll+hover+layout commit latency (200 single-row steps & 40 viewport jumps)
 *
 * Usage:
 *   bun run --cwd frontend bench:scroll
 *   bun run --cwd frontend bench:scroll -- --json
 *   bun run --cwd frontend bench:scroll -- --headed
 *   MAILX_BENCH_BROWSER="C:\Path\to\chrome.exe" bun run --cwd frontend bench:scroll
 */

import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import http from 'node:http'
import net from 'node:net'
import os from 'node:os'
import { extname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { build } from 'vite'

const args = new Set(process.argv.slice(2))
const jsonOutput = args.has('--json')
const headed = args.has('--headed')

const scriptDir = resolve(fileURLToPath(new URL('.', import.meta.url)))
const frontendDir = resolve(scriptDir, '..')
const tmpBaseDir = resolve(frontendDir, 'node_modules', '.tmp')
const benchId = `bench-scroll-${Date.now()}-${process.pid}`
const benchSrcDir = resolve(tmpBaseDir, `${benchId}-src`)
const benchDistDir = resolve(tmpBaseDir, `${benchId}-dist`)

function findChromiumBrowser() {
  const override = process.env.MAILX_BENCH_BROWSER?.trim()
  if (override) {
    if (!existsSync(override)) {
      throw new Error(`MAILX_BENCH_BROWSER does not exist: ${override}`)
    }
    return override
  }
  const candidates = process.platform === 'win32'
    ? [
        join(process.env.ProgramFiles ?? 'C:\\Program Files', 'Google', 'Chrome', 'Application', 'chrome.exe'),
        join(process.env['ProgramFiles(x86)'] ?? 'C:\\Program Files (x86)', 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
        join(process.env.ProgramFiles ?? 'C:\\Program Files', 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
        join(process.env.LOCALAPPDATA ?? '', 'Google', 'Chrome', 'Application', 'chrome.exe'),
      ]
    : process.platform === 'darwin'
      ? [
          '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
          '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
          '/Applications/Chromium.app/Contents/MacOS/Chromium',
        ]
      : [
          '/usr/bin/google-chrome',
          '/usr/bin/chromium',
          '/usr/bin/chromium-browser',
          '/usr/bin/microsoft-edge',
        ]
  for (const candidate of candidates) {
    if (candidate && existsSync(candidate)) return candidate
  }
  throw new Error(
    'No local Chrome/Edge/Chromium executable found. Set MAILX_BENCH_BROWSER=/path/to/browser.',
  )
}

function getFreePort() {
  return new Promise((resolvePort, reject) => {
    const server = net.createServer()
    server.unref()
    server.on('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const address = server.address()
      const port = typeof address === 'object' && address ? address.port : 0
      server.close(() => resolvePort(port))
    })
  })
}

const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.woff2': 'font/woff2',
  '.woff': 'font/woff',
  '.json': 'application/json; charset=utf-8',
}

function startStaticServer(rootDir) {
  return new Promise((resolveServer, reject) => {
    const server = http.createServer((req, res) => {
      const rawUrl = (req.url ?? '/').split('?')[0] ?? '/'
      const relPath = rawUrl === '/' ? 'index.html' : rawUrl.replace(/^\/+/, '')
      const fullPath = resolve(rootDir, relPath)
      if (!fullPath.startsWith(rootDir) || !existsSync(fullPath)) {
        res.statusCode = 404
        res.end('Not found')
        return
      }
      const ext = extname(fullPath).toLowerCase()
      res.setHeader('Content-Type', MIME_TYPES[ext] ?? 'application/octet-stream')
      res.end(readFileSync(fullPath))
    })
    server.on('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const address = server.address()
      const port = typeof address === 'object' && address ? address.port : 0
      resolveServer({ server, url: `http://127.0.0.1:${port}/` })
    })
  })
}

function createBenchEntryFiles(srcDir) {
  mkdirSync(srcDir, { recursive: true })
  writeFileSync(
    join(srcDir, 'bench-main.tsx'),
    `import '@/index.css'
import '@/i18n'
import { useEffect } from 'react'
import { createRoot } from 'react-dom/client'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { DragDropProvider } from '@dnd-kit/react'
import { TooltipProvider } from '@/components/ui/tooltip'
import { EmailList } from '@/features/mail/email-list'
import type { VerificationCodes } from '@/features/mail/use-verification-codes'
import type { Account, EmailSummary, MailTag } from '@/generated/accounts'

declare global {
  interface Window {
    __BENCH_READY?: boolean
    __startRafRecorder?: () => void
    __stopRafRecorder?: () => {
      frames: number
      meanMs: number
      p50Ms: number
      p95Ms: number
      p99Ms: number
      maxMs: number
      over16_7MsCount: number
      over20MsCount: number
      over33_4MsCount: number
    }
    __resetScrollTop?: () => void
    __getViewportCenter?: () => { x: number; y: number; scrollHeight: number; clientHeight: number; scrollTop: number }
    __runSyncCommitBench?: (cx: number, cy: number) => {
      step200: ReturnType<typeof summarizeSamples>
      jump40: ReturnType<typeof summarizeSamples>
    }
  }
}

const EMAIL_COUNT = 5_000
const BASE_NOW_MS = new Date('2026-12-30T12:00:00.000Z').getTime()

function buildAccounts(): Account[] {
  const mk = (id: string, displayName: string, emailAddress: string, color: string): Account => ({
    id,
    revision: 1,
    displayName,
    color,
    senderName: displayName,
    useProviderIcon: false,
    syncWindow: null,
    syncInterval: null,
    offlineWindow: null,
    emailAddress,
    providerId: null,
    mailboxSourceId: 'src-' + id,
    authentication: { kind: 'local' },
    route: { kind: 'direct' },
    routeRevision: 1,
    defaultRouteRevision: 1,
    connectionStatus: 'unverified',
    createdAt: '2026-01-01T00:00:00.000Z',
    updatedAt: '2026-01-01T00:00:00.000Z',
    imap: { host: 'imap.example.test', port: 993, tls: 'implicit', username: emailAddress },
    smtp: { host: 'smtp.example.test', port: 465, tls: 'implicit', username: emailAddress },
  })
  return [
    mk('acc-work', 'Work', 'alex@work.example', '#2563eb'),
    mk('acc-personal', 'Personal', 'alex@personal.example', '#16a34a'),
    mk('acc-oss', 'Open Source', 'alex@oss.example', '#d97706'),
  ]
}

function buildTags(): { tags: MailTag[]; tagsById: ReadonlyMap<string, MailTag> } {
  const tags: MailTag[] = [
    { id: 'tag-1', name: 'Urgent', color: '#ef4444', sortOrder: 0, totalCount: 400, unreadCount: 50, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-2', name: 'Finance', color: '#10b981', sortOrder: 1, totalCount: 300, unreadCount: 20, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-3', name: 'Design', color: '#8b5cf6', sortOrder: 2, totalCount: 250, unreadCount: 15, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-4', name: 'Infra', color: '#f59e0b', sortOrder: 3, totalCount: 200, unreadCount: 10, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-5', name: 'Legal', color: '#06b6d4', sortOrder: 4, totalCount: 150, unreadCount: 5, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-6', name: 'Receipts', color: '#ec4899', sortOrder: 5, totalCount: 500, unreadCount: 0, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
  ]
  return { tags, tagsById: new Map(tags.map((item) => [item.id, item])) }
}

const SENDERS = [
  { name: 'GitHub', address: 'notifications@github.com' },
  { name: 'Linear', address: 'updates@linear.app' },
  { name: 'Alice Chen', address: 'alice.chen@work.example' },
  { name: 'Bob Zhang', address: 'bob.zhang@work.example' },
  { name: 'Stripe Billing', address: 'billing@stripe.com' },
  { name: 'Cloudflare', address: 'noreply@cloudflare.com' },
  { name: 'Figma', address: 'comments@figma.com' },
  { name: 'Carol Lin', address: 'carol@oss.example' },
]

function buildEmails(accounts: Account[], tags: MailTag[]): EmailSummary[] {
  const result: EmailSummary[] = new Array(EMAIL_COUNT)
  for (let i = 0; i < EMAIL_COUNT; i += 1) {
    const account = accounts[i % accounts.length]!
    const sender = SENDERS[i % SENDERS.length]!
    const offsetMinutes = i < 40
      ? i * 10
      : i < 120
        ? 24 * 60 + (i - 40) * 12
        : i < 320
          ? 72 * 60 + (i - 120) * 20
          : i < 700
            ? 9 * 24 * 60 + (i - 320) * 25
            : 21 * 24 * 60 + (i - 700) * 45
    const receivedAt = new Date(BASE_NOW_MS - offsetMinutes * 60_000).toISOString()
    const isThread = i % 7 === 0
    const isSenderGroup = !isThread && i % 29 === 0
    const tagIds = i % 4 === 0 ? [tags[i % tags.length]!.id] : i % 11 === 0 ? [tags[i % tags.length]!.id, tags[(i + 2) % tags.length]!.id] : undefined
    result[i] = {
      id: 'bench-mail-' + i,
      accountId: account.id,
      folderId: 'inbox-' + account.id,
      subject: 'Quarterly sync & deployment checklist #' + i + ' — follow-up notes',
      from: sender,
      to: { addresses: [{ name: account.displayName, address: account.emailAddress }], total: 1 },
      receivedAt,
      preview: 'Preview snippet for message #' + i + ': reviewing latency budgets, migration safety, and rollout timeline across desktop and web builds.',
      isRead: i % 3 !== 0,
      isStarred: i % 13 === 0,
      isPriority: i % 17 === 0,
      isReplied: i % 9 === 0,
      hasAttachment: i % 5 === 0,
      bodyState: i % 2 === 0 ? 'ready' : 'missing',
      previewState: 'ready',
      offlineState: i % 2 === 0 ? 'offlineReady' : 'headersOnly',
      pendingChanges: false,
      matchSnippet: null,
      localOnly: false,
      archived: false,
      tagIds,
      senderGroup: isSenderGroup
        ? { address: sender.address, displayName: sender.name, total: 8, unread: i % 2 === 0 ? 2 : 0 }
        : null,
      threadGroup: isThread
        ? {
            conversationId: 'conv-' + i,
            total: 4,
            unread: i % 2 === 0 ? 1 : 0,
            participantCount: 3,
            participants: [
              { name: sender.name, address: sender.address, isSelf: false, hasUnread: i % 2 === 0 },
              { name: account.displayName, address: account.emailAddress, isSelf: true, hasUnread: false },
            ],
            members: [
              { id: 'bench-mail-' + i, accountId: account.id, folderId: 'inbox-' + account.id, isRead: i % 2 !== 0, isStarred: false, archived: false, localOnly: false },
            ],
          }
        : undefined,
    }
  }
  return result
}

function summarizeSamples(samples: number[]) {
  if (samples.length === 0) {
    return { count: 0, totalMs: 0, meanMs: 0, p50Ms: 0, p95Ms: 0, p99Ms: 0, maxMs: 0 }
  }
  const sorted = [...samples].sort((a, b) => a - b)
  const totalMs = sorted.reduce((sum, value) => sum + value, 0)
  const pct = (p: number) => sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))]!
  const round = (v: number) => Math.round(v * 100) / 100
  return {
    count: sorted.length,
    totalMs: round(totalMs),
    meanMs: round(totalMs / sorted.length),
    p50Ms: round(pct(0.5)),
    p95Ms: round(pct(0.95)),
    p99Ms: round(pct(0.99)),
    maxMs: round(sorted[sorted.length - 1]!),
  }
}

const noop = () => undefined
const alwaysTrue = () => true
const accounts = buildAccounts()
const { tags, tagsById } = buildTags()
const emails = buildEmails(accounts, tags)
const swipe = { swipeLeft: 'delete' as const, swipeRight: 'read' as const, onReaderAction: noop }
const verification: VerificationCodes = {
  status: () => undefined,
  requestVisible: noop,
  copy: async () => undefined,
  busy: () => false,
  copied: () => false,
}
const queryClient = new QueryClient()

let rafRunning = false
let rafId = 0
let rafLast = 0
let rafDeltas: number[] = []

window.__startRafRecorder = () => {
  rafDeltas = []
  rafRunning = true
  rafLast = performance.now()
  const tick = (now: number) => {
    if (!rafRunning) return
    rafDeltas.push(now - rafLast)
    rafLast = now
    rafId = requestAnimationFrame(tick)
  }
  rafId = requestAnimationFrame(tick)
}

window.__stopRafRecorder = () => {
  rafRunning = false
  cancelAnimationFrame(rafId)
  const stats = summarizeSamples(rafDeltas)
  return {
    frames: stats.count,
    meanMs: stats.meanMs,
    p50Ms: stats.p50Ms,
    p95Ms: stats.p95Ms,
    p99Ms: stats.p99Ms,
    maxMs: stats.maxMs,
    over16_7MsCount: rafDeltas.filter((d) => d > 16.7).length,
    over20MsCount: rafDeltas.filter((d) => d > 20.0).length,
    over33_4MsCount: rafDeltas.filter((d) => d > 33.4).length,
  }
}

window.__resetScrollTop = () => {
  const viewport = document.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')
  if (!viewport) return
  viewport.scrollTop = 0
  viewport.dispatchEvent(new Event('scroll'))
}

window.__getViewportCenter = () => {
  const viewport = document.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')!
  const rect = viewport.getBoundingClientRect()
  return {
    x: Math.round(rect.left + rect.width * 0.5),
    y: Math.round(rect.top + rect.height * 0.5),
    scrollHeight: viewport.scrollHeight,
    clientHeight: viewport.clientHeight,
    scrollTop: viewport.scrollTop,
  }
}

window.__runSyncCommitBench = (cx: number, cy: number) => {
  const viewport = document.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')!
  // Warm up 10 steps before recording.
  for (let i = 0; i < 10; i += 1) {
    viewport.scrollTop = i * 78
    viewport.dispatchEvent(new Event('scroll'))
    void viewport.offsetHeight
  }
  viewport.scrollTop = 0
  viewport.dispatchEvent(new Event('scroll'))
  void viewport.offsetHeight

  const stepSamples: number[] = []
  let prevRow: HTMLElement | null = null
  for (let i = 1; i <= 200; i += 1) {
    const start = performance.now()
    viewport.scrollTop = i * 78
    viewport.dispatchEvent(new Event('scroll'))
    const hit = document.elementFromPoint(cx, cy)?.closest<HTMLElement>('[role="listitem"]') ?? null
    if (hit && hit !== prevRow) {
      if (prevRow?.isConnected) {
        prevRow.dispatchEvent(new MouseEvent('mouseout', { bubbles: true, clientX: cx, clientY: cy }))
        prevRow.dispatchEvent(new MouseEvent('mouseleave', { bubbles: false, clientX: cx, clientY: cy }))
      }
      hit.dispatchEvent(new MouseEvent('mouseover', { bubbles: true, clientX: cx, clientY: cy }))
      hit.dispatchEvent(new MouseEvent('mouseenter', { bubbles: false, clientX: cx, clientY: cy }))
      prevRow = hit
    }
    // Force full Blink style + layout commit to include CSS recalc and reflow work.
    void viewport.offsetHeight
    stepSamples.push(performance.now() - start)
  }

  const jumpSamples: number[] = []
  for (let i = 1; i <= 40; i += 1) {
    const start = performance.now()
    viewport.scrollTop = (i * 4_500) % Math.max(1, viewport.scrollHeight - viewport.clientHeight)
    viewport.dispatchEvent(new Event('scroll'))
    void viewport.offsetHeight
    jumpSamples.push(performance.now() - start)
  }

  return {
    step200: summarizeSamples(stepSamples),
    jump40: summarizeSamples(jumpSamples),
  }
}

function BenchApp() {
  useEffect(() => {
    const check = () => {
      const vp = document.querySelector('[data-slot="scroll-area-viewport"]')
      const items = document.querySelectorAll('[role="listitem"]')
      if (vp && items.length > 0) {
        window.__BENCH_READY = true
        return
      }
      requestAnimationFrame(check)
    }
    requestAnimationFrame(check)
  }, [])

  return (
    <QueryClientProvider client={queryClient}>
      <TooltipProvider>
        <DragDropProvider>
          <div style={{ width: 420, height: 780, margin: '16px auto', overflow: 'hidden', display: 'flex', flexDirection: 'column' }} className="rounded-2xl bg-mail-list shadow-sm">
            <EmailList
              title="全部收件箱"
              emails={emails}
              accounts={accounts}
              loading={false}
              syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
              hasMore={false}
              loadingMore={false}
              refreshing={false}
              stale={false}
              loadMoreError={null}
              error={null}
              filter="all"
              search=""
              selectedId={emails[0]!.id}
              listDensity="default"
              listDividers
              showOfflineMarker
              previewLines="two"
              mailboxLabel="name"
              tagIndicator="dotAndName"
              groupByDate
              weekStartsOn="monday"
              tags={tags}
              tagsById={tagsById}
              swipe={swipe}
              verification={verification}
              onWarmBody={noop}
              onPrefetchEmail={noop}
              onFlag={noop}
              onArchive={noop}
              canArchive={alwaysTrue}
              onDelete={noop}
              onFilterChange={noop}
              onSelect={noop}
              onLoadMore={noop}
            />
          </div>
        </DragDropProvider>
      </TooltipProvider>
    </QueryClientProvider>
  )
}

createRoot(document.getElementById('root')!).render(<BenchApp />)
`,
    'utf8',
  )
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms))
}

async function waitForPageTarget(debugPort, expectedUrlPrefix, timeoutMs = 15_000) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    try {
      const response = await fetch(`http://127.0.0.1:${debugPort}/json/list`)
      if (response.ok) {
        const targets = await response.json()
        const match = targets.find((t) => t.type === 'page' && typeof t.url === 'string' && t.url.startsWith(expectedUrlPrefix))
        if (match?.webSocketDebuggerUrl) return match
      }
    } catch {
      // Browser still booting.
    }
    await sleep(100)
  }
  throw new Error(`Timed out waiting for Chromium CDP target at port ${debugPort}`)
}

function createCdpClient(wsUrl) {
  return new Promise((resolveClient, reject) => {
    const ws = new WebSocket(wsUrl)
    let nextId = 1
    const pending = new Map()
    ws.addEventListener('open', () => {
      resolveClient({
        send(method, params = {}) {
          const id = nextId++
          return new Promise((res, rej) => {
            pending.set(id, { res, rej })
            ws.send(JSON.stringify({ id, method, params }))
          })
        },
        close() {
          ws.close()
        },
      })
    })
    ws.addEventListener('message', (event) => {
      const payload = JSON.parse(String(event.data))
      if (payload.id && pending.has(payload.id)) {
        const { res, rej } = pending.get(payload.id)
        pending.delete(payload.id)
        if (payload.error) rej(new Error(payload.error.message || JSON.stringify(payload.error)))
        else res(payload.result)
      }
    })
    ws.addEventListener('error', (err) => reject(err))
  })
}

async function evaluate(cdp, expression) {
  const result = await cdp.send('Runtime.evaluate', {
    expression,
    returnByValue: true,
    awaitPromise: true,
  })
  if (result.exceptionDetails) {
    throw new Error(`Page evaluation error: ${JSON.stringify(result.exceptionDetails)}`)
  }
  return result.result?.value
}

async function main() {
  const browserPath = findChromiumBrowser()
  const profileDir = mkdtempSync(join(os.tmpdir(), 'mailx-bench-profile-'))
  let server = null
  let browserProc = null
  let cdp = null

  try {
    createBenchEntryFiles(benchSrcDir)
    const benchMainImportPath = join(benchSrcDir, 'bench-main.tsx').replaceAll('\\', '/')
    const benchHtmlPath = resolve(frontendDir, '__mailx_scroll_bench.html')
    const benchHtmlContent = `<!doctype html>
<html lang="zh-CN">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>MailX Scroll Benchmark</title>
  </head>
  <body class="bg-background text-foreground antialiased">
    <div id="root"></div>
    <script type="module" src="${benchMainImportPath}"></script>
  </body>
</html>
`
    await build({
      root: frontendDir,
      configFile: resolve(frontendDir, 'vite.config.ts'),
      mode: 'production',
      logLevel: 'warn',
      plugins: [
        {
          name: 'mailx-scroll-bench-html',
          resolveId(id) {
            if (resolve(id) === benchHtmlPath) return benchHtmlPath
            return null
          },
          load(id) {
            if (resolve(id) === benchHtmlPath) return benchHtmlContent
            return null
          },
        },
      ],
      build: {
        outDir: benchDistDir,
        emptyOutDir: true,
        rollupOptions: {
          input: { index: benchHtmlPath },
        },
      },
    })
    // Rename emitted `__mailx_scroll_bench.html` to `index.html` for static serving.
    const emittedHtml = join(benchDistDir, '__mailx_scroll_bench.html')
    if (existsSync(emittedHtml)) {
      writeFileSync(join(benchDistDir, 'index.html'), readFileSync(emittedHtml))
    }

    const started = await startStaticServer(benchDistDir)
    server = started.server
    const debugPort = await getFreePort()
    const browserArgs = [
      ...(headed ? [] : ['--headless=new']),
      `--remote-debugging-port=${debugPort}`,
      `--user-data-dir=${profileDir}`,
      '--window-size=1280,860',
      '--no-first-run',
      '--no-default-browser-check',
      '--disable-background-timer-throttling',
      '--disable-renderer-backgrounding',
      '--disable-backgrounding-occluded-windows',
      started.url,
    ]
    browserProc = spawn(browserPath, browserArgs, { stdio: 'ignore' })

    const target = await waitForPageTarget(debugPort, started.url)
    cdp = await createCdpClient(target.webSocketDebuggerUrl)
    await cdp.send('Page.enable')
    await cdp.send('Runtime.enable')

    const readyDeadline = Date.now() + 15_000
    while (Date.now() < readyDeadline) {
      if (await evaluate(cdp, 'window.__BENCH_READY === true')) break
      await sleep(50)
    }
    if (!(await evaluate(cdp, 'window.__BENCH_READY === true'))) {
      throw new Error('Timed out waiting for EmailList benchmark page to become ready')
    }

    const center = await evaluate(cdp, 'window.__getViewportCenter()')
    // Place real browser cursor over the middle of the email list to exercise stationary-pointer hover.
    await cdp.send('Input.dispatchMouseEvent', {
      type: 'mouseMoved',
      x: center.x,
      y: center.y,
    })
    await sleep(100)

    // Warmup 15 wheel ticks.
    for (let i = 0; i < 15; i += 1) {
      await cdp.send('Input.dispatchMouseEvent', {
        type: 'mouseWheel',
        x: center.x,
        y: center.y,
        deltaX: 0,
        deltaY: 84,
      })
      await sleep(16)
    }
    await evaluate(cdp, 'window.__resetScrollTop()')
    await sleep(200)

    // Scenario 1: Real CDP wheel scroll + rAF frame-time recording (300 wheel ticks ~ 5s).
    await evaluate(cdp, 'window.__startRafRecorder()')
    const wheelPhases = [
      { ticks: 160, deltaY: 84 },
      { ticks: 80, deltaY: 280 },
      { ticks: 60, deltaY: -180 },
    ]
    for (const phase of wheelPhases) {
      for (let i = 0; i < phase.ticks; i += 1) {
        await cdp.send('Input.dispatchMouseEvent', {
          type: 'mouseWheel',
          x: center.x,
          y: center.y,
          deltaX: 0,
          deltaY: phase.deltaY,
        })
        await sleep(16)
      }
    }
    await sleep(200)
    const rafStats = await evaluate(cdp, 'window.__stopRafRecorder()')
    const endPos = await evaluate(cdp, 'window.__getViewportCenter()')

    // Scenario 2: Deterministic synchronous main-thread scroll + hover + Blink layout commit benchmark.
    await evaluate(cdp, 'window.__resetScrollTop()')
    await sleep(200)
    const syncStats = await evaluate(cdp, `window.__runSyncCommitBench(${center.x}, ${center.y})`)

    const report = {
      browser: browserPath,
      mode: headed ? 'headed' : 'headless',
      emailCount: 5000,
      scrollHeightPx: center.scrollHeight,
      finalWheelScrollTopPx: Math.round(endPos.scrollTop),
      wheelRaf: {
        ...rafStats,
        dropped20MsPct: rafStats.frames > 0 ? Math.round((rafStats.over20MsCount / rafStats.frames) * 10000) / 100 : 0,
        severe33_4MsPct: rafStats.frames > 0 ? Math.round((rafStats.over33_4MsCount / rafStats.frames) * 10000) / 100 : 0,
      },
      syncCommit: syncStats,
    }

    if (jsonOutput) {
      console.log(JSON.stringify(report, null, 2))
    } else {
      console.log('=== MailX Virtualized EmailList Scroll Benchmark (5,000 emails, production build) ===')
      console.log(`Browser : ${report.browser} (${report.mode})`)
      console.log(`List    : ${report.emailCount} emails, scrollHeight=${report.scrollHeightPx}px, wheelEndScrollTop=${report.finalWheelScrollTopPx}px`)
      console.log('')
      console.log('[1] Real CDP Wheel Scroll rAF Frame Pacing (stationary cursor over list):')
      console.log(`    frames=${report.wheelRaf.frames}  mean=${report.wheelRaf.meanMs}ms  p50=${report.wheelRaf.p50Ms}ms  p95=${report.wheelRaf.p95Ms}ms  p99=${report.wheelRaf.p99Ms}ms  max=${report.wheelRaf.maxMs}ms`)
      console.log(`    >20.0ms (missed 60Hz): ${report.wheelRaf.over20MsCount}/${report.wheelRaf.frames} (${report.wheelRaf.dropped20MsPct}%)  |  >33.4ms (severe jank): ${report.wheelRaf.over33_4MsCount}/${report.wheelRaf.frames} (${report.wheelRaf.severe33_4MsPct}%)`)
      console.log('')
      console.log('[2] Real Blink Synchronous Main-Thread Commit (JS + Hover + Style + Layout):')
      console.log(`    200 single-row steps : total=${report.syncCommit.step200.totalMs}ms  mean=${report.syncCommit.step200.meanMs}ms/step  p50=${report.syncCommit.step200.p50Ms}ms  p95=${report.syncCommit.step200.p95Ms}ms  max=${report.syncCommit.step200.maxMs}ms`)
      console.log(`    40 full-view jumps   : total=${report.syncCommit.jump40.totalMs}ms  mean=${report.syncCommit.jump40.meanMs}ms/jump  p50=${report.syncCommit.jump40.p50Ms}ms  p95=${report.syncCommit.jump40.p95Ms}ms  max=${report.syncCommit.jump40.maxMs}ms`)
    }
  } finally {
    cdp?.close()
    if (browserProc && !browserProc.killed) {
      try {
        browserProc.kill()
      } catch {
        // Ignore already-exited browser process.
      }
    }
    if (server) {
      await new Promise((r) => server.close(() => r()))
    }
    await sleep(150)
    rmSync(profileDir, { recursive: true, force: true })
    rmSync(benchSrcDir, { recursive: true, force: true })
    rmSync(benchDistDir, { recursive: true, force: true })
  }
}

main().catch((error) => {
  console.error(error)
  process.exitCode = 1
})
