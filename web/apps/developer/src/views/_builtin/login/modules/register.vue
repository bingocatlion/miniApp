<script setup lang="ts">
import { computed, onScopeDispose, reactive, ref } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { PERM, rules } from '@mp/web-shared';
import { useNaiveForm } from '@/hooks/common/form';
import { $t, getLocale, translateError } from '@/locales';
import { fetchRegister } from '@/service/api';

const route = useRoute();
const router = useRouter();
const { formRef, validate } = useNaiveForm();
const model = reactive({ email: '', display_name: '', password: '', locale: getLocale() });
const fields = computed(() => [
  { name: 'email', label: $t('page.login.register.email'), autocomplete: 'email' },
  { name: 'display_name', label: $t('page.login.register.displayName'), autocomplete: 'name' },
  { name: 'password', label: $t('page.login.register.password'), autocomplete: 'new-password' }
] as const);
const query = computed(() => ({ lang: route.query.lang, redirect: route.query.redirect }));
const fieldErrors = ref<Record<string, string>>({});
const formError = ref('');
const pending = ref(false);
const controller = new AbortController();
onScopeDispose(() => controller.abort());

/** Submits the catalog fields and displays server validation beside the matching inputs. */
async function submit() {
  if (pending.value) return;
  pending.value = true;
  fieldErrors.value = {};
  formError.value = '';
  try {
    model.locale = getLocale();
    model.email = model.email.trim();
    model.display_name = model.display_name.trim();
    if (!(await validate().then(() => true, () => false)) || controller.signal.aborted) return;
    const invite = route.query.tenant_invite;
    const { error } = await fetchRegister({ ...model, ...(typeof invite === 'string' && invite ? { tenant_invite: invite } : {}) }, controller.signal);
    if (controller.signal.aborted) return;
    if (!error) {
      await router.replace({ name: 'login', params: { module: 'verify-email' }, query: query.value });
      return;
    }
    if (error.code === 1201) fieldErrors.value.email = error.errorKey;
    const invalid = error.details?.fields;
    if (error.code === 1001 && Array.isArray(invalid)) {
      for (const item of invalid) {
        const field = item && typeof item === 'object' ? item.field : item;
        if (fields.value.some(candidate => candidate.name === field)) fieldErrors.value[field] = error.errorKey;
      }
    }
    if (!Object.keys(fieldErrors.value).length) formError.value = error.errorKey;
  } catch {
    if (!controller.signal.aborted) formError.value = 'error.general';
  } finally {
    pending.value = false;
  }
}
</script>

<template>
  <NForm ref="formRef" :model="model" :rules="rules[PERM.auth.register]" size="large" @submit.prevent="submit">
    <NAlert v-if="formError" class="mb-16px" type="error" role="alert">{{ translateError(formError) }}</NAlert>
    <NFormItem
      v-for="field in fields"
      :key="field.name"
      :label="field.label"
      :path="field.name"
      :validation-status="fieldErrors[field.name] ? 'error' : undefined"
      :feedback="fieldErrors[field.name] ? translateError(fieldErrors[field.name]) : undefined"
    >
      <NInput
        v-model:value="model[field.name]"
        :type="field.name === 'password' ? 'password' : 'text'"
        :input-props="{ autocomplete: field.autocomplete, 'aria-label': field.label }"
        @update:value="delete fieldErrors[field.name]"
      />
    </NFormItem>
    <NButton type="primary" attr-type="submit" size="large" round block :loading="pending">
      {{ $t('page.login.pwdLogin.register') }}
    </NButton>
    <RouterLink class="mt-16px block text-center text-primary" :to="{ name: 'login', params: { module: 'pwd-login' }, query }">
      {{ $t('page.login.common.signIn') }}
    </RouterLink>
  </NForm>
</template>
