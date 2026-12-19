<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { $t, translateError } from '@/locales';
import { fetchVerifyEmail } from '@/service/api';

const route = useRoute();
const router = useRouter();
const state = ref<'waiting' | 'verifying' | 'verified'>('waiting');
const errorKey = ref('');
const signInQuery = computed(() => ({ lang: route.query.lang, redirect: route.query.redirect }));

/** Redeems the link once while its route is active and clears consumed tokens from the URL. */
async function verify(token: string, signal: AbortSignal) {
  state.value = 'verifying';
  errorKey.value = '';
  try {
    const { error } = await fetchVerifyEmail(token, signal);
    if (signal.aborted) return;
    if (error) {
      errorKey.value = error.errorKey;
      state.value = 'waiting';
      return;
    }
    state.value = 'verified';
    const query = { ...route.query };
    delete query.token;
    await router.replace({ name: 'login', params: { module: 'verify-email' }, query, hash: route.hash });
  } catch {
    if (!signal.aborted) {
      errorKey.value = 'error.general';
      state.value = 'waiting';
    }
  }
}

watch(() => route.query.token, (token, _, onCleanup) => {
  if (typeof token !== 'string' || !token || route.params.module !== 'verify-email') return;
  const controller = new AbortController();
  onCleanup(() => controller.abort());
  void verify(token, controller.signal);
}, { immediate: true });
</script>

<template>
  <div>
    <NAlert v-if="errorKey" type="error" role="alert">{{ translateError(errorKey) }}</NAlert>
    <NAlert v-else-if="state === 'verified'" type="success" role="status">{{ $t('page.login.verifyEmail.success') }}</NAlert>
    <p v-else role="status">{{ $t(state === 'verifying' ? 'page.login.verifyEmail.loading' : 'page.login.verifyEmail.waiting') }}</p>
    <RouterLink class="mt-16px block text-center text-primary" :to="{ name: 'login', params: { module: 'pwd-login' }, query: signInQuery }">
      {{ $t('page.login.common.signIn') }}
    </RouterLink>
  </div>
</template>
