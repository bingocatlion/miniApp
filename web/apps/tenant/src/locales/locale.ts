import { createConsoleMessages } from '@mp/web-locales';

const messages: Record<App.I18n.LangType, App.I18n.Schema> = createConsoleMessages(
  'tenant', import.meta.env.VITE_APP_TITLE
);

export default messages;
