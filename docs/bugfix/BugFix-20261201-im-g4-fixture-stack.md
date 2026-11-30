# BF-20261201-04 源码包 G4 夹具的栈占用

接入源码包双宿主检查后，`should_register_a_certified_p2p_endpoint_from_the_bound_sdk` 在 macOS arm64 默认线程栈上触发 `stack overflow`。改动前的 `f003a239` 用同一 Cargo 配置和隔离 PostgreSQL 通过该用例。崩溃栈位于已绑定 SDK 发起 Wire2 握手的路径。

共享 WSS 测试夹具同时运行多种场景。在夹具内部直接等待 G4 进程编排会扩大共有异步状态。把 G4 启动、探针及兼容检查的 future 放到堆上后，P2P 注册在默认栈上通过。测试继续使用原来的 Auth、TLS 和 PostgreSQL 链路。
