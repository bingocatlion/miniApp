import { getConsoleApi } from '../request';

/** Reads a bounded page of tenant choices with the generated, permission-checked method. */
export async function fetchOpsTenantChoices(page: number) {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.tenants.list(undefined, { query: { state: 'active', page, page_size: 100 } }));
}
