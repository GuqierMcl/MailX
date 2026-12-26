import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import { Toaster } from '@/components/ui/toast'
import { createMockClient } from '@/lib/mock-client'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

function renderWorkbench(client = createMockClient()) {
  return {
    client,
    ...render(
      <TooltipProvider>
        {withTitleBar(<Workbench client={client} />)}
        <Toaster />
      </TooltipProvider>,
    ),
  }
}

const mailRows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')

describe('Workbench set-aside workflow', () => {
  it('hides Set aside when empty, parks via SnoozePopover without adding a permanent toolbar icon, returns to Inbox, and auto-hides', async () => {
    const user = userEvent.setup()
    renderWorkbench()

    // Switch from Now to Inbox so inbox messages are listed.
    const inboxNav = await screen.findByRole('button', { name: /收件箱/ })
    await user.click(inboxNav)
    await screen.findByRole('list', { name: '邮件列表' })

    // Initially no set-aside emails -> "暂放" is hidden in the sidebar.
    expect(screen.queryByRole('button', { name: /暂放/ })).not.toBeInTheDocument()

    // Open the first Inbox message: no "移回收件箱" button is shown on normal Inbox mail.
    await user.click(mailRows()[0])
    const readerToolbar = await screen.findByRole('toolbar', { name: '邮件操作' })
    expect(within(readerToolbar).queryByRole('button', { name: '移回收件箱' })).not.toBeInTheDocument()

    // Open Snooze popover and pick "暂放 / 不设提醒".
    await user.click(within(readerToolbar).getByRole('button', { name: '延后' }))
    const setAsideOption = await screen.findByRole('button', { name: /暂放.*不设提醒/ })
    await user.click(setAsideOption)

    expect(await screen.findByText('已暂放')).toBeInTheDocument()

    // "暂放" appears dynamically in the sidebar with total count 1.
    const setAsideNav = await screen.findByRole('button', { name: /暂放/ })
    expect(setAsideNav.parentElement).toHaveTextContent('1')
    await user.click(setAsideNav)

    // Open the parked email -> conditional "移回收件箱" button appears in the reader toolbar.
    await waitFor(() => expect(mailRows().length).toBe(1))
    await user.click(mailRows()[0])
    const parkedToolbar = await screen.findByRole('toolbar', { name: '邮件操作' })
    const returnButton = within(parkedToolbar).getByRole('button', { name: '移回收件箱' })
    await user.click(returnButton)

    // Emptying Set aside hides the sidebar row and falls back cleanly to Inbox.
    await waitFor(() => {
      expect(screen.queryByRole('button', { name: /暂放/ })).not.toBeInTheDocument()
    })
    await waitFor(() => expect(mailRows().length).toBeGreaterThan(1))
  })

  it('supports single-key shortcut P, one-click Archive from Set aside, and Undo back to Set aside', async () => {
    const user = userEvent.setup()
    renderWorkbench()

    const inboxNav = await screen.findByRole('button', { name: /收件箱/ })
    await user.click(inboxNav)
    await screen.findByRole('list', { name: '邮件列表' })

    // Open the first Inbox message and press P to set aside in one keystroke.
    await user.click(mailRows()[0])
    await screen.findByRole('toolbar', { name: '邮件操作' })
    await user.keyboard('p')

    expect(await screen.findByText('已暂放')).toBeInTheDocument()
    const setAsideNav = await screen.findByRole('button', { name: /暂放/ })
    await user.click(setAsideNav)

    await waitFor(() => expect(mailRows().length).toBe(1))
    await user.click(mailRows()[0])

    // Archive the finished reference email directly from Set aside.
    const parkedToolbar = await screen.findByRole('toolbar', { name: '邮件操作' })
    await user.click(within(parkedToolbar).getByRole('button', { name: '归档' }))

    // Set aside empties and hides; clicking Undo on the archive toast restores it to Set aside.
    const archivedToastText = await screen.findByText('已归档')
    await waitFor(() => {
      expect(screen.queryByRole('button', { name: /暂放/ })).not.toBeInTheDocument()
    })
    const archivedToast = archivedToastText.closest('[role="dialog"], [role="alert"], [role="status"], li') ?? archivedToastText.parentElement?.parentElement
    expect(archivedToast).toBeTruthy()
    await user.click(within(archivedToast as HTMLElement).getByRole('button', { name: '撤销' }))

    expect(await screen.findByRole('button', { name: /暂放/ })).toBeInTheDocument()
  })
})
