# F3 身份基础任务快照

2026-11-25 完成 1.3，F3 进度 1/78。RED 中信封往返触发密钥加载桩，生产进程测试在 i18n 初始化失败。GREEN 验证相同文件重新加载后能解封，篡改、错误引用、错误密钥以及不受支持的信封都被拒绝。真实 `mp-server` 进程在 production、staging、test 以及运行模式与 CLI 冲突的情况下以 2 退出。默认套件 1,105 项通过，三项按既有配置忽略。全目标严格 Clippy 和 OpenSpec 校验通过。

信封接口与本地开发密钥装配已就绪。CDN 密钥轮换已通过 F4 3.3 验收，清单接线由 F4 3.5 跟踪。参见 [F4 任务快照](TASK-SNAPSHOT-2026-11-25-f4-adapters.md) 和 [部署手册](../detailed-design/ops/deployment.md#10-配置与密钥注入)。
