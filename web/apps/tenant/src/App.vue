<script setup lang="ts">
import { computed } from 'vue';
import { NConfigProvider, darkTheme } from 'naive-ui';
import type { WatermarkProps } from 'naive-ui';
import { useConsoleOnline } from '@mp/console-sdk-adapter/vue';
import { ContractVersionBanner, OfflineBanner } from '@mp/web-shared/async-state';
import { naiveDateLocales, naiveLocales } from './locales/naive';
import { useAppStore } from './store/modules/app';
import { useThemeStore } from './store/modules/theme';
import { useBrandingStore } from './store/modules/branding';
import { $t } from './locales';

defineOptions({
  name: 'App'
});

const appStore = useAppStore();
const themeStore = useThemeStore();
const branding = useBrandingStore();
const online = useConsoleOnline();

const naiveDarkTheme = computed(() => (themeStore.darkMode ? darkTheme : undefined));

const naiveLocale = computed(() => {
  return naiveLocales[appStore.locale];
});

const naiveDateLocale = computed(() => {
  return naiveDateLocales[appStore.locale];
});

const watermarkProps = computed<WatermarkProps>(() => {
  return {
    content: themeStore.watermarkContent,
    cross: true,
    fullscreen: true,
    fontSize: 16,
    lineHeight: 16,
    width: 384,
    height: 384,
    xOffset: 12,
    yOffset: 60,
    rotate: -15,
    zIndex: 9999
  };
});
</script>

<template>
  <NConfigProvider
    :theme="naiveDarkTheme"
    :theme-overrides="themeStore.naiveTheme"
    :locale="naiveLocale"
    :date-locale="naiveDateLocale"
    class="h-full"
  >
    <AppProvider>
      <ContractVersionBanner :locale="appStore.locale" />
      <main v-if="branding.status === 'unbound'" class="size-full flex-col-center gap-12px text-center">
        <h1 class="text-24px font-medium">{{ $t('page.branding.unbound') }}</h1>
      </main>
      <template v-else>
        <NAlert v-if="branding.status === 'unavailable'" type="warning" role="status" :title="$t('page.branding.unavailable')" />
        <OfflineBanner :offline="!online" :locale="appStore.locale" />
        <RouterView class="bg-layout" />
        <NWatermark v-if="themeStore.watermark.visible" v-bind="watermarkProps" />
      </template>
    </AppProvider>
  </NConfigProvider>
</template>

<style scoped></style>
