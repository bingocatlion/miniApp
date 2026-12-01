# 兼容权限按独立字段匹配策略

兼容权限集成器原先以冒号拼接账号、资源和动作。资源或动作自身含冒号时，两组不同字段会命中同一条记录。原宿主回归在验证私聊发送权限时复现了错误授权，断言 `a colon inside a policy field must preserve its field boundary` 失败。

`mp-im` 现在以账号、资源和动作三元组存储、查找和撤销兼容策略。回归覆盖两条规则独立添加、错误规则无法授权、删除只影响对应规则，以及权限列表继续使用原诊断格式。独立调用也验证了宿主提供一条发送授权后，集成器仍检查接收方策略。 [共享实现与测试](../../crates/mp-im/src/routing/permission_integrator.rs)

旧策略仅存在进程内，空存储在应用启动时重新创建。`mp-server` 原入口通过 `LegacySenderAuthorization` 接入现有 `MessageAuthService`。 [宿主适配](../../crates/mp-server/src/messaging/permission_integrator.rs)
