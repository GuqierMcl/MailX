import React from "react";

interface FailureBoundaryProps {
  area: string;
  children: React.ReactNode;
  fallback?: React.ReactNode;
}

interface FailureBoundaryState {
  failed: boolean;
}

/**
 * Reading-first isolation boundary (docs/architecture/reading-first.md):
 * optional add-ons (OTP banner, thread switcher, etc.) must disappear cleanly
 * on render failure without disrupting mail headers, body, or core actions.
 */
export class FailureBoundary extends React.Component<
  FailureBoundaryProps,
  FailureBoundaryState
> {
  override state: FailureBoundaryState = { failed: false };

  static getDerivedStateFromError(): FailureBoundaryState {
    return { failed: true };
  }

  override componentDidCatch(error: Error): void {
    console.warn(`[MailX FailureBoundary:${this.props.area}]`, error.message);
  }

  override render(): React.ReactNode {
    if (this.state.failed) {
      return this.props.fallback ?? null;
    }
    return this.props.children;
  }
}
