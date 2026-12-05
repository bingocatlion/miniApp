# F6 7.2 原生受信请求

Swift 和 Kotlin 宿主可用 `AppSession.request().send()` 直接发起受启动票据约束的 HTTPS 请求。调用支持匿名和当前应用的 OAuth Bearer，响应保留实际状态、字节体及重复头字段。 [绑定和调用示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的受信请求)

实际 Auth 与分发服务在本机使用 Docker PostgreSQL 和 Redis。原生绑定通过真实签发方绑定应用，从回环 HTTPS 取回匿名与授权响应，核对二进制负载、重复头、409 和 307。测试还覆盖域名拒绝、禁止手动携带的头、畸形输入、作用域未批准、离线 9001 和解绑后 9010。 [源码与回归记录](../bugfix/BugFix-20261205-native-trusted-request.md)

最终原生绑定通过 159 项单测和 6 项宿主合同。纯宿主生成合同通过，Swift 调用样例通过类型检查，Android Release 单测 57 项通过并保留 1 项既有忽略。Android 仪器测试 Kotlin 编译通过。最终实库套件 20 项通过，保留 5 项需要额外平台环境的既有忽略。

F6 为 57/73。7.2 的应用媒体、上报和其余宿主端口继续跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
