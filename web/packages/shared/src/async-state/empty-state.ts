import { NButton, NEmpty } from 'naive-ui';
import { defineComponent, h } from 'vue';
import type { PropType } from 'vue';
import { consoleStateMessages } from '@mp/web-locales';

/** Shows a localized empty result and only renders actions the account may use. */
export const EmptyState = defineComponent({
  name: 'EmptyState',
  props: {
    locale: String,
    filters: Array as PropType<readonly string[]>,
    action: Object as PropType<{ label: string; permission: string }>,
    hasAuth: Function as PropType<(permission: string) => boolean>
  },
  emits: ['action', 'clearFilters'],
  setup(props, { emit }) {
    return () => {
      const messages = consoleStateMessages(props.locale);
      const action = props.action;
      const filters = props.filters ?? [];
      if (filters.length) {
        return h(NEmpty, { description: messages.noResults }, {
          extra: () => [
            h('ul', filters.map((filter, index) => h('li', { key: index }, filter))),
            h(NButton, { onClick: () => emit('clearFilters') }, () => messages.clearFilters)
          ]
        });
      }
      return h(NEmpty, { description: messages.empty }, action && props.hasAuth?.(action.permission) ? {
        extra: () => h(NButton, { type: 'primary', onClick: () => emit('action') }, () => action.label)
      } : undefined);
    };
  }
});
