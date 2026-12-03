<script setup lang="ts">
import { computed } from 'vue';

interface Props {
  url: string;
}

const props = defineProps<Props>();

/** Limits embedded documents to the configured HTTPS documentation origin. */
const documentUrl = computed(() => {
  try {
    const target = new URL(props.url);
    const docs = new URL(import.meta.env.VITE_MP_DOCS_URL);
    if (target.protocol === 'https:' && target.origin === docs.origin && !target.username && !target.password) {
      return target.href;
    }
  } catch {
    return undefined;
  }
  return undefined;
});
</script>

<template>
  <iframe
    v-if="documentUrl"
    id="iframePage"
    class="size-full"
    :src="documentUrl"
    :title="$t('route.iframe-page')"
    sandbox="allow-scripts"
    referrerpolicy="no-referrer"
  ></iframe>
  <ExceptionBase v-else type="404" />
</template>

<style scoped></style>
