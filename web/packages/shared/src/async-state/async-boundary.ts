import { NSkeleton } from 'naive-ui';
import { defineComponent, h, ref, watch } from 'vue';
import type { PropType } from 'vue';
import { consoleStateMessages } from '@mp/web-locales';
import { ConsoleErrorState } from './error-state';
import type { ConsoleStateError, TranslateError } from './error-state';

/** Delays the initial loading skeleton and keeps resolved content visible during refresh. */
export const AsyncBoundary = defineComponent({
  name: 'AsyncBoundary',
  props: {
    loading: Boolean,
    hasData: Boolean,
    card: Boolean,
    locale: String,
    error: Object as PropType<ConsoleStateError>,
    translateError: Function as PropType<TranslateError>
  },
  emits: ['retry'],
  setup(props, { emit, slots }) {
    const showSkeleton = ref(false);
    watch(() => props.loading && !props.hasData, (initialLoading, _previous, onCleanup) => {
      showSkeleton.value = false;
      if (!initialLoading) return;
      const timer = setTimeout(() => { showSkeleton.value = true; }, 300);
      onCleanup(() => clearTimeout(timer));
    }, { immediate: true });

    return () => h('section', { 'aria-busy': String(props.loading) }, [
      props.error && h(ConsoleErrorState, {
        error: props.error, locale: props.locale, translateError: props.translateError, onRetry: () => emit('retry')
      }),
      props.hasData && props.error
        ? h('p', { role: 'status' }, consoleStateMessages(props.locale).stale)
        : undefined,
      props.hasData ? slots.default?.() : undefined,
      props.loading && !props.error && !props.hasData && showSkeleton.value
        ? h('div', { 'aria-hidden': 'true' }, props.card
          ? [h(NSkeleton, { height: 128 })]
          : Array.from({ length: 5 }, (_, key) => h(NSkeleton, { key, text: true })))
        : undefined
    ]);
  }
});
