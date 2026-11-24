# 搜索配置无效时仍初始化服务依赖

## 现象

测试用隔离目录运行 `mp-server serve`，传入非法 `SEARCH_ENGINE`。进程继续读 i18n 资源，因缺少 locale 文件以 101 退出。配置错误应在初始化依赖之前以 2 退出。就绪检查的搜索状态原先固定显示 `disabled`。

## 修复

`adapters::validate` 根据 `SEARCH_ENGINE` 与编译 feature 选择适配器。启用引擎时，启动使用统一配置加载连接参数，仅构造客户端。就绪检查按需发起探测，将连接错误映射为脱敏的 `degraded`。关闭引擎时不创建客户端。

## 防回归

`startup_search_backend_test` 调用真实启动入口，覆盖非法选择、未编译的引擎和不合规的地址。`health_ready_test` 验证两种引擎均无法连接的场景仍返回 HTTP 200，关闭搜索显示 `disabled`。
