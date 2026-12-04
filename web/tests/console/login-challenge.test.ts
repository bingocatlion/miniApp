import { createApp, defineComponent, h } from 'vue';
import { disposePinia } from 'pinia';
import { RouterView } from 'vue-router';
import { expect, it, vi } from 'vitest';
import { setupI18n } from '@/locales';
import { router } from '@/router';
import { fetchLogin, fetchVerifyMfa } from '@/service/api';
import { setupStore } from '@/store';
import { useAuthStore } from '@/store/modules/auth';
import LoginView from '@/views/_builtin/login/index.vue';

const layout = defineComponent({ setup: (_, { slots }) => () => h('div', slots.default?.()) });
const inputControl = defineComponent({
  props: { value: String, type: String, inputProps: Object },
  emits: ['update:value'],
  setup(props, { emit }) {
    return () => h('input', {
      ...props.inputProps,
      value: props.value,
      type: props.type,
      onInput: (event: Event) => emit('update:value', (event.target as HTMLInputElement).value)
    });
  }
});

it('switches the rendered login component to TOTP on 1104 and submits the same challenge', async () => {
  localStorage.clear();
  router.clearRoutes();
  router.addRoute({ name: 'login', path: '/login/:module?', component: LoginView, props: true, meta: { constant: true } });
  await router.push('/login/pwd-login');
  vi.mocked(fetchLogin).mockResolvedValueOnce({ data: null, error: {
    code: 1104, errorKey: 'error.auth.mfa_required', state: 'error', details: { challenge_id: 'component-challenge' }
  } });
  vi.mocked(fetchVerifyMfa).mockResolvedValueOnce({ data: null, error: {
    code: 1104, errorKey: 'error.auth.mfa_required', state: 'error', details: { challenge_id: 'component-challenge' }
  } });

  const application = createApp({ render: () => h(RouterView) });
  setupStore(application);
  setupI18n(application);
  application.use(router);
  for (const name of ['NAlert', 'NButton', 'NCard', 'NForm', 'NFormItem']) {
    application.component(name, layout);
  }
  application.component('NInput', inputControl);
  for (const name of ['SystemLogo', 'WaveBg', 'ThemeSchemaSwitch', 'LangSwitch']) {
    application.component(name, { render: () => null });
  }

  const host = document.createElement('div');
  application.mount(host);
  const pinia = application.config.globalProperties.$pinia;
  try {
    expect(host.querySelector('input[autocomplete=current-password]')).toBeInstanceOf(HTMLInputElement);
    const auth = useAuthStore(pinia);
    await auth.login({ username: 'fixture-account', password: 'fixture-password' });
    await expect.poll(() => router.currentRoute.value.params.module).toBe('totp');
    const selector = 'input[autocomplete=one-time-code]';
    await expect.poll(() => host.querySelector(selector) instanceof HTMLInputElement).toBe(true);
    const input = host.querySelector<HTMLInputElement>(selector)!;
    input.value = '123456';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.closest('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    await expect.poll(() => vi.mocked(fetchVerifyMfa).mock.calls).toEqual([[
      { challenge_id: 'component-challenge', totp: '123456' }
    ]]);
  } finally {
    application.unmount();
    disposePinia(pinia);
  }
});
