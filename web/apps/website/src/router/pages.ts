/** Each public section appears in both the static router and the home navigation. */
export const publicPages = [
  { path: 'pricing', name: 'pricing', title: '套餐与定价' },
  { path: 'apply', name: 'apply', title: '申请开通' },
  { path: 'announcements', name: 'announcements', title: '公告' },
  { path: 'account/authorizations', name: 'account_authorizations', title: '我的授权' }
] as const;
