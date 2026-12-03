# 控制台会话的 MFA 访问限制

使用未完成 MFA 的真实签名运营凭据请求菜单时，HTTP 夹具复现了 200。认证中间件此前把该凭据解析为普通的控制台身份，后续处理器无法得知请求应限于 MFA 登记和账号操作。

会话目录现在把 MFA 访问状态与语言一起交给中间件。受限会话只能按目录声明的 HTTP 方法访问 MFA、用户资料和登出路径。其它路径在租户和 Casbin 检查前返回 403 和 1103。PostgreSQL 中的 MFA 规则以当前租户事务为边界，每次解析 `mfa=false` 凭据时评估注册状态和当前角色。

`restricts_unverified_operator_before_console_handlers` 验证白名单、错误方法和相邻路径。`restricts_existing_unverified_sessions_when_mfa_becomes_required` 使用真实 PostgreSQL 和受限身份角色验证现有凭据受到角色与登记状态变更约束。
