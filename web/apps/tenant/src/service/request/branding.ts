import { createFlatRequest } from '@sa/axios';
import { getServiceBaseURL } from '@/utils/service';

const proxy = import.meta.env.DEV && import.meta.env.VITE_HTTP_PROXY === 'Y';
const { otherBaseURL } = getServiceBaseURL(import.meta.env, proxy);
const request = createFlatRequest<unknown, unknown, Record<string, never>>({
  baseURL: otherBaseURL.public || '/api/v1/public',
  timeout: 1_500
});

/** Reads public branding without the authenticated console request pipeline. */
export async function fetchTenantBranding(domain: string) {
  const result = await request({ method: 'get', url: '/tenant-branding', params: { domain } });
  return result.data ?? result.response?.data;
}
