<script setup lang="ts">
import { computed, ref } from 'vue';
import { useAuthStore } from '@/store/modules/auth';
import { $t } from '@/locales';

const auth = useAuthStore();
const factor = ref('');
const recovery = ref(false);
const label = computed(() => $t(recovery.value ? 'page.login.mfa.recoveryCode' : 'page.login.mfa.code'));
const canSubmit = computed(() => recovery.value ? factor.value.trim().length > 0 : /^\d{6}$/.test(factor.value));

/** Clears the previous factor before switching to the alternate verification method. */
function switchMethod() {
  recovery.value = !recovery.value;
  factor.value = '';
}

/** Submits the selected factor against the current login challenge. */
async function submit() {
  if (!canSubmit.value || auth.loginLoading) return;
  await auth.verifyMfa(recovery.value ? { recovery_code: factor.value.trim().toUpperCase() } : { totp: factor.value });
  factor.value = '';
}
</script>

<template>
  <form class="flex flex-col gap-12px" @submit.prevent="submit">
    <NAlert v-if="auth.loginError" type="error" role="alert">{{ $t('page.login.mfa.verifyFailed') }}</NAlert>
    <NInput
      v-model:value="factor"
      :placeholder="label"
      :maxlength="recovery ? 26 : 6"
      :input-props="{ 'aria-label': label, autocomplete: recovery ? 'off' : 'one-time-code', inputmode: recovery ? 'text' : 'numeric' }"
    />
    <NButton attr-type="submit" type="primary" block :loading="auth.loginLoading" :disabled="!canSubmit">
      {{ $t('page.login.mfa.verify') }}
    </NButton>
    <div class="flex justify-between">
      <NButton quaternary :disabled="auth.loginLoading" @click="auth.cancelMfaChallenge()">{{ $t('page.login.common.back') }}</NButton>
      <NButton quaternary :disabled="auth.loginLoading" @click="switchMethod">
        {{ $t(recovery ? 'page.login.mfa.useAuthenticator' : 'page.login.mfa.useRecovery') }}
      </NButton>
    </div>
  </form>
</template>
