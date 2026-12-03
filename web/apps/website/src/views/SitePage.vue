<script setup lang="ts">
import { RouterLink } from 'vue-router';
import type { WebsitePageKey } from '@mp/web-locales/website';
import { useWebsiteLocale } from '../locale';

defineProps<{ titleKey: WebsitePageKey }>();
const { locale, messages } = useWebsiteLocale();
</script>

<template>
  <h1>{{ messages.route[titleKey] }}</h1>
  <RouterLink :to="{ name: 'home', query: { lang: locale } }">{{ messages.page.back }}</RouterLink>
</template>
