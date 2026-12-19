import type { WebsitePageKey } from '@mp/web-locales/website';

/** Each public section appears in both the static router and the home navigation. */
export const publicPages = [
  { path: 'pricing', name: 'pricing' },
  { path: 'apply', name: 'apply' },
  { path: 'announcements', name: 'announcements' },
  { path: 'account/authorizations', name: 'account_authorizations' }
] as const satisfies readonly { path: string; name: WebsitePageKey }[];
