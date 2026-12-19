import { createConsoleMessages } from '@mp/web-locales';

const base = createConsoleMessages(
  'operations', import.meta.env.VITE_APP_TITLE
);

const messages: Record<App.I18n.LangType, App.I18n.Schema> = {
  'zh-CN': {
    ...base['zh-CN'],
    opsTenant: { label: '切换租户', all: '全部租户', directoryUnavailable: '暂时无法加载租户列表', switchFailed: '无法切换租户', retry: '重试' }
  },
  'en-US': {
    ...base['en-US'],
    opsTenant: { label: 'Switch tenant', all: 'All tenants', directoryUnavailable: 'The tenant directory is unavailable', switchFailed: 'Could not switch tenant', retry: 'Retry' }
  },
  'ja-JP': {
    ...base['ja-JP'],
    opsTenant: { label: 'テナントを切り替える', all: 'すべてのテナント', directoryUnavailable: 'テナント一覧を取得できません', switchFailed: 'テナントを切り替えられませんでした', retry: '再試行' }
  }
};

export default messages;
