import { render, screen } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { reportFailureTo } from '@/lib/report-failure'
import { FailureBoundary } from './failure-boundary'

let broken = true
function Flaky() {
  if (broken) throw new Error('add-on bug')
  return <p>add-on</p>
}

describe('FailureBoundary', () => {
  // React logs every caught render error; keep the test output readable.
  beforeEach(() => { broken = true; vi.spyOn(console, 'error').mockImplementation(() => undefined) })
  afterEach(() => { vi.restoreAllMocks() })

  it('drops only the failing area and reports its name', () => {
    const onFailure = vi.fn()
    render(<div><p>body</p><FailureBoundary area="summary" onFailure={onFailure}><Flaky /></FailureBoundary></div>)
    expect(screen.getByText('body')).toBeInTheDocument()
    expect(screen.queryByText('add-on')).not.toBeInTheDocument()
    expect(onFailure).toHaveBeenCalledWith('summary')
  })

  it('tries again for a new reset key or on retry', async () => {
    const { rerender } = render(
      <FailureBoundary area="readingPane" resetKey="a" fallback={(retry) => <button type="button" onClick={retry}>retry</button>}><Flaky /></FailureBoundary>,
    )
    broken = false
    await userEvent.click(screen.getByRole('button', { name: 'retry' }))
    expect(screen.getByText('add-on')).toBeInTheDocument()

    broken = true
    rerender(<FailureBoundary area="readingPane" resetKey="b"><Flaky /></FailureBoundary>)
    expect(screen.queryByText('add-on')).not.toBeInTheDocument()
    broken = false
    rerender(<FailureBoundary area="readingPane" resetKey="c"><Flaky /></FailureBoundary>)
    expect(screen.getByText('add-on')).toBeInTheDocument()
  })

  it('never lets a failed report escape', async () => {
    const reportUiFailure = vi.fn().mockRejectedValue(new Error('host gone'))
    reportFailureTo({ reportUiFailure })('app')
    await Promise.resolve()
    expect(reportUiFailure).toHaveBeenCalledWith('app')
  })
})
