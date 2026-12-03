import type { ERROR_MESSAGE_KEYS, PERMISSION_MESSAGE_IDS } from './generated-keys';
import type { StateLabelKey } from './labels';

export { consoleStateMessages } from './console-state';
export { browserLanguages, isWebLocale, languageOptions, resolveWebLocale } from './languages';
export type { WebLocale } from './languages';
export { createConsoleMessages } from './shell';
export { errorMessage } from './errors';

export type ContractLocaleKey = (typeof ERROR_MESSAGE_KEYS)[number]
  | `perm.${(typeof PERMISSION_MESSAGE_IDS)[number]}`
  | StateLabelKey;
