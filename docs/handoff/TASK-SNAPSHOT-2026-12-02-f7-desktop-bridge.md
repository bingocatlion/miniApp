# F7 桌面桥接验收

2026-12-02 新增原生 `bridge_fixtures` 测试目标。复用设备会话合同的回环签名服务，保留原有 39 项 Rust 测试。目录中的 81 个事件实际进入原生路由，比较票据拒绝及 61 条待实现路由的门控回执。

默认构建通过 12 项桥接和 25 项设备会话合同，打开 IM 群组、P2P 和动画后分别通过 13 项和 26 项。IM 连接拒绝、队列溢出、邻近订阅和重新订阅均有原生证据。 [验收回执](../gates/evidence/f7-local-desktop-bridge-0466211e/receipt.json)

开发者授权接通后，桌面再次运行共享夹具。原生桥逐字段匹配 9003 取消和 3412 无效 scope，核对部分授权结果，并用返回的 verifier 重算 S256 challenge。未绑定账户和非法虚拟路径也改为比较共享失败体的全部字段。

默认构建通过 16 项，启用 `im-group,p2p,animation` 后通过 17 项，两次均无跳过。共享目录的六项校验和生成漂移检查通过。F7 5.8 完成。Android、iOS、Harmony 的平台验收继续由对应任务跟踪。 [桌面 E-FX 回执](../gates/evidence/f7-local-desktop-bridge-efx/receipt.json)
