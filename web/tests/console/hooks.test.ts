import { effectScope, nextTick, ref } from 'vue';
import { describe, expect, it, vi } from 'vitest';
import { $t } from '@/locales';
import { useCaptcha } from '@/hooks/business/captcha';
import { useFormRules, useNaiveForm } from '@/hooks/common/form';
import { useRouterPush } from '@/hooks/common/router';
import { defaultTransform, useNaivePaginatedTable, useNaiveTable, useTableOperate } from '@/hooks/common/table';
import { router } from '@/router';
import { useAppStore } from '@/store/modules/app';
import { useConsoleHarness } from './harness';

useConsoleHarness();

describe('console form rules', () => {
  it('should require a user name and password', () => {
    const { formRules } = useFormRules();
    expect(formRules.userName[0].required).toBe(true);
    expect(formRules.pwd[0].required).toBe(true);
  });

  it('validates password confirmation against the current password', async () => {
    const password = ref('first-password');
    const [required, confirmation] = useFormRules().createConfirmPwdRule(password);
    expect(required.required).toBe(true);
    await expect(confirmation.asyncValidator(confirmation, 'first-password')).resolves.toBeUndefined();
    password.value = 'updated-password';
    await expect(confirmation.asyncValidator(confirmation, 'first-password')).rejects.toBe(confirmation.message);
    await expect(confirmation.asyncValidator(confirmation, ' ')).resolves.toBeUndefined();
  });

  it('runs validation and clearing through the attached form', async () => {
    const form = useNaiveForm();
    await expect(form.validate()).resolves.toBeUndefined();
    const validate = vi.fn().mockResolvedValue(undefined);
    const restoreValidation = vi.fn();
    form.formRef.value = { $el: document.createElement('form'), validate, restoreValidation };
    await form.validate();
    await form.restoreValidation();
    expect(validate).toHaveBeenCalledOnce();
    expect(restoreValidation).toHaveBeenCalledOnce();
  });
});

describe('console navigation and verification-code flow', () => {
  it('pushes parameters and default query values and preserves the login redirect across modules', async () => {
    const navigation = useRouterPush(false);
    await navigation.routerPushByKey('reports', { params: { id: '42' }, query: { scope: 'all' } });
    expect(router.currentRoute.value.fullPath).toBe('/reports/42?scope=all');
    await navigation.toLogin();
    await navigation.toggleLoginModule('code-login');
    expect(router.currentRoute.value.params.module).toBe('code-login');
    expect(router.currentRoute.value.query.redirect).toBe('/reports/42?scope=all');
    await navigation.redirectFromLogin();
    expect(router.currentRoute.value.fullPath).toBe('/reports/42?scope=all');
    await navigation.routerPushByKeyWithMetaQuery('reports');
    expect(router.currentRoute.value.query).toEqual({ scope: 'mine' });
    await navigation.toLogin('pwd-login', '/settings');
    await navigation.redirectFromLogin(false);
    expect(router.currentRoute.value.path).toBe('/home');
  });

  it('rejects invalid numbers, suppresses a duplicate request and starts a countdown after success', async () => {
    vi.useFakeTimers({
      toFake: ['setTimeout', 'clearTimeout', 'requestAnimationFrame', 'cancelAnimationFrame', 'performance']
    });
    const error = vi.fn();
    const success = vi.fn();
    vi.stubGlobal('$message', { error, success });
    const scope = effectScope();
    const captcha = scope.run(useCaptcha)!;

    try {
      await captcha.getCaptcha(' ');
      await captcha.getCaptcha('abc');
      expect(error.mock.calls.flat()).toEqual([$t('form.phone.required'), $t('form.phone.invalid')]);
      expect(captcha.label.value).toBe($t('page.login.codeLogin.getCode'));

      const request = captcha.getCaptcha('13800138000');
      expect(captcha.loading.value).toBe(true);
      expect(captcha.label.value).toBe('');
      await captcha.getCaptcha('13800138000');
      await vi.advanceTimersByTimeAsync(500);
      await request;

      expect(success).toHaveBeenCalledOnce();
      expect(captcha.loading.value).toBe(false);
      expect(captcha.isCounting.value).toBe(true);
      expect(captcha.label.value).toBe($t('page.login.codeLogin.reGetCode', { time: 10 }));
      await vi.advanceTimersByTimeAsync(1050);
      expect(captcha.label.value).toBe($t('page.login.codeLogin.reGetCode', { time: 9 }));
      captcha.stop();
    } finally {
      scope.stop();
    }
  });
});

describe('console tables', () => {
  const row = { id: 'a', name: 'Ada' };

  it('maps paginated results, refetches changed page parameters and handles API failure', async () => {
    const scope = effectScope();
    const pageChanged = vi.fn();
    const api = vi.fn().mockResolvedValue({ data: { records: [row], current: 1, size: 10, total: 24 }, error: null });
    const table = scope.run(() => useNaivePaginatedTable({
      api,
      immediate: false,
      transform: defaultTransform<typeof row>,
      columns: () => [{ key: 'name', title: 'Name', width: 180 }],
      onPaginationParamsChange: pageChanged
    }))!;

    try {
      await table.getDataByPage();
      expect(table.data.value).toEqual([row]);
      expect(table.pagination.itemCount).toBe(24);
      expect(table.mobilePagination.value.pageSlot).toBe(9);
      expect(table.pagination.prefix?.({ itemCount: 24 })).toBe($t('datatable.itemCount', { total: 24 }));
      await table.getDataByPage(2);
      expect(pageChanged).toHaveBeenCalledWith({ page: 2, pageSize: 10 });
      await vi.waitFor(() => expect(api).toHaveBeenCalledTimes(2));
      api.mockResolvedValue({ data: null, error: { code: 'offline' } });
      await table.getDataByPage(2);
      expect(table.data.value).toEqual([]);
      expect(table.pagination.itemCount).toBe(0);
    } finally {
      scope.stop();
    }
  });

  it('updates columns on locale change while retaining visibility, widths and selection', async () => {
    const scope = effectScope();
    const rows = [row];
    const app = useAppStore();
    const table = scope.run(() => useNaiveTable({
      api: async () => rows,
      transform: result => result,
      columns: () => [
        { key: 'name', title: app.locale, width: 150 },
        { type: 'selection', width: 40, fixed: 'left' },
        { type: 'expand', width: 30, renderExpand: () => '' }
      ],
      getColumnVisible: column => column.type !== 'expand'
    }))!;

    try {
      expect(table.scrollX.value).toBe(220);
      expect(table.columnChecks.value.map(check => check.visible)).toEqual([true, true, false]);
      table.columnChecks.value[2].checked = false;
      app.changeLocale(app.locale === 'en-US' ? 'zh-CN' : 'en-US');
      await nextTick();
      expect(table.scrollX.value).toBe(190);
      expect(table.columns.value[0]).toMatchObject({ key: 'name', title: app.locale });
      expect(table.columns.value[1]).toMatchObject({ type: 'selection', fixed: 'left' });
      expect(table.data.value).toEqual(rows);
    } finally {
      scope.stop();
    }
  });

  it('edits a copy of a row and reloads after single and batch deletion', async () => {
    const reload = vi.fn().mockResolvedValue(undefined);
    const data = ref([row]);
    const actions = useTableOperate(data, 'id', reload);
    actions.handleAdd();
    expect(actions.operateType.value).toBe('add');
    expect(actions.drawerVisible.value).toBe(true);
    actions.closeDrawer();
    actions.handleEdit('a');
    expect(actions.operateType.value).toBe('edit');
    expect(actions.editingData.value).toEqual(row);
    expect(actions.editingData.value).not.toBe(data.value[0]);
    actions.handleEdit('missing');
    expect(actions.editingData.value).toBeNull();
    actions.checkedRowKeys.value = ['a'];
    await actions.onBatchDeleted();
    expect(actions.checkedRowKeys.value).toEqual([]);
    await actions.onDeleted();
    expect(reload).toHaveBeenCalledTimes(2);
  });
});
