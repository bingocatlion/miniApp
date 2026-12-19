import { computed, ref } from 'vue';
import { defineStore } from 'pinia';
import { getConsoleApi } from '@/service/request';
import { fetchOpsTenantChoices } from '@/service/api/ops-tenant';
import { localStg } from '@/utils/storage';

interface TenantChoice {
  tenant_ref: string;
  name: string;
  state: 'active';
}

const publicTenantRef = /^mp_tnt_[0-7][0-9A-HJKMNP-TV-Z]{25}$/;

/** Validates the currently loose directory DTO at the console boundary. */
function isTenantChoice(value: unknown): value is TenantChoice {
  if (!value || typeof value !== 'object') return false;
  const item = value as Partial<TenantChoice>;
  return typeof item.tenant_ref === 'string' && publicTenantRef.test(item.tenant_ref)
    && typeof item.name === 'string' && item.state === 'active';
}

export const useOpsTenantStore = defineStore('ops-tenant', () => {
  const tenantRef = ref<string | null>(null);
  const choices = ref<TenantChoice[]>([]);
  const loading = ref(false);
  const error = ref(false);
  const tenantName = computed(() => choices.value.find(choice => choice.tenant_ref === tenantRef.value)?.name);
  let account = '';
  let epoch = 0;
  let loaded = false;
  let pending: Promise<boolean> | undefined;

  /** Loads the entire active directory, keeping partially loaded pages out of the picker. */
  function loadChoices(): Promise<boolean> {
    if (!account) return Promise.resolve(false);
    if (loaded) return Promise.resolve(true);
    if (pending) return pending;
    const current = epoch;
    loading.value = true;
    error.value = false;
    pending = (async () => {
      const results = new Map<string, TenantChoice>();
      for (let page = 1; ; page++) {
        const { data } = await fetchOpsTenantChoices(page);
        if (current !== epoch) return false;
        const result = data as { items?: unknown; pagination?: { total?: unknown } } | null;
        const total = result?.pagination?.total;
        if (!Array.isArray(result?.items) || !result.items.every(isTenantChoice)
          || typeof total !== 'number' || !Number.isSafeInteger(total) || total < 0) {
          error.value = true;
          return false;
        }
        for (const item of result.items) results.set(item.tenant_ref, item);
        if (result.items.length === 0 || page * 100 >= total) break;
      }
      choices.value = Array.from(results.values());
      loaded = true;
      return true;
    })().catch(() => {
      if (current === epoch) error.value = true;
      return false;
    }).finally(() => {
      if (current !== epoch) return;
      loading.value = false;
      pending = undefined;
    });
    return pending;
  }

  /** Changes the request scope and persists it for the authenticated operator. */
  async function setTenant(next: string | null): Promise<boolean> {
    if (!account) return false;
    if (next === tenantRef.value) {
      if (next === null) localStg.remove('opsTenant');
      return false;
    }
    if (next !== null && !choices.value.some(choice => choice.tenant_ref === next)) return false;
    const current = epoch;
    const { sdk } = await getConsoleApi();
    if (current !== epoch) return false;
    sdk.setTenant(next);
    tenantRef.value = next;
    if (next) localStg.set('opsTenant', { account, tenantRef: next });
    else localStg.remove('opsTenant');
    return true;
  }

  /** Restores a saved selection only while the same operator can still select that active tenant. */
  async function prepare(operator: string, permitted: boolean) {
    if (!operator || !permitted) {
      if (account || localStg.get('opsTenant')) await reset();
      return;
    }
    const saved = localStg.get('opsTenant');
    if (operator !== account) {
      const current = epoch;
      if (account) {
        await reset();
        if (epoch !== current + 1) return;
      }
      account = operator;
    }
    if (saved?.account !== account || typeof saved.tenantRef !== 'string') {
      localStg.remove('opsTenant');
      return;
    }
    if (saved.tenantRef === tenantRef.value) return;
    const current = epoch;
    if (!(await loadChoices()) || current !== epoch) return;
    const latest = localStg.get('opsTenant');
    if (latest?.account !== account || latest.tenantRef !== saved.tenantRef) return;
    if (!(await setTenant(saved.tenantRef)) && current === epoch && tenantRef.value === null) {
      localStg.remove('opsTenant');
    }
  }

  /** Clears this account's scope and invalidates late responses as soon as it signs out. */
  async function reset() {
    const hadTenant = tenantRef.value !== null;
    const current = ++epoch;
    account = '';
    pending = undefined;
    loaded = false;
    choices.value = [];
    loading.value = false;
    error.value = false;
    tenantRef.value = null;
    localStg.remove('opsTenant');
    if (hadTenant) {
      const { sdk } = await getConsoleApi();
      if (epoch === current) sdk.setTenant(null);
    }
  }

  return { tenantRef, tenantName, choices, loading, error, prepare, loadChoices, setTenant, reset };
});
