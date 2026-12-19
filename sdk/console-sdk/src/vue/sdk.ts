import { inject } from 'vue';
import type { App, InjectionKey } from 'vue';
import type { Surface } from '../fallback/descriptor.js';
import type { ConsoleSdk } from '../instance.js';
import { createVueClient } from './request.js';
import type { MpApi } from './request.js';

export type ConsoleSdkSource<S extends Surface> = () => Promise<MpApi<S>>;

const consoleSdkKey: InjectionKey<ConsoleSdkSource<Surface>> = Symbol('consoleSdk');

/** Registers the existing lazy session SDK with this Vue application. */
export function provideConsoleSdk<S extends Surface>(app: App, source: () => Promise<MpApi<S> | ConsoleSdk<S>>) {
  app.provide(consoleSdkKey, async () => {
    const client = await source();
    return ('flat' in client ? client : createVueClient(client)) as unknown as MpApi<Surface>;
  });
}

/** Returns the provided SDK loader with the API types of the requested surface. */
export function useSdk<S extends Surface>(surface: S): ConsoleSdkSource<S> {
  const source = inject(consoleSdkKey);
  if (!source) throw new Error('No console SDK was provided by the app.');
  return async () => {
    const client = await source();
    if (client.sdk.surface !== surface) throw new Error(`The console SDK is configured for ${client.sdk.surface}, not ${surface}.`);
    return client as unknown as MpApi<S>;
  };
}
