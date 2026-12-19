import { createConsoleMessages } from '@mp/web-locales';

const messages = createConsoleMessages(
  'tenant', import.meta.env.VITE_APP_TITLE
);

export default messages;
