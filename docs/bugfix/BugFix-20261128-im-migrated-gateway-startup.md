# BF-20261128-05 · 受限 IM 网关启动

## 复现

在 Compose `im` profile 的 PG17 数据库应用所有 core/IM 迁移，使用 `mp_service_local` 启动 `MP_ROLE=im`。退出码为 101。PostgreSQL 报告 `device_ids`、`protocol_id_allocators` 和 `public.billing_quotas` 的创建语句被拒绝。切换内存协议存储后，编号分配器仍阻止启动。

修复数据库启动路径后，启用真实 TLS 的进程暴露 Rustls 的提供者选择问题。依赖启用了 AWS-LC 和 ring，默认服务端构造器在选择提供者时退出。

## 修复

PostgreSQL 协议池选择已迁移的 `ab_im`，校验设备记录表和握手随机量表。编号分配器在同一 schema 保留已有范围与计数，从缺失的行开始初始化。计费兼容组件读取已有的可选表，迁移库缺表时使用现有非 SQL 配额存储。独立旧库仍沿用原初始化路径。

就绪检查验证 IM 协议运行和配置的 Updates 后端均已初始化。错误 `search_path` 使就绪返回 503。TLS 服务端构造器显式使用 AWS-LC。

## 验证

PG17 进程合同覆盖迁移表上的设备读写、保留已有编号计数、错误配置 503、正确配置 HTTPS 200 及 WSS 101。包含 MinIO 进程验证的就绪与启动测试共 8 项通过。

独立 Compose `im` 项目核对 84 个迁移全部应用。两个真实网关用同一个受限数据库登录启动，端口 28081 和 28082 的 HTTPS 就绪均返回 200，`checks.im`、`checks.migrations` 均为 `ok`，`/ws/integrated` 均完成 TLS 上的 WebSocket 101 升级。确认登录无 `public` 或 `ab_im` 的 schema `CREATE` 权限，`public` 未生成设备、分配器或计费的影子表。

预发清单已通过本地 Kustomize 渲染和资源关联校验。实际预发验收需要 Kubernetes 上下文、发布镜像和非本地 KMS。用开发 KMS 进入 staging 时进程退出 2，保留原环境限制。
