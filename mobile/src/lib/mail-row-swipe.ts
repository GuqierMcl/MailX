export const MAIL_ROW_SWIPE_ACTIVE_X = 22;
export const MAIL_ROW_SWIPE_FAIL_Y = 10;
export const MAIL_ROW_SWIPE_DISABLED_FAIL_X = 12;
export const MAIL_ROW_SWIPE_COMMIT_OFFSET = 76;
export const MAIL_ROW_SWIPE_HYSTERESIS_OFFSET = 66;
export const MAIL_ROW_SWIPE_VELOCITY_MIN_OFFSET = 46;
export const MAIL_ROW_SWIPE_COMMIT_VELOCITY = 680;
export const MAIL_ROW_SWIPE_CANCEL_REVERSE_VELOCITY = 240;
export const MAIL_ROW_SWIPE_MAX_VISUAL_OFFSET = 148;
export const MAIL_ROW_SWIPE_PRIMARY_DAMPING = 0.72;
export const MAIL_ROW_SWIPE_OVERSHOOT_DAMPING = 0.28;

export type MailRowSwipeDirection = "left" | "right";

/**
 * Computes damped, rubber-banded horizontal card translation from the drag
 * delta measured relative to the gesture activation anchor.
 */
export function computeMailRowSwipeTranslation(
  deltaX: number,
  canSwipeLeft: boolean,
  canSwipeRight: boolean,
): number {
  "worklet";
  if (!Number.isFinite(deltaX) || deltaX === 0) {
    return 0;
  }
  if (deltaX > 0 && !canSwipeRight) {
    return 0;
  }
  if (deltaX < 0 && !canSwipeLeft) {
    return 0;
  }

  const sign = deltaX > 0 ? 1 : -1;
  const linear = Math.abs(deltaX) * MAIL_ROW_SWIPE_PRIMARY_DAMPING;
  const damped =
    linear <= MAIL_ROW_SWIPE_COMMIT_OFFSET
      ? linear
      : MAIL_ROW_SWIPE_COMMIT_OFFSET +
        (linear - MAIL_ROW_SWIPE_COMMIT_OFFSET) *
          MAIL_ROW_SWIPE_OVERSHOOT_DAMPING;

  return sign * Math.min(damped, MAIL_ROW_SWIPE_MAX_VISUAL_OFFSET);
}

export type MailRowSwipeArmedDirection = -1 | 0 | 1;

/**
 * Directional hysteresis gate for arming/disarming the swipe commit threshold
 * so users feel a single crisp haptic tick per direction, can cancel by sliding
 * back toward center, and never stay falsely armed across a sign flip.
 */
export function nextMailRowSwipeArmedDirection(
  visualOffset: number,
  currentDirection: MailRowSwipeArmedDirection,
): MailRowSwipeArmedDirection {
  "worklet";
  if (!Number.isFinite(visualOffset) || visualOffset === 0) {
    return 0;
  }
  if (visualOffset >= MAIL_ROW_SWIPE_COMMIT_OFFSET) {
    return 1;
  }
  if (visualOffset <= -MAIL_ROW_SWIPE_COMMIT_OFFSET) {
    return -1;
  }
  if (currentDirection === 1) {
    return visualOffset >= MAIL_ROW_SWIPE_HYSTERESIS_OFFSET ? 1 : 0;
  }
  if (currentDirection === -1) {
    return visualOffset <= -MAIL_ROW_SWIPE_HYSTERESIS_OFFSET ? -1 : 0;
  }
  return 0;
}

/**
 * Decides whether releasing a horizontal swipe commits an action.
 * Convention matches MailRow:
 * - visualOffset > 0 (card dragged right, left pane revealed) => "right"
 * - visualOffset < 0 (card dragged left, right pane revealed) => "left"
 */
export function resolveCommittedMailRowSwipeDirection(
  visualOffset: number,
  velocityX: number,
  canSwipeLeft: boolean,
  canSwipeRight: boolean,
): MailRowSwipeDirection | null {
  "worklet";
  if (!Number.isFinite(visualOffset) || visualOffset === 0) {
    return null;
  }

  const isRight = visualOffset > 0;
  if (isRight && !canSwipeRight) {
    return null;
  }
  if (!isRight && !canSwipeLeft) {
    return null;
  }

  const safeVelocity = Number.isFinite(velocityX) ? velocityX : 0;
  // Reject when the user is flicking back toward center to cancel.
  if (isRight && safeVelocity < -MAIL_ROW_SWIPE_CANCEL_REVERSE_VELOCITY) {
    return null;
  }
  if (!isRight && safeVelocity > MAIL_ROW_SWIPE_CANCEL_REVERSE_VELOCITY) {
    return null;
  }

  const absOffset = Math.abs(visualOffset);
  const outwardVelocity = isRight ? safeVelocity : -safeVelocity;

  if (absOffset >= MAIL_ROW_SWIPE_COMMIT_OFFSET) {
    return isRight ? "right" : "left";
  }

  if (
    absOffset >= MAIL_ROW_SWIPE_VELOCITY_MIN_OFFSET &&
    outwardVelocity >= MAIL_ROW_SWIPE_COMMIT_VELOCITY
  ) {
    return isRight ? "right" : "left";
  }

  return null;
}
