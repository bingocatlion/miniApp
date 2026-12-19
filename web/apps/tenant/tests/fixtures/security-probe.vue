<script setup lang="ts">
import { ref } from 'vue';
import { PERM } from '@mp/web-shared';
import { ConsoleErrorState } from '@mp/web-shared/async-state';
import { GatedButton, useMutation, useSdk } from '@mp/console-sdk-adapter/vue';
import type { MpFlatError } from '@mp/console-sdk-adapter';
import { getLocale, translateError } from '@/locales';

const sdk = useSdk('tenant');
const revocation = useMutation(
  (api, _input, opts) => api.users.authorizations.revoke(
    'mp_usr_0000000000000000000000000A', '00000000-0000-0000-8000-00000000000b', {}, opts
  ),
  { sdk, permission: PERM.tenant.users.authorizations.revoke }
);
const result = ref('');
const credentialError = ref<MpFlatError | null>(null);

/** Exercises credential errors through the authenticated test page's SDK instance. */
async function rejectCredential(action: 'sign-in' | 'change-password') {
  const { api, flat } = await sdk();
  const failed = action === 'sign-in'
    ? await flat(() => api.auth.login({ username: 'console-demo-tenant-auditor', password: 'invalid-fixture-password' }))
    : await flat(() => api.auth.password.change({ old: 'invalid-fixture-password', new: 'fixture-unused-replacement' }));
  credentialError.value = failed.error ?? null;
}

/** Starts the requested batch through the SDK instance owned by the tenant console. */
async function readProfiles(count: number) {
  const { api, flat, sdk: client } = await sdk();
  const profiles = await Promise.all(Array.from({ length: count }, (_, probe) =>
    flat(() => api.auth.userInfo(undefined, { query: { probe } }))));
  result.value = `${client.readiness().engine}:${profiles.filter(profile => profile.data?.user_ref).length}/${count}`;
}
</script>

<template>
  <section data-testid="security-probe">
    <GatedButton :code="PERM.tenant.users.authorizations.revoke" @click="revocation.run(undefined)">
      Revoke fixture authorization
    </GatedButton>
    <ConsoleErrorState v-if="revocation.error.value" :error="revocation.error.value" :locale="getLocale()" :translate-error="translateError" />
    <button type="button" @click="rejectCredential('sign-in')">Check rejected sign-in</button>
    <button type="button" @click="rejectCredential('change-password')">Check rejected password change</button>
    <ConsoleErrorState v-if="credentialError" :error="credentialError" :locale="getLocale()" :translate-error="translateError" />
    <button type="button" @click="readProfiles(2)">Read profile pair</button>
    <button type="button" @click="readProfiles(20)">Read profile batch</button>
    <output data-testid="profile-results">{{ result }}</output>
  </section>
</template>
