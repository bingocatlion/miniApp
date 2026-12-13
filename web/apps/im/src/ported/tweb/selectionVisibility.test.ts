import { describe, expect, it } from 'vitest';
import { getVerticalVisibilityAdjustment } from './selectionVisibility';

describe('getVerticalVisibilityAdjustment', () => {
  it('should_scroll_up_when_selection_is_above_viewport', () => {
    // given
    const target = { top: 8, bottom: 28 };
    const viewport = { top: 20, bottom: 80 };

    // when
    const adjustment = getVerticalVisibilityAdjustment(target, viewport);

    // then
    expect(adjustment).toBe(-12);
  });

  it('should_scroll_down_when_selection_is_below_viewport', () => {
    // given
    const target = { top: 76, bottom: 96 };
    const viewport = { top: 20, bottom: 80 };

    // when
    const adjustment = getVerticalVisibilityAdjustment(target, viewport);

    // then
    expect(adjustment).toBe(16);
  });

  it('should_align_selection_top_when_selection_is_taller_than_viewport', () => {
    // given
    const target = { top: 25, bottom: 95 };
    const viewport = { top: 20, bottom: 80 };

    // when
    const adjustment = getVerticalVisibilityAdjustment(target, viewport);

    // then
    expect(adjustment).toBe(5);
  });
});
