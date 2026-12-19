<script setup lang="ts">
import { RouterLink } from 'vue-router';
import { publicPages } from '../router/pages';
import { useWebsiteLocale } from '../locale';

const siteTitle = import.meta.env.VITE_APP_TITLE;
const { locale, messages } = useWebsiteLocale();
</script>

<template>
  <h1>{{ siteTitle }}</h1>
  <nav :aria-label="messages.page.navigation">
    <ul class="site-links">
      <li v-for="page in publicPages" :key="page.name">
        <RouterLink :to="{ name: page.name, query: { lang: locale } }">{{ messages.route[page.name] }}</RouterLink>
      </li>
      <li><a href="/docs/">{{ messages.page.docs }}</a></li>
    </ul>
  </nav>
</template>
