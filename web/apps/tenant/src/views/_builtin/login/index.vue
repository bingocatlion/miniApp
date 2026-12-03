<script setup lang="ts">
import { computed, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { getPaletteColorByNumber, mixColor } from '@sa/color';
import { $t } from '@/locales';
import { useAppStore } from '@/store/modules/app';
import { useAuthStore } from '@/store/modules/auth';
import { useThemeStore } from '@/store/modules/theme';
import { useBrandingStore } from '@/store/modules/branding';
import { readableBrandText } from '@/store/modules/branding/contrast';
import TenantLogo from '@/components/custom/tenant-logo.vue';
import PwdLogin from './modules/pwd-login.vue';
import Totp from './modules/totp.vue';
import MfaEnroll from './modules/mfa-enroll.vue';

interface Props {
  /** The login module */
  module?: UnionKey.LoginModule;
}

defineProps<Props>();

const appStore = useAppStore();
const authStore = useAuthStore();
const themeStore = useThemeStore();
const branding = useBrandingStore();
const route = useRoute();
const router = useRouter();

const loginModule = computed<UnionKey.LoginModule>(() => {
  if (authStore.requiresEnrollment) return 'mfa-enroll';
  return authStore.loginChallenge ? 'totp' : 'pwd-login';
});
const title = computed(() => {
  if (loginModule.value === 'mfa-enroll') return $t('page.login.mfa.enrollmentTitle');
  return $t(loginModule.value === 'totp' ? 'page.login.mfa.challengeTitle' : 'page.login.pwdLogin.title');
});

watch([loginModule, () => route.params.module], ([current, module]) => {
  if (route.name !== 'login' || (authStore.isLogin && !authStore.requiresEnrollment)) return;
  if ((module || 'pwd-login') === current) return;
  void router.replace({ name: 'login', params: { module: current }, query: route.query, hash: route.hash });
}, { immediate: true });

const bgThemeColor = computed(() =>
  themeStore.darkMode ? getPaletteColorByNumber(themeStore.displayPrimaryColor, 600) : themeStore.displayPrimaryColor
);

const bgColor = computed(() => {
  const COLOR_WHITE = '#ffffff';

  const ratio = themeStore.darkMode ? 0.5 : 0.2;

  return mixColor(COLOR_WHITE, themeStore.displayPrimaryColor, ratio);
});

const headingColor = computed(() => branding.primaryColor
  ? readableBrandText(branding.primaryColor, themeStore.darkMode ? '#18181c' : '#ffffff')
  : undefined);
</script>

<template>
  <div class="relative size-full flex-center overflow-hidden" :style="{ backgroundColor: bgColor }">
    <WaveBg :theme-color="bgThemeColor" />
    <NCard :bordered="false" class="relative z-4 w-auto max-h-[calc(100dvh-2rem)] overflow-y-auto rd-12px">
      <div class="w-400px lt-sm:w-300px">
        <header class="flex-y-center justify-between">
          <TenantLogo class="size-64px lt-sm:size-48px" />
          <h1 class="text-28px text-primary font-500 lt-sm:text-22px" :style="{ color: headingColor }">{{ branding.name }}</h1>
          <div class="i-flex-col">
            <ThemeSchemaSwitch
              :theme-schema="themeStore.themeScheme"
              :show-tooltip="false"
              class="text-20px lt-sm:text-18px"
              @switch="themeStore.toggleThemeScheme"
            />
            <LangSwitch
              v-if="themeStore.header.multilingual.visible"
              :lang="appStore.locale"
              :lang-options="appStore.localeOptions"
              :show-tooltip="false"
              @change-lang="appStore.selectLocale"
            />
          </div>
        </header>
        <main class="pt-24px">
          <h2 class="text-18px text-primary font-medium" :style="{ color: headingColor }">{{ title }}</h2>
          <div class="pt-24px">
            <Transition :name="themeStore.page.animateMode" mode="out-in" appear>
              <MfaEnroll v-if="loginModule === 'mfa-enroll'" />
              <Totp v-else-if="loginModule === 'totp'" />
              <PwdLogin v-else />
            </Transition>
          </div>
          <a v-if="loginModule === 'pwd-login' && branding.authIssuer" :href="branding.authIssuer" class="mt-16px inline-block underline"
            :style="{ color: headingColor }">{{ $t('page.branding.sso') }}</a>
        </main>
      </div>
    </NCard>
  </div>
</template>

<style scoped></style>
