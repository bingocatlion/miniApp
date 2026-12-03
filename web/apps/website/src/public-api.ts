import { createFlatRequest } from '@sa/axios';
import { isWebLocale } from '@mp/web-locales/website';
import type { WebLocale } from '@mp/web-locales';

type Fields = Record<string, unknown>;

export interface WebsiteLocales {
  supported: WebLocale[];
  default: WebLocale;
}

export interface Announcement {
  id: string;
  title_i18n: Record<string, string>;
  body_i18n: Record<string, string>;
  published_at: string;
}

interface AnnouncementPage {
  items: Announcement[];
  totalPages: number;
}

const request = createFlatRequest<Fields, Fields, Record<string, never>>(
  { baseURL: '/api/v1/public', timeout: 4000, withCredentials: false },
  { isBackendSuccess: response => response.data?.code === 0 }
);

/** Distinguishes object payloads from arrays and malformed response bodies. */
function isRecord(value: unknown): value is Fields {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

/** Checks the translation dictionary before rendering it as text. */
function isTranslations(value: unknown): value is Record<string, string> {
  return isRecord(value) && Object.values(value).every(translation => typeof translation === 'string');
}

/** Validates the fields used by the announcement page. */
function isAnnouncement(value: unknown): value is Announcement {
  return isRecord(value) && typeof value.id === 'string' && !!value.id
    && isTranslations(value.title_i18n) && isTranslations(value.body_i18n)
    && typeof value.published_at === 'string' && Number.isFinite(Date.parse(value.published_at));
}

/** Reads supported languages that the current site actually has bundles for. */
export async function fetchWebsiteLocales(): Promise<WebsiteLocales | null> {
  const { data } = await request({ method: 'get', url: '/locales', signal: AbortSignal.timeout(4000) });
  const payload = data?.data;
  if (!isRecord(payload) || !Array.isArray(payload.supported)) return null;
  const supported = Array.from(new Set(payload.supported.filter(isWebLocale)));
  if (!supported.length) return null;
  const fallback = isWebLocale(payload.default) && supported.includes(payload.default) ? payload.default : supported[0];
  return { supported, default: fallback };
}

/** Reads one page of public announcements together with the platform's page count. */
export async function fetchAnnouncements(page: number, signal: AbortSignal): Promise<AnnouncementPage | null> {
  const { data } = await request({ method: 'get', url: '/announcements', params: { page, page_size: 10 }, signal });
  if (!data || !Array.isArray(data.data) || !data.data.every(isAnnouncement) || !isRecord(data.pagination)) return null;
  const totalPages = data.pagination.total_pages;
  if (typeof totalPages !== 'number' || !Number.isSafeInteger(totalPages) || totalPages < 0) return null;
  return { items: data.data, totalPages };
}
