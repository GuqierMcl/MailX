import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/render'
import { DateField } from './controls'

const button = (name: string) => screen.getByRole('button', { name })

async function open(min?: string, max?: string) {
  const user = userEvent.setup()
  const pick = vi.fn()
  render(<DateField label="起始日期" value="2026-10-15" onChange={pick} min={min} max={max} />)
  const trigger = button('起始日期')
  await user.click(trigger)
  await waitFor(() => expect(button('2026年10月15日')).toHaveFocus())
  return { user, pick, trigger }
}

describe('backup date field', () => {
  it('limits mouse and keyboard choices and returns focus after picking one local day', async () => {
    const { user, pick, trigger } = await open('2026-10-15', '2026-10-16')
    await user.keyboard('{ArrowLeft}{Enter}')
    await user.click(button('2026年10月17日'))
    expect(pick).not.toHaveBeenCalled()
    await user.keyboard('{ArrowLeft}{Enter}')
    expect(pick).toHaveBeenCalledExactlyOnceWith('2026-10-16')
    await waitFor(() => expect(trigger).toHaveFocus())
  })

  it('uses year and month for navigation only', async () => {
    const { user, pick } = await open()
    await user.click(button('2026年10月'))
    await user.click(button('2026'))
    await user.click(button('2025'))
    await user.click(button('2月'))
    expect(pick).not.toHaveBeenCalled()
    await user.click(button('2025年2月18日'))
    expect(pick).toHaveBeenCalledExactlyOnceWith('2025-02-18')
  })

  it('cancels without edits and clears explicitly', async () => {
    const { user, pick, trigger } = await open()
    await user.keyboard('{Escape}')
    await waitFor(() => expect(trigger).toHaveFocus())
    expect(pick).not.toHaveBeenCalled()
    await user.click(trigger)
    await user.click(button('清除起始日期'))
    expect(pick).toHaveBeenCalledExactlyOnceWith('')
  })
})
