const zhCN = {
  empty: '暂无数据',
  noResults: '没有符合筛选条件的结果',
  clearFilters: '清除筛选',
  error: '操作失败',
  requestId: '请求 ID',
  stale: '正在显示上次加载的数据',
  retry: '重试',
  conflict: '数据已被其他人修改',
  currentRevision: '当前版本',
  viewLatest: '查看最新',
  pendingApproval: '已登记，待第二审批',
  approvalId: '审批 ID',
  rateLimited: '请求过于频繁',
  retryIn: (seconds: number) => `${seconds} 秒后可重试`,
  quota: '超出配额',
  usage: '查看用量',
  forbidden: '权限不足',
  notFound: '找不到此资源',
  offline: '当前离线。恢复网络后可继续提交。',
  contractOutdated: '控制台版本过旧'
};

const enUS: typeof zhCN = {
  empty: 'No data yet',
  noResults: 'No results match these filters',
  clearFilters: 'Clear filters',
  error: 'The operation failed',
  requestId: 'Request ID',
  stale: 'Showing previously loaded data',
  retry: 'Retry',
  conflict: 'Someone else changed this data',
  currentRevision: 'Current revision',
  viewLatest: 'View latest',
  pendingApproval: 'Awaiting second approval',
  approvalId: 'Approval ID',
  rateLimited: 'Too many requests',
  retryIn: (seconds: number) => `Retry in ${seconds} ${seconds === 1 ? 'second' : 'seconds'}`,
  quota: 'Quota exceeded',
  usage: 'View usage',
  forbidden: 'Permission required',
  notFound: 'Resource not found',
  offline: 'You’re offline. Reconnect to submit changes.',
  contractOutdated: 'The console version is out of date'
};

const jaJP: typeof zhCN = {
  empty: 'データがありません',
  noResults: '条件に一致する結果がありません',
  clearFilters: 'フィルターをクリア',
  error: '操作に失敗しました',
  requestId: 'リクエスト ID',
  stale: '前回読み込んだデータを表示しています',
  retry: '再試行',
  conflict: '他のユーザーがデータを変更しました',
  currentRevision: '現在のリビジョン',
  viewLatest: '最新版を表示',
  pendingApproval: '申請済み、別の担当者の承認待ち',
  approvalId: '承認 ID',
  rateLimited: 'リクエストが多すぎます',
  retryIn: (seconds: number) => `${seconds} 秒後に再試行できます`,
  quota: '使用上限を超えました',
  usage: '使用状況を表示',
  forbidden: '権限が必要です',
  notFound: 'リソースが見つかりません',
  offline: 'オフラインです。再接続すると変更を送信できます。',
  contractOutdated: 'コンソールのバージョンが古くなっています'
};

/** Returns the copy for the console's shared state components. */
export function consoleStateMessages(locale = 'zh-CN') {
  const language = locale.toLowerCase().split('-')[0];
  if (language === 'ja') return jaJP;
  if (language === 'zh') return zhCN;
  return enUS;
}
