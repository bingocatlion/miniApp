const MAX_CODE_POINTS = 64;

/** Uses directory code-point limits and accepts the displayed form of a generated username. */
export function contactSearchQuery(input: string): string | null {
  const query = input.trim();
  if (query.length > 2 * MAX_CODE_POINTS) return null;
  const username = /^@([a-z0-9]{16})$/i.exec(query)?.[1];
  if (username && /[a-z]/i.test(username) && /[0-9]/.test(username)) return username;
  const length = Array.from(query).length;
  return length >= 3 && length <= MAX_CODE_POINTS ? query : null;
}
