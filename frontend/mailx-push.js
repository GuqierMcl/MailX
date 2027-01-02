// The push worker has no fetch handler and needs no access to mailbox data.
const displayIdPattern = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const tagPrefix = 'mailx-push-'
const codeLifetime = 5 * 60_000

self.addEventListener('message', (event) => {
  if (event.data?.type === 'mailx-push-capabilities') event.ports[0]?.postMessage({ version: 2 })
})

self.addEventListener('push', (event) => {
  let message
  try {
    message = event.data?.json()
  } catch {
    return
  }
  if (!message) return
  const { version, displayId, kind, count, code, expiresAt } = message
  if (typeof displayId !== 'string' || !displayIdPattern.test(displayId)) return
  if (!Number.isSafeInteger(count) || count < 1 || count > 500) return
  if (version === 1) {
    if (Object.keys(message).length !== 4 || !['newMail', 'verificationMail', 'test'].includes(kind)) return
  } else if (version === 2) {
    if (Object.keys(message).length !== 6 || kind !== 'verificationCode' || count !== 1 ||
        typeof code !== 'string' || !/^[a-zA-Z0-9]{4,8}$/.test(code) || !/[0-9]/.test(code) ||
        !Number.isSafeInteger(expiresAt)) return
  } else return

  const chinese = /^zh(?:-|$)/i.test(self.navigator.language)
  const countText = chinese ? `${count} 封新邮件` : `${count} new message${count === 1 ? '' : 's'}`
  let body = countText
  let copyTitle
  if (kind === 'test') {
    body = chinese ? '后台推送测试' : 'Background push test'
  } else if (kind === 'verificationMail') {
    body += chinese ? '，有验证码邮件' : ' · Includes verification mail'
  } else if (kind === 'verificationCode') {
    const remaining = expiresAt - Date.now()
    // Delayed delivery or a clock outside the agreed window: show only the count.
    if (remaining > 0 && remaining <= codeLifetime) {
      body = chinese ? `验证码：${code}` : `Verification code: ${code}`
      const actions = self.Notification?.maxActions
      if (actions > 0 || (actions == null && 'actions' in (self.Notification?.prototype ?? {}))) {
        copyTitle = chinese ? '打开并复制' : 'Open and copy'
      }
    }
  }
  event.waitUntil(showNotice({ body, tag: tagPrefix + displayId, data: { displayId } }, copyTitle, expiresAt, countText))
})

async function showNotice(options, copyTitle, expiresAt, countText) {
  if (copyTitle) {
    try {
      await self.registration.showNotification('MailX', {
        ...options, actions: [{ action: 'copy', title: copyTitle }],
      })
      return
    } catch {
      // Some platforms report action support but reject the options. The
      // notification body still opens the message and its own copy control.
      if (expiresAt <= Date.now()) options.body = countText
    }
  }
  await self.registration.showNotification('MailX', options)
}

// A root window can still be signing in, booting, or running an older build.
function readyWorkspace(client, probe) {
  return new Promise(resolve => {
    const { port1, port2 } = new MessageChannel()
    const timeout = setTimeout(() => finish(false), 300)
    function finish(ready) {
      clearTimeout(timeout)
      port1.close()
      resolve(ready)
    }
    port1.onmessage = event => finish(event.data === 'ready')
    try {
      client.postMessage({ type: probe }, [port2])
    } catch {
      finish(false)
    }
  })
}

async function openWorkspace(displayId, copy = false) {
  const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true })
  const candidates = windows.filter(client => {
    const url = new URL(client.url)
    return client.frameType === 'top-level' && url.origin === self.location.origin && url.pathname === '/'
  })
  // A page that only understands regular clicks cannot handle a copy action.
  const probe = copy ? 'mailx-push-copy-probe' : displayId === null ? 'mailx-push-inbox-probe' : 'mailx-push-probe'
  const ready = candidates.map(client => readyWorkspace(client, probe))
  for (const [index, client] of candidates.entries()) {
    if (!await ready[index]) continue
    try {
      await client.focus()
      client.postMessage({ type: copy ? 'mailx-push-copy' : 'mailx-push-click', displayId })
      return
    } catch {
      // The window may have closed since matchAll().
    }
  }
  // A fragment survives cold startup without sending the identifier to the server.
  const target = copy ? 'copy.' + displayId : displayId ?? 'inbox'
  await self.clients.openWindow(`/#mailx-push=${target}`)
}

self.addEventListener('notificationclick', (event) => {
  const { data, tag } = event.notification
  const displayId = data?.displayId
  event.notification.close()
  if (typeof displayId === 'string' && displayIdPattern.test(displayId)) {
    event.waitUntil(openWorkspace(displayId, event.action === 'copy'))
  } else if (data == null && tag?.startsWith(tagPrefix) && displayIdPattern.test(tag.slice(tagPrefix.length))) {
    // Count-only notices have no click mapping. Never resolve their tag as a message.
    event.waitUntil(openWorkspace(null))
  }
})
