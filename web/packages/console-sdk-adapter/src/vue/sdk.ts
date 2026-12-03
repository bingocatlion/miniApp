import { inject } from 'vue';
import type { App, InjectionKey } from 'vue';
import type { Surface } from '@mp/console-sdk';
import type { MpApi } from '../request';

export type ConsoleSdkSource<S extends Surface> = () => Promise<MpApi<S>>;

const consoleSdkKey: InjectionKey<ConsoleSdkSource<Surface>> = Symbol('consoleSdk');

/** Registers the existing lazy session SDK with this Vue application. */
export function provideConsoleSdk<S extends Surface>(app: App, source: ConsoleSdkSource<S>) {
  app.provide(consoleSdkKey, source);
}

/** Returns the provided SDK loader with the API types of the requested surface. */
export function useSdk<S extends Surface>(surface: S): ConsoleSdkSource<S> {
  const source = inject(consoleSdkKey);
  if (!source) throw new Error('No console SDK was provided by the app.');
  return async () => {
    const client = await source();
    if (client.sdk.surface !== surface) throw new Error(`The console SDK is configured for ${client.sdk.surface}, not ${surface}.`);
    return client as MpApi<S>;
  };
}
