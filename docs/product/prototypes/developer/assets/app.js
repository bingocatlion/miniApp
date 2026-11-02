/**
 * Owl 开发者平台 · 原型交互脚本（无依赖，file:// 可用）
 *
 * 提供：
 *  1. 角色视角（owner/admin/editor/viewer）→ 按 permissions.json 的方法最低角色门控按钮与页签
 *     规则（consoles.md §5.2）：mutation 默认 v-if 隐藏；危险动作「禁用不隐藏」并给出 title 原因；
 *     读方法不在 buttons[] 中的 tab / 卡片隐藏（§6 读权限门控），直达页面显示 403。
 *  2. 状态切换（consoles.md §11）：loading / empty / no-results / error(可重试/不可重试) / 403 / 404 /
 *     conflict(3901) / quota(1304) / rate-limited(1005) / offline。
 *  3. 语言切换（§9，演示菜单与顶栏词条，页面正文保持中文）。
 *  4. 弹窗 / 抽屉 / 页签 / 表单校验 / 模拟服务端错误码 / SecretRevealModal / MFA step-up。
 * 所有 localStorage 读写包 try/catch，不可用时退回默认值。
 */
(function () {
  'use strict';

  /* ===================== 1. 角色与权限 ===================== */

  /** 组织内角色顺序（catalog 头部：Viewer < Editor < Admin < Owner） */
  var ROLE_ORDER = { viewer: 0, editor: 1, admin: 2, owner: 3 };
  /** 角色规范名（架构文档 E 节） */
  var ROLE_NAME = { owner: 'DeveloperOwner', admin: 'DeveloperAdmin', editor: 'DeveloperEditor', viewer: 'DeveloperViewer' };
  var ROLE_LABEL = { owner: '所有者', admin: '管理员', editor: '开发者', viewer: '只读成员' };

  /**
   * 方法 ID → 最低组织角色。来源 docs/product/permissions.json（catalogVersion 6bc8c742）。
   * 'account' = 任意登录开发者（DeveloperAccount），不受组织角色限制。
   */
  var PERM = {
    // Viewer+
    'dev.orgs.list': 'viewer', 'dev.orgs.get': 'viewer', 'dev.apps.list': 'viewer', 'dev.apps.get': 'viewer',
    'dev.versions.list': 'viewer', 'dev.versions.get': 'viewer', 'dev.reviews.get': 'viewer',
    'dev.releases.list': 'viewer', 'dev.analytics.query': 'viewer', 'dev.search': 'viewer',
    // Editor+
    'dev.apps.create': 'editor', 'dev.apps.update': 'editor', 'dev.apps.i18n.put': 'editor',
    'dev.apps.capabilities.request': 'editor', 'dev.versions.upload': 'editor', 'dev.versions.download': 'editor',
    'dev.versions.submit_review': 'editor', 'dev.versions.withdraw': 'editor',
    'dev.versions.upload_sessions.create': 'editor', 'dev.versions.upload_sessions.complete': 'editor',
    'dev.versions.upload_sessions.abort': 'editor',
    // Admin+
    'dev.orgs.update': 'admin', 'dev.members.list': 'admin', 'dev.members.invite': 'admin',
    'dev.members.change_role': 'admin', 'dev.members.remove': 'admin', 'dev.apps.secret.rotate': 'admin',
    'dev.apps.host_bindings.request': 'admin', 'dev.apps.host_bindings.list': 'admin',
    'dev.releases.create': 'admin', 'dev.releases.rollout': 'admin', 'dev.releases.rollback': 'admin',
    'dev.apps.delist': 'admin', 'dev.apps.relist': 'admin', 'dev.oauth_client.get': 'admin',
    'dev.oauth_client.update': 'admin', 'dev.oauth_client.secret.rotate': 'admin', 'dev.oauth_client.webhook.test': 'admin',
    'dev.webhooks.deliveries.list': 'admin', 'dev.webhooks.deliveries.redeliver': 'admin',
    'dev.authorizations.stats': 'admin', 'dev.authorizations.list': 'admin', 'dev.files.list': 'admin',
    'dev.files.delete': 'admin', 'dev.usage.get': 'admin',
    // Owner
    'dev.orgs.transfer_ownership': 'owner', 'dev.orgs.delete': 'owner', 'dev.apps.delete': 'owner',
    // 任意登录（DeveloperAccount）
    'dev.orgs.create': 'account', 'dev.invites.accept': 'account', 'dev.inbox.list': 'account', 'dev.inbox.mark_read': 'account',
    'auth.password.change': 'account', 'auth.mfa.enroll': 'account', 'auth.mfa.verify': 'account', 'auth.mfa.disable': 'account'
  };

  /** 危险动作：禁用不隐藏 + title 原因（consoles.md §5.2：删除、吊销、封禁、强制下架、回滚、轮换密钥） */
  var DANGER = {
    'dev.apps.delete': 1, 'dev.orgs.delete': 1, 'dev.members.remove': 1, 'dev.files.delete': 1,
    'dev.releases.rollback': 1, 'dev.apps.secret.rotate': 1, 'dev.oauth_client.secret.rotate': 1
  };
  /** 原型选择：dev.releases.create 按 AC-REL-10「按钮禁用」处理（与 §5.2 v-if 规则冲突，见 README 差异清单） */
  DANGER['dev.releases.create'] = 1;

  var store = {
    get: function (k, d) { try { var v = window.localStorage.getItem('owl.proto.' + k); return v == null ? d : v; } catch (e) { return d; } },
    set: function (k, v) { try { window.localStorage.setItem('owl.proto.' + k, v); } catch (e) { /* 忽略：隐私模式 */ } }
  };

  var role = store.get('role', 'owner');
  if (!(role in ROLE_ORDER)) role = 'owner';

  /** 判断当前角色能否调用方法 */
  function can(code) {
    var min = PERM[code];
    if (!min) return true;               // 未登记的码不门控（如 auth.*）
    if (min === 'account') return true;
    return ROLE_ORDER[role] >= ROLE_ORDER[min];
  }
  /** 生成门控原因：需要 X（当前 Y） */
  function gateReason(code) {
    var min = PERM[code];
    var need = min === 'owner' ? 'DeveloperOwner' : min === 'admin' ? 'DeveloperAdmin 或 DeveloperOwner' : 'DeveloperEditor 及以上';
    return '需要 ' + need + '（当前 ' + ROLE_NAME[role] + '）· ' + code;
  }

  /** 应用按钮 / 区块门控 */
  function applyGates(root) {
    root = root || document;
    each(root.querySelectorAll('[data-perm]'), function (el) {
      var code = el.getAttribute('data-perm');
      var ok = can(code);
      var mode = el.getAttribute('data-gate') || (DANGER[code] ? 'disable' : 'hide');
      el.classList.remove('gated-hidden');
      if (ok) {
        if (el.dataset.gatedDisabled) { el.disabled = false; el.removeAttribute('title'); delete el.dataset.gatedDisabled; el.classList.remove('is-disabled'); }
        el.hidden = el.dataset.origHidden === '1';
      } else if (mode === 'disable') {
        el.disabled = true; el.classList.add('is-disabled'); el.dataset.gatedDisabled = '1';
        el.setAttribute('title', gateReason(code));
      } else {
        if (el.dataset.origHidden === undefined) el.dataset.origHidden = el.hidden ? '1' : '0';
        el.hidden = true;
      }
    });
    // 读方法门控：隐藏（不是禁用），避免 1103 弹错
    each(root.querySelectorAll('[data-read]'), function (el) {
      el.hidden = !can(el.getAttribute('data-read'));
    });
    // 子条件：仅某角色及以上可见（如邀请角色 admin 仅 Owner）
    each(root.querySelectorAll('[data-min-role]'), function (el) {
      var ok = ROLE_ORDER[role] >= ROLE_ORDER[el.getAttribute('data-min-role')];
      if (el.tagName === 'OPTION') { el.disabled = !ok; } else { el.hidden = !ok; }
    });
    // 角色说明文本
    each(document.querySelectorAll('[data-role-name]'), function (el) { el.textContent = ROLE_NAME[role]; });
    each(document.querySelectorAll('[data-role-label]'), function (el) { el.textContent = ROLE_LABEL[role]; });
  }

  /** 页面级读门控：body[data-page-read] 不满足 → 403（§11） */
  function applyPageGate() {
    var code = document.body.getAttribute('data-page-read');
    var main = document.getElementById('main');
    if (!main || !code) return;
    if (!main.dataset.orig) main.dataset.orig = '1', main._orig = main.innerHTML;
    if (!can(code)) {
      main.innerHTML = result403(code, '该页签的读方法只对 DeveloperAdmin 及以上开放；菜单与页签已对当前角色隐藏，直接访问 URL 时展示本页。');
    } else if (main._orig && main.dataset.forbidden === '1') {
      main.innerHTML = main._orig;
    }
    main.dataset.forbidden = can(code) ? '0' : '1';
  }

  /* ===================== 2. 错误码（error-codes.md） ===================== */

  var ERR = {
    1000: ['General', 'error.general', '系统繁忙，请稍后再试'],
    1001: ['InvalidParams', 'error.params.invalid', '参数校验失败'],
    1002: ['ResourceNotFound', 'error.resource.not_found', '资源不存在或已失效'],
    1003: ['ServiceUnavailable', 'error.service.unavailable', '服务暂不可用，请重试'],
    1005: ['RateLimited', 'error.rate_limited', '操作过于频繁，请稍后再试'],
    1100: ['AuthFailed', 'error.auth.failed', '用户名或密码错误'],
    1102: ['TokenInvalid', 'error.auth.token_invalid', '登录已失效，请重新登录'],
    1103: ['PermissionDenied', 'error.permission.denied', '无权限执行该操作'],
    1104: ['MfaRequired', 'error.auth.mfa_required', '需要输入动态验证码（TOTP）'],
    1200: ['UserDisabled', 'error.user.disabled', '账号已被停用'],
    1201: ['UserExists', 'error.user.exists', '该邮箱已注册'],
    1202: ['PasswordMismatch', 'error.password.mismatch', '两次输入的密码不一致'],
    1203: ['PasswordWrong', 'error.password.wrong', '原密码错误'],
    1301: ['TenantSuspended', 'error.tenant.suspended', '所属租户已被封禁'],
    1303: ['TenantInactive', 'error.tenant.inactive', '所属租户尚未开通'],
    1304: ['TenantQuotaExceeded', 'error.tenant.quota_exceeded', '超出套餐配额'],
    1601: ['FileTooLarge', 'error.file.too_large', '文件超过系统上限'],
    1602: ['FileTypeNotAllowed', 'error.file.type', '文件类型不允许'],
    1603: ['FileUploadIncomplete', 'error.file.incomplete', '分片未上传完整，可继续续传'],
    3000: ['MiniAppNotFound', 'error.miniapp.not_found', '小程序不存在'],
    3001: ['MiniAppSuspended', 'error.miniapp.suspended', '小程序已被封禁'],
    3002: ['MiniAppNameTaken', 'error.miniapp.name_taken', '同租户下已有同名小程序'],
    3003: ['MiniAppHostNotBound', 'error.miniapp.host_not_bound', '尚无已批准的宿主绑定'],
    3004: ['CapabilityNotDeclared', 'error.miniapp.capability', '声明的能力超出套餐允许范围'],
    3100: ['PackageInvalid', 'error.package.invalid', '包不合法'],
    3101: ['PackageTooLarge', 'error.package.too_large', '包体积超出套餐上限'],
    3102: ['PackageAppIdMismatch', 'error.package.appid_mismatch', '包内 appid 与当前小程序不一致'],
    3103: ['VersionStateInvalid', 'error.version.state', '当前状态不允许该操作'],
    3104: ['VersionNotFound', 'error.version.not_found', '版本不存在'],
    3105: ['PackageScanFailed', 'error.package.scan_failed', '静态扫描命中禁用项'],
    3300: ['ReleaseGateFailed', 'error.release.gate', '发布门禁未通过'],
    3303: ['RolloutRatioInvalid', 'error.release.ratio', '灰度比例须为 0–100 的整数且不低于当前比例'],
    3500: ['SearchDisabled', 'error.search.disabled', '搜索未开启'],
    3501: ['SearchUnavailable', 'error.search.unavailable', '搜索服务暂不可用'],
    3600: ['AnalyticsDisabled', 'error.analytics.disabled', '统计未开启（套餐）'],
    3601: ['AnalyticsUnavailable', 'error.analytics.unavailable', '统计服务暂不可用'],
    3700: ['FileQuotaExceeded', 'error.file.quota', '小程序文件配额已满'],
    3900: ['RequestConflict', 'error.request.conflict', '请求重复（幂等键冲突）'],
    3901: ['RevisionConflict', 'error.request.revision', '已被他人修改'],
    3902: ['SecondApprovalRequired', 'error.request.second_approval', '已登记，待第二审批']
  };
  var RETRYABLE = { 1003: 1, 1005: 1, 3501: 1, 3601: 1 };

  function reqId() { return 'req_01JC' + Math.random().toString(36).slice(2, 10).toUpperCase(); }

  /** 渲染错误 NAlert（文案取 error.<key>，不用后端 message） */
  function errorAlert(code, detailHtml, opts) {
    opts = opts || {};
    var e = ERR[code] || ['Unknown', 'error.general', '未知错误'];
    var kind = opts.kind || (code === 1304 || code === 3700 || code === 1005 ? 'warning' : code === 3902 ? 'info' : 'error');
    var retry = RETRYABLE[code] ? ' <button class="btn sm" type="button" data-retry>重试</button>' : '';
    var conflict = code === 3901 ? ' <button class="btn sm primary" type="button" data-reload-latest>查看最新</button>' : '';
    return '<div class="alert ' + kind + '" role="alert"><span class="ico">!</span><div class="body">' +
      '<div class="title">' + e[2] + '（' + code + ' ' + e[0] + '）</div>' +
      (detailHtml ? '<div>' + detailHtml + '</div>' : '') +
      '<div class="meta">error_key: ' + e[1] + ' · request_id: ' + reqId() + '</div>' +
      (retry || conflict ? '<div style="margin-top:6px">' + retry + conflict + '</div>' : '') +
      '</div></div>';
  }

  function result403(code, extra) {
    return '<section class="card result" aria-labelledby="r403"><svg class="big" viewBox="0 0 72 72" aria-hidden="true"><circle cx="36" cy="36" r="34" fill="#fbe9ed"/><rect x="24" y="32" width="24" height="18" rx="3" fill="#d03050"/><path d="M28 32v-5a8 8 0 0116 0v5" stroke="#d03050" stroke-width="4" fill="none"/></svg>' +
      '<h2 id="r403">403 · 无权限访问</h2><p>' + (ERR[1103][2]) + '（1103 PermissionDenied）。' + (code ? '所需方法 <code>' + code + '</code>，' + gateReason(code).split('·')[0] + '。' : '') + '</p>' +
      (extra ? '<p>' + extra + '</p>' : '') + '<p><a class="btn" href="home.html">返回工作台</a></p></section>';
  }

  /* ===================== 3. 页面状态（§11） ===================== */

  var STATES = [
    ['normal', '正常（有数据）'], ['loading', 'loading · 骨架屏'], ['empty', 'empty · 空状态'], ['noresult', 'no-results · 筛选无结果'],
    ['retry', 'error 可重试（1003/3501/3601）'], ['fatal', 'error 不可重试（4xx）'], ['forbidden', '403（1103）'], ['notfound', '404（1002/3000/3104）'],
    ['conflict', 'conflict（3901）'], ['quota', 'quota（1304）'], ['ratelimited', 'rate-limited（1005）'], ['offline', 'offline 离线']
  ];

  function applyState(state) {
    var regions = document.querySelectorAll('[data-state-region]');
    each(regions, function (r) {
      if (r._orig === undefined) r._orig = r.innerHTML;
      r.innerHTML = r._orig;
      r.removeAttribute('aria-busy');
      var html = null, prefix = null;
      var retryCode = parseInt(r.getAttribute('data-retry-code') || '1003', 10);
      var fatalCode = parseInt(r.getAttribute('data-fatal-code') || '1001', 10);
      switch (state) {
        case 'loading':
          r.setAttribute('aria-busy', 'true');
          html = '<div class="card"><div class="skeleton" aria-label="加载中"><i></i><i></i><i></i><i></i><i></i></div></div>';
          break;
        case 'empty':
          var act = r.getAttribute('data-empty-action');
          var perm = r.getAttribute('data-empty-perm');
          var href = r.getAttribute('data-empty-href') || '#';
          html = '<div class="card empty">' + EMPTY_SVG + '<p>' + (r.getAttribute('data-empty') || '暂无数据') + '</p>' +
            (act ? '<a class="btn primary" href="' + href + '"' + (perm ? ' data-perm="' + perm + '"' : '') + '>' + act + '</a>' : '') + '</div>';
          break;
        case 'noresult':
          html = '<div class="card empty">' + EMPTY_SVG + '<p>当前筛选条件：<code>' + (r.getAttribute('data-filter-desc') || 'state=gray, q="积分"') + '</code> 下没有结果</p><button class="btn" type="button" data-reset-state>清除筛选</button></div>';
          break;
        case 'retry':
          prefix = errorAlert(retryCode, '已保留上次数据（<span class="tag warning plain">stale</span> 标记），可点击重试。');
          break;
        case 'fatal':
          html = errorAlert(fatalCode, r.getAttribute('data-fatal-detail') || '');
          break;
        case 'forbidden':
          html = result403(document.body.getAttribute('data-page-read') || '');
          break;
        case 'notfound':
          html = '<section class="card result"><svg class="big" viewBox="0 0 72 72" aria-hidden="true"><circle cx="36" cy="36" r="34" fill="#eef0ff"/><text x="36" y="44" font-size="22" text-anchor="middle" fill="#646cff" font-weight="700">404</text></svg><h2>资源不存在</h2><p>未找到该资源（1002 / 3000 / 3104）。不提示该资源是否存在于其他组织。</p><p><a class="btn" href="home.html">返回工作台</a></p></section>';
          break;
        case 'conflict':
          prefix = errorAlert(3901, '表单已保留你的输入。<code>details.current_revision = 8</code>（你提交的 expected_revision = 7）。点击「查看最新」刷新数据并重新填充 expected_revision。');
          break;
        case 'quota':
          prefix = errorAlert(1304, '<code>details.quota{name: "max_miniapps", limit: 20, used: 20}</code> · <a href="orgs-detail.html#usage">查看用量</a>');
          break;
        case 'ratelimited':
          prefix = errorAlert(1005, '请在 <b data-countdown="30">30</b> 秒后重试（Retry-After）。期间操作按钮已禁用。');
          break;
      }
      if (html !== null) r.innerHTML = html;
      else if (prefix) r.insertAdjacentHTML('afterbegin', prefix);
      if (state === 'ratelimited') {
        each(r.querySelectorAll('[data-perm]'), function (b) { b.disabled = true; });
        startCountdown(r);
      }
    });
    var banner = document.getElementById('offline-banner');
    if (banner) banner.hidden = state !== 'offline';
    applyGates();
    if (state === 'offline') each(document.querySelectorAll('main [data-perm]'), function (b) { b.disabled = true; b.title = '离线：所有写操作已禁用'; });
    var vs = $('vstate-select');
    if (vs) applyVState(vs.value);   // 区域内容被还原后重新应用版本状态演示
    store.set('state', state);
  }

  function startCountdown(root) {
    var el = root.querySelector('[data-countdown]');
    if (!el) return;
    var n = parseInt(el.getAttribute('data-countdown'), 10);
    var t = setInterval(function () {
      n -= 1; el.textContent = String(Math.max(n, 0));
      if (n <= 0) { clearInterval(t); each(root.querySelectorAll('[data-perm]'), function (b) { b.disabled = false; }); applyGates(); }
    }, 1000);
  }

  var EMPTY_SVG = '<svg viewBox="0 0 96 72" aria-hidden="true"><rect x="14" y="20" width="68" height="44" rx="6" fill="#f2f3f5"/><path d="M14 34h22l6 8h12l6-8h22" stroke="#c9cdd4" stroke-width="2" fill="none"/><circle cx="48" cy="10" r="4" fill="#e5e6eb"/></svg>';

  /* ===================== 4. i18n（§9） ===================== */

  var I18N = {
    'en-US': { home: 'Workbench', orgs: 'Organizations', apps: 'Mini Programs', search: 'Search', docs: 'Docs', account: 'Account', inbox: 'Inbox', logout: 'Sign out', tenant: 'Tenant', org: 'Org', console: 'Developer Console' },
    'ja-JP': { home: 'ワークベンチ', orgs: '組織', apps: 'ミニプログラム', search: '検索', docs: 'ドキュメント', account: 'アカウント', inbox: 'お知らせ', logout: 'ログアウト', tenant: 'テナント', org: '組織', console: '開発者コンソール' },
    'zh-CN': { home: '工作台', orgs: '组织', apps: '小程序', search: '搜索', docs: '文档中心', account: '账号', inbox: '站内信', logout: '退出登录', tenant: '租户', org: '组织', console: '开发者平台' }
  };
  function applyLocale(loc) {
    var dict = I18N[loc] || I18N['zh-CN'];
    document.documentElement.lang = loc;
    each(document.querySelectorAll('[data-i18n]'), function (el) { var k = el.getAttribute('data-i18n'); if (dict[k]) el.textContent = dict[k]; });
    each(document.querySelectorAll('.locale-select'), function (s) { s.value = loc; });
    store.set('locale', loc);
  }

  /* ===================== 5. 通用交互 ===================== */

  function each(list, fn) { Array.prototype.forEach.call(list, fn); }
  function $(id) { return document.getElementById(id); }

  function toast(msg, kind) {
    var region = $('toast-region');
    if (!region) return;
    var t = document.createElement('div');
    t.className = 'toast ' + (kind || '');
    t.textContent = msg;
    region.appendChild(t);
    setTimeout(function () { t.remove(); }, 2800);
  }
  window.owlToast = toast;

  function openDialog(id) {
    var d = $(id);
    if (!d) return;
    if (typeof d.showModal === 'function') { if (!d.open) d.showModal(); } else { d.setAttribute('open', ''); }
  }
  function closeDialog(d) { if (d && d.open) d.close(); }

  /** 校验单个字段；返回是否通过 */
  var RULES = {
    semver: /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$/,
    alias: /^[a-z][a-z0-9_]{3,31}$/,
    email: /^[^\s@]+@[^\s@]+\.[^\s@]+$/,
    https: /^https:\/\/[^\s]+$/,
    redirect: /^(https:\/\/[^\s]+|[a-z][a-z0-9+.-]*:\/\/[^\s]*)$/,
    cidr: /^(\d{1,3}\.){3}\d{1,3}\/(\d|[12]\d|3[0-2])$/,
    domain: /^(\*\.)?([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,}$/i,
    totp: /^\d{6}$/,
    password: /^(?=.*[A-Za-z])(?=.*\d).{8,64}$/
  };
  function validateField(f) {
    var el = f.querySelector('input,textarea,select');
    if (!el) return true;
    var v = (el.value || '').trim();
    var ok = true;
    if (el.required && !v) ok = false;
    var rule = el.getAttribute('data-rule');
    if (ok && v && rule === 'jwks') { try { var j = JSON.parse(v); ok = !!(j.keys && j.keys.every(function (k) { return k.kty && k.kid; })); } catch (e) { ok = false; } }
    else if (ok && v && rule && RULES[rule]) ok = RULES[rule].test(v);
    var min = el.getAttribute('minlength'), max = el.getAttribute('data-max');
    if (ok && v && min && v.length < +min) ok = false;
    if (ok && max && v.length > +max) ok = false;
    if (ok && el.getAttribute('data-same')) ok = v === ($(el.getAttribute('data-same')) || {}).value;
    if (ok && el.getAttribute('data-equals')) ok = v === el.getAttribute('data-equals');
    if (ok && el.type === 'checkbox' && el.required) ok = el.checked;
    f.classList.toggle('invalid', !ok);
    return ok;
  }
  function validateForm(form) {
    var ok = true;
    each(form.querySelectorAll('.field'), function (f) { if (f.offsetParent !== null && !validateField(f)) ok = false; });
    // 复选组至少一个
    each(form.querySelectorAll('[data-min-checked]'), function (g) {
      var n = g.querySelectorAll('input:checked').length;
      var fld = g.closest('.field');
      var bad = n < +g.getAttribute('data-min-checked');
      if (fld) fld.classList.toggle('invalid', bad);
      if (bad) ok = false;
    });
    return ok;
  }

  /** 一次性密钥弹窗（SecretRevealModal：maskClosable=false，复制并勾选后才能关闭） */
  function revealSecret(label, value) {
    var d = $('secret-modal');
    if (!d) return;
    $('secret-label').textContent = label;
    $('secret-value').textContent = value;
    $('secret-ack').checked = false;
    $('secret-copied').value = '0';
    $('secret-close').disabled = true;
    openDialog('secret-modal');
  }
  function randomSecret(prefix) {
    var s = prefix || '';
    var c = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789';
    for (var i = 0; i < 40; i++) s += c[Math.floor(Math.random() * c.length)];
    return s;
  }

  var pendingAfterStepUp = null;

  document.addEventListener('click', function (ev) {
    var t = ev.target.closest('button, a, [data-open]');
    if (!t) return;

    if (t.disabled || t.classList.contains('is-disabled')) { ev.preventDefault(); return; }

    if (t.hasAttribute('data-open')) { ev.preventDefault(); openDialog(t.getAttribute('data-open')); return; }
    if (t.hasAttribute('data-close')) { ev.preventDefault(); closeDialog(t.closest('dialog')); return; }
    if (t.classList.contains('hamburger')) { document.body.classList.toggle('sider-open'); return; }

    // 本地页签
    if (t.getAttribute('role') === 'tab' && t.closest('[data-tabs]')) {
      ev.preventDefault();
      selectTab(t);
      return;
    }
    // 分段按钮
    if (t.closest('.seg') && t.hasAttribute('aria-pressed')) {
      each(t.closest('.seg').querySelectorAll('button'), function (b) { b.setAttribute('aria-pressed', b === t ? 'true' : 'false'); });
      var tgt = t.getAttribute('data-seg-show');
      if (tgt) {
        var grp = t.closest('.seg').getAttribute('data-seg-group');
        each(document.querySelectorAll('[data-seg-panel="' + grp + '"]'), function (p) { p.hidden = p.getAttribute('data-seg-value') !== tgt; });
      }
      if (t.getAttribute('data-toast')) toast(t.getAttribute('data-toast'), 'info');
      return;
    }

    // 模拟服务端错误
    if (t.hasAttribute('data-sim-code')) {
      ev.preventDefault();
      var code = parseInt(t.getAttribute('data-sim-code'), 10);
      var target = $(t.getAttribute('data-target'));
      if (code === 1104) { openDialog('stepup-modal'); return; }
      if (target) {
        target.innerHTML = errorAlert(code, t.getAttribute('data-detail') || '');
        var fields = t.getAttribute('data-fields');
        if (fields) fields.split(',').forEach(function (n) { var el = document.querySelector('[name="' + n + '"]'); if (el && el.closest('.field')) el.closest('.field').classList.add('invalid'); });
        target.scrollIntoView({ block: 'nearest' });
      }
      return;
    }

    // 表单提交（前端校验 → 成功动作）
    if (t.hasAttribute('data-submit')) {
      ev.preventDefault();
      var form = $(t.getAttribute('data-submit'));
      if (form && !validateForm(form)) { toast('请修正表单中的错误', 'error'); return; }
      var slot = form && form.querySelector('.form-alert');
      if (slot) slot.innerHTML = '';
      runSuccess(t);
      return;
    }

    // 直接动作（无表单）
    if (t.hasAttribute('data-action')) {
      ev.preventDefault();
      runSuccess(t);
      return;
    }

    if (t.hasAttribute('data-retry')) { toast('已重试：数据已刷新', 'info'); applyState('normal'); syncStateSelect('normal'); return; }
    if (t.hasAttribute('data-reload-latest')) { toast('已加载最新数据（revision 8），expected_revision 已更新', 'info'); applyState('normal'); syncStateSelect('normal'); return; }
    if (t.hasAttribute('data-reset-state')) { applyState('normal'); syncStateSelect('normal'); return; }

    if (t.id === 'secret-copy') {
      var v = $('secret-value').textContent;
      try { navigator.clipboard && navigator.clipboard.writeText(v); } catch (e) { /* file:// 下可能不可用 */ }
      $('secret-copied').value = '1';
      toast('已复制到剪贴板');
      $('secret-close').disabled = !$('secret-ack').checked;
      return;
    }
    if (t.id === 'stepup-confirm') {
      var f = $('stepup-form');
      if (!validateForm(f)) return;
      closeDialog($('stepup-modal'));
      if (pendingAfterStepUp) { var fn = pendingAfterStepUp; pendingAfterStepUp = null; fn(); }
      else toast('MFA 验证通过');
      return;
    }
    if (t.id === 'inbox-read-all') {
      each(document.querySelectorAll('.inbox-list li'), function (li) { li.classList.remove('unread'); });
      updateInboxBadge();
      toast('dev.inbox.mark_read {all:true} · 全部已读');
      return;
    }
    if (t.closest('.inbox-list li') && t.tagName === 'A') {
      t.closest('li').classList.remove('unread');
      updateInboxBadge();
    }
  });

  /** 成功动作：toast / 打开弹窗 / 显示密钥 / 跳转 */
  function runSuccess(t) {
    var go = function () {
      if (t.getAttribute('data-secret')) {
        revealSecret(t.getAttribute('data-secret'), randomSecret(t.getAttribute('data-secret-prefix') || ''));
      }
      if (t.getAttribute('data-success-open')) openDialog(t.getAttribute('data-success-open'));
      if (t.getAttribute('data-toast')) toast(t.getAttribute('data-toast'));
      var dlg = t.closest('dialog');
      if (dlg && !t.hasAttribute('data-keep-open')) closeDialog(dlg);
      var href = t.getAttribute('data-href');
      if (href) setTimeout(function () { location.href = href; }, t.getAttribute('data-secret') ? 0 : 500);
    };
    if (t.hasAttribute('data-stepup')) { pendingAfterStepUp = go; openDialog('stepup-modal'); }
    else go();
  }

  function selectTab(tab) {
    var box = tab.closest('[data-tabs]');
    each(box.querySelectorAll('[role=tab]'), function (b) {
      var on = b === tab;
      b.setAttribute('aria-selected', on ? 'true' : 'false');
      var p = $(b.getAttribute('aria-controls'));
      if (p) p.hidden = !on;
    });
    var sel = document.querySelector('.tab-select[data-for="' + box.id + '"]');
    if (sel) sel.value = tab.getAttribute('aria-controls');
    if (tab.dataset.hash) history.replaceState(null, '', '#' + tab.dataset.hash);
  }

  document.addEventListener('change', function (ev) {
    var t = ev.target;
    if (t.id === 'role-select') { role = t.value; store.set('role', role); applyGates(); applyPageGate(); toast('角色视角：' + ROLE_NAME[role], 'info'); return; }
    if (t.id === 'state-select') { applyState(t.value); return; }
    if (t.classList.contains('locale-select')) { applyLocale(t.value); toast('语言：' + t.value + '（原型仅切换菜单与顶栏词条）', 'info'); return; }
    if (t.id === 'org-select') {
      var opt = t.options[t.selectedIndex];
      role = opt.getAttribute('data-role'); store.set('role', role); store.set('org', t.value);
      var rs = $('role-select'); if (rs) rs.value = role;
      applyGates(); applyPageGate();
      toast('已切换组织：' + opt.textContent.trim() + '，列表数据失效重拉', 'info');
      return;
    }
    if (t.id === 'secret-ack') { $('secret-close').disabled = !(t.checked && $('secret-copied').value === '1'); return; }
    if (t.classList.contains('tab-select')) {
      var tab = document.querySelector('[aria-controls="' + t.value + '"]');
      if (tab) selectTab(tab); else if (t.value.indexOf('.html') > 0) location.href = t.value;
      return;
    }
    if (t.id === 'vstate-select') { applyVState(t.value); return; }
    if (t.closest('.field')) validateField(t.closest('.field'));
  });

  document.addEventListener('input', function (ev) {
    var t = ev.target;
    // 灰度比例：NSlider 与 NInputNumber 联动
    if (t.hasAttribute('data-link')) {
      var other = $(t.getAttribute('data-link'));
      var min = +(t.getAttribute('min') || 0);
      var v = Math.round(+t.value);
      if (other) other.value = v;
      var lbl = $(t.getAttribute('data-label'));
      if (lbl) lbl.innerHTML = v >= 100 ? '<span class="tag warning">全量：旧 stable 将被替代</span>' : v < min ? '<span class="tag error">不能低于当前比例 ' + min + '%（3303）</span>' : '<span class="tag info">灰度 ' + v + '% 设备命中 candidate</span>';
      var btn = $(t.getAttribute('data-btn'));
      if (btn && btn.getAttribute('data-full-label')) btn.textContent = v >= 100 ? btn.getAttribute('data-full-label') : btn.getAttribute('data-partial-label');
    }
    if (t.closest('.field') && t.closest('.field').classList.contains('invalid')) validateField(t.closest('.field'));
  });

  /* 标签输入（allowed_domains 四组）：回车添加，拒绝裸 * 通配 */
  document.addEventListener('keydown', function (ev) {
    var t = ev.target;
    if (ev.key === 'Enter' && t.closest('.tags-input')) {
      ev.preventDefault();
      var v = t.value.trim();
      if (!v) return;
      var box = t.closest('.tags-input');
      var fld = box.closest('.field');
      var ok = RULES[box.getAttribute('data-rule') || 'domain'].test(v) && v !== '*';
      if (fld) fld.classList.toggle('invalid', !ok);
      if (!ok) return;
      var tag = document.createElement('span');
      tag.className = 'tag plain';
      tag.innerHTML = v + ' <button type="button" class="btn text sm" aria-label="移除 ' + v + '" data-remove-tag>×</button>';
      box.insertBefore(tag, t);
      t.value = '';
    }
  });
  document.addEventListener('click', function (ev) {
    var x = ev.target.closest('[data-remove-tag]');
    if (x) x.parentNode.remove();
    var add = ev.target.closest('[data-add-row]');
    if (add) {
      var list = $(add.getAttribute('data-add-row'));
      var row = list.querySelector('.row');
      var c = row.cloneNode(true);
      each(c.querySelectorAll('input'), function (i) { i.value = ''; });
      list.appendChild(c);
    }
    var rm = ev.target.closest('[data-remove-row]');
    if (rm && rm.closest('.dyn-list').querySelectorAll('.row').length > 1) rm.closest('.row').remove();
  });

  /* ===================== 6. 版本状态演示（versions-detail） ===================== */

  function applyVState(v) {
    document.body.setAttribute('data-vstate', v);
    each(document.querySelectorAll('[data-vstate]'), function (el) {
      if (el === document.body) return;
      el.hidden = el.getAttribute('data-vstate').split(',').indexOf(v) < 0;
    });
    each(document.querySelectorAll('[data-vstate-text]'), function (el) {
      el.textContent = (VSTATE[v] || [v])[0];
      el.className = 'tag ' + ((VSTATE[v] || [, ''])[1]);
    });
  }
  /** 版本状态 → [中文标签, 色] （labels.version_state.*） */
  var VSTATE = {
    validating: ['校验中', 'info'], invalid: ['校验失败', 'error'], dev: ['开发版', 'primary'],
    tenant_review: ['租户审核中', 'warning'], platform_review: ['平台复核中', 'warning'], approved: ['已通过', 'success'],
    rejected: ['已驳回', 'error'], gray: ['灰度中', 'info'], online: ['线上', 'success'], superseded: ['被替代', 'muted'],
    rolled_back: ['已回滚', 'muted'], offline: ['已下架', 'muted']
  };

  /* ===================== 7. 站内信 ===================== */

  function updateInboxBadge() {
    var n = document.querySelectorAll('.inbox-list li.unread').length;
    each(document.querySelectorAll('.inbox-badge'), function (b) { b.textContent = n; b.hidden = n === 0; });
  }

  function syncStateSelect(v) { var s = $('state-select'); if (s) s.value = v; }

  /* ===================== 8. 原型控制面板注入 ===================== */

  function injectPanel() {
    if (document.body.hasAttribute('data-no-panel')) return;
    var p = document.createElement('details');
    p.className = 'proto-panel';
    p.open = store.get('panel', window.innerWidth > 860 ? '1' : '0') === '1';   // 窄屏默认收起，避免遮挡内容
    p.addEventListener('toggle', function () { store.set('panel', p.open ? '1' : '0'); });
    var opts = STATES.map(function (s) { return '<option value="' + s[0] + '">' + s[1] + '</option>'; }).join('');
    p.innerHTML = '<summary>原型控制台 <span aria-hidden="true">⚙</span></summary><div class="pp-body">' +
      '<label>角色视角（组织内角色）<select id="role-select">' +
      '<option value="owner">owner · DeveloperOwner</option><option value="admin">admin · DeveloperAdmin</option>' +
      '<option value="editor">editor · DeveloperEditor</option><option value="viewer">viewer · DeveloperViewer</option></select></label>' +
      '<label>状态切换（§11）<select id="state-select">' + opts + '</select></label>' +
      '<div class="pp-note">无权限的 mutation 按钮隐藏；危险动作禁用并悬停显示原因；Admin 级读方法的页签隐藏。原型控制台本身不是产品 UI。<br><a href="index.html">返回站点地图</a></div>' +
      '</div>';
    document.body.appendChild(p);
    $('role-select').value = role;
  }

  /* ===================== 9. 启动 ===================== */

  document.addEventListener('DOMContentLoaded', function () {
    injectPanel();
    var orgSel = $('org-select');
    if (orgSel) {
      var savedOrg = store.get('org', null);
      if (savedOrg && orgSel.querySelector('option[value="' + savedOrg + '"]')) orgSel.value = savedOrg;
    }
    var sm = $('secret-modal');
    if (sm) sm.addEventListener('cancel', function (e) { e.preventDefault(); });   // maskClosable=false，Esc 不关闭
    applyGates();
    applyPageGate();
    applyLocale(store.get('locale', 'zh-CN'));
    var st = store.get('state', 'normal');
    // 状态只在当前页面有效，跨页默认回到 normal，避免误解
    if (st !== 'normal') store.set('state', 'normal');
    syncStateSelect('normal');
    var vs = $('vstate-select');
    if (vs) applyVState(vs.value);
    updateInboxBadge();
    // 页签：按 hash 选中
    if (location.hash) {
      var tab = document.querySelector('[role=tab][data-hash="' + location.hash.slice(1) + '"]');
      if (tab && !tab.hidden) selectTab(tab);   // 无读权限的页签不因 hash 被打开
    }
    // 离线检测（navigator.onLine）
    window.addEventListener('offline', function () { applyState('offline'); syncStateSelect('offline'); });
    window.addEventListener('online', function () { applyState('normal'); syncStateSelect('normal'); });
  });
})();
