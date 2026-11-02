/*
 * Owl 租户管理平台 · 原型交互脚本（无依赖，file:// 可用）
 * ------------------------------------------------------------
 * 由运营后台原型 operations/assets/app.js 改写，约定保持一致：
 *   1. 常量：租户角色（authn-authz §4）、路由树（consoles.md §6.2）、i18n 菜单词条（§9）、品牌预设（§10）
 *   2. 布局：注入侧栏 / 顶栏 / 原型控制条（角色视角、§11 状态切换、下一次提交返回、品牌预览、门控标注）
 *   3. 门控：hasAuth(code) 按 permissions.json 隐藏或禁用按钮（§5.2）、读方法门控（§6）、路由 meta.roles → 403、
 *      附加条件（仅 TenantOwner、TenantHostAdmin 只见本人负责的宿主、本人提交 / 领取人）
 *   4. 状态：§11 loading / empty / no-results / error / 403 / conflict / rate-limited / quota / offline
 *   5. 品牌注入：主色（含 AA 对比度自动选字色）、Logo、document.title、favicon、locales[] 限制语言切换器、1300 未绑定域名
 *   6. 写操作流程 Owl.act：填写 / 确认 → MFA step-up（仅 authn-authz §7 清单内的方法）→ 结果（成功 / 3902 / 错误码 / 一次性密钥）
 * 所有持久化只用 localStorage（键前缀 owl.tnt.）且 try/catch 包裹；读写失败时页面仍可用。
 */
(function () {
  'use strict';

  /* ======================= 1. 常量 ======================= */

  var OW = 'TenantOwner', AD = 'TenantAdmin', RV = 'TenantReviewer', HA = 'TenantHostAdmin', AU = 'TenantAuditor';

  /** 租户角色（permissions.json roleSets.TenantAll）与原型里代表该角色的示例账号（全部为 tenant_staff 账号） */
  var ROLES = {
    TenantOwner:     { label: '租户所有者', short: 'owner',    user: 'chen.qm',    name: '陈启明', hosts: null },
    TenantAdmin:     { label: '租户管理员', short: 'admin',    user: 'lin.xia',    name: '林夏',   hosts: null },
    TenantReviewer:  { label: '租户审核员', short: 'reviewer', user: 'su.he',      name: '苏禾',   hosts: null },
    TenantHostAdmin: { label: '宿主管理员', short: 'host',     user: 'cheng.yuan', name: '程远',   hosts: ['hst_01J3XA'] },
    TenantAuditor:   { label: '租户内审',   short: 'auditor',  user: 'xu.ning',    name: '许宁',   hosts: null }
  };

  /** 路由树：逐行对应 consoles.md §6.2。roles = meta.roles（空 = 该面所有角色）。 */
  var ROUTES = [
    { key: 'home', file: 'home.html', g: 'overview', icon: 'home', roles: [], t: ['租户看板', 'Dashboard', 'ダッシュボード'] },
    { key: 'host-apps', file: 'host-apps.html', g: 'eco', icon: 'phone', roles: [OW, AD, HA], t: ['宿主 App', 'Host apps', 'ホストアプリ'] },
    { key: 'host-apps_detail', file: 'host-apps_detail.html', hide: true, parent: 'host-apps', roles: [OW, AD, HA], t: ['宿主详情', 'Host app detail', 'ホスト詳細'] },
    { key: 'host-bindings', file: 'host-bindings.html', g: 'eco', icon: 'link', roles: [OW, AD, HA], t: ['上架绑定', 'Host bindings', '掲載バインド'] },
    { key: 'developer-orgs', file: 'developer-orgs.html', g: 'eco', icon: 'users', roles: [OW, AD], t: ['开发者组织', 'Developer orgs', '開発者組織'] },
    { key: 'developer-orgs_detail', file: 'developer-orgs_detail.html', hide: true, parent: 'developer-orgs', roles: [OW, AD], t: ['组织详情', 'Org detail', '組織詳細'] },
    { key: 'apps', file: 'apps.html', g: 'app', icon: 'grid', roles: [OW, AD], t: ['小程序', 'Mini apps', 'ミニアプリ'] },
    { key: 'apps_detail', file: 'apps_detail.html', hide: true, parent: 'apps', roles: [OW, AD], t: ['小程序详情', 'Mini app detail', 'ミニアプリ詳細'] },
    { key: 'reviews', file: 'reviews.html', g: 'app', icon: 'check', roles: [OW, AD, RV], t: ['审核队列', 'Reviews', '審査キュー'] },
    { key: 'reviews_detail', file: 'reviews_detail.html', hide: true, parent: 'reviews', roles: [OW, AD, RV], t: ['审核工作台', 'Review workbench', '審査ワークベンチ'] },
    { key: 'review-templates', file: 'review-templates.html', g: 'app', icon: 'doc', roles: [OW, AD], t: ['审核模板', 'Review templates', '審査テンプレート'] },
    { key: 'featured', file: 'featured.html', g: 'app', icon: 'star', roles: [OW, AD], t: ['推荐位', 'Featured', 'おすすめ枠'] },
    { key: 'users', file: 'users.html', g: 'user', icon: 'user', roles: [OW, AD], t: ['终端用户', 'End users', 'エンドユーザー'] },
    { key: 'users_detail', file: 'users_detail.html', hide: true, parent: 'users', roles: [OW, AD], t: ['用户详情', 'User detail', 'ユーザー詳細'] },
    { key: 'search', file: 'search.html', g: 'data', icon: 'search', roles: [], t: ['租户内检索', 'Search', '検索'] },
    { key: 'analytics', file: 'analytics.html', g: 'data', icon: 'chart', roles: [], t: ['统计', 'Analytics', '分析'] },
    { key: 'audit', file: 'audit.html', g: 'data', icon: 'list', roles: [], t: ['审计', 'Audit', '監査'] },
    { key: 'settings', file: 'settings.html', g: 'org', icon: 'gear', roles: [OW, AD], t: ['租户设置', 'Settings', '設定'] },
    { key: 'members', file: 'members.html', g: 'org', icon: 'key', roles: [OW, AD], t: ['成员与角色', 'Members', 'メンバー'] },
    { key: 'usage', file: 'usage.html', g: 'org', icon: 'gauge', roles: [OW, AD], t: ['配额用量', 'Usage', '使用量'] }
  ];
  var GROUPS = {
    overview: ['概览', 'Overview', '概要'],
    eco: ['宿主与开发者', 'Hosts & developers', 'ホストと開発者'],
    app: ['小程序与审核', 'Mini apps & review', 'ミニアプリと審査'],
    user: ['终端用户', 'End users', 'エンドユーザー'],
    data: ['数据', 'Data', 'データ'],
    org: ['租户', 'Tenant', 'テナント']
  };
  var LOCALES = ['zh-CN', 'en-US', 'ja-JP'];
  var LOCALE_LABEL = { 'zh-CN': '简体中文', 'en-US': 'English', 'ja-JP': '日本語' };
  var HEADER_I18N = {
    console: ['租户管理平台', 'Tenant console', 'テナント管理'],
    inbox: ['站内信', 'Inbox', '受信箱'], logout: ['退出登录', 'Sign out', 'ログアウト'], plan: ['套餐', 'Plan', 'プラン']
  };

  /**
   * 品牌预设（原型控制「品牌预览」）：模拟 public.tenant_branding.get?domain= 的返回（consoles §10、catalog §1）。
   * 真实产品只有一条路径：按 location.hostname 读取；此处用下拉切换不同域名的返回。
   */
  var BRANDS = {
    xinghe:  { label: '星河零售（自定义域名，标准版）', domain: 'console.xinghe-retail.com', tenant_ref: 'mp_tnt_01HZY8XK', name: '星河零售 · 小程序管理', short: '星', primary: '#c2410c', locales: ['zh-CN', 'en-US'], auth_issuer: null, plan: '标准版' },
    qinghe:  { label: '青禾医疗（企业版，自定义 issuer）', domain: 'console.qinghe-med.com', tenant_ref: 'mp_tnt_01HZYA2M', name: '青禾医疗开放平台', short: '青', primary: '#0f766e', locales: ['zh-CN', 'en-US', 'ja-JP'], auth_issuer: 'auth.qinghe-med.com', plan: '企业版' },
    owl:     { label: '平台默认品牌（console.example.com）', domain: 'console.example.com', tenant_ref: null, name: 'Owl 租户管理平台', short: 'O', primary: '#646cff', locales: ['zh-CN', 'en-US', 'ja-JP'], auth_issuer: null, plan: '标准版' },
    lowcon:  { label: '低对比主色 #ffd400（AA 自动选深色字）', domain: 'console.sunny-shop.cn', tenant_ref: 'mp_tnt_01HZYJ5R', name: '向日葵商城', short: '葵', primary: '#ffd400', locales: ['zh-CN'], auth_issuer: null, plan: '标准版' },
    failed:  { label: '品牌接口失败 3 次（默认品牌 + 警告条）', domain: 'console.xinghe-retail.com', tenant_ref: null, name: 'Owl 租户管理平台', short: 'O', primary: '#646cff', locales: ['zh-CN', 'en-US', 'ja-JP'], auth_issuer: null, plan: '标准版', failed: true },
    unbound: { label: '域名未绑定租户（1300）', domain: 'console.unknown-corp.com', tenant_ref: null, name: 'Owl 租户管理平台', short: 'O', primary: '#646cff', locales: ['zh-CN', 'en-US', 'ja-JP'], auth_issuer: null, plan: '—', unbound: true }
  };

  /** 站内信示例（tenant.inbox.list；title_key = notify.{kind}） */
  var INBOX = [
    { id: 8201, kind: 'review.submitted', title: '2 个版本进入租户审核队列（15 分钟汇总）', link: 'reviews.html', at: '8 分钟前' },
    { id: 8200, kind: 'review.overdue', title: '「星河会员」v2.1.0 审核已超过 due_at，已升级通知 TenantAdmin', link: 'reviews_detail.html?id=rv_01JA2K&scenario=expired', at: '40 分钟前' },
    { id: 8199, kind: 'host_binding.requested', title: '「星河扫码购」申请上架到宿主「星河 App」', link: 'host-bindings.html', at: '1 小时前' },
    { id: 8198, kind: 'org.pending_approval', title: '开发者组织「拾光工作室」申请入驻', link: 'developer-orgs.html', at: '3 小时前' },
    { id: 8197, kind: 'export.done', title: '审计导出任务 exp_7Q2M 已完成，下载链接 24h 内有效', link: 'audit.html', at: '昨天' },
    { id: 8196, kind: 'domain.verified', title: 'console.xinghe-retail.com 已通过 DNS 验证，等待平台激活证书', link: 'settings.html?tab=domains', at: '2 天前' }
  ];

  /** MFA step-up 敏感动作（authn-authz §7 的租户面条目）。元素可用 data-stepup="1|0" 覆盖（见 README 冲突 T-31）。 */
  var STEP_UP = ['tenant.host_apps.keys.create', 'tenant.host_apps.keys.rotate', 'tenant.host_apps.keys.revoke', 'tenant.domains.create', 'tenant.domains.verify', 'tenant.domains.delete', 'tenant.members.change_role'];

  /* ======================= 工具 ======================= */

  var store = {
    get: function (k, d) { try { var v = window.localStorage.getItem('owl.tnt.' + k); return v === null ? d : JSON.parse(v); } catch (e) { return d; } },
    set: function (k, v) { try { window.localStorage.setItem('owl.tnt.' + k, JSON.stringify(v)); } catch (e) { /* 存储不可用时忽略 */ } }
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

  function roleFromQuery() {
    var q = qs('role'); if (!q) return null;
    return Object.keys(ROLES).filter(function (r) { return ROLES[r].short === q || r === q; })[0] || null;
  }
  var state = {
    role: roleFromQuery() || store.get('role', AD),
    locale: store.get('locale', 'zh-CN'),
    brand: qs('brand') || store.get('brand', 'xinghe'),
    view: store.get('view', 'normal'),          // §11 状态切换
    next: 'ok',                                   // 下一次写操作的模拟响应
    annotate: store.get('annotate', true),        // 显示门控标注
    stepUpUntil: store.get('stepUpUntil', 0),
    inboxRead: store.get('inboxRead', [])
  };
  if (!ROLES[state.role]) state.role = AD;
  if (!BRANDS[state.brand]) state.brand = 'xinghe';
  store.set('role', state.role); store.set('brand', state.brand);

  function brand() { return BRANDS[state.brand]; }
  function li() { return Math.max(0, LOCALES.indexOf(state.locale)); }
  function me() { return ROLES[state.role]; }

  /** hasAuth：buttons[] = permissions.json 中当前角色可调用的方法 ID */
  function hasAuth(code) {
    var p = PERMS[code];
    if (!p) return /^auth\./.test(code);
    return p.roles.indexOf(state.role) >= 0;
  }
  /** gateReason：“需要 X（当前 Y）” */
  function gateReason(code) {
    var p = PERMS[code];
    var need = p ? p.roles.join(' / ') : '（未在 permissions.json 中定义）';
    return '需要 ' + need + '（当前 ' + state.role + '）· 按钮码 ' + code;
  }

  /* ======================= 5. 品牌注入（consoles §10 / §12） ======================= */

  function hexToRgb(hex) { var m = /^#?([0-9a-f]{6})$/i.exec(hex); if (!m) return [100, 108, 255]; var n = parseInt(m[1], 16); return [n >> 16 & 255, n >> 8 & 255, n & 255]; }
  function rgbToHex(c) { return '#' + c.map(function (x) { var s = Math.max(0, Math.min(255, Math.round(x))).toString(16); return s.length < 2 ? '0' + s : s; }).join(''); }
  function lum(rgb) { var a = rgb.map(function (v) { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }); return 0.2126 * a[0] + 0.7152 * a[1] + 0.0722 * a[2]; }
  /** WCAG 2.1 对比度 */
  function contrast(hexA, hexB) { var l1 = lum(hexToRgb(hexA)), l2 = lum(hexToRgb(hexB)); var hi = Math.max(l1, l2), lo = Math.min(l1, l2); return (hi + 0.05) / (lo + 0.05); }
  function mix(hex, withHex, w) { var a = hexToRgb(hex), b = hexToRgb(withHex); return rgbToHex(a.map(function (v, i) { return v * (1 - w) + b[i] * w; })); }
  /** 主色上的文字：白字对比度 ≥ 4.5 用白字，否则用深色字（AC-SET-02） */
  function onColor(primary) { return contrast(primary, '#ffffff') >= 4.5 ? '#ffffff' : '#1f2329'; }

  function applyBranding() {
    var b = brand();
    var root = document.documentElement.style;
    root.setProperty('--primary', b.primary);
    root.setProperty('--primary-weak', mix(b.primary, '#ffffff', 0.9));
    root.setProperty('--primary-strong', mix(b.primary, '#000000', 0.18));
    root.setProperty('--on-primary', onColor(b.primary));
    // favicon：品牌 logo_url（原型用 SVG data URI 代替签名 URL）
    try {
      var svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="8" fill="' + b.primary + '"/><text x="16" y="22" font-size="17" text-anchor="middle" fill="' + onColor(b.primary) + '" font-family="sans-serif">' + b.short + '</text></svg>';
      var link = $('link[rel=icon]') || document.head.appendChild(h('<link rel="icon">'));
      link.href = 'data:image/svg+xml,' + encodeURIComponent(svg);
    } catch (e) { /* 忽略 */ }
    // locales[] 限制语言切换器（§10.3）：当前语言不在列表内时回落到第一项
    if (b.locales.indexOf(state.locale) < 0) { state.locale = b.locales[0]; store.set('locale', state.locale); }
  }
  function logoHtml(lg) { var b = brand(); return '<span class="brand-logo' + (lg ? ' lg' : '') + '" aria-hidden="true">' + esc(b.short) + '</span>'; }

  /* ======================= 2. 布局 ======================= */

  var ICONS = {
    home: '<path d="M3 11l9-7 9 7v9a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z"/>',
    phone: '<rect x="6" y="2.5" width="12" height="19" rx="2.5"/><path d="M10 18.5h4"/>',
    link: '<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>',
    users: '<circle cx="9" cy="8" r="3.5"/><path d="M2 20c0-4 3-6 7-6s7 2 7 6M16 4.5a3.5 3.5 0 0 1 0 7M18 14c2.5.6 4 2.4 4 6"/>',
    grid: '<path d="M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z"/>',
    check: '<path d="M4 12l5 5L20 6"/>',
    doc: '<path d="M6 3h9l4 4v14H6zM14 3v5h5M9 13h7M9 17h7"/>',
    star: '<path d="M12 3l2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1L3.2 9.5l6.1-.9z"/>',
    user: '<circle cx="12" cy="8" r="4"/><path d="M4 21c0-4.5 3.5-7 8-7s8 2.5 8 7"/>',
    search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4-4"/>',
    chart: '<path d="M4 20V10M10 20V4M16 20v-7M22 20H2"/>',
    list: '<path d="M8 6h13M8 12h13M8 18h13M3 6h1M3 12h1M3 18h1"/>',
    gear: '<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/>',
    key: '<circle cx="8" cy="14" r="4"/><path d="M11 11l9-9M17 5l2 2M15 7l2 2"/>',
    gauge: '<path d="M4 18a8 8 0 1 1 16 0"/><path d="M12 18l4-6"/>',
    bell: '<path d="M6 16V11a6 6 0 0 1 12 0v5l2 2H4zM10 20a2 2 0 0 0 4 0"/>',
    burger: '<path d="M4 6h16M4 12h16M4 18h16"/>'
  };
  function icon(name) { return '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' + (ICONS[name] || '') + '</svg>'; }

  function currentRoute() {
    var key = document.body.getAttribute('data-route');
    for (var i = 0; i < ROUTES.length; i++) if (ROUTES[i].key === key) return ROUTES[i];
    return null;
  }

  /** 原型控制条（黄色）：角色视角 / 状态切换 / 下一次响应 / 品牌预览 / 门控标注 */
  function protoBar() {
    var roleOpts = Object.keys(ROLES).map(function (r) { return '<option value="' + r + '"' + (r === state.role ? ' selected' : '') + '>' + ROLES[r].label + '（' + r + '）</option>'; }).join('');
    var views = [['normal', '正常'], ['loading', 'loading 加载中'], ['empty', 'empty 空'], ['no-results', 'no-results 无结果'], ['error-retry', 'error 可重试（1003）'], ['error-fatal', 'error 不可重试（1301）'], ['forbidden', '403（1103）'], ['conflict', 'conflict（3901）'], ['rate-limited', 'rate-limited（1005）'], ['quota', 'quota（1304）'], ['offline', 'offline 离线']];
    var viewOpts = views.map(function (v) { return '<option value="' + v[0] + '"' + (v[0] === state.view ? ' selected' : '') + '>' + v[1] + '</option>'; }).join('');
    var nexts = [['ok', '成功 0'], ['3901', '3901 RevisionConflict'], ['1103', '1103 PermissionDenied（服务端门禁）'], ['1005', '1005 RateLimited'], ['1003', '1003 ServiceUnavailable'], ['1001', '1001 InvalidParams'], ['3103', '3103 VersionStateInvalid'], ['1304', '1304 TenantQuotaExceeded'], ['3202', '3202 ReviewerConflict'], ['3204', '3204 ReviewNotClaimed'], ['3201', '3201 ReviewAlreadyDecided']];
    var nextOpts = nexts.map(function (v) { return '<option value="' + v[0] + '">' + v[1] + '</option>'; }).join('');
    var brandOpts = Object.keys(BRANDS).map(function (k) { return '<option value="' + k + '"' + (k === state.brand ? ' selected' : '') + '>' + BRANDS[k].label + '</option>'; }).join('');
    return h('<div class="proto-bar" role="region" aria-label="原型控制（非产品功能）">' +
      '<b>原型控制</b><span class="sep">|</span>' +
      '<label>角色视角 <select id="owl-role">' + roleOpts + '</select></label>' +
      '<label>状态切换（§11） <select id="owl-view">' + viewOpts + '</select></label>' +
      '<label>下一次提交返回 <select id="owl-next">' + nextOpts + '</select></label>' +
      '<label>品牌预览（§10） <select id="owl-brand">' + brandOpts + '</select></label>' +
      '<label><input type="checkbox" id="owl-annotate"' + (state.annotate ? ' checked' : '') + '> 显示门控标注</label>' +
      '<a href="index.html">站点地图</a><a href="README.md">README</a></div>');
  }

  function renderSider(route) {
    var b = brand();
    var html = '<aside class="sider" aria-label="主菜单"><div class="logo" title="global-logo：读 useBrandingStore（logo_url / name）">' + logoHtml() + '<span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">' + esc(b.name) + '</span></div><nav><ul class="menu">';
    var lastG = null;
    ROUTES.forEach(function (r) {
      if (r.hide) return;
      if (r.roles.length && r.roles.indexOf(state.role) < 0) return;   // 动态菜单：后端按 meta.roles 只下发可见项
      if (r.g !== lastG) { html += '<li class="group">' + esc(GROUPS[r.g][li()]) + '</li>'; lastG = r.g; }
      var active = route && (route.key === r.key || route.parent === r.key);
      var extra = r.key === 'reviews' ? '<span class="badge">5</span>' : (r.key === 'host-bindings' ? '<span class="badge info">' + (state.role === HA ? 1 : 2) + '</span>' : '');
      html += '<li><a href="' + r.file + '"' + (active ? ' class="active" aria-current="page"' : '') + '>' + icon(r.icon) + '<span>' + esc(r.t[li()]) + '</span>' + extra + '</a></li>';
    });
    html += '</ul></nav></aside>';
    return h(html);
  }

  function renderHeader(route) {
    var b = brand();
    var crumb = esc(b.name);
    if (route) {
      var parent = route.parent ? ROUTES.filter(function (r) { return r.key === route.parent; })[0] : null;
      crumb += parent ? ' / <a href="' + parent.file + '">' + esc(parent.t[li()]) + '</a>' : '';
      crumb += ' / <b>' + esc(route.t[li()]) + '</b>';
    }
    var lOpts = LOCALES.filter(function (l) { return b.locales.indexOf(l) >= 0; }).map(function (l) { return '<option value="' + l + '"' + (l === state.locale ? ' selected' : '') + '>' + LOCALE_LABEL[l] + '</option>'; }).join('');
    var u = me();
    return h('<header class="header">' +
      '<button class="icon-btn hamburger" id="owl-burger" aria-label="展开菜单">' + icon('burger') + '</button>' +
      '<div class="crumb">' + crumb + '</div><div class="spacer"></div>' +
      '<span class="domain-chip" title="当前访问域名；品牌来自 public.tenant_branding.get?domain=（§10）。租户管理平台不提供租户切换（架构 J）">' + esc(b.domain) + '</span>' +
      '<span class="tag plain primary" title="套餐（tenant_plan）">' + esc(HEADER_I18N.plan[li()]) + ' · ' + esc(b.plan) + '</span>' +
      '<div class="ctl"><select id="owl-locale" aria-label="语言切换" title="可选项受品牌 locales[] 限制（§10.3）">' + lOpts + '</select></div>' +
      '<button class="icon-btn" id="owl-stepup" title="MFA step-up 状态（authn-authz §7 敏感动作需 5 分钟内重新 TOTP）"><span class="tag plain" id="owl-stepup-tag">step-up</span></button>' +
      '<button class="icon-btn" id="owl-inbox" aria-label="' + esc(HEADER_I18N.inbox[li()]) + '" title="站内信 tenant.inbox.list（60 s 轮询 unread=true）">' + icon('bell') + '<span class="dot" id="owl-inbox-dot"></span></button>' +
      '<div class="ctl" title="会话：access 1h / 空闲 2h / 绝对 12h / 并发 5（authn-authz §7）"><span class="avatar">' + esc(u.name.slice(0, 1)) + '</span><span class="lbl">' + esc(u.name) + ' · ' + esc(u.label) + '</span>' +
      '<a class="btn text sm" href="login.html" title="auth.logout 吊销 auth_refresh_sessions 后 resetStore()">' + esc(HEADER_I18N.logout[li()]) + '</a></div>' +
      '</header>');
  }

  function buildLayout() {
    var page = document.getElementById('page');
    if (!page) return;
    var route = currentRoute();
    var blank = document.body.getAttribute('data-layout') === 'blank';
    var b = brand();
    document.title = (route ? route.t[li()] + ' · ' : (document.body.getAttribute('data-title') ? document.body.getAttribute('data-title') + ' · ' : '')) + b.name;   // §10.2 document.title = name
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
    // 附加条件：仅 TenantOwner（permissions.json conditions，如“授予 tenant_admin 仅 TenantOwner”“review_mode_override 仅 TenantOwner”）
    $all('[data-owner-only]', root).forEach(function (el) {
      if (state.role !== OW && !el.disabled) {
        el.disabled = true; el.classList.add('is-disabled');
        el.title = el.getAttribute('data-owner-only') || '仅 TenantOwner';
      }
    });
    // 附加条件：TenantHostAdmin 只见 host_app_admin 授予的宿主（permissions.json conditions；authn-authz §5 第 5 步）
    $all('[data-host-scope] [data-host]', root).forEach(function (row) {
      row.hidden = state.role === HA && (me().hosts || []).indexOf(row.getAttribute('data-host')) < 0;
    });
    $all('[data-host-note]', root).forEach(function (el) { el.hidden = state.role !== HA; });
    // 本人提交 / 本人发起等附加条件
    $all('[data-self]', root).forEach(function (el) {
      var who = el.getAttribute('data-self');
      if (who === '@me' || who === me().user) {
        el.disabled = true;
        el.title = el.getAttribute('data-self-reason') || '本人，不能操作';
        el.classList.add('is-disabled');
      }
    });
    $all('[data-me-name]', root).forEach(function (el) { el.textContent = me().name; });
    $all('[data-me-user]', root).forEach(function (el) { el.textContent = me().user; });
    $all('[data-me-role]', root).forEach(function (el) { el.textContent = state.role; });
    $all('[data-brand-name]', root).forEach(function (el) { el.textContent = brand().name; });
    $all('[data-brand-domain]', root).forEach(function (el) { el.textContent = brand().domain; });
    if (state.view === 'offline') $all('[data-perm]', root).forEach(function (el) { el.disabled = true; el.title = '离线：所有写操作已禁用（§11 offline）'; });
    document.dispatchEvent(new CustomEvent('owl:render', { detail: { role: state.role, user: me().user, name: me().name } }));
  }

  /** 路由守卫：meta.roles 不满足 → 403（[搬: views/_builtin/403]，附所需角色说明）；品牌 1300 → 域名未绑定 */
  function applyRouteGuard() {
    var route = currentRoute();
    var page = document.getElementById('page');
    if (!route || !page) return;
    var guard = $('#owl-403');
    var b = brand();
    var denied = (route.roles.length && route.roles.indexOf(state.role) < 0) || state.view === 'forbidden';
    if (b.unbound && route.key !== 'login') {
      if (!guard) { guard = h('<section id="owl-403" class="card"></section>'); page.parentNode.insertBefore(guard, page); }
      guard.innerHTML = '<div class="state-box"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18"/></svg>' +
        '<h4>域名未绑定租户</h4><p><code>public.tenant_branding.get?domain=' + esc(b.domain) + '</code> 返回 <code>1300 TenantNotFound</code>（consoles §10.4），显示 404 风格页，不进入登录。</p><a class="btn" href="404.html?reason=domain">查看完整 404 页</a></div>';
      guard.hidden = false; page.hidden = true; return;
    }
    if (denied) {
      if (!guard) {
        guard = h('<section id="owl-403" class="card"></section>');
        page.parentNode.insertBefore(guard, page);
      }
      var need = route.roles.length ? route.roles.join('、') : '（该面任意登录角色）';
      guard.innerHTML = '<div class="state-box"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><circle cx="12" cy="12" r="9"/><path d="M5.6 5.6l12.8 12.8"/></svg>' +
        '<h4>403 无权访问</h4><p>' + (state.view === 'forbidden' && !(route.roles.length && route.roles.indexOf(state.role) < 0) ? '模拟服务端返回 <code>1103 PermissionDenied</code>（<code>error.permission.denied</code>）。' : '路由 <code>' + route.key + '</code> 的 <code>meta.roles</code> = ' + esc(need) + '；当前角色 <b>' + state.role + '</b>。') + '</p>' +
        '<a class="btn primary" href="home.html">返回看板</a></div>';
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
      if (brand().failed) banners.appendChild(h('<div class="banner brand" role="status">品牌加载失败（<code>public.tenant_branding.get</code> 重试 3 次）：已使用平台默认品牌，不影响登录与使用（consoles §10.1）。</div>'));
    }
    $all('[data-region]').forEach(function (reg) {
      var old = reg.querySelector(':scope > .owl-state');
      if (old) old.remove();
      $all(':scope > *', reg).forEach(function (c) { if (c.hasAttribute('data-owl-hid')) { c.hidden = false; c.removeAttribute('data-owl-hid'); } });
      reg.removeAttribute('aria-busy');
      reg.classList.remove('stale');
      var hideKids = function () { $all(':scope > *:not(.card-title):not(.owl-state):not(.filters)', reg).forEach(function (c) { if (!c.hidden) { c.hidden = true; c.setAttribute('data-owl-hid', ''); } }); };
      var box = null;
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
        box = h('<div class="owl-state state-box">' + EMPTY_SVG + '<h4>没有符合条件的结果</h4><p>当前条件：关键字 = <code>会员</code>，状态 = <code>pending</code></p><button class="btn" onclick="Owl.setView(\'normal\')">清除筛选</button></div>');
      } else if (v === 'error-retry') {
        reg.classList.add('stale');
        box = h('<div class="owl-state alert warning" role="alert"><div class="grow"><span class="t">1003 ServiceUnavailable</span>依赖暂不可用（<code>error.service.unavailable</code>），以下为上次数据（stale）。SDK 已按 R2 退避重试 3 次。<br><span class="small">request_id: <code>' + reqId() + '</code></span></div><button class="btn sm" onclick="Owl.setView(\'normal\')">重试</button></div>');
      } else if (v === 'error-fatal') {
        hideKids();
        box = h('<div class="owl-state alert danger" role="alert"><div class="grow"><span class="t">1301 TenantSuspended</span>租户已被平台封禁（<code>error.tenant.suspended</code>）。该码属于 <code>VITE_SERVICE_MODAL_LOGOUT_CODES</code>：真实产品会弹窗后 <code>resetStore()</code> 登出（consoles §2）。<br><span class="small">request_id: <code>' + reqId() + '</code></span></div></div>');
      } else if (v === 'conflict') {
        if (!reg.hasAttribute('data-form')) return;
        box = h('<div class="owl-state alert warning" role="alert"><div class="grow"><span class="t">3901 RevisionConflict</span>已被他人修改（<code>details.current_revision = 14</code>，你的 <code>expected_revision = 13</code>）。表单已保留你的输入。</div><button class="btn sm" onclick="Owl.toast(\'已刷新最新数据并重新填充 expected_revision=14\',\'success\');Owl.setView(\'normal\')">查看最新</button></div>');
      } else if (v === 'rate-limited') {
        box = h('<div class="owl-state alert warning" role="alert"><div class="grow"><span class="t">1005 RateLimited</span>请求过于频繁，<b data-countdown-sec="30"></b> 后可重试（读取 <code>Retry-After</code>；租户 <code>rate_limit_rpm</code>）。期间写操作按钮禁用。</div></div>');
        $all('[data-perm]', reg).forEach(function (b) { b.disabled = true; });
      } else if (v === 'quota') {
        box = h('<div class="owl-state alert warning" role="alert"><div class="grow"><span class="t">1304 TenantQuotaExceeded</span><code>details.quota = {name: "max_host_apps", limit: 5, used: 5}</code>（标准版）。<a href="usage.html">查看配额用量</a></div></div>');
      }
      if (box) {
        var first = reg.firstElementChild;
        if (first && first.classList.contains('card-title')) first.insertAdjacentElement('afterend', box); else reg.insertBefore(box, reg.firstChild);
        applyGates(box);
      }
    });
    startCountdowns();
  }

  /* ======================= 交互组件 ======================= */

  function toast(msg, type) {
    var zone = $('#owl-toast') || document.body.appendChild(h('<div class="toast-zone" id="owl-toast" aria-live="polite"></div>'));
    var t = h('<div class="toast ' + (type || '') + '"></div>');
    t.innerHTML = msg;
    zone.appendChild(t);
    setTimeout(function () { t.remove(); }, 4200);
  }

  /** 弹窗：opts {title, html, wide, actions:[{text, cls, perm, onClick(close, el, btn)}], closable} */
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
      if (a.id) b.id = a.id;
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
    var prevFocus = document.activeElement;
    function close() { mask.remove(); d.remove(); if (prevFocus && prevFocus.focus) prevFocus.focus(); }
    mask.addEventListener('click', close);
    $('.close', d).addEventListener('click', close);
    d.addEventListener('keydown', function (e) { if (e.key === 'Escape') close(); });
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
    $('.close', d).focus();
    return { el: d, close: close };
  }

  /** 页签：[data-tabs] 内 button[data-tab]；同一 [data-tabs-root] 下的 [data-panel]；data-sync-url 时同步 ?tab= */
  function initTabs() {
    $all('[data-tabs]').forEach(function (tabs) {
      var root = tabs.closest('[data-tabs-root]') || document;
      var btns = $all('button[data-tab]', tabs);
      var sel = null;
      function show(name) {
        btns.forEach(function (b) { var on = b.getAttribute('data-tab') === name; b.classList.toggle('active', on); b.setAttribute('aria-selected', on ? 'true' : 'false'); });
        $all('[data-panel]', root).forEach(function (p) { if ((p.closest('[data-tabs-root]') || document) === root) p.classList.toggle('active', p.getAttribute('data-panel') === name); });
        if (sel) sel.value = name;
        if (tabs.hasAttribute('data-sync-url')) { try { var u = new URL(location.href); u.searchParams.set('tab', name); history.replaceState(null, '', u.toString()); } catch (e) { /* file:// 某些浏览器不允许 */ } }
        document.dispatchEvent(new CustomEvent('owl:tab', { detail: { tab: name } }));
      }
      tabs.setAttribute('role', 'tablist');
      if (tabs.classList.contains('collapsible')) {
        sel = h('<select class="tabs-select" aria-label="切换页签"></select>');
        btns.forEach(function (b) { var o = document.createElement('option'); o.value = b.getAttribute('data-tab'); o.textContent = b.textContent; sel.appendChild(o); });
        sel.addEventListener('change', function () { show(sel.value); });
        tabs.parentNode.insertBefore(sel, tabs.nextSibling);
      }
      btns.forEach(function (b) { b.setAttribute('role', 'tab'); b.addEventListener('click', function () { show(b.getAttribute('data-tab')); }); });
      var visibleBtns = btns.filter(function (b) { return !b.hidden; });
      var wanted = (tabs.hasAttribute('data-sync-url') && qs('tab')) || null;
      var pick = visibleBtns.filter(function (b) { return b.getAttribute('data-tab') === wanted; })[0] || visibleBtns[0] || btns[0];
      if (pick) show(pick.getAttribute('data-tab'));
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

  function openInbox() {
    var items = INBOX.map(function (it) {
      var read = state.inboxRead.indexOf(it.id) >= 0;
      return '<li class="row between" style="padding:10px 0;border-bottom:1px solid var(--border)"><div style="flex:1;min-width:0"><div>' + (read ? '' : '<span class="badge" style="min-width:8px;height:8px;padding:0;margin-right:6px"></span>') + '<a href="' + it.link + '" data-inbox-id="' + it.id + '">' + esc(it.title) + '</a></div><div class="small muted"><code>notify.' + it.kind + '</code> · ' + it.at + '</div></div></li>';
    }).join('');
    var d = drawer({
      title: '站内信（tenant.inbox.list）',
      html: '<p class="small muted">60 s 轮询 <code>tenant.inbox.list?unread=true</code>；点击单条调 <code>tenant.inbox.mark_read{ids:[id]}</code> 并跳转 link。对本面全部登录角色可见（recipient = 本人）。链接目标若不在当前角色的菜单内，打开后显示 403。</p><ul style="list-style:none;padding:0;margin:0">' + items + '</ul>',
      actions: [{ text: '全部已读', cls: 'primary', onClick: function (close) { state.inboxRead = INBOX.map(function (i) { return i.id; }); store.set('inboxRead', state.inboxRead); refreshInboxDot(); toast('已调用 <code>tenant.inbox.mark_read{all:true}</code>，未读数 0', 'success'); close(); } }]
    });
    $all('[data-inbox-id]', d.el).forEach(function (a) { a.addEventListener('click', function () { var id = +a.getAttribute('data-inbox-id'); if (state.inboxRead.indexOf(id) < 0) state.inboxRead.push(id); store.set('inboxRead', state.inboxRead); }); });
  }
  function refreshInboxDot() {
    var dot = $('#owl-inbox-dot'); if (!dot) return;
    var n = INBOX.filter(function (i) { return state.inboxRead.indexOf(i.id) < 0; }).length;
    dot.textContent = n; dot.hidden = n === 0;
  }

  /* ======================= 6. 写操作流程 ======================= */

  function needsStepUp(code, el) {
    var o = el && el.getAttribute('data-stepup');
    if (o === '1') return true;
    if (o === '0') return false;
    return STEP_UP.indexOf(code) >= 0;
  }

  /** MFA step-up：authn-authz §7；5 分钟内已验证则直接继续 */
  function stepUp(code, then) {
    if (state.stepUpUntil > Date.now()) { then(); return; }
    var chl = uuid7ish('chl_');
    var m = modal({
      title: 'MFA step-up 验证',
      html: '<div class="alert info"><div class="grow">服务端返回 <code>1104 MfaRequired</code>（<code>details.challenge_id = ' + chl + '</code>）：<code>' + esc(code) + '</code> 属于 step-up 敏感动作，需在 5 分钟内重新输入 TOTP。</div></div>' +
        '<div class="field"><label>身份验证器中的 6 位动态码</label><div class="totp" id="owl-totp">' + '<input inputmode="numeric" maxlength="1" aria-label="动态码第1位"><input inputmode="numeric" maxlength="1" aria-label="动态码第2位"><input inputmode="numeric" maxlength="1" aria-label="动态码第3位"><input inputmode="numeric" maxlength="1" aria-label="动态码第4位"><input inputmode="numeric" maxlength="1" aria-label="动态码第5位"><input inputmode="numeric" maxlength="1" aria-label="动态码第6位">' + '</div><div class="err" id="owl-totp-err"></div><div class="help">原型：输入任意 6 位数字通过；输入 <code>000000</code> 模拟验证码错误。</div></div>',
      actions: [{ text: '取消', onClick: function (c) { c(); } }, {
        text: '验证并继续', cls: 'primary', onClick: function (close, el) {
          var v = $all('#owl-totp input', el).map(function (i) { return i.value; }).join('');
          if (!/^\d{6}$/.test(v)) { $('#owl-totp-err', el).textContent = '请输入 6 位数字'; return; }
          if (v === '000000') { $('#owl-totp-err', el).innerHTML = '动态码不正确，请重试（challenge 仍有效；错误码未定义，见 README T-46）'; return; }
          state.stepUpUntil = Date.now() + 5 * 60000; store.set('stepUpUntil', state.stepUpUntil);
          close(); toast('step-up 通过，5 分钟内的敏感动作无需再次验证', 'success'); then();
        }
      }]
    });
    var ins = $all('#owl-totp input', m.el);
    ins.forEach(function (inp, i) { inp.addEventListener('input', function () { if (inp.value && ins[i + 1]) ins[i + 1].focus(); }); });
  }

  /** 模拟服务端响应：返回 {ok:true} | {pending:true, id} | {code} */
  function simulate(code, needApproval) {
    var n = state.next;
    state.next = 'ok';
    var sel = $('#owl-next'); if (sel) sel.value = 'ok';
    if (n === 'ok') return needApproval ? { pending: true, id: uuid7ish('apv_') } : { ok: true };
    return { code: n };
  }

  var ERR = {
    '3901': ['RevisionConflict', 'error.request.revision', '已被他人修改（details.current_revision = 14）。表单已保留输入，点击「查看最新」后重新填充 expected_revision。'],
    '1103': ['PermissionDenied', 'error.permission.denied', 'Casbin 或资源归属拒绝（服务端门禁仍生效，J09）。'],
    '1005': ['RateLimited', 'error.rate_limited', '请求过于频繁，Retry-After 30 s；SDK 退避 3 次后抛出。'],
    '1003': ['ServiceUnavailable', 'error.service.unavailable', '依赖不可用（DB / Redis / S3）。可重试，同一 request_id 复用。'],
    '1001': ['InvalidParams', 'error.params.invalid', 'details.fields[] 已回填到表单项。'],
    '3103': ['VersionStateInvalid', 'error.version.state', '状态守卫拒绝：details{from, action}。'],
    '1304': ['TenantQuotaExceeded', 'error.tenant.quota_exceeded', 'details.quota{name, limit, used}；可到「配额用量」查看。'],
    '3202': ['ReviewerConflict', 'error.review.reviewer_conflict', '不能审核本人提交的版本。'],
    '3204': ['ReviewNotClaimed', 'error.review.not_claimed', '未领取（或已被自动释放）不能裁决，请先领取。'],
    '3201': ['ReviewAlreadyDecided', 'error.review.decided', '该审核单已被裁决，页面将刷新为只读。']
  };
  function errHtml(code) {
    var e = ERR[code] || ['Error', 'error.general', ''];
    return '<div class="alert ' + (code === '1005' || code === '1003' || code === '3901' || code === '1304' ? 'warning' : 'danger') + ' mt-12" role="alert"><div class="grow"><span class="t">' + code + ' ' + e[0] + '</span>' + esc(e[2]) + '<br><span class="small">i18n key <code>' + e[1] + '</code> · request_id <code>' + reqId() + '</code></span>' +
      (code === '3901' ? '<div class="mt-8"><button class="btn sm" type="button" onclick="this.closest(\'.alert\').remove();Owl.toast(\'已拉取最新 revision=14 并保留你的输入\',\'success\')">查看最新</button></div>' : '') +
      (code === '1005' ? '<div class="mt-8">可重试倒计时：<b data-countdown-sec="30"></b></div>' : '') + '</div></div>';
  }

  /** SecretRevealModal：maskClosable=false，复制并勾选“我已保存”后才能关闭（§11 secret-reveal） */
  function secretReveal(title, pairs) {
    var rows = pairs.map(function (p) { return '<div class="field"><label>' + esc(p[0]) + '</label><div class="row"><input type="text" readonly value="' + esc(p[1]) + '" style="flex:1;font-family:var(--mono)"><button class="btn sm" type="button" data-copy>复制</button></div></div>'; }).join('');
    var m = modal({
      title: title, closable: false,
      html: '<div class="alert warning"><div class="grow"><span class="t">仅显示一次</span>关闭后任何读取接口都不再返回 secret（AC-HOST-02）。请立即复制保存到宿主 App 的服务端配置。</div></div>' + rows +
        '<label class="check mt-12"><input type="checkbox" id="owl-saved"> 我已保存 secret</label>',
      actions: [{ text: '关闭', cls: 'primary', id: 'owl-secret-close', onClick: function (close, el) { if (!$('#owl-saved', el).checked) { toast('请先复制并勾选「我已保存」', 'warning'); return; } close(); } }]
    });
    $all('[data-copy]', m.el).forEach(function (b) { b.addEventListener('click', function () { var i = b.previousElementSibling; i.select(); try { document.execCommand('copy'); } catch (e) { /* 忽略 */ } toast('已复制', 'success'); }); });
  }

  /**
   * Owl.act(el)：所有写按钮的统一入口。读取 data-*：
   *   data-perm（方法 ID，必填）、data-title、data-target（对象 ref）、data-form（<template> 选择器）
   *   data-reason="required|optional"、data-reason-min（默认 5）、data-confirm-name（输入此文本二次确认）
   *   data-approval="1"（服务端返回 3902 待平台审批）、data-stepup="1|0"、data-secret="label1=value1|label2=value2"
   *   data-ok（成功 toast 文案）、data-desc（确认说明 HTML）
   */
  function act(el) {
    var code = el.getAttribute('data-perm');
    if (!hasAuth(code)) { toast('前端门控：' + esc(gateReason(code)), 'warning'); return; }
    var needApproval = el.getAttribute('data-approval') === '1';
    var title = el.getAttribute('data-title') || el.textContent.trim();
    var target = el.getAttribute('data-target') || '';
    var reasonMode = el.getAttribute('data-reason');
    var reasonMin = parseInt(el.getAttribute('data-reason-min') || '5', 10);
    var confirmName = el.getAttribute('data-confirm-name');
    var formSel = el.getAttribute('data-form');
    var desc = el.getAttribute('data-desc') || '';
    var danger = el.hasAttribute('data-danger') || el.classList.contains('danger');
    var su = needsStepUp(code, el);
    var html = '<div class="steps"><span class="on">1 填写 / 确认</span>' + (su ? '<span>2 MFA step-up</span><span>3 结果</span>' : '<span>2 结果</span>') + '</div>';
    html += '<p class="small muted mb-8">调用 <code>' + esc(code) + '</code>' + (target ? '，对象 <code>' + esc(target) + '</code>' : '') + '。SDK 自动生成 <code>request_id</code>（UUID v7，重试复用）。</p>';
    if (desc) html += '<div class="mb-12">' + desc + '</div>';
    if (needApproval) html += '<div class="alert info"><div class="grow"><span class="t">需平台双人审批</span>提交后生成平台审批单（<code>approval</code>），动作不会立即执行；由平台运营的两名具备审批角色者处理（state-machines §5 / §8）。' + (el.getAttribute('data-approval-src') ? '<br><span class="small">依据：' + esc(el.getAttribute('data-approval-src')) + '</span>' : '') + '</div></div>';
    if (formSel) { var tpl = $(formSel); if (tpl) html += '<form class="form" onsubmit="return false">' + tpl.innerHTML + '</form>'; }
    if (reasonMode) html += '<div class="field mt-12"><label>' + (reasonMode === 'required' ? '<span class="req">*</span>' : '') + '原因' + (reasonMode === 'required' ? '（必填，≥ ' + reasonMin + ' 字 ≤ 500 字，写入审计 reason）' : '（可选）') + '</label><textarea data-owl-reason maxlength="500" placeholder="例如：违反《星河零售小程序运营规范》第 4.2 条"></textarea><div class="err" data-owl-reason-err></div></div>';
    if (confirmName) html += '<div class="field mt-12"><label><span class="req">*</span>请输入 <b>' + esc(confirmName) + '</b> 以确认</label><input type="text" data-owl-confirm autocomplete="off"><div class="err" data-owl-confirm-err></div></div>';
    html += '<div data-owl-result></div>';
    var m = modal({
      title: title, wide: !!formSel,
      html: html,
      actions: [{ text: '取消', onClick: function (c) { c(); } }, {
        text: needApproval ? '提交申请' : (danger ? '确认执行' : '提交'), cls: danger ? 'danger solid' : 'primary',
        onClick: function (close, mel, btn) {
          var bad = false;
          $all('[required]', mel).forEach(function (f) { var empty = f.type === 'checkbox' ? !f.checked : !String(f.value).trim(); f.classList.toggle('invalid', empty); if (empty) bad = true; });
          var r = $('[data-owl-reason]', mel);
          if (r && reasonMode === 'required') { var len = r.value.trim().length; if (len < reasonMin) { $('[data-owl-reason-err]', mel).textContent = '原因至少 ' + reasonMin + ' 个字'; bad = true; } else $('[data-owl-reason-err]', mel).textContent = ''; }
          var c = $('[data-owl-confirm]', mel);
          if (c && c.value.trim() !== confirmName) { $('[data-owl-confirm-err]', mel).textContent = '输入不一致'; bad = true; }
          if (bad) return;
          var steps = $all('.steps span', mel);
          steps[0].className = 'done'; steps[1].className = 'on';
          btn.disabled = true; btn.textContent = '提交中…';
          var go = function () {
            steps.forEach(function (s, i) { if (i < steps.length - 1) s.className = 'done'; });
            steps[steps.length - 1].className = 'on';
            var res = simulate(code, needApproval);
            var box = $('[data-owl-result]', mel);
            if (res.ok) {
              close();
              toast((el.getAttribute('data-ok') || '操作成功') + '（<code>' + esc(code) + '</code> → code 0）', 'success');
              var sec = el.getAttribute('data-secret');
              if (sec) secretReveal(el.getAttribute('data-secret-title') || '一次性密钥', sec.split('|').map(function (kv) { var i = kv.indexOf('='); return [kv.slice(0, i), kv.slice(i + 1).replace('{rand}', Math.random().toString(36).slice(2, 12) + Math.random().toString(36).slice(2, 12))]; }));
              runHook(code, el, { reason: r && r.value, form: mel });
            } else if (res.pending) {
              close();
              modal({
                title: '已登记，待平台审批',
                html: '<div class="result"><svg class="icon" viewBox="0 0 24 24" fill="none" stroke="#2080f0" stroke-width="1.6"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg><h4>3902 SecondApprovalRequired（HTTP 202）</h4>' +
                  '<p><code>approval_id = ' + res.id + '</code></p><p>动作 <code>' + esc(code) + '</code> 尚未执行，状态 <span class="tag info">pending</span>，有效期 24h。</p>' +
                  '<div class="gap-note"><b>T-38：</b>catalog 只写「→ 生成 approval」，没有规定返回 3902 还是 200；租户面也没有任何读取审批状态的方法，提交后租户无法在控制台跟踪进度（只能等站内信 / 邮件）。</div></div>',
                actions: [{ text: '知道了', cls: 'primary', onClick: function (c2) { c2(); } }]
              });
              runHook(code + ':pending', el, { approval_id: res.id });
            } else {
              btn.disabled = false; btn.textContent = '重新提交';
              steps[steps.length - 1].className = '';
              box.innerHTML = errHtml(res.code);
              if (res.code === '1001') $all('input,textarea,select', mel).slice(0, 1).forEach(function (f) { f.classList.add('invalid'); });
              startCountdowns();
              runHook(code + ':error', el, { code: res.code });
            }
          };
          if (su) stepUp(code, go); else go();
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
    var role = $('#owl-role'); if (role) role.addEventListener('change', function () { state.role = role.value; store.set('role', state.role); var u = new URL(location.href); u.searchParams.delete('role'); location.href = u.toString(); });
    var view = $('#owl-view'); if (view) view.addEventListener('change', function () { setView(view.value); });
    var next = $('#owl-next'); if (next) next.addEventListener('change', function () { state.next = next.value; toast('下一次写操作将返回 <code>' + esc(next.options[next.selectedIndex].text) + '</code>', 'warning'); });
    var br = $('#owl-brand'); if (br) br.addEventListener('change', function () { state.brand = br.value; store.set('brand', state.brand); var u = new URL(location.href); u.searchParams.delete('brand'); location.href = u.toString(); });
    var ann = $('#owl-annotate'); if (ann) ann.addEventListener('change', function () { state.annotate = ann.checked; store.set('annotate', state.annotate); document.body.classList.toggle('hide-notes', !state.annotate); applyGates(); });
    var loc = $('#owl-locale'); if (loc) loc.addEventListener('change', function () { state.locale = loc.value; store.set('locale', state.locale); location.reload(); });
    var sb = $('#owl-stepup'); if (sb) sb.addEventListener('click', function () {
      if (state.stepUpUntil > Date.now()) { state.stepUpUntil = 0; store.set('stepUpUntil', 0); toast('原型：已让 step-up 立即过期，下次敏感动作会要求 TOTP', 'warning'); }
      else toast('step-up 尚未验证：首次敏感动作时弹出 TOTP（1104）', 'warning');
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
    ROLES: ROLES, ROUTES: ROUTES, BRANDS: BRANDS,
    hasAuth: hasAuth, gateReason: gateReason, icon: icon, toast: toast, modal: modal, drawer: drawer, act: act, setView: setView, esc: esc,
    errHtml: errHtml, secretReveal: secretReveal, contrast: contrast, onColor: onColor, logoHtml: logoHtml,
    me: function () { return { role: state.role, user: me().user, name: me().name, label: me().label, hosts: me().hosts }; },
    brand: function () { return brand(); },
    locale: function () { return state.locale; },
    stepUp: stepUp, needsStepUp: needsStepUp, simulate: function (code) { return simulate(code, false); },
    on: function (key, fn) { (HOOKS[key] = HOOKS[key] || []).push(fn); },
    regate: function (root) { applyGates(root); startCountdowns(); }
  };

  applyBranding();
  document.addEventListener('DOMContentLoaded', function () {
    buildLayout();
    bindGlobal();
    applyRouteGuard();
    applyView();
    applyGates();
    initTabs();
    refreshInboxDot();
    startCountdowns();
    if (!state.annotate) document.body.classList.add('hide-notes');
  });
})();
