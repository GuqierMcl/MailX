import { Component, type ReactNode } from 'react'
import type { UiArea } from '@/generated/accounts'

type FailureBoundaryProps = {
  area: UiArea
  /** Records the failure; only the area's name ever leaves the interface. */
  onFailure?: (area: UiArea) => void
  /** A change gives the area a fresh try, e.g. the id of the email shown. */
  resetKey?: unknown
  /** What shows instead. Nothing by default: an add-on that fails just goes away. */
  fallback?: (retry: () => void) => ReactNode
  children?: ReactNode
}

type FailureBoundaryState = { failed: boolean; resetKey: unknown }

/**
 * Keeps a render failure inside one area of the interface. Add-ons of reading
 * (summary, date and to-do highlights, verification codes, translation, ...)
 * each sit in their own boundary, so a failing one disappears while the
 * header, body and attachments of the email stay readable.
 */
export class FailureBoundary extends Component<FailureBoundaryProps, FailureBoundaryState> {
  state: FailureBoundaryState = { failed: false, resetKey: this.props.resetKey }

  static getDerivedStateFromError(): Partial<FailureBoundaryState> {
    return { failed: true }
  }

  static getDerivedStateFromProps(props: FailureBoundaryProps, state: FailureBoundaryState): Partial<FailureBoundaryState> | null {
    return Object.is(props.resetKey, state.resetKey) ? null : { failed: false, resetKey: props.resetKey }
  }

  componentDidCatch() {
    this.props.onFailure?.(this.props.area)
  }

  retry = () => this.setState({ failed: false })

  render() {
    if (!this.state.failed) return this.props.children
    return this.props.fallback?.(this.retry) ?? null
  }
}
