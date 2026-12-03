<script setup lang="ts">
import { computed, reactive } from 'vue';
import { $t } from '@/locales';
import { useAuthStore } from '@/store/modules/auth';
import { useNaiveForm } from '@/hooks/common/form';

defineOptions({ name: 'PwdLogin' });

const authStore = useAuthStore();
const { formRef, validate } = useNaiveForm();
const model = reactive({ userName: '', password: '' });

const rules = computed<Record<keyof typeof model, App.Global.FormRule>>(() => ({
  userName: { required: true, message: $t('form.userName.required') },
  password: { required: true, message: $t('form.pwd.required') }
}));

/** Submits the credentials only after the form has passed validation. */
async function handleSubmit() {
  const valid = await validate().then(() => true, () => false);
  if (valid && !authStore.loginLoading) {
    await authStore.login({ username: model.userName, password: model.password });
  }
}
</script>

<template>
  <NForm ref="formRef" :model="model" :rules="rules" size="large" :show-label="false" @submit.prevent="handleSubmit">
    <NAlert v-if="authStore.loginError" type="error" class="mb-16px" role="alert">
      {{ authStore.loginError.code === 1100 ? $t('page.login.pwdLogin.authFailed') : $t('common.error') }}
    </NAlert>
    <NFormItem path="userName">
      <NInput
        v-model:value="model.userName"
        :placeholder="$t('page.login.common.userNamePlaceholder')"
        :input-props="{ autocomplete: 'username', 'aria-label': $t('page.login.common.userNamePlaceholder') }"
      />
    </NFormItem>
    <NFormItem path="password">
      <NInput
        v-model:value="model.password"
        type="password"
        show-password-on="click"
        :placeholder="$t('page.login.common.passwordPlaceholder')"
        :input-props="{ autocomplete: 'current-password', 'aria-label': $t('page.login.common.passwordPlaceholder') }"
      />
    </NFormItem>
    <NButton type="primary" attr-type="submit" size="large" round block :loading="authStore.loginLoading">
      {{ $t('page.login.common.signIn') }}
    </NButton>
  </NForm>
</template>
