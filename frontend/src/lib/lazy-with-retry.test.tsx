import { StrictMode, Suspense, useState } from 'react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { FailureBoundary } from '@/components/failure-boundary'
import { render, screen } from '@/test/render'
import { lazyWithRetry } from './lazy-with-retry'

function LoadedContent({ label }: { label: string }) {
  return <p>{label}</p>
}

afterEach(() => {
  vi.restoreAllMocks()
})

describe('lazyWithRetry', () => {
  it('surfaces the first rejection once and retries cleanly on the next mount (including under StrictMode)', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {})
    const loader = vi
      .fn<() => Promise<{ default: typeof LoadedContent }>>()
      .mockRejectedValueOnce(new Error('Chunk network error'))
      .mockResolvedValueOnce({ default: LoadedContent })
    const LazyContent = lazyWithRetry(loader)
    const onFailure = vi.fn()

    function Harness() {
      const [attempt, setAttempt] = useState(1)
      return (
        <StrictMode>
          <FailureBoundary
            area="app"
            onFailure={onFailure}
            resetKey={attempt}
            fallback={() => (
              <button type="button" onClick={() => setAttempt((value) => value + 1)}>
                Retry load
              </button>
            )}
          >
            <Suspense fallback={<p>Loading</p>}>
              <LazyContent label="Loaded after retry" />
            </Suspense>
          </FailureBoundary>
        </StrictMode>
      )
    }

    render(<Harness />)
    const retryButton = await screen.findByRole('button', { name: 'Retry load' })
    expect(loader).toHaveBeenCalledTimes(1)
    expect(onFailure).toHaveBeenCalledWith('app')

    await userEvent.click(retryButton)
    expect(await screen.findByText('Loaded after retry')).toBeInTheDocument()
    expect(loader).toHaveBeenCalledTimes(2)
  })

  it('handles consecutive rejections without looping and succeeds once the loader recovers', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {})
    const loader = vi
      .fn<() => Promise<{ default: typeof LoadedContent }>>()
      .mockRejectedValueOnce(new Error('Offline 1'))
      .mockRejectedValueOnce(new Error('Offline 2'))
      .mockResolvedValueOnce({ default: LoadedContent })
    const LazyContent = lazyWithRetry(loader)

    render(
      <FailureBoundary
        area="app"
        fallback={(retry) => (
          <button type="button" onClick={retry}>
            Retry now
          </button>
        )}
      >
        <Suspense fallback={null}>
          <LazyContent label="Third time works" />
        </Suspense>
      </FailureBoundary>,
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Retry now' }))
    expect(loader).toHaveBeenCalledTimes(2)
    await userEvent.click(await screen.findByRole('button', { name: 'Retry now' }))
    expect(await screen.findByText('Third time works')).toBeInTheDocument()
    expect(loader).toHaveBeenCalledTimes(3)
  })

  it('reuses the resolved component across remounts without re-invoking the loader', async () => {
    const loader = vi.fn<() => Promise<{ default: typeof LoadedContent }>>().mockResolvedValue({
      default: LoadedContent,
    })
    const LazyContent = lazyWithRetry(loader)

    function Toggle() {
      const [open, setOpen] = useState(true)
      return (
        <>
          <button type="button" onClick={() => setOpen((value) => !value)}>
            Toggle
          </button>
          {open && (
            <Suspense fallback={null}>
              <LazyContent label="Cached module" />
            </Suspense>
          )}
        </>
      )
    }

    render(<Toggle />)
    expect(await screen.findByText('Cached module')).toBeInTheDocument()
    expect(loader).toHaveBeenCalledTimes(1)

    await userEvent.click(screen.getByRole('button', { name: 'Toggle' }))
    expect(screen.queryByText('Cached module')).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: 'Toggle' }))
    expect(await screen.findByText('Cached module')).toBeInTheDocument()
    expect(loader).toHaveBeenCalledTimes(1)
  })
})
