import { languageIndex } from './languages';
import type { WebLocale } from './languages';

type Translation = readonly [zh: string, en: string, ja: string];

const labels = {
  version_state: {
    uploaded: ['已上传', 'Uploaded', 'アップロード済み'],
    validating: ['校验中', 'Validating', '検証中'],
    invalid: ['校验失败', 'Invalid', '検証失敗'],
    dev: ['开发中', 'In development', '開発中'],
    tenant_review: ['租户审核中', 'Tenant review', 'テナント審査中'],
    platform_review: ['平台审核中', 'Platform review', 'プラットフォーム審査中'],
    approved: ['已通过', 'Approved', '承認済み'],
    rejected: ['已驳回', 'Rejected', '却下'],
    gray: ['灰度发布中', 'Gradual rollout', '段階公開中'],
    online: ['已上线', 'Live', '公開中'],
    superseded: ['已替换', 'Superseded', '差し替え済み'],
    rolled_back: ['已回滚', 'Rolled back', 'ロールバック済み'],
    offline: ['已下架', 'Offline', '公開停止']
  },
  approval_state: {
    pending: ['待审批', 'Pending', '承認待ち'],
    approved: ['已批准', 'Approved', '承認済み'],
    executed: ['已执行', 'Executed', '実行済み'],
    rejected: ['已驳回', 'Rejected', '却下'],
    expired: ['已过期', 'Expired', '期限切れ']
  }
} satisfies Record<string, Record<string, Translation>>;

export type StateLabelKey = {
  [Group in keyof typeof labels]: `labels.${Group}.${keyof (typeof labels)[Group] & string}`;
}[keyof typeof labels];

/** Returns localized labels for the console's version and approval states. */
export function stateLabels(locale: WebLocale) {
  const index = languageIndex[locale];
  return Object.fromEntries(Object.entries(labels).map(([group, entries]) => [
    group,
    Object.fromEntries(Object.entries(entries).map(([key, translations]) => [key, translations[index]]))
  ]));
}
