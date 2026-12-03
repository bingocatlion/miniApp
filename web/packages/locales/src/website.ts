import type { WebLocale } from './languages';
export { browserLanguages, isWebLocale, languageOptions, resolveWebLocale } from './languages';

const zhCN = {
  route: { pricing: '套餐与定价', apply: '申请开通', announcements: '公告', account_authorizations: '我的授权', '404': '页面不存在' },
  page: { language: '语言', navigation: '站点导航', back: '返回首页', docs: '文档' },
  announcements: { loading: '正在加载公告', error: '暂时无法加载公告', empty: '暂无公告', pages: '公告分页', previous: '上一页', next: '下一页' }
};

const enUS: typeof zhCN = {
  route: { pricing: 'Plans and pricing', apply: 'Apply for access', announcements: 'Announcements', account_authorizations: 'My authorizations', '404': 'Page not found' },
  page: { language: 'Language', navigation: 'Site navigation', back: 'Back to home', docs: 'Documentation' },
  announcements: { loading: 'Loading announcements', error: 'Announcements are temporarily unavailable', empty: 'No announcements yet', pages: 'Announcement pages', previous: 'Previous', next: 'Next' }
};

const jaJP: typeof zhCN = {
  route: { pricing: 'プランと料金', apply: '利用を申請', announcements: 'お知らせ', account_authorizations: '自分の認可', '404': 'ページが見つかりません' },
  page: { language: '言語', navigation: 'サイトナビゲーション', back: 'ホームに戻る', docs: 'ドキュメント' },
  announcements: { loading: 'お知らせを読み込んでいます', error: 'お知らせを読み込めません', empty: 'お知らせはありません', pages: 'お知らせのページ', previous: '前へ', next: '次へ' }
};

const messages = { 'zh-CN': zhCN, 'en-US': enUS, 'ja-JP': jaJP };
export type WebsitePageKey = keyof typeof zhCN.route;

/** Returns the public site's route names and page labels without the console runtime. */
export function websiteMessages(locale: WebLocale) {
  return messages[locale];
}
