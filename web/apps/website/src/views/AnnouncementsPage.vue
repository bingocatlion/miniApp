<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue';
import { RouterLink } from 'vue-router';
import { useWebsiteLocale } from '../locale';
import { fetchAnnouncements } from '../public-api';
import type { Announcement } from '../public-api';

const { locale, defaultLocale, messages } = useWebsiteLocale();
const page = ref(1);
const totalPages = ref(0);
const entries = shallowRef<Announcement[]>([]);
const status = ref<'loading' | 'ready' | 'error'>('loading');
const formatter = computed(() => new Intl.DateTimeFormat(locale.value, { dateStyle: 'medium', timeZone: 'UTC' }));

/** Loads the selected page and cancels the request when the selection or route changes. */
async function loadPage(current: number, onCleanup: (cleanup: () => void) => void) {
  const controller = new AbortController();
  onCleanup(() => controller.abort());
  status.value = 'loading';
  const result = await fetchAnnouncements(current, controller.signal);
  if (controller.signal.aborted) return;
  if (!result) {
    status.value = 'error';
    return;
  }
  if (current > 1 && current > result.totalPages) {
    page.value = Math.max(1, result.totalPages);
    return;
  }
  entries.value = result.items;
  totalPages.value = result.totalPages;
  status.value = 'ready';
}

watch(page, (current, _, onCleanup) => loadPage(current, onCleanup), { immediate: true });

/** Selects the available translation, preferring the active and platform default languages. */
function translated(translations: Record<string, string>) {
  return translations[locale.value] || translations[defaultLocale.value] || Object.values(translations).find(Boolean) || '';
}

/** Formats the publication date in the active site language. */
function publicationDate(value: string) {
  return formatter.value.format(new Date(value));
}
</script>

<template>
  <h1>{{ messages.route.announcements }}</h1>
  <p v-if="status === 'loading'" role="status">{{ messages.announcements.loading }}</p>
  <p v-else-if="status === 'error'" role="status">{{ messages.announcements.error }}</p>
  <p v-else-if="!entries.length" role="status">{{ messages.announcements.empty }}</p>
  <template v-else>
    <ul class="announcements">
      <li v-for="entry in entries" :key="entry.id">
        <details>
          <summary>
            <span>{{ translated(entry.title_i18n) }}</span>
            <time :datetime="entry.published_at">{{ publicationDate(entry.published_at) }}</time>
          </summary>
          <p>{{ translated(entry.body_i18n) }}</p>
        </details>
      </li>
    </ul>
  </template>
  <nav v-if="totalPages > 1 || page > 1" class="announcement-pages" :aria-label="messages.announcements.pages">
    <button type="button" :disabled="page <= 1 || status === 'loading'" @click="page--">{{ messages.announcements.previous }}</button>
    <span>{{ page }} / {{ Math.max(1, totalPages) }}</span>
    <button type="button" :disabled="page >= totalPages || status === 'loading'" @click="page++">{{ messages.announcements.next }}</button>
  </nav>
  <RouterLink :to="{ name: 'home', query: { lang: locale } }">{{ messages.page.back }}</RouterLink>
</template>

<style scoped>
.announcements {
  padding: 0;
  list-style: none;
}

.announcements details {
  padding: 0.8rem 1rem;
  border-bottom: 1px solid #d3dce6;
}

.announcements summary {
  cursor: pointer;
}

.announcements time {
  display: block;
  color: #4c6074;
  font-size: 0.875rem;
}

.announcements p {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.announcement-pages {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  margin: 1rem 0;
}

.announcement-pages button {
  font: inherit;
}
</style>
