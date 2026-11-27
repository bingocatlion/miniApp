# BF-20261128-03 · 本地 IM Compose profile

## 复现

执行 `docker compose -f deploy/local/docker-compose.yml --profile im config --services | grep -x nats`，预期列出 NATS，实际匹配为零，退出码为 1。

## 修复

为 `im` profile 增加 NATS，客户端只绑定本机端口，容器内部通过 `/healthz` 检查。部署手册记录宿主开通角色、幂等回执、凭据 TTL、环境匹配和 KMS 签名密钥封装，并给出独立 Compose 项目和本机 Auth 服务的运行命令。

## 验证

从部署手册提取三段 shell 命令，在独立 Compose 项目按原样执行。PG17、Redis 和 NATS 均通过健康检查，84 个迁移全部应用。服务登录通过迁移门禁，两次开通回执均为 `hosts_im_runbook:sandbox:2`。Auth 使用沙箱、600 秒 TTL 和开发 KMS 信封启动，`/api/v1/health/live` 返回 HTTP 200。命令序列退出 0。

用同一受限登录另行试跑完整 IM 网关。启动在旧协议存储的 DDL 处被 PostgreSQL 拒绝，切换内存协议存储后集成 IM 初始化仍有同类错误。预发启动验收在 F5 6.1 跟踪。
