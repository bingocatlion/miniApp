import { defineStore } from 'pinia';
import { computed, ref } from 'vue';
import { isWebLocale } from '@mp/web-locales';
import type { WebLocale } from '@mp/web-locales';
import { fetchTenantBranding } from '@/service/request/branding';

interface Branding {
  name: string;
  primaryColor: string;
  logoUrl: string;
  authIssuer: string;
  locales: WebLocale[];
}

type Status = 'default' | 'loaded' | 'unavailable' | 'unbound';

/** Accepts HTTPS media and same-origin local assets, with no URL credentials. */
function imageUrl(value: unknown) {
  if (typeof value !== 'string' || !value) return '';
  try {
    const location = globalThis.location;
    const url = new URL(value, location.origin);
    if (!url.username && !url.password && (url.protocol === 'https:' || (url.protocol === 'http:' && url.origin === location.origin))) {
      return url.href;
    }
  } catch { /* Invalid or unavailable logo URL. */ }
  return '';
}

/** Accepts an explicitly configured HTTPS sign-in origin. */
function issuerUrl(value: unknown) {
  if (typeof value !== 'string' || !/^https:\/\//i.test(value)) return '';
  return imageUrl(value);
}

/** Validates the public response before applying brand styles and navigation links. */
function readBranding(data: unknown): Branding | undefined {
  if (!data || typeof data !== 'object') return;
  const record = data as Record<string, unknown>;
  if (typeof record.name !== 'string' || !record.name.trim()) return;
  const color = typeof record.primary_color === 'string' ? record.primary_color.toLowerCase() : '';
  const primaryColor = /^#[\da-f]{3}$/.test(color) ? `#${color.slice(1).replace(/./g, part => part.repeat(2))}`
    : /^#[\da-f]{6}$/.test(color) ? color : '';
  return {
    name: record.name.trim(), primaryColor,
    logoUrl: imageUrl(record.logo_url), authIssuer: issuerUrl(record.auth_issuer),
    locales: Array.isArray(record.locales) ? [...new Set(record.locales.filter(isWebLocale))] : []
  };
}

/** Holds the resolved branding for the hostname serving the tenant console. */
export const useBrandingStore = defineStore('branding', () => {
  const result = ref<Branding>();
  const status = ref<Status>('default');
  const name = computed(() => result.value?.name ?? import.meta.env.VITE_APP_TITLE);
  const primaryColor = computed(() => result.value?.primaryColor ?? '');
  const logoUrl = computed(() => result.value?.logoUrl ?? '');
  const authIssuer = computed(() => result.value?.authIssuer ?? '');
  const locales = computed(() => result.value?.locales ?? []);

  /** Resolves the brand in three bounded attempts before the router is installed. */
  async function bootstrapBranding(domain: string, load = fetchTenantBranding) {
    for (let attempt = 0; attempt < 3; attempt++) {
      const raw = await load(domain).catch(() => undefined);
      const envelope = raw && typeof raw === 'object' ? raw as { code?: unknown; data?: unknown } : undefined;
      if (envelope?.code === 1300) {
        status.value = 'unbound';
        return;
      }
      const branding = envelope?.code === 0 ? readBranding(envelope.data) : undefined;
      if (branding) {
        result.value = branding;
        document.title = branding.name;
        if (branding.logoUrl) {
          const favicon = document.querySelector<HTMLLinkElement>('link[rel="icon"]') ?? document.createElement('link');
          favicon.rel = 'icon';
          favicon.href = branding.logoUrl;
          if (!favicon.isConnected) document.head.appendChild(favicon);
        }
        status.value = 'loaded';
        return;
      }
    }
    status.value = 'unavailable';
  }

  return { bootstrapBranding, status, name, primaryColor, logoUrl, authIssuer, locales };
});
