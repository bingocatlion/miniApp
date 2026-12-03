<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { $t } from '@/locales';
import { useAuthStore } from '@/store/modules/auth';
import { useOpsTenantStore } from '@/store/modules/ops-tenant';
import { useRouteStore } from '@/store/modules/route';

const store = useOpsTenantStore();
const auth = useAuthStore();
const routes = useRouteStore();
const switching = ref(false);
const options = computed(() => [
  { label: $t('opsTenant.all'), value: '' },
  ...store.choices.map(tenant => ({ label: tenant.name, value: tenant.tenant_ref }))
]);

onMounted(() => { void store.loadChoices(); });

/** Retries a failed directory read and reapplies the saved selection when available. */
async function retryDirectory() {
  if (await store.loadChoices()) await auth.prepareTenantContext();
}

/** Changes scope and drops the mounted view and its route cache. */
async function selectTenant(reference: string) {
  if (switching.value) return;
  switching.value = true;
  try {
    if (await store.setTenant(reference || null)) await routes.resetRouteCache();
  } catch {
    window.$message?.error($t('opsTenant.switchFailed'));
  } finally {
    switching.value = false;
  }
}
</script>

<template>
  <div data-testid="ops-tenant-switcher" class="flex-y-center gap-4px mr-6px" :title="store.tenantName ?? $t('opsTenant.label')">
    <NSelect
      class="w-112px sm:w-176px"
      size="small"
      filterable
      :input-props="{ 'aria-label': $t('opsTenant.label') }"
      :value="store.tenantRef ?? ''"
      :options="options"
      :loading="store.loading"
      :disabled="switching"
      @update:value="selectTenant"
    />
    <NButton
      v-if="store.error"
      size="tiny"
      quaternary
      :title="$t('opsTenant.directoryUnavailable')"
      @click="retryDirectory"
    >
      {{ $t('opsTenant.retry') }}
    </NButton>
  </div>
</template>
