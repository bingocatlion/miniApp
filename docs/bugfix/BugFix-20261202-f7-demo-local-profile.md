# 宿主演示读取本地分发地址

F7 3.6 统一从本机 JSON 读取 `base_url` 和 `host_key`。Android 已读取该字段并支持旧 `origin`。回归中，Web CLI 要求重复输入 `--dist-origin`，Swift 报缺少 `origin`，Harmony 拒绝只含新字段的配置。

Web 直接读取配置文件中的源地址，显式命令行参数仍可覆盖。Swift 和 Harmony 把新字段应用到原有已验证的配置入口，并继续接受旧 `origin`。凭据文件由操作者在仓库外维护。

- Web 和 mock 分发的四项 Node 测试通过。Chrome 真实运行 WASM 与 Dimina，验证小程序启动、关闭、拒绝和离线复用，并核对页面无 P2P 入口。
- Swift 实际配置解析验证了 `base_url`、旧 `origin` 及两字段同时出现时的优先级。Harmony 的 13 项本机测试通过，覆盖配置与会话控制。
- Android、iOS 和 Harmony 的小程序、IM 与 P2P 入口已核对。Gitleaks 扫描 94 个受版本控制的 demo 文件，零命中。Harmony 设备运行与三端物理设备合同继续由 F7 3.4、12.1 和 12.2 验收。
