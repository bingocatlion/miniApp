# iOS 冷启动清单入口

DiminaKit v1.8.0 的 `DMPRemoteUpdateManager.RemoteUpdateManifest` 在下载前检查 `path`。旧服务确认发布版有效并返回 200，随后容器拒绝其中的空入口。用旧服务、本机 PostgreSQL 和真实发布种子复现。

清单根据已验证的设备登记平台返回入口。iOS 取命中槽位的 `app.entryPagePath`，旧包缺少显式配置时取第一个页面。缺少入口字段的共享快照会从 PostgreSQL 重读。Android、Harmony 和 Web 继续使用其既有空字段，查询参数与签名流程沿用原合同。

本地 PostgreSQL 合同共 15 项通过，覆盖稳定版默认入口、候选版显式入口、Android 清单和隔离边界。重建后的真实进程对同一个已发布包分别返回 iOS `pages/index` 和 Android 空入口，两次均为 200，版本和包摘要一致。 [验收回执](../gates/evidence/f7-local-ios-manifest-path-259298bc/receipt.json)

同日复核发现 Harmony 容器也要求非空入口，已扩展设备平台判断。 [Harmony 回归](BugFix-20261202-f7-harmony-manifest-path.md)
