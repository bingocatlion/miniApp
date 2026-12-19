<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue';
import { NQrCode } from 'naive-ui';
import type { ConsoleMfaSetup } from '@mp/console-sdk-adapter';
import { useAuthStore } from '@/store/modules/auth';
import { $t } from '@/locales';

const auth = useAuthStore();
const setup = ref<ConsoleMfaSetup>();
const totp = ref('');
let started = false;
let mounted = true;

/** Generates setup material for the current restricted session. */
async function loadSetup() {
  started = true;
  setup.value = undefined;
  totp.value = '';
  const enrollment = await auth.beginMfaEnrollment();
  if (mounted) setup.value = enrollment;
}

watch(() => auth.loginLoading, loading => {
  if (!loading && !started) void loadSetup();
}, { immediate: true });

onBeforeUnmount(() => {
  mounted = false;
  setup.value = undefined;
  totp.value = '';
});

/** Confirms setup using the active challenge and clears the submitted code. */
async function submit() {
  if (!setup.value || !/^\d{6}$/.test(totp.value) || auth.loginLoading) return;
  await auth.confirmMfaEnrollment(setup.value.challengeId, totp.value);
  totp.value = '';
}
</script>

<template>
  <form class="flex flex-col gap-12px" @submit.prevent="submit">
    <NAlert v-if="auth.loginError" type="error" role="alert">{{ $t('page.login.mfa.verifyFailed') }}</NAlert>
    <template v-if="setup">
      <p>{{ $t('page.login.mfa.scan') }}</p>
      <NQrCode
        class="mx-auto"
        :value="setup.authenticatorUri"
        :size="160"
        role="img"
        :aria-label="$t('page.login.mfa.qrCode')"
      />
      <div>
        <h3 class="font-medium">{{ $t('page.login.mfa.recoveryCodes') }}</h3>
        <p class="my-4px">{{ $t('page.login.mfa.saveRecovery') }}</p>
        <ul class="grid grid-cols-2 gap-x-8px gap-y-2px">
          <li v-for="code in setup.recoveryCodes" :key="code" class="break-all font-mono text-12px">{{ code }}</li>
        </ul>
      </div>
      <NInput
        v-model:value="totp"
        :maxlength="6"
        :placeholder="$t('page.login.mfa.code')"
        :input-props="{ 'aria-label': $t('page.login.mfa.code'), autocomplete: 'one-time-code', inputmode: 'numeric' }"
      />
      <NButton attr-type="submit" type="primary" block :loading="auth.loginLoading" :disabled="!/^\d{6}$/.test(totp)">
        {{ $t('page.login.mfa.verify') }}
      </NButton>
    </template>
    <div class="flex flex-wrap justify-between">
      <NButton quaternary @click="auth.logout()">{{ $t('common.logout') }}</NButton>
      <NButton quaternary :loading="auth.loginLoading" @click="loadSetup">{{ $t('page.login.mfa.newSetup') }}</NButton>
    </div>
  </form>
</template>
