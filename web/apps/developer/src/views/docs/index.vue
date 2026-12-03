<script setup lang="ts">
import DocumentationFrame from '@/views/_builtin/iframe-page/[url].vue';

const docsUrl = import.meta.env.VITE_MP_DOCS_URL;
</script>

<template>
  <DocumentationFrame :url="docsUrl" />
</template>
