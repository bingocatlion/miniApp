# Tasks

## 1. 目录与请求边界

- [x] 1.1 为三个目录方法定义查询类型、公开结果及分页信封，刷新 Rust、SDK 和前端生成物。验证目录生成检查及序列化往返覆盖三种结果类型。[验收回执](../../../docs/gates/evidence/mvp2-search-contracts-20261205/README.md)
- [x] 1.2 接入分发宿主签名及控制台方法授权，绑定已验证租户、宿主或成员组织范围。验证未认证、角色不足、主机错配或非法请求在搜索前被拒绝，合法请求获得正确的范围。[请求边界阶段回执](../../../docs/gates/evidence/mvp2-search-scope-20261205/README.md) · [分发运行验收](../../../docs/gates/evidence/mvp2-dist-search-20261205/README.md)

## 2. 控制台查询与兜底

- [x] 2.1 按当前请求面选择应用、版本或组织索引，构造类型化过滤并输出公开引用。验证开发者两个组织、两个租户的同名对象隔离及租户结果类型。[控制台搜索验收](../../../docs/gates/evidence/mvp2-console-search-20261205/README.md)
- [x] 2.2 复用应用兜底，接入版本与组织的受限 PostgreSQL 查询。验证健康、关闭、断线、上下页、字面通配符和 20 项上限，并在开发手册列出结果语义。[断线及恢复验收](../../../docs/gates/evidence/mvp2-search-outage-20261205/README.md) · [开发手册](../../../docs/server/console-search-integration.md)

## 3. 分发搜索

- [x] 3.1 接通宿主与套餐读取，按 tier 配置关键词、多语言和混合查询。验证显式语言、检测语言、默认语言、向量能力回退和 `3500`、`3501`。[双引擎混合查询验收](../../../docs/gates/evidence/mvp2-dist-hybrid-search-20261205/README.md)
- [x] 3.2 批量核对候选的当前发布版本和宿主绑定，生成公开结果和高亮。验证引擎中尚存的下架及解绑候选均被过滤，响应采用确认过的版本。[分发运行验收](../../../docs/gates/evidence/mvp2-dist-search-20261205/README.md)
- [x] 3.3 绑定分页游标到租户、宿主和规范化查询，处理过滤后未满页。验证上下页无位置重复、状态变化后的继续扫描，以及过期和范围变化返回 `CursorExpired`。[分发运行验收](../../../docs/gates/evidence/mvp2-dist-search-20261205/README.md)

## 4. 运行验收

- [x] 4.1 把固定标签的搜索计数接到三条实际路由。用隔离引擎断线、恢复及配置关闭样例核对 HTTP 输出、`/metrics` 与 Prometheus 告警。[真实指标及告警验收](../../../docs/gates/evidence/mvp2-search-outage-20261205/README.md#真实指标与告警)
- [x] 4.2 用本机 PostgreSQL 与两个搜索引擎复跑真实路由合同，归档鉴权、语言、分页、降级及过期投影证据，交付 D2.2 / T2.4 接入说明。[运行验收](../../../docs/gates/evidence/mvp2-search-outage-20261205/README.md) · [D2.2 / T2.4 指南](../../../docs/server/console-search-integration.md)
- [x] 4.3 在 [发布与下架后端](../mvp1-release-backend/tasks.md) 的业务入口可用后，执行发布、索引投影、分发搜索命中、下架及搜索消失的 SA-01 全链路并记录回执。 [本地双引擎回执](../../../docs/gates/evidence/mvp2-search-sa01-20261205/README.md)
