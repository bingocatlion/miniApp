# F3 G3 身份与分发验收

2026-12-04 推进 F3 14.1。`rust.yml` 的 `g3-identity-dist` 作业和本地验收调用同一个入口。每组保留独立日志，任一组失败会使闸口返回非零。GitHub Ubuntu 24.04 运行镜像提供 Kotlin 和 Swift，Node.js 由工作流固定到 22。 [运行镜像工具清单](https://github.com/actions/runner-images/blob/main/images/ubuntu/Ubuntu2404-Readme.md)

```sh
bash scripts/gates/g3-identity-dist.sh output/g3-identity-dist-report
```

| 验收范围 | 证据 |
| --- | --- |
| CT-04、CT-07、CT-18 | Casbin 三面与域隔离合同，Host Key 轮换与吊销，设备身份唯一性与级联撤销 |
| CT-31、CT-32、CT-33 | 清单令牌、启动票据和设备会话仓储合同，使用隔离 PostgreSQL 17 |
| MF-01–MF-05 | Rust 分桶一致性、放量分布、单调性及独立性合同。Rust、Kotlin、Swift 和 TypeScript 对照同一份 20 组固定向量 |
| MF-06–MF-12 | 发布快照和清单 HTTP 合同，覆盖候选命中、下架、令牌优先级、到期、内核版本、`no-store` 与 Web 资产路径 |
| MF-13–MF-16 | 签名启动检查、票据发放、下架动作、时间窗和清单令牌重叠期 |
| MF-17 | 源站对象签名可推进时钟验证第 599 秒有效和第 600 秒失效。CDN 另验分钟边界与签名向量 |
| SEQ-09 | 实际分发、认证 HTTP 链路覆盖设备注册、宿主会话签发、设备挑战、绑定、续期与撤销 |
| SEQ-11 | 实际启动检查与票据合同，SDK 用例覆盖离线票据、拒绝缓存及桥接调用 |

本地 Docker 闸口使用 PostgreSQL、Redis 和 MinIO。跨语言固定向量脚本另需 Swift、Kotlin、JDK 与 Node.js。默认的 14.1 验收范围包含 MF-01 至 MF-17，MF-18 属于平台审核抽样测试。

本轮通过 GitHub 工作流状态接口确认 `rust.yml` 与 `dd.yml` 均为 `disabled_manually`。14.1 的远端 CI 回执仍待验，本地日志保留各阶段的通过、失败和跳过项。

本地闸口退出码为 0，Rust 用例合计 164 项通过。服务端合同 94 项，分桶 7 项，源站与 CDN 签名 7 项，SDK 启动和桥接 56 项。跨语言检验中，四种语言分别通过全部 20 组固定向量。用临时副本改动一个预期桶号后，TypeScript 校验按预期失败。

服务端目标包含 5 项原生账号端侧用例，它们保持既有跳过状态。分别需要 Android APK 和本地 ADB、iOS 测试目标、Web 宿主和 WASM 产物、Kotlin 运行探针、Swift 运行探针。这 5 项属于端侧账号验证，未计入 164 项通过数。独立的 `rust-ci-fixtures` 19 项检查及设计文档内部引用检查也通过。 [本地验收回执](../gates/evidence/f3-local-g3-identity-dist-20261204/receipt.json)
