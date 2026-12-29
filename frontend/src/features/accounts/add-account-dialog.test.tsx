import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { toast } from '@/components/ui/toast'
import * as capabilitiesModule from '@/lib/host/capabilities'
import { MailxClientError } from '@/lib/mailx-client'
import { i18n } from '@/i18n'
import { mockMissingRandomUUID, uuidV4Pattern } from '@/test/crypto'
import { exampleAccount, testClient } from './test-fixtures'
import { AddAccountDialog } from './add-account-dialog'
import { GMAIL_PROVIDER, ICLOUD_PROVIDER, MAIL_139_PROVIDER, MAIL_189_PROVIDER, MICROSOFT_PERSONAL_PROVIDER, MICROSOFT_WORK_PROVIDER, NETEASE_126_PROVIDER, NETEASE_163_PROVIDER, NETEASE_YEAH_PROVIDER, type MailProvider } from './providers'

vi.mock('@/components/ui/toast', () => ({ toast: { info: vi.fn(), success: vi.fn(), error: vi.fn(), close: vi.fn() } }))

function renderDialog(client = testClient(), accounts = [exampleAccount({ color: '#2563eb' })]) {
  const onClose = vi.fn()
  const onCreated = vi.fn()
  render(<AddAccountDialog client={client} open accounts={accounts} onClose={onClose} onCreated={onCreated} />)
  return { client, onClose, onCreated, dialog: screen.getByRole('dialog', { name: '添加邮箱账号' }) }
}

function fillConnection(dialog: HTMLElement, password = 'synthetic-secret') {
  for (const [label, value] of Object.entries({
    '邮箱地址': 'new@example.com',
    'IMAP 主机': 'imap.example.com', 'SMTP 主机': 'smtp.example.com',
    'IMAP 登录用户名': 'new@example.com', 'SMTP 登录用户名': 'new@example.com',
    '收发密码': password,
  })) fireEvent.change(within(dialog).getByLabelText(label), { target: { value } })
}

async function chooseImap(dialog: HTMLElement) {
  await userEvent.click(within(dialog).getByRole('radio', { name: /IMAP\/SMTP/ }))
  await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
}

async function chooseQq(dialog: HTMLElement, query = 'qq') {
  fireEvent.change(within(dialog).getByRole('searchbox'), { target: { value: query } })
  await userEvent.click(within(dialog).getByRole('radio', { name: 'QQ 邮箱' }))
  await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
}

function fillQqConnection(dialog: HTMLElement, emailAddress = 'synthetic@qq.com') {
  fireEvent.change(within(dialog).getByLabelText('邮箱地址'), { target: { value: emailAddress } })
  fireEvent.change(within(dialog).getByLabelText('授权码'), { target: { value: 'syntheticcodeabc' } })
}

async function chooseProvider(dialog: HTMLElement, provider: MailProvider) {
  const domains = provider.preset?.domains
  const query = domains && domains !== 'organization' ? domains[0] : provider.name
  fireEvent.change(within(dialog).getByRole('searchbox'), { target: { value: query } })
  const option = within(dialog).getByRole('radio', { name: provider.name })
  const logo = option.closest('label')!.querySelector('img')
  if (provider.logo) expect(logo).toHaveAttribute('src', provider.logo)
  else expect(logo).toBeNull()
  await userEvent.click(option)
  await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
}

async function toProfile(dialog: HTMLElement, method: 'manual' | 'qq' = 'manual') {
  if (method === 'manual') {
    await chooseImap(dialog)
    fillConnection(dialog)
  } else {
    await chooseQq(dialog)
    fillQqConnection(dialog)
  }
  await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
  return within(dialog).findByText('最后，给这个邮箱起个名字')
}

async function backToProviders(dialog: HTMLElement) {
  await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
  await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
  await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '放弃修改' }))
  fireEvent.change(within(dialog).getByRole('searchbox'), { target: { value: '' } })
}

describe('add account wizard', () => {
  beforeEach(() => vi.clearAllMocks())
  it('starts with the searchable provider list and shows no connection fields yet', () => {
    const { dialog } = renderDialog()
    expect(within(dialog).getByText('第 1 步，共 3 步')).toBeInTheDocument()
    expect(within(dialog).getByRole('radio', { name: /IMAP\/SMTP/ })).toBeInTheDocument()
    expect(within(dialog).getByRole('searchbox', { name: '搜索邮箱服务商' })).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('邮箱地址')).not.toBeInTheDocument()
  })

  it('omits Fastmail from the picker and keeps manual setup available', () => {
    const { dialog } = renderDialog()
    const picker = within(dialog)
    const search = picker.getByRole('searchbox')
    expect(picker.queryByRole('radio', { name: /fastmail/i })).not.toBeInTheDocument()
    fireEvent.change(search, { target: { value: 'fastmail.com' } })
    expect(picker.queryByRole('radio', { name: /fastmail/i })).not.toBeInTheDocument()
    fireEvent.change(search, { target: { value: 'IMAP/SMTP' } })
    expect(picker.getByRole('radio', { name: 'IMAP/SMTP' })).toBeEnabled()
  })

  it('selects a provider on click and moves on only with the next button', async () => {
    const { dialog } = renderDialog()
    const next = within(dialog).getByRole('button', { name: '下一步' })
    expect(next).toBeDisabled()
    const option = within(dialog).getByRole('radio', { name: /IMAP\/SMTP/ })
    expect(option).toHaveAccessibleDescription('手动配置其他邮箱')
    await userEvent.click(option)
    expect(option).toBeChecked()
    expect(within(dialog).queryByLabelText('邮箱地址')).not.toBeInTheDocument()
    await userEvent.click(next)
    expect(within(dialog).getByLabelText('邮箱地址')).toBeInTheDocument()
    expect(within(dialog).getByText('第 2 步，共 3 步')).toBeInTheDocument()
  })

  it('keeps the wizard open and lets the user retry when secure randomness is unavailable', async () => {
    const client = testClient()
    vi.stubGlobal('crypto', undefined)
    try {
      const { dialog } = renderDialog(client)
      await toProfile(dialog)
      await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
      expect(await within(dialog).findByRole('alert')).toHaveTextContent('当前环境无法生成安全随机数')
      expect(client.createAccount).not.toHaveBeenCalled()
    } finally {
      vi.unstubAllGlobals()
    }

    await userEvent.click(screen.getByRole('button', { name: '完成' }))
    expect(client.createAccount).toHaveBeenCalledOnce()
    expect(client.createAccount.mock.calls[0][0].requestId).toMatch(uuidV4Pattern)
  })

  it('connects, then names the account with the address and a color no other account uses', async () => {
    mockMissingRandomUUID()
    const { client, dialog, onCreated } = renderDialog()
    await toProfile(dialog)
    expect(client.createAccount).not.toHaveBeenCalled()
    expect(within(dialog).getByText('第 3 步，共 3 步')).toBeInTheDocument()
    expect(within(dialog).getByLabelText('账号名称')).toHaveValue('new@example.com')
    expect(within(dialog).getByRole('radio', { name: '蓝' })).toHaveAttribute('aria-checked', 'false')
    expect(within(dialog).getByRole('radio', { name: '绿' })).toHaveAttribute('aria-checked', 'true')

    fireEvent.change(within(dialog).getByLabelText('账号名称'), { target: { value: '新邮箱' } })
    await userEvent.click(within(dialog).getByRole('radio', { name: '紫' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    const request = client.createAccount.mock.calls[0][0]
    expect(request.requestId).toMatch(uuidV4Pattern)
    expect(request.config).toMatchObject({
      displayName: '新邮箱', color: '#7c3aed', emailAddress: 'new@example.com', providerId: null,
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'synthetic-secret' } },
    })
  })

  it.each(['123456789@qq.com', 'synthetic@qq.com', 'synthetic@vip.qq.com', 'Synthetic@VIP.QQ.COM', 'synthetic@foxmail.com'])('saves %s with the QQ preset from only an address and authorization code', async (emailAddress) => {
    const { client, dialog, onCreated } = renderDialog(testClient(), [])
    await chooseQq(dialog, emailAddress.split('@')[1])
    expect(within(dialog).getByText('高级设置')).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('收发密码')).not.toBeInTheDocument()
    fillQqConnection(dialog, emailAddress)
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(await within(dialog).findByLabelText('账号名称')).toHaveValue(emailAddress)
    expect(within(dialog).getByRole('radio', { name: '不标识' })).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount).toHaveBeenCalledOnce()
    expect(client.createAccount.mock.calls[0][0].config).toMatchObject({
      emailAddress, providerId: 'qq', color: null, useProviderIcon: true,
      imap: { host: 'imap.qq.com', port: 993, tls: 'implicit', username: emailAddress },
      smtp: { host: 'smtp.qq.com', port: 465, tls: 'implicit', username: emailAddress },
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'syntheticcodeabc' } },
      route: { kind: 'inherit' },
    })
  })

  it('auto-picks an unused identification color when adding a second known-provider account', async () => {
    const { client, dialog, onCreated } = renderDialog()
    await chooseQq(dialog, 'qq')
    fillQqConnection(dialog, 'second@qq.com')
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    expect(within(dialog).getByRole('radio', { name: '绿' })).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config).toMatchObject({
      emailAddress: 'second@qq.com', providerId: 'qq', color: '#16a34a', useProviderIcon: true,
    })
  })

  it.each([
    'Synthetic@ICLOUD.COM', 'synthetic@me.com', 'synthetic@mac.com',
  ])('tests and saves %s with the iCloud endpoints and an unchanged app password', async (emailAddress) => {
    const { client, dialog, onCreated } = renderDialog()
    await chooseProvider(dialog, ICLOUD_PROVIDER)
    expect(within(dialog).getAllByText('应用专用密码')).toHaveLength(1)
    expect(within(dialog).getByLabelText('应用专用密码')).toHaveAttribute('placeholder', '输入应用专用密码')
    expect(within(dialog).queryByLabelText('授权码')).not.toBeInTheDocument()
    expect(within(dialog).getByText(ICLOUD_PROVIDER.setup!.description)).toHaveTextContent('双重认证')
    expect(within(dialog).getByText(ICLOUD_PROVIDER.setup!.credentialHint)).toHaveTextContent('撤销全部应用专用密码')
    await userEvent.click(within(dialog).getByRole('button', { name: '如何生成应用专用密码' }))
    expect(client.openProviderHelp).toHaveBeenCalledWith('icloud')
    fireEvent.change(within(dialog).getByLabelText('邮箱地址'), { target: { value: emailAddress } })
    fireEvent.change(within(dialog).getByLabelText('应用专用密码'), { target: { value: 'abcd-efgh-ijkl-mnop' } })
    await userEvent.click(within(dialog).getByRole('button', { name: '测试登录' }))
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith('收发均已通过', { description: '登录验证通过，尚未测试实际投递。' }))
    const expected = {
      emailAddress, providerId: 'icloud',
      imap: { host: 'imap.mail.me.com', port: 993, tls: 'implicit', username: emailAddress },
      smtp: { host: 'smtp.mail.me.com', port: 587, tls: 'startTls', username: emailAddress },
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'abcd-efgh-ijkl-mnop' } },
      route: { kind: 'inherit' },
    }
    expect(client.verifyDraftConnection.mock.calls[0][0]).toEqual(expected)
    expect(client.createAccount).not.toHaveBeenCalled()
    expect(client.queueSend).not.toHaveBeenCalled()
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(await within(dialog).findByLabelText('账号名称')).toHaveValue(emailAddress)
    expect(within(dialog).getByRole('switch', { name: '使用服务商图标' })).toBeChecked()
    expect(within(dialog).getByLabelText('账号名称').parentElement!.querySelector('img')).toHaveAttribute('src', ICLOUD_PROVIDER.logo)
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config).toMatchObject({ ...expected, useProviderIcon: true })
  })

  it.each(['Synthetic@GMAIL.COM', 'synthetic@googlemail.com', 'member@workspace.example'])('tests and saves %s with the Gmail endpoints and an app password', async (emailAddress) => {
    const { client, dialog, onCreated } = renderDialog()
    await chooseProvider(dialog, GMAIL_PROVIDER)
    expect(within(dialog).getByLabelText('应用专用密码')).toHaveAttribute('placeholder', '输入应用专用密码')
    expect(within(dialog).getByText(GMAIL_PROVIDER.setup!.description)).toHaveTextContent('两步验证')
    expect(within(dialog).getByText(GMAIL_PROVIDER.setup!.credentialHint)).toHaveTextContent('去掉中间的空格')
    await userEvent.click(within(dialog).getByRole('button', { name: '如何生成应用专用密码' }))
    expect(client.openProviderHelp).toHaveBeenCalledWith('gmail')
    fireEvent.change(within(dialog).getByLabelText('邮箱地址'), { target: { value: emailAddress } })
    fireEvent.change(within(dialog).getByLabelText('应用专用密码'), { target: { value: 'abcdefghijklmnop' } })
    await userEvent.click(within(dialog).getByRole('button', { name: '测试登录' }))
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith('收发均已通过', { description: '登录验证通过，尚未测试实际投递。' }))
    const expected = {
      emailAddress, providerId: 'gmail',
      imap: { host: 'imap.gmail.com', port: 993, tls: 'implicit', username: emailAddress },
      smtp: { host: 'smtp.gmail.com', port: 465, tls: 'implicit', username: emailAddress },
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'abcdefghijklmnop' } },
      route: { kind: 'inherit' },
    }
    expect(client.verifyDraftConnection.mock.calls[0][0]).toEqual(expected)
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(await within(dialog).findByLabelText('账号名称')).toHaveValue(emailAddress)
    expect(within(dialog).getByLabelText('账号名称').parentElement!.querySelector('img')).toHaveAttribute('src', GMAIL_PROVIDER.logo)
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config).toMatchObject({ ...expected, useProviderIcon: true })
  })

  it('allows switching Gmail SMTP to port 587 STARTTLS in Advanced settings for a Workspace address', async () => {
    const { client, dialog, onCreated } = renderDialog()
    await chooseProvider(dialog, GMAIL_PROVIDER)
    fireEvent.change(within(dialog).getByLabelText('邮箱地址'), { target: { value: 'member@workspace.example' } })
    fireEvent.change(within(dialog).getByLabelText('应用专用密码'), { target: { value: 'abcdefghijklmnop' } })
    await userEvent.click(within(dialog).getByText('高级设置'))
    const smtpPort = within(dialog).getByLabelText('SMTP 端口')
    expect(smtpPort).not.toHaveAttribute('readonly')
    fireEvent.change(smtpPort, { target: { value: '587' } })
    await userEvent.click(within(dialog).getByRole('combobox', { name: 'SMTP 连接安全' }))
    await userEvent.click(await screen.findByRole('option', { name: 'STARTTLS' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '测试登录' }))
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith('收发均已通过', { description: '登录验证通过，尚未测试实际投递。' }))
    const expected = {
      emailAddress: 'member@workspace.example', providerId: 'gmail',
      imap: { host: 'imap.gmail.com', port: 993, tls: 'implicit', username: 'member@workspace.example' },
      smtp: { host: 'smtp.gmail.com', port: 587, tls: 'startTls', username: 'member@workspace.example' },
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'abcdefghijklmnop' } },
      route: { kind: 'inherit' },
    }
    expect(client.verifyDraftConnection.mock.calls[0][0]).toEqual(expected)
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    expect(within(dialog).getByLabelText('SMTP 端口')).toHaveValue('587')
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config).toMatchObject({ ...expected, useProviderIcon: true })
  })

  it('keeps iCloud IMAP and SMTP username overrides through the profile step', async () => {
    const { client, dialog, onCreated } = renderDialog()
    await chooseProvider(dialog, ICLOUD_PROVIDER)
    fireEvent.change(within(dialog).getByLabelText('邮箱地址'), { target: { value: 'synthetic@me.com' } })
    fireEvent.change(within(dialog).getByLabelText('应用专用密码'), { target: { value: 'abcd-efgh-ijkl-mnop' } })
    await userEvent.click(within(dialog).getByText('高级设置'))
    fireEvent.change(within(dialog).getByLabelText('IMAP 登录用户名'), { target: { value: 'synthetic' } })
    fireEvent.change(within(dialog).getByLabelText('SMTP 登录用户名'), { target: { value: 'synthetic@icloud.com' } })
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    expect(within(dialog).getByLabelText('IMAP 登录用户名')).toHaveValue('synthetic')
    expect(within(dialog).getByLabelText('SMTP 登录用户名')).toHaveValue('synthetic@icloud.com')
    expect(within(dialog).getByLabelText('应用专用密码')).toHaveValue('abcd-efgh-ijkl-mnop')
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config).toMatchObject({
      emailAddress: 'synthetic@me.com', imap: { username: 'synthetic' }, smtp: { username: 'synthetic@icloud.com' },
    })
  })

  it('keeps a custom domain in manual setup and clears its rejected iCloud app password', async () => {
    const { client, dialog } = renderDialog()
    await chooseProvider(dialog, ICLOUD_PROVIDER)
    fireEvent.change(within(dialog).getByLabelText('邮箱地址'), { target: { value: 'synthetic@example.com' } })
    fireEvent.change(within(dialog).getByLabelText('应用专用密码'), { target: { value: 'abcd-efgh-ijkl-mnop' } })
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveAttribute('aria-invalid', 'true')
    expect(within(dialog).getByLabelText('应用专用密码')).toHaveValue('')
    expect(dialog).toHaveTextContent('iCloud+ 自定义域名请使用手动配置')
    expect(within(dialog).queryByLabelText('账号名称')).not.toBeInTheDocument()
    expect(client.createAccount).not.toHaveBeenCalled()
  })

  it('updates iCloud app-password labels, placeholders and help when switching languages', async () => {
    const { dialog } = renderDialog()
    await chooseProvider(dialog, ICLOUD_PROVIDER)
    try {
      await act(async () => { await i18n.changeLanguage('en') })
      expect(within(dialog).getByText('Connect iCloud Mail')).toBeInTheDocument()
      expect(within(dialog).getAllByText('App-specific password')).toHaveLength(1)
      expect(within(dialog).getByLabelText('App-specific password')).toHaveAttribute('placeholder', 'Enter your app-specific password')
      expect(within(dialog).getByRole('button', { name: 'How to generate an app-specific password' })).toBeInTheDocument()
      expect(dialog).toHaveTextContent('two-factor authentication')
      expect(within(dialog).queryByLabelText('Authorization code')).not.toBeInTheDocument()
    } finally {
      await act(async () => { await i18n.changeLanguage('zh-CN') })
    }
    expect(within(dialog).getByLabelText('应用专用密码')).toHaveAttribute('placeholder', '输入应用专用密码')
  })

  it.each([
    { provider: NETEASE_163_PROVIDER, emailAddress: 'Synthetic@163.COM', domain: '163.com' },
    { provider: NETEASE_126_PROVIDER, emailAddress: 'Synthetic@126.COM', domain: '126.com' },
    { provider: NETEASE_YEAH_PROVIDER, emailAddress: 'Synthetic@YEAH.NET', domain: 'yeah.net' },
    { provider: MAIL_139_PROVIDER, emailAddress: 'Synthetic@139.COM', domain: '139.com' },
  ])('adds $provider.id through the authorization-code flow and keeps the original login identity', async ({ provider, emailAddress, domain }) => {
    const { client, dialog, onCreated } = renderDialog()
    await chooseProvider(dialog, provider)
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveAttribute('placeholder', `you@${domain}`)
    expect(within(dialog).getByText('高级设置')).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('收发密码')).not.toBeInTheDocument()
    if (provider === MAIL_139_PROVIDER) {
      expect(within(dialog).getByText(provider.setup!.description)).toHaveTextContent('广电号码暂不支持')
      expect(within(dialog).getByText(provider.setup!.credentialHint)).toHaveTextContent('90 天')
      expect(within(dialog).getByText(provider.setup!.emailHint)).toHaveTextContent('分别修改 IMAP / SMTP 登录用户名')
    }
    await userEvent.click(within(dialog).getByRole('button', { name: '如何获取授权码' }))
    expect(client.openProviderHelp).toHaveBeenCalledWith(provider.id)
    fillQqConnection(dialog, emailAddress)
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    const preference = await within(dialog).findByRole('switch', { name: '使用服务商图标' })
    expect(preference).toBeChecked()
    expect(within(dialog).getByRole('radio', { name: '绿' })).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(preference)
    expect(within(dialog).getByRole('radio', { name: '绿' })).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue(emailAddress)
    expect(within(dialog).getByLabelText('授权码')).toHaveValue('syntheticcodeabc')
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(await within(dialog).findByRole('switch', { name: '使用服务商图标' })).not.toBeChecked()
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount).toHaveBeenCalledOnce()
    expect(client.createAccount.mock.calls[0][0].config).toMatchObject({
      emailAddress, providerId: provider.id, color: '#16a34a', useProviderIcon: false,
      imap: { host: `imap.${domain}`, port: 993, tls: 'implicit', username: emailAddress },
      smtp: { host: `smtp.${domain}`, port: 465, tls: 'implicit', username: emailAddress },
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'syntheticcodeabc' } },
      route: { kind: 'inherit' },
    })
  })

  it('adds an @189.cn mailbox with the client-specific password flow and reviewed endpoints', async () => {
    const { client, dialog, onCreated } = renderDialog()
    await chooseProvider(dialog, MAIL_189_PROVIDER)
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveAttribute('placeholder', 'you@189.cn')
    expect(within(dialog).getByLabelText('客户端专用密码')).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('授权码')).not.toBeInTheDocument()
    expect(within(dialog).getByText(MAIL_189_PROVIDER.setup!.description)).toHaveTextContent('设置 → 安全')
    expect(within(dialog).getByText(MAIL_189_PROVIDER.setup!.emailHint)).toHaveTextContent('企业邮箱请使用手动配置')
    await userEvent.click(within(dialog).getByRole('button', { name: '如何获取客户端专用密码' }))
    expect(client.openProviderHelp).toHaveBeenCalledWith('189')
    fireEvent.change(within(dialog).getByLabelText('邮箱地址'), { target: { value: 'Synthetic@189.CN' } })
    fireEvent.change(within(dialog).getByLabelText('客户端专用密码'), { target: { value: 'synthetic-client-password' } })
    await userEvent.click(within(dialog).getByText('高级设置'))
    fireEvent.change(within(dialog).getByLabelText('IMAP 登录用户名'), { target: { value: 'synthetic-phone-login' } })
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config).toMatchObject({
      emailAddress: 'Synthetic@189.CN', providerId: '189',
      imap: { host: 'imap.189.cn', port: 993, tls: 'implicit', username: 'synthetic-phone-login' },
      smtp: { host: 'smtp.189.cn', port: 465, tls: 'implicit', username: 'Synthetic@189.CN' },
      authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'synthetic-client-password' } },
    })
  })

  it.each([
    { provider: NETEASE_163_PROVIDER, emailAddress: 'synthetic@126.com' },
    { provider: NETEASE_126_PROVIDER, emailAddress: 'synthetic@163.com' },
    { provider: NETEASE_YEAH_PROVIDER, emailAddress: 'synthetic@163.com' },
    { provider: MAIL_139_PROVIDER, emailAddress: 'synthetic@sub.139.com' },
  ])('keeps an unsupported domain out of $provider.id and clears its entered authorization code', async ({ provider, emailAddress }) => {
    const { client, dialog } = renderDialog()
    await chooseProvider(dialog, provider)
    fillQqConnection(dialog, emailAddress)
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveAttribute('aria-invalid', 'true')
    expect(within(dialog).getByLabelText('授权码')).toHaveValue('')
    expect(within(dialog).queryByLabelText('账号名称')).not.toBeInTheDocument()
    expect(client.createAccount).not.toHaveBeenCalled()
  })

  it('adds a POP3 mailbox through its own step without IMAP or SMTP endpoints', async () => {
    const { client, dialog, onCreated } = renderDialog(testClient(), [])
    await userEvent.click(within(dialog).getByRole('radio', { name: 'POP3' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))

    // The POP3 step asks only for the receive server and its password.
    expect(within(dialog).getByLabelText('POP3 主机')).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('IMAP 主机')).not.toBeInTheDocument()
    expect(within(dialog).queryByLabelText('SMTP 主机')).not.toBeInTheDocument()
    expect(within(dialog).getByRole('switch', { name: '用 SMTP 发信' })).not.toBeChecked()

    for (const [label, value] of Object.entries({
      '邮箱地址': 'old@pop3.example.com', 'POP3 主机': 'pop3.example.com', '收信密码': 'synthetic-secret',
    })) fireEvent.change(within(dialog).getByLabelText(label), { target: { value } })

    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))

    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    const config = client.createAccount.mock.calls[0][0].config as Record<string, unknown>
    expect(config).toMatchObject({
      emailAddress: 'old@pop3.example.com', providerId: 'pop3', backend: 'pop3',
      pop3: {
        host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'old@pop3.example.com',
        leaveOnServer: 'keepForever', deleteOnServerWhenDeletedLocally: false,
      },
      authentication: { kind: 'password', mode: 'pop3', password: { action: 'replace', value: 'synthetic-secret' }, smtpPassword: null },
    })
    expect(config).not.toHaveProperty('imap')
    expect(config).not.toHaveProperty('smtp')
  })

  it('updates the 139 authorization-code guidance when switching languages', async () => {
    const { dialog } = renderDialog()
    await chooseProvider(dialog, MAIL_139_PROVIDER)
    try {
      await act(async () => { await i18n.changeLanguage('en') })
      expect(within(dialog).getByText('Connect 139 Mail')).toBeInTheDocument()
      expect(within(dialog).getByText(MAIL_139_PROVIDER.setup!.description)).toHaveTextContent('China Broadnet numbers currently cannot enable authorization codes')
      expect(within(dialog).getByText(MAIL_139_PROVIDER.setup!.credentialHint)).toHaveTextContent('valid for 90 days')
      expect(within(dialog).getByText(MAIL_139_PROVIDER.setup!.emailHint)).toHaveTextContent('edit the IMAP and SMTP login usernames separately in Advanced settings')
      await act(async () => { await i18n.changeLanguage('zh-CN') })
      expect(within(dialog).getByText('连接 139 邮箱')).toBeInTheDocument()
      expect(within(dialog).getByText(MAIL_139_PROVIDER.setup!.credentialHint)).toHaveTextContent('以网页显示的到期日为准')
    } finally {
      await act(async () => { await i18n.changeLanguage('zh-CN') })
    }
  })

  it('discards a NetEase authorization code and advanced overrides when choosing a different provider', async () => {
    const { client, dialog } = renderDialog()
    await chooseProvider(dialog, NETEASE_163_PROVIDER)
    fillQqConnection(dialog, 'synthetic@163.com')
    await userEvent.click(within(dialog).getByText('高级设置'))
    fireEvent.change(within(dialog).getByLabelText('IMAP 主机'), { target: { value: 'imap.override.example' } })
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '放弃修改' }))
    await chooseProvider(dialog, NETEASE_126_PROVIDER)
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue('')
    expect(within(dialog).getByLabelText('授权码')).toHaveValue('')
    await userEvent.click(within(dialog).getByText('高级设置'))
    expect(within(dialog).getByLabelText('IMAP 主机')).toHaveValue('imap.126.com')
    expect(client.createAccount).not.toHaveBeenCalled()
  })

  it.each([NETEASE_163_PROVIDER, NETEASE_126_PROVIDER, NETEASE_YEAH_PROVIDER, MAIL_139_PROVIDER])('returns a rejected $id credential to an empty field while preserving the address', async (provider) => {
    const client = testClient()
    client.createAccount.mockRejectedValue(new MailxClientError({ code: 'validation', field: 'sharedPassword', message: 'PRIVATE_SYNTHETIC_SERVER_RESPONSE' }))
    const { dialog } = renderDialog(client)
    await chooseProvider(dialog, provider)
    const emailAddress = `synthetic@${provider.preset!.domains[0]}`
    fillQqConnection(dialog, emailAddress)
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    expect(await within(dialog).findByLabelText('授权码')).toHaveValue('')
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue(emailAddress)
    expect(within(dialog).getByLabelText('授权码')).toHaveAttribute('aria-invalid', 'true')
    expect(dialog).not.toHaveTextContent('PRIVATE_SYNTHETIC_SERVER_RESPONSE')
    expect(client.createAccount).toHaveBeenCalledOnce()
  })

  it('keeps an opted-out provider icon choice when returning through the connection step', async () => {
    const { client, dialog, onCreated } = renderDialog()
    await chooseQq(dialog)
    fillQqConnection(dialog)
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    const preference = await within(dialog).findByRole('switch', { name: '使用服务商图标' })
    expect(preference).toBeChecked()
    await userEvent.click(preference)
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(await within(dialog).findByRole('switch', { name: '使用服务商图标' })).not.toBeChecked()
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config).toMatchObject({ providerId: 'qq', color: '#16a34a', useProviderIcon: false })
  })

  it.each([
    { initial: 'manual' as const, initialColor: '蓝', next: 'qq' as const, nextColor: '不标识', expectedColor: null },
    { initial: 'qq' as const, initialColor: '不标识', next: 'manual' as const, nextColor: '蓝', expectedColor: '#2563eb' },
  ])('updates the untouched color default when adding the first account and switching from $initial to $next', async ({ initial, initialColor, next, nextColor, expectedColor }) => {
    const { client, dialog, onCreated } = renderDialog(testClient(), [])
    await toProfile(dialog, initial)
    expect(within(dialog).getByRole('radio', { name: initialColor })).toHaveAttribute('aria-checked', 'true')
    await backToProviders(dialog)
    await toProfile(dialog, next)
    expect(within(dialog).getByRole('radio', { name: nextColor })).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config.color).toBe(expectedColor)
  })

  it.each([
    { initial: 'qq' as const, next: 'manual' as const, choice: '紫', expectedColor: '#7c3aed' },
    { initial: 'qq' as const, next: 'manual' as const, choice: '不标识', expectedColor: null },
    { initial: 'manual' as const, next: 'qq' as const, choice: '不标识', expectedColor: null },
  ])('keeps an explicit $choice choice across connection steps and a switch from $initial to $next', async ({ initial, next, choice, expectedColor }) => {
    const { client, dialog, onCreated } = renderDialog()
    await toProfile(dialog, initial)
    await userEvent.click(within(dialog).getByRole('radio', { name: choice }))
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(await within(dialog).findByRole('radio', { name: choice })).toHaveAttribute('aria-checked', 'true')
    await backToProviders(dialog)
    await toProfile(dialog, next)
    expect(within(dialog).getByRole('radio', { name: choice })).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config.color).toBe(expectedColor)
  })

  it.each([
    { method: 'qq' as const, choice: '紫', defaultColor: '绿' },
    { method: 'manual' as const, choice: '不标识', defaultColor: '绿' },
  ])('resets an explicit $choice choice on a fresh $method opening', async ({ method, choice, defaultColor }) => {
    const props = { client: testClient(), accounts: [exampleAccount({ color: '#2563eb' })], onClose: vi.fn(), onCreated: vi.fn() }
    const { rerender } = render(<AddAccountDialog {...props} open />)
    await toProfile(screen.getByRole('dialog'), method)
    await userEvent.click(screen.getByRole('radio', { name: choice }))
    rerender(<AddAccountDialog {...props} open={false} />)
    rerender(<AddAccountDialog {...props} open />)
    await toProfile(screen.getByRole('dialog'), method)
    expect(screen.getByRole('radio', { name: defaultColor })).toHaveAttribute('aria-checked', 'true')
    expect(screen.getByRole('radio', { name: choice })).toHaveAttribute('aria-checked', 'false')
  })

  it('retains the QQ address and authorization code when returning from the profile', async () => {
    const { dialog } = renderDialog()
    await chooseQq(dialog)
    fillQqConnection(dialog, 'synthetic@foxmail.com')
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue('synthetic@foxmail.com')
    expect(within(dialog).getByLabelText('授权码')).toHaveValue('syntheticcodeabc')
  })

  it('keeps a non-QQ mailbox out of the QQ preset and clears its authorization code after validation', async () => {
    const { client, dialog } = renderDialog()
    await chooseQq(dialog)
    fillQqConnection(dialog, 'synthetic@example.com')
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveAttribute('aria-invalid', 'true')
    expect(within(dialog).getByLabelText('授权码')).toHaveValue('')
    expect(within(dialog).queryByLabelText('账号名称')).not.toBeInTheDocument()
    expect(client.createAccount).not.toHaveBeenCalled()
  })

  it('returns a rejected QQ credential to an empty authorization-code field without losing the address', async () => {
    const client = testClient()
    client.createAccount.mockRejectedValue(new MailxClientError({ code: 'validation', field: 'sharedPassword', message: '凭证无效。' }))
    const { dialog } = renderDialog(client)
    await chooseQq(dialog)
    fillQqConnection(dialog)
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    expect(await within(dialog).findByLabelText('授权码')).toHaveValue('')
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue('synthetic@qq.com')
    expect(within(dialog).getByLabelText('授权码')).toHaveAttribute('aria-invalid', 'true')
  })

  it('sends the sender name with the new account, empty by default', async () => {
    const { client, dialog, onCreated } = renderDialog()
    await toProfile(dialog)
    const field = within(dialog).getByLabelText('发件人名称')
    expect(field).toHaveValue('')
    expect(field).toHaveAttribute('placeholder', '收件人看到的名字，可留空')
    fireEvent.change(field, { target: { value: ' 林薇 ' } })
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config.senderName).toBe('林薇')
  })

  it('sends no sender name when the field is left empty', async () => {
    const { client, dialog, onCreated } = renderDialog()
    await toProfile(dialog)
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    expect(client.createAccount.mock.calls[0][0].config.senderName).toBeNull()
  })

  it('shows a rejected sender name on the profile step', async () => {
    const client = testClient()
    client.createAccount.mockRejectedValue(new MailxClientError({ code: 'validation', field: 'senderName', message: '发件人名称过长。' }))
    const { dialog } = renderDialog(client)
    await toProfile(dialog)
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    expect(await within(dialog).findByText('配置参数无效，请检查标记的字段。')).toBeInTheDocument()
    expect(within(dialog).getByLabelText('发件人名称')).toHaveAttribute('aria-invalid', 'true')
    expect(within(dialog).queryByLabelText('IMAP 主机')).not.toBeInTheDocument()
  })

  it('keeps the connection, password included, when going back from the last step', async () => {
    const { dialog } = renderDialog()
    await toProfile(dialog)
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    expect(within(dialog).getByLabelText('IMAP 主机')).toHaveValue('imap.example.com')
    expect(within(dialog).getByLabelText('收发密码')).toHaveValue('synthetic-secret')
  })

  it.each(['紫', '不标识'])('returns to a rejected connection without losing an explicit %s choice', async (choice) => {
    const client = testClient()
    client.createAccount.mockRejectedValue(new MailxClientError({ code: 'validation', field: 'imap.host', message: '无法使用这个主机。' }))
    const { dialog } = renderDialog(client)
    await toProfile(dialog)
    await userEvent.click(within(dialog).getByRole('radio', { name: choice }))
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    expect(await within(dialog).findByLabelText('IMAP 主机')).toHaveAccessibleDescription('请填写主机名或 IP 地址，不要包含协议、路径、用户名或密码。')
    expect(within(dialog).getByLabelText('IMAP 主机')).toHaveAttribute('aria-invalid', 'true')
    // The password went out with the failed request and must be entered again.
    expect(within(dialog).getByLabelText('收发密码')).toHaveValue('')
    fillConnection(dialog)
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(await within(dialog).findByRole('radio', { name: choice })).toHaveAttribute('aria-checked', 'true')
  })

  it('requires a name before finishing', async () => {
    const { client, dialog } = renderDialog()
    await toProfile(dialog)
    fireEvent.change(within(dialog).getByLabelText('账号名称'), { target: { value: '  ' } })
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    expect(within(dialog).getByText('请填写账号名称。')).toBeInTheDocument()
    expect(client.createAccount).not.toHaveBeenCalled()
  })

  it('confirms before discarding a started connection', async () => {
    const { dialog, onClose } = renderDialog()
    await chooseImap(dialog)
    fireEvent.change(within(dialog).getByLabelText('邮箱地址'), { target: { value: 'draft@example.com' } })
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    const confirm = await screen.findByRole('alertdialog')
    await userEvent.click(within(confirm).getByRole('button', { name: '继续编辑' }))
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue('draft@example.com')

    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' })
    await userEvent.click(await screen.findByRole('button', { name: '放弃修改' }))
    expect(onClose).toHaveBeenCalledOnce()
  })

  it('goes back to the providers without a prompt when nothing was typed, keeping the choice', async () => {
    const { dialog } = renderDialog()
    await chooseImap(dialog)
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    expect(within(dialog).getByRole('radio', { name: /IMAP\/SMTP/ })).toBeChecked()
    expect(within(dialog).getByRole('button', { name: '下一步' })).toBeEnabled()
  })

  it('clears a hidden choice and keeps next disabled after clearing the search', async () => {
    const { dialog } = renderDialog()
    await userEvent.click(within(dialog).getByRole('radio', { name: /IMAP\/SMTP/ }))
    const search = within(dialog).getByRole('searchbox', { name: '搜索邮箱服务商' })
    fireEvent.change(search, { target: { value: 'not-a-provider' } })
    expect(within(dialog).queryByRole('radio')).not.toBeInTheDocument()
    expect(within(dialog).getByRole('status')).toHaveTextContent('没有找到匹配的服务商')
    expect(within(dialog).getByRole('button', { name: '下一步' })).toBeDisabled()
    fireEvent.change(search, { target: { value: '' } })
    expect(within(dialog).getByRole('radio', { name: /IMAP\/SMTP/ })).not.toBeChecked()
    expect(within(dialog).getByRole('button', { name: '下一步' })).toBeDisabled()
  })

  it('keeps the query and choice when returning, and resets them on a fresh opening', async () => {
    const client = testClient()
    const props = { client, accounts: [], onClose: vi.fn(), onCreated: vi.fn() }
    const { rerender } = render(<AddAccountDialog {...props} open />)
    const search = screen.getByRole('searchbox', { name: '搜索邮箱服务商' })
    fireEvent.change(search, { target: { value: ' imap ' } })
    await chooseImap(screen.getByRole('dialog'))
    await userEvent.click(screen.getByRole('button', { name: '上一步' }))
    expect(screen.getByRole('searchbox')).toHaveValue(' imap ')
    expect(screen.getByRole('radio', { name: /IMAP\/SMTP/ })).toBeChecked()
    rerender(<AddAccountDialog {...props} open={false} />)
    rerender(<AddAccountDialog {...props} open />)
    expect(screen.getByRole('searchbox')).toHaveValue('')
    expect(screen.getByRole('radio', { name: /IMAP\/SMTP/ })).not.toBeChecked()
  })

  it('opens the connection step by double clicking a provider row', async () => {
    const { dialog } = renderDialog()
    await userEvent.dblClick(within(dialog).getByText('手动配置其他邮箱'))
    expect(within(dialog).getByLabelText('邮箱地址')).toBeInTheDocument()
    expect(within(dialog).getByText('第 2 步，共 3 步')).toBeInTheDocument()
  })

  it('clears a choice hidden by a language change and does not restore it when switching back', async () => {
    const { dialog } = renderDialog()
    await userEvent.click(within(dialog).getByRole('radio', { name: 'IMAP/SMTP' }))
    fireEvent.change(within(dialog).getByRole('searchbox'), { target: { value: '手动配置' } })
    expect(within(dialog).getByRole('button', { name: '下一步' })).toBeEnabled()
    try {
      await act(async () => { await i18n.changeLanguage('en') })
      expect(within(dialog).queryByRole('radio')).not.toBeInTheDocument()
      expect(within(dialog).getByRole('button', { name: 'Next' })).toBeDisabled()
      await act(async () => { await i18n.changeLanguage('zh-CN') })
      expect(within(dialog).getByRole('radio', { name: 'IMAP/SMTP' })).not.toBeChecked()
      expect(within(dialog).getByRole('button', { name: '下一步' })).toBeDisabled()
    } finally {
      await act(async () => { await i18n.changeLanguage('zh-CN') })
    }
  })

  it('validates the retained choice when returning after a language change', async () => {
    const { dialog } = renderDialog()
    fireEvent.change(within(dialog).getByRole('searchbox'), { target: { value: '手动配置' } })
    await chooseImap(dialog)
    try {
      await act(async () => { await i18n.changeLanguage('en') })
      await userEvent.click(within(dialog).getByRole('button', { name: 'Back' }))
      expect(within(dialog).getByRole('searchbox')).toHaveValue('手动配置')
      expect(within(dialog).queryByRole('radio')).not.toBeInTheDocument()
      expect(within(dialog).getByRole('button', { name: 'Next' })).toBeDisabled()
      await act(async () => { await i18n.changeLanguage('zh-CN') })
      expect(within(dialog).getByRole('radio', { name: 'IMAP/SMTP' })).not.toBeChecked()
    } finally {
      await act(async () => { await i18n.changeLanguage('zh-CN') })
    }
  })

  describe('browser sign-in providers', () => {
    const SESSION = 'dddddddd-dddd-4ddd-8ddd-dddddddddddd'

    /** Picks an entry and moves to step 2, where there is no address to type yet. */
    async function toSignInStep(dialog: HTMLElement, provider: MailProvider) {
      fireEvent.change(within(dialog).getByRole('searchbox'), { target: { value: provider.name } })
      await userEvent.click(within(dialog).getByRole('radio', { name: provider.name }))
      await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
      return within(dialog).findByRole('button', { name: '在浏览器中登录' })
    }
    const name = (dialog: HTMLElement) => within(dialog).getByLabelText('账号名称')

    it('shows the help under the Microsoft entries', async () => {
      const { dialog } = renderDialog()
      fireEvent.change(within(dialog).getByRole('searchbox'), { target: { value: 'outlook' } })
      expect(within(dialog).getByText(/无需在 Outlook 设置中手动开启 IMAP/)).toBeInTheDocument()
      expect(within(dialog).getByText(/公司自己搭建的 Exchange 服务器/)).toBeInTheDocument()
    })

    it('goes straight to signing in: no address, servers, password or login test on step 2', async () => {
      const { dialog } = renderDialog()
      await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER)
      expect(within(dialog).getByText('第 2 步，共 3 步')).toBeInTheDocument()
      expect(within(dialog).getByText('添加 Outlook 邮箱')).toBeInTheDocument()
      expect(within(dialog).getByText('MailX 会在浏览器中打开微软的登录页面。')).toBeInTheDocument()
      expect(within(dialog).queryByLabelText('邮箱地址')).not.toBeInTheDocument()
      expect(within(dialog).queryByLabelText('IMAP 主机')).not.toBeInTheDocument()
      expect(within(dialog).queryByLabelText('收发密码')).not.toBeInTheDocument()
      expect(within(dialog).queryByRole('button', { name: '测试登录' })).not.toBeInTheDocument()
      // The usual network settings stay available: sign-in uses the same route.
      await userEvent.click(within(dialog).getByText('高级设置'))
      expect(within(dialog).getByLabelText('连接方式')).toBeInTheDocument()
    })

    it.each([[MICROSOFT_PERSONAL_PROVIDER, 'lin@outlook.com'], [MICROSOFT_WORK_PROVIDER, 'lin@contoso.com']])('learns the address from the sign-in for %s, names the account after it and creates it from the session', async (provider, address) => {
      const client = testClient()
      client.finishOAuthAccount.mockResolvedValue({ kind: 'verified', emailAddress: address })
      const { dialog, onCreated } = renderDialog(client, [])
      await userEvent.click(await toSignInStep(dialog, provider))
      expect(await within(dialog).findByText('第 3 步，共 3 步')).toBeInTheDocument()
      expect(client.beginOAuthAccount).toHaveBeenCalledExactlyOnceWith({ providerId: provider.id, route: { kind: 'inherit' } })
      expect(client.verifyDraftConnection).not.toHaveBeenCalled()
      expect(name(dialog)).toHaveValue(address)
      expect(within(dialog).getByText(`邮箱：${address}`)).toBeInTheDocument()
      // The last step is the usual naming step with its usual button.
      expect(within(dialog).queryByRole('button', { name: '在浏览器中登录' })).not.toBeInTheDocument()
      fireEvent.change(name(dialog), { target: { value: '我的邮箱' } })
      await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
      await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
      expect(client.createAccount).not.toHaveBeenCalled()
      const request = client.createOAuthAccount.mock.calls[0][0]
      expect(request.sessionId).toBe(SESSION)
      expect(request.requestId).toMatch(/^[0-9a-f-]{36}$/)
      // Only the profile comes from the page; the host takes the rest from the session.
      expect(request).toEqual({ sessionId: SESSION, requestId: request.requestId, profile: { displayName: '我的邮箱', color: null, senderName: null, useProviderIcon: true, syncWindow: null, syncInterval: null, offlineWindow: null } })
    })

    it('allows overriding the sign-in route to direct under Advanced settings', async () => {
      const client = testClient()
      client.finishOAuthAccount.mockResolvedValue({ kind: 'verified', emailAddress: 'lin@outlook.com' })
      const { dialog } = renderDialog(client, [])
      const signInButton = await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER)
      await userEvent.click(within(dialog).getByText('高级设置'))
      await userEvent.click(within(dialog).getByRole('combobox', { name: '连接方式' }))
      await userEvent.click(await screen.findByRole('option', { name: '保持直连' }))
      await userEvent.click(signInButton)
      expect(await within(dialog).findByText('第 3 步，共 3 步')).toBeInTheDocument()
      expect(client.beginOAuthAccount).toHaveBeenCalledExactlyOnceWith({ providerId: 'microsoft-personal', route: { kind: 'direct' } })
    })

    it('asks for the address, prefilled, when the mail server will not open the sign-in name, without another browser trip', async () => {
      const client = testClient()
      client.finishOAuthAccount.mockResolvedValue({ kind: 'needsMailbox', suggestion: 'lin.alias@outlook.com' })
      const { dialog } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      const notice = await within(dialog).findByText(/没能用这个微软账号的登录名打开邮箱/)
      expect(notice).toHaveTextContent(/@outlook\.com/)
      expect(notice).toHaveTextContent(/访问微软服务/)
      const field = within(dialog).getByLabelText('邮箱地址')
      expect(field).toHaveValue('lin.alias@outlook.com')
      expect(within(dialog).getByText('第 2 步，共 3 步')).toBeInTheDocument()
      expect(within(dialog).queryByRole('button', { name: '在浏览器中登录' })).not.toBeInTheDocument()
      fireEvent.change(field, { target: { value: ' real@outlook.com ' } })
      await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
      expect(await within(dialog).findByText('第 3 步，共 3 步')).toBeInTheDocument()
      expect(client.confirmOAuthMailbox).toHaveBeenCalledExactlyOnceWith({ sessionId: SESSION, emailAddress: 'real@outlook.com' })
      // The sign-in is reused: the browser was opened once.
      expect(client.beginOAuthAccount).toHaveBeenCalledOnce()
      expect(client.finishOAuthAccount).toHaveBeenCalledOnce()
      expect(name(dialog)).toHaveValue('real@outlook.com')
      expect(within(dialog).getByText('邮箱：real@outlook.com')).toBeInTheDocument()
    })

    it('starts with an empty address field when the sign-in offered none, and needs a typed address to go on', async () => {
      const client = testClient()
      client.finishOAuthAccount.mockResolvedValue({ kind: 'needsMailbox', suggestion: null })
      const { dialog } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_WORK_PROVIDER))
      const field = await within(dialog).findByLabelText('邮箱地址')
      expect(within(dialog).getByText(/微软登录已完成，但未返回邮箱地址/)).toBeInTheDocument()
      expect(within(dialog).queryByText(/没能用这个微软账号的登录名打开邮箱/)).not.toBeInTheDocument()
      expect(field).toHaveValue('')
      expect(within(dialog).getByRole('button', { name: '下一步' })).toBeDisabled()
      fireEvent.change(field, { target: { value: 'lin@contoso.com' } })
      expect(within(dialog).getByRole('button', { name: '下一步' })).toBeEnabled()
    })

    it('keeps the address field and shows the plain refusal text when the typed address is refused, then accepts a corrected one', async () => {
      const client = testClient()
      client.finishOAuthAccount.mockResolvedValue({ kind: 'needsMailbox', suggestion: 'alias@outlook.com' })
      client.confirmOAuthMailbox
        .mockRejectedValueOnce(new MailxClientError({ code: 'oauthMailboxRefused', message: '', field: null }))
        .mockResolvedValueOnce({ kind: 'verified', emailAddress: 'right@outlook.com' })
      const { dialog } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      await userEvent.click(await within(dialog).findByRole('button', { name: '下一步' }))
      expect(await within(dialog).findByText(/无法用这个微软账号打开该邮箱/)).toBeInTheDocument()
      const field = within(dialog).getByLabelText('邮箱地址')
      expect(field).toHaveAttribute('aria-invalid', 'true')
      expect(within(dialog).getByText('第 2 步，共 3 步')).toBeInTheDocument()
      fireEvent.change(field, { target: { value: 'right@outlook.com' } })
      expect(within(dialog).queryByText(/无法用这个微软账号打开该邮箱/)).not.toBeInTheDocument()
      await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
      expect(await within(dialog).findByText('第 3 步，共 3 步')).toBeInTheDocument()
      expect(client.beginOAuthAccount).toHaveBeenCalledOnce()
    })

    it('goes back to signing in with the reason when the sign-in session ran out while asking for the address', async () => {
      const client = testClient()
      client.finishOAuthAccount.mockResolvedValue({ kind: 'needsMailbox', suggestion: null })
      client.confirmOAuthMailbox.mockRejectedValue(new MailxClientError({ code: 'oauthSessionExpired', message: '', field: null }))
      const { dialog } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      fireEvent.change(await within(dialog).findByLabelText('邮箱地址'), { target: { value: 'x@outlook.com' } })
      await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
      expect(await within(dialog).findByRole('alert')).toHaveTextContent('这次登录已超时，请重新登录。')
      expect(within(dialog).getByRole('button', { name: '在浏览器中登录' })).toBeEnabled()
      expect(within(dialog).queryByLabelText('邮箱地址')).not.toBeInTheDocument()
    })

    it('shows a waiting state while the browser is open and cancels the session on request', async () => {
      const client = testClient()
      let release: (reason: unknown) => void = () => undefined
      client.finishOAuthAccount.mockImplementation(() => new Promise((_resolve, reject) => { release = reject }))
      client.cancelOAuthAccount.mockImplementation(async () => { release(new MailxClientError({ code: 'oauthSessionExpired', message: '', field: null })) })
      const { dialog, onCreated } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      expect(await within(dialog).findByText('请在浏览器中完成登录')).toBeInTheDocument()
      await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))
      await waitFor(() => expect(client.cancelOAuthAccount).toHaveBeenCalledWith(SESSION))
      await waitFor(() => expect(within(dialog).queryByText('请在浏览器中完成登录')).not.toBeInTheDocument())
      // Canceling is not an error, and the user can try again.
      expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
      expect(within(dialog).getByRole('button', { name: '在浏览器中登录' })).toBeEnabled()
      expect(onCreated).not.toHaveBeenCalled()
    })

    it.each([
      ['oauthUsePersonalEntry', /请改用“Outlook”入口添加/],
      ['oauthUseOrganizationEntry', /请改用“Microsoft 365 \/ Exchange”入口添加/],
      ['oauthAuthorizationDenied', /登录时没有允许 MailX 访问邮箱/],
      ['oauthNetwork', /暂时连不上邮箱服务商/],
    ] as const)('shows a plain message on step 2 for %s and lets the user sign in again', async (code, text) => {
      const client = testClient()
      client.finishOAuthAccount.mockRejectedValue(new MailxClientError({ code, message: '', field: null }))
      const { dialog, onCreated } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      expect(await within(dialog).findByRole('alert')).toHaveTextContent(text)
      expect(within(dialog).getByText('第 2 步，共 3 步')).toBeInTheDocument()
      expect(within(dialog).getByRole('button', { name: '在浏览器中登录' })).toBeEnabled()
      expect(onCreated).not.toHaveBeenCalled()
    })

    it.each([
      ['oauthMailboxTls', /浏览器授权已完成，但与邮件服务器建立安全连接失败/],
      ['oauthMailboxProxy', /浏览器授权已完成，但无法通过所设代理连接邮件服务器/],
    ] as const)('separates post-auth mail server failure %s and opens advanced route settings', async (code, text) => {
      const client = testClient()
      client.finishOAuthAccount.mockRejectedValue(new MailxClientError({ code, message: '', field: null }))
      const { dialog, onCreated } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      expect(await within(dialog).findByRole('alert')).toHaveTextContent(text)
      expect(dialog.querySelector('details')?.open).toBe(true)
      expect(onCreated).not.toHaveBeenCalled()
    })

    it('cancels the live OAuth session when confirmOAuthMailbox fails with a mailbox connection error', async () => {
      const client = testClient()
      client.finishOAuthAccount.mockResolvedValue({ kind: 'needsMailbox', suggestion: 'alias@outlook.com' })
      client.confirmOAuthMailbox.mockRejectedValueOnce(new MailxClientError({ code: 'oauthMailboxTls', message: '', field: null }))
      const { dialog } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      await userEvent.click(await within(dialog).findByRole('button', { name: '下一步' }))
      expect(await within(dialog).findByRole('alert')).toHaveTextContent(/浏览器授权已完成，但与邮件服务器建立安全连接失败/)
      expect(client.cancelOAuthAccount).toHaveBeenCalledWith(SESSION)
      expect(dialog.querySelector('details')?.open).toBe(true)
    })

    it('ends the signed-in session when going back from the naming step, and signing in again starts a new one', async () => {
      const client = testClient()
      client.finishOAuthAccount.mockResolvedValue({ kind: 'verified', emailAddress: 'lin@outlook.com' })
      const { dialog } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      await within(dialog).findByText('第 3 步，共 3 步')
      await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
      expect(await within(dialog).findByRole('button', { name: '在浏览器中登录' })).toBeInTheDocument()
      expect(client.cancelOAuthAccount).toHaveBeenCalledExactlyOnceWith(SESSION)
      await userEvent.click(within(dialog).getByRole('button', { name: '在浏览器中登录' }))
      await within(dialog).findByText('第 3 步，共 3 步')
      expect(client.beginOAuthAccount).toHaveBeenCalledTimes(2)
    })

    it('returns to the sign-in step with the reason when the signed-in session ran out before the account was created', async () => {
      const client = testClient()
      client.createOAuthAccount.mockRejectedValue(new MailxClientError({ code: 'oauthSessionExpired', message: '', field: null }))
      const { dialog, onCreated } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      await within(dialog).findByText('第 3 步，共 3 步')
      await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
      expect(await within(dialog).findByText('这次登录已超时，请重新登录。')).toBeInTheDocument()
      expect(within(dialog).getByText('第 2 步，共 3 步')).toBeInTheDocument()
      expect(within(dialog).getByRole('button', { name: '在浏览器中登录' })).toBeEnabled()
      expect(onCreated).not.toHaveBeenCalled()
    })

    it('stays on the naming step with the profile error and keeps the session for a retry', async () => {
      mockMissingRandomUUID()
      const client = testClient()
      client.createOAuthAccount.mockRejectedValueOnce(new MailxClientError({ code: 'validation', message: '', field: 'displayName' }))
      const { dialog, onCreated } = renderDialog(client)
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))
      await within(dialog).findByText('第 3 步，共 3 步')
      await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
      expect(await within(dialog).findByText('请填写账号名称。')).toBeInTheDocument()
      expect(client.cancelOAuthAccount).not.toHaveBeenCalled()
      await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
      await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
      // The same request id and session are used for the retry.
      const [first, second] = client.createOAuthAccount.mock.calls.map(([request]) => request)
      expect(first.requestId).toMatch(uuidV4Pattern)
      expect(second).toEqual(first)
    })

    it.each(['waiting', 'signed in'])('drops the session when the dialog is closed while %s', async (moment) => {
      const client = testClient()
      if (moment === 'waiting') client.finishOAuthAccount.mockImplementation(() => new Promise(() => undefined))
      const props = { client, accounts: [exampleAccount({ color: '#2563eb' })], onClose: vi.fn(), onCreated: vi.fn() }
      const view = render(<AddAccountDialog {...props} open />)
      const dialog = screen.getByRole('dialog', { name: '添加邮箱账号' })
      await userEvent.click(await toSignInStep(dialog, MICROSOFT_WORK_PROVIDER))
      await within(dialog).findByText(moment === 'waiting' ? '请在浏览器中完成登录' : '第 3 步，共 3 步')
      view.rerender(<AddAccountDialog {...props} open={false} />)
      await waitFor(() => expect(client.cancelOAuthAccount).toHaveBeenCalledWith(SESSION))
    })

    it('renders the device code card and lets the user copy the code and open the verification page', async () => {
      const client = testClient()
      let resolveFinish!: (result: { kind: 'verified'; emailAddress: string }) => void
      client.beginOAuthAccount.mockResolvedValue({
        sessionId: SESSION,
        deviceCode: {
          userCode: 'TEST-CODE',
          verificationUri: 'https://www.microsoft.com/link',
          verificationUriComplete: 'https://www.microsoft.com/link?otc=TEST-CODE',
          expiresInSecs: 900,
        },
      })
      client.finishOAuthAccount.mockImplementation(() => new Promise((resolve) => { resolveFinish = resolve }))
      const writeText = vi.fn().mockResolvedValue(undefined)
      Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
      const openSpy = vi.spyOn(window, 'open').mockImplementation(() => null)
      try {
        render(<AddAccountDialog open accounts={[]} client={client} onClose={vi.fn()} onCreated={vi.fn()} />)
        const dialog = screen.getByRole('dialog', { name: '添加邮箱账号' })
        await userEvent.click(await toSignInStep(dialog, MICROSOFT_PERSONAL_PROVIDER))

        expect(await within(dialog).findByText('TEST-CODE')).toBeInTheDocument()
        await userEvent.click(within(dialog).getByRole('button', { name: '复制代码' }))
        expect(writeText).toHaveBeenCalledWith('TEST-CODE')
        expect(await within(dialog).findByRole('button', { name: '已复制' })).toBeInTheDocument()

        await userEvent.click(within(dialog).getByRole('button', { name: '打开微软验证页' }))
        expect(openSpy).toHaveBeenCalledWith('https://www.microsoft.com/link?otc=TEST-CODE', '_blank', 'noopener,noreferrer')

        resolveFinish({ kind: 'verified', emailAddress: 'lin@outlook.com' })
        expect(await within(dialog).findByText('第 3 步，共 3 步')).toBeInTheDocument()
      } finally {
        openSpy.mockRestore()
      }
    })

    it('lets desktop users switch Gmail to custom OAuth, paste client_secret.json, reject web JSON, and sign in', async () => {
      const client = testClient()
      client.finishOAuthAccount.mockResolvedValue({ kind: 'verified', emailAddress: 'alice@gmail.com' })
      const { dialog, onCreated } = renderDialog(client)

      await userEvent.click(within(dialog).getByRole('radio', { name: new RegExp(GMAIL_PROVIDER.name) }))
      await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
      // Defaults to App Password mode while showing the desktop mode switcher.
      expect(within(dialog).getByLabelText('邮箱地址')).toBeInTheDocument()
      const methodGroup = within(dialog).getByRole('radiogroup', { name: '登录方式' })
      expect(within(methodGroup).getByRole('radio', { name: /^应用专用密码/ })).toBeChecked()

      // Switch to Custom OAuth browser sign-in.
      await userEvent.click(within(methodGroup).getByRole('radio', { name: /^浏览器登录（自建 OAuth）/ }))
      expect(await within(dialog).findByLabelText('客户端 ID（Client ID）')).toBeInTheDocument()

      // Pasting a "web" OAuth client JSON shows a clear desktop-app error.
      const clientIdInput = within(dialog).getByLabelText('客户端 ID（Client ID）')
      fireEvent.change(clientIdInput, {
        target: {
          value: JSON.stringify({
            web: { client_id: 'fixture-web.apps.googleusercontent.com', client_secret: 'synthetic-web-secret' },
          }),
        },
      })
      expect(await within(dialog).findByRole('alert')).toHaveTextContent(/桌面应用（Desktop app）/)

      // Pasting a valid "installed" JSON auto-fills both Client ID and Client Secret.
      fireEvent.change(clientIdInput, {
        target: {
          value: JSON.stringify({
            installed: {
              client_id: 'fixture-desktop.apps.googleusercontent.com',
              client_secret: 'synthetic-desktop-secret',
            },
          }),
        },
      })
      expect(within(dialog).getByLabelText('客户端 ID（Client ID）')).toHaveValue('fixture-desktop.apps.googleusercontent.com')
      expect(within(dialog).getByLabelText('客户端密钥（Client Secret）')).toHaveValue('synthetic-desktop-secret')

      await userEvent.click(within(dialog).getByRole('button', { name: '在浏览器中登录' }))
      expect(await within(dialog).findByText('第 3 步，共 3 步')).toBeInTheDocument()
      expect(client.beginOAuthAccount).toHaveBeenCalledExactlyOnceWith({
        providerId: 'gmail',
        route: { kind: 'inherit' },
        customClient: {
          clientId: 'fixture-desktop.apps.googleusercontent.com',
          clientSecret: 'synthetic-desktop-secret',
        },
      })
      await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
      await waitFor(() => expect(onCreated).toHaveBeenCalledOnce())
    })

    it('shows field validation errors instead of transport error when custom Gmail OAuth credentials are missing or invalid', async () => {
      const client = testClient()
      const { dialog } = renderDialog(client)

      await userEvent.click(within(dialog).getByRole('radio', { name: new RegExp(GMAIL_PROVIDER.name) }))
      await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
      await userEvent.click(within(dialog).getByRole('radio', { name: /浏览器登录（自建 OAuth）/ }))

      // Empty Client ID shows the field error instead of falling back to transport error.
      await userEvent.click(within(dialog).getByRole('button', { name: '在浏览器中登录' }))
      expect(await within(dialog).findByText(/请填写有效的 Google OAuth 客户端 ID/)).toBeInTheDocument()
      expect(within(dialog).queryByText(/与桌面应用的通信中断/)).not.toBeInTheDocument()
      expect(client.beginOAuthAccount).not.toHaveBeenCalled()

      // Valid Client ID with empty Client Secret shows the secret field error.
      await userEvent.type(
        within(dialog).getByLabelText('客户端 ID（Client ID）'),
        'fixture-desktop.apps.googleusercontent.com',
      )
      await userEvent.click(within(dialog).getByRole('button', { name: '在浏览器中登录' }))
      expect(await within(dialog).findByText(/请填写 Google OAuth 客户端密钥/)).toBeInTheDocument()
      expect(within(dialog).queryByText(/与桌面应用的通信中断/)).not.toBeInTheDocument()
      expect(client.beginOAuthAccount).not.toHaveBeenCalled()
    })

    it('hides Gmail custom OAuth mode when customOAuthClient capability is unavailable (web host)', async () => {
      const spy = vi.spyOn(capabilitiesModule, 'supports').mockImplementation((cap) => cap !== 'customOAuthClient')
      try {
        const { dialog } = renderDialog(testClient())
        await userEvent.click(within(dialog).getByRole('radio', { name: new RegExp(GMAIL_PROVIDER.name) }))
        await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
        expect(within(dialog).getByLabelText('邮箱地址')).toBeInTheDocument()
        expect(within(dialog).queryByRole('radio', { name: /浏览器登录（自建 OAuth）/ })).not.toBeInTheDocument()
      } finally {
        spy.mockRestore()
      }
    })
  })
})
