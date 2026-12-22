import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import { IconButton } from './icon-button'

const button = (disabled: boolean) => (
  <TooltipProvider>
    <IconButton label="回复" disabled={disabled}>x</IconButton>
  </TooltipProvider>
)

describe('IconButton tooltip', () => {
  it('shows the tooltip once a button that started disabled becomes enabled', async () => {
    const { rerender } = render(button(true))
    rerender(button(false))
    await userEvent.hover(screen.getByRole('button', { name: '回复' }))
    expect(await screen.findByText('回复', { selector: '[data-slot=tooltip-content]' })).toBeInTheDocument()
  })
})

describe('IconButton label mode', () => {
  const labelled = (props: { tip?: string; disabled?: boolean } = {}) => (
    <TooltipProvider>
      <IconButton label="回复" showLabel {...props}>x</IconButton>
    </TooltipProvider>
  )

  it('draws the name beside the icon and drops the duplicate tooltip', () => {
    render(labelled())
    const trigger = screen.getByRole('button', { name: '回复' })
    expect(trigger.textContent).toBe('x回复')
    // No tooltip wrapper at all: the button already shows its name.
    expect(trigger).not.toHaveAttribute('data-slot', 'tooltip-trigger')
  })

  it('keeps a tooltip that explains more than the name', async () => {
    render(labelled({ tip: '仅对收件箱邮件可用' }))
    const trigger = screen.getByRole('button', { name: '回复' })
    expect(trigger.textContent).toBe('x回复')
    await userEvent.hover(trigger)
    expect(await screen.findByText('仅对收件箱邮件可用', { selector: '[data-slot=tooltip-content]' })).toBeInTheDocument()
  })

  it('keeps the tooltip and its focusable wrapper when a labelled button is disabled', async () => {
    render(labelled({ tip: '仅对收件箱邮件可用', disabled: true }))
    expect(screen.getByRole('button', { name: '回复' })).toBeDisabled()
    await userEvent.tab()
    expect(await screen.findByText('仅对收件箱邮件可用', { selector: '[data-slot=tooltip-content]' })).toBeInTheDocument()
  })
})
