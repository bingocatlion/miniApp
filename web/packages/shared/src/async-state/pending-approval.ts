import { NResult } from 'naive-ui';
import { defineComponent, h } from 'vue';
import { consoleStateMessages } from '@mp/web-locales';

/** Presents a submitted operation that requires a second approval. */
export const PendingApprovalState = defineComponent({
  name: 'PendingApprovalState',
  props: { approvalId: { type: String, required: true }, requestId: String, locale: String },
  setup(props) {
    return () => {
      const messages = consoleStateMessages(props.locale);
      return h(NResult, { status: 'info', title: messages.pendingApproval, role: 'status' }, () => [
        h('p', [messages.approvalId, ' ', h('code', props.approvalId)]),
        props.requestId ? h('p', [messages.requestId, ' ', h('code', props.requestId)]) : undefined
      ]);
    };
  }
});
