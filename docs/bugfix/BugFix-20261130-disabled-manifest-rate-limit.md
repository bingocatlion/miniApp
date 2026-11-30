# 关闭分发后清单路径继续使用通用限流

拆出 `miniapp-distribution` 后，编译关闭清单路由的宿主仍为事件上传装配分发限流器。通用中间件按路径将清单请求交给清单限流逻辑，未挂载路由因此缺少通用限流响应头。

清单和启动配额随 `miniapp-distribution` 一起编译。启用分发时继续按认证设备、代理来源和清单凭据限流。关闭时，清单路径进入通用 HTTP 限流，再返回 404 / 1002。事件上传保留按已验签 Host Key 限流。

回归使用受限数据库登录运行实际 `mp-server`。旧装配在 `an unmounted manifest route must still use the generic quota` 断言处失败。默认构建继续验证主动撤销令牌的 401 / 3404 响应。

修复后，关闭分发的真实进程返回 `RateLimit-Limit` 与 404 / 1002。默认平台的 16 项清单与令牌合同和 3 项设备注册合同均通过。
