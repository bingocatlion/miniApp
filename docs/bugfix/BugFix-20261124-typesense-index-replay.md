# Typesense 建索引重放阻塞别名发布

集合创建成功后，进程可能在发布别名前退出。重试时 Typesense 以 409 报告集合已存在。原适配器统一转换为 500，使 worker 将正常的重放场景视为引擎不可用。

创建集合现在把 409 转为 `IndexAlreadyExistsError`。worker 确认原物理索引存在后继续发布别名。其他错误保留鉴权、连接及 HTTP 状态类别。PG17、Redis 和 Typesense 的恢复契约事先创建物理索引，然后检查 worker 发布别名、投影 100 条积压并推进水位。
