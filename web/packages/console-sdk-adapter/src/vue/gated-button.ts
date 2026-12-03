import { NButton } from 'naive-ui';
import { defineComponent, h, inject } from 'vue';
import { consoleAccessKey } from './access-codes';

/** Keeps a dangerous action visible and explains why the current account cannot use it. */
export const GatedButton = defineComponent({
  name: 'GatedButton',
  inheritAttrs: false,
  props: { code: { type: String, required: true }, disabled: Boolean },
  setup(props, { attrs, slots }) {
    const access = inject(consoleAccessKey, null);
    return () => {
      const permitted = access?.hasAuth(props.code) ?? false;
      const reason = permitted ? undefined : access?.gateReason(props.code);
      const { onClick, ...buttonAttrs } = attrs;
      const button = h(NButton, {
        ...buttonAttrs,
        disabled: !permitted || props.disabled,
        onClick: permitted && !props.disabled ? onClick as (() => void) | undefined : undefined,
        title: reason ?? attrs.title
      }, slots);

      if (!reason) return button;
      return h('span', {
        title: reason,
        tabindex: 0,
        'aria-disabled': 'true',
        'aria-description': reason,
        style: { display: 'inline-block', width: attrs.block ? '100%' : undefined }
      }, [button]);
    };
  }
});
