/* =====================================================================
   Owl 官网原型 — 共享交互脚本（无依赖，可在 file:// 下运行）
   功能：语言切换、移动端导航、下拉菜单、原型状态切换、模态框、Toast、
         倒计时、租户申请表单校验、我的授权撤销、同意页交互。
   注：仅用于原型评审，不代表实现方案（实现见 consoles.md：Vue + NaiveUI）。
   ===================================================================== */
(function () {
  'use strict';

  /* ---------- 安全的本地存储（隐私模式下可能抛错） ---------- */
  var store = {
    get: function (k) { try { return window.localStorage.getItem(k); } catch (e) { return null; } },
    set: function (k, v) { try { window.localStorage.setItem(k, v); } catch (e) { /* 忽略 */ } }
  };
  var STORAGE_PREFIX = 'MP_WEB_'; // 与 consoles.md §2 VITE_STORAGE_PREFIX 一致

  var timers = {}; // 倒计时句柄（1005 Retry-After）
  function $(sel, root) { return (root || document).querySelector(sel); }
  function $all(sel, root) { return Array.prototype.slice.call((root || document).querySelectorAll(sel)); }
  function qs(name) { var m = new RegExp('[?&]' + name + '=([^&#]*)').exec(location.search); return m ? decodeURIComponent(m[1]) : null; }

  /* ---------- i18n 词条样例（只翻译导航与少量文案，演示 §9 切换） ---------- */
  var DICT = {
    'zh-CN': {
      'nav.home': '首页', 'nav.pricing': '套餐', 'nav.docs': '文档中心', 'nav.announcements': '公告',
      'nav.apply': '申请开通', 'nav.login': '登录 / 注册',
      'hero.title': '为你的 App 开放小程序生态', 'hero.lead': 'Owl 是多租户小程序 SaaS 开放平台：宿主接入、开发者入驻、两级审核、发布分发、统一授权，一站完成。',
      'cta.apply': '申请开通租户', 'cta.docs': '阅读接入文档',
      'apply.title': '租户开通申请', 'pricing.title': '套餐与配额', 'ann.title': '平台公告', 'docs.title': '文档中心',
      'auth.title': '我的授权', 'auth.revoke': '撤销'
    },
    'en-US': {
      'nav.home': 'Home', 'nav.pricing': 'Plans', 'nav.docs': 'Docs', 'nav.announcements': 'Announcements',
      'nav.apply': 'Apply', 'nav.login': 'Sign in / Sign up',
      'hero.title': 'Open a mini-program ecosystem for your app', 'hero.lead': 'Owl is a multi-tenant mini-program SaaS platform: host integration, developer onboarding, two-level review, release & distribution, and unified authorization.',
      'cta.apply': 'Apply for a tenant', 'cta.docs': 'Read the integration guide',
      'apply.title': 'Tenant application', 'pricing.title': 'Plans & quotas', 'ann.title': 'Announcements', 'docs.title': 'Documentation',
      'auth.title': 'My authorizations', 'auth.revoke': 'Revoke'
    },
    'ja-JP': {
      'nav.home': 'ホーム', 'nav.pricing': 'プラン', 'nav.docs': 'ドキュメント', 'nav.announcements': 'お知らせ',
      'nav.apply': '利用申請', 'nav.login': 'ログイン / 登録',
      'hero.title': 'あなたのアプリにミニプログラムのエコシステムを', 'hero.lead': 'Owl はマルチテナント型ミニプログラム SaaS プラットフォームです。ホスト連携、開発者の参加、二段階審査、リリースと配信、統合認可をまとめて提供します。',
      'cta.apply': 'テナントを申請', 'cta.docs': '導入ガイドを読む',
      'apply.title': 'テナント利用申請', 'pricing.title': 'プランとクォータ', 'ann.title': 'お知らせ', 'docs.title': 'ドキュメント',
      'auth.title': '連携済みアプリ', 'auth.revoke': '取り消す'
    }
  };
  var SUPPORTED = ['zh-CN', 'en-US', 'ja-JP'];

  /** 应用语言：顺序 ?lang= → 本地偏好 → 浏览器 → zh-CN（§9，原型无登录用户与租户默认） */
  function applyLang(lang) {
    if (SUPPORTED.indexOf(lang) < 0) lang = 'zh-CN';
    var d = DICT[lang];
    document.documentElement.lang = lang;
    $all('[data-i18n]').forEach(function (el) {
      var k = el.getAttribute('data-i18n');
      if (d[k]) el.textContent = d[k];
    });
    $all('[data-lang-switch]').forEach(function (s) { s.value = lang; });
    store.set(STORAGE_PREFIX + 'lang', lang);
  }
  function initLang() {
    var browser = (navigator.language || '').toLowerCase();
    var guess = browser.indexOf('ja') === 0 ? 'ja-JP' : browser.indexOf('en') === 0 ? 'en-US' : 'zh-CN';
    var lang = qs('lang') || store.get(STORAGE_PREFIX + 'lang') || guess;
    applyLang(lang);
    $all('[data-lang-switch]').forEach(function (s) {
      s.addEventListener('change', function () { applyLang(s.value); toast('语言已切换为 ' + s.value + '（原型仅翻译导航与少量文案）'); });
    });
  }

  /* ---------- 移动端导航 / 下拉 ---------- */
  function initNav() {
    $all('[data-nav-toggle]').forEach(function (b) {
      b.addEventListener('click', function () {
        var h = b.closest('.site-header');
        var open = h.classList.toggle('nav-open');
        b.setAttribute('aria-expanded', open ? 'true' : 'false');
      });
    });
    $all('[data-dropdown]').forEach(function (dd) {
      var btn = $('button', dd);
      btn.addEventListener('click', function (e) {
        e.stopPropagation();
        var open = dd.classList.toggle('open');
        btn.setAttribute('aria-expanded', open ? 'true' : 'false');
      });
    });
    document.addEventListener('click', function () {
      $all('[data-dropdown].open').forEach(function (dd) { dd.classList.remove('open'); $('button', dd).setAttribute('aria-expanded', 'false'); });
    });
  }

  /* ---------- 原型状态切换（§11） ---------- */
  function setState(name) {
    document.body.setAttribute('data-state', name);
    $all('[data-states]').forEach(function (el) {
      var list = el.getAttribute('data-states').split(/\s+/);
      el.classList.toggle('state-on', list.indexOf(name) >= 0);
    });
    $all('[data-set-state]').forEach(function (b) { b.setAttribute('aria-pressed', b.getAttribute('data-set-state') === name ? 'true' : 'false'); });
    // 离线 / 限流 / 提交中时禁用 mutation 按钮
    $all('[data-mutation]').forEach(function (b) {
      var block = (b.getAttribute('data-block-in') || 'offline').split(/\s+/);
      if (block.indexOf(name) >= 0) b.setAttribute('disabled', ''); else b.removeAttribute('disabled');
    });
    // 先停止所有倒计时，再只为当前可见状态里的倒计时重新计时
    Object.keys(timers).forEach(function (k) { clearInterval(timers[k]); });
    $all('[data-countdown]').forEach(function (el) {
      var owner = el.closest('[data-states]');
      if (owner && owner.classList.contains('state-on')) startCountdown(el);
    });
    document.dispatchEvent(new CustomEvent('proto:state', { detail: name }));
  }
  function initStates() {
    $all('[data-set-state]').forEach(function (b) {
      b.addEventListener('click', function () { setState(b.getAttribute('data-set-state')); });
    });
    var initial = qs('state') || document.body.getAttribute('data-default-state');
    if (initial) setState(initial);
  }

  /* ---------- 倒计时（1005 Retry-After） ---------- */
  function startCountdown(el) {
    var id = el.id || (el.id = 'cd' + Math.random().toString(36).slice(2));
    clearInterval(timers[id]);
    var left = parseInt(el.getAttribute('data-countdown'), 10);
    var target = el.getAttribute('data-countdown-target');
    var btn = target ? document.getElementById(target) : null;
    function fmt(s) { var h = Math.floor(s / 3600), m = Math.floor(s % 3600 / 60), ss = s % 60; return (h ? h + ' 小时 ' : '') + (m ? m + ' 分 ' : '') + ss + ' 秒'; }
    el.textContent = fmt(left);
    if (btn) btn.setAttribute('disabled', '');
    timers[id] = setInterval(function () {
      left -= 1;
      if (left <= 0) { clearInterval(timers[id]); el.textContent = '0 秒'; if (btn) btn.removeAttribute('disabled'); return; }
      el.textContent = fmt(left);
    }, 1000);
  }

  /* ---------- 模态框（焦点进入 / Esc 关闭 / 焦点归还） ---------- */
  var lastFocus = null;
  function openModal(id) {
    var m = document.getElementById(id);
    if (!m) return;
    lastFocus = document.activeElement;
    m.classList.add('open');
    var f = $('[autofocus], button, [href], input', m);
    if (f) f.focus();
  }
  function closeModal(m) {
    m.classList.remove('open');
    if (lastFocus) lastFocus.focus();
  }
  function initModals() {
    document.addEventListener('click', function (e) {
      var o = e.target.closest('[data-open-modal]');
      if (o) { e.preventDefault(); openModal(o.getAttribute('data-open-modal')); return; }
      var c = e.target.closest('[data-close-modal]');
      if (c) { closeModal(c.closest('.modal-backdrop')); return; }
      if (e.target.classList && e.target.classList.contains('modal-backdrop') && !e.target.hasAttribute('data-no-mask-close')) closeModal(e.target);
    });
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape') { var m = $('.modal-backdrop.open'); if (m) closeModal(m); }
    });
  }

  /* ---------- Toast（aria-live=polite） ---------- */
  function toast(msg) {
    var r = $('.toast-region');
    if (!r) { r = document.createElement('div'); r.className = 'toast-region'; r.setAttribute('aria-live', 'polite'); document.body.appendChild(r); }
    var t = document.createElement('div'); t.className = 'toast'; t.textContent = msg; r.appendChild(t);
    setTimeout(function () { t.remove(); }, 3200);
  }
  window.OwlProto = { toast: toast, setState: setState, openModal: openModal };

  /* ---------- 租户申请表单（apply.html） ---------- */
  function initApplyForm() {
    var form = $('#apply-form');
    if (!form) return;
    // ?plan= 预选意向套餐（来自套餐页 CTA）
    var plan = qs('plan');
    if (plan && form.plan_id) form.plan_id.value = plan;
    // 备注字数计数
    var note = form.note, cnt = $('#note-count');
    if (note && cnt) note.addEventListener('input', function () { cnt.textContent = note.value.length + ' / 500'; });

    var rules = {
      company: function (v) { return v.trim().length >= 2 && v.trim().length <= 100 ? '' : '请输入 2–100 个字符的企业全称'; },
      contact_name: function (v) { return v.trim().length >= 1 && v.trim().length <= 50 ? '' : '请输入联系人姓名（1–50 个字符）'; },
      contact_email: function (v) { return /^[^\s@]+@[^\s@]+\.[^\s@]{2,}$/.test(v.trim()) ? '' : '请输入有效的企业邮箱，例如 zhang.wei@example.com'; },
      contact_phone: function (v) { return v.trim() === '' || /^\+?[0-9\- ]{6,20}$/.test(v.trim()) ? '' : '手机号格式不正确，可留空'; },
      note: function (v) { return v.length <= 500 ? '' : '备注不能超过 500 字'; }
    };
    function check(name) {
      var el = form[name]; if (!el || !rules[name]) return true;
      var msg = rules[name](el.value);
      var f = el.closest('.field');
      f.classList.toggle('invalid', !!msg);
      el.setAttribute('aria-invalid', msg ? 'true' : 'false');
      var et = $('.error-text', f); if (et && msg) et.textContent = msg;
      return !msg;
    }
    Object.keys(rules).forEach(function (n) { if (form[n]) form[n].addEventListener('blur', function () { check(n); }); });

    form.addEventListener('submit', function (e) {
      e.preventDefault();
      var ok = Object.keys(rules).map(check).every(Boolean);
      var cap = form.captcha, capField = cap.closest('.field');
      capField.classList.toggle('invalid', !cap.checked);
      ok = ok && cap.checked;
      if (!ok) { var first = $('.field.invalid input, .field.invalid textarea', form); if (first) first.focus(); toast('请检查标红的字段'); return; }
      var btn = $('#apply-submit');
      btn.setAttribute('disabled', '');
      btn.innerHTML = '<span class="spinner" aria-hidden="true"></span> 提交中…';
      setTimeout(function () {
        btn.removeAttribute('disabled'); btn.textContent = '提交申请';
        $('#success-email').textContent = form.contact_email.value.trim();
        setState('success');
        window.scrollTo(0, 0);
      }, 900);
    });
    // 演示：服务端 1001 details.fields[] 回填
    document.addEventListener('proto:state', function (e) {
      $all('.field', form).forEach(function (f) { f.classList.remove('invalid'); });
      if (e.detail === 'invalid') {
        ['contact_email'].forEach(function (n) {
          var f = form[n].closest('.field'); f.classList.add('invalid');
          $('.error-text', f).textContent = '服务端校验：邮箱域名无法接收邮件（error.params.invalid → details.fields[0]）';
        });
        var cf = form.captcha.closest('.field'); cf.classList.add('invalid');
        $('.error-text', cf).textContent = '人机验证已过期，请重新验证';
      }
    });
  }

  /* ---------- 我的授权：撤销（account-authorizations.html） ---------- */
  function initRevoke() {
    var pending = null;
    document.addEventListener('click', function (e) {
      var b = e.target.closest('[data-revoke]');
      if (b) { pending = b.closest('.list-item'); $('#revoke-app-name').textContent = b.getAttribute('data-revoke'); openModal('revoke-modal'); }
      var c = e.target.closest('#revoke-confirm');
      if (c && pending) {
        c.setAttribute('disabled', ''); c.innerHTML = '<span class="spinner" aria-hidden="true"></span> 撤销中';
        setTimeout(function () {
          c.removeAttribute('disabled'); c.textContent = '确认撤销';
          closeModal($('#revoke-modal'));
          var name = pending.getAttribute('data-name');
          pending.remove(); pending = null;
          toast('已撤销「' + name + '」的全部授权，立即生效');
          var left = $all('#auth-list .list-item').length;
          var cntEl = $('#auth-count'); if (cntEl) cntEl.textContent = left;
          if (left === 0) setState('empty');
        }, 700);
      }
    });
  }

  /* ---------- 同意页参考稿（consent.html） ---------- */
  function initConsent() {
    var agree = $('#consent-agree');
    if (!agree) return;
    agree.addEventListener('click', function () {
      var granted = $all('input[name=scope]:checked').map(function (i) { return i.value; });
      $('#granted-list').textContent = ['openid（静默）'].concat(granted).join('、');
      setState('granted');
    });
    var deny = $('#consent-deny');
    if (deny) deny.addEventListener('click', function () { setState('denied'); });
  }

  document.addEventListener('DOMContentLoaded', function () {
    initLang(); initNav(); initModals(); initStates(); initApplyForm(); initRevoke(); initConsent();
    if (!navigator.onLine) setState('offline');
    // 窄屏默认收起原型工具条，避免遮挡内容
    if (window.innerWidth < 640) $all('.proto-panel').forEach(function (d) { d.removeAttribute('open'); });
  });
})();
