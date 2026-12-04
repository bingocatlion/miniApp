<script setup lang="ts">
import { useRoute, useRouter } from 'vue-router';

const route = useRoute();
const router = useRouter();

void router.replace({ name: 'login', params: { module: 'verify-email' }, query: route.query, hash: route.hash });
</script>

<template><div /></template>
