import { afterEach, describe, expect, it, vi } from 'vitest'
import { render, screen } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { FloatingComposer } from '@/features/outbox/floating-composer'
import { TooltipProvider } from '@/components/ui/tooltip'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { UpdaterProvider } from '@/features/updater/updater-provider'
import { AboutPane } from './about-pane'
import { ComposePane } from './compose-pane'
import { NetworkPane } from './network-pane'
import { NotificationsPane } from './notifications-pane'
import { createHttpClient } from '@/lib/http-client'

vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  supports: () => false,
}))

const originalNotification = Object.getOwnPropertyDescriptor(window, 'Notification')

afterEach(() => {
  vi.unstubAllGlobals()
  if (originalNotification) Object.defineProperty(window, 'Notification', originalNotification)
  else Reflect.deleteProperty(window, 'Notification')
  vi.restoreAllMocks()
})

describe('Web host-scoped settings panes', () => {
  it('explains insecure browser contexts even when notifications report denied', async () => {
    vi.stubGlobal('isSecureContext', false)
    const requestPermission = vi.fn()
    vi.stubGlobal('Notification', { permission: 'denied', requestPermission })
    render(<NotificationsPane client={testClient()} />)

    expect(await screen.findByText(/当前连接下，浏览器限制了系统通知/)).toBeInTheDocument()
    expect(screen.queryByText('已阻止')).not.toBeInTheDocument()
    expect(screen.queryByText('请求浏览器授权')).not.toBeInTheDocument()
    expect(screen.queryByText('测试通知')).not.toBeInTheDocument()
    await expect(createHttpClient().testNotification()).rejects.toMatchObject({
      message: expect.stringContaining('浏览器限制了系统通知'),
    })
    expect(requestPermission).not.toHaveBeenCalled()
  })

  it('hides desktop updater/sound controls and shows Web permission, tab badge, modal labels, and proxy notice', async () => {
    class FakeNotification {
      static permission: NotificationPermission = 'default'
      static requestPermission = vi.fn(async () => 'granted' as NotificationPermission)
    }
    Object.defineProperty(window, 'Notification', { configurable: true, value: FakeNotification })

    const client = testClient([exampleAccount()])

    const aboutView = render(<UpdaterProvider client={client}><AboutPane client={client} /></UpdaterProvider>)
    expect(screen.getByText('自托管实例')).toBeInTheDocument()
    expect(screen.queryByText('自动更新')).not.toBeInTheDocument()
    expect(await screen.findByRole('button', { name: '检查更新' })).toBeInTheDocument()
    aboutView.unmount()

    const composeView = render(<ComposePane client={client} />)
    expect(await screen.findByRole('radio', { name: '悬浮小窗' })).toBeChecked()
    expect(screen.getByRole('radio', { name: '阅读区内' })).toBeInTheDocument()
    expect(screen.queryByRole('radio', { name: '新窗口' })).not.toBeInTheDocument()
    composeView.unmount()

    const notifView = render(<NotificationsPane client={client} />)
    expect(await screen.findByText('浏览器通知权限')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '请求浏览器授权' })).toBeInTheDocument()
    expect(screen.getByText('标签页未读提示')).toBeInTheDocument()
    expect(screen.queryByLabelText('提示音')).not.toBeInTheDocument()
    notifView.unmount()

    render(
      <WebInstanceSecurityContext.Provider
        value={{
          remoteMcpEnabled: false,
          mcpOAuthMode: 'disabled',
          mcpOAuthDcrEnabled: false,
          mcpOAuthDcrAllowedHosts: [],
          allowPrivateOutbound: false,
          allowedPrivateHosts: [],
          allowCustomProxies: false,
        }}
      >
        <NetworkPane client={client} />
      </WebInstanceSecurityContext.Provider>,
    )
    expect(await screen.findByText(/当前实例未开启自定义出站代理/)).toBeInTheDocument()
    expect(screen.getByText('跟随服务端宿主机的默认出站网络环境。')).toBeInTheDocument()
  })

  it('hides the desktop pop-out button in FloatingComposer on Web', () => {
    const account = exampleAccount()
    const client = testClient([account])
    render(
      <TooltipProvider>
        <FloatingComposer
          client={client}
          accounts={[account]}
          inline={{
            current: { draftId: 'draft-web-floating', fresh: false, surface: 'floating', key: 1 },
            minimized: false,
            setMinimized: vi.fn(),
            busy: false,
            controllerRef: { current: null },
            draftId: () => 'draft-web-floating',
            surface: () => 'floating',
            show: vi.fn(),
            reveal: vi.fn(),
            switchSurface: vi.fn().mockResolvedValue(true),
            leave: vi.fn().mockResolvedValue(true),
            popOut: vi.fn().mockResolvedValue(true),
            close: vi.fn(),
          }}
        />
      </TooltipProvider>,
    )

    expect(screen.getByRole('button', { name: '最小化' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '展开大窗' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '关闭' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '在新窗口中打开' })).not.toBeInTheDocument()
  })
})
