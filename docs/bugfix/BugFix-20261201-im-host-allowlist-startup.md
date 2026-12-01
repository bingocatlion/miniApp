# 两种 IM 网关共用宿主清单启动校验

兼容宿主原先用 `expect` 处理清单解析错误。独立网关先读取 Noise 密钥并打开数据库，再安装并验证清单中的宿主绑定。错误配置可能在更晚的依赖检查中才被发现。

`mp-im` 共用 JSON 解析和上游 Wire2 策略校验。错误回显配置项名称及原因。兼容宿主可以省略清单或提供空数组，独立网关需要至少一项。独立网关仍在 PostgreSQL 上校验有效清单的租户映射。

修复前，带重复宿主引用的独立网关进程测试先报 `MP_WIRE2_SERVER_STATIC_KEYS must be configured`。修复后，进程以配置错误退出并指出重复引用。测试同时校验错误输出没有原始宿主引用。

共享 IM 套件通过 878 项，5 项原有用例保持忽略。兼容宿主的 2 项清单、5 项角色以及 304 项消息 RPC 回归通过。 [进程回归](../../crates/mp-im/tests/gateway_startup.rs) [兼容回归](../../crates/mp-server/src/im_bootstrap/runtime.rs)
