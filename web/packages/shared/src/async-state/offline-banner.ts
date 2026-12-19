import { NAlert } from 'naive-ui';
import { defineComponent, h } from 'vue';
import { consoleStateMessages } from '@mp/web-locales';

/** Announces changes to the console's connection state. */
export const OfflineBanner = defineComponent({
  name: 'OfflineBanner',
  props: { offline: Boolean, locale: String },
  setup(props) {
    return () => h('div', { role: 'status' }, props.offline
      ? [h(NAlert, { type: 'warning', title: consoleStateMessages(props.locale).offline })]
      : []);
  }
});
