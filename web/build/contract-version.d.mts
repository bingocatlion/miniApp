import type { Plugin, ProxyOptions } from 'vite';

export function contractVersionPlugin(releaseBuild: boolean): Plugin;
export function contractVersionProxy(baseUrl: string): Record<string, ProxyOptions>;
