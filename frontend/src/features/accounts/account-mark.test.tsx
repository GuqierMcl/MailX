import { render } from '@/test/render'
import { describe, expect, it } from 'vitest'
import { AccountBar, AccountTag } from './account-mark'

describe('AccountBar', () => {
  it('renders nothing when color is null without fallback', () => {
    const { container } = render(<AccountBar color={null} />)
    expect(container.querySelector('[data-slot="account-bar"]')).toBeNull()
  })

  it('renders a muted fallback bar when fallback is enabled', () => {
    const { container } = render(<AccountBar color={null} fallback />)
    const bar = container.querySelector('[data-slot="account-bar"]')!
    expect(bar).toHaveClass('bg-muted-foreground/35', 'rounded-full')
    expect(bar).not.toHaveClass('account-bar')
  })

  it('sets --account-color and account-bar class when color is provided', () => {
    const { container } = render(<AccountBar color="#2563eb" title="工作邮箱" />)
    const bar = container.querySelector('[data-slot="account-bar"]')!
    expect(bar).toHaveClass('account-bar', 'rounded-full')
    expect(bar).toHaveStyle({ '--account-color': '#2563eb' })
    expect(bar).toHaveAttribute('title', '工作邮箱')
  })
})

describe('AccountTag', () => {
  it('renders inline variant with vertical bar, tinted text, optional detail and count', () => {
    const { container, getByText } = render(
      <AccountTag name="工作邮箱" color="#16a34a" detail="alias@example.com" count={3} title="work@example.com" />,
    )
    const tag = container.querySelector('[data-slot="account-tag"]')!
    const bar = tag.querySelector('[data-slot="account-bar"]')!
    expect(tag).toHaveStyle({ '--account-color': '#16a34a' })
    expect(tag).toHaveAttribute('title', 'work@example.com')
    expect(bar).toHaveClass('account-bar')
    expect(getByText('工作邮箱')).toHaveClass('account-tag-text')
    expect(getByText('· alias@example.com')).toBeInTheDocument()
    expect(getByText('3')).toBeInTheDocument()
  })

  it('renders inline variant with neutral fallback bar when color is null', () => {
    const { container, getByText } = render(<AccountTag name="个人邮箱" color={null} />)
    const tag = container.querySelector('[data-slot="account-tag"]')!
    const bar = tag.querySelector('[data-slot="account-bar"]')!
    expect(bar).toHaveClass('bg-muted-foreground/35')
    expect(getByText('个人邮箱')).toHaveClass('text-muted-foreground')
  })

  it('omits the fallback bar in inline variant when showFallbackBar is false and color is null', () => {
    const { container, rerender } = render(<AccountTag name="long.user@outlook.com" color={null} showFallbackBar={false} />)
    let tag = container.querySelector('[data-slot="account-tag"]')!
    expect(tag.querySelector('[data-slot="account-bar"]')).toBeNull()

    rerender(<AccountTag name="工作邮箱" color="#2563eb" showFallbackBar={false} />)
    tag = container.querySelector('[data-slot="account-tag"]')!
    expect(tag.querySelector('[data-slot="account-bar"]')).toHaveClass('account-bar')
  })

  it('renders pill variant with tinted background and omits bar when color is null', () => {
    const { container, rerender } = render(<AccountTag variant="pill" name="工作邮箱" color="#7c3aed" count={5} />)
    let tag = container.querySelector('[data-slot="account-tag"]')!
    expect(tag).toHaveClass('account-tag-pill')
    expect(tag).toHaveStyle({ '--account-color': '#7c3aed' })
    expect(tag.querySelector('[data-slot="account-bar"]')).not.toBeNull()
    expect(tag).toHaveTextContent('工作邮箱')
    expect(tag).toHaveTextContent('5')

    rerender(<AccountTag variant="pill" name="个人邮箱" color={null} />)
    tag = container.querySelector('[data-slot="account-tag"]')!
    expect(tag).toHaveClass('bg-muted/70', 'text-muted-foreground')
    expect(tag.querySelector('[data-slot="account-bar"]')).toBeNull()
  })
})
