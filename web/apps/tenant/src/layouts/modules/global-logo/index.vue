<script setup lang="ts">
import TenantLogo from '@/components/custom/tenant-logo.vue';
import { useBrandingStore } from '@/store/modules/branding';

defineOptions({
  name: 'GlobalLogo'
});
const branding = useBrandingStore();

interface Props {
  /** Whether to show the title */
  showTitle?: boolean;
}

withDefaults(defineProps<Props>(), {
  showTitle: true
});
</script>

<template>
  <RouterLink to="/" class="w-full flex-center nowrap-hidden" :aria-label="branding.name">
    <TenantLogo class="size-32px" />
    <h2 v-show="showTitle" class="pl-8px text-16px text-primary font-bold transition duration-300 ease-in-out">
      {{ branding.name }}
    </h2>
  </RouterLink>
</template>

<style scoped></style>
