import { existsSync, mkdirSync, symlinkSync } from 'node:fs';
import { dirname, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const vue = fileURLToPath(new URL('../node_modules/vue', import.meta.url));
const linkedPeer = fileURLToPath(new URL('../../sdk/console-sdk/node_modules/vue', import.meta.url));

// The linked SDK lives outside the web workspace, so pnpm does not install its optional peer here.
if (!existsSync(linkedPeer)) {
  if (!existsSync(vue)) throw new Error('Install the web workspace dependencies before building the console SDK.');
  const directory = dirname(linkedPeer);
  mkdirSync(directory, { recursive: true });
  try {
    symlinkSync(relative(directory, vue), linkedPeer, 'junction');
  } catch (error) {
    if (error.code !== 'EEXIST' || !existsSync(linkedPeer)) throw error;
  }
}
