import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { waitFor } from '@testing-library/react'
import { render } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import type { MailxClient } from '@/lib/mailx-client'
import { SidebarMenuButton, SidebarProvider } from '@/components/ui/sidebar'
import { AccountAvatar, AccountIconSourceProvider } from './account-avatar'
import { ACCOUNT_COLORS, accountTextColor } from './account-color'
import { FEISHU_PROVIDER, ICLOUD_PROVIDER, SINA_PROVIDER, LARK_PROVIDER, MAIL_139_PROVIDER, MAIL_189_PROVIDER, NETEASE_126_PROVIDER, NETEASE_163_PROVIDER, NETEASE_YEAH_PROVIDER, QQ_PROVIDER } from './providers'

describe('account avatar', () => {
  it('defaults a known provider to its bundled logo with the account color as a thin border and requested size', () => {
    const { container } = render(<AccountAvatar displayName="工作邮箱" color="#2563eb" providerId="qq" className="size-[18px] text-[10px]" />)
    const avatar = container.querySelector('[data-slot="account-avatar"]')!
    const logo = avatar.querySelector('img')!
    expect(logo).toHaveAttribute('src', QQ_PROVIDER.logo)
    expect(logo).toHaveAttribute('alt', '')
    expect(logo).toHaveAttribute('aria-hidden', 'true')
    expect(avatar).toHaveAttribute('aria-hidden', 'true')
    expect(avatar).toHaveStyle({ borderColor: '#2563eb' })
    expect(avatar).toHaveClass('border-[1.5px]', 'p-px')
    expect(avatar).not.toHaveStyle({ backgroundColor: '#2563eb' })
    expect(avatar).not.toHaveClass('bg-background')
    expect(avatar).toHaveClass('size-[18px]')
    expect(avatar).not.toHaveTextContent('工')
  })

  it('rounds only official launcher icons, which are published as full-bleed squares', () => {
    const { container } = render(<>
      <AccountAvatar displayName="新浪" color={null} providerId="sina" />
      <AccountAvatar displayName="QQ" color={null} providerId="qq" />
    </>)
    const [sina, qq] = [...container.querySelectorAll('[data-slot="account-avatar"] img')]
    expect(sina).toHaveAttribute('src', SINA_PROVIDER.logo)
    expect(sina).toHaveClass('rounded-[22.5%]')
    expect(qq).not.toHaveClass('rounded-[22.5%]')
  })

  it('uses the original colored initial when the account disables its provider icon', () => {
    const { container } = render(<AccountAvatar displayName=" mail" color="#16a34a" providerId="qq" useProviderIcon={false} />)
    const avatar = container.querySelector('[data-slot="account-avatar"]')!
    expect(avatar.querySelector('img')).toBeNull()
    expect(avatar).toHaveTextContent(/^M$/)
    expect(avatar).toHaveStyle({ backgroundColor: '#16a34a' })
  })

  it.each([NETEASE_163_PROVIDER, NETEASE_126_PROVIDER, NETEASE_YEAH_PROVIDER, MAIL_139_PROVIDER, MAIL_189_PROVIDER, ICLOUD_PROVIDER, FEISHU_PROVIDER, LARK_PROVIDER])('reuses the account icon preference for $id without a network logo lookup', (provider) => {
    const { container, rerender } = render(<AccountAvatar displayName="网易邮箱" color="#2563eb" providerId={provider.id} />)
    const logo = container.querySelector('img')!
    expect(logo).toHaveAttribute('src', provider.logo)
    expect(logo.getAttribute('src')).not.toMatch(/^https?:/)
    expect(logo).toHaveAttribute('alt', '')
    rerender(<AccountAvatar displayName="网易邮箱" color="#2563eb" providerId={provider.id} useProviderIcon={false} />)
    expect(container.querySelector('img')).toBeNull()
    expect(container.querySelector('[data-slot="account-avatar"]')).toHaveTextContent(/^网$/)
  })

  it.each([undefined, null, 'future-provider'])('falls back to the neutral initial for provider %s without a bundled logo', (providerId) => {
    const { container } = render(<AccountAvatar displayName="个人邮箱" color={null} providerId={providerId} />)
    const avatar = container.querySelector('[data-slot="account-avatar"]')!
    expect(avatar.querySelector('img, svg')).toBeNull()
    expect(avatar).toHaveTextContent(/^个$/)
    expect(avatar).toHaveClass('bg-muted', 'text-muted-foreground')
    expect(avatar).not.toHaveAttribute('style')
  })

  it('keeps preferences independent for two accounts from the same provider', () => {
    const { container, rerender } = render(<>
      <AccountAvatar displayName="工作邮箱" color="#2563eb" providerId="qq" useProviderIcon />
      <AccountAvatar displayName="个人邮箱" color="#16a34a" providerId="qq" useProviderIcon={false} />
    </>)
    const avatars = () => container.querySelectorAll('[data-slot="account-avatar"]')
    expect(avatars()[0].querySelector('img')).not.toBeNull()
    expect(avatars()[1]).toHaveTextContent(/^个$/)
    rerender(<>
      <AccountAvatar displayName="工作邮箱" color="#2563eb" providerId="qq" useProviderIcon={false} />
      <AccountAvatar displayName="个人邮箱" color="#16a34a" providerId="qq" useProviderIcon={false} />
    </>)
    expect(avatars()[0]).toHaveTextContent(/^工$/)
    expect(avatars()[1]).toHaveTextContent(/^个$/)
    expect(container.querySelector('img')).toBeNull()
  })

  it('keeps white text on every preset and switches to black on a light custom color', () => {
    for (const preset of ACCOUNT_COLORS) expect(accountTextColor(preset.value)).toBe('#ffffff')
    expect(accountTextColor('#fde68a')).toBe('#000000')
    expect(accountTextColor('#FFFFFF')).toBe('#000000')
    expect(accountTextColor('#000000')).toBe('#ffffff')
    const { container } = render(<AccountAvatar displayName="浅色" color="#fde68a" providerId={null} />)
    expect(container.querySelector('[data-slot="account-avatar"]')).toHaveStyle({ backgroundColor: '#fde68a', color: '#000000' })
  })

  it('omits the border ring around a provider logo when showColorRing is false', () => {
    const { container } = render(<AccountAvatar displayName="工作邮箱" color="#2563eb" providerId="qq" showColorRing={false} />)
    const avatar = container.querySelector('[data-slot="account-avatar"]')!
    expect(avatar.querySelector('img')).toHaveAttribute('src', QQ_PROVIDER.logo)
    expect(avatar).not.toHaveAttribute('style')
    expect(avatar).not.toHaveClass('border-[1.5px]', 'p-px')
  })

  it('renders a curated preset vector icon with identification color overriding the provider logo', () => {
    const { container } = render(
      <AccountAvatar
        displayName="工作邮箱"
        color="#2563eb"
        providerId="qq"
        useProviderIcon
        icon={{ kind: 'preset', id: 'briefcase' }}
      />,
    )
    const avatar = container.querySelector('[data-slot="account-avatar"]')!
    expect(avatar).toHaveAttribute('data-icon-kind', 'preset')
    expect(avatar).toHaveAttribute('data-icon-id', 'briefcase')
    expect(avatar.querySelector('svg')).not.toBeNull()
    expect(avatar.querySelector('svg')).toHaveClass('size-[56%]')
    expect(avatar.querySelector('img')).toBeNull()
    expect(avatar).toHaveStyle({ backgroundColor: '#2563eb', color: '#ffffff' })
  })

  it('renders an emoji icon and falls back gracefully on an unknown future preset id', () => {
    const { container, rerender } = render(
      <AccountAvatar
        displayName="工作邮箱"
        color="#2563eb"
        providerId="qq"
        icon={{ kind: 'emoji', value: '🚀' }}
      />,
    )
    const avatar = container.querySelector('[data-slot="account-avatar"]')!
    expect(avatar).toHaveAttribute('data-icon-kind', 'emoji')
    expect(avatar).toHaveTextContent('🚀')
    expect(avatar.querySelector('span')).toHaveClass('text-[0.85em]')
    expect(avatar.querySelector('img')).toBeNull()

    rerender(
      <AccountAvatar
        displayName="工作邮箱"
        color="#2563eb"
        providerId={null}
        icon={{ kind: 'preset', id: 'future-unknown-icon' }}
      />,
    )
    expect(container.querySelector('[data-slot="account-avatar"]')).toHaveTextContent(/^工$/)
  })

  it('loads and renders a custom uploaded icon via AccountIconSourceProvider', async () => {
    const getAccountIcon = vi.fn().mockResolvedValue({
      hash: 'abc123',
      mimeType: 'image/png',
      data: 'iVBORw0KGgo=',
    })
    const mockClient = { getAccountIcon } as unknown as MailxClient
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })
    const { container } = render(
      <QueryClientProvider client={qc}>
        <AccountIconSourceProvider client={mockClient}>
          <AccountAvatar
            accountId="acc-1"
            displayName="自建邮箱"
            color="#16a34a"
            providerId={null}
            icon={{ kind: 'custom', hash: 'abc123', mimeType: 'image/png' }}
          />
        </AccountIconSourceProvider>
      </QueryClientProvider>,
    )
    await waitFor(() => {
      const img = container.querySelector('[data-slot="account-avatar"] img')
      expect(img).not.toBeNull()
      expect(img).toHaveAttribute('src', 'data:image/png;base64,iVBORw0KGgo=')
    })
    expect(getAccountIcon).toHaveBeenCalledWith('acc-1')
  })

  it('keeps preset vector icon sizing inside SidebarMenuButton instead of letting sidebar [&_svg] force 16px', () => {
    const { container } = render(
      <SidebarProvider>
        <SidebarMenuButton>
          <AccountAvatar
            displayName="工作邮箱"
            color="#2563eb"
            providerId="qq"
            icon={{ kind: 'preset', id: 'briefcase' }}
            showColorRing={false}
            className="size-5 text-[10px]"
          />
        </SidebarMenuButton>
      </SidebarProvider>,
    )
    const button = container.querySelector('[data-slot="sidebar-menu-button"]')!
    expect(button.className).toContain("[&_svg:not([class*='size-'])]:size-4")
    expect(button.className).not.toMatch(/(?:^|\s)\[&_svg\]:size-4(?:\s|$)/)
    const svg = button.querySelector('[data-slot="account-avatar"] svg')!
    expect(svg).toHaveClass('size-[56%]')
  })
})
