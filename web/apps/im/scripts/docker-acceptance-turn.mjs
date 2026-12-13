import { readFile } from 'node:fs/promises';
import path from 'node:path';

const filename = 'turn.json';

/** Restricts Docker fixture credentials to the host-owned loopback relay. */
export function parseDockerAcceptanceTurn(raw) {
  const value = JSON.parse(raw);
  const { turnUrls, turnUsername, turnCredential } = value ?? {};
  const port = Array.isArray(turnUrls) && turnUrls.length === 1 && typeof turnUrls[0] === 'string'
    ? /^turn:127\.0\.0\.1:([1-9]\d{0,4})$/.exec(turnUrls[0])?.[1] : undefined;
  if (!port || Number(port) > 65535 || typeof turnUsername !== 'string' || typeof turnCredential !== 'string'
    || !/^[A-Za-z0-9_-]{1,128}$/.test(turnUsername) || !/^[A-Za-z0-9_-]{1,128}$/.test(turnCredential)) {
    throw new Error('Invalid loopback TURN fixture');
  }
  return { turnUrls, turnUsername, turnCredential };
}

/** Reads fixture configuration from the project-owned file shared with the runtime container. */
export async function readDockerAcceptanceTurn(directory) {
  const saved = await readFile(path.join(directory, filename), 'utf8').catch((error) => {
    if (error.code === 'ENOENT') return undefined;
    throw error;
  });
  return saved === undefined ? undefined : parseDockerAcceptanceTurn(saved);
}
