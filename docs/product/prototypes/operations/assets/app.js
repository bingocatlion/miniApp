/*
 * Owl 平台运营后台 · 原型交互脚本（无依赖，file:// 可用）
 * ------------------------------------------------------------
 * 职责（单文件，按区块组织）：
 *   1. 常量：角色、路由树（consoles.md §6.3）、示例租户、i18n 菜单词条（§9）
 *   2. 布局：注入侧栏 / 顶栏 / 原型控制条（角色视角、状态切换、下一次响应）
 *   3. 门控：hasAuth(code) 按 permissions.json 隐藏或禁用按钮（§5.2）、读方法门控（§6）、路由 meta.roles → 403
 *   4. 状态：§11 loading / empty / no-results / error / 403 / conflict / rate-limited / quota / offline
 *   5. 交互：页签、弹窗、抽屉、toast、倒计时、租户切换器（X-Tenant-Id）、站内信
 *   6. 写操作流程 Owl.act：填写/确认 → MFA step-up（1104）→ 结果（成功 / 3902 待第二审批 / 错误码）
 * 所有持久化只用 localStorage 且 try/catch 包裹；读写失败时页面仍可用。
 */
(function () {
  'use strict';

  /* ======================= 1. 常量 ======================= */

  var A = 'PlatformAdmin', R = 'PlatformReviewer', F = 'PlatformFinance', S = 'PlatformSecurity', AU = 'PlatformAuditor', O = 'PlatformOps';

  /** 平台角色（authn-authz §4）与原型里代表该角色的示例账号 */
  var ROLES = {
    PlatformAdmin:    { label: '平台管理员', short: 'admin',    user: 'lin.xiao',  name: '林骁' },
    PlatformReviewer: { label: '平台复核员', short: 'reviewer', user: 'zhou.lan',  name: '周岚' },
    PlatformFinance:  { label: '财务',       short: 'finance',  user: 'qian.yu',   name: '钱语' },
    PlatformSecurity: { label: '风控安全',   short: 'security', user: 'han.feng',  name: '韩锋' },
    PlatformAuditor:  { label: '审计',       short: 'auditor',  user: 'song.wen',  name: '宋雯' },
    PlatformOps:      { label: '平台运维',   short: 'ops',      user: 'gao.yun',   name: '高云' }
  };

  /**
   * 路由树：逐行对应 consoles.md §6.3。roles = meta.roles（空 = 该面所有角色）。
   * approvals 的 meta.roles 在文档中写作“对应角色”，原型取 admin.approvals.list 的角色（见 README 冲突）。
   */
  var ROUTES = [
    { key: 'home', file: 'home.html', g: 'overview', icon: 'home', roles: [], t: ['首页看板', 'Dashboard', 'ダッシュボード'] },
    { key: 'tenants', file: 'tenants.html', g: 'tenant', icon: 'building', roles: [A, F, AU, S], t: ['租户', 'Tenants', 'テナント'] },
    { key: 'tenants_detail', file: 'tenants_detail.html', hide: true, parent: 'tenants', roles: [A, F, AU, S], t: ['租户详情', 'Tenant detail', 'テナント詳細'] },
    { key: 'tenant-applications', file: 'tenant-applications.html', g: 'tenant', icon: 'inbox', roles: [A], t: ['租户申请', 'Applications', 'テナント申請'] },
    { key: 'plans', file: 'plans.html', g: 'tenant', icon: 'layers', roles: [A, F], t: ['套餐模板', 'Plans', 'プラン'] },
    { key: 'domains', file: 'domains.html', g: 'tenant', icon: 'globe', roles: [O], t: ['域名与证书', 'Domains', 'ドメイン'] },
    { key: 'reviews', file: 'reviews.html', g: 'gov', icon: 'check', roles: [R, A], t: ['平台复核', 'Reviews', 'プラットフォーム審査'] },
    { key: 'reviews_detail', file: 'reviews_detail.html', hide: true, parent: 'reviews', roles: [R, A], t: ['复核工作台', 'Review workbench', '審査ワークベンチ'] },
    { key: 'apps', file: 'apps.html', g: 'gov', icon: 'grid', roles: [A, S, R, AU], t: ['跨租户小程序', 'Mini apps', 'ミニアプリ'] },
    { key: 'developer-orgs', file: 'developer-orgs.html', g: 'gov', icon: 'users', roles: [A, S], t: ['开发者组织', 'Developer orgs', '開発者組織'] },
    { key: 'approvals', file: 'approvals.html', g: 'gov', icon: 'shield', roles: [A, S, AU], t: ['双人审批', 'Approvals', '二者承認'] },
    { key: 'users', file: 'users.html', g: 'access', icon: 'user', roles: [A], t: ['控制台账号', 'Operators', 'オペレーター'] },
    { key: 'access_roles', file: 'access_roles.html', g: 'access', icon: 'key', roles: [A], t: ['角色', 'Roles', 'ロール'] },
    { key: 'access_policies', file: 'access_policies.html', g: 'access', icon: 'doc', roles: [A], t: ['Casbin 策略', 'Policies', 'ポリシー'] },
    { key: 'access_menus', file: 'access_menus.html', g: 'access', icon: 'menu', roles: [A], t: ['菜单与同步', 'Menus', 'メニュー'] },
    { key: 'oauth_scopes', file: 'oauth_scopes.html', g: 'oauth', icon: 'tag', roles: [A], t: ['scope 目录', 'Scopes', 'スコープ'] },
    { key: 'oauth_keys', file: 'oauth_keys.html', g: 'oauth', icon: 'lock', roles: [O], t: ['签名密钥', 'Signing keys', '署名鍵'] },
    { key: 'search-ops', file: 'search-ops.html', g: 'ops', icon: 'search', roles: [O], t: ['搜索运维', 'Search ops', '検索運用'] },
    { key: 'analytics-ops', file: 'analytics-ops.html', g: 'ops', icon: 'db', roles: [O], t: ['分析运维', 'Analytics ops', '分析運用'] },
    { key: 'system', file: 'system.html', g: 'ops', icon: 'pulse', roles: [O], t: ['系统', 'System', 'システム'] },
    { key: 'analytics', file: 'analytics.html', g: 'data', icon: 'chart', roles: [A, AU, F], t: ['全局看板', 'Analytics', '分析'] },
    { key: 'audit', file: 'audit.html', g: 'data', icon: 'list', roles: [AU, A, S], t: ['全平台审计', 'Audit', '監査'] },
    { key: 'i18n', file: 'i18n.html', g: 'config', icon: 'lang', roles: [A], t: ['后端词条', 'Messages', 'メッセージ'] },
    { key: 'notify-templates', file: 'notify-templates.html', g: 'config', icon: 'mail', roles: [A], t: ['通知模板', 'Notify templates', '通知テンプレート'] }
  ];
  var GROUPS = {
    overview: ['概览', 'Overview', '概要'],
    tenant: ['租户与套餐', 'Tenants & plans', 'テナントとプラン'],
    gov: ['审核与治理', 'Review & governance', '審査とガバナンス'],
    access: ['访问控制', 'Access control', 'アクセス制御'],
    oauth: ['授权中心', 'Auth center', '認可センター'],
    ops: ['运维', 'Operations', '運用'],
    data: ['数据与审计', 'Data & audit', 'データと監査'],
    config: ['平台配置', 'Platform config', 'プラットフォーム設定']
  };
  var LOCALES = ['zh-CN', 'en-US', 'ja-JP'];
  var HEADER_I18N = {
    tenant: ['租户', 'Tenant', 'テナント'], all: ['全部租户（不带 X-Tenant-Id）', 'All tenants (no X-Tenant-Id)', '全テナント（X-Tenant-Id なし）'],
    inbox: ['站内信', 'Inbox', '受信箱'], logout: ['退出登录', 'Sign out', 'ログアウト'], approvals: ['待第二审批', 'Pending approvals', '承認待ち']
  };

  /** 示例租户（全部页面共用，保证跨页一致） */
  var TENANTS = [
    { ref: 'mp_tnt_01HZY8XK', name: '星河零售', plan: '标准版', state: 'active' },
    { ref: 'mp_tnt_01HZYA2M', name: '青禾医疗', plan: '企业版', state: 'active' },
    { ref: 'mp_tnt_01HZYC7Q', name: '蓝鲸出行', plan: '基础版', state: 'suspended' },
    { ref: 'mp_tnt_01HZYE4T', name: '北辰教育', plan: '标准版', state: 'pending' },
    { ref: 'mp_tnt_01HZYG9W', name: '云杉文旅', plan: '企业版', state: 'active' }
  ];

  /** 站内信示例（admin.inbox.list；title_key = notify.{kind}） */
  var INBOX = [
    { id: 9101, kind: 'approval.requested', title: '韩锋 申请封禁租户「蓝鲸出行」，等待第二审批', link: 'approvals.html', at: '10 分钟前' },
    { id: 9100, kind: 'review.submitted', title: '3 个版本进入平台复核队列（汇总）', link: 'reviews.html', at: '25 分钟前' },
    { id: 9099, kind: 'review.overdue', title: '「青禾挂号」v2.4.0 平台复核已超过 due_at', link: 'reviews_detail.html?id=rv_01J9Q3', at: '1 小时前' },
    { id: 9098, kind: 'tenant.application.submitted', title: '新租户申请：海川物流（意向 标准版）', link: 'tenant-applications.html', at: '2 小时前' },
    { id: 9097, kind: 'domain.issue_cert', title: 'console.qinghe-med.com 已通过 DNS 验证，待激活证书', link: 'domains.html', at: '昨天' },
    { id: 9096, kind: 'audit_export.done', title: '审计导出任务 job_7f3a 已完成，下载链接 24h 内有效', link: 'audit.html', at: '昨天' }
  ];

  /* ======================= 工具 ======================= */

  var store = {
    get: function (k, d) { try { var v = window.localStorage.getItem('owl.ops.' + k); return v === null ? d : JSON.parse(v); } catch (e) { return d; } },
    set: function (k, v) { try { window.localStorage.setItem('owl.ops.' + k, JSON.stringify(v)); } catch (e) { /* 存储不可用时忽略 */ } }
  };
  function $(sel, root) { return (root || document).querySelector(sel); }
  function $all(sel, root) { return Array.prototype.slice.call((root || document).querySelectorAll(sel)); }
  function esc(s) { return String(s == null ? '' : s).replace(/[&<>"']/g, function (c) { return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]; }); }
  function h(html) { var t = document.createElement('template'); t.innerHTML = html.trim(); return t.content.firstElementChild; }
  function uuid7ish(prefix) { var s = ''; for (var i = 0; i < 6; i++) s += '0123456789ABCDEFGHJKMNPQRSTVWXYZ'[Math.floor(Math.random() * 32)]; return prefix + '01J' + s; }
  function reqId() { return '0192f' + Math.random().toString(16).slice(2, 10) + '-7' + Math.random().toString(16).slice(2, 5) + '-8a1c-' + Math.random().toString(16).slice(2, 14); }
  function qs(name) { var m = new RegExp('[?&]' + name + '=([^&]*)').exec(location.search); return m ? decodeURIComponent(m[1]) : null; }

  var PERMS = window.OWL_PERMS || {};

  /* ======================= 状态 ======================= */

  var state = {
    role: qs('role') ? (Object.keys(ROLES).filter(function (r) { return ROLES[r].short === qs('role') || r === qs('role'); })[0] || A) : store.get('role', A),
    locale: store.get('locale', 'zh-CN'),
    tenant: store.get('tenant', ''),
    view: store.get('view', 'normal'),          // §11 状态切换
    next: 'ok',                                   // 下一次写操作的模拟响应
    annotate: store.get('annotate', true),        // 显示门控标注
    stepUpUntil: store.get('stepUpUntil', 0),
    pending: store.get('pending', []),            // useApprovalStore.pending[]
    inboxRead: store.get('inboxRead', [])
  };
  if (!ROLES[state.role]) state.role = A;
  store.set('role', state.role);

  function li() { return Math.max(0, LOCALES.indexOf(state.locale)); }
  function me() { return ROLES[state.role]; }

  /** hasAuth：buttons[] = permissions.json 中当前角色可调用的方法 ID */
  function hasAuth(code) {
    var p = PERMS[code];
    if (!p) return /^auth\./.test(code) || /\.inbox\./.test(code);
    return p.roles.indexOf(state.role) >= 0;
  }
  /** gateReason：“需要 X（当前 Y）” */
  function gateReason(code) {
    var p = PERMS[code];
    var need = p ? p.roles.join(' / ') : '（未在 permissions.json 中定义）';
    return '需要 ' + need + '（当前 ' + state.role + '）· 按钮码 ' + code;
  }

  /* ======================= 2. 布局 ======================= */

  var ICONS = {
    home: '<path d="M3 11l9-7 9 7v9a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z"/>',
    building: '<path d="M4 21V5l8-3 8 3v16M9 21v-4h6v4M8 8h2M14 8h2M8 12h2M14 12h2"/>',
    inbox: '<path d="M3 13l3-8h12l3 8v6H3zM3 13h5l1 3h6l1-3h5"/>',
    layers: '<path d="M12 3l9 5-9 5-9-5zM3 13l9 5 9-5"/>',
    globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18"/>',
    check: '<path d="M4 12l5 5L20 6"/>',
    grid: '<path d="M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z"/>',
    users: '<circle cx="9" cy="8" r="3.5"/><path d="M2 20c0-4 3-6 7-6s7 2 7 6M16 4.5a3.5 3.5 0 0 1 0 7M18 14c2.5.6 4 2.4 4 6"/>',
    shield: '<path d="M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6z"/><path d="M9 12l2 2 4-4"/>',
    user: '<circle cx="12" cy="8" r="4"/><path d="M4 21c0-4.5 3.5-7 8-7s8 2.5 8 7"/>',
    key: '<circle cx="8" cy="14" r="4"/><path d="M11 11l9-9M17 5l2 2M15 7l2 2"/>',
    doc: '<path d="M6 3h9l4 4v14H6zM14 3v5h5M9 13h7M9 17h7"/>',
    menu: '<path d="M4 6h16M4 12h16M4 18h10"/>',
    tag: '<path d="M3 12V4h8l10 10-8 8z"/><circle cx="7.5" cy="8" r="1.5"/>',
    lock: '<rect x="5" y="10" width="14" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/>',
    search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4-4"/>',
    db: '<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v14c0 1.7 3.6 3 8 3s8-1.3 8-3V5M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/>',
    pulse: '<path d="M3 12h4l3-7 4 14 3-7h4"/>',
    chart: '<path d="M4 20V10M10 20V4M16 20v-7M22 20H2"/>',
    list: '<path d="M8 6h13M8 12h13M8 18h13M3 6h1M3 12h1M3 18h1"/>',
    lang: '<path d="M4 5h9M8 3v2c0 4-2 8-5 10M6 9c1 3 4 5 7 6M13 21l4-10 4 10M14.5 18h5"/>',
    mail: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M3 7l9 6 9-6"/>',
    bell: '<path d="M6 16V11a6 6 0 0 1 12 0v5l2 2H4zM10 20a2 2 0 0 0 4 0"/>',
    burger: '<path d="M4 6h16M4 12h16M4 18h16"/>',
    approval: '<path d="M9 11l3 3 8-8"/><path d="M20 12v7a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h9"/>'
  };
  function icon(name) { return '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' + (ICONS[name] || '') + '</svg>'; }

  var LOGO = '<svg width="26" height="26" viewBox="0 0 32 32" aria-hidden="true"><rect width="32" height="32" rx="8" fill="#646cff"/><circle cx="11.5" cy="14" r="4.5" fill="#fff"/><circle cx="20.5" cy="14" r="4.5" fill="#fff"/><circle cx="11.5" cy="14" r="2" fill="#1f2335"/><circle cx="20.5" cy="14" r="2" fill="#1f2335"/><path d="M14 21l2 3 2-3z" fill="#ffc53d"/></svg>';

  function currentRoute() {
    var key = document.body.getAttribute('data-route');
    for (var i = 0; i < ROUTES.length; i++) if (ROUTES[i].key === key) return ROUTES[i];
    return null;
  }

  /** 原型控制条（黄色）：角色视角 / 状态切换 / 下一次响应 / 门控标注 */
  function protoBar() {
    var roleOpts = Object.keys(ROLES).map(function (r) { return '<option value="' + r + '"' + (r === state.role ? ' selected' : '') + '>' + ROLES[r].label + '（' + r + '）</option>'; }).join('');
    var views = [['normal', '正常'], ['loading', 'loading 加载中'], ['empty', 'empty 空'], ['no-results', 'no-results 无结果'], ['error-retry', 'error 可重试（1003）'], ['error-fatal', 'error 不可重试（1302）'], ['forbidden', '403（1103）'], ['conflict', 'conflict（3901）'], ['rate-limited', 'rate-limited（1005）'], ['quota', 'quota（1304）'], ['offline', 'offline 离线']];
    var viewOpts = views.map(function (v) { return '<option value="' + v[0] + '"' + (v[0] === state.view ? ' selected' : '') + '>' + v[1] + '</option>'; }).join('');
    var nexts = [['ok', '成功 0'], ['3901', '3901 RevisionConflict'], ['1103', '1103 PermissionDenied（服务端门禁）'], ['1005', '1005 RateLimited'], ['1003', '1003 ServiceUnavailable'], ['1001', '1001 InvalidParams'], ['3103', '3103 VersionStateInvalid']];
    var nextOpts = nexts.map(function (v) { return '<option value="' + v[0] + '">' + v[1] + '</option>'; }).join('');
    return h('<div class="proto-bar" role="region" aria-label="原型控制（非产品功能）">' +
      '<b>原型控制</b><span class="sep">|</span>' +
      '<label>角色视角 <select id="owl-role">' + roleOpts + '</select></label>' +
      '<label>状态切换（§11） <select id="owl-view">' + viewOpts + '</select></label>' +
      '<label>下一次提交返回 <select id="owl-next">' + nextOpts + '</select></label>' +
      '<label><input type="checkbox" id="owl-annotate"' + (state.annotate ? ' checked' : '') + '> 显示门控标注</label>' +
      '<a href="index.html">站点地图</a><a href="README.md">README</a></div>');
  }

  function renderSider(route) {
    var html = '<aside class="sider" aria-label="主菜单"><div class="logo">' + LOGO + '<span>Owl <small>运营后台</small></span></div><nav><ul class="menu">';
    var lastG = null;
    ROUTES.forEach(function (r) {
      if (r.hide) return;
      if (r.roles.length && r.roles.indexOf(state.role) < 0) return;   // 动态菜单：后端按 meta.roles 只下发可见项
      if (r.g !== lastG) { html += '<li class="group">' + esc(GROUPS[r.g][li()]) + '</li>'; lastG = r.g; }
      var active = route && (route.key === r.key || route.parent === r.key);
      var extra = r.key === 'approvals' ? '<span class="badge info" data-approval-badge hidden></span>' : (r.key === 'reviews' ? '<span class="badge">4</span>' : '');
      html += '<li><a href="' + r.file + '"' + (active ? ' class="active" aria-current="page"' : '') + '>' + icon(r.icon) + '<span>' + esc(r.t[li()]) + '</span>' + extra + '</a></li>';
    });
    html += '</ul></nav></aside>';
    return h(html);
  }

  function renderHeader(route) {
    var crumb = 'Owl 运营后台';
    if (route) {
      var parent = route.parent ? ROUTES.filter(function (r) { return r.key === route.parent; })[0] : null;
      crumb += parent ? ' / <a href="' + parent.file + '">' + esc(parent.t[li()]) + '</a>' : '';
      crumb += ' / <b>' + esc(route.t[li()]) + '</b>';
    }
    var tOpts = '<option value="">' + esc(HEADER_I18N.all[li()]) + '</option>' + TENANTS.map(function (t) { return '<option value="' + t.ref + '"' + (t.ref === state.tenant ? ' selected' : '') + '>' + esc(t.name) + ' · ' + t.ref + '</option>'; }).join('');
    var lOpts = LOCALES.map(function (l) { return '<option value="' + l + '"' + (l === state.locale ? ' selected' : '') + '>' + { 'zh-CN': '简体中文', 'en-US': 'English', 'ja-JP': '日本語' }[l] + '</option>'; }).join('');
    var u = me();
    return h('<header class="header">' +
      '<button class="icon-btn hamburger" id="owl-burger" aria-label="展开菜单">' + icon('burger') + '</button>' +
      '<div class="crumb">' + crumb + '</div><div class="spacer"></div>' +
      '<div class="ctl" title="租户切换器：只改请求头 X-Tenant-Id（useOpsTenantStore → sdk.setTenant），服务端按 can_access_tenant() 校验"><span class="lbl">' + esc(HEADER_I18N.tenant[li()]) + '</span><select id="owl-tenant" aria-label="租户切换器">' + tOpts + '</select><span class="tenant-chip" id="owl-tenant-chip"></span></div>' +
      '<div class="ctl"><select id="owl-locale" aria-label="语言切换">' + lOpts + '</select></div>' +
      '<button class="icon-btn" id="owl-stepup" title="MFA step-up 状态（admin.* 写操作需 5 分钟内重新 TOTP）"><span class="tag plain" id="owl-stepup-tag">step-up</span></button>' +
      '<a class="icon-btn" href="approvals.html" id="owl-approvals" title="' + esc(HEADER_I18N.approvals[li()]) + '（本人发起，useApprovalStore）">' + icon('approval') + '<span class="dot" data-approval-badge hidden></span></a>' +
      '<button class="icon-btn" id="owl-inbox" aria-label="' + esc(HEADER_I18N.inbox[li()]) + '" title="站内信 admin.inbox.list（60 s 轮询 unread=true）">' + icon('bell') + '<span class="dot" id="owl-inbox-dot"></span></button>' +
      '<div class="ctl" title="会话：access 30 分钟 / 空闲 30 分钟 / 绝对 8h / 并发 2"><span class="avatar">' + esc(u.name.slice(0, 1)) + '</span><span class="lbl">' + esc(u.name) + ' · ' + esc(u.label) + '</span>' +
      '<a class="btn text sm" href="login.html" title="auth.logout 吊销 auth_refresh_sessions 后 resetStore()">' + esc(HEADER_I18N.logout[li()]) + '</a></div>' +
      '</header>');
  }

  function buildLayout() {
    var page = document.getElementById('page');
    if (!page) return;
    var route = currentRoute();
    var blank = document.body.getAttribute('data-layout') === 'blank';
    if (route) document.title = route.t[li()] + ' · Owl 运营后台';
    document.documentElement.lang = state.locale;
    var bar = protoBar();
    if (blank) { document.body.insertBefore(bar, document.body.firstChild); return; }
    var layout = h('<div class="layout"></div>');
    var main = h('<div class="main"></div>');
    var content = h('<div class="content"></div>');
    main.appendChild(renderHeader(route));
    main.appendChild(bar);
    main.appendChild(h('<div id="owl-banners"></div>'));
    content.appendChild(page);
    main.appendChild(content);
    layout.appendChild(renderSider(route));
    layout.appendChild(main);
    document.body.insertBefore(layout, document.body.firstChild);
    document.body.appendChild(h('<div class="drawer-mask" id="owl-sider-mask" hidden></div>'));
  }

  /* ======================= 3. 门控 ======================= */

  /** 按钮码门控：危险动作“禁用不隐藏 + title 原因”，其余 v-if 隐藏（consoles §5.2）；读方法缺失则隐藏区块（§6） */
  function applyGates(root) {
    root = root || document;
    $all('[data-perm]', root).forEach(function (el) {
      var code = el.getAttribute('data-perm');
      var ok = hasAuth(code);
      var danger = el.hasAttribute('data-danger') || el.classList.contains('danger');
      el.classList.remove('is-disabled');
      if (el.hasAttribute('data-gated-hidden')) { el.hidden = false; el.removeAttribute('data-gated-hidden'); }
      if (el.hasAttribute('data-gated-disabled')) { el.disabled = false; el.removeAttribute('data-gated-disabled'); if (el.hasAttribute('data-title-orig')) el.title = el.getAttribute('data-title-orig'); }
      if (!ok) {
        if (danger) { el.disabled = true; el.setAttribute('data-gated-disabled', ''); if (!el.hasAttribute('data-title-orig')) el.setAttribute('data-title-orig', el.title || ''); el.title = gateReason(code); }
        else { el.hidden = true; el.setAttribute('data-gated-hidden', ''); }
      } else if (!el.title) { el.title = '按钮码 ' + code; }
    });
    $all('[data-read]', root).forEach(function (el) {
      var codes = el.getAttribute('data-read').split(/\s+/);
      var ok = codes.every(hasAuth);
      el.hidden = !ok;
      var note = el.previousElementSibling && el.previousElementSibling.classList.contains('owl-read-note') ? el.previousElementSibling : null;
      if (!ok && state.annotate) {
        if (!note) { note = h('<div class="gap-note owl-read-note"></div>'); el.parentNode.insertBefore(note, el); }
        note.innerHTML = '<b>读门控：</b>区块「' + esc(el.getAttribute('data-read-label') || el.getAttribute('aria-label') || '') + '」已隐藏 —— 读方法 <code>' + codes.filter(function (c) { return !hasAuth(c); }).join('</code>、<code>') + '</code> 不在 ' + state.role + ' 的 buttons[] 中（consoles §6：隐藏而非禁用，避免 1103）。';
        note.hidden = false;
      } else if (note) { note.hidden = true; }
    });
    // 本人发起 / 本人提交等附加条件
    $all('[data-self]', root).forEach(function (el) {
      var who = el.getAttribute('data-self');
      if (who === me().user) {
        el.disabled = true;
        el.title = el.getAttribute('data-self-reason') || '本人发起，不能操作';
        el.classList.add('is-disabled');
      }
    });
    $all('[data-me-name]', root).forEach(function (el) { el.textContent = me().name; });
    $all('[data-me-user]', root).forEach(function (el) { el.textContent = me().user; });
    $all('[data-me-role]', root).forEach(function (el) { el.textContent = state.role; });
    if (state.view === 'offline') $all('[data-perm]', root).forEach(function (el) { el.disabled = true; el.title = '离线：所有写操作已禁用（§11 offline）'; });
    document.dispatchEvent(new CustomEvent('owl:render', { detail: { role: state.role, user: me().user, tenant: state.tenant } }));
  }

  /** 路由守卫：meta.roles 不满足 → 403（[搬: views/_builtin/403]，附所需角色说明） */
  function applyRouteGuard() {
    var route = currentRoute();
    var page = document.getElementById('page');
    if (!route || !page) return;
    var guard = $('#owl-403');
    var denied = (route.roles.length && route.roles.indexOf(state.role) < 0) || state.view === 'forbidden';
    if (denied) {
      if (!guard) {
        guard = h('<section id="owl-403" class="card"></section>');
        page.parentNode.insertBefore(guard, page);
      }
      var need = route.roles.length ? route.roles.join('、') : '（该面任意登录角色）';
      guard.innerHTML = '<div class="state-box"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><circle cx="12" cy="12" r="9"/><path d="M5.6 5.6l12.8 12.8"/></svg>' +
        '<h4>403 无权访问</h4><p>' + (state.view === 'forbidden' && !(route.roles.length && route.roles.indexOf(state.role) < 0) ? '模拟服务端返回 <code>1103 PermissionDenied</code>（<code>error.permission.denied</code>）。' : '路由 <code>' + route.key + '</code> 的 <code>meta.roles</code> = ' + esc(need) + '；当前角色 <b>' + state.role + '</b>。') + '</p>' +
        '<a class="btn primary" href="home.html">返回首页</a></div>';
      guard.hidden = false; page.hidden = true;
    } else {
      if (guard) guard.hidden = true;
      page.hidden = false;
    }
  }

  /* ======================= 4. §11 状态 ======================= */

  var EMPTY_SVG = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M3 13l3-8h12l3 8v6H3zM3 13h5l1 3h6l1-3h5"/></svg>';

  function applyView() {
    var v = state.view;
    var banners = $('#owl-banners');
    if (banners) {
      banners.innerHTML = '';
      if (v === 'offline') banners.appendChild(h('<div class="banner offline" role="alert">网络已断开（navigator.onLine=false）：所有写操作按钮已禁用，恢复后自动启用。</div>'));
    }
    $all('[data-region]').forEach(function (reg) {
      var old = reg.querySelector(':scope > .owl-state');
      if (old) old.remove();
      $all(':scope > *', reg).forEach(function (c) { if (c.hasAttribute('data-owl-hid')) { c.hidden = false; c.removeAttribute('data-owl-hid'); } });
      reg.removeAttribute('aria-busy');
      reg.classList.remove('stale');
      var hideKids = function () { $all(':scope > *:not(.card-title):not(.owl-state):not(.filters)', reg).forEach(function (c) { if (!c.hidden) { c.hidden = true; c.setAttribute('data-owl-hid', ''); } }); };
      var box = null;
      var label = reg.getAttribute('data-region');
      if (v === 'loading') {
        hideKids(); reg.setAttribute('aria-busy', 'true');
        box = h('<div class="owl-state skeleton" aria-label="加载中（AsyncBoundary，> 300 ms 才显示）"><i style="width:40%"></i><i></i><i></i><i style="width:85%"></i><i></i><i style="width:60%"></i></div>');
      } else if (v === 'empty') {
        hideKids();
        var act = reg.getAttribute('data-empty-action'), perm = reg.getAttribute('data-empty-perm');
        box = h('<div class="owl-state state-box">' + EMPTY_SVG + '<h4>' + esc(reg.getAttribute('data-empty') || '暂无数据') + '</h4><p>总数为 0 且无筛选条件（EmptyState）。</p>' +
          (act ? '<button class="btn primary"' + (perm ? ' data-perm="' + perm + '"' : '') + '>' + esc(act) + '</button>' : '') + '</div>');
      } else if (v === 'no-results') {
        hideKids();
        box = h('<div class="owl-state state-box">' + EMPTY_SVG + '<h4>没有符合条件的结果</h4><p>当前条件：关键字 = <code>海川</code>，状态 = <code>active</code>' + (state.tenant ? '，X-Tenant-Id = <code>' + state.tenant + '</code>' : '') + '</p><button class="btn" onclick="Owl.setView(\'normal\')">清除筛选</button></div>');
      } else if (v === 'error-retry') {
        reg.classList.add('stale');
        box = h('<div class="owl-state alert warning" role="alert"><div class="grow"><span class="t">1003 ServiceUnavailable</span>依赖暂不可用（<code>error.service.unavailable</code>），以下为上次数据（stale）。SDK 已按 R2 退避重试 3 次。<br><span class="small">request_id: <code>' + reqId() + '</code></span></div><button class="btn sm" onclick="Owl.setView(\'normal\')">重试</button></div>');
      } else if (v === 'error-fatal') {
        hideKids();
        box = h('<div class="owl-state alert danger" role="alert"><div class="grow"><span class="t">1302 TenantAccessDenied</span>跨租户访问被拒绝（<code>error.tenant.access_denied</code>）：<code>X-Tenant-Id</code> 仅 system tenant 账号可用。<br><span class="small">request_id: <code>' + reqId() + '</code></span></div></div>');
      } else if (v === 'conflict') {
        if (!reg.hasAttribute('data-form')) return;
        box = h('<div class="owl-state alert warning" role="alert"><div class="grow"><span class="t">3901 RevisionConflict</span>已被他人修改（<code>details.current_revision = 14</code>，你的 <code>expected_revision = 13</code>）。表单已保留你的输入。</div><button class="btn sm" onclick="Owl.toast(\'已刷新最新数据并重新填充 expected_revision=14\',\'success\');Owl.setView(\'normal\')">查看最新</button></div>');
      } else if (v === 'rate-limited') {
        box = h('<div class="owl-state alert warning" role="alert"><div class="grow"><span class="t">1005 RateLimited</span>请求过于频繁，<b data-countdown-sec="30"></b> 后可重试（读取 <code>Retry-After</code>）。期间写操作按钮禁用。</div></div>');
        $all('[data-perm]', reg).forEach(function (b) { b.disabled = true; });
      } else if (v === 'quota') {
        box = h('<div class="owl-state alert warning" role="alert"><div class="grow"><span class="t">1304 TenantQuotaExceeded</span><code>details.quota = {name: "max_miniapps", limit: 20, used: 20}</code>（租户「蓝鲸出行」基础版）。<a href="plans.html">查看套餐</a></div></div>');
      }
      if (box) {
        var first = reg.firstElementChild;
        if (first && first.classList.contains('card-title')) first.insertAdjacentElement('afterend', box); else reg.insertBefore(box, reg.firstChild);
        applyGates(box);
      }
    });
    startCountdowns();
  }

  /* ======================= 5. 交互组件 ======================= */

  function toast(msg, type) {
    var zone = $('#owl-toast') || document.body.appendChild(h('<div class="toast-zone" id="owl-toast" aria-live="polite"></div>'));
    var t = h('<div class="toast ' + (type || '') + '"></div>');
    t.innerHTML = msg;
    zone.appendChild(t);
    setTimeout(function () { t.remove(); }, 4200);
  }

  /** 弹窗：opts {title, html, wide, actions:[{text, cls, onClick(close, el)}], closable} */
  function modal(opts) {
    var m = h('<div class="mask" role="dialog" aria-modal="true"><div class="modal' + (opts.wide ? ' wide' : '') + '"><header><h3></h3>' + (opts.closable === false ? '' : '<button class="close" aria-label="关闭">×</button>') + '</header><div class="body"></div><footer></footer></div></div>');
    $('h3', m).textContent = opts.title || '';
    $('.body', m).innerHTML = opts.html || '';
    var prevFocus = document.activeElement;
    function close() { m.remove(); if (prevFocus && prevFocus.focus) prevFocus.focus(); }
    var foot = $('footer', m);
    (opts.actions || [{ text: '关闭', onClick: function (c) { c(); } }]).forEach(function (a) {
      var b = h('<button class="btn ' + (a.cls || '') + '"></button>');
      b.textContent = a.text;
      if (a.perm) b.setAttribute('data-perm', a.perm);
      b.addEventListener('click', function () { a.onClick ? a.onClick(close, m, b) : close(); });
      foot.appendChild(b);
    });
    if (!foot.children.length) foot.remove();
    var cb = $('.close', m); if (cb) cb.addEventListener('click', close);
    m.addEventListener('keydown', function (e) { if (e.key === 'Escape' && opts.closable !== false) close(); });
    document.body.appendChild(m);
    applyGates(m);
    var f = m.querySelector('input,select,textarea,button'); if (f) f.focus();
    startCountdowns();
    return { el: m, close: close };
  }

  /** 抽屉：opts {title, html, actions} */
  function drawer(opts) {
    var mask = h('<div class="drawer-mask"></div>');
    var d = h('<aside class="drawer" role="dialog" aria-modal="true"><header><h3></h3><button class="close btn text" aria-label="关闭">关闭</button></header><div class="body"></div><footer></footer></aside>');
    $('h3', d).textContent = opts.title || '';
    $('.body', d).innerHTML = opts.html || '';
    function close() { mask.remove(); d.remove(); }
    mask.addEventListener('click', close);
    $('.close', d).addEventListener('click', close);
    var foot = $('footer', d);
    (opts.actions || []).forEach(function (a) {
      var b = h('<button class="btn ' + (a.cls || '') + '"></button>'); b.textContent = a.text;
      if (a.perm) b.setAttribute('data-perm', a.perm);
      b.addEventListener('click', function () { a.onClick ? a.onClick(close, d, b) : close(); });
      foot.appendChild(b);
    });
    if (!foot.children.length) foot.remove();
    document.body.appendChild(mask); document.body.appendChild(d);
    applyGates(d);
    return { el: d, close: close };
  }

  /** 页签：[data-tabs] 内 button[data-tab]；同一 [data-tabs-root] 下的 [data-panel]；同步 ?tab= */
  function initTabs() {
    $all('[data-tabs]').forEach(function (tabs) {
      var root = tabs.closest('[data-tabs-root]') || document;
      var btns = $all('button[data-tab]', tabs);
      function show(name) {
        btns.forEach(function (b) { var on = b.getAttribute('data-tab') === name; b.classList.toggle('active', on); b.setAttribute('aria-selected', on ? 'true' : 'false'); });
        $all('[data-panel]', root).forEach(function (p) { if (p.closest('[data-tabs-root]') === (root === document ? p.closest('[data-tabs-root]') : root)) p.classList.toggle('active', p.getAttribute('data-panel') === name); });
        if (sel) sel.value = name;
        if (tabs.hasAttribute('data-sync-url')) { try { var u = new URL(location.href); u.searchParams.set('tab', name); history.replaceState(null, '', u.toString()); } catch (e) { /* file:// 某些浏览器不允许 */ } }
      }
      tabs.setAttribute('role', 'tablist');
      // 移动端：页签变 select（§12）
      var sel = null;
      if (tabs.classList.contains('collapsible')) {
        sel = h('<select class="tabs-select" aria-label="切换页签"></select>');
        btns.forEach(function (b) { var o = document.createElement('option'); o.value = b.getAttribute('data-tab'); o.textContent = b.textContent; sel.appendChild(o); });
        sel.addEventListener('change', function () { show(sel.value); });
        tabs.parentNode.insertBefore(sel, tabs.nextSibling);
      }
      btns.forEach(function (b) { b.setAttribute('role', 'tab'); b.addEventListener('click', function () { show(b.getAttribute('data-tab')); }); });
      var initial = (tabs.hasAttribute('data-sync-url') && qs('tab')) || (btns[0] && btns[0].getAttribute('data-tab'));
      var visible = btns.filter(function (b) { return b.getAttribute('data-tab') === initial; })[0];
      show(visible ? initial : btns[0].getAttribute('data-tab'));
    });
  }

  /** 倒计时：data-countdown-min（相对页面打开时的分钟数，负数表示已过期）/ data-countdown-sec */
  var cdStarted = false;
  function startCountdowns() {
    var t0 = Date.now();
    $all('[data-countdown-min]:not([data-cd-at]), [data-countdown-sec]:not([data-cd-at])').forEach(function (el) {
      var ms = el.hasAttribute('data-countdown-min') ? parseFloat(el.getAttribute('data-countdown-min')) * 60000 : parseFloat(el.getAttribute('data-countdown-sec')) * 1000;
      el.setAttribute('data-cd-at', String(t0 + ms));
    });
    tickCountdowns();
    if (!cdStarted) { cdStarted = true; setInterval(tickCountdowns, 1000); }
  }
  function fmtDur(ms) {
    var s = Math.floor(Math.abs(ms) / 1000), d = Math.floor(s / 86400), hh = Math.floor((s % 86400) / 3600), mm = Math.floor((s % 3600) / 60), ss = s % 60;
    if (d) return d + ' 天 ' + hh + ' 小时';
    if (hh) return hh + ' 小时 ' + mm + ' 分';
    return mm + ':' + (ss < 10 ? '0' : '') + ss;
  }
  function tickCountdowns() {
    var now = Date.now();
    $all('[data-cd-at]').forEach(function (el) {
      var left = parseFloat(el.getAttribute('data-cd-at')) - now;
      if (left >= 0) { el.textContent = '剩余 ' + fmtDur(left); el.classList.remove('danger-text'); }
      else { el.textContent = el.hasAttribute('data-countdown-sec') ? '可重试' : '已过期 ' + fmtDur(left) + '（expired）'; el.classList.add('danger-text'); }
    });
    var tag = $('#owl-stepup-tag');
    if (tag) {
      var left = state.stepUpUntil - now;
      if (left > 0) { tag.className = 'tag success'; tag.textContent = 'step-up ' + fmtDur(left); }
      else { tag.className = 'tag muted'; tag.textContent = 'step-up 未验证'; }
    }
  }

  /** 租户切换器：写 X-Tenant-Id；[data-tenant-scope] 内 tr[data-tenant] 按租户过滤 */
  function applyTenant() {
    var chip = $('#owl-tenant-chip');
    if (chip) chip.textContent = state.tenant ? 'X-Tenant-Id: ' + state.tenant : 'X-Tenant-Id: 未设置';
    $all('[data-tenant-scope] [data-tenant]').forEach(function (row) {
      row.hidden = !!state.tenant && row.getAttribute('data-tenant') !== state.tenant;
    });
    $all('[data-tenant-name]').forEach(function (el) {
      var t = TENANTS.filter(function (x) { return x.ref === state.tenant; })[0];
      el.textContent = t ? t.name + '（' + t.ref + '）' : '全部租户';
    });
  }

  function refreshApprovalBadge() {
    var n = state.pending.filter(function (p) { return p.by === me().user; }).length;
    $all('[data-approval-badge]').forEach(function (b) { b.textContent = n; b.hidden = n === 0; });
  }

  function openInbox() {
    var items = INBOX.map(function (it) {
      var read = state.inboxRead.indexOf(it.id) >= 0;
      return '<li class="row between" style="padding:10px 0;border-bottom:1px solid var(--border)"><div style="flex:1;min-width:0"><div>' + (read ? '' : '<span class="badge" style="min-width:8px;height:8px;padding:0;margin-right:6px"></span>') + '<a href="' + it.link + '" data-inbox-id="' + it.id + '">' + esc(it.title) + '</a></div><div class="small muted"><code>notify.' + it.kind + '</code> · ' + it.at + '</div></div></li>';
    }).join('');
    var d = drawer({
      title: '站内信（admin.inbox.list）',
      html: '<p class="small muted">60 s 轮询 <code>admin.inbox.list?unread=true</code>；点击单条调 <code>admin.inbox.mark_read{ids:[id]}</code> 并跳转 link。对本面全部登录角色可见。</p><ul style="list-style:none;padding:0;margin:0">' + items + '</ul>',
      actions: [{ text: '全部已读', cls: 'primary', onClick: function (close) { state.inboxRead = INBOX.map(function (i) { return i.id; }); store.set('inboxRead', state.inboxRead); refreshInboxDot(); toast('已调用 <code>admin.inbox.mark_read{all:true}</code>，未读数 0', 'success'); close(); } }]
    });
    $all('[data-inbox-id]', d.el).forEach(function (a) { a.addEventListener('click', function () { var id = +a.getAttribute('data-inbox-id'); if (state.inboxRead.indexOf(id) < 0) state.inboxRead.push(id); store.set('inboxRead', state.inboxRead); }); });
  }
  function refreshInboxDot() {
    var dot = $('#owl-inbox-dot'); if (!dot) return;
    var n = INBOX.filter(function (i) { return state.inboxRead.indexOf(i.id) < 0; }).length;
    dot.textContent = n; dot.hidden = n === 0;
  }

  /* ======================= 6. 写操作流程 ======================= */

  /** MFA step-up：authn-authz §7，admin.* 全部写操作 + admin.approvals.approve 需 5 分钟内 TOTP */
  function stepUp(code, then) {
    if (state.stepUpUntil > Date.now()) { then(); return; }
    var chl = uuid7ish('chl_');
    var m = modal({
      title: 'MFA step-up 验证',
      html: '<div class="alert info"><div class="grow">服务端返回 <code>1104 MfaRequired</code>（<code>details.challenge_id = ' + chl + '</code>）：<code>' + esc(code) + '</code> 属于 step-up 敏感动作，需在 5 分钟内重新输入 TOTP。</div></div>' +
        '<div class="field"><label>身份验证器中的 6 位动态码</label><div class="totp" id="owl-totp">' + '<input inputmode="numeric" maxlength="1" aria-label="第1位">'.repeat(6) + '</div><div class="err" id="owl-totp-err"></div><div class="help">原型：输入任意 6 位数字通过；输入 <code>000000</code> 模拟验证码错误。</div></div>',
      actions: [{ text: '取消', onClick: function (c) { c(); } }, {
        text: '验证并继续', cls: 'primary', onClick: function (close, el) {
          var v = $all('#owl-totp input', el).map(function (i) { return i.value; }).join('');
          if (!/^\d{6}$/.test(v)) { $('#owl-totp-err', el).textContent = '请输入 6 位数字'; return; }
          if (v === '000000') { $('#owl-totp-err', el).innerHTML = '动态码不正确，请重试（challenge 仍有效；错误码见 README 缺口 G-12）'; return; }
          state.stepUpUntil = Date.now() + 5 * 60000; store.set('stepUpUntil', state.stepUpUntil);
          close(); toast('step-up 通过，5 分钟内的写操作无需再次验证', 'success'); then();
        }
      }]
    });
    var ins = $all('#owl-totp input', m.el);
    ins.forEach(function (inp, i) { inp.addEventListener('input', function () { if (inp.value && ins[i + 1]) ins[i + 1].focus(); }); });
  }

  /** 模拟服务端响应：返回 {ok:true} | {pending:true, id} | {code, ...} */
  function simulate(code, needApproval) {
    var n = state.next;
    state.next = 'ok';
    var sel = $('#owl-next'); if (sel) sel.value = 'ok';
    if (n === 'ok') return needApproval ? { pending: true, id: uuid7ish('apv_') } : { ok: true };
    return { code: n };
  }

  var ERR = {
    '3901': ['RevisionConflict', 'error.request.revision', '已被他人修改（details.current_revision = 14）。表单已保留输入，点击「查看最新」后重新填充 expected_revision。'],
    '1103': ['PermissionDenied', 'error.permission.denied', 'Casbin 拒绝（服务端门禁仍生效，J09）。'],
    '1005': ['RateLimited', 'error.rate_limited', '请求过于频繁，Retry-After 30 s；SDK 退避 3 次后抛出。'],
    '1003': ['ServiceUnavailable', 'error.service.unavailable', '依赖不可用（DB / Redis / S3）。可重试，同一 request_id 复用。'],
    '1001': ['InvalidParams', 'error.params.invalid', 'details.fields[] 已回填到表单项。'],
    '3103': ['VersionStateInvalid', 'error.version.state', '状态守卫拒绝：details{from, action}。']
  };

  /**
   * Owl.act(el)：所有写按钮的统一入口。读取 data-*：
   *   data-perm（方法 ID，必填）、data-title、data-target（对象 ref）、data-form（<template> 选择器，表单内容）
   *   data-reason="required|optional"、data-confirm-name（需输入此文本二次确认）、data-approval="1"（强制走第二审批）
   *   data-approval-src（第二审批依据，展示用）、data-ok（成功 toast 文案）、data-desc（确认说明 HTML）
   * 流程：填写 / 确认 → MFA step-up → 模拟响应（成功 / 3902 待第二审批 / 错误码）→ hook
   */
  function act(el) {
    var code = el.getAttribute('data-perm');
    if (!hasAuth(code)) { toast('前端门控：' + esc(gateReason(code)), 'warning'); return; }
    var p = PERMS[code] || {};
    var needApproval = el.getAttribute('data-approval') === '1' || (!!p.secondApprover && el.getAttribute('data-approval') !== '0');
    var title = el.getAttribute('data-title') || el.textContent.trim();
    var target = el.getAttribute('data-target') || '';
    var reasonMode = el.getAttribute('data-reason');
    var confirmName = el.getAttribute('data-confirm-name');
    var formSel = el.getAttribute('data-form');
    var desc = el.getAttribute('data-desc') || '';
    var danger = el.hasAttribute('data-danger') || el.classList.contains('danger');
    var html = '<div class="steps"><span class="on">1 填写 / 确认</span><span>2 MFA step-up</span><span>3 结果</span></div>';
    html += '<p class="small muted mb-8">调用 <code>' + esc(code) + '</code>' + (target ? '，对象 <code>' + esc(target) + '</code>' : '') + '。SDK 自动生成 <code>request_id</code>（UUID v7，重试复用）。</p>';
    if (desc) html += '<div class="mb-12">' + desc + '</div>';
    if (needApproval) html += '<div class="alert info"><div class="grow"><span class="t">高危动作 · 双人审批</span>提交后服务端返回 HTTP 202 + <code>3902 SecondApprovalRequired</code>，动作不会立即执行；需另一名具备审批角色（' + esc((p.secondApprover || [A, S]).join(' / ')) + '，且 ≠ 申请人）在 24h 内批准。' + (el.getAttribute('data-approval-src') ? '<br><span class="small">依据：' + esc(el.getAttribute('data-approval-src')) + '</span>' : '') + '</div></div>';
    if (formSel) { var tpl = $(formSel); if (tpl) html += '<form class="form" onsubmit="return false">' + tpl.innerHTML + '</form>'; }
    if (reasonMode) html += '<div class="field mt-12"><label>' + (reasonMode === 'required' ? '<span class="req">*</span>' : '') + '原因' + (reasonMode === 'required' ? '（必填，≥ 5 字 ≤ 500 字，写入审计 reason）' : '（可选）') + '</label><textarea data-owl-reason maxlength="500" placeholder="例如：命中监管通报 2026-11-01 第 37 号"></textarea><div class="err" data-owl-reason-err></div></div>';
    if (confirmName) html += '<div class="field mt-12"><label><span class="req">*</span>请输入 <b>' + esc(confirmName) + '</b> 以确认</label><input type="text" data-owl-confirm autocomplete="off"><div class="err" data-owl-confirm-err></div></div>';
    html += '<div data-owl-result></div>';
    var m = modal({
      title: title, wide: !!formSel,
      html: html,
      actions: [{ text: '取消', onClick: function (c) { c(); } }, {
        text: needApproval ? '提交审批申请' : (danger ? '确认执行' : '提交'), cls: danger ? 'danger solid' : 'primary',
        onClick: function (close, mel, btn) {
          // 前端校验（服务端 1001 为准）
          var bad = false;
          $all('[required]', mel).forEach(function (f) { var empty = f.type === 'checkbox' ? !f.checked : !String(f.value).trim(); f.classList.toggle('invalid', empty); if (empty) bad = true; });
          var r = $('[data-owl-reason]', mel);
          if (r && reasonMode === 'required') { var len = r.value.trim().length; if (len < 5) { $('[data-owl-reason-err]', mel).textContent = '原因至少 5 个字'; bad = true; } else $('[data-owl-reason-err]', mel).textContent = ''; }
          var c = $('[data-owl-confirm]', mel);
          if (c && c.value.trim() !== confirmName) { $('[data-owl-confirm-err]', mel).textContent = '输入不一致'; bad = true; }
          if (bad) return;
          var steps = $all('.steps span', mel);
          steps[0].className = 'done'; steps[1].className = 'on';
          btn.disabled = true; btn.textContent = '提交中…';
          stepUp(code, function () {
            steps[1].className = 'done'; steps[2].className = 'on';
            var res = simulate(code, needApproval);
            var box = $('[data-owl-result]', mel);
            if (res.ok) {
              close();
              toast((el.getAttribute('data-ok') || '操作成功') + '（<code>' + esc(code) + '</code> → code 0）', 'success');
              runHook(code, el, { reason: r && r.value, form: mel });
            } else if (res.pending) {
              state.pending.push({ id: res.id, code: code, target: target, title: title, by: me().user, role: state.role, at: Date.now() });
              store.set('pending', state.pending); refreshApprovalBadge();
              close();
              modal({
                title: '已登记，待第二审批',
                html: '<div class="result"><svg class="icon" viewBox="0 0 24 24" fill="none" stroke="#2080f0" stroke-width="1.6"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg><h4>3902 SecondApprovalRequired（HTTP 202）</h4>' +
                  '<p><code>approval_id = ' + res.id + '</code></p><p>动作 <code>' + esc(code) + '</code> 对象 <code>' + esc(target) + '</code> 尚未执行，当前状态 <span class="tag info">pending</span>。</p>' +
                  '<p class="small muted">有效期 24h（<code>expires_at</code>），过期自动 <code>expired</code> 不执行。审批人须 ≠ 申请人（<code>ck_two_person</code>），并需 MFA step-up。已通过 <code>approval.requested</code> 站内信 + 邮件通知具备审批角色的其他人。useApprovalStore 每 15 s 轮询 <code>admin.approvals.list</code> 按 approval_id 匹配状态。</p></div>',
                actions: [{ text: '知道了', onClick: function (c) { c(); } }, { text: '查看审批队列', cls: 'primary', onClick: function () { location.href = 'approvals.html'; } }]
              });
              runHook(code + ':pending', el, { approval_id: res.id });
            } else {
              var e = ERR[res.code] || ['Error', 'error.general', ''];
              btn.disabled = false; btn.textContent = '重新提交';
              steps[2].className = '';
              box.innerHTML = '<div class="alert ' + (res.code === '1005' || res.code === '1003' || res.code === '3901' ? 'warning' : 'danger') + ' mt-12" role="alert"><div class="grow"><span class="t">' + res.code + ' ' + e[0] + '</span>' + esc(e[2]) + '<br><span class="small">i18n key <code>' + e[1] + '</code> · request_id <code>' + reqId() + '</code></span>' +
                (res.code === '3901' ? '<div class="mt-8"><button class="btn sm" type="button" onclick="this.closest(\'.alert\').remove();Owl.toast(\'已拉取最新 revision=14 并保留你的输入\',\'success\')">查看最新</button></div>' : '') +
                (res.code === '1005' ? '<div class="mt-8">可重试倒计时：<b data-countdown-sec="30"></b></div>' : '') + '</div></div>';
              if (res.code === '1001') $all('input,textarea,select', mel).slice(0, 1).forEach(function (f) { f.classList.add('invalid'); });
              startCountdowns();
            }
          });
        }
      }]
    });
    return m;
  }

  var HOOKS = {};
  function runHook(key, el, ctx) { (HOOKS[key] || []).forEach(function (fn) { try { fn(el, ctx); } catch (e) { console.error(e); } }); }

  /* ======================= 绑定 ======================= */

  function bindGlobal() {
    document.addEventListener('click', function (e) {
      var t = e.target.closest('[data-act]');
      if (t && !t.disabled) { e.preventDefault(); act(t); return; }
      var o = e.target.closest('[data-open]');
      if (o) {
        e.preventDefault();
        var tpl = $(o.getAttribute('data-open'));
        var kind = o.getAttribute('data-open-kind') || 'modal';
        var opts = { title: o.getAttribute('data-open-title') || o.textContent.trim(), html: tpl ? tpl.innerHTML : '', wide: o.hasAttribute('data-wide') };
        (kind === 'drawer' ? drawer : modal)(opts);
      }
    });
    var role = $('#owl-role'); if (role) role.addEventListener('change', function () { state.role = role.value; store.set('role', state.role); location.reload(); });
    var view = $('#owl-view'); if (view) view.addEventListener('change', function () { setView(view.value); });
    var next = $('#owl-next'); if (next) next.addEventListener('change', function () { state.next = next.value; toast('下一次写操作将返回 <code>' + esc(next.options[next.selectedIndex].text) + '</code>', 'warning'); });
    var ann = $('#owl-annotate'); if (ann) ann.addEventListener('change', function () { state.annotate = ann.checked; store.set('annotate', state.annotate); applyGates(); });
    var ten = $('#owl-tenant'); if (ten) ten.addEventListener('change', function () { state.tenant = ten.value; store.set('tenant', state.tenant); applyTenant(); toast('已切换 X-Tenant-Id → ' + (state.tenant || '未设置') + '；routeStore.resetRouteCache()，列表 query 失效重拉', 'success'); });
    var loc = $('#owl-locale'); if (loc) loc.addEventListener('change', function () { state.locale = loc.value; store.set('locale', state.locale); location.reload(); });
    var sb = $('#owl-stepup'); if (sb) sb.addEventListener('click', function () {
      if (state.stepUpUntil > Date.now()) { state.stepUpUntil = 0; store.set('stepUpUntil', 0); toast('原型：已让 step-up 立即过期，下次写操作会要求 TOTP', 'warning'); }
      else toast('step-up 尚未验证：首次写操作时弹出 TOTP（1104）', 'warning');
      tickCountdowns();
    });
    var ib = $('#owl-inbox'); if (ib) ib.addEventListener('click', openInbox);
    var bg = $('#owl-burger'), mask = $('#owl-sider-mask');
    if (bg) bg.addEventListener('click', function () { document.body.classList.add('sider-open'); if (mask) mask.hidden = false; });
    if (mask) mask.addEventListener('click', function () { document.body.classList.remove('sider-open'); mask.hidden = true; });
  }

  function setView(v) {
    state.view = v; store.set('view', v);
    var sel = $('#owl-view'); if (sel) sel.value = v;
    applyRouteGuard(); applyView(); applyGates();
  }

  /* ======================= 公共 API ======================= */

  window.Owl = {
    ROLES: ROLES, ROUTES: ROUTES, TENANTS: TENANTS,
    hasAuth: hasAuth, gateReason: gateReason, icon: icon, toast: toast, modal: modal, drawer: drawer, act: act, setView: setView, esc: esc,
    me: function () { return { role: state.role, user: me().user, name: me().name, label: me().label }; },
    tenant: function () { return state.tenant; },
    pending: function () { return state.pending.slice(); },
    clearPending: function (id) { state.pending = state.pending.filter(function (p) { return p.id !== id; }); store.set('pending', state.pending); refreshApprovalBadge(); },
    stepUp: stepUp, simulate: function (code) { return simulate(code, false); },
    on: function (key, fn) { (HOOKS[key] = HOOKS[key] || []).push(fn); },
    regate: function (root) { applyGates(root); startCountdowns(); }
  };

  document.addEventListener('DOMContentLoaded', function () {
    buildLayout();
    bindGlobal();
    initTabs();
    applyRouteGuard();
    applyTenant();
    applyView();
    applyGates();
    refreshApprovalBadge();
    refreshInboxDot();
    startCountdowns();
  });
})();
