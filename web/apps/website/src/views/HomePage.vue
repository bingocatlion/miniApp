<script setup lang="ts">
import { RouterLink } from 'vue-router';
import { publicPages } from '../router/pages';

const siteTitle = import.meta.env.VITE_APP_TITLE;
</script>

<template>
  <h1>{{ siteTitle }}</h1>
  <nav aria-label="站点导航">
    <ul class="site-links">
      <li v-for="page in publicPages" :key="page.name">
        <RouterLink :to="{ name: page.name }">{{ page.title }}</RouterLink>
      </li>
    </ul>
  </nav>
</template>
