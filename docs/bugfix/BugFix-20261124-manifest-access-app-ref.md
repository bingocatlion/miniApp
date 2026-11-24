# BF-20261124-04 · 清单日志小程序引用

通过 catalog 挂载的 `dist.manifest.get` 路由参数是 `appId`。访问日志此前只读取 `app_id`，使已挂载清单请求输出 `app_id=none`。

日志现在读取 catalog 的参数名，同时兼容既有路由参数。不符合小程序引用格式的值继续省略。

回归使用实际挂载、凭据装饰器和 JSON sink，核对租户与主体 HMAC、原始凭据零泄漏、W3C trace ID 和小程序引用。RED 复现 `app_id=none`。
