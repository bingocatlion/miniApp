/**
 * Adapted from tweb src/components/chat/inputEditor/selectionVisibility.ts.
 * Source snapshot SHA-256 and provenance are recorded in third_party/tweb/SOURCES.md.
 */
export type VerticalRect = {
  bottom: number;
  top: number;
};

/** Returns the vertical scroll delta needed to reveal a selection in its viewport. */
export function getVerticalVisibilityAdjustment(
  target: VerticalRect,
  viewport: VerticalRect,
): number {
  if (target.bottom - target.top > viewport.bottom - viewport.top) {
    return target.top - viewport.top;
  }
  if (target.top < viewport.top) return target.top - viewport.top;
  if (target.bottom > viewport.bottom) return target.bottom - viewport.bottom;
  return 0;
}
