/** Preserves the API prefix exactly once when Vite appends the request to the target URL. */
export function rewriteConsoleProxyPath(path: string, prefix: string, target: string): string {
  const forwarded = path.slice(prefix.length);
  const surfacePath = target?.match(/\/api\/v1\/(dev|tenant|admin)(?=\/*$)/)?.[0];
  return surfacePath && forwarded.startsWith(`${surfacePath}/`) ? forwarded.slice(surfacePath.length) : forwarded;
}
