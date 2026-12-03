<script setup lang="ts">
defineProps<{ title: string; status: string }>();
</script>

<template>
  <NCard :bordered="false">
    <h1 class="text-20px font-medium">{{ title }}</h1>
    <NEmpty class="py-24px" :description="status" />
  </NCard>
</template>
