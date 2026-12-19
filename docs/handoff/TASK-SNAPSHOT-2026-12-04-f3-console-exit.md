# F3 三控制台退出联调

F3 15.3 在提交 `fcaf2f16` 的实际服务端和前端通过。开发者、租户和运营用本地 Docker PostgreSQL 17、Redis 及 Chromium 复跑真实登录，共通过 3 个测试、7 个种子账号。测试读取登录后的动态菜单和按钮码，验证开发者组织角色、租户角色与运营角色的权限差异，并核对退出后的客户端清理与服务端凭据失效。

本机固定的 pnpm 12.10.1 启动返回 `ENOEXEC`。复验临时使用已安装的 pnpm 12.18.0，工作区的包管理器版本配置保留原值。

```sh
cd web
npm_config_manage_package_manager_versions=false node --test e2e/console-live-login.mjs
```

[浏览器合同](../../web/e2e/console-live-login.mjs) · [F8 G4 验收](TASK-SNAPSHOT-2026-12-04-f8-console-g4.md)
