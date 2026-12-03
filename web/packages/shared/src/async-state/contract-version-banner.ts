import { NAlert } from 'naive-ui';
import { defineComponent, h, onMounted, ref } from 'vue';
import { consoleStateMessages } from '@mp/web-locales';

const releaseIdentifier = /^[A-Za-z0-9][A-Za-z0-9._+-]*-[0-9a-f]{8}$/;

/** Announces a valid server release that differs from the embedded console release. */
export const ContractVersionBanner = defineComponent({
  name: 'ContractVersionBanner',
  props: { locale: String },
  setup(props) {
    const outdated = ref(false);

    /** Reads public release metadata independently of the authenticated session. */
    async function checkVersion() {
      const embedded = document.querySelector<HTMLMetaElement>('meta[name="contract_release_id"]')?.content;
      if (!embedded || !releaseIdentifier.test(embedded)) return;
      try {
        const response = await fetch('/api/v1/version', {
          cache: 'no-store',
          credentials: 'omit',
          headers: { Accept: 'application/json' },
          signal: AbortSignal.timeout(3000)
        });
        if (!response.ok) return;
        const data: unknown = await response.json();
        if (!data || typeof data !== 'object' || !('contract_release_id' in data)) return;
        const reported = data.contract_release_id;
        outdated.value = typeof reported === 'string' && releaseIdentifier.test(reported) && reported !== embedded;
      } catch {
        // A failed check leaves the console usable with no confirmed mismatch.
      }
    }

    onMounted(() => { void checkVersion(); });

    return () => h('div', { role: 'status' }, outdated.value
      ? [h(NAlert, { type: 'warning', title: consoleStateMessages(props.locale).contractOutdated })]
      : []);
  }
});
