<script setup lang="ts">
import { computed, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { getPaletteColorByNumber, mixColor } from '@sa/color';
import { $t } from '@/locales';
import { useAppStore } from '@/store/modules/app';
import { useAuthStore } from '@/store/modules/auth';
import { useThemeStore } from '@/store/modules/theme';
import PwdLogin from './modules/pwd-login.vue';
import Totp from './modules/totp.vue';
import MfaEnroll from './modules/mfa-enroll.vue';
import Register from './modules/register.vue';
import VerifyEmail from './modules/verify-email.vue';

interface Props {
  /** The login module */
  module?: UnionKey.LoginModule;
}

defineProps<Props>();

const appStore = useAppStore();
const authStore = useAuthStore();
const themeStore = useThemeStore();
const route = useRoute();
const router = useRouter();

const loginModule = computed<UnionKey.LoginModule>(() => {
  if (authStore.requiresEnrollment) return 'mfa-enroll';
  if (authStore.loginChallenge) return 'totp';
  const module = route.params.module;
  return module === 'register' || module === 'verify-email' ? module : 'pwd-login';
});
const title = computed(() => {
  if (loginModule.value === 'mfa-enroll') return $t('page.login.mfa.enrollmentTitle');
  if (loginModule.value === 'register') return $t('page.login.register.title');
  if (loginModule.value === 'verify-email') return $t('route.verify-email');
  return $t(loginModule.value === 'totp' ? 'page.login.mfa.challengeTitle' : 'page.login.pwdLogin.title');
});

watch([loginModule, () => route.params.module], ([current, module]) => {
  if (route.name !== 'login' || (authStore.isLogin && !authStore.requiresEnrollment)) return;
  if ((module || 'pwd-login') === current) return;
  void router.replace({ name: 'login', params: { module: current }, query: route.query, hash: route.hash });
}, { immediate: true });

const bgThemeColor = computed(() =>
  themeStore.darkMode ? getPaletteColorByNumber(themeStore.themeColor, 600) : themeStore.themeColor
);

const bgColor = computed(() => {
  const COLOR_WHITE = '#ffffff';

  const ratio = themeStore.darkMode ? 0.5 : 0.2;

  return mixColor(COLOR_WHITE, themeStore.themeColor, ratio);
});
</script>

<template>
  <div class="relative size-full flex-center overflow-hidden" :style="{ backgroundColor: bgColor }">
    <WaveBg :theme-color="bgThemeColor" />
    <NCard :bordered="false" class="relative z-4 w-auto max-h-[calc(100dvh-2rem)] overflow-y-auto rd-12px">
      <div class="w-400px lt-sm:w-300px">
        <header class="flex-y-center justify-between">
          <SystemLogo class="size-64px lt-sm:size-48px" />
          <h1 class="text-28px text-primary font-500 lt-sm:text-22px">{{ $t('system.title') }}</h1>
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
          <h2 class="text-18px font-medium">{{ title }}</h2>
          <div class="pt-24px">
            <Transition :name="themeStore.page.animateMode" mode="out-in" appear>
              <MfaEnroll v-if="loginModule === 'mfa-enroll'" />
              <Totp v-else-if="loginModule === 'totp'" />
              <Register v-else-if="loginModule === 'register'" />
              <VerifyEmail v-else-if="loginModule === 'verify-email'" />
              <PwdLogin v-else />
            </Transition>
          </div>
        </main>
      </div>
    </NCard>
  </div>
</template>

<style scoped></style>
