# F3 示例小程序播种与宿主接入

2026-12-04 完成 F3 13.4 的开发手册与本地接口验证。手册涵盖受限 PostgreSQL 登录、Redis、文件 KMS、签名对象下载、`mp-server seed sample-app`、回执字段和 Web、Android、iOS、Harmony 的配置入口。 [开发手册](../server/sample-app-host-guide.md)

在隔离 Docker 环境创建数据库，应用 94 个核心迁移，受限登录通过 `mp-migrate check`。修复了 Casbin 单例修订号表的全局分类登记，校验服务登录可读、直接更新被拒绝。就绪夹具、RLS 合同及服务登录回归各通过一项。 [数据库就绪修复记录](../bugfix/BugFix-20261204-casbin-revision-readiness.md)

使用官方 Dimina ZIP 版本 `1.0.66` 连续播种两次，密钥仅首次返回，其余回执字段一致。直接调用本机分发 HTTP 接口时，四种平台均完成签名设备登记、发布别名启动和 `mplt_` 票据签发。Android、iOS、Harmony 平台的清单和 ZIP 下载均为 200，ZIP 摘要与回执一致。Web 平台未配置该样例的 CDN 资源，读取清单得到预期的 503。 [本机回执](../gates/evidence/f3-local-sample-guide-20261204/receipt.json)

F3 13.4 保留待验状态。此前的 Chrome、iOS 模拟器和 Android 模拟器已有独立的实际宿主回执，Harmony 本机已有 NAPI 探针回执，Harmony NEXT 宿主运行仍是 F7 11.1 的余项。 [四端验收记录](../../openspec/changes/f7-host-integration-harmony/tasks.md#11-接入-staging-与示例小程序第-1112-周c2)
