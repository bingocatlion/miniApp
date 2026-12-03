import { afterEach, expect, it, vi } from 'vitest';
import { createApp, h, nextTick, reactive } from 'vue';
import { AsyncBoundary } from '../src/async-state/async-boundary';
import { EmptyState } from '../src/async-state/empty-state';
import { ConsoleErrorState } from '../src/async-state/error-state';
import type { ConsoleStateError } from '../src/async-state/error-state';
import { PendingApprovalState } from '../src/async-state/pending-approval';
import { OfflineBanner } from '../src/async-state/offline-banner';

let unmount: (() => void) | undefined;
afterEach(() => {
  unmount?.();
  unmount = undefined;
  vi.useRealTimers();
});

it('marks an initial request busy and waits 300 ms before showing a five-row skeleton', async () => {
  vi.useFakeTimers();
  const state = reactive({ loading: true, hasData: false });
  const host = document.createElement('div');
  const app = createApp({ render: () => h(AsyncBoundary, { ...state }, () => h('p', 'Loaded rows')) });
  unmount = () => app.unmount();
  app.mount(host);
  expect(host.firstElementChild?.getAttribute('aria-busy')).toBe('true');
  expect(host.querySelector('.n-skeleton')).toBeNull();
  await vi.advanceTimersByTimeAsync(299);
  expect(host.querySelector('.n-skeleton')).toBeNull();
  await vi.advanceTimersByTimeAsync(1);
  expect(host.querySelectorAll('.n-skeleton')).toHaveLength(5);
  state.hasData = true;
  state.loading = false;
  await nextTick();
  expect(host.querySelector('.n-skeleton')).toBeNull();
  expect(host.textContent).toBe('Loaded rows');
  expect(host.firstElementChild?.getAttribute('aria-busy')).toBe('false');
});

it('cancels the loading delay when data arrives early and keeps content visible on refresh', async () => {
  vi.useFakeTimers();
  const state = reactive({ loading: true, hasData: false });
  const host = document.createElement('div');
  const app = createApp({ render: () => h(AsyncBoundary, { ...state, card: true }, () => h('p', 'Loaded card')) });
  unmount = () => app.unmount();
  app.mount(host);
  await vi.advanceTimersByTimeAsync(100);
  state.hasData = true;
  state.loading = false;
  await nextTick();
  await vi.advanceTimersByTimeAsync(300);
  expect(host.querySelector('.n-skeleton')).toBeNull();
  expect(host.textContent).toContain('Loaded card');
  state.loading = true;
  await vi.advanceTimersByTimeAsync(400);
  expect(host.querySelector('.n-skeleton')).toBeNull();
  expect(host.textContent).toContain('Loaded card');
});

it('renders one skeleton for an unresolved card', async () => {
  vi.useFakeTimers();
  const host = document.createElement('div');
  const app = createApp({ render: () => h(AsyncBoundary, { loading: true, card: true }) });
  unmount = () => app.unmount();
  app.mount(host);
  await vi.advanceTimersByTimeAsync(300);
  expect(host.querySelectorAll('.n-skeleton')).toHaveLength(1);
});

it('localizes the empty state, gates its action, and offers to clear active filters', async () => {
  const allowed = reactive({ value: false, filters: [] as string[] });
  const create = vi.fn();
  const clear = vi.fn();
  const host = document.createElement('div');
  const app = createApp({ render: () => h(EmptyState, {
    locale: 'ja-JP',
    filters: allowed.filters,
    action: { label: '作成', permission: 'dev.apps.create' },
    hasAuth: () => allowed.value,
    onAction: create,
    onClearFilters: clear
  }) });
  unmount = () => app.unmount();
  app.mount(host);
  expect(host.textContent).toContain('データがありません');
  expect(host.querySelector('button')).toBeNull();

  allowed.value = true;
  await nextTick();
  host.querySelector('button')?.click();
  expect(create).toHaveBeenCalledOnce();

  allowed.filters = ['State: unpublished'];
  await nextTick();
  expect(host.textContent).toContain('State: unpublished');
  expect(host.querySelector('button')?.textContent).toContain('フィルターをクリア');
  host.querySelector('button')?.click();
  expect(clear).toHaveBeenCalledOnce();
  expect(create).toHaveBeenCalledOnce();
});

it('keeps the last data, identifies a retryable error by request ID, and runs the retry action', () => {
  const error: ConsoleStateError = { code: 3501, state: 'retryable', errorKey: 'error.busy', requestId: 'req-last-list' };
  const retry = vi.fn();
  const host = document.createElement('div');
  const app = createApp({ render: () => h(AsyncBoundary, {
    loading: false,
    hasData: true,
    locale: 'en-US',
    error,
    translateError: key => key === 'error.busy' ? 'Try again later' : undefined,
    onRetry: retry
  }, () => h('p', 'Previous data')) });
  unmount = () => app.unmount();
  app.mount(host);
  expect(host.textContent).toContain('Previous data');
  expect(host.textContent).toContain('Showing previously loaded data');
  expect(host.textContent).toContain('Try again later');
  expect(host.textContent).toContain('req-last-list');
  host.querySelector('button')?.click();
  expect(retry).toHaveBeenCalledOnce();
});

it('shows the conflicting revision and leaves typed form input intact until the user asks for the latest data', () => {
  const latest = vi.fn();
  const host = document.createElement('div');
  const app = createApp({ render: () => h('form', [
    h('input', { value: 'Unsaved title' }),
    h(ConsoleErrorState, {
      locale: 'zh-CN',
      error: { code: 3901, errorKey: 'error.conflict', state: 'conflict', details: { current_revision: 7 }, requestId: 'req-edit' },
      onViewLatest: latest
    })
  ]) });
  unmount = () => app.unmount();
  app.mount(host);
  expect(host.querySelector('input')?.value).toBe('Unsaved title');
  expect(host.textContent).toContain('当前版本 7');
  expect(host.textContent).toContain('req-edit');
  expect(host.querySelector('button')?.textContent).toBe('查看最新');
  host.querySelector('button')?.click();
  expect(latest).toHaveBeenCalledOnce();
});

it('shows pending second approval and the server approval ID without a submit action', () => {
  const host = document.createElement('div');
  const app = createApp({ render: () => h(PendingApprovalState, {
    approvalId: 'apr_42', requestId: 'req-rotate', locale: 'en-US'
  }) });
  unmount = () => app.unmount();
  app.mount(host);
  expect(host.querySelector('.n-result')?.textContent).toContain('Awaiting second approval');
  expect(host.textContent).toContain('apr_42');
  expect(host.textContent).toContain('req-rotate');
  expect(host.querySelector('button')).toBeNull();
});

it('keeps retry disabled until the server Retry-After countdown expires', async () => {
  vi.useFakeTimers();
  const retry = vi.fn();
  const host = document.createElement('div');
  const app = createApp({ render: () => h(ConsoleErrorState, {
    error: { code: 1005, errorKey: 'error.rate', state: 'rate-limited', retryAfterMs: 2_500, requestId: 'req-limit' },
    locale: 'en-US', onRetry: retry
  }) });
  unmount = () => app.unmount();
  app.mount(host);
  const button = host.querySelector('button');
  expect(host.textContent).toContain('req-limit');
  expect(host.textContent).toContain('Retry in 3 seconds');
  expect(button?.disabled).toBe(true);
  button?.click();
  expect(retry).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(2_499);
  expect(button?.disabled).toBe(true);
  expect(host.textContent).toContain('Retry in 1 second');
  await vi.advanceTimersByTimeAsync(1);
  expect(button?.disabled).toBe(false);
  button?.click();
  expect(retry).toHaveBeenCalledOnce();
});

it('announces the offline state and clears the banner when the connection recovers', async () => {
  const network = reactive({ offline: false });
  const host = document.createElement('div');
  const app = createApp({ render: () => h(OfflineBanner, { offline: network.offline, locale: 'zh-CN' }) });
  unmount = () => app.unmount();
  app.mount(host);
  expect(host.textContent).toBe('');
  network.offline = true;
  await nextTick();
  expect(host.querySelector('[role="status"]')?.textContent).toContain('当前离线');
  network.offline = false;
  await nextTick();
  expect(host.textContent).toBe('');
});

it('passes field errors to a form without providing a retry action for invalid input', () => {
  const host = document.createElement('div');
  const fields = [{ field: 'title', reason: 'required' }];
  const error: ConsoleStateError = { code: 1001, errorKey: 'error.params.invalid', state: 'error', details: { fields } };
  const details = vi.fn(() => h('p', 'Enter a title'));
  const app = createApp({ render: () => h(ConsoleErrorState, { error }, { details }) });
  unmount = () => app.unmount();
  app.mount(host);
  expect(details).toHaveBeenCalledWith({ error });
  expect(host.textContent).toContain('Enter a title');
  expect(host.querySelector('button')).toBeNull();
});

it('shows the quota name, usage and limit with the usage link', () => {
  const host = document.createElement('div');
  const app = createApp({ render: () => h(ConsoleErrorState, {
    locale: 'en-US',
    error: {
      code: 1304, errorKey: 'error.tenant.quota_exceeded', state: 'quota', requestId: 'req-quota',
      details: { quota: { name: 'Storage', used: 120, limit: 100 } }
    },
    usageHref: '/usage'
  }) });
  unmount = () => app.unmount();
  app.mount(host);
  expect(host.textContent).toContain('Storage 120 / 100');
  expect(host.querySelector('a')?.getAttribute('href')).toBe('/usage');
  expect(host.textContent).toContain('req-quota');
});

it.each([
  [1103, 'forbidden', 'Permission required'],
  [3000, 'not-found', 'Resource not found'],
  [9001, 'offline', 'You’re offline. Reconnect to submit changes.']
] as const)('shows a local message for code %i without offering retry', (code, state, message) => {
  const host = document.createElement('div');
  const app = createApp({ render: () => h(ConsoleErrorState, {
    locale: 'en-US', error: { code, errorKey: 'error.fixture', state }, translateError: key => key
  }) });
  unmount = () => app.unmount();
  app.mount(host);
  expect(host.textContent).toContain(message);
  expect(host.querySelector('button')).toBeNull();
});
