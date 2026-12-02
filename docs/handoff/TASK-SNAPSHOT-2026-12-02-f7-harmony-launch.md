# F7 Harmony 宿主启动封装

2026-12-02 Harmony 宿主用签名启动计划创建 Dimina 应用，在启动前注册扩展，将本次票据放入 `DMPLaunchConfig.query`，并等待 Dimina 的展示回调。退出使对应票据失效，包安装和卸载共用队列。

本机用 Dimina 1.8.0 配置类及 `DMPMap` 通过 6 项启动合同，另用真实 NAPI/Rust 复验扩展派发。HAR、真实 worker 启动、宿主路由和设备日志仍待验。 [验收回执](../gates/evidence/f7-local-harmony-launch-wrapper/receipt.json) · [宿主接入](../detailed-design/sdk/bindings.md#发布小程序启动)
