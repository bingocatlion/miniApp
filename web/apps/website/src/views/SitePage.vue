<script setup lang="ts">
import { RouterLink } from 'vue-router';

defineProps<{ title: string }>();
</script>

<template>
  <h1>{{ title }}</h1>
  <RouterLink :to="{ name: 'home' }">返回首页</RouterLink>
</template>
