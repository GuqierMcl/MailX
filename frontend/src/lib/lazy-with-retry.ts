import {
  Component,
  createElement,
  lazy,
  type ComponentProps,
  type ComponentType,
  type LazyExoticComponent,
  type ReactNode,
} from 'react'

type LazyResetBoundaryProps = {
  onError: () => void
  children?: ReactNode
}

type LazyResetBoundaryState =
  | { failed: false }
  | { failed: true; error: unknown }

/**
 * Intercepts a rejected `React.lazy` render just long enough to schedule clearing
 * the cached lazy instance before rethrowing to the caller's ErrorBoundary.
 * Deferring the reset to a microtask keeps the rejected handle intact through
 * React 19's synchronous error-recovery render pass so `loader()` runs once per
 * mount attempt, while clearing it before the next user-triggered retry.
 */
class LazyResetBoundary extends Component<LazyResetBoundaryProps, LazyResetBoundaryState> {
  state: LazyResetBoundaryState = { failed: false }

  static getDerivedStateFromError(error: unknown): LazyResetBoundaryState {
    return { failed: true, error }
  }

  render() {
    if (this.state.failed) {
      this.props.onError()
      throw this.state.error
    }
    return this.props.children
  }
}

/**
 * Wraps `React.lazy` so a rejected dynamic import rebuilds its internal lazy
 * handle for the next mount instead of sticking on React 19's cached rejected
 * payload (`_status = 2`).
 */
// Matches React.lazy's own generic constraint (`T extends ComponentType<any>`).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function lazyWithRetry<T extends ComponentType<any>>(
  loader: () => Promise<{ default: T }>,
): ComponentType<ComponentProps<T>> {
  let loaded = false
  let current: LazyExoticComponent<T> | null = null
  let resetScheduledFor: LazyExoticComponent<T> | null = null

  const createLazy = (): LazyExoticComponent<T> =>
    lazy(() => {
      try {
        return loader().then((module) => {
          loaded = true
          return module
        })
      } catch (error) {
        return Promise.reject(error)
      }
    })

  function RetryableLazy(props: ComponentProps<T>) {
    const instance = (current ??= createLazy())
    const scheduleReset = () => {
      if (loaded || current !== instance || resetScheduledFor === instance) return
      resetScheduledFor = instance
      queueMicrotask(() => {
        if (resetScheduledFor === instance) resetScheduledFor = null
        if (!loaded && current === instance) current = null
      })
    }
    return createElement(
      LazyResetBoundary,
      { onError: scheduleReset },
      createElement(instance as unknown as ComponentType<ComponentProps<T>>, props),
    )
  }

  return RetryableLazy
}
