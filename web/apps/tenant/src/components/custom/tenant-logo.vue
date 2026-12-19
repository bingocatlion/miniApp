<script setup lang="ts">
import { useBrandingStore } from '@/store/modules/branding';

defineOptions({ name: 'TenantLogo', inheritAttrs: false });
const branding = useBrandingStore();
</script>

<template>
  <img v-if="branding.logoUrl" v-bind="$attrs" :src="branding.logoUrl" alt="" class="object-contain" />
  <SystemLogo v-else v-bind="$attrs" />
</template>
