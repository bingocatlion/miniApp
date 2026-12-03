<script setup lang="ts">
import { computed, reactive } from 'vue';
import { $t } from '@/locales';
import { useAuthStore } from '@/store/modules/auth';
import { useFormRules, useNaiveForm } from '@/hooks/common/form';

defineOptions({ name: 'PwdLogin' });

const authStore = useAuthStore();
const { formRef, validate } = useNaiveForm();
const model = reactive({ userName: '', password: '' });

const rules = computed<Record<keyof typeof model, App.Global.FormRule[]>>(() => {
  const { formRules } = useFormRules();
  return { userName: formRules.userName, password: formRules.pwd };
});

/** Submits the credentials only after the form has passed validation. */
async function handleSubmit() {
  const valid = await validate().then(() => true, () => false);
  if (valid && !authStore.loginLoading) {
    await authStore.login(model.userName, model.password);
  }
}
</script>

<template>
  <NForm ref="formRef" :model="model" :rules="rules" size="large" :show-label="false" @submit.prevent="handleSubmit">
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
