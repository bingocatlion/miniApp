import { addAPIProvider, addCollection } from '@iconify/vue';

declare const MENU_ICONS: Parameters<typeof addCollection>[0];

/** Registers menu icons from the local build before the console starts rendering. */
export function setupIconifyOffline() {
  addCollection(MENU_ICONS);

  const { VITE_ICONIFY_URL } = import.meta.env;

  if (VITE_ICONIFY_URL) {
    addAPIProvider('', { resources: [VITE_ICONIFY_URL] });
  }
}
