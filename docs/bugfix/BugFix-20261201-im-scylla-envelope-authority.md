# BF-20261201-10 ScyllaDB 兼容宿主的 V2 会话初始化失败

选择 ScyllaDB 仓储时，兼容 Wire2 网关能校验 PostgreSQL 签发的平台凭据。网关初始化同步和恢复时却只读取主仓储的 PostgreSQL 池。已经认证的 SDK 调用 `messages.getDialogs` 时，仍进入 ScyllaDB 的旧会话查询，返回 `9999`。本机的双 SDK 测试随后超时。

网关构造时继承凭据校验器的受限 PostgreSQL 池，用于信封同步和 Wire2 恢复。V2 的会话快照、私聊、收件箱和回执共用这个池。ScyllaDB 兼容入口根据连接的协商结果选择会话快照。旧格式请求沿用原仓储处理器。

ScyllaDB CI 作业新增双 SDK Wire2 用例，夹具保留 ScyllaDB 原生仓储及 Updates，并使用 PostgreSQL 平台身份。 [双库配置](../detailed-design/services/mp-im.md)

在 PostgreSQL 17.12 和 ScyllaDB 5.4.9 上，修复后双方获得位置 1、2 的在线消息，重连后依序补齐位置 3–7 的 5 条消息，PTS 增量为 5。本机回执为 `01a22e00-c887-7342-be00-cc95d4e99659`。同一组合复测了 PostgreSQL 收发、ScyllaDB 设备令牌和证书注册。

ScyllaDB 和 Redis 一起编译时，证书注册用例在默认线程栈溢出。将对端绑定与注册校验的 future 移到堆上后，原用例在默认栈通过。 [夹具记录](BugFix-20261201-im-g4-fixture-stack.md)

完整平台 Wire2 测试目标通过 30 项，失败 0 项。10 项按原配置忽略，涵盖长时间观察、绑定产物、设备或外部进程等专用环境。
