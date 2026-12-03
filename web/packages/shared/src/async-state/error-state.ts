import { NAlert, NButton } from 'naive-ui';
import { defineComponent, h, ref, watch } from 'vue';
import type { PropType } from 'vue';
import { consoleStateMessages } from '@mp/web-locales';

export interface ConsoleStateError {
  code: number;
  errorKey: string;
  state: 'error' | 'retryable' | 'forbidden' | 'not-found' | 'conflict' | 'quota' | 'rate-limited' | 'offline' | 'pending-approval';
  requestId?: string;
  retryAfterMs?: number;
  details?: Record<string, unknown>;
}

export type TranslateError = (key: string) => string | undefined;

/** Formats quota details only when the server supplied a name and numeric limits. */
function quotaLabel(value: unknown) {
  if (!value || typeof value !== 'object') return;
  const { name, used, limit } = value as { name?: unknown; used?: unknown; limit?: unknown };
  if (typeof name === 'string' && typeof used === 'number' && typeof limit === 'number') {
    return `${name} ${used} / ${limit}`;
  }
}

/** Renders a console error using its public key and request ID. */
export const ConsoleErrorState = defineComponent({
  name: 'ConsoleErrorState',
  props: {
    error: { type: Object as PropType<ConsoleStateError>, required: true },
    locale: String,
    translateError: Function as PropType<TranslateError>,
    usageHref: String
  },
  emits: ['retry', 'viewLatest'],
  setup(props, { emit, slots }) {
    const secondsLeft = ref(0);
    watch(() => props.error, (error, _previous, onCleanup) => {
      secondsLeft.value = 0;
      const wait = error.retryAfterMs ?? 0;
      if (error.state !== 'rate-limited' || !Number.isFinite(wait) || wait <= 0) return;
      const deadline = Date.now() + wait;
      let timer: ReturnType<typeof setTimeout> | undefined;
      /** Updates at each displayed second and at the exact retry deadline. */
      function tick() {
        const remaining = Math.max(0, deadline - Date.now());
        secondsLeft.value = Math.ceil(remaining / 1000);
        if (remaining > 0) timer = setTimeout(tick, remaining % 1000 || 1000);
      }
      tick();
      onCleanup(() => clearTimeout(timer));
    }, { immediate: true });

    return () => {
      const { error, locale, translateError } = props;
      const messages = consoleStateMessages(locale);
      const translation = translateError?.(error.errorKey);
      const conflict = error.state === 'conflict';
      const rateLimited = error.state === 'rate-limited';
      const quota = error.state === 'quota';
      const titles: Partial<Record<ConsoleStateError['state'], string>> = {
        conflict: messages.conflict,
        'rate-limited': messages.rateLimited,
        quota: messages.quota,
        forbidden: messages.forbidden,
        'not-found': messages.notFound,
        offline: messages.offline
      };
      const fallback = titles[error.state] ?? messages.error;
      const title = translation && translation !== error.errorKey ? translation : fallback;
      const revision = error.details?.current_revision;
      const showRevision = conflict && (typeof revision === 'number' || typeof revision === 'string');
      const quotaText = quota ? quotaLabel(error.details?.quota) : undefined;
      return h(NAlert, { type: conflict || rateLimited || quota ? 'warning' : 'error', title, role: 'alert' }, () => [
        showRevision ? h('p', `${messages.currentRevision} ${revision}`) : undefined,
        quotaText ? h('p', quotaText) : undefined,
        quota && props.usageHref ? h('p', [h('a', { href: props.usageHref }, messages.usage)]) : undefined,
        slots.details?.({ error }),
        error.requestId ? h('p', [messages.requestId, ' ', h('code', error.requestId)]) : undefined,
        secondsLeft.value > 0 ? h('p', messages.retryIn(secondsLeft.value)) : undefined,
        error.state === 'retryable' || rateLimited
          ? h(NButton, {
            disabled: secondsLeft.value > 0,
            onClick: () => { if (secondsLeft.value === 0) emit('retry'); }
          }, () => messages.retry) : undefined,
        conflict ? h(NButton, { onClick: () => emit('viewLatest') }, () => messages.viewLatest) : undefined
      ]);
    };
  }
});
