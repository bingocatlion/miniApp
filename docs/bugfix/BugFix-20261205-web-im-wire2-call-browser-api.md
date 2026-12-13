# Web Wire2 通话句柄与离线事件

已有 Rust 通话句柄和 Web 在线订阅。浏览器缺少信令提交入口，离线新邀约还需要预先知道通话 ID 才能使用原生的单通话解析接口。

新增实例级通话句柄及原邮箱批次的类型化读取。SDK 汇合在线、离线的信令和终态校验，按批次 ID 读取实际网关条目。原 Wire2 连接退役后，旧句柄和批次请求被拒绝。应用完成处理后再确认邮箱条目。

真实 Auth、Wire2 和 PostgreSQL 的原生探针验证未知离线邀约、应答与 ICE 补收及挂断。两套浏览器声明检查和绑定原生编译通过。生成包联验继续跟踪。 [回执](../../openspec/changes/standalone-web-im/evidence/local-web-wire2-call-browser-api.json)
