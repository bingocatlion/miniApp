<script setup lang="ts">
import { RouterView, useRoute, useRouter } from 'vue-router';
import { isWebLocale, languageOptions } from '@mp/web-locales/website';
import { useWebsiteLocale } from '../locale';

const route = useRoute();
const router = useRouter();
const { locale, messages } = useWebsiteLocale();

/** Changes the public page language while preserving the current page and query. */
function selectLanguage(event: Event) {
  const selection = (event.target as HTMLSelectElement).value;
  if (isWebLocale(selection)) {
    void router.replace({ path: route.path, query: { ...route.query, lang: selection }, hash: route.hash });
  }
}
</script>

<template>
  <main class="site-shell">
    <label class="site-language">
      {{ messages.page.language }}
      <select :value="locale" @change="selectLanguage">
        <option v-for="option in languageOptions" :key="option.key" :value="option.key" :lang="option.key">
          {{ option.label }}
        </option>
      </select>
    </label>
    <RouterView />
  </main>
</template>
