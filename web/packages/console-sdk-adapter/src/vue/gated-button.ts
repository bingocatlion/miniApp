import { NButton } from 'naive-ui';
import { defineComponent, h, inject } from 'vue';
import { consoleAccessKey } from './access-codes';
import { useConsoleOnline } from './online';

/** Keeps a dangerous action visible and explains why the current account cannot use it. */
export const GatedButton = defineComponent({
  name: 'GatedButton',
  inheritAttrs: false,
  props: { code: { type: String, required: true }, orgRef: String, disabled: Boolean },
  setup(props, { attrs, slots }) {
    const access = inject(consoleAccessKey, null);
    const online = useConsoleOnline();
    return () => {
      const permitted = access?.hasAuth(props.code, props.orgRef) ?? false;
      const reason = permitted ? undefined : access?.gateReason(props.code, props.orgRef);
      const { onClick, ...buttonAttrs } = attrs;
      const disabled = !permitted || props.disabled || !online.value;
      const button = h(NButton, {
        ...buttonAttrs,
        disabled,
        onClick: disabled ? undefined : onClick as (() => void) | undefined,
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
