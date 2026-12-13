import { afterEach, expect, it, vi } from 'vitest';
import { observeAuthorizationLoss } from './authorizationMonitor';

afterEach(() => vi.useRealTimers());

it('should_check_authority_every_fifteen_seconds_and_stop_after_the_first_explicit_revocation', async () => {
  // given
  vi.useFakeTimers();
  const verify = vi.fn(async () => false);
  const lost = vi.fn();
  const stop = observeAuthorizationLoss(verify, lost);
  expect(verify).not.toHaveBeenCalled();
  // when
  await vi.advanceTimersByTimeAsync(15_000);
  // then
  expect(verify).toHaveBeenCalledOnce(); expect(lost).toHaveBeenCalledOnce();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(verify).toHaveBeenCalledOnce(); expect(lost).toHaveBeenCalledOnce();
  stop(); stop();
});

it('should_not_overlap_authority_checks_when_the_previous_request_is_still_pending', async () => {
  vi.useFakeTimers();
  let complete!: (active: boolean) => void;
  const pending = new Promise<boolean>((resolve) => { complete = resolve; });
  const verify = vi.fn(() => pending);
  const stop = observeAuthorizationLoss(verify, vi.fn());
  try {
    await vi.advanceTimersByTimeAsync(30_000);
    expect(verify).toHaveBeenCalledOnce();
  } finally { stop(); complete(true); }
});

it('should_retry_a_probe_failure_without_treating_it_as_revoked_authority', async () => {
  vi.useFakeTimers();
  const verify = vi.fn<() => Promise<boolean>>().mockImplementationOnce(() => { throw new Error('network unavailable'); }).mockResolvedValue(true);
  const lost = vi.fn();
  const stop = observeAuthorizationLoss(verify, lost);
  try {
    await vi.advanceTimersByTimeAsync(15_000);
    await vi.advanceTimersByTimeAsync(15_000);
    expect(verify).toHaveBeenCalledTimes(2);
    expect(lost).not.toHaveBeenCalled();
  } finally { stop(); }
});

it('should_discard_a_revocation_result_that_finishes_after_observation_was_stopped', async () => {
  vi.useFakeTimers();
  let complete!: (active: boolean) => void;
  const verify = vi.fn(() => new Promise<boolean>((resolve) => { complete = resolve; }));
  const lost = vi.fn();
  const stop = observeAuthorizationLoss(verify, lost);
  await vi.advanceTimersByTimeAsync(15_000);
  stop(); complete(false);
  await vi.advanceTimersByTimeAsync(30_000);
  expect(lost).not.toHaveBeenCalled();
  expect(verify).toHaveBeenCalledOnce();
});
